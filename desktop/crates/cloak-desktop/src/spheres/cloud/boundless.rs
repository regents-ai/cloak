use super::schema::{CloudProviderKey, CloudTab};
use super::state::BoundlessMethod;
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use chrono::Utc;
use cloak_core::credentials::WalletSigningKey;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::{SpendReceipt, SpendReceiptStatus};
use cloak_core::vault::WalletKind;
use cloak_desktop_service::domains::door_gateway::{
    BoundlessModel, BoundlessReview, BoundlessReviewStep,
};
use cloak_ui_kit::{
    BrandLogo, Btn, LucideIcon, NoticeTone, banner, brand_logo, brand_logo_sized, btn,
    capped_input, col, grouped_rows, kv_sub, lucide_icon, middle_truncate, pick, quiet_value,
    regents_crown_mark, row_sub, row_wrap, section_heading_xs, v_ghost,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    dialog::DialogId,
    h_flex,
    input::{Input, InputState},
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

pub(crate) const BOUNDLESS_DOCS_URL: &str = "https://regents.sh/docs/cloak/cloud/boundless";
pub(crate) const BOUNDLESS_PLANS_URL: &str =
    "https://inference.boundless.network/plans?promo=CLOAK";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BoundlessTourTrack {
    #[default]
    BaseX402,
    TempoMpp,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum TaskBudgetChoice {
    #[default]
    Once,
    Preset(u64),
    Custom,
}

#[derive(Default)]
pub(crate) struct BoundlessUi {
    models: Vec<BoundlessModel>,
    catalog_error: Option<String>,
    loading: bool,
    reconciling: bool,
    reconcile_note: Option<String>,
    manual_tx_receipt: Option<Uuid>,
    manual_tx_input: Option<Entity<InputState>>,
    manual_tx_busy: bool,
    manual_tx_note: Option<String>,
    export_busy: bool,
    export_error: Option<String>,
    exported_wallet: Option<(String, WalletSigningKey)>,
    dialog: Option<(Uuid, DialogId)>,
    verifying: Option<Uuid>,
    review_error: Option<String>,
    details: bool,
    task_budget: TaskBudgetChoice,
    custom_cap_input: Option<Entity<InputState>>,
    tour_track: BoundlessTourTrack,
    tour_step: usize,
}

impl BoundlessUi {
    pub(crate) fn clear_sensitive(&mut self) {
        self.exported_wallet = None;
        self.export_error = None;
        self.export_busy = false;
        self.manual_tx_receipt = None;
        self.manual_tx_input = None;
        self.manual_tx_note = None;
        self.custom_cap_input = None;
        self.task_budget = TaskBudgetChoice::Once;
    }
}

fn method_button(method: BoundlessMethod, selected: bool, busy: bool, cx: &App) -> Button {
    let dark = cx.theme().is_dark();
    let is_base = method == BoundlessMethod::Base;
    let is_key = method == BoundlessMethod::ApiKey;
    let (label, hint, fill, border) = match method {
        BoundlessMethod::Base => (
            "Base",
            "Pay per request in USDC on Base",
            rgb(0x0000ff),
            rgb(if dark { 0x4684ff } else { 0x0000ff }),
        ),
        BoundlessMethod::Tempo => (
            "Tempo",
            "USDC.e deposit channel on Tempo",
            rgb(0xffffff),
            rgb(if dark { 0xd8d8d8 } else { 0x808080 }),
        ),
        BoundlessMethod::ApiKey => (
            "API Key",
            "Pay with your Boundless account API key",
            rgb(if dark { 0x262629 } else { 0x1c1c1e }),
            rgb(if dark { 0x6b7280 } else { 0x52525b }),
        ),
    };
    let light_ink = if selected { is_base || is_key } else { dark };
    let ink: Hsla = rgb(if light_ink { 0xffffff } else { 0x1c1c1e }).into();
    let background = if selected {
        fill.into()
    } else {
        cx.theme().transparent
    };
    let variant = ButtonCustomVariant::new(cx)
        .color(border.into())
        .foreground(ink)
        .hover(if selected {
            background
        } else {
            ink.opacity(0.08)
        })
        .active(if selected {
            background
        } else {
            ink.opacity(0.14)
        });
    let mark = match method {
        BoundlessMethod::Base => h_flex()
            .gap(px(5.))
            .text_color(ink)
            .child(brand_logo(BrandLogo::Base, 14., light_ink))
            .child(div().text_size(px(13.)).font_semibold().child(label))
            .into_any_element(),
        BoundlessMethod::Tempo => brand_logo_sized(BrandLogo::TempoWordmark, 54., 12., light_ink),
        BoundlessMethod::ApiKey => h_flex()
            .gap(px(5.))
            .text_color(ink)
            .child(lucide_icon(LucideIcon::KeyRound, 13.).text_color(ink))
            .child(div().text_size(px(13.)).font_semibold().child(label))
            .into_any_element(),
    };
    Button::new(method.route_id())
        .custom(variant)
        .w(px(96.))
        .h(px(32.))
        .px_0()
        .rounded(px(8.))
        .border(px(1.25))
        .border_color(border)
        .bg(background)
        .disabled(busy)
        .when(busy, |b| b.opacity(0.55))
        .accessibility_label(label)
        .toggled(selected)
        .tooltip(hint)
        .child(h_flex().gap(px(5.)).child(mark).when(selected, |row| {
            row.child(lucide_icon(LucideIcon::Check, 12.).text_color(ink))
        }))
}

fn method_info(cx: &App) -> Popover {
    Popover::new("boundless-methods")
        .trigger(
            Button::new("boundless-methods-info")
                .ghost()
                .small()
                .accessibility_label("About payment methods")
                .child(lucide_icon(LucideIcon::Info, 14.).text_color(cx.theme().muted_foreground)),
        )
        .content(|_, window, _| {
            let notes = [
                "Base · Pay per request in USDC\nSeparate refunds ≥ 0.0005 USDC",
                "Tempo · USDC.e deposit\nClose to reclaim unused funds",
                "API Key · Boundless account\nUses credits from your Boundless plan",
            ];
            v_flex()
                .w((window.viewport_size().width - px(64.)).min(px(280.)))
                .gap_1p5()
                .text_xs()
                .children(notes.map(|note| {
                    h_flex()
                        .items_start()
                        .gap_1p5()
                        .child("•")
                        .child(div().flex_1().child(note))
                }))
        })
}

fn usdc(amount: u64) -> String {
    format!(
        "{} USDC",
        cloak_core::format_micro_usd(amount).trim_start_matches('$')
    )
}

fn parse_usd_to_micros(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().trim_start_matches('$').trim();
    if trimmed.is_empty() {
        return None;
    }
    let val: f64 = trimmed.parse().ok()?;
    if !val.is_finite() || val <= 0.0 || val > 1000.0 {
        return None;
    }
    let micros = (val * 1_000_000.0).round() as u64;
    (1_000..=cloak_core::boundless::PROTOCOL_MAX_MICRO_USD)
        .contains(&micros)
        .then_some(micros)
}

fn format_countdown(expires: u64) -> String {
    let now = Utc::now().timestamp().max(0) as u64;
    let rem = expires.saturating_sub(now);
    format!("{}:{:02}", rem / 60, rem % 60)
}

fn tour_steps(track: BoundlessTourTrack) -> &'static [(&'static str, &'static str, &'static str)] {
    match track {
        BoundlessTourTrack::BaseX402 => &[
            (
                "Pay per request in Base USDC",
                "Each Boundless Base request quotes an upfront ceiling in USDC on Base. \
                 Unused budget of 0.0005 USDC or more is refunded back to your wallet automatically.",
                "Base",
            ),
            (
                "One shared self-custodial wallet",
                "Your Boundless wallet lives in Cloak's local encrypted vault. You can copy its \
                 address, bridge USDC in Private Funds, or export the private key after verifying it's you.",
                "Funds",
            ),
            (
                "Exact review before every spend",
                "Before any Base USDC leaves your wallet, Cloak opens a clear review modal showing \
                 the model, route (Tor or direct HTTPS), upfront ceiling, and estimated refund.",
                "Chat",
            ),
            (
                "1-hour budgets for Connected Apps",
                "Coding agents like Nanocode, Claude Code, or Codex can request a bounded 1-hour \
                 task budget (preset or custom USD cap) that you can stop in one click.",
                "Apps",
            ),
            (
                "Automatic & manual receipt recovery",
                "Cloak confirms debits and refunds on Base automatically. If a refund or debit \
                 ever stays pending, click Refresh or paste the BaseScan tx hash to reconcile.",
                "Base",
            ),
        ],
        BoundlessTourTrack::TempoMpp => &[
            (
                "Session deposit channel in USDC.e",
                "Tempo MPP uses a prepaid USDC.e deposit on Tempo (Chain 4217) so multiple turns \
                 settle smoothly from one channel without signing a new Base payment each turn.",
                "Tempo",
            ),
            (
                "Fund and bridge from Private Funds",
                "Move Base USDC or ETH into Tempo USDC.e from Private Funds or Cloud Overview, \
                 using the same self-custodial Boundless wallet.",
                "Funds",
            ),
            (
                "Optional Tor routing",
                "Toggle Route through Tor in Boundless settings. When Tor is on, providers can not \
                 see your IP address; when Tor is off, Cloak shows Direct HTTPS clearly.",
                "Tempo",
            ),
            (
                "Close channel anytime to reclaim",
                "Unused USDC.e in an open Tempo channel can be closed back to your wallet at any \
                 time. Check the full guide on regents.sh/docs for step-by-step details.",
                "Tempo",
            ),
        ],
    }
}

impl WorkspaceWindow {
    pub(super) fn boundless_header(&self, selected: BoundlessMethod, cx: &Context<Self>) -> Div {
        let busy = self.session.read(cx).locked
            || self.boundless_ui.verifying.is_some()
            || self.service.boundless_review().is_some();
        let button = |method| {
            method_button(method, method == selected, busy, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.update_cloud_ui(cx, |ui| ui.select_boundless_method(method));
                },
            ))
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(brand_logo(BrandLogo::Boundless, 24., cx.theme().is_dark()))
                    .child(div().text_lg().font_semibold().child("Boundless"))
                    .child(div().flex_1())
                    .child(
                        Button::new("boundless-header-tour")
                            .ghost()
                            .xsmall()
                            .label("Tour")
                            .tooltip("Interactive Base x402 & Tempo MPP walkthrough")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_boundless_tour_dialog(window, cx);
                            })),
                    )
                    .child(
                        Button::new("boundless-header-docs")
                            .ghost()
                            .xsmall()
                            .label("Docs")
                            .tooltip("Open regents.sh/docs/cloak/cloud/boundless")
                            .on_click(|_, _, cx| cx.open_url(BOUNDLESS_DOCS_URL)),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .flex_wrap()
                    .items_center()
                    .child(button(BoundlessMethod::Base))
                    .child(div().w(px(1.)).h(px(18.)).bg(cx.theme().border))
                    .child(button(BoundlessMethod::Tempo))
                    .child(div().w(px(1.)).h(px(18.)).bg(cx.theme().border))
                    .child(button(BoundlessMethod::ApiKey))
                    .child(div().flex_1())
                    .child(method_info(cx)),
            )
    }

    pub(super) fn render_boundless_plans_promo(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx);
        let offline_or_local =
            sess.offline_session_enforced || sess.security_profile == SecurityProfile::LocalOnly;
        let tor_on = sess.tor_available && self.cloud_state(cx).is_some_and(|st| st.token_tor);
        let badge = if offline_or_local {
            "Paused"
        } else if tor_on {
            "Tor On · 20% OFF"
        } else {
            "20% OFF"
        };
        let sub = if offline_or_local {
            "Unavailable while Offline or Local Only is active. Switch to All modes to open Boundless Plans."
        } else if tor_on {
            "Code CLOAK saves 20% on Boundless API plans. Opening in your browser goes direct (copy link for Tor Browser)."
        } else {
            "Save 20% on Boundless API key plans with promo code CLOAK (opens inference.boundless.network)."
        };
        grouped_rows(
            "boundless-plans-promo",
            [row_sub(
                "20% Discount on Boundless LLM Plans",
                sub,
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(quiet_value(badge, cx))
                    .child(btn(
                        "boundless-plans-open",
                        "View Offer…",
                        Btn::Ghost,
                        offline_or_local || sess.locked,
                        cx.listener(|this, _, window, cx| {
                            this.open_boundless_plans_modal(window, cx);
                        }),
                    )),
                cx,
            )],
            cx,
        )
        .into_any_element()
    }

    fn open_boundless_plans_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let tor_on = self.session.read(cx).tor_available
            && self.cloud_state(cx).is_some_and(|st| st.token_tor);
        let note = if tor_on {
            "Tor is enabled for Cloak API traffic, but your system browser opens links directly \
             and Boundless will see your IP address. Copy the link instead if you prefer Tor Browser."
        } else {
            "This opens https://inference.boundless.network/plans?promo=CLOAK in your default \
             browser over direct HTTPS. Promo code CLOAK applies 20% off eligible Boundless plans."
        };
        let _ = window.open_dialog(cx, move |dialog, window, cx| {
            dialog
                .centered()
                .width(px(460.).min(window.viewport_size().width - px(32.)))
                .title(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(brand_logo(BrandLogo::Boundless, 18., cx.theme().is_dark()))
                        .child("20% Off Boundless LLM Plans"),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .text_sm()
                        .child(note)
                        .child(quiet_value(BOUNDLESS_PLANS_URL, cx)),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            Button::new("boundless-plans-docs")
                                .ghost()
                                .small()
                                .label("Docs")
                                .on_click(|_, _, cx| cx.open_url(BOUNDLESS_DOCS_URL)),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("boundless-plans-copy")
                                .small()
                                .label("Copy Link")
                                .on_click(|_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        BOUNDLESS_PLANS_URL.into(),
                                    ));
                                }),
                        )
                        .child(
                            Button::new("boundless-plans-go")
                                .primary()
                                .small()
                                .label("Open in Browser")
                                .on_click(|_, window, cx| {
                                    cx.open_url(BOUNDLESS_PLANS_URL);
                                    window.close_dialog(cx);
                                }),
                        ),
                )
        });
    }

    pub(crate) fn open_boundless_tour_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let owner = cx.weak_entity();
        let _ = window.open_dialog(cx, move |dialog, window, cx| {
            let Some(owner) = owner.upgrade() else {
                return dialog;
            };
            let track = owner.read(cx).boundless_ui.tour_track;
            let steps = tour_steps(track);
            let step_idx = owner.read(cx).boundless_ui.tour_step.min(steps.len() - 1);
            let (title, body, jump_target) = steps[step_idx];
            let switch_base = owner.clone();
            let switch_tempo = owner.clone();
            let back_owner = owner.clone();
            let next_owner = owner.clone();
            let jump_owner = owner.clone();
            let jump_label = match jump_target {
                "Base" => "Open Boundless · Base",
                "Tempo" => "Open Boundless · Tempo",
                "Funds" => "Open Private Funds",
                "Apps" => "Open Connected Apps",
                _ => "Open Chat",
            };
            dialog
                .centered()
                .width(px(500.).min(window.viewport_size().width - px(32.)))
                .title(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(regents_crown_mark(16., cx.theme().primary))
                        .child("Boundless · Base x402 & Tempo MPP Tour"),
                )
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_2()
                                .child({
                                    let b = Button::new("tour-track-base")
                                        .xsmall()
                                        .label("Base x402 (5)")
                                        .on_click(move |_, _, cx| {
                                            switch_base.update(cx, |w, cx| {
                                                w.boundless_ui.tour_track =
                                                    BoundlessTourTrack::BaseX402;
                                                w.boundless_ui.tour_step = 0;
                                                cx.notify();
                                            });
                                        });
                                    if track == BoundlessTourTrack::BaseX402 {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    }
                                })
                                .child({
                                    let b = Button::new("tour-track-tempo")
                                        .xsmall()
                                        .label("Tempo MPP (4)")
                                        .on_click(move |_, _, cx| {
                                            switch_tempo.update(cx, |w, cx| {
                                                w.boundless_ui.tour_track =
                                                    BoundlessTourTrack::TempoMpp;
                                                w.boundless_ui.tour_step = 0;
                                                cx.notify();
                                            });
                                        });
                                    if track == BoundlessTourTrack::TempoMpp {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    }
                                })
                                .child(div().flex_1())
                                .child(quiet_value(
                                    format!("Step {} of {}", step_idx + 1, steps.len()),
                                    cx,
                                )),
                        )
                        .child(div().text_sm().font_semibold().child(title))
                        .child(div().text_sm().child(body))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("tour-jump-surface")
                                        .ghost()
                                        .xsmall()
                                        .label(jump_label)
                                        .on_click(move |_, window, cx| {
                                            window.close_dialog(cx);
                                            jump_owner.update(cx, |w, cx| match jump_target {
                                                "Base" => {
                                                    w.update_cloud_ui(cx, |ui| {
                                                        ui.select_boundless_method(
                                                            BoundlessMethod::Base,
                                                        );
                                                        ui.active_tab = CloudTab::Provider(
                                                            CloudProviderKey::Boundless,
                                                        );
                                                    });
                                                    let _ = w.navigate_destination(
                                                        Self::default_destination_for_sphere(
                                                            CloakSphere::Cloud,
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                                "Tempo" => {
                                                    w.update_cloud_ui(cx, |ui| {
                                                        ui.select_boundless_method(
                                                            BoundlessMethod::Tempo,
                                                        );
                                                        ui.active_tab = CloudTab::Provider(
                                                            CloudProviderKey::Boundless,
                                                        );
                                                    });
                                                    let _ = w.navigate_destination(
                                                        Self::default_destination_for_sphere(
                                                            CloakSphere::Cloud,
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                                "Funds" => {
                                                    let _ = w.navigate_destination(
                                                        Self::default_destination_for_sphere(
                                                            CloakSphere::PrivateFunds,
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                                "Apps" => {
                                                    let _ = w.navigate_destination(
                                                        Self::default_destination_for_sphere(
                                                            CloakSphere::Apps,
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                                _ => {
                                                    let _ = w.navigate_destination(
                                                        Self::default_destination_for_sphere(
                                                            CloakSphere::Chat,
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("tour-open-docs")
                                        .ghost()
                                        .xsmall()
                                        .label("Read Docs (regents.sh)")
                                        .on_click(|_, _, cx| cx.open_url(BOUNDLESS_DOCS_URL)),
                                ),
                        ),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            Button::new("tour-back")
                                .small()
                                .label("Back")
                                .disabled(step_idx == 0)
                                .on_click(move |_, _, cx| {
                                    back_owner.update(cx, |w, cx| {
                                        w.boundless_ui.tour_step =
                                            w.boundless_ui.tour_step.saturating_sub(1);
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(div().flex_1())
                        .child(if step_idx + 1 < steps.len() {
                            Button::new("tour-next")
                                .primary()
                                .small()
                                .label("Next")
                                .on_click(move |_, _, cx| {
                                    next_owner.update(cx, |w, cx| {
                                        w.boundless_ui.tour_step += 1;
                                        cx.notify();
                                    });
                                })
                        } else {
                            Button::new("tour-done")
                                .primary()
                                .small()
                                .label("Done")
                                .on_click(|_, window, cx| window.close_dialog(cx))
                        }),
                )
        });
    }

    pub(super) fn trigger_export_boundless_private_key(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boundless_ui.export_busy
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return;
        }
        self.boundless_ui.export_busy = true;
        self.boundless_ui.export_error = None;
        self.boundless_ui.exported_wallet = None;
        let stamp = self.session.read(cx).policy_epoch;
        let rx = self.service.export_boundless_wallet_private_key();
        let owner = cx.weak_entity();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Wallet export cancelled.".into()));
            let _ = this.update_in(cx, |w, window, cx| {
                w.boundless_ui.export_busy = false;
                let sess = w.session.read(cx);
                if sess.locked || sess.policy_epoch != stamp || w.is_any_break_ui_active(cx) {
                    w.boundless_ui.clear_sensitive();
                    cx.notify();
                    return;
                }
                match res {
                    Ok((addr, key)) => {
                        w.boundless_ui.exported_wallet = Some((addr, key));
                        w.open_exported_boundless_key_dialog(owner.clone(), window, cx);
                    }
                    Err(err) => w.boundless_ui.export_error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_exported_boundless_key_dialog(
        &mut self,
        owner: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let _ = window.open_dialog(cx, move |dialog, window, cx| {
            let Some(owner) = owner.upgrade() else {
                return dialog;
            };
            let close_owner = owner.clone();
            let copy_owner = owner.clone();
            let (addr, key_preview) = match owner.read(cx).boundless_ui.exported_wallet.as_ref() {
                Some((a, k)) => (a.clone(), k.as_str().to_owned()),
                None => ("Unavailable".into(), String::new()),
            };
            dialog
                .centered()
                .width(px(480.).min(window.viewport_size().width - px(32.)))
                .title("Boundless Wallet Private Key")
                .child(
                    v_flex()
                        .gap_2()
                        .child(banner(
                            NoticeTone::SecurityOrange,
                            "Keep this key offline and private",
                            "Anyone with this private key controls Base USDC and Tempo USDC.e in \
                             this wallet. Cloak clears it from memory when you close this dialog.",
                            cx,
                        ))
                        .child(kv_sub("Address", "Shared Base & Tempo wallet", addr, cx))
                        .child(
                            div()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .child(key_preview),
                        ),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(div().flex_1())
                        .child(
                            Button::new("boundless-copy-privkey")
                                .small()
                                .label("Copy Key")
                                .on_click(move |_, _, cx| {
                                    if let Some((_, k)) =
                                        copy_owner.read(cx).boundless_ui.exported_wallet.as_ref()
                                    {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            k.as_str().to_owned(),
                                        ));
                                    }
                                }),
                        )
                        .child(
                            Button::new("boundless-close-privkey")
                                .primary()
                                .small()
                                .label("Done & Clear")
                                .on_click(move |_, window, cx| {
                                    close_owner.update(cx, |w, cx| {
                                        w.boundless_ui.clear_sensitive();
                                        cx.notify();
                                    });
                                    window.close_dialog(cx);
                                }),
                        ),
                )
                .on_close(move |_, _, cx| {
                    owner.update(cx, |w, cx| {
                        w.boundless_ui.clear_sensitive();
                        cx.notify();
                    });
                })
        });
    }

    pub(crate) fn load_boundless_models(&mut self, cx: &mut Context<Self>) {
        if self.boundless_ui.loading
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return;
        }
        self.boundless_ui.loading = true;
        self.boundless_ui.catalog_error = None;
        let stamp = self.session.read(cx).policy_epoch;
        let rx = self.service.boundless_models_async();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Models unavailable.".into()));
            let _ = this.update(cx, |w, cx| {
                w.boundless_ui.loading = false;
                let session = w.session.read(cx);
                if session.policy_epoch != stamp || session.locked || w.is_any_break_ui_active(cx) {
                    w.boundless_ui.models.clear();
                } else {
                    match result {
                        Ok(models) if !models.is_empty() => w.boundless_ui.models = models,
                        Ok(_) => w.boundless_ui.catalog_error = Some("No models available.".into()),
                        Err(msg) => w.boundless_ui.catalog_error = Some(msg),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_reconcile_boundless(&mut self, cx: &mut Context<Self>) {
        if self.boundless_ui.reconciling
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return;
        }
        self.boundless_ui.reconciling = true;
        self.boundless_ui.reconcile_note = None;
        let stamp = self.session.read(cx).policy_epoch;
        let rx = self.service.reconcile_boundless_now();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Could not check Base receipts.".into()));
            let _ = this.update(cx, |w, cx| {
                w.boundless_ui.reconciling = false;
                let sess = w.session.read(cx);
                if sess.locked || sess.policy_epoch != stamp || w.is_any_break_ui_active(cx) {
                    return;
                }
                w.boundless_ui.reconcile_note = Some(match res {
                    Ok(0) => "Checked Base RPC — all receipts are up to date.".into(),
                    Ok(n) => format!("Updated {n} Base receipt(s) from on-chain confirmation."),
                    Err(e) => e,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_reconcile_boundless_tx(
        &mut self,
        receipt_id: Uuid,
        tx_hash: String,
        cx: &mut Context<Self>,
    ) {
        if self.boundless_ui.manual_tx_busy
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return;
        }
        let cleaned = tx_hash.trim().to_owned();
        if cleaned.is_empty() {
            self.boundless_ui.manual_tx_note =
                Some("Paste a 0x Base transaction hash first.".into());
            cx.notify();
            return;
        }
        self.boundless_ui.manual_tx_busy = true;
        self.boundless_ui.manual_tx_note = None;
        let stamp = self.session.read(cx).policy_epoch;
        let rx = self.service.reconcile_boundless_tx(receipt_id, cleaned);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Verification cancelled.".into()));
            let _ = this.update(cx, |w, cx| {
                w.boundless_ui.manual_tx_busy = false;
                let sess = w.session.read(cx);
                if sess.locked || sess.policy_epoch != stamp || w.is_any_break_ui_active(cx) {
                    return;
                }
                match res {
                    Ok(()) => {
                        w.boundless_ui.manual_tx_receipt = None;
                        w.boundless_ui.manual_tx_input = None;
                        w.boundless_ui.manual_tx_note =
                            Some("Verified Base transaction and updated receipt.".into());
                    }
                    Err(err) => w.boundless_ui.manual_tx_note = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn boundless_model_rows(
        &self,
        parent: Entity<Self>,
        allowed: bool,
        selected: Option<&str>,
        on_select: impl Fn(&str, &mut Window, &mut App) + Clone + 'static,
        cx: &App,
    ) -> AnyElement {
        let ui = &self.boundless_ui;
        let label = if ui.loading {
            "Loading…"
        } else if ui.models.is_empty() {
            "Show models"
        } else {
            "Refresh"
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Input / output per 1M tokens"),
                    )
                    .child(
                        Button::new("boundless-models")
                            .ghost()
                            .xsmall()
                            .label(label)
                            .disabled(!allowed || ui.loading)
                            .on_click(move |_, _, cx| {
                                parent.update(cx, |w, cx| w.load_boundless_models(cx))
                            }),
                    ),
            )
            .when_some(ui.catalog_error.clone(), |el, msg| {
                el.child(div().text_xs().child(msg))
            })
            .children(ui.models.iter().map(|m| {
                let chosen = selected == Some(m.id.as_str());
                let id = m.id.clone();
                let select = on_select.clone();
                let price = m
                    .pricing
                    .as_ref()
                    .map(|p| format!("${} / ${}", p.input, p.output))
                    .unwrap_or_else(|| "—".into());
                let button = Button::new(SharedString::from(format!("boundless-model-{id}")))
                    .small()
                    .w_full()
                    .disabled(!allowed)
                    .accessibility_label(id.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .justify_between()
                            .child(div().flex_1().min_w_0().truncate().child(id.clone()))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(price),
                            ),
                    )
                    .on_click(move |_, wind, cx| select(&id, wind, cx));
                if chosen {
                    button.outline()
                } else {
                    button.ghost()
                }
            }))
            .into_any_element()
    }

    pub(super) fn render_boundless_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let allowed = self.live_cloud_stamp(cx).is_some()
            && !self.is_any_break_ui_active(cx)
            && !self.service.has_external_readonly_host();
        let parent = cx.entity();
        let rows = self.boundless_model_rows(
            parent.clone(),
            allowed,
            None,
            move |id, window, cx| {
                parent.update(cx, |w, cx| {
                    if w.session.read(cx).locked || w.is_any_break_ui_active(cx) {
                        return;
                    }
                    w.saved_work.update(cx, |work, cx| work.sync(window, cx));
                    let snap = w.service.workspace_start_new_chat_for_route_with_id(
                        BoundlessMethod::Base.route_id(),
                        Some(id),
                        id,
                        None,
                    );
                    let _ = w.navigate_destination(
                        Self::default_destination_for_sphere(CloakSphere::Chat),
                        window,
                        cx,
                    );
                    w.bind_chat_thread(&snap.active_thread_id, window, cx);
                });
            },
            cx,
        );
        let history = if allowed {
            self.service.boundless_activity()
        } else {
            vec![]
        };
        let sessions = if allowed {
            self.service.boundless_task_sessions()
        } else {
            vec![]
        };
        let wallet_addr = self
            .cloud_state(cx)
            .and_then(|st| {
                st.vault_snapshot
                    .wallet_addresses
                    .get(WalletKind::Tempo.title())
            })
            .cloned();
        let ui = &self.boundless_ui;

        let wallet_section = grouped_rows(
            "boundless-base-wallet",
            [row_sub(
                "Boundless Base Wallet (USDC)",
                wallet_addr
                    .as_deref()
                    .map(|a| {
                        format!(
                            "Address {} · Shared across Base & Tempo",
                            middle_truncate(a, 20)
                        )
                    })
                    .unwrap_or_else(|| {
                        "Create or unlock a Boundless wallet to pay per request on Base.".into()
                    }),
                h_flex().gap_1().when_some(wallet_addr.clone(), |el, addr| {
                    el.child(btn(
                        "boundless-base-copy-addr",
                        "Copy Address",
                        Btn::Ghost,
                        !allowed,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                        },
                    ))
                    .child(btn(
                        "boundless-base-export-key",
                        pick(ui.export_busy, "Verifying…", "Export Private Key…"),
                        Btn::Ghost,
                        !allowed || ui.export_busy,
                        cx.listener(|this, _, window, cx| {
                            this.trigger_export_boundless_private_key(window, cx);
                        }),
                    ))
                }),
                cx,
            )],
            cx,
        );

        let needs_manual_id = ui.manual_tx_receipt.or_else(|| {
            history.iter().find_map(|r| {
                r.boundless
                    .as_ref()
                    .is_some_and(|p| p.needs_manual_tx && p.debit.is_none())
                    .then_some(r.id)
            })
        });

        let mut activity_rows: Vec<AnyElement> = vec![row_sub(
            "Recent Base Activity",
            ui.reconcile_note
                .clone()
                .unwrap_or_else(|| "Automatic confirmation via Base mainnet RPC failover.".into()),
            v_ghost(
                "boundless-activity-refresh",
                pick(ui.reconciling, "Checking…", "Refresh"),
                |this, cx| this.trigger_reconcile_boundless(cx),
                cx,
            )
            .disabled(!allowed || ui.reconciling),
            cx,
        )];
        for r in history.iter().take(6) {
            let rid = r.id;
            let show_paste = r.status == SpendReceiptStatus::Ambiguous
                || r.boundless
                    .as_ref()
                    .is_some_and(|p| p.needs_manual_tx || p.refund_pending());
            let row_el = h_flex()
                .w_full()
                .px_3()
                .py_1p5()
                .gap_2()
                .items_center()
                .justify_between()
                .child(div().flex_1().min_w_0().child(receipt_row(r, cx)))
                .when(show_paste && allowed, |el| {
                    el.child(btn(
                        format!("boundless-manual-tx-{rid}"),
                        "Paste tx hash",
                        Btn::Ghost,
                        ui.manual_tx_busy,
                        cx.listener(move |this, _, window, cx| {
                            this.boundless_ui.manual_tx_receipt = Some(rid);
                            let inp = this
                                .boundless_ui
                                .manual_tx_input
                                .get_or_insert_with(|| {
                                    cx.new(|cx| {
                                        capped_input(
                                            window,
                                            cx,
                                            "Paste BaseScan 0x transaction hash…",
                                            96,
                                        )
                                    })
                                })
                                .clone();
                            window.focus(&inp.focus_handle(cx), cx);
                            cx.notify();
                        }),
                    ))
                });
            activity_rows.push(row_el.into_any_element());
        }
        if let Some(target_id) = needs_manual_id.filter(|_| allowed) {
            let inp_opt = ui.manual_tx_input.clone();
            let manual_box = v_flex()
                .px_3()
                .py_2()
                .gap_1p5()
                .child(quiet_value(
                    "Paste the BaseScan transaction hash (0x…) to confirm this receipt directly.",
                    cx,
                ))
                .when_some(inp_opt.clone(), |el, inp| {
                    let submit_inp = inp.clone();
                    el.child(
                        h_flex()
                            .gap_2()
                            .child(
                                div().flex_1().child(
                                    Input::new(&inp).id("boundless-manual-tx-input").w_full(),
                                ),
                            )
                            .child(btn(
                                "boundless-manual-tx-verify",
                                pick(ui.manual_tx_busy, "Verifying…", "Verify tx"),
                                Btn::Primary,
                                ui.manual_tx_busy,
                                cx.listener(move |this, _, _, cx| {
                                    let hash = submit_inp.read(cx).value().to_string();
                                    this.trigger_reconcile_boundless_tx(target_id, hash, cx);
                                }),
                            )),
                    )
                })
                .when(inp_opt.is_none(), |el| {
                    el.child(btn(
                        "boundless-manual-tx-open",
                        "Enter BaseScan tx hash…",
                        Btn::Ghost,
                        ui.manual_tx_busy,
                        cx.listener(move |this, _, window, cx| {
                            this.boundless_ui.manual_tx_receipt = Some(target_id);
                            let inp = cx.new(|cx| {
                                capped_input(window, cx, "Paste BaseScan 0x transaction hash…", 96)
                            });
                            window.focus(&inp.focus_handle(cx), cx);
                            this.boundless_ui.manual_tx_input = Some(inp);
                            cx.notify();
                        }),
                    ))
                })
                .when_some(ui.manual_tx_note.clone(), |el, note| {
                    el.child(quiet_value(note, cx))
                });
            activity_rows.push(manual_box.into_any_element());
        }

        v_flex()
            .id("boundless-base")
            .w_full()
            .gap_3()
            .child(wallet_section)
            .when_some(ui.export_error.clone(), |el, err| {
                el.child(banner(NoticeTone::ErrorRed, "Wallet export", err, cx))
            })
            .when(!sessions.is_empty(), |el| {
                let s_rows = sessions.into_iter().map(|s| {
                    let rem_min = ((s.expires_at_unix - Utc::now().timestamp()).max(0) + 59) / 60;
                    let app_id = s.app_id;
                    row_sub(
                        format!("{} · 1-hour Base budget", s.app_name),
                        format!(
                            "{} / {} spent · {} · ~{}m left",
                            usdc(s.spent_micro_usd),
                            usdc(s.cap_micro_usd),
                            middle_truncate(&s.model, 28),
                            rem_min
                        ),
                        btn(
                            format!("boundless-stop-session-{app_id}"),
                            "Stop",
                            Btn::Danger,
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.service.revoke_boundless_task_session(app_id);
                                cx.notify();
                            }),
                        ),
                        cx,
                    )
                });
                el.child(grouped_rows("boundless-task-sessions", s_rows, cx))
            })
            .child(grouped_rows("boundless-activity-card", activity_rows, cx))
            .child(self.render_boundless_plans_promo(cx))
            .child(rows)
            .into_any_element()
    }

    pub(super) fn render_boundless_tempo_extras(&self, cx: &mut Context<Self>) -> AnyElement {
        let allowed = self.live_cloud_stamp(cx).is_some()
            && !self.is_any_break_ui_active(cx)
            && !self.service.has_external_readonly_host();
        let has_wallet = self.cloud_state(cx).is_some_and(|st| {
            st.vault_snapshot
                .wallet_addresses
                .contains_key(WalletKind::Tempo.title())
        });
        let ui = &self.boundless_ui;
        col()
            .gap_3()
            .child(grouped_rows(
                "boundless-tempo-actions",
                [row_sub(
                    "Tempo MPP Channel (Chain 4217 · USDC.e)",
                    "Accountless pay-per-prompt from a Tempo USDC.e deposit; close anytime to reclaim unused funds.",
                    row_wrap()
                        .gap_1()
                        .child(btn(
                            "boundless-tempo-refresh",
                            pick(ui.loading, "Refreshing…", "Refresh"),
                            Btn::Ghost,
                            !allowed || ui.loading,
                            cx.listener(|this, _, _, cx| {
                                this.trigger_cloud_vault_scan(true, cx);
                                this.load_boundless_models(cx);
                            }),
                        ))
                        .when(has_wallet, |el| {
                            el.child(btn(
                                "boundless-tempo-export-key",
                                pick(ui.export_busy, "Verifying…", "Export Private Key…"),
                                Btn::Ghost,
                                !allowed || ui.export_busy,
                                cx.listener(|this, _, window, cx| {
                                    this.trigger_export_boundless_private_key(window, cx);
                                }),
                            ))
                        })
                        .child(btn(
                            "boundless-tempo-tour",
                            "Tour",
                            Btn::Ghost,
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.boundless_ui.tour_track = BoundlessTourTrack::TempoMpp;
                                this.boundless_ui.tour_step = 0;
                                this.open_boundless_tour_dialog(window, cx);
                            }),
                        )),
                    cx,
                )],
                cx,
            ))
            .when_some(ui.export_error.clone(), |el, err| {
                el.child(banner(NoticeTone::ErrorRed, "Wallet export", err, cx))
            })
            .child(self.render_boundless_plans_promo(cx))
            .into_any_element()
    }

    pub(super) fn render_boundless_api_key_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let allowed = self.live_cloud_stamp(cx).is_some()
            && !self.is_any_break_ui_active(cx)
            && !self.service.has_external_readonly_host();
        let parent = cx.entity();
        let rows = self.boundless_model_rows(
            parent.clone(),
            allowed,
            None,
            move |id, window, cx| {
                parent.update(cx, |w, cx| {
                    if w.session.read(cx).locked || w.is_any_break_ui_active(cx) {
                        return;
                    }
                    w.saved_work.update(cx, |work, cx| work.sync(window, cx));
                    let snap = w.service.workspace_start_new_chat_for_route_with_id(
                        BoundlessMethod::ApiKey.route_id(),
                        Some(id),
                        id,
                        None,
                    );
                    let _ = w.navigate_destination(
                        Self::default_destination_for_sphere(CloakSphere::Chat),
                        window,
                        cx,
                    );
                    w.bind_chat_thread(&snap.active_thread_id, window, cx);
                });
            },
            cx,
        );
        v_flex()
            .id("boundless-api-key")
            .w_full()
            .gap_3()
            .child(self.render_boundless_plans_promo(cx))
            .child(rows)
            .into_any_element()
    }

    pub(crate) fn sync_boundless_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locked = self.session.read(cx).locked;
        if locked {
            self.boundless_ui.clear_sensitive();
        }
        let current = if locked || self.is_any_break_ui_active(cx) {
            None
        } else {
            self.service.boundless_review()
        };
        if let Some((id, dialog)) = self.boundless_ui.dialog {
            if current.as_ref().is_some_and(|v| v.id == id) {
                return;
            }
            self.boundless_ui.dialog = None;
            self.boundless_ui.verifying = None;
            self.boundless_ui.review_error = None;
            self.boundless_ui.details = false;
            self.boundless_ui.task_budget = TaskBudgetChoice::Once;
            self.boundless_ui.custom_cap_input = None;
            window.close_dialog_by_id(dialog, cx);
        }
        if let Some(view) = current
            && window.is_window_active()
            && !window.has_active_dialog(cx)
        {
            let id = view.id;
            let owner = cx.weak_entity();
            let dialog = window.open_dialog(cx, move |dialog, window, cx| {
                let Some(owner) = owner.upgrade() else {
                    return dialog;
                };
                let this = owner.read(cx);
                let ui = &this.boundless_ui;
                let close = owner.clone();
                let pay = owner.clone();
                let toggle = owner.clone();
                let view_chat = owner.clone();
                let budget_owner = owner.clone();
                let busy = ui.verifying == Some(id);
                let details = ui.details;
                let budget_choice = ui.task_budget;
                let custom_inp = ui.custom_cap_input.clone();
                let is_app_pay =
                    view.app_name.is_some() && matches!(view.step, BoundlessReviewStep::Pay { .. });
                let chosen_cap: Option<u64> = if !is_app_pay {
                    None
                } else {
                    match budget_choice {
                        TaskBudgetChoice::Once => None,
                        TaskBudgetChoice::Preset(micros) => Some(micros),
                        TaskBudgetChoice::Custom => custom_inp
                            .as_ref()
                            .and_then(|e| parse_usd_to_micros(&e.read(cx).value())),
                    }
                };
                let custom_invalid =
                    is_app_pay && budget_choice == TaskBudgetChoice::Custom && chosen_cap.is_none();
                let (action, summary) = labels(&view, chosen_cap);
                let countdown = match view.step {
                    BoundlessReviewStep::Pay { expires, .. } => {
                        Some(format!("Quote valid {}", format_countdown(expires)))
                    }
                    BoundlessReviewStep::SendForQuote => None,
                };
                let net_line = if view.via_tor {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Network: Tor · Provider can not see your IP address")
                } else {
                    div()
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child("Network: Direct HTTPS · Provider can see your IP address")
                };
                let body = v_flex()
                    .id("boundless-messages")
                    .w_full()
                    .gap_3()
                    .max_h((window.viewport_size().height * 0.52).min(px(390.)))
                    .overflow_y_scroll()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .flex_wrap()
                            .child(net_line)
                            .when_some(countdown, |el, cd| el.child(quiet_value(cd, cx))),
                    )
                    .children(view.messages.iter().map(|(role, text)| {
                        v_flex()
                            .w_full()
                            .gap_1()
                            .when(view.messages.len() > 1 || role != "user", |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(role.clone()),
                                )
                            })
                            .child(div().text_sm().child(text.clone()))
                    }))
                    .when_some(summary, |el, text| {
                        el.child(div().text_sm().font_semibold().child(text))
                    })
                    .when(is_app_pay, |el| {
                        let presets: &[(TaskBudgetChoice, &str)] = &[
                            (TaskBudgetChoice::Once, "This request only"),
                            (TaskBudgetChoice::Preset(500_000), "$0.50 / 1h"),
                            (TaskBudgetChoice::Preset(1_000_000), "$1.00 / 1h"),
                            (TaskBudgetChoice::Preset(5_000_000), "$5.00 / 1h"),
                            (TaskBudgetChoice::Custom, "Custom 1h"),
                        ];
                        el.child(
                            v_flex()
                                .gap_1p5()
                                .child(section_heading_xs("Connected App spending approval"))
                                .child(row_wrap().gap_1().children(presets.iter().copied().map(
                                    |(choice, lbl)| {
                                        let bo = budget_owner.clone();
                                        let b = Button::new(format!("boundless-cap-{lbl}"))
                                            .xsmall()
                                            .label(lbl)
                                            .on_click(move |_, window, cx| {
                                                bo.update(cx, |w, cx| {
                                                    w.boundless_ui.task_budget = choice;
                                                    if choice == TaskBudgetChoice::Custom
                                                        && w.boundless_ui.custom_cap_input.is_none()
                                                    {
                                                        let inp = cx.new(|cx| {
                                                            capped_input(
                                                                window,
                                                                cx,
                                                                "Custom 1-hour USD cap (e.g. 2.50)",
                                                                16,
                                                            )
                                                        });
                                                        window.focus(&inp.focus_handle(cx), cx);
                                                        w.boundless_ui.custom_cap_input = Some(inp);
                                                    }
                                                    cx.notify();
                                                });
                                            });
                                        if budget_choice == choice {
                                            b.primary()
                                        } else {
                                            b.ghost()
                                        }
                                    },
                                )))
                                .when(budget_choice == TaskBudgetChoice::Custom, |inner| {
                                    inner.when_some(custom_inp.clone(), |c, inp| {
                                        c.child(
                                            Input::new(&inp)
                                                .id("boundless-custom-cap-input")
                                                .w_full(),
                                        )
                                    })
                                }),
                        )
                    })
                    .when(details, |el| el.child(review_details(&view, cx)))
                    .when_some(ui.review_error.clone(), |el, e| {
                        el.child(div().text_xs().text_color(cx.theme().danger).child(e))
                    });
                dialog
                    .centered()
                    .overlay_closable(false)
                    .close_button(false)
                    .width(px(504.).min(window.viewport_size().width - px(32.)))
                    .title(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .flex_wrap()
                                    .child(regents_crown_mark(18., cx.theme().primary))
                                    .child(div().font_semibold().child("Cloak"))
                                    .child("·")
                                    .child(brand_logo(
                                        BrandLogo::Boundless,
                                        18.,
                                        cx.theme().is_dark(),
                                    ))
                                    .child("Boundless · Base USDC")
                                    .when_some(view.app_name.clone(), |el, name| {
                                        el.child(format!("· {name}"))
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(view.model.clone()),
                            ),
                    )
                    .child(body)
                    .footer(
                        h_flex()
                            .gap_2()
                            .w_full()
                            .flex_wrap()
                            .child(
                                Button::new("boundless-details")
                                    .ghost()
                                    .small()
                                    .label(if details { "Less" } else { "Details" })
                                    .on_click(move |_, _, cx| {
                                        toggle.update(cx, |w, cx| {
                                            w.boundless_ui.details = !details;
                                            cx.notify();
                                        })
                                    }),
                            )
                            .when(view.app_name.is_none(), |el| {
                                el.child(
                                    Button::new("boundless-view-chat")
                                        .ghost()
                                        .small()
                                        .label("View chat")
                                        .tooltip(
                                            "Switch to Chat while keeping this payment prompt open",
                                        )
                                        .on_click(move |_, window, cx| {
                                            view_chat.update(cx, |w, cx| {
                                                let _ = w.navigate_destination(
                                                    Self::default_destination_for_sphere(
                                                        CloakSphere::Chat,
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                            })
                            .child(div().flex_1())
                            .child(Button::new("boundless-cancel").label("Cancel").on_click(
                                move |_, _, cx| {
                                    close.update(cx, |w, cx| w.reply_boundless(id, false, None, cx))
                                },
                            ))
                            .child(
                                Button::new("boundless-confirm")
                                    .primary()
                                    .label(if busy {
                                        "Verifying…".to_string()
                                    } else {
                                        action
                                    })
                                    .disabled(busy || custom_invalid)
                                    .on_click(move |_, _, cx| {
                                        pay.update(cx, |w, cx| {
                                            w.reply_boundless(id, true, chosen_cap, cx)
                                        })
                                    }),
                            ),
                    )
                    .on_close(move |_, _, cx| {
                        owner.update(cx, |w, cx| {
                            if w.boundless_ui
                                .dialog
                                .is_some_and(|(active, _)| active == id)
                            {
                                w.reply_boundless(id, false, None, cx);
                            }
                        })
                    })
            });
            self.boundless_ui.dialog = Some((id, dialog));
        }
    }

    fn reply_boundless(
        &mut self,
        id: Uuid,
        approve: bool,
        task_cap_micro_usd: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if approve && self.boundless_ui.verifying.is_some() {
            return;
        }
        self.boundless_ui.verifying = Some(id);
        self.boundless_ui.review_error = None;
        let rx = self
            .service
            .answer_boundless_with_cap(id, approve, task_cap_micro_usd);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |w, cx| {
                if w.boundless_ui.verifying == Some(id) {
                    w.boundless_ui.verifying = None;
                    w.boundless_ui.review_error = result.ok().and_then(Result::err);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn labels(review: &BoundlessReview, task_cap_micro_usd: Option<u64>) -> (String, Option<String>) {
    match review.step {
        BoundlessReviewStep::SendForQuote => ("Send for quote".into(), None),
        BoundlessReviewStep::Pay {
            upfront, estimate, ..
        } => {
            let text = match estimate {
                Some(cost) if cost < upfront => format!(
                    "Est. cost {} · Est. refund {}",
                    usdc(cost),
                    usdc(upfront - cost)
                ),
                Some(cost) => format!("Est. cost {}", usdc(cost)),
                None => format!("Cost 0.001 – {}", usdc(upfront)),
            };
            let action = match task_cap_micro_usd {
                Some(cap) => format!("Approve up to {} / 1h", usdc(cap)),
                None => format!("Pay {} upfront", usdc(upfront)),
            };
            (action, Some(text))
        }
    }
}

fn review_details(view: &BoundlessReview, cx: &App) -> impl IntoElement {
    let connection = if view.via_tor { "Tor" } else { "Direct HTTPS" };
    v_flex()
        .w_full()
        .text_xs()
        .gap_1()
        .text_color(cx.theme().muted_foreground)
        .child(format!("api.inference.boundless.network · {connection}"))
        .child(format!("From {}", view.payer))
        .when_some(
            match &view.step {
                BoundlessReviewStep::Pay { recipient, .. } => Some(recipient.clone()),
                _ => None,
            },
            |el, to| {
                el.child(format!("To {to}"))
                    .child("Estimate assumes up to 250 reply tokens. Refunds start at 0.0005 USDC.")
            },
        )
}

fn receipt_row(receipt: &SpendReceipt, cx: &App) -> AnyElement {
    let Some(p) = &receipt.boundless else {
        return div().into_any_element();
    };
    let paid = receipt.authorized_max_micro_usd;
    let status = match receipt.status {
        SpendReceiptStatus::Settled => match p.net_cost(paid) {
            Some(net) if net < paid => format!("{} · {} refunded", usdc(net), usdc(paid - net)),
            Some(net) => usdc(net),
            None if p.refund_pending() => format!("{} · Refund pending", usdc(paid)),
            None => format!("{} upfront · Final cost unknown", usdc(paid)),
        },
        SpendReceiptStatus::Failed | SpendReceiptStatus::Released => "No payment".into(),
        _ if p.needs_manual_tx && p.debit.is_none() => {
            format!("{} · Paste BaseScan tx hash", usdc(paid))
        }
        _ => format!("{} · Confirming payment", usdc(paid)),
    };
    h_flex()
        .gap_2()
        .flex_wrap()
        .justify_between()
        .text_xs()
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(middle_truncate(&p.model, 36)),
        )
        .child(status)
        .into_any_element()
}
