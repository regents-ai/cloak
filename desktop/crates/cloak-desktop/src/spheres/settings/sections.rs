//! In-window Settings destinations. The target owns its pane and the layout owns its position.
use super::{SettingsTab, SettingsUiState};
use crate::workspace::WorkspaceWindow;
use cloak_platform::chrome::{CloakDestination, SettingsSubRoute};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsAnchor {
    Updates,
    RuntimePacks,
    Connections,
    ParanoidMode,
    OfflineSession,
    Tor,
    Firewall,
    Locale,
    History,
    Voice,
    RemoteHosts,
    Appearance,
    Themes,
    Shortcuts,
    Notifications,
    StatusAndProofs,
    TrustProofs,
    Onboarding,
    Verification,
    CoverTraffic,
    Models,
    AgentTooltips,
    SpendGuard,
    PromptRewriter,
    Server,
    BreakUi,
    Migration,
    Chrome,
    Feedback,
}

impl SettingsAnchor {
    pub(crate) fn pane(self) -> SettingsSubRoute {
        use SettingsAnchor::*;
        match self {
            Updates | RuntimePacks | Connections | ParanoidMode | OfflineSession | Tor
            | Firewall | Locale | History | Voice => SettingsSubRoute::General,
            RemoteHosts => SettingsSubRoute::RemoteHosts,
            Appearance => SettingsSubRoute::Interface,
            Themes => SettingsSubRoute::Themes,
            Shortcuts => SettingsSubRoute::Shortcuts,
            Notifications => SettingsSubRoute::Notifications,
            StatusAndProofs | TrustProofs | Onboarding | Verification => {
                SettingsSubRoute::StatusAndProofs
            }
            CoverTraffic | Models | AgentTooltips | SpendGuard | PromptRewriter => {
                SettingsSubRoute::Advanced
            }
            Server | BreakUi | Migration | Chrome => SettingsSubRoute::Developer,
            Feedback => SettingsSubRoute::Feedback,
        }
    }

    pub(super) fn from_slug(slug: &str) -> Option<Self> {
        Some(match slug {
            "security" | "security-profile" | "connections" => Self::Connections,
            "offline" | "offline-session" => Self::OfflineSession,
            "tor" => Self::Tor,
            "firewall" => Self::Firewall,
            "runtime-packs" => Self::RuntimePacks,
            "updates" => Self::Updates,
            "paranoid-mode" => Self::ParanoidMode,
            "history" => Self::History,
            "voice" => Self::Voice,
            "locale" => Self::Locale,
            "shortcuts" | "hotkeys" => Self::Shortcuts,
            "appearance" | "interface" => Self::Appearance,
            "themes" | "theme" => Self::Themes,
            "notifications" | "alerts" => Self::Notifications,
            "status-proofs" | "status" | "status-and-proofs" => Self::StatusAndProofs,
            "proofs" | "trust-proofs" => Self::TrustProofs,
            "onboarding" => Self::Onboarding,
            "verification" => Self::Verification,
            "remote-hosts" | "hosts" | "remotehosts" => Self::RemoteHosts,
            "advanced" | "cover-traffic" => Self::CoverTraffic,
            "spend" | "spend-guard" => Self::SpendGuard,
            "models" => Self::Models,
            "prompt-rewriter" => Self::PromptRewriter,
            "agent-tooltips" => Self::AgentTooltips,
            "port" => Self::Server,
            "breakui" => Self::BreakUi,
            "migration" => Self::Migration,
            "chrome" => Self::Chrome,
            "feedback" => Self::Feedback,
            _ => return None,
        })
    }

    /// Called only after the normal URL parser has accepted a Settings destination.
    pub(crate) fn from_link(url: &str) -> Option<Self> {
        let (_, route) = cloak_platform::split_cloak_url_scheme(url.trim())?;
        let (path, frag) = route.split_once('#').unwrap_or((route, ""));
        let path = path.split('?').next()?.trim_end_matches('/');
        let slug = if frag.is_empty() {
            path.rsplit('/').next()?
        } else {
            frag
        };
        Self::from_slug(&slug.to_ascii_lowercase())
    }

    pub(super) fn tab(self) -> SettingsTab {
        SettingsTab::from_sub_route(self.pane())
    }
}

#[derive(Clone, Default)]
pub(super) struct Sections {
    pub scroll: ScrollHandle,
    pub pending: Option<ScrollAnchor>,
    pub selected: Option<SettingsAnchor>,
}

impl WorkspaceWindow {
    pub(crate) fn open_settings_at(
        &mut self,
        anchor: SettingsAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let dest = CloakDestination::Settings { sub: anchor.pane() };
        if !self.navigate_destination(dest, window, cx) {
            return false;
        }
        self.update_settings_ui(cx, |ui| ui.reveal(anchor));
        true
    }
}

impl SettingsUiState {
    pub(super) fn reveal(&mut self, anchor: SettingsAnchor) {
        self.select_tab(anchor.tab());
        let s = &mut self.d.sections;
        s.pending = Some(ScrollAnchor::for_handle(s.scroll.clone()));
        s.selected = Some(anchor);
    }
}

impl Sections {
    pub fn mark(&self, anchor: SettingsAnchor, content: impl IntoElement, cx: &App) -> AnyElement {
        if self.selected != Some(anchor) {
            return content.into_any_element();
        }
        let pin = div()
            .id("settings-scroll-position")
            .absolute()
            .left_0()
            .top(-px(12.))
            .size_0()
            .anchor_scroll(self.pending.clone());
        let bar = div()
            .absolute()
            .left_0()
            .top(px(3.))
            .bottom(px(3.))
            .w(px(3.))
            .rounded_full()
            .bg(cx.theme().primary);
        div()
            .id("settings-current-section")
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .child(pin)
            .child(content)
            .child(bar)
            .into_any_element()
    }
}
