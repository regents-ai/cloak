//! Declarative 10-tab Settings schema, DB-scoped shared preferences + per-window UI state,
//! search index, persist-before-commit atomic storage, native `InputState` registry, and BreakUI fixtures.

use super::SettingsAnchor;
use crate::state::AbortSlot;
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::parse_usd_to_micro;
use cloak_core::trust_bundle::{
    BuildPosture, RECEIPT_SCHEMA_VERSION, ReceiptBundle, ReceiptBundleCheck, ReceiptEntry,
    ReceiptId, ReceiptTime, formal_verification_catalog, verify_receipt_bundle_bytes,
};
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
use cloak_ui_kit::{AgentDetailsSpec, BreakUiMode, ElementTier, pipe_parse};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Entity, FocusHandle, Global, KeyDownEvent,
    Keystroke, Subscription, WeakEntity, Window, WindowId,
};
use serde::{Deserialize, Serialize};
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
    if let Ok(mut g) = shortcuts_mirror().write() {
        *g = shortcuts.to_vec();
    }
}

fn chord_matches(spec: &GlobalHotkeySpec, k: &Keystroke) -> bool {
    let m = k.modifiers;
    spec.matches_chord(&k.key, m.platform, m.control, m.alt, m.shift)
}

pub fn mirror_matches_any_shortcut(k: &Keystroke) -> bool {
    shortcuts_mirror()
        .read()
        .is_ok_and(|g| g.iter().any(|s| chord_matches(s, k)))
}

macro_rules! labeled_pref_enum {
    ($name:ident { $($var:ident => $lbl:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($var,)+ }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$var,)+];
            pub const fn label(self) -> &'static str { match self { $(Self::$var => $lbl,)+ } }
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

const TAB_ROWS: &[&str] = &[
    concat!(
        "settings-tab-general|General|Global privacy profile, updates, display locale, launch, and wallet boundaries.|",
        "settings.general|Single global SecurityProfile + Offline Session authority"
    ),
    concat!(
        "settings-tab-remote-hosts|Remote Hosts|Connect HTTP, HTTPS, or SSH-tunneled inference hosts across your devices.|",
        "settings.remote_hosts|Loopback always allowed; non-loopback requires PrivateCloud & online"
    ),
    concat!(
        "settings-tab-interface|Interface|Appearance, surface material, sidebar layout, and workspace pane density.|",
        "settings.interface|Local presentation preferences only"
    ),
    concat!(
        "settings-tab-themes|Themes|Choose a light palette, a dark palette and an accent for controls.|",
        "settings.themes|Local appearance preferences"
    ),
    concat!(
        "settings-tab-shortcuts|Shortcuts|Record global hotkeys for Quick Bar, Command Wheel, and pop-out windows.|",
        "settings.shortcuts|Global hotkey bindings validated against reserved OS chords"
    ),
    concat!(
        "settings-tab-notifications|Notifications|Redacted OS notification categories, sound, and alert delivery tests.|",
        "settings.notifications|Strictly redacted OS notifications (zero secrets or prompt text)"
    ),
    concat!(
        "settings-tab-status-proofs|Status & Proofs|Live posture, canonical Trust & Proofs verification, and formal verification catalog.|",
        "settings.status_proofs|Dynamic FormalVerificationCatalog + canonical ReceiptBundle SHA-256"
    ),
    concat!(
        "settings-tab-advanced|Advanced|CloakDoor port, spend caps, Agent Tooltips, runtime packs, and diagnostics.|",
        "settings.advanced|CloakDoor port, exact micro-USD SpendGuard, categorized runtime packs"
    ),
    concat!(
        "settings-tab-developer|Developer|BreakUI stress fixtures, lossless migration inspector, and shell chrome controls.|",
        "settings.developer|Dev-only BreakUiMode toggle, read-only migrator, cached Chrome handles"
    ),
    concat!(
        "settings-tab-feedback|Feedback|Secret-scrubbed bug reports, redacted diagnostics, and external support links.|",
        "settings.feedback|ScrubEngine secret stripping + ExternalBrowserConfirm gating"
    ),
];

fn tab_metas() -> &'static [TabMeta] {
    static METAS: OnceLock<Vec<TabMeta>> = OnceLock::new();
    METAS.get_or_init(|| {
        TAB_ROWS
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                let mut it = raw.split('|');
                let (id, title, subtitle, element_id, boundary) = (
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                );
                TabMeta {
                    id,
                    title,
                    subtitle,
                    agent: AgentDetailsSpec {
                        element_id,
                        tier: ElementTier::Surface,
                        boundary,
                        mcp_tools: if i == 0 { &["cloak_status"] } else { &[] },
                    },
                }
            })
            .collect()
    })
}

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

    pub fn meta(self) -> &'static TabMeta {
        &tab_metas()[self as usize]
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

pub type SearchHit = (
    &'static str,
    &'static str,
    &'static str,
    SettingsAnchor,
    &'static str,
);

const SEARCH_ROWS: &[&str] = &[
    "search.profile|Connections & Security Profile|Choose Local only, Anon only or All modes|connections|security profile local anon cloud",
    "search.offline|Offline Session|Pause network connections and remote hosts|offline|security network cloud strict",
    "search.tor|Tor|Check proxy status and manage the Connected Apps server|tor|connections privacy onion",
    "search.firewall|Firewall|Inspect the current level and open firewall rules|firewall|rules secrets security",
    concat!(
        "search.verification|Verification|Check the app signature and compare the installed build|",
        "verification|proofs hash checksum binary compare"
    ),
    concat!(
        "search.paranoid|Paranoid Mode|Use Anon only with Tor, cover traffic, and prompt rewriting|",
        "paranoid-mode|paranoid mode tor cover rewrite ephemeral high security"
    ),
    concat!(
        "search.updates|Signed Software Updates|Paused automatically with Local only, Anon only, or Offline Session|",
        "updates|update sparkle channel version pq"
    ),
    concat!(
        "search.locale|Display Locale & Number Formatting|Presentation-only decimal separators for en-US, de-DE, and fr-FR|",
        "locale|locale decimal language number"
    ),
    concat!(
        "search.history|Launch at Login & Save Chat History|Start in tray/menu bar and control whether chats persist encrypted on disk|",
        "history|login startup history ephemeral save dock menu bar app icon"
    ),
    concat!(
        "search.voice|Read aloud|Use Supertonic 3 to read new answers on this device|",
        "voice|speech voice english answer download read aloud supertonic"
    ),
    concat!(
        "search.remote|Remote Hosts & SSH Tunnels|Add LAN, Tailscale, or SSH-forwarded OpenAI/Ollama servers|",
        "remote-hosts|remote host ssh ollama tailscale server"
    ),
    concat!(
        "search.interface|Appearance, Surface Style & Density|Switch Auto/Light/Dark, Classic/Glass style, sidebar, and Compact panes|",
        "appearance|auto light dark appearance color scheme classic glass tint ",
        "customize sidebar always show collapse pane comfortable compact density"
    ),
    concat!(
        "search.themes|Light & Dark Surface Themes|Independent Light and Dark reading palettes with accent tinting|",
        "themes|theme color palette tint default warm paper coastal linen alpine crisp contrast abyssal slate warm charcoal oled midnight"
    ),
    concat!(
        "search.shortcuts|Global Hotkeys & Shortcut Recorder|Configure Quick Bar, 6-Sector Command Wheel, and Pop-Out Chat|",
        "shortcuts|shortcut hotkey recorder quick bar wheel popout"
    ),
    concat!(
        "search.notifications|Notification Categories & Sound|Control redacted security, download, chat reply, and Work banners|",
        "notifications|notification alerts sound banner bell"
    ),
    concat!(
        "search.proofs|Trust & Proofs Bundle & Formal Catalog|",
        "Verify canonical SHA-256 receipt bundles and inspect formal verification specs|",
        "proofs|proof trust receipt tla z3 lean formal status fingerprint apple signature release key compare terminal commands"
    ),
    concat!(
        "search.port|CloakDoor Localhost Port|Configure the loopback port used by Connected Apps (default 8742)|",
        "port|port 8742 localhost door incognito connected apps server"
    ),
    concat!(
        "search.cover|Tor Cover Traffic|Bounded random public page fetches over isolated Tor circuits|",
        "cover-traffic|cover traffic tor decoy circuit noise"
    ),
    concat!(
        "search.rewriter|Prompt Rewriter|Local grammar-constrained prompt rewording before cloud dispatch|",
        "prompt-rewriter|prompt rewriter reword grammar stylometry review automatic"
    ),
    concat!(
        "search.spend|Spend Guard Daily & Per-Call Caps|Exact integer micro-USD daily, monthly, and per-call limits|",
        "spend|spend cap budget usd limit"
    ),
    concat!(
        "search.models|Models|Free memory, NEAR hardware check, Venice Anonymous and encrypted KV cache|",
        "models|memory timeout idle hardware proof venice kv shred"
    ),
    concat!(
        "search.tooltips|Show Agent Tooltips|Opt-in hover popovers, Element IDs, CLI commands, endpoints, and MCP tools for agents|",
        "agent-tooltips|agent tooltip mcp element copy hover cli endpoint"
    ),
    concat!(
        "search.onboarding|Replay Onboarding & Tour|Reopen the Welcome to Cloak walkthrough and inline Route Tour examples|",
        "onboarding|onboarding welcome tour walkthrough first run guide"
    ),
    concat!(
        "search.packs|Categorized Optional Runtime Packs|Local AI, Private Cloud & Sealed Sandbox, and Private Money packs|",
        "runtime-packs|runtime pack vm tor zcash aztec mlx"
    ),
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    concat!(
        "search.breakui|BreakUI Worst-Case Stress Toggle|Switch Live, Worst case, Empty, One, and 1,000-row virtualized datasets|",
        "breakui|breakui worst stress developer 1000 narrow"
    ),
    concat!(
        "search.migration|Lossless Legacy Migration Dry-Run Inspector|",
        "Inspect macOS Keychain/.conversation or Win/Linux SQLite without mutating data|",
        "migration|migration keychain sqlite rollback legacy upgrade"
    ),
    concat!(
        "search.chrome|Shell Chrome & 6-Sector Command Wheel|Inspect cached transient window reuse, Tray hero, and Offline wheel gating|",
        "chrome|tray wheel chrome hud tripwire metal"
    ),
    concat!(
        "search.feedback|Feedback, Secret Scrubbing & Support|Scrub secrets locally before copying feedback or redacted diagnostics|",
        "feedback|feedback bug scrub patchbay github diagnostics"
    ),
];

fn search_index() -> &'static [SearchHit] {
    static INDEX: OnceLock<Vec<SearchHit>> = OnceLock::new();
    INDEX.get_or_init(|| {
        SEARCH_ROWS
            .iter()
            .map(|raw| {
                let mut it = raw.split('|');
                let (id, title, sub, slug, kw) = (
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                );
                (
                    id,
                    title,
                    sub,
                    SettingsAnchor::from_slug(slug).expect("slug"),
                    kw,
                )
            })
            .collect()
    })
}

pub fn search_settings(query: &str) -> Vec<&'static SearchHit> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    search_index()
        .iter()
        .filter(|(_, _, _, a, _)| cloak_ui_kit::SHOW_BREAK_UI || *a != SettingsAnchor::BreakUi)
        .filter(|(_, t, sub, a, kw)| {
            t.to_ascii_lowercase().contains(&q)
                || sub.to_ascii_lowercase().contains(&q)
                || a.tab().meta().title.to_ascii_lowercase().contains(&q)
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
        let after = ["https://", "http://", "ssh://"]
            .into_iter()
            .find_map(|p| lower.strip_prefix(p))
            .unwrap_or(&lower);
        let auth = after.split(['/', '?', '#']).next().unwrap_or("");
        let hp = if self.protocol == RemoteHostProtocol::Ssh {
            auth.rsplit_once('@').map_or(auth, |(_, h)| h)
        } else if auth.contains('@') {
            return false;
        } else {
            auth
        };
        let host = hp
            .strip_prefix('[')
            .map_or_else(|| hp.split(':').next(), |r| r.split(']').next())
            .unwrap_or("");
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
        let norm = match protocol {
            RemoteHostProtocol::Https => validate_http_addr(addr, &lower, "https", "http")?,
            RemoteHostProtocol::Http => validate_http_addr(addr, &lower, "http", "https")?,
            RemoteHostProtocol::Ssh => {
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    return Err("Address scheme must match SSH.".into());
                }
                let t = if lower.starts_with("ssh://") {
                    &addr[6..]
                } else {
                    addr
                };
                if t.is_empty() || t.starts_with('-') {
                    return Err("SSH target cannot be empty or start with '-'.".into());
                }
                t.to_owned()
            }
        };
        let key = norm.trim_end_matches('/').to_ascii_lowercase();
        if existing
            .iter()
            .any(|h| h.address.trim_end_matches('/').to_ascii_lowercase() == key)
        {
            return Err("This host address is already added.".into());
        }
        let clean = name.trim();
        Ok(Self {
            id: format!("host-{}", Uuid::new_v4().simple()),
            name: if clean.is_empty() { &norm } else { clean }
                .chars()
                .take(120)
                .collect(),
            protocol,
            address: norm,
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
                private_cloud_sandbox_subtitle(),
            ),
            Self::PrivateMoney => (
                "Private Money (Opt-in · Over Tor)",
                "Downloads strictly over Tor so your opt-in is not linked to your home IP.",
            ),
        }
    }
}

fn private_cloud_sandbox_subtitle() -> &'static str {
    use cloak_desktop_service::domains::workspace_agent::execution_guest::{
        ExecutionBackendDescriptor, ExecutionHostBackendKind, current_host_has_execution_backend,
    };
    if !current_host_has_execution_backend() {
        return if cfg!(target_os = "macos") {
            concat!(
                "Orbio runs on all hosts; isolated Linux guest checks are not supported on Intel ",
                "macOS (file review, apply, and undo stay available everywhere)."
            )
        } else {
            concat!(
                "Orbio runs on all hosts; isolated Linux guest checks are not supported on this ",
                "architecture (file review, apply, and undo stay available everywhere)."
            )
        };
    }
    match ExecutionBackendDescriptor::current().kind {
        ExecutionHostBackendKind::MacOsVirtualizationFramework => concat!(
            "Optional isolation runtimes for Sealed Agent Box, zkAPI, or Orbio ",
            "(Apple Silicon macOS uses Virtualization.framework)."
        ),
        ExecutionHostBackendKind::LinuxKvmFirecracker => concat!(
            "Orbio runs on all hosts; Linux x86_64/aarch64 isolated checks use KVM/Firecracker ",
            "once a matching pinned guest pack is staged (file review, apply, and undo stay available everywhere)."
        ),
        ExecutionHostBackendKind::WindowsHyperVHcs => concat!(
            "Orbio runs on all hosts; Windows 11 x64 isolated checks use Hyper-V HCS once a ",
            "matching pinned guest pack and helper are staged (file review, apply, and undo stay available everywhere)."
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AsyncSlot {
    KvToggle = 0,
    Verification = 1,
    NotifTest = 2,
    Feedback = 3,
    RestoreDoor = 4,
}

#[derive(Default)]
pub(super) struct SlotState {
    pub seq: u64,
    pub pending: bool,
    pub abort: AbortSlot,
}

impl SlotState {
    pub fn bump(&mut self, pending: bool) -> (u64, AbortSlot) {
        self.seq = self.seq.saturating_add(1);
        self.pending = pending;
        (self.seq, self.abort.clone())
    }

    pub fn invalidate(&mut self) {
        self.seq = self.seq.saturating_add(1);
        self.pending = false;
        self.abort.abort_now();
    }
}

/// Sensitive/ephemeral per-window UI state wiped wholesale on hard lock.
#[derive(Default)]
pub struct LockClearedState {
    pub(super) sections: super::sections::Sections,
    pub drafts: [String; INPUT_SPECS.len()],
    pub host_form_error: Option<String>,
    pub(super) live_host_filter: Option<String>,
    pub recording_shortcut_id: Option<String>,
    pub shortcut_error: Option<String>,
    pub last_notification_test: Option<(&'static str, String)>,
    pub verified_bundle: Option<VerifiedBundleSummary>,
    pub door_port_error: Option<String>,
    pub spend_error: Option<String>,
    pub restore_confirm_open: bool,
    pub show_proofs: bool,
    pub pack_notice: Option<String>,
    pub migration_report: Option<MigrationRunReport>,
    pub chrome_preview_notice: Option<String>,
    pub(super) feedback: super::feedback::Draft,
    pub pending_external_browser: Option<(ExternalConfirmOrigin, ExternalBrowserConfirmState)>,
    pub status_banner: Option<String>,
    pub save_error: Option<String>,
    pub sync_inputs_mask: u8,
}

#[derive(Default)]
pub struct SettingsTransient {
    pub(super) async_slots: [SlotState; 5],
    pub back_stack: Vec<(SettingsTab, Option<SettingsAnchor>)>,
    pub forward_stack: Vec<(SettingsTab, Option<SettingsAnchor>)>,
    pub narrow_preview_320: bool,
    pub show_technical: bool,
    pub(super) verification: super::verification::Verification,
    pub(super) show_commands: bool,
    pub(super) login_item: cloak_platform::LoginItem,
    pub expanded_packs: BTreeSet<RuntimePackGroup>,
    pub migration_sim_locked: bool,
    pub migration_report_is_simulated: bool,
    pub chrome_manager: TransientWindowManager,
    pub quick_bar: QuickBarModel,
    pub tripwire_hud: TripwireHudController,
    pub popout_chat: PopOutChatState,
    pub last_consumed_nav_seq: u64,
    pub l: LockClearedState,
}

impl std::ops::Deref for SettingsTransient {
    type Target = LockClearedState;
    fn deref(&self) -> &Self::Target {
        &self.l
    }
}

impl std::ops::DerefMut for SettingsTransient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.l
    }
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

fn synced_pref_fields(p: &PersistedSettings) -> [(SettingsInputField, String); 3] {
    [
        (SettingsInputField::DeviceLabel, p.device_label.clone()),
        (SettingsInputField::DoorPort, p.door_port.to_string()),
        (
            SettingsInputField::DailySpendUsd,
            format_micros_input(p.daily_cap_micro_usd),
        ),
    ]
}

impl SettingsUiState {
    fn sync_drafts_from_prefs(&mut self, prefs: &PersistedSettings, mark_sync: bool) {
        for (field, val) in synced_pref_fields(prefs) {
            self.d.l.drafts[field.idx()] = val;
            if mark_sync {
                self.d.l.sync_inputs_mask |= field.bit();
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
                l: LockClearedState {
                    save_error: load_err,
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        ui.sync_drafts_from_prefs(prefs, false);
        ui
    }

    pub fn draft(&self, field: SettingsInputField) -> &str {
        &self.d.l.drafts[field.idx()]
    }

    pub fn clear_draft(&mut self, field: SettingsInputField) {
        if !self.d.l.drafts[field.idx()].is_empty() {
            self.d.l.drafts[field.idx()].clear();
            self.d.l.sync_inputs_mask |= field.bit();
        }
    }

    fn set_draft_from_input(&mut self, field: SettingsInputField, raw: String) -> bool {
        let max = field.spec().max_len;
        let clamped: String = raw.chars().take(max).collect();
        let trunc = raw.chars().count() > max;
        if trunc {
            self.d.l.sync_inputs_mask |= field.bit();
        }
        if self.d.l.drafts[field.idx()] == clamped {
            return trunc;
        }
        self.d.l.drafts[field.idx()] = clamped;
        match field {
            SettingsInputField::RemoteHostName | SettingsInputField::RemoteHostAddr => {
                self.d.l.host_form_error = None
            }
            SettingsInputField::DoorPort => self.d.l.door_port_error = None,
            SettingsInputField::DailySpendUsd => self.d.l.spend_error = None,
            _ => {}
        }
        true
    }

    pub fn select_tab(&mut self, next: SettingsTab) {
        self.clear_draft(SettingsInputField::Search);
        self.d.l.recording_shortcut_id = None;
        if self.active_tab != next {
            self.d
                .back_stack
                .push((self.active_tab, self.d.l.sections.selected));
            if self.d.back_stack.len() > 24 {
                self.d.back_stack.remove(0);
            }
            self.d.forward_stack.clear();
            self.active_tab = next;
        }
        self.d.l.sections = Default::default();
    }

    pub fn step_history(&mut self, forward: bool) {
        let next = if forward {
            self.d.forward_stack.pop()
        } else {
            self.d.back_stack.pop()
        };
        if let Some((tab, anchor)) = next {
            let cur = (self.active_tab, self.d.l.sections.selected);
            if forward {
                self.d.back_stack.push(cur);
            } else {
                self.d.forward_stack.push(cur);
            }
            self.active_tab = tab;
            if let Some(a) = anchor {
                self.reveal(a);
            } else {
                self.select_tab(tab);
            }
        }
    }

    pub fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        prefs: &mut PersistedSettings,
    ) -> (bool, bool) {
        let Some(action_id) = self.d.l.recording_shortcut_id.clone() else {
            return (false, false);
        };
        let norm_key = normalize_hotkey_key_name(ev.keystroke.key.as_str());
        if norm_key == "escape" {
            self.d.l.recording_shortcut_id = None;
            self.d.l.shortcut_error = None;
            return (true, false);
        }
        if matches!(
            norm_key.as_str(),
            "shift" | "control" | "ctrl" | "alt" | "option" | "cmd" | "super" | "meta" | "platform"
        ) {
            return (true, false);
        }
        let m = ev.keystroke.modifiers;
        let mods = [
            (m.platform, "cmd"),
            (m.control, "ctrl"),
            (m.alt, "alt"),
            (m.shift, "shift"),
        ]
        .into_iter()
        .filter(|&(on, _)| on)
        .map(|(_, n)| n.to_owned())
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
        if let Err(err) = spec.validate() {
            self.d.l.shortcut_error = Some(err.to_string());
            return false;
        }
        let chord = spec.canonical_chord();
        if let Some(ex) = prefs
            .shortcuts
            .iter()
            .find(|s| s.action_id != action_id && s.canonical_chord() == chord)
        {
            let title = match ex.action_id.as_str() {
                "command_wheel" => "Radial Command Wheel",
                "quick_bar" => "Quick Bar",
                "pop_out_chat" => "Pop Out / Dock Conversation",
                other => other,
            };
            self.d.l.shortcut_error =
                Some(format!("{} is already used by {title}.", spec.display_keys));
            return false;
        }
        if let Some(slot) = prefs
            .shortcuts
            .iter_mut()
            .find(|s| s.action_id == action_id)
        {
            *slot = spec;
        } else {
            prefs.shortcuts.push(spec);
        }
        self.d.l.recording_shortcut_id = None;
        self.d.l.shortcut_error = None;
        true
    }

    fn commit_field(&mut self, field: SettingsInputField, value: String, banner: String) {
        self.d.l.drafts[field.idx()] = value;
        self.d.l.sync_inputs_mask |= field.bit();
        self.d.l.status_banner = Some(banner);
    }

    pub(super) fn save_input_field(
        &mut self,
        field: SettingsInputField,
        prefs: &mut PersistedSettings,
    ) -> bool {
        match field {
            SettingsInputField::DeviceLabel => {
                let t = self.draft(field).trim();
                let next: String = if t.is_empty() { "Cloak Desktop" } else { t }
                    .chars()
                    .take(120)
                    .collect();
                prefs.device_label = next.clone();
                self.commit_field(field, next, "Saved device label.".into());
                true
            }
            SettingsInputField::DoorPort => match self.draft(field).trim().parse::<u16>() {
                Ok(port) if port >= 1024 => {
                    prefs.door_port = port;
                    self.d.l.door_port_error = None;
                    self.commit_field(
                        field,
                        port.to_string(),
                        format!("Applying CloakDoor port localhost:{port} (loopback only)…"),
                    );
                    true
                }
                _ => {
                    self.d.l.door_port_error =
                        Some("Enter a port between 1024 and 65535 (loopback only).".into());
                    false
                }
            },
            SettingsInputField::DailySpendUsd => match parse_usd_to_micro(self.draft(field).trim())
            {
                Some(micros) => {
                    prefs.daily_cap_micro_usd = micros;
                    self.d.l.spend_error = None;
                    let msg = format!(
                        "Saved daily spend cap ({}).",
                        cloak_ui_kit::format_usd_micros(micros)
                    );
                    self.commit_field(field, format_micros_input(micros), msg);
                    true
                }
                None => {
                    self.d.l.spend_error =
                        Some("Enter a valid non-negative USD amount (e.g. 10.00).".into());
                    false
                }
            },
            SettingsInputField::RemoteHostAddr => match RemoteHostEntry::validate(
                self.draft(SettingsInputField::RemoteHostName),
                self.host_proto_draft,
                self.draft(field),
                &prefs.remote_hosts,
            ) {
                Ok(host) => {
                    prefs.remote_hosts.push(host);
                    self.clear_draft(SettingsInputField::RemoteHostName);
                    self.clear_draft(field);
                    self.d.l.host_form_error = None;
                    true
                }
                Err(err) => {
                    self.d.l.host_form_error = Some(err);
                    false
                }
            },
            _ => false,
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
        if let Ok(b) = ReceiptBundle::build(vec![entry], build, None, now)
            && let Ok(bytes) = b.to_mac_pretty_json()
        {
            self.d.l.verified_bundle = Some(VerifiedBundleSummary {
                bundle_sha256: b.bundle_sha256,
                entry_count: b.entries.len(),
                check: verify_receipt_bundle_bytes(&bytes),
                pretty_preview: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
    }

    pub fn run_migration_dry_run(&mut self, base_dir: &Path, simulated: bool) {
        let target = if simulated {
            "cloak-migration-preview-disjoint"
        } else {
            "cloak-migration-host-disjoint"
        };
        let cfg = MigrationExecutionConfig {
            source_dir: base_dir.to_path_buf(),
            target_dir: base_dir.with_file_name(target),
            platform: self.migration_platform,
            dev_namespace: self.migration_dev_namespace,
            allow_resume: true,
            dry_run_only: true,
        };
        let rep = if simulated {
            let vault = InMemorySecretVault::default();
            if self.d.migration_sim_locked {
                vault.set_locked(true);
            } else {
                for (s, a, v) in [
                    ("sh.regents.cloak.conversations", "conversations", "32b"),
                    ("sh.regents.cloak.near", "near", "present"),
                    ("sh.regents.cloak.venice", "venice", "present"),
                    (
                        "sh.regents.cloak.wallet",
                        "0x0000000000000000000000000000000000000001",
                        "se",
                    ),
                ] {
                    let _ = vault.set_secret(s, a, v);
                }
            }
            LegacyMigrator::execute_transactional(&cfg, &vault).map(|mut r| {
                r.summary =
                    "Simulated migration preview (synthetic vault — no host files touched).".into();
                r
            })
        } else {
            match self.migration_platform {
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
            }
        };
        if let Ok(r) = rep {
            self.d.migration_report_is_simulated = simulated;
            self.d.l.migration_report = Some(r);
        }
    }

    pub fn open_external_link(
        &mut self,
        origin: ExternalConfirmOrigin,
        url: &str,
        offline: bool,
    ) -> Result<ExternalBrowserConfirmState, String> {
        match ExternalBrowserConfirmState::prepare(url, offline) {
            Ok(state) => {
                self.d.l.pending_external_browser = Some((origin, state.clone()));
                Ok(state)
            }
            Err(err) => {
                if origin == ExternalConfirmOrigin::Settings {
                    self.d.l.status_banner = Some(err.clone());
                }
                Err(err)
            }
        }
    }

    pub fn restore_defaults(&mut self, prefs: &mut PersistedSettings) -> bool {
        let (done, tour) = (prefs.onboarding_completed, prefs.tour_dismissed);
        *prefs = PersistedSettings {
            onboarding_completed: done,
            tour_dismissed: tour,
            model_preferences: Some(Default::default()),
            ..Default::default()
        };
        self.sync_drafts_from_prefs(prefs, true);
        self.d.l.door_port_error = None;
        self.d.l.spend_error = None;
        self.d.l.restore_confirm_open = false;
        self.d.l.status_banner = Some(
            "Settings restored to defaults. Wallets, keys, chats, and local models stay untouched."
                .into(),
        );
        true
    }
}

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
    fn prefs_key(db: &Path) -> PathBuf {
        db.parent()
            .unwrap_or_else(|| Path::new("."))
            .join("settings-prefs.json")
    }

    fn win<'a>(cx: &'a App, id: &str) -> Option<&'a SettingsUiState> {
        cx.try_global::<Self>().and_then(|g| g.windows.get(id))
    }

    fn with_win<R>(cx: &mut App, id: &str, f: impl FnOnce(&mut SettingsUiState) -> R) -> Option<R> {
        cx.has_global::<Self>()
            .then(|| cx.update_global::<Self, _>(|g, _| g.windows.get_mut(id).map(f)))
            .flatten()
    }

    fn apply_loaded(&mut self, pkey: &PathBuf, res: Result<PersistedSettings, String>) -> bool {
        match res {
            Ok(mut loaded) => {
                ensure_canonical_shortcuts(&mut loaded.shortcuts);
                sync_shortcuts_mirror(&loaded.shortcuts);
                self.prefs_by_path.insert(pkey.clone(), loaded);
                self.load_error_by_path.remove(pkey);
                true
            }
            Err(err) => {
                self.prefs_by_path.entry(pkey.clone()).or_insert_with(|| {
                    let d = PersistedSettings::default();
                    sync_shortcuts_mirror(&d.shortcuts);
                    d
                });
                self.load_error_by_path.insert(pkey.clone(), err);
                false
            }
        }
    }

    pub(super) fn bump_slot(
        wid: &str,
        db: &Path,
        slot: AsyncSlot,
        pending: bool,
        cx: &mut App,
    ) -> (u64, AbortSlot) {
        Self::mutate_ui(wid, db, cx, |ui| {
            ui.d.async_slots[slot as usize].bump(pending)
        })
    }

    pub(super) fn slot_gen(wid: &str, slot: AsyncSlot, cx: &App) -> Option<u64> {
        Self::win(cx, wid).map(|ui| ui.d.async_slots[slot as usize].seq)
    }

    pub(super) fn is_slot_pending(wid: &str, slot: AsyncSlot, cx: &App) -> bool {
        Self::win(cx, wid).is_some_and(|ui| ui.d.async_slots[slot as usize].pending)
    }

    pub(super) fn finish_slot_if_current(
        wid: &str,
        slot: AsyncSlot,
        expected: u64,
        cx: &mut App,
    ) -> bool {
        Self::with_win(cx, wid, |ui| {
            let s = &mut ui.d.async_slots[slot as usize];
            if s.seq != expected {
                return false;
            }
            s.pending = false;
            true
        })
        .unwrap_or(false)
    }

    pub(super) fn invalidate_slot(wid: &str, slot: AsyncSlot, cx: &mut App) {
        Self::with_win(cx, wid, |ui| ui.d.async_slots[slot as usize].invalidate());
    }

    pub fn init_native_hotkeys(
        wid: &str,
        db: &Path,
        cx: &mut App,
    ) -> Option<smol::channel::Receiver<GlobalHotkeyEvent>> {
        let pkey = Self::prefs_key(db);
        Self::ensure_app(wid, db, cx);
        if cx.global::<Self>().hotkey_manager.is_some() {
            return None;
        }
        let (tx, rx) = smol::channel::bounded(32);
        let mgr = Arc::new(NativeGlobalHotkeyManager::new(Arc::new(move |ev| {
            let _ = tx.try_send(ev);
        })));
        let initial = cx
            .global::<Self>()
            .prefs_by_path
            .get(&pkey)
            .map_or_else(default_shortcuts_list, |p| p.shortcuts.clone());
        let mut errors = BTreeMap::new();
        for spec in &initial {
            if let Err(err) = mgr.rebind_atomic(spec.clone()) {
                errors.insert(spec.action_id.clone(), err.to_string());
            }
        }
        sync_shortcuts_mirror(&initial);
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
            let env = |k| std::env::var(k).ok();
            cloak_platform::linux::detect_linux_hotkey_status_from_env(
                env("XDG_SESSION_TYPE").as_deref(),
                env("WAYLAND_DISPLAY").as_deref(),
                env("DISPLAY").as_deref(),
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

    pub fn is_recording_shortcut(wid: &str, cx: &App) -> bool {
        Self::win(cx, wid).is_some_and(|ui| ui.d.l.recording_shortcut_id.is_some())
    }

    pub fn handle_native_hotkey_while_recording(action_id: &str, cx: &mut App) -> bool {
        let Some((wid, pkey, rec_id, mut notify)) = cx.try_global::<Self>().and_then(|g| {
            g.windows.iter().find_map(|(w, ui)| {
                ui.d.l.recording_shortcut_id.as_ref().map(|r| {
                    (
                        w.clone(),
                        ui.prefs_path.clone(),
                        r.clone(),
                        ui.parent.clone(),
                    )
                })
            })
        }) else {
            return false;
        };
        cx.update_global::<Self, _>(|g, _| {
            let pressed = g
                .prefs_by_path
                .get(&pkey)
                .and_then(|p| p.shortcuts.iter().find(|s| s.action_id == action_id))
                .cloned();
            if rec_id == action_id {
                let err_msg =
                    pressed.and_then(|spec| match g.hotkey_manager.clone()?.rebind_atomic(spec) {
                        Ok(()) => {
                            g.hotkey_errors.remove(action_id);
                            None
                        }
                        Err(e) => {
                            g.hotkey_errors.insert(action_id.to_owned(), e.to_string());
                            Some(format!("{e} Kept previous working shortcut binding."))
                        }
                    });
                if let Some(ui) = g.windows.get_mut(&wid) {
                    ui.d.l.recording_shortcut_id = None;
                    ui.d.l.shortcut_error = err_msg;
                }
            } else if let Some(ui) = g.windows.get_mut(&wid) {
                let lbl = pressed
                    .as_ref()
                    .map_or(action_id, |s| s.display_keys.as_str());
                ui.d.l.shortcut_error = Some(format!(
                    "Shortcut '{lbl}' is already used by '{action_id}'."
                ));
                if notify.is_none() {
                    notify = ui.parent.clone();
                }
            }
        });
        if let Some(p) = notify {
            cx.defer(move |cx| {
                let _ = p.update(cx, |_, cx| cx.notify());
            });
        }
        true
    }

    pub fn shortcut_display_for(wid: &str, db: &Path, id: &str, cx: &mut App) -> String {
        Self::ensure(wid, db, cx)
            .1
            .shortcuts
            .iter()
            .find(|s| s.action_id == id)
            .map(|s| s.display_keys.clone())
            .unwrap_or_else(|| match id {
                "quick_bar" => "Quick Bar".into(),
                "command_wheel" => GlobalHotkeySpec::default_command_wheel().display_keys,
                "pop_out_chat" => GlobalHotkeySpec::default_pop_out_chat().display_keys,
                _ => String::new(),
            })
    }

    pub fn match_shortcut_action(
        wid: &str,
        db: &Path,
        ks: &Keystroke,
        cx: &mut App,
    ) -> Option<String> {
        Self::ensure(wid, db, cx)
            .1
            .shortcuts
            .iter()
            .find(|s| chord_matches(s, ks))
            .map(|s| s.action_id.clone())
    }

    pub fn reset_shortcuts_to_defaults(wid: &str, db: &Path, cx: &mut App) -> bool {
        Self::mutate_both_checked(wid, db, cx, |ui, prefs| {
            prefs.shortcuts = default_shortcuts_list();
            ui.d.l.recording_shortcut_id = None;
            ui.d.l.shortcut_error = None;
            ui.d.l.status_banner = Some("Global shortcuts restored to defaults.".into());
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
        let changed: Vec<_> = next
            .iter()
            .filter(|n| {
                prev.iter()
                    .find(|p| p.action_id == n.action_id)
                    .is_none_or(|p| p.canonical_chord() != n.canonical_chord())
            })
            .collect();
        let removed = prev
            .iter()
            .any(|p| !next.iter().any(|n| n.action_id == p.action_id));
        if changed.len() == 1 && !removed {
            mgr.rebind_atomic(changed[0].clone())
                .map_err(|e| e.to_string())?;
            errors.remove(&changed[0].action_id);
            return Ok(());
        }
        if changed.is_empty() && !removed && !errors.is_empty() {
            for s in next {
                if errors.contains_key(&s.action_id) {
                    mgr.rebind_atomic(s.clone()).map_err(|e| e.to_string())?;
                    errors.remove(&s.action_id);
                }
            }
            return Ok(());
        }
        mgr.sync_bindings(next).map_err(|e| e.to_string())?;
        errors.clear();
        Ok(())
    }

    pub fn pending_external_for(
        wid: &str,
        origin: ExternalConfirmOrigin,
        cx: &App,
    ) -> Option<ExternalBrowserConfirmState> {
        Self::win(cx, wid)
            .and_then(|u| u.d.l.pending_external_browser.as_ref())
            .filter(|(o, _)| *o == origin)
            .map(|(_, st)| st.clone())
    }

    pub fn clear_external_for(
        wid: &str,
        db: &Path,
        origin: ExternalConfirmOrigin,
        cx: &mut App,
    ) -> bool {
        if Self::pending_external_for(wid, origin, cx).is_none() {
            return false;
        }
        Self::mutate_ui(wid, db, cx, |s| {
            if s.d
                .l
                .pending_external_browser
                .as_ref()
                .is_some_and(|(o, _)| *o == origin)
            {
                s.d.l.pending_external_browser = None;
            }
        });
        true
    }

    fn ensure_app(wid: &str, db: &Path, cx: &mut App) {
        let pkey = Self::prefs_key(db);
        if cx
            .try_global::<Self>()
            .is_some_and(|g| g.prefs_by_path.contains_key(&pkey) && g.windows.contains_key(wid))
        {
            return;
        }
        let fh = cx.focus_handle();
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.update_global::<Self, _>(|g, _| {
            if !g.prefs_by_path.contains_key(&pkey) {
                g.apply_loaded(&pkey, load_persisted_settings(&pkey));
            }
            let (prefs, err) = (
                g.prefs_by_path[&pkey].clone(),
                g.load_error_by_path.get(&pkey).cloned(),
            );
            g.windows
                .entry(wid.to_owned())
                .or_insert_with(|| SettingsUiState::new(fh, pkey.clone(), &prefs, err));
        });
    }

    pub fn ensure<'a>(
        wid: &str,
        db: &Path,
        cx: &'a mut App,
    ) -> (&'a SettingsUiState, &'a PersistedSettings) {
        let pkey = Self::prefs_key(db);
        Self::ensure_app(wid, db, cx);
        let g = cx.global::<Self>();
        (&g.windows[wid], &g.prefs_by_path[&pkey])
    }

    pub(crate) fn read_aloud(db: &Path, cx: &App) -> bool {
        cx.try_global::<Self>()
            .and_then(|g| g.prefs_by_path.get(&Self::prefs_key(db)))
            .is_some_and(|p| p.local_voice_auto_speak)
    }

    pub fn has_load_error(db: &Path, cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|g| g.load_error_by_path.contains_key(&Self::prefs_key(db)))
    }

    pub fn reload_if_healthy(db: &Path, cx: &mut App) {
        let pkey = Self::prefs_key(db);
        if !cx.try_global::<Self>().is_some_and(|g| {
            g.prefs_by_path.contains_key(&pkey) && !g.load_error_by_path.contains_key(&pkey)
        }) {
            return;
        }
        let reloaded = load_persisted_settings(&pkey);
        let peers = cx.update_global::<Self, Vec<WeakEntity<WorkspaceWindow>>>(|g, _| {
            if !g.prefs_by_path.contains_key(&pkey)
                || g.load_error_by_path.contains_key(&pkey)
                || !g.apply_loaded(&pkey, reloaded)
            {
                return Vec::new();
            }
            g.windows
                .values()
                .filter(|w| w.prefs_path == pkey)
                .filter_map(|w| w.parent.clone())
                .collect()
        });
        if let Some(p) = cx.global::<Self>().prefs_by_path.get(&pkey) {
            p.appearance().apply(cx);
        }
        for peer in peers {
            let _ = peer.update(cx, |_, cx| cx.notify());
        }
    }

    pub fn attach_parent_if_missing(wid: &str, parent: WeakEntity<WorkspaceWindow>, cx: &mut App) {
        if Self::win(cx, wid).is_some_and(|st| st.parent.is_none()) {
            Self::with_win(cx, wid, |st| {
                if st.parent.is_none() {
                    st.parent = Some(parent);
                }
            });
        }
    }

    pub fn bind_window_close_eviction(wid: &str, db: &Path, window: &mut Window, cx: &mut App) {
        Self::ensure_app(wid, db, cx);
        let live_id = window.window_handle().window_id();
        if !Self::win(cx, wid).is_some_and(|st| st.bound_window_id != Some(live_id)) {
            return;
        }
        let win_key = wid.to_owned();
        let sub = cx.on_window_closed(move |cx, closed| {
            if closed == live_id
                && let Some(pkey) = Self::win(cx, &win_key)
                    .filter(|st| st.bound_window_id == Some(closed))
                    .map(|st| st.prefs_path.clone())
            {
                cx.update_global::<Self, _>(|g, _| {
                    g.windows.remove(&win_key);
                    if !g.windows.values().any(|w| w.prefs_path == pkey) {
                        g.prefs_by_path.remove(&pkey);
                        g.load_error_by_path.remove(&pkey);
                    }
                });
            }
        });
        Self::with_win(cx, wid, |st| {
            st.bound_window_id = Some(live_id);
            st._subs.push(sub);
        });
    }

    pub fn consume_latest_destination(wid: &str, db: &Path, cx: &mut App) -> bool {
        let Some((seq, dest)) = crate::router::latest_destination_for_window(wid, cx) else {
            return false;
        };
        Self::mutate_ui(wid, db, cx, |ui| {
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

    pub fn ensure_mounted(
        wid: &str,
        db: &Path,
        parent: WeakEntity<WorkspaceWindow>,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_app(wid, db, cx);
        if Self::win(cx, wid).is_some_and(|st| st.inputs.is_none()) {
            let init_drafts = cx.global::<Self>().windows[wid].d.l.drafts.clone();
            let mut subs = Vec::with_capacity(SettingsInputField::ALL.len());
            let handle = window.window_handle();
            let inputs: SettingsInputs = std::array::from_fn(|ix| {
                let (field, init) = (SettingsInputField::ALL[ix], init_drafts[ix].clone());
                let spec = field.spec();
                let ent = cx.new(|cx| {
                    let mut s =
                        cloak_ui_kit::capped_input(window, cx, spec.placeholder, spec.max_len);
                    if !init.is_empty() {
                        s.set_value(init, window, cx);
                    }
                    s
                });
                let (w_id, db_p, weak) = (wid.to_owned(), db.to_path_buf(), parent.clone());
                subs.push(cx.subscribe(&ent, move |st, ev: &InputEvent, cx| match ev {
                    InputEvent::Change => {
                        let v = st.read(cx).value().to_string();
                        if Self::mutate_ui(&w_id, &db_p, cx, |ui| ui.set_draft_from_input(field, v))
                        {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        }
                    }
                    InputEvent::PressEnter { .. }
                        if matches!(
                            field,
                            SettingsInputField::DeviceLabel
                                | SettingsInputField::DoorPort
                                | SettingsInputField::DailySpendUsd
                                | SettingsInputField::RemoteHostAddr
                        ) =>
                    {
                        let _ = cx.update_window(handle, |_, w, cx| {
                            let _ = weak.update(cx, |ws, cx| {
                                ws.commit_settings_field(field, w, cx);
                            });
                        });
                    }
                    _ => {}
                }));
                ent
            });
            Self::with_win(cx, wid, |st| {
                st.parent = Some(parent);
                if st.inputs.is_none() {
                    st.inputs = Some(inputs);
                    st.input_subs = subs;
                }
            });
        } else {
            Self::attach_parent_if_missing(wid, parent, cx);
        }
        Self::sync_pending_inputs(wid, window, cx);
        Self::pull_live_inputs(wid, cx);
    }

    pub(super) fn unmount_panel(wid: &str, cx: &mut App) {
        Self::pull_live_inputs(wid, cx);
        Self::with_win(cx, wid, |ui| {
            ui.inputs = None;
            ui.input_subs.clear();
            ui.d.l.sections = Default::default();
            ui.d.l.recording_shortcut_id = None;
            if matches!(
                ui.d.l.pending_external_browser,
                Some((ExternalConfirmOrigin::Settings, _))
            ) {
                ui.d.l.pending_external_browser = None;
            }
        });
    }

    fn pull_live_inputs(wid: &str, cx: &mut App) {
        let Some((inputs, mask)) = Self::win(cx, wid)
            .and_then(|st| st.inputs.clone().map(|a| (a, st.d.l.sync_inputs_mask)))
        else {
            return;
        };
        let live: Vec<_> = SettingsInputField::ALL
            .into_iter()
            .filter(|f| (mask & f.bit()) == 0)
            .map(|f| (f, inputs[f.idx()].read(cx).value().to_string()))
            .collect();
        Self::with_win(cx, wid, |st| {
            for (f, v) in live {
                st.set_draft_from_input(f, v);
            }
        });
    }

    fn sync_pending_inputs(wid: &str, window: &mut Window, cx: &mut App) {
        let updates = Self::with_win(cx, wid, |st| {
            let mask = std::mem::take(&mut st.d.l.sync_inputs_mask);
            let Some(inputs) = (mask != 0).then_some(st.inputs.as_ref()).flatten() else {
                return Vec::new();
            };
            SettingsInputField::ALL
                .into_iter()
                .filter(|f| (mask & f.bit()) != 0)
                .map(|f| (inputs[f.idx()].clone(), st.draft(f).to_owned()))
                .collect()
        })
        .unwrap_or_default();
        for (ent, desired) in updates {
            if ent.read(cx).value().as_ref() != desired {
                ent.update(cx, |inp, cx| inp.set_value(desired, window, cx));
            }
        }
    }

    pub fn mutate_ui<R>(
        wid: &str,
        db: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut SettingsUiState) -> R,
    ) -> R {
        Self::ensure_app(wid, db, cx);
        cx.update_global::<Self, R>(|g, _| f(g.windows.get_mut(wid).expect("ui")))
    }

    pub fn mutate_both_checked<R>(
        wid: &str,
        db: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut SettingsUiState, &mut PersistedSettings) -> (R, bool),
    ) -> (R, bool) {
        let pkey = Self::prefs_key(db);
        Self::ensure_app(wid, db, cx);
        Self::pull_live_inputs(wid, cx);
        let mut appearance = None;
        let (out, saved, peers) = cx.update_global::<Self, (R, bool, Vec<WeakEntity<WorkspaceWindow>>)>(|g, _| {
            let prev = g.prefs_by_path[&pkey].clone();
            let mut cand = prev.clone();
            let ui = g.windows.get_mut(wid).expect("ui");
            let rb = (ui.d.l.status_banner.clone(), ui.d.l.drafts.clone(), ui.d.l.sync_inputs_mask);
            let prev_rec = ui.d.l.recording_shortcut_id.clone();
            let (out, dirty) = f(ui, &mut cand);
            if !dirty {
                return (out, true, Vec::new());
            }
            let restore = |ui: &mut SettingsUiState, rb: (Option<String>, [String; 7], u8)| {
                (ui.d.l.status_banner, ui.d.l.drafts, ui.d.l.sync_inputs_mask) = rb;
            };
            if let Some(load_err) = g.load_error_by_path.get(&pkey).cloned() {
                restore(ui, rb);
                ui.d.l.recording_shortcut_id = None;
                ui.d.l.save_error = Some(format!(
                    "Settings file could not be loaded ({load_err}). \
                     Refusing to overwrite it with defaults; repair or restore settings-prefs.json first."
                ));
                return (out, false, Vec::new());
            }
            let retry_err = prev_rec.is_some()
                && ui.d.l.recording_shortcut_id.is_none()
                && prev_rec.as_deref().is_some_and(|a| g.hotkey_errors.contains_key(a));
            let sync_hk = cand.shortcuts != prev.shortcuts || retry_err;
            let prev_hk_err = g.hotkey_errors.clone();
            if sync_hk {
                ensure_canonical_shortcuts(&mut cand.shortcuts);
                if let Some(mgr) = g.hotkey_manager.clone() {
                    let mut next_err = prev_hk_err.clone();
                    if let Err(err) = Self::apply_native_shortcut_update(&mgr, &prev.shortcuts, &cand.shortcuts, &mut next_err) {
                        let ui = g.windows.get_mut(wid).expect("ui");
                        restore(ui, rb);
                        ui.d.l.recording_shortcut_id = None;
                        ui.d.l.shortcut_error = Some(format!("{err} Kept previous working shortcut binding."));
                        return (out, false, Vec::new());
                    }
                    g.hotkey_errors = next_err;
                }
            }
            match save_persisted_settings(&pkey, &cand) {
                Ok(()) => {
                    let next_app = cand.appearance();
                    if next_app != prev.appearance() { appearance = Some(next_app); }
                    let (old_f, new_f) = (synced_pref_fields(&prev), synced_pref_fields(&cand));
                    if sync_hk { sync_shortcuts_mirror(&cand.shortcuts); }
                    g.prefs_by_path.insert(pkey.clone(), cand);
                    g.load_error_by_path.remove(&pkey);
                    let mut peers = Vec::new();
                    for (id, w) in g.windows.iter_mut().filter(|(_, w)| w.prefs_path == pkey) {
                        w.d.l.save_error = None;
                        if id == wid { continue; }
                        for ((f, ov), (_, nv)) in old_f.iter().zip(new_f.iter()) {
                            if ov != nv && w.d.l.drafts[f.idx()] == *ov {
                                w.d.l.drafts[f.idx()] = nv.clone();
                                w.d.l.sync_inputs_mask |= f.bit();
                            }
                        }
                        if let Some(p) = w.parent.clone() { peers.push(p); }
                    }
                    (out, true, peers)
                }
                Err(err) => {
                    if sync_hk {
                        if let Some(mgr) = g.hotkey_manager.clone() { let _ = mgr.sync_bindings(&prev.shortcuts); }
                        g.hotkey_errors = prev_hk_err;
                    }
                    let ui = g.windows.get_mut(wid).expect("ui");
                    restore(ui, rb);
                    ui.d.l.save_error = Some(format!("Could not save settings ({err}). Previous saved values remain active."));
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
                    ui.d.l.pack_notice = None;
                }
                if offline && let Some((_, ext)) = ui.d.l.pending_external_browser.as_mut() {
                    ext.clamp_for_offline(true);
                }
                if matches!(
                    ui.d.verification,
                    super::verification::Verification::Reading
                ) {
                    ui.d.verification = super::verification::Verification::Idle;
                    ui.d.async_slots[AsyncSlot::Verification as usize].invalidate();
                }
            }
        });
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
                    for slot in &mut ui.d.async_slots {
                        slot.invalidate();
                    }
                    ui.inputs = None;
                    ui.d.l = LockClearedState::default();
                    if matches!(
                        ui.d.verification,
                        super::verification::Verification::Reading
                    ) {
                        ui.d.verification = super::verification::Verification::Idle;
                    }
                }
            });
        }
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
    }
}

const WORST_HOSTS: &[&str] = &[
    concat!(
        "break-worst-1|Aleksandra Wiśniewska-Kowalczyk — EU Research GPU Cluster (Primary)|https|",
        "https://bartholomew.fitzgerald-node-01.northwind-industries-holdings.example.com:11434/v1/chat/completions|",
        "1284|Verified over HTTPS · 中文 / Tiếng Việt / العربية check"
    ),
    "break-worst-2|Jo|ssh|ops@gpu-bastion-02.internal-cluster.northwind-holdings.example.com|1|SSH tunnel target — forward localhost:11434",
    "break-worst-3|Local Loopback Fallback|http|http://127.0.0.1:11434|0|",
];

pub fn effective_remote_hosts(mode: BreakUiMode, live: &[RemoteHostEntry]) -> Vec<RemoteHostEntry> {
    let parse_row = |p: &[&str]| RemoteHostEntry {
        id: p[0].into(),
        name: p[1].into(),
        protocol: match p[2] {
            "ssh" => RemoteHostProtocol::Ssh,
            "http" => RemoteHostProtocol::Http,
            _ => RemoteHostProtocol::Https,
        },
        address: p[3].into(),
        detected_models: p[4].parse().ok(),
        first_model_id: None,
        status_note: (!p[5].is_empty()).then(|| p[5].into()),
    };
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => pipe_parse(
            &["break-one-host|Mac Studio|https|https://studio.tailnet.ts.net:11434|1|"],
            6,
            parse_row,
        ),
        BreakUiMode::WorstCase => pipe_parse(WORST_HOSTS, 6, parse_row),
        BreakUiMode::Huge => (0..1050usize)
            .map(|i| RemoteHostEntry {
                id: format!("break-huge-{i}"),
                name: format!("Inference Node #{:04}", i + 1),
                protocol: if i % 3 == 0 {
                    RemoteHostProtocol::Ssh
                } else {
                    RemoteHostProtocol::Https
                },
                address: format!(
                    "https://node-{:04}.cluster.internal.example.com:11434",
                    i + 1
                ),
                detected_models: Some((i % 7) + 1),
                first_model_id: None,
                status_note: None,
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
    let mut rows: Vec<_> = cat
        .state_machines
        .into_iter()
        .chain(cat.containment_policies)
        .chain(cat.lean4_models)
        .map(|i| EffectiveFormalSpecRow {
            title: i.title,
            engine: i.engine,
            scope: i.scope,
            summary: i.summary,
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
                let (idx, t) = (rows.len(), &base[rows.len() % base.len()]);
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

pub fn format_micros_input(micros: u64) -> String {
    let (w, f) = (micros / 1_000_000, micros % 1_000_000);
    if f.is_multiple_of(10_000) {
        format!("{w}.{:02}", f / 10_000)
    } else {
        let mut s = format!("{f:06}");
        while s.len() > 2 && s.ends_with('0') {
            s.pop();
        }
        format!("{w}.{s}")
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
    format!("{}{k}", parts.join(""))
}

fn load_persisted_settings(path: &Path) -> Result<PersistedSettings, String> {
    match cloak_core::storage::read_bounded_regular_file_if_present(
        path,
        4 * 1024 * 1024,
        "settings-prefs.json",
    ) {
        Ok(Some(bytes)) => match serde_json::from_slice::<PersistedSettings>(&bytes) {
            Ok(prefs) => Ok(prefs),
            Err(err) => {
                if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes)
                    && map.len() == 1
                    && let Some(serde_json::Value::Bool(saving)) = map.get("saveChatHistory")
                {
                    return Ok(PersistedSettings {
                        save_chat_history: *saving,
                        ..Default::default()
                    });
                }
                Err(format!(
                    "Saved settings file could not be parsed ({err}); showing safe defaults."
                ))
            }
        },
        Ok(None) => Ok(PersistedSettings::default()),
        Err(err) => Err(format!(
            "Saved settings file could not be read ({err}); showing safe defaults."
        )),
    }
}

fn save_persisted_settings(path: &Path, prefs: &PersistedSettings) -> std::io::Result<()> {
    cloak_core::storage::reject_symlink_path(path)?;
    let bytes = serde_json::to_vec_pretty(prefs)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    cloak_core::storage::with_file_lock(path, || {
        cloak_core::storage::reject_symlink_path(path)?;
        cloak_core::storage::write_owner_only_atomically(path, &bytes)
    })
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
    if lower.starts_with(&format!("{other}://")) || lower.starts_with("ssh://") {
        return Err(format!(
            "Address scheme must match {}.",
            scheme.to_ascii_uppercase()
        ));
    }
    let own = format!("{scheme}://");
    let rest = if lower.starts_with(&own) {
        &addr[own.len()..]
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
