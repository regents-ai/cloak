//! Regents sphere renderer (`WP-2J` ownership seam).
//!
//! Covers `All Apps` (`gallery`) + all 11 Regents slugs (preserving `tauri.regents.today`
//! alias cleanly while never displaying `"Today"` in primary headers), distinct colored
//! 13-block Crown logos, Regents Account (OAuth PKCE + Techtree orders/downloads),
//! Regents Agents modal, Phone Companion (`cloak-handoff` + `aztec-zktls` Revolut queue),
//! native `v_virtual_list`, and dev-only `/break-ui` stress mode.

mod companion;
mod handoff_bridge;
mod schema;
mod shell;
mod state;

use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::DesktopService;
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{BreakUiMode, SphereViewRegistry};
use gpui_kit::*;
use state::RegentsWorkbenchView;

pub(super) fn browser_session_allowed(service: &DesktopService) -> bool {
    service.snapshot().is_ok_and(|s| {
        !s.locked && schema::regents_online_allowed(s.security_profile, s.offline_session_enforced)
    })
}

pub(crate) fn remove_regents_view(ws_id: EntityId, cx: &mut App) {
    SphereViewRegistry::<RegentsWorkbenchView>::remove(ws_id, cx);
}

pub(crate) fn notify_regents_break_ui_changed(ws_id: EntityId, next: BreakUiMode, cx: &mut App) {
    if let Some(view) = SphereViewRegistry::<RegentsWorkbenchView>::get(ws_id, cx) {
        view.update(cx, |v, cx| v.on_break_ui_mode_changed(next, cx));
    }
}

impl WorkspaceWindow {
    #[cfg(feature = "fixture-pilot")]
    pub fn stage_regents_fixture_url(&self, url: &str, cx: &mut Context<Self>) {
        assert!(self.service.is_fixture_mode());
        self.regents_view(cx)
            .update(cx, |view, cx| view.stage_external_url(url, cx));
    }

    #[cfg(feature = "fixture-pilot")]
    pub fn install_regents_device_link_fixture(
        &self,
        id: &str,
        url: &str,
        expires_at_unix: i64,
        cx: &mut Context<Self>,
    ) {
        assert!(self.service.is_fixture_mode());
        self.regents_view(cx).update(cx, |view, cx| {
            view.account_state = schema::PkceDeviceLinkState::Pending {
                link_id: id.into(),
                short_code: id.into(),
                qr_url: url.into(),
                expires_at_unix,
                poll_interval_secs: 5,
            };
            view.pkce_qr_matrix = cloak_ui_kit::QrCard::encode(url.as_bytes());
            cx.notify();
        });
    }

    pub(crate) fn regents_view(&self, cx: &mut Context<Self>) -> Entity<RegentsWorkbenchView> {
        let (ws_id, ws_entity, svc) = (cx.entity_id(), cx.entity(), self.service.clone());
        let (sess_ent, host_ent) = (self.session.clone(), self.host_readonly.clone());
        let initial_sess = self.session.read(cx).clone();
        let win_id = self.window_id.clone();
        SphereViewRegistry::get_or_insert(ws_id, cx, |cx| {
            RegentsWorkbenchView::new(
                ws_entity,
                win_id,
                svc,
                sess_ent,
                host_ent,
                &initial_sess,
                cx,
            )
        })
    }

    pub fn apply_regents_sub_route(
        &mut self,
        sub: Option<&str>,
        item_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let view = self.regents_view(cx);
        view.update(cx, |v, cx| {
            v.apply_sub_route(sub, item_id);
            cx.notify();
        });
    }

    pub(crate) fn sync_regents_from_router(&self, cx: &mut Context<Self>) -> bool {
        let Some(CloakDestination::Regents { sub, item_id }) =
            crate::router::consume_destination_for_window(&self.window_id, cx, |d| {
                matches!(d, CloakDestination::Regents { .. })
            })
        else {
            return false;
        };
        let view = self.regents_view(cx);
        view.update(cx, |v, cx| {
            v.apply_sub_route(Some(sub.canonical_slug()), item_id.as_deref());
            cx.notify();
        });
        true
    }

    pub(crate) fn render_regents_sphere(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = self.sync_regents_from_router(cx);
        let view = self.regents_view(cx);
        div()
            .id("regents-sphere-surface")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(view)
    }
}
