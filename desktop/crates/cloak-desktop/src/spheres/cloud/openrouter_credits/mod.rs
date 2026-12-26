//! OpenRouter Agent Credit Purchases (MPP via Tempo) UI inside `Cloud → OpenRouter`.
//!
//! Mirrors `boundless.rs` using `cloak-ui-kit` deep primitives (`FormPageBuilder`, `Row`,
//! `ConfirmSheet`, `ActionBar`, `PostureBanner`, `StatusPill`, `UiSurface`, `Btn`).
//! All network, signing, SpendLedger, and journal persistence is owned by `DesktopService`.

mod view;

use super::state::{CloudPostureStamp, CloudSphereGlobal};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::openrouter_credits::{
    OPENROUTER_POLL_INTERVAL_SECS, OpenRouterCreditQuote, OpenRouterPurchasePhase,
    OpenRouterPurchaseRecord, OpenRouterTempoOffer, OpenRouterTempoToken,
    OpenRouterTempoWalletBalances, parse_openrouter_credit_amount,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::{OpenRouterCreditsServiceSnapshot, OpenRouterLiveBalances};
use cloak_ui_kit::{
    ActionBar, BrandLogo, BrandMark, Btn, ConfirmSheet, Format, NoticeTone, PostureBanner, Row,
    UiSurface,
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

/// Full session, route, key, and payer identity binding cached quotes and indicative balances.
#[derive(Clone, PartialEq, Eq)]
struct OpenRouterUiContext {
    stamp: CloudPostureStamp,
    via_tor: bool,
    has_management_key: bool,
    payer_account_id: Option<Uuid>,
    payer_address: Option<String>,
}

#[derive(Default)]
pub(crate) struct OpenRouterCreditsUi {
    op_gen: u64,
    balance_gen: u64,
    quote_gen: u64,
    pay_gen: u64,
    mgmt_key_gen: u64,
    amount_choice: AmountChoice,
    custom_amount_input: Option<Entity<InputState>>,
    selected_token: OpenRouterTempoToken,
    mgmt_key_input: Option<Entity<InputState>>,
    mgmt_key_busy: bool,
    balances_busy: bool,
    balances: Option<(OpenRouterLiveBalances, OpenRouterUiContext)>,
    quote_busy: bool,
    active_quote: Option<(OpenRouterCreditQuote, OpenRouterUiContext)>,
    pay_busy: bool,
    polling_record_id: Option<Uuid>,
    auto_poll_task: Option<Task<()>>,
    revealed_support_record: Option<(Uuid, CloudPostureStamp)>,
    status_note: Option<(NoticeTone, String, CloudPostureStamp)>,
    last_posture: Option<(u64, u64, SecurityProfile, bool, u64, bool)>,
}

impl OpenRouterCreditsUi {
    pub(crate) fn clear_sensitive(&mut self) {
        self.invalidate_network_state();
        self.pay_gen = self.pay_gen.saturating_add(1);
        self.mgmt_key_gen = self.mgmt_key_gen.saturating_add(1);
        self.mgmt_key_input = None;
        self.mgmt_key_busy = false;
        self.custom_amount_input = None;
        self.pay_busy = false;
        self.status_note = None;
    }

    pub(crate) fn invalidate_network_state(&mut self) {
        self.op_gen = self.op_gen.saturating_add(1);
        self.balance_gen = self.balance_gen.saturating_add(1);
        self.invalidate_quote();
        self.balances_busy = false;
        self.balances = None;
        self.polling_record_id = None;
        self.auto_poll_task = None;
        self.revealed_support_record = None;
    }

    fn invalidate_quote(&mut self) {
        self.quote_gen = self.quote_gen.saturating_add(1);
        self.quote_busy = false;
        self.active_quote = None;
    }
}

fn bump_cloud_windows_generation(cx: &mut App) {
    let windows = &mut cx.default_global::<CloudSphereGlobal>().0.windows;
    for ui in windows.values_mut() {
        ui.refresh_generation = ui.refresh_generation.saturating_add(1);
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
    let label = match offer.max_debit() {
        Ok(max) if offer.max_network_fee() > 0 => {
            format!("Maximum debit · {}", token_amount(max, offer.token))
        }
        Ok(max) => format!("Total to pay · {}", token_amount(max, offer.token)),
        Err(err) => err,
    };
    div()
        .text_lg()
        .font_semibold()
        .font_features(cloak_ui_kit::ThemeTokens::tabular_nums())
        .child(label)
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

fn record_tone(rec: &OpenRouterPurchaseRecord) -> NoticeTone {
    if rec.evidence_conflict {
        return NoticeTone::SecurityOrange;
    }
    match rec.phase {
        OpenRouterPurchasePhase::Credited => NoticeTone::LiveGreen,
        OpenRouterPurchasePhase::Failed if rec.is_definitive_non_payment() => NoticeTone::ErrorRed,
        OpenRouterPurchasePhase::Failed
        | OpenRouterPurchasePhase::PossiblySent
        | OpenRouterPurchasePhase::NeedsSupport => NoticeTone::SecurityOrange,
        OpenRouterPurchasePhase::Reserved
        | OpenRouterPurchasePhase::AwaitingPayment
        | OpenRouterPurchasePhase::Processing => NoticeTone::InfoBlue,
    }
}

fn balance_status_text(
    tempo_bal: Option<&OpenRouterTempoWalletBalances>,
    token: OpenRouterTempoToken,
    maximum: Option<u64>,
) -> String {
    let Some(tb) = tempo_bal else {
        return "Not checked yet · re-checked live on Pay".into();
    };
    if tb.rpc_error.is_some() {
        return "Unavailable (Tempo RPC error) · re-checked live on Pay".into();
    }
    let avail = tb.balance_for(token);
    let checked = tb.checked_at.format("%H:%M UTC");
    if let Some(max) = maximum
        && avail < max
    {
        format!(
            "{} available at {checked} (below max {} · re-checked live on Pay)",
            token_amount(avail, token),
            token_amount(max, token),
        )
    } else {
        format!(
            "{} available (checked {checked})",
            token_amount(avail, token)
        )
    }
}

impl WorkspaceWindow {
    fn openrouter_via_tor(&self, stamp: CloudPostureStamp, cx: &App) -> bool {
        stamp.effective_profile == SecurityProfile::AnonCloud
            || self.cloud_state(cx).is_some_and(|st| st.token_tor)
    }

    fn openrouter_ui_context(
        &self,
        snap: &OpenRouterCreditsServiceSnapshot,
        stamp: CloudPostureStamp,
        cx: &App,
    ) -> OpenRouterUiContext {
        OpenRouterUiContext {
            stamp,
            via_tor: self.openrouter_via_tor(stamp, cx),
            has_management_key: snap.has_management_key,
            payer_account_id: snap.tempo_wallet_account_id,
            payer_address: snap.tempo_wallet_address.clone(),
        }
    }

    fn live_openrouter_ui_context(&self, cx: &App) -> Option<OpenRouterUiContext> {
        let stamp = self.live_cloud_stamp(cx)?;
        let snap = self.service.openrouter_credits_snapshot();
        Some(self.openrouter_ui_context(&snap, stamp, cx))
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
        let (locked, svc_gen, epoch, profile, offline) = {
            let sess = self.session.read(cx);
            (
                sess.locked,
                sess.service_generation,
                sess.policy_epoch,
                sess.security_profile,
                sess.offline_session_enforced,
            )
        };
        if locked {
            self.openrouter_credits_ui.clear_sensitive();
            self.openrouter_credits_ui.last_posture = None;
            return;
        }
        let (refresh_gen, token_tor) = self
            .cloud_state(cx)
            .map(|st| (st.refresh_generation, st.token_tor))
            .unwrap_or((0, false));
        let via_tor = profile == SecurityProfile::AnonCloud || token_tor;
        let cur = (svc_gen, epoch, profile, offline, refresh_gen, via_tor);
        if offline || profile == SecurityProfile::LocalOnly {
            self.openrouter_credits_ui.invalidate_network_state();
        } else if let Some(prev) = self.openrouter_credits_ui.last_posture
            && prev != cur
        {
            if prev.0 != cur.0 {
                self.openrouter_credits_ui.clear_sensitive();
            } else {
                self.openrouter_credits_ui.invalidate_network_state();
            }
        }
        self.openrouter_credits_ui.last_posture = Some(cur);
    }

    pub(in crate::spheres::cloud) fn choose_router_payer(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::spheres::shared_integration::{PayerTask, choose_payer};
        if self.openrouter_credits_ui.pay_busy {
            return;
        }
        let draft = self.selected_openrouter_amount_raw(cx);
        let draft = if draft.is_empty() {
            "Choose account".into()
        } else {
            format!("{} USD in credits", draft)
        };
        choose_payer(
            &self.service,
            &self.window_id,
            PayerTask::OpenRouter(self.openrouter_credits_ui.selected_token),
            draft,
            w,
            cx,
            |this, res, cx| {
                this.invalidate_wallet_routes(cx);
                if let Some(stamp) = this.live_cloud_stamp(cx) {
                    let (tone, note) = match res {
                        Ok(()) => (
                            NoticeTone::LiveGreen,
                            "Payer saved. Review a new quote before paying.".into(),
                        ),
                        Err(e) => (NoticeTone::ErrorRed, e),
                    };
                    this.openrouter_credits_ui.status_note = Some((tone, note, stamp));
                }
                cx.notify();
            },
        );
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
        self.openrouter_credits_ui.invalidate_network_state();
        self.openrouter_credits_ui.mgmt_key_gen =
            self.openrouter_credits_ui.mgmt_key_gen.saturating_add(1);
        let op_gen = self.openrouter_credits_ui.op_gen;
        let key_gen = self.openrouter_credits_ui.mgmt_key_gen;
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
                if w.openrouter_credits_ui.mgmt_key_gen != key_gen {
                    return;
                }
                w.openrouter_credits_ui.mgmt_key_busy = false;
                if w.openrouter_credits_ui.op_gen != op_gen || w.live_cloud_stamp(cx) != Some(stamp)
                {
                    w.openrouter_credits_ui.invalidate_network_state();
                    cx.notify();
                    return;
                }
                match res {
                    Ok(opt_hint) => {
                        w.openrouter_credits_ui.mgmt_key_input = None;
                        w.openrouter_credits_ui.invalidate_network_state();
                        bump_cloud_windows_generation(cx);
                        let (tone, msg) = match opt_hint {
                            Some(hint) => (
                                NoticeTone::LiveGreen,
                                format!(
                                    "Saved OpenRouter Management Key ({hint}). Refresh balances \
                                     and request a new quote."
                                ),
                            ),
                            None => (
                                NoticeTone::Neutral,
                                "Removed OpenRouter Management Key from SecretStore.".into(),
                            ),
                        };
                        if let Some(next) = w.live_cloud_stamp(cx) {
                            w.openrouter_credits_ui.status_note = Some((tone, msg, next));
                        }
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

    fn openrouter_request_context(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<OpenRouterUiContext> {
        let ctx = self.live_openrouter_ui_context(cx)?;
        if let Some(blocked) = self.openrouter_net_blocked(ctx.stamp, cx) {
            self.openrouter_credits_ui.status_note =
                Some((NoticeTone::SecurityOrange, blocked.into(), ctx.stamp));
            cx.notify();
            return None;
        }
        Some(ctx)
    }

    fn refresh_openrouter_credits_balances(&mut self, cx: &mut Context<Self>) {
        if self.openrouter_credits_ui.balances_busy {
            return;
        }
        let Some(ctx) = self.openrouter_request_context(cx) else {
            return;
        };
        self.openrouter_credits_ui.balances = None;
        let quote_stale = self
            .openrouter_credits_ui
            .active_quote
            .as_ref()
            .is_some_and(|(q, c)| *c != ctx || q.is_expired(Utc::now()));
        if quote_stale {
            self.openrouter_credits_ui.invalidate_quote();
        }
        self.openrouter_credits_ui.balance_gen =
            self.openrouter_credits_ui.balance_gen.saturating_add(1);
        let (op_gen, bal_gen) = (
            self.openrouter_credits_ui.op_gen,
            self.openrouter_credits_ui.balance_gen,
        );
        self.openrouter_credits_ui.balances_busy = true;
        let rx = self.service.openrouter_refresh_balances_async(ctx.via_tor);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Balance check cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                if w.openrouter_credits_ui.op_gen != op_gen
                    || w.openrouter_credits_ui.balance_gen != bal_gen
                {
                    return;
                }
                w.openrouter_credits_ui.balances_busy = false;
                if w.live_openrouter_ui_context(cx).as_ref() != Some(&ctx) {
                    w.openrouter_credits_ui.invalidate_network_state();
                    cx.notify();
                    return;
                }
                match res {
                    Ok(live) => {
                        let addr_ok = live.tempo.as_ref().map(|t| t.address.as_str())
                            == ctx.payer_address.as_deref();
                        if live.via_tor != ctx.via_tor || !addr_ok {
                            w.openrouter_credits_ui.invalidate_network_state();
                            cx.notify();
                            return;
                        }
                        let note_err = live
                            .tempo
                            .as_ref()
                            .and_then(|t| t.rpc_error.clone())
                            .or_else(|| live.account_credits_error.clone());
                        w.openrouter_credits_ui.balances = Some((live, ctx.clone()));
                        if let Some(err) = note_err {
                            w.openrouter_credits_ui.status_note =
                                Some((NoticeTone::SecurityOrange, err, ctx.stamp));
                        }
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.balances = None;
                        w.openrouter_credits_ui.invalidate_quote();
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, ctx.stamp));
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
        let Some(ctx) = self.openrouter_request_context(cx) else {
            return;
        };
        let amount_raw = self.selected_openrouter_amount_raw(cx);
        if let Err(err) = parse_openrouter_credit_amount(&amount_raw) {
            self.openrouter_credits_ui.status_note =
                Some((NoticeTone::SecurityOrange, err, ctx.stamp));
            return cx.notify();
        }
        self.openrouter_credits_ui.invalidate_quote();
        let (op_gen, quote_gen) = (
            self.openrouter_credits_ui.op_gen,
            self.openrouter_credits_ui.quote_gen,
        );
        self.openrouter_credits_ui.quote_busy = true;
        self.openrouter_credits_ui.status_note = None;
        let requested_amount = amount_raw.clone();
        let rx = self
            .service
            .openrouter_request_quote_async(amount_raw, ctx.via_tor);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Quote request cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                if w.openrouter_credits_ui.op_gen != op_gen
                    || w.openrouter_credits_ui.quote_gen != quote_gen
                {
                    return;
                }
                w.openrouter_credits_ui.quote_busy = false;
                if w.live_openrouter_ui_context(cx).as_ref() != Some(&ctx)
                    || w.selected_openrouter_amount_raw(cx) != requested_amount
                {
                    w.openrouter_credits_ui.active_quote = None;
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
                        w.openrouter_credits_ui.active_quote = Some((quote, ctx.clone()));
                        w.openrouter_credits_ui.status_note = Some((
                            NoticeTone::InfoBlue,
                            "Quote ready — no charge has been made. Review fees and maximum \
                             debit before paying."
                                .into(),
                            ctx.stamp,
                        ));
                    }
                    Err(err) => {
                        w.openrouter_credits_ui.status_note =
                            Some((NoticeTone::ErrorRed, err, ctx.stamp));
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
        ctx: OpenRouterUiContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_payer) = ctx.payer_address.clone() else {
            return;
        };
        let (op_gen, quote_gen) = (
            self.openrouter_credits_ui.op_gen,
            self.openrouter_credits_ui.quote_gen,
        );
        let net_label = Format::pick(
            ctx.via_tor,
            "Tor · OpenRouter cannot see your IP address",
            "Direct HTTPS · OpenRouter can see your IP address",
        );
        let net_fee = offer.max_network_fee();
        let max_debit = offer.max_debit();
        let gas_fee = if offer.fee_payer {
            "Covered by sponsor".to_owned()
        } else {
            format!(
                "Up to {} (paid in {})",
                token_amount(net_fee, offer.token),
                offer.token.symbol()
            )
        };
        let max_val = match &max_debit {
            Ok(max) => token_amount(*max, offer.token),
            Err(err) => err.clone(),
        };
        let _ = ConfirmSheet::view_dialog("", 520.0, window, cx, move |dialog, owner, w, cx| {
            let busy = owner.read(cx).openrouter_credits_ui.pay_busy;
            let stale = owner.read(cx).openrouter_credits_ui.op_gen != op_gen
                || owner.read(cx).openrouter_credits_ui.quote_gen != quote_gen
                || owner.read(cx).live_openrouter_ui_context(cx).as_ref() != Some(&ctx)
                || owner
                    .read(cx)
                    .openrouter_net_blocked(ctx.stamp, cx)
                    .is_some();
            let expired = quote.is_expired(Utc::now());
            let bal_text = {
                let ui = &owner.read(cx).openrouter_credits_ui;
                let tb = ui
                    .balances
                    .as_ref()
                    .filter(|(_, c)| *c == ctx)
                    .and_then(|(b, _)| b.tempo.as_ref());
                balance_status_text(tb, offer.token, max_debit.as_ref().ok().copied())
            };
            let pay_label = match (busy, &max_debit) {
                (true, _) => "Verifying…".into(),
                (false, Ok(max)) if net_fee > 0 => {
                    format!("Pay up to {}", token_amount(*max, offer.token))
                }
                (false, Ok(max)) => format!("Pay {}", token_amount(*max, offer.token)),
                (false, Err(_)) => "Unavailable".into(),
            };
            let summary_rows = [
                ("Credits added", format_micro_usd(offer.credit_micro_usd)),
                (
                    "Token",
                    format!("{} ({})", offer.token.label(), offer.token.symbol()),
                ),
                ("Platform fee", format_micro_usd(offer.fee_micro_usd)),
                ("Tempo network fee", gas_fee.clone()),
                ("Maximum debit", max_val.clone()),
                ("Tempo balance", bal_text),
                (
                    "Network",
                    format!("Tempo Mainnet (Chain {})", offer.chain_id),
                ),
                ("Transport", net_label.to_owned()),
                ("Payer", expected_payer.clone()),
                ("Deposit recipient", offer.recipient.clone()),
                (
                    "Quote window",
                    format!(
                        "{} UTC ({})",
                        quote.expires_at.format("%H:%M:%S"),
                        quote_remaining_label(&quote)
                    ),
                ),
            ]
            .into_iter()
            .map(|(k, v)| Row::kv(k, None, v, cx));
            let (pay_owner, q_exec, ctx_exec, tok) =
                (owner.clone(), quote.clone(), ctx.clone(), offer.token);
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
                        .when(stale, |el| {
                            el.child(PostureBanner::note(
                                NoticeTone::ErrorRed,
                                "Account, key, or route changed",
                                "Close this dialog and click Preview Quote for a fresh review.",
                                cx,
                            ))
                        })
                        .when(!stale && expired, |el| {
                            el.child(PostureBanner::note(
                                NoticeTone::ErrorRed,
                                "Quote expired",
                                "Close this dialog and click Preview Quote for a fresh quote.",
                                cx,
                            ))
                        })
                        .child(PostureBanner::note(
                            NoticeTone::SecurityOrange,
                            "One-shot Tempo MPP payment",
                            "Confirming re-checks live Tempo balance, account revision, and terms \
                             before signing once. On interruption, Cloak saves the record so you \
                             can check status without paying twice.",
                            cx,
                        ))
                        .child(UiSurface::group_rows("or-pay-summary", summary_rows, cx)),
                )
                .footer(
                    ActionBar::new("or-pay-confirm-footer")
                        .secondary(Btn::ghost("or-pay-cancel", "Cancel", |_, w, cx| {
                            w.close_dialog(cx);
                        }))
                        .primary(Btn::of(
                            "or-pay-submit",
                            pay_label,
                            Btn::Primary,
                            busy || expired || stale || max_debit.is_err(),
                            move |_, w, cx| {
                                w.close_dialog(cx);
                                pay_owner.update(cx, |this, cx| {
                                    this.execute_openrouter_purchase(
                                        q_exec.clone(),
                                        tok,
                                        ctx_exec.clone(),
                                        op_gen,
                                        quote_gen,
                                        cx,
                                    );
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
        ctx: OpenRouterUiContext,
        expected_op_gen: u64,
        expected_quote_gen: u64,
        cx: &mut Context<Self>,
    ) {
        if self.openrouter_credits_ui.pay_busy {
            return;
        }
        let stale_reason = if self.openrouter_credits_ui.op_gen != expected_op_gen
            || self.openrouter_credits_ui.quote_gen != expected_quote_gen
            || self.live_openrouter_ui_context(cx).as_ref() != Some(&ctx)
        {
            Some("Account, key, or connection changed. Review a new quote before paying.".into())
        } else if let Some(blocked) = self.openrouter_net_blocked(ctx.stamp, cx) {
            Some(blocked.to_owned())
        } else {
            quote
                .validate_for_tempo_offer(token, Utc::now())
                .and_then(|offer| offer.max_debit())
                .err()
        };
        let Some(expected_payer) = ctx.payer_address.clone() else {
            self.openrouter_credits_ui.invalidate_network_state();
            return cx.notify();
        };
        if let Some(reason) = stale_reason {
            self.openrouter_credits_ui.invalidate_network_state();
            if let Some(stamp) = self.live_cloud_stamp(cx) {
                self.openrouter_credits_ui.status_note =
                    Some((NoticeTone::SecurityOrange, reason, stamp));
            }
            return cx.notify();
        }
        self.openrouter_credits_ui.pay_gen = self.openrouter_credits_ui.pay_gen.saturating_add(1);
        let (op_gen, pay_gen) = (
            self.openrouter_credits_ui.op_gen,
            self.openrouter_credits_ui.pay_gen,
        );
        self.openrouter_credits_ui.pay_busy = true;
        self.openrouter_credits_ui.status_note = Some((
            NoticeTone::InfoBlue,
            "Verifying owner approval and re-checking live Tempo balance…".into(),
            ctx.stamp,
        ));
        let rx = self.service.openrouter_execute_purchase_async(
            quote,
            token,
            ctx.via_tor,
            expected_payer,
        );
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Purchase cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                if w.openrouter_credits_ui.pay_gen != pay_gen {
                    return;
                }
                w.openrouter_credits_ui.pay_busy = false;
                if w.session.read(cx).locked
                    || w.session.read(cx).service_generation != ctx.stamp.service_generation
                {
                    w.openrouter_credits_ui.clear_sensitive();
                    cx.notify();
                    return;
                }
                w.openrouter_credits_ui.invalidate_quote();
                w.openrouter_credits_ui.balances = None;
                if w.openrouter_credits_ui.op_gen != op_gen {
                    cx.notify();
                    return;
                }
                if w.live_cloud_stamp(cx) == Some(ctx.stamp)
                    && w.openrouter_via_tor(ctx.stamp, cx) == ctx.via_tor
                {
                    w.show_openrouter_purchase(res, ctx.stamp, ctx.via_tor, cx);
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
                if w.openrouter_credits_ui.op_gen != op_gen {
                    return;
                }
                if w.openrouter_credits_ui.polling_record_id == Some(record_id) {
                    w.openrouter_credits_ui.polling_record_id = None;
                }
                if w.live_cloud_stamp(cx) == Some(stamp)
                    && w.openrouter_via_tor(stamp, cx) == via_tor
                {
                    w.show_openrouter_purchase(res, stamp, via_tor, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_openrouter_purchase(
        &mut self,
        result: Result<OpenRouterPurchaseRecord, String>,
        stamp: CloudPostureStamp,
        via_tor: bool,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(rec) => {
                self.openrouter_credits_ui.status_note =
                    Some((record_tone(&rec), rec.status_message, stamp));
                if rec.phase.is_pollable() && !rec.evidence_conflict {
                    self.schedule_openrouter_auto_poll(
                        rec.id,
                        rec.next_retry_at,
                        stamp,
                        via_tor,
                        cx,
                    );
                } else {
                    self.openrouter_credits_ui.auto_poll_task = None;
                    if rec.phase == OpenRouterPurchasePhase::Credited && !rec.evidence_conflict {
                        self.openrouter_credits_ui.balances = None;
                        self.refresh_openrouter_credits_balances(cx);
                    }
                }
            }
            Err(err) => {
                self.openrouter_credits_ui.status_note = Some((NoticeTone::ErrorRed, err, stamp))
            }
        }
    }

    fn schedule_openrouter_auto_poll(
        &mut self,
        record_id: Uuid,
        next_retry_at: Option<DateTime<Utc>>,
        stamp: CloudPostureStamp,
        via_tor: bool,
        cx: &mut Context<Self>,
    ) {
        let op_gen = self.openrouter_credits_ui.op_gen;
        let wait_secs = next_retry_at
            .map(|t| {
                (t - Utc::now())
                    .num_seconds()
                    .max(OPENROUTER_POLL_INTERVAL_SECS as i64) as u64
            })
            .unwrap_or(OPENROUTER_POLL_INTERVAL_SECS);
        self.openrouter_credits_ui.auto_poll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(wait_secs))
                .await;
            let _ = this.update(cx, |w, cx| {
                if w.openrouter_credits_ui.op_gen == op_gen
                    && w.live_cloud_stamp(cx) == Some(stamp)
                    && w.openrouter_via_tor(stamp, cx) == via_tor
                {
                    w.poll_or_recover_openrouter_purchase(record_id, cx);
                }
            });
        }));
    }
}
