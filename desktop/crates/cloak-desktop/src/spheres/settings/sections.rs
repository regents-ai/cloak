//! In-window Settings destinations. The target owns its pane and the layout owns its position.
use super::SettingsUiState;
use crate::workspace::WorkspaceWindow;
use cloak_platform::chrome::{CloakDestination, SettingsSubRoute};
use cloak_ui_kit::ThemeTokens;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

macro_rules! define_anchors {
    ($( $var:ident => $pane:ident : [ $primary:literal $(, $alias:literal)* ] ),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub(crate) enum SettingsAnchor { $($var,)+ }
        impl SettingsAnchor {
            pub(crate) fn pane(self) -> SettingsSubRoute {
                match self { $(Self::$var => SettingsSubRoute::$pane,)+ }
            }
            pub(crate) fn slug(self) -> &'static str {
                match self { $(Self::$var => $primary,)+ }
            }
            pub(crate) fn from_slug(slug: &str) -> Option<Self> {
                match slug { $($primary $(| $alias)* => Some(Self::$var),)+ _ => None }
            }
        }
    };
}

define_anchors! {
    Updates => General : ["updates"],
    RuntimePacks => General : ["runtime-packs"],
    Connections => General : ["security", "security-profile", "connections"],
    ParanoidMode => General : ["paranoid-mode"],
    OfflineSession => General : ["offline", "offline-session"],
    Tor => General : ["tor"],
    Firewall => General : ["firewall"],
    Locale => General : ["locale"],
    History => General : ["history"],
    Voice => General : ["voice"],
    RemoteHosts => RemoteHosts : ["remote-hosts", "hosts", "remotehosts"],
    Appearance => Interface : ["appearance", "interface"],
    Themes => Themes : ["themes", "theme"],
    Shortcuts => Shortcuts : ["shortcuts", "hotkeys"],
    Notifications => Notifications : ["notifications", "alerts"],
    StatusAndProofs => StatusAndProofs : ["status-proofs", "status", "status-and-proofs"],
    TrustProofs => StatusAndProofs : ["proofs", "trust-proofs"],
    Onboarding => StatusAndProofs : ["onboarding"],
    Verification => StatusAndProofs : ["verification"],
    CoverTraffic => Advanced : ["advanced", "cover-traffic"],
    Models => Advanced : ["models"],
    AgentTooltips => Advanced : ["agent-tooltips"],
    SpendGuard => Advanced : ["spend", "spend-guard"],
    PromptRewriter => Advanced : ["prompt-rewriter"],
    Server => Developer : ["port"],
    BreakUi => Developer : ["breakui"],
    Migration => Developer : ["migration"],
    Chrome => Developer : ["chrome"],
    Feedback => Feedback : ["feedback"],
}

impl SettingsAnchor {
    pub(crate) fn from_link(url: &str) -> Option<Self> {
        let (_, r) = cloak_platform::split_cloak_url_scheme(url.trim())?;
        let (path, frag) = r.split_once('#').unwrap_or((r, ""));
        let slug = if !frag.is_empty() {
            frag
        } else {
            path.split('?')
                .next()?
                .trim_end_matches('/')
                .rsplit('/')
                .next()?
        };
        Self::from_slug(&slug.to_ascii_lowercase())
    }
}

pub(crate) fn cloud_settings_anchor(offline: bool) -> SettingsAnchor {
    if offline {
        SettingsAnchor::OfflineSession
    } else {
        SettingsAnchor::Connections
    }
}

#[derive(Clone, Default)]
pub(super) struct Sections {
    pub scroll: ScrollHandle,
    pub pending: Option<ScrollAnchor>,
    pub selected: Option<SettingsAnchor>,
}

impl WorkspaceWindow {
    pub(crate) fn open_cloud_runtime_packs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_settings_at(SettingsAnchor::RuntimePacks, w, cx) {
            self.update_settings_ui(cx, |s| {
                s.expanded_packs |=
                    1 << (crate::runtime_packs::RuntimePackGroup::PrivateCloudSandbox as u8);
            });
        }
    }

    pub(crate) fn open_settings_at(
        &mut self,
        a: SettingsAnchor,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ok = self.navigate_destination(CloakDestination::Settings { sub: a.pane() }, w, cx);
        if ok {
            self.update_settings_ui(cx, |ui| ui.reveal(a));
        }
        ok
    }
}

impl SettingsUiState {
    pub(super) fn reveal(&mut self, anchor: SettingsAnchor) {
        self.select_tab(anchor.pane());
        self.l.sections.pending = Some(ScrollAnchor::for_handle(self.l.sections.scroll.clone()));
        self.l.sections.selected = Some(anchor);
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
        div()
            .id("settings-current-section")
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .p(px(4.))
            .rounded(px(ThemeTokens::RADIUS_CARD + 3.))
            .bg(cx.theme().primary.opacity(0.06))
            .border_1()
            .border_color(cx.theme().primary.opacity(0.35))
            .child(pin)
            .child(content)
            .into_any_element()
    }
}
