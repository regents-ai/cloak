//! Searchable 10-Tab Apple System Settings shell (`WP-1D` / Wave 2B).

mod appearance;
mod engine;
mod feedback;
mod panel;
pub(crate) use panel::Presentation;
mod schema;
mod sections;
pub(crate) use sections::SettingsAnchor;
mod tabs_primary;
mod tabs_system;
mod theme;
mod verification;

use self::engine::{muted, resp_row};
pub(crate) use self::schema::AppIconVisibility;
use self::schema::{
    AsyncSlot, PaneDensityPref, PersistedSettings, SettingsInputField, SettingsInputs, SettingsTab,
    SettingsUiState, profile_wire_str, search_settings,
};
pub(crate) use self::schema::{ExternalConfirmOrigin, SettingsGlobal, mirror_matches_any_shortcut};
use self::tabs_primary::cross_sphere_targets;
use crate::state::{AppSession, CloakSphere};
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::{DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_platform::GlobalHotkeyEvent;
use cloak_platform::chrome::{CloakDestination, ExternalBrowserConfirmState, SettingsSubRoute};
use cloak_ui_kit::{
    BreakUiMode, LucideIcon, NoticeTone, agent_details_strip, lucide_icon, notice_banner,
    regents_crown_mark, settings_group, settings_squircle_spec, squircle_icon,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) fn apply_appearance(wid: &str, db: &Path, cx: &mut App) {
    SettingsGlobal::ensure(wid, db, cx).1.appearance().apply(cx);
}

pub(crate) fn sync_system_appearance(wid: &str, db: &Path, w: &Window, cx: &mut App) {
    let p = SettingsGlobal::ensure(wid, db, cx).1;
    if p.color_scheme == schema::ColorSchemePref::Auto {
        p.appearance().paint(w.appearance(), cx);
    }
}

pub(crate) fn is_recording_shortcut(wid: &str, cx: &App) -> bool {
    SettingsGlobal::is_recording_shortcut(wid, cx)
}

pub(crate) fn reload_persisted_settings_if_healthy(db: &Path, cx: &mut App) {
    SettingsGlobal::reload_if_healthy(db, cx);
}

pub(crate) fn shortcut_display_for(wid: &str, db: &Path, id: &str, cx: &mut App) -> String {
    SettingsGlobal::shortcut_display_for(wid, db, id, cx)
}

pub(crate) fn match_shortcut_action(
    wid: &str,
    db: &Path,
    k: &Keystroke,
    cx: &mut App,
) -> Option<String> {
    SettingsGlobal::match_shortcut_action(wid, db, k, cx)
}

pub(crate) fn init_native_hotkeys(
    wid: &str,
    db: &Path,
    cx: &mut App,
) -> Option<smol::channel::Receiver<GlobalHotkeyEvent>> {
    SettingsGlobal::init_native_hotkeys(wid, db, cx)
}

pub(crate) fn handle_native_hotkey_while_recording(id: &str, cx: &mut App) -> bool {
    SettingsGlobal::handle_native_hotkey_while_recording(id, cx)
}

pub(crate) fn evict_kv_toggle_state(wid: &str, cx: &mut App) {
    SettingsGlobal::invalidate_slot(wid, AsyncSlot::KvToggle, cx);
}

#[derive(IntoElement)]
struct SettingsSphereSurface {
    parent: Entity<WorkspaceWindow>,
}

impl RenderOnce for SettingsSphereSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (wid, db) = {
            let ws = self.parent.read(cx);
            (ws.window_id.clone(), ws.service.db_path())
        };
        SettingsGlobal::consume_latest_destination(&wid, &db, cx);
        SettingsGlobal::ensure_mounted(&wid, &db, self.parent.downgrade(), window, cx);
        self.parent
            .update(cx, |this, cx| this.render_settings_body(window, cx))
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
        if door.paused || sess.apps_paused {
            "Tor On · Apps paused"
        } else {
            "Running · Tor On"
        }
        .into()
    } else if door.paused || sess.apps_paused {
        "Apps paused".into()
    } else if let Some(port) = door.bound_port {
        format!("Running · :{port}")
    } else {
        "Ready".into()
    }
}

impl WorkspaceWindow {
    pub(crate) fn bind_settings_window_eviction(
        wid: &str,
        db: &Path,
        parent: WeakEntity<WorkspaceWindow>,
        w: &mut Window,
        cx: &mut App,
    ) {
        SettingsGlobal::bind_window_close_eviction(wid, db, w, cx);
        SettingsGlobal::attach_parent_if_missing(wid, parent, cx);
    }

    pub(crate) fn sync_settings_from_router(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let db = self.service.db_path();
        SettingsGlobal::bind_window_close_eviction(&self.window_id, &db, w, cx);
        if SettingsGlobal::consume_latest_destination(&self.window_id, &db, cx) {
            cx.notify();
        }
    }

    pub(crate) fn on_settings_hard_lock(&self, cx: &mut Context<Self>) {
        self.close_settings_window(cx);
        SettingsGlobal::on_hard_lock(cx);
        crate::spheres::chat::popout::close_all_popouts_for_lock(cx);
    }

    pub(crate) fn is_settings_recording_shortcut(&self, cx: &mut App) -> bool {
        if self.active_sphere != CloakSphere::Settings
            || self.help_open
            || !cx.has_global::<SettingsGlobal>()
        {
            return false;
        }
        let st = self.settings_entry(cx).0;
        st.active_tab == SettingsTab::Shortcuts && st.d.recording_shortcut_id.is_some()
    }

    pub(crate) fn settings_hidden_spheres(&self, cx: &mut App) -> BTreeSet<String> {
        self.settings_entry(cx).1.hidden_spheres.clone()
    }

    pub(crate) fn settings_pane_density_compact(&self, cx: &mut App) -> bool {
        self.settings_entry(cx).1.pane_density == PaneDensityPref::Compact
    }

    pub(crate) fn settings_door_port(&self, cx: &mut App) -> u16 {
        self.settings_entry(cx).1.door_port
    }

    pub(crate) fn settings_sidebar_auto_collapse(&self, cx: &mut App) -> bool {
        self.settings_entry(cx).1.sidebar_auto_collapse
    }

    pub(crate) fn set_sidebar_auto_collapse(&self, auto: bool, cx: &mut Context<Self>) {
        self.update_settings_prefs(cx, |p| p.sidebar_auto_collapse = auto);
    }

    pub(crate) fn settings_show_agent_tooltips_for(wid: &str, db: &Path, cx: &mut App) -> bool {
        SettingsGlobal::ensure(wid, db, cx).1.show_agent_tooltips
    }

    pub(crate) fn settings_show_agent_tooltips(&self, cx: &mut App) -> bool {
        self.settings_entry(cx).1.show_agent_tooltips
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
        let in_break = cloak_ui_kit::break_ui_mode_for(wid, cx) != BreakUiMode::Normal;
        (done, tour, in_break, SettingsGlobal::has_load_error(db, cx))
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
            let l = &mut ui.d.l;
            l.recording_shortcut_id = None;
            let field = SettingsInputField::RemoteHostFilter;
            let query = &mut l.drafts[field.idx()];
            if preview {
                l.live_host_filter.get_or_insert(std::mem::take(query));
            } else {
                *query = l.live_host_filter.take().unwrap_or_default();
            }
            l.sync_inputs_mask |= field.bit();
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

    pub(crate) fn settings_play_notification_sound(&self, cx: &mut App) -> bool {
        self.settings_entry(cx).1.play_notification_sound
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
        self.update_settings_ui(cx, |ui| ui.d.status_banner = Some(msg));
    }

    pub(crate) fn apply_door_port_from_settings(&mut self, port: u16, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            self.sync_settings_door_banner(
                "BreakUI preview active — real CloakDoor port unchanged.".into(),
                cx,
            );
            return;
        }
        let cfg = DoorGatewayConfig {
            port: Some(port),
            ..Default::default()
        };
        self.apply_door_config_from_ui(
            cfg,
            Some(format!("CloakDoor port updated to localhost:{port}.")),
            cx,
        );
    }

    fn set_spend_guard(&self, enabled: bool, cx: &mut Context<Self>) {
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
        SettingsGlobal::bind_window_close_eviction(&self.window_id, &db, w, cx);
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
        if SettingsGlobal::clear_external_for(&self.window_id, &self.service.db_path(), origin, cx)
        {
            cx.notify();
        }
    }

    pub(crate) fn pending_shared_external_browser(
        &self,
        origin: ExternalConfirmOrigin,
        cx: &App,
    ) -> Option<ExternalBrowserConfirmState> {
        SettingsGlobal::pending_external_for(&self.window_id, origin, cx)
    }

    /// Shared `ExternalBrowserConfirmState` dialog rendered identically across Settings and Help.
    pub(crate) fn render_external_browser_confirm_card(
        &self,
        origin: ExternalConfirmOrigin,
        narrow: bool,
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
        let (u_copy, u_open) = (ext.url.clone(), ext.url.clone());
        let (fb_c, fb_o, fb_x) = (on_fb.clone(), on_fb.clone(), on_fb);
        let dis = self.session.read(cx).locked || self.is_any_break_ui_active(cx);

        let copy = self.s_btn(
            format!("{pfx}-ext-copy"),
            "Copy Link",
            dis,
            move |t, _, cx| {
                if !t.is_any_break_ui_active(cx) && t.service.snapshot().is_ok_and(|s| !s.locked) {
                    cx.write_to_clipboard(ClipboardItem::new_string(u_copy.clone()));
                    t.clear_shared_external_browser_confirm(origin, cx);
                    fb_c(t, Some(format!("Copied link to clipboard: {u_copy}")), cx);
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
                        cx.open_url(&u_open);
                    }
                    fb_o(
                        t,
                        Some(format!("External browser open confirmed by user: {u_open}")),
                        cx,
                    );
                },
                cx,
            )
            .primary()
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
        let row = resp_row(
            narrow,
            true,
            format!("External Link: {}", ext.host),
            Some(detail.into()),
            h_flex()
                .gap_1()
                .flex_wrap()
                .child(copy)
                .children(open)
                .child(cancel),
            cx,
        );
        settings_group(format!("{pfx}-external-browser-confirm"), cx)
            .flex_shrink_0()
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
        let (active_tab, sections) = (st.active_tab, st.d.sections.clone());
        let (can_back, can_fwd) = (!st.d.back_stack.is_empty(), !st.d.forward_stack.is_empty());
        let query = st.draft(SettingsInputField::Search).to_owned();
        let (focus, narrow_preview) = (st.focus_handle.clone(), st.d.narrow_preview_320);
        let narrow = narrow_preview || window.viewport_size().width < px(640.);
        let pending_ext =
            st.d.pending_external_browser
                .as_ref()
                .filter(|(o, _)| *o == ExternalConfirmOrigin::Settings)
                .map(|(_, e)| e.clone());
        let (status_banner, save_error, inputs) = (
            st.d.status_banner.clone(),
            st.d.save_error.clone(),
            st.inputs.clone(),
        );
        let show_tooltips = !sess.locked && prefs.show_agent_tooltips;
        let door = self.service.door_gateway_snapshot();

        let search_box = self.render_search_box(&query, inputs.as_ref(), cx);
        let detail_body = if !query.trim().is_empty() {
            self.render_settings_search_results(&query, narrow, cx)
        } else {
            match active_tab {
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
            }
        };

        if let Some(target) = sections.pending {
            SettingsGlobal::mutate_ui(&self.window_id, &db, cx, |ui| ui.d.sections.pending = None);
            target.scroll_to(window, cx);
            window.on_next_frame(|w, _| w.refresh());
        }

        let tab_meta = active_tab.meta();
        let detail_inner = v_flex()
            .w_full()
            .max_w(px(704.))
            .mx_auto()
            .min_w_0()
            .flex_shrink_0()
            .gap_3()
            .when(break_mode != BreakUiMode::Normal, |el| {
                let reset = self
                    .s_btn(
                        "break-ui-reset-live",
                        "Return to Live",
                        false,
                        |t, _, cx| {
                            t.set_break_ui_mode(BreakUiMode::Normal, cx);
                        },
                        cx,
                    )
                    .ghost();
                el.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .px_2p5()
                        .py_1p5()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .rounded(px(8.))
                        .bg(cx.theme().secondary)
                        .border_1()
                        .border_color(cx.theme().primary)
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child(format!("BreakUI Active: {}", break_mode.label())),
                        )
                        .child(reset),
                )
            })
            .when(show_tooltips, |el| {
                let spec = &tab_meta.agent;
                let summary = spec.markdown_summary();
                el.child(agent_details_strip(
                    spec,
                    cx.listener(move |t, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(summary.clone()));
                        let copied = summary.clone();
                        t.update_settings_ui(cx, |s| {
                            s.d.status_banner = Some(format!("Copied Agent Details:\n{copied}"))
                        });
                    }),
                    cx,
                ))
            })
            .child(detail_body);

        let detached = !matches!(self.settings_presentation, Presentation::Inline);
        let arrow =
            |fwd: bool, dis: bool| {
                let (id, name, ic) = if fwd {
                    ("settings-nav-forward", "Forward", LucideIcon::ChevronRight)
                } else {
                    ("settings-nav-back", "Back", LucideIcon::ChevronLeft)
                };
                Button::new(id)
                    .small()
                    .ghost()
                    .w(px(26.))
                    .h(px(24.))
                    .p_0()
                    .disabled(dis)
                    .accessibility_label(name)
                    .child(lucide_icon(ic, 14.))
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
            .border_color(cx.theme().border)
            .bg(cx.theme().button)
            .child(arrow(false, !can_back))
            .child(div().h(px(14.)).w(px(1.)).bg(cx.theme().border))
            .child(arrow(true, !can_fwd));
        let heading = if query.trim().is_empty() {
            tab_meta.title
        } else {
            "Search Settings"
        };
        let toolbar = h_flex()
            .w_full()
            .flex_shrink_0()
            .min_w_0()
            .h(px(if detached { 52. } else { 44. }))
            .border_b(px(0.5))
            .border_color(cx.theme().border)
            .items_center()
            .pl(px(if narrow { 10. } else { 5. }))
            .pr(px(10.))
            .gap(px(6.))
            .child(nav_pill)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .text_size(px(14.))
                    .child(heading),
            )
            .when(detached && !narrow, |el| {
                el.child(self.render_network_traffic_sigil(
                    &sess,
                    &door,
                    window.viewport_size().width < px(780.),
                    cx,
                ))
            });

        let has_notice = pending_ext.is_some() || save_error.is_some() || status_banner.is_some();
        let detail_pane = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!narrow, |c| c.h_full())
            .child(toolbar)
            .when(has_notice, |col| {
                col.child(
                    v_flex()
                        .id("settings-notices")
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .max_h(window.viewport_size().height * 0.38)
                        .overflow_y_scroll()
                        .gap_2()
                        .px(px(if narrow { 12. } else { 20. }))
                        .py(px(10.))
                        .when_some(pending_ext, |el, ext| {
                            let fb = |t: &mut Self, msg, cx: &mut Context<Self>| {
                                t.update_settings_ui(cx, |s| s.d.status_banner = msg);
                            };
                            el.child(self.render_external_browser_confirm_card(
                                ExternalConfirmOrigin::Settings,
                                narrow,
                                &sess,
                                &ext,
                                fb,
                                cx,
                            ))
                        })
                        .when_some(save_error, |el, err| {
                            el.child(self.dismissible_banner(
                                ("settings-save-error", "settings-save-error-dismiss"),
                                (NoticeTone::ErrorRed, "Settings Not Saved", err),
                                |t, cx| t.update_settings_ui(cx, |s| s.d.save_error = None),
                                cx,
                            ))
                        })
                        .when_some(status_banner, |el, msg| {
                            el.child(self.dismissible_banner(
                                ("settings-status-banner", "settings-status-dismiss"),
                                (NoticeTone::InfoBlue, "Settings Notice", msg),
                                |t, cx| t.update_settings_ui(cx, |s| s.d.status_banner = None),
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
                    .px(px(if narrow { 12. } else { 20. }))
                    .pt(px(if narrow { 16. } else { 28. }))
                    .pb(px(24.))
                    .overflow_y_scroll()
                    .when(query.trim().is_empty(), |el| {
                        el.track_scroll(&sections.scroll)
                    })
                    .child(detail_inner),
            );

        let top = if detached { 60. } else { 12. };
        let gap = ((f32::from(window.viewport_size().height) - top - 84. - 320. - 10.) / 3.)
            .clamp(12., 32.);
        let (nav_items, index) = self.render_tab_nav(active_tab, &query, narrow, gap, cx);
        let nav = window.use_keyed_state("settings-tab-position", cx, |_, _| {
            (ScrollHandle::new(), std::cell::Cell::new(None))
        });
        let (tabs, last) = nav.read(cx);
        let pos = Some((index, narrow, window.viewport_size()));
        if last.replace(pos) != pos {
            tabs.scroll_to_item(index);
        }
        let tabs = tabs.clone();
        let root = div()
            .id("settings-sphere-surface")
            .track_focus(&focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.update_settings_both(cx, |ui, prefs| ui.handle_key_down(ev, prefs)) {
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
                    "f" => {
                        if let Some(arr) = this.settings_entry(cx).0.inputs.clone() {
                            window
                                .focus(&arr[SettingsInputField::Search.idx()].focus_handle(cx), cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }));

        if narrow {
            let hdr = v_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .p_2()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(search_box)
                .child(
                    h_flex()
                        .id("settings-tabs-scroll")
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .overflow_x_scroll()
                        .track_scroll(&tabs)
                        .children(nav_items),
                );
            return root.child(
                v_flex()
                    .h_full()
                    .min_w_0()
                    .w_full()
                    .when(narrow_preview, |el| el.max_w(px(320.)))
                    .child(hdr)
                    .child(detail_pane),
            );
        }
        let crown = div()
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .bg(rgb(0x0a0a0a))
            .child(regents_crown_mark(17., rgb(0xf5f5f5).into()));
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
            .rounded(px(8.))
            .bg(cx.theme().foreground.opacity(0.04))
            .accessibility_label("Open Cloak main window")
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .px(px(8.))
                    .gap(px(9.))
                    .child(crown)
                    .child(eng_meta),
            )
            .on_click(cx.listener(|this, _, w, cx| {
                if let Presentation::Open { main, .. } = this.settings_presentation {
                    let _ = cx.update_window(main, |_, win, _| win.activate_window());
                } else if !this.navigate_back(w, cx) {
                    this.select_sphere(CloakSphere::Chat, w, cx);
                }
            }));
        let rail_tint = black().opacity(if cx.theme().is_dark() { 0.067 } else { 0.016 });
        let nav_list = v_flex()
            .id("settings-nav-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .mt(px(6.))
            .pb(px(10.))
            .overflow_y_scroll()
            .track_scroll(&tabs)
            .children(nav_items);
        let sidebar = v_flex()
            .id("settings-left-sidebar")
            .w(px(214.))
            .h_full()
            .flex_shrink_0()
            .pt(px(top))
            .px(px(10.))
            .border_r(px(0.5))
            .border_color(cx.theme().foreground.opacity(0.23))
            .bg(cx.theme().background.blend(rail_tint))
            .child(div().px(px(2.)).mb(px(10.)).child(search_box))
            .child(engine)
            .child(nav_list);
        root.child(h_flex().size_full().child(sidebar).child(detail_pane))
    }

    fn render_search_box(
        &self,
        query: &str,
        inputs: Option<&SettingsInputs>,
        cx: &mut Context<Self>,
    ) -> Div {
        h_flex()
            .w_full()
            .min_w_0()
            .h(px(27.))
            .flex_shrink_0()
            .px(px(9.))
            .gap(px(5.))
            .items_center()
            .rounded_full()
            .bg(cx.theme().foreground.opacity(0.08))
            .child(lucide_icon(LucideIcon::Search, 12.).text_color(cx.theme().muted_foreground))
            .child(self.native_input(SettingsInputField::Search, inputs, true, cx))
            .when(!query.is_empty(), |el| {
                el.child(
                    Button::new("settings-search-clear")
                        .ghost()
                        .xsmall()
                        .p_0()
                        .size(px(14.))
                        .accessibility_id("settings-search-clear")
                        .accessibility_label("Clear search")
                        .child(lucide_icon(LucideIcon::CircleX, 13.))
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.update_settings_ui(cx, |s| s.clear_draft(SettingsInputField::Search))
                        })),
                )
            })
    }

    fn render_tab_nav(
        &self,
        active_tab: SettingsTab,
        query: &str,
        compact: bool,
        gap: f32,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, usize) {
        let (mut items, mut index) = (Vec::new(), 0);
        for (g_idx, group) in SettingsTab::SIDEBAR_GROUPS.iter().enumerate() {
            if !compact && g_idx > 0 {
                items.push(div().h(px(gap)).flex_shrink_0().into_any_element());
            }
            for &tab in *group {
                if active_tab == tab {
                    index = items.len();
                }
                let meta = tab.meta();
                let sel = query.trim().is_empty() && active_tab == tab;
                let (icon, top, bot) = settings_squircle_spec(meta.id);
                let inner = h_flex()
                    .min_w_0()
                    .px(px(6.))
                    .items_center()
                    .gap(px(9.))
                    .when(!compact, |el| el.w_full())
                    .child(squircle_icon(
                        icon,
                        top,
                        bot,
                        if compact { 18. } else { 22. },
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(cx.theme().foreground)
                            .child(meta.title),
                    );
                items.push(
                    Button::new(meta.id)
                        .ghost()
                        .p_0()
                        .flex_shrink_0()
                        .h(px(32.))
                        .rounded(px(9.))
                        .aria_selected(sel)
                        .accessibility_id(meta.id)
                        .accessibility_label(meta.title)
                        .tooltip(meta.subtitle)
                        .when(!compact, |el| el.w_full())
                        .when(sel, |el| el.bg(cx.theme().list_active))
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.update_settings_ui(cx, |s| s.select_tab(tab))
                        }))
                        .child(inner)
                        .into_any_element(),
                );
            }
        }
        (items, index)
    }

    fn render_settings_search_results(
        &self,
        query: &str,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let q = query.trim().to_ascii_lowercase();
        let hits = search_settings(query);
        let cross: Vec<_> = if q.is_empty() {
            Vec::new()
        } else {
            cross_sphere_targets()
                .iter()
                .filter(|e| {
                    e.title.to_ascii_lowercase().contains(&q)
                        || e.subtitle.to_ascii_lowercase().contains(&q)
                        || e.sphere_label.to_ascii_lowercase().contains(&q)
                })
                .collect()
        };
        let total = hits.len() + cross.len();
        if total == 0 {
            let msg = format!(
                "No settings matched \"{}\". Try Tor, updates, spend, shortcuts, Swarm, zkAPI, Privacy Pools, or proofs.",
                query.trim()
            );
            return v_flex()
                .id("settings-search-results-empty")
                .w_full()
                .child(notice_banner(
                    NoticeTone::Neutral,
                    "No Matching Settings",
                    Some(msg.into()),
                    cx,
                ));
        }
        let mk_row =
            |id: String, title: &'static str, sub: &'static str, sec: &'static str, (ic, t, b)| {
                let body = v_flex()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .gap(px(2.))
                    .child(div().text_size(px(12.)).font_medium().child(title))
                    .child(muted(10., sub, cx));
                Button::new(id)
                    .ghost()
                    .w_full()
                    .h_auto()
                    .px(px(10.))
                    .py(px(9.))
                    .accessibility_label(format!("{title}, {sec}"))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(10.))
                            .child(squircle_icon(ic, t, b, 24.))
                            .child(body)
                            .when(!narrow, |el| el.child(muted(10., sec, cx)))
                            .child(
                                lucide_icon(LucideIcon::ChevronRight, 11.)
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    )
            };
        let mut rows = Vec::with_capacity(total);
        for &(id, title, sub, anchor, _) in hits {
            let meta = anchor.tab().meta();
            rows.push(
                mk_row(
                    id.into(),
                    title,
                    sub,
                    meta.title,
                    settings_squircle_spec(meta.id),
                )
                .on_click(
                    cx.listener(move |t, _, _, cx| t.update_settings_ui(cx, |s| s.reveal(anchor))),
                )
                .into_any_element(),
            );
        }
        for e in cross {
            let dest = e.destination;
            rows.push(
                mk_row(
                    format!("settings-search-{}", e.id),
                    e.title,
                    e.subtitle,
                    e.sphere_label,
                    e.squircle,
                )
                .on_click(cx.listener(move |t, _, w, cx| {
                    t.update_settings_ui(cx, |s| s.clear_draft(SettingsInputField::Search));
                    t.navigate_with_return(
                        "Settings",
                        CloakDestination::Settings {
                            sub: SettingsSubRoute::General,
                        },
                        dest(),
                        w,
                        cx,
                    );
                }))
                .into_any_element(),
            );
        }
        let mut p = self.page_builder(narrow, Default::default(), cx);
        p.sec(
            "settings-search-results-group",
            format!("Matches ({total})"),
        );
        p.extend(rows);
        p.finish("settings-search-results")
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
        let prev = SettingsGlobal::ensure(&self.window_id, &db, cx)
            .1
            .save_chat_history;
        let out = SettingsGlobal::mutate_both_checked(&self.window_id, &db, cx, f);
        if out.1 {
            let next = SettingsGlobal::ensure(&self.window_id, &db, cx)
                .1
                .save_chat_history;
            if next != prev {
                let _ = self.service.workspace_set_default_save_history(next);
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
        let cfg = DoorGatewayConfig {
            paused: Some(running),
            enabled: (!running).then_some(true),
            port: (!running).then(|| self.settings_door_port(cx)),
            ..Default::default()
        };
        self.apply_door_config_from_ui(cfg, None, cx);
    }
}
