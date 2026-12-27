//! Honest zkAPI Anon Inference deposit, expiry care, opt-in auto-withdraw,
//! manual withdrawal review/cancellation, and reverted-withdrawal recovery UI.
//!
//! Single decision owner for all `zkapi_op` transitions and action handlers; pure
//! rendering sections live in direct submodules `status_rows` and `withdraw_review`.

mod status_rows;
mod withdraw_review;

use super::detail::ProviderPanel;
use super::state::{CloudPostureStamp, CloudUiState};
use crate::workspace::WorkspaceWindow;
use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    ZkApiDepositSnapshot, ZkApiState, format_eth_wei, quote_expires_at_unix_secs,
};
use cloak_ui_kit::{Btn, Format, UiSurface};
use gpui_kit::*;
use std::time::Duration;

fn format_eth_gwei(gwei: u64) -> String {
    let wei = u128::from(gwei).saturating_mul(1_000_000_000);
    format_eth_wei(&wei.to_string())
}

struct ZkApiRenderCtx<'a> {
    ui: &'a CloudUiState,
    stamp: CloudPostureStamp,
    snap: &'a ZkApiDepositSnapshot,
    now_i64: i64,
    now_unix: u64,
    sess_locked: bool,
    break_active: bool,
    readonly: bool,
    busy: bool,
    approving: bool,
    tor_ready: bool,
    can_connect_ops: bool,
}

impl WorkspaceWindow {
    fn begin_zkapi_op(
        &mut self,
        action: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<(CloudPostureStamp, u64)> {
        let live = self.live_cloud_stamp(cx)?;
        if live.offline || !live.effective_profile.allows_zkapi() {
            return None;
        }
        let gen_id = {
            let st = self.cloud_state_mut(cx);
            let id = st.zkapi_op.begin();
            st.zkapi_busy_action = Some(action);
            st.zkapi_error_note = None;
            st.zkapi_status_note = None;
            st.zkapi_quote_stale = false;
            id
        };
        cx.notify();
        Some((live, gen_id))
    }

    fn finish_zkapi_op(
        &mut self,
        start: CloudPostureStamp,
        gen_id: u64,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, CloudPostureStamp, &mut Context<Self>),
    ) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        let st = self.cloud_state_mut(cx);
        if !st.zkapi_op.finish_if(gen_id) {
            return;
        }
        st.zkapi_busy_action = None;
        if live != start {
            self.service.zkapi_cancel_pending_op();
            st.zkapi_fee_preview = None;
            st.zkapi_pending_quote = None;
            st.zkapi_quote_stale = false;
            cx.notify();
            return;
        }
        apply(self, live, cx);
        cx.notify();
    }

    fn spawn_zkapi_quote_ticker(
        &self,
        quote_id: String,
        expires_at: i64,
        start: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this
                    .update(cx, |w, cx| {
                        let Some(live) = w.live_cloud_stamp(cx) else {
                            return false;
                        };
                        if live != start {
                            return false;
                        }
                        let still_same = w
                            .cloud_state(cx)
                            .and_then(|st| st.zkapi_pending_quote.as_ref())
                            .is_some_and(|q| q.quote.id == quote_id);
                        if !still_same {
                            return false;
                        }
                        cx.notify();
                        let exp_secs = quote_expires_at_unix_secs(expires_at);
                        exp_secs > Utc::now().timestamp()
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn trigger_zkapi_refresh(&mut self, retry: bool, cx: &mut Context<Self>) {
        let action = if retry { "retry" } else { "refresh" };
        let Some((start, gen_id)) = self.begin_zkapi_op(action, cx) else {
            return;
        };
        let rx = self.service.zkapi_refresh_wallet_async(retry);
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Anon Inference status check was cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.finish_zkapi_op(start, gen_id, cx, |w, live, cx| match res {
                    Ok(snap) => {
                        let msg = if retry {
                            "Checked Anon Inference deposit recovery state over Tor."
                        } else if let Some(st) = snap.wallet_state.as_ref() {
                            match st {
                                ZkApiState::Ready => "Loaded live Anon Inference deposit over Tor.",
                                ZkApiState::None => {
                                    "No active Anon Inference deposit on this wallet."
                                }
                                ZkApiState::Taken => {
                                    "Anon Inference deposit is withdrawn / closed."
                                }
                                _ => "Synced live Anon Inference wallet status over Tor.",
                            }
                        } else {
                            "Synced Anon Inference status over Tor."
                        };
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_status_note = Some(live.note(msg));
                        });
                    }
                    Err(err) => {
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_error_note = Some(live.note(err));
                        });
                    }
                });
            });
        })
        .detach();
    }

    fn toggle_zkapi_auto_withdraw(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        match self.service.zkapi_set_auto_withdraw(enabled) {
            Ok(_) => {
                let msg = if enabled {
                    "Auto-withdraw on. Keep Cloak, Tor and the payment service running."
                } else {
                    "Auto-withdraw off. Withdraw before expiry."
                };
                self.update_cloud_ui(cx, |st| {
                    st.zkapi_error_note = None;
                    st.zkapi_status_note = Some(live.note(msg));
                });
            }
            Err(err) => {
                self.update_cloud_ui(cx, |st| {
                    st.zkapi_error_note = Some(live.note(err));
                });
            }
        }
    }

    fn trigger_zkapi_fee_preview(&mut self, cx: &mut Context<Self>) {
        let Some((start, gen_id)) = self.begin_zkapi_op("fee", cx) else {
            return;
        };
        let rx = self.service.zkapi_estimate_withdrawal_fee_async();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Withdrawal fee estimate was cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.finish_zkapi_op(start, gen_id, cx, |w, live, cx| match res {
                    Ok(est) => {
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_fee_preview = Some(est);
                            st.zkapi_pending_quote = None;
                            st.zkapi_status_note = Some(live.note(
                                "Estimated Ethereum Mainnet withdrawal gas fee. Nothing was sent.",
                            ));
                        });
                    }
                    Err(err) => {
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_error_note = Some(live.note(err));
                        });
                    }
                });
            });
        })
        .detach();
    }

    fn trigger_zkapi_quote_withdrawal(&mut self, cx: &mut Context<Self>) {
        let Some((start, gen_id)) = self.begin_zkapi_op("quote", cx) else {
            return;
        };
        let rx = self.service.zkapi_quote_withdrawal_async();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Withdrawal quote request was cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.finish_zkapi_op(start, gen_id, cx, |w, live, cx| match res {
                    Ok(quote_view) => {
                        let quote_id = quote_view.quote.id.clone();
                        let expires_at = quote_view.quote.expires_at;
                        let msg = if quote_view.is_retry {
                            "Prepared 30-second recovery withdrawal quote. Review before confirming."
                        } else {
                            "Prepared 30-second withdrawal quote. Nothing is sent until you confirm."
                        };
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_fee_preview = None;
                            st.zkapi_pending_quote = Some(quote_view);
                            st.zkapi_quote_stale = false;
                            st.zkapi_status_note = Some(live.note(msg));
                        });
                        w.spawn_zkapi_quote_ticker(quote_id, expires_at, live, cx);
                    }
                    Err(err) => {
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_error_note = Some(live.note(err));
                        });
                    }
                });
            });
        })
        .detach();
    }

    fn cancel_zkapi_withdrawal_flow(&mut self, cx: &mut Context<Self>) {
        if self
            .cloud_state(cx)
            .is_some_and(|st| st.zkapi_busy_action == Some("approve"))
        {
            return;
        }
        let had_pending_quote = self
            .cloud_state(cx)
            .is_some_and(|st| st.zkapi_pending_quote.is_some());
        self.service.zkapi_cancel_pending_op();
        let live = self.live_cloud_stamp(cx);
        let note = if had_pending_quote {
            "Closed withdrawal quote review. Requesting a quote reserves your deposit until the \
             withdrawal completes or is checked — click Refresh Status for live phase."
        } else {
            "Withdrawal cancelled. Your deposit is still active for chat."
        };
        self.update_cloud_ui(cx, |st| {
            st.zkapi_op.cancel();
            st.zkapi_busy_action = None;
            st.zkapi_fee_preview = None;
            st.zkapi_pending_quote = None;
            st.zkapi_quote_stale = false;
            st.zkapi_error_note = None;
            st.zkapi_status_note = live.map(|s| s.note(note));
        });
    }

    fn trigger_zkapi_approve_withdrawal(&mut self, cx: &mut Context<Self>) {
        let Some(quote_view) = self
            .cloud_state(cx)
            .and_then(|st| st.zkapi_pending_quote.clone())
        else {
            return;
        };
        let Some((start, gen_id)) = self.begin_zkapi_op("approve", cx) else {
            return;
        };
        let rx = self.service.zkapi_approve_withdrawal_async(
            quote_view.quote.id.clone(),
            quote_view.quote.expires_at,
            quote_view.service_generation,
            quote_view.policy_epoch,
        );
        cx.spawn(async move |this, cx| {
            let res = rx.recv().await.unwrap_or_else(|_| {
                Err((
                    false,
                    false,
                    "Withdrawal approval was cancelled. Nothing was sent.".into(),
                ))
            });
            let _ = this.update(cx, |w, cx| {
                w.finish_zkapi_op(start, gen_id, cx, |w, live, cx| match res {
                    Ok(outcome) => {
                        let tx_suffix = outcome
                            .transaction_hash
                            .as_deref()
                            .map(|h| format!(" · tx {}", Format::middle_truncate(h, 20)))
                            .unwrap_or_default();
                        let msg = format!(
                            "Withdrawal submitted ({}){tx_suffix}. Refresh to follow confirmation.",
                            outcome.phase
                        );
                        w.update_cloud_ui(cx, |st| {
                            st.zkapi_pending_quote = None;
                            st.zkapi_fee_preview = None;
                            st.zkapi_quote_stale = false;
                            st.zkapi_status_note = Some(live.note(msg));
                        });
                    }
                    Err((stale, ambiguous, err)) => {
                        w.update_cloud_ui(cx, |st| {
                            if ambiguous {
                                st.zkapi_pending_quote = None;
                                st.zkapi_fee_preview = None;
                                st.zkapi_quote_stale = false;
                            } else {
                                st.zkapi_quote_stale = stale;
                            }
                            st.zkapi_error_note = Some(live.note(err));
                        });
                    }
                });
            });
        })
        .detach();
    }

    pub(super) fn render_zkapi_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let sess_locked = self.session.read(cx).locked;
        let break_active = self.is_any_break_ui_active(cx);
        let readonly = self.service.has_external_readonly_host();
        let blocked_posture =
            stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly;
        let snap = self.service.zkapi_deposit_snapshot();
        let now_i64 = Utc::now().timestamp();
        let now_unix = u64::try_from(now_i64).unwrap_or(0);
        let busy = ui.zkapi_op.busy;
        let approving = ui.zkapi_busy_action == Some("approve");
        let tor_ready = panel.schema.tor_ready;
        let can_connect_ops =
            !sess_locked && !break_active && !blocked_posture && tor_ready && !busy;

        let rctx = ZkApiRenderCtx {
            ui,
            stamp,
            snap: &snap,
            now_i64,
            now_unix,
            sess_locked,
            break_active,
            readonly,
            busy,
            approving,
            tor_ready,
            can_connect_ops,
        };

        let setup =
            (panel.schema.platform_supported && snap.missing_helper_note.is_some()).then(|| {
                Btn::v_win_act(
                    "zkapi-probe-open-packs",
                    "Open Runtime Packs",
                    Btn::Secondary,
                    Self::open_cloud_runtime_packs,
                    cx,
                )
                .into_any_element()
            });
        let col = status_rows::append_zkapi_banners(UiSurface::col().gap_3(), &rctx, setup, cx);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(9);
        status_rows::push_zkapi_status_rows(&mut rows, &rctx, cx);
        withdraw_review::push_zkapi_withdraw_rows(&mut rows, &rctx, cx);

        col.child(UiSurface::group_rows("zkapi-panel", rows, cx))
            .into_any_element()
    }
}
