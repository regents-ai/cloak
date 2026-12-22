//! Regents Account (OAuth PKCE + Techtree deliveries), Regents Agents (SIWA),
//! and Phone Companion (`cloak-handoff` UI + async controllers).

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::regents_account::{DeviceLinkPollStatus, RegentsAccountManager};
use cloak_core::regents_work::{self, AgentRequest};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{SecretStore, read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_desktop_service::discover_managed_tor_endpoint_in as discover_regents_tor_proxy;
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, CopySecretButton, FormPageBuilder, Format, NoticeTone,
    PostureBanner, QrCard, QrMatrix, Row, UiSurface,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::spheres::shared_integration::{
    ensure, format_countdown_secs, qr_detail_row, read_opt_input, redacted_error, set_opt_input,
    spawn_slot_tokio,
};
use crate::state::{AppSession, CloakSphere};

use super::handoff_bridge::{
    CompanionInvite, CompanionStatusOutcome, GuardianStatus, HandoffBridge, HandoffWireStatus,
};
use super::schema::{
    CLOAK_HANDOFF_BONJOUR_SERVICE, CLOAK_HANDOFF_CAPABILITIES, CLOAK_HANDOFF_DEFAULT_PORT,
    PkceDeviceLinkState, SiwaAgentIdentity, connected_account, format_account_label,
    map_siwa_records, map_techtree_order, nonblank, regents_online_allowed,
};
use super::state::{RegentsWorkbenchView, request_allowed};

const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

fn acct_mgr(dir: &Path) -> Result<RegentsAccountManager, String> {
    RegentsAccountManager::new(dir, SecretStore::new(dir)).map_err(redacted_error)
}

pub(super) fn load_readonly_account(dir: &Path, prof: SecurityProfile) -> PkceDeviceLinkState {
    let sealed = dir.join("regents-account.sealed");
    let present = read_bounded_regular_file_if_present(&sealed, MAX_STATE_BYTES, "regents-account")
        .is_ok_and(|v| v.is_some());
    if !present {
        return PkceDeviceLinkState::Disconnected;
    }
    let Some(st) = acct_mgr(dir)
        .ok()
        .and_then(|m| m.status(prof).ok())
        .filter(|s| s.connected)
    else {
        return PkceDeviceLinkState::Disconnected;
    };
    let Some(acct) = st.account else {
        return PkceDeviceLinkState::Disconnected;
    };
    connected_account(
        st.device_id.unwrap_or_else(|| "desktop".into()),
        &acct,
        format_account_label(&acct),
        st.session_expires_at_unix.unwrap_or(0),
    )
}

pub(super) fn load_siwa_in(dir: &Path) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(cloak_desktop_service::list_readonly_siwa_identities_in(
        dir,
        MAX_STATE_BYTES,
    ))
}

pub(super) fn load_siwa(svc: &DesktopService) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(svc.list_readonly_siwa_identities(MAX_STATE_BYTES))
}

fn labeled(el: Div, id: &'static str, role: Role, lbl: impl Into<SharedString>) -> Stateful<Div> {
    el.id(id).role(role).aria_label(lbl).test_support()
}

impl RegentsWorkbenchView {
    // -----------------------------------------------------------------------
    // Regents Account PKCE + Techtree orders + SIWA controllers
    // -----------------------------------------------------------------------

    fn spawn_order_req<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        fail: &'static str,
        ok: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let svc = self.service.clone();
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.orders_slot,
            work,
            move |t, _, res, cx| {
                if t.st.regents_via_tor || !t.session_allows_request(true) {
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
                        t.fail(format!("{fail}: {e}"), cx);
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
        let lbl = format!("Cloak Desktop ({plat})");
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.account_slot,
            async move {
                acct_mgr(&dir)?
                    .start_device_link(
                        SecurityProfile::PrivateCloud,
                        &lbl,
                        plat,
                        env!("CARGO_PKG_VERSION"),
                    )
                    .await
                    .map_err(redacted_error)
            },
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
                        t.ok_note(format!("Live PKCE device link ready (code {code}). Approve on regents.sh or Regents Mobile."), cx);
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
                .spawn(async move { acct_mgr(&dir) })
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
                let join = bridge.spawn(async move {
                    let st = m
                        .poll_device_link(SecurityProfile::PrivateCloud, &pc)
                        .await
                        .map_err(redacted_error)?;
                    let exp = matches!(st, DeviceLinkPollStatus::Approved { .. })
                        .then(|| {
                            m.status(SecurityProfile::PrivateCloud)
                                .ok()
                                .and_then(|s| s.session_expires_at_unix)
                        })
                        .flatten();
                    Ok::<_, String>((st, exp))
                });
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
            async move {
                acct_mgr(&dir)?
                    .disconnect(prof)
                    .await
                    .map_err(redacted_error)
            },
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
        let ok = self.require_account_ready(
            "Unlock Cloak before fetching Techtree orders.",
            "Techtree order sync requires Cloud allowed with Offline Session off.",
            Some("Connect a Regents Account above before syncing Techtree orders."),
            cx,
        );
        if !ok {
            return;
        }
        let dir = self.service.data_dir();
        self.spawn_order_req(
            async move {
                let raw = acct_mgr(&dir)?
                    .fetch_techtree_orders(SecurityProfile::PrivateCloud)
                    .await
                    .map_err(redacted_error)?;
                Ok(raw.into_iter().map(map_techtree_order).collect::<Vec<_>>())
            },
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
        let ok = self.require_account_ready(
            "Unlock Cloak before downloading Techtree packages.",
            off,
            Some("Connect a Regents Account before downloading packages."),
            cx,
        );
        if !ok {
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
        let dest = dir.join("techtree-downloads");
        if let Err(e) = reject_symlink_path(&dest) {
            return self.fail(
                format!("Refusing symlinked download folder: {}", redacted_error(e)),
                cx,
            );
        }
        self.spawn_order_req(
            async move {
                acct_mgr(&dir)?
                    .download_techtree_order_package(
                        SecurityProfile::PrivateCloud,
                        &o.id,
                        o.package_sha256.as_deref(),
                        o.package_filename.as_deref(),
                        &dest,
                    )
                    .await
                    .map_err(redacted_error)
            },
            "Techtree package download failed",
            move |t, dl, cx| {
                if let Some(it) = t.techtree_orders.iter_mut().find(|x| x.id == oid) {
                    it.verified_saved_path = Some(dl.saved_path.clone());
                    it.package_sha256 = Some(dl.sha256.clone());
                }
                let sz = Format::plural(dl.size_bytes, "byte", "bytes");
                let sha = &dl.sha256[..12.min(dl.sha256.len())];
                t.ok_note(
                    format!(
                        "Downloaded & SHA-256 verified {} ({sz}, {sha}…) -> {}",
                        dl.filename, dl.saved_path
                    ),
                    cx,
                );
            },
            cx,
        );
    }

    pub(crate) fn create_local_siwa_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self.fail("Unlock Cloak before creating a SIWA identity.", cx);
        }
        let raw = read_opt_input(&self.st.inputs.siwa_name, cx);
        let clean = cloak_core::PrivacyShield::strip_invisible_smuggling_chars(&raw)
            .trim()
            .to_owned();
        if clean.is_empty() || clean.chars().count() > 80 {
            return self.fail("Enter an agent name between 1 and 80 characters.", cx);
        }
        if !cloak_core::PrivacyShield::detect_secrets(&clean).is_empty() {
            return self.fail("Agent name contains secret-like text and was blocked.", cx);
        }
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
            let msg = if snap.locked {
                "Unlock Cloak before pairing a SIWA identity."
            } else {
                "Pairing requires Cloud allowed with Offline Session off."
            };
            return self.fail(msg, cx);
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
        let ok = self.require_online_unlocked(
            "Unlock Cloak before checking remote SIWA status.",
            "Remote SIWA status check requires Cloud allowed with Offline Session off.",
            cx,
        );
        if ok && let Ok(snap) = self.service.snapshot() {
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
            let msg = if code.is_some() {
                "Select a local SIWA identity first."
            } else {
                "Select a SIWA identity first."
            };
            return self.fail(msg, cx);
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
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.siwa_slot,
            async move {
                let rep =
                    regents_work::agent(prof, off, via_tor, proxy.as_deref(), req, &dir).await?;
                if !status {
                    return Ok::<_, String>(None);
                }
                let v = serde_json::to_value(&rep).map_err(|e| e.to_string())?;
                let f = |k| v.pointer(k).and_then(Value::as_str);
                let t = f("/items/0/title").unwrap_or("SIWA identity");
                let k = f("/items/0/kind").unwrap_or("Checked");
                Ok(Some(format!(
                    "{t}: {k} (RFC 9421 verified against regents.sh)."
                )))
            },
            move |t, _, res, cx| {
                let ok = if local {
                    !t.session.read(cx).locked
                } else {
                    t.session_allows_request(true)
                };
                if !ok {
                    return cx.notify();
                }
                let note_opt = match res {
                    Ok(n) => n,
                    Err(e) => return t.fail(format!("{fail}: {}", redact_diagnostic_text(&e)), cx),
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
                    note_opt.unwrap_or_else(|| {
                        "Paired SIWA identity with Regents via RFC 9421 signed handshake (one-time code cleared).".into()
                    })
                };
                t.ok_note(note, cx);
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
        self.companion.cancel_guardian_clear();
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
            move |b, ep| {
                if let Some(cmd) = &pre {
                    b.exchange_at_epoch(ep, cmd, spawn)?;
                }
                let (lan, fp) = (
                    b.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT),
                    b.fingerprint(false).ok(),
                );
                let wire = if spawn || b.has_peer() {
                    let raw = b.exchange_at_epoch(
                        ep,
                        &json!({ "command": "status", "policyEpoch": policy_epoch }),
                        spawn,
                    )?;
                    serde_json::from_value(raw)
                        .map_err(|e| format!("Invalid companion status payload: {e}"))?
                } else {
                    HandoffWireStatus::default()
                };
                Ok(CompanionStatusOutcome {
                    action: pre,
                    lan_origin: lan,
                    fingerprint: fp,
                    wire,
                })
            },
            move |t, op_gen, out, cx| {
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
            let msg = if snap.locked {
                "Unlock Cloak to inspect Phone Companion."
            } else {
                "Phone Companion requires Cloud allowed with Offline Session off."
            };
            self.companion.error = Some(msg.into());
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
        let off =
            "Switch global Settings to Cloud allowed (with Offline Session off) to pair a phone.";
        if !self.require_online_unlocked(
            "Unlock Cloak before creating a Phone Companion pairing QR.",
            off,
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
            "Starting cloak-handoff & generating 5m QR…", true,
            move |b, ep| {
                let lan = b.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT);
                let ts = saved_ts.or_else(|| b.saved_tailscale_origin());
                let net_err = "Connect to Wi-Fi / LAN (or configure an HTTPS Tailscale address) before generating a pairing QR.";
                ensure!(lan.is_some() || ts.is_some(), net_err);
                ensure!(b.current_epoch() == ep, "Phone Companion session changed before generating pairing QR.");
                let fp = b.fingerprint(true)?;
                let mut cmd = json!({ "command": "invite", "fingerprint": fp });
                if let Some(ref u) = lan { cmd["lan"] = Value::String(u.clone()); }
                if let Some(ref u) = ts { cmd["server"] = Value::String(u.clone()); }
                let raw = b.exchange_at_epoch(ep, &cmd, true)?;
                let sf = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_owned);
                let url = nonblank(raw.get("url").and_then(Value::as_str))
                    .map(str::to_owned)
                    .ok_or("Pairing URL missing from `cloak-handoff` response.")?;
                let qr = QrCard::encode(url.as_bytes())
                    .ok_or("Pairing URL from `cloak-handoff` exceeded scannable QR capacity.")?;
                let exp = raw.get("expiresAt").and_then(Value::as_str)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.timestamp())
                    .ok_or("Pairing invitation has no valid expiration. Generate a new QR.")?;
                let inv = CompanionInvite {
                    url, qr_matrix: Some(qr), spki_pin: sf("spkiPin"),
                    lan_origin: sf("lan").or(lan), tailscale_origin: sf("server").or(ts), expires_at_unix: exp,
                };
                Ok((inv, fp))
            },
            |t, op_gen, (inv, fp), cx| {
                t.companion.data.lan_origin = inv.lan_origin.clone();
                t.companion.data.fingerprint = Some(fp);
                t.companion.data.invite_deadline = Some(inv.expires_at_unix);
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
                            inv.expires_at_unix = 0;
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
        if self.companion.callback_task.is_some() || !self.companion.bridge.has_peer() {
            return;
        }
        let (bridge, svc, op_gen) = (
            Arc::clone(&self.companion.bridge),
            self.service.clone(),
            self.companion.gen_id,
        );
        let ep = bridge.current_epoch();
        self.companion.callback_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(1500)).await;
                let keep = weak
                    .update(cx, |t, _| {
                        t.companion.gen_id == op_gen
                            && t.companion.bridge.has_peer()
                            && t.session_allows_request(true)
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                let (pb, s) = (Arc::clone(&bridge), svc.clone());
                if cx
                    .background_executor()
                    .spawn(async move { pb.drain_companion_callbacks(ep, &s) })
                    .await
                    > 0
                {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            }
            let _ = weak.update(cx, |t, _| {
                if t.companion.gen_id == op_gen {
                    t.companion.callback_task = None;
                }
            });
        }));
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
            if chrono::Utc::now().timestamp() >= inv.expires_at_unix {
                return self.fail(
                    "Pairing QR expired — click Regenerate for a fresh link.",
                    cx,
                );
            }
            cx.write_to_clipboard(ClipboardItem::new_string(inv.url.clone()));
            self.ok_note("Copied Phone Companion pairing link to clipboard.", cx);
        }
    }

    pub(crate) fn resolve_pending_companion_device(
        &mut self,
        approve: bool,
        cx: &mut Context<Self>,
    ) {
        let off = "Switch global Settings to Cloud allowed (with Offline Session off) to manage pairings.";
        if !self.require_online_unlocked(
            "Unlock Cloak before approving or denying a phone pairing request.",
            off,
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
                return self.fail("Reconnect Phone Companion to unpair one phone, or use Unpair All on this computer.", cx);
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
            let text = if self.st.orders_slot.busy {
                "Syncing…"
            } else {
                lbl
            };
            Btn::view(
                id,
                text,
                Btn::Ghost,
                ord_dis || !conn,
                Self::refresh_techtree_orders,
                cx,
            )
        };
        let tor_sub = concat!(
            "Optional Tor circuit for regents.sh public reads & SIWA RFC 9421 checks. ",
            "While on, direct-HTTPS Regents Account / Techtree order sync is blocked (zero clearnet bypass)."
        );
        let paused_body = concat!(
            "Switch global Settings to Cloud allowed (with Offline Session off) ",
            "to link an account or download Techtree packages."
        );
        let acct_sub = concat!(
            "OAuth PKCE device link across web and Regents Mobile. ",
            "Local AI, Library, Anonymous Cloud, and local wallets need no account."
        );
        let mut page = FormPageBuilder::new("regents-account-card")
            .gap(8.)
            .when(!allowed, |b| {
                b.banner(
                    NoticeTone::SecurityOrange,
                    "Regents Account network sync paused by global privacy mode",
                    Some(paused_body.into()),
                    cx,
                )
            })
            .section_sub(
                "regents-acct-group",
                "Regents Account & Techtree Deliveries",
                acct_sub,
                cx,
            )
            .view_switch(
                "Route Regents lookups & SIWA over Tor",
                tor_sub,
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
            PkceDeviceLinkState::Disconnected => {
                let lbl = if self.st.account_slot.busy {
                    "Starting Link…"
                } else {
                    "Connect Regents Account…"
                };
                let act = (
                    "regents-start-pkce",
                    lbl,
                    Btn::Primary,
                    net_blk || self.st.account_slot.busy,
                );
                page.view_action(
                    "Link Regents Account",
                    "Not connected · Single-use RFC 7636 PKCE S256 + Ed25519 device link",
                    act,
                    Self::start_pkce_device_link,
                    cx,
                )
            }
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
                    let qr = Self::copy_qr_row(
                        ("regents-pkce-qr-card", self.pkce_qr_matrix.clone(), 148.0),
                        "Scan with Regents Mobile or open in browser",
                        qr_url,
                        (
                            "regents-copy-pkce-url",
                            "Copy Link",
                            "Copied PKCE device link to clipboard.",
                        ),
                        cx,
                    );
                    p.row(qr)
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
                let lbl = if self.st.account_slot.busy {
                    "Disconnecting…"
                } else {
                    "Disconnect"
                };
                let disc = Btn::view(
                    "regents-disconnect-acct",
                    lbl,
                    Btn::Danger,
                    sess.locked || self.st.account_slot.busy,
                    Self::disconnect_regents_account,
                    cx,
                );
                let right = Btn::pair(
                    sync_btn("regents-refresh-orders-acct", "Refresh Orders", cx),
                    disc,
                );
                page.sub(format!("Connected: {account_label}"), sub, right, cx)
            }
        };
        let ord_right = Btn::pair(
            UiSurface::quiet(
                Format::plural(self.techtree_orders.len(), "order", "orders"),
                cx,
            ),
            sync_btn("regents-refresh-orders", "Sync Live Orders", cx),
        );
        page = page.bare_section("regents-techtree-orders", cx).sub(
            "Techtree Skill & Environment Uplift Orders",
            "Live authenticated orders from regents.sh with verified SHA-256 .tar.gz downloads.",
            ord_right,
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
                let lbl = if self.st.orders_slot.busy {
                    "Downloading…"
                } else {
                    "Download & Verify"
                };
                Btn::v_primary(
                    format!("tt-download-{oid}"),
                    lbl,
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
        let invite = data.invite.as_ref().map(|i| (i, i.expires_at_unix - now));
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
            _ if local_only && persisted => "Phone Companion data saved on this computer".into(),
            _ if !has_bin => "Phone Companion unavailable".into(),
            (_, Some(p), _) => format!("Pairing request waiting: {p}"),
            _ if !data.devices.is_empty() => format!(
                "Paired ({})",
                Format::plural(data.devices.len(), "device", "devices")
            ),
            (_, _, Some(d)) => format!("Paired: {d}"),
            _ if invite.is_some_and(|(_, r)| r > 0) => {
                "Waiting for your phone to scan the QR code".into()
            }
            _ if persisted => "Saved phone pairing on disk (click Refresh to connect)".into(),
            _ => "Ready to pair (no phone paired yet)".into(),
        };
        let sub = if !has_bin {
            "Install a signed copy of Cloak that includes Phone Companion.".to_owned()
        } else if !online {
            "Paused by Local only, Anonymous cloud, or Offline Session (sidecar stopped)."
                .to_owned()
        } else {
            format!(
                "Fingerprint {} · LAN {} · Failover {} · {}",
                data.fingerprint.as_deref().unwrap_or("pending"),
                data.lan_origin.as_deref().unwrap_or("detecting on check"),
                data.tailscale_origin.as_deref().unwrap_or("none"),
                Format::end_truncate(CLOAK_HANDOFF_CAPABILITIES, 42)
            )
        };
        let acts = Btn::pair(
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
                    "Prepare 5m QR"
                },
                Btn::Primary,
                cx,
            ),
        )
        .gap_1();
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
                let msg = "This 5-minute pairing invitation expired. Generate a fresh QR to pair your phone.";
                rows.push(Row::sub(
                    "Pairing QR Expired",
                    msg,
                    Btn::pair(regen, cancel),
                    cx,
                ));
            } else {
                let pin = inv
                    .spki_pin
                    .as_deref()
                    .map(|p| format!(" · TLS pin {p:.12}…"))
                    .unwrap_or_default();
                let addr = inv
                    .lan_origin
                    .as_deref()
                    .or(inv.tailscale_origin.as_deref())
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
                    Some(&inv.url),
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
            let det = format!(
                "Request ID {} · Verify device name matches your phone before allowing.",
                Format::middle_truncate(req.unwrap_or("pending"), 18)
            );
            rows.push(Row::sub(
                format!("Pending Phone Request: {pending}"),
                det,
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
            let act = (
                format!("phone-unpair-{did:.8}"),
                "Unpair",
                Btn::Ghost,
                !can_pair,
            );
            rows.push(Row::view_action(
                format!("{} ({kind})", dev.name),
                det,
                act,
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
                "Unpair",
                Btn::Ghost,
                unpair_dis,
                |t, cx| t.unpair_companion_device(None, cx),
                cx,
            )
            .tooltip(scope);
            rows.push(Row::sub("Unpair All", scope, btn, cx));
        }
        rows.push(self.guardian_row(data.guardian, can_pair, cx));
        rows.push(Row::kv_sub(
            "Cloak Mesh Peers (Pinned TLS SPKI + Ed25519)",
            "Remote GPU hosts pinned via 64-hex SPKI SHA-256 and Ed25519 public key.",
            Format::plural(self.mesh_peers.len(), "mesh peer", "mesh peers"),
            cx,
        ));
        for p in &self.mesh_peers {
            let pid = p.id.clone();
            let st = if !online {
                "Paused"
            } else if p.enabled {
                "Ready"
            } else {
                "Disabled"
            };
            let spki = &p.spki_sha256_pin[..12.min(p.spki_sha256_pin.len())];
            let ed = &p.ed25519_pubkey_hex[..12.min(p.ed25519_pubkey_hex.len())];
            let act = (
                format!("mesh-unpair-{pid}"),
                "Remove",
                Btn::Ghost,
                sess.locked,
            );
            rows.push(Row::view_action(
                format!("{} ({})", p.name, p.id),
                format!("{} · spki:{spki}… · ed25519:{ed}… · {st}", p.base_url),
                act,
                move |t, cx| t.unpair_mesh_peer(&pid, cx),
                cx,
            ));
        }
        rows
    }

    fn guardian_row(
        &self,
        g: GuardianStatus,
        can_pair: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let txt = match g {
            GuardianStatus::Unknown if can_pair => {
                "Refresh to check for a staged backup. This build can’t create a new one."
            }
            GuardianStatus::Unknown => "This desktop build can’t create Guardian Vault backups.",
            GuardianStatus::Empty => "No backup is staged. This build can’t create a new one.",
            GuardianStatus::Staged => {
                "A backup is staged in Phone Companion. This build can’t create a new one."
            }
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
                        t.companion.cancel_guardian_clear();
                        cx.notify();
                    },
                    cx,
                ),
            )
        } else {
            UiSurface::row_wrap()
                .child(
                    Btn::of(
                        "phone-guardian-open",
                        "Stage Backup…",
                        Btn::Ghost,
                        true,
                        |_, _, _| {},
                    )
                    .tooltip(txt),
                )
                .when(g == GuardianStatus::Staged, |r| {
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
        let az_sub = format!(
            "Network {} · Tor {} · {} · Cryptographic zkTLS verifier active (zero mock bypasses)",
            az.network,
            az.tor_posture,
            Format::plural(
                az.pending_handoff_count,
                "active handoff",
                "active handoffs"
            )
        );
        let badge = if az.revolut_rail_enabled {
            "Active"
        } else if az.status == "pack_pending" {
            "Install Pack"
        } else {
            az.status.as_str()
        };
        let open_az = Btn::act(
            "regents-open-aztec-zktls",
            format!("Open Private → Aztec ({badge})"),
            Btn::Ghost,
            cx.listener(|t, _, w, cx| t.open_sphere(CloakSphere::PrivateFunds, w, cx)),
        );
        let sub = format!(
            "Bonjour {CLOAK_HANDOFF_BONJOUR_SERVICE} (port {CLOAK_HANDOFF_DEFAULT_PORT}) · iOS (29229ad8) & Android (75f398ec)."
        );
        FormPageBuilder::new("regents-phone-companion-card")
            .gap(8.)
            .section_sub(
                "phone-companion-status-group",
                "Phone Companion (cloak-handoff)",
                sub,
                cx,
            )
            .rows(rows)
            .bare_section("aztec-zktls-queue-group", cx)
            .sub("aztec-zktls Revolut Handoff", az_sub, open_az, cx)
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
                "Open Private Funds",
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
        .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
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
            let lbl = if busy {
                "Checking…"
            } else {
                "Check Remote SIWA Status"
            };
            el.child(
                UiSurface::outlined_card("siwa-selected-agent-panel", cx)
                    .p_2p5()
                    .gap_1()
                    .child(UiSurface::heading_xs(head))
                    .child(UiSurface::quiet(sub, cx))
                    .child(Btn::view(
                        "siwa-check-status-btn",
                        lbl,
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
