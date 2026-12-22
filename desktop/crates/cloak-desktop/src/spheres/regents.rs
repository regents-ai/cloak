//! Regents sphere renderer (`WP-2J` ownership seam): `All Apps` + 10 Regents slugs,
//! Regents Account (OAuth PKCE + Techtree), SIWA modal, Phone Companion, and `/break-ui`.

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
            .update(cx, |v, cx| v.stage_external_url(url, cx));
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
        self.regents_view(cx).update(cx, |v, cx| {
            v.account_state = schema::PkceDeviceLinkState::Pending {
                link_id: id.into(),
                short_code: id.into(),
                qr_url: url.into(),
                expires_at_unix,
                poll_interval_secs: 5,
            };
            v.pkce_qr_matrix = cloak_ui_kit::QrCard::encode(url.as_bytes());
            cx.notify();
        });
    }

    #[cfg(feature = "fixture-pilot")]
    #[doc(hidden)]
    pub fn install_phone_fixture_peer(
        &self,
        fingerprint: &str,
        exchange: impl Fn(&serde_json::Value) -> Result<serde_json::Value, String>
        + Send
        + Sync
        + 'static,
        cx: &mut Context<Self>,
    ) {
        assert!(self.service.is_fixture_mode());
        self.regents_view(cx).update(cx, |v, cx| {
            let b = std::sync::Arc::get_mut(&mut v.companion.bridge).expect("idle fixture bridge");
            b.fixture_peer = Some((fingerprint.to_owned(), Box::new(exchange)));
            v.companion.available = b.available();
            cx.notify();
        });
    }

    pub(crate) fn regents_view(&self, cx: &mut Context<Self>) -> Entity<RegentsWorkbenchView> {
        let (ws_id, ws, svc) = (cx.entity_id(), cx.entity(), self.service.clone());
        let (sess, host, init, wid) = (
            self.session.clone(),
            self.host_readonly.clone(),
            self.session.read(cx).clone(),
            self.window_id.clone(),
        );
        SphereViewRegistry::get_or_insert(ws_id, cx, |cx| {
            RegentsWorkbenchView::new(ws, wid, svc, sess, host, &init, cx)
        })
    }

    pub fn apply_regents_sub_route(
        &mut self,
        sub: Option<&str>,
        item_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.regents_view(cx).update(cx, |v, cx| {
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
        self.regents_view(cx).update(cx, |v, cx| {
            v.apply_sub_route(Some(sub.canonical_slug()), item_id.as_deref());
            cx.notify();
        });
        true
    }

    pub(crate) fn render_regents_sphere(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = self.sync_regents_from_router(cx);
        div()
            .id("regents-sphere-surface")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(self.regents_view(cx))
    }
}
