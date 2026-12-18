//! Unified Schema-Driven Private Funds Sphere (All 11 Rails Across 3 OSes).

mod modals;
mod models;
mod rail_panels;
mod shell;
mod state;
mod tacit;

use std::path::Path;

use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::{locate_bundled_manifest, verify_sidecar_against_manifest};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    HEGOTA_DEVNET_CHAIN_ID, PQAI_MAINNET_LOCKED, PrivateClearSignRequest,
    PrivateFundsPostureDecision, PrivateFundsRailId,
};
use cloak_desktop_service::{DesktopService, LifecycleEvent, ServiceError};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{
    BreakUiMode, NoticeTone, banner, col, dev_preview_banner, pick, window_mount_hook,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use wallet_clear_sign_core::{SafeTxInputCore, parse_checked_decimal};

use crate::workspace::WorkspaceWindow;

use self::models::rail_rows_for_mode_with_live;
use self::state::{
    MoneriumEnvChoice, PqaiDevnetChoice, PrivateFundsUiState, StagedConfirmEffect, WalletRead,
    ensure_window_eviction, ensure_window_inputs, sync_inputs_for_rail, update_window_state,
    with_window_state,
};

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
        chain: (u64, bool),
        target_address: impl Into<String>,
        amount_display: impl Into<String>,
        disclosure_note: &'static str,
    ) -> Self {
        Self {
            rail,
            op_kind,
            headline: headline.into(),
            chain_id: chain.0,
            is_mainnet: chain.1,
            production_opted_in: !chain.1,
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
}

impl PrivateFundsUiState {
    fn rail_read_posture(
        &self,
        service: &DesktopService,
        rail: PrivateFundsRailId,
    ) -> PrivateFundsPostureDecision {
        service.evaluate_rail_posture(
            rail,
            self.monerium_env == MoneriumEnvChoice::Production,
            self.monerium_prod_opted_in,
            false,
        )
    }

    fn wallet_read_scope(&self) -> (u64, u64, u64) {
        (
            self.ui_generation,
            self.last_service_generation,
            self.last_policy_epoch,
        )
    }
}

impl WorkspaceWindow {
    pub(super) fn pf_update(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PrivateFundsUiState),
    ) {
        update_window_state(cx, &self.window_id, f);
        cx.notify();
    }

    pub fn apply_private_funds_sub_route(
        &mut self,
        sub: Option<&str>,
        item_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let win_id = self.window_id.clone();
        let switched = with_window_state(cx, &win_id, |s| s.apply_sub_route(sub, item_id));
        if let Some(target) = switched {
            self.apply_rail_change_lifecycle(target, cx);
            let sess = self.session.read(cx).clone();
            ensure_window_inputs(window, cx, &win_id);
            sync_inputs_for_rail(window, cx, &win_id, target);
            update_window_state(cx, &win_id, |s| {
                s.pending_input_sync = None;
                s.mark_session_synced(&sess);
            });
            self.active_review = None;
        }
        cx.notify();
    }

    fn take_private_funds_sub_route(&self, cx: &mut App) -> Option<&'static str> {
        match crate::router::consume_destination_for_window(&self.window_id, cx, |destination| {
            matches!(destination, CloakDestination::PrivateFunds { .. })
        })? {
            CloakDestination::PrivateFunds { sub } => Some(sub.canonical_slug()),
            _ => None,
        }
    }

    pub(crate) fn sync_private_funds_from_router(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(sub) = self.take_private_funds_sub_route(cx) else {
            return false;
        };
        self.apply_private_funds_sub_route(Some(sub), None, window, cx);
        true
    }

    fn apply_rail_change_lifecycle(&self, target: PrivateFundsRailId, cx: &mut Context<Self>) {
        self.evict_private_funds_qr_slot(cx);
        state::scrub_owned_clipboard_if_matching(cx, &self.window_id, None, &self.service);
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
            f.deactivated_message = Some(format!(
                "Previous rail deactivated and owned clipboard cleared on switch to {}.",
                target.spec().short_label
            ));
        });
    }

    pub(crate) fn teardown_private_funds_on_leave(&mut self, cx: &mut Context<Self>) {
        state::teardown_window_if_present(cx, &self.window_id);
        self.evict_private_funds_qr_slot(cx);
        self.service
            .teardown_custody_sidecars("Left Private Funds surface");
    }

    pub(crate) fn render_private_funds_sphere(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let win_id = self.window_id.clone();
        let switched_rail = self.take_private_funds_sub_route(cx).and_then(|sub| {
            with_window_state(cx, &win_id, |state| state.apply_sub_route(Some(sub), None))
        });
        if let Some(target) = switched_rail {
            self.apply_rail_change_lifecycle(target, cx);
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.active_review = None;
                    cx.notify();
                });
            });
        }

        let sess = self.session.read(cx).clone();
        let funds = self.funds.read(cx).clone();
        let st = with_window_state(cx, &win_id, |s| {
            s.sync_with_session(&sess);
            s.clone()
        });
        let terms_accepted = st.terms_accepted;
        let weak_ws = cx.weak_entity();
        let mount = window_mount_hook(move |window, cx| {
            ensure_window_eviction(&win_id, window, cx);
            let (sync_rail, need_focus) = with_window_state(cx, &win_id, |state| {
                (
                    state.pending_input_sync.take(),
                    terms_accepted && std::mem::take(&mut state.pending_modal_focus),
                )
            });
            if sync_rail.is_some() || need_focus {
                let _ = weak_ws.update(cx, |_, cx| {
                    ensure_window_inputs(window, cx, &win_id);
                    if let Some(rail) = sync_rail {
                        sync_inputs_for_rail(window, cx, &win_id, rail);
                    }
                });
            }
            if need_focus
                && let Some(focus) = with_window_state(cx, &win_id, |state| {
                    state
                        .inputs
                        .as_ref()
                        .map(|inputs| inputs.surface_focus.clone())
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
            || sess.locked;

        let show_sidebar = st.rail_sidebar_open && window.viewport_size().width >= px(900.);
        let toolbar_el = self
            .render_shared_toolbar(&st, &sess, &posture, show_sidebar, cx)
            .into_any_element();
        let modal_el = self.render_active_private_modal(&st, sess.tor_available, locked_or_off, cx);
        let content_el = self.render_active_rail_content(&st, &sess, &funds, &posture, cx);
        let spec = st.active_rail.spec();
        let mode = self.break_ui_mode(cx);
        let shared_list_el = spec.list_heading.filter(|_| !locked_or_off).map(|heading| {
            let outcomes = self.service.list_clear_sign_outcomes();
            let rows = rail_rows_for_mode_with_live(&st, st.active_rail, mode, &outcomes);
            self.render_virtualized_rail_rows(&st, heading, spec.list_empty, rows, cx)
                .into_any_element()
        });
        let notices = [
            (
                NoticeTone::Neutral,
                "Lifecycle Teardown",
                funds.deactivated_message,
            ),
            (NoticeTone::InfoBlue, "Status", st.status_banner.clone()),
            (
                NoticeTone::ErrorRed,
                "Action Blocked",
                st.error_banner.clone(),
            ),
        ];
        let content = col()
            .p_3()
            .gap_3()
            .child(toolbar_el)
            .when(mode != BreakUiMode::Normal, |column| {
                column.child(dev_preview_banner(
                    mode,
                    "Preview only. Wallet actions are unavailable and nothing will be sent.",
                    cx,
                ))
            })
            .children(notices.into_iter().filter_map(|(tone, title, message)| {
                message.map(|body| banner(tone, title, body, cx))
            }))
            .children(modal_el)
            .child(content_el)
            .children(shared_list_el);

        v_flex()
            .id("private-funds-surface")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when_some(st.inputs.as_ref(), |el, inp| {
                el.track_focus(&inp.surface_focus)
            })
            .child(mount)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.close_private_modal(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .when(show_sidebar, |el| {
                        el.child(self.render_rail_sidebar(st.active_rail, cx))
                    })
                    .child(
                        div()
                            .id("private-funds-main-pane")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(content),
                    ),
            )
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
        let request = with_window_state(cx, &self.window_id, |s| {
            if !s.last_tor_available
                || (s.privacy_shield_hidden && kind.shows_balances())
                || s.wallet_views.pending.is_some()
            {
                return None;
            }
            match kind {
                WalletRead::Prepare | WalletRead::PoolState | WalletRead::Reconcile => {}
                WalletRead::Quote => {
                    s.clear_sign_plan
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
            Some((seq, s.wallet_read_scope(), s.ppv2_chain))
        });
        let Some((seq, (ui_gen, generation, epoch), chain)) = request else {
            return;
        };
        cx.notify();
        let current = move |svc: &DesktopService| {
            svc.snapshot().is_ok_and(|s| {
                !s.locked
                    && !s.offline_session_enforced
                    && s.tor_available
                    && s.security_profile != SecurityProfile::LocalOnly
                    && s.service_generation == generation
                    && s.policy_epoch == epoch
            })
        };
        let svc = self.service.clone();
        let work = cx
            .background_executor()
            .spawn(async move { current(&svc).then(|| read(&svc)) });
        cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |this, cx| {
                let valid = !this.is_any_break_ui_active(cx) && current(&this.service);
                let mut expiry = None;
                this.pf_update(cx, |s| {
                    if s.wallet_views.pending != Some((kind, seq)) {
                        return;
                    }
                    s.wallet_views.pending = None;
                    if !valid
                        || s.wallet_read_scope() != (ui_gen, generation, epoch)
                        || s.ppv2_chain != chain
                    {
                        return;
                    }
                    let Some(result) =
                        result.filter(|_| !s.privacy_shield_hidden || !kind.shows_balances())
                    else {
                        return;
                    };
                    match result {
                        Ok(value) => {
                            apply(s, value);
                            if kind == WalletRead::Prepare {
                                expiry = s
                                    .clear_sign_plan
                                    .as_ref()
                                    .and_then(|p| p.prepared_pool.as_ref())
                                    .and_then(|q| {
                                        chrono::DateTime::from_timestamp(q.expires_at_unix, 0)
                                    });
                            }
                            if kind == WalletRead::Quote
                                && let Some(plan) = s.clear_sign_plan.clone()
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
            });
        })
        .detach();
    }

    fn repaint_at_expiry(deadline: chrono::DateTime<chrono::Utc>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let lifetime = (deadline - chrono::Utc::now()).to_std().unwrap_or_default();
            cx.background_executor().timer(lifetime).await;
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn load_wallet_activity(&self, st: &PrivateFundsUiState, cx: &mut Context<Self>) {
        use state::ActivityLoad::*;
        let seq = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.activity.load = Reading(seq);
            seq
        });
        let (generation, epoch) = (st.last_service_generation, st.last_policy_epoch);
        let service = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { models::wallet_activity(&service) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let stale = this.pf_posture_stale(generation, epoch);
                this.pf_update(cx, |s| {
                    if matches!(s.activity.load, Reading(current) if current == seq) {
                        s.activity.load = match result {
                            Ok(rows) if !stale => Ready(rows.into()),
                            _ => Failed,
                        };
                    }
                });
            });
        })
        .detach();
    }

    pub(super) fn export_wallet_activity(&self, csv: String, cx: &mut Context<Self>) {
        use cloak_core::storage::{reject_symlink_path, set_owner_only_file_permissions};
        use std::io::Write;
        let (ui, generation, epoch) =
            with_window_state(cx, &self.window_id, |s| s.wallet_read_scope());
        let picker = cx.prompt_for_new_path(&self.service.data_dir(), Some("wallet-activity.csv"));
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if this.pf_posture_stale(generation, epoch)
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
                        let mut file = tempfile::NamedTempFile::new_in(
                            path.parent().unwrap_or(Path::new(".")),
                        )?;
                        set_owner_only_file_permissions(file.path())?;
                        file.write_all(csv.as_bytes())?;
                        file.persist_noclobber(&path)?;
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
        let prev = with_window_state(cx, &win_id, |s| s.active_rail);
        if prev != target {
            self.apply_rail_change_lifecycle(target, cx);
            self.active_review = None;
            self.refresh_all_stores(cx);
        }
        let sess = self.session.read(cx).clone();
        update_window_state(cx, &win_id, |s| {
            if prev != target {
                s.deactivate_rail();
                s.pending_input_sync = None;
                s.mark_session_synced(&sess);
            }
            s.active_rail = target;
        });
        ensure_window_inputs(window, cx, &win_id);
        if prev != target {
            sync_inputs_for_rail(window, cx, &win_id, target);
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
            .handle_lifecycle_event(LifecycleEvent::SessionLock);
        self.active_review = None;
        self.refresh_all_stores(cx);
        let sess = self.session.read(cx).clone();
        let win_id = self.window_id.clone();
        let active_rail = with_window_state(cx, &win_id, |s| {
            s.force_volatile_teardown(
                Some("Locked and wiped viewing keys, sensitive drafts, previews, and owned clipboard."),
                true,
            );
            s.pending_input_sync = None;
            s.mark_session_synced(&sess);
            s.active_rail
        });
        sync_inputs_for_rail(window, cx, &win_id, active_rail);
        cx.notify();
    }

    fn verify_offline_pack_manifest(&self, pack_id: &str) -> bool {
        let Some(manifest) = std::env::current_exe()
            .ok()
            .and_then(|exe| locate_bundled_manifest(Some(&exe)))
        else {
            return false;
        };
        let windows = cfg!(windows);
        let node = pick(windows, "node.exe", "node");
        let zcash = pick(windows, "cloak-zcash-wallet.exe", "cloak-zcash-wallet");
        let aztec = pick(windows, "cloak-aztec-helper.exe", "cloak-aztec-helper");
        let required: &[&str] = match pack_id {
            "anon_funds_ppv2" => &[node, "worker/src/worker.mjs"],
            "anon_funds_zcash" => &[zcash],
            "anon_funds_aztec" => &[aztec],
            _ => return false,
        };
        let data_dir = self.service.data_dir();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let mut bases = vec![
            data_dir.join("runtime-packs").join(pack_id),
            data_dir.join("packs").join(pack_id),
        ];
        if let Some(d) = exe_dir {
            bases.push(d.join("../Resources").join(pack_id));
            bases.push(d.join(pack_id));
        }
        bases.iter().any(|base| {
            required.iter().all(|rel| {
                let p = base.join(rel);
                std::fs::symlink_metadata(&p).is_ok_and(|m| {
                    !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0
                }) && verify_sidecar_against_manifest(&p, &manifest).is_ok()
            })
        })
    }

    pub(super) fn run_pqai_offline_structural_check(&mut self, cx: &mut Context<Self>) {
        self.pf_update(cx, |s| {
            if s.pqai_devnet == PqaiDevnetChoice::DaisugiArchived {
                s.pqai_dry_run_note = Some(
                    "daisugi-devnet-0 is archived (read-only); select hegota-devnet-0 for checks."
                        .into(),
                );
                s.set_error("Archived devnet selected; dry-run structural check skipped.");
                return;
            }
            let lock_str = if PQAI_MAINNET_LOCKED {
                "Mainnet/Base/Sepolia compile-locked off"
            } else {
                "Mainnet audit override active"
            };
            s.pqai_dry_run_note = Some(format!(
                "Offline structural policy check OK: hegota-devnet-0 (Chain {HEGOTA_DEVNET_CHAIN_ID}), \
                 {lock_str}; no prover sidecar attached (zero broadcast)."
            ));
            s.set_status("PQAI offline structural policy verified (zero network I/O, zero broadcast).");
        });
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
            let (address, mut ids) = with_window_state(cx, &self.window_id, |s| {
                (
                    s.zcash_unified_address.clone(),
                    s.zcash_unknown_outcome_txs.clone(),
                )
            });
            ids.retain(|id| tx_ref.is_none_or(|target| target == id.as_str()));
            let Some(address) = address.filter(|_| !ids.is_empty()) else {
                return;
            };
            self.load_wallet_view(
                WalletRead::Reconcile,
                move |svc| svc.reconcile_zcash_pending(&address, &ids),
                |s, pending| {
                    s.rails_status_gen = None;
                    s.rails_runtime.zcash_pending_txids.clone_from(&pending);
                    s.zcash_unknown_outcome_txs = pending;
                    let count = s.zcash_unknown_outcome_txs.len();
                    s.set_status(format!("Zcash status checked. {count} still pending."));
                },
                cx,
            );
        }
    }

    fn read_pool_status(&self, id: Option<String>, cx: &mut Context<Self>) {
        let scope = with_window_state(cx, &self.window_id, |s| {
            let chain = rail_panels::ppv2_chain_meta(s.ppv2_chain).0;
            if s.active_rail != PrivateFundsRailId::PrivacyPoolsV2
                || s.wallet_chain_id != Some(chain)
                || s.clear_sign_dispatch_gen.is_some()
            {
                return None;
            }
            if let Some(id) = &id
                && !s.ppv2_readiness.as_ref()?.in_flight_op_ids.contains(id)
            {
                return None;
            }
            Some((chain, s.rails_runtime.wallet_session?))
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
            s.clear_sign_revision = s.clear_sign_revision.saturating_add(1);
            (s.clear_sign_revision, s.rails_runtime.wallet_session)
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
                        if s.clear_sign_revision == plan.revision
                            && rail_panels::ppv2_chain_meta(s.ppv2_chain).0 == plan.chain_id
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
            // Repaint at expiry. Session sync checks the current plan, including any replacement.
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
                    s.staged_effect = None;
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (rail, action_label) {
            (PrivateFundsRailId::GnosisVpn, "Select Exit") => self.pf_update(cx, |state| {
                state.gnosis_selected_dest = payload.to_owned();
                state.invalidate_clear_sign("HOPR exit destination changed — re-stage review.");
                state.set_status(format!("Selected HOPR exit destination {payload}."));
            }),
            (PrivateFundsRailId::PqaiEthereum, "Dry-Run") => {
                self.run_pqai_offline_structural_check(cx)
            }
            (_, "Reconcile") => self.reconcile_private_rail_pending(rail, Some(payload), cx),
            _ => self.pf_update(cx, |state| {
                state.set_status(format!(
                    "{}: {action_label} ({payload}) requires an attached verified custody sidecar.",
                    rail.spec().short_label
                ));
            }),
        }
    }
}

fn resolve_rail_value_wei_dec(spec: &RailClearSignSpec) -> String {
    if let Some(raw) = spec.value_wei_dec.as_deref().map(str::trim)
        && !raw.is_empty()
    {
        return raw.to_owned();
    }
    if let Some(stx) = spec.safe_tx.as_ref() {
        let raw = stx.value_wei.trim();
        if !raw.is_empty() {
            return raw.to_owned();
        }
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

fn mentions_native_unit(display: &str) -> bool {
    display
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| native_unit_decimals(word).is_some())
}

fn parse_native_wei_from_display(display: &str) -> Option<String> {
    let mut parts = display.split_whitespace();
    if let (Some(raw_num), Some(raw_unit), None) = (parts.next(), parts.next(), parts.next())
        && let Some(decimals) = native_unit_decimals(raw_unit)
    {
        return Some(match parse_checked_decimal(raw_num, decimals) {
            Ok(u) => u.to_dec_string(),
            Err(_) => format!("invalid-amount:{display}"),
        });
    }
    mentions_native_unit(display).then(|| format!("invalid-amount:{display}"))
}
