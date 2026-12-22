//! Schema-driven rail panels for Overview + all 11 Private Funds rails.
//! Flat `tacit`-style composition + honest `unavailable_integration_card` for unshipped rails.

use std::sync::Arc;

use cloak_core::bridge::BridgeAsset;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::ServiceSnapshot;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    EnsResolutionResult, LiveDefiPlanRequest, PrivacyPoolsReadiness, PrivateQuoteRequest,
    RailConnectionState, ZeroizingText,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    HEGOTA_DEVNET_CHAIN_ID, PQAI_MAINNET_LOCKED, PrivateFundsPostureDecision, PrivateFundsRailId,
    SealBackupGate, evaluate_safe_zodiac_policy, format_zatoshis_exact,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, LucideIcon, NoticeTone, QrMatrix, act_btn, action_group, banner, btn,
    btn_pair, card_box, choice_strip, col, encode_qr, end_truncate, ensure_global_window_eviction,
    format_usd_micros, grouped_rows, header_bar, human_plural, kv_sub, metrics_rows,
    middle_truncate, pick, quiet_value, selectable_row, status_pill, v_btn, v_primary, v_row_btn,
    window_mount_hook, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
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
    SearchableGallery, qr_detail_row, readout_row, session_online_unlocked,
    spawn_owner_presence_op, unavailable_integration_card, wipe_opt_secret,
};
use crate::state::{AppSession, FundsStore, gallery};
use crate::workspace::WorkspaceWindow;

use super::RailClearSignSpec;
use super::models::{
    ActivityEntry, activity_csv, allowances_for_mode, mask_if_shielded,
    rail_rows_for_mode_with_live,
};
use super::shell::{choice_bar, input_strip, pf_row, private_rail_mark, private_rail_pin_key};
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

pub(super) fn railgun_chain_meta(chain: &str) -> (u64, bool) {
    match chain {
        "Arbitrum" => (42_161, true),
        "Polygon" => (137, true),
        "Sepolia" => (11_155_111, false),
        _ => (1, true),
    }
}

fn ens_badges_suffix(r: &EnsResolutionResult) -> String {
    let mut tags = Vec::new();
    if r.wildcard_used {
        tags.push("Wildcard / Basenames (ENSIP-10)");
    }
    if r.ccip_used {
        tags.push("CCIP-Read");
    }
    tags.push("Tor");
    tags.join(" · ")
}

type InputFieldSpec = (&'static str, f32, fn(&SharedInputs) -> &Entity<InputState>);

fn inp_flex(id: &'static str, w: f32, state: &Entity<InputState>) -> Div {
    div().flex_1().min_w(px(w)).child(Input::new(state).id(id))
}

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

pub(super) fn rail_stack(
    notice: Option<(NoticeTone, &'static str, String)>,
    metrics: Vec<(&'static str, String, &'static str)>,
    group_id: &'static str,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let mut c = col().gap_3();
    if let Some((t, h, b)) = notice {
        c = c.child(banner(t, h, b, cx));
    }
    if !metrics.is_empty() {
        c = c.child(metrics_rows(metrics, cx));
    }
    c.child(grouped_rows(group_id, rows, cx))
}

fn state_action(
    f: fn(&mut PrivateFundsUiState),
) -> impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) {
    move |view, cx| view.pf_update(cx, f)
}

fn ppv2_readiness_hint(
    panel: RailPanel<'_>,
    live: bool,
    conn: bool,
    busy: bool,
    addr_ok: bool,
    above: bool,
    ready: Option<&PrivacyPoolsReadiness>,
) -> (bool, bool, String) {
    let asset = panel.state.ppv2.asset;
    match ready.and_then(|r| r.next_action.as_deref()) {
        _ if !panel.policy.network_allowed => (false, false, panel.policy.headline.clone()),
        _ if !live => (
            addr_ok,
            true,
            format!("Enter an amount in {asset} and a 0x address to preview."),
        ),
        _ if !conn => (false, false, "Open a wallet on this network.".into()),
        _ if matches!(
            panel.state.wallet_views.pending,
            Some((WalletRead::Prepare, _))
        ) =>
        {
            (false, false, "Preparing the wallet quote…".into())
        }
        _ if matches!(
            panel.state.wallet_views.pending,
            Some((WalletRead::Prewarm, _))
        ) =>
        {
            (false, false, "Prewarming proving circuits over Tor…".into())
        }
        _ if busy => (false, false, "Checking wallet status…".into()),
        Some("install_runtime") => (
            false,
            false,
            "Install the Privacy Pools runtime pack.".into(),
        ),
        Some("connect_tor") => (false, false, "Connect to Tor.".into()),
        Some("prewarm_circuits") => (
            false,
            false,
            "Click Prewarm Circuits to verify proving keys over Tor.".into(),
        ),
        Some("sync_asp") => (false, false, "Sync pool to check deposit screening.".into()),
        Some("reconcile_in_flight") => (false, false, "Check the pending operation.".into()),
        Some("wait_asp_or_ragequit") => (
            true,
            false,
            "Wait for deposit screening before unshielding, or use Ragequit for a public exit."
                .into(),
        ),
        Some("deposit_funds") => (true, false, "Shield funds before unshielding.".into()),
        Some("switch_network") => (false, false, "Switch to a supported network.".into()),
        Some("ready") if above => (
            true,
            false,
            "Reduce the withdrawal to fit one note including fees.".into(),
        ),
        Some("ready") if ready.is_some_and(|r| !r.spendable_by_asset.contains_key(asset)) => {
            (true, false, format!("No spendable {asset} yet."))
        }
        Some("ready") => (true, true, format!("Enter the amount in {asset}.")),
        _ => (
            false,
            false,
            "Refresh or Sync pool to check wallet readiness.".into(),
        ),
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
        act_btn(id, lbl, style, on_clk)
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
        btn(id, lbl, style, dis, on_clk)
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

    pub(super) fn render_receive_qr_row(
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
        let copy = v_btn(
            format!("pf-qr-copy-{key}"),
            "Copy",
            Btn::Ghost,
            ctx.is_none(),
            move |t, cx| {
                if live_ctx(t, cx).is_some() {
                    copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &copy_arc);
                }
            },
            cx,
        );
        let tog = v_btn(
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
                        matrix: encode_qr(arc.as_bytes()),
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
            .child(window_mount_hook(move |w, cx| {
                ensure_global_window_eviction::<Option<PrivateFundsQrSlot>, PrivateFundsQrGlobal>(
                    &win_hook, w, cx,
                );
            }))
            .child(selectable_row(
                format!("pf-qr-addr-{key}"),
                title,
                masked,
                true,
                btn_pair(copy, tog),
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
                        let msg = pick(
                            st.privacy_shield_hidden,
                            "Select Show Balances to view details.",
                            &p.headline,
                        );
                        quiet_value(msg.to_owned(), cx).into_any_element()
                    }
                    Activity => self.panel_activity(st, cx),
                    FundAi | Swaps => self.panel_wallet_quote(panel, cx),
                };
                col().gap_3().child(tabs).child(content).into_any_element()
            }
            R::PrivacyPoolsV2 => self.panel_ppv2(panel, cx).into_any_element(),
            R::Railgun => self.panel_railgun(panel, cx).into_any_element(),
            R::Zcash => self.panel_zcash(panel, cx).into_any_element(),
            R::Tacit => self.panel_tacit_view(panel, cx).into_any_element(),
            R::Seal => self.panel_seal_view(panel, cx).into_any_element(),
            R::Aztec => self.panel_aztec_view(panel, cx).into_any_element(),
            R::Zama => self.panel_zama_view(panel, cx).into_any_element(),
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
        v_btn(id, lbl, Btn::Ghost, dis, state_action(f), cx)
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
        btn(
            id,
            pick(flags.0, labels.0, labels.1),
            flags.1,
            flags.2,
            on_clk,
        )
    }

    pub(super) fn verify_pack(&self, pack_id: &str) -> Result<String, String> {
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
        act_btn(id, lbl, Btn::Ghost, on_clk).into_any_element()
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
        let mut bar = wrap_bar().flex_1();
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
                    pick(is_pp, "Wallet connected", rt.connection.label()),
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
        let act = v_btn(
            format!("pf-rail-refresh-{}", rail.key()),
            pick(probing, "Checking…", "Refresh"),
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
        pf_row(
            rail.spec().title,
            detail,
            btn_pair(status_pill(badge, tone, cx), act),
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
            pick(busy, "Checking Tor…", "Check .eth Linkability")
        } else {
            pick(busy, "Resolving Tor…", "Resolve .eth Over Tor")
        };
        v_btn(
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
                        let badge = ens_badges_suffix(&r);
                        if let Some(ref addr) = r.address {
                            s.ppv2.ens_resolved = Some((r.name.clone(), addr.clone()));
                            if rail == PrivateFundsRailId::Railgun {
                                let linked = s.runtime.public_address.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(addr));
                                s.preview.railgun_self_link_warning = Some(if linked {
                                    format!(
                                        "SELF-LINK WARNING: {} resolves to your opened deposit \
                                         EOA ({addr}) [{badge}]. Use a separate recipient.",
                                        r.name
                                    )
                                } else {
                                    format!(
                                        "Verified [{badge}]: {} → {addr} \
                                         (no match with opened deposit EOA).",
                                        r.name
                                    )
                                });
                            }
                            s.set_status(format!("Resolved {} → {addr} [{badge}].", r.name));
                        } else {
                            s.ppv2.ens_resolved = None;
                            s.set_error(format!(
                                "ENS {} returned no EVM address record [{badge}].",
                                r.name
                            ));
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
                return v_row_btn(
                    "Couldn’t read wallet activity",
                    "Check the wallet connection.",
                    act,
                    state_action(|s| s.activity.load = Idle),
                    cx,
                );
            }
            Idle | Reading(_) => {
                if matches!(st.activity.load, Idle) {
                    self.load_wallet_activity(st, cx);
                }
                return quiet_value("Reading activity…", cx).into_any_element();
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
        let mut actions = wrap_bar()
            .child(self.state_button(
                "pf-activity-refresh",
                "Refresh",
                mode != BreakUiMode::Normal,
                |s| s.activity.load = Idle,
                cx,
            ))
            .child(v_btn(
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
            actions = actions.child(v_btn(
                format!("pf-activity-{lbl}"),
                lbl,
                Btn::Ghost,
                target == page,
                move |t, cx| {
                    t.pf_update(cx, |s| {
                        s.activity.page = target;
                        s.rail_list_scroll = gpui_kit::component::VirtualListScrollHandle::new();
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
                s.rail_list_scroll = gpui_kit::component::VirtualListScrollHandle::new();
            },
            cx,
        );
        col()
            .child(tabs)
            .child(header_bar(
                format!("{count} matches · Page {} of {pages}", page + 1),
                Some("Latest 64 reviews plus transactions and local previews. Export omits addresses, hashes and memos.".into()),
                Some(actions.into_any_element()),
                cx,
            ))
            .child(self.render_virtualized_rail_rows(st, "Activity", "No matching activity", rows, cx))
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
        choice_strip(id, opts, active, move |val, _, cx| {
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
            Some(pick(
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
                return quiet_value("Destination unavailable.", cx).into_any_element();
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
        let source = pick(live_swap && src == EthereumEth, "WETH", src.symbol());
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
        let title = pick(ai, "Fund AI", "Swap assets");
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
            pick(ai, "preview.fund_ai", "preview.swap"),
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
        let review = v_primary(
            "pf-quote-preview",
            pick(fixture, "Review request", "Preview quote"),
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
        let rows = [
            pf_row("From", "", from, cx),
            pf_row(pick(ai, "Provider", "To"), route, to, cx),
            pf_row("Max slippage", "", slip_bar, cx),
            input,
            pf_row(
                pick(ai, "Optional provider address", "Recipient address"),
                hint.unwrap_or("Editing any field cancels the preview."),
                review,
                cx,
            ),
        ];
        action_group("pf-quote", title, Some(note.into()), rows, cx).into_any_element()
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
            let open = btn(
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
            let cancel = act_btn("private-site-cancel", "Cancel", Btn::Ghost, |_, w, cx| {
                w.close_dialog(cx)
            });
            let msg = pick(
                sess.is_some(),
                "Your browser will connect directly outside Cloak.",
                "Browser access is unavailable in this mode.",
            );
            dialog
                .title("Open external link?")
                .centered()
                .w(px(420.))
                .child(quiet_value(msg, cx))
                .child(cloak_ui_kit::selectable_text("private-site-url", url, cx))
                .footer(btn_pair(cancel, open))
        });
    }

    fn panel_overview(
        &self,
        panel: RailPanel<'_>,
        funds: &FundsStore,
        cx: &mut Context<Self>,
    ) -> Div {
        let (st, mode) = (panel.state, self.break_ui_mode(cx));
        let h = st.privacy_shield_hidden || panel.session.locked;
        let mut pos = Vec::new();
        match mode {
            BreakUiMode::One => pos.push(kv_sub(
                "Preview Shielded Vault (1)",
                "Dev /break-ui single-item fixture · Holds: 0.00",
                mask_if_shielded("1.00 USDC", h),
                cx,
            )),
            BreakUiMode::WorstCase => {
                let n = end_truncate("aleksandra-wisniewska-kowalczyk-safe-v141-treasury.eth", 44);
                pos.push(kv_sub(
                    n,
                    "Dev /break-ui stress · Holds: 999,999.999999 USDC",
                    mask_if_shielded("999,999,999.999999 USDC", h),
                    cx,
                ));
            }
            _ if mode == BreakUiMode::Empty || funds.positions.is_empty() => {
                let sub = pick(
                    mode == BreakUiMode::Empty,
                    "Zero custody positions synced.",
                    "No custody positions synced yet.",
                );
                pos.push(kv_sub(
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
                    pick(s.running, "Running · Verified", "Staged · Verified")
                }
                _ => "Not connected",
            };
            let detail = status
                .as_ref()
                .map_or("Refresh to check the wallet.", |s| &s.detail);
            pos.push(kv_sub(name, detail, lbl, cx));
        }
        let summary_val = match mode {
            BreakUiMode::Empty => "0 positions".into(),
            BreakUiMode::One => "1 preview position".into(),
            BreakUiMode::WorstCase => "999,999,999.999999 USDC".into(),
            BreakUiMode::Huge => "1,284 entries / rail".into(),
            _ => human_plural(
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
            let base = card_box(format!("private-card-{}", rail.key()), cx)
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
            let title_col = v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(div().font_semibold().child(spec.short_label))
                .child(status_pill(badge, tone, cx));
            let head = h_flex()
                .items_start()
                .gap(px(10.))
                .child(private_rail_mark(rail, 22., cx))
                .child(title_col);
            let tile = card
                .child(head)
                .child(quiet_value(spec.summary, cx))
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
        let refresh = v_btn(
            "private-refresh-rails-status",
            pick(probing, "Refreshing…", "Refresh wallet status"),
            Btn::Ghost,
            dis,
            Self::refresh_private_rails_runtime_status,
            cx,
        );
        let metrics = vec![
            (
                "Observed Custody Summary",
                mask_if_shielded(&summary_val, h),
                "From local wallet records",
            ),
            ("SEAL Backup Gate", bkp.into(), "0600 encrypted archive"),
        ];
        let gallery = SearchableGallery::new(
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
        col()
            .gap_3()
            .child(metrics_rows(metrics, cx))
            .child(gallery)
            .child(header_bar(
                "Wallet details",
                None,
                Some(refresh.into_any_element()),
                cx,
            ))
            .child(grouped_rows("private-overview-positions", pos, cx))
    }

    fn panel_ppv2(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let (net, chain, asset) = (panel.policy.network_allowed, st.ppv2.chain, st.ppv2.asset);
        let (cid, is_main) = ppv2_chain_meta(chain);
        let decimals: u8 = if asset == "ETH" { 18 } else { 6 };
        let amt_res = parse_positive_decimal_units(&st.amount_draft, decimals);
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
            .map(|u| format!("{} {asset}", format_exact_decimal(*u, decimals, true)))
            .unwrap_or_default();
        let mk = |op, head, amt_str: String, note| {
            RailClearSignSpec::simple(
                PrivateFundsRailId::PrivacyPoolsV2,
                op,
                head,
                (cid, is_main),
                target,
                amt_str,
                note,
            )
            .live_token(asset, decimals)
        };
        let shield = mk(
            "ppv2.deposit",
            format!("Privacy Pools v2 Shield ({chain} · {asset})"),
            amt_disp.clone(),
            "Public deposit enters 0xbow Privacy Pool over isolated Tor.",
        );
        let exit = mk(
            "ppv2.relayed_withdraw",
            format!("Privacy Pools v2 Relayed Withdraw ({chain} · {asset})"),
            amt_disp.clone(),
            "Relayed exit avoids paying gas from your public EOA.",
        );
        let private_tx = mk(
            "ppv2.private_transfer",
            format!("Privacy Pools v2 Private Transfer ({chain} · {asset})"),
            amt_disp.clone(),
            "Shielded note transfer to a recipient with a registered PPv2 viewing key over Tor.",
        );
        let ragequit_amt = if amt_disp.is_empty() {
            format!("0 {asset}")
        } else {
            amt_disp.clone()
        };
        let ragequit = mk(
            "ppv2.ragequit_public_exit",
            format!("Privacy Pools v2 Emergency Ragequit ({chain} · {asset})"),
            ragequit_amt,
            "Public exit links directly to your original deposit address on-chain (bypasses ASP).",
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
        let max_note = ready.and_then(|r| r.max_spendable_note_by_asset.get(asset));
        let spendable_amt = ready.and_then(|r| r.spendable_by_asset.get(asset));
        let pending_amt = ready.and_then(|r| r.pending_by_asset.get(asset));
        let above = max_note
            .and_then(|m| parse_positive_decimal_units(m, decimals).ok())
            .zip(amt_res.as_ref().ok())
            .is_some_and(|(l, a)| *a > l);
        let (shield_ok, exit_ok, hint) =
            ppv2_readiness_hint(panel, live, conn, busy, addr_res.is_ok(), above, ready);
        let mut target_hint = hint;
        if live && let Some(r) = ready {
            if !r.trees_loaded_in_memory {
                target_hint += " Sync pool to reload Merkle trees before proving.";
            }
            if !st.privacy_shield_hidden {
                if let Some(sp) = spendable_amt {
                    target_hint += &format!(" Spendable: {sp} {asset}.");
                }
                if let Some(m) = max_note {
                    target_hint += &format!(" Single-note limit: {m} {asset} before fees.");
                }
            }
        }
        if let Err(e) = &amt_res {
            target_hint += &format!(" {e}");
        } else if addr_res.is_err() && exit_ok {
            target_hint += " Enter a valid 0x or .eth recipient to unshield or transfer.";
        }
        let prove_ok = ready
            .is_some_and(|r| r.worker_available && r.artifacts_ready && r.trees_loaded_in_memory);
        let has_any_note = spendable_amt.is_some() || pending_amt.is_some();
        let can_stage = shield_ok
            && amt_res.is_ok()
            && (!live || (prove_ok && !st.ppv2.unknown_outcome_pending));
        let can_exit = can_stage && exit_ok && addr_res.is_ok();
        let can_ragequit = net
            && !busy
            && (!live
                || (conn
                    && ready.is_some_and(|r| r.worker_available && r.artifacts_ready)
                    && has_any_note
                    && !st.ppv2.unknown_outcome_pending));
        let syncing = matches!(st.wallet_views.pending, Some((WalletRead::Pool, _)));
        let prewarming = matches!(st.wallet_views.pending, Some((WalletRead::Prewarm, _)));
        let pool_sub = if !net {
            panel.policy.headline.clone()
        } else if !live {
            format!("Preview only. Presets fill the {asset} deposit amount.")
        } else if st.privacy_shield_hidden {
            "Select Show Balances to sync the pool.".into()
        } else if !conn {
            format!("Open your {chain} wallet in Vault & Seed.")
        } else if let Some(stats) = &st.wallet_views.pool {
            super::models::pool_summary(stats, asset)
        } else {
            "Sync to check pool activity. Event counts can include repeat deposits.".into()
        };
        let mut presets = wrap_bar();
        if live {
            let need_prewarm = ready.is_none_or(|r| !r.artifacts_ready);
            if need_prewarm {
                let prewarm_dis =
                    !net || !conn || busy || ready.is_some_and(|r| !r.worker_available);
                presets = presets.child(v_btn(
                    "ppv2-prewarm",
                    pick(prewarming, "Prewarming…", "Prewarm Circuits"),
                    Btn::Primary,
                    prewarm_dis,
                    move |t, cx| {
                        if let Some(sess) = session {
                            t.load_wallet_view(
                                WalletRead::Prewarm,
                                move |s| s.prewarm_privacy_pool(cid, sess),
                                |s, r| {
                                    let done = r.artifacts_ready;
                                    s.apply_pool_readiness(r);
                                    if done {
                                        s.set_status(
                                            "Privacy Pools v2 circuits verified and cached over Tor.",
                                        );
                                    }
                                },
                                cx,
                            );
                        }
                    },
                    cx,
                ));
            }
            presets = presets.child(v_btn(
                "ppv2-sync",
                pick(syncing, "Syncing…", "Sync pool"),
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
        let preset_vals: [&str; 4] = if asset == "ETH" {
            ["0.05", "0.1", "0.5", "1"]
        } else {
            ["100", "500", "1000", "5000"]
        };
        for amt in preset_vals {
            let mut dep = shield.clone();
            let amt_label = format!("{amt} {asset}");
            dep.amount_display = amt_label.clone();
            presets = presets.child(btn(
                format!("ppv2-amount-{asset}-{amt}"),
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
        let ens_val = st.ppv2.ens_resolved.as_ref().map_or_else(
            || "Bulk-only ASP; .eth & Basenames (ENSIP-10) lookups route strictly over Tor.".into(),
            |(n, a)| {
                let badge = st
                    .ens_last_result
                    .as_ref()
                    .filter(|r| r.name.eq_ignore_ascii_case(n))
                    .map(ens_badges_suffix)
                    .unwrap_or_else(|| "Tor".into());
                format!("Resolved {n} → {a} [{badge}]")
            },
        );
        let allocating = matches!(
            st.wallet_views.pending,
            Some((WalletRead::EphemeralAlloc, _))
        );
        let bridge_sub = match &st.ppv2.allocated_ephemeral {
            Some(ep) => format!(
                "One-time address #{}: {} (disjoint from main EOA for Work/Cloud payouts)",
                ep.address_index,
                mask_if_shielded(&ep.address, st.privacy_shield_hidden)
            ),
            None => "Allocate a fresh one-time address to route Work/Cloud payouts or jump to \
                     1-Click Private AI Funding."
                .into(),
        };
        let bridge_actions = btn_pair(
            v_btn(
                "ppv2-alloc-ephemeral",
                pick(allocating, "Allocating…", "New One-Time Address"),
                Btn::Ghost,
                !net || !conn || !live || busy,
                move |t, cx| {
                    let lbl = format!("PPv2 {chain} Work/Cloud Bridge");
                    t.load_wallet_view(
                        WalletRead::EphemeralAlloc,
                        move |s| s.allocate_ephemeral_recipient(cid, "privacy_pools_bridge", &lbl),
                        |s, ep| {
                            s.set_status(format!(
                                "Allocated one-time bridge address #{} ({}).",
                                ep.address_index, ep.address
                            ));
                            s.ppv2.allocated_ephemeral = Some(ep);
                        },
                        cx,
                    );
                },
                cx,
            ),
            v_btn(
                "ppv2-open-fund-ai",
                "Fund AI Privately →",
                Btn::Ghost,
                !net,
                |t, cx| {
                    t.pf_update(cx, |s| {
                        s.active_rail = PrivateFundsRailId::Overview;
                        s.select_overview(OverviewTab::FundAi);
                    });
                },
                cx,
            ),
        );
        let action_bar = wrap_bar()
            .child(self.stage_btn(
                "ppv2-stage-shield",
                "Review Shield",
                Btn::Primary,
                !can_stage,
                shield,
                cx,
            ))
            .child(self.stage_btn(
                "ppv2-stage-withdraw",
                "Review Unshield",
                Btn::Ghost,
                !can_exit,
                exit,
                cx,
            ))
            .child(self.stage_btn(
                "ppv2-stage-private-transfer",
                "Private Transfer",
                Btn::Ghost,
                !can_exit,
                private_tx,
                cx,
            ))
            .child(self.stage_btn(
                "ppv2-stage-ragequit",
                "Ragequit (Public Exit)",
                Btn::Danger,
                !can_ragequit,
                ragequit,
                cx,
            ));
        let mut rows = vec![
            self.rail_runtime_status_row(st, cx),
            pf_row(format!("{chain} pool ({asset})"), pool_sub, presets, cx),
            self.render_inline_runtime_pack_row("anon_funds_ppv2", "ppv2-pack", panel.session, cx),
            selectable_row(
                "ppv2-ens-resolved-text",
                "Tor .eth ENS / ENSIP-10 & ASP Screening",
                ens_val,
                st.ppv2.ens_resolved.is_some(),
                self.ens_btn(panel, cx),
                cx,
            ),
            input_strip(self.input_fields(
                st,
                ("ppv2-edit-inputs", "Amount and exit / transfer recipient"),
                &[
                    ("ppv2-amount-input", 116., |i| &i.amount),
                    ("ppv2-target-input", 160., |i| &i.recipient),
                ],
                cx,
            )),
            selectable_row(
                "ppv2-target-hint-text",
                format!("Shield / Transfer / Exit ({chain} · {asset} · Chain {cid})"),
                target_hint,
                addr_res.is_ok(),
                action_bar,
                cx,
            ),
            pf_row(
                "Work / Cloud Bridge & Private AI Funding",
                bridge_sub,
                bridge_actions,
                cx,
            ),
        ];
        if let Some(ref ep) = st.ppv2.allocated_ephemeral {
            rows.push(self.render_receive_qr_row(
                "ppv2-ephemeral-bridge",
                format!(
                    "One-Time Bridge Deposit QR (#{} · {chain})",
                    ep.address_index
                ),
                &ep.address,
                panel,
                cx,
            ));
        }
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
            rows.push(v_row_btn(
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
        let chain_bar = choice_bar(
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
        let assets = [("USDC", "USDC"), ("ETH", "ETH")];
        let asset_bar = choice_bar(
            "ppv2-asset",
            asset,
            &assets,
            &self.window_id,
            |s, a| {
                if s.ppv2.asset != a {
                    s.ppv2.asset = a;
                    s.invalidate_clear_sign("Privacy Pools v2 asset changed — re-stage review.");
                }
            },
            cx,
        );
        let selectors = wrap_bar()
            .justify_between()
            .child(chain_bar)
            .child(asset_bar);
        let notice = (live && st.ppv2.unknown_outcome_pending).then(|| {
            (
                NoticeTone::SecurityOrange,
                "Wallet operation needs checking",
                "Refresh and check Activity before sending again.".into(),
            )
        });
        col().gap_3().child(selectors).child(rail_stack(
            notice,
            Vec::new(),
            "ppv2-status-group",
            rows,
            cx,
        ))
    }

    fn panel_railgun(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let (net, chain, asset) = (
            panel.policy.network_allowed,
            st.preview.railgun_chain,
            st.preview.railgun_asset,
        );
        let (cid, is_main) = railgun_chain_meta(chain);
        let decimals: u8 = if asset == "ETH" { 18 } else { 6 };
        let live = !self.service.is_fixture_mode() && !self.is_any_break_ui_active(cx);
        let session = st.runtime.all.wallet_session;
        let conn = st.runtime.chain_id == Some(cid)
            && st.wallet_sidecar_ready()
            && st.runtime.public_address.is_some()
            && session.is_some();
        let busy = st.wallet_views.pending.is_some()
            || st.cs.dispatch_gen.is_some()
            || st.runtime.status_gen.is_some();
        let syncing = matches!(st.wallet_views.pending, Some((WalletRead::RailgunSync, _)));
        let prewarming = matches!(
            st.wallet_views.pending,
            Some((WalletRead::RailgunPrewarm, _))
        );
        let amt_res = parse_positive_decimal_units(&st.amount_draft, decimals);
        let amt_disp = amt_res
            .as_ref()
            .map(|u| format!("{} {asset}", format_exact_decimal(*u, decimals, true)))
            .unwrap_or_default();
        let raw_recip = st.recipient_draft.trim();
        let norm_recip = raw_recip.trim_end_matches('.').to_ascii_lowercase();
        let is_ozk = raw_recip.starts_with("0zk")
            && raw_recip.len() >= 60
            && raw_recip.bytes().all(|b| b.is_ascii_alphanumeric());
        let evm_addr = match st.ppv2.ens_resolved.as_ref() {
            Some((n, a)) if n == &norm_recip => parse_nonzero_evm_addr(a),
            _ => parse_nonzero_evm_addr(raw_recip),
        };
        let self_eoa = st.runtime.public_address.as_deref().unwrap_or("");
        let shield_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Railgun,
            "railgun.deposit",
            format!("RAILGUN Shield ({chain} · {asset})"),
            (cid, is_main),
            if self_eoa.is_empty() {
                "0x0000000000000000000000000000000000000001"
            } else {
                self_eoa
            },
            amt_disp.clone(),
            "Shields public funds into your RAILGUN 0zk pool over isolated Tor.",
        )
        .live_token(asset, decimals);
        let send_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Railgun,
            "railgun.send",
            format!("RAILGUN Private Send ({chain} · {asset})"),
            (cid, is_main),
            raw_recip,
            amt_disp.clone(),
            "Private 0zk-to-0zk transfer proved locally with Groth16 over isolated Tor.",
        )
        .live_token(asset, decimals);
        let withdraw_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Railgun,
            "railgun.withdraw",
            format!("RAILGUN Unshield ({chain} · {asset})"),
            (cid, is_main),
            evm_addr.as_deref().unwrap_or(""),
            amt_disp.clone(),
            "Unshields private RAILGUN notes to a public EVM address over isolated Tor.",
        )
        .live_token(asset, decimals);

        let can_base = net && !busy && amt_res.is_ok() && (!live || conn);
        let can_shield = can_base;
        let can_send = can_base && is_ozk;
        let can_withdraw = can_base && evm_addr.is_ok();

        let vk_busy = st.preview.railgun_vk_busy_gen.is_some();
        let vk_blk = vk_busy
            || self.is_any_break_ui_active(cx)
            || panel.session.locked
            || panel.session.offline_session_enforced
            || panel.session.security_profile == SecurityProfile::LocalOnly;
        let rev = st.preview.railgun_viewing_key_revealed.is_some();
        let rev_btn = v_btn(
            "railgun-reveal-vk",
            pick(
                vk_busy,
                "Authorizing…",
                pick(rev, "Hide Key", "Reveal Viewing Key"),
            ),
            Btn::Ghost,
            vk_blk,
            Self::reveal_railgun_viewing_key_live,
            cx,
        );
        let vk_ctrls = if rev {
            let copy = v_btn(
                "railgun-copy-vk",
                "Copy (Auto-Scrub)",
                Btn::Ghost,
                vk_blk,
                |t, cx| {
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
                },
                cx,
            );
            btn_pair(copy, rev_btn).into_any_element()
        } else {
            rev_btn.into_any_element()
        };
        let ens_msg = st
            .preview
            .railgun_self_link_warning
            .clone()
            .unwrap_or_else(|| {
                "Checks .eth & Basenames (ENSIP-10) targets against opened deposit EOA over Tor."
                    .into()
            });
        let vk_msg = st
            .preview
            .railgun_viewing_key_revealed
            .as_ref()
            .map_or_else(
                || "Hidden by default; clears immediately on hide or teardown.".into(),
                |vk| format!("Active key (clears on hide/lock/switch): {vk}"),
            );
        let sync_sub = if !net {
            panel.policy.headline.clone()
        } else if !live {
            "Preview only. Sync & Prewarm require a live unlocked wallet.".into()
        } else if !conn {
            format!("Open your {chain} wallet in Vault & Seed to sync RAILGUN.")
        } else if let Some(ref snap) = st.preview.railgun_snapshot {
            let priv_str = if snap.private_balances.is_empty() {
                "0 shielded".into()
            } else {
                snap.private_balances
                    .iter()
                    .take(3)
                    .map(|b| format!("{} {}", b.available_decimal, b.symbol))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let masked = mask_if_shielded(&priv_str, st.privacy_shield_hidden);
            format!(
                "Block {} · {masked} · {} spendable / {} POI standby / {} in-flight",
                snap.synced_block,
                snap.notes_spendable,
                snap.notes_poi_standby,
                snap.notes_in_flight
            )
        } else {
            "Sync pool over Tor to reveal private balances, notes, and POI status.".into()
        };
        let art_note = match &st.preview.railgun_artifacts {
            Some(a) if a.ready => format!(
                "Circuits ready ({} cached · commit {})",
                a.cached_circuits.len(),
                middle_truncate(&a.pinned_commit, 10)
            ),
            Some(a) => format!(
                "{} circuit(s) missing; click Prewarm Artifacts.",
                a.missing_circuits.len()
            ),
            None => "Prewarm Groth16 circuit artifacts over Tor before proving.".into(),
        };
        let pool_actions = btn_pair(
            v_btn(
                "railgun-sync-btn",
                pick(syncing, "Syncing…", "Sync Pool"),
                Btn::Primary,
                !net || !conn || !live || st.privacy_shield_hidden || busy,
                move |t, cx| {
                    if let Some(sess) = session {
                        t.load_wallet_view(
                            WalletRead::RailgunSync,
                            move |s| s.sync_railgun_pool(cid, sess),
                            move |s, snap| {
                                s.set_status(format!(
                                    "Synced RAILGUN on {chain} through block {}.",
                                    snap.synced_block
                                ));
                                s.preview.railgun_snapshot = Some(snap);
                            },
                            cx,
                        );
                    }
                },
                cx,
            ),
            v_btn(
                "railgun-prewarm-btn",
                pick(prewarming, "Prewarming…", "Prewarm Artifacts"),
                Btn::Ghost,
                !net || !conn || !live || busy,
                move |t, cx| {
                    if let Some(sess) = session {
                        t.load_wallet_view(
                            WalletRead::RailgunPrewarm,
                            move |s| s.prewarm_railgun_artifacts(cid, sess),
                            |s, art| {
                                s.set_status(pick(
                                    art.ready,
                                    "RAILGUN proving artifacts verified and cached over Tor.",
                                    "RAILGUN artifact prewarm finished with missing circuits.",
                                ));
                                s.preview.railgun_artifacts = Some(art);
                            },
                            cx,
                        );
                    }
                },
                cx,
            ),
        );
        let tx_hint = if !net {
            panel.policy.headline.clone()
        } else if live && !conn {
            format!("Open your {chain} wallet in Vault & Seed first.")
        } else if let Err(ref e) = amt_res {
            format!("Enter a positive {asset} amount. {e}")
        } else if is_ozk {
            format!("Ready to quote 0zk private transfer of {amt_disp} on {chain}.")
        } else if evm_addr.is_ok() {
            format!("Ready to quote shield or unshield of {amt_disp} on {chain}.")
        } else {
            format!(
                "Enter {asset} amount to shield, a 0zk address to send, or 0x/.eth to unshield."
            )
        };
        let tx_actions = wrap_bar()
            .child(self.stage_btn(
                "railgun-stage-deposit",
                "Review Shield",
                Btn::Primary,
                !can_shield,
                shield_spec,
                cx,
            ))
            .child(self.stage_btn(
                "railgun-stage-send",
                "Private Send (0zk)",
                Btn::Ghost,
                !can_send,
                send_spec,
                cx,
            ))
            .child(self.stage_btn(
                "railgun-stage-withdraw",
                "Review Unshield",
                Btn::Ghost,
                !can_withdraw,
                withdraw_spec,
                cx,
            ));
        let mut rows = vec![
            self.rail_runtime_status_row(st, cx),
            pf_row(
                format!("RAILGUN Pool ({chain})"),
                sync_sub,
                pool_actions,
                cx,
            ),
            pf_row(
                "Groth16 Proving Artifacts",
                art_note,
                quiet_value(
                    st.preview
                        .railgun_artifacts
                        .as_ref()
                        .map_or("Unchecked", |a| pick(a.ready, "Ready", "Pending")),
                    cx,
                ),
                cx,
            ),
            input_strip(self.input_fields(
                st,
                (
                    "railgun-edit-ens-input",
                    "Amount and 0zk / 0x / .eth recipient…",
                ),
                &[
                    ("railgun-amount-input", 116., |i| &i.amount),
                    ("railgun-ens-input", 180., |i| &i.recipient),
                ],
                cx,
            )),
            selectable_row(
                "railgun-tx-actions",
                format!("Shield / Private Send / Unshield ({chain} · {asset})"),
                tx_hint,
                is_ozk || evm_addr.is_ok(),
                tx_actions,
                cx,
            ),
            selectable_row(
                "railgun-ens-diag",
                "ENS Self-Linkability Guard",
                ens_msg,
                st.ppv2.ens_resolved.is_some(),
                self.ens_btn(panel, cx),
                cx,
            ),
            selectable_row(
                "railgun-viewing-key-readout",
                "Viewing Key Export (Owner Presence)",
                vk_msg,
                rev,
                vk_ctrls,
                cx,
            ),
        ];
        if !self.is_any_break_ui_active(cx)
            && let Some(ref ozk) = st.runtime.private_address
            && ozk.starts_with("0zk")
        {
            rows.push(self.render_receive_qr_row(
                "railgun-0zk-addr",
                "Your RAILGUN 0zk Receive Address QR",
                ozk,
                panel,
                cx,
            ));
        }
        let chains = ["Ethereum", "Arbitrum", "Polygon", "Sepolia"].map(|c| (c, c));
        let chain_bar = choice_bar(
            "railgun-chain",
            chain,
            &chains,
            &self.window_id,
            |s, c| {
                if s.preview.railgun_chain != c {
                    s.preview.railgun_chain = c;
                    s.select_import_chain(railgun_chain_meta(c).0);
                    s.preview.railgun_snapshot = None;
                    s.invalidate_clear_sign("RAILGUN network changed — re-stage review.");
                }
            },
            cx,
        );
        let assets = [("USDC", "USDC"), ("ETH", "ETH")];
        let asset_bar = choice_bar(
            "railgun-asset",
            asset,
            &assets,
            &self.window_id,
            |s, a| {
                if s.preview.railgun_asset != a {
                    s.preview.railgun_asset = a;
                    s.invalidate_clear_sign("RAILGUN asset changed — re-stage review.");
                }
            },
            cx,
        );
        let selectors = wrap_bar()
            .justify_between()
            .child(chain_bar)
            .child(asset_bar);
        let banner_msg = if is_main {
            "Sepolia is live end-to-end; Ethereum, Arbitrum, and Polygon execution stays \
             audit-gated until external broadcaster review completes."
        } else {
            "Sepolia testnet active — sync, prewarm, shield, private 0zk send, and unshield over Tor."
        };
        col().gap_3().child(selectors).child(rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    is_main,
                    "Mainnet Audit & Per-Transaction Opt-In Guard",
                    "RAILGUN Sepolia Testnet Live Mode",
                ),
                banner_msg.into(),
            )),
            Vec::new(),
            "railgun-controls",
            rows,
            cx,
        ))
    }

    fn panel_zcash(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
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
        let notice = (!pend.is_empty()).then(|| {
            (
                NoticeTone::SecurityOrange,
                "Post-Broadcast Reconciliation Required",
                format!(
                    "{}: reconcile before sending again to prevent double-spends.",
                    human_plural(pend.len(), "pending tx", "pending txs")
                ),
            )
        });
        let zcash_pack_ready = st.runtime.zcash_pack_installed
            || self.is_runtime_pack_ready("anon_funds_zcash", panel.session, cx)
            || self.service.is_fixture_mode()
            || self.is_any_break_ui_active(cx);
        let rec_dis = net_blk
            || pend.is_empty()
            || st.wallet_views.pending.is_some()
            || st.runtime.zcash_unified_address.is_none()
            || self.service.is_fixture_mode()
            || self.is_any_break_ui_active(cx);
        let seed_btn = btn(
            "zcash-open-seed-recovery",
            pick(
                zcash_pack_ready,
                "Create / Restore 24-Word Seed…",
                "Install Zcash Pack First",
            ),
            Btn::Ghost,
            !zcash_pack_ready,
            cx.listener(|t, _, w, cx| {
                ensure_window_inputs(w, cx, &t.window_id);
                t.pf_update(cx, |s| s.focus_modal(ActivePrivateModal::SeedRecovery));
            }),
        );
        let mut rows = vec![
            self.rail_runtime_status_row(st, cx),
            self.render_inline_runtime_pack_row(
                "anon_funds_zcash",
                "zcash-pack",
                panel.session,
                cx,
            ),
            pf_row(
                "Isolated 24-Word Zcash Orchard Seed & Recovery",
                pick(
                    zcash_pack_ready,
                    "Create, restore, or export encrypted 0600 Zcash backup behind fresh OS Owner Presence.",
                    "Install the SHA-256-verified Zcash runtime pack above before creating or restoring a seed.",
                ),
                seed_btn,
                cx,
            ),
            v_row_btn(
                "Note Recovery & Reconcile",
                "Unconditional teardown on Tor loss, Local only, or Offline.",
                (
                    "zcash-reconcile-pending",
                    pick(
                        matches!(st.wallet_views.pending, Some((WalletRead::Reconcile, _))),
                        "Checking…",
                        "Reconcile Pending",
                    ),
                    Btn::Primary,
                    rec_dis,
                ),
                |t, cx| t.reconcile_private_rail_pending(PrivateFundsRailId::Zcash, None, cx),
                cx,
            ),
        ];
        if !self.is_any_break_ui_active(cx)
            && let Some(ua) = st.runtime.zcash_unified_address.as_deref().map(str::trim)
            && (48..=512).contains(&ua.len())
            && ua.strip_prefix("utest1").is_some_and(|d| {
                d.bytes()
                    .all(|b| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(&b))
            })
        {
            rows.push(self.render_receive_qr_row(
                "zcash-unified-addr",
                "Orchard Unified Receive Address QR",
                ua,
                panel,
                cx,
            ));
        }
        if !pend.is_empty() {
            rows.push(readout_row(
                "zcash-pending-txids",
                "Pending Unknown-Outcome Tx Hashes",
                pend.join("\n"),
                human_plural(pend.len(), "txid", "txids"),
                cx,
            ));
        }
        let metrics = vec![
            (
                "Orchard Spendable",
                mask_if_shielded(&bal, st.privacy_shield_hidden),
                "Exact zatoshis · zero transparent t-addresses",
            ),
            ("Sync Height", sync, "Pinned cloak-zcash-wallet over Tor"),
        ];
        rail_stack(notice, metrics, "zcash-controls", rows, cx)
    }

    fn panel_unavailable_rail(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (rail, spec) = (panel.state.active_rail, panel.state.active_rail.spec());
        let mut status_rows = vec![self.rail_runtime_status_row(panel.state, cx)];
        let (reason, rows, action) = match rail {
            PrivateFundsRailId::PqaiEthereum => {
                let st = panel.state;
                let mut pq_rows = vec![
                    (
                        "Pinned Devnet Chain",
                        format!("Chain {HEGOTA_DEVNET_CHAIN_ID} (hegota-devnet-0 · 7 clients)"),
                    ),
                    (
                        "Mainnet Lock",
                        pick(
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
                ];
                if let Some(ref lp) = st.preview.lean_pcs_status {
                    pq_rows.push((
                        "leanPCS / WHIR Status",
                        format!(
                            "{} ({}) · ZK: {} · {}",
                            lp.profile_id,
                            lp.hiding_mode,
                            pick(lp.is_zero_knowledge, "Yes", "No (non-ZK lab)"),
                            lp.note
                        ),
                    ));
                }
                let checking_lp = matches!(
                    st.wallet_views.pending,
                    Some((WalletRead::LeanPcsStatus, _))
                );
                let check_btn = v_btn(
                    "pqai-check-leanpcs",
                    pick(checking_lp, "Checking…", "Check leanPCS Status"),
                    Btn::Ghost,
                    !panel.policy.network_allowed
                        || !st.wallet_sidecar_ready()
                        || st.wallet_views.pending.is_some()
                        || self.service.is_fixture_mode()
                        || self.is_any_break_ui_active(cx),
                    |t, cx| {
                        t.load_wallet_view(
                            WalletRead::LeanPcsStatus,
                            |s| s.lean_pcs_status(None),
                            |s, lp| {
                                s.set_status(lp.note.clone());
                                s.preview.lean_pcs_status = Some(lp);
                            },
                            cx,
                        );
                    },
                    cx,
                );
                status_rows.push(pf_row(
                    "leanPCS / WHIR Experimental Probe",
                    st.preview.lean_pcs_status.as_ref().map_or_else(
                        || {
                            "Query cloak-wallet read-only leanPCS posture (non-ZK lab status)."
                                .into()
                        },
                        |lp| lp.note.clone(),
                    ),
                    check_btn,
                    cx,
                ));
                let seal_btn = act_btn(
                    "pqai-crosslink-seal",
                    "Open SEAL (Sepolia) →",
                    Btn::Ghost,
                    cx.listener(|t, _, w, cx| t.open_rail(PrivateFundsRailId::Seal, w, cx)),
                );
                (
                    "PQAI Ethereum hegota-devnet-0 / EIP-8182 / leanPCS frame signing is locked \
                     off mainnet; upstream ZK-WHIR over GF(2^128) remains research-stage.",
                    pq_rows,
                    Some(seal_btn),
                )
            }
            PrivateFundsRailId::GnosisVpn => (
                "Gnosis VPN HOPR mixnet tunnel requires signed gnosis_vpn-{ctl,root,worker} \
                 daemon binaries and All modes posture; Private Funds Tor remains independent.",
                vec![
                    (
                        "Private Funds Tor",
                        pick(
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
                rail_website(rail).map(|url| {
                    act_btn(
                        "pf-unavail-site-gnosis-vpn",
                        "Review Documentation…",
                        Btn::Ghost,
                        cx.listener(move |t, _, w, cx| t.review_rail_website(url, w, cx)),
                    )
                }),
            ),
            _ => (
                "This integration is unavailable in the current build.",
                Vec::new(),
                None,
            ),
        };
        col()
            .gap_3()
            .child(grouped_rows(
                format!("pf-unavail-status-{}", rail.key()),
                status_rows,
                cx,
            ))
            .child(unavailable_integration_card(
                format!("pf-unavail-card-{}", rail.key()),
                spec.title,
                spec.summary,
                reason,
                rows,
                action,
                cx,
            ))
    }

    fn load_live_safe_state(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !funds_session_open(&live) || !live.tor_available {
            self.pf_update(cx, |s| {
                s.safe_state_status = Some(
                    "Unlock Private Funds and connect to Tor before loading Safe state.".into(),
                );
            });
            return;
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let safe_addr = match parse_nonzero_evm_addr(&s.safe_address_draft) {
                Ok(a) => a,
                Err(e) => {
                    s.safe_state_status = Some(format!("Enter a valid Safe address: {e}"));
                    return None;
                }
            };
            let seq = s.next_async_seq();
            s.safe_state_gen = Some(seq);
            s.safe_state_status = Some("Loading Safe v1.4.1 nonce & owners over Tor…".into());
            Some((s.ui_generation, seq, safe_addr))
        });
        cx.notify();
        let Some((ui_gen, seq, safe_addr)) = prep else {
            return;
        };
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { svc.fetch_safe_state(&safe_addr) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let valid = this.service.snapshot().is_ok_and(|now| {
                    funds_session_open(&now)
                        && now.tor_available
                        && now.service_generation == sgen
                        && now.policy_epoch == epoch
                });
                this.pf_update(cx, |s| {
                    if s.safe_state_gen != Some(seq) {
                        return;
                    }
                    s.safe_state_gen = None;
                    if !valid || s.ui_generation != ui_gen {
                        s.safe_state_status = None;
                        return;
                    }
                    match res {
                        Ok(state) => {
                            s.safe_state_status = Some(format!(
                                "Loaded Safe v1.4.1 on chain {} · nonce {} · threshold {}/{} (Tor).",
                                state.chain_id,
                                state.nonce,
                                state.threshold,
                                state.owners.len()
                            ));
                            s.safe_live_state = Some(state);
                        }
                        Err(err) => s.safe_state_status = Some(err.to_string()),
                    }
                });
            });
        })
        .detach();
    }

    fn enroll_safe_passkey_key(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let svc = self.service.clone();
        let res = svc.ensure_safe_passkey();
        self.pf_update(cx, |s| match res {
            Ok(st) => {
                s.safe_state_status = Some(st.detail.clone());
                s.safe_passkey_status = Some(st);
            }
            Err(err) => s.set_error(err.to_string()),
        });
    }

    fn refresh_live_defi_state(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !funds_session_open(&live) || !live.tor_available {
            self.pf_update(cx, |s| {
                s.defi_status = Some(
                    "Unlock Private Funds and connect to Tor before reading DeFi state.".into(),
                );
            });
            return;
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let module = s.preview.defi_module.wire_name().to_owned();
            let owner = if !s.preview.use_eoa_mode {
                parse_nonzero_evm_addr(&s.safe_address_draft)
                    .ok()
                    .or_else(|| s.runtime.public_address.clone())
            } else {
                s.runtime.public_address.clone()
            };
            let target = s.recipient_draft.trim().to_owned();
            let vault_addr = (s.preview.defi_module == LocalDefiModule::Morpho
                && target.starts_with("0x")
                && target.len() == 42)
                .then(|| target.clone());
            let market_id = (s.preview.defi_module == LocalDefiModule::Morpho
                && target.starts_with("0x")
                && target.len() == 66)
                .then(|| target.clone());
            let ens_name = (s.preview.defi_module == LocalDefiModule::Ens
                && target.to_ascii_lowercase().ends_with(".eth"))
            .then(|| target.clone());
            let seq = s.next_async_seq();
            s.defi_read_gen = Some(seq);
            s.defi_status = Some(format!(
                "Reading {} state over Tor…",
                s.preview.defi_module.label()
            ));
            Some((
                s.ui_generation,
                seq,
                module,
                owner,
                vault_addr,
                market_id,
                ens_name,
            ))
        });
        cx.notify();
        let Some((ui_gen, seq, module, owner, vault_addr, market_id, ens_name)) = prep else {
            return;
        };
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    svc.read_defi_state(
                        &module,
                        owner.as_deref(),
                        vault_addr.as_deref(),
                        market_id.as_deref(),
                        ens_name.as_deref(),
                    )
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let valid = this.service.snapshot().is_ok_and(|now| {
                    funds_session_open(&now)
                        && now.tor_available
                        && now.service_generation == sgen
                        && now.policy_epoch == epoch
                });
                this.pf_update(cx, |s| {
                    if s.defi_read_gen != Some(seq) {
                        return;
                    }
                    s.defi_read_gen = None;
                    if !valid || s.ui_generation != ui_gen {
                        s.defi_status = None;
                        return;
                    }
                    match res {
                        Ok(state) => {
                            s.defi_status = Some(state.summary.clone());
                            s.defi_live_state = Some(state);
                        }
                        Err(err) => s.defi_status = Some(err.to_string()),
                    }
                });
            });
        })
        .detach();
    }

    fn build_and_stage_live_defi_plan(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !funds_session_open(&live) || !live.tor_available {
            self.pf_update(cx, |s| {
                s.defi_status = Some(
                    "Unlock Private Funds and connect to Tor before building a DeFi plan.".into(),
                );
            });
            return;
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let module = s.preview.defi_module;
            let actions = module.actions();
            let (action_wire, action_label) =
                actions[s.defi_action_index.min(actions.len().saturating_sub(1))];
            let use_safe = !s.preview.use_eoa_mode;
            let chain_id = s
                .safe_live_state
                .as_ref()
                .filter(|_| use_safe)
                .map(|st| st.chain_id)
                .or(s.runtime.chain_id)
                .unwrap_or(1);
            let safe_addr = if use_safe {
                match parse_nonzero_evm_addr(&s.safe_address_draft) {
                    Ok(a) => Some(a),
                    Err(e) => {
                        s.defi_status =
                            Some(format!("Safe Mode ON requires a valid Safe address: {e}"));
                        return None;
                    }
                }
            } else {
                None
            };
            let safe_nonce = s.safe_live_state.as_ref().map(|st| st.nonce).unwrap_or(0);
            let target_raw = s.recipient_draft.trim().to_owned();
            let memo_raw = s.memo_draft.trim().to_owned();
            let amount_raw_text = s.amount_draft.trim().to_owned();

            let mut req = LiveDefiPlanRequest {
                module: module.wire_name().to_owned(),
                action: action_wire.to_owned(),
                chain_id,
                from: s.runtime.public_address.clone(),
                receiver: None,
                safe_address: safe_addr.clone(),
                safe_nonce,
                reset_approval_after: false,
                vault_address: None,
                asset_token: None,
                amount_raw: None,
                sell_token: None,
                buy_token: None,
                part_sell_amount_raw: None,
                min_part_limit_raw: None,
                num_parts: None,
                frequency_seconds: None,
                span_seconds: None,
                order_hash_hex: None,
                ens_name: None,
                ens_resolver: None,
                ens_target_address: None,
                ens_text_key: None,
                ens_text_value: None,
            };
            let (token_meta, amount_display) = match module {
                LocalDefiModule::Morpho => {
                    let vault = match parse_nonzero_evm_addr(&target_raw) {
                        Ok(a) => a,
                        Err(e) => {
                            s.defi_status =
                                Some(format!("Enter a MetaMorpho vault address in Target: {e}"));
                            return None;
                        }
                    };
                    let units = match parse_positive_decimal_units(&amount_raw_text, 6) {
                        Ok(u) => u,
                        Err(e) => {
                            s.defi_status = Some(format!("Enter a positive USDC amount: {e}"));
                            return None;
                        }
                    };
                    req.vault_address = Some(vault);
                    if action_wire == "earn_deposit" && memo_raw.starts_with("0x") {
                        req.asset_token = parse_nonzero_evm_addr(&memo_raw).ok();
                    }
                    req.amount_raw = Some(units.to_dec_string());
                    (
                        Some(("USDC".to_owned(), 6u8)),
                        format!(
                            "{} USDC ({action_label})",
                            format_exact_decimal(units, 6, true)
                        ),
                    )
                }
                LocalDefiModule::StakeEth => {
                    let units = match parse_positive_decimal_units(&amount_raw_text, 18) {
                        Ok(u) => u,
                        Err(e) => {
                            s.defi_status = Some(format!("Enter a positive ETH amount: {e}"));
                            return None;
                        }
                    };
                    req.amount_raw = Some(units.to_dec_string());
                    (
                        Some(("ETH".to_owned(), 18u8)),
                        format!(
                            "{} ETH ({action_label})",
                            format_exact_decimal(units, 18, true)
                        ),
                    )
                }
                LocalDefiModule::LadderCowTwap => {
                    if action_wire == "cancel_order" {
                        if !target_raw.starts_with("0x") || target_raw.len() != 66 {
                            s.defi_status =
                                Some("Enter a 32-byte 0x order hash in Target to cancel.".into());
                            return None;
                        }
                        req.order_hash_hex = Some(target_raw);
                        (None, "Cancel CoW TWAP order".to_owned())
                    } else {
                        let sell = match parse_nonzero_evm_addr(&target_raw) {
                            Ok(a) => a,
                            Err(e) => {
                                s.defi_status =
                                    Some(format!("Enter sell token 0x address in Target: {e}"));
                                return None;
                            }
                        };
                        let buy = match parse_nonzero_evm_addr(&memo_raw) {
                            Ok(a) => a,
                            Err(e) => {
                                s.defi_status =
                                    Some(format!("Enter buy token 0x address in Memo/Param: {e}"));
                                return None;
                            }
                        };
                        let units = match parse_positive_decimal_units(&amount_raw_text, 6) {
                            Ok(u) => u,
                            Err(e) => {
                                s.defi_status =
                                    Some(format!("Enter positive per-part sell amount: {e}"));
                                return None;
                            }
                        };
                        req.sell_token = Some(sell);
                        req.buy_token = Some(buy);
                        req.part_sell_amount_raw = Some(units.to_dec_string());
                        req.min_part_limit_raw = Some("1".to_owned());
                        req.num_parts = Some(4);
                        req.frequency_seconds = Some(3_600);
                        req.span_seconds = Some(0);
                        (
                            Some(("TOKEN".to_owned(), 6u8)),
                            format!(
                                "4x {} ({action_label})",
                                format_exact_decimal(units, 6, true)
                            ),
                        )
                    }
                }
                LocalDefiModule::Ens => {
                    if !target_raw.to_ascii_lowercase().ends_with(".eth") {
                        s.defi_status = Some("Enter a .eth name in Target first.".into());
                        return None;
                    }
                    req.ens_name = Some(target_raw.clone());
                    if action_wire == "set_addr" {
                        let resolver = match parse_nonzero_evm_addr(&memo_raw) {
                            Ok(a) => a,
                            Err(e) => {
                                s.defi_status = Some(format!(
                                    "Enter ENS resolver 0x address in Memo/Param: {e}"
                                ));
                                return None;
                            }
                        };
                        req.ens_resolver = Some(resolver);
                        req.ens_target_address = s.runtime.public_address.clone();
                    }
                    (None, format!("{action_label} · {target_raw}"))
                }
            };
            let rev = s.cs.bump_revision();
            let seq = s.next_async_seq();
            s.defi_plan_gen = Some(seq);
            s.defi_status = Some(format!("Building & simulating {action_label} over Tor…"));
            Some((
                s.ui_generation,
                seq,
                rev,
                req,
                format!("{} · {action_label}", module.label()),
                token_meta,
                amount_display,
            ))
        });
        cx.notify();
        let Some((ui_gen, seq, rev, req, headline, token_meta, amount_display)) = prep else {
            return;
        };
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { svc.build_defi_plan(&req) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let valid = this.service.snapshot().is_ok_and(|now| {
                    funds_session_open(&now)
                        && now.tor_available
                        && now.service_generation == sgen
                        && now.policy_epoch == epoch
                });
                let built = with_window_state(cx, &this.window_id, |s| {
                    if s.defi_plan_gen != Some(seq) {
                        return None;
                    }
                    s.defi_plan_gen = None;
                    if !valid || s.ui_generation != ui_gen || s.cs.revision != rev {
                        s.defi_status = None;
                        return None;
                    }
                    match res {
                        Ok(plan) => {
                            s.defi_status = Some(if plan.notes.is_empty() {
                                format!("Simulated {} ({}) over Tor.", plan.action, plan.execution_mode)
                            } else {
                                plan.notes.join(" ")
                            });
                            Some(plan)
                        }
                        Err(err) => {
                            s.defi_status = Some(err.to_string());
                            None
                        }
                    }
                });
                cx.notify();
                if let Some(plan) = built {
                    let is_mainnet = matches!(
                        plan.chain_id,
                        1 | 10 | 56 | 100 | 137 | 250 | 324 | 8453 | 42161 | 43114 | 59144
                    );
                    let op_kind = if plan.safe_tx.is_some() {
                        "safe.v141.execTransaction"
                    } else {
                        "defi.local.plan"
                    };
                    let mut spec = RailClearSignSpec::simple(
                        PrivateFundsRailId::NativeSignerDefi,
                        op_kind,
                        headline,
                        (plan.chain_id, is_mainnet),
                        plan.target_address,
                        amount_display,
                        "ABI-encoded and simulated over Private Funds Tor with ERC-7730 clear-sign binding.",
                    );
                    spec.production_opted_in = true;
                    spec.value_wei_dec =
                        (!plan.value_wei_dec.trim().is_empty()).then_some(plan.value_wei_dec);
                    spec.calldata_hex = plan.calldata_hex;
                    spec.token = token_meta;
                    spec.safe_tx = plan.safe_tx;
                    this.stage_rail_clear_sign(spec, None, cx);
                }
            });
        })
        .detach();
    }

    fn render_safe_zodiac_group(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let st = panel.state;
        let amt = parse_positive_micro_usd(&st.amount_draft);
        let req = amt.as_ref().copied().ok();
        let active_chain = st
            .safe_live_state
            .as_ref()
            .map(|s| s.chain_id)
            .or(st.runtime.chain_id)
            .unwrap_or(1);
        let is_mainnet = matches!(
            active_chain,
            1 | 10 | 56 | 100 | 137 | 250 | 324 | 8453 | 42161 | 43114 | 59144
        );
        let live_nonce = st.safe_live_state.as_ref().map(|s| s.nonce).unwrap_or(0);
        let pol = evaluate_safe_zodiac_policy(
            SAFE_MULTISEND_CALL_ONLY_V141_HEX,
            1,
            req.unwrap_or(0),
            SAFE_ZODIAC_CAP_MICRO_USD,
        );
        let use_safe = !st.preview.use_eoa_mode;
        let safe_addr_res = parse_nonzero_evm_addr(&st.safe_address_draft);
        let target_res = parse_nonzero_evm_addr(&st.recipient_draft);
        let (draft, missing, field): (_, _, InputFieldSpec) = if use_safe {
            (
                &st.safe_address_draft,
                "Safe 0x required",
                ("signer-safe-addr-input", 150., |i| &i.safe_addr),
            )
        } else {
            (
                &st.recipient_draft,
                "Target 0x required",
                ("signer-eoa-target-input", 150., |i| &i.recipient),
            )
        };
        let addr = parse_nonzero_evm_addr(draft);
        let addr_st = pick(
            draft.trim().is_empty(),
            missing,
            pick(addr.is_ok(), "Valid EIP-55", "Invalid 0x"),
        );
        let edit = if st.safe_address_draft.trim().is_empty() {
            "Enter Safe Address, Target & ETH/USD Amount…".into()
        } else {
            format!(
                "Safe: {} · Edit…",
                middle_truncate(&st.safe_address_draft, 16)
            )
        };
        let fields = [
            field,
            ("signer-safe-recipient-input", 130., |i| &i.recipient),
            ("signer-amount-input", 104., |i| &i.amount),
        ];
        let inp = self.input_fields(st, ("signer-edit-safe-addr", edit), &fields, cx);
        let zero = "0x0000000000000000000000000000000000000000";
        let eth_units = parse_positive_decimal_units(&st.amount_draft, 18);
        let value_wei_dec = eth_units
            .as_ref()
            .map(|u| u.to_dec_string())
            .unwrap_or_else(|_| "0".into());
        let amt_lbl = eth_units
            .as_ref()
            .map(|u| {
                let mode_tag = if use_safe {
                    format!("Safe nonce {live_nonce}")
                } else {
                    "Direct EOA".to_owned()
                };
                format!("{} ETH ({mode_tag})", format_exact_decimal(*u, 18, true))
            })
            .unwrap_or_default();
        let dest_addr = target_res.as_deref().unwrap_or_default();
        let mut spec = RailClearSignSpec::simple(
            PrivateFundsRailId::NativeSignerDefi,
            pick(use_safe, "safe.v141.execTransaction", "evm.eoa.call"),
            pick(
                use_safe,
                "Gnosis Safe v1.4.1 execTransaction",
                "Direct EOA Clear-Sign Transfer",
            ),
            (active_chain, is_mainnet),
            dest_addr,
            amt_lbl,
            "Live Safe nonce queried over Tor; atomic DeFi MultiSendCallOnly batches available in Local DeFi.",
        );
        spec.value_wei_dec = Some(value_wei_dec.clone());
        spec.production_opted_in = true;
        spec.token = Some(("ETH".into(), 18));
        spec.requested_micro_usd = req;
        let can_stage = panel.policy.network_allowed
            && eth_units.is_ok()
            && target_res.is_ok()
            && (!use_safe || safe_addr_res.is_ok());
        if use_safe && let (Ok(safe_address), Ok(to_addr)) = (&safe_addr_res, &target_res) {
            spec.safe_tx = Some(SafeTxInputCore {
                chain_id: active_chain,
                safe_address: safe_address.clone(),
                to: to_addr.clone(),
                value_wei: value_wei_dec,
                data_hex: "0x".into(),
                operation: 0,
                safe_tx_gas: "0".into(),
                base_gas: "0".into(),
                gas_price: "0".into(),
                gas_token: zero.into(),
                refund_receiver: zero.into(),
                nonce: live_nonce,
            });
        }
        let cap_sub = if st.amount_draft.trim().is_empty() {
            "Enter amount to evaluate against Zodiac Roles daily spend cap.".into()
        } else if let Err(ref e) = amt {
            format!("Invalid amount: {e}")
        } else {
            pol.reason
        };
        let safe_loading = st.safe_state_gen.is_some();
        let safe_state_desc = if let Some(ref live_s) = st.safe_live_state {
            format!(
                "Chain {} · Nonce {} · Threshold {}/{} · Owners: {}",
                live_s.chain_id,
                live_s.nonce,
                live_s.threshold,
                live_s.owners.len(),
                live_s
                    .owners
                    .iter()
                    .take(2)
                    .map(|o| middle_truncate(o, 12))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            st.safe_state_status.clone().unwrap_or_else(|| {
                "Query live on-chain Safe nonce, threshold, and owners over Tor before signing."
                    .into()
            })
        };
        let pk_status = st
            .safe_passkey_status
            .clone()
            .unwrap_or_else(|| self.service.safe_passkey_status());
        let pk_desc = if let (Some(qx), Some(qy)) = (&pk_status.qx_hex, &pk_status.qy_hex) {
            format!(
                "{} · qx {} / qy {}",
                pk_status.backend,
                middle_truncate(qx, 12),
                middle_truncate(qy, 12)
            )
        } else {
            format!("{} · {}", pk_status.backend, pk_status.detail)
        };
        let mut rows = vec![
            readout_row(
                "signer-multisend-addr",
                "Gnosis Safe v1.4.1 MultiSendCallOnly (inner DELEGATECALL blocked)",
                SAFE_MULTISEND_CALL_ONLY_V141_HEX,
                pick(
                    amt.is_err(),
                    "Enter Amount",
                    pick(pol.allowed_within_policy, "Policy OK", "Escalation"),
                ),
                cx,
            ),
            input_strip(btn_pair(inp, quiet_value(addr_st, cx))),
            pf_row(
                "On-Chain Safe v1.4.1 State (Tor)",
                safe_state_desc,
                btn(
                    "signer-load-safe-state",
                    pick(safe_loading, "Loading Tor…", "Load Safe State"),
                    Btn::Ghost,
                    !panel.policy.network_allowed || safe_loading || safe_addr_res.is_err(),
                    cx.listener(|this, _, _, cx| this.load_live_safe_state(cx)),
                ),
                cx,
            ),
            pf_row(
                "Safe Passkey Signer (P-256 / EIP-1271)",
                pk_desc,
                btn_pair(
                    btn(
                        "signer-enroll-passkey",
                        pick(pk_status.key_enrolled, "Passkey Ready", "Enroll Passkey"),
                        Btn::Ghost,
                        !pk_status.available || self.is_any_break_ui_active(cx),
                        cx.listener(|this, _, _, cx| this.enroll_safe_passkey_key(cx)),
                    ),
                    self.state_button(
                        "signer-toggle-passkey-mode",
                        pick(st.safe_use_passkey, "Use Passkey: ON", "Use Passkey: OFF"),
                        !pk_status.key_enrolled,
                        |s| {
                            s.safe_use_passkey = !s.safe_use_passkey;
                            s.invalidate_clear_sign(
                                "Safe passkey signer toggled — re-stage review.",
                            );
                        },
                        cx,
                    ),
                ),
                cx,
            ),
            readout_row(
                "signer-zodiac-cap-diag",
                "Zodiac Roles Daily Spend Cap",
                cap_sub,
                format_usd_micros(SAFE_ZODIAC_CAP_MICRO_USD),
                cx,
            ),
            pf_row(
                "Safe execTransaction Clear-Sign",
                format!(
                    "Live EIP-712 domainSeparator, structHash, safeTxHash (chain {active_chain}, nonce {live_nonce})."
                ),
                btn_pair(
                    self.state_button(
                        "signer-toggle-safe-mode",
                        pick(use_safe, "Safe Mode: ON", "EOA Mode"),
                        false,
                        |s| {
                            s.preview.use_eoa_mode ^= true;
                            s.invalidate_clear_sign("Signer mode changed — re-stage review.");
                        },
                        cx,
                    ),
                    self.stage_btn(
                        "signer-preview-safe-exec",
                        pick(use_safe, "Review Safe Exec…", "Review EOA Call…"),
                        Btn::Primary,
                        !can_stage,
                        spec,
                        cx,
                    ),
                ),
                cx,
            ),
        ];
        if st.safe_use_passkey {
            let pk_inp = self.input_fields(
                st,
                (
                    "signer-edit-pk-contract",
                    "SafeWebAuthnSigner Contract (0x…)",
                ),
                &[("signer-pk-contract-input", 220., |i| &i.safe_passkey_signer)],
                cx,
            );
            rows.insert(4, input_strip(pk_inp));
        }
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
        grouped_rows("signer-safe-v141-group", rows, cx)
    }

    fn panel_native_signer(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        use NativeSignerSubTab::*;
        let st = panel.state;
        let body: AnyElement = match st.preview.signer_sub_tab {
            Allowances => {
                let n = allowances_for_mode(&st.allow.items, self.break_ui_mode(cx)).len();
                let open = self.open_modal_btn(
                    "signer-open-allowances-sheet",
                    "Open Virtualized Allowance Manager",
                    Btn::Primary,
                    ActivePrivateModal::AllowanceManager,
                    cx,
                );
                let title = format!(
                    "ERC-20 Allowance Scanner ({})",
                    human_plural(n, "approval", "approvals")
                );
                let rows = [
                    self.rail_runtime_status_row(st, cx),
                    pf_row(
                        title,
                        "Honest 4-state: Unlimited, Bounded, Revoke pending, Revoked.",
                        open,
                        cx,
                    ),
                ];
                grouped_rows("signer-allowances-summary", rows, cx).into_any_element()
            }
            SafeZodiac => self.render_safe_zodiac_group(panel, cx).into_any_element(),
            LocalDeFi => {
                let lbl = st.preview.defi_module.label();
                let actions = st.preview.defi_module.actions();
                let active_idx = st.defi_action_index.min(actions.len().saturating_sub(1));
                let (action_wire, action_label) = actions[active_idx];
                let inp_row = input_strip(self.input_fields(
                    st,
                    (
                        "signer-defi-edit",
                        "Enter Target / Vault / .eth, Param & Amount…",
                    ),
                    &[
                        ("signer-defi-target", 145., |i| &i.recipient),
                        ("signer-defi-param", 130., |i| &i.memo),
                        ("signer-defi-amount", 104., |i| &i.amount),
                    ],
                    cx,
                ));
                let opts = [
                    LocalDefiModule::Morpho,
                    LocalDefiModule::StakeEth,
                    LocalDefiModule::LadderCowTwap,
                    LocalDefiModule::Ens,
                ]
                .map(|m| (m, m.label()));
                let action_opts: Vec<(usize, &'static str)> = actions
                    .iter()
                    .enumerate()
                    .map(|(i, (_, l))| (i, *l))
                    .collect();
                let reading = st.defi_read_gen.is_some();
                let building = st.defi_plan_gen.is_some();
                let refresh_btn = btn(
                    "signer-defi-refresh-state",
                    pick(reading, "Reading Tor…", "Refresh State (Tor)"),
                    Btn::Ghost,
                    !panel.policy.network_allowed || reading || self.is_any_break_ui_active(cx),
                    cx.listener(|this, _, _, cx| this.refresh_live_defi_state(cx)),
                );
                let primary_action =
                    if st.preview.defi_module == LocalDefiModule::Ens && action_wire == "resolve" {
                        self.ens_btn(panel, cx)
                    } else {
                        btn(
                            "signer-defi-plan",
                            pick(
                                building,
                                "Simulating Tor…",
                                pick(
                                    !st.preview.use_eoa_mode,
                                    "Build Safe Batch Plan…",
                                    "Build Clear-Sign Plan…",
                                ),
                            ),
                            Btn::Primary,
                            !panel.policy.network_allowed
                                || building
                                || self.is_any_break_ui_active(cx),
                            cx.listener(|this, _, _, cx| this.build_and_stage_live_defi_plan(cx)),
                        )
                    };
                let diag = st.defi_status.clone().unwrap_or_else(|| {
                    if st.preview.defi_module == LocalDefiModule::Ens
                        && let Some(ref r) = st.ens_last_result
                    {
                        format!(
                            "{} → {} ({} · resolver {})",
                            r.name,
                            r.address.as_deref().unwrap_or("none"),
                            ens_badges_suffix(r),
                            middle_truncate(&r.resolver, 14)
                        )
                    } else {
                        format!(
                            "{} · Mode: {}",
                            st.preview.defi_module.description(),
                            pick(
                                !st.preview.use_eoa_mode,
                                "Safe v1.4.1 MultiSendCallOnly",
                                "EOA"
                            )
                        )
                    }
                });
                let mut rows = vec![
                    inp_row,
                    pf_row(
                        format!("{lbl} · {action_label}"),
                        diag,
                        btn_pair(refresh_btn, primary_action),
                        cx,
                    ),
                ];
                if let Some(ref live_defi) = st.defi_live_state
                    && live_defi.module == st.preview.defi_module.wire_name()
                {
                    for (k, v) in live_defi.fields.iter().take(6) {
                        rows.push(kv_sub(
                            k.clone(),
                            format!("Chain {} · Tor", live_defi.chain_id),
                            v.clone(),
                            cx,
                        ));
                    }
                }
                col()
                    .gap_2()
                    .child(choice_bar(
                        "defi-mod",
                        st.preview.defi_module,
                        &opts,
                        &self.window_id,
                        |s, m| {
                            s.preview.defi_module = m;
                            s.defi_action_index = 0;
                            s.defi_status = None;
                            s.invalidate_clear_sign("DeFi module changed — re-stage review.");
                        },
                        cx,
                    ))
                    .child(choice_bar(
                        "defi-act",
                        active_idx,
                        &action_opts,
                        &self.window_id,
                        |s, idx| {
                            s.defi_action_index = idx;
                            s.defi_status = None;
                            s.invalidate_clear_sign("DeFi action changed — re-stage review.");
                        },
                        cx,
                    ))
                    .child(grouped_rows("signer-defi-card", rows, cx))
                    .into_any_element()
            }
            HardwareClearSign => {
                let mut rows = vec![
                    pf_row(
                        "USB HID Hardware Signer (Ledger & Trezor)",
                        "USB-only enforcement, Nano S EOL block, honest boundary.",
                        self.open_modal_btn(
                            "signer-open-hw-btn",
                            "Inspect Hardware",
                            Btn::Primary,
                            ActivePrivateModal::HardwareSigner,
                            cx,
                        ),
                        cx,
                    ),
                    pf_row(
                        "ERC-7730 Clear-Sign Inspector",
                        "Inspect active decoded calldata, JCS digest, mutation lock.",
                        self.open_modal_btn(
                            "signer-open-cs-btn",
                            "Open Inspector",
                            Btn::Ghost,
                            ActivePrivateModal::ClearSign,
                            cx,
                        ),
                        cx,
                    ),
                ];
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
                            .map(|h| format!(" · {}", middle_truncate(h, 14)))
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
                rows.extend(
                    extras
                        .into_iter()
                        .flatten()
                        .map(|(id, t, v, tag)| readout_row(id, t, v, tag, cx)),
                );
                grouped_rows("signer-hw-cs-links", rows, cx).into_any_element()
            }
        };
        let tabs = [
            (Allowances, "Allowances (4-State)"),
            (SafeZodiac, "Safe v1.4.1 & Zodiac"),
            (LocalDeFi, "Local DeFi (4 Modules)"),
            (HardwareClearSign, "Hardware & Clear-Sign"),
        ];
        col()
            .gap_3()
            .child(choice_bar(
                "signer-tab",
                st.preview.signer_sub_tab,
                &tabs,
                &self.window_id,
                |s, t| s.preview.signer_sub_tab = t,
                cx,
            ))
            .child(body)
    }
}
