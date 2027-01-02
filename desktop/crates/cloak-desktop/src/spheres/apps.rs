//! Connected Apps sphere: Apps & Rules, MCP Hub, Agent Home, Live Activity, Permissions,
//! and dedicated `WalletReviewView` (`WP-2E` ownership seam).
//!
//! Boundary rules: never uses `Dialog` Enter-to-confirm, never uses `NumberInput` f64 for
//! financial quantities, and safe initial focus lands on the heading container, never on Confirm.

mod activity;
mod agent_home;
pub(super) mod break_ui;
mod mcp_hub;
mod rules;
mod state;

use self::agent_home::agent_home_snapshot;
pub use self::rules::ledger_backup_row;
use self::state::{
    AppsPostureStamp, AppsSphereGlobal, AppsSubTab, AppsUiState, Slot, effective_door_port,
    inspect_neural_pii_readonly, load_permission_grants_readonly, load_remote_leases_readonly,
    scan_installed_tools_blocking, stamp_from_session,
};
use crate::integration_shell::{
    PostureRequirement, check_posture, spawn_bg_apply, spawn_bg_guarded,
};
use crate::state::{CloakSphere, ReviewSession};
use crate::workspace::WorkspaceWindow;
use cloak_core::storage;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::{DesktopService, DispatchFaultInjector, PresenceEvidence};
use cloak_platform::chrome::{AppsSubRoute, CloakDestination};
use cloak_ui_kit::{
    ActionBar, BreakUiHarness, BreakUiMode, Btn, Format, LucideIcon, NoticeTone, PostureBanner,
    SectionTabs, SidebarShell, UiSurface, WindowStore,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use wallet_clear_sign_core::{
    DecisionRequest, DisplayLocale, OwnerChoice, OwnerReviewProjection, ReviewSemantics,
    RiskSeverity, TxStatus, format_exact_decimal,
};
#[cfg(any(test, feature = "fixture-pilot"))]
use wallet_clear_sign_core::{ReviewPlanV1, fixtures};

pub(super) type PresenceRecv =
    Result<Result<PresenceEvidence, cloak_desktop_service::ServiceError>, smol::channel::RecvError>;

const fn apps_sub_route_for_tab(tab: AppsSubTab) -> AppsSubRoute {
    match tab {
        AppsSubTab::AppsAndRules => AppsSubRoute::AppsAndRules,
        AppsSubTab::McpHub => AppsSubRoute::McpHub,
        AppsSubTab::AgentHome => AppsSubRoute::AgentHome,
        AppsSubTab::LiveActivity => AppsSubRoute::LiveActivity,
        AppsSubTab::Permissions => AppsSubRoute::Permissions,
    }
}

fn wallet_review_status(state: &str) -> &str {
    match state {
        "awaiting_review" => "Awaiting review",
        "authorized" => "Authorized",
        "declined" => "Declined",
        "outcome_unknown" => "Outcome unknown",
        other => other,
    }
}

fn review_line(text: impl Into<SharedString>) -> Div {
    div().text_xs().child(text.into())
}

fn review_box(border: Hsla, title: Option<&'static str>) -> Div {
    v_flex()
        .p_2()
        .gap_1()
        .rounded_sm()
        .border_1()
        .border_color(border)
        .when_some(title, |el, t| el.child(UiSurface::heading_xs(t)))
}

fn review_card(title: &'static str, lines: impl IntoIterator<Item = String>, cx: &App) -> Div {
    UiSurface::sub(cx)
        .gap_0p5()
        .child(UiSurface::heading_xs(title))
        .children(lines.into_iter().map(review_line))
}

fn review_ready(r: &ReviewSession) -> bool {
    r.projection.can_execute && r.all_required_acks_checked() && r.amount_matches_plan()
}

fn risk_label(sev: RiskSeverity) -> &'static str {
    match sev {
        RiskSeverity::Critical => "Critical",
        RiskSeverity::High => "High",
        RiskSeverity::Warning => "Notice",
        RiskSeverity::Info => "Info",
    }
}

fn tx_status_label(status: TxStatus) -> &'static str {
    match status {
        TxStatus::Confirmed => "Confirmed",
        TxStatus::Submitted => "Submitted",
        TxStatus::AwaitingConfirmation => "Awaiting confirmation",
        TxStatus::RevertedWithFees => "Reverted (fees charged)",
        TxStatus::Expired => "Expired (not included)",
        TxStatus::ReorgedMissing => "Receipt disappeared (reorg)",
        TxStatus::OutcomeUnknown => "Status unknown",
        TxStatus::PreparedNotSent => "Prepared (not sent)",
    }
}

impl WorkspaceWindow {
    #[cfg(feature = "pack-work-markets")]
    pub(crate) fn wire_coding_tool_for_door(
        service: &DesktopService,
        generation: u64,
        tool_id: &'static str,
        wire: bool,
        door_port: u16,
    ) -> Result<String, String> {
        state::wire_coding_tool_for_door(service, generation, tool_id, wire, door_port)
    }

    pub(super) fn apps_ui<'a>(&self, cx: &'a App) -> Option<&'a AppsUiState> {
        cx.try_global::<AppsSphereGlobal>()?
            .0
            .windows
            .get(&self.window_id)
    }

    fn apps_ui_mut<'a>(&self, cx: &'a mut App) -> &'a mut AppsUiState {
        cx.default_global::<AppsSphereGlobal>()
            .0
            .entry_mut(&self.window_id)
    }

    pub(super) fn update_apps_ui(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut AppsUiState)) {
        f(self.apps_ui_mut(cx));
        cx.notify();
    }

    pub(super) fn apps_note(
        &self,
        tone: NoticeTone,
        msg: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.update_apps_ui(cx, |st| st.set_notice(tone, msg));
    }

    pub(super) fn apps_session_current(&self, expected_gen: u64, cx: &App) -> bool {
        let sess = self.session.read(cx);
        !sess.locked && sess.service_generation == expected_gen
    }

    pub(super) fn guard_apps_mutation(
        &self,
        req: PostureRequirement,
        action: &str,
        cx: &mut Context<Self>,
    ) -> Option<(AppsPostureStamp, String, u16)> {
        let sess = self.session.read(cx);
        if let Err(msg) = check_posture(sess, req, action) {
            self.apps_note(NoticeTone::SecurityOrange, msg, cx);
            return None;
        }
        let stamp = stamp_from_session(sess);
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            let msg = format!("Switch to Normal mode (exit preview) before {action}.");
            self.apps_note(NoticeTone::InfoBlue, msg, cx);
            return None;
        }
        let profile = self.apps_ui_mut(cx).hermes_profile().to_owned();
        let port = self.service.readonly_host_snapshot().door_port;
        Some((stamp, profile, port))
    }

    pub(super) fn apps_refresh<T: Send + 'static>(
        &self,
        slot: Slot,
        work: impl FnOnce(DesktopService) -> T + Send + 'static,
        apply: impl FnOnce(&mut AppsUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let Some(seq) = self.apps_ui_mut(cx).slot_mut(slot).refresh_seq() else {
            return;
        };
        let svc = self.service.clone();
        spawn_bg_guarded(
            cx,
            move || work(svc),
            move |this, cx| {
                this.apps_session_current(start_gen, cx)
                    && this
                        .apps_ui(cx)
                        .is_some_and(|st| st.slot(slot).is_ready(Some(seq)))
            },
            move |this, val, cx| this.update_apps_ui(cx, |st| apply(st, val)),
        );
    }

    pub(crate) fn trigger_tool_scan_async(&self, show_notice: bool, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        let st = self.apps_ui_mut(cx);
        if st.slot(Slot::Wire).busy {
            return;
        }
        if !show_notice {
            st.slot_mut(Slot::Scan).reset();
        }
        let Some(seq) = st.slot_mut(Slot::Scan).try_start() else {
            return;
        };
        let (profile, dir, svc) = (
            st.hermes_profile().to_owned(),
            self.service.data_dir(),
            self.service.clone(),
        );
        cx.notify();
        spawn_bg_apply(
            cx,
            move || {
                storage::user_home_dir()
                    .map(|h| scan_installed_tools_blocking(&svc, &h, &dir, port, Some(&profile)))
            },
            move |this, res, cx| {
                let cur = this.apps_session_current(start_gen, cx);
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Scan).finish(seq) || !cur {
                        return;
                    }
                    match res {
                        Some(scan) => st.apply_tool_scan(scan, show_notice),
                        None => st.set_notice(
                            NoticeTone::SecurityOrange,
                            "Could not determine home directory for tool scan.",
                        ),
                    }
                });
            },
        );
    }

    pub(super) fn start_owner_presence_task(
        &mut self,
        prompt: String,
        expected_gen: u64,
        session_notice: Option<&'static str>,
        on_done: impl FnOnce(&mut Self, PresenceRecv, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_gen = self.presence_request_gen;
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            if let Some(msg) = session_notice {
                s.last_notice = Some(msg.into());
            }
            cx.notify();
        });
        cx.notify();
        let rx = self
            .service
            .request_owner_presence_async(prompt, expected_gen);
        self.pending_presence_task = Some(cx.spawn(async move |weak, cx| {
            let res = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                if this.presence_request_gen == my_gen {
                    this.pending_presence_task = None;
                    on_done(this, res, cx);
                }
            });
        }));
        my_gen
    }

    fn review_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn cancel_review_presence(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_presence_task(Some(cx));
        let pgen = self.presence_request_gen;
        self.update_apps_ui(cx, |st| st.clear_stale_agent_home_presence(pgen, false));
    }

    fn set_session_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.last_notice = Some(msg);
            cx.notify();
        });
        cx.notify();
    }

    pub fn open_proposal_review(
        &mut self,
        proposal_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_sphere(CloakSphere::Apps, window, cx);
        if self.review_locked(cx) {
            return;
        }
        match self.service.open_owner_review(proposal_id) {
            Ok(proj) => {
                self.cancel_review_presence(cx);
                let qty = match &proj.plan.semantics {
                    ReviewSemantics::EvmTransfer { amount, .. } => {
                        amount.format_exact().unwrap_or_default()
                    }
                    _ => String::new(),
                };
                self.amount_input
                    .update(cx, |inp, cx| inp.set_value(qty, window, cx));
                let live_gen = self.session.read(cx).service_generation;
                self.active_review = Some(ReviewSession::new(proj, live_gen));
                window.focus(&self.review_heading_focus, cx);
                cx.notify();
            }
            Err(err) => self.set_session_notice(err.to_string(), cx),
        }
    }

    pub fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_review_presence(cx);
        self.active_review = None;
        self.amount_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        window.focus(&self.window_focus, cx);
        cx.notify();
    }

    fn update_review(&mut self, proj: OwnerReviewProjection, cx: &App) {
        if let Some(r) = self.active_review.as_mut() {
            r.replace_on_update(proj, self.session.read(cx).service_generation, None);
        }
    }

    fn submit_review_decision(
        &mut self,
        req: &DecisionRequest,
        pres: &PresenceEvidence,
        ok_notice: &'static str,
        cx: &mut Context<Self>,
    ) {
        let notice = match self.service.submit_owner_decision(
            req,
            &self.window_id,
            pres,
            &DispatchFaultInjector::default(),
        ) {
            Ok(proj) => {
                let msg = proj
                    .operation
                    .as_ref()
                    .map(|op| op.status_summary.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| ok_notice.to_owned());
                self.update_review(proj, cx);
                msg
            }
            Err(err) => err.to_string(),
        };
        self.set_session_notice(notice, cx);
        self.refresh_all_stores(cx);
    }

    fn submit_review_choice(
        &mut self,
        choice: OwnerChoice,
        ok_notice: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.review_locked(cx) || self.session.read(cx).os_auth_in_progress {
            return;
        }
        let Some(r) = self.active_review.as_ref() else {
            return;
        };
        if matches!(choice, OwnerChoice::Confirm) && !review_ready(r) {
            return;
        }
        let req = DecisionRequest {
            proposal_id: r.proposal_id.clone(),
            expected_revision: r.revision,
            expected_generation: r.service_generation,
            plan_digest_sha256: r.projection.plan_digest_sha256.clone(),
            challenge_nonce: r.projection.challenge_nonce.clone(),
            choice,
            acknowledged_risk_ids: r.checked_acks.clone(),
        };
        if matches!(choice, OwnerChoice::Decline) {
            let p = PresenceEvidence::unverified(
                r.service_generation,
                "decline does not require owner presence",
            );
            return self.submit_review_decision(&req, &p, ok_notice, cx);
        }
        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            let p = PresenceEvidence::simulated_verified(r.service_generation);
            return self.submit_review_decision(&req, &p, ok_notice, cx);
        }
        if let Err(err) = self.service.ensure_custody_ready() {
            return self.set_session_notice(err.to_string(), cx);
        }
        let prompt = format!(
            "Confirm it is you to authorize {}",
            r.projection.plan.headline
        );
        self.start_owner_presence_task(
            prompt,
            req.expected_generation,
            Some("Confirm your identity to authorize this wallet action…"),
            move |this, auth_res, cx| {
                let matches = this.active_review.as_ref().is_some_and(|r| {
                    r.proposal_id == req.proposal_id
                        && r.revision == req.expected_revision
                        && r.service_generation == req.expected_generation
                        && r.projection.plan_digest_sha256 == req.plan_digest_sha256
                        && r.projection.challenge_nonce == req.challenge_nonce
                        && r.all_required_acks_checked()
                        && r.checked_acks == req.acknowledged_risk_ids
                });
                let msg = match auth_res {
                    _ if !matches => {
                        "Review changed or closed during authentication; action was not submitted."
                            .into()
                    }
                    Ok(Ok(p)) => return this.submit_review_decision(&req, &p, ok_notice, cx),
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "Owner authentication did not complete.".into(),
                };
                this.set_session_notice(msg, cx);
                this.refresh_all_stores(cx);
            },
            cx,
        );
    }

    pub fn decline_active_review(&mut self, cx: &mut Context<Self>) {
        self.submit_review_choice(
            OwnerChoice::Decline,
            "Request declined safely with zero effect.",
            cx,
        );
    }

    pub fn confirm_active_review(&mut self, cx: &mut Context<Self>) {
        let msg = Format::pick(
            self.service.is_fixture_mode(),
            "Simulated test transfer confirmed and recorded in local SQLite ledger.",
            "Transfer confirmed and recorded in local SQLite ledger.",
        );
        self.submit_review_choice(OwnerChoice::Confirm, msg, cx);
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn mutate_fixture_p1(
        &mut self,
        plan: fn() -> ReviewPlanV1,
        banner: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.service.is_fixture_mode() {
            return;
        }
        let Ok(proj) = self.service.mutate_proposal("p1", plan()) else {
            return;
        };
        let live_gen = self.session.read(cx).service_generation;
        if let Some(r) = self.active_review.as_mut()
            && r.proposal_id == "p1"
        {
            r.replace_on_update(proj, live_gen, Some(banner.into()));
        }
        self.refresh_all_stores(cx);
        cx.notify();
    }

    pub fn trigger_p1_mutation_amount(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "fixture-pilot"))]
        self.mutate_fixture_p1(
            fixtures::fixture_p1_rev8_amount,
            "Amount changed to 25.000001 Demo USD (+1 atomic unit). Revision 7 is invalid.",
            cx,
        );
        #[cfg(not(any(test, feature = "fixture-pilot")))]
        let _ = cx;
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fn trigger_p1_mutation_recipient(&mut self, cx: &mut Context<Self>) {
        self.mutate_fixture_p1(
            fixtures::fixture_p1_rev8_recipient,
            "Recipient changed to Test account C. Revision 7 is invalid.",
            cx,
        );
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fn trigger_stale_rev7_callback(&mut self, cx: &mut Context<Self>) {
        if !self.service.is_fixture_mode() {
            return;
        }
        let digest = fixtures::fixture_p1_rev7()
            .canonical_digest_sha256()
            .unwrap_or_default();
        let req = DecisionRequest {
            proposal_id: "p1".into(),
            expected_revision: 7,
            expected_generation: 3,
            plan_digest_sha256: digest,
            challenge_nonce: "chal-p1-r7".into(),
            choice: OwnerChoice::Decline,
            acknowledged_risk_ids: Default::default(),
        };
        let res = self.service.submit_owner_decision(
            &req,
            "stale-callback",
            &PresenceEvidence::simulated_verified(3),
            &DispatchFaultInjector::default(),
        );
        let msg = match res {
            Err(err) => format!("Late rev-7 callback ignored safely: {err}"),
            Ok(_) => "Unexpected acceptance".into(),
        };
        self.set_session_notice(msg, cx);
        self.refresh_all_stores(cx);
    }

    pub fn check_active_attempt_status(&mut self, cx: &mut Context<Self>) {
        if self.review_locked(cx) {
            return;
        }
        let Some(att_id) = self
            .active_review
            .as_ref()
            .and_then(|r| r.projection.operation.as_ref())
            .and_then(|op| op.attempt_id.clone())
        else {
            return;
        };
        match self.service.check_attempt_status(&att_id) {
            Ok(proj) => {
                self.update_review(proj, cx);
                cx.notify();
            }
            Err(err) => self.set_session_notice(format!("Could not check status: {err}"), cx),
        }
        self.refresh_all_stores(cx);
    }

    fn take_apps_sub_route(&self, cx: &mut App) -> Option<&'static str> {
        match crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
            matches!(d, CloakDestination::Apps { .. })
        })? {
            CloakDestination::Apps { sub } => Some(sub.canonical_slug()),
            _ => None,
        }
    }

    pub(crate) fn sync_apps_from_router(&self, cx: &mut Context<Self>) -> bool {
        let Some(sub) = self.take_apps_sub_route(cx) else {
            return false;
        };
        self.update_apps_ui(cx, |st| st.apply_sub_route(Some(sub), None));
        if self
            .apps_ui(cx)
            .is_some_and(|st| st.initial_disk_load_started)
        {
            self.refresh_apps_disk_state(false, cx);
        }
        true
    }

    pub(crate) fn refresh_apps_disk_state(&self, show_tool_notice: bool, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let (svc, dir) = (self.service.clone(), self.service.data_dir());
        let port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        let st = self.apps_ui_mut(cx);
        st.initial_disk_load_started = true;
        st.last_door_port = port;
        let seqs = [
            (!st.slot(Slot::Wire).busy)
                .then(|| st.slot_mut(Slot::Scan).try_start())
                .flatten(),
            st.slot_mut(Slot::Lease).refresh_seq(),
            st.slot_mut(Slot::Firewall).refresh_seq(),
            st.slot_mut(Slot::NeuralPii).refresh_seq(),
            st.slot_mut(Slot::Perm).refresh_seq(),
            (!st.slot(Slot::AhAction).busy).then(|| st.slot_mut(Slot::AhSnap).next()),
            st.slot_mut(Slot::McpSnap).refresh_seq(),
        ];
        if seqs.iter().all(Option::is_none) {
            return;
        }
        let prof = st.hermes_profile().to_owned();
        spawn_bg_apply(
            cx,
            move || {
                (
                    seqs[0].and_then(|_| {
                        storage::user_home_dir().map(|h| {
                            scan_installed_tools_blocking(&svc, &h, &dir, port, Some(&prof))
                        })
                    }),
                    seqs[2].map(|_| {
                        let live = svc.door_gateway_snapshot();
                        (live.active_policy, live.policy_error)
                    }),
                    seqs[3].map(|_| inspect_neural_pii_readonly(&dir)),
                    seqs[1].map(|_| load_remote_leases_readonly(&dir)),
                    seqs[4].map(|_| load_permission_grants_readonly(&dir)),
                    seqs[5].map(|_| agent_home_snapshot(&svc)),
                    seqs[6].map(|_| svc.external_mcp_snapshot()),
                )
            },
            move |this, out, cx| {
                let cur = this.apps_session_current(start_gen, cx);
                this.update_apps_ui(cx, |st| {
                    st.apply_disk_refresh(seqs, out, cur, show_tool_notice)
                });
            },
        );
    }

    /// Today and Agents share one window-scoped activity snapshot.
    pub(super) fn agent_home_mount(&self, cx: &Context<Self>) -> AnyElement {
        let ws = cx.weak_entity();
        WindowStore::mount_hook(move |w, cx| {
            let _ = ws.update(cx, |t, cx| {
                AppsSphereGlobal::bind_window_lifecycle(
                    &t.window_id,
                    &t.session,
                    &t.service,
                    w,
                    cx,
                    |this, cx| this.refresh_apps_disk_state(false, cx),
                );
                if t.quill_page == Some(cloak_platform::chrome::QuillSubRoute::Today)
                    || t.is_any_break_ui_active(cx)
                {
                    return;
                }
                let port = effective_door_port(t.host_readonly.read(cx).host.door_port);
                if t.apps_ui(cx)
                    .is_none_or(|st| !st.initial_disk_load_started || st.last_door_port != port)
                {
                    t.refresh_apps_disk_state(false, cx);
                }
            });
        })
    }

    pub(crate) fn render_apps_and_review(
        &self,
        window: &mut Window,
        pane_width: Pixels,
        door: &DoorGatewaySnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let door_port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        let items = self.inbox.read(cx).items.clone();
        let (stamp, pending_sub) = (stamp_from_session(&sess), self.take_apps_sub_route(cx));
        let (pgen, has_pres) = (
            self.presence_request_gen,
            self.pending_presence_task.is_some(),
        );
        let needs_write = pending_sub.is_some()
            || self.apps_ui(cx).is_some_and(|st| {
                st.needs_reconcile(stamp)
                    || st
                        .agent_home_presence_gen
                        .is_some_and(|g| !has_pres || g != pgen)
            });
        let mut ui = if needs_write {
            let (snap, clip) = {
                let st = self.apps_ui_mut(cx);
                st.clear_stale_agent_home_presence(pgen, has_pres);
                if let Some(sub) = pending_sub {
                    st.apply_sub_route(Some(sub), None);
                }
                let c = st.reconcile_posture(stamp);
                (st.clone(), c)
            };
            if let Some(c) = clip {
                c.scrub(&self.service, cx);
            }
            snap
        } else {
            self.apps_ui(cx).cloned().unwrap_or_default()
        };
        let agents = self.quill_page == Some(cloak_platform::chrome::QuillSubRoute::Agents);
        if agents {
            // Reuse the inbox, reviews and approvals without replacing the last visited Apps page.
            ui.active_tab = AppsSubTab::AgentHome;
        }
        let mode = self.break_ui_mode(cx);
        // Agents already includes these requests in its unified list. Wallet review stays in Apps.
        let compact = pane_width < px(720.).max(window.rem_size() * 48.);
        let has_activity = !items.is_empty() || sess.last_notice.is_some() || sess.locked;
        let toggle = !agents
            && (!compact || self.active_review.is_none())
            && (has_activity || ui.inbox_open == Some(true));
        let inbox_open = toggle && ui.inbox_open.unwrap_or(!compact);
        let inbox_only = compact && inbox_open;
        let btn_w = if toggle {
            window.rem_size() * 8.
        } else {
            px(0.)
        };
        let tabs = AppsSubTab::ALL.into_iter().map(|(t, id, label)| {
            let icon = match t {
                AppsSubTab::AppsAndRules => LucideIcon::Plug,
                AppsSubTab::McpHub => LucideIcon::Terminal,
                AppsSubTab::AgentHome => LucideIcon::Users,
                AppsSubTab::LiveActivity => LucideIcon::Activity,
                AppsSubTab::Permissions => LucideIcon::ShieldCheck,
            };
            (t, id, label.into(), Some(icon))
        });
        let sections = SectionTabs::segmented(
            tabs,
            (!inbox_only && self.active_review.is_none()).then_some(ui.active_tab),
            pane_width - px(32.) - btn_w,
            window,
            cx,
            |id, name, active| self.voice_ring(id, name, "tabs", true, active, cx),
            cx.listener(move |this, tab: &AppsSubTab, w, cx| {
                if inbox_only {
                    this.update_apps_ui(cx, |st| st.inbox_open = None);
                }
                this.select_apps_tab(*tab, w, cx);
                w.focus(&this.window_focus, cx);
            }),
        );
        let subtab_bar = h_flex()
            .id("apps-subtab-bar")
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(cx.theme().border)
            .when(!agents, |row| row.child(sections))
            .when(toggle, |row| {
                let lbl = if inbox_open {
                    "Hide Inbox".into()
                } else {
                    format!("Inbox ({})", items.len())
                };
                row.child(
                    Btn::act(
                        "apps-toggle-inbox-rail",
                        lbl,
                        Btn::Ghost,
                        cx.listener(move |t, _, _, cx| {
                            t.update_apps_ui(cx, |st| st.inbox_open = Some(!inbox_open));
                        }),
                    )
                    .aria_expanded(inbox_open),
                )
            });
        let main_el: Option<AnyElement> = (!inbox_only).then(|| {
            let inner = if !agents && let Some(rev) = &self.active_review {
                self.render_wallet_review(rev, sess.display_locale, sess.os_auth_in_progress, cx)
                    .into_any_element()
            } else {
                match ui.active_tab {
                    AppsSubTab::AppsAndRules => self
                        .render_apps_rules_tab(
                            &ui,
                            door,
                            (stamp, sess.apps_paused, door_port),
                            window,
                            cx,
                        )
                        .into_any_element(),
                    AppsSubTab::McpHub => self
                        .render_mcp_hub_tab(&ui, stamp, sess.apps_paused, window, cx)
                        .into_any_element(),
                    AppsSubTab::AgentHome => self
                        .render_agent_home_tab(
                            &ui,
                            stamp,
                            sess.os_auth_in_progress,
                            compact,
                            window,
                            cx,
                        )
                        .into_any_element(),
                    AppsSubTab::LiveActivity => {
                        self.render_live_activity_tab(&ui, stamp, door_port, window, cx)
                    }
                    AppsSubTab::Permissions => self
                        .render_permissions_tab(&ui, stamp, cx)
                        .into_any_element(),
                }
            };
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(inner)
                .into_any_element()
        });
        v_flex()
            .id("apps-agent-home-surface")
            .size_full()
            .min_w_0()
            .child(self.agent_home_mount(cx))
            .when(!agents, |el| el.child(subtab_bar))
            .when(mode != BreakUiMode::Normal, |el| {
                let msg = "Synthetic preview fixture data is displayed (not live leases, grants, or activity).";
                el.child(
                    div()
                        .px_3()
                        .pt_2()
                        .child(BreakUiHarness::preview_banner(mode, msg, cx)),
                )
            })
            .when_some(ui.notice.clone(), |el, (tone, msg)| {
                el.child(
                    div()
                        .px_3()
                        .pt_2()
                        .child(PostureBanner::new(tone, msg).render(cx)),
                )
            })
            .child(
                h_flex()
                    .id("apps-split-container")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .min_w_0()
                    .px(px(if compact { 10. } else { 16. }))
                    .py(px(10.))
                    .gap(px(12.))
                    .items_start()
                    .when(inbox_open, |el| {
                        el.child(self.render_apps_inbox_rail(&sess, items, compact, cx))
                    })
                    .children(main_el),
            )
    }

    pub(crate) fn current_apps_destination(&self, cx: &App) -> CloakDestination {
        let tab = self
            .apps_ui(cx)
            .map(|st| st.active_tab)
            .unwrap_or(AppsSubTab::AppsAndRules);
        CloakDestination::Apps {
            sub: apps_sub_route_for_tab(tab),
        }
    }

    fn select_apps_tab(&mut self, tab: AppsSubTab, window: &mut Window, cx: &mut Context<Self>) {
        let prev = self
            .apps_ui(cx)
            .map(|st| st.active_tab)
            .unwrap_or(AppsSubTab::AppsAndRules);
        if self.active_review.is_some() {
            self.close_review(window, cx);
        }
        self.update_apps_ui(cx, |st| {
            st.clear_request_inspection();
            st.active_tab = tab;
            st.clear_notice();
        });
        if prev != tab {
            self.record_sub_navigation(
                CloakDestination::Apps {
                    sub: apps_sub_route_for_tab(prev),
                },
                CloakDestination::Apps {
                    sub: apps_sub_route_for_tab(tab),
                },
                cx,
            );
        }
        match tab {
            AppsSubTab::AppsAndRules => self.refresh_apps_disk_state(false, cx),
            AppsSubTab::McpHub => self.trigger_mcp_hub_refresh(cx),
            AppsSubTab::AgentHome => self.trigger_agent_home_refresh(cx),
            AppsSubTab::Permissions => self.trigger_permissions_refresh(cx),
            AppsSubTab::LiveActivity => {}
        }
    }

    pub(crate) fn on_apps_break_ui_mode_changed(
        &mut self,
        next_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) {
        if self.apps_ui(cx).is_none() {
            return;
        }
        self.cancel_pending_presence_task(Some(cx));
        let clip = {
            let st = self.apps_ui_mut(cx);
            st.clear_notice();
            st.wipe_sensitive_state()
        };
        clip.scrub(&self.service, cx);
        cx.notify();
        if next_mode == BreakUiMode::Normal && !self.session.read(cx).locked {
            self.refresh_apps_disk_state(false, cx);
        }
    }

    fn render_apps_inbox_rail(
        &self,
        sess: &crate::state::AppSession,
        items: Vec<wallet_clear_sign_core::InboxProposalRef>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut cards: Vec<AnyElement> = Vec::new();
        if let Some(notice) = sess.last_notice.clone() {
            cards.push(
                UiSurface::sub(cx)
                    .id("pilot-notice-banner")
                    .child(review_line(notice))
                    .into_any_element(),
            );
        }
        if sess.locked {
            let why = sess
                .lock_reason
                .clone()
                .unwrap_or_else(|| "Locked. Re-authenticate to inspect details.".into());
            let lbl = Format::pick(sess.os_auth_in_progress, "Authenticating…", "Unlock Cloak");
            cards.push(
                UiSurface::card("wallet-locked-card", cx)
                    .child(UiSurface::heading_sm("Wallet review locked"))
                    .child(UiSurface::quiet(why, cx))
                    .child(Btn::v_primary(
                        "wallet-unlock-btn",
                        lbl,
                        sess.os_auth_in_progress,
                        |t, cx| t.request_verified_unlock(cx),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        let dis = sess.locked || sess.os_auth_in_progress;
        let empty = items.is_empty();
        let build_item = move |it: &wallet_clear_sign_core::InboxProposalRef,
                               cx: &mut Context<Self>| {
            let pid = it.proposal_id.clone();
            let title = format!(
                "Proposal ID {pid} · {}",
                Format::end_truncate(&it.summary_label, 34)
            );
            let status = wallet_review_status(&it.state);
            let sub = format!(
                "Revision {} · {status} · {}",
                it.revision, it.environment_badge
            );
            review_box(cx.theme().border, None)
                .id(format!("inbox-item-{pid}"))
                .child(review_line(title).font_medium())
                .child(UiSurface::quiet(sub, cx))
                .child(Btn::of(
                    format!("inbox-row-{pid}"),
                    "Open review",
                    Btn::Ghost,
                    dis,
                    cx.listener(move |t, _, w, cx| t.open_proposal_review(&pid, w, cx)),
                ))
        };
        let inbox_card = UiSurface::card("agent-home-inbox-card", cx).child(UiSurface::quiet(
            if empty {
                "No wallet requests to review."
            } else {
                "Open a request to review details."
            },
            cx,
        ));
        let inbox_card = if items.len() > 12 {
            let count = items.len();
            let data = std::rc::Rc::new(items);
            let rows = cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        div()
                            .pb_1p5()
                            .h(px(86.))
                            .child(build_item(&data[ix], cx).h_full().overflow_hidden())
                    })
                    .collect::<Vec<_>>()
            });
            let list = uniform_list("agent-home-inbox-list", count, rows).size_full();
            inbox_card.child(
                div()
                    .w_full()
                    .h(px((count.min(8) as f32) * 86. + 4.))
                    .child(list),
            )
        } else {
            let rows: Vec<_> = items.iter().map(|it| build_item(it, cx)).collect();
            inbox_card.children(rows)
        };
        cards.push(inbox_card.into_any_element());
        SidebarShell::new("agent-home-inbox-column")
            .title("Review inbox")
            .width(196.0)
            .full_width(compact)
            .section(None, cards, cx)
            .render(cx)
    }

    fn render_wallet_review(
        &self,
        review: &ReviewSession,
        locale: DisplayLocale,
        auth_busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (proj, plan) = (&review.projection, &review.projection.plan);
        let (chain, caller) = (&plan.chain_context, &plan.caller);
        let qty = plan
            .formatted_primary_amount(locale)
            .unwrap_or_else(|| "See ordered effects below".into());
        let fees: Vec<_> = plan
            .max_fees
            .iter()
            .filter_map(|f| f.format_with_unit(locale).ok())
            .collect();
        let amount_status = match &review.amount_check_result {
            Ok(val) => {
                let dec = match &plan.semantics {
                    ReviewSemantics::EvmTransfer { amount, .. } => amount.decimals,
                    _ => 6,
                };
                let exact = format_exact_decimal(*val, dec, true);
                format!("Exact U256 valid: {exact} (atomic {})", val.to_dec_string())
            }
            Err(err) => format!("Input check: {err}"),
        };
        let actions = ActionBar::new("wallet-review-actions")
            .danger(Btn::view(
                "wallet-review-decline",
                "Decline",
                Btn::Danger,
                auth_busy || proj.review_state != "awaiting_review",
                Self::decline_active_review,
                cx,
            ))
            .when(proj.can_execute, |bar| {
                let lbl = Format::pick(
                    self.service.is_fixture_mode(),
                    "Confirm test transfer",
                    "Confirm transfer",
                );
                bar.primary(Btn::v_primary(
                    "wallet-review-confirm",
                    lbl,
                    !(review_ready(review) && !auth_busy),
                    Self::confirm_active_review,
                    cx,
                ))
            });
        #[cfg(any(test, feature = "fixture-pilot"))]
        let actions = if self.service.is_fixture_mode() && plan.proposal_id == "p1" {
            type FixtureCb = fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>);
            let btns: [(&str, &str, FixtureCb); 3] = [
                (
                    "wallet-mutate-p1-amount",
                    "Simulate Rev 8 (+1 atomic unit)",
                    Self::trigger_p1_mutation_amount,
                ),
                (
                    "wallet-mutate-p1-recipient",
                    "Simulate Rev 8 (Recipient)",
                    Self::trigger_p1_mutation_recipient,
                ),
                (
                    "wallet-stale-rev7-callback",
                    "Simulate Late Rev 7 Callback",
                    Self::trigger_stale_rev7_callback,
                ),
            ];
            btns.into_iter().fold(actions, |bar, (id, lbl, f)| {
                bar.secondary(Btn::v_ghost(id, lbl, f, cx))
            })
        } else {
            actions
        };
        let safe_note = match &plan.semantics {
            ReviewSemantics::SafeBatchV141(s) => Some(format!(
                "Safe v1.4.1 {} · threshold {}/{} · nonce {} · executor {} · fee payer {}",
                Format::middle_truncate(&s.safe_address, 26),
                s.threshold,
                s.owner_count,
                s.nonce,
                Format::middle_truncate(&s.executor_account, 22),
                Format::middle_truncate(&s.fee_payer_account, 22),
            )),
            _ => None,
        };
        let mut id_lines = vec![
            format!(
                "Authenticated caller: {} ({})",
                caller.authenticated_label, caller.authenticated_id
            ),
            format!(
                "Account & signer: {} · {}",
                plan.account_role, plan.signer_route.signer_label
            ),
            format!(
                "Chain: {} · Instance: {}",
                chain.caip2, chain.instance_generation
            ),
        ];
        if let Some(note) = caller.caller_note.as_ref() {
            id_lines.push(format!(
                "Untrusted caller text: {}",
                note.sanitized_display()
            ));
        }
        let cert_lines = std::iter::once(format!(
            "Decode: {} · Simulation: {}",
            plan.descriptor_provenance.source, plan.simulation.label
        ))
        .chain(
            plan.risks
                .iter()
                .map(|r| format!("[{}] {}: {}", risk_label(r.severity), r.title, r.detail)),
        );
        let disc = &plan.disclosure;
        let who_lines = [
            format!("Caller receives: {}", disc.caller_receives),
            format!("Network services see: {}", disc.network_services_see),
            format!("Public ledger: {}", disc.becomes_public),
        ];
        let effects = plan.effects.iter().map(|e| {
            v_flex()
                .min_w_0()
                .gap_0p5()
                .child(
                    review_line(format!(
                        "#{}: {} — {}",
                        e.index + 1,
                        e.action,
                        e.counterparty_label
                    ))
                    .font_medium(),
                )
                .child(review_line(format!(
                    "Full address: {}",
                    e.counterparty_address
                )))
        });
        let has_diff = !proj.diff_from_previous.is_empty() || review.stale_banner.is_some();
        let body = v_flex()
            .id("wallet-review-details-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .overflow_y_scroll()
            .when(has_diff, |el| {
                let diffs = proj
                    .diff_from_previous
                    .iter()
                    .map(|d| review_line(format!("{}: {} -> {}", d.field, d.before, d.after)));
                el.child(
                    review_box(
                        cx.theme().warning,
                        Some("Request changed — review updated fields carefully"),
                    )
                    .id("wallet-review-diff-banner")
                    .children(review.stale_banner.clone().map(review_line))
                    .children(diffs),
                )
            })
            .child(review_card("1. Request Identity", id_lines, cx))
            .child(
                review_card(
                    "2. Effects & Exact Amounts",
                    [format!("Maximum fee (separate asset): {}", fees.join(", "))],
                    cx,
                )
                .child(review_line(format!("Amount: {qty}")).font_medium())
                .children(effects)
                .when_some(safe_note, |el, l| el.child(review_line(l)))
                .child(
                    UiSurface::bar()
                        .pt_1()
                        .child(
                            Input::new(&self.amount_input)
                                .id("wallet-amount-input")
                                .flex_1(),
                        )
                        .child(
                            UiSurface::quiet(amount_status, cx).id("wallet-amount-parse-status"),
                        ),
                ),
            )
            .child(review_card("3. Certainty", cert_lines, cx))
            .child(review_card("4. Who Can See This?", who_lines, cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(Btn::v_ghost(
                        "wallet-toggle-details",
                        Format::pick(
                            review.show_technical_details,
                            "Hide technical details",
                            "Show technical details",
                        ),
                        |this, cx| {
                            if let Some(r) = this.active_review.as_mut() {
                                r.show_technical_details = !r.show_technical_details;
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    .when(review.show_technical_details, |el| {
                        let tech = format!(
                            "Plan JCS SHA-256: {} · Challenge: {}",
                            proj.plan_digest_sha256, proj.challenge_nonce
                        );
                        el.child(UiSurface::quiet(tech, cx))
                    }),
            );
        let acks = plan.required_acknowledgments.iter().map(|ack| {
            let aid = ack.ack_id.clone();
            UiSurface::checkbox(
                format!("wallet-ack-{aid}"),
                ack.label.clone(),
                review.checked_acks.contains(&aid),
                auth_busy,
                cx.listener(move |t, checked: &bool, _, cx| {
                    if let Some(r) = t.active_review.as_mut() {
                        if *checked {
                            r.checked_acks.insert(aid.clone());
                        } else {
                            r.checked_acks.remove(&aid);
                        }
                        cx.notify();
                    }
                }),
            )
        });
        let meta = format!(
            "Proposal ID {} · Revision {} · {} · {}",
            plan.proposal_id,
            plan.revision,
            chain.chain_name,
            chain.network_class.persistent_badge()
        );
        UiSurface::outlined_card("wallet-review-surface", cx)
            .size_full()
            .child(
                h_flex()
                    .id("wallet-review-heading")
                    .track_focus(&self.review_heading_focus)
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(UiSurface::heading_sm(plan.headline.clone()))
                            .child(UiSurface::quiet(meta, cx)),
                    )
                    .child(Btn::act(
                        "wallet-review-close",
                        "Close",
                        Btn::Ghost,
                        cx.listener(|t, _, w, cx| t.close_review(w, cx)),
                    )),
            )
            .child(body)
            .child(
                review_box(cx.theme().border, Some("5. Deliberate Choice"))
                    .children(acks)
                    .when_some(proj.blocked_reason.clone(), |el, reason| {
                        el.child(
                            PostureBanner::new(NoticeTone::SecurityOrange, reason)
                                .maybe_body(proj.blocked_remedy.clone().map(Into::into))
                                .render(cx),
                        )
                    })
                    .child(actions.render(cx)),
            )
            .when_some(proj.operation.clone(), |el, op| {
                let txs = op.transactions.iter().map(|t| {
                    review_line(format!(
                        "{} [{}]: {}",
                        t.tx_ref,
                        tx_status_label(t.status),
                        t.status_message
                    ))
                });
                el.child(
                    review_box(cx.theme().border, Some("6. Operation Result & Recovery"))
                        .id("wallet-operation-result")
                        .child(review_line(op.status_summary.clone()).font_medium())
                        .children(txs)
                        .when(op.has_uncertain_or_in_flight_tx(), |el| {
                            el.child(Btn::v_ghost(
                                "wallet-check-status",
                                "Check status",
                                Self::check_active_attempt_status,
                                cx,
                            ))
                        }),
                )
            })
    }
}
