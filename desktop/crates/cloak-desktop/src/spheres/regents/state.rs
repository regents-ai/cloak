//! State machine for `RegentsWorkbenchView` powered by `shared_integration::{AsyncSlot, spawn_tokio_checked}`.
//! Zero fabricated `Normal`-mode data; real `cloak-handoff` sidecar bridge, monotonic generation
//! tokens, cached `Arc<QrMatrix>`, side-effect-free SIWA inspection, and unconditional teardown.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::regents_account::{
    DeviceLinkPollStatus, PendingDeviceLink, RegentsAccountManager, RegentsAccountSummary,
    RegentsTechtreeOrder,
};
use cloak_core::regents_work::{self, AgentRequest};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::siwa_identity::SiwaAgentStatus;
use cloak_core::storage::{SecretStore, read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_desktop_service::discover_managed_tor_endpoint_in as discover_regents_tor_proxy;
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_ui_kit::{BreakUiMode, Format, InputCap, QrCard, QrMatrix};
use gpui_kit::component::{
    VirtualListScrollHandle,
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use serde_json::{Value, json};

use crate::spheres::shared_integration::{
    AsyncSlot, ensure, read_opt_input, redacted_error, set_opt_input, spawn_bg_ui, spawn_slot_tokio,
};
use crate::state::{AppSession, CloakSphere, HostReadOnlyStore};
use crate::workspace::WorkspaceWindow;

use super::handoff_bridge::{
    CompanionInvite, CompanionItem, CompanionPairedDevice, CompanionStatusOutcome, HandoffBridge,
    HandoffWireStatus,
};
use super::schema::{
    CLOAK_HANDOFF_DEFAULT_PORT, MeshPeerItem, PkceDeviceLinkState, RegentsLocalDraft,
    RegentsResultItem, RegentsSlug, SiwaAgentIdentity, TechtreeOrderItem, build_regents_results,
    preview_siwa_agents, preview_techtree_orders, regents_online_allowed,
};

const MAX_REGENTS_STATE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DEFEND_RECORD_BYTES: u64 = 256 * 1024;
const REGENTS_ACCOUNT_TOR_BLOCK_MSG: &str = "Regents Account & Techtree order sync uses direct \
    HTTPS and does not support Tor yet. Turn off 'Route Regents lookups & SIWA over Tor' to \
    continue (zero clearnet bypass).";

fn request_allowed(snap: &ServiceSnapshot, require_online: bool) -> bool {
    !snap.locked
        && (!require_online
            || regents_online_allowed(snap.security_profile, snap.offline_session_enforced))
}

fn account_manager(dir: &Path) -> Result<RegentsAccountManager, String> {
    RegentsAccountManager::new(dir, SecretStore::new(dir)).map_err(redacted_error)
}

fn nonblank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|t| !t.is_empty())
}

fn format_account_label(account: &RegentsAccountSummary) -> String {
    if let Some(h) = nonblank(account.handle.as_deref()) {
        return format!("@{h}");
    }
    nonblank(account.display_name.as_deref())
        .unwrap_or(&account.privy_user_id)
        .to_owned()
}

fn connected_account(
    device_id: String,
    account: &RegentsAccountSummary,
    account_label: String,
    session_expires_at_unix: i64,
) -> PkceDeviceLinkState {
    PkceDeviceLinkState::Connected {
        device_id,
        account_label,
        linked_wallet_count: account.linked_wallets.len(),
        linked_device_count: account.linked_devices.len(),
        session_expires_at_unix,
    }
}

/// Strictly side-effect-free read of an existing sealed Regents Account session.
fn load_readonly_account_state(data_dir: &Path, profile: SecurityProfile) -> PkceDeviceLinkState {
    let sealed = data_dir.join("regents-account.sealed");
    if !read_bounded_regular_file_if_present(&sealed, MAX_REGENTS_STATE_BYTES, "regents-account")
        .is_ok_and(|v| v.is_some())
    {
        return PkceDeviceLinkState::Disconnected;
    }
    let Some(status) = account_manager(data_dir)
        .ok()
        .and_then(|m| m.status(profile).ok())
        .filter(|s| s.connected)
    else {
        return PkceDeviceLinkState::Disconnected;
    };
    let Some(account) = status.account else {
        return PkceDeviceLinkState::Disconnected;
    };
    connected_account(
        status.device_id.unwrap_or_else(|| "desktop".into()),
        &account,
        format_account_label(&account),
        status.session_expires_at_unix.unwrap_or(0),
    )
}

fn map_techtree_order(o: RegentsTechtreeOrder) -> TechtreeOrderItem {
    let rail = match o.payment_rail.as_deref() {
        Some("tempo_mpp") => "Tempo MPP",
        Some("base_x402") => "Base x402",
        Some(other) => other,
        None => "Regents Order",
    };
    let verdict = match (&o.verdict, &o.stage, o.progress_percent) {
        (Some(v), _, _) if !v.trim().is_empty() => format!("{} · {}", o.state, v),
        (_, Some(st), Some(pct)) => format!("{st} ({pct}%)"),
        (_, Some(st), None) => st.clone(),
        _ => o.state,
    };
    TechtreeOrderItem {
        id: o.id,
        title: o.title,
        payment_rail: rail.to_owned(),
        verdict,
        package_ready: o.package_ready,
        package_filename: o.package_filename,
        package_sha256: o.package_sha256,
        verified_saved_path: None,
    }
}

fn map_reply_to_items(
    slug: RegentsSlug,
    op_wire: &str,
    lane_hint: &str,
    reply: &regents_work::Reply,
) -> Result<(Vec<RegentsResultItem>, String), String> {
    let val = serde_json::to_value(reply).map_err(|e| format!("Failed encoding reply: {e}"))?;
    let short_ts = val
        .get("updated")
        .and_then(Value::as_str)
        .and_then(|u| chrono::DateTime::parse_from_rfc3339(u).ok())
        .map_or_else(|| "Live".into(), |dt| dt.format("%H:%M UTC").to_string());
    let arr = val
        .get("items")
        .and_then(Value::as_array)
        .ok_or("Regents reply missing items array.")?;
    let lane = Format::pick(
        slug == RegentsSlug::Techtree && op_wire == "experiments" && lane_hint != "All lanes",
        lane_hint,
        "",
    );
    let out = arr
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let s = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").trim();
            let (op, inp) = (s("op"), s("input"));
            let id = if inp.is_empty() {
                format!("{}-live-{}", slug.slug(), i + 1)
            } else {
                format!("{}-{}-{inp}", slug.slug(), i + 1)
            };
            RegentsResultItem {
                id,
                kind: s("kind").into(),
                lane: lane.into(),
                title: s("title").into(),
                detail: s("detail").into(),
                url: s("url").into(),
                drill_op: (!op.is_empty()).then(|| op.into()),
                drill_input: (!inp.is_empty()).then(|| inp.into()),
                updated_label: short_ts.clone(),
            }
        })
        .collect();
    Ok((out, short_ts))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum GuardianStatus {
    #[default]
    Unknown,
    Empty,
    Staged,
    ConfirmClear,
}

#[derive(Default)]
pub(crate) struct CompanionSession {
    pub fingerprint: Option<String>,
    pub paired_device: Option<String>,
    pub devices: Vec<CompanionPairedDevice>,
    pub inbox: Vec<CompanionItem>,
    pub approvals: Vec<CompanionItem>,
    pub guardian: GuardianStatus,
    pub pending_device: Option<String>,
    pub pending_request_id: Option<String>,
    pub invite: Option<CompanionInvite>,
    invite_deadline: Option<i64>,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
}

pub(crate) struct CompanionUiState {
    pub bridge: Arc<HandoffBridge>,
    pub gen_id: u64,
    pub available: bool,
    pub data: CompanionSession,
    revoked: BTreeSet<String>,
    cancelled: BTreeSet<String>,
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    pub task: Option<Task<()>>,
    task_requires_online: bool,
    pub poll_task: Option<Task<()>>,
    pub callback_task: Option<Task<()>>,
}

#[cfg(feature = "fixture-pilot")]
impl WorkspaceWindow {
    #[doc(hidden)]
    pub fn install_phone_fixture_peer(
        &self,
        fingerprint: &str,
        exchange: impl Fn(&Value) -> Result<Value, String> + Send + Sync + 'static,
        cx: &mut Context<Self>,
    ) {
        assert!(self.service.is_fixture_mode());
        self.regents_view(cx).update(cx, |view, cx| {
            let bridge = Arc::get_mut(&mut view.companion.bridge).expect("idle fixture bridge");
            bridge.fixture_peer = Some((fingerprint.to_owned(), Box::new(exchange)));
            view.companion.available = bridge.available();
            cx.notify();
        });
    }
}

impl CompanionInvite {
    fn refresh_expiry(&mut self, now: i64) -> bool {
        let live = now < self.expires_at_unix;
        if !live {
            self.qr_matrix = None;
        }
        live
    }
}

impl CompanionUiState {
    fn new(service: &DesktopService) -> Self {
        let bridge = HandoffBridge::new(service.data_dir(), service.is_fixture_mode());
        Self {
            available: bridge.available(),
            bridge,
            gen_id: 1,
            data: CompanionSession::default(),
            revoked: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            busy: None,
            error: None,
            task: None,
            task_requires_online: false,
            poll_task: None,
            callback_task: None,
        }
    }

    fn clear_invite(&mut self) {
        self.poll_task = None;
        self.data.invite = None;
    }

    fn needs_teardown(&self, locked: bool) -> bool {
        self.data.invite.is_some()
            || self.data.pending_device.is_some()
            || ((locked || self.task_requires_online)
                && (self.busy.is_some() || self.task.is_some()))
            || self.poll_task.is_some()
            || self.callback_task.is_some()
            || self.bridge.is_running()
    }

    pub(super) fn cancel_guardian_clear(&mut self) {
        if self.data.guardian == GuardianStatus::ConfirmClear {
            self.data.guardian = GuardianStatus::Staged;
        }
    }

    fn pause(&mut self) {
        self.cancel_guardian_clear();
        self.gen_id = self.gen_id.saturating_add(1);
        self.task = None;
        self.poll_task = None;
        self.callback_task = None;
        self.busy = None;
    }

    fn teardown(&mut self) {
        self.pause();
        self.data = CompanionSession::default();
        self.bridge.shutdown_async();
    }

    fn apply_wire(&mut self, mut wire: HandoffWireStatus) {
        let id = wire.request_id.as_deref().unwrap_or_default();
        let legacy = wire
            .name
            .filter(|_| wire.devices.is_empty() && !self.revoked.contains(id));
        wire.devices.retain(|d| !self.revoked.contains(&d.id));
        self.data.paired_device = wire.devices.first().map(|d| d.name.clone()).or(legacy);
        self.data.devices = wire.devices;
        self.data.inbox = wire.inbox;
        wire.approvals
            .retain(|a| a.status == "pending" && !self.cancelled.contains(&a.id));
        self.data.approvals = wire.approvals;
        self.data.pending_device = wire.pending.filter(|_| {
            self.data
                .invite_deadline
                .is_none_or(|end| chrono::Utc::now().timestamp() < end)
        });
        self.data.pending_request_id = self.data.pending_device.as_ref().and(wire.request_id);
        if let Some(ts) = wire.tailscale_origin.filter(|s| !s.trim().is_empty()) {
            self.data.tailscale_origin = Some(ts);
        }
        if !wire.has_guardian_bundle {
            self.data.guardian = GuardianStatus::Empty;
        } else if self.data.guardian != GuardianStatus::ConfirmClear {
            self.data.guardian = GuardianStatus::Staged;
        }
    }
}

#[derive(Default)]
pub(crate) struct RegentsInputs {
    pub search: Option<Entity<InputState>>,
    pub draft_title: Option<Entity<InputState>>,
    pub draft_body: Option<Entity<InputState>>,
    pub siwa_name: Option<Entity<InputState>>,
    pub siwa_code: Option<Entity<InputState>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PostureStamp {
    profile: SecurityProfile,
    offline: bool,
    policy_epoch: u64,
    service_generation: u64,
    tor_available: bool,
    locked: bool,
}

impl PostureStamp {
    fn from_session(s: &AppSession) -> Self {
        Self {
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            policy_epoch: s.policy_epoch,
            service_generation: s.service_generation,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }
}

pub struct RegentsWorkbenchView {
    pub(crate) workspace: WeakEntity<WorkspaceWindow>,
    pub(crate) workspace_entity_id: EntityId,
    pub(crate) window_id: String,
    pub(crate) service: DesktopService,
    pub(crate) session: Entity<AppSession>,
    pub(crate) active_slug: RegentsSlug,
    pub(crate) is_visible: bool,
    pub(crate) filter_query: String,
    pub(crate) techtree_lane: &'static str,
    pub(crate) results_by_slug: BTreeMap<RegentsSlug, Vec<RegentsResultItem>>,
    pub(crate) selected_result_id: Option<String>,
    pub(crate) drafts: BTreeMap<RegentsSlug, RegentsLocalDraft>,
    pub(crate) editing_draft: bool,
    pub(crate) ask_include_source: bool,
    pub(crate) staged_ask_prompt: Option<String>,
    pub(crate) pending_external_url: Option<String>,
    pub(crate) account_state: PkceDeviceLinkState,
    pub(crate) pkce_qr_matrix: Option<Arc<QrMatrix>>,
    pub(crate) regents_via_tor: bool,
    pub(crate) account_slot: AsyncSlot,
    pub(crate) orders_slot: AsyncSlot,
    pub(crate) siwa_slot: AsyncSlot,
    pub(crate) lookup_slot: AsyncSlot,
    pub(crate) pending_device_link: Option<PendingDeviceLink>,
    pub(crate) active_lookup_request_id: Option<String>,
    pub(crate) account_poll_task: Option<Task<()>>,
    pub(crate) account_loaded: bool,
    pub(crate) account_loading: bool,
    pub(crate) orders_auto_synced: bool,
    pub(crate) defend_picker_gen: u64,
    pub(crate) pending_clear_secrets: bool,
    pub(crate) pending_clear_search: bool,
    pub(crate) mounted_window_id: Option<WindowId>,
    pub(crate) inputs: RegentsInputs,
    pub(crate) techtree_orders: Vec<TechtreeOrderItem>,
    pub(crate) agents_modal_open: bool,
    pub(crate) siwa_agents: Vec<SiwaAgentIdentity>,
    pub(crate) selected_siwa_id: Option<String>,
    pub(crate) companion: CompanionUiState,
    pub(crate) mesh_peers: Vec<MeshPeerItem>,
    pub(crate) busy_label: Option<String>,
    pub(crate) status_notice: Option<String>,
    pub(crate) error_notice: Option<String>,
    last_posture: PostureStamp,
    pub(crate) scroll_handle: VirtualListScrollHandle,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl Drop for RegentsWorkbenchView {
    fn drop(&mut self) {
        self.abort_all_remote_ops();
        self.pending_device_link = None;
        self.companion.bridge.shutdown_sync();
    }
}

fn map_siwa_records(
    records: Vec<cloak_core::siwa_identity::SiwaAgentRecord>,
) -> Vec<SiwaAgentIdentity> {
    records
        .into_iter()
        .map(|rec| SiwaAgentIdentity {
            agent_id: rec.agent_id.to_string(),
            name: rec.name,
            address: rec.address,
            status: match rec.status {
                SiwaAgentStatus::Active => "Active",
                SiwaAgentStatus::Paused => "Paused",
                SiwaAgentStatus::Revoked => "Revoked",
            }
            .into(),
            paired: !rec.pairings.is_empty(),
            active_grants_summary: format!("{} · {}", rec.custody_label, rec.subject),
        })
        .collect()
}

fn load_readonly_siwa_agents_in(data_dir: &Path) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(cloak_desktop_service::list_readonly_siwa_identities_in(
        data_dir,
        MAX_REGENTS_STATE_BYTES,
    ))
}

fn load_readonly_siwa_agents(service: &DesktopService) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(service.list_readonly_siwa_identities(MAX_REGENTS_STATE_BYTES))
}

fn preview_for_mode<T>(mode: BreakUiMode, build: fn() -> Vec<T>) -> Vec<T> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => build().into_iter().take(1).collect(),
        BreakUiMode::WorstCase | BreakUiMode::Huge => build(),
    }
}

impl RegentsWorkbenchView {
    pub fn new(
        workspace: Entity<WorkspaceWindow>,
        window_id: String,
        service: DesktopService,
        session: Entity<AppSession>,
        _host_readonly: Entity<HostReadOnlyStore>,
        initial_sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = cloak_ui_kit::BreakUiHarness::mode_for(&window_id, cx);
        let results_by_slug = RegentsSlug::ALL
            .iter()
            .map(|&s| (s, build_regents_results(s, mode)))
            .collect();
        let siwa_agents = if matches!(mode, BreakUiMode::Normal | BreakUiMode::Empty) {
            Vec::new()
        } else {
            preview_siwa_agents()
        };
        let selected_siwa_id = siwa_agents.first().map(|a| a.agent_id.clone());
        let companion = CompanionUiState::new(&service);
        let ws_id = workspace.entity_id();
        let sess_sub = cx.observe(&session, |this, s, cx| {
            let snap = s.read(cx).clone();
            this.on_session_changed(&snap, cx);
        });
        let ws_sub = cx.observe(&workspace, |this, w, cx| {
            let ws = w.read(cx);
            let vis = ws.active_sphere == CloakSphere::Regents && !ws.help_open;
            let snap = this.session.read(cx).clone();
            this.on_visibility_changed(vis, &snap, cx);
        });
        Self {
            workspace: workspace.downgrade(),
            workspace_entity_id: ws_id,
            window_id,
            service,
            session,
            active_slug: RegentsSlug::Gallery,
            is_visible: true,
            filter_query: String::new(),
            techtree_lane: "All lanes",
            results_by_slug,
            selected_result_id: None,
            drafts: BTreeMap::new(),
            editing_draft: false,
            ask_include_source: true,
            staged_ask_prompt: None,
            pending_external_url: None,
            account_state: PkceDeviceLinkState::Disconnected,
            pkce_qr_matrix: None,
            regents_via_tor: false,
            account_slot: AsyncSlot::default(),
            orders_slot: AsyncSlot::default(),
            siwa_slot: AsyncSlot::default(),
            lookup_slot: AsyncSlot::default(),
            pending_device_link: None,
            active_lookup_request_id: None,
            account_poll_task: None,
            account_loaded: false,
            account_loading: false,
            orders_auto_synced: false,
            defend_picker_gen: 1,
            pending_clear_secrets: false,
            pending_clear_search: false,
            mounted_window_id: None,
            inputs: RegentsInputs::default(),
            techtree_orders: preview_for_mode(mode, preview_techtree_orders),
            agents_modal_open: false,
            siwa_agents,
            selected_siwa_id,
            companion,
            mesh_peers: Self::preview_mesh_peers(mode),
            busy_label: None,
            status_notice: None,
            error_notice: None,
            last_posture: PostureStamp::from_session(initial_sess),
            scroll_handle: VirtualListScrollHandle::new(),
            _subscriptions: vec![sess_sub, ws_sub],
        }
    }

    fn fail(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.error_notice = Some(msg.into());
        cx.notify();
    }

    fn ok_note(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.status_notice = Some(msg.into());
        self.error_notice = None;
        cx.notify();
    }

    fn live_snapshot(&mut self, cx: &mut Context<Self>) -> Option<ServiceSnapshot> {
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            self.fail("Exit preview mode first.", cx);
            return None;
        }
        self.service.snapshot().ok()
    }

    fn require_online_unlocked(
        &mut self,
        locked_msg: &str,
        offline_msg: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(snap) = self.live_snapshot(cx) else {
            return false;
        };
        let allowed = request_allowed(&snap, true);
        if !allowed {
            self.fail(Format::pick(snap.locked, locked_msg, offline_msg), cx);
        }
        allowed
    }

    fn require_account_ready(
        &mut self,
        locked_msg: &str,
        offline_msg: &str,
        need_connected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.require_online_unlocked(locked_msg, offline_msg, cx) {
            return false;
        }
        if self.regents_via_tor {
            self.fail(REGENTS_ACCOUNT_TOR_BLOCK_MSG, cx);
            return false;
        }
        if let Some(msg) = need_connected
            && !matches!(self.account_state, PkceDeviceLinkState::Connected { .. })
        {
            self.fail(msg, cx);
            return false;
        }
        true
    }

    fn session_allows_request(&self, require_online: bool) -> bool {
        self.service
            .snapshot()
            .is_ok_and(|s| request_allowed(&s, require_online))
    }

    fn spawn_companion_op<T: Send + 'static>(
        &mut self,
        busy_label: &'static str,
        require_online: bool,
        work: impl FnOnce(Arc<HandoffBridge>, u64) -> Result<T, String> + Send + 'static,
        on_done: impl FnOnce(&mut Self, u64, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.companion.gen_id = self.companion.gen_id.saturating_add(1);
        let op_gen = self.companion.gen_id;
        self.companion.cancel_guardian_clear();
        self.status_notice = None;
        self.companion.busy = Some(busy_label);
        self.companion.task_requires_online = require_online;
        self.companion.error = None;
        let bridge = Arc::clone(&self.companion.bridge);
        let expected_epoch = bridge.current_epoch();
        self.companion.task = Some(cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { work(bridge, expected_epoch) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !this.session_allows_request(require_online) {
                    this.companion.teardown();
                    return cx.notify();
                }
                if this.companion.gen_id != op_gen {
                    return;
                }
                this.companion.busy = None;
                match out {
                    Ok(val) => on_done(this, op_gen, val, cx),
                    Err(err) => {
                        this.companion.error = Some(err);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn spawn_companion_status_cmd(
        &mut self,
        busy_label: &'static str,
        pre_cmd: Option<Value>,
        spawn_if_missing: bool,
        policy_epoch: u64,
        ok_msg: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.spawn_companion_op(
            busy_label,
            true,
            move |bridge, ep| -> Result<CompanionStatusOutcome, String> {
                if let Some(cmd) = &pre_cmd {
                    bridge.exchange_at_epoch(ep, cmd, spawn_if_missing)?;
                }
                let lan = bridge.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT);
                let fp = bridge.fingerprint(false).ok();
                let wire = if spawn_if_missing || bridge.has_peer() {
                    let raw = bridge.exchange_at_epoch(
                        ep,
                        &json!({ "command": "status", "policyEpoch": policy_epoch }),
                        spawn_if_missing,
                    )?;
                    serde_json::from_value(raw)
                        .map_err(|e| format!("Invalid companion status payload: {e}"))?
                } else {
                    HandoffWireStatus::default()
                };
                Ok(CompanionStatusOutcome {
                    action: pre_cmd,
                    lan_origin: lan,
                    fingerprint: fp,
                    wire,
                })
            },
            move |this, op_gen, out, cx| {
                if let Some(cmd) = out.action
                    && let Some(id) = cmd["id"].as_str()
                {
                    match cmd["command"].as_str() {
                        Some("revoke") if id != "pending" => {
                            this.companion.revoked.insert(id.to_owned());
                        }
                        Some("approve") => {
                            this.companion.revoked.remove(id);
                        }
                        Some("approval-cancel") => {
                            this.companion.cancelled.insert(id.to_owned());
                        }
                        _ => {}
                    }
                }
                this.companion.data.lan_origin = out.lan_origin;
                if out.fingerprint.is_some() {
                    this.companion.data.fingerprint = out.fingerprint;
                }
                let inviting = out.wire.inviting;
                this.companion.apply_wire(out.wire);
                if this.companion.data.pending_device.is_some() || !inviting {
                    this.companion.clear_invite();
                } else if this.companion.data.invite.is_some() {
                    this.start_companion_invite_ticker(op_gen, cx);
                }
                if this.companion.bridge.has_peer()
                    && (!this.companion.data.devices.is_empty()
                        || this.companion.data.paired_device.is_some())
                {
                    this.ensure_companion_callback_pump(cx);
                }
                this.ok_note(ok_msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn refresh_companion_status(
        &mut self,
        spawn_if_unpaired: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        if !request_allowed(&snap, true) {
            self.companion.teardown();
            self.companion.error = Some(
                Format::pick(
                    snap.locked,
                    "Unlock Cloak to inspect Phone Companion.",
                    "Phone Companion requires Cloud allowed with Offline Session off.",
                )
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
        let should_spawn = spawn_if_unpaired || self.companion.bridge.has_persisted_pairing();
        self.spawn_companion_status_cmd(
            "Checking companion…",
            None,
            should_spawn,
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
            move |bridge, ep| -> Result<(CompanionInvite, String), String> {
                let lan = bridge.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT);
                let ts = saved_ts.or_else(|| bridge.saved_tailscale_origin());
                ensure!(
                    lan.is_some() || ts.is_some(),
                    "Connect to Wi-Fi / LAN (or configure an HTTPS Tailscale address) \
                     before generating a pairing QR."
                );
                ensure!(
                    bridge.current_epoch() == ep,
                    "Phone Companion session changed before generating pairing QR."
                );
                let fp = bridge.fingerprint(true)?;
                let mut cmd = json!({ "command": "invite", "fingerprint": fp });
                if let Some(ref u) = lan {
                    cmd["lan"] = Value::String(u.clone());
                }
                if let Some(ref u) = ts {
                    cmd["server"] = Value::String(u.clone());
                }
                let raw = bridge.exchange_at_epoch(ep, &cmd, true)?;
                let sf = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_owned);
                let url = nonblank(raw.get("url").and_then(Value::as_str))
                    .map(str::to_owned)
                    .ok_or("Pairing URL missing from `cloak-handoff` response.")?;
                let qr = QrCard::encode(url.as_bytes())
                    .ok_or("Pairing URL from `cloak-handoff` exceeded scannable QR capacity.")?;
                let exp = raw
                    .get("expiresAt")
                    .and_then(Value::as_str)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.timestamp())
                    .ok_or("Pairing invitation has no valid expiration. Generate a new QR.")?;
                Ok((
                    CompanionInvite {
                        url,
                        qr_matrix: Some(qr),
                        spki_pin: sf("spkiPin"),
                        lan_origin: sf("lan").or(lan),
                        tailscale_origin: sf("server").or(ts),
                        expires_at_unix: exp,
                    },
                    fp,
                ))
            },
            |this, op_gen, (inv, fp), cx| {
                this.companion.data.lan_origin = inv.lan_origin.clone();
                this.companion.data.fingerprint = Some(fp);
                this.companion.data.invite_deadline = Some(inv.expires_at_unix);
                this.companion.data.invite = Some(inv);
                this.start_companion_invite_ticker(op_gen, cx);
                cx.notify();
            },
            cx,
        );
    }

    fn start_companion_invite_ticker(&mut self, op_gen: u64, cx: &mut Context<Self>) {
        let bridge = Arc::clone(&self.companion.bridge);
        let expected_epoch = bridge.current_epoch();
        self.companion.poll_task = Some(cx.spawn(async move |weak, cx| {
            let mut ticks = 0u32;
            loop {
                smol::Timer::after(Duration::from_secs(1)).await;
                ticks = ticks.wrapping_add(1);
                let Ok(Some(epoch)) = weak.update(cx, |this, cx| {
                    if this.companion.gen_id != op_gen || !this.is_visible {
                        return None;
                    }
                    let inv = this.companion.data.invite.as_mut()?;
                    cx.notify();
                    if !inv.refresh_expiry(chrono::Utc::now().timestamp()) {
                        return None;
                    }
                    let snap = this.service.snapshot().ok()?;
                    request_allowed(&snap, true).then_some(snap.policy_epoch)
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
                            expected_epoch,
                            &json!({ "command": "status", "policyEpoch": epoch }),
                            false,
                        )?;
                        serde_json::from_value::<HandoffWireStatus>(raw).map_err(|e| e.to_string())
                    })
                    .await;
                if weak
                    .update(cx, |this, cx| {
                        if this.companion.gen_id != op_gen {
                            return true;
                        }
                        if !this.session_allows_request(true) {
                            this.companion.teardown();
                            cx.notify();
                            return true;
                        }
                        let Ok(wire) = polled else {
                            this.companion.error = polled.err();
                            cx.notify();
                            return true;
                        };
                        let inviting = wire.inviting;
                        this.companion.apply_wire(wire);
                        let pending = this.companion.data.pending_device.is_some();
                        if pending {
                            this.companion.data.invite = None;
                            this.ok_note(
                                "Phone pairing request received — approve or deny below.",
                                cx,
                            );
                        } else if !inviting && let Some(inv) = this.companion.data.invite.as_mut() {
                            inv.expires_at_unix = 0;
                            inv.qr_matrix = None;
                        }
                        cx.notify();
                        pending || !inviting
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    fn ensure_companion_callback_pump(&mut self, cx: &mut Context<Self>) {
        if self.companion.callback_task.is_some() || !self.companion.bridge.has_peer() {
            return;
        }
        let bridge = Arc::clone(&self.companion.bridge);
        let svc = self.service.clone();
        let expected_epoch = bridge.current_epoch();
        let op_gen = self.companion.gen_id;
        self.companion.callback_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(1500)).await;
                let keep_going = weak
                    .update(cx, |this, _| {
                        this.companion.gen_id == op_gen
                            && this.companion.bridge.has_peer()
                            && this.session_allows_request(true)
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
                let pb = Arc::clone(&bridge);
                let s = svc.clone();
                let handled = cx
                    .background_executor()
                    .spawn(async move { pb.drain_companion_callbacks(expected_epoch, &s) })
                    .await;
                if handled > 0 {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            }
            let _ = weak.update(cx, |this, _| {
                if this.companion.gen_id == op_gen {
                    this.companion.callback_task = None;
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
            |this, _, _, cx| this.ok_note("Cancelled active Phone Companion pairing QR.", cx),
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
        let policy_epoch = self.session.read(cx).policy_epoch;
        let (busy, cmd, ok_msg) = if approve {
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
        self.spawn_companion_status_cmd(busy, Some(cmd), true, policy_epoch, ok_msg, cx);
    }

    fn companion_online_epoch(&mut self, msg: &str, cx: &mut Context<Self>) -> Option<u64> {
        let snap = self.live_snapshot(cx)?;
        if !request_allowed(&snap, true) {
            self.fail(msg, cx);
            return None;
        }
        Some(snap.policy_epoch)
    }

    pub(super) fn dismiss_companion_item(
        &mut self,
        id: &str,
        approval: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(epoch) =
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
            epoch,
            msg,
            cx,
        );
    }

    pub(super) fn clear_guardian_copy(&mut self, cx: &mut Context<Self>) {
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
            |this, op_gen, (), cx| {
                this.companion.data.guardian = GuardianStatus::Empty;
                if this.companion.data.invite.is_some() {
                    this.start_companion_invite_ticker(op_gen, cx);
                }
                this.ok_note("Cleared the staged Guardian backup.", cx);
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
            self.status_notice = None;
            self.error_notice = None;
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
                |this, _, (), cx| {
                    this.ok_note("Removed all phone pairings from this computer.", cx)
                },
                cx,
            );
        }
        self.companion.clear_invite();
        let cmd = match device_id {
            Some(id) => json!({ "command": "revoke", "id": id }),
            None => json!({ "command": "revoke" }),
        };
        self.spawn_companion_status_cmd(
            "Unpairing device…",
            Some(cmd),
            true,
            snap.policy_epoch,
            "Unpaired Phone Companion device.",
            cx,
        );
    }

    pub fn apply_sub_route(&mut self, sub: Option<&str>, item_id: Option<&str>) {
        let target = sub.map(RegentsSlug::from_slug).unwrap_or(self.active_slug);
        let changed = self.active_slug != target;
        self.invalidate_in_flight();
        self.active_slug = target;
        if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_result_id = Some(id.to_owned());
        } else if changed {
            self.selected_result_id = None;
        }
        if changed {
            self.filter_query.clear();
            self.pending_clear_search = true;
            self.reset_scroll();
        }
        self.editing_draft = false;
        self.pending_external_url = None;
        self.staged_ask_prompt = None;
    }

    pub(crate) fn reset_scroll(&self) {
        self.scroll_handle.set_offset(point(px(0.), px(0.)));
    }

    pub(crate) fn ensure_mounted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inputs.search.is_none() {
            let mut mk = |ph: &'static str, lim, masked| {
                cx.new(|cx| InputCap::capped_input(window, cx, ph, lim).masked(masked))
            };
            let search = mk("Filter Regents results...", 256, false);
            let title = mk("Session draft title...", 256, false);
            let body = mk(
                "Local draft notes (never sent automatically)...",
                8_192,
                false,
            );
            let siwa_name = mk("New local agent name...", 128, false);
            let siwa_code = mk("One-time pairing code from Regents Web", 128, true);
            let mut sub = |f: &Entity<InputState>, upd: fn(&mut Self, String)| {
                cx.subscribe_in(f, window, move |this, st, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        upd(this, st.read(cx).value().to_string());
                        cx.notify();
                    }
                })
            };
            self._subscriptions.extend([
                sub(&search, |v, q| {
                    v.filter_query = q;
                    v.reset_scroll();
                }),
                sub(&title, |v, val| {
                    if let Some(d) = v.drafts.get_mut(&v.active_slug) {
                        d.title = val;
                    }
                }),
                sub(&body, |v, val| {
                    if let Some(d) = v.drafts.get_mut(&v.active_slug) {
                        d.body = val;
                    }
                }),
                sub(&siwa_code, |_, _| {}),
            ]);
            self.inputs = RegentsInputs {
                search: Some(search),
                draft_title: Some(title),
                draft_body: Some(body),
                siwa_name: Some(siwa_name),
                siwa_code: Some(siwa_code),
            };
        }
        if self.pending_clear_secrets {
            self.clear_secret_inputs(window, cx);
        }
        if self.pending_clear_search {
            self.pending_clear_search = false;
            set_opt_input(&self.inputs.search, "", window, cx);
        }
        if self.mounted_window_id.is_none() {
            let (wid, ws_id) = (window.window_handle().window_id(), self.workspace_entity_id);
            self.mounted_window_id = Some(wid);
            self._subscriptions
                .push(cx.on_window_closed(move |cx, closed| {
                    if closed == wid {
                        super::remove_regents_view(ws_id, cx);
                    }
                }));
        }
        self.trigger_account_state_hydration(false, cx);
    }

    pub(crate) fn clear_secret_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pending_clear_secrets = false;
        set_opt_input(&self.inputs.siwa_code, "", w, cx);
    }

    pub(crate) fn close_agents_modal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        set_opt_input(&self.inputs.siwa_code, "", w, cx);
        self.agents_modal_open = false;
    }

    pub(crate) fn open_draft_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let slug = self.active_slug;
        let draft = self
            .drafts
            .entry(slug)
            .or_insert_with(|| RegentsLocalDraft {
                slug,
                title: format!("{} session note", slug.spec().display_title),
                body: "What I observed — next safe step".into(),
            })
            .clone();
        set_opt_input(&self.inputs.draft_title, draft.title, w, cx);
        set_opt_input(&self.inputs.draft_body, draft.body, w, cx);
        self.editing_draft = true;
        cx.notify();
    }

    pub(crate) fn copy_active_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.drafts.get(&self.active_slug) {
            let text = format!("{}\n\n{}", d.title.trim(), d.body.trim())
                .trim()
                .to_owned();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.ok_note("Copied reviewed draft to clipboard.", cx);
            }
        }
    }

    pub(crate) fn invalidate_in_flight(&mut self) {
        self.companion.cancel_guardian_clear();
        self.defend_picker_gen = self.defend_picker_gen.saturating_add(1);
        if let Some(req_id) = self.active_lookup_request_id.take() {
            regents_work::cancel_request(&req_id);
        }
        self.lookup_slot.cancel();
        self.busy_label = None;
    }

    fn abort_all_remote_ops(&mut self) {
        self.invalidate_in_flight();
        self.abort_account_and_orders();
        self.siwa_slot.cancel();
    }

    fn abort_account_and_orders(&mut self) {
        self.account_slot.cancel();
        self.orders_slot.cancel();
        self.account_poll_task = None;
        self.account_loading = false;
    }

    pub(crate) fn cancel_account_and_order_ops_for_tor(&mut self) {
        self.abort_account_and_orders();
        self.clear_pending_link();
    }

    fn clear_link_challenge(&mut self) {
        self.pending_device_link = None;
        self.pkce_qr_matrix = None;
    }

    fn clear_pending_link(&mut self) {
        self.clear_link_challenge();
        if matches!(self.account_state, PkceDeviceLinkState::Pending { .. }) {
            self.account_state = PkceDeviceLinkState::Disconnected;
        }
    }

    fn trigger_account_state_hydration(&mut self, force: bool, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || (!force && (self.account_loaded || self.account_loading)) {
            return;
        }
        let op_gen = self.account_slot.gen_id.saturating_add(1);
        self.account_slot.gen_id = op_gen;
        self.account_loading = true;
        let (data_dir, profile) = (self.service.data_dir(), sess.security_profile);
        spawn_bg_ui(
            cx,
            move || {
                (
                    load_readonly_account_state(&data_dir, profile),
                    load_readonly_siwa_agents_in(&data_dir),
                )
            },
            move |this, (acct, agents), cx| {
                if this.account_slot.gen_id != op_gen {
                    return;
                }
                this.account_loading = false;
                let now_sess = this.session.read(cx);
                if now_sess.locked {
                    return;
                }
                this.account_loaded = true;
                this.account_state = acct;
                let live = this.break_ui_mode(cx) == BreakUiMode::Normal;
                if live {
                    this.siwa_agents = agents;
                    this.selected_siwa_id = this.siwa_agents.first().map(|a| a.agent_id.clone());
                }
                if matches!(this.account_state, PkceDeviceLinkState::Connected { .. })
                    && !this.orders_auto_synced
                    && this.is_visible
                    && !this.regents_via_tor
                    && live
                    && regents_online_allowed(
                        now_sess.security_profile,
                        now_sess.offline_session_enforced,
                    )
                {
                    this.orders_auto_synced = true;
                    this.refresh_techtree_orders(cx);
                } else {
                    cx.notify();
                }
            },
        );
    }

    pub(crate) fn on_visibility_changed(
        &mut self,
        now_visible: bool,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) {
        if self.is_visible == now_visible {
            return;
        }
        self.is_visible = now_visible;
        if !now_visible {
            self.abort_all_remote_ops();
            self.pending_external_url = None;
            self.companion.pause();
        } else {
            self.on_session_changed(sess, cx);
            let now = chrono::Utc::now().timestamp();
            let inviting = self
                .companion
                .data
                .invite
                .as_mut()
                .is_some_and(|i| i.refresh_expiry(now));
            if !sess.locked
                && regents_online_allowed(sess.security_profile, sess.offline_session_enforced)
            {
                if inviting {
                    self.start_companion_invite_ticker(self.companion.gen_id, cx);
                }
                if self.companion.bridge.has_peer()
                    && (!self.companion.data.devices.is_empty()
                        || self.companion.data.paired_device.is_some())
                {
                    self.ensure_companion_callback_pump(cx);
                }
                if !self.regents_via_tor
                    && self
                        .pending_device_link
                        .as_ref()
                        .is_some_and(|p| now < p.expires_at_unix)
                {
                    self.start_pkce_poll_loop(self.account_slot.gen_id, cx);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_session_posture(&mut self, sess: &AppSession, cx: &App) -> bool {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let cur = PostureStamp::from_session(sess);
        let unlocked_transition = self.last_posture.locked && !sess.locked;
        let active_online = self.pending_external_url.is_some()
            || self.companion.needs_teardown(sess.locked)
            || self.pkce_qr_matrix.is_some()
            || self.pending_device_link.is_some()
            || self.account_slot.busy
            || self.orders_slot.busy
            || self.siwa_slot.busy
            || matches!(self.account_state, PkceDeviceLinkState::Pending { .. });
        let needs_close = (!online && active_online)
            || (sess.locked && (active_online || self.agents_modal_open || self.editing_draft));
        if cur == self.last_posture && !needs_close {
            return false;
        }
        self.abort_all_remote_ops();
        if !online || sess.locked {
            self.pending_external_url = None;
            self.pending_clear_secrets = true;
            self.clear_pending_link();
            self.companion.teardown();
            if sess.locked {
                self.agents_modal_open = false;
                self.editing_draft = false;
                self.account_loaded = false;
                self.orders_auto_synced = false;
                self.account_state = PkceDeviceLinkState::Disconnected;
                if self.break_ui_mode(cx) == BreakUiMode::Normal {
                    self.techtree_orders.clear();
                    self.siwa_agents.clear();
                    self.selected_siwa_id = None;
                }
            }
        } else if unlocked_transition {
            self.account_loaded = false;
            self.orders_auto_synced = false;
        }
        self.last_posture = cur;
        true
    }

    pub(crate) fn on_session_changed(&mut self, sess: &AppSession, cx: &mut Context<Self>) {
        let was_locked = self.last_posture.locked;
        let changed = self.sync_session_posture(sess, cx);
        if was_locked && !sess.locked {
            self.trigger_account_state_hydration(true, cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn select_slug(
        &mut self,
        slug: RegentsSlug,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_sub_route(Some(slug.slug()), None);
        self.selected_result_id = None;
        self.status_notice = None;
        self.error_notice = None;
        self.pending_clear_search = false;
        set_opt_input(&self.inputs.search, "", w, cx);
        cx.notify();
    }

    pub(crate) fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        cloak_ui_kit::BreakUiHarness::mode_for(&self.window_id, cx)
    }

    fn preview_mesh_peers(mode: BreakUiMode) -> Vec<MeshPeerItem> {
        if mode == BreakUiMode::WorstCase {
            vec![MeshPeerItem {
                id: "peer-stress-01".into(),
                name: "Aleksandra Workstation RTX-4090 (Stress Fixture)".into(),
                base_url: "https://gpu-rig.northwind-industries.tailnet.ts.net:9443".into(),
                spki_sha256_pin: "7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a"
                    .into(),
                ed25519_pubkey_hex:
                    "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b".into(),
                enabled: false,
            }]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn on_break_ui_mode_changed(&mut self, mode: BreakUiMode, cx: &mut Context<Self>) {
        self.abort_all_remote_ops();
        for &slug in RegentsSlug::ALL {
            self.results_by_slug
                .insert(slug, build_regents_results(slug, mode));
        }
        self.techtree_orders = preview_for_mode(mode, preview_techtree_orders);
        self.siwa_agents = match mode {
            BreakUiMode::Normal if !self.session.read(cx).locked => {
                load_readonly_siwa_agents(&self.service)
            }
            BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
            _ => preview_siwa_agents(),
        };
        self.selected_siwa_id = self.siwa_agents.first().map(|a| a.agent_id.clone());
        self.mesh_peers = Self::preview_mesh_peers(mode);
        self.selected_result_id = None;
        self.reset_scroll();
        self.ok_note(
            format!(
                "Regents BreakUI mode: {} (data boundary swap).",
                mode.label()
            ),
            cx,
        );
    }

    pub(crate) fn filtered_results(&self, mode: BreakUiMode) -> Vec<RegentsResultItem> {
        let by_lane =
            self.active_slug == RegentsSlug::Techtree && self.techtree_lane != "All lanes";
        let q = self.filter_query.to_ascii_lowercase();
        let tokens: Vec<_> = q.split_whitespace().collect();
        self.results_by_slug
            .get(&self.active_slug)
            .into_iter()
            .flatten()
            .filter(|i| {
                !by_lane
                    || i.lane.eq_ignore_ascii_case(self.techtree_lane)
                    || (mode == BreakUiMode::Normal && i.lane.is_empty())
            })
            .filter(|i| {
                tokens.is_empty() || {
                    let fields = [&i.title, &i.detail, &i.kind].map(|s| s.to_ascii_lowercase());
                    tokens
                        .iter()
                        .all(|&tok| fields.iter().any(|s| s.contains(tok)))
                }
            })
            .cloned()
            .collect()
    }

    pub(crate) fn total_slug_results(&self) -> usize {
        self.results_by_slug
            .get(&self.active_slug)
            .map_or(0, Vec::len)
    }

    pub(crate) fn selected_result(&self) -> Option<RegentsResultItem> {
        let id = self.selected_result_id.as_deref()?;
        self.results_by_slug
            .get(&self.active_slug)?
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }

    pub(crate) fn run_lookup(&mut self, op_label: &'static str, cx: &mut Context<Self>) {
        if !self.is_visible {
            return;
        }
        let Ok(snap) = self.service.snapshot() else {
            return self.fail("DesktopService snapshot failed.", cx);
        };
        if snap.locked {
            return self.fail("Unlock Cloak before running Regents lookups.", cx);
        }
        let slug = self.active_slug;
        let spec = slug.spec();
        if !spec.local_only_capable
            && !regents_online_allowed(snap.security_profile, snap.offline_session_enforced)
        {
            return self.fail(
                "Public Regents lookups are paused under Local only, Anonymous cloud, or Offline Session. \
                 Local identities, Defend records, and drafts stay available.",
                cx,
            );
        }
        self.invalidate_in_flight();
        if slug == RegentsSlug::Mobile {
            return self.refresh_companion_status(false, cx);
        }
        if slug == RegentsSlug::Gallery {
            return self.ok_note(
                "Select any Regents app tile to run a live read-only lookup.",
                cx,
            );
        }
        let wire = if op_label == "Inspect details" {
            let Some(sel) = self.selected_result() else {
                return self.fail("Select a result first before inspecting details.", cx);
            };
            let (Some(op), Some(inp)) = (sel.drill_op, sel.drill_input) else {
                return self.fail("This result has no deeper detail endpoint to fetch.", cx);
            };
            if op == "pair" {
                self.selected_siwa_id = Some(inp);
                self.agents_modal_open = true;
                return cx.notify();
            }
            if op == "status" {
                self.selected_siwa_id = Some(inp);
                return self.check_selected_siwa_status(cx);
            }
            (op, inp)
        } else {
            let op = match spec.alt_op {
                Some((alt, lbl)) if op_label == lbl => alt,
                _ => spec.primary_op,
            };
            let input = match (slug, op) {
                (RegentsSlug::Techtree, "experiments") => match self.techtree_lane {
                    "Skills" => "skills",
                    "Models" => "models",
                    "Environments" => "environments",
                    "Evals" => "evals",
                    _ => "",
                }
                .into(),
                (RegentsSlug::Keyfleet, "pulse") => {
                    let is_fleet = |r: &RegentsResultItem| r.drill_op.as_deref() == Some("pulse");
                    let id = self
                        .selected_result()
                        .filter(is_fleet)
                        .and_then(|r| r.drill_input)
                        .or_else(|| {
                            self.results_by_slug
                                .get(&slug)?
                                .iter()
                                .find(|r| is_fleet(r))?
                                .drill_input
                                .clone()
                        });
                    let Some(id) = id else {
                        return self.fail("Browse fleets first, then select a live fleet to read workspace activity.", cx);
                    };
                    id
                }
                (RegentsSlug::Patchbay, _) => {
                    let q = self.filter_query.trim();
                    if q.is_empty() {
                        return self.fail("Type a search query (1–120 chars) in the filter input below before searching Patchbay.", cx);
                    }
                    q.to_owned()
                }
                (RegentsSlug::Defend, _) => {
                    let Some(body) = nonblank(self.drafts.get(&slug).map(|d| d.body.as_str()))
                    else {
                        return self.pick_and_validate_defend_record(op_label, cx);
                    };
                    body.to_owned()
                }
                _ => String::new(),
            };
            (op.into(), input)
        };
        self.dispatch_regents_lookup(slug, op_label, wire, &snap, cx);
    }

    fn pick_and_validate_defend_record(&mut self, op_label: &'static str, cx: &mut Context<Self>) {
        self.defend_picker_gen = self.defend_picker_gen.saturating_add(1);
        let pgen = self.defend_picker_gen;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select a regents.repair-record.v1 JSON file (up to 256 KB)".into()),
        });
        self.busy_label = Some("Choosing repair record…".into());
        self.error_notice = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let Some(path) = rx
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut v| v.pop())
            else {
                let _ = weak.update(cx, |this, cx| {
                    if this.defend_picker_gen == pgen {
                        this.busy_label = None;
                        cx.notify();
                    }
                });
                return;
            };
            let read_res = cx
                .background_executor()
                .spawn(async move {
                    let bytes = read_bounded_regular_file_if_present(
                        &path,
                        MAX_DEFEND_RECORD_BYTES,
                        "repair-record",
                    )
                    .map_err(redacted_error)?
                    .ok_or_else(|| "Selected repair record file no longer exists.".to_owned())?;
                    String::from_utf8(bytes)
                        .map_err(|_| "Selected repair record file is not valid UTF-8.".to_owned())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.defend_picker_gen != pgen
                    || this.active_slug != RegentsSlug::Defend
                    || this.session.read(cx).locked
                {
                    return;
                }
                this.busy_label = None;
                match read_res {
                    Ok(json_text) => {
                        let Ok(snap) = this.service.snapshot() else {
                            return this.fail("DesktopService snapshot failed.", cx);
                        };
                        this.dispatch_regents_lookup(
                            RegentsSlug::Defend,
                            op_label,
                            ("defend".into(), json_text),
                            &snap,
                            cx,
                        );
                    }
                    Err(err) => this.fail(format!("Defend record read failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    fn dispatch_regents_lookup(
        &mut self,
        slug: RegentsSlug,
        op_label: &'static str,
        (op_wire, input_wire): (String, String),
        snap: &ServiceSnapshot,
        cx: &mut Context<Self>,
    ) {
        let (profile, offline, title) = (
            snap.security_profile,
            snap.offline_session_enforced,
            slug.spec().display_title,
        );
        let is_local = matches!(op_wire.as_str(), "identities" | "defend");
        let (data_dir, svc) = (self.service.data_dir(), self.service.clone());
        let via_tor = !is_local && self.regents_via_tor;
        let tor_proxy = discover_regents_tor_proxy(&data_dir, snap.tor_available);
        if via_tor && tor_proxy.is_none() {
            return self.fail(
                "Regents Tor routing is enabled, but no live managed Tor proxy is available \
                 (clearnet fallback blocked).",
                cx,
            );
        }
        let req_id = format!("reg-{}", uuid::Uuid::new_v4());
        let Ok(req) = serde_json::from_value::<regents_work::Request>(
            json!({ "op": op_wire, "input": input_wire, "requestId": req_id }),
        ) else {
            return self.fail("Could not encode Regents lookup request.", cx);
        };
        let lane_hint = self.techtree_lane;
        self.active_lookup_request_id = Some(req_id);
        self.busy_label = Some(format!("Loading {op_label}…"));
        self.error_notice = None;
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.lookup_slot,
            async move {
                regents_work::run(
                    profile,
                    offline,
                    via_tor,
                    tor_proxy.as_deref(),
                    req,
                    &data_dir,
                )
                .await
                .and_then(|reply| map_reply_to_items(slug, &op_wire, lane_hint, &reply))
            },
            move |this, _, res, cx| {
                if this.active_slug != slug {
                    return;
                }
                this.active_lookup_request_id = None;
                this.busy_label = None;
                if !this.session_allows_request(!is_local) {
                    return cx.notify();
                }
                let (items, ts) = match res {
                    Ok(r) => r,
                    Err(e) => {
                        return this.fail(
                            format!("{title} lookup stopped: {}", redact_diagnostic_text(&e)),
                            cx,
                        );
                    }
                };
                if slug == RegentsSlug::Siwa && this.break_ui_mode(cx) == BreakUiMode::Normal {
                    this.siwa_agents = load_readonly_siwa_agents(&this.service);
                    this.selected_siwa_id = this.siwa_agents.first().map(|a| a.agent_id.clone());
                }
                if op_label == "Inspect details"
                    && let Some(first) = items.first()
                {
                    this.selected_result_id = Some(first.id.clone());
                }
                let count = Format::plural(items.len(), "record", "records");
                this.results_by_slug.insert(slug, items);
                this.reset_scroll();
                this.ok_note(format!("{title}: loaded {count} ({op_label} · {ts})."), cx);
            },
        );
    }

    fn spawn_order_request<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        failure: &'static str,
        on_success: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let svc = self.service.clone();
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.orders_slot,
            work,
            move |this, _, res, cx| {
                if this.regents_via_tor || !this.session_allows_request(true) {
                    return cx.notify();
                }
                match res {
                    Ok(val) => on_success(this, val, cx),
                    Err(err) => {
                        let low = err.to_ascii_lowercase();
                        if low.contains("revoked") || low.contains("expired") {
                            this.account_state = PkceDeviceLinkState::Disconnected;
                            this.techtree_orders.clear();
                            this.orders_auto_synced = false;
                        }
                        this.fail(format!("{failure}: {err}"), cx);
                    }
                }
            },
        );
    }

    pub(crate) fn start_pkce_device_link(&mut self, cx: &mut Context<Self>) {
        if !self.require_account_ready(
            "Unlock Cloak before linking a Regents Account.",
            "Switch global Settings to Cloud allowed (with Offline Session off) to link an account.",
            None,
            cx,
        ) {
            return;
        }
        self.account_poll_task = None;
        self.pending_device_link = None;
        self.error_notice = None;
        let (data_dir, platform, svc) = (
            self.service.data_dir(),
            self.service.platform_capabilities().os,
            self.service.clone(),
        );
        let label = format!("Cloak Desktop ({platform})");
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.account_slot,
            async move {
                account_manager(&data_dir)?
                    .start_device_link(
                        SecurityProfile::PrivateCloud,
                        &label,
                        platform,
                        env!("CARGO_PKG_VERSION"),
                    )
                    .await
                    .map_err(redacted_error)
            },
            move |this, op_gen, res, cx| {
                if this.regents_via_tor || !this.session_allows_request(true) {
                    return cx.notify();
                }
                match res {
                    Ok(p) => {
                        this.pkce_qr_matrix = QrCard::encode(p.qr_url.as_bytes());
                        this.account_state = PkceDeviceLinkState::Pending {
                            link_id: p.link_id.clone(),
                            short_code: p.short_code.clone(),
                            qr_url: p.qr_url.clone(),
                            expires_at_unix: p.expires_at_unix,
                            poll_interval_secs: p.poll_interval_seconds,
                        };
                        let code = p.short_code.clone();
                        this.pending_device_link = Some(p);
                        this.start_pkce_poll_loop(op_gen, cx);
                        this.ok_note(
                            format!(
                                "Live PKCE device link ready (code {code}). \
                                 Approve on regents.sh or Regents Mobile."
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        this.fail_device_link(
                            format!("Could not start Regents Account link: {err}"),
                            cx,
                        );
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

    fn start_pkce_poll_loop(&mut self, op_gen: u64, cx: &mut Context<Self>) {
        if self.regents_via_tor {
            return;
        }
        let Some(pending) = self.pending_device_link.clone() else {
            return;
        };
        let poll_secs = pending.poll_interval_seconds.clamp(2, 15);
        let (data_dir, bridge, abort_slot) = (
            self.service.data_dir(),
            self.service.runtime_bridge().clone(),
            self.account_slot.abort.clone(),
        );
        self.account_poll_task = Some(cx.spawn(async move |weak, cx| {
            let Ok(mgr_raw) = cx
                .background_executor()
                .spawn(async move { account_manager(&data_dir) })
                .await
            else {
                let _ = weak.update(cx, |this, cx| {
                    if this.account_slot.gen_id == op_gen {
                        this.fail_device_link(
                            "Could not initialize Regents Account client for polling.",
                            cx,
                        );
                    }
                });
                return;
            };
            let mgr = Arc::new(mgr_raw);
            let mut errs = 0u8;
            loop {
                smol::Timer::after(Duration::from_secs(poll_secs)).await;
                if !weak
                    .update(cx, |this, cx| {
                        if this.account_slot.gen_id != op_gen
                            || !this.is_visible
                            || this.regents_via_tor
                            || !this.session_allows_request(true)
                        {
                            return false;
                        }
                        if chrono::Utc::now().timestamp() >= pending.expires_at_unix {
                            this.fail_device_link(
                                "PKCE device link expired — prepare a new link.",
                                cx,
                            );
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                let (m, p) = (Arc::clone(&mgr), pending.clone());
                let join = bridge.spawn(async move {
                    let st = m
                        .poll_device_link(SecurityProfile::PrivateCloud, &p)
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
                abort_slot.arm(move || ah.abort());
                let res = join.await;
                abort_slot.disarm();
                let Ok(res) = res else { break };
                if weak
                    .update(cx, |this, cx| {
                        if this.account_slot.gen_id != op_gen
                            || this.regents_via_tor
                            || !this.session_allows_request(true)
                        {
                            return true;
                        }
                        let error = match res {
                            Ok((DeviceLinkPollStatus::Pending { .. }, _)) => {
                                errs = 0;
                                return false;
                            }
                            Ok((DeviceLinkPollStatus::Approved { device_id, account }, exp)) => {
                                let label = format_account_label(&account);
                                let expires = exp.unwrap_or_else(|| {
                                    chrono::Utc::now().timestamp() + 30 * 86_400
                                });
                                this.clear_link_challenge();
                                this.account_state =
                                    connected_account(device_id, &account, label.clone(), expires);
                                this.account_loaded = true;
                                this.orders_auto_synced = true;
                                this.ok_note(format!("Connected Regents Account ({label})."), cx);
                                this.refresh_techtree_orders(cx);
                                return true;
                            }
                            Ok((DeviceLinkPollStatus::Denied, _)) => {
                                "Regents Account link request was denied.".into()
                            }
                            Ok((
                                DeviceLinkPollStatus::Expired | DeviceLinkPollStatus::Consumed,
                                _,
                            )) => "Regents Account link expired or was already used.".into(),
                            Err(err) => {
                                errs = errs.saturating_add(1);
                                if errs < 3 {
                                    this.fail(format!("Account poll retry ({errs}/3): {err}"), cx);
                                    return false;
                                }
                                format!("Account poll stopped after 3 errors: {err}")
                            }
                        };
                        this.fail_device_link(error, cx);
                        true
                    })
                    .unwrap_or(true)
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn cancel_pkce_device_link(&mut self, cx: &mut Context<Self>) {
        self.account_slot.cancel();
        self.account_poll_task = None;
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
        self.orders_slot.cancel();
        self.account_poll_task = None;
        self.clear_link_challenge();
        let (data_dir, svc) = (self.service.data_dir(), self.service.clone());
        let profile = if snap.offline_session_enforced || self.regents_via_tor {
            SecurityProfile::LocalOnly
        } else {
            snap.security_profile
        };
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.account_slot,
            async move {
                account_manager(&data_dir)?
                    .disconnect(profile)
                    .await
                    .map_err(redacted_error)
            },
            move |this, _, res, cx| match res {
                Ok(revoked) => {
                    this.account_state = PkceDeviceLinkState::Disconnected;
                    this.orders_auto_synced = false;
                    if this.break_ui_mode(cx) == BreakUiMode::Normal {
                        this.techtree_orders.clear();
                    }
                    this.ok_note(
                        Format::pick(
                            revoked,
                            "Disconnected Regents Account and revoked remote device token.",
                            "Cleared local Regents Account session token.",
                        ),
                        cx,
                    );
                }
                Err(err) => this.fail(format!("Disconnect failed: {err}"), cx),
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
        let data_dir = self.service.data_dir();
        self.spawn_order_request(
            async move {
                let orders = account_manager(&data_dir)?
                    .fetch_techtree_orders(SecurityProfile::PrivateCloud)
                    .await
                    .map_err(redacted_error)?;
                Ok(orders
                    .into_iter()
                    .map(map_techtree_order)
                    .collect::<Vec<_>>())
            },
            "Could not fetch Techtree orders",
            |this, orders, cx| {
                let count = Format::plural(orders.len(), "order", "orders");
                this.techtree_orders = orders;
                this.orders_auto_synced = true;
                this.ok_note(format!("Synced {count} from Regents Techtree."), cx);
            },
            cx,
        );
    }

    pub(crate) fn verify_and_download_techtree_order(
        &mut self,
        order_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.require_account_ready(
            "Unlock Cloak before downloading Techtree packages.",
            "Techtree package downloads are blocked under Local only, \
             Anonymous cloud, or Offline Session.",
            Some("Connect a Regents Account before downloading packages."),
            cx,
        ) {
            return;
        }
        let Some(order) = self
            .techtree_orders
            .iter()
            .find(|o| o.id == order_id)
            .cloned()
        else {
            return;
        };
        let (oid, data_dir) = (order.id.clone(), self.service.data_dir());
        let dest_dir = data_dir.join("techtree-downloads");
        if let Err(err) = reject_symlink_path(&dest_dir) {
            return self.fail(
                format!(
                    "Refusing symlinked download folder: {}",
                    redacted_error(err)
                ),
                cx,
            );
        }
        self.spawn_order_request(
            async move {
                account_manager(&data_dir)?
                    .download_techtree_order_package(
                        SecurityProfile::PrivateCloud,
                        &order.id,
                        order.package_sha256.as_deref(),
                        order.package_filename.as_deref(),
                        &dest_dir,
                    )
                    .await
                    .map_err(redacted_error)
            },
            "Techtree package download failed",
            move |this, dl, cx| {
                if let Some(item) = this.techtree_orders.iter_mut().find(|o| o.id == oid) {
                    item.verified_saved_path = Some(dl.saved_path.clone());
                    item.package_sha256 = Some(dl.sha256.clone());
                }
                this.ok_note(
                    format!(
                        "Downloaded & SHA-256 verified {} ({}, {}…) -> {}",
                        dl.filename,
                        Format::plural(dl.size_bytes, "byte", "bytes"),
                        &dl.sha256[..12.min(dl.sha256.len())],
                        dl.saved_path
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
        let clean = cloak_core::PrivacyShield::strip_invisible_smuggling_chars(&read_opt_input(
            &self.inputs.siwa_name,
            cx,
        ))
        .trim()
        .to_owned();
        if clean.is_empty() || clean.chars().count() > 80 {
            return self.fail("Enter an agent name between 1 and 80 characters.", cx);
        }
        if !cloak_core::PrivacyShield::detect_secrets(&clean).is_empty() {
            return self.fail("Agent name contains secret-like text and was blocked.", cx);
        }
        set_opt_input(&self.inputs.siwa_name, "", w, cx);
        self.run_siwa_request(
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
                Format::pick(
                    snap.locked,
                    "Unlock Cloak before pairing a SIWA identity.",
                    "Pairing requires Cloud allowed with Offline Session off.",
                ),
                cx,
            );
        }
        let code = read_opt_input(&self.inputs.siwa_code, cx).trim().to_owned();
        if code.is_empty() {
            return self.fail("Enter a one-time pairing code from Regents Web.", cx);
        }
        set_opt_input(&self.inputs.siwa_code, "", w, cx);
        self.run_selected_siwa(&snap, Some(code), cx);
    }

    pub(crate) fn check_selected_siwa_status(&mut self, cx: &mut Context<Self>) {
        if !self.require_online_unlocked(
            "Unlock Cloak before checking remote SIWA status.",
            "Remote SIWA status check requires Cloud allowed with Offline Session off.",
            cx,
        ) {
            return;
        }
        if let Ok(snap) = self.service.snapshot() {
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
                Format::pick(
                    code.is_some(),
                    "Select a local SIWA identity first.",
                    "Select a SIWA identity first.",
                ),
                cx,
            );
        };
        let Ok(input) = uuid::Uuid::parse_str(id) else {
            return self.fail(
                "Selected SIWA identity is a preview item; select a persisted local identity.",
                cx,
            );
        };
        let req = match code {
            Some(code) => AgentRequest::Pair { input, code },
            None => AgentRequest::Status { input },
        };
        self.run_siwa_request(
            req,
            (
                snap.security_profile,
                snap.offline_session_enforced,
                snap.tor_available,
            ),
            cx,
        );
    }

    fn run_siwa_request(
        &mut self,
        request: AgentRequest,
        (profile, offline, tor_available): (SecurityProfile, bool, bool),
        cx: &mut Context<Self>,
    ) {
        let (data_dir, svc) = (self.service.data_dir(), self.service.clone());
        let (created_name, failure) = match &request {
            AgentRequest::Create { input } => {
                (Some(input.clone()), "Could not create SIWA identity")
            }
            AgentRequest::Pair { .. } => (None, "SIWA pairing failed"),
            AgentRequest::Status { .. } => (None, "SIWA status check failed"),
        };
        let (local, status) = (
            created_name.is_some(),
            matches!(request, AgentRequest::Status { .. }),
        );
        let via_tor = !local && self.regents_via_tor;
        let tor_proxy = (!local)
            .then(|| discover_regents_tor_proxy(&data_dir, tor_available))
            .flatten();
        if via_tor && tor_proxy.is_none() {
            let act = Format::pick(status, "status check", "SIWA pairing");
            return self.fail(
                format!("Regents Tor routing is enabled, but Tor is stopped; {act} blocked."),
                cx,
            );
        }
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.siwa_slot,
            async move {
                let reply = regents_work::agent(
                    profile,
                    offline,
                    via_tor,
                    tor_proxy.as_deref(),
                    request,
                    &data_dir,
                )
                .await?;
                if !status {
                    return Ok::<_, String>(None);
                }
                let val = serde_json::to_value(&reply).map_err(|e| e.to_string())?;
                let field = |k: &str| val.pointer(k).and_then(Value::as_str);
                Ok(Some(format!(
                    "{}: {} (RFC 9421 verified against regents.sh).",
                    field("/items/0/title").unwrap_or("SIWA identity"),
                    field("/items/0/kind").unwrap_or("Checked")
                )))
            },
            move |this, _, res, cx| {
                let allowed = if local {
                    !this.session.read(cx).locked
                } else {
                    this.session_allows_request(true)
                };
                if !allowed {
                    return cx.notify();
                }
                let status_note = match res {
                    Ok(n) => n,
                    Err(e) => {
                        return this.fail(format!("{failure}: {}", redact_diagnostic_text(&e)), cx);
                    }
                };
                this.siwa_agents = load_readonly_siwa_agents(&this.service);
                let note = if let Some(name) = created_name {
                    this.selected_siwa_id = this
                        .siwa_agents
                        .iter()
                        .rev()
                        .find(|a| a.name == name)
                        .or_else(|| this.siwa_agents.first())
                        .map(|a| a.agent_id.clone());
                    format!("Created & persisted local SIWA identity '{name}' in SecretStore.")
                } else {
                    status_note.unwrap_or_else(|| {
                        "Paired SIWA identity with Regents via RFC 9421 signed handshake \
                         (one-time code cleared)."
                            .into()
                    })
                };
                this.ok_note(note, cx);
            },
        );
    }

    pub(crate) fn unpair_mesh_peer(&mut self, peer_id: &str, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self.fail("Unlock Cloak before modifying Cloak Mesh peers.", cx);
        }
        self.mesh_peers.retain(|p| p.id != peer_id);
        self.ok_note(format!("Removed Cloak Mesh peer '{peer_id}'."), cx);
    }

    pub(crate) fn open_sphere(
        &mut self,
        sphere: CloakSphere,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| ws.select_sphere(sphere, w, cx));
        }
    }

    pub(crate) fn open_ask_in_local_chat(&mut self, prompt: String, cx: &mut Context<Self>) {
        if !self.session_allows_request(false) {
            return;
        }
        self.staged_ask_prompt = Some(prompt);
        self.ok_note(
            "Prompt staged for Local Chat (active Chat thread untouched).",
            cx,
        );
    }
}
