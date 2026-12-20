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
mod rules;
mod state;

use self::agent_home::agent_home_snapshot;
pub use self::rules::ledger_backup_row;
use self::state::{
    AppsSphereGlobal, AppsSubTab, AppsUiState, effective_door_port, inspect_neural_pii_readonly,
    load_firewall_policy_readonly, load_permission_grants_readonly, load_remote_leases_readonly,
    probe_lease_clipboard_if_needed, scan_installed_tools_blocking, stamp_from_session,
};
use crate::state::{CloakSphere, ReviewSession};
use crate::workspace::WorkspaceWindow;
use cloak_core::storage;
use cloak_desktop_service::{DispatchFaultInjector, PresenceEvidence};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{
    BreakUiMode, Btn, act_btn, btn, card_box, dev_preview_banner, end_truncate, middle_truncate,
    notice_banner, pick, quiet_value, section_heading_sm, section_heading_xs, section_picker,
    v_ghost, window_mount_hook,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use wallet_clear_sign_core::{
    DecisionRequest, DisplayLocale, OwnerChoice, OwnerReviewProjection, ReviewSemantics,
    RiskSeverity, TxStatus, format_exact_decimal,
};
#[cfg(any(test, feature = "fixture-pilot"))]
use wallet_clear_sign_core::{ReviewPlanV1, fixtures};

fn review_line(text: String) -> Div {
    div().text_xs().child(text)
}

fn review_box() -> Div {
    v_flex().p_2().rounded_sm()
}

fn review_card(title: &'static str, cx: &App) -> Div {
    review_box()
        .gap_0p5()
        .bg(cx.theme().secondary)
        .child(section_heading_xs(title))
}

fn review_panel(border: Hsla) -> Div {
    review_box().gap_1().border_1().border_color(border)
}

fn review_ready(review: &ReviewSession) -> bool {
    review.projection.can_execute
        && review.all_required_acks_checked()
        && review.amount_matches_plan()
}

fn copied_lease_matches(state: &AppsUiState, clipboard: Option<&str>) -> bool {
    state.one_time_lease_copied
        && state
            .one_time_lease
            .as_ref()
            .zip(clipboard)
            .is_some_and(|(lease, text)| lease.matches_clipboard(text))
}

impl WorkspaceWindow {
    fn apps_ui<'a>(&self, cx: &'a App) -> Option<&'a AppsUiState> {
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

    fn review_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked
            || !self
                .service
                .snapshot()
                .is_ok_and(|snapshot| !snapshot.locked)
    }

    fn cancel_review_presence(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_presence_task(Some(cx));
        let generation = self.presence_request_gen;
        self.update_apps_ui(cx, |state| {
            state.clear_stale_agent_home_presence(generation, false)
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
        // Closing a review NEVER implies approval or cancels a still-pending request.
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
            Ok(projection) => {
                let notice = projection
                    .operation
                    .as_ref()
                    .map(|op| op.status_summary.clone())
                    .filter(|summary| !summary.trim().is_empty())
                    .unwrap_or_else(|| success_notice.to_owned());
                self.update_review(projection, cx);
                notice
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
        if self.review_locked(cx) {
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
            if self.session.read(cx).os_auth_in_progress {
                return;
            }
            let pres = PresenceEvidence::unverified(
                review.service_generation,
                "decline does not require owner presence",
            );
            self.submit_review_decision(&req, &pres, success_notice, cx);
            return;
        }

        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            let pres = PresenceEvidence::simulated_verified(review.service_generation);
            self.submit_review_decision(&req, &pres, success_notice, cx);
            return;
        }

        if self.session.read(cx).os_auth_in_progress {
            return;
        }
        if let Err(err) = self.service.ensure_custody_ready() {
            self.set_session_notice(err.to_string(), cx);
            return;
        }
        let prompt = format!(
            "Confirm it is you to authorize {}",
            review.projection.plan.headline
        );
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_gen = self.presence_request_gen;
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            s.last_notice = Some("Confirm your identity to authorize this wallet action…".into());
            cx.notify();
        });
        cx.notify();

        let rx = self
            .service
            .request_owner_presence_async(prompt, req.expected_generation);
        self.pending_presence_task = Some(cx.spawn(async move |weak_self, cx| {
            let auth_res = rx.recv().await;
            let _ = weak_self.update(cx, |this, cx| {
                if this.presence_request_gen != my_gen {
                    return;
                }
                this.pending_presence_task = None;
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
                    Ok(Ok(presence)) => {
                        return this.submit_review_decision(&req, &presence, success_notice, cx);
                    }
                    Ok(Err(err)) => err.to_string(),
                    Err(_) => "Owner authentication did not complete.".into(),
                };
                this.set_session_notice(message, cx);
                this.refresh_all_stores(cx);
            });
        }));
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
        let stale = fixtures::fixture_p1_rev7();
        let req = DecisionRequest {
            proposal_id: "p1".into(),
            expected_revision: 7,
            expected_generation: 3,
            plan_digest_sha256: stale.canonical_digest_sha256().unwrap_or_default(),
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
                self.refresh_all_stores(cx);
                cx.notify();
            }
            Err(err) => {
                self.set_session_notice(format!("Could not check status: {err}"), cx);
                self.refresh_all_stores(cx);
            }
        }
    }

    fn set_apps_sub_route(&self, sub: Option<&str>, item_id: Option<&str>, cx: &mut Context<Self>) {
        self.update_apps_ui(cx, |state| state.apply_sub_route(sub, item_id));
        if self
            .apps_ui(cx)
            .is_some_and(|state| state.initial_disk_load_started)
        {
            self.refresh_apps_disk_state(false, cx);
        }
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
        self.set_apps_sub_route(Some(sub), None, cx);
        true
    }

    pub(super) fn refresh_apps_disk_state(&self, show_tool_notice: bool, cx: &mut Context<Self>) {
        let stamp = stamp_from_session(self.session.read(cx));
        let service = self.service.clone();
        let door_port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        let data_dir = self.service.data_dir();
        let state = self.apps_ui_mut(cx);
        state.initial_disk_load_started = true;
        state.last_door_port = door_port;
        let scan_gen = (!state.scan_in_flight && state.wire_in_flight.is_none()).then(|| {
            state.scan_in_flight = true;
            state.next_scan_gen()
        });
        let lease_gen = (!state.lease_busy).then(|| state.next_lease_gen());
        let fw_gen = (!state.firewall_busy).then(|| state.next_firewall_gen());
        let neural_gen = (!state.neural_pii_busy).then(|| state.next_neural_pii_gen());
        let perm_gen = (!state.perm_busy).then(|| state.next_perm_gen());
        let ah_gen = state
            .agent_home_busy
            .is_none()
            .then(|| state.next_agent_home_gen());
        if [scan_gen, lease_gen, fw_gen, neural_gen, perm_gen, ah_gen]
            .iter()
            .all(Option::is_none)
        {
            return;
        }
        let profile = state.hermes_profile.clone();
        crate::integration_shell::spawn_bg_apply(
            cx,
            move || {
                let tool_scan = scan_gen.and_then(|_| {
                    let home = storage::user_home_dir()?;
                    Some(scan_installed_tools_blocking(
                        &home,
                        &data_dir,
                        door_port,
                        Some(&profile),
                    ))
                });
                let policy = fw_gen.map(|_| load_firewall_policy_readonly(&data_dir));
                let neural = neural_gen.map(|_| inspect_neural_pii_readonly(&data_dir));
                let leases = lease_gen.map(|_| {
                    load_remote_leases_readonly(&data_dir, stamp.effective_profile, stamp.offline)
                });
                let perms = perm_gen.map(|_| load_permission_grants_readonly(&data_dir));
                let ah = ah_gen.map(|_| agent_home_snapshot(&service));
                (tool_scan, policy, neural, leases, perms, ah)
            },
            move |this, (tool_scan, policy, neural, leases, perms, ah), cx| {
                this.update_apps_ui(cx, |st| {
                    if scan_gen == Some(st.scan_gen) {
                        if let Some(scan) = tool_scan {
                            st.apply_tool_scan(scan, show_tool_notice);
                        } else {
                            st.scan_in_flight = false;
                        }
                    }
                    let mut neural_err: Option<String> = None;
                    if let Some(n_res) = neural
                        && neural_gen == Some(st.neural_pii_gen)
                        && !st.neural_pii_busy
                    {
                        match n_res {
                            Ok(n) => st.apply_firewall_policy(None, Some(n)),
                            Err(e) => {
                                st.neural_pii_installed = false;
                                st.neural_pii_enabled = false;
                                neural_err = Some(e);
                            }
                        }
                    }
                    if let Some(p_res) = policy
                        && fw_gen == Some(st.firewall_gen)
                        && !st.firewall_busy
                    {
                        match p_res {
                            Ok(p) => {
                                st.firewall_policy_error = neural_err;
                                st.apply_firewall_policy(Some(p.unwrap_or_default()), None);
                            }
                            Err(e) => {
                                st.firewall_policy_error = Some(match neural_err {
                                    Some(ne) => format!("{e} | {ne}"),
                                    None => e,
                                });
                            }
                        }
                    } else if let Some(e) = neural_err {
                        st.firewall_policy_error = Some(e);
                    }
                    if let Some(l_res) = leases
                        && lease_gen == Some(st.lease_gen)
                        && !st.lease_busy
                    {
                        (st.remote_leases, st.lease_meta, st.remote_leases_error) = l_res;
                    }
                    if let Some(pm_res) = perms
                        && perm_gen == Some(st.perm_gen)
                        && !st.perm_busy
                    {
                        (st.perm_grants, st.perm_grants_error) = pm_res;
                    }
                    if let Some(ah_snap) = ah
                        && ah_gen == Some(st.agent_home_gen)
                    {
                        st.agent_home = ah_snap;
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
        let stamp = stamp_from_session(&sess);

        let pending_sub = self.take_apps_sub_route(cx);
        let pgen = self.presence_request_gen;
        let has_pending_presence = self.pending_presence_task.is_some();
        let needs_write = pending_sub.is_some()
            || self.apps_ui(cx).is_some_and(|st| {
                st.needs_reconcile(stamp)
                    || st
                        .agent_home_presence_gen
                        .is_some_and(|generation| !has_pending_presence || generation != pgen)
            });
        let ui = if needs_write {
            let clip_now = probe_lease_clipboard_if_needed(&self.window_id, cx);
            let (snapshot, clear_clip) = {
                let st = self.apps_ui_mut(cx);
                st.clear_stale_agent_home_presence(pgen, has_pending_presence);
                if let Some(sub) = pending_sub {
                    st.apply_sub_route(Some(sub), None);
                }
                let clip_matched = copied_lease_matches(st, clip_now.as_deref());
                let wiped_copied = st.reconcile_posture_persistent(stamp);
                (st.clone(), wiped_copied && clip_matched)
            };
            if clear_clip {
                cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                let _ = self.service.set_owned_clipboard_secret(None);
            }
            snapshot
        } else {
            self.apps_ui(cx).cloned().unwrap_or_default()
        };
        let ws_weak = cx.weak_entity();
        let banner = |content: Div| div().px_3().pt_2().child(content);
        let mode = self.break_ui_mode(cx);

        let has_inbox = !items.is_empty() || sess.last_notice.is_some() || sess.locked;
        let compact = pane_width < px(720.).max(window.rem_size() * 48.);
        // A compact inbox takes the place of the current page. Keep the wide rail preference separate.
        let drawer = (compact && has_inbox && self.active_review.is_none()).then(|| {
            let nav = self.latest_routed_destination(cx).map_or(0, |(seq, _)| seq);
            window.use_keyed_state(("apps-compact-inbox", nav), cx, |_, _| false)
        });
        let inbox_open = if compact {
            drawer.as_ref().is_some_and(|open| *open.read(cx))
        } else {
            has_inbox && !ui.inbox_rail_collapsed
        };
        let inbox_only = compact && inbox_open;
        let toggle = has_inbox && (!compact || drawer.is_some());
        let button_space = if toggle {
            window.rem_size() * 8.
        } else {
            px(0.)
        };
        let tabs = AppsSubTab::ALL
            .into_iter()
            .map(|(tab, id, label)| (tab, id, label.into(), None));
        let close_drawer = drawer.clone();
        let sections = section_picker(
            tabs,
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
                    let needs_refresh = this.apps_ui(cx).is_none_or(|state| {
                        !state.initial_disk_load_started || state.last_door_port != cur_port
                    });
                    if needs_refresh {
                        this.refresh_apps_disk_state(false, cx);
                    }
                });
            }))
            .child(subtab_bar)
            .when(mode != BreakUiMode::Normal, |el| {
                el.child(banner(dev_preview_banner(
                    mode,
                    "Synthetic preview fixture data is displayed (not live leases, grants, or activity).",
                    cx,
                )))
            })
            .when_some(ui.status_notice.clone(), |el, msg| {
                el.child(banner(notice_banner(ui.status_notice_tone, msg, None, cx)))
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
                        el.child(self.render_apps_inbox_rail(&sess, items, cx)
                            .when_else(compact, |col| col.w_full(), |col| col.w(px(196.))))
                    })
                    .when(!inbox_only, |el| {
                        let panel = div().flex_1().min_w_0().h_full();
                        el.child(if let Some(review) = &self.active_review {
                            panel.child(self.render_wallet_review(
                                review, sess.display_locale, sess.os_auth_in_progress, cx,
                            ))
                        } else {
                            match ui.active_tab {
                                AppsSubTab::AppsAndRules => panel.child(
                                    self.render_apps_rules_tab(&ui, stamp, sess.apps_paused, door_port, cx)
                                ),
                                AppsSubTab::AgentHome => panel.child(
                                    self.render_agent_home_tab(&ui, stamp, sess.os_auth_in_progress, cx)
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
        self.update_apps_ui(cx, |state| {
            state.active_tab = tab;
            state.clear_notice();
        });
        match tab {
            AppsSubTab::AppsAndRules => self.refresh_apps_disk_state(false, cx),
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
        let clip_now = probe_lease_clipboard_if_needed(&self.window_id, cx);
        let mut clear_clip = false;
        self.update_apps_ui(cx, |st| {
            clear_clip = copied_lease_matches(st, clip_now.as_deref());
            st.wipe_sensitive_state();
            st.clear_notice();
        });
        if clear_clip {
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            let _ = self.service.set_owned_clipboard_secret(None);
        }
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
        let metadata = |text: String| quiet_value(text, cx);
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
                    review_line(notice)
                        .id("pilot-notice-banner")
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary),
                )
            })
            .when(sess.locked, |el| {
                el.child(
                    card_box("wallet-locked-card", cx)
                        .child(section_heading_sm("Wallet review locked"))
                        .child(metadata(sess.lock_reason.clone().unwrap_or_else(|| {
                            "Locked. Re-authenticate to inspect details.".into()
                        })))
                        .child(
                            Button::new("wallet-unlock-btn")
                                .small()
                                .primary()
                                .disabled(sess.os_auth_in_progress)
                                .label(pick(
                                    sess.os_auth_in_progress,
                                    "Authenticating…",
                                    "Re-authenticate (Fresh Snapshot)",
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_verified_unlock(cx);
                                })),
                        ),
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
                        let summary = end_truncate(&item.summary_label, 34);
                        review_panel(cx.theme().border)
                            .id(format!("inbox-item-{}", item.proposal_id))
                            .child(
                                review_line(format!("{} · {}", item.proposal_id, summary))
                                    .font_medium(),
                            )
                            .child(metadata(format!(
                                "rev {} · {} · {}",
                                item.revision, item.state, item.environment_badge
                            )))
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
        let chain = &plan.chain_context;
        let caller = &plan.caller;
        let confirm_enabled = review_ready(review) && !os_auth_in_progress;
        let metadata = |text: String| quiet_value(text, cx);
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
                            .child(metadata(format!(
                                "{} · rev {} · {} · {}",
                                plan.proposal_id,
                                plan.revision,
                                chain.chain_name,
                                chain.network_class.persistent_badge()
                            ))),
                    )
                    .child(act_btn(
                        "wallet-review-close",
                        "Close",
                        Btn::Ghost,
                        cx.listener(|this, _, window, cx| this.close_review(window, cx)),
                    )),
            )
            .child(
                v_flex()
                    .id("wallet-review-details-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap_2()
                    .overflow_y_scroll()
                    .when(!proj.diff_from_previous.is_empty() || review.stale_banner.is_some(), |el| {
                        el.child(
                            review_panel(cx.theme().warning)
                                .id("wallet-review-diff-banner")
                                .child(section_heading_xs(
                                    "Request changed — review updated fields carefully",
                                ))
                                .when_some(review.stale_banner.clone(), |el, msg| {
                                    el.child(review_line(msg))
                                })
                                .children(proj.diff_from_previous.iter().map(|d| {
                                    review_line(format!("{}: {} -> {}", d.field, d.before, d.after))
                                })),
                        )
                    })
                    .child(
                        review_card("1. Request Identity", cx)
                            .child(review_line(format!(
                                "Authenticated caller: {} ({})",
                                caller.authenticated_label, caller.authenticated_id
                            )))
                            .child(review_line(format!(
                                "Account & signer: {} · {}",
                                plan.account_role, plan.signer_route.signer_label
                            )))
                            .child(metadata(format!("Chain: {} · Instance: {}", chain.caip2, chain.instance_generation)))
                            .when_some(caller.caller_note.as_ref(), |el, note| {
                                el.child(metadata(format!("Untrusted caller text: {}", note.sanitized_display())))
                            }),
                    )
                    .child(
                        review_card("2. Effects & Exact Amounts", cx)
                            .child(review_line(format!("Amount: {primary_qty}")).font_medium())
                            .child(review_line(format!("Maximum fee (separate asset): {fee_line}")))
                            .children(plan.effects.iter().map(|eff| {
                                v_flex()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(review_line(format!(
                                        "#{}: {} — {}",
                                        eff.index + 1,
                                        eff.action,
                                        eff.counterparty_label
                                    )).font_medium())
                                    .child(review_line(format!("Full address: {}", eff.counterparty_address)))
                            }))
                            .children(match &plan.semantics {
                                ReviewSemantics::SafeBatchV141(safe) => Some(review_line(format!(
                                    "Safe v1.4.1 {} · threshold {}/{} · nonce {} · executor {} · fee payer {}",
                                    middle_truncate(&safe.safe_address, 26),
                                    safe.threshold,
                                    safe.owner_count,
                                    safe.nonce,
                                    middle_truncate(&safe.executor_account, 22),
                                    middle_truncate(&safe.fee_payer_account, 22),
                                ))),
                                _ => None,
                            })
                            .child(
                                h_flex()
                                    .pt_1()
                                    .gap_2()
                                    .items_center()
                                    .flex_wrap()
                                    .child(Input::new(&self.amount_input).id("wallet-amount-input").flex_1())
                                    .child(metadata(amount_parse_status).id("wallet-amount-parse-status")),
                            ),
                    )
                    .child(
                        review_card("3. Certainty", cx)
                            .child(review_line(format!(
                                "Decode: {} · Simulation: {}",
                                plan.descriptor_provenance.source, plan.simulation.label
                            )))
                            .children(plan.risks.iter().map(|r| {
                                let sev = match r.severity {
                                    RiskSeverity::Critical => "Critical",
                                    RiskSeverity::High => "High",
                                    RiskSeverity::Warning => "Notice",
                                    RiskSeverity::Info => "Info",
                                };
                                review_line(format!("[{sev}] {}: {}", r.title, r.detail))
                            })),
                    )
                    .child(
                        review_card("4. Who Can See This?", cx)
                            .child(review_line(format!("Caller receives: {}", plan.disclosure.caller_receives)))
                            .child(review_line(format!("Network services see: {}", plan.disclosure.network_services_see)))
                            .child(review_line(format!("Public ledger: {}", plan.disclosure.becomes_public))),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(act_btn(
                                "wallet-toggle-details",
                                pick(
                                    review.show_technical_details,
                                    "Hide technical details",
                                    "Show technical details",
                                ),
                                Btn::Ghost,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(r) = this.active_review.as_mut() {
                                        r.show_technical_details = !r.show_technical_details;
                                        cx.notify();
                                    }
                                }),
                            ))
                            .when(review.show_technical_details, |el| {
                                el.child(metadata(format!(
                                    "Plan JCS SHA-256: {} · Challenge: {}",
                                    proj.plan_digest_sha256, proj.challenge_nonce
                                )))
                            }),
                    ),
            )
            .child(
                review_panel(cx.theme().border)
                    .child(section_heading_xs("5. Deliberate Choice"))
                    .children(plan.required_acknowledgments.iter().map(|ack| {
                        let ack_id = ack.ack_id.clone();
                        Checkbox::new(format!("wallet-ack-{}", ack.ack_id))
                            .label(ack.label.clone())
                            .checked(review.checked_acks.contains(&ack_id))
                            .disabled(os_auth_in_progress)
                            .on_change(cx.listener(move |this, is_checked, _, cx| {
                                if let Some(r) = this.active_review.as_mut() {
                                    if *is_checked {
                                        r.checked_acks.insert(ack_id.clone());
                                    } else {
                                        r.checked_acks.remove(&ack_id);
                                    }
                                    cx.notify();
                                }
                            }))
                    }))
                    .when_some(proj.blocked_reason.clone(), |el, reason| {
                        el.child(
                            v_flex()
                                .gap_0p5()
                                .child(review_line(reason).font_medium())
                                .when_some(proj.blocked_remedy.clone(), |el, rem| {
                                    el.child(metadata(rem))
                                }),
                        )
                    })
                    .child({
                        let action_row = h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("wallet-review-decline")
                                    .small()
                                    .danger()
                                    .label("Decline")
                                    .disabled(os_auth_in_progress || proj.review_state != "awaiting_review")
                                    .on_click(cx.listener(|this, _, _, cx| this.decline_active_review(cx))),
                            )
                            .when(proj.can_execute, |el| {
                                let confirm_label = pick(
                                    self.service.is_fixture_mode(),
                                    "Confirm test transfer",
                                    "Confirm transfer",
                                );
                                el.child(
                                    Button::new("wallet-review-confirm")
                                        .small()
                                        .primary()
                                        .label(confirm_label)
                                        .disabled(!confirm_enabled)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_active_review(cx)
                                        })),
                                )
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
                        action_row
                    }),
            )
            .when_some(proj.operation.clone(), |el, op| {
                el.child(
                    review_panel(cx.theme().border)
                        .id("wallet-operation-result")
                        .child(section_heading_xs("6. Operation Result & Recovery"))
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
                            review_line(format!("{} [{}]: {}", t.tx_ref, tag, t.status_message))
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
