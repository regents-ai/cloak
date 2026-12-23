//! Secondary GPUI Pop-Out Chat window (`⌘⇧P / Ctrl+Shift+P` + sidebar/toolbar toggle),
//! strictly bound to a single `thread_id` with per-thread draft, scroll position, save-history
//! control, single-stream `Stop` authority, atomic frame persistence, and a private cover for unsaved work
//! on session lock (`PRD §4`, `0.11.5` `AppDelegate+Windows.swift` parity).

use super::saved_work::SavedWork;
use super::state::{
    MessageLinks, TranscriptPosition, TranscriptScroller, banner, chat_activity_label,
    render_message_card, render_message_scroller, render_running_activity_bar,
    render_work_trace_section, sent_files,
};
use crate::shared_shell::window_frame::{
    POPOUT_WINDOW_FRAME, PersistedWindowFrame, attach_window_frame_debounced_quit,
    default_window_bounds, load_clamped_window_bounds, save_window_frame_atomic,
};
use crate::shared_shell::{CloseWindow, FocusMainWindow, TogglePopOutChat};
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{AgentRunState, ConversationThread, DesktopService, EventSubscriber};
use cloak_ui_kit::{
    Btn, Format, NoticeTone, PostureBanner, PrivacyBadgeTone, StatusPill, StreamWorkbench,
    UiSurface,
};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Shared command enum wired from both toolbar/sidebar buttons and the `pop_out_chat` shortcut.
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
        if let (Some(d), Some(f)) = (&self.frame_data_dir, &self.last_frame) {
            save_window_frame_atomic(d, POPOUT_WINDOW_FRAME, f);
        }
    }
}

struct LaunchSpec {
    service: DesktopService,
    thread_id: String,
    parent_window_id: String,
    parent_entity: WeakEntity<WorkspaceWindow>,
    parent_handle: AnyWindowHandle,
    initial_scroll: Option<TranscriptPosition>,
    frame_data_dir: Option<PathBuf>,
}

#[derive(Default)]
struct PopOutGlobal {
    entries: BTreeMap<String, PopOutEntry>,
    opening: BTreeMap<String, u64>,
    open_seq: u64,
    lock_gen: u64,
    quitting: bool,
    main_scrolls: BTreeMap<String, TranscriptPosition>,
    ret_scrolls: BTreeMap<String, TranscriptPosition>,
}
impl Global for PopOutGlobal {}
impl PopOutGlobal {
    fn is_quitting(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|g| g.quitting) || super::saved_work::is_quitting(cx)
    }
    fn entry<'a>(tid: &str, cx: &'a App) -> Option<&'a PopOutEntry> {
        cx.try_global::<Self>()?.entries.get(tid)
    }
    fn with_mut<R>(cx: &mut App, f: impl FnOnce(&mut Self, &mut App) -> R) -> Option<R> {
        cx.has_global::<Self>()
            .then(|| cx.update_global::<Self, R>(f))
    }
    fn ensure(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
            cx.on_app_quit(|cx| {
                Self::with_mut(cx, |g, _| {
                    g.quitting = true;
                    g.entries.values_mut().for_each(|e| e.pending_dock = false);
                });
                async {}
            })
            .detach();
        }
    }
}

fn is_unlocked(s: &DesktopService) -> bool {
    s.snapshot().is_ok_and(|s| !s.locked)
}
pub(super) fn set_pending_dock(tid: &str, pending: bool, cx: &mut App) {
    PopOutGlobal::with_mut(cx, |g, _| {
        if let Some(e) = g.entries.get_mut(tid) {
            e.pending_dock = pending;
        }
    });
}
fn ensure_main_for_dock(svc: &DesktopService, tid: &str, cx: &mut App) -> bool {
    let reopen = !PopOutGlobal::is_quitting(cx)
        && crate::workspace::pick_live_workspace_target(cx).is_none()
        && is_unlocked(svc)
        && svc.workspace_thread_by_id(tid).is_some();
    if reopen {
        let _ = svc.workspace_select_thread(tid);
        crate::workspace::dispatch_tray_action_on_app(cloak_platform::TrayAction::OpenChat, cx);
    }
    reopen
}
fn notify_parent(parent: WeakEntity<WorkspaceWindow>, cx: &mut App) {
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
    w: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    if ws.service.workspace_agent_snapshot().active_thread_id != tid {
        ws.saved_work.update(cx, |e, cx| e.sync(w, cx));
        let _ = ws.service.workspace_select_thread(tid);
        ws.bind_chat_thread(tid, w, cx);
    }
}

pub fn has_pending_dock_for_window(closed_id: WindowId, cx: &App) -> bool {
    !PopOutGlobal::is_quitting(cx)
        && cx.try_global::<PopOutGlobal>().is_some_and(|g| {
            g.entries
                .values()
                .any(|e| e.window_id == closed_id && e.pending_dock)
        })
}
pub(crate) fn is_thread_popped_out(tid: &str, cx: &App) -> bool {
    PopOutGlobal::entry(tid, cx).is_some()
}
pub fn is_chat_popout(h: AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<PopOutGlobal>()
        .is_some_and(|g| g.entries.values().any(|e| e.handle == h))
}
pub(crate) fn is_popout_chat_focused(tid: Option<&str>, cx: &App) -> bool {
    cx.active_window().is_some_and(|a| match tid {
        Some(id) => PopOutGlobal::entry(id, cx).is_some_and(|e| e.handle == a),
        None => is_chat_popout(a, cx),
    })
}
pub(super) fn record_main_scroll_top(tid: &str, off: TranscriptPosition, cx: &mut App) {
    PopOutGlobal::ensure(cx);
    if cx.global::<PopOutGlobal>().main_scrolls.get(tid) != Some(&off) {
        cx.global_mut::<PopOutGlobal>()
            .main_scrolls
            .insert(tid.to_owned(), off);
    }
}
pub(super) fn take_returned_scroll(tid: &str, cx: &mut App) -> Option<TranscriptPosition> {
    cx.try_global::<PopOutGlobal>()?.ret_scrolls.get(tid)?;
    cx.global_mut::<PopOutGlobal>().ret_scrolls.remove(tid)
}

fn focus_in_main(
    svc: DesktopService,
    fb_h: AnyWindowHandle,
    fb_e: WeakEntity<WorkspaceWindow>,
    tid: String,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        if PopOutGlobal::is_quitting(cx) {
            return;
        }
        cx.activate(true);
        let target = crate::workspace::pick_live_workspace_target(cx)
            .or_else(|| fb_e.upgrade().map(|_| (fb_h, fb_e)));
        let Some((h, ent)) = target else {
            _ = ensure_main_for_dock(&svc, &tid, cx);
            return;
        };
        let _ = cx.update_window(h, |_, w, cx| {
            let _ = ent.update(cx, |ws, cx| {
                if ws.session.read(cx).locked || ws.service.workspace_thread_by_id(&tid).is_none() {
                    return;
                }
                w.activate_window();
                restore_thread(ws, &tid, w, cx);
                ws.dismiss_command_wheel(w, cx);
                ws.dismiss_quick_bar(w, cx);
                ws.select_sphere(CloakSphere::Chat, w, cx);
                cx.notify();
            });
        });
    });
}

pub(crate) fn dock_focused_popout_if_active(cx: &mut App) -> bool {
    if PopOutGlobal::is_quitting(cx) {
        return false;
    }
    let Some(g) = cx.try_global::<PopOutGlobal>() else {
        return false;
    };
    let targets: Vec<_> = g.entries.values().map(PopOutEntry::target).collect();
    targets.into_iter().any(|(h, v)| {
        cx.update_window(h, |_, w, cx| {
            w.is_window_active()
                && v.update(cx, |p, cx| {
                    let ok = is_unlocked(&p.service);
                    if ok {
                        p.dock_self(w, cx);
                    }
                    ok
                })
                .unwrap_or(false)
        })
        .unwrap_or(false)
    })
}

pub(crate) fn close_popout_for_thread(tid: &str, cx: &mut App) {
    let rem = PopOutGlobal::with_mut(cx, |g, _| {
        g.opening.remove(tid);
        g.main_scrolls.remove(tid);
        g.ret_scrolls.remove(tid);
        g.entries.remove(tid)
    })
    .flatten();
    if let Some(e) = rem {
        e.save_frame();
        cx.defer(move |cx| {
            let _ = cx.update_window(e.handle, |_, w, _| w.remove_window());
            let _ = e.parent_window.update(cx, |_, cx| cx.notify());
        });
    }
}

/// Synchronously clears dialogs, sheets, notifications, focus, and cached GPU/AccessKit
/// content for a locked window — even when occluded on macOS.
pub(crate) fn flush_locked_window_surface(w: &mut Window, cx: &mut App) {
    let prev = cx.reduce_motion();
    cx.set_reduce_motion(true);
    w.set_window_title("Cloak");
    w.close_sheet(cx);
    w.clear_notifications(cx);
    w.close_all_dialogs(cx);
    w.blur(cx);
    w.refresh();
    w.draw(cx).clear(cx);
    cx.set_reduce_motion(prev);
}

pub fn flush_all_locked_windows(svc: DesktopService, cx: &mut App) {
    cx.defer(move |cx| {
        if is_unlocked(&svc) {
            return;
        }
        for h in cx.windows() {
            let view = cx.try_global::<PopOutGlobal>().and_then(|g| {
                g.entries
                    .values()
                    .find(|e| e.window_id == h.window_id())
                    .and_then(|e| e.view.upgrade())
            });
            if view.as_ref().is_some_and(|v| v.read(cx).locked_flushed) {
                continue;
            }
            let _ = cx.update_window(h, |_, w, cx| {
                if let Some(ref v) = view {
                    v.update(cx, |p, cx| p.mark_locked_flushed(cx));
                }
                flush_locked_window_surface(w, cx);
            });
        }
    });
}

/// Hides pop-out windows that still hold unsaved local work and closes the rest on lock.
pub fn close_all_popouts_for_lock(cx: &mut App) {
    let Some((to_close, to_hide)) = PopOutGlobal::with_mut(cx, |g, cx| {
        g.lock_gen = g.lock_gen.saturating_add(1);
        g.opening.clear();
        g.main_scrolls.clear();
        g.ret_scrolls.clear();
        let (mut close, mut hide) = (Vec::new(), Vec::new());
        for (tid, mut entry) in std::mem::take(&mut g.entries) {
            entry.pending_dock = false;
            if entry
                .view
                .upgrade()
                .is_some_and(|v| v.read(cx).editor.read(cx).has_local_work(cx))
            {
                hide.push(entry.target());
                g.entries.insert(tid, entry);
            } else {
                close.push(entry);
            }
        }
        (close, hide)
    }) else {
        return;
    };
    if to_close.is_empty() && to_hide.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for (h, view) in to_hide {
            let _ = cx.update_window(h, |_, w, cx| {
                let flushed = view
                    .update(cx, |v, cx| {
                        let skip = is_unlocked(&v.service)
                            || (v.locked_flushed && v.last_title == "Cloak");
                        if !skip {
                            v.mark_locked_flushed(cx);
                        }
                        !skip
                    })
                    .unwrap_or(false);
                if flushed {
                    flush_locked_window_surface(w, cx);
                }
            });
        }
        for e in to_close {
            e.save_frame();
            let _ = e.view.update(cx, |v, _| v.closed_cleanly = true);
            let _ = cx.update_window(e.handle, |_, w, _| w.remove_window());
            let _ = e.parent_window.update(cx, |_, cx| cx.notify());
        }
    });
}

pub(crate) fn execute_popout_command(
    ws: &mut WorkspaceWindow,
    cmd: PopOutCommand,
    w: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    if ws.session.read(cx).locked || ws.is_any_break_ui_active(cx) {
        return false;
    }
    let (tid, dock) = match cmd {
        PopOutCommand::Dock(t) => (t, true),
        PopOutCommand::PopOutOrFocus(t) => (t, false),
        PopOutCommand::ToggleActive => {
            let t = ws.service.workspace_agent_snapshot().active_thread_id;
            if t.is_empty() {
                return false;
            }
            let d = is_thread_popped_out(&t, cx);
            (t, d)
        }
    };
    if dock {
        dock_from_main(ws, &tid, w, cx)
    } else {
        popout_or_focus(ws, &tid, w, cx)
    }
}

fn dock_from_main(
    ws: &mut WorkspaceWindow,
    tid: &str,
    main_w: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    if PopOutGlobal::is_quitting(cx) || super::saved_work::has_quit_review(main_w, cx) {
        return false;
    }
    let Some((h, v)) = PopOutGlobal::entry(tid, cx).map(PopOutEntry::target) else {
        return false;
    };
    let ok = cx
        .update_window(h, |_, pw, cx| {
            let ok = v
                .update(cx, |p, cx| p.close_for_dock(pw, cx))
                .unwrap_or(true);
            if ok {
                pw.remove_window();
            } else if !PopOutGlobal::is_quitting(cx)
                && v.read_with(cx, |p, cx| {
                    !p.closed_cleanly
                        && is_unlocked(&p.service)
                        && !p.editor.read(cx).has_pending_close()
                })
                .unwrap_or(false)
            {
                pw.activate_window();
            }
            ok
        })
        .unwrap_or(true);
    if !ok {
        return false;
    }
    if let Some(e) = PopOutGlobal::with_mut(cx, |g, _| {
        (g.entries.get(tid)?.handle == h)
            .then(|| g.entries.remove(tid))
            .flatten()
    })
    .flatten()
    {
        e.save_frame();
    }
    restore_thread(ws, tid, main_w, cx);
    ws.select_sphere(CloakSphere::Chat, main_w, cx);
    main_w.activate_window();
    cx.notify();
    true
}

fn initial_title(t: Option<&ConversationThread>) -> String {
    let raw = t
        .map(|t| t.title.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Cloak Chat");
    format!("Cloak · {}", Format::end_truncate(raw, 44))
}

fn register_opened(
    opened: Result<(AnyWindowHandle, Entity<PopOutChatWindow>), anyhow::Error>,
    seqs: (u64, u64),
    svc: DesktopService,
    tid: String,
    par: (
        WeakEntity<WorkspaceWindow>,
        AnyWindowHandle,
        Option<PathBuf>,
    ),
    cx: &mut App,
) {
    PopOutGlobal::ensure(cx);
    let saved_quitting = super::saved_work::is_quitting(cx);
    let cur = cx.update_global::<PopOutGlobal, _>(|g, _| {
        let ok = g.opening.get(&tid) == Some(&seqs.0);
        if ok {
            g.opening.remove(&tid);
        }
        ok && g.lock_gen == seqs.1 && !g.quitting && !saved_quitting
    });
    let Ok((win_h, view)) = opened else { return };
    if !cur || svc.workspace_thread_by_id(&tid).is_none() || !is_unlocked(&svc) {
        let _ = cx.update_window(win_h, |_, w, _| w.remove_window());
        return;
    }
    if !cx.windows().contains(&win_h) {
        return;
    }
    let Ok((init_frame, false)) = cx.update_window(win_h, |_, w, cx| {
        (
            PersistedWindowFrame::capture_windowed(w, cx),
            view.read(cx).closed_cleanly,
        )
    }) else {
        return;
    };
    let (live_id, tid_c) = (win_h.window_id(), tid.clone());
    let close_sub = cx.on_window_closed(move |cx, closed_id| {
        if closed_id != live_id {
            return;
        }
        let saved_quitting = super::saved_work::is_quitting(cx);
        let rem = PopOutGlobal::with_mut(cx, |g, _| {
            (g.entries.get(&tid_c)?.window_id == closed_id)
                .then(|| g.entries.remove(&tid_c).map(|e| (e, g.quitting)))
                .flatten()
        })
        .flatten();
        let Some((e, quitting)) = rem else { return };
        e.save_frame();
        if !e.pending_dock || quitting || saved_quitting || !is_unlocked(&svc) {
            notify_parent(e.parent_window, cx);
        } else if !ensure_main_for_dock(&svc, &tid_c, cx) {
            focus_in_main(
                svc.clone(),
                e.parent_handle,
                e.parent_window,
                tid_c.clone(),
                cx,
            );
        }
    });
    cx.update_global::<PopOutGlobal, _>(|g, _| {
        g.entries.insert(
            tid,
            PopOutEntry {
                handle: win_h,
                window_id: live_id,
                view: view.downgrade(),
                parent_window: par.0.clone(),
                parent_handle: par.1,
                pending_dock: false,
                last_frame: init_frame,
                frame_data_dir: par.2,
                _close_sub: close_sub,
            },
        );
    });
    let _ = par.0.update(cx, |_, cx| cx.notify());
}

fn popout_or_focus(
    ws: &mut WorkspaceWindow,
    tid: &str,
    main_w: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    let svc = &ws.service;
    if tid.is_empty()
        || PopOutGlobal::is_quitting(cx)
        || super::saved_work::has_quit_review(main_w, cx)
        || svc.workspace_thread_by_id(tid).is_none()
    {
        return false;
    }
    PopOutGlobal::ensure(cx);
    if let Some(h) = PopOutGlobal::entry(tid, cx).map(|e| e.handle) {
        if cx.update_window(h, |_, w, _| w.activate_window()).is_ok() {
            return true;
        }
        PopOutGlobal::with_mut(cx, |g, _| {
            if g.entries.get(tid).is_some_and(|e| e.handle == h) {
                g.entries.remove(tid);
            }
        });
    }
    let Some((open_seq, lock_gen, initial_scroll)) = cx.update_global::<PopOutGlobal, _>(|g, _| {
        if g.quitting || g.opening.contains_key(tid) {
            return None;
        }
        g.open_seq = g.open_seq.saturating_add(1);
        g.opening.insert(tid.to_owned(), g.open_seq);
        let pos = g
            .ret_scrolls
            .get(tid)
            .or_else(|| g.main_scrolls.get(tid))
            .copied();
        Some((g.open_seq, g.lock_gen, pos))
    }) else {
        return true;
    };
    if svc.workspace_agent_snapshot().active_thread_id == tid {
        ws.saved_work.update(cx, |e, cx| e.sync(main_w, cx));
    }
    let title = initial_title(svc.workspace_thread_by_id(tid).as_deref());
    let frame_dir = (!cfg!(test) && !svc.is_fixture_mode()).then(|| svc.data_dir());
    let (display_id, bounds) = frame_dir
        .as_deref()
        .map(|d| load_clamped_window_bounds(d, POPOUT_WINDOW_FRAME, cx))
        .unwrap_or_else(|| default_window_bounds(POPOUT_WINDOW_FRAME, cx));
    let (svc_c, tid_s, par_e, par_h) = (
        svc.clone(),
        tid.to_owned(),
        cx.weak_entity(),
        main_w.window_handle(),
    );
    let spec = LaunchSpec {
        service: svc_c.clone(),
        thread_id: tid_s.clone(),
        parent_window_id: ws.window_id.clone(),
        parent_entity: par_e.clone(),
        parent_handle: par_h,
        initial_scroll,
        frame_data_dir: frame_dir.clone(),
    };
    let opts = WindowOptions {
        display_id,
        window_bounds: Some(bounds),
        window_min_size: Some(POPOUT_WINDOW_FRAME.min_size()),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: cloak_platform::PlatformCapabilities::current()
                .transparent_titlebar,
            ..Default::default()
        }),
        ..Default::default()
    };
    let open_task = gpui_kit::open_window(opts, cx, move |w, cx| {
        cx.new(|cx| PopOutChatWindow::new(spec, w, cx))
    });
    cx.spawn(async move |_, cx| {
        let opened = open_task.await;
        cx.update(|cx| {
            register_opened(
                opened,
                (open_seq, lock_gen),
                svc_c,
                tid_s,
                (par_e, par_h, frame_dir),
                cx,
            )
        });
    })
    .detach();
    true
}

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
    expanded_traces: BTreeSet<u64>,
    hovered_link: Option<SharedString>,
    status_notice: Option<(Arc<ConversationThread>, &'static str)>,
    subscriber: Arc<Mutex<EventSubscriber>>,
    _stream_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl PopOutChatWindow {
    fn new(spec: LaunchSpec, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let init = spec.service.workspace_thread_by_id(&spec.thread_id);
        let last_title = initial_title(init.as_deref());
        let input = SavedWork::composer(w, cx);
        let editor = SavedWork::attach(
            spec.service.clone(),
            input.clone(),
            &spec.thread_id,
            true,
            w,
            cx,
        );
        let wd = cx.weak_entity();
        editor.update(cx, |e, _| {
            e.set_on_deferred_close(move |dock, w, cx| {
                let _ = wd.update(cx, |this, cx| {
                    if dock {
                        this.dock_self(w, cx);
                    } else if !this.closed_cleanly && this.request_close(w, cx) {
                        w.remove_window();
                    }
                });
            });
        });
        let mut scroller = TranscriptScroller::new(cx);
        if let Some(t) = init {
            scroller.sync(&t.messages, t.messages.len(), spec.initial_scroll, cx);
        }
        let subscriber = spec.service.subscribe(32);
        let wake = subscriber
            .lock()
            .expect("popout subscriber lock")
            .wakeup_receiver();
        let (my_h, wc, ws) = (w.window_handle(), cx.weak_entity(), cx.weak_entity());
        let my_id = my_h.window_id();
        let close_sub = cx.on_window_closed(move |cx, id| {
            if id == my_id {
                let w = wc.clone();
                cx.defer(move |cx| _ = w.update(cx, |this, _| this._stream_task = None));
            }
        });
        let bounds_sub = cx.observe_window_bounds(w, Self::remember_frame);
        w.on_window_should_close(cx, move |w, cx| {
            ws.update(cx, |this, cx| {
                (is_unlocked(&this.service) || !this.editor.read(cx).has_local_work(cx))
                    && this.request_close(w, cx)
            })
            .unwrap_or(true)
        });
        let stream_task = cx.spawn(async move |weak, cx| {
            while wake.recv().await.is_ok() {
                let keep = cx.update_window(my_h, |_, w, cx| {
                    weak.update(cx, |this, cx| {
                        let _ = this.service.drain_subscriber(&this.subscriber);
                        let locked = !is_unlocked(&this.service);
                        if this
                            .service
                            .workspace_thread_by_id(&this.thread_id)
                            .is_none()
                            || (locked && !this.editor.read(cx).has_local_work(cx))
                        {
                            this.close_now(w, cx);
                            return false;
                        }
                        if locked && !this.locked_flushed {
                            this.mark_locked_flushed(cx);
                            cx.defer_in(w, |_, win, cx| flush_locked_window_surface(win, cx));
                        }
                        cx.notify();
                        true
                    })
                });
                if !matches!(keep, Ok(Ok(true))) {
                    break;
                }
            }
        });
        w.focus(&input.focus_handle(cx), cx);
        let mut subs = vec![close_sub, bounds_sub];
        if let Some(dir) = spec.frame_data_dir.clone() {
            subs.extend(attach_window_frame_debounced_quit(
                dir,
                POPOUT_WINDOW_FRAME,
                w,
                cx,
            ));
        }
        Self {
            service: spec.service,
            thread_id: spec.thread_id,
            parent_window_id: spec.parent_window_id,
            parent_entity: spec.parent_entity,
            parent_handle: spec.parent_handle,
            frame_data_dir: spec.frame_data_dir,
            closed_cleanly: false,
            focus_handle: cx.focus_handle(),
            editor,
            last_title,
            locked_flushed: false,
            scroller,
            expanded_traces: BTreeSet::new(),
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
    fn close_now(&mut self, w: &mut Window, cx: &mut App) {
        self.closed_cleanly = true;
        set_pending_dock(&self.thread_id, false, cx);
        self._stream_task = None;
        w.remove_window();
    }
    fn finish_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.closed_cleanly = true;
        let frame = PersistedWindowFrame::capture_windowed(w, cx);
        let pos = self.scroller.position(cx);
        let my_id = w.window_handle().window_id();
        let rem = PopOutGlobal::with_mut(cx, |g, _| {
            g.ret_scrolls.insert(self.thread_id.clone(), pos);
            (g.entries.get(&self.thread_id)?.window_id == my_id)
                .then(|| g.entries.remove(&self.thread_id))
                .flatten()
        })
        .flatten();
        let dir = rem
            .as_ref()
            .and_then(|e| e.frame_data_dir.as_ref())
            .or(self.frame_data_dir.as_ref());
        if let (Some(d), Some(f)) = (
            dir,
            frame.or_else(|| rem.as_ref().and_then(|e| e.last_frame.clone())),
        ) {
            save_window_frame_atomic(d, POPOUT_WINDOW_FRAME, &f);
        }
        self._stream_task = None;
    }
    fn request_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        set_pending_dock(&self.thread_id, false, cx);
        if self.closed_cleanly {
            return true;
        }
        if !is_unlocked(&self.service) && self.editor.read(cx).has_local_work(cx) {
            return false;
        }
        if !self.editor.update(cx, |e, cx| e.close(w, cx)) {
            return false;
        }
        self.finish_close(w, cx);
        notify_parent(self.parent_entity.clone(), cx);
        true
    }
    fn close_for_dock(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closed_cleanly
            || PopOutGlobal::is_quitting(cx)
            || !is_unlocked(&self.service)
            || !self.editor.update(cx, |e, cx| e.close_for_dock(w, cx))
        {
            return false;
        }
        self.finish_close(w, cx);
        true
    }
    fn dock_self(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.close_for_dock(w, cx) {
            return;
        }
        // Reopen before removing the last window so Windows and Linux stay running.
        let reopened = ensure_main_for_dock(&self.service, &self.thread_id, cx);
        w.remove_window();
        if !reopened {
            focus_in_main(
                self.service.clone(),
                self.parent_handle,
                self.parent_entity.clone(),
                self.thread_id.clone(),
                cx,
            );
        }
    }
    fn remember_frame(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = PersistedWindowFrame::capture_windowed(w, cx) {
            PopOutGlobal::with_mut(cx, |g, _| {
                if let Some(e) = g.entries.get_mut(&self.thread_id) {
                    e.last_frame = Some(f);
                }
            });
        }
    }
    fn posture_badge(&self, t: &ConversationThread) -> (String, PrivacyBadgeTone) {
        let snap = self.service.snapshot().ok();
        let off = snap.as_ref().is_some_and(|s| s.offline_session_enforced);
        let prof = snap.map_or(SecurityProfile::LocalOnly, |s| s.security_profile);
        super::build_posture_summary_for(
            Some(t),
            None,
            prof,
            off,
            &self.service.door_gateway_snapshot(),
            false,
        )
    }
    fn dock_btn(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        kind: Btn,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        Btn::act(
            id,
            lbl,
            kind,
            cx.listener(|this, _, w, cx| this.dock_self(w, cx)),
        )
    }
    fn rev_notice(
        &self,
        ids: (&'static str, &'static str),
        title: &'static str,
        body: String,
        kind: Btn,
        extra: Option<gpui_kit::component::button::Button>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ret = self.dock_btn(ids.1, "Return to Chat", kind, cx);
        let act = match extra {
            Some(b) => Btn::pair(ret, b).into_any_element(),
            None => ret.into_any_element(),
        };
        div()
            .px_3()
            .pt_2()
            .child(banner(NoticeTone::SecurityOrange, title, Some(body), Some(act), cx).id(ids.0))
            .into_any_element()
    }

    fn render_notices(
        &self,
        t: &Arc<ConversationThread>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let pending = if let Some(p) = &t.cloud_inspector
            && t.pending_cloud_prompt.is_some()
        {
            Some(format!(
                "Folder disclosure required before sending excerpts to {} ({}).",
                p.provider_name, p.destination_host
            ))
        } else if let AgentRunState::AwaitingApproval { reason } = &t.run_state {
            Some(reason.clone())
        } else {
            t.pending_mode_upgrade_prompt.clone()
        };
        if let Some(detail) = pending {
            let rev = t.clone();
            let cancel = Btn::ghost(
                "popout-chat-review-cancel-btn",
                "Cancel",
                cx.listener(move |this, _, _, cx| {
                    this.status_notice = this.service.workspace_cancel_review_if_current(&rev);
                    cx.notify();
                }),
            );
            out.push(self.rev_notice(
                (
                    "popout-chat-pending-review-bar",
                    "popout-chat-review-return-btn",
                ),
                "Return to Chat to review this request",
                detail,
                Btn::Primary,
                Some(cancel),
                cx,
            ));
        }
        match &t.run_state {
            AgentRunState::NeedsReview { reason } => out.push(self.rev_notice(
                (
                    "popout-chat-needs-review-bar",
                    "popout-chat-needs-review-return-btn",
                ),
                "Needs review",
                reason.clone(),
                Btn::Ghost,
                None,
                cx,
            )),
            AgentRunState::ReviewReady => out.push(self.rev_notice(
                (
                    "popout-chat-review-ready-bar",
                    "popout-chat-review-ready-return-btn",
                ),
                "Return to Chat to review staged edits",
                "Proposed file changes have not been written to disk yet.".into(),
                Btn::Primary,
                None,
                cx,
            )),
            _ => {}
        }
        if let Some((_, msg)) = &self.status_notice {
            out.push(
                PostureBanner::new(NoticeTone::SecurityOrange, "Chat Notice")
                    .body(*msg)
                    .padded(cx),
            );
        }
        if let Some(act) = chat_activity_label(&t.run_state, "Applying reviewed changes...") {
            out.push(
                div()
                    .px_3()
                    .pt_2()
                    .child(render_running_activity_bar(
                        "popout-chat-running-bar",
                        act,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        out
    }

    fn render_transcript(
        &self,
        t: &Arc<ConversationThread>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let area = v_flex()
            .id("popout-chat-transcript")
            .size_full()
            .min_h_0()
            .min_w_0()
            .p_3()
            .overflow_hidden();
        if t.messages.is_empty() {
            let empty = "Popped-out conversation stays bound to this thread even when the main \
window switches chats or spheres.";
            return area
                .items_center()
                .justify_center()
                .child(UiSurface::quiet(empty, cx));
        }
        let (tr, exp, weak, sc) = (
            t.clone(),
            self.expanded_traces.clone(),
            cx.weak_entity(),
            self.scroller.state.clone(),
        );
        let wh = weak.clone();
        let links = MessageLinks {
            service: self.service.clone(),
            window_id: self.parent_window_id.clone(),
            hover: Arc::new(move |href, _, cx| {
                let next = href.cloned();
                let _ = wh.update(cx, |this, cx| {
                    if this.hovered_link != next {
                        this.hovered_link = next;
                        cx.notify();
                    }
                });
            }),
        };
        area.child(render_message_scroller(
            "popout-chat-message-scroller",
            sc,
            move |ix, _, cx| {
                let Some(msg) = tr.messages.get(ix) else {
                    return div().into_any_element();
                };
                let mid = msg.id;
                let trace = (msg.role != "user")
                    .then(|| tr.work_traces.get(&mid))
                    .flatten()
                    .filter(|w| w.has_visible_work())
                    .map(|w| {
                        let wk = weak.clone();
                        render_work_trace_section(
                            "popout",
                            mid,
                            w,
                            exp.contains(&mid),
                            move |_, _, cx| {
                                let _ = wk.update(cx, |this, cx| {
                                    if !this.expanded_traces.remove(&mid) {
                                        this.expanded_traces.insert(mid);
                                    }
                                    this.scroller
                                        .state
                                        .update(cx, |s, cx| s.remeasure_items(ix..ix + 1, cx));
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
                    trace.or_else(|| sent_files(&tr, msg, cx)),
                    links.clone(),
                    cx,
                )
            },
        ))
    }
}

impl Focusable for PopOutChatWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PopOutChatWindow {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.remember_frame(w, cx);
        if !is_unlocked(&self.service) {
            self.status_notice = None;
            self.expanded_traces.clear();
            set_pending_dock(&self.thread_id, false, cx);
            if self.editor.read(cx).has_local_work(cx) {
                if !self.locked_flushed || self.last_title != "Cloak" {
                    self.last_title = "Cloak".into();
                    w.set_window_title("Cloak");
                    cx.defer_in(w, |this, win, cx| {
                        if !is_unlocked(&this.service) && !this.locked_flushed {
                            this.locked_flushed = true;
                            flush_locked_window_surface(win, cx);
                        }
                    });
                }
                return v_flex()
                    .id("popout-chat-locked")
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .bg(cx.theme().background)
                    .text_color(cx.theme().muted_foreground)
                    .child("Cloak is locked")
                    .child(Btn::act(
                        "popout-open-cloak",
                        "Open Cloak",
                        Btn::Primary,
                        |_, w, cx| w.dispatch_action(Box::new(FocusMainWindow), cx),
                    ));
            }
            self.close_now(w, cx);
            return div().id("popout-chat-locked").size_full();
        }
        self.locked_flushed = false;
        let Some(t) = self.service.workspace_thread_by_id(&self.thread_id) else {
            self.close_now(w, cx);
            return div().id("popout-chat-closed").size_full();
        };
        if self
            .status_notice
            .as_ref()
            .is_some_and(|(o, _)| !Arc::ptr_eq(o, &t))
        {
            self.status_notice = None;
        }
        let desired = format!("Cloak · {}", Format::end_truncate(&t.title, 44));
        if self.last_title != desired {
            self.last_title = desired.clone();
            w.set_window_title(&desired);
        }
        self.scroller.sync(&t.messages, t.messages.len(), None, cx);
        let (plbl, ptone) = self.posture_badge(&t);
        let (paranoid, saving) = (
            self.service.workspace_agent_snapshot().paranoid_mode,
            t.saved,
        );
        let hk = crate::spheres::settings::shortcut_display_for(
            &self.parent_window_id,
            &self.service.db_path(),
            "pop_out_chat",
            cx,
        );
        let save_btn = Btn::of(
            "popout-chat-save-toggle",
            Format::pick(saving, "Turn off saving", "Save"),
            Btn::Ghost,
            paranoid,
            cx.listener(move |this, _, w, cx| {
                this.editor
                    .update(cx, |e, cx| e.set_saved(&this.thread_id, !saving, w, cx));
                cx.notify();
            }),
        );
        let dock_btn = self
            .dock_btn(
                "popout-chat-dock-btn",
                format!("Return ({hk})"),
                Btn::Ghost,
                cx,
            )
            .tooltip("Return this conversation to the main window");
        let toolbar = UiSurface::bar()
            .id("popout-chat-toolbar")
            .px_3()
            .py_2()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                UiSurface::row_wrap()
                    .gap_2()
                    .child(UiSurface::heading_sm(Format::end_truncate(&t.title, 34)))
                    .child(StatusPill::privacy(plbl, ptone, cx)),
            )
            .child(Btn::pair(save_btn, dock_btn));
        let composer = div()
            .id("popout-chat-composer")
            .w_full()
            .min_w_0()
            .p_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(self.editor.clone());
        let (notices, transcript) = (self.render_notices(&t, cx), self.render_transcript(&t, cx));
        let pad_top = cloak_platform::PlatformCapabilities::current().transparent_titlebar
            && !w.is_fullscreen();
        StreamWorkbench::new("popout-chat-window-root")
            .header(toolbar)
            .notices(notices)
            .stream_body(transcript)
            .maybe_link_preview(
                "popout-link-hover-preview",
                "Link",
                self.hovered_link.as_deref(),
                cx,
            )
            .composer(composer)
            .render(cx)
            .when(pad_top, |r| r.pt(px(32.)))
            .on_action(cx.listener(|this, _: &TogglePopOutChat, w, cx| {
                this.dock_self(w, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, w, cx| {
                if this.request_close(w, cx) {
                    w.remove_window();
                }
            }))
            .track_focus(&self.focus_handle)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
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
                    this.dock_self(w, cx);
                }
            }))
    }
}
