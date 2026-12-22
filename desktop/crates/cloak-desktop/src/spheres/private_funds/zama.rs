//! Native GPUI Private Funds Zama Confidential Tokens (`Assets · Access · Activity`) workspace.
//!
//! Enforces live `ConfidentialTokenWrappersRegistry` `isValid` verification, host-owned secp256k1
//! custody, 3-category `"Who can see or spend?"` Access view + agent disclosure grants, and
//! volatile-only balance reveals wiped unconditionally on teardown.

use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::zama::{
    SEPOLIA_ACL_CONTRACT_ADDRESS, SEPOLIA_USDC_ADDRESS, SEPOLIA_WRAPPER_REGISTRY_ADDRESS,
    ZAMA_MAINNET_AUDITED, ZamaAccessGrantRequest, ZamaNetwork, ZamaOperationKind as Op,
    ZamaOperationPhase, ZamaProposalStatus, ZamaTokenObserverPolicy as ObsPol,
    ZamaWrapperVerificationStatus as WrapSt,
};
use cloak_desktop_service::{DesktopService, ServiceError, ZamaActionRequest, ZamaServiceSnapshot};
use cloak_ui_kit::{
    ActionBar, Btn, EmptyState, FormPageBuilder, Format, NoticeTone, PostureBanner, Row,
    SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{readout_row, wipe_secret_string};
use crate::workspace::WorkspaceWindow;

use super::models::mask_if_shielded;
use super::rail_panels::RailPanel;
use super::state::{
    InputBinder, PrivateFundsUiState, ensure_rail_inputs, replace_secret, sync_input_pairs,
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

fn set_z<const I: usize>(s: &mut PrivateFundsUiState, v: String) {
    let (_, cap, secret, _) = ZAMA_SPECS[I];
    if secret {
        replace_secret(&mut s.zama.drafts[I], v, cap);
    } else {
        s.zama.drafts[I] = v;
    }
}

const ZAMA_SETTERS: [fn(&mut PrivateFundsUiState, String); 8] = [
    set_z::<0>, set_z::<1>, set_z::<2>, set_z::<3>, set_z::<4>, set_z::<5>, set_z::<6>, set_z::<7>,
];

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

    pub(super) fn clear_secrets(&mut self) {
        for idx in [Z_IMPORT, Z_RELAYER] {
            if !self.drafts[idx].is_empty() {
                wipe_secret_string(&mut self.drafts[idx]);
                self.pending_sync_inputs = true;
            }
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
            self.pending_sync_inputs = true;
            self.drafts[Z_RECIP].clear();
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: ZamaServiceSnapshot) {
        if snap.network == self.network {
            self.snapshot = Some(snap);
            self.snapshot_loaded = true;
        }
    }

    fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        self.inputs = Some(std::array::from_fn(|i| {
            let (ph, cap, secret, _) = ZAMA_SPECS[i];
            b.field(ph, &self.drafts[i], cap, secret, ZAMA_SETTERS[i])
        }));
        b.finish()
    }
}

pub(super) fn ensure_zama_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    ensure_rail_inputs(w, cx, wid, |st, b| {
        st.zama.inputs.is_none().then(|| st.zama.create_inputs(b))
    });
}

pub(super) fn sync_zama_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    let pairs = with_window_state(cx, wid, |s| {
        s.zama.pending_sync_inputs = false;
        let ins = s.zama.inputs.as_ref()?;
        let out = std::array::from_fn::<_, 8, _>(|i| (ins[i].clone(), s.zama.drafts[i].clone()));
        Some(out)
    });
    sync_input_pairs(w, cx, pairs.into_iter().flatten());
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

fn zama_agent_req(
    action: &str,
    wrap: Option<String>,
    label: Option<String>,
    gid: Option<String>,
    exp: Option<i64>,
) -> ZamaAccessGrantRequest {
    ZamaAccessGrantRequest {
        action: action.into(),
        network: Some("sepolia".into()),
        target_address: None,
        wrapper_address: wrap,
        label,
        grant_id: gid,
        expires_at_unix: exp,
        allow_wildcard: false,
        allow_unbounded_expiry: false,
        broadcast_tx_hash: None,
    }
}

impl WorkspaceWindow {
    fn z_snap(
        &self,
        r: Result<ZamaServiceSnapshot, ServiceError>,
        ok: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.pf_update(cx, |s| match r {
            Ok(snap) => {
                s.zama.apply_snapshot(snap);
                s.set_status(ok);
            }
            Err(e) => s.set_error(e.to_string()),
        });
    }

    fn zama_refresh_snapshot(&self, cx: &mut Context<Self>) {
        let net = with_window_state(cx, &self.window_id, |s| s.zama.network);
        let run = move |svc: DesktopService| svc.zama_snapshot(net);
        let done = |t: &mut Self, snap, cx: &mut Context<Self>| {
            t.pf_update(cx, |s| s.zama.apply_snapshot(snap));
        };
        self.pf_rail_bg(false, |s| &mut s.zama.busy_gen, run, done, cx);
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
        let run = move |svc| work(svc, net);
        let done = move |t: &mut Self, res, cx: &mut Context<Self>| {
            t.z_snap(res, ok, cx);
            t.refresh_private_rails_runtime_status(cx);
        };
        self.pf_rail_bg(false, |s| &mut s.zama.busy_gen, run, done, cx);
    }

    fn z_exec(&self, prompt: String, req: ZamaActionRequest, cx: &mut Context<Self>) {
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
        let fence = (
            live.service_generation,
            live.policy_epoch,
            live.tor_available,
        );
        self.pf_presence_op(
            prompt,
            super::PresenceGate {
                fence,
                slot_of: |s| &mut s.zama.busy_gen,
                ui_gen,
                seq,
            },
            |_, _| true,
            move |svc, pres| svc.zama_execute_action(&req, &sender, &pres),
            |t, res, cx| {
                t.pf_update(cx, |s| match res {
                    Ok(op) => {
                        let ph = op.phase.display_label();
                        s.set_status(format!(
                            "Zama {} broadcast ({ph}). Track confirmation in Activity.",
                            op.asset_symbol
                        ));
                    }
                    Err(e) => s.set_error(e.to_string()),
                });
                t.zama_refresh_snapshot(cx);
            },
            cx,
        );
    }

    fn run_zama(&self, cmd: ZamaCmd, cx: &mut Context<Self>) {
        use ZamaCmd as C;
        let mid = Format::middle_truncate;
        match cmd {
            C::Verify => {
                let m = "Verified Zama Sepolia wrapper & observer policy onchain.";
                self.z_bg(m, |s, n| s.zama_verify_wrapper_onchain(n), cx);
            }
            C::Create => {
                let r = self.service.zama_create_wallet();
                self.z_snap(r, "Created host-managed Sepolia Zama wallet.", cx);
            }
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
                let (tgt, msg) = match kind {
                    Op::MakeConfidential => {
                        let m = format!(
                            "Make {amt} atomic Sepolia USDC confidential (exact approve + wrap)"
                        );
                        (holder, m)
                    }
                    Op::ConfidentialTransfer => {
                        let s = mid(&rec, 20);
                        (
                            rec,
                            format!("Send {amt} atomic cUSDC confidentially to {s}"),
                        )
                    }
                    _ => {
                        let t = if rec.is_empty() { holder } else { rec };
                        let m = format!(
                            "Convert {amt} atomic cUSDC to public USDC (transfer will be public)"
                        );
                        (t, m)
                    }
                };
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
                    match r {
                        Ok(()) => {
                            let m = "Saved host-injected Zama relayer API key.";
                            self.pf_update(cx, |s| s.set_status(m));
                            self.zama_refresh_snapshot(cx);
                        }
                        Err(e) => self.pf_update(cx, |s| s.set_error(e.to_string())),
                    }
                }
            }
            C::Watch => {
                let a = with_window_state(cx, &self.window_id, |s| s.zama.drafts[Z_WATCH].clone());
                let r = self.service.zama_set_watch_only_wallet(&a);
                self.z_snap(r, "Set watch-only Sepolia address.", cx);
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
                let cap = if dec { 24 * 90 } else { 24 * 30 };
                let (tgt, hrs) = with_window_state(cx, &self.window_id, |s| {
                    let h = s.zama.drafts[Z_HOURS].trim().parse::<u64>().unwrap_or(24);
                    (s.zama.drafts[Z_TARGET].trim().to_owned(), h.clamp(1, cap))
                });
                let exp = (Utc::now().timestamp().max(0) as u64).saturating_add(hrs * 3600);
                let s = mid(&tgt, 18);
                let msg = if dec {
                    format!("Grant contract-scoped Zama ACL read access to {s} for {hrs}h")
                } else {
                    format!(
                        "Grant time-limited ERC-7984 spend operator to {s} (no spending budget cap)"
                    )
                };
                self.z_exec(msg, zama_req(kind, wrap, tgt, "0".into(), Some(exp)), cx);
            }
            C::Revoke(kind, wrap, tgt) => {
                let s = mid(&tgt, 18);
                let msg = if kind == Op::RevokeDecryption {
                    format!("Revoke Zama ACL read delegation for {s}")
                } else {
                    format!("Revoke ERC-7984 operator {s}")
                };
                self.z_exec(msg, zama_req(kind, wrap, tgt, "0".into(), None), cx);
            }
            C::GrantAgent(wrap) => {
                let (lbl, hrs) = with_window_state(cx, &self.window_id, |s| {
                    let h = s.zama.drafts[Z_HOURS].trim().parse::<i64>().unwrap_or(24);
                    (
                        s.zama.drafts[Z_LABEL].trim().to_owned(),
                        h.clamp(1, 24 * 30),
                    )
                });
                let lbl = if lbl.is_empty() {
                    "Local Personal Agent".into()
                } else {
                    lbl
                };
                let exp = Some(Utc::now().timestamp() + hrs * 3600);
                let req = zama_agent_req("grant_agent_balance", Some(wrap), Some(lbl), None, exp);
                let r = self.service.zama_manage_access_grant_local(req);
                self.z_snap(
                    r,
                    "Granted time-limited agent balance-disclosure scope.",
                    cx,
                );
            }
            C::RevokeAgent(gid) => {
                let req = zama_agent_req("revoke_agent_balance", None, None, Some(gid), None);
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

    pub(super) fn panel_zama_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        use ZamaCmd as C;
        let (st, sess) = (panel.state, panel.session);
        let z = &st.zama;
        if !z.snapshot_loaded && z.busy_gen.is_none() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |t, cx| t.zama_refresh_snapshot(cx));
            });
        }
        let runtime_row = self.rail_runtime_status_row(st, cx);
        let set_tab =
            |t: &mut Self, tab, cx: &mut Context<Self>| t.pf_update(cx, |s| s.zama.tab = tab);
        let tab_bar =
            SectionTabs::view_choices("zama-tab", ZamaWorkspaceTab::ALL, z.tab, set_tab, cx);
        let cx: &Context<Self> = cx;
        let snap = z.snapshot.as_ref();
        let (busy, hidden, locked) = (z.busy_gen.is_some(), st.privacy_shield_hidden, sess.locked);
        let allowed = snap.is_some_and(|s| s.egress.allowed)
            && !locked
            && !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::PrivateCloud;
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
        let (dis, wdis) = (!can_sign || !wrap_ok, busy || locked);
        let mk = |id: String, l: &'static str, k: Btn, d: bool, cmd: C| {
            let cb = cx.listener(move |t, _, _, cx| t.run_zama(cmd.clone(), cx));
            Btn::of(id, l, k, d, cb)
        };
        let pri = |id: &str, l, d, c| mk(id.into(), l, Btn::Primary, d, c);
        let act = |id: &str, l, d, c| mk(id.into(), l, Btn::Ghost, d, c);
        let inp = |id: &'static str, w: f32, s: &Entity<InputState>| {
            UiSurface::flex_input(id, w, s, false).into_any_element()
        };
        let bar3 = |id: &'static str, a, b, c| {
            ActionBar::new(id)
                .padded(true)
                .secondary(a)
                .secondary(b)
                .primary(c)
                .render(cx)
                .into_any_element()
        };
        let open_row = |ttl, sub: String, id: &'static str, l: &'static str| {
            let cb = cx.listener(|t, _, w, cx| {
                ensure_zama_inputs(w, cx, &t.window_id);
                cx.notify();
            });
            Row::sub(ttl, sub, Btn::ghost(id, l, cb), cx)
        };

        let wrap_sub = match verified {
            Some(w) if w.verification_status == WrapSt::VerifiedValid => {
                format!(
                    "Verified Valid (isValid=true) · Wrapper {}",
                    mid(&w.wrapper_address, 22)
                )
            }
            Some(w) if w.verification_status == WrapSt::Revoked => {
                format!(
                    "REVOKED WRAPPER ({}) — All actions blocked",
                    mid(&w.wrapper_address, 22)
                )
            }
            _ => {
                let r = mid(SEPOLIA_WRAPPER_REGISTRY_ADDRESS, 18);
                format!("Unverified · Registry {r} · Telemetry OFF")
            }
        };
        let flgs = (
            snap.is_some_and(|s| s.worker_staged),
            Btn::Ghost,
            !panel.policy.network_allowed,
        );
        let lbls = ("Pack Verified", "Verify Runtime Pack");
        let chk = |t: &Self| t.verify_pack("anon_funds_zama");
        let pack_btn = self.verify_button("zama-check-pack", lbls, flgs, chk, |_, _| {}, cx);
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
                let mut r = vec![Row::sub("Cloak Zama Custody Boundary", c_sub, cb, cx)];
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
                    let r_in = inp("zama-act-recip", 210., &ins[Z_RECIP]);
                    let a_in = inp("zama-act-amt", 160., &ins[Z_AMT]);
                    r.push(Row::field_strip([r_in, a_in]));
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
                    let p_in = inp("zama-imp-pk", 180., &ins[Z_IMPORT]);
                    let p_b = act("zama-import-btn", "Import Key", wdis, C::Secret(Z_IMPORT));
                    let w_in = inp("zama-watch-addr", 160., &ins[Z_WATCH]);
                    let w_b = act("zama-watch-btn", "Watch-Only", wdis, C::Watch);
                    let k_in = inp("zama-relayer-key", 160., &ins[Z_RELAYER]);
                    let k_b = act(
                        "zama-save-relayer",
                        "Save Relayer Key",
                        wdis,
                        C::Secret(Z_RELAYER),
                    );
                    r.push(Row::field_strip([
                        p_in,
                        p_b.into_any_element(),
                        w_in,
                        w_b.into_any_element(),
                        k_in,
                        k_b.into_any_element(),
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
                        .filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval);
                    for p in pend {
                        let tag = p
                            .batch_label
                            .as_deref()
                            .map(|b| format!(" [{b}]"))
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
                        let sub = format!("By {} · {}", p.proposed_by, p.rationale);
                        r.push(Row::sub(ttl, sub, Btn::pair(ok, no), cx));
                    }
                }
                ("zama-assets-group", r)
            }
            ZamaWorkspaceTab::Access => {
                let obs = match verified.map(|w| &w.observer_policy) {
                    Some(ObsPol::Appointed { observer_address, checked_at_block, .. }) => format!(
                        "Observer appointed by wrapper owner: {} (block {checked_at_block}). \
                         Holders cannot revoke wrapper-owner observers.",
                        mid(observer_address, 22)
                    ),
                    Some(ObsPol::NoneDetected { checked_at_block, .. }) => {
                        format!("None detected at block {checked_at_block} (controlled by wrapper owner).")
                    }
                    Some(ObsPol::Unknown { reason, .. }) => format!("Unknown — {reason}"),
                    None => "Unknown — run Verify Wrapper Onchain to inspect wrapper-owner observer policy.".into(),
                };
                let o_ttl = "3. Token-Level Observers (Wrapper-Owner Controlled)";
                let mut r = vec![readout_row(
                    "zama-access-observers",
                    o_ttl,
                    obs,
                    "Not holder-revocable",
                    cx,
                )];
                if let Some(ref ins) = z.inputs {
                    let t_in = inp("zama-acc-target", 210., &ins[Z_TARGET]);
                    let l_in = inp("zama-acc-label", 150., &ins[Z_LABEL]);
                    let h_in = inp("zama-acc-hrs", 90., &ins[Z_HOURS]);
                    r.push(Row::field_strip([t_in, l_in, h_in]));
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
                    for g in &s.journal.decryption_grants {
                        let cmd = C::Revoke(
                            Op::RevokeDecryption,
                            wrap.clone(),
                            g.delegate_address.clone(),
                        );
                        let id = format!("zama-rev-dec-{}", g.grant_id);
                        let b = act(&id, "Revoke Onchain", dis, cmd);
                        let ttl = format!("1. Viewer · {} ({:?})", g.label, g.status);
                        let sub = format!("Delegate {}", mid(&g.delegate_address, 22));
                        r.push(Row::sub(ttl, sub, b, cx));
                    }
                    for g in &s.journal.operator_grants {
                        let cmd = C::Revoke(
                            Op::RevokeOperator,
                            g.wrapper_address.clone(),
                            g.operator_address.clone(),
                        );
                        let id = format!("zama-rev-op-{}", g.grant_id);
                        let b = act(&id, "Revoke Onchain", !can_sign, cmd);
                        let ttl = format!("2. Spender · {} ({:?})", g.label, g.status);
                        let sub = format!(
                            "Operator {} · {}",
                            mid(&g.operator_address, 20),
                            g.budget_cap_caveat
                        );
                        r.push(Row::sub(ttl, sub, b, cx));
                    }
                    for g in &s.journal.agent_balance_grants {
                        let active = g.is_active_at(Utc::now());
                        let id = format!("zama-rev-ag-{}", g.grant_id);
                        let b = act(
                            &id,
                            "Revoke",
                            wdis || !active,
                            C::RevokeAgent(g.grant_id.clone()),
                        );
                        let st_l = pick(active, "Active", "Revoked/Expired");
                        let ttl = format!("Agent Disclosure · {} ({st_l})", g.caller_label);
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
                        for op in &s.journal.operations {
                            let tx = op
                                .tx_hash
                                .as_deref()
                                .map(|h| format!(" · tx {}", mid(h, 16)))
                                .unwrap_or_default();
                            let note = op.note.as_deref().unwrap_or(op.phase.display_label());
                            let pill = StatusPill::label(
                                op.phase.display_label(),
                                NoticeTone::InfoBlue,
                                cx,
                            );
                            let right = UiSurface::bar().child(pill).when(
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
                            let ttl = format!("{} · {}", op.asset_symbol, mid(&op.op_id, 14));
                            let sub = format!("{:?} · {note}{tx}", op.kind);
                            r.push(Row::sub(ttl, sub, right, cx));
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
                      stay public on Sepolia. Switch to All modes (with Tor) to run live \
                      Zama operations.";
        let w_ttl = "Zama Sepolia Runtime Pack & Onchain Wrapper Verification";
        let page = FormPageBuilder::new("zama-panel")
            .gap(12.)
            .banner(NoticeTone::SecurityOrange, title, Some(body.into()), cx)
            .bare_section("zama-lifecycle-group", cx)
            .row(runtime_row)
            .when(sess.security_profile == SecurityProfile::AnonCloud, |p| {
                let b =
                    PostureBanner::new(NoticeTone::SecurityOrange, "Blocked in Anonymous Cloud");
                p.row(b.body(anon_b).render(cx))
            })
            .sub(w_ttl, wrap_sub, Btn::pair(pack_btn, ver_btn), cx)
            .standalone(tab_bar, cx)
            .bare_section(sec_id, cx)
            .rows(rows)
            .finish(cx);
        div().w_full().min_w_0().child(page)
    }
}
