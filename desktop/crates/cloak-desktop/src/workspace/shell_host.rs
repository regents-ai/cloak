use super::WorkspaceWindow;
use crate::shared_shell::{ShellHandle, ShellHost};
use crate::spheres::settings::SettingsAnchor;
#[cfg(any(
    feature = "pack-work-markets",
    feature = "pack-p2p-serving",
    feature = "pack-regents-network"
))]
use crate::state::CloakSphere;
use cloak_platform::chrome::CloakDestination;
use gpui_kit::{App, Context, WeakEntity, Window};
use std::collections::BTreeSet;

impl ShellHost for WeakEntity<WorkspaceWindow> {
    #[cfg(feature = "pack-work-markets")]
    fn is_alive(&self) -> bool {
        self.upgrade().is_some()
    }

    #[cfg(feature = "pack-work-markets")]
    fn sphere_visible(&self, sphere: CloakSphere, cx: &App) -> Option<bool> {
        let ws = self.upgrade()?;
        let w = ws.read(cx);
        Some(w.active_sphere == sphere && !w.help_open)
    }

    #[cfg(any(feature = "pack-work-markets", feature = "pack-regents-network"))]
    fn is_break_ui_active(&self, cx: &App) -> Option<bool> {
        Some(self.upgrade()?.read(cx).is_any_break_ui_active(cx))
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
    fn select_sphere(&self, sphere: CloakSphere, w: &mut Window, cx: &mut App) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| ws.select_sphere(sphere, w, cx));
        }
    }

    fn record_sub_navigation(&self, prev: CloakDestination, next: CloakDestination, cx: &mut App) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| ws.record_sub_navigation(prev, next, cx));
        }
    }

    #[cfg(any(
        feature = "pack-work-markets",
        feature = "pack-p2p-serving",
        feature = "pack-science-notebooks"
    ))]
    fn navigate_with_return(
        &self,
        label: &'static str,
        return_dest: CloakDestination,
        target: CloakDestination,
        w: &mut Window,
        cx: &mut App,
    ) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.navigate_with_return(label, return_dest, target, w, cx);
            });
        }
    }

    fn open_settings_slug(&self, slug: &'static str, w: &mut Window, cx: &mut App) {
        if let Some(anchor) = SettingsAnchor::from_slug(slug)
            && let Some(ws) = self.upgrade()
        {
            ws.update(cx, |ws, cx| ws.open_settings_at(anchor, w, cx));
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
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.open_local_models_with_return(label, return_url, w, cx);
            });
        }
    }

    #[cfg(feature = "pack-science-notebooks")]
    fn stage_pending_notebook_target(&self, doc_id: Option<String>, cx: &mut App) {
        if let Some(ws) = self.upgrade() {
            ws.update(cx, |ws, cx| ws.stage_pending_notebook_target(doc_id, cx));
        }
    }

    #[cfg(feature = "pack-work-markets")]
    fn activate_work_draft_if_eligible(&self, w: &mut Window, cx: &mut App) -> bool {
        self.upgrade().is_some_and(|ws| {
            ws.update(cx, |ws, cx| {
                if !ws.should_activate_taskmarket_draft(cx) {
                    return false;
                }
                ws.select_sphere(CloakSphere::Chat, w, cx);
                true
            })
        })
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
            if ws.is_any_break_ui_active(cx) {
                return Err("Exit preview mode first.");
            }
            ws.saved_work.update(cx, |e, cx| e.sync(w, cx));
            let new_id = ws
                .service
                .workspace_open_local_draft(&thread_title, &draft)
                .ok_or("Unlock Cloak to start a chat.")?;
            ws.bind_chat_thread(&new_id, w, cx);
            if !ws.navigate_destination(
                CloakDestination::Chat {
                    item_id: Some(new_id),
                },
                w,
                cx,
            ) {
                return Err("Your draft is in Chat.");
            }
            ws.return_link = Some((thread_title, return_dest));
            Ok(())
        })
    }
}

impl WorkspaceWindow {
    pub(crate) fn shell_handle(&self, cx: &Context<Self>) -> ShellHandle {
        std::rc::Rc::new(cx.weak_entity())
    }

    pub(crate) fn toggle_sphere_pin(&mut self, key: String, cx: &mut Context<Self>) {
        let mut pins = self.command_wheel_state(cx).pinned_sphere_apps;
        if !pins.remove(&key) {
            pins.insert(key);
        }
        let hidden = self.settings_hidden_spheres(cx);
        self.set_command_wheel_sidebar_visibility(hidden, pins, cx);
    }
}
