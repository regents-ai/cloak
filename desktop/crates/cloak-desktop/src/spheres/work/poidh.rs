//! POIDH v3 proof bounties. Only the review drawer signs prepared operations.
#[cfg(feature = "pack-work-markets")]
use super::pick;
use super::schema::WorkProposalDrawer;
#[cfg(feature = "pack-work-markets")]
use super::schema::{LiveLoadState, WorkItemRow, WorkTabId};
#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, ju,
    render_view_blocks_with_slots, spawn_blocking_guarded, spawn_path_picker, work_subview_visible,
};
use super::state::{Cx, WorkWorkbenchView};
#[cfg(feature = "pack-work-markets")]
use crate::shared_shell::ShellHandle;
#[cfg(feature = "pack-work-markets")]
use crate::spheres::shared_integration::{
    copy_ephemeral_secret, default_struct, wipe_opt_secret, wipe_secret_string,
};
use crate::state::AppSession;
#[cfg(feature = "pack-work-markets")]
use crate::state::{CloakSphere, GuardToken, spawn_guarded};
#[cfg(feature = "pack-work-markets")]
use cloak_core::poidh::*;
#[cfg(feature = "pack-work-markets")]
use cloak_core::trust_bundle::decode_standard_base64;
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::DesktopService;
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::poidh::{
    build_poidh_chat_prompt, build_poidh_rpc_policy, execute_prepared_poidh_summary,
    parse_eth_to_wei, private_terms,
};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::poidh_view::{
    PoidhCmd, PoidhTab, PoidhViewInput, SLOT_ACCOUNT, SLOT_ACT_CLAIM, SLOT_ACT_ETH,
    SLOT_CLAIM_DESC, SLOT_CLAIM_PROOF, SLOT_CLAIM_TITLE, SLOT_CREATE_DESC, SLOT_CREATE_ETH,
    SLOT_CREATE_TITLE, SLOT_IMPORT_KEY, SLOT_LINK, SLOT_LOOKUP_ACCOUNT, SLOT_MEDIA_BASE,
    SLOT_NOTICES, SLOT_PIN_CRED, SLOT_SHIELD_ETH, SLOT_SHIELD_TO, build_poidh_blocks,
};
#[cfg(not(feature = "pack-work-markets"))]
use cloak_ui_kit::EmptyState;
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{BreakUiHarness, Format, InputCap};
use cloak_ui_kit::{BreakUiMode, UiSurface};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use serde_json::Value;
#[cfg(feature = "pack-work-markets")]
use std::collections::BTreeMap;
#[cfg(feature = "pack-work-markets")]
use std::ops::Index;
#[cfg(feature = "pack-work-markets")]
use std::path::{Path, PathBuf};
#[cfg(feature = "pack-work-markets")]
use std::sync::Arc;
#[cfg(feature = "pack-work-markets")]
use std::time::Duration;

#[cfg(feature = "pack-work-markets")]
type PanelCx<'a> = Context<'a, PoidhPanelView>;
#[cfg(feature = "pack-work-markets")]
type Field = Entity<InputState>;

#[cfg(feature = "pack-work-markets")]
#[derive(Clone, Copy)]
enum PF {
    Link,
    Account,
    ClaimTitle,
    ClaimDesc,
    ClaimProof,
    ActEth,
    ActClaim,
    CreateTitle,
    CreateDesc,
    CreateEth,
    ImportKey,
    PinJwt,
    PinKubo,
    ShieldTo,
    ShieldEth,
}

#[cfg(feature = "pack-work-markets")]
const PF_SPECS: [(&str, usize, bool); 15] = [
    ("poidh.xyz/base/bounty/1271 or proof URL", 2048, false),
    ("0x address or leave blank for this wallet", 42, false),
    ("Claim title", 200, false),
    ("What the proof shows", 4000, false),
    ("https:// or ipfs://", 2048, false),
    ("Contribution in ETH", 60, false),
    ("On-chain claim number", 20, false),
    ("Bounty title", 200, false),
    ("Requirements and proof to provide", 4000, false),
    ("Reward in ETH", 60, false),
    ("Private key in hex", 66, true),
    ("Pinata JWT", 4096, true),
    ("Local Kubo API", 512, false),
    ("Private Funds Base staging address", 42, false),
    ("Base ETH amount", 60, false),
];

#[cfg(feature = "pack-work-markets")]
struct Secret(String);
#[cfg(feature = "pack-work-markets")]
impl Drop for Secret {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.0);
    }
}

#[cfg(feature = "pack-work-markets")]
struct ClaimMedia {
    image: Arc<Image>,
    caption: String,
    verified_via_tor: bool,
}

#[cfg(feature = "pack-work-markets")]
struct PoidhInputs(Vec<Field>);
#[cfg(feature = "pack-work-markets")]
impl Index<PF> for PoidhInputs {
    type Output = Field;
    fn index(&self, k: PF) -> &Field {
        &self.0[k as usize]
    }
}

#[cfg(feature = "pack-work-markets")]
impl PoidhInputs {
    fn new(w: &mut Window, cx: &mut PanelCx) -> Self {
        let fields: Vec<_> = PF_SPECS
            .iter()
            .map(|&(ph, cap, sec)| {
                let f = cx.new(|cx| InputCap::capped_input(w, cx, ph, cap).masked(sec));
                cx.subscribe(&f, |v, ed, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        if v.ui
                            .inputs
                            .as_ref()
                            .is_some_and(|i| ed == i[PF::ShieldTo] || ed == i[PF::ShieldEth])
                        {
                            v.ui.shield_ack = false;
                        }
                        cx.notify();
                    }
                })
                .detach();
                f
            })
            .collect();
        set(
            &fields[PF::PinKubo as usize],
            "http://127.0.0.1:5001",
            w,
            cx,
        );
        Self(fields)
    }

    fn get(&self, k: PF, cx: &App) -> String {
        self[k].read(cx).value().trim().to_owned()
    }

    fn set(&self, k: PF, val: &str, w: &mut Window, cx: &mut App) {
        set(&self[k], val, w, cx);
    }
}

#[cfg(feature = "pack-work-markets")]
fn set(f: &Field, v: &str, w: &mut Window, cx: &mut App) {
    f.update(cx, |s, cx| s.set_value(v, w, cx));
}

#[cfg(feature = "pack-work-markets")]
fn clear_secret(f: &Field, w: &mut Window, cx: &mut App) {
    f.update(cx, |s, cx| {
        s.set_masked(true, w, cx);
        s.set_value("", w, cx);
    });
}

#[cfg(feature = "pack-work-markets")]
fn fld(label: &'static str, f: &Field) -> Div {
    UiSurface::col()
        .gap_1()
        .child(UiSurface::heading_xs(label))
        .child(Input::new(f).aria_label(label))
}

#[cfg(feature = "pack-work-markets")]
fn rpc_policy(
    p: WorkPosture,
    prefer_tor: bool,
    proxy: Option<String>,
) -> Result<PoidhRpcPolicy, String> {
    build_poidh_rpc_policy(
        p.profile,
        p.offline,
        p.is_online(),
        p.tor_available,
        prefer_tor,
        proxy,
    )
}

#[cfg(feature = "pack-work-markets")]
async fn owner_presence(
    svc: DesktopService,
    prompt: String,
    start: WorkPosture,
) -> Result<WorkPosture, String> {
    if svc.is_fixture_mode() {
        return Err("Owner confirmation requires a live session.".into());
    }
    let pres = svc
        .request_owner_presence_async(prompt, start.service_generation)
        .recv()
        .await
        .map_err(|_| "Owner confirmation interrupted.")?
        .map_err(|e| e.to_string())?;
    let live = svc.snapshot().map_err(|e| e.to_string())?;
    let now = WorkPosture::from_snapshot(&live);
    let bad = !pres.is_verified()
        || pres.auth_generation() != live.service_generation
        || live.locked
        || now != start;
    if bad {
        return Err("Owner session changed. Review the request again.".into());
    }
    Ok(now)
}

#[cfg(not(feature = "pack-work-markets"))]
impl WorkWorkbenchView {
    pub(super) fn render_poidh_panel_view(
        &self,
        _s: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        UiSurface::col().child(
            EmptyState::new(
                "poidh-pack-disabled",
                "Work Markets pack not installed",
                "Enable the optional `pack-work-markets` feature to browse POIDH bounties.",
            )
            .render(cx),
        )
    }

    pub(super) fn execute_poidh_approved_drawer(&mut self, _ds: &WorkProposalDrawer, _cx: &mut Cx) {
    }

    pub(super) fn dismiss_poidh_approved_drawer(&mut self, _ds: &WorkProposalDrawer, _cx: &mut Cx) {
    }

    pub(super) fn reconcile_poidh_pending_ops(&mut self, _cx: &mut Cx) {}
}

#[cfg(not(feature = "pack-work-markets"))]
pub(super) fn on_poidh_break_ui_changed(_window_id: &str, _mode: BreakUiMode, _cx: &mut App) {}

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    pub(super) fn render_poidh_panel_view(
        &self,
        s: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let work = cx.entity().downgrade();
        let panel =
            WindowPanelRegistry::<PoidhPanelView>::get_or_insert(&self.window_id, cx, |cx| {
                PoidhPanelView::new(self, work, cx)
            });
        if s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            panel.update(cx, |v, cx| {
                if v.is_visible {
                    v.hide(cx);
                }
            });
        }
        panel
    }

    fn poidh_guard(&self, req_tor: bool, cx: &App) -> Option<GuardToken> {
        let ok = self.active_tab == WorkTabId::Poidh
            && WorkPosture::from_session(self.session.read(cx)).is_online();
        ok.then(|| {
            self.work_guard(
                self.local.poidh_slot.gen_id,
                req_tor || self.local.poidh_via_tor,
                cx,
            )
        })
        .flatten()
    }

    fn poidh_exec_guard(&self, req_tor: bool, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        let ok = self.break_ui_mode(cx) == BreakUiMode::Normal
            && WorkPosture::from_session(s).is_online();
        ok.then(|| {
            GuardToken::from_session(
                s,
                self.local.poidh_slot.gen_id,
                Some(WorkTabId::Poidh.slug()),
                req_tor || self.local.poidh_via_tor,
            )
        })
        .flatten()
    }

    fn poidh_ops(&mut self, cx: &mut Cx) -> Option<&[PoidhOpRecord]> {
        if self.local.poidh.loaded().is_none() {
            self.load_poidh_state(cx);
        }
        self.local.poidh.loaded().map(|l| l.ops.as_slice())
    }

    fn review_poidh(&mut self, id: &str, cx: &mut Cx) {
        self.load_poidh_state(cx);
        let row = self
            .rows_by_tab
            .get(&WorkTabId::Poidh)
            .and_then(|rs| rs.iter().find(|r| r.id == id));
        if self.local.poidh.loaded().is_some()
            && let Some(r) = row.filter(|r| r.proposal_operation_id.is_some()).cloned()
        {
            self.select_row_id(r.id.clone(), cx);
            self.open_proposal_for_row(&r, cx);
        } else {
            let m = "Proposal unavailable or expired. Refresh the queue and prepare a new quote.";
            self.fail(m, cx);
        }
    }

    pub(super) fn execute_poidh_approved_drawer(&mut self, ds: &WorkProposalDrawer, cx: &mut Cx) {
        let Some(ops) = self.poidh_ops(cx) else {
            return;
        };
        let Some(op) = ops
            .iter()
            .find(|o| o.op_id == ds.row_id && o.status == PoidhOpStatus::Prepared)
            .cloned()
        else {
            return self.fail(
                "Prepared transaction unavailable. Refresh local operations.",
                cx,
            );
        };
        let row =
            WorkItemRow::from_poidh_op(&op, chrono::Utc::now(), Some(ds.posture.policy_epoch));
        if row.proposal_operation_id.is_none() || !ds.clear_sign_lines.ends_with(&row.detail_notes)
        {
            return self.fail("The quote changed or expired. Review a fresh quote.", cx);
        }
        let req_tor = self.local.poidh_via_tor || op.verified_via_tor;
        let prompt = format!(
            "Sign and broadcast {} on {} for {} plus up to {} in fees.",
            op.action_label,
            op.network.display_name(),
            op.value_eth,
            op.estimated_max_fee_eth
        );
        self.local.poidh_slot.cancel();
        self.local.poidh_slot_read_only = false;
        let chk = owner_presence(self.service.clone(), prompt, ds.posture);
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.local.poidh_slot.abort, None),
            move |v, cx| v.poidh_guard(req_tor, cx),
            chk,
            move |v, res, cx| {
                v.local.poidh_slot.finish();
                let live = match res {
                    Ok(p) => p,
                    Err(e) => return v.fail(e, cx),
                };
                let Some(d) = v.proposal_drawer.as_ref() else {
                    return cx.notify();
                };
                let valid = d.row_id == op.op_id
                    && d.stale_reason.is_none()
                    && d.ack_checked
                    && d.bound_revision == v.fetch_token.revision
                    && d.operation_id == "poidh.review_prepared_tx.v3"
                    && d.clear_sign_lines.ends_with(&row.detail_notes);
                if !valid {
                    let m = "Review changed during confirmation. Open the transaction again.";
                    return v.fail(m, cx);
                }
                let proxy = v.live_tor_proxy_uri(live.tor_available);
                let policy = match rpc_policy(live, req_tor || v.local.poidh_via_tor, proxy) {
                    Ok(p) => p,
                    Err(e) => return v.fail(e, cx),
                };
                let dir = v.service.data_dir();
                let op_id = op.op_id.clone();
                let fut = async move {
                    execute_prepared_poidh_summary(
                        &dir,
                        &op.op_id,
                        &op.reviewed_intent_hash,
                        &policy,
                    )
                    .await
                };
                v.run_poidh_ops(Some(op_id), req_tor, fut, cx);
            },
        );
        if ok {
            self.local.poidh_slot.busy = true;
            self.succeed("Waiting for owner confirmation…", cx);
        } else {
            self.fail("Session changed. Review the transaction again.", cx);
        }
    }

    fn run_poidh_ops(
        &mut self,
        id: Option<String>,
        req_tor: bool,
        work: impl Future<Output = Result<String, String>> + Send + 'static,
        cx: &mut Cx,
    ) {
        let read_only = id.is_none();
        self.local.poidh_slot.cancel();
        self.local.poidh_slot_read_only = read_only;
        let ok = self.poidh_guard(req_tor, cx).is_some()
            && spawn_guarded(
                self,
                cx,
                &self.service,
                (&self.local.poidh_slot.abort, None),
                move |v, cx| {
                    if read_only {
                        v.poidh_guard(req_tor, cx)
                    } else {
                        v.poidh_exec_guard(req_tor, cx)
                    }
                },
                work,
                move |v, mut res, cx| {
                    v.local.poidh_slot_read_only = false;
                    v.local.poidh_slot.finish();
                    if !(v.is_visible && v.active_tab == WorkTabId::Poidh) {
                        v.local.poidh = LiveLoadState::NotLoaded;
                        return cx.notify();
                    }
                    v.load_poidh_state(cx);
                    if let (Some(id), Err(e), Some(l)) = (&id, &mut res, v.local.poidh.loaded())
                        && let Some(op) = l.ops.iter().find(|o| &o.op_id == id)
                        && let Some(h) = &op.tx_hash
                    {
                        let st = cloak_ui_kit::Format::humanize_enum(&format!("{:?}", op.status));
                        *e = format!("{st} · {h} · {e}");
                    }
                    if let Some(d) = &mut v.proposal_drawer
                        && id.as_ref() == Some(&d.row_id)
                    {
                        d.outcome_status = Some(match &res {
                            Ok(m) | Err(m) => m.clone(),
                        });
                    }
                    match res {
                        Ok(m) => v.succeed(m, cx),
                        Err(e) => v.fail(e, cx),
                    }
                },
            );
        if ok {
            self.succeed("Checking POIDH transaction status…", cx);
        } else {
            self.local.poidh_slot_read_only = false;
            self.fail("Session changed. Refresh local operations.", cx);
        }
    }

    pub(super) fn dismiss_poidh_approved_drawer(&mut self, ds: &WorkProposalDrawer, cx: &mut Cx) {
        if self.local.poidh_slot.busy {
            self.local.poidh_slot.cancel();
        }
        self.dismiss_poidh(&ds.row_id, cx);
    }

    fn dismiss_poidh(&mut self, id: &str, cx: &mut Cx) {
        if self
            .unlocked_snapshot("Unlock Cloak to dismiss this proposal.", cx)
            .is_none()
        {
            return;
        }
        if self.local.poidh_slot.is_active() {
            return self.fail("Wait for the current POIDH operation to finish.", cx);
        }
        match dismiss_prepared_poidh_op(&self.service.data_dir(), id) {
            Ok(rm) => {
                if self
                    .proposal_drawer
                    .as_ref()
                    .is_some_and(|d| d.row_id == id)
                {
                    self.proposal_drawer = None;
                }
                self.load_poidh_state(cx);
                let m = pick(
                    rm,
                    "Unsigned proposal dismissed.",
                    "Proposal already removed.",
                );
                self.succeed(m, cx);
            }
            Err(e) => self.fail(e.to_string(), cx),
        }
    }

    pub(super) fn reconcile_poidh_pending_ops(&mut self, cx: &mut Cx) {
        self.reconcile_poidh(None, cx);
    }

    fn reconcile_poidh(&mut self, only: Option<&str>, cx: &mut Cx) {
        let Some(s) = self.unlocked_snapshot("Unlock Cloak to check POIDH receipts.", cx) else {
            return;
        };
        if self.local.poidh_slot.is_active() {
            return;
        }
        let mut tor = self.local.poidh_via_tor;
        let Some(ops) = self.poidh_ops(cx) else {
            return;
        };
        let pend = ops.iter().filter(|o| {
            only.is_none_or(|id| id == o.op_id)
                && matches!(
                    o.status,
                    PoidhOpStatus::Dispatching | PoidhOpStatus::Submitted
                )
        });
        tor |= pend.clone().any(|o| o.verified_via_tor);
        let ids: Vec<_> = pend.map(|o| o.op_id.clone()).collect();
        let live = WorkPosture::from_snapshot(&s);
        let policy = match rpc_policy(live, tor, self.live_tor_proxy_uri(s.tor_available)) {
            Ok(p) => p,
            Err(e) => return self.fail(e, cx),
        };
        if ids.is_empty() {
            let m = "No in-flight POIDH transactions awaiting on-chain reconciliation.";
            return self.succeed(m, cx);
        }
        let svc = self.service.clone();
        let fut = async move {
            let (mut ok, mut rev, mut wait, mut err) = (0, 0, 0, 0);
            for id in ids {
                if !svc
                    .snapshot()
                    .is_ok_and(|s| WorkPosture::from_snapshot(&s) == live)
                {
                    return Err("Session changed. Check receipts again.".into());
                }
                match reconcile_poidh_op(&svc.data_dir(), &id, &policy)
                    .await
                    .map(|o| o.status)
                {
                    Ok(PoidhOpStatus::Confirmed) => ok += 1,
                    Ok(PoidhOpStatus::Reverted) => rev += 1,
                    Ok(_) => wait += 1,
                    Err(_) => err += 1,
                }
            }
            let m = format!("{ok} confirmed · {rev} reverted · {wait} pending");
            if err > 0 {
                Err(format!("{m} · {err} checks failed. Retry reconciliation."))
            } else {
                Ok(m)
            }
        };
        self.run_poidh_ops(None, tor, fut, cx);
    }
}

#[cfg(feature = "pack-work-markets")]
default_struct! {
    struct PoidhUi {
        sub_tab: PoidhTab,
        notices: WorkNotices,
        feed_net: Option<PoidhNetwork>,
        solo_only: bool,
        open_only: bool,
        zero_claims: bool,
        feed_sort: PoidhFeedSort = PoidhFeedSort::Newest,
        cmp_a: Option<PoidhFeedItem>,
        cmp_b: Option<PoidhFeedItem>,
        last_sel: Option<String>,
        focused: Option<PoidhCanonicalId>,
        ver: Option<PoidhChainVerification>,
        indexed: Option<(Value, bool)>,
        claims: Vec<OnChainClaim>,
        claims_off: u64,
        claims_more: bool,
        media: BTreeMap<String, ClaimMedia>,
        acct: Option<(String, Value, bool)>,
        proof_src: Option<PathBuf>,
        proof_rep: Option<PoidhProofPreflightReport>,
        pinned: Option<PoidhPinnedClaimArtifact>,
        pending_uri: Option<String>,
        create_net: PoidhNetwork = PoidhNetwork::Base,
        create_open: bool = true,
        edit_draft: Option<String>,
        bals: Vec<PoidhChainBalance>,
        eth_usd: Option<PoidhEthUsdQuote>,
        lookup_net: PoidhNetwork = PoidhNetwork::Base,
        lookup_wd: Option<PoidhPendingWithdrawal>,
        pin_prov: PoidhPinningProvider = PoidhPinningProvider::PinataJwt,
        exported_key: Option<String>,
        clip_task: Option<Task<()>>,
        shield_ack: bool,
        shield_rec: Option<PoidhShieldTransferReceipt>,
        inputs: Option<PoidhInputs>,
        wipe_secrets: bool,
    }
}

#[cfg(feature = "pack-work-markets")]
impl PoidhUi {
    fn clear_inspector(&mut self) {
        self.ver = None;
        self.indexed = None;
        self.claims_off = 0;
        self.claims_more = false;
        self.claims.clear();
        self.media.clear();
    }

    fn clear_net(&mut self) {
        self.clear_inspector();
        self.bals.clear();
        self.eth_usd = None;
        self.lookup_wd = None;
        self.acct = None;
        self.cmp_a = None;
        self.cmp_b = None;
    }

    fn clear_session(&mut self) {
        self.inputs = None;
        self.edit_draft = None;
        self.last_sel = None;
        self.focused = None;
        self.proof_src = None;
        self.proof_rep = None;
        self.pinned = None;
        self.pending_uri = None;
        self.shield_rec = None;
    }
}

#[cfg(feature = "pack-work-markets")]
struct PoidhPanelView {
    window_id: String,
    service: DesktopService,
    session: Entity<AppSession>,
    shell: ShellHandle,
    work_view: WeakEntity<WorkWorkbenchView>,
    bound_win: Option<WindowId>,
    _close: Option<Subscription>,
    is_visible: bool,
    posture: WorkPosture,
    net_slot: WorkAsyncSlot,
    pres_slot: WorkAsyncSlot,
    file_slot: WorkAsyncSlot,
    ui: PoidhUi,
}

#[cfg(feature = "pack-work-markets")]
pub(super) fn on_poidh_break_ui_changed(window_id: &str, mode: BreakUiMode, cx: &mut App) {
    if mode != BreakUiMode::Normal
        && let Some(p) = WindowPanelRegistry::<PoidhPanelView>::get(window_id, cx)
    {
        p.update(cx, |v, cx| v.hide(cx));
    }
}

#[cfg(feature = "pack-work-markets")]
impl Drop for PoidhPanelView {
    fn drop(&mut self) {
        self.suspend();
    }
}

#[cfg(feature = "pack-work-markets")]
impl PoidhPanelView {
    fn new(
        work: &WorkWorkbenchView,
        work_view: WeakEntity<WorkWorkbenchView>,
        cx: &mut PanelCx,
    ) -> Self {
        cx.observe(&work.session, |v, _, cx| v.sync_posture(cx))
            .detach();
        if let Some(wb) = work_view.upgrade() {
            cx.observe(&wb, |v, w, cx| {
                let st = w.read(cx);
                let dropped = st.local.poidh_slot.busy
                    && st.proposal_drawer.as_ref().is_none_or(|d| !d.ack_checked);
                if dropped {
                    let weak = w.downgrade();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |w, cx| {
                            if w.local.poidh_slot.busy
                                && w.proposal_drawer.as_ref().is_none_or(|d| !d.ack_checked)
                            {
                                w.local.poidh_slot.cancel();
                                w.fail("Confirmation cancelled. No transaction was signed.", cx);
                            }
                        });
                    });
                }
                v.sync_posture(cx);
            })
            .detach();
        }
        Self {
            window_id: work.window_id.clone(),
            service: work.service.clone(),
            session: work.session.clone(),
            shell: work.shell.clone(),
            work_view,
            bound_win: None,
            _close: None,
            is_visible: true,
            posture: WorkPosture::from_session(work.session.read(cx)),
            net_slot: WorkAsyncSlot::default(),
            pres_slot: WorkAsyncSlot::default(),
            file_slot: WorkAsyncSlot::default(),
            ui: PoidhUi::default(),
        }
    }

    fn dispatch_cmd(&mut self, cmd: PoidhCmd, w: &mut Window, cx: &mut PanelCx) {
        use PoidhCmd::*;
        match cmd {
            SetTab(t) => {
                self.suspend();
                self.ui.sub_tab = t;
                cx.notify();
            }
            SetFeedNet(n) => {
                self.ui.feed_net = n;
                cx.notify();
            }
            SetFeedSort(s) => {
                self.ui.feed_sort = s;
                cx.notify();
            }
            ToggleFlag(ix) => {
                match ix {
                    0 => {
                        self.ui.solo_only = !self.ui.solo_only;
                        if self.ui.solo_only {
                            self.ui.open_only = false;
                        }
                    }
                    1 => {
                        self.ui.open_only = !self.ui.open_only;
                        if self.ui.open_only {
                            self.ui.solo_only = false;
                        }
                    }
                    _ => self.ui.zero_claims = !self.ui.zero_claims,
                }
                cx.notify();
            }
            SetCreateNet(n) => {
                self.ui.create_net = n;
                cx.notify();
            }
            SetCreateOpen(x) => {
                self.ui.create_open = x;
                cx.notify();
            }
            SetLookupNet(n) => {
                self.ui.lookup_net = n;
                self.ui.lookup_wd = None;
                cx.notify();
            }
            SetPinProv(p) => {
                self.ui.pin_prov = p;
                self.ui.wipe_secrets = true;
                cx.notify();
            }
            ToggleShieldAck => {
                self.ui.shield_ack = !self.ui.shield_ack;
                cx.notify();
            }
            other => {
                let ok = self.visible(cx)
                    && self
                        .service
                        .snapshot()
                        .is_ok_and(|s| !s.locked && WorkPosture::from_snapshot(&s) == self.posture);
                if ok {
                    self.exec(other, w, cx);
                } else {
                    self.ui
                        .notices
                        .fail("Session changed. Unlock Cloak and try again.");
                }
                cx.notify();
            }
        }
    }

    fn exec(&mut self, cmd: PoidhCmd, w: &mut Window, cx: &mut PanelCx) {
        use PoidhCmd::*;
        match cmd {
            Refresh => self.refresh(cx),
            ToggleTor => self.toggle_tor(cx),
            FetchFeed(flt, tor) => self.fetch_feed(flt, tor, cx),
            ReconcileAll => self.w_upd(cx, WorkWorkbenchView::reconcile_poidh_pending_ops),
            ValidateUrl(link) => self.w_upd(cx, |w, cx| {
                let s = std::mem::replace(&mut w.filter_query, link);
                w.check_poidh_input(cx);
                w.filter_query = s;
            }),
            InspectLink(Some(id)) => {
                if let Some(i) = &self.ui.inputs {
                    i.set(PF::ActClaim, "", w, cx);
                }
                let rid = format!("poidh-{}-{}", id.network.slug(), id.number);
                self.w_upd(cx, |wk, cx| wk.select_row_id(rid, cx));
                self.verify(id, None, cx);
            }
            InspectLink(None) => {}
            CheckAcct(a, tor) => self.check_account(a, tor, cx),
            Verify(exp) => {
                if let Some(id) = self.ui.focused.clone() {
                    self.verify(id, exp, cx);
                }
            }
            Chat(b, cmp) => self.chat(&b, cmp, w, cx),
            PinA(item) => self.ui.cmp_a = Some(item),
            PinB(item) => self.ui.cmp_b = Some(item),
            ClearCmp => {
                self.ui.cmp_a = None;
                self.ui.cmp_b = None;
            }
            BrowseRecent => self.browse_recent(cx),
            Claims(off) => self.claims(off, cx),
            Media(uri) => self.media(uri, cx),
            ClaimAct(n, op) => {
                if let (Some(i), Some(id)) = (&self.ui.inputs, self.ui.focused.clone()) {
                    i.set(PF::ActClaim, &n.to_string(), w, cx);
                    self.prepare(op.into_action(id.canonical_url), cx);
                }
            }
            Prepare(tx) => self.prepare(tx, cx),
            PickProof(save) => self.pick_proof(save, cx),
            PinProof(n, d, kubo) => self.pin_proof(n, d, kubo, cx),
            SaveDraft => self.save_draft(cx),
            LoadDraft(dr) => self.load_draft(dr.as_ref(), w, cx),
            DeleteDraft(id) => {
                let ed = self.ui.edit_draft.as_ref() == Some(&id);
                let done = move |v: &mut Self, _: bool, cx: &mut PanelCx| {
                    if ed {
                        v.ui.edit_draft = None;
                    }
                    v.refresh(cx);
                };
                self.blocking(move |dir| delete_poidh_draft(dir, &id), done, cx);
            }
            CopyAddr(a) => cx.write_to_clipboard(ClipboardItem::new_string(a)),
            RevealKey => self.reveal_key(cx),
            CopyKey => {
                if let Some(k) = &self.ui.exported_key {
                    let t = copy_ephemeral_secret(cx, &self.service, k, Duration::from_secs(30));
                    self.ui.clip_task = Some(t);
                }
            }
            WipeKey => wipe_opt_secret(&mut self.ui.exported_key),
            CreateWallet => crate::spheres::shared_integration::choose_new_wallet_backup(
                &self.service,
                &self.window_id,
                "POIDH wallet",
                w,
                cx,
                |view, backup, cx| {
                    view.blocking(
                        move |dir| {
                            let entry = backup
                                .create_work_key(dir, cloak_core::vault::WalletKind::Poidh)
                                .map_err(|e| PoidhError::Wallet(e.to_string()))?;
                            import_poidh_wallet_entry(dir, &entry)
                        },
                        |v, _, cx| {
                            v.refresh(cx);
                            v.ui.notices
                                .succeed("POIDH wallet ready · Backup verified.");
                        },
                        cx,
                    );
                },
            ),
            ImportKey => self.import_key(w, cx),
            Balances(Some(a)) => self.check_balances(a, cx),
            Balances(None) => {}
            CheckWd(a) => {
                let n = self.ui.lookup_net;
                let mk = move |p: PoidhRpcPolicy| async move {
                    query_pending_withdrawals(n, &a, &p).await
                };
                self.network(self.via_tor(cx), mk, |v, r, _| v.ui.lookup_wd = Some(r), cx);
            }
            SavePin => self.save_pinning(w, cx),
            ClearPin => {
                self.ui.wipe_secrets = true;
                self.blocking(clear_poidh_pinning_config, |v, _, cx| v.refresh(cx), cx);
            }
            SendShield(to, Some(wei)) => self.send_shield(to, wei, cx),
            SendShield(_, None) => {}
            ReviewOp(id) => self.w_upd(cx, |w, cx| w.review_poidh(&id, cx)),
            DismissOp(id) => self.w_upd(cx, |w, cx| w.dismiss_poidh(&id, cx)),
            ReconcileOp(id) => self.w_upd(cx, |w, cx| w.reconcile_poidh(Some(&id), cx)),
            _ => {}
        }
    }

    fn suspend(&mut self) {
        self.net_slot.cancel();
        self.pres_slot.cancel();
        self.file_slot.cancel();
        wipe_opt_secret(&mut self.ui.exported_key);
        if let Some(t) = self.ui.clip_task.take() {
            t.detach();
        }
        self.ui.wipe_secrets = true;
        self.ui.shield_ack = false;
        self.ui.notices.clear();
    }

    fn hide(&mut self, cx: &mut App) {
        self.suspend();
        self.is_visible = false;
        let Some(i) = &self.ui.inputs else { return };
        let Some(win) = cx
            .windows()
            .into_iter()
            .find(|w| Some(w.window_id()) == self.bound_win)
        else {
            return;
        };
        let k = i[PF::ImportKey].clone();
        let jwt = i[PF::PinJwt].clone();
        cx.defer(move |cx| {
            let _ = cx.update_window(win, |_, w, cx| {
                clear_secret(&k, w, cx);
                clear_secret(&jwt, w, cx);
            });
        });
    }

    fn visible(&self, cx: &App) -> bool {
        BreakUiHarness::mode_for(&self.window_id, cx) == BreakUiMode::Normal
            && self.work_view.upgrade().is_some()
            && self.shell.is_alive()
            && work_subview_visible(&self.shell, &self.work_view, WorkTabId::Poidh, cx)
    }

    fn sync_posture(&mut self, cx: &mut PanelCx) {
        let p = WorkPosture::from_session(self.session.read(cx));
        let vis = self.visible(cx) && !p.locked;
        let reset = (p.locked && !self.posture.locked)
            || self.posture.service_generation != p.service_generation;
        if !(reset || p != self.posture || self.is_visible != vis) {
            return;
        }
        if !vis || p != self.posture {
            if vis {
                self.suspend();
            } else {
                self.hide(cx);
                let force_cancel = reset || !p.cloud_allowed();
                let work = self.work_view.clone();
                cx.defer(move |cx| {
                    let _ = work.update(cx, |v, _| {
                        if force_cancel || v.local.poidh_slot_read_only || v.local.poidh_slot.busy {
                            v.local.poidh_slot.cancel();
                            v.local.poidh_slot_read_only = false;
                        }
                    });
                });
            }
            if reset || !p.cloud_allowed() || p.policy_epoch != self.posture.policy_epoch {
                self.ui.clear_net();
            }
            if reset {
                self.ui.clear_session();
            }
        }
        self.posture = p;
        self.is_visible = vis;
        cx.notify();
    }

    fn guard(&self, slot: &WorkAsyncSlot, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        let ok =
            self.is_visible && self.visible(cx) && self.posture == WorkPosture::from_session(s);
        ok.then(|| GuardToken::from_session(s, slot.gen_id, Some("poidh"), false))
            .flatten()
    }

    fn via_tor(&self, cx: &App) -> bool {
        self.work_view
            .read_with(cx, |v, _| v.local.poidh_via_tor)
            .unwrap_or(true)
    }

    fn policy(&self, tor: bool) -> Result<PoidhRpcPolicy, String> {
        let proxy = self
            .service
            .discover_managed_tor_endpoint(self.posture.tor_available);
        rpc_policy(self.posture, tor, proxy)
    }

    fn w_upd(&self, cx: &mut PanelCx, f: impl FnOnce(&mut WorkWorkbenchView, &mut Cx)) {
        let _ = self.work_view.update(cx, f);
    }

    fn run_net<T: Send + 'static, F: Future<Output = Result<T, PoidhError>> + Send + 'static>(
        &mut self,
        work: F,
        apply: impl FnOnce(&mut Self, Result<T, PoidhError>, &mut PanelCx) + 'static,
        cx: &mut PanelCx,
    ) {
        self.net_slot.cancel();
        self.ui.notices.clear();
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.net_slot.abort, None),
            |v, cx| v.guard(&v.net_slot, cx),
            work,
            move |v, res, cx| {
                v.net_slot.finish();
                apply(v, res, cx);
                cx.notify();
            },
        );
        if !ok {
            self.ui.notices.fail("Session changed. Try again.");
        }
        cx.notify();
    }

    fn network<T: Send + 'static, F: Future<Output = Result<T, PoidhError>> + Send + 'static>(
        &mut self,
        tor: bool,
        work: impl FnOnce(PoidhRpcPolicy) -> F,
        apply: impl FnOnce(&mut Self, T, &mut PanelCx) + 'static,
        cx: &mut PanelCx,
    ) {
        if self.net_slot.is_active() {
            return;
        }
        let pol = match self.policy(tor) {
            Ok(p) => p,
            Err(e) => return self.ui.notices.fail(e),
        };
        let done = move |v: &mut Self, res: Result<T, PoidhError>, cx: &mut PanelCx| match res {
            Ok(val) => apply(v, val, cx),
            Err(e) => v.ui.notices.fail(e.to_string()),
        };
        self.run_net(work(pol), done, cx);
    }

    fn refresh(&self, cx: &mut PanelCx) {
        self.w_upd(cx, WorkWorkbenchView::load_poidh_state);
    }

    fn prepare(&mut self, action: PoidhTxAction, cx: &mut PanelCx) {
        let dir = self.service.data_dir();
        let mk = move |policy: PoidhRpcPolicy| async move {
            let req = PoidhPrepareTxRequest {
                data_dir: &dir,
                action,
                policy: &policy,
                private_terms: &private_terms(&dir),
                private_corpus: &[],
            };
            prepare_poidh_tx(&req).await
        };
        let done = |v: &mut Self, op: PoidhOpRecord, cx: &mut PanelCx| {
            v.w_upd(cx, |w, cx| w.review_poidh(&op.op_id, cx));
        };
        self.network(self.via_tor(cx), mk, done, cx);
    }

    fn focus(&mut self, id: PoidhCanonicalId) {
        if self.ui.focused.as_ref() != Some(&id) {
            self.ui.clear_inspector();
            self.ui.focused = Some(id);
        }
    }

    fn verify(
        &mut self,
        id: PoidhCanonicalId,
        exp: Option<PoidhExpectedSnapshot>,
        cx: &mut PanelCx,
    ) {
        self.ui.sub_tab = PoidhTab::Inspect;
        self.focus(id.clone());
        self.ui.ver = None;
        let mk = move |p: PoidhRpcPolicy| async move {
            verify_bounty_on_chain(&id, exp.as_ref(), &p).await
        };
        let done = |v: &mut Self, r: PoidhChainVerification, _: &mut PanelCx| {
            if v.ui
                .focused
                .as_ref()
                .is_some_and(|i| i.network == r.network && i.number == r.number)
            {
                v.ui.ver = Some(r);
            }
        };
        self.network(self.via_tor(cx), mk, done, cx);
    }

    fn chat(&mut self, brief: &str, compare: bool, w: &mut Window, cx: &mut PanelCx) {
        let prompt = match build_poidh_chat_prompt(brief, compare) {
            Ok(p) => p,
            Err(e) => return self.ui.notices.fail(e),
        };
        let id = if compare {
            self.ui.cmp_a.as_ref().map_or_else(
                || "poidh-compare".into(),
                |b| format!("poidh-compare-{}-{}", b.network.slug(), b.id),
            )
        } else {
            self.ui.focused.as_ref().map_or_else(
                || "poidh-bounty".into(),
                |b| format!("poidh-{}-{}", b.network.slug(), b.number),
            )
        };
        self.service
            .workspace_open_isolated_work_thread("poidh", &id, &prompt);
        self.shell.select_sphere(CloakSphere::Chat, w, cx);
    }

    fn eth_usd(&self) -> Option<&PoidhEthUsdQuote> {
        self.ui
            .eth_usd
            .as_ref()
            .filter(|q| q.price_usd.is_finite() && q.price_usd >= 0.0)
    }

    fn toggle_tor(&mut self, cx: &mut PanelCx) {
        self.net_slot.cancel();
        self.w_upd(cx, |w, cx| {
            w.local.poidh_via_tor = !w.local.poidh_via_tor;
            w.invalidate_in_flight();
            cx.notify();
        });
    }

    fn fetch_feed(&mut self, flt: PoidhFeedFilter, tor: bool, cx: &mut PanelCx) {
        let mk = move |p: PoidhRpcPolicy| async move { fetch_poidh_bounties_feed(&flt, &p).await };
        let done = |v: &mut Self, feed, cx: &mut PanelCx| {
            v.w_upd(cx, |w, cx| {
                w.local.poidh_feed = LiveLoadState::Loaded(feed);
                w.sync_tab_rows(WorkTabId::Poidh, cx);
                w.reset_scroll();
                cx.notify();
            });
        };
        self.network(tor, mk, done, cx);
    }

    fn check_account(&mut self, addr: String, tor: bool, cx: &mut PanelCx) {
        let mk = move |p: PoidhRpcPolicy| async move {
            let (d, via) = fetch_poidh_account(&addr, None, &p).await?;
            Ok((addr, d, via))
        };
        self.network(tor, mk, |v, r, _| v.ui.acct = Some(r), cx);
    }

    fn browse_recent(&mut self, cx: &mut PanelCx) {
        self.ui.sub_tab = PoidhTab::Discover;
        self.ui.feed_net = None;
        self.ui.feed_sort = PoidhFeedSort::Newest;
        self.ui.solo_only = false;
        self.ui.open_only = false;
        self.ui.zero_claims = false;
        self.w_upd(cx, WorkWorkbenchView::fetch_poidh_feed);
    }

    fn claims(&mut self, offset: u64, cx: &mut PanelCx) {
        let Some(id) = self.ui.focused.clone() else {
            return;
        };
        let mk = move |p: PoidhRpcPolicy| async move {
            let cs = query_bounty_claims_on_chain(&id, offset, &p).await?;
            let det = if offset == 0 {
                Some(fetch_poidh_bounty_detail(&id, None, &p).await)
            } else {
                None
            };
            Ok((id, cs, det))
        };
        self.network(
            self.via_tor(cx),
            mk,
            move |v, (id, cs, det), _| {
                if v.ui.focused.as_ref() != Some(&id) {
                    return;
                }
                if let Some(res) = det {
                    v.ui.media.clear();
                    v.ui.claims.clear();
                    v.ui.indexed = match res {
                        Ok((d, via))
                            if ju(&d, "chainId") == Some(id.chain_id)
                                && ju(&d, "onChainId") == Some(id.contract_id)
                                && ju(&d, "id") == Some(id.number) =>
                        {
                            Some((d, via))
                        }
                        Ok(_) => {
                            let m = "The indexed detail belongs to a different bounty. Only on-chain claims are shown.";
                            v.ui.notices.fail(m);
                            None
                        }
                        Err(e) => {
                            v.ui.notices.fail(e.to_string());
                            None
                        }
                    };
                }
                v.ui.claims_more = cs.len() == 10;
                v.ui.claims_off = offset + 10;
                v.ui.claims.extend(cs);
                if v.ui.claims.is_empty() && v.ui.notices.error.is_none() {
                    v.ui.notices.succeed("No claims on chain yet.");
                }
            },
            cx,
        );
    }

    fn media(&mut self, uri: String, cx: &mut PanelCx) {
        let focus = self.ui.focused.clone();
        let mk = move |p: PoidhRpcPolicy| async move {
            let m = fetch_poidh_claim_media(&uri, &p).await?;
            let bytes =
                decode_standard_base64(&m.image_base64).map_err(PoidhError::UnsafeProofUrl)?;
            let fmt = match sniff_safe_raster_mime(&bytes) {
                Some("image/png") => ImageFormat::Png,
                Some("image/jpeg") => ImageFormat::Jpeg,
                Some("image/gif") => ImageFormat::Gif,
                Some("image/webp") => ImageFormat::Webp,
                _ => {
                    return Err(PoidhError::UnsafeProofUrl(
                        "Unsupported proof image.".into(),
                    ));
                }
            };
            let n = m.metadata_name.unwrap_or_default();
            let d = m.metadata_description.unwrap_or_default();
            let sz = Format::bytes(m.byte_count as u64);
            Ok((
                uri,
                fmt,
                bytes,
                format!("{n} · {d} · {sz}"),
                m.verified_via_tor,
            ))
        };
        let done =
            move |v: &mut Self, (uri, fmt, bytes, caption, verified_via_tor), _: &mut PanelCx| {
                if v.ui.focused != focus {
                    return;
                }
                if v.ui.media.len() >= 8 {
                    v.ui.media.pop_first();
                }
                let image = Arc::new(Image::from_bytes(fmt, bytes));
                v.ui.media.insert(
                    uri,
                    ClaimMedia {
                        image,
                        caption,
                        verified_via_tor,
                    },
                );
            };
        self.network(self.via_tor(cx), mk, done, cx);
    }

    fn pin_proof(&mut self, name: String, desc: String, kubo: bool, cx: &mut PanelCx) {
        let Some(path) = self.ui.proof_src.clone() else {
            return;
        };
        let Some(r) = &self.ui.proof_rep else { return };
        let h = r.original_sha256.clone();
        let dir = self.service.data_dir();
        let ptor = self.via_tor(cx);
        let mk = move |mut p: PoidhRpcPolicy| async move {
            p.prefer_tor = ptor;
            let req = PoidhPinProofRequest {
                data_dir: &dir,
                file_path: &path,
                reviewed_sha256: &h,
                claim_name: &name,
                claim_description: &desc,
                policy: &p,
                private_terms: &private_terms(&dir),
                private_corpus: &[],
            };
            pin_scrubbed_proof_for_claim(&req).await
        };
        let done = |v: &mut Self, a: PoidhPinnedClaimArtifact, _: &mut PanelCx| {
            v.ui.pending_uri = Some(a.metadata_uri.clone());
            v.ui.pinned = Some(a);
        };
        self.network(!kubo && ptor, mk, done, cx);
    }

    fn file_guard(&self, cx: &App) -> Option<GuardToken> {
        self.guard(&self.file_slot, cx)
    }

    fn err(&mut self, msg: impl Into<String>, cx: &mut PanelCx) {
        self.ui.notices.fail(msg);
        cx.notify();
    }

    fn pick_proof(&mut self, save: bool, cx: &mut PanelCx) {
        self.file_slot.cancel();
        if save {
            let Some(src) = self.ui.proof_src.clone() else {
                return;
            };
            let Some(rep) = &self.ui.proof_rep else {
                return;
            };
            let Some(parent) = src.parent() else { return };
            let name = format!("scrubbed-{}", rep.file_name);
            let dig = rep.original_sha256.clone();
            let rx = cx.prompt_for_new_path(parent, Some(&name));
            spawn_guarded(
                self,
                cx,
                &self.service,
                (&self.file_slot.abort, None),
                Self::file_guard,
                rx,
                move |v, res, cx| match res {
                    Ok(Ok(Some(dst))) => v.check_proof(src, Some((dst, dig)), cx),
                    Ok(Ok(None)) => cx.notify(),
                    _ => v.err("Could not open the save dialog. Try again.", cx),
                },
            );
        } else {
            let opts = PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Check Proof File".into()),
            };
            spawn_path_picker(
                self,
                cx,
                &self.service,
                &self.file_slot.abort,
                opts,
                Self::file_guard,
                |v, res, cx| match res {
                    Ok(Some(p)) => v.check_proof(p, None, cx),
                    Ok(None) => cx.notify(),
                    Err(()) => v.err("Could not open the file picker. Try again.", cx),
                },
            );
        }
    }

    fn check_proof(&mut self, src: PathBuf, save: Option<(PathBuf, String)>, cx: &mut PanelCx) {
        if save.is_none() {
            self.ui.proof_src = None;
            self.ui.proof_rep = None;
            if let (Some(a), Some(i)) = (self.ui.pinned.take(), &self.ui.inputs)
                && i.get(PF::ClaimProof, cx) == a.metadata_uri
            {
                self.ui.pending_uri = Some(String::new());
            }
        }
        let work = move |dir: &Path| {
            let dst = save.as_ref().map(|(p, _)| p.as_path());
            let h = save.as_ref().map(|(_, d)| d.as_str());
            preflight_proof_file_with_review(dir, &src, &private_terms(dir), &[], dst, h)
                .map(|r| (src, r))
        };
        let done = |v: &mut Self, (s, r): (PathBuf, PoidhProofPreflightReport), _: &mut PanelCx| {
            if let Some(p) = &r.exported_path {
                v.ui.notices.succeed(format!("Saved scrubbed copy to {p}"));
            }
            v.ui.proof_src = Some(s);
            v.ui.proof_rep = Some(r);
        };
        self.blocking(work, done, cx);
    }

    fn blocking<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Path) -> Result<T, PoidhError> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut PanelCx) + 'static,
        cx: &mut PanelCx,
    ) {
        let dir = self.service.data_dir();
        self.file_slot.cancel();
        self.ui.notices.clear();
        spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.file_slot.abort,
            Self::file_guard,
            move |c| {
                if c.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(PoidhError::Blocked("Request cancelled.".into()));
                }
                work(&dir)
            },
            move |v, res, cx| {
                v.file_slot.finish();
                match res {
                    Some(Ok(val)) => done(v, val, cx),
                    Some(Err(e)) => v.ui.notices.fail(e.to_string()),
                    None => {
                        let m = "Local operation interrupted. Refresh before trying again.";
                        v.ui.notices.fail(m);
                    }
                }
                cx.notify();
            },
        );
    }

    fn load_draft(&mut self, draft: Option<&PoidhLocalDraft>, w: &mut Window, cx: &mut PanelCx) {
        let Some(i) = &self.ui.inputs else { return };
        self.ui.edit_draft = draft.map(|d| d.draft_id.clone());
        if let Some(d) = draft {
            self.ui.create_net = d.network;
            self.ui.create_open = d.is_open;
        }
        let eth = draft
            .map(|d| {
                format_wei_exact(&d.amount_wei)
                    .trim_end_matches(" ETH")
                    .replace(',', "")
            })
            .unwrap_or_default();
        i.set(
            PF::CreateTitle,
            draft.map_or("", |d| d.name.as_str()),
            w,
            cx,
        );
        i.set(
            PF::CreateDesc,
            draft.map_or("", |d| d.description.as_str()),
            w,
            cx,
        );
        i.set(PF::CreateEth, &eth, w, cx);
    }

    fn save_draft(&mut self, cx: &mut PanelCx) {
        let Some(i) = &self.ui.inputs else { return };
        let t = i.get(PF::CreateTitle, cx);
        let d = i.get(PF::CreateDesc, cx);
        let Ok(w) = parse_eth_to_wei(&i.get(PF::CreateEth, cx)) else {
            return;
        };
        let id = self.ui.edit_draft.clone();
        let net = self.ui.create_net;
        let open = self.ui.create_open;
        let work = move |dir: &Path| save_poidh_draft(dir, id.as_deref(), net, open, &t, &d, &w);
        let done = |v: &mut Self, dr: PoidhLocalDraft, cx: &mut PanelCx| {
            v.ui.edit_draft = Some(dr.draft_id);
            v.ui.notices.succeed("Draft saved on this device.");
            v.refresh(cx);
        };
        self.blocking(work, done, cx);
    }

    fn owner(
        &mut self,
        prompt: String,
        ok: impl FnOnce(&mut Self, WorkPosture, &mut PanelCx) + 'static,
        cx: &mut PanelCx,
    ) {
        if self.pres_slot.is_active() || self.file_slot.is_active() || self.net_slot.is_active() {
            return;
        }
        self.pres_slot.cancel();
        let chk = owner_presence(self.service.clone(), prompt, self.posture);
        spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.pres_slot.abort, None),
            |v, cx| v.guard(&v.pres_slot, cx),
            chk,
            move |v, res, cx| {
                v.pres_slot.finish();
                match res {
                    Ok(live) => ok(v, live, cx),
                    Err(e) => v.ui.notices.fail(e),
                }
                cx.notify();
            },
        );
    }

    fn reveal_key(&mut self, cx: &mut PanelCx) {
        self.owner(
            "Reveal the POIDH wallet recovery key.".into(),
            |v, _, cx| {
                v.blocking(
                    export_poidh_wallet_entry,
                    |v, ent, _| {
                        wipe_opt_secret(&mut v.ui.exported_key);
                        if let Some(mut e) = ent {
                            v.ui.exported_key = Some(std::mem::take(&mut e.private_key_hex));
                        } else {
                            v.ui.notices
                                .fail("Wallet unavailable. Refresh local operations.");
                        }
                    },
                    cx,
                );
            },
            cx,
        );
    }

    fn import_key(&mut self, w: &mut Window, cx: &mut PanelCx) {
        let Some(i) = &self.ui.inputs else { return };
        let key = Secret(i.get(PF::ImportKey, cx));
        clear_secret(&i[PF::ImportKey], w, cx);
        self.blocking(
            move |dir| import_poidh_wallet(dir, &key.0),
            |v, _, cx| v.refresh(cx),
            cx,
        );
    }

    fn check_balances(&mut self, addr: String, cx: &mut PanelCx) {
        let mk = move |p: PoidhRpcPolicy| async move {
            let mut res = Vec::new();
            for n in PoidhNetwork::ALL {
                res.push(query_poidh_wallet_balance(n, &addr, &p).await);
            }
            Ok((res, query_eth_usd_price(PoidhNetwork::Base, &p).await))
        };
        let done = |v: &mut Self,
                    (res, px): (
            Vec<Result<PoidhChainBalance, PoidhError>>,
            Result<PoidhEthUsdQuote, PoidhError>,
        ),
                    _: &mut PanelCx| {
            v.ui.bals = res
                .into_iter()
                .filter_map(|r| r.map_err(|e| v.ui.notices.fail(e.to_string())).ok())
                .collect();
            v.ui.eth_usd = px.map_err(|e| v.ui.notices.fail(e.to_string())).ok();
        };
        self.network(self.via_tor(cx), mk, done, cx);
    }

    fn save_pinning(&mut self, w: &mut Window, cx: &mut PanelCx) {
        let Some(i) = &self.ui.inputs else { return };
        let prov = self.ui.pin_prov;
        let jwt = prov == PoidhPinningProvider::PinataJwt;
        let tok = Secret(i.get(PF::PinJwt, cx));
        clear_secret(&i[PF::PinJwt], w, cx);
        let url = i.get(PF::PinKubo, cx);
        let work = move |dir: &Path| {
            let j = jwt.then_some(tok.0.as_str());
            let u = (!jwt).then_some(url.as_str());
            save_poidh_pinning_config(dir, prov, j, u)
        };
        self.blocking(work, |v, _, cx| v.refresh(cx), cx);
    }

    fn send_shield(&mut self, to: String, wei: String, cx: &mut PanelCx) {
        let amt = format_wei_exact(&wei);
        let prompt = format!("Send {amt} on Base to {to} via Tor? This transfer is irreversible.");
        self.owner(
            prompt,
            move |v, live, cx| {
                let Some(i) = &v.ui.inputs else { return };
                let changed = !v.ui.shield_ack
                    || i.get(PF::ShieldTo, cx) != to
                    || parse_eth_to_wei(&i.get(PF::ShieldEth, cx)).as_ref() != Ok(&wei);
                if changed {
                    return v.err(
                        "Transfer changed. Review the recipient and amount again.",
                        cx,
                    );
                }
                v.ui.shield_ack = false;
                v.ui.shield_rec = None;
                let proxy = v.service.discover_managed_tor_endpoint(live.tor_available);
                let pol = match rpc_policy(live, true, proxy) {
                    Ok(p) => p,
                    Err(e) => return v.err(e, cx),
                };
                let dir = v.service.data_dir();
                let fut =
                    async move { shield_step1_transfer_base_eth_tor(&dir, &to, &wei, &pol).await };
                let done = |v: &mut Self,
                            res: Result<PoidhShieldTransferReceipt, PoidhError>,
                            cx: &mut PanelCx| {
                    match res {
                        Ok(r) => v.ui.shield_rec = Some(r),
                        Err(e) => {
                            v.ui.notices
                                .fail(format!("{e} Check the queue before retrying."))
                        }
                    }
                    v.refresh(cx);
                };
                v.run_net(fut, done, cx);
            },
            cx,
        );
    }
}

#[cfg(feature = "pack-work-markets")]
impl Render for PoidhPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut PanelCx) -> impl IntoElement {
        let win = w.window_handle().window_id();
        if self.bound_win != Some(win) {
            self.bound_win = Some(win);
            self._close = Some(WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                win,
                cx.weak_entity(),
                cx,
                Self::suspend,
            ));
        }
        let locked = self.session.read(cx).locked;
        if locked || BreakUiHarness::mode_for(&self.window_id, cx) != BreakUiMode::Normal {
            let hint = pick(
                locked,
                "Unlock Cloak to use POIDH.",
                "Preview only. Return to Live to use POIDH.",
            );
            let h = UiSurface::section_header(
                "POIDH v3 · Ethereum, Base and Arbitrum",
                Some(hint.into()),
                cx,
            );
            return UiSurface::col().child(h);
        }
        if !self.is_visible || self.posture != WorkPosture::from_session(self.session.read(cx)) {
            self.sync_posture(cx);
        }
        let Some(owner) = self.work_view.upgrade().filter(|_| self.is_visible) else {
            return UiSurface::col();
        };
        let i = self
            .ui
            .inputs
            .get_or_insert_with(|| PoidhInputs::new(w, cx));
        if std::mem::take(&mut self.ui.wipe_secrets) {
            clear_secret(&i[PF::ImportKey], w, cx);
            clear_secret(&i[PF::PinJwt], w, cx);
        }
        if let Some(uri) = self.ui.pending_uri.take() {
            i.set(PF::ClaimProof, &uri, w, cx);
        }
        let sel = owner
            .read(cx)
            .selected_row(cx)
            .filter(|r| r.id.starts_with("poidh-"));
        let sel_id = sel.as_ref().map(|r| r.id.clone());
        if sel_id != self.ui.last_sel {
            self.ui.last_sel = sel_id;
            if let Some(id) = sel.and_then(|r| PoidhCanonicalId::parse_link(&r.identifier).ok()) {
                i.set(PF::ActClaim, "", w, cx);
                self.focus(id);
            }
        }
        let work = owner.read(cx);
        let local = work.local.poidh.loaded();
        let pol = self.policy(work.local.poidh_via_tor);
        let tor_pol = self.policy(true);
        let blocked = pol.is_err()
            || self.net_slot.is_active()
            || self.pres_slot.is_active()
            || work.refresh_busy;
        let Some(i) = &self.ui.inputs else {
            return UiSurface::col();
        };
        let review_details = work.proposal_drawer.as_ref().and_then(|d| {
            let op = local?.ops.iter().find(|o| o.op_id == d.row_id)?;
            Some(format!(
                "{}\nFrom {}\n{}",
                op.summary_lines.join("\n"),
                op.payer_address,
                op.reviewed_intent_hash
            ))
        });
        let focused_item = work.local.poidh_feed.loaded().and_then(|f| {
            f.items.iter().find(|x| {
                self.ui
                    .focused
                    .as_ref()
                    .is_some_and(|id| id.canonical_url == x.url)
            })
        });
        let media_meta: Vec<(String, String, bool)> = self
            .ui
            .media
            .iter()
            .map(|(u, m)| (u.clone(), m.caption.clone(), m.verified_via_tor))
            .collect();
        let media_imgs: Vec<Arc<Image>> = self.ui.media.values().map(|m| m.image.clone()).collect();
        let link_val = i.get(PF::Link, cx);
        let account_val = i.get(PF::Account, cx);
        let claim_title_val = i.get(PF::ClaimTitle, cx);
        let claim_desc_val = i.get(PF::ClaimDesc, cx);
        let claim_proof_val = i.get(PF::ClaimProof, cx);
        let act_eth_val = i.get(PF::ActEth, cx);
        let act_claim_val = i.get(PF::ActClaim, cx);
        let create_title_val = i.get(PF::CreateTitle, cx);
        let create_desc_val = i.get(PF::CreateDesc, cx);
        let create_eth_val = i.get(PF::CreateEth, cx);
        let import_key_empty = i.get(PF::ImportKey, cx).is_empty();
        let pin_jwt_len = i.get(PF::PinJwt, cx).len();
        let shield_to_val = i.get(PF::ShieldTo, cx);
        let shield_eth_val = i.get(PF::ShieldEth, cx);
        let pol_err = pol.as_ref().err().cloned();
        let tor_err = tor_pol.as_ref().err().cloned();
        let inp = PoidhViewInput {
            sub_tab: self.ui.sub_tab,
            via_tor: work.local.poidh_via_tor,
            tor_available: self.posture.tor_available,
            online: self.posture.is_online(),
            policy_epoch: self.posture.policy_epoch,
            policy_ok: pol.is_ok(),
            policy_err: pol_err.as_deref(),
            tor_policy_ok: tor_pol.as_ref().is_ok_and(|p| p.prefer_tor),
            tor_policy_err: tor_err.as_deref(),
            blocked,
            any_slot_busy: self.net_slot.is_active()
                || self.file_slot.is_active()
                || self.pres_slot.is_active(),
            file_slot_busy: self.file_slot.is_active(),
            net_slot_busy: self.net_slot.is_active(),
            pres_slot_busy: self.pres_slot.is_active(),
            work_slot_busy: work.local.poidh_slot.is_active(),
            local_loaded: local.is_some(),
            wallet: local.and_then(|l| l.wallet.as_ref()),
            pinning: local.and_then(|l| l.pinning.as_ref()),
            ops: local.map_or(&[], |l| l.ops.as_slice()),
            drafts: local.map_or(&[], |l| l.drafts.as_slice()),
            registry_len: local.map_or(3, |l| l.registry.len()),
            review_details,
            feed_items_len: work
                .local
                .poidh_feed
                .loaded()
                .map(|f| (f.items.len(), f.verified_via_tor)),
            filter_query: work.filter_query.trim(),
            feed_net: self.ui.feed_net,
            solo_only: self.ui.solo_only,
            open_only: self.ui.open_only,
            zero_claims: self.ui.zero_claims,
            feed_sort: self.ui.feed_sort,
            cmp_a: self.ui.cmp_a.as_ref(),
            cmp_b: self.ui.cmp_b.as_ref(),
            last_sel: self.ui.last_sel.as_deref(),
            focused: self.ui.focused.as_ref(),
            focused_item,
            ver: self.ui.ver.as_ref(),
            indexed: self.ui.indexed.as_ref().map(|(v, _)| v),
            claims: &self.ui.claims,
            claims_off: self.ui.claims_off,
            claims_more: self.ui.claims_more,
            loaded_media: &media_meta,
            acct: self
                .ui
                .acct
                .as_ref()
                .map(|(a, v, via)| (a.as_str(), v, *via)),
            proof_rep: self.ui.proof_rep.as_ref(),
            pinned: self.ui.pinned.as_ref(),
            create_net: self.ui.create_net,
            create_open: self.ui.create_open,
            editing_draft: self.ui.edit_draft.is_some(),
            bals: &self.ui.bals,
            eth_usd: self.eth_usd(),
            lookup_net: self.ui.lookup_net,
            lookup_wd: self.ui.lookup_wd.as_ref(),
            pin_prov: self.ui.pin_prov,
            exported_key: self.ui.exported_key.as_deref(),
            shield_ack: self.ui.shield_ack,
            shield_rec: self.ui.shield_rec.as_ref(),
            link_val: &link_val,
            account_val: &account_val,
            claim_title_val: &claim_title_val,
            claim_desc_val: &claim_desc_val,
            claim_proof_val: &claim_proof_val,
            act_eth_val: &act_eth_val,
            act_claim_val: &act_claim_val,
            create_title_val: &create_title_val,
            create_desc_val: &create_desc_val,
            create_eth_val: &create_eth_val,
            import_key_empty,
            pin_jwt_len,
            shield_to_val: &shield_to_val,
            shield_eth_val: &shield_eth_val,
        };
        let blocks = build_poidh_blocks(&inp);
        let mut notices = {
            let bs = self.ui.notices.banners(cx);
            (!bs.is_empty()).then(|| UiSurface::col().children(bs).into_any_element())
        };
        let fields: Vec<Field> = i.0.clone();
        let pin_jwt = self.ui.pin_prov == PoidhPinningProvider::PinataJwt;
        render_view_blocks_with_slots(
            blocks,
            Self::dispatch_cmd,
            move |slot, _| {
                if slot >= SLOT_MEDIA_BASE {
                    let im = media_imgs.get((slot - SLOT_MEDIA_BASE) as usize)?.clone();
                    return Some(
                        img(im)
                            .w_full()
                            .h(px(190.))
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                    );
                }
                let el = match slot {
                    SLOT_NOTICES => return notices.take(),
                    SLOT_LINK => fld("Bounty link or proof URL", &fields[PF::Link as usize]),
                    SLOT_ACCOUNT => fld("Public account", &fields[PF::Account as usize]),
                    SLOT_CLAIM_TITLE => fld("Claim title", &fields[PF::ClaimTitle as usize]),
                    SLOT_CLAIM_DESC => fld("Claim description", &fields[PF::ClaimDesc as usize]),
                    SLOT_CLAIM_PROOF => fld("Claim proof URL", &fields[PF::ClaimProof as usize]),
                    SLOT_ACT_ETH => fld("Contribution in ETH", &fields[PF::ActEth as usize]),
                    SLOT_ACT_CLAIM => fld(
                        "Claim ID for acceptance or voting",
                        &fields[PF::ActClaim as usize],
                    ),
                    SLOT_CREATE_TITLE => fld("Title", &fields[PF::CreateTitle as usize]),
                    SLOT_CREATE_DESC => fld("Requirements", &fields[PF::CreateDesc as usize]),
                    SLOT_CREATE_ETH => fld("Reward in ETH", &fields[PF::CreateEth as usize]),
                    SLOT_IMPORT_KEY => UiSurface::col()
                        .gap_1()
                        .child(UiSurface::heading_xs("Recovery key"))
                        .child(
                            Input::new(&fields[PF::ImportKey as usize])
                                .aria_label("Recovery key")
                                .mask_toggle(),
                        ),
                    SLOT_LOOKUP_ACCOUNT => {
                        fld("Look up pending withdrawals", &fields[PF::Account as usize])
                    }
                    SLOT_PIN_CRED => {
                        let lbl = pick(pin_jwt, "Pinata JWT", "Kubo URL");
                        let ed = if pin_jwt {
                            Input::new(&fields[PF::PinJwt as usize]).mask_toggle()
                        } else {
                            Input::new(&fields[PF::PinKubo as usize])
                        };
                        UiSurface::col()
                            .gap_1()
                            .child(UiSurface::heading_xs(lbl))
                            .child(ed.aria_label(lbl))
                    }
                    SLOT_SHIELD_TO => fld("Base staging address", &fields[PF::ShieldTo as usize]),
                    SLOT_SHIELD_ETH => fld("Base ETH", &fields[PF::ShieldEth as usize]),
                    _ => return None,
                };
                Some(el.into_any_element())
            },
            cx,
        )
        .flex_shrink_0()
    }
}
