//! Accounts, payments and private money in the shared desktop workspace.

#[cfg(feature = "pack-private-crypto")]
mod aztec;
#[cfg(feature = "pack-private-crypto")]
mod break_ui;
mod coinbase;
mod gnosis_vpn;
mod modals;
mod models;
#[cfg(feature = "pack-private-crypto")]
mod monerium;
mod rail_panels;
#[cfg(feature = "pack-private-crypto")]
mod seal;
mod shell;
mod state;
#[cfg(feature = "pack-private-crypto")]
mod tacit;
#[cfg(feature = "pack-private-crypto")]
mod zama;

use std::path::Path;

use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    PrivateClearSignRequest, PrivateFundsPostureDecision, PrivateFundsRailId,
};
use cloak_desktop_service::{
    DesktopService, LifecycleEvent, PresenceEvidence, ServiceError, ServiceSnapshot,
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute};
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, NoticeTone, PostureBanner, UiSurface, VaultWorkbench, WindowStore,
};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use wallet_clear_sign_core::{SafeTxInputCore, parse_checked_decimal};

use crate::spheres::shared_integration::{
    ApprovalArea, session_online_unlocked, spawn_bg_fenced, spawn_owner_presence_op,
};
use crate::workspace::WorkspaceWindow;

use self::models::rail_rows_for_mode_with_live;
use self::state::{
    ActivePrivateModal, PrivateFundsUiState, StagedConfirmEffect, WalletRead,
    ensure_window_eviction, ensure_window_inputs, money_destination,
    scrub_owned_clipboard_if_matching, sync_inputs_for_rail, update_window_state,
    with_window_state,
};

fn sync_pending_rail_inputs(window: &mut Window, cx: &mut Context<WorkspaceWindow>, win_id: &str) {
    #[cfg(feature = "pack-private-crypto")]
    {
        let (mon, aztec, zama, seal) = with_window_state(cx, win_id, |s| {
            (
                s.monerium.pending_sync_inputs,
                s.aztec.pending_sync_inputs,
                s.zama.pending_sync_inputs,
                s.seal.pending_sync_inputs,
            )
        });
        if mon {
            monerium::sync_monerium_inputs(window, cx, win_id);
        }
        if aztec {
            aztec::sync_aztec_inputs(window, cx, win_id);
        }
        if zama {
            zama::sync_zama_inputs(window, cx, win_id);
        }
        if seal {
            seal::sync_seal_inputs(window, cx, win_id);
        }
    }
    #[cfg(not(feature = "pack-private-crypto"))]
    let _ = (window, cx, win_id);
}

fn rail_value_card(rail: PrivateFundsRailId) -> Option<cloak_ui_kit::IntegrationCard> {
    use PrivateFundsRailId as R;
    cloak_ui_kit::IntegrationCard::find(match rail {
        R::Overview => return None,
        R::PrivacyPoolsV2 => "privacy_pools_v2",
        R::Zcash => "zcash_orchard",
        R::PqaiEthereum => "pqai_ethereum",
        R::Seal => "seal_pool",
        R::Aztec => "aztec",
        R::Zama => "zama",
        R::Monerium => "monerium",
        R::GnosisVpn => "gnosis-vpn",
        R::Coinbase => "coinbase",
        R::Railgun | R::Tacit | R::NativeSignerDefi => rail.key(),
    })
}

pub(super) fn coinbase_mark(size: f32) -> AnyElement {
    use cloak_ui_kit::{BrandMark, LucideIcon};
    BrandMark::squircle(LucideIcon::Landmark, 0x2674ff, 0x004bd8, size).into_any_element()
}

fn is_account(rail: PrivateFundsRailId) -> bool {
    matches!(
        rail,
        PrivateFundsRailId::Coinbase
            | PrivateFundsRailId::NativeSignerDefi
            | PrivateFundsRailId::Monerium
    )
}

const fn private_funds_sub_route_for_rail(rail: PrivateFundsRailId) -> PrivateFundsSubRoute {
    match rail {
        PrivateFundsRailId::Overview => PrivateFundsSubRoute::Overview,
        PrivateFundsRailId::PrivacyPoolsV2 => PrivateFundsSubRoute::PrivacyPools,
        PrivateFundsRailId::Railgun => PrivateFundsSubRoute::Railgun,
        PrivateFundsRailId::Zcash => PrivateFundsSubRoute::Zcash,
        PrivateFundsRailId::PqaiEthereum => PrivateFundsSubRoute::PqaiEthereum,
        PrivateFundsRailId::Tacit => PrivateFundsSubRoute::Tacit,
        PrivateFundsRailId::Seal => PrivateFundsSubRoute::Seal,
        PrivateFundsRailId::Aztec => PrivateFundsSubRoute::Aztec,
        PrivateFundsRailId::Zama => PrivateFundsSubRoute::Zama,
        PrivateFundsRailId::Monerium => PrivateFundsSubRoute::Monerium,
        PrivateFundsRailId::GnosisVpn => PrivateFundsSubRoute::GnosisVpn,
        PrivateFundsRailId::Coinbase => PrivateFundsSubRoute::Coinbase,
        PrivateFundsRailId::NativeSignerDefi => PrivateFundsSubRoute::HardwareCustody,
    }
}

pub(super) struct PresenceGate {
    pub fence: (u64, u64, bool),
    pub slot_of: fn(&mut PrivateFundsUiState) -> &mut Option<u64>,
    pub ui_gen: u64,
    pub seq: u64,
}

#[derive(Clone)]
pub(super) struct RailClearSignSpec {
    pub rail: PrivateFundsRailId,
    pub op_kind: &'static str,
    pub headline: String,
    pub chain_id: u64,
    pub is_mainnet: bool,
    pub production_opted_in: bool,
    pub target_address: String,
    pub value_wei_dec: Option<String>,
    pub calldata_hex: String,
    pub token: Option<(String, u8)>,
    pub amount_display: String,
    pub disclosure_note: &'static str,
    pub safe_tx: Option<SafeTxInputCore>,
    pub requested_micro_usd: Option<u64>,
}

impl RailClearSignSpec {
    pub fn simple(
        rail: PrivateFundsRailId,
        op_kind: &'static str,
        headline: impl Into<String>,
        (chain_id, is_mainnet): (u64, bool),
        target_address: impl Into<String>,
        amount_display: impl Into<String>,
        disclosure_note: &'static str,
    ) -> Self {
        Self {
            rail,
            op_kind,
            headline: headline.into(),
            chain_id,
            is_mainnet,
            production_opted_in: !is_mainnet,
            target_address: target_address.into(),
            value_wei_dec: None,
            calldata_hex: "0x".into(),
            token: None,
            amount_display: amount_display.into(),
            disclosure_note,
            safe_tx: None,
            requested_micro_usd: None,
        }
    }
    pub fn live_token(mut self, sym: impl Into<String>, dec: u8) -> Self {
        self.production_opted_in = true;
        self.token = Some((sym.into(), dec));
        self
    }
}

impl PrivateFundsUiState {
    fn monerium_snapshot(&self) -> Option<&cloak_desktop_service::MoneriumServiceSnapshot> {
        #[cfg(feature = "pack-private-crypto")]
        {
            self.monerium.snapshot.as_ref()
        }
        #[cfg(not(feature = "pack-private-crypto"))]
        {
            None
        }
    }

    fn rail_read_posture(
        &self,
        svc: &DesktopService,
        rail: PrivateFundsRailId,
    ) -> PrivateFundsPostureDecision {
        #[cfg(not(feature = "pack-private-crypto"))]
        let (monerium_prod, monerium_opt_in) = (false, false);
        #[cfg(feature = "pack-private-crypto")]
        let (monerium_prod, monerium_opt_in) = if rail == PrivateFundsRailId::Monerium {
            (
                self.monerium.environment.is_production(),
                self.monerium
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.production_unlocked),
            )
        } else {
            (false, false)
        };
        svc.evaluate_rail_posture(rail, monerium_prod, monerium_opt_in, false)
    }
    fn wallet_read_scope(&self) -> (u64, u64, u64) {
        (
            self.ui_generation,
            self.sync.service_generation,
            self.sync.policy_epoch,
        )
    }
}

impl WorkspaceWindow {
    #[cfg(not(feature = "pack-private-crypto"))]
    pub(crate) fn handle_monerium_oauth_deep_link(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_private_funds_sub_route(Some("monerium-sepa"), None, w, cx);
        self.pf_update(cx, |s| s.set_error("This build doesn’t include Monerium."));
    }

    pub(super) fn pf_update(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PrivateFundsUiState),
    ) {
        update_window_state(cx, &self.window_id, f);
        cx.notify();
    }

    pub(super) fn pf_spawn_bg<T: Send + 'static>(
        &self,
        require_tor: bool,
        slot_of: fn(&mut PrivateFundsUiState) -> &mut Option<u64>,
        on_blocked: impl FnOnce(&mut PrivateFundsUiState),
        work: impl FnOnce(DesktopService) -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, &mut PrivateFundsUiState, T, bool) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !session_online_unlocked(&live) || (require_tor && !live.tor_available) {
            return self.pf_update(cx, on_blocked);
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            *slot_of(s) = Some(seq);
            (s.ui_generation, seq)
        });
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, require_tor),
            work,
            move |this, out, live_ok, cx| {
                let wid = this.window_id.clone();
                let mut post_notify = false;
                let changed = with_window_state(cx, &wid, |s| {
                    if slot_of(s).take_if(|id| *id == seq).is_none() {
                        return false;
                    }
                    post_notify = apply(this, s, out, live_ok && s.ui_generation == ui_gen);
                    true
                });
                if changed || post_notify {
                    cx.notify();
                }
            },
        );
    }

    /// Runs a fenced owner-presence op for any rail with unified generation & busy-slot gating.
    pub(super) fn pf_presence_op<T: Send + 'static>(
        &self,
        prompt: String,
        gate: PresenceGate,
        before_exec: impl Fn(&mut PrivateFundsUiState, &ServiceSnapshot) -> bool + 'static,
        exec: impl FnOnce(DesktopService, PresenceEvidence) -> Result<T, ServiceError> + Send + 'static,
        on_done: impl FnOnce(&mut Self, Result<T, ServiceError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let PresenceGate {
            fence,
            slot_of,
            ui_gen,
            seq,
        } = gate;
        let wid = self.window_id.clone();
        spawn_owner_presence_op(
            cx,
            &self.service,
            ApprovalArea::Private,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if slot_of(s).take_if(|id| *id == seq).is_some()
                        && ok
                        && s.ui_generation == ui_gen
                    {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                let keep = with_window_state(cx, &wid, |s| {
                    let ok = now_opt.is_some_and(|now| {
                        s.ui_generation == ui_gen && *slot_of(s) == Some(seq) && before_exec(s, now)
                    });
                    if !ok {
                        slot_of(s).take_if(|id| *id == seq);
                    }
                    ok
                });
                cx.notify();
                keep
            },
            exec,
            move |t, out, ok, cx| {
                let current = with_window_state(cx, &t.window_id, |s| {
                    slot_of(s).take_if(|id| *id == seq).is_some() && ok && s.ui_generation == ui_gen
                });
                if current {
                    on_done(t, out, cx);
                }
                cx.notify();
            },
        );
    }

    /// Runs a fenced background rail op without enforcing online/unlocked upfront (for read/snap ops).
    pub(super) fn pf_rail_bg<T: Send + 'static>(
        &self,
        require_tor: bool,
        slot_of: fn(&mut PrivateFundsUiState) -> &mut Option<u64>,
        work: impl FnOnce(DesktopService) -> T + Send + 'static,
        on_done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            *slot_of(s) = Some(seq);
            (s.ui_generation, seq)
        });
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, require_tor),
            work,
            move |this, out, live_ok, cx| {
                let current = with_window_state(cx, &this.window_id, |s| {
                    slot_of(s).take_if(|id| *id == seq).is_some()
                        && live_ok
                        && s.ui_generation == ui_gen
                });
                if current {
                    on_done(this, out, cx);
                }
                cx.notify();
            },
        );
    }

    pub(crate) fn current_private_funds_destination(&self, cx: &App) -> CloakDestination {
        CloakDestination::PrivateFunds {
            sub: money_destination(cx, &self.window_id),
        }
    }

    pub fn apply_private_funds_sub_route(
        &mut self,
        sub: Option<&str>,
        item_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let win_id = self.window_id.clone();
        if let Some(target) = with_window_state(cx, &win_id, |s| s.apply_sub_route(sub, item_id)) {
            if target == PrivateFundsRailId::Overview {
                self.evict_private_funds_qr_slot(cx);
            }
            self.clear_rail_secrets("Switched Private Funds rail", cx);
            self.apply_rail_change_lifecycle(target, cx);
            let sess = self.session.read(cx).clone();
            ensure_window_inputs(window, cx, &win_id);
            sync_inputs_for_rail(window, cx, &win_id, target);
            sync_pending_rail_inputs(window, cx, &win_id);
            update_window_state(cx, &win_id, |s| {
                s.pending_input_sync = None;
                s.mark_session_synced(&sess);
            });
            self.active_review = None;
        }
        cx.notify();
    }

    fn take_private_funds_sub_route(&self, cx: &mut App) -> Option<&'static str> {
        match crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
            matches!(d, CloakDestination::PrivateFunds { .. })
        })? {
            CloakDestination::PrivateFunds { sub } => Some(sub.canonical_slug()),
            _ => None,
        }
    }

    pub(crate) fn sync_private_funds_from_router(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(sub) = self.take_private_funds_sub_route(cx) else {
            return false;
        };
        self.apply_private_funds_sub_route(Some(sub), None, w, cx);
        true
    }

    fn apply_rail_change_lifecycle(&self, target: PrivateFundsRailId, cx: &mut Context<Self>) {
        let _ = self
            .service
            .handle_lifecycle_event(LifecycleEvent::RailChanged {
                new_rail: target.key().into(),
            });
        let snap = self.service.snapshot().ok();
        if let Some(ref s) = snap {
            self.session.update(cx, |sess, _| sess.apply_snapshot(s));
        }
        self.funds.update(cx, |f, _| {
            if let Some(ref s) = snap {
                f.apply_snapshot(s);
            }
            f.selected_rail = target.key().into();
        });
    }

    pub(crate) fn teardown_private_funds_on_leave(&mut self, cx: &mut Context<Self>) {
        state::teardown_window_if_present(cx, &self.window_id);
        if let Ok(snap) = self.service.snapshot() {
            state::sync_window_stamp_if_present(cx, &self.window_id, &snap);
        }
        self.evict_private_funds_qr_slot(cx);
        self.service
            .teardown_custody_sidecars("Left Private Funds surface");
    }

    pub(crate) fn render_private_funds_sphere(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let win_id = self.window_id.clone();
        if let Some(target) = self
            .take_private_funds_sub_route(cx)
            .and_then(|sub| with_window_state(cx, &win_id, |s| s.apply_sub_route(Some(sub), None)))
        {
            self.apply_rail_change_lifecycle(target, cx);
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.active_review = None;
                    cx.notify();
                });
            });
        }
        let (sess, funds) = (self.session.read(cx).clone(), self.funds.read(cx).clone());
        let st = with_window_state(cx, &win_id, |s| {
            s.sync_with_session(&sess);
            s.clone()
        });
        if sess.private_locked() && self.break_ui_mode(cx) == BreakUiMode::Normal {
            if st.pending_clipboard_scrub || st.owned_clipboard_digest.is_some() {
                let (wid, svc) = (win_id.clone(), self.service.clone());
                cx.defer(move |cx| scrub_owned_clipboard_if_matching(cx, &wid, None, &svc));
            }
            let weak_ws = cx.weak_entity();
            let lock_mount = WindowStore::mount_hook(move |window, cx| {
                ensure_window_eviction(&win_id, window, cx);
                let sync_rail = with_window_state(cx, &win_id, |s| s.pending_input_sync.take());
                let _ = weak_ws.update(cx, |_, cx| {
                    if let Some(rail) = sync_rail {
                        sync_inputs_for_rail(window, cx, &win_id, rail);
                    }
                    sync_pending_rail_inputs(window, cx, &win_id);
                });
            });
            return div()
                .id("private-funds-surface")
                .size_full()
                .child(lock_mount)
                .child(self.render_private_unlock(cx))
                .into_any_element();
        }
        let terms_accepted = st.terms_accepted;
        let weak_ws = cx.weak_entity();
        let mount = WindowStore::mount_hook(move |window, cx| {
            ensure_window_eviction(&win_id, window, cx);
            let (sync_rail, need_focus) = with_window_state(cx, &win_id, |s| {
                (
                    s.pending_input_sync.take(),
                    terms_accepted && std::mem::take(&mut s.pending_modal_focus),
                )
            });
            #[cfg(feature = "pack-private-crypto")]
            let (new_mon, sync_mon, sync_aztec, sync_zama, sync_seal) =
                with_window_state(cx, &win_id, |s| {
                    (
                        s.active_rail == PrivateFundsRailId::Monerium
                            && s.monerium.inputs.is_none(),
                        s.monerium.pending_sync_inputs,
                        s.aztec.pending_sync_inputs,
                        s.zama.pending_sync_inputs,
                        s.seal.pending_sync_inputs,
                    )
                });
            let needs_inputs = sync_rail.is_some() || need_focus;
            #[cfg(feature = "pack-private-crypto")]
            let needs_inputs =
                needs_inputs || new_mon || sync_mon || sync_aztec || sync_zama || sync_seal;
            if needs_inputs {
                let _ = weak_ws.update(cx, |_, cx| {
                    ensure_window_inputs(window, cx, &win_id);
                    if let Some(rail) = sync_rail {
                        sync_inputs_for_rail(window, cx, &win_id, rail);
                    }
                    #[cfg(feature = "pack-private-crypto")]
                    if new_mon {
                        monerium::ensure_monerium_inputs(window, cx, &win_id);
                        monerium::sync_monerium_inputs(window, cx, &win_id);
                    }
                    sync_pending_rail_inputs(window, cx, &win_id);
                });
            }
            if need_focus
                && let Some(focus) = with_window_state(cx, &win_id, |s| {
                    s.inputs.as_ref().map(|i| i.surface_focus.clone())
                })
            {
                window.focus(&focus, cx);
            }
        });
        if !terms_accepted {
            return div()
                .id("private-funds-surface")
                .size_full()
                .child(mount)
                .child(self.render_terms_gate(cx))
                .into_any_element();
        }
        let posture = st.rail_read_posture(&self.service, st.active_rail);
        let locked_or_off = sess.offline_session_enforced
            || sess.security_profile == SecurityProfile::LocalOnly
            || sess.private_locked();
        let show_sidebar = !st.sidebar_hidden && window.viewport_size().width >= px(900.);
        let (spec, mode) = (st.active_rail.spec(), self.break_ui_mode(cx));
        let show_list = !locked_or_off
            && (st.active_rail != PrivateFundsRailId::Coinbase
                || mode != BreakUiMode::Normal
                || st
                    .coinbase
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.live_fetched));
        let shared_list = spec.list_heading.filter(|_| show_list).map(|heading| {
            let outcomes = if mode == BreakUiMode::Normal {
                self.service.list_clear_sign_outcomes()
            } else {
                Vec::new()
            };
            let rows = rail_rows_for_mode_with_live(&st, st.active_rail, mode, &outcomes);
            self.render_virtualized_rail_rows(&st, heading, spec.list_empty, rows, cx)
                .into_any_element()
        });
        let notices = [
            (NoticeTone::InfoBlue, "Status", st.status_banner.clone()),
            (
                NoticeTone::ErrorRed,
                "Action Blocked",
                st.error_banner.clone(),
            ),
        ];
        let mut notice_els: Vec<AnyElement> = Vec::new();
        if mode != BreakUiMode::Normal {
            notice_els.push(
                BreakUiHarness::preview_banner(
                    mode,
                    "Preview only. Wallet actions are unavailable and nothing will be sent.",
                    cx,
                )
                .into_any_element(),
            );
        }
        notice_els.extend(notices.into_iter().filter_map(|(t, h, m)| {
            m.map(|b| {
                PostureBanner::new(t, h)
                    .body(b)
                    .render(cx)
                    .into_any_element()
            })
        }));
        let mut wb = VaultWorkbench::new(
            "private-funds-workbench",
            "private-funds-main-pane",
            !show_sidebar,
        )
        .top_toolbar(div().px_3().pt_3().child(self.render_shared_toolbar(
            &st,
            &sess,
            &posture,
            show_sidebar,
            window,
            cx,
        )))
        .notices(notice_els)
        .maybe_modal(
            (!sess.private_locked())
                .then(|| {
                    self.render_active_private_modal(&st, sess.tor_available, locked_or_off, cx)
                })
                .flatten(),
        )
        .asset_section({
            let body = self.render_active_rail_content(&st, &sess, &funds, &posture, cx);
            if st.active_rail != PrivateFundsRailId::Coinbase
                && let Some(card) = rail_value_card(st.active_rail)
            {
                UiSurface::col()
                    .child(UiSurface::bar().justify_end().child(card.guide(cx)))
                    .child(body)
                    .into_any_element()
            } else {
                body
            }
        })
        .maybe_tx_section(shared_list);
        if show_sidebar {
            wb = wb.sidebar(self.render_rail_sidebar(&st, cx));
        }
        let body = wb.render().flex_1().min_h_0();
        v_flex()
            .id("private-funds-surface")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when_some(st.inputs.as_ref(), |el, i| el.track_focus(&i.surface_focus))
            .child(mount)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.close_private_modal(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(body)
            .into_any_element()
    }

    pub(crate) fn on_private_funds_break_ui_mode_changed(
        &mut self,
        prev: BreakUiMode,
        next: BreakUiMode,
        cx: &mut Context<Self>,
    ) {
        if cx
            .try_global::<state::PrivateFundsUiRegistry>()
            .is_some_and(|g| g.0.windows.contains_key(&self.window_id))
        {
            self.pf_update(cx, |s| s.on_break_ui_mode_changed(prev, next));
        }
    }

    fn load_wallet_view<T: Send + 'static>(
        &self,
        kind: WalletRead,
        read: impl FnOnce(&DesktopService) -> Result<T, ServiceError> + Send + 'static,
        apply: impl FnOnce(&mut PrivateFundsUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) || self.service.is_fixture_mode() {
            return;
        }
        let req = with_window_state(cx, &self.window_id, |s| {
            if !s.sync.tor_available
                || (s.privacy_shield_hidden && kind.shows_balances())
                || s.wallet_views.pending.is_some()
            {
                return None;
            }
            match kind {
                WalletRead::Prepare
                | WalletRead::PoolState
                | WalletRead::Prewarm
                | WalletRead::Reconcile
                | WalletRead::EphemeralAlloc
                | WalletRead::RailgunSync
                | WalletRead::RailgunPrewarm
                | WalletRead::RailgunPrepare
                | WalletRead::LeanPcsStatus => {}
                WalletRead::Quote => {
                    s.cs.plan
                        .as_ref()
                        .filter(|p| p.rail == PrivateFundsRailId::Overview)?;
                    s.wallet_views.quote = None;
                }
                WalletRead::Pool => s.wallet_views.pool = None,
                WalletRead::Vaults => {
                    s.wallet_views.vaults = None;
                    s.wallet_views.sweep = None;
                }
                WalletRead::Sweep(_) => s.wallet_views.sweep = None,
            }
            let seq = s.next_async_seq();
            s.wallet_views.pending = Some((kind, seq));
            s.error_banner = None;
            Some((seq, s.wallet_read_scope(), s.ppv2.chain))
        });
        let Some((seq, (ui_gen, sgen, epoch), chain)) = req else {
            return;
        };
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (sgen, epoch, true),
            move |svc| {
                svc.snapshot()
                    .ok()
                    .filter(|s| ApprovalArea::Private.matches(s, sgen, epoch, true))
                    .map(|_| read(&svc))
            },
            move |this, result, live_ok, cx| {
                let valid = !this.is_any_break_ui_active(cx) && live_ok;
                let mut expiry = None;
                this.pf_update(cx, |s| {
                    if s.wallet_views.pending != Some((kind, seq)) {
                        return;
                    }
                    s.wallet_views.pending = None;
                    let scope_ok = s.wallet_read_scope() == (ui_gen, sgen, epoch)
                        && (matches!(
                            kind,
                            WalletRead::RailgunSync
                                | WalletRead::RailgunPrewarm
                                | WalletRead::RailgunPrepare
                                | WalletRead::LeanPcsStatus
                        ) || s.ppv2.chain == chain);
                    if !valid || !scope_ok {
                        return;
                    }
                    let Some(res) =
                        result.filter(|_| !s.privacy_shield_hidden || !kind.shows_balances())
                    else {
                        return;
                    };
                    match res {
                        Ok(value) => {
                            apply(s, value);
                            if kind == WalletRead::Prepare {
                                expiry =
                                    s.cs.plan
                                        .as_ref()
                                        .and_then(|p| p.prepared_pool.as_ref())
                                        .and_then(|q| {
                                            chrono::DateTime::from_timestamp(q.expires_at_unix, 0)
                                        });
                            } else if kind == WalletRead::RailgunPrepare {
                                expiry =
                                    s.cs.plan
                                        .as_ref()
                                        .and_then(|p| p.prepared_railgun.as_ref())
                                        .and_then(|q| {
                                            chrono::DateTime::from_timestamp(q.expires_at_unix, 0)
                                        });
                            } else if kind == WalletRead::Quote
                                && let Some(plan) = s.cs.plan.clone()
                            {
                                expiry = state::quote_expiry(&plan, s.wallet_views.quote.as_ref());
                                if expiry.is_some() {
                                    s.record_local_preview(&plan);
                                }
                            }
                        }
                        Err(err) => {
                            if kind == WalletRead::Quote {
                                s.discard_quote();
                            } else if matches!(kind, WalletRead::Sweep(_)) {
                                s.wallet_views.vaults = None;
                            }
                            s.set_error(err.to_string());
                        }
                    }
                });
                if let Some(deadline) = expiry {
                    Self::repaint_at_expiry(deadline, cx);
                }
            },
        );
    }

    fn repaint_at_expiry(deadline: chrono::DateTime<chrono::Utc>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let wait = (deadline - chrono::Utc::now()).to_std().unwrap_or_default();
            cx.background_executor().timer(wait).await;
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn load_wallet_activity(&self, st: &PrivateFundsUiState, cx: &mut Context<Self>) {
        use state::ActivityLoad::*;
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let seq = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.activity.load = Reading(seq);
            seq
        });
        spawn_bg_fenced(
            cx,
            &self.service,
            (st.sync.service_generation, st.sync.policy_epoch, false),
            |svc| models::wallet_activity(&svc),
            move |this, res, live_ok, cx| {
                let preview = this.is_any_break_ui_active(cx);
                this.pf_update(cx, |s| {
                    if matches!(s.activity.load, Reading(cur) if cur == seq) {
                        s.activity.load = if preview || s.privacy_shield_hidden {
                            Idle
                        } else {
                            match res {
                                Ok(rows) if live_ok => Ready(rows.into()),
                                _ => Failed,
                            }
                        };
                    }
                });
            },
        );
    }

    pub(super) fn export_wallet_activity(&self, csv: String, cx: &mut Context<Self>) {
        use cloak_core::storage::{reject_symlink_path, set_owner_only_file_permissions};
        use std::io::Write;
        let (ui, sgen, epoch) = with_window_state(cx, &self.window_id, |s| s.wallet_read_scope());
        let picker = cx.prompt_for_new_path(&self.service.data_dir(), Some("wallet-activity.csv"));
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if this.pf_posture_stale(sgen, epoch)
                    || this.break_ui_mode(cx) != BreakUiMode::Normal
                {
                    return;
                }
                this.pf_update(cx, |s| {
                    if s.ui_generation != ui
                        || s.privacy_shield_hidden
                        || s.overview_tab != state::OverviewTab::Activity
                    {
                        return;
                    }
                    let save = || -> std::io::Result<()> {
                        reject_symlink_path(&path)?;
                        let mut f = tempfile::NamedTempFile::new_in(
                            path.parent().unwrap_or(Path::new(".")),
                        )?;
                        set_owner_only_file_permissions(f.path())?;
                        f.write_all(csv.as_bytes())?;
                        f.persist_noclobber(&path)?;
                        Ok(())
                    };
                    match save() {
                        Ok(()) => s.set_status(
                            "Saved matching activity without addresses, hashes or memos.",
                        ),
                        Err(_) => s.set_error(
                            "Couldn’t save activity. Choose a new filename in a writable folder.",
                        ),
                    }
                });
            });
        })
        .detach();
    }

    pub(super) fn switch_private_rail(
        &mut self,
        target: PrivateFundsRailId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let win_id = self.window_id.clone();
        let from = self.current_private_funds_destination(cx);
        let prev = with_window_state(cx, &win_id, |s| s.active_rail);
        if prev != target {
            self.apply_rail_change_lifecycle(target, cx);
            self.active_review = None;
            self.refresh_all_stores(cx);
        }
        let sess = self.session.read(cx).clone();
        update_window_state(cx, &win_id, |s| {
            if prev != target {
                s.force_volatile_teardown(None, true);
                s.pending_input_sync = None;
                s.filter_query.clear();
                s.active_modal = ActivePrivateModal::None;
                s.status_banner = None;
                s.error_banner = None;
                s.mark_session_synced(&sess);
            }
            s.active_rail = target;
        });
        ensure_window_inputs(window, cx, &win_id);
        if prev != target {
            sync_inputs_for_rail(window, cx, &win_id, target);
            sync_pending_rail_inputs(window, cx, &win_id);
            self.record_sub_navigation(
                from,
                CloakDestination::PrivateFunds {
                    sub: private_funds_sub_route_for_rail(target),
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn lock_and_wipe_private_funds(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .service
            .handle_lifecycle_event(LifecycleEvent::LockPrivate);
        self.active_review = None;
        self.refresh_all_stores(cx);
        let (sess, win_id) = (self.session.read(cx).clone(), self.window_id.clone());
        let rail = with_window_state(cx, &win_id, |s| {
            s.force_volatile_teardown(Some("Locked. Private details cleared."), true);
            s.pending_input_sync = None;
            s.mark_session_synced(&sess);
            s.active_rail
        });
        sync_inputs_for_rail(window, cx, &win_id, rail);
        sync_pending_rail_inputs(window, cx, &win_id);
        cx.notify();
    }

    pub(super) fn reconcile_private_rail_pending(
        &mut self,
        rail: PrivateFundsRailId,
        tx_ref: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.service.is_fixture_mode() || self.is_any_break_ui_active(cx) {
            return;
        }
        if rail == PrivateFundsRailId::PrivacyPoolsV2
            && let Some(id) = tx_ref
        {
            self.read_pool_status(Some(id.to_owned()), cx);
        } else if rail == PrivateFundsRailId::Zcash {
            let (addr, mut ids) = with_window_state(cx, &self.window_id, |s| {
                (
                    s.runtime.zcash_unified_address.clone(),
                    s.runtime.zcash_unknown_outcome_txs.clone(),
                )
            });
            ids.retain(|id| tx_ref.is_none_or(|t| t == id.as_str()));
            let Some(address) = addr.filter(|_| !ids.is_empty()) else {
                return;
            };
            self.load_wallet_view(
                WalletRead::Reconcile,
                move |svc| svc.reconcile_zcash_pending(&address, &ids),
                |s, pending| {
                    s.runtime.status_gen = None;
                    s.runtime.all.zcash_pending_txids.clone_from(&pending);
                    s.runtime.zcash_unknown_outcome_txs = pending;
                    s.set_status(format!(
                        "Zcash status checked. {} still pending.",
                        s.runtime.zcash_unknown_outcome_txs.len()
                    ));
                },
                cx,
            );
        }
    }

    fn read_pool_status(&self, id: Option<String>, cx: &mut Context<Self>) {
        let scope = with_window_state(cx, &self.window_id, |s| {
            let chain = rail_panels::ppv2_chain_meta(s.ppv2.chain).0;
            if s.active_rail != PrivateFundsRailId::PrivacyPoolsV2
                || s.runtime.chain_id != Some(chain)
                || s.cs.dispatch_gen.is_some()
            {
                return None;
            }
            if let Some(id) = &id
                && !s.ppv2.readiness.as_ref()?.in_flight_op_ids.contains(id)
            {
                return None;
            }
            Some((chain, s.runtime.all.wallet_session?))
        });
        if let Some((chain, session)) = scope {
            self.load_wallet_view(
                WalletRead::PoolState,
                move |svc| svc.privacy_pool_readiness(chain, session, id.as_deref()),
                PrivateFundsUiState::apply_pool_readiness,
                cx,
            );
        }
    }

    pub(super) fn stage_rail_clear_sign(
        &mut self,
        spec: RailClearSignSpec,
        effect: Option<StagedConfirmEffect>,
        cx: &mut Context<Self>,
    ) {
        let (rev, session) = with_window_state(cx, &self.window_id, |s| {
            (s.cs.bump_revision(), s.runtime.all.wallet_session)
        });
        let value_wei_dec = resolve_rail_value_wei_dec(&spec);
        let (token_symbol, token_decimals) = spec.token.unzip();
        let req = PrivateClearSignRequest {
            rail: spec.rail,
            operation_kind: spec.op_kind.into(),
            headline: spec.headline,
            chain_id: spec.chain_id,
            is_mainnet: spec.is_mainnet,
            production_opted_in: spec.production_opted_in,
            target_address: spec.target_address,
            value_wei_dec,
            calldata_hex: spec.calldata_hex,
            token_symbol,
            token_decimals,
            amount_display: spec.amount_display,
            disclosure_note: spec.disclosure_note.into(),
            safe_tx: spec.safe_tx,
            requested_micro_usd: spec.requested_micro_usd,
            revision: rev,
        };
        if req.rail == PrivateFundsRailId::PrivacyPoolsV2
            && !self.service.is_fixture_mode()
            && !self.is_any_break_ui_active(cx)
        {
            if let Some(session) = session {
                self.load_wallet_view(
                    WalletRead::Prepare,
                    move |svc| svc.prepare_privacy_pool(req, session),
                    |s, plan| {
                        if s.cs.revision == plan.revision
                            && rail_panels::ppv2_chain_meta(s.ppv2.chain).0 == plan.chain_id
                        {
                            s.stage_review(plan, None);
                        }
                    },
                    cx,
                );
            }
        } else if req.rail == PrivateFundsRailId::Railgun
            && !self.service.is_fixture_mode()
            && !self.is_any_break_ui_active(cx)
        {
            if let Some(session) = session {
                self.load_wallet_view(
                    WalletRead::RailgunPrepare,
                    move |svc| svc.prepare_railgun_op(req, session),
                    |s, plan| {
                        if s.cs.revision == plan.revision
                            && rail_panels::railgun_chain_meta(s.preview.railgun_chain).0
                                == plan.chain_id
                        {
                            s.stage_review(plan, None);
                        }
                    },
                    cx,
                );
            }
        } else {
            self.open_clear_sign_plan(&req, effect, cx);
        }
    }

    pub(super) fn open_clear_sign_plan(
        &mut self,
        req: &PrivateClearSignRequest,
        effect: Option<StagedConfirmEffect>,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.build_private_clear_sign_review(req);
        if let Ok(plan) = &res
            && plan.rail == PrivateFundsRailId::Overview
            && let Some(deadline) = state::quote_expiry(plan, None)
        {
            Self::repaint_at_expiry(deadline, cx);
        }
        self.pf_update(cx, |s| {
            s.discard_quote();
            match res {
                Ok(plan) => {
                    if plan.rail == PrivateFundsRailId::Overview && self.service.is_fixture_mode() {
                        s.record_local_preview(&plan);
                    }
                    s.stage_review(plan, effect);
                }
                Err(err) => {
                    s.cs.staged_effect = None;
                    s.error_banner = Some(err.to_string());
                }
            }
        });
    }

    pub(super) fn handle_rail_row_action(
        &mut self,
        rail: PrivateFundsRailId,
        action_label: &str,
        payload: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action_label == "Reconcile" {
            self.reconcile_private_rail_pending(rail, Some(payload), cx);
        } else if rail == PrivateFundsRailId::GnosisVpn {
            self.handle_gnosis_vpn_row_action(action_label, payload, cx);
        } else {
            self.pf_update(cx, |s| {
                s.set_status(format!(
                    "{}: {action_label} ({payload}) requires an attached verified custody sidecar.",
                    rail.spec().short_label
                ));
            });
        }
    }
}

fn resolve_rail_value_wei_dec(spec: &RailClearSignSpec) -> String {
    if let Some(raw) = spec
        .value_wei_dec
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return raw.to_owned();
    }
    if let Some(raw) = spec
        .safe_tx
        .as_ref()
        .map(|s| s.value_wei.trim())
        .filter(|s| !s.is_empty())
    {
        return raw.to_owned();
    }
    if spec.token.is_none()
        && let Some(wei) = parse_native_wei_from_display(&spec.amount_display)
    {
        return wei;
    }
    "0".to_owned()
}

fn native_unit_decimals(unit: &str) -> Option<u8> {
    match unit.to_ascii_uppercase().as_str() {
        "ETH" | "XDAI" | "POL" | "MATIC" => Some(18),
        "GWEI" => Some(9),
        "WEI" => Some(0),
        _ => None,
    }
}

fn parse_native_wei_from_display(display: &str) -> Option<String> {
    let mut parts = display.split_whitespace();
    if let (Some(raw), Some(unit), None) = (parts.next(), parts.next(), parts.next())
        && let Some(dec) = native_unit_decimals(unit)
    {
        return Some(parse_checked_decimal(raw, dec).map_or_else(
            |_| format!("invalid-amount:{display}"),
            |u| u.to_dec_string(),
        ));
    }
    display
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|w| native_unit_decimals(w).is_some())
        .then(|| format!("invalid-amount:{display}"))
}
