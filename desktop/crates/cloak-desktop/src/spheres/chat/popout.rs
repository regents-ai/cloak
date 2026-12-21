//! Secondary GPUI Pop-Out Chat window (`⌘⇧P / Ctrl+Shift+P` + sidebar/toolbar toggle),
//! strictly bound to a single `thread_id` with per-thread draft, scroll position, save-history
//! control, single-stream `Stop` authority, atomic frame persistence, and unconditional teardown
//! on thread delete or session lock (`PRD §4`, `0.11.5` `AppDelegate+Windows.swift` parity).

use super::saved_work::{CloseWindow, SavedWork};
use super::state::{
    LinkHoverCallback, TranscriptPosition, TranscriptScroller, chat_activity_label, muted_xs,
    render_message_card, render_running_activity_bar, render_work_trace_section,
};
use crate::state::CloakSphere;
use crate::window_frame::{
    POPOUT_WINDOW_FRAME, PersistedWindowFrame, attach_window_frame_debounced_quit,
    default_window_bounds, load_clamped_window_bounds, save_window_frame_atomic,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    AgentRunState, ConversationThread, DesktopService, EventSubscriber, WorkspaceMessage,
};
use cloak_ui_kit::{
    NoticeTone, PrivacyBadgeTone, banner, end_truncate, link_hover_bar, pick, privacy_pill,
    row_wrap, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    message_scroller::MessageScroller,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Shared command enum wired from BOTH toolbar/sidebar buttons and the `pop_out_chat` shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PopOutCommand {
    PopOutOrFocus(String),
    Dock(String),
    ToggleActive,
}

struct PopOutEntry {
    handle: AnyWindowHandle,
    window_id: WindowId,
    view: WeakEntity<PopOutChatWindow>,
    parent_window: WeakEntity<WorkspaceWindow>,
    parent_handle: AnyWindowHandle,
    pending_dock: bool,
    last_frame: Option<PersistedWindowFrame>,
    frame_data_dir: Option<PathBuf>,
    _close_sub: Subscription,
}

impl PopOutEntry {
    fn target(&self) -> (AnyWindowHandle, WeakEntity<PopOutChatWindow>) {
        (self.handle, self.view.clone())
    }

    fn save_frame(&self) {
        if let (Some(dir), Some(frame)) = (&self.frame_data_dir, &self.last_frame) {
            save_window_frame_atomic(dir, POPOUT_WINDOW_FRAME, frame);
        }
    }
}

struct PopOutLaunchSpec {
    service: DesktopService,
    thread_id: String,
    parent_window_id: String,
    parent_entity: WeakEntity<WorkspaceWindow>,
    parent_handle: AnyWindowHandle,
    initial_scroll: Option<TranscriptPosition>,
    frame_data_dir: Option<PathBuf>,
}

#[derive(Default)]
struct PopOutChatGlobal {
    entries: BTreeMap<String, PopOutEntry>,
    opening_threads: BTreeMap<String, u64>,
    next_open_seq: u64,
    lock_generation: u64,
    quitting: bool,
    main_scroll_tops: BTreeMap<String, TranscriptPosition>,
    returned_scroll_tops: BTreeMap<String, TranscriptPosition>,
}

impl Global for PopOutChatGlobal {}

impl PopOutChatGlobal {
    fn entry<'a>(thread_id: &str, cx: &'a App) -> Option<&'a PopOutEntry> {
        cx.try_global::<Self>()?.entries.get(thread_id)
    }

    fn ensure(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
            cx.on_app_quit(|cx| {
                if cx.has_global::<Self>() {
                    cx.update_global::<Self, _>(|g, _| {
                        g.quitting = true;
                        for e in g.entries.values_mut() {
                            e.pending_dock = false;
                        }
                    });
                }
                async {}
            })
            .detach();
        }
    }
}

pub(super) fn set_pending_dock(thread_id: &str, pending: bool, cx: &mut App) {
    if cx.has_global::<PopOutChatGlobal>() {
        cx.update_global::<PopOutChatGlobal, _>(|g, _| {
            if let Some(e) = g.entries.get_mut(thread_id) {
                e.pending_dock = pending;
            }
        });
    }
}

fn ensure_main_window_for_dock(service: &DesktopService, tid: &str, cx: &mut App) -> bool {
    if crate::workspace::pick_live_workspace_target(cx).is_none()
        && service.snapshot().is_ok_and(|s| !s.locked)
        && service.workspace_thread_by_id(tid).is_some()
    {
        let _ = service.workspace_select_thread(tid);
        crate::workspace::dispatch_tray_action_on_app(cloak_platform::TrayAction::OpenChat, cx);
        return true;
    }
    false
}

fn notify_parent_deferred(parent: WeakEntity<WorkspaceWindow>, cx: &mut App) {
    cx.defer(move |cx| {
        if parent.update(cx, |_, cx| cx.notify()).is_err()
            && let Some(live) = crate::workspace::any_workspace_entity(cx)
        {
            live.update(cx, |_, cx| cx.notify());
        }
    });
}

fn restore_thread(
    ws: &mut WorkspaceWindow,
    tid: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    if ws.service.workspace_agent_snapshot().active_thread_id != tid {
        ws.saved_work.update(cx, |e, cx| e.sync(window, cx));
        let _ = ws.service.workspace_select_thread(tid);
        ws.bind_chat_thread(tid, window, cx);
    }
}

/// Returns `true` when `closed_id` is a pop-out chat window closing because it is docking back
/// into the main window (so non-macOS `on_window_closed` does not quit before reopening Chat).
pub fn has_pending_dock_for_window(closed_id: WindowId, cx: &App) -> bool {
    cx.try_global::<PopOutChatGlobal>().is_some_and(|g| {
        g.entries
            .values()
            .any(|e| e.window_id == closed_id && e.pending_dock)
    })
}

fn focus_thread_in_main_deferred(
    service: DesktopService,
    fallback_handle: AnyWindowHandle,
    fallback_entity: WeakEntity<WorkspaceWindow>,
    tid: String,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        cx.activate(true);
        let target = crate::workspace::pick_live_workspace_target(cx).or_else(|| {
            fallback_entity
                .upgrade()
                .map(|_| (fallback_handle, fallback_entity))
        });
        let Some((main_handle, main_entity)) = target else {
            let _ = ensure_main_window_for_dock(&service, &tid, cx);
            return;
        };
        let _ = cx.update_window(main_handle, |_, main_win, cx| {
            let _ = main_entity.update(cx, |ws, cx| {
                if ws.session.read(cx).locked || ws.service.workspace_thread_by_id(&tid).is_none() {
                    return;
                }
                main_win.activate_window();
                restore_thread(ws, &tid, main_win, cx);
                ws.dismiss_command_wheel(main_win, cx);
                ws.dismiss_quick_bar(main_win, cx);
                ws.select_sphere(CloakSphere::Chat, main_win, cx);
                cx.notify();
            });
        });
    });
}

/// Returns `true` when `thread_id` currently owns a live pop-out chat window.
pub(crate) fn is_thread_popped_out(thread_id: &str, cx: &App) -> bool {
    PopOutChatGlobal::entry(thread_id, cx).is_some()
}

pub fn is_chat_popout(handle: AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<PopOutChatGlobal>()
        .is_some_and(|g| g.entries.values().any(|e| e.handle == handle))
}

/// Returns `true` when a live pop-out chat window (matching `thread_id`, if provided) is active.
pub(crate) fn is_popout_chat_focused(thread_id: Option<&str>, cx: &App) -> bool {
    let Some(active) = cx.active_window() else {
        return false;
    };
    match thread_id {
        Some(tid) => PopOutChatGlobal::entry(tid, cx).is_some_and(|e| e.handle == active),
        None => is_chat_popout(active, cx),
    }
}

/// Records main Chat's latest live scroll position for `thread_id` so Pop Out opens at the
/// exact same message offset.
pub(super) fn record_main_scroll_top(thread_id: &str, offset: TranscriptPosition, cx: &mut App) {
    PopOutChatGlobal::ensure(cx);
    let positions = &cx.global::<PopOutChatGlobal>().main_scroll_tops;
    if positions.get(thread_id) != Some(&offset) {
        cx.global_mut::<PopOutChatGlobal>()
            .main_scroll_tops
            .insert(thread_id.to_owned(), offset);
    }
}

pub(super) fn take_returned_scroll(thread_id: &str, cx: &mut App) -> Option<TranscriptPosition> {
    cx.try_global::<PopOutChatGlobal>()?
        .returned_scroll_tops
        .get(thread_id)?;
    cx.global_mut::<PopOutChatGlobal>()
        .returned_scroll_tops
        .remove(thread_id)
}

/// If any live pop-out chat window currently has OS window focus, docks THAT pop-out cleanly back
/// into the main window and returns `true` (used by native global hotkey dispatch for `pop_out_chat`).
pub(crate) fn dock_focused_popout_if_active(cx: &mut App) -> bool {
    let Some(global) = cx.try_global::<PopOutChatGlobal>() else {
        return false;
    };
    let candidates: Vec<_> = global.entries.values().map(PopOutEntry::target).collect();
    candidates.into_iter().any(|(handle, view)| {
        cx.update_window(handle, |_, win, cx| {
            win.is_window_active()
                && view
                    .update(cx, |v, cx| {
                        if !v.service.snapshot().is_ok_and(|s| !s.locked) {
                            return false;
                        }
                        v.dock_self(win, cx);
                        true
                    })
                    .unwrap_or(false)
        })
        .unwrap_or(false)
    })
}

/// Closes any pop-out window bound to `thread_id` (e.g. immediately when a thread is deleted).
pub(crate) fn close_popout_for_thread(thread_id: &str, cx: &mut App) {
    if !cx.has_global::<PopOutChatGlobal>() {
        return;
    }
    let removed = cx.update_global::<PopOutChatGlobal, _>(|g, _| {
        g.opening_threads.remove(thread_id);
        g.main_scroll_tops.remove(thread_id);
        g.returned_scroll_tops.remove(thread_id);
        g.entries.remove(thread_id)
    });
    if let Some(entry) = removed {
        entry.save_frame();
        let handle = entry.handle;
        let parent = entry.parent_window;
        cx.defer(move |cx| {
            let _ = cx.update_window(handle, |_, window, _| {
                window.remove_window();
            });
            let _ = parent.update(cx, |_, cx| cx.notify());
        });
    }
}

/// Synchronously clears dialogs, sheets, notifications, focus, and cached GPU/AccessKit
/// content for a locked window — even when occluded on macOS (where GPUI stops the display
/// link) or when a dialog has a non-zero exit transition.
pub(crate) fn flush_locked_window_surface(window: &mut Window, cx: &mut App) {
    let prev_reduce = cx.reduce_motion();
    cx.set_reduce_motion(true);
    window.set_window_title("Cloak");
    window.close_sheet(cx);
    window.clear_notifications(cx);
    window.close_all_dialogs(cx);
    // Drop focus AFTER close_all_dialogs because it restores the prior focus handle.
    window.blur(cx);
    window.refresh();
    window.draw(cx).clear(cx);
    cx.set_reduce_motion(prev_reduce);
}

/// Defers a synchronous lock-surface flush across every open window while `service` is locked
/// (call only on an unlocked -> locked transition so later locked Quit dialogs stay open).
pub fn flush_all_locked_windows(service: DesktopService, cx: &mut App) {
    cx.defer(move |cx| {
        if service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        let handles = cx.windows();
        for handle in handles {
            let popout_view = cx.try_global::<PopOutChatGlobal>().and_then(|g| {
                g.entries
                    .values()
                    .find(|e| e.window_id == handle.window_id())
                    .and_then(|e| e.view.upgrade())
            });
            if let Some(ref view) = popout_view
                && view.read(cx).locked_flushed
            {
                continue;
            }
            let _ = cx.update_window(handle, |_, window, cx| {
                if let Some(ref view) = popout_view {
                    view.update(cx, |v, cx| {
                        v.last_title = "Cloak".into();
                        v.locked_flushed = true;
                        cx.notify();
                    });
                }
                flush_locked_window_surface(window, cx);
            });
        }
    });
}

/// Hides pop-out windows that still hold unsaved local work and closes the rest on lock.
pub fn close_all_popouts_for_lock(cx: &mut App) {
    if !cx.has_global::<PopOutChatGlobal>() {
        return;
    }
    let (to_close, to_hide) = cx.update_global::<PopOutChatGlobal, _>(|g, cx| {
        g.lock_generation = g.lock_generation.saturating_add(1);
        g.opening_threads.clear();
        g.main_scroll_tops.clear();
        g.returned_scroll_tops.clear();
        let all = std::mem::take(&mut g.entries);
        let mut close = Vec::new();
        let mut hide = Vec::new();
        for (tid, entry) in all {
            let keep = entry
                .view
                .upgrade()
                .is_some_and(|v| v.read(cx).editor.read(cx).has_local_work(cx));
            if keep {
                hide.push(entry.target());
                g.entries.insert(tid, entry);
            } else {
                close.push(entry);
            }
        }
        (close, hide)
    });
    if to_close.is_empty() && to_hide.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for (handle, view) in to_hide {
            let _ = cx.update_window(handle, |_, window, cx| {
                let mut should_flush = false;
                let _ = view.update(cx, |v, cx| {
                    if v.service.snapshot().is_ok_and(|s| !s.locked) {
                        return;
                    }
                    if !v.locked_flushed || v.last_title != "Cloak" {
                        v.last_title = "Cloak".into();
                        v.locked_flushed = true;
                        should_flush = true;
                        cx.notify();
                    }
                });
                if should_flush {
                    flush_locked_window_surface(window, cx);
                }
            });
        }
        for entry in to_close {
            entry.save_frame();
            let _ = entry.view.update(cx, |v, _| v.closed_cleanly = true);
            let _ = cx.update_window(entry.handle, |_, window, _| {
                window.remove_window();
            });
            let _ = entry.parent_window.update(cx, |_, cx| cx.notify());
        }
    });
}

/// ONE shared Pop Out / Dock action invoked by toolbar/sidebar buttons and `⌘⇧P / Ctrl+Shift+P`.
pub(crate) fn execute_popout_command(
    workspace: &mut WorkspaceWindow,
    cmd: PopOutCommand,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    if workspace.session.read(cx).locked {
        return false;
    }
    let (thread_id, dock) = match cmd {
        PopOutCommand::Dock(tid) => (tid, true),
        PopOutCommand::PopOutOrFocus(tid) => (tid, false),
        PopOutCommand::ToggleActive => {
            let tid = workspace
                .service
                .workspace_agent_snapshot()
                .active_thread_id;
            if tid.is_empty() {
                return false;
            }
            let dock = is_thread_popped_out(&tid, cx);
            (tid, dock)
        }
    };

    if dock {
        dock_thread_from_main(workspace, &thread_id, window, cx)
    } else {
        popout_or_focus_thread(workspace, &thread_id, window, cx)
    }
}

fn dock_thread_from_main(
    workspace: &mut WorkspaceWindow,
    thread_id: &str,
    main_window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    let Some(entry) = PopOutChatGlobal::entry(thread_id, cx) else {
        return false;
    };
    let (handle, view) = entry.target();
    let can_close = cx
        .update_window(handle, |_, pop_win, cx| {
            let allow = view
                .update(cx, |v, cx| v.close_for_dock(pop_win, cx))
                .unwrap_or(true);
            if allow {
                pop_win.remove_window();
            } else {
                pop_win.activate_window();
            }
            allow
        })
        .unwrap_or(true);
    if !can_close {
        return false;
    }
    // A window that disappeared before the update could not save its final frame.
    if let Some(entry) = cx
        .global_mut::<PopOutChatGlobal>()
        .entries
        .remove(thread_id)
    {
        entry.save_frame();
    }
    restore_thread(workspace, thread_id, main_window, cx);
    workspace.select_sphere(CloakSphere::Chat, main_window, cx);
    main_window.activate_window();
    cx.notify();
    true
}

fn initial_window_title(thread: Option<&ConversationThread>) -> String {
    let title = thread
        .map(|t| t.title.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Cloak Chat");
    format!("Cloak · {}", end_truncate(title, 44))
}

fn popout_or_focus_thread(
    workspace: &mut WorkspaceWindow,
    thread_id: &str,
    main_window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    let service = &workspace.service;
    if thread_id.is_empty() || service.workspace_thread_by_id(thread_id).is_none() {
        return false;
    }
    PopOutChatGlobal::ensure(cx);
    if let Some(handle) = PopOutChatGlobal::entry(thread_id, cx).map(|e| e.handle) {
        if cx
            .update_window(handle, |_, win, _| win.activate_window())
            .is_ok()
        {
            return true;
        }
        cx.update_global::<PopOutChatGlobal, _>(|g, _| {
            if g.entries.get(thread_id).is_some_and(|e| e.handle == handle) {
                g.entries.remove(thread_id);
            }
        });
    }

    let opening = cx.update_global::<PopOutChatGlobal, _>(|g, _| {
        if g.quitting || g.opening_threads.contains_key(thread_id) {
            return None;
        }
        g.next_open_seq = g.next_open_seq.saturating_add(1);
        let seq = g.next_open_seq;
        g.opening_threads.insert(thread_id.to_owned(), seq);
        let position = g
            .returned_scroll_tops
            .get(thread_id)
            .or_else(|| g.main_scroll_tops.get(thread_id))
            .copied();
        Some((seq, g.lock_generation, position))
    });
    let Some((open_seq, lock_gen, initial_scroll)) = opening else {
        return true;
    };

    // Flush main Chat composer draft before detaching ONLY when Chat has been visited or the
    // composer holds non-empty text (never clobber a persisted/Work draft with pre-visit `""`).
    if service.workspace_agent_snapshot().active_thread_id == thread_id {
        workspace
            .saved_work
            .update(cx, |e, cx| e.sync(main_window, cx));
    }

    let title = initial_window_title(service.workspace_thread_by_id(thread_id).as_deref());
    let interactive = !cfg!(test) && !service.is_fixture_mode();
    let frame_data_dir = interactive.then(|| service.data_dir());
    let (display_id, window_bounds) = frame_data_dir
        .as_deref()
        .map(|dir| load_clamped_window_bounds(dir, POPOUT_WINDOW_FRAME, cx))
        .unwrap_or_else(|| default_window_bounds(POPOUT_WINDOW_FRAME, cx));

    let svc = service.clone();
    let tid = thread_id.to_owned();
    let parent_entity = cx.weak_entity();
    let parent_handle = main_window.window_handle();
    let spec = PopOutLaunchSpec {
        service: svc.clone(),
        thread_id: tid.clone(),
        parent_window_id: workspace.window_id.clone(),
        parent_entity: parent_entity.clone(),
        parent_handle,
        initial_scroll,
        frame_data_dir: frame_data_dir.clone(),
    };

    let open_task = gpui_kit::open_window(
        WindowOptions {
            display_id,
            window_bounds: Some(window_bounds),
            window_min_size: Some(POPOUT_WINDOW_FRAME.min_size()),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: cloak_platform::PlatformCapabilities::current()
                    .transparent_titlebar,
                ..Default::default()
            }),
            ..Default::default()
        },
        cx,
        move |window, cx| cx.new(|cx| PopOutChatWindow::new(spec, window, cx)),
    );

    cx.spawn(async move |_weak, cx| {
        let opened = open_task.await;
        cx.update(|cx| {
            PopOutChatGlobal::ensure(cx);
            let current = cx.update_global::<PopOutChatGlobal, _>(|g, _| {
                if g.opening_threads.get(&tid) != Some(&open_seq) {
                    return false;
                }
                g.opening_threads.remove(&tid);
                g.lock_generation == lock_gen && !g.quitting
            });
            let still_exists = svc.workspace_thread_by_id(&tid).is_some();
            let locked_now = svc.snapshot().map_or(true, |s| s.locked);
            let Ok((win_handle, view_entity)) = opened else {
                return;
            };
            if !current || !still_exists || locked_now {
                let _ = cx.update_window(win_handle, |_, w, _| {
                    w.remove_window();
                });
                return;
            }
            if !cx.windows().contains(&win_handle) {
                return;
            }
            let Ok((initial_frame, false)) = cx.update_window(win_handle, |_, w, cx| {
                (
                    PersistedWindowFrame::capture_windowed(w, cx),
                    view_entity.read(cx).closed_cleanly,
                )
            }) else {
                return;
            };
            let live_win_id = win_handle.window_id();
            let tid_close = tid.clone();
            let close_sub = cx.on_window_closed(move |cx, closed_id| {
                if closed_id != live_win_id || !cx.has_global::<PopOutChatGlobal>() {
                    return;
                }
                let removed = cx.update_global::<PopOutChatGlobal, _>(|g, _| {
                    if g.entries.get(&tid_close)?.window_id != closed_id {
                        return None;
                    }
                    Some((g.entries.remove(&tid_close)?, g.quitting))
                });
                let Some((entry, quitting)) = removed else {
                    return;
                };
                entry.save_frame();
                if !entry.pending_dock || quitting {
                    notify_parent_deferred(entry.parent_window, cx);
                } else if !ensure_main_window_for_dock(&svc, &tid_close, cx) {
                    focus_thread_in_main_deferred(
                        svc.clone(),
                        entry.parent_handle,
                        entry.parent_window,
                        tid_close.clone(),
                        cx,
                    );
                }
            });
            cx.update_global::<PopOutChatGlobal, _>(|g, _| {
                g.entries.insert(
                    tid,
                    PopOutEntry {
                        handle: win_handle,
                        window_id: live_win_id,
                        view: view_entity.downgrade(),
                        parent_window: parent_entity.clone(),
                        parent_handle,
                        pending_dock: false,
                        last_frame: initial_frame,
                        frame_data_dir,
                        _close_sub: close_sub,
                    },
                );
            });
            let _ = parent_entity.update(cx, |_, cx| cx.notify());
        });
    })
    .detach();

    true
}

/// Focused single-conversation secondary GPUI window strictly bound to `thread_id`.
struct PopOutChatWindow {
    service: DesktopService,
    thread_id: String,
    parent_window_id: String,
    parent_entity: WeakEntity<WorkspaceWindow>,
    parent_handle: AnyWindowHandle,
    frame_data_dir: Option<PathBuf>,
    closed_cleanly: bool,
    focus_handle: FocusHandle,
    editor: Entity<SavedWork>,
    last_title: String,
    locked_flushed: bool,
    scroller: TranscriptScroller,
    expanded_work_traces: BTreeSet<u64>,
    hovered_link: Option<SharedString>,
    status_notice: Option<(Arc<ConversationThread>, &'static str)>,
    subscriber: Arc<Mutex<EventSubscriber>>,
    _stream_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl PopOutChatWindow {
    fn new(spec: PopOutLaunchSpec, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let PopOutLaunchSpec {
            service,
            thread_id,
            parent_window_id,
            parent_entity,
            parent_handle,
            initial_scroll,
            frame_data_dir,
        } = spec;
        let initial_thread = service.workspace_thread_by_id(&thread_id);
        let last_title = initial_window_title(initial_thread.as_deref());

        let focus_handle = cx.focus_handle();
        let input = SavedWork::composer(window, cx);
        let editor =
            SavedWork::attach(service.clone(), input.clone(), &thread_id, true, window, cx);
        let mut scroller = TranscriptScroller::new(cx);
        if let Some(thread) = initial_thread {
            scroller.sync(&thread.messages, thread.messages.len(), initial_scroll, cx);
        }

        let subscriber = service.subscribe(32);
        let wakeup_rx = subscriber
            .lock()
            .expect("popout subscriber lock")
            .wakeup_receiver();
        let my_handle = window.window_handle();
        let my_win_id = my_handle.window_id();
        let weak_close = cx.weak_entity();
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id == my_win_id {
                let weak = weak_close.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, _| {
                        this._stream_task = None;
                    });
                });
            }
        });

        let bounds_sub = cx.observe_window_bounds(window, Self::remember_frame);

        let weak_should_close = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak_should_close
                .update(cx, |this, cx| {
                    if !this.service.snapshot().is_ok_and(|s| !s.locked)
                        && this.editor.read(cx).has_local_work(cx)
                    {
                        return false;
                    }
                    this.request_close(window, cx)
                })
                .unwrap_or(true)
        });

        let stream_task = cx.spawn(async move |weak_self, cx| {
            while wakeup_rx.recv().await.is_ok() {
                let keep_going = cx.update_window(my_handle, |_, window, cx| {
                    weak_self.update(cx, |this, cx| {
                        let _ = this.service.drain_subscriber(&this.subscriber);
                        let locked = this.service.snapshot().map_or(true, |s| s.locked);
                        let missing = this
                            .service
                            .workspace_thread_by_id(&this.thread_id)
                            .is_none();
                        if missing || (locked && !this.editor.read(cx).has_local_work(cx)) {
                            this.close_window_now(window, cx);
                            return false;
                        }
                        if locked && !this.locked_flushed {
                            this.mark_locked_flushed(cx);
                            cx.defer_in(window, |_, win, cx| {
                                flush_locked_window_surface(win, cx);
                            });
                        }
                        cx.notify();
                        true
                    })
                });
                if !matches!(keep_going, Ok(Ok(true))) {
                    break;
                }
            }
        });

        let input_fh = input.focus_handle(cx);
        window.focus(&input_fh, cx);

        let mut subs = vec![close_sub, bounds_sub];
        if let Some(dir) = frame_data_dir.clone() {
            subs.extend(attach_window_frame_debounced_quit(
                dir,
                POPOUT_WINDOW_FRAME,
                window,
                cx,
            ));
        }
        Self {
            service,
            thread_id,
            parent_window_id,
            parent_entity,
            parent_handle,
            frame_data_dir,
            closed_cleanly: false,
            focus_handle,
            editor,
            last_title,
            locked_flushed: false,
            scroller,
            expanded_work_traces: BTreeSet::new(),
            hovered_link: None,
            status_notice: None,
            subscriber,
            _stream_task: Some(stream_task),
            _subs: subs,
        }
    }

    fn mark_locked_flushed(&mut self, cx: &mut Context<Self>) {
        self.last_title = "Cloak".into();
        self.hovered_link = None;
        self.locked_flushed = true;
        cx.notify();
    }

    fn close_window_now(&mut self, window: &mut Window, cx: &mut App) {
        set_pending_dock(&self.thread_id, false, cx);
        self._stream_task = None;
        window.remove_window();
    }

    fn finish_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closed_cleanly = true;
        let current_frame = PersistedWindowFrame::capture_windowed(window, cx);
        let position = self.scroller.position(cx);
        let removed = cx.update_global::<PopOutChatGlobal, _>(|g, _| {
            g.returned_scroll_tops
                .insert(self.thread_id.clone(), position);
            g.entries.remove(&self.thread_id)
        });
        let dir_opt = removed
            .as_ref()
            .and_then(|e| e.frame_data_dir.as_ref())
            .or(self.frame_data_dir.as_ref());
        let frame_opt =
            current_frame.or_else(|| removed.as_ref().and_then(|e| e.last_frame.clone()));
        if let (Some(dir), Some(frame)) = (dir_opt, frame_opt) {
            save_window_frame_atomic(dir, POPOUT_WINDOW_FRAME, &frame);
        }
        self._stream_task = None;
    }

    fn flush_before_os_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed_cleanly {
            return;
        }
        self.finish_close(window, cx);
        notify_parent_deferred(self.parent_entity.clone(), cx);
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        set_pending_dock(&self.thread_id, false, cx);
        if !self.editor.update(cx, |e, cx| e.close(window, cx)) {
            return false;
        }
        self.flush_before_os_close(window, cx);
        true
    }

    fn close_for_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.editor.update(cx, |e, cx| e.close_for_dock(window, cx)) {
            return false;
        }
        self.finish_close(window, cx);
        true
    }

    fn dock_self(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed_cleanly || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        if !self.close_for_dock(window, cx) {
            return;
        }
        // Reopen before removing the last window so Windows and Linux stay running.
        let reopened = ensure_main_window_for_dock(&self.service, &self.thread_id, cx);
        window.remove_window();
        if !reopened {
            focus_thread_in_main_deferred(
                self.service.clone(),
                self.parent_handle,
                self.parent_entity.clone(),
                self.thread_id.clone(),
                cx,
            );
        }
    }

    fn remember_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(frame) = PersistedWindowFrame::capture_windowed(window, cx)
            && cx.has_global::<PopOutChatGlobal>()
        {
            cx.update_global::<PopOutChatGlobal, _>(|g, _| {
                if let Some(e) = g.entries.get_mut(&self.thread_id) {
                    e.last_frame = Some(frame);
                }
            });
        }
    }

    fn posture_badge(&self, thread: &ConversationThread) -> (String, PrivacyBadgeTone) {
        let snap = self.service.snapshot().ok();
        let offline = snap.as_ref().is_some_and(|s| s.offline_session_enforced);
        let profile = snap
            .as_ref()
            .map(|s| s.security_profile)
            .unwrap_or(SecurityProfile::LocalOnly);
        let door = self.service.door_gateway_snapshot();
        super::build_posture_summary_for(Some(thread), None, profile, offline, &door, false)
    }
}

impl Focusable for PopOutChatWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PopOutChatWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.remember_frame(window, cx);
        if !self.service.snapshot().is_ok_and(|s| !s.locked) {
            self.status_notice = None;
            self.expanded_work_traces.clear();
            set_pending_dock(&self.thread_id, false, cx);
            if self.editor.read(cx).has_local_work(cx) {
                if !self.locked_flushed || self.last_title != "Cloak" {
                    self.last_title = "Cloak".into();
                    window.set_window_title("Cloak");
                    cx.defer_in(window, |this, win, cx| {
                        if !this.service.snapshot().is_ok_and(|s| !s.locked) && !this.locked_flushed
                        {
                            this.locked_flushed = true;
                            flush_locked_window_surface(win, cx);
                        }
                    });
                }
                return div()
                    .id("popout-chat-locked")
                    .size_full()
                    .bg(cx.theme().background);
            }
            self.close_window_now(window, cx);
            return div().id("popout-chat-locked").size_full();
        }
        self.locked_flushed = false;
        let Some(thread) = self.service.workspace_thread_by_id(&self.thread_id) else {
            self.close_window_now(window, cx);
            return div().id("popout-chat-closed").size_full();
        };
        if self
            .status_notice
            .as_ref()
            .is_some_and(|(owner, _)| !Arc::ptr_eq(owner, &thread))
        {
            self.status_notice = None;
        }
        let desired_title = format!("Cloak · {}", end_truncate(&thread.title, 44));
        if self.last_title != desired_title {
            self.last_title = desired_title.clone();
            window.set_window_title(&desired_title);
        }

        let msg_count = thread.messages.len();
        self.scroller.sync(&thread.messages, msg_count, None, cx);
        let (posture_label, posture_tone) = self.posture_badge(&thread);
        let paranoid_now = self.service.workspace_agent_snapshot().paranoid_mode;
        let saving_enabled = thread.saved;
        let dock_hotkey = crate::spheres::settings::shortcut_display_for(
            &self.parent_window_id,
            &self.service.db_path(),
            "pop_out_chat",
            cx,
        );
        let messages: Arc<[WorkspaceMessage]> = Arc::clone(&thread.messages);
        let work_traces = thread.work_traces.clone();
        let expanded_traces = self.expanded_work_traces.clone();
        let weak_popout = cx.weak_entity();
        let scroller_state = self.scroller.state.clone();
        let activity_text = chat_activity_label(&thread.run_state, "Applying reviewed changes...");
        let pending_review_detail = if let Some(preview) = &thread.cloud_inspector
            && thread.pending_cloud_prompt.is_some()
        {
            Some(format!(
                "Folder disclosure required before sending excerpts to {} ({}).",
                preview.provider_name, preview.destination_host
            ))
        } else if let AgentRunState::AwaitingApproval { reason } = &thread.run_state {
            Some(reason.clone())
        } else {
            thread.pending_mode_upgrade_prompt.clone()
        };
        let dock_button = |id: &'static str| {
            Button::new(id)
                .xsmall()
                .on_click(cx.listener(|this, _, window, cx| this.dock_self(window, cx)))
        };
        let return_button = |id| dock_button(id).label("Return to Chat");
        let review_bar = |id: &'static str, title: &'static str, detail: String| {
            wrap_bar()
                .id(id)
                .px_3()
                .pt_2()
                .child(div().flex_1().min_w_0().child(banner(
                    NoticeTone::SecurityOrange,
                    title,
                    detail,
                    cx,
                )))
        };
        let review = match &thread.run_state {
            AgentRunState::NeedsReview { reason } => Some(
                review_bar(
                    "popout-chat-needs-review-bar",
                    "Chat Notice",
                    reason.clone(),
                )
                .child(return_button("popout-chat-needs-review-return-btn").ghost()),
            ),
            AgentRunState::ReviewReady => Some(
                review_bar(
                    "popout-chat-review-ready-bar",
                    "Return to Chat to review staged edits",
                    "Proposed file changes have not been written to disk yet.".into(),
                )
                .child(return_button("popout-chat-review-ready-return-btn").primary()),
            ),
            _ => None,
        };
        let notice = |tone, title: &'static str, message: String| {
            div().px_3().pt_2().child(banner(tone, title, message, cx))
        };

        v_flex()
            .id("popout-chat-window-root")
            .when(
                cloak_platform::PlatformCapabilities::current().transparent_titlebar
                    && !window.is_fullscreen(),
                |r| r.pt(px(32.)),
            )
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                if this.request_close(window, cx) {
                    window.remove_window();
                }
            }))
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let db = this.service.db_path();
                if crate::spheres::settings::match_shortcut_action(
                    &this.parent_window_id,
                    &db,
                    &ev.keystroke,
                    cx,
                )
                .as_deref()
                    == Some("pop_out_chat")
                {
                    cx.stop_propagation();
                    this.dock_self(window, cx);
                }
            }))
            .child(
                wrap_bar()
                    .id("popout-chat-toolbar")
                    .px_3()
                    .py_2()
                    .justify_between()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        row_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child(end_truncate(&thread.title, 34)),
                            )
                            .child(privacy_pill(posture_label, posture_tone, cx)),
                    )
                    .child(
                        row_wrap()
                            .child(
                                Button::new("popout-chat-save-toggle")
                                    .xsmall()
                                    .ghost()
                                    .disabled(paranoid_now)
                                    .label(pick(saving_enabled, "Turn off saving", "Save"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.editor.update(cx, |e, cx| {
                                            e.set_saved(
                                                &this.thread_id,
                                                !saving_enabled,
                                                window,
                                                cx,
                                            );
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                dock_button("popout-chat-dock-btn")
                                    .ghost()
                                    .label(format!("Return ({dock_hotkey})"))
                                    .tooltip("Return this conversation to the main window"),
                            ),
                    ),
            )
            .when_some(thread.persistence_error.clone(), |el, err| {
                el.child(notice(
                    NoticeTone::ErrorRed,
                    "Encrypted chat history error",
                    err,
                ))
            })
            .when_some(pending_review_detail, |el, detail| {
                let review = thread.clone();
                let actions = row_wrap()
                    .child(return_button("popout-chat-review-return-btn").primary())
                    .child(
                        Button::new("popout-chat-review-cancel-btn")
                            .xsmall()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.status_notice =
                                    this.service.workspace_cancel_review_if_current(&review);
                                cx.notify();
                            })),
                    );
                el.child(
                    review_bar(
                        "popout-chat-pending-review-bar",
                        "Return to Chat to review this request",
                        detail,
                    )
                    .child(actions),
                )
            })
            .children(review)
            .when_some(self.status_notice.as_ref(), |el, (_, msg)| {
                el.child(notice(
                    NoticeTone::SecurityOrange,
                    "Chat Notice",
                    (*msg).into(),
                ))
            })
            .when_some(activity_text, |el, activity| {
                el.child(
                    div().px_3().pt_2().child(render_running_activity_bar(
                        "popout-chat-running-bar",
                        activity,
                        cx,
                    )),
                )
            })
            .child(
                v_flex()
                    .id("popout-chat-transcript")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_3()
                    .overflow_hidden()
                    .map(|area| {
                        if msg_count == 0 {
                            area.items_center().justify_center().child(muted_xs(
                                "Popped-out conversation stays bound to this thread even when the main window switches chats or spheres.",
                                cx,
                            ))
                        } else {
                            let weak_hover = weak_popout.clone();
                            let link_hover_cb: LinkHoverCallback =
                                Arc::new(move |href, _window, cx| {
                                    let next = href.cloned();
                                    let _ = weak_hover.update(cx, |this, cx| {
                                        if this.hovered_link != next {
                                            this.hovered_link = next;
                                            cx.notify();
                                        }
                                    });
                                });
                            area.child(
                                MessageScroller::new(
                                    "popout-chat-message-scroller",
                                    scroller_state,
                                    move |index, _, cx| {
                                        let Some(msg) = messages.get(index) else {
                                            return div().into_any_element();
                                        };
                                        let mid = msg.id;
                                        let trace_el = (msg.role != "user")
                                            .then(|| work_traces.get(&mid))
                                            .flatten()
                                            .filter(|tr| tr.has_visible_work())
                                            .map(|tr| {
                                                let expanded = expanded_traces.contains(&mid);
                                                let weak_c = weak_popout.clone();
                                                render_work_trace_section(
                                                    "popout",
                                                    mid,
                                                    tr,
                                                    expanded,
                                                    move |_, _, cx| {
                                                        let _ = weak_c.update(cx, |this, cx| {
                                                            if !this
                                                                .expanded_work_traces
                                                                .remove(&mid)
                                                            {
                                                                this.expanded_work_traces
                                                                    .insert(mid);
                                                            }
                                                            this.scroller.state.update(
                                                                cx,
                                                                |sc, cx| {
                                                                    sc.remeasure_items(
                                                                        index..index + 1,
                                                                        cx,
                                                                    );
                                                                },
                                                            );
                                                            cx.notify();
                                                        });
                                                    },
                                                    cx,
                                                )
                                            });
                                        render_message_card(
                                            "popout",
                                            msg,
                                            false,
                                            None,
                                            trace_el,
                                            Some(link_hover_cb.clone()),
                                            cx,
                                        )
                                    },
                                )
                                .flex_1()
                                .min_h_0(),
                            )
                        }
                    }),
            )
            .when_some(self.hovered_link.clone(), |el, href| {
                el.child(
                    div()
                        .px_2()
                        .pb_1()
                        .child(link_hover_bar("popout-link-hover-preview", "Link", &href, cx)),
                )
            })
            .child(
                div()
                    .id("popout-chat-composer")
                    .w_full()
                    .min_w_0()
                    .p_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(self.editor.clone()),
            )
    }
}
