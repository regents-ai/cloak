//! Declarative 10-tab Settings schema, DB-scoped shared preferences + per-window UI state,
//! search index, persist-before-commit atomic field storage, native `InputState` registry with
//! `on_window_closed` eviction, and `/break-ui` worst-case data boundary fixtures.

use super::SettingsAnchor;
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::parse_usd_to_micro;
use cloak_core::trust_bundle::{
    BuildPosture, RECEIPT_SCHEMA_VERSION, ReceiptBundle, ReceiptBundleCheck, ReceiptEntry,
    ReceiptId, ReceiptTime, formal_verification_catalog, verify_receipt_bundle_bytes,
};
use cloak_desktop_service::settings;
use cloak_platform::chrome::{
    CloakDestination, ExternalBrowserConfirmState, PopOutChatState, QuickBarModel,
    SettingsSubRoute, TransientWindowManager, TripwireHudController,
};
use cloak_platform::linux::LinuxOo7SecretVault;
use cloak_platform::macos::MacOsKeychainVault;
use cloak_platform::migration::{
    LegacyMigrator, LegacySourcePlatform, MigrationExecutionConfig, MigrationRunReport,
};
use cloak_platform::windows::WindowsDpapiVault;
use cloak_platform::{
    GlobalHotkeyBackendStatus, GlobalHotkeyEvent, GlobalHotkeySpec, InMemorySecretVault,
    NativeGlobalHotkeyManager, SecretVault, normalize_hotkey_key_name,
};
use cloak_ui_kit::{AgentDetailsSpec, BreakUiMode, ElementTier};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Entity, FocusHandle, Global, KeyDownEvent,
    Keystroke, Subscription, WeakEntity, Window, WindowId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use uuid::Uuid;

static ACTIVE_SHORTCUTS_MIRROR: OnceLock<RwLock<Vec<GlobalHotkeySpec>>> = OnceLock::new();

fn default_shortcuts_list() -> Vec<GlobalHotkeySpec> {
    vec![
        #[cfg(not(target_os = "macos"))]
        GlobalHotkeySpec::default_quick_bar(),
        GlobalHotkeySpec::default_command_wheel(),
        GlobalHotkeySpec::default_pop_out_chat(),
    ]
}

fn ensure_canonical_shortcuts(shortcuts: &mut Vec<GlobalHotkeySpec>) {
    for def in default_shortcuts_list() {
        if !shortcuts.iter().any(|s| s.action_id == def.action_id) {
            shortcuts.push(def);
        }
    }
    for s in shortcuts.iter_mut() {
        s.modifiers = s.normalized_modifiers();
        s.key = normalize_hotkey_key_name(&s.key);
    }
}

fn shortcuts_mirror() -> &'static RwLock<Vec<GlobalHotkeySpec>> {
    ACTIVE_SHORTCUTS_MIRROR.get_or_init(|| RwLock::new(default_shortcuts_list()))
}

fn sync_shortcuts_mirror(shortcuts: &[GlobalHotkeySpec]) {
    if let Ok(mut guard) = shortcuts_mirror().write() {
        *guard = shortcuts.to_vec();
    }
}

/// Process-wide lightweight chord check used by capture-phase key handling so user-rebound
/// shortcuts (Quick Bar, Command Wheel, Pop-Out Chat) are recognized even inside focused inputs.
pub fn mirror_matches_any_shortcut(keystroke: &Keystroke) -> bool {
    let Ok(guard) = shortcuts_mirror().read() else {
        return false;
    };
    guard.iter().any(|spec| {
        spec.matches_chord(
            &keystroke.key,
            keystroke.modifiers.platform,
            keystroke.modifiers.control,
            keystroke.modifiers.alt,
            keystroke.modifiers.shift,
        )
    })
}

macro_rules! labeled_pref_enum {
    ($name:ident { $($var:ident => $lbl:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($var,)+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$var,)+];
            pub const fn label(self) -> &'static str {
                match self { $(Self::$var => $lbl,)+ }
            }
        }
    };
}

labeled_pref_enum!(RemoteHostProtocol { Https => "HTTPS", Http => "HTTP", Ssh => "SSH" });
labeled_pref_enum!(ColorSchemePref { Auto => "Auto", Light => "Light", Dark => "Dark" });
labeled_pref_enum!(InterfaceStylePref { Classic => "Classic", Glass => "Glass" });
#[cfg(target_os = "macos")]
labeled_pref_enum!(AppIconVisibility {
    DockAndMenuBar => "Dock and menu bar",
    MenuBarOnly => "Menu bar only",
    DockOnly => "Dock only",
});
labeled_pref_enum!(PaneDensityPref { Comfortable => "Comfortable", Compact => "Compact" });

/// The 10 Apple System Settings tabs grouped in canonical sidebar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingsTab {
    General,
    RemoteHosts,
    Interface,
    Themes,
    Shortcuts,
    Notifications,
    StatusAndProofs,
    Advanced,
    Developer,
    Feedback,
}

#[derive(Debug, Clone)]
pub struct TabMeta {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub agent: AgentDetailsSpec,
}

const fn tab_meta(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    element_id: &'static str,
    boundary: &'static str,
    mcp_tools: &'static [&'static str],
) -> TabMeta {
    TabMeta {
        id,
        title,
        subtitle,
        agent: AgentDetailsSpec {
            element_id,
            tier: ElementTier::Surface,
            boundary,
            mcp_tools,
        },
    }
}

const TAB_SPECS: [TabMeta; 10] = [
    tab_meta(
        "settings-tab-general",
        "General",
        "Global privacy profile, updates, display locale, launch, and wallet boundaries.",
        "settings.general",
        "Single global SecurityProfile + Offline Session authority",
        &["cloak_status"],
    ),
    tab_meta(
        "settings-tab-remote-hosts",
        "Remote Hosts",
        "Connect HTTP, HTTPS, or SSH-tunneled inference hosts across your devices.",
        "settings.remote_hosts",
        "Loopback always allowed; non-loopback requires PrivateCloud & online",
        &[],
    ),
    tab_meta(
        "settings-tab-interface",
        "Interface",
        "Appearance, surface material, sidebar layout, and workspace pane density.",
        "settings.interface",
        "Local presentation preferences only",
        &[],
    ),
    tab_meta(
        "settings-tab-themes",
        "Themes",
        "Choose a light palette, a dark palette and an accent for controls.",
        "settings.themes",
        "Local appearance preferences",
        &[],
    ),
    tab_meta(
        "settings-tab-shortcuts",
        "Shortcuts",
        "Record global hotkeys for Quick Bar, Command Wheel, and pop-out windows.",
        "settings.shortcuts",
        "Global hotkey bindings validated against reserved OS chords",
        &[],
    ),
    tab_meta(
        "settings-tab-notifications",
        "Notifications",
        "Redacted OS notification categories, sound, and alert delivery tests.",
        "settings.notifications",
        "Strictly redacted OS notifications (zero secrets or prompt text)",
        &[],
    ),
    tab_meta(
        "settings-tab-status-proofs",
        "Status & Proofs",
        "Live posture, canonical Trust & Proofs verification, and formal verification catalog.",
        "settings.status_proofs",
        "Dynamic FormalVerificationCatalog + canonical ReceiptBundle SHA-256",
        &[],
    ),
    tab_meta(
        "settings-tab-advanced",
        "Advanced",
        "CloakDoor port, spend caps, Agent Tooltips, runtime packs, and diagnostics.",
        "settings.advanced",
        "CloakDoor port, exact micro-USD SpendGuard, categorized runtime packs",
        &[],
    ),
    tab_meta(
        "settings-tab-developer",
        "Developer",
        "BreakUI stress fixtures, lossless migration inspector, and shell chrome controls.",
        "settings.developer",
        "Dev-only BreakUiMode toggle, read-only migrator, cached Chrome handles",
        &[],
    ),
    tab_meta(
        "settings-tab-feedback",
        "Feedback",
        "Secret-scrubbed bug reports, redacted diagnostics, and external support links.",
        "settings.feedback",
        "ScrubEngine secret stripping + ExternalBrowserConfirm gating",
        &[],
    ),
];

impl SettingsTab {
    pub const SIDEBAR_GROUPS: &'static [&'static [Self]] = &[
        &[Self::General, Self::RemoteHosts],
        &[Self::Interface, Self::Themes],
        &[Self::Shortcuts, Self::Notifications],
        &[
            Self::StatusAndProofs,
            Self::Advanced,
            Self::Developer,
            Self::Feedback,
        ],
    ];

    pub const fn meta(self) -> &'static TabMeta {
        &TAB_SPECS[self as usize]
    }

    pub const fn from_sub_route(sub: SettingsSubRoute) -> Self {
        match sub {
            SettingsSubRoute::General => Self::General,
            SettingsSubRoute::RemoteHosts => Self::RemoteHosts,
            SettingsSubRoute::Interface => Self::Interface,
            SettingsSubRoute::Themes => Self::Themes,
            SettingsSubRoute::Shortcuts => Self::Shortcuts,
            SettingsSubRoute::Notifications => Self::Notifications,
            SettingsSubRoute::StatusAndProofs => Self::StatusAndProofs,
            SettingsSubRoute::Advanced => Self::Advanced,
            SettingsSubRoute::Developer => Self::Developer,
            SettingsSubRoute::Feedback => Self::Feedback,
        }
    }
}

/// Declarative search index across all 10 Settings tabs: `(id, title, subtitle, section, keywords)`.
pub type SearchHit = (
    &'static str,
    &'static str,
    &'static str,
    SettingsAnchor,
    &'static str,
);

pub const SETTINGS_SEARCH_INDEX: &[SearchHit] = &[
    (
        "search.profile",
        "Connections & Security Profile",
        "Choose Local only, Anon only or All modes",
        SettingsAnchor::Connections,
        "security profile local anon cloud",
    ),
    (
        "search.offline",
        "Offline Session",
        "Pause network connections and remote hosts",
        SettingsAnchor::OfflineSession,
        "security network cloud strict",
    ),
    (
        "search.tor",
        "Tor",
        "Check proxy status and manage the Connected Apps server",
        SettingsAnchor::Tor,
        "connections privacy onion",
    ),
    (
        "search.firewall",
        "Firewall",
        "Inspect the current level and open firewall rules",
        SettingsAnchor::Firewall,
        "rules secrets security",
    ),
    (
        "search.verification",
        "Verification",
        "Check the app signature and compare the installed build",
        SettingsAnchor::Verification,
        "proofs hash checksum binary compare",
    ),
    (
        "search.paranoid",
        "Paranoid Mode",
        "Use Anon only with Tor, cover traffic, and prompt rewriting",
        SettingsAnchor::ParanoidMode,
        "paranoid mode tor cover rewrite ephemeral high security",
    ),
    (
        "search.updates",
        "Signed Software Updates",
        "Paused automatically with Local only, Anon only, or Offline Session",
        SettingsAnchor::Updates,
        "update sparkle channel version pq",
    ),
    (
        "search.locale",
        "Display Locale & Number Formatting",
        "Presentation-only decimal separators for en-US, de-DE, and fr-FR",
        SettingsAnchor::Locale,
        "locale decimal language number",
    ),
    (
        "search.history",
        "Launch at Login & Save Chat History",
        "Start in tray/menu bar and control whether chats persist encrypted on disk",
        SettingsAnchor::History,
        "login startup history ephemeral save dock menu bar app icon",
    ),
    (
        "search.voice",
        "Read aloud",
        "Use Supertonic 3 to read new answers on this device",
        SettingsAnchor::Voice,
        "speech voice english answer download read aloud supertonic",
    ),
    (
        "search.remote",
        "Remote Hosts & SSH Tunnels",
        "Add LAN, Tailscale, or SSH-forwarded OpenAI/Ollama servers",
        SettingsAnchor::RemoteHosts,
        "remote host ssh ollama tailscale server",
    ),
    (
        "search.interface",
        "Appearance, Surface Style & Density",
        "Switch Auto/Light/Dark, Classic/Glass style, sidebar, and Compact panes",
        SettingsAnchor::Appearance,
        "auto light dark appearance color scheme classic glass tint customize sidebar always show collapse pane comfortable compact density",
    ),
    (
        "search.themes",
        "Light & Dark Surface Themes",
        "Independent Light and Dark reading palettes with accent tinting",
        SettingsAnchor::Themes,
        "theme color palette tint default warm paper coastal linen alpine crisp contrast abyssal slate warm charcoal oled midnight",
    ),
    (
        "search.shortcuts",
        "Global Hotkeys & Shortcut Recorder",
        "Configure Quick Bar, 6-Sector Command Wheel, and Pop-Out Chat",
        SettingsAnchor::Shortcuts,
        "shortcut hotkey recorder quick bar wheel popout",
    ),
    (
        "search.notifications",
        "Notification Categories & Sound",
        "Control redacted security, download, chat reply, and Work banners",
        SettingsAnchor::Notifications,
        "notification alerts sound banner bell",
    ),
    (
        "search.proofs",
        "Trust & Proofs Bundle & Formal Catalog",
        "Verify canonical SHA-256 receipt bundles and inspect formal verification specs",
        SettingsAnchor::TrustProofs,
        "proof trust receipt tla z3 lean formal status fingerprint apple signature release key compare terminal commands",
    ),
    (
        "search.port",
        "CloakDoor Localhost Port",
        "Configure the loopback port used by Connected Apps (default 8742)",
        SettingsAnchor::Server,
        "port 8742 localhost door incognito connected apps server",
    ),
    (
        "search.cover",
        "Tor Cover Traffic",
        "Bounded random public page fetches over isolated Tor circuits",
        SettingsAnchor::CoverTraffic,
        "cover traffic tor decoy circuit noise",
    ),
    (
        "search.rewriter",
        "Prompt Rewriter",
        "Local grammar-constrained prompt rewording before cloud dispatch",
        SettingsAnchor::PromptRewriter,
        "prompt rewriter reword grammar stylometry review automatic",
    ),
    (
        "search.spend",
        "Spend Guard Daily & Per-Call Caps",
        "Exact integer micro-USD daily, monthly, and per-call limits",
        SettingsAnchor::SpendGuard,
        "spend cap budget usd limit",
    ),
    (
        "search.models",
        "Models",
        "Free memory, NEAR hardware check, Venice Anonymous and encrypted KV cache",
        SettingsAnchor::Models,
        "memory timeout idle hardware proof venice kv shred",
    ),
    (
        "search.tooltips",
        "Show Agent Tooltips",
        "Opt-in hover popovers, Element IDs, CLI commands, endpoints, and MCP tools for agents",
        SettingsAnchor::AgentTooltips,
        "agent tooltip mcp element copy hover cli endpoint",
    ),
    (
        "search.onboarding",
        "Replay Onboarding & Tour",
        "Reopen the Welcome to Cloak walkthrough and inline Route Tour examples",
        SettingsAnchor::Onboarding,
        "onboarding welcome tour walkthrough first run guide",
    ),
    (
        "search.packs",
        "Categorized Optional Runtime Packs",
        "Local AI, Private Cloud & Sealed Sandbox, and Private Money packs",
        SettingsAnchor::RuntimePacks,
        "runtime pack vm tor zcash aztec mlx",
    ),
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    (
        "search.breakui",
        "BreakUI Worst-Case Stress Toggle",
        "Switch Live, Worst case, Empty, One, and 1,000-row virtualized datasets",
        SettingsAnchor::BreakUi,
        "breakui worst stress developer 1000 narrow",
    ),
    (
        "search.migration",
        "Lossless Legacy Migration Dry-Run Inspector",
        "Inspect macOS Keychain/.conversation or Win/Linux SQLite without mutating data",
        SettingsAnchor::Migration,
        "migration keychain sqlite rollback legacy upgrade",
    ),
    (
        "search.chrome",
        "Shell Chrome & 6-Sector Command Wheel",
        "Inspect cached transient window reuse, Tray hero, and Offline wheel gating",
        SettingsAnchor::Chrome,
        "tray wheel chrome hud tripwire metal",
    ),
    (
        "search.feedback",
        "Feedback, Secret Scrubbing & Support",
        "Scrub secrets locally before copying feedback or redacted diagnostics",
        SettingsAnchor::Feedback,
        "feedback bug scrub patchbay github diagnostics",
    ),
];

pub fn search_settings(query: &str) -> Vec<&'static SearchHit> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    SETTINGS_SEARCH_INDEX
        .iter()
        .filter(|(_, _, _, anchor, _)| {
            cloak_ui_kit::SHOW_BREAK_UI || *anchor != SettingsAnchor::BreakUi
        })
        .filter(|(_, title, sub, anchor, kw)| {
            title.to_ascii_lowercase().contains(&q)
                || sub.to_ascii_lowercase().contains(&q)
                || anchor.tab().meta().title.to_ascii_lowercase().contains(&q)
                || kw.contains(&q)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostEntry {
    pub id: String,
    pub name: String,
    pub protocol: RemoteHostProtocol,
    pub address: String,
    pub detected_models: Option<usize>,
    pub first_model_id: Option<String>,
    pub status_note: Option<String>,
}

impl RemoteHostEntry {
    pub fn is_loopback(&self) -> bool {
        let lower = self.address.trim().to_ascii_lowercase();
        let after_scheme = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"))
            .or_else(|| lower.strip_prefix("ssh://"))
            .unwrap_or(&lower);
        let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        let host_port = if self.protocol == RemoteHostProtocol::Ssh {
            authority.rsplit_once('@').map_or(authority, |(_, h)| h)
        } else if authority.contains('@') {
            return false;
        } else {
            authority
        };
        let host = if let Some(rest) = host_port.strip_prefix('[') {
            rest.split(']').next().unwrap_or("")
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        host == "localhost"
            || host == "::1"
            || host
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    pub fn validate(
        name: &str,
        protocol: RemoteHostProtocol,
        address: &str,
        existing: &[Self],
    ) -> Result<Self, String> {
        let addr = address.trim();
        if addr.is_empty() {
            return Err("Enter a host URL or SSH target.".into());
        }
        if addr.len() > 512 {
            return Err("Address exceeds 512-character limit.".into());
        }
        if addr.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Address cannot contain spaces or control characters.".into());
        }
        let lower = addr.to_ascii_lowercase();
        let normalized = match protocol {
            RemoteHostProtocol::Https => validate_http_addr(addr, &lower, "https", "http")?,
            RemoteHostProtocol::Http => validate_http_addr(addr, &lower, "http", "https")?,
            RemoteHostProtocol::Ssh => {
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    return Err("Address scheme must match SSH.".into());
                }
                let target = if lower.starts_with("ssh://") {
                    &addr[6..]
                } else {
                    addr
                };
                if target.is_empty() || target.starts_with('-') {
                    return Err("SSH target cannot be empty or start with '-'.".into());
                }
                target.to_owned()
            }
        };
        let key = normalized.trim_end_matches('/').to_ascii_lowercase();
        if existing
            .iter()
            .any(|h| h.address.trim_end_matches('/').to_ascii_lowercase() == key)
        {
            return Err("This host address is already added.".into());
        }
        let clean = name.trim();
        let final_name: String = if clean.is_empty() { &normalized } else { clean }
            .chars()
            .take(120)
            .collect();
        Ok(Self {
            id: format!("host-{}", Uuid::new_v4().simple()),
            name: final_name,
            protocol,
            address: normalized,
            detected_models: None,
            first_model_id: None,
            status_note: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceTheme {
    Neutral,
    WarmPaper,
    CoastalLinen,
    HighContrast,
    AbyssalSlate,
    WarmCharcoal,
    OledMidnight,
}

impl SurfaceTheme {
    pub const LIGHT_OPTIONS: [Self; 4] = [
        Self::Neutral,
        Self::WarmPaper,
        Self::CoastalLinen,
        Self::HighContrast,
    ];
    pub const DARK_OPTIONS: [Self; 4] = [
        Self::Neutral,
        Self::AbyssalSlate,
        Self::WarmCharcoal,
        Self::OledMidnight,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "Default",
            Self::WarmPaper => "Warm Paper",
            Self::CoastalLinen => "Coastal Linen",
            Self::HighContrast => "Alpine Crisp",
            Self::AbyssalSlate => "Abyssal Slate",
            Self::WarmCharcoal => "Warm Charcoal",
            Self::OledMidnight => "OLED Midnight",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimePackGroup {
    LocalAi,
    PrivateCloudSandbox,
    PrivateMoney,
}

impl RuntimePackGroup {
    pub const ALL: [Self; 3] = [Self::LocalAi, Self::PrivateCloudSandbox, Self::PrivateMoney];
    pub fn meta(self) -> (&'static str, &'static str) {
        match self {
            Self::LocalAi => (
                "Local AI (Optional)",
                "Optional on-device engines — skip if you use GGUF or Cloud only.",
            ),
            Self::PrivateCloudSandbox => (
                "Private Cloud & Sealed Sandbox (Optional)",
                private_cloud_sandbox_settings_subtitle(),
            ),
            Self::PrivateMoney => (
                "Private Money (Opt-in · Over Tor)",
                "Downloads strictly over Tor so your opt-in is not linked to your home IP.",
            ),
        }
    }
}

fn private_cloud_sandbox_settings_subtitle() -> &'static str {
    use cloak_desktop_service::domains::workspace_agent::execution_guest::{
        ExecutionBackendDescriptor, ExecutionHostBackendKind, current_host_has_execution_backend,
    };
    if !current_host_has_execution_backend() {
        if cfg!(target_os = "macos") {
            return concat!(
                "Orbio runs on all hosts; isolated Linux guest checks are not supported on ",
                "Intel macOS (file review, apply, and undo stay available everywhere)."
            );
        }
        return concat!(
            "Orbio runs on all hosts; isolated Linux guest checks are not supported on this ",
            "architecture (file review, apply, and undo stay available everywhere)."
        );
    }
    match ExecutionBackendDescriptor::current().kind {
        ExecutionHostBackendKind::MacOsVirtualizationFramework => concat!(
            "Optional isolation runtimes for Sealed Agent Box, zkAPI, or Orbio ",
            "(Apple Silicon macOS uses Virtualization.framework)."
        ),
        ExecutionHostBackendKind::LinuxKvmFirecracker => concat!(
            "Orbio runs on all hosts; Linux x86_64/aarch64 isolated checks use KVM/Firecracker ",
            "once a matching pinned guest pack is staged (file review, apply, and undo stay ",
            "available everywhere)."
        ),
        ExecutionHostBackendKind::WindowsHyperVHcs => concat!(
            "Orbio runs on all hosts; Windows 11 x64 isolated checks use Hyper-V HCS once a ",
            "matching pinned guest pack and helper are staged (file review, apply, and undo ",
            "stay available everywhere)."
        ),
    }
}

#[cfg(target_os = "macos")]
const fn default_icon_visibility() -> AppIconVisibility {
    AppIconVisibility::DockAndMenuBar
}

const fn default_rewrite_mode() -> FirewallRewriteMode {
    FirewallRewriteMode::Review
}

/// Canonical persisted settings shared across all windows backed by the same DB directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSettings {
    pub schema_version: u32,
    pub device_label: String,
    #[cfg(target_os = "macos")]
    #[serde(default = "default_icon_visibility")]
    pub app_icon_visibility: AppIconVisibility,
    pub launch_at_login: bool,
    #[serde(default)]
    pub local_voice_auto_speak: bool,
    #[serde(skip)]
    pub save_chat_history: bool,
    pub auto_check_updates: bool,
    pub color_scheme: ColorSchemePref,
    pub interface_style: InterfaceStylePref,
    pub tint_with_theme: bool,
    pub light_theme: SurfaceTheme,
    pub dark_theme: SurfaceTheme,
    pub pane_density: PaneDensityPref,
    #[serde(default)]
    pub sidebar_auto_collapse: bool,
    pub hidden_spheres: BTreeSet<String>,
    pub allow_notifications: bool,
    pub play_notification_sound: bool,
    pub notify_security: bool,
    pub notify_downloads: bool,
    pub notify_chat_replies: bool,
    pub notify_work: bool,
    pub door_port: u16,
    pub spend_guard_enabled: bool,
    pub daily_cap_micro_usd: u64,
    pub monthly_cap_micro_usd: u64,
    pub per_call_cap_micro_usd: u64,
    pub show_agent_tooltips: bool,
    pub cover_traffic: bool,
    #[serde(default = "default_rewrite_mode")]
    pub rewrite_mode: FirewallRewriteMode,
    pub persist_kv_cache: bool,
    #[serde(default)]
    pub model_preferences: Option<cloak_desktop_service::domains::door_gateway::ModelPreferences>,
    pub remote_hosts: Vec<RemoteHostEntry>,
    pub shortcuts: Vec<GlobalHotkeySpec>,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default)]
    pub tour_dismissed: bool,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            device_label: "Cloak Desktop".into(),
            #[cfg(target_os = "macos")]
            app_icon_visibility: default_icon_visibility(),
            launch_at_login: false,
            local_voice_auto_speak: false,
            save_chat_history: false,
            auto_check_updates: false,
            color_scheme: ColorSchemePref::Auto,
            interface_style: InterfaceStylePref::Glass,
            tint_with_theme: true,
            light_theme: SurfaceTheme::Neutral,
            dark_theme: SurfaceTheme::Neutral,
            pane_density: PaneDensityPref::Comfortable,
            sidebar_auto_collapse: false,
            hidden_spheres: BTreeSet::new(),
            allow_notifications: true,
            play_notification_sound: true,
            notify_security: true,
            notify_downloads: true,
            notify_chat_replies: true,
            notify_work: true,
            door_port: 8742,
            spend_guard_enabled: true,
            daily_cap_micro_usd: 10_000_000,
            monthly_cap_micro_usd: 100_000_000,
            per_call_cap_micro_usd: 2_000_000,
            show_agent_tooltips: false,
            cover_traffic: true,
            rewrite_mode: FirewallRewriteMode::Review,
            persist_kv_cache: false,
            model_preferences: None,
            remote_hosts: Vec::new(),
            shortcuts: default_shortcuts_list(),
            onboarding_completed: false,
            tour_dismissed: false,
        }
    }
}

/// Settings single-line inputs, each wired to a native `gpui_kit::component::input::InputState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsInputField {
    Search = 0,
    DeviceLabel = 1,
    RemoteHostName = 2,
    RemoteHostAddr = 3,
    DoorPort = 4,
    DailySpendUsd = 5,
    RemoteHostFilter = 6,
}

#[derive(Debug, Clone, Copy)]
pub struct SettingsInputSpec {
    pub id: &'static str,
    pub placeholder: &'static str,
    pub max_len: usize,
}

const INPUT_SPECS: [(&str, &str, usize); 7] = [
    ("settings-search-input", "Search Settings", 120),
    ("settings-device-label-input", "Cloak Desktop", 120),
    ("settings-host-name-input", "Mac Studio", 120),
    (
        "settings-host-addr-input",
        "https://studio.tailnet.ts.net:11434",
        512,
    ),
    ("settings-door-port-input", "8742", 5),
    ("settings-daily-spend-input", "10.00", 12),
    ("settings-host-filter", "Filter remote hosts", 120),
];

pub type SettingsInputs = [Entity<InputState>; INPUT_SPECS.len()];

impl SettingsInputField {
    pub const ALL: [Self; INPUT_SPECS.len()] = [
        Self::Search,
        Self::DeviceLabel,
        Self::RemoteHostName,
        Self::RemoteHostAddr,
        Self::DoorPort,
        Self::DailySpendUsd,
        Self::RemoteHostFilter,
    ];

    pub const fn idx(self) -> usize {
        self as usize
    }

    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }

    pub const fn spec(self) -> SettingsInputSpec {
        let (id, placeholder, max_len) = INPUT_SPECS[self as usize];
        SettingsInputSpec {
            id,
            placeholder,
            max_len,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalConfirmOrigin {
    Settings,
    Help,
}

impl ExternalConfirmOrigin {
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Help => "help",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VerifiedBundleSummary {
    pub bundle_sha256: String,
    pub entry_count: usize,
    pub check: ReceiptBundleCheck,
    pub pretty_preview: String,
}

/// Defaultable transient per-window state (no duplicated persisted preferences).
#[derive(Default)]
pub struct SettingsTransient {
    pub(super) sections: super::sections::Sections,
    pub back_stack: Vec<(SettingsTab, Option<SettingsAnchor>)>,
    pub forward_stack: Vec<(SettingsTab, Option<SettingsAnchor>)>,
    pub drafts: [String; INPUT_SPECS.len()],
    pub narrow_preview_320: bool,
    pub host_form_error: Option<String>,
    pub(super) live_host_filter: Option<String>,
    pub recording_shortcut_id: Option<String>,
    pub shortcut_error: Option<String>,
    pub last_notification_test: Option<(&'static str, String)>,
    pub test_notif_seq: u64,
    pub verified_bundle: Option<VerifiedBundleSummary>,
    pub door_port_error: Option<String>,
    pub spend_error: Option<String>,
    pub restore_confirm_open: bool,
    pub show_proofs: bool,
    pub show_technical: bool,
    pub(super) verification: super::verification::Verification,
    pub(super) show_commands: bool,
    pub(super) login_item: cloak_platform::LoginItem,
    pub pack_notice: Option<String>,
    pub expanded_packs: BTreeSet<RuntimePackGroup>,
    pub migration_sim_locked: bool,
    pub migration_report_is_simulated: bool,
    pub migration_report: Option<MigrationRunReport>,
    pub chrome_manager: TransientWindowManager,
    pub quick_bar: QuickBarModel,
    pub tripwire_hud: TripwireHudController,
    pub popout_chat: PopOutChatState,
    pub chrome_preview_notice: Option<String>,
    pub(super) feedback: super::feedback::Draft,
    pub pending_external_browser: Option<(ExternalConfirmOrigin, ExternalBrowserConfirmState)>,
    pub status_banner: Option<String>,
    pub save_error: Option<String>,
    pub sync_inputs_mask: u8,
    pub last_consumed_nav_seq: u64,
}

pub struct SettingsUiState {
    pub focus_handle: FocusHandle,
    pub active_tab: SettingsTab,
    pub host_proto_draft: RemoteHostProtocol,
    pub migration_platform: LegacySourcePlatform,
    pub migration_dev_namespace: bool,
    pub prefs_path: PathBuf,
    pub bound_window_id: Option<WindowId>,
    pub parent: Option<WeakEntity<WorkspaceWindow>>,
    pub inputs: Option<SettingsInputs>,
    _subs: Vec<Subscription>,
    input_subs: Vec<Subscription>,
    pub d: SettingsTransient,
}

fn synced_pref_fields(prefs: &PersistedSettings) -> [(SettingsInputField, String); 3] {
    [
        (SettingsInputField::DeviceLabel, prefs.device_label.clone()),
        (SettingsInputField::DoorPort, prefs.door_port.to_string()),
        (
            SettingsInputField::DailySpendUsd,
            format_micros_input(prefs.daily_cap_micro_usd),
        ),
    ]
}

impl SettingsUiState {
    fn sync_drafts_from_prefs(&mut self, prefs: &PersistedSettings, mark_sync: bool) {
        for (field, val) in synced_pref_fields(prefs) {
            self.d.drafts[field.idx()] = val;
            if mark_sync {
                self.d.sync_inputs_mask |= field.bit();
            }
        }
    }

    pub fn new(
        focus_handle: FocusHandle,
        prefs_path: PathBuf,
        prefs: &PersistedSettings,
        load_err: Option<String>,
    ) -> Self {
        let mut ui = Self {
            focus_handle,
            active_tab: SettingsTab::General,
            host_proto_draft: RemoteHostProtocol::Https,
            migration_platform: LegacySourcePlatform::current(),
            migration_dev_namespace: true,
            prefs_path,
            bound_window_id: None,
            parent: None,
            inputs: None,
            _subs: Vec::new(),
            input_subs: Vec::new(),
            d: SettingsTransient {
                save_error: load_err,
                ..Default::default()
            },
        };
        ui.sync_drafts_from_prefs(prefs, false);
        ui
    }

    pub fn draft(&self, field: SettingsInputField) -> &str {
        &self.d.drafts[field.idx()]
    }

    pub fn clear_draft(&mut self, field: SettingsInputField) {
        if !self.d.drafts[field.idx()].is_empty() {
            self.d.drafts[field.idx()].clear();
            self.d.sync_inputs_mask |= field.bit();
        }
    }

    fn set_draft_from_input(&mut self, field: SettingsInputField, raw: String) -> bool {
        let max_len = field.spec().max_len;
        let clamped: String = raw.chars().take(max_len).collect();
        let truncated = raw.chars().count() > max_len;
        if truncated {
            self.d.sync_inputs_mask |= field.bit();
        }
        if self.d.drafts[field.idx()] == clamped {
            return truncated;
        }
        self.d.drafts[field.idx()] = clamped;
        match field {
            SettingsInputField::RemoteHostName | SettingsInputField::RemoteHostAddr => {
                self.d.host_form_error = None;
            }
            SettingsInputField::DoorPort => self.d.door_port_error = None,
            SettingsInputField::DailySpendUsd => self.d.spend_error = None,
            _ => {}
        }
        true
    }

    pub fn select_tab(&mut self, next: SettingsTab) {
        self.clear_draft(SettingsInputField::Search);
        self.d.recording_shortcut_id = None;
        if self.active_tab != next {
            self.d
                .back_stack
                .push((self.active_tab, self.d.sections.selected));
            if self.d.back_stack.len() > 24 {
                self.d.back_stack.remove(0);
            }
            self.d.forward_stack.clear();
            self.active_tab = next;
        }
        self.d.sections = Default::default();
    }

    pub fn step_history(&mut self, forward: bool) {
        let next = if forward {
            self.d.forward_stack.pop()
        } else {
            self.d.back_stack.pop()
        };
        if let Some((tab, anchor)) = next {
            let current = (self.active_tab, self.d.sections.selected);
            if forward {
                self.d.back_stack.push(current);
            } else {
                self.d.forward_stack.push(current);
            }
            self.active_tab = tab;
            if let Some(anchor) = anchor {
                self.reveal(anchor);
            } else {
                self.select_tab(tab);
            }
        }
    }

    /// Handles shortcut chord recording when active; all text inputs use native `InputState`.
    /// Returns `(handled, prefs_dirty)`.
    pub fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        prefs: &mut PersistedSettings,
    ) -> (bool, bool) {
        let Some(action_id) = self.d.recording_shortcut_id.clone() else {
            return (false, false);
        };
        let raw_key = ev.keystroke.key.as_str();
        let norm_key = normalize_hotkey_key_name(raw_key);
        if norm_key == "escape" {
            self.d.recording_shortcut_id = None;
            self.d.shortcut_error = None;
            return (true, false);
        }
        if matches!(
            norm_key.as_str(),
            "shift" | "control" | "ctrl" | "alt" | "option" | "cmd" | "super" | "meta" | "platform"
        ) {
            return (true, false);
        }
        let mods: Vec<String> = [
            (ev.keystroke.modifiers.platform, "cmd"),
            (ev.keystroke.modifiers.control, "ctrl"),
            (ev.keystroke.modifiers.alt, "alt"),
            (ev.keystroke.modifiers.shift, "shift"),
        ]
        .into_iter()
        .filter(|&(on, _)| on)
        .map(|(_, name)| name.to_owned())
        .collect();
        (
            true,
            self.assign_shortcut(prefs, &action_id, mods, norm_key),
        )
    }

    pub(super) fn assign_shortcut(
        &mut self,
        prefs: &mut PersistedSettings,
        action_id: &str,
        mods: Vec<String>,
        norm_key: String,
    ) -> bool {
        let mut spec = GlobalHotkeySpec {
            action_id: action_id.to_owned(),
            display_keys: format_shortcut_display(&mods, &norm_key),
            modifiers: mods,
            key: norm_key,
            hold_flick_supported: action_id == "command_wheel",
        };
        spec.modifiers = spec.normalized_modifiers();
        let mut dirty = false;
        match spec.validate() {
            Ok(()) => {
                let chord = spec.canonical_chord();
                if let Some(existing) = prefs
                    .shortcuts
                    .iter()
                    .find(|s| s.action_id != action_id && s.canonical_chord() == chord)
                {
                    self.d.shortcut_error = Some(format!(
                        "{} is already used by {}.",
                        spec.display_keys,
                        match existing.action_id.as_str() {
                            "command_wheel" => "Radial Command Wheel",
                            "quick_bar" => "Quick Bar",
                            "pop_out_chat" => "Pop Out / Dock Conversation",
                            _ => existing.action_id.as_str(),
                        }
                    ));
                } else {
                    if let Some(slot) = prefs
                        .shortcuts
                        .iter_mut()
                        .find(|s| s.action_id == action_id)
                    {
                        *slot = spec;
                    } else {
                        prefs.shortcuts.push(spec);
                    }
                    self.d.recording_shortcut_id = None;
                    self.d.shortcut_error = None;
                    dirty = true;
                }
            }
            Err(err) => self.d.shortcut_error = Some(err.to_string()),
        }
        dirty
    }

    fn commit_field_draft(&mut self, field: SettingsInputField, value: String, banner: String) {
        self.d.drafts[field.idx()] = value;
        self.d.sync_inputs_mask |= field.bit();
        self.d.status_banner = Some(banner);
    }

    pub fn save_device_label(&mut self, prefs: &mut PersistedSettings) -> bool {
        let t = self.draft(SettingsInputField::DeviceLabel).trim();
        let next: String = if t.is_empty() { "Cloak Desktop" } else { t }
            .chars()
            .take(120)
            .collect();
        prefs.device_label = next.clone();
        self.commit_field_draft(
            SettingsInputField::DeviceLabel,
            next,
            "Saved device label.".into(),
        );
        true
    }

    pub fn save_door_port(&mut self, prefs: &mut PersistedSettings) -> bool {
        match self
            .draft(SettingsInputField::DoorPort)
            .trim()
            .parse::<u16>()
        {
            Ok(port) if port >= 1024 => {
                prefs.door_port = port;
                self.d.door_port_error = None;
                self.commit_field_draft(
                    SettingsInputField::DoorPort,
                    port.to_string(),
                    format!("Applying CloakDoor port localhost:{port} (loopback only)…"),
                );
                true
            }
            _ => {
                self.d.door_port_error =
                    Some("Enter a port between 1024 and 65535 (loopback only).".into());
                false
            }
        }
    }

    pub fn save_daily_spend_cap(&mut self, prefs: &mut PersistedSettings) -> bool {
        match parse_usd_to_micro(self.draft(SettingsInputField::DailySpendUsd).trim()) {
            Some(micros) => {
                prefs.daily_cap_micro_usd = micros;
                self.d.spend_error = None;
                self.commit_field_draft(
                    SettingsInputField::DailySpendUsd,
                    format_micros_input(micros),
                    format!(
                        "Saved daily spend cap ({}).",
                        cloak_ui_kit::format_usd_micros(micros)
                    ),
                );
                true
            }
            None => {
                self.d.spend_error =
                    Some("Enter a valid non-negative USD amount (e.g. 10.00).".into());
                false
            }
        }
    }

    pub fn submit_remote_host(&mut self, prefs: &mut PersistedSettings) -> bool {
        match RemoteHostEntry::validate(
            self.draft(SettingsInputField::RemoteHostName),
            self.host_proto_draft,
            self.draft(SettingsInputField::RemoteHostAddr),
            &prefs.remote_hosts,
        ) {
            Ok(host) => {
                prefs.remote_hosts.push(host);
                self.clear_draft(SettingsInputField::RemoteHostName);
                self.clear_draft(SettingsInputField::RemoteHostAddr);
                self.d.host_form_error = None;
                true
            }
            Err(err) => {
                self.d.host_form_error = Some(err);
                false
            }
        }
    }

    pub fn generate_and_verify_trust_bundle(&mut self, profile: SecurityProfile, release: String) {
        let now = chrono::Utc::now();
        let entry = ReceiptEntry {
            degraded_notice: None,
            destination: "local".into(),
            model_name: "On-device verified posture".into(),
            near_signature: None,
            observation_bounds: None,
            outgoing_text_sha256: "0".repeat(64),
            phala: None,
            prior_turn_count: 0,
            provider_evidence_note: Some("Sample entry for local receipt verification".into()),
            provider_name: "Local".into(),
            receipt_id: ReceiptId::new(Uuid::new_v4()),
            replaced_kinds: Vec::new(),
            replacement_count: 0,
            restored_placeholder_count: 0,
            rewritten_locally: false,
            sent_at: ReceiptTime::new(now),
            spending_detail: "$0.00".into(),
            spending_method: "none".into(),
            transport: "loopback".into(),
            usage: None,
        };
        let build = BuildPosture {
            apple_cd_hash: None,
            apple_team_id: None,
            binary_sha256: None,
            pq_key_fingerprint: None,
            release,
            security_profile: profile_wire_str(profile).into(),
        };
        if let Ok(bundle) = ReceiptBundle::build(vec![entry], build, None, now)
            && let Ok(bytes) = bundle.to_mac_pretty_json()
        {
            self.d.verified_bundle = Some(VerifiedBundleSummary {
                bundle_sha256: bundle.bundle_sha256,
                entry_count: bundle.entries.len(),
                check: verify_receipt_bundle_bytes(&bytes),
                pretty_preview: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
    }

    fn migration_cfg(&self, base_dir: &Path, target_name: &str) -> MigrationExecutionConfig {
        MigrationExecutionConfig {
            source_dir: base_dir.to_path_buf(),
            target_dir: base_dir.with_file_name(target_name),
            platform: self.migration_platform,
            dev_namespace: self.migration_dev_namespace,
            allow_resume: true,
            dry_run_only: true,
        }
    }

    /// Simulated migration preview backed by an isolated synthetic `InMemorySecretVault`.
    pub fn run_simulated_migration_preview(&mut self, base_dir: &Path) {
        let vault = InMemorySecretVault::default();
        if self.d.migration_sim_locked {
            vault.set_locked(true);
        } else {
            for (svc, acct, val) in [
                ("sh.regents.cloak.conversations", "conversations", "32b"),
                ("sh.regents.cloak.near", "near", "present"),
                ("sh.regents.cloak.venice", "venice", "present"),
                (
                    "sh.regents.cloak.wallet",
                    "0x0000000000000000000000000000000000000001",
                    "se",
                ),
            ] {
                let _ = vault.set_secret(svc, acct, val);
            }
        }
        let cfg = self.migration_cfg(base_dir, "cloak-migration-preview-disjoint");
        if let Ok(mut report) = LegacyMigrator::execute_transactional(&cfg, &vault) {
            report.summary =
                "Simulated migration preview (synthetic vault — no host files touched).".into();
            self.d.migration_report_is_simulated = true;
            self.d.migration_report = Some(report);
        }
    }

    /// Read-only dry-run against the real OS secret vault (read-only handle, zero writes).
    pub fn run_real_host_dry_run(&mut self, base_dir: &Path) {
        let cfg = self.migration_cfg(base_dir, "cloak-migration-host-disjoint");
        let report = match self.migration_platform {
            LegacySourcePlatform::MacOs => LegacyMigrator::execute_transactional(
                &cfg,
                &MacOsKeychainVault {
                    is_dev: self.migration_dev_namespace,
                    dev_label: None,
                    use_data_protection: !self.migration_dev_namespace,
                    read_only: true,
                },
            ),
            LegacySourcePlatform::Windows => LegacyMigrator::execute_transactional(
                &cfg,
                &WindowsDpapiVault {
                    base_dir: base_dir.to_path_buf(),
                    read_only: true,
                },
            ),
            LegacySourcePlatform::Linux => LegacyMigrator::execute_transactional(
                &cfg,
                &LinuxOo7SecretVault {
                    collection_label: "default".into(),
                    read_only: true,
                },
            ),
        };
        if let Ok(rep) = report {
            self.d.migration_report_is_simulated = false;
            self.d.migration_report = Some(rep);
        }
    }

    pub fn open_external_link(
        &mut self,
        origin: ExternalConfirmOrigin,
        url: &str,
        offline_session_enforced: bool,
    ) -> Result<ExternalBrowserConfirmState, String> {
        match ExternalBrowserConfirmState::prepare(url, offline_session_enforced) {
            Ok(state) => {
                self.d.pending_external_browser = Some((origin, state.clone()));
                Ok(state)
            }
            Err(err) => {
                if origin == ExternalConfirmOrigin::Settings {
                    self.d.status_banner = Some(err.clone());
                }
                Err(err)
            }
        }
    }

    pub fn restore_defaults(&mut self, prefs: &mut PersistedSettings) -> bool {
        let (onboarding_completed, tour_dismissed) =
            (prefs.onboarding_completed, prefs.tour_dismissed);
        *prefs = PersistedSettings {
            onboarding_completed,
            tour_dismissed,
            model_preferences: Some(Default::default()),
            ..PersistedSettings::default()
        };
        self.sync_drafts_from_prefs(prefs, true);
        self.d.door_port_error = None;
        self.d.spend_error = None;
        self.d.restore_confirm_open = false;
        self.d.status_banner = Some(
            "Settings restored to defaults. Wallets, keys, chats, and local models stay untouched."
                .into(),
        );
        true
    }
}

/// Canonical DB-scoped preference store + per-window transient UI registry +
/// native OS global hotkey backend.
#[derive(Default)]
pub struct SettingsGlobal {
    prefs_by_path: BTreeMap<PathBuf, PersistedSettings>,
    load_error_by_path: BTreeMap<PathBuf, String>,
    windows: BTreeMap<String, SettingsUiState>,
    hotkey_manager: Option<Arc<NativeGlobalHotkeyManager>>,
    hotkey_errors: BTreeMap<String, String>,
}

impl Global for SettingsGlobal {}

impl SettingsGlobal {
    fn prefs_key(db_path: &Path) -> PathBuf {
        db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(settings::FILE_NAME)
    }

    /// Initializes the real native OS global hotkey backend once per GPUI `App` and registers
    /// persisted bindings best-effort (recording any OS conflict honestly instead of hiding it).
    pub fn init_native_hotkeys(
        window_id: &str,
        db_path: &Path,
        cx: &mut App,
    ) -> Option<smol::channel::Receiver<GlobalHotkeyEvent>> {
        let pkey = Self::prefs_key(db_path);
        Self::ensure_app(window_id, db_path, cx);
        if cx.global::<Self>().hotkey_manager.is_some() {
            return None;
        }
        let (tx, rx) = smol::channel::bounded::<GlobalHotkeyEvent>(32);
        let mgr = Arc::new(NativeGlobalHotkeyManager::new(Arc::new(move |ev| {
            let _ = tx.try_send(ev);
        })));
        let initial_shortcuts = cx
            .global::<Self>()
            .prefs_by_path
            .get(&pkey)
            .map(|p| p.shortcuts.clone())
            .unwrap_or_else(default_shortcuts_list);
        let mut errors = BTreeMap::new();
        for spec in &initial_shortcuts {
            if let Err(err) = mgr.rebind_atomic(spec.clone()) {
                errors.insert(spec.action_id.clone(), err.to_string());
            }
        }
        sync_shortcuts_mirror(&initial_shortcuts);
        cx.update_global::<Self, _>(|g, _| {
            g.hotkey_manager = Some(mgr);
            g.hotkey_errors = errors;
        });
        Some(rx)
    }

    pub fn hotkey_backend_status(cx: &App) -> GlobalHotkeyBackendStatus {
        if let Some(mgr) = cx
            .try_global::<Self>()
            .and_then(|g| g.hotkey_manager.as_ref())
        {
            return mgr.status();
        }
        #[cfg(target_os = "macos")]
        {
            GlobalHotkeyBackendStatus {
                scope: cloak_platform::GlobalHotkeyScope::Global,
                backend_label: "macOS Carbon RegisterEventHotKey".into(),
                status_label: "Global (macOS Carbon)".into(),
                detail: "Active across all apps via Carbon RegisterEventHotKey.".into(),
            }
        }
        #[cfg(target_os = "windows")]
        {
            GlobalHotkeyBackendStatus {
                scope: cloak_platform::GlobalHotkeyScope::Global,
                backend_label: "Win32 RegisterHotKey".into(),
                status_label: "Global (Windows Win32)".into(),
                detail: "Active across all desktop windows via Win32 RegisterHotKey.".into(),
            }
        }
        #[cfg(target_os = "linux")]
        {
            let xdg = std::env::var("XDG_SESSION_TYPE").ok();
            let wayland = std::env::var("WAYLAND_DISPLAY").ok();
            let x11 = std::env::var("DISPLAY").ok();
            cloak_platform::linux::detect_linux_hotkey_status_from_env(
                xdg.as_deref(),
                wayland.as_deref(),
                x11.as_deref(),
            )
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            GlobalHotkeyBackendStatus {
                scope: cloak_platform::GlobalHotkeyScope::InAppOnly,
                backend_label: "In-app fallback".into(),
                status_label: "In-app only".into(),
                detail: "Global hotkeys are not implemented on this host OS.".into(),
            }
        }
    }

    pub fn hotkey_registration_errors(cx: &App) -> BTreeMap<String, String> {
        cx.try_global::<Self>()
            .map(|g| g.hotkey_errors.clone())
            .unwrap_or_default()
    }

    pub fn is_recording_shortcut(window_id: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .is_some_and(|ui| ui.d.recording_shortcut_id.is_some())
    }

    /// Intercepts native OS global hotkey events while any Settings window is actively recording
    /// a shortcut so pressing an already-bound chord feeds the recorder instead of summoning
    /// Quick Bar / Command Wheel / Pop-Out over Settings.
    pub fn handle_native_hotkey_while_recording(action_id: &str, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let target: Option<(String, PathBuf, String, Option<WeakEntity<WorkspaceWindow>>)> =
            cx.global::<Self>().windows.iter().find_map(|(wid, ui)| {
                ui.d.recording_shortcut_id.as_ref().map(|rec| {
                    (
                        wid.clone(),
                        ui.prefs_path.clone(),
                        rec.clone(),
                        ui.parent.clone(),
                    )
                })
            });
        let Some((wid, pkey, recording_id, parent)) = target else {
            return false;
        };
        let mut notify_parent = parent;
        cx.update_global::<Self, _>(|g, _| {
            let pressed_spec = g
                .prefs_by_path
                .get(&pkey)
                .and_then(|p| p.shortcuts.iter().find(|s| s.action_id == action_id))
                .cloned();
            if recording_id == action_id {
                if let Some(spec) = pressed_spec {
                    if let Some(mgr) = g.hotkey_manager.clone() {
                        match mgr.rebind_atomic(spec) {
                            Ok(()) => {
                                g.hotkey_errors.remove(action_id);
                                if let Some(ui) = g.windows.get_mut(&wid) {
                                    ui.d.recording_shortcut_id = None;
                                    ui.d.shortcut_error = None;
                                }
                            }
                            Err(err) => {
                                g.hotkey_errors
                                    .insert(action_id.to_owned(), err.to_string());
                                if let Some(ui) = g.windows.get_mut(&wid) {
                                    ui.d.recording_shortcut_id = None;
                                    ui.d.shortcut_error = Some(format!(
                                        "{err} Kept previous working shortcut binding."
                                    ));
                                }
                            }
                        }
                    } else if let Some(ui) = g.windows.get_mut(&wid) {
                        ui.d.recording_shortcut_id = None;
                        ui.d.shortcut_error = None;
                    }
                }
            } else if let Some(ui) = g.windows.get_mut(&wid) {
                let label = pressed_spec
                    .as_ref()
                    .map(|s| s.display_keys.as_str())
                    .unwrap_or(action_id);
                ui.d.shortcut_error = Some(format!(
                    "Shortcut '{label}' is already used by '{action_id}'."
                ));
                if notify_parent.is_none() {
                    notify_parent = ui.parent.clone();
                }
            }
        });
        if let Some(p) = notify_parent {
            cx.defer(move |cx| {
                let _ = p.update(cx, |_, cx| cx.notify());
            });
        }
        true
    }

    pub fn shortcut_display_for(
        window_id: &str,
        db_path: &Path,
        action_id: &str,
        cx: &mut App,
    ) -> String {
        let (_, prefs) = Self::ensure(window_id, db_path, cx);
        prefs
            .shortcuts
            .iter()
            .find(|s| s.action_id == action_id)
            .map(|s| s.display_keys.clone())
            .unwrap_or_else(|| match action_id {
                "quick_bar" => "Quick Bar".into(),
                "command_wheel" => GlobalHotkeySpec::default_command_wheel().display_keys,
                "pop_out_chat" => GlobalHotkeySpec::default_pop_out_chat().display_keys,
                _ => String::new(),
            })
    }

    pub fn match_shortcut_action(
        window_id: &str,
        db_path: &Path,
        keystroke: &Keystroke,
        cx: &mut App,
    ) -> Option<String> {
        let (_, prefs) = Self::ensure(window_id, db_path, cx);
        prefs
            .shortcuts
            .iter()
            .find(|spec| {
                spec.matches_chord(
                    &keystroke.key,
                    keystroke.modifiers.platform,
                    keystroke.modifiers.control,
                    keystroke.modifiers.alt,
                    keystroke.modifiers.shift,
                )
            })
            .map(|spec| spec.action_id.clone())
    }

    pub fn reset_shortcuts_to_defaults(window_id: &str, db_path: &Path, cx: &mut App) -> bool {
        Self::mutate_both_checked(window_id, db_path, cx, |ui, prefs| {
            prefs.shortcuts = default_shortcuts_list();
            ui.d.recording_shortcut_id = None;
            ui.d.shortcut_error = None;
            ui.d.status_banner = Some("Global shortcuts restored to defaults.".into());
            ((), true)
        })
        .1
    }

    fn apply_native_shortcut_update(
        mgr: &NativeGlobalHotkeyManager,
        prev: &[GlobalHotkeySpec],
        next: &[GlobalHotkeySpec],
        errors: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        let changed: Vec<&GlobalHotkeySpec> = next
            .iter()
            .filter(|n| {
                prev.iter()
                    .find(|p| p.action_id == n.action_id)
                    .is_none_or(|p| p.canonical_chord() != n.canonical_chord())
            })
            .collect();
        let removed_any = prev
            .iter()
            .any(|p| !next.iter().any(|n| n.action_id == p.action_id));
        if changed.len() == 1 && !removed_any {
            let target = changed[0];
            mgr.rebind_atomic(target.clone())
                .map_err(|e| e.to_string())?;
            errors.remove(&target.action_id);
            return Ok(());
        }
        if changed.is_empty() && !removed_any && !errors.is_empty() {
            for spec in next {
                if errors.contains_key(&spec.action_id) {
                    mgr.rebind_atomic(spec.clone()).map_err(|e| e.to_string())?;
                    errors.remove(&spec.action_id);
                }
            }
            return Ok(());
        }
        mgr.sync_bindings(next).map_err(|e| e.to_string())?;
        errors.clear();
        Ok(())
    }

    pub fn pending_external_for(
        window_id: &str,
        origin: ExternalConfirmOrigin,
        cx: &App,
    ) -> Option<ExternalBrowserConfirmState> {
        cx.try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .and_then(|u| u.d.pending_external_browser.as_ref())
            .filter(|(orig, _)| *orig == origin)
            .map(|(_, st)| st.clone())
    }

    pub fn clear_external_for(
        window_id: &str,
        db_path: &Path,
        origin: ExternalConfirmOrigin,
        cx: &mut App,
    ) -> bool {
        if Self::pending_external_for(window_id, origin, cx).is_none() {
            return false;
        }
        Self::mutate_ui(window_id, db_path, cx, |s| {
            if s.d
                .pending_external_browser
                .as_ref()
                .is_some_and(|(o, _)| *o == origin)
            {
                s.d.pending_external_browser = None;
            }
        });
        true
    }

    fn ensure_app(window_id: &str, db_path: &Path, cx: &mut App) {
        let pkey = Self::prefs_key(db_path);
        let needs_init = !cx.has_global::<Self>()
            || !cx.global::<Self>().prefs_by_path.contains_key(&pkey)
            || !cx.global::<Self>().windows.contains_key(window_id);
        if needs_init {
            let fh = cx.focus_handle();
            if !cx.has_global::<Self>() {
                cx.set_global(Self::default());
            }
            cx.update_global::<Self, _>(|g, _| {
                if !g.prefs_by_path.contains_key(&pkey) {
                    match load_persisted_settings(&pkey) {
                        Ok(mut loaded) => {
                            ensure_canonical_shortcuts(&mut loaded.shortcuts);
                            sync_shortcuts_mirror(&loaded.shortcuts);
                            g.prefs_by_path.insert(pkey.clone(), loaded);
                            g.load_error_by_path.remove(&pkey);
                        }
                        Err(err) => {
                            let defaults = PersistedSettings::default();
                            sync_shortcuts_mirror(&defaults.shortcuts);
                            g.prefs_by_path.insert(pkey.clone(), defaults);
                            g.load_error_by_path.insert(pkey.clone(), err);
                        }
                    }
                }
                let prefs = g.prefs_by_path.get(&pkey).expect("prefs").clone();
                let load_err = g.load_error_by_path.get(&pkey).cloned();
                g.windows
                    .entry(window_id.to_owned())
                    .or_insert_with(|| SettingsUiState::new(fh, pkey.clone(), &prefs, load_err));
            });
        }
    }

    pub fn ensure<'a>(
        window_id: &str,
        db_path: &Path,
        cx: &'a mut App,
    ) -> (&'a SettingsUiState, &'a PersistedSettings) {
        let pkey = Self::prefs_key(db_path);
        Self::ensure_app(window_id, db_path, cx);
        let g = cx.global::<Self>();
        (
            g.windows.get(window_id).expect("settings ui initialized"),
            g.prefs_by_path
                .get(&pkey)
                .expect("settings prefs initialized"),
        )
    }

    pub(crate) fn read_aloud(db_path: &Path, cx: &App) -> bool {
        cx.try_global::<Self>()
            .and_then(|g| g.prefs_by_path.get(&Self::prefs_key(db_path)))
            .is_some_and(|p| p.local_voice_auto_speak)
    }

    pub(crate) fn hidden_spheres(db_path: &Path, cx: &App) -> Option<BTreeSet<String>> {
        let path = Self::prefs_key(db_path);
        if let Some(g) = cx.try_global::<Self>()
            && !g.load_error_by_path.contains_key(&path)
            && let Some(prefs) = g.prefs_by_path.get(&path)
        {
            return Some(prefs.hidden_spheres.clone());
        }
        // A sparse or otherwise invalid file may still contain usable visibility choices.
        #[derive(Deserialize)]
        struct Visibility {
            #[serde(default, rename = "hiddenSpheres")]
            hidden_spheres: BTreeSet<String>,
        }
        let visibility = settings::read_fields::<Visibility>(&path).ok()??;
        Some(visibility.hidden_spheres)
    }

    pub fn has_load_error(db_path: &Path, cx: &App) -> bool {
        let pkey = Self::prefs_key(db_path);
        cx.try_global::<Self>()
            .is_some_and(|g| g.load_error_by_path.contains_key(&pkey))
    }

    /// Reloads cached preferences from disk after an out-of-band update (such as legacy chat
    /// import seeding `saveChatHistory`) when the cached entry is healthy.
    pub fn reload_if_healthy(db_path: &Path, cx: &mut App) {
        let pkey = Self::prefs_key(db_path);
        let should_reload = cx.try_global::<Self>().is_some_and(|g| {
            g.prefs_by_path.contains_key(&pkey) && !g.load_error_by_path.contains_key(&pkey)
        });
        if !should_reload {
            return;
        }
        let reloaded = load_persisted_settings(&pkey);
        let peers = cx.update_global::<Self, Vec<WeakEntity<WorkspaceWindow>>>(|g, _| {
            if !g.prefs_by_path.contains_key(&pkey) || g.load_error_by_path.contains_key(&pkey) {
                return Vec::new();
            }
            match reloaded {
                Ok(mut loaded) => {
                    ensure_canonical_shortcuts(&mut loaded.shortcuts);
                    sync_shortcuts_mirror(&loaded.shortcuts);
                    g.prefs_by_path.insert(pkey.clone(), loaded);
                    g.windows
                        .values()
                        .filter(|w| w.prefs_path == pkey)
                        .filter_map(|w| w.parent.clone())
                        .collect()
                }
                Err(err) => {
                    g.load_error_by_path.insert(pkey.clone(), err);
                    Vec::new()
                }
            }
        });
        if let Some(prefs) = cx.global::<Self>().prefs_by_path.get(&pkey) {
            prefs.appearance().apply(cx);
        }
        for peer in peers {
            let _ = peer.update(cx, |_, cx| cx.notify());
        }
    }

    pub fn attach_parent_if_missing(
        window_id: &str,
        parent: WeakEntity<WorkspaceWindow>,
        cx: &mut App,
    ) {
        if cx
            .try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .is_some_and(|st| st.parent.is_none())
        {
            cx.update_global::<Self, _>(|g, _| {
                if let Some(st) = g.windows.get_mut(window_id)
                    && st.parent.is_none()
                {
                    st.parent = Some(parent);
                }
            });
        }
    }

    /// Binds `cx.on_window_closed` eviction for `window_id` even before Settings renders.
    pub fn bind_window_close_eviction(
        window_id: &str,
        db_path: &Path,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_app(window_id, db_path, cx);
        let live_win_id = window.window_handle().window_id();
        let needs_bind = cx
            .global::<Self>()
            .windows
            .get(window_id)
            .is_some_and(|st| st.bound_window_id != Some(live_win_id));
        if !needs_bind {
            return;
        }
        let win_key = window_id.to_owned();
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id == live_win_id && cx.has_global::<Self>() {
                let remove_pkey = cx
                    .global::<Self>()
                    .windows
                    .get(&win_key)
                    .filter(|st| st.bound_window_id == Some(closed_id))
                    .map(|st| st.prefs_path.clone());
                if let Some(pkey) = remove_pkey {
                    cx.update_global::<Self, _>(|g, _| {
                        g.windows.remove(&win_key);
                        if !g.windows.values().any(|w| w.prefs_path == pkey) {
                            g.prefs_by_path.remove(&pkey);
                            g.load_error_by_path.remove(&pkey);
                        }
                    });
                }
            }
        });
        cx.update_global::<Self, _>(|g, _| {
            if let Some(st) = g.windows.get_mut(window_id) {
                st.bound_window_id = Some(live_win_id);
                st._subs.push(close_sub);
            }
        });
    }

    /// Consumes the latest typed `CloakDestination` for `window_id` keyed on monotonic `nav_seq`.
    /// Scoped per-window so navigating Window A never hijacks an independent Window B.
    pub fn consume_latest_destination(window_id: &str, db_path: &Path, cx: &mut App) -> bool {
        let Some((seq, dest)) = crate::router::latest_destination_for_window(window_id, cx) else {
            return false;
        };
        Self::ensure_app(window_id, db_path, cx);
        cx.update_global::<Self, bool>(|g, _| {
            let ui = g.windows.get_mut(window_id).expect("ui");
            if seq <= ui.d.last_consumed_nav_seq {
                return false;
            }
            ui.d.last_consumed_nav_seq = seq;
            if let CloakDestination::Settings { sub } = dest {
                ui.select_tab(SettingsTab::from_sub_route(sub));
                true
            } else {
                false
            }
        })
    }

    /// Initializes the native `InputState` widgets, binds `on_window_closed` eviction,
    /// and synchronizes any programmatic draft updates into the live `InputState` entities.
    pub fn ensure_mounted(
        window_id: &str,
        db_path: &Path,
        parent: WeakEntity<WorkspaceWindow>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The owning workspace holds the settings record across panel opens.
        Self::ensure_app(window_id, db_path, cx);
        let needs_inputs = cx
            .global::<Self>()
            .windows
            .get(window_id)
            .is_some_and(|st| st.inputs.is_none());
        if needs_inputs {
            let init_drafts = cx
                .global::<Self>()
                .windows
                .get(window_id)
                .expect("ui")
                .d
                .drafts
                .clone();
            let mut subs = Vec::with_capacity(SettingsInputField::ALL.len());
            let handle = window.window_handle();
            let inputs: SettingsInputs = std::array::from_fn(|ix| {
                let field = SettingsInputField::ALL[ix];
                let spec = field.spec();
                let init = init_drafts[ix].clone();
                let ent = cx.new(|cx| {
                    let mut s =
                        cloak_ui_kit::capped_input(window, cx, spec.placeholder, spec.max_len);
                    if !init.is_empty() {
                        s.set_value(init, window, cx);
                    }
                    s
                });
                let wid = window_id.to_owned();
                let db = db_path.to_path_buf();
                let weak = parent.clone();
                let sub = cx.subscribe(&ent, move |state, ev: &InputEvent, cx| match ev {
                    InputEvent::Change => {
                        let val = state.read(cx).value().to_string();
                        if Self::mutate_ui(&wid, &db, cx, |ui| ui.set_draft_from_input(field, val))
                        {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        let save_fn: Option<
                            fn(&mut SettingsUiState, &mut PersistedSettings) -> bool,
                        > = match field {
                            SettingsInputField::DeviceLabel => {
                                Some(SettingsUiState::save_device_label)
                            }
                            SettingsInputField::DoorPort => Some(SettingsUiState::save_door_port),
                            SettingsInputField::DailySpendUsd => {
                                Some(SettingsUiState::save_daily_spend_cap)
                            }
                            SettingsInputField::RemoteHostAddr => {
                                Some(SettingsUiState::submit_remote_host)
                            }
                            _ => None,
                        };
                        if let Some(save) = save_fn {
                            if matches!(
                                field,
                                SettingsInputField::DoorPort | SettingsInputField::DailySpendUsd
                            ) {
                                let in_break = cloak_ui_kit::break_ui_mode_for(&wid, cx)
                                    != BreakUiMode::Normal;
                                if in_break {
                                    Self::mutate_ui(&wid, &db, cx, |ui| {
                                        ui.d.status_banner = Some(
                                            "BreakUI preview active — real CloakDoor settings unchanged."
                                                .into(),
                                        );
                                    });
                                    let _ = weak.update(cx, |_, cx| cx.notify());
                                    return;
                                }
                                if field == SettingsInputField::DoorPort {
                                    let (applied, saved) =
                                        Self::mutate_both_checked(&wid, &db, cx, |ui, prefs| {
                                            let ok = save(ui, prefs);
                                            (ok.then_some(prefs.door_port), ok)
                                        });
                                    if saved && let Some(port) = applied {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.apply_door_port_from_settings(port, cx);
                                        });
                                    }
                                } else {
                                    let (applied, saved) =
                                        Self::mutate_both_checked(&wid, &db, cx, |ui, prefs| {
                                            let ok = save(ui, prefs);
                                            (ok.then_some(prefs.daily_cap_micro_usd), ok)
                                        });
                                    if saved && let Some(cap) = applied {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.apply_daily_spend_from_settings(cap, cx);
                                        });
                                    }
                                }
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            } else {
                                let (valid,saved) = Self::mutate_both_checked(&wid, &db, cx, |ui, prefs| {
                                    let valid=save(ui,prefs);
                                    (valid,valid)
                                });
                                if field==SettingsInputField::RemoteHostAddr && valid && saved {
                                    cx.defer(move|cx|{
                                        let _=cx.update_window(handle,|_,w,cx|w.close_dialog(cx));
                                    });
                                }
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            }
                        }
                    }
                    _ => {}
                });
                subs.push(sub);
                ent
            });
            cx.update_global::<Self, _>(|g, _| {
                if let Some(st) = g.windows.get_mut(window_id) {
                    st.parent = Some(parent);
                    if st.inputs.is_none() {
                        st.inputs = Some(inputs);
                        st.input_subs = subs;
                    }
                }
            });
        } else {
            cx.update_global::<Self, _>(|g, _| {
                if let Some(st) = g.windows.get_mut(window_id)
                    && st.parent.is_none()
                {
                    st.parent = Some(parent);
                }
            });
        }
        Self::sync_pending_inputs(window_id, window, cx);
        Self::pull_live_inputs(window_id, cx);
    }

    pub(super) fn unmount_panel(window_id: &str, cx: &mut App) {
        Self::pull_live_inputs(window_id, cx);
        if let Some(ui) = cx.global_mut::<Self>().windows.get_mut(window_id) {
            ui.inputs = None;
            ui.input_subs.clear();
            ui.d.sections = Default::default();
            ui.d.recording_shortcut_id = None;
            if matches!(
                ui.d.pending_external_browser,
                Some((ExternalConfirmOrigin::Settings, _))
            ) {
                ui.d.pending_external_browser = None;
            }
        }
    }

    fn pull_live_inputs(window_id: &str, cx: &mut App) {
        let Some((inputs, pending_mask)) = cx
            .try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .and_then(|st| st.inputs.clone().map(|arr| (arr, st.d.sync_inputs_mask)))
        else {
            return;
        };
        let live: Vec<(SettingsInputField, String)> = SettingsInputField::ALL
            .into_iter()
            .filter(|f| (pending_mask & f.bit()) == 0)
            .map(|f| (f, inputs[f.idx()].read(cx).value().to_string()))
            .collect();
        cx.update_global::<Self, _>(|g, _| {
            if let Some(st) = g.windows.get_mut(window_id) {
                for (field, val) in live {
                    st.set_draft_from_input(field, val);
                }
            }
        });
    }

    fn sync_pending_inputs(window_id: &str, window: &mut Window, cx: &mut App) {
        let updates: Vec<(Entity<InputState>, String)> = cx.update_global::<Self, _>(|g, _| {
            let Some(st) = g.windows.get_mut(window_id) else {
                return Vec::new();
            };
            let mask = std::mem::take(&mut st.d.sync_inputs_mask);
            if mask == 0 {
                return Vec::new();
            }
            let Some(inputs) = st.inputs.as_ref() else {
                return Vec::new();
            };
            SettingsInputField::ALL
                .into_iter()
                .filter(|f| (mask & f.bit()) != 0)
                .map(|f| (inputs[f.idx()].clone(), st.draft(f).to_owned()))
                .collect()
        });
        for (ent, desired) in updates {
            if ent.read(cx).value().as_ref() != desired {
                ent.update(cx, |inp, cx| inp.set_value(desired, window, cx));
            }
        }
    }

    pub fn mutate_ui<R>(
        window_id: &str,
        db_path: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut SettingsUiState) -> R,
    ) -> R {
        Self::ensure_app(window_id, db_path, cx);
        cx.update_global::<Self, R>(|g, _| f(g.windows.get_mut(window_id).expect("ui")))
    }

    /// Persists candidate preferences to disk BEFORE committing in memory.
    /// Returns `true` if persisted; `false` if disk write failed (rolled back with `save_error`).
    pub fn mutate_prefs(
        window_id: &str,
        db_path: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut PersistedSettings),
    ) -> bool {
        Self::mutate_both_checked(window_id, db_path, cx, |_, prefs| {
            f(prefs);
            ((), true)
        })
        .1
    }

    pub fn mutate_both_checked<R>(
        window_id: &str,
        db_path: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut SettingsUiState, &mut PersistedSettings) -> (R, bool),
    ) -> (R, bool) {
        let pkey = Self::prefs_key(db_path);
        Self::ensure_app(window_id, db_path, cx);
        Self::pull_live_inputs(window_id, cx);
        let mut appearance = None;
        let (out, saved, peers) = cx
            .update_global::<Self, (R, bool, Vec<WeakEntity<WorkspaceWindow>>)>(|g, _| {
                let prev_prefs = g.prefs_by_path.get(&pkey).expect("prefs").clone();
                let mut candidate = prev_prefs.clone();
                let ui = g.windows.get_mut(window_id).expect("ui");
                let prev_banner = ui.d.status_banner.clone();
                let prev_drafts = ui.d.drafts.clone();
                let prev_mask = ui.d.sync_inputs_mask;
                let prev_recording = ui.d.recording_shortcut_id.clone();
                let (out, dirty) = f(ui, &mut candidate);
                if !dirty {
                    return (out, true, Vec::new());
                }
                if let Some(load_err) = g.load_error_by_path.get(&pkey).cloned() {
                    ui.d.status_banner = prev_banner;
                    ui.d.drafts = prev_drafts;
                    ui.d.sync_inputs_mask = prev_mask;
                    ui.d.recording_shortcut_id = None;
                    ui.d.save_error = Some(load_err);
                    return (out, false, Vec::new());
                }
                let recording_committed =
                    prev_recording.is_some() && ui.d.recording_shortcut_id.is_none();
                let shortcuts_changed = candidate.shortcuts != prev_prefs.shortcuts;
                let retry_errored_hotkey = recording_committed
                    && prev_recording
                        .as_deref()
                        .is_some_and(|aid| g.hotkey_errors.contains_key(aid));
                let sync_hotkeys = shortcuts_changed || retry_errored_hotkey;
                let prev_hotkey_errors = g.hotkey_errors.clone();
                if sync_hotkeys {
                    ensure_canonical_shortcuts(&mut candidate.shortcuts);
                    if let Some(mgr) = g.hotkey_manager.clone() {
                        let mut next_errors = prev_hotkey_errors.clone();
                        if let Err(err) = Self::apply_native_shortcut_update(
                            &mgr,
                            &prev_prefs.shortcuts,
                            &candidate.shortcuts,
                            &mut next_errors,
                        ) {
                            let ui = g.windows.get_mut(window_id).expect("ui");
                            ui.d.status_banner = prev_banner;
                            ui.d.drafts = prev_drafts;
                            ui.d.sync_inputs_mask = prev_mask;
                            ui.d.recording_shortcut_id = None;
                            ui.d.shortcut_error =
                                Some(format!("{err} Kept previous working shortcut binding."));
                            return (out, false, Vec::new());
                        }
                        g.hotkey_errors = next_errors;
                    }
                }
                match save_persisted_settings(&pkey, &prev_prefs, &mut candidate) {
                    Ok(()) => {
                        let next = candidate.appearance();
                        if next != prev_prefs.appearance() {
                            appearance = Some(next);
                        }
                        let old_fields = synced_pref_fields(&prev_prefs);
                        let new_fields = synced_pref_fields(&candidate);
                        if sync_hotkeys {
                            sync_shortcuts_mirror(&candidate.shortcuts);
                        }
                        g.prefs_by_path.insert(pkey.clone(), candidate);
                        g.load_error_by_path.remove(&pkey);
                        let mut peer_parents = Vec::new();
                        for (wid, w) in g.windows.iter_mut() {
                            if w.prefs_path != pkey {
                                continue;
                            }
                            w.d.save_error = None;
                            if wid == window_id {
                                continue;
                            }
                            // Sync clean peer-window drafts without clobbering unsaved local edits.
                            for ((field, old_v), (_, new_v)) in
                                old_fields.iter().zip(new_fields.iter())
                            {
                                if old_v != new_v && w.d.drafts[field.idx()] == *old_v {
                                    w.d.drafts[field.idx()] = new_v.clone();
                                    w.d.sync_inputs_mask |= field.bit();
                                }
                            }
                            if let Some(p) = w.parent.clone() {
                                peer_parents.push(p);
                            }
                        }
                        (out, true, peer_parents)
                    }
                    Err(err) => {
                        if sync_hotkeys {
                            if let Some(mgr) = g.hotkey_manager.clone() {
                                let _ = mgr.sync_bindings(&prev_prefs.shortcuts);
                            }
                            g.hotkey_errors = prev_hotkey_errors;
                        }
                        let ui = g.windows.get_mut(window_id).expect("ui");
                        ui.d.status_banner = prev_banner;
                        ui.d.drafts = prev_drafts;
                        ui.d.sync_inputs_mask = prev_mask;
                        ui.d.save_error = Some(format!(
                            "Could not save settings ({err}). Previous saved values remain active."
                        ));
                        (out, false, Vec::new())
                    }
                }
            });
        if let Some(next) = appearance {
            next.apply(cx);
        }
        if !peers.is_empty() {
            cx.defer(move |cx| {
                for peer in peers {
                    let _ = peer.update(cx, |_, cx| cx.notify());
                }
            });
        }
        (out, saved)
    }

    pub fn on_posture_change(profile_wire: &str, offline: bool, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        cx.update_global::<Self, _>(|g, _| {
            for ui in g.windows.values_mut() {
                ui.d.quick_bar.clamp_route(profile_wire, offline);
                if offline || profile_wire == "localOnly" {
                    ui.d.pack_notice = None;
                }
                if offline && let Some((_, ext)) = ui.d.pending_external_browser.as_mut() {
                    ext.clamp_for_offline(true);
                }
            }
        });
    }

    pub fn test_notif_seq(window_id: &str, cx: &App) -> Option<u64> {
        cx.try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .map(|u| u.d.test_notif_seq)
    }

    pub fn on_hard_lock(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|g, _| {
                for ui in g.windows.values_mut() {
                    ui.d.chrome_manager.hide_all_for_lock();
                    ui.d.quick_bar.dismiss_and_purge(&mut ui.d.chrome_manager);
                    ui.d.tripwire_hud
                        .block_all_on_lock(&mut ui.d.chrome_manager);
                    ui.d.popout_chat.close_on_lock(&mut ui.d.chrome_manager);
                    ui.d.pending_external_browser = None;
                    ui.d.recording_shortcut_id = None;
                    ui.d.sections = Default::default();
                    ui.d.restore_confirm_open = false;
                    ui.d.test_notif_seq = ui.d.test_notif_seq.saturating_add(1);
                    ui.d.drafts = Default::default();
                    ui.d.live_host_filter = None;
                    ui.d.sync_inputs_mask = 0;
                    ui.inputs = None;
                    ui.d.feedback = Default::default();
                    ui.d.show_proofs = false;
                    ui.d.verified_bundle = None;
                    ui.d.migration_report = None;
                    ui.d.status_banner = None;
                    ui.d.save_error = None;
                    ui.d.last_notification_test = None;
                    ui.d.chrome_preview_notice = None;
                    ui.d.pack_notice = None;
                }
            });
        }
        super::tabs_system::invalidate_all_kv_toggle_state(cx);
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
    }
}

pub fn effective_remote_hosts(mode: BreakUiMode, live: &[RemoteHostEntry]) -> Vec<RemoteHostEntry> {
    let mk = |id: String, name: String, protocol, addr: String, models, note: Option<&str>| {
        RemoteHostEntry {
            id,
            name,
            protocol,
            address: addr,
            detected_models: models,
            first_model_id: None,
            status_note: note.map(str::to_owned),
        }
    };
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![mk(
            "break-one-host".into(),
            "Mac Studio".into(),
            RemoteHostProtocol::Https,
            "https://studio.tailnet.ts.net:11434".into(),
            Some(1),
            None,
        )],
        BreakUiMode::WorstCase => vec![
            mk(
                "break-worst-1".into(),
                "Aleksandra Wiśniewska-Kowalczyk — EU Research GPU Cluster (Primary)".into(),
                RemoteHostProtocol::Https,
                "https://bartholomew.fitzgerald-node-01.northwind-industries-holdings.example.com:11434/v1/chat/completions".into(),
                Some(1284),
                Some("Verified over HTTPS · 中文 / Tiếng Việt / العربية check"),
            ),
            mk(
                "break-worst-2".into(),
                "Jo".into(),
                RemoteHostProtocol::Ssh,
                "ops@gpu-bastion-02.internal-cluster.northwind-holdings.example.com".into(),
                Some(1),
                Some("SSH tunnel target — forward localhost:11434"),
            ),
            mk(
                "break-worst-3".into(),
                "Local Loopback Fallback".into(),
                RemoteHostProtocol::Http,
                "http://127.0.0.1:11434".into(),
                Some(0),
                None,
            ),
        ],
        BreakUiMode::Huge => (0..1050usize)
            .map(|i| {
                mk(
                    format!("break-huge-{i}"),
                    format!("Inference Node #{:04}", i + 1),
                    if i % 3 == 0 {
                        RemoteHostProtocol::Ssh
                    } else {
                        RemoteHostProtocol::Https
                    },
                    format!("https://node-{:04}.cluster.internal.example.com:11434", i + 1),
                    Some((i % 7) + 1),
                    None,
                )
            })
            .collect(),
    }
}

#[derive(Debug, Clone)]
pub struct EffectiveFormalSpecRow {
    pub title: String,
    pub engine: String,
    pub scope: String,
    pub summary: String,
}

pub fn effective_formal_spec_rows(mode: BreakUiMode) -> (String, Vec<EffectiveFormalSpecRow>) {
    let cat = formal_verification_catalog();
    let headline = format!(
        "{} TLA+ models ({} configs) · {} Z3 checks · {} Lean 4 theorems · {} trace checks",
        cat.tla_model_count,
        cat.tla_config_count,
        cat.z3_evaluated_count,
        cat.lean4_theorem_count,
        cat.trace_conformance_check_count
    );
    let mut rows: Vec<EffectiveFormalSpecRow> = cat
        .state_machines
        .into_iter()
        .chain(cat.containment_policies)
        .chain(cat.lean4_models)
        .map(|item| EffectiveFormalSpecRow {
            title: item.title,
            engine: item.engine,
            scope: item.scope,
            summary: item.summary,
        })
        .collect();
    match mode {
        BreakUiMode::Normal => (headline, rows),
        BreakUiMode::Empty => ("0 specs loaded (BreakUI Empty)".into(), Vec::new()),
        BreakUiMode::One => {
            rows.truncate(1);
            ("1 spec loaded (BreakUI One)".into(), rows)
        }
        BreakUiMode::WorstCase => {
            if let Some(first) = rows.first_mut() {
                first.title =
                    "Aleksandra Wiśniewska-Kowalczyk · Multi-Rail Cross-Domain Policy Verification"
                        .into();
                first.summary = concat!(
                    "Verifies sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 ",
                    "under 320px narrow panes without overflow."
                )
                .into();
            }
            (headline, rows)
        }
        BreakUiMode::Huge => {
            let base = if rows.is_empty() {
                vec![EffectiveFormalSpecRow {
                    title: "Fallback Verification Model".into(),
                    engine: "TLA+".into(),
                    scope: "Design-time".into(),
                    summary: "Synthetic stress row when catalog is empty.".into(),
                }]
            } else {
                rows.clone()
            };
            while rows.len() < 1050 {
                let idx = rows.len();
                let t = &base[idx % base.len()];
                rows.push(EffectiveFormalSpecRow {
                    title: format!("{} · Trace #{:04}", t.title, idx + 1),
                    engine: t.engine.clone(),
                    scope: t.scope.clone(),
                    summary: t.summary.clone(),
                });
            }
            (format!("{headline} · BreakUI 1,050 virtualized rows"), rows)
        }
    }
}

/// Exact integer micro-USD decimal formatter for editable inputs (never converts via `f64`).
pub fn format_micros_input(micros: u64) -> String {
    let whole = micros / 1_000_000;
    let frac = micros % 1_000_000;
    if frac.is_multiple_of(10_000) {
        format!("{whole}.{:02}", frac / 10_000)
    } else {
        let mut s = format!("{frac:06}");
        while s.len() > 2 && s.ends_with('0') {
            s.pop();
        }
        format!("{whole}.{s}")
    }
}

pub fn profile_wire_str(profile: SecurityProfile) -> &'static str {
    match profile {
        SecurityProfile::LocalOnly => "localOnly",
        SecurityProfile::AnonCloud => "anonCloud",
        SecurityProfile::PrivateCloud => "privateCloud",
    }
}

fn format_shortcut_display(mods: &[String], key: &str) -> String {
    let parts: Vec<&str> = mods
        .iter()
        .map(|m| match m.as_str() {
            "cmd" | "super" | "meta" if cfg!(target_os = "macos") => "⌘",
            "cmd" | "super" | "meta" if cfg!(target_os = "windows") => "Win+",
            "cmd" | "super" | "meta" => "Super+",
            "ctrl" if cfg!(target_os = "macos") => "⌃",
            "ctrl" => "Ctrl+",
            "alt" if cfg!(target_os = "macos") => "⌥",
            "alt" => "Alt+",
            "shift" if cfg!(target_os = "macos") => "⇧",
            "shift" => "Shift+",
            other => other,
        })
        .collect();
    let k = if key.eq_ignore_ascii_case("space") {
        "Space".into()
    } else {
        key.to_ascii_uppercase()
    };
    format!("{}{}", parts.join(""), k)
}

fn load_persisted_settings(path: &Path) -> Result<PersistedSettings, String> {
    settings::read(path)
        .and_then(|file| decode_settings(&file).map_err(Into::into))
        .map_err(|err| format!("Cloak couldn’t load settings-prefs.json ({err}). Repair or restore the file before saving changes."))
}

fn decode_settings(file: &settings::SettingsFile) -> serde_json::Result<PersistedSettings> {
    let mut prefs = if file.other.is_empty() {
        PersistedSettings::default()
    } else if file.save_chat_history.is_some() && !file.other.contains_key("schemaVersion") {
        // Legacy imports can predate the full UI schema.
        let mut defaults = serde_json::to_value(PersistedSettings::default())?;
        for (key, value) in &file.other {
            defaults[key] = value.clone();
        }
        serde_json::from_value(defaults)?
    } else {
        serde_json::from_value(Value::Object(file.other.clone()))?
    };
    prefs.save_chat_history = file.save_chat_history.unwrap_or(false);
    Ok(prefs)
}

fn save_persisted_settings(
    path: &Path,
    previous: &PersistedSettings,
    prefs: &mut PersistedSettings,
) -> std::io::Result<()> {
    settings::update(path, |file| {
        let current = decode_settings(file)?;
        // Import may have seeded history while this window was editing another field.
        if previous.save_chat_history == prefs.save_chat_history {
            prefs.save_chat_history = current.save_chat_history;
        }
        file.save_chat_history = Some(prefs.save_chat_history);
        let Value::Object(fields) = serde_json::to_value(&*prefs)? else {
            unreachable!("PersistedSettings is a struct");
        };
        file.other.extend(fields);
        Ok(true)
    })?;
    Ok(())
}

pub fn receipt_schema_version_label() -> String {
    format!("v{RECEIPT_SCHEMA_VERSION}")
}

fn validate_http_addr(
    addr: &str,
    lower: &str,
    scheme: &str,
    other: &str,
) -> Result<String, String> {
    let other_prefix = format!("{other}://");
    if lower.starts_with(&other_prefix) || lower.starts_with("ssh://") {
        return Err(format!(
            "Address scheme must match {}.",
            scheme.to_ascii_uppercase()
        ));
    }
    let own_prefix = format!("{scheme}://");
    let rest = if lower.starts_with(&own_prefix) {
        &addr[own_prefix.len()..]
    } else {
        addr
    };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    if auth.is_empty() || auth.contains('@') {
        return Err(format!(
            "Enter a valid {} host without embedded credentials.",
            scheme.to_ascii_uppercase()
        ));
    }
    Ok(format!("{scheme}://{rest}"))
}
