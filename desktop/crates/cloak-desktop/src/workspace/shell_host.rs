use super::WorkspaceWindow;
use crate::shared_shell::{ShellHandle, ShellHost};
use crate::spheres::chat::popout::{self, PopOutCommand, PopOutHost};
use crate::spheres::settings::SettingsAnchor;
use cloak_desktop_service::DesktopService;
use cloak_platform::TrayAction;
use cloak_platform::chrome::CloakDestination;
use gpui_kit::{AnyWindowHandle, App, AppContext, Context, WeakEntity, Window};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

const STREAM_NOTIFY_COALESCE_INTERVAL: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EventNotify {
    None,
    Coalescable,
    Immediate,
}

impl EventNotify {
    pub(super) fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Immediate, _) | (_, Self::Immediate) => Self::Immediate,
            (Self::Coalescable, _) | (_, Self::Coalescable) => Self::Coalescable,
            (Self::None, Self::None) => Self::None,
        }
    }
}

impl WorkspaceWindow {
    pub(super) fn is_active_streaming_thread(&self, tid: &str) -> bool {
        self.service.workspace_thread_by_id(tid).is_some_and(|t| {
            t.run_state.is_active() && t.messages.last().is_some_and(|m| m.streaming)
        })
    }

    pub(super) fn dispatch_service_notify(&mut self, notify: EventNotify, cx: &mut Context<Self>) {
        match notify {
            EventNotify::None => {}
            EventNotify::Immediate => {
                self.workspace_notify_task = None;
                self.last_workspace_notify = Some(Instant::now());
                cx.notify();
            }
            EventNotify::Coalescable => {
                let now = Instant::now();
                let wait = self.last_workspace_notify.and_then(|last| {
                    STREAM_NOTIFY_COALESCE_INTERVAL
                        .checked_sub(now.saturating_duration_since(last))
                        .filter(|rem| !rem.is_zero())
                });
                if let Some(rem) = wait {
                    if self.workspace_notify_task.is_none() {
                        self.workspace_notify_task = Some(cx.spawn(async move |weak, cx| {
                            cx.background_executor().timer(rem).await;
                            let _ = weak.update(cx, |this, cx| {
                                this.workspace_notify_task = None;
                                this.last_workspace_notify = Some(Instant::now());
                                cx.notify();
                            });
                        }));
                    }
                } else {
                    self.workspace_notify_task = None;
                    self.last_workspace_notify = Some(now);
                    cx.notify();
                }
            }
        }
    }
}

// Navigation reads the current page for history. Let the page finish its click handler first.
fn defer_navigation(
    host: &WeakEntity<WorkspaceWindow>,
    w: &mut Window,
    cx: &mut App,
    navigate: impl FnOnce(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) + 'static,
) {
    let host = host.clone();
    w.defer(cx, move |w, cx| {
        let _ = host.update(cx, |ws, cx| navigate(ws, w, cx));
    });
}

impl ShellHost for WeakEntity<WorkspaceWindow> {
    #[cfg(feature = "pack-regents-network")]
    fn tab_marker(
        &self,
        id: &str,
        label: &str,
        group: &'static str,
        current: bool,
        cx: &App,
    ) -> Option<gpui_kit::AnyElement> {
        self.upgrade()?
            .read(cx)
            .voice_ring(id, label, group, true, current, cx)
    }

    #[cfg(feature = "pack-work-markets")]
    fn is_alive(&self) -> bool {
        self.upgrade().is_some()
    }

    #[cfg(feature = "pack-work-markets")]
    fn sphere_visible(&self, sphere: crate::state::CloakSphere, cx: &App) -> Option<bool> {
        let ws = self.upgrade()?;
        let w = ws.read(cx);
        Some(w.active_sphere == sphere && !w.help_open)
    }

    #[cfg(any(feature = "pack-work-markets", feature = "pack-regents-network"))]
    fn is_break_ui_active(&self, cx: &App) -> Option<bool> {
        Some(self.upgrade()?.read(cx).is_any_break_ui_active(cx))
    }

    fn show_agent_tooltips(&self, cx: &mut App) -> bool {
        self.upgrade().is_some_and(|ws| {
            let w = ws.read(cx);
            let (id, db) = (w.window_id.clone(), w.service.db_path());
            WorkspaceWindow::settings_show_agent_tooltips_for(&id, &db, cx)
        })
    }

    fn pinned_sphere_apps(&self, cx: &App) -> BTreeSet<String> {
        self.read_with(cx, |ws, cx| ws.command_wheel_state(cx).pinned_sphere_apps)
            .unwrap_or_default()
    }

    fn toggle_sphere_pin(&self, key: String, cx: &mut App) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| ws.toggle_sphere_pin(key, cx));
        }
    }

    #[cfg(any(
        feature = "pack-work-markets",
        feature = "pack-p2p-serving",
        feature = "pack-regents-network"
    ))]
    fn select_sphere(&self, sphere: crate::state::CloakSphere, w: &mut Window, cx: &mut App) {
        defer_navigation(self, w, cx, move |ws, w, cx| {
            ws.select_sphere(sphere, w, cx)
        });
    }

    fn record_sub_navigation(&self, prev: CloakDestination, next: CloakDestination, cx: &mut App) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| ws.record_sub_navigation(prev, next, cx));
        }
    }

    fn navigate_with_return(
        &self,
        label: &'static str,
        return_dest: CloakDestination,
        target: CloakDestination,
        w: &mut Window,
        cx: &mut App,
    ) {
        defer_navigation(self, w, cx, move |ws, w, cx| {
            ws.navigate_with_return(label, return_dest, target, w, cx)
        });
    }

    fn open_settings_slug(&self, slug: &'static str, w: &mut Window, cx: &mut App) {
        if let Some(anchor) = SettingsAnchor::from_slug(slug) {
            defer_navigation(self, w, cx, move |ws, w, cx| {
                ws.open_settings_at(anchor, w, cx);
            });
        }
    }

    #[cfg(feature = "pack-p2p-serving")]
    fn open_local_models_with_return(
        &self,
        label: &'static str,
        return_url: &'static str,
        w: &mut Window,
        cx: &mut App,
    ) {
        defer_navigation(self, w, cx, move |ws, w, cx| {
            ws.open_local_models_with_return(label, return_url, w, cx)
        });
    }

    #[cfg(feature = "pack-science-notebooks")]
    fn stage_pending_notebook_target(&self, doc_id: Option<String>, cx: &mut App) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| ws.stage_pending_notebook_target(doc_id, cx));
        }
    }

    #[cfg(feature = "pack-work-markets")]
    fn activate_work_draft_if_eligible(&self, w: &mut Window, cx: &mut App) -> bool {
        if !self
            .read_with(cx, |ws, cx| ws.should_activate_taskmarket_draft(cx))
            .unwrap_or(false)
        {
            return false;
        }
        self.select_sphere(crate::state::CloakSphere::Chat, w, cx);
        true
    }

    #[cfg(feature = "pack-regents-network")]
    fn open_local_chat_draft_with_return(
        &self,
        thread_title: String,
        draft: String,
        return_dest: CloakDestination,
        w: &mut Window,
        cx: &mut App,
    ) -> Result<(), &'static str> {
        let Some(ws) = self.upgrade() else {
            return Err("Main window is unavailable.");
        };
        ws.update(cx, |ws, cx| {
            ws.open_page_draft(thread_title, draft, return_dest, w, cx)
        })
    }
}

impl WorkspaceWindow {
    fn open_page_draft(
        &mut self,
        thread_title: String,
        draft: String,
        return_dest: CloakDestination,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if self.is_any_break_ui_active(cx) {
            return Err("Exit preview mode first.");
        }
        self.saved_work.update(cx, |e, cx| e.sync(w, cx));
        let new_id = self
            .service
            .workspace_open_local_draft(&thread_title, &draft)
            .ok_or("Unlock Cloak to start a chat.")?;
        self.bind_chat_thread(&new_id, w, cx);
        if !self.navigate_destination(
            CloakDestination::Chat {
                item_id: Some(new_id),
            },
            w,
            cx,
        ) {
            return Err("Your draft is in Chat.");
        }
        self.return_link = Some((thread_title, return_dest));
        Ok(())
    }

    /// Only the public page label and bundled guide copy go into this unsent draft.
    pub(super) fn ask_about_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let dest = self.current_destination(cx);
        let label = crate::router::destination_back_label(&dest, None);
        let subject = label.rsplit(" · ").next().unwrap_or(&label);
        let mut draft = format!(
            "How do I get started with {label} in Cloak? Mention any costs or data sharing. Flag anything you can’t verify."
        );
        if let Some(hit) = self.help_catalog.search(subject).first()
            && let Some(excerpt) = hit.matched_snippet.as_deref()
            && excerpt.to_lowercase().contains(&subject.to_lowercase())
        {
            draft.push_str("\n\nFrom the Cloak Guide\n");
            draft.push_str(excerpt);
        }
        self.agents_popover_open = false;
        if let Err(reason) = self.open_page_draft(label, draft, dest, w, cx) {
            self.push_session_notice(reason.into(), cx);
        }
    }

    pub(crate) fn shell_handle(&self, cx: &Context<Self>) -> ShellHandle {
        Rc::new(cx.weak_entity())
    }

    pub(crate) fn toggle_sphere_pin(&mut self, key: String, cx: &mut Context<Self>) {
        let mut pins = self.command_wheel_state(cx).pinned_sphere_apps;
        let pinned = !pins.remove(&key);
        if pinned {
            pins.insert(key);
        }
        let hidden = self.settings_hidden_spheres(cx);
        self.set_command_wheel_sidebar_visibility(hidden, pins, cx);
        self.play_feedback(
            cloak_platform::interaction_sound::InteractionSound::toggle(pinned),
            cx,
        );
    }

    pub(crate) fn execute_popout_command(
        &mut self,
        cmd: PopOutCommand,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return false;
        }
        let (tid, dock) = match cmd {
            PopOutCommand::Dock(t) => (t, true),
            PopOutCommand::PopOutOrFocus(t) => (t, false),
            PopOutCommand::ToggleActive => {
                let t = self.service.workspace_agent_snapshot().active_thread_id;
                if t.is_empty() {
                    return false;
                }
                let d = popout::is_thread_popped_out(&t, cx);
                (t, d)
            }
        };
        if dock {
            self.dock_popout_from_main(&tid, w, cx)
        } else {
            self.popout_or_focus_thread(&tid, w, cx)
        }
    }

    fn dock_popout_from_main(
        &mut self,
        tid: &str,
        main_w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !popout::close_popout_for_main_dock(tid, main_w, cx) {
            return false;
        }
        self.open_chat_and_focus(tid.to_owned(), main_w, cx);
        main_w.activate_window();
        cx.notify();
        true
    }

    fn popout_or_focus_thread(
        &mut self,
        tid: &str,
        main_w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let host: Rc<dyn PopOutHost> = Rc::new(WorkspacePopOutHost {
            parent_window: cx.weak_entity(),
            parent_handle: main_w.window_handle(),
        });
        let saved_work = self.saved_work.clone();
        popout::open_or_focus_popout(
            (&self.service, tid, self.window_id.clone()),
            host,
            main_w,
            move |w, cx| saved_work.update(cx, |e, cx| e.sync(w, cx)),
            cx,
        )
    }
}

fn ensure_main_window_for_dock(svc: &DesktopService, tid: &str, cx: &mut App) -> bool {
    let reopen = !popout::is_popout_quitting(cx)
        && super::pick_live_workspace_target(cx).is_none()
        && svc.snapshot().is_ok_and(|s| !s.locked)
        && svc.workspace_thread_by_id(tid).is_some();
    if reopen {
        let _ = svc.workspace_select_thread(tid);
        super::dispatch_tray_action_on_app(TrayAction::OpenChat, cx);
    }
    reopen
}

struct WorkspacePopOutHost {
    parent_window: WeakEntity<WorkspaceWindow>,
    parent_handle: AnyWindowHandle,
}

impl PopOutHost for WorkspacePopOutHost {
    #[cfg(feature = "pack-peer-bridge")]
    fn review_children(&self, id: uuid::Uuid, cx: &mut App) {
        let (handle, parent) = (self.parent_handle, self.parent_window.clone());
        cx.defer(move |cx| {
            if popout::is_popout_quitting(cx) {
                return;
            }
            let (h, window) = super::pick_live_workspace_target(cx).unwrap_or((handle, parent));
            let _ = cx.update_window(h, |_, w, cx| {
                let _ = window.update(cx, |ws, cx| {
                    if ws.session.read(cx).locked || ws.is_any_break_ui_active(cx) {
                        return;
                    }
                    w.activate_window();
                    ws.review_child(id, w, cx);
                });
            });
        });
    }

    fn notify_parent(&self, deferred: bool, cx: &mut App) {
        let parent = self.parent_window.clone();
        if !deferred {
            let _ = parent.update(cx, |_, cx| cx.notify());
            return;
        }
        cx.defer(move |cx| {
            if parent.update(cx, |_, cx| cx.notify()).is_err()
                && let Some(live) = super::any_workspace_entity(cx)
            {
                live.update(cx, |_, cx| cx.notify());
            }
        });
    }

    fn ensure_main_for_dock(&self, svc: &DesktopService, tid: &str, cx: &mut App) -> bool {
        ensure_main_window_for_dock(svc, tid, cx)
    }

    fn focus_in_main(&self, svc: &DesktopService, tid: String, cx: &mut App) {
        let (svc, fb_h, fb_e) = (svc.clone(), self.parent_handle, self.parent_window.clone());
        cx.defer(move |cx| {
            if popout::is_popout_quitting(cx) {
                return;
            }
            cx.activate(true);
            let target = super::pick_live_workspace_target(cx)
                .or_else(|| fb_e.upgrade().map(|_| (fb_h, fb_e)));
            let Some((h, ent)) = target else {
                let _ = ensure_main_window_for_dock(&svc, &tid, cx);
                return;
            };
            let _ = cx.update_window(h, |_, w, cx| {
                let _ = ent.update(cx, |ws, cx| {
                    if ws.session.read(cx).locked
                        || ws.service.workspace_thread_by_id(&tid).is_none()
                    {
                        return;
                    }
                    w.activate_window();
                    ws.open_chat_and_focus(tid, w, cx);
                });
            });
        });
    }
}
