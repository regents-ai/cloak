//! Declarative 10-tab Settings schema, DB-scoped shared preferences + per-window UI state,
//! search index, persist-before-commit atomic storage, native `InputState` registry, and BreakUI fixtures.

use super::SettingsAnchor;
use crate::state::AbortSlot;
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::parse_usd_to_micro;
use cloak_core::trust_bundle::{
    BuildPosture, ReceiptBundle, ReceiptBundleCheck, ReceiptEntry, ReceiptId, ReceiptTime,
    formal_verification_catalog, verify_receipt_bundle_bytes,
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
use cloak_ui_kit::{AgentDetailsSpec, BreakUiMode, ElementTier, Format, InputCap};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Entity, EntityId, FocusHandle, Global, Keystroke,
    Subscription, Window, WindowId,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use uuid::Uuid;

pub(super) type SettingsTab = SettingsSubRoute;
use SettingsInputField as F;

static ACTIVE_SHORTCUTS_MIRROR: OnceLock<RwLock<Vec<GlobalHotkeySpec>>> = OnceLock::new();

pub(super) fn split_pipe<const N: usize>(row: &'static str) -> [&'static str; N] {
    let mut it = row.split('|');
    std::array::from_fn(|_| it.next().expect("pipe row"))
}

pub(super) fn default_shortcuts() -> Vec<GlobalHotkeySpec> {
    let mut list = Vec::with_capacity(3);
    if cloak_platform::PlatformCapabilities::current().default_quick_bar_hotkey_bound() {
        list.push(GlobalHotkeySpec::default_quick_bar());
    }
    list.push(GlobalHotkeySpec::default_command_wheel());
    list.push(GlobalHotkeySpec::default_pop_out_chat());
    list
}

fn ensure_canonical_shortcuts(shortcuts: &mut Vec<GlobalHotkeySpec>) {
    for d in default_shortcuts() {
        if !shortcuts.iter().any(|s| s.action_id == d.action_id) {
            shortcuts.push(d);
        }
    }
    for s in shortcuts.iter_mut() {
        s.modifiers = s.normalized_modifiers();
        s.key = normalize_hotkey_key_name(&s.key);
    }
}

fn sync_shortcuts_mirror(shortcuts: &[GlobalHotkeySpec]) {
    if let Ok(mut g) = ACTIVE_SHORTCUTS_MIRROR
        .get_or_init(|| RwLock::new(default_shortcuts()))
        .write()
    {
        *g = shortcuts.to_vec();
    }
}

fn chord_matches(s: &GlobalHotkeySpec, k: &Keystroke) -> bool {
    let m = k.modifiers;
    s.matches_chord(&k.key, m.platform, m.control, m.alt, m.shift)
}

pub fn mirror_matches_any_shortcut(k: &Keystroke) -> bool {
    ACTIVE_SHORTCUTS_MIRROR
        .get_or_init(|| RwLock::new(default_shortcuts()))
        .read()
        .is_ok_and(|g| g.iter().any(|s| chord_matches(s, k)))
}

macro_rules! pref_enum {
    ($name:ident { $($v:ident => $l:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($v,)+ }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$v,)+];
            pub const fn label(self) -> &'static str { match self { $(Self::$v => $l,)+ } }
        }
    };
    (no_all $name:ident { $($v:ident => $l:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($v,)+ }
        impl $name {
            pub const fn label(self) -> &'static str { match self { $(Self::$v => $l,)+ } }
        }
    };
}

pref_enum!(RemoteHostProtocol { Https => "HTTPS", Http => "HTTP", Ssh => "SSH" });
pref_enum!(ColorSchemePref { Auto => "Auto", Light => "Light", Dark => "Dark" });
pref_enum!(InterfaceStylePref { Classic => "Classic", Glass => "Glass" });
pub(crate) use crate::shared_shell::tray::AppIconVisibility;

impl AppIconVisibility {
    pub const ALL: &'static [Self] = &[Self::DockAndMenuBar, Self::MenuBarOnly, Self::DockOnly];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DockAndMenuBar => "Dock and menu bar",
            Self::MenuBarOnly => "Menu bar only",
            Self::DockOnly => "Dock only",
        }
    }
}
pref_enum!(PaneDensityPref { Comfortable => "Comfortable", Compact => "Compact" });
pref_enum!(no_all SurfaceTheme {
    Neutral => "Default", WarmPaper => "Warm Paper", CoastalLinen => "Coastal Linen",
    HighContrast => "Alpine Crisp", AbyssalSlate => "Abyssal Slate",
    WarmCharcoal => "Warm Charcoal", OledMidnight => "OLED Midnight",
});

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
}

#[derive(Debug, Clone)]
pub struct TabMeta {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub agent: AgentDetailsSpec,
}

const TAB_ROWS: &[&str] = &[
    "settings-tab-general|General|Global privacy profile, updates, display locale, launch, \
     and wallet boundaries.|settings.general|Single global SecurityProfile + Offline Session authority",
    "settings-tab-remote-hosts|Remote Hosts|Connect HTTP, HTTPS, or SSH-tunneled inference hosts \
     across your devices.|settings.remote_hosts|Loopback always allowed; non-loopback requires PrivateCloud & online",
    "settings-tab-interface|Interface|Appearance, surface material, sidebar layout, and workspace \
     pane density.|settings.interface|Local presentation preferences only",
    "settings-tab-themes|Themes|Choose a light palette, a dark palette and an accent for \
     controls.|settings.themes|Local appearance preferences",
    "settings-tab-shortcuts|Shortcuts|Record global hotkeys for Quick Bar, Command Wheel, and \
     pop-out windows.|settings.shortcuts|Global hotkey bindings validated against reserved OS chords",
    "settings-tab-notifications|Notifications|Redacted OS notification categories, sound, and \
     alert delivery tests.|settings.notifications|Strictly redacted OS notifications (zero secrets or prompt text)",
    "settings-tab-status-proofs|Status & Proofs|Live posture, canonical Trust & Proofs verification, \
     and formal verification catalog.|settings.status_proofs|Dynamic FormalVerificationCatalog + canonical ReceiptBundle SHA-256",
    "settings-tab-advanced|Advanced|CloakDoor port, spend caps, Agent Tooltips, runtime packs, \
     and diagnostics.|settings.advanced|CloakDoor port, exact micro-USD SpendGuard, categorized runtime packs",
    "settings-tab-developer|Developer|BreakUI stress fixtures, lossless migration inspector, and \
     shell chrome controls.|settings.developer|Dev-only BreakUiMode toggle, read-only migrator, cached Chrome handles",
    "settings-tab-feedback|Feedback|Secret-scrubbed bug reports, redacted diagnostics, and external \
     support links.|settings.feedback|ScrubEngine secret stripping + ExternalBrowserConfirm gating",
];

pub(super) const SIDEBAR_GROUPS: &[&[SettingsTab]] = &[
    &[SettingsTab::General, SettingsTab::RemoteHosts],
    &[SettingsTab::Interface, SettingsTab::Themes],
    &[SettingsTab::Shortcuts, SettingsTab::Notifications],
    &[
        SettingsTab::StatusAndProofs,
        SettingsTab::Advanced,
        SettingsTab::Developer,
        SettingsTab::Feedback,
    ],
];

pub(super) fn tab_meta(tab: SettingsTab) -> &'static TabMeta {
    static METAS: OnceLock<Vec<TabMeta>> = OnceLock::new();
    &METAS.get_or_init(|| {
        TAB_ROWS
            .iter()
            .map(|row| {
                let p = split_pipe::<5>(row);
                let mcp: &[&str] = if p[0] == "settings-tab-general" {
                    &["cloak_status"]
                } else {
                    &[]
                };
                let agent = AgentDetailsSpec {
                    element_id: p[3],
                    tier: ElementTier::Surface,
                    boundary: p[4],
                    mcp_tools: mcp,
                };
                TabMeta {
                    id: p[0],
                    title: p[1],
                    subtitle: p[2],
                    agent,
                }
            })
            .collect()
    })[tab as usize]
}

pub type SearchHit = (
    &'static str,
    &'static str,
    &'static str,
    SettingsAnchor,
    &'static str,
);

const SEARCH_ROWS: &[&str] = &[
    "search.profile|Connections & Security Profile|Choose Normal Web, Anon only, or Local only\
     |connections|security profile local anon cloud normal web",
    "search.offline|Offline Session|Pause network connections and remote hosts|offline|security network cloud strict",
    "search.tor|Tor|Check proxy status and manage the Connected Apps server|tor|connections privacy onion",
    "search.firewall|Firewall|Inspect the current level and open firewall rules|firewall|rules secrets security",
    "search.verification|Verification|Check the app signature and compare the installed build|verification|proofs hash checksum binary",
    "search.paranoid|Paranoid Mode|Use Anon only with Tor, cover traffic, and prompt rewriting|paranoid-mode|paranoid tor cover rewrite",
    "search.updates|Signed Software Updates|Paused automatically with Local only, Anon only, or Offline Session|updates|update sparkle pq",
    "search.locale|Display Locale & Number Formatting|Presentation-only decimal separators for en-US, de-DE, and fr-FR|locale|decimal",
    "search.history|Launch at Login & Save Chat History|Start in tray/menu bar and control encrypted chat history|history|login dock menu",
    "search.voice|Read aloud|Use Supertonic 3 to read new answers on this device|voice|speech voice english answer download supertonic",
    "search.remote|Remote Hosts & SSH Tunnels|Add LAN, Tailscale, or SSH-forwarded OpenAI/Ollama servers|remote-hosts|ssh ollama tailscale",
    "search.interface|Appearance, Color Scheme & Density|Switch Auto/Light/Dark color scheme, \
     Classic/Glass, sidebar, Beginner Mode, Compact|appearance|color colour scheme mode tint \
     density sidebar beginner preset customize pane",
    "search.themes|Light & Dark Surface Themes|Independent Light and Dark color palettes with \
     accent tinting|themes|color colour palette accent warm oled light dark mode",
    "search.shortcuts|Global Hotkeys & Shortcut Recorder|Configure Quick Bar, 6-Sector Command Wheel, and Pop-Out Chat|shortcuts|hotkey",
    "search.notifications|Notification Categories & Sound|Control redacted security, download, chat, and Work banners|notifications|sound",
    "search.proofs|Trust & Proofs Bundle & Formal Catalog|Verify SHA-256 receipt bundles and formal specs|proofs|trust tla z3 lean status",
    "search.port|CloakDoor Localhost Port|Configure the loopback port used by Connected Apps (default 8742)|port|8742 localhost door",
    "search.cover|Tor Cover Traffic|Bounded random public page fetches over isolated Tor circuits|cover-traffic|cover tor decoy circuit",
    "search.rewriter|Prompt Rewriter|Local grammar-constrained prompt rewording before cloud dispatch|prompt-rewriter|reword stylometry",
    "search.spend|Spend Guard Daily & Per-Call Caps|Exact integer micro-USD daily, monthly, and per-call limits|spend|cap budget usd limit",
    "search.models|Models|Free memory, NEAR hardware check, Venice Anonymous and encrypted KV cache|models|memory timeout venice kv shred",
    "search.tooltips|Show Agent Tooltips|Opt-in hover popovers, Element IDs, CLI commands, \
     endpoints, and MCP tools|agent-tooltips|mcp cli",
    "search.onboarding|Replay Onboarding & Tour|Reopen the Welcome to Cloak walkthrough and inline \
     Route Tour|onboarding|welcome walkthrough",
    "search.packs|Categorized Optional Runtime Packs|Local AI, Private Cloud & Sealed Sandbox, \
     and Private Money|runtime-packs|vm tor zcash",
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    "search.breakui|BreakUI Worst-Case Stress Toggle|Switch Live, Worst case, Empty, One, and \
     1,000-row datasets|breakui|stress narrow",
    "search.migration|Lossless Legacy Migration Dry-Run Inspector|Inspect macOS Keychain or Win/Linux SQLite read-only|migration|keychain",
    "search.chrome|Shell Chrome & 6-Sector Command Wheel|Inspect cached transient handles, Tray hero, and wheel gating|chrome|tray hud",
    "search.feedback|Feedback, Secret Scrubbing & Support|Scrub secrets locally before copying \
     feedback or diagnostics|feedback|bug patchbay",
];

pub fn search_settings(query: &str) -> Vec<&'static SearchHit> {
    static INDEX: OnceLock<Vec<SearchHit>> = OnceLock::new();
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    INDEX
        .get_or_init(|| {
            SEARCH_ROWS
                .iter()
                .map(|r| {
                    let p = split_pipe::<5>(r);
                    (
                        p[0],
                        p[1],
                        p[2],
                        SettingsAnchor::from_slug(p[3]).expect("slug"),
                        p[4],
                    )
                })
                .collect()
        })
        .iter()
        .filter(|(_, _, _, a, _)| cloak_ui_kit::SHOW_BREAK_UI || *a != SettingsAnchor::BreakUi)
        .filter(|(_, t, s, a, kw)| {
            let title = t.to_ascii_lowercase();
            let sub = s.to_ascii_lowercase();
            let tab = tab_meta(a.pane()).title.to_ascii_lowercase();
            terms.iter().all(|tok| {
                title.contains(tok) || sub.contains(tok) || tab.contains(tok) || kw.contains(tok)
            })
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
        let low = self.address.trim().to_ascii_lowercase();
        let after = ["https://", "http://", "ssh://"]
            .into_iter()
            .find_map(|p| low.strip_prefix(p))
            .unwrap_or(&low);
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
                .parse::<core::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    pub fn validate(
        name: &str,
        proto: RemoteHostProtocol,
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
        let low = addr.to_ascii_lowercase();
        let own = match proto {
            RemoteHostProtocol::Https => "https://",
            RemoteHostProtocol::Http => "http://",
            RemoteHostProtocol::Ssh => "ssh://",
        };
        if ["https://", "http://", "ssh://"]
            .into_iter()
            .any(|s| s != own && low.starts_with(s))
        {
            return Err(format!("Address scheme must match {}.", proto.label()));
        }
        let rest = if low.starts_with(own) {
            &addr[own.len()..]
        } else {
            addr
        };
        let norm = if proto == RemoteHostProtocol::Ssh {
            if rest.is_empty() || rest.starts_with('-') {
                return Err("SSH target cannot be empty or start with '-'.".into());
            }
            rest.to_owned()
        } else {
            let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
            if auth.is_empty() || auth.contains('@') {
                return Err(format!(
                    "Enter a valid {} host without embedded credentials.",
                    proto.label()
                ));
            }
            format!("{own}{rest}")
        };
        let key = norm.trim_end_matches('/').to_ascii_lowercase();
        if existing
            .iter()
            .any(|h| h.address.trim_end_matches('/').to_ascii_lowercase() == key)
        {
            return Err("This host address is already added.".into());
        }
        let clean = name.trim();
        let nm = if clean.is_empty() { &norm } else { clean }
            .chars()
            .take(120)
            .collect();
        Ok(Self {
            id: format!("host-{}", Uuid::new_v4().simple()),
            name: nm,
            protocol: proto,
            address: norm,
            detected_models: None,
            first_model_id: None,
            status_note: None,
        })
    }
}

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
    #[serde(default = "default_icon_visibility")]
    pub app_icon_visibility: AppIconVisibility,
    pub launch_at_login: bool,
    #[serde(default)]
    pub local_voice_auto_speak: bool,
    // None means no choice yet. A clean 0.11.x import may supply the first value.
    #[serde(
        default,
        alias = "save_chat_history",
        skip_serializing_if = "Option::is_none"
    )]
    pub save_chat_history: Option<bool>,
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
    #[serde(default)]
    pub shortcuts_seen: bool,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self::from(cloak_core::state::CloakConfig::default())
    }
}

impl From<cloak_core::state::CloakConfig> for PersistedSettings {
    fn from(cfg: cloak_core::state::CloakConfig) -> Self {
        let spend = cfg.spend_policy;
        Self {
            schema_version: 1,
            device_label: "Cloak Desktop".into(),
            app_icon_visibility: default_icon_visibility(),
            launch_at_login: false,
            local_voice_auto_speak: false,
            save_chat_history: None,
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
            door_port: cfg
                .door_port
                .max(cloak_desktop_service::domains::door_gateway::MIN_DOOR_PORT),
            spend_guard_enabled: spend.enabled,
            daily_cap_micro_usd: spend.daily_limit_micro_usd,
            monthly_cap_micro_usd: spend.monthly_limit_micro_usd.unwrap_or(0),
            per_call_cap_micro_usd: spend.per_call_limit_micro_usd,
            show_agent_tooltips: false,
            cover_traffic: cfg.firewall_snapshot.cover,
            rewrite_mode: cfg.firewall_snapshot.rewrite_mode,
            persist_kv_cache: false,
            model_preferences: None,
            remote_hosts: Vec::new(),
            shortcuts: default_shortcuts(),
            onboarding_completed: false,
            tour_dismissed: false,
            shortcuts_seen: false,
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

pub type SettingsInputs = [Entity<InputState>; 7];

impl SettingsInputField {
    pub const ALL: [Self; 7] = [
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
    pub const fn spec(self) -> (&'static str, &'static str, usize) {
        INPUT_SPECS[self as usize]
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
    pub drafts: [String; 7],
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

pub struct SettingsUiState {
    pub focus_handle: FocusHandle,
    pub active_tab: SettingsTab,
    pub host_proto_draft: RemoteHostProtocol,
    pub migration_platform: LegacySourcePlatform,
    pub migration_dev_namespace: bool,
    pub prefs_path: PathBuf,
    pub bound_window_id: Option<WindowId>,
    pub parent: Option<EntityId>,
    pub inputs: Option<SettingsInputs>,
    inputs_window_id: Option<WindowId>,
    _subs: Vec<Subscription>,
    input_subs: Vec<Subscription>,
    pub(super) async_slots: [SlotState; 5],
    pub back_stack: Vec<(SettingsTab, Option<SettingsAnchor>)>,
    pub forward_stack: Vec<(SettingsTab, Option<SettingsAnchor>)>,
    pub narrow_preview_320: bool,
    pub show_technical: bool,
    pub(super) verification: super::verification::Verification,
    pub(super) show_commands: bool,
    pub(super) login_item: cloak_platform::LoginItem,
    pub expanded_packs: u8,
    pub migration_sim_locked: bool,
    pub migration_report_is_simulated: bool,
    pub chrome_manager: TransientWindowManager,
    pub quick_bar: QuickBarModel,
    pub tripwire_hud: TripwireHudController,
    pub popout_chat: PopOutChatState,
    pub last_consumed_nav_seq: u64,
    pub l: LockClearedState,
}

impl std::ops::Deref for SettingsUiState {
    type Target = LockClearedState;
    fn deref(&self) -> &Self::Target {
        &self.l
    }
}
impl std::ops::DerefMut for SettingsUiState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.l
    }
}

fn synced_pref_fields(p: &PersistedSettings) -> [(F, String); 3] {
    [
        (F::DeviceLabel, p.device_label.clone()),
        (F::DoorPort, p.door_port.to_string()),
        (F::DailySpendUsd, format_micros_input(p.daily_cap_micro_usd)),
    ]
}

impl SettingsUiState {
    fn sync_drafts(&mut self, prefs: &PersistedSettings, mark: bool) {
        for (f, v) in synced_pref_fields(prefs) {
            self.l.drafts[f.idx()] = v;
            if mark {
                self.l.sync_inputs_mask |= f.bit();
            }
        }
    }

    pub fn new(
        fh: FocusHandle,
        prefs_path: PathBuf,
        prefs: &PersistedSettings,
        err: Option<String>,
    ) -> Self {
        let mut ui = Self {
            focus_handle: fh,
            active_tab: SettingsTab::General,
            host_proto_draft: RemoteHostProtocol::Https,
            migration_platform: LegacySourcePlatform::current(),
            migration_dev_namespace: true,
            prefs_path,
            bound_window_id: None,
            parent: None,
            inputs: None,
            inputs_window_id: None,
            _subs: Vec::new(),
            input_subs: Vec::new(),
            async_slots: Default::default(),
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            narrow_preview_320: false,
            show_technical: false,
            verification: Default::default(),
            show_commands: false,
            login_item: Default::default(),
            expanded_packs: 0,
            migration_sim_locked: false,
            migration_report_is_simulated: false,
            chrome_manager: Default::default(),
            quick_bar: Default::default(),
            tripwire_hud: Default::default(),
            popout_chat: Default::default(),
            last_consumed_nav_seq: 0,
            l: LockClearedState {
                save_error: err,
                ..Default::default()
            },
        };
        ui.sync_drafts(prefs, false);
        ui
    }

    pub fn draft(&self, f: F) -> &str {
        &self.l.drafts[f.idx()]
    }

    pub fn clear_draft(&mut self, f: F) {
        if !self.l.drafts[f.idx()].is_empty() {
            self.l.drafts[f.idx()].clear();
            self.l.sync_inputs_mask |= f.bit();
        }
    }

    fn set_draft(&mut self, f: F, raw: String) -> bool {
        let max = f.spec().2;
        let clamped: String = raw.chars().take(max).collect();
        let trunc = raw.chars().count() > max;
        if trunc {
            self.l.sync_inputs_mask |= f.bit();
        }
        if self.l.drafts[f.idx()] == clamped {
            return trunc;
        }
        self.l.drafts[f.idx()] = clamped;
        match f {
            F::RemoteHostName | F::RemoteHostAddr => self.l.host_form_error = None,
            F::DoorPort => self.l.door_port_error = None,
            F::DailySpendUsd => self.l.spend_error = None,
            _ => {}
        }
        true
    }

    pub fn select_tab(&mut self, next: SettingsTab) {
        self.clear_draft(F::Search);
        self.l.recording_shortcut_id = None;
        if self.active_tab != next {
            self.back_stack
                .push((self.active_tab, self.l.sections.selected));
            if self.back_stack.len() > 24 {
                self.back_stack.remove(0);
            }
            self.forward_stack.clear();
            self.active_tab = next;
        }
        self.l.sections = Default::default();
    }

    pub fn step_history(&mut self, fwd: bool) {
        let next = if fwd {
            self.forward_stack.pop()
        } else {
            self.back_stack.pop()
        };
        if let Some((tab, anchor)) = next {
            let cur = (self.active_tab, self.l.sections.selected);
            if fwd {
                self.back_stack.push(cur);
            } else {
                self.forward_stack.push(cur);
            }
            self.active_tab = tab;
            if let Some(a) = anchor {
                self.reveal(a);
            } else {
                self.select_tab(tab);
            }
        }
    }

    pub fn record_keystroke(&mut self, k: &Keystroke, prefs: &mut PersistedSettings) -> bool {
        let Some(id) = self.l.recording_shortcut_id.clone() else {
            return false;
        };
        let key = normalize_hotkey_key_name(k.key.as_str());
        if key == "escape" {
            self.l.recording_shortcut_id = None;
            self.l.shortcut_error = None;
            return false;
        }
        if matches!(
            key.as_str(),
            "shift" | "control" | "ctrl" | "alt" | "option" | "cmd" | "super" | "meta" | "platform"
        ) {
            return false;
        }
        let m = k.modifiers;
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
        self.assign_shortcut(prefs, &id, mods, key)
    }

    pub(super) fn assign_shortcut(
        &mut self,
        prefs: &mut PersistedSettings,
        id: &str,
        mods: Vec<String>,
        key: String,
    ) -> bool {
        let display_keys =
            cloak_platform::PlatformCapabilities::current().format_shortcut_display(&mods, &key);
        let mut spec = GlobalHotkeySpec {
            action_id: id.into(),
            display_keys,
            modifiers: mods,
            key,
            hold_flick_supported: id == "command_wheel",
        };
        spec.modifiers = spec.normalized_modifiers();
        if let Err(e) = spec.validate() {
            self.l.shortcut_error = Some(match e {
                cloak_platform::PlatformError::InvalidInput(message) => message,
                other => other.to_string(),
            });
            return false;
        }
        let chord = spec.canonical_chord();
        if let Some(ex) = prefs
            .shortcuts
            .iter()
            .find(|s| s.action_id != id && s.canonical_chord() == chord)
        {
            let t = match ex.action_id.as_str() {
                "command_wheel" => "Radial Command Wheel",
                "quick_bar" => "Quick Bar",
                "pop_out_chat" => "Pop Out / Dock Conversation",
                o => o,
            };
            self.l.shortcut_error = Some(format!("{} is already used by {t}.", spec.display_keys));
            return false;
        }
        if let Some(slot) = prefs.shortcuts.iter_mut().find(|s| s.action_id == id) {
            *slot = spec;
        } else {
            prefs.shortcuts.push(spec);
        }
        self.l.recording_shortcut_id = None;
        self.l.shortcut_error = None;
        true
    }

    pub(super) fn save_input_field(&mut self, f: F, prefs: &mut PersistedSettings) -> bool {
        let raw = self.draft(f).trim().to_owned();
        let out = match f {
            F::DeviceLabel => {
                let n: String = if raw.is_empty() {
                    "Cloak Desktop"
                } else {
                    &raw
                }
                .chars()
                .take(120)
                .collect();
                prefs.device_label = n.clone();
                Some((n, "Saved device label.".into()))
            }
            F::DoorPort => match raw.parse::<u16>() {
                Ok(p) if p >= 1024 => {
                    prefs.door_port = p;
                    self.l.door_port_error = None;
                    Some((
                        p.to_string(),
                        format!("Applying CloakDoor port localhost:{p} (loopback only)…"),
                    ))
                }
                _ => {
                    self.l.door_port_error =
                        Some("Enter a port between 1024 and 65535 (loopback only).".into());
                    None
                }
            },
            F::DailySpendUsd => match parse_usd_to_micro(&raw) {
                Some(m) => {
                    prefs.daily_cap_micro_usd = m;
                    self.l.spend_error = None;
                    Some((
                        format_micros_input(m),
                        format!("Saved daily spend cap ({}).", Format::usd_micros(m)),
                    ))
                }
                None => {
                    self.l.spend_error =
                        Some("Enter a valid non-negative USD amount (e.g. 10.00).".into());
                    None
                }
            },
            F::RemoteHostAddr => {
                let nm = self.draft(F::RemoteHostName);
                return match RemoteHostEntry::validate(
                    nm,
                    self.host_proto_draft,
                    &raw,
                    &prefs.remote_hosts,
                ) {
                    Ok(h) => {
                        prefs.remote_hosts.push(h);
                        self.clear_draft(F::RemoteHostName);
                        self.clear_draft(f);
                        self.l.host_form_error = None;
                        true
                    }
                    Err(e) => {
                        self.l.host_form_error = Some(e);
                        false
                    }
                };
            }
            _ => None,
        };
        if let Some((val, msg)) = out {
            self.l.drafts[f.idx()] = val;
            self.l.sync_inputs_mask |= f.bit();
            self.l.status_banner = Some(msg);
            true
        } else {
            false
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
            self.l.verified_bundle = Some(VerifiedBundleSummary {
                bundle_sha256: b.bundle_sha256,
                entry_count: b.entries.len(),
                check: verify_receipt_bundle_bytes(&bytes),
                pretty_preview: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
    }

    pub fn run_migration_dry_run(&mut self, base: &Path, sim: bool) {
        let tgt = Format::pick(
            sim,
            "cloak-migration-preview-disjoint",
            "cloak-migration-host-disjoint",
        );
        let cfg = MigrationExecutionConfig {
            source_dir: base.to_path_buf(),
            target_dir: base.with_file_name(tgt),
            platform: self.migration_platform,
            dev_namespace: self.migration_dev_namespace,
            allow_resume: true,
            dry_run_only: true,
        };
        let vault: Box<dyn SecretVault> = if sim {
            let v = InMemorySecretVault::default();
            if self.migration_sim_locked {
                v.set_locked(true);
            } else {
                for (s, a, val) in [
                    ("sh.regents.cloak.conversations", "conversations", "32b"),
                    ("sh.regents.cloak.near", "near", "present"),
                    ("sh.regents.cloak.venice", "venice", "present"),
                    (
                        "sh.regents.cloak.wallet",
                        "0x0000000000000000000000000000000000000001",
                        "se",
                    ),
                ] {
                    let _ = v.set_secret(s, a, val);
                }
            }
            Box::new(v)
        } else {
            match self.migration_platform {
                LegacySourcePlatform::MacOs => Box::new(MacOsKeychainVault {
                    is_dev: self.migration_dev_namespace,
                    dev_label: None,
                    use_data_protection: !self.migration_dev_namespace,
                    read_only: true,
                }),
                LegacySourcePlatform::Windows => Box::new(WindowsDpapiVault {
                    base_dir: base.to_path_buf(),
                    read_only: true,
                }),
                LegacySourcePlatform::Linux => Box::new(LinuxOo7SecretVault {
                    collection_label: "default".into(),
                    read_only: true,
                }),
            }
        };
        if let Ok(mut r) = LegacyMigrator::execute_transactional(&cfg, vault.as_ref()) {
            if sim {
                r.summary =
                    "Simulated migration preview (synthetic vault — no host files touched).".into();
            }
            self.migration_report_is_simulated = sim;
            self.l.migration_report = Some(r);
        }
    }

    pub fn open_external_link(
        &mut self,
        origin: ExternalConfirmOrigin,
        url: &str,
        offline: bool,
    ) -> Result<ExternalBrowserConfirmState, String> {
        match ExternalBrowserConfirmState::prepare(url, offline) {
            Ok(st) => {
                self.l.pending_external_browser = Some((origin, st.clone()));
                Ok(st)
            }
            Err(e) => {
                if origin == ExternalConfirmOrigin::Settings {
                    self.l.status_banner = Some(e.clone());
                }
                Err(e)
            }
        }
    }

    pub fn restore_defaults(&mut self, prefs: &mut PersistedSettings) -> bool {
        let (done, tour, sc_seen) = (
            prefs.onboarding_completed,
            prefs.tour_dismissed,
            prefs.shortcuts_seen,
        );
        *prefs = PersistedSettings {
            onboarding_completed: done,
            save_chat_history: Some(false),
            tour_dismissed: tour,
            shortcuts_seen: sc_seen,
            model_preferences: Some(Default::default()),
            ..Default::default()
        };
        self.sync_drafts(prefs, true);
        self.l.door_port_error = None;
        self.l.spend_error = None;
        self.l.restore_confirm_open = false;
        self.l.status_banner = Some(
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
    pub(super) fn win<'a>(cx: &'a App, id: &str) -> Option<&'a SettingsUiState> {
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
        w: &str,
        db: &Path,
        sl: AsyncSlot,
        pend: bool,
        cx: &mut App,
    ) -> (u64, AbortSlot) {
        Self::mutate_ui(w, db, cx, |ui| {
            let s = &mut ui.async_slots[sl as usize];
            s.seq = s.seq.saturating_add(1);
            s.pending = pend;
            (s.seq, s.abort.clone())
        })
    }
    pub(super) fn slot_gen(w: &str, s: AsyncSlot, cx: &App) -> Option<u64> {
        Self::win(cx, w).map(|u| u.async_slots[s as usize].seq)
    }
    pub(super) fn is_slot_pending(w: &str, s: AsyncSlot, cx: &App) -> bool {
        Self::win(cx, w).is_some_and(|u| u.async_slots[s as usize].pending)
    }
    pub(super) fn finish_slot_if_current(w: &str, sl: AsyncSlot, exp: u64, cx: &mut App) -> bool {
        Self::with_win(cx, w, |u| {
            let s = &mut u.async_slots[sl as usize];
            if s.seq != exp {
                return false;
            }
            s.pending = false;
            true
        })
        .unwrap_or(false)
    }

    pub(super) fn hotkey_status(cx: &App) -> (GlobalHotkeyBackendStatus, BTreeMap<String, String>) {
        let g = cx.try_global::<Self>();
        let st = g.and_then(|g| g.hotkey_manager.as_ref()).map_or_else(
            || cloak_platform::PlatformCapabilities::current().default_hotkey_backend_status(),
            |m| m.status(),
        );
        (st, g.map(|g| g.hotkey_errors.clone()).unwrap_or_default())
    }

    fn apply_native_hk(
        mgr: &NativeGlobalHotkeyManager,
        prev: &[GlobalHotkeySpec],
        next: &[GlobalHotkeySpec],
        errs: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        let chg: Vec<_> = next
            .iter()
            .filter(|n| {
                prev.iter()
                    .find(|p| p.action_id == n.action_id)
                    .is_none_or(|p| p.canonical_chord() != n.canonical_chord())
            })
            .collect();
        let rem = prev
            .iter()
            .any(|p| !next.iter().any(|n| n.action_id == p.action_id));
        if chg.len() == 1 && !rem {
            mgr.rebind_atomic(chg[0].clone())
                .map_err(|e| e.to_string())?;
            errs.remove(&chg[0].action_id);
        } else if chg.is_empty() && !rem && !errs.is_empty() {
            let retry: Vec<_> = next
                .iter()
                .filter(|s| errs.contains_key(&s.action_id))
                .cloned()
                .collect();
            for s in retry {
                let id = s.action_id.clone();
                mgr.rebind_atomic(s).map_err(|e| e.to_string())?;
                errs.remove(&id);
            }
        } else {
            mgr.sync_bindings(next).map_err(|e| e.to_string())?;
            errs.clear();
        }
        Ok(())
    }

    pub(super) fn ensure<'a>(
        wid: &str,
        db: &Path,
        cx: &'a mut App,
    ) -> (&'a SettingsUiState, &'a PersistedSettings) {
        let pkey = Self::prefs_key(db);
        if !cx
            .try_global::<Self>()
            .is_some_and(|g| g.prefs_by_path.contains_key(&pkey) && g.windows.contains_key(wid))
        {
            let fh = cx.focus_handle();
            if !cx.has_global::<Self>() {
                cx.set_global(Self::default());
            }
            cx.update_global::<Self, _>(|g, _| {
                if !g.prefs_by_path.contains_key(&pkey) {
                    g.apply_loaded(&pkey, load_persisted_settings(&pkey));
                }
                let (p, e) = (
                    g.prefs_by_path[&pkey].clone(),
                    g.load_error_by_path.get(&pkey).cloned(),
                );
                g.windows
                    .entry(wid.to_owned())
                    .or_insert_with(|| SettingsUiState::new(fh, pkey.clone(), &p, e));
            });
        }
        let g = cx.global::<Self>();
        (&g.windows[wid], &g.prefs_by_path[&pkey])
    }

    pub(crate) fn read_aloud(db: &Path, cx: &App) -> bool {
        cx.try_global::<Self>()
            .and_then(|g| g.prefs_by_path.get(&Self::prefs_key(db)))
            .is_some_and(|p| p.local_voice_auto_speak)
    }

    pub(super) fn has_load_error(db: &Path, cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|g| g.load_error_by_path.contains_key(&Self::prefs_key(db)))
    }

    pub(super) fn bind_window_close_eviction(
        wid: &str,
        db: &Path,
        parent: Option<EntityId>,
        w: &mut Window,
        cx: &mut App,
    ) {
        let _ = Self::ensure(wid, db, cx);
        if let Some(p) = parent {
            Self::with_win(cx, wid, |s| {
                s.parent = Some(p);
            });
        }
        let live = w.window_handle().window_id();
        if !Self::win(cx, wid).is_some_and(|s| s.bound_window_id != Some(live)) {
            return;
        }
        let wk = wid.to_owned();
        let sub = cx.on_window_closed(move |cx, closed| {
            if closed == live
                && let Some(pk) = Self::win(cx, &wk)
                    .filter(|s| s.bound_window_id == Some(closed))
                    .map(|s| s.prefs_path.clone())
            {
                cx.update_global::<Self, _>(|g, _| {
                    g.windows.remove(&wk);
                    if !g.windows.values().any(|w| w.prefs_path == pk) {
                        g.prefs_by_path.remove(&pk);
                        g.load_error_by_path.remove(&pk);
                    }
                });
            }
        });
        Self::with_win(cx, wid, |s| {
            s.bound_window_id = Some(live);
            s._subs.clear();
            s._subs.push(sub);
        });
    }

    pub(super) fn consume_latest_destination(wid: &str, db: &Path, cx: &mut App) -> bool {
        let Some((seq, dest)) = crate::shared_shell::latest_destination_for_window(wid, cx) else {
            return false;
        };
        Self::mutate_ui(wid, db, cx, |ui| {
            if seq <= ui.last_consumed_nav_seq {
                return false;
            }
            ui.last_consumed_nav_seq = seq;
            match dest {
                CloakDestination::Settings { sub } => {
                    ui.select_tab(sub);
                    true
                }
                _ => false,
            }
        })
    }

    pub(super) fn ensure_mounted(
        wid: &str,
        db: &Path,
        parent_id: EntityId,
        on_commit: impl Fn(SettingsInputField, &mut Window, &mut App) + Clone + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _ = Self::ensure(wid, db, cx);
        let live_win = window.window_handle().window_id();
        let needs_mount = Self::win(cx, wid).is_some_and(|s| {
            s.inputs.is_none()
                || s.inputs_window_id != Some(live_win)
                || s.parent != Some(parent_id)
        });
        if needs_mount {
            Self::sync_inputs(wid, None, cx);
            let init = cx.global::<Self>().windows[wid].l.drafts.clone();
            let mut subs = Vec::with_capacity(7);
            let h = window.window_handle();
            let inputs: SettingsInputs = std::array::from_fn(|ix| {
                let (f, val) = (F::ALL[ix], init[ix].clone());
                let (_, ph, max) = f.spec();
                let ent = cx.new(|cx| {
                    let mut s = InputCap::capped_input(window, cx, ph, max);
                    if !val.is_empty() {
                        s.set_value(val, window, cx);
                    }
                    s
                });
                let (w_id, db_p, commit) = (wid.to_owned(), db.to_path_buf(), on_commit.clone());
                subs.push(cx.subscribe(&ent, move |st, ev: &InputEvent, cx| match ev {
                    InputEvent::Change => {
                        let v = st.read(cx).value().to_string();
                        if Self::mutate_ui(&w_id, &db_p, cx, |ui| ui.set_draft(f, v)) {
                            cx.notify(parent_id);
                        }
                    }
                    InputEvent::PressEnter { .. }
                        if matches!(
                            f,
                            F::DeviceLabel | F::DoorPort | F::DailySpendUsd | F::RemoteHostAddr
                        ) =>
                    {
                        let _ = cx.update_window(h, |_, w, cx| commit(f, w, cx));
                    }
                    _ => {}
                }));
                ent
            });
            Self::with_win(cx, wid, |s| {
                s.parent = Some(parent_id);
                s.inputs = Some(inputs);
                s.inputs_window_id = Some(live_win);
                s.input_subs = subs;
            });
        } else {
            Self::with_win(cx, wid, |s| {
                s.parent = Some(parent_id);
            });
        }
        Self::sync_inputs(wid, Some(window), cx);
    }

    pub(super) fn unmount_panel(wid: &str, panel_window_id: Option<WindowId>, cx: &mut App) {
        let Some(inputs_win) = Self::win(cx, wid).map(|u| u.inputs_window_id) else {
            return;
        };
        if matches!((panel_window_id, inputs_win), (Some(old), Some(current)) if old != current) {
            return;
        }
        Self::sync_inputs(wid, None, cx);
        Self::with_win(cx, wid, |u| {
            u.inputs = None;
            u.inputs_window_id = None;
            u.input_subs.clear();
            u.l.sections = Default::default();
            u.l.recording_shortcut_id = None;
            u.l.shortcut_error = None;
            u.l.restore_confirm_open = false;
            if matches!(
                u.l.pending_external_browser,
                Some((ExternalConfirmOrigin::Settings, _))
            ) {
                u.l.pending_external_browser = None;
            }
        });
    }

    fn sync_inputs(wid: &str, window: Option<&mut Window>, cx: &mut App) {
        if let Some(w) = window {
            let push = Self::with_win(cx, wid, |s| {
                let m = std::mem::take(&mut s.l.sync_inputs_mask);
                let Some(inps) = (m != 0).then_some(s.inputs.as_ref()).flatten() else {
                    return Vec::new();
                };
                F::ALL
                    .into_iter()
                    .filter(|f| (m & f.bit()) != 0)
                    .map(|f| (inps[f.idx()].clone(), s.draft(f).to_owned()))
                    .collect()
            })
            .unwrap_or_default();
            for (ent, d) in push {
                if ent.read(cx).value().as_ref() != d {
                    ent.update(cx, |i, cx| i.set_value(d, w, cx));
                }
            }
        }
        let Some((inps, mask)) =
            Self::win(cx, wid).and_then(|s| s.inputs.clone().map(|a| (a, s.l.sync_inputs_mask)))
        else {
            return;
        };
        let live: Vec<_> = F::ALL
            .into_iter()
            .filter(|f| (mask & f.bit()) == 0)
            .map(|f| (f, inps[f.idx()].read(cx).value().to_string()))
            .collect();
        Self::with_win(cx, wid, |s| {
            for (f, v) in live {
                s.set_draft(f, v);
            }
        });
    }

    pub(super) fn mutate_ui<R>(
        wid: &str,
        db: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut SettingsUiState) -> R,
    ) -> R {
        let _ = Self::ensure(wid, db, cx);
        cx.update_global::<Self, R>(|g, _| f(g.windows.get_mut(wid).expect("ui")))
    }

    pub(super) fn mutate_both_checked<R>(
        wid: &str,
        db: &Path,
        cx: &mut App,
        f: impl FnOnce(&mut SettingsUiState, &mut PersistedSettings) -> (R, bool),
    ) -> (R, bool) {
        let pk = Self::prefs_key(db);
        let _ = Self::ensure(wid, db, cx);
        Self::sync_inputs(wid, None, cx);
        let mut app = None;
        let (out, saved, peers) = cx.update_global::<Self, (R, bool, Vec<EntityId>)>(|g, _| {
            let prev = g.prefs_by_path[&pk].clone();
            let mut cand = prev.clone();
            let ui = g.windows.get_mut(wid).expect("ui");
            let rb = (ui.l.status_banner.clone(), ui.l.drafts.clone(), ui.l.sync_inputs_mask);
            let prev_rec = ui.l.recording_shortcut_id.clone();
            let (out, dirty) = f(ui, &mut cand);
            if !dirty {
                return (out, true, Vec::new());
            }
            let restore = |ui: &mut SettingsUiState, rb: (Option<String>, [String; 7], u8)| {
                (ui.l.status_banner, ui.l.drafts, ui.l.sync_inputs_mask) = rb;
            };
            if let Some(le) = g.load_error_by_path.get(&pk).cloned() {
                restore(ui, rb);
                ui.l.recording_shortcut_id = None;
                ui.l.save_error = Some(format!(
                    "Settings file could not be loaded ({le}). \
                     Refusing to overwrite it with defaults; repair or restore settings-prefs.json first."
                ));
                return (out, false, Vec::new());
            }
            let retry_err = prev_rec.is_some()
                && ui.l.recording_shortcut_id.is_none()
                && prev_rec.as_deref().is_some_and(|a| g.hotkey_errors.contains_key(a));
            let sync_hk = cand.shortcuts != prev.shortcuts || retry_err;
            let prev_hk_err = g.hotkey_errors.clone();
            if sync_hk {
                ensure_canonical_shortcuts(&mut cand.shortcuts);
                if let Some(mgr) = g.hotkey_manager.clone() {
                    let mut next_err = prev_hk_err.clone();
                    if let Err(err) = Self::apply_native_hk(&mgr, &prev.shortcuts, &cand.shortcuts, &mut next_err) {
                        let ui = g.windows.get_mut(wid).expect("ui");
                        restore(ui, rb);
                        ui.l.recording_shortcut_id = None;
                        ui.l.shortcut_error = Some(format!("{err} Kept previous working shortcut binding."));
                        return (out, false, Vec::new());
                    }
                    g.hotkey_errors = next_err;
                }
            }
            match save_persisted_settings(&pk, &mut cand) {
                Ok(()) => {
                    let na = cand.appearance();
                    if na != prev.appearance() {
                        app = Some(na);
                    }
                    let (old_f, new_f) = (synced_pref_fields(&prev), synced_pref_fields(&cand));
                    if sync_hk {
                        sync_shortcuts_mirror(&cand.shortcuts);
                    }
                    g.prefs_by_path.insert(pk.clone(), cand);
                    g.load_error_by_path.remove(&pk);
                    let mut peers = Vec::new();
                    for (id, w) in g.windows.iter_mut().filter(|(_, w)| w.prefs_path == pk) {
                        w.l.save_error = None;
                        for ((f, ov), (_, nv)) in old_f.iter().zip(new_f.iter()) {
                            if ov != nv && w.l.drafts[f.idx()] == *ov {
                                w.l.drafts[f.idx()] = nv.clone();
                                w.l.sync_inputs_mask |= f.bit();
                            }
                        }
                        if id != wid
                            && let Some(p) = w.parent
                        {
                            peers.push(p);
                        }
                    }
                    (out, true, peers)
                }
                Err(err) => {
                    if sync_hk {
                        if let Some(mgr) = g.hotkey_manager.clone() {
                            let _ = mgr.sync_bindings(&prev.shortcuts);
                        }
                        g.hotkey_errors = prev_hk_err;
                    }
                    let ui = g.windows.get_mut(wid).expect("ui");
                    restore(ui, rb);
                    ui.l.save_error = Some(format!("Could not save settings ({err}). Changes may be lost on restart."));
                    (out, false, Vec::new())
                }
            }
        });
        if let Some(n) = app {
            n.apply(cx);
        }
        if !peers.is_empty() {
            cx.defer(move |cx| {
                for id in peers {
                    cx.notify(id);
                }
            });
        }
        (out, saved)
    }

    pub(super) fn on_posture_change(profile_wire: &str, offline: bool, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        cx.update_global::<Self, _>(|g, _| {
            for ui in g.windows.values_mut() {
                ui.quick_bar.clamp_route(profile_wire, offline);
                if offline || profile_wire == "localOnly" {
                    ui.l.pack_notice = None;
                }
                if offline && let Some((_, ext)) = ui.l.pending_external_browser.as_mut() {
                    ext.clamp_for_offline(true);
                }
                if matches!(ui.verification, super::verification::Verification::Reading) {
                    ui.verification = super::verification::Verification::Idle;
                    ui.async_slots[AsyncSlot::Verification as usize].invalidate();
                }
            }
        });
    }

    pub(crate) fn clear_transient_state(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|g, _| {
                for ui in g.windows.values_mut() {
                    ui.chrome_manager.hide_all_for_lock();
                    ui.quick_bar.dismiss_and_purge(&mut ui.chrome_manager);
                    ui.tripwire_hud.block_all_on_lock(&mut ui.chrome_manager);
                    ui.popout_chat.close_on_lock(&mut ui.chrome_manager);
                    ui.async_slots.iter_mut().for_each(SlotState::invalidate);
                    ui.inputs = None;
                    ui.inputs_window_id = None;
                    ui.input_subs.clear();
                    ui.l = LockClearedState::default();
                    if let Some(p) = g.prefs_by_path.get(&ui.prefs_path) {
                        ui.sync_drafts(p, false);
                    }
                    ui.l.save_error = g.load_error_by_path.get(&ui.prefs_path).cloned();
                    if matches!(ui.verification, super::verification::Verification::Reading) {
                        ui.verification = super::verification::Verification::Idle;
                    }
                }
            });
        }
    }

    pub fn on_hard_lock(cx: &mut App) {
        Self::clear_transient_state(cx);
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
    }
}

pub(crate) fn apply_appearance(wid: &str, db: &Path, cx: &mut App) {
    SettingsGlobal::ensure(wid, db, cx).1.appearance().apply(cx);
}

pub(crate) fn sync_system_appearance(wid: &str, db: &Path, w: &Window, cx: &mut App) {
    let p = SettingsGlobal::ensure(wid, db, cx).1;
    if p.color_scheme == ColorSchemePref::Auto {
        p.appearance().paint(w.appearance(), cx);
    }
}

pub(crate) fn is_recording_shortcut(wid: &str, cx: &App) -> bool {
    SettingsGlobal::win(cx, wid).is_some_and(|u| u.l.recording_shortcut_id.is_some())
}

pub(crate) fn evict_kv_toggle_state(wid: &str, cx: &mut App) {
    SettingsGlobal::with_win(cx, wid, |u| {
        u.async_slots[AsyncSlot::KvToggle as usize].invalidate()
    });
}

pub(crate) fn reload_persisted_settings_if_healthy(db: &Path, cx: &mut App) {
    let pk = SettingsGlobal::prefs_key(db);
    let ok = cx.try_global::<SettingsGlobal>().is_some_and(|g| {
        g.prefs_by_path.contains_key(&pk) && !g.load_error_by_path.contains_key(&pk)
    });
    if !ok {
        return;
    }
    let rel = load_persisted_settings(&pk);
    let peers = cx.update_global::<SettingsGlobal, Vec<EntityId>>(|g, _| {
        if !g.prefs_by_path.contains_key(&pk)
            || g.load_error_by_path.contains_key(&pk)
            || !g.apply_loaded(&pk, rel)
        {
            return Vec::new();
        }
        g.windows
            .values()
            .filter(|w| w.prefs_path == pk)
            .filter_map(|w| w.parent)
            .collect()
    });
    if let Some(p) = cx.global::<SettingsGlobal>().prefs_by_path.get(&pk) {
        p.appearance().apply(cx);
    }
    // The importing window is already updating. Notify it without borrowing it again.
    for id in peers {
        cx.notify(id);
    }
}

pub(crate) fn shortcut_display_for(wid: &str, db: &Path, id: &str, cx: &mut App) -> String {
    SettingsGlobal::ensure(wid, db, cx)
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

pub(crate) fn match_shortcut_action(
    wid: &str,
    db: &Path,
    k: &Keystroke,
    cx: &mut App,
) -> Option<String> {
    SettingsGlobal::ensure(wid, db, cx)
        .1
        .shortcuts
        .iter()
        .find(|s| chord_matches(s, k))
        .map(|s| s.action_id.clone())
}

pub(crate) fn init_native_hotkeys(
    wid: &str,
    db: &Path,
    cx: &mut App,
) -> Option<smol::channel::Receiver<GlobalHotkeyEvent>> {
    let pk = SettingsGlobal::prefs_key(db);
    let _ = SettingsGlobal::ensure(wid, db, cx);
    if cx.global::<SettingsGlobal>().hotkey_manager.is_some() {
        return None;
    }
    let (tx, rx) = smol::channel::bounded(32);
    let mgr = Arc::new(NativeGlobalHotkeyManager::new(Arc::new(move |ev| {
        let _ = tx.try_send(ev);
    })));
    let init = cx
        .global::<SettingsGlobal>()
        .prefs_by_path
        .get(&pk)
        .map_or_else(default_shortcuts, |p| p.shortcuts.clone());
    let mut errs = BTreeMap::new();
    for s in &init {
        if let Err(e) = mgr.rebind_atomic(s.clone()) {
            errs.insert(s.action_id.clone(), e.to_string());
        }
    }
    sync_shortcuts_mirror(&init);
    cx.update_global::<SettingsGlobal, _>(|g, _| {
        g.hotkey_manager = Some(mgr);
        g.hotkey_errors = errs;
    });
    Some(rx)
}

pub(crate) fn handle_native_hotkey_while_recording(aid: &str, cx: &mut App) -> bool {
    let Some((wid, pk, rec, notify)) = cx.try_global::<SettingsGlobal>().and_then(|g| {
        g.windows.iter().find_map(|(w, u)| {
            u.l.recording_shortcut_id
                .as_ref()
                .map(|r| (w.clone(), u.prefs_path.clone(), r.clone(), u.parent))
        })
    }) else {
        return false;
    };
    let focused = cx.active_window().is_some_and(|handle| {
        cx.update_window(handle, |_, w, cx| {
            use gpui_kit::component::WindowExt as _;
            !w.has_active_dialog(cx)
                && SettingsGlobal::win(cx, &wid).is_some_and(|s| s.focus_handle.is_focused(w))
        })
        .unwrap_or(false)
    });
    if !focused {
        SettingsGlobal::with_win(cx, &wid, |s| s.recording_shortcut_id = None);
        return false;
    }
    let notify = cx.update_global::<SettingsGlobal, _>(|g, _| {
        let mut notify = notify;
        let hit = g
            .prefs_by_path
            .get(&pk)
            .and_then(|p| p.shortcuts.iter().find(|s| s.action_id == aid))
            .cloned();
        if rec == aid {
            let err = hit.and_then(|s| match g.hotkey_manager.clone()?.rebind_atomic(s) {
                Ok(()) => {
                    g.hotkey_errors.remove(aid);
                    None
                }
                Err(e) => {
                    g.hotkey_errors.insert(aid.to_owned(), e.to_string());
                    Some(format!("{e} Kept previous working shortcut binding."))
                }
            });
            if let Some(u) = g.windows.get_mut(&wid) {
                u.l.recording_shortcut_id = None;
                u.l.shortcut_error = err;
            }
        } else if let Some(u) = g.windows.get_mut(&wid) {
            let lbl = hit.as_ref().map_or(aid, |s| s.display_keys.as_str());
            u.l.shortcut_error = Some(format!("Shortcut '{lbl}' is already used by '{aid}'."));
            notify = notify.or(u.parent);
        }
        notify
    });
    if let Some(id) = notify {
        cx.defer(move |cx| cx.notify(id));
    }
    true
}

const WORST_HOSTS: &[&str] = &[
    "break-worst-1|Aleksandra Wiśniewska-Kowalczyk — EU Research GPU Cluster (Primary)|https|\
     https://bartholomew.fitzgerald-node-01.northwind-industries-holdings.example.com:11434/v1/chat/completions|\
     1284|Verified over HTTPS · 中文 / Tiếng Việt / العربية check",
    "break-worst-2|Jo|ssh|ops@gpu-bastion-02.internal-cluster.northwind-holdings.example.com|1|\
     SSH tunnel target — forward localhost:11434",
    "break-worst-3|Local Loopback Fallback|http|http://127.0.0.1:11434|0|",
];

pub fn effective_remote_hosts(mode: BreakUiMode, live: &[RemoteHostEntry]) -> Vec<RemoteHostEntry> {
    let parse = |r: &'static str| {
        let p = split_pipe::<6>(r);
        let protocol = match p[2] {
            "ssh" => RemoteHostProtocol::Ssh,
            "http" => RemoteHostProtocol::Http,
            _ => RemoteHostProtocol::Https,
        };
        RemoteHostEntry {
            id: p[0].into(),
            name: p[1].into(),
            protocol,
            address: p[3].into(),
            detected_models: p[4].parse().ok(),
            first_model_id: None,
            status_note: (!p[5].is_empty()).then(|| p[5].into()),
        }
    };
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![parse(
            "break-one-host|Mac Studio|https|https://studio.tailnet.ts.net:11434|1|",
        )],
        BreakUiMode::WorstCase => WORST_HOSTS.iter().map(|r| parse(r)).collect(),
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

pub fn effective_formal_spec_rows(mode: BreakUiMode) -> (String, Vec<(String, String, String)>) {
    let c = formal_verification_catalog();
    let head = format!(
        "{} TLA+ models ({} configs) · {} Z3 checks · {} Lean 4 theorems · {} trace checks",
        c.tla_model_count,
        c.tla_config_count,
        c.z3_evaluated_count,
        c.lean4_theorem_count,
        c.trace_conformance_check_count
    );
    let mut rows: Vec<_> = c
        .state_machines
        .into_iter()
        .chain(c.containment_policies)
        .chain(c.lean4_models)
        .map(|i| (i.title, i.summary, format!("{} · {}", i.engine, i.scope)))
        .collect();
    match mode {
        BreakUiMode::Normal => (head, rows),
        BreakUiMode::Empty => ("0 specs loaded (BreakUI Empty)".into(), Vec::new()),
        BreakUiMode::One => {
            rows.truncate(1);
            ("1 spec loaded (BreakUI One)".into(), rows)
        }
        BreakUiMode::WorstCase => {
            if let Some((t, s, _)) = rows.first_mut() {
                *t =
                    "Aleksandra Wiśniewska-Kowalczyk · Multi-Rail Cross-Domain Policy Verification"
                        .into();
                *s = "Verifies sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 \
                      under 320px narrow panes without overflow.".into();
            }
            (head, rows)
        }
        BreakUiMode::Huge => {
            let base = if rows.is_empty() {
                vec![(
                    "Fallback Verification Model".into(),
                    "Synthetic stress row when catalog is empty.".into(),
                    "TLA+ · Design-time".into(),
                )]
            } else {
                rows.clone()
            };
            while rows.len() < 1050 {
                let (ix, (t, s, tag)) = (rows.len(), &base[rows.len() % base.len()]);
                rows.push((
                    format!("{t} · Trace #{:04}", ix + 1),
                    s.clone(),
                    tag.clone(),
                ));
            }
            (format!("{head} · BreakUI 1,050 virtualized rows"), rows)
        }
    }
}

pub fn format_micros_input(micros: u64) -> String {
    let (w, f) = (micros / 1_000_000, micros % 1_000_000);
    if f.is_multiple_of(10_000) {
        return format!("{w}.{:02}", f / 10_000);
    }
    let mut s = format!("{f:06}");
    while s.len() > 2 && s.ends_with('0') {
        s.pop();
    }
    format!("{w}.{s}")
}

pub fn profile_wire_str(p: SecurityProfile) -> &'static str {
    match p {
        SecurityProfile::LocalOnly => "localOnly",
        SecurityProfile::AnonCloud => "anonCloud",
        SecurityProfile::PrivateCloud => "privateCloud",
    }
}

fn load_persisted_settings(path: &Path) -> Result<PersistedSettings, String> {
    let initial = || {
        path.parent()
            .and_then(cloak_desktop_service::host_readonly::read_legacy_config)
            .map(PersistedSettings::from)
            .unwrap_or_default()
    };
    match cloak_core::storage::read_bounded_regular_file_if_present(
        path,
        4 * 1024 * 1024,
        "settings-prefs.json",
    ) {
        Ok(Some(bytes)) => serde_json::from_slice::<PersistedSettings>(&bytes).or_else(|err| {
            if let Ok(serde_json::Value::Object(m)) = serde_json::from_slice(&bytes)
                && m.len() == 1
                && let Some(serde_json::Value::Bool(s)) = m
                    .get("saveChatHistory")
                    .or_else(|| m.get("save_chat_history"))
            {
                return Ok(PersistedSettings {
                    save_chat_history: Some(*s),
                    ..initial()
                });
            }
            Err(format!(
                "Saved settings file could not be parsed ({err}); showing safe defaults."
            ))
        }),
        Ok(None) => Ok(initial()),
        Err(err) => Err(format!(
            "Saved settings file could not be read ({err}); showing safe defaults."
        )),
    }
}

fn save_persisted_settings(path: &Path, prefs: &mut PersistedSettings) -> std::io::Result<()> {
    cloak_core::storage::reject_symlink_path(path)?;
    cloak_core::storage::with_file_lock(path, || {
        cloak_core::storage::reject_symlink_path(path)?;
        // An import may have finished while this window was editing another setting.
        if prefs.save_chat_history.is_none() {
            prefs.save_chat_history = load_persisted_settings(path)
                .map_err(std::io::Error::other)?
                .save_chat_history;
        }
        let bytes = serde_json::to_vec_pretty(prefs)?;
        cloak_core::storage::write_owner_only_atomically(path, &bytes)
    })
}
