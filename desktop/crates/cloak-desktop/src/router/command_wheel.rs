//! Live command wheel overlay and docked Quick Bar
//! (`0.11.5` parity with `CommandWheelModel.swift`, `CommandWheel.swift`, `commandWheel.ts`,
//! and `CommandWheelWindow.tsx`).

mod conversation;
mod quick_bar;
mod voice_crown;
mod voice_guide;

use crate::shared_shell::from_core_profile;
use crate::spheres::settings::{PageEntry, PageTarget, cloud_settings_anchor, search_pages};
use crate::workspace::WorkspaceWindow;
use cloak_core::PermissionDuration;
use cloak_core::private_inbox::{PrivateInboxSource, PrivateInboxStore};
use cloak_core::scrub_engine::ScrubEngine;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::local_access::LocalAskContext;
use cloak_desktop_service::domains::voice::{
    DictationSession, DictationState, SPEECH_LANGUAGES, SpeechLanguage,
};
use cloak_desktop_service::{
    AgentRunState, ChatMode, DeleteThreadPolicy, TurnSubmissionOutcome, build_redacted_notification,
};
use cloak_platform::chrome::{
    CloakDestination, CommandWheelContext, QuickBarModel, RadialCommandWheelGeometry,
    RadialCommandWheelSnapshot, ShellCommand, TransientSurfaceKind, TransientWindowManager,
    WheelActionItem, WheelHit, WheelPlatform, WheelSector, WheelTint,
};
use cloak_platform::interaction_sound::InteractionSound;
use cloak_ui_kit::{Btn, ConfirmSheet, Format, InputCap, LucideIcon, UiSurface};
use gpui_kit::TestSupportExt as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    text::{SelectionFormat, TextView},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;
use std::cell::Cell;
use std::collections::BTreeSet;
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
        Self {
            visible: false,
            snapshot: RadialCommandWheelSnapshot::build(&CommandWheelContext::default()),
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
    pub input: Option<Entity<TextareaState>>,
    pub last_status: Option<String>,
    pub last_sent_thread_id: Option<String>,
    /// Active or latest Quick Bar turn `(thread_id, active_run_generation)` inspected directly
    /// from `DesktopService` without switching main Chat's active thread.
    pub active_run: Option<(String, u64)>,
    pub active_run_service_gen: Option<u64>,
    pub last_prompt: Option<String>,
    submitted: Option<(u64, cloak_desktop_service::domains::voice::VoiceRevision)>,
    pub attached_selection: Option<String>,
    source: Option<SharedString>,
    review: Option<Entity<TextareaState>>,
    language: Option<&'static SpeechLanguage>,
    offer_mac_mic: bool,
    transcript_scroll: ScrollHandle,
}

#[derive(Clone, Copy)]
enum MicTrigger {
    Button,
    Hold,
    MacMic,
}

const SAMPLE_CLAUSE: &str = "This agreement renews annually unless either party gives at least \
    30 days’ written notice before the renewal date.";

impl QuickBarOverlayState {
    fn spanish(&self) -> bool {
        self.language
            .is_some_and(|language| language.locale == "es-ES")
    }

    fn speech_id(&self) -> Option<String> {
        self.active_run
            .as_ref()
            .map(|(id, generation)| format!("quick-bar:{id}:{generation}"))
    }

    fn question<'a>(&self, prompt: &'a str) -> &'a str {
        self.source
            .as_deref()
            .and_then(|s| prompt.strip_suffix(&format!("\n\n```\n{s}\n```")))
            .unwrap_or(prompt)
    }

    fn searching(&self) -> bool {
        self.model.visible && self.review.is_none() && self.attached_selection.is_none()
    }

    fn sample_attached(&self) -> bool {
        self.attached_selection.as_deref() == Some(SAMPLE_CLAUSE)
    }

    fn effective_route(&self, profile: SecurityProfile, offline: bool) -> &'static str {
        if self.sample_attached() {
            return "local";
        }
        QuickBarModel::allowed_routes(from_core_profile(profile), offline)
            .iter()
            .copied()
            .find(|route| *route == self.model.selected_route)
            .unwrap_or("local")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptMark {
    Sending,
    Received,
    Answered,
    Interrupted,
    Reply,
}

#[derive(Debug, Clone, Default)]
struct QuickBarRunView {
    stop_run: Option<(String, u64)>,
    activity_label: Option<String>,
    answer_text: Option<String>,
    earlier: Vec<(TranscriptMark, String)>,
    error_text: Option<String>,
    footer: Option<String>,
    cancelled: bool,
    received: bool,
    streaming_reply: bool,
}

impl QuickBarRunView {
    fn answered(&self) -> bool {
        self.received
            && self.answer_text.is_some()
            && self.activity_label.is_none()
            && self.error_text.is_none()
            && !self.cancelled
    }
}

#[derive(Default)]
struct ShellOverlayWindowState {
    wheel: CommandWheelOverlayState,
    quick_bar: QuickBarOverlayState,
    chrome_manager: TransientWindowManager,
    focus_handle: Option<FocusHandle>,
    return_focus: Option<FocusHandle>,
    wheel_return_focus: Option<FocusHandle>,
    hud_notice: Option<String>,
    has_explicit_visibility: bool,
    quick_bar_poll_task: Option<Task<()>>,
    quick_bar_prepare: Option<Task<()>>,
    quick_dictation: Option<DictationSession>,
    voice_contours: cloak_ui_kit::VoiceContours,
    call: Option<conversation::VoiceCall>,
    hold_to_talk: bool,
    pending_quick_bar_input_clear: bool,
    wheel_canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _subs: Vec<Subscription>,
}

impl ShellOverlayWindowState {
    fn detach_quick_bar_run(&mut self) {
        self.quick_bar_prepare = None;
        self.quick_bar.source = None;
        self.quick_bar.offer_mac_mic = false;
        self.quick_bar.review = None;
        self.quick_bar.last_prompt = None;
        self.quick_bar.submitted = None;
        self.quick_bar.last_sent_thread_id = None;
        self.quick_bar.active_run = None;
        self.quick_bar.active_run_service_gen = None;
        self.quick_bar_poll_task = None;
    }

    fn quick_bar_notice(&mut self, msg: String) {
        self.quick_bar.last_status = Some(msg.clone());
        self.hud_notice = Some(msg);
    }

    fn purge_quick_bar(&mut self) {
        self.voice_contours = Default::default();
        self.quick_dictation = None;
        self.call = None;
        self.hold_to_talk = false;
        self.quick_bar
            .model
            .dismiss_and_purge(&mut self.chrome_manager);
        self.quick_bar.last_status = None;
        self.detach_quick_bar_run();
        self.quick_bar.attached_selection = None;
    }

    fn pointer_hit(&self, pos: Point<Pixels>) -> Option<WheelHit> {
        let (dx, dy) = pointer_to_wheel_offset(pos, self.wheel_canvas_bounds.get()?);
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

cloak_ui_kit::impl_window_store_global!(ShellOverlayGlobal, ShellOverlayWindowState);

impl ShellOverlayGlobal {
    fn ensure_keys(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
            cx.bind_keys([
                KeyBinding::new("tab", WheelTabNext, Some(COMMAND_WHEEL_KEY_CONTEXT)),
                KeyBinding::new("shift-tab", WheelTabPrev, Some(COMMAND_WHEEL_KEY_CONTEXT)),
            ]);
        }
    }

    fn ensure_app(window_id: &str, cx: &mut App) {
        Self::ensure_keys(cx);
        let _ = cx.global_mut::<Self>().inner.entry_mut(window_id);
    }

    fn focus_handle(window_id: &str, cx: &mut App) -> FocusHandle {
        Self::ensure_app(window_id, cx);
        if let Some(fh) = cx
            .global::<Self>()
            .inner
            .windows
            .get(window_id)
            .and_then(|st| st.focus_handle.clone())
        {
            return fh;
        }
        let fh = cx.focus_handle();
        cx.global_mut::<Self>()
            .inner
            .entry_mut(window_id)
            .focus_handle = Some(fh.clone());
        fh
    }

    fn bind_window_close(window_id: &str, window: &mut Window, cx: &mut App) {
        Self::ensure_keys(cx);
        cloak_ui_kit::WindowStore::ensure_eviction::<ShellOverlayWindowState, Self>(
            window_id, window, cx,
        );
    }

    fn mutate<R>(
        window_id: &str,
        cx: &mut App,
        f: impl FnOnce(&mut ShellOverlayWindowState) -> R,
    ) -> R {
        Self::ensure_app(window_id, cx);
        cx.update_global::<Self, R>(|g, _| f(g.inner.entry_mut(window_id)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedHiddenSpheres {
    #[serde(default)]
    hidden_spheres: BTreeSet<String>,
}

fn read_persisted_hidden_spheres(db_path: &Path) -> Option<BTreeSet<String>> {
    let raw = cloak_desktop_service::domains::host_fs_ops::read_text_file_optional(
        &db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("settings-prefs.json"),
    )?;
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

/// Top-level overlay hook rendered inside `WorkspaceWindow::render`.
pub fn render_overlays(
    win: &WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Option<AnyElement> {
    if win.session.read(cx).locked {
        return None;
    }
    let st = win.shell_overlay_state(cx)?;
    let wheel_visible = st.wheel.visible;
    if let Some(inp) = st
        .quick_bar
        .input
        .as_ref()
        .filter(|_| st.pending_quick_bar_input_clear)
        .cloned()
    {
        ShellOverlayGlobal::mutate(&win.window_id, cx, |st| {
            st.pending_quick_bar_input_clear = false;
        });
        inp.update(cx, |s, cx| s.set_value("", window, cx));
    }
    if wheel_visible {
        Some(render_command_wheel_overlay(win, window, cx))
    } else {
        None
    }
}

// Multiline fields otherwise reset the caret to the start when replacing a draft.
fn show_voice_draft(
    input: &Entity<TextareaState>,
    text: String,
    window: &mut Window,
    cx: &mut App,
) {
    let end = text.len();
    input.update(cx, |field, cx| {
        field.set_value(text, window, cx);
        field.set_selected_range(end..end, cx);
    });
}

impl WorkspaceWindow {
    pub(crate) fn play_feedback(&self, sound: InteractionSound, cx: &mut App) {
        if self.settings_play_interface_sounds(cx)
            && !self.is_any_break_ui_active(cx)
            && !self
                .shell_overlay_state(cx)
                .is_some_and(|s| s.call.is_some() || s.quick_dictation.is_some())
            && !self.service.voice_audio_active()
        {
            sound.play();
        }
    }

    fn shell_overlay_state<'a>(&self, cx: &'a App) -> Option<&'a ShellOverlayWindowState> {
        cx.try_global::<ShellOverlayGlobal>()?
            .inner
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

    fn voice_bar_embedded_in_local_voice(&self, cx: &App) -> bool {
        !self.session.read(cx).locked
            && self.active_context_prompt.is_none()
            && !self.onboarding.modal_open
            && !self.is_any_break_ui_active(cx)
            && self.voice_available
            && self.on_local_voice_page(cx)
            && self.active_review.is_none()
    }

    pub(crate) fn render_embedded_voice_hero(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.voice_bar_embedded_in_local_voice(cx) {
            return None;
        }
        self.ensure_quick_bar_input(window, cx);
        let (_, bar) = quick_bar::render_quick_bar_strip(
            self,
            quick_bar::QuickBarPlacement::InlineVoice,
            window,
            cx,
        );
        Some(bar)
    }

    /// Permission requests take precedence over the Command Wheel and Quick Bar.
    pub(crate) fn render_voice_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<Button>, Option<AnyElement>) {
        if self.session.read(cx).locked
            || self.active_context_prompt.is_some()
            || self.onboarding.modal_open
            || self.is_any_break_ui_active(cx)
            || self.voice_bar_embedded_in_local_voice(cx)
        {
            return (None, None);
        }
        if !self.is_quick_bar_open(cx) {
            let mic = self.voice_available.then(|| {
                Btn::symbol(
                    "quick-bar-mic",
                    "Start local voice",
                    LucideIcon::Mic,
                    cx.listener(|this, _, w, cx| this.start_voice_bar(false, w, cx)),
                )
                .tooltip("Start local voice · Hold Ctrl ⇧ Space to dictate")
                .disabled(self.active_review.is_some() || self.is_settings_recording_shortcut(cx))
            });
            return (mic, None);
        }
        let (mic, bar) = quick_bar::render_quick_bar_strip(
            self,
            quick_bar::QuickBarPlacement::TopDock,
            window,
            cx,
        );
        (mic, Some(bar))
    }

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
        let mut action = prompt.scope_title.clone();
        if let Some(first) = action.get_mut(..1) {
            first.make_ascii_lowercase();
        }
        let choices = [
            ("Allow Once", Some(PermissionDuration::Once)),
            ("Allow for 1 Hour", Some(PermissionDuration::OneHour)),
            (
                "Allow Until Revoked",
                Some(PermissionDuration::UntilRevoked),
            ),
            ("Deny", None),
        ];
        let buttons = choices.into_iter().enumerate().map(|(i, (lbl, dur))| {
            Button::new(format!("context-permission-{id}-{i}"))
                .label(lbl)
                .accessibility_label(lbl)
                .track_focus(&self.context_prompt_focus[i])
                .when(i == 0, |b| b.primary())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.answer_context_prompt(id, dur, cx);
                }))
        });
        let card = ConfirmSheet::clamped_scroll("context-permission-card", window)
            .max_w(px(560.))
            .rounded(px(14.))
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_lg()
            .p_5()
            .gap_3()
            .child(
                UiSurface::selectable_text(
                    "context-permission-title",
                    format!("Allow {} to {action}?", prompt.app_name),
                    cx,
                )
                .text_lg()
                .font_semibold(),
            )
            .child(UiSurface::selectable_text(
                "context-permission-detail",
                prompt.detail.clone(),
                cx,
            ))
            .child(UiSurface::quiet(
                format!(
                    "Automatically denied after {} seconds.",
                    prompt.timeout_seconds
                ),
                cx,
            ))
            .child(UiSurface::row_wrap().children(buttons));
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

    pub fn command_wheel_state(&self, cx: &App) -> CommandWheelOverlayState {
        self.shell_overlay_state(cx)
            .map(|st| st.wheel.clone())
            .unwrap_or_default()
    }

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

    pub fn quick_bar_input_entity(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        self.ensure_quick_bar_input(window, cx)
    }

    pub(crate) fn bind_shell_overlay_window_close(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
    }

    pub(crate) fn purge_shell_overlays_on_window_close(&mut self, cx: &mut Context<Self>) {
        self.purge_shell_overlays(None, cx);
    }

    pub(crate) fn purge_shell_overlays_on_lock_event(&mut self, cx: &mut Context<Self>) {
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
        self.purge_shell_overlays_on_window_close(cx);
    }

    pub(crate) fn close_shell_overlays_for_lock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
        self.purge_shell_overlays(Some(window), cx);
    }

    fn purge_shell_overlays(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let _ = self.stop_quick_bar_run_if_active(cx);
        let input = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.wheel.visible = false;
            st.wheel_return_focus = None;
            st.return_focus = None;
            st.wheel.reset_selection();
            st.purge_quick_bar();
            st.pending_quick_bar_input_clear = window.is_none() && st.quick_bar.input.is_some();
            st.chrome_manager.hide_all_for_lock();
            st.quick_bar.input.clone()
        });
        if let (Some(window), Some(inp)) = (window, input) {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        }
    }

    pub(crate) fn is_explicit_shell_overlay_chord(keystroke: &Keystroke) -> bool {
        crate::spheres::settings::mirror_matches_any_shortcut(keystroke)
    }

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
                let _ = self.execute_popout_command(
                    crate::spheres::chat::popout::PopOutCommand::ToggleActive,
                    window,
                    cx,
                );
                true
            }
            _ => false,
        }
    }

    pub fn handle_shell_shortcut(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if crate::spheres::settings::is_recording_shortcut(&self.window_id, cx) {
            return false;
        }
        let db = self.service.db_path();
        if let Some(action) =
            crate::spheres::settings::match_shortcut_action(&self.window_id, &db, keystroke, cx)
        {
            return self.dispatch_shortcut_action(&action, window, cx);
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
        if keystroke.key.eq_ignore_ascii_case("escape")
            && (st.call.is_some()
                || st.quick_dictation.is_some()
                || st
                    .quick_bar
                    .input
                    .as_ref()
                    .is_some_and(|i| i.read(cx).focus_handle(cx).is_focused(window))
                || st
                    .quick_bar
                    .review
                    .as_ref()
                    .is_some_and(|i| i.read(cx).focus_handle(cx).is_focused(window)))
        {
            self.escape_quick_bar(window, cx);
            return true;
        }
        false
    }

    pub(crate) fn toggle_command_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if self.is_command_wheel_open(cx) {
            return self.dismiss_command_wheel(window, cx);
        }
        self.finish_window_dictation(window, cx);
        let st = self.shell_overlay_state(cx).expect("bound wheel overlay");
        let hidden = (!st.has_explicit_visibility)
            .then(|| read_persisted_hidden_spheres(&self.service.db_path()))
            .flatten()
            .unwrap_or_else(|| st.wheel.hidden_spheres.clone());
        let snap = self.build_command_wheel_snapshot(&hidden, &st.wheel.pinned_sphere_apps, cx);
        let focus = ShellOverlayGlobal::focus_handle(&self.window_id, cx);
        let previous = window.focused(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.wheel_return_focus = previous;
            st.wheel.hidden_spheres = hidden;
            st.wheel.snapshot = snap;
            st.wheel.reset_selection();
            st.wheel.visibility_generation = st
                .chrome_manager
                .show(TransientSurfaceKind::CommandWheel, false);
            st.wheel.visible = true;
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_command_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let was_open = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let open = std::mem::replace(&mut st.wheel.visible, false);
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
            let previous =
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.wheel_return_focus.take());
            self.restore_overlay_focus(previous, window, cx);
        }
    }

    fn restore_overlay_focus(
        &self,
        previous: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = previous.filter(|focus| focus.is_rendered(window));
        window.focus(target.as_ref().unwrap_or(&self.window_focus), cx);
        cx.notify();
    }

    pub(crate) fn toggle_quick_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if self.is_quick_bar_open(cx) {
            return self.dismiss_quick_bar(window, cx);
        }
        if self.is_command_wheel_open(cx) {
            self.dismiss_command_wheel(window, cx);
        }
        let input = self.ensure_quick_bar_input(window, cx);
        if ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            std::mem::take(&mut st.pending_quick_bar_input_clear)
        }) {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let (profile_wire, offline) = self.live_posture_wire(cx);
        let previous = window.focused(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.return_focus = previous;
            st.quick_bar.last_status = None;
            st.quick_bar
                .model
                .open(&mut st.chrome_manager, profile_wire, offline);
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub fn open_quick_bar_with_selection(
        &mut self,
        selected_text: String,
        auto_prompt: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
        {
            return;
        }
        if let Some(st) = self.shell_overlay_state(cx)
            && st.quick_bar.model.visible
            && (st.call.is_some()
                || st.quick_dictation.is_some()
                || st.quick_bar.review.is_some()
                || st
                    .quick_bar
                    .input
                    .as_ref()
                    .is_some_and(|i| !i.read(cx).value().is_empty() || i.read(cx).is_composing()))
        {
            return self
                .set_quick_bar_status("Finish the current draft before adding a selection.", cx);
        }
        let trimmed_sel = selected_text.trim();
        if trimmed_sel.is_empty() {
            return;
        }
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if self.is_command_wheel_open(cx) {
            self.dismiss_command_wheel(window, cx);
        }
        let input = self.ensure_quick_bar_input(window, cx);
        self.stop_quick_bar_run_if_active(cx);
        let draft = auto_prompt.unwrap_or("").to_owned();
        input.update(cx, |s, cx| s.set_value(draft.clone(), window, cx));
        let (profile_wire, offline) = self.live_posture_wire(cx);
        let previous = window.focused(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.pending_quick_bar_input_clear = false;
            if st.return_focus.is_none() {
                st.return_focus = previous;
            }
            st.quick_bar.last_status = None;
            st.detach_quick_bar_run();
            st.quick_bar.attached_selection = Some(trimmed_sel.to_owned());
            st.quick_bar.model.draft = draft;
            st.quick_bar.model.selected_route = "local".to_owned();
            st.quick_bar
                .model
                .open(&mut st.chrome_manager, profile_wire, offline);
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        cx.notify();
        if auto_prompt.is_some_and(|p| !p.trim().is_empty()) {
            let _ = self.submit_quick_bar_send(window, cx);
        }
    }

    // The example uses only the bundled clip. Editing its draft cancels automatic submission.
    fn play_voice_example(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_quick_bar_open(cx)
            || self.shell_overlay_state(cx).is_some_and(|st| {
                st.call.is_none()
                    && st.quick_dictation.is_none()
                    && st.quick_bar_prepare.is_none()
                    && st.quick_bar.active_run.is_none()
                    && st.quick_bar.attached_selection.is_none()
                    && st.quick_bar.model.draft.is_empty()
            })
        {
            self.open_quick_bar_with_selection(SAMPLE_CLAUSE.into(), None, window, cx);
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        if !self.quick_bar_actions_allowed(cx)
            || st.call.is_some()
            || !st.quick_bar.sample_attached()
            || st.quick_bar_prepare.is_some()
            || st.quick_bar.review.is_some()
            || !st.quick_bar.model.draft.is_empty()
            || self.active_review.is_some()
        {
            return;
        }
        let Some(input) = st.quick_bar.input.clone() else {
            return;
        };
        if !input.read(cx).value().is_empty() || input.read(cx).is_composing() {
            return;
        }
        if !self.service.voice_snapshot().local_wav_import_available {
            let prompt = Format::pick(
                st.quick_bar.spanish(),
                "¿Con cuánta antelación debo avisar?",
                "How many days of written notice are required?",
            );
            input.update(cx, |i, cx| i.set_value(prompt, window, cx));
            return;
        }
        let generation = st.quick_bar.model.visibility_generation;
        let session = self.session.read(cx).service_generation;
        let result = self.service.voice_spawn_example();
        let task = cx.spawn_in(window, async move |weak, cx| {
            let response = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("Voice example interrupted.".into()));
            let _ = weak.update_in(cx, |this, w, cx| {
                let current = ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                    if st.quick_bar.model.visibility_generation != generation {
                        return false;
                    }
                    st.quick_bar_prepare = None;
                    st.quick_bar.sample_attached() && st.quick_bar.model.draft.is_empty()
                });
                cx.notify();
                if !current
                    || !this.quick_bar_actions_allowed(cx)
                    || this.active_review.is_some()
                    || this.session.read(cx).service_generation != session
                    || !input.read(cx).value().is_empty()
                    || input.read(cx).is_composing()
                {
                    return;
                }
                let question = match response {
                    Ok(audio) => audio.transcript,
                    Err(reason) => return this.set_quick_bar_status(&reason, cx),
                };
                ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                    st.quick_bar.model.draft.clone_from(&question);
                });
                input.update(cx, |i, cx| i.set_value(question, w, cx));
                if this.service.workspace_chat_route_status().1 {
                    this.submit_quick_bar_send(w, cx);
                }
            });
        });
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = None;
            st.quick_bar_prepare = Some(task);
        });
        cx.notify();
    }

    fn escape_quick_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice_call(cx) {
            return self.end_call(window, cx);
        }
        if self
            .shell_overlay_state(cx)
            .is_some_and(|st| st.quick_bar.review.is_some())
        {
            return self.finish_quick_review(false, window, cx);
        }
        let (session, input) = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.hold_to_talk = false;
            (st.quick_dictation.take(), st.quick_bar.input.clone())
        });
        if let (Some(session), Some(input)) = (session, input) {
            if let Some(draft) = session.without_speech(&input.read(cx).value()) {
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.quick_bar.model.draft.clone_from(&draft);
                });
                input.update(cx, |s, cx| s.set_value(draft, window, cx));
            }
            window.focus(&input.read(cx).focus_handle(cx), cx);
            self.set_quick_bar_status("", cx);
        } else {
            self.dismiss_quick_bar(window, cx);
        }
    }

    // Focus can move to an approval before the push-to-talk key is released.
    pub(crate) fn finish_window_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_call(window, cx);
        self.finish_draft_dictation(cx);
    }

    pub(crate) fn finish_draft_dictation(&self, cx: &mut Context<Self>) {
        self.stop_quick_dictation(cx);
        self.saved_work.read(cx).finish_dictation();
        self.finish_voice_note_dictation(cx);
    }

    fn stop_quick_dictation(&self, cx: &mut Context<Self>) {
        if let Some(session) = self
            .shell_overlay_state(cx)
            .and_then(|s| s.quick_dictation.as_ref())
        {
            session.stop();
            cx.notify();
        }
    }

    pub(crate) fn start_voice_bar(
        &mut self,
        hold: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_use_workspace_shortcut(window, cx)
            || self.is_any_break_ui_active(cx)
            || self.is_command_wheel_open(cx)
            || self.active_review.is_some()
        {
            return;
        }
        if !self.is_quick_bar_open(cx) {
            self.toggle_quick_bar(window, cx);
            // A new voice draft always starts locally, regardless of the previous question.
            self.select_quick_bar_route("local", cx);
        }
        if hold {
            self.start_quick_dictation(MicTrigger::Hold, window, cx);
        } else {
            self.toggle_quick_dictation(window, cx);
        }
    }

    pub(crate) fn handle_voice_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &ev.keystroke;
        let m = key.modifiers;
        let hold = matches!(key.key.as_str(), "space" | " ") && m.control && !m.platform;
        let primary = self
            .service
            .platform_capabilities()
            .is_primary_key_modifier(m.platform, m.control);
        let toggle = primary && key.key.eq_ignore_ascii_case("d");
        if m.alt
            || !m.shift
            || !(hold || toggle)
            || !self.voice_available
            || self.is_command_wheel_open(cx)
            || self.is_any_break_ui_active(cx)
            || self.active_review.is_some()
            || self
                .shell_overlay_state(cx)
                .is_some_and(|s| s.quick_bar.review.is_some())
        {
            return false;
        }
        // Keep Chat's existing shortcut attached to its own composer.
        if toggle && self.chat_is_open() && !self.help_open && !self.is_quick_bar_open(cx) {
            return false;
        }
        if !ev.is_held {
            self.start_voice_bar(hold, window, cx);
        }
        window.prevent_default();
        cx.stop_propagation();
        true
    }

    pub(crate) fn finish_push_to_talk(
        &mut self,
        ev: &KeyUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(ev.keystroke.key.as_str(), "space" | " ")
            && self.shell_overlay_state(cx).is_some_and(|s| s.hold_to_talk)
        {
            self.stop_quick_dictation(cx);
            cx.stop_propagation();
        }
    }

    fn toggle_quick_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice_call(cx) {
            return self.end_call(window, cx);
        }
        if self
            .shell_overlay_state(cx)
            .is_some_and(|st| st.quick_dictation.is_some())
        {
            self.stop_quick_dictation(cx);
        } else {
            self.start_quick_dictation(MicTrigger::Button, window, cx);
        }
    }

    fn start_quick_dictation(
        &mut self,
        trigger: MicTrigger,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.quick_bar_actions_allowed(cx) || !self.is_quick_bar_open(cx) {
            return;
        }
        let input = self.ensure_quick_bar_input(window, cx);
        if input.read(cx).is_composing() {
            return;
        }
        // macOS and Windows sample this preference on demand.
        gpui_kit::base::apply_system_reduce_motion(cx);
        let Some(state) = self.shell_overlay_state(cx) else {
            return;
        };
        if state.quick_bar.review.is_some()
            || state.call.is_some()
            || state.quick_bar_prepare.is_some()
        {
            return;
        }
        let language = state.quick_bar.language;
        let live = !matches!(trigger, MicTrigger::Hold)
            && state.quick_bar.model.selected_route == "local"
            && self.service.local_conversation_available()
            && !state
                .quick_bar
                .active_run
                .as_ref()
                .is_some_and(|r| self.quick_bar_run_active(r));
        if let Some(id) = state.quick_bar.speech_id() {
            self.service.voice_stop_playback_for(Some(&id));
        }
        if live {
            return self.start_call(matches!(trigger, MicTrigger::MacMic), window, cx);
        }
        match self.service.voice_dictate_in(
            &input.read(cx).value(),
            language,
            matches!(trigger, MicTrigger::MacMic),
        ) {
            Ok(session) => {
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.quick_bar_prepare = None;
                    st.quick_bar.last_status = None;
                    st.voice_contours = Default::default();
                    st.quick_dictation = Some(session);
                    st.quick_bar.offer_mac_mic = false;
                    st.hold_to_talk = matches!(trigger, MicTrigger::Hold);
                });
                window.focus(&input.read(cx).focus_handle(cx), cx);
                cx.notify();
            }
            Err(reason) => self.set_quick_bar_status(&reason, cx),
        }
    }

    fn sync_quick_dictation(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(input) = st.quick_bar.input.clone() else {
            return;
        };
        if st.quick_dictation.is_none() || input.read(cx).is_composing() {
            return;
        }
        let current = input.read(cx).value().to_string();
        let next = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let session = st.quick_dictation.as_mut()?;
            let (text, result) = session.sync(&current);
            if let Some(updated) = &text
                && result.is_none()
            {
                st.voice_contours.revise(&current, updated);
                st.voice_contours.hear(session.dictated_text(), false);
            }
            if let Some(done) = result {
                st.quick_bar.offer_mac_mic = session.offer_mac_mic();
                st.quick_bar.last_status = done.err();
                st.voice_contours = Default::default();
                st.quick_dictation = None;
                st.hold_to_talk = false;
            }
            text
        });
        if let Some(text) = next {
            if text.chars().count() <= InputCap::PROMPT {
                show_voice_draft(&input, text.clone(), window, cx);
            }
            let accepted = input.read(cx).value().to_string();
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                if text != accepted {
                    st.quick_dictation = None;
                    st.hold_to_talk = false;
                    st.voice_contours = Default::default();
                    st.quick_bar.last_status = Some("Dictation stopped. The draft is full.".into());
                }
                st.quick_bar.model.draft = accepted;
            });
        }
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
            let previous =
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.return_focus.take());
            self.restore_overlay_focus(previous, window, cx);
        }
    }

    pub(crate) fn clamp_overlays_for_posture(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<ShellOverlayGlobal>() {
            return;
        }
        let (profile_wire, offline) = self.live_posture_wire(cx);
        let (hidden, pins) = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let previous = st.quick_bar.model.selected_route.clone();
            st.quick_bar.model.clamp_route(profile_wire, offline);
            if st.quick_bar.model.selected_route != previous {
                st.quick_bar_prepare = None;
                st.quick_bar.last_status = None;
            }
            (
                st.wheel.hidden_spheres.clone(),
                st.wheel.pinned_sphere_apps.clone(),
            )
        });
        let snap = self.build_command_wheel_snapshot(&hidden, &pins, cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.wheel.snapshot = snap);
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

    fn resolve_cloud_model_name(&self, route_id: &str) -> String {
        self.service
            .workspace_route_catalog()
            .iter()
            .find(|r| r.route_id == route_id)
            .and_then(|r| r.models.first())
            .map(|m| m.display_name.to_owned())
            .unwrap_or_else(|| {
                if route_id == "zkapi" {
                    "Qwen3 235B (zkAPI)".to_owned()
                } else {
                    "DeepSeek V3.1 (NEAR TEE)".to_owned()
                }
            })
    }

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
            let model = self.resolve_cloud_model_name(route_id);
            let _ = self
                .service
                .workspace_request_route_change(route_id, &model, true);
            if !self
                .service
                .workspace_thread_by_id(&new_id)
                .is_some_and(|t| t.selected_route_id == route_id)
            {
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
        self.dismiss_command_wheel(window, cx);
        let prev_dest = self.current_destination(cx);
        let _ = self.save_active_chat_draft(window, cx);
        let Some((id, _)) = self
            .service
            .workspace_new_thread(ChatMode::Ask, title.map(str::to_owned))
        else {
            return false;
        };
        self.seed_current_nav_destination(prev_dest, window, cx);
        let opened = self.open_chat_and_focus(id, window, cx);
        if opened {
            self.play_feedback(InteractionSound::New, cx);
        }
        opened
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
        self.dismiss_command_wheel(window, cx);
        let (profile, offline) = self.live_posture_core(cx);
        if offline || !profile.allows_any_cloud() {
            let reason = Format::pick(
                offline,
                "Turn off Offline Session to use Cloud Chat.",
                "Choose Anon only or Normal Web in Connections to use Cloud Chat.",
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
        let (route, title) = match profile {
            SecurityProfile::AnonCloud => ("zkapi", "Anon Cloud Chat"),
            _ => ("near", "Cloud Chat"),
        };
        self.open_cloud_thread(route, title, window, cx)
    }

    pub(super) fn start_cloud_mode(
        &mut self,
        route: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (profile, offline) = self.live_posture_core(cx);
        let catalog = self.service.workspace_route_catalog();
        let active_route = self
            .service
            .workspace_agent_snapshot()
            .active_thread
            .and_then(|t| {
                catalog
                    .iter()
                    .find(|p| p.route_id == t.selected_route_id)
                    .filter(|p| p.provider_group == "Private Cloud" && p.route_id != "near")
                    .map(|p| p.route_id)
            });
        let route = if route == "tempo" {
            active_route.unwrap_or(route)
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
        let prev_dest = self.current_destination(cx);
        let prev_id = self.save_active_chat_draft(window, cx);
        let Some(new_id) = self.new_thread_on_route(route_id, title, None) else {
            self.restore_chat_thread(&prev_id);
            let (_, offline) = self.live_posture_core(cx);
            return self.open_settings_at(cloud_settings_anchor(offline), window, cx);
        };
        self.seed_current_nav_destination(prev_dest, window, cx);
        let opened = self.open_chat_and_focus(new_id, window, cx);
        if opened {
            self.play_feedback(InteractionSound::New, cx);
        }
        opened
    }

    pub(crate) fn exec_scrub_clipboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_command_wheel(window, cx);
        let (title, body) = match cx
            .read_from_clipboard()
            .and_then(|i| i.text())
            .filter(|t| !t.is_empty())
        {
            None => (
                "Clipboard clean",
                "Clipboard is empty — nothing to scrub.".to_owned(),
            ),
            Some(text) => {
                let res = ScrubEngine::scrub_text(&text, false, &[]);
                if res.secret_count > 0 {
                    cx.write_to_clipboard(ClipboardItem::new_string(res.scrubbed));
                    let count = Format::plural(res.secret_count, "secret", "secrets");
                    (
                        "Clipboard scrubbed",
                        format!("Scrubbed {count} from clipboard."),
                    )
                } else {
                    (
                        "Clipboard clean",
                        "No secrets detected in clipboard.".to_owned(),
                    )
                }
            }
        };
        self.record_shell_hud_notice("cloak.clipboard.scrub", "privacy", title, &body, cx);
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
        if self.voice_call(cx) {
            return false;
        }
        let (profile, offline) = self.live_posture_core(cx);
        if !QuickBarModel::route_allowed(route_id, from_core_profile(profile), offline) {
            return false;
        }
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if st.quick_bar.model.selected_route != route_id {
                st.quick_bar_prepare = None;
                st.quick_bar.last_status = None;
                st.quick_bar.model.selected_route = route_id.to_owned();
            }
        });
        cx.notify();
        true
    }

    fn open_quick_result(
        &mut self,
        entry: &'static PageEntry,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.quick_bar_actions_allowed(cx)
            || self.voice_call(cx)
            || self.shell_overlay_state(cx).is_some_and(|st| {
                st.quick_bar_prepare.is_some()
                    || st
                        .quick_bar
                        .active_run
                        .as_ref()
                        .is_some_and(|run| self.quick_bar_run_active(run))
            })
        {
            return;
        }
        self.dismiss_quick_bar(w, cx);
        match &entry.target {
            PageTarget::Page(dest) => {
                self.navigate_destination(dest.clone(), w, cx);
            }
            PageTarget::Section(anchor) => {
                self.open_settings_at(*anchor, w, cx);
            }
            PageTarget::Model => self.show_model_result(entry.id, w, cx),
        }
    }

    fn resolve_quick_bar_submission(
        &self,
        cx: &mut Context<Self>,
    ) -> (
        String,
        &'static str,
        Option<String>,
        Option<Entity<TextareaState>>,
    ) {
        ShellOverlayGlobal::ensure_app(&self.window_id, cx);
        let qb = &self
            .shell_overlay_state(cx)
            .expect("shell overlay state")
            .quick_bar;
        let draft = qb.model.draft.trim();
        let prompt = if draft.is_empty() && !self.voice_call(cx) {
            qb.input
                .as_ref()
                .map(|i| i.read(cx).value().trim().to_owned())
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

    fn inspect_quick_bar_run(&self, qb: &QuickBarOverlayState, cx: &App) -> QuickBarRunView {
        let active_run = qb.active_run.as_ref();
        let sess = self.session.read(cx);
        if sess.locked || qb.active_run_service_gen != Some(sess.service_generation) {
            return QuickBarRunView::default();
        }
        let Some((tid, run_gen)) = active_run else {
            return QuickBarRunView::default();
        };
        let Some(t) = self
            .service
            .workspace_thread_by_id(tid)
            .filter(|t| t.active_run_generation == *run_gen)
        else {
            return QuickBarRunView::default();
        };
        let is_running = t.has_pending_work();
        let activity_label = is_running.then(|| match &t.run_state {
            AgentRunState::Running { activity, .. } if !activity.trim().is_empty() => {
                activity.clone()
            }
            AgentRunState::Stopping => "Stopping…".to_owned(),
            AgentRunState::AwaitingApproval { reason } => reason.clone(),
            _ if t.pending_mode_upgrade_prompt.is_some() => {
                "Review the Agent request in Chat.".to_owned()
            }
            _ => format!("Asking {}…", quick_bar_route_label(&t.selected_route_id)),
        });
        let last = t.messages.iter().rposition(|m| m.role == "user");
        let question = last.map(|i| &t.messages[i]);
        let current =
            question.is_some_and(|m| Some(m.content.as_str()) == qb.last_prompt.as_deref());
        let answer = last.filter(|_| current).and_then(|i| {
            t.messages[i + 1..]
                .iter()
                .rev()
                .find(|m| m.role == "assistant")
        });
        // A model may revise its choice as it speaks. Show only the resolved options.
        let choosing = self
            .shell_overlay_state(cx)
            .and_then(|st| st.call.as_ref()?.last_cue.as_ref())
            .is_some_and(|cue| cue.choice.asking());
        let answer_text = answer
            .filter(|m| !(m.content.trim().is_empty() || choosing && m.streaming))
            .map(|m| m.content.clone());
        // A queued request or a restored draft is not a model acknowledgement.
        let received = answer.is_some_and(|m| {
            !m.content.trim().is_empty()
                && (is_running || !m.streaming && m.completion_status.is_none())
        });
        let error_text = (!is_running)
            .then(|| match &t.run_state {
                AgentRunState::NeedsReview { reason } => Some(format!("Needs review · {reason}")),
                AgentRunState::Reconciling { reason } => Some(reason.clone()),
                _ => t
                    .route_change_prompt
                    .clone()
                    .or_else(|| t.persistence_error.clone()),
            })
            .flatten();
        let footer = (answer_text.is_some() || is_running).then(|| {
            let privacy = t
                .turn_receipts
                .last()
                .map(|r| r.privacy_label.as_str())
                .or_else(|| t.locked_route.as_ref().map(|r| r.privacy_label.as_str()));
            match (t.selected_model.trim(), privacy) {
                ("", None) => quick_bar_route_label(&t.selected_route_id).to_owned(),
                ("", Some(p)) => p.to_owned(),
                (m, None) => m.to_owned(),
                (m, Some(p)) => format!("{m} · {p}"),
            }
        });
        // Use the very same thread that the local model sees. The most recent
        // question and its reply are already rendered with the live controls.
        let earlier = last
            .filter(|_| current)
            .map(|last| {
                t.messages[..last]
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        matches!(m.role.as_str(), "user" | "assistant")
                            && !m.content.trim().is_empty()
                    })
                    .map(|(i, m)| {
                        let mark = if m.role == "assistant" {
                            TranscriptMark::Reply
                        } else if t.messages.get(i + 1).is_some_and(|next| {
                            next.role == "assistant"
                                && !next.streaming
                                && next.completion_status.is_none()
                                && !next.content.trim().is_empty()
                        }) {
                            TranscriptMark::Answered
                        } else {
                            TranscriptMark::Interrupted
                        };
                        (mark, m.content.clone())
                    })
                    .collect()
            })
            .unwrap_or_default();
        QuickBarRunView {
            streaming_reply: !choosing
                && t.mode == ChatMode::Ask
                && t.effective_route_id() == "local"
                && matches!(t.run_state, AgentRunState::Running { .. })
                && t.route_change_prompt.is_none()
                && answer.is_some_and(|m| m.streaming && m.completion_status.is_none()),
            received,
            earlier,
            stop_run: active_run.filter(|_| t.can_stop()).cloned(),
            activity_label,
            answer_text,
            error_text,
            footer,
            cancelled: t.run_state == AgentRunState::Stopped
                || answer.is_some_and(|m| m.completion_status.is_some()),
        }
    }

    fn stop_quick_bar_run_if_active(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self
            .shell_overlay_state(cx)
            .and_then(|st| st.quick_bar.active_run.as_ref())
        else {
            return false;
        };
        self.service
            .voice_stop_playback_for(Some(&format!("quick-bar:{}:{}", run.0, run.1)));
        self.quick_bar_run_active(run)
            && self
                .service
                .workspace_stop_thread_run(&run.0, Some(run.1))
                .is_ok()
    }

    fn resumable_voice_thread(&self, (id, generation): &(String, u64)) -> bool {
        self.service.workspace_thread_by_id(id).is_some_and(|t| {
            t.active_run_generation == *generation
                && t.mode == ChatMode::Ask
                && t.effective_route_id() == "local"
                && !t.has_pending_work()
        })
    }

    fn quick_bar_run_active(&self, (id, run_gen): &(String, u64)) -> bool {
        self.service
            .workspace_thread_by_id(id)
            .is_some_and(|t| t.active_run_generation == *run_gen && t.has_pending_work())
    }

    fn spawn_quick_bar_poll_if_running(
        &mut self,
        qb_tid: String,
        expected_gen: u64,
        expected_service_gen: u64,
        cx: &mut Context<Self>,
    ) {
        let run = (qb_tid, expected_gen);
        let task = cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep = weak.update(cx, |this, cx| {
                    let sess = this.session.read(cx);
                    if sess.locked || sess.service_generation != expected_service_gen {
                        return false;
                    }
                    let matching = this.shell_overlay_state(cx).is_some_and(|st| {
                        st.quick_bar.model.visible
                            && st.quick_bar.active_run.as_ref() == Some(&run)
                            && st.quick_bar.active_run_service_gen == Some(expected_service_gen)
                    });
                    if !matching {
                        return false;
                    }
                    let active = this.quick_bar_run_active(&run);
                    cx.notify();
                    active
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        });
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar_poll_task = Some(task);
        });
    }

    fn quick_bar_actions_allowed(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .is_some_and(|st| st.quick_bar.model.visible && st.quick_dictation.is_none())
            && !self.is_any_break_ui_active(cx)
            && !self.service.has_external_readonly_host()
            && self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn set_quick_bar_status(&self, msg: &str, cx: &mut Context<Self>) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = (!msg.is_empty()).then(|| msg.to_owned());
        });
        cx.notify();
    }

    fn persist_private_inbox_entry(
        &mut self,
        title: Option<String>,
        body: String,
        clear_input: Option<Entity<TextareaState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ok_msg = Format::pick(
            clear_input.is_some(),
            "Saved to Private Inbox.",
            "Answer saved to Private Inbox.",
        );
        let db = self.service.db_path();
        let mut store = PrivateInboxStore::open(db.parent().unwrap_or_else(|| Path::new(".")));
        let res = store.add_item(
            title,
            body,
            PrivateInboxSource::Note,
            Some("quick-bar".into()),
        );
        let (id, heading, msg) = match &res {
            Ok(_) => {
                if let Some(inp) = clear_input {
                    inp.update(cx, |s, cx| s.set_value("", window, cx));
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        st.quick_bar_prepare = None;
                        st.quick_bar.model.draft.clear();
                    });
                }
                (
                    "cloak.quickbar.private_inbox",
                    "Saved to Private Inbox",
                    ok_msg.to_owned(),
                )
            }
            Err(err) => (
                "cloak.quickbar.private_inbox_error",
                "Private Inbox save failed",
                format!("Could not save to Private Inbox: {err}"),
            ),
        };
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = Some(msg.clone());
        });
        self.record_shell_hud_notice(id, "inbox", heading, &msg, cx);
        res.is_ok()
    }

    fn edit_quick_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quick_bar_actions_allowed(cx) {
            return;
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let qb = &st.quick_bar;
        if st.quick_bar_prepare.is_some()
            || qb.review.is_some()
            || qb.attached_selection.is_some()
            || qb
                .input
                .as_ref()
                .is_some_and(|i| !i.read(cx).value().is_empty())
        {
            return;
        }
        let run = self.inspect_quick_bar_run(qb, cx);
        if run.activity_label.is_some() || run.cancelled || run.error_text.is_some() {
            return;
        }
        let Some(answer) = run.answer_text else {
            return;
        };
        if answer.chars().count() > InputCap::PROMPT {
            return self.set_quick_bar_status("Open this longer answer in Chat.", cx);
        }
        if let Some(id) = qb.speech_id() {
            self.service.voice_stop_playback_for(Some(&id));
        }
        let title = Format::pick(qb.spanish(), "Borrador", "Draft");
        let editor = InputCap::capped_textarea(window, cx, title, 5, InputCap::PROMPT);
        editor.update(cx, |s, cx| s.set_value(answer, window, cx));
        window.focus(&editor.read(cx).focus_handle(cx), cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.last_status = None;
            st.quick_bar.review = Some(editor);
        });
        cx.notify();
    }

    fn finish_quick_review(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quick_bar_actions_allowed(cx) {
            return;
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(editor) = &st.quick_bar.review else {
            return;
        };
        let input = st.quick_bar.input.clone();
        if save {
            if editor.read(cx).is_composing() {
                return;
            }
            let text = editor.read(cx).value().to_string();
            if text.trim().is_empty() {
                return self.set_quick_bar_status(
                    Format::pick(
                        st.quick_bar.spanish(),
                        "Escribe un borrador.",
                        "Enter a draft to save.",
                    ),
                    cx,
                );
            }
            if !self.persist_private_inbox_entry(None, text, None, window, cx) {
                return;
            }
        }
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.review = None;
            st.quick_bar.last_status = save.then(|| {
                Format::pick(
                    st.quick_bar.spanish(),
                    "Borrador guardado.",
                    "Draft saved to Private Inbox.",
                )
                .into()
            });
        });
        if let Some(input) = input {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub fn save_quick_bar_draft_to_private_inbox(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_quick_bar_inbox(false, window, cx)
    }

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
        if prefer_answer && let Some(answer) = self.inspect_quick_bar_run(qb, cx).answer_text {
            let answer = answer.trim();
            let q = qb
                .last_prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| (!live_prompt.is_empty()).then_some(live_prompt.as_str()));
            let title = q
                .map(|p| p.chars().take(80).collect())
                .unwrap_or_else(|| "Quick Bar Answer".to_owned());
            let body = match q {
                Some(p) => format!("**Prompt:** {p}\n\n{answer}"),
                None => answer.to_owned(),
            };
            self.persist_private_inbox_entry(Some(title), body, None, window, cx)
        } else if !live_prompt.is_empty() {
            let inp = Some(input_opt.unwrap_or_else(|| self.ensure_quick_bar_input(window, cx)));
            self.persist_private_inbox_entry(None, live_prompt, inp, window, cx)
        } else {
            let msg = Format::pick(
                prefer_answer,
                "Enter a note or ask a question to save to Private Inbox.",
                "Enter a note to save to Private Inbox.",
            );
            self.set_quick_bar_status(msg, cx);
            false
        }
    }

    pub fn submit_quick_bar_send(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.shell_overlay_state(cx).is_some_and(|st| {
            st.call.is_some() || st.quick_bar_prepare.is_some() || st.quick_bar.review.is_some()
        }) {
            return false;
        }
        self.send_quick_bar_message(None, window, cx)
    }

    fn send_quick_bar_message(
        &mut self,
        local: Option<LocalAskContext>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.quick_bar_actions_allowed(cx) {
            return false;
        }
        let Some(service_gen) = self
            .service
            .snapshot()
            .ok()
            .filter(|s| !s.locked)
            .map(|s| s.service_generation)
        else {
            return false;
        };
        let (live_prompt, route_id, _, input_opt) = self.resolve_quick_bar_submission(cx);
        let live = self.voice_call(cx);
        if live
            && (route_id != "local"
                || self.active_review.is_some()
                || self.active_context_prompt.is_some())
        {
            return false;
        }
        let attached_selection = self
            .shell_overlay_state(cx)
            .and_then(|st| st.quick_bar.attached_selection.clone())
            .filter(|s| !s.trim().is_empty());
        if live_prompt.is_empty()
            && matches!(attached_selection.as_deref(), None | Some(SAMPLE_CLAUSE))
        {
            return false;
        }
        // An interruption before dispatch rolls back the first message, including its
        // selection. Keep the visible source on the replacement question in that case.
        let selection = attached_selection.as_deref().or_else(|| {
            let st = self.shell_overlay_state(cx)?;
            st.call.as_ref()?;
            let source = st.quick_bar.source.as_deref()?;
            let (id, generation) = st.quick_bar.active_run.as_ref()?;
            let thread = self.service.workspace_thread_by_id(id)?;
            (thread.active_run_generation == *generation
                && !thread.messages.iter().any(|message| message.role == "user"))
            .then_some(source)
        });
        let base_prompt = match (&live_prompt.is_empty(), selection) {
            (true, Some(sel)) => sel.to_owned(),
            (false, Some(sel)) => format!("{live_prompt}\n\n```\n{sel}\n```"),
            (_, None) => live_prompt.clone(),
        };
        if route_id == "local" && local.is_none() {
            // Read approved folders and macOS sources away from the window thread.
            // Editing, switching routes or closing the overlay drops this task.
            let service = self.service.clone();
            let Some(state) = self.shell_overlay_state(cx) else {
                return false;
            };
            let generation = state.quick_bar.model.visibility_generation;
            let revision = state
                .call
                .as_ref()
                .and_then(conversation::VoiceCall::revision);
            if live && revision.is_none() {
                return false;
            }
            let query = if live_prompt.is_empty() {
                base_prompt.clone()
            } else {
                live_prompt.clone()
            };
            let sample = attached_selection.as_deref() == Some(SAMPLE_CLAUSE)
                || live && state.quick_bar.source.as_deref() == Some(SAMPLE_CLAUSE);
            let task = cx.spawn_in(window, async move |weak, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        service.prepare_local_ask_context(&base_prompt, sample, Some(&query))
                    })
                    .await;
                let _ = weak.update_in(cx, |this, window, cx| {
                    if this.session.read(cx).service_generation != service_gen {
                        return;
                    }
                    let unchanged = ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                        if st.quick_bar.model.visibility_generation != generation
                            || st.call.is_some() != live
                            || st.call.as_ref().and_then(conversation::VoiceCall::revision)
                                != revision
                        {
                            return false;
                        }
                        st.quick_bar_prepare = None;
                        st.quick_bar.model.visible
                            && st.quick_bar.attached_selection == attached_selection
                    });
                    cx.notify();
                    if !unchanged {
                        return;
                    }
                    let (draft, route, _, _) = this.resolve_quick_bar_submission(cx);
                    if draft != live_prompt || route != "local" {
                        return;
                    }
                    match result {
                        Ok(context) => {
                            let call = this.shell_overlay_state(cx).and_then(|st| st.call.as_ref());
                            let context =
                                if let Some(call) = call.filter(|_| window.is_window_active()) {
                                    let screen = call.screen.borrow();
                                    let prior = call.last_cue.as_ref().filter(|cue| {
                                        !cue.expired(window, &this.current_destination(cx), &screen)
                                    });
                                    context.for_voice(&screen, prior.map(|cue| &cue.choice))
                                } else if live || sample {
                                    context.for_voice(&[], None)
                                } else {
                                    context
                                };
                            this.send_quick_bar_message(Some(context), window, cx);
                        }
                        Err(error) => this.set_quick_bar_status(&error.to_string(), cx),
                    }
                });
            });
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.quick_bar_prepare = Some(task));
            cx.notify();
            return true;
        }
        let _ = self.stop_quick_bar_run_if_active(cx);
        let prev_id = self.save_active_chat_draft(window, cx);
        let previous = self
            .shell_overlay_state(cx)
            .filter(|_| live)
            .and_then(|st| st.quick_bar.active_run.clone());
        let thread = if let Some(run) = &previous {
            self.resumable_voice_thread(run).then(|| run.0.clone())
        } else if attached_selection.as_deref() == Some(SAMPLE_CLAUSE) {
            self.service.workspace_open_local_draft("Voice", "")
        } else {
            let title = format!("Quick Bar · {}", quick_bar_route_label(route_id));
            self.create_isolated_thread_for_route(route_id, &title, None, cx)
        };
        let Some(new_id) = thread else {
            self.restore_chat_thread(&prev_id);
            self.set_quick_bar_status("Route paused by active privacy profile.", cx);
            return false;
        };
        let outcome = match self.service.workspace_submit_turn_with_local_context(
            &new_id,
            &base_prompt,
            local,
        ) {
            Ok(TurnSubmissionOutcome::Dispatched { run_gen, .. }) => Ok(Some(run_gen)),
            Ok(TurnSubmissionOutcome::Queued { .. }) => Ok(None),
            Ok(TurnSubmissionOutcome::AwaitingDisclosure { .. }) => {
                Err("Review cloud disclosure in Chat before sending.".to_owned())
            }
            Ok(TurnSubmissionOutcome::Rejected { reason, .. }) => Err(reason),
            Err(err) => Err(err.to_string()),
        };
        let run_gen = match outcome {
            Ok(v) => v,
            Err(status) => {
                if previous.is_none() {
                    let _ = self
                        .service
                        .chat_delete_thread(&new_id, DeleteThreadPolicy::default());
                }
                self.restore_chat_thread(&prev_id);
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.quick_bar.model.draft = live_prompt;
                    st.quick_bar.model.selected_route = route_id.to_owned();
                    st.quick_bar.attached_selection = attached_selection;
                    st.quick_bar_notice(status);
                });
                self.refresh_all_stores(cx);
                cx.notify();
                return false;
            }
        };
        self.restore_chat_thread(&prev_id);
        if let Some(inp) = input_opt {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
        }
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.model.draft.clear();
            if previous.is_none() {
                st.quick_bar.source = st.quick_bar.attached_selection.take().map(Into::into);
            }
            st.quick_bar.model.selected_route = route_id.to_owned();
            st.quick_bar.last_sent_thread_id = Some(new_id.clone());
            st.quick_bar.active_run = run_gen.map(|g| (new_id.clone(), g));
            st.quick_bar.active_run_service_gen = run_gen.map(|_| service_gen);
            st.quick_bar.submitted = st.call.as_ref().and_then(conversation::VoiceCall::revision);
            st.quick_bar.last_prompt = Some(base_prompt);
            st.quick_bar.transcript_scroll.scroll_to_bottom();
            st.quick_bar.last_status = run_gen.is_none().then(|| {
                Format::pick(
                    st.quick_bar.spanish(),
                    "En cola. Abre el chat para continuar.",
                    "Queued. Open in Chat to follow the request.",
                )
                .into()
            });
            st.quick_bar_poll_task = None;
        });
        if let Some(g) = run_gen {
            self.spawn_quick_bar_poll_if_running(new_id, g, service_gen, cx);
        }
        self.refresh_all_stores(cx);
        cx.notify();
        true
    }

    pub fn open_quick_bar_in_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.quick_bar_actions_allowed(cx) {
            return false;
        }
        let (live_prompt, route_id, last_sent, _) = self.resolve_quick_bar_submission(cx);
        let attached_selection = self
            .shell_overlay_state(cx)
            .and_then(|st| st.quick_bar.attached_selection.clone())
            .filter(|s| !s.trim().is_empty());
        let combined_draft = match (live_prompt.is_empty(), attached_selection.as_deref()) {
            (true, Some(sel)) => sel.to_owned(),
            (false, Some(sel)) => format!("{live_prompt}\n\n```\n{sel}\n```"),
            (_, None) => live_prompt.clone(),
        };
        let prev_id = self.save_active_chat_draft(window, cx);
        let target_tid = if !combined_draft.is_empty() {
            let title = format!("Quick Bar · {}", quick_bar_route_label(route_id));
            let Some(tid) =
                self.create_isolated_thread_for_route(route_id, &title, Some(&combined_draft), cx)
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
        if combined_draft.is_empty() && target_tid.is_some() {
            if let Some(id) = self.quick_bar_state(cx).speech_id() {
                self.service.voice_stop_playback_for(Some(&id));
            }
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.detach_quick_bar_run());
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
        self.open_chat_and_focus(tid, window, cx);
        true
    }

    fn ensure_quick_bar_input(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        ShellOverlayGlobal::bind_window_close(&self.window_id, window, cx);
        if let Some(existing) =
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| st.quick_bar.input.clone())
        {
            return existing;
        }
        let ent = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Search Cloak or ask a question…")
                .soft_wrap(true)
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        let (cap, _) = InputCap::cap_textarea(&ent, InputCap::PROMPT, window, cx, |_, _| {});
        cap.detach();
        let sub = cx.subscribe_in(
            &ent,
            window,
            |this, state, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus
                    if !this.is_quick_bar_open(cx) && this.on_local_voice_page(cx) =>
                {
                    this.toggle_quick_bar(window, cx);
                    this.select_quick_bar_route("local", cx);
                }
                InputEvent::Change => {
                    let val = state.read(cx).value().to_string();
                    ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                        if st.call.is_none() && st.quick_bar.model.draft != val {
                            st.quick_bar_prepare = None;
                            st.quick_bar.last_status = None;
                            st.quick_bar.model.draft = val;
                        }
                    });
                    cx.notify();
                }
                InputEvent::PressEnter { secondary, shift } if !secondary && !shift => {
                    // Return opens a local match. Only the explicit Ask action sends search text.
                    if this
                        .shell_overlay_state(cx)
                        .is_some_and(|st| st.quick_bar.searching())
                        && !this.on_local_voice_page(cx)
                        && !this.voice_call(cx)
                    {
                        if let Some(hit) = search_pages(&state.read(cx).value()).first() {
                            this.open_quick_result(hit, window, cx);
                        }
                    } else {
                        this.submit_quick_bar_send(window, cx);
                    }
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
        let ctx = CommandWheelContext {
            profile: from_core_profile(profile),
            offline_session_enforced: offline,
            local_ready: self.service.workspace_chat_route_status().1,
            connected_apps_count: usize::from(!sess.apps_paused && host.door_port > 0),
            apps_paused: sess.apps_paused,
            pending_proposals_count: self.inbox.read(cx).pending_count(),
            balance_summary: None,
            platform: WheelPlatform::current(),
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
        let m = keystroke.modifiers;
        match key.as_str() {
            "escape" => self.dismiss_command_wheel(window, cx),
            "backspace" | "delete" => match hit {
                WheelHit::Ring2(sec, _) => self.lock_wheel_sector(sec, true, cx),
                _ if active.is_some() => {
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        st.wheel.reset_selection();
                        st.wheel.keyboard_driven = true;
                    });
                    cx.notify();
                }
                _ => self.dismiss_command_wheel(window, cx),
            },
            _ if m.alt || m.control || m.platform => {}
            "enter" | "return" | "space" | " " => match hit.active_sector().or(active) {
                Some(sec) => self.activate_wheel_item(sec, hit.ring2_slice_index(), window, cx),
                None => self.dismiss_command_wheel(window, cx),
            },
            "tab" => self.step_wheel_sector_keyboard(if m.shift { -1 } else { 1 }, cx),
            "right" | "arrowright" => self.step_wheel_sector_keyboard(1, cx),
            "left" | "arrowleft" => self.step_wheel_sector_keyboard(-1, cx),
            "down" | "arrowdown" => self.step_wheel_ring2_keyboard(1, cx),
            "up" | "arrowup" => self.step_wheel_ring2_keyboard(-1, cx),
            _ if key.chars().count() == 1 => {
                let ch = key.chars().next().expect("single char");
                if let Some(sec) = WheelSector::from_mnemonic(ch) {
                    self.lock_wheel_sector(sec, true, cx);
                } else if let Some(n) = ch.to_digit(10).map(|d| d as usize) {
                    if let Some(sec) = active {
                        if (1..=5).contains(&n) {
                            self.activate_wheel_item(sec, Some(n - 1), window, cx);
                        }
                    } else if (1..=WheelSector::ALL.len()).contains(&n) {
                        self.lock_wheel_sector(WheelSector::ALL[n - 1], true, cx);
                    }
                }
            }
            _ => {}
        }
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
                WheelHit::Ring2(cur, idx) if cur == sector => WheelHit::Ring2(
                    sector,
                    (idx as isize + delta).rem_euclid(count as isize) as usize,
                ),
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
        let item = self.shell_overlay_state(cx).and_then(|st| match index {
            Some(idx) => st.wheel.snapshot.item(sector, idx),
            None => st
                .wheel
                .snapshot
                .find_item(&st.wheel.snapshot.sector_state(sector)?.primary_action_id),
        });
        let Some(item) = item else { return };
        if !item.enabled {
            if let Some(idx) = index {
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.wheel.locked_sector = Some(sector);
                    st.wheel.hit = WheelHit::Ring2(sector, idx);
                });
            }
            cx.notify();
            return;
        }
        let cmd = item.command.clone();
        self.dismiss_command_wheel(window, cx);
        let _ = self.dispatch_shell_command(cmd, window, cx);
    }

    fn handle_wheel_pointer_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let changed = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let Some(next) = st.pointer_hit(pos) else {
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
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((prev_locked, hit)) = self
            .shell_overlay_state(cx)
            .and_then(|st| st.pointer_hit(pos).map(|h| (st.wheel.locked_sector, h)))
        else {
            return self.dismiss_command_wheel(window, cx);
        };
        match hit {
            WheelHit::Center => self.dismiss_command_wheel(window, cx),
            WheelHit::Ring1(sec) if prev_locked == Some(sec) => {
                self.activate_wheel_item(sec, None, window, cx)
            }
            WheelHit::Ring1(sec) => self.lock_wheel_sector(sec, false, cx),
            WheelHit::Ring2(sec, idx) => self.activate_wheel_item(sec, Some(idx), window, cx),
        }
    }
}

fn pointer_to_wheel_offset(pos: Point<Pixels>, b: Bounds<Pixels>) -> (f64, f64) {
    let (w, h) = (
        f64::from(b.size.width).max(1.0),
        f64::from(b.size.height).max(1.0),
    );
    let scale_x = RadialCommandWheelGeometry::PANEL_DIAMETER / w;
    let scale_y = RadialCommandWheelGeometry::PANEL_DIAMETER / h;
    (
        (f64::from(pos.x) - (f64::from(b.origin.x) + w / 2.0)) * scale_x,
        (f64::from(pos.y) - (f64::from(b.origin.y) + h / 2.0)) * scale_y,
    )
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

fn wheel_point(center: Point<Pixels>, radius: f64, deg: f64) -> Point<Pixels> {
    let (x, y) = RadialCommandWheelGeometry::polar_point(radius, deg);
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
    (0..=steps)
        .map(move |i| wheel_point(center, radius, lo + (hi - lo) * (i as f64 / steps as f64)))
}

fn paint_polygon(window: &mut Window, pts: &[Point<Pixels>], fill: Hsla, stroke: Hsla) {
    for (mut b, col) in [
        (PathBuilder::fill(), fill),
        (PathBuilder::stroke(px(1.)), stroke),
    ] {
        b.add_polygon(pts, true);
        if let Ok(path) = b.build() {
            window.paint_path(path, col);
        }
    }
}

fn paint_wedge(
    window: &mut Window,
    center: Point<Pixels>,
    (inner, outer): (f64, f64),
    (start, end): (f64, f64),
    gap: f64,
    fill: Hsla,
    stroke: Hsla,
) {
    let (lo, hi) = (start.min(end) + gap / 2.0, start.max(end) - gap / 2.0);
    if hi <= lo {
        return;
    }
    let steps = ((hi - lo) / 3.0).ceil().max(4.0) as usize;
    let mut pts = Vec::with_capacity((steps + 1) * 2);
    pts.extend(arc_points(center, outer, lo, hi, steps));
    pts.extend(arc_points(center, inner, lo, hi, steps).rev());
    paint_polygon(window, &pts, fill, stroke);
}

fn paint_circle(window: &mut Window, center: Point<Pixels>, radius: f64, fill: Hsla, stroke: Hsla) {
    let pts: Vec<_> = (0..64)
        .map(|i| wheel_point(center, radius, (i as f64 / 64.0) * 360.0))
        .collect();
    paint_polygon(window, &pts, fill, stroke);
}

fn paint_dial_arc(
    window: &mut Window,
    center: Point<Pixels>,
    radius: f64,
    start: f64,
    end: f64,
    color: Hsla,
) {
    let (lo, hi) = (start.min(end), start.max(end));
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
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            dismiss(this, window, cx);
        }))
}

fn render_command_wheel_overlay(
    win: &WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let focus = ShellOverlayGlobal::focus_handle(&win.window_id, cx);
    let st = win.shell_overlay_state(cx).expect("wheel overlay state");
    let (wheel, bounds_cell) = (&st.wheel, Rc::clone(&st.wheel_canvas_bounds));
    let vp = window.viewport_size();
    let side = RadialCommandWheelGeometry::PANEL_DIAMETER
        .min((f64::from(vp.width) - 24.0).max(296.0))
        .min((f64::from(vp.height) - 48.0).max(296.0));
    let (scale, half) = (
        side / RadialCommandWheelGeometry::PANEL_DIAMETER,
        side / 2.0,
    );
    let active_sector = wheel.active_sector();
    let (hub_title, hub_sub, show_dot) = if let Some(item) = wheel.hovered_ring2_item() {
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

    let t = cx.theme();
    let (surface, elevated, border, primary, fg, muted) = (
        t.secondary,
        t.popover,
        t.border,
        t.primary,
        t.foreground,
        t.muted_foreground,
    );
    let (sel_fg, dis_fill, dis_fg) = (
        t.primary_foreground,
        t.background.opacity(0.75),
        muted.opacity(0.55),
    );
    let inner_r = (
        RadialCommandWheelGeometry::RING1_INNER_RADIUS,
        RadialCommandWheelGeometry::RING1_OUTER_RADIUS,
    );
    let outer_r = (
        RadialCommandWheelGeometry::RING2_INNER_RADIUS,
        RadialCommandWheelGeometry::RING2_OUTER_RADIUS,
    );
    let colors = |sel, dis, base| {
        if sel {
            (primary, sel_fg)
        } else if dis {
            (dis_fill, dis_fg)
        } else {
            (base, fg)
        }
    };
    let centered = || h_flex().items_center().justify_center().gap_1();
    let dot = |sz, col: Hsla| div().size(px(sz)).rounded_full().bg(col);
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
    let key_lbl = |k: String, sel: bool| {
        div()
            .text_size(key_font)
            .text_color(if sel { sel_fg } else { muted })
            .child(k)
    };

    let (mut wedges, mut labels) = (Vec::new(), Vec::new());
    if let Some(sec) = active_sector
        && let Some(items) = wheel.snapshot.sectors.get(&sec)
    {
        let slices = RadialCommandWheelGeometry::ring2_slice_angles(sec, items.len());
        let r2_mid = (outer_r.0 + outer_r.1) / 2.0 * scale;
        let sz = ((76.0 * scale).max(52.0), (42.0 * scale).max(28.0));
        let font = px((10.5 * scale).clamp(8.5, 11.0) as f32);
        for (idx, (item, (s, e))) in items.iter().zip(slices).enumerate() {
            let off = RadialCommandWheelGeometry::polar_point(r2_mid, (s + e) / 2.0);
            let sel = wheel.hit == WheelHit::Ring2(sec, idx) && item.enabled;
            let (fill, text_col) = colors(sel, !item.enabled, elevated);
            wedges.push((outer_r, (s, e), 1.4, fill));
            let row = centered()
                .when(item.is_active, |el| {
                    el.child(dot(5.0, if sel { sel_fg } else { t.green }))
                })
                .child(
                    div()
                        .text_size(font)
                        .font_semibold()
                        .text_color(text_col)
                        .text_center()
                        .child(item.title.clone()),
                );
            labels.push(
                label_box(format!("wheel-item-{}", item.id).into(), off, sz)
                    .gap_0p5()
                    .child(row)
                    .when(wheel.keyboard_driven, |el| {
                        el.child(key_lbl((idx + 1).to_string(), sel))
                    })
                    .test_support()
                    .into_any_element(),
            );
        }
    }

    let r1_mid = (inner_r.0 + inner_r.1) / 2.0 * scale;
    let sec_sz = ((68.0 * scale).max(46.0), (36.0 * scale).max(24.0));
    let r1_font = px((11.0 * scale).clamp(8.5, 11.5) as f32);
    for sec in WheelSector::ALL {
        let off = RadialCommandWheelGeometry::polar_point(r1_mid, sec.center_degrees());
        let sel = active_sector == Some(sec);
        let meta = wheel.snapshot.sector_state(sec);
        let (hidden, count, tint) = (
            meta.is_some_and(|m| m.is_hidden_in_sidebar),
            meta.map_or(0, |m| m.badge_count),
            meta.map_or(WheelTint::None, |m| m.badge_tint),
        );
        let (fill, text_col) = colors(sel, hidden, surface);
        wedges.push((inner_r, sec.ring1_range_degrees(), 1.8, fill));
        let dot_col = if sel { sel_fg } else { tint_hsla(tint, cx) };
        let row = centered()
            .child(
                div()
                    .text_size(r1_font)
                    .font_semibold()
                    .text_color(text_col)
                    .child(sec.title()),
            )
            .when(count > 0, |el| {
                let txt = if count > 9 {
                    "9+".to_owned()
                } else {
                    count.to_string()
                };
                el.child(
                    div()
                        .text_size(key_font)
                        .font_semibold()
                        .text_color(if sel { primary } else { sel_fg })
                        .px_1()
                        .rounded_full()
                        .bg(dot_col)
                        .child(txt),
                )
            })
            .when(count == 0 && tint != WheelTint::None, |el| {
                el.child(dot(5.5, dot_col))
            });
        labels.push(
            label_box(format!("wheel-sector-{}", sec.slug()).into(), off, sec_sz)
                .child(row)
                .when(wheel.keyboard_driven, |el| {
                    el.child(key_lbl(
                        sec.mnemonic().to_ascii_uppercase().to_string(),
                        sel,
                    ))
                })
                .test_support()
                .into_any_element(),
        );
    }

    let wheel_canvas = canvas(
        move |b, _, _| {
            bounds_cell.set(Some(b));
            b
        },
        move |b, _, window, _| {
            let center = b.center();
            let s = f64::from(b.size.width).min(f64::from(b.size.height))
                / RadialCommandWheelGeometry::PANEL_DIAMETER;
            for &((i, o), ang, gap, fill) in &wedges {
                paint_wedge(window, center, (i * s, o * s), ang, gap, fill, border);
            }
            paint_circle(
                window,
                center,
                RadialCommandWheelGeometry::HUB_RADIUS * s,
                elevated,
                border,
            );
            if let Some(sec) = active_sector {
                let (st_deg, en_deg) = sec.ring1_range_degrees();
                paint_dial_arc(
                    window,
                    center,
                    (RadialCommandWheelGeometry::HUB_RADIUS - 2.0) * s,
                    st_deg + 6.0,
                    en_deg - 6.0,
                    primary,
                );
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();

    let hub_sz = RadialCommandWheelGeometry::HUB_RADIUS * scale * 2.;
    let hub_el = label_box("wheel-hub".into(), (0., 0.), (hub_sz, hub_sz))
        .rounded_full()
        .px_2()
        .gap_0p5()
        .child(
            centered()
                .when(
                    show_dot && wheel.snapshot.hub_tint != WheelTint::None,
                    |el| el.child(dot(6.5, tint_hsla(wheel.snapshot.hub_tint, cx))),
                )
                .child(
                    div()
                        .id("wheel-hub-title")
                        .text_size(px((12.0 * scale).clamp(9.0, 12.0) as f32))
                        .font_semibold()
                        .text_color(fg)
                        .text_center()
                        .child(hub_title)
                        .test_support(),
                ),
        )
        .when(!hub_sub.is_empty(), |el| {
            el.child(
                div()
                    .id("wheel-hub-subtitle")
                    .text_size(px((9.5 * scale).clamp(8.0, 10.0) as f32))
                    .text_color(muted)
                    .text_center()
                    .child(hub_sub)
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
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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

    let hotkey = crate::spheres::settings::shortcut_display_for(
        &win.window_id,
        &win.service.db_path(),
        "command_wheel",
        cx,
    );
    overlay_backdrop(
        v_flex()
            .id("command-wheel-backdrop")
            .key_context(COMMAND_WHEEL_KEY_CONTEXT),
        &focus,
        0.36,
        WorkspaceWindow::dismiss_command_wheel,
        cx,
    )
    .items_center()
    .justify_center()
    .gap_2()
    .on_action(cx.listener(|this, _: &WheelTabNext, _, cx| this.step_wheel_sector_keyboard(1, cx)))
    .on_action(cx.listener(|this, _: &WheelTabPrev, _, cx| this.step_wheel_sector_keyboard(-1, cx)))
    .child(stage)
    .child(
        div()
            .max_w_full()
            .mx_2()
            .px_2p5()
            .py_1()
            .rounded_full()
            .bg(elevated)
            .border_1()
            .border_color(border)
            .text_xs()
            .text_color(muted)
            .text_center()
            .child(format!(
                "{hotkey} · A/L/C/P/W/R · 1–6 · ↑↓←→ · Backspace · Enter · Esc"
            )),
    )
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
