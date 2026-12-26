//! Render panels for OpenRouter Agent Credit Purchases (`Cloud → OpenRouter`).

use super::super::schema::CloudProviderKey;
use super::super::state::{CloudPostureStamp, CloudUiState};
use crate::spheres::shared_integration::external_url_btn;
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::openrouter_credits::{
    OPENROUTER_CREDIT_PRESETS_MICRO_USD, OPENROUTER_DOCS_URL, OPENROUTER_LINK_CLI_DOCS_URL,
    OPENROUTER_MANAGEMENT_KEYS_URL, OPENROUTER_SUPPORT_URL, OpenRouterPurchasePhase,
    OpenRouterPurchaseRecord, OpenRouterTempoToken,
};
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::OpenRouterCreditsServiceSnapshot;
use cloak_ui_kit::{
    ActionBar, BrandLogo, BrandMark, Btn, ConfirmSheet, FormPageBuilder, Format, InputCap,
    LucideIcon, NoticeTone, PostureBanner, Row, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, h_flex,
    input::{Input, InputEvent},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{
    AmountChoice, OpenRouterUiContext, balance_status_text, quote_remaining_label, record_tone,
    token_amount,
};

fn phase_display_label(rec: &OpenRouterPurchaseRecord) -> &'static str {
    if rec.evidence_conflict {
        "Needs help"
    } else if rec.phase == OpenRouterPurchasePhase::Credited {
        "Credited"
    } else if rec.is_definitive_non_payment() {
        "No payment made"
    } else if rec.phase == OpenRouterPurchasePhase::Processing {
        if rec.is_debit_confirmed() {
            "Paid · waiting for credits"
        } else {
            "Processing · transfer unconfirmed"
        }
    } else if matches!(
        rec.phase,
        OpenRouterPurchasePhase::Failed | OpenRouterPurchasePhase::NeedsSupport
    ) {
        "Needs help"
    } else {
        rec.phase.label()
    }
}

fn phase_pill(rec: &OpenRouterPurchaseRecord, cx: &App) -> AnyElement {
    StatusPill::label(phase_display_label(rec), record_tone(rec), cx).into_any_element()
}

fn can_run_status_lookup(rec: &OpenRouterPurchaseRecord, now: DateTime<Utc>) -> bool {
    if !rec.is_unresolved()
        || rec.evidence_conflict
        || rec.phase == OpenRouterPurchasePhase::Reserved
    {
        return false;
    }
    if rec.phase == OpenRouterPurchasePhase::NeedsSupport && rec.purchase_id.is_none() {
        return rec.has_valid_original_request() && rec.is_within_idempotency_window(now);
    }
    true
}

fn next_action_hint(
    rec: &OpenRouterPurchaseRecord,
    now: DateTime<Utc>,
    has_mgmt_key: bool,
    tor_missing: bool,
) -> &'static str {
    if rec.evidence_conflict {
        "Conflicting evidence · do not pay again · contact OpenRouter Support"
    } else if rec.phase == OpenRouterPurchasePhase::Credited {
        "Receipt saved"
    } else if rec.is_definitive_non_payment() {
        "No payment made · safe to request a fresh quote"
    } else if rec.phase == OpenRouterPurchasePhase::Reserved {
        "Payment being prepared · wait before starting another top-up"
    } else if tor_missing {
        "Original purchase used Tor · start Tor to check status"
    } else if !has_mgmt_key {
        "Save the original Management Key to check status, or contact OpenRouter Support"
    } else if rec.next_retry_at.is_some_and(|t| t > now) {
        "Wait ~1 min before checking status again (unpaid check only)"
    } else if rec.purchase_id.is_some() {
        "Check status (unpaid lookup — no new transfer)"
    } else if rec.first_request_at.is_none() {
        "Original request time missing · do not pay again · contact OpenRouter Support"
    } else if !rec.has_valid_original_request() {
        "Original request details incomplete · do not pay again · contact OpenRouter Support"
    } else if rec.is_within_idempotency_window(now) {
        "Recover status within 24h (unpaid lookup — no new transfer)"
    } else {
        "24h lookup window closed · do not pay again · contact OpenRouter Support"
    }
}

/// Default local support summary: omits IDs, addresses, hashes, timing, raw errors, and keys.
fn redacted_support_summary(rec: &OpenRouterPurchaseRecord) -> String {
    [
        "OpenRouter Credit Purchase (Redacted Summary)".to_owned(),
        format!(
            "Requested credits: {}",
            format_micro_usd(rec.credit_micro_usd)
        ),
        format!(
            "Quoted amount: {} on Tempo (Chain {})",
            token_amount(rec.total_micro_usd, rec.token),
            rec.chain_id
        ),
        format!("Transfer: {}", rec.transfer_label()),
        format!("Delivery: {}", rec.delivery_label()),
        format!("Status: {}", phase_display_label(rec)),
        "Identifiers, addresses, hashes, timing, and raw provider messages omitted.".to_owned(),
    ]
    .join("\n")
}

/// Revealed non-secret support references (explicitly confirmed locally; never includes secrets).
fn revealed_support_fields(rec: &OpenRouterPurchaseRecord) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("Requested credits", format_micro_usd(rec.credit_micro_usd)),
        (
            "Quoted amount",
            format!(
                "{} on Tempo (Chain {})",
                token_amount(rec.total_micro_usd, rec.token),
                rec.chain_id
            ),
        ),
    ];
    if !rec.fee_payer
        && let Some(net_fee) = rec.network_fee_micro_usd
        && net_fee > 0
    {
        fields.push((
            "Tempo network fee",
            format!("Up to {} (self-paid)", token_amount(net_fee, rec.token)),
        ));
    }
    fields.extend([
        (
            "Transfer / Delivery",
            format!("{} · {}", rec.transfer_label(), rec.delivery_label()),
        ),
        ("Idempotency-Key", rec.idempotency_key.clone()),
        (
            "Purchase ID",
            rec.purchase_id
                .clone()
                .unwrap_or_else(|| "Unavailable".into()),
        ),
        (
            "Tempo Tx Hash",
            rec.tx_hash.clone().unwrap_or_else(|| "Unavailable".into()),
        ),
        ("Original payer", rec.payer.clone()),
        ("Deposit recipient", rec.recipient.clone()),
        (
            "Evidence updated",
            format!("{} UTC", rec.updated_at.format("%Y-%m-%d %H:%M:%S")),
        ),
    ]);
    for (label, time) in [
        ("First request", rec.first_request_at),
        ("Transfer confirmed", rec.debit_confirmed_at),
        ("Credits delivered", rec.credited_at),
    ] {
        if let Some(t) = time {
            fields.push((label, t.format("%Y-%m-%d %H:%M:%S UTC").to_string()));
        }
    }
    fields
}

fn revealed_support_ids_text(rec: &OpenRouterPurchaseRecord) -> String {
    let mut lines = vec!["OpenRouter Credit Purchase (Support References)".to_owned()];
    for (k, v) in revealed_support_fields(rec) {
        lines.push(format!("{k}: {v}"));
    }
    lines.join("\n")
}

impl WorkspaceWindow {
    pub(in crate::spheres::cloud) fn render_openrouter_panel(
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

    fn open_openrouter_support_ids_dialog(
        &mut self,
        rec: OpenRouterPurchaseRecord,
        stamp: CloudPostureStamp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.openrouter_credits_ui.revealed_support_record = None;
        let rec_id = rec.id;
        let _ = ConfirmSheet::view_dialog(
            "OpenRouter Support Details",
            520.0,
            window,
            cx,
            move |dialog, owner, w, cx| {
                let valid = !owner.read(cx).session.read(cx).locked
                    && owner.read(cx).live_cloud_stamp(cx) == Some(stamp);
                let revealed = valid
                    && owner.read(cx).openrouter_credits_ui.revealed_support_record
                        == Some((rec_id, stamp));
                let body = ConfirmSheet::clamped_scroll("or-support-ids-scroll", w).gap_2();
                let body = if !valid {
                    body.child(PostureBanner::note(
                        NoticeTone::Neutral,
                        "Session changed",
                        "Close this dialog to return to OpenRouter.",
                        cx,
                    ))
                } else if !revealed {
                    body.child(PostureBanner::note(
                        NoticeTone::SecurityOrange,
                        "Support identifiers are hidden by default",
                        "Revealing displays the Idempotency-Key, Purchase ID, Tempo tx hash, \
                         original payer, deposit recipient, and timestamps locally. Secret keys \
                         and raw provider errors are never shown or sent automatically.",
                        cx,
                    ))
                } else {
                    let rows = revealed_support_fields(&rec)
                        .into_iter()
                        .map(|(k, v)| Row::kv(k, None, v, cx));
                    body.child(PostureBanner::note(
                        NoticeTone::Neutral,
                        "Local support references (never sent automatically)",
                        "Share only what OpenRouter Support requests. Secret keys are omitted.",
                        cx,
                    ))
                    .child(UiSurface::group_rows(
                        "or-support-ids-rows",
                        rows,
                        cx,
                    ))
                };

                let close_owner = owner.clone();
                let mut footer = ActionBar::new("or-support-ids-footer").secondary(Btn::ghost(
                    "or-support-ids-close",
                    "Close",
                    move |_, w, cx| {
                        close_owner.update(cx, |this, cx| {
                            this.openrouter_credits_ui.revealed_support_record = None;
                            cx.notify();
                        });
                        w.close_dialog(cx);
                    },
                ));
                if valid && !revealed {
                    let (redacted_owner, reveal_owner, rec_copy) =
                        (owner.clone(), owner.clone(), rec.clone());
                    footer = footer
                        .secondary(Btn::of(
                            "or-support-copy-redacted",
                            "Copy Redacted Summary",
                            Btn::Secondary,
                            false,
                            move |_, w, cx| {
                                if !redacted_owner.read(cx).session.read(cx).locked
                                    && redacted_owner.read(cx).live_cloud_stamp(cx) == Some(stamp)
                                {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        redacted_support_summary(&rec_copy),
                                    ));
                                    redacted_owner.update(cx, |this, cx| {
                                        this.openrouter_credits_ui.status_note = Some((
                                            NoticeTone::Neutral,
                                            "Copied redacted support summary to clipboard.".into(),
                                            stamp,
                                        ));
                                        cx.notify();
                                    });
                                }
                                w.close_dialog(cx);
                            },
                        ))
                        .primary(Btn::of(
                            "or-support-reveal-btn",
                            "Reveal Support IDs",
                            Btn::Primary,
                            false,
                            move |_, _, cx| {
                                reveal_owner.update(cx, |this, cx| {
                                    if !this.session.read(cx).locked
                                        && this.live_cloud_stamp(cx) == Some(stamp)
                                    {
                                        this.openrouter_credits_ui.revealed_support_record =
                                            Some((rec_id, stamp));
                                    }
                                    cx.notify();
                                });
                            },
                        ));
                } else if valid && revealed {
                    let (copy_owner, rec_copy) = (owner.clone(), rec.clone());
                    footer = footer.primary(Btn::of(
                        "or-support-copy-ids-btn",
                        "Copy Support IDs",
                        Btn::Primary,
                        false,
                        move |_, w, cx| {
                            if !copy_owner.read(cx).session.read(cx).locked
                                && copy_owner.read(cx).live_cloud_stamp(cx) == Some(stamp)
                            {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    revealed_support_ids_text(&rec_copy),
                                ));
                                copy_owner.update(cx, |this, cx| {
                                    this.openrouter_credits_ui.revealed_support_record = None;
                                    this.openrouter_credits_ui.status_note = Some((
                                        NoticeTone::Neutral,
                                        "Copied OpenRouter support IDs to clipboard.".into(),
                                        stamp,
                                    ));
                                    cx.notify();
                                });
                            }
                            w.close_dialog(cx);
                        },
                    ));
                }
                dialog
                    .overlay_closable(true)
                    .child(body)
                    .footer(footer.render(cx))
            },
        );
    }

    fn render_openrouter_purchase_row(
        &self,
        rec: &OpenRouterPurchaseRecord,
        context: &OpenRouterUiContext,
        now: DateTime<Utc>,
        locked: bool,
        net_disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stamp = context.stamp;
        let has_mgmt_key = context.has_management_key;
        let ui = &self.openrouter_credits_ui;
        let rec_id = rec.id;
        let polling = ui.polling_record_id == Some(rec_id);
        let wait_active = rec.next_retry_at.is_some_and(|t| t > now);
        let tor_missing = rec.via_tor && !stamp.tor_available;
        let prefix = if rec.phase == OpenRouterPurchasePhase::Credited {
            "+"
        } else {
            ""
        };
        let fee_note = if !rec.fee_payer
            && let Some(nf) = rec.network_fee_micro_usd
            && nf > 0
        {
            format!(" (+ up to {} gas)", token_amount(nf, rec.token))
        } else {
            String::new()
        };
        let title = format!(
            "{prefix}{} OpenRouter credits · {}{fee_note} on Tempo",
            format_micro_usd(rec.credit_micro_usd),
            token_amount(rec.total_micro_usd, rec.token),
        );
        let mut detail_lines = vec![
            format!(
                "Transfer: {} · Delivery: {} · Evidence {} UTC",
                rec.transfer_label(),
                rec.delivery_label(),
                rec.updated_at.format("%Y-%m-%d %H:%M")
            ),
            format!(
                "Original payer {} · Recipient {} · Provider: OpenRouter billing account",
                Format::middle_truncate(&rec.payer, 16),
                Format::middle_truncate(&rec.recipient, 16),
            ),
        ];
        if rec.is_unresolved() || rec.phase == OpenRouterPurchasePhase::Failed {
            detail_lines.push(format!(
                "Next: {}",
                next_action_hint(rec, now, has_mgmt_key, tor_missing)
            ));
        }

        let summary_payload = redacted_support_summary(rec);
        let rec_for_ids = rec.clone();
        let actions = UiSurface::row_wrap()
            .gap_1()
            .child(phase_pill(rec, cx))
            .when(can_run_status_lookup(rec, now), |el| {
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
                    net_disabled || polling || wait_active || !has_mgmt_key || tor_missing,
                    move |this, cx| {
                        this.poll_or_recover_openrouter_purchase(rec_id, cx);
                    },
                    cx,
                ))
            })
            .child(Btn::view(
                format!("or-copy-summary-{rec_id}"),
                "Copy Summary",
                Btn::Ghost,
                locked,
                move |this, cx| {
                    if !this.session.read(cx).locked && this.live_cloud_stamp(cx) == Some(stamp) {
                        cx.write_to_clipboard(ClipboardItem::new_string(summary_payload.clone()));
                        this.openrouter_credits_ui.status_note = Some((
                            NoticeTone::Neutral,
                            "Copied redacted support summary to clipboard.".into(),
                            stamp,
                        ));
                        cx.notify();
                    }
                },
                cx,
            ))
            .child(Btn::v_win(
                format!("or-support-ids-{rec_id}"),
                "Support IDs…",
                Btn::Ghost,
                locked,
                move |this, w, cx| {
                    this.open_openrouter_support_ids_dialog(rec_for_ids.clone(), stamp, w, cx);
                },
                cx,
            ))
            .when(
                rec.is_unresolved() || rec.phase == OpenRouterPurchasePhase::Failed,
                |el| {
                    el.child(external_url_btn(
                        self.service.clone(),
                        self.window_id.clone(),
                        (
                            format!("or-support-{rec_id}"),
                            "Support",
                            Btn::Ghost,
                            "or-support-link",
                        ),
                        OPENROUTER_SUPPORT_URL.into(),
                        false,
                    ))
                },
            );
        Row::sub(title, detail_lines.join("\n"), actions, cx)
    }

    fn render_openrouter_credits_section(
        &self,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snap: OpenRouterCreditsServiceSnapshot = self.service.openrouter_credits_snapshot();
        let ui = &self.openrouter_credits_ui;
        let ctx = self.openrouter_ui_context(&snap, stamp, cx);
        let blocked = self.openrouter_net_blocked(stamp, cx);
        let net_disabled = blocked.is_some();
        let locked = self.session.read(cx).locked;
        let via_tor = ctx.via_tor;
        let live_bal = ui
            .balances
            .as_ref()
            .filter(|(_, c)| *c == ctx)
            .map(|(b, _)| b);
        let live_quote = ui
            .active_quote
            .as_ref()
            .filter(|(_, c)| *c == ctx)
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
            .child(external_url_btn(
                self.service.clone(),
                self.window_id.clone(),
                (
                    "or-credits-docs-btn",
                    "MPP Docs",
                    Btn::Ghost,
                    "or-credits-docs-btn",
                ),
                OPENROUTER_DOCS_URL.into(),
                false,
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
            .child(external_url_btn(
                self.service.clone(),
                self.window_id.clone(),
                (
                    "or-mgmt-create-link",
                    "Create Key…",
                    Btn::Ghost,
                    "or-mgmt-create-link",
                ),
                OPENROUTER_MANAGEMENT_KEYS_URL.into(),
                false,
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
                        .aria_label("OpenRouter management key for billing")
                        .mask_toggle()
                        .w_full(),
                )
                .child(Btn::pair(
                    Btn::of(
                        "or-mgmt-key-save",
                        Format::pick(ui.mgmt_key_busy, "Saving…", "Save management key"),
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

        // 3. Tempo payer row (preserves finished inline payer picker & receive guidance)
        let tempo_bal = live_bal
            .and_then(|b| b.tempo.as_ref())
            .filter(|balance| snap.tempo_wallet_address.as_ref() == Some(&balance.address));
        let wallet_sub = match (&snap.tempo_wallet_address, tempo_bal) {
            (Some(addr), Some(tb)) if tb.rpc_error.is_some() => format!(
                "{} · Tempo balance unavailable (RPC error) · Refresh to retry",
                Format::middle_truncate(addr, 18),
            ),
            (Some(addr), Some(tb)) => format!(
                "{} · OUSD {} · USDC.e {} · checked {} UTC (Tempo Chain 4217)",
                Format::middle_truncate(addr, 18),
                format_micro_usd(tb.ousd_micro_usd).trim_start_matches('$'),
                format_micro_usd(tb.usdce_micro_usd).trim_start_matches('$'),
                tb.checked_at.format("%H:%M"),
            ),
            (Some(addr), None) => format!(
                "{} · Balance not checked yet (OUSD / USDC.e on Tempo, chain 4217)",
                Format::middle_truncate(addr, 20),
            ),
            (None, _) => {
                "Select an account for OpenRouter payments in OUSD or USDC.e on Tempo.".into()
            }
        };
        if let Some(addr) = snap.tempo_wallet_address.clone() {
            let wallet_actions = UiSurface::row_wrap()
                .gap_1()
                .child(Btn::view(
                    "or-tempo-refresh-btn",
                    Format::pick(ui.balances_busy, "Refreshing…", "Refresh"),
                    Btn::Ghost,
                    net_disabled || ui.balances_busy,
                    Self::refresh_openrouter_credits_balances,
                    cx,
                ))
                .child(Btn::v_win(
                    "or-tempo-receive",
                    "Receive on Tempo…",
                    Btn::Ghost,
                    locked,
                    move |this, w, cx| {
                        let token = this.openrouter_credits_ui.selected_token;
                        crate::spheres::shared_integration::show_receive(
                            &this.service,
                            &addr,
                            Some(token),
                            w,
                            cx,
                        );
                    },
                    cx,
                ))
                .children(self.wallet_actions("or-tempo", None, cx));
            setup_rows.push(Row::sub("Tempo Wallet", wallet_sub, wallet_actions, cx));
            if let Some(custody) = self.wallet_fields("or-tempo", cx) {
                setup_rows.push(custody);
            }
        } else {
            setup_rows.push(UiSurface::quiet(wallet_sub, cx).into_any_element());
            setup_rows.push(
                Btn::v_win(
                    "or-choose-payer",
                    "Choose account…",
                    Btn::Secondary,
                    locked,
                    Self::choose_router_payer,
                    cx,
                )
                .into_any_element(),
            );
        }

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
                                this.openrouter_credits_ui.invalidate_quote();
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
                    this.openrouter_credits_ui.invalidate_quote();
                    let inp = this
                        .openrouter_credits_ui
                        .custom_amount_input
                        .get_or_insert_with(|| {
                            let inp = cx.new(|cx| {
                                InputCap::capped_input(
                                    w,
                                    cx,
                                    "USD amount (min 5.00, e.g. 15.00)",
                                    16,
                                )
                            });
                            cx.subscribe(&inp, |this, _, ev: &InputEvent, cx| {
                                if matches!(ev, InputEvent::Change) {
                                    this.openrouter_credits_ui.invalidate_quote();
                                    cx.notify();
                                }
                            })
                            .detach();
                            inp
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
                    inner.child(
                        Input::new(&inp)
                            .id("or-custom-usd-input")
                            .aria_label("Credit amount in USD")
                            .w_full(),
                    )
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

        // 5. Active Quote preview row (if present and bound to live context)
        if let Some(quote) = live_quote {
            let expired = quote.is_expired(Utc::now());
            let countdown = quote_remaining_label(quote);
            let offer = quote.offer_for(ui.selected_token);
            let dismiss = Btn::view(
                "or-dismiss-quote-btn",
                Format::pick(offer.is_some(), "Cancel", "Dismiss"),
                Btn::Ghost,
                ui.pay_busy,
                |this: &mut WorkspaceWindow, cx| {
                    this.openrouter_credits_ui.invalidate_quote();
                    cx.notify();
                },
                cx,
            );
            if let Some(offer) = offer {
                let net_fee = offer.max_network_fee();
                let max_debit = offer.max_debit();
                let bal_note =
                    balance_status_text(tempo_bal, offer.token, max_debit.as_ref().ok().copied());
                let quote_for_dlg = quote.clone();
                let offer_for_dlg = offer.clone();
                let ctx_for_dlg = ctx.clone();
                let fee_summary = if offer.fee_payer {
                    format!(
                        "Buy {} credits · Platform fee {} · Gas sponsored · {countdown}",
                        format_micro_usd(offer.credit_micro_usd),
                        format_micro_usd(offer.fee_micro_usd),
                    )
                } else {
                    format!(
                        "Buy {} credits · Platform fee {} · Tempo fee up to {} · {countdown}",
                        format_micro_usd(offer.credit_micro_usd),
                        format_micro_usd(offer.fee_micro_usd),
                        token_amount(net_fee, offer.token),
                    )
                };
                let detail = format!(
                    "Balance: {bal_note} · Deposit {} · Unpaid quotes never charge.",
                    Format::middle_truncate(&offer.recipient, 20),
                );
                let quote_actions = UiSurface::row_wrap()
                    .gap_1()
                    .child(Btn::v_win(
                        "or-review-pay-btn",
                        Format::pick(ui.pay_busy, "Verifying…", "Review & Pay…"),
                        Btn::Primary,
                        net_disabled
                            || expired
                            || ui.pay_busy
                            || ctx.payer_address.is_none()
                            || max_debit.is_err(),
                        move |this, w, cx| {
                            this.open_openrouter_pay_confirm_dialog(
                                quote_for_dlg.clone(),
                                offer_for_dlg.clone(),
                                ctx_for_dlg.clone(),
                                w,
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(dismiss);
                setup_rows.push(
                    v_flex()
                        .gap_1()
                        .child(div().px_3().pt_2().child(super::quote_total(offer)))
                        .child(Row::sub(fee_summary, detail, quote_actions, cx))
                        .into_any_element(),
                );
            } else {
                setup_rows.push(Row::sub(
                    format!("{} not included in this quote", ui.selected_token.symbol()),
                    "Select an offered token or request a fresh quote.",
                    dismiss,
                    cx,
                ));
            }
            if let Some(ref stripe) = quote.stripe_offer {
                let card_total = stripe
                    .total_micro_usd
                    .map(format_micro_usd)
                    .unwrap_or_else(|| "5.5% + $0.80 min".into());
                setup_rows.push(Row::sub(
                    format!("Card option also offered ({card_total})"),
                    "OpenRouter offered Stripe Link MPP for this quote (US/Canada Link accounts via link-cli).",
                    external_url_btn(
        self.service.clone(),
        self.window_id.clone(),
        ("or-link-cli-docs","Link CLI Guide",Btn::Ghost,"or-link-cli-docs"),
        OPENROUTER_LINK_CLI_DOCS_URL.into(),
        false,
    ),
                    cx,
                ));
            }
        }

        // 6. Every unresolved / needs-support purchase first, then six recent closed purchases
        let now = Utc::now();
        let mut render_row = |rec: &OpenRouterPurchaseRecord| {
            self.render_openrouter_purchase_row(rec, &ctx, now, locked, net_disabled, cx)
        };
        let unresolved_rows: Vec<_> = snap
            .purchases
            .iter()
            .filter(|rec| rec.is_unresolved())
            .map(&mut render_row)
            .collect();
        let closed_rows: Vec<_> = snap
            .purchases
            .iter()
            .filter(|rec| !rec.is_unresolved())
            .take(6)
            .map(render_row)
            .collect();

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
        let pending = unresolved_rows.len();
        if pending > 0 {
            form = form
                .section(
                    "openrouter-credits-unresolved",
                    format!("Needs attention ({pending})"),
                    cx,
                )
                .rows(unresolved_rows);
        }
        if !closed_rows.is_empty() {
            form = form
                .section("openrouter-credits-history", "Recent purchases", cx)
                .rows(closed_rows);
        } else if pending == 0 {
            form = form.standalone(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        BrandMark::icon(LucideIcon::Info, 13.)
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(UiSurface::quiet(
                        "Each Tempo purchase is saved locally before signing so interrupted \
                         top-ups recover safely without paying twice.",
                        cx,
                    ))
                    .into_any_element(),
                cx,
            );
        }
        form.finish(cx).into_any_element()
    }
}
