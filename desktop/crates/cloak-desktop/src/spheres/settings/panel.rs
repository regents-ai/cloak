//! Settings has its own window in the desktop app. Embedded workspaces render the same page inline.
use super::schema::{SIDEBAR_GROUPS, tab_meta};
use super::{SettingsGlobal, SettingsSphereSurface};
use crate::shared_shell::CloseWindow;
use crate::shared_shell::window_frame::{
    PersistedWindowFrame, WindowFrameSpec, attach_window_frame_persistence,
    load_clamped_window_bounds, save_window_frame_atomic,
};
use crate::workspace::WorkspaceWindow;
use cloak_platform::chrome::{CloakDestination, SettingsSubRoute};
use cloak_ui_kit::{BrandMark, NavRow, NoticeTone, StatusPill};
use gpui_kit::*;
use std::path::PathBuf;

const FRAME: WindowFrameSpec = WindowFrameSpec {
    filename: "settings-window-frame.json",
    min_width: 780.,
    min_height: 540.,
    default_width: 820.,
    default_height: 600.,
};

#[derive(Default, Clone, Copy)]
pub(crate) enum Presentation {
    #[default]
    Inline,
    Closed,
    AfterUnlock,
    Opening {
        main: AnyWindowHandle,
    },
    Open {
        main: AnyWindowHandle,
        panel: AnyWindowHandle,
    },
}

struct SettingsWindow {
    parent: WeakEntity<WorkspaceWindow>,
    main: AnyWindowHandle,
    frame_dir: PathBuf,
    closing: bool,
    _win_closed: Subscription,
    _frame_subs: Vec<Subscription>,
}

impl Render for SettingsWindow {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let my_id = w.window_handle().window_id();
        let parent = (!self.closing && cx.windows().contains(&self.main))
            .then(|| self.parent.upgrade())
            .flatten()
            .filter(|p| {
                let ws = p.read(cx);
                !ws.session.read(cx).locked
                    && match ws.settings_presentation {
                        Presentation::Opening { main } => main == self.main,
                        Presentation::Open { main, panel } => {
                            main == self.main && panel.window_id() == my_id
                        }
                        Presentation::Inline | Presentation::Closed | Presentation::AfterUnlock => {
                            false
                        }
                    }
            });
        let Some(parent) = parent else {
            self.closing = true;
            w.remove_window();
            return div();
        };
        let door = parent.read(cx).service.door_gateway_snapshot();
        div()
            .size_full()
            .on_action(cx.listener(|this, _: &CloseWindow, w, cx| {
                if let Some(frame) = PersistedWindowFrame::capture_windowed(w, cx) {
                    save_window_frame_atomic(&this.frame_dir, FRAME, &frame);
                }
                w.remove_window();
            }))
            .child(SettingsSphereSurface { parent, door })
    }
}

impl WorkspaceWindow {
    pub fn enable_settings_window(&mut self) {
        self.settings_presentation = Presentation::Closed;
    }

    pub(super) fn is_detached_settings_window(&self, w: &Window) -> bool {
        match self.settings_presentation {
            Presentation::Opening { main } => main.window_id() != w.window_handle().window_id(),
            Presentation::Open { panel, .. } => panel.window_id() == w.window_handle().window_id(),
            Presentation::Inline | Presentation::Closed | Presentation::AfterUnlock => false,
        }
    }

    fn detach_panel(&mut self, panel_id: WindowId, cx: &mut Context<Self>) {
        if matches!(
            self.settings_presentation,
            Presentation::Open { panel, .. } if panel.window_id() == panel_id
        ) {
            self.settings_presentation = Presentation::Closed;
        }
        SettingsGlobal::unmount_panel(&self.window_id, Some(panel_id), cx);
    }

    pub(crate) fn mark_shortcuts_seen_if_needed(
        &self,
        tab: SettingsSubRoute,
        cx: &mut Context<Self>,
    ) {
        if tab != SettingsSubRoute::Shortcuts {
            return;
        }
        let db = self.service.db_path();
        if self.service.has_external_readonly_host()
            || self.is_any_break_ui_active(cx)
            || SettingsGlobal::has_load_error(&db, cx)
            || SettingsGlobal::ensure(&self.window_id, &db, cx)
                .1
                .shortcuts_seen
        {
            return;
        }
        let _ = SettingsGlobal::mutate_both_checked(&self.window_id, &db, cx, |_, prefs| {
            if prefs.shortcuts_seen {
                return ((), false);
            }
            prefs.shortcuts_seen = true;
            ((), true)
        });
    }

    pub(crate) fn open_settings_tab_from_ui(
        &mut self,
        tab: SettingsSubRoute,
        cx: &mut Context<Self>,
    ) {
        let prev = SettingsGlobal::win(cx, &self.window_id)
            .map(|s| s.active_tab)
            .unwrap_or(SettingsSubRoute::General);
        self.update_settings_ui(cx, |s| s.select_tab(tab));
        self.mark_shortcuts_seen_if_needed(tab, cx);
        if matches!(self.settings_presentation, Presentation::Inline) && prev != tab {
            self.record_sub_navigation(
                CloakDestination::Settings { sub: prev },
                CloakDestination::Settings { sub: tab },
                cx,
            );
        }
    }

    pub(crate) fn select_settings_tab(&self, sub: SettingsSubRoute, cx: &mut Context<Self>) {
        self.update_settings_ui(cx, |s| s.select_tab(sub));
        self.mark_shortcuts_seen_if_needed(sub, cx);
    }

    pub(crate) fn show_settings_window(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.settings_presentation, Presentation::Inline) {
            return false;
        }
        if self.session.read(cx).locked {
            return true;
        }
        match self.settings_presentation {
            Presentation::Opening { .. } => return true,
            Presentation::Open { panel, .. }
                if panel.window_id() == w.window_handle().window_id()
                    || cx
                        .update_window(panel, |_, w, _| w.activate_window())
                        .is_ok() =>
            {
                return true;
            }
            Presentation::Open { panel, .. } => {
                SettingsGlobal::unmount_panel(&self.window_id, Some(panel.window_id()), cx);
            }
            _ => {}
        }
        crate::runtime_packs::RuntimePacksGlobal::bind_window_lifecycle(
            &self.window_id,
            &self.session,
            w,
            cx,
        );
        let (main, dir, parent) = (w.window_handle(), self.service.data_dir(), cx.weak_entity());
        let (display_id, bounds) = load_clamped_window_bounds(&dir, FRAME, cx);
        self.update_settings_ui(cx, |s| s.login_item = cloak_platform::LoginItem::current());
        self.settings_presentation = Presentation::Opening { main };
        let opts = WindowOptions {
            display_id,
            window_bounds: Some(bounds),
            window_min_size: Some(FRAME.min_size()),
            titlebar: Some(TitlebarOptions {
                title: Some("Settings".into()),
                appears_transparent: self.service.platform_capabilities().transparent_titlebar,
                ..Default::default()
            }),
            ..Default::default()
        };
        let task = gpui_kit::open_window(opts, cx, move |w, cx| {
            let panel = w.window_handle();
            let panel_id = panel.window_id();
            cx.new(|cx: &mut Context<SettingsWindow>| {
                if let Some(ws) = parent.upgrade() {
                    cx.observe(&ws, |_, _, cx| cx.notify()).detach();
                }
                cx.observe_window_activation(w, |p, w, cx| {
                    if !w.is_window_active() {
                        let _ = p
                            .parent
                            .update(cx, |ws, cx| ws.cancel_shortcut_recording(cx));
                    } else if !p.closing && cx.windows().contains(&p.main) {
                        let _ = p.parent.update(cx, |ws, cx| {
                            let l = cloak_platform::LoginItem::current();
                            ws.update_settings_ui(cx, |s| s.login_item = l);
                        });
                    }
                })
                .detach();
                let owner_close = parent.clone();
                let win_closed = cx.on_window_closed(move |cx, closed| {
                    if closed == main.window_id() {
                        cx.defer(move |cx| {
                            let _ = cx.update_window(panel, |_, w, _| w.remove_window());
                        });
                    } else if closed == panel_id {
                        let _ = owner_close.update(cx, |ws, cx| ws.detach_panel(panel_id, cx));
                    }
                });
                let owner_release = parent.clone();
                cx.on_release(move |_, cx| {
                    let _ = owner_release.update(cx, |ws, cx| ws.detach_panel(panel_id, cx));
                })
                .detach();
                let frame_subs = attach_window_frame_persistence(dir.clone(), FRAME, w, cx);
                SettingsWindow {
                    parent,
                    main,
                    frame_dir: dir,
                    closing: false,
                    _win_closed: win_closed,
                    _frame_subs: frame_subs,
                }
            })
        });
        cx.spawn(async move |owner, cx| {
            let opened = task.await;
            let panel_if_ok = opened.as_ref().ok().map(|(panel, _)| *panel);
            let updated = owner.update(cx, |ws, cx| {
                let opening_this = matches!(
                    ws.settings_presentation,
                    Presentation::Opening { main: m } if m == main
                );
                match opened {
                    Ok((panel, _)) => {
                        let main_live = cx.windows().contains(&main);
                        let panel_live = cx.windows().contains(&panel);
                        if !main_live || !panel_live || ws.session.read(cx).locked || !opening_this
                        {
                            if opening_this {
                                ws.settings_presentation = Presentation::Closed;
                            }
                            if panel_live {
                                cx.defer(move |cx| {
                                    let _ = cx.update_window(panel, |_, w, _| w.remove_window());
                                });
                            }
                            SettingsGlobal::unmount_panel(
                                &ws.window_id,
                                Some(panel.window_id()),
                                cx,
                            );
                            return;
                        }
                        ws.settings_presentation = Presentation::Open { main, panel };
                        let focus = ws.settings_entry(cx).0.focus_handle.clone();
                        let _ = cx.update_window(panel, |_, w, cx| {
                            w.focus(&focus, cx);
                            w.activate_window();
                        });
                    }
                    Err(_) => {
                        if opening_this {
                            ws.settings_presentation = Presentation::Closed;
                        }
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
                }
            });
            if updated.is_err()
                && let Some(panel) = panel_if_ok
            {
                let _ = cx.update_window(panel, |_, w, _| w.remove_window());
            }
        })
        .detach();
        true
    }

    pub(crate) fn in_workspace(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if let Presentation::Open { main, panel } = self.settings_presentation
            && panel.window_id() == w.window_handle().window_id()
        {
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = cx.update_window(main, |_, w, cx| {
                    w.activate_window();
                    let _ = owner.update(cx, |ws, cx| action(ws, w, cx));
                });
            });
        } else {
            action(self, w, cx);
        }
    }

    pub(super) fn render_tab_nav(
        &self,
        active: SettingsSubRoute,
        query: &str,
        shortcuts_new: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, usize) {
        let (mut items, mut index) = (Vec::new(), 0);
        for (g, group) in SIDEBAR_GROUPS.iter().enumerate() {
            if g > 0 {
                items.push(
                    div()
                        .h(px(1.))
                        .my(px(7.))
                        .mx_2()
                        .flex_shrink_0()
                        .bg(cloak_ui_kit::ThemeTokens::of(cx).divider)
                        .into_any_element(),
                );
            }
            for &tab in *group {
                if active == tab {
                    index = items.len();
                }
                let meta = tab_meta(tab);
                let sel = query.trim().is_empty() && active == tab;
                let (ic, top, bot) = BrandMark::settings_squircle_spec(meta.id);
                let sq = BrandMark::squircle(ic, top, bot, 22.);
                let click = cx.listener(move |t, _, _, cx| t.open_settings_tab_from_ui(tab, cx));
                let mut row = NavRow::new(meta.id, meta.title, click)
                    .icon(sq)
                    .selected(sel)
                    .tooltip(meta.subtitle);
                if tab == SettingsSubRoute::Shortcuts && shortcuts_new && !sel {
                    row = row.trailing(StatusPill::label("New", NoticeTone::InfoBlue, cx));
                }
                let cue = self.voice_ring(meta.id, meta.title, "tabs", true, sel, cx);
                items.push(row.render(cx).relative().children(cue).into_any_element());
            }
        }
        (items, index)
    }

    pub(crate) fn close_settings_window(&self, cx: &mut App) {
        if let Presentation::Open { panel, .. } = self.settings_presentation {
            cx.defer(move |cx| {
                let _ = cx.update_window(panel, |_, w, _| w.remove_window());
            });
        }
    }
}
