//! First-run Welcome to Cloak onboarding modal and non-blocking inline Route Tour strip.
//!
//! Never opens automatically in unit tests, `fixture-pilot`, `read_only_host`, headless CLI
//! probe launches, locked sessions, or non-Normal `BreakUiMode`. Persists completion only in
//! `Normal` mode when not read-only and not locked.

use crate::state::{AppSession, CloakSphere, SessionPosture};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
use cloak_ui_kit::{
    BrandMark, Btn, ConfirmSheet, Format, LucideIcon, NoticeTone, PostureBanner, StatusPill,
    ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;

/// Inputs deciding whether a newly opened window should auto-open onboarding or the tour strip.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OnboardingInit {
    pub completed: bool,
    pub tour_dismissed: bool,
    pub read_only_host: bool,
    pub fixture_mode: bool,
    pub headless_cli_probe: bool,
    pub locked: bool,
    pub break_ui_active: bool,
    pub prefs_load_error: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingOnboardingResume {
    Tour(usize),
    ResumeTour,
    Sphere(CloakSphere),
    PairPhone,
}

/// Per-window UI state for the Welcome modal and non-blocking inline Route Tour strip.
#[derive(Debug, Clone, Default)]
pub(crate) struct OnboardingState {
    pub modal_open: bool,
    pub step: usize,
    pub tour_open: bool,
    pub tour_index: usize,
    selected_profile: Option<(SessionPosture, SecurityProfile)>,
    pub mode_error: Option<String>,
    pub backdrop_press_started: bool,
    pending_after_unlock: Option<PendingOnboardingResume>,
}

impl OnboardingState {
    pub(crate) fn initial(init: OnboardingInit) -> Self {
        let allow_auto = !cfg!(test)
            && !init.read_only_host
            && !init.fixture_mode
            && !init.headless_cli_probe
            && !init.locked
            && !init.break_ui_active
            && !init.prefs_load_error;
        let modal_open = allow_auto && !init.completed;
        Self {
            modal_open,
            tour_open: allow_auto && init.completed && !init.tour_dismissed,
            ..Self::default()
        }
    }

    pub(crate) fn open_replay(&mut self) {
        *self = Self {
            modal_open: true,
            tour_index: self.tour_index,
            ..Self::default()
        };
    }

    fn close_modal(&mut self) {
        self.modal_open = false;
        self.selected_profile = None;
        self.mode_error = None;
        self.backdrop_press_started = false;
    }

    pub(crate) fn close_for_lock(&mut self) {
        let was_tour = self.tour_open;
        self.close_modal();
        self.tour_open = false;
        if was_tour && self.pending_after_unlock.is_none() {
            self.pending_after_unlock = Some(PendingOnboardingResume::ResumeTour);
        }
    }

    pub(crate) fn has_pending_after_unlock(&self) -> bool {
        self.pending_after_unlock.is_some()
    }

    pub(crate) fn pending_unlock_hint(&self) -> Option<&'static str> {
        match self.pending_after_unlock? {
            PendingOnboardingResume::Tour(_) | PendingOnboardingResume::ResumeTour => {
                Some("Unlock to continue the Route Tour.")
            }
            PendingOnboardingResume::Sphere(_) => Some("Unlock to continue setup."),
            PendingOnboardingResume::PairPhone => Some("Unlock to continue to Phone Pairing."),
        }
    }

    pub(crate) fn clamp_tour_to_visible(&mut self, hidden: &BTreeSet<String>) {
        self.tour_index = visible_tour_index(self.tour_index, hidden);
    }

    pub(crate) fn sync_active_sphere(&mut self, sphere: CloakSphere) {
        if let Some(idx) = tour_index_for_sphere(sphere) {
            self.tour_index = idx;
        }
    }

    pub(crate) fn active_index(&self, sphere: CloakSphere) -> usize {
        tour_index_for_sphere(sphere).unwrap_or(self.tour_index.min(TOUR_ROUTES.len() - 1))
    }
}

struct TourRouteSpec {
    sphere: CloakSphere,
    name: &'static str,
    example: &'static str,
}

impl TourRouteSpec {
    fn example_for_port(&self, door_port: u16) -> SharedString {
        if self.example.contains("{port}") {
            self.example
                .replace("{port}", &door_port.to_string())
                .into()
        } else {
            self.example.into()
        }
    }

    fn visible(&self, hidden: &BTreeSet<String>) -> bool {
        self.sphere == CloakSphere::Chat || !hidden.contains(self.sphere.id())
    }
}

const TOUR_ROUTES: &[TourRouteSpec] = &[
    TourRouteSpec {
        sphere: CloakSphere::Chat,
        name: "Quill",
        example: "Start a chat, check today’s work and review requests from your agents.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Local,
        name: "Local AI",
        example: "Run AI models and voice directly on your computer — fast, private, and free.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Cloud,
        name: "Confidential Cloud",
        example: "Use private cloud models with built-in spend limits whenever you want extra power.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Apps,
        name: "Connect Agents",
        example: "Add Cloak tools to your coding agents over MCP. Keep your current models.",
    },
    TourRouteSpec {
        sphere: CloakSphere::PrivateFunds,
        name: "Money",
        example: "Manage accounts, review payments and open privacy tools. Check amounts before signing.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Work,
        name: "Work & Earn",
        example: "Earn and run supervised tasks where every external action waits for your approval.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Regents,
        name: "Regents Apps",
        example: "Browse Regents apps and pair your phone to monitor or approve actions.",
    },
];

fn tour_index_for_sphere(sphere: CloakSphere) -> Option<usize> {
    TOUR_ROUTES.iter().position(|route| route.sphere == sphere)
}

fn visible_tour_index(index: usize, hidden: &BTreeSet<String>) -> usize {
    let idx = index.min(TOUR_ROUTES.len() - 1);
    if TOUR_ROUTES[idx].visible(hidden) {
        idx
    } else {
        TOUR_ROUTES
            .iter()
            .position(|route| route.visible(hidden))
            .unwrap_or(0)
    }
}

struct ModeChoice {
    profile: SecurityProfile,
    id: &'static str,
    title: &'static str,
    badge: &'static str,
    summary: &'static str,
}

const MODE_CHOICES: &[ModeChoice] = &[
    ModeChoice {
        profile: SecurityProfile::PrivateCloud,
        id: "onboarding-mode-all",
        title: "Normal Web",
        badge: "Default",
        summary: "Local AI and private cloud providers.",
    },
    ModeChoice {
        profile: SecurityProfile::AnonCloud,
        id: "onboarding-mode-anon",
        title: "Anon only",
        badge: "Tor",
        summary: "Cloud AI routed through Tor.",
    },
    ModeChoice {
        profile: SecurityProfile::LocalOnly,
        id: "onboarding-mode-local",
        title: "Local only",
        badge: "On device",
        summary: crate::state::LOCAL_ONLY_SUMMARY,
    },
];

struct GalleryCard {
    sphere: CloakSphere,
    id: &'static str,
    title: &'static str,
    top_hex: u32,
    bot_hex: u32,
    icon: Option<LucideIcon>,
}

const GALLERY_CARDS: &[GalleryCard] = &[
    GalleryCard {
        sphere: CloakSphere::Local,
        id: "onboarding-card-local",
        title: "Local AI",
        top_hex: 0x3b82f6,
        bot_hex: 0x2563eb,
        icon: Some(LucideIcon::Laptop),
    },
    GalleryCard {
        sphere: CloakSphere::Cloud,
        id: "onboarding-card-cloud",
        title: "Confidential Cloud",
        top_hex: 0x0ea5e9,
        bot_hex: 0x0284c7,
        icon: Some(LucideIcon::Cloud),
    },
    GalleryCard {
        sphere: CloakSphere::PrivateFunds,
        id: "onboarding-card-private",
        title: "Money",
        top_hex: 0x10b981,
        bot_hex: 0x059669,
        icon: Some(LucideIcon::ShieldLock),
    },
    GalleryCard {
        sphere: CloakSphere::Work,
        id: "onboarding-card-work",
        title: "Work & Earn",
        top_hex: 0xf59e0b,
        bot_hex: 0xd97706,
        icon: Some(LucideIcon::Briefcase),
    },
    GalleryCard {
        sphere: CloakSphere::Regents,
        id: "onboarding-card-regents",
        title: "Regents Apps",
        top_hex: 0x8b5cf6,
        bot_hex: 0x6d28d9,
        icon: None,
    },
    GalleryCard {
        sphere: CloakSphere::Apps,
        id: "onboarding-card-apps",
        title: "Connect Agents",
        top_hex: 0xf97316,
        bot_hex: 0xea580c,
        icon: Some(LucideIcon::Plug),
    },
];

const STEPS: &[(&str, &str)] = &[
    (
        "Choose how Cloak connects",
        "Change this anytime in Settings.",
    ),
    ("Explore Cloak", "Pick anywhere to start."),
];
const TOTAL_STEPS: usize = STEPS.len();

#[derive(Clone, Copy)]
enum Finish {
    Tour(usize),
    Sphere(CloakSphere),
    PairPhone,
    GetStarted,
}

fn finish_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    finish: Finish,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    Btn::v_win_act(
        id,
        label,
        Btn::active_kind(matches!(finish, Finish::GetStarted)),
        move |this, window, cx| this.finish_onboarding(finish, window, cx),
        cx,
    )
}

fn finish_actions(phone_id: Option<&'static str>, cx: &Context<WorkspaceWindow>) -> Div {
    UiSurface::row_wrap().when_some(phone_id, |row, id| {
        row.child(finish_button(id, "Pair Phone", Finish::PairPhone, cx))
    })
}

fn guide_row(
    heading: Div,
    description: impl Into<SharedString>,
    action: impl IntoElement,
    cx: &App,
) -> Div {
    let tokens = ThemeTokens::of(cx);
    UiSurface::bar()
        .justify_between()
        .rounded(px(ThemeTokens::RADIUS_CARD))
        .bg(tokens.card_surface)
        .border_1()
        .border_color(tokens.border_subtle)
        .child(
            v_flex()
                .flex_1()
                .min_w(px(160.))
                .max_w_full()
                .gap_0p5()
                .child(heading)
                .child(UiSurface::quiet(description, cx)),
        )
        .child(action)
}

fn choice_row(
    title: impl Into<SharedString>,
    badge: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    action: impl IntoElement,
    cx: &App,
) -> Div {
    let heading = h_flex()
        .gap_1p5()
        .flex_wrap()
        .child(UiSurface::heading_xs(title).text_color(cx.theme().foreground))
        .child(StatusPill::label(badge, NoticeTone::Neutral, cx));
    guide_row(heading, summary, action, cx)
        .p_2p5()
        .items_start()
}

impl WorkspaceWindow {
    pub fn is_onboarding_open(&self) -> bool {
        self.onboarding.modal_open || self.onboarding.tour_open
    }

    pub fn replay_onboarding_and_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        if self.help_open {
            self.close_help_guide(window, cx);
        }
        self.dismiss_command_wheel(window, cx);
        self.dismiss_quick_bar(window, cx);
        self.close_transient_popovers();
        self.onboarding.open_replay();
        window.focus(&self.onboarding_focus, cx);
        cx.notify();
    }

    fn onboarding_mode_disabled_reason(
        &self,
        sess: &AppSession,
        door: &DoorGatewaySnapshot,
        cx: &mut App,
    ) -> Option<&'static str> {
        if self.service.has_external_readonly_host() {
            Some("Read-only preview — connection mode cannot be changed here.")
        } else if self.is_any_break_ui_active(cx) {
            Some("BreakUI preview active — connection mode changes are paused.")
        } else if door.paranoid.enabled {
            Some("Paranoid Mode is currently on and locks this switch.")
        } else if sess.offline_session_enforced {
            Some("Offline Session is active — turn it off in Settings to change modes.")
        } else {
            None
        }
    }

    pub(crate) fn dismiss_onboarding_modal(
        &mut self,
        dismiss_tour: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.close_modal();
        if dismiss_tour {
            self.onboarding.tour_open = false;
            self.onboarding.pending_after_unlock = None;
        }
        self.persist_onboarding_flags(Some(true), dismiss_tour.then_some(true), cx);
        window.focus(&self.window_focus, cx);
        cx.notify();
    }

    /// Only a choice made on this screen can change the current connection mode.
    fn finish_onboarding(&mut self, finish: Finish, window: &mut Window, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        if sess.locked || self.is_any_break_ui_active(cx) {
            self.onboarding.close_for_lock();
            self.onboarding.pending_after_unlock = None;
            cx.notify();
            return;
        }
        let staged = self.onboarding.selected_profile.take();
        if let Some((shown, profile)) = staged {
            let door = self.service.door_gateway_snapshot();
            let result = match self.onboarding_mode_disabled_reason(&sess, &door, cx) {
                Some(reason) => Err(reason.to_owned()),
                None => self.set_security_profile_from_ui_checked(profile, shown, cx),
            };
            if let Err(err) = result {
                self.onboarding.mode_error = Some(err);
                self.onboarding.step = 0;
                cx.notify();
                return;
            }
        }
        self.onboarding.close_modal();
        let locked_now = self.session.read(cx).locked;
        let hidden = self.settings_hidden_spheres(cx);
        let dismiss_tour = !matches!(finish, Finish::Tour(_));
        self.onboarding.tour_open = !dismiss_tour && !locked_now;
        self.onboarding.pending_after_unlock = match finish {
            Finish::Tour(index) => {
                let idx = visible_tour_index(index, &hidden);
                self.select_tour_route(idx);
                locked_now.then_some(PendingOnboardingResume::Tour(idx))
            }
            Finish::PairPhone => locked_now.then_some(PendingOnboardingResume::PairPhone),
            Finish::Sphere(sphere) => locked_now.then_some(PendingOnboardingResume::Sphere(sphere)),
            Finish::GetStarted => None,
        };
        self.persist_onboarding_flags_inner(Some(true), Some(dismiss_tour), staged.is_some(), cx);
        match finish {
            Finish::PairPhone if !locked_now => {
                self.return_link = None;
                self.close_transient_popovers();
                let dest = CloakDestination::regents(RegentsSubRoute::Companion);
                let _ = self.navigate_destination(dest, window, cx);
            }
            Finish::Tour(_) if !locked_now => self.navigate_tour_route(window, cx),
            Finish::Sphere(sphere) if !locked_now => {
                self.open_onboarding_sphere(sphere, window, cx)
            }
            _ => window.focus(&self.window_focus, cx),
        }
        cx.notify();
    }

    pub(crate) fn resume_onboarding_after_unlock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let Some(pending) = self.onboarding.pending_after_unlock.take() else {
            return;
        };
        let hidden = self.settings_hidden_spheres(cx);
        match pending {
            PendingOnboardingResume::Tour(index) => {
                let idx = visible_tour_index(index, &hidden);
                self.onboarding.tour_open = true;
                self.select_tour_route(idx);
                self.navigate_tour_route(window, cx);
            }
            PendingOnboardingResume::ResumeTour => {
                if !self.onboarding.modal_open {
                    self.onboarding.clamp_tour_to_visible(&hidden);
                    self.onboarding.tour_open = true;
                }
            }
            PendingOnboardingResume::Sphere(sphere) => {
                if !hidden.contains(sphere.id()) {
                    self.open_onboarding_sphere(sphere, window, cx);
                }
            }
            PendingOnboardingResume::PairPhone => {
                self.return_link = None;
                self.close_transient_popovers();
                let dest = CloakDestination::regents(RegentsSubRoute::Companion);
                let _ = self.navigate_destination(dest, window, cx);
            }
        }
        cx.notify();
    }

    fn open_onboarding_sphere(
        &mut self,
        sphere: CloakSphere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.return_link = None;
        self.close_transient_popovers();
        let dest = Self::default_destination_for_sphere(sphere);
        let _ = self.navigate_destination(dest, window, cx);
    }

    fn select_tour_route(&mut self, index: usize) {
        self.onboarding.tour_index = index.min(TOUR_ROUTES.len() - 1);
        self.return_link = None;
        self.close_transient_popovers();
    }

    fn navigate_tour_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sphere = TOUR_ROUTES[self.onboarding.tour_index].sphere;
        let dest = Self::default_destination_for_sphere(sphere);
        let _ = self.navigate_destination(dest, window, cx);
    }

    fn start_tour_at_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.modal_open = false;
        self.onboarding.tour_open = true;
        self.select_tour_route(idx);
        self.navigate_tour_route(window, cx);
        cx.notify();
    }

    fn step_route_tour(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.settings_hidden_spheres(cx);
        let mut index = self.onboarding.active_index(self.active_sphere);
        let len = TOUR_ROUTES.len();
        let stride = if forward { 1 } else { len - 1 };
        for _ in 0..len {
            index = (index + stride) % len;
            if TOUR_ROUTES[index].visible(&hidden) {
                break;
            }
        }
        self.select_tour_route(index);
        self.navigate_tour_route(window, cx);
        cx.notify();
    }

    fn dismiss_route_tour(&mut self, cx: &mut Context<Self>) {
        self.onboarding.tour_open = false;
        self.onboarding.pending_after_unlock = None;
        self.persist_onboarding_flags(None, Some(true), cx);
        cx.notify();
    }

    pub(crate) fn render_route_tour_strip(
        &self,
        door_port: u16,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.onboarding.tour_open
            || self.onboarding.modal_open
            || self.help_open
            || self.session.read(cx).locked
        {
            return None;
        }
        let idx = self.onboarding.active_index(self.active_sphere);
        let spec = &TOUR_ROUTES[idx];
        let accent = NoticeTone::InfoBlue.border_color(cx);
        let badge = StatusPill::label(
            format!("Tour {}/{} · {}", idx + 1, TOUR_ROUTES.len(), spec.name),
            NoticeTone::InfoBlue,
            cx,
        )
        .flex_shrink_0()
        .font_features(ThemeTokens::tabular_nums());
        let example = div()
            .flex_1()
            .min_w(px(140.))
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(spec.example_for_port(door_port));
        let directions = [
            ("route-tour-prev", "Previous", false),
            ("route-tour-next", "Next", true),
        ];
        let actions = UiSurface::row_wrap()
            .gap_1()
            .when(self.active_sphere == CloakSphere::Settings, |row| {
                row.child(Btn::v_win_act(
                    "route-tour-resume",
                    format!("Open {}", spec.name),
                    Btn::Ghost,
                    move |this, window, cx| this.start_tour_at_index(idx, window, cx),
                    cx,
                ))
            })
            .children(directions.map(|(id, label, forward)| {
                Btn::v_win_act(
                    id,
                    label,
                    Btn::active_kind(forward && idx + 1 < TOUR_ROUTES.len()),
                    move |this, window, cx| this.step_route_tour(forward, window, cx),
                    cx,
                )
            }))
            .child(Btn::view(
                "route-tour-done",
                "Done",
                Btn::active_kind(idx + 1 == TOUR_ROUTES.len()),
                false,
                Self::dismiss_route_tour,
                cx,
            ));

        Some(
            UiSurface::banner_bar("route-tour-strip", cx)
                .px_3()
                .py_1p5()
                .gap_2()
                .border_color(accent)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .flex_wrap()
                        .child(badge)
                        .child(example),
                )
                .child(actions)
                .into_any_element(),
        )
    }

    fn onboarding_footer(&self, step: usize, dots: Div, cx: &mut Context<Self>) -> Div {
        let back = h_flex()
            .gap_1()
            .when(step > 0, |row| {
                row.child(Btn::v_ghost(
                    "onboarding-back",
                    "Back",
                    |this, cx| {
                        this.onboarding.step = this.onboarding.step.saturating_sub(1);
                        cx.notify();
                    },
                    cx,
                ))
            })
            .child(Btn::v_win_act(
                "onboarding-skip",
                "Skip",
                Btn::Ghost,
                |this, window, cx| this.dismiss_onboarding_modal(true, window, cx),
                cx,
            ));
        let next = if step + 1 < TOTAL_STEPS {
            h_flex().child(Btn::v_primary(
                "onboarding-next",
                "Next",
                false,
                |this, cx| {
                    this.onboarding.step = (this.onboarding.step + 1).min(TOTAL_STEPS - 1);
                    cx.notify();
                },
                cx,
            ))
        } else {
            let show_phone = !self.is_sphere_hidden(CloakSphere::Regents, cx);
            let actions = [
                ("onboarding-start-tour", "Start Tour", Finish::Tour(0)),
                ("onboarding-get-started", "Get Started", Finish::GetStarted),
            ];
            finish_actions(show_phone.then_some("onboarding-pair-phone"), cx)
                .children(actions.map(|(id, label, finish)| finish_button(id, label, finish, cx)))
        };
        UiSurface::bar()
            .px_5()
            .py_3()
            .justify_between()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(back)
            .child(dots)
            .child(next)
    }

    fn clear_onboarding_press<Event>(&mut self, _: &Event, _: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.backdrop_press_started = false;
        cx.stop_propagation();
    }

    pub(crate) fn render_onboarding_modal(
        &self,
        door: &DoorGatewaySnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.onboarding.modal_open || self.session.read(cx).locked {
            return None;
        }
        let step = self.onboarding.step.min(TOTAL_STEPS - 1);
        let (step_title, step_sub) = STEPS[step];
        let body = match step {
            0 => self.render_onboarding_step_modes(door, cx),
            _ => self.render_onboarding_step_gallery(cx),
        };
        let dots = h_flex().gap_1p5().children((0..TOTAL_STEPS).map(|index| {
            let active = index == step;
            let color = if active {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground.opacity(0.35)
            };
            Button::new(("onboarding-step-dot", index))
                .xsmall()
                .ghost()
                .p_0()
                .size(px(24.))
                .aria_selected(active)
                .active(|s| s.opacity(0.88))
                .accessibility_label(format!(
                    "Step {} of {TOTAL_STEPS} · {}",
                    index + 1,
                    STEPS[index].0
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding.step = index;
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(if active { 14. } else { 7. }))
                        .h(px(7.))
                        .rounded_full()
                        .bg(color),
                )
        }));

        let tokens = ThemeTokens::of(cx);
        let card = v_flex()
            .id("onboarding-modal-card")
            .track_focus(&self.onboarding_focus)
            .w_full()
            .max_w(px(620.))
            .max_h_full()
            .min_w_0()
            .rounded(px(ThemeTokens::RADIUS_MODAL))
            .bg(tokens.canvas)
            .border_1()
            .border_color(tokens.border_subtle)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::clear_onboarding_press))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::clear_onboarding_press))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .px_5()
                    .pt_4()
                    .pb_3()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(h_flex().child(StatusPill::count(
                                format!("Step {} of {TOTAL_STEPS}", step + 1),
                                cx,
                            )))
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child("Welcome to Cloak"),
                            )
                            .child(UiSurface::quiet(
                                "Local AI. Cloud power. Private money.",
                                cx,
                            )),
                    )
                    .child(Btn::close_icon(
                        "onboarding-close",
                        "Close welcome guide",
                        14.0,
                        cx.listener(|this, _, window, cx| {
                            this.dismiss_onboarding_modal(true, window, cx);
                        }),
                    )),
            )
            .child(
                ConfirmSheet::clamped_scroll("onboarding-modal-scroll", window)
                    .flex_1()
                    .min_h(px(80.))
                    .px_5()
                    .py_3p5()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                UiSurface::heading_sm(step_title).text_color(cx.theme().foreground),
                            )
                            .child(UiSurface::quiet(step_sub, cx)),
                    )
                    .child(body),
            )
            .child(self.onboarding_footer(step, dots, cx));

        Some(
            div()
                .id("onboarding-modal-backdrop")
                .absolute()
                .inset_0()
                .size_full()
                .occlude()
                .bg(cx.theme().overlay)
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.onboarding.backdrop_press_started = true;
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        if std::mem::take(&mut this.onboarding.backdrop_press_started) {
                            this.dismiss_onboarding_modal(true, window, cx);
                        }
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    fn render_onboarding_step_modes(
        &self,
        door: &DoorGatewaySnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let sess = self.session.read(cx).clone();
        let disabled_note = self.onboarding_mode_disabled_reason(&sess, door, cx);
        let disabled = disabled_note.is_some();
        let shown = SessionPosture::from_session(&sess);
        let chosen = self
            .onboarding
            .selected_profile
            .filter(|(base, _)| !disabled && shown.same_network_posture(*base))
            .map_or(shown.profile, |(_, profile)| profile);
        UiSurface::col()
            .gap_2()
            .children(MODE_CHOICES.iter().map(|choice| {
                let profile = choice.profile;
                let selected = chosen == profile;
                let badge = if profile == SecurityProfile::AnonCloud && !disabled {
                    Format::pick(
                        door.cover_traffic.tor_available,
                        "Tor connected",
                        "Tor on demand",
                    )
                } else {
                    choice.badge
                };
                let label = Format::pick(selected, "Selected", "Use");
                let button = Btn::view(
                    choice.id,
                    label,
                    Btn::active_kind(selected),
                    disabled,
                    move |this, cx| {
                        if disabled {
                            return;
                        }
                        this.onboarding.selected_profile =
                            (profile != shown.profile).then_some((shown, profile));
                        this.onboarding.mode_error = None;
                        cx.notify();
                    },
                    cx,
                )
                .accessibility_label(format!("{} · {label}", choice.title))
                .aria_selected(selected)
                .w(px(80.))
                .flex_shrink_0()
                .opacity(0.)
                .group_hover("welcome-mode", |s| s.opacity(1.))
                .focus_visible(|s| s.opacity(1.));
                choice_row(choice.title, badge, choice.summary, button, cx)
                    .group("welcome-mode")
                    .when(selected, |row| row.border_color(cx.theme().primary))
            }))
            .children(disabled_note.map(|note| UiSurface::quiet(note, cx)))
            .children(
                self.onboarding
                    .mode_error
                    .clone()
                    .map(|err| PostureBanner::new(NoticeTone::ErrorRed, err).render(cx)),
            )
    }

    fn render_onboarding_step_gallery(&self, cx: &mut Context<Self>) -> Div {
        let tokens = ThemeTokens::of(cx);
        let hidden = self.settings_hidden_spheres(cx);
        let cards = GALLERY_CARDS
            .iter()
            .filter(|card| !hidden.contains(card.sphere.id()));
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2p5()
            .children(cards.map(|card| {
                let sphere = card.sphere;
                let badge = match card.icon {
                    Some(icon) => BrandMark::squircle(icon, card.top_hex, card.bot_hex, 36.),
                    None => div()
                        .size(px(36.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(9.))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(rgb(card.top_hex), 0.),
                            linear_color_stop(rgb(card.bot_hex), 1.),
                        ))
                        .child(BrandMark::crown(20., rgb(0xffffff).into())),
                };
                div()
                    .id(card.id)
                    .flex_1()
                    .min_w(px(156.))
                    .px_3p5()
                    .py_4()
                    .rounded(px(ThemeTokens::RADIUS_CARD))
                    .bg(tokens.card_surface)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().primary))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.finish_onboarding(Finish::Sphere(sphere), window, cx);
                    }))
                    .child(
                        v_flex()
                            .items_center()
                            .justify_center()
                            .gap_2p5()
                            .child(badge)
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .text_center()
                                    .child(card.title),
                            ),
                    )
            }))
    }
}
