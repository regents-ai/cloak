//! Regents sphere renderer (`WP-2J` ownership seam): `All Apps` + 10 Regents slugs,
//! Regents Account (OAuth PKCE + Techtree), SIWA modal, Phone Companion, and `/break-ui`.
//!
//! Powered by the optional `cloak-pack-regents-network` pack (`pack-regents-network` feature).

#[cfg(feature = "pack-regents-network")]
mod companion;
#[cfg(feature = "pack-regents-network")]
mod handoff_bridge;
#[cfg(feature = "pack-regents-network")]
mod schema;
#[cfg(feature = "pack-regents-network")]
mod shell;
#[cfg(feature = "pack-regents-network")]
mod state;

use crate::workspace::WorkspaceWindow;
#[cfg(feature = "pack-regents-network")]
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::DesktopService;
use cloak_ui_kit::BreakUiMode;
use gpui_kit::*;

#[cfg(feature = "pack-regents-network")]
pub(crate) fn browser_session_allowed(service: &DesktopService) -> bool {
    service.snapshot().is_ok_and(|s| {
        !s.locked
            && !s.offline_session_enforced
            && s.security_profile == SecurityProfile::PrivateCloud
    })
}

#[cfg(feature = "pack-regents-network")]
mod enabled {
    use super::state::RegentsWorkbenchView;
    use super::*;
    use cloak_platform::chrome::CloakDestination;
    use cloak_ui_kit::SphereViewRegistry;

    pub(crate) fn remove_regents_view(ws_id: EntityId, cx: &mut App) {
        SphereViewRegistry::<RegentsWorkbenchView>::remove(ws_id, cx);
    }

    pub(crate) fn notify_regents_break_ui_changed(
        ws_id: EntityId,
        next: BreakUiMode,
        cx: &mut App,
    ) {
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
                let b =
                    std::sync::Arc::get_mut(&mut v.companion.bridge).expect("idle fixture bridge");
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
}

#[cfg(not(feature = "pack-regents-network"))]
mod disabled {
    use super::*;
    use cloak_ui_kit::{EmptyState, SphereViewRegistry};

    #[derive(Default)]
    pub(crate) struct CompanionSession {
        pub fingerprint: Option<String>,
    }

    #[derive(Default)]
    pub(crate) struct CompanionUiState {
        pub data: CompanionSession,
    }

    #[derive(Default)]
    pub struct RegentsWorkbenchView {
        pub(crate) companion: CompanionUiState,
    }

    fn keep_shared_helpers(
        v: &mut RegentsWorkbenchView,
        svc: &DesktopService,
        cx: &mut Context<RegentsWorkbenchView>,
    ) {
        let _ = (
            crate::spheres::shared_integration::REGENTS_ONLINE_BADGE,
            crate::spheres::shared_integration::format_countdown_secs(0),
        );
        crate::spheres::shared_integration::spawn_slot_tokio(
            v,
            cx,
            svc,
            |_| unreachable!(),
            async {},
            |_, _, (), _| {},
        );
    }

    impl Render for RegentsWorkbenchView {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let _ = (
                &self.companion.data.fingerprint,
                keep_shared_helpers as fn(&mut Self, &DesktopService, &mut Context<Self>),
            );
            div().id("regents-pack-disabled").p_6().child(
                EmptyState::new(
                    "regents-pack-disabled-card",
                    "Regents Network Pack Disabled",
                    "Rebuild Cloak with the `pack-regents-network` feature enabled to use Regents apps, \
                     Account sync, SIWA agents, and Phone Companion.",
                )
                .render(cx),
            )
        }
    }

    pub(crate) fn notify_regents_break_ui_changed(
        _ws_id: EntityId,
        _next: BreakUiMode,
        _cx: &mut App,
    ) {
    }

    impl WorkspaceWindow {
        #[cfg(feature = "fixture-pilot")]
        pub fn stage_regents_fixture_url(&self, _url: &str, _cx: &mut Context<Self>) {}

        #[cfg(feature = "fixture-pilot")]
        pub fn install_regents_device_link_fixture(
            &self,
            _id: &str,
            _url: &str,
            _expires_at_unix: i64,
            _cx: &mut Context<Self>,
        ) {
        }

        #[cfg(feature = "fixture-pilot")]
        #[doc(hidden)]
        pub fn install_phone_fixture_peer(
            &self,
            _fingerprint: &str,
            _exchange: impl Fn(&serde_json::Value) -> Result<serde_json::Value, String>
            + Send
            + Sync
            + 'static,
            _cx: &mut Context<Self>,
        ) {
        }

        pub(crate) fn regents_view(&self, cx: &mut Context<Self>) -> Entity<RegentsWorkbenchView> {
            SphereViewRegistry::get_or_insert(cx.entity_id(), cx, |_| {
                RegentsWorkbenchView::default()
            })
        }

        pub fn apply_regents_sub_route(
            &mut self,
            _sub: Option<&str>,
            _item_id: Option<&str>,
            _cx: &mut Context<Self>,
        ) {
        }

        pub(crate) fn sync_regents_from_router(&self, cx: &mut Context<Self>) -> bool {
            crate::router::consume_destination_for_window(&self.window_id, cx, |d| {
                matches!(d, cloak_platform::chrome::CloakDestination::Regents { .. })
            })
            .is_some()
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
}

#[cfg(feature = "pack-regents-network")]
pub(crate) use enabled::{notify_regents_break_ui_changed, remove_regents_view};

#[cfg(not(feature = "pack-regents-network"))]
pub(crate) use disabled::notify_regents_break_ui_changed;
