//! zkAPI manual withdrawal controls, recovery row, gas estimate preview, and quote review.

use super::{ZkApiRenderCtx, format_eth_gwei};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::{
    ZkApiDepositSnapshot, ZkApiState, format_eth_wei, quote_expires_at_unix_secs,
};
use cloak_ui_kit::{Btn, Format, Row, UiSurface};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn can_start_withdrawal(snap: &ZkApiDepositSnapshot) -> bool {
    if !snap.client_attached {
        return false;
    }
    match snap.wallet_state.as_ref() {
        Some(ZkApiState::Ready) => true,
        Some(ZkApiState::Withdrawing { phase }) => phase == "reverted",
        Some(ZkApiState::Failed { .. }) => snap
            .wallet
            .as_ref()
            .is_some_and(|w| w.view.wallet.has_note || w.withdrawal.note_id.is_some()),
        None => snap.deposit_expires.is_some(),
        _ => false,
    }
}

fn needs_recovery(snap: &ZkApiDepositSnapshot) -> bool {
    matches!(
        snap.wallet_state.as_ref(),
        Some(ZkApiState::Withdrawing { .. } | ZkApiState::Failed { .. })
            | Some(ZkApiState::Depositing { .. })
    )
}

pub(super) fn push_zkapi_withdraw_rows(
    rows: &mut Vec<AnyElement>,
    rctx: &ZkApiRenderCtx<'_>,
    cx: &mut Context<WorkspaceWindow>,
) {
    let (ui, snap) = (rctx.ui, rctx.snap);
    let withdraw_allowed = rctx.can_connect_ops && can_start_withdrawal(snap);
    let recovery_allowed = rctx.can_connect_ops && snap.client_attached && needs_recovery(snap);
    let withdraw_sub = if !snap.client_attached {
        "Connect a zkAPI payment service (`cloak-pay`) over Tor to estimate gas or withdraw."
    } else if !rctx.tor_ready {
        "Start managed Tor before requesting a withdrawal quote."
    } else if needs_recovery(snap) {
        "A previous transfer or withdrawal needs status check or recovery. Retry recovery or \
         request a fresh withdrawal quote."
    } else if can_start_withdrawal(snap) {
        "Returns unspent deposit ETH back to your Cloak zkAPI funding wallet after quote review \
         and owner verification."
    } else {
        "No withdrawable active deposit is currently loaded. Click Refresh Status to check."
    };

    let withdraw_controls = UiSurface::row_wrap()
        .gap_1()
        .child(Btn::view(
            "zkapi-withdraw-fee-btn",
            Format::pick(
                ui.zkapi_busy_action == Some("fee"),
                "Estimating…",
                "Estimate Fee",
            ),
            Btn::Ghost,
            !withdraw_allowed,
            |this, cx| this.trigger_zkapi_fee_preview(cx),
            cx,
        ))
        .child(Btn::view(
            "zkapi-withdraw-quote-btn",
            Format::pick(
                ui.zkapi_busy_action == Some("quote"),
                "Quoting…",
                Format::pick(
                    snap.wallet
                        .as_ref()
                        .is_some_and(|w| w.withdrawal.phase == "reverted"),
                    "Retry Withdrawal…",
                    "Withdraw…",
                ),
            ),
            Btn::Primary,
            !withdraw_allowed,
            |this, cx| this.trigger_zkapi_quote_withdrawal(cx),
            cx,
        ))
        .when(recovery_allowed, |bar| {
            bar.child(Btn::view(
                "zkapi-retry-recovery-btn",
                Format::pick(
                    ui.zkapi_busy_action == Some("retry"),
                    "Recovering…",
                    "Retry Recovery",
                ),
                Btn::Ghost,
                !rctx.can_connect_ops,
                |this, cx| this.trigger_zkapi_refresh(true, cx),
                cx,
            ))
        });

    rows.push(Row::sub(
        "Manual withdrawal & recovery",
        withdraw_sub,
        withdraw_controls,
        cx,
    ));

    if let Some(est) = ui.zkapi_fee_preview.as_ref() {
        let short = est
            .shortfall_wei
            .trim()
            .parse::<u128>()
            .ok()
            .filter(|&v| v > 0);
        let detail = match short {
            Some(_) => format!(
                "Expected fee {} · Required reserve {} · Wallet ETH {} · Shortfall {} (add ETH for gas before withdrawing).",
                format_eth_wei(&est.expected_fee_wei),
                format_eth_wei(&est.required_fee_wei),
                format_eth_wei(&est.balance_wei),
                format_eth_wei(&est.shortfall_wei),
            ),
            None => format!(
                "Expected fee {} · Required reserve {} · Wallet ETH {} · Gas sufficient.",
                format_eth_wei(&est.expected_fee_wei),
                format_eth_wei(&est.required_fee_wei),
                format_eth_wei(&est.balance_wei),
            ),
        };
        rows.push(Row::sub(
            "Withdrawal gas estimate",
            detail,
            Btn::pair(
                Btn::view(
                    "zkapi-fee-proceed-btn",
                    "Review Quote",
                    Btn::Primary,
                    !withdraw_allowed || short.is_some(),
                    |this, cx| this.trigger_zkapi_quote_withdrawal(cx),
                    cx,
                ),
                Btn::view(
                    "zkapi-fee-cancel-btn",
                    "Cancel",
                    Btn::Ghost,
                    rctx.approving,
                    |this, cx| this.cancel_zkapi_withdrawal_flow(cx),
                    cx,
                ),
            ),
            cx,
        ));
    }

    if let Some(qv) = ui.zkapi_pending_quote.as_ref() {
        let exp_secs = quote_expires_at_unix_secs(qv.quote.expires_at);
        let rem_secs = exp_secs.saturating_sub(rctx.now_i64);
        let expired = exp_secs == 0 || rem_secs <= 0 || ui.zkapi_quote_stale;
        let verified_dest = qv
            .quote
            .destination
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty());
        let dest = verified_dest
            .map(|d| Format::middle_truncate(d, 22))
            .unwrap_or_else(|| "Unverified recipient".into());
        let principal = if qv.quote.principal_wei.trim().is_empty() {
            format_eth_gwei(qv.quote.amount)
        } else {
            format_eth_wei(&qv.quote.principal_wei)
        };
        let time_note = if expired {
            "Quote expired — request a new quote before confirming.".into()
        } else {
            format!("Quote valid for ~{rem_secs}s.")
        };
        let short_note = if qv.short_of_fee {
            format!(
                " Insufficient ETH for gas (wallet {} < fee {}).",
                format_eth_wei(&qv.wallet_balance_wei),
                format_eth_wei(&qv.quote.required_fee_wei),
            )
        } else {
            String::new()
        };
        let title = if qv.is_retry {
            "Review recovery withdrawal quote"
        } else {
            "Review withdrawal quote"
        };
        let quote_sub = format!(
            "Principal {principal} · Max gas {} · To {dest} · {time_note}{short_note} \
             This withdrawal is reserved and Anon Inference spending is paused until it completes.",
            format_eth_wei(&qv.quote.required_fee_wei),
        );
        let mut q_controls = UiSurface::row_wrap().gap_1();
        if expired {
            q_controls = q_controls.child(Btn::view(
                "zkapi-quote-refresh-btn",
                "New Quote",
                Btn::Primary,
                !withdraw_allowed,
                |this, cx| this.trigger_zkapi_quote_withdrawal(cx),
                cx,
            ));
        } else {
            q_controls = q_controls.child(Btn::view(
                "zkapi-quote-confirm-btn",
                Format::pick(rctx.approving, "Confirming…", "Confirm Withdrawal"),
                Btn::Primary,
                !rctx.can_connect_ops
                    || !snap.client_attached
                    || qv.short_of_fee
                    || verified_dest.is_none(),
                |this, cx| this.trigger_zkapi_approve_withdrawal(cx),
                cx,
            ));
        }
        q_controls = q_controls.child(Btn::view(
            "zkapi-quote-cancel-btn",
            "Close",
            Btn::Ghost,
            rctx.approving,
            |this, cx| this.cancel_zkapi_withdrawal_flow(cx),
            cx,
        ));
        rows.push(Row::sub(title, quote_sub, q_controls, cx));
    }
}
