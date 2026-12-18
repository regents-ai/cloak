//! State machine for `RegentsWorkbenchView`:
//! - Zero fabricated `Normal`-mode results, orders, SIWA identities, companion invites, or Aztec handoffs
//! - Service-owned `cloak-handoff` bridge with per-window requests and QR codes.
//!   Lock and policy changes stop the helper and clear the view.
//! - Side-effect-free read-only SIWA identity inspection, typed `apply_sub_route`,
//!   explicit `is_visible` pause/resume lifecycle & `cloak_core::regents_account::generate_pkce_pair()`.

use super::handoff_bridge::{
    CompanionInvite, CompanionItem, CompanionPairedDevice, CompanionStatusOutcome, HandoffBridge,
    HandoffWireStatus,
};
use super::schema::{
    AZTEC_PREVIEW_STUB_ENABLED, AztecCompanionSummary, AztecFiatCurrency, AztecHandoffQRCodec,
    AztecZkTlsAction, AztecZkTlsHandoffSession, AztecZkTlsScheme, AztecZkTlsStatus,
    CLOAK_HANDOFF_DEFAULT_PORT, MAX_AZTEC_NULLIFIERS_PER_NET, MAX_AZTEC_SESSIONS, MeshPeerItem,
    PkceDeviceLinkState, REGENTS_PRODUCTS, RegentsLocalDraft, RegentsResultItem, RegentsSlug,
    SiwaAgentIdentity, TechtreeOrderItem, build_regents_results, preview_aztec_zktls_sessions,
    preview_siwa_agents, preview_techtree_orders, regents_online_allowed, sha256_prefixed,
};
use crate::state::{AppSession, CloakSphere, HostReadOnlyStore};
use crate::workspace::WorkspaceWindow;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::regents_account::{
    DeviceLinkPollStatus, PendingDeviceLink, RegentsAccountManager, RegentsAccountSummary,
    RegentsTechtreeOrder,
};
use cloak_core::regents_work::{self, AgentRequest};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::siwa_identity::SiwaAgentStatus;
use cloak_core::storage::{SecretStore, read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_ui_kit::{BreakUiMode, QrMatrix, capped_input, encode_qr, human_plural, pick};
use gpui_kit::component::{
    VirtualListScrollHandle,
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const MAX_REGENTS_STATE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DEFEND_RECORD_BYTES: u64 = 256 * 1024;
const REGENTS_ACCOUNT_TOR_BLOCK_MSG: &str = "Regents Account & Techtree order sync uses direct \
    HTTPS and does not support Tor yet. Turn off 'Route Regents lookups & SIWA over Tor' to \
    continue (zero clearnet bypass).";

pub(crate) type RegentsAbortSlot = crate::state::AbortSlot;

use cloak_desktop_service::discover_managed_tor_endpoint_in as discover_regents_tor_proxy;

fn advance_generation(generation: &mut u64) -> u64 {
    *generation = generation.saturating_add(1);
    *generation
}

fn request_allowed(snap: &ServiceSnapshot, require_online: bool) -> bool {
    !snap.locked
        && (!require_online
            || regents_online_allowed(snap.security_profile, snap.offline_session_enforced))
}

fn account_manager(dir: &Path) -> Result<RegentsAccountManager, String> {
    RegentsAccountManager::new(dir, SecretStore::new(dir))
        .map_err(|e| redact_diagnostic_text(&e.to_string()))
}

fn nonblank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn format_account_label(account: &RegentsAccountSummary) -> String {
    if let Some(handle) = nonblank(account.handle.as_deref()) {
        return format!("@{handle}");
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
    let sealed_path = data_dir.join("regents-account.sealed");
    if !read_bounded_regular_file_if_present(
        &sealed_path,
        MAX_REGENTS_STATE_BYTES,
        "regents-account",
    )
    .is_ok_and(|v| v.is_some())
    {
        return PkceDeviceLinkState::Disconnected;
    }
    let Some(status) = account_manager(data_dir)
        .ok()
        .and_then(|manager| manager.status(profile).ok())
        .filter(|status| status.connected)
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

fn map_techtree_order(order: RegentsTechtreeOrder) -> TechtreeOrderItem {
    let rail = match order.payment_rail.as_deref() {
        Some("tempo_mpp") => "Tempo MPP",
        Some("base_x402") => "Base x402",
        Some(other) => other,
        None => "Regents Order",
    };
    let verdict = match (&order.verdict, &order.stage, order.progress_percent) {
        (Some(v), _, _) if !v.trim().is_empty() => format!("{} · {}", order.state, v),
        (_, Some(st), Some(pct)) => format!("{st} ({pct}%)"),
        (_, Some(st), None) => st.clone(),
        _ => order.state,
    };
    TechtreeOrderItem {
        id: order.id,
        title: order.title,
        payment_rail: rail.to_owned(),
        verdict,
        package_ready: order.package_ready,
        package_filename: order.package_filename,
        package_sha256: order.package_sha256,
        verified_saved_path: None,
    }
}

fn techtree_lane_wire(lane: &str) -> &'static str {
    match lane {
        "Skills" => "skills",
        "Models" => "models",
        "Environments" => "environments",
        "Evals" => "evals",
        _ => "",
    }
}

fn map_reply_to_items(
    slug: RegentsSlug,
    op_wire: &str,
    lane_hint: &str,
    reply: &regents_work::Reply,
) -> Result<(Vec<RegentsResultItem>, String), String> {
    let val = serde_json::to_value(reply).map_err(|e| format!("Failed encoding reply: {e}"))?;
    let updated = val.get("updated").and_then(Value::as_str).unwrap_or("Live");
    let short_ts = chrono::DateTime::parse_from_rfc3339(updated)
        .map(|dt| dt.format("%H:%M UTC").to_string())
        .unwrap_or_else(|_| "Live".into());
    let arr = val
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "Regents reply missing items array.".to_owned())?;
    let lane =
        if slug == RegentsSlug::Techtree && op_wire == "experiments" && lane_hint != "All lanes" {
            lane_hint
        } else {
            ""
        };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, row) in arr.iter().enumerate() {
        let s = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").trim();
        let op = s("op");
        let input = s("input");
        let id = if !input.is_empty() {
            format!("{}-{}-{}", slug.slug(), idx + 1, input)
        } else {
            format!("{}-live-{}", slug.slug(), idx + 1)
        };
        out.push(RegentsResultItem {
            id,
            kind: s("kind").to_owned(),
            lane: lane.to_owned(),
            title: s("title").to_owned(),
            detail: s("detail").to_owned(),
            url: s("url").to_owned(),
            drill_op: (!op.is_empty()).then(|| op.to_owned()),
            drill_input: (!input.is_empty()).then(|| input.to_owned()),
            updated_label: short_ts.clone(),
        });
    }
    Ok((out, short_ts))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RegentsAsyncToken {
    pub generation: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GuardianStatus {
    Unknown,
    Empty,
    Staged,
    ConfirmClear,
}

pub(crate) struct CompanionUiState {
    pub bridge: Arc<HandoffBridge>,
    pub gen_id: u64,
    pub available: bool,
    pub fingerprint: Option<String>,
    pub paired_device: Option<String>,
    pub devices: Vec<CompanionPairedDevice>,
    pub inbox: Vec<CompanionItem>,
    pub approvals: Vec<CompanionItem>,
    pub guardian: GuardianStatus,
    revoked: BTreeSet<String>,
    cancelled: BTreeSet<String>,
    pub pending_device: Option<String>,
    pub pending_request_id: Option<String>,
    pub invite: Option<CompanionInvite>,
    pub invite_generation: u64,
    invite_deadline: Option<i64>,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    pub task: Option<Task<()>>,
    task_requires_online: bool,
    pub poll_task: Option<Task<()>>,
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
            let bridge = &view.companion.bridge;
            bridge
                .fixture_peer
                .get_or_init(|| (fingerprint.to_owned(), Box::new(exchange)));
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
        let bridge = service.phone_companion(HandoffBridge::new);
        Self {
            available: bridge.available(),
            bridge,
            gen_id: 1,
            fingerprint: None,
            paired_device: None,
            devices: Vec::new(),
            inbox: Vec::new(),
            approvals: Vec::new(),
            guardian: GuardianStatus::Unknown,
            revoked: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            pending_device: None,
            pending_request_id: None,
            invite: None,
            invite_generation: 0,
            invite_deadline: None,
            lan_origin: None,
            tailscale_origin: None,
            busy: None,
            error: None,
            task: None,
            task_requires_online: false,
            poll_task: None,
        }
    }

    fn needs_teardown(&self, locked: bool) -> bool {
        self.invite.is_some()
            || self.pending_device.is_some()
            // An offline redraw must not cancel local removal before its first poll.
            || ((locked || self.task_requires_online) && (self.busy.is_some() || self.task.is_some()))
            || self.poll_task.is_some()
    }

    pub(super) fn cancel_guardian_clear(&mut self) {
        if self.guardian == GuardianStatus::ConfirmClear {
            self.guardian = GuardianStatus::Staged;
        }
    }

    fn pause(&mut self) {
        self.cancel_guardian_clear();
        advance_generation(&mut self.gen_id);
        self.task = None;
        self.poll_task = None;
        self.busy = None;
    }

    fn clear_view(&mut self) {
        self.pause();
        self.invite = None;
        self.invite_deadline = None;
        self.error = None;
        self.apply_wire(HandoffWireStatus::default(), 0);
        self.guardian = GuardianStatus::Unknown;
        self.lan_origin = None;
        self.fingerprint = None;
        self.tailscale_origin = None;
    }

    fn teardown(&mut self) {
        self.clear_view();
        self.bridge.shutdown_async();
    }

    fn apply_wire(&mut self, mut wire: HandoffWireStatus, invite_generation: u64) {
        if self.invite_generation != invite_generation {
            self.invite = None;
            self.invite_deadline = None;
            self.invite_generation = invite_generation;
        }
        // A delayed snapshot can still contain a device or request the helper already removed.
        let id = wire.request_id.as_deref().unwrap_or_default();
        let legacy = wire
            .name
            .filter(|_| wire.devices.is_empty() && !self.revoked.contains(id));
        wire.devices.retain(|d| !self.revoked.contains(&d.id));
        self.paired_device = wire.devices.first().map(|d| d.name.clone()).or(legacy);
        self.devices = wire.devices;
        self.inbox = wire.inbox;
        wire.approvals
            .retain(|a| a.status == "pending" && !self.cancelled.contains(&a.id));
        self.approvals = wire.approvals;
        // Scanning hides the QR, but the helper gives the request the same deadline.
        self.pending_device = wire.pending.filter(|_| {
            self.invite_deadline
                .is_none_or(|end| chrono::Utc::now().timestamp() < end)
        });
        self.pending_request_id = self.pending_device.as_ref().and(wire.request_id);
        if let Some(ts) = wire.tailscale_origin.filter(|s| !s.trim().is_empty()) {
            self.tailscale_origin = Some(ts);
        }
        if !wire.has_guardian_bundle {
            self.guardian = GuardianStatus::Empty;
        } else if self.guardian != GuardianStatus::ConfirmClear {
            self.guardian = GuardianStatus::Staged;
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
    pub(crate) pending_device_link: Option<PendingDeviceLink>,
    pub(crate) pkce_qr_matrix: Option<Arc<QrMatrix>>,
    pub(crate) regents_via_tor: bool,
    pub(crate) account_busy: bool,
    pub(crate) orders_busy: bool,
    pub(crate) siwa_busy: bool,
    pub(crate) account_gen: u64,
    pub(crate) orders_gen: u64,
    pub(crate) siwa_gen: u64,
    pub(crate) active_lookup_request_id: Option<String>,
    pub(crate) lookup_abort: RegentsAbortSlot,
    pub(crate) account_abort: RegentsAbortSlot,
    pub(crate) orders_abort: RegentsAbortSlot,
    pub(crate) siwa_abort: RegentsAbortSlot,
    pub(crate) account_poll_task: Option<Task<()>>,
    pub(crate) techtree_orders: Vec<TechtreeOrderItem>,
    pub(crate) agents_modal_open: bool,
    pub(crate) siwa_agents: Vec<SiwaAgentIdentity>,
    pub(crate) selected_siwa_id: Option<String>,
    pub(crate) companion: CompanionUiState,
    pub(crate) mesh_peers: Vec<MeshPeerItem>,
    pub(crate) aztec_handoffs: Vec<AztecZkTlsHandoffSession>,
    pub(crate) expanded_aztec_qr: Option<(String, Arc<QrMatrix>)>,
    pub(crate) staged_aztec_ids: BTreeSet<String>,
    pub(crate) spent_nullifiers: BTreeSet<(String, String)>,
    pub(crate) busy_label: Option<String>,
    pub(crate) status_notice: Option<String>,
    pub(crate) error_notice: Option<String>,
    pub(crate) token: RegentsAsyncToken,
    pub(crate) last_profile: SecurityProfile,
    pub(crate) last_offline: bool,
    pub(crate) last_policy_epoch: u64,
    pub(crate) last_service_generation: u64,
    pub(crate) last_tor_available: bool,
    pub(crate) last_locked: bool,
    pub(crate) account_loaded: bool,
    pub(crate) account_loading: bool,
    pub(crate) orders_auto_synced: bool,
    pub(crate) defend_picker_gen: u64,
    pub(crate) pending_clear_secrets: bool,
    pub(crate) pending_clear_search: bool,
    pub(crate) scroll_handle: VirtualListScrollHandle,
    pub(crate) search_input: Option<Entity<InputState>>,
    pub(crate) draft_title_input: Option<Entity<InputState>>,
    pub(crate) draft_body_input: Option<Entity<InputState>>,
    pub(crate) siwa_name_input: Option<Entity<InputState>>,
    pub(crate) siwa_code_input: Option<Entity<InputState>>,
    pub(crate) mounted_window_id: Option<WindowId>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl Drop for RegentsWorkbenchView {
    fn drop(&mut self) {
        self.abort_all_remote_ops();
        self.pending_device_link = None;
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

/// Strictly side-effect-free read of real local SIWA identities (empty on blank profile dir).
fn load_readonly_siwa_agents_in(data_dir: &Path) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(cloak_desktop_service::list_readonly_siwa_identities_in(
        data_dir,
        MAX_REGENTS_STATE_BYTES,
    ))
}

fn load_readonly_siwa_agents(service: &DesktopService) -> Vec<SiwaAgentIdentity> {
    map_siwa_records(service.list_readonly_siwa_identities(MAX_REGENTS_STATE_BYTES))
}

fn now_rfc3339(dt: chrono::DateTime<chrono::Utc>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn preview_for_mode<T>(mode: BreakUiMode, build: fn() -> Vec<T>) -> Vec<T> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => build().into_iter().take(1).collect(),
        BreakUiMode::WorstCase | BreakUiMode::Huge => build(),
    }
}

fn aztec_nullifier_error(
    spent: &BTreeSet<(String, String)>,
    key: &(String, String),
) -> Option<&'static str> {
    if spent.contains(key) {
        return Some("Replay refused: zkTLS nullifier already spent.");
    }
    let count = spent
        .iter()
        .filter(|(network, _)| network == &key.0)
        .count();
    (count >= MAX_AZTEC_NULLIFIERS_PER_NET)
        .then_some("Anti-replay nullifier log is full; refusing new proofs without eviction.")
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
        let init_mode = cloak_ui_kit::break_ui_mode_for(&window_id, cx);
        let results_by_slug = REGENTS_PRODUCTS
            .iter()
            .map(|spec| (spec.slug, build_regents_results(spec.slug, init_mode)))
            .collect();
        let techtree_orders = preview_for_mode(init_mode, preview_techtree_orders);
        let aztec_handoffs = preview_for_mode(init_mode, preview_aztec_zktls_sessions);
        let siwa_agents = preview_for_mode(init_mode, preview_siwa_agents);
        let selected_siwa_id = siwa_agents.first().map(|a| a.agent_id.clone());
        let account_state = PkceDeviceLinkState::Disconnected;
        let companion = CompanionUiState::new(&service);
        let ws_id = workspace.entity_id();
        let sess_sub = cx.observe(&session, |this, s, cx| {
            let snap = s.read(cx).clone();
            this.on_session_changed(&snap, cx);
        });
        let ws_sub = cx.observe(&workspace, |this, w, cx| {
            let ws = w.read(cx);
            let now_vis = ws.active_sphere == CloakSphere::Regents && !ws.help_open;
            let snap = this.session.read(cx).clone();
            this.on_visibility_changed(now_vis, &snap, cx);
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
            account_state,
            pending_device_link: None,
            pkce_qr_matrix: None,
            regents_via_tor: false,
            account_busy: false,
            orders_busy: false,
            siwa_busy: false,
            account_gen: 1,
            orders_gen: 1,
            siwa_gen: 1,
            active_lookup_request_id: None,
            lookup_abort: RegentsAbortSlot::default(),
            account_abort: RegentsAbortSlot::default(),
            orders_abort: RegentsAbortSlot::default(),
            siwa_abort: RegentsAbortSlot::default(),
            account_poll_task: None,
            techtree_orders,
            agents_modal_open: false,
            siwa_agents,
            selected_siwa_id,
            companion,
            mesh_peers: Self::preview_mesh_peers(init_mode),
            aztec_handoffs,
            expanded_aztec_qr: None,
            staged_aztec_ids: BTreeSet::new(),
            spent_nullifiers: BTreeSet::new(),
            busy_label: None,
            status_notice: None,
            error_notice: None,
            token: RegentsAsyncToken {
                generation: 1,
                revision: 1,
            },
            last_profile: initial_sess.security_profile,
            last_offline: initial_sess.offline_session_enforced,
            last_policy_epoch: initial_sess.policy_epoch,
            last_service_generation: initial_sess.service_generation,
            last_tor_available: initial_sess.tor_available,
            last_locked: initial_sess.locked,
            account_loaded: false,
            account_loading: false,
            orders_auto_synced: false,
            defend_picker_gen: 1,
            pending_clear_secrets: false,
            pending_clear_search: false,
            scroll_handle: VirtualListScrollHandle::new(),
            search_input: None,
            draft_title_input: None,
            draft_body_input: None,
            siwa_name_input: None,
            siwa_code_input: None,
            mounted_window_id: None,
            _subscriptions: vec![sess_sub, ws_sub],
        }
    }

    fn set_input(
        slot: &Option<Entity<InputState>>,
        val: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(inp) = slot {
            inp.update(cx, |s, cx| s.set_value(val, window, cx));
        }
    }

    fn read_input(slot: &Option<Entity<InputState>>, cx: &App) -> String {
        slot.as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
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
            self.fail(pick(snap.locked, locked_msg, offline_msg), cx);
        }
        allowed
    }

    fn session_allows_request(&self, require_online: bool) -> bool {
        self.service
            .snapshot()
            .is_ok_and(|snap| request_allowed(&snap, require_online))
    }

    fn spawn_companion_op<T: Send + 'static>(
        &mut self,
        busy_label: &'static str,
        require_online: bool,
        work: impl FnOnce(Arc<HandoffBridge>, u64) -> Result<T, String> + Send + 'static,
        on_done: impl FnOnce(&mut Self, u64, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let op_gen = advance_generation(&mut self.companion.gen_id);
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
                    Ok(value) => on_done(this, op_gen, value, cx),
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
        let invite_generation = self.companion.invite_generation;
        self.spawn_companion_op(
            busy_label,
            true,
            move |bridge, expected_epoch| -> Result<CompanionStatusOutcome, String> {
                if let Some(cmd) = &pre_cmd {
                    let pending = (cmd["command"] == "approve"
                        || (cmd["command"] == "revoke" && cmd["id"] == "pending"))
                        .then_some(invite_generation);
                    bridge.exchange_at_epoch(expected_epoch, cmd, spawn_if_missing, pending)?;
                }
                let lan = bridge.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT);
                let fp = bridge.fingerprint(false).ok();
                let (wire, invite_generation) = if spawn_if_missing || bridge.has_peer() {
                    let (raw, generation) = bridge.exchange_at_epoch(
                        expected_epoch,
                        &json!({ "command": "status", "policyEpoch": policy_epoch }),
                        spawn_if_missing,
                        None,
                    )?;
                    let wire = serde_json::from_value::<HandoffWireStatus>(raw)
                        .map_err(|e| format!("Invalid companion status payload: {e}"))?;
                    (wire, generation)
                } else {
                    (HandoffWireStatus::default(), 0)
                };
                Ok(CompanionStatusOutcome {
                    action: pre_cmd,
                    lan_origin: lan,
                    fingerprint: fp,
                    invite_generation,
                    wire,
                })
            },
            move |this, _, out, cx| {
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
                this.companion.lan_origin = out.lan_origin;
                if out.fingerprint.is_some() {
                    this.companion.fingerprint = out.fingerprint;
                }
                let inviting = out.wire.inviting;
                this.companion.apply_wire(out.wire, out.invite_generation);
                if this.companion.pending_device.is_some() || !inviting {
                    this.companion.invite = None;
                    this.companion.poll_task = None;
                }
                this.sync_companion_activity(chrono::Utc::now().timestamp(), cx);
                this.ok_note(ok_msg, cx);
            },
            cx,
        );
    }

    pub(super) fn refresh_companion_status(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = self.live_snapshot(cx) else {
            return;
        };
        if !request_allowed(&snap, true) {
            self.companion.teardown();
            self.companion.error = Some(if snap.locked {
                "Unlock Cloak to inspect Phone Companion.".into()
            } else {
                "Phone Companion requires All modes with Offline Session off.".into()
            });
            return cx.notify();
        }
        self.companion.available = self.companion.bridge.available();
        if !self.companion.available {
            self.companion.teardown();
            self.companion.error = None;
            return cx.notify();
        }
        self.spawn_companion_status_cmd(
            "Checking companion…",
            None,
            self.companion.bridge.has_persisted_pairing(),
            snap.policy_epoch,
            "Phone Companion status refreshed.",
            cx,
        );
    }

    pub(crate) fn start_companion_pairing_invite(&mut self, cx: &mut Context<Self>) {
        if !self.require_online_unlocked(
            "Unlock Cloak before creating a Phone Companion pairing QR.",
            "Choose All modes in Settings and turn off Offline Session to pair a phone.",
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
        self.companion.poll_task = None;
        self.companion.invite = None;
        self.companion.pending_device = None;
        self.companion.pending_request_id = None;
        let saved_ts = self.companion.tailscale_origin.clone();
        self.spawn_companion_op(
            "Starting cloak-handoff & generating 5m QR…",
            true,
            move |bridge, expected_epoch| -> Result<(CompanionInvite, String, u64), String> {
                let lan = bridge.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT);
                let ts = saved_ts.or_else(|| bridge.saved_tailscale_origin());
                if lan.is_none() && ts.is_none() {
                    return Err("Connect to Wi-Fi / LAN (or configure an HTTPS Tailscale address) before generating a pairing QR.".into());
                }
                if bridge.current_epoch() != expected_epoch {
                    return Err("Phone Companion session changed before generating pairing QR.".into());
                }
                let fp = bridge.fingerprint(true)?;
                let mut cmd = json!({ "command": "invite", "fingerprint": fp });
                if let Some(ref u) = lan {
                    cmd["lan"] = Value::String(u.clone());
                }
                if let Some(ref u) = ts {
                    cmd["server"] = Value::String(u.clone());
                }
                let (raw, generation) = bridge.exchange_at_epoch(expected_epoch, &cmd, true, None)?;
                let str_field = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_owned);
                let url = nonblank(raw.get("url").and_then(Value::as_str)).map(str::to_owned)
                    .ok_or_else(|| "Pairing URL missing from `cloak-handoff` response.".to_owned())?;
                let qr = encode_qr(url.as_bytes())
                    .ok_or_else(|| "Pairing URL from `cloak-handoff` exceeded scannable QR capacity.".to_owned())?;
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
                        spki_pin: str_field("spkiPin"),
                        lan_origin: str_field("lan").or(lan),
                        tailscale_origin: str_field("server").or(ts),
                        expires_at_unix: exp,
                    },
                    fp,
                    generation,
                ))
            },
            |this, op_gen, (inv, fp, generation), cx| {
                this.companion.lan_origin = inv.lan_origin.clone();
                this.companion.fingerprint = Some(fp);
                this.companion.invite_generation = generation;
                this.companion.invite_deadline = Some(inv.expires_at_unix);
                this.companion.invite = Some(inv);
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
                    let invite = this.companion.invite.as_mut()?;
                    cx.notify();
                    if !invite.refresh_expiry(chrono::Utc::now().timestamp()) {
                        return None;
                    }
                    let snap = this.service.snapshot().ok()?;
                    request_allowed(&snap, true).then_some(snap.policy_epoch)
                }) else {
                    break;
                };
                let poll_due = ticks == 1 || ticks.is_multiple_of(3);
                if !poll_due || !bridge.has_peer() {
                    continue;
                }
                let poll_bridge = Arc::clone(&bridge);
                let polled = cx
                    .background_executor()
                    .spawn(async move {
                        let (raw, generation) = poll_bridge.exchange_at_epoch(
                            expected_epoch,
                            &json!({ "command": "status", "policyEpoch": epoch }),
                            false,
                            None,
                        )?;
                        serde_json::from_value::<HandoffWireStatus>(raw)
                            .map(|wire| (wire, generation))
                            .map_err(|e| e.to_string())
                    })
                    .await;
                let stop = weak
                    .update(cx, |this, cx| {
                        if this.companion.gen_id != op_gen {
                            return true;
                        }
                        if !this.session_allows_request(true) {
                            this.companion.teardown();
                            cx.notify();
                            return true;
                        }
                        let (wire, generation) = match polled {
                            Ok(wire) => wire,
                            Err(err) => {
                                this.companion.error = Some(err);
                                cx.notify();
                                return true;
                            }
                        };
                        let inviting = wire.inviting;
                        this.companion.apply_wire(wire, generation);
                        let pending = this.companion.pending_device.is_some();
                        if pending {
                            this.companion.invite = None;
                            this.sync_companion_activity(chrono::Utc::now().timestamp(), cx);
                        } else if !inviting && let Some(invite) = this.companion.invite.as_mut() {
                            invite.expires_at_unix = 0;
                            invite.qr_matrix = None;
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

    pub(crate) fn cancel_companion_invite(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(snap) = self.live_snapshot(cx) else {
            return;
        };
        if snap.locked {
            return self.fail("Unlock Cloak before cancelling a pairing QR.", cx);
        }
        self.companion.poll_task = None;
        self.companion.invite = None;
        self.companion.error = None;
        if !self.companion.bridge.has_peer() {
            advance_generation(&mut self.companion.gen_id);
            return self.ok_note("Cancelled pairing QR.", cx);
        }
        self.spawn_companion_op(
            "Cancelling invite…",
            false,
            move |bridge, ep| {
                bridge.exchange_at_epoch(
                    ep,
                    &json!({ "command": "revoke", "id": "pending" }),
                    false,
                    Some(generation),
                )
            },
            |this, _, _, cx| this.ok_note("Cancelled active Phone Companion pairing QR.", cx),
            cx,
        );
    }

    pub(crate) fn copy_companion_invite_url(&mut self, cx: &mut Context<Self>) {
        if self.live_snapshot(cx).is_none_or(|snap| snap.locked) {
            return;
        }
        if let Some(inv) = &self.companion.invite {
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
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if !self.require_online_unlocked(
            "Unlock Cloak before approving or denying a phone pairing request.",
            "Choose All modes in Settings and turn off Offline Session to manage pairings.",
            cx,
        ) {
            return;
        }
        let Some(req_id) = self
            .companion
            .pending_request_id
            .as_ref()
            .filter(|_| generation == self.companion.invite_generation)
        else {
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

    pub(super) fn dismiss_companion_item(
        &mut self,
        id: &str,
        approval: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.live_snapshot(cx) else {
            return;
        };
        if !request_allowed(&snap, true) {
            return self.fail("Unlock Cloak and reconnect Phone Companion.", cx);
        }
        let (command, notice) = if approval {
            ("approval-cancel", "Cancelled the phone approval request.")
        } else {
            ("ack", "Dismissed the received chat.")
        };
        self.spawn_companion_status_cmd(
            "Updating Phone Companion…",
            Some(json!({ "command": command, "id": id })),
            true,
            snap.policy_epoch,
            notice,
            cx,
        );
    }

    pub(super) fn clear_guardian_copy(&mut self, cx: &mut Context<Self>) {
        if self.companion.guardian != GuardianStatus::ConfirmClear || self.companion.busy.is_some()
        {
            return;
        }
        self.companion.guardian = GuardianStatus::Unknown;
        let Some(snap) = self.live_snapshot(cx) else {
            return cx.notify();
        };
        if !request_allowed(&snap, true) {
            return self.fail("Unlock Cloak and reconnect Phone Companion.", cx);
        }
        self.spawn_companion_op(
            "Clearing the staged Guardian backup…",
            true,
            move |bridge, epoch| bridge.clear_guardian_copy(epoch, snap.policy_epoch),
            |this, op_gen, (), cx| {
                this.companion.guardian = GuardianStatus::Empty;
                if this.companion.invite.is_some() {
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
        let Some(snap) = self.live_snapshot(cx) else {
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
            let service = self.service.clone();
            return self.spawn_companion_op(
                "Removing local phone pairings…",
                false,
                move |bridge, epoch| {
                    let unlocked = service.snapshot().is_ok_and(|now| {
                        !now.locked && now.service_generation == snap.service_generation
                    });
                    if !unlocked || bridge.current_epoch() != epoch {
                        return Err(
                            "Phone Companion session changed. Unlock Cloak and try again.".into(),
                        );
                    }
                    bridge.clear_persisted_pairing_offline_checked()
                },
                |this, _, (), cx| {
                    this.ok_note("Removed all phone pairings from this computer.", cx)
                },
                cx,
            );
        }
        self.companion.poll_task = None;
        self.companion.invite = None;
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
        if self.search_input.is_none() {
            let mut input = |placeholder: &'static str, limit, masked| {
                cx.new(|cx| capped_input(window, cx, placeholder, limit).masked(masked))
            };
            let search = input("Filter Regents results...", 256, false);
            let title = input("Session draft title...", 256, false);
            let body = input(
                "Local draft notes (never sent automatically)...",
                8_192,
                false,
            );
            self.siwa_name_input = Some(input("New local agent name...", 128, false));
            let pairing_code = input("One-time pairing code from Regents Web", 128, true);
            let mut subscribe = |field: &Entity<InputState>, update: fn(&mut Self, String)| {
                cx.subscribe_in(
                    field,
                    window,
                    move |this, state, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            update(this, state.read(cx).value().to_string());
                            cx.notify();
                        }
                    },
                )
            };
            self._subscriptions.extend([
                subscribe(&search, |view, query| {
                    view.filter_query = query;
                    view.reset_scroll();
                }),
                subscribe(&title, |view, value| {
                    if let Some(draft) = view.drafts.get_mut(&view.active_slug) {
                        draft.title = value;
                    }
                }),
                subscribe(&body, |view, value| {
                    if let Some(draft) = view.drafts.get_mut(&view.active_slug) {
                        draft.body = value;
                    }
                }),
                subscribe(&pairing_code, |_, _| {}),
            ]);
            self.search_input = Some(search);
            self.draft_title_input = Some(title);
            self.draft_body_input = Some(body);
            self.siwa_code_input = Some(pairing_code);
        }
        if self.pending_clear_secrets {
            self.clear_secret_inputs(window, cx);
        }
        if self.pending_clear_search {
            self.pending_clear_search = false;
            Self::set_input(&self.search_input, String::new(), window, cx);
        }
        if self.mounted_window_id.is_none() {
            let (win_id, ws_id) = (window.window_handle().window_id(), self.workspace_entity_id);
            self.mounted_window_id = Some(win_id);
            self._subscriptions
                .push(cx.on_window_closed(move |cx, closed_id| {
                    if closed_id == win_id {
                        super::remove_regents_view(ws_id, cx);
                    }
                }));
        }
        self.trigger_account_state_hydration(false, cx);
    }

    pub(crate) fn clear_secret_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_clear_secrets = false;
        Self::set_input(&self.siwa_code_input, String::new(), window, cx);
    }

    pub(crate) fn close_agents_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        Self::set_input(&self.siwa_code_input, String::new(), window, cx);
        self.agents_modal_open = false;
    }

    pub(crate) fn open_draft_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        Self::set_input(&self.draft_title_input, draft.title, window, cx);
        Self::set_input(&self.draft_body_input, draft.body, window, cx);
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

    pub(crate) fn invalidate_in_flight(&mut self) -> RegentsAsyncToken {
        self.companion.cancel_guardian_clear();
        advance_generation(&mut self.token.generation);
        self.token.revision = self.token.revision.saturating_add(1);
        advance_generation(&mut self.defend_picker_gen);
        if let Some(req_id) = self.active_lookup_request_id.take() {
            regents_work::cancel_request(&req_id);
        }
        self.lookup_abort.abort_now();
        self.busy_label = None;
        self.token
    }

    fn abort_all_remote_ops(&mut self) {
        self.invalidate_in_flight();
        self.abort_account_and_orders();
        self.siwa_abort.abort_now();
        advance_generation(&mut self.siwa_gen);
        advance_generation(&mut self.defend_picker_gen);
        self.siwa_busy = false;
    }

    fn invalidate_account_requests(&mut self) {
        self.account_abort.abort_now();
        self.orders_abort.abort_now();
        self.account_poll_task = None;
        advance_generation(&mut self.account_gen);
        advance_generation(&mut self.orders_gen);
    }

    fn abort_account_and_orders(&mut self) {
        self.invalidate_account_requests();
        self.account_busy = false;
        self.account_loading = false;
        self.orders_busy = false;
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
        let op_gen = advance_generation(&mut self.account_gen);
        self.account_loading = true;
        let data_dir = self.service.data_dir();
        let profile = sess.security_profile;
        cx.spawn(async move |weak, cx| {
            let (acct_state, agents) = cx
                .background_executor()
                .spawn(async move {
                    let st = load_readonly_account_state(&data_dir, profile);
                    let ag = load_readonly_siwa_agents_in(&data_dir);
                    (st, ag)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.account_gen != op_gen {
                    return;
                }
                this.account_loading = false;
                let now_sess = this.session.read(cx);
                if now_sess.locked {
                    return;
                }
                this.account_loaded = true;
                this.account_state = acct_state;
                let live_mode = this.break_ui_mode(cx) == BreakUiMode::Normal;
                if live_mode {
                    this.siwa_agents = agents;
                    this.selected_siwa_id = this.siwa_agents.first().map(|a| a.agent_id.clone());
                }
                let connected = matches!(this.account_state, PkceDeviceLinkState::Connected { .. });
                if connected
                    && !this.orders_auto_synced
                    && this.is_visible
                    && !this.regents_via_tor
                    && live_mode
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
            });
        })
        .detach();
    }

    fn sync_companion_activity(&mut self, now: i64, cx: &mut Context<Self>) {
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            self.companion.pause();
        } else if self.is_visible
            && self.companion.pending_device.is_some()
            && let Some(end) = self.companion.invite_deadline
        {
            // After a scan, wake only at the original deadline. No more helper polls.
            if now >= end {
                self.companion.pending_device = None;
                self.companion.pending_request_id = None;
                self.status_notice =
                    Some("Phone pairing request expired. Prepare a new QR.".into());
            } else {
                self.companion.poll_task = Some(cx.spawn(async move |weak, cx| {
                    smol::Timer::after(Duration::from_secs((end - now) as u64)).await;
                    let _ = weak.update(cx, |this, cx| {
                        this.sync_companion_activity(chrono::Utc::now().timestamp(), cx);
                        cx.notify();
                    });
                }));
            }
        } else if self.is_visible
            && self
                .companion
                .invite
                .as_mut()
                .is_some_and(|invite| invite.refresh_expiry(now))
        {
            self.start_companion_invite_ticker(self.companion.gen_id, cx);
        }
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
            if !sess.locked
                && regents_online_allowed(sess.security_profile, sess.offline_session_enforced)
            {
                self.sync_companion_activity(now, cx);
                if !self.regents_via_tor
                    && self
                        .pending_device_link
                        .as_ref()
                        .is_some_and(|p| now < p.expires_at_unix)
                {
                    self.start_pkce_poll_loop(self.account_gen, cx);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_session_posture(&mut self, sess: &AppSession, cx: &App) -> bool {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let unlocked_transition = self.last_locked && !sess.locked;
        let changed = sess.security_profile != self.last_profile
            || sess.offline_session_enforced != self.last_offline
            || sess.policy_epoch != self.last_policy_epoch
            || sess.service_generation != self.last_service_generation
            || sess.tor_available != self.last_tor_available
            || sess.locked != self.last_locked;
        let pkce_pending = matches!(self.account_state, PkceDeviceLinkState::Pending { .. });
        let active_online = self.pending_external_url.is_some()
            || self.companion.needs_teardown(sess.locked)
            || self.expanded_aztec_qr.is_some()
            || self.pkce_qr_matrix.is_some()
            || self.pending_device_link.is_some()
            || self.account_busy
            || self.orders_busy
            || self.siwa_busy
            || pkce_pending;
        let needs_close = (!online && active_online)
            || (sess.locked && (active_online || self.agents_modal_open || self.editing_draft));
        if !changed && !needs_close {
            return false;
        }
        self.abort_all_remote_ops();
        if !online || sess.locked {
            self.pending_external_url = None;
            self.pending_clear_secrets = true;
            self.expanded_aztec_qr = None;
            self.clear_pending_link();
            self.companion.clear_view();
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
        self.last_profile = sess.security_profile;
        self.last_offline = sess.offline_session_enforced;
        self.last_policy_epoch = sess.policy_epoch;
        self.last_service_generation = sess.service_generation;
        self.last_tor_available = sess.tor_available;
        self.last_locked = sess.locked;
        true
    }

    pub(crate) fn on_session_changed(&mut self, sess: &AppSession, cx: &mut Context<Self>) {
        let was_locked = self.last_locked;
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
        if let Some(sub) = RegentsSubRoute::from_alias(slug.slug()) {
            crate::router::record_page_visit(&self.window_id, CloakDestination::regents(sub), cx);
        }
        self.apply_sub_route(Some(slug.slug()), None);
        self.selected_result_id = None;
        self.status_notice = None;
        self.error_notice = None;
        self.pending_clear_search = false;
        Self::set_input(&self.search_input, String::new(), window, cx);
        cx.notify();
    }

    pub(crate) fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        cloak_ui_kit::break_ui_mode_for(&self.window_id, cx)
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
        self.sync_companion_activity(chrono::Utc::now().timestamp(), cx);
        self.pending_external_url = None;
        for spec in &REGENTS_PRODUCTS {
            self.results_by_slug
                .insert(spec.slug, build_regents_results(spec.slug, mode));
        }
        self.techtree_orders = preview_for_mode(mode, preview_techtree_orders);
        self.aztec_handoffs = preview_for_mode(mode, preview_aztec_zktls_sessions);
        self.expanded_aztec_qr = None;
        self.siwa_agents = if mode == BreakUiMode::Normal && !self.session.read(cx).locked {
            load_readonly_siwa_agents(&self.service)
        } else {
            preview_for_mode(mode, preview_siwa_agents)
        };
        self.selected_siwa_id = self.siwa_agents.first().map(|a| a.agent_id.clone());
        self.mesh_peers = Self::preview_mesh_peers(mode);
        self.staged_aztec_ids.clear();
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
        let query = self.filter_query.to_ascii_lowercase();
        let tokens: Vec<_> = query.split_whitespace().collect();
        self.results_by_slug
            .get(&self.active_slug)
            .into_iter()
            .flatten()
            .filter(|item| {
                !by_lane
                    || item.lane.eq_ignore_ascii_case(self.techtree_lane)
                    || (mode == BreakUiMode::Normal && item.lane.is_empty())
            })
            .filter(|item| {
                if tokens.is_empty() {
                    return true;
                }
                let fields =
                    [&item.title, &item.detail, &item.kind].map(|s| s.to_ascii_lowercase());
                tokens
                    .iter()
                    .all(|&token| fields.iter().any(|s| s.contains(token)))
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
                "Public Regents lookups are paused under Local only, Anonymous cloud, or Offline Session. Local \
                 identities, Defend records, and drafts stay available.",
                cx,
            );
        }
        self.invalidate_in_flight();
        if slug == RegentsSlug::Mobile {
            return self.refresh_companion_status(cx);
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
                cx.notify();
                return;
            }
            if op == "status" {
                self.selected_siwa_id = Some(inp);
                self.check_selected_siwa_status(cx);
                return;
            }
            (op, inp)
        } else {
            let op = match spec.alt_op {
                Some((alt, label)) if op_label == label => alt,
                _ => spec.primary_op,
            };
            let input = match (slug, op) {
                (RegentsSlug::Techtree, "experiments") => {
                    techtree_lane_wire(self.techtree_lane).into()
                }
                (RegentsSlug::Keyfleet, "pulse") => {
                    let is_fleet = |r: &RegentsResultItem| r.drill_op.as_deref() == Some("pulse");
                    let id = self
                        .selected_result()
                        .filter(is_fleet)
                        .and_then(|r| r.drill_input)
                        .or_else(|| {
                            let fleets = self.results_by_slug.get(&slug)?;
                            fleets.iter().find(|r| is_fleet(r))?.drill_input.clone()
                        });
                    let Some(id) = id else {
                        return self.fail(
                            "Browse fleets first, then select a live fleet to read workspace activity.",
                            cx,
                        );
                    };
                    id
                }
                (RegentsSlug::Patchbay, _) => {
                    let query = self.filter_query.trim();
                    if query.is_empty() {
                        return self.fail(
                            "Type a search query (1–120 chars) in the filter input below before searching Patchbay.",
                            cx,
                        );
                    }
                    query.to_owned()
                }
                (RegentsSlug::Defend, _) => {
                    let Some(body) =
                        nonblank(self.drafts.get(&slug).map(|draft| draft.body.as_str()))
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
        let picker_gen = advance_generation(&mut self.defend_picker_gen);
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
            let picked = rx.await.ok().and_then(|r| r.ok()).flatten();
            let Some(path) = picked.and_then(|mut v| v.pop()) else {
                let _ = weak.update(cx, |this, cx| {
                    if this.defend_picker_gen == picker_gen {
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
                    .map_err(|e| redact_diagnostic_text(&e.to_string()))?
                    .ok_or_else(|| "Selected repair record file no longer exists.".to_owned())?;
                    String::from_utf8(bytes)
                        .map_err(|_| "Selected repair record file is not valid UTF-8.".to_owned())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.defend_picker_gen != picker_gen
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
        wire: (String, String),
        snap: &ServiceSnapshot,
        cx: &mut Context<Self>,
    ) {
        let (op_wire, input_wire) = wire;
        let (profile, offline) = (snap.security_profile, snap.offline_session_enforced);
        let title = slug.spec().display_title;
        let is_local_op = matches!(op_wire.as_str(), "identities" | "defend");
        let data_dir = self.service.data_dir();
        let via_tor = !is_local_op && self.regents_via_tor;
        let tor_proxy = discover_regents_tor_proxy(&data_dir, snap.tor_available);
        if via_tor && tor_proxy.is_none() {
            return self.fail(
                "Regents Tor routing is enabled, but no live managed Tor proxy is available \
                 (clearnet fallback blocked).",
                cx,
            );
        }

        let req_id = format!("reg-{}", uuid::Uuid::new_v4());
        let Ok(req) = serde_json::from_value::<regents_work::Request>(json!({
            "op": op_wire,
            "input": input_wire,
            "requestId": req_id,
        })) else {
            return self.fail("Could not encode Regents lookup request.", cx);
        };

        let token = self.token;
        let lane_hint = self.techtree_lane;
        self.active_lookup_request_id = Some(req_id.clone());
        self.busy_label = Some(format!("Loading {op_label}…"));
        self.error_notice = None;
        cx.notify();
        let join = self.service.runtime_bridge().spawn(async move {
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
        });
        let ah = join.abort_handle();
        self.lookup_abort.arm(move || {
            regents_work::cancel_request(&req_id);
            ah.abort();
        });

        cx.spawn(async move |weak, cx| {
            let Ok(res) = join.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if this.token != token || this.active_slug != slug {
                    return;
                }
                this.lookup_abort.disarm();
                this.active_lookup_request_id = None;
                this.busy_label = None;
                if !this.session_allows_request(!is_local_op) {
                    return cx.notify();
                }
                let (items, ts) = match res {
                    Ok(result) => result,
                    Err(err) => {
                        let detail = redact_diagnostic_text(&err);
                        return this.fail(format!("{title} lookup stopped: {detail}"), cx);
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
                let count = human_plural(items.len(), "record", "records");
                this.results_by_slug.insert(slug, items);
                this.reset_scroll();
                this.ok_note(format!("{title}: loaded {count} ({op_label} · {ts})."), cx);
            });
        })
        .detach();
    }

    // Each completion checks its own generation before disarming the slot.
    fn spawn_request<T: Send + 'static>(
        &self,
        slot: &RegentsAbortSlot,
        work: impl Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let join = self.service.runtime_bridge().spawn(work);
        let abort = join.abort_handle();
        slot.arm(move || abort.abort());
        cx.notify();
        cx.spawn(async move |weak, cx| {
            if let Ok(result) = join.await {
                let _ = weak.update(cx, |this, cx| apply(this, result, cx));
            }
        })
        .detach();
    }

    fn spawn_order_request<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        failure: &'static str,
        on_success: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.orders_abort.abort_now();
        let op_gen = advance_generation(&mut self.orders_gen);
        self.orders_busy = true;
        self.spawn_request(
            &self.orders_abort,
            work,
            move |this, res, cx| {
                if this.orders_gen != op_gen {
                    return;
                }
                this.orders_abort.disarm();
                this.orders_busy = false;
                if this.regents_via_tor || !this.session_allows_request(true) {
                    return cx.notify();
                }
                match res {
                    Ok(value) => on_success(this, value, cx),
                    Err(err) => {
                        let lower = err.to_ascii_lowercase();
                        if lower.contains("revoked") || lower.contains("expired") {
                            this.account_state = PkceDeviceLinkState::Disconnected;
                            this.techtree_orders.clear();
                            this.orders_auto_synced = false;
                        }
                        this.fail(format!("{failure}: {err}"), cx);
                    }
                }
            },
            cx,
        );
    }

    pub(crate) fn start_pkce_device_link(&mut self, cx: &mut Context<Self>) {
        if !self.require_online_unlocked(
            "Unlock Cloak before linking a Regents Account.",
            "Choose All modes in Settings and turn off Offline Session to link a Regents Account.",
            cx,
        ) {
            return;
        }
        if self.regents_via_tor {
            return self.fail(REGENTS_ACCOUNT_TOR_BLOCK_MSG, cx);
        }
        self.account_abort.abort_now();
        self.account_poll_task = None;
        self.pending_device_link = None;
        let op_gen = advance_generation(&mut self.account_gen);
        self.account_busy = true;
        self.error_notice = None;
        let data_dir = self.service.data_dir();
        let platform = self.service.platform_capabilities().os;
        let device_label = format!("Cloak Desktop ({platform})");
        self.spawn_request(
            &self.account_abort,
            async move {
                account_manager(&data_dir)?
                    .start_device_link(
                        SecurityProfile::PrivateCloud,
                        &device_label,
                        platform,
                        env!("CARGO_PKG_VERSION"),
                    )
                    .await
                    .map_err(|e| redact_diagnostic_text(&e.to_string()))
            },
            move |this, res, cx| {
                if this.account_gen != op_gen {
                    return;
                }
                this.account_abort.disarm();
                this.account_busy = false;
                if this.regents_via_tor || !this.session_allows_request(true) {
                    return cx.notify();
                }
                match res {
                    Ok(pending) => {
                        this.pkce_qr_matrix = encode_qr(pending.qr_url.as_bytes());
                        this.account_state = PkceDeviceLinkState::Pending {
                            link_id: pending.link_id.clone(),
                            short_code: pending.short_code.clone(),
                            qr_url: pending.qr_url.clone(),
                            expires_at_unix: pending.expires_at_unix,
                            poll_interval_secs: pending.poll_interval_seconds,
                        };
                        let code = pending.short_code.clone();
                        this.pending_device_link = Some(pending);
                        this.start_pkce_poll_loop(op_gen, cx);
                        this.ok_note(
                            format!(
                                "Live PKCE device link ready (code {code}). Approve on regents.sh or Regents Mobile."
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        this.account_state = PkceDeviceLinkState::Disconnected;
                        this.pkce_qr_matrix = None;
                        this.fail(format!("Could not start Regents Account link: {err}"), cx);
                    }
                }
            },
            cx,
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
        let data_dir = self.service.data_dir();
        let bridge = self.service.runtime_bridge().clone();
        let abort_slot = self.account_abort.clone();
        self.account_poll_task = Some(cx.spawn(async move |weak, cx| {
            let Ok(mgr_raw) = cx
                .background_executor()
                .spawn(async move { account_manager(&data_dir) })
                .await
            else {
                let _ = weak.update(cx, |this, cx| {
                    if this.account_gen == op_gen {
                        this.fail_device_link(
                            "Could not initialize Regents Account client for polling.",
                            cx,
                        );
                    }
                });
                return;
            };
            let mgr = Arc::new(mgr_raw);
            let mut consecutive_errors = 0u8;
            loop {
                smol::Timer::after(Duration::from_secs(poll_secs)).await;
                let keep = weak
                    .update(cx, |this, cx| {
                        if this.account_gen != op_gen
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
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                let mgr_req = Arc::clone(&mgr);
                let pend = pending.clone();
                let join = bridge.spawn(async move {
                    let status = mgr_req
                        .poll_device_link(SecurityProfile::PrivateCloud, &pend)
                        .await
                        .map_err(|e| redact_diagnostic_text(&e.to_string()))?;
                    let exp = if matches!(status, DeviceLinkPollStatus::Approved { .. }) {
                        mgr_req
                            .status(SecurityProfile::PrivateCloud)
                            .ok()
                            .and_then(|s| s.session_expires_at_unix)
                    } else {
                        None
                    };
                    Ok::<_, String>((status, exp))
                });
                let ah = join.abort_handle();
                abort_slot.arm(move || ah.abort());
                let result = join.await;
                abort_slot.disarm();
                let Ok(res) = result else {
                    break;
                };
                let stop = weak
                    .update(cx, |this, cx| {
                        if this.account_gen != op_gen
                            || this.regents_via_tor
                            || !this.session_allows_request(true)
                        {
                            return true;
                        }
                        let error = match res {
                            Ok((DeviceLinkPollStatus::Pending { .. }, _)) => {
                                consecutive_errors = 0;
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
                                "Regents Account link request was denied.".to_owned()
                            }
                            Ok((
                                DeviceLinkPollStatus::Expired | DeviceLinkPollStatus::Consumed,
                                _,
                            )) => "Regents Account link expired or was already used.".to_owned(),
                            Err(err) => {
                                consecutive_errors = consecutive_errors.saturating_add(1);
                                if consecutive_errors < 3 {
                                    let retry = format!(
                                        "Account poll retry ({consecutive_errors}/3): {err}"
                                    );
                                    this.fail(retry, cx);
                                    return false;
                                }
                                format!("Account poll stopped after 3 errors: {err}")
                            }
                        };
                        this.fail_device_link(error, cx);
                        true
                    })
                    .unwrap_or(true);
                if stop {
                    break;
                }
            }
        }));
    }

    pub(crate) fn cancel_pkce_device_link(&mut self, cx: &mut Context<Self>) {
        self.account_abort.abort_now();
        self.account_poll_task = None;
        advance_generation(&mut self.account_gen);
        self.account_busy = false;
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
        self.invalidate_account_requests();
        let op_gen = self.account_gen;
        self.account_busy = true;
        self.clear_link_challenge();
        let data_dir = self.service.data_dir();
        let profile = if snap.offline_session_enforced || self.regents_via_tor {
            SecurityProfile::LocalOnly
        } else {
            snap.security_profile
        };
        self.spawn_request(
            &self.account_abort,
            async move {
                account_manager(&data_dir)?
                    .disconnect(profile)
                    .await
                    .map_err(|e| redact_diagnostic_text(&e.to_string()))
            },
            move |this, res, cx| {
                if this.account_gen != op_gen {
                    return;
                }
                this.account_abort.disarm();
                this.account_busy = false;
                match res {
                    Ok(revoked) => {
                        this.account_state = PkceDeviceLinkState::Disconnected;
                        this.orders_auto_synced = false;
                        if this.break_ui_mode(cx) == BreakUiMode::Normal {
                            this.techtree_orders.clear();
                        }
                        this.ok_note(
                            if revoked {
                                "Disconnected Regents Account and revoked remote device token."
                            } else {
                                "Cleared local Regents Account session token."
                            },
                            cx,
                        );
                    }
                    Err(err) => this.fail(format!("Disconnect failed: {err}"), cx),
                }
            },
            cx,
        );
    }

    pub(crate) fn refresh_techtree_orders(&mut self, cx: &mut Context<Self>) {
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.ok_note(
                "Switch BreakUI back to Live to fetch real Techtree orders.",
                cx,
            );
        }
        if !self.require_online_unlocked(
            "Unlock Cloak before fetching Techtree orders.",
            "Techtree order sync requires All modes with Offline Session off.",
            cx,
        ) {
            return;
        }
        if self.regents_via_tor {
            return self.fail(REGENTS_ACCOUNT_TOR_BLOCK_MSG, cx);
        }
        if !matches!(self.account_state, PkceDeviceLinkState::Connected { .. }) {
            return self.fail(
                "Connect a Regents Account above before syncing Techtree orders.",
                cx,
            );
        }
        let data_dir = self.service.data_dir();
        self.spawn_order_request(
            async move {
                let orders = account_manager(&data_dir)?
                    .fetch_techtree_orders(SecurityProfile::PrivateCloud)
                    .await
                    .map_err(|e| redact_diagnostic_text(&e.to_string()))?;
                Ok(orders
                    .into_iter()
                    .map(map_techtree_order)
                    .collect::<Vec<_>>())
            },
            "Could not fetch Techtree orders",
            |this, orders, cx| {
                let count = human_plural(orders.len(), "order", "orders");
                this.techtree_orders = orders;
                this.orders_auto_synced = true;
                this.ok_note(format!("Synced {count} from Regents Techtree."), cx);
            },
            cx,
        );
    }

    pub(crate) fn toggle_aztec_qr(
        &mut self,
        session_id: String,
        qr_url: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.session_allows_request(false) {
            return;
        }
        if self
            .expanded_aztec_qr
            .as_ref()
            .is_some_and(|(id, _)| id == &session_id)
        {
            self.expanded_aztec_qr = None;
            cx.notify();
        } else if let Some(m) = encode_qr(qr_url.as_bytes()) {
            self.expanded_aztec_qr = Some((session_id, m));
            cx.notify();
        } else {
            self.expanded_aztec_qr = None;
            self.fail(
                "Aztec handoff URL exceeded QR capacity — copy the link instead.",
                cx,
            );
        }
    }

    pub(crate) fn verify_and_download_techtree_order(
        &mut self,
        order_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.require_online_unlocked(
            "Unlock Cloak before downloading Techtree packages.",
            "Techtree package downloads are blocked under Local only, Anonymous cloud, or Offline Session.",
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
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.fail(
                "Preview fixture orders cannot be downloaded; switch BreakUI to Live.",
                cx,
            );
        }
        if self.regents_via_tor {
            return self.fail(REGENTS_ACCOUNT_TOR_BLOCK_MSG, cx);
        }
        if !matches!(self.account_state, PkceDeviceLinkState::Connected { .. }) {
            return self.fail("Connect a Regents Account before downloading packages.", cx);
        }
        let oid = order.id.clone();
        let data_dir = self.service.data_dir();
        let dest_dir = data_dir.join("techtree-downloads");
        if let Err(err) = reject_symlink_path(&dest_dir) {
            return self.fail(
                format!(
                    "Refusing symlinked download folder: {}",
                    redact_diagnostic_text(&err.to_string())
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
                    .map_err(|e| redact_diagnostic_text(&e.to_string()))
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
                        human_plural(dl.size_bytes, "byte", "bytes"),
                        &dl.sha256[..12.min(dl.sha256.len())],
                        dl.saved_path
                    ),
                    cx,
                );
            },
            cx,
        );
    }

    pub(crate) fn create_local_siwa_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self.fail("Unlock Cloak before creating a SIWA identity.", cx);
        }
        let clean = cloak_core::PrivacyShield::strip_invisible_smuggling_chars(&Self::read_input(
            &self.siwa_name_input,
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
        Self::set_input(&self.siwa_name_input, String::new(), window, cx);

        self.run_siwa_request(
            AgentRequest::Create { input: clean },
            (SecurityProfile::LocalOnly, true, false),
            cx,
        );
    }

    pub(crate) fn pair_selected_siwa_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        if !request_allowed(&snap, true) {
            self.clear_secret_inputs(window, cx);
            return self.fail(
                if snap.locked {
                    "Unlock Cloak before pairing a SIWA identity."
                } else {
                    "Pairing requires All modes with Offline Session off."
                },
                cx,
            );
        }
        let code = Self::read_input(&self.siwa_code_input, cx)
            .trim()
            .to_owned();
        if code.is_empty() {
            return self.fail("Enter a one-time pairing code from Regents Web.", cx);
        }
        Self::set_input(&self.siwa_code_input, String::new(), window, cx);
        self.run_selected_siwa(&snap, Some(code), cx);
    }

    pub(crate) fn check_selected_siwa_status(&mut self, cx: &mut Context<Self>) {
        if !self.require_online_unlocked(
            "Unlock Cloak before checking remote SIWA status.",
            "Remote SIWA status check requires All modes with Offline Session off.",
            cx,
        ) {
            return;
        }
        let Ok(snap) = self.service.snapshot() else {
            return;
        };
        self.run_selected_siwa(&snap, None, cx);
    }

    fn run_selected_siwa(
        &mut self,
        snap: &ServiceSnapshot,
        code: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected_siwa_id.as_deref() else {
            let msg = pick(
                code.is_some(),
                "Select a local SIWA identity first.",
                "Select a SIWA identity first.",
            );
            return self.fail(msg, cx);
        };
        let Ok(input) = uuid::Uuid::parse_str(id) else {
            let msg = pick(
                code.is_some(),
                "Selected SIWA identity is a preview item; create or select a persisted local identity.",
                "Selected SIWA identity is a preview item; select a persisted local identity.",
            );
            return self.fail(msg, cx);
        };
        let request = match code {
            Some(code) => AgentRequest::Pair { input, code },
            None => AgentRequest::Status { input },
        };
        self.run_siwa_request(
            request,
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
        let data_dir = self.service.data_dir();
        let (created_name, failure) = match &request {
            AgentRequest::Create { input } => {
                (Some(input.clone()), "Could not create SIWA identity")
            }
            AgentRequest::Pair { .. } => (None, "SIWA pairing failed"),
            AgentRequest::Status { .. } => (None, "SIWA status check failed"),
        };
        let local = created_name.is_some();
        let status = matches!(request, AgentRequest::Status { .. });
        let via_tor = !local && self.regents_via_tor;
        let tor_proxy = if local {
            None
        } else {
            discover_regents_tor_proxy(&data_dir, tor_available)
        };
        if via_tor && tor_proxy.is_none() {
            let action = pick(status, "status check", "SIWA pairing");
            return self.fail(
                format!("Regents Tor routing is enabled, but Tor is stopped; {action} blocked."),
                cx,
            );
        }
        self.siwa_abort.abort_now();
        let op_gen = advance_generation(&mut self.siwa_gen);
        self.siwa_busy = true;
        self.spawn_request(
            &self.siwa_abort,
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
                let field = |key: &str| val.pointer(key).and_then(Value::as_str);
                let kind = field("/items/0/kind").unwrap_or("Checked");
                let title = field("/items/0/title").unwrap_or("SIWA identity");
                Ok(Some(format!(
                    "{title}: {kind} (RFC 9421 verified against regents.sh)."
                )))
            },
            move |this, res, cx| {
                if this.siwa_gen != op_gen {
                    return;
                }
                this.siwa_abort.disarm();
                this.siwa_busy = false;
                let allowed = if local {
                    !this.session.read(cx).locked
                } else {
                    this.session_allows_request(true)
                };
                if !allowed {
                    return cx.notify();
                }
                let status_note = match res {
                    Ok(note) => note,
                    Err(err) => {
                        let detail = redact_diagnostic_text(&err);
                        return this.fail(format!("{failure}: {detail}"), cx);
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
                } else if let Some(msg) = status_note {
                    msg
                } else {
                    "Paired SIWA identity with Regents via RFC 9421 signed handshake \
                     (one-time code cleared)."
                        .into()
                };
                this.ok_note(note, cx);
            },
            cx,
        );
    }

    pub(crate) fn aztec_companion_summary(&self, sess: &AppSession) -> AztecCompanionSummary {
        let caps = self.service.platform_capabilities();
        let now = chrono::Utc::now().timestamp();
        let pending = self
            .aztec_handoffs
            .iter()
            .filter(|s| !s.effective_status(now).is_terminal())
            .count();
        let online =
            !sess.offline_session_enforced && sess.security_profile != SecurityProfile::LocalOnly;
        let pxe_ready = false;
        AztecCompanionSummary {
            status: pick(online, "pack_pending", "offline"),
            network: "aztec-testnet",
            is_preview_network: true,
            pxe_ready,
            tor_posture: pick(online && sess.tor_available, "connected", "offline"),
            shielded_balance_text: None,
            revolut_rail_enabled: AZTEC_PREVIEW_STUB_ENABLED && caps.os == "macos" && online,
            pending_handoff_count: if AZTEC_PREVIEW_STUB_ENABLED {
                pending
            } else {
                0
            },
        }
    }

    fn require_aztec_net(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        if !AZTEC_PREVIEW_STUB_ENABLED {
            self.fail(
                "Revolut zkTLS preview handoff is disabled in production builds.",
                cx,
            );
            return false;
        }
        if self.service.platform_capabilities().os != "macos" {
            self.fail("Aztec Revolut zkTLS handoffs require the macOS runtime pack (501 aztec_pack_pending).", cx);
            return false;
        }
        let Some(snap) = self.live_snapshot(cx) else {
            return false;
        };
        let error = if snap.locked {
            format!("Unlock Cloak before {action}.")
        } else if snap.offline_session_enforced
            || snap.security_profile == SecurityProfile::LocalOnly
        {
            format!("Aztec zkTLS is blocked under Local only or Offline Session ({action}).")
        } else if !snap.tor_available || !self.session.read(cx).tor_available {
            format!("Start Tor before {action} (clearnet fallback blocked).")
        } else {
            return true;
        };
        self.fail(error, cx);
        false
    }

    pub(super) fn paired_aztec_fingerprint(&self) -> Option<&str> {
        // Creating an invitation already populates the desktop fingerprint.
        if self.companion.devices.is_empty() && self.companion.paired_device.is_none() {
            return None;
        }
        self.companion
            .fingerprint
            .as_deref()
            .filter(|fp| AztecHandoffQRCodec::is_valid_fingerprint(fp))
    }

    pub(crate) fn create_aztec_zktls_handoff(&mut self, cx: &mut Context<Self>) {
        if !self.require_aztec_net("creating an Aztec zkTLS handoff", cx) {
            return;
        }
        let tor_active = self.session.read(cx).tor_available;
        let Some(fp) = self.paired_aztec_fingerprint() else {
            return self.fail(
                "Pair Regents Mobile in Phone Companion before creating an Aztec handoff QR.",
                cx,
            );
        };
        let now = chrono::Utc::now();
        let (ts, exp) = (
            now_rfc3339(now),
            now_rfc3339(now + chrono::Duration::minutes(15)),
        );
        let sid = uuid::Uuid::new_v4().to_string();
        let (act, cur, minor, scheme, net) = (
            AztecZkTlsAction::Fund,
            AztecFiatCurrency::Eur,
            2000i64,
            AztecZkTlsScheme::PeerTeeNitroV3,
            "aztec-testnet",
        );
        if act == AztecZkTlsAction::Status {
            return self.fail("Handoff action must be fund or claim.", cx);
        }
        let req_json = json!({
            "action": act, "fiatCurrency": cur, "fiatAmountMinor": minor, "targetAsset": "OXDAI",
            "network": net, "zkTlsScheme": scheme, "revolutRevtag": "@revolut-preview-escrow", "memoTag": "desktop-handoff",
        });
        let Ok(intent_hash) = cloak_core::jcs::sha256_prefixed_jcs(&req_json) else {
            return self.fail("Could not calculate the handoff intent digest.", cx);
        };
        let Some(qr_url) = AztecHandoffQRCodec::encode_url(&sid, act, net, fp, &exp).filter(|u| {
            AztecHandoffQRCodec::parse_url(u).is_some_and(|p| p.v == 1 && p.session_id == sid)
        }) else {
            return self.fail("Could not create a valid Aztec handoff QR.", cx);
        };
        let now_ts = now.timestamp();
        while self.aztec_handoffs.len() >= MAX_AZTEC_SESSIONS {
            let Some(index) = self
                .aztec_handoffs
                .iter()
                .rposition(|s| s.effective_status(now_ts).is_terminal())
            else {
                return self.fail(
                    "Maximum active handoff sessions (64) reached; decline or wait for expiry.",
                    cx,
                );
            };
            let removed = self.aztec_handoffs.remove(index);
            self.staged_aztec_ids.remove(&removed.session_id);
        }
        self.expanded_aztec_qr = encode_qr(qr_url.as_bytes()).map(|m| (sid.clone(), m));
        let mut session = AztecZkTlsHandoffSession::new_intent(
            sid,
            (act, cur, minor, scheme),
            Some("@revolut-preview-escrow".into()),
            (intent_hash, Some(qr_url)),
            (ts, exp),
        );
        session.tor_routed = tor_active;
        session.memo_tag = Some("desktop-handoff".into());
        self.aztec_handoffs.insert(0, session);
        self.ok_note(
            "Created a Revolut zkTLS handoff (unverified preview stub).",
            cx,
        );
    }

    pub(crate) fn submit_aztec_zktls_proof(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !self.require_aztec_net("staging a zkTLS stub proof", cx) {
            return;
        }
        let tor_active = self.session.read(cx).tor_available;
        let now = chrono::Utc::now();
        let Some(entry) = self
            .aztec_handoffs
            .iter_mut()
            .find(|s| s.session_id == session_id)
        else {
            return;
        };
        if entry.effective_status(now.timestamp()) != AztecZkTlsStatus::IntentReady {
            return self.fail(
                "Proof intake requires an active IntentReady handoff session.",
                cx,
            );
        }
        let (cur, minor) = (entry.fiat_currency.code(), entry.fiat_amount_minor);
        let proof_commitment =
            sha256_prefixed(&format!("{session_id}:cHJldmlldy16a3Rscy1wcm9vZg=="));
        let nullifier_hash = sha256_prefixed(&format!("nullifier:{session_id}:{cur}:{minor}"));
        let key = (entry.network.clone(), nullifier_hash.clone());
        if let Some(error) = aztec_nullifier_error(&self.spent_nullifiers, &key) {
            return self.fail(error, cx);
        }
        entry.proof_commitment = Some(proof_commitment);
        entry.nullifier_hash = Some(nullifier_hash);
        entry.tor_routed = tor_active;
        entry.local_proof_verified = false;
        entry.status = AztecZkTlsStatus::AwaitingDesktopApproval;
        entry.approval_id = Some(uuid::Uuid::new_v4().to_string());
        entry.revision = entry.revision.saturating_add(1);
        entry.updated_at = now_rfc3339(now);
        self.ok_note(
            "Unverified stub proof staged (SHA-256 commitment only; no live zkTLS verifier yet).",
            cx,
        );
    }

    pub(crate) fn unpair_mesh_peer(&mut self, peer_id: &str, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self.fail("Unlock Cloak before modifying Cloak Mesh peers.", cx);
        }
        self.mesh_peers.retain(|p| p.id != peer_id);
        self.ok_note(format!("Removed Cloak Mesh peer '{peer_id}'."), cx);
    }

    pub(crate) fn reconcile_aztec_handoff(
        &mut self,
        session_id: &str,
        approve: bool,
        cx: &mut Context<Self>,
    ) {
        if approve && !self.require_aztec_net("approving an Aztec zkTLS preview stub", cx) {
            return;
        }
        if !approve && self.session.read(cx).locked {
            return self.fail("Unlock Cloak before resolving Aztec zkTLS handoffs.", cx);
        }
        let tor_active = self.session.read(cx).tor_available;
        let now = chrono::Utc::now();
        let Some(entry) = self
            .aztec_handoffs
            .iter_mut()
            .find(|s| s.session_id == session_id)
        else {
            return;
        };
        let eff = entry.effective_status(now.timestamp());
        if eff.is_terminal() {
            entry.status = eff;
            return self.fail("Handoff session is already terminal or expired.", cx);
        }
        let note = if approve {
            if eff != AztecZkTlsStatus::AwaitingDesktopApproval
                || self.staged_aztec_ids.contains(session_id)
            {
                return self.fail("This handoff is not awaiting desktop approval.", cx);
            }
            if !entry
                .proof_commitment
                .as_deref()
                .is_some_and(AztecHandoffQRCodec::is_valid_sha256_prefixed)
            {
                return self.fail("A valid SHA-256 proof commitment is required.", cx);
            }
            let Some(nullifier) = entry
                .nullifier_hash
                .as_ref()
                .filter(|hash| AztecHandoffQRCodec::is_valid_sha256_prefixed(hash))
            else {
                return self.fail("A valid SHA-256 nullifier hash is required.", cx);
            };
            let key = (entry.network.clone(), nullifier.clone());
            if let Some(error) = aztec_nullifier_error(&self.spent_nullifiers, &key) {
                return self.fail(error, cx);
            }
            let meta = json!({
                "protocolBadge": "Aztec zk.money Revolut zkTLS", "network": entry.network,
                "isPreviewNetwork": entry.is_preview_network, "fiatRail": entry.fiat_rail,
                "fiatAmountDisplay": entry.expected_amount_display,
                "zkTlsScheme": entry.zk_tls_scheme, "notaryLabel": entry.notary_label,
                "proofCommitment": entry.proof_commitment,
                "nullifierHash": nullifier, "aztecRecipientShort": entry.aztec_recipient_short,
                "torRouted": tor_active, "localProofVerified": false,
                "warnings": ["Unverified preview stub. No live zkTLS verification or Aztec PXE settlement."],
            });
            let Ok(digest) = cloak_core::jcs::sha256_prefixed_jcs(&meta) else {
                return self.fail("Could not calculate the handoff approval digest.", cx);
            };
            self.spent_nullifiers.insert(key);
            self.staged_aztec_ids.insert(session_id.to_owned());
            entry.tor_routed = tor_active;
            entry.local_proof_verified = false;
            entry.status = AztecZkTlsStatus::ApprovedPreviewStub;
            entry.error_message = Some(
                "Approved locally (preview stub); awaiting real zkTLS verifier and Aztec PXE settlement.".into(),
            );
            format!(
                "Approved unverified preview stub (digest {}…). No funds moved.",
                &digest[..19]
            )
        } else {
            self.staged_aztec_ids.remove(session_id);
            if self
                .expanded_aztec_qr
                .as_ref()
                .is_some_and(|(id, _)| id == session_id)
            {
                self.expanded_aztec_qr = None;
            }
            entry.status = AztecZkTlsStatus::Rejected;
            entry.error_message = Some("Declined by desktop owner.".into());
            "Aztec zkTLS handoff declined safely.".into()
        };
        entry.revision = entry.revision.saturating_add(1);
        entry.updated_at = now_rfc3339(now);
        self.ok_note(note, cx);
    }

    pub(crate) fn open_sphere(
        &mut self,
        sphere: CloakSphere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |w, cx| w.select_sphere(sphere, window, cx));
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
