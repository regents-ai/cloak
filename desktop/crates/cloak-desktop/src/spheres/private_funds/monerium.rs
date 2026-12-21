//! Native GPUI Private Funds Monerium (SEPA Instant <-> EURe) rail panel & state machine.
//!
//! Reuses shared `PrivateRailShell`, `cloak-ui-kit`, and `spawn_owner_presence_op` /
//! `spawn_bg_fenced` primitives while enforcing:
//! - Mandatory Private Funds Tor routing under `PrivateCloud` (zero clearnet downgrade).
//! - User-supplied per-environment OAuth PKCE `client_id` + `cloak://oauth/monerium/callback`.
//! - Explicit ERC-7730 clear-sign review & fresh OS owner presence before SIWE link, IBAN
//!   provisioning, Production unlock, or SEPA redeem execution (never silently signs).
//! - Generation tokens on every async op and unconditional volatile teardown on lock/offline.

use cloak_core::monerium::{
    MONERIUM_CLOAK_REDIRECT_URI, MoneriumAccountKind, MoneriumChain, MoneriumEnvironment,
    MoneriumOAuthStart, MoneriumOrderDraft, MoneriumPreparedOrder, MoneriumRiskSeverity,
    MoneriumSiweChallenge, format_eur_cents, format_iban_display, parse_eur_to_cents,
    validate_and_normalize_iban,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_desktop_service::{
    DesktopService, MoneriumExecuteOrderParams, MoneriumPrepareOrderParams, MoneriumServiceSnapshot,
};
use cloak_ui_kit::{Btn, Format, NoticeTone, PostureBanner, Row, StatusPill, UiSurface};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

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
    pub recipient_iban: Entity<InputState>,
    pub eur_amount: Entity<InputState>,
    pub memo: Entity<InputState>,
    pub siwe_sig: Entity<InputState>,
    pub order_sig: Entity<InputState>,
}

#[derive(Clone)]
pub(super) struct MoneriumUiState {
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub snapshot: Option<MoneriumServiceSnapshot>,
    pub snapshot_loaded: bool,
    pub busy_gen: Option<u64>,
    pub pending_oauth_start: Option<MoneriumOAuthStart>,
    pub pending_siwe: Option<MoneriumSiweChallenge>,
    pub prepared_order: Option<MoneriumPreparedOrder>,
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
    pub recipient_iban_draft: String,
    pub eur_amount_draft: String,
    pub memo_draft: String,
    pub siwe_sig_draft: String,
    pub order_sig_draft: String,
    pub inputs: Option<MoneriumInputs>,
    pub pending_sync_inputs: bool,
}

impl Default for MoneriumUiState {
    fn default() -> Self {
        Self {
            environment: MoneriumEnvironment::Sandbox,
            chain: MoneriumChain::Gnosis,
            account_kind: MoneriumAccountKind::SelfCustodyEoa,
            snapshot: None,
            snapshot_loaded: false,
            busy_gen: None,
            pending_oauth_start: None,
            pending_siwe: None,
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
            recipient_iban_draft: String::new(),
            eur_amount_draft: String::new(),
            memo_draft: String::new(),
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

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.pending_oauth_start = None;
        self.pending_siwe = None;
        self.invalidate_staged_review();
        self.clear_secrets();
        if hard {
            self.snapshot = None;
            self.snapshot_loaded = false;
            self.active_draft_id = None;
            self.recipient_name_draft.clear();
            self.recipient_iban_draft.clear();
            self.eur_amount_draft.clear();
            self.memo_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn select_environment(&mut self, env: MoneriumEnvironment) {
        if self.environment != env {
            self.environment = env;
            self.snapshot = None;
            self.snapshot_loaded = false;
            self.pending_oauth_start = None;
            self.pending_siwe = None;
            self.invalidate_staged_review();
            self.active_draft_id = None;
            self.client_id_draft.clear();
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

    pub(super) fn apply_snapshot(&mut self, snap: MoneriumServiceSnapshot) {
        if snap.environment != self.environment {
            return;
        }
        if self.client_id_draft.trim().is_empty()
            && let Some(cid) = snap.configured_client_id.as_deref()
        {
            self.client_id_draft = cid.to_owned();
            self.pending_sync_inputs = true;
        }
        if snap.session.connected {
            self.pending_oauth_start = None;
            wipe_secret_string(&mut self.oauth_code_draft);
            wipe_secret_string(&mut self.oauth_state_draft);
            self.pending_sync_inputs = true;
        }
        self.snapshot = Some(snap);
        self.snapshot_loaded = true;
    }

    pub(super) fn load_draft_into_form(&mut self, draft: &MoneriumOrderDraft) {
        self.chain = draft.chain;
        self.account_kind = draft.account_kind;
        self.source_addr_draft = draft.source_address.clone();
        self.recipient_name_draft = draft.recipient_name.clone();
        self.recipient_iban_draft = draft.recipient_iban.clone();
        self.eur_amount_draft = format!(
            "{}.{:02}",
            draft.amount_cents / 100,
            draft.amount_cents % 100
        );
        self.memo_draft = draft.memo.clone().unwrap_or_default();
        self.active_draft_id = Some(draft.draft_id.clone());
        self.invalidate_staged_review();
    }

    fn review_acks_satisfied(&self) -> bool {
        let Some(ref prep) = self.prepared_order else {
            return false;
        };
        let p = &prep.intent.preview;
        self.review_verified_ack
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
                let mut st =
                    cloak_ui_kit::InputCap::capped_input(window, cx, ph, limit).masked(masked);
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
                "Recipient legal or personal name…",
                &self.recipient_name_draft,
                140,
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
            siwe_sig: mk(
                "Signed EIP-191 / Safe ownership signature (0x…)",
                &self.siwe_sig_draft,
                1_024,
                true,
            ),
            order_sig: mk(
                "Signed EIP-191 / Safe order signature (0x…)",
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
                (&i.recipient_iban, &s.monerium.recipient_iban_draft),
                (&i.eur_amount, &s.monerium.eur_amount_draft),
                (&i.memo, &s.monerium.memo_draft),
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
    Btn::act(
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
                        "Monerium OAuth callback verified — unlock with Private Funds Tor and click Complete Sign-In.",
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
        let (env, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            (s.monerium.environment, s.ui_generation, seq)
        });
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
                        Err(e) => s.set_error(e.to_string()),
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

    fn monerium_start_oauth_action(&self, cx: &mut Context<Self>) {
        let (env, cid, email) = with_window_state(cx, &self.window_id, |s| {
            (
                s.monerium.environment,
                s.monerium.client_id_draft.trim().to_owned(),
                s.monerium.email_draft.trim().to_owned(),
            )
        });
        let cid_opt = (!cid.is_empty()).then_some(cid.as_str());
        let email_opt = (!email.is_empty()).then_some(email.as_str());
        match self.service.monerium_start_oauth(env, cid_opt, email_opt) {
            Ok(started) => {
                self.pf_update(cx, |s| {
                    s.monerium.pending_oauth_start = Some(started);
                    s.set_status(format!(
                        "Monerium PKCE S256 ready ({MONERIUM_CLOAK_REDIRECT_URI}). \
                         Open the sign-in link in your browser, then return to Cloak."
                    ));
                });
                self.monerium_refresh_snapshot(cx);
            }
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_complete_oauth_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || !live.tor_available
        {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Monerium OAuth completion requires unlocked All modes with Private Funds Tor.",
                );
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
            (sgen, epoch, true),
            move |svc| svc.monerium_complete_oauth_callback(env, sgen, epoch, manual),
            move |this, res, live_ok, cx| {
                let connected = with_window_state(cx, &this.window_id, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, live_ok) {
                        return false;
                    }
                    match res {
                        Ok(snap) => {
                            let ok = snap.session.connected;
                            s.monerium.apply_snapshot(snap);
                            s.set_status(format!(
                                "Connected to Monerium {} over Private Funds Tor.",
                                env.display_name()
                            ));
                            ok
                        }
                        Err(e) => {
                            s.set_error(e.to_string());
                            false
                        }
                    }
                });
                if connected {
                    this.refresh_private_rails_runtime_status_quiet(cx);
                    this.monerium_sync_action(cx);
                }
                cx.notify();
            },
        );
    }

    fn monerium_sync_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || !live.tor_available
        {
            return self.pf_update(cx, |s| {
                s.set_error("Start Private Funds Tor in All modes to sync Monerium.");
            });
        }
        let (env, addr, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            let addr = s.monerium.source_addr_draft.trim().to_owned();
            let opt = (!addr.is_empty()).then_some(addr);
            (s.monerium.environment, opt, s.ui_generation, seq)
        });
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        cx.notify();
        spawn_bg_fenced(
            cx,
            &self.service,
            (sgen, epoch, true),
            move |svc| svc.monerium_sync(env, addr.as_deref(), sgen, epoch),
            move |this, res, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, live_ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            let count = snap.journal.ibans.len();
                            s.monerium.apply_snapshot(snap);
                            s.set_status(format!(
                                "Synced Monerium {} over Tor ({count} IBAN(s)).",
                                env.display_name()
                            ));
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
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || !live.tor_available
        {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Unlocking Monerium Production requires All modes and Private Funds Tor.",
                );
            });
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            (s.ui_generation, seq)
        });
        let fence = (live.service_generation, live.policy_epoch, true);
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
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, true);
        let wid = self.window_id.clone();
        let prompt = format!(
            "Confirm owner identity to link {} to Monerium {} ({}).",
            Format::middle_truncate(&addr, 14),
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
                            s.set_status("Linked self-custody wallet to Monerium over Tor.");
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
        self.pf_update(cx, |s| s.monerium.busy_gen = Some(seq));
        let fence = (live.service_generation, live.policy_epoch, true);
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
                            s.set_status("Requested dedicated SEPA Instant IBAN over Tor.");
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
            MoneriumPrepareOrderParams {
                environment: m.environment,
                chain: m.chain,
                account_kind: m.account_kind,
                source_address: m.source_addr_draft.trim().to_owned(),
                recipient_name: m.recipient_name_draft.trim().to_owned(),
                recipient_iban: m.recipient_iban_draft.trim().to_owned(),
                amount_eur: m.eur_amount_draft.trim().to_owned(),
                memo: (!memo.is_empty()).then(|| memo.to_owned()),
                source_draft_id: m.active_draft_id.clone(),
            }
        });
        match self.service.monerium_prepare_redeem_order(&req) {
            Ok(prepared) => self.pf_update(cx, |s| {
                s.monerium.prepared_order = Some(prepared);
                s.monerium.review_verified_ack = false;
                s.monerium.review_risk_ack = false;
                s.monerium.review_prod_ack = false;
                wipe_secret_string(&mut s.monerium.order_sig_draft);
                s.monerium.pending_sync_inputs = true;
                s.set_status(
                    "ERC-7730 clear-sign preview staged. Verify every field, sign \
                     placeOrderMessage with your wallet, and confirm with owner presence.",
                );
            }),
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn monerium_execute_order_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !session_online_unlocked(&live)
            || live.security_profile != SecurityProfile::PrivateCloud
            || !live.tor_available
        {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "SEPA order submission requires unlocked All modes with Private Funds Tor.",
                );
            });
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let m = &mut s.monerium;
            if m.busy_gen.is_some() || !m.review_acks_satisfied() {
                return None;
            }
            let order = m.prepared_order.clone()?;
            let sig = m.order_sig_draft.trim().to_owned();
            if sig.is_empty() {
                return None;
            }
            let risk_ack = m.review_risk_ack || !order.intent.preview.requires_risk_ack;
            let seq = s.next_async_seq();
            s.monerium.busy_gen = Some(seq);
            Some((order, sig, risk_ack, s.ui_generation, seq))
        });
        let Some((prepared, sig, risk_ack, ui_gen, seq)) = prep else {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Tick all required review checkboxes and paste your 0x EIP-191 / Safe signature first.",
                );
            });
        };
        let env = prepared.intent.environment;
        let intent_id = prepared.intent.intent_id.clone();
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        let fence = (sgen, epoch, true);
        let prompt = format!(
            "Approve Monerium {} SEPA wire {} to {}.",
            env.display_name(),
            prepared.intent.preview.amount_eur_formatted,
            prepared.intent.preview.recipient_iban_display,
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
                    let ok = session_fence_matches(now, sgen, epoch, true)
                        && s.ui_generation == ui_gen
                        && s.monerium.busy_gen == Some(seq)
                        && s.monerium.review_acks_satisfied()
                        && s.monerium
                            .prepared_order
                            .as_ref()
                            .is_some_and(|p| p.intent.intent_id == intent_id);
                    if !ok {
                        s.monerium.busy_gen.take_if(|id| *id == seq);
                    }
                    ok
                })
            },
            move |svc: DesktopService, pres| {
                svc.monerium_execute_redeem_order(
                    &MoneriumExecuteOrderParams {
                        environment: env,
                        intent_id: prepared.intent.intent_id.clone(),
                        signature_hex: sig,
                        risk_acknowledged: risk_ack,
                        expected_service_generation: sgen,
                        expected_policy_epoch: epoch,
                    },
                    &pres,
                )
            },
            move |t, res, ok, cx| {
                t.pf_update(cx, |s| {
                    if !finish_monerium_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(done) => {
                            s.monerium.invalidate_staged_review();
                            s.monerium.active_draft_id = None;
                            s.set_status(format!(
                                "Submitted Monerium SEPA order {} ({}) over Tor.",
                                done.order.id, done.intent.preview.amount_eur_formatted
                            ));
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                t.monerium_refresh_snapshot(cx);
                t.refresh_private_rails_runtime_status_quiet(cx);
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
        if !m.snapshot_loaded && m.busy_gen.is_none() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| this.monerium_refresh_snapshot(cx));
            });
        }
        let snap = m.snapshot.as_ref();
        let connected = snap.is_some_and(|s| s.session.connected);
        let prod_unlocked = snap.is_some_and(|s| s.production_unlocked);
        let callback_ready = snap.is_some_and(|s| s.has_pending_oauth_callback);
        let tor_ready = sess.tor_available
            && sess.security_profile == SecurityProfile::PrivateCloud
            && !locked_or_off;
        let busy = m.busy_gen.is_some();
        let hidden = st.privacy_shield_hidden;

        let total_eure_cents: u64 = snap.map_or(0, |s| {
            s.journal
                .balances
                .iter()
                .fold(0u64, |acc, b| acc.saturating_add(b.amount_cents))
        });
        let iban_count = snap.map_or(0, |s| s.journal.ibans.len());
        let daily_left = snap
            .map(|s| s.daily_spend.remaining_formatted.clone())
            .unwrap_or_else(|| "€5,000.00".into());
        let conn_label = if connected {
            format!("Connected ({})", m.environment.display_name())
        } else if callback_ready {
            "Callback ready".into()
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
                "Daily Cap Left",
                mask_if_shielded(&daily_left, hidden),
                "Durable Ledger",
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
                UiSurface::bar().gap_2().child(chain_bar).child(kind_bar),
                cx,
            ),
        ];

        if m.environment.is_production() && !prod_unlocked {
            let unlock_btn = Btn::of(
                "monerium-unlock-prod",
                "Unlock Production (Owner Confirm)",
                Btn::Primary,
                busy || !tor_ready,
                cx.listener(|this, _, _, cx| this.monerium_unlock_production_action(cx)),
            );
            rows.push(pf_row(
                "Production Mainnet Safety Gate",
                "Live EUR transfers stay locked until verified owner presence unlocks this session.",
                unlock_btn,
                cx,
            ));
        }

        // OAuth 2.0 PKCE + user-supplied client_id section
        let oauth_actions = if connected {
            Btn::pair(
                Btn::of(
                    "monerium-sync",
                    Format::pick(busy, "Syncing…", "Sync via Tor"),
                    Btn::Primary,
                    busy || !tor_ready,
                    cx.listener(|this, _, _, cx| this.monerium_sync_action(cx)),
                ),
                Btn::of(
                    "monerium-disconnect",
                    "Disconnect",
                    Btn::Ghost,
                    busy,
                    cx.listener(|this, _, _, cx| this.monerium_disconnect_action(cx)),
                ),
            )
        } else {
            Btn::pair(
                Btn::of(
                    "monerium-start-oauth",
                    "Start OAuth PKCE",
                    Btn::Primary,
                    busy || !tor_ready || m.client_id_draft.trim().is_empty(),
                    cx.listener(|this, _, _, cx| this.monerium_start_oauth_action(cx)),
                ),
                Btn::of(
                    "monerium-complete-oauth",
                    Format::pick(callback_ready, "Complete Callback", "Complete Sign-In"),
                    Btn::Ghost,
                    busy || !tor_ready
                        || (!callback_ready
                            && (m.oauth_code_draft.trim().is_empty()
                                || m.oauth_state_draft.trim().is_empty())),
                    cx.listener(|this, _, _, cx| this.monerium_complete_oauth_action(cx)),
                ),
            )
        };
        let profile_detail = snap
            .filter(|s| s.session.connected)
            .map(|s| {
                format!(
                    "Profile {} ({}) · Redirect {MONERIUM_CLOAK_REDIRECT_URI}",
                    s.session
                        .email
                        .as_deref()
                        .or(s.session.default_profile.as_deref())
                        .unwrap_or("connected"),
                    s.session.profile_state.as_deref().unwrap_or("active"),
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "OAuth 2.0 PKCE (S256) with strict redirect {MONERIUM_CLOAK_REDIRECT_URI} over Private Funds Tor."
                )
            });
        rows.push(pf_row(
            "Monerium OAuth 2.0 PKCE",
            profile_detail,
            oauth_actions,
            cx,
        ));

        if let Some(inp) = &m.inputs {
            let save_cid = Btn::of(
                "monerium-save-cid",
                "Save Client ID",
                Btn::Ghost,
                locked_or_off || busy,
                cx.listener(|this, _, _, cx| this.monerium_save_client_id_action(cx)),
            );
            rows.push(input_strip(
                UiSurface::bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-cid-in", 220., &inp.client_id))
                    .child(inp_field("monerium-email-in", 180., &inp.email))
                    .child(save_cid),
            ));
            if !connected && (m.pending_oauth_start.is_some() || !callback_ready) {
                rows.push(input_strip(
                    UiSurface::bar()
                        .w_full()
                        .gap_2()
                        .child(inp_field("monerium-oauth-code-in", 200., &inp.oauth_code))
                        .child(inp_field("monerium-oauth-state-in", 180., &inp.oauth_state)),
                ));
            }
        } else {
            let open_inputs = Btn::act(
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
            rows.push(Row::selectable(
                "monerium-auth-url",
                "PKCE Sign-In URL (open in browser; redirects to cloak://oauth/monerium/callback)",
                started.auth_url.clone(),
                true,
                copy_btn("monerium-copy-auth-url", started.auth_url.clone(), cx),
                cx,
            ));
        }

        // Section 2: SIWE wallet linking & IBAN provisioning
        let siwe_btns = Btn::pair(
            Btn::of(
                "monerium-build-siwe",
                "Build SIWE Challenge",
                Btn::Ghost,
                locked_or_off || m.source_addr_draft.trim().is_empty(),
                cx.listener(|this, _, _, cx| this.monerium_build_siwe_action(cx)),
            ),
            Btn::pair(
                Btn::of(
                    "monerium-link-addr",
                    "Link Address (Owner Confirm)",
                    Btn::Ghost,
                    busy || !tor_ready || !connected || m.siwe_sig_draft.trim().is_empty(),
                    cx.listener(|this, _, _, cx| this.monerium_link_address_action(cx)),
                ),
                Btn::of(
                    "monerium-provision-iban",
                    "Provision IBAN (Owner Confirm)",
                    Btn::Ghost,
                    busy || !tor_ready || !connected || m.source_addr_draft.trim().is_empty(),
                    cx.listener(|this, _, _, cx| this.monerium_provision_iban_action(cx)),
                ),
            ),
        );
        rows.push(pf_row(
            "Self-Custody Wallet (EIP-4361 SIWE) & IBAN",
            "Sign Monerium's ownership proof in your wallet or Safe; Cloak never signs silently.",
            siwe_btns,
            cx,
        ));
        if let Some(inp) = &m.inputs {
            rows.push(input_strip(
                UiSurface::bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-source-addr-in", 240., &inp.source_addr))
                    .child(inp_field("monerium-siwe-sig-in", 220., &inp.siwe_sig)),
            ));
        }
        if let Some(ref ch) = m.pending_siwe {
            rows.push(readout_row(
                "monerium-siwe-ownership",
                "Monerium Ownership Message (sign with EIP-191 / Safe)",
                &ch.ownership_message,
                format!("Ownership digest {}", ch.ownership_eip191_digest_hex),
                cx,
            ));
            rows.push(Row::selectable(
                "monerium-siwe-challenge",
                "EIP-4361 SIWE Challenge",
                format!("{}\nDigest: {}", ch.siwe_message, ch.siwe_eip191_digest_hex),
                true,
                copy_btn("monerium-copy-ownership", ch.ownership_message.clone(), cx),
                cx,
            ));
        }
        if let Some(s) = snap {
            for (idx, iban) in s.journal.ibans.iter().enumerate() {
                let disp = mask_if_shielded(&format_iban_display(&iban.iban), hidden);
                let bic = if iban.bic.is_empty() {
                    "SEPA".into()
                } else {
                    format!("BIC {}", sanitize_untrusted(&iban.bic))
                };
                rows.push(Row::selectable(
                    format!("monerium-iban-{idx}"),
                    format!("Dedicated IBAN · {} ({})", iban.chain, iban.state),
                    format!(
                        "{disp} · {bic} · {}",
                        Format::middle_truncate(&iban.address, 14)
                    ),
                    true,
                    copy_btn(format!("monerium-copy-iban-{idx}"), iban.iban.clone(), cx),
                    cx,
                ));
            }
        }

        // Section 3: Pending MCP Drafts (draft-only; human owner must review & sign)
        if let Some(s) = snap {
            for draft in s.journal.drafts.iter().filter(|d| {
                d.status == cloak_core::monerium::MoneriumProposalStatus::PendingOwnerApproval
            }) {
                let d_load = draft.clone();
                let d_id = draft.draft_id.clone();
                let acts = Btn::pair(
                    Btn::of(
                        format!("monerium-load-draft-{}", draft.draft_id),
                        "Load into Review",
                        Btn::Primary,
                        locked_or_off,
                        cx.listener(move |this, _, w, cx| {
                            ensure_monerium_inputs(w, cx, &this.window_id);
                            this.pf_update(cx, |s| {
                                s.monerium.load_draft_into_form(&d_load);
                                s.set_status("Loaded agent SEPA draft into review form.");
                            });
                        }),
                    ),
                    Btn::of(
                        format!("monerium-dismiss-draft-{}", draft.draft_id),
                        "Dismiss",
                        Btn::Ghost,
                        locked_or_off,
                        cx.listener(move |this, _, _, cx| {
                            this.monerium_dismiss_draft_action(d_id.clone(), cx);
                        }),
                    ),
                );
                rows.push(pf_row(
                    format!(
                        "Pending Agent Draft · {} → {}",
                        draft.preview.amount_eur_formatted,
                        sanitize_untrusted(&draft.recipient_name),
                    ),
                    format!(
                        "{} · {}",
                        draft.preview.recipient_iban_display,
                        sanitize_untrusted(&draft.rationale),
                    ),
                    acts,
                    cx,
                ));
            }
        }

        // Section 4: Outgoing EURe -> SEPA Instant transfer form & ERC-7730 Clear-Sign review
        let iban_valid = validate_and_normalize_iban(&m.recipient_iban_draft).is_ok();
        let amount_valid = parse_eur_to_cents(&m.eur_amount_draft).is_ok();
        let can_prepare = !locked_or_off
            && !busy
            && iban_valid
            && amount_valid
            && !m.source_addr_draft.trim().is_empty()
            && !m.recipient_name_draft.trim().is_empty();
        let form_hint = if !m.recipient_iban_draft.trim().is_empty() && !iban_valid {
            "IBAN failed local ISO 13616 MOD-97 check.".to_owned()
        } else if !m.eur_amount_draft.trim().is_empty() && !amount_valid {
            "Enter a positive EUR decimal with at most 2 decimals (e.g. 125.50).".to_owned()
        } else {
            "Stage a deterministic ERC-7730 clear-sign preview before signing or submitting."
                .to_owned()
        };
        let stage_btns = Btn::pair(
            Btn::of(
                "monerium-prepare-order",
                "Review Clear-Sign Order",
                Btn::Primary,
                !can_prepare,
                cx.listener(|this, _, _, cx| this.monerium_prepare_order_action(cx)),
            ),
            Btn::of(
                "monerium-clear-history",
                "Clear Displayed History",
                Btn::Ghost,
                locked_or_off || busy || snap.is_none_or(|s| s.journal.orders.is_empty()),
                cx.listener(|this, _, _, cx| this.monerium_clear_history_action(cx)),
            ),
        );
        rows.push(pf_row(
            "Outgoing EURe → SEPA Instant",
            form_hint,
            stage_btns,
            cx,
        ));

        if let Some(inp) = &m.inputs {
            rows.push(input_strip(
                UiSurface::bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-rec-name-in", 180., &inp.recipient_name))
                    .child(inp_field("monerium-rec-iban-in", 220., &inp.recipient_iban)),
            ));
            rows.push(input_strip(
                UiSurface::bar()
                    .w_full()
                    .gap_2()
                    .child(inp_field("monerium-eur-amt-in", 140., &inp.eur_amount))
                    .child(inp_field("monerium-memo-in", 220., &inp.memo)),
            ));
        }

        let notice = if !tor_ready {
            Some((
                NoticeTone::SecurityOrange,
                "Private Funds Mandatory Tor & All Modes Boundary",
                panel.policy.detail.clone(),
            ))
        } else {
            Some((
                NoticeTone::InfoBlue,
                "Monerium KYC-Linked IBAN Privacy Boundary",
                concat!(
                    "Traffic routes over Private Funds Tor (socks5h://). Monerium links a ",
                    "regulated SEPA IBAN to your chosen address — keep it separate from shielded pools."
                )
                .into(),
            ))
        };

        let mut stack = rail_stack(notice, metrics, "monerium-core-group", rows, cx);
        if let Some(ref prepared) = m.prepared_order {
            stack = stack.child(self.render_monerium_clear_sign_review(
                st,
                prepared,
                tor_ready
                    && connected
                    && (!prepared.intent.environment.is_production() || prod_unlocked),
                busy,
                cx,
            ));
        }
        stack
    }

    fn render_monerium_clear_sign_review(
        &self,
        st: &PrivateFundsUiState,
        prepared: &MoneriumPreparedOrder,
        can_submit_live: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let m = &st.monerium;
        let preview = &prepared.intent.preview;
        let binding = &prepared.intent.approval_binding;
        let mut review_rows: Vec<AnyElement> = preview
            .fields
            .iter()
            .map(|f| {
                Row::kv_sub(
                    f.label.clone(),
                    Format::pick(f.monospaced, "Verified exact value", "ERC-7730 field"),
                    f.value.clone(),
                    cx,
                )
            })
            .collect();
        review_rows.push(Row::selectable(
            "monerium-place-order-msg",
            "Canonical placeOrderMessage (sign via EIP-191 / Safe)",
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
        if let Some(inp) = &m.inputs {
            review_rows.push(input_strip(
                UiSurface::bar().w_full().gap_2().child(inp_field(
                    "monerium-order-sig-in",
                    280.,
                    &inp.order_sig,
                )),
            ));
        }
        let mut card = UiSurface::col().gap_2().child(
            UiSurface::bar()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(format!("ERC-7730 Clear-Sign Review · {}", preview.action)),
                )
                .child(StatusPill::label(
                    prepared.intent.environment.display_name(),
                    if prepared.intent.environment.is_production() {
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
            card = card.child(
                PostureBanner::new(tone, flag.title.clone())
                    .body(flag.detail.clone())
                    .render(cx),
            );
        }
        card = card
            .child(UiSurface::group_rows("monerium-clear-sign-fields", review_rows, cx))
            .child(UiSurface::checkbox(
                "monerium-ack-verified",
                "I verified the exact recipient name, IBAN, chain, and EUR amount.",
                m.review_verified_ack,
                busy,
                cx.listener(|t, chk, _, cx| {
                    t.pf_update(cx, |s| s.monerium.review_verified_ack = *chk);
                }),
            ))
            .when(preview.requires_risk_ack, |c| {
                c.child(UiSurface::checkbox(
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
                c.child(UiSurface::checkbox(
                    "monerium-ack-prod",
                    "I explicitly confirm sending real live EUR on Production mainnet.",
                    m.review_prod_ack,
                    busy,
                    cx.listener(|t, chk, _, cx| {
                        t.pf_update(cx, |s| s.monerium.review_prod_ack = *chk);
                    }),
                ))
            });
        let ready_to_send = can_submit_live
            && !busy
            && m.review_acks_satisfied()
            && !m.order_sig_draft.trim().is_empty();
        let actions = UiSurface::bar().justify_end().gap_2().child(Btn::pair(
            Btn::of(
                "monerium-cancel-review",
                "Cancel Review",
                Btn::Ghost,
                busy,
                cx.listener(|t, _, _, cx| {
                    t.pf_update(cx, |s| {
                        s.monerium.invalidate_staged_review();
                        s.set_status("Cancelled staged Monerium clear-sign review.");
                    });
                }),
            ),
            Btn::of(
                "monerium-approve-send",
                Format::pick(
                    busy,
                    "Verifying & Submitting…",
                    "Approve & Send SEPA Order (Owner Confirm)",
                ),
                Btn::Primary,
                !ready_to_send,
                cx.listener(|t, _, _, cx| t.monerium_execute_order_action(cx)),
            ),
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
