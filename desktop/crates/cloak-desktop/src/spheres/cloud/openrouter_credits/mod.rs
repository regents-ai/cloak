//! OpenRouter Agent Credit Purchases (MPP via Tempo) UI inside `Cloud → OpenRouter`.
//!
//! Mirrors `boundless.rs` using `cloak-ui-kit` deep primitives (`FormPageBuilder`, `Row`,
//! `ConfirmSheet`, `ActionBar`, `PostureBanner`, `StatusPill`, `UiSurface`, `Btn`).
//! All network, signing, SpendLedger, and journal persistence is owned by `DesktopService`.

mod view;

use super::state::CloudPostureStamp;
use crate::workspace::WorkspaceWindow;
use chrono::Utc;
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::openrouter_credits::{
    OPENROUTER_POLL_INTERVAL_SECS, OpenRouterCreditQuote, OpenRouterPurchasePhase,
    OpenRouterPurchaseRecord, OpenRouterTempoOffer, OpenRouterTempoToken,
    parse_openrouter_credit_amount,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::OpenRouterLiveBalances;
use cloak_ui_kit::{
    ActionBar, BrandLogo, BrandMark, Btn, ConfirmSheet, Format, NoticeTone, PostureBanner, Row,
    StatusPill, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, input::InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AmountChoice {
    Preset(u64),
    Custom,
}

impl Default for AmountChoice {
    fn default() -> Self {
        Self::Preset(10_000_000) // $10.00 default
    }
}

pub(crate) struct OpenRouterCreditsUi {
    op_gen: u64,
    amount_choice: AmountChoice,
    custom_amount_input: Option<Entity<InputState>>,
    selected_token: OpenRouterTempoToken,
    mgmt_key_input: Option<Entity<InputState>>,
    mgmt_key_busy: bool,
    wallet_busy: bool,
    balances_busy: bool,
    balances: Option<(OpenRouterLiveBalances, CloudPostureStamp)>,
    quote_busy: bool,
    active_quote: Option<(OpenRouterCreditQuote, CloudPostureStamp)>,
    pay_busy: bool,
    polling_record_id: Option<Uuid>,
    auto_poll_task: Option<Task<()>>,
    status_note: Option<(NoticeTone, String, CloudPostureStamp)>,
    last_policy_epoch: Option<u64>,
}

impl Default for OpenRouterCreditsUi {
    fn default() -> Self {
        Self {
            op_gen: 1,
            amount_choice: AmountChoice::default(),
            custom_amount_input: None,
            selected_token: OpenRouterTempoToken::Ousd,
            mgmt_key_input: None,
            mgmt_key_busy: false,
            wallet_busy: false,
            balances_busy: false,
            balances: None,
            quote_busy: false,
            active_quote: None,
            pay_busy: false,
            polling_record_id: None,
            auto_poll_task: None,
            status_note: None,
            last_policy_epoch: None,
        }
    }
}

impl OpenRouterCreditsUi {
    pub(crate) fn clear_sensitive(&mut self) {
        self.op_gen = self.op_gen.saturating_add(1);
        self.mgmt_key_input = None;
        self.mgmt_key_busy = false;
        self.wallet_busy = false;
        self.balances_busy = false;
        self.balances = None;
        self.quote_busy = false;
        self.active_quote = None;
        self.pay_busy = false;
        self.polling_record_id = None;
        self.auto_poll_task = None;
        self.status_note = None;
    }

    pub(crate) fn invalidate_network_state(&mut self) {
        self.op_gen = self.op_gen.saturating_add(1);
        self.balances_busy = false;
        self.balances = None;
        self.quote_busy = false;
        self.active_quote = None;
        self.polling_record_id = None;
        self.auto_poll_task = None;
    }
}

fn token_amount(micro_usd: u64, token: OpenRouterTempoToken) -> String {
    format!(
        "{} {}",
        format_micro_usd(micro_usd).trim_start_matches('$'),
        token.symbol()
    )
}

fn quote_total(offer: &OpenRouterTempoOffer) -> Div {
    div()
        .text_lg()
        .font_semibold()
        .font_features(cloak_ui_kit::ThemeTokens::tabular_nums())
        .child(format!(
            "Total to pay · {}",
            token_amount(offer.total_micro_usd, offer.token)
        ))
}

fn quote_remaining_label(quote: &OpenRouterCreditQuote) -> String {
    let rem = quote
        .expires_at
        .signed_duration_since(Utc::now())
        .num_seconds();
    if rem <= 0 {
        "Quote expired".into()
    } else {
        format!("Valid {}:{:02}", rem / 60, rem % 60)
    }
}

fn phase_pill(phase: OpenRouterPurchasePhase, cx: &App) -> AnyElement {
    let tone = match phase {
        OpenRouterPurchasePhase::Credited => NoticeTone::LiveGreen,
        OpenRouterPurchasePhase::Failed => NoticeTone::ErrorRed,
        OpenRouterPurchasePhase::PossiblySent | OpenRouterPurchasePhase::NeedsSupport => {
            NoticeTone::SecurityOrange
        }
        OpenRouterPurchasePhase::Reserved
        | OpenRouterPurchasePhase::AwaitingPayment
        | OpenRouterPurchasePhase::Processing => NoticeTone::InfoBlue,
    };
    StatusPill::label(phase.label(), tone, cx).into_any_element()
}

fn support_summary_text(rec: &OpenRouterPurchaseRecord) -> String {
    let mut lines = vec![
        format!("OpenRouter Credit Purchase: ${}", rec.credit_amount_usd),
        format!(
            "Paid: {} on Tempo (Chain {})",
            token_amount(rec.total_micro_usd, rec.token),
            rec.chain_id
        ),
        format!("Status: {}", rec.phase.label()),
        format!("Idempotency-Key: {}", rec.idempotency_key),
        format!("Deposit Recipient: {}", rec.recipient),
        format!("Payer Wallet: {}", rec.payer),
    ];
    if let Some(ref pid) = rec.purchase_id {
        lines.push(format!("Purchase ID: {pid}"));
    }
    if let Some(ref tx) = rec.tx_hash {
        lines.push(format!("Tempo Tx Hash: {tx}"));
    }
    if let Some(ref why) = rec.failure_reason {
        lines.push(format!("Failure Reason: {why}"));
    }
    lines.join("\n")
}

impl WorkspaceWindow {
    fn openrouter_via_tor(&self, stamp: CloudPostureStamp, cx: &App) -> bool {
        stamp.effective_profile == SecurityProfile::AnonCloud
            || self.cloud_state(cx).is_some_and(|st| st.token_tor)
    }

    fn openrouter_net_blocked(&self, stamp: CloudPostureStamp, cx: &App) -> Option<&'static str> {
        let sess = self.session.read(cx);
        if sess.locked {
            return Some("Unlock Cloak to buy OpenRouter credits.");
        }
        if self.is_any_break_ui_active(cx) {
            return Some("Exit /break-ui preview to run live OpenRouter credit purchases.");
        }
        if self.service.has_external_readonly_host() {
            return Some("Credit purchases are unavailable in read-only host mode.");
        }
        if stamp.offline {
            return Some("Strict Offline Session is active. End Offline Session to continue.");
        }
        if stamp.effective_profile == SecurityProfile::LocalOnly {
            return Some("Local only mode blocks OpenRouter. Switch to Cloud Mode first.");
        }
        if self.openrouter_via_tor(stamp, cx) && !stamp.tor_available {
            return Some(
                "Tor routing is enabled but Tor is stopped. Start Tor or switch to Direct HTTPS.",
            );
        }
        None
    }

    pub(crate) fn sync_openrouter_credits_posture(&mut self, cx: &App) {
        let sess = self.session.read(cx);
        if sess.locked {
            self.openrouter_credits_ui.clear_sensitive();
            self.openrouter_credits_ui.last_policy_epoch = None;
            return;
        }
        if sess.offline_session_enforced || sess.security_profile == SecurityProfile::LocalOnly {
            self.openrouter_credits_ui.invalidate_network_state();
        }
        if self.openrouter_credits_ui.last_policy_epoch != Some(sess.policy_epoch) {
            if self.openrouter_credits_ui.last_policy_epoch.is_some() {
                self.openrouter_credits_ui.invalidate_network_state();
            }
            self.openrouter_credits_ui.last_policy_epoch = Some(sess.policy_epoch);
        }
    }

    fn selected_openrouter_amount_raw(&self, cx: &App) -> String {
        match self.openrouter_credits_ui.amount_choice {
            AmountChoice::Preset(micros) => {
                format_micro_usd(micros).trim_start_matches('$').to_owned()
            }
            AmountChoice::Custom => self
                .openrouter_credits_ui
                .custom_amount_input
                .as_ref()
                .map(|inp| inp.read(cx).value().to_string())
                .unwrap_or_default(),
        }
    }

    fn save_openrouter_management_key(&mut self, raw: Option<SecretBuf>, cx: &mut Context<Self>) {
        if self.openrouter_credits_ui.mgmt_key_busy || self.session.read(cx).locked {
            return;
        }
        let Some(stamp) = self.live_cloud_stamp(cx) else {
            return;
        };
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.mgmt_key_busy = true;
        self.openrouter_credits_ui.status_note = None;
        let rx = self.service.openrouter_set_management_key_async(raw);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Management key update cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.openrouter_credits_ui.mgmt_key_busy = false;
                if w.openrouter_credits_ui.op_gen != op_gen || w.session.read(cx).locked {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Some(hint)) => {
                        w.openrouter_credits_ui.mgmt_key_input = None;
                        w.openrouter_credits_ui.status_note = Some((
                            NoticeTone::LiveGreen,
                            format!(
                                "Saved OpenRouter Management Key ({hint}) to encrypted SecretStore."
                            ),
                            stamp,
                        ));
                        w.trigger_cloud_vault_scan(false, cx);
                    }
                    Ok(None) => {
                        w.openrouter_credits_ui.mgmt_key_input = None;
                        w.openrouter_credits_ui.active_quote = None;
                        w.openrouter_credits_ui.status_note = Some((
                            NoticeTone::Neutral,
                            "Removed OpenRouter Management Key from SecretStore.".into(),
                            stamp,
                        ));
                        w.trigger_cloud_vault_scan(false, cx);
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, stamp));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_openrouter_tempo_wallet(&mut self, cx: &mut Context<Self>) {
        if self.openrouter_credits_ui.wallet_busy || self.session.read(cx).locked {
            return;
        }
        let Some(stamp) = self.live_cloud_stamp(cx) else {
            return;
        };
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.wallet_busy = true;
        let rx = self
            .service
            .ensure_tempo_wallet_async(stamp.service_generation);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Wallet creation cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.openrouter_credits_ui.wallet_busy = false;
                if w.openrouter_credits_ui.op_gen != op_gen || w.session.read(cx).locked {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(addr) => {
                        w.openrouter_credits_ui.status_note = Some((
                            NoticeTone::LiveGreen,
                            format!(
                                "Tempo wallet ready ({}). Fund with OUSD or USDC.e on Tempo (Chain 4217).",
                                Format::middle_truncate(&addr, 20)
                            ),
                            stamp,
                        ));
                        w.trigger_cloud_vault_scan(false, cx);
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, stamp));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_openrouter_credits_balances(&mut self, cx: &mut Context<Self>) {
        if self.openrouter_credits_ui.balances_busy {
            return;
        }
        let Some(stamp) = self.live_cloud_stamp(cx) else {
            return;
        };
        if let Some(blocked) = self.openrouter_net_blocked(stamp, cx) {
            self.openrouter_credits_ui.status_note =
                Some((NoticeTone::SecurityOrange, blocked.into(), stamp));
            return cx.notify();
        }
        let via_tor = self.openrouter_via_tor(stamp, cx);
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.balances_busy = true;
        let rx = self.service.openrouter_refresh_balances_async(via_tor);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Balance check cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.openrouter_credits_ui.balances_busy = false;
                if w.openrouter_credits_ui.op_gen != op_gen || w.live_cloud_stamp(cx) != Some(stamp)
                {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(live) => {
                        let note_err = live
                            .tempo
                            .as_ref()
                            .and_then(|t| t.rpc_error.clone())
                            .or_else(|| live.account_credits_error.clone());
                        w.openrouter_credits_ui.balances = Some((live, stamp));
                        if let Some(err) = note_err {
                            w.openrouter_credits_ui.status_note =
                                Some((NoticeTone::SecurityOrange, err, stamp));
                        }
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, stamp));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request_openrouter_quote(&mut self, cx: &mut Context<Self>) {
        if self.openrouter_credits_ui.quote_busy || self.openrouter_credits_ui.pay_busy {
            return;
        }
        let Some(stamp) = self.live_cloud_stamp(cx) else {
            return;
        };
        if let Some(blocked) = self.openrouter_net_blocked(stamp, cx) {
            self.openrouter_credits_ui.status_note =
                Some((NoticeTone::SecurityOrange, blocked.into(), stamp));
            return cx.notify();
        }
        let amount_raw = self.selected_openrouter_amount_raw(cx);
        if let Err(err) = parse_openrouter_credit_amount(&amount_raw) {
            self.openrouter_credits_ui.status_note = Some((NoticeTone::SecurityOrange, err, stamp));
            return cx.notify();
        }
        let via_tor = self.openrouter_via_tor(stamp, cx);
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.quote_busy = true;
        self.openrouter_credits_ui.status_note = None;
        let rx = self
            .service
            .openrouter_request_quote_async(amount_raw, via_tor);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Quote request cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.openrouter_credits_ui.quote_busy = false;
                if w.openrouter_credits_ui.op_gen != op_gen || w.live_cloud_stamp(cx) != Some(stamp) {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(quote) => {
                        if quote
                            .offer_for(w.openrouter_credits_ui.selected_token)
                            .is_none()
                            && let Some(first) = quote.tempo_offers.first()
                        {
                            w.openrouter_credits_ui.selected_token = first.token;
                        }
                        w.openrouter_credits_ui.active_quote = Some((quote, stamp));
                        w.openrouter_credits_ui.status_note = Some((
                            NoticeTone::InfoBlue,
                            "Quote ready — no charge has been made. Review the exact total before paying."
                                .into(),
                            stamp,
                        ));
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, stamp));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_openrouter_pay_confirm_dialog(
        &mut self,
        quote: OpenRouterCreditQuote,
        offer: OpenRouterTempoOffer,
        stamp: CloudPostureStamp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let via_tor = self.openrouter_via_tor(stamp, cx);
        let net_label = Format::pick(
            via_tor,
            "Tor · OpenRouter cannot see your IP address",
            "Direct HTTPS · OpenRouter can see your IP address",
        );
        let gas_label = Format::pick(
            offer.fee_payer,
            "Gas sponsored by Tempo (0x78)",
            "Gas paid in token on Tempo (0x76)",
        );
        let _ = ConfirmSheet::view_dialog("", 500.0, window, cx, move |dialog, owner, w, cx| {
            let busy = owner.read(cx).openrouter_credits_ui.pay_busy;
            let expired = quote.is_expired(Utc::now());
            let pay_owner = owner.clone();
            let q_exec = quote.clone();
            let tok = offer.token;
            dialog
                .overlay_closable(!busy)
                .title(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(BrandMark::logo(
                            BrandLogo::OpenRouter,
                            18.,
                            cx.theme().is_dark(),
                        ))
                        .child("Review OpenRouter Credit Purchase"),
                )
                .child(
                    ConfirmSheet::clamped_scroll("or-pay-review", w)
                        .gap_2()
                        .child(quote_total(&offer))
                        .when(expired, |el| {
                            el.child(PostureBanner::note(
                                NoticeTone::ErrorRed,
                                "Quote expired",
                                "Close this dialog and click Preview Quote for a fresh 10-minute quote.",
                                cx,
                            ))
                        })
                        .child(PostureBanner::note(
                            NoticeTone::SecurityOrange,
                            "One-shot Tempo MPP payment",
                            "Confirming signs a Tempo stablecoin transfer once. If the connection drops, \
                             Cloak saves the Idempotency-Key and recovers status without ever paying twice.",
                            cx,
                        ))
                        .child(UiSurface::group_rows(
                            "or-pay-summary",
                            [
                                Row::kv("Credits added", None, format_micro_usd(offer.credit_micro_usd), cx),
                                Row::kv("Platform fee", None, format_micro_usd(offer.fee_micro_usd), cx),
                                Row::kv("Network", None, format!("Tempo Mainnet (Chain {}) · {gas_label}", offer.chain_id), cx),
                                Row::kv("Transport", None, net_label, cx),
                                Row::kv(
                                    "Deposit recipient",
                                    None,
                                    Format::middle_truncate(&offer.recipient, 26),
                                    cx,
                                ),
                                Row::kv(
                                    "Idempotency-Key",
                                    None,
                                    Format::middle_truncate(&quote.idempotency_key, 24),
                                    cx,
                                ),
                            ],
                            cx,
                        )),
                )
                .footer(
                    ActionBar::new("or-pay-confirm-footer")
                        .secondary(Btn::ghost("or-pay-cancel", "Cancel", |_, w, cx| {
                            w.close_dialog(cx);
                        }))
                        .primary(Btn::of(
                            "or-pay-submit",
                            if busy {
                                "Verifying…".into()
                            } else {
                                format!("Pay {}", token_amount(offer.total_micro_usd, offer.token))
                            },
                            Btn::Primary,
                            busy || expired,
                            move |_, w, cx| {
                                w.close_dialog(cx);
                                pay_owner.update(cx, |this, cx| {
                                    this.execute_openrouter_purchase(q_exec.clone(), tok, stamp, cx);
                                });
                            },
                        ))
                        .render(cx),
                )
        });
    }

    fn execute_openrouter_purchase(
        &mut self,
        quote: OpenRouterCreditQuote,
        token: OpenRouterTempoToken,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) {
        if self.openrouter_credits_ui.pay_busy {
            return;
        }
        if self.live_cloud_stamp(cx) != Some(stamp) {
            self.openrouter_credits_ui.active_quote = None;
            return cx.notify();
        }
        let via_tor = self.openrouter_via_tor(stamp, cx);
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.pay_busy = true;
        self.openrouter_credits_ui.status_note = Some((
            NoticeTone::InfoBlue,
            "Waiting for biometric / owner verification…".into(),
            stamp,
        ));
        let rx = self
            .service
            .openrouter_execute_purchase_async(quote, token, via_tor);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Purchase cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.openrouter_credits_ui.pay_busy = false;
                if w.openrouter_credits_ui.op_gen != op_gen || w.session.read(cx).locked {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(rec) => {
                        w.openrouter_credits_ui.active_quote = None;
                        let tone = match rec.phase {
                            OpenRouterPurchasePhase::Credited => NoticeTone::LiveGreen,
                            OpenRouterPurchasePhase::Failed => NoticeTone::ErrorRed,
                            OpenRouterPurchasePhase::PossiblySent
                            | OpenRouterPurchasePhase::NeedsSupport => NoticeTone::SecurityOrange,
                            _ => NoticeTone::InfoBlue,
                        };
                        w.openrouter_credits_ui.status_note =
                            Some((tone, rec.status_message.clone(), stamp));
                        if rec.phase.is_pollable() {
                            w.schedule_openrouter_auto_poll(rec.id, stamp, cx);
                        } else if rec.phase == OpenRouterPurchasePhase::Credited {
                            w.refresh_openrouter_credits_balances(cx);
                        }
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, stamp));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn poll_or_recover_openrouter_purchase(&mut self, record_id: Uuid, cx: &mut Context<Self>) {
        if self.openrouter_credits_ui.polling_record_id.is_some() {
            return;
        }
        let Some(stamp) = self.live_cloud_stamp(cx) else {
            return;
        };
        if let Some(blocked) = self.openrouter_net_blocked(stamp, cx) {
            self.openrouter_credits_ui.status_note =
                Some((NoticeTone::SecurityOrange, blocked.into(), stamp));
            return cx.notify();
        }
        let via_tor = self.openrouter_via_tor(stamp, cx);
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.polling_record_id = Some(record_id);
        let rx = self
            .service
            .openrouter_poll_or_recover_async(record_id, via_tor);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Status check cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                if w.openrouter_credits_ui.polling_record_id == Some(record_id) {
                    w.openrouter_credits_ui.polling_record_id = None;
                }
                if w.openrouter_credits_ui.op_gen != op_gen || w.live_cloud_stamp(cx) != Some(stamp)
                {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(rec) => {
                        let tone = match rec.phase {
                            OpenRouterPurchasePhase::Credited => NoticeTone::LiveGreen,
                            OpenRouterPurchasePhase::Failed => NoticeTone::ErrorRed,
                            OpenRouterPurchasePhase::PossiblySent
                            | OpenRouterPurchasePhase::NeedsSupport => NoticeTone::SecurityOrange,
                            _ => NoticeTone::InfoBlue,
                        };
                        w.openrouter_credits_ui.status_note =
                            Some((tone, rec.status_message.clone(), stamp));
                        if rec.phase.is_pollable() {
                            w.schedule_openrouter_auto_poll(rec.id, stamp, cx);
                        } else {
                            w.openrouter_credits_ui.auto_poll_task = None;
                            if rec.phase == OpenRouterPurchasePhase::Credited {
                                w.refresh_openrouter_credits_balances(cx);
                            }
                        }
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, stamp));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_openrouter_auto_poll(
        &mut self,
        record_id: Uuid,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) {
        let op_gen = self.openrouter_credits_ui.op_gen;
        self.openrouter_credits_ui.auto_poll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(OPENROUTER_POLL_INTERVAL_SECS))
                .await;
            let _ = this.update(cx, |w, cx| {
                if w.openrouter_credits_ui.op_gen == op_gen && w.live_cloud_stamp(cx) == Some(stamp)
                {
                    w.poll_or_recover_openrouter_purchase(record_id, cx);
                }
            });
        }));
    }
}
