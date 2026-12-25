//! Public error, event, snapshot, lifecycle, and bounded subscriber types for `DesktopService`.

use chrono::{DateTime, Utc};
use cloak_core::cloud_usage::{CloudActivityEvent, CloudFundingKind, CloudSpendAnalytics};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::state::CloudBackupPlan;
use cloak_core::{
    ContextPermissionScope, CoverLiveState, FirewallRewriteMode, ParanoidStatusSnapshot,
};
pub use cloak_door::{
    DoorRoutingEvent, DoorRoutingOutcome, DoorTransportKind, ModelCooldownSnapshot,
    ProviderCooldownSnapshot, RoutingOutcomeKind, SkippedRouteAttempt,
};
use cloak_preferences::PreferencesError;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use thiserror::Error;
use uuid::Uuid;
use wallet_clear_sign_core::{InboxProposalRef, Position, RedactedEventSummary};

#[cfg(any(test, feature = "fixture-pilot"))]
use crate::fake_worker::{WorkerDispatchBehavior, WorkerPrepBehavior};
use crate::host_readonly::HostReadOnlyError;
use crate::ledger::LedgerError;

pub const DEFAULT_EVENT_QUEUE_CAPACITY: usize = 64;
/// Private Money stays unlocked for 60 minutes after each verified unlock.
pub const PRIVATE_UNLOCK_TTL_SECS: i64 = 60 * 60;

pub const STREAM_CHUNKS: &[&str] = &[
    "Checking local workspace status and verifying offline fixture integrity... ",
    "Wallet review plans freeze exact unsigned 256-bit quantities before display. ",
    "Canonical RFC 8785 JCS binds every recipient, asset ID, fee ceiling, and signer route. ",
    "When a proposal changes mid-review, prior acknowledgments clear automatically. ",
    "Host commits use a single SQLite WAL transaction while custody stays isolated by attempt ID. ",
    "Meanwhile, this chat continues streaming smoothly without blocking wallet interactions.\n",
];

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("ledger error: {0}")]
    Ledger(#[from] LedgerError),
    #[error("canonicalization error: {0}")]
    Jcs(#[from] wallet_clear_sign_core::JcsError),
    #[error("invalid amount: {0}")]
    Amount(#[from] wallet_clear_sign_core::DecimalParseError),
    #[error("position error: {0}")]
    Position(#[from] wallet_clear_sign_core::types::PositionError),
    #[error("proposal not found: {0}")]
    NotFound(String),
    #[error("idempotency key conflict against existing proposal {0}")]
    IdempotencyConflict(String),
    #[error("session is locked ({0}); unlock to continue")]
    Locked(String),
    #[error(
        "stale revision or generation (expected rev {expected_rev}, got {got_rev}; expected gen {expected_gen}, got {got_gen})"
    )]
    StaleRevisionOrGeneration {
        expected_rev: u64,
        got_rev: u64,
        expected_gen: u64,
        got_gen: u64,
    },
    #[error("plan digest mismatch; review changed before decision")]
    PlanDigestMismatch,
    #[error("one-time review challenge mismatch")]
    ChallengeMismatch,
    #[error("grant was revoked before execution")]
    GrantRevoked,
    #[error("decision already recorded for this proposal")]
    DecisionAlreadyRecorded,
    #[error("missing required risk acknowledgments: {0:?}")]
    MissingRiskAcknowledgments(Vec<String>),
    #[error("owner presence verification failed or was cancelled: {0}")]
    PresenceFailed(String),
    #[error("operation cannot execute: {0}")]
    ExecutionBlocked(String),
    #[error("approval binding revalidation failed: {0}")]
    ApprovalRevalidation(String),
    #[error("insufficient spendable balance for {asset_id}")]
    InsufficientBalance { asset_id: String },
    #[error("accounting inconsistency: {0}")]
    AccountingInconsistency(String),
    #[error("interrupted at host stage {0:?}")]
    InjectedHostInterruption(HostInterruptionPoint),
    #[error("worker unavailable or failed: {0}")]
    Worker(String),
    #[error("fixture pilot is disabled in this build")]
    FixtureDisabled,
    #[error("memory governor denied prover lease: {0}")]
    ProverBusy(String),
    #[error("caller disconnected before dispatch claim; request cancelled cleanly")]
    CallerDisconnectedBeforeDispatch,
    #[error("preferences error: {0}")]
    Preferences(#[from] PreferencesError),
    #[error("host read-only error: {0}")]
    HostReadOnly(#[from] HostReadOnlyError),
    #[error("runtime initialization error: {0}")]
    Runtime(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostInterruptionPoint {
    BeforeHostDecisionCommit,
    AfterHostDecisionCommitBeforeWorkerPrep,
    AfterWorkerPrepBeforeHostRecord,
    BeforeDispatchClaimCommit,
    AfterDispatchClaimBeforeWorkerSend,
}

#[derive(Debug, Clone, Default)]
pub struct DispatchFaultInjector {
    pub host_interrupt: Option<HostInterruptionPoint>,
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub worker_prep: WorkerPrepBehavior,
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub worker_dispatch: WorkerDispatchBehavior,
    pub disconnect_rpc_before_claim: bool,
    pub disconnect_rpc_after_claim: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceEvidence {
    pub(crate) owner_principal_id: Uuid,
    pub(crate) device_id: String,
    pub(crate) auth_generation: u64,
    pub(crate) lock_epoch: u64,
    pub(crate) nonce: String,
    pub(crate) verified: bool,
    pub(crate) reason: Option<String>,
    pub(crate) simulated: bool,
}

impl PresenceEvidence {
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fn simulated_verified(auth_generation: u64) -> Self {
        Self {
            owner_principal_id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001),
            device_id: "fixture-owner-presence".into(),
            auth_generation,
            lock_epoch: 0,
            nonce: String::new(),
            verified: true,
            reason: None,
            simulated: true,
        }
    }

    pub fn unverified(auth_generation: u64, reason: impl Into<String>) -> Self {
        Self {
            owner_principal_id: Uuid::nil(),
            device_id: String::new(),
            auth_generation,
            lock_epoch: 0,
            nonce: String::new(),
            verified: false,
            reason: Some(reason.into()),
            simulated: false,
        }
    }

    pub(crate) fn from_platform_payload(
        principal: Uuid,
        device: &str,
        nonce: &str,
        lock_epoch: u64,
        p: cloak_platform::PresenceEvidencePayload,
    ) -> Self {
        let verified = p.verified
            && p.mechanism != cloak_platform::PresenceMechanism::Unavailable
            && !principal.is_nil()
            && !device.trim().is_empty()
            && !nonce.trim().is_empty()
            && p.owner_principal_id == principal.to_string()
            && p.device_id == device
            && p.nonce == nonce;
        Self {
            owner_principal_id: principal,
            device_id: p.device_id,
            auth_generation: p.auth_generation,
            lock_epoch,
            nonce: p.nonce,
            verified,
            reason: p.reason,
            simulated: false,
        }
    }

    pub fn owner_principal_id(&self) -> Uuid {
        self.owner_principal_id
    }
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    pub fn auth_generation(&self) -> u64 {
        self.auth_generation
    }
    pub fn is_verified(&self) -> bool {
        self.verified
    }
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    pub(crate) fn is_authorized_for(
        &self,
        principal: Uuid,
        device: &str,
        live_gen: u64,
        live_epoch: u64,
        fixture_mode: bool,
    ) -> bool {
        self.verified
            && self.auth_generation == live_gen
            && !self.device_id.trim().is_empty()
            && !self.owner_principal_id.is_nil()
            && if self.simulated {
                fixture_mode
            } else {
                self.owner_principal_id == principal
                    && self.device_id == device
                    && self.lock_epoch == live_epoch
                    && !self.nonce.trim().is_empty()
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleEvent {
    PreparingForExit,
    SystemSleep,
    ScreenSleep,
    SessionLock,
    LockPrivate,
    UserSwitch,
    EmergencyLockdown,
    OfflineEnforced(bool),
    SecurityProfileChanged(SecurityProfile),
    DoorPaused(bool),
    LeavePrivateFunds,
    RailChanged {
        new_rail: String,
    },
    WindowHidden,
    WindowMinimized,
    WindowClosed,
    ForegroundLossForOsAuth,
    OsAuthCompleted {
        auth_generation: u64,
        succeeded: bool,
    },
    UnlockWithFreshPresence,
    UnlockWithVerifiedPresence(PresenceEvidence),
    RpcCallerDisconnected {
        proposal_id: String,
    },
    RevokeGrant {
        grant_id: String,
    },
    ForkReset {
        new_instance_gen: String,
    },
    TorAvailabilityChanged(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeardownAck {
    pub hard_locked: bool,
    pub clipboard_cleared: bool,
    pub service_generation: u64,
    pub policy_epoch: u64,
    pub cancelled_unclaimed_proposals: Vec<String>,
    pub preserved_claimed_attempts: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: u64,
    pub role: String,
    pub content: String,
    pub streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatReplayState {
    pub messages: Vec<ChatMessage>,
    pub total_chunks_emitted: u64,
    pub streaming_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceSnapshot {
    pub cursor_seq: u64,
    pub service_generation: u64,
    pub policy_epoch: u64,
    pub accounting_revision: u64,
    pub security_profile: SecurityProfile,
    pub apps_paused: bool,
    pub offline_session_enforced: bool,
    pub tor_available: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    #[serde(default)]
    pub private_unlocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_unlocked_until_unix: Option<i64>,
    pub os_auth_in_progress: bool,
    pub clipboard_has_owned_secret: bool,
    pub inbox: Vec<InboxProposalRef>,
    pub positions: Vec<Position>,
    pub recent_audit: Vec<RedactedEventSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAckScope {
    pub service_gen: u64,
    pub workspace_id: String,
    pub thread_id: String,
    pub thread_gen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSaveAck {
    pub scope: SaveAckScope,
    pub snapshot_seq: u64,
    pub content_rev: u64,
    pub draft_rev: u64,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPermissionPromptDto {
    pub prompt_id: Uuid,
    pub app_id: Uuid,
    pub app_name: String,
    pub scope: ContextPermissionScope,
    pub scope_title: String,
    pub detail: String,
    pub timeout_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ServiceEventKind {
    InboxUpdated {
        item: InboxProposalRef,
    },
    ProposalMutated {
        proposal_id: String,
        new_revision: u64,
        announcement: String,
    },
    OperationUpdated {
        proposal_id: String,
        attempt_id: String,
        stage: String,
        announcement: String,
    },
    LifecycleChanged {
        locked: bool,
        reason: Option<String>,
        os_auth_in_progress: bool,
    },
    ProgressCoalesced {
        proposal_id: String,
        percent: u8,
        generation: u64,
    },
    WorkspaceUpdated {
        thread_id: Option<String>,
        event_seq: u64,
    },
    SaveAck {
        ack: ThreadSaveAck,
    },
    AgentHomeUpdated {
        announcement: String,
    },
    ScienceUpdated {
        tool: String,
    },
    ConnectedAppsChanged,
    ContextPermissionPromptChanged {
        prompt: Option<ContextPermissionPromptDto>,
    },
    SnapshotResync {
        snapshot: Box<ServiceSnapshot>,
    },
}

impl ServiceEventKind {
    fn is_durable(&self) -> bool {
        !matches!(
            self,
            Self::ProgressCoalesced { .. }
                | Self::WorkspaceUpdated { .. }
                | Self::SaveAck { .. }
                | Self::ScienceUpdated { .. }
                | Self::ConnectedAppsChanged
                | Self::ContextPermissionPromptChanged { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceEvent {
    pub seq: u64,
    pub service_generation: u64,
    pub kind: ServiceEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainOutcome {
    Events(Vec<ServiceEvent>),
    ResyncNeeded { last_delivered_seq: u64 },
}

#[derive(Debug)]
pub struct EventSubscriber {
    capacity: usize,
    queue: VecDeque<ServiceEvent>,
    coalesced_progress: Option<ServiceEvent>,
    coalesced_workspace: Option<ServiceEvent>,
    overflowed: bool,
    last_delivered_seq: u64,
    wakeup_tx: smol::channel::Sender<()>,
    wakeup_rx: smol::channel::Receiver<()>,
}

impl EventSubscriber {
    pub(crate) fn new(capacity: usize, initial_cursor: u64) -> Self {
        let (wakeup_tx, wakeup_rx) = smol::channel::bounded(1);
        Self {
            capacity: capacity.max(2),
            queue: VecDeque::new(),
            coalesced_progress: None,
            coalesced_workspace: None,
            overflowed: false,
            last_delivered_seq: initial_cursor,
            wakeup_tx,
            wakeup_rx,
        }
    }

    pub fn wakeup_receiver(&self) -> smol::channel::Receiver<()> {
        self.wakeup_rx.clone()
    }
    pub fn rearm_wakeup(&self) {
        let _ = self.wakeup_tx.try_send(());
    }
    pub fn last_delivered_seq(&self) -> u64 {
        self.last_delivered_seq
    }

    pub(crate) fn push_event(&mut self, mut ev: ServiceEvent) {
        use ServiceEventKind::{ProgressCoalesced, WorkspaceUpdated};
        match &mut ev.kind {
            ProgressCoalesced { .. } => self.coalesced_progress = Some(ev),
            WorkspaceUpdated { thread_id, .. } => {
                if let Some(WorkspaceUpdated { thread_id: old, .. }) =
                    self.coalesced_workspace.as_ref().map(|e| &e.kind)
                    && old != thread_id
                {
                    *thread_id = None;
                }
                self.coalesced_workspace = Some(ev);
            }
            _ => {
                if self.queue.len() >= self.capacity {
                    self.queue.pop_front();
                    self.overflowed = true;
                }
                self.queue.push_back(ev);
            }
        }
        self.rearm_wakeup();
    }

    pub fn drain_events(&mut self) -> DrainOutcome {
        if self.overflowed {
            return DrainOutcome::ResyncNeeded {
                last_delivered_seq: self.last_delivered_seq,
            };
        }
        let mut out: Vec<ServiceEvent> = self.queue.drain(..).collect();
        for ev in out.iter().filter(|e| e.kind.is_durable()) {
            self.last_delivered_seq = self.last_delivered_seq.max(ev.seq);
        }
        out.extend(self.coalesced_progress.take());
        out.extend(self.coalesced_workspace.take());
        DrainOutcome::Events(out)
    }

    pub fn apply_snapshot_resync(&mut self, snap_seq: u64) {
        self.overflowed = false;
        self.last_delivered_seq = self.last_delivered_seq.max(snap_seq);
        self.queue
            .retain(|e| e.seq > snap_seq || !e.kind.is_durable());
        if !self.queue.is_empty()
            || self.coalesced_progress.is_some()
            || self.coalesced_workspace.is_some()
        {
            self.rearm_wakeup();
        }
    }

    pub fn drain(&mut self, snapshot_fn: impl FnOnce() -> ServiceSnapshot) -> Vec<ServiceEvent> {
        if let DrainOutcome::Events(events) = self.drain_events() {
            return events;
        }
        let snapshot = Box::new(snapshot_fn());
        self.apply_snapshot_resync(snapshot.cursor_seq);
        vec![ServiceEvent {
            seq: snapshot.cursor_seq,
            service_generation: snapshot.service_generation,
            kind: ServiceEventKind::SnapshotResync { snapshot },
        }]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProverLeaseHandle {
    pub lease_id: u64,
    pub job_id: String,
    pub stop_pending: bool,
}

pub const DOOR_GATEWAY_POLICY_FILE: &str = "door-gateway-policy.json";
pub const DOOR_GATEWAY_POLICY_VERSION: u32 = 1;
pub const MIN_DOOR_PORT: u16 = 1024;
pub const MAX_DOOR_PORT: u16 = u16::MAX;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoorGatewayPolicy {
    pub version: u32,
    pub block_secrets: bool,
    pub mask_entities: bool,
    pub neural_pii_enabled: bool,
    pub cover_traffic: bool,
    pub rewrite_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_backups: Option<(bool, CloudBackupPlan)>,
    #[serde(default)]
    pub cloud_suspended: bool,
    /// Last provider choice. This cannot authorize cloud routing or override a live route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_cloud_route: Option<DoorRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_tor: Option<bool>,
}

impl DoorGatewayPolicy {
    pub(super) fn selected_route(&self, default: DoorRoute, suspended: bool) -> DoorRoute {
        if default.is_cloud() && !suspended {
            default
        } else {
            self.preferred_cloud_route
                .filter(|r| r.is_cloud())
                .unwrap_or(DoorRoute::Tempo)
        }
    }
}

impl Default for DoorGatewayPolicy {
    fn default() -> Self {
        Self {
            version: DOOR_GATEWAY_POLICY_VERSION,
            block_secrets: true,
            mask_entities: true,
            neural_pii_enabled: false,
            cover_traffic: true,
            rewrite_enabled: true,
            cloud_backups: None,
            cloud_suspended: false,
            preferred_cloud_route: None,
            token_tor: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorGatewayConfig {
    pub enabled: Option<bool>,
    pub paused: Option<bool>,
    pub port: Option<u16>,
    pub block_secrets: Option<bool>,
    pub mask_entities: Option<bool>,
    pub neural_pii_enabled: Option<bool>,
    pub cover_traffic: Option<bool>,
    pub rewrite_enabled: Option<bool>,
    pub rewrite_mode: Option<FirewallRewriteMode>,
    pub restart: bool,
    pub spend_guard_enabled: Option<bool>,
    pub daily_cap_micro_usd: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorParanoidSnapshot {
    pub enabled: bool,
    pub saved_profile: Option<SecurityProfile>,
    pub local_model_ready: bool,
    pub tor_ready: bool,
    pub rewriter_ready: bool,
    pub zkapi_ready: bool,
    pub last_notice: Option<String>,
    pub status: ParanoidStatusSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorCoverSnapshot {
    pub configured_enabled: bool,
    pub required_by_policy: bool,
    pub effective_enabled: bool,
    pub live_state: CoverLiveState,
    pub status_label: String,
    pub detail: String,
    pub tor_available: bool,
    pub total_requests: u32,
    pub total_bytes: u64,
    pub failed_requests: u32,
    pub max_requests_per_session: u32,
    pub max_bytes_per_session: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorRewriteSnapshot {
    pub enabled: bool,
    pub mode: FirewallRewriteMode,
    pub locked_by_paranoid: bool,
    pub model_label: String,
    pub model_installed: bool,
    pub binary_available: bool,
    pub worker_running: bool,
    pub ready: bool,
    pub status_label: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorGatewaySnapshot {
    pub enabled: bool,
    pub running: bool,
    pub paused: bool,
    #[serde(default)]
    pub pause_save_pending: bool,
    pub suspended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend_reason: Option<String>,
    pub bound_port: Option<u16>,
    pub configured_port: u16,
    pub active_policy: DoorGatewayPolicy,
    pub last_error: Option<String>,
    pub policy_error: Option<String>,
    pub requests_handled: u64,
    #[serde(skip)]
    pub app_requests: std::collections::HashMap<Uuid, u64>,
    pub generation: u64,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub paranoid: DoorParanoidSnapshot,
    pub cover_traffic: DoorCoverSnapshot,
    pub rewrite: DoorRewriteSnapshot,
}

pub const SPEND_LEDGER_RETENTION_CAP: usize = cloak_door::MAX_ACTIVITY_ENTRIES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudRefundStatus {
    None,
    Pending,
    Verified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudReceiptSummaryRow {
    pub event: CloudActivityEvent,
    pub provider_id: String,
    pub provider_name: String,
    pub authorized_max_micro_usd: u64,
    pub actual_charge_micro_usd: Option<u64>,
    pub network_fee_micro_usd: Option<u64>,
    pub refund_status: CloudRefundStatus,
    pub refunded_micro_usd: u64,
    pub pending_refund_micro_usd: u64,
    pub tx_hash: Option<String>,
    pub is_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudActivitySnapshot {
    pub analytics: CloudSpendAnalytics,
    pub events: Vec<CloudActivityEvent>,
    pub rows: Vec<CloudReceiptSummaryRow>,
    pub settled_wallet_micro_usd: u64,
    pub settled_account_credits_micro_usd: u64,
    pub settled_diem_credits_micro_usd: u64,
    pub estimated_wallet_micro_usd: u64,
    pub estimated_account_credits_micro_usd: u64,
    pub pending_reserved_micro_usd: u64,
    pub pending_ambiguous_micro_usd: u64,
    pub pending_count: usize,
    pub refunded_verified_micro_usd: u64,
    pub refunded_pending_micro_usd: u64,
    pub refunded_count: usize,
    pub failed_or_released_count: usize,
    pub retained_count: usize,
    pub retention_cap: usize,
    pub ledger_corrupted: bool,
    pub ledger_corruption_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudBalanceFreshness {
    Live,
    Cached,
    Stale,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRailBalanceItem {
    pub rail_id: String,
    pub rail_name: String,
    pub asset_label: String,
    pub amount_display: String,
    pub amount_micro_usd: Option<u64>,
    pub reserved_display: Option<String>,
    pub note: String,
    pub funding_kind: CloudFundingKind,
    pub separate_from_wallet: bool,
    pub freshness: CloudBalanceFreshness,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRailBalancesSnapshot {
    pub wallet_rails: Vec<CloudRailBalanceItem>,
    pub account_credit_rails: Vec<CloudRailBalanceItem>,
    pub wallet_total_micro_usd: Option<u64>,
    pub account_credits_total_micro_usd: Option<u64>,
    pub sync_note: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppSpendLimits {
    pub daily_limit_micro_usd: Option<u64>,
    pub monthly_limit_micro_usd: Option<u64>,
    pub per_request_limit_micro_usd: Option<u64>,
}

impl ConnectedAppSpendLimits {
    pub fn validate(self) -> Result<(), String> {
        let day = self.daily_limit_micro_usd;
        let month = self.monthly_limit_micro_usd;
        let request = self.per_request_limit_micro_usd;
        if [day, month, request].contains(&Some(0)) {
            return Err("Use a positive amount or leave the cap blank.".into());
        }
        if request.zip(day).is_some_and(|(r, d)| r > d) {
            return Err("Per-request cap exceeds the daily cap.".into());
        }
        if day.zip(month).is_some_and(|(d, m)| d > m) {
            return Err("Daily cap exceeds the monthly cap.".into());
        }
        if request.zip(month).is_some_and(|(r, m)| r > m) {
            return Err("Per-request cap exceeds the monthly cap.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorRoutingMapSnapshot {
    pub events: Vec<DoorRoutingEvent>,
    pub blocked_events: Vec<DoorRoutingEvent>,
    pub active_cooldowns: Vec<ProviderCooldownSnapshot>,
    pub default_route: DoorRoute,
    pub default_provider: String,
    pub default_transport: DoorTransportKind,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub door_paused: bool,
    pub smart_auto_failover: bool,
    pub retained_count: usize,
    pub retention_cap: usize,
    pub total_answered: usize,
    pub total_blocked: usize,
    pub total_fallback_hops: usize,
    pub total_masked_details: usize,
    pub total_restored_details: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<DateTime<Utc>>,
}
