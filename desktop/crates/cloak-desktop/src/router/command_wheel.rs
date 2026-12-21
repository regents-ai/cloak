//! Live GPUI 6-Sector 2-Ring Radial Command Wheel & Quick Bar transient shell overlays
//! (`0.11.5` parity with `CommandWheelModel.swift`, `CommandWheel.swift`, `commandWheel.ts`,
//! and `CommandWheelWindow.tsx`).

use crate::router::{cloud_settings_anchor, from_core_profile};
use crate::workspace::WorkspaceWindow;
use cloak_core::PermissionDuration;
use cloak_core::private_inbox::{PrivateInboxSource, PrivateInboxStore};
use cloak_core::scrub_engine::ScrubEngine;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    AgentRunState, ChatMode, ConversationThread, DeleteThreadPolicy, TurnSubmissionOutcome,
    build_redacted_notification,
};
use cloak_platform::chrome::{
    CloakDestination, CommandWheelContext, QuickBarModel, RadialCommandWheelGeometry,
    RadialCommandWheelSnapshot, ShellCommand, TransientSurfaceKind, TransientWindowManager,
    WheelActionItem, WheelHit, WheelPlatform, WheelSector, WheelTint,
};
use cloak_ui_kit::{
    PrivacyBadgeTone, clamped_sheet, human_plural, pick, privacy_pill, quiet_value, row_wrap,
    selectable_text, wrap_bar,
};
use gpui_kit::TestSupportExt as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

gpui_kit::actions!(cloak_command_wheel, [WheelTabNext, WheelTabPrev]);
const COMMAND_WHEEL_KEY_CONTEXT: &str = "CloakCommandWheel";

/// Per-window live Radial Command Wheel presentation & hit-testing state.
#[derive(Debug, Clone)]
pub struct CommandWheelOverlayState {
    pub visible: bool,
    pub snapshot: RadialCommandWheelSnapshot,
    pub hit: WheelHit,
    pub locked_sector: Option<WheelSector>,
    pub keyboard_driven: bool,
    pub visibility_generation: u64,
    pub hidden_spheres: BTreeSet<String>,
    pub pinned_sphere_apps: BTreeSet<String>,
    pub darkbloom_available: bool,
    pub balance_summary: Option<String>,
}

impl Default for CommandWheelOverlayState {
    fn default() -> Self {
        let ctx = CommandWheelContext::default();
        Self {
            visible: false,
            snapshot: RadialCommandWheelSnapshot::build(&ctx),
            hit: WheelHit::Center,
            locked_sector: None,
            keyboard_driven: false,
            visibility_generation: 0,
            hidden_spheres: BTreeSet::new(),
            pinned_sphere_apps: BTreeSet::new(),
            darkbloom_available: cloak_platform::PlatformCapabilities::current()
                .local_darkbloom_hosting,
            balance_summary: None,
        }
    }
}

impl CommandWheelOverlayState {
    fn reset_selection(&mut self) {
        self.hit = WheelHit::Center;
        self.locked_sector = None;
        self.keyboard_driven = false;
    }

    pub fn active_sector(&self) -> Option<WheelSector> {
        self.locked_sector.or_else(|| self.hit.active_sector())
    }

    pub fn hovered_ring2_item(&self) -> Option<&WheelActionItem> {
        match self.hit {
            WheelHit::Ring2(sector, idx) => self.snapshot.item(sector, idx),
            _ => None,
        }
    }
}

/// Per-window live Quick Bar composer overlay state (strictly isolated from main Chat draft).
#[derive(Clone, Default)]
pub struct QuickBarOverlayState {
    pub model: QuickBarModel,
    pub input: Option<Entity<InputState>>,
    pub last_status: Option<String>,
    pub last_sent_thread_id: Option<String>,
    /// Active or latest Quick Bar turn `(thread_id, active_run_generation)` inspected directly
    /// from `DesktopService` without switching main Chat's active thread.
    pub active_run: Option<(String, u64)>,
    pub last_prompt: Option<String>,
}

impl QuickBarOverlayState {
    fn effective_route(&self, profile: SecurityProfile, offline: bool) -> &'static str {
        QuickBarModel::allowed_routes(from_core_profile(profile), offline)
            .iter()
            .copied()
            .find(|route| *route == self.model.selected_route)
            .unwrap_or("local")
    }
}

fn quick_bar_in_flight(t: &ConversationThread) -> bool {
    t.run_state.is_active() || t.messages.iter().any(|m| m.streaming)
}

#[derive(Debug, Clone, Default)]
struct QuickBarRunView {
    is_running: bool,
    activity_label: Option<String>,
    answer_text: Option<String>,
    error_text: Option<String>,
    footer: Option<String>,
    cancelled: bool,
}

struct ShellOverlayWindowState {
    wheel: CommandWheelOverlayState,
    quick_bar: QuickBarOverlayState,
    chrome_manager: TransientWindowManager,
    focus_handle: FocusHandle,
    hud_notice: Option<String>,
    has_explicit_visibility: bool,
    quick_bar_poll_task: Option<Task<()>>,
    pending_quick_bar_input_clear: bool,
    wheel_canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    bound_window_id: Option<WindowId>,
    _subs: Vec<Subscription>,
}

impl ShellOverlayWindowState {
    fn detach_quick_bar_run(&mut self) {
        self.quick_bar.active_run = None;
        self.quick_bar_poll_task = None;
    }

    fn quick_bar_notice(&mut self, message: String) {
        self.quick_bar.last_status = Some(message.clone());
        self.hud_notice = Some(message);
    }

    fn purge_quick_bar(&mut self) {
        self.quick_bar
            .model
            .dismiss_and_purge(&mut self.chrome_manager);
        self.quick_bar.last_status = None;
        self.detach_quick_bar_run();
        self.quick_bar.last_prompt = None;
    }

    fn pointer_hit(&self, position: Point<Pixels>) -> Option<WheelHit> {
        let (dx, dy) = pointer_to_wheel_offset(position, self.wheel_canvas_bounds.get()?);
        if dx.hypot(dy) > RadialCommandWheelGeometry::RING2_OUTER_RADIUS + 10.0 {
            return None;
        }
        Some(RadialCommandWheelGeometry::hit_test_with_counts(
            dx,
            dy,
            self.wheel.active_sector(),
            |s| self.wheel.snapshot.slice_count(s),
        ))
    }
}

#[derive(Default)]
struct ShellOverlayGlobal {
    windows: BTreeMap<String, ShellOverlayWindowState>,
}

impl Global for ShellOverlayGlobal {}

impl ShellOverlayGlobal {
    fn ensure_app(window_id: &str, cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
            cx.bind_keys([
                KeyBinding::new("tab", WheelTabNext, Some(COMMAND_WHEEL_KEY_CONTEXT)),
                KeyBinding::new("shift-tab", WheelTabPrev, Some(COMMAND_WHEEL_KEY_CONTEXT)),
            ]);
        }
        if !cx.global::<Self>().windows.contains_key(window_id) {
            let fh = cx.focus_handle();
            cx.update_global::<Self, _>(|g, _| {
                g.windows
                    .entry(window_id.to_owned())
                    .or_insert_with(|| ShellOverlayWindowState {
                        wheel: CommandWheelOverlayState::default(),
                        quick_bar: QuickBarOverlayState::default(),
                        chrome_manager: TransientWindowManager::default(),
                        focus_handle: fh,
                        hud_notice: None,
                        has_explicit_visibility: false,
                        quick_bar_poll_task: None,
                        pending_quick_bar_input_clear: false,
                        wheel_canvas_bounds: Rc::new(Cell::new(None)),
                        bound_window_id: None,
                        _subs: Vec::new(),
                    });
            });
        }
    }

    fn bind_window_close(window_id: &str, window: &mut Window, cx: &mut App) {
        Self::ensure_app(window_id, cx);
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
                let should_remove = cx
                    .global::<Self>()
                    .windows
                    .get(&win_key)
                    .is_some_and(|st| st.bound_window_id == Some(closed_id));
                if should_remove {
                    cx.update_global::<Self, _>(|g, _| {
                        g.windows.remove(&win_key);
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

    fn mutate<R>(
        window_id: &str,
        cx: &mut App,
        f: impl FnOnce(&mut ShellOverlayWindowState) -> R,
    ) -> R {
        Self::ensure_app(window_id, cx);
        cx.update_global::<Self, R>(|g, _| {
            f(g.windows.get_mut(window_id).expect("shell overlay state"))
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedHiddenSpheres {
    #[serde(default)]
    hidden_spheres: BTreeSet<String>,
}

fn read_persisted_hidden_spheres(db_path: &Path) -> Option<BTreeSet<String>> {
    let prefs_path = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("settings-prefs.json");
    let raw = std::fs::read_to_string(prefs_path).ok()?;
    serde_json::from_str::<PersistedHiddenSpheres>(&raw)
        .ok()
        .map(|f| f.hidden_spheres)
}

fn quick_bar_route_label(route_id: &str) -> &'static str {
    match route_id {
        "zkapi" => "Anon",
        "near" => "Cloud",
        _ => "Local",
    }
}

/// Top-level overlay hook ready for a 1-line `.children(router::command_wheel::render_overlays(self, window, cx))`
/// or `.children(self.render_shell_overlays(window, cx))` in `WorkspaceWindow::render`.
pub fn render_overlays(
    win: &WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Option<AnyElement> {
    let st = win.shell_overlay_state(cx)?;
    let wheel_visible = st.wheel.visible;
    let qb_visible = st.quick_bar.model.visible;
    let pending_clear_input = st
        .quick_bar
        .input
        .as_ref()
        .filter(|_| st.pending_quick_bar_input_clear)
        .cloned();
    if let Some(inp) = pending_clear_input {
        ShellOverlayGlobal::mutate(&win.window_id, cx, |st| {
            st.pending_quick_bar_input_clear = false;
        });
        inp.update(cx, |s, cx| s.set_value("", window, cx));
    }
    if wheel_visible {
        Some(render_command_wheel_overlay(win, window, cx))
    } else if qb_visible {
        Some(render_quick_bar_overlay(win, window, cx))
    } else {
        None
    }
}

impl WorkspaceWindow {
    fn shell_overlay_state<'a>(&self, cx: &'a App) -> Option<&'a ShellOverlayWindowState> {
        cx.try_global::<ShellOverlayGlobal>()?
            .windows
            .get(&self.window_id)
    }

    pub(crate) fn answer_context_prompt(
        &mut self,
        prompt_id: uuid::Uuid,
        duration: Option<PermissionDuration>,
        cx: &mut Context<Self>,
    ) {
        if self.active_context_prompt.as_ref().map(|p| p.prompt_id) != Some(prompt_id) {
            return;
        }
        self.active_context_prompt = None;
        if !self.session.read(cx).locked && !self.is_any_break_ui_active(cx) {
            self.service
                .respond_context_permission_prompt(prompt_id, duration.is_some(), duration);
        }
        cx.notify();
    }

    /// Permission requests take precedence over the Command Wheel and Quick Bar.
    pub fn render_shell_overlays(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(prompt) = &self.active_context_prompt else {
            return render_overlays(self, window, cx);
        };
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return None;
        }
        let id = prompt.prompt_id;
        let choices = [
            ("Allow Once", Some(PermissionDuration::Once)),
            ("Allow 1 Hour", Some(PermissionDuration::OneHour)),
            (
                "Allow Until Revoked",
                Some(PermissionDuration::UntilRevoked),
            ),
            ("Deny", None),
        ];
        let buttons = choices
            .into_iter()
            .enumerate()
            .map(|(i, (label, duration))| {
                Button::new(format!("context-permission-{id}-{i}"))
                    .label(label)
                    .accessibility_label(label)
                    .track_focus(&self.context_prompt_focus[i])
                    .when(i == 0, |button| button.primary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer_context_prompt(id, duration, cx);
                    }))
            });
        let card = clamped_sheet("context-permission-card", window)
            .max_w(px(560.))
            .rounded(px(14.))
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_lg()
            .p_5()
            .gap_3()
            .child(
                selectable_text(
                    "context-permission-title",
                    format!("{} requests {}", prompt.app_name, prompt.scope_title),
                    cx,
                )
                .text_lg()
                .font_semibold(),
            )
            .child(selectable_text(
                "context-permission-detail",
                prompt.detail.clone(),
                cx,
            ))
            .child(quiet_value(
                format!(
                    "Cloak denies unanswered requests after {} seconds.",
                    prompt.timeout_seconds
                ),
                cx,
            ))
            .child(row_wrap().children(buttons));
        Some(
            div()
                .id("context-permission-overlay")
                .absolute()
                .inset_0()
                .size_full()
                .occlude()
                .bg(hsla(0., 0., 0., 0.36))
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .child(card)
                .into_any_element(),
        )
    }

    /// Returns a snapshot of this window's live Command Wheel overlay state.
    pub fn command_wheel_state(&self, cx: &App) -> CommandWheelOverlayState {
        self.shell_overlay_state(cx)
            .map(|st| st.wheel.clone())
            .unwrap_or_default()
    }

    /// Returns a snapshot of this window's live Quick Bar overlay state.
    pub fn quick_bar_state(&self, cx: &App) -> QuickBarOverlayState {
        self.shell_overlay_state(cx)
            .map(|st| st.quick_bar.clone())
            .unwrap_or_default()
    }

    pub fn is_command_wheel_open(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .is_some_and(|st| st.wheel.visible)
    }

    pub fn is_quick_bar_open(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .is_some_and(|st| st.quick_bar.model.visible)
    }

    pub fn last_shell_hud_notice(&self, cx: &App) -> Option<String> {
        self.shell_overlay_state(cx)
            .and_then(|st| st.hud_notice.clone())
    }

    /// Updates per-window sidebar visibility & pinned sphere apps reflected in the Command Wheel.
    pub fn set_command_wheel_sidebar_visibility(
        &mut self,
        hidden_spheres: BTreeSet<String>,
        pinned_sphere_apps: BTreeSet<String>,
        cx: &mut Context<Self>,
    ) {
        let snap = self.build_command_wheel_snapshot(&hidden_spheres, &pinned_sphere_apps, cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.has_explicit_visibility = true;
            st.wheel.hidden_spheres = hidden_spheres;
            st.wheel.pinned_sphere_apps = pinned_sphere_apps;
            st.wheel.snapshot = snap;
        });
        cx.notify();
    }

    /// Returns (creating if needed) the dedicated Quick Bar `InputState` entity.
    pub fn quick_bar_input_entity(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        self.ensure_quick_bar_input(window, cx)
    }

    pub(crate) fn bind_shell_overlay_window_close(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
    }

    /// Unconditionally dismisses Command Wheel and purges Quick Bar model/run state when a
    /// background lock event (`SystemSleep`, `SessionLock`, `SnapshotResync`) arrives without a
    /// `&mut Window` handle; the native `InputState` buffer is cleared on the next frame or open.
    pub(crate) fn purge_shell_overlays_on_lock_event(&mut self, cx: &mut Context<Self>) {
        self.purge_shell_overlays(None, cx);
    }

    /// Unconditionally dismisses Command Wheel and dismisses + purges Quick Bar (including its
    /// native `InputState` buffer and any in-flight Quick Bar run) on lock/quit.
    pub(crate) fn close_shell_overlays_for_lock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.purge_shell_overlays(Some(window), cx);
    }

    fn purge_shell_overlays(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let _ = self.stop_quick_bar_run_if_active(cx);
        let input = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.wheel.visible = false;
            st.wheel.reset_selection();
            st.purge_quick_bar();
            st.quick_bar.last_sent_thread_id = None;
            st.pending_quick_bar_input_clear = window.is_none() && st.quick_bar.input.is_some();
            st.chrome_manager.hide_all_for_lock();
            st.quick_bar.input.clone()
        });
        if let (Some(window), Some(inp)) = (window, input) {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        }
    }

    /// Returns true strictly for chords currently bound in `prefs.shortcuts` (`quick_bar`,
    /// `command_wheel`, `pop_out_chat`) so capture-phase handling recognizes user rebindings
    /// without ever intercepting normal typing in focused text inputs.
    pub(crate) fn is_explicit_shell_overlay_chord(keystroke: &Keystroke) -> bool {
        crate::spheres::settings::mirror_matches_any_shortcut(keystroke)
    }

    /// Dispatches a bound global shortcut action (`quick_bar`, `command_wheel`, `pop_out_chat`).
    pub(crate) fn dispatch_shortcut_action(
        &mut self,
        action_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match action_id {
            "command_wheel" => {
                self.dispatch_shell_command(ShellCommand::ToggleCommandWheel, window, cx)
            }
            "quick_bar" => self.dispatch_shell_command(ShellCommand::ToggleQuickBar, window, cx),
            "pop_out_chat" => {
                let _ = crate::spheres::chat::popout::execute_popout_command(
                    self,
                    crate::spheres::chat::popout::PopOutCommand::ToggleActive,
                    window,
                    cx,
                );
                true
            }
            _ => false,
        }
    }

    /// Handles global shell shortcuts driven strictly from persisted `prefs.shortcuts`
    /// (`quick_bar`, `command_wheel`, `pop_out_chat`), bypassing capture while Settings is
    /// recording a new chord, plus all overlay keys when an overlay is open.
    pub fn handle_shell_shortcut(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if crate::spheres::settings::is_recording_shortcut(&self.window_id, cx) {
            return false;
        }
        let db_path = self.service.db_path();
        if let Some(action_id) = crate::spheres::settings::match_shortcut_action(
            &self.window_id,
            &db_path,
            keystroke,
            cx,
        ) {
            return self.dispatch_shortcut_action(&action_id, window, cx);
        }

        let Some(st) = self.shell_overlay_state(cx) else {
            return false;
        };
        if st.wheel.visible {
            return self.handle_command_wheel_keystroke(
                keystroke,
                st.wheel.hit,
                st.wheel.active_sector(),
                window,
                cx,
            );
        }
        if !st.quick_bar.model.visible {
            return false;
        }
        let key = keystroke.key.to_ascii_lowercase();
        if key == "escape" {
            self.dismiss_quick_bar(window, cx);
            return true;
        }
        let mods = keystroke.modifiers;
        key == "f1"
            || ((mods.platform || mods.control)
                && !mods.shift
                && match key.as_str() {
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" => mods.alt,
                    "," => !mods.alt,
                    _ => false,
                })
    }

    pub(crate) fn toggle_command_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if self.is_command_wheel_open(cx) {
            self.dismiss_command_wheel(window, cx);
            return;
        }
        if self.is_quick_bar_open(cx) {
            self.dismiss_quick_bar(window, cx);
        }
        let st = self.shell_overlay_state(cx).expect("bound wheel overlay");
        let hidden_spheres = if st.has_explicit_visibility {
            None
        } else {
            read_persisted_hidden_spheres(&self.service.db_path())
        }
        .unwrap_or_else(|| st.wheel.hidden_spheres.clone());
        let snapshot =
            self.build_command_wheel_snapshot(&hidden_spheres, &st.wheel.pinned_sphere_apps, cx);
        let focus = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.wheel.hidden_spheres = hidden_spheres;
            st.wheel.snapshot = snapshot;
            st.wheel.reset_selection();
            st.wheel.visibility_generation = st
                .chrome_manager
                .show(TransientSurfaceKind::CommandWheel, false);
            st.wheel.visible = true;
            st.focus_handle.clone()
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_command_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let was_open = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let open = st.wheel.visible;
            st.wheel.visible = false;
            st.wheel.reset_selection();
            if open {
                st.chrome_manager.hide(
                    TransientSurfaceKind::CommandWheel,
                    Some(st.wheel.visibility_generation),
                );
            }
            open
        });
        if was_open {
            window.focus(&self.window_focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn toggle_quick_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if self.is_quick_bar_open(cx) {
            self.dismiss_quick_bar(window, cx);
            return;
        }
        if self.is_command_wheel_open(cx) {
            self.dismiss_command_wheel(window, cx);
        }
        let input = self.ensure_quick_bar_input(window, cx);
        let needs_clear = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            std::mem::take(&mut st.pending_quick_bar_input_clear)
        });
        if needs_clear {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let (profile_wire, offline) = self.live_posture_wire(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = None;
            st.quick_bar
                .model
                .open(&mut st.chrome_manager, profile_wire, offline);
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_quick_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let _ = self.stop_quick_bar_run_if_active(cx);
        let (was_open, input) = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let open = st.quick_bar.model.visible;
            st.purge_quick_bar();
            (open, st.quick_bar.input.clone())
        });
        if let Some(inp) = input {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
        }
        if was_open {
            window.focus(&self.window_focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn clamp_overlays_for_posture(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let (profile_wire, offline) = self.live_posture_wire(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.model.clamp_route(profile_wire, offline);
        });
        let wheel = &self
            .shell_overlay_state(cx)
            .expect("shell overlay state")
            .wheel;
        let snap =
            self.build_command_wheel_snapshot(&wheel.hidden_spheres, &wheel.pinned_sphere_apps, cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.wheel.snapshot = snap;
        });
    }

    fn save_active_chat_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> String {
        self.saved_work.update(cx, |e, cx| e.sync(window, cx));
        self.service.workspace_agent_snapshot().active_thread_id
    }

    fn restore_chat_thread(&self, thread_id: &str) {
        if !thread_id.is_empty() {
            let _ = self.service.workspace_select_thread(thread_id);
        }
    }

    fn show_new_chat(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.bind_chat_thread(&id, window, cx);
        self.navigate_destination(CloakDestination::Chat { item_id: Some(id) }, window, cx)
    }

    fn resolve_cloud_model_name(&self, route_id: &str) -> String {
        if let Some(def) = self
            .service
            .workspace_route_catalog()
            .iter()
            .find(|r| r.route_id == route_id)
            && let Some(model) = def.models.first()
        {
            return model.display_name.to_owned();
        }
        match route_id {
            "zkapi" => "Qwen3 235B (zkAPI)".to_owned(),
            _ => "DeepSeek V3.1 (NEAR TEE)".to_owned(),
        }
    }

    /// Creates a fresh isolated thread on `route_id` via `workspace_new_thread` without mutating
    /// the previously active thread's route-lock state, inheriting Work isolation flags, or
    /// hardcoding a local model name.
    fn create_isolated_thread_for_route(
        &self,
        route_id: &str,
        title: &str,
        draft: Option<&str>,
        cx: &App,
    ) -> Option<String> {
        let (profile, offline) = self.live_posture_core(cx);
        if !QuickBarModel::route_allowed(route_id, from_core_profile(profile), offline) {
            return None;
        }
        self.new_thread_on_route(route_id, title, draft)
    }

    fn new_thread_on_route(
        &self,
        route_id: &str,
        title: &str,
        draft: Option<&str>,
    ) -> Option<String> {
        let (new_id, _) = self
            .service
            .workspace_new_thread(ChatMode::Ask, Some(title.to_owned()))?;
        if route_id != "local" {
            let model_name = self.resolve_cloud_model_name(route_id);
            let _ = self
                .service
                .workspace_request_route_change(route_id, &model_name, true);
            let applied = self
                .service
                .workspace_thread_by_id(&new_id)
                .is_some_and(|t| t.selected_route_id == route_id);
            if !applied {
                let _ = self
                    .service
                    .chat_delete_thread(&new_id, DeleteThreadPolicy::default());
                return None;
            }
        }
        if let Some(ex) = draft.map(str::trim).filter(|s| !s.is_empty()) {
            // A competing edit owns the new chat. Never delete it on a revision conflict.
            let scope = self.service.chat_get_thread(&new_id)?.scope;
            self.service.chat_edit_draft_scoped(&scope, 0, ex).ok()?;
        }
        Some(new_id)
    }

    pub(crate) fn start_new_local_chat(
        &mut self,
        title: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_shell_overlays(window, cx);
        let _ = self.save_active_chat_draft(window, cx);
        let Some((next_id, _)) = self
            .service
            .workspace_new_thread(ChatMode::Ask, title.map(str::to_owned))
        else {
            return false;
        };
        self.show_new_chat(next_id, window, cx)
    }

    pub(crate) fn exec_new_local_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.start_new_local_chat(Some("Local Chat"), window, cx)
    }

    pub(crate) fn exec_new_cloud_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_shell_overlays(window, cx);
        let (profile, offline) = self.live_posture_core(cx);
        if offline || !profile.allows_any_cloud() {
            let reason = pick(
                offline,
                "Turn off Offline Session to use Cloud Chat.",
                "Choose Anon only or All modes in Connections to use Cloud Chat.",
            );
            self.record_shell_hud_notice(
                "cloak.chat.cloud_blocked",
                "privacy",
                "Cloud Chat paused",
                reason,
                cx,
            );
            return self.open_settings_at(cloud_settings_anchor(offline), window, cx);
        }
        let (route_id, title) = match profile {
            SecurityProfile::AnonCloud => ("zkapi", "Anon Cloud Chat"),
            _ => ("near", "Cloud Chat"),
        };
        self.open_cloud_thread(route_id, title, window, cx)
    }

    pub(super) fn start_cloud_mode(
        &mut self,
        route: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (profile, offline) = self.live_posture_core(cx);
        let catalog = self.service.workspace_route_catalog();
        let current = self.service.workspace_agent_snapshot().active_thread;
        let selected = current
            .as_ref()
            .and_then(|t| catalog.iter().find(|p| p.route_id == t.selected_route_id));
        let route = if route == "tempo"
            && let Some(provider) =
                selected.filter(|p| p.provider_group == "Private Cloud" && p.route_id != "near")
        {
            provider.route_id
        } else {
            route
        };
        let Some(provider) = catalog
            .iter()
            .find(|p| p.route_id == route && p.is_allowed(profile, offline))
        else {
            return false;
        };
        self.dismiss_command_wheel(window, cx);
        self.open_cloud_thread(route, provider.display_name, window, cx)
    }

    fn open_cloud_thread(
        &mut self,
        route_id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let prev_id = self.save_active_chat_draft(window, cx);
        let Some(new_id) = self.new_thread_on_route(route_id, title, None) else {
            self.restore_chat_thread(&prev_id);
            let (_, offline) = self.live_posture_core(cx);
            return self.open_settings_at(cloud_settings_anchor(offline), window, cx);
        };
        self.show_new_chat(new_id, window, cx)
    }

    pub(crate) fn exec_scrub_clipboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_command_wheel(window, cx);
        let mut notice = |title: &str, body: &str, cx: &mut Context<Self>| {
            self.record_shell_hud_notice("cloak.clipboard.scrub", "privacy", title, body, cx);
        };
        let raw_text = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(text) = raw_text.filter(|t| !t.is_empty()) else {
            notice(
                "Clipboard clean",
                "Clipboard is empty — nothing to scrub.",
                cx,
            );
            return true;
        };
        let res = ScrubEngine::scrub_text(&text, false, &[]);
        if res.secret_count > 0 {
            cx.write_to_clipboard(ClipboardItem::new_string(res.scrubbed));
            let count = human_plural(res.secret_count, "secret", "secrets");
            notice(
                "Clipboard scrubbed",
                &format!("Scrubbed {count} from clipboard."),
                cx,
            );
        } else {
            notice("Clipboard clean", "No secrets detected in clipboard.", cx);
        }
        true
    }

    pub(crate) fn record_shell_hud_notice(
        &mut self,
        id: &str,
        category: &str,
        title: &str,
        body: &str,
        cx: &mut Context<Self>,
    ) {
        let note = build_redacted_notification(id, category, title, body, false);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.hud_notice = Some(body.to_owned());
        });
        self.session.update(cx, |s, cx| {
            s.last_notice = Some(body.to_owned());
            cx.notify();
        });
        self.host_readonly.update(cx, |h, cx| {
            h.last_notification = Some(note);
            cx.notify();
        });
        cx.notify();
    }

    pub fn select_quick_bar_route(&mut self, route_id: &str, cx: &mut Context<Self>) -> bool {
        let (profile, offline) = self.live_posture_core(cx);
        let shell_profile = from_core_profile(profile);
        if !QuickBarModel::route_allowed(route_id, shell_profile, offline) {
            return false;
        }
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.model.selected_route = route_id.to_owned();
        });
        cx.notify();
        true
    }

    fn resolve_quick_bar_submission(
        &self,
        cx: &mut Context<Self>,
    ) -> (
        String,
        &'static str,
        Option<String>,
        Option<Entity<InputState>>,
    ) {
        ShellOverlayGlobal::ensure_app(&self.window_id, cx);
        let qb = &self
            .shell_overlay_state(cx)
            .expect("shell overlay state")
            .quick_bar;
        let draft = qb.model.draft.trim();
        let prompt = if draft.is_empty() {
            qb.input
                .as_ref()
                .map(|inp| inp.read(cx).value().trim().to_owned())
                .unwrap_or_default()
        } else {
            draft.to_owned()
        };
        let (profile, offline) = self.live_posture_core(cx);
        (
            prompt,
            qb.effective_route(profile, offline),
            qb.last_sent_thread_id.clone(),
            qb.input.clone(),
        )
    }

    fn inspect_quick_bar_run(&self, active_run: Option<&(String, u64)>) -> QuickBarRunView {
        let Some((tid, run_gen)) = active_run else {
            return QuickBarRunView::default();
        };
        let Some(t) = self.service.workspace_thread_by_id(tid) else {
            return QuickBarRunView::default();
        };
        let is_running = t.active_run_generation == *run_gen && quick_bar_in_flight(&t);
        let activity_label = is_running.then(|| match &t.run_state {
            AgentRunState::Running { activity, .. } if !activity.trim().is_empty() => {
                activity.clone()
            }
            AgentRunState::Stopping => "Stopping…".to_owned(),
            _ => format!("Asking {}…", quick_bar_route_label(&t.selected_route_id)),
        });
        let answer_text = t
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
            .map(|m| m.content.clone());
        let error_text = if !is_running {
            match &t.run_state {
                AgentRunState::NeedsReview { reason }
                | AgentRunState::Reconciling { reason }
                | AgentRunState::AwaitingApproval { reason } => Some(reason.clone()),
                _ => t
                    .route_change_prompt
                    .clone()
                    .or_else(|| t.persistence_error.clone()),
            }
        } else {
            None
        };
        let cancelled = !is_running
            && t.run_state == AgentRunState::Stopped
            && answer_text.is_none()
            && error_text.is_none();
        let footer = (answer_text.is_some() || is_running).then(|| {
            let privacy = t
                .turn_receipts
                .last()
                .map(|r| r.privacy_label.as_str())
                .or_else(|| t.locked_route.as_ref().map(|r| r.privacy_label.as_str()));
            match (t.selected_model.trim(), privacy) {
                ("", None) => quick_bar_route_label(&t.selected_route_id).to_owned(),
                ("", Some(p)) => p.to_owned(),
                (model, None) => model.to_owned(),
                (model, Some(p)) => format!("{model} · {p}"),
            }
        });
        QuickBarRunView {
            is_running,
            activity_label,
            answer_text,
            error_text,
            footer,
            cancelled,
        }
    }

    fn stop_quick_bar_run_if_active(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self
            .shell_overlay_state(cx)
            .and_then(|st| st.quick_bar.active_run.as_ref())
        else {
            return false;
        };
        self.quick_bar_run_active(run)
            && self
                .service
                .workspace_stop_thread_run(&run.0, Some(run.1))
                .is_ok()
    }

    fn quick_bar_run_active(&self, (id, generation): &(String, u64)) -> bool {
        self.service
            .workspace_thread_by_id(id)
            .is_some_and(|t| t.active_run_generation == *generation && quick_bar_in_flight(&t))
    }

    fn spawn_quick_bar_poll_if_running(
        &mut self,
        qb_tid: String,
        expected_gen: u64,
        cx: &mut Context<Self>,
    ) {
        let run = (qb_tid, expected_gen);
        let task = cx.spawn(async move |weak_self, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep_going = weak_self.update(cx, |this, cx| {
                    let open_and_matching = this.shell_overlay_state(cx).is_some_and(|st| {
                        st.quick_bar.model.visible && st.quick_bar.active_run.as_ref() == Some(&run)
                    });
                    if !open_and_matching {
                        return false;
                    }
                    let still_running = this.quick_bar_run_active(&run);
                    cx.notify();
                    still_running
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        });
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar_poll_task = Some(task);
        });
    }

    /// Cancels an active Quick Bar run cleanly (generation-checked) without altering main Chat's
    /// active thread or draft.
    pub fn cancel_quick_bar_run(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.stop_quick_bar_run_if_active(cx) {
            return false;
        }
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.detach_quick_bar_run();
            st.quick_bar.last_status = Some("Stopped Quick Bar request.".to_owned());
        });
        self.refresh_all_stores(cx);
        cx.notify();
        true
    }

    fn quick_bar_actions_allowed(&self, cx: &App) -> bool {
        !self.is_any_break_ui_active(cx)
            && !self.service.has_external_readonly_host()
            && self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn set_quick_bar_status(&self, message: &str, cx: &mut Context<Self>) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = Some(message.to_owned());
        });
        cx.notify();
    }

    fn persist_private_inbox_entry(
        &mut self,
        title: Option<String>,
        body: String,
        clear_input: Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let success_msg = if clear_input.is_some() {
            "Saved to Private Inbox."
        } else {
            "Answer saved to Private Inbox."
        };
        let db_path = self.service.db_path();
        let data_dir = db_path.parent().unwrap_or_else(|| Path::new("."));
        let mut store = PrivateInboxStore::open(data_dir);
        let result = store.add_item(
            title,
            body,
            PrivateInboxSource::Note,
            Some("quick-bar".to_owned()),
        );
        let (id, title, message) = match &result {
            Ok(_) => {
                if let Some(inp) = clear_input {
                    inp.update(cx, |s, cx| s.set_value("", window, cx));
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        st.quick_bar.model.draft.clear();
                    });
                }
                (
                    "cloak.quickbar.private_inbox",
                    "Saved to Private Inbox",
                    success_msg.to_owned(),
                )
            }
            Err(err) => (
                "cloak.quickbar.private_inbox_error",
                "Private Inbox save failed",
                format!("Could not save to Private Inbox: {err}"),
            ),
        };
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = Some(message.clone());
        });
        self.record_shell_hud_notice(id, "inbox", title, &message, cx);
        result.is_ok()
    }

    /// Captures the Quick Bar composer draft directly into `<data_dir>/private-inbox/items.json`.
    pub fn save_quick_bar_draft_to_private_inbox(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_quick_bar_inbox(false, window, cx)
    }

    /// Captures the Quick Bar inline answer (or current composer draft when no answer is shown)
    /// into `<data_dir>/private-inbox/items.json` (`PrivateInboxStore`, `0600`), matching
    /// `0.11.5` `QuickPrompt.swift`.
    pub fn save_quick_bar_to_private_inbox(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_quick_bar_inbox(true, window, cx)
    }

    fn save_quick_bar_inbox(
        &mut self,
        prefer_answer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.quick_bar_actions_allowed(cx) {
            return false;
        }
        let (live_prompt, _, _, input_opt) = self.resolve_quick_bar_submission(cx);
        let qb = &self
            .shell_overlay_state(cx)
            .expect("shell overlay state")
            .quick_bar;
        if prefer_answer
            && let Some(answer) = self
                .inspect_quick_bar_run(qb.active_run.as_ref())
                .answer_text
        {
            let answer = answer.trim();
            let q = qb
                .last_prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| (!live_prompt.is_empty()).then_some(live_prompt.as_str()));
            let title = q
                .map(|prompt| prompt.chars().take(80).collect::<String>())
                .unwrap_or_else(|| "Quick Bar Answer".to_owned());
            let body = match q {
                Some(prompt) => format!("**Prompt:** {prompt}\n\n{answer}"),
                None => answer.to_owned(),
            };
            self.persist_private_inbox_entry(Some(title), body, None, window, cx)
        } else if !live_prompt.is_empty() {
            let inp = Some(input_opt.unwrap_or_else(|| self.ensure_quick_bar_input(window, cx)));
            self.persist_private_inbox_entry(None, live_prompt, inp, window, cx)
        } else {
            let message = if prefer_answer {
                "Enter a note or ask a question to save to Private Inbox."
            } else {
                "Enter a note to save to Private Inbox."
            };
            self.set_quick_bar_status(message, cx);
            false
        }
    }

    /// Submits the Quick Bar composer on its clamped route inside a dedicated thread without
    /// altering or wiping the main Chat sphere's active thread or draft.
    pub fn submit_quick_bar_send(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.quick_bar_actions_allowed(cx) {
            return false;
        }
        let (live_prompt, route_id, _, input_opt) = self.resolve_quick_bar_submission(cx);
        if live_prompt.is_empty() {
            return false;
        }
        // Cancel any prior in-flight Quick Bar run before launching a new one.
        let _ = self.stop_quick_bar_run_if_active(cx);
        let prev_id = self.save_active_chat_draft(window, cx);
        let title = format!("Quick Bar · {}", quick_bar_route_label(route_id));
        let Some(new_id) = self.create_isolated_thread_for_route(route_id, &title, None, cx) else {
            self.restore_chat_thread(&prev_id);
            self.set_quick_bar_status("Route paused by active privacy profile.", cx);
            return false;
        };
        let submit_outcome = match self
            .service
            .workspace_submit_turn_for_thread_checked(&new_id, &live_prompt)
        {
            Ok(TurnSubmissionOutcome::Dispatched { run_gen, .. }) => {
                let is_in_flight = self
                    .service
                    .workspace_thread_by_id(&new_id)
                    .is_some_and(|t| quick_bar_in_flight(&t));
                Ok((run_gen, is_in_flight))
            }
            Ok(TurnSubmissionOutcome::Queued { .. }) => {
                let run_gen = self
                    .service
                    .workspace_thread_by_id(&new_id)
                    .map_or(0, |t| t.active_run_generation);
                Ok((run_gen, true))
            }
            Ok(TurnSubmissionOutcome::AwaitingDisclosure { .. }) => {
                Err("Review cloud disclosure in Chat before sending.".to_owned())
            }
            Ok(TurnSubmissionOutcome::Rejected { reason, .. }) => Err(reason),
            Err(err) => Err(err.to_string()),
        };
        let (run_gen, is_in_flight) = match submit_outcome {
            Ok(v) => v,
            Err(status) => {
                let _ = self
                    .service
                    .chat_delete_thread(&new_id, DeleteThreadPolicy::default());
                self.restore_chat_thread(&prev_id);
                // Preserve user's prompt in both `InputState` and `model.draft`, and never
                // overwrite `last_sent_thread_id` or `active_run` on a rejected send!
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.quick_bar.model.draft = live_prompt;
                    st.quick_bar.model.selected_route = route_id.to_owned();
                    st.quick_bar_notice(status);
                });
                self.refresh_all_stores(cx);
                cx.notify();
                return false;
            }
        };
        // Restore main Chat's active thread immediately so main Chat draft stays 100% untouched.
        self.restore_chat_thread(&prev_id);
        if let Some(inp) = input_opt {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let label = quick_bar_route_label(route_id);
        let status = if is_in_flight {
            format!("Asking {label}… — main chat draft preserved.")
        } else {
            format!("Answered via {label} — main chat draft preserved.")
        };
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.model.draft.clear();
            st.quick_bar.model.selected_route = route_id.to_owned();
            st.quick_bar.last_sent_thread_id = Some(new_id.clone());
            st.quick_bar.active_run = Some((new_id.clone(), run_gen));
            st.quick_bar.last_prompt = Some(live_prompt);
            st.quick_bar_notice(status);
            st.quick_bar_poll_task = None;
        });
        if is_in_flight {
            self.spawn_quick_bar_poll_if_running(new_id, run_gen, cx);
        }
        self.refresh_all_stores(cx);
        cx.notify();
        true
    }

    /// Opens the Quick Bar's prompt or last sent thread in the main Chat sphere without
    /// clobbering the previous Chat thread's draft.
    pub fn open_quick_bar_in_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (live_prompt, route_id, last_sent, _) = self.resolve_quick_bar_submission(cx);
        let prev_id = self.save_active_chat_draft(window, cx);
        let target_tid = if !live_prompt.is_empty() {
            let title = format!("Quick Bar · {}", quick_bar_route_label(route_id));
            let Some(tid) =
                self.create_isolated_thread_for_route(route_id, &title, Some(&live_prompt), cx)
            else {
                self.restore_chat_thread(&prev_id);
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.quick_bar_notice(
                        "Could not open prompt in Chat — draft kept in Quick Bar.".into(),
                    );
                });
                cx.notify();
                return false;
            };
            Some(tid)
        } else {
            last_sent
        };
        if live_prompt.is_empty() && target_tid.is_some() {
            // Promoting the in-flight Quick Bar thread into Chat: detach `active_run` before
            // `dismiss_quick_bar` so the promoted stream keeps running instead of being stopped.
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                st.detach_quick_bar_run();
            });
        }
        if let Some(ref tid) = target_tid {
            self.bind_chat_thread(tid, window, cx);
        }
        self.dismiss_quick_bar(window, cx);
        self.navigate_destination(
            CloakDestination::Chat {
                item_id: target_tid,
            },
            window,
            cx,
        )
    }

    /// Opens a fresh isolated Local Chat thread pre-populated with `draft` without clobbering
    /// the previously active thread's draft. Returns `false` if locked or creation fails.
    pub fn open_local_chat_with_draft(
        &mut self,
        draft: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return false;
        }
        let prev_id = self.save_active_chat_draft(window, cx);
        let Some(tid) =
            self.create_isolated_thread_for_route("local", "Local Chat", Some(draft), cx)
        else {
            self.restore_chat_thread(&prev_id);
            return false;
        };
        self.show_new_chat(tid, window, cx);
        true
    }

    fn ensure_quick_bar_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if let Some(existing) =
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.quick_bar.input.clone())
        {
            return existing;
        }
        let ent = cx.new(|cx| {
            cloak_ui_kit::capped_input(
                window,
                cx,
                "Ask Cloak anything (Enter to send)...",
                cloak_ui_kit::INPUT_MAX_PROMPT,
            )
        });
        let sub = cx.subscribe_in(
            &ent,
            window,
            |this, state, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let val = state.read(cx).value().to_string();
                    ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                        st.quick_bar.model.draft = val;
                    });
                    cx.notify();
                }
                InputEvent::PressEnter { secondary, shift } if !secondary && !shift => {
                    let _ = this.submit_quick_bar_send(window, cx);
                }
                _ => {}
            },
        );
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.input = Some(ent.clone());
            st._subs.push(sub);
        });
        ent
    }

    fn live_posture_core(&self, cx: &App) -> (SecurityProfile, bool) {
        if let Ok(snap) = self.service.snapshot() {
            (snap.security_profile, snap.offline_session_enforced)
        } else {
            let s = self.session.read(cx);
            (s.security_profile, s.offline_session_enforced)
        }
    }

    fn live_posture_wire(&self, cx: &App) -> (&'static str, bool) {
        let (profile, offline) = self.live_posture_core(cx);
        (from_core_profile(profile).as_wire(), offline)
    }

    fn build_command_wheel_snapshot(
        &self,
        hidden_spheres: &BTreeSet<String>,
        pinned_sphere_apps: &BTreeSet<String>,
        cx: &App,
    ) -> RadialCommandWheelSnapshot {
        let (profile, offline) = self.live_posture_core(cx);
        let sess = self.session.read(cx);
        let host = &self.host_readonly.read(cx).host;
        let pending = self.inbox.read(cx).pending_count();
        let local_ready = !self.service.workspace_agent_snapshot().missing_local_model;
        let platform = WheelPlatform::current();
        let ctx = CommandWheelContext {
            profile: from_core_profile(profile),
            offline_session_enforced: offline,
            local_ready,
            connected_apps_count: usize::from(!sess.apps_paused && host.door_port > 0),
            apps_paused: sess.apps_paused,
            pending_proposals_count: pending,
            balance_summary: None,
            platform,
            local_visible: true,
            cloud_visible: true,
            private_visible: true,
            work_visible: true,
            regents_visible: true,
            pinned_sphere_apps: pinned_sphere_apps.clone(),
            darkbloom_available: self.service.platform_capabilities().local_darkbloom_hosting,
        }
        .with_hidden_spheres(hidden_spheres);
        RadialCommandWheelSnapshot::build(&ctx)
    }

    fn handle_command_wheel_keystroke(
        &mut self,
        keystroke: &Keystroke,
        hit: WheelHit,
        active: Option<WheelSector>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = keystroke.key.to_ascii_lowercase();
        let mods = keystroke.modifiers;
        match key.as_str() {
            "escape" => self.dismiss_command_wheel(window, cx),
            "backspace" | "delete" => {
                if let WheelHit::Ring2(sector, _) = hit {
                    self.lock_wheel_sector(sector, true, cx);
                } else if active.is_some() {
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        st.wheel.reset_selection();
                        st.wheel.keyboard_driven = true;
                    });
                    cx.notify();
                } else {
                    self.dismiss_command_wheel(window, cx);
                }
            }
            _ if mods.alt || mods.control || mods.platform => {}
            "enter" | "return" | "space" | " " => {
                if let Some(sector) = hit.active_sector().or(active) {
                    self.activate_wheel_item(sector, hit.ring2_slice_index(), window, cx);
                } else {
                    self.dismiss_command_wheel(window, cx);
                }
            }
            "tab" => self.step_wheel_sector_keyboard(if mods.shift { -1 } else { 1 }, cx),
            "right" | "arrowright" => self.step_wheel_sector_keyboard(1, cx),
            "left" | "arrowleft" => self.step_wheel_sector_keyboard(-1, cx),
            "down" | "arrowdown" => self.step_wheel_ring2_keyboard(1, cx),
            "up" | "arrowup" => self.step_wheel_ring2_keyboard(-1, cx),
            _ if key.chars().count() == 1 => {
                let ch = key.chars().next().expect("single char");
                if let Some(sector) = WheelSector::from_mnemonic(ch) {
                    self.lock_wheel_sector(sector, true, cx);
                } else if let Some(num) = ch.to_digit(10).map(|d| d as usize) {
                    if let Some(sector) = active {
                        if (1..=5).contains(&num) {
                            self.activate_wheel_item(sector, Some(num - 1), window, cx);
                        }
                    } else if (1..=WheelSector::ALL.len()).contains(&num) {
                        self.lock_wheel_sector(WheelSector::ALL[num - 1], true, cx);
                    }
                }
            }
            _ => {}
        }
        // Modal Command Wheel captures remaining keystrokes so background workspace shortcuts
        // (`F1`, `⌘⌥1..7`, `⌘,`) never bleed through while the overlay is open.
        true
    }

    fn lock_wheel_sector(
        &mut self,
        sector: WheelSector,
        keyboard_driven: bool,
        cx: &mut Context<Self>,
    ) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.wheel.locked_sector = Some(sector);
            st.wheel.hit = WheelHit::Ring1(sector);
            st.wheel.keyboard_driven = keyboard_driven;
        });
        cx.notify();
    }

    fn step_wheel_sector_keyboard(&mut self, delta: isize, cx: &mut Context<Self>) {
        let next = match self
            .shell_overlay_state(cx)
            .and_then(|st| st.wheel.active_sector())
        {
            Some(cur) => cur.stepped(delta),
            None if delta >= 0 => WheelSector::Ask,
            None => WheelSector::Regents,
        };
        self.lock_wheel_sector(next, true, cx);
    }

    fn step_wheel_ring2_keyboard(&mut self, delta: isize, cx: &mut Context<Self>) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let active = st.wheel.active_sector();
            let sector = active.unwrap_or(WheelSector::Ask);
            let count = st.wheel.snapshot.slice_count(sector);
            st.wheel.hit = match st.wheel.hit {
                WheelHit::Ring2(cur, idx) if cur == sector => {
                    let next = (idx as isize + delta).rem_euclid(count as isize);
                    WheelHit::Ring2(sector, next as usize)
                }
                _ if delta >= 0 => WheelHit::Ring2(sector, 0),
                _ if active.is_none() => WheelHit::Ring1(sector),
                _ => WheelHit::Ring2(sector, count.saturating_sub(1)),
            };
            st.wheel.locked_sector = Some(sector);
            st.wheel.keyboard_driven = true;
        });
        cx.notify();
    }

    fn activate_wheel_item(
        &mut self,
        sector: WheelSector,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self.shell_overlay_state(cx).and_then(|st| {
            let snapshot = &st.wheel.snapshot;
            match index {
                Some(idx) => snapshot.item(sector, idx),
                None => snapshot.find_item(&snapshot.sector_state(sector)?.primary_action_id),
            }
        });
        let Some(item) = item else {
            return;
        };
        if !item.enabled {
            // Disabled primary and ring actions never execute. Keep the reason visible.
            if let Some(idx) = index {
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.wheel.locked_sector = Some(sector);
                    st.wheel.hit = WheelHit::Ring2(sector, idx);
                });
            }
            cx.notify();
            return;
        }
        let command = item.command.clone();
        self.dismiss_command_wheel(window, cx);
        let _ = self.dispatch_shell_command(command, window, cx);
    }

    fn handle_wheel_pointer_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let changed = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let Some(next) = st.pointer_hit(position) else {
                return false;
            };
            if next == st.wheel.hit {
                return false;
            }
            st.wheel.hit = next;
            st.wheel.keyboard_driven = false;
            if st.wheel.locked_sector != next.active_sector() {
                st.wheel.locked_sector = None;
            }
            true
        });
        if changed {
            cx.notify();
        }
    }

    fn handle_wheel_pointer_up(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let decision = self.shell_overlay_state(cx).and_then(|st| {
            st.pointer_hit(position)
                .map(|hit| (st.wheel.locked_sector, hit))
        });
        let Some((prev_locked, hit)) = decision else {
            self.dismiss_command_wheel(window, cx);
            return;
        };
        match hit {
            WheelHit::Center => self.dismiss_command_wheel(window, cx),
            WheelHit::Ring1(sector) => {
                if prev_locked == Some(sector) {
                    self.activate_wheel_item(sector, None, window, cx);
                } else {
                    self.lock_wheel_sector(sector, false, cx);
                }
            }
            WheelHit::Ring2(sector, idx) => {
                self.activate_wheel_item(sector, Some(idx), window, cx);
            }
        }
    }
}

fn pointer_to_wheel_offset(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> (f64, f64) {
    let w = f64::from(bounds.size.width).max(1.0);
    let h = f64::from(bounds.size.height).max(1.0);
    let cx = f64::from(bounds.origin.x) + w / 2.0;
    let cy = f64::from(bounds.origin.y) + h / 2.0;
    let dx = (f64::from(pos.x) - cx) * (RadialCommandWheelGeometry::PANEL_DIAMETER / w);
    let dy = (f64::from(pos.y) - cy) * (RadialCommandWheelGeometry::PANEL_DIAMETER / h);
    (dx, dy)
}

fn tint_hsla(tint: WheelTint, cx: &App) -> Hsla {
    match tint {
        WheelTint::None => hsla(0., 0., 0., 0.),
        WheelTint::Accent => cx.theme().primary,
        WheelTint::Green => cx.theme().green,
        WheelTint::Amber => cx.theme().warning,
        WheelTint::Purple => cx.theme().magenta,
    }
}

fn wheel_point(center: Point<Pixels>, radius: f64, degrees: f64) -> Point<Pixels> {
    let (x, y) = RadialCommandWheelGeometry::polar_point(radius, degrees);
    point(
        px((f64::from(center.x) + x) as f32),
        px((f64::from(center.y) + y) as f32),
    )
}

fn arc_points(
    center: Point<Pixels>,
    radius: f64,
    lo: f64,
    hi: f64,
    steps: usize,
) -> impl DoubleEndedIterator<Item = Point<Pixels>> {
    (0..=steps).map(move |i| {
        let deg = lo + (hi - lo) * (i as f64 / steps as f64);
        wheel_point(center, radius, deg)
    })
}

fn polygon_annular_wedge(
    center: Point<Pixels>,
    inner_r: f64,
    outer_r: f64,
    start_deg: f64,
    end_deg: f64,
    gap_deg: f64,
) -> Option<Vec<Point<Pixels>>> {
    let lo = start_deg.min(end_deg) + gap_deg / 2.0;
    let hi = start_deg.max(end_deg) - gap_deg / 2.0;
    if hi <= lo {
        return None;
    }
    let steps = ((hi - lo) / 3.0).ceil().max(4.0) as usize;
    let mut pts = Vec::with_capacity((steps + 1) * 2);
    pts.extend(arc_points(center, outer_r, lo, hi, steps));
    pts.extend(arc_points(center, inner_r, lo, hi, steps).rev());
    Some(pts)
}

fn paint_polygon(window: &mut Window, pts: &[Point<Pixels>], fill: Hsla, stroke: Hsla) {
    for (mut builder, color) in [
        (PathBuilder::fill(), fill),
        (PathBuilder::stroke(px(1.0)), stroke),
    ] {
        builder.add_polygon(pts, true);
        if let Ok(path) = builder.build() {
            window.paint_path(path, color);
        }
    }
}

fn paint_wedge(
    window: &mut Window,
    center: Point<Pixels>,
    radii: (f64, f64),
    angles: (f64, f64),
    gap_deg: f64,
    fill: Hsla,
    stroke: Hsla,
) {
    if let Some(pts) = polygon_annular_wedge(center, radii.0, radii.1, angles.0, angles.1, gap_deg)
    {
        paint_polygon(window, &pts, fill, stroke);
    }
}

fn paint_circle(window: &mut Window, center: Point<Pixels>, radius: f64, fill: Hsla, stroke: Hsla) {
    const STEPS: usize = 64;
    let pts: Vec<_> = (0..STEPS)
        .map(|i| wheel_point(center, radius, (i as f64 / STEPS as f64) * 360.0))
        .collect();
    paint_polygon(window, &pts, fill, stroke);
}

fn paint_dial_arc(
    window: &mut Window,
    center: Point<Pixels>,
    radius: f64,
    start_deg: f64,
    end_deg: f64,
    color: Hsla,
) {
    let lo = start_deg.min(end_deg);
    let hi = start_deg.max(end_deg);
    if hi <= lo {
        return;
    }
    let steps = ((hi - lo) / 3.0).ceil().max(6.0) as usize;
    let mut b = PathBuilder::stroke(px(2.5));
    for (i, pt) in arc_points(center, radius, lo, hi, steps).enumerate() {
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn overlay_backdrop(
    base: Stateful<Div>,
    focus: &FocusHandle,
    opacity: f32,
    dismiss: fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>),
    cx: &Context<WorkspaceWindow>,
) -> Stateful<Div> {
    base.absolute()
        .inset_0()
        .size_full()
        .occlude()
        .track_focus(focus)
        .bg(hsla(0., 0., 0., opacity))
        .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            if this.handle_shell_shortcut(&ev.keystroke, window, cx) {
                cx.stop_propagation();
            }
        }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                dismiss(this, window, cx);
            }),
        )
}

fn render_command_wheel_overlay(
    win: &WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let st = win.shell_overlay_state(cx).expect("wheel overlay state");
    let wheel = &st.wheel;
    let focus_handle = st.focus_handle.clone();
    let bounds_cell = Rc::clone(&st.wheel_canvas_bounds);
    let vp = window.viewport_size();
    let max_w = (f64::from(vp.width) - 24.0).max(296.0);
    let max_h = (f64::from(vp.height) - 48.0).max(296.0);
    let side = RadialCommandWheelGeometry::PANEL_DIAMETER
        .min(max_w)
        .min(max_h);
    let scale = side / RadialCommandWheelGeometry::PANEL_DIAMETER;
    let half = side / 2.0;

    let active_sector = wheel.active_sector();
    let (hub_title, hub_subtitle, show_posture_dot) = if let Some(item) = wheel.hovered_ring2_item()
    {
        (
            item.title.clone(),
            item.disabled_reason
                .clone()
                .or_else(|| item.detail.clone())
                .unwrap_or_default(),
            false,
        )
    } else if let Some(sec) = active_sector {
        let sub = wheel
            .snapshot
            .sector_state(sec)
            .map(|s| s.subtitle.clone())
            .unwrap_or_default();
        (sec.title().to_owned(), sub, false)
    } else {
        (
            wheel.snapshot.hub_title.clone(),
            wheel.snapshot.hub_subtitle.clone(),
            true,
        )
    };

    let surface_fill = cx.theme().secondary;
    let elevated_fill = cx.theme().popover;
    let border_col = cx.theme().border;
    let primary_col = cx.theme().primary;
    let fg_col = cx.theme().foreground;
    let muted_col = cx.theme().muted_foreground;
    let selected_fg = hsla(0., 0., 1., 1.);
    let disabled_fill = cx.theme().background.opacity(0.75);
    let disabled_fg = muted_col.opacity(0.55);

    let inner_ring = (
        RadialCommandWheelGeometry::RING1_INNER_RADIUS,
        RadialCommandWheelGeometry::RING1_OUTER_RADIUS,
    );
    let outer_ring = (
        RadialCommandWheelGeometry::RING2_INNER_RADIUS,
        RadialCommandWheelGeometry::RING2_OUTER_RADIUS,
    );
    let colors = |selected, disabled, base| {
        if selected {
            (primary_col, selected_fg)
        } else if disabled {
            (disabled_fill, disabled_fg)
        } else {
            (base, fg_col)
        }
    };
    let centered = || h_flex().items_center().justify_center().gap_1();
    let dot = |size, color: Hsla| div().size(px(size)).rounded_full().bg(color);
    let title = |size: Pixels, color: Hsla| div().text_size(size).font_semibold().text_color(color);
    let label_box = |id: ElementId, (x, y): (f64, f64), (w, h): (f64, f64)| {
        v_flex()
            .id(id)
            .absolute()
            .left(px((half + x - w / 2.0) as f32))
            .top(px((half + y - h / 2.0) as f32))
            .w(px(w as f32))
            .h(px(h as f32))
            .overflow_hidden()
            .items_center()
            .justify_center()
    };
    let key_font = px((9.0 * scale).clamp(7.5, 9.5) as f32);
    let key_label = |key: String, selected: bool, opacity| {
        div()
            .text_size(key_font)
            .text_color(if selected {
                selected_fg.opacity(opacity)
            } else {
                muted_col
            })
            .child(key)
    };
    // Derive each wedge and its label together, in outer-to-inner paint order.
    let mut wedges = Vec::new();
    let mut labels = Vec::new();
    if let Some(sec) = active_sector
        && let Some(items) = wheel.snapshot.sectors.get(&sec)
    {
        let slices = RadialCommandWheelGeometry::ring2_slice_angles(sec, items.len());
        let r2_mid = (outer_ring.0 + outer_ring.1) / 2.0 * scale;
        let item_size = ((76.0 * scale).max(52.0), (42.0 * scale).max(28.0));
        let r2_font = px((10.5 * scale).clamp(8.5, 11.0) as f32);
        for (idx, (item, (st, en))) in items.iter().zip(slices).enumerate() {
            let offset = RadialCommandWheelGeometry::polar_point(r2_mid, (st + en) / 2.0);
            let selected = wheel.hit == WheelHit::Ring2(sec, idx) && item.enabled;
            let (fill, text_col) = colors(selected, !item.enabled, elevated_fill);
            wedges.push((outer_ring, (st, en), 1.4, fill));
            let dot_col = if selected {
                selected_fg
            } else {
                cx.theme().green
            };
            let row = centered()
                .when(item.is_active, |el| el.child(dot(5.0, dot_col)))
                .child(
                    title(r2_font, text_col)
                        .text_center()
                        .child(item.title.clone()),
                );
            labels.push(
                label_box(format!("wheel-item-{}", item.id).into(), offset, item_size)
                    .gap_0p5()
                    .child(row)
                    .when(wheel.keyboard_driven, |el| {
                        el.child(key_label((idx + 1).to_string(), selected, 0.85))
                    })
                    .test_support()
                    .into_any_element(),
            );
        }
    }

    let r1_mid = (inner_ring.0 + inner_ring.1) / 2.0 * scale;
    let sector_size = ((68.0 * scale).max(46.0), (36.0 * scale).max(24.0));
    let r1_font = px((11.0 * scale).clamp(8.5, 11.5) as f32);
    for sec in WheelSector::ALL {
        let offset = RadialCommandWheelGeometry::polar_point(r1_mid, sec.center_degrees());
        let selected = active_sector == Some(sec);
        let meta = wheel.snapshot.sector_state(sec);
        let hidden = meta.is_some_and(|m| m.is_hidden_in_sidebar);
        let badge_count = meta.map_or(0, |m| m.badge_count);
        let badge_tint = meta.map_or(WheelTint::None, |m| m.badge_tint);
        let (fill, text_col) = colors(selected, hidden, surface_fill);
        wedges.push((inner_ring, sec.ring1_range_degrees(), 1.8, fill));
        let dot_col = if selected {
            selected_fg
        } else {
            tint_hsla(badge_tint, cx)
        };
        let row = centered()
            .child(title(r1_font, text_col).child(sec.title()))
            .when(badge_count > 0, |el| {
                let count = if badge_count > 9 {
                    "9+".to_owned()
                } else {
                    badge_count.to_string()
                };
                let color = if selected { primary_col } else { selected_fg };
                el.child(
                    title(key_font, color)
                        .px_1()
                        .rounded_full()
                        .bg(dot_col)
                        .child(count),
                )
            })
            .when(badge_count == 0 && badge_tint != WheelTint::None, |el| {
                el.child(dot(5.5, dot_col))
            });
        labels.push(
            label_box(
                format!("wheel-sector-{}", sec.slug()).into(),
                offset,
                sector_size,
            )
            .child(row)
            .when(wheel.keyboard_driven, |el| {
                let key = sec.mnemonic().to_ascii_uppercase().to_string();
                el.child(key_label(key, selected, 0.8))
            })
            .test_support()
            .into_any_element(),
        );
    }

    let wheel_canvas = canvas(
        move |bounds, _, _| {
            bounds_cell.set(Some(bounds));
            bounds
        },
        move |bounds, _, window, _| {
            let center = bounds.center();
            let s = f64::from(bounds.size.width).min(f64::from(bounds.size.height))
                / RadialCommandWheelGeometry::PANEL_DIAMETER;
            for &((inner, outer), angles, gap, fill) in &wedges {
                paint_wedge(
                    window,
                    center,
                    (inner * s, outer * s),
                    angles,
                    gap,
                    fill,
                    border_col,
                );
            }
            paint_circle(
                window,
                center,
                RadialCommandWheelGeometry::HUB_RADIUS * s,
                elevated_fill,
                border_col,
            );
            if let Some(sec) = active_sector {
                let (st_deg, en_deg) = sec.ring1_range_degrees();
                paint_dial_arc(
                    window,
                    center,
                    (RadialCommandWheelGeometry::HUB_RADIUS - 2.0) * s,
                    st_deg + 6.0,
                    en_deg - 6.0,
                    primary_col,
                );
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();

    let hub_size = RadialCommandWheelGeometry::HUB_RADIUS * scale * 2.;
    let hub_title_font = px((12.0 * scale).clamp(9.0, 12.0) as f32);
    let hub_sub_font = px((9.5 * scale).clamp(8.0, 10.0) as f32);
    let hub_dot_col = tint_hsla(wheel.snapshot.hub_tint, cx);
    let hub_el = label_box("wheel-hub".into(), (0., 0.), (hub_size, hub_size))
        .rounded_full()
        .px_2()
        .gap_0p5()
        .child(
            centered()
                .when(
                    show_posture_dot && wheel.snapshot.hub_tint != WheelTint::None,
                    |el| el.child(dot(6.5, hub_dot_col)),
                )
                .child(
                    title(hub_title_font, fg_col)
                        .id("wheel-hub-title")
                        .text_center()
                        .child(hub_title)
                        .test_support(),
                ),
        )
        .when(!hub_subtitle.is_empty(), |el| {
            el.child(
                div()
                    .id("wheel-hub-subtitle")
                    .text_size(hub_sub_font)
                    .text_color(muted_col)
                    .text_center()
                    .child(hub_subtitle)
                    .test_support(),
            )
        })
        .test_support();

    let stage = div()
        .id("command-wheel-surface")
        .relative()
        .w(px(side as f32))
        .h(px(side as f32))
        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
            this.handle_wheel_pointer_move(ev.position, cx);
        }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                cx.stop_propagation();
                this.handle_wheel_pointer_up(ev.position, window, cx);
            }),
        )
        .child(wheel_canvas)
        .children(labels)
        .child(hub_el)
        .test_support();

    let wheel_hotkey = crate::spheres::settings::shortcut_display_for(
        &win.window_id,
        &win.service.db_path(),
        "command_wheel",
        cx,
    );
    overlay_backdrop(
        v_flex()
            .id("command-wheel-backdrop")
            .key_context(COMMAND_WHEEL_KEY_CONTEXT),
        &focus_handle,
        0.36,
        WorkspaceWindow::dismiss_command_wheel,
        cx,
    )
    .items_center()
    .justify_center()
    .gap_2()
    .on_action(cx.listener(|this, _: &WheelTabNext, _, cx| {
        this.step_wheel_sector_keyboard(1, cx);
    }))
    .on_action(cx.listener(|this, _: &WheelTabPrev, _, cx| {
        this.step_wheel_sector_keyboard(-1, cx);
    }))
    .child(stage)
    .child(
        div()
            .max_w_full()
            .mx_2()
            .px_2p5()
            .py_1()
            .rounded_full()
            .bg(elevated_fill)
            .border_1()
            .border_color(border_col)
            .text_xs()
            .text_color(muted_col)
            .text_center()
            .child(format!(
                "{wheel_hotkey} · A/L/C/P/W/R · 1–6 · ↑↓←→ · Backspace · Enter · Esc"
            )),
    )
    .test_support()
    .into_any_element()
}

fn render_quick_bar_overlay(
    win: &WorkspaceWindow,
    _window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let st = win.shell_overlay_state(cx).expect("quick bar state");
    let focus_handle = st.focus_handle.clone();
    let qb = st.quick_bar.clone();
    let (profile, offline) = win.live_posture_core(cx);
    let shell_profile = from_core_profile(profile);
    let effective_route = qb.effective_route(profile, offline);
    let (pill_label, pill_tone) = if offline {
        ("Strict Offline", PrivacyBadgeTone::LocalOnly)
    } else {
        match profile {
            SecurityProfile::LocalOnly => ("On this device", PrivacyBadgeTone::LocalOnly),
            SecurityProfile::AnonCloud => ("Anonymous cloud", PrivacyBadgeTone::AnonymousTor),
            SecurityProfile::PrivateCloud => ("Cloud allowed", PrivacyBadgeTone::PrivateCloud),
        }
    };

    let qb_hotkey = crate::spheres::settings::shortcut_display_for(
        &win.window_id,
        &win.service.db_path(),
        "quick_bar",
        cx,
    );
    let row = || wrap_bar().justify_between();
    let button = |id: &'static str, label: &'static str| Button::new(id).xsmall().label(label);
    type QuickBarAction =
        fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) -> bool;
    let action = |id, label, run: QuickBarAction| {
        button(id, label).on_click(cx.listener(move |this, _, window, cx| {
            let _ = run(this, window, cx);
        }))
    };
    let route_buttons = [
        ("quick-bar-route-local", "local"),
        ("quick-bar-route-zkapi", "zkapi"),
        ("quick-bar-route-near", "near"),
    ]
    .into_iter()
    .map(|(btn_id, route_id)| {
        let allowed = QuickBarModel::route_allowed(route_id, shell_profile, offline);
        let selected = effective_route == route_id;
        let btn = button(btn_id, quick_bar_route_label(route_id))
            .disabled(!allowed)
            .on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.select_quick_bar_route(route_id, cx);
            }));
        if selected { btn.primary() } else { btn.ghost() }
    });

    let input_el: AnyElement = if let Some(ref inp) = qb.input {
        Input::new(inp)
            .id("quick-bar-input")
            .w_full()
            .into_any_element()
    } else {
        quiet_value("Quick Bar initializing…", cx).into_any_element()
    };

    let run_view = win.inspect_quick_bar_run(qb.active_run.as_ref());
    let has_inline_panel = run_view.is_running
        || run_view.answer_text.is_some()
        || run_view.error_text.is_some()
        || run_view.cancelled;
    let has_draft_content = !qb.model.draft.trim().is_empty()
        || qb
            .input
            .as_ref()
            .is_some_and(|i| !i.read(cx).value().trim().is_empty());

    let inline_panel: Option<AnyElement> = has_inline_panel.then(|| {
        v_flex()
            .id("quick-bar-answer-panel")
            .w_full()
            .p_2p5()
            .gap_1p5()
            .rounded(px(8.))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(if run_view.error_text.is_some() {
                cx.theme().warning
            } else {
                cx.theme().border
            })
            .when_some(run_view.activity_label, |el, activity| {
                let label = div()
                    .id("quick-bar-activity")
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().primary)
                    .child(activity)
                    .test_support();
                let stop = button("quick-bar-stop", "Stop")
                    .danger()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.cancel_quick_bar_run(cx);
                    }));
                el.child(row().child(label).child(stop))
            })
            .when_some(run_view.error_text, |el, err| {
                el.child(
                    div()
                        .id("quick-bar-error")
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child(err)
                        .test_support(),
                )
            })
            .when(run_view.cancelled, |el| {
                el.child(
                    quiet_value("Request stopped.", cx)
                        .id("quick-bar-cancelled")
                        .test_support(),
                )
            })
            .when_some(run_view.answer_text, |el, answer| {
                let text = div()
                    .id("quick-bar-answer-text")
                    .w_full()
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(answer.clone())
                    .test_support();
                let copy = button("quick-bar-copy-answer", "Copy")
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()));
                        this.set_quick_bar_status("Copied Quick Bar answer.", cx);
                    }));
                let save = action(
                    "quick-bar-save-answer-inbox",
                    "Save Answer to Inbox",
                    WorkspaceWindow::save_quick_bar_to_private_inbox,
                )
                .ghost();
                let footer = row()
                    .flex_wrap()
                    .child(quiet_value(run_view.footer.unwrap_or_default(), cx))
                    .child(h_flex().gap_1().child(copy).child(save));
                el.child(text).child(footer)
            })
            .test_support()
            .into_any_element()
    });

    let close = button("quick-bar-close", "Esc")
        .ghost()
        .on_click(cx.listener(|this, _, window, cx| this.dismiss_quick_bar(window, cx)));
    let save = action(
        "quick-bar-save-inbox",
        "Save to Inbox",
        WorkspaceWindow::save_quick_bar_draft_to_private_inbox,
    )
    .ghost()
    .disabled(!has_draft_content);
    let open = action(
        "quick-bar-open-in-chat",
        "Open in Chat",
        WorkspaceWindow::open_quick_bar_in_chat,
    )
    .ghost();
    let send = action(
        "quick-bar-send",
        "Send",
        WorkspaceWindow::submit_quick_bar_send,
    )
    .primary();
    let card = v_flex()
        .id("quick-bar-surface")
        .w_full()
        .max_w(px(540.))
        .mx_3()
        .p_3()
        .gap_2p5()
        .rounded(px(12.))
        .bg(cx.theme().popover)
        .border_1()
        .border_color(cx.theme().border)
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_up(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            row()
                .child(
                    row_wrap()
                        .gap_2()
                        .child(div().text_sm().font_semibold().child("Quick Bar"))
                        .child(privacy_pill(pill_label, pill_tone, cx)),
                )
                .child(row_wrap().gap_1().children(route_buttons).child(close)),
        )
        .child(input_el)
        .children(inline_panel)
        .when_some(qb.last_status, |el, msg| {
            el.child(quiet_value(msg, cx).id("quick-bar-status").test_support())
        })
        .child(
            row()
                .child(quiet_value(
                    format!("{qb_hotkey} · Main chat draft stays untouched · Enter to send"),
                    cx,
                ))
                .child(row_wrap().child(save).child(open).child(send)),
        )
        .test_support();

    overlay_backdrop(
        div().id("quick-bar-backdrop"),
        &focus_handle,
        0.30,
        WorkspaceWindow::dismiss_quick_bar,
        cx,
    )
    .flex()
    .items_start()
    .justify_center()
    .pt(px(72.))
    .on_action(
        cx.listener(|this, _: &gpui_kit::base::input::Escape, window, cx| {
            this.dismiss_quick_bar(window, cx);
        }),
    )
    .child(card)
    .test_support()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::CommandWheelOverlayState;
    use cloak_platform::chrome::{
        CommandWheelContext, RadialCommandWheelSnapshot, WheelPlatform, WheelSector,
    };
    use cloak_platform::{HostArch, HostOs, PlatformCapabilities};

    #[test]
    fn command_wheel_uses_platform_capabilities_for_darkbloom_and_keeps_work_on_all_oses() {
        let caps = PlatformCapabilities::current();
        let state = CommandWheelOverlayState::default();
        assert_eq!(state.darkbloom_available, caps.local_darkbloom_hosting);

        for (os, arch, wheel_plat, expect_darkbloom) in [
            (HostOs::MacOs, HostArch::Aarch64, WheelPlatform::MacOs, true),
            (HostOs::MacOs, HostArch::X86_64, WheelPlatform::MacOs, false),
            (
                HostOs::Windows,
                HostArch::X86_64,
                WheelPlatform::Windows,
                false,
            ),
            (HostOs::Linux, HostArch::X86_64, WheelPlatform::Linux, false),
        ] {
            let target_caps = PlatformCapabilities::for_target(os, arch);
            assert_eq!(target_caps.local_darkbloom_hosting, expect_darkbloom);
            let snap = RadialCommandWheelSnapshot::build(&CommandWheelContext {
                platform: wheel_plat,
                darkbloom_available: target_caps.local_darkbloom_hosting,
                ..CommandWheelContext::default()
            });
            let work_items = &snap.sectors[&WheelSector::Work];
            assert!(
                !work_items.is_empty(),
                "Work sector must remain accessible on {}/{}",
                target_caps.os,
                target_caps.arch
            );
            assert_eq!(
                snap.find_item("workApp:darkbloom").is_some(),
                expect_darkbloom,
                "Darkbloom wheel entry mismatch for {}/{}",
                target_caps.os,
                target_caps.arch
            );
        }
    }
}
