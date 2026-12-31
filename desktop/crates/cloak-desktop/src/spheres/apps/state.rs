//! Per-window Connected Apps UI state (`AppsSphereGlobal`), read-only symlink-checked loaders,
//! one-time Remote MCP token wiping + clipboard auto-scrub, and service-owned tool/firewall ops.

use super::agent_home::PeerPatchState;
use super::break_ui::{ContextPackRow, JobRow, LiveActivityRow, UnifiedProposalRow};
use super::mcp_hub::McpSetupDraft;
use crate::integration_shell::{
    ZeroizingClipboardDigest, copy_secret_auto_scrub, scrub_clipboard_if_digest_matches,
    wipe_secret_string,
};
use crate::state::AppSession;
use chrono::{DateTime, Utc};
use cloak_core::agent_home::{
    JobState, ProjectContextPack, StagedHandoffPreview, VerifiedReceiptEntry,
};
use cloak_core::agents::{
    AgentAutoWirer, DetectedCodingTool, LocalToolDetector, PrimeModelProfile,
    SubagentDelegationConfig, SubagentDelegationStatus, TargetShell, ToolSpec,
};
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, PendingProposalStatus, find_domain_for_tool, read_bounded_json,
};
use cloak_core::hermes::{
    HERMES_MCP_END, HERMES_MCP_START, HermesCloudAuditReport, HermesWireOptions,
    detect_hermes_installation, hermes_home_for_profile, unwire_hermes, unwire_hermes_context_mcp,
    wire_hermes, wire_hermes_context_mcp, wired_hermes_api_key, wired_hermes_api_key_for_profile,
};
use cloak_core::neural_pii::{NeuralPiiManager, NeuralPiiStatus};
use cloak_core::permissions::PermissionGrant;
use cloak_core::remote_mcp::{RemoteMcpCreateOutcome, RemoteMcpLeaseSummary, remote_mcp_status};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::state::{CloakConfig, DEFAULT_DOOR_PORT, generate_app_api_key};
use cloak_core::storage;
use cloak_desktop_service::domains::host_fs_ops;
use cloak_desktop_service::domains::types::DoorGatewayConfig;
pub use cloak_desktop_service::domains::types::{DOOR_GATEWAY_POLICY_FILE, DoorGatewayPolicy};
pub use cloak_desktop_service::reject_store_and_lock_symlink;
use cloak_desktop_service::{
    DesktopService, ExternalMcpSnapshot, cloud_route_effective_for_tool, cloud_route_short_label,
};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{Format, NoticeTone, PostureBanner, WindowStore};
use gpui_kit::component::input::TextareaState;
use gpui_kit::{App, Context, Entity, Task, Window, WindowId};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

mod wiring;
#[cfg(feature = "pack-work-markets")]
pub use wiring::wire_coding_tool_for_door;
pub use wiring::{
    ToolChange, ToolConfigRevision, add_mcp_to_agents, execute_batch_cloud_connect,
    execute_tool_change, scan_installed_tools_blocking,
};

const REMOTE_MCP_FILES: [&str; 2] = ["remote_mcp_leases.json", "hermes_remote_mcp_leases.json"];
const AGENT_ENV_EXTS: &[&str] = &["env", "fish", "ps1", "cmd"];

pub type CancelHandle = crate::state::AbortSlot;

pub fn effective_door_port(p: u16) -> u16 {
    if p == 0 { DEFAULT_DOOR_PORT } else { p }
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
    AhPeerPatch = 12,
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
    pub fn finish(&mut self, exp: u64) -> bool {
        let ok = self.seq == exp;
        if ok {
            self.busy = false;
        }
        ok
    }
    pub fn is_ready(self, exp: Option<u64>) -> bool {
        exp == Some(self.seq) && !self.busy
    }
    pub fn reset(&mut self) -> u64 {
        self.busy = false;
        self.next()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveActivityViewMode {
    #[default]
    Events,
    Routing,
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
    pub const ALL: [(Self, &'static str, &'static str); 4] = [
        (Self::AppsAndRules, "apps-tab-rules", "Apps & Rules"),
        (Self::McpHub, "apps-tab-mcp-hub", "MCP Hub"),
        (Self::LiveActivity, "apps-tab-activity", "Live Activity"),
        (Self::Permissions, "apps-tab-permissions", "Agent Firewall"),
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

pub enum LeaseResult {
    Created(Result<OneTimeLeaseBanner, String>),
    Revoked(String, Result<usize, String>),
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

#[derive(Clone)]
pub enum KeyTarget {
    Local {
        app: Uuid,
        port: u16,
        copy_note: &'static str,
    },
    Remote {
        id: String,
        expires_at: String,
        tunnel: String,
    },
}

#[derive(Clone)]
pub struct OneTimeLeaseBanner {
    pub target: KeyTarget,
    pub label: String,
    secret: Arc<Mutex<LeaseSecretInner>>,
}

impl fmt::Debug for OneTimeLeaseBanner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OneTimeLeaseBanner")
            .field("label", &self.label)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl OneTimeLeaseBanner {
    pub fn create_local(
        service: &DesktopService,
        generation: u64,
        label: String,
        port: u16,
    ) -> Result<Self, String> {
        let mut secret = LeaseSecretInner {
            token: generate_app_api_key(),
            json_snippet: String::new(),
        };
        let app = service.add_local_connected_app(generation, &label, &secret.token)?;
        secret.json_snippet = format!(
            concat!(
                r#"{{"mcpServers":{{"cloak":{{"type":"http","url":"http://127.0.0.1:{}/v1/context/mcp","#,
                r#""headers":{{"Authorization":"Bearer {}"}}}}}}}}"#
            ),
            port, secret.token
        );
        Ok(Self {
            target: KeyTarget::Local {
                app,
                port,
                copy_note: "Copy the key or MCP settings before choosing Done.",
            },
            label,
            secret: Arc::new(Mutex::new(secret)),
        })
    }

    pub fn from_outcome(mut out: RemoteMcpCreateOutcome) -> Self {
        wipe_secret_string(&mut out.remote_hermes_yaml_snippet);
        Self {
            label: out.lease.label,
            target: KeyTarget::Remote {
                id: out.lease.id,
                expires_at: out.lease.expires_at,
                tunnel: out.ssh_tunnel_command,
            },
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
    pub fn copy_secret<V: 'static>(
        &self,
        json: bool,
        clip: &LeaseClipboard,
        service: &DesktopService,
        cx: &mut Context<V>,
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
    pub fn arm<V: 'static>(&self, secret: &str, service: &DesktopService, cx: &mut Context<V>) {
        *self.0.borrow_mut() = Some(copy_secret_auto_scrub(secret, service, cx));
    }
    pub fn scrub(&self, service: &DesktopService, cx: &mut App) {
        if let Some((_t, digest)) = self.0.borrow_mut().take()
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
    pub profile_only: bool,
    pub path: String,
    pub wired: bool,
    pub context_mcp_wired: bool,
    pub mcp_entry_present: bool,
    pub wsl: bool,
    pub per_app_local_only: bool,
    pub per_app_paused: bool,
    pub configured_route: Option<DoorRoute>,
    pub daily_limit_micro_usd: Option<u64>,
    pub registration: Option<(Uuid, Uuid)>,
    pub unsaved: bool,
    pub removed: bool,
    pub primary_config_path: String,
    pub primary_symlink_blocked: bool,
    pub mcp_symlink_blocked: bool,
    pub preflight_summary: String,
    pub delegation: Option<Box<SubagentDelegationStatus>>,
    pub config_revision: Option<ToolConfigRevision>,
}

impl CodingToolUiRow {
    pub fn can_add_mcp(&self) -> bool {
        self.detected
            && !self.profile_only
            && !self.context_mcp_wired
            && !self.mcp_entry_present
            && !self.wsl
            && !self.primary_symlink_blocked
            && !self.mcp_symlink_blocked
            && !self.per_app_paused
            && !self.removed
            && !self.unsaved
            && self.config_revision.is_some()
            && AgentAutoWirer::supports_native_context_mcp(self.id)
    }

    pub fn detail_parts(&self, worst_first: bool, expanded: bool) -> Vec<String> {
        const WORST_PATH: &str = concat!(
            "/Users/alex.mercer/Engineering/monorepo-workspace-with-very-long-unbreakable-path/",
            ".local/share/claude-code-canary/bin/claude",
        );
        let head = if worst_first {
            Format::middle_truncate(WORST_PATH, 36)
        } else if self.detected {
            Format::middle_truncate(&self.path, 36)
        } else {
            self.path.clone()
        };
        let mut parts = Vec::new();
        if expanded || !self.detected || worst_first {
            parts.push(head);
        }
        for (on, tag) in [
            (self.wsl, "WSL2 (wire inside Linux)"),
            (
                self.primary_symlink_blocked || self.mcp_symlink_blocked,
                "Symlink refused",
            ),
            (self.per_app_paused, "Paused"),
            (self.removed, "Access removed"),
            (self.unsaved, "Unsaved · Restart may restore access"),
            (self.per_app_local_only, "Local-only rule"),
        ] {
            if on {
                parts.push(tag.into());
            }
        }
        if expanded && !self.primary_config_path.is_empty() {
            parts.push(Format::middle_truncate(&self.primary_config_path, 30));
        }
        parts
    }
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
    ShieldedPrivatePay {
        summary: String,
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
    pub peers: cloak_desktop_service::domains::peer_bridge::PeerBridgeSummary,
    pub persisted_policy_epoch: Option<u64>,
    pub policy_epoch_error: Option<String>,
    pub proposals: Vec<AgentHomeProposalEntry>,
    pub packs: Vec<ContextPackRow>,
    pub packs_error: Option<String>,
    pub siwa_error: Option<String>,
    pub jobs: Vec<JobRow>,
    pub jobs_error: Option<String>,
    pub completed_day: Option<usize>,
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

pub type DiskRefreshBatch = (
    Option<ToolScanSnapshot>,
    Option<(DoorGatewayPolicy, Option<String>)>,
    Option<Result<NeuralPiiDiskSnapshot, String>>,
    Option<(Vec<RemoteMcpLeaseSummary>, Option<String>)>,
    Option<(Vec<PermissionGrant>, Option<String>)>,
    Option<AgentHomeDiskSnapshot>,
    Option<ExternalMcpSnapshot>,
);

type ActivityKey = (u64, Option<Uuid>, Option<(std::time::SystemTime, u64)>);

#[derive(Debug, Clone, Default)]
pub struct AppsUiState {
    pub active_tab: AppsSubTab,
    pub inbox_open: Option<bool>,
    pub initial_disk_load_started: bool,
    pub lifecycle_bound_window: Option<WindowId>,
    pub last_door_port: u16,
    pub last_stamp: Option<AppsPostureStamp>,
    pub slots: [OpSlot; 13],
    pub wire_tool: Option<&'static str>,
    pub neural_pii_abort: Option<CancelHandle>,
    pub agent_home_presence_gen: Option<u64>,
    pub tools_scanned: bool,
    pub scan_snap: ToolScanSnapshot,
    pub hermes_context_mcp_on_disk: bool,
    pub expanded_tool_preflight: Option<&'static str>,
    pub expanded_spend_app: Option<Uuid>,
    pub spend_cap_error: Option<(Uuid, Uuid, u64, String)>,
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
    pub agent_home: AgentHomeDiskSnapshot,
    pub draft_preview: Option<StagedHandoffPreview>,
    pub peer_patch: PeerPatchState,
    pub selected_domain_filter: Option<String>,
    pub approval_binding_drawer_open: bool,
    pub activity_category_filter: &'static str,
    pub activity_view_mode: LiveActivityViewMode,
    pub activity_detail_seq: Option<u64>,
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
    /// None follows the current provider. Some(None) is an explicit collapse.
    pub quick_connect_methods: Option<Option<crate::spheres::cloud::CloudProviderKey>>,
    pub quick_connect_custom_cap_open: bool,
    pub quick_connect_cap_draft: Option<u32>,
    pub add_local_app_open: bool,
    pub notice: Option<(NoticeTone, String)>,
}

fn non_empty<'a>(val: &'a str, fallback: &'a str) -> &'a str {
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
        non_empty(&self.scan_snap.hermes_profile, "default")
    }
    pub fn lease_ttl(&self) -> u32 {
        if self.lease_ttl_minutes == 0 {
            60
        } else {
            self.lease_ttl_minutes
        }
    }
    pub fn neural_size_label(&self) -> &str {
        non_empty(&self.neural.formatted_size, "12.1 MB")
    }
    pub fn activity_filter(&self) -> &'static str {
        non_empty(self.activity_category_filter, "All")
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

    pub fn clear_stale_agent_home_presence(&mut self, active_gen: u64, has_pending: bool) {
        if self
            .agent_home_presence_gen
            .is_some_and(|w| !has_pending || w != active_gen)
        {
            self.agent_home_presence_gen = None;
            self.slot_mut(Slot::AhAction).reset();
        }
    }

    pub fn clear_peer_patch(&mut self) {
        self.peer_patch.clear();
        self.slot_mut(Slot::AhPeerPatch).reset();
    }

    pub fn set_agent_home(&mut self, snap: AgentHomeDiskSnapshot) {
        self.agent_home = snap;
        if self.peer_patch.sync(&self.agent_home.peers.workers) {
            self.slot_mut(Slot::AhPeerPatch).reset();
        }
    }

    pub fn wipe_sensitive_state(&mut self) -> LeaseClipboard {
        if let Some(b) = self.one_time_lease.take() {
            b.wipe();
        }
        self.hermes_cloud_audit = None;
        self.agent_home = Default::default();
        self.selected_domain_filter = None;
        self.selected_item_id = None;
        self.draft_preview = None;
        self.peer_patch.clear();
        self.clear_request_inspection();
        self.cached_audit_key = None;
        self.cached_audit_rows.clear();
        self.agent_home_presence_gen = None;
        self.wire_tool = None;
        self.expanded_spend_app = None;
        self.spend_cap_error = None;
        self.mcp_config_server_id = None;
        self.mcp_setup_draft = None;
        self.mcp_import_open = false;
        self.mcp_import_textarea = None;
        self.quick_connect_custom_cap_open = false;
        self.quick_connect_cap_draft = None;
        self.add_local_app_open = false;
        let _ = self.cancel_neural_pii_download();
        self.slots.iter_mut().for_each(|s| {
            s.reset();
        });
        self.lease_clipboard.clone()
    }

    pub fn clear_request_inspection(&mut self) {
        if self.pending_inspect_request_id.take().is_some() {
            self.selected_item_id = None;
        }
    }

    pub fn apply_sub_route(&mut self, sub: Option<&str>, item_id: Option<&str>) {
        let sub_norm = sub.map(|s| s.trim().to_ascii_lowercase());
        let routing_sub = matches!(
            sub_norm.as_deref(),
            Some("routing" | "routing-map" | "routing_map")
        );
        let target = match sub_norm.as_deref() {
            Some(
                "agent-home" | "agent_home" | "home" | "proposals" | "inbox" | "packs" | "jobs",
            ) => AppsSubTab::AgentHome,
            Some(
                "activity" | "live-activity" | "live_activity" | "audit" | "routing"
                | "routing-map" | "routing_map",
            ) => AppsSubTab::LiveActivity,
            Some("mcp-hub" | "mcp_hub" | "external-mcp" | "external_mcp") => AppsSubTab::McpHub,
            Some("permissions" | "mcp" | "matrix" | "authz" | "firewall" | "agent-firewall") => {
                AppsSubTab::Permissions
            }
            Some("rules" | "apps" | "apps-rules" | "wirers" | "hermes" | "") => {
                AppsSubTab::AppsAndRules
            }
            _ => self.active_tab,
        };
        let changed = self.active_tab != target;
        self.clear_request_inspection();
        self.active_tab = target;
        if target == AppsSubTab::LiveActivity {
            if routing_sub {
                self.activity_view_mode = LiveActivityViewMode::Routing;
            }
            self.pending_inspect_request_id = item_id.and_then(|id| Uuid::parse_str(id).ok());
            self.selected_item_id = None;
        } else if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
        } else if changed {
            self.selected_item_id = None;
        }
        if changed {
            self.clear_peer_patch();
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
                    || self.peer_patch.is_open()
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
            let posture_changed = self.last_stamp.is_some_and(|p| {
                p.effective_profile != stamp.effective_profile || p.offline != stamp.offline
            });
            if posture_changed
                || self
                    .last_stamp
                    .is_some_and(|p| p.policy_epoch != stamp.policy_epoch)
            {
                self.clear_peer_patch();
            }
            if posture_changed
                && (stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly)
            {
                self.clear_request_inspection();
                self.cached_audit_key = None;
                self.cached_audit_rows.clear();
                self.expanded_spend_app = None;
                self.spend_cap_error = None;
            }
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
        // Rebuild the editor from the completed scan, not the pre-scan values.
        self.slot_mut(Slot::Scan).reset();
        if show_notice {
            let n = self.scan_snap.tools.len();
            let msg = format!(
                "Read-only tool scan complete: detected {detected} of {n} supported coding tools."
            );
            self.set_notice(NoticeTone::InfoBlue, msg);
        }
    }

    pub fn apply_firewall_policy(
        &mut self,
        policy: Option<DoorGatewayPolicy>,
        neural: Option<NeuralPiiDiskSnapshot>,
    ) {
        if let Some(n) = neural {
            let prev = std::mem::take(&mut self.neural.formatted_size);
            self.neural = n;
            if self.neural.formatted_size.is_empty() {
                self.neural.formatted_size = prev;
            }
        }
        if let Some(p) = policy {
            self.policy = p;
        }
        self.policy.neural_pii_enabled &= self.neural.is_installed_on_disk;
    }

    pub fn apply_disk_refresh(
        &mut self,
        seqs: [Option<u64>; 7],
        (scan, policy, neural, leases, perms, ah, mcp): DiskRefreshBatch,
        current: bool,
        show_tool_notice: bool,
    ) {
        let scan_ok = seqs[0].is_some_and(|sg| self.slot_mut(Slot::Scan).finish(sg));
        if !current {
            return;
        }
        if scan_ok && let Some(s) = scan {
            self.apply_tool_scan(s, show_tool_notice);
        }
        let n_err = match neural.filter(|_| self.slot(Slot::NeuralPii).is_ready(seqs[3])) {
            Some(Ok(n)) => {
                self.apply_firewall_policy(None, Some(n));
                None
            }
            Some(Err(e)) => {
                self.neural.is_installed_on_disk = false;
                self.policy.neural_pii_enabled = false;
                Some(e)
            }
            None => None,
        };
        if let Some((active, error)) =
            policy.filter(|_| self.slot(Slot::Firewall).is_ready(seqs[2]))
        {
            self.apply_firewall_policy(Some(active), None);
            self.firewall_policy_error = match (error, n_err) {
                (Some(p), Some(n)) => Some(format!("{p} | {n}")),
                (p, n) => p.or(n),
            };
        } else if n_err.is_some() {
            self.firewall_policy_error = n_err;
        }
        if let Some((rows, err)) = leases
            && self.slot(Slot::Lease).is_ready(seqs[1])
        {
            self.remote_leases = rows;
            self.remote_leases_error = err;
        }
        if let Some((grants, err)) = perms
            && self.slot(Slot::Perm).is_ready(seqs[4])
        {
            self.perm_grants = grants;
            self.perm_grants_error = err;
        }
        if let Some(snap) = ah
            && seqs[5] == Some(self.slot(Slot::AhSnap).seq)
        {
            self.set_agent_home(snap);
        }
        if let Some(ext) = mcp
            && self.slot(Slot::McpSnap).is_ready(seqs[6])
        {
            self.external_mcp = ext;
        }
    }

    pub fn apply_lease_result(
        &mut self,
        res: LeaseResult,
        rows: Vec<RemoteMcpLeaseSummary>,
        store_err: Option<String>,
        live_online: bool,
    ) -> Option<LeaseClipboard> {
        self.remote_leases = rows;
        self.remote_leases_error = store_err;
        match res {
            LeaseResult::Created(Ok(b)) if live_online => {
                if let Some(prev) = self.one_time_lease.replace(b) {
                    prev.wipe();
                }
                self.set_notice(
                    NoticeTone::LiveGreen,
                    concat!(
                        "Created Remote MCP lease. Copy the one-time token now; ",
                        "only its SHA-256 hash is stored on disk."
                    ),
                );
                Some(self.lease_clipboard.clone())
            }
            LeaseResult::Created(Ok(b)) => {
                b.wipe();
                self.set_notice(
                    NoticeTone::SecurityOrange,
                    "Security posture changed while creating lease; one-time token was wiped.",
                );
                None
            }
            LeaseResult::Revoked(id, Ok(n)) => {
                let scrub = self
                    .one_time_lease
                    .as_ref()
                    .is_some_and(|b| matches!(&b.target, KeyTarget::Remote { id: selected, .. } if selected == &id))
                    .then(|| {
                        if let Some(b) = self.one_time_lease.take() {
                            b.wipe();
                        }
                        self.lease_clipboard.clone()
                    });
                self.set_notice(
                    NoticeTone::InfoBlue,
                    Format::pick(
                        n > 0,
                        "Revoked Remote MCP lease on disk.",
                        "Lease was already revoked or expired.",
                    ),
                );
                scrub
            }
            LeaseResult::Created(Err(e)) | LeaseResult::Revoked(_, Err(e)) => {
                self.set_notice(NoticeTone::SecurityOrange, e);
                None
            }
        }
    }

    pub fn apply_neural_download_outcome(
        &mut self,
        outcome: Option<(
            Result<NeuralPiiDiskSnapshot, String>,
            Option<NeuralPiiDiskSnapshot>,
        )>,
        online: bool,
    ) -> bool {
        let Some((res, refreshed)) = outcome else {
            self.set_notice(
                NoticeTone::SecurityOrange,
                "Neural PII download stopped unexpectedly before completing.",
            );
            return false;
        };
        match res {
            Ok(snap) => {
                let sz = snap.formatted_size.clone();
                self.apply_firewall_policy(None, Some(snap));
                let def = online && self.slot(Slot::Firewall).busy;
                let (tone, msg) = if def {
                    (
                        NoticeTone::InfoBlue,
                        format!(
                            "Downloaded and verified NewmeanPII ({sz}). Another firewall update is \
                             running — toggle the switch to enable it once finished."
                        ),
                    )
                } else {
                    (
                        NoticeTone::LiveGreen,
                        format!("Downloaded and verified NewmeanPII ({sz})."),
                    )
                };
                self.set_notice(tone, msg);
                online && !def
            }
            Err(err) => {
                if let Some(r) = refreshed {
                    self.apply_firewall_policy(None, Some(r));
                } else {
                    self.neural.is_installed_on_disk = false;
                    self.policy.neural_pii_enabled = false;
                }
                self.set_notice(
                    NoticeTone::SecurityOrange,
                    format!("Neural PII download failed: {err}"),
                );
                false
            }
        }
    }

    pub fn apply_neural_remove_result(
        &mut self,
        res: Result<(NeuralPiiDiskSnapshot, Result<DoorGatewayPolicy, String>), String>,
    ) {
        match res {
            Ok((disk, Ok(p))) => {
                self.firewall_policy_error = None;
                self.apply_firewall_policy(Some(p), Some(disk));
                self.set_notice(
                    NoticeTone::InfoBlue,
                    "Removed NewmeanPII model from disk and disabled smart masking.",
                );
            }
            Ok((disk, Err(e))) => {
                self.apply_firewall_policy(None, Some(disk));
                self.firewall_policy_error = Some(e.clone());
                let msg = format!(
                    "Removed NewmeanPII files from disk, but could not update firewall policy: {e}"
                );
                self.set_notice(NoticeTone::SecurityOrange, msg);
            }
            Err(e) => self.set_notice(
                NoticeTone::SecurityOrange,
                format!("Could not remove Neural PII model: {e}"),
            ),
        }
    }

    pub fn hermes_status_pill(
        &self,
        wired: bool,
        routed: bool,
        paused: bool,
        offline: bool,
    ) -> (&'static str, NoticeTone) {
        if !wired {
            return ("Ready to wire", NoticeTone::Neutral);
        }
        if paused
            || self
                .scan_snap
                .tools
                .iter()
                .any(|t| t.id == "hermes" && t.per_app_paused)
        {
            ("Paused", NoticeTone::SecurityOrange)
        } else if !routed {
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

    pub fn neural_pii_subtitle(&self, stamp: AppsPostureStamp) -> String {
        let sz = self.neural_size_label();
        if self.slot(Slot::NeuralPii).busy {
            format!("Working on {sz} NewmeanPII model (SHA-256 + size verified)…")
        } else if self.neural.is_installed_on_disk {
            format!(
                "Installed on disk ({sz} Apache-2.0 transformer; strictly separate from credential rules)."
            )
        } else if stamp.offline {
            format!(
                "Unavailable while Offline Session is active — download the {sz} local model in Private cloud when online first."
            )
        } else if !stamp.private_cloud_online() {
            format!(
                "Download requires Normal Web — fetches the {sz} model directly with SHA-256 verification."
            )
        } else {
            format!(
                "Optional {sz} on-device NER transformer for names, organizations, phone numbers, and street addresses."
            )
        }
    }
}

cloak_ui_kit::impl_window_store_global!(tuple pub AppsSphereGlobal, AppsUiState);

impl AppsSphereGlobal {
    pub fn bind_window_lifecycle<V: 'static>(
        window_id: &str,
        session_entity: &Entity<AppSession>,
        service: &DesktopService,
        window: &mut Window,
        cx: &mut Context<V>,
        on_refresh_disk: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) {
        let live_id = window.window_handle().window_id();
        let (svc_evict, svc_obs) = (service.clone(), service.clone());
        WindowStore::ensure_eviction_with::<AppsUiState, Self>(
            window_id,
            window,
            cx,
            move |state, cx| {
                if let Some(banner) = state.one_time_lease.take() {
                    banner.wipe();
                }
                state.lease_clipboard.scrub(&svc_evict, cx);
            },
        );
        if cx
            .default_global::<Self>()
            .0
            .entry_mut(window_id)
            .lifecycle_bound_window
            .replace(live_id)
            == Some(live_id)
        {
            return;
        }
        let wid = window_id.to_owned();
        let sub = cx.observe(session_entity, move |this, sess_ent, cx| {
            let stamp = stamp_from_session(sess_ent.read(cx));
            let st = cx.default_global::<Self>().0.entry_mut(&wid);
            let prev = st.last_stamp;
            if !st.needs_reconcile(stamp) {
                return;
            }
            if let Some(c) = st.reconcile_posture(stamp) {
                c.scrub(&svc_obs, cx);
            }
            if !stamp.locked
                && prev.is_some_and(|p| p.locked || p.policy_epoch != stamp.policy_epoch)
            {
                on_refresh_disk(this, cx);
            }
            cx.notify();
        });
        cx.default_global::<Self>()
            .0
            .extend_subscriptions(window_id, [sub]);
    }
}

// ---------------------------------------------------------------------------
// Symlink-safe disk loaders & service-owned tool/firewall operations
// ---------------------------------------------------------------------------

pub fn neural_pii_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("newmean-pii")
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
    let mdir = mgr.model_directory();
    let ok = mgr
        .pinned_files()
        .iter()
        .all(|f| host_fs_ops::safe_regular_file_size(&mdir.join(f.path)) == Some(f.bytes));
    let s = mgr.snapshot();
    Ok(NeuralPiiDiskSnapshot {
        is_installed_on_disk: s.is_installed_on_disk && ok,
        formatted_size: s.formatted_size,
        model_version: s.model_version,
    })
}

pub async fn download_neural_pii(svc: &DesktopService) -> Result<NeuralPiiDiskSnapshot, String> {
    let s = svc.download_neural_pii_model().await?;
    if !s.is_installed_on_disk || !matches!(s.status, NeuralPiiStatus::Ready) {
        return Err(format!(
            "Neural PII model did not pass verification ({}).",
            s.status.summary()
        ));
    }
    Ok(NeuralPiiDiskSnapshot {
        is_installed_on_disk: true,
        formatted_size: s.formatted_size,
        model_version: s.model_version,
    })
}

pub fn patch_gateway_firewall(
    dir: &Path,
    svc: &DesktopService,
    (block_secrets, mask_entities, neural_pii_enabled): (Option<bool>, Option<bool>, Option<bool>),
) -> Result<(DoorGatewayPolicy, Option<NeuralPiiDiskSnapshot>), String> {
    let neural = if neural_pii_enabled == Some(true) {
        let s = inspect_neural_pii_readonly(dir)?;
        if !s.is_installed_on_disk {
            return Err("Download the Neural PII model before enabling it.".into());
        }
        Some(s)
    } else {
        None
    };
    reject_store_and_lock_symlink(
        &dir.join(DOOR_GATEWAY_POLICY_FILE),
        DOOR_GATEWAY_POLICY_FILE,
    )?;
    let gw = svc.door_gateway_apply_config(DoorGatewayConfig {
        block_secrets,
        mask_entities,
        neural_pii_enabled,
        ..Default::default()
    });
    if let Some(err) = gw.policy_error {
        return Err(err);
    }
    let p = gw.active_policy;
    if block_secrets.is_some_and(|v| p.block_secrets != v)
        || mask_entities.is_some_and(|v| p.mask_entities != v)
        || neural_pii_enabled.is_some_and(|v| p.neural_pii_enabled != v)
    {
        return Err(gw
            .last_error
            .unwrap_or_else(|| "CloakDoor rejected the updated firewall policy.".into()));
    }
    Ok((p, neural))
}

pub fn remove_neural_pii_blocking(
    dir: &Path,
    svc: &DesktopService,
) -> Result<(NeuralPiiDiskSnapshot, Result<DoorGatewayPolicy, String>), String> {
    let _ = svc.remove_neural_pii_model()?;
    let disk = inspect_neural_pii_readonly(dir)?;
    if disk.is_installed_on_disk {
        return Err("Model files could not be removed from disk.".into());
    }
    Ok((
        disk,
        patch_gateway_firewall(dir, svc, (None, None, Some(false))).map(|(p, _)| p),
    ))
}

pub fn check_remote_mcp_store_safe(data_dir: &Path) -> Result<(), String> {
    for name in REMOTE_MCP_FILES {
        let (path, lbl) = (
            data_dir.join(name),
            format!("Remote MCP lease store ({name})"),
        );
        reject_store_and_lock_symlink(&path, &lbl)?;
        let Some(bytes) =
            storage::read_bounded_regular_file_if_present(&path, DEFAULT_JOURNAL_MAX_BYTES, &lbl)
                .map_err(|e| format!("{lbl} is unreadable or unsafe (left intact): {e}"))?
        else {
            continue;
        };
        serde_json::from_slice::<Vec<Value>>(&bytes)
            .map_err(|e| format!("{lbl} is unreadable or corrupted (left intact): {e}"))?;
    }
    Ok(())
}

pub fn format_lease_scope_note(l: &RemoteMcpLeaseSummary) -> String {
    const CTX: &[&str] = &[
        "cloak_get_profile",
        "cloak_search_library",
        "cloak_get_projects",
        "cloak_pack_get",
        "cloak_pack_list_handoffs",
    ];
    let mut tags: Vec<&str> = Vec::new();
    if l.allowed_tools.iter().any(|t| CTX.contains(&t.as_str())) {
        tags.push("context");
    }
    for (k, lbl) in [
        ("cloak_get_memory", "memory"),
        ("cloak_write_draft", "drafts"),
    ] {
        if l.allowed_tools.iter().any(|t| t == k) {
            tags.push(lbl);
        }
    }
    let doms: BTreeSet<_> = l
        .allowed_tools
        .iter()
        .filter_map(|t| find_domain_for_tool(t).map(|d| d.domain_id))
        .collect();
    tags.extend(doms);
    let sc = if tags.is_empty() {
        String::new()
    } else {
        format!(" ({})", tags.join(", "))
    };
    let exp = DateTime::parse_from_rfc3339(&l.expires_at)
        .map(|dt| format!(" · expires {}", dt.format("%H:%M UTC")))
        .unwrap_or_default();
    format!("{sc}{exp}")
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

pub fn load_permission_grants_readonly(data_dir: &Path) -> (Vec<PermissionGrant>, Option<String>) {
    let (grants, err) = match read_bounded_json::<Vec<PermissionGrant>>(
        &data_dir.join("permissions/grants.json"),
        DEFAULT_JOURNAL_MAX_BYTES,
    ) {
        Ok(rows) => (rows.unwrap_or_default(), None),
        Err(e) => (
            Vec::new(),
            Some(format!(
                "Could not read permission grants safely (no files were modified): {e}"
            )),
        ),
    };
    let now = Utc::now();
    (
        grants.into_iter().filter(|g| g.is_retained(now)).collect(),
        err,
    )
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
    approved: bool,
    has_cp: bool,
) -> bool {
    op_id == "cloak_pack_save_handoff"
        && approved
        && has_cp
        && matches!(
            state,
            JobState::Queued | JobState::Reconciling | JobState::PartialCompleted
        )
}

pub fn store_notice(error: &Option<String>, normal: bool, cx: &App) -> Option<gpui_kit::Div> {
    error
        .as_ref()
        .filter(|_| normal)
        .map(|m| PostureBanner::new(NoticeTone::SecurityOrange, m.clone()).render(cx))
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
