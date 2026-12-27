//! Regents Account (OAuth PKCE + Techtree deliveries), Regents Agents (SIWA),
//! and Phone Companion (`cloak-handoff` UI + async controllers).
//!
//! All disk/subprocess/network runtime work delegates to `cloak_pack_regents_network`.

#[cfg(feature = "pack-private-crypto")]
mod guardian;

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::regents_account::DeviceLinkPollStatus;
use cloak_core::regents_work::AgentRequest;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::discover_managed_tor_endpoint_in as discover_regents_tor_proxy;
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_pack_regents_network::account::{
    MAX_ACCOUNT_STATE_BYTES, account_manager, disconnect_account, download_techtree_order_package,
    fetch_techtree_orders, poll_device_link, run_siwa_agent, start_device_link,
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, CopySecretButton, FormPageBuilder, Format, NoticeTone,
    PostureBanner, QrCard, QrMatrix, Row, UiSurface,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::spheres::shared_integration::{
    ensure, format_countdown_secs, qr_detail_row, read_opt_input, set_opt_input, spawn_slot_tokio,
};
use crate::state::{AppSession, CloakSphere};

use super::handoff_bridge::{
    CompanionInvite, GuardianStatus, HandoffBridge, HandoffWireStatus, drain_companion_callbacks,
};
use super::schema::{
    PkceDeviceLinkState, RegentsSlug, SiwaAgentIdentity, connected_account, format_account_label,
    map_siwa_records, regents_online_allowed, validate_siwa_agent_name,
};
use super::state::{RegentsWorkbenchView, request_allowed};

pub(super) fn load_siwa_in(dir: &Path) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(cloak_desktop_service::list_readonly_siwa_identities_in(
        dir,
        MAX_ACCOUNT_STATE_BYTES,
    ))
}

pub(super) fn load_siwa(svc: &DesktopService) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(svc.list_readonly_siwa_identities(MAX_ACCOUNT_STATE_BYTES))
}

fn labeled(
    el: Div,
    id: &'static str,
    role: Role,
    lbl: impl Into<SharedString>,
) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    el.id(id).role(role).aria_label(lbl).test_support()
}

impl RegentsWorkbenchView {
    // -----------------------------------------------------------------------
    // Regents Account PKCE + Techtree orders + SIWA controllers
    // -----------------------------------------------------------------------

    fn spawn_order_req<T: Send + 'static>(
        &mut self,
        read_only: bool,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        fail: &'static str,
        ok: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let svc = self.service.clone();
        self.st.orders_read_only = read_only;
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.orders_slot,
            work,
            move |t, _, res, cx| {
                t.st.orders_read_only = false;
                if t.st.regents_via_tor || !t.session_allows_request(true) {
                    return cx.notify();
                }
                let show_orders = t.st.is_visible && Self::shows_orders_card(t.st.active_slug);
                if read_only && !show_orders {
                    return cx.notify();
                }
                match res {
                    Ok(v) => ok(t, v, cx),
                    Err(e) => {
                        let low = e.to_ascii_lowercase();
                        if low.contains("revoked") || low.contains("expired") {
                            t.account_state = PkceDeviceLinkState::Disconnected;
                            t.techtree_orders.clear();
                            t.st.orders_auto_synced = false;
                        }
                        if show_orders {
                            t.fail(format!("{fail}: {e}"), cx);
                        } else {
                            cx.notify();
                        }
                    }
                }
            },
        );
    }

    fn fail_device_link(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.clear_link_challenge();
        self.account_state = PkceDeviceLinkState::Disconnected;
        self.fail(msg, cx);
    }

    pub(crate) fn start_pkce_device_link(&mut self, cx: &mut Context<Self>) {
        let off = "Switch global Settings to Cloud allowed (with Offline Session off) to link an account.";
        if !self.require_account_ready(
            "Unlock Cloak before linking a Regents Account.",
            off,
            None,
            cx,
        ) {
            return;
        }
        self.st.account_poll_task = None;
        self.st.pending_device_link = None;
        self.st.error_notice = None;
        let (dir, plat, svc) = (
            self.service.data_dir(),
            self.service.platform_capabilities().os,
            self.service.clone(),
        );
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.account_slot,
            async move { start_device_link(&dir, plat, env!("CARGO_PKG_VERSION")).await },
            move |t, op_gen, res, cx| {
                if t.st.regents_via_tor || !t.session_allows_request(true) {
                    return cx.notify();
                }
                match res {
                    Ok(p) => {
                        t.pkce_qr_matrix = QrCard::encode(p.qr_url.as_bytes());
                        let code = p.short_code.clone();
                        t.account_state = PkceDeviceLinkState::Pending {
                            link_id: p.link_id.clone(),
                            short_code: code.clone(),
                            qr_url: p.qr_url.clone(),
                            expires_at_unix: p.expires_at_unix,
                            poll_interval_secs: p.poll_interval_seconds,
                        };
                        t.st.pending_device_link = Some(p);
                        t.start_pkce_poll_loop(op_gen, cx);
                        t.ok_note(
                            format!("Live PKCE device link ready (code {code}). Approve on regents.sh or Regents Mobile."),
                            cx,
                        );
                    }
                    Err(e) => {
                        t.fail_device_link(format!("Could not start Regents Account link: {e}"), cx)
                    }
                }
            },
        );
    }

    pub(super) fn start_pkce_poll_loop(&mut self, op_gen: u64, cx: &mut Context<Self>) {
        let Some(p) = (!self.st.regents_via_tor)
            .then(|| self.st.pending_device_link.clone())
            .flatten()
        else {
            return;
        };
        let (poll_s, dir) = (
            p.poll_interval_seconds.clamp(2, 15),
            self.service.data_dir(),
        );
        let (bridge, slot) = (
            self.service.runtime_bridge().clone(),
            self.st.account_slot.abort.clone(),
        );
        self.st.account_poll_task = Some(cx.spawn(async move |weak, cx| {
            let Ok(raw) = cx
                .background_executor()
                .spawn(async move { account_manager(&dir) })
                .await
            else {
                let _ = weak.update(cx, |t, cx| {
                    if t.st.account_slot.gen_id == op_gen {
                        t.fail_device_link(
                            "Could not initialize Regents Account client for polling.",
                            cx,
                        );
                    }
                });
                return;
            };
            let (mgr, mut errs) = (Arc::new(raw), 0u8);
            loop {
                smol::Timer::after(Duration::from_secs(poll_s)).await;
                let go = weak
                    .update(cx, |t, cx| {
                        if t.st.account_slot.gen_id != op_gen
                            || !t.st.is_visible
                            || t.st.regents_via_tor
                            || !t.session_allows_request(true)
                        {
                            return false;
                        }
                        if chrono::Utc::now().timestamp() >= p.expires_at_unix {
                            t.fail_device_link(
                                "PKCE device link expired — prepare a new link.",
                                cx,
                            );
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
                let (m, pc) = (Arc::clone(&mgr), p.clone());
                let join = bridge.spawn(async move { poll_device_link(&m, &pc).await });
                let ah = join.abort_handle();
                slot.arm(move || ah.abort());
                let res = join.await;
                slot.disarm();
                let Ok(res) = res else { break };
                let done = weak
                    .update(cx, |t, cx| {
                        if t.st.account_slot.gen_id != op_gen
                            || t.st.regents_via_tor
                            || !t.session_allows_request(true)
                        {
                            return true;
                        }
                        let err = match res {
                            Ok((DeviceLinkPollStatus::Pending { .. }, _)) => {
                                errs = 0;
                                return false;
                            }
                            Ok((DeviceLinkPollStatus::Approved { device_id, account }, exp)) => {
                                let lbl = format_account_label(&account);
                                let expires = exp.unwrap_or_else(|| {
                                    chrono::Utc::now().timestamp() + 30 * 86_400
                                });
                                t.clear_link_challenge();
                                t.account_state =
                                    connected_account(device_id, &account, lbl.clone(), expires);
                                t.st.account_loaded = true;
                                t.st.orders_auto_synced = true;
                                t.ok_note(format!("Connected Regents Account ({lbl})."), cx);
                                t.refresh_techtree_orders(cx);
                                return true;
                            }
                            Ok((DeviceLinkPollStatus::Denied, _)) => {
                                "Regents Account link request was denied.".into()
                            }
                            Ok((
                                DeviceLinkPollStatus::Expired | DeviceLinkPollStatus::Consumed,
                                _,
                            )) => "Regents Account link expired or was already used.".into(),
                            Err(e) => {
                                errs = errs.saturating_add(1);
                                if errs < 3 {
                                    t.fail(format!("Account poll retry ({errs}/3): {e}"), cx);
                                    return false;
                                }
                                format!("Account poll stopped after 3 errors: {e}")
                            }
                        };
                        t.fail_device_link(err, cx);
                        true
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    pub(crate) fn cancel_pkce_device_link(&mut self, cx: &mut Context<Self>) {
        self.st.account_slot.cancel();
        self.st.account_poll_task = None;
        self.clear_link_challenge();
        self.account_state = PkceDeviceLinkState::Disconnected;
        self.ok_note("Cancelled pending PKCE device link.", cx);
    }

    pub(crate) fn disconnect_regents_account(&mut self, cx: &mut Context<Self>) {
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        if snap.locked {
            return self.fail(
                "Unlock Cloak before disconnecting your Regents Account.",
                cx,
            );
        }
        self.st.orders_slot.cancel();
        self.st.orders_read_only = false;
        self.st.account_poll_task = None;
        self.clear_link_challenge();
        let (dir, svc) = (self.service.data_dir(), self.service.clone());
        let prof = if snap.offline_session_enforced || self.st.regents_via_tor {
            SecurityProfile::LocalOnly
        } else {
            snap.security_profile
        };
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.account_slot,
            async move { disconnect_account(&dir, prof).await },
            move |t, _, res, cx| match res {
                Ok(rev) => {
                    t.account_state = PkceDeviceLinkState::Disconnected;
                    t.st.orders_auto_synced = false;
                    if t.break_ui_mode(cx) == BreakUiMode::Normal {
                        t.techtree_orders.clear();
                    }
                    let msg = if rev {
                        "Disconnected Regents Account and revoked remote device token."
                    } else {
                        "Cleared local Regents Account session token."
                    };
                    t.ok_note(msg, cx);
                }
                Err(e) => t.fail(format!("Disconnect failed: {e}"), cx),
            },
        );
    }

    pub(crate) fn refresh_techtree_orders(&mut self, cx: &mut Context<Self>) {
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.ok_note(
                "Switch BreakUI back to Live to fetch real Techtree orders.",
                cx,
            );
        }
        if !self.require_account_ready(
            "Unlock Cloak before fetching Techtree orders.",
            "Techtree order sync requires Cloud allowed with Offline Session off.",
            Some("Connect a Regents Account above before syncing Techtree orders."),
            cx,
        ) {
            return;
        }
        let dir = self.service.data_dir();
        self.spawn_order_req(
            true,
            async move { fetch_techtree_orders(&dir).await },
            "Could not fetch Techtree orders",
            |t, orders, cx| {
                let n = Format::plural(orders.len(), "order", "orders");
                t.techtree_orders = orders;
                t.st.orders_auto_synced = true;
                t.ok_note(format!("Synced {n} from Regents Techtree."), cx);
            },
            cx,
        );
    }

    pub(crate) fn verify_and_download_techtree_order(
        &mut self,
        order_id: &str,
        cx: &mut Context<Self>,
    ) {
        let off = "Techtree package downloads are blocked under Local only, Anonymous cloud, or Offline Session.";
        if !self.require_account_ready(
            "Unlock Cloak before downloading Techtree packages.",
            off,
            Some("Connect a Regents Account before downloading packages."),
            cx,
        ) {
            return;
        }
        let Some(o) = self
            .techtree_orders
            .iter()
            .find(|o| o.id == order_id)
            .cloned()
        else {
            return;
        };
        let (oid, dir) = (o.id.clone(), self.service.data_dir());
        self.spawn_order_req(
            false,
            async move {
                download_techtree_order_package(
                    &dir,
                    &o.id,
                    o.package_sha256.as_deref(),
                    o.package_filename.as_deref(),
                )
                .await
            },
            "Techtree package download failed",
            move |t, dl, cx| {
                if let Some(it) = t.techtree_orders.iter_mut().find(|x| x.id == oid) {
                    it.verified_saved_path = Some(dl.saved_path.clone());
                    it.package_sha256 = Some(dl.sha256.clone());
                }
                if t.st.is_visible && Self::shows_orders_card(t.st.active_slug) {
                    let sz = Format::plural(dl.size_bytes, "byte", "bytes");
                    let sha = Format::end_truncate(&dl.sha256, 13);
                    t.ok_note(
                        format!(
                            "Downloaded & SHA-256 verified {} ({sz}, {sha}) -> {}",
                            dl.filename, dl.saved_path
                        ),
                        cx,
                    );
                } else {
                    cx.notify();
                }
            },
            cx,
        );
    }

    pub(crate) fn create_local_siwa_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self.fail("Unlock Cloak before creating a SIWA identity.", cx);
        }
        let clean = match validate_siwa_agent_name(&read_opt_input(&self.st.inputs.siwa_name, cx)) {
            Ok(name) => name,
            Err(msg) => return self.fail(msg, cx),
        };
        set_opt_input(&self.st.inputs.siwa_name, "", w, cx);
        self.run_siwa_req(
            AgentRequest::Create { input: clean },
            (SecurityProfile::LocalOnly, true, false),
            cx,
        );
    }

    pub(crate) fn pair_selected_siwa_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        if !request_allowed(&snap, true) {
            self.clear_secret_inputs(w, cx);
            return self.fail(
                if snap.locked {
                    "Unlock Cloak before pairing a SIWA identity."
                } else {
                    "Pairing requires Cloud allowed with Offline Session off."
                },
                cx,
            );
        }
        let code = read_opt_input(&self.st.inputs.siwa_code, cx)
            .trim()
            .to_owned();
        if code.is_empty() {
            return self.fail("Enter a one-time pairing code from Regents Web.", cx);
        }
        set_opt_input(&self.st.inputs.siwa_code, "", w, cx);
        self.run_selected_siwa(&snap, Some(code), cx);
    }

    pub(crate) fn check_selected_siwa_status(&mut self, cx: &mut Context<Self>) {
        if self.require_online_unlocked(
            "Unlock Cloak before checking remote SIWA status.",
            "Remote SIWA status check requires Cloud allowed with Offline Session off.",
            cx,
        ) && let Ok(snap) = self.service.snapshot()
        {
            self.run_selected_siwa(&snap, None, cx);
        }
    }

    fn run_selected_siwa(
        &mut self,
        snap: &ServiceSnapshot,
        code: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected_siwa_id.as_deref() else {
            return self.fail(
                if code.is_some() {
                    "Select a local SIWA identity first."
                } else {
                    "Select a SIWA identity first."
                },
                cx,
            );
        };
        let Ok(input) = uuid::Uuid::parse_str(id) else {
            return self.fail(
                "Selected SIWA identity is a preview item; select a persisted local identity.",
                cx,
            );
        };
        let req = code.map_or(AgentRequest::Status { input }, |code| AgentRequest::Pair {
            input,
            code,
        });
        self.run_siwa_req(
            req,
            (
                snap.security_profile,
                snap.offline_session_enforced,
                snap.tor_available,
            ),
            cx,
        );
    }

    fn run_siwa_req(
        &mut self,
        req: AgentRequest,
        (prof, off, tor): (SecurityProfile, bool, bool),
        cx: &mut Context<Self>,
    ) {
        let (dir, svc) = (self.service.data_dir(), self.service.clone());
        let (created, fail) = match &req {
            AgentRequest::Create { input } => {
                (Some(input.clone()), "Could not create SIWA identity")
            }
            AgentRequest::Pair { .. } => (None, "SIWA pairing failed"),
            AgentRequest::Status { .. } => (None, "SIWA status check failed"),
        };
        let (local, status) = (
            created.is_some(),
            matches!(req, AgentRequest::Status { .. }),
        );
        let via_tor = !local && self.st.regents_via_tor;
        let proxy = (!local)
            .then(|| discover_regents_tor_proxy(&dir, tor))
            .flatten();
        if via_tor && proxy.is_none() {
            let what = if status {
                "status check"
            } else {
                "SIWA pairing"
            };
            return self.fail(
                format!("Regents Tor routing is enabled, but Tor is stopped; {what} blocked."),
                cx,
            );
        }
        self.st.siwa_read_only = status;
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.siwa_slot,
            async move { run_siwa_agent(prof, off, via_tor, proxy.as_deref(), req, &dir).await },
            move |t, _, res, cx| {
                t.st.siwa_read_only = false;
                let ok = if local {
                    !t.session.read(cx).locked
                } else {
                    t.session_allows_request(true)
                };
                if !ok {
                    return cx.notify();
                }
                let on_siwa = t.st.is_visible
                    && (t.st.active_slug == RegentsSlug::Siwa || t.st.agents_modal_open);
                if status && !on_siwa {
                    return cx.notify();
                }
                let note_opt = match res {
                    Ok(n) => n,
                    Err(e) => {
                        if on_siwa {
                            return t.fail(format!("{fail}: {}", redact_diagnostic_text(&e)), cx);
                        }
                        return cx.notify();
                    }
                };
                t.siwa_agents = load_siwa(&t.service);
                let note = if let Some(nm) = created {
                    t.selected_siwa_id = t
                        .siwa_agents
                        .iter()
                        .rev()
                        .find(|a| a.name == nm)
                        .or_else(|| t.siwa_agents.first())
                        .map(|a| a.agent_id.clone());
                    format!("Created & persisted local SIWA identity '{nm}' in SecretStore.")
                } else {
                    t.sync_siwa_selection();
                    note_opt.unwrap_or_else(|| {
                        "Paired SIWA identity with Regents via RFC 9421 signed handshake (one-time code cleared).".into()
                    })
                };
                if on_siwa {
                    t.ok_note(note, cx);
                } else {
                    cx.notify();
                }
            },
        );
    }

    // -----------------------------------------------------------------------
    // Phone Companion async controller
    // -----------------------------------------------------------------------

    fn spawn_companion_op<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        online: bool,
        work: impl FnOnce(Arc<HandoffBridge>, u64) -> Result<T, String> + Send + 'static,
        on_done: impl FnOnce(&mut Self, u64, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.companion.gen_id = self.companion.gen_id.saturating_add(1);
        let op_gen = self.companion.gen_id;
        self.companion.dismiss_guardian();
        self.st.status_notice = None;
        self.companion.busy = Some(busy);
        self.companion.task_requires_online = online;
        self.companion.error = None;
        let bridge = Arc::clone(&self.companion.bridge);
        let ep = bridge.current_epoch();
        self.companion.task = Some(cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { work(bridge, ep) })
                .await;
            let _ = weak.update(cx, |t, cx| {
                if !t.session_allows_request(online) {
                    t.companion.teardown();
                    return cx.notify();
                }
                if t.companion.gen_id != op_gen {
                    return;
                }
                t.companion.busy = None;
                match out {
                    Ok(v) => on_done(t, op_gen, v, cx),
                    Err(e) => {
                        t.companion.error = Some(e);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn spawn_companion_status_cmd(
        &mut self,
        busy: &'static str,
        pre: Option<Value>,
        spawn: bool,
        policy_epoch: u64,
        ok_msg: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.spawn_companion_op(
            busy,
            true,
            move |b, ep| b.run_status_command(ep, pre, spawn, policy_epoch),
            move |t, op_gen, out, cx| {
                if out
                    .action
                    .as_ref()
                    .is_some_and(|cmd| cmd["command"] == "vault-guardian-set")
                    && !out.wire.has_guardian_bundle
                {
                    return t.fail("Couldn’t confirm the backup. Refresh to check.", cx);
                }
                if let Some(cmd) = out.action
                    && let Some(id) = cmd["id"].as_str()
                {
                    match cmd["command"].as_str() {
                        Some("revoke") if id != "pending" => {
                            t.companion.revoked.insert(id.to_owned());
                        }
                        Some("approve") => {
                            t.companion.revoked.remove(id);
                        }
                        Some("approval-cancel") => {
                            t.companion.cancelled.insert(id.to_owned());
                        }
                        _ => {}
                    }
                }
                t.companion.data.lan_origin = out.lan_origin;
                if out.fingerprint.is_some() {
                    t.companion.data.fingerprint = out.fingerprint;
                }
                let inviting = out.wire.inviting;
                t.companion.apply_wire(out.wire);
                if t.companion.data.pending_device.is_some() || !inviting {
                    t.companion.clear_invite();
                } else if t.companion.data.invite.is_some() {
                    t.start_companion_invite_ticker(op_gen, cx);
                }
                if t.companion.bridge.has_peer()
                    && (!t.companion.data.devices.is_empty()
                        || t.companion.data.paired_device.is_some())
                {
                    t.ensure_companion_callback_pump(cx);
                } else {
                    t.companion.callback_task = None;
                }
                t.ok_note(ok_msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn refresh_companion_status(
        &mut self,
        spawn_unpaired: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        if !request_allowed(&snap, true) {
            self.companion.teardown();
            self.companion.error = Some(
                if snap.locked {
                    "Unlock Cloak to inspect Phone Companion."
                } else {
                    "Phone Companion requires Cloud allowed with Offline Session off."
                }
                .into(),
            );
            return cx.notify();
        }
        self.companion.available = self.companion.bridge.available();
        if !self.companion.available {
            self.companion.teardown();
            self.companion.error = None;
            return cx.notify();
        }
        let spawn = spawn_unpaired || self.companion.bridge.has_persisted_pairing();
        self.spawn_companion_status_cmd(
            "Checking companion…",
            None,
            spawn,
            snap.policy_epoch,
            "Phone Companion status refreshed.",
            cx,
        );
    }

    pub(crate) fn start_companion_pairing_invite(&mut self, cx: &mut Context<Self>) {
        if !self.require_online_unlocked(
            "Unlock Cloak before creating a Phone Companion pairing QR.",
            "Switch global Settings to Cloud allowed (with Offline Session off) to pair a phone.",
            cx,
        ) {
            return;
        }
        self.companion.available = self.companion.bridge.available();
        if !self.companion.available {
            self.companion.error =
                Some("Bundled `cloak-handoff` sidecar is not installed in this build.".into());
            return cx.notify();
        }
        self.companion.clear_invite();
        self.companion.data.pending_device = None;
        self.companion.data.pending_request_id = None;
        let saved_ts = self.companion.data.tailscale_origin.clone();
        self.spawn_companion_op(
            "Starting cloak-handoff & generating 5m QR…",
            true,
            move |b, ep| {
                let (data, fp) = b.create_pairing_invite(ep, saved_ts)?;
                let qr = QrCard::encode(data.url.as_bytes())
                    .ok_or("Pairing URL from `cloak-handoff` exceeded scannable QR capacity.")?;
                Ok((
                    CompanionInvite {
                        data,
                        qr_matrix: Some(qr),
                    },
                    fp,
                ))
            },
            |t, op_gen, (inv, fp), cx| {
                t.companion.data.lan_origin = inv.data.lan_origin.clone();
                t.companion.data.fingerprint = Some(fp);
                t.companion.data.invite_deadline = Some(inv.data.expires_at_unix);
                t.companion.data.invite = Some(inv);
                t.start_companion_invite_ticker(op_gen, cx);
                cx.notify();
            },
            cx,
        );
    }

    pub(super) fn start_companion_invite_ticker(&mut self, op_gen: u64, cx: &mut Context<Self>) {
        let (bridge, ep) = (
            Arc::clone(&self.companion.bridge),
            self.companion.bridge.current_epoch(),
        );
        self.companion.poll_task = Some(cx.spawn(async move |weak, cx| {
            let mut ticks = 0u32;
            loop {
                smol::Timer::after(Duration::from_secs(1)).await;
                ticks = ticks.wrapping_add(1);
                let Ok(Some(epoch)) = weak.update(cx, |t, cx| {
                    if t.companion.gen_id != op_gen || !t.st.is_visible {
                        return None;
                    }
                    let inv = t.companion.data.invite.as_mut()?;
                    cx.notify();
                    if !inv.refresh_expiry(chrono::Utc::now().timestamp()) {
                        return None;
                    }
                    t.service
                        .snapshot()
                        .ok()
                        .filter(|s| request_allowed(s, true))
                        .map(|s| s.policy_epoch)
                }) else {
                    break;
                };
                if (ticks != 1 && !ticks.is_multiple_of(3)) || !bridge.has_peer() {
                    continue;
                }
                let pb = Arc::clone(&bridge);
                let polled = cx
                    .background_executor()
                    .spawn(async move {
                        let raw = pb.exchange_at_epoch(
                            ep,
                            &json!({ "command": "status", "policyEpoch": epoch }),
                            false,
                        )?;
                        serde_json::from_value::<HandoffWireStatus>(raw).map_err(|e| e.to_string())
                    })
                    .await;
                let stop = weak
                    .update(cx, |t, cx| {
                        if t.companion.gen_id != op_gen {
                            return true;
                        }
                        if !t.session_allows_request(true) {
                            t.companion.teardown();
                            cx.notify();
                            return true;
                        }
                        let Ok(wire) = polled else {
                            t.companion.error = polled.err();
                            cx.notify();
                            return true;
                        };
                        let inviting = wire.inviting;
                        t.companion.apply_wire(wire);
                        let pending = t.companion.data.pending_device.is_some();
                        if pending {
                            t.companion.data.invite = None;
                            t.ok_note(
                                "Phone pairing request received — approve or deny below.",
                                cx,
                            );
                        } else if !inviting && let Some(inv) = t.companion.data.invite.as_mut() {
                            inv.data.expires_at_unix = 0;
                            inv.qr_matrix = None;
                        }
                        cx.notify();
                        pending || !inviting
                    })
                    .unwrap_or(false);
                if stop {
                    break;
                }
            }
        }));
    }

    pub(super) fn ensure_companion_callback_pump(&mut self, cx: &mut Context<Self>) {
        if !self.companion.bridge.has_peer() {
            self.companion.callback_task = None;
            return;
        }
        // Refresh and Guardian operations advance gen_id. Only a bridge restart replaces this receiver.
        let ep = self.companion.bridge.current_epoch();
        if self
            .companion
            .callback_task
            .as_ref()
            .is_some_and(|(e, _)| *e == ep)
        {
            return;
        }
        let (bridge, svc) = (Arc::clone(&self.companion.bridge), self.service.clone());
        let task = cx.spawn(async move |weak, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(1500)).await;
                let keep = weak
                    .update(cx, |t, _| {
                        let ok = t.st.is_visible
                            && t.companion.bridge.current_epoch() == ep
                            && t.companion.bridge.has_peer()
                            && (!t.companion.data.devices.is_empty()
                                || t.companion.data.paired_device.is_some())
                            && t.session_allows_request(true);
                        if !ok {
                            t.companion.callback_task.take_if(|(epoch, _)| *epoch == ep);
                        }
                        ok
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                let (pb, s) = (Arc::clone(&bridge), svc.clone());
                if cx
                    .background_executor()
                    .spawn(async move { drain_companion_callbacks(&pb, ep, &s) })
                    .await
                    > 0
                {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            }
        });
        self.companion.callback_task = Some((ep, task));
    }

    pub(crate) fn cancel_companion_invite(&mut self, cx: &mut Context<Self>) {
        if !self.session_allows_request(false) {
            return self.fail("Unlock Cloak before cancelling a pairing QR.", cx);
        }
        self.companion.clear_invite();
        self.companion.error = None;
        if !self.companion.bridge.has_peer() {
            self.companion.gen_id = self.companion.gen_id.saturating_add(1);
            self.companion.bridge.shutdown_async();
            return self.ok_note("Cancelled pairing QR.", cx);
        }
        self.spawn_companion_op(
            "Cancelling invite…",
            false,
            |b, ep| {
                b.exchange_at_epoch(ep, &json!({ "command": "revoke", "id": "pending" }), false)
            },
            |t, _, _, cx| t.ok_note("Cancelled active Phone Companion pairing QR.", cx),
            cx,
        );
    }

    pub(crate) fn copy_companion_invite_url(&mut self, cx: &mut Context<Self>) {
        if !self.session_allows_request(false) {
            return;
        }
        if let Some(inv) = &self.companion.data.invite {
            if chrono::Utc::now().timestamp() >= inv.data.expires_at_unix {
                return self.fail(
                    "Pairing QR expired — click Regenerate for a fresh link.",
                    cx,
                );
            }
            cx.write_to_clipboard(ClipboardItem::new_string(inv.data.url.clone()));
            self.ok_note("Copied Phone Companion pairing link to clipboard.", cx);
        }
    }

    pub(crate) fn resolve_pending_companion_device(
        &mut self,
        approve: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.require_online_unlocked(
            "Unlock Cloak before approving or denying a phone pairing request.",
            "Switch global Settings to Cloud allowed (with Offline Session off) to manage pairings.",
            cx,
        ) {
            return;
        }
        let Some(req_id) = self.companion.data.pending_request_id.clone() else {
            return self.fail("No pending pairing request to resolve.", cx);
        };
        let ep = self.session.read(cx).policy_epoch;
        let (busy, cmd, msg) = if approve {
            (
                "Approving device…",
                json!({ "command": "approve", "id": req_id }),
                "Phone paired and saved in encrypted companion store.",
            )
        } else {
            (
                "Denying request…",
                json!({ "command": "revoke", "id": "pending" }),
                "Pending pairing request denied.",
            )
        };
        self.spawn_companion_status_cmd(busy, Some(cmd), true, ep, msg, cx);
    }

    fn companion_online_epoch(&mut self, msg: &str, cx: &mut Context<Self>) -> Option<u64> {
        let snap = self.live_snapshot(cx)?;
        if !request_allowed(&snap, true) {
            self.fail(msg, cx);
            return None;
        }
        Some(snap.policy_epoch)
    }

    fn dismiss_companion_item(&mut self, id: &str, approval: bool, cx: &mut Context<Self>) {
        let Some(ep) =
            self.companion_online_epoch("Unlock Cloak and reconnect Phone Companion.", cx)
        else {
            return;
        };
        let (cmd, msg) = if approval {
            ("approval-cancel", "Cancelled the phone approval request.")
        } else {
            ("ack", "Dismissed the received chat.")
        };
        self.spawn_companion_status_cmd(
            "Updating Phone Companion…",
            Some(json!({ "command": cmd, "id": id })),
            true,
            ep,
            msg,
            cx,
        );
    }

    fn clear_guardian_copy(&mut self, cx: &mut Context<Self>) {
        if self.companion.data.guardian != GuardianStatus::ConfirmClear
            || self.companion.busy.is_some()
        {
            return;
        }
        self.companion.data.guardian = GuardianStatus::Unknown;
        let Some(epoch) =
            self.companion_online_epoch("Unlock Cloak and reconnect Phone Companion.", cx)
        else {
            return cx.notify();
        };
        self.spawn_companion_op(
            "Clearing the staged Guardian backup…",
            true,
            move |b, ep| b.clear_guardian_copy(ep, epoch),
            |t, op_gen, (), cx| {
                t.companion.data.guardian = GuardianStatus::Empty;
                if t.companion.data.invite.is_some() {
                    t.start_companion_invite_ticker(op_gen, cx);
                }
                t.ok_note("Cleared the staged Guardian backup.", cx);
            },
            cx,
        );
    }

    pub(crate) fn unpair_companion_device(
        &mut self,
        device_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        if snap.locked || self.session.read(cx).locked {
            return self.fail("Unlock Cloak before unpairing a phone.", cx);
        }
        if !regents_online_allowed(snap.security_profile, snap.offline_session_enforced)
            || !self.companion.available
        {
            if device_id.is_some() {
                return self.fail(
                    "Reconnect Phone Companion to unpair one phone, or use Unpair All on this computer.",
                    cx,
                );
            }
            self.companion.teardown();
            self.st.status_notice = None;
            self.st.error_notice = None;
            let svc = self.service.clone();
            return self.spawn_companion_op(
                "Removing local phone pairings…",
                false,
                move |b, ep| {
                    let ok = svc.snapshot().is_ok_and(|n| {
                        !n.locked && n.service_generation == snap.service_generation
                    });
                    ensure!(
                        ok && b.current_epoch() == ep,
                        "Phone Companion session changed. Unlock Cloak and try again."
                    );
                    b.clear_persisted_pairing_offline_checked()
                },
                |t, _, (), cx| t.ok_note("Removed all phone pairings from this computer.", cx),
                cx,
            );
        }
        self.companion.clear_invite();
        let cmd = device_id.map_or_else(
            || json!({ "command": "revoke" }),
            |id| json!({ "command": "revoke", "id": id }),
        );
        self.spawn_companion_status_cmd(
            "Unpairing device…",
            Some(cmd),
            true,
            snap.policy_epoch,
            "Unpaired Phone Companion device.",
            cx,
        );
    }

    // -----------------------------------------------------------------------
    // UI: Regents Account, Phone Companion, Regents Agents (SIWA) modal
    // -----------------------------------------------------------------------

    fn copy_qr_row(
        qr: (impl Into<ElementId>, Option<Arc<QrMatrix>>, f32),
        title: &'static str,
        url: &str,
        (id, label, notice): (impl Into<ElementId>, &'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = CopySecretButton::view_plain(
            id,
            label,
            url.to_owned(),
            false,
            move |t, cx| {
                t.st.status_notice = Some(notice.into());
                cx.notify();
            },
            cx,
        );
        qr_detail_row(qr, title, None, Some(url), copy, cx).into_any_element()
    }

    pub(crate) fn render_regents_account_card(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let allowed = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let now = chrono::Utc::now().timestamp();
        let conn = matches!(self.account_state, PkceDeviceLinkState::Connected { .. });
        let net_blk = !allowed || sess.locked || self.st.regents_via_tor;
        let ord_dis = net_blk || self.st.orders_slot.busy;
        let sync_btn = |id: &'static str, lbl: &'static str, cx: &mut Context<Self>| {
            Btn::view(
                id,
                if self.st.orders_slot.busy {
                    "Syncing…"
                } else {
                    lbl
                },
                Btn::Ghost,
                ord_dis || !conn,
                Self::refresh_techtree_orders,
                cx,
            )
        };
        let mut page = FormPageBuilder::new("regents-account-card")
            .gap(8.)
            .when(!allowed, |b| {
                b.banner(
                    NoticeTone::SecurityOrange,
                    "Regents Account network sync paused by global privacy mode",
                    Some(
                        "Switch global Settings to Cloud allowed (with Offline Session off) \
                         to link an account or download Techtree packages."
                            .into(),
                    ),
                    cx,
                )
            })
            .section_sub(
                "regents-acct-group",
                "Regents Account & Techtree Deliveries",
                "OAuth PKCE device link across web and Regents Mobile. Local AI, Library, \
                 Anonymous Cloud, and local wallets need no account.",
                cx,
            )
            .view_switch(
                "Route Regents lookups & SIWA over Tor",
                "Optional Tor circuit for regents.sh public reads & SIWA RFC 9421 checks. While \
                 on, direct-HTTPS Regents Account / Techtree order sync is blocked (zero clearnet bypass).",
                ("regents-tor-switch", self.st.regents_via_tor, sess.locked),
                |t, on, cx| {
                    if !t.service.snapshot().is_ok_and(|s| !s.locked) {
                        return;
                    }
                    t.st.regents_via_tor = on;
                    t.invalidate_in_flight();
                    t.st.siwa_slot.cancel();
                    if on {
                        t.cancel_account_and_order_ops_for_tor();
                    }
                    cx.notify();
                },
                cx,
            );
        page = match &self.account_state {
            PkceDeviceLinkState::Disconnected => page.view_action(
                "Link Regents Account",
                "Not connected · Single-use RFC 7636 PKCE S256 + Ed25519 device link",
                (
                    "regents-start-pkce",
                    if self.st.account_slot.busy {
                        "Starting Link…"
                    } else {
                        "Connect Regents Account…"
                    },
                    Btn::Primary,
                    net_blk || self.st.account_slot.busy,
                ),
                Self::start_pkce_device_link,
                cx,
            ),
            PkceDeviceLinkState::Pending {
                link_id,
                short_code,
                qr_url,
                expires_at_unix,
                poll_interval_secs,
            } => {
                let rem = expires_at_unix - now;
                let sub = if rem > 0 {
                    format!(
                        "Code {short_code} · Link {} · Expires in {} · Polling every {poll_interval_secs}s",
                        Format::middle_truncate(link_id, 18),
                        format_countdown_secs(rem)
                    )
                } else {
                    "PKCE challenge expired — cancel and start a fresh link.".into()
                };
                let (rid, rurl) = (link_id.clone(), qr_url.clone());
                let open = Btn::view(
                    "regents-open-pkce-url",
                    "Open in Browser",
                    Btn::Primary,
                    net_blk || self.st.account_slot.busy || rem <= 0,
                    move |t, cx| {
                        if let PkceDeviceLinkState::Pending {
                            link_id,
                            qr_url,
                            expires_at_unix,
                            ..
                        } = &t.account_state
                            && link_id == &rid
                            && qr_url == &rurl
                            && chrono::Utc::now().timestamp() < *expires_at_unix
                            && !t.st.account_slot.busy
                            && !t.st.regents_via_tor
                            && super::browser_session_allowed(&t.service)
                        {
                            cx.open_url(qr_url);
                        }
                        cx.notify();
                    },
                    cx,
                );
                let cancel = Btn::v_ghost(
                    "regents-cancel-pkce",
                    "Cancel",
                    Self::cancel_pkce_device_link,
                    cx,
                );
                let p = page.sub(
                    format!("Approve Regents Link ({short_code})"),
                    sub,
                    Btn::pair(open, cancel),
                    cx,
                );
                if rem > 0 {
                    p.row(Self::copy_qr_row(
                        ("regents-pkce-qr-card", self.pkce_qr_matrix.clone(), 148.0),
                        "Scan with Regents Mobile or open in browser",
                        qr_url,
                        (
                            "regents-copy-pkce-url",
                            "Copy Link",
                            "Copied PKCE device link to clipboard.",
                        ),
                        cx,
                    ))
                } else {
                    p
                }
            }
            PkceDeviceLinkState::Connected {
                device_id,
                account_label,
                linked_wallet_count,
                linked_device_count,
                ..
            } => {
                let sub = format!(
                    "Device {} · {} · {} (read-only)",
                    Format::middle_truncate(device_id, 18),
                    Format::plural(*linked_device_count, "device", "devices"),
                    Format::plural(*linked_wallet_count, "linked wallet", "linked wallets")
                );
                let disc = Btn::view(
                    "regents-disconnect-acct",
                    if self.st.account_slot.busy {
                        "Disconnecting…"
                    } else {
                        "Disconnect"
                    },
                    Btn::Danger,
                    sess.locked || self.st.account_slot.busy,
                    Self::disconnect_regents_account,
                    cx,
                );
                page.sub(
                    format!("Connected: {account_label}"),
                    sub,
                    Btn::pair(
                        sync_btn("regents-refresh-orders-acct", "Refresh Orders", cx),
                        disc,
                    ),
                    cx,
                )
            }
        };
        page = page.bare_section("regents-techtree-orders", cx).sub(
            "Techtree Skill & Environment Uplift Orders",
            "Live authenticated orders from regents.sh with verified SHA-256 .tar.gz downloads.",
            Btn::pair(
                UiSurface::quiet(
                    Format::plural(self.techtree_orders.len(), "order", "orders"),
                    cx,
                ),
                sync_btn("regents-refresh-orders", "Sync Live Orders", cx),
            ),
            cx,
        );
        for o in &self.techtree_orders {
            let mut sub = format!("{} · {}", o.payment_rail, o.verdict);
            if let (Some(p), Some(s)) = (&o.verified_saved_path, &o.package_sha256) {
                sub.push_str(&format!(
                    " · Verified {s:.10}… -> {}",
                    Format::middle_truncate(p, 34)
                ));
            }
            let right = if o.package_ready {
                let oid = o.id.clone();
                Btn::v_primary(
                    format!("tt-download-{oid}"),
                    if self.st.orders_slot.busy {
                        "Downloading…"
                    } else {
                        "Download & Verify"
                    },
                    ord_dis,
                    move |t, cx| t.verify_and_download_techtree_order(&oid, cx),
                    cx,
                )
                .into_any_element()
            } else {
                UiSurface::quiet(o.verdict.clone(), cx).into_any_element()
            };
            page = page.sub(o.title.clone(), sub, right, cx);
        }
        page.finish(cx)
    }

    fn build_companion_status_rows(
        &self,
        sess: &AppSession,
        online: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (comp, data, has_bin) = (
            &self.companion,
            &self.companion.data,
            self.companion.available,
        );
        let local_only = !online || !has_bin;
        let persisted = if local_only {
            comp.bridge.has_local_pairing_files()
        } else {
            !comp.bridge.has_peer() && comp.bridge.has_persisted_pairing()
        };
        let (unpair_dis, can_pair) = (
            sess.locked || comp.busy.is_some(),
            !local_only && !(sess.locked || comp.busy.is_some()),
        );
        let invite = data
            .invite
            .as_ref()
            .map(|i| (i, i.data.expires_at_unix - now));
        let inv_btn = |id, lbl, k, cx: &mut Context<Self>| {
            Btn::view(
                id,
                lbl,
                k,
                !can_pair,
                Self::start_companion_pairing_invite,
                cx,
            )
        };
        let title = match (comp.busy, &data.pending_device, &data.paired_device) {
            (Some(b), ..) => b.to_owned(),
            _ if sess.locked => "Phone pairing locked".into(),
            _ if !has_bin => "Phone Companion unavailable".into(),
            _ if !online => "Phone pairing paused".into(),
            (_, Some(p), _) => format!("Pairing request waiting: {p}"),
            _ if !data.devices.is_empty() => format!(
                "Paired ({})",
                Format::plural(data.devices.len(), "device", "devices")
            ),
            (_, _, Some(d)) => format!("Paired: {d}"),
            _ if invite.is_some_and(|(_, r)| r > 0) => {
                "Waiting for your phone to scan the QR code".into()
            }
            _ if persisted => "Pairing saved · Refresh to reconnect".into(),
            _ => "Pair a phone".into(),
        };
        let sub = if sess.locked {
            "Unlock Cloak to pair a device.".into()
        } else if !has_bin {
            "Install a signed copy of Cloak that includes Phone Companion.".into()
        } else if sess.offline_session_enforced {
            "Offline Session is on.".into()
        } else if !online {
            "Pairing requires Normal Web.".into()
        } else if let Some(fp) = data.fingerprint.as_deref() {
            let lan = data.lan_origin.as_deref().unwrap_or("unavailable");
            let fallback = data.tailscale_origin.as_deref().unwrap_or("none");
            format!("Fingerprint {fp} · LAN {lan} · Failover {fallback}")
        } else {
            "Scan the QR code in Regents Mobile. It expires in five minutes.".into()
        };
        let acts = if !online && !sess.locked && has_bin {
            let slug = if sess.offline_session_enforced {
                "offline"
            } else {
                "connections"
            };
            Btn::act(
                "phone-connection-settings",
                "Settings",
                Btn::Ghost,
                cx.listener(move |t, _, w, cx| t.shell.open_settings_slug(slug, w, cx)),
            )
            .into_any_element()
        } else {
            Btn::pair(
                Btn::view(
                    "phone-refresh-status",
                    "Refresh",
                    Btn::Ghost,
                    !can_pair,
                    |t, cx| t.refresh_companion_status(false, cx),
                    cx,
                ),
                inv_btn(
                    "phone-create-qr",
                    if invite.is_some() {
                        "Regenerate QR"
                    } else {
                        "Show QR"
                    },
                    Btn::Primary,
                    cx,
                ),
            )
            .gap_1()
            .into_any_element()
        };
        let mut rows = vec![
            labeled(
                Row::custom(title.clone(), Some(sub.clone().into()), acts, cx),
                "phone-status",
                Role::Status,
                title,
            )
            .aria_description(sub)
            .into_any_element(),
        ];
        if let Some(err) = &comp.error {
            let b = PostureBanner::new(NoticeTone::ErrorRed, "Phone Companion Error")
                .body(err.clone())
                .render(cx);
            rows.push(labeled(b, "phone-error", Role::Status, err.clone()).into_any_element());
        }
        if let Some((inv, rem)) = invite {
            let exp = rem <= 0;
            let regen = inv_btn(
                if exp {
                    "phone-regen-expired-qr"
                } else {
                    "phone-regen-qr"
                },
                "Regenerate",
                if exp { Btn::Primary } else { Btn::Ghost },
                cx,
            );
            let cancel = Btn::v_ghost(
                "phone-clear-qr",
                "Cancel",
                Self::cancel_companion_invite,
                cx,
            );
            if exp {
                rows.push(Row::sub(
                    "Pairing QR Expired",
                    "This 5-minute pairing invitation expired. Generate a fresh QR to pair your phone.",
                    Btn::pair(regen, cancel),
                    cx,
                ));
            } else {
                let pin = inv
                    .data
                    .spki_pin
                    .as_deref()
                    .map(|p| format!(" · TLS pin {p:.12}…"))
                    .unwrap_or_default();
                let addr = inv
                    .data
                    .lan_origin
                    .as_deref()
                    .or(inv.data.tailscale_origin.as_deref())
                    .unwrap_or("LAN");
                let copy = CopySecretButton::ephemeral(
                    "phone-copy-qr-link",
                    "Copy Pairing Link",
                    false,
                    !can_pair,
                    cx.listener(|t, _, _, cx| t.copy_companion_invite_url(cx)),
                );
                let head = format!("Pairing QR · Expires in {}", format_countdown_secs(rem));
                let panel = qr_detail_row(
                    ("phone-companion-qr-canvas", inv.qr_matrix.clone(), 196.0),
                    head.clone(),
                    Some(format!("{addr}{pin} · Single-use invitation").into()),
                    Some(&inv.data.url),
                    Btn::pair(copy, regen).gap_1().child(cancel),
                    cx,
                );
                rows.push(
                    labeled(panel, "phone-companion-qr-panel", Role::Group, head)
                        .py_2p5()
                        .into_any_element(),
                );
            }
        }
        if let Some(pending) = &data.pending_device {
            let req = data.pending_request_id.as_deref();
            let dis = !can_pair || req.is_none();
            let pair_acts = Btn::pair(
                Btn::view(
                    "phone-approve-pending",
                    "Allow",
                    Btn::Primary,
                    dis,
                    |t, cx| t.resolve_pending_companion_device(true, cx),
                    cx,
                ),
                Btn::view(
                    "phone-deny-pending",
                    "Deny",
                    Btn::Ghost,
                    dis,
                    |t, cx| t.resolve_pending_companion_device(false, cx),
                    cx,
                ),
            );
            rows.push(Row::sub(
                format!("Pending Phone Request: {pending}"),
                format!(
                    "Request ID {} · Verify device name matches your phone before allowing.",
                    Format::middle_truncate(req.unwrap_or("pending"), 18)
                ),
                pair_acts,
                cx,
            ));
        }
        for (items, appr) in [(&data.approvals, true), (&data.inbox, false)] {
            let (pfx, lbl, det) = if appr {
                (
                    "phone-cancel",
                    "Cancel Request",
                    "Waiting for phone approval",
                )
            } else {
                ("phone-dismiss", "Dismiss", "Received from phone")
            };
            for it in items {
                let id = it.id.clone();
                let act = Btn::view(
                    format!("{pfx}-{id}"),
                    lbl,
                    Btn::Ghost,
                    !can_pair,
                    move |t, cx| t.dismiss_companion_item(&id, appr, cx),
                    cx,
                )
                .accessibility_label(format!("{lbl} · {}", it.title));
                rows.push(Row::sub(it.title.clone(), det, act, cx));
            }
        }
        for dev in &data.devices {
            let did = dev.id.clone();
            let caps = if dev.capabilities.is_empty() {
                "standard".into()
            } else {
                Format::end_truncate(&dev.capabilities.join(", "), 44)
            };
            let kind = if dev.device_kind.is_empty() {
                "phone"
            } else {
                &dev.device_kind
            };
            let det = format!(
                "ID {} · {caps} · key={}",
                Format::middle_truncate(&dev.id, 16),
                if dev.has_public_key {
                    "pinned"
                } else {
                    "token"
                }
            );
            rows.push(Row::view_action(
                format!("{} ({kind})", dev.name),
                det,
                (
                    format!("phone-unpair-{did:.8}"),
                    "Unpair",
                    Btn::Danger,
                    !can_pair,
                ),
                move |t, cx| t.unpair_companion_device(Some(did.clone()), cx),
                cx,
            ));
        }
        if (data.devices.is_empty() && (data.paired_device.is_some() || persisted))
            || (!data.devices.is_empty() && local_only)
        {
            let scope = if local_only {
                "Remove all phone pairings and connection settings from this computer. Reconnect to unpair one phone."
            } else {
                "Disconnect all paired phones."
            };
            let btn = Btn::view(
                "phone-unpair-all",
                "Unpair all phones",
                Btn::Danger,
                unpair_dis,
                |t, cx| t.unpair_companion_device(None, cx),
                cx,
            )
            .tooltip(scope);
            rows.push(Row::sub("Unpair All", scope, btn, cx));
        }
        rows.push(self.guardian_row(data.guardian, can_pair, sess, cx));
        let (hosts, summary) = match &self.mesh_peers {
            _ if sess.locked => (&[][..], "Unlock Cloak to see paired hosts.".to_owned()),
            None => (&[][..], "Checking paired hosts…".to_owned()),
            Some(Err(())) => (&[][..], "Couldn’t read paired hosts.".to_owned()),
            Some(Ok(hosts)) if hosts.is_empty() => (&[][..], "No paired GPU hosts".to_owned()),
            Some(Ok(hosts)) => (
                hosts.as_slice(),
                Format::plural(hosts.len(), "paired host", "paired hosts"),
            ),
        };
        rows.push(Row::view_action(
            "Cloak Mesh",
            summary,
            (
                "mesh-refresh",
                "Refresh",
                Btn::Ghost,
                sess.locked
                    || self.st.mesh_slot.busy
                    || self.break_ui_mode(cx) != BreakUiMode::Normal,
            ),
            Self::refresh_mesh_peers,
            cx,
        ));
        for p in hosts {
            let status = if !p.enabled {
                "Disabled"
            } else if !online {
                "Paused"
            } else {
                "Paired"
            };
            let spki = Format::end_truncate(&p.spki_sha256_pin, 13);
            let ed = Format::end_truncate(&p.ed25519_pubkey_hex, 13);
            rows.push(Row::kv_sub(
                Format::end_truncate(&p.name, 44),
                format!(
                    "{} · TLS {spki} · Ed25519 {ed}",
                    Format::end_truncate(&p.base_url, 52)
                ),
                status,
                cx,
            ));
        }
        rows
    }

    fn guardian_row(
        &self,
        g: GuardianStatus,
        can_pair: bool,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(feature = "pack-private-crypto")]
        let editable = can_pair && self.guardian_available(cx);
        #[cfg(feature = "pack-private-crypto")]
        if editable
            && sess.private_unlocked
            && let Some(editor) = self.guardian_editor(cx)
        {
            return editor;
        }
        let txt = match g {
            GuardianStatus::Unknown if sess.locked => "Unlock Cloak to check backups.",
            GuardianStatus::Unknown if !self.companion.available => {
                "Phone Companion is unavailable."
            }
            GuardianStatus::Unknown if !can_pair => "Backups paused.",
            GuardianStatus::Unknown if !cfg!(feature = "pack-private-crypto") => {
                "Backups require the Private pack."
            }
            GuardianStatus::Unknown => "Check this computer for an encrypted backup.",
            GuardianStatus::Empty if !cfg!(feature = "pack-private-crypto") => {
                "Backups require the Private pack."
            }
            GuardianStatus::Empty if !sess.private_unlocked => "Unlock Money to back up wallets.",
            GuardianStatus::Empty => "No backup staged on this computer.",
            GuardianStatus::Staged => "Encrypted backup staged on this computer.",
            GuardianStatus::ConfirmClear => {
                "Clear the staged backup from Phone Companion? Your local vault and pairings stay intact."
            }
        };
        let acts = if g == GuardianStatus::ConfirmClear {
            Btn::pair(
                Btn::view(
                    "phone-guardian-clear-confirm",
                    "Clear Staged Backup",
                    Btn::Danger,
                    !can_pair,
                    Self::clear_guardian_copy,
                    cx,
                ),
                Btn::v_ghost(
                    "phone-guardian-clear-cancel",
                    "Cancel",
                    |t, cx| {
                        t.companion.dismiss_guardian();
                        cx.notify();
                    },
                    cx,
                ),
            )
        } else {
            let actions = UiSurface::row_wrap();
            #[cfg(feature = "pack-private-crypto")]
            let actions = actions.when(editable, |r| {
                r.child(self.guardian_actions(sess.private_unlocked, cx))
            });
            actions.when(g == GuardianStatus::Staged, |r| {
                r.child(Btn::view(
                    "phone-guardian-clear",
                    "Clear Staged Backup…",
                    Btn::Ghost,
                    !can_pair,
                    |t, cx| {
                        if t.companion.data.guardian == GuardianStatus::Staged {
                            t.companion.data.guardian = GuardianStatus::ConfirmClear;
                            cx.notify();
                        }
                    },
                    cx,
                ))
            })
        };
        labeled(
            Row::custom("Guardian Vault", Some(txt.into()), acts, cx),
            "phone-guardian-status",
            Role::Status,
            "Guardian Vault",
        )
        .aria_description(txt)
        .into_any_element()
    }

    pub(crate) fn render_phone_companion_card(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let rows =
            self.build_companion_status_rows(sess, online, chrono::Utc::now().timestamp(), cx);
        let az = self.service.aztec_companion_summary();
        let status_part = if az.status == "pack_pending" {
            "Pack not installed".to_owned()
        } else {
            Format::plural(
                az.pending_handoff_count,
                "active handoff",
                "active handoffs",
            )
        };
        let az_sub = format!(
            "Aztec {} · Tor {} · {status_part}",
            az.network.trim_start_matches("aztec-"),
            az.tor_posture,
        );
        let action_label = if az.status == "pack_pending" {
            "Set Up Aztec"
        } else {
            "Open Aztec"
        };
        let open_az = Btn::act(
            "regents-open-aztec-zktls",
            action_label,
            Btn::Ghost,
            cx.listener(|t, _, w, cx| {
                let dest = CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Aztec,
                };
                t.shell
                    .navigate_with_return("Mobile", t.current_nav_destination(), dest, w, cx);
            }),
        )
        .accessibility_label("Open Aztec Revolut handoff in Money");
        FormPageBuilder::new("regents-phone-companion-card")
            .gap(8.)
            .section_sub(
                "phone-companion-status-group",
                "Phone Companion",
                "iPhone and Android",
                cx,
            )
            .rows(rows)
            .bare_section("aztec-zktls-queue-group", cx)
            .sub("Revolut handoff", az_sub, open_az, cx)
            .finish(cx)
    }

    pub(crate) fn render_agents_modal(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let has_code = self
            .st
            .inputs
            .siwa_code
            .as_ref()
            .is_some_and(|i| !i.read(cx).value().trim().is_empty());
        let sel = self
            .selected_siwa_id
            .as_deref()
            .and_then(|id| self.siwa_agents.iter().find(|a| a.agent_id == id));
        let busy = self.st.siwa_slot.busy;
        let links = [
            (
                "agents-open-incognito",
                "Open Cloak Incognito",
                CloakSphere::Apps,
            ),
            (
                "agents-open-private-funds",
                "Open Money",
                CloakSphere::PrivateFunds,
            ),
        ];
        let chips: AnyElement = if self.siwa_agents.is_empty() {
            UiSurface::quiet("No local SIWA identities found in this profile yet.", cx)
                .into_any_element()
        } else {
            UiSurface::row_wrap()
                .w_full()
                .children(self.siwa_agents.iter().map(|a| {
                    let aid = a.agent_id.clone();
                    let mut lbl = Format::end_truncate(&a.name, 32);
                    if a.paired {
                        lbl.push_str(" · Paired");
                    }
                    Btn::v_choice(
                        format!("siwa-select-{aid}"),
                        lbl,
                        self.selected_siwa_id.as_ref() == Some(&aid),
                        move |t, cx| {
                            t.selected_siwa_id = Some(aid.clone());
                            cx.notify();
                        },
                        cx,
                    )
                }))
                .into_any_element()
        };
        ConfirmSheet::modal(
            "regents-agents-modal",
            "Regents Agents (SIWA)",
            Some("Create local identities offline or pair with your Regents account.".into()),
            "agents-modal-done",
            cx.listener(|t, _, w, cx| {
                t.close_agents_modal(w, cx);
                cx.notify();
            }),
            cx,
        )
        .border_color(NoticeTone::InfoBlue.subtle_border(cx))
        .child(chips)
        .when_some(sel, |el, a| {
            let head = format!(
                "{} · {} · {}",
                a.name,
                a.status,
                if a.paired {
                    "Pairing recorded"
                } else {
                    "On this device"
                }
            );
            let sub = format!(
                "{} · {}",
                Format::middle_truncate(&a.address, 18),
                a.active_grants_summary
            );
            el.child(
                UiSurface::outlined_card("siwa-selected-agent-panel", cx)
                    .p_2p5()
                    .gap_1()
                    .child(UiSurface::heading_xs(head))
                    .child(UiSurface::quiet(sub, cx))
                    .child(Btn::view(
                        "siwa-check-status-btn",
                        if busy {
                            "Checking…"
                        } else {
                            "Check Remote SIWA Status"
                        },
                        Btn::Ghost,
                        !online || sess.locked || busy,
                        Self::check_selected_siwa_status,
                        cx,
                    )),
            )
        })
        .child(UiSurface::input_bar(
            "siwa-agent-name-input",
            self.st.inputs.siwa_name.as_ref(),
            Btn::of(
                "siwa-create-agent-btn",
                if busy {
                    "Working…"
                } else {
                    "Create Local Agent"
                },
                Btn::Ghost,
                sess.locked || busy,
                cx.listener(|t, _, w, cx| t.create_local_siwa_agent(w, cx)),
            ),
        ))
        .child(UiSurface::input_bar(
            "siwa-pair-code-input",
            self.st.inputs.siwa_code.as_ref(),
            Btn::of(
                "siwa-pair-agent-btn",
                if busy { "Pairing…" } else { "Pair Agent" },
                Btn::Primary,
                !online || sess.locked || !has_code || sel.is_none() || busy,
                cx.listener(|t, _, w, cx| t.pair_selected_siwa_agent(w, cx)),
            ),
        ))
        .child(UiSurface::row_wrap().children(links.map(|(id, lbl, sp)| {
            Btn::act(
                id,
                lbl,
                Btn::Ghost,
                cx.listener(move |t, _, w, cx| {
                    t.close_agents_modal(w, cx);
                    t.open_sphere(sp, w, cx);
                }),
            )
        })))
    }
}
