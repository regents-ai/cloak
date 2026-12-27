//! Native GPUI Private Funds Zama Confidential Tokens (`Assets · Access · Activity`) workspace.
//!
//! Enforces live `ConfidentialTokenWrappersRegistry` `isValid` verification, host-owned secp256k1
//! custody, 3-category `"Who can see or spend?"` Access view + agent disclosure grants, and
//! volatile-only balance reveals wiped unconditionally on teardown.

use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::zama::{
    SEPOLIA_ACL_CONTRACT_ADDRESS, SEPOLIA_USDC_ADDRESS, ZAMA_MAINNET_AUDITED, ZamaNetwork,
    ZamaOperationKind as Op, ZamaOperationPhase, ZamaProposalStatus,
    ZamaWrapperVerificationStatus as WrapSt,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_desktop_service::{DesktopService, ServiceError, ZamaActionRequest, ZamaServiceSnapshot};
use cloak_pack_private_crypto::zama::{
    agent_balance_grant_request, clamp_agent_grant_hours, clamp_grant_hours,
    format_access_grant_prompt, format_asset_action_target_and_prompt,
    format_observer_access_summary, format_revoke_prompt, format_wrapper_status_subtitle,
};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, NoticeTone, PostureBanner,
    Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{readout_row, wipe_secret_string};
use crate::workspace::WorkspaceWindow;

use super::break_ui::zama_preview;
use super::models::{mask_if_shielded, sanitize_untrusted};
use super::rail_panels::RailPanel;
use super::shell::{defer_pf, open_inputs_row};
use super::state::with_window_state;
use super::state::{
    InputBinder, PrivateFundsUiState, apply_indexed_draft, ensure_rail_inputs, sync_indexed_inputs,
    wipe_indexed_secrets,
};

fn zama_op_steps(phase: ZamaOperationPhase) -> [(&'static str, u8); 4] {
    use ZamaOperationPhase as P;
    match phase {
        P::Preparing | P::AwaitingApproval => [
            ("Prepared", 1),
            ("Broadcast", 0),
            ("Ready to Finish", 0),
            ("Complete", 0),
        ],
        P::Submitted | P::Confirming | P::WaitingForFinalization => [
            ("Prepared", 2),
            ("Broadcast", 1),
            ("Ready to Finish", 0),
            ("Complete", 0),
        ],
        P::ReadyToFinish => [
            ("Prepared", 2),
            ("Broadcast", 2),
            ("Ready to Finish", 1),
            ("Complete", 0),
        ],
        P::Complete => [
            ("Prepared", 2),
            ("Broadcast", 2),
            ("Ready to Finish", 2),
            ("Complete", 2),
        ],
        P::Failed | P::Cancelled | P::Expired => [
            ("Prepared", 2),
            ("Broadcast", 3),
            ("Ready to Finish", 0),
            ("Complete", 0),
        ],
    }
}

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

const Z_IMPORT: usize = 0;
const Z_WATCH: usize = 1;
const Z_RELAYER: usize = 2;
const Z_RECIP: usize = 3;
const Z_AMT: usize = 4;
const Z_TARGET: usize = 5;
const Z_LABEL: usize = 6;
const Z_HOURS: usize = 7;

const ZAMA_SPECS: [(&str, usize, bool, &str); 8] = [
    ("Sepolia secp256k1 private key (0x…)", 96, true, ""),
    ("Watch-only EVM address (0x…)", 64, false, ""),
    ("Optional user Zama relayer API key…", 160, true, ""),
    ("Recipient 0x address…", 64, false, ""),
    (
        "Atomic amount (6 decimals, e.g. 1000000 = 1 USDC)",
        40,
        false,
        "1000000",
    ),
    ("Delegate / Operator 0x address…", 64, false, ""),
    ("Label (e.g. CPA Viewer / Payment Bot)…", 80, false, ""),
    ("Expiry hours (default 24)", 12, false, "24"),
];

fn on_zama_edit(s: &mut PrivateFundsUiState, idx: usize, v: String) {
    apply_indexed_draft(&ZAMA_SPECS, &mut s.zama.drafts, idx, v);
}

#[derive(Clone)]
pub(super) struct ZamaUiState {
    pub tab: ZamaWorkspaceTab,
    pub network: ZamaNetwork,
    pub snapshot: Option<ZamaServiceSnapshot>,
    pub snapshot_loaded: bool,
    pub busy_gen: Option<u64>,
    drafts: [String; 8],
    inputs: Option<[Entity<InputState>; 8]>,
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
            drafts: std::array::from_fn(|i| ZAMA_SPECS[i].3.to_owned()),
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

    pub(super) fn clear_volatile_balances(&mut self) {
        if let Some(ref mut snap) = self.snapshot {
            snap.volatile_balances.clear();
        }
    }

    pub(super) fn clear_secrets(&mut self) {
        wipe_indexed_secrets(&ZAMA_SPECS, &mut self.drafts, &mut self.pending_sync_inputs);
        self.clear_volatile_balances();
    }

    pub(super) fn mark_snapshot_stale(&mut self) {
        self.snapshot_loaded = false;
        if let Some(ref mut snap) = self.snapshot {
            snap.volatile_balances.clear();
            snap.egress.allowed = false;
        }
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.clear_secrets();
        if hard {
            (
                self.snapshot,
                self.snapshot_loaded,
                self.pending_sync_inputs,
            ) = (None, false, true);
            self.drafts[Z_RECIP].clear();
            self.drafts[Z_WATCH].clear();
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: ZamaServiceSnapshot) {
        if snap.network == self.network {
            (self.snapshot, self.snapshot_loaded) = (Some(snap), true);
        }
    }

    fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        self.inputs = Some(b.indexed(&ZAMA_SPECS, &self.drafts, on_zama_edit));
        b.finish()
    }
}

pub(super) fn ensure_zama_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    ensure_rail_inputs(w, cx, wid, |st, b| {
        st.zama.inputs.is_none().then(|| st.zama.create_inputs(b))
    });
}

pub(super) fn sync_zama_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    sync_indexed_inputs(w, cx, wid, |s| {
        (
            &mut s.zama.pending_sync_inputs,
            s.zama.inputs.as_ref(),
            &s.zama.drafts,
        )
    });
}

#[derive(Clone)]
enum ZamaCmd {
    Verify,
    Create,
    Select(Option<String>),
    Reveal(String, String),
    Asset(Op, String, String),
    Secret(usize),
    Watch,
    ClearWatch,
    Approve(ZamaNetwork, Box<[String; 6]>),
    Dismiss(String),
    Access(Op, String),
    Revoke(Op, String, String),
    GrantAgent(String),
    RevokeAgent(String),
    Finalize(Box<[String; 5]>),
    Reconcile,
}

fn zama_req(
    kind: Op,
    wrap: String,
    target: String,
    amt: String,
    exp: Option<u64>,
) -> ZamaActionRequest {
    let under = matches!(kind, Op::MakeConfidential | Op::ConvertToPublic)
        .then(|| SEPOLIA_USDC_ADDRESS.into());
    ZamaActionRequest {
        network: ZamaNetwork::Sepolia,
        kind,
        asset_symbol: "cUSDC".into(),
        wrapper_address: wrap,
        underlying_token_address: under,
        recipient_or_target: target,
        amount_atomic: amt,
        max_fee_wei: "5000000000000000".into(),
        expiry_unix: exp,
        source_proposal_id: None,
        existing_op_id: None,
    }
}

impl WorkspaceWindow {
    fn z_snap(
        &self,
        r: Result<ZamaServiceSnapshot, ServiceError>,
        ok: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.pf_apply_result(
            r,
            move |s, snap| {
                s.zama.apply_snapshot(snap);
                ok.into()
            },
            cx,
        );
    }

    pub(super) fn zama_refresh_snapshot(&self, cx: &mut Context<Self>) {
        let Some(net) = with_window_state(cx, &self.window_id, |s| {
            (s.active_rail == PrivateFundsRailId::Zama && s.zama.busy_gen.is_none())
                .then_some(s.zama.network)
        }) else {
            return;
        };
        self.pf_rail_bg(
            false,
            |s| &mut s.zama.busy_gen,
            move |svc| svc.zama_snapshot(net),
            |t, snap, cx| t.pf_update(cx, |s| s.zama.apply_snapshot(snap)),
            cx,
        );
    }

    fn z_bg(
        &self,
        ok: &'static str,
        work: impl FnOnce(DesktopService, ZamaNetwork) -> Result<ZamaServiceSnapshot, ServiceError>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let net = with_window_state(cx, &self.window_id, |s| s.zama.network);
        self.pf_rail_result_bg(
            false,
            |s| &mut s.zama.busy_gen,
            true,
            move |svc| work(svc, net),
            move |s, snap| {
                s.zama.apply_snapshot(snap);
                ok.into()
            },
            cx,
        );
    }

    fn z_exec(&self, prompt: String, req: ZamaActionRequest, cx: &mut Context<Self>) {
        let Some(sender) = with_window_state(cx, &self.window_id, |s| {
            s.zama.snapshot.as_ref()?.wallet_address.clone()
        }) else {
            return;
        };
        let tor = self.service.snapshot().is_ok_and(|s| s.tor_available);
        self.pf_rail_presence(
            prompt,
            tor,
            |s| &mut s.zama.busy_gen,
            move |svc, pres| svc.zama_execute_action(&req, &sender, &pres),
            |t, res, cx| {
                t.pf_apply_result(
                    res,
                    |_, op| {
                        format!(
                            "Zama {} broadcast ({}). Track confirmation in Activity.",
                            op.asset_symbol,
                            op.phase.display_label()
                        )
                    },
                    cx,
                );
                t.zama_refresh_snapshot(cx);
            },
            cx,
        );
    }

    fn run_zama(&self, cmd: ZamaCmd, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        use ZamaCmd as C;
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if live.locked
            || !live.private_unlocked
            || live.offline_session_enforced
            || live.security_profile != SecurityProfile::PrivateCloud
        {
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Zama requires unlocked Normal Web (blocked in Local only, Offline, or Anon only).",
                )
            });
        }
        let mid = Format::middle_truncate;
        match cmd {
            C::Verify => {
                let m = "Verified Zama Sepolia wrapper & observer policy onchain.";
                self.z_bg(m, |s, n| s.zama_verify_wrapper_onchain(n), cx);
            }
            C::Create => crate::spheres::shared_integration::choose_new_wallet_backup(
                &self.service,
                &self.window_id,
                "Zama wallet",
                w,
                cx,
                |view, backup, cx| {
                    view.z_bg(
                        "Zama wallet ready · Backup verified.",
                        move |svc, _| svc.zama_create_wallet(backup),
                        cx,
                    )
                },
            ),
            C::Select(a) => {
                let r = self.service.zama_select_signing_wallet(a.as_deref());
                self.z_snap(r, "Selected the saved Zama account.", cx);
            }
            C::Reveal(w, h) => {
                let m = "Decrypted confidential balance into volatile memory.";
                self.z_bg(m, move |s, n| s.zama_reveal_balance(n, &w, &h), cx);
            }
            C::Asset(kind, wrap, holder) => {
                let (rec, amt) = with_window_state(cx, &self.window_id, |s| {
                    let r = s.zama.drafts[Z_RECIP].trim().to_owned();
                    let a = s.zama.drafts[Z_AMT].trim().to_owned();
                    (r, a)
                });
                let (tgt, msg) = format_asset_action_target_and_prompt(kind, &amt, &rec, &holder);
                self.z_exec(msg, zama_req(kind, wrap, tgt, amt, None), cx);
            }
            C::Secret(idx) => {
                let mut sec = with_window_state(cx, &self.window_id, |s| {
                    s.zama.pending_sync_inputs = true;
                    std::mem::take(&mut s.zama.drafts[idx])
                });
                if idx == Z_IMPORT {
                    let r = self.service.zama_import_wallet(&sec);
                    wipe_secret_string(&mut sec);
                    self.z_snap(r, "Imported Zama Sepolia key into local Keychain.", cx);
                } else {
                    let r = self.service.zama_save_relayer_api_key(&sec);
                    wipe_secret_string(&mut sec);
                    let ok = r.is_ok();
                    self.pf_apply_result(
                        r,
                        |_, ()| "Saved host-injected Zama relayer API key.".into(),
                        cx,
                    );
                    if ok {
                        self.zama_refresh_snapshot(cx);
                    }
                }
            }
            C::Watch => {
                let a = with_window_state(cx, &self.window_id, |s| s.zama.drafts[Z_WATCH].clone());
                let r = self.service.zama_set_watch_only_wallet(&a);
                self.z_snap(r, "Set watch-only Sepolia address.", cx);
            }
            C::ClearWatch => {
                let r = self.service.zama_clear_watch_only_wallet();
                self.pf_apply_result(
                    r,
                    |s, snap| {
                        s.zama.drafts[Z_WATCH].clear();
                        s.zama.pending_sync_inputs = true;
                        s.zama.apply_snapshot(snap);
                        "Removed watch-only Sepolia address.".into()
                    },
                    cx,
                );
            }
            C::Approve(net, b) => {
                let [pid, sym, wrap, rec, amt, fee] = *b;
                let s = mid(&rec, 18);
                let msg =
                    format!("Approve agent confidential payment of {amt} atomic {sym} to {s}");
                let mut req = zama_req(Op::ConfidentialTransfer, wrap, rec, amt, None);
                (req.network, req.asset_symbol, req.max_fee_wei) = (net, sym, fee);
                req.source_proposal_id = Some(pid);
                self.z_exec(msg, req, cx);
            }
            C::Dismiss(pid) => {
                let r = self.service.zama_dismiss_proposal(&pid);
                self.z_snap(r, "Dismissed agent payment proposal.", cx);
            }
            C::Access(kind, wrap) => {
                let dec = kind == Op::GrantDecryption;
                let (tgt, hrs) = with_window_state(cx, &self.window_id, |s| {
                    let h = clamp_grant_hours(&s.zama.drafts[Z_HOURS], dec);
                    (s.zama.drafts[Z_TARGET].trim().to_owned(), h)
                });
                let exp = (Utc::now().timestamp().max(0) as u64).saturating_add(hrs * 3600);
                let msg = format_access_grant_prompt(kind, &tgt, hrs);
                self.z_exec(msg, zama_req(kind, wrap, tgt, "0".into(), Some(exp)), cx);
            }
            C::Revoke(kind, wrap, tgt) => {
                let msg = format_revoke_prompt(kind, &tgt);
                self.z_exec(msg, zama_req(kind, wrap, tgt, "0".into(), None), cx);
            }
            C::GrantAgent(wrap) => {
                let (lbl, hrs) = with_window_state(cx, &self.window_id, |s| {
                    (
                        s.zama.drafts[Z_LABEL].trim().to_owned(),
                        clamp_agent_grant_hours(&s.zama.drafts[Z_HOURS]),
                    )
                });
                let lbl = if lbl.is_empty() {
                    "Local Personal Agent".into()
                } else {
                    lbl
                };
                let exp = Some(Utc::now().timestamp() + hrs * 3600);
                let req = agent_balance_grant_request(
                    "grant_agent_balance",
                    Some(wrap),
                    Some(lbl),
                    None,
                    exp,
                );
                let r = self.service.zama_manage_access_grant_local(req);
                self.z_snap(
                    r,
                    "Granted time-limited agent balance-disclosure scope.",
                    cx,
                );
            }
            C::RevokeAgent(gid) => {
                let req = agent_balance_grant_request(
                    "revoke_agent_balance",
                    None,
                    None,
                    Some(gid),
                    None,
                );
                let r = self.service.zama_manage_access_grant_local(req);
                self.z_snap(r, "Revoked agent balance disclosure grant.", cx);
            }
            C::Finalize(b) => {
                let [op_id, sym, wrap, rec, amt] = *b;
                let msg = format!("Finalize public unwrap for {sym}");
                let mut req = zama_req(Op::ConvertToPublic, wrap, rec, amt, None);
                (req.asset_symbol, req.existing_op_id) = (sym, Some(op_id));
                self.z_exec(msg, req, cx);
            }
            C::Reconcile => {
                let m = "Reconciled Zama Sepolia receipts and unwrap finalization states.";
                self.z_bg(m, |s, n| s.zama_reconcile_receipts(n), cx);
            }
        }
    }

    pub(super) fn panel_zama_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use ZamaCmd as C;
        let (st, sess) = (panel.state, panel.session);
        let z = &st.zama;
        let mode = self.break_ui_mode(cx);
        let preview = mode != BreakUiMode::Normal;
        let pv = zama_preview(mode, z.network);
        let policy_ok = !sess.private_locked()
            && !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::PrivateCloud;
        if policy_ok && !preview && !z.snapshot_loaded && z.busy_gen.is_none() {
            defer_pf(cx, |t, cx| {
                let need = with_window_state(cx, &t.window_id, |s| {
                    !s.zama.snapshot_loaded && s.zama.busy_gen.is_none()
                });
                if need {
                    t.zama_refresh_snapshot(cx);
                }
            });
        }
        let runtime_row = self.rail_runtime_status_row(st, cx);
        let set_tab =
            |t: &mut Self, tab, cx: &mut Context<Self>| t.pf_update(cx, |s| s.zama.tab = tab);
        let tab_bar =
            SectionTabs::view_choices("zama-tab", ZamaWorkspaceTab::ALL, z.tab, set_tab, cx);
        let pack_row =
            self.render_inline_runtime_pack_row("anon_funds_zama", "zama-pack", sess, cx);
        let pack_notice = crate::runtime_packs::RuntimePacksGlobal::notice(&self.window_id, cx)
            .map(|msg| self.render_runtime_pack_notice_banner("zama-pack-notice-dismiss", msg, cx));
        let cx: &Context<Self> = cx;
        let snap = pv.as_ref().or(z.snapshot.as_ref());
        let (busy, hidden) = (z.busy_gen.is_some() || preview, st.privacy_shield_hidden);
        let allowed = !preview && policy_ok && snap.is_some_and(|s| s.egress.allowed);
        let wallet_addr = snap.and_then(|s| s.wallet_address.clone());
        let watch_only = snap.is_some_and(|s| s.is_watch_only);
        let can_sign = allowed && wallet_addr.is_some() && !watch_only && !busy;
        let verified = snap.and_then(|s| {
            s.journal
                .verified_wrappers
                .iter()
                .find(|w| w.network == z.network)
        });
        let wrap_ok = verified.is_some_and(|w| w.verification_status == WrapSt::VerifiedValid);
        let wrap = verified
            .map(|w| w.wrapper_address.clone())
            .unwrap_or_default();
        let holder = wallet_addr.clone().unwrap_or_default();
        let (mid, pick) = (Format::middle_truncate, Format::pick);
        let (dis, wdis) = (!can_sign || !wrap_ok, busy || !policy_ok || preview);
        let z_in = |id: &'static str, w: f32, inp: &Entity<InputState>| {
            UiSurface::flex_input(id, w, inp, !policy_ok || preview).into_any_element()
        };
        let z_strip = |ins: &[Entity<InputState>; 8], items: &[(&'static str, f32, usize)]| {
            Row::field_strip(items.iter().map(|&(id, w, ix)| z_in(id, w, &ins[ix])))
        };
        let mk = |id: String, l: &'static str, k: Btn, d: bool, cmd: C| {
            let cb = cx.listener(move |t, _, w, cx| t.run_zama(cmd.clone(), w, cx));
            Btn::of(id, l, k, d, cb)
        };
        let pri = |id: &str, l, d, c| mk(id.into(), l, Btn::Primary, d, c);
        let act = |id: &str, l, d, c| mk(id.into(), l, Btn::Ghost, d, c);
        let bar3 = |id: &'static str, a, b, c| {
            ActionBar::new(id)
                .padded(true)
                .secondary(a)
                .secondary(b)
                .primary(c)
                .render(cx)
                .into_any_element()
        };
        let open_row = |ttl, sub: String, id, l| {
            open_inputs_row(
                ttl,
                sub,
                id,
                l,
                !policy_ok || preview,
                ensure_zama_inputs,
                cx,
            )
        };

        let wrap_sub = format_wrapper_status_subtitle(verified);
        let v_lbl = pick(busy, "Checking…", "Verify Wrapper Onchain");
        let ver_btn = pri("zama-verify-onchain", v_lbl, busy || !allowed, C::Verify);

        let (sec_id, rows) = match z.tab {
            ZamaWorkspaceTab::Assets => {
                let c_sub = wallet_addr.as_deref().map_or_else(
                    || "Create or import a Sepolia wallet held inside Cloak's local custody boundary.".into(),
                    |a| {
                        let m = mask_if_shielded(&mid(a, 24), hidden);
                        let k = pick(watch_only, "Watch-only", "Host Keychain Signer");
                        let rk = pick(snap.is_some_and(|s| s.has_relayer_api_key), "Saved", "None (Sepolia free)");
                        format!("{m} · {k} · Relayer key {rk}")
                    },
                );
                let cb = pri("zama-create-wallet", "Create Wallet", wdis, C::Create);
                let custody_ctrl = if watch_only {
                    let rem = act(
                        "zama-remove-watch",
                        "Remove Watch-Only",
                        wdis,
                        C::ClearWatch,
                    );
                    Btn::pair(cb, rem).into_any_element()
                } else {
                    cb.into_any_element()
                };
                let mut r = vec![Row::sub(
                    "Cloak Zama Custody Boundary",
                    c_sub,
                    custody_ctrl,
                    cx,
                )];
                if let Some(s) = snap {
                    let orig = s.has_original_signer.then_some(None);
                    let signers = s.saved_signers.iter().cloned().map(Some).chain(orig);
                    for (ix, addr) in signers.enumerate() {
                        let cur = !watch_only
                            && addr.as_ref().is_some_and(|a| {
                                wallet_addr
                                    .as_ref()
                                    .is_some_and(|w| w.eq_ignore_ascii_case(a))
                            });
                        if cur {
                            continue;
                        }
                        let lbl = addr.as_deref().map_or_else(
                            || "Original Sepolia wallet".into(),
                            |a| mask_if_shielded(&mid(a, 24), hidden),
                        );
                        let id = format!("zama-select-wallet-{ix}");
                        let b = act(&id, "Use account", wdis, C::Select(addr));
                        r.push(Row::sub("Saved signing account", lbl, b, cx));
                    }
                }
                let bal = snap
                    .and_then(|s| s.volatile_balances.get(&wrap.to_ascii_lowercase()))
                    .map_or_else(
                        || "Encrypted (reveal via host EIP-712)".into(),
                        |v| mask_if_shielded(&format!("{v} atomic cUSDC"), hidden),
                    );
                let obs = verified.map_or_else(
                    || "Token observers: Unknown (verify wrapper onchain first).".into(),
                    |w| w.observer_policy.concise_summary(),
                );
                let r_cmd = C::Reveal(wrap.clone(), holder.clone());
                let r_lbl = pick(busy, "Decrypting…", "Reveal Balance");
                let rev = act("zama-reveal-bal", r_lbl, dis, r_cmd);
                let pill = StatusPill::label(bal, NoticeTone::InfoBlue, cx);
                let u_sub = format!("Underlying USDC {} · {obs}", mid(SEPOLIA_USDC_ADDRESS, 16));
                let ttl = "Confidential USDC (cUSDC · Sepolia)";
                r.push(Row::sub(
                    ttl,
                    u_sub,
                    UiSurface::bar().child(pill).child(rev),
                    cx,
                ));
                if let Some(ref ins) = z.inputs {
                    r.push(z_strip(
                        ins,
                        &[
                            ("zama-act-recip", 210., Z_RECIP),
                            ("zama-act-amt", 160., Z_AMT),
                        ],
                    ));
                    let aop = |k| C::Asset(k, wrap.clone(), holder.clone());
                    let b1 = act(
                        "zama-convert-pub",
                        "Convert to Public (Unwrap)",
                        dis,
                        aop(Op::ConvertToPublic),
                    );
                    let b2 = pri(
                        "zama-make-conf",
                        "Make Confidential (Wrap)",
                        dis,
                        aop(Op::MakeConfidential),
                    );
                    let b3 = pri(
                        "zama-send-conf",
                        "Send Confidentially",
                        dis,
                        aop(Op::ConfidentialTransfer),
                    );
                    r.push(bar3("zama-asset-actions", b1, b2, b3));
                    r.push(Row::field_strip([
                        z_in("zama-imp-pk", 180., &ins[Z_IMPORT]),
                        act("zama-import-btn", "Import Key", wdis, C::Secret(Z_IMPORT))
                            .into_any_element(),
                        z_in("zama-watch-addr", 160., &ins[Z_WATCH]),
                        act("zama-watch-btn", "Watch-Only", wdis, C::Watch).into_any_element(),
                        z_in("zama-relayer-key", 160., &ins[Z_RELAYER]),
                        act(
                            "zama-save-relayer",
                            "Save Relayer Key",
                            wdis,
                            C::Secret(Z_RELAYER),
                        )
                        .into_any_element(),
                    ]));
                } else {
                    let s = "Open Zama inputs to wrap USDC, send cUSDC, convert back to public, or import a key.";
                    let ttl = "Send, Wrap / Unwrap & Wallet Import";
                    r.push(open_row(
                        ttl,
                        s.into(),
                        "zama-init-assets",
                        "Open Transfer & Wallet Form",
                    ));
                }
                if let Some(s) = snap {
                    let pend = s
                        .journal
                        .proposals
                        .iter()
                        .filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval)
                        .take(8);
                    for p in pend {
                        let tag = p
                            .batch_label
                            .as_deref()
                            .map(|b| format!(" [{}]", sanitize_untrusted(b)))
                            .unwrap_or_default();
                        let short = mid(&p.recipient, 18);
                        let flds = Box::new([
                            p.proposal_id.clone(),
                            p.asset_symbol.clone(),
                            p.wrapper_address.clone(),
                            p.recipient.clone(),
                            p.amount_atomic.clone(),
                            p.max_fee_wei.clone(),
                        ]);
                        let ok_id = format!("zama-prop-ok-{}", p.proposal_id);
                        let no_id = format!("zama-prop-no-{}", p.proposal_id);
                        let ok = pri(&ok_id, "Approve & Sign", dis, C::Approve(p.network, flds));
                        let no = act(&no_id, "Dismiss", wdis, C::Dismiss(p.proposal_id.clone()));
                        let ttl = format!(
                            "Agent Proposal{tag} · {} atomic {} -> {short}",
                            p.amount_atomic, p.asset_symbol
                        );
                        let sub = format!(
                            "By {} · {}",
                            sanitize_untrusted(&p.proposed_by),
                            sanitize_untrusted(&p.rationale)
                        );
                        r.push(Row::sub(ttl, sub, Btn::pair(ok, no), cx));
                    }
                }
                ("zama-assets-group", r)
            }
            ZamaWorkspaceTab::Access => {
                let obs = format_observer_access_summary(verified);
                let o_ttl = "3. Token-Level Observers (Wrapper-Owner Controlled)";
                let mut r = vec![readout_row(
                    "zama-access-observers",
                    o_ttl,
                    obs,
                    "Not holder-revocable",
                    cx,
                )];
                if let Some(ref ins) = z.inputs {
                    r.push(z_strip(
                        ins,
                        &[
                            ("zama-acc-target", 210., Z_TARGET),
                            ("zama-acc-label", 150., Z_LABEL),
                            ("zama-acc-hrs", 90., Z_HOURS),
                        ],
                    ));
                    let aop = |k| C::Access(k, wrap.clone());
                    let b1 = act(
                        "zama-grant-spend",
                        "Allow Spend (Operator Tx)",
                        dis,
                        aop(Op::SetOperator),
                    );
                    let ag_c = C::GrantAgent(wrap.clone());
                    let b2 = act(
                        "zama-grant-agent-bal",
                        "Allow Agent Read Balance",
                        wdis || !wrap_ok,
                        ag_c,
                    );
                    let b3 = pri(
                        "zama-grant-read",
                        "Grant Read (ACL Tx)",
                        dis,
                        aop(Op::GrantDecryption),
                    );
                    r.push(bar3("zama-access-actions", b1, b2, b3));
                } else {
                    let a = mid(SEPOLIA_ACL_CONTRACT_ADDRESS, 18);
                    let sub = format!("Contract-scoped explicit expiry by default (ACL {a}).");
                    let ttl = "Manage Read, Spend & Agent Disclosure Permissions";
                    r.push(open_row(
                        ttl,
                        sub,
                        "zama-init-access",
                        "Open Permission Controls",
                    ));
                }
                if let Some(s) = snap {
                    for g in s.journal.decryption_grants.iter().take(8) {
                        let cmd = C::Revoke(
                            Op::RevokeDecryption,
                            wrap.clone(),
                            g.delegate_address.clone(),
                        );
                        let id = format!("zama-rev-dec-{}", g.grant_id);
                        let b = act(&id, "Revoke Onchain", dis, cmd);
                        let st_lbl =
                            cloak_ui_kit::Format::humanize_enum(&format!("{:?}", g.status));
                        let ttl =
                            format!("1. Viewer · {} ({st_lbl})", sanitize_untrusted(&g.label));
                        let sub = format!("Delegate {}", mid(&g.delegate_address, 22));
                        r.push(Row::sub(ttl, sub, b, cx));
                    }
                    for g in s.journal.operator_grants.iter().take(8) {
                        let cmd = C::Revoke(
                            Op::RevokeOperator,
                            g.wrapper_address.clone(),
                            g.operator_address.clone(),
                        );
                        let id = format!("zama-rev-op-{}", g.grant_id);
                        let b = act(&id, "Revoke Onchain", !can_sign, cmd);
                        let st_lbl =
                            cloak_ui_kit::Format::humanize_enum(&format!("{:?}", g.status));
                        let ttl =
                            format!("2. Spender · {} ({st_lbl})", sanitize_untrusted(&g.label));
                        let sub = format!(
                            "Operator {} · {}",
                            mid(&g.operator_address, 20),
                            g.budget_cap_caveat
                        );
                        r.push(Row::sub(ttl, sub, b, cx));
                    }
                    for g in s.journal.agent_balance_grants.iter().take(8) {
                        let active = g.is_active_at(Utc::now());
                        let id = format!("zama-rev-ag-{}", g.grant_id);
                        let b = act(
                            &id,
                            "Revoke",
                            wdis || !active,
                            C::RevokeAgent(g.grant_id.clone()),
                        );
                        let st_l = pick(active, "Active", "Revoked/Expired");
                        let ttl = format!(
                            "Agent Disclosure · {} ({st_l})",
                            sanitize_untrusted(&g.caller_label)
                        );
                        r.push(Row::sub(ttl, format!("Expires {}", g.expires_at), b, cx));
                    }
                }
                ("zama-access-group", r)
            }
            ZamaWorkspaceTab::Activity => {
                let rl = pick(busy, "Reconciling…", "Reconcile Onchain Receipts");
                let rb = pri("zama-reconcile-rcpt", rl, busy || !allowed, C::Reconcile);
                let ttl = "Persistent Operations & 2-Phase Unwrap Recovery";
                let sub = "Interrupted operations reconcile against live Sepolia receipts before offering another action.";
                let mut r = vec![Row::sub(ttl, sub, rb, cx)];
                if let Some(s) = snap {
                    if s.journal.operations.is_empty() {
                        r.push(EmptyState::padded_quiet(
                            "No Zama operations recorded yet.",
                            cx,
                        ));
                    } else {
                        for op in s.journal.operations.iter().take(8) {
                            let tx = op
                                .tx_hash
                                .as_deref()
                                .map(|h| format!(" · tx {}", mid(h, 16)))
                                .unwrap_or_default();
                            let note = sanitize_untrusted(
                                op.note.as_deref().unwrap_or(op.phase.display_label()),
                            );
                            let pill = StatusPill::label(
                                op.phase.display_label(),
                                NoticeTone::InfoBlue,
                                cx,
                            );
                            let mut right = UiSurface::bar().child(pill).when(
                                op.phase == ZamaOperationPhase::ReadyToFinish,
                                |b| {
                                    let rec = op
                                        .recipient
                                        .clone()
                                        .or_else(|| wallet_addr.clone())
                                        .unwrap_or_default();
                                    let amt = op
                                        .public_transition_amount_atomic
                                        .clone()
                                        .unwrap_or_else(|| "1".into());
                                    let cmd = C::Finalize(Box::new([
                                        op.op_id.clone(),
                                        op.asset_symbol.clone(),
                                        op.wrapper_address.clone(),
                                        rec,
                                        amt,
                                    ]));
                                    let id = format!("zama-fin-{}", op.op_id);
                                    b.child(pri(&id, "Finalize Unwrap", !can_sign, cmd))
                                },
                            );
                            if let Some(hash) = op.tx_hash.as_deref()
                                && let Some((explorer, url)) =
                                    cloak_core::evm_tx_explorer_url(11_155_111, hash)
                            {
                                right = right.child(Self::external_url_btn(
                                    (
                                        format!("zama-tx-{}", op.op_id),
                                        format!("View on {explorer}…"),
                                        "evm-tx-explorer",
                                    ),
                                    url,
                                    busy,
                                    cx,
                                ));
                            }
                            let ttl = format!("{} · {}", op.asset_symbol, mid(&op.op_id, 14));
                            let k_lbl =
                                cloak_ui_kit::Format::humanize_enum(&format!("{:?}", op.kind));
                            let sub = format!("{k_lbl} · {note}{tx}");
                            r.push(Row::sub(ttl, sub, right, cx));
                            let steps = zama_op_steps(op.phase);
                            r.push(
                                UiSurface::padded(UiSurface::step_progress(
                                    format!("zama-steps-{}", op.op_id),
                                    &steps,
                                    cx,
                                ))
                                .into_any_element(),
                            );
                        }
                    }
                }
                ("zama-activity-group", r)
            }
        };

        let title = pick(
            ZAMA_MAINNET_AUDITED,
            "Zama Mainnet Audited",
            "Zama Sepolia v1 — Confidential Tokens (Mainnet Locked)",
        );
        let body = "Balances and amounts are encrypted onchain; addresses and activity remain \
                    visible. Decrypted amounts stay strictly in volatile memory and off cloud \
                    prompts/logs.";
        let anon_b = "Zama encrypts balances and amounts, while addresses and transactions \
                      stay public on Sepolia. Switch to Normal Web (with Tor) to run live \
                      Zama operations.";
        let w_ttl = "Onchain Wrapper Verification";
        FormPageBuilder::new("zama-panel")
            .gap(12.)
            .banner(NoticeTone::SecurityOrange, title, Some(body.into()), cx)
            .bare_section("zama-lifecycle-group", cx)
            .row(runtime_row)
            .when_some(pack_notice, |p, banner| p.row(banner))
            .row(pack_row)
            .when(sess.security_profile == SecurityProfile::AnonCloud, |p| {
                let b =
                    PostureBanner::new(NoticeTone::SecurityOrange, "Blocked in Anonymous Cloud");
                p.row(b.body(anon_b).render(cx))
            })
            .sub(w_ttl, wrap_sub, ver_btn, cx)
            .standalone(tab_bar, cx)
            .bare_section(sec_id, cx)
            .rows(rows)
            .finish(cx)
    }
}
