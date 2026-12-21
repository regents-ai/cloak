//! Schema-driven rail panels for Overview + all 11 Private Funds rails.
//! Flat `tacit`-style composition + honest `unavailable_integration_card` for unshipped rails.

use std::sync::Arc;

use cloak_core::bridge::BridgeAsset;
use cloak_core::seal::{BACKUP_WARNING, SEAL_MAINNET_AUDITED, SEPOLIA_POOL, SEPOLIA_RFQ_ADAPTER};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::zama::{
    SEPOLIA_USDC_ADDRESS, SEPOLIA_WRAPPER_REGISTRY_ADDRESS, ZAMA_MAINNET_AUDITED,
};
use cloak_desktop_service::ServiceSnapshot;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    PrivacyPoolsReadiness, PrivateQuoteRequest, RailConnectionState, ZeroizingText,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AZTEC_MAINNET_LOCKED, HEGOTA_DEVNET_CHAIN_ID, PQAI_MAINNET_LOCKED, PrivateFundsPostureDecision,
    PrivateFundsRailId, SealBackupGate, evaluate_safe_zodiac_policy, format_zatoshis_exact,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, CatalogWorkbench, ConfirmSheet, CopySecretButton, FormPageBuilder, Format,
    LucideIcon, MetricItem, NoticeTone, PageHeader, QrCard, QrMatrix, Row, SectionTabs, StatusPill,
    UiSurface, WindowStore,
};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    button::Button,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::*;
use wallet_clear_sign_core::{
    SAFE_MULTISEND_CALL_ONLY_V141_HEX, SafeTxInputCore, format_exact_decimal,
};

use crate::spheres::shared_integration::{
    qr_detail_row, readout_row, session_online_unlocked, spawn_owner_presence_op,
    unavailable_integration_card, wipe_opt_secret,
};
use crate::state::{AppSession, FundsStore, gallery};
use crate::workspace::WorkspaceWindow;

use super::RailClearSignSpec;
use super::models::{
    ActivityEntry, activity_csv, allowances_for_mode, mask_if_shielded,
    rail_rows_for_mode_with_live,
};
use super::shell::{choice_bar, inp_flex, input_strip, private_rail_mark, private_rail_pin_key};
use super::state::{
    ActivePrivateModal, LocalDefiModule, NativeSignerSubTab, OverviewTab, PrivateFundsUiState,
    SAFE_ZODIAC_CAP_MICRO_USD, SharedInputs, WalletRead, copy_owned_secret_to_clipboard,
    ensure_window_inputs, locate_and_verify_sidecar_binary, parse_nonzero_evm_addr,
    parse_positive_decimal_units, parse_positive_micro_usd, scrub_owned_clipboard_if_matching,
    with_window_state,
};

#[derive(Clone, Copy)]
pub(super) struct RailPanel<'a> {
    pub(super) state: &'a PrivateFundsUiState,
    pub(super) session: &'a AppSession,
    pub(super) policy: &'a PrivateFundsPostureDecision,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct QrContext {
    rail: PrivateFundsRailId,
    ui_generation: u64,
    service_generation: u64,
    policy_epoch: u64,
}

#[derive(Clone)]
struct PrivateFundsQrSlot {
    card_key: &'static str,
    payload: Arc<str>,
    context: QrContext,
    matrix: Option<Arc<QrMatrix>>,
}

cloak_ui_kit::impl_window_store_global!(tuple PrivateFundsQrGlobal, Option<PrivateFundsQrSlot>);

pub(super) fn funds_session_open(snapshot: &ServiceSnapshot) -> bool {
    session_online_unlocked(snapshot)
}

fn qr_context(st: &PrivateFundsUiState, s: &AppSession) -> Option<QrContext> {
    let blocked = s.locked
        || st.privacy_shield_hidden
        || s.offline_session_enforced
        || s.security_profile == SecurityProfile::LocalOnly;
    (!blocked).then_some(QrContext {
        rail: st.active_rail,
        ui_generation: st.ui_generation,
        service_generation: s.service_generation,
        policy_epoch: s.policy_epoch,
    })
}

pub(super) fn ppv2_chain_meta(chain: &str) -> (u64, bool) {
    match chain {
        "Ethereum" => (1, true),
        "Sepolia" => (11_155_111, false),
        _ => (8453, true),
    }
}

type InputFieldSpec = (&'static str, f32, fn(&SharedInputs) -> &Entity<InputState>);

fn rail_website(rail: PrivateFundsRailId) -> Option<&'static str> {
    use PrivateFundsRailId::*;
    Some(match rail {
        PrivacyPoolsV2 => "https://privacypools.com",
        Railgun => "https://railgun.org",
        Zcash => "https://z.cash",
        PqaiEthereum => "https://daisugi.fyi",
        Tacit => "https://tacit.finance/",
        Seal => "https://sealpool.app",
        Zama => "https://docs.zama.org",
        Aztec => "https://wallet.zk.money",
        Monerium => "https://monerium.com",
        GnosisVpn => "https://genesis.vpn.gnosis.eth.limo/",
        Overview | NativeSignerDefi => return None,
    })
}

fn ppv2_readiness_hint<'a>(
    panel: RailPanel<'a>,
    live: bool,
    conn: bool,
    busy: bool,
    addr_ok: bool,
    above: bool,
    ready: Option<&PrivacyPoolsReadiness>,
) -> (bool, bool, &'a str) {
    match ready.and_then(|r| r.next_action.as_deref()) {
        _ if !panel.policy.network_allowed => (false, false, panel.policy.headline.as_str()),
        _ if !live => (
            addr_ok,
            true,
            "Enter an amount and a 0x address to preview.",
        ),
        _ if !conn => (false, false, "Open a wallet on this network."),
        _ if matches!(
            panel.state.wallet_views.pending,
            Some((WalletRead::Prepare, _))
        ) =>
        {
            (false, false, "Preparing the wallet quote…")
        }
        _ if busy => (false, false, "Checking wallet status…"),
        Some("install_runtime") => (false, false, "Install the Privacy Pools runtime."),
        Some("connect_tor") => (false, false, "Connect to Tor."),
        Some("prewarm_circuits") => (false, false, "Prewarm the proving circuits."),
        Some("sync_asp") => (false, false, "Sync pool to check deposit screening."),
        Some("reconcile_in_flight") => (false, false, "Check the pending operation."),
        Some("wait_asp_or_ragequit") => (
            true,
            false,
            "Wait for deposit screening before unshielding.",
        ),
        Some("deposit_funds") => (true, false, "Shield funds before unshielding."),
        Some("switch_network") => (false, false, "Switch to a supported network."),
        Some("ready") if above => (
            true,
            false,
            "Reduce the withdrawal to fit one note including fees.",
        ),
        Some("ready") if ready.is_some_and(|r| !r.spendable_by_asset.contains_key("USDC")) => {
            (true, false, "No spendable USDC yet.")
        }
        Some("ready") => (true, true, "Enter the amount in USDC."),
        _ => (false, false, "Refresh to check wallet readiness."),
    }
}

impl PrivateFundsUiState {
    pub(super) fn focus_modal(&mut self, modal: ActivePrivateModal) {
        if modal != ActivePrivateModal::ClearSign {
            self.discard_pool_review();
        }
        if modal == ActivePrivateModal::SeedRecovery
            && self.active_rail == PrivateFundsRailId::PrivacyPoolsV2
        {
            self.select_import_chain(ppv2_chain_meta(self.ppv2.chain).0);
        }
        self.active_modal = modal;
        self.pending_modal_focus = modal != ActivePrivateModal::None;
    }
}

impl WorkspaceWindow {
    fn open_modal_btn(
        &self,
        id: &'static str,
        lbl: &'static str,
        style: Btn,
        modal: ActivePrivateModal,
        cx: &Context<Self>,
    ) -> Button {
        let on_clk = cx.listener(move |t, _, w, cx| {
            ensure_window_inputs(w, cx, &t.window_id);
            t.pf_update(cx, |s| s.focus_modal(modal));
        });
        Btn::act(id, lbl, style, on_clk)
    }

    fn stage_btn(
        &self,
        id: &'static str,
        lbl: &'static str,
        style: Btn,
        dis: bool,
        spec: RailClearSignSpec,
        cx: &Context<Self>,
    ) -> Button {
        let on_clk =
            cx.listener(move |t, _, _, cx| t.stage_rail_clear_sign(spec.clone(), None, cx));
        Btn::of(id, lbl, style, dis, on_clk)
    }

    fn private_qr_slot<'a>(&self, cx: &'a App) -> Option<&'a PrivateFundsQrSlot> {
        cx.try_global::<PrivateFundsQrGlobal>()?
            .0
            .windows
            .get(&self.window_id)?
            .as_ref()
    }

    pub(crate) fn evict_private_funds_qr_slot(&self, cx: &mut App) {
        if self.private_qr_slot(cx).is_some() {
            *cx.default_global::<PrivateFundsQrGlobal>()
                .0
                .entry_mut(&self.window_id) = None;
        }
    }

    fn render_receive_qr_row(
        &self,
        key: &'static str,
        title: impl Into<SharedString>,
        payload: &str,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ctx = qr_context(panel.state, panel.session);
        let live_ctx = |t: &Self, cx: &mut Context<Self>| {
            let s = t.session.read(cx).clone();
            with_window_state(cx, &t.window_id, |st| qr_context(st, &s))
        };
        let cached = self
            .private_qr_slot(cx)
            .filter(|s| {
                s.card_key == key && s.payload.as_ref() == payload && Some(s.context) == ctx
            })
            .map(|s| s.matrix.clone());
        let arc: Arc<str> = Arc::from(payload);
        let (copy_arc, win_hook) = (Arc::clone(&arc), self.window_id.clone());
        let lbl = if cached.is_some() {
            "Hide QR"
        } else if matches!(key, "overview-wallet-eoa" | "zcash-unified-addr") {
            "Show Receive QR"
        } else {
            "Show Destination QR"
        };
        let copy = CopySecretButton::ephemeral(
            format!("pf-qr-copy-{key}"),
            "Copy",
            false,
            ctx.is_none(),
            cx.listener(move |t, _, _, cx| {
                if live_ctx(t, cx).is_some() {
                    copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &copy_arc);
                }
            }),
        );
        let tog = Btn::view(
            format!("pf-qr-toggle-{key}"),
            lbl,
            Btn::Ghost,
            ctx.is_none(),
            move |t, cx| {
                let Some(c) = live_ctx(t, cx) else {
                    t.evict_private_funds_qr_slot(cx);
                    return cx.notify();
                };
                let slot = cx
                    .default_global::<PrivateFundsQrGlobal>()
                    .0
                    .entry_mut(&t.window_id);
                if slot
                    .as_ref()
                    .is_some_and(|s| s.card_key == key && s.payload == arc && s.context == c)
                {
                    *slot = None;
                } else {
                    *slot = Some(PrivateFundsQrSlot {
                        card_key: key,
                        payload: Arc::clone(&arc),
                        context: c,
                        matrix: QrCard::encode(arc.as_bytes()),
                    });
                }
                cx.notify();
            },
            cx,
        );
        let masked = mask_if_shielded(
            payload,
            panel.state.privacy_shield_hidden || panel.session.locked,
        );
        let mut out = v_flex()
            .w_full()
            .min_w_0()
            .child(WindowStore::mount_hook(move |w, cx| {
                WindowStore::ensure_eviction::<Option<PrivateFundsQrSlot>, PrivateFundsQrGlobal>(
                    &win_hook, w, cx,
                );
            }))
            .child(Row::selectable(
                format!("pf-qr-addr-{key}"),
                title,
                masked,
                true,
                Btn::pair(copy, tog),
                cx,
            ));
        if let Some(matrix) = cached {
            let card = qr_detail_row(
                (format!("pf-qr-card-{key}"), matrix, 136.0),
                "Verify Address QR",
                Some("Verify address characters carefully before sending funds.".into()),
                None,
                h_flex(),
                cx,
            );
            out = out.child(div().px_3().pb_3().child(card));
        }
        out.into_any_element()
    }

    pub(super) fn render_active_rail_content(
        &self,
        st: &PrivateFundsUiState,
        sess: &AppSession,
        funds: &FundsStore,
        p: &PrivateFundsPostureDecision,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = qr_context(st, sess);
        if self
            .private_qr_slot(cx)
            .is_some_and(|s| Some(s.context) != context)
        {
            self.evict_private_funds_qr_slot(cx);
        }
        use PrivateFundsRailId as R;
        let panel = RailPanel {
            state: st,
            session: sess,
            policy: p,
        };
        match st.active_rail {
            R::Overview => {
                use OverviewTab::*;
                let opts = [
                    (Balances, "Balances"),
                    (Activity, "Activity"),
                    (FundAi, "Fund AI"),
                    (Swaps, "Swaps"),
                ];
                let tabs = choice_bar(
                    "pf-overview",
                    st.overview_tab,
                    &opts,
                    &self.window_id,
                    PrivateFundsUiState::select_overview,
                    cx,
                );
                let content = match st.overview_tab {
                    Balances => self.panel_overview(panel, funds, cx).into_any_element(),
                    _ if context.is_none() => {
                        let msg = Format::pick(
                            st.privacy_shield_hidden,
                            "Select Show Balances to view details.",
                            &p.headline,
                        );
                        UiSurface::quiet(msg.to_owned(), cx).into_any_element()
                    }
                    Activity => self.panel_activity(st, cx),
                    FundAi | Swaps => self.panel_wallet_quote(panel, cx),
                };
                UiSurface::col()
                    .gap_3()
                    .child(tabs)
                    .child(content)
                    .into_any_element()
            }
            R::PrivacyPoolsV2 => self.panel_ppv2(panel, cx).into_any_element(),
            R::Railgun => self.panel_railgun(panel, cx).into_any_element(),
            R::Zcash => self.panel_zcash(panel, cx).into_any_element(),
            R::Tacit => self.panel_tacit_view(panel, cx).into_any_element(),
            R::Seal => self.panel_seal(panel, cx).into_any_element(),
            R::Aztec => self.panel_aztec(panel, cx).into_any_element(),
            R::Zama => self.panel_zama(panel, cx).into_any_element(),
            R::Monerium => self.panel_monerium_view(panel, cx).into_any_element(),
            R::PqaiEthereum | R::GnosisVpn => {
                self.panel_unavailable_rail(panel, cx).into_any_element()
            }
            R::NativeSignerDefi => self.panel_native_signer(panel, cx).into_any_element(),
        }
    }

    pub(super) fn state_button(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        dis: bool,
        f: fn(&mut PrivateFundsUiState),
        cx: &mut Context<Self>,
    ) -> Button {
        Btn::view(
            id,
            lbl,
            Btn::Ghost,
            dis,
            move |v, cx| v.pf_update(cx, f),
            cx,
        )
    }

    pub(super) fn verify_button(
        &self,
        id: &'static str,
        labels: (&'static str, &'static str),
        flags: (bool, Btn, bool),
        verify: impl Fn(&Self) -> Result<String, String> + 'static,
        set_flag: fn(&mut PrivateFundsUiState, bool),
        cx: &Context<Self>,
    ) -> Button {
        let on_clk = cx.listener(move |t, _, _, cx| {
            let res = verify(t);
            t.pf_update(cx, |s| {
                set_flag(s, res.is_ok());
                match res {
                    Ok(m) => s.set_status(m),
                    Err(e) => s.set_error(e),
                }
            });
        });
        Btn::of(
            id,
            Format::pick(flags.0, labels.0, labels.1),
            flags.1,
            flags.2,
            on_clk,
        )
    }

    fn verify_pack(&self, pack_id: &str) -> Result<String, String> {
        if self.verify_offline_pack_manifest(pack_id) {
            Ok(format!("Verified {pack_id} pack manifest on disk."))
        } else {
            Err(format!(
                "Couldn’t verify {pack_id}. Check the installation and retry."
            ))
        }
    }

    pub(super) fn verify_sidecar(
        &self,
        env: &str,
        stem: &str,
        dirs: &[&str],
    ) -> Result<String, String> {
        let name = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
        let path = locate_and_verify_sidecar_binary(env, &[&name], &self.service.data_dir(), dirs)?;
        Ok(format!("Verified {stem} binary ({}).", path.display()))
    }

    pub(super) fn edit_inputs(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let on_clk = cx.listener(|t, _, w, cx| {
            ensure_window_inputs(w, cx, &t.window_id);
            cx.notify();
        });
        Btn::act(id, lbl, Btn::Ghost, on_clk).into_any_element()
    }

    fn input_fields(
        &self,
        st: &PrivateFundsUiState,
        edit: (&'static str, impl Into<SharedString>),
        fields: &[InputFieldSpec],
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(inp) = &st.inputs else {
            return self.edit_inputs(edit.0, edit.1, cx);
        };
        if let &[(id, w, f)] = fields {
            return inp_flex(id, w, f(inp)).into_any_element();
        }
        let mut bar = UiSurface::bar().flex_1();
        for &(id, w, f) in fields {
            bar = bar.child(inp_flex(id, w, f(inp)));
        }
        bar.into_any_element()
    }

    fn open_rail(&mut self, rail: PrivateFundsRailId, window: &mut Window, cx: &mut Context<Self>) {
        scrub_owned_clipboard_if_matching(cx, &self.window_id, None, &self.service);
        self.service
            .teardown_custody_sidecars("Switched Private Funds rail");
        self.switch_private_rail(rail, window, cx);
    }

    fn rail_status(
        &self,
        st: &PrivateFundsUiState,
        rail: PrivateFundsRailId,
    ) -> (&'static str, NoticeTone, String, bool) {
        let ov = st.active_rail == PrivateFundsRailId::Overview;
        let p = self
            .service
            .evaluate_rail_posture(rail, false, false, false);
        let (badge, tone, detail) = match st.rail_runtime_status(rail) {
            _ if !p.network_allowed => (p.short_human_status(), NoticeTone::Neutral, p.detail),
            Some(rt) => {
                let tone = match rt.connection {
                    RailConnectionState::ConnectedSynced => NoticeTone::LiveGreen,
                    RailConnectionState::ConnectedAwaitingSync
                    | RailConnectionState::StagedDisconnected => NoticeTone::InfoBlue,
                    RailConnectionState::NotConnected => NoticeTone::SecurityOrange,
                };
                let detail = match &rt.balance_summary {
                    Some(b) if !ov => format!(
                        "{} · {}",
                        mask_if_shielded(b, st.privacy_shield_hidden),
                        rt.detail
                    ),
                    _ => rt.detail.clone(),
                };
                let is_pp = rail == PrivateFundsRailId::PrivacyPoolsV2
                    && rt.connection == RailConnectionState::ConnectedSynced;
                (
                    Format::pick(is_pp, "Wallet connected", rt.connection.label()),
                    tone,
                    detail,
                )
            }
            None => (
                "Not connected",
                NoticeTone::Neutral,
                rail.spec().summary.to_owned(),
            ),
        };
        (badge, tone, detail, p.requires_hard_teardown)
    }

    pub(super) fn rail_runtime_status_row(
        &self,
        st: &PrivateFundsUiState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rail = st.active_rail;
        let (badge, tone, detail, teardown) = self.rail_status(st, rail);
        let probing = st.runtime.status_gen.is_some();
        let act = Btn::view(
            format!("pf-rail-refresh-{}", rail.key()),
            Format::pick(probing, "Checking…", "Refresh"),
            Btn::Ghost,
            probing || teardown || st.sync.locked,
            move |t, cx| {
                if rail == PrivateFundsRailId::PrivacyPoolsV2 {
                    t.refresh_all_stores(cx);
                }
                t.refresh_private_rails_runtime_status(cx);
            },
            cx,
        );
        Row::sub(
            rail.spec().title,
            detail,
            Btn::pair(StatusPill::label(badge, tone, cx), act),
            cx,
        )
    }

    fn ens_btn(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Button {
        use PrivateFundsRailId as R;
        let rail = panel.state.active_rail;
        let (id, kind) = match rail {
            R::PrivacyPoolsV2 => ("ppv2-resolve-ens", Btn::Ghost),
            R::Railgun => ("railgun-check-ens", Btn::Ghost),
            R::NativeSignerDefi => ("signer-defi-resolve-ens", Btn::Primary),
            _ => unreachable!(),
        };
        let busy = panel.state.ens_resolve_gen.is_some();
        let lbl = if rail == R::Railgun {
            Format::pick(busy, "Checking Tor…", "Check .eth Linkability")
        } else {
            Format::pick(busy, "Resolving Tor…", "Resolve .eth Over Tor")
        };
        Btn::view(
            id,
            lbl,
            kind,
            !panel.policy.network_allowed || busy || self.is_any_break_ui_active(cx),
            move |t, cx| t.resolve_private_ens_over_tor(rail, cx),
            cx,
        )
    }

    fn resolve_private_ens_over_tor(&self, rail: PrivateFundsRailId, cx: &mut Context<Self>) {
        let name = with_window_state(cx, &self.window_id, |s| s.recipient_draft.trim().to_owned());
        if name.is_empty() || !name.to_ascii_lowercase().ends_with(".eth") {
            return self.pf_update(cx, |s| {
                s.set_error("Enter a .eth name in the target input field to resolve over Tor.");
            });
        }
        let req = name.clone();
        self.pf_update(cx, |s| {
            s.set_status(format!("Resolving {name} strictly over isolated Tor…"))
        });
        self.pf_spawn_bg(
            true,
            |s| &mut s.ens_resolve_gen,
            |s| s.set_error("Unlock Private Funds and connect to the Tor proxy before resolving an ENS name."),
            move |s| s.resolve_ens_over_tor(&req),
            move |_, s, res, ok| {
                if !ok || !s.recipient_draft.trim().eq_ignore_ascii_case(&name) {
                    return false;
                }
                match res {
                    Ok(r) => {
                        if let Some(ref addr) = r.address {
                            s.ppv2.ens_resolved = Some((r.name.clone(), addr.clone()));
                            if rail == PrivateFundsRailId::Railgun {
                                let linked = s.runtime.public_address.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(addr));
                                s.preview.railgun_self_link_warning = Some(if linked {
                                    format!(
                                        "SELF-LINK WARNING: {} resolves to your opened deposit \
                                         EOA ({addr}). Use a separate recipient.",
                                        r.name
                                    )
                                } else {
                                    format!(
                                        "Verified over isolated Tor: {} → {addr} \
                                         (no match with opened deposit EOA).",
                                        r.name
                                    )
                                });
                            }
                            s.set_status(format!("Resolved {} → {addr} over isolated Tor.", r.name));
                        } else {
                            s.ppv2.ens_resolved = None;
                            s.set_error(format!("ENS {} returned no EVM address record over Tor.", r.name));
                        }
                        s.ens_last_result = Some(r);
                    }
                    Err(e) => {
                        if rail == PrivateFundsRailId::Railgun {
                            s.preview.railgun_self_link_warning = Some(e.to_string());
                        }
                        s.set_error(e.to_string());
                    }
                }
                true
            },
            cx,
        );
    }

    fn reveal_railgun_viewing_key_live(&mut self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !funds_session_open(&live) {
            return;
        }
        let wid = self.window_id.clone();
        let req = with_window_state(cx, &wid, |s| {
            if s.preview.railgun_viewing_key_revealed.is_some() {
                wipe_opt_secret(&mut s.preview.railgun_viewing_key_revealed);
                s.set_status("RAILGUN viewing key hidden and wiped from RAM.");
                return None;
            }
            let seq = s.next_async_seq();
            s.preview.railgun_vk_busy_gen = Some(seq);
            s.set_status("Confirm your identity to reveal the RAILGUN 0zk viewing key…");
            Some((s.ui_generation, seq))
        });
        let Some((ui_gen, seq)) = req else {
            scrub_owned_clipboard_if_matching(cx, &wid, None, &self.service);
            return cx.notify();
        };
        cx.notify();
        let prompt = "Confirm it is you to export your RAILGUN 0zk viewing key.".into();
        let fence = (live.service_generation, live.policy_epoch, false);
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if s.ui_generation == ui_gen && s.preview.railgun_vk_busy_gen == Some(seq) {
                        s.preview.railgun_vk_busy_gen = None;
                        if ok {
                            s.set_error(msg);
                        }
                    }
                });
            },
            move |_, now_opt, cx| {
                let ok = with_window_state(cx, &wid, |s| {
                    let cur = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.preview.railgun_vk_busy_gen == Some(seq);
                    if !cur && s.preview.railgun_vk_busy_gen == Some(seq) {
                        s.preview.railgun_vk_busy_gen = None;
                    }
                    cur
                });
                cx.notify();
                ok
            },
            |svc, pres| {
                svc.reveal_railgun_viewing_key(&pres)
                    .map(ZeroizingText::new)
            },
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if s.preview.railgun_vk_busy_gen != Some(seq) { return; }
                    s.preview.railgun_vk_busy_gen = None;
                    if !ok || s.ui_generation != ui_gen { return; }
                    match res {
                        Ok(mut vk) => {
                            s.preview.railgun_viewing_key_revealed = Some(vk.take());
                            s.set_status("RAILGUN viewing key revealed in volatile RAM (wipes on hide/lock/switch).");
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn panel_activity(&self, st: &PrivateFundsUiState, cx: &mut Context<Self>) -> AnyElement {
        const PAGE: usize = 16;
        let mode = self.break_ui_mode(cx);
        use super::state::ActivityLoad::*;
        let saved = match &st.activity.load {
            _ if mode != BreakUiMode::Normal => Arc::default(),
            Ready(rows) => rows.clone(),
            Failed => {
                let act = ("pf-activity-retry", "Retry", Btn::Ghost, false);
                return Row::view_action(
                    "Couldn’t read wallet activity",
                    "Check the wallet connection.",
                    act,
                    |v, cx| v.pf_update(cx, |s| s.activity.load = Idle),
                    cx,
                );
            }
            Idle | Reading(_) => {
                if matches!(st.activity.load, Idle) {
                    self.load_wallet_activity(st, cx);
                }
                return UiSurface::quiet("Reading activity…", cx).into_any_element();
            }
        };
        let previews: Vec<_> = rail_rows_for_mode_with_live(st, st.active_rail, mode, &[])
            .into_iter()
            .map(|row| ActivityEntry {
                source: "Previews",
                network: "Local",
                updated: String::new(),
                row,
            })
            .collect();
        let (query, filter) = (
            st.filter_query.trim().to_ascii_lowercase(),
            st.activity.filter,
        );
        let matches = move |e: &&ActivityEntry| {
            (filter.is_empty() || filter == e.source) && e.row.matches(&query)
        };
        let entries: Vec<_> = saved.iter().chain(&previews).filter(&matches).collect();
        let (count, pages) = (entries.len(), entries.len().div_ceil(PAGE).max(1));
        let page = st.activity.page.min(pages - 1);
        let rows = entries
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|e| {
                let mut r = e.row.clone();
                if !e.updated.is_empty() {
                    r.secondary = format!("{} · {}", e.updated, r.secondary);
                }
                r
            })
            .collect();
        let mut actions = UiSurface::bar()
            .child(self.state_button(
                "pf-activity-refresh",
                "Refresh",
                mode != BreakUiMode::Normal,
                |s| s.activity.load = Idle,
                cx,
            ))
            .child(Btn::view(
                "pf-activity-export",
                "Export redacted CSV",
                Btn::Ghost,
                mode != BreakUiMode::Normal || count == 0,
                move |t, cx| {
                    t.export_wallet_activity(
                        activity_csv(saved.iter().chain(&previews).filter(&matches)),
                        cx,
                    )
                },
                cx,
            ));
        for (lbl, target) in [
            ("Previous", page.saturating_sub(1)),
            ("Next", (page + 1).min(pages - 1)),
        ] {
            actions = actions.child(Btn::view(
                format!("pf-activity-{lbl}"),
                lbl,
                Btn::Ghost,
                target == page,
                move |t, cx| {
                    t.pf_update(cx, |s| {
                        s.activity.page = target;
                        s.rail_list_scroll = UniformListScrollHandle::new();
                    })
                },
                cx,
            ));
        }
        let filters = [
            ("", "All"),
            ("Reviews", "Reviews"),
            ("Transactions", "Transactions"),
            ("Previews", "Previews"),
        ];
        let tabs = choice_bar(
            "pf-activity-filter",
            filter,
            &filters,
            &self.window_id,
            |s, f| {
                s.activity.filter = f;
                s.activity.page = 0;
                s.rail_list_scroll = UniformListScrollHandle::new();
            },
            cx,
        );
        UiSurface::col()
            .child(tabs)
            .child(
                PageHeader::new(format!("{count} matches · Page {} of {pages}", page + 1))
                    .compact()
                    .subtitle(
                        "Latest 64 reviews plus transactions and local previews. Export omits \
                         addresses, hashes and memos.",
                    )
                    .right(actions)
                    .render(cx),
            )
            .child(self.render_virtualized_rail_rows(
                st,
                "Activity",
                "No matching activity",
                rows,
                cx,
            ))
            .into_any_element()
    }

    fn quote_choice<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        active: T,
        opts: &[(T, &'static str)],
        set: fn(&mut PrivateFundsUiState, T),
        cx: &Context<Self>,
    ) -> Div {
        let (wid, weak) = (self.window_id.clone(), cx.weak_entity());
        SectionTabs::choices(id, opts, active, move |val, _, cx| {
            with_window_state(cx, &wid, |s| {
                set(s, val);
                s.discard_quote();
            });
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
    }

    fn panel_wallet_quote(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> AnyElement {
        use BridgeAsset::{BaseUsdc, EthereumEth, TempoUsdce};
        let st = panel.state;
        let (fixture, ai) = (
            self.service.is_fixture_mode(),
            st.overview_tab == OverviewTab::FundAi,
        );
        let live_swap = !ai && !fixture;
        let mut assets = [BaseUsdc, EthereumEth, TempoUsdce].map(|a| (a, a.short_label()));
        if live_swap {
            assets[1].1 = "Ethereum WETH";
        }
        let providers = [
            (EthereumEth, "zkAPI"),
            (BaseUsdc, "Venice"),
            (TempoUsdce, "Boundless"),
        ];
        let (src, dst) = (st.quote_source, st.quote_target);
        let decimals = src.relay_decimals() as u8;
        let prec = if fixture { decimals } else { decimals.min(8) };
        let amount = parse_positive_decimal_units(&st.amount_draft, prec);
        let recip = if st.recipient_draft.trim().is_empty() && ai {
            Ok(None)
        } else {
            parse_nonzero_evm_addr(&st.recipient_draft).map(Some)
        };
        let self_addr = st
            .runtime
            .public_address
            .as_ref()
            .is_some_and(|o| o.eq_ignore_ascii_case(st.recipient_draft.trim()));
        let hint = if !panel.policy.network_allowed {
            Some(panel.policy.headline.as_str())
        } else if !fixture && self.break_ui_mode(cx) != BreakUiMode::Normal {
            Some("Leave the preview to request a wallet quote.")
        } else if !fixture && st.runtime.chain_id != Some(src.chain_id()) {
            Some("Open the source wallet in Vault & Seed.")
        } else if !ai && fixture && src == dst {
            Some("Choose different assets for the swap.")
        } else if amount.is_err() {
            Some(Format::pick(
                prec == 8,
                "Enter a positive amount with up to eight decimal places.",
                "Enter a positive amount in the source asset’s units.",
            ))
        } else if recip.is_err() {
            Some("Enter a valid, nonzero Ethereum address. Check mixed-case spelling.")
        } else if ai && !fixture && self_addr {
            Some("Use the provider’s deposit address or leave it blank.")
        } else {
            None
        };
        let (to, route, dst_chain, dst_sym) = if live_swap {
            let to_base = !st.swap_to_eth;
            let bar = self.quote_choice(
                "pf-quote-target",
                to_base,
                &[(true, "Base WETH"), (false, "Ethereum USDC")],
                |s, b| s.swap_to_eth = !b,
                cx,
            );
            if to_base {
                (bar, "Base WETH".into(), 8453, "WETH")
            } else {
                (bar, "Ethereum USDC".into(), 1, "USDC")
            }
        } else {
            let targets = if ai { &providers } else { &assets };
            let Some((_, dest)) = targets.iter().find(|(a, _)| *a == dst) else {
                return UiSurface::quiet("Destination unavailable.", cx).into_any_element();
            };
            let bar = self.quote_choice(
                "pf-quote-target",
                dst,
                targets,
                |s, a| s.quote_target = a,
                cx,
            );
            let route = if ai {
                format!("{dest} ({})", dst.short_label())
            } else {
                dst.short_label().to_owned()
            };
            (bar, route, dst.chain_id(), dst.symbol())
        };
        let source = Format::pick(live_swap && src == EthereumEth, "WETH", src.symbol());
        let slip = st.slippage_bps;
        let req = PrivateQuoteRequest {
            source_chain_id: src.chain_id(),
            source_token_symbol: source,
            source_amount_decimal: amount
                .map(|u| format_exact_decimal(u, prec, true))
                .unwrap_or_default(),
            destination_chain_id: dst_chain,
            destination_token_symbol: dst_sym,
            max_slippage_bps: slip as u32,
            recipient_address: recip.unwrap_or_default(),
        };
        let title = Format::pick(ai, "Fund AI", "Swap assets");
        let disp_t = req
            .recipient_address
            .clone()
            .unwrap_or_else(|| "No provider deposit address".into());
        let amt_s = format!(
            "{} {} {source} → {route} · Max slippage {}.{:02}%",
            req.source_amount_decimal,
            src.chain_name(),
            slip / 100,
            slip % 100
        );
        let mut spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Overview,
            Format::pick(ai, "preview.fund_ai", "preview.swap"),
            title,
            (src.chain_id(), true),
            disp_t,
            amt_s,
            "Preview only. No signature or transfer.",
        );
        spec.token = Some((source.into(), decimals));
        let from = self.quote_choice(
            "pf-quote-source",
            src,
            if fixture { &assets[..] } else { &assets[..2] },
            |s, a| s.quote_source = a,
            cx,
        );
        let slip_bar = self.quote_choice(
            "pf-quote-slip",
            slip,
            &[(30, "0.3%"), (50, "0.5%"), (100, "1%"), (200, "2%")],
            |s, bps| s.slippage_bps = bps,
            cx,
        );
        let input = input_strip(self.input_fields(
            st,
            ("pf-quote-edit", "Enter amount and address"),
            &[
                ("pf-quote-amount", 120., |i| &i.amount),
                ("pf-quote-address", 180., |i| &i.recipient),
            ],
            cx,
        ));
        let review = Btn::v_primary(
            "pf-quote-preview",
            Format::pick(fixture, "Review request", "Preview quote"),
            hint.is_some() || st.wallet_views.pending.is_some(),
            move |t, cx| {
                t.stage_rail_clear_sign(spec.clone(), None, cx);
                if !fixture {
                    let r = req.clone();
                    t.load_wallet_view(
                        WalletRead::Quote,
                        move |s| {
                            if ai {
                                s.private_ai_fund_quote(r)
                            } else {
                                s.private_swap_quote(r)
                            }
                        },
                        |s, q| s.wallet_views.quote = Some(q),
                        cx,
                    );
                }
            },
            cx,
        );
        let note = if fixture {
            "Fixture preview. No funds move."
        } else if live_swap && src.chain_id() == dst_chain {
            "Mainnet preview only. CoW receives the recipient address to price this swap."
        } else {
            "Mainnet preview only. No signature or transfer."
        };
        FormPageBuilder::new("pf-quote-panel")
            .section_sub("pf-quote", title, note, cx)
            .sub("From", "", from, cx)
            .sub(Format::pick(ai, "Provider", "To"), route, to, cx)
            .sub("Max slippage", "", slip_bar, cx)
            .row(input)
            .sub(
                Format::pick(ai, "Optional provider address", "Recipient address"),
                hint.unwrap_or("Editing any field cancels the preview."),
                review,
                cx,
            )
            .finish(cx)
            .into_any_element()
    }

    fn review_rail_website(&self, url: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let sess = self
            .service
            .snapshot()
            .ok()
            .filter(|s| {
                funds_session_open(s)
                    && !self.is_any_break_ui_active(cx)
                    && !self.service.is_fixture_mode()
            })
            .map(|s| (s.service_generation, s.policy_epoch));
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let owner = owner.clone();
            let open = Btn::of(
                "private-site-open",
                "Open Browser",
                Btn::Primary,
                sess.is_none(),
                move |_, w, cx| {
                    w.close_dialog(cx);
                    let ok = owner
                        .read_with(cx, |ws, cx| {
                            !ws.is_any_break_ui_active(cx)
                                && sess.is_some_and(|(g, e)| !ws.pf_posture_stale(g, e))
                        })
                        .unwrap_or(false);
                    if ok {
                        cx.open_url(url);
                    }
                },
            );
            let cancel = Btn::act("private-site-cancel", "Cancel", Btn::Ghost, |_, w, cx| {
                w.close_dialog(cx)
            });
            let msg = Format::pick(
                sess.is_some(),
                "Your browser will connect directly outside Cloak.",
                "Browser access is unavailable in this mode.",
            );
            ConfirmSheet::dialog(dialog, "Open external link?", 420.0)
                .child(UiSurface::quiet(msg, cx))
                .child(UiSurface::selectable_text("private-site-url", url, cx))
                .footer(Btn::pair(cancel, open))
        });
    }

    fn panel_overview(
        &self,
        panel: RailPanel<'_>,
        funds: &FundsStore,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, mode) = (panel.state, self.break_ui_mode(cx));
        let h = st.privacy_shield_hidden || panel.session.locked;
        let mut pos = Vec::new();
        match mode {
            BreakUiMode::One => pos.push(Row::kv_sub(
                "Preview Shielded Vault (1)",
                "Dev /break-ui single-item fixture · Holds: 0.00",
                mask_if_shielded("1.00 USDC", h),
                cx,
            )),
            BreakUiMode::WorstCase => {
                let n = Format::end_truncate(
                    "aleksandra-wisniewska-kowalczyk-safe-v141-treasury.eth",
                    44,
                );
                pos.push(Row::kv_sub(
                    n,
                    "Dev /break-ui stress · Holds: 999,999.999999 USDC",
                    mask_if_shielded("999,999,999.999999 USDC", h),
                    cx,
                ));
            }
            _ if mode == BreakUiMode::Empty || funds.positions.is_empty() => {
                let sub = Format::pick(
                    mode == BreakUiMode::Empty,
                    "Zero custody positions synced.",
                    "No custody positions synced yet.",
                );
                pos.push(Row::kv_sub(
                    "Observed Local Positions",
                    sub,
                    mask_if_shielded("—", h),
                    cx,
                ));
            }
            _ => {
                for (ix, p) in funds.positions.iter().enumerate() {
                    let obs = p
                        .observed
                        .format_with_unit(panel.session.display_locale)
                        .unwrap_or_else(|_| p.observed.atomic_decimal.clone());
                    let holds = p.total_unresolved_holds().map_or_else(
                        |_| "—".into(),
                        |v| format_exact_decimal(v, p.observed.decimals, true),
                    );
                    let title = format!(
                        "{} · Holds: {}",
                        p.observed_source,
                        mask_if_shielded(&holds, h)
                    );
                    pos.push(readout_row(
                        format!("pf-overview-pos-{ix}"),
                        title,
                        mask_if_shielded(&p.account_id, h),
                        mask_if_shielded(&obs, h),
                        cx,
                    ));
                }
            }
        }
        if mode == BreakUiMode::Normal
            && let Some(a) = &st.runtime.public_address
            && let Ok(v) = parse_nonzero_evm_addr(a)
        {
            pos.push(self.render_receive_qr_row(
                "overview-wallet-eoa",
                "Opened EVM Custody Address QR",
                &v,
                panel,
                cx,
            ));
        }
        for (name, status) in [
            ("EVM wallet", &st.runtime.all.wallet_sidecar),
            ("Zcash wallet", &st.runtime.all.zcash_sidecar),
        ] {
            let lbl = match status {
                Some(s) if s.staged && s.verified => {
                    Format::pick(s.running, "Running · Verified", "Staged · Verified")
                }
                _ => "Not connected",
            };
            let detail = status
                .as_ref()
                .map_or("Refresh to check the wallet.", |s| &s.detail);
            pos.push(Row::kv_sub(name, detail, lbl, cx));
        }
        let summary_val = match mode {
            BreakUiMode::Empty => "0 positions".into(),
            BreakUiMode::One => "1 preview position".into(),
            BreakUiMode::WorstCase => "999,999,999.999999 USDC".into(),
            BreakUiMode::Huge => "1,284 entries / rail".into(),
            _ => Format::plural(
                funds.positions.len(),
                "observed position",
                "observed positions",
            ),
        };
        let pins = self.command_wheel_state(cx).pinned_sphere_apps;
        let mut rails = PrivateFundsRailId::RAILS_ONLY.to_vec();
        rails.sort_by_key(|&r| private_rail_pin_key(r, &pins).is_none());
        let mut cards = Vec::with_capacity(rails.len());
        for rail in rails {
            let spec = rail.spec();
            let key = private_rail_pin_key(rail, &pins)
                .cloned()
                .unwrap_or_else(|| format!("private.{}", rail.key()));
            let base = UiSurface::card(format!("private-card-{}", rail.key()), cx)
                .min_h(px(140.))
                .p(px(14.))
                .gap(px(10.))
                .hover(|el| {
                    el.bg(cx.theme().muted)
                        .border_color(cx.theme().primary.opacity(0.35))
                });
            let open_spec = (format!("overview-open-{}", rail.key()), "Open");
            let (card, actions) = gallery::card(
                base,
                cx.weak_entity(),
                (&pins, key),
                spec.short_label,
                open_spec,
                cx,
                move |t, w, cx| t.open_rail(rail, w, cx),
            );
            let site = rail_website(rail).map(|url| {
                let on_site = cx.listener(move |t, _, w, cx| {
                    cx.stop_propagation();
                    t.review_rail_website(url, w, cx);
                });
                gallery::icon(
                    format!("private-website-{}", rail.key()),
                    format!("Review {} website", spec.short_label),
                    LucideIcon::ArrowUpRight,
                )
                .on_click(on_site)
            });
            let (badge, tone, detail, _) = self.rail_status(st, rail);
            let head = PageHeader::new(spec.short_label)
                .compact()
                .mark(private_rail_mark(rail, 22., cx))
                .right(StatusPill::label(badge, tone, cx))
                .render(cx);
            let tile = card
                .child(head)
                .child(UiSurface::quiet(spec.summary, cx))
                .child(actions.mt_auto().justify_end().children(site))
                .tooltip(move |w, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                });
            let hay = format!(
                "{} {} {} {} {badge}",
                spec.title, spec.short_label, spec.summary, spec.network_label
            )
            .to_lowercase();
            cards.push((hay, tile));
        }
        let bkp = match &st.preview.seal_backup_gate {
            SealBackupGate::VerifiedByBinary { .. } => "Binary Verified",
            SealBackupGate::ExportedUnverified { .. } => "Exported · Unverified",
            SealBackupGate::NotExported => "Not verified",
        };
        let probing = st.runtime.status_gen.is_some();
        let dis = probing
            || st.sync.locked
            || st.sync.offline
            || st.sync.profile == Some(SecurityProfile::LocalOnly);
        let refresh = Btn::view(
            "private-refresh-rails-status",
            Format::pick(probing, "Refreshing…", "Refresh wallet status"),
            Btn::Ghost,
            dis,
            Self::refresh_private_rails_runtime_status,
            cx,
        );
        let metrics = [
            MetricItem::new(
                "Observed Custody Summary",
                mask_if_shielded(&summary_val, h),
            )
            .subtitle("From local wallet records")
            .primary(),
            MetricItem::new("SEAL Backup Gate", bkp).subtitle("0600 encrypted archive"),
        ];
        let gallery = CatalogWorkbench::new(
            [
                "private-rail-filter",
                "private-overview-rails",
                "private-rail-empty",
                "private-rail-clear",
            ],
            [
                "Filter private rails",
                "Clear Filter",
                "No Matching Private Rails",
                "Try a name, network or status.",
            ],
            panel.session.service_generation,
            (240., 460., 12.),
            cards,
        )
        .trailing("Switching rails locks Cloak and clears copied wallet data.");
        FormPageBuilder::new("pf-overview-panel")
            .gap(12.)
            .metrics(metrics, cx)
            .standalone(gallery, cx)
            .standalone(
                PageHeader::new("Wallet details")
                    .compact()
                    .right(refresh)
                    .render(cx),
                cx,
            )
            .bare_section("private-overview-positions", cx)
            .rows(pos)
            .finish(cx)
    }

    fn panel_ppv2(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let st = panel.state;
        let (net, chain) = (panel.policy.network_allowed, st.ppv2.chain);
        let (cid, is_main) = ppv2_chain_meta(chain);
        let amt_res = parse_positive_decimal_units(&st.amount_draft, 6);
        let norm = st
            .recipient_draft
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let addr_res = match st.ppv2.ens_resolved.as_ref() {
            Some((n, a)) if n == &norm => parse_nonzero_evm_addr(a),
            _ => parse_nonzero_evm_addr(&st.recipient_draft),
        };
        let target = addr_res.as_deref().unwrap_or("");
        let amt_disp = amt_res
            .as_ref()
            .map(|u| format!("{} USDC", format_exact_decimal(*u, 6, true)))
            .unwrap_or_default();
        let mk = |op, head, note| {
            RailClearSignSpec::simple(
                PrivateFundsRailId::PrivacyPoolsV2,
                op,
                head,
                (cid, is_main),
                target,
                amt_disp.clone(),
                note,
            )
            .live_token("USDC", 6)
        };
        let shield = mk(
            "ppv2.deposit",
            format!("Privacy Pools v2 Shield ({chain})"),
            "Public deposit enters 0xbow Privacy Pool over isolated Tor.",
        );
        let exit = mk(
            "ppv2.relayed_withdraw",
            format!("Privacy Pools v2 Relayed Withdraw ({chain})"),
            "Relayed exit avoids paying gas from your public EOA.",
        );
        let session = st.runtime.all.wallet_session;
        let conn = st.runtime.chain_id == Some(cid)
            && st.wallet_sidecar_ready()
            && st.runtime.public_address.is_some()
            && session.is_some();
        let live = !self.service.is_fixture_mode() && !self.is_any_break_ui_active(cx);
        let ready = st.ppv2.readiness.as_ref();
        let busy = st.wallet_views.pending.is_some()
            || st.cs.dispatch_gen.is_some()
            || st.runtime.status_gen.is_some();
        let max_note = ready.and_then(|r| r.max_spendable_note_by_asset.get("USDC"));
        let above = max_note
            .and_then(|m| parse_positive_decimal_units(m, 6).ok())
            .zip(amt_res.as_ref().ok())
            .is_some_and(|(l, a)| *a > l);
        let (shield_ok, exit_ok, hint) =
            ppv2_readiness_hint(panel, live, conn, busy, addr_res.is_ok(), above, ready);
        let mut target_hint = hint.to_owned();
        if live && let Some(r) = ready {
            if !r.trees_loaded_in_memory {
                target_hint += " Sync pool to reload Merkle trees before proving.";
            }
            if !st.privacy_shield_hidden
                && let Some(m) = max_note
            {
                target_hint += &format!(" Single-note limit: {m} USDC before fees.");
            }
        }
        if let Err(e) = &amt_res {
            target_hint += &format!(" {e}");
        } else if addr_res.is_err() && exit_ok {
            target_hint += " Enter a valid 0x recipient to unshield.";
        }
        let prove_ok = ready
            .is_some_and(|r| r.worker_available && r.artifacts_ready && r.trees_loaded_in_memory);
        let can_stage = shield_ok
            && amt_res.is_ok()
            && (!live || (prove_ok && !st.ppv2.unknown_outcome_pending));
        let can_exit = can_stage && exit_ok && addr_res.is_ok();
        let syncing = matches!(st.wallet_views.pending, Some((WalletRead::Pool, _)));
        let pool_sub = if !net {
            panel.policy.headline.clone()
        } else if !live {
            "Preview only. Presets fill the deposit amount.".into()
        } else if st.privacy_shield_hidden {
            "Select Show Balances to sync the pool.".into()
        } else if !conn {
            format!("Open your {chain} wallet in Vault & Seed.")
        } else if let Some(stats) = &st.wallet_views.pool {
            super::models::pool_summary(stats)
        } else {
            "Sync to check pool activity. Event counts can include repeat deposits.".into()
        };
        let mut presets = UiSurface::bar();
        if live {
            presets = presets.child(Btn::view(
                "ppv2-sync",
                Format::pick(syncing, "Syncing…", "Sync pool"),
                Btn::Ghost,
                !net || !conn || st.privacy_shield_hidden || busy,
                move |t, cx| {
                    if let Some(sess) = session {
                        t.load_wallet_view(
                            WalletRead::Pool,
                            move |s| s.sync_privacy_pool(cid, sess),
                            |s, (st, r)| {
                                s.wallet_views.pool = Some(st);
                                s.apply_pool_readiness(r);
                            },
                            cx,
                        );
                    }
                },
                cx,
            ));
        }
        for amt in ["100", "500", "1000", "5000"] {
            let mut dep = shield.clone();
            let amt_label = format!("{amt} USDC");
            dep.amount_display = amt_label.clone();
            presets = presets.child(Btn::of(
                format!("ppv2-amount-{amt}"),
                amt_label,
                Btn::Ghost,
                !net || (!conn && live) || busy,
                cx.listener(move |t, _, w, cx| {
                    ensure_window_inputs(w, cx, &t.window_id);
                    let inp = with_window_state(cx, &t.window_id, |s| {
                        s.invalidate_clear_sign("Deposit amount changed.");
                        s.amount_draft = amt.into();
                        s.inputs.as_ref().map(|i| i.amount.clone())
                    });
                    if let Some(i) = inp {
                        i.update(cx, |i, cx| i.set_value(amt, w, cx));
                    }
                    if !live && !dep.target_address.is_empty() {
                        t.stage_rail_clear_sign(dep.clone(), None, cx);
                    }
                    cx.notify();
                }),
            ));
        }
        let installed = self
            .host_readonly
            .read(cx)
            .host
            .offline_packs
            .iter()
            .any(|p| {
                p.id == "anon_funds_ppv2" && p.total_files > 0 && p.installed_files >= p.total_files
            });
        let ens_val = st.ppv2.ens_resolved.as_ref().map_or_else(
            || "Bulk-only ASP; .eth lookups route strictly over Tor.".into(),
            |(n, a)| format!("Resolved {n} → {a}"),
        );
        let mut rows = vec![
            self.rail_runtime_status_row(st, cx),
            Row::sub(format!("{chain} pool"), pool_sub, presets, cx),
            Row::sub(
                "Runtime Pack (anon_funds_ppv2)",
                "Check the files on disk against the SHA-256 manifest.",
                self.verify_button(
                    "ppv2-check-pack",
                    (
                        "Pack Verified",
                        Format::pick(installed, "Installed · Verify Pack", "Verify Pack On Disk"),
                    ),
                    (st.ppv2.pack_verified, Btn::Ghost, !net),
                    |t| t.verify_pack("anon_funds_ppv2"),
                    |s, ok| s.ppv2.pack_verified = ok,
                    cx,
                ),
                cx,
            ),
            Row::selectable(
                "ppv2-ens-resolved-text",
                "Tor .eth ENS & ASP Screening",
                ens_val,
                st.ppv2.ens_resolved.is_some(),
                self.ens_btn(panel, cx),
                cx,
            ),
            input_strip(self.input_fields(
                st,
                ("ppv2-edit-inputs", "USDC amount and exit recipient"),
                &[
                    ("ppv2-amount-input", 116., |i| &i.amount),
                    ("ppv2-target-input", 160., |i| &i.recipient),
                ],
                cx,
            )),
            Row::selectable(
                "ppv2-target-hint-text",
                format!("Shield / Relayed Withdraw ({chain} · Chain {cid})"),
                target_hint,
                addr_res.is_ok(),
                Btn::pair(
                    self.stage_btn(
                        "ppv2-stage-shield",
                        "Review Shield",
                        Btn::Primary,
                        !can_stage,
                        shield,
                        cx,
                    ),
                    self.stage_btn(
                        "ppv2-stage-withdraw",
                        "Review Unshield",
                        Btn::Ghost,
                        !can_exit,
                        exit,
                        cx,
                    ),
                ),
                cx,
            ),
        ];
        if let Ok(ref addr) = addr_res {
            rows.push(self.render_receive_qr_row(
                "ppv2-target",
                format!("Target Address QR ({chain})"),
                addr,
                panel,
                cx,
            ));
        }
        for id in ready
            .filter(|_| live)
            .into_iter()
            .flat_map(|r| &r.in_flight_op_ids)
        {
            let op = id.clone();
            rows.push(Row::view_action(
                "Pending wallet operation",
                id.clone(),
                (
                    format!("ppv2-reconcile-{id}"),
                    "Reconcile Pending",
                    Btn::Primary,
                    !net || busy || !conn,
                ),
                move |t, cx| t.read_pool_status(Some(op.clone()), cx),
                cx,
            ));
        }
        let chains = ["Base", "Ethereum", "Sepolia"].map(|c| (c, c));
        let bar = choice_bar(
            "ppv2-chain",
            chain,
            &chains,
            &self.window_id,
            |s, c| {
                if s.ppv2.chain != c {
                    s.ppv2.chain = c;
                    s.select_import_chain(ppv2_chain_meta(c).0);
                    s.clear_pool();
                    s.invalidate_clear_sign("Privacy Pools v2 network changed — re-stage review.");
                }
            },
            cx,
        );
        FormPageBuilder::new("ppv2-panel")
            .gap(12.)
            .standalone(bar, cx)
            .when(live && st.ppv2.unknown_outcome_pending, |b| {
                b.banner(
                    NoticeTone::SecurityOrange,
                    "Wallet operation needs checking",
                    Some("Refresh and check Activity before sending again.".into()),
                    cx,
                )
            })
            .bare_section("ppv2-status-group", cx)
            .rows(rows)
            .finish(cx)
    }

    fn panel_railgun(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let st = panel.state;
        let busy = st.preview.railgun_vk_busy_gen.is_some();
        let blk = busy
            || self.is_any_break_ui_active(cx)
            || panel.session.locked
            || panel.session.offline_session_enforced
            || panel.session.security_profile == SecurityProfile::LocalOnly;
        let rev = st.preview.railgun_viewing_key_revealed.is_some();
        let rev_btn = Btn::view(
            "railgun-reveal-vk",
            Format::pick(
                busy,
                "Authorizing…",
                Format::pick(rev, "Hide Key", "Reveal Viewing Key"),
            ),
            Btn::Ghost,
            blk,
            Self::reveal_railgun_viewing_key_live,
            cx,
        );
        let vk_ctrls = if rev {
            let copy = CopySecretButton::ephemeral(
                "railgun-copy-vk",
                "Copy (Auto-Scrub)",
                false,
                blk,
                cx.listener(|t, _, _, cx| {
                    let wid = t.window_id.clone();
                    if let Some(sec) = with_window_state(cx, &wid, |s| {
                        s.preview
                            .railgun_viewing_key_revealed
                            .clone()
                            .map(ZeroizingText::new)
                    }) {
                        copy_owned_secret_to_clipboard(cx, &wid, &t.service, &sec);
                        t.pf_update(cx, |s| {
                            s.set_status(
                                "Copied RAILGUN viewing key (auto-scrubs in 30s or on hide/lock).",
                            )
                        });
                    }
                }),
            );
            Btn::pair(copy, rev_btn).into_any_element()
        } else {
            rev_btn.into_any_element()
        };
        let ens_msg = st
            .preview
            .railgun_self_link_warning
            .clone()
            .unwrap_or_else(|| {
                "Checks .eth targets against opened deposit EOA strictly over Tor.".into()
            });
        let vk_msg = st
            .preview
            .railgun_viewing_key_revealed
            .as_ref()
            .map_or_else(
                || "Hidden by default; clears immediately on hide or teardown.".into(),
                |vk| format!("Active key (clears on hide/lock/switch): {vk}"),
            );
        FormPageBuilder::new("railgun-panel")
            .gap(12.)
            .banner(
                NoticeTone::SecurityOrange,
                "Mainnet Lock Banner — Per-Transaction Opt-In Required",
                Some(
                    "Ethereum, Arbitrum, and Polygon broadcasts require explicit Clear-Sign opt-in."
                        .into(),
                ),
                cx,
            )
            .bare_section("railgun-controls", cx)
            .row(self.rail_runtime_status_row(st, cx))
            .row(input_strip(self.input_fields(
                st,
                ("railgun-edit-ens-input", "Enter .eth Target Name…"),
                &[("railgun-ens-input", 180., |i| &i.recipient)],
                cx,
            )))
            .row(Row::selectable(
                "railgun-ens-diag",
                "ENS Self-Linkability Guard",
                ens_msg,
                st.ppv2.ens_resolved.is_some(),
                self.ens_btn(panel, cx),
                cx,
            ))
            .row(Row::selectable(
                "railgun-viewing-key-readout",
                "Viewing Key Export (Owner Presence)",
                vk_msg,
                rev,
                vk_ctrls,
                cx,
            ))
            .finish(cx)
    }

    fn panel_zcash(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let (st, net_blk) = (panel.state, !panel.policy.network_allowed);
        let (bal, sync) = match self.break_ui_mode(cx) {
            BreakUiMode::WorstCase => (
                format_zatoshis_exact(2_100_000_000_000_000),
                "3,184,220 / 3,184,500 (99%)".into(),
            ),
            BreakUiMode::One => (format_zatoshis_exact(100_000_000), "1 / 1 (100%)".into()),
            BreakUiMode::Empty => ("—".into(), "—".into()),
            _ if st.runtime.zcash_unified_address.is_none() => ("—".into(), "Not connected".into()),
            _ if st.runtime.zcash_tip_height == 0
                || st.runtime.zcash_synced_height != st.runtime.zcash_tip_height =>
            {
                ("— (awaiting sync)".into(), "Awaiting sync".into())
            }
            _ => (
                format_zatoshis_exact(st.runtime.zcash_spendable_zatoshis),
                format!(
                    "{} / {} (100%)",
                    st.runtime.zcash_synced_height, st.runtime.zcash_tip_height
                ),
            ),
        };
        let pend = &st.runtime.zcash_unknown_outcome_txs;
        const DIRS: &[&str] = &["zcash", "packs/anon_funds_zcash", "binaries", ""];
        let rec_dis = net_blk
            || pend.is_empty()
            || st.wallet_views.pending.is_some()
            || st.runtime.zcash_unified_address.is_none()
            || self.service.is_fixture_mode()
            || self.is_any_break_ui_active(cx);
        let ua = (!self.is_any_break_ui_active(cx))
            .then(|| st.runtime.zcash_unified_address.as_deref().map(str::trim))
            .flatten()
            .filter(|ua| {
                (48..=512).contains(&ua.len())
                    && ua.strip_prefix("utest1").is_some_and(|d| {
                        d.bytes()
                            .all(|b| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(&b))
                    })
            });
        let metrics = [
            MetricItem::new(
                "Orchard Spendable",
                mask_if_shielded(&bal, st.privacy_shield_hidden),
            )
            .subtitle("Exact zatoshis · zero transparent t-addresses")
            .primary(),
            MetricItem::new("Sync Height", sync).subtitle("Pinned cloak-zcash-wallet over Tor"),
        ];
        FormPageBuilder::new("zcash-panel")
            .gap(12.)
            .when(!pend.is_empty(), |b| {
                b.banner(
                    NoticeTone::SecurityOrange,
                    "Post-Broadcast Reconciliation Required",
                    Some(
                        format!(
                            "{}: reconcile before sending again to prevent double-spends.",
                            Format::plural(pend.len(), "pending tx", "pending txs")
                        )
                        .into(),
                    ),
                    cx,
                )
            })
            .metrics(metrics, cx)
            .bare_section("zcash-controls", cx)
            .row(self.rail_runtime_status_row(st, cx))
            .sub(
                "Sidecar Pack (anon_funds_zcash)",
                "Pinned binary; transparent t-addresses blocked.",
                self.verify_button(
                    "zcash-verify-pack",
                    ("Binary Verified", "Verify Sidecar Pack"),
                    (st.runtime.zcash_pack_installed, Btn::Ghost, net_blk),
                    |t| t.verify_sidecar("CLOAK_ZCASH_WALLET_BIN", "cloak-zcash-wallet", DIRS),
                    |s, ok| s.runtime.zcash_pack_installed = ok,
                    cx,
                ),
                cx,
            )
            .sub(
                "Isolated 24-Word Zcash Orchard Seed & Recovery",
                "Create, restore, or export encrypted 0600 Zcash backup behind fresh OS Owner Presence.",
                self.open_modal_btn(
                    "zcash-open-seed-recovery",
                    "Create / Restore 24-Word Seed…",
                    Btn::Ghost,
                    ActivePrivateModal::SeedRecovery,
                    cx,
                ),
                cx,
            )
            .view_action(
                "Note Recovery & Reconcile",
                "Unconditional teardown on Tor loss, Local only, or Offline.",
                (
                    "zcash-reconcile-pending",
                    Format::pick(
                        matches!(st.wallet_views.pending, Some((WalletRead::Reconcile, _))),
                        "Checking…",
                        "Reconcile Pending",
                    ),
                    Btn::Primary,
                    rec_dis,
                ),
                |t, cx| t.reconcile_private_rail_pending(PrivateFundsRailId::Zcash, None, cx),
                cx,
            )
            .when_some(ua, |b, ua| {
                b.row(self.render_receive_qr_row(
                    "zcash-unified-addr",
                    "Orchard Unified Receive Address QR",
                    ua,
                    panel,
                    cx,
                ))
            })
            .when(!pend.is_empty(), |b| {
                b.row(readout_row(
                    "zcash-pending-txids",
                    "Pending Unknown-Outcome Tx Hashes",
                    pend.join("\n"),
                    Format::plural(pend.len(), "txid", "txids"),
                    cx,
                ))
            })
            .finish(cx)
    }

    fn panel_seal(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let st = panel.state;
        let (bkp_lbl, bkp_sub) = match &st.preview.seal_backup_gate {
            SealBackupGate::NotExported => (
                "Verify On Disk",
                "Requires real pinned SEAL binary + encrypted 0600 archive (never simulated)."
                    .into(),
            ),
            SealBackupGate::ExportedUnverified { backup_path } => (
                "Verify Against Binary",
                format!("Unverified archive {backup_path}; requires real binary SHA-256 check."),
            ),
            SealBackupGate::VerifiedByBinary {
                backup_sha256_prefix,
                binary_sha256_prefix,
            } => (
                "Verified by Pinned Binary",
                format!("Archive {backup_sha256_prefix} verified by {binary_sha256_prefix}."),
            ),
        };
        let amt_el = match &st.inputs {
            Some(i) => div()
                .w(px(160.))
                .child(Input::new(&i.amount).id("seal-amount-input"))
                .into_any_element(),
            None => self.edit_inputs("seal-edit-amt", "Edit Sepolia Amount…", cx),
        };
        let amt_res = parse_positive_decimal_units(&st.amount_draft, 6);
        let fresh = st.preview.seal_quote_ready.is_some()
            && !st.preview.seal_quote_amount_snapshot.is_empty()
            && st.preview.seal_quote_amount_snapshot == st.amount_draft;
        let spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Seal,
            "seal.sepolia.deposit",
            "SEAL Sepolia Private Pool Deposit",
            (11_155_111, false),
            SEPOLIA_POOL,
            format!("{} USDC (Sepolia)", st.preview.seal_quote_amount_exact),
            "Public Sepolia deposit enters post-quantum SEAL pool over Tor.",
        );
        let plan_sub = st.preview.seal_quote_ready.clone().unwrap_or_else(|| {
            if st.amount_draft.trim().is_empty() {
                "Enter an exact Sepolia USDC amount (up to 6 decimals) to stage a plan.".into()
            } else if let Err(ref e) = amt_res {
                format!("Invalid amount: {e}")
            } else {
                "Preview stages a local dry-run plan; any amount edit invalidates it.".into()
            }
        });
        FormPageBuilder::new("seal-panel")
            .gap(12.)
            .banner(
                NoticeTone::SecurityOrange,
                Format::pick(
                    SEAL_MAINNET_AUDITED,
                    "SEAL Audited Build",
                    "Sepolia Testnet Preview — Mainnet Locked Off",
                ),
                Some(BACKUP_WARNING.into()),
                cx,
            )
            .bare_section("seal-core-group", cx)
            .row(self.rail_runtime_status_row(st, cx))
            .row(readout_row(
                "seal-pinned-contracts",
                "Pinned Sepolia Pool & RFQ Adapter (Chain 11155111)",
                format!("Pool {SEPOLIA_POOL}\nRFQ {SEPOLIA_RFQ_ADAPTER}"),
                "Zero ASPs",
                cx,
            ))
            .row(self.render_receive_qr_row(
                "seal-sepolia-pool",
                "Sepolia Pool Deposit Address QR",
                SEPOLIA_POOL,
                panel,
                cx,
            ))
            .row(Row::selectable(
                "seal-backup-receipt",
                "Verified-Binary Encrypted Backup Gate",
                bkp_sub,
                !matches!(st.preview.seal_backup_gate, SealBackupGate::NotExported),
                Btn::view(
                    "seal-verify-backup",
                    bkp_lbl,
                    Btn::Ghost,
                    false,
                    |t, cx| {
                        let d = t.service.data_dir();
                        t.pf_update(cx, |s| s.verify_seal_backup_on_disk(&d));
                    },
                    cx,
                ),
                cx,
            ))
            .row(input_strip(amt_el))
            .row(Row::selectable(
                "seal-plan-status",
                "Honest Plan vs Execute Separation",
                plan_sub,
                false,
                Btn::pair(
                    Btn::view(
                        "seal-plan-quote",
                        "Preview Plan",
                        Btn::Ghost,
                        !panel.policy.network_allowed || amt_res.is_err(),
                        |t, cx| {
                            t.pf_update(cx, |s| {
                                if let Ok(u) = parse_positive_decimal_units(&s.amount_draft, 6) {
                                    let ex = format_exact_decimal(u, 6, true);
                                    s.preview.seal_quote_amount_snapshot = s.amount_draft.clone();
                                    s.preview.seal_quote_amount_exact = ex.clone();
                                    s.preview.seal_quote_ready = Some(format!(
                                        "Local dry-run plan staged for {ex} USDC \
                                         (live minShares quote requires pinned seal-cli over Tor)."
                                    ));
                                    s.error_banner = None;
                                }
                            });
                        },
                        cx,
                    ),
                    self.stage_btn(
                        "seal-execute-plan",
                        "Review Execute…",
                        Btn::Primary,
                        !panel.policy.network_allowed || !fresh,
                        spec,
                        cx,
                    ),
                ),
                cx,
            ))
            .finish(cx)
    }

    fn panel_aztec(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let st = panel.state;
        let card = unavailable_integration_card(
            "aztec-revolut-unavailable",
            "Revolut → zkTLS → Aztec Handoff",
            "Wire v1 banking-PII-scrubbed handoff to Aztec zk.money.",
            "Unavailable until the verified zkTLS prover and Aztec PXE custody pack ship. \
             No simulated QR or proof is generated.",
            vec![
                (
                    "Network Lock",
                    "aztec-sandbox / aztec-testnet only (mainnet locked off)".into(),
                ),
                (
                    "PII Boundary",
                    "IBAN, BIC, sort codes, and names blocked from wire handoff".into(),
                ),
            ],
            None,
            cx,
        );
        FormPageBuilder::new("aztec-panel")
            .gap(12.)
            .banner(
                NoticeTone::SecurityOrange,
                Format::pick(
                    AZTEC_MAINNET_LOCKED,
                    "Preview-Only Lock (aztec-sandbox / aztec-testnet)",
                    "Aztec Audited Build",
                ),
                Some(
                    "Mainnet locked off. Aztec UltraHonk uses BN254 — keep preview balances modest. \
                     Wire simulation flags and banking PII are blocked."
                        .into(),
                ),
                cx,
            )
            .bare_section("aztec-runtime-group", cx)
            .row(self.rail_runtime_status_row(st, cx))
            .sub(
                "Preview Network & Prover Pack (anon_funds_aztec)",
                format!("Active: {} · BN254 CRS", st.preview.aztec_network.label()),
                Btn::pair(
                    self.state_button(
                        "aztec-toggle-net",
                        st.preview.aztec_network.label(),
                        false,
                        PrivateFundsUiState::toggle_aztec_network,
                        cx,
                    ),
                    self.verify_button(
                        "aztec-check-pack",
                        ("Pack Verified", "Verify Prover Pack"),
                        (
                            st.preview.aztec_pack_installed,
                            Btn::Ghost,
                            !panel.policy.network_allowed,
                        ),
                        |t| t.verify_pack("anon_funds_aztec"),
                        |s, ok| s.preview.aztec_pack_installed = ok,
                        cx,
                    ),
                ),
                cx,
            )
            .sub(
                "Encrypted .cloakaztec Backup & Restore",
                "Requires >= 12-char passphrase; zero plaintext keys.",
                self.state_button(
                    "aztec-export-backup",
                    "Export .cloakaztec",
                    false,
                    |s| {
                        s.set_error(
                            "Attach a verified Aztec custody sidecar to export an encrypted 0600 \
                             .cloakaztec backup.",
                        )
                    },
                    cx,
                ),
                cx,
            )
            .standalone(card, cx)
            .finish(cx)
    }

    fn panel_zama(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let st = panel.state;
        let w_tag = match (
            st.preview.zama_wrapper_revoked,
            st.preview.zama_wrapper_valid,
        ) {
            (true, _) => "Revoked · Blocked",
            (false, true) => "Verified Onchain (isValid)",
            (false, false) => "Unverified · Awaiting RPC",
        };
        let dis = !panel.policy.network_allowed || st.preview.zama_wrapper_revoked;
        #[cfg(any(test, feature = "fixture-pilot"))]
        let w_btn = self.state_button(
            "zama-toggle-revoked",
            "Toggle Revoked",
            false,
            |s| {
                s.preview.zama_wrapper_revoked ^= true;
                s.preview.zama_wrapper_valid = false;
                if s.preview.zama_wrapper_revoked {
                    s.invalidate_clear_sign("Zama wrapper revoked — acknowledgments cleared.");
                }
            },
            cx,
        );
        #[cfg(not(any(test, feature = "fixture-pilot")))]
        let w_btn = Btn::view(
            "zama-verify-registry",
            "Refresh Zama Status",
            Btn::Ghost,
            !panel.policy.network_allowed,
            Self::refresh_private_rails_runtime_status,
            cx,
        );
        let mk = |op, head, amt, note| {
            RailClearSignSpec::simple(
                PrivateFundsRailId::Zama,
                op,
                head,
                (11_155_111, false),
                SEPOLIA_WRAPPER_REGISTRY_ADDRESS,
                amt,
                note,
            )
        };
        FormPageBuilder::new("zama-panel")
            .gap(12.)
            .banner(
                NoticeTone::SecurityOrange,
                Format::pick(
                    ZAMA_MAINNET_AUDITED,
                    "Zama Mainnet Audited",
                    "Sepolia v1 Preview — Mainnet Locked",
                ),
                Some(
                    format!(
                        "Registry {} · Sepolia USDC {} · Telemetry stripped.",
                        Format::middle_truncate(SEPOLIA_WRAPPER_REGISTRY_ADDRESS, 14),
                        Format::middle_truncate(SEPOLIA_USDC_ADDRESS, 14)
                    )
                    .into(),
                ),
                cx,
            )
            .bare_section("zama-lifecycle-group", cx)
            .row(self.rail_runtime_status_row(st, cx))
            .row(readout_row(
                "zama-pinned-contracts",
                "Pinned Sepolia Registry & USDC (Telemetry Stripped)",
                format!("Registry {SEPOLIA_WRAPPER_REGISTRY_ADDRESS}\nUSDC {SEPOLIA_USDC_ADDRESS}"),
                "Chain 11155111",
                cx,
            ))
            .row(Row::selectable(
                "zama-wrapper-status",
                "Onchain Wrapper Registry (isValid)",
                format!("{w_tag} · Revoked wrappers are hard-blocked even if non-zero."),
                false,
                w_btn,
                cx,
            ))
            .sub(
                "Confidential Wrap / 2-Phase Unwrap",
                format!(
                    "{} interrupted op · Decrypted balances stay off plaintext journal.",
                    st.preview.zama_interrupted_reconcile_count
                ),
                self.stage_btn(
                    "zama-reconcile-unwrap",
                    "Review Wrap / Unwrap Plan…",
                    Btn::Primary,
                    dis,
                    mk(
                        "zama.sepolia.unwrap_finalize",
                        "Zama Sepolia Confidential Unwrap (cUSDC → USDC)",
                        "Confidential cUSDC → USDC (Sepolia)",
                        "Public unwrap amount becomes visible on Sepolia.",
                    ),
                    cx,
                ),
                cx,
            )
            .sub(
                "Confidential ACL Access-Grant Manager",
                "No third-party encrypted balance view grants active.",
                self.stage_btn(
                    "zama-toggle-acl-grant",
                    "Review View ACL Grant…",
                    Btn::Ghost,
                    dis,
                    mk(
                        "zama.sepolia.acl_grant",
                        "Zama Sepolia Encrypted View Grant (Explicit Expiry)",
                        "0 USDC (ACL tx)",
                        "Grants and revocations require an onchain Sepolia tx; wildcards off.",
                    ),
                    cx,
                ),
                cx,
            )
            .finish(cx)
    }

    fn panel_unavailable_rail(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (rail, spec) = (panel.state.active_rail, panel.state.active_rail.spec());
        let site_btn = |id: &'static str| {
            rail_website(rail).map(|url| {
                Btn::act(
                    id,
                    "Review Documentation…",
                    Btn::Ghost,
                    cx.listener(move |t, _, w, cx| t.review_rail_website(url, w, cx)),
                )
            })
        };
        let (reason, rows, action) = match rail {
            PrivateFundsRailId::PqaiEthereum => (
                "PQAI Ethereum hegota-devnet-0 / EIP-8182 frame signing is locked off mainnet \
                 and requires a pinned devnet execution sidecar.",
                vec![
                    (
                        "Pinned Devnet Chain",
                        format!("Chain {HEGOTA_DEVNET_CHAIN_ID} (hegota-devnet-0 · 7 clients)"),
                    ),
                    (
                        "Mainnet Lock",
                        Format::pick(
                            PQAI_MAINNET_LOCKED,
                            "LOCKED OFF (Mainnet/Base/Sepolia blocked)",
                            "Audited",
                        )
                        .into(),
                    ),
                    (
                        "Post-Quantum Pool",
                        "SEAL Sepolia preview is available for post-quantum shielded testing."
                            .into(),
                    ),
                ],
                Some(Btn::act(
                    "pqai-crosslink-seal",
                    "Open SEAL (Sepolia) →",
                    Btn::Ghost,
                    cx.listener(|t, _, w, cx| t.open_rail(PrivateFundsRailId::Seal, w, cx)),
                )),
            ),
            PrivateFundsRailId::GnosisVpn => (
                "Gnosis VPN HOPR mixnet tunnel requires signed gnosis_vpn-{ctl,root,worker} \
                 daemon binaries and All modes posture; Private Funds Tor remains independent.",
                vec![
                    (
                        "Private Funds Tor",
                        Format::pick(
                            panel.session.tor_available,
                            "Proxy reachable",
                            "Proxy unavailable",
                        )
                        .into(),
                    ),
                    (
                        "Required Binaries",
                        "gnosis_vpn-{ctl,root,worker} (SHA-256 pinned)".into(),
                    ),
                    (
                        "Network Boundary",
                        "Gnosis Chain (100) · disconnects unconditionally on Local only / Offline"
                            .into(),
                    ),
                ],
                site_btn("pf-unavail-site-gnosis-vpn"),
            ),
            _ => (
                "This integration is unavailable in the current build.",
                Vec::new(),
                None,
            ),
        };
        FormPageBuilder::new(format!("pf-unavail-panel-{}", rail.key()))
            .gap(12.)
            .bare_section(format!("pf-unavail-status-{}", rail.key()), cx)
            .row(self.rail_runtime_status_row(panel.state, cx))
            .standalone(
                unavailable_integration_card(
                    format!("pf-unavail-card-{}", rail.key()),
                    spec.title,
                    spec.summary,
                    reason,
                    rows,
                    action,
                    cx,
                ),
                cx,
            )
            .finish(cx)
    }

    fn render_safe_zodiac_group(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let st = panel.state;
        let amt = parse_positive_micro_usd(&st.amount_draft);
        let req = amt.as_ref().copied().ok();
        let pol = evaluate_safe_zodiac_policy(
            SAFE_MULTISEND_CALL_ONLY_V141_HEX,
            1,
            req.unwrap_or(0),
            SAFE_ZODIAC_CAP_MICRO_USD,
        );
        let use_safe = !st.preview.use_eoa_mode;
        let (draft, missing, field): (_, _, InputFieldSpec) = if use_safe {
            (
                &st.safe_address_draft,
                "Safe 0x required",
                ("signer-safe-addr-input", 160., |i| &i.safe_addr),
            )
        } else {
            (
                &st.recipient_draft,
                "Target 0x required",
                ("signer-eoa-target-input", 160., |i| &i.recipient),
            )
        };
        let addr = parse_nonzero_evm_addr(draft);
        let addr_st = Format::pick(
            draft.trim().is_empty(),
            missing,
            Format::pick(addr.is_ok(), "Valid EIP-55", "Invalid 0x"),
        );
        let edit = if st.safe_address_draft.trim().is_empty() {
            "Enter Safe Address & USD Amount…".into()
        } else {
            format!(
                "Safe: {} · Edit…",
                Format::middle_truncate(&st.safe_address_draft, 16)
            )
        };
        let fields = [field, ("signer-amount-input", 116., |i| &i.amount)];
        let inp = self.input_fields(st, ("signer-edit-safe-addr", edit), &fields, cx);
        let zero = "0x0000000000000000000000000000000000000000";
        let amt_lbl = amt
            .as_ref()
            .map(|m| {
                format!(
                    "{} ({})",
                    Format::usd_micros(*m),
                    Format::pick(use_safe, "Zodiac Dry-Run", "EOA Dry-Run")
                )
            })
            .unwrap_or_default();
        let mut spec = RailClearSignSpec::simple(
            PrivateFundsRailId::NativeSignerDefi,
            Format::pick(use_safe, "safe.v141.execTransaction", "evm.eoa.call"),
            Format::pick(
                use_safe,
                "Gnosis Safe v1.4.1 MultiSendCallOnly Batch",
                "Direct EOA Clear-Sign Preview",
            ),
            (1, true),
            Format::pick(
                use_safe,
                SAFE_MULTISEND_CALL_ONLY_V141_HEX,
                addr.as_deref().unwrap_or_default(),
            ),
            amt_lbl,
            "Pinned MultiSendCallOnly verified against Zodiac cap; live nonce queried over Tor.",
        )
        .live_token("USDC", 6);
        spec.requested_micro_usd = req;
        let can_stage = panel.policy.network_allowed && amt.is_ok() && addr.is_ok();
        if use_safe {
            spec.safe_tx = addr.ok().map(|safe_address| SafeTxInputCore {
                chain_id: 1,
                safe_address,
                to: SAFE_MULTISEND_CALL_ONLY_V141_HEX.into(),
                value_wei: "0".into(),
                data_hex: "0x".into(),
                operation: 1,
                safe_tx_gas: "0".into(),
                base_gas: "0".into(),
                gas_price: "0".into(),
                gas_token: zero.into(),
                refund_receiver: zero.into(),
                nonce: 0,
            });
        }
        let cap_sub = if st.amount_draft.trim().is_empty() {
            "Enter USD amount to evaluate against Zodiac Roles daily spend cap.".into()
        } else if let Err(ref e) = amt {
            format!("Invalid amount: {e}")
        } else {
            pol.reason
        };
        let mut rows = vec![
            readout_row(
                "signer-multisend-addr",
                "Gnosis Safe v1.4.1 MultiSendCallOnly (inner DELEGATECALL blocked)",
                SAFE_MULTISEND_CALL_ONLY_V141_HEX,
                Format::pick(
                    amt.is_err(),
                    "Enter Amount",
                    Format::pick(pol.allowed_within_policy, "Policy OK", "Escalation"),
                ),
                cx,
            ),
            input_strip(Btn::pair(inp, UiSurface::quiet(addr_st, cx))),
            readout_row(
                "signer-zodiac-cap-diag",
                "Zodiac Roles Daily Spend Cap",
                cap_sub,
                Format::usd_micros(SAFE_ZODIAC_CAP_MICRO_USD),
                cx,
            ),
            Row::sub(
                "Safe execTransaction Clear-Sign",
                "Local EIP-712 domainSeparator, structHash, safeTxHash (dry-run nonce 0).",
                Btn::pair(
                    self.state_button(
                        "signer-toggle-safe-mode",
                        Format::pick(use_safe, "Safe Mode: ON", "EOA Mode"),
                        false,
                        |s| {
                            s.preview.use_eoa_mode ^= true;
                            s.invalidate_clear_sign("Signer mode changed — re-stage review.");
                        },
                        cx,
                    ),
                    self.stage_btn(
                        "signer-preview-safe-exec",
                        Format::pick(use_safe, "Review Safe Batch…", "Review EOA Call…"),
                        Btn::Primary,
                        !can_stage,
                        spec,
                        cx,
                    ),
                ),
                cx,
            ),
        ];
        if let Some(ref plan) = st.cs.plan {
            let mut lines = vec![format!("JCS SHA-256: {}", plan.plan_jcs_sha256)];
            if let Some(ref sh) = plan.safe_hashes {
                lines.push(format!("safeTxHash: {}", sh.safe_tx_hash_hex));
            }
            rows.push(readout_row(
                "signer-staged-digest-readout",
                format!("Staged Clear-Sign Digest (Rev {})", plan.revision),
                lines.join("\n"),
                format!("Chain {}", plan.chain_id),
                cx,
            ));
        }
        UiSurface::group_rows("signer-safe-v141-group", rows, cx)
    }

    fn panel_native_signer(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        use NativeSignerSubTab::*;
        let st = panel.state;
        let tabs = [
            (Allowances, "Allowances (4-State)"),
            (SafeZodiac, "Safe v1.4.1 & Zodiac"),
            (LocalDeFi, "Local DeFi (4 Modules)"),
            (HardwareClearSign, "Hardware & Clear-Sign"),
        ];
        let page = FormPageBuilder::new("signer-panel").gap(12.).standalone(
            choice_bar(
                "signer-tab",
                st.preview.signer_sub_tab,
                &tabs,
                &self.window_id,
                |s, t| s.preview.signer_sub_tab = t,
                cx,
            ),
            cx,
        );
        match st.preview.signer_sub_tab {
            Allowances => {
                let n = allowances_for_mode(&st.allow.items, self.break_ui_mode(cx)).len();
                let open = self.open_modal_btn(
                    "signer-open-allowances-sheet",
                    "Open Virtualized Allowance Manager",
                    Btn::Primary,
                    ActivePrivateModal::AllowanceManager,
                    cx,
                );
                page.bare_section("signer-allowances-summary", cx)
                    .row(self.rail_runtime_status_row(st, cx))
                    .sub(
                        format!(
                            "ERC-20 Allowance Scanner ({})",
                            Format::plural(n, "approval", "approvals")
                        ),
                        "Honest 4-state: Unlimited, Bounded, Revoke pending, Revoked.",
                        open,
                        cx,
                    )
                    .finish(cx)
            }
            SafeZodiac => page
                .standalone(self.render_safe_zodiac_group(panel, cx), cx)
                .finish(cx),
            LocalDeFi => {
                let lbl = st.preview.defi_module.label();
                let target_res = parse_nonzero_evm_addr(&st.recipient_draft);
                let opts = [
                    LocalDefiModule::LadderCowTwap,
                    LocalDefiModule::AllowanceTools,
                    LocalDefiModule::Morpho,
                    LocalDefiModule::Ens,
                ]
                .map(|m| (m, m.label()));
                let (diag, act) = if st.preview.defi_module == LocalDefiModule::Ens {
                    let d = match &st.ens_last_result {
                        Some(r) => format!(
                            "{} → {} (isolated Tor · resolver {})",
                            r.name,
                            r.address.as_deref().unwrap_or("none"),
                            Format::middle_truncate(&r.resolver, 14)
                        ),
                        None => "Enter a .eth name in Target above to resolve strictly over \
                                 Private Funds Tor."
                            .into(),
                    };
                    (d, self.ens_btn(panel, cx))
                } else {
                    let amt = parse_positive_decimal_units(&st.amount_draft, 6);
                    let can = panel.policy.network_allowed && target_res.is_ok() && amt.is_ok();
                    let amt_s = amt
                        .as_ref()
                        .map(|u| format!("{} ({lbl})", format_exact_decimal(*u, 6, true)))
                        .unwrap_or_default();
                    let mut spec = RailClearSignSpec::simple(
                        PrivateFundsRailId::NativeSignerDefi,
                        "defi.local.plan",
                        format!("Local DeFi · {lbl}"),
                        (1, true),
                        target_res.as_deref().unwrap_or(""),
                        amt_s,
                        "Zero webview; decoded locally with ERC-7730.",
                    );
                    spec.production_opted_in = true;
                    let desc = st.preview.defi_module.description();
                    let d = match (&target_res, &amt) {
                        _ if st.recipient_draft.trim().is_empty()
                            && st.amount_draft.trim().is_empty() =>
                        {
                            desc.to_owned()
                        }
                        (Err(e), _) => format!("Target invalid: {e}"),
                        (_, Err(e)) => format!("Amount invalid: {e}"),
                        (Ok(a), Ok(_)) => format!("{a} · {desc}"),
                    };
                    (
                        d,
                        self.stage_btn(
                            "signer-defi-plan",
                            "Review Clear-Sign Plan…",
                            Btn::Primary,
                            !can,
                            spec,
                            cx,
                        ),
                    )
                };
                let bar = choice_bar(
                    "defi-mod",
                    st.preview.defi_module,
                    &opts,
                    &self.window_id,
                    |s, m| {
                        s.preview.defi_module = m;
                        s.invalidate_clear_sign("DeFi module changed — re-stage review.");
                    },
                    cx,
                );
                let fields: &[InputFieldSpec] = &[
                    ("signer-defi-target", 160., |i| &i.recipient),
                    ("signer-defi-amount", 116., |i| &i.amount),
                ];
                let inp = input_strip(self.input_fields(
                    st,
                    ("signer-defi-edit", "Enter Target Contract & Amount…"),
                    fields,
                    cx,
                ));
                let mono = target_res.is_ok() || st.ens_last_result.is_some();
                page.standalone(bar, cx)
                    .bare_section("signer-defi-card", cx)
                    .row(inp)
                    .row(Row::selectable(
                        "signer-defi-target-diag",
                        lbl,
                        diag,
                        mono,
                        act,
                        cx,
                    ))
                    .finish(cx)
            }
            HardwareClearSign => {
                let live_outcomes = self.service.list_clear_sign_outcomes();
                let extras = [
                    st.cs.plan.as_ref().map(|p| {
                        (
                            "signer-hw-clearsign-digest",
                            format!("Active Clear-Sign JCS Digest (Rev {})", p.revision),
                            format!(
                                "Target: {}\nJCS SHA-256: {}",
                                p.target_display, p.plan_jcs_sha256
                            ),
                            p.amount_display.as_str(),
                        )
                    }),
                    live_outcomes.first().map(|last| {
                        let tx = last
                            .tx_hash
                            .as_deref()
                            .map(|h| format!(" · {}", Format::middle_truncate(h, 14)))
                            .unwrap_or_default();
                        (
                            "signer-last-live-outcome",
                            format!("Latest Live Outcome · {}", last.headline),
                            format!("{:?} · {}{tx}", last.outcome, last.detail),
                            last.amount_display.as_str(),
                        )
                    }),
                    st.dry_run_records.first().map(|last| {
                        (
                            "signer-last-dryrun-receipt",
                            format!("Latest Dry-Run Receipt · {}", last.headline),
                            format!("{} · {}", last.id, last.detail),
                            last.amount_display.as_str(),
                        )
                    }),
                ];
                let hw_btn = self.open_modal_btn(
                    "signer-open-hw-btn",
                    "Inspect Hardware",
                    Btn::Primary,
                    ActivePrivateModal::HardwareSigner,
                    cx,
                );
                let cs_btn = self.open_modal_btn(
                    "signer-open-cs-btn",
                    "Open Inspector",
                    Btn::Ghost,
                    ActivePrivateModal::ClearSign,
                    cx,
                );
                page.bare_section("signer-hw-cs-links", cx)
                    .sub(
                        "USB HID Hardware Signer (Ledger & Trezor)",
                        "USB-only enforcement, Nano S EOL block, honest boundary.",
                        hw_btn,
                        cx,
                    )
                    .sub(
                        "ERC-7730 Clear-Sign Inspector",
                        "Inspect active decoded calldata, JCS digest, mutation lock.",
                        cs_btn,
                        cx,
                    )
                    .rows(
                        extras
                            .into_iter()
                            .flatten()
                            .map(|(id, t, v, tag)| readout_row(id, t, v, tag, cx)),
                    )
                    .finish(cx)
            }
        }
    }
}
