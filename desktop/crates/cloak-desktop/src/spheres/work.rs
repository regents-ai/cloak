//! Local Work sphere renderer (`WP-2H` / `WP-2I` ownership seam).
//!
//! Drives the Local Work tabs (Overview, Darkbloom, Antseed, Malibu, Taskmarket, POIDH,
//! Arkhai SCM, Yukon, Bio & Molecule, IMD, Visa CLI Work) from ONE schema-driven
//! `WorkWorkbenchShell` with an Action-Graph readiness strip, native `v_virtual_list` scrolling,
//! `ApprovalBindingV3` clear-sign drawer, and dev-only `/break-ui` toggle.

mod antseed_cockpit;
mod arkhai;
#[cfg(feature = "pack-work-markets")]
mod arkhai_break_ui;
mod bio_panel;
pub(crate) mod bio_viewer;
mod darkbloom;
#[cfg(feature = "pack-work-markets")]
mod imd;
#[cfg(not(feature = "pack-work-markets"))]
mod imd {
    pub(super) fn refresh_imd_panel(_window_id: &str, _cx: &mut gpui_kit::App) {}
    pub(super) fn suspend_imd_panel(_window_id: &str, _locked: bool, _cx: &mut gpui_kit::App) {}
}
mod panels;
mod poidh;
mod schema;
mod shell;
mod state;
mod taskmarket;
mod taskmarket_ops;
mod visa;
#[cfg(feature = "pack-work-markets")]
mod visa_512;
#[cfg(feature = "pack-work-markets")]
mod yukon;

#[cfg(not(feature = "pack-work-markets"))]
mod yukon {
    pub(super) fn on_yukon_break_ui_changed(
        _window_id: &str,
        _mode: cloak_ui_kit::BreakUiMode,
        _cx: &mut gpui_kit::App,
    ) {
    }
}

use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use cloak_platform::chrome::{CloakDestination, WorkSubRoute};
use cloak_ui_kit::{BreakUiMode, SphereViewRegistry};
use gpui_kit::*;
use state::WorkWorkbenchView;

pub(crate) fn pick<T>(cond: bool, t: T, f: T) -> T {
    if cond { t } else { f }
}

/// A live daemon alone does not mean a model is serving requests.
#[cfg(feature = "pack-p2p-serving")]
pub(crate) fn darkbloom_serving(ws_id: EntityId, cx: &App) -> Option<bool> {
    let view = SphereViewRegistry::<WorkWorkbenchView>::get(ws_id, cx)?;
    let work = view.read(cx);
    if !work.is_visible {
        return None;
    }
    let session = work.session.read(cx);
    let db = &work.darkbloom;
    Some(
        db.is_live_connected()
            && !session.offline_session_enforced
            && work.is_work_tab_live_running(schema::WorkTabId::Darkbloom, session, cx)
            && db
                .telemetry
                .status
                .as_ref()
                .is_some_and(cloak_pack_p2p_serving::darkbloom::st_serving),
    )
}

pub(crate) fn remove_work_view(ws_id: EntityId, cx: &mut App) {
    SphereViewRegistry::<WorkWorkbenchView>::remove(ws_id, cx);
}

pub(crate) fn notify_work_break_ui_changed(ws_id: EntityId, next: BreakUiMode, cx: &mut App) {
    if let Some(view) = SphereViewRegistry::<WorkWorkbenchView>::get(ws_id, cx) {
        view.update(cx, |v, cx| v.on_break_ui_mode_changed(next, cx));
    }
}

pub(crate) fn refresh_taskmarket_work_view(ws_id: EntityId, cx: &mut App) {
    if let Some(view) = SphereViewRegistry::<WorkWorkbenchView>::get(ws_id, cx) {
        view.update(cx, |v, cx| {
            if v.active_tab == schema::WorkTabId::Taskmarket {
                v.refresh_taskmarket_workbench(true, cx);
            }
        });
    }
}

pub(crate) fn notify_work_science_updated(ws_id: EntityId, cx: &mut App) {
    if let Some(view) = SphereViewRegistry::<WorkWorkbenchView>::get(ws_id, cx) {
        view.update(cx, |v, cx| v.on_science_updated(cx));
    }
}

impl WorkspaceWindow {
    fn work_view(&self, cx: &mut Context<Self>) -> Entity<WorkWorkbenchView> {
        let ws_id = cx.entity_id();
        if let Some(existing) = SphereViewRegistry::<WorkWorkbenchView>::get(ws_id, cx) {
            return existing;
        }
        let (ws_entity, shell, svc) = (cx.entity(), self.shell_handle(cx), self.service.clone());
        let (sess_ent, host_ent) = (self.session.clone(), self.host_readonly.clone());
        #[cfg(feature = "pack-p2p-serving")]
        let funds_ent = self.funds.clone();
        let initial_visible = self.active_sphere == CloakSphere::Work && !self.help_open;
        let win_id = self.window_id.clone();
        let work = SphereViewRegistry::get_or_insert(ws_id, cx, |cx| {
            let mut view = WorkWorkbenchView::new(
                (shell, ws_id, win_id),
                svc,
                sess_ent,
                host_ent,
                #[cfg(feature = "pack-p2p-serving")]
                funds_ent,
                initial_visible,
                cx,
            );
            view._subscriptions
                .push(cx.observe(&ws_entity, |this, w, cx| {
                    let ws = w.read(cx);
                    let vis = ws.active_sphere == CloakSphere::Work && !ws.help_open;
                    this.on_shell_notified(vis, cx);
                }));
            view
        });
        #[cfg(feature = "pack-p2p-serving")]
        if cloak_platform::PlatformCapabilities::current().is_macos() {
            let mut serving = false;
            cx.observe(&work, move |ws, _, cx| {
                let active = darkbloom_serving(ws_id, cx).unwrap_or(false);
                if active != serving {
                    serving = active;
                    ws.sync_native_tray_state(cx);
                }
            })
            .detach();
        }
        work
    }

    pub(crate) fn should_activate_taskmarket_draft(&self, cx: &App) -> bool {
        let unlocked =
            self.service.snapshot().is_ok_and(|s| !s.locked) && !self.session.read(cx).locked;
        let dictating = matches!(
            self.service.voice_snapshot().dictation_state,
            cloak_desktop_service::domains::voice::DictationState::Listening { .. }
        );
        unlocked
            && self.active_sphere() == CloakSphere::Work
            && !dictating
            && !crate::spheres::chat::popout::is_popout_chat_focused(None, cx)
    }

    pub fn open_taskmarket_draft(
        &mut self,
        task_id: &str,
        title: &str,
        chain_id: Option<u64>,
        subtitle: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.work_view(cx);
        let row = schema::WorkItemRow {
            id: task_id.to_owned(),
            tab: schema::WorkTabId::Taskmarket,
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            identifier: task_id.to_owned(),
            facet: "Taskmarket".into(),
            status_label: "Open".into(),
            amount_micro_usd: None,
            amount_display: None,
            chain_id,
            needs_reconcile: false,
            flagged_untrusted: false,
            supports_isolated_draft: true,
            proposal_operation_id: None,
            detail_notes: Vec::new(),
            public_brief: None,
        };
        let can_activate = self.should_activate_taskmarket_draft(cx);
        let Some(on_tm_tab) = view.update(cx, |v, cx| {
            v.launch_isolated_taskmarket_draft_in_window(&row, cx)
        }) else {
            return;
        };
        let activated = on_tm_tab && can_activate;
        if activated {
            self.select_sphere(CloakSphere::Chat, window, cx);
        }
        view.update(cx, |v, cx| {
            v.finish_isolated_taskmarket_draft_notice(task_id, activated, cx)
        });
    }

    pub fn apply_work_sub_route(
        &mut self,
        sub: Option<&str>,
        item_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let view = self.work_view(cx);
        view.update(cx, |v, cx| {
            v.apply_sub_route(sub, item_id, cx);
            v.refresh_after_navigation(cx);
            cx.notify();
        });
    }

    pub(crate) fn current_work_destination(&self, cx: &Context<Self>) -> CloakDestination {
        SphereViewRegistry::<WorkWorkbenchView>::get(cx.entity_id(), cx)
            .map(|view| view.read(cx).current_nav_destination())
            .unwrap_or_else(|| CloakDestination::work(WorkSubRoute::Overview))
    }

    pub(crate) fn sync_work_from_router(&self, cx: &mut Context<Self>) -> bool {
        let Some(CloakDestination::Work { sub, item_id }) =
            crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
                matches!(d, CloakDestination::Work { .. })
            })
        else {
            return false;
        };
        let view = self.work_view(cx);
        view.update(cx, |v, cx| {
            v.apply_sub_route(Some(sub.canonical_slug()), item_id.as_deref(), cx);
            v.refresh_after_navigation(cx);
            cx.notify();
        });
        true
    }

    pub(crate) fn render_work_sphere(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = self.sync_work_from_router(cx);
        let view = self.work_view(cx);
        div()
            .id("work-sphere-surface")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(view)
    }
}
