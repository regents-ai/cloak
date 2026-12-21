//! Native GPUI Private Funds Monerium (SEPA Instant <-> EURe) rail panel & state machine.
//!
//! Reuses shared `PrivateRailShell`, `cloak-ui-kit`, and `spawn_owner_presence_op` /
//! `spawn_bg_fenced` primitives while enforcing:
//! - Per-rail Tor routing (default Private Funds Tor, explicit opt-out for Production WAF).
//! - Built-in, environment, or custom OAuth PKCE `client_id` + `cloak://` & loopback callbacks.
//! - Explicit ERC-7730 clear-sign review & fresh OS owner presence before SIWE link, IBAN
//!   provisioning/move, Production unlock, or SEPA redeem execution (never silently signs).
//! - Generation tokens on every async op and unconditional volatile teardown on lock/offline.

use chrono::Utc;
use cloak_core::monerium::{
    MONERIUM_CLOAK_REDIRECT_URI, MONERIUM_LOOPBACK_REDIRECT_URI, MoneriumAccountKind,
    MoneriumChain, MoneriumEnvironment, MoneriumOAuthStart, MoneriumOrderDraft,
    MoneriumOrderIntent, MoneriumOrderPhase, MoneriumRecipientKind, MoneriumRiskSeverity,
    MoneriumSiweChallenge, build_counterpart_details_json, format_eur_cents, format_iban_display,
    parse_eur_to_cents, validate_and_normalize_iban,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_desktop_service::{
    DesktopService, MoneriumExecuteOrderParams, MoneriumPrepareOrderParams, MoneriumServiceSnapshot,
};
use cloak_ui_kit::{
    Btn, NoticeTone, act_btn, banner, btn, btn_pair, col, grouped_rows, kv_sub, labeled_checkbox,
    middle_truncate, pick, selectable_row, status_pill, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

use crate::spheres::shared_integration::{
    plain_sel_row, readout_row, session_fence_matches, session_online_unlocked, spawn_bg_fenced,
    spawn_owner_presence_op, wipe_secret_string,
};
use crate::workspace::WorkspaceWindow;

use super::models::{mask_if_shielded, sanitize_untrusted};
use super::rail_panels::{RailPanel, rail_stack};
use super::shell::{choice_bar, input_strip, pf_row};
use super::state::{
    PrivateFundsUiRegistry, PrivateFundsUiState, ensure_window_eviction, update_window_state,
    with_window_state,
};

#[derive(Clone)]
pub(super) struct MoneriumInputs {
    pub client_id: Entity<InputState>,
    pub email: Entity<InputState>,
    pub oauth_code: Entity<InputState>,
    pub oauth_state: Entity<InputState>,
    pub source_addr: Entity<InputState>,
    pub recipient_name: Entity<InputState>,
    pub recipient_country: Entity<InputState>,
    pub recipient_iban: Entity<InputState>,
    pub eur_amount: Entity<InputState>,
    pub memo: Entity<InputState>,
    pub daily_cap: Entity<InputState>,
    pub siwe_sig: Entity<InputState>,
    pub order_sig: Entity<InputState>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OrderSnapshot {
    Pending,
    Current,
    Unavailable,
}

fn approval_current(intent: &MoneriumOrderIntent, epoch: u64) -> bool {
    intent.approval_binding.policy_epoch == epoch && intent.can_submit_at(Utc::now())
}

#[derive(Clone)]
pub(super) struct MoneriumUiState {
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub recipient_kind: MoneriumRecipientKind,
    pub use_loopback_oauth: bool,
    pub snapshot: Option<MoneriumServiceSnapshot>,
    orders: OrderSnapshot,
    pub busy_gen: Option<u64>,
    pub loopback_poll_gen: Option<u64>,
    pub pending_oauth_start: Option<MoneriumOAuthStart>,
    pub pending_siwe: Option<MoneriumSiweChallenge>,
    open_intent_id: Option<String>,
    prepared_order: Option<MoneriumOrderIntent>,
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

impl Default for MoneriumUiState {
    fn default() -> Self {
        let default_loopback = cfg!(debug_assertions) || std::env::var("CLOAK_DEV_LABEL").is_ok();
        Self {
            environment: MoneriumEnvironment::Sandbox,
            chain: MoneriumChain::Gnosis,
            account_kind: MoneriumAccountKind::SelfCustodyEoa,
            recipient_kind: MoneriumRecipientKind::Company,
            use_loopback_oauth: default_loopback,
            snapshot: None,
            orders: OrderSnapshot::Pending,
            busy_gen: None,
            loopback_poll_gen: None,
            pending_oauth_start: None,
            pending_siwe: None,
            open_intent_id: None,
            prepared_order: None,
            review_verified_ack: false,
            review_risk_ack: false,
            review_prod_ack: false,
            active_draft_id: None,
            client_id_draft: String::new(),
            email_draft: String::new(),
            oauth_code_draft: String::new(),
            oauth_state_draft: String::new(),
            source_addr_draft: String::new(),
            recipient_name_draft: String::new(),
            recipient_country_draft: String::new(),
            recipient_iban_draft: String::new(),
            eur_amount_draft: String::new(),
            memo_draft: String::new(),
            daily_cap_draft: String::new(),
            siwe_sig_draft: String::new(),
            order_sig_draft: String::new(),
            inputs: None,
            pending_sync_inputs: false,
        }
    }
}

impl Drop for MoneriumUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl MoneriumUiState {
    pub(super) fn cancel_in_flight(&mut self) {
        self.busy_gen = None;
        self.loopback_poll_gen = None;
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

    fn start_review(&mut self, prepared: MoneriumOrderIntent, epoch: u64) {
        if approval_current(&prepared, epoch) {
            self.open_order(None);
            self.prepared_order = Some(prepared);
        } else {
            self.open_order(Some(prepared.intent_id));
        }
    }

    fn resume_review(&mut self, id: &str) {
        if let Some(snap) = &self.snapshot
            && self.orders == OrderSnapshot::Current
            && self.open_intent_id.as_deref() == Some(id)
            && let Some(intent) = snap.journal.intents.iter().find(|i| i.intent_id == id)
        {
            self.start_review(intent.clone(), snap.policy_epoch);
        }
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.pending_oauth_start = None;
        self.pending_siwe = None;
        self.invalidate_staged_review();
        self.clear_secrets();
        if hard {
            self.open_intent_id = None;
            self.snapshot = None;
            self.orders = OrderSnapshot::Pending;
            self.active_draft_id = None;
            self.recipient_name_draft.clear();
            self.recipient_country_draft.clear();
            self.recipient_iban_draft.clear();
            self.eur_amount_draft.clear();
            self.memo_draft.clear();
            self.daily_cap_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn select_environment(&mut self, env: MoneriumEnvironment) {
        if self.environment != env {
            self.cancel_in_flight();
            self.environment = env;
            self.snapshot = None;
            self.orders = OrderSnapshot::Pending;
            self.loopback_poll_gen = None;
            self.pending_oauth_start = None;
            self.pending_siwe = None;
            self.open_order(None);
            self.active_draft_id = None;
            self.client_id_draft.clear();
            self.daily_cap_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn select_chain(&mut self, chain: MoneriumChain) {
        if self.chain != chain {
            self.chain = chain;
            self.pending_siwe = None;
            self.invalidate_staged_review();
        }
    }

    pub(super) fn select_account_kind(&mut self, kind: MoneriumAccountKind) {
        if self.account_kind != kind {
            self.account_kind = kind;
            self.invalidate_staged_review();
        }
    }

    pub(super) fn select_recipient_kind(&mut self, kind: MoneriumRecipientKind) {
        if self.recipient_kind != kind {
            self.recipient_kind = kind;
            self.invalidate_staged_review();
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: MoneriumServiceSnapshot) {
        if snap.environment != self.environment {
            return;
        }
        if let Some(prepared) = &self.prepared_order
            && (!snap.journal.intents.contains(prepared)
                || !approval_current(prepared, snap.policy_epoch))
        {
            self.open_order(Some(prepared.intent_id.clone()));
        }
        if let Some(id) = &self.open_intent_id
            && !snap
                .journal
                .intents
                .iter()
                .any(|i| i.intent_id == *id && i.is_unresolved())
        {
            self.open_intent_id = None;
        }
        if self.client_id_draft.trim().is_empty()
            && let Some(cid) = snap.configured_client_id.as_deref()
        {
            self.client_id_draft = cid.to_owned();
            self.pending_sync_inputs = true;
        }
        if self.source_addr_draft.trim().is_empty()
            && let Some(addr) = snap.active_wallet_address.as_deref()
        {
            self.source_addr_draft = addr.to_owned();
            self.pending_sync_inputs = true;
        }
        if self.daily_cap_draft.trim().is_empty() {
            let cents = snap.daily_spend.limit_cents;
            self.daily_cap_draft = format!("{}.{:02}", cents / 100, cents % 100);
            self.pending_sync_inputs = true;
        }
        if snap.session.connected {
            self.pending_oauth_start = None;
            self.loopback_poll_gen = None;
            wipe_secret_string(&mut self.oauth_code_draft);
            wipe_secret_string(&mut self.oauth_state_draft);
            self.pending_sync_inputs = true;
        }
        self.snapshot = Some(snap);
        self.orders = OrderSnapshot::Current;
    }

    pub(super) fn load_draft_into_form(&mut self, draft: &MoneriumOrderDraft) {
        self.chain = draft.chain;
        self.account_kind = draft.account_kind;
        self.recipient_kind = draft.recipient_kind;
        self.source_addr_draft = draft.source_address.clone();
        self.recipient_name_draft = draft.recipient_name.clone();
        self.recipient_country_draft = draft.recipient_country.clone().unwrap_or_default();
        self.recipient_iban_draft = draft.recipient_iban.clone();
        self.eur_amount_draft = format!(
            "{}.{:02}",
            draft.amount_cents / 100,
            draft.amount_cents % 100
        );
        self.memo_draft = draft.memo.clone().unwrap_or_default();
        self.active_draft_id = Some(draft.draft_id.clone());
        self.open_order(None);
    }

    fn review_acks_satisfied(&self, epoch: u64) -> bool {
        let Some(ref prep) = self.prepared_order else {
            return false;
        };
        let p = &prep.preview;
        self.orders == OrderSnapshot::Current
            && approval_current(prep, epoch)
            && self.review_verified_ack
            && (!p.requires_risk_ack || self.review_risk_ack)
            && (!p.requires_production_opt_in || self.review_prod_ack)
    }

    fn create_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        wid: String,
        weak_win: WeakEntity<WorkspaceWindow>,
    ) -> Vec<Subscription> {
        let mut mk = |ph: &'static str, val: &str, limit, masked| {
            cx.new(|cx| {
                let mut st = cloak_ui_kit::capped_input(window, cx, ph, limit).masked(masked);
                if !val.is_empty() {
                    st.set_value(val.to_owned(), window, cx);
                }
                st
            })
        };
        let inputs = MoneriumInputs {
            client_id: mk(
                "Monerium OAuth Client ID (per environment)…",
                &self.client_id_draft,
                128,
                false,
            ),
            email: mk("Optional pre-fill email…", &self.email_draft, 160, false),
            oauth_code: mk(
                "Fallback OAuth code (auto-filled by cloak:// callback)…",
                &self.oauth_code_draft,
                512,
                true,
            ),
            oauth_state: mk("Fallback OAuth state…", &self.oauth_state_draft, 128, true),
            source_addr: mk(
                "Source EVM or Safe address (0x…)",
                &self.source_addr_draft,
                64,
                false,
            ),
            recipient_name: mk(
                "Company name or First Last…",
                &self.recipient_name_draft,
                140,
                false,
            ),
            recipient_country: mk(
                "ISO country (e.g. DE; default IBAN)…",
                &self.recipient_country_draft,
                4,
                false,
            ),
            recipient_iban: mk(
                "Recipient SEPA IBAN (e.g. DE89 3704 0044 0532 0130 00)…",
                &self.recipient_iban_draft,
                48,
                false,
            ),
            eur_amount: mk(
                "EUR amount (e.g. 125.50)…",
                &self.eur_amount_draft,
                32,
                false,
            ),
            memo: mk(
                "SEPA reference / invoice memo (optional)…",
                &self.memo_draft,
                140,
                false,
            ),
            daily_cap: mk(
                "Daily EUR cap (e.g. 5000.00)…",
                &self.daily_cap_draft,
                24,
                false,
            ),
            siwe_sig: mk(
                "External / Safe 0x signature (optional if Cloak Wallet open)…",
                &self.siwe_sig_draft,
                1_024,
                true,
            ),
            order_sig: mk(
                "External / Safe 0x signature (optional if Cloak Wallet open)…",
                &self.order_sig_draft,
                1_024,
                true,
            ),
        };
        let mut sub = |ent: &Entity<InputState>, f: fn(&mut MoneriumUiState, String)| {
            let (w, weak) = (wid.clone(), weak_win.clone());
            cx.subscribe(ent, move |st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    update_window_state(cx, &w, |s| f(&mut s.monerium, v));
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            })
        };
        fn set_secret(dst: &mut String, mut val: String, cap: usize) {
            wipe_secret_string(dst);
            *dst = val.chars().take(cap).collect();
            wipe_secret_string(&mut val);
        }
        let subs = vec![
            sub(&inputs.client_id, |m, v| m.client_id_draft = v),
            sub(&inputs.email, |m, v| m.email_draft = v),
            sub(&inputs.oauth_code, |m, v| {
                set_secret(&mut m.oauth_code_draft, v, 512)
            }),
            sub(&inputs.oauth_state, |m, v| {
                set_secret(&mut m.oauth_state_draft, v, 128)
            }),
            sub(&inputs.source_addr, |m, v| {
                if m.source_addr_draft != v {
                    m.source_addr_draft = v;
                    m.pending_siwe = None;
                    m.invalidate_staged_review();
                }
            }),
            sub(&inputs.recipient_name, |m, v| {
                if m.recipient_name_draft != v {
                    m.recipient_name_draft = v;
                    m.invalidate_staged_review();
                }
            }),
            sub(&inputs.recipient_country, |m, v| {
                if m.recipient_country_draft != v {
                    m.recipient_country_draft = v;
                    m.invalidate_staged_review();
                }
            }),
            sub(&inputs.recipient_iban, |m, v| {
                if m.recipient_iban_draft != v {
                    m.recipient_iban_draft = v;
                    m.invalidate_staged_review();
                }
            }),
            sub(&inputs.eur_amount, |m, v| {
                if m.eur_amount_draft != v {
                    m.eur_amount_draft = v;
                    m.invalidate_staged_review();
                }
            }),
            sub(&inputs.memo, |m, v| {
                if m.memo_draft != v {
                    m.memo_draft = v;
                    m.invalidate_staged_review();
                }
            }),
            sub(&inputs.daily_cap, |m, v| m.daily_cap_draft = v),
            sub(&inputs.siwe_sig, |m, v| {
                set_secret(&mut m.siwe_sig_draft, v, 1_024)
            }),
            sub(&inputs.order_sig, |m, v| {
                set_secret(&mut m.order_sig_draft, v, 1_024)
            }),
        ];
        self.inputs = Some(inputs);
        subs
    }
}

pub(super) fn ensure_monerium_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    ensure_window_eviction(window_id, window, cx);
    let weak = cx.weak_entity();
    cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
        let st = reg.0.entry_mut(window_id);
        if st.monerium.source_addr_draft.trim().is_empty()
            && let Some(addr) = st.runtime.public_address.clone()
        {
            st.monerium.source_addr_draft = addr;
        }
        if st.monerium.inputs.is_none() {
            let subs = st
                .monerium
                .create_inputs(window, cx, window_id.to_owned(), weak);
            reg.0.extend_subscriptions(window_id, subs);
        }
    });
}

pub(super) fn sync_monerium_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    let pairs = with_window_state(cx, window_id, |s| {
        s.monerium.pending_sync_inputs = false;
        let i = s.monerium.inputs.as_ref()?;
        Some(
            [
                (&i.client_id, &s.monerium.client_id_draft),
                (&i.email, &s.monerium.email_draft),
                (&i.oauth_code, &s.monerium.oauth_code_draft),
                (&i.oauth_state, &s.monerium.oauth_state_draft),
                (&i.source_addr, &s.monerium.source_addr_draft),
                (&i.recipient_name, &s.monerium.recipient_name_draft),
                (&i.recipient_country, &s.monerium.recipient_country_draft),
                (&i.recipient_iban, &s.monerium.recipient_iban_draft),
                (&i.eur_amount, &s.monerium.eur_amount_draft),
                (&i.memo, &s.monerium.memo_draft),
                (&i.daily_cap, &s.monerium.daily_cap_draft),
                (&i.siwe_sig, &s.monerium.siwe_sig_draft),
                (&i.order_sig, &s.monerium.order_sig_draft),
            ]
            .map(|(inp, val)| (inp.clone(), val.to_owned())),
        )
    });
    for (inp, val) in pairs.into_iter().flatten() {
        if inp.read(cx).value().as_str() != val {
            inp.update(cx, |i, cx| i.set_value(val, window, cx));
        }
    }
}

fn inp_field(id: &'static str, min_w: f32, state: &Entity<InputState>) -> Div {
    div()
        .flex_1()
        .min_w(px(min_w))
        .child(Input::new(state).id(id))
}

fn copy_btn(
    id: impl Into<SharedString>,
    text: String,
    cx: &Context<WorkspaceWindow>,
) -> AnyElement {
    let label = id.into();
    act_btn(
        label,
        "Copy",
        Btn::Ghost,
        cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            this.pf_update(cx, |s| s.set_status("Copied Monerium detail to clipboard."));
        }),
    )
    .into_any_element()
}

fn finish_monerium_op(s: &mut PrivateFundsUiState, seq: u64, ui_gen: u64, live_ok: bool) -> bool {
    s.monerium.busy_gen.take_if(|id| *id == seq).is_some() && live_ok && s.ui_generation == ui_gen
}

fn monerium_use_tor(s: &PrivateFundsUiState) -> bool {
    s.monerium.snapshot.as_ref().is_none_or(|sn| sn.use_tor)
}

fn monerium_active_wallet_matches(m: &MoneriumUiState) -> bool {
    let Some(active) = m
        .snapshot
        .as_ref()
        .and_then(|s| s.active_wallet_address.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let draft = m.source_addr_draft.trim();
    draft.is_empty() || draft.eq_ignore_ascii_case(active)
}

fn monerium_portal_url(env: MoneriumEnvironment) -> &'static str {
    if env.is_production() {
        "https://monerium.app"
    } else {
        "https://monerium.dev"
    }
}

impl WorkspaceWindow {
    /// Routes `cloak://oauth/monerium/callback` directly onto the Monerium rail and completes
    /// PKCE exchange with generation-token gating when a pending session is active and Tor is live.
    pub(crate) fn handle_monerium_oauth_deep_link(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wid = self.window_id.clone();
        let already_on_monerium =
            with_window_state(cx, &wid, |s| s.active_rail == PrivateFundsRailId::Monerium);
        if !already_on_monerium {
            self.apply_private_funds_sub_route(Some("monerium-sepa"), None, window, cx);
        }
        let env = with_window_state(cx, &wid, |s| s.monerium.environment);
        if let Ok(snap) = self.service.monerium_snapshot(env) {
            let can_auto = !self.is_any_break_ui_active(cx)
                && snap.has_pending_oauth_callback
                && snap.session.has_pending_oauth
                && snap.egress.allowed;
            self.pf_update(cx, |s| {
                s.monerium.apply_snapshot(snap);
                if !can_auto {
                    s.set_status(
                        "Monerium OAuth callback verified — unlock All modes and click Complete Sign-In.",
                    );
                }
            });
            if can_auto {
                self.monerium_complete_oauth_action(cx);
            }
        }
    }

    fn monerium_refresh_snapshot(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let Some((env, ui_gen, seq)) = with_window_state(cx, &self.window_id, |s| {
            if s.active_rail != PrivateFundsRailId::Monerium || s.monerium.busy_gen.is_some() {
                return None;
            }
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            s.monerium.orders = OrderSnapshot::Unavailable;
            Some((s.monerium.environment, s.ui_generation, seq))
        }) else {
            return;
        };
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, false),
            move |svc| svc.monerium_snapshot(env),
            move |this, res, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, live_ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => s.monerium.apply_snapshot(snap),
                        Err(e) => {
                            s.monerium.invalidate_staged_review();
                            s.set_error(format!("Could not load saved orders. {e}"));
                        }
                    }
                });
            },
        );
    }

    fn monerium_save_client_id_action(&self, cx: &mut Context<Self>) {
        let (env, raw) = with_window_state(cx, &self.window_id, |s| {
            (s.monerium.environment, s.monerium.client_id_draft.clone())
        });
        let val = (!raw.trim().is_empty()).then_some(raw.as_str());
        match self.service.monerium_save_client_id(env, val) {
            Ok(snap) => {
                self.pf_update(cx, |s| {
                    s.monerium.apply_snapshot(snap);
                    s.set_status(format!(
                        "Saved Monerium {} OAuth Client ID.",
                        env.display_name()
                    ));
                });
                self.refresh_private_rails_runtime_status_quiet(cx);
            }
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn refresh_private_rails_runtime_status_quiet(&self, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |this, cx| this.refresh_private_rails_runtime_status(cx));
        });
    }

    fn monerium_set_use_tor_action(&self, enabled: bool, cx: &mut Context<Self>) {
        let env = with_window_state(cx, &self.window_id, |s| s.monerium.environment);
        match self.service.monerium_set_use_tor(env, enabled) {
            Ok(snap) => {
                self.pf_update(cx, |s| {
                    s.monerium.apply_snapshot(snap);
                    s.set_status(if enabled {
                        "Monerium routing set to Private Funds Tor."
                    } else {
                        "Monerium set to Direct HTTPS (shielded pools still require Tor)."
                    });
                });
                self.refresh_private_rails_runtime_status_quiet(cx);
            }
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_schedule_loopback_poll(&self, cx: &mut Context<Self>) {
        let (ui_gen, poll_seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.monerium.loopback_poll_gen = Some(seq);
            (s.ui_generation, seq)
        });
        let wid = self.window_id.clone();
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = weak.update(cx, |this, cx| {
                let keep = with_window_state(cx, &wid, |s| {
                    let ok = s.active_rail == PrivateFundsRailId::Monerium
                        && s.ui_generation == ui_gen
                        && s.monerium.loopback_poll_gen == Some(poll_seq);
                    if ok {
                        s.monerium.loopback_poll_gen = None;
                    }
                    ok
                });
                if keep {
                    this.monerium_refresh_snapshot(cx);
                }
            });
        })
        .detach();
    }

    fn monerium_start_oauth_action(&self, cx: &mut Context<Self>) {
        let (env, cid, email, use_loopback) = with_window_state(cx, &self.window_id, |s| {
            (
                s.monerium.environment,
                s.monerium.client_id_draft.trim().to_owned(),
                s.monerium.email_draft.trim().to_owned(),
                s.monerium.use_loopback_oauth,
            )
        });
        let cid_opt = (!cid.is_empty()).then_some(cid.as_str());
        let email_opt = (!email.is_empty()).then_some(email.as_str());
        match self
            .service
            .monerium_start_oauth_with_redirect(env, cid_opt, email_opt, use_loopback)
        {
            Ok(started) => {
                let auth_url = started.auth_url.clone();
                let redir = started.redirect_uri.clone();
                let opened = auth_url.starts_with("https://") && !self.is_any_break_ui_active(cx);
                if opened {
                    cx.open_url(&auth_url);
                }
                self.pf_update(cx, |s| {
                    s.monerium.pending_oauth_start = Some(started);
                    s.set_status(if opened {
                        format!(
                            "Opened Monerium sign-in in your browser ({redir}). \
                             Finish sign-in to return automatically to Cloak."
                        )
                    } else {
                        format!(
                            "Monerium PKCE S256 ready ({redir}). \
                             Open the sign-in link in your browser, then return to Cloak."
                        )
                    });
                });
                self.monerium_refresh_snapshot(cx);
                if use_loopback {
                    self.monerium_schedule_loopback_poll(cx);
                }
            }
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_complete_oauth_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || (use_tor && !live.tor_available)
        {
            return self.pf_update(cx, |s| {
                s.set_error(if use_tor {
                    "Monerium OAuth completion requires unlocked All modes with Private Funds Tor."
                } else {
                    "Monerium OAuth completion requires unlocked All modes."
                });
            });
        }
        let (env, manual, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            let code = s.monerium.oauth_code_draft.trim().to_owned();
            let state = s.monerium.oauth_state_draft.trim().to_owned();
            let manual = (!code.is_empty() && !state.is_empty()).then_some((code, state));
            (s.monerium.environment, manual, s.ui_generation, seq)
        });
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (sgen, epoch, use_tor),
            move |svc| svc.monerium_complete_oauth_callback(env, sgen, epoch, manual),
            move |this, res, live_ok, cx| {
                let connected = with_window_state(cx, &this.window_id, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, live_ok) {
                        return false;
                    }
                    match res {
                        Ok(snap) => {
                            let ok = snap.session.connected;
                            let route = if snap.use_tor {
                                "Private Funds Tor"
                            } else {
                                "Direct HTTPS"
                            };
                            s.monerium.apply_snapshot(snap);
                            s.set_status(format!(
                                "Connected to Monerium {} over {route}.",
                                env.display_name()
                            ));
                            ok
                        }
                        Err(e) => {
                            if let Some(sn) = s.monerium.snapshot.as_mut() {
                                sn.has_pending_oauth_callback = false;
                            }
                            s.set_error(e.to_string());
                            false
                        }
                    }
                });
                if connected {
                    this.refresh_private_rails_runtime_status_quiet(cx);
                    this.monerium_sync_action(None, cx);
                }
                cx.notify();
            },
        );
    }

    fn monerium_sync_action(&self, order: Option<String>, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || (use_tor && !live.tor_available)
        {
            return self.pf_update(cx, |s| {
                s.set_error(if use_tor {
                    "Start Private Funds Tor in All modes to sync Monerium."
                } else {
                    "Switch to All modes and unlock Cloak to sync Monerium."
                });
            });
        }
        let Some((env, addr, ui_gen, seq)) = with_window_state(cx, &self.window_id, |s| {
            let m = &s.monerium;
            if m.busy_gen.is_some() {
                return None;
            }
            let addr = if let Some(id) = &order {
                let journal = &m.snapshot.as_ref()?.journal;
                journal
                    .intents
                    .iter()
                    .find(|i| {
                        Some(id) == m.open_intent_id.as_ref()
                            && &i.intent_id == id
                            && journal.can_check_status(i)
                    })?
                    .source_address
                    .clone()
            } else {
                m.source_addr_draft.trim().to_owned()
            };
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            let opt = (!addr.is_empty()).then_some(addr);
            Some((s.monerium.environment, opt, s.ui_generation, seq))
        }) else {
            return;
        };
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (sgen, epoch, use_tor),
            move |svc| svc.monerium_sync(env, addr.as_deref(), sgen, epoch),
            move |this, res, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, live_ok)
                        || order.is_some() && s.monerium.open_intent_id != order
                    {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            if let Some(id) = &order {
                                match snap.journal.intents.iter().find(|i| &i.intent_id == id) {
                                    Some(i) if !i.is_unresolved() => s.set_status(format!(
                                        "SEPA order · {}",
                                        i.phase.display_label()
                                    )),
                                    _ => s.set_status(
                                        "Status checked. The order still needs review.",
                                    ),
                                }
                            } else {
                                let count = snap.journal.ibans.len();
                                let route = if snap.use_tor { "Tor" } else { "Direct HTTPS" };
                                s.set_status(format!(
                                    "Synced Monerium {} via {route} ({count} IBAN(s)).",
                                    env.display_name()
                                ));
                            }
                            s.monerium.apply_snapshot(snap);
                        }
                        Err(e) if order.is_some() => {
                            s.set_error(format!("Status check failed. The order remains open. {e}"))
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                this.refresh_private_rails_runtime_status_quiet(cx);
            },
        );
    }

    fn monerium_disconnect_action(&self, cx: &mut Context<Self>) {
        let env = with_window_state(cx, &self.window_id, |s| s.monerium.environment);
        match self.service.monerium_disconnect(env) {
            Ok(snap) => {
                self.pf_update(cx, |s| {
                    s.monerium.teardown(false);
                    s.monerium.apply_snapshot(snap);
                    s.set_status(format!(
                        "Disconnected Monerium {} and cleared sealed OAuth session.",
                        env.display_name()
                    ));
                });
                self.refresh_private_rails_runtime_status_quiet(cx);
            }
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_unlock_production_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || (use_tor && !live.tor_available)
        {
            return self.pf_update(cx, |s| {
                s.set_error(if use_tor {
                    "Unlocking Monerium Production requires All modes and Private Funds Tor."
                } else {
                    "Unlocking Monerium Production requires unlocked All modes."
                });
            });
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            (s.ui_generation, seq)
        });
        let fence = (live.service_generation, live.policy_epoch, use_tor);
        let wid = self.window_id.clone();
        spawn_owner_presence_op(
            cx,
            &self.service,
            "Confirm owner identity to unlock Monerium Production (live EUR mainnet).".into(),
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                with_window_state(cx, &wid, |s| {
                    let keep = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq);
                    if !keep {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    keep
                })
            },
            |svc, pres| svc.monerium_unlock_production(&pres),
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.monerium.apply_snapshot(snap);
                            s.set_status(
                                "Unlocked Monerium Production for this session (locks automatically on leave/offline/lock).",
                            );
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn monerium_build_siwe_action(&self, cx: &mut Context<Self>) {
        let (env, chain, addr) = with_window_state(cx, &self.window_id, |s| {
            (
                s.monerium.environment,
                s.monerium.chain,
                s.monerium.source_addr_draft.trim().to_owned(),
            )
        });
        match self
            .service
            .monerium_build_siwe_challenge(env, chain, &addr)
        {
            Ok(ch) => self.pf_update(cx, |s| {
                s.monerium.pending_siwe = Some(ch);
                s.set_status(
                    "Prepared EIP-4361 SIWE & Monerium ownership proof. \
                     Sign in your hardware wallet or Safe and paste the 0x signature below.",
                );
            }),
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_link_address_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (env, chain, kind, addr, sig, profile_id, ui_gen, seq) =
            with_window_state(cx, &self.window_id, |s| {
                let seq = s.next_async_seq();
                let pid = s
                    .monerium
                    .snapshot
                    .as_ref()
                    .and_then(|sn| sn.session.default_profile.clone())
                    .unwrap_or_default();
                (
                    s.monerium.environment,
                    s.monerium.chain,
                    s.monerium.account_kind,
                    s.monerium.source_addr_draft.trim().to_owned(),
                    s.monerium.siwe_sig_draft.trim().to_owned(),
                    pid,
                    s.ui_generation,
                    seq,
                )
            });
        if profile_id.is_empty() || addr.is_empty() || sig.is_empty() {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Sync your profile, enter a 0x address, and paste the signed 0x ownership signature first.",
                );
            });
        }
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, use_tor);
        let wid = self.window_id.clone();
        let prompt = format!(
            "Confirm owner identity to link {} to Monerium {} ({}).",
            middle_truncate(&addr, 14),
            env.display_name(),
            chain.display_name()
        );
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                with_window_state(cx, &wid, |s| {
                    let keep = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq);
                    if !keep {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    keep
                })
            },
            move |svc, pres| {
                svc.monerium_link_address(env, (&profile_id, &addr, chain, kind), &sig, &pres)
            },
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.monerium.pending_siwe = None;
                            wipe_secret_string(&mut s.monerium.siwe_sig_draft);
                            s.monerium.pending_sync_inputs = true;
                            s.monerium.apply_snapshot(snap);
                            s.set_status("Linked self-custody wallet to Monerium.");
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn monerium_sign_and_link_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (env, chain, addr, profile_id, use_tor, ui_gen, seq) =
            with_window_state(cx, &self.window_id, |s| {
                let seq = s.next_async_seq();
                let pid = s
                    .monerium
                    .snapshot
                    .as_ref()
                    .and_then(|sn| sn.session.default_profile.clone())
                    .unwrap_or_default();
                let target_addr = if !s.monerium.source_addr_draft.trim().is_empty() {
                    s.monerium.source_addr_draft.trim().to_owned()
                } else {
                    s.monerium
                        .snapshot
                        .as_ref()
                        .and_then(|sn| sn.active_wallet_address.clone())
                        .unwrap_or_default()
                };
                (
                    s.monerium.environment,
                    s.monerium.chain,
                    target_addr,
                    pid,
                    monerium_use_tor(s),
                    s.ui_generation,
                    seq,
                )
            });
        if profile_id.is_empty() || addr.is_empty() {
            return self.pf_update(cx, |s| {
                s.set_error("Sync your Monerium profile and open your Cloak EVM wallet first.");
            });
        }
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, use_tor);
        let wid = self.window_id.clone();
        let prompt = format!(
            "Sign Monerium ownership proof with Cloak Wallet ({}) and link to {} ({}).",
            middle_truncate(&addr, 14),
            env.display_name(),
            chain.display_name()
        );
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                with_window_state(cx, &wid, |s| {
                    let keep = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq);
                    if !keep {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    keep
                })
            },
            move |svc, pres| {
                svc.monerium_sign_and_link_address(env, &profile_id, &addr, chain, &pres)
            },
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.monerium.pending_siwe = None;
                            s.monerium.apply_snapshot(snap);
                            s.set_status(
                                "Signed ownership proof with Cloak Wallet and linked address.",
                            );
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                t.refresh_private_rails_runtime_status_quiet(cx);
            },
        );
    }

    fn monerium_move_iban_action(&self, iban: String, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (env, chain, addr, use_tor, ui_gen, seq) =
            with_window_state(cx, &self.window_id, |s| {
                let seq = s.next_async_seq();
                (
                    s.monerium.environment,
                    s.monerium.chain,
                    s.monerium.source_addr_draft.trim().to_owned(),
                    monerium_use_tor(s),
                    s.ui_generation,
                    seq,
                )
            });
        if addr.is_empty() {
            return self.pf_update(cx, |s| {
                s.set_error("Enter a linked 0x address before moving your IBAN.");
            });
        }
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, use_tor);
        let wid = self.window_id.clone();
        let prompt = format!(
            "Move Monerium {} IBAN {} to {} on {}.",
            env.display_name(),
            format_iban_display(&iban),
            middle_truncate(&addr, 14),
            chain.display_name()
        );
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                with_window_state(cx, &wid, |s| {
                    let keep = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq);
                    if !keep {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    keep
                })
            },
            move |svc, pres| svc.monerium_move_iban(env, &iban, &addr, chain, &pres),
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.monerium.apply_snapshot(snap);
                            s.set_status(format!(
                                "Moved dedicated SEPA IBAN to {}.",
                                chain.display_name()
                            ));
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                t.refresh_private_rails_runtime_status_quiet(cx);
            },
        );
    }

    fn monerium_update_daily_cap_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (env, raw, current_cents, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let cur = s
                .monerium
                .snapshot
                .as_ref()
                .map(|sn| sn.daily_spend.limit_cents)
                .unwrap_or(0);
            let seq = s.next_async_seq();
            (
                s.monerium.environment,
                s.monerium.daily_cap_draft.trim().to_owned(),
                cur,
                s.ui_generation,
                seq,
            )
        });
        let new_cents = match parse_eur_to_cents(&raw) {
            Ok(c) => c,
            Err(e) => return self.pf_update(cx, |s| s.set_error(e.to_string())),
        };
        if new_cents <= current_cents {
            match self
                .service
                .monerium_update_daily_limit(env, new_cents, None)
            {
                Ok(snap) => self.pf_update(cx, |s| {
                    s.monerium.apply_snapshot(snap);
                    s.set_status(format!(
                        "Updated Monerium {} daily EUR cap to {}.",
                        env.display_name(),
                        format_eur_cents(new_cents)
                    ));
                }),
                Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
            }
            return;
        }
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, false);
        let wid = self.window_id.clone();
        let prompt = format!(
            "Raise Monerium {} daily EUR cap from {} to {}.",
            env.display_name(),
            format_eur_cents(current_cents),
            format_eur_cents(new_cents)
        );
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                with_window_state(cx, &wid, |s| {
                    let keep = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq);
                    if !keep {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    keep
                })
            },
            move |svc, pres| svc.monerium_update_daily_limit(env, new_cents, Some(&pres)),
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.monerium.apply_snapshot(snap);
                            s.set_status(format!(
                                "Raised Monerium {} daily EUR cap to {}.",
                                env.display_name(),
                                format_eur_cents(new_cents)
                            ));
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn monerium_provision_iban_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (env, chain, addr, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            (
                s.monerium.environment,
                s.monerium.chain,
                s.monerium.source_addr_draft.trim().to_owned(),
                s.ui_generation,
                seq,
            )
        });
        if addr.is_empty() {
            return self.pf_update(cx, |s| {
                s.set_error("Enter a linked 0x address before requesting a dedicated SEPA IBAN.");
            });
        }
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, use_tor);
        let wid = self.window_id.clone();
        let prompt = format!(
            "Confirm owner identity to provision a Monerium {} SEPA IBAN on {}.",
            env.display_name(),
            chain.display_name()
        );
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                with_window_state(cx, &wid, |s| {
                    let keep = now_opt.is_some()
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq);
                    if !keep {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    keep
                })
            },
            move |svc, pres| svc.monerium_provision_iban(env, &addr, chain, &pres),
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.monerium.apply_snapshot(snap);
                            s.set_status("Requested dedicated SEPA Instant IBAN.");
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn monerium_prepare_order_action(&self, cx: &mut Context<Self>) {
        let req = with_window_state(cx, &self.window_id, |s| {
            let m = &s.monerium;
            let memo = m.memo_draft.trim();
            let country = m.recipient_country_draft.trim();
            MoneriumPrepareOrderParams {
                environment: m.environment,
                chain: m.chain,
                account_kind: m.account_kind,
                source_address: m.source_addr_draft.trim().to_owned(),
                recipient_name: m.recipient_name_draft.trim().to_owned(),
                recipient_kind: m.recipient_kind,
                recipient_country: (!country.is_empty()).then(|| country.to_owned()),
                recipient_iban: m.recipient_iban_draft.trim().to_owned(),
                amount_eur: m.eur_amount_draft.trim().to_owned(),
                memo: (!memo.is_empty()).then(|| memo.to_owned()),
                source_draft_id: m.active_draft_id.clone(),
            }
        });
        let epoch = self.session.read(cx).policy_epoch;
        match self.service.monerium_prepare_redeem_order(&req) {
            Ok(prepared) => self.pf_update(cx, |s| {
                s.monerium.start_review(prepared.intent, epoch);
                if s.monerium.prepared_order.is_some() {
                    s.set_status(
                        "ERC-7730 clear-sign preview staged. Verify every field, then confirm \
                         with Cloak Wallet or paste an external / Safe signature.",
                    );
                } else {
                    s.set_status("Review the existing order before continuing.");
                }
            }),
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
        self.monerium_refresh_snapshot(cx);
    }

    fn monerium_cancel_prepared_action(
        &self,
        env: MoneriumEnvironment,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        let current = with_window_state(cx, &self.window_id, |s| {
            let m = &s.monerium;
            m.environment == env && m.open_intent_id.as_deref() == Some(id) && m.busy_gen.is_none()
        });
        if !current {
            return;
        }
        match self.service.monerium_cancel_prepared_order(env, id) {
            Ok(snap) => self.pf_update(cx, |s| {
                let pending = snap
                    .journal
                    .intents
                    .iter()
                    .any(|i| i.intent_id == id && i.is_unresolved());
                s.monerium.apply_snapshot(snap);
                if pending {
                    s.set_status("Review the order and its daily allowance.");
                } else {
                    s.set_status("Cancelled the prepared order.");
                }
            }),
            Err(e) => {
                self.pf_update(cx, |s| s.set_error(e.to_string()));
                self.monerium_refresh_snapshot(cx);
            }
        }
    }

    fn monerium_sign_and_execute_order_action(&self, displayed_id: &str, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || (use_tor && !live.tor_available)
        {
            return self.pf_update(cx, |s| {
                s.set_error(if use_tor {
                    "SEPA order submission requires unlocked All modes with Private Funds Tor."
                } else {
                    "SEPA order submission requires unlocked All modes."
                });
            });
        }
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        let prep = with_window_state(cx, &self.window_id, |s| {
            let m = &mut s.monerium;
            if m.busy_gen.is_some() || !m.review_acks_satisfied(epoch) {
                return None;
            }
            let order = m.prepared_order.clone()?;
            if order.intent_id != displayed_id {
                return None;
            }
            let risk_ack = m.review_risk_ack || !order.preview.requires_risk_ack;
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            Some((order, risk_ack, s.ui_generation, seq))
        });
        let Some((prepared, risk_ack, ui_gen, seq)) = prep else {
            return self.pf_update(cx, |s| {
                s.set_error("Tick all required ERC-7730 review checkboxes first.");
            });
        };
        let env = prepared.environment;
        let intent_id = prepared.intent_id.clone();
        let fence = (sgen, epoch, use_tor);
        let prompt = format!(
            "Sign with Cloak Wallet and send Monerium {} SEPA wire {} to {}.",
            env.display_name(),
            prepared.preview.amount_eur_formatted,
            prepared.preview.recipient_iban_display,
        );
        let wid = self.window_id.clone();
        cx.notify();
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |t, now_opt, cx| {
                let Some(now) = now_opt else {
                    t.pf_update(cx, |s| {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    });
                    return false;
                };
                with_window_state(cx, &wid, |s| {
                    let ok = session_fence_matches(now, sgen, epoch, use_tor)
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq)
                        && s.monerium.review_acks_satisfied(epoch)
                        && s.monerium
                            .prepared_order
                            .as_ref()
                            .is_some_and(|p| p.intent_id == intent_id);
                    if !ok {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    ok
                })
            },
            move |svc: DesktopService, pres| {
                svc.monerium_sign_and_execute_redeem_order(
                    env,
                    &prepared.intent_id,
                    risk_ack,
                    sgen,
                    epoch,
                    &pres,
                )
            },
            move |t, res, ok, cx| {
                let current = with_window_state(cx, &t.window_id, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return false;
                    }
                    match res {
                        Ok(done) => {
                            if s.monerium.active_draft_id == done.intent.source_draft_id {
                                s.monerium.active_draft_id = None;
                            }
                            s.set_status(format!(
                                "Monerium SEPA order · {}",
                                done.intent.phase.display_label()
                            ));
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                    true
                });
                if current {
                    t.monerium_refresh_snapshot(cx);
                    t.refresh_private_rails_runtime_status_quiet(cx);
                    cx.notify();
                }
            },
        );
    }

    fn monerium_execute_order_action(&self, displayed_id: &str, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let use_tor = with_window_state(cx, &self.window_id, |s| monerium_use_tor(s));
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || (use_tor && !live.tor_available)
        {
            return self.pf_update(cx, |s| {
                s.set_error(if use_tor {
                    "SEPA order submission requires unlocked All modes with Private Funds Tor."
                } else {
                    "SEPA order submission requires unlocked All modes."
                });
            });
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let m = &mut s.monerium;
            if m.busy_gen.is_some() || !m.review_acks_satisfied(live.policy_epoch) {
                return None;
            }
            let order = m
                .prepared_order
                .as_ref()
                .filter(|p| p.intent_id == displayed_id)?
                .clone();
            let sig = m.order_sig_draft.trim().to_owned();
            if sig.is_empty() {
                return None;
            }
            let risk_ack = m.review_risk_ack || !order.preview.requires_risk_ack;
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            Some((order, sig, risk_ack, s.ui_generation, seq))
        });
        let Some((prepared, sig, risk_ack, ui_gen, seq)) = prep else {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Review this order again and confirm each required field before signing.",
                );
            });
        };
        let env = prepared.environment;
        let intent_id = prepared.intent_id.clone();
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        let fence = (sgen, epoch, use_tor);
        let prompt = format!(
            "Approve Monerium {} SEPA wire {} to {}.",
            env.display_name(),
            prepared.preview.amount_eur_formatted,
            prepared.preview.recipient_iban_display,
        );
        let wid = self.window_id.clone();
        cx.notify();
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_monerium_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |t, now_opt, cx| {
                let Some(now) = now_opt else {
                    t.pf_update(cx, |s| {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    });
                    return false;
                };
                let approved = with_window_state(cx, &wid, |s| {
                    let ok = session_fence_matches(now, sgen, epoch, use_tor)
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq)
                        && s.monerium.review_acks_satisfied(epoch)
                        && s.monerium
                            .prepared_order
                            .as_ref()
                            .is_some_and(|p| p.intent_id == intent_id);
                    if ok {
                        // From handoff onward only the journal can say whether the order was sent.
                        s.monerium.open_order(Some(intent_id));
                        s.monerium.orders = OrderSnapshot::Pending;
                        s.set_status("Waiting for Monerium to confirm the order.");
                    } else {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    ok
                });
                cx.notify();
                approved
            },
            move |svc: DesktopService, pres| {
                svc.monerium_execute_redeem_order(
                    &MoneriumExecuteOrderParams {
                        environment: env,
                        intent_id: prepared.intent_id,
                        signature_hex: sig,
                        risk_acknowledged: risk_ack,
                        expected_service_generation: sgen,
                        expected_policy_epoch: epoch,
                    },
                    &pres,
                )
            },
            move |t, res, ok, cx| {
                let current = with_window_state(cx, &t.window_id, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return false;
                    }
                    match res {
                        Ok(done) => {
                            if s.monerium.active_draft_id == done.intent.source_draft_id {
                                s.monerium.active_draft_id = None;
                            }
                            s.set_status(format!(
                                "Monerium SEPA order · {}",
                                done.intent.phase.display_label()
                            ));
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                    true
                });
                if current {
                    t.monerium_refresh_snapshot(cx);
                    t.refresh_private_rails_runtime_status_quiet(cx);
                }
                cx.notify();
            },
        );
    }

    fn monerium_dismiss_draft_action(&self, draft_id: String, cx: &mut Context<Self>) {
        let env = with_window_state(cx, &self.window_id, |s| s.monerium.environment);
        match self.service.monerium_dismiss_draft(env, &draft_id) {
            Ok(snap) => self.pf_update(cx, |s| {
                if s.monerium.active_draft_id.as_deref() == Some(draft_id.as_str()) {
                    s.monerium.active_draft_id = None;
                }
                s.monerium.apply_snapshot(snap);
                s.set_status("Dismissed pending Monerium SEPA draft.");
            }),
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_clear_history_action(&self, cx: &mut Context<Self>) {
        let env = with_window_state(cx, &self.window_id, |s| s.monerium.environment);
        match self.service.monerium_clear_display_history(env) {
            Ok(snap) => self.pf_update(cx, |s| {
                s.monerium.apply_snapshot(snap);
                s.set_status(
                    "Cleared displayed Monerium order rows (durable daily EUR spend cap preserved).",
                );
            }),
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    pub(super) fn panel_monerium_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (st, sess) = (panel.state, panel.session);
        let m = &st.monerium;
        let locked_or_off = sess.locked
            || sess.offline_session_enforced
            || sess.security_profile == SecurityProfile::LocalOnly;
        if !locked_or_off && m.orders == OrderSnapshot::Pending && m.busy_gen.is_none() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| this.monerium_refresh_snapshot(cx));
            });
        }
        let snap = m.snapshot.as_ref();
        let connected = snap.is_some_and(|s| s.session.connected);
        let prod_unlocked = snap.is_some_and(|s| s.production_unlocked);
        let callback_ready = snap.is_some_and(|s| s.has_pending_oauth_callback);
        let loopback_listening = snap.is_some_and(|s| s.loopback_listening);
        let use_tor = snap.is_none_or(|s| s.use_tor);
        let transport_ready = (!use_tor || sess.tor_available)
            && sess.security_profile == SecurityProfile::PrivateCloud
            && !locked_or_off;
        let wallet_ready = monerium_active_wallet_matches(m);
        let has_client_id = !m.client_id_draft.trim().is_empty()
            || snap.is_some_and(|s| s.configured_client_id.is_some());
        let busy = m.busy_gen.is_some();
        let hidden = st.privacy_shield_hidden;

        if !self.is_any_break_ui_active(cx) {
            if callback_ready
                && snap.is_some_and(|s| s.session.has_pending_oauth && s.egress.allowed)
                && !busy
            {
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| this.monerium_complete_oauth_action(cx));
                });
            } else if loopback_listening
                && !callback_ready
                && !connected
                && m.loopback_poll_gen.is_none()
            {
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| this.monerium_schedule_loopback_poll(cx));
                });
            }
        }

        let total_eure_cents: u64 = snap.map_or(0, |s| {
            s.journal
                .balances
                .iter()
                .fold(0u64, |acc, b| acc.saturating_add(b.amount_cents))
        });
        let iban_count = snap.map_or(0, |s| s.journal.ibans.len());
        let daily = snap.map(|s| &s.daily_spend).filter(|d| {
            m.orders == OrderSnapshot::Current
                && d.environment == m.environment
                && d.utc_day == Utc::now().date_naive().to_string()
        });
        let conn_label = if connected {
            format!("Connected ({})", m.environment.display_name())
        } else if callback_ready {
            "Callback ready".into()
        } else if loopback_listening {
            "Waiting for browser…".into()
        } else {
            "Disconnected".into()
        };
        let metrics = vec![
            ("Session", conn_label, m.environment.host()),
            ("IBANs", iban_count.to_string(), "SEPA Instant"),
            (
                "EURe Balance",
                mask_if_shielded(&format_eur_cents(total_eure_cents), hidden),
                m.chain.display_name(),
            ),
            (
                "Daily allowance left",
                daily.map_or_else(
                    || "Unavailable".into(),
                    |d| mask_if_shielded(&d.remaining_formatted, hidden),
                ),
                "Today · UTC",
            ),
        ];

        let env_bar = choice_bar(
            "monerium-env",
            m.environment,
            &[
                (MoneriumEnvironment::Sandbox, "Sandbox (Default)"),
                (MoneriumEnvironment::Production, "Production (Live EUR)"),
            ],
            &self.window_id,
            |s, e| s.monerium.select_environment(e),
            cx,
        );
        let chain_bar = choice_bar(
            "monerium-chain",
            m.chain,
            &[
                (MoneriumChain::Gnosis, "Gnosis"),
                (MoneriumChain::Base, "Base"),
                (MoneriumChain::Ethereum, "Ethereum"),
                (MoneriumChain::Polygon, "Polygon"),
            ],
            &self.window_id,
            |s, c| s.monerium.select_chain(c),
            cx,
        );
        let kind_bar = choice_bar(
            "monerium-account-kind",
            m.account_kind,
            &[
                (MoneriumAccountKind::SelfCustodyEoa, "Self-Custody EOA"),
                (MoneriumAccountKind::SafeV141, "Safe v1.4.1 (EIP-1271)"),
            ],
            &self.window_id,
            |s, k| s.monerium.select_account_kind(k),
            cx,
        );
        let callback_bar = choice_bar(
            "monerium-callback-mode",
            m.use_loopback_oauth,
            &[
                (false, "cloak:// Deep Link"),
                (true, "127.0.0.1:47814 Loopback"),
            ],
            &self.window_id,
            |s, v| {
                if s.monerium.use_loopback_oauth != v {
                    s.monerium.use_loopback_oauth = v;
                    s.monerium.pending_oauth_start = None;
                }
            },
            cx,
        );
        let tor_toggle = labeled_checkbox(
            "monerium-use-tor",
            "Route Monerium over Tor",
            use_tor,
            locked_or_off || busy,
            cx.listener(|this, chk, _, cx| this.monerium_set_use_tor_action(*chk, cx)),
        );
        let transport_sub = if use_tor {
            "Private Funds Tor (socks5h://). Turn off if Production returns HTTP 403 on Tor exits."
        } else {
            "Direct HTTPS for Monerium only. Shielded pools (Zama, Aztec, SEAL) still require Tor."
        };

        let mut rows = vec![
            self.rail_runtime_status_row(st, cx),
            pf_row(
                "Environment & Network",
                format!(
                    "{} · Chain {} · EURe {}",
                    m.environment.api_base(),
                    m.chain.chain_id(m.environment),
                    m.chain
                        .eure_contract_address(m.environment)
                        .unwrap_or("sandbox-eure"),
                ),
                env_bar,
                cx,
            ),
            pf_row(
                "Target Chain & Signing Account",
                "Monerium bridges SEPA Instant EUR 1:1 with EURe; Safe uses EIP-1271.",
                wrap_bar().gap_2().child(chain_bar).child(kind_bar),
                cx,
            ),
            pf_row(
                "Transport & OAuth Callback",
                transport_sub,
                wrap_bar()
                    .gap_2()
                    .items_center()
                    .child(tor_toggle)
                    .child(callback_bar),
                cx,
            ),
        ];

        if m.environment.is_production() && !prod_unlocked {
            let unlock_btn = btn(
                "monerium-unlock-prod",
                "Unlock Production (Owner Confirm)",
                Btn::Primary,
                busy || !transport_ready,
                cx.listener(|this, _, _, cx| this.monerium_unlock_production_action(cx)),
            );
            rows.push(pf_row(
                "Production Mainnet Safety Gate",
                "Live EUR transfers stay locked until verified owner presence unlocks this session.",
                unlock_btn,
                cx,
            ));
        }

        // OAuth 2.0 PKCE + built-in / env / custom client_id section
        let sync_label = if busy {
            "Syncing…"
        } else if use_tor {
            "Sync via Tor"
        } else {
            "Sync"
        };
        let oauth_actions = if connected {
            btn_pair(
                btn(
                    "monerium-sync",
                    sync_label,
                    Btn::Primary,
                    busy || !transport_ready,
                    cx.listener(|this, _, _, cx| this.monerium_sync_action(None, cx)),
                ),
                btn(
                    "monerium-disconnect",
                    "Disconnect",
                    Btn::Ghost,
                    busy,
                    cx.listener(|this, _, _, cx| this.monerium_disconnect_action(cx)),
                ),
            )
        } else {
            btn_pair(
                btn(
                    "monerium-start-oauth",
                    "Start OAuth PKCE",
                    Btn::Primary,
                    busy || !transport_ready || !has_client_id,
                    cx.listener(|this, _, _, cx| this.monerium_start_oauth_action(cx)),
                ),
                btn(
                    "monerium-complete-oauth",
                    pick(callback_ready, "Complete Callback", "Complete Sign-In"),
                    Btn::Ghost,
                    busy || !transport_ready
                        || (!callback_ready
                            && (m.oauth_code_draft.trim().is_empty()
                                || m.oauth_state_draft.trim().is_empty())),
                    cx.listener(|this, _, _, cx| this.monerium_complete_oauth_action(cx)),
                ),
            )
        };
        let client_id_note = match snap.and_then(|s| s.client_id_source.as_deref()) {
            Some("bundled") => "Built-in Cloak Client ID ready",
            Some("env") => "Environment Client ID ready",
            Some("custom") => "Custom Client ID saved",
            _ => "Paste your Monerium OAuth Client ID (or set CLOAK_MONERIUM_*_CLIENT_ID)",
        };
        let active_redir = if m.use_loopback_oauth {
            MONERIUM_LOOPBACK_REDIRECT_URI
        } else {
            MONERIUM_CLOAK_REDIRECT_URI
        };
        let profile_detail = snap
            .filter(|s| s.session.connected)
            .map(|s| {
                format!(
                    "Profile {} ({}) · {}",
                    s.session
                        .email
                        .as_deref()
                        .or(s.session.default_profile.as_deref())
                        .unwrap_or("connected"),
                    s.session.profile_state.as_deref().unwrap_or("active"),
                    client_id_note,
                )
            })
            .unwrap_or_else(|| format!("{client_id_note} · Callback {active_redir}"));
        rows.push(pf_row(
            "Monerium OAuth 2.0 PKCE",
            profile_detail,
            oauth_actions,
            cx,
        ));
        if !connected && let Some(err_msg) = snap.and_then(|s| s.last_oauth_error.as_deref()) {
            rows.push(
                banner(
                    NoticeTone::ErrorRed,
                    "OAuth Callback Error",
                    sanitize_untrusted(err_msg),
                    cx,
                )
                .into_any_element(),
            );
        }

        if let Some(inp) = &m.inputs {
            let portal_url = monerium_portal_url(m.environment);
            let save_cid = btn(
                "monerium-save-cid",
                "Save Client ID",
                Btn::Ghost,
                locked_or_off || busy,
                cx.listener(|this, _, _, cx| this.monerium_save_client_id_action(cx)),
            );
            let portal_btn = btn(
                "monerium-open-portal",
                "Monerium Portal",
                Btn::Ghost,
                locked_or_off,
                cx.listener(move |_, _, _, cx| cx.open_url(portal_url)),
            );
            rows.push(input_strip(
                wrap_bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-cid-in", 220., &inp.client_id))
                    .child(inp_field("monerium-email-in", 170., &inp.email))
                    .child(save_cid)
                    .child(portal_btn),
            ));
            if !connected && m.pending_oauth_start.is_some() {
                rows.push(input_strip(
                    wrap_bar()
                        .w_full()
                        .gap_2()
                        .child(inp_field("monerium-oauth-code-in", 200., &inp.oauth_code))
                        .child(inp_field("monerium-oauth-state-in", 180., &inp.oauth_state)),
                ));
            }
        } else {
            let open_inputs = act_btn(
                "monerium-enable-inputs",
                "Configure Client ID & Forms…",
                Btn::Ghost,
                cx.listener(|this, _, w, cx| {
                    ensure_monerium_inputs(w, cx, &this.window_id);
                    cx.notify();
                }),
            );
            rows.push(input_strip(open_inputs));
        }

        if let Some(ref started) = m.pending_oauth_start {
            let open_url = started.auth_url.clone();
            let auth_acts = btn_pair(
                btn(
                    "monerium-open-auth-url",
                    "Open in Browser",
                    Btn::Ghost,
                    locked_or_off,
                    cx.listener(move |_, _, _, cx| cx.open_url(&open_url)),
                ),
                copy_btn("monerium-copy-auth-url", started.auth_url.clone(), cx),
            );
            rows.push(selectable_row(
                "monerium-auth-url",
                format!("PKCE Sign-In URL (redirects to {})", started.redirect_uri),
                started.auth_url.clone(),
                true,
                auth_acts.into_any_element(),
                cx,
            ));
        }

        // Section 2: SIWE wallet linking & IBAN provisioning / move
        let eoa_one_click = m.account_kind == MoneriumAccountKind::SelfCustodyEoa && wallet_ready;
        let wallet_sub = if eoa_one_click {
            let addr = snap
                .and_then(|s| s.active_wallet_address.as_deref())
                .unwrap_or("");
            format!(
                "Cloak Wallet {} ready for 1-click ownership signing (owner confirmation required).",
                middle_truncate(addr, 14)
            )
        } else if m.account_kind == MoneriumAccountKind::SafeV141 {
            "Safe v1.4.1 uses EIP-1271 contract signatures. Build the challenge, sign in Safe, then paste."
                .into()
        } else if let Some(addr) = snap.and_then(|s| s.active_wallet_address.as_deref()) {
            format!(
                "Active Cloak Wallet is {} — match it for 1-click signing, or paste an external signature.",
                middle_truncate(addr, 14)
            )
        } else {
            "Open your Cloak EVM wallet for 1-click signing, or build & paste an external signature."
                .into()
        };
        let link_btn = if eoa_one_click {
            btn(
                "monerium-sign-link-wallet",
                "Sign & Link with Cloak Wallet",
                Btn::Primary,
                busy || !transport_ready || !connected,
                cx.listener(|this, _, _, cx| this.monerium_sign_and_link_action(cx)),
            )
        } else {
            btn(
                "monerium-link-addr",
                "Link Address (Owner Confirm)",
                Btn::Ghost,
                busy || !transport_ready || !connected || m.siwe_sig_draft.trim().is_empty(),
                cx.listener(|this, _, _, cx| this.monerium_link_address_action(cx)),
            )
        };
        let mut siwe_acts = wrap_bar().gap_2().child(link_btn).child(btn(
            "monerium-provision-iban",
            "Provision IBAN (Owner Confirm)",
            Btn::Ghost,
            busy || !transport_ready || !connected || m.source_addr_draft.trim().is_empty(),
            cx.listener(|this, _, _, cx| this.monerium_provision_iban_action(cx)),
        ));
        if !eoa_one_click {
            siwe_acts = siwe_acts.child(btn(
                "monerium-build-siwe",
                "Build SIWE Challenge",
                Btn::Ghost,
                locked_or_off || m.source_addr_draft.trim().is_empty(),
                cx.listener(|this, _, _, cx| this.monerium_build_siwe_action(cx)),
            ));
        }
        rows.push(pf_row(
            "Self-Custody Wallet (EIP-4361 SIWE) & IBAN",
            wallet_sub,
            siwe_acts,
            cx,
        ));
        if let Some(inp) = &m.inputs {
            let mut strip = wrap_bar().w_full().gap_2().child(inp_field(
                "monerium-source-addr-in",
                240.,
                &inp.source_addr,
            ));
            if !eoa_one_click || !m.siwe_sig_draft.trim().is_empty() {
                strip = strip.child(inp_field("monerium-siwe-sig-in", 220., &inp.siwe_sig));
            }
            rows.push(input_strip(strip));
        }
        if let Some(ref ch) = m.pending_siwe {
            rows.push(readout_row(
                "monerium-siwe-ownership",
                "Monerium Ownership Message (sign with EIP-191 / Safe)",
                &ch.ownership_message,
                format!("Ownership digest {}", ch.ownership_eip191_digest_hex),
                cx,
            ));
            rows.push(selectable_row(
                "monerium-siwe-challenge",
                "EIP-4361 SIWE Challenge",
                format!("{}\nDigest: {}", ch.siwe_message, ch.siwe_eip191_digest_hex),
                true,
                copy_btn("monerium-copy-ownership", ch.ownership_message.clone(), cx),
                cx,
            ));
        }
        if let Some(s) = snap {
            let target_chain = m.chain.wire_name_for(m.environment);
            let target_addr = m.source_addr_draft.trim();
            for (idx, iban) in s.journal.ibans.iter().enumerate() {
                let disp = mask_if_shielded(&format_iban_display(&iban.iban), hidden);
                let bic = if iban.bic.is_empty() {
                    "SEPA".into()
                } else {
                    format!("BIC {}", sanitize_untrusted(&iban.bic))
                };
                let can_move = connected
                    && transport_ready
                    && !busy
                    && !target_addr.is_empty()
                    && (!iban.chain.eq_ignore_ascii_case(target_chain)
                        || !iban.address.eq_ignore_ascii_case(target_addr));
                let copy = copy_btn(format!("monerium-copy-iban-{idx}"), iban.iban.clone(), cx);
                let trailing = if can_move {
                    let iban_val = iban.iban.clone();
                    btn_pair(
                        btn(
                            format!("monerium-move-iban-{idx}"),
                            format!("Move to {}", m.chain.display_name()),
                            Btn::Ghost,
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.monerium_move_iban_action(iban_val.clone(), cx);
                            }),
                        ),
                        copy,
                    )
                    .into_any_element()
                } else {
                    copy
                };
                rows.push(selectable_row(
                    format!("monerium-iban-{idx}"),
                    format!("Dedicated IBAN · {} ({})", iban.chain, iban.state),
                    format!("{disp} · {bic} · {}", middle_truncate(&iban.address, 14)),
                    true,
                    trailing,
                    cx,
                ));
            }
        }

        let allowance = daily.map_or_else(
            || "Refresh saved orders for current details and today's allowance.".to_owned(),
            |d| {
                format!(
                    "{} UTC · {} of {} used, including holds ({} left). Raising the cap requires owner confirmation.",
                    d.utc_day,
                    mask_if_shielded(&d.used_formatted, hidden),
                    mask_if_shielded(&d.limit_formatted, hidden),
                    mask_if_shielded(&d.remaining_formatted, hidden),
                )
            },
        );
        let cap_right: AnyElement = if let Some(inp) = &m.inputs {
            wrap_bar()
                .gap_2()
                .items_center()
                .child(inp_field("monerium-daily-cap-in", 110., &inp.daily_cap))
                .child(btn(
                    "monerium-update-cap",
                    "Update Cap",
                    Btn::Ghost,
                    locked_or_off || busy || parse_eur_to_cents(&m.daily_cap_draft).is_err(),
                    cx.listener(|this, _, _, cx| this.monerium_update_daily_cap_action(cx)),
                ))
                .into_any_element()
        } else {
            let left = daily.map_or_else(
                || "Refresh".into(),
                |d| format!("{} left", mask_if_shielded(&d.remaining_formatted, hidden)),
            );
            status_pill(left, NoticeTone::Neutral, cx).into_any_element()
        };
        rows.push(pf_row("Daily EUR Spend Cap", allowance.clone(), cap_right, cx));
        rows.push(pf_row(
            "Saved SEPA orders",
            allowance,
            btn_pair(
                btn(
                    "monerium-refresh-orders",
                    "Refresh orders",
                    Btn::Ghost,
                    locked_or_off || busy,
                    cx.listener(|this, _, _, cx| this.monerium_refresh_snapshot(cx)),
                ),
                btn(
                    "monerium-clear-history",
                    "Clear Displayed History",
                    Btn::Ghost,
                    locked_or_off || busy || snap.is_none_or(|s| s.journal.orders.is_empty()),
                    cx.listener(|this, _, _, cx| this.monerium_clear_history_action(cx)),
                ),
            ),
            cx,
        ));
        if let Some(s) = snap {
            let disabled = locked_or_off || busy || m.orders != OrderSnapshot::Current;
            let unresolved = s
                .journal
                .intents
                .iter()
                .filter(|i| i.is_unresolved() && i.environment == m.environment);
            for intent in unresolved.rev() {
                rows.push(self.monerium_order_row(
                    panel,
                    s,
                    intent,
                    disabled,
                    transport_ready && connected,
                    cx,
                ));
            }
            for draft in s
                .journal
                .pending_drafts()
                .filter(|d| d.environment == m.environment)
            {
                let d_load = draft.clone();
                let d_id = draft.draft_id.clone();
                let acts = btn_pair(
                    btn(
                        format!("monerium-load-draft-{}", draft.draft_id),
                        "Load into Review",
                        Btn::Primary,
                        disabled,
                        cx.listener(move |this, _, w, cx| {
                            ensure_monerium_inputs(w, cx, &this.window_id);
                            this.pf_update(cx, |s| {
                                if s.monerium.environment == d_load.environment {
                                    s.monerium.load_draft_into_form(&d_load);
                                    s.set_status("Loaded agent SEPA draft into review form.");
                                }
                            });
                        }),
                    ),
                    btn(
                        format!("monerium-dismiss-draft-{}", draft.draft_id),
                        "Dismiss",
                        Btn::Ghost,
                        disabled,
                        cx.listener(move |this, _, _, cx| {
                            this.monerium_dismiss_draft_action(d_id.clone(), cx);
                        }),
                    ),
                );
                rows.push(pf_row(
                    format!(
                        "Pending Agent Draft · {} → {}",
                        mask_if_shielded(&draft.preview.amount_eur_formatted, hidden),
                        mask_if_shielded(&sanitize_untrusted(&draft.recipient_name), hidden),
                    ),
                    format!(
                        "{} · {}",
                        mask_if_shielded(&draft.preview.recipient_iban_display, hidden),
                        mask_if_shielded(&sanitize_untrusted(&draft.rationale), hidden),
                    ),
                    acts,
                    cx,
                ));
            }
        }

        // Section 4: Outgoing EURe -> SEPA Instant transfer form & ERC-7730 Clear-Sign review
        let normalized_iban = validate_and_normalize_iban(&m.recipient_iban_draft);
        let amount_valid = parse_eur_to_cents(&m.eur_amount_draft).is_ok();
        let country_opt = (!m.recipient_country_draft.trim().is_empty())
            .then_some(m.recipient_country_draft.trim());
        let details_check = normalized_iban.as_ref().ok().map(|iban| {
            build_counterpart_details_json(
                m.recipient_kind,
                &m.recipient_name_draft,
                country_opt,
                iban,
            )
        });
        let details_valid = details_check.as_ref().is_some_and(Result::is_ok);
        let can_prepare = !locked_or_off
            && !busy
            && m.orders == OrderSnapshot::Current
            && m.open_intent_id.is_none()
            && m.prepared_order.is_none()
            && normalized_iban.is_ok()
            && amount_valid
            && details_valid
            && !m.source_addr_draft.trim().is_empty();
        let form_hint = if !m.recipient_iban_draft.trim().is_empty() && normalized_iban.is_err() {
            "IBAN failed local ISO 13616 MOD-97 check.".to_owned()
        } else if !m.eur_amount_draft.trim().is_empty() && !amount_valid {
            "Enter a positive EUR decimal with at most 2 decimals (e.g. 125.50).".to_owned()
        } else if !m.recipient_name_draft.trim().is_empty()
            && let Some(Err(e)) = details_check
        {
            e.to_string()
        } else {
            "Stage a deterministic ERC-7730 clear-sign preview before signing or submitting."
                .to_owned()
        };
        let recipient_kind_bar = choice_bar(
            "monerium-recipient-kind",
            m.recipient_kind,
            &[
                (MoneriumRecipientKind::Company, "Company"),
                (MoneriumRecipientKind::Individual, "Individual"),
            ],
            &self.window_id,
            |s, k| s.monerium.select_recipient_kind(k),
            cx,
        );
        let stage_btns = wrap_bar()
            .gap_2()
            .items_center()
            .child(recipient_kind_bar)
            .child(btn(
                "monerium-prepare-order",
                "Review Clear-Sign Order",
                Btn::Primary,
                !can_prepare,
                cx.listener(|this, _, _, cx| this.monerium_prepare_order_action(cx)),
            ));
        rows.push(pf_row(
            "Outgoing EURe → SEPA Instant",
            form_hint,
            stage_btns,
            cx,
        ));

        if let Some(inp) = &m.inputs {
            rows.push(input_strip(
                wrap_bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-rec-name-in", 180., &inp.recipient_name))
                    .child(inp_field(
                        "monerium-rec-country-in",
                        96.,
                        &inp.recipient_country,
                    ))
                    .child(inp_field("monerium-rec-iban-in", 210., &inp.recipient_iban)),
            ));
            rows.push(input_strip(
                wrap_bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-eur-amt-in", 140., &inp.eur_amount))
                    .child(inp_field("monerium-memo-in", 220., &inp.memo)),
            ));
        }

        let notice = if !transport_ready {
            Some((
                NoticeTone::SecurityOrange,
                if use_tor {
                    "Private Funds Tor & All Modes Boundary"
                } else {
                    "All Modes Boundary"
                },
                panel.policy.detail.clone(),
            ))
        } else if use_tor {
            Some((
                NoticeTone::InfoBlue,
                "Monerium KYC-Linked IBAN Privacy Boundary",
                concat!(
                    "Traffic routes over Private Funds Tor (socks5h://). Monerium links a ",
                    "regulated SEPA IBAN to your chosen address — keep it separate from shielded pools."
                )
                .into(),
            ))
        } else {
            Some((
                NoticeTone::SecurityOrange,
                "Monerium Direct HTTPS & KYC Privacy Boundary",
                concat!(
                    "Monerium is using Direct HTTPS (exposes your IP to Monerium; shielded pools ",
                    "remain Tor-only). Keep this KYC IBAN separate from shielded addresses."
                )
                .into(),
            ))
        };

        let mut stack = rail_stack(notice, metrics, "monerium-core-group", rows, cx);
        if snap.is_some_and(|s| s.journal.intents.iter().any(|i| i.needs_release())) {
            stack = stack.child(banner(
                NoticeTone::SecurityOrange,
                "Daily limit update pending",
                "Check storage and reopen Cloak. The original order will not be sent again.",
                cx,
            ));
        }
        if let Some(ref prepared) = m.prepared_order {
            if !approval_current(prepared, sess.policy_epoch) {
                return stack.child(banner(
                    NoticeTone::SecurityOrange,
                    "Approval expired or changed",
                    "Open the prepared order in Saved SEPA orders and cancel it before preparing a new one.",
                    cx,
                ));
            }
            stack = stack.child(self.render_monerium_clear_sign_review(
                st,
                prepared,
                transport_ready
                    && connected
                    && (!prepared.environment.is_production() || prod_unlocked),
                busy,
                cx,
            ));
        }
        stack
    }

    fn monerium_order_row(
        &self,
        panel: RailPanel<'_>,
        snapshot: &MoneriumServiceSnapshot,
        intent: &MoneriumOrderIntent,
        disabled: bool,
        online: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = &panel.state.monerium;
        let hidden = panel.state.privacy_shield_hidden;
        let env = intent.environment;
        let id = intent.intent_id.clone();
        let open = m.open_intent_id.as_ref() == Some(&id);
        let mut actions = wrap_bar().gap_1().child(btn(
            format!("monerium-open-{id}"),
            pick(open, "Close details", "View order"),
            Btn::Ghost,
            disabled,
            cx.listener(move |this, _, _, cx| {
                this.pf_update(cx, |s| {
                    if s.monerium.environment == env {
                        s.monerium.open_order((!open).then(|| id.clone()));
                    }
                });
                if !open {
                    this.monerium_refresh_snapshot(cx);
                }
            }),
        ));
        let source = pick(
            intent.source_draft_id.is_some(),
            "Agent draft",
            "SEPA order",
        );
        let title = format!(
            "{source} · {} · {}",
            intent.phase.display_label(),
            mask_if_shielded(&intent.preview.amount_eur_formatted, hidden)
        );
        let mut detail = format!(
            "{} · {}",
            mask_if_shielded(&sanitize_untrusted(&intent.recipient_name), hidden),
            mask_if_shielded(&intent.preview.recipient_iban_display, hidden)
        );
        if open {
            let id = intent.intent_id.clone();
            detail.push_str(&format!(
                " · {} · {} · Order {}",
                env.display_name(),
                intent.chain.display_name(),
                mask_if_shielded(&id, hidden)
            ));
            if let Some(day) = &intent.reservation_day {
                detail.push_str(&format!(" · Allowance day {day} UTC"));
            }
            if intent.phase == MoneriumOrderPhase::Prepared {
                if approval_current(intent, panel.session.policy_epoch) {
                    let review_id = id.clone();
                    actions = actions.child(btn(
                        format!("monerium-resume-{id}"),
                        "Review order",
                        Btn::Primary,
                        disabled || !online,
                        cx.listener(move |this, _, w, cx| {
                            ensure_monerium_inputs(w, cx, &this.window_id);
                            this.pf_update(cx, |s| s.monerium.resume_review(&review_id));
                        }),
                    ));
                } else {
                    detail.push_str(
                        " · Approval expired or changed. Cancel before preparing a new order.",
                    );
                }
                actions = actions.child(btn(
                    format!("monerium-cancel-{id}"),
                    "Cancel prepared order",
                    Btn::Ghost,
                    disabled,
                    cx.listener(move |this, _, _, cx| {
                        this.monerium_cancel_prepared_action(env, &id, cx)
                    }),
                ));
            } else if snapshot.journal.can_check_status(intent) {
                if let Some(provider_id) = &intent.monerium_order_id {
                    detail.push_str(&format!(
                        " · Monerium ID {}",
                        mask_if_shielded(&sanitize_untrusted(provider_id), hidden)
                    ));
                }
                actions = actions.child(btn(
                    format!("monerium-check-{id}"),
                    "Check status",
                    Btn::Primary,
                    disabled || !online,
                    cx.listener(move |this, _, _, cx| {
                        this.monerium_sync_action(Some(id.clone()), cx)
                    }),
                ));
            } else if matches!(
                intent.phase,
                MoneriumOrderPhase::Failed | MoneriumOrderPhase::Cancelled
            ) {
                detail.push_str(" · The daily allowance still needs review.");
            } else {
                detail.push_str(" · No unique Monerium reference. Review with Monerium before making another payment.");
            }
        }
        pf_row(title, detail, actions, cx)
    }

    fn render_monerium_clear_sign_review(
        &self,
        st: &PrivateFundsUiState,
        prepared: &MoneriumOrderIntent,
        can_submit_live: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let m = &st.monerium;
        let preview = &prepared.preview;
        let binding = &prepared.approval_binding;
        let wallet_ready = monerium_active_wallet_matches(m);
        let use_cloak_wallet = prepared.account_kind == MoneriumAccountKind::SelfCustodyEoa
            && wallet_ready
            && m.order_sig_draft.trim().is_empty();
        let mut review_rows: Vec<AnyElement> = preview
            .fields
            .iter()
            .map(|f| {
                kv_sub(
                    f.label.clone(),
                    pick(f.monospaced, "Verified exact value", "ERC-7730 field"),
                    f.value.clone(),
                    cx,
                )
            })
            .collect();
        review_rows.push(selectable_row(
            "monerium-place-order-msg",
            "Canonical placeOrderMessage (sign via Cloak Wallet EIP-191 or Safe)",
            preview.place_order_message.clone(),
            true,
            copy_btn(
                "monerium-copy-order-msg",
                preview.place_order_message.clone(),
                cx,
            ),
            cx,
        ));
        review_rows.push(plain_sel_row(
            "monerium-order-eip191",
            "EIP-191 Digest",
            &preview.eip191_digest_hex,
            cx,
        ));
        review_rows.push(plain_sel_row(
            "monerium-approval-v3",
            "ApprovalBindingV3 Digest",
            format!(
                "{} · Epoch {} · Expires {}",
                binding.artifact_or_args_sha256, binding.policy_epoch, binding.expires_at_rfc3339
            ),
            cx,
        ));
        if use_cloak_wallet {
            review_rows.push(kv_sub(
                "Signing Method",
                "Owner confirmation required before Cloak Wallet signs",
                "Cloak Wallet (1-click EIP-191)",
                cx,
            ));
        }
        if let Some(inp) = &m.inputs {
            review_rows.push(input_strip(wrap_bar().w_full().gap_2().child(inp_field(
                "monerium-order-sig-in",
                280.,
                &inp.order_sig,
            ))));
        }
        let mut card = col().gap_2().child(
            wrap_bar()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(format!("ERC-7730 Clear-Sign Review · {}", preview.action)),
                )
                .child(status_pill(
                    prepared.environment.display_name(),
                    if prepared.environment.is_production() {
                        NoticeTone::SecurityOrange
                    } else {
                        NoticeTone::InfoBlue
                    },
                    cx,
                )),
        );
        for flag in &preview.risks {
            let tone = match flag.severity {
                MoneriumRiskSeverity::Critical => NoticeTone::ErrorRed,
                MoneriumRiskSeverity::Caution => NoticeTone::SecurityOrange,
                MoneriumRiskSeverity::Info => NoticeTone::Neutral,
            };
            card = card.child(banner(tone, flag.title.clone(), flag.detail.clone(), cx));
        }
        card = card
            .child(grouped_rows("monerium-clear-sign-fields", review_rows, cx))
            .child(labeled_checkbox(
                "monerium-ack-verified",
                "I verified the exact recipient name, IBAN, chain, and EUR amount.",
                m.review_verified_ack,
                busy,
                cx.listener(|t, chk, _, cx| {
                    t.pf_update(cx, |s| s.monerium.review_verified_ack = *chk);
                }),
            ))
            .when(preview.requires_risk_ack, |c| {
                c.child(labeled_checkbox(
                    "monerium-ack-risk",
                    "I acknowledge the first-time IBAN / large-transfer SEPA irreversibility risks.",
                    m.review_risk_ack,
                    busy,
                    cx.listener(|t, chk, _, cx| {
                        t.pf_update(cx, |s| s.monerium.review_risk_ack = *chk);
                    }),
                ))
            })
            .when(preview.requires_production_opt_in, |c| {
                c.child(labeled_checkbox(
                    "monerium-ack-prod",
                    "I explicitly confirm sending real live EUR on Production mainnet.",
                    m.review_prod_ack,
                    busy,
                    cx.listener(|t, chk, _, cx| {
                        t.pf_update(cx, |s| s.monerium.review_prod_ack = *chk);
                    }),
                ))
            });
        let displayed_id = prepared.intent_id.clone();
        let ready_to_send = can_submit_live
            && !busy
            && m.review_acks_satisfied(self.session.read(cx).policy_epoch)
            && (use_cloak_wallet || !m.order_sig_draft.trim().is_empty());
        let submit_btn = if use_cloak_wallet {
            btn(
                "monerium-approve-sign-send",
                pick(
                    busy,
                    "Signing & Submitting…",
                    "Sign & Send with Cloak Wallet (Owner Confirm)",
                ),
                Btn::Primary,
                !ready_to_send,
                cx.listener(move |t, _, _, cx| {
                    t.monerium_sign_and_execute_order_action(&displayed_id, cx)
                }),
            )
        } else {
            btn(
                "monerium-approve-send",
                pick(
                    busy,
                    "Verifying & Submitting…",
                    "Approve & Send SEPA Order (Owner Confirm)",
                ),
                Btn::Primary,
                !ready_to_send,
                cx.listener(move |t, _, _, cx| t.monerium_execute_order_action(&displayed_id, cx)),
            )
        };
        let actions = wrap_bar().justify_end().gap_2().child(btn_pair(
            btn(
                "monerium-cancel-review",
                "Close review",
                Btn::Ghost,
                busy,
                cx.listener(|t, _, _, cx| {
                    t.pf_update(cx, |s| {
                        s.monerium.invalidate_staged_review();
                        s.set_status(
                            "Review closed. The prepared order remains in Saved SEPA orders.",
                        );
                    });
                }),
            ),
            submit_btn,
        ));
        card.child(actions)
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
