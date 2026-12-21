//! Native GPUI Private Funds Zama Confidential Tokens (`Assets · Access · Activity`) workspace.
//!
//! Enforces:
//! - Live onchain `ConfidentialTokenWrappersRegistry` `isValid` verification (revoked wrappers blocked).
//! - Host-owned secp256k1 custody (EIP-1559 + EIP-712 `UserDecryptRequestVerification` on host;
//!   private keys and relayer API keys never enter the zero-network Node FHE worker).
//! - Clear 3-category `"Who can see or spend?"` Access view:
//!   (1) Delegated viewers (ACL), (2) ERC-7984 spenders/operators, (3) Token-level observers
//!   (never holder-revocable, honest `Unknown` when unchecked), plus Agent Balance Disclosure grants.
//! - Volatile-only balance reveals wiped unconditionally on lock/offline/AnonCloud/rail switch.

use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::zama::{
    SEPOLIA_ACL_CONTRACT_ADDRESS, SEPOLIA_USDC_ADDRESS, SEPOLIA_WRAPPER_REGISTRY_ADDRESS,
    ZAMA_MAINNET_AUDITED, ZamaAccessGrantRequest, ZamaNetwork, ZamaOperationKind,
    ZamaOperationPhase, ZamaProposalStatus, ZamaTokenObserverPolicy, ZamaWrapperVerificationStatus,
};
use cloak_desktop_service::{ZamaActionRequest, ZamaServiceSnapshot};
use cloak_ui_kit::{
    Btn, NoticeTone, act_btn, banner, btn, btn_pair, grouped_rows, middle_truncate, pick,
    quiet_value, status_pill, wrap_bar,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{
    readout_row, spawn_bg_fenced, spawn_owner_presence_op, wipe_secret_string,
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
pub(super) enum ZamaWorkspaceTab {
    #[default]
    Assets,
    Access,
    Activity,
}

impl ZamaWorkspaceTab {
    pub const ALL: &'static [(Self, &'static str)] = &[
        (Self::Assets, "Assets"),
        (Self::Access, "Access (Who Can See or Spend?)"),
        (Self::Activity, "Activity"),
    ];
}

#[derive(Clone)]
pub(super) struct ZamaInputs {
    pub import_key: Entity<InputState>,
    pub watch_addr: Entity<InputState>,
    pub relayer_key: Entity<InputState>,
    pub action_recipient: Entity<InputState>,
    pub action_amount: Entity<InputState>,
    pub access_target: Entity<InputState>,
    pub access_label: Entity<InputState>,
    pub access_hours: Entity<InputState>,
}

#[derive(Clone)]
pub(super) struct ZamaUiState {
    pub tab: ZamaWorkspaceTab,
    pub network: ZamaNetwork,
    pub snapshot: Option<ZamaServiceSnapshot>,
    pub snapshot_loaded: bool,
    pub busy_gen: Option<u64>,
    pub import_key_draft: String,
    pub watch_addr_draft: String,
    pub relayer_key_draft: String,
    pub action_recipient_draft: String,
    pub action_amount_draft: String,
    pub access_target_draft: String,
    pub access_label_draft: String,
    pub access_hours_draft: String,
    pub inputs: Option<ZamaInputs>,
    pub pending_sync_inputs: bool,
}

impl Default for ZamaUiState {
    fn default() -> Self {
        Self {
            tab: ZamaWorkspaceTab::Assets,
            network: ZamaNetwork::Sepolia,
            snapshot: None,
            snapshot_loaded: false,
            busy_gen: None,
            import_key_draft: String::new(),
            watch_addr_draft: String::new(),
            relayer_key_draft: String::new(),
            action_recipient_draft: String::new(),
            action_amount_draft: "1000000".into(),
            access_target_draft: String::new(),
            access_label_draft: String::new(),
            access_hours_draft: "24".into(),
            inputs: None,
            pending_sync_inputs: false,
        }
    }
}

impl Drop for ZamaUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl ZamaUiState {
    pub(super) fn cancel_in_flight(&mut self) {
        self.busy_gen = None;
    }

    pub(super) fn clear_secrets(&mut self) {
        if !self.import_key_draft.is_empty() || !self.relayer_key_draft.is_empty() {
            wipe_secret_string(&mut self.import_key_draft);
            wipe_secret_string(&mut self.relayer_key_draft);
            self.pending_sync_inputs = true;
        }
        if let Some(ref mut snap) = self.snapshot {
            snap.volatile_balances.clear();
        }
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.clear_secrets();
        if hard {
            self.snapshot = None;
            self.snapshot_loaded = false;
            self.action_recipient_draft.clear();
            self.pending_sync_inputs = true;
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: ZamaServiceSnapshot) {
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
        let inputs = ZamaInputs {
            import_key: mk(
                "Sepolia secp256k1 private key (0x…)",
                &self.import_key_draft,
                96,
                true,
            ),
            watch_addr: mk(
                "Watch-only EVM address (0x…)",
                &self.watch_addr_draft,
                64,
                false,
            ),
            relayer_key: mk(
                "Optional user Zama relayer API key…",
                &self.relayer_key_draft,
                160,
                true,
            ),
            action_recipient: mk(
                "Recipient 0x address…",
                &self.action_recipient_draft,
                64,
                false,
            ),
            action_amount: mk(
                "Atomic amount (6 decimals, e.g. 1000000 = 1 USDC)",
                &self.action_amount_draft,
                40,
                false,
            ),
            access_target: mk(
                "Delegate / Operator 0x address…",
                &self.access_target_draft,
                64,
                false,
            ),
            access_label: mk(
                "Label (e.g. CPA Viewer / Payment Bot)…",
                &self.access_label_draft,
                80,
                false,
            ),
            access_hours: mk(
                "Expiry hours (default 24)",
                &self.access_hours_draft,
                12,
                false,
            ),
        };
        let mut sub = |ent: &Entity<InputState>, f: fn(&mut ZamaUiState, String)| {
            let (w, weak) = (wid.clone(), weak_win.clone());
            cx.subscribe(ent, move |st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    update_window_state(cx, &w, |s| f(&mut s.zama, v));
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            })
        };
        fn set_sec(dst: &mut String, mut val: String, cap: usize) {
            wipe_secret_string(dst);
            *dst = val.chars().take(cap).collect();
            wipe_secret_string(&mut val);
        }
        let subs = vec![
            sub(&inputs.import_key, |z, v| {
                set_sec(&mut z.import_key_draft, v, 96)
            }),
            sub(&inputs.watch_addr, |z, v| z.watch_addr_draft = v),
            sub(&inputs.relayer_key, |z, v| {
                set_sec(&mut z.relayer_key_draft, v, 160)
            }),
            sub(&inputs.action_recipient, |z, v| {
                z.action_recipient_draft = v
            }),
            sub(&inputs.action_amount, |z, v| z.action_amount_draft = v),
            sub(&inputs.access_target, |z, v| z.access_target_draft = v),
            sub(&inputs.access_label, |z, v| z.access_label_draft = v),
            sub(&inputs.access_hours, |z, v| z.access_hours_draft = v),
        ];
        self.inputs = Some(inputs);
        subs
    }
}

pub(super) fn ensure_zama_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    ensure_window_eviction(window_id, window, cx);
    let weak = cx.weak_entity();
    cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
        let st = reg.0.entry_mut(window_id);
        if st.zama.inputs.is_none() {
            let subs = st
                .zama
                .create_inputs(window, cx, window_id.to_owned(), weak);
            reg.0.extend_subscriptions(window_id, subs);
        }
    });
}

pub(super) fn sync_zama_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    let pairs = with_window_state(cx, window_id, |s| {
        s.zama.pending_sync_inputs = false;
        let i = s.zama.inputs.as_ref()?;
        Some(
            [
                (&i.import_key, &s.zama.import_key_draft),
                (&i.watch_addr, &s.zama.watch_addr_draft),
                (&i.relayer_key, &s.zama.relayer_key_draft),
                (&i.action_recipient, &s.zama.action_recipient_draft),
                (&i.action_amount, &s.zama.action_amount_draft),
                (&i.access_target, &s.zama.access_target_draft),
                (&i.access_label, &s.zama.access_label_draft),
                (&i.access_hours, &s.zama.access_hours_draft),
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

fn finish_zama_op(s: &mut PrivateFundsUiState, seq: u64, ui_gen: u64, live_ok: bool) -> bool {
    s.zama.busy_gen.take_if(|id| *id == seq).is_some() && live_ok && s.ui_generation == ui_gen
}

impl WorkspaceWindow {
    fn zama_refresh_snapshot(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (net, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.zama.busy_gen = Some(seq);
            (s.zama.network, s.ui_generation, seq)
        });
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, false),
            move |svc| svc.zama_snapshot(net),
            move |this, snap, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if finish_zama_op(s, seq, ui_gen, live_ok) {
                        s.zama.apply_snapshot(snap);
                    }
                });
            },
        );
    }

    fn zama_run_bg_snap(
        &self,
        require_tor: bool,
        ok_msg: &'static str,
        work: impl FnOnce(
            cloak_desktop_service::DesktopService,
            ZamaNetwork,
        ) -> Result<ZamaServiceSnapshot, cloak_desktop_service::ServiceError>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (net, ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.zama.busy_gen = Some(seq);
            (s.zama.network, s.ui_generation, seq)
        });
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, require_tor),
            move |svc| work(svc, net),
            move |this, res, live_ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_zama_op(s, seq, ui_gen, live_ok) {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.zama.apply_snapshot(snap);
                            s.set_status(ok_msg);
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                this.refresh_private_rails_runtime_status(cx);
            },
        );
    }

    fn zama_execute_with_presence(
        &self,
        prompt: String,
        req: ZamaActionRequest,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let Some((ui_gen, seq, sender)) = with_window_state(cx, &self.window_id, |s| {
            let sender = s.zama.snapshot.as_ref()?.wallet_address.clone()?;
            let seq = s.next_async_seq();
            s.zama.busy_gen = Some(seq);
            Some((s.ui_generation, seq, sender))
        }) else {
            return;
        };
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            (
                live.service_generation,
                live.policy_epoch,
                live.tor_available,
            ),
            move |this, msg, ok, cx| {
                this.pf_update(cx, |s| {
                    if finish_zama_op(s, seq, ui_gen, ok) {
                        s.set_error(msg);
                    }
                });
            },
            move |this, _, cx| {
                with_window_state(cx, &this.window_id, |s| {
                    s.zama.busy_gen == Some(seq) && s.ui_generation == ui_gen
                })
            },
            move |svc, pres| svc.zama_execute_action(&req, &sender, &pres),
            move |this, res, ok, cx| {
                this.pf_update(cx, |s| {
                    if !finish_zama_op(s, seq, ui_gen, ok) {
                        return;
                    }
                    match res {
                        Ok(op) => s.set_status(format!(
                            "Zama {} broadcast ({}). Track confirmation in Activity.",
                            op.asset_symbol,
                            op.phase.display_label()
                        )),
                        Err(e) => s.set_error(e.to_string()),
                    }
                });
                this.zama_refresh_snapshot(cx);
            },
        );
    }

    pub(super) fn panel_zama_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (st, sess) = (panel.state, panel.session);
        let z = &st.zama;
        if !z.snapshot_loaded && z.busy_gen.is_none() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| this.zama_refresh_snapshot(cx));
            });
        }
        let snap = z.snapshot.as_ref();
        let busy = z.busy_gen.is_some();
        let hidden = st.privacy_shield_hidden;
        let allowed = snap.is_some_and(|s| s.egress.allowed)
            && !sess.locked
            && !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::PrivateCloud;
        let wallet_addr = snap.and_then(|s| s.wallet_address.clone());
        let is_watch_only = snap.is_some_and(|s| s.is_watch_only);
        let can_sign = allowed && wallet_addr.is_some() && !is_watch_only && !busy;
        let verified_wrapper = snap.and_then(|s| {
            s.journal
                .verified_wrappers
                .iter()
                .find(|w| w.network == z.network)
                .cloned()
        });
        let wrapper_ok = verified_wrapper
            .as_ref()
            .is_some_and(|w| w.verification_status == ZamaWrapperVerificationStatus::VerifiedValid);
        let wrapper_addr = verified_wrapper
            .as_ref()
            .map(|w| w.wrapper_address.clone())
            .unwrap_or_default();

        let tab_bar = choice_bar(
            "zama-tab",
            z.tab,
            ZamaWorkspaceTab::ALL,
            &self.window_id,
            |s, tab| s.zama.tab = tab,
            cx,
        );
        let ensure_btn = |id: &'static str, lbl: &'static str, cx: &Context<Self>| {
            act_btn(
                id,
                lbl,
                Btn::Ghost,
                cx.listener(|this, _, w, cx| {
                    ensure_zama_inputs(w, cx, &this.window_id);
                    cx.notify();
                }),
            )
        };

        let mut top_rows = vec![self.rail_runtime_status_row(st, cx)];
        if sess.security_profile == SecurityProfile::AnonCloud {
            top_rows.push(
                banner(
                    NoticeTone::SecurityOrange,
                    "Blocked in Anonymous Cloud",
                    "Zama encrypts balances and amounts, while addresses and transactions stay public on \
                     Sepolia. Switch to All modes (with Tor) to run live Zama operations.",
                    cx,
                )
                .into_any_element(),
            );
        }
        top_rows.push(pf_row(
            "Zama Sepolia Runtime Pack & Onchain Wrapper Verification",
            match verified_wrapper.as_ref() {
                Some(w)
                    if w.verification_status == ZamaWrapperVerificationStatus::VerifiedValid =>
                {
                    format!(
                        "Verified Valid (isValid=true) · Wrapper {}",
                        middle_truncate(&w.wrapper_address, 22)
                    )
                }
                Some(w) if w.verification_status == ZamaWrapperVerificationStatus::Revoked => {
                    format!(
                        "REVOKED WRAPPER ({}) — All actions blocked",
                        middle_truncate(&w.wrapper_address, 22)
                    )
                }
                _ => format!(
                    "Unverified · Registry {} · Telemetry OFF",
                    middle_truncate(SEPOLIA_WRAPPER_REGISTRY_ADDRESS, 18)
                ),
            },
            wrap_bar()
                .child(self.verify_button(
                    "zama-check-pack",
                    ("Pack Verified", "Verify Runtime Pack"),
                    (
                        snap.is_some_and(|s| s.worker_staged),
                        Btn::Ghost,
                        !panel.policy.network_allowed,
                    ),
                    |t| t.verify_pack("anon_funds_zama"),
                    |_, _| {},
                    cx,
                ))
                .child(btn(
                    "zama-verify-onchain",
                    pick(busy, "Checking…", "Verify Wrapper Onchain"),
                    Btn::Primary,
                    busy || !allowed,
                    cx.listener(|t, _, _, cx| {
                        t.zama_run_bg_snap(
                            false,
                            "Verified Zama Sepolia wrapper & observer policy onchain.",
                            |svc, net| svc.zama_verify_wrapper_onchain(net),
                            cx,
                        );
                    }),
                )),
            cx,
        ));

        let body: AnyElement = match z.tab {
            ZamaWorkspaceTab::Assets => {
                let mut rows = Vec::new();
                let custody_sub = match &wallet_addr {
                    Some(addr) => format!(
                        "{} · {} · Relayer key {}",
                        mask_if_shielded(&middle_truncate(addr, 24), hidden),
                        pick(is_watch_only, "Watch-only", "Host Keychain Signer"),
                        pick(snap.is_some_and(|s| s.has_relayer_api_key), "Saved", "None (Sepolia free)")
                    ),
                    None => "Create or import a Sepolia wallet held inside Cloak's local custody boundary.".into(),
                };
                rows.push(pf_row(
                    "Cloak Zama Custody Boundary",
                    custody_sub,
                    btn(
                        "zama-create-wallet",
                        "Create Wallet",
                        Btn::Primary,
                        busy || sess.locked,
                        cx.listener(|t, _, _, cx| match t.service.zama_create_wallet() {
                            Ok(snap) => t.pf_update(cx, |s| {
                                s.zama.apply_snapshot(snap);
                                s.set_status("Created host-managed Sepolia Zama wallet.");
                            }),
                            Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                        }),
                    ),
                    cx,
                ));

                if let Some(snapshot) = snap {
                    let signers = snapshot
                        .saved_signers
                        .iter()
                        .cloned()
                        .map(Some)
                        .chain(snapshot.has_original_signer.then_some(None));
                    for (index, address) in signers.enumerate() {
                        if !is_watch_only
                            && address.as_ref().is_some_and(|a| {
                                wallet_addr
                                    .as_ref()
                                    .is_some_and(|active| active.eq_ignore_ascii_case(a))
                            })
                        {
                            continue;
                        }
                        let label = address.as_deref().map_or_else(
                            || "Original Sepolia wallet".to_owned(),
                            |addr| mask_if_shielded(&middle_truncate(addr, 24), hidden),
                        );
                        rows.push(pf_row(
                            "Saved signing account",
                            label,
                            btn(
                                format!("zama-select-wallet-{index}"),
                                "Use account",
                                Btn::Ghost,
                                busy || sess.locked,
                                cx.listener(move |t, _, _, cx| {
                                    let result =
                                        t.service.zama_select_signing_wallet(address.as_deref());
                                    t.pf_update(cx, |s| match result {
                                        Ok(snapshot) => {
                                            s.zama.apply_snapshot(snapshot);
                                            s.set_status("Selected the saved Zama account.");
                                        }
                                        Err(error) => s.set_error(error.to_string()),
                                    });
                                }),
                            ),
                            cx,
                        ));
                    }
                }

                // Confidential asset portfolio row (cUSDC Sepolia)
                let revealed_bal = snap.and_then(|s| {
                    s.volatile_balances
                        .get(&wrapper_addr.to_ascii_lowercase())
                        .cloned()
                });
                let bal_display = match revealed_bal {
                    Some(ref v) => mask_if_shielded(&format!("{v} atomic cUSDC"), hidden),
                    None => "Encrypted (reveal via host EIP-712)".into(),
                };
                let obs_summary = verified_wrapper
                    .as_ref()
                    .map(|w| w.observer_policy.concise_summary())
                    .unwrap_or_else(|| {
                        "Token observers: Unknown (verify wrapper onchain first).".into()
                    });
                rows.push(pf_row(
                    "Confidential USDC (cUSDC · Sepolia)",
                    format!(
                        "Underlying USDC {} · {obs_summary}",
                        middle_truncate(SEPOLIA_USDC_ADDRESS, 16)
                    ),
                    wrap_bar()
                        .child(status_pill(bal_display, NoticeTone::InfoBlue, cx))
                        .child(btn(
                            "zama-reveal-bal",
                            pick(busy, "Decrypting…", "Reveal Balance"),
                            Btn::Ghost,
                            !can_sign || !wrapper_ok,
                            cx.listener({
                                let w = wrapper_addr.clone();
                                let account = wallet_addr.clone().unwrap_or_default();
                                move |t, _, _, cx| {
                                    let wrap = w.clone();
                                    let holder = account.clone();
                                    t.zama_run_bg_snap(
                                        false,
                                        "Decrypted confidential balance into volatile memory.",
                                        move |svc, net| {
                                            svc.zama_reveal_balance(net, &wrap, &holder)
                                        },
                                        cx,
                                    );
                                }
                            }),
                        )),
                    cx,
                ));

                if let Some(ref inputs) = z.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("zama-act-recip", 210.0, &inputs.action_recipient))
                            .child(inp("zama-act-amt", 160.0, &inputs.action_amount))
                            .child(btn(
                                "zama-make-conf",
                                "Make Confidential (Wrap)",
                                Btn::Primary,
                                !can_sign || !wrapper_ok,
                                cx.listener({
                                    let w = wrapper_addr.clone();
                                    let holder = wallet_addr.clone().unwrap_or_default();
                                    move |t, _, _, cx| {
                                        let amt = with_window_state(cx, &t.window_id, |s| {
                                            s.zama.action_amount_draft.trim().to_owned()
                                        });
                                        t.zama_execute_with_presence(
                                            format!("Make {amt} atomic Sepolia USDC confidential (exact approve + wrap)"),
                                            ZamaActionRequest {
                                                network: ZamaNetwork::Sepolia,
                                                kind: ZamaOperationKind::MakeConfidential,
                                                asset_symbol: "cUSDC".into(),
                                                wrapper_address: w.clone(),
                                                underlying_token_address: Some(SEPOLIA_USDC_ADDRESS.into()),
                                                recipient_or_target: holder.clone(),
                                                amount_atomic: amt,
                                                max_fee_wei: "5000000000000000".into(),
                                                expiry_unix: None,
                                                source_proposal_id: None,
                                                existing_op_id: None,
                                            },
                                            cx,
                                        );
                                    }
                                }),
                            ))
                            .child(btn(
                                "zama-send-conf",
                                "Send Confidentially",
                                Btn::Primary,
                                !can_sign || !wrapper_ok,
                                cx.listener({
                                    let w = wrapper_addr.clone();
                                    move |t, _, _, cx| {
                                        let (rec, amt) = with_window_state(cx, &t.window_id, |s| {
                                            (
                                                s.zama.action_recipient_draft.trim().to_owned(),
                                                s.zama.action_amount_draft.trim().to_owned(),
                                            )
                                        });
                                        t.zama_execute_with_presence(
                                            format!("Send {amt} atomic cUSDC confidentially to {}", middle_truncate(&rec, 20)),
                                            ZamaActionRequest {
                                                network: ZamaNetwork::Sepolia,
                                                kind: ZamaOperationKind::ConfidentialTransfer,
                                                asset_symbol: "cUSDC".into(),
                                                wrapper_address: w.clone(),
                                                underlying_token_address: None,
                                                recipient_or_target: rec,
                                                amount_atomic: amt,
                                                max_fee_wei: "5000000000000000".into(),
                                                expiry_unix: None,
                                                source_proposal_id: None,
                                                existing_op_id: None,
                                            },
                                            cx,
                                        );
                                    }
                                }),
                            ))
                            .child(btn(
                                "zama-convert-pub",
                                "Convert to Public (Unwrap)",
                                Btn::Ghost,
                                !can_sign || !wrapper_ok,
                                cx.listener({
                                    let w = wrapper_addr.clone();
                                    let holder = wallet_addr.clone().unwrap_or_default();
                                    move |t, _, _, cx| {
                                        let (rec, amt) = with_window_state(cx, &t.window_id, |s| {
                                            let r = s.zama.action_recipient_draft.trim().to_owned();
                                            (
                                                if r.is_empty() { holder.clone() } else { r },
                                                s.zama.action_amount_draft.trim().to_owned(),
                                            )
                                        });
                                        t.zama_execute_with_presence(
                                            format!("Convert {amt} atomic cUSDC to public USDC (transfer will be public)"),
                                            ZamaActionRequest {
                                                network: ZamaNetwork::Sepolia,
                                                kind: ZamaOperationKind::ConvertToPublic,
                                                asset_symbol: "cUSDC".into(),
                                                wrapper_address: w.clone(),
                                                underlying_token_address: Some(SEPOLIA_USDC_ADDRESS.into()),
                                                recipient_or_target: rec,
                                                amount_atomic: amt,
                                                max_fee_wei: "5000000000000000".into(),
                                                expiry_unix: None,
                                                source_proposal_id: None,
                                                existing_op_id: None,
                                            },
                                            cx,
                                        );
                                    }
                                }),
                            )),
                    ));
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("zama-imp-pk", 180.0, &inputs.import_key))
                            .child(btn(
                                "zama-import-btn",
                                "Import Key",
                                Btn::Ghost,
                                busy || sess.locked,
                                cx.listener(|t, _, _, cx| {
                                    let mut pk = with_window_state(cx, &t.window_id, |s| {
                                        s.zama.pending_sync_inputs = true;
                                        std::mem::take(&mut s.zama.import_key_draft)
                                    });
                                    let res = t.service.zama_import_wallet(&pk);
                                    wipe_secret_string(&mut pk);
                                    match res {
                                        Ok(snap) => t.pf_update(cx, |s| {
                                            s.zama.apply_snapshot(snap);
                                            s.set_status(
                                                "Imported Zama Sepolia key into local Keychain.",
                                            );
                                        }),
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            ))
                            .child(inp("zama-watch-addr", 160.0, &inputs.watch_addr))
                            .child(btn(
                                "zama-watch-btn",
                                "Watch-Only",
                                Btn::Ghost,
                                busy || sess.locked,
                                cx.listener(|t, _, _, cx| {
                                    let addr = with_window_state(cx, &t.window_id, |s| {
                                        s.zama.watch_addr_draft.clone()
                                    });
                                    match t.service.zama_set_watch_only_wallet(&addr) {
                                        Ok(snap) => t.pf_update(cx, |s| {
                                            s.zama.apply_snapshot(snap);
                                            s.set_status("Set watch-only Sepolia address.");
                                        }),
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            ))
                            .child(inp("zama-relayer-key", 160.0, &inputs.relayer_key))
                            .child(btn(
                                "zama-save-relayer",
                                "Save Relayer Key",
                                Btn::Ghost,
                                busy || sess.locked,
                                cx.listener(|t, _, _, cx| {
                                    let mut k = with_window_state(cx, &t.window_id, |s| {
                                        s.zama.pending_sync_inputs = true;
                                        std::mem::take(&mut s.zama.relayer_key_draft)
                                    });
                                    let res = t.service.zama_save_relayer_api_key(&k);
                                    wipe_secret_string(&mut k);
                                    match res {
                                        Ok(()) => {
                                            t.pf_update(cx, |s| {
                                                s.set_status(
                                                    "Saved host-injected Zama relayer API key.",
                                                )
                                            });
                                            t.zama_refresh_snapshot(cx);
                                        }
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            )),
                    ));
                } else {
                    rows.push(pf_row(
                        "Send, Wrap / Unwrap & Wallet Import",
                        "Open Zama inputs to wrap USDC, send cUSDC, convert back to public, or import a key.",
                        ensure_btn("zama-init-assets", "Open Transfer & Wallet Form", cx),
                        cx,
                    ));
                }

                // Pending Agent Payment Proposals (single & batch)
                if let Some(s) = snap {
                    for p in s
                        .journal
                        .proposals
                        .iter()
                        .filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval)
                    {
                        let pid = p.proposal_id.clone();
                        let pid_dis = p.proposal_id.clone();
                        let req = ZamaActionRequest {
                            network: p.network,
                            kind: ZamaOperationKind::ConfidentialTransfer,
                            asset_symbol: p.asset_symbol.clone(),
                            wrapper_address: p.wrapper_address.clone(),
                            underlying_token_address: None,
                            recipient_or_target: p.recipient.clone(),
                            amount_atomic: p.amount_atomic.clone(),
                            max_fee_wei: p.max_fee_wei.clone(),
                            expiry_unix: None,
                            source_proposal_id: Some(p.proposal_id.clone()),
                            existing_op_id: None,
                        };
                        let batch_tag = p
                            .batch_label
                            .as_deref()
                            .map(|b| format!(" [{b}]"))
                            .unwrap_or_default();
                        rows.push(pf_row(
                            format!(
                                "Agent Proposal{batch_tag} · {} atomic {} -> {}",
                                p.amount_atomic,
                                p.asset_symbol,
                                middle_truncate(&p.recipient, 18)
                            ),
                            format!("By {} · {}", p.proposed_by, p.rationale),
                            btn_pair(
                                btn(
                                    format!("zama-prop-ok-{pid}"),
                                    "Approve & Sign",
                                    Btn::Primary,
                                    !can_sign || !wrapper_ok,
                                    cx.listener(move |t, _, _, cx| {
                                        t.zama_execute_with_presence(
                                            format!(
                                                "Approve agent confidential payment of {} atomic {} to {}",
                                                req.amount_atomic,
                                                req.asset_symbol,
                                                middle_truncate(&req.recipient_or_target, 18)
                                            ),
                                            req.clone(),
                                            cx,
                                        );
                                    }),
                                ),
                                btn(
                                    format!("zama-prop-no-{pid_dis}"),
                                    "Dismiss",
                                    Btn::Ghost,
                                    busy || sess.locked,
                                    cx.listener(move |t, _, _, cx| {
                                        match t.service.zama_dismiss_proposal(&pid_dis) {
                                            Ok(snap) => t.pf_update(cx, |s| {
                                                s.zama.apply_snapshot(snap);
                                                s.set_status("Dismissed agent payment proposal.");
                                            }),
                                            Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                        }
                                    }),
                                ),
                            ),
                            cx,
                        ));
                    }
                }
                grouped_rows("zama-assets-group", rows, cx).into_any_element()
            }
            ZamaWorkspaceTab::Access => {
                let mut rows = Vec::new();
                // Category 3: Token-level observers (NEVER holder-revocable!)
                let obs_text = match verified_wrapper.as_ref().map(|w| &w.observer_policy) {
                    Some(ZamaTokenObserverPolicy::Appointed { observer_address, checked_at_block, .. }) => {
                        format!(
                            "Observer appointed by wrapper owner: {} (block {checked_at_block}). \
                             Holders cannot revoke wrapper-owner observers.",
                            middle_truncate(observer_address, 22)
                        )
                    }
                    Some(ZamaTokenObserverPolicy::NoneDetected { checked_at_block, .. }) => {
                        format!("None detected at block {checked_at_block} (controlled by wrapper owner).")
                    }
                    Some(ZamaTokenObserverPolicy::Unknown { reason, .. }) => format!("Unknown — {reason}"),
                    None => "Unknown — run Verify Wrapper Onchain to inspect wrapper-owner observer policy.".into(),
                };
                rows.push(
                    readout_row(
                        "zama-access-observers",
                        "3. Token-Level Observers (Wrapper-Owner Controlled)",
                        obs_text,
                        "Not holder-revocable",
                        cx,
                    )
                    .into_any_element(),
                );

                if let Some(ref inputs) = z.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .w_full()
                            .child(inp("zama-acc-target", 210.0, &inputs.access_target))
                            .child(inp("zama-acc-label", 150.0, &inputs.access_label))
                            .child(inp("zama-acc-hrs", 90.0, &inputs.access_hours))
                            .child(btn(
                                "zama-grant-read",
                                "Grant Read (ACL Tx)",
                                Btn::Primary,
                                !can_sign || !wrapper_ok,
                                cx.listener({
                                    let w = wrapper_addr.clone();
                                    move |t, _, _, cx| {
                                        let (target, hrs) = with_window_state(cx, &t.window_id, |s| {
                                            (
                                                s.zama.access_target_draft.trim().to_owned(),
                                                s.zama.access_hours_draft.trim().parse::<u64>().unwrap_or(24).clamp(1, 24 * 90),
                                            )
                                        });
                                        let exp = (Utc::now().timestamp().max(0) as u64).saturating_add(hrs * 3600);
                                        t.zama_execute_with_presence(
                                            format!("Grant contract-scoped Zama ACL read access to {} for {hrs}h", middle_truncate(&target, 18)),
                                            ZamaActionRequest {
                                                network: ZamaNetwork::Sepolia,
                                                kind: ZamaOperationKind::GrantDecryption,
                                                asset_symbol: "cUSDC".into(),
                                                wrapper_address: w.clone(),
                                                underlying_token_address: None,
                                                recipient_or_target: target,
                                                amount_atomic: "0".into(),
                                                max_fee_wei: "5000000000000000".into(),
                                                expiry_unix: Some(exp),
                                                source_proposal_id: None,
                                                existing_op_id: None,
                                            },
                                            cx,
                                        );
                                    }
                                }),
                            ))
                            .child(btn(
                                "zama-grant-spend",
                                "Allow Spend (Operator Tx)",
                                Btn::Ghost,
                                !can_sign || !wrapper_ok,
                                cx.listener({
                                    let w = wrapper_addr.clone();
                                    move |t, _, _, cx| {
                                        let (target, hrs) = with_window_state(cx, &t.window_id, |s| {
                                            (
                                                s.zama.access_target_draft.trim().to_owned(),
                                                s.zama.access_hours_draft.trim().parse::<u64>().unwrap_or(24).clamp(1, 24 * 30),
                                            )
                                        });
                                        let exp = (Utc::now().timestamp().max(0) as u64).saturating_add(hrs * 3600);
                                        t.zama_execute_with_presence(
                                            format!("Grant time-limited ERC-7984 spend operator to {} (no spending budget cap)", middle_truncate(&target, 18)),
                                            ZamaActionRequest {
                                                network: ZamaNetwork::Sepolia,
                                                kind: ZamaOperationKind::SetOperator,
                                                asset_symbol: "cUSDC".into(),
                                                wrapper_address: w.clone(),
                                                underlying_token_address: None,
                                                recipient_or_target: target,
                                                amount_atomic: "0".into(),
                                                max_fee_wei: "5000000000000000".into(),
                                                expiry_unix: Some(exp),
                                                source_proposal_id: None,
                                                existing_op_id: None,
                                            },
                                            cx,
                                        );
                                    }
                                }),
                            ))
                            .child(btn(
                                "zama-grant-agent-bal",
                                "Allow Agent Read Balance",
                                Btn::Ghost,
                                busy || sess.locked || !wrapper_ok,
                                cx.listener({
                                    let w = wrapper_addr.clone();
                                    move |t, _, _, cx| {
                                        let (lbl, hrs) = with_window_state(cx, &t.window_id, |s| {
                                            (
                                                s.zama.access_label_draft.trim().to_owned(),
                                                s.zama.access_hours_draft.trim().parse::<i64>().unwrap_or(24).clamp(1, 24 * 30),
                                            )
                                        });
                                        let req = ZamaAccessGrantRequest {
                                            action: "grant_agent_balance".into(),
                                            network: Some("sepolia".into()),
                                            target_address: None,
                                            wrapper_address: Some(w.clone()),
                                            label: Some(if lbl.is_empty() { "Local Personal Agent".into() } else { lbl }),
                                            grant_id: None,
                                            expires_at_unix: Some(Utc::now().timestamp() + hrs * 3600),
                                            allow_wildcard: false,
                                            allow_unbounded_expiry: false,
                                            broadcast_tx_hash: None,
                                        };
                                        match t.service.zama_manage_access_grant_local(req) {
                                            Ok(snap) => t.pf_update(cx, |s| {
                                                s.zama.apply_snapshot(snap);
                                                s.set_status("Granted time-limited agent balance-disclosure scope.");
                                            }),
                                            Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                        }
                                    }
                                }),
                            )),
                    ));
                } else {
                    rows.push(pf_row(
                        "Manage Read, Spend & Agent Disclosure Permissions",
                        format!(
                            "Contract-scoped explicit expiry by default (ACL {}).",
                            middle_truncate(SEPOLIA_ACL_CONTRACT_ADDRESS, 18)
                        ),
                        ensure_btn("zama-init-access", "Open Permission Controls", cx),
                        cx,
                    ));
                }

                if let Some(s) = snap {
                    // Category 1: Delegated viewers
                    for g in &s.journal.decryption_grants {
                        let delegate = g.delegate_address.clone();
                        let w = wrapper_addr.clone();
                        rows.push(pf_row(
                            format!("1. Viewer · {} ({:?})", g.label, g.status),
                            format!("Delegate {}", middle_truncate(&g.delegate_address, 22)),
                            btn(
                                format!("zama-rev-dec-{}", g.grant_id),
                                "Revoke Onchain",
                                Btn::Ghost,
                                !can_sign || !wrapper_ok,
                                cx.listener(move |t, _, _, cx| {
                                    t.zama_execute_with_presence(
                                        format!(
                                            "Revoke Zama ACL read delegation for {}",
                                            middle_truncate(&delegate, 18)
                                        ),
                                        ZamaActionRequest {
                                            network: ZamaNetwork::Sepolia,
                                            kind: ZamaOperationKind::RevokeDecryption,
                                            asset_symbol: "cUSDC".into(),
                                            wrapper_address: w.clone(),
                                            underlying_token_address: None,
                                            recipient_or_target: delegate.clone(),
                                            amount_atomic: "0".into(),
                                            max_fee_wei: "5000000000000000".into(),
                                            expiry_unix: None,
                                            source_proposal_id: None,
                                            existing_op_id: None,
                                        },
                                        cx,
                                    );
                                }),
                            ),
                            cx,
                        ));
                    }
                    // Category 2: Operators allowed to spend
                    for g in &s.journal.operator_grants {
                        let op_addr = g.operator_address.clone();
                        let w = g.wrapper_address.clone();
                        rows.push(pf_row(
                            format!("2. Spender · {} ({:?})", g.label, g.status),
                            format!(
                                "Operator {} · {}",
                                middle_truncate(&g.operator_address, 20),
                                g.budget_cap_caveat
                            ),
                            btn(
                                format!("zama-rev-op-{}", g.grant_id),
                                "Revoke Onchain",
                                Btn::Ghost,
                                !can_sign,
                                cx.listener(move |t, _, _, cx| {
                                    t.zama_execute_with_presence(
                                        format!(
                                            "Revoke ERC-7984 operator {}",
                                            middle_truncate(&op_addr, 18)
                                        ),
                                        ZamaActionRequest {
                                            network: ZamaNetwork::Sepolia,
                                            kind: ZamaOperationKind::RevokeOperator,
                                            asset_symbol: "cUSDC".into(),
                                            wrapper_address: w.clone(),
                                            underlying_token_address: None,
                                            recipient_or_target: op_addr.clone(),
                                            amount_atomic: "0".into(),
                                            max_fee_wei: "5000000000000000".into(),
                                            expiry_unix: None,
                                            source_proposal_id: None,
                                            existing_op_id: None,
                                        },
                                        cx,
                                    );
                                }),
                            ),
                            cx,
                        ));
                    }
                    // Category 4: Agent balance disclosure grants
                    for g in &s.journal.agent_balance_grants {
                        let gid = g.grant_id.clone();
                        let active = g.is_active_at(Utc::now());
                        rows.push(pf_row(
                            format!(
                                "Agent Disclosure · {} ({})",
                                g.caller_label,
                                pick(active, "Active", "Revoked/Expired")
                            ),
                            format!("Expires {}", g.expires_at),
                            btn(
                                format!("zama-rev-ag-{gid}"),
                                "Revoke",
                                Btn::Ghost,
                                busy || sess.locked || !active,
                                cx.listener(move |t, _, _, cx| {
                                    let req = ZamaAccessGrantRequest {
                                        action: "revoke_agent_balance".into(),
                                        network: Some("sepolia".into()),
                                        target_address: None,
                                        wrapper_address: None,
                                        label: None,
                                        grant_id: Some(gid.clone()),
                                        expires_at_unix: None,
                                        allow_wildcard: false,
                                        allow_unbounded_expiry: false,
                                        broadcast_tx_hash: None,
                                    };
                                    match t.service.zama_manage_access_grant_local(req) {
                                        Ok(snap) => t.pf_update(cx, |s| {
                                            s.zama.apply_snapshot(snap);
                                            s.set_status("Revoked agent balance disclosure grant.");
                                        }),
                                        Err(e) => t.pf_update(cx, |s| s.set_error(e.to_string())),
                                    }
                                }),
                            ),
                            cx,
                        ));
                    }
                }
                grouped_rows("zama-access-group", rows, cx).into_any_element()
            }
            ZamaWorkspaceTab::Activity => {
                let mut rows = vec![pf_row(
                    "Persistent Operations & 2-Phase Unwrap Recovery",
                    "Interrupted operations reconcile against live Sepolia receipts before offering another action.",
                    btn(
                        "zama-reconcile-rcpt",
                        pick(busy, "Reconciling…", "Reconcile Onchain Receipts"),
                        Btn::Primary,
                        busy || !allowed,
                        cx.listener(|t, _, _, cx| {
                            t.zama_run_bg_snap(
                                false,
                                "Reconciled Zama Sepolia receipts and unwrap finalization states.",
                                |svc, net| svc.zama_reconcile_receipts(net),
                                cx,
                            );
                        }),
                    ),
                    cx,
                )];
                if let Some(s) = snap {
                    if s.journal.operations.is_empty() {
                        rows.push(
                            quiet_value("No Zama operations recorded yet.", cx).into_any_element(),
                        );
                    } else {
                        for op in &s.journal.operations {
                            let sub = format!(
                                "{:?} · {}{}",
                                op.kind,
                                op.note.as_deref().unwrap_or(op.phase.display_label()),
                                op.tx_hash
                                    .as_deref()
                                    .map(|h| format!(" · tx {}", middle_truncate(h, 16)))
                                    .unwrap_or_default()
                            );
                            let right = wrap_bar()
                                .child(status_pill(
                                    op.phase.display_label(),
                                    NoticeTone::InfoBlue,
                                    cx,
                                ))
                                .when(op.phase == ZamaOperationPhase::ReadyToFinish, |r| {
                                    let op_id = op.op_id.clone();
                                    let wrap = op.wrapper_address.clone();
                                    let rec = op
                                        .recipient
                                        .clone()
                                        .or_else(|| wallet_addr.clone())
                                        .unwrap_or_default();
                                    let amt = op
                                        .public_transition_amount_atomic
                                        .clone()
                                        .unwrap_or_else(|| "1".into());
                                    let sym = op.asset_symbol.clone();
                                    r.child(btn(
                                        format!("zama-fin-{op_id}"),
                                        "Finalize Unwrap",
                                        Btn::Primary,
                                        !can_sign,
                                        cx.listener(move |t, _, _, cx| {
                                            t.zama_execute_with_presence(
                                                format!("Finalize public unwrap for {sym}"),
                                                ZamaActionRequest {
                                                    network: ZamaNetwork::Sepolia,
                                                    kind: ZamaOperationKind::ConvertToPublic,
                                                    asset_symbol: sym.clone(),
                                                    wrapper_address: wrap.clone(),
                                                    underlying_token_address: Some(
                                                        SEPOLIA_USDC_ADDRESS.into(),
                                                    ),
                                                    recipient_or_target: rec.clone(),
                                                    amount_atomic: amt.clone(),
                                                    max_fee_wei: "5000000000000000".into(),
                                                    expiry_unix: None,
                                                    source_proposal_id: None,
                                                    existing_op_id: Some(op_id.clone()),
                                                },
                                                cx,
                                            );
                                        }),
                                    ))
                                });
                            rows.push(pf_row(
                                format!("{} · {}", op.asset_symbol, middle_truncate(&op.op_id, 14)),
                                sub,
                                right,
                                cx,
                            ));
                        }
                    }
                }
                grouped_rows("zama-activity-group", rows, cx).into_any_element()
            }
        };

        rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    ZAMA_MAINNET_AUDITED,
                    "Zama Mainnet Audited",
                    "Zama Sepolia v1 — Confidential Tokens (Mainnet Locked)",
                ),
                "Balances and amounts are encrypted onchain; addresses and activity remain visible. \
                 Decrypted amounts stay strictly in volatile memory and off cloud prompts/logs."
                    .into(),
            )),
            Vec::new(),
            "zama-lifecycle-group",
            top_rows,
            cx,
        )
        .child(tab_bar)
        .child(body)
    }
}
