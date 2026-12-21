//! Native GPUI Private Funds Aztec + `zk.money` v6 + Oxide + Revolut zkTLS workspace.
//!
//! Enforces:
//! - Guided `AztecActionGraph` so humans & agents always see the exact current phase and blockers.
//! - Compile-locked mainnet guard (Testnet Alpha / Local Sandbox only until audited).
//! - Mandatory Private Funds Tor routing for Testnet & zk.money/Oxide L1 lookups.
//! - Real cryptographic zkTLS verification badge + OS owner presence + `ApprovalBindingV3`
//!   bound to live PXE settlement (zero unverified/mock settlements).
//! - Generation tokens on every async op and unconditional secret wipe on lock/offline/rail switch.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use cloak_core::aztec::{
    AZTEC_MAINNET_AUDITED, AztecActionState, AztecFiatCurrency, AztecNetwork, AztecTargetAsset,
    AztecZkTlsAction, AztecZkTlsCreateRequest, AztecZkTlsScheme, AztecZkTlsStatus,
    ZERO_AZTEC_FINGERPRINT, ZkMoneyFundingAsset, ZkMoneyFundingQuote, ZkMoneyHandleLookup,
    ZkMoneyInspectedLink, ZkMoneyProfile,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{AztecSendRequest, AztecServiceSnapshot};
use cloak_ui_kit::{
    Btn, NoticeTone, QrMatrix, act_btn, banner, btn, btn_pair, encode_qr, grouped_rows,
    middle_truncate, pick, quiet_value, status_pill, wrap_bar,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{
    qr_detail_row, readout_row, spawn_bg_fenced, spawn_owner_presence_op, wipe_secret_string,
};
use crate::workspace::WorkspaceWindow;

use super::models::mask_if_shielded;
use super::rail_panels::{RailPanel, rail_stack};
use super::shell::{choice_bar, input_strip, pf_row};
use super::state::{
    PrivateFundsUiRegistry, PrivateFundsUiState, ensure_window_eviction, update_window_state,
    with_window_state,
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum AztecWorkspaceTab {
    #[default]
    Overview,
    ZkMoney,
    BridgeAndAuth,
    RevolutZkTls,
}

impl AztecWorkspaceTab {
    pub const ALL: &'static [(Self, &'static str)] = &[
        (Self::Overview, "Overview & Send"),
        (Self::ZkMoney, "zk.money & Oxide"),
        (Self::BridgeAndAuth, "Bridge & AuthWit"),
        (Self::RevolutZkTls, "Revolut → zkTLS"),
    ];
}

#[derive(Clone)]
pub(super) struct AztecInputs {
    pub send_recipient: Entity<InputState>,
    pub send_token: Entity<InputState>,
    pub send_amount: Entity<InputState>,
    pub send_memo: Entity<InputState>,
    pub handle_query: Entity<InputState>,
    pub fund_amount: Entity<InputState>,
    pub link_url: Entity<InputState>,
    pub req_tag: Entity<InputState>,
    pub req_amount: Entity<InputState>,
    pub bridge_amount: Entity<InputState>,
    pub authwit_caller: Entity<InputState>,
    pub authwit_action: Entity<InputState>,
    pub backup_path: Entity<InputState>,
    pub backup_passphrase: Entity<InputState>,
    pub revolut_amount: Entity<InputState>,
    pub revolut_revtag: Entity<InputState>,
    pub revolut_memo: Entity<InputState>,
}

#[derive(Clone)]
pub(super) struct AztecUiState {
    pub tab: AztecWorkspaceTab,
    pub network: AztecNetwork,
    pub funding_asset: ZkMoneyFundingAsset,
    pub fiat_currency: AztecFiatCurrency,
    pub zktls_scheme: AztecZkTlsScheme,
    pub snapshot: Option<AztecServiceSnapshot>,
    pub snapshot_loaded: bool,
    pub busy_gen: Option<u64>,
    pub handle_lookup: Option<ZkMoneyHandleLookup>,
    pub funding_quote: Option<ZkMoneyFundingQuote>,
    pub inspected_link: Option<ZkMoneyInspectedLink>,
    pub generated_request_link: Option<String>,
    pub active_handoff_qr: Option<(String, String, Option<Arc<QrMatrix>>)>,
    pub send_recipient_draft: String,
    pub send_token_draft: String,
    pub send_amount_draft: String,
    pub send_memo_draft: String,
    pub handle_query_draft: String,
    pub fund_amount_draft: String,
    pub link_url_draft: String,
    pub req_tag_draft: String,
    pub req_amount_draft: String,
    pub bridge_amount_draft: String,
    pub authwit_caller_draft: String,
    pub authwit_action_draft: String,
    pub backup_path_draft: String,
    pub backup_passphrase_draft: String,
    pub revolut_amount_draft: String,
    pub revolut_revtag_draft: String,
    pub revolut_memo_draft: String,
    pub inputs: Option<AztecInputs>,
    pub pending_sync_inputs: bool,
}

impl Default for AztecUiState {
    fn default() -> Self {
        Self {
            tab: AztecWorkspaceTab::Overview,
            network: AztecNetwork::Testnet,
            funding_asset: ZkMoneyFundingAsset::Dai,
            fiat_currency: AztecFiatCurrency::Eur,
            zktls_scheme: AztecZkTlsScheme::PeerTeeNitroV3,
            snapshot: None,
            snapshot_loaded: false,
            busy_gen: None,
            handle_lookup: None,
            funding_quote: None,
            inspected_link: None,
            generated_request_link: None,
            active_handoff_qr: None,
            send_recipient_draft: String::new(),
            send_token_draft: ZkMoneyProfile::DAI_L2_ADDRESS.to_owned(),
            send_amount_draft: String::new(),
            send_memo_draft: String::new(),
            handle_query_draft: String::new(),
            fund_amount_draft: "250".into(),
            link_url_draft: String::new(),
            req_tag_draft: String::new(),
            req_amount_draft: "25".into(),
            bridge_amount_draft: "100".into(),
            authwit_caller_draft: String::new(),
            authwit_action_draft: "transfer_in_private".into(),
            backup_path_draft: String::new(),
            backup_passphrase_draft: String::new(),
            revolut_amount_draft: "50.00".into(),
            revolut_revtag_draft: String::new(),
            revolut_memo_draft: String::new(),
            inputs: None,
            pending_sync_inputs: false,
        }
    }
}

impl Drop for AztecUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl AztecUiState {
    pub(super) fn cancel_in_flight(&mut self) {
        self.busy_gen = None;
    }

    pub(super) fn clear_secrets(&mut self) {
        if !self.backup_passphrase_draft.is_empty() {
            wipe_secret_string(&mut self.backup_passphrase_draft);
            self.pending_sync_inputs = true;
        }
        self.active_handoff_qr = None;
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.clear_secrets();
        if hard {
            self.snapshot = None;
            self.snapshot_loaded = false;
            self.handle_lookup = None;
            self.funding_quote = None;
            self.inspected_link = None;
            self.generated_request_link = None;
            self.send_amount_draft.clear();
            self.send_memo_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn select_network(&mut self, net: AztecNetwork) {
        if self.network != net && net.is_mainnet_allowed() {
            self.network = net;
            self.snapshot = None;
            self.snapshot_loaded = false;
            self.busy_gen = None;
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: AztecServiceSnapshot) {
        if snap.network == self.network {
            self.snapshot = Some(snap);
            self.snapshot_loaded = true;
        }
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
        let inputs = AztecInputs {
            send_recipient: mk(
                "Aztec 0x address or name.zk.money…",
                &self.send_recipient_draft,
                128,
                false,
            ),
            send_token: mk(
                "Shielded token address (0x…)",
                &self.send_token_draft,
                80,
                false,
            ),
            send_amount: mk(
                "Atomic amount (e.g. 1000000)",
                &self.send_amount_draft,
                48,
                false,
            ),
            send_memo: mk("Optional private memo…", &self.send_memo_draft, 140, false),
            handle_query: mk(
                "Handle (e.g. alice.zk.money)…",
                &self.handle_query_draft,
                64,
                false,
            ),
            fund_amount: mk("Amount (e.g. 250.00)", &self.fund_amount_draft, 32, false),
            link_url: mk(
                "https://wallet.zk.money/request#… or /paylink#…",
                &self.link_url_draft,
                2_048,
                false,
            ),
            req_tag: mk("Your tag (e.g. alice)…", &self.req_tag_draft, 48, false),
            req_amount: mk("DAI amount (e.g. 25)", &self.req_amount_draft, 32, false),
            bridge_amount: mk(
                "Deposit atomic amount…",
                &self.bridge_amount_draft,
                48,
                false,
            ),
            authwit_caller: mk(
                "Authorized caller 0x…",
                &self.authwit_caller_draft,
                80,
                false,
            ),
            authwit_action: mk(
                "Action label (e.g. transfer_in_private)",
                &self.authwit_action_draft,
                80,
                false,
            ),
            backup_path: mk(
                "Path to .cloakaztec file…",
                &self.backup_path_draft,
                512,
                false,
            ),
            backup_passphrase: mk(
                "Backup passphrase (>= 12 chars)…",
                &self.backup_passphrase_draft,
                256,
                true,
            ),
            revolut_amount: mk(
                "Fiat amount (e.g. 50.00)",
                &self.revolut_amount_draft,
                24,
                false,
            ),
            revolut_revtag: mk(
                "Optional @revtag (no IBAN/name)…",
                &self.revolut_revtag_draft,
                36,
                false,
            ),
            revolut_memo: mk(
                "Optional short memo tag…",
                &self.revolut_memo_draft,
                64,
                false,
            ),
        };
        let mut sub = |ent: &Entity<InputState>, f: fn(&mut AztecUiState, String)| {
            let (w, weak) = (wid.clone(), weak_win.clone());
            cx.subscribe(ent, move |st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    update_window_state(cx, &w, |s| f(&mut s.aztec, v));
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            })
        };
        let subs = vec![
            sub(&inputs.send_recipient, |a, v| a.send_recipient_draft = v),
            sub(&inputs.send_token, |a, v| a.send_token_draft = v),
            sub(&inputs.send_amount, |a, v| a.send_amount_draft = v),
            sub(&inputs.send_memo, |a, v| a.send_memo_draft = v),
            sub(&inputs.handle_query, |a, v| a.handle_query_draft = v),
            sub(&inputs.fund_amount, |a, v| a.fund_amount_draft = v),
            sub(&inputs.link_url, |a, v| a.link_url_draft = v),
            sub(&inputs.req_tag, |a, v| a.req_tag_draft = v),
            sub(&inputs.req_amount, |a, v| a.req_amount_draft = v),
            sub(&inputs.bridge_amount, |a, v| a.bridge_amount_draft = v),
            sub(&inputs.authwit_caller, |a, v| a.authwit_caller_draft = v),
            sub(&inputs.authwit_action, |a, v| a.authwit_action_draft = v),
            sub(&inputs.backup_path, |a, v| a.backup_path_draft = v),
            sub(&inputs.backup_passphrase, |a, mut v| {
                wipe_secret_string(&mut a.backup_passphrase_draft);
                a.backup_passphrase_draft = v.chars().take(256).collect();
                wipe_secret_string(&mut v);
            }),
            sub(&inputs.revolut_amount, |a, v| a.revolut_amount_draft = v),
            sub(&inputs.revolut_revtag, |a, v| a.revolut_revtag_draft = v),
            sub(&inputs.revolut_memo, |a, v| a.revolut_memo_draft = v),
        ];
        self.inputs = Some(inputs);
        subs
    }
}

pub(super) fn ensure_aztec_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    ensure_window_eviction(window_id, window, cx);
    let weak = cx.weak_entity();
    cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
        let st = reg.0.entry_mut(window_id);
        if st.aztec.backup_path_draft.trim().is_empty() {
            st.aztec.backup_path_draft = "aztec-wallet.cloakaztec".into();
        }
        if st.aztec.inputs.is_none() {
            let subs = st
                .aztec
                .create_inputs(window, cx, window_id.to_owned(), weak);
            reg.0.extend_subscriptions(window_id, subs);
        }
    });
}

pub(super) fn sync_aztec_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    let pairs = with_window_state(cx, window_id, |s| {
        s.aztec.pending_sync_inputs = false;
        let i = s.aztec.inputs.as_ref()?;
        Some(
            [
                (&i.send_recipient, &s.aztec.send_recipient_draft),
                (&i.send_token, &s.aztec.send_token_draft),
                (&i.send_amount, &s.aztec.send_amount_draft),
                (&i.send_memo, &s.aztec.send_memo_draft),
                (&i.handle_query, &s.aztec.handle_query_draft),
                (&i.fund_amount, &s.aztec.fund_amount_draft),
                (&i.link_url, &s.aztec.link_url_draft),
                (&i.req_tag, &s.aztec.req_tag_draft),
                (&i.req_amount, &s.aztec.req_amount_draft),
                (&i.bridge_amount, &s.aztec.bridge_amount_draft),
                (&i.authwit_caller, &s.aztec.authwit_caller_draft),
                (&i.authwit_action, &s.aztec.authwit_action_draft),
                (&i.backup_path, &s.aztec.backup_path_draft),
                (&i.backup_passphrase, &s.aztec.backup_passphrase_draft),
                (&i.revolut_amount, &s.aztec.revolut_amount_draft),
                (&i.revolut_revtag, &s.aztec.revolut_revtag_draft),
                (&i.revolut_memo, &s.aztec.revolut_memo_draft),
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

fn inp(id: &'static str, min_w: f32, state: &Entity<InputState>) -> Div {
    div()
        .flex_1()
        .min_w(px(min_w))
        .child(Input::new(state).id(id))
}

fn finish_aztec_op(s: &mut PrivateFundsUiState, seq: u64, ui_gen: u64, live_ok: bool) -> bool {
    s.aztec.busy_gen.take_if(|id| *id == seq).is_some() && live_ok && s.ui_generation == ui_gen
}

fn parse_minor_cents(raw: &str) -> Result<i64, String> {
    let t = raw.trim();
    let (w, f) = match t.split_once('.') {
        Some((a, b)) => (a, b),
        None => (t, "00"),
    };
    if w.is_empty()
        || !w.bytes().all(|b| b.is_ascii_digit())
        || !f.bytes().all(|b| b.is_ascii_digit())
        || f.len() > 2
    {
        return Err("Enter a valid fiat amount with up to 2 decimal places (e.g. 50.00).".into());
    }
    let whole: i64 = w.parse().map_err(|_| "Amount out of range.")?;
    let cents: i64 = format!("{f:0<2}").parse().map_err(|_| "Invalid cents.")?;
    whole
        .checked_mul(100)
        .and_then(|v| v.checked_add(cents))
        .ok_or_else(|| "Amount overflow.".into())
}

impl WorkspaceWindow {
    fn aztec_refresh_snapshot(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (net, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            (s.aztec.network, s.ui_generation, seq)
        });
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, false),
            move |svc| svc.aztec_snapshot(net),
            move |this, snap, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if finish_aztec_op(s, seq, ui_gen, live_ok) {
                        s.aztec.apply_snapshot(snap);
                    }
                });
            },
        );
    }

    fn aztec_run_bg_snap(
        &self,
        require_tor: bool,
        ok_msg: &'static str,
        work: impl FnOnce(
            cloak_desktop_service::DesktopService,
            AztecNetwork,
        ) -> Result<AztecServiceSnapshot, cloak_desktop_service::ServiceError>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (net, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            (s.aztec.network, s.ui_generation, seq)
        });
        let tor_needed = require_tor && net == AztecNetwork::Testnet;
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, tor_needed),
            move |svc| work(svc, net),
            move |this, res, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_aztec_op(s, seq, ui_gen, live_ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.aztec.apply_snapshot(snap);
                            s.set_status(ok_msg);
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                this.refresh_private_rails_runtime_status(cx);
            },
        );
    }

    fn aztec_send_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (req, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            let memo = s.aztec.send_memo_draft.trim().to_owned();
            (
                AztecSendRequest {
                    network: s.aztec.network,
                    recipient: s.aztec.send_recipient_draft.trim().to_owned(),
                    token_address: s.aztec.send_token_draft.trim().to_owned(),
                    amount_atomic: s.aztec.send_amount_draft.trim().to_owned(),
                    memo: (!memo.is_empty()).then_some(memo),
                },
                s.ui_generation,
                seq,
            )
        });
        if req.recipient.is_empty() || req.amount_atomic.is_empty() {
            return self.pf_update(cx, |s| {
                s.aztec.busy_gen = None;
                s.set_error(
                    "Enter a recipient address (or resolved zk.money handle) and atomic amount.",
                );
            });
        }
        let tor_req = req.network == AztecNetwork::Testnet;
        let prompt = format!(
            "Authorize Aztec shielded transfer of {} atomic units to {}",
            req.amount_atomic,
            middle_truncate(&req.recipient, 22)
        );
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            (live.service_generation, live.policy_epoch, tor_req),
            move |this, msg, ok, cx| {
                this.pf_update(cx, |s| {
                    if finish_aztec_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |this, _, cx| {
                with_window_state(cx, &this.window_id, |s| {
                    s.aztec.busy_gen == Some(seq) && s.ui_generation == ui_gen
                })
            },
            move |svc, pres| svc.aztec_send_shielded(&req, &pres),
            move |this, res, ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_aztec_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.aztec.send_amount_draft.clear();
                            s.aztec.send_memo_draft.clear();
                            s.aztec.pending_sync_inputs = true;
                            s.aztec.apply_snapshot(snap);
                            s.set_status("Submitted shielded Aztec transfer over Tor.");
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn aztec_resolve_handle_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (query, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            (
                s.aztec.handle_query_draft.trim().to_owned(),
                s.ui_generation,
                seq,
            )
        });
        if query.is_empty() {
            return self.pf_update(cx, |s| {
                s.aztec.busy_gen = None;
                s.set_error("Enter a yourname.zk.money handle to resolve.");
            });
        }
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, true),
            move |svc| svc.aztec_resolve_zkmoney_handle(&query),
            move |this, res, ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_aztec_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(lookup) => {
                            if let ZkMoneyHandleLookup::Resolved { ref l2_address, .. } = lookup {
                                s.aztec.send_recipient_draft = l2_address.clone();
                                s.aztec.pending_sync_inputs = true;
                            }
                            s.aztec.handle_lookup = Some(lookup);
                            s.set_status("Resolved zk.money handle on Ethereum L1 over Tor.");
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn aztec_verify_oxide_action(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            (s.ui_generation, seq)
        });
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, true),
            move |svc| svc.aztec_verify_oxide_enclave(),
            move |this, res, ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_aztec_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(ver) => {
                            if let Some(ref mut snap) = s.aztec.snapshot {
                                snap.oxide = Some(ver.clone());
                            }
                            s.set_status(if ver.pcr0_matches_on_chain {
                                "Oxide AWS Nitro Enclave PCR0 verified on Ethereum L1 over Tor."
                            } else {
                                "Warning: Onchain Oxide PCR0 does not match pinned v6 release hash!"
                            });
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    fn aztec_create_revolut_handoff_action(&self, cx: &mut Context<Self>) {
        let (net, curr, scheme, amt_raw, revtag_raw, memo_raw) =
            with_window_state(cx, &self.window_id, |s| {
                (
                    s.aztec.network,
                    s.aztec.fiat_currency,
                    s.aztec.zktls_scheme,
                    s.aztec.revolut_amount_draft.clone(),
                    s.aztec.revolut_revtag_draft.trim().to_owned(),
                    s.aztec.revolut_memo_draft.trim().to_owned(),
                )
            });
        let minor = match parse_minor_cents(&amt_raw) {
            Ok(v) => v,
            Err(e) => return self.pf_update(cx, |s| s.set_error(e)),
        };
        let req = AztecZkTlsCreateRequest {
            action: AztecZkTlsAction::Fund,
            fiat_currency: curr,
            fiat_amount_minor: minor,
            target_asset: AztecTargetAsset::Oxdai,
            network: net.wire_name().into(),
            zk_tls_scheme: scheme,
            revolut_revtag: (!revtag_raw.is_empty()).then_some(revtag_raw),
            memo_tag: (!memo_raw.is_empty()).then_some(memo_raw),
        };
        let fp = self
            .regents_view(cx)
            .read(cx)
            .companion
            .data
            .fingerprint
            .clone()
            .unwrap_or_else(|| ZERO_AZTEC_FINGERPRINT.to_owned());
        match self.service.aztec_create_handoff(&req, &fp) {
            Ok(sess) => {
                let qr_url = sess.qr_url.clone().unwrap_or_default();
                let qr_mat = (!qr_url.is_empty())
                    .then(|| encode_qr(qr_url.as_bytes()))
                    .flatten();
                let sid = sess.session_id.clone();
                self.pf_update(cx, |s| {
                    s.aztec.active_handoff_qr = Some((sid.clone(), qr_url, qr_mat));
                    s.set_status(format!(
                        "Created PII-scrubbed Revolut → zkTLS handoff {} ({}). Scan with Regents Mobile.",
                        middle_truncate(&sid, 14),
                        sess.expected_amount_display
                    ));
                });
                self.aztec_refresh_snapshot(cx);
            }
            Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
        }
    }

    fn aztec_approve_handoff_action(&self, session_id: String, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (ui_gen, seq, needs_tor) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            (
                s.ui_generation,
                seq,
                s.aztec.network == AztecNetwork::Testnet,
            )
        });
        let sid_prompt = middle_truncate(&session_id, 18);
        spawn_owner_presence_op(
            cx,
            &self.service,
            format!(
                "Approve the Revolut handoff {sid_prompt} and prepare its Aztec deposit for a separate claim"
            ),
            (live.service_generation, live.policy_epoch, needs_tor),
            move |this, msg, ok, cx| {
                this.pf_update(cx, |s| {
                    if finish_aztec_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |this, _, cx| {
                with_window_state(cx, &this.window_id, |s| {
                    s.aztec.busy_gen == Some(seq) && s.ui_generation == ui_gen
                })
            },
            move |svc, pres| svc.aztec_approve_and_settle_handoff(&session_id, &pres),
            move |this, res, ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_aztec_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(done) if done.can_claim() => {
                            s.set_status("Deposit prepared. Claim it on Aztec to finish.")
                        }
                        Ok(_) => {
                            s.set_status("Preparation is unconfirmed. Check the original handoff.")
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                this.aztec_refresh_snapshot(cx);
            },
        );
    }

    fn aztec_backup_action(&self, restore: bool, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (net, path_raw, mut pass, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            let p = std::mem::take(&mut s.aztec.backup_passphrase_draft);
            s.aztec.pending_sync_inputs = true;
            (
                s.aztec.network,
                s.aztec.backup_path_draft.trim().to_owned(),
                p,
                s.ui_generation,
                seq,
            )
        });
        if pass.len() < 12 {
            wipe_secret_string(&mut pass);
            return self.pf_update(cx, |s| {
                s.aztec.busy_gen = None;
                s.set_error("Backup passphrase must be at least 12 characters.");
            });
        }
        let target = if PathBuf::from(&path_raw).is_absolute() {
            PathBuf::from(&path_raw)
        } else {
            self.service
                .data_dir()
                .join("aztec")
                .join(if path_raw.is_empty() {
                    "aztec-wallet.cloakaztec"
                } else {
                    &path_raw
                })
        };
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, false),
            move |svc| {
                let res = if restore {
                    svc.aztec_restore_backup(net, &pass, &target)
                        .map(|snap| (Some(snap), target))
                } else {
                    svc.aztec_export_backup(net, &pass, &target)
                        .map(|p| (None, p))
                };
                wipe_secret_string(&mut pass);
                res
            },
            move |this, res, ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_aztec_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok((Some(snap), p)) => {
                            s.aztec.apply_snapshot(snap);
                            s.set_status(format!("Restored Aztec backup from {}.", p.display()));
                        }
                        Ok((None, p)) => s.set_status(format!(
                            "Exported encrypted 0600 .cloakaztec backup to {}.",
                            p.display()
                        )),
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
            },
        );
    }

    pub(super) fn panel_aztec_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (st, sess) = (panel.state, panel.session);
        let a = &st.aztec;
        if !a.snapshot_loaded && a.busy_gen.is_none() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| this.aztec_refresh_snapshot(cx));
            });
        }
        let snap = a.snapshot.as_ref();
        let busy = a.busy_gen.is_some();
        let online_unlocked = !sess.locked
            && !sess.offline_session_enforced
            && sess.security_profile != SecurityProfile::LocalOnly;
        let tor_ready = online_unlocked && sess.tor_available;
        let can_net = match a.network {
            AztecNetwork::Sandbox => !sess.locked && !sess.offline_session_enforced,
            AztecNetwork::Testnet => tor_ready,
            AztecNetwork::Mainnet => false,
        };
        let helper_ready = snap.is_some_and(|s| s.helper_staged) || st.preview.aztec_pack_installed;
        let account_open = snap.is_some_and(|s| s.account_open);
        let has_wallet = snap.is_some_and(|s| s.has_wallet);
        let needs_reconcile = snap.is_some_and(|s| s.needs_reconcile);
        let hidden = st.privacy_shield_hidden;

        let tab_bar = choice_bar(
            "aztec-tab",
            a.tab,
            AztecWorkspaceTab::ALL,
            &self.window_id,
            |s, tab| s.aztec.tab = tab,
            cx,
        );
        let net_bar = choice_bar(
            "aztec-net",
            a.network,
            &[
                (AztecNetwork::Testnet, "Testnet Alpha"),
                (AztecNetwork::Sandbox, "Local Sandbox"),
            ],
            &self.window_id,
            |s, net| s.aztec.select_network(net),
            cx,
        );

        let mut top_rows = vec![self.rail_runtime_status_row(st, cx)];
        if let Some(s) = snap {
            let g = &s.action_graph;
            let tone = match g.phase_tone.as_str() {
                "positive" => NoticeTone::LiveGreen,
                "warning" => NoticeTone::SecurityOrange,
                _ => NoticeTone::InfoBlue,
            };
            top_rows.push(
                banner(
                    tone,
                    format!("Next Step · {} — {}", g.phase_title, g.recommended_title),
                    format!("{} ({})", g.recommended_summary, g.recommended_cta),
                    cx,
                )
                .into_any_element(),
            );
            let blocked: Vec<String> = g
                .nodes
                .iter()
                .filter(|n| n.state == AztecActionState::Blocked)
                .take(3)
                .map(|n| format!("{}: {}", n.title, n.unblock_hint))
                .collect();
            if !blocked.is_empty() {
                top_rows.push(
                    readout_row(
                        "aztec-action-graph-blockers",
                        "Guided Action Graph (Blocked Actions)",
                        blocked.join("\n"),
                        "Human + Agent",
                        cx,
                    )
                    .into_any_element(),
                );
            }
        }
        top_rows.push(pf_row(
            "Network & Prover Pack (anon_funds_aztec)",
            format!(
                "Active: {} · Helper {} · Tor {}",
                a.network.label(),
                pick(helper_ready, "Staged", "Missing"),
                pick(sess.tor_available, "Connected", "Offline")
            ),
            wrap_bar().child(net_bar).child(self.verify_button(
                "aztec-check-pack",
                ("Pack Verified", "Verify Prover Pack"),
                (helper_ready, Btn::Ghost, !panel.policy.network_allowed),
                |t| t.verify_pack("anon_funds_aztec"),
                |s, ok| s.preview.aztec_pack_installed = ok,
                cx,
            )),
            cx,
        ));

        let ensure_btn = |id: &'static str, lbl: &'static str, cx: &Context<Self>| {
            act_btn(
                id,
                lbl,
                Btn::Ghost,
                cx.listener(|this, _, w, cx| {
                    ensure_aztec_inputs(w, cx, &this.window_id);
                    cx.notify();
                }),
            )
        };

        let body: AnyElement = match a.tab {
            AztecWorkspaceTab::Overview => {
                let mut rows = Vec::new();
                let acct_sub = match snap.and_then(|s| s.account_address.as_deref()) {
                    Some(addr) => format!(
                        "{} · {} · Block {}",
                        middle_truncate(addr, 24),
                        snap.and_then(|s| s.account_type.as_deref())
                            .unwrap_or("schnorr"),
                        snap.map_or(0, |s| s.synced_block)
                    ),
                    None if has_wallet => {
                        "Encrypted SQLCipher Aztec wallet on disk (locked).".into()
                    }
                    None => "No Aztec account created yet on this network.".into(),
                };
                let acct_acts = wrap_bar()
                    .child(btn(
                        "aztec-create-schnorr",
                        pick(busy, "Working…", "Create Account"),
                        Btn::Primary,
                        busy || sess.locked || !helper_ready || account_open,
                        cx.listener(|t, _, _, cx| {
                            t.aztec_run_bg_snap(
                                false,
                                "Created Aztec Schnorr account in isolated helper.",
                                |svc, net| svc.aztec_create_account(net, "schnorr"),
                                cx,
                            );
                        }),
                    ))
                    .child(btn(
                        "aztec-unlock",
                        "Unlock",
                        Btn::Ghost,
                        busy || sess.locked || !helper_ready || !has_wallet || account_open,
                        cx.listener(|t, _, _, cx| {
                            t.aztec_run_bg_snap(
                                false,
                                "Unlocked Aztec account.",
                                |svc, net| svc.aztec_open_account(net),
                                cx,
                            );
                        }),
                    ))
                    .child(btn(
                        "aztec-sync",
                        "Sync Notes",
                        Btn::Ghost,
                        busy || !can_net || !account_open,
                        cx.listener(|t, _, _, cx| {
                            t.aztec_run_bg_snap(
                                true,
                                "Synced Aztec PXE notes and shielded balances.",
                                |svc, net| svc.aztec_sync_and_balances(net),
                                cx,
                            );
                        }),
                    ))
                    .when(needs_reconcile, |r| {
                        r.child(btn(
                            "aztec-reconcile",
                            "Reconcile",
                            Btn::Primary,
                            busy || !can_net || !account_open,
                            cx.listener(|t, _, _, cx| {
                                t.aztec_run_bg_snap(
                                    true,
                                    "Reconciled pending Aztec transactions.",
                                    |svc, net| svc.aztec_reconcile(net),
                                    cx,
                                );
                            }),
                        ))
                    })
                    .when(account_open, |r| {
                        r.child(btn(
                            "aztec-lock",
                            "Lock",
                            Btn::Ghost,
                            busy,
                            cx.listener(|t, _, _, cx| {
                                let net = with_window_state(cx, &t.window_id, |s| s.aztec.network);
                                let snap = t.service.aztec_lock_account(net);
                                t.pf_update(cx, |s| {
                                    s.aztec.apply_snapshot(snap);
                                    s.set_status("Locked Aztec helper and cleared volatile state.");
                                });
                            }),
                        ))
                    });
                rows.push(pf_row("Aztec Custody Account", acct_sub, acct_acts, cx));

                if let Some(s) = snap {
                    if s.balances.is_empty() {
                        rows.push(
                            quiet_value("No shielded token balances synced yet.", cx)
                                .into_any_element(),
                        );
                    } else {
                        for b in &s.balances {
                            let val = mask_if_shielded(
                                &format!("{} atomic ({})", b.balance_atomic, b.symbol),
                                hidden,
                            );
                            rows.push(
                                readout_row(
                                    format!("aztec-bal-{}", b.symbol),
                                    format!("Shielded {}", b.symbol),
                                    middle_truncate(&b.contract_address, 26),
                                    val,
                                    cx,
                                )
                                .into_any_element(),
                            );
                        }
                    }
                }

                if let Some(ref inputs) = a.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-send-recip", 210.0, &inputs.send_recipient))
                            .child(inp("aztec-send-amt", 130.0, &inputs.send_amount))
                            .child(inp("aztec-send-tok", 180.0, &inputs.send_token))
                            .child(inp("aztec-send-memo", 150.0, &inputs.send_memo))
                            .child(btn(
                                "aztec-send-submit",
                                pick(busy, "Proving…", "Send Shielded (OS Presence)"),
                                Btn::Primary,
                                busy || !can_net || !account_open || needs_reconcile,
                                cx.listener(|t, _, _, cx| t.aztec_send_action(cx)),
                            )),
                    ));
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-bkp-path", 200.0, &inputs.backup_path))
                            .child(inp("aztec-bkp-pass", 200.0, &inputs.backup_passphrase))
                            .child(btn_pair(
                                btn(
                                    "aztec-export-bkp",
                                    "Export 0600 .cloakaztec",
                                    Btn::Ghost,
                                    busy || sess.locked || !account_open,
                                    cx.listener(|t, _, _, cx| t.aztec_backup_action(false, cx)),
                                ),
                                btn(
                                    "aztec-restore-bkp",
                                    "Restore .cloakaztec",
                                    Btn::Ghost,
                                    busy || sess.locked || !helper_ready,
                                    cx.listener(|t, _, _, cx| t.aztec_backup_action(true, cx)),
                                ),
                            )),
                    ));
                } else {
                    rows.push(pf_row(
                        "Send Shielded & Encrypted Backup",
                        "Initialize Aztec inputs to send notes or export/restore 0600 .cloakaztec backups.",
                        ensure_btn("aztec-init-inputs", "Open Send & Backup Form", cx),
                        cx,
                    ));
                }
                grouped_rows("aztec-overview-group", rows, cx).into_any_element()
            }
            AztecWorkspaceTab::ZkMoney => {
                let mut rows = Vec::new();
                let oxide_label = match snap.and_then(|s| s.oxide.as_ref()) {
                    Some(o) if o.pcr0_matches_on_chain => format!(
                        "Verified PCR0 {} · Rollup {}",
                        middle_truncate(&o.on_chain_pcr0_hash_hex, 18),
                        o.portal_rollup_version
                            .map_or_else(|| "?".into(), |v| v.to_string())
                    ),
                    Some(o) => format!(
                        "PCR0 MISMATCH ({})",
                        middle_truncate(&o.on_chain_pcr0_hash_hex, 18)
                    ),
                    None => {
                        "Not verified yet · Checks Ethereum L1 TeeRegistry & DAI Portal over Tor."
                            .into()
                    }
                };
                rows.push(pf_row(
                    "Oxide AWS Nitro Enclave Attestation (PCR0)",
                    oxide_label,
                    btn(
                        "aztec-verify-oxide",
                        pick(busy, "Verifying…", "Verify Oxide PCR0"),
                        Btn::Primary,
                        busy || !tor_ready,
                        cx.listener(|t, _, _, cx| t.aztec_verify_oxide_action(cx)),
                    ),
                    cx,
                ));
                let asset_bar = choice_bar(
                    "aztec-fund-asset",
                    a.funding_asset,
                    &[
                        (ZkMoneyFundingAsset::Dai, "DAI"),
                        (ZkMoneyFundingAsset::Usdc, "USDC"),
                        (ZkMoneyFundingAsset::Usdt, "USDT"),
                    ],
                    &self.window_id,
                    |s, ast| s.aztec.funding_asset = ast,
                    cx,
                );
                if let Some(ref inputs) = a.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-handle-q", 220.0, &inputs.handle_query))
                            .child(btn(
                                "aztec-resolve-handle",
                                "Resolve name.zk.money",
                                Btn::Primary,
                                busy || !tor_ready,
                                cx.listener(|t, _, _, cx| t.aztec_resolve_handle_action(cx)),
                            )),
                    ));
                    if let Some(ref lk) = a.handle_lookup {
                        let (title, detail) = match lk {
                            ZkMoneyHandleLookup::Available {
                                handle,
                                name_hash_hex,
                                ..
                            } => (
                                format!("{handle} — Available"),
                                format!("ENS node {}", middle_truncate(name_hash_hex, 22)),
                            ),
                            ZkMoneyHandleLookup::ClaimedUnregistered {
                                handle,
                                l1_oxide_account,
                                ..
                            } => (
                                format!("{handle} — Claimed (No L2 metadata)"),
                                format!(
                                    "L1 Oxide account {}",
                                    middle_truncate(l1_oxide_account, 22)
                                ),
                            ),
                            ZkMoneyHandleLookup::Resolved {
                                handle,
                                l2_address,
                                rollup_version,
                                is_current_rollup,
                                ..
                            } => (
                                format!("{handle} — Resolved (Rollup {rollup_version})"),
                                format!(
                                    "L2 {} · Current v6: {} (loaded into Send recipient)",
                                    middle_truncate(l2_address, 26),
                                    pick(*is_current_rollup, "Yes", "No")
                                ),
                            ),
                        };
                        rows.push(
                            readout_row("aztec-handle-res", title, detail, "L1 Tor", cx)
                                .into_any_element(),
                        );
                    }
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(asset_bar)
                            .child(inp("aztec-fund-amt", 130.0, &inputs.fund_amount))
                            .child(btn(
                                "aztec-quote-fund",
                                "Quote Private DAI Funding",
                                Btn::Ghost,
                                false,
                                cx.listener(|t, _, _, cx| {
                                    let (ast, raw) = with_window_state(cx, &t.window_id, |s| {
                                        (s.aztec.funding_asset, s.aztec.fund_amount_draft.clone())
                                    });
                                    match t.service.aztec_quote_zkmoney_funding(ast, &raw) {
                                        Ok(q) => t.pf_update(cx, |s| {
                                            s.aztec.funding_quote = Some(q);
                                            s.set_status(
                                                "Computed Oxide private DAI funding quote.",
                                            );
                                        }),
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            )),
                    ));
                    if let Some(ref q) = a.funding_quote {
                        rows.push(
                            readout_row(
                                "aztec-fund-quote-res",
                                format!(
                                    "{} → Private OXDAI ({} atomic)",
                                    q.asset.symbol(),
                                    q.amount_atomic
                                ),
                                q.disclosure.clone(),
                                pick(
                                    q.within_early_launch_cap,
                                    "Within $2,500 Cap",
                                    "Over $2,500 Cap",
                                ),
                                cx,
                            )
                            .into_any_element(),
                        );
                    }
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-link-url", 260.0, &inputs.link_url))
                            .child(btn(
                                "aztec-inspect-link",
                                "Inspect Link Offline",
                                Btn::Ghost,
                                false,
                                cx.listener(|t, _, _, cx| {
                                    let raw = with_window_state(cx, &t.window_id, |s| {
                                        s.aztec.link_url_draft.clone()
                                    });
                                    match t.service.aztec_inspect_zkmoney_link(&raw) {
                                        Ok(link) => t.pf_update(cx, |s| {
                                            s.aztec.inspected_link = Some(link);
                                            s.set_status("Decoded zk.money CBOR link offline.");
                                        }),
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            )),
                    ));
                    if let Some(ref link) = a.inspected_link {
                        let summary = match link {
                            ZkMoneyInspectedLink::PaymentRequest(r) => format!(
                                "Request v{} · To {} · {} atomic {} · Net {}",
                                r.format,
                                r.requester_tag,
                                r.amount_atomic,
                                r.token_symbol.as_deref().unwrap_or("DAI"),
                                r.network_id
                            ),
                            ZkMoneyInspectedLink::Paylink(p) => format!(
                                "Paylink ({}) · Chain {} · Rollup {} · v6 match: {}",
                                p.paylink_type,
                                p.chain_id,
                                p.rollup_version,
                                pick(p.rollup_matches_v6, "Yes", "No")
                            ),
                        };
                        rows.push(
                            readout_row(
                                "aztec-inspected-link",
                                "Decoded zk.money Link",
                                summary,
                                "Offline CBOR",
                                cx,
                            )
                            .into_any_element(),
                        );
                    }
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-req-tag", 150.0, &inputs.req_tag))
                            .child(inp("aztec-req-amt", 110.0, &inputs.req_amount))
                            .child(btn(
                                "aztec-gen-req",
                                "Generate Request Link",
                                Btn::Ghost,
                                false,
                                cx.listener(|t, _, _, cx| {
                                    let (tag, amt, net) =
                                        with_window_state(cx, &t.window_id, |s| {
                                            (
                                                s.aztec.req_tag_draft.clone(),
                                                s.aztec.req_amount_draft.clone(),
                                                s.aztec.network,
                                            )
                                        });
                                    let atomic = amt
                                        .trim()
                                        .parse::<u128>()
                                        .unwrap_or(0)
                                        .saturating_mul(10u128.pow(18));
                                    match t.service.aztec_encode_request_link(
                                        &tag, atomic, "DAI", 18, None, net,
                                    ) {
                                        Ok(url) => t.pf_update(cx, |s| {
                                            s.aztec.generated_request_link = Some(url);
                                            s.set_status("Encoded zk.money v3 request link.");
                                        }),
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            )),
                    ));
                    if let Some(ref url) = a.generated_request_link {
                        let copy_url = url.clone();
                        rows.push(pf_row(
                            "Generated zk.money v3 Request Link",
                            middle_truncate(url, 56),
                            act_btn(
                                "aztec-copy-req-link",
                                "Copy Link",
                                Btn::Ghost,
                                cx.listener(move |t, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_url.clone(),
                                    ));
                                    t.pf_update(cx, |s| {
                                        s.set_status("Copied zk.money request link.")
                                    });
                                }),
                            ),
                            cx,
                        ));
                    }
                } else {
                    rows.push(pf_row(
                        "zk.money Handles, Funding Quotes & Links",
                        "Open inputs to look up name.zk.money handles, quote private DAI, or inspect paylinks.",
                        ensure_btn("aztec-init-zkmoney", "Open zk.money Tools", cx),
                        cx,
                    ));
                }
                grouped_rows("aztec-zkmoney-group", rows, cx).into_any_element()
            }
            AztecWorkspaceTab::BridgeAndAuth => {
                let mut rows = Vec::new();
                if let Some(ref inputs) = a.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-bridge-amt", 180.0, &inputs.bridge_amount))
                            .child(btn(
                                "aztec-bridge-prep",
                                "Prepare L1→L2 Bridge Deposit",
                                Btn::Primary,
                                busy || !account_open,
                                cx.listener(|t, _, _, cx| {
                                    let amt = with_window_state(cx, &t.window_id, |s| {
                                        s.aztec.bridge_amount_draft.clone()
                                    });
                                    t.aztec_run_bg_snap(
                                        false,
                                        "Prepared deterministic claimSecret L1→L2 bridge deposit.",
                                        move |svc, net| {
                                            svc.aztec_prepare_bridge_deposit(net, "OXDAI", &amt)
                                        },
                                        cx,
                                    );
                                }),
                            )),
                    ));
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("aztec-aw-caller", 200.0, &inputs.authwit_caller))
                            .child(inp("aztec-aw-action", 160.0, &inputs.authwit_action))
                            .child(btn(
                                "aztec-aw-grant",
                                "Grant AuthWit (1h)",
                                Btn::Ghost,
                                busy || !account_open,
                                cx.listener(|t, _, _, cx| {
                                    let (c, act) = with_window_state(cx, &t.window_id, |s| {
                                        (
                                            s.aztec.authwit_caller_draft.clone(),
                                            s.aztec.authwit_action_draft.clone(),
                                        )
                                    });
                                    t.aztec_run_bg_snap(
                                        false,
                                        "Granted scoped Aztec AuthWit.",
                                        move |svc, net| {
                                            svc.aztec_grant_authwit(net, &c, &act, 3600)
                                        },
                                        cx,
                                    );
                                }),
                            )),
                    ));
                } else {
                    rows.push(pf_row(
                        "L1↔L2 Bridge & Scoped AuthWits",
                        "Open inputs to prepare deterministic claimSecret deposits or manage AuthWits.",
                        ensure_btn("aztec-init-bridge", "Open Bridge & AuthWit Forms", cx),
                        cx,
                    ));
                }
                if let Some(s) = snap {
                    for claim in &s.pending_claims {
                        let cid = claim.claim_id.clone();
                        let check_only = matches!(
                            claim.status.as_str(),
                            "claiming" | "claimed" | "outcome_unknown"
                        ) || s
                            .handoffs
                            .iter()
                            .any(|h| h.claim_id.as_ref() == Some(&cid) && !h.can_claim());
                        rows.push(pf_row(
                            format!("Pending Bridge Claim · {}", claim.symbol),
                            format!("{} atomic · Status: {}", claim.amount_atomic, claim.status),
                            btn(
                                format!("aztec-claim-{cid}"),
                                pick(check_only, "Check status", "Claim on L2"),
                                Btn::Primary,
                                busy || !can_net || !account_open,
                                cx.listener(move |t, _, _, cx| {
                                    let id = cid.clone();
                                    t.aztec_run_bg_snap(
                                        true,
                                        "Check the latest Aztec claim status.",
                                        move |svc, net| {
                                            if check_only {
                                                svc.aztec_sync_and_balances(net)
                                            } else {
                                                svc.aztec_claim_bridge_deposit(net, &id)
                                            }
                                        },
                                        cx,
                                    );
                                }),
                            ),
                            cx,
                        ));
                    }
                    for aw in &s.authwits {
                        let awid = aw.id.clone();
                        rows.push(pf_row(
                            format!("AuthWit · {}", aw.action_label),
                            format!(
                                "Caller {} · {}",
                                middle_truncate(&aw.caller_address, 22),
                                aw.status
                            ),
                            btn(
                                format!("aztec-aw-rev-{awid}"),
                                "Revoke",
                                Btn::Ghost,
                                busy || !account_open,
                                cx.listener(move |t, _, _, cx| {
                                    let id = awid.clone();
                                    t.aztec_run_bg_snap(
                                        false,
                                        "Revoked Aztec AuthWit.",
                                        move |svc, net| svc.aztec_revoke_authwit(net, &id),
                                        cx,
                                    );
                                }),
                            ),
                            cx,
                        ));
                    }
                }
                grouped_rows("aztec-bridge-group", rows, cx).into_any_element()
            }
            AztecWorkspaceTab::RevolutZkTls => {
                let mut rows = vec![
                    banner(
                        NoticeTone::InfoBlue,
                        "Cryptographic zkTLS Verification Active (Zero Mock Bypasses)",
                        "Accepts verified AWS Nitro COSE_Sign1 ES384 (pinned to AWS Nitro Root CA G1), \
                         TLSNotary/Primus notary attestations, or Revolut DKIM signatures. \
                         Settlement binds OS owner presence + ApprovalBindingV3 directly to PXE.",
                        cx,
                    )
                    .into_any_element(),
                ];
                let curr_bar = choice_bar(
                    "aztec-fiat",
                    a.fiat_currency,
                    &[
                        (AztecFiatCurrency::Eur, "EUR"),
                        (AztecFiatCurrency::Usd, "USD"),
                        (AztecFiatCurrency::Gbp, "GBP"),
                    ],
                    &self.window_id,
                    |s, c| s.aztec.fiat_currency = c,
                    cx,
                );
                let scheme_bar = choice_bar(
                    "aztec-zktls-scheme",
                    a.zktls_scheme,
                    &[
                        (AztecZkTlsScheme::PeerTeeNitroV3, "Nitro TEE v3"),
                        (AztecZkTlsScheme::ZkTlsNotaryV1, "TLSNotary"),
                        (AztecZkTlsScheme::ZkTlsPrimusV1, "Primus"),
                        (AztecZkTlsScheme::ZkEmailDkimV1, "DKIM"),
                    ],
                    &self.window_id,
                    |s, sc| s.aztec.zktls_scheme = sc,
                    cx,
                );
                if let Some(ref inputs) = a.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(curr_bar)
                            .child(scheme_bar)
                            .child(inp("aztec-rev-amt", 110.0, &inputs.revolut_amount))
                            .child(inp("aztec-rev-tag", 150.0, &inputs.revolut_revtag))
                            .child(inp("aztec-rev-memo", 140.0, &inputs.revolut_memo))
                            .child(btn(
                                "aztec-rev-create",
                                "Create Handoff QR",
                                Btn::Primary,
                                busy || !tor_ready,
                                cx.listener(|t, _, _, cx| {
                                    t.aztec_create_revolut_handoff_action(cx)
                                }),
                            )),
                    ));
                } else {
                    rows.push(pf_row(
                        "Create Revolut → zkTLS Handoff",
                        "Open inputs to generate a banking-PII-scrubbed handoff QR for Regents Mobile.",
                        ensure_btn("aztec-init-rev", "Open Revolut Handoff Form", cx),
                        cx,
                    ));
                }
                if let Some((ref sid, ref url, ref qr)) = a.active_handoff_qr {
                    let copy_url = url.clone();
                    let copy_btn = act_btn(
                        "aztec-rev-copy-qr",
                        "Copy Handoff Link",
                        Btn::Ghost,
                        cx.listener(move |t, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                            t.pf_update(cx, |s| {
                                s.set_status("Copied Revolut → zkTLS handoff link.")
                            });
                        }),
                    );
                    rows.push(
                        qr_detail_row(
                            ("aztec-rev-qr-card", qr.clone(), 168.0),
                            format!("Active Handoff QR · {}", middle_truncate(sid, 16)),
                            Some("Scan with Regents Mobile (PII stripped from QR payload)".into()),
                            Some(url.as_str()),
                            copy_btn,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                let now_ts = Utc::now().timestamp();
                if let Some(s) = snap {
                    for h in &s.handoffs {
                        let eff = h.effective_status(now_ts);
                        let sid = h.session_id.clone();
                        let sid_dec = h.session_id.clone();
                        let on_network = h.network == a.network.wire_name();
                        let pending = eff == AztecZkTlsStatus::ProvingAztecNote;
                        let badge = if !on_network {
                            format!("Switch to {} to continue.", h.network)
                        } else if !account_open && !eff.is_terminal() {
                            "Open your Aztec account to continue.".into()
                        } else if pending && h.can_claim() {
                            "Deposit prepared. Claim it on Aztec to finish.".into()
                        } else if pending {
                            "Claim unconfirmed. Check the original deposit before taking further action.".into()
                        } else if h.local_proof_verified {
                            format!(
                                "Cryptographically Verified · {}",
                                h.verified_trust_anchor
                                    .as_deref()
                                    .unwrap_or(h.zk_tls_scheme.display_label())
                            )
                        } else {
                            format!("{} · Awaiting verified proof", eff.display_label())
                        };
                        let can_approve = h.local_proof_verified
                            && eff == AztecZkTlsStatus::AwaitingDesktopApproval;
                        let disabled = busy || !on_network || !can_net || !account_open;
                        let claim_id = h.claim_id.clone().filter(|_| h.can_claim());
                        let right = wrap_bar()
                            .child(status_pill(eff.display_label(), NoticeTone::InfoBlue, cx))
                            .when(pending, |r| {
                                r.child(btn(
                                    format!("aztec-h-claim-{}", h.session_id),
                                    pick(claim_id.is_some(), "Claim on L2", "Check status"),
                                    Btn::Primary,
                                    disabled,
                                    cx.listener(move |t, _, _, cx| {
                                        let id = claim_id.clone();
                                        t.aztec_run_bg_snap(
                                            true,
                                            "Check the latest Aztec claim status.",
                                            move |svc, net| match id {
                                                Some(id) => {
                                                    svc.aztec_claim_bridge_deposit(net, &id)
                                                }
                                                None => svc.aztec_sync_and_balances(net),
                                            },
                                            cx,
                                        );
                                    }),
                                ))
                            })
                            .when(can_approve, |r| {
                                r.child(btn(
                                    format!("aztec-h-approve-{sid}"),
                                    "Approve & Prepare",
                                    Btn::Primary,
                                    disabled,
                                    cx.listener(move |t, _, _, cx| {
                                        t.aztec_approve_handoff_action(sid.clone(), cx);
                                    }),
                                ))
                            })
                            .when(!pending && !eff.is_terminal(), |r| {
                                r.child(btn(
                                    format!("aztec-h-decline-{sid_dec}"),
                                    "Decline",
                                    Btn::Ghost,
                                    busy || sess.locked,
                                    cx.listener(move |t, _, _, cx| {
                                        match t.service.aztec_decline_handoff(&sid_dec) {
                                            Ok(_) => {
                                                t.pf_update(cx, |s| {
                                                    s.set_status("Declined Revolut handoff.")
                                                });
                                                t.aztec_refresh_snapshot(cx);
                                            }
                                            Err(e) => {
                                                t.pf_update(cx, |s| s.set_error(e.to_string()))
                                            }
                                        }
                                    }),
                                ))
                            });
                        rows.push(pf_row(
                            format!(
                                "{} · {}",
                                h.expected_amount_display,
                                middle_truncate(&h.session_id, 14)
                            ),
                            badge,
                            right,
                            cx,
                        ));
                    }
                }
                grouped_rows("aztec-revolut-group", rows, cx).into_any_element()
            }
        };

        rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    AZTEC_MAINNET_AUDITED,
                    "Aztec Audited Build",
                    "Aztec Preview Lock (Testnet Alpha / Local Sandbox)",
                ),
                "Aztec UltraHonk uses BN254 — keep preview balances modest. Mainnet L2 signing stays \
                 locked off until audited; public L1 Olla is excluded from Private Funds."
                    .into(),
            )),
            Vec::new(),
            "aztec-runtime-group",
            top_rows,
            cx,
        )
        .child(tab_bar)
        .child(body)
    }
}
