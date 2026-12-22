//! First-run Welcome to Cloak onboarding modal and non-blocking inline Route Tour strip.
//!
//! Never opens automatically in unit tests, `fixture-pilot`, `read_only_host`, headless CLI
//! probe launches, locked sessions, or non-Normal `BreakUiMode`. Persists completion only in
//! `Normal` mode when not read-only and not locked.

use crate::state::{AppSession, CloakSphere};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
use cloak_ui_kit::{
    Btn, ConfirmSheet, Format, NoticeTone, PostureBanner, StatusPill, ThemeTokens, UiSurface,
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
    PairPhone,
}

/// Per-window UI state for the Welcome modal and non-blocking inline Route Tour strip.
#[derive(Debug, Clone, Default)]
pub(crate) struct OnboardingState {
    pub modal_open: bool,
    pub step: usize,
    pub tour_open: bool,
    pub tour_index: usize,
    pub selected_profile: Option<SecurityProfile>,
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
        Self {
            modal_open: allow_auto && !init.completed,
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

    fn staged_profile(&self, current: SecurityProfile) -> Option<SecurityProfile> {
        self.selected_profile.filter(|&profile| profile != current)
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
    headline: &'static str,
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
        name: "Chat",
        headline: "Private Chat & Project Agent",
        example: "Ask a model to review a project folder — staged edits wait in a diff for your \
                  approval before writing to disk, and your first message locks the route so history \
                  stays isolated.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Local,
        name: "Local",
        headline: "Models, Files, Voice & Offline Packs",
        example: "Download a hardware-matched GGUF or MLX model, sync verified Model Swarm snapshots, \
                  or import an offline model file to run chats and voice at $0 without internet.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Cloud,
        name: "Cloud",
        headline: "Cloud Providers & Credits",
        example: "Compare NEAR AI, Venice, Phala, zkAPI, Orbio, and other routes side by side, check \
                  exact spend caps, and add keys or credits only when you choose to step beyond local.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Apps,
        name: "Apps",
        headline: "Connected Apps & Agent Home",
        example: "Route Claude Code, Codex, or other coding tools through CloakDoor on \
                  127.0.0.1:{port}. Secrets are blocked before sending, and agent proposals wait in \
                  one inbox.",
    },
    TourRouteSpec {
        sphere: CloakSphere::PrivateFunds,
        name: "Private Funds",
        headline: "Shielded Balances & Clear Signing",
        example: "Inspect opt-in shielded wallets and confirm exact human-readable amounts before \
                  signing. Optional prover packs download over Tor, and leaving clears active QR slots.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Work,
        name: "Work",
        headline: "Supervised Work & Research",
        example: "Track Taskmarket tasks, Yukon research runs, or other supported work surfaces where \
                  agents prepare drafts and every external action stays gated behind your review.",
    },
    TourRouteSpec {
        sphere: CloakSphere::Regents,
        name: "Regents",
        headline: "All Apps, Identities & Mobile Pairing",
        example: "Browse Regents apps, check agent identities, and pair Regents Mobile to monitor \
                  active runs or approve sensitive actions from your phone.",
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
        profile: SecurityProfile::LocalOnly,
        id: "onboarding-mode-local",
        title: "Local only",
        badge: "Default",
        summary: "Zero external egress. Local models, files, and voice stay on this computer, and \
                  CloakDoor only accepts loopback traffic on 127.0.0.1.",
    },
    ModeChoice {
        profile: SecurityProfile::AnonCloud,
        id: "onboarding-mode-anon",
        title: "Anon only",
        badge: "Tor",
        summary: "Tor-routed anonymous cloud with optional prompt rewriting and bounded cover traffic \
                  (turned on automatically by Paranoid Mode). Requires Tor to be running (and \
                  supported routes) before cloud requests can send.",
    },
    ModeChoice {
        profile: SecurityProfile::PrivateCloud,
        id: "onboarding-mode-all",
        title: "All modes",
        badge: "Cloud + Local",
        summary: "Allows local AI, configured private cloud providers, and opt-in private funds. \
                  Nothing bills or connects automatically until you pick a route or add keys.",
    },
];

fn mode_title(profile: SecurityProfile) -> &'static str {
    MODE_CHOICES
        .iter()
        .find(|choice| choice.profile == profile)
        .map_or("Local only", |choice| choice.title)
}

const STEPS: &[(&str, &str, &str)] = &[
    (
        "STEP 1 OF 3 · WELCOME & SECURITY",
        "Choose your allowed connections",
        "One switch governs Chat, connected coding tools, and background checks. \
         You can change it anytime from the sidebar pill or Settings.",
    ),
    (
        "STEP 2 OF 3 · ROUTE TOUR",
        "Seven spheres, one calm workspace",
        "Pick any sphere below to jump straight there with a non-blocking tour bar, \
         or press Next for keyboard shortcuts.",
    ),
    (
        "STEP 3 OF 3 · READY TO GO",
        "Quick keyboard shortcuts",
        "Move around Cloak without leaving the keyboard. Replay this walkthrough anytime \
         from Settings → Status & Proofs or the Cloak Guide header.",
    ),
];
const TOTAL_STEPS: usize = STEPS.len();

#[derive(Clone, Copy)]
enum Finish {
    Tour(usize),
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

    /// Commits any staged Step 1 security profile change once on finish (since switching
    /// profiles triggers the service's intentional hard-lock teardown to refresh session epoch),
    /// then persists onboarding flags and launches (or queues across unlock) Tour or Phone Pairing.
    fn finish_onboarding(&mut self, finish: Finish, window: &mut Window, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        if sess.locked || self.is_any_break_ui_active(cx) {
            self.onboarding.close_for_lock();
            self.onboarding.pending_after_unlock = None;
            cx.notify();
            return;
        }
        let staged = self.onboarding.staged_profile(sess.security_profile);
        if let Some(profile) = staged {
            let door = self.service.door_gateway_snapshot();
            let result = match self.onboarding_mode_disabled_reason(&sess, &door, cx) {
                Some(reason) => Err(reason.to_owned()),
                None => self.set_security_profile_from_ui_checked(profile, cx),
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
            PendingOnboardingResume::PairPhone => {
                self.return_link = None;
                self.close_transient_popovers();
                let dest = CloakDestination::regents(RegentsSubRoute::Companion);
                let _ = self.navigate_destination(dest, window, cx);
            }
        }
        cx.notify();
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
        let accent = rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark()));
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
                    Btn::Ghost,
                    move |this, window, cx| this.step_route_tour(forward, window, cx),
                    cx,
                )
            }))
            .child(Btn::v_primary(
                "route-tour-done",
                "Done",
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
        let (eyebrow, step_title, step_sub) = STEPS[step];
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let body = match step {
            0 => self.render_onboarding_step_modes(door, cx),
            1 => self.render_onboarding_step_routes(door_port, cx),
            _ => self.render_onboarding_step_shortcuts(cx),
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
                .p(px(3.))
                .accessibility_label(format!("Step {} of {TOTAL_STEPS}", index + 1))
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
            .max_w(px(580.))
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
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_semibold()
                                    .text_color(cx.theme().primary)
                                    .child(eyebrow),
                            )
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
                .bg(hsla(0., 0., 0., 0.36))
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
        let staged = self
            .onboarding
            .staged_profile(sess.security_profile)
            .filter(|_| !disabled);
        let chosen = staged.unwrap_or(sess.security_profile);
        let pending_note = staged.map(|profile| {
            format!(
                "Switching to {} applies when you finish setup, locks Cloak once to refresh \
                 session security, and resumes your chosen next step after unlock.",
                mode_title(profile)
            )
        });
        let tor_note = (chosen == SecurityProfile::AnonCloud).then_some(Format::pick(
            door.cover_traffic.tor_available,
            "Tor status: SOCKS5 connected.",
            "Tor status: not running — Tor-routed cloud requests are blocked until Tor is running.",
        ));

        UiSurface::col()
            .children(MODE_CHOICES.iter().map(|choice| {
                let profile = choice.profile;
                let selected = chosen == profile;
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
                        this.onboarding.selected_profile = Some(profile);
                        this.onboarding.mode_error = None;
                        cx.notify();
                    },
                    cx,
                );
                choice_row(choice.title, choice.badge, choice.summary, button, cx)
                    .when(selected, |row| row.border_color(cx.theme().primary))
            }))
            .children(
                disabled_note
                    .into_iter()
                    .chain(tor_note)
                    .map(|note| UiSurface::quiet(note, cx)),
            )
            .children(pending_note.map(|note| UiSurface::quiet(note, cx)))
            .children(
                self.onboarding
                    .mode_error
                    .clone()
                    .map(|err| PostureBanner::new(NoticeTone::ErrorRed, err).render(cx)),
            )
    }

    fn render_onboarding_step_routes(&self, door_port: u16, cx: &mut Context<Self>) -> Div {
        let hidden = self.settings_hidden_spheres(cx);
        let modifiers = self
            .service
            .platform_capabilities()
            .sphere_shortcut_prefix();
        // Keep original shortcut numbers when hidden spheres are skipped. Chat is always visible.
        let routes = TOUR_ROUTES
            .iter()
            .enumerate()
            .filter(|(_, route)| route.visible(&hidden));
        UiSurface::col()
            .gap_1p5()
            .children(routes.map(|(index, route)| {
                let phone_id =
                    (route.sphere == CloakSphere::Regents).then_some("onboarding-pair-phone-step2");
                let slug = route.sphere.id().trim_start_matches("sphere-");
                let actions = finish_actions(phone_id, cx).child(finish_button(
                    format!("onboarding-go-{slug}"),
                    format!("Go to {}", route.name),
                    Finish::Tour(index),
                    cx,
                ));
                choice_row(
                    format!("{} · {}", route.name, route.headline),
                    format!("{modifiers}{}", index + 1),
                    route.example_for_port(door_port),
                    actions,
                    cx,
                )
            }))
    }

    fn render_onboarding_step_shortcuts(&self, cx: &mut Context<Self>) -> Div {
        let db_path = self.service.db_path();
        let mut shortcut = |action: &str| {
            crate::spheres::settings::shortcut_display_for(&self.window_id, &db_path, action, cx)
        };
        let popout_key = shortcut("pop_out_chat");
        let quick_bar_key = shortcut("quick_bar");
        let wheel_key = shortcut("command_wheel");
        let (spheres_key, nav_key) = self
            .service
            .platform_capabilities()
            .onboarding_shortcut_labels();
        let rows = [
            (
                spheres_key.to_owned(),
                "Switch spheres",
                "Jump between Chat, Local, Cloud, Apps, Private Funds, Work, and Regents.",
            ),
            (
                "F1".to_owned(),
                "Offline Help",
                "Open the bundled Cloak Guide offline anytime with instant search.",
            ),
            (
                popout_key,
                "Pop-Out Chat",
                "Open the active conversation in a separate window, or dock it back.",
            ),
            (
                format!("{quick_bar_key} · {wheel_key}"),
                "Quick Bar & Command Wheel",
                "Launch quick actions or the 6-sector wheel (customize in Settings → Shortcuts).",
            ),
            (
                nav_key.to_owned(),
                "Back, Settings & Dismiss",
                "Follow return links, open Settings, or close open popovers and modals.",
            ),
        ];
        let live_profile = self.session.read(cx).security_profile;
        let pending_note = self.onboarding.staged_profile(live_profile).map(|profile| {
            format!(
                "Finishing applies {} (locking Cloak once to refresh session security, then \
                 resuming Tour or Phone Pairing after unlock). Skip keeps {}.",
                mode_title(profile),
                mode_title(live_profile)
            )
        });
        UiSurface::col()
            .gap_1p5()
            .children(rows.into_iter().map(|(keys, title, desc)| {
                let keycap = div()
                    .flex_shrink_0()
                    .px_2()
                    .py_0p5()
                    .rounded(px(ThemeTokens::RADIUS_INPUT))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .font_medium()
                    .child(keys);
                guide_row(UiSurface::heading_xs(title), desc, keycap, cx)
                    .px_3()
                    .py_2()
                    .gap_3()
            }))
            .children(pending_note.map(|note| UiSurface::quiet(note, cx)))
    }
}
