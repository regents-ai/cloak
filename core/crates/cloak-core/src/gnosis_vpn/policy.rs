//! Gnosis VPN state machine, posture coordination, owner-only journal, and `ApprovalBindingV3` gate.
//!
//! Security invariants:
//! 1. Reads (`inspect_gnosis_vpn_status*`, `load_gnosis_vpn_journal_read_only`) are strictly
//!    side-effect free and NEVER mutate persisted state.
//! 2. Cloak's app-scoped Tor proxy and Gnosis VPN's machine-wide HOPR mixnet tunnel are kept
//!    strictly distinct: Gnosis VPN never pretends to satisfy `Local only` or `Anon only`, and
//!    switching to `Local only` or `Offline Session` unconditionally tears down active Cloak-managed
//!    tunnels.
//! 3. `start_worker` and `connect` require fresh `ApprovalBindingV3` verification against the live
//!    `PolicyEpochStore`, verified `gnosis_vpn-ctl` SHA-256 pinning, and `PrivateCloud` posture.
//! 4. `disconnect` and `stop_worker` remain allowed even under `Local only` or `Offline Session`
//!    so the user can always shut down machine-wide traffic.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use uuid::Uuid;

use crate::agent_home::{PolicyEpochStore, PolicySnapshot};
use crate::app_platform::{
    OwnerOnlyJournal, PendingProposalItem, PendingProposalStatus, compute_posture_hash,
    mint_two_step_jcs_digests,
};
use crate::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use crate::gnosis_vpn::protocol::{
    DEFAULT_KEEP_ALIVE, GnosisVpnConnectionPhase, GnosisVpnCtlRunner, GnosisVpnDaemonSnapshot,
    GnosisVpnReachability, VerifiedProcessCtlRunner, parse_action_reply,
    query_daemon_snapshot_with_options,
};
use crate::gnosis_vpn::verify::{
    DEFAULT_SOCKET_PATH, GnosisVpnBinaryReport, GnosisVpnBinaryRole, PinnedBinaryEntry,
    current_platform_label, inspect_binaries, is_safe_binary_path, normalize_sha256_hex,
    standard_install_dirs, validate_pinned_binary_location, verify_ctl_for_execution,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::state::constant_time_eq;
use crate::trust_bundle::sha256_file_hex;

pub const GNOSIS_VPN_JOURNAL_SCHEMA_VERSION: u32 = 1;
pub const GNOSIS_VPN_MAX_PROPOSALS: usize = 64;
pub const GNOSIS_VPN_MAX_EVENTS: usize = 120;
pub const GNOSIS_VPN_MAX_PENDING_APPROVALS: usize = 16;

#[derive(Debug, Clone, Error)]
pub enum GnosisVpnError {
    #[error("{1}")]
    Coded(&'static str, String),
}

impl GnosisVpnError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Coded(c, _) => c,
        }
    }

    pub fn new(code: &'static str, msg: impl Into<String>) -> Self {
        Self::Coded(code, msg.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GnosisVpnActionKind {
    StartWorker,
    StopWorker,
    Connect,
    Disconnect,
    QuickProbe,
}

impl GnosisVpnActionKind {
    pub const fn op_id(self) -> &'static str {
        match self {
            Self::StartWorker => "gnosis_vpn.start_worker",
            Self::StopWorker => "gnosis_vpn.stop_worker",
            Self::Connect => "gnosis_vpn.connect",
            Self::Disconnect => "gnosis_vpn.disconnect",
            Self::QuickProbe => "gnosis_vpn.quick_probe",
        }
    }

    pub const fn requires_approval_binding(self) -> bool {
        matches!(self, Self::StartWorker | Self::Connect)
    }

    pub const fn is_teardown(self) -> bool {
        matches!(self, Self::Disconnect | Self::StopWorker)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GnosisVpnProposalStatus {
    PendingOwnerApproval,
    Approved,
    Dismissed,
    Expired,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnProposal {
    pub proposal_id: String,
    pub action: GnosisVpnActionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_id: Option<String>,
    pub proposed_by: String,
    pub rationale: String,
    pub status: GnosisVpnProposalStatus,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub step_a_digest: String,
    pub step_b_digest: String,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnAuditEvent {
    pub event_id: String,
    pub revision: u64,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_id: Option<String>,
    pub outcome: String,
    pub detail: String,
    pub recorded_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnPendingApproval {
    pub approval_id: Uuid,
    pub challenge_nonce: String,
    pub binding_sha256: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnJournal {
    pub schema_version: u32,
    pub revision: u64,
    #[serde(default)]
    pub pinned_binaries: BTreeMap<String, PinnedBinaryEntry>,
    #[serde(default)]
    pub proposals: Vec<GnosisVpnProposal>,
    #[serde(default)]
    pub pending_approvals: Vec<GnosisVpnPendingApproval>,
    #[serde(default)]
    pub events: Vec<GnosisVpnAuditEvent>,
    #[serde(default)]
    pub cloak_managed_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_destination: Option<String>,
}

impl Default for GnosisVpnJournal {
    fn default() -> Self {
        Self {
            schema_version: GNOSIS_VPN_JOURNAL_SCHEMA_VERSION,
            revision: 0,
            pinned_binaries: BTreeMap::new(),
            proposals: Vec::new(),
            pending_approvals: Vec::new(),
            events: Vec::new(),
            cloak_managed_session: false,
            last_connected_destination: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnPostureDecision {
    pub connect_allowed: bool,
    pub disconnect_allowed: bool,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub security_profile: String,
    pub offline_session_enforced: bool,
    pub cloak_tor_running: bool,
    pub requires_teardown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorVsMixnetRow {
    pub dimension: String,
    pub cloak_tor: String,
    pub gnosis_vpn_hopr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnWorkspaceSnapshot {
    pub revision: u64,
    pub policy_epoch: u64,
    pub posture: GnosisVpnPostureDecision,
    pub verification: GnosisVpnBinaryReport,
    pub daemon: GnosisVpnDaemonSnapshot,
    pub proposals: Vec<GnosisVpnProposal>,
    pub recent_events: Vec<GnosisVpnAuditEvent>,
    pub tor_vs_mixnet: Vec<TorVsMixnetRow>,
    pub boundary_notice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnApprovalReview {
    pub binding: ApprovalBindingV3,
    pub binding_sha256: String,
    pub summary: String,
    pub privilege_notice: String,
    pub keep_alive: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnActionRequest {
    pub action: GnosisVpnActionKind,
    #[serde(default)]
    pub destination_id: Option<String>,
    #[serde(default)]
    pub keep_alive: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub approval_binding: Option<ApprovalBindingV3>,
    #[serde(default)]
    pub source_proposal_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnActionOutcome {
    pub revision: u64,
    pub message: String,
    pub snapshot: GnosisVpnWorkspaceSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnTeardownOutcome {
    pub disconnected: bool,
    pub note: String,
    pub revision: u64,
}

pub fn default_gnosis_vpn_journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join("gnosis-vpn-journal.json")
}

/// Strictly side-effect-free read of the owner-only Gnosis VPN journal.
pub fn load_gnosis_vpn_journal_read_only(
    data_dir: &Path,
) -> Result<GnosisVpnJournal, GnosisVpnError> {
    let journal =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    journal
        .load_read_only()
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))
}

pub fn tor_vs_mixnet_comparison() -> Vec<TorVsMixnetRow> {
    vec![
        TorVsMixnetRow {
            dimension: "Traffic scope".into(),
            cloak_tor: "Cloak app requests only (local SOCKS5 proxy).".into(),
            gnosis_vpn_hopr: "Machine-wide WireGuard tunnel for all OS traffic.".into(),
        },
        TorVsMixnetRow {
            dimension: "Routing & privacy".into(),
            cloak_tor: "3-hop Tor onion circuits; hides IP from endpoints.".into(),
            gnosis_vpn_hopr: "Incentivized HOPR mixnet + Sphinx packet mixing.".into(),
        },
        TorVsMixnetRow {
            dimension: "OS privilege".into(),
            cloak_tor: "Unprivileged bundled daemon managed inside Cloak.".into(),
            gnosis_vpn_hopr: "Privileged gnosis_vpn-root + per-user gnosis_vpn-worker.".into(),
        },
        TorVsMixnetRow {
            dimension: "Funding & cost".into(),
            cloak_tor: "Free; no wallet or token balance required.".into(),
            gnosis_vpn_hopr: "Gnosis Chain Safe (wxHOPR + xDai gas + PIX pool).".into(),
        },
    ]
}

pub fn evaluate_gnosis_vpn_posture(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    cloak_tor_running: bool,
    verification: &GnosisVpnBinaryReport,
    daemon: &GnosisVpnDaemonSnapshot,
) -> GnosisVpnPostureDecision {
    let disconnect_allowed =
        verification.ctl_verified && daemon.reachability != GnosisVpnReachability::InUseByOtherUser;
    let is_tunnel_active = matches!(
        daemon.connection.phase,
        GnosisVpnConnectionPhase::Connected
            | GnosisVpnConnectionPhase::Connecting
            | GnosisVpnConnectionPhase::Reconnecting
    );
    let make =
        |connect_allowed, can_disconnect, code: &str, reason: Option<String>, requires_teardown| {
            GnosisVpnPostureDecision {
                connect_allowed,
                disconnect_allowed: can_disconnect,
                code: code.into(),
                reason,
                security_profile: profile.as_str().into(),
                offline_session_enforced,
                cloak_tor_running,
                requires_teardown,
            }
        };

    if offline_session_enforced {
        return make(
            false,
            disconnect_allowed,
            "blocked_offline",
            Some(
                "Offline Session blocks starting or connecting Gnosis VPN. Active tunnels must disconnect."
                    .into(),
            ),
            is_tunnel_active,
        );
    }

    match profile {
        SecurityProfile::LocalOnly => make(
            false,
            disconnect_allowed,
            "blocked_local_only",
            Some(
                concat!(
                    "Local only blocks Gnosis VPN because the HOPR mixnet connects ",
                    "to external relays and Gnosis Chain. Switch Connections to All modes.",
                )
                .into(),
            ),
            is_tunnel_active,
        ),
        SecurityProfile::AnonCloud => make(
            false,
            disconnect_allowed,
            "blocked_anon_only",
            Some(
                concat!(
                    "Anon only keeps Cloak on app-scoped Tor. Gnosis VPN opens a separate ",
                    "machine-wide HOPR tunnel and talks to Gnosis Chain; switch Connections ",
                    "to All modes to connect.",
                )
                .into(),
            ),
            is_tunnel_active,
        ),
        SecurityProfile::PrivateCloud => {
            if !verification.ctl_verified {
                return make(
                    false,
                    false,
                    "binary_verification_required",
                    Some(
                        "Install Gnosis VPN and confirm the SHA-256 pin for gnosis_vpn-ctl before connecting."
                            .into(),
                    ),
                    false,
                );
            }
            if daemon.reachability == GnosisVpnReachability::InUseByOtherUser {
                return make(
                    false,
                    false,
                    "in_use_by_other_user",
                    daemon.message.clone(),
                    false,
                );
            }
            if !daemon.other_vpns.is_empty() {
                return make(
                    false,
                    disconnect_allowed,
                    "other_vpn_active",
                    Some(format!(
                        "Disconnect active VPN interface ({}) before connecting Gnosis VPN.",
                        daemon.other_vpns.join(", ")
                    )),
                    false,
                );
            }
            make(true, disconnect_allowed, "allowed", None, false)
        }
    }
}

/// Reads the authoritative `PolicyEpochStore` strictly read-only and verifies that it matches the
/// caller's reported security profile and offline state. Never mutates `PolicyEpochStore`.
pub fn live_policy_snapshot(
    data_dir: &Path,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, GnosisVpnError> {
    let snap = PolicyEpochStore::open(data_dir)
        .current(now)
        .map_err(|e| GnosisVpnError::new("policy_epoch_error", e.to_string()))?
        .ok_or_else(|| {
            GnosisVpnError::new(
                "policy_epoch_missing",
                "Live policy snapshot is not initialized yet. Refresh posture and retry.",
            )
        })?;
    if snap.policy_epoch == 0 {
        return Err(GnosisVpnError::new(
            "policy_epoch_missing",
            "Live policy epoch is uninitialized. Refresh posture and retry.",
        ));
    }
    if snap.dimensions.security_profile != profile
        || snap.dimensions.offline_session_enforced != offline_session_enforced
    {
        return Err(GnosisVpnError::new(
            "posture_hash_drift",
            "Security posture does not match live PolicyEpochStore; refresh and retry.",
        ));
    }
    Ok(snap)
}

fn read_live_policy_epoch_read_only(data_dir: &Path, now: DateTime<Utc>) -> u64 {
    PolicyEpochStore::open(data_dir)
        .current(now)
        .ok()
        .flatten()
        .map(|s| s.policy_epoch)
        .unwrap_or(0)
}

pub fn validate_destination_id(raw: &str) -> Result<String, GnosisVpnError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(GnosisVpnError::new(
            "invalid_destination",
            "Destination ID must be between 1 and 128 characters.",
        ));
    }
    if trimmed.starts_with('-') {
        return Err(GnosisVpnError::new(
            "invalid_destination",
            "Destination ID cannot start with '-'.",
        ));
    }
    let ok = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    if !ok {
        return Err(GnosisVpnError::new(
            "invalid_destination",
            "Destination ID contains unsupported characters.",
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_keep_alive(raw: Option<&str>) -> Result<String, GnosisVpnError> {
    let s = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(DEFAULT_KEEP_ALIVE);
    if s.len() > 16 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(GnosisVpnError::new(
            "invalid_keep_alive",
            "Keep-alive duration must look like 10m, 30m, or 1h.",
        ));
    }
    Ok(s.to_string())
}

#[derive(Clone, Copy)]
pub struct GnosisVpnRuntimeEnv<'a> {
    pub search_dirs: &'a [PathBuf],
    pub socket_path: &'a Path,
    pub platform: &'a str,
    pub runner: &'a dyn GnosisVpnCtlRunner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GnosisVpnPostureInput {
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub cloak_tor_running: bool,
}

pub fn inspect_gnosis_vpn_status(
    data_dir: &Path,
    posture: GnosisVpnPostureInput,
    socket_override: Option<&Path>,
    now: DateTime<Utc>,
) -> Result<GnosisVpnWorkspaceSnapshot, GnosisVpnError> {
    let default_sock = Path::new(DEFAULT_SOCKET_PATH);
    if let Some(sock) = socket_override
        && !sock.as_os_str().is_empty()
        && sock != default_sock
    {
        return Err(GnosisVpnError::new(
            "invalid_socket_path",
            "Custom Gnosis VPN socket path overrides are not permitted.",
        ));
    }
    let runner = VerifiedProcessCtlRunner;
    let dirs = standard_install_dirs();
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &dirs,
        socket_path: default_sock,
        platform: current_platform_label(),
        runner: &runner,
    };
    inspect_gnosis_vpn_status_with_runner(data_dir, posture, env, now)
}

pub fn inspect_gnosis_vpn_status_with_runner(
    data_dir: &Path,
    posture_in: GnosisVpnPostureInput,
    env: GnosisVpnRuntimeEnv<'_>,
    now: DateTime<Utc>,
) -> Result<GnosisVpnWorkspaceSnapshot, GnosisVpnError> {
    let journal = load_gnosis_vpn_journal_read_only(data_dir)?;
    let verification = inspect_binaries(
        &journal.pinned_binaries,
        env.search_dirs,
        env.socket_path,
        env.platform,
    );

    let include_balance =
        !posture_in.offline_session_enforced && posture_in.profile != SecurityProfile::LocalOnly;
    let daemon = match verify_ctl_for_execution(&journal.pinned_binaries, env.search_dirs) {
        Ok((ctl_path, _)) => query_daemon_snapshot_with_options(
            env.runner,
            &ctl_path,
            Some(env.socket_path),
            include_balance,
        ),
        Err((code, msg)) => GnosisVpnDaemonSnapshot {
            reachability: if code == "gnosis_vpn_not_installed" {
                GnosisVpnReachability::NotInstalled
            } else {
                GnosisVpnReachability::UnverifiedBinary
            },
            service_error_code: Some(code.into()),
            message: Some(msg),
            ..Default::default()
        },
    };

    let posture = evaluate_gnosis_vpn_posture(
        posture_in.profile,
        posture_in.offline_session_enforced,
        posture_in.cloak_tor_running,
        &verification,
        &daemon,
    );
    let policy_epoch = read_live_policy_epoch_read_only(data_dir, now);

    Ok(GnosisVpnWorkspaceSnapshot {
        revision: journal.revision,
        policy_epoch,
        posture,
        verification,
        daemon,
        proposals: journal.proposals,
        recent_events: journal.events,
        tor_vs_mixnet: tor_vs_mixnet_comparison(),
        boundary_notice: concat!(
            "Gnosis VPN routes your entire machine through the HOPR mixnet using the privileged ",
            "gnosis_vpn-root service and your per-user gnosis_vpn-worker. Cloak's Tor toggle ",
            "remains separate and covers only Cloak's own app requests."
        )
        .into(),
    })
}

#[derive(Debug, Clone)]
pub struct GnosisVpnPinRequest<'a> {
    pub role: GnosisVpnBinaryRole,
    pub binary_path: &'a Path,
    pub expected_sha256: &'a str,
    pub release_tag: Option<String>,
}

pub fn pin_verified_binary(
    data_dir: &Path,
    role: GnosisVpnBinaryRole,
    binary_path: &Path,
    expected_sha256: &str,
    release_tag: Option<String>,
    now: DateTime<Utc>,
) -> Result<PinnedBinaryEntry, GnosisVpnError> {
    let dirs = standard_install_dirs();
    pin_verified_binary_in_dirs(
        data_dir,
        GnosisVpnPinRequest {
            role,
            binary_path,
            expected_sha256,
            release_tag,
        },
        &dirs,
        now,
    )
}

pub fn pin_verified_binary_in_dirs(
    data_dir: &Path,
    req: GnosisVpnPinRequest<'_>,
    allowed_dirs: &[PathBuf],
    now: DateTime<Utc>,
) -> Result<PinnedBinaryEntry, GnosisVpnError> {
    let expected = normalize_sha256_hex(req.expected_sha256).ok_or_else(|| {
        GnosisVpnError::new(
            "invalid_sha256",
            "Expected SHA-256 digest must be 64 hexadecimal characters.",
        )
    })?;
    validate_pinned_binary_location(req.role, req.binary_path, allowed_dirs)
        .map_err(|msg| GnosisVpnError::new("gnosis_vpn_unsafe_binary", msg))?;
    is_safe_binary_path(req.binary_path)
        .map_err(|msg| GnosisVpnError::new("gnosis_vpn_unsafe_binary", msg))?;
    let observed = sha256_file_hex(req.binary_path)
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_unreadable_binary", e.to_string()))?
        .to_ascii_lowercase();
    if !constant_time_eq(observed.as_bytes(), expected.as_bytes()) {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_hash_mismatch",
            format!("File SHA-256 ({observed}) does not match expected digest ({expected})."),
        ));
    }

    let entry = PinnedBinaryEntry {
        role: req.role,
        path: req.binary_path.to_string_lossy().into_owned(),
        sha256: observed,
        pinned_at: now.to_rfc3339(),
        release_tag: req.release_tag,
    };

    let journal =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    journal
        .mutate(|j| {
            j.revision = j.revision.saturating_add(1);
            j.pinned_binaries
                .insert(req.role.key().into(), entry.clone());
            push_event(
                j,
                "pin_binary",
                None,
                "pinned",
                format!(
                    "Pinned {} SHA-256 {}",
                    req.role.binary_name(),
                    &entry.sha256[..12]
                ),
                now,
            );
            Ok(())
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))?;

    Ok(entry)
}

pub fn unpin_binary(
    data_dir: &Path,
    role: GnosisVpnBinaryRole,
    now: DateTime<Utc>,
) -> Result<bool, GnosisVpnError> {
    let journal =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    journal
        .mutate(|j| {
            let removed = j.pinned_binaries.remove(role.key()).is_some();
            if removed {
                j.revision = j.revision.saturating_add(1);
                push_event(
                    j,
                    "unpin_binary",
                    None,
                    "unpinned",
                    format!("Removed SHA-256 pin for {}", role.binary_name()),
                    now,
                );
            }
            Ok(removed)
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))
}

fn action_args_digest(
    action: GnosisVpnActionKind,
    destination_id: Option<&str>,
    keep_alive: &str,
    ctl_sha256: &str,
) -> Result<String, GnosisVpnError> {
    let payload = json!({
        "action": action.op_id(),
        "destinationId": destination_id,
        "keepAlive": keep_alive,
        "ctlSha256": ctl_sha256,
    });
    sha256_prefixed_jcs(&payload)
        .map_err(|e| GnosisVpnError::new("jcs_error", format!("Failed hashing action args: {e}")))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnApprovalPrepareRequest {
    pub action: GnosisVpnActionKind,
    #[serde(default)]
    pub destination_id: Option<String>,
    #[serde(default)]
    pub keep_alive: Option<String>,
    pub approving_principal_id: Uuid,
    pub approving_device_id: String,
    #[serde(default)]
    pub ttl_seconds: Option<i64>,
}

pub fn prepare_gnosis_vpn_approval(
    data_dir: &Path,
    posture: GnosisVpnPostureInput,
    req: &GnosisVpnApprovalPrepareRequest,
    search_dirs: &[PathBuf],
    now: DateTime<Utc>,
) -> Result<GnosisVpnApprovalReview, GnosisVpnError> {
    if posture.offline_session_enforced {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_blocked_offline",
            "Offline Session blocks starting or connecting Gnosis VPN.",
        ));
    }
    if posture.profile != SecurityProfile::PrivateCloud {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_profile_blocked",
            "Switch Connections to All modes before starting or connecting Gnosis VPN.",
        ));
    }
    if req.approving_principal_id.is_nil() {
        return Err(GnosisVpnError::new(
            "invalid_approval_principal",
            "Approving principal ID must be a non-nil owner UUID.",
        ));
    }
    let clean_device = req.approving_device_id.trim();
    if clean_device.is_empty() {
        return Err(GnosisVpnError::new(
            "invalid_approval_device",
            "Approving device ID must not be empty.",
        ));
    }
    let clean_dest = match req.action {
        GnosisVpnActionKind::Connect => {
            let raw = req.destination_id.as_deref().ok_or_else(|| {
                GnosisVpnError::new("invalid_destination", "Choose an exit destination first.")
            })?;
            Some(validate_destination_id(raw)?)
        }
        _ => None,
    };
    let clean_keep_alive = validate_keep_alive(req.keep_alive.as_deref())?;
    let journal = load_gnosis_vpn_journal_read_only(data_dir)?;
    let (_, ctl_sha) = verify_ctl_for_execution(&journal.pinned_binaries, search_dirs)
        .map_err(|(c, m)| GnosisVpnError::new(c, m))?;
    let policy = live_policy_snapshot(
        data_dir,
        posture.profile,
        posture.offline_session_enforced,
        now,
    )?;
    let args_digest = action_args_digest(
        req.action,
        clean_dest.as_deref(),
        &clean_keep_alive,
        &ctl_sha,
    )?;
    let dest_label = clean_dest
        .as_deref()
        .map(|d| format!("gnosis-vpn:hopr:{d}"))
        .unwrap_or_else(|| "gnosis-vpn:local-worker".into());
    let ttl = req.ttl_seconds.unwrap_or(300).clamp(60, 900);

    let binding = ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: Uuid::new_v4(),
        operation_kind: req.action.op_id().into(),
        stage: ApprovalStage::Execute,
        destination: dest_label,
        artifact_or_args_sha256: args_digest,
        max_cost_micro_usd: 0,
        currency: "WXHOPR".into(),
        expires_at_rfc3339: (now + Duration::seconds(ttl)).to_rfc3339(),
        policy_epoch: policy.policy_epoch,
        posture_hash: policy.posture_hash,
        challenge_nonce: Uuid::new_v4().to_string(),
        approving_principal_id: req.approving_principal_id,
        approving_device_id: req.approving_device_id.trim().to_string(),
    };
    let binding_sha256 = binding
        .canonical_sha256()
        .map_err(|e| GnosisVpnError::new("jcs_error", e.to_string()))?;

    // Persist pending single-use approval token without bumping `revision` so optimistic-lock
    // callers keep matching the snapshot revision they reviewed.
    let pending_record = GnosisVpnPendingApproval {
        approval_id: binding.approval_id,
        challenge_nonce: binding.challenge_nonce.clone(),
        binding_sha256: binding_sha256.clone(),
        expires_at: binding.expires_at_rfc3339.clone(),
    };
    let store =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    store
        .mutate(|j| {
            prune_expired_approvals(j, now);
            j.pending_approvals.insert(0, pending_record.clone());
            j.pending_approvals
                .truncate(GNOSIS_VPN_MAX_PENDING_APPROVALS);
            Ok(())
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))?;

    let summary = match req.action {
        GnosisVpnActionKind::Connect => format!(
            "Connect this entire machine through HOPR exit '{}' via verified gnosis_vpn-ctl.",
            clean_dest.as_deref().unwrap_or("")
        ),
        GnosisVpnActionKind::StartWorker => {
            format!("Start your per-user Gnosis VPN HOPR worker (idle timeout {clean_keep_alive}).")
        }
        _ => format!("Run Gnosis VPN action {}.", req.action.op_id()),
    };

    Ok(GnosisVpnApprovalReview {
        binding,
        binding_sha256,
        summary,
        privilege_notice: concat!(
            "Traffic for all apps on this machine will route through the HOPR mixnet tunnel. ",
            "Cloak does not elevate privileges or spend Safe funds automatically."
        )
        .into(),
        keep_alive: clean_keep_alive,
    })
}

pub fn execute_gnosis_vpn_action_with_runner(
    data_dir: &Path,
    posture: GnosisVpnPostureInput,
    req: GnosisVpnActionRequest,
    env: GnosisVpnRuntimeEnv<'_>,
    now: DateTime<Utc>,
) -> Result<GnosisVpnActionOutcome, GnosisVpnError> {
    let journal = load_gnosis_vpn_journal_read_only(data_dir)?;
    if let Some(expected_rev) = req.expected_revision
        && expected_rev != journal.revision
    {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_stale_revision",
            format!(
                "Gnosis VPN state changed (expected revision {expected_rev}, live {}). Refresh and retry.",
                journal.revision
            ),
        ));
    }

    let (ctl_path, ctl_sha) = verify_ctl_for_execution(&journal.pinned_binaries, env.search_dirs)
        .map_err(|(c, m)| GnosisVpnError::new(c, m))?;

    let clean_dest = match req.action {
        GnosisVpnActionKind::Connect | GnosisVpnActionKind::QuickProbe => {
            let raw = req.destination_id.as_deref().ok_or_else(|| {
                GnosisVpnError::new("invalid_destination", "Destination ID is required.")
            })?;
            Some(validate_destination_id(raw)?)
        }
        _ => None,
    };
    let clean_keep_alive = validate_keep_alive(req.keep_alive.as_deref())?;

    if !req.action.is_teardown() {
        if posture.offline_session_enforced {
            return Err(GnosisVpnError::new(
                "gnosis_vpn_blocked_offline",
                "Offline Session blocks starting, probing, or connecting Gnosis VPN.",
            ));
        }
        if posture.profile != SecurityProfile::PrivateCloud {
            return Err(GnosisVpnError::new(
                "gnosis_vpn_profile_blocked",
                "Switch Connections to All modes to start or connect Gnosis VPN.",
            ));
        }
    }

    let mut live_policy_for_proposal: Option<PolicySnapshot> = None;
    let mut binding_to_consume: Option<(&ApprovalBindingV3, String)> = None;
    if req.action.requires_approval_binding() {
        let binding = req.approval_binding.as_ref().ok_or_else(|| {
            GnosisVpnError::new(
                "approval_binding_v3_required",
                "Owner ApprovalBindingV3 confirmation is required before starting or connecting Gnosis VPN.",
            )
        })?;
        if binding.approving_principal_id.is_nil() {
            return Err(GnosisVpnError::new(
                "invalid_approval_principal",
                "Approving principal ID must be a non-nil owner UUID.",
            ));
        }
        if binding.approving_device_id.trim().is_empty() {
            return Err(GnosisVpnError::new(
                "invalid_approval_device",
                "Approving device ID must not be empty.",
            ));
        }
        let live_policy = live_policy_snapshot(
            data_dir,
            posture.profile,
            posture.offline_session_enforced,
            now,
        )?;
        let live_digest = action_args_digest(
            req.action,
            clean_dest.as_deref(),
            &clean_keep_alive,
            &ctl_sha,
        )?;
        let expected_dest = clean_dest
            .as_deref()
            .map(|d| format!("gnosis-vpn:hopr:{d}"))
            .unwrap_or_else(|| "gnosis-vpn:local-worker".into());
        let check = ExecutionRevalidationInput {
            live_policy: &live_policy,
            expected_operation_kind: req.action.op_id(),
            expected_stage: ApprovalStage::Execute,
            expected_destination: &expected_dest,
            live_artifact_or_args_sha256: &live_digest,
            actual_cost_micro_usd: 0,
            expected_currency: "WXHOPR",
            now,
        };
        verify_approval_binding_for_execution(binding, &check)
            .map_err(|e| GnosisVpnError::new(e.code(), e.to_string()))?;
        let binding_sha = binding
            .canonical_sha256()
            .map_err(|e| GnosisVpnError::new("jcs_error", e.to_string()))?;
        live_policy_for_proposal = Some(live_policy);
        binding_to_consume = Some((binding, binding_sha));
    }

    if let Some(pid) = req.source_proposal_id.as_deref() {
        validate_source_proposal(
            &journal,
            pid,
            req.action,
            clean_dest.as_deref(),
            live_policy_for_proposal.as_ref().map(|p| p.policy_epoch),
            now,
        )?;
    }

    let journal_store =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    if let Some((binding, binding_sha)) = binding_to_consume {
        let consume_res = journal_store
            .mutate(|j| {
                prune_expired_approvals(j, now);
                if let Some(expected_rev) = req.expected_revision
                    && expected_rev != j.revision
                {
                    return Ok(Err(format!("stale:{}", j.revision)));
                }
                let pos = j.pending_approvals.iter().position(|p| {
                    p.approval_id == binding.approval_id
                        && constant_time_eq(
                            p.challenge_nonce.as_bytes(),
                            binding.challenge_nonce.as_bytes(),
                        )
                        && constant_time_eq(p.binding_sha256.as_bytes(), binding_sha.as_bytes())
                });
                let Some(idx) = pos else {
                    return Ok(Err("missing".into()));
                };
                j.pending_approvals.remove(idx);
                Ok(Ok(()))
            })
            .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))?;
        if let Err(reason) = consume_res {
            if let Some(live_rev) = reason.strip_prefix("stale:") {
                return Err(GnosisVpnError::new(
                    "gnosis_vpn_stale_revision",
                    format!(
                        "Gnosis VPN state changed (live revision {live_rev}). Refresh and retry."
                    ),
                ));
            }
            return Err(GnosisVpnError::new(
                "approval_binding_replayed_or_unknown",
                "Approval token is missing, expired, or already used. Re-confirm to continue.",
            ));
        }
    }

    let output = match req.action {
        GnosisVpnActionKind::StartWorker => env.runner.run_ctl(
            &ctl_path,
            Some(env.socket_path),
            &["start-client", &clean_keep_alive],
        ),
        GnosisVpnActionKind::StopWorker => {
            env.runner
                .run_ctl(&ctl_path, Some(env.socket_path), &["stop-client"])
        }
        GnosisVpnActionKind::Connect => env.runner.run_ctl(
            &ctl_path,
            Some(env.socket_path),
            &["connect", "--", clean_dest.as_deref().unwrap_or("")],
        ),
        GnosisVpnActionKind::Disconnect => {
            env.runner
                .run_ctl(&ctl_path, Some(env.socket_path), &["disconnect"])
        }
        GnosisVpnActionKind::QuickProbe => env.runner.run_ctl(
            &ctl_path,
            Some(env.socket_path),
            &["quickprobe", "--", clean_dest.as_deref().unwrap_or("")],
        ),
    }
    .map_err(|e| GnosisVpnError::new("gnosis_vpn_ctl_exec_error", e))?;

    let message = parse_action_reply(&output, req.action.op_id())
        .map_err(|(c, m)| GnosisVpnError::new(c, m))?;

    let next_revision = journal_store
        .mutate(|j| {
            j.revision = j.revision.saturating_add(1);
            match req.action {
                GnosisVpnActionKind::Connect => {
                    j.cloak_managed_session = true;
                    j.last_connected_destination = clean_dest.clone();
                }
                GnosisVpnActionKind::StartWorker => {
                    j.cloak_managed_session = true;
                }
                GnosisVpnActionKind::Disconnect | GnosisVpnActionKind::StopWorker => {
                    j.cloak_managed_session = false;
                }
                GnosisVpnActionKind::QuickProbe => {}
            }
            if let Some(pid) = req.source_proposal_id.as_deref()
                && let Some(prop) = j.proposals.iter_mut().find(|p| p.proposal_id == pid)
                && prop.status == GnosisVpnProposalStatus::PendingOwnerApproval
            {
                prop.status = GnosisVpnProposalStatus::Approved;
            }
            push_event(
                j,
                req.action.op_id(),
                clean_dest.clone(),
                "ok",
                message.clone(),
                now,
            );
            Ok(j.revision)
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))?;

    let snapshot = inspect_gnosis_vpn_status_with_runner(data_dir, posture, env, now)?;

    Ok(GnosisVpnActionOutcome {
        revision: next_revision,
        message,
        snapshot,
    })
}

/// Unconditionally disconnects an active Gnosis VPN tunnel when Cloak downgrades to
/// `Local only` or activates `Offline Session`.
pub fn teardown_gnosis_vpn_for_posture_with_runner(
    data_dir: &Path,
    reason: &str,
    search_dirs: &[PathBuf],
    socket_path: &Path,
    runner: &dyn GnosisVpnCtlRunner,
    now: DateTime<Utc>,
) -> Result<GnosisVpnTeardownOutcome, GnosisVpnError> {
    let journal = load_gnosis_vpn_journal_read_only(data_dir)?;
    let Ok((ctl_path, _)) = verify_ctl_for_execution(&journal.pinned_binaries, search_dirs) else {
        return Ok(GnosisVpnTeardownOutcome {
            disconnected: false,
            note: "No verified gnosis_vpn-ctl binary pinned; nothing to tear down.".into(),
            revision: journal.revision,
        });
    };

    let daemon = query_daemon_snapshot_with_options(runner, &ctl_path, Some(socket_path), false);
    if daemon.reachability == GnosisVpnReachability::InUseByOtherUser {
        return Ok(GnosisVpnTeardownOutcome {
            disconnected: false,
            note: concat!(
                "Machine-wide Gnosis VPN worker is owned by another OS user; ",
                "Cloak cannot disconnect their session."
            )
            .into(),
            revision: journal.revision,
        });
    }
    let active = matches!(
        daemon.connection.phase,
        GnosisVpnConnectionPhase::Connected
            | GnosisVpnConnectionPhase::Connecting
            | GnosisVpnConnectionPhase::Reconnecting
    );
    let worker_running = !matches!(
        daemon.reachability,
        GnosisVpnReachability::WorkerOffline
            | GnosisVpnReachability::DaemonStopped
            | GnosisVpnReachability::NotInstalled
            | GnosisVpnReachability::UnverifiedBinary
    );
    if !active && !journal.cloak_managed_session && !worker_running {
        return Ok(GnosisVpnTeardownOutcome {
            disconnected: false,
            note: "Gnosis VPN is already disconnected.".into(),
            revision: journal.revision,
        });
    }

    let mut notes = Vec::new();
    let mut disconnect_ok = true;
    if active || journal.cloak_managed_session {
        match runner.run_ctl(&ctl_path, Some(socket_path), &["disconnect"]) {
            Ok(out) => {
                let parsed = parse_action_reply(&out, "disconnect");
                disconnect_ok = teardown_step_ok(&parsed);
                match parsed {
                    Ok(msg) => notes.push(format!("disconnect: {msg}")),
                    Err((_, msg)) => notes.push(format!("disconnect: {msg}")),
                }
            }
            Err(e) => {
                disconnect_ok = false;
                notes.push(format!("disconnect exec error: {e}"));
            }
        }
    }

    let mut stop_ok = true;
    if active || journal.cloak_managed_session || worker_running {
        match runner.run_ctl(&ctl_path, Some(socket_path), &["stop-client"]) {
            Ok(out) => {
                let parsed = parse_action_reply(&out, "stop-client");
                stop_ok = teardown_step_ok(&parsed);
                match parsed {
                    Ok(msg) => notes.push(format!("stop-client: {msg}")),
                    Err((_, msg)) => notes.push(format!("stop-client: {msg}")),
                }
            }
            Err(e) => {
                stop_ok = false;
                notes.push(format!("stop-client exec error: {e}"));
            }
        }
    }

    let fully_stopped = disconnect_ok && stop_ok;
    let detail_joined = notes.join("; ");
    let note = if fully_stopped {
        format!("Stopped Gnosis VPN ({reason}): {detail_joined}")
    } else {
        format!("Gnosis VPN teardown incomplete ({reason}): {detail_joined}")
    };

    let store =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    let revision = store
        .mutate(|j| {
            j.revision = j.revision.saturating_add(1);
            if fully_stopped {
                j.cloak_managed_session = false;
            }
            push_event(
                j,
                "posture_teardown",
                None,
                if fully_stopped {
                    "disconnected"
                } else {
                    "failed"
                },
                note.clone(),
                now,
            );
            Ok(j.revision)
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))?;

    if !fully_stopped {
        return Err(GnosisVpnError::new("gnosis_vpn_teardown_failed", note));
    }

    Ok(GnosisVpnTeardownOutcome {
        disconnected: true,
        note,
        revision,
    })
}

#[derive(Debug, Clone)]
pub struct GnosisVpnProposalCreateRequest<'a> {
    pub action: GnosisVpnActionKind,
    pub destination_id: Option<String>,
    pub proposed_by: &'a str,
    pub rationale: &'a str,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub ttl_seconds: i64,
}

pub fn create_agent_proposal(
    data_dir: &Path,
    req: GnosisVpnProposalCreateRequest<'_>,
    now: DateTime<Utc>,
) -> Result<GnosisVpnProposal, GnosisVpnError> {
    let GnosisVpnProposalCreateRequest {
        action,
        destination_id,
        proposed_by,
        rationale,
        profile,
        offline_session_enforced,
        ttl_seconds,
    } = req;
    let clean_dest = match action {
        GnosisVpnActionKind::Connect => {
            let raw = destination_id.as_deref().ok_or_else(|| {
                GnosisVpnError::new(
                    "invalid_destination",
                    "Connecting requires a target HOPR exit destination ID.",
                )
            })?;
            Some(validate_destination_id(raw)?)
        }
        GnosisVpnActionKind::Disconnect => None,
        _ => {
            return Err(GnosisVpnError::new(
                "unsupported_proposal_action",
                "Agents may only propose connecting/switching destination or disconnecting.",
            ));
        }
    };

    let clean_rationale = rationale.trim();
    if clean_rationale.is_empty() || clean_rationale.len() > 280 {
        return Err(GnosisVpnError::new(
            "invalid_rationale",
            "Rationale must be between 1 and 280 characters.",
        ));
    }
    let live_policy = live_policy_snapshot(data_dir, profile, offline_session_enforced, now)?;
    let policy_epoch = live_policy.policy_epoch;
    let posture_hash = compute_posture_hash(profile, offline_session_enforced, policy_epoch);
    let digests = mint_two_step_jcs_digests(
        "gnosis_vpn",
        action.op_id(),
        policy_epoch,
        &posture_hash,
        &json!({
            "destinationId": clean_dest,
            "rationale": clean_rationale,
        }),
        &json!({
            "destinationId": clean_dest,
            "maxCostMicroUsd": 0,
        }),
    )
    .map_err(|e| GnosisVpnError::new("jcs_error", e.to_string()))?;

    let ttl = ttl_seconds.clamp(60, 3600);
    let prop = GnosisVpnProposal {
        proposal_id: format!("gvpn-{}", Uuid::new_v4().simple()),
        action,
        destination_id: clean_dest,
        proposed_by: proposed_by.trim().to_string(),
        rationale: clean_rationale.to_string(),
        status: GnosisVpnProposalStatus::PendingOwnerApproval,
        policy_epoch,
        posture_hash,
        step_a_digest: digests.step_a_digest,
        step_b_digest: digests.step_b_digest,
        created_at: now.to_rfc3339(),
        expires_at: (now + Duration::seconds(ttl)).to_rfc3339(),
    };

    let store =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    store
        .mutate(|j| {
            j.revision = j.revision.saturating_add(1);
            j.proposals.insert(0, prop.clone());
            j.proposals.truncate(GNOSIS_VPN_MAX_PROPOSALS);
            Ok(())
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_journal_error", e.to_string()))?;

    Ok(prop)
}

pub fn update_gnosis_vpn_proposal_status(
    data_dir: &Path,
    proposal_id: &str,
    status: GnosisVpnProposalStatus,
    now: DateTime<Utc>,
) -> Result<GnosisVpnProposal, GnosisVpnError> {
    let store =
        OwnerOnlyJournal::<GnosisVpnJournal>::new(default_gnosis_vpn_journal_path(data_dir));
    store
        .mutate(|j| {
            let Some(found) = j
                .proposals
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id)
            else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("Unknown Gnosis VPN proposal: {proposal_id}"),
                ));
            };
            found.status = status;
            let cloned = found.clone();
            j.revision = j.revision.saturating_add(1);
            push_event(
                j,
                "resolve_proposal",
                cloned.destination_id.clone(),
                format!("{status:?}"),
                format!("Proposal {} marked {:?}", cloned.proposal_id, status),
                now,
            );
            Ok(cloned)
        })
        .map_err(|e| GnosisVpnError::new("gnosis_vpn_proposal_error", e.to_string()))
}

pub fn collect_gnosis_vpn_pending_proposals(
    data_dir: &Path,
    private_cloud_blocked: bool,
    policy_epoch: u64,
    now: DateTime<Utc>,
) -> Vec<PendingProposalItem> {
    let Ok(journal) = load_gnosis_vpn_journal_read_only(data_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for prop in journal.proposals.into_iter().filter(|p| {
        matches!(
            p.status,
            GnosisVpnProposalStatus::PendingOwnerApproval | GnosisVpnProposalStatus::Stale
        )
    }) {
        let expired = DateTime::parse_from_rfc3339(&prop.expires_at)
            .map(|dt| dt.with_timezone(&Utc) <= now)
            .unwrap_or(true);
        let epoch_drifted =
            prop.policy_epoch == 0 || (policy_epoch > 0 && prop.policy_epoch != policy_epoch);
        let stale_reason = if expired {
            Some("Gnosis VPN proposal expired — ask the agent to prepare a new one.".into())
        } else if prop.action == GnosisVpnActionKind::Connect && private_cloud_blocked {
            Some("Connecting Gnosis VPN requires All modes with Offline Session off.".into())
        } else if prop.status == GnosisVpnProposalStatus::Stale || epoch_drifted {
            Some("Security posture changed since preparation — review again before running.".into())
        } else {
            None
        };
        let status = if stale_reason.is_some() {
            PendingProposalStatus::Stale
        } else {
            PendingProposalStatus::Pending
        };
        let title = match (&prop.action, prop.destination_id.as_deref()) {
            (GnosisVpnActionKind::Connect, Some(dest)) => {
                format!("Connect Gnosis VPN to {dest}")
            }
            (GnosisVpnActionKind::Disconnect, _) => "Disconnect Gnosis VPN tunnel".into(),
            _ => "Gnosis VPN action".into(),
        };
        out.push(PendingProposalItem {
            id: prop.proposal_id,
            domain_id: "gnosis_vpn".into(),
            domain_title: "Gnosis VPN (HOPR)".into(),
            sphere: "privateFunds".into(),
            tab_id: "gnosisVpn".into(),
            target_id: prop.destination_id,
            title,
            exact_effect: prop.rationale,
            proposed_by: prop.proposed_by,
            status,
            created_at: prop.created_at,
            cost_micro_usd: None,
            stale_reason,
        });
    }
    out
}

fn teardown_step_ok(res: &Result<String, (&'static str, String)>) -> bool {
    res.is_ok() || matches!(res, Err(("gnosis_vpn_worker_offline", _)))
}

fn prune_expired_approvals(journal: &mut GnosisVpnJournal, now: DateTime<Utc>) {
    journal.pending_approvals.retain(|p| {
        DateTime::parse_from_rfc3339(&p.expires_at)
            .map(|dt| dt.with_timezone(&Utc) > now)
            .unwrap_or(false)
    });
}

fn validate_source_proposal(
    journal: &GnosisVpnJournal,
    proposal_id: &str,
    action: GnosisVpnActionKind,
    destination_id: Option<&str>,
    live_policy_epoch: Option<u64>,
    now: DateTime<Utc>,
) -> Result<(), GnosisVpnError> {
    let prop = journal
        .proposals
        .iter()
        .find(|p| p.proposal_id == proposal_id)
        .ok_or_else(|| {
            GnosisVpnError::new(
                "gnosis_vpn_proposal_not_found",
                format!("Unknown Gnosis VPN proposal: {proposal_id}"),
            )
        })?;
    if prop.status != GnosisVpnProposalStatus::PendingOwnerApproval {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_proposal_not_pending",
            "Gnosis VPN proposal is no longer pending owner approval.",
        ));
    }
    let expired = DateTime::parse_from_rfc3339(&prop.expires_at)
        .map(|dt| dt.with_timezone(&Utc) <= now)
        .unwrap_or(true);
    if expired {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_proposal_expired",
            "Gnosis VPN proposal has expired; ask the agent for a fresh proposal.",
        ));
    }
    if prop.action != action || prop.destination_id.as_deref() != destination_id {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_proposal_mismatch",
            "Requested action does not match the referenced Gnosis VPN proposal.",
        ));
    }
    if prop.policy_epoch == 0
        || live_policy_epoch.is_some_and(|live| live > 0 && prop.policy_epoch != live)
    {
        return Err(GnosisVpnError::new(
            "gnosis_vpn_proposal_stale",
            "Security posture changed since this proposal was created.",
        ));
    }
    Ok(())
}

fn push_event(
    journal: &mut GnosisVpnJournal,
    action: &str,
    destination_id: Option<String>,
    outcome: impl Into<String>,
    detail: impl Into<String>,
    now: DateTime<Utc>,
) {
    journal.events.insert(
        0,
        GnosisVpnAuditEvent {
            event_id: format!("ev-{}", Uuid::new_v4().simple()),
            revision: journal.revision,
            action: action.to_string(),
            destination_id,
            outcome: outcome.into(),
            detail: detail.into(),
            recorded_at: now.to_rfc3339(),
        },
    );
    journal.events.truncate(GNOSIS_VPN_MAX_EVENTS);
}
