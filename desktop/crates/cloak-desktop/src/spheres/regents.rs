//! Regents sphere renderer (`WP-2J` ownership seam): `All Apps` + 10 Regents slugs,
//! Regents Account (OAuth PKCE + Techtree), SIWA modal, Phone Companion, and `/break-ui`.
//!
//! Powered by the optional `cloak-pack-regents-network` pack (`pack-regents-network` feature).

pub(super) const PATCHBAY_MARK: [usize; 13] = [1, 3, 6, 8, 10, 11, 12, 13, 14, 16, 17, 18, 22];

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
#[cfg(feature = "pack-regents-network")]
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
    use crate::state::CloakSphere;
    use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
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
            let ws_id = cx.entity_id();
            if let Some(existing) = SphereViewRegistry::<RegentsWorkbenchView>::get(ws_id, cx) {
                return existing;
            }
            let (ws, shell, svc) = (cx.entity(), self.shell_handle(cx), self.service.clone());
            let (sess, host, init, wid) = (
                self.session.clone(),
                self.host_readonly.clone(),
                self.session.read(cx).clone(),
                self.window_id.clone(),
            );
            SphereViewRegistry::get_or_insert(ws_id, cx, |cx| {
                let mut view =
                    RegentsWorkbenchView::new((shell, ws_id, wid), svc, sess, host, &init, cx);
                view._subscriptions.push(cx.observe(&ws, |t, w, cx| {
                    let ws = w.read(cx);
                    let vis = ws.active_sphere == CloakSphere::Regents && !ws.help_open;
                    let snap = t.session.read(cx).clone();
                    t.on_visibility_changed(vis, &snap, cx);
                }));
                view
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

        pub(crate) fn current_regents_destination(&self, cx: &Context<Self>) -> CloakDestination {
            SphereViewRegistry::<RegentsWorkbenchView>::get(cx.entity_id(), cx)
                .map(|view| view.read(cx).current_nav_destination())
                .unwrap_or_else(|| CloakDestination::regents(RegentsSubRoute::Gallery))
        }

        pub(crate) fn sync_regents_from_router(&self, cx: &mut Context<Self>) -> bool {
            let Some(CloakDestination::Regents { sub, item_id }) =
                crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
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

        pub(crate) fn render_regents_sphere(
            &self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl IntoElement {
            use crate::shared_shell::LayoutTier;
            use gpui_kit::component::{h_flex, v_flex};
            let _ = self.sync_regents_from_router(cx);
            let view = self.regents_view(cx);
            let row = h_flex()
                .id("regents-sphere-surface")
                .size_full()
                .min_w_0()
                .overflow_hidden();
            let Some(mode) = view.read(cx).st.prediction else {
                return row.child(view);
            };
            let compact =
                LayoutTier::from_viewport(window.viewport_size().width, window.rem_size())
                    .is_narrow();
            let (rail, tabs) = view.update(cx, |v, cx| {
                (
                    (!compact).then(|| v.render_product_rail(cx).into_any_element()),
                    v.prediction_tabs(cx),
                )
            });
            row.children(rail).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(tabs.px_4().pt_3().flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(self.render_quill_journal(Some(mode), window, cx)),
                    ),
            )
        }
    }
}

#[cfg(not(feature = "pack-regents-network"))]
mod disabled {
    use super::*;
    use cloak_ui_kit::EmptyState;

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

        pub fn apply_regents_sub_route(
            &mut self,
            _sub: Option<&str>,
            _item_id: Option<&str>,
            _cx: &mut Context<Self>,
        ) {
        }

        pub(crate) fn current_regents_destination(
            &self,
            _cx: &Context<Self>,
        ) -> cloak_platform::chrome::CloakDestination {
            cloak_platform::chrome::CloakDestination::regents(
                cloak_platform::chrome::RegentsSubRoute::Gallery,
            )
        }

        pub(crate) fn sync_regents_from_router(&self, cx: &mut Context<Self>) -> bool {
            crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
                matches!(d, cloak_platform::chrome::CloakDestination::Regents { .. })
            })
            .is_some()
        }

        pub(crate) fn render_regents_sphere(
            &self,
            _window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl IntoElement {
            let _ = self.sync_regents_from_router(cx);
            div()
                .id("regents-sphere-surface")
                .size_full()
                .min_w_0()
                .overflow_hidden()
                .child(
                    div().id("regents-pack-disabled").p_6().child(
                        EmptyState::new(
                            "regents-pack-disabled-card",
                            "Regents Network unavailable",
                            "This build doesn’t include account sync, SIWA or Phone Companion.",
                        )
                        .render(cx),
                    ),
                )
        }
    }
}

#[cfg(feature = "pack-regents-network")]
pub(crate) use enabled::{notify_regents_break_ui_changed, remove_regents_view};

#[cfg(not(feature = "pack-regents-network"))]
pub(crate) use disabled::notify_regents_break_ui_changed;
