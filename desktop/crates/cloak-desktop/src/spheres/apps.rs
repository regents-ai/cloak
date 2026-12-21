//! Connected Apps sphere: Apps & Rules, Agent Home (19 MCP domains), Live Activity,
//! Permissions, and dedicated `WalletReviewView` (`WP-2E` ownership seam).
//!
//! Boundary rules:
//! - Never uses `Dialog` Enter-to-confirm.
//! - Never uses `NumberInput` f64 for financial quantities.
//! - Safe initial focus lands on the heading container, never on Confirm.

mod activity;
mod agent_home;
mod break_ui;
mod mcp_hub;
mod rules;
mod state;

use self::agent_home::agent_home_snapshot;
pub use self::rules::ledger_backup_row;
use self::state::{
    AppsSphereGlobal, AppsSubTab, AppsUiState, Slot, effective_door_port,
    inspect_neural_pii_readonly, load_firewall_policy_readonly, load_permission_grants_readonly,
    load_remote_leases_readonly, scan_installed_tools_blocking, stamp_from_session,
};
use crate::integration_shell::spawn_bg_apply;
use crate::state::{CloakSphere, ReviewSession};
use crate::workspace::WorkspaceWindow;
use cloak_core::storage;
use cloak_desktop_service::{DispatchFaultInjector, PresenceEvidence};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{
    BreakUiMode, Btn, act_btn, btn, card_box, dev_preview_banner, end_truncate, labeled_checkbox,
    middle_truncate, notice_banner, pick, quiet_value, section_heading_sm, section_heading_xs,
    section_picker, sub_surface, v_btn, v_ghost, window_mount_hook,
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

fn review_line(text: impl Into<SharedString>) -> Div {
    div().text_xs().child(text.into())
}

fn review_panel(border: Hsla, title: Option<&'static str>) -> Div {
    v_flex()
        .p_2()
        .gap_1()
        .rounded_sm()
        .border_1()
        .border_color(border)
        .when_some(title, |el, t| el.child(section_heading_xs(t)))
}

fn review_lines_card(
    title: &'static str,
    lines: impl IntoIterator<Item = String>,
    cx: &App,
) -> Div {
    sub_surface(cx)
        .gap_0p5()
        .child(section_heading_xs(title))
        .children(lines.into_iter().map(review_line))
}

fn review_ready(review: &ReviewSession) -> bool {
    review.projection.can_execute
        && review.all_required_acks_checked()
        && review.amount_matches_plan()
}

impl WorkspaceWindow {
    pub(super) fn apps_ui<'a>(&self, cx: &'a App) -> Option<&'a AppsUiState> {
        cx.try_global::<AppsSphereGlobal>()?
            .0
            .windows
            .get(&self.window_id)
    }

    pub(super) fn apps_session_current(&self, expected_gen: u64, cx: &App) -> bool {
        let sess = self.session.read(cx);
        !sess.locked && sess.service_generation == expected_gen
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
        self.pending_presence_task = Some(cx.spawn(async move |weak_self, cx| {
            let auth_res = rx.recv().await;
            let _ = weak_self.update(cx, |this, cx| {
                if this.presence_request_gen == my_gen {
                    this.pending_presence_task = None;
                    on_done(this, auth_res, cx);
                }
            });
        }));
        my_gen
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

    fn review_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn cancel_review_presence(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_presence_task(Some(cx));
        let generation = self.presence_request_gen;
        self.update_apps_ui(cx, |st| {
            st.clear_stale_agent_home_presence(generation, false)
        });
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
                let default_qty = match &proj.plan.semantics {
                    ReviewSemantics::EvmTransfer { amount, .. } => {
                        amount.format_exact().unwrap_or_default()
                    }
                    _ => String::new(),
                };
                self.amount_input
                    .update(cx, |inp, cx| inp.set_value(default_qty, window, cx));
                let live_gen = self.session.read(cx).service_generation;
                self.active_review = Some(ReviewSession::new(proj, live_gen));
                window.focus(&self.review_heading_focus, cx);
                cx.notify();
            }
            Err(err) => self.set_session_notice(err.to_string(), cx),
        }
    }

    fn set_session_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.last_notice = Some(msg);
            cx.notify();
        });
        cx.notify();
    }

    pub fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_review_presence(cx);
        self.active_review = None;
        self.amount_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        window.focus(&self.window_focus, cx);
        cx.notify();
    }

    fn update_review(&mut self, projection: OwnerReviewProjection, cx: &App) {
        if let Some(review) = self.active_review.as_mut() {
            review.replace_on_update(projection, self.session.read(cx).service_generation, None);
        }
    }

    fn submit_review_decision(
        &mut self,
        request: &DecisionRequest,
        presence: &PresenceEvidence,
        success_notice: &'static str,
        cx: &mut Context<Self>,
    ) {
        let notice = match self.service.submit_owner_decision(
            request,
            &self.window_id,
            presence,
            &DispatchFaultInjector::default(),
        ) {
            Ok(proj) => {
                let msg = proj
                    .operation
                    .as_ref()
                    .map(|op| op.status_summary.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| success_notice.to_owned());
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
        success_notice: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.review_locked(cx) || self.session.read(cx).os_auth_in_progress {
            return;
        }
        let Some(review) = self.active_review.as_ref() else {
            return;
        };
        if matches!(choice, OwnerChoice::Confirm) && !review_ready(review) {
            return;
        }
        let req = DecisionRequest {
            proposal_id: review.proposal_id.clone(),
            expected_revision: review.revision,
            expected_generation: review.service_generation,
            plan_digest_sha256: review.projection.plan_digest_sha256.clone(),
            challenge_nonce: review.projection.challenge_nonce.clone(),
            choice,
            acknowledged_risk_ids: review.checked_acks.clone(),
        };
        if matches!(choice, OwnerChoice::Decline) {
            let pres = PresenceEvidence::unverified(
                review.service_generation,
                "decline does not require owner presence",
            );
            return self.submit_review_decision(&req, &pres, success_notice, cx);
        }
        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            let pres = PresenceEvidence::simulated_verified(review.service_generation);
            return self.submit_review_decision(&req, &pres, success_notice, cx);
        }
        if let Err(err) = self.service.ensure_custody_ready() {
            return self.set_session_notice(err.to_string(), cx);
        }
        let prompt = format!(
            "Confirm it is you to authorize {}",
            review.projection.plan.headline
        );
        self.start_owner_presence_task(
            prompt,
            req.expected_generation,
            Some("Confirm your identity to authorize this wallet action…"),
            move |this, auth_res, cx| {
                let still_matches = this.active_review.as_ref().is_some_and(|r| {
                    r.proposal_id == req.proposal_id
                        && r.revision == req.expected_revision
                        && r.service_generation == req.expected_generation
                        && r.projection.plan_digest_sha256 == req.plan_digest_sha256
                        && r.projection.challenge_nonce == req.challenge_nonce
                        && r.all_required_acks_checked()
                        && r.checked_acks == req.acknowledged_risk_ids
                });
                let message = match auth_res {
                    _ if !still_matches => {
                        "Review changed or closed during authentication; action was not submitted."
                            .into()
                    }
                    Ok(Ok(pres)) => {
                        return this.submit_review_decision(&req, &pres, success_notice, cx);
                    }
                    Ok(Err(err)) => err.to_string(),
                    Err(_) => "Owner authentication did not complete.".into(),
                };
                this.set_session_notice(message, cx);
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
        let notice = pick(
            self.service.is_fixture_mode(),
            "Simulated test transfer confirmed and recorded in local SQLite ledger.",
            "Transfer confirmed and recorded in local SQLite ledger.",
        );
        self.submit_review_choice(OwnerChoice::Confirm, notice, cx);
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
        let req = DecisionRequest {
            proposal_id: "p1".into(),
            expected_revision: 7,
            expected_generation: 3,
            plan_digest_sha256: fixtures::fixture_p1_rev7()
                .canonical_digest_sha256()
                .unwrap_or_default(),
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
        self.set_session_notice(
            match res {
                Err(err) => format!("Late rev-7 callback ignored safely: {err}"),
                Ok(_) => "Unexpected acceptance".into(),
            },
            cx,
        );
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
        match crate::router::consume_destination_for_window(&self.window_id, cx, |dest| {
            matches!(dest, CloakDestination::Apps { .. })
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

    pub(super) fn refresh_apps_disk_state(&self, show_tool_notice: bool, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let (service, data_dir) = (self.service.clone(), self.service.data_dir());
        let door_port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        let st = self.apps_ui_mut(cx);
        st.initial_disk_load_started = true;
        st.last_door_port = door_port;
        let scan_seq = (!st.slot(Slot::Wire).busy)
            .then(|| st.slot_mut(Slot::Scan).try_start())
            .flatten();
        let lease_seq = st.slot_mut(Slot::Lease).refresh_seq();
        let fw_seq = st.slot_mut(Slot::Firewall).refresh_seq();
        let neural_seq = st.slot_mut(Slot::NeuralPii).refresh_seq();
        let perm_seq = st.slot_mut(Slot::Perm).refresh_seq();
        let ah_seq = (!st.slot(Slot::AhAction).busy).then(|| st.slot_mut(Slot::AhSnap).next());
        let mcp_seq = st.slot_mut(Slot::McpSnap).refresh_seq();
        if [
            scan_seq, lease_seq, fw_seq, neural_seq, perm_seq, ah_seq, mcp_seq,
        ]
        .iter()
        .all(Option::is_none)
        {
            return;
        }
        let profile = st.hermes_profile().to_owned();
        spawn_bg_apply(
            cx,
            move || {
                (
                    scan_seq.and_then(|_| {
                        storage::user_home_dir().map(|h| {
                            scan_installed_tools_blocking(
                                &service,
                                &h,
                                &data_dir,
                                door_port,
                                Some(&profile),
                            )
                        })
                    }),
                    fw_seq.map(|_| load_firewall_policy_readonly(&data_dir)),
                    neural_seq.map(|_| inspect_neural_pii_readonly(&data_dir)),
                    lease_seq.map(|_| load_remote_leases_readonly(&data_dir)),
                    perm_seq.map(|_| load_permission_grants_readonly(&data_dir)),
                    ah_seq.map(|_| agent_home_snapshot(&service)),
                    mcp_seq.map(|_| service.external_mcp_snapshot()),
                )
            },
            move |this, (tool_scan, policy, neural, leases, perms, ah, mcp_snap), cx| {
                let current = this.apps_session_current(start_gen, cx);
                this.update_apps_ui(cx, |st| {
                    let scan_ok = scan_seq.is_some_and(|sg| st.slot_mut(Slot::Scan).finish(sg));
                    if !current {
                        return;
                    }
                    if scan_ok && let Some(scan) = tool_scan {
                        st.apply_tool_scan(scan, show_tool_notice);
                    }
                    let neural_err =
                        match neural.filter(|_| st.slot(Slot::NeuralPii).is_ready(neural_seq)) {
                            Some(Ok(n)) => {
                                st.apply_firewall_policy(None, Some(n));
                                None
                            }
                            Some(Err(e)) => {
                                st.neural.is_installed_on_disk = false;
                                st.policy.neural_pii_enabled = false;
                                Some(e)
                            }
                            None => None,
                        };
                    match policy.filter(|_| st.slot(Slot::Firewall).is_ready(fw_seq)) {
                        Some(Ok(p)) => {
                            st.firewall_policy_error = neural_err;
                            st.apply_firewall_policy(Some(p.unwrap_or_default()), None);
                        }
                        Some(Err(e)) => {
                            st.firewall_policy_error = Some(match neural_err {
                                Some(ne) => format!("{e} | {ne}"),
                                None => e,
                            });
                        }
                        None if neural_err.is_some() => st.firewall_policy_error = neural_err,
                        None => {}
                    }
                    if let Some((rows, err)) = leases
                        && st.slot(Slot::Lease).is_ready(lease_seq)
                    {
                        st.remote_leases = rows;
                        st.remote_leases_error = err;
                    }
                    if let Some((grants, err)) = perms
                        && st.slot(Slot::Perm).is_ready(perm_seq)
                    {
                        st.perm_grants = grants;
                        st.perm_grants_error = err;
                    }
                    if let Some(ah_snap) = ah
                        && ah_seq == Some(st.slot(Slot::AhSnap).seq)
                    {
                        st.agent_home = ah_snap;
                    }
                    if let Some(ext_mcp) = mcp_snap
                        && st.slot(Slot::McpSnap).is_ready(mcp_seq)
                    {
                        st.external_mcp = ext_mcp;
                    }
                });
            },
        );
    }

    pub(crate) fn render_apps_and_review(
        &self,
        window: &mut Window,
        pane_width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let door_port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        let items = self.inbox.read(cx).items.clone();
        let (stamp, pending_sub) = (stamp_from_session(&sess), self.take_apps_sub_route(cx));
        let (pgen, has_pending_presence) = (
            self.presence_request_gen,
            self.pending_presence_task.is_some(),
        );
        let needs_write = pending_sub.is_some()
            || self.apps_ui(cx).is_some_and(|st| {
                st.needs_reconcile(stamp)
                    || st
                        .agent_home_presence_gen
                        .is_some_and(|g| !has_pending_presence || g != pgen)
            });
        let ui = if needs_write {
            let (snapshot, clip) = {
                let st = self.apps_ui_mut(cx);
                st.clear_stale_agent_home_presence(pgen, has_pending_presence);
                if let Some(sub) = pending_sub {
                    st.apply_sub_route(Some(sub), None);
                }
                let clip = st.reconcile_posture(stamp);
                (st.clone(), clip)
            };
            if let Some(c) = clip {
                c.scrub(&self.service, cx);
            }
            snapshot
        } else {
            self.apps_ui(cx).cloned().unwrap_or_default()
        };
        let (ws_weak, mode) = (cx.weak_entity(), self.break_ui_mode(cx));
        let has_inbox = !items.is_empty() || sess.last_notice.is_some() || sess.locked;
        let compact = pane_width < px(720.).max(window.rem_size() * 48.);
        let drawer = (compact && has_inbox && self.active_review.is_none()).then(|| {
            let nav = self.latest_routed_destination(cx).map_or(0, |(seq, _)| seq);
            window.use_keyed_state(("apps-compact-inbox", nav), cx, |_, _| false)
        });
        let inbox_open = if compact {
            drawer.as_ref().is_some_and(|open| *open.read(cx))
        } else {
            has_inbox && !ui.inbox_rail_collapsed
        };
        let (inbox_only, toggle) = (
            compact && inbox_open,
            has_inbox && (!compact || drawer.is_some()),
        );
        let button_space = if toggle {
            window.rem_size() * 8.
        } else {
            px(0.)
        };
        let close_drawer = drawer.clone();
        let sections = section_picker(
            AppsSubTab::ALL
                .into_iter()
                .map(|(t, id, l)| (t, id, l.into(), None)),
            (!inbox_only && self.active_review.is_none()).then_some(ui.active_tab),
            pane_width - px(32.) - button_space,
            window,
            cx,
            cx.listener(move |this, tab: &AppsSubTab, window, cx| {
                if let Some(open) = &close_drawer {
                    open.update(cx, |open, _| *open = false);
                }
                this.select_apps_tab(*tab, window, cx);
                window.focus(&this.window_focus, cx);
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
            .child(sections)
            .when(toggle, |row| {
                let label = if inbox_open {
                    "Hide Inbox".into()
                } else {
                    format!("Inbox ({})", items.len())
                };
                row.child(
                    act_btn(
                        "apps-toggle-inbox-rail",
                        label,
                        Btn::Ghost,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(open) = &drawer {
                                open.update(cx, |open, _| *open = !*open);
                                cx.notify();
                            } else {
                                this.update_apps_ui(cx, |st| {
                                    st.inbox_rail_collapsed = !st.inbox_rail_collapsed
                                });
                            }
                        }),
                    )
                    .aria_expanded(inbox_open),
                )
            });

        v_flex()
            .id("apps-agent-home-surface")
            .size_full()
            .min_w_0()
            .child(window_mount_hook(move |window, cx| {
                let _ = ws_weak.update(cx, |this, cx| {
                    AppsSphereGlobal::bind_window_lifecycle(
                        &this.window_id, &this.session, &this.service, window, cx,
                    );
                    let cur_port = effective_door_port(this.host_readonly.read(cx).host.door_port);
                    if this.apps_ui(cx).is_none_or(|st| !st.initial_disk_load_started || st.last_door_port != cur_port) {
                        this.refresh_apps_disk_state(false, cx);
                    }
                });
            }))
            .child(subtab_bar)
            .when(mode != BreakUiMode::Normal, |el| {
                el.child(div().px_3().pt_2().child(dev_preview_banner(
                    mode,
                    "Synthetic preview fixture data is displayed (not live leases, grants, or activity).",
                    cx,
                )))
            })
            .when_some(ui.notice.clone(), |el, (tone, msg)| {
                el.child(div().px_3().pt_2().child(notice_banner(tone, msg, None, cx)))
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
                        el.child(self.render_apps_inbox_rail(&sess, items, cx).when_else(
                            compact,
                            |col| col.w_full(),
                            |col| col.w(px(196.)),
                        ))
                    })
                    .when(!inbox_only, |el| {
                        let panel = div().flex_1().min_w_0().h_full();
                        el.child(if let Some(review) = &self.active_review {
                            panel.child(self.render_wallet_review(review, sess.display_locale, sess.os_auth_in_progress, cx))
                        } else {
                            match ui.active_tab {
                                AppsSubTab::AppsAndRules => panel.child(
                                    self.render_apps_rules_tab(&ui, stamp, sess.apps_paused, door_port, cx),
                                ),
                                AppsSubTab::McpHub => panel.child(
                                    self.render_mcp_hub_tab(&ui, stamp, sess.apps_paused, window, cx),
                                ),
                                AppsSubTab::AgentHome => panel.child(
                                    self.render_agent_home_tab(&ui, stamp, sess.os_auth_in_progress, cx),
                                ),
                                AppsSubTab::LiveActivity => panel.child(self.render_live_activity_tab(&ui, door_port, cx)),
                                AppsSubTab::Permissions => panel.child(self.render_permissions_tab(&ui, stamp, cx)),
                            }
                        })
                    }),
            )
    }

    fn select_apps_tab(&mut self, tab: AppsSubTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_review.is_some() {
            self.close_review(window, cx);
        }
        self.update_apps_ui(cx, |st| {
            st.active_tab = tab;
            st.clear_notice();
        });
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
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        v_flex()
            .id("agent-home-inbox-column")
            .min_w_0()
            .max_h_full()
            .overflow_y_scroll()
            .max_w_full()
            .flex_shrink_0()
            .gap_2()
            .when_some(sess.last_notice.clone(), |el, notice| {
                el.child(
                    sub_surface(cx)
                        .id("pilot-notice-banner")
                        .child(review_line(notice)),
                )
            })
            .when(sess.locked, |el| {
                el.child(
                    card_box("wallet-locked-card", cx)
                        .child(section_heading_sm("Wallet review locked"))
                        .child(quiet_value(
                            sess.lock_reason.clone().unwrap_or_else(|| {
                                "Locked. Re-authenticate to inspect details.".into()
                            }),
                            cx,
                        ))
                        .child(v_btn(
                            "wallet-unlock-btn",
                            pick(
                                sess.os_auth_in_progress,
                                "Authenticating…",
                                "Re-authenticate (Fresh Snapshot)",
                            ),
                            Btn::Primary,
                            sess.os_auth_in_progress,
                            |this, cx| this.request_verified_unlock(cx),
                            cx,
                        )),
                )
            })
            .child(
                card_box("agent-home-inbox-card", cx)
                    .child(section_heading_sm("Agent Home Inbox"))
                    .child(quiet_value(
                        "Redacted references only; detail loads on open.",
                        cx,
                    ))
                    .children(items.into_iter().map(|item| {
                        review_panel(cx.theme().border, None)
                            .id(format!("inbox-item-{}", item.proposal_id))
                            .child(
                                review_line(format!(
                                    "{} · {}",
                                    item.proposal_id,
                                    end_truncate(&item.summary_label, 34)
                                ))
                                .font_medium(),
                            )
                            .child(quiet_value(
                                format!(
                                    "rev {} · {} · {}",
                                    item.revision, item.state, item.environment_badge
                                ),
                                cx,
                            ))
                            .child(btn(
                                format!("inbox-row-{}", item.proposal_id),
                                "Open review",
                                Btn::Ghost,
                                sess.locked || sess.os_auth_in_progress,
                                cx.listener(move |this, _, window, cx| {
                                    this.open_proposal_review(&item.proposal_id, window, cx);
                                }),
                            ))
                    })),
            )
    }

    fn render_wallet_review(
        &self,
        review: &ReviewSession,
        locale: DisplayLocale,
        os_auth_in_progress: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let proj = &review.projection;
        let plan = &proj.plan;
        let (chain, caller) = (&plan.chain_context, &plan.caller);
        let confirm_enabled = review_ready(review) && !os_auth_in_progress;
        let primary_qty = plan
            .formatted_primary_amount(locale)
            .unwrap_or_else(|| "See ordered effects below".into());
        let fee_line = plan
            .max_fees
            .iter()
            .filter_map(|f| f.format_with_unit(locale).ok())
            .collect::<Vec<_>>()
            .join(", ");
        let amount_parse_status = match &review.amount_check_result {
            Ok(val) => {
                let dec = match &plan.semantics {
                    ReviewSemantics::EvmTransfer { amount, .. } => amount.decimals,
                    _ => 6,
                };
                format!(
                    "Exact U256 valid: {} (atomic {})",
                    format_exact_decimal(*val, dec, true),
                    val.to_dec_string()
                )
            }
            Err(err) => format!("Input check: {err}"),
        };
        let action_row = h_flex()
            .gap_2()
            .flex_wrap()
            .child(v_btn(
                "wallet-review-decline",
                "Decline",
                Btn::Danger,
                os_auth_in_progress || proj.review_state != "awaiting_review",
                Self::decline_active_review,
                cx,
            ))
            .when(proj.can_execute, |el| {
                el.child(v_btn(
                    "wallet-review-confirm",
                    pick(
                        self.service.is_fixture_mode(),
                        "Confirm test transfer",
                        "Confirm transfer",
                    ),
                    Btn::Primary,
                    !confirm_enabled,
                    Self::confirm_active_review,
                    cx,
                ))
            });
        #[cfg(any(test, feature = "fixture-pilot"))]
        let action_row = action_row.when(
            self.service.is_fixture_mode() && plan.proposal_id == "p1",
            |el| {
                el.child(v_ghost(
                    "wallet-mutate-p1-amount",
                    "Simulate Rev 8 (+1 atomic unit)",
                    Self::trigger_p1_mutation_amount,
                    cx,
                ))
                .child(v_ghost(
                    "wallet-mutate-p1-recipient",
                    "Simulate Rev 8 (Recipient)",
                    Self::trigger_p1_mutation_recipient,
                    cx,
                ))
                .child(v_ghost(
                    "wallet-stale-rev7-callback",
                    "Simulate Late Rev 7 Callback",
                    Self::trigger_stale_rev7_callback,
                    cx,
                ))
            },
        );

        let body = v_flex()
            .id("wallet-review-details-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .overflow_y_scroll()
            .when(
                !proj.diff_from_previous.is_empty() || review.stale_banner.is_some(),
                |el| {
                    el.child(
                        review_panel(
                            cx.theme().warning,
                            Some("Request changed — review updated fields carefully"),
                        )
                        .id("wallet-review-diff-banner")
                        .children(review.stale_banner.clone().map(review_line))
                        .children(proj.diff_from_previous.iter().map(|d| {
                            review_line(format!("{}: {} -> {}", d.field, d.before, d.after))
                        })),
                    )
                },
            )
            .child(
                review_lines_card(
                    "1. Request Identity",
                    [
                        format!(
                            "Authenticated caller: {} ({})",
                            caller.authenticated_label, caller.authenticated_id
                        ),
                        format!(
                            "Account & signer: {} · {}",
                            plan.account_role, plan.signer_route.signer_label
                        ),
                    ],
                    cx,
                )
                .child(quiet_value(
                    format!("Chain: {} · Instance: {}", chain.caip2, chain.instance_generation),
                    cx,
                ))
                .when_some(caller.caller_note.as_ref(), |el, note| {
                    el.child(quiet_value(
                        format!("Untrusted caller text: {}", note.sanitized_display()),
                        cx,
                    ))
                }),
            )
            .child(
                review_lines_card(
                    "2. Effects & Exact Amounts",
                    [format!("Maximum fee (separate asset): {fee_line}")],
                    cx,
                )
                .child(review_line(format!("Amount: {primary_qty}")).font_medium())
                .children(plan.effects.iter().map(|eff| {
                    v_flex()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            review_line(format!(
                                "#{}: {} — {}",
                                eff.index + 1,
                                eff.action,
                                eff.counterparty_label
                            ))
                            .font_medium(),
                        )
                        .child(review_line(format!("Full address: {}", eff.counterparty_address)))
                }))
                .when_some(
                    match &plan.semantics {
                        ReviewSemantics::SafeBatchV141(s) => Some(format!(
                            "Safe v1.4.1 {} · threshold {}/{} · nonce {} · executor {} · fee payer {}",
                            middle_truncate(&s.safe_address, 26),
                            s.threshold,
                            s.owner_count,
                            s.nonce,
                            middle_truncate(&s.executor_account, 22),
                            middle_truncate(&s.fee_payer_account, 22),
                        )),
                        _ => None,
                    },
                    |el, line| el.child(review_line(line)),
                )
                .child(
                    h_flex()
                        .pt_1()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(Input::new(&self.amount_input).id("wallet-amount-input").flex_1())
                        .child(quiet_value(amount_parse_status, cx).id("wallet-amount-parse-status")),
                ),
            )
            .child(review_lines_card(
                "3. Certainty",
                std::iter::once(format!(
                    "Decode: {} · Simulation: {}",
                    plan.descriptor_provenance.source, plan.simulation.label
                ))
                .chain(plan.risks.iter().map(|r| {
                    let sev = match r.severity {
                        RiskSeverity::Critical => "Critical",
                        RiskSeverity::High => "High",
                        RiskSeverity::Warning => "Notice",
                        RiskSeverity::Info => "Info",
                    };
                    format!("[{sev}] {}: {}", r.title, r.detail)
                })),
                cx,
            ))
            .child(review_lines_card(
                "4. Who Can See This?",
                [
                    format!("Caller receives: {}", plan.disclosure.caller_receives),
                    format!("Network services see: {}", plan.disclosure.network_services_see),
                    format!("Public ledger: {}", plan.disclosure.becomes_public),
                ],
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(v_ghost(
                        "wallet-toggle-details",
                        pick(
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
                        el.child(quiet_value(
                            format!(
                                "Plan JCS SHA-256: {} · Challenge: {}",
                                proj.plan_digest_sha256, proj.challenge_nonce
                            ),
                            cx,
                        ))
                    }),
            );
        v_flex()
            .id("wallet-review-surface")
            .size_full()
            .min_w_0()
            .p_3()
            .gap_2()
            .rounded(px(10.))
            .border_1()
            .border_color(cx.theme().border)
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
                            .child(section_heading_sm(plan.headline.clone()))
                            .child(quiet_value(
                                format!(
                                    "{} · rev {} · {} · {}",
                                    plan.proposal_id,
                                    plan.revision,
                                    chain.chain_name,
                                    chain.network_class.persistent_badge()
                                ),
                                cx,
                            )),
                    )
                    .child(act_btn(
                        "wallet-review-close",
                        "Close",
                        Btn::Ghost,
                        cx.listener(|this, _, window, cx| this.close_review(window, cx)),
                    )),
            )
            .child(body)
            .child(
                review_panel(cx.theme().border, Some("5. Deliberate Choice"))
                    .children(plan.required_acknowledgments.iter().map(|ack| {
                        let ack_id = ack.ack_id.clone();
                        labeled_checkbox(
                            format!("wallet-ack-{}", ack.ack_id),
                            ack.label.clone(),
                            review.checked_acks.contains(&ack_id),
                            os_auth_in_progress,
                            cx.listener(move |this, is_checked: &bool, _, cx| {
                                if let Some(r) = this.active_review.as_mut() {
                                    if *is_checked {
                                        r.checked_acks.insert(ack_id.clone());
                                    } else {
                                        r.checked_acks.remove(&ack_id);
                                    }
                                    cx.notify();
                                }
                            }),
                        )
                    }))
                    .when_some(proj.blocked_reason.clone(), |el, reason| {
                        el.child(
                            v_flex()
                                .gap_0p5()
                                .child(review_line(reason).font_medium())
                                .children(proj.blocked_remedy.clone().map(|r| quiet_value(r, cx))),
                        )
                    })
                    .child(action_row),
            )
            .when_some(proj.operation.clone(), |el, op| {
                el.child(
                    review_panel(cx.theme().border, Some("6. Operation Result & Recovery"))
                        .id("wallet-operation-result")
                        .child(review_line(op.status_summary.clone()).font_medium())
                        .children(op.transactions.iter().map(|t| {
                            let tag = match t.status {
                                TxStatus::Confirmed => "Confirmed",
                                TxStatus::Submitted => "Submitted",
                                TxStatus::AwaitingConfirmation => "Awaiting confirmation",
                                TxStatus::RevertedWithFees => "Reverted (fees charged)",
                                TxStatus::Expired => "Expired (not included)",
                                TxStatus::ReorgedMissing => "Receipt disappeared (reorg)",
                                TxStatus::OutcomeUnknown => "Status unknown",
                                TxStatus::PreparedNotSent => "Prepared (not sent)",
                            };
                            review_line(format!("{} [{tag}]: {}", t.tx_ref, t.status_message))
                        }))
                        .when(op.has_uncertain_or_in_flight_tx(), |el| {
                            el.child(v_ghost(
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
