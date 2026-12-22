//! OpenRouter Agent Credit Purchases (MPP via Tempo) UI inside `Cloud → OpenRouter`.
//!
//! Mirrors `boundless.rs` using `cloak-ui-kit` deep primitives (`FormPageBuilder`, `Row`,
//! `ConfirmSheet`, `ActionBar`, `PostureBanner`, `StatusPill`, `UiSurface`, `Btn`).
//! All network, signing, SpendLedger, and journal persistence is owned by `DesktopService`.

use super::schema::CloudProviderKey;
use super::state::{CloudPostureStamp, CloudUiState};
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use chrono::Utc;
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::openrouter_credits::{
    OPENROUTER_CREDIT_PRESETS_MICRO_USD, OPENROUTER_DOCS_URL, OPENROUTER_LINK_CLI_DOCS_URL,
    OPENROUTER_MANAGEMENT_KEYS_URL, OPENROUTER_POLL_INTERVAL_SECS, OPENROUTER_SUPPORT_URL,
    OpenRouterCreditQuote, OpenRouterPurchasePhase, OpenRouterPurchaseRecord, OpenRouterTempoOffer,
    OpenRouterTempoToken, parse_openrouter_credit_amount,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::{OpenRouterCreditsServiceSnapshot, OpenRouterLiveBalances};
use cloak_ui_kit::{
    ActionBar, BrandLogo, BrandMark, Btn, ConfirmSheet, FormPageBuilder, Format, InputCap,
    LucideIcon, NoticeTone, PostureBanner, Row, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, h_flex,
    input::{Input, InputState},
    v_flex,
};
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
        let rx = self.service.openrouter_ensure_tempo_wallet_async();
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
        let _ = ConfirmSheet::view_dialog("", 500.0, window, cx, move |dialog, owner, _, cx| {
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
                    v_flex()
                        .gap_2()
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
                                Row::kv(
                                    "Total to pay",
                                    None,
                                    token_amount(offer.total_micro_usd, offer.token),
                                    cx,
                                ),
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
                        ))
                        .when(expired, |el| {
                            el.child(PostureBanner::note(
                                NoticeTone::ErrorRed,
                                "Quote expired",
                                "Close this dialog and click Preview Quote for a fresh 10-minute quote.",
                                cx,
                            ))
                        }),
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

    pub(super) fn render_openrouter_panel(
        &self,
        ui: &CloudUiState,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = vec![self.cloud_sw(
            "openrouter-zdr-switch",
            "Require ZDR endpoints (allow_fallbacks: false)",
            "Disables plugins and fallbacks. Verify Safety Retention is off in your OpenRouter account.",
            ui.openrouter_require_zdr,
            |st, v| st.openrouter_require_zdr = v,
            cx,
        )];
        self.append_oauth_rows(&mut rows, CloudProviderKey::OpenRouter, ui, stamp, cx);
        UiSurface::col()
            .gap_3()
            .child(UiSurface::group_rows("openrouter-panel", rows, cx))
            .child(self.render_openrouter_credits_section(stamp, cx))
            .into_any_element()
    }

    fn render_openrouter_credits_section(
        &self,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snap: OpenRouterCreditsServiceSnapshot = self.service.openrouter_credits_snapshot();
        let ui = &self.openrouter_credits_ui;
        let blocked = self.openrouter_net_blocked(stamp, cx);
        let net_disabled = blocked.is_some();
        let locked = self.session.read(cx).locked;
        let via_tor = self.openrouter_via_tor(stamp, cx);
        let live_bal = ui
            .balances
            .as_ref()
            .filter(|(_, s)| *s == stamp)
            .map(|(b, _)| b);
        let live_quote = ui
            .active_quote
            .as_ref()
            .filter(|(_, s)| *s == stamp)
            .map(|(q, _)| q);
        let tok = ThemeTokens::of(cx);

        // 1. Header strip
        let header = h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(BrandMark::logo(
                BrandLogo::OpenRouter,
                18.,
                cx.theme().is_dark(),
            ))
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child("Buy Credits with MPP"),
            )
            .child(BrandMark::logo_sized(
                BrandLogo::TempoWordmark,
                46.,
                11.,
                tok.dark,
            ))
            .child(StatusPill::label(
                Format::pick(via_tor, "Tor", "Direct HTTPS"),
                if via_tor {
                    NoticeTone::InfoBlue
                } else {
                    NoticeTone::Neutral
                },
                cx,
            ))
            .when_some(
                live_bal.and_then(|b| b.account_credits.as_ref()),
                |el, cred| {
                    el.child(StatusPill::label(
                        format!("{} remaining", format_micro_usd(cred.remaining_micro_usd)),
                        NoticeTone::LiveGreen,
                        cx,
                    ))
                },
            )
            .child(div().flex_1())
            .child(Btn::v_win_act(
                "or-credits-docs-btn",
                "MPP Docs",
                Btn::Ghost,
                |this, w, cx| {
                    open_external_url_confirm_dialog(
                        &this.service,
                        this.window_id.clone(),
                        "or-credits-docs-btn",
                        OPENROUTER_DOCS_URL.into(),
                        w,
                        cx,
                    );
                },
                cx,
            ));

        // 2. Account Management Key row (billing:write)
        let mgmt_sub = match snap.management_key_hint.as_deref() {
            Some(hint) => format!(
                "Saved {hint} · Account-level Billing key (stored encrypted separately from inference key)."
            ),
            None => "Requires an account-level Management Key with Billing (Read & Write). Workspace & API keys cannot buy credits.".into(),
        };
        let mgmt_controls = UiSurface::row_wrap()
            .gap_1()
            .child(Btn::v_win_act(
                "or-mgmt-create-link",
                "Create Key…",
                Btn::Ghost,
                |this, w, cx| {
                    open_external_url_confirm_dialog(
                        &this.service,
                        this.window_id.clone(),
                        "or-mgmt-create-link",
                        OPENROUTER_MANAGEMENT_KEYS_URL.into(),
                        w,
                        cx,
                    );
                },
                cx,
            ))
            .child(Btn::of(
                "or-mgmt-edit-btn",
                Format::pick(snap.has_management_key, "Replace Key…", "Set Key…"),
                Btn::Ghost,
                locked || ui.mgmt_key_busy,
                cx.listener(|this, _, w, cx| {
                    let inp = this
                        .openrouter_credits_ui
                        .mgmt_key_input
                        .get_or_insert_with(|| {
                            cx.new(|cx| {
                                InputCap::capped_input(
                                    w,
                                    cx,
                                    "Paste OpenRouter Management Key (billing:write)…",
                                    256,
                                )
                            })
                        })
                        .clone();
                    w.focus(&inp.focus_handle(cx), cx);
                    cx.notify();
                }),
            ))
            .when(snap.has_management_key, |el| {
                el.child(Btn::view(
                    "or-mgmt-clear-btn",
                    "Clear",
                    Btn::Danger,
                    locked || ui.mgmt_key_busy,
                    |this, cx| this.save_openrouter_management_key(None, cx),
                    cx,
                ))
            });

        let mut setup_rows = vec![Row::sub(
            "Account Management Key (billing:write)",
            mgmt_sub,
            mgmt_controls,
            cx,
        )];
        if let Some(inp) = ui.mgmt_key_input.clone().filter(|_| !locked) {
            let save_inp = inp.clone();
            let close_inp = inp.clone();
            let editor = v_flex()
                .id("or-mgmt-key-editor")
                .px_3()
                .py_2()
                .gap_1p5()
                .child(
                    Input::new(&inp)
                        .id("or-mgmt-key-input")
                        .mask_toggle()
                        .w_full(),
                )
                .child(Btn::pair(
                    Btn::of(
                        "or-mgmt-key-save",
                        Format::pick(ui.mgmt_key_busy, "Saving…", "Save to SecretStore"),
                        Btn::Primary,
                        ui.mgmt_key_busy,
                        cx.listener(move |this, _, w, cx| {
                            let raw = SecretBuf::new(save_inp.read(cx).value().to_string());
                            save_inp.update(cx, |s, cx| s.set_value(String::new(), w, cx));
                            this.save_openrouter_management_key(Some(raw), cx);
                        }),
                    ),
                    Btn::act(
                        "or-mgmt-key-close",
                        "Close",
                        Btn::Ghost,
                        cx.listener(move |this, _, w, cx| {
                            close_inp.update(cx, |s, cx| s.set_value(String::new(), w, cx));
                            this.openrouter_credits_ui.mgmt_key_input = None;
                            cx.notify();
                        }),
                    ),
                ));
            setup_rows.push(editor.into_any_element());
        }

        // 3. Tempo Wallet row (shared with Boundless)
        let tempo_bal = live_bal.and_then(|b| b.tempo.as_ref());
        let wallet_sub = match (&snap.tempo_wallet_address, tempo_bal) {
            (Some(addr), Some(tb)) => format!(
                "{} · OUSD {} · USDC.e {} (Tempo Chain 4217)",
                Format::middle_truncate(addr, 18),
                format_micro_usd(tb.ousd_micro_usd).trim_start_matches('$'),
                format_micro_usd(tb.usdce_micro_usd).trim_start_matches('$'),
            ),
            (Some(addr), None) => format!(
                "{} · Shared Cloak Tempo wallet (OUSD / USDC.e on Chain 4217)",
                Format::middle_truncate(addr, 20),
            ),
            (None, _) => {
                "Create Cloak's shared Tempo wallet to pay OpenRouter MPP challenges in OUSD or USDC.e."
                    .into()
            }
        };
        let wallet_actions = if let Some(addr) = snap.tempo_wallet_address.clone() {
            UiSurface::row_wrap()
                .gap_1()
                .child(Btn::view(
                    "or-tempo-refresh-btn",
                    Format::pick(ui.balances_busy, "Refreshing…", "Refresh"),
                    Btn::Ghost,
                    net_disabled || ui.balances_busy,
                    Self::refresh_openrouter_credits_balances,
                    cx,
                ))
                .child(Btn::view(
                    "or-tempo-copy-addr",
                    "Copy Address",
                    Btn::Ghost,
                    locked,
                    move |this, cx| {
                        if !this.session.read(cx).locked {
                            cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                        }
                    },
                    cx,
                ))
                .child(Btn::v_win(
                    "or-tempo-fund-btn",
                    "Fund Wallet",
                    Btn::Ghost,
                    locked,
                    |this, w, cx| {
                        let _ = this.navigate_destination(
                            Self::default_destination_for_sphere(CloakSphere::PrivateFunds),
                            w,
                            cx,
                        );
                    },
                    cx,
                ))
        } else {
            UiSurface::row_wrap().gap_1().child(Btn::view(
                "or-tempo-create-wallet",
                Format::pick(ui.wallet_busy, "Creating…", "Create Tempo Wallet"),
                Btn::Primary,
                locked || ui.wallet_busy,
                Self::ensure_openrouter_tempo_wallet,
                cx,
            ))
        };
        setup_rows.push(Row::sub(
            "Cloak Tempo Wallet (OUSD / USDC.e)",
            wallet_sub,
            wallet_actions,
            cx,
        ));

        // 4. Purchase controls row (Presets + Custom USD + Token selector + Preview Quote)
        let amount_buttons = UiSurface::row_wrap()
            .gap_1()
            .children(
                OPENROUTER_CREDIT_PRESETS_MICRO_USD
                    .iter()
                    .copied()
                    .map(|micros| {
                        let dollars = micros / 1_000_000;
                        let selected = ui.amount_choice == AmountChoice::Preset(micros);
                        Btn::choice(
                            format!("or-amt-{dollars}"),
                            format!("${dollars}"),
                            selected,
                            cx.listener(move |this, _, _, cx| {
                                this.openrouter_credits_ui.amount_choice =
                                    AmountChoice::Preset(micros);
                                this.openrouter_credits_ui.active_quote = None;
                                cx.notify();
                            }),
                        )
                    }),
            )
            .child(Btn::choice(
                "or-amt-custom",
                "Custom",
                ui.amount_choice == AmountChoice::Custom,
                cx.listener(|this, _, w, cx| {
                    this.openrouter_credits_ui.amount_choice = AmountChoice::Custom;
                    this.openrouter_credits_ui.active_quote = None;
                    let inp = this
                        .openrouter_credits_ui
                        .custom_amount_input
                        .get_or_insert_with(|| {
                            cx.new(|cx| {
                                InputCap::capped_input(
                                    w,
                                    cx,
                                    "USD amount (min 5.00, e.g. 15.00)",
                                    16,
                                )
                            })
                        })
                        .clone();
                    w.focus(&inp.focus_handle(cx), cx);
                    cx.notify();
                }),
            ));

        let token_buttons =
            UiSurface::row_wrap()
                .gap_1()
                .children(OpenRouterTempoToken::ALL.into_iter().map(|tok_kind| {
                    let lbl = match tok_kind {
                        OpenRouterTempoToken::Ousd => "OUSD (default)",
                        OpenRouterTempoToken::Usdce => "USDC.e",
                    };
                    Btn::choice(
                        format!("or-tok-{}", tok_kind.symbol()),
                        lbl,
                        ui.selected_token == tok_kind,
                        cx.listener(move |this, _, _, cx| {
                            this.openrouter_credits_ui.selected_token = tok_kind;
                            cx.notify();
                        }),
                    )
                }));

        let can_quote = !net_disabled
            && !ui.quote_busy
            && !ui.pay_busy
            && snap.has_management_key
            && snap.tempo_wallet_address.is_some();

        let buy_box = v_flex()
            .id("or-buy-controls")
            .px_3()
            .py_2p5()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(UiSurface::quiet(
                        "Credit amount (min $5.00, ~5% Tempo fee)",
                        cx,
                    ))
                    .child(amount_buttons),
            )
            .when(ui.amount_choice == AmountChoice::Custom, |el| {
                el.when_some(ui.custom_amount_input.clone(), |inner, inp| {
                    inner.child(Input::new(&inp).id("or-custom-usd-input").w_full())
                })
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(token_buttons)
                    .child(Btn::view(
                        "or-preview-quote-btn",
                        Format::pick(ui.quote_busy, "Fetching Quote…", "Preview Quote (Free)"),
                        Btn::Primary,
                        !can_quote,
                        Self::request_openrouter_quote,
                        cx,
                    )),
            );
        setup_rows.push(buy_box.into_any_element());

        // 5. Active Quote preview row (if present)
        if let Some(quote) = live_quote {
            let expired = quote.is_expired(Utc::now());
            let selected_offer = quote.preferred_offer(ui.selected_token).cloned();
            let countdown = quote_remaining_label(quote);
            if let Some(offer) = selected_offer {
                let insufficient = tempo_bal
                    .filter(|tb| tb.rpc_error.is_none())
                    .is_some_and(|tb| tb.balance_for(offer.token) < offer.total_micro_usd);
                let quote_for_dlg = quote.clone();
                let offer_for_dlg = offer.clone();
                let summary = format!(
                    "Buy {} credits · Fee {} · Total {} · {countdown}",
                    format_micro_usd(offer.credit_micro_usd),
                    format_micro_usd(offer.fee_micro_usd),
                    token_amount(offer.total_micro_usd, offer.token),
                );
                let detail = if insufficient {
                    format!(
                        "Tempo wallet {} balance is below {}. Fund your Tempo wallet or switch tokens.",
                        offer.token.symbol(),
                        token_amount(offer.total_micro_usd, offer.token)
                    )
                } else {
                    format!(
                        "{} · Deposit {} · Unpaid quotes never charge.",
                        Format::pick(
                            offer.fee_payer,
                            "Gas sponsored by Tempo",
                            "Gas paid in token on Tempo"
                        ),
                        Format::middle_truncate(&offer.recipient, 20)
                    )
                };
                let quote_actions = UiSurface::row_wrap()
                    .gap_1()
                    .child(Btn::v_win(
                        "or-review-pay-btn",
                        Format::pick(ui.pay_busy, "Verifying…", "Review & Pay…"),
                        Btn::Primary,
                        net_disabled || expired || ui.pay_busy,
                        move |this, w, cx| {
                            this.open_openrouter_pay_confirm_dialog(
                                quote_for_dlg.clone(),
                                offer_for_dlg.clone(),
                                stamp,
                                w,
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(Btn::view(
                        "or-dismiss-quote-btn",
                        "Cancel",
                        Btn::Ghost,
                        ui.pay_busy,
                        |this, cx| {
                            this.openrouter_credits_ui.active_quote = None;
                            cx.notify();
                        },
                        cx,
                    ));
                setup_rows.push(Row::sub(summary, detail, quote_actions, cx));
            }
            if let Some(ref stripe) = quote.stripe_offer {
                let card_total = stripe
                    .total_micro_usd
                    .map(format_micro_usd)
                    .unwrap_or_else(|| "5.5% + $0.80 min".into());
                setup_rows.push(Row::sub(
                    format!("Card option also offered ({card_total})"),
                    "OpenRouter offered Stripe Link MPP for this quote (US/Canada Link accounts via link-cli).",
                    Btn::v_win_act(
                        "or-link-cli-docs",
                        "Link CLI Guide",
                        Btn::Ghost,
                        |this, w, cx| {
                            open_external_url_confirm_dialog(
                                &this.service,
                                this.window_id.clone(),
                                "or-link-cli-docs",
                                OPENROUTER_LINK_CLI_DOCS_URL.into(),
                                w,
                                cx,
                            );
                        },
                        cx,
                    ),
                    cx,
                ));
            }
        }

        // 6. Recent Purchases & Recovery rows
        let mut history_rows: Vec<AnyElement> = Vec::new();
        for rec in snap.purchases.iter().take(6) {
            let rec_id = rec.id;
            let polling = ui.polling_record_id == Some(rec_id);
            let copy_payload = support_summary_text(rec);
            let title = format!(
                "+{} OpenRouter credits · {}",
                format_micro_usd(rec.credit_micro_usd),
                token_amount(rec.total_micro_usd, rec.token)
            );
            let mut sub_parts = vec![rec.status_message.clone()];
            if let Some(ref pid) = rec.purchase_id {
                sub_parts.push(format!("ID {pid}"));
            }
            if let Some(ref tx) = rec.tx_hash {
                sub_parts.push(format!("Tx {}", Format::middle_truncate(tx, 18)));
            }
            let actions = UiSurface::row_wrap()
                .gap_1()
                .child(phase_pill(rec.phase, cx))
                .when(
                    rec.phase.is_active() || rec.phase == OpenRouterPurchasePhase::NeedsSupport,
                    |el| {
                        let lbl = if polling {
                            "Checking…"
                        } else if rec.purchase_id.is_some() {
                            "Check Status"
                        } else {
                            "Recover Status"
                        };
                        el.child(Btn::view(
                            format!("or-poll-{rec_id}"),
                            lbl,
                            Btn::Ghost,
                            net_disabled || polling,
                            move |this, cx| {
                                this.poll_or_recover_openrouter_purchase(rec_id, cx);
                            },
                            cx,
                        ))
                    },
                )
                .child(Btn::view(
                    format!("or-copy-rec-{rec_id}"),
                    "Copy IDs",
                    Btn::Ghost,
                    locked,
                    move |this, cx| {
                        if !this.session.read(cx).locked {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                        }
                    },
                    cx,
                ))
                .when(
                    matches!(
                        rec.phase,
                        OpenRouterPurchasePhase::NeedsSupport | OpenRouterPurchasePhase::Failed
                    ),
                    |el| {
                        el.child(Btn::v_win_act(
                            format!("or-support-{rec_id}"),
                            "Support",
                            Btn::Ghost,
                            |this, w, cx| {
                                open_external_url_confirm_dialog(
                                    &this.service,
                                    this.window_id.clone(),
                                    "or-support-link",
                                    OPENROUTER_SUPPORT_URL.into(),
                                    w,
                                    cx,
                                );
                            },
                            cx,
                        ))
                    },
                );
            history_rows.push(Row::sub(title, sub_parts.join(" · "), actions, cx));
        }

        let mut form = FormPageBuilder::new("openrouter-credits-mpp")
            .gap(12.0)
            .standalone(header.into_any_element(), cx);
        if let Some(reason) = blocked {
            form = form.banner(
                NoticeTone::SecurityOrange,
                "OpenRouter credit purchases paused",
                Some(reason.into()),
                cx,
            );
        }
        if let Some((tone, msg, _)) = ui.status_note.as_ref().filter(|(_, _, s)| *s == stamp) {
            form = form.banner(*tone, "OpenRouter MPP", Some(msg.clone().into()), cx);
        }
        if let Some(err) = snap.journal_error {
            form = form.banner(
                NoticeTone::ErrorRed,
                "Purchase history unreadable",
                Some(err.into()),
                cx,
            );
        }
        form = form
            .bare_section("openrouter-credits-setup", cx)
            .rows(setup_rows);
        if !history_rows.is_empty() {
            form = form
                .section(
                    "openrouter-credits-history",
                    "Recent OpenRouter Credit Purchases",
                    cx,
                )
                .rows(history_rows);
        } else {
            form = form.standalone(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(BrandMark::icon(LucideIcon::Info, 13.).text_color(cx.theme().muted_foreground))
                    .child(UiSurface::quiet(
                        "Each Tempo purchase is saved locally before signing so interrupted top-ups recover safely without paying twice.",
                        cx,
                    ))
                    .into_any_element(),
                cx,
            );
        }
        form.finish(cx).into_any_element()
    }
}
