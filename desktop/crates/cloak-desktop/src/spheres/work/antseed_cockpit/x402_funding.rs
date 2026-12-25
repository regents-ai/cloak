//! Antseed decentralized x402 top-up bar, Base USDC EIP-681 QR card, and owner-confirmed
//! loopback Console card-checkout dialog for `Work -> Antseed -> Use`.

use super::*;
use crate::spheres::shared_integration::open_external_url_confirm_dialog;

pub(super) struct X402SlotCtx<'a> {
    pub(super) inp: &'a Entity<InputState>,
    pub(super) evm_wallets: &'a [(String, String)],
    pub(super) sel_wallet: Option<&'a str>,
    pub(super) disabled: bool,
    pub(super) busy: bool,
    pub(super) has_pending_topup: bool,
    pub(super) console_url: Option<&'a str>,
}

impl WorkWorkbenchView {
    pub(crate) fn load_antseed_wallet_async(&mut self, cx: &mut Cx) {
        let (svc, lk) = (self.service.clone(), self.session.read(cx).locked);
        self.spawn_slot(
            |c| &mut c.wallet_slot,
            (None, true, Some(lk)),
            move || svc.antseed_read_desktop_wallet_status(),
            |t, w, _| {
                if t.local.antseed_cockpit.selected_x402_wallet.is_none()
                    && let Some((kind, _)) = w.cloak_evm_wallets.first()
                {
                    t.local.antseed_cockpit.selected_x402_wallet = Some(kind.clone());
                }
                if w.deposit_qr_uri != t.local.antseed_cockpit.deposit_qr_uri_cached {
                    t.local.antseed_cockpit.deposit_qr_matrix = w
                        .deposit_qr_uri
                        .as_deref()
                        .and_then(|u| QrCard::encode(u.as_bytes()));
                    t.local.antseed_cockpit.deposit_qr_uri_cached = w.deposit_qr_uri.clone();
                }
                t.local.antseed_cockpit.wallet = LiveLoadState::Loaded(w);
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn run_antseed_owner_action(&mut self, req: AntseedActionRequest, cx: &mut Cx) {
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let refresh_wallet = matches!(
            req.action.as_str(),
            "gateway_start"
                | "gateway_stop"
                | "gateway_key_setup"
                | "x402_topup"
                | "x402_resume_pending"
        );
        let svc = self.service.clone();
        self.spawn_slot(
            |c| &mut c.action_slot,
            (None, true, Some(self.session.read(cx).locked)),
            move || svc.antseed_execute_owner_action(req),
            move |t, res, cx| {
                match res {
                    Ok(AntseedActionOutcome {
                        summary,
                        detail,
                        payout_code,
                        console_url,
                        ..
                    }) => {
                        let msg = detail
                            .filter(|d| !d.is_empty())
                            .map_or(summary.clone(), |d| format!("{summary} ({d})"));
                        if let Some(code) = payout_code {
                            t.local.antseed_cockpit.last_payout_code = Some(code);
                        }
                        if let Some(url) = console_url {
                            t.local.antseed_cockpit.last_console_url = Some(url);
                        }
                        t.local.antseed_cockpit.action_note = Some((true, msg));
                    }
                    Err(e) => t.local.antseed_cockpit.action_note = Some((false, e)),
                }
                let live = t.session.read(cx).clone();
                t.refresh_antseed_runtime_async(&live, true, false, cx);
                t.refresh_antseed_cockpit_async(&live, true, cx);
                if refresh_wallet {
                    t.load_antseed_wallet_async(cx);
                }
            },
            cx,
        );
        if self.local.antseed_cockpit.action_slot.busy {
            self.local.antseed_cockpit.action_note = None;
        }
        cx.notify();
    }

    pub(super) fn run_antseed_x402_topup(&mut self, preset_usd: Option<&str>, cx: &mut Cx) {
        let amt = preset_usd.map(str::to_owned).unwrap_or_else(|| {
            let v = read_inp(&self.local.antseed_cockpit.x402_amount_input, cx);
            if v.trim().is_empty() { "5".into() } else { v }
        });
        let expected_pay_to = self
            .local
            .antseed_cockpit
            .wallet
            .loaded()
            .and_then(|w| w.wallet_address.clone());
        let payer_wallet_kind = self.local.antseed_cockpit.selected_x402_wallet.clone();
        self.run_antseed_owner_action(
            AntseedActionRequest {
                action: "x402_topup".into(),
                amount_usdc: Some(amt),
                payout_wallet: expected_pay_to,
                payer_wallet_kind,
                ..Default::default()
            },
            cx,
        );
    }

    pub(super) fn open_antseed_console_dialog(&mut self, url: String, w: &mut Window, cx: &mut Cx) {
        open_external_url_confirm_dialog(
            &self.service,
            self.window_id.clone(),
            "antseed-console-card",
            url,
            w,
            cx,
        );
    }

    pub(super) fn render_x402_topup_slot(ctx: X402SlotCtx<'_>, cx: &mut Cx) -> AnyElement {
        let wallet_lbl = |k: &str| match k {
            "tempo" => "Boundless EVM",
            "surplus" => "Surplus EVM",
            "venice" => "Venice EVM",
            _ => "Cloak EVM",
        };
        let wallet_row = if ctx.evm_wallets.is_empty() {
            UiSurface::row_wrap()
                .child(UiSurface::quiet(
                    "Reuses your existing Cloak Base EVM wallet (Boundless / Surplus / Venice).",
                    cx,
                ))
                .child(Btn::of(
                    "antseed-open-private-funds",
                    "Set Up Cloak Wallet →",
                    Ghost,
                    false,
                    cx.listener(|t, _, w, cx| t.exec_ant_cmd(AntCmd::OpenPrivateFunds, w, cx)),
                ))
        } else {
            let chips = ctx.evm_wallets.iter().enumerate().map(|(ix, (k, addr))| {
                let active =
                    ctx.sel_wallet == Some(k.as_str()) || (ctx.sel_wallet.is_none() && ix == 0);
                let short = if addr.len() > 14 {
                    format!("{}…{}", &addr[..6], &addr[addr.len() - 4..])
                } else {
                    addr.clone()
                };
                let k_cl = k.clone();
                Btn::toggle(
                    SharedString::from(format!("antseed-x402-wallet-{k}")),
                    format!("{} · {short}", wallet_lbl(k)),
                    active,
                    cx.listener(move |t, _, w, cx| {
                        t.exec_ant_cmd(AntCmd::SelectX402Wallet(k_cl.clone()), w, cx)
                    }),
                )
            });
            UiSurface::row_wrap()
                .child(UiSurface::quiet("Pay from Cloak wallet:", cx))
                .children(chips)
        };
        let blocked = ctx.disabled || ctx.has_pending_topup || ctx.evm_wallets.is_empty();
        let presets = ["2", "5", "10", "25"].map(|usd| {
            Btn::of(
                SharedString::from(format!("antseed-x402-preset-{usd}")),
                format!("${usd}"),
                Ghost,
                blocked,
                cx.listener(move |t, _, _, cx| t.run_antseed_x402_topup(Some(usd), cx)),
            )
        });
        let pay_btn = Btn::of(
            "antseed-x402-topup-pay",
            pick(ctx.busy, "Settling…", "Top Up via x402…"),
            Primary,
            blocked,
            cx.listener(|t, _, _, cx| t.run_antseed_x402_topup(None, cx)),
        );
        let mut stack = v_flex()
            .gap_1p5()
            .child(wallet_row)
            .child(
                UiSurface::bar()
                    .gap_1p5()
                    .child(
                        Input::new(ctx.inp)
                            .id("antseed-x402-amount-input")
                            .w(px(190.)),
                    )
                    .children(presets)
                    .child(pay_btn),
            )
            .child(UiSurface::quiet(
                concat!(
                    "Settled by Antseed seller relayers (no facilitator or Antseed account). ",
                    "Top-ups only add credits, never raise spend limits, and retries charge once."
                ),
                cx,
            ));
        if let Some(url) = ctx.console_url {
            let open_u = url.to_owned();
            let copy_u = url.to_owned();
            stack = stack.child(
                UiSurface::row_wrap()
                    .child(UiSurface::quiet("Owner-only Console link ready:", cx))
                    .child(Btn::of(
                        "antseed-console-open-browser",
                        "Open Card Checkout in Browser…",
                        Primary,
                        ctx.disabled,
                        cx.listener(move |t, _, w, cx| {
                            t.open_antseed_console_dialog(open_u.clone(), w, cx)
                        }),
                    ))
                    .child(Btn::of(
                        "antseed-console-copy-link",
                        "Copy Console Link",
                        Ghost,
                        false,
                        cx.listener(move |t, _, w, cx| {
                            t.exec_ant_cmd(
                                AntCmd::CopyText("Antseed Console link", copy_u.clone()),
                                w,
                                cx,
                            )
                        }),
                    )),
            );
        }
        stack.into_any_element()
    }

    pub(super) fn render_base_usdc_qr_slot(
        qr_matrix: Option<std::sync::Arc<QrMatrix>>,
        qr_uri: Option<String>,
        buyer_addr: Option<&str>,
        cx: &mut Cx,
    ) -> AnyElement {
        let mut col = v_flex().gap_1p5();
        if let Some(m) = qr_matrix {
            let addr = buyer_addr.unwrap_or("check wallet");
            col = col
                .child(QrCard::render("antseed-base-usdc-qr", Some(m), 168.0, cx))
                .child(UiSurface::quiet(
                    format!(
                        concat!(
                            "USDC on Base (Chain 8453) · Buyer wallet: {} · ",
                            "First deposit ≥ $1 · Auto-sweeps via Antseed sellers ($0.05 fee, no ETH)."
                        ),
                        addr
                    ),
                    cx,
                ));
            if let Some(uri) = qr_uri {
                col = col.child(UiSurface::row_wrap().child(Btn::of(
                    "antseed-copy-eip681-uri",
                    "Copy Base USDC Payment URI",
                    Ghost,
                    false,
                    cx.listener(move |t, _, w, cx| {
                        t.exec_ant_cmd(
                            AntCmd::CopyText("Base USDC payment URI", uri.clone()),
                            w,
                            cx,
                        )
                    }),
                )));
            }
        } else {
            col = col.child(UiSurface::quiet(
                concat!(
                    "Click Check Wallet above to load your Antseed Base buyer address ",
                    "and generate its USDC-on-Base QR code."
                ),
                cx,
            ));
        }
        col.into_any_element()
    }
}
