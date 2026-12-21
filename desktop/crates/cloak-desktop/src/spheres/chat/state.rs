//! Window-scoped Chat & Agent UI entity state (`window.use_keyed_state`),
//! holding GPUI Kit `MessageScrollerState`, `DiffState`, search/rename/steer inputs,
//! per-thread scroll offsets, generation tokens, and dev-only `BreakUiMode`.

use super::project_rail::ProjectRailEntry;
use super::saved_work::SavedWork;
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::voice::VoiceDomainSnapshot;
use cloak_desktop_service::domains::workspace_agent::{
    WorkTraceStepKind, WorkTraceSummary, WorkTraceVerdict, format_step_duration_ms,
};
use cloak_desktop_service::{
    AgentRunState, ConversationThread, DesktopService, WorkspaceAgentSnapshot, WorkspaceMessage,
};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{
    BrandMark, Btn, Format, InputCap, LucideIcon, NoticeTone, StatusPill, ThemeTokens, UiSurface,
    WindowStore, a11y_id_from_element_id,
};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{DiffFile, DiffMode, DiffState},
    h_flex,
    input::{InputState, TextareaState},
    message_scroller::MessageScrollerState,
    text::{SelectionFormat, TextView},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

/// Per-window persisted Chat UI flags surviving sphere unmount/remount (`Chat -> Work -> Chat`)
/// and evicted automatically when the window closes.
#[derive(Debug, Clone, Copy)]
struct ChatSidebarPref {
    open: bool,
    project_rail_open: bool,
    narrow_preview_320: bool,
    model_importing: bool,
    model_import_gen: u64,
    model_import_svc_gen: u64,
}

impl Default for ChatSidebarPref {
    fn default() -> Self {
        Self {
            open: true,
            project_rail_open: true,
            narrow_preview_320: false,
            model_importing: false,
            model_import_gen: 0,
            model_import_svc_gen: 0,
        }
    }
}

cloak_ui_kit::impl_window_store_global!(tuple ChatSidebarPrefGlobal, ChatSidebarPref);

fn pref_mut<'a>(window_id: &str, window: &mut Window, cx: &'a mut App) -> &'a mut ChatSidebarPref {
    WindowStore::ensure_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    cx.default_global::<ChatSidebarPrefGlobal>()
        .0
        .entry_mut(window_id)
}

pub(crate) fn load_sidebar_open(window_id: &str, window: &mut Window, cx: &mut App) -> bool {
    WindowStore::ensure_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    cx.try_global::<ChatSidebarPrefGlobal>()
        .is_none_or(|g| g.0.read_for(window_id).open)
}

pub(crate) fn set_sidebar_open(window_id: &str, open: bool, window: &mut Window, cx: &mut App) {
    pref_mut(window_id, window, cx).open = open;
}

pub(crate) fn load_project_rail_open(window_id: &str, window: &mut Window, cx: &mut App) -> bool {
    WindowStore::ensure_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    cx.try_global::<ChatSidebarPrefGlobal>()
        .is_none_or(|g| g.0.read_for(window_id).project_rail_open)
}

pub(crate) fn set_project_rail_open(
    window_id: &str,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) {
    pref_mut(window_id, window, cx).project_rail_open = open;
}

pub(crate) fn is_chat_narrow_320(window_id: &str, cx: &App) -> bool {
    cloak_ui_kit::SHOW_BREAK_UI
        && cx
            .try_global::<ChatSidebarPrefGlobal>()
            .is_some_and(|g| g.0.read_for(window_id).narrow_preview_320)
}

pub(crate) fn toggle_chat_narrow_320(window_id: &str, window: &mut Window, cx: &mut App) {
    if cloak_ui_kit::SHOW_BREAK_UI {
        let entry = pref_mut(window_id, window, cx);
        entry.narrow_preview_320 = !entry.narrow_preview_320;
    }
}

pub(crate) fn is_chat_model_importing(
    window_id: &str,
    locked: bool,
    svc_gen: u64,
    cx: &App,
) -> bool {
    !locked
        && cx.try_global::<ChatSidebarPrefGlobal>().is_some_and(|g| {
            let p = g.0.read_for(window_id);
            p.model_importing && p.model_import_svc_gen == svc_gen
        })
}

pub(crate) fn begin_chat_model_import(
    window_id: &str,
    svc_gen: u64,
    window: &mut Window,
    cx: &mut App,
) -> Option<u64> {
    let entry = pref_mut(window_id, window, cx);
    if entry.model_importing && entry.model_import_svc_gen == svc_gen {
        return None;
    }
    entry.model_import_gen = entry.model_import_gen.saturating_add(1).max(1);
    entry.model_import_svc_gen = svc_gen;
    entry.model_importing = true;
    Some(entry.model_import_gen)
}

pub(crate) fn finish_chat_model_import(window_id: &str, import_gen: u64, cx: &mut App) {
    if !cx.has_global::<ChatSidebarPrefGlobal>() {
        return;
    }
    cx.update_global::<ChatSidebarPrefGlobal, _>(|g, _| {
        if let Some(entry) = g.0.windows.get_mut(window_id)
            && entry.model_import_gen == import_gen
        {
            entry.model_importing = false;
        }
    });
}

/// Reusable small muted helper label across Chat submodules.
pub(crate) fn muted_xs(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Reusable active/inactive `xsmall` toggle button across Chat submodules.
pub(crate) fn toggle_xsmall_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Button {
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    let btn = Button::new(el_id)
        .xsmall()
        .label(label)
        .when_some(a11y_id, |b, aid| b.accessibility_id(aid));
    if active { btn.primary() } else { btn.ghost() }
}

/// Standard bordered background inset box reused across Chat cards and panels.
pub(crate) fn inset_box(cx: &App) -> Div {
    let tokens = ThemeTokens::of(cx);
    v_flex()
        .w_full()
        .min_w_0()
        .p_2()
        .gap_1()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .bg(tokens.canvas)
        .border_1()
        .border_color(tokens.border_subtle)
}

/// Shared running-activity copy for Chat and Pop-out surfaces.
pub(crate) fn chat_activity_label(state: &AgentRunState, applying: &str) -> Option<String> {
    match state {
        AgentRunState::Running { activity, .. } => Some(activity.clone()),
        AgentRunState::Preparing => Some("Preparing model and permissions".into()),
        AgentRunState::Applying => Some(applying.into()),
        AgentRunState::Stopping => Some("Stopping cleanly...".into()),
        _ => None,
    }
}

/// Shared running-activity pill bar rendered by both main Chat and Pop-out windows.
pub(crate) fn render_running_activity_bar(
    id: impl Into<ElementId>,
    activity: String,
    cx: &App,
) -> Stateful<Div> {
    let tokens = ThemeTokens::of(cx);
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1p5()
        .gap_2()
        .items_center()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .bg(tokens.card_surface)
        .border_1()
        .border_color(rgb(NoticeTone::InfoBlue.border_hex(tokens.dark)))
        .child(StatusPill::dot(NoticeTone::InfoBlue, 6.0, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_medium()
                .text_color(tokens.fg)
                .child(activity),
        )
}

pub(crate) type LinkHoverCallback =
    Arc<dyn Fn(Option<&SharedString>, &mut Window, &mut App) + Send + Sync>;

pub(crate) fn render_message_text(
    prefix: &str,
    mid: u64,
    is_user: bool,
    content: SharedString,
    on_link_hover: Option<LinkHoverCallback>,
    cx: &App,
) -> AnyElement {
    if is_user {
        let mut tv = TextView::markdown(format!("{prefix}-msg-md-{mid}"), content)
            .w_full()
            .min_w_0()
            .selectable(true)
            .selection_format(SelectionFormat::SourceAcrossStyles);
        if let Some(cb) = on_link_hover {
            tv = tv.on_link_hover(move |href, window, cx| cb(href, window, cx));
        }
        tv.into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(
                SelectableText::new(format!("{prefix}-msg-selectable-{mid}"), content)
                    .document_order(mid),
            )
            .into_any_element()
    }
}

/// Renders the collapsible `Worked for 31s >` trace above an assistant message body (shared
/// between Main Chat and Pop-out windows).
pub(crate) fn render_work_trace_section(
    prefix: &str,
    mid: u64,
    trace: &WorkTraceSummary,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let chevron = if expanded {
        LucideIcon::ChevronDown
    } else {
        LucideIcon::ChevronRight
    };
    let step_count = Format::plural(trace.steps.len(), "step", "steps");
    let toggle_id = format!("{prefix}-work-trace-toggle-{mid}");
    let trigger = Button::new(toggle_id.clone())
        .xsmall()
        .ghost()
        .accessibility_id(toggle_id)
        .accessibility_label(format!("{}, {step_count}", trace.header_label()))
        .on_click(on_toggle)
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(BrandMark::icon(chevron, 12.).text_color(cx.theme().muted_foreground))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .font_features(ThemeTokens::tabular_nums())
                        .text_color(cx.theme().muted_foreground)
                        .child(trace.header_label()),
                )
                .child(
                    UiSurface::quiet(format!("· {step_count}"), cx)
                        .font_features(ThemeTokens::tabular_nums()),
                ),
        );
    v_flex()
        .id(format!("{prefix}-work-trace-{mid}"))
        .w_full()
        .min_w_0()
        .gap_1()
        .child(h_flex().w_full().min_w_0().child(trigger))
        .when(expanded, |el| {
            el.child(
                inset_box(cx)
                    .id(format!("{prefix}-work-trace-steps-{mid}"))
                    .p_2()
                    .gap_1()
                    .children(trace.steps.iter().enumerate().map(|(ix, step)| {
                        let (icon, accent) = match step.verdict {
                            WorkTraceVerdict::Masked => {
                                (LucideIcon::ShieldCheck, cx.theme().primary)
                            }
                            WorkTraceVerdict::Staged => (LucideIcon::GitBranch, cx.theme().primary),
                            WorkTraceVerdict::Blocked => {
                                (LucideIcon::MessageSquareWarning, cx.theme().warning)
                            }
                            WorkTraceVerdict::Allowed | WorkTraceVerdict::Approved => {
                                let k_icon = match step.kind {
                                    WorkTraceStepKind::Route => LucideIcon::Shield,
                                    WorkTraceStepKind::Onefold => LucideIcon::SlidersHorizontal,
                                    WorkTraceStepKind::McpTool => LucideIcon::Plug,
                                    WorkTraceStepKind::Nanocode => LucideIcon::CircleCheck,
                                    WorkTraceStepKind::Skycloak => LucideIcon::Monitor,
                                    WorkTraceStepKind::Decode => LucideIcon::Cpu,
                                };
                                (k_icon, cx.theme().muted_foreground)
                            }
                        };
                        let dur = format_step_duration_ms(step.elapsed_ms);
                        h_flex()
                            .id(format!("{prefix}-work-trace-step-{mid}-{ix}"))
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(BrandMark::icon(icon, 12.).text_color(accent))
                                    .child(
                                        div()
                                            .px_1()
                                            .py_0p5()
                                            .rounded(px(ThemeTokens::RADIUS_INPUT))
                                            .bg(cx.theme().secondary)
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(step.kind.label()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(cx.theme().foreground)
                                            .child(step.tool_name.clone()),
                                    )
                                    .child(
                                        UiSurface::quiet(
                                            Format::middle_truncate(&step.summary, 46),
                                            cx,
                                        )
                                        .flex_1()
                                        .min_w_0(),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1p5()
                                    .when_some(dur, |r, d| {
                                        r.child(
                                            UiSurface::quiet(d, cx)
                                                .font_features(ThemeTokens::tabular_nums()),
                                        )
                                    })
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded(px(ThemeTokens::RADIUS_INPUT))
                                            .bg(cx.theme().secondary)
                                            .text_xs()
                                            .text_color(accent)
                                            .child(step.verdict.label()),
                                    )
                                    .when(step.redaction_count > 0, |r| {
                                        r.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(ThemeTokens::RADIUS_INPUT))
                                                .bg(cx.theme().secondary)
                                                .text_xs()
                                                .font_medium()
                                                .font_features(ThemeTokens::tabular_nums())
                                                .text_color(cx.theme().primary)
                                                .child(format!(
                                                    "{} scrubbed",
                                                    step.redaction_count
                                                )),
                                        )
                                    }),
                            )
                    })),
            )
        })
        .into_any_element()
}

pub(super) fn sent_files(
    thread: &ConversationThread,
    msg: &WorkspaceMessage,
    cx: &App,
) -> Option<AnyElement> {
    if msg.role != "user" {
        return None;
    }
    let files = thread.sent_attachment_names(msg.id);
    let mut lines = Vec::new();
    if !files.is_empty() {
        lines.push(format!("Attached · {}", files.join(" · ")));
    }
    if let Some(review) = thread.earlier_tool_review(msg.id) {
        lines.push(format!("Needs review · {review}"));
    }
    (!lines.is_empty()).then(|| muted_xs(lines.join("\n"), cx).w_full().into_any_element())
}

/// Shared message bubble renderer for both main Chat and Pop-out windows.
pub(crate) fn render_message_card(
    prefix: &str,
    msg: &WorkspaceMessage,
    plain_text: bool,
    header_actions: Option<AnyElement>,
    details: Option<AnyElement>,
    on_link_hover: Option<LinkHoverCallback>,
    cx: &App,
) -> AnyElement {
    let mid = msg.id;
    let is_user = msg.role == "user";
    let tokens = ThemeTokens::of(cx);
    let (sender, bg, suffix) = if is_user {
        ("You", tokens.card_surface, "")
    } else {
        (
            "Cloak",
            tokens.canvas,
            super::completion_status_suffix(msg.completion_status),
        )
    };
    let heading = div()
        .text_xs()
        .font_semibold()
        .font_features(ThemeTokens::tabular_nums())
        .text_color(tokens.muted_fg)
        .child(format!(
            "{sender} · {} · {}{suffix}",
            msg.mode.label(),
            msg.created_at
        ));
    let header: AnyElement = match header_actions {
        Some(actions) => h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2()
            .child(heading)
            .child(actions)
            .into_any_element(),
        None => heading.into_any_element(),
    };
    let content = SharedString::from(&msg.content);
    let body = if plain_text {
        div()
            .w_full()
            .min_w_0()
            .text_sm()
            .child(content)
            .into_any_element()
    } else {
        render_message_text(prefix, mid, is_user, content, on_link_hover, cx)
    };
    v_flex()
        .id(format!("{prefix}-msg-{mid}"))
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_1()
        .rounded(px(ThemeTokens::RADIUS_CARD))
        .bg(bg)
        .border_1()
        .border_color(tokens.border_subtle)
        .child(header)
        .children(details)
        .child(body)
        .when(!msg.citations.is_empty(), |card| {
            card.child(
                UiSurface::row_wrap()
                    .w_full()
                    .gap_1()
                    .children(msg.citations.iter().map(|c| {
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(ThemeTokens::RADIUS_INPUT))
                            .bg(tokens.card_surface)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .text_xs()
                            .text_color(tokens.muted_fg)
                            .child(Format::middle_truncate(c, 34))
                    })),
            )
        })
        .into_any_element()
}

/// Owned, cheaply-cloneable action context eliminating repetitive `svc/par/ui/sw` cloning
/// across Chat submodules.
#[derive(Clone)]
pub(crate) struct ChatCtx {
    pub service: DesktopService,
    pub parent: Entity<WorkspaceWindow>,
    pub ui: Entity<ChatUiState>,
    pub saved_work: Entity<SavedWork>,
}

impl ChatCtx {
    pub fn notify(&self, cx: &mut App) {
        self.parent.update(cx, |_, cx| cx.notify());
    }

    pub fn toast(&self, msg: impl Into<String>, cx: &mut App) {
        let msg = msg.into();
        self.ui.update(cx, |u, cx| {
            u.bump_gen_and_toast(msg);
            cx.notify();
        });
        self.notify(cx);
    }

    pub fn toast_result<T, E: std::fmt::Display>(
        &self,
        res: Result<T, E>,
        ok_msg: Option<&str>,
        cx: &mut App,
    ) {
        match res {
            Ok(_) => {
                if let Some(msg) = ok_msg {
                    self.toast(msg, cx);
                } else {
                    self.notify(cx);
                }
            }
            Err(err) => self.toast(err.to_string(), cx),
        }
    }

    pub fn navigate(&self, dest: CloakDestination, window: &mut Window, cx: &mut App) {
        self.parent.update(cx, |ws, cx| {
            let _ = ws.navigate_destination(dest, window, cx);
        });
    }

    pub fn switch_thread(&self, next_id: String, window: &mut Window, cx: &mut App) {
        self.ui.update(cx, |u, cx| {
            u.on_thread_changed(next_id.clone(), &self.service, window, cx);
            cx.notify();
        });
        self.parent
            .update(cx, |ws, cx| ws.bind_chat_thread(&next_id, window, cx));
        self.notify(cx);
    }

    pub fn pick_route(
        &self,
        route_id: &str,
        model_id: &str,
        model_name: &str,
        is_cloud: bool,
        cx: &mut App,
    ) {
        let _ = self.service.workspace_request_route_change_with_id(
            route_id,
            Some(model_id),
            model_name,
            is_cloud,
        );
        self.ui.update(cx, |u, cx| {
            u.picker_open = false;
            cx.notify();
        });
        self.notify(cx);
    }

    pub fn act(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        f: impl Fn(&ChatCtx, &mut Window, &mut App) + 'static,
    ) -> Button {
        let ctx = self.clone();
        Btn::act(id, label, kind, move |_, w, cx| f(&ctx, w, cx))
    }

    pub fn btn(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        disabled: bool,
        f: impl Fn(&ChatCtx, &mut Window, &mut App) + 'static,
    ) -> Button {
        let ctx = self.clone();
        Btn::of(id, label, kind, disabled, move |_, w, cx| f(&ctx, w, cx))
    }

    pub fn nav_btn(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        dest: CloakDestination,
    ) -> Button {
        self.act(id, label, Btn::Ghost, move |ctx, w, cx| {
            ctx.navigate(dest.clone(), w, cx);
        })
    }

    /// Runs background work while validating lock state and `service_generation` before
    /// committing any UI state or toast on the foreground thread.
    pub fn spawn_guarded<T: Send + 'static>(
        &self,
        window: &mut Window,
        cx: &mut App,
        work: impl FnOnce() -> T + Send + 'static,
        on_ready: impl FnOnce(T, bool, &ChatCtx, &mut Window, &mut App) + 'static,
    ) {
        let captured_svc_gen = self.service.snapshot().ok().map(|s| s.service_generation);
        let ctx = self.clone();
        let bg = cx.background_executor().spawn(async move { work() });
        window
            .spawn(cx, async move |cx| {
                let res = bg.await;
                let _ = cx.update(|window, cx| {
                    let service_valid = ctx
                        .service
                        .snapshot()
                        .is_ok_and(|s| !s.locked && Some(s.service_generation) == captured_svc_gen);
                    let ui_valid = !ctx.parent.read(cx).session.read(cx).locked;
                    on_ready(res, service_valid && ui_valid, &ctx, window, cx);
                });
            })
            .detach();
    }

    /// Prompts for a local path (folder or file) and invokes `on_pick` only if the session
    /// remains unlocked, non-BreakUI, and at the same `service_generation`.
    pub fn prompt_path(
        &self,
        options: PathPromptOptions,
        window: &mut Window,
        cx: &mut App,
        on_pick: impl FnOnce(PathBuf, &ChatCtx, &mut Window, &mut App) + 'static,
    ) {
        let par = self.parent.read(cx);
        if par.session.read(cx).locked || par.is_any_break_ui_active(cx) {
            return;
        }
        let captured_svc_gen = self.service.snapshot().ok().map(|s| s.service_generation);
        let receiver = cx.prompt_for_paths(options);
        let ctx = self.clone();
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(mut paths))) = receiver.await else {
                    return;
                };
                let Some(path) = paths.pop() else {
                    return;
                };
                let _ = cx.update(|window, cx| {
                    let par = ctx.parent.read(cx);
                    let valid = !par.session.read(cx).locked
                        && !par.is_any_break_ui_active(cx)
                        && ctx.service.snapshot().is_ok_and(|s| {
                            !s.locked && Some(s.service_generation) == captured_svc_gen
                        });
                    if valid {
                        on_pick(path, &ctx, window, cx);
                    }
                });
            })
            .detach();
    }

    pub fn prompt_path_into_input(
        &self,
        options: PathPromptOptions,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.prompt_path(options, window, cx, move |path, ctx, w, cx| {
            input.update(cx, |s, cx| {
                s.set_value(path.to_string_lossy().into_owned(), w, cx);
            });
            ctx.notify(cx);
        });
    }
}

/// Shared immutable rendering context passed across Chat submodules (avoids long argument lists).
pub(crate) struct ChatViewCtx<'a> {
    pub ws: &'a WorkspaceAgentSnapshot,
    pub voice: &'a VoiceDomainSnapshot,
    pub sess: &'a AppSession,
    pub ui: &'a Entity<ChatUiState>,
    pub chat_input: &'a Entity<TextareaState>,
    pub saved_work: &'a Entity<SavedWork>,
    pub service: &'a DesktopService,
    pub parent: &'a Entity<WorkspaceWindow>,
}

impl ChatViewCtx<'_> {
    pub fn ctx(&self) -> ChatCtx {
        ChatCtx {
            service: self.service.clone(),
            parent: self.parent.clone(),
            ui: self.ui.clone(),
            saved_work: self.saved_work.clone(),
        }
    }
}

/// Mutually exclusive drawer panes in narrow/compact Chat mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompactPane {
    Threads,
    Project,
    Details,
    Controls,
}

/// Active tab inside the collapsible `Chat -> Details` drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailsTab {
    #[default]
    Summary,
    Preferences,
    ToolsAndCloud,
    StorageAndGuest,
}

impl DetailsTab {
    pub const ALL: &'static [Self] = &[
        Self::Summary,
        Self::Preferences,
        Self::ToolsAndCloud,
        Self::StorageAndGuest,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Summary => "chat-details-tab-summary",
            Self::Preferences => "chat-details-tab-prefs",
            Self::ToolsAndCloud => "chat-details-tab-tools",
            Self::StorageAndGuest => "chat-details-tab-storage",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::Preferences => "Preferences",
            Self::ToolsAndCloud => "Tools & Cloud",
            Self::StorageAndGuest => "Storage & Guest",
        }
    }
}

/// Following the latest message and reading at a fixed offset are distinct positions.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum TranscriptPosition {
    #[default]
    Latest,
    Reading {
        message_id: Option<u64>,
        top: ListOffset,
    },
}

/// Keep only IDs for restoring a reading position after compaction or a window change.
/// The 10k preview has stable virtual indices and needs no materialized messages.
pub(super) struct TranscriptScroller {
    pub state: Entity<MessageScrollerState>,
    message_ids: Vec<u64>,
    tail_size: Option<(usize, bool)>,
}

impl TranscriptScroller {
    pub fn new(cx: &mut App) -> Self {
        Self {
            state: cx.new(|cx| MessageScrollerState::new(0, cx)),
            message_ids: Vec::new(),
            tail_size: None,
        }
    }

    pub fn position(&self, cx: &App) -> TranscriptPosition {
        let sc = self.state.read(cx);
        if sc.is_following_tail() {
            return TranscriptPosition::Latest;
        }
        let top = sc.logical_scroll_top();
        TranscriptPosition::Reading {
            message_id: self.message_ids.get(top.item_ix).copied(),
            top,
        }
    }

    pub fn sync(
        &mut self,
        messages: &[WorkspaceMessage],
        count: usize,
        restore: Option<TranscriptPosition>,
        cx: &mut App,
    ) {
        let prev = self.state.read(cx).item_count();
        let position = restore.unwrap_or_else(|| self.position(cx));
        let moved = match position {
            TranscriptPosition::Reading {
                message_id: Some(id),
                top,
            } => messages.get(top.item_ix).map(|m| m.id) != Some(id),
            _ => false,
        };
        let tail_size = messages.last().map(|m| (m.content.len(), m.streaming));
        let resized = self.tail_size != tail_size;
        self.tail_size = tail_size;

        // Append and remeasure preserve GPUI's follow mode and pixel anchor. Reset
        // only for a new position or a changed history, since reset resumes following.
        let previous_tail = messages.get(..prev).and_then(|rows| rows.last());
        let replaced = self.message_ids.last().copied() != previous_tail.map(|m| m.id);
        if restore.is_some() || moved || count < prev || replaced {
            self.message_ids.clear();
            self.message_ids.extend(messages.iter().map(|m| m.id));
            self.state.update(cx, |sc, cx| {
                sc.reset(count, cx);
                if let TranscriptPosition::Reading { message_id, top } = position {
                    let offset = match message_id {
                        Some(id) if moved => self
                            .message_ids
                            .iter()
                            .position(|&mid| mid == id)
                            .map(|item_ix| ListOffset { item_ix, ..top })
                            .unwrap_or_default(),
                        _ => top,
                    };
                    sc.scroll_to_offset(offset, cx);
                }
            });
        } else if count > prev {
            self.message_ids
                .extend(messages.iter().skip(prev).map(|m| m.id));
            self.state.update(cx, |sc, cx| sc.append(count - prev, cx));
        } else if resized && count > 0 {
            self.state
                .update(cx, |sc, cx| sc.remeasure_items(count - 1..count, cx));
        }
    }
}

/// Window-local interactive state for the unified Chat & Agent sphere.
/// Created via `window.use_keyed_state`, so dropping the window releases 100% of entities.
pub(crate) struct ChatUiState {
    pub(super) scroller: TranscriptScroller,
    scroller_thread_key: String,
    saved_scroll_tops: BTreeMap<String, TranscriptPosition>,

    pub diff_state: Entity<DiffState>,
    pub diff_cache_key: Option<(String, String)>,
    pub diff_mode: DiffMode,
    pub diff_soft_wrap: bool,
    pub show_exact_diff: bool,
    pub before_after_path: Option<String>,

    pub search_input: Entity<InputState>,
    pub search_cache_query: String,
    pub search_cache_revision: u64,
    pub search_cache_live_draft: String,
    pub search_cache_active_thread_id: String,
    pub search_cache_active_popped_out: bool,
    pub search_cache_matched_ids: Option<BTreeSet<String>>,
    pub search_cache_gen: u64,
    pub rename_input: Entity<InputState>,
    pub renaming_thread_id: Option<String>,
    pub folder_input: Entity<InputState>,
    pub folder_picker_open: bool,
    pub excerpt_input: Entity<InputState>,
    pub model_import_input: Entity<InputState>,
    pub boundless_cap_input: Entity<InputState>,

    pub sidebar_open: bool,
    pub project_rail_open: bool,
    pub details_open: bool,
    pub compact_controls_open: bool,
    pub details_tab: DetailsTab,
    pub picker_open: bool,
    pub picker_group: String,
    pub show_prefs_strip: bool,
    pub show_model_import: bool,
    pub model_import_gen: u64,
    pub model_import_session_sub: Option<Subscription>,

    pub project_rail_key: Option<(String, u64, PathBuf)>,
    pub project_rail_scan_gen: u64,
    pub project_rail_entries: Vec<ProjectRailEntry>,
    pub project_rail_truncated: bool,
    pub project_rail_scanning: bool,
    pub project_rail_error: Option<String>,
    pub expanded_work_traces: BTreeSet<(String, u64)>,

    pub ui_generation: u64,
    pub last_service_generation: u64,
    pub status_toast: Option<(u64, String)>,
    pub active_draft_thread_id: String,
    pub dictation_generation: Option<u64>,
    pub last_synced_dictated_draft: String,
    pub last_playback_error: Option<String>,
    pub hovered_link: Option<SharedString>,
}

impl ChatUiState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = TranscriptScroller::new(cx);
        let diff_state = cx.new(|cx| DiffState::new(Vec::new(), cx));
        let mut input = |ph, cap| cx.new(|cx| InputCap::capped_input(window, cx, ph, cap));
        Self {
            scroller,
            scroller_thread_key: String::new(),
            saved_scroll_tops: BTreeMap::new(),
            diff_state,
            diff_cache_key: None,
            diff_mode: DiffMode::Unified,
            diff_soft_wrap: true,
            show_exact_diff: false,
            before_after_path: None,
            search_input: input("Search conversations...", InputCap::NAME),
            search_cache_query: String::new(),
            search_cache_revision: 0,
            search_cache_live_draft: String::new(),
            search_cache_active_thread_id: String::new(),
            search_cache_active_popped_out: false,
            search_cache_matched_ids: None,
            search_cache_gen: 0,
            rename_input: input("Rename conversation...", InputCap::NAME),
            renaming_thread_id: None,
            folder_input: input("Choose a project folder…", InputCap::PATH),
            folder_picker_open: false,
            excerpt_input: input("Optional reviewed excerpt for the new chat...", 8_192),
            model_import_input: input("Choose a .gguf model file or MLX folder…", InputCap::PATH),
            boundless_cap_input: input("Custom 1h USD (e.g. 15.00)", 32),
            sidebar_open: true,
            project_rail_open: true,
            details_open: false,
            compact_controls_open: false,
            details_tab: DetailsTab::Summary,
            picker_open: false,
            picker_group: "Local".into(),
            show_prefs_strip: true,
            show_model_import: false,
            model_import_gen: 0,
            model_import_session_sub: None,
            project_rail_key: None,
            project_rail_scan_gen: 0,
            project_rail_entries: Vec::new(),
            project_rail_truncated: false,
            project_rail_scanning: false,
            project_rail_error: None,
            expanded_work_traces: BTreeSet::new(),
            ui_generation: 1,
            last_service_generation: 0,
            status_toast: None,
            active_draft_thread_id: String::new(),
            dictation_generation: None,
            last_synced_dictated_draft: String::new(),
            last_playback_error: None,
            hovered_link: None,
        }
    }

    pub fn on_thread_changed(
        &mut self,
        next_id: String,
        svc: &DesktopService,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_draft_thread_id != next_id {
            if self.dictation_generation.take().is_some() {
                let _ = svc.voice_stop_dictation();
            }
            self.last_synced_dictated_draft.clear();
            self.excerpt_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.folder_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.folder_picker_open = false;
            self.renaming_thread_id = None;
            self.before_after_path = None;
            self.hovered_link = None;
            self.active_draft_thread_id = next_id;
        }
    }

    pub fn reset_for_lock(
        &mut self,
        svc: &DesktopService,
        find_input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dictation_generation.take().is_some() {
            let _ = svc.voice_stop_dictation();
        }
        self.last_synced_dictated_draft.clear();
        self.last_playback_error = None;
        self.hovered_link = None;
        self.search_cache_query.clear();
        self.search_cache_live_draft.clear();
        self.search_cache_active_thread_id.clear();
        self.search_cache_active_popped_out = false;
        self.search_cache_matched_ids = None;
        self.search_cache_gen = self.search_cache_gen.saturating_add(1);
        self.saved_scroll_tops.clear();
        self.scroller_thread_key.clear();
        self.show_exact_diff = false;
        self.before_after_path = None;
        self.renaming_thread_id = None;
        self.folder_picker_open = false;
        self.compact_controls_open = false;
        self.picker_open = false;
        self.show_model_import = false;
        self.model_import_gen = 0;
        self.model_import_session_sub = None;
        self.project_rail_key = None;
        self.project_rail_scan_gen = self.project_rail_scan_gen.saturating_add(1);
        self.project_rail_entries.clear();
        self.project_rail_truncated = false;
        self.project_rail_scanning = false;
        self.project_rail_error = None;
        self.expanded_work_traces.clear();
        self.status_toast = None;
        self.diff_cache_key = None;
        self.diff_state
            .update(cx, |d, cx| d.set_files(Vec::<DiffFile>::new(), cx));
        for inp in [
            &self.search_input,
            &self.rename_input,
            &self.folder_input,
            &self.excerpt_input,
            &self.model_import_input,
            &self.boundless_cap_input,
            find_input,
        ] {
            inp.update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

    pub fn bump_gen_and_toast(&mut self, msg: impl Into<String>) -> u64 {
        self.ui_generation = self.ui_generation.saturating_add(1);
        let next_gen = self.ui_generation;
        self.status_toast = Some((next_gen, msg.into()));
        next_gen
    }

    pub fn toggle_compact_pane(&mut self, pane: CompactPane, cx: &mut Context<Self>) {
        let next = match pane {
            CompactPane::Threads => !self.sidebar_open,
            CompactPane::Project => !self.project_rail_open,
            CompactPane::Details => !self.details_open,
            CompactPane::Controls => !self.compact_controls_open,
        };
        self.sidebar_open = pane == CompactPane::Threads && next;
        self.project_rail_open = pane == CompactPane::Project && next;
        self.details_open = pane == CompactPane::Details && next;
        self.compact_controls_open = pane == CompactPane::Controls && next;
        cx.notify();
    }

    pub(super) fn sync_scroller(
        &mut self,
        data: &super::ChatRenderData,
        returned: Option<TranscriptPosition>,
        cx: &mut Context<Self>,
    ) {
        let mut restore = returned;
        if self.scroller_thread_key != data.thread_key {
            if !self.scroller_thread_key.is_empty() {
                self.saved_scroll_tops.insert(
                    std::mem::take(&mut self.scroller_thread_key),
                    self.scroller.position(cx),
                );
            }
            self.scroller_thread_key.clone_from(&data.thread_key);
            let saved = self.saved_scroll_tops.remove(&data.thread_key);
            restore = Some(returned.or(saved).unwrap_or_default());
        }
        let messages = data
            .active_thread
            .as_deref()
            .filter(|_| !data.is_huge_virtual_10k)
            .map_or(&[][..], |t| t.messages.as_ref());
        self.scroller
            .sync(messages, data.virtual_message_count, restore, cx);
    }

    /// Returns true only when `(patch_id, candidate_digest)` differs from the cached `DiffState`.
    pub fn needs_diff_sync(&self, patch_id: &str, digest: &str) -> bool {
        self.diff_cache_key
            .as_ref()
            .is_none_or(|(pid, dig)| pid != patch_id || dig != digest)
    }

    /// Synchronizes `DiffState` ONLY when `(patch_id, candidate_digest)` changes.
    pub fn sync_diff(
        &mut self,
        patch_id: &str,
        digest: &str,
        unified_diff: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.needs_diff_sync(patch_id, digest) {
            return;
        }
        self.diff_cache_key = Some((patch_id.to_owned(), digest.to_owned()));
        let parsed = DiffFile::parse(unified_diff).unwrap_or_default();
        self.diff_state.update(cx, |ds, cx| {
            ds.set_files(parsed, cx);
        });
    }
}
