//! Unified Add Funds card (`Cloak x402 | Base USDC QR | Card`), live Base USDC wallet
//! balances, 1-click Gateway enable, 4-stage deposit stepper, and dev `/break-ui` fixtures.

use super::*;
use crate::spheres::shared_integration::{open_external_url_confirm_dialog, qr_detail_row};
use cloak_core::antseed_x402::{
    ANTSEED_X402_EXPIRY_GRACE_SECS, ANTSEED_X402_SWEEP_FEE_MICRO_USD, AntseedDepositWatchSnapshot,
    AntseedPendingTopupSummary, build_antseed_deposit_qr_uri, parse_antseed_topup_usd,
};
use cloak_core::x402_exact::{
    CloakEvmWalletOption, format_usdc_micro_usd_display, parse_usdc_decimal_bounded, unix_now_secs,
};
use gpui_kit::component::button::Button;

const QR_MIN_MICRO_USD: u64 = 1_000_000;
const QR_MAX_MICRO_USD: u64 = 100_000_000_000;

#[derive(Default)]
pub(super) struct UsePreviewBundle {
    pub(super) runtime: Option<AntseedRuntimeStatus>,
    pub(super) wallet: Option<AntseedDesktopWalletSnapshot>,
    pub(super) try_ask: Option<AntseedTryAskOutcome>,
    pub(super) console_url: Option<String>,
    pub(super) tx_url: Option<String>,
}

pub(super) fn preview_use_bundle(mode: BreakUiMode) -> UsePreviewBundle {
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    {
        let tag = match mode {
            BreakUiMode::Normal => 0,
            BreakUiMode::Empty => 1,
            BreakUiMode::One => 2,
            _ => 3,
        };
        let Some(f) = cloak_core::antseed_x402::build_antseed_use_preview_fixture(tag) else {
            return UsePreviewBundle::default();
        };
        let on = if f.empty_mode { "off" } else { "on" };
        let runtime = AntseedRuntimeStatus {
            cli: f.cli,
            verifier: f.verifier,
            buyer_state: on.into(),
            buyer_owned: false,
            buyer_require_verifier: !f.empty_mode,
            seller_state: "off".into(),
            seller_owned: false,
            gateway_state: on.into(),
            gateway_owned: !f.empty_mode,
            gateway_key_configured: !f.empty_mode,
            gateway_key_hint: (!f.empty_mode).then(|| "antseed_••••9f2a".into()),
            pending_x402_topup: f.pending_x402_topup.clone(),
            cloak_evm_wallets: f.cloak_evm_wallets.clone(),
            colony: cloak_desktop_service::ColonyRuntimeSnapshot::default(),
            colony_worker_ready: !f.empty_mode,
            last_error: None,
            recent_logs: Vec::new(),
        };
        let wallet = AntseedDesktopWalletSnapshot {
            cli_ready: !f.empty_mode,
            wallet_address: f.wallet_address,
            usdc_balance: f.usdc_balance,
            deposits_available: f.deposits_available,
            deposits_reserved: f.deposits_reserved,
            eth_gas_balance: (!f.empty_mode).then(|| "0.00".into()),
            deposit_summary: f.deposit_summary,
            deposit_qr_uri: f.deposit_qr_uri,
            gateway: f.gateway,
            cloak_evm_wallets: f.cloak_evm_wallets,
            pending_x402_topup: f.pending_x402_topup,
            deposit_watch: f.deposit_watch,
            ants_summary: f.ants_summary,
            error: None,
        };
        UsePreviewBundle {
            runtime: Some(runtime),
            wallet: Some(wallet),
            try_ask: f.try_ask,
            console_url: f.console_url,
            tx_url: f.tx_url,
        }
    }
    #[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
    {
        let _ = mode;
        UsePreviewBundle::default()
    }
}

pub(super) struct X402SlotSnapshot {
    pub(super) method: u8,
    pub(super) gw_live: bool,
    pub(super) gw_key_ok: bool,
    pub(super) topup_enabled: Option<bool>,
    pub(super) evm_wallets: Vec<CloakEvmWalletOption>,
    pub(super) sel_wallet: Option<String>,
    pub(super) pending: Option<AntseedPendingTopupSummary>,
    pub(super) watch: Option<AntseedDepositWatchSnapshot>,
    pub(super) buyer_addr: Option<String>,
    pub(super) qr_matrix: Option<Arc<QrMatrix>>,
    pub(super) qr_uri: Option<String>,
    pub(super) console_url: Option<String>,
    pub(super) tx_url: Option<String>,
    pub(super) disabled: bool,
    pub(super) busy: bool,
    pub(super) locked: bool,
}

impl X402SlotSnapshot {
    pub(super) fn build(
        ck: &AntseedCockpitState,
        rt: Option<&AntseedRuntimeStatus>,
        w: Option<&AntseedDesktopWalletSnapshot>,
        watch: Option<&AntseedDepositWatchSnapshot>,
        preview: &UsePreviewBundle,
        (disabled, busy, locked): (bool, bool, bool),
    ) -> Self {
        let g = w.and_then(|x| x.gateway.as_ref());
        let evm_wallets = w
            .map(|x| x.cloak_evm_wallets.clone())
            .or_else(|| rt.map(|r| r.cloak_evm_wallets.clone()))
            .unwrap_or_default();
        let (qr_uri, qr_matrix) = if preview.wallet.is_some() {
            let u = w.and_then(|x| x.deposit_qr_uri.clone());
            let m = u.as_deref().and_then(|s| QrCard::encode(s.as_bytes()));
            (u, m)
        } else {
            (
                ck.deposit_qr_uri_cached.clone(),
                ck.deposit_qr_matrix.clone(),
            )
        };
        Self {
            method: ck.funding_method,
            gw_live: rt.is_some_and(|r| r.gateway_owned) || g.is_some_and(|p| p.reachable),
            gw_key_ok: rt.is_some_and(|r| r.gateway_key_configured)
                || g.is_some_and(|p| p.key_configured),
            topup_enabled: g.and_then(|p| p.topup_enabled),
            evm_wallets,
            sel_wallet: w.and(ck.selected_x402_wallet.clone()),
            pending: w
                .and_then(|x| x.pending_x402_topup.clone())
                .or_else(|| rt.and_then(|r| r.pending_x402_topup.clone())),
            watch: watch.cloned(),
            buyer_addr: w.and_then(|x| x.wallet_address.clone()),
            qr_matrix,
            qr_uri,
            console_url: preview
                .console_url
                .clone()
                .or_else(|| ck.last_console_url.clone()),
            tx_url: preview
                .tx_url
                .clone()
                .or_else(|| watch.and_then(|x| x.basescan_tx_url.clone()))
                .or_else(|| ck.last_x402_tx_url.clone()),
            disabled,
            busy,
            locked,
        }
    }
}

fn stage_states(stage: u8, l: [&'static str; 4]) -> [(&'static str, u8); 4] {
    let st = |done, act| {
        if stage >= done {
            2
        } else if stage == act {
            1
        } else {
            0
        }
    };
    [
        (l[0], u8::from(stage >= 1) * 2),
        (l[1], st(3, 2)),
        (l[2], st(4, 3)),
        (l[3], u8::from(stage >= 4) * 2),
    ]
}

fn cmd_btn(
    id: impl Into<ElementId>,
    lbl: impl Into<SharedString>,
    kind: Btn,
    dis: bool,
    cmd: AntCmd,
    cx: &Cx,
) -> Button {
    Btn::of(
        id,
        lbl,
        kind,
        dis,
        cx.listener(move |t, _, w, cx| t.exec_ant_cmd(cmd.clone(), w, cx)),
    )
}

fn ext_btn(
    (id, lbl, kind): (impl Into<ElementId>, impl Into<SharedString>, Btn),
    (prefix, url, clear_console): (&'static str, String, bool),
    dis: bool,
    cx: &Cx,
) -> Button {
    Btn::of(
        id,
        lbl,
        kind,
        dis,
        cx.listener(move |t, _, w, cx| {
            t.open_antseed_external_url(prefix, url.clone(), clear_console, w, cx)
        }),
    )
}

impl WorkWorkbenchView {
    pub(crate) fn sync_antseed_dynamic_qr(&mut self, cx: &App) {
        let Some(addr) = self
            .local
            .antseed_cockpit
            .wallet
            .loaded()
            .and_then(|w| w.wallet_address.clone())
        else {
            return;
        };
        let raw = read_inp(&self.local.antseed_cockpit.x402_amount_input, cx);
        let amt = parse_usdc_decimal_bounded(&raw, QR_MIN_MICRO_USD, QR_MAX_MICRO_USD, "QR")
            .ok()
            .map(|(m, _)| m);
        let next = build_antseed_deposit_qr_uri(&addr, amt).ok();
        if next != self.local.antseed_cockpit.deposit_qr_uri_cached {
            self.local.antseed_cockpit.deposit_qr_matrix =
                next.as_deref().and_then(|u| QrCard::encode(u.as_bytes()));
            self.local.antseed_cockpit.deposit_qr_uri_cached = next;
        }
    }

    pub(crate) fn set_antseed_funding_method(&mut self, method: u8, cx: &mut Cx) {
        self.local.antseed_cockpit.funding_method = method.min(2);
        if method != 2 {
            self.local.antseed_cockpit.last_console_url = None;
        }
        if self.local.antseed_cockpit.wallet.loaded().is_none()
            && !self.local.antseed_cockpit.wallet_slot.is_active()
        {
            self.load_antseed_wallet_async(cx);
        } else if method == 1 {
            self.sync_antseed_dynamic_qr(cx);
        }
        let has_pend = self
            .local
            .antseed_cockpit
            .wallet
            .loaded()
            .is_some_and(|w| w.pending_x402_topup.is_some());
        if method == 1 {
            self.start_antseed_deposit_watch(cx);
        } else if !has_pend {
            self.stop_antseed_deposit_watch(cx);
        }
        cx.notify();
    }

    pub(crate) fn stop_antseed_deposit_watch(&mut self, cx: &App) {
        let was_active = self.local.antseed_cockpit.deposit_watch_slot.is_active();
        self.local.antseed_cockpit.deposit_watch_slot.cancel();
        if was_active && !self.session.read(cx).locked {
            let svc = self.service.clone();
            std::mem::drop(
                svc.runtime_bridge()
                    .handle()
                    .spawn_blocking(move || svc.antseed_poll_deposit_watch(Some(false))),
            );
        }
    }

    pub(crate) fn start_antseed_deposit_watch(&mut self, cx: &mut Cx) {
        let sess = self.session.read(cx);
        if !self.is_visible
            || sess.locked
            || !self.is_network_allowed(sess)
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || self.local.antseed_cockpit.deposit_watch_slot.is_active()
        {
            return;
        }
        let Some((wgen, gid, init)) = self.begin_antseed_slot(
            |c| &mut c.deposit_watch_slot,
            (None, true, Some(sess.locked)),
            cx,
        ) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (flag, svc) = (Arc::clone(&cancel), self.service.clone());
        let slot = &mut self.local.antseed_cockpit.deposit_watch_slot;
        slot.busy = true;
        slot.abort.arm(move || flag.store(true, Ordering::Release));
        slot.task = Some(cx.spawn(async move |weak, cx| {
            for tick in 0..40u32 {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let (svc_cl, mode) = (svc.clone(), (tick == 0).then_some(true));
                let res = svc
                    .runtime_bridge()
                    .handle()
                    .spawn_blocking(move || svc_cl.antseed_poll_deposit_watch(mode))
                    .await
                    .ok()
                    .flatten();
                let cont = weak
                    .update(cx, |t, cx| {
                        let ok = t.fetch_token.generation == wgen
                            && t.local.antseed_cockpit.deposit_watch_slot.gen_id == gid
                            && t.work_guard(gid, false, cx) == Some(init)
                            && t.is_visible
                            && t.active_tab == WorkTabId::Antseed;
                        if !ok {
                            t.local.antseed_cockpit.deposit_watch_slot.finish();
                            return false;
                        }
                        if let Some(snap) = res {
                            let done = snap.stage >= 4;
                            t.local.antseed_cockpit.deposit_watch = Some(snap);
                            cx.notify();
                            if done {
                                t.local.antseed_cockpit.deposit_watch_slot.finish();
                                t.load_antseed_wallet_async(cx);
                                return false;
                            }
                        }
                        true
                    })
                    .unwrap_or(false);
                if !cont {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(6)).await;
            }
            let _ = weak.update(cx, |t, cx| {
                if t.local.antseed_cockpit.deposit_watch_slot.gen_id == gid {
                    t.local.antseed_cockpit.deposit_watch_slot.finish();
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn load_antseed_wallet_async(&mut self, cx: &mut Cx) {
        let (svc, lk) = (self.service.clone(), self.session.read(cx).locked);
        let payer = self.local.antseed_cockpit.selected_x402_wallet.clone();
        self.spawn_slot(
            |c| &mut c.wallet_slot,
            (None, true, Some(lk)),
            move || svc.antseed_read_desktop_wallet_status(payer.as_deref()),
            |t, w, cx| {
                let selected = &mut t.local.antseed_cockpit.selected_x402_wallet;
                if !w
                    .cloak_evm_wallets
                    .iter()
                    .any(|a| Some(&a.kind) == selected.as_ref())
                {
                    *selected = None;
                }
                if let Some(dw) = w.deposit_watch.clone() {
                    t.local.antseed_cockpit.deposit_watch = Some(dw);
                }
                let has_pend = w.pending_x402_topup.is_some();
                t.local.antseed_cockpit.wallet = LiveLoadState::Loaded(w);
                t.sync_antseed_dynamic_qr(cx);
                if has_pend || t.local.antseed_cockpit.funding_method == 1 {
                    t.start_antseed_deposit_watch(cx);
                }
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn run_antseed_owner_action(&mut self, req: AntseedActionRequest, cx: &mut Cx) {
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let refresh_w = matches!(
            req.action.as_str(),
            "gateway_bootstrap"
                | "gateway_start"
                | "gateway_stop"
                | "gateway_key_setup"
                | "x402_topup"
                | "x402_resume_pending"
                | "x402_clear_expired_pending"
        );
        let svc = self.service.clone();
        self.spawn_slot(
            |c| &mut c.action_slot,
            (None, true, Some(self.session.read(cx).locked)),
            move || svc.antseed_execute_owner_action(req),
            move |t, res, cx| {
                match res {
                    Ok(out) => {
                        let msg = out
                            .detail
                            .filter(|d| !d.is_empty())
                            .map_or(out.summary.clone(), |d| format!("{} ({d})", out.summary));
                        if let Some(c) = out.payout_code {
                            t.local.antseed_cockpit.last_payout_code = Some(c);
                        }
                        if let Some(u) = out.console_url {
                            t.local.antseed_cockpit.last_console_url = Some(u);
                        }
                        if let Some(u) = out.tx_url {
                            t.local.antseed_cockpit.last_x402_tx_url = Some(u);
                        }
                        t.local.antseed_cockpit.action_note = Some((true, msg));
                    }
                    Err(e) => t.local.antseed_cockpit.action_note = Some((false, e)),
                }
                let live = t.session.read(cx).clone();
                t.refresh_antseed_runtime_async(&live, true, false, cx);
                t.refresh_antseed_cockpit_async(&live, true, cx);
                if refresh_w {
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

    fn run_antseed_x402_topup(&mut self, cx: &mut Cx) {
        let raw = read_inp(&self.local.antseed_cockpit.x402_amount_input, cx);
        let amt = if raw.trim().is_empty() {
            "5".into()
        } else {
            raw
        };
        self.run_antseed_owner_action(
            AntseedActionRequest {
                action: "x402_topup".into(),
                amount_usdc: Some(amt),
                payout_wallet: self
                    .local
                    .antseed_cockpit
                    .wallet
                    .loaded()
                    .and_then(|w| w.wallet_address.clone()),
                payer_wallet_kind: self.local.antseed_cockpit.selected_x402_wallet.clone(),
                expected_payer: self.local.antseed_cockpit.wallet.loaded().and_then(|w| {
                    let kind = self.local.antseed_cockpit.selected_x402_wallet.as_ref()?;
                    w.cloak_evm_wallets
                        .iter()
                        .find(|v| &v.kind == kind)
                        .map(|v| v.address.clone())
                }),
                ..Default::default()
            },
            cx,
        );
    }

    fn open_antseed_external_url(
        &mut self,
        id_prefix: &'static str,
        url: String,
        clear_console: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if clear_console {
            self.local.antseed_cockpit.last_console_url = None;
            cx.notify();
        }
        open_external_url_confirm_dialog(
            &self.service,
            self.window_id.clone(),
            id_prefix,
            url,
            w,
            cx,
        );
    }

    pub(super) fn render_x402_funding_card(
        inp: &Entity<InputState>,
        snap: &X402SlotSnapshot,
        cx: &mut Cx,
    ) -> AnyElement {
        let raw_amt = inp.read(cx).value().to_string();
        let trimmed = raw_amt.trim();
        let parsed = parse_antseed_topup_usd(if trimmed.is_empty() { "5" } else { trimmed });
        let vcx: &Cx = cx;
        let tabs = UiSurface::segmented_bar(vcx).children(
            [
                (0u8, "Cloak x402 (Instant)"),
                (1, "Base USDC QR"),
                (2, "Card Checkout"),
            ]
            .map(|(m, lbl)| {
                Btn::segment(
                    format!("antseed-fund-tab-{m}"),
                    lbl,
                    snap.method == m,
                    false,
                    vcx.listener(move |t, _, _, cx| t.set_antseed_funding_method(m, cx)),
                    vcx,
                )
            }),
        );
        let mut card = UiSurface::card("antseed-add-funds-card", cx).child(
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::section_header(
                    "Add Antseed Credits",
                    Some(
                        "Decentralized Base USDC top-ups settled by Antseed seller relayers."
                            .into(),
                    ),
                    cx,
                ))
                .child(tabs),
        );
        if snap.method != 2 {
            let presets =
                UiSurface::segmented_bar(vcx).children(["2", "5", "10", "25"].map(|usd| {
                    let active = trimmed == usd || (trimmed.is_empty() && usd == "5");
                    let ic = inp.clone();
                    Btn::segment(
                        SharedString::from(format!("antseed-x402-preset-{usd}")),
                        format!("${usd}"),
                        active,
                        snap.locked || snap.busy,
                        vcx.listener(move |t, _, w, cx| {
                            ic.update(cx, |s, cx| s.set_value(usd.to_owned(), w, cx));
                            t.sync_antseed_dynamic_qr(cx);
                            cx.notify();
                        }),
                        vcx,
                    )
                }));
            let note = match &parsed {
                Ok((m, _)) => format!(
                    "{} sent · -$0.05 seller relay fee → {} credits · Top-ups never raise spend limits.",
                    format_usdc_micro_usd_display(*m),
                    format_usdc_micro_usd_display(
                        m.saturating_sub(ANTSEED_X402_SWEEP_FEE_MICRO_USD)
                    ),
                ),
                Err(err) if snap.method == 0 => err.clone(),
                Err(_) => {
                    "Minimum $1.00 USDC on Base (auto-sweeps via Antseed sellers, -$0.05 fee)."
                        .into()
                }
            };
            card = card
                .child(
                    UiSurface::bar()
                        .gap_1p5()
                        .child(UiSurface::flex_input(
                            "antseed-x402-amount-input",
                            130.,
                            inp,
                            snap.locked || snap.busy,
                        ))
                        .child(presets),
                )
                .child(UiSurface::quiet(note, cx));
        }
        match snap.method {
            0 => Self::append_x402_body(card, snap, &parsed, cx).into_any_element(),
            1 => Self::append_qr_body(card, snap, cx).into_any_element(),
            _ => Self::append_card_body(card, snap, cx).into_any_element(),
        }
    }

    fn append_x402_body(
        mut card: Stateful<Div>,
        snap: &X402SlotSnapshot,
        parsed: &Result<(u64, String), String>,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let gw_ready = snap.gw_live && snap.gw_key_ok && snap.topup_enabled != Some(false);
        if !gw_ready {
            let reason = if !snap.gw_live {
                "Start Gateway (:8379 + Buyer :8377) and save an encrypted top-up key in one step."
            } else if snap.topup_enabled == Some(false) {
                "Saved Gateway key has top-ups disabled. Create a fresh encrypted --allow-topup key."
            } else {
                "Gateway is running on :8379. Create an encrypted --allow-topup key to unlock x402."
            };
            card = card.child(
                UiSurface::row_wrap()
                    .child(StatusPill::label(
                        "Setup needed",
                        NoticeTone::SecurityOrange,
                        cx,
                    ))
                    .child(UiSurface::quiet(reason, cx))
                    .child(cmd_btn(
                        "antseed-x402-enable-gateway",
                        pick(snap.busy, "Enabling…", "Enable Antseed x402 Gateway…"),
                        Primary,
                        snap.disabled,
                        AntCmd::PlainAct("gateway_bootstrap"),
                        cx,
                    )),
            );
        }
        let sel = snap
            .evm_wallets
            .iter()
            .find(|w| snap.sel_wallet.as_deref() == Some(w.kind.as_str()));
        let insufficient = sel
            .and_then(|w| w.usdc_micro)
            .zip(parsed.as_ref().ok().map(|(m, _)| *m))
            .is_some_and(|(bal, need)| bal < need);
        let w_row = if snap.evm_wallets.is_empty() {
            UiSurface::row_wrap()
                .child(UiSurface::quiet("No eligible Base account available.", cx))
                .child(cmd_btn(
                    "antseed-open-private-funds",
                    "Set Up Cloak Wallet →",
                    Ghost,
                    false,
                    AntCmd::OpenPrivateFunds,
                    cx,
                ))
        } else {
            let vcx: &Cx = cx;
            let chips = UiSurface::segmented_bar(vcx).children(snap.evm_wallets.iter().map(|w| {
                let active = snap.sel_wallet.as_deref() == Some(w.kind.as_str());
                let bal = w
                    .usdc_micro
                    .map(format_usdc_micro_usd_display)
                    .map(|b| format!(" · {b}"))
                    .unwrap_or_default();
                let k = w.kind.clone();
                Btn::segment(
                    SharedString::from(format!("antseed-x402-wallet-{}", w.kind)),
                    format!(
                        "{} · {}{bal}",
                        AntseedDesktopWalletSnapshot::payer_label(&w.kind),
                        Format::middle_truncate(&w.address, 12)
                    ),
                    active,
                    snap.locked || snap.busy,
                    vcx.listener(move |t, _, w, cx| {
                        t.exec_ant_cmd(AntCmd::SelectX402Wallet(k.clone()), w, cx)
                    }),
                    vcx,
                )
            }));
            UiSurface::row_wrap()
                .child(UiSurface::quiet(
                    pick(sel.is_none(), "Choose an account", "Pay from"),
                    cx,
                ))
                .child(chips)
                .when(insufficient, |r| {
                    r.child(StatusPill::label(
                        "Insufficient Base USDC",
                        NoticeTone::SecurityOrange,
                        cx,
                    ))
                    .child(cmd_btn(
                        "antseed-fund-private-funds",
                        "Fund from Money →",
                        Ghost,
                        false,
                        AntCmd::OpenPrivateFunds,
                        cx,
                    ))
                })
        };
        card = card.child(w_row);
        if let Some(p) = &snap.pending {
            let now = unix_now_secs().unwrap_or(0);
            let grace = p
                .valid_before
                .saturating_add(ANTSEED_X402_EXPIRY_GRACE_SECS);
            let expired = now > grace;
            let steps = stage_states(
                snap.watch.as_ref().map_or(2, |w| w.stage.max(2)),
                ["Signed", "Relayer", "Base Tx", "Credited"],
            );
            let meta = if expired {
                format!(
                    "${} authorization expired on Base. Verify nonce and clear lock before retrying.",
                    p.amount_usd_display
                )
            } else {
                format!(
                    "${} pending · {} until expiry · Resending checks the same payment (charged once).",
                    p.amount_usd_display,
                    Format::countdown(grace.saturating_sub(now) as i64),
                )
            };
            card = card
                .child(UiSurface::step_progress("antseed-x402-steps", &steps, cx))
                .child(UiSurface::quiet(meta, cx))
                .child(
                    UiSurface::row_wrap()
                        .child(cmd_btn(
                            "antseed-x402-resume-pending",
                            "Check / Resume Pending",
                            Primary,
                            snap.disabled,
                            AntCmd::PlainAct("x402_resume_pending"),
                            cx,
                        ))
                        .when(expired, |r| {
                            r.child(cmd_btn(
                                "antseed-x402-clear-expired",
                                "Clear Expired Pending…",
                                Ghost,
                                snap.disabled,
                                AntCmd::PlainAct("x402_clear_expired_pending"),
                                cx,
                            ))
                        }),
                );
        }
        let pay_lbl = match parsed {
            Ok((m, _)) if !snap.busy => {
                format!("Top Up {} via x402…", format_usdc_micro_usd_display(*m))
            }
            _ if snap.busy => "Settling…".into(),
            _ => "Top Up via x402…".into(),
        };
        let blocked_why = if snap.locked {
            Some("Unlock Cloak first")
        } else if snap.busy {
            Some("Wait for the current action to finish")
        } else if snap.disabled {
            Some("Turn on Cloud in Settings first")
        } else if !gw_ready {
            Some("Enable Antseed x402 Gateway above first")
        } else if snap.pending.is_some() {
            Some("Resolve the pending top-up above first")
        } else if sel.is_none() {
            Some("Choose a Base funding account above")
        } else if parsed.is_err() {
            Some("Enter a valid USD amount ($1 or more)")
        } else if insufficient {
            Some("Selected account does not have enough Base USDC")
        } else {
            None
        };
        let blocked = blocked_why.is_some();
        card.child(
            UiSurface::row_wrap()
                .child(Btn::with_disabled_reason(
                    Btn::of(
                        "antseed-x402-topup-pay",
                        pay_lbl,
                        Primary,
                        blocked,
                        cx.listener(|t, _, _, cx| t.run_antseed_x402_topup(cx)),
                    ),
                    blocked,
                    blocked_why,
                ))
                .when_some(snap.tx_url.clone(), |r, u| {
                    r.child(ext_btn(
                        ("antseed-x402-basescan", "View BaseScan Tx…", Ghost),
                        ("antseed-basescan-tx", u, false),
                        snap.disabled,
                        cx,
                    ))
                }),
        )
    }

    fn append_qr_body(
        mut card: Stateful<Div>,
        snap: &X402SlotSnapshot,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let steps = stage_states(
            snap.watch.as_ref().map_or(1, |w| w.stage.max(1)),
            ["Send USDC", "Detected", "Sweeping", "Credited"],
        );
        card = card.child(UiSurface::step_progress("antseed-qr-steps", &steps, cx));
        if let Some(m) = snap.qr_matrix.clone() {
            let short = snap
                .buyer_addr
                .as_deref()
                .map(|a| Format::middle_truncate(a, 18))
                .unwrap_or_else(|| "loading…".into());
            let acts = UiSurface::row_wrap()
                .child(StatusPill::label(
                    "Base (Chain 8453) · USDC Only",
                    NoticeTone::InfoBlue,
                    cx,
                ))
                .when_some(snap.buyer_addr.clone(), |r, a| {
                    r.child(cmd_btn(
                        "antseed-copy-buyer-address",
                        "Copy Base Address",
                        Ghost,
                        snap.locked,
                        AntCmd::CopyText("Base buyer address", a),
                        cx,
                    ))
                })
                .when_some(snap.qr_uri.clone(), |r, u| {
                    r.child(cmd_btn(
                        "antseed-copy-eip681-uri",
                        "Copy EIP-681 URI",
                        Ghost,
                        snap.locked,
                        AntCmd::CopyText("Base USDC payment URI", u),
                        cx,
                    ))
                })
                .child(Btn::view(
                    "antseed-qr-refresh-watch",
                    "Check Deposit",
                    Ghost,
                    snap.disabled,
                    Self::load_antseed_wallet_async,
                    cx,
                ))
                .when_some(snap.tx_url.clone(), |r, u| {
                    r.child(ext_btn(
                        ("antseed-qr-basescan", "View BaseScan Tx…", Ghost),
                        ("antseed-qr-tx", u, false),
                        snap.disabled,
                        cx,
                    ))
                });
            let detail = snap.watch.as_ref().and_then(|w| w.detail.clone()).unwrap_or_else(|| {
                format!("Buyer {short} · Auto-sweeps via Antseed sellers ($0.05 fee, no ETH needed).")
            });
            card.child(qr_detail_row(
                ("antseed-base-usdc-qr", Some(m), 208.0),
                "Scan with Any Base USDC Wallet",
                Some(detail.into()),
                snap.qr_uri.as_deref(),
                acts,
                cx,
            ))
        } else {
            card.child(
                UiSurface::row_wrap()
                    .child(UiSurface::quiet(
                        "Load your Antseed buyer wallet to generate its USDC-on-Base QR code.",
                        cx,
                    ))
                    .child(Btn::view(
                        "antseed-qr-load-wallet",
                        "Load Base Address",
                        Primary,
                        snap.disabled,
                        Self::load_antseed_wallet_async,
                        cx,
                    )),
            )
        }
    }

    fn append_card_body(
        mut card: Stateful<Div>,
        snap: &X402SlotSnapshot,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        card = card.child(UiSurface::quiet(
            "Opens the owner-only local Antseed Console (127.0.0.1:8379) for card funding. \
             Links stay on loopback and auto-clear after opening or switching tabs.",
            cx,
        ));
        let row = UiSurface::row_wrap()
            .child(cmd_btn(
                "antseed-card-console-link",
                pick(snap.busy, "Preparing…", "Prepare Card Checkout Link…"),
                Primary,
                snap.disabled,
                AntCmd::PlainAct("gateway_console_link"),
                cx,
            ))
            .when_some(snap.console_url.clone(), |r, u| {
                r.child(ext_btn(
                    (
                        "antseed-console-open-browser",
                        "Open Card Checkout in Browser…",
                        Primary,
                    ),
                    ("antseed-console-card", u.clone(), true),
                    snap.disabled,
                    cx,
                ))
                .child(cmd_btn(
                    "antseed-console-copy-link",
                    "Copy Console Link",
                    Ghost,
                    snap.locked,
                    AntCmd::CopyText("Antseed Console link", u),
                    cx,
                ))
            });
        card.child(row)
    }
}
