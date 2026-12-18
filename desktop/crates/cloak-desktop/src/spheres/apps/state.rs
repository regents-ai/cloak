//! Per-window Connected Apps & Agent Home UI state stored in `AppsSphereGlobal`, read-only
//! disk loaders (symlink-checked, size-bounded, zero writes on open/list), one-time Remote MCP
//! bearer token wiping on dismiss/lock/sleep/drop, and cancellation handles for background work.

use super::break_ui::{ContextPackUiRow, JobJournalUiRow, LiveActivityRow, UnifiedProposalRow};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::agent_home::{JobState, ProjectContextPack};
use cloak_core::agents::{AgentAutoWirer, LocalToolDetector, TargetShell};
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, PendingProposalStatus, read_bounded_json,
};
use cloak_core::firewall_demo::SecretFirewallDemoResult;
use cloak_core::hermes::{
    detect_hermes_installation, hermes_home_for_profile, wired_hermes_api_key_for_profile,
};
use cloak_core::neural_pii::NeuralPiiStatusSnapshot;
use cloak_core::permissions::{ContextPermissionScope, PermissionDuration, PermissionGrant};
use cloak_core::remote_mcp::{RemoteMcpCreateOutcome, remote_mcp_status};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::{ConnectedAppRecord, DEFAULT_DOOR_PORT};
use cloak_core::storage;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::door_gateway::DoorGatewayPolicy;
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{
    NoticeTone, ensure_global_window_eviction, format_usd_micros, human_plural, pick,
};
use gpui_kit::component::input::InputState;
use gpui_kit::{App, BackgroundExecutor, ClipboardItem, Context, Entity, Window, WindowId};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering, compiler_fence};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const REMOTE_MCP_PRIMARY_FILE: &str = "remote_mcp_leases.json";
const REMOTE_MCP_LEGACY_FILE: &str = "hermes_remote_mcp_leases.json";
const AGENT_ENV_EXTS: &[&str] = &["env", "fish", "ps1", "cmd"];

pub fn effective_door_port(host_port: u16) -> u16 {
    if host_port == 0 {
        DEFAULT_DOOR_PORT
    } else {
        host_port
    }
}

pub fn zeroize_string(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    bytes.fill(0);
    compiler_fence(Ordering::SeqCst);
    std::hint::black_box(bytes.as_ptr());
}

pub use cloak_desktop_service::reject_store_and_lock_symlink;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppsSubTab {
    #[default]
    AppsAndRules,
    AgentHome,
    LiveActivity,
    Permissions,
}

impl AppsSubTab {
    pub const ALL: [(Self, &'static str, &'static str); 4] = [
        (Self::AppsAndRules, "apps-tab-rules", "Apps & Rules"),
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

/// Shared one-shot cancellation handle backed by `Drop` on the last clone.
pub type CancelHandle = crate::state::AbortSlot;

#[derive(Default)]
struct OneTimeLeaseSecretInner {
    token: String,
    json_snippet: String,
}

impl OneTimeLeaseSecretInner {
    fn wipe(&mut self) {
        zeroize_string(&mut self.token);
        zeroize_string(&mut self.json_snippet);
    }
}

impl Drop for OneTimeLeaseSecretInner {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// Ephemeral one-time Remote MCP bearer token shown once in memory and wiped in place across
/// all clones on dismiss, lock, sleep, revocation, preview-mode change, or final drop.
#[derive(Clone)]
pub struct OneTimeLeaseBanner {
    pub lease_id: String,
    pub label: String,
    pub expires_at: String,
    pub ssh_tunnel_command: String,
    secret: Arc<Mutex<OneTimeLeaseSecretInner>>,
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
        zeroize_string(&mut out.remote_hermes_yaml_snippet);
        let inner = OneTimeLeaseSecretInner {
            token: std::mem::take(&mut out.one_time_token),
            json_snippet: std::mem::take(&mut out.remote_mcp_json_snippet),
        };
        Self {
            lease_id: out.lease.id,
            label: out.lease.label,
            expires_at: out.lease.expires_at,
            ssh_tunnel_command: out.ssh_tunnel_command,
            secret: Arc::new(Mutex::new(inner)),
        }
    }

    pub fn token_snapshot(&self) -> Option<String> {
        let guard = self.secret.lock().ok()?;
        (!guard.token.is_empty()).then(|| guard.token.clone())
    }

    pub fn json_snippet_snapshot(&self) -> Option<String> {
        let guard = self.secret.lock().ok()?;
        (!guard.json_snippet.is_empty()).then(|| guard.json_snippet.clone())
    }

    pub fn is_wiped(&self) -> bool {
        self.secret
            .lock()
            .map(|g| g.token.is_empty())
            .unwrap_or(true)
    }

    pub fn matches_clipboard(&self, text: &str) -> bool {
        !text.is_empty()
            && self
                .secret
                .lock()
                .is_ok_and(|g| g.token == text || g.json_snippet == text)
    }

    pub fn wipe(&self) {
        if let Ok(mut guard) = self.secret.lock() {
            guard.wipe();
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
    pub request_count: u64,
    pub connected_app_registered: bool,
    pub primary_config_path: String,
    pub primary_symlink_blocked: bool,
    pub preflight_summary: String,
}

#[derive(Debug, Clone)]
pub struct RemoteLeaseUiRow {
    pub id: String,
    pub label: String,
    pub token_prefix: String,
    pub remaining_minutes: i64,
    pub allowed_tool_count: usize,
    pub call_count: u64,
    pub secrets_redacted: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteLeaseMeta {
    pub expires_at: String,
    pub allowed_tools: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PermissionGrantUiRow {
    pub id: String,
    pub app_name: String,
    pub scope: ContextPermissionScope,
    pub duration: PermissionDuration,
    pub remaining_uses: Option<u32>,
    pub budget_label: String,
}

#[derive(Debug, Clone)]
pub struct HermesAuditUiSummary {
    pub stamp: AppsPostureStamp,
    pub profile_name: String,
    pub scanned_files: usize,
    pub secret_count: usize,
    pub pii_count: usize,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub enum ProposalActionKind {
    Wallet,
    Handoff {
        proposal_id: Uuid,
        proposal_hash: String,
        policy_epoch: u64,
        is_handoff: bool,
        missing_v3_binding: bool,
        can_approve: bool,
        can_deny: bool,
    },
    SiwaGrant {
        proposal_id: Uuid,
        proposal_hash: String,
        policy_epoch: u64,
        agent_name: String,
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

#[derive(Debug, Clone)]
pub struct AgentHomeJobEntry {
    pub row: JobJournalUiRow,
    pub full_job_id: Option<Uuid>,
    pub proposal_id: Option<Uuid>,
    pub can_recover_handoff: bool,
    pub can_request_stop: bool,
    pub can_confirm_stop: bool,
}

#[derive(Debug, Clone)]
pub struct AgentHomeReceiptRow {
    pub receipt_id: String,
    pub op_id: String,
    pub policy_epoch: u64,
    pub verified: bool,
    pub recorded_label: String,
}

#[derive(Debug, Clone)]
pub struct StagedDraftPreviewUi {
    pub title: String,
    pub proposer: String,
    pub content_sha256: String,
    pub excerpt: String,
    pub exact_effect: String,
    pub has_v3_binding: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AgentHomeDiskSnapshot {
    pub persisted_policy_epoch: Option<u64>,
    pub policy_epoch_error: Option<String>,
    pub proposals: Vec<AgentHomeProposalEntry>,
    pub packs: Vec<ContextPackUiRow>,
    pub packs_error: Option<String>,
    pub siwa_error: Option<String>,
    pub jobs: Vec<AgentHomeJobEntry>,
    pub jobs_error: Option<String>,
    pub receipts: Vec<AgentHomeReceiptRow>,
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

fn unscanned_tools() -> Vec<CodingToolUiRow> {
    LocalToolDetector::KNOWN_SPECS
        .iter()
        .map(|s| CodingToolUiRow {
            id: s.id,
            name: s.name,
            path: "Not scanned yet".into(),
            ..CodingToolUiRow::default()
        })
        .collect()
}

type ActivityKey = (u64, Option<Uuid>, Option<(std::time::SystemTime, u64)>);

// Like LocalUiState, declare custom defaults beside their fields. Each generation
// counter also names the method that advances it, keeping the two in sync.
macro_rules! apps_ui_state {
    ($(pub $field:ident: $ty:ty $(= $initial:expr)? $(=> $next:ident)?,)*) => {
        #[derive(Debug, Clone)]
        pub struct AppsUiState {
            $(pub $field: $ty,)*
        }

        impl Default for AppsUiState {
            fn default() -> Self {
                Self {
                    $($field: apps_ui_state!(@init $($initial)?),)*
                }
            }
        }

        impl AppsUiState {
            $($(
                pub fn $next(&mut self) -> u64 {
                    advance_generation(&mut self.$field)
                }
            )?)*
        }
    };
    (@init $initial:expr) => { $initial };
    (@init) => { Default::default() };
}

apps_ui_state! {
    pub active_tab: AppsSubTab = AppsSubTab::AppsAndRules,
    pub inbox_rail_collapsed: bool,
    pub initial_disk_load_started: bool,
    pub lifecycle_bound_window: Option<WindowId>,
    pub last_door_port: u16,
    pub last_stamp: Option<AppsPostureStamp>,
    pub scan_gen: u64 => next_scan_gen,
    pub scan_in_flight: bool,
    pub audit_gen: u64 => next_audit_gen,
    pub wire_gen: u64 => next_wire_gen,
    pub wire_in_flight: Option<String>,
    pub lease_gen: u64 => next_lease_gen,
    pub lease_busy: bool,
    pub firewall_gen: u64 => next_firewall_gen,
    pub firewall_busy: bool,
    pub neural_pii_gen: u64 => next_neural_pii_gen,
    pub neural_pii_busy: bool,
    pub neural_pii_abort: Option<CancelHandle>,
    pub perm_gen: u64 => next_perm_gen,
    pub perm_busy: bool,
    pub agent_home_gen: u64 => next_agent_home_gen,
    pub agent_home_inspect_gen: u64 => next_agent_home_inspect_gen,
    pub agent_home_action_gen: u64 => next_agent_home_action_gen,
    pub agent_home_busy: Option<String>,
    pub agent_home_presence_gen: Option<u64>,
    pub tools_scanned: bool,
    pub tools: Vec<CodingToolUiRow> = unscanned_tools(),
    pub expanded_tool_preflight: Option<&'static str>,
    pub apps_store_error: Option<String>,
    pub hermes_profile: String = "default".into(),
    pub hermes_provider_wired: bool,
    pub hermes_active_model_routed: bool,
    pub hermes_local_aux: bool,
    pub hermes_context_mcp: bool,
    pub hermes_context_mcp_on_disk: bool,
    pub hermes_cloud_audit: Option<HermesAuditUiSummary>,
    pub lease_ttl_minutes: u32 = 60,
    pub lease_allow_memory: bool,
    pub lease_allow_write_draft: bool,
    pub remote_leases: Vec<RemoteLeaseUiRow>,
    pub lease_meta: BTreeMap<String, RemoteLeaseMeta>,
    pub remote_leases_error: Option<String>,
    pub one_time_lease: Option<OneTimeLeaseBanner>,
    pub one_time_lease_copied: bool,
    pub neural_pii_installed: bool,
    pub neural_pii_size_label: String = "12.1 MB".into(),
    pub neural_pii_version: String,
    pub neural_pii_error: Option<String>,
    pub firewall_demo: Option<SecretFirewallDemoResult>,
    pub agent_home: AgentHomeDiskSnapshot,
    pub draft_preview: Option<StagedDraftPreviewUi>,
    pub selected_domain_filter: Option<String>,
    pub approval_binding_drawer_open: bool,
    pub activity_category_filter: &'static str = "All",
    pub activity_search_query: String,
    pub activity_search_input: Option<Entity<InputState>>,
    pub pending_inspect_request_id: Option<Uuid>,
    pub cached_audit_key: Option<ActivityKey>,
    pub cached_audit_rows: Vec<LiveActivityRow>,
    pub perm_grants: Vec<PermissionGrantUiRow>,
    pub perm_grants_error: Option<String>,
    pub expanded_mcp_domain: Option<String>,
    pub dismissed_preview_ids: BTreeSet<String>,
    pub selected_item_id: Option<String>,
    pub status_notice: Option<String>,
    pub status_notice_tone: NoticeTone = NoticeTone::InfoBlue,
}

fn advance_generation(counter: &mut u64) -> u64 {
    *counter = counter.saturating_add(1);
    *counter
}

impl AppsUiState {
    pub fn set_notice(&mut self, tone: NoticeTone, msg: impl Into<String>) {
        self.status_notice_tone = tone;
        self.status_notice = Some(msg.into());
    }

    pub fn clear_notice(&mut self) {
        self.status_notice = None;
    }

    pub fn cancel_neural_pii_download(&mut self) -> bool {
        if let Some(handle) = self.neural_pii_abort.take() {
            handle.cancel();
            self.neural_pii_busy = false;
            self.next_neural_pii_gen();
            true
        } else {
            false
        }
    }

    pub fn should_probe_lease_clipboard(&self) -> bool {
        self.one_time_lease_copied && self.one_time_lease.is_some()
    }

    fn lease_matches_clipboard(&self, text: Option<&str>) -> bool {
        self.one_time_lease_copied
            && self
                .one_time_lease
                .as_ref()
                .zip(text)
                .is_some_and(|(banner, text)| banner.matches_clipboard(text))
    }

    fn clear_agent_home_action(&mut self) {
        self.agent_home_presence_gen = None;
        self.agent_home_busy = None;
        self.next_agent_home_action_gen();
    }

    pub fn clear_stale_agent_home_presence(&mut self, active_gen: u64, has_pending_task: bool) {
        if let Some(waiting) = self.agent_home_presence_gen
            && (!has_pending_task || waiting != active_gen)
        {
            self.clear_agent_home_action();
        }
    }

    /// Wipes one-time secrets and clears sensitive in-memory previews across all clones.
    /// Returns the removed banner (if any) so the caller can scrub the OS clipboard if needed.
    pub fn wipe_sensitive_state(&mut self) -> Option<OneTimeLeaseBanner> {
        let banner = self.one_time_lease.take();
        if let Some(ref b) = banner {
            b.wipe();
        }
        self.one_time_lease_copied = false;
        self.hermes_cloud_audit = None;
        self.draft_preview = None;
        self.clear_request_inspection();
        self.cached_audit_key = None;
        self.cached_audit_rows.clear();
        self.activity_search_input = None;
        self.activity_search_query.clear();
        self.scan_in_flight = false;
        self.wire_in_flight = None;
        self.lease_busy = false;
        self.firewall_busy = false;
        self.perm_busy = false;
        self.next_scan_gen();
        self.next_audit_gen();
        self.next_wire_gen();
        self.next_lease_gen();
        self.next_firewall_gen();
        self.next_perm_gen();
        self.next_agent_home_inspect_gen();
        self.clear_agent_home_action();
        self.next_agent_home_gen();
        let _ = self.cancel_neural_pii_download();
        self.neural_pii_busy = false;
        self.next_neural_pii_gen();
        banner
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
            Some("permissions" | "mcp" | "matrix" | "authz") => AppsSubTab::Permissions,
            Some("rules" | "apps" | "apps-rules" | "wirers" | "hermes" | "") => {
                AppsSubTab::AppsAndRules
            }
            _ => self.active_tab,
        };
        let tab_changed = self.active_tab != target;
        self.clear_request_inspection();
        self.active_tab = target;
        if target == AppsSubTab::LiveActivity {
            self.pending_inspect_request_id = item_id.and_then(|id| Uuid::parse_str(id).ok());
            self.selected_item_id = None;
        } else if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
        } else if tab_changed {
            self.selected_item_id = None;
        }
        if tab_changed {
            self.clear_notice();
        }
    }

    fn audit_stale(&self, stamp: AppsPostureStamp) -> bool {
        self.hermes_cloud_audit
            .as_ref()
            .is_some_and(|a| stamp.clearnet_blocked() || a.stamp != stamp)
    }

    pub fn needs_reconcile(&self, stamp: AppsPostureStamp) -> bool {
        self.last_stamp != Some(stamp)
            || (stamp.locked && (self.one_time_lease.is_some() || self.draft_preview.is_some()))
            || self.audit_stale(stamp)
            || (self.neural_pii_abort.is_some() && (stamp.locked || stamp.clearnet_blocked()))
    }

    pub fn reconcile_posture_persistent(&mut self, stamp: AppsPostureStamp) -> bool {
        let wipe = stamp.locked
            || self
                .last_stamp
                .is_some_and(|p| p.service_generation != stamp.service_generation);
        let wiped_copied_secret = wipe && self.should_probe_lease_clipboard();
        if wipe {
            let _ = self.wipe_sensitive_state();
        } else {
            if self.audit_stale(stamp) {
                self.hermes_cloud_audit = None;
            }
            if stamp.clearnet_blocked() {
                self.cancel_neural_pii_download();
            }
        }
        self.last_stamp = Some(stamp);
        wiped_copied_secret
    }

    pub fn apply_tool_scan(&mut self, scan: ToolScanSnapshot, show_notice: bool) {
        self.tools = scan.tools;
        self.hermes_profile = scan.hermes_profile;
        self.hermes_provider_wired = scan.hermes_provider_wired;
        self.hermes_active_model_routed = scan.hermes_active_model_routed;
        if scan.hermes_provider_wired {
            self.hermes_local_aux = scan.hermes_local_aux;
        }
        if scan.hermes_provider_wired || scan.hermes_context_mcp || self.hermes_context_mcp_on_disk
        {
            self.hermes_context_mcp = scan.hermes_context_mcp;
        }
        self.hermes_context_mcp_on_disk = scan.hermes_context_mcp;
        self.apps_store_error = scan.apps_error;
        self.tools_scanned = true;
        self.scan_in_flight = false;
        if show_notice {
            self.set_notice(
                NoticeTone::InfoBlue,
                format!(
                    "Read-only tool scan complete: detected {} of {} supported coding tools.",
                    scan.detected_count,
                    self.tools.len()
                ),
            );
        }
    }

    pub fn apply_neural_status(&mut self, status: NeuralPiiStatusSnapshot) {
        self.neural_pii_error = None;
        self.neural_pii_installed = status.is_installed_on_disk;
        if !status.formatted_size.is_empty() {
            self.neural_pii_size_label = status.formatted_size;
        }
        self.neural_pii_version = status.model_version;
    }

    pub fn hermes_status_pill(
        &self,
        policy: DoorGatewayPolicy,
        wired: bool,
        active_routed: bool,
        door_paused: bool,
        offline: bool,
    ) -> (&'static str, NoticeTone) {
        if !wired {
            return ("Ready to wire", NoticeTone::Neutral);
        }
        let hermes_paused = self
            .tools
            .iter()
            .find(|t| t.id == "hermes")
            .is_some_and(|t| t.per_app_paused);
        if door_paused || hermes_paused {
            ("Paused", NoticeTone::SecurityOrange)
        } else if !active_routed {
            ("Model not routed", NoticeTone::SecurityOrange)
        } else if !policy.block_secrets && !policy.mask_entities {
            ("Mask off", NoticeTone::SecurityOrange)
        } else {
            let label = pick(offline, "Protected (Local only)", "Protected");
            (label, NoticeTone::LiveGreen)
        }
    }
}

impl AppsPostureStamp {
    fn clearnet_blocked(self) -> bool {
        self.offline || self.effective_profile != SecurityProfile::PrivateCloud
    }
}

pub fn stamp_from_session(sess: &AppSession) -> AppsPostureStamp {
    let offline = sess.offline_session_enforced;
    let effective_profile = if offline {
        SecurityProfile::LocalOnly
    } else {
        sess.security_profile
    };
    AppsPostureStamp {
        policy_epoch: sess.policy_epoch,
        service_generation: sess.service_generation,
        effective_profile,
        offline,
        locked: sess.locked,
    }
}

/// Reads the OS clipboard only when a copied one-time lease banner is active for `window_id`.
pub fn probe_lease_clipboard_if_needed(window_id: &str, cx: &App) -> Option<String> {
    let st = cx
        .try_global::<AppsSphereGlobal>()?
        .0
        .windows
        .get(window_id)?;
    if !st.should_probe_lease_clipboard() {
        return None;
    }
    cx.read_from_clipboard()?.text()
}

fn clear_owned_clipboard(service: &DesktopService, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    let _ = service.set_owned_clipboard_secret(None);
}

/// Scrubs the OS clipboard and owned-secret marker only if the clipboard still holds our secret.
pub fn clear_clipboard_if_matches(
    banner: Option<&OneTimeLeaseBanner>,
    was_copied: bool,
    this: &WorkspaceWindow,
    cx: &mut Context<WorkspaceWindow>,
) {
    if was_copied
        && let Some(b) = banner
        && let Some(clip) = cx.read_from_clipboard().and_then(|item| item.text())
        && b.matches_clipboard(&clip)
    {
        clear_owned_clipboard(&this.service, cx);
    }
}

cloak_ui_kit::impl_window_store_global!(tuple pub AppsSphereGlobal, AppsUiState);

impl AppsSphereGlobal {
    pub fn ensure_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
        ensure_global_window_eviction::<AppsUiState, Self>(window_id, window, cx);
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
        let wid_close = window_id.to_owned();
        let svc_close = service.clone();
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id != live_id {
                return;
            }
            let Some(st) = cx
                .try_global::<Self>()
                .and_then(|g| g.0.windows.get(&wid_close))
            else {
                return;
            };
            if let Some(banner) = &st.one_time_lease {
                let matched = st.lease_matches_clipboard(
                    probe_lease_clipboard_if_needed(&wid_close, cx).as_deref(),
                );
                banner.wipe();
                if matched {
                    clear_owned_clipboard(&svc_close, cx);
                }
            }
        });
        let wid = window_id.to_owned();
        let sub = cx.observe(session_entity, move |this, sess_ent, cx| {
            let stamp = stamp_from_session(sess_ent.read(cx));
            let clip_now = probe_lease_clipboard_if_needed(&wid, cx);
            let st = cx.default_global::<Self>().0.entry_mut(&wid);
            let prev = st.last_stamp;
            if !st.needs_reconcile(stamp) {
                return;
            }
            let matched = st.lease_matches_clipboard(clip_now.as_deref());
            if st.reconcile_posture_persistent(stamp) && matched {
                clear_owned_clipboard(&this.service, cx);
            }
            if !stamp.locked
                && prev.is_some_and(|p| p.locked || p.policy_epoch != stamp.policy_epoch)
            {
                this.refresh_apps_disk_state(false, cx);
            }
            cx.notify();
        });
        let store = &mut cx.default_global::<Self>().0;
        store.add_subscription(window_id, close_sub);
        store.add_subscription(window_id, sub);
    }
}

// ---------------------------------------------------------------------------
// Strictly read-only, symlink-safe disk loaders
// ---------------------------------------------------------------------------

pub fn check_remote_mcp_store_safe(data_dir: &Path) -> Result<(), String> {
    for name in [REMOTE_MCP_PRIMARY_FILE, REMOTE_MCP_LEGACY_FILE] {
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
            read_bounded_json::<Vec<Value>>(&path, DEFAULT_JOURNAL_MAX_BYTES).map_err(|err| {
                format!("{label} is unreadable or corrupted (left intact): {err}")
            })?;
        }
    }
    Ok(())
}

pub fn load_remote_leases_readonly(
    data_dir: &Path,
    profile: SecurityProfile,
    offline: bool,
) -> (
    Vec<RemoteLeaseUiRow>,
    BTreeMap<String, RemoteLeaseMeta>,
    Option<String>,
) {
    if let Err(err) = check_remote_mcp_store_safe(data_dir) {
        return (Vec::new(), BTreeMap::new(), Some(err));
    }
    let _ = (profile, offline);
    let status = remote_mcp_status(data_dir, SecurityProfile::PrivateCloud, false);
    let mut rows = Vec::with_capacity(status.active_leases.len());
    let mut meta = BTreeMap::new();
    for lease in status.active_leases {
        let allowed_tool_count = lease.allowed_tools.len();
        meta.insert(
            lease.id.clone(),
            RemoteLeaseMeta {
                expires_at: lease.expires_at,
                allowed_tools: lease.allowed_tools,
            },
        );
        rows.push(RemoteLeaseUiRow {
            id: lease.id,
            label: lease.label,
            token_prefix: lease.token_prefix,
            remaining_minutes: lease.remaining_minutes,
            allowed_tool_count,
            call_count: lease.call_count,
            secrets_redacted: lease.secrets_redacted_count,
        });
    }
    (rows, meta, status.blocked_reason)
}

fn read_rows<T: serde::de::DeserializeOwned>(path: &Path, label: &str) -> (Vec<T>, Option<String>) {
    match read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES) {
        Ok(rows) => (rows.unwrap_or_default(), None),
        Err(err) => (
            Vec::new(),
            Some(format!(
                "Could not read {label} safely (no files were modified): {err}"
            )),
        ),
    }
}

pub fn load_permission_grants_readonly(
    data_dir: &Path,
) -> (Vec<PermissionGrantUiRow>, Option<String>) {
    let path = data_dir.join("permissions").join("grants.json");
    let (grants, error) = read_rows::<PermissionGrant>(&path, "permission grants");
    let now = Utc::now();
    let rows = grants
        .into_iter()
        .filter(|g| g.is_retained(now))
        .map(|g| PermissionGrantUiRow {
            budget_label: match g.remaining_inference_budget_micro_usd() {
                Some(0) => "Budget exhausted ($0.00 left)".into(),
                Some(rem) => format!("{} remaining", format_usd_micros(rem)),
                None => "No spend cap".into(),
            },
            id: g.id.to_string(),
            app_name: g.app_name,
            scope: g.scope,
            duration: g.duration,
            remaining_uses: g.remaining_uses,
        })
        .collect();
    (rows, error)
}

pub fn goose_config_path_for(home: &Path, shell: TargetShell) -> PathBuf {
    match shell {
        TargetShell::Unix | TargetShell::Fish => home.join(".config/goose/config.yaml"),
        TargetShell::Windows => home.join("AppData/Roaming/Block/goose/config/config.yaml"),
    }
}

fn env_profile_primary_path(tool_id: &str, home: &Path, shell: TargetShell) -> PathBuf {
    let ext = match shell {
        TargetShell::Unix => "env",
        TargetShell::Fish => "fish",
        TargetShell::Windows => "ps1",
    };
    home.join(format!(".cloak/agents/{tool_id}.{ext}"))
}

pub fn tool_target_paths(
    tool_id: &str,
    home: &Path,
    shell: TargetShell,
    hermes_profile: &str,
) -> (PathBuf, PathBuf) {
    let primary = match tool_id {
        "claude-code" => home.join(".claude/settings.json"),
        "opencode" => home.join(".config/opencode/opencode.json"),
        "goose" => goose_config_path_for(home, shell),
        "codex" => home.join(".codex/config.toml"),
        "pi" => home.join(".pi/agent/models.json"),
        "prime-agent" => home.join(".prime/agent/models.json"),
        "fx" => home.join(".fx/settings.json"),
        "hermes" => hermes_home_for_profile(home, Some(hermes_profile)).join("config.yaml"),
        _ => env_profile_primary_path(tool_id, home, shell),
    };
    let mcp = match tool_id {
        "claude-code" => home.join(".claude.json"),
        "antigravity" => home.join(".gemini/config/mcp_config.json"),
        "opencode" | "codex" | "hermes" | "goose" => primary.clone(),
        "grok-build" => home.join(".cursor/mcp.json"),
        "cline" => home.join(".cline/mcp_settings.json"),
        "pi" => home.join(".pi/agent/mcp.json"),
        "prime-agent" => home.join(".prime/agent/mcp.json"),
        "zed" => home.join(".config/zed/settings.json"),
        "continue" => home.join(".continue/config.yaml"),
        _ => home.join(format!(".cloak/agents/{tool_id}-mcp.json")),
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
    let preferred = data_dir.join("agent-backups");
    let fname = backup_file_name(tool_id, hermes_profile, mcp);
    if fs::symlink_metadata(preferred.join(&fname)).is_ok() {
        return preferred;
    }
    let legacy = home.join(".cloak/agent-backups");
    if fs::symlink_metadata(legacy.join(&fname)).is_ok() {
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
    for ext in AGENT_ENV_EXTS {
        paths.push(home.join(format!(".cloak/agents/{tool_id}.{ext}")));
    }
    if home.join(".config/fish").is_dir() {
        paths.push(AgentAutoWirer::fish_conf_path(home));
    }
    if tool_id == "hermes" {
        paths.push(home.join(".hermes/active_profile"));
        let pdir = hermes_home_for_profile(home, Some(hermes_profile));
        paths.push(pdir.join("plugins/model-providers/cloak"));
        paths.push(pdir.join("plugins/model-providers/cloak/plugin.yaml"));
        paths.push(pdir.join("plugins/model-providers/cloak/__init__.py"));
    }
    for p in paths {
        storage::reject_symlink_path(&p).map_err(|e| format!("Refused symlink path: {e}"))?;
    }
    Ok(())
}

fn display_tilde_path(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rel) => format!("~/{}", rel.display()),
        Err(_) => path.display().to_string(),
    }
}

struct ConfigTarget {
    display: String,
    symlink: bool,
    action: &'static str,
}

impl ConfigTarget {
    fn inspect(path: &Path, home: &Path) -> Self {
        Self {
            display: display_tilde_path(path, home),
            symlink: storage::reject_symlink_path(path).is_err(),
            action: pick(fs::symlink_metadata(path).is_ok(), "update", "create"),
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
    for (label, target) in [("Target", primary), ("MCP target", mcp)] {
        if target.symlink {
            return format!(
                "{label} {} is a symlink (or traverses one) — writes will be refused.",
                target.display
            );
        }
    }
    let primary_disp = &primary.display;
    let mcp_disp = &mcp.display;
    let backup = pick(backup_exists, "backup present", "backup saved first");
    let wire_line = if wired {
        format!("Unwire restores {primary_disp} ({backup}) and removes the Cloak entry.")
    } else {
        let state = primary.action;
        let detail = match tool_id {
            "claude-code" => format!(
                "set env.ANTHROPIC_BASE_URL={base_url}, \
                 ANTHROPIC_API_KEY (generated), CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"
            ),
            "opencode" => format!("add provider.cloak -> {base_url}/v1"),
            "pi" | "prime-agent" => format!("add providers.cloak -> {base_url}/v1"),
            "fx" => format!("add providers.cloak -> {base_url}/v1 + env profile"),
            "goose" => format!("add managed block OPENAI_HOST={base_url}"),
            "codex" => format!("add [model_providers.cloak] -> {base_url}/v1 + env profile"),
            "hermes" => format!("add managed providers.cloak -> {base_url}/v1 + provider plugin"),
            _ => format!("write owner-only env profile targeting {base_url}/v1"),
        };
        format!("Wire will {state} {primary_disp}: {detail} ({backup}).")
    };
    let mcp_state = mcp.action;
    let mcp_line = if mcp_wired {
        format!("MCP Off removes cloak-context from {mcp_disp}.")
    } else {
        format!(
            "MCP On will {mcp_state} {mcp_disp} with cloak-context -> \
             {base_url}/v1/context/mcp."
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
    let base_url = format!("http://127.0.0.1:{door_port}");
    let openai_url = format!("{base_url}/v1");
    let mcp_url = format!("{base_url}/v1/context/mcp");
    let shell = TargetShell::current();

    let (apps, apps_error) = read_rows::<ConnectedAppRecord>(
        &data_dir.join("connected-apps.json"),
        "connected-apps.json",
    );

    let mut found = LocalToolDetector::detect_installed(home, &base_url, &openai_url, None, true);
    found.extend(LocalToolDetector::detect_wsl_tools());

    let hermes_info = detect_hermes_installation(home, &openai_url, &mcp_url, None, true);
    let profiles = &hermes_info.profiles;
    let chosen_profile = requested_hermes_profile
        .filter(|name| {
            (profiles.is_empty() && *name == "default") || profiles.iter().any(|p| p.name == *name)
        })
        .unwrap_or(&hermes_info.active_profile);
    let chosen_hermes = profiles.iter().find(|p| p.name == chosen_profile);

    let mut rows = Vec::with_capacity(LocalToolDetector::KNOWN_SPECS.len());
    for spec in LocalToolDetector::KNOWN_SPECS {
        let hit = found.iter().find(|d| d.id == spec.id);
        let (detected, path, wsl) = match hit {
            Some(d) => (true, d.path.clone(), d.wsl),
            None if spec.id == "hermes" && hermes_info.detected => {
                let hpath = hermes_info
                    .desktop_app_path
                    .clone()
                    .or_else(|| hermes_info.cli_path.clone())
                    .unwrap_or_else(|| {
                        display_tilde_path(
                            &hermes_home_for_profile(home, Some(chosen_profile)),
                            home,
                        )
                    });
                (true, hpath, false)
            }
            None => (false, "Not detected on PATH".into(), false),
        };
        let (primary_path, mcp_path) = tool_target_paths(spec.id, home, shell, chosen_profile);
        let primary = ConfigTarget::inspect(&primary_path, home);
        let mcp = ConfigTarget::inspect(&mcp_path, home);
        let hermes = chosen_hermes.filter(|_| spec.id == "hermes");
        let can_read_primary = !wsl && !primary.symlink;
        let wired = can_read_primary
            && hermes.map_or_else(
                || AgentAutoWirer::is_wired(spec.id, &base_url, &openai_url, home),
                |p| p.provider_wired,
            );
        let context_mcp_wired = !wsl
            && !mcp.symlink
            && hermes.map_or_else(
                || AgentAutoWirer::is_context_mcp_wired(spec.id, &mcp_url, home),
                |p| p.context_mcp_wired,
            );
        let backup_exists = effective_backup_dir(data_dir, home, spec.id, chosen_profile, false)
            .join(backup_file_name(spec.id, chosen_profile, false))
            .is_file();

        let mut wired_key = if !can_read_primary {
            None
        } else if spec.id == "hermes" {
            wired_hermes_api_key_for_profile(Some(chosen_profile), home)
                .or_else(|| AgentAutoWirer::wired_api_key(spec.id, home))
        } else {
            AgentAutoWirer::wired_api_key(spec.id, home)
        };
        let matched_app = wired_key
            .as_deref()
            .and_then(|k| apps.iter().find(|r| r.matches_key(k)))
            .or_else(|| apps.iter().find(|r| r.name == spec.name));
        if let Some(ref mut k) = wired_key {
            zeroize_string(k);
        }

        let preflight_summary = describe_preflight(
            spec.id,
            &primary,
            &mcp,
            wired,
            context_mcp_wired,
            backup_exists,
            &base_url,
        );
        rows.push(CodingToolUiRow {
            id: spec.id,
            name: spec.name,
            detected,
            path,
            wired,
            context_mcp_wired,
            wsl,
            per_app_local_only: matched_app.is_some_and(|app| app.policy.local_only),
            per_app_paused: matched_app.is_some_and(|app| app.policy.is_paused),
            request_count: matched_app.map_or(0, |app| app.requests),
            connected_app_registered: matched_app.is_some(),
            primary_config_path: primary.display,
            primary_symlink_blocked: primary.symlink,
            preflight_summary,
        });
    }

    ToolScanSnapshot {
        detected_count: rows.iter().filter(|r| r.detected).count(),
        hermes_profile: chosen_profile.to_owned(),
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
        secs @ 60..3600 => format!("{}m ago", secs / 60),
        secs @ 3600..86_400 => format!("{}h ago", secs / 3600),
        secs => format!("{}d ago", secs / 86_400),
    }
}

pub fn summarize_pack_scopes(pack: &ProjectContextPack) -> String {
    let folders = pack.approved_folders.len();
    let providers = pack.allowed_providers.len();
    let mut parts = vec![human_plural(folders, "folder", "folders")];
    if pack.output_folder.is_some() {
        parts.push("output scoped".into());
    }
    if providers > 0 {
        parts.push(human_plural(providers, "provider", "providers"));
    }
    if let Some(cap) = pack.max_task_cost_micro_usd {
        parts.push(format!("cap {}", format_usd_micros(cap)));
    }
    parts.join(" · ")
}

/// Checks whether a job journal entry is actually recoverable by
/// `ProjectContextPackStore::recover_handoff_commit` (requires an `Approved` proposal and a
/// checkpoint in a supported non-running state).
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

pub async fn recv_tokio_oneshot<T>(
    rx: std::sync::mpsc::Receiver<T>,
    bg: &BackgroundExecutor,
) -> Option<T> {
    loop {
        match rx.try_recv() {
            Ok(v) => return Some(v),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                bg.timer(std::time::Duration::from_millis(25)).await;
            }
        }
    }
}

pub fn proposal_status_label(status: PendingProposalStatus) -> &'static str {
    match status {
        PendingProposalStatus::Pending => "Pending review",
        PendingProposalStatus::Approved => "Approved",
        PendingProposalStatus::Denied => "Declined",
        PendingProposalStatus::Stale => "Stale",
    }
}
