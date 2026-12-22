//! Native GPUI Private Funds Monerium (SEPA Instant <-> EURe) rail panel & U103 state machine.
//!
//! Uses Wave 1 `cloak-ui-kit` (`FormPageBuilder`, `Row`, `ConfirmSheet::clear_sign`, `ActionBar`,
//! `CopySecretButton`, `SectionTabs`) and shared `pf_presence_op` / `pf_rail_bg` / `InputBinder`.

use std::time::Duration;

use chrono::Utc;
use cloak_core::monerium::{
    MONERIUM_CLOAK_REDIRECT_URI, MONERIUM_LOOPBACK_REDIRECT_URI, MoneriumAccountKind as AccKind,
    MoneriumChain as Chain, MoneriumEnvironment, MoneriumOAuthStart, MoneriumOrderDraft,
    MoneriumOrderIntent as OrderIntent, MoneriumOrderPhase as Phase,
    MoneriumRecipientKind as RecipKind, MoneriumRiskSeverity as RiskSev, MoneriumSiweChallenge,
    build_counterpart_details_json, format_eur_cents, format_iban_display, parse_eur_to_cents,
    validate_and_normalize_iban,
};
use cloak_desktop_service::{
    MoneriumExecuteOrderParams, MoneriumPrepareOrderParams, MoneriumServiceSnapshot as MonSnap,
};
use cloak_ui_kit::{
    ActionBar, Btn, ConfirmSheet, CopySecretButton, FormPageBuilder, MetricItem, PrivacyBadgeTone,
    Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::component::{button::Button, input::InputState};

use crate::spheres::shared_integration::{
    default_struct, ensure, open_external_url_confirm_dialog, plain_sel_row, readout_row,
    wipe_secret_string,
};

use super::models::{mask_if_shielded, sanitize_untrusted};
use super::rail_panels::RailPanel;
use super::state::{InputBinder, ensure_rail_inputs, replace_secret, sync_input_pairs};
use super::*;

type Env = MoneriumEnvironment;
type RailId = PrivateFundsRailId;
type Tone = NoticeTone;
type Svc = DesktopService;
type Pres = PresenceEvidence;
type S = SharedString;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum OrderSnapshot {
    #[default]
    Pending,
    Current,
    Unavailable,
}

fn approval_current(intent: &OrderIntent, epoch: u64) -> bool {
    intent.approval_binding.policy_epoch == epoch && intent.can_submit_at(Utc::now())
}

fn busy_slot(s: &mut PrivateFundsUiState) -> &mut Option<u64> {
    &mut s.monerium.busy_gen
}

default_struct! {
    #[derive(Clone)]
    pub(super) struct MoneriumUiState {
        pub environment: Env = Env::Sandbox,
        pub chain: Chain = Chain::Gnosis,
        pub account_kind: AccKind = AccKind::SelfCustodyEoa,
        pub recipient_kind: RecipKind = RecipKind::Company,
        pub use_loopback_oauth: bool = cfg!(debug_assertions) || std::env::var("CLOAK_DEV_LABEL").is_ok(),
        pub snapshot: Option<MonSnap>,
        orders: OrderSnapshot,
        pub busy_gen: Option<u64>,
        pub loopback_poll_gen: Option<u64>,
        pub pending_oauth_start: Option<MoneriumOAuthStart>,
        pub pending_siwe: Option<MoneriumSiweChallenge>,
        open_intent_id: Option<String>,
        prepared_order: Option<OrderIntent>,
        pub review_verified_ack: bool,
        pub review_risk_ack: bool,
        pub review_prod_ack: bool,
        pub active_draft_id: Option<String>,
        pub client_id_draft: String,
        pub email_draft: String,
        pub oauth_code_draft: String,
        pub oauth_state_draft: String,
        pub source_addr_draft: String,
        pub recipient_name_draft: String,
        pub recipient_country_draft: String,
        pub recipient_iban_draft: String,
        pub eur_amount_draft: String,
        pub memo_draft: String,
        pub daily_cap_draft: String,
        pub siwe_sig_draft: String,
        pub order_sig_draft: String,
        pub inputs: Option<MoneriumInputs>,
        pub pending_sync_inputs: bool,
    }
}

impl Drop for MoneriumUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl MoneriumUiState {
    pub(super) fn cancel_in_flight(&mut self) {
        (self.busy_gen, self.loopback_poll_gen) = (None, None);
    }

    pub(super) fn clear_secrets(&mut self) {
        wipe_secret_string(&mut self.oauth_code_draft);
        wipe_secret_string(&mut self.oauth_state_draft);
        wipe_secret_string(&mut self.siwe_sig_draft);
        wipe_secret_string(&mut self.order_sig_draft);
    }

    pub(super) fn invalidate_staged_review(&mut self) {
        self.prepared_order = None;
        self.review_verified_ack = false;
        self.review_risk_ack = false;
        self.review_prod_ack = false;
        wipe_secret_string(&mut self.order_sig_draft);
        self.pending_sync_inputs = true;
    }

    fn open_order(&mut self, id: Option<String>) {
        self.invalidate_staged_review();
        self.open_intent_id = id;
    }

    fn start_review(&mut self, prepared: OrderIntent, epoch: u64) {
        if approval_current(&prepared, epoch) {
            self.open_order(None);
            self.prepared_order = Some(prepared);
        } else {
            self.open_order(Some(prepared.intent_id));
        }
    }

    fn resume_review(&mut self, id: &str) {
        let Some(sn) = &self.snapshot else { return };
        if self.orders == OrderSnapshot::Current
            && self.open_intent_id.as_deref() == Some(id)
            && let Some(it) = sn.journal.intents.iter().find(|i| i.intent_id == id)
        {
            self.start_review(it.clone(), sn.policy_epoch);
        }
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        (self.pending_oauth_start, self.pending_siwe) = (None, None);
        self.invalidate_staged_review();
        self.clear_secrets();
        if hard {
            (self.open_intent_id, self.snapshot, self.active_draft_id) = (None, None, None);
            self.orders = OrderSnapshot::Pending;
            self.recipient_name_draft.clear();
            self.recipient_country_draft.clear();
            self.recipient_iban_draft.clear();
            self.eur_amount_draft.clear();
            self.memo_draft.clear();
            self.daily_cap_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn select_environment(&mut self, env: Env) {
        if self.environment != env {
            self.cancel_in_flight();
            self.environment = env;
            (self.snapshot, self.pending_oauth_start, self.pending_siwe) = (None, None, None);
            self.orders = OrderSnapshot::Pending;
            self.open_order(None);
            self.active_draft_id = None;
            self.client_id_draft.clear();
            self.daily_cap_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: MonSnap) {
        if snap.environment != self.environment {
            return;
        }
        let intents = &snap.journal.intents;
        if let Some(p) = &self.prepared_order
            && (!intents.contains(p) || !approval_current(p, snap.policy_epoch))
        {
            self.open_order(Some(p.intent_id.clone()));
        }
        if let Some(id) = self.open_intent_id.as_deref()
            && !intents
                .iter()
                .any(|i| i.intent_id == id && i.is_unresolved())
        {
            self.open_intent_id = None;
        }
        let cid = snap.configured_client_id.as_deref();
        let wal = snap.active_wallet_address.as_deref();
        for (dst, val) in [
            (&mut self.client_id_draft, cid),
            (&mut self.source_addr_draft, wal),
        ] {
            if dst.trim().is_empty()
                && let Some(v) = val
            {
                *dst = v.to_owned();
                self.pending_sync_inputs = true;
            }
        }
        if self.daily_cap_draft.trim().is_empty() {
            let c = snap.daily_spend.limit_cents;
            self.daily_cap_draft = format!("{}.{:02}", c / 100, c % 100);
            self.pending_sync_inputs = true;
        }
        if snap.session.connected {
            (self.pending_oauth_start, self.loopback_poll_gen) = (None, None);
            wipe_secret_string(&mut self.oauth_code_draft);
            wipe_secret_string(&mut self.oauth_state_draft);
            self.pending_sync_inputs = true;
        }
        (self.snapshot, self.orders) = (Some(snap), OrderSnapshot::Current);
    }

    pub(super) fn load_draft_into_form(&mut self, d: &MoneriumOrderDraft) {
        self.chain = d.chain;
        self.account_kind = d.account_kind;
        self.recipient_kind = d.recipient_kind;
        self.source_addr_draft = d.source_address.clone();
        self.recipient_name_draft = d.recipient_name.clone();
        self.recipient_country_draft = d.recipient_country.clone().unwrap_or_default();
        self.recipient_iban_draft = d.recipient_iban.clone();
        self.eur_amount_draft = format!("{}.{:02}", d.amount_cents / 100, d.amount_cents % 100);
        self.memo_draft = d.memo.clone().unwrap_or_default();
        self.active_draft_id = Some(d.draft_id.clone());
        self.open_order(None);
    }

    fn review_acks_satisfied(&self, epoch: u64) -> bool {
        self.orders == OrderSnapshot::Current
            && self.prepared_order.as_ref().is_some_and(|prep| {
                let p = &prep.preview;
                approval_current(prep, epoch)
                    && self.review_verified_ack
                    && (!p.requires_risk_ack || self.review_risk_ack)
                    && (!p.requires_production_opt_in || self.review_prod_ack)
            })
    }

    fn edit_order(&mut self, f: fn(&mut Self) -> &mut String, val: String, clear_siwe: bool) {
        let dst = f(self);
        if *dst != val {
            *dst = val;
            if clear_siwe {
                self.pending_siwe = None;
            }
            self.invalidate_staged_review();
        }
    }
}

macro_rules! mon_inputs {
    (@b $b:expr, $s:expr, t, $d:ident, $c:expr, $p:expr) => { $b.text($p, &$s.$d, $c, |s, v| s.monerium.$d = v) };
    (@b $b:expr, $s:expr, o, $d:ident, $c:expr, $p:expr) => {
        $b.text($p, &$s.$d, $c, |s, v| s.monerium.edit_order(|m| &mut m.$d, v, false))
    };
    (@b $b:expr, $s:expr, a, $d:ident, $c:expr, $p:expr) => {
        $b.text($p, &$s.$d, $c, |s, v| s.monerium.edit_order(|m| &mut m.$d, v, true))
    };
    (@b $b:expr, $s:expr, s, $d:ident, $c:expr, $p:expr) => { $b.secret($p, &$s.$d, $c, |s, v| replace_secret(&mut s.monerium.$d, v, $c)) };
    ($(($f:ident, $d:ident, $k:ident, $c:expr, $p:expr)),* $(,)?) => {
        #[derive(Clone)]
        pub(super) struct MoneriumInputs { $(pub $f: Entity<InputState>,)* }
        impl MoneriumUiState {
            fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
                self.inputs = Some(MoneriumInputs { $($f: mon_inputs!(@b b, self, $k, $d, $c, $p),)* });
                b.finish()
            }
        }
        pub(super) fn sync_monerium_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
            let pairs = with_window_state(cx, wid, |s| {
                s.monerium.pending_sync_inputs = false;
                let (i, m) = (s.monerium.inputs.as_ref()?, &s.monerium);
                Some([$((i.$f.clone(), m.$d.clone()),)*])
            });
            sync_input_pairs(w, cx, pairs.into_iter().flatten());
        }
    };
}

const PH_SIG: &str = "External / Safe 0x signature (optional if Cloak Wallet open)…";
const PH_IBAN: &str = "Recipient SEPA IBAN (e.g. DE89 3704 0044 0532 0130 00)…";
const PH_CODE: &str = "Fallback OAuth code (auto-filled by cloak:// callback)…";

mon_inputs! {
    (client_id, client_id_draft, t, 128, "Monerium OAuth Client ID (per environment)…"),
    (email, email_draft, t, 160, "Optional pre-fill email…"),
    (oauth_code, oauth_code_draft, s, 512, PH_CODE),
    (oauth_state, oauth_state_draft, s, 128, "Fallback OAuth state…"),
    (source_addr, source_addr_draft, a, 64, "Source EVM or Safe address (0x…)"),
    (recipient_name, recipient_name_draft, o, 140, "Company name or First Last…"),
    (recipient_country, recipient_country_draft, o, 4, "ISO country (e.g. DE; default IBAN)…"),
    (recipient_iban, recipient_iban_draft, o, 48, PH_IBAN),
    (eur_amount, eur_amount_draft, o, 32, "EUR amount (e.g. 125.50)…"),
    (memo, memo_draft, o, 140, "SEPA reference / invoice memo (optional)…"),
    (daily_cap, daily_cap_draft, t, 24, "Daily EUR cap (e.g. 5000.00)…"),
    (siwe_sig, siwe_sig_draft, s, 1_024, PH_SIG),
    (order_sig, order_sig_draft, s, 1_024, PH_SIG),
}

pub(super) fn ensure_monerium_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    ensure_rail_inputs(w, cx, wid, |st, b| {
        if st.monerium.source_addr_draft.trim().is_empty()
            && let Some(addr) = st.runtime.public_address.clone()
        {
            st.monerium.source_addr_draft = addr;
        }
        st.monerium
            .inputs
            .is_none()
            .then(|| st.monerium.create_inputs(b))
    });
}

#[derive(Clone)]
enum MoneriumAct {
    Refresh,
    SaveClientId,
    SetUseTor(bool),
    CompleteOAuth,
    Sync(Option<String>),
    Disconnect,
    UnlockProd,
    BuildSiwe,
    LinkAddr,
    SignAndLink,
    MoveIban(String),
    UpdateCap,
    ProvisionIban,
    PrepareOrder,
    CancelPrepared(Env, String),
    SubmitOrder(String, bool),
    DismissDraft(String),
    ClearHistory,
    CloseReview,
}

impl MoneriumAct {
    fn spec(&self) -> (String, &'static str) {
        use MoneriumAct as A;
        let (id, l) = match self {
            A::Refresh => ("monerium-refresh-orders", "Refresh orders"),
            A::SaveClientId => ("monerium-save-cid", "Save Client ID"),
            A::Disconnect => ("monerium-disconnect", "Disconnect"),
            A::UnlockProd => ("monerium-unlock-prod", "Unlock Production (Owner Confirm)"),
            A::BuildSiwe => ("monerium-build-siwe", "Build SIWE Challenge"),
            A::LinkAddr => ("monerium-link-addr", "Link Address (Owner Confirm)"),
            A::SignAndLink => ("monerium-sign-link-wallet", "Sign & Link with Cloak Wallet"),
            A::UpdateCap => ("monerium-update-cap", "Update Cap"),
            A::ProvisionIban => ("monerium-provision-iban", "Provision IBAN (Owner Confirm)"),
            A::PrepareOrder => ("monerium-prepare-order", "Review Clear-Sign Order"),
            A::ClearHistory => ("monerium-clear-history", "Clear Displayed History"),
            A::CloseReview => ("monerium-cancel-review", "Close review"),
            A::CancelPrepared(_, id) => {
                return (format!("monerium-cancel-{id}"), "Cancel prepared order");
            }
            A::Sync(Some(id)) => return (format!("monerium-check-{id}"), "Check status"),
            A::DismissDraft(id) => return (format!("monerium-dismiss-draft-{id}"), "Dismiss"),
            _ => ("", ""),
        };
        (id.into(), l)
    }

    fn btn_as<I: Into<ElementId>, L: Into<S>>(
        self,
        id: I,
        l: L,
        k: Btn,
        d: bool,
        cx: &Context<WorkspaceWindow>,
    ) -> Button {
        Btn::of(
            id,
            l,
            k,
            d,
            cx.listener(move |t, _, _, cx| t.run_monerium_act(self.clone(), cx)),
        )
    }

    fn ghost(self, d: bool, cx: &Context<WorkspaceWindow>) -> Button {
        let (id, l) = self.spec();
        self.btn_as(id, l, Btn::Ghost, d, cx)
    }

    fn pri(self, d: bool, cx: &Context<WorkspaceWindow>) -> Button {
        let (id, l) = self.spec();
        self.btn_as(id, l, Btn::Primary, d, cx)
    }
}

struct Rows<'a, 'b> {
    v: Vec<AnyElement>,
    cx: &'a Context<'b, WorkspaceWindow>,
}

impl<'a, 'b> Rows<'a, 'b> {
    fn new(cx: &'a Context<'b, WorkspaceWindow>) -> Self {
        Self { v: Vec::new(), cx }
    }

    fn sub<T: Into<S>, U: Into<S>>(&mut self, t: T, s: U, el: impl IntoElement) {
        self.v.push(Row::sub(t, s, el, self.cx));
    }

    fn sel<I: Into<S>, T: Into<S>>(&mut self, id: I, t: T, b: String, el: impl IntoElement) {
        self.v.push(Row::selectable(id, t, b, true, el, self.cx));
    }

    fn strip(&mut self, els: impl IntoIterator<Item = AnyElement>) {
        self.v.push(Row::field_strip(els));
    }

    fn copy(&self, id: impl Into<ElementId>, text: String) -> Button {
        let ok = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.pf_update(cx, |s| s.set_status("Copied Monerium detail to clipboard."));
        };
        CopySecretButton::view_plain(id, "Copy", text, false, ok, self.cx)
    }

    fn pick<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        opts: &[(T, &'static str)],
        cur: T,
        sel: fn(&mut MoneriumUiState) -> &mut T,
        clr: u8,
    ) -> Div {
        let w = self.cx.weak_entity();
        SectionTabs::choices(id, opts, cur, move |v, _, cx| {
            let _ = w.update(cx, |t, cx| {
                t.pf_update(cx, |s| {
                    let m = &mut s.monerium;
                    if *sel(m) != v {
                        *sel(m) = v;
                        if clr & 1 != 0 {
                            m.pending_siwe = None;
                        }
                        if clr & 2 != 0 {
                            m.invalidate_staged_review();
                        }
                        if clr & 4 != 0 {
                            m.pending_oauth_start = None;
                        }
                    }
                })
            });
        })
    }
}

fn ext_btn(
    spec: (&'static str, &'static str, &'static str),
    u: String,
    d: bool,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    let cb = cx.listener(move |t, _, w, cx| {
        open_external_url_confirm_dialog(&t.service, t.window_id.clone(), spec.2, u.clone(), w, cx);
    });
    Btn::of(spec.0, spec.1, Btn::Ghost, d, cb)
}

fn active_wallet_matches(m: &MoneriumUiState) -> bool {
    m.snapshot
        .as_ref()
        .and_then(|s| s.active_wallet_address.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|a| {
            let d = m.source_addr_draft.trim();
            d.is_empty() || d.eq_ignore_ascii_case(a)
        })
}

fn flex_in(id: &'static str, w: f32, state: &Entity<InputState>) -> AnyElement {
    UiSurface::flex_input(id, w, state, false).into_any_element()
}

fn defer_pf(
    cx: &mut Context<WorkspaceWindow>,
    f: impl FnOnce(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) + 'static,
) {
    let weak = cx.weak_entity();
    cx.defer(move |cx| {
        let _ = weak.update(cx, f);
    });
}

fn mon_posture_banner(t_ok: bool, use_tor: bool, detail: &str) -> (Tone, &'static str, String) {
    if !t_ok {
        let t = Format::pick(
            use_tor,
            "Private Funds Tor & All Modes Boundary",
            "All Modes Boundary",
        );
        (Tone::SecurityOrange, t, detail.to_owned())
    } else if use_tor {
        let b = "Traffic routes over Private Funds Tor (socks5h://). Monerium links a \
                 regulated SEPA IBAN to your chosen address — keep it separate from shielded pools.";
        (
            Tone::InfoBlue,
            "Monerium KYC-Linked IBAN Privacy Boundary",
            b.into(),
        )
    } else {
        let b = "Monerium is using Direct HTTPS (exposes your IP to Monerium; shielded pools \
                 remain Tor-only). Keep this KYC IBAN separate from shielded addresses.";
        (
            Tone::SecurityOrange,
            "Monerium Direct HTTPS & KYC Privacy Boundary",
            b.into(),
        )
    }
}

impl WorkspaceWindow {
    fn pf_mut<R>(&self, cx: &mut App, f: impl FnOnce(&mut PrivateFundsUiState) -> R) -> R {
        with_window_state(cx, &self.window_id, f)
    }

    fn pf_err(&self, e: impl Into<String>, cx: &mut Context<Self>) {
        self.pf_update(cx, |s| s.set_error(e));
    }

    /// Routes `cloak://oauth/monerium/callback` directly onto the Monerium rail and completes
    /// PKCE exchange with generation-token gating when a pending session is active and Tor is live.
    pub(crate) fn handle_monerium_oauth_deep_link(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pf_mut(cx, |s| s.active_rail == RailId::Monerium) {
            self.apply_private_funds_sub_route(Some("monerium-sepa"), None, w, cx);
        }
        let env = self.pf_mut(cx, |s| s.monerium.environment);
        let Ok(snap) = self.service.monerium_snapshot(env) else {
            return;
        };
        let auto = !self.is_any_break_ui_active(cx)
            && snap.has_pending_oauth_callback
            && snap.session.has_pending_oauth
            && snap.egress.allowed;
        self.pf_update(cx, |s| {
            s.monerium.apply_snapshot(snap);
            if !auto {
                s.set_status("Monerium OAuth callback verified — unlock All modes and click Complete Sign-In.");
            }
        });
        if auto {
            self.monerium_complete_oauth_action(cx);
        }
    }

    fn mon_check_transport(
        &self,
        errs: (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> Option<(u64, u64, bool)> {
        let live = self.service.snapshot().ok()?;
        let tor = self.pf_mut(cx, |s| {
            s.monerium.snapshot.as_ref().is_none_or(|sn| sn.use_tor)
        });
        let ok = session_online_unlocked(&live)
            && live.security_profile == SecurityProfile::PrivateCloud
            && (!tor || live.tor_available);
        if !ok {
            self.pf_err(Format::pick(tor, errs.0, errs.1), cx);
            return None;
        }
        Some((live.service_generation, live.policy_epoch, tor))
    }

    fn mon_snap(
        &self,
        res: Result<MonSnap, ServiceError>,
        rt: bool,
        msg: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.mon_snap_with(res, rt, |_| {}, msg, cx);
    }

    fn mon_snap_with(
        &self,
        res: Result<MonSnap, ServiceError>,
        rt: bool,
        on_ok: impl FnOnce(&mut PrivateFundsUiState),
        msg: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(snap) => {
                self.pf_update(cx, |s| {
                    on_ok(s);
                    s.monerium.apply_snapshot(snap);
                    s.set_status(msg);
                });
                if rt {
                    defer_pf(cx, Self::refresh_private_rails_runtime_status);
                }
            }
            Err(e) => self.pf_err(e.to_string(), cx),
        }
    }

    fn mon_pres(
        &self,
        meta: (String, String, bool, u8),
        exec: impl FnOnce(Svc, Pres) -> Result<MonSnap, ServiceError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let Some((ui_gen, seq)) = self.pf_mut(cx, |s| {
            if s.monerium.busy_gen.is_some() {
                return None;
            }
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            Some((s.ui_generation, seq))
        }) else {
            return;
        };
        let (p, status, req_tor, fl) = meta;
        cx.notify();
        let fnc = (live.service_generation, live.policy_epoch, req_tor);
        let gate = (
            busy_slot as fn(&mut PrivateFundsUiState) -> &mut Option<u64>,
            ui_gen,
            seq,
        );
        let done =
            move |t: &mut Self, res: Result<MonSnap, ServiceError>, cx: &mut Context<Self>| {
                t.pf_update(cx, |s| match res {
                    Ok(snap) => {
                        if fl & 2 != 0 {
                            s.monerium.pending_siwe = None;
                        }
                        if fl & 4 != 0 {
                            wipe_secret_string(&mut s.monerium.siwe_sig_draft);
                            s.monerium.pending_sync_inputs = true;
                        }
                        s.monerium.apply_snapshot(snap);
                        s.set_status(status);
                    }
                    Err(e) => s.set_error(e.to_string()),
                });
                if fl & 1 != 0 {
                    defer_pf(cx, Self::refresh_private_rails_runtime_status);
                }
            };
        self.pf_presence_op(
            p,
            super::PresenceGate {
                fence: fnc,
                slot_of: gate.0,
                ui_gen: gate.1,
                seq: gate.2,
            },
            |_, _| true,
            exec,
            done,
            cx,
        );
    }

    fn mon_presence_act(&self, act: MoneriumAct, cx: &mut Context<Self>) -> Result<(), String> {
        use MoneriumAct as A;
        let m = self.pf_mut(cx, |s| s.monerium.clone());
        let sn = m.snapshot.as_ref();
        let (env, chain, kind) = (m.environment, m.chain, m.account_kind);
        let tor = sn.is_none_or(|x| x.use_tor);
        let pid = sn
            .and_then(|x| x.session.default_profile.clone())
            .unwrap_or_default();
        let addr = m.source_addr_draft.trim().to_owned();
        let (en, cn) = (env.display_name(), chain.display_name());
        let short = Format::middle_truncate(&addr, 14);
        match act {
            A::UnlockProd => {
                let errs = (
                    "Unlocking Monerium Production requires All modes and Private Funds Tor.",
                    "Unlocking Monerium Production requires unlocked All modes.",
                );
                if self.mon_check_transport(errs, cx).is_none() {
                    return Ok(());
                }
                let p = "Confirm owner identity to unlock Monerium Production (live EUR mainnet)."
                    .into();
                let ok = "Unlocked Monerium Production for this session (locks automatically on leave/offline/lock).".into();
                self.mon_pres(
                    (p, ok, tor, 0),
                    |s, pr| s.monerium_unlock_production(&pr),
                    cx,
                );
            }
            A::LinkAddr => {
                let mut sig = m.siwe_sig_draft.trim().to_owned();
                let need = "Sync your profile, enter a 0x address, and paste the signed 0x ownership signature first.";
                ensure!(!pid.is_empty() && !addr.is_empty() && !sig.is_empty(), need);
                let p = format!("Confirm owner identity to link {short} to Monerium {en} ({cn}).");
                let ok = "Linked self-custody wallet to Monerium.".into();
                let ex = move |s: Svc, pr| {
                    let r = s.monerium_link_address(env, (&pid, &addr, chain, kind), &sig, &pr);
                    wipe_secret_string(&mut sig);
                    r
                };
                self.mon_pres((p, ok, tor, 6), ex, cx);
            }
            A::SignAndLink => {
                let active = sn
                    .and_then(|x| x.active_wallet_address.clone())
                    .unwrap_or_default();
                let target = if addr.is_empty() { active } else { addr };
                let need = "Sync your Monerium profile and open your Cloak EVM wallet first.";
                ensure!(!pid.is_empty() && !target.is_empty(), need);
                let st = Format::middle_truncate(&target, 14);
                let p = format!(
                    "Sign Monerium ownership proof with Cloak Wallet ({st}) and link to {en} ({cn})."
                );
                let ok = "Signed ownership proof with Cloak Wallet and linked address.".into();
                let ex = move |s: Svc, pr| {
                    s.monerium_sign_and_link_address(env, &pid, &target, chain, &pr)
                };
                self.mon_pres((p, ok, tor, 3), ex, cx);
            }
            A::MoveIban(iban) => {
                let need = "Enter a linked 0x address before moving your IBAN.";
                ensure!(!addr.is_empty(), need);
                let disp = format_iban_display(&iban);
                let p = format!("Move Monerium {en} IBAN {disp} to {short} on {cn}.");
                let ok = format!("Moved dedicated SEPA IBAN to {cn}.");
                let ex = move |s: Svc, pr| s.monerium_move_iban(env, &iban, &addr, chain, &pr);
                self.mon_pres((p, ok, tor, 1), ex, cx);
            }
            A::UpdateCap => {
                let cur_c = sn.map_or(0, |x| x.daily_spend.limit_cents);
                let new_c =
                    parse_eur_to_cents(m.daily_cap_draft.trim()).map_err(|e| e.to_string())?;
                let (cur_f, new_f) = (format_eur_cents(cur_c), format_eur_cents(new_c));
                if new_c <= cur_c {
                    let res = self.service.monerium_update_daily_limit(env, new_c, None);
                    let ok = format!("Updated Monerium {en} daily EUR cap to {new_f}.");
                    self.mon_snap(res, false, ok, cx);
                } else {
                    let p = format!("Raise Monerium {en} daily EUR cap from {cur_f} to {new_f}.");
                    let ok = format!("Raised Monerium {en} daily EUR cap to {new_f}.");
                    let ex = move |s: Svc, pr| s.monerium_update_daily_limit(env, new_c, Some(&pr));
                    self.mon_pres((p, ok, false, 0), ex, cx);
                }
            }
            A::ProvisionIban => {
                let need = "Enter a linked 0x address before requesting a dedicated SEPA IBAN.";
                ensure!(!addr.is_empty(), need);
                let p = format!(
                    "Confirm owner identity to provision a Monerium {en} SEPA IBAN on {cn}."
                );
                let ok = "Requested dedicated SEPA Instant IBAN.".into();
                let ex = move |s: Svc, pr| s.monerium_provision_iban(env, &addr, chain, &pr);
                self.mon_pres((p, ok, tor, 0), ex, cx);
            }
            _ => {}
        }
        Ok(())
    }

    fn run_monerium_act(&self, act: MoneriumAct, cx: &mut Context<Self>) {
        use MoneriumAct as A;
        let env = self.pf_mut(cx, |s| s.monerium.environment);
        let en = env.display_name();
        match act {
            A::Refresh => self.monerium_refresh_snapshot(cx),
            A::CompleteOAuth => self.monerium_complete_oauth_action(cx),
            A::Sync(order) => self.monerium_sync_action(order, cx),
            A::SubmitOrder(id, wallet) => self.monerium_submit_order_action(&id, wallet, cx),
            A::SaveClientId => {
                let raw = self.pf_mut(cx, |s| s.monerium.client_id_draft.clone());
                let val = (!raw.trim().is_empty()).then_some(raw.as_str());
                let res = self.service.monerium_save_client_id(env, val);
                let ok = format!("Saved Monerium {en} OAuth Client ID.");
                self.mon_snap(res, true, ok, cx);
            }
            A::SetUseTor(on) => {
                let t = "Monerium routing set to Private Funds Tor.";
                let d = "Monerium set to Direct HTTPS (shielded pools still require Tor).";
                let res = self.service.monerium_set_use_tor(env, on);
                self.mon_snap(res, true, Format::pick(on, t, d), cx);
            }
            A::Disconnect => {
                let ok = format!("Disconnected Monerium {en} and cleared sealed OAuth session.");
                let res = self.service.monerium_disconnect(env);
                self.mon_snap_with(res, true, |s| s.monerium.teardown(false), ok, cx);
            }
            A::DismissDraft(id) => {
                let res = self.service.monerium_dismiss_draft(env, &id);
                let ok = "Dismissed pending Monerium SEPA draft.";
                let clr = move |s: &mut PrivateFundsUiState| {
                    if s.monerium.active_draft_id.as_deref() == Some(&id) {
                        s.monerium.active_draft_id = None;
                    }
                };
                self.mon_snap_with(res, false, clr, ok, cx);
            }
            A::ClearHistory => {
                let ok = "Cleared displayed Monerium order rows (durable daily EUR spend cap preserved).";
                let res = self.service.monerium_clear_display_history(env);
                self.mon_snap(res, false, ok, cx);
            }
            A::CloseReview => self.pf_update(cx, |s| {
                if s.monerium.busy_gen.is_none() {
                    s.monerium.invalidate_staged_review();
                    s.set_status("Review closed. The prepared order remains in Saved SEPA orders.");
                }
            }),
            A::BuildSiwe => {
                let (ch, addr) = self.pf_mut(cx, |s| {
                    (
                        s.monerium.chain,
                        s.monerium.source_addr_draft.trim().to_owned(),
                    )
                });
                let msg = "Prepared EIP-4361 SIWE & Monerium ownership proof. \
                           Sign in your hardware wallet or Safe and paste the 0x signature below.";
                match self.service.monerium_build_siwe_challenge(env, ch, &addr) {
                    Ok(c) => self.pf_update(cx, |s| {
                        s.monerium.pending_siwe = Some(c);
                        s.set_status(msg);
                    }),
                    Err(e) => self.pf_err(e.to_string(), cx),
                }
            }
            A::PrepareOrder => {
                let m = self.pf_mut(cx, |s| s.monerium.clone());
                let opt = |v: &str| (!v.trim().is_empty()).then(|| v.trim().to_owned());
                let req = MoneriumPrepareOrderParams {
                    environment: m.environment,
                    chain: m.chain,
                    account_kind: m.account_kind,
                    source_address: m.source_addr_draft.trim().to_owned(),
                    recipient_name: m.recipient_name_draft.trim().to_owned(),
                    recipient_kind: m.recipient_kind,
                    recipient_country: opt(&m.recipient_country_draft),
                    recipient_iban: m.recipient_iban_draft.trim().to_owned(),
                    amount_eur: m.eur_amount_draft.trim().to_owned(),
                    memo: opt(&m.memo_draft),
                    source_draft_id: m.active_draft_id.clone(),
                };
                let ep = self.session.read(cx).policy_epoch;
                let staged = "ERC-7730 clear-sign preview staged. Verify every field, then confirm \
                              with Cloak Wallet or paste an external / Safe signature.";
                match self.service.monerium_prepare_redeem_order(&req) {
                    Ok(prep) => self.pf_update(cx, |s| {
                        s.monerium.start_review(prep.intent, ep);
                        let has = s.monerium.prepared_order.is_some();
                        let ex = "Review the existing order before continuing.";
                        s.set_status(Format::pick(has, staged, ex));
                    }),
                    Err(e) => self.pf_err(e.to_string(), cx),
                }
                self.monerium_refresh_snapshot(cx);
            }
            A::CancelPrepared(t_env, id) => {
                let cur = self.pf_mut(cx, |s| {
                    let m = &s.monerium;
                    m.environment == t_env
                        && m.open_intent_id.as_deref() == Some(id.as_str())
                        && m.busy_gen.is_none()
                });
                if !cur {
                    return;
                }
                match self.service.monerium_cancel_prepared_order(t_env, &id) {
                    Ok(snap) => self.pf_update(cx, |s| {
                        let pend = snap
                            .journal
                            .intents
                            .iter()
                            .any(|i| i.intent_id == id && i.is_unresolved());
                        s.monerium.apply_snapshot(snap);
                        let a = "Review the order and its daily allowance.";
                        let b = "Cancelled the prepared order.";
                        s.set_status(Format::pick(pend, a, b));
                    }),
                    Err(e) => {
                        self.pf_err(e.to_string(), cx);
                        self.monerium_refresh_snapshot(cx);
                    }
                }
            }
            other => {
                if let Err(e) = self.mon_presence_act(other, cx) {
                    self.pf_err(e, cx);
                }
            }
        }
    }

    fn monerium_refresh_snapshot(&self, cx: &mut Context<Self>) {
        if self.service.snapshot().is_err() {
            return;
        }
        let Some(env) = self.pf_mut(cx, |s| {
            if s.active_rail != RailId::Monerium || s.monerium.busy_gen.is_some() {
                return None;
            }
            s.monerium.orders = OrderSnapshot::Unavailable;
            Some(s.monerium.environment)
        }) else {
            return;
        };
        let work = move |svc: Svc| svc.monerium_snapshot(env);
        let done = |t: &mut Self, res: Result<MonSnap, ServiceError>, cx: &mut Context<Self>| {
            t.pf_update(cx, |s| match res {
                Ok(snap) => s.monerium.apply_snapshot(snap),
                Err(e) => {
                    s.monerium.invalidate_staged_review();
                    s.set_error(format!("Could not load saved orders. {e}"));
                }
            });
        };
        self.pf_rail_bg(false, busy_slot, work, done, cx);
    }

    fn monerium_schedule_loopback_poll(&self, cx: &mut Context<Self>) {
        let (ui_gen, poll_seq) = self.pf_mut(cx, |s| {
            let seq = s.next_async_seq();
            s.monerium.loopback_poll_gen = Some(seq);
            (s.ui_generation, seq)
        });
        let wid = self.window_id.clone();
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = weak.update(cx, |this, cx| {
                let keep = with_window_state(cx, &wid, |s| {
                    let g = &mut s.monerium.loopback_poll_gen;
                    s.active_rail == RailId::Monerium
                        && s.ui_generation == ui_gen
                        && g.take_if(|id| *id == poll_seq).is_some()
                });
                if keep {
                    this.monerium_refresh_snapshot(cx);
                }
            });
        })
        .detach();
    }

    fn monerium_start_oauth_action(&self, w: &mut Window, cx: &mut Context<Self>) {
        let m = self.pf_mut(cx, |s| s.monerium.clone());
        let (cid, em) = (m.client_id_draft.trim(), m.email_draft.trim());
        let c = (!cid.is_empty()).then_some(cid);
        let e = (!em.is_empty()).then_some(em);
        let res = self.service.monerium_start_oauth_with_redirect(
            m.environment,
            c,
            e,
            m.use_loopback_oauth,
        );
        match res {
            Ok(started) => {
                let (url, redir) = (started.auth_url.clone(), started.redirect_uri.clone());
                let opened = url.starts_with("https://") && !self.is_any_break_ui_active(cx);
                if opened {
                    let wid = self.window_id.clone();
                    open_external_url_confirm_dialog(
                        &self.service,
                        wid,
                        "monerium-oauth",
                        url,
                        w,
                        cx,
                    );
                }
                let a =
                    "Confirm opening your browser to sign in and return automatically to Cloak.";
                let b = "Open the sign-in link in your browser, then return to Cloak.";
                let tail = Format::pick(opened, a, b);
                self.pf_update(cx, |s| {
                    s.monerium.pending_oauth_start = Some(started);
                    s.set_status(format!("Monerium PKCE S256 ready ({redir}). {tail}"));
                });
                self.monerium_refresh_snapshot(cx);
                if m.use_loopback_oauth {
                    self.monerium_schedule_loopback_poll(cx);
                }
            }
            Err(e) => self.pf_err(e.to_string(), cx),
        }
    }

    fn monerium_complete_oauth_action(&self, cx: &mut Context<Self>) {
        let errs = (
            "Monerium OAuth completion requires unlocked All modes with Private Funds Tor.",
            "Monerium OAuth completion requires unlocked All modes.",
        );
        let Some((sgen, epoch, tor)) = self.mon_check_transport(errs, cx) else {
            return;
        };
        let (env, man) = self.pf_mut(cx, |s| {
            let c = s.monerium.oauth_code_draft.trim().to_owned();
            let st = s.monerium.oauth_state_draft.trim().to_owned();
            (
                s.monerium.environment,
                (!c.is_empty() && !st.is_empty()).then_some((c, st)),
            )
        });
        let work = move |svc: Svc| svc.monerium_complete_oauth_callback(env, sgen, epoch, man);
        let done =
            move |this: &mut Self, res: Result<MonSnap, ServiceError>, cx: &mut Context<Self>| {
                let ok = this.pf_mut(cx, |s| match res {
                    Ok(snap) => {
                        let (conn, en) = (snap.session.connected, env.display_name());
                        let r = Format::pick(snap.use_tor, "Private Funds Tor", "Direct HTTPS");
                        s.monerium.apply_snapshot(snap);
                        s.set_status(format!("Connected to Monerium {en} over {r}."));
                        conn
                    }
                    Err(e) => {
                        if let Some(sn) = s.monerium.snapshot.as_mut() {
                            sn.has_pending_oauth_callback = false;
                        }
                        s.set_error(e.to_string());
                        false
                    }
                });
                if ok {
                    defer_pf(cx, Self::refresh_private_rails_runtime_status);
                    this.monerium_sync_action(None, cx);
                }
            };
        self.pf_rail_bg(tor, busy_slot, work, done, cx);
    }

    fn monerium_sync_action(&self, order: Option<String>, cx: &mut Context<Self>) {
        let errs = (
            "Start Private Funds Tor in All modes to sync Monerium.",
            "Switch to All modes and unlock Cloak to sync Monerium.",
        );
        let Some((sgen, epoch, tor)) = self.mon_check_transport(errs, cx) else {
            return;
        };
        let Some((env, addr)) = self.pf_mut(cx, |s| {
            let m = &s.monerium;
            if m.busy_gen.is_some() {
                return None;
            }
            let addr = if let Some(id) = &order {
                let j = &m.snapshot.as_ref()?.journal;
                let ok = |i: &&OrderIntent| {
                    Some(id) == m.open_intent_id.as_ref()
                        && &i.intent_id == id
                        && j.can_check_status(i)
                };
                j.intents.iter().find(ok)?.source_address.clone()
            } else {
                m.source_addr_draft.trim().to_owned()
            };
            Some((m.environment, (!addr.is_empty()).then_some(addr)))
        }) else {
            return;
        };
        let work = move |svc: Svc| svc.monerium_sync(env, addr.as_deref(), sgen, epoch);
        let done =
            move |this: &mut Self, res: Result<MonSnap, ServiceError>, cx: &mut Context<Self>| {
                this.pf_update(cx, |s| {
                    if order.is_some() && s.monerium.open_intent_id != order {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            let msg = if let Some(id) = &order {
                                match snap.journal.intents.iter().find(|i| &i.intent_id == id) {
                                    Some(i) if !i.is_unresolved() => {
                                        format!("SEPA order · {}", i.phase.display_label())
                                    }
                                    _ => "Status checked. The order still needs review.".into(),
                                }
                            } else {
                                let (en, n) = (env.display_name(), snap.journal.ibans.len());
                                let r = Format::pick(snap.use_tor, "Tor", "Direct HTTPS");
                                format!("Synced Monerium {en} via {r} ({n} IBAN(s)).")
                            };
                            s.set_status(msg);
                            s.monerium.apply_snapshot(snap);
                        }
                        Err(e) if order.is_some() => {
                            s.set_error(format!("Status check failed. The order remains open. {e}"))
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                defer_pf(cx, Self::refresh_private_rails_runtime_status);
            };
        self.pf_rail_bg(tor, busy_slot, work, done, cx);
    }

    fn monerium_submit_order_action(
        &self,
        displayed_id: &str,
        use_wallet: bool,
        cx: &mut Context<Self>,
    ) {
        let errs = (
            "SEPA order submission requires unlocked All modes with Private Funds Tor.",
            "SEPA order submission requires unlocked All modes.",
        );
        let Some((sgen, epoch, tor)) = self.mon_check_transport(errs, cx) else {
            return;
        };
        let prep = self.pf_mut(cx, |s| {
            let m = &mut s.monerium;
            if m.busy_gen.is_some() || !m.review_acks_satisfied(epoch) {
                return None;
            }
            let ord = m
                .prepared_order
                .as_ref()
                .filter(|p| p.intent_id == displayed_id)?
                .clone();
            let sig = (!use_wallet).then(|| m.order_sig_draft.trim().to_owned());
            if sig.as_ref().is_some_and(String::is_empty) {
                return None;
            }
            let risk = m.review_risk_ack || !ord.preview.requires_risk_ack;
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            Some((ord, sig, risk, s.ui_generation, seq))
        });
        let Some((prepared, sig, risk_ack, ui_gen, seq)) = prep else {
            let w_err = "Tick all required ERC-7730 review checkboxes first.";
            let e_err = "Review this order again and confirm each required field before signing.";
            return self.pf_err(Format::pick(use_wallet, w_err, e_err), cx);
        };
        let (env, id) = (prepared.environment, prepared.intent_id.clone());
        let verb = Format::pick(
            use_wallet,
            "Sign with Cloak Wallet and send Monerium",
            "Approve Monerium",
        );
        let (en, amt, iban) = (
            env.display_name(),
            &prepared.preview.amount_eur_formatted,
            &prepared.preview.recipient_iban_display,
        );
        let prompt = format!("{verb} {en} SEPA wire {amt} to {iban}.");
        cx.notify();
        let bef = move |s: &mut PrivateFundsUiState, now: &ServiceSnapshot| {
            let ok = session_fence_matches(now, sgen, epoch, tor)
                && s.monerium.review_acks_satisfied(epoch)
                && s.monerium
                    .prepared_order
                    .as_ref()
                    .is_some_and(|p| p.intent_id == id);
            if ok {
                // From handoff onward only the journal can say whether the order was sent.
                s.monerium.open_order(Some(id.clone()));
                s.monerium.orders = OrderSnapshot::Pending;
                s.set_status("Waiting for Monerium to confirm the order.");
            }
            ok
        };
        let ex = move |svc: Svc, pres: Pres| match sig {
            Some(signature_hex) => {
                let p = MoneriumExecuteOrderParams {
                    environment: env,
                    intent_id: prepared.intent_id,
                    signature_hex,
                    risk_acknowledged: risk_ack,
                    expected_service_generation: sgen,
                    expected_policy_epoch: epoch,
                };
                svc.monerium_execute_redeem_order(&p, &pres)
            }
            None => svc.monerium_sign_and_execute_redeem_order(
                env,
                &prepared.intent_id,
                risk_ack,
                sgen,
                epoch,
                &pres,
            ),
        };
        self.pf_presence_op(
            prompt,
            super::PresenceGate {
                fence: (sgen, epoch, tor),
                slot_of: busy_slot,
                ui_gen,
                seq,
            },
            bef,
            ex,
            move |t, res, cx| {
                t.pf_update(cx, |s| match res {
                    Ok(done) => {
                        if s.monerium.active_draft_id == done.intent.source_draft_id {
                            s.monerium.active_draft_id = None;
                        }
                        let lbl = done.intent.phase.display_label();
                        s.set_status(format!("Monerium SEPA order · {lbl}"));
                    }
                    Err(e) => s.set_error(e.to_string()),
                });
                t.monerium_refresh_snapshot(cx);
                defer_pf(cx, Self::refresh_private_rails_runtime_status);
            },
            cx,
        );
    }

    pub(super) fn panel_monerium_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use {AccKind::*, Chain::*, MoneriumAct as A, MoneriumEnvironment::*, RecipKind::*};
        let (st, sess) = (panel.state, panel.session);
        let (m, snap) = (&st.monerium, st.monerium.snapshot.as_ref());
        let off = sess.locked
            || sess.offline_session_enforced
            || sess.security_profile == SecurityProfile::LocalOnly;
        if !off && m.orders == OrderSnapshot::Pending && m.busy_gen.is_none() {
            defer_pf(cx, |t, cx| t.monerium_refresh_snapshot(cx));
        }
        let connected = snap.is_some_and(|s| s.session.connected);
        let prod_ok = snap.is_some_and(|s| s.production_unlocked);
        let cb_ready = snap.is_some_and(|s| s.has_pending_oauth_callback);
        let loopback = snap.is_some_and(|s| s.loopback_listening);
        let use_tor = snap.is_none_or(|s| s.use_tor);
        let t_ok = (!use_tor || sess.tor_available)
            && sess.security_profile == SecurityProfile::PrivateCloud
            && !off;
        let has_cid = !m.client_id_draft.trim().is_empty()
            || snap.is_some_and(|s| s.configured_client_id.is_some());
        let (busy, hidden) = (m.busy_gen.is_some(), st.privacy_shield_hidden);
        let off_busy = off || busy;
        if !self.is_any_break_ui_active(cx) {
            if cb_ready
                && snap.is_some_and(|s| s.session.has_pending_oauth && s.egress.allowed)
                && !busy
            {
                defer_pf(cx, |t, cx| t.monerium_complete_oauth_action(cx));
            } else if loopback && !cb_ready && !connected && m.loopback_poll_gen.is_none() {
                defer_pf(cx, |t, cx| t.monerium_schedule_loopback_poll(cx));
            }
        }

        let rt_row = self.rail_runtime_status_row(st, cx);
        let cx: &Context<Self> = cx;
        let mut r = Rows::new(cx);
        r.v.push(rt_row);
        let mask = |v: &str| mask_if_shielded(v, hidden);
        let safe = |v: &str| mask_if_shielded(&sanitize_untrusted(v), hidden);

        let eure_c = snap.map_or(0u64, |s| {
            s.journal
                .balances
                .iter()
                .fold(0, |a, b| a.saturating_add(b.amount_cents))
        });
        let today = Utc::now().date_naive().to_string();
        let daily = snap.map(|s| &s.daily_spend).filter(|d| {
            m.orders == OrderSnapshot::Current
                && d.environment == m.environment
                && d.utc_day == today
        });
        let conn_lbl = match (connected, cb_ready, loopback) {
            (true, _, _) => format!("Connected ({})", m.environment.display_name()),
            (_, true, _) => "Callback ready".into(),
            (_, _, true) => "Waiting for browser…".into(),
            _ => "Disconnected".into(),
        };
        let n_ibans = snap.map_or(0, |s| s.journal.ibans.len()).to_string();
        let rem = daily.map_or_else(|| "Unavailable".into(), |d| mask(&d.remaining_formatted));
        let bal = mask(&format_eur_cents(eure_c));
        let metrics = [
            MetricItem::new("Session", conn_lbl)
                .subtitle(m.environment.host())
                .primary(),
            MetricItem::new("IBANs", n_ibans).subtitle("SEPA Instant"),
            MetricItem::new("EURe Balance", bal).subtitle(m.chain.display_name()),
            MetricItem::new("Daily allowance left", rem).subtitle("Today · UTC"),
        ];

        let w = cx.weak_entity();
        let env_o = &[
            (Sandbox, "Sandbox (Default)"),
            (Production, "Production (Live EUR)"),
        ];
        let env_b = SectionTabs::choices("monerium-env", env_o, m.environment, move |v, _, cx| {
            let _ = w.update(cx, |t, cx| {
                t.pf_update(cx, |s| s.monerium.select_environment(v))
            });
        });
        let c_o = &[
            (Gnosis, "Gnosis"),
            (Base, "Base"),
            (Ethereum, "Ethereum"),
            (Polygon, "Polygon"),
        ];
        let k_o = &[
            (SelfCustodyEoa, "Self-Custody EOA"),
            (SafeV141, "Safe v1.4.1 (EIP-1271)"),
        ];
        let b_o = &[
            (false, "cloak:// Deep Link"),
            (true, "127.0.0.1:47814 Loopback"),
        ];
        let ch_b = r.pick("monerium-chain", c_o, m.chain, |m| &mut m.chain, 3);
        let kd_b = r.pick(
            "monerium-account-kind",
            k_o,
            m.account_kind,
            |m| &mut m.account_kind,
            2,
        );
        let cb_b = r.pick(
            "monerium-callback-mode",
            b_o,
            m.use_loopback_oauth,
            |m| &mut m.use_loopback_oauth,
            4,
        );
        let tor_cb = cx.listener(|t, chk, _, cx| t.run_monerium_act(A::SetUseTor(*chk), cx));
        let tor_chk = UiSurface::checkbox(
            "monerium-use-tor",
            "Route Monerium over Tor",
            use_tor,
            off_busy,
            tor_cb,
        );
        let (api, cid_n) = (m.environment.api_base(), m.chain.chain_id(m.environment));
        let eure_a = m
            .chain
            .eure_contract_address(m.environment)
            .unwrap_or("sandbox-eure");
        let net_sub = format!("{api} · Chain {cid_n} · EURe {eure_a}");
        let ch_sub = "Monerium bridges SEPA Instant EUR 1:1 with EURe; Safe uses EIP-1271.";
        let t_on =
            "Private Funds Tor (socks5h://). Turn off if Production returns HTTP 403 on Tor exits.";
        let t_off =
            "Direct HTTPS for Monerium only. Shielded pools (Zama, Aztec, SEAL) still require Tor.";
        let (ch_bar, tor_bar) = (
            UiSurface::bar().child(ch_b).child(kd_b),
            UiSurface::bar().child(tor_chk).child(cb_b),
        );
        r.sub("Environment & Network", net_sub, env_b);
        r.sub("Target Chain & Signing Account", ch_sub, ch_bar);
        let tor_sub = Format::pick(use_tor, t_on, t_off);
        r.sub("Transport & OAuth Callback", tor_sub, tor_bar);
        if m.environment.is_production() && !prod_ok {
            let sub = "Live EUR transfers stay locked until verified owner presence unlocks this session.";
            let unlock = A::UnlockProd.pri(busy || !t_ok, cx);
            r.sub("Production Mainnet Safety Gate", sub, unlock);
        }

        let sync_lbl = if busy {
            "Syncing…"
        } else {
            Format::pick(use_tor, "Sync via Tor", "Sync")
        };
        let oauth_acts = if connected {
            let b1 =
                A::Sync(None).btn_as("monerium-sync", sync_lbl, Btn::Primary, busy || !t_ok, cx);
            Btn::pair(b1, A::Disconnect.ghost(busy, cx))
        } else {
            let no_man = !cb_ready
                && (m.oauth_code_draft.trim().is_empty() || m.oauth_state_draft.trim().is_empty());
            let scb = cx.listener(|t, _, w, cx| t.monerium_start_oauth_action(w, cx));
            let (d1, d2) = (busy || !t_ok || !has_cid, busy || !t_ok || no_man);
            let b1 = Btn::primary("monerium-start-oauth", "Start OAuth PKCE", d1, scb);
            let lbl = Format::pick(cb_ready, "Complete Callback", "Complete Sign-In");
            let b2 = A::CompleteOAuth.btn_as("monerium-complete-oauth", lbl, Btn::Ghost, d2, cx);
            Btn::pair(b1, b2)
        };
        let cid_note = match snap.and_then(|s| s.client_id_source.as_deref()) {
            Some("bundled") => "Built-in Cloak Client ID ready",
            Some("env") => "Environment Client ID ready",
            Some("custom") => "Custom Client ID saved",
            _ => "Paste your Monerium OAuth Client ID (or set CLOAK_MONERIUM_*_CLIENT_ID)",
        };
        let redir = Format::pick(
            m.use_loopback_oauth,
            MONERIUM_LOOPBACK_REDIRECT_URI,
            MONERIUM_CLOAK_REDIRECT_URI,
        );
        let prof_sub = match snap.filter(|s| s.session.connected) {
            Some(s) => {
                let ss = &s.session;
                let who = ss
                    .email
                    .as_deref()
                    .or(ss.default_profile.as_deref())
                    .unwrap_or("connected");
                let st_l = ss.profile_state.as_deref().unwrap_or("active");
                format!("Profile {who} ({st_l}) · {cid_note}")
            }
            None => format!("{cid_note} · Callback {redir}"),
        };
        r.sub("Monerium OAuth 2.0 PKCE", prof_sub, oauth_acts);
        if !connected && let Some(err) = snap.and_then(|s| s.last_oauth_error.as_deref()) {
            let b = PostureBanner::new(Tone::ErrorRed, "OAuth Callback Error")
                .body(sanitize_untrusted(err));
            r.v.push(b.padded(cx));
        }
        if let Some(inp) = &m.inputs {
            let portal = Format::pick(
                m.environment.is_production(),
                "https://monerium.app",
                "https://monerium.dev",
            );
            let p_sp = ("monerium-open-portal", "Monerium Portal", "monerium-portal");
            let b_port = ext_btn(p_sp, portal.into(), off, cx);
            r.strip([
                flex_in("monerium-cid-in", 220., &inp.client_id),
                flex_in("monerium-email-in", 170., &inp.email),
                A::SaveClientId.ghost(off_busy, cx).into_any_element(),
                b_port.into_any_element(),
            ]);
            if !connected && m.pending_oauth_start.is_some() {
                r.strip([
                    flex_in("monerium-oauth-code-in", 200., &inp.oauth_code),
                    flex_in("monerium-oauth-state-in", 180., &inp.oauth_state),
                ]);
            }
        } else {
            let cb = cx.listener(|t, _, w, cx| {
                ensure_monerium_inputs(w, cx, &t.window_id);
                cx.notify();
            });
            let open = Btn::act(
                "monerium-enable-inputs",
                "Configure Client ID & Forms…",
                Btn::Ghost,
                cb,
            );
            r.strip([open.into_any_element()]);
        }
        if let Some(ref o) = m.pending_oauth_start {
            let a_sp = ("monerium-open-auth-url", "Open in Browser", "monerium-auth");
            let b1 = ext_btn(a_sp, o.auth_url.clone(), off, cx);
            let b2 = r.copy("monerium-copy-auth-url", o.auth_url.clone());
            let ttl = format!("PKCE Sign-In URL (redirects to {})", o.redirect_uri);
            let url = o.auth_url.clone();
            r.sel("monerium-auth-url", ttl, url, Btn::pair(b1, b2));
        }

        // SIWE wallet linking & IBANs
        let eoa_1c = m.account_kind == SelfCustodyEoa && active_wallet_matches(m);
        let active_addr = snap.and_then(|s| s.active_wallet_address.as_deref());
        let wallet_sub = if eoa_1c {
            let s = Format::middle_truncate(active_addr.unwrap_or(""), 14);
            format!(
                "Cloak Wallet {s} ready for 1-click ownership signing (owner confirmation required)."
            )
        } else if m.account_kind == SafeV141 {
            "Safe v1.4.1 uses EIP-1271 contract signatures. Build the challenge, sign in Safe, then paste.".into()
        } else if let Some(addr) = active_addr {
            let s = Format::middle_truncate(addr, 14);
            format!(
                "Active Cloak Wallet is {s} — match it for 1-click signing, or paste an external signature."
            )
        } else {
            "Open your Cloak EVM wallet for 1-click signing, or build & paste an external signature.".into()
        };
        let (no_net, no_src) = (
            busy || !t_ok || !connected,
            m.source_addr_draft.trim().is_empty(),
        );
        let link_btn = if eoa_1c {
            A::SignAndLink.pri(no_net, cx)
        } else {
            A::LinkAddr.ghost(no_net || m.siwe_sig_draft.trim().is_empty(), cx)
        };
        let prov = A::ProvisionIban.ghost(no_net || no_src, cx);
        let mut siwe_acts = UiSurface::bar().child(link_btn).child(prov);
        if !eoa_1c {
            siwe_acts = siwe_acts.child(A::BuildSiwe.ghost(off || no_src, cx));
        }
        let w_ttl = "Self-Custody Wallet (EIP-4361 SIWE) & IBAN";
        r.sub(w_ttl, wallet_sub, siwe_acts);
        if let Some(inp) = &m.inputs {
            let mut fs = vec![flex_in("monerium-source-addr-in", 240., &inp.source_addr)];
            if !eoa_1c || !m.siwe_sig_draft.trim().is_empty() {
                fs.push(flex_in("monerium-siwe-sig-in", 220., &inp.siwe_sig));
            }
            r.strip(fs);
        }
        if let Some(ref ch) = m.pending_siwe {
            let dig = format!("Ownership digest {}", ch.ownership_eip191_digest_hex);
            let ttl = "Monerium Ownership Message (sign with EIP-191 / Safe)";
            let row = readout_row(
                "monerium-siwe-ownership",
                ttl,
                &ch.ownership_message,
                dig,
                cx,
            );
            r.v.push(row);
            let body = format!("{}\nDigest: {}", ch.siwe_message, ch.siwe_eip191_digest_hex);
            let cp = r.copy("monerium-copy-ownership", ch.ownership_message.clone());
            let ct = "EIP-4361 SIWE Challenge";
            r.sel("monerium-siwe-challenge", ct, body, cp);
        }
        if let Some(s) = snap {
            let (t_ch, t_addr) = (
                m.chain.wire_name_for(m.environment),
                m.source_addr_draft.trim(),
            );
            for (idx, ib) in s.journal.ibans.iter().enumerate() {
                let disp = mask(&format_iban_display(&ib.iban));
                let bic = if ib.bic.is_empty() {
                    "SEPA".into()
                } else {
                    format!("BIC {}", sanitize_untrusted(&ib.bic))
                };
                let diff = !ib.chain.eq_ignore_ascii_case(t_ch)
                    || !ib.address.eq_ignore_ascii_case(t_addr);
                let cp = r.copy(format!("monerium-copy-iban-{idx}"), ib.iban.clone());
                let trail: AnyElement = if !no_net && !t_addr.is_empty() && diff {
                    let mv_id = format!("monerium-move-iban-{idx}");
                    let mv_lbl = format!("Move to {}", m.chain.display_name());
                    let mv =
                        A::MoveIban(ib.iban.clone()).btn_as(mv_id, mv_lbl, Btn::Ghost, false, cx);
                    Btn::pair(mv, cp).into_any_element()
                } else {
                    cp.into_any_element()
                };
                let short_a = Format::middle_truncate(&ib.address, 14);
                let ttl = format!("Dedicated IBAN · {} ({})", ib.chain, ib.state);
                let body = format!("{disp} · {bic} · {short_a}");
                r.sel(format!("monerium-iban-{idx}"), ttl, body, trail);
            }
        }

        // Daily cap, saved SEPA orders, unresolved intents & pending agent drafts
        let allowance = daily.map_or_else(
            || "Refresh saved orders for current details and today's allowance.".to_owned(),
            |d| {
                let (day, u, l, rm) = (&d.utc_day, mask(&d.used_formatted), mask(&d.limit_formatted), mask(&d.remaining_formatted));
                format!("{day} UTC · {u} of {l} used, including holds ({rm} left). Raising the cap requires owner confirmation.")
            },
        );
        let cap_right: AnyElement = if let Some(inp) = &m.inputs {
            let dis = off_busy || parse_eur_to_cents(&m.daily_cap_draft).is_err();
            let cap_in =
                UiSurface::flex_input("monerium-daily-cap-in", 110., &inp.daily_cap, false);
            let cap_b = A::UpdateCap.ghost(dis, cx);
            UiSurface::bar()
                .child(cap_in)
                .child(cap_b)
                .into_any_element()
        } else {
            let left = daily.map_or_else(
                || "Refresh".into(),
                |d| format!("{} left", mask(&d.remaining_formatted)),
            );
            StatusPill::label(left, Tone::Neutral, cx).into_any_element()
        };
        r.sub("Daily EUR Spend Cap", allowance.clone(), cap_right);
        let clr_dis = off_busy || snap.is_none_or(|s| s.journal.orders.is_empty());
        let (b_ref, b_clr) = (
            A::Refresh.ghost(off_busy, cx),
            A::ClearHistory.ghost(clr_dis, cx),
        );
        r.sub("Saved SEPA orders", allowance, Btn::pair(b_ref, b_clr));
        if let Some(s) = snap {
            let dis = off_busy || m.orders != OrderSnapshot::Current;
            let live = t_ok && connected;
            for it in s
                .journal
                .intents
                .iter()
                .filter(|i| i.is_unresolved() && i.environment == m.environment)
                .rev()
            {
                r.v.push(self.monerium_order_row(panel, s, it, dis, live, cx));
            }
            for draft in s
                .journal
                .pending_drafts()
                .filter(|d| d.environment == m.environment)
            {
                let dl = draft.clone();
                let lcb = cx.listener(move |t, _, w, cx| {
                    ensure_monerium_inputs(w, cx, &t.window_id);
                    t.pf_update(cx, |s| {
                        if s.monerium.environment == dl.environment {
                            s.monerium.load_draft_into_form(&dl);
                            s.set_status("Loaded agent SEPA draft into review form.");
                        }
                    });
                });
                let lid = format!("monerium-load-draft-{}", draft.draft_id);
                let load = Btn::primary(lid, "Load into Review", dis, lcb);
                let dism = A::DismissDraft(draft.draft_id.clone()).ghost(dis, cx);
                let (amt, nm) = (
                    mask(&draft.preview.amount_eur_formatted),
                    safe(&draft.recipient_name),
                );
                let (ib, why) = (
                    mask(&draft.preview.recipient_iban_display),
                    safe(&draft.rationale),
                );
                let (ttl, sub) = (
                    format!("Pending Agent Draft · {amt} → {nm}"),
                    format!("{ib} · {why}"),
                );
                r.sub(ttl, sub, Btn::pair(load, dism));
            }
        }

        // Outgoing EURe -> SEPA Instant transfer form
        let norm_iban = validate_and_normalize_iban(&m.recipient_iban_draft);
        let amt_ok = parse_eur_to_cents(&m.eur_amount_draft).is_ok();
        let ctry = (!m.recipient_country_draft.trim().is_empty())
            .then_some(m.recipient_country_draft.trim());
        let details = norm_iban.as_ref().ok().map(|ib| {
            build_counterpart_details_json(m.recipient_kind, &m.recipient_name_draft, ctry, ib)
        });
        let can_prep = !off_busy
            && m.orders == OrderSnapshot::Current
            && m.open_intent_id.is_none()
            && m.prepared_order.is_none()
            && norm_iban.is_ok()
            && amt_ok
            && details.as_ref().is_some_and(Result::is_ok)
            && !no_src;
        let hint = if !m.recipient_iban_draft.trim().is_empty() && norm_iban.is_err() {
            "IBAN failed local ISO 13616 MOD-97 check.".to_owned()
        } else if !m.eur_amount_draft.trim().is_empty() && !amt_ok {
            "Enter a positive EUR decimal with at most 2 decimals (e.g. 125.50).".to_owned()
        } else if !m.recipient_name_draft.trim().is_empty()
            && let Some(Err(e)) = details
        {
            e.to_string()
        } else {
            "Stage a deterministic ERC-7730 clear-sign preview before signing or submitting."
                .to_owned()
        };
        let rc_o = &[(Company, "Company"), (Individual, "Individual")];
        let rc_b = r.pick(
            "monerium-recipient-kind",
            rc_o,
            m.recipient_kind,
            |m| &mut m.recipient_kind,
            2,
        );
        let prep_bar = UiSurface::bar()
            .child(rc_b)
            .child(A::PrepareOrder.pri(!can_prep, cx));
        r.sub("Outgoing EURe → SEPA Instant", hint, prep_bar);
        if let Some(inp) = &m.inputs {
            r.strip([
                flex_in("monerium-rec-name-in", 180., &inp.recipient_name),
                flex_in("monerium-rec-country-in", 96., &inp.recipient_country),
                flex_in("monerium-rec-iban-in", 210., &inp.recipient_iban),
            ]);
            r.strip([
                flex_in("monerium-eur-amt-in", 140., &inp.eur_amount),
                flex_in("monerium-memo-in", 220., &inp.memo),
            ]);
        }

        let (tone, title, body) = mon_posture_banner(t_ok, use_tor, &panel.policy.detail);
        let needs_rel = snap.is_some_and(|s| s.journal.intents.iter().any(|i| i.needs_release()));
        let rel = Some(
            "Check storage and reopen Cloak. The original order will not be sent again.".into(),
        );
        let exp = Some("Open the prepared order in Saved SEPA orders and cancel it before preparing a new one.".into());
        let mut page = FormPageBuilder::new("monerium-panel")
            .gap(12.)
            .banner(tone, title, Some(body.into()), cx)
            .metrics(metrics, cx)
            .bare_section("monerium-core-group", cx)
            .rows(r.v);
        if needs_rel {
            page = page.banner(Tone::SecurityOrange, "Daily limit update pending", rel, cx);
        }
        if let Some(prep) = m.prepared_order.as_ref() {
            if !approval_current(prep, sess.policy_epoch) {
                page = page.banner(Tone::SecurityOrange, "Approval expired or changed", exp, cx);
            } else {
                let live_ok = t_ok && connected && (!prep.environment.is_production() || prod_ok);
                let card = self.render_monerium_clear_sign_review(st, prep, live_ok, busy, cx);
                page = page.standalone(card, cx);
            }
        }
        page.finish(cx)
    }

    fn monerium_order_row(
        &self,
        panel: RailPanel<'_>,
        snapshot: &MonSnap,
        intent: &OrderIntent,
        dis: bool,
        online: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        use MoneriumAct as A;
        let (hidden, env, id) = (
            panel.state.privacy_shield_hidden,
            intent.environment,
            intent.intent_id.clone(),
        );
        let mask = |v: &str| mask_if_shielded(v, hidden);
        let open = panel.state.monerium.open_intent_id.as_ref() == Some(&id);
        let tid = id.clone();
        let o_cb = cx.listener(move |t, _, _, cx| {
            t.pf_update(cx, |s| {
                if s.monerium.environment == env {
                    s.monerium.open_order((!open).then(|| tid.clone()));
                }
            });
            if !open {
                t.monerium_refresh_snapshot(cx);
            }
        });
        let (o_id, o_lbl) = (
            format!("monerium-open-{id}"),
            Format::pick(open, "Close details", "View order"),
        );
        let o_btn = Btn::of(o_id, o_lbl, Btn::Ghost, dis, o_cb);
        let mut acts = UiSurface::bar().gap_1().child(o_btn);
        let src = Format::pick(
            intent.source_draft_id.is_some(),
            "Agent draft",
            "SEPA order",
        );
        let (ph, amt) = (
            intent.phase.display_label(),
            mask(&intent.preview.amount_eur_formatted),
        );
        let ttl = format!("{src} · {ph} · {amt}");
        let nm = mask(&sanitize_untrusted(&intent.recipient_name));
        let ib = mask(&intent.preview.recipient_iban_display);
        let mut det = format!("{nm} · {ib}");
        if open {
            let (en, cn, mid) = (env.display_name(), intent.chain.display_name(), mask(&id));
            det.push_str(&format!(" · {en} · {cn} · Order {mid}"));
            if let Some(day) = &intent.reservation_day {
                det.push_str(&format!(" · Allowance day {day} UTC"));
            }
            if intent.phase == Phase::Prepared {
                if approval_current(intent, panel.session.policy_epoch) {
                    let rid = id.clone();
                    let cb = cx.listener(move |t, _, w, cx| {
                        ensure_monerium_inputs(w, cx, &t.window_id);
                        t.pf_update(cx, |s| s.monerium.resume_review(&rid));
                    });
                    let r_id = format!("monerium-resume-{id}");
                    acts = acts.child(Btn::primary(r_id, "Review order", dis || !online, cb));
                } else {
                    det.push_str(
                        " · Approval expired or changed. Cancel before preparing a new order.",
                    );
                }
                acts = acts.child(A::CancelPrepared(env, id).ghost(dis, cx));
            } else if snapshot.journal.can_check_status(intent) {
                if let Some(pid) = &intent.monerium_order_id {
                    let p = mask(&sanitize_untrusted(pid));
                    det.push_str(&format!(" · Monerium ID {p}"));
                }
                acts = acts.child(A::Sync(Some(id)).pri(dis || !online, cx));
            } else if matches!(intent.phase, Phase::Failed | Phase::Cancelled) {
                det.push_str(" · The daily allowance still needs review.");
            } else {
                det.push_str(" · No unique Monerium reference. Review with Monerium before making another payment.");
            }
        }
        Row::sub(ttl, det, acts, cx)
    }

    fn render_monerium_clear_sign_review(
        &self,
        st: &PrivateFundsUiState,
        prepared: &OrderIntent,
        can_submit_live: bool,
        busy: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        use MoneriumAct as A;
        let (m, prev, bind) = (&st.monerium, &prepared.preview, &prepared.approval_binding);
        let use_w = prepared.account_kind == AccKind::SelfCustodyEoa
            && active_wallet_matches(m)
            && m.order_sig_draft.trim().is_empty();
        let mut r = Rows::new(cx);
        for f in &prev.fields {
            let sub = Format::pick(f.monospaced, "Verified exact value", "ERC-7730 field");
            r.v.push(Row::kv_sub(f.label.clone(), sub, f.value.clone(), cx));
        }
        let b_val = format!(
            "{} · Epoch {} · Expires {}",
            bind.artifact_or_args_sha256, bind.policy_epoch, bind.expires_at_rfc3339
        );
        let cp = r.copy("monerium-copy-order-msg", prev.place_order_message.clone());
        let mt = "Canonical placeOrderMessage (sign via Cloak Wallet EIP-191 or Safe)";
        let msg = prev.place_order_message.clone();
        r.sel("monerium-place-order-msg", mt, msg, cp);
        let dig = &prev.eip191_digest_hex;
        r.v.push(plain_sel_row(
            "monerium-order-eip191",
            "EIP-191 Digest",
            dig,
            cx,
        ));
        r.v.push(plain_sel_row(
            "monerium-approval-v3",
            "ApprovalBindingV3 Digest",
            b_val,
            cx,
        ));
        if use_w {
            let sub = "Owner confirmation required before Cloak Wallet signs";
            r.v.push(Row::kv_sub(
                "Signing Method",
                sub,
                "Cloak Wallet (1-click EIP-191)",
                cx,
            ));
        }
        if let Some(inp) = &m.inputs {
            r.strip([flex_in("monerium-order-sig-in", 280., &inp.order_sig)]);
        }

        let tone = if prepared.environment.is_production() {
            PrivacyBadgeTone::Caution
        } else {
            PrivacyBadgeTone::PrivateCloud
        };
        let close_cb = cx.listener(|t, _, _, cx| t.run_monerium_act(A::CloseReview, cx));
        let risks = prev.risks.iter().map(|f| {
            let t = match f.severity {
                RiskSev::Critical => Tone::ErrorRed,
                RiskSev::Caution => Tone::SecurityOrange,
                RiskSev::Info => Tone::Neutral,
            };
            PostureBanner::new(t, f.title.clone())
                .body(f.detail.clone())
                .render(cx)
                .into_any_element()
        });
        let ack_vals = [m.review_verified_ack, m.review_risk_ack, m.review_prod_ack];
        let ack = |k: usize, id: &'static str, lbl: &'static str| {
            let cb = cx.listener(move |t, c, _, cx| {
                t.pf_update(cx, |s| match k {
                    0 => s.monerium.review_verified_ack = *c,
                    1 => s.monerium.review_risk_ack = *c,
                    _ => s.monerium.review_prod_ack = *c,
                })
            });
            UiSurface::checkbox(id, lbl, ack_vals[k], busy, cb)
        };
        let l_ver = "I verified the exact recipient name, IBAN, chain, and EUR amount.";
        let l_rsk =
            "I acknowledge the first-time IBAN / large-transfer SEPA irreversibility risks.";
        let l_prd = "I explicitly confirm sending real live EUR on Production mainnet.";
        let mut checks = v_flex()
            .gap_1p5()
            .child(ack(0, "monerium-ack-verified", l_ver));
        if prev.requires_risk_ack {
            checks = checks.child(ack(1, "monerium-ack-risk", l_rsk));
        }
        if prev.requires_production_opt_in {
            checks = checks.child(ack(2, "monerium-ack-prod", l_prd));
        }
        let ready = can_submit_live
            && !busy
            && m.review_acks_satisfied(self.session.read(cx).policy_epoch)
            && (use_w || !m.order_sig_draft.trim().is_empty());
        let (sub_id, sub_lbl) = if use_w {
            let l = Format::pick(
                busy,
                "Signing & Submitting…",
                "Sign & Send with Cloak Wallet (Owner Confirm)",
            );
            ("monerium-approve-sign-send", l)
        } else {
            let l = Format::pick(
                busy,
                "Verifying & Submitting…",
                "Approve & Send SEPA Order (Owner Confirm)",
            );
            ("monerium-approve-send", l)
        };
        let sub_act = A::SubmitOrder(prepared.intent_id.clone(), use_w);
        let sub_btn = sub_act.btn_as(sub_id, sub_lbl, Btn::Primary, !ready, cx);
        let close_b = A::CloseReview.ghost(busy, cx);
        let bar = ActionBar::new("monerium-clear-sign-actions")
            .secondary(close_b)
            .primary(sub_btn);
        let ttl = format!("ERC-7730 Clear-Sign Review · {}", prev.action);
        let fields = UiSurface::group_rows("monerium-clear-sign-fields", r.v, cx);
        let cid = "monerium-clear-sign-card";
        let xid = "monerium-clear-sign-header-close";
        ConfirmSheet::clear_sign(cid, ttl, xid, close_cb)
            .posture(prepared.environment.display_name(), tone)
            .extras(risks)
            .extra(fields)
            .extra(checks)
            .action_bar(bar, cx)
            .render(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn monerium_ui_teardown_wipes_volatile_secrets_and_review_state() {
        let mut st = MoneriumUiState::default();
        st.oauth_code_draft = "SECRET_CODE".into();
        st.oauth_state_draft = "SECRET_STATE".into();
        st.siwe_sig_draft = "0xdeadbeef".into();
        st.order_sig_draft = "0xcafebabe".into();
        st.review_verified_ack = true;
        st.review_risk_ack = true;
        st.review_prod_ack = true;
        st.busy_gen = Some(7);

        st.teardown(true);
        assert!(st.oauth_code_draft.is_empty());
        assert!(st.oauth_state_draft.is_empty());
        assert!(st.siwe_sig_draft.is_empty());
        assert!(st.order_sig_draft.is_empty());
        assert!(!st.review_verified_ack && !st.review_risk_ack && !st.review_prod_ack);
        assert!(st.busy_gen.is_none());
        assert!(st.prepared_order.is_none());
    }

    #[core::prelude::v1::test]
    fn monerium_environment_switch_clears_review_and_client_draft() {
        let mut st = MoneriumUiState::default();
        st.client_id_draft = "sandbox-client".into();
        st.review_verified_ack = true;
        st.select_environment(MoneriumEnvironment::Production);
        assert_eq!(st.environment, MoneriumEnvironment::Production);
        assert!(st.client_id_draft.is_empty());
        assert!(!st.review_verified_ack);
        assert!(st.pending_sync_inputs);
    }
}
