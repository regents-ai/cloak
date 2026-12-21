//! Ultra-lean, schema-driven rail panels for Overview + all 11 Private Funds rails.

use cloak_core::bridge::BridgeAsset;
use cloak_core::seal::{BACKUP_WARNING, SEAL_MAINNET_AUDITED, SEPOLIA_POOL, SEPOLIA_RFQ_ADAPTER};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::zama::{
    SEPOLIA_USDC_ADDRESS, SEPOLIA_WRAPPER_REGISTRY_ADDRESS, ZAMA_MAINNET_AUDITED,
};
use cloak_desktop_service::ServiceSnapshot;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    LiveDefiPlanRequest, PrivateQuoteRequest, RailConnectionState, ZeroizingText,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AZTEC_MAINNET_LOCKED, HEGOTA_DEVNET_CHAIN_ID, MONERIUM_EURE_GNOSIS_V2_HEX, MONERIUM_PROD_HOST,
    MONERIUM_SANDBOX_HOST, MoneriumDailyCapLedger, PQAI_MAINNET_LOCKED, PrivateClearSignRequest,
    PrivateFundsPostureDecision, PrivateFundsRailId, SealBackupGate, evaluate_safe_zodiac_policy,
    format_eur_cents, format_fiat_minor, format_iban_display, format_zatoshis_exact,
    parse_eur_cents, validate_aztec_revolut_handoff, validate_iban_mod97,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, LucideIcon, NoticeTone, QrMatrix, act_btn, action_group, banner, btn,
    btn_pair, capped_input, card_box, choice_strip, col, empty_state_card, encode_qr, end_truncate,
    ensure_global_window_eviction, format_usd_micros, grouped_rows, header_bar, human_plural,
    kv_sub, lucide_icon, metrics_rows, middle_truncate, pick, qr_code_card, quiet_value, row_wrap,
    selectable_row, status_pill, v_btn, v_primary, v_row_btn, window_mount_hook, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::Button,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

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

pub(super) fn funds_session_open(snapshot: &ServiceSnapshot) -> bool {
    !snapshot.locked
        && !snapshot.offline_session_enforced
        && snapshot.security_profile != SecurityProfile::LocalOnly
}

fn qr_context(st: &PrivateFundsUiState, sess: &AppSession) -> Option<QrContext> {
    if sess.locked
        || st.privacy_shield_hidden
        || sess.offline_session_enforced
        || sess.security_profile == SecurityProfile::LocalOnly
    {
        return None;
    }
    Some(QrContext {
        rail: st.active_rail,
        ui_generation: st.ui_generation,
        service_generation: sess.service_generation,
        policy_epoch: sess.policy_epoch,
    })
}

cloak_ui_kit::impl_window_store_global!(tuple PrivateFundsQrGlobal, Option<PrivateFundsQrSlot>);
use wallet_clear_sign_core::{
    SAFE_MULTISEND_CALL_ONLY_V141_HEX, SafeTxInputCore, format_exact_decimal,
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
    ActivePrivateModal, LocalDefiModule, MoneriumEnvChoice, NativeSignerSubTab, OverviewTab,
    PqaiDevnetChoice, PrivateFundsUiState, SharedInputs, StagedConfirmEffect, WalletRead,
    copy_owned_secret_to_clipboard, ensure_window_inputs, locate_and_verify_sidecar_binary,
    parse_nonzero_evm_addr, parse_positive_decimal_units, parse_positive_micro_usd,
    scrub_owned_clipboard_if_matching, wipe_opt_secret, with_window_state,
};

pub(super) fn ppv2_chain_meta(chain: &str) -> (u64, bool) {
    match chain {
        "Ethereum" => (1, true),
        "Sepolia" => (11_155_111, false),
        _ => (8453, true),
    }
}

type InputFieldSpec = (&'static str, f32, fn(&SharedInputs) -> &Entity<InputState>);

fn inp_flex(id: &'static str, min_w_px: f32, state: &Entity<InputState>) -> Div {
    div()
        .flex_1()
        .min_w(px(min_w_px))
        .child(Input::new(state).id(id))
}

fn rail_readout(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    detail: impl Into<String>,
    value: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    selectable_row(id, title, detail, true, quiet_value(value, cx), cx)
}

// Keep the gallery query local to this view. The activity and transaction filters have their own lifetime.
#[derive(IntoElement)]
struct RailGallery {
    generation: u64,
    cards: Vec<(PrivateFundsRailId, &'static str, Stateful<Div>)>,
    preview: bool,
}

impl RenderOnce for RailGallery {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = pick(
            self.preview,
            "private-preview-rail-search",
            "private-rail-search",
        );
        let filter = window.use_keyed_state((key, self.generation), cx, |w, cx| {
            capped_input(w, cx, "Filter private rails", 120)
        });
        let query = filter.read(cx).value().trim().to_lowercase();
        let mut cards = self
            .cards
            .into_iter()
            .filter_map(|(rail, status, card)| {
                let spec = rail.spec();
                (query.is_empty()
                    || [
                        spec.title,
                        spec.short_label,
                        spec.summary,
                        spec.network_label,
                        status,
                    ]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query)))
                .then_some(card)
            })
            .peekable();
        let columns = if window.viewport_size().width < cx.theme().font_size * 46. {
            1
        } else {
            2
        };
        let search = h_flex()
            .w(px(256.))
            .max_w_full()
            .min_w_0()
            .px(px(9.))
            .py(px(3.))
            .gap(px(6.))
            .rounded_full()
            .bg(cx.theme().foreground.opacity(0.06))
            .child(lucide_icon(LucideIcon::Search, 13.).text_color(cx.theme().muted_foreground))
            .child(
                Input::new(&filter)
                    .id("private-rail-filter")
                    .appearance(false)
                    .cleanable(true)
                    .small()
                    .flex_1()
                    .min_w_0(),
            );
        let results = if cards.peek().is_none() {
            let clear = act_btn(
                "private-rail-clear",
                "Clear Filter",
                Btn::Ghost,
                move |_, window, cx| {
                    filter.update(cx, |input, cx| input.set_value("", window, cx));
                },
            );
            empty_state_card(
                "private-rail-empty",
                "No Matching Private Rails",
                "Try a name, network or status.",
                Some(clear.into_any_element()),
                cx,
            )
        } else {
            div()
                .id("private-overview-rails")
                .w_full()
                .min_w_0()
                .grid()
                .grid_cols(columns)
                .gap(px(12.))
                .children(cards)
        };
        col()
            .gap(px(14.))
            .child(
                wrap_bar().justify_between().child(search).child(
                    quiet_value(
                        "Switching rails locks Cloak and clears copied wallet data.",
                        cx,
                    )
                    .min_w_0()
                    .max_w_full(),
                ),
            )
            .child(results)
    }
}

// The ten sites listed in the release's ShieldedWalletView. The local signer has no public site.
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
    if let Some((tone, title, body)) = notice {
        c = c.child(banner(tone, title, body, cx));
    }
    if !metrics.is_empty() {
        c = c.child(metrics_rows(metrics, cx));
    }
    c.child(grouped_rows(group_id, rows, cx))
}

fn state_action(
    update: fn(&mut PrivateFundsUiState),
) -> impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) {
    move |view, cx| view.pf_update(cx, update)
}

impl PrivateFundsUiState {
    pub(super) fn focus_modal(&mut self, modal: ActivePrivateModal) {
        if modal != ActivePrivateModal::ClearSign {
            self.discard_pool_review();
        }
        if modal == ActivePrivateModal::SeedRecovery
            && self.active_rail == PrivateFundsRailId::PrivacyPoolsV2
        {
            self.select_import_chain(ppv2_chain_meta(self.ppv2_chain).0);
        }
        self.active_modal = modal;
        self.pending_modal_focus = modal != ActivePrivateModal::None;
    }
}

impl WorkspaceWindow {
    fn private_qr_slot<'a>(&self, cx: &'a App) -> Option<&'a PrivateFundsQrSlot> {
        cx.try_global::<PrivateFundsQrGlobal>()?
            .0
            .windows
            .get(&self.window_id)?
            .as_ref()
    }

    /// Evicts any cached Private Funds receive QR matrix for this window immediately on lock,
    /// teardown, privacy shield toggle, or leaving Private Funds.
    pub(crate) fn evict_private_funds_qr_slot(&self, cx: &mut App) {
        if self.private_qr_slot(cx).is_some() {
            *cx.default_global::<PrivateFundsQrGlobal>()
                .0
                .entry_mut(&self.window_id) = None;
        }
    }

    /// Renders a toggleable receive/deposit QR card backed strictly by a pre-encoded `Arc<QrMatrix>`
    /// cached on user click (zero per-render QR encoding) and evicted on rail/generation/posture changes.
    fn render_receive_qr_row(
        &self,
        key: &'static str,
        title: impl Into<SharedString>,
        payload: &str,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (st, sess) = (panel.state, panel.session);
        let context = qr_context(st, sess);
        let blocked = context.is_none();
        let live_context = |this: &Self, cx: &mut Context<Self>| {
            let session = this.session.read(cx).clone();
            with_window_state(cx, &this.window_id, |s| qr_context(s, &session))
        };
        let masked_display = mask_if_shielded(payload, st.privacy_shield_hidden || sess.locked);
        let cached = self
            .private_qr_slot(cx)
            .filter(|slot| {
                slot.card_key == key
                    && slot.payload.as_ref() == payload
                    && Some(slot.context) == context
            })
            .map(|slot| slot.matrix.clone());
        let is_open = cached.is_some();
        let payload_owned: Arc<str> = Arc::from(payload);
        let copy_payload = Arc::clone(&payload_owned);
        let win_hook = self.window_id.clone();
        let toggle = btn(
            format!("pf-qr-toggle-{key}"),
            if is_open {
                "Hide QR"
            } else {
                match key {
                    "overview-wallet-eoa" | "zcash-unified-addr" => "Show Receive QR",
                    "aztec-handoff" => "Show Handoff QR",
                    _ => "Show Destination QR",
                }
            },
            Btn::Ghost,
            blocked,
            cx.listener(move |this, _, _, cx| {
                let Some(context) = live_context(this, cx) else {
                    this.evict_private_funds_qr_slot(cx);
                    cx.notify();
                    return;
                };
                let slot = cx
                    .default_global::<PrivateFundsQrGlobal>()
                    .0
                    .entry_mut(&this.window_id);
                if slot.as_ref().is_some_and(|cached| {
                    cached.card_key == key
                        && cached.payload == payload_owned
                        && cached.context == context
                }) {
                    *slot = None;
                } else {
                    *slot = Some(PrivateFundsQrSlot {
                        card_key: key,
                        payload: Arc::clone(&payload_owned),
                        context,
                        matrix: encode_qr(payload_owned.as_bytes()),
                    });
                }
                cx.notify();
            }),
        );
        let mut wrap = v_flex()
            .w_full()
            .min_w_0()
            .child(window_mount_hook(move |window, cx| {
                ensure_global_window_eviction::<Option<PrivateFundsQrSlot>, PrivateFundsQrGlobal>(
                    &win_hook, window, cx,
                );
            }))
            .child(selectable_row(
                format!("pf-qr-addr-{key}"),
                title,
                masked_display,
                true,
                btn_pair(
                    btn(
                        format!("pf-qr-copy-{key}"),
                        "Copy",
                        Btn::Ghost,
                        blocked,
                        cx.listener(move |this, _, _, cx| {
                            if live_context(this, cx).is_none() {
                                return;
                            }
                            copy_owned_secret_to_clipboard(
                                cx,
                                &this.window_id,
                                &this.service,
                                &copy_payload,
                            );
                        }),
                    ),
                    toggle,
                ),
                cx,
            ));
        if let Some(matrix) = cached {
            wrap = wrap.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .pb_3()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(qr_code_card(format!("pf-qr-card-{key}"), matrix, 136.0, cx))
                    .child(quiet_value(
                        "Verify address characters carefully before sending funds.",
                        cx,
                    )),
            );
        }
        wrap.into_any_element()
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
            .is_some_and(|slot| Some(slot.context) != context)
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
                let tabs = choice_bar(
                    "pf-overview",
                    st.overview_tab,
                    &[
                        (Balances, "Balances"),
                        (Activity, "Activity"),
                        (FundAi, "Fund AI"),
                        (Swaps, "Swaps"),
                    ],
                    &self.window_id,
                    PrivateFundsUiState::select_overview,
                    cx,
                );
                let content = match st.overview_tab {
                    Balances => self.panel_overview(panel, funds, cx).into_any_element(),
                    _ if context.is_none() => {
                        let message = pick(
                            st.privacy_shield_hidden,
                            "Select Show Balances to view details.",
                            &p.headline,
                        );
                        quiet_value(message.to_owned(), cx).into_any_element()
                    }
                    Activity => self.panel_activity(st, cx),
                    FundAi | Swaps => self.panel_wallet_quote(panel, cx),
                };
                col().gap_3().child(tabs).child(content).into_any_element()
            }
            R::PrivacyPoolsV2 => self.panel_ppv2(panel, cx).into_any_element(),
            R::Railgun => self.panel_railgun(panel, cx).into_any_element(),
            R::Zcash => self.panel_zcash(panel, cx).into_any_element(),
            R::PqaiEthereum => self.panel_pqai(st, cx).into_any_element(),
            R::Tacit => self.panel_tacit(panel, cx).into_any_element(),
            R::Seal => self.panel_seal(panel, cx).into_any_element(),
            R::Aztec => self.panel_aztec(panel, cx).into_any_element(),
            R::Zama => self.panel_zama(panel, cx).into_any_element(),
            R::Monerium => self.panel_monerium(panel, cx).into_any_element(),
            R::GnosisVpn => self.panel_gnosis_vpn(panel, cx).into_any_element(),
            R::NativeSignerDefi => self.panel_native_signer(panel, cx).into_any_element(),
        }
    }

    pub(super) fn state_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        disabled: bool,
        f: fn(&mut PrivateFundsUiState),
        cx: &mut Context<Self>,
    ) -> Button {
        v_btn(id, label, Btn::Ghost, disabled, state_action(f), cx)
    }

    fn cs_btn(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        flags: (Btn, bool),
        spec: RailClearSignSpec,
        cx: &mut Context<Self>,
    ) -> Button {
        let (kind, disabled) = flags;
        v_btn(
            id,
            label,
            kind,
            disabled,
            move |this, cx| this.stage_rail_clear_sign(spec.clone(), None, cx),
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
        let (installed, kind, disabled) = flags;
        btn(
            id,
            pick(installed, labels.0, labels.1),
            kind,
            disabled,
            cx.listener(move |this, _, _, cx| {
                let result = verify(this);
                this.pf_update(cx, |s| {
                    set_flag(s, result.is_ok());
                    match result {
                        Ok(message) => s.set_status(message),
                        Err(error) => s.set_error(error),
                    }
                });
            }),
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
        env_var: &str,
        bin_stem: &str,
        subdirs: &[&str],
    ) -> Result<String, String> {
        let name = format!("{bin_stem}{}", std::env::consts::EXE_SUFFIX);
        let dir = self.service.data_dir();
        let path = locate_and_verify_sidecar_binary(env_var, &[&name], &dir, subdirs)?;
        Ok(format!("Verified {bin_stem} binary ({}).", path.display()))
    }

    pub(super) fn edit_inputs(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> AnyElement {
        act_btn(
            id,
            label,
            Btn::Ghost,
            cx.listener(|this, _, window, cx| {
                ensure_window_inputs(window, cx, &this.window_id);
                cx.notify();
            }),
        )
        .into_any_element()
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
        if let &[(id, width, field)] = fields {
            return inp_flex(id, width, field(inp)).into_any_element();
        }
        let inputs = fields
            .iter()
            .map(|&(id, width, field)| inp_flex(id, width, field(inp)));
        wrap_bar().flex_1().children(inputs).into_any_element()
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
        let overview = st.active_rail == PrivateFundsRailId::Overview;
        let prod = st.monerium_env == MoneriumEnvChoice::Production;
        let p = self
            .service
            .evaluate_rail_posture(rail, prod, st.monerium_prod_opted_in, false);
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
                    Some(bal) if !overview => {
                        let balance = mask_if_shielded(bal, st.privacy_shield_hidden);
                        format!("{balance} · {}", rt.detail)
                    }
                    _ => rt.detail.clone(),
                };
                let label = pick(
                    rail == PrivateFundsRailId::PrivacyPoolsV2
                        && rt.connection == RailConnectionState::ConnectedSynced,
                    "Wallet connected",
                    rt.connection.label(),
                );
                (label, tone, detail)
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
        cx: &Context<Self>,
    ) -> AnyElement {
        let rail = st.active_rail;
        let (badge, tone, detail, teardown) = self.rail_status(st, rail);
        let probing = st.rails_status_gen.is_some();
        let action = btn(
            format!("pf-rail-refresh-{}", rail.key()),
            pick(probing, "Checking…", "Refresh"),
            Btn::Ghost,
            probing || teardown || st.last_locked,
            cx.listener(move |this, _, _, cx| {
                if rail == PrivateFundsRailId::PrivacyPoolsV2 {
                    this.refresh_all_stores(cx);
                }
                this.refresh_private_rails_runtime_status(cx);
            }),
        );
        pf_row(
            rail.spec().title,
            detail,
            btn_pair(status_pill(badge, tone, cx), action),
            cx,
        )
    }

    fn ens_button(&self, panel: RailPanel<'_>, cx: &Context<Self>) -> Button {
        use PrivateFundsRailId as R;
        let rail = panel.state.active_rail;
        let (id, style) = match rail {
            R::PrivacyPoolsV2 => ("ppv2-resolve-ens", Btn::Ghost),
            R::Railgun => ("railgun-check-ens", Btn::Ghost),
            R::NativeSignerDefi => ("signer-defi-resolve-ens", Btn::Primary),
            _ => unreachable!(),
        };
        let busy = panel.state.ens_resolve_gen.is_some();
        let label = if rail == R::Railgun {
            pick(busy, "Checking Tor…", "Check .eth Linkability")
        } else {
            pick(busy, "Resolving Tor…", "Resolve .eth Over Tor")
        };
        btn(
            id,
            label,
            style,
            !panel.policy.network_allowed || busy || self.is_any_break_ui_active(cx),
            cx.listener(move |this, _, _, cx| this.resolve_private_ens_over_tor(rail, cx)),
        )
    }

    fn resolve_private_ens_over_tor(&self, rail: PrivateFundsRailId, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !funds_session_open(&live) || !live.tor_available {
            self.pf_update(cx, |s| {
                s.set_error(
                    "Unlock Private Funds and connect to the Tor proxy before resolving an ENS name.",
                );
            });
            return;
        }
        let win_id = self.window_id.clone();
        let prep = with_window_state(cx, &win_id, |s| {
            let name = s.recipient_draft.trim().to_owned();
            if name.is_empty() || !name.to_ascii_lowercase().ends_with(".eth") {
                s.set_error("Enter a .eth name in the target input field to resolve over Tor.");
                return None;
            }
            let seq = s.next_async_seq();
            s.ens_resolve_gen = Some(seq);
            s.set_status(format!("Resolving {name} strictly over isolated Tor…"));
            Some((s.ui_generation, seq, name))
        });
        cx.notify();
        let Some((ui_gen, seq, name)) = prep else {
            return;
        };
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        let name_req = name.clone();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { svc.resolve_ens_over_tor(&name_req) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let Ok(now) = this.service.snapshot() else {
                    return;
                };
                if !funds_session_open(&now)
                    || !now.tor_available
                    || now.service_generation != sgen
                    || now.policy_epoch != epoch
                {
                    with_window_state(cx, &win_id, |s| {
                        if s.ens_resolve_gen == Some(seq) {
                            s.ens_resolve_gen = None;
                        }
                    });
                    return;
                }
                this.pf_update(cx, |s| {
                    if s.ui_generation != ui_gen || s.ens_resolve_gen != Some(seq) {
                        return;
                    }
                    s.ens_resolve_gen = None;
                    if !s.recipient_draft.trim().eq_ignore_ascii_case(&name) {
                        return;
                    }
                    match res {
                        Ok(resolved) => {
                            if let Some(ref addr) = resolved.address {
                                s.ppv2_ens_resolved = Some((resolved.name.clone(), addr.clone()));
                                if rail == PrivateFundsRailId::Railgun {
                                    let self_linked = s
                                        .wallet_public_address
                                        .as_deref()
                                        .is_some_and(|eoa| eoa.eq_ignore_ascii_case(addr));
                                    s.railgun_self_link_warning = Some(if self_linked {
                                        format!(
                                            "SELF-LINK WARNING: {} resolves to your opened deposit EOA ({addr}). Use a separate recipient.",
                                            resolved.name
                                        )
                                    } else {
                                        format!(
                                            "Verified over isolated Tor: {} → {addr} (no match with opened deposit EOA).",
                                            resolved.name
                                        )
                                    });
                                }
                                s.set_status(format!(
                                    "Resolved {} → {addr} over isolated Tor.",
                                    resolved.name
                                ));
                            } else {
                                s.ppv2_ens_resolved = None;
                                s.set_error(format!(
                                    "ENS {} returned no EVM address record over Tor.",
                                    resolved.name
                                ));
                            }
                            s.ens_last_result = Some(resolved);
                        }
                        Err(err) => {
                            if rail == PrivateFundsRailId::Railgun {
                                s.railgun_self_link_warning = Some(err.to_string());
                            }
                            s.set_error(err.to_string());
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn reveal_railgun_viewing_key_live(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !funds_session_open(&live) {
            return;
        }
        let win_id = self.window_id.clone();
        let request = with_window_state(cx, &win_id, |s| {
            if s.railgun_viewing_key_revealed.is_some() {
                wipe_opt_secret(&mut s.railgun_viewing_key_revealed);
                s.set_status("RAILGUN viewing key hidden and wiped from RAM.");
                return None;
            }
            let seq = s.next_async_seq();
            s.railgun_vk_busy_gen = Some(seq);
            s.set_status("Confirm your identity to reveal the RAILGUN 0zk viewing key…");
            Some((s.ui_generation, seq))
        });
        let Some((ui_gen, seq)) = request else {
            scrub_owned_clipboard_if_matching(cx, &win_id, None, &self.service);
            cx.notify();
            return;
        };
        cx.notify();
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        let rx = svc.request_owner_presence_async(
            "Confirm it is you to export your RAILGUN 0zk viewing key.",
            sgen,
        );
        cx.spawn(async move |weak, cx| {
            let auth = rx.recv().await
                .map_err(|_| "Owner authentication did not complete.".to_owned())
                .and_then(|result| result.map_err(|e| e.to_string()));
            let current = |s: &PrivateFundsUiState| {
                s.ui_generation == ui_gen && s.railgun_vk_busy_gen == Some(seq)
            };
            let session_matches = |now: &ServiceSnapshot| {
                funds_session_open(now) && now.service_generation == sgen && now.policy_epoch == epoch
            };
            let clear_busy = |s: &mut PrivateFundsUiState| {
                if s.railgun_vk_busy_gen == Some(seq) {
                    s.railgun_vk_busy_gen = None;
                }
            };
            let presence = weak.update(cx, |this, cx| {
                let presence = match auth {
                    Ok(p) => p,
                    Err(message) => {
                        let restricted = this.pf_posture_stale(sgen, epoch);
                        this.pf_update(cx, |s| {
                            if current(s) {
                                clear_busy(s);
                                if !restricted {
                                    s.set_error(message);
                                }
                            }
                        });
                        return None;
                    }
                };
                let now = this.service.snapshot().ok()?;
                if session_matches(&now) && with_window_state(cx, &win_id, |s| current(s)) {
                    return Some(presence);
                }
                with_window_state(cx, &win_id, clear_busy);
                cx.notify();
                None
            });
            let Ok(Some(presence)) = presence else { return };
            let vk_res = cx
                .background_executor()
                .spawn(async move {
                    svc.reveal_railgun_viewing_key(&presence)
                        .map(ZeroizingText::new)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let Ok(now) = this.service.snapshot() else {
                    return;
                };
                if !session_matches(&now) {
                    with_window_state(cx, &win_id, clear_busy);
                    return;
                }
                this.pf_update(cx, |s| {
                    if !current(s) {
                        return;
                    }
                    clear_busy(s);
                    match vk_res {
                        Ok(mut vk) => {
                            s.railgun_viewing_key_revealed = Some(vk.take());
                            s.set_status("RAILGUN viewing key revealed in volatile RAM (wipes on hide/lock/switch).");
                        }
                        Err(err) => s.set_error(err.to_string()),
                    }
                });
            });
        })
        .detach();
    }

    fn panel_activity(&self, st: &PrivateFundsUiState, cx: &mut Context<Self>) -> AnyElement {
        const PAGE: usize = 16;
        let mode = self.break_ui_mode(cx);
        let activity = &st.activity;
        use super::state::ActivityLoad::*;
        let saved = match &activity.load {
            _ if mode != BreakUiMode::Normal => Arc::default(),
            Ready(rows) => rows.clone(),
            Failed => {
                return v_row_btn(
                    "Couldn’t read wallet activity",
                    "Check the wallet connection.",
                    ("pf-activity-retry", "Retry", Btn::Ghost, false),
                    state_action(|s| s.activity.load = Idle),
                    cx,
                );
            }
            Idle | Reading(_) => {
                if matches!(activity.load, Idle) {
                    self.load_wallet_activity(st, cx);
                }
                return quiet_value("Reading activity…", cx).into_any_element();
            }
        };
        let previews = rail_rows_for_mode_with_live(st, st.active_rail, mode, &[])
            .into_iter()
            .map(|row| ActivityEntry {
                source: "Previews",
                network: "Local",
                updated: String::new(),
                row,
            })
            .collect::<Vec<_>>();
        let query = st.filter_query.trim().to_ascii_lowercase();
        let filter = activity.filter;
        let matches = move |e: &&ActivityEntry| {
            (filter.is_empty() || filter == e.source) && e.row.matches(&query)
        };
        let entries: Vec<_> = saved.iter().chain(&previews).filter(&matches).collect();
        let count = entries.len();
        let pages = count.div_ceil(PAGE).max(1);
        let page = activity.page.min(pages - 1);
        let rows = entries
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|entry| {
                let mut row = entry.row.clone();
                if !entry.updated.is_empty() {
                    row.secondary = format!("{} · {}", entry.updated, row.secondary);
                }
                row
            })
            .collect();
        let actions = wrap_bar()
            .child(self.state_button(
                "pf-activity-refresh",
                "Refresh",
                mode != BreakUiMode::Normal,
                |s| s.activity.load = Idle,
                cx,
            ))
            .child(btn(
                "pf-activity-export",
                "Export redacted CSV",
                Btn::Ghost,
                mode != BreakUiMode::Normal || count == 0,
                cx.listener(move |this, _, _, cx| {
                    let csv = activity_csv(saved.iter().chain(&previews).filter(&matches));
                    this.export_wallet_activity(csv, cx);
                }),
            ))
            .children(
                [
                    ("Previous", page.saturating_sub(1)),
                    ("Next", (page + 1).min(pages - 1)),
                ]
                .map(|(label, target)| {
                    btn(
                        format!("pf-activity-{label}"),
                        label,
                        Btn::Ghost,
                        target == page,
                        cx.listener(move |this, _, _, cx| {
                            this.pf_update(cx, |s| {
                                s.activity.page = target;
                                s.rail_list_scroll = UniformListScrollHandle::new();
                            })
                        }),
                    )
                }),
            );
        let filters = [
            ("", "All"),
            ("Reviews", "Reviews"),
            ("Transactions", "Transactions"),
            ("Previews", "Previews"),
        ];
        let chips = choice_bar(
            "pf-activity-filter",
            filter,
            &filters,
            &self.window_id,
            |s, filter| {
                s.activity.filter = filter;
                s.activity.page = 0;
                s.rail_list_scroll = UniformListScrollHandle::new();
            },
            cx,
        );
        let note = "Latest 64 reviews plus transactions and local previews. Export omits addresses, hashes and memos.";
        col()
            .child(chips)
            .child(header_bar(
                format!("{count} matches · Page {} of {pages}", page + 1),
                Some(note.into()),
                Some(actions.into_any_element()),
                cx,
            ))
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
        options: &[(T, &'static str)],
        set: fn(&mut PrivateFundsUiState, T),
        cx: &Context<Self>,
    ) -> Div {
        let (wid, weak) = (self.window_id.clone(), cx.weak_entity());
        choice_strip(id, options, active, move |value, _, cx| {
            with_window_state(cx, &wid, |s| {
                set(s, value);
                s.discard_quote();
            });
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
    }

    fn panel_wallet_quote(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> AnyElement {
        use BridgeAsset::{BaseUsdc, EthereumEth, TempoUsdce};
        let st = panel.state;
        let fixture = self.service.is_fixture_mode();
        let ai = st.overview_tab == OverviewTab::FundAi;
        let live_swap = !ai && !fixture;
        let mut assets =
            [BaseUsdc, EthereumEth, TempoUsdce].map(|asset| (asset, asset.short_label()));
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
        let precision = if fixture { decimals } else { decimals.min(8) };
        let amount = parse_positive_decimal_units(&st.amount_draft, precision);
        let recipient = if st.recipient_draft.trim().is_empty() && ai {
            Ok(None)
        } else {
            parse_nonzero_evm_addr(&st.recipient_draft).map(Some)
        };
        let hint = if !panel.policy.network_allowed {
            Some(panel.policy.headline.as_str())
        } else if !fixture && self.break_ui_mode(cx) != BreakUiMode::Normal {
            Some("Leave the preview to request a wallet quote.")
        } else if !fixture && st.wallet_chain_id != Some(src.chain_id()) {
            Some("Open the source wallet in Vault & Seed.")
        } else if !ai && fixture && src == dst {
            Some("Choose different assets for the swap.")
        } else if amount.is_err() {
            Some(if precision == 8 {
                "Enter a positive amount with up to eight decimal places."
            } else {
                "Enter a positive amount in the source asset’s units."
            })
        } else if recipient.is_err() {
            Some("Enter a valid, nonzero Ethereum address. Check mixed-case spelling.")
        } else if ai
            && !fixture
            && st
                .wallet_public_address
                .as_ref()
                .is_some_and(|owner| owner.eq_ignore_ascii_case(st.recipient_draft.trim()))
        {
            Some("Use the provider’s deposit address or leave it blank.")
        } else {
            None
        };
        let exact = amount
            .map(|u| format_exact_decimal(u, precision, true))
            .unwrap_or_default();
        let (to, route, destination_chain_id, destination_token_symbol) = if live_swap {
            // CoW exchanges tokens on one chain. Across bridges the same token.
            let bar = self.quote_choice(
                "pf-quote-target",
                st.swap_to_base,
                &[(true, "Base WETH"), (false, "Ethereum USDC")],
                |s, base| s.swap_to_base = base,
                cx,
            );
            if st.swap_to_base {
                (bar, "Base WETH".to_owned(), 8453, "WETH")
            } else {
                (bar, "Ethereum USDC".to_owned(), 1, "USDC")
            }
        } else {
            let targets = if ai { &providers } else { &assets };
            let Some((_, destination)) = targets.iter().find(|(asset, _)| *asset == dst) else {
                return quiet_value("Destination unavailable.", cx).into_any_element();
            };
            let bar = self.quote_choice(
                "pf-quote-target",
                dst,
                targets,
                |s, asset| s.quote_target = asset,
                cx,
            );
            let route = if ai {
                format!("{destination} ({})", dst.short_label())
            } else {
                dst.short_label().to_owned()
            };
            (bar, route, dst.chain_id(), dst.symbol())
        };
        let source = pick(live_swap && src == EthereumEth, "WETH", src.symbol());
        let slippage = st.slippage_bps;
        let request = PrivateQuoteRequest {
            source_chain_id: src.chain_id(),
            source_token_symbol: source,
            source_amount_decimal: exact,
            destination_chain_id,
            destination_token_symbol,
            max_slippage_bps: slippage as u32,
            recipient_address: recipient.unwrap_or_default(),
        };
        let review_title = pick(ai, "Fund AI", "Swap assets");
        let mut spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Overview,
            pick(ai, "preview.fund_ai", "preview.swap"),
            review_title,
            (src.chain_id(), true),
            request
                .recipient_address
                .clone()
                .unwrap_or_else(|| "No provider deposit address".into()),
            format!(
                "{} {} {source} → {route} · Max slippage {}.{:02}%",
                request.source_amount_decimal,
                src.chain_name(),
                slippage / 100,
                slippage % 100
            ),
            "Preview only. No signature or transfer.",
        );
        spec.token = Some((source.into(), decimals));
        let from = self.quote_choice(
            "pf-quote-source",
            src,
            if fixture { &assets } else { &assets[..2] },
            |s, asset| s.quote_source = asset,
            cx,
        );
        let options = [(30, "0.3%"), (50, "0.5%"), (100, "1%"), (200, "2%")];
        let slip = self.quote_choice(
            "pf-quote-slip",
            slippage,
            &options,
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
        let review = btn(
            "pf-quote-preview",
            pick(fixture, "Review request", "Preview quote"),
            Btn::Primary,
            hint.is_some() || st.wallet_views.pending.is_some(),
            cx.listener(move |this, _, _, cx| {
                this.stage_rail_clear_sign(spec.clone(), None, cx);
                if !fixture {
                    let request = request.clone();
                    this.load_wallet_view(
                        WalletRead::Quote,
                        move |svc| {
                            if ai {
                                svc.private_ai_fund_quote(request)
                            } else {
                                svc.private_swap_quote(request)
                            }
                        },
                        |s, quote| s.wallet_views.quote = Some(quote),
                        cx,
                    );
                }
            }),
        );
        let destination_label = pick(ai, "Optional provider address", "Recipient address");
        let note = if fixture {
            "Fixture preview. No funds move."
        } else if live_swap && src.chain_id() == destination_chain_id {
            "Mainnet preview only. CoW receives the recipient address to price this swap."
        } else {
            "Mainnet preview only. No signature or transfer."
        };
        let rows = [
            pf_row("From", "", from, cx),
            pf_row(pick(ai, "Provider", "To"), route, to, cx),
            pf_row("Max slippage", "", slip, cx),
            input,
            pf_row(
                destination_label,
                hint.unwrap_or("Editing any field cancels the preview.")
                    .to_owned(),
                review,
                cx,
            ),
        ];
        action_group("pf-quote", review_title, Some(note.into()), rows, cx).into_any_element()
    }

    fn review_rail_website(&self, url: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let session = self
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
                session.is_none(),
                move |_, window, cx| {
                    window.close_dialog(cx);
                    if let Some((generation, epoch)) = session
                        && owner
                            .read_with(cx, |ws, cx| {
                                !ws.is_any_break_ui_active(cx)
                                    && !ws.pf_posture_stale(generation, epoch)
                            })
                            .unwrap_or(false)
                    {
                        cx.open_url(url);
                    }
                },
            );
            dialog
                .title("Open external link?")
                .centered()
                .w(px(420.))
                .child(quiet_value(
                    if session.is_some() {
                        "Your browser will connect directly outside Cloak."
                    } else {
                        "Browser access is unavailable in this mode."
                    },
                    cx,
                ))
                .child(cloak_ui_kit::selectable_text("private-site-url", url, cx))
                .footer(btn_pair(
                    act_btn(
                        "private-site-cancel",
                        "Cancel",
                        Btn::Ghost,
                        |_, window, cx| {
                            window.close_dialog(cx);
                        },
                    ),
                    open,
                ))
        });
    }

    fn panel_overview(
        &self,
        panel: RailPanel<'_>,
        funds: &FundsStore,
        cx: &mut Context<Self>,
    ) -> Div {
        let st = panel.state;
        let break_mode = self.break_ui_mode(cx);
        let h = st.privacy_shield_hidden || panel.session.locked;
        let mut pos_rows: Vec<AnyElement> = match break_mode {
            BreakUiMode::One => vec![kv_sub(
                "Preview Shielded Vault (1)",
                "Dev /break-ui single-item fixture · Holds: 0.00",
                mask_if_shielded("1.00 USDC", h),
                cx,
            )],
            BreakUiMode::WorstCase => vec![kv_sub(
                end_truncate("aleksandra-wisniewska-kowalczyk-safe-v141-treasury.eth", 44),
                "Dev /break-ui stress · Holds: 999,999.999999 USDC",
                mask_if_shielded("999,999,999.999999 USDC", h),
                cx,
            )],
            _ if break_mode == BreakUiMode::Empty || funds.positions.is_empty() => vec![kv_sub(
                "Observed Local Positions",
                pick(
                    break_mode == BreakUiMode::Empty,
                    "Zero custody positions synced.",
                    "No custody positions synced yet.",
                ),
                mask_if_shielded("—", h),
                cx,
            )],
            _ => funds
                .positions
                .iter()
                .enumerate()
                .map(|(ix, p)| {
                    let obs = p
                        .observed
                        .format_with_unit(panel.session.display_locale)
                        .unwrap_or_else(|_| p.observed.atomic_decimal.clone());
                    let holds = p
                        .total_unresolved_holds()
                        .map(|v| format_exact_decimal(v, p.observed.decimals, true))
                        .unwrap_or_else(|_| "—".into());
                    rail_readout(
                        format!("pf-overview-pos-{ix}"),
                        format!(
                            "{} · Holds: {}",
                            p.observed_source,
                            mask_if_shielded(&holds, h)
                        ),
                        mask_if_shielded(&p.account_id, h),
                        mask_if_shielded(&obs, h),
                        cx,
                    )
                })
                .collect(),
        };
        if break_mode == BreakUiMode::Normal
            && let Some(address) = &st.wallet_public_address
            && let Ok(value) = parse_nonzero_evm_addr(address)
        {
            pos_rows.push(self.render_receive_qr_row(
                "overview-wallet-eoa",
                "Opened EVM Custody Address QR",
                &value,
                panel,
                cx,
            ));
        }
        let runtime = &st.rails_runtime;
        for (name, status) in [
            ("EVM wallet", &runtime.wallet_sidecar),
            ("Zcash wallet", &runtime.zcash_sidecar),
        ] {
            let label = match status {
                Some(s) if s.staged && s.verified => {
                    pick(s.running, "Running · Verified", "Staged · Verified")
                }
                _ => "Not connected",
            };
            let detail = status
                .as_ref()
                .map_or("Refresh to check the wallet.", |s| &s.detail);
            pos_rows.push(kv_sub(name, detail.to_owned(), label, cx));
        }
        let summary_val = match break_mode {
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
        rails.sort_by_key(|&rail| private_rail_pin_key(rail, &pins).is_none());
        let cards = rails
            .into_iter()
            .map(|rail| {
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
                let (card, actions) = gallery::card(
                    base,
                    cx.weak_entity(),
                    (&pins, key),
                    spec.short_label,
                    (format!("overview-open-{}", rail.key()), "Open"),
                    cx,
                    move |this, w, cx| this.open_rail(rail, w, cx),
                );
                let website = rail_website(rail).map(|url| {
                    gallery::icon(
                        format!("private-website-{}", rail.key()),
                        format!("Review {} website", spec.short_label),
                        LucideIcon::ArrowUpRight,
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.review_rail_website(url, w, cx);
                    }))
                });
                let (badge, tone, detail, _) = self.rail_status(st, rail);
                let heading = h_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(private_rail_mark(rail, 22., cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(div().font_semibold().child(spec.short_label))
                            .child(status_pill(badge, tone, cx)),
                    );
                let card = card
                    .child(heading)
                    .child(quiet_value(spec.summary, cx))
                    .child(actions.mt_auto().justify_end().children(website))
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                    });
                (rail, badge, card)
            })
            .collect();
        let bkp = match &st.seal_backup_gate {
            SealBackupGate::VerifiedByBinary { .. } => "Binary Verified",
            SealBackupGate::ExportedUnverified { .. } => "Exported · Unverified",
            SealBackupGate::NotExported => "Not verified",
        };
        let probing = st.rails_status_gen.is_some();
        let refresh = btn(
            "private-refresh-rails-status",
            pick(probing, "Refreshing…", "Refresh wallet status"),
            Btn::Ghost,
            probing
                || st.last_locked
                || st.last_offline
                || st.last_profile == Some(SecurityProfile::LocalOnly),
            cx.listener(|this, _, _, cx| this.refresh_private_rails_runtime_status(cx)),
        );
        col()
            .gap_3()
            .child(metrics_rows(
                vec![
                    (
                        "Observed Custody Summary",
                        mask_if_shielded(&summary_val, h),
                        "From local wallet records",
                    ),
                    ("SEAL Backup Gate", bkp.into(), "0600 encrypted archive"),
                ],
                cx,
            ))
            .child(RailGallery {
                generation: panel.session.service_generation,
                cards,
                preview: break_mode != BreakUiMode::Normal,
            })
            .child(header_bar(
                "Wallet details",
                None,
                Some(refresh.into_any_element()),
                cx,
            ))
            .child(grouped_rows("private-overview-positions", pos_rows, cx))
    }

    fn panel_ppv2(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let (net, chain) = (panel.policy.network_allowed, st.ppv2_chain);
        let (cid, is_main) = ppv2_chain_meta(chain);
        let amt_res = parse_positive_decimal_units(&st.amount_draft, 6);
        let norm_draft = st
            .recipient_draft
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let addr_res = match st.ppv2_ens_resolved.as_ref() {
            Some((ens_name, resolved_addr)) if ens_name == &norm_draft => {
                parse_nonzero_evm_addr(resolved_addr)
            }
            _ => parse_nonzero_evm_addr(&st.recipient_draft),
        };
        let valid_target = addr_res.as_deref().unwrap_or("");
        let amt_disp = amt_res
            .as_ref()
            .map(|u| format!("{} USDC", format_exact_decimal(*u, 6, true)))
            .unwrap_or_default();
        let mk_spec = |op, head, note| {
            let mut s = RailClearSignSpec::simple(
                PrivateFundsRailId::PrivacyPoolsV2,
                op,
                head,
                (cid, is_main),
                valid_target,
                amt_disp.clone(),
                note,
            );
            s.production_opted_in = true;
            s.token = Some(("USDC".into(), 6));
            s
        };
        let shield = mk_spec(
            "ppv2.deposit",
            format!("Privacy Pools v2 Shield ({chain})"),
            "Public deposit enters 0xbow Privacy Pool over isolated Tor.",
        );
        let exit = mk_spec(
            "ppv2.relayed_withdraw",
            format!("Privacy Pools v2 Relayed Withdraw ({chain})"),
            "Relayed exit avoids paying gas from your public EOA.",
        );
        let inp_row = input_strip(self.input_fields(
            st,
            ("ppv2-edit-inputs", "USDC amount and exit recipient"),
            &[
                ("ppv2-amount-input", 116., |i| &i.amount),
                ("ppv2-target-input", 160., |i| &i.recipient),
            ],
            cx,
        ));
        let ens_sub = st
            .ppv2_ens_resolved
            .as_ref()
            .map(|(n, a)| format!("Resolved {n} → {a}"))
            .unwrap_or_else(|| "Bulk-only ASP; .eth lookups route strictly over Tor.".into());
        let session = st.rails_runtime.wallet_session;
        let connected = st.wallet_chain_id == Some(cid)
            && st.wallet_sidecar_ready()
            && st.wallet_public_address.is_some()
            && session.is_some();
        let live = !self.service.is_fixture_mode() && !self.is_any_break_ui_active(cx);
        let ready = st.ppv2_readiness.as_ref();
        let action = ready.and_then(|r| r.next_action.as_deref());
        let busy = st.wallet_views.pending.is_some()
            || st.clear_sign_dispatch_gen.is_some()
            || st.rails_status_gen.is_some();
        let max_note = ready.and_then(|r| r.max_spendable_note_by_asset.get("USDC"));
        let above_limit = max_note
            .and_then(|m| parse_positive_decimal_units(m, 6).ok())
            .zip(amt_res.as_ref().ok())
            .is_some_and(|(limit, amount)| *amount > limit);
        let (shield_ok, exit_ok, hint) = match action {
            _ if !net => (false, false, panel.policy.headline.as_str()),
            _ if !live => (
                addr_res.is_ok(),
                true,
                "Enter an amount and a 0x address to preview.",
            ),
            _ if !connected => (false, false, "Open a wallet on this network."),
            _ if matches!(st.wallet_views.pending, Some((WalletRead::Prepare, _))) => {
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
            Some("ready") if above_limit => (
                true,
                false,
                "Reduce the withdrawal to fit one note including fees.",
            ),
            Some("ready") if ready.is_some_and(|r| !r.spendable_by_asset.contains_key("USDC")) => {
                (true, false, "No spendable USDC yet.")
            }
            Some("ready") => (true, true, "Enter the amount in USDC."),
            _ => (false, false, "Refresh to check wallet readiness."),
        };
        let mut target_hint = hint.to_owned();
        if live && let Some(r) = ready {
            if !r.trees_loaded_in_memory {
                target_hint.push_str(" Sync pool to reload Merkle trees before proving.");
            }
            if !st.privacy_shield_hidden
                && let Some(max) = max_note
            {
                target_hint.push_str(&format!(" Single-note limit: {max} USDC before fees."));
            }
        }
        if let Err(reason) = &amt_res {
            target_hint.push_str(&format!(" {reason}"));
        } else if addr_res.is_err() && exit_ok {
            target_hint.push_str(" Enter a valid 0x recipient to unshield.");
        }
        let ready_to_prove = ready
            .is_some_and(|r| r.worker_available && r.artifacts_ready && r.trees_loaded_in_memory);
        let can_stage = shield_ok
            && amt_res.is_ok()
            && (!live || (ready_to_prove && !st.ppv2_unknown_outcome_pending));
        let can_exit = can_stage && exit_ok && addr_res.is_ok();
        let syncing = matches!(st.wallet_views.pending, Some((WalletRead::Pool, _)));
        let pool_detail = if !net {
            panel.policy.headline.clone()
        } else if !live {
            "Preview only. Presets fill the deposit amount.".into()
        } else if st.privacy_shield_hidden {
            "Select Show Balances to sync the pool.".into()
        } else if !connected {
            format!("Open your {chain} wallet in Vault & Seed.")
        } else if let Some(stats) = &st.wallet_views.pool {
            super::models::pool_summary(stats)
        } else {
            "Sync to check pool activity. Event counts can include repeat deposits.".into()
        };
        // USDC denominations from the wallet engine's CANONICAL_BUCKETS, never inferred crowd sizes.
        let presets = wrap_bar()
            .when(live, |bar| {
                bar.child(btn(
                    "ppv2-sync",
                    pick(syncing, "Syncing…", "Sync pool"),
                    Btn::Ghost,
                    !net || !connected || st.privacy_shield_hidden || busy,
                    cx.listener(move |this, _, _, cx| {
                        let Some(session) = session else { return };
                        this.load_wallet_view(
                            WalletRead::Pool,
                            move |svc| svc.sync_privacy_pool(cid, session),
                            |s, (stats, ready)| {
                                s.wallet_views.pool = Some(stats);
                                s.apply_pool_readiness(ready);
                            },
                            cx,
                        );
                    }),
                ))
            })
            .children(["100", "500", "1000", "5000"].map(|amount| {
                let mut deposit = shield.clone();
                deposit.amount_display = format!("{amount} USDC");
                btn(
                    format!("ppv2-amount-{amount}"),
                    deposit.amount_display.clone(),
                    Btn::Ghost,
                    !net || (!connected && live) || busy,
                    cx.listener(move |this, _, window, cx| {
                        ensure_window_inputs(window, cx, &this.window_id);
                        let input = with_window_state(cx, &this.window_id, |s| {
                            s.invalidate_clear_sign("Deposit amount changed.");
                            s.amount_draft = amount.into();
                            s.inputs.as_ref().map(|i| i.amount.clone())
                        });
                        if let Some(input) = input {
                            input.update(cx, |i, cx| i.set_value(amount, window, cx));
                        }
                        if !live && !deposit.target_address.is_empty() {
                            this.stage_rail_clear_sign(deposit.clone(), None, cx);
                        }
                        cx.notify();
                    }),
                )
            }));
        let mut review = |id, label: &'static str, kind, enabled: bool, spec| {
            self.cs_btn(id, label, (kind, !enabled), spec, cx)
        };
        let reviews = btn_pair(
            review(
                "ppv2-stage-shield",
                "Review Shield",
                Btn::Primary,
                can_stage,
                shield,
            ),
            review(
                "ppv2-stage-withdraw",
                "Review Unshield",
                Btn::Ghost,
                can_exit,
                exit,
            ),
        );
        let installed = self
            .host_readonly
            .read(cx)
            .host
            .offline_packs
            .iter()
            .any(|p| {
                p.id == "anon_funds_ppv2" && p.total_files > 0 && p.installed_files >= p.total_files
            });
        let mut rows = vec![
            self.rail_runtime_status_row(st, cx),
            pf_row(format!("{chain} pool"), pool_detail, presets, cx),
            pf_row(
                "Runtime Pack (anon_funds_ppv2)",
                "Check the files on disk against the SHA-256 manifest.",
                self.verify_button(
                    "ppv2-check-pack",
                    (
                        "Pack Verified",
                        pick(installed, "Installed · Verify Pack", "Verify Pack On Disk"),
                    ),
                    (st.ppv2_pack_verified, Btn::Ghost, !net),
                    |this| this.verify_pack("anon_funds_ppv2"),
                    |s, ok| s.ppv2_pack_verified = ok,
                    cx,
                ),
                cx,
            ),
            selectable_row(
                "ppv2-ens-resolved-text",
                "Tor .eth ENS & ASP Screening",
                ens_sub,
                st.ppv2_ens_resolved.is_some(),
                self.ens_button(panel, cx),
                cx,
            ),
            inp_row,
            selectable_row(
                "ppv2-target-hint-text",
                format!("Shield / Relayed Withdraw ({chain} · Chain {cid})"),
                target_hint,
                addr_res.is_ok(),
                reviews,
                cx,
            ),
        ];
        if let Ok(ref valid_addr) = addr_res {
            rows.push(self.render_receive_qr_row(
                "ppv2-target",
                format!("Target Address QR ({chain})"),
                valid_addr,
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
            rows.push(pf_row(
                "Pending wallet operation",
                id.clone(),
                v_primary(
                    format!("ppv2-reconcile-{id}"),
                    "Reconcile Pending",
                    !net || busy || !connected,
                    move |this: &mut WorkspaceWindow, cx| {
                        this.read_pool_status(Some(op.clone()), cx)
                    },
                    cx,
                ),
                cx,
            ));
        }
        col()
            .gap_3()
            .child(choice_bar(
                "ppv2-chain",
                st.ppv2_chain,
                &["Base", "Ethereum", "Sepolia"].map(|chain| (chain, chain)),
                &self.window_id,
                |s, c| {
                    if s.ppv2_chain != c {
                        s.ppv2_chain = c;
                        s.select_import_chain(ppv2_chain_meta(c).0);
                        s.clear_pool();
                        s.invalidate_clear_sign(
                            "Privacy Pools v2 network changed — re-stage review.",
                        );
                    }
                },
                cx,
            ))
            .child(rail_stack(
                (live && st.ppv2_unknown_outcome_pending).then(|| {
                    (
                        NoticeTone::SecurityOrange,
                        "Wallet operation needs checking",
                        "Refresh and check Activity before sending again.".into(),
                    )
                }),
                Vec::new(),
                "ppv2-status-group",
                rows,
                cx,
            ))
    }

    fn panel_railgun(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let vk_busy = st.railgun_vk_busy_gen.is_some();
        let vk_blocked = vk_busy
            || self.is_any_break_ui_active(cx)
            || panel.session.locked
            || panel.session.offline_session_enforced
            || panel.session.security_profile == SecurityProfile::LocalOnly;
        let vk_sub = st
            .railgun_viewing_key_revealed
            .as_ref()
            .map(|vk| format!("Active key (clears on hide/lock/switch): {vk}"))
            .unwrap_or_else(|| "Hidden by default; clears immediately on hide or teardown.".into());
        let revealed = st.railgun_viewing_key_revealed.is_some();
        let vk_label = pick(revealed, "Hide Key", "Reveal Viewing Key");
        let vk_btn = btn(
            "railgun-reveal-vk",
            pick(vk_busy, "Authorizing…", vk_label),
            Btn::Ghost,
            vk_blocked,
            cx.listener(|this, _, _, cx| this.reveal_railgun_viewing_key_live(cx)),
        );
        let vk_controls = if revealed {
            let copy = btn(
                "railgun-copy-vk",
                "Copy (Auto-Scrub)",
                Btn::Ghost,
                vk_blocked,
                cx.listener(|this, _, _, cx| {
                    let wid = &this.window_id;
                    let secret = with_window_state(cx, wid, |s| {
                        s.railgun_viewing_key_revealed
                            .clone()
                            .map(ZeroizingText::new)
                    });
                    if let Some(secret) = secret {
                        copy_owned_secret_to_clipboard(cx, wid, &this.service, &secret);
                        this.pf_update(cx, |s| {
                            s.set_status(
                                "Copied RAILGUN viewing key (auto-scrubs in 30s or on hide/lock).",
                            );
                        });
                    }
                }),
            );
            btn_pair(copy, vk_btn).into_any_element()
        } else {
            vk_btn.into_any_element()
        };
        let rg_inp = input_strip(self.input_fields(
            st,
            ("railgun-edit-ens-input", "Enter .eth Target Name…"),
            &[("railgun-ens-input", 180., |i| &i.recipient)],
            cx,
        ));
        rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                "Mainnet Lock Banner — Per-Transaction Opt-In Required",
                "Ethereum, Arbitrum, and Polygon broadcasts require explicit Clear-Sign opt-in."
                    .into(),
            )),
            Vec::new(),
            "railgun-controls",
            vec![
                self.rail_runtime_status_row(st, cx),
                rg_inp,
                selectable_row(
                    "railgun-ens-diag",
                    "ENS Self-Linkability Guard",
                    st.railgun_self_link_warning.clone().unwrap_or_else(|| {
                        "Checks .eth targets against opened deposit EOA strictly over Tor.".into()
                    }),
                    st.ppv2_ens_resolved.is_some(),
                    self.ens_button(panel, cx),
                    cx,
                ),
                selectable_row(
                    "railgun-viewing-key-readout",
                    "Viewing Key Export (Owner Presence)",
                    vk_sub,
                    revealed,
                    vk_controls,
                    cx,
                ),
            ],
            cx,
        )
    }

    fn panel_zcash(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let network_blocked = !panel.policy.network_allowed;
        let (bal_str, sync_str) = match self.break_ui_mode(cx) {
            BreakUiMode::WorstCase => (
                format_zatoshis_exact(2_100_000_000_000_000),
                "3,184,220 / 3,184,500 (99%)".into(),
            ),
            BreakUiMode::One => (format_zatoshis_exact(100_000_000), "1 / 1 (100%)".into()),
            BreakUiMode::Empty => ("—".into(), "—".into()),
            _ if st.zcash_unified_address.is_none() => ("—".into(), "Not connected".into()),
            _ if st.zcash_tip_height == 0 || st.zcash_synced_height != st.zcash_tip_height => {
                ("— (awaiting sync)".into(), "Awaiting sync".into())
            }
            _ => {
                let (height, tip) = (st.zcash_synced_height, st.zcash_tip_height);
                (
                    format_zatoshis_exact(st.zcash_spendable_zatoshis),
                    format!("{height} / {tip} (100%)"),
                )
            }
        };
        let pending = &st.zcash_unknown_outcome_txs;
        let notice = (!pending.is_empty()).then(|| {
            let n = human_plural(pending.len(), "pending tx", "pending txs");
            (
                NoticeTone::SecurityOrange,
                "Post-Broadcast Reconciliation Required",
                format!("{n}: reconcile before sending again to prevent double-spends."),
            )
        });
        let mut zcash_rows = vec![
            self.rail_runtime_status_row(st, cx),
            pf_row(
                "Sidecar Pack (anon_funds_zcash)",
                "Pinned binary; transparent t-addresses blocked.",
                self.verify_button(
                    "zcash-verify-pack",
                    ("Binary Verified", "Verify Sidecar Pack"),
                    (st.zcash_pack_installed, Btn::Ghost, network_blocked),
                    |this| {
                        this.verify_sidecar(
                            "CLOAK_ZCASH_WALLET_BIN",
                            "cloak-zcash-wallet",
                            &["zcash", "packs/anon_funds_zcash", "binaries", ""],
                        )
                    },
                    |s, ok| s.zcash_pack_installed = ok,
                    cx,
                ),
                cx,
            ),
            pf_row(
                "Isolated 24-Word Zcash Orchard Seed & Recovery",
                "Create, restore, or export encrypted 0600 Zcash backup behind fresh OS Owner Presence.",
                act_btn(
                    "zcash-open-seed-recovery",
                    "Create / Restore 24-Word Seed…",
                    Btn::Ghost,
                    cx.listener(|this, _, w, cx| {
                        ensure_window_inputs(w, cx, &this.window_id);
                        this.pf_update(cx, |s| s.focus_modal(ActivePrivateModal::SeedRecovery));
                    }),
                ),
                cx,
            ),
            pf_row(
                "Note Recovery & Reconcile",
                "Unconditional teardown on Tor loss, Local only, or Offline.",
                v_primary(
                    "zcash-reconcile-pending",
                    pick(
                        matches!(st.wallet_views.pending, Some((WalletRead::Reconcile, _))),
                        "Checking…",
                        "Reconcile Pending",
                    ),
                    network_blocked
                        || pending.is_empty()
                        || st.wallet_views.pending.is_some()
                        || st.zcash_unified_address.is_none()
                        || self.service.is_fixture_mode()
                        || self.is_any_break_ui_active(cx),
                    |this: &mut Self, cx| {
                        this.reconcile_private_rail_pending(PrivateFundsRailId::Zcash, None, cx)
                    },
                    cx,
                ),
                cx,
            ),
        ];
        if !self.is_any_break_ui_active(cx)
            && let Some(ua) = st.zcash_unified_address.as_deref().map(str::trim)
            && (48..=512).contains(&ua.len())
            && ua.strip_prefix("utest1").is_some_and(|data| {
                data.bytes()
                    .all(|b| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(&b))
            })
        {
            zcash_rows.push(self.render_receive_qr_row(
                "zcash-unified-addr",
                "Orchard Unified Receive Address QR",
                ua,
                panel,
                cx,
            ));
        }
        if !pending.is_empty() {
            zcash_rows.push(rail_readout(
                "zcash-pending-txids",
                "Pending Unknown-Outcome Tx Hashes",
                pending.join("\n"),
                human_plural(pending.len(), "txid", "txids"),
                cx,
            ));
        }
        rail_stack(
            notice,
            vec![
                (
                    "Orchard Spendable",
                    mask_if_shielded(&bal_str, st.privacy_shield_hidden),
                    "Exact zatoshis · zero transparent t-addresses",
                ),
                (
                    "Sync Height",
                    sync_str,
                    "Pinned cloak-zcash-wallet over Tor",
                ),
            ],
            "zcash-controls",
            zcash_rows,
            cx,
        )
    }

    fn panel_pqai(&self, st: &PrivateFundsUiState, cx: &mut Context<Self>) -> impl IntoElement {
        let seal_link = act_btn(
            "pqai-crosslink-seal",
            "Open SEAL (Sepolia) →",
            Btn::Ghost,
            cx.listener(|this, _, w, cx| this.open_rail(PrivateFundsRailId::Seal, w, cx)),
        );
        col()
            .gap_3()
            .child(btn_pair(
                choice_bar(
                    "pqai-devnet",
                    st.pqai_devnet,
                    &[
                        (PqaiDevnetChoice::HegotaDevnet0, "hegota-devnet-0 (Live)"),
                        (
                            PqaiDevnetChoice::DaisugiArchived,
                            "daisugi-devnet-0 (Archived)",
                        ),
                    ],
                    &self.window_id,
                    |s, d| s.pqai_devnet = d,
                    cx,
                ),
                seal_link,
            ))
            .child(grouped_rows(
                "pqai-manifest-group",
                [
                    self.rail_runtime_status_row(st, cx),
                    kv_sub(
                        "Pinned Devnet Chain",
                        "7 clients · Bogota fork · EIP-8141 live; EIP-8182 offline policy check.",
                        format!("Chain {HEGOTA_DEVNET_CHAIN_ID}"),
                        cx,
                    ),
                    kv_sub(
                        "Compile-Time Mainnet Lock",
                        "Mainnet (1), Base (8453), Sepolia (11155111) frames blocked.",
                        pick(PQAI_MAINNET_LOCKED, "LOCKED OFF", "Audited"),
                        cx,
                    ),
                    selectable_row(
                        "pqai-dryrun-diag",
                        "EIP-8182 Structural Policy Check",
                        st.pqai_dry_run_note.clone().unwrap_or_else(|| {
                            "Offline policy & chain-lock verification; zero network I/O.".into()
                        }),
                        false,
                        btn(
                            "pqai-run-dryrun",
                            "Run Offline Dry-Run",
                            Btn::Primary,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.run_pqai_offline_structural_check(cx);
                            }),
                        ),
                        cx,
                    ),
                ],
                cx,
            ))
    }

    fn panel_tacit(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        self.panel_tacit_view(panel, cx)
    }

    fn panel_seal(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let (bkp_lbl, bkp_sub) = match &st.seal_backup_gate {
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
            Some(inp) => div()
                .w(px(160.))
                .child(Input::new(&inp.amount).id("seal-amount-input"))
                .into_any_element(),
            None => self.edit_inputs("seal-edit-amt", "Edit Sepolia Amount…", cx),
        };
        let amt_res = parse_positive_decimal_units(&st.amount_draft, 6);
        let quote_fresh = st.seal_quote_ready.is_some()
            && !st.seal_quote_amount_snapshot.is_empty()
            && st.seal_quote_amount_snapshot == st.amount_draft;
        let seal_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Seal,
            "seal.sepolia.deposit",
            "SEAL Sepolia Private Pool Deposit",
            (11_155_111, false),
            SEPOLIA_POOL,
            format!("{} USDC (Sepolia)", st.seal_quote_amount_exact),
            "Public Sepolia deposit enters post-quantum SEAL pool over Tor.",
        );
        rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    SEAL_MAINNET_AUDITED,
                    "SEAL Audited Build",
                    "Sepolia Testnet Preview — Mainnet Locked Off",
                ),
                BACKUP_WARNING.into(),
            )),
            Vec::new(),
            "seal-core-group",
            vec![
                self.rail_runtime_status_row(st, cx),
                rail_readout(
                    "seal-pinned-contracts",
                    "Pinned Sepolia Pool & RFQ Adapter (Chain 11155111)",
                    format!("Pool {SEPOLIA_POOL}\nRFQ {SEPOLIA_RFQ_ADAPTER}"),
                    "Zero ASPs",
                    cx,
                ),
                self.render_receive_qr_row(
                    "seal-sepolia-pool",
                    "Sepolia Pool Deposit Address QR",
                    SEPOLIA_POOL,
                    panel,
                    cx,
                ),
                selectable_row(
                    "seal-backup-receipt",
                    "Verified-Binary Encrypted Backup Gate",
                    bkp_sub,
                    !matches!(st.seal_backup_gate, SealBackupGate::NotExported),
                    act_btn(
                        "seal-verify-backup",
                        bkp_lbl,
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.pf_update(cx, |s| {
                                s.verify_seal_backup_on_disk(&this.service.data_dir())
                            });
                        }),
                    ),
                    cx,
                ),
                input_strip(amt_el),
                selectable_row(
                    "seal-plan-status",
                    "Honest Plan vs Execute Separation",
                    st.seal_quote_ready.clone().unwrap_or_else(|| {
                        if st.amount_draft.trim().is_empty() {
                            "Enter an exact Sepolia USDC amount (up to 6 decimals) to stage a plan."
                                .into()
                        } else if let Err(ref e) = amt_res {
                            format!("Invalid amount: {e}")
                        } else {
                            "Preview stages a local dry-run plan; any amount edit invalidates it."
                                .into()
                        }
                    }),
                    false,
                    btn_pair(
                        self.state_button(
                            "seal-plan-quote",
                            "Preview Plan",
                            !panel.policy.network_allowed || amt_res.is_err(),
                            |s| {
                                if let Ok(units) = parse_positive_decimal_units(&s.amount_draft, 6)
                                {
                                    let exact = format_exact_decimal(units, 6, true);
                                    s.seal_quote_amount_snapshot = s.amount_draft.clone();
                                    s.seal_quote_amount_exact = exact.clone();
                                    s.seal_quote_ready = Some(format!(
                                        "Local dry-run plan staged for {exact} USDC \
                                         (live minShares quote requires pinned seal-cli over Tor)."
                                    ));
                                    s.error_banner = None;
                                }
                            },
                            cx,
                        ),
                        self.cs_btn(
                            "seal-execute-plan",
                            "Review Execute…",
                            (Btn::Primary, !panel.policy.network_allowed || !quote_fresh),
                            seal_spec,
                            cx,
                        ),
                    ),
                    cx,
                ),
            ],
            cx,
        )
    }

    fn panel_aztec(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let network_blocked = !panel.policy.network_allowed;
        let revolut = if cfg!(debug_assertions) {
            let val = validate_aztec_revolut_handoff(
                st.aztec_network.wire_name(),
                st.aztec_fiat_currency,
                &st.amount_draft,
                &st.aztec_revtag,
                &st.memo_draft,
            );
            let inp_el = self.input_fields(
                st,
                ("aztec-edit-handoff", "Edit Amount, Revtag & Memo…"),
                &[
                    ("aztec-amount-input", 110., |i| &i.amount),
                    ("aztec-revtag-input", 120., |i| &i.recipient),
                    ("aztec-memo-input", 130., |i| &i.memo),
                ],
                cx,
            );
            let pii_sub = match &val {
                Ok((m, r)) => format!(
                    "Valid {} (revtag {}) · {}",
                    format_fiat_minor(st.aztec_fiat_currency, *m),
                    r.as_deref().unwrap_or("none"),
                    st.aztec_handoff_qr
                        .as_deref()
                        .unwrap_or("Unverified preview only")
                ),
                Err(_) if st.amount_draft.trim().is_empty() && st.memo_draft.trim().is_empty() => {
                    "Enter amount (1.00–5,000.00), optional @revtag, and PII-free memo.".into()
                }
                Err(e) => format!("Blocked by PII/Wire Guard: {e}"),
            };
            let step = st.aztec_revolut_step;
            let step_lbl = match step {
                1 => "1 → Validate & Preview QR",
                2 => "2 → Stage Stub Proof",
                3 => "3 → Preview Stub Review",
                _ => "Reset Stepper",
            };
            let amount = st.amount_draft.trim();
            let amt_shown = pick(amount.is_empty(), "—", amount);
            let mut stepper_rows = vec![
                pf_row(
                    format!("Step {step} of 4 · Currency & zkTLS Scheme"),
                    format!(
                        "{} {amt_shown} → {} · {}",
                        st.aztec_fiat_currency, st.aztec_target_asset, st.aztec_zktls_scheme
                    ),
                    choice_bar(
                        "aztec-cur",
                        st.aztec_fiat_currency,
                        &["EUR", "GBP", "USD"].map(|currency| (currency, currency)),
                        &self.window_id,
                        |s, c| {
                            s.aztec_fiat_currency = c;
                            s.reset_aztec_handoff();
                        },
                        cx,
                    ),
                    cx,
                ),
                input_strip(inp_el),
                selectable_row(
                    "aztec-handoff-diag",
                    "Banking PII Guard & Preview QR Pointer",
                    pii_sub,
                    st.aztec_handoff_qr.is_some(),
                    btn(
                        "aztec-advance-stepper",
                        step_lbl,
                        Btn::Primary,
                        network_blocked || val.is_err() || st.aztec_needs_reconcile,
                        cx.listener(|this, _, _, cx| {
                            let mode = this.break_ui_mode(cx);
                            this.pf_update(cx, |s| s.advance_aztec_stepper(mode));
                        }),
                    ),
                    cx,
                ),
            ];
            if let Some(ref qr_payload) = st.aztec_handoff_qr {
                stepper_rows.push(self.render_receive_qr_row(
                    "aztec-handoff",
                    "Preview Aztec Revolut Handoff QR (Unverified Stub)",
                    qr_payload,
                    panel,
                    cx,
                ));
            }
            action_group(
                "aztec-revolut-stepper",
                "4-Step Revolut → zkTLS → Aztec Handoff (Wire v1)",
                Some(
                    "Dev-only unverified preview stub · aligned with iOS 29229ad8 & Android 75f398ec."
                        .into(),
                ),
                stepper_rows,
                cx,
            )
            .into_any_element()
        } else {
            pf_row(
                "Revolut → zkTLS Handoff (Preview Stub)",
                "Disabled in production builds until the cryptographic zkTLS verifier and Aztec PXE runtime pack ship.",
                quiet_value("Disabled", cx),
                cx,
            )
        };
        rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    AZTEC_MAINNET_LOCKED,
                    "Preview-Only Lock (aztec-sandbox / aztec-testnet)",
                    "Aztec Audited Build",
                ),
                "Mainnet locked off. Aztec UltraHonk uses BN254 — keep preview balances modest. \
                 Wire simulation flags and banking PII are blocked."
                    .into(),
            )),
            Vec::new(),
            "aztec-runtime-group",
            vec![
                self.rail_runtime_status_row(st, cx),
                pf_row(
                    "Preview Network & Prover Pack (anon_funds_aztec)",
                    format!("Active: {} · BN254 CRS", st.aztec_network.label()),
                    btn_pair(
                        self.state_button(
                            "aztec-toggle-net",
                            st.aztec_network.label(),
                            false,
                            PrivateFundsUiState::toggle_aztec_network,
                            cx,
                        ),
                        self.verify_button(
                            "aztec-check-pack",
                            ("Pack Verified", "Verify Prover Pack"),
                            (st.aztec_pack_installed, Btn::Ghost, network_blocked),
                            |this| this.verify_pack("anon_funds_aztec"),
                            |s, ok| s.aztec_pack_installed = ok,
                            cx,
                        ),
                    ),
                    cx,
                ),
                v_row_btn(
                    "Encrypted .cloakaztec Backup & Restore",
                    "Requires >= 12-char passphrase; zero plaintext keys.",
                    (
                        "aztec-export-backup",
                        pick(
                            st.aztec_backup_exported,
                            ".cloakaztec Verified",
                            "Export .cloakaztec",
                        ),
                        Btn::Ghost,
                        false,
                    ),
                    state_action(|s| {
                        s.aztec_backup_exported = false;
                        s.set_error(
                            "Attach a verified Aztec custody sidecar to export an encrypted \
                             0600 .cloakaztec backup.",
                        );
                    }),
                    cx,
                ),
            ],
            cx,
        )
        .child(revolut)
    }

    fn panel_zama(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let w_tag = match (st.zama_wrapper_revoked, st.zama_wrapper_valid) {
            (true, _) => "Revoked · Blocked",
            (false, true) => "Verified Onchain (isValid)",
            (false, false) => "Unverified · Awaiting RPC",
        };
        let (op, title, status, label) = if st.zama_auditor_grant_active {
            (
                "zama.sepolia.acl_revoke",
                "Revoke Zama Sepolia Encrypted View Grant (Onchain Tx)",
                "Verified Sepolia view grant active (explicit expiry; wildcard disabled).",
                "Review Revoke Grant…",
            )
        } else {
            (
                "zama.sepolia.acl_grant",
                "Zama Sepolia Encrypted View Grant (Explicit Expiry)",
                "No third-party encrypted balance view grants active.",
                "Review View ACL Grant…",
            )
        };
        let unwrap_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Zama,
            "zama.sepolia.unwrap_finalize",
            "Zama Sepolia Confidential Unwrap (cUSDC → USDC)",
            (11_155_111, false),
            SEPOLIA_WRAPPER_REGISTRY_ADDRESS,
            "Confidential cUSDC → USDC (Sepolia)",
            "Public unwrap amount becomes visible on Sepolia.",
        );
        let acl_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::Zama,
            op,
            title,
            (11_155_111, false),
            SEPOLIA_WRAPPER_REGISTRY_ADDRESS,
            "0 USDC (ACL tx)",
            "Grants and revocations require an onchain Sepolia tx; wildcards off.",
        );
        let disabled = !panel.policy.network_allowed || st.zama_wrapper_revoked;
        #[cfg(any(test, feature = "fixture-pilot"))]
        let wrapper_ctrl = self.state_button(
            "zama-toggle-revoked",
            "Toggle Revoked",
            false,
            |s| {
                s.zama_wrapper_revoked = !s.zama_wrapper_revoked;
                s.zama_wrapper_valid = false;
                if s.zama_wrapper_revoked {
                    s.invalidate_clear_sign("Zama wrapper revoked — acknowledgments cleared.");
                }
            },
            cx,
        );
        #[cfg(not(any(test, feature = "fixture-pilot")))]
        let wrapper_ctrl = btn(
            "zama-verify-registry",
            "Refresh Zama Status",
            Btn::Ghost,
            !panel.policy.network_allowed,
            cx.listener(|this, _, _, cx| this.refresh_private_rails_runtime_status(cx)),
        );
        rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    ZAMA_MAINNET_AUDITED,
                    "Zama Mainnet Audited",
                    "Sepolia v1 Preview — Mainnet Locked",
                ),
                format!(
                    "Registry {} · Sepolia USDC {} · Telemetry stripped.",
                    middle_truncate(SEPOLIA_WRAPPER_REGISTRY_ADDRESS, 14),
                    middle_truncate(SEPOLIA_USDC_ADDRESS, 14)
                ),
            )),
            Vec::new(),
            "zama-lifecycle-group",
            vec![
                self.rail_runtime_status_row(st, cx),
                rail_readout(
                    "zama-pinned-contracts",
                    "Pinned Sepolia Registry & USDC (Telemetry Stripped)",
                    format!(
                        "Registry {SEPOLIA_WRAPPER_REGISTRY_ADDRESS}\nUSDC {SEPOLIA_USDC_ADDRESS}"
                    ),
                    "Chain 11155111",
                    cx,
                ),
                pf_row(
                    "Onchain Wrapper Registry (isValid)",
                    "Revoked wrappers are hard-blocked even if non-zero.",
                    btn_pair(quiet_value(w_tag, cx), wrapper_ctrl),
                    cx,
                ),
                pf_row(
                    "Confidential Wrap / 2-Phase Unwrap",
                    format!(
                        "{} interrupted op · Decrypted balances stay off plaintext journal.",
                        st.zama_interrupted_reconcile_count
                    ),
                    self.cs_btn(
                        "zama-reconcile-unwrap",
                        pick(
                            st.zama_unwrap_ready_to_finish,
                            "Review Unwrap Finalization…",
                            "Review Wrap / Unwrap Plan…",
                        ),
                        (Btn::Primary, disabled),
                        unwrap_spec,
                        cx,
                    ),
                    cx,
                ),
                pf_row(
                    "Confidential ACL Access-Grant Manager",
                    status,
                    self.cs_btn(
                        "zama-toggle-acl-grant",
                        label,
                        (Btn::Ghost, disabled),
                        acl_spec,
                        cx,
                    ),
                    cx,
                ),
            ],
            cx,
        )
    }

    fn panel_monerium(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let st = panel.state;
        let (iban_ok, eur_ok) = (
            validate_iban_mod97(&st.monerium_iban_draft),
            parse_eur_cents(&st.monerium_eur_draft),
        );
        let is_prod = st.monerium_env == MoneriumEnvChoice::Production;
        let b_ord = btn(
            "monerium-review-order",
            "Clear-Sign Order…",
            Btn::Primary,
            iban_ok.is_err()
                || eur_ok.is_err()
                || (is_prod && !st.monerium_prod_opted_in)
                || !panel.policy.network_allowed,
            cx.listener(|this, _, _, cx| {
                let order = with_window_state(cx, &this.window_id, |s| {
                    let iban = validate_iban_mod97(&s.monerium_iban_draft)?;
                    let cents = parse_eur_cents(&s.monerium_eur_draft)?;
                    let prod = s.monerium_env == MoneriumEnvChoice::Production;
                    let idem = format!(
                        "mon-{}-{}-{iban}-{cents}",
                        pick(prod, "prod", "sandbox"),
                        MoneriumDailyCapLedger::today_utc()
                    );
                    s.active_monerium_ledger().check_would_fit(&idem, cents)?;
                    let mut spec = RailClearSignSpec::simple(
                        PrivateFundsRailId::Monerium,
                        "monerium.sepa.redeem",
                        format!("Monerium SEPA Redeem → {}", format_iban_display(&iban)),
                        (if prod { 100 } else { 10_200 }, prod),
                        MONERIUM_EURE_GNOSIS_V2_HEX,
                        format!("{} EURe", format_eur_cents(cents)),
                        "KYC-linked IBAN guarded by durable daily EUR cap.",
                    );
                    spec.production_opted_in = s.monerium_prod_opted_in;
                    let effect = StagedConfirmEffect::MoneriumOrder {
                        idem,
                        cents,
                        is_prod: prod,
                    };
                    Ok::<_, String>((spec, effect))
                });
                match order {
                    Ok((spec, effect)) => this.stage_rail_clear_sign(spec, Some(effect), cx),
                    Err(e) => this.pf_update(cx, |s| s.set_error(e)),
                }
            }),
        );
        let inp_row = input_strip(self.input_fields(
            st,
            ("monerium-edit-inputs", "Edit IBAN / EUR…"),
            &[
                ("monerium-iban-input", 150., |i| &i.recipient),
                ("monerium-eur-input", 116., |i| &i.amount),
            ],
            cx,
        ));
        let env_right = row_wrap()
            .child(self.state_button(
                "monerium-toggle-env",
                pick(is_prod, "Switch to Sandbox", "Switch to Production"),
                false,
                PrivateFundsUiState::toggle_monerium_env,
                cx,
            ))
            .when(is_prod, |el| {
                el.child(v_btn(
                    "monerium-prod-optin",
                    pick(
                        st.monerium_prod_opted_in,
                        "Prod Opt-In: ON",
                        "Enable Prod Opt-In",
                    ),
                    Btn::Danger,
                    !panel.policy.network_allowed,
                    state_action(|s| {
                        s.monerium_prod_opted_in = !s.monerium_prod_opted_in;
                        s.invalidate_clear_sign(
                            "Production safety opt-in changed — re-stage order.",
                        );
                    }),
                    cx,
                ))
            });
        let iban_disp = match &iban_ok {
            _ if st.monerium_iban_draft.trim().is_empty() => "Enter SEPA IBAN".into(),
            Ok(iban) => format_iban_display(iban),
            Err(err) => err.clone(),
        };
        let eur_disp = match &eur_ok {
            _ if st.monerium_eur_draft.trim().is_empty() => "Enter EUR amount".into(),
            Ok(cents) => format!("{} ({cents} cents)", format_eur_cents(*cents)),
            Err(err) => err.clone(),
        };
        let val_sub = format!("IBAN: {iban_disp} · Amount: {eur_disp}");
        let ledger = st.active_monerium_ledger();
        let cap_val = mask_if_shielded(
            &format!(
                "{} / {}",
                format_eur_cents(ledger.live_spent_cents()),
                format_eur_cents(ledger.daily_cap_cents)
            ),
            st.privacy_shield_hidden,
        );
        rail_stack(
            None,
            vec![
                (
                    "Active Monerium Host",
                    pick(is_prod, MONERIUM_PROD_HOST, MONERIUM_SANDBOX_HOST).into(),
                    pick(
                        is_prod,
                        "Production (Gnosis 100) · opt-in gate",
                        "Sandbox default (Chiado 10200) · API v2",
                    ),
                ),
                (
                    "Durable Daily EUR Cap",
                    cap_val,
                    pick(
                        is_prod,
                        "Production EUR cap · separate from Sandbox",
                        "Sandbox counter · isolated from Production cap",
                    ),
                ),
            ],
            "monerium-controls",
            vec![
                self.rail_runtime_status_row(st, cx),
                pf_row(
                    "Environment & Production Gate",
                    "Sandbox default; Production needs opt-in.",
                    env_right,
                    cx,
                ),
                v_row_btn(
                    "OAuth PKCE + SIWE Session",
                    "In-memory PKCE verifier; zero tokens logged.",
                    (
                        "monerium-oauth",
                        pick(
                            st.monerium_oauth_connected,
                            "PKCE + SIWE Connected",
                            "Connect PKCE + SIWE",
                        ),
                        Btn::Ghost,
                        !panel.policy.network_allowed,
                    ),
                    state_action(|s| {
                        s.monerium_oauth_connected = false;
                        s.set_error(
                            "Attach a verified Monerium OAuth PKCE + SIWE custody sidecar to \
                             connect a live session.",
                        );
                    }),
                    cx,
                ),
                selectable_row(
                    "monerium-iban-diag",
                    "SEPA IBAN (MOD-97) & Exact EUR Cents",
                    format!("{val_sub} · EURe {MONERIUM_EURE_GNOSIS_V2_HEX}"),
                    iban_ok.is_ok(),
                    b_ord,
                    cx,
                ),
                inp_row,
            ],
            cx,
        )
    }

    fn panel_gnosis_vpn(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let st = panel.state;
        let break_mode = self.break_ui_mode(cx);
        let bal_str = match break_mode {
            BreakUiMode::WorstCase => "999,999.00 wxHOPR · 9,999.00 xDAI · 999,999 PIX",
            BreakUiMode::One => "1.00 wxHOPR · 1.00 xDAI · 1 PIX",
            _ => "0 wxHOPR · 0 xDAI · 0 PIX (daemon offline)",
        };
        let selected = st.gnosis_selected_dest.as_str();
        let connected = st.gnosis_connected;
        let connect_disabled = !connected
            && (!panel.policy.network_allowed
                || panel.session.locked
                || !st.gnosis_binaries_verified
                || selected.is_empty());
        let dest = selected.to_owned();
        let b_tunnel = btn(
            "gnosis-connect-toggle",
            pick(connected, "Disconnect HOPR", "Connect (ApprovalBindingV3)…"),
            Btn::Primary,
            connect_disabled,
            cx.listener(move |this, _, _, cx| {
                if connected {
                    this.pf_update(cx, |s| {
                        s.bump_generation();
                        s.gnosis_connected = false;
                        s.set_status("Gnosis VPN HOPR tunnel disconnected cleanly.");
                    });
                } else {
                    let mut spec = RailClearSignSpec::simple(
                        PrivateFundsRailId::GnosisVpn,
                        "gnosis_vpn.connect",
                        format!("Connect Gnosis VPN HOPR Exit → {dest}"),
                        (100, false),
                        &dest,
                        "Machine-wide WireGuard / HOPR",
                        "Requires All modes; disconnects unconditionally on Local only / Offline.",
                    );
                    spec.requested_micro_usd = Some(0);
                    this.stage_rail_clear_sign(spec, None, cx);
                }
            }),
        );
        let exit_ctrl = if !PrivateFundsUiState::is_synthetic_preview_mode(break_mode) {
            quiet_value(
                pick(selected.is_empty(), "Daemon offline", selected).to_owned(),
                cx,
            )
            .into_any_element()
        } else {
            let exits = [
                ("ch-zurich-hopr-01", "Zurich, CH"),
                ("de-frankfurt-hopr-02", "Frankfurt, DE"),
                ("jp-tokyo-hopr-03", "Tokyo, JP"),
            ];
            let current = exits
                .iter()
                .find(|(id, _)| *id == selected)
                .unwrap_or(&exits[0]);
            choice_bar(
                "gnosis-dest",
                current.0,
                &exits,
                &self.window_id,
                |s, d| {
                    s.gnosis_selected_dest = d.into();
                    s.invalidate_clear_sign("HOPR exit destination changed — re-stage review.");
                },
                cx,
            )
            .into_any_element()
        };
        let exit_sub = if selected.is_empty() {
            "No HOPR exit destinations discovered (gnosis_vpn-ctl daemon offline).".into()
        } else {
            format!("Active exit node: {selected}")
        };
        grouped_rows(
            "gnosis-tor-vs-hopr",
            [
                self.rail_runtime_status_row(st, cx),
                kv_sub(
                    "Cloak Tor vs Gnosis VPN (HOPR Mixnet)",
                    "Private Funds requests use Tor. HOPR routes system traffic and requires All modes.",
                    pick(
                        panel.session.tor_available,
                        "Tor proxy reachable",
                        "Tor proxy unavailable",
                    ),
                    cx,
                ),
                pf_row(
                    "SHA-256 Pinned Binaries (gnosis_vpn-{ctl,root,worker})",
                    "Requires verified SHA-256 binary pins on disk before live connect.",
                    act_btn(
                        "gnosis-verify-bins",
                        pick(
                            st.gnosis_binaries_verified,
                            "SHA-256 Pins Verified",
                            "Verify SHA-256 Pins",
                        ),
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.pf_update(cx, |s| {
                                s.check_gnosis_binaries_on_disk(&this.service.data_dir())
                            });
                        }),
                    ),
                    cx,
                ),
                selectable_row(
                    "gnosis-exit-readout",
                    "Exit Destination Picker (HOPR Mixnet)",
                    exit_sub,
                    !selected.is_empty(),
                    exit_ctrl,
                    cx,
                ),
                kv_sub(
                    "Safe / wxHOPR / PIX / xDAI Balances (Exact Wei)",
                    "Gnosis Chain (100) · exact integer wei units",
                    mask_if_shielded(bal_str, st.privacy_shield_hidden),
                    cx,
                ),
                pf_row(
                    format!(
                        "HOPR Tunnel · Exit {}",
                        pick(selected.is_empty(), "none", selected)
                    ),
                    "Connect binds ApprovalBindingV3; disconnect always allowed.",
                    b_tunnel,
                    cx,
                ),
            ],
            cx,
        )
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
            let module = s.defi_module.wire_name().to_owned();
            let owner = if s.safe_use_mode {
                parse_nonzero_evm_addr(&s.safe_address_draft)
                    .ok()
                    .or_else(|| s.wallet_public_address.clone())
            } else {
                s.wallet_public_address.clone()
            };
            let target = s.recipient_draft.trim().to_owned();
            let vault_addr = (s.defi_module == LocalDefiModule::Morpho
                && target.starts_with("0x")
                && target.len() == 42)
                .then(|| target.clone());
            let market_id = (s.defi_module == LocalDefiModule::Morpho
                && target.starts_with("0x")
                && target.len() == 66)
                .then(|| target.clone());
            let ens_name = (s.defi_module == LocalDefiModule::Ens
                && target.to_ascii_lowercase().ends_with(".eth"))
            .then(|| target.clone());
            let seq = s.next_async_seq();
            s.defi_read_gen = Some(seq);
            s.defi_status = Some(format!("Reading {} state over Tor…", s.defi_module.label()));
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
            let module = s.defi_module;
            let actions = module.actions();
            let (action_wire, action_label) =
                actions[s.defi_action_index.min(actions.len().saturating_sub(1))];
            let chain_id = s
                .safe_live_state
                .as_ref()
                .filter(|_| s.safe_use_mode)
                .map(|st| st.chain_id)
                .or(s.wallet_chain_id)
                .unwrap_or(1);
            let safe_addr = if s.safe_use_mode {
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
                from: s.wallet_public_address.clone(),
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
                        req.ens_target_address = s.wallet_public_address.clone();
                    }
                    (None, format!("{action_label} · {target_raw}"))
                }
            };
            s.clear_sign_revision = s.clear_sign_revision.saturating_add(1);
            let rev = s.clear_sign_revision;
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
                    if !valid || s.ui_generation != ui_gen || s.clear_sign_revision != rev {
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
                    let (token_symbol, token_decimals) = token_meta.unzip();
                    let disclosure = if plan.notes.is_empty() {
                        "ABI-encoded and simulated over Private Funds Tor with ERC-7730 clear-sign binding."
                            .to_owned()
                    } else {
                        plan.notes.join(" ")
                    };
                    let cs_req = PrivateClearSignRequest {
                        rail: PrivateFundsRailId::NativeSignerDefi,
                        operation_kind: op_kind.to_owned(),
                        headline,
                        chain_id: plan.chain_id,
                        is_mainnet,
                        production_opted_in: true,
                        target_address: plan.target_address,
                        value_wei_dec: plan.value_wei_dec,
                        calldata_hex: plan.calldata_hex,
                        token_symbol,
                        token_decimals,
                        amount_display,
                        disclosure_note: disclosure,
                        safe_tx: plan.safe_tx,
                        requested_micro_usd: None,
                        revision: rev,
                    };
                    this.open_clear_sign_plan(&cs_req, None, cx);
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
        let amt_micro = parse_positive_micro_usd(&st.amount_draft);
        let requested = amt_micro.as_ref().copied().ok();
        let active_chain = st
            .safe_live_state
            .as_ref()
            .map(|s| s.chain_id)
            .or(st.wallet_chain_id)
            .unwrap_or(1);
        let is_mainnet = matches!(
            active_chain,
            1 | 10 | 56 | 100 | 137 | 250 | 324 | 8453 | 42161 | 43114 | 59144
        );
        let live_nonce = st.safe_live_state.as_ref().map(|s| s.nonce).unwrap_or(0);
        let pol = evaluate_safe_zodiac_policy(
            SAFE_MULTISEND_CALL_ONLY_V141_HEX,
            1,
            requested.unwrap_or(0),
            st.safe_zodiac_cap_micro_usd,
        );
        let use_safe = st.safe_use_mode;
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
        let address = parse_nonzero_evm_addr(draft);
        let addr_status = pick(
            draft.trim().is_empty(),
            missing,
            pick(address.is_ok(), "Valid EIP-55", "Invalid 0x"),
        );
        let edit = if st.safe_address_draft.trim().is_empty() {
            "Enter Safe Address, Target & ETH/USD Amount…".into()
        } else {
            format!(
                "Safe: {} · Edit…",
                middle_truncate(&st.safe_address_draft, 16)
            )
        };
        let inp_el = self.input_fields(
            st,
            ("signer-edit-safe-addr", edit),
            &[
                field,
                ("signer-safe-recipient-input", 130., |i| &i.recipient),
                ("signer-amount-input", 104., |i| &i.amount),
            ],
            cx,
        );
        let zero = "0x0000000000000000000000000000000000000000";
        let eth_units = parse_positive_decimal_units(&st.amount_draft, 18);
        let value_wei_dec = eth_units
            .as_ref()
            .map(|u| u.to_dec_string())
            .unwrap_or_else(|_| "0".into());
        let amt_label = eth_units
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
        let mut safe_spec = RailClearSignSpec::simple(
            PrivateFundsRailId::NativeSignerDefi,
            pick(use_safe, "safe.v141.execTransaction", "evm.eoa.call"),
            pick(
                use_safe,
                "Gnosis Safe v1.4.1 execTransaction",
                "Direct EOA Clear-Sign Transfer",
            ),
            (active_chain, is_mainnet),
            dest_addr,
            amt_label,
            "Live Safe nonce queried over Tor; atomic DeFi MultiSendCallOnly batches available in Local DeFi.",
        );
        safe_spec.value_wei_dec = Some(value_wei_dec.clone());
        safe_spec.production_opted_in = true;
        safe_spec.token = Some(("ETH".into(), 18));
        safe_spec.requested_micro_usd = requested;
        let can_stage = panel.policy.network_allowed
            && eth_units.is_ok()
            && target_res.is_ok()
            && (!use_safe || safe_addr_res.is_ok());
        if use_safe && let (Ok(safe_address), Ok(to_addr)) = (&safe_addr_res, &target_res) {
            safe_spec.safe_tx = Some(SafeTxInputCore {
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
        } else if let Err(ref e) = amt_micro {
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
        let mut safe_rows = vec![
            rail_readout(
                "signer-multisend-addr",
                "Gnosis Safe v1.4.1 MultiSendCallOnly (inner DELEGATECALL blocked)",
                SAFE_MULTISEND_CALL_ONLY_V141_HEX,
                pick(
                    amt_micro.is_err(),
                    "Enter Amount",
                    pick(pol.allowed_within_policy, "Policy OK", "Escalation"),
                ),
                cx,
            ),
            input_strip(btn_pair(inp_el, quiet_value(addr_status, cx))),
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
            selectable_row(
                "signer-zodiac-cap-diag",
                "Zodiac Roles Daily Spend Cap",
                cap_sub,
                false,
                quiet_value(format_usd_micros(st.safe_zodiac_cap_micro_usd), cx),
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
                        pick(st.safe_use_mode, "Safe Mode: ON", "EOA Mode"),
                        false,
                        |s| {
                            s.safe_use_mode = !s.safe_use_mode;
                            s.invalidate_clear_sign("Signer mode changed — re-stage review.");
                        },
                        cx,
                    ),
                    self.cs_btn(
                        "signer-preview-safe-exec",
                        pick(use_safe, "Review Safe Exec…", "Review EOA Call…"),
                        (Btn::Primary, !can_stage),
                        safe_spec,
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
            safe_rows.insert(4, input_strip(pk_inp));
        }
        if let Some(ref plan) = st.clear_sign_plan {
            let mut digest_lines = vec![format!("JCS SHA-256: {}", plan.plan_jcs_sha256)];
            if let Some(ref sh) = plan.safe_hashes {
                digest_lines.push(format!("safeTxHash: {}", sh.safe_tx_hash_hex));
            }
            safe_rows.push(rail_readout(
                "signer-staged-digest-readout",
                format!("Staged Clear-Sign Digest (Rev {})", plan.revision),
                digest_lines.join("\n"),
                format!("Chain {}", plan.chain_id),
                cx,
            ));
        }
        grouped_rows("signer-safe-v141-group", safe_rows, cx)
    }

    fn panel_native_signer(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        use NativeSignerSubTab::*;
        let st = panel.state;
        let body: AnyElement = match st.signer_sub_tab {
            Allowances => {
                let n = allowances_for_mode(&st.allowances, self.break_ui_mode(cx)).len();
                grouped_rows(
                    "signer-allowances-summary",
                    [
                        self.rail_runtime_status_row(st, cx),
                        v_row_btn(
                            format!(
                                "ERC-20 Allowance Scanner ({})",
                                human_plural(n, "approval", "approvals")
                            ),
                            "Honest 4-state: Unlimited, Bounded, Revoke pending, Revoked.",
                            (
                                "signer-open-allowances-sheet",
                                "Open Virtualized Allowance Manager",
                                Btn::Primary,
                                false,
                            ),
                            state_action(|s| s.focus_modal(ActivePrivateModal::AllowanceManager)),
                            cx,
                        ),
                    ],
                    cx,
                )
                .into_any_element()
            }
            SafeZodiac => self.render_safe_zodiac_group(panel, cx).into_any_element(),
            LocalDeFi => {
                let lbl = st.defi_module.label();
                let actions = st.defi_module.actions();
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
                    if st.defi_module == LocalDefiModule::Ens && action_wire == "resolve" {
                        self.ens_button(panel, cx)
                    } else {
                        btn(
                            "signer-defi-plan",
                            pick(
                                building,
                                "Simulating Tor…",
                                pick(
                                    st.safe_use_mode,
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
                    if st.defi_module == LocalDefiModule::Ens
                        && let Some(ref r) = st.ens_last_result
                    {
                        format!(
                            "{} → {} (isolated Tor · resolver {})",
                            r.name,
                            r.address.as_deref().unwrap_or("none"),
                            middle_truncate(&r.resolver, 14)
                        )
                    } else {
                        format!(
                            "{} · Mode: {}",
                            st.defi_module.description(),
                            pick(st.safe_use_mode, "Safe v1.4.1 MultiSendCallOnly", "EOA")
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
                    && live_defi.module == st.defi_module.wire_name()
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
                        st.defi_module,
                        &opts,
                        &self.window_id,
                        |s, m| {
                            s.defi_module = m;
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
                let mut hw_rows = vec![
                    v_row_btn(
                        "USB HID Hardware Signer (Ledger & Trezor)",
                        "USB-only enforcement, Nano S EOL block, honest boundary.",
                        (
                            "signer-open-hw-btn",
                            "Inspect Hardware",
                            Btn::Primary,
                            false,
                        ),
                        state_action(|s| s.focus_modal(ActivePrivateModal::HardwareSigner)),
                        cx,
                    ),
                    v_row_btn(
                        "ERC-7730 Clear-Sign Inspector",
                        "Inspect active decoded calldata, JCS digest, mutation lock.",
                        ("signer-open-cs-btn", "Open Inspector", Btn::Ghost, false),
                        state_action(|s| s.focus_modal(ActivePrivateModal::ClearSign)),
                        cx,
                    ),
                ];
                if let Some(ref plan) = st.clear_sign_plan {
                    hw_rows.push(rail_readout(
                        "signer-hw-clearsign-digest",
                        format!("Active Clear-Sign JCS Digest (Rev {})", plan.revision),
                        format!(
                            "Target: {}\nJCS SHA-256: {}",
                            plan.target_display, plan.plan_jcs_sha256
                        ),
                        plan.amount_display.clone(),
                        cx,
                    ));
                }
                let live_outcomes = self.service.list_clear_sign_outcomes();
                if let Some(last_live) = live_outcomes.first() {
                    let tx_note = last_live
                        .tx_hash
                        .as_deref()
                        .map(|h| format!(" · {}", middle_truncate(h, 14)))
                        .unwrap_or_default();
                    hw_rows.push(rail_readout(
                        "signer-last-live-outcome",
                        format!("Latest Live Outcome · {}", last_live.headline),
                        format!("{:?} · {}{tx_note}", last_live.outcome, last_live.detail),
                        last_live.amount_display.clone(),
                        cx,
                    ));
                }
                if let Some(last) = st.dry_run_records.first() {
                    hw_rows.push(rail_readout(
                        "signer-last-dryrun-receipt",
                        format!("Latest Dry-Run Receipt · {}", last.headline),
                        format!("{} · {}", last.id, last.detail),
                        last.amount_display.clone(),
                        cx,
                    ));
                }
                grouped_rows("signer-hw-cs-links", hw_rows, cx).into_any_element()
            }
        };
        col()
            .gap_3()
            .child(choice_bar(
                "signer-tab",
                st.signer_sub_tab,
                &[
                    (Allowances, "Allowances (4-State)"),
                    (SafeZodiac, "Safe v1.4.1 & Zodiac"),
                    (LocalDeFi, "Local DeFi (4 Modules)"),
                    (HardwareClearSign, "Hardware & Clear-Sign"),
                ],
                &self.window_id,
                |s, t| s.signer_sub_tab = t,
                cx,
            ))
            .child(body)
    }
}
