//! Searchable 10-Tab Apple System Settings shell (`WP-1D` / Wave 2B).

mod appearance;
mod engine;
mod feedback;
mod page_search;
mod panel;
pub(crate) use panel::Presentation;
mod schema;
mod sections;
pub(crate) use sections::{SettingsAnchor, cloud_settings_anchor};
mod tabs_primary;
mod tabs_system;
mod theme;
mod verification;

use self::engine::{col, hrow, muted, squircle_nav_row};
pub(crate) use self::page_search::{PageEntry, PageTarget, search_pages};
pub(crate) use self::schema::{
    AppIconVisibility, ExternalConfirmOrigin, SettingsGlobal, apply_appearance,
    evict_kv_toggle_state, handle_native_hotkey_while_recording, init_native_hotkeys,
    is_recording_shortcut, match_shortcut_action, mirror_matches_any_shortcut,
    reload_persisted_settings_if_healthy, shortcut_display_for, sync_system_appearance,
};
use self::schema::{
    PaneDensityPref, PersistedSettings, SIDEBAR_GROUPS, SettingsInputField, SettingsTab,
    SettingsUiState, profile_wire_str, tab_meta,
};
use crate::state::{AppSession, CloakSphere};
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::{DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_platform::chrome::{CloakDestination, ExternalBrowserConfirmState, SettingsSubRoute};
use cloak_ui_kit::{
    ActionBar, BrandMark, BreakUiHarness, BreakUiMode, Btn, EmptyState, Format, LucideIcon,
    NoticeTone, PostureBanner, Row, SearchInput, SectionTabs, SidebarShell, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(IntoElement)]
struct SettingsSphereSurface {
    parent: Entity<WorkspaceWindow>,
}

impl RenderOnce for SettingsSphereSurface {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let (wid, db) = {
            let ws = self.parent.read(cx);
            (ws.window_id.clone(), ws.service.db_path())
        };
        SettingsGlobal::consume_latest_destination(&wid, &db, cx);
        let weak = self.parent.downgrade();
        SettingsGlobal::ensure_mounted(
            &wid,
            &db,
            self.parent.entity_id(),
            move |f, w, cx| {
                let _ = weak.update(cx, |ws, cx| ws.commit_settings_field(f, w, cx));
            },
            w,
            cx,
        );
        self.parent
            .update(cx, |this, cx| this.render_settings_body(w, cx))
    }
}

fn engine_subtitle(sess: &AppSession, door: &DoorGatewaySnapshot) -> String {
    if sess.offline_session_enforced || door.offline_session_enforced {
        "Offline session".into()
    } else if door.suspended {
        "Locked".into()
    } else if door.last_error.is_some() && !door.running {
        "Stopped".into()
    } else if sess.security_profile == SecurityProfile::LocalOnly {
        "Local only".into()
    } else if door.cover_traffic.tor_available {
        Format::pick(
            door.paused || sess.apps_paused,
            "Tor On · Apps paused",
            "Running · Tor On",
        )
        .into()
    } else if door.paused || sess.apps_paused {
        "Apps paused".into()
    } else if let Some(port) = door.bound_port {
        format!("Running · :{port}")
    } else {
        "Ready".into()
    }
}

macro_rules! pref_getters {
    ($( $name:ident -> $ret:ty : |$p:ident| $body:expr; )*) => {
        $( pub(crate) fn $name(&self, cx: &mut App) -> $ret { let $p = self.settings_entry(cx).1; $body } )*
    };
}

impl WorkspaceWindow {
    pref_getters! {
        settings_hidden_spheres -> BTreeSet<String> : |p| p.hidden_spheres.clone();
        settings_pane_density_compact -> bool : |p| p.pane_density == PaneDensityPref::Compact;
        settings_door_port -> u16 : |p| p.door_port;
        settings_sidebar_auto_collapse -> bool : |p| p.sidebar_auto_collapse;
        settings_show_agent_tooltips -> bool : |p| p.show_agent_tooltips;
        settings_play_notification_sound -> bool : |p| p.play_notification_sound;
    }

    pub(crate) fn bind_settings_window_eviction(
        wid: &str,
        db: &Path,
        parent: WeakEntity<WorkspaceWindow>,
        w: &mut Window,
        cx: &mut App,
    ) {
        SettingsGlobal::bind_window_close_eviction(wid, db, Some(parent.entity_id()), w, cx);
    }

    pub(crate) fn current_settings_destination(&self, cx: &App) -> CloakDestination {
        let sub = SettingsGlobal::win(cx, &self.window_id)
            .map(|s| s.active_tab)
            .unwrap_or(SettingsSubRoute::General);
        CloakDestination::Settings { sub }
    }

    pub(crate) fn sync_settings_from_router(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let db = self.service.db_path();
        if !self.is_detached_settings_window(w) {
            SettingsGlobal::bind_window_close_eviction(&self.window_id, &db, None, w, cx);
        }
        if SettingsGlobal::consume_latest_destination(&self.window_id, &db, cx) {
            cx.notify();
        }
    }

    pub(crate) fn on_settings_hard_lock(&self, cx: &mut Context<Self>) {
        self.close_settings_window(cx);
        SettingsGlobal::on_hard_lock(cx);
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
    }

    pub(crate) fn is_settings_recording_shortcut(&self, cx: &App) -> bool {
        let visible = match self.settings_presentation {
            Presentation::Open { .. } => true,
            Presentation::Inline => {
                self.active_sphere == CloakSphere::Settings
                    && !self.help_open
                    && !self.onboarding.modal_open
                    && self.active_context_prompt.is_none()
            }
            _ => false,
        };
        visible
            && !self.session.read(cx).locked
            && SettingsGlobal::win(cx, &self.window_id).is_some_and(|s| {
                s.active_tab == SettingsTab::Shortcuts
                    && s.recording_shortcut_id.is_some()
                    && s.draft(SettingsInputField::Search).trim().is_empty()
            })
    }

    pub(crate) fn cancel_shortcut_recording(&self, cx: &mut Context<Self>) {
        if is_recording_shortcut(&self.window_id, cx) {
            self.update_settings_ui(cx, |s| {
                s.recording_shortcut_id = None;
                s.shortcut_error = None;
            });
        }
    }

    // GPUI resolves menu bindings before ordinary key-down handlers. Capture the chord
    // first, but keep recording active until the rest of this event has been delivered.
    pub(crate) fn listen_for_shortcuts(
        main: WindowId,
        wid: String,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let owner = cx.weak_entity();
        cx.intercept_keystrokes(move |ev, w, cx| {
            if !is_recording_shortcut(&wid, cx) {
                return;
            }
            let _ = owner.update(cx, |this, cx| {
                let target = match this.settings_presentation {
                    Presentation::Open { panel, .. } => panel.window_id(),
                    Presentation::Inline => main,
                    _ => return,
                };
                if w.window_handle().window_id() != target {
                    return;
                }
                if !this.is_settings_recording_shortcut(cx)
                    || w.has_active_dialog(cx)
                    || !this.settings_entry(cx).0.focus_handle.is_focused(w)
                {
                    this.cancel_shortcut_recording(cx);
                    return;
                }
                cx.stop_propagation();
                let key = ev.keystroke.clone();
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |ws, cx| {
                        if ws.is_settings_recording_shortcut(cx) {
                            ws.update_settings_both(cx, |ui, prefs| {
                                ((), ui.record_keystroke(&key, prefs))
                            });
                        }
                    });
                });
            });
        })
    }

    pub(crate) fn set_sidebar_auto_collapse(&self, auto: bool, cx: &mut Context<Self>) {
        self.update_settings_prefs(cx, |p| p.sidebar_auto_collapse = auto);
    }

    pub(crate) fn settings_show_agent_tooltips_for(wid: &str, db: &Path, cx: &mut App) -> bool {
        SettingsGlobal::ensure(wid, db, cx).1.show_agent_tooltips
    }

    pub(crate) fn settings_onboarding_state_for(
        wid: &str,
        db: &Path,
        cx: &mut App,
    ) -> (bool, bool, bool, bool) {
        let (done, tour) = {
            let p = SettingsGlobal::ensure(wid, db, cx).1;
            (p.onboarding_completed, p.tour_dismissed)
        };
        (
            done,
            tour,
            BreakUiHarness::mode_for(wid, cx) != BreakUiMode::Normal,
            SettingsGlobal::has_load_error(db, cx),
        )
    }

    pub(crate) fn persist_onboarding_flags(
        &self,
        done: Option<bool>,
        tour: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.persist_onboarding_flags_inner(done, tour, false, cx);
    }

    pub(crate) fn persist_onboarding_flags_inner(
        &self,
        done: Option<bool>,
        tour: Option<bool>,
        allow_post_lock: bool,
        cx: &mut Context<Self>,
    ) {
        let db = self.service.db_path();
        if self.service.has_external_readonly_host()
            || self.is_any_break_ui_active(cx)
            || (!allow_post_lock && self.session.read(cx).locked)
            || SettingsGlobal::has_load_error(&db, cx)
        {
            return;
        }
        let _ = SettingsGlobal::mutate_both_checked(&self.window_id, &db, cx, |_, prefs| {
            let mut dirty = false;
            if let Some(v) = done
                && prefs.onboarding_completed != v
            {
                prefs.onboarding_completed = v;
                dirty = true;
            }
            if let Some(v) = tour
                && prefs.tour_dismissed != v
            {
                prefs.tour_dismissed = v;
                dirty = true;
            }
            ((), dirty)
        });
    }

    pub(crate) fn on_settings_break_ui_mode_changed(&self, cx: &mut App) {
        let preview = self.is_any_break_ui_active(cx);
        SettingsGlobal::mutate_ui(&self.window_id, &self.service.db_path(), cx, |ui| {
            let l = &mut ui.l;
            l.recording_shortcut_id = None;
            let f = SettingsInputField::RemoteHostFilter;
            let q = &mut l.drafts[f.idx()];
            if preview {
                l.live_host_filter.get_or_insert(std::mem::take(q));
            } else {
                *q = l.live_host_filter.take().unwrap_or_default();
            }
            l.sync_inputs_mask |= f.bit();
            if ui.active_tab == SettingsTab::RemoteHosts {
                l.sections.scroll.set_offset(Default::default());
            }
        });
    }

    pub(super) fn primary_settings_action_allowed(&self, cx: &App) -> bool {
        !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    pub(crate) fn settings_notification_allowed(
        &self,
        cat: &str,
        ignore_cat: bool,
        cx: &mut App,
    ) -> bool {
        let p = self.settings_entry(cx).1;
        p.allow_notifications
            && (ignore_cat
                || match cat {
                    "security" => p.notify_security,
                    "downloads" | "updates" => p.notify_downloads,
                    "chat" => p.notify_chat_replies,
                    "work" => p.notify_work,
                    _ => true,
                })
    }

    pub(crate) fn settings_updates(
        &self,
        cx: &mut App,
    ) -> (Option<cloak_platform::UpdateChannel>, bool) {
        let prefs = self.settings_entry(cx).1;
        (prefs.update_channel, prefs.auto_check_updates)
    }

    pub(crate) fn settings_door_bootstrap_prefs(
        wid: &str,
        db: &Path,
        cx: &mut App,
    ) -> (u16, bool, u64, u64, u64, FirewallRewriteMode) {
        let p = SettingsGlobal::ensure(wid, db, cx).1;
        (
            p.door_port,
            p.spend_guard_enabled,
            p.daily_cap_micro_usd,
            p.monthly_cap_micro_usd,
            p.per_call_cap_micro_usd,
            p.rewrite_mode,
        )
    }

    pub(crate) fn persist_settings_door_toggles(
        &self,
        cover: Option<bool>,
        rewrite: Option<FirewallRewriteMode>,
        cx: &mut Context<Self>,
    ) {
        self.update_settings_prefs(cx, |p| {
            if let Some(v) = cover {
                p.cover_traffic = v;
            }
            if let Some(v) = rewrite {
                p.rewrite_mode = v;
            }
        });
    }

    pub(crate) fn notify_settings_posture_change(
        profile: SecurityProfile,
        off: bool,
        cx: &mut App,
    ) {
        SettingsGlobal::on_posture_change(profile_wire_str(profile), off, cx);
    }

    pub(crate) fn sync_settings_door_banner(&self, msg: String, cx: &mut Context<Self>) {
        self.update_settings_ui(cx, |ui| ui.status_banner = Some(msg));
    }

    pub(crate) fn apply_door_port_from_settings(&mut self, port: u16, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            self.sync_settings_door_banner(
                "BreakUI preview active — real CloakDoor port unchanged.".into(),
                cx,
            );
            return;
        }
        self.apply_door_config_from_ui(
            DoorGatewayConfig {
                port: Some(port),
                ..Default::default()
            },
            Some(format!("CloakDoor port updated to localhost:{port}.")),
            cx,
        );
    }

    pub(super) fn set_spend_guard(&self, enabled: bool, cx: &mut Context<Self>) {
        if !self.primary_settings_action_allowed(cx) || self.service.has_external_readonly_host() {
            return;
        }
        // Save before relaxing. A restriction stays live even if its save fails.
        if !enabled && !self.update_settings_prefs(cx, |p| p.spend_guard_enabled = false) {
            return;
        }
        self.service.door_gateway_apply_config(DoorGatewayConfig {
            spend_guard_enabled: Some(enabled),
            ..Default::default()
        });
        if self.service.door_gateway_spend_policy().enabled != enabled {
            self.sync_settings_door_banner("Spend Guard did not change. Try again.".into(), cx);
        } else if enabled {
            self.update_settings_prefs(cx, |p| p.spend_guard_enabled = true);
        }
        cx.notify();
    }

    pub(crate) fn open_shared_external_browser_confirm(
        &mut self,
        origin: ExternalConfirmOrigin,
        url: &str,
        offline: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<ExternalBrowserConfirmState, String> {
        let db = self.service.db_path();
        if !self.is_detached_settings_window(w) {
            SettingsGlobal::bind_window_close_eviction(&self.window_id, &db, None, w, cx);
        }
        let res = SettingsGlobal::mutate_ui(&self.window_id, &db, cx, |s| {
            s.open_external_link(origin, url, offline)
        });
        cx.notify();
        res
    }

    pub(crate) fn clear_shared_external_browser_confirm(
        &mut self,
        origin: ExternalConfirmOrigin,
        cx: &mut Context<Self>,
    ) {
        if self.pending_shared_external_browser(origin, cx).is_none() {
            return;
        }
        SettingsGlobal::mutate_ui(&self.window_id, &self.service.db_path(), cx, |s| {
            if s.l
                .pending_external_browser
                .as_ref()
                .is_some_and(|(x, _)| *x == origin)
            {
                s.l.pending_external_browser = None;
            }
        });
        cx.notify();
    }

    pub(crate) fn pending_shared_external_browser(
        &self,
        origin: ExternalConfirmOrigin,
        cx: &App,
    ) -> Option<ExternalBrowserConfirmState> {
        SettingsGlobal::win(cx, &self.window_id)
            .and_then(|u| u.l.pending_external_browser.as_ref())
            .filter(|(x, _)| *x == origin)
            .map(|(_, s)| s.clone())
    }

    /// Shared `ExternalBrowserConfirmState` dialog rendered identically across Settings and Help.
    pub(crate) fn render_external_browser_confirm_card(
        &self,
        origin: ExternalConfirmOrigin,
        _narrow: bool,
        sess: &AppSession,
        ext: &ExternalBrowserConfirmState,
        on_fb: impl Fn(&mut Self, Option<String>, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pfx = origin.prefix();
        let open_ok = ext.open_allowed && !sess.offline_session_enforced;
        let detail = if !open_ok {
            ext.copy_only_reason
                .clone()
                .unwrap_or_else(|| "Offline Session active — copy link only.".into())
        } else {
            ext.url.clone()
        };
        let (u_c, u_o, fb_c, fb_o, fb_x) = (
            ext.url.clone(),
            ext.url.clone(),
            on_fb.clone(),
            on_fb.clone(),
            on_fb,
        );
        let dis = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let copy = self.s_btn(
            format!("{pfx}-ext-copy"),
            "Copy Link",
            dis,
            move |t, _, cx| {
                if !t.is_any_break_ui_active(cx) && t.service.snapshot().is_ok_and(|s| !s.locked) {
                    cx.write_to_clipboard(ClipboardItem::new_string(u_c.clone()));
                    t.clear_shared_external_browser_confirm(origin, cx);
                    fb_c(t, Some(format!("Copied link to clipboard: {u_c}")), cx);
                }
            },
            cx,
        );
        let open = open_ok.then(|| {
            self.s_btn(
                format!("{pfx}-ext-open"),
                "Confirm Open",
                dis,
                move |t, _, cx| {
                    let ok = !t.is_any_break_ui_active(cx)
                        && t.service
                            .snapshot()
                            .is_ok_and(|s| !s.locked && !s.offline_session_enforced);
                    t.clear_shared_external_browser_confirm(origin, cx);
                    if !ok {
                        fb_o(
                            t,
                            Some("Blocked: Offline Session activated before opening.".into()),
                            cx,
                        );
                        return;
                    }
                    if !cfg!(test) && !t.service.is_fixture_mode() {
                        cx.open_url(&u_o);
                    }
                    fb_o(
                        t,
                        Some(format!("External browser open confirmed by user: {u_o}")),
                        cx,
                    );
                },
                cx,
            )
            .primary()
            .into_any_element()
        });
        let cancel = self
            .s_btn(
                format!("{pfx}-ext-dismiss"),
                "Cancel",
                false,
                move |t, _, cx| {
                    t.clear_shared_external_browser_confirm(origin, cx);
                    fb_x(t, None, cx);
                },
                cx,
            )
            .ghost();
        let actions = ActionBar::new(format!("{pfx}-ext-actions"))
            .secondary(copy)
            .maybe_primary(open)
            .secondary(cancel)
            .render(cx);
        let row = Row::new(format!("External Link: {}", ext.host))
            .subtitle(detail)
            .stacked(true)
            .trailing(actions)
            .render(cx);
        UiSurface::group_box(format!("{pfx}-external-browser-confirm"), cx)
            .child(row)
            .into_any_element()
    }

    pub(crate) fn render_settings_sphere(&self, cx: &mut Context<Self>) -> impl IntoElement {
        SettingsSphereSurface {
            parent: cx.entity(),
        }
    }

    fn render_settings_body(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let db = self.service.db_path();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &db, cx);
        let (active_tab, sections) = (st.active_tab, st.sections.clone());
        let (can_back, can_fwd) = (!st.back_stack.is_empty(), !st.forward_stack.is_empty());
        let query = st.draft(SettingsInputField::Search).to_owned();
        let (focus, narrow_preview) = (st.focus_handle.clone(), st.narrow_preview_320);
        let width = if narrow_preview {
            px(320.)
        } else {
            window.viewport_size().width
        };
        let narrow = width < px(640.);
        let pending_ext = st
            .pending_external_browser
            .as_ref()
            .filter(|(o, _)| *o == ExternalConfirmOrigin::Settings)
            .map(|(_, e)| e.clone());
        let (status_banner, save_error, inputs) = (
            st.status_banner.clone(),
            st.save_error.clone(),
            st.inputs.clone(),
        );
        let (show_tooltips, shortcuts_new) = (
            !sess.locked && prefs.show_agent_tooltips,
            !prefs.shortcuts_seen,
        );
        let door = self.service.door_gateway_snapshot();

        let (sid, sph, _) = SettingsInputField::Search.spec();
        let search_box = match inputs.as_ref() {
            Some(arr) => SearchInput::labeled(
                sid,
                &arr[SettingsInputField::Search.idx()],
                "Search Settings",
                None,
                cx,
            )
            .flex_shrink_0(),
            None => UiSurface::quiet(sph, cx).px(px(9.)).py(px(4.)),
        };
        let searching = !query.trim().is_empty();
        let detail_body = if searching {
            None
        } else {
            Some(match active_tab {
                SettingsTab::General => self.render_tab_general(narrow, cx),
                SettingsTab::RemoteHosts => self.render_tab_remote_hosts(narrow, window, cx),
                SettingsTab::Interface => self.render_tab_interface(narrow, cx),
                SettingsTab::Themes => self.render_tab_themes(cx),
                SettingsTab::Shortcuts => self.render_tab_shortcuts(narrow, cx),
                SettingsTab::Notifications => self.render_tab_notifications(cx),
                SettingsTab::StatusAndProofs => self.render_tab_status_proofs(narrow, cx),
                SettingsTab::Advanced => self.render_tab_advanced(narrow, cx),
                SettingsTab::Developer => self.render_tab_developer(narrow, cx),
                SettingsTab::Feedback => self.render_tab_feedback(narrow, cx),
            })
        };
        if let Some(target) = sections.pending {
            SettingsGlobal::mutate_ui(&self.window_id, &db, cx, |ui| ui.sections.pending = None);
            target.scroll_to(window, cx);
            window.on_next_frame(|w, _| w.refresh());
        }

        let meta = tab_meta(active_tab);
        // Keep padding off the viewport so its full-width scrollbar adds no horizontal overflow.
        let inset = px(if narrow { 12. } else { 20. });
        let detail_inner = col(12.)
            .max_w(px(704.) + inset * 2.)
            .px(inset)
            .pt(px(if narrow { 16. } else { 28. }))
            .pb(px(24.))
            .mx_auto()
            .flex_shrink_0()
            .when(break_mode != BreakUiMode::Normal, |el| {
                let rst = Btn::v_ghost(
                    "break-ui-reset-live",
                    "Return to Live",
                    |t, cx| t.set_break_ui_mode(BreakUiMode::Normal, cx),
                    cx,
                );
                el.child(
                    PostureBanner::new(
                        NoticeTone::InfoBlue,
                        format!("BreakUI Active: {}", break_mode.label()),
                    )
                    .action(rst)
                    .render(cx)
                    .flex_shrink_0(),
                )
            })
            .when(show_tooltips, |el| {
                let s = meta.agent.markdown_summary();
                el.child(meta.agent.strip(cx.listener(move |t, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                    t.update_settings_ui(cx, |u| u.status_banner = Some("Copied for agent".into()));
                })))
            })
            .children(detail_body);

        let detached = !matches!(self.settings_presentation, Presentation::Inline);
        let arrow =
            |fwd: bool, dis: bool| {
                let (id, nm, ic) = if fwd {
                    ("settings-nav-forward", "Forward", LucideIcon::ChevronRight)
                } else {
                    ("settings-nav-back", "Back", LucideIcon::ChevronLeft)
                };
                Button::new(id)
                    .small()
                    .ghost()
                    .w(px(30.))
                    .h(px(24.))
                    .p_0()
                    .disabled(dis)
                    .accessibility_label(nm)
                    .child(BrandMark::icon(ic, 14.))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.update_settings_ui(cx, |s| s.step_history(fwd))
                    }))
            };
        let nav_pill = h_flex()
            .items_center()
            .flex_shrink_0()
            .rounded_full()
            .p(px(2.))
            .border_1()
            .border_color(ThemeTokens::of(cx).divider)
            .bg(ThemeTokens::of(cx).control_surface)
            .child(arrow(false, !can_back))
            .child(div().h(px(14.)).w(px(1.)).bg(ThemeTokens::of(cx).divider))
            .child(arrow(true, !can_fwd));
        let heading = if narrow {
            let tab_items = SIDEBAR_GROUPS
                .iter()
                .flat_map(|g| g.iter().copied())
                .map(|tab| {
                    let meta = tab_meta(tab);
                    let (icon, ..) = BrandMark::settings_squircle_spec(meta.id);
                    (tab, meta.id, meta.title.into(), Some(icon))
                });
            let tab_picker = SectionTabs::segmented(
                tab_items,
                query.trim().is_empty().then_some(active_tab),
                width - inset * 2. - px(80.),
                window,
                cx,
                cx.listener(|t, tab: &SettingsTab, _, cx| {
                    t.open_settings_tab_from_ui(*tab, cx);
                }),
            );
            h_flex().flex_1().min_w_0().child(tab_picker)
        } else {
            let title = if query.trim().is_empty() {
                meta.title
            } else {
                "Search Settings"
            };
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_semibold()
                .text_size(px(14.))
                .child(title)
        };
        let toolbar = hrow(12.)
            .flex_shrink_0()
            .h(px(if detached { 52. } else { 44. }))
            .border_b(px(0.5))
            .border_color(cx.theme().border)
            .px(inset)
            .child(nav_pill)
            .child(heading)
            .when(
                detached && self.voice_available && break_mode == BreakUiMode::Normal,
                |el| {
                    el.child(
                        Btn::symbol(
                            "settings-dictate",
                            "Dictate in Quick Bar",
                            LucideIcon::Mic,
                            cx.listener(|this, _, w, cx| {
                                this.in_workspace(w, cx, |ws, w, cx| {
                                    ws.start_voice_bar(false, w, cx)
                                });
                            }),
                        )
                        .disabled(self.is_settings_recording_shortcut(cx)),
                    )
                },
            )
            .when(detached && width >= px(420.), |el| {
                el.child(
                    self.render_network_traffic_sigil(&sess, &door, width < px(780.), cx)
                        .tooltip("Connections")
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.update_settings_ui(cx, |ui| ui.reveal(SettingsAnchor::Connections));
                        })),
                )
            });

        let banner =
            |id, bid, tone, title, body, clr: fn(&mut SettingsUiState), cx: &mut Context<Self>| {
                PostureBanner::new(tone, title)
                    .body(body)
                    .action(Btn::v_ghost(
                        bid,
                        "Dismiss",
                        move |t, cx| t.update_settings_ui(cx, clr),
                        cx,
                    ))
                    .render(cx)
                    .id(id)
                    .flex_shrink_0()
            };
        let has_notice = pending_ext.is_some() || save_error.is_some() || status_banner.is_some();
        let (detail_scroll, detail_rows) = if searching {
            let st = self.settings_entry(cx).0;
            (
                st.search_scroll.clone(),
                self.render_settings_search_results(&query, st.search_index, narrow, cx),
            )
        } else {
            (sections.scroll, vec![detail_inner.into_any_element()])
        };
        let detail_pane = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!narrow, |c| c.h_full())
            .child(toolbar)
            .when(has_notice, |c| {
                c.child(
                    col(8.)
                        .id("settings-notices")
                        .flex_shrink_0()
                        .max_h(window.viewport_size().height * 0.38)
                        .overflow_y_scroll()
                        .px(inset)
                        .py(px(10.))
                        .when_some(pending_ext, |el, ext| {
                            el.child(self.render_external_browser_confirm_card(
                                ExternalConfirmOrigin::Settings,
                                narrow,
                                &sess,
                                &ext,
                                |t, m, cx| t.update_settings_ui(cx, |s| s.status_banner = m),
                                cx,
                            ))
                        })
                        .when_some(save_error, |el, e| {
                            el.child(banner(
                                "settings-save-error",
                                "settings-save-error-dismiss",
                                NoticeTone::ErrorRed,
                                "Settings Not Saved",
                                e,
                                |s| s.save_error = None,
                                cx,
                            ))
                        })
                        .when_some(status_banner, |el, m| {
                            el.child(banner(
                                "settings-status-banner",
                                "settings-status-dismiss",
                                NoticeTone::InfoBlue,
                                "Settings Notice",
                                m,
                                |s| s.status_banner = None,
                                cx,
                            ))
                        }),
                )
            })
            .child(
                v_flex()
                    .id((
                        "settings-detail-scroll",
                        if query.trim().is_empty() {
                            active_tab as usize
                        } else {
                            usize::MAX
                        },
                    ))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&detail_scroll)
                    .children(detail_rows)
                    .vertical_scrollbar(&detail_scroll),
            );

        let root = div()
            .id("settings-sphere-surface")
            .on_action(
                cx.listener(|this, _: &crate::shared_shell::FindInPage, w, cx| {
                    if !w.has_active_dialog(cx)
                        && let Some(a) = this.settings_entry(cx).0.inputs.clone()
                    {
                        w.focus(&a[SettingsInputField::Search.idx()].focus_handle(cx), cx);
                    }
                }),
            )
            .track_focus(&focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.modifiers.modified() {
                    return;
                }
                let handled = match k.key.as_str() {
                    "escape" => this.clear_settings_search(window, cx),
                    "enter" | "up" | "down" => this.settings_search_key(&k.key, window, cx),
                    _ => false,
                };
                if handled {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if this.is_settings_recording_shortcut(cx) {
                    cx.stop_propagation();
                    return;
                }
                let k = &ev.keystroke;
                let primary = cloak_platform::PlatformCapabilities::current()
                    .is_primary_key_modifier(k.modifiers.platform, k.modifiers.control);
                if !primary || k.modifiers.shift || k.modifiers.alt {
                    return;
                }
                match k.key.as_str() {
                    "[" | "]" => this.update_settings_ui(cx, |s| s.step_history(k.key == "]")),
                    _ => return,
                }
                cx.stop_propagation();
            }));

        if narrow {
            let hdr = div().flex_shrink_0().px(inset).pt_2().child(search_box);
            return root.child(
                col(0.)
                    .h_full()
                    .when(narrow_preview, |el| el.max_w(px(320.)))
                    .child(hdr)
                    .child(detail_pane),
            );
        }
        let top = if detached { 60. } else { 12. };
        let gap = ((f32::from(window.viewport_size().height) - top - 414.) / 3.).clamp(12., 32.);
        let (nav_items, index) = self.render_tab_nav(active_tab, &query, gap, shortcuts_new, cx);
        let nav = window.use_keyed_state("settings-tab-position", cx, |_, _| {
            (ScrollHandle::new(), std::cell::Cell::new(None))
        });
        let (tabs, last) = nav.read(cx);
        let pos = Some((index, window.viewport_size()));
        if last.replace(pos) != pos {
            tabs.scroll_to_item(index);
        }
        let tabs = tabs.clone();
        let crown = div()
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .bg(rgb(0x0a0a0a))
            .child(BrandMark::crown(17., rgb(0xf5f5f5).into()));
        let eng_meta = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(1.))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .font_semibold()
                    .child("Cloak Engine"),
            )
            .child(
                muted(10., engine_subtitle(&sess, &door), cx)
                    .truncate()
                    .line_height(px(12.)),
            );
        let engine = Button::new("settings-open-main")
            .ghost()
            .p_0()
            .w_full()
            .h(px(41.))
            .flex_shrink_0()
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(ThemeTokens::of(cx).card_surface)
            .border_1()
            .border_color(ThemeTokens::of(cx).divider)
            .accessibility_label("Open Cloak main window")
            .child(hrow(9.).px(px(8.)).child(crown).child(eng_meta))
            .on_click(cx.listener(|this, _, w, cx| {
                if let Presentation::Open { main, .. } = this.settings_presentation {
                    let _ = cx.update_window(main, |_, win, _| win.activate_window());
                } else if !this.navigate_back(w, cx) {
                    this.select_sphere(CloakSphere::Chat, w, cx);
                }
            }));
        let sidebar = SidebarShell::new("settings-left-sidebar")
            .width(214.0)
            .top_padding(top)
            .search(search_box)
            .sub_header(engine)
            .scroll_handle("settings-nav-scroll", tabs)
            .items(nav_items)
            .render(cx);
        root.child(h_flex().size_full().child(sidebar).child(detail_pane))
    }

    fn clear_settings_search(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (has_draft, search_inp, rec, focus) = {
            let st = self.settings_entry(cx).0;
            (
                !st.draft(SettingsInputField::Search).is_empty(),
                st.inputs
                    .as_ref()
                    .map(|a| a[SettingsInputField::Search.idx()].clone()),
                st.recording_shortcut_id.is_some(),
                st.focus_handle.clone(),
            )
        };
        if rec || window.has_active_dialog(cx) {
            return false;
        }
        let (composing, has_input) = search_inp.as_ref().map_or((false, false), |inp| {
            let s = inp.read(cx);
            (s.is_composing(), !s.value().is_empty())
        });
        if composing || (!has_draft && !has_input) {
            return false;
        }
        self.update_settings_ui(cx, |s| s.clear_draft(SettingsInputField::Search));
        if let Some(inp) = search_inp {
            if !inp.read(cx).value().is_empty() {
                inp.update(cx, |s, cx| s.set_value("", window, cx));
            }
            if inp.focus_handle(cx).is_focused(window) {
                window.focus(&focus, cx);
            }
        }
        true
    }

    fn settings_search_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if w.has_active_dialog(cx) {
            return false;
        }
        let st = self.settings_entry(cx).0;
        let Some(inputs) = &st.inputs else {
            return false;
        };
        if st.recording_shortcut_id.is_some() {
            return false;
        }
        let input = inputs[SettingsInputField::Search.idx()].clone();
        let index = st.search_index;
        if !input.focus_handle(cx).is_focused(w) || input.read(cx).is_composing() {
            return false;
        }
        let hits = search_pages(&input.read(cx).value());
        if hits.is_empty() {
            return false;
        }
        let i = index.min(hits.len() - 1);
        if key == "enter" {
            self.open_settings_hit(hits[i], w, cx);
        } else {
            let row = if key == "up" {
                i.saturating_sub(1)
            } else {
                (i + 1).min(hits.len() - 1)
            };
            self.update_settings_ui(cx, |st| {
                st.search_index = row;
                st.search_scroll.scroll_to_item(row);
            });
        }
        true
    }

    fn open_settings_hit(&mut self, hit: &PageEntry, w: &mut Window, cx: &mut Context<Self>) {
        if !self.clear_settings_search(w, cx) {
            return;
        }
        let prev = self.settings_entry(cx).0.active_tab;
        let from = CloakDestination::Settings { sub: prev };
        match &hit.target {
            PageTarget::Section(anchor) => {
                let next = anchor.pane();
                self.update_settings_ui(cx, |s| s.reveal(*anchor));
                self.mark_shortcuts_seen_if_needed(next, cx);
                if matches!(self.settings_presentation, Presentation::Inline) && prev != next {
                    self.record_sub_navigation(from, CloakDestination::Settings { sub: next }, cx);
                }
            }
            PageTarget::Model => {
                let id = hit.id;
                self.in_workspace(w, cx, move |ws, w, cx| ws.show_model_result(id, w, cx));
            }
            PageTarget::Page(dest) => {
                self.navigate_with_return("Settings", from, dest.clone(), w, cx)
            }
        }
    }

    fn render_settings_search_results(
        &self,
        query: &str,
        selected: usize,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let hits = search_pages(query);
        if hits.is_empty() {
            let clear = Btn::v_win_act(
                "settings-search-results-clear",
                "Clear Search",
                Btn::Ghost,
                |t, w, cx| {
                    t.clear_settings_search(w, cx);
                },
                cx,
            );
            return vec![
                EmptyState::new(
                    "settings-search-results-empty",
                    "No matching settings",
                    "Try a provider, Tor or updates.",
                )
                .icon(LucideIcon::Search)
                .centered()
                .action(clear)
                .render(cx)
                .into_any_element(),
            ];
        }
        hits.into_iter()
            .enumerate()
            .map(|(i, e)| {
                let click = cx.listener(move |t, _, w, cx| t.open_settings_hit(e, w, cx));
                let row = squircle_nav_row(
                    format!("settings-search-{}", e.id),
                    (e.title, e.subtitle, e.sphere_label),
                    e.squircle,
                    narrow,
                    click,
                    cx,
                );
                div()
                    .w_full()
                    .max_w(px(704.))
                    .mx_auto()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .w_full()
                            .rounded_md()
                            .when(i == selected, |el| el.bg(cx.theme().primary.opacity(0.13)))
                            .child(row),
                    )
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn update_settings_ui(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SettingsUiState),
    ) {
        SettingsGlobal::mutate_ui(&self.window_id, &self.service.db_path(), cx, f);
        cx.notify();
    }

    pub(super) fn update_settings_prefs(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PersistedSettings),
    ) -> bool {
        if self.session.read(cx).locked
            || self.service.has_external_readonly_host()
            || self.is_any_break_ui_active(cx)
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
        {
            return false;
        }
        self.update_settings_both_checked(cx, |_, p| {
            f(p);
            ((), true)
        })
        .1
    }

    pub(super) fn update_settings_both<R>(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SettingsUiState, &mut PersistedSettings) -> (R, bool),
    ) -> R {
        self.update_settings_both_checked(cx, f).0
    }

    pub(super) fn update_settings_both_checked<R>(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SettingsUiState, &mut PersistedSettings) -> (R, bool),
    ) -> (R, bool) {
        let db = self.service.db_path();
        let observed = |cx: &mut App| {
            let p = SettingsGlobal::ensure(&self.window_id, &db, cx).1;
            (
                p.save_chat_history,
                p.hidden_spheres.clone(),
                (p.update_channel, p.auto_check_updates),
            )
        };
        let (prev_save, prev_hidden, prev_updates) = observed(cx);
        let out = SettingsGlobal::mutate_both_checked(&self.window_id, &db, cx, f);
        if out.1 {
            let (next_save, next_hidden, next_updates) = observed(cx);
            if next_updates != prev_updates {
                self.sync_update_preferences(cx);
                self.sync_native_tray_state(cx);
            }
            if next_save != prev_save
                && let Some(enabled) = next_save
                && !self.service.door_gateway_snapshot().paranoid.enabled
            {
                let _ = self.service.workspace_set_default_save_history(enabled);
            }
            if next_hidden != prev_hidden {
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |ws, cx| ws.sync_command_wheel_visibility(cx));
                });
            }
        }
        cx.notify();
        out
    }

    pub(crate) fn toggle_connected_apps(&mut self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let running = self.service.door_gateway_snapshot().running;
        self.apply_door_config_from_ui(
            DoorGatewayConfig {
                paused: Some(running),
                enabled: (!running).then_some(true),
                port: (!running).then(|| self.settings_door_port(cx)),
                ..Default::default()
            },
            None,
            cx,
        );
    }
}
