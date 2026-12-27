//! zkAPI deposit status banners, Tor/expiry/auto-withdraw rows, and live wallet summary.

use super::{ZkApiRenderCtx, format_eth_gwei};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::{ZkApiState, ZkApiWallet, format_eth_wei, format_zkapi_expiry_date};
use cloak_ui_kit::{Btn, Format, NoticeTone, PostureBanner, Row, UiSurface};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const TEN_DAYS_SECS: u64 = 10 * 24 * 60 * 60;
const THREE_DAYS_SECS: u64 = 3 * 24 * 60 * 60;

fn format_verified_age(checked_unix: i64, now_unix: i64) -> String {
    let delta = now_unix.saturating_sub(checked_unix);
    if delta < 45 {
        "Verified just now".into()
    } else if delta < 3_600 {
        format!("Verified {}m ago", delta / 60)
    } else {
        format!("Verified {}h ago", delta / 3_600)
    }
}

fn expiry_countdown_label(expiry: u64, now_unix: u64) -> String {
    if expiry <= now_unix {
        return "Expired".into();
    }
    let rem = expiry.saturating_sub(now_unix);
    let days = rem / 86_400;
    let hours = (rem % 86_400) / 3_600;
    let mins = (rem % 3_600) / 60;
    if days >= 2 {
        format!("in {days} days")
    } else if days == 1 {
        format!("in 1 day {hours}h")
    } else if hours >= 1 {
        format!("in {hours}h {mins}m")
    } else {
        format!("in {}m", mins.max(1))
    }
}

fn wallet_state_label(state: &ZkApiState) -> String {
    match state {
        ZkApiState::None => "No active deposit".into(),
        ZkApiState::Depositing { stage } => format!("Depositing ({stage})"),
        ZkApiState::Ready => "Active deposit ready".into(),
        ZkApiState::Settling => "Settling last request".into(),
        ZkApiState::Withdrawing { phase } => format!("Withdrawing ({phase})"),
        ZkApiState::Taken => "Withdrawn / closed".into(),
        ZkApiState::Failed { phase } => format!("Needs recovery ({phase})"),
    }
}

fn active_tx_hash(wallet: &ZkApiWallet) -> Option<&str> {
    wallet
        .withdrawal
        .transaction_hash
        .as_deref()
        .filter(|h| !h.is_empty())
        .or_else(|| {
            wallet
                .returning
                .transaction_hash
                .as_deref()
                .filter(|h| !h.is_empty())
        })
        .or_else(|| {
            wallet
                .funding
                .transaction_hash
                .as_deref()
                .filter(|h| !h.is_empty())
        })
}

pub(super) fn append_zkapi_banners(
    mut col: Div,
    rctx: &ZkApiRenderCtx<'_>,
    setup: Option<AnyElement>,
    cx: &App,
) -> Div {
    let (ui, stamp, snap) = (rctx.ui, rctx.stamp, rctx.snap);

    if let Some(missing) = snap.missing_helper_note.as_ref() {
        col = col.child(
            PostureBanner::new(
                NoticeTone::SecurityOrange,
                "Anon Inference payment service not connected",
            )
            .body(missing.clone())
            .maybe_action(setup)
            .render(cx),
        );
    }

    if let Some(exp) = snap.deposit_expires
        && let Some(date_str) = format_zkapi_expiry_date(exp)
    {
        let expired = exp <= rctx.now_unix;
        let soon = !expired && exp.saturating_sub(rctx.now_unix) <= TEN_DAYS_SECS;
        if expired || soon {
            let auto_tail = if snap.auto_withdraw_before_expiry {
                if snap.client_attached && rctx.tor_ready {
                    " Auto-withdraw is on. Keep Cloak running."
                } else {
                    " Auto-withdraw is set On, but cannot run while Tor or the Anon Inference payment service is disconnected."
                }
            } else {
                " Automatic withdrawal is off — withdraw manually before expiry."
            };
            let (tone, title, body) = if expired {
                (
                    NoticeTone::ErrorRed,
                    "Anon Inference deposit expired",
                    format!(
                        "Recorded deposit expiry passed on {date_str}. Check status or withdraw any remaining ETH.{auto_tail}"
                    ),
                )
            } else {
                let urgent = exp.saturating_sub(rctx.now_unix) <= THREE_DAYS_SECS;
                (
                    if urgent {
                        NoticeTone::ErrorRed
                    } else {
                        NoticeTone::SecurityOrange
                    },
                    "Anon Inference deposit expiring soon",
                    format!(
                        "Deposit expires {} ({date_str}).{auto_tail}",
                        expiry_countdown_label(exp, rctx.now_unix)
                    ),
                )
            };
            col = col.child(PostureBanner::note(tone, title, body, cx));
        }
    }

    if let Some(note) = snap.last_auto_withdraw_note.as_ref() {
        col = col.child(PostureBanner::note(
            NoticeTone::InfoBlue,
            "Auto-withdraw status",
            note.clone(),
            cx,
        ));
    }
    if let Some(err) = snap.persistence_error.as_ref() {
        col = col.child(PostureBanner::note(
            NoticeTone::ErrorRed,
            "Could not save Anon Inference deposit setting",
            err.clone(),
            cx,
        ));
    }
    if let Some(err) = ui.zkapi_error_note.as_ref().and_then(|n| n.current(stamp)) {
        col = col.child(PostureBanner::note(
            NoticeTone::ErrorRed,
            "Anon Inference action stopped",
            err.to_owned(),
            cx,
        ));
    } else if let Some(ok) = ui.zkapi_status_note.as_ref().and_then(|n| n.current(stamp)) {
        col = col.child(PostureBanner::note(
            NoticeTone::LiveGreen,
            "Anon Inference deposit status",
            ok.to_owned(),
            cx,
        ));
    }

    col
}

pub(super) fn push_zkapi_status_rows(
    rows: &mut Vec<AnyElement>,
    rctx: &ZkApiRenderCtx<'_>,
    cx: &mut Context<WorkspaceWindow>,
) {
    let (ui, snap) = (rctx.ui, rctx.snap);

    let service_state_label = if !rctx.tor_ready {
        "Tor disconnected"
    } else if !snap.client_attached {
        Format::pick(
            snap.can_start_on_mac,
            "Ready to start",
            "Payment service unavailable",
        )
    } else if snap.wallet.is_none() {
        "Check your deposit"
    } else {
        "Connected over Tor"
    };
    let refresh_controls = UiSurface::row_wrap()
        .gap_1()
        .child(Btn::view(
            "zkapi-refresh-wallet-btn",
            Format::pick(
                ui.zkapi_busy_action == Some("refresh"),
                Format::pick(snap.can_start_on_mac, "Starting…", "Checking…"),
                Format::pick(snap.can_start_on_mac, "Start", "Refresh Status"),
            ),
            Btn::Ghost,
            !rctx.can_connect_ops,
            |this, cx| this.trigger_zkapi_refresh(false, cx),
            cx,
        ))
        .when(rctx.busy && !rctx.approving, |bar| {
            bar.child(Btn::view(
                "zkapi-cancel-inflight-btn",
                "Cancel",
                Btn::Ghost,
                false,
                |this, cx| this.cancel_zkapi_withdrawal_flow(cx),
                cx,
            ))
        });

    let (expiry_value, expiry_sub) = match snap
        .deposit_expires
        .and_then(|exp| format_zkapi_expiry_date(exp).map(|date| (exp, date)))
    {
        Some((exp, date)) => {
            let countdown = expiry_countdown_label(exp, rctx.now_unix);
            let src = if snap.wallet.is_some() {
                "Observed from live Anon Inference deposit"
            } else {
                "Persisted deposit expiry record on this device"
            };
            (
                countdown,
                format!("{src} · {date}. Deposits expire after 30 days if unwithdrawn."),
            )
        }
        None => (
            "No expiry recorded".into(),
            "No active Anon Inference deposit expiry is recorded on this device yet.".into(),
        ),
    };

    let auto_sub = if !snap.auto_withdraw_before_expiry {
        "Off. Cloak will not withdraw automatically before your 30-day deposit expires — \
         withdraw manually before expiry."
    } else if snap.client_attached && rctx.tor_ready {
        "On. Keep Cloak running with enough ETH for gas."
    } else {
        "On. Waiting for Tor and the payment service."
    };

    rows.push(Row::sub(
        "Payment service",
        service_state_label,
        refresh_controls,
        cx,
    ));
    rows.push(Row::kv_sub("Deposit expiry", expiry_sub, expiry_value, cx));
    rows.push(Row::view_switch(
        "Auto-withdraw 3 days before expiry",
        auto_sub,
        (
            "zkapi-auto-withdraw-switch",
            snap.auto_withdraw_before_expiry,
            rctx.sess_locked || rctx.break_active || rctx.readonly || rctx.busy,
        ),
        |this, enabled, cx| this.toggle_zkapi_auto_withdraw(enabled, cx),
        cx,
    ));

    if let Some(wallet) = snap.wallet.as_ref() {
        let state = wallet.state();
        let addr = wallet.funding.address.clone();
        let eth_bal = format_eth_wei(
            wallet
                .view
                .chain
                .as_ref()
                .map(|c| c.balance_wei.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(wallet.funding.eth_balance.as_str()),
        );
        let priv_bal = format_eth_gwei(wallet.withdrawal.private_balance);
        let verified_suffix = snap
            .last_checked_unix
            .map(|ts| format!(" · {}", format_verified_age(ts, rctx.now_i64)))
            .unwrap_or_default();
        let copy_addr = Btn::view(
            "zkapi-copy-funding-addr",
            "Copy Address",
            Btn::Ghost,
            rctx.sess_locked || rctx.break_active,
            move |this, cx| {
                if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                }
            },
            cx,
        );
        rows.push(Row::sub(
            "Anon Inference funding wallet",
            format!(
                "{} · Wallet ETH {eth_bal} · Deposit balance {priv_bal}{verified_suffix}",
                Format::middle_truncate(&wallet.funding.address, 22),
            ),
            copy_addr,
            cx,
        ));
        let tx_detail = active_tx_hash(wallet)
            .map(|h| format!(" · tx {}", Format::middle_truncate(h, 22)))
            .unwrap_or_default();
        rows.push(Row::kv_sub(
            "Live deposit phase",
            format!(
                "Funding: {} · Withdrawal: {}{tx_detail}",
                wallet.funding.phase, wallet.withdrawal.phase
            ),
            wallet_state_label(&state),
            cx,
        ));
    }
}
