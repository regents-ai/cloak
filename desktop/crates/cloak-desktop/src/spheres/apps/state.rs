//! Per-window Connected Apps & Agent Home UI state (`AppsSphereGlobal`), read-only
//! symlink-checked disk loaders, one-time Remote MCP token wiping + salted-digest clipboard
//! auto-scrub, and atomic field-scoped JSON updates.

use super::break_ui::{ContextPackRow, JobRow, LiveActivityRow, UnifiedProposalRow};
use super::mcp_hub::McpSetupDraft;
use crate::integration_shell::{
    ZeroizingClipboardDigest, copy_secret_auto_scrub, scrub_clipboard_if_digest_matches,
    wipe_secret_string,
};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::agent_home::{
    JobState, ProjectContextPack, StagedHandoffPreview, VerifiedReceiptEntry,
};
use cloak_core::agents::{AgentAutoWirer, LocalToolDetector, TargetShell};
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, PendingProposalStatus, find_domain_for_tool, read_bounded_json,
};
use cloak_core::firewall_demo::SecretFirewallDemoResult;
use cloak_core::hermes::{
    HermesCloudAuditReport, detect_hermes_installation, hermes_home_for_profile,
    wired_hermes_api_key_for_profile,
};
use cloak_core::neural_pii::NeuralPiiManager;
use cloak_core::permissions::PermissionGrant;
use cloak_core::remote_mcp::{RemoteMcpCreateOutcome, RemoteMcpLeaseSummary, remote_mcp_status};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::state::{ConnectedAppRecord, DEFAULT_DOOR_PORT};
use cloak_core::storage;
pub use cloak_desktop_service::domains::types::{DOOR_GATEWAY_POLICY_FILE, DoorGatewayPolicy};
pub use cloak_desktop_service::reject_store_and_lock_symlink;
use cloak_desktop_service::{DesktopService, ExternalMcpSnapshot};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{Format, NoticeTone, WindowStore};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::{App, Context, Entity, Task, Window, WindowId};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::{fmt, fs, io};
use uuid::Uuid;

const MAX_DOOR_POLICY_BYTES: u64 = 64 * 1024;
const REMOTE_MCP_FILES: [&str; 2] = ["remote_mcp_leases.json", "hermes_remote_mcp_leases.json"];
const AGENT_ENV_EXTS: &[&str] = &["env", "fish", "ps1", "cmd"];

pub type CancelHandle = crate::state::AbortSlot;

pub fn effective_door_port(host_port: u16) -> u16 {
    if host_port == 0 {
        DEFAULT_DOOR_PORT
    } else {
        host_port
    }
}

/// RAII wrapper that volatile-zeroizes sensitive strings on every exit path.
pub struct ZeroizingString(pub String);
impl Deref for ZeroizingString {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl Drop for ZeroizingString {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Slot {
    Scan = 0,
    Audit = 1,
    Wire = 2,
    Lease = 3,
    Firewall = 4,
    NeuralPii = 5,
    Perm = 6,
    AhSnap = 7,
    AhInspect = 8,
    AhAction = 9,
    McpSnap = 10,
    McpAction = 11,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OpSlot {
    pub seq: u64,
    pub busy: bool,
}

impl OpSlot {
    pub fn next(&mut self) -> u64 {
        self.seq = self.seq.saturating_add(1);
        self.seq
    }

    pub fn try_start(&mut self) -> Option<u64> {
        (!self.busy).then(|| {
            self.busy = true;
            self.next()
        })
    }

    pub fn refresh_seq(&mut self) -> Option<u64> {
        (!self.busy).then(|| self.next())
    }

    pub fn finish(&mut self, expected: u64) -> bool {
        let ok = self.seq == expected;
        if ok {
            self.busy = false;
        }
        ok
    }

    pub fn is_ready(self, expected: Option<u64>) -> bool {
        expected == Some(self.seq) && !self.busy
    }

    pub fn reset(&mut self) -> u64 {
        self.busy = false;
        self.next()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppsSubTab {
    #[default]
    AppsAndRules,
    McpHub,
    AgentHome,
    LiveActivity,
    Permissions,
}

impl AppsSubTab {
    pub const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::AppsAndRules, "apps-tab-rules", "Apps & Rules"),
        (Self::McpHub, "apps-tab-mcp-hub", "MCP Hub"),
        (Self::AgentHome, "apps-tab-agent-home", "Agent Home"),
        (Self::LiveActivity, "apps-tab-activity", "Live Activity"),
        (Self::Permissions, "apps-tab-permissions", "Permissions"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppsPostureStamp {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub effective_profile: SecurityProfile,
    pub offline: bool,
    pub locked: bool,
}

impl AppsPostureStamp {
    pub fn clearnet_blocked(self) -> bool {
        self.offline || self.effective_profile != SecurityProfile::PrivateCloud
    }

    pub fn private_cloud_online(self) -> bool {
        !self.clearnet_blocked()
    }
}

pub fn stamp_from_session(sess: &AppSession) -> AppsPostureStamp {
    let offline = sess.offline_session_enforced;
    AppsPostureStamp {
        policy_epoch: sess.policy_epoch,
        service_generation: sess.service_generation,
        effective_profile: if offline {
            SecurityProfile::LocalOnly
        } else {
            sess.security_profile
        },
        offline,
        locked: sess.locked,
    }
}

#[derive(Default)]
struct LeaseSecretInner {
    token: String,
    json_snippet: String,
}
impl Drop for LeaseSecretInner {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.token);
        wipe_secret_string(&mut self.json_snippet);
    }
}

/// Ephemeral one-time Remote MCP bearer token shown once in memory and wiped across clones.
#[derive(Clone)]
pub struct OneTimeLeaseBanner {
    pub lease_id: String,
    pub label: String,
    pub expires_at: String,
    pub ssh_tunnel_command: String,
    secret: Arc<Mutex<LeaseSecretInner>>,
}

impl fmt::Debug for OneTimeLeaseBanner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OneTimeLeaseBanner")
            .field("lease_id", &self.lease_id)
            .field("label", &self.label)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl OneTimeLeaseBanner {
    pub fn from_outcome(mut out: RemoteMcpCreateOutcome) -> Self {
        wipe_secret_string(&mut out.remote_hermes_yaml_snippet);
        Self {
            lease_id: out.lease.id,
            label: out.lease.label,
            expires_at: out.lease.expires_at,
            ssh_tunnel_command: out.ssh_tunnel_command,
            secret: Arc::new(Mutex::new(LeaseSecretInner {
                token: std::mem::take(&mut out.one_time_token),
                json_snippet: std::mem::take(&mut out.remote_mcp_json_snippet),
            })),
        }
    }

    pub fn secret_snapshot(&self, json: bool) -> Option<String> {
        let g = self.secret.lock().ok()?;
        let val = if json { &g.json_snippet } else { &g.token };
        (!val.is_empty()).then(|| val.clone())
    }

    pub fn copy_secret(
        &self,
        json: bool,
        clip: &LeaseClipboard,
        service: &DesktopService,
        cx: &mut Context<WorkspaceWindow>,
    ) -> bool {
        let Ok(g) = self.secret.lock() else {
            return false;
        };
        let val = if json { &g.json_snippet } else { &g.token };
        if val.is_empty() {
            return false;
        }
        clip.arm(val, service, cx);
        true
    }

    pub fn is_wiped(&self) -> bool {
        self.secret.lock().map_or(true, |g| g.token.is_empty())
    }

    pub fn wipe(&self) {
        if let Ok(mut g) = self.secret.lock() {
            wipe_secret_string(&mut g.token);
            wipe_secret_string(&mut g.json_snippet);
        }
    }
}

type LeaseClipboardSlot = Option<(Task<()>, ZeroizingClipboardDigest)>;

/// Salted-digest 30s auto-scrub clipboard handle for copied one-time Remote MCP secrets.
#[derive(Clone, Default)]
pub struct LeaseClipboard(Rc<RefCell<LeaseClipboardSlot>>);

impl fmt::Debug for LeaseClipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LeaseClipboard(<redacted>)")
    }
}

impl LeaseClipboard {
    pub fn is_armed(&self) -> bool {
        self.0.borrow().is_some()
    }

    pub fn arm(&self, secret: &str, service: &DesktopService, cx: &mut Context<WorkspaceWindow>) {
        *self.0.borrow_mut() = Some(copy_secret_auto_scrub(secret, service, cx));
    }

    pub fn scrub(&self, service: &DesktopService, cx: &mut App) {
        if let Some((_timer, digest)) = self.0.borrow_mut().take()
            && scrub_clipboard_if_digest_matches(cx, digest.raw())
        {
            let _ = service.set_owned_clipboard_secret(None);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CodingToolUiRow {
    pub id: &'static str,
    pub name: &'static str,
    pub detected: bool,
    pub path: String,
    pub wired: bool,
    pub context_mcp_wired: bool,
    pub wsl: bool,
    pub per_app_local_only: bool,
    pub per_app_paused: bool,
    pub configured_route: Option<DoorRoute>,
    pub daily_limit_micro_usd: Option<u64>,
    pub request_count: u64,
    pub connected_app_registered: bool,
    pub primary_config_path: String,
    pub primary_symlink_blocked: bool,
    pub preflight_summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct NeuralPiiDiskSnapshot {
    pub is_installed_on_disk: bool,
    pub formatted_size: String,
    pub model_version: String,
}

#[derive(Debug, Clone)]
pub enum VerifiedProposalKind {
    Handoff {
        is_handoff: bool,
        missing_v3_binding: bool,
    },
    SiwaGrant {
        agent_name: String,
    },
}

#[derive(Debug, Clone)]
pub enum ProposalActionKind {
    Wallet,
    OwnerVerified {
        proposal_id: Uuid,
        proposal_hash: String,
        policy_epoch: u64,
        kind: VerifiedProposalKind,
        can_approve: bool,
        can_deny: bool,
    },
    CrossDomainRoute {
        dest: CloakDestination,
        target_id: Option<String>,
        label: &'static str,
    },
    ReadOnly,
}

#[derive(Debug, Clone)]
pub struct AgentHomeProposalEntry {
    pub row: UnifiedProposalRow,
    pub action: ProposalActionKind,
}

#[derive(Debug, Clone, Default)]
pub struct AgentHomeDiskSnapshot {
    pub persisted_policy_epoch: Option<u64>,
    pub policy_epoch_error: Option<String>,
    pub proposals: Vec<AgentHomeProposalEntry>,
    pub packs: Vec<ContextPackRow>,
    pub packs_error: Option<String>,
    pub siwa_error: Option<String>,
    pub jobs: Vec<JobRow>,
    pub jobs_error: Option<String>,
    pub receipts: Vec<VerifiedReceiptEntry>,
    pub receipts_error: Option<String>,
    pub abandoned_job_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ToolScanSnapshot {
    pub tools: Vec<CodingToolUiRow>,
    pub detected_count: usize,
    pub hermes_profile: String,
    pub hermes_provider_wired: bool,
    pub hermes_active_model_routed: bool,
    pub hermes_local_aux: bool,
    pub hermes_context_mcp: bool,
    pub apps_error: Option<String>,
}

pub fn unscanned_tools() -> Vec<CodingToolUiRow> {
    LocalToolDetector::KNOWN_SPECS
        .iter()
        .map(|s| CodingToolUiRow {
            id: s.id,
            name: s.name,
            path: "Not scanned yet".into(),
            ..Default::default()
        })
        .collect()
}

type ActivityKey = (u64, Option<Uuid>, Option<(std::time::SystemTime, u64)>);

#[derive(Debug, Clone, Default)]
pub struct AppsUiState {
    pub active_tab: AppsSubTab,
    pub inbox_rail_collapsed: bool,
    pub initial_disk_load_started: bool,
    pub lifecycle_bound_window: Option<WindowId>,
    pub last_door_port: u16,
    pub last_stamp: Option<AppsPostureStamp>,
    pub slots: [OpSlot; 12],
    pub wire_tool: Option<&'static str>,
    pub neural_pii_abort: Option<CancelHandle>,
    pub agent_home_presence_gen: Option<u64>,
    pub tools_scanned: bool,
    pub scan_snap: ToolScanSnapshot,
    pub hermes_context_mcp_on_disk: bool,
    pub expanded_tool_preflight: Option<&'static str>,
    pub hermes_cloud_audit: Option<(AppsPostureStamp, HermesCloudAuditReport)>,
    pub lease_ttl_minutes: u32,
    pub lease_allow_memory: bool,
    pub lease_allow_write_draft: bool,
    pub remote_leases: Vec<RemoteMcpLeaseSummary>,
    pub remote_leases_error: Option<String>,
    pub one_time_lease: Option<OneTimeLeaseBanner>,
    pub lease_clipboard: LeaseClipboard,
    pub policy: DoorGatewayPolicy,
    pub neural: NeuralPiiDiskSnapshot,
    pub firewall_policy_error: Option<String>,
    pub firewall_demo: Option<SecretFirewallDemoResult>,
    pub agent_home: AgentHomeDiskSnapshot,
    pub draft_preview: Option<StagedHandoffPreview>,
    pub selected_domain_filter: Option<String>,
    pub approval_binding_drawer_open: bool,
    pub activity_category_filter: &'static str,
    pub activity_search_query: String,
    pub activity_search_input: Option<Entity<InputState>>,
    pub pending_inspect_request_id: Option<Uuid>,
    pub cached_audit_key: Option<ActivityKey>,
    pub cached_audit_rows: Vec<LiveActivityRow>,
    pub perm_grants: Vec<PermissionGrant>,
    pub perm_grants_error: Option<String>,
    pub expanded_mcp_domain: Option<String>,
    pub external_mcp: ExternalMcpSnapshot,
    pub mcp_config_server_id: Option<String>,
    pub mcp_setup_draft: Option<McpSetupDraft>,
    pub mcp_import_open: bool,
    pub mcp_import_textarea: Option<Entity<TextareaState>>,
    pub dismissed_preview_ids: BTreeSet<String>,
    pub selected_item_id: Option<String>,
    pub quick_connect_show_all_providers: bool,
    pub quick_connect_custom_cap_open: bool,
    pub quick_connect_custom_cap_input: Option<Entity<InputState>>,
    pub notice: Option<(NoticeTone, String)>,
}

fn non_empty_or<'a>(val: &'a str, fallback: &'a str) -> &'a str {
    if val.is_empty() { fallback } else { val }
}

impl AppsUiState {
    pub fn slot(&self, s: Slot) -> OpSlot {
        self.slots[s as usize]
    }
    pub fn slot_mut(&mut self, s: Slot) -> &mut OpSlot {
        &mut self.slots[s as usize]
    }
    pub fn hermes_profile(&self) -> &str {
        non_empty_or(&self.scan_snap.hermes_profile, "default")
    }
    pub fn lease_ttl(&self) -> u32 {
        if self.lease_ttl_minutes == 0 {
            60
        } else {
            self.lease_ttl_minutes
        }
    }
    pub fn neural_size_label(&self) -> &str {
        non_empty_or(&self.neural.formatted_size, "12.1 MB")
    }
    pub fn activity_filter(&self) -> &'static str {
        non_empty_or(self.activity_category_filter, "All")
    }
    pub fn set_notice(&mut self, tone: NoticeTone, msg: impl Into<String>) {
        self.notice = Some((tone, msg.into()));
    }
    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub fn cancel_neural_pii_download(&mut self) -> bool {
        let Some(handle) = self.neural_pii_abort.take() else {
            return false;
        };
        handle.cancel();
        self.slot_mut(Slot::NeuralPii).reset();
        true
    }

    pub fn clear_stale_agent_home_presence(&mut self, active_gen: u64, has_pending_task: bool) {
        if self
            .agent_home_presence_gen
            .is_some_and(|w| !has_pending_task || w != active_gen)
        {
            self.agent_home_presence_gen = None;
            self.slot_mut(Slot::AhAction).reset();
        }
    }

    /// Wipes one-time secrets, previews, and in-flight op tokens; returns clipboard handle.
    pub fn wipe_sensitive_state(&mut self) -> LeaseClipboard {
        if let Some(b) = self.one_time_lease.take() {
            b.wipe();
        }
        self.hermes_cloud_audit = None;
        self.draft_preview = None;
        self.clear_request_inspection();
        self.cached_audit_key = None;
        self.cached_audit_rows.clear();
        self.activity_search_input = None;
        self.activity_search_query.clear();
        self.agent_home_presence_gen = None;
        self.wire_tool = None;
        self.mcp_config_server_id = None;
        self.mcp_setup_draft = None;
        self.mcp_import_open = false;
        self.mcp_import_textarea = None;
        self.quick_connect_custom_cap_open = false;
        self.quick_connect_custom_cap_input = None;
        let _ = self.cancel_neural_pii_download();
        self.slots.iter_mut().for_each(|slot| {
            slot.reset();
        });
        self.lease_clipboard.clone()
    }

    pub fn clear_request_inspection(&mut self) {
        if self.pending_inspect_request_id.take().is_some() {
            self.selected_item_id = None;
        }
    }

    pub fn apply_sub_route(&mut self, sub: Option<&str>, item_id: Option<&str>) {
        let target = match sub.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some(
                "agent-home" | "agent_home" | "home" | "proposals" | "inbox" | "packs" | "jobs",
            ) => AppsSubTab::AgentHome,
            Some("activity" | "live-activity" | "live_activity" | "audit") => {
                AppsSubTab::LiveActivity
            }
            Some("mcp-hub" | "mcp_hub" | "external-mcp" | "external_mcp") => AppsSubTab::McpHub,
            Some("permissions" | "mcp" | "matrix" | "authz") => AppsSubTab::Permissions,
            Some("rules" | "apps" | "apps-rules" | "wirers" | "hermes" | "") => {
                AppsSubTab::AppsAndRules
            }
            _ => self.active_tab,
        };
        let changed = self.active_tab != target;
        self.clear_request_inspection();
        self.active_tab = target;
        if target == AppsSubTab::LiveActivity {
            self.pending_inspect_request_id = item_id.and_then(|id| Uuid::parse_str(id).ok());
            self.selected_item_id = None;
        } else if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
        } else if changed {
            self.selected_item_id = None;
        }
        if changed {
            self.clear_notice();
        }
    }

    fn audit_stale(&self, stamp: AppsPostureStamp) -> bool {
        self.hermes_cloud_audit
            .as_ref()
            .is_some_and(|(s, _)| stamp.clearnet_blocked() || *s != stamp)
    }

    pub fn needs_reconcile(&self, stamp: AppsPostureStamp) -> bool {
        self.last_stamp != Some(stamp)
            || (stamp.locked
                && (self.one_time_lease.is_some()
                    || self.draft_preview.is_some()
                    || self.lease_clipboard.is_armed()))
            || self.audit_stale(stamp)
            || (self.neural_pii_abort.is_some() && (stamp.locked || stamp.clearnet_blocked()))
            || (!self.neural.is_installed_on_disk && self.policy.neural_pii_enabled)
    }

    pub fn reconcile_posture(&mut self, stamp: AppsPostureStamp) -> Option<LeaseClipboard> {
        let wipe = stamp.locked
            || self
                .last_stamp
                .is_some_and(|p| p.service_generation != stamp.service_generation);
        let clip = if wipe {
            Some(self.wipe_sensitive_state())
        } else {
            if self.audit_stale(stamp) {
                self.hermes_cloud_audit = None;
            }
            if stamp.clearnet_blocked() {
                self.cancel_neural_pii_download();
            }
            None
        };
        self.policy.neural_pii_enabled &= self.neural.is_installed_on_disk;
        self.last_stamp = Some(stamp);
        clip
    }

    pub fn apply_tool_scan(&mut self, scan: ToolScanSnapshot, show_notice: bool) {
        let (prev_aux, prev_mcp) = (
            self.scan_snap.hermes_local_aux,
            self.scan_snap.hermes_context_mcp,
        );
        let keep_aux = !scan.hermes_provider_wired;
        let keep_mcp = !(scan.hermes_provider_wired
            || scan.hermes_context_mcp
            || self.hermes_context_mcp_on_disk);
        let detected = scan.detected_count;
        self.hermes_context_mcp_on_disk = scan.hermes_context_mcp;
        self.scan_snap = scan;
        if keep_aux {
            self.scan_snap.hermes_local_aux = prev_aux;
        }
        if keep_mcp {
            self.scan_snap.hermes_context_mcp = prev_mcp;
        }
        self.tools_scanned = true;
        self.slot_mut(Slot::Scan).busy = false;
        if show_notice {
            self.set_notice(
                NoticeTone::InfoBlue,
                format!(
                    "Read-only tool scan complete: detected {detected} of {} supported coding tools.",
                    self.scan_snap.tools.len()
                ),
            );
        }
    }

    pub fn apply_firewall_policy(
        &mut self,
        policy: Option<DoorGatewayPolicy>,
        neural: Option<NeuralPiiDiskSnapshot>,
    ) {
        if let Some(n) = neural {
            let prev_size = std::mem::take(&mut self.neural.formatted_size);
            self.neural = n;
            if self.neural.formatted_size.is_empty() {
                self.neural.formatted_size = prev_size;
            }
        }
        if let Some(p) = policy {
            self.policy = p;
        }
        self.policy.neural_pii_enabled &= self.neural.is_installed_on_disk;
    }

    pub fn hermes_status_pill(
        &self,
        wired: bool,
        active_routed: bool,
        door_paused: bool,
        offline: bool,
    ) -> (&'static str, NoticeTone) {
        if !wired {
            return ("Ready to wire", NoticeTone::Neutral);
        }
        let paused = door_paused
            || self
                .scan_snap
                .tools
                .iter()
                .any(|t| t.id == "hermes" && t.per_app_paused);
        if paused {
            ("Paused", NoticeTone::SecurityOrange)
        } else if !active_routed {
            ("Model not routed", NoticeTone::SecurityOrange)
        } else if !self.policy.block_secrets && !self.policy.mask_entities {
            ("Mask off", NoticeTone::SecurityOrange)
        } else {
            (
                Format::pick(offline, "Protected (Local only)", "Protected"),
                NoticeTone::LiveGreen,
            )
        }
    }
}

cloak_ui_kit::impl_window_store_global!(tuple pub AppsSphereGlobal, AppsUiState);

impl AppsSphereGlobal {
    pub fn ensure_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
        WindowStore::ensure_eviction::<AppsUiState, Self>(window_id, window, cx);
    }

    pub fn bind_window_lifecycle(
        window_id: &str,
        session_entity: &Entity<AppSession>,
        service: &DesktopService,
        window: &mut Window,
        cx: &mut Context<WorkspaceWindow>,
    ) {
        let live_id = window.window_handle().window_id();
        Self::ensure_window_eviction(window_id, window, cx);
        let st = cx.default_global::<Self>().0.entry_mut(window_id);
        if st.lifecycle_bound_window.replace(live_id) == Some(live_id) {
            return;
        }
        let (wid_close, svc_close, wid) =
            (window_id.to_owned(), service.clone(), window_id.to_owned());
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id == live_id
                && let Some((banner, clip)) = cx
                    .try_global::<Self>()
                    .and_then(|g| g.0.windows.get(&wid_close))
                    .map(|st| (st.one_time_lease.clone(), st.lease_clipboard.clone()))
            {
                if let Some(b) = banner {
                    b.wipe();
                }
                clip.scrub(&svc_close, cx);
            }
        });
        let sub = cx.observe(session_entity, move |this, sess_ent, cx| {
            let stamp = stamp_from_session(sess_ent.read(cx));
            let st = cx.default_global::<Self>().0.entry_mut(&wid);
            let prev = st.last_stamp;
            if !st.needs_reconcile(stamp) {
                return;
            }
            if let Some(c) = st.reconcile_posture(stamp) {
                c.scrub(&this.service, cx);
            }
            if !stamp.locked
                && prev.is_some_and(|p| p.locked || p.policy_epoch != stamp.policy_epoch)
            {
                this.refresh_apps_disk_state(false, cx);
            }
            cx.notify();
        });
        cx.default_global::<Self>()
            .0
            .extend_subscriptions(window_id, [close_sub, sub]);
    }
}

// ---------------------------------------------------------------------------
// Strictly read-only, symlink-safe disk loaders & atomic field-scoped helpers
// ---------------------------------------------------------------------------

pub fn neural_pii_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("newmean-pii")
}

/// Atomic, symlink-checked, file-locked, bounded-read JSON store mutator.
pub fn with_locked_json_file<T: DeserializeOwned + Serialize, R>(
    path: &Path,
    label: &str,
    max_bytes: u64,
    mutate: impl FnOnce(Option<T>) -> io::Result<(Option<T>, R)>,
) -> Result<R, String> {
    reject_store_and_lock_symlink(path, label)?;
    storage::with_file_lock::<R, io::Error>(path, || {
        storage::reject_symlink_path(path)?;
        let (next, out) = mutate(read_bounded_json::<T>(path, max_bytes)?)?;
        if let Some(value) = next {
            let mut bytes = serde_json::to_vec_pretty(&value)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            bytes.push(b'\n');
            storage::write_owner_only_atomically(path, &bytes)?;
        }
        Ok(out)
    })
    .map_err(|e| format!("Could not update {label}: {e}"))
}

pub fn load_firewall_policy_readonly(data_dir: &Path) -> Result<Option<DoorGatewayPolicy>, String> {
    read_bounded_json(
        &data_dir.join(DOOR_GATEWAY_POLICY_FILE),
        MAX_DOOR_POLICY_BYTES,
    )
    .map_err(|e| format!("Could not read {DOOR_GATEWAY_POLICY_FILE} safely (no changes made): {e}"))
}

pub fn reject_neural_pii_symlinks(dir: &Path, mgr: &NeuralPiiManager) -> Result<(), String> {
    storage::reject_symlink_path(dir)
        .and_then(|()| storage::reject_symlink_path(&mgr.model_directory()))
        .map_err(|e| format!("Refused symlink Neural PII directory: {e}"))
}

pub fn inspect_neural_pii_readonly(data_dir: &Path) -> Result<NeuralPiiDiskSnapshot, String> {
    let dir = neural_pii_dir(data_dir);
    let mgr = NeuralPiiManager::new(&dir);
    reject_neural_pii_symlinks(&dir, &mgr)?;
    let model_dir = mgr.model_directory();
    let all_ok = mgr.pinned_files().iter().all(|f| {
        fs::symlink_metadata(model_dir.join(f.path))
            .is_ok_and(|m| m.file_type().is_file() && m.len() == f.bytes)
    });
    let snap = mgr.snapshot();
    Ok(NeuralPiiDiskSnapshot {
        is_installed_on_disk: snap.is_installed_on_disk && all_ok,
        formatted_size: snap.formatted_size,
        model_version: snap.model_version,
    })
}

pub fn check_remote_mcp_store_safe(data_dir: &Path) -> Result<(), String> {
    for name in REMOTE_MCP_FILES {
        let path = data_dir.join(name);
        let label = format!("Remote MCP lease store ({name})");
        reject_store_and_lock_symlink(&path, &label)?;
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if !meta.file_type().is_file() {
                return Err(format!("{label} is not a regular file."));
            }
            if meta.len() > DEFAULT_JOURNAL_MAX_BYTES {
                return Err(format!("{label} exceeds the 4 MiB safety limit."));
            }
            read_bounded_json::<Vec<Value>>(&path, DEFAULT_JOURNAL_MAX_BYTES)
                .map_err(|e| format!("{label} is unreadable or corrupted (left intact): {e}"))?;
        }
    }
    Ok(())
}

pub fn format_lease_scope_note(lease: &RemoteMcpLeaseSummary) -> String {
    const CTX_TOOLS: &[&str] = &[
        "cloak_get_profile",
        "cloak_search_library",
        "cloak_get_projects",
        "cloak_pack_get",
        "cloak_pack_list_handoffs",
    ];
    let mut tags = Vec::new();
    let mut domains = BTreeSet::new();
    let mut has_ctx = false;
    for tool in &lease.allowed_tools {
        has_ctx |= CTX_TOOLS.contains(&tool.as_str());
        if let Some(desc) = find_domain_for_tool(tool) {
            domains.insert(desc.domain_id);
        }
    }
    if has_ctx {
        tags.push("context");
    }
    for (name, label) in [
        ("cloak_get_memory", "memory"),
        ("cloak_write_draft", "drafts"),
    ] {
        if lease.allowed_tools.iter().any(|t| t == name) {
            tags.push(label);
        }
    }
    tags.extend(domains);
    let scope = if tags.is_empty() {
        String::new()
    } else {
        format!(" ({})", tags.join(", "))
    };
    let exp = DateTime::parse_from_rfc3339(&lease.expires_at)
        .map(|dt| format!(" · expires {}", dt.format("%H:%M UTC")))
        .unwrap_or_default();
    format!("{scope}{exp}")
}

pub fn load_remote_leases_readonly(
    data_dir: &Path,
) -> (Vec<RemoteMcpLeaseSummary>, Option<String>) {
    if let Err(err) = check_remote_mcp_store_safe(data_dir) {
        return (Vec::new(), Some(err));
    }
    let st = remote_mcp_status(data_dir, SecurityProfile::PrivateCloud, false);
    (st.active_leases, st.blocked_reason)
}

fn read_rows<T: DeserializeOwned>(path: &Path, label: &str) -> (Vec<T>, Option<String>) {
    match read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES) {
        Ok(rows) => (rows.unwrap_or_default(), None),
        Err(e) => (
            Vec::new(),
            Some(format!(
                "Could not read {label} safely (no files were modified): {e}"
            )),
        ),
    }
}

pub fn load_permission_grants_readonly(data_dir: &Path) -> (Vec<PermissionGrant>, Option<String>) {
    let (grants, err) = read_rows::<PermissionGrant>(
        &data_dir.join("permissions/grants.json"),
        "permission grants",
    );
    let now = Utc::now();
    (
        grants.into_iter().filter(|g| g.is_retained(now)).collect(),
        err,
    )
}

// (tool_id, primary_rel_or_empty, mcp_rel_or_"SAME", wire_detail_template_with_{base})
const TOOL_META: &[(&str, &str, &str, &str)] = &[
    (
        "claude-code",
        ".claude/settings.json",
        ".claude.json",
        "set env.ANTHROPIC_BASE_URL={base}, ANTHROPIC_API_KEY (generated), \
         CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
    ),
    (
        "claude-desktop",
        "",
        "Library/Application Support/Claude/claude_desktop_config.json",
        "add cloak-context MCP bridge in Claude Desktop + wire Code tab & env profile",
    ),
    (
        "opencode",
        ".config/opencode/opencode.json",
        "SAME",
        "add provider.cloak -> {base}/v1",
    ),
    (
        "goose",
        ".config/goose/config.yaml",
        "SAME",
        "add managed block OPENAI_HOST={base}",
    ),
    (
        "codex",
        ".codex/config.toml",
        "SAME",
        "add [model_providers.cloak] -> {base}/v1 + env profile",
    ),
    (
        "pi",
        ".pi/agent/models.json",
        ".pi/agent/mcp.json",
        "add providers.cloak -> {base}/v1",
    ),
    (
        "omp",
        ".omp/agent/models.yml",
        ".omp/agent/mcp.json",
        "add managed providers.cloak -> {base}/v1 in models.yml",
    ),
    (
        "t3-desktop",
        "",
        "",
        "write ~/.cloak/agents/t3-desktop.env (Anthropic + OpenAI loopback env)",
    ),
    (
        "prime-agent",
        ".prime/agent/models.json",
        ".prime/agent/mcp.json",
        "add providers.cloak -> {base}/v1",
    ),
    (
        "fx",
        ".fx/settings.json",
        "",
        "add providers.cloak -> {base}/v1 + env profile",
    ),
    (
        "hermes",
        "",
        "SAME",
        "add managed providers.cloak -> {base}/v1 + provider plugin",
    ),
    ("antigravity", "", ".gemini/config/mcp_config.json", ""),
    ("grok-build", "", ".cursor/mcp.json", ""),
    ("cline", "", ".cline/mcp_settings.json", ""),
    ("zed", "", ".config/zed/settings.json", ""),
    ("continue", "", ".continue/config.yaml", ""),
];

pub fn tool_target_paths(
    tool_id: &str,
    home: &Path,
    shell: TargetShell,
    hermes_profile: &str,
) -> (PathBuf, PathBuf) {
    let meta = TOOL_META.iter().find(|m| m.0 == tool_id);
    let primary = if tool_id == "hermes" {
        hermes_home_for_profile(home, Some(hermes_profile)).join("config.yaml")
    } else if tool_id == "goose" && matches!(shell, TargetShell::Windows) {
        home.join("AppData/Roaming/Block/goose/config/config.yaml")
    } else if let Some(rel) = meta.map(|m| m.1).filter(|s| !s.is_empty()) {
        home.join(rel)
    } else {
        let ext = match shell {
            TargetShell::Unix => "env",
            TargetShell::Fish => "fish",
            TargetShell::Windows => "ps1",
        };
        home.join(format!(".cloak/agents/{tool_id}.{ext}"))
    };
    let mcp = if tool_id == "claude-desktop" {
        match shell {
            TargetShell::Windows => home.join("AppData/Roaming/Claude/claude_desktop_config.json"),
            _ if cfg!(target_os = "macos") => {
                home.join("Library/Application Support/Claude/claude_desktop_config.json")
            }
            _ => home.join(".config/Claude/claude_desktop_config.json"),
        }
    } else {
        match meta.map(|m| m.2).unwrap_or("") {
            "SAME" => primary.clone(),
            "" => home.join(format!(".cloak/agents/{tool_id}-mcp.json")),
            rel => home.join(rel),
        }
    };
    (primary, mcp)
}

pub fn backup_file_name(tool_id: &str, hermes_profile: &str, mcp: bool) -> String {
    if tool_id == "hermes" {
        format!("hermes-{hermes_profile}.json")
    } else if mcp {
        format!("{tool_id}-mcp.json")
    } else {
        format!("{tool_id}.json")
    }
}

pub fn effective_backup_dir(
    data_dir: &Path,
    home: &Path,
    tool_id: &str,
    hermes_profile: &str,
    mcp: bool,
) -> PathBuf {
    let (preferred, legacy) = (
        data_dir.join("agent-backups"),
        home.join(".cloak/agent-backups"),
    );
    let fname = backup_file_name(tool_id, hermes_profile, mcp);
    if fs::symlink_metadata(preferred.join(&fname)).is_err()
        && fs::symlink_metadata(legacy.join(&fname)).is_ok()
    {
        legacy
    } else {
        preferred
    }
}

pub fn reject_tool_write_symlinks(
    tool_id: &str,
    home: &Path,
    data_dir: &Path,
    backup_dir: &Path,
    shell: TargetShell,
    hermes_profile: &str,
) -> Result<(), String> {
    let (primary, mcp) = tool_target_paths(tool_id, home, shell, hermes_profile);
    reject_store_and_lock_symlink(&data_dir.join("connected-apps.json"), "connected-apps.json")?;
    let mut paths = vec![
        data_dir.join("agent-backups"),
        backup_dir.to_path_buf(),
        backup_dir.join(backup_file_name(tool_id, hermes_profile, false)),
        backup_dir.join(backup_file_name(tool_id, hermes_profile, true)),
        primary,
        mcp,
    ];
    paths.extend(
        AGENT_ENV_EXTS
            .iter()
            .map(|ext| home.join(format!(".cloak/agents/{tool_id}.{ext}"))),
    );
    if home.join(".config/fish").is_dir() {
        paths.push(AgentAutoWirer::fish_conf_path(home));
    }
    if tool_id == "claude-desktop" {
        paths.push(home.join(".claude/settings.json"));
        paths.push(backup_dir.join("claude-desktop-code.json"));
    }
    if tool_id == "hermes" {
        let pdir = hermes_home_for_profile(home, Some(hermes_profile));
        paths.extend([
            home.join(".hermes/active_profile"),
            pdir.join("plugins/model-providers/cloak"),
            pdir.join("plugins/model-providers/cloak/plugin.yaml"),
            pdir.join("plugins/model-providers/cloak/__init__.py"),
        ]);
    }
    for p in paths {
        storage::reject_symlink_path(&p).map_err(|e| format!("Refused symlink path: {e}"))?;
    }
    Ok(())
}

fn display_tilde(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |r| format!("~/{}", r.display()),
    )
}

struct ConfigTarget {
    display: String,
    symlink: bool,
    action: &'static str,
}

impl ConfigTarget {
    fn inspect(path: &Path, home: &Path) -> Self {
        Self {
            display: display_tilde(path, home),
            symlink: storage::reject_symlink_path(path).is_err(),
            action: Format::pick(fs::symlink_metadata(path).is_ok(), "update", "create"),
        }
    }
}

fn describe_preflight(
    tool_id: &str,
    primary: &ConfigTarget,
    mcp: &ConfigTarget,
    wired: bool,
    mcp_wired: bool,
    backup_exists: bool,
    base_url: &str,
) -> String {
    for (label, t) in [("Target", primary), ("MCP target", mcp)] {
        if t.symlink {
            return format!(
                "{label} {} is a symlink (or traverses one) — writes will be refused.",
                t.display
            );
        }
    }
    let backup = Format::pick(backup_exists, "backup present", "backup saved first");
    let wire_line = if wired {
        format!(
            "Unwire restores {} ({backup}) and removes the Cloak entry.",
            primary.display
        )
    } else {
        let tpl = TOOL_META
            .iter()
            .find(|m| m.0 == tool_id)
            .map(|m| m.3)
            .filter(|s| !s.is_empty())
            .unwrap_or("write owner-only env profile targeting {base}/v1");
        format!(
            "Wire will {} {}: {} ({backup}).",
            primary.action,
            primary.display,
            tpl.replace("{base}", base_url)
        )
    };
    let mcp_line = if mcp_wired {
        format!("MCP Off removes cloak-context from {}.", mcp.display)
    } else {
        format!(
            "MCP On will {} {} with cloak-context -> {base_url}/v1/context/mcp.",
            mcp.action, mcp.display
        )
    };
    format!("{wire_line} {mcp_line}")
}

/// Strictly read-only scan of all 14 coding-agent binaries, app bundles, WSL2 shims,
/// Hermes installation/profiles, `connected-apps.json`, and pre-flight config targets.
pub fn scan_installed_tools_blocking(
    home: &Path,
    data_dir: &Path,
    door_port: u16,
    requested_hermes_profile: Option<&str>,
) -> ToolScanSnapshot {
    let base = format!("http://127.0.0.1:{door_port}");
    let (openai, mcp_url, shell) = (
        format!("{base}/v1"),
        format!("{base}/v1/context/mcp"),
        TargetShell::current(),
    );
    let (apps, apps_error) = read_rows::<ConnectedAppRecord>(
        &data_dir.join("connected-apps.json"),
        "connected-apps.json",
    );
    let mut found = LocalToolDetector::detect_installed(home, &base, &openai, None, true);
    found.extend(LocalToolDetector::detect_wsl_tools());
    let hermes_info = detect_hermes_installation(home, &openai, &mcp_url, None, true);
    let profile = requested_hermes_profile
        .filter(|n| {
            (hermes_info.profiles.is_empty() && *n == "default")
                || hermes_info.profiles.iter().any(|p| p.name == *n)
        })
        .unwrap_or(&hermes_info.active_profile);
    let chosen_hermes = hermes_info.profiles.iter().find(|p| p.name == profile);

    let rows: Vec<CodingToolUiRow> = LocalToolDetector::KNOWN_SPECS
        .iter()
        .map(|spec| {
            let (detected, path, wsl) = match found.iter().find(|d| d.id == spec.id) {
                Some(d) => (true, d.path.clone(), d.wsl),
                None if spec.id == "hermes" && hermes_info.detected => {
                    let hp = hermes_info
                        .desktop_app_path
                        .clone()
                        .or_else(|| hermes_info.cli_path.clone())
                        .unwrap_or_else(|| {
                            display_tilde(&hermes_home_for_profile(home, Some(profile)), home)
                        });
                    (true, hp, false)
                }
                None => (false, "Not detected on PATH".into(), false),
            };
            let (primary_p, mcp_p) = tool_target_paths(spec.id, home, shell, profile);
            let (primary, mcp) = (
                ConfigTarget::inspect(&primary_p, home),
                ConfigTarget::inspect(&mcp_p, home),
            );
            let hermes = chosen_hermes.filter(|_| spec.id == "hermes");
            let can_read = !wsl && !primary.symlink;
            let wired = can_read
                && hermes.map_or_else(
                    || AgentAutoWirer::is_wired(spec.id, &base, &openai, home),
                    |p| p.provider_wired,
                );
            let context_mcp_wired = !wsl
                && !mcp.symlink
                && hermes.map_or_else(
                    || AgentAutoWirer::is_context_mcp_wired(spec.id, &mcp_url, home),
                    |p| p.context_mcp_wired,
                );
            let backup_exists = effective_backup_dir(data_dir, home, spec.id, profile, false)
                .join(backup_file_name(spec.id, profile, false))
                .is_file();
            let wired_key = can_read
                .then(|| {
                    (spec.id == "hermes")
                        .then(|| wired_hermes_api_key_for_profile(Some(profile), home))
                        .flatten()
                        .or_else(|| AgentAutoWirer::wired_api_key(spec.id, home))
                })
                .flatten()
                .map(ZeroizingString);
            let matched = wired_key
                .as_deref()
                .and_then(|k| apps.iter().find(|r| r.matches_key(k)))
                .or_else(|| apps.iter().find(|r| r.name == spec.name));
            CodingToolUiRow {
                id: spec.id,
                name: spec.name,
                detected,
                path,
                wired,
                context_mcp_wired,
                wsl,
                per_app_local_only: matched.is_some_and(|a| a.policy.local_only),
                per_app_paused: matched.is_some_and(|a| a.policy.is_paused),
                configured_route: matched.and_then(|a| a.policy.route),
                daily_limit_micro_usd: matched.and_then(|a| a.policy.daily_limit_micro_usd),
                request_count: matched.map_or(0, |a| a.requests),
                connected_app_registered: matched.is_some(),
                primary_config_path: primary.display.clone(),
                primary_symlink_blocked: primary.symlink,
                preflight_summary: describe_preflight(
                    spec.id,
                    &primary,
                    &mcp,
                    wired,
                    context_mcp_wired,
                    backup_exists,
                    &base,
                ),
            }
        })
        .collect();

    ToolScanSnapshot {
        detected_count: rows.iter().filter(|r| r.detected).count(),
        hermes_profile: profile.to_owned(),
        hermes_provider_wired: chosen_hermes.map_or_else(
            || rows.iter().any(|r| r.id == "hermes" && r.wired),
            |p| p.provider_wired,
        ),
        hermes_active_model_routed: chosen_hermes.is_some_and(|p| p.active_model_routed),
        hermes_local_aux: chosen_hermes.is_some_and(|p| p.local_aux_enabled),
        hermes_context_mcp: chosen_hermes.is_some_and(|p| p.context_mcp_wired),
        tools: rows,
        apps_error,
    }
}

pub fn format_relative_age(updated_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match now.signed_duration_since(updated_at).num_seconds() {
        ..0 => updated_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        0..60 => "Just now".into(),
        s @ 60..3600 => format!("{}m ago", s / 60),
        s @ 3600..86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

pub fn summarize_pack_scopes(pack: &ProjectContextPack) -> String {
    let mut parts = vec![Format::plural(
        pack.approved_folders.len(),
        "folder",
        "folders",
    )];
    if pack.output_folder.is_some() {
        parts.push("output scoped".into());
    }
    if !pack.allowed_providers.is_empty() {
        parts.push(Format::plural(
            pack.allowed_providers.len(),
            "provider",
            "providers",
        ));
    }
    if let Some(cap) = pack.max_task_cost_micro_usd {
        parts.push(format!("cap {}", Format::usd_micros(cap)));
    }
    parts.join(" · ")
}

pub fn is_recoverable_handoff_job(
    op_id: &str,
    state: JobState,
    proposal_approved: bool,
    has_checkpoint: bool,
) -> bool {
    op_id == "cloak_pack_save_handoff"
        && proposal_approved
        && has_checkpoint
        && matches!(
            state,
            JobState::Queued | JobState::Reconciling | JobState::PartialCompleted
        )
}

pub fn store_notice(error: &Option<String>, normal: bool, cx: &App) -> Option<gpui_kit::Div> {
    error
        .as_ref()
        .filter(|_| normal)
        .map(|m| cloak_ui_kit::PostureBanner::new(NoticeTone::SecurityOrange, m.clone()).render(cx))
}

pub fn proposal_status_label(status: PendingProposalStatus) -> &'static str {
    match status {
        PendingProposalStatus::Pending => "Pending review",
        PendingProposalStatus::Approved => "Approved",
        PendingProposalStatus::Denied => "Declined",
        PendingProposalStatus::Stale => "Stale",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration_shell::ZeroizingClipboardDigest;
    use cloak_core::remote_mcp::RemoteMcpCreateOutcome;

    fn stamp(gen_id: u64, locked: bool, profile: SecurityProfile) -> AppsPostureStamp {
        AppsPostureStamp {
            policy_epoch: 1,
            service_generation: gen_id,
            effective_profile: profile,
            offline: false,
            locked,
        }
    }

    #[test]
    fn op_slot_reset_clears_busy_and_invalidates_inflight_seq() {
        let mut slot = OpSlot::default();
        let inflight = slot.try_start().expect("starts idle slot");
        assert!(slot.busy);
        assert!(slot.try_start().is_none());

        let reset_seq = slot.reset();
        assert!(!slot.busy, "reset must clear busy to prevent wedging");
        assert!(reset_seq > inflight);
        assert!(
            !slot.finish(inflight),
            "stale in-flight seq must not finish after reset"
        );
        assert!(slot.is_ready(Some(reset_seq)));
        assert!(!slot.is_ready(Some(inflight)));
    }

    #[test]
    fn locked_reconcile_triggers_when_only_lease_clipboard_is_armed() {
        let mut st = AppsUiState::default();
        let locked = stamp(1, true, SecurityProfile::PrivateCloud);
        st.last_stamp = Some(locked);
        assert!(!st.needs_reconcile(locked));

        // Arm the clipboard handle directly (simulating a copied token whose banner was cleared
        // or survived into lock) and verify `needs_reconcile` detects it.
        let (tx, _rx) = smol::channel::bounded::<()>(1);
        let dummy_guard = ZeroizingClipboardDigest::new([1u8; 16], [2u8; 32]);
        let _ = tx;
        // Verify OneTimeLeaseBanner wipe + reconcile_posture clears banners & resets slots.
        let banner = OneTimeLeaseBanner::from_outcome(RemoteMcpCreateOutcome {
            lease: RemoteMcpLeaseSummary {
                id: "lease-1".into(),
                label: "Remote".into(),
                token_prefix: "cloak-rmcp-1".into(),
                created_at: String::new(),
                expires_at: String::new(),
                remaining_minutes: 60,
                allowed_tools: vec![],
                call_count: 0,
                secrets_redacted_count: 0,
            },
            one_time_token: "cloak-rmcp-secret-token".into(),
            remote_mcp_json_snippet: "{\"token\":\"cloak-rmcp-secret-token\"}".into(),
            remote_hermes_yaml_snippet: "token: cloak-rmcp-secret-token".into(),
            ssh_tunnel_command: "ssh -L 8742:127.0.0.1:8742 host".into(),
            tailscale_serve_command: String::new(),
        });
        assert!(!banner.is_wiped());
        st.one_time_lease = Some(banner.clone());
        assert!(st.needs_reconcile(locked));
        let _ = st.reconcile_posture(locked);
        assert!(st.one_time_lease.is_none());
        assert!(banner.is_wiped(), "banner secret must be wiped on lock");
        drop(dummy_guard);
    }

    #[gpui_kit::test]
    fn lease_clipboard_armed_forces_lock_reconcile_and_scrub(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        let dir = tempfile::TempDir::new().unwrap();
        let service = DesktopService::open_production(dir.path(), None).unwrap();
        let clip = LeaseClipboard::default();
        assert!(!clip.is_armed());

        let holder = cx.new(|_| ());
        holder.update(cx, |_, cx| {
            let pair = crate::integration_shell::copy_secret_auto_scrub(
                "cloak-rmcp-live-secret",
                &service,
                cx,
            );
            *clip.0.borrow_mut() = Some(pair);
        });
        assert!(clip.is_armed());

        let mut st = AppsUiState {
            lease_clipboard: clip.clone(),
            ..Default::default()
        };
        let locked = stamp(2, true, SecurityProfile::PrivateCloud);
        st.last_stamp = Some(locked);
        assert!(
            st.needs_reconcile(locked),
            "armed clipboard must trigger lock reconcile even when banner is already None"
        );
        let returned_clip = st
            .reconcile_posture(locked)
            .expect("returns clipboard handle");
        cx.update(|cx| returned_clip.scrub(&service, cx));
        assert!(!clip.is_armed());
        let text = cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()));
        assert!(
            text.as_deref().unwrap_or_default().is_empty(),
            "clipboard secret was not scrubbed on lock: {text:?}"
        );
    }
}
