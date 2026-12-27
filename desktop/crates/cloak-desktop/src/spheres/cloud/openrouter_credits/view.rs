//! Render panels for OpenRouter Agent Credit Purchases (`Cloud → OpenRouter`).

use super::super::detail::ProviderPanel;
use super::super::state::CloudPostureStamp;
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use chrono::Utc;
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::openrouter_credits::{
    OPENROUTER_CREDIT_PRESETS_MICRO_USD, OPENROUTER_DOCS_URL, OPENROUTER_LINK_CLI_DOCS_URL,
    OPENROUTER_MANAGEMENT_KEYS_URL, OPENROUTER_SUPPORT_URL, OpenRouterPurchasePhase,
    OpenRouterTempoToken,
};
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::OpenRouterCreditsServiceSnapshot;
use cloak_ui_kit::{
    BrandLogo, BrandMark, Btn, FormPageBuilder, Format, InputCap, LucideIcon, NoticeTone, Row,
    StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{AmountChoice, phase_pill, quote_remaining_label, support_summary_text, token_amount};

impl WorkspaceWindow {
    pub(in crate::spheres::cloud) fn render_openrouter_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let mut rows = vec![self.cloud_sw(
            "openrouter-zdr-switch",
            "Require Zero Data Retention",
            "Requests stop if no zero-retention provider is available. Plugins are disabled. \
             Turn off Safety Retention in your OpenRouter account.",
            ui.openrouter_require_zdr,
            |st, v| st.openrouter_require_zdr = v,
            cx,
        )];
        if self.settings_show_agent_tooltips(cx) {
            rows.push(Row::kv_sub(
                "Zero Data Retention request flags",
                "Sent when Require Zero Data Retention is on.",
                "provider.zdr=true · allow_fallbacks=false · plugins off",
                cx,
            ));
        }
        self.append_oauth_rows(&mut rows, panel, cx);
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

        // A previous request may have completed before a switch in another window.
        let tempo_bal = live_bal
            .and_then(|b| b.tempo.as_ref())
            .filter(|balance| snap.tempo_wallet_address.as_ref() == Some(&balance.address));
        let wallet_sub = match (&snap.tempo_wallet_address, tempo_bal) {
            (Some(addr), Some(tb)) => format!(
                "{} · OUSD {} · USDC.e {} (Tempo Chain 4217)",
                Format::middle_truncate(addr, 18),
                format_micro_usd(tb.ousd_micro_usd).trim_start_matches('$'),
                format_micro_usd(tb.usdce_micro_usd).trim_start_matches('$'),
            ),
            (Some(addr), None) => format!(
                "{} · OpenRouter account (OUSD / USDC.e on Tempo, chain 4217)",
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
                .children(self.wallet_actions("or-tempo", None, cx));
            setup_rows.push(Row::sub("Tempo Wallet", wallet_sub, wallet_actions, cx));
            if let Some(custody) = self.wallet_fields("or-tempo", cx) {
                setup_rows.push(custody);
            }
        } else {
            setup_rows.push(UiSurface::quiet(wallet_sub, cx).into_any_element());
            setup_rows.push(self.tempo_wallet_setup(cx));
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
                    "Buy {} credits · Fee {} · {countdown}",
                    format_micro_usd(offer.credit_micro_usd),
                    format_micro_usd(offer.fee_micro_usd),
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
                let payer = snap.tempo_wallet_address.clone();
                let quote_actions = UiSurface::row_wrap()
                    .gap_1()
                    .child(Btn::v_win(
                        "or-review-pay-btn",
                        Format::pick(ui.pay_busy, "Verifying…", "Review & Pay…"),
                        Btn::Primary,
                        net_disabled || expired || ui.pay_busy || payer.is_none(),
                        move |this, w, cx| {
                            let Some(payer) = payer.clone() else {
                                return;
                            };
                            this.open_openrouter_pay_confirm_dialog(
                                quote_for_dlg.clone(),
                                offer_for_dlg.clone(),
                                payer,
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
                setup_rows.push(
                    v_flex()
                        .gap_1()
                        .child(div().px_3().pt_2().child(super::quote_total(&offer)))
                        .child(Row::sub(summary, detail, quote_actions, cx))
                        .into_any_element(),
                );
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
