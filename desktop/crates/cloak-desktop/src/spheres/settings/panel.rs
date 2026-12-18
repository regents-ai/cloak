//! Settings has its own window in the desktop app. Embedded workspaces render the same page inline.
use super::{SettingsGlobal, SettingsSphereSurface, SettingsTab};
use crate::{
    spheres::chat::saved_work::CloseWindow,
    window_frame::{WindowFrameSpec, attach_window_frame_persistence, load_clamped_window_bounds},
    workspace::WorkspaceWindow,
};
use cloak_platform::chrome::SettingsSubRoute;
use gpui_kit::*;

const FRAME: WindowFrameSpec = WindowFrameSpec {
    filename: "settings-window-frame.json",
    min_width: 700.,
    min_height: 480.,
    default_width: 740.,
    default_height: 540.,
};

#[derive(Default, Clone, Copy)]
pub(crate) enum Presentation {
    #[default]
    Inline,
    Closed,
    Opening,
    Open {
        main: AnyWindowHandle,
        panel: AnyWindowHandle,
    },
}

struct SettingsWindow {
    parent: WeakEntity<WorkspaceWindow>,
    _main_closed: Subscription,
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(parent) = self
            .parent
            .upgrade()
            .filter(|p| !p.read(cx).session.read(cx).locked)
        else {
            window.remove_window();
            return div();
        };
        div()
            .size_full()
            .on_action(|_: &CloseWindow, w, _| w.remove_window())
            .child(SettingsSphereSurface { parent })
    }
}

impl WorkspaceWindow {
    /// Native top-level windows own the Settings panel and its placement.
    pub fn enable_settings_window(&mut self) {
        self.settings_presentation = Presentation::Closed;
    }

    pub(crate) fn select_settings_tab(&self, sub: SettingsSubRoute, cx: &mut Context<Self>) {
        self.update_settings_ui(cx, |ui| ui.select_tab(SettingsTab::from_sub_route(sub)));
    }

    pub(crate) fn show_settings_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(self.settings_presentation, Presentation::Inline) {
            return false;
        }
        if self.session.read(cx).locked {
            return true;
        }
        match self.settings_presentation {
            Presentation::Opening => return true,
            Presentation::Open { panel, .. }
                if panel.window_id() == window.window_handle().window_id()
                    || cx
                        .update_window(panel, |_, w, _| w.activate_window())
                        .is_ok() =>
            {
                return true;
            }
            _ => {}
        }
        crate::runtime_packs::RuntimePacksGlobal::bind_window_lifecycle(
            &self.window_id,
            &self.session,
            window,
            cx,
        );
        let main = window.window_handle();
        let dir = self.service.data_dir();
        let (display_id, bounds) = load_clamped_window_bounds(&dir, FRAME, cx);
        let parent = cx.weak_entity();
        self.update_settings_ui(cx, |s| {
            s.d.login_item = cloak_platform::LoginItem::current()
        });
        self.settings_presentation = Presentation::Opening;
        let task = gpui_kit::open_window(
            WindowOptions {
                display_id,
                window_bounds: Some(bounds),
                window_min_size: Some(FRAME.min_size()),
                titlebar: Some(TitlebarOptions {
                    title: Some("Settings".into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            move |w, cx| {
                let panel = w.window_handle();
                let view = cx.new(|cx: &mut Context<SettingsWindow>|{
                    if let Some(workspace) = parent.upgrade() {
                        cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
                    }
                    cx.observe_window_activation(w, |panel, window, cx| {
                        if window.is_window_active() {
                            let _ = panel.parent.update(cx, |ws, cx| {
                                let login = cloak_platform::LoginItem::current();
                                ws.update_settings_ui(cx, |s| s.d.login_item = login);
                            });
                        }
                    }).detach();
                    let main_closed = cx.on_window_closed(move |cx, closed| {
                        if closed == main.window_id() {
                            let _ = cx.update_window(panel, |_, w, _| w.remove_window());
                        }
                    });
                    let owner = parent.clone();
                    cx.on_release(move |_, cx| {
                        let _ = owner.update(cx, |ws, cx| {
                            if matches!(ws.settings_presentation, Presentation::Open { panel: current, .. }
                                if current.window_id() == panel.window_id()) {
                                ws.settings_presentation = Presentation::Closed;
                                SettingsGlobal::unmount_panel(&ws.window_id, cx);
                            }
                        });
                    }).detach();
                    SettingsWindow { parent, _main_closed: main_closed }
                });
                attach_window_frame_persistence(&view, dir, FRAME, w, cx);
                view
            },
        );
        cx.spawn(async move |owner, cx| {
            let opened = task.await;
            let _ = owner.update(cx, |ws, cx| match opened {
                Ok((panel, _)) => {
                    ws.settings_presentation = Presentation::Open { main, panel };
                    if ws.session.read(cx).locked {
                        ws.close_settings_window(cx);
                    } else {
                        let focus =
                            SettingsGlobal::ensure(&ws.window_id, &ws.service.db_path(), cx)
                                .0
                                .focus_handle
                                .clone();
                        let _ = cx.update_window(panel, |_, w, cx| {
                            w.focus(&focus, cx);
                            w.activate_window();
                        });
                    }
                }
                Err(_) => {
                    ws.settings_presentation = Presentation::Closed;
                    let _ = cx.update_window(main, |_, w, cx| {
                        w.prompt(
                            PromptLevel::Warning,
                            "Couldn’t open Settings",
                            None,
                            &["OK"],
                            cx,
                        )
                    });
                }
            });
        })
        .detach();
        true
    }

    // Actions launched from a separate Settings pane must use the workspace's
    // focus, navigation history and overlay host.
    pub(crate) fn in_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if let Presentation::Open { main, panel } = self.settings_presentation
            && panel.window_id() == window.window_handle().window_id()
        {
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = cx.update_window(main, |_, w, cx| {
                    w.activate_window();
                    let _ = owner.update(cx, |ws, cx| action(ws, w, cx));
                });
            });
        } else {
            action(self, window, cx);
        }
    }

    pub(crate) fn close_settings_window(&self, cx: &mut App) {
        if let Presentation::Open { panel, .. } = self.settings_presentation {
            cx.defer(move |cx| {
                let _ = cx.update_window(panel, |_, w, _| w.remove_window());
            });
        }
    }
}
