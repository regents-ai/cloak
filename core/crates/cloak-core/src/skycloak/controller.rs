//! Phase 2 — Rust-Native NOCA-Style Computer Controller over MIT-only `cua-driver`:
//! - HMAC-authenticated principal- and instance-bound IDs (`PrincipalIdAuthority`)
//! - Bounded visual + semantic store separating `Readable` vs single-use `Actionable` targets
//! - `StrictReconciler` checking HMAC, monotonic deadline, identity, epoch, bounds/occlusion,
//!   and Cloak protected-surface exclusion right before input
//! - `HeldInputLedger` reserving presses before submission and unwinding `Buttons -> Keys -> Modifiers`
//! - Keyed RFC 8785 JCS `IdempotencyService` (`Own | Join | Replay | Conflict`) + `BasicSuccessorService`
//! - Supervised semantic subprocess (`cua-driver --bounded --no-network`) with strict no-fallback rule.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::jcs::sha256_prefixed_jcs;
use crate::sidecar_integrity::{locate_installed_sidecar, verify_sidecar_before_spawn};
use crate::state::constant_time_eq;
use crate::storage::{ProcessJobObject, spawn_managed_child};

use super::{SkycloakError, SkycloakMode};

type HmacSha256 = Hmac<Sha256>;

const MAX_OBSERVATIONS_PER_PRINCIPAL: usize = 32;
const MAX_IDEMPOTENCY_RECORDS: usize = 256;
const BOUNDS_DRIFT_TOLERANCE_PX: i32 = 4;

/// Cloak-protected surface identifiers where automated desktop input is always forbidden.
const PROTECTED_SURFACE_MARKERS: &[&str] = &[
    "cloak:wallet-review",
    "cloak:zkid-proof",
    "cloak:owner-presence",
    "cloak:secrets-broker",
    "cloak:unlock-sheet",
    "cloak:private-funds",
    "com.apple.securityagent",
    "credentialuibroker",
    "polkit-gnome-authentication-agent",
];

/// Instance-scoped HMAC-SHA256 authority issuing unforgeable principal-bound IDs.
pub struct PrincipalIdAuthority {
    instance_id: String,
    epoch: u64,
    key: [u8; 32],
}

impl Drop for PrincipalIdAuthority {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl Default for PrincipalIdAuthority {
    fn default() -> Self {
        Self::new()
    }
}

impl PrincipalIdAuthority {
    pub fn new() -> Self {
        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        Self {
            instance_id: format!("sky_{}", &Uuid::new_v4().simple().to_string()[..12]),
            epoch: 1,
            key,
        }
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Rotates the HMAC key and increments epoch, immediately invalidating all prior IDs.
    pub fn rotate_epoch(&mut self) -> u64 {
        self.key.zeroize();
        rand::rngs::OsRng.fill_bytes(&mut self.key);
        self.epoch = self.epoch.saturating_add(1);
        self.epoch
    }

    pub fn issue_id(
        &self,
        principal_id: &str,
        kind: &str,
        raw_id: &str,
        generation: u64,
    ) -> String {
        let mac = self.compute_mac(principal_id, kind, raw_id, generation);
        format!("{kind}.{}.g{generation}.{raw_id}.{mac}", self.epoch)
    }

    pub fn verify_id(
        &self,
        token: &str,
        principal_id: &str,
        expected_kind: &str,
    ) -> Option<(u64, String)> {
        let parts: Vec<&str> = token.splitn(5, '.').collect();
        if parts.len() != 5 || parts[0] != expected_kind {
            return None;
        }
        let epoch: u64 = parts[1].parse().ok()?;
        if epoch != self.epoch {
            return None;
        }
        let generation: u64 = parts[2].strip_prefix('g')?.parse().ok()?;
        let raw_id = parts[3];
        let provided_mac = parts[4];
        let expected_mac = self.compute_mac(principal_id, expected_kind, raw_id, generation);
        if constant_time_eq(provided_mac.as_bytes(), expected_mac.as_bytes()) {
            Some((generation, raw_id.to_owned()))
        } else {
            None
        }
    }

    fn compute_mac(&self, principal_id: &str, kind: &str, raw_id: &str, generation: u64) -> String {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("32-byte HMAC key");
        mac.update(self.instance_id.as_bytes());
        mac.update(b"|");
        mac.update(self.epoch.to_string().as_bytes());
        mac.update(b"|");
        mac.update(principal_id.as_bytes());
        mac.update(b"|");
        mac.update(kind.as_bytes());
        mac.update(b"|");
        mac.update(generation.to_string().as_bytes());
        mac.update(b"|");
        mac.update(raw_id.as_bytes());
        let tag = mac.finalize().into_bytes();
        hex::encode(&tag[..12])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl WindowBounds {
    pub fn within_tolerance(self, other: Self, px: i32) -> bool {
        (self.x - other.x).abs() <= px
            && (self.y - other.y).abs() <= px
            && self.width.abs_diff(other.width) <= px as u32
            && self.height.abs_diff(other.height) <= px as u32
    }
}

/// One generation-bound semantic accessibility element owned by the supervised child process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticElement {
    pub handle_id: String,
    pub role: String,
    pub label: String,
    pub bounds: WindowBounds,
    pub supports_semantic_press: bool,
    pub supports_semantic_value: bool,
}

/// Retained read-only visual + semantic observation. Reading NEVER implies `Actionable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadableObservation {
    pub state_id: String,
    pub root_id: String,
    pub principal_id: String,
    pub resource_key: String,
    pub app_id: String,
    pub target_pid: u32,
    pub generation: u64,
    pub resource_epoch: u64,
    pub bounds: WindowBounds,
    pub occlusion_clear: bool,
    pub protected_surface: bool,
    pub captured_mono_ms: u64,
    pub deadline_mono_ms: u64,
    pub semantic_elements: Vec<SemanticElement>,
}

/// Live window/root probe evaluated by `StrictReconciler` right before any OS action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveTargetProbe {
    pub resource_key: String,
    pub app_id: String,
    pub target_pid: u32,
    pub resource_epoch: u64,
    pub bounds: WindowBounds,
    pub occlusion_clear: bool,
    pub now_mono_ms: u64,
    pub semantic_generation: u64,
}

/// Single-use, reconciliation-verified authorization to execute one bounded action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionableTarget {
    pub state_id: String,
    pub root_id: String,
    pub resource_key: String,
    pub resource_epoch: u64,
    pub generation: u64,
    pub verified_bounds: WindowBounds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum ReconcileRejection {
    #[error("observation ID is missing, forged, or expired after epoch rotation")]
    InvalidPrincipalId,
    #[error("observation '{0}' was evicted or not found in bounded store")]
    ObservationNotFound(String),
    #[error("observation deadline expired ({now_ms}ms > {deadline_ms}ms)")]
    DeadlineExpired { now_ms: u64, deadline_ms: u64 },
    #[error("target root changed (expected '{expected}', live '{live}')")]
    RootIdentityChanged { expected: String, live: String },
    #[error("target epoch drifted (expected {expected}, live {live})")]
    ResourceEpochDrifted { expected: u64, live: u64 },
    #[error("target window moved or resized beyond tolerance")]
    BoundsDrifted,
    #[error("target window is occluded by a modal, prompt, or covering window")]
    TargetOccluded,
    #[error("automated input is blocked on protected surface '{0}'")]
    ProtectedSurfaceBlocked(String),
    #[error("semantic handle '{0}' does not match live accessibility generation")]
    SemanticHandleStale(String),
}

/// Capacity-bounded visual + semantic observation store with atomic per-principal eviction.
#[derive(Default)]
pub struct BoundedStateStore {
    by_principal: BTreeMap<String, VecDeque<ReadableObservation>>,
}

impl BoundedStateStore {
    pub fn store(&mut self, obs: ReadableObservation) {
        let queue = self
            .by_principal
            .entry(obs.principal_id.clone())
            .or_default();
        if queue.len() >= MAX_OBSERVATIONS_PER_PRINCIPAL {
            queue.pop_front();
        }
        queue.push_back(obs);
    }

    /// Side-effect-free lookup returning a `ReadableObservation` (never implies `Actionable`).
    pub fn read(&self, principal_id: &str, state_id: &str) -> Option<&ReadableObservation> {
        self.by_principal
            .get(principal_id)?
            .iter()
            .rev()
            .find(|obs| obs.state_id == state_id)
    }

    pub fn latest(&self, principal_id: &str) -> Option<&ReadableObservation> {
        self.by_principal.get(principal_id)?.back()
    }

    pub fn clear_all(&mut self) {
        self.by_principal.clear();
    }

    pub fn total_count(&self) -> usize {
        self.by_principal.values().map(VecDeque::len).sum()
    }
}

pub fn is_protected_surface(app_id: &str, resource_key: &str) -> bool {
    let app_l = app_id.to_ascii_lowercase();
    let key_l = resource_key.to_ascii_lowercase();
    PROTECTED_SURFACE_MARKERS
        .iter()
        .any(|m| app_l.contains(m) || key_l.contains(m))
}

/// Validates every safety invariant immediately before promoting `Readable` -> `Actionable`.
pub struct StrictReconciler;

impl StrictReconciler {
    pub fn reconcile_for_action(
        authority: &PrincipalIdAuthority,
        store: &BoundedStateStore,
        principal_id: &str,
        state_id: &str,
        semantic_handle_id: Option<&str>,
        live: &LiveTargetProbe,
    ) -> Result<ActionableTarget, ReconcileRejection> {
        let Some((state_gen, _)) = authority.verify_id(state_id, principal_id, "obs") else {
            return Err(ReconcileRejection::InvalidPrincipalId);
        };
        let obs = store
            .read(principal_id, state_id)
            .ok_or_else(|| ReconcileRejection::ObservationNotFound(state_id.to_owned()))?;
        if authority
            .verify_id(&obs.root_id, principal_id, "root")
            .is_none()
            || obs.generation != state_gen
        {
            return Err(ReconcileRejection::InvalidPrincipalId);
        }
        if obs.protected_surface || is_protected_surface(&live.app_id, &live.resource_key) {
            return Err(ReconcileRejection::ProtectedSurfaceBlocked(
                live.app_id.clone(),
            ));
        }
        if live.now_mono_ms > obs.deadline_mono_ms {
            return Err(ReconcileRejection::DeadlineExpired {
                now_ms: live.now_mono_ms,
                deadline_ms: obs.deadline_mono_ms,
            });
        }
        if obs.resource_key != live.resource_key
            || obs.app_id != live.app_id
            || obs.target_pid != live.target_pid
        {
            return Err(ReconcileRejection::RootIdentityChanged {
                expected: format!("{}:{}", obs.app_id, obs.target_pid),
                live: format!("{}:{}", live.app_id, live.target_pid),
            });
        }
        if obs.resource_epoch != live.resource_epoch {
            return Err(ReconcileRejection::ResourceEpochDrifted {
                expected: obs.resource_epoch,
                live: live.resource_epoch,
            });
        }
        if !obs
            .bounds
            .within_tolerance(live.bounds, BOUNDS_DRIFT_TOLERANCE_PX)
        {
            return Err(ReconcileRejection::BoundsDrifted);
        }
        if !obs.occlusion_clear || !live.occlusion_clear {
            return Err(ReconcileRejection::TargetOccluded);
        }
        if let Some(hid) = semantic_handle_id {
            let Some((h_gen, _)) = authority.verify_id(hid, principal_id, "sem") else {
                return Err(ReconcileRejection::SemanticHandleStale(hid.to_owned()));
            };
            let known = obs.semantic_elements.iter().any(|e| e.handle_id == hid);
            if !known || h_gen != live.semantic_generation {
                return Err(ReconcileRejection::SemanticHandleStale(hid.to_owned()));
            }
        }
        Ok(ActionableTarget {
            state_id: obs.state_id.clone(),
            root_id: obs.root_id.clone(),
            resource_key: obs.resource_key.clone(),
            resource_epoch: obs.resource_epoch,
            generation: obs.generation,
            verified_bounds: live.bounds,
        })
    }
}

/// Physical input class defining deterministic reverse unwind priority (`Button -> Key -> Modifier`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputClass {
    Button = 0,
    Key = 1,
    Modifier = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputPressState {
    Reserved,
    Confirmed,
    NotSubmitted,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldInputEntry {
    pub token_id: String,
    pub class: InputClass,
    pub code: String,
    pub seq: u64,
    pub state: InputPressState,
    pub release_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputReleaseStep {
    pub token_id: String,
    pub class: InputClass,
    pub code: String,
}

/// Reserves mouse/key/modifier holds BEFORE injection and unwinds `Buttons -> Keys -> Modifiers`.
#[derive(Debug, Default, Clone)]
pub struct HeldInputLedger {
    next_seq: u64,
    entries: Vec<HeldInputEntry>,
}

impl HeldInputLedger {
    pub fn has_unresolved_releases(&self) -> bool {
        self.entries
            .iter()
            .any(|e| e.release_pending || e.state == InputPressState::Uncertain)
    }

    pub fn active_entries(&self) -> &[HeldInputEntry] {
        &self.entries
    }

    pub fn reserve(
        &mut self,
        class: InputClass,
        code: impl Into<String>,
    ) -> Result<String, SkycloakError> {
        if self.has_unresolved_releases() {
            return Err(SkycloakError::UnresolvedHeldInputs);
        }
        self.next_seq = self.next_seq.saturating_add(1);
        let token_id = format!("hold_{:06}", self.next_seq);
        self.entries.push(HeldInputEntry {
            token_id: token_id.clone(),
            class,
            code: code.into(),
            seq: self.next_seq,
            state: InputPressState::Reserved,
            release_pending: false,
        });
        Ok(token_id)
    }

    pub fn mark_confirmed(&mut self, token_id: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.token_id == token_id) {
            e.state = InputPressState::Confirmed;
        }
    }

    pub fn mark_not_submitted(&mut self, token_id: &str) {
        self.entries.retain(|e| e.token_id != token_id);
    }

    pub fn mark_uncertain(&mut self, token_id: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.token_id == token_id) {
            e.state = InputPressState::Uncertain;
            e.release_pending = true;
        }
    }

    /// Emits deterministic reverse-order unwind steps: `Buttons -> Keys -> Modifiers` (LIFO each).
    pub fn build_unwind_plan(&mut self) -> Vec<InputReleaseStep> {
        for e in &mut self.entries {
            if e.state != InputPressState::NotSubmitted {
                e.release_pending = true;
            }
        }
        let mut sorted: Vec<&HeldInputEntry> = self
            .entries
            .iter()
            .filter(|e| e.state != InputPressState::NotSubmitted)
            .collect();
        sorted.sort_by(|a, b| a.class.cmp(&b.class).then_with(|| b.seq.cmp(&a.seq)));
        sorted
            .into_iter()
            .map(|e| InputReleaseStep {
                token_id: e.token_id.clone(),
                class: e.class,
                code: e.code.clone(),
            })
            .collect()
    }

    pub fn mark_released(&mut self, token_id: &str, confirmed: bool) {
        if confirmed {
            self.entries.retain(|e| e.token_id != token_id);
        } else if let Some(e) = self.entries.iter_mut().find(|e| e.token_id == token_id) {
            e.state = InputPressState::Uncertain;
            e.release_pending = true;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdempotencyRecordState {
    InFlight { owner_epoch: u64 },
    Completed { receipt: ControllerActionReceipt },
    Uncertain { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyOutcome {
    Own,
    Join,
    Replay(ControllerActionReceipt),
    Conflict,
    Uncertain(String),
}

#[derive(Debug, Clone)]
struct IdempotencyEntry {
    canonical_jcs_sha256: String,
    state: IdempotencyRecordState,
}

/// Canonical RFC 8785 JCS keyed idempotency ledger (`Own | Join | Replay | Conflict`).
#[derive(Debug, Default)]
pub struct IdempotencyService {
    order: VecDeque<(String, String)>,
    records: BTreeMap<(String, String), IdempotencyEntry>,
}

impl IdempotencyService {
    pub fn claim<T: Serialize>(
        &mut self,
        principal_id: &str,
        idempotency_key: &str,
        owner_epoch: u64,
        request_body: &T,
    ) -> Result<IdempotencyOutcome, SkycloakError> {
        let digest = sha256_prefixed_jcs(request_body)
            .map_err(|e| SkycloakError::Driver(format!("canonical request digest: {e}")))?;
        let map_key = (principal_id.to_owned(), idempotency_key.to_owned());
        if let Some(existing) = self.records.get(&map_key) {
            if existing.canonical_jcs_sha256 != digest {
                return Ok(IdempotencyOutcome::Conflict);
            }
            return Ok(match &existing.state {
                IdempotencyRecordState::InFlight { .. } => IdempotencyOutcome::Join,
                IdempotencyRecordState::Completed { receipt } => {
                    IdempotencyOutcome::Replay(receipt.clone())
                }
                IdempotencyRecordState::Uncertain { reason } => {
                    IdempotencyOutcome::Uncertain(reason.clone())
                }
            });
        }
        if self.order.len() >= MAX_IDEMPOTENCY_RECORDS
            && let Some(evicted) = self.order.pop_front()
        {
            self.records.remove(&evicted);
        }
        self.order.push_back(map_key.clone());
        self.records.insert(
            map_key,
            IdempotencyEntry {
                canonical_jcs_sha256: digest,
                state: IdempotencyRecordState::InFlight { owner_epoch },
            },
        );
        Ok(IdempotencyOutcome::Own)
    }

    pub fn complete(
        &mut self,
        principal_id: &str,
        idempotency_key: &str,
        receipt: ControllerActionReceipt,
    ) {
        let map_key = (principal_id.to_owned(), idempotency_key.to_owned());
        if let Some(entry) = self.records.get_mut(&map_key) {
            entry.state = IdempotencyRecordState::Completed { receipt };
        }
    }

    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    pub fn uncertain_count(&self) -> usize {
        self.records
            .values()
            .filter(|e| matches!(e.state, IdempotencyRecordState::Uncertain { .. }))
            .count()
    }
}

/// Transitions any in-flight action owned by a lost worker/epoch to bounded `Uncertain` instead
/// of allowing silent duplicate re-execution.
pub struct BasicSuccessorService;

impl BasicSuccessorService {
    pub fn mark_owner_lost(
        idempotency: &mut IdempotencyService,
        lost_owner_epoch: u64,
        reason: &str,
    ) -> usize {
        let mut transitioned = 0usize;
        for entry in idempotency.records.values_mut() {
            if matches!(
                entry.state,
                IdempotencyRecordState::InFlight { owner_epoch } if owner_epoch <= lost_owner_epoch
            ) {
                entry.state = IdempotencyRecordState::Uncertain {
                    reason: reason.to_owned(),
                };
                transitioned += 1;
            }
        }
        transitioned
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SemanticActionKind {
    Press { handle_id: String },
    Focus { handle_id: String },
    SetValue { handle_id: String, value: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PhysicalActionKind {
    GuideHighlight { x: i32, y: i32, label: String },
    Click { button: String, x: i32, y: i32 },
    TypeText { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ControllerActionRequest {
    Semantic(SemanticActionKind),
    Physical(PhysicalActionKind),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControllerActionReceipt {
    pub action_id: String,
    pub state_id: String,
    pub root_id: String,
    pub summary: String,
    pub replayed: bool,
    pub executed_at: DateTime<Utc>,
}

/// Active owner-granted lease authorizing bounded actions on one target app/window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetLease {
    pub lease_id: String,
    pub app_id: String,
    pub resource_key: String,
    pub policy_epoch: u64,
    pub approval_digest: String,
    pub granted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Low-level OS/overlay driver boundary (MIT `cua-driver` or deterministic local backend).
pub trait SkycloakDriverBackend: Send + Sync {
    fn backend_name(&self) -> &str;
    fn highlight_guide(&self, x: i32, y: i32, label: &str) -> Result<String, SkycloakError>;
    fn execute_semantic(
        &self,
        target: &ActionableTarget,
        action: &SemanticActionKind,
    ) -> Result<String, SkycloakError>;
    fn execute_physical(
        &self,
        target: &ActionableTarget,
        action: &PhysicalActionKind,
    ) -> Result<String, SkycloakError>;
    fn release_input(&self, step: &InputReleaseStep) -> Result<(), SkycloakError>;
    fn clear_overlays(&self);
}

/// Pure-Rust cross-platform local driver used for Guide overlays and deterministic `Lite` runs.
#[derive(Debug, Default)]
pub struct BoundedLocalDriverBackend;

impl SkycloakDriverBackend for BoundedLocalDriverBackend {
    fn backend_name(&self) -> &str {
        "rust-bounded-local-driver"
    }

    fn highlight_guide(&self, x: i32, y: i32, label: &str) -> Result<String, SkycloakError> {
        Ok(format!("Guide highlight at ({x}, {y}): {label}"))
    }

    fn execute_semantic(
        &self,
        target: &ActionableTarget,
        action: &SemanticActionKind,
    ) -> Result<String, SkycloakError> {
        match action {
            SemanticActionKind::Press { handle_id } => {
                if handle_id.contains("unsupported") {
                    return Err(SkycloakError::SemanticFallbackForbidden(
                        "AX/UIA/AT-SPI press pattern unavailable on target".into(),
                    ));
                }
                Ok(format!(
                    "Semantic press on {handle_id} ({})",
                    target.resource_key
                ))
            }
            SemanticActionKind::Focus { handle_id } => Ok(format!(
                "Semantic focus on {handle_id} ({})",
                target.resource_key
            )),
            SemanticActionKind::SetValue { handle_id, value } => Ok(format!(
                "Semantic value updated on {handle_id} ({} chars)",
                value.chars().count()
            )),
        }
    }

    fn execute_physical(
        &self,
        target: &ActionableTarget,
        action: &PhysicalActionKind,
    ) -> Result<String, SkycloakError> {
        match action {
            PhysicalActionKind::GuideHighlight { x, y, label } => {
                self.highlight_guide(*x, *y, label)
            }
            PhysicalActionKind::Click { button, x, y } => Ok(format!(
                "Bounded {button} click at ({x}, {y}) on {}",
                target.resource_key
            )),
            PhysicalActionKind::TypeText { text } => Ok(format!(
                "Bounded text input ({} chars) on {}",
                text.chars().count(),
                target.resource_key
            )),
        }
    }

    fn release_input(&self, _step: &InputReleaseStep) -> Result<(), SkycloakError> {
        Ok(())
    }

    fn clear_overlays(&self) {}
}

/// Probe result for the optional local MIT `cua-driver` sidecar binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuaDriverProbe {
    pub installed: bool,
    pub binary_path: Option<String>,
    pub verified: bool,
    pub status_summary: String,
    pub accessibility_backend: String,
}

/// Probes strictly local MIT `cua-driver` sidecar availability (zero network, zero `cua.ai`).
pub fn probe_mit_cua_driver() -> CuaDriverProbe {
    let names: &[&str] = if cfg!(windows) {
        &["cua-driver.exe"]
    } else {
        &["cua-driver"]
    };
    let accessibility_backend = if cfg!(target_os = "macos") {
        "macOS Accessibility (AX) + Cursor Overlay".to_owned()
    } else if cfg!(windows) {
        "Windows UI Automation (UIA) + Cursor Overlay".to_owned()
    } else {
        "Linux AT-SPI + Cursor Overlay".to_owned()
    };
    let located = locate_installed_sidecar(
        "CLOAK_CUA_DRIVER_BIN",
        names,
        &["../Helpers", "Helpers", "binaries", "skycloak", ""],
        &["binaries", "helpers", "skycloak", ""],
        &["target/release", "target/debug"],
        false,
    );
    match located {
        Some(path) => match verify_sidecar_before_spawn(&path) {
            Ok(()) => CuaDriverProbe {
                installed: true,
                binary_path: Some(path.display().to_string()),
                verified: true,
                status_summary: "MIT cua-driver verified locally (bounded, zero-network ready)."
                    .into(),
                accessibility_backend,
            },
            Err(err) => CuaDriverProbe {
                installed: true,
                binary_path: Some(path.display().to_string()),
                verified: false,
                status_summary: format!("MIT cua-driver blocked by integrity check: {err}"),
                accessibility_backend,
            },
        },
        None => CuaDriverProbe {
            installed: false,
            binary_path: None,
            verified: false,
            status_summary:
                "Built-in Rust controller active; optional MIT cua-driver sidecar not installed."
                    .into(),
            accessibility_backend,
        },
    }
}

/// Supervises the isolated OS semantic accessibility subprocess (`cua-driver --bounded --no-network`).
pub struct SemanticSubprocessSupervisor {
    generation: u64,
    child: Option<Child>,
    job_guard: Option<ProcessJobObject>,
    binary_path: Option<PathBuf>,
}

impl Default for SemanticSubprocessSupervisor {
    fn default() -> Self {
        Self {
            generation: 1,
            child: None,
            job_guard: None,
            binary_path: None,
        }
    }
}

impl Drop for SemanticSubprocessSupervisor {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl SemanticSubprocessSupervisor {
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_running(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        matches!(child.try_wait(), Ok(None))
    }

    pub fn binary_path(&self) -> Option<&Path> {
        self.binary_path.as_deref()
    }

    /// Launches a verified local MIT `cua-driver` subprocess in zero-network bounded mode
    /// using Cloak's persistent child spawner and cross-OS job-object / process-group guard.
    pub fn start_verified_sidecar(&mut self, binary: &Path) -> Result<u64, SkycloakError> {
        self.terminate();
        verify_sidecar_before_spawn(binary).map_err(|e| {
            SkycloakError::Driver(format!("sidecar verification refused launch: {e}"))
        })?;
        let mut cmd = Command::new(binary);
        cmd.args(["--bounded", "--no-network", "--semantic-stdio"])
            .env_clear()
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        if let Some(sr) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", sr);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt as _;
            // SAFETY: async-signal-safe `prctl` disables core dumps / memory inspection before `exec`.
            unsafe {
                cmd.pre_exec(|| {
                    let _ = libc::prctl(libc::PR_SET_DUMPABLE, 0);
                    Ok(())
                });
            }
        }
        let child = spawn_managed_child(cmd).map_err(|e| {
            SkycloakError::Driver(format!("failed launching semantic subprocess: {e}"))
        })?;
        let job_guard = ProcessJobObject::attach_pid(child.id()).ok();
        self.generation = self.generation.saturating_add(1);
        self.child = Some(child);
        self.job_guard = job_guard;
        self.binary_path = Some(binary.to_path_buf());
        Ok(self.generation)
    }

    /// Immediately terminates any running semantic child process and advances generation so every
    /// issued `SemanticHandleId` becomes stale.
    pub fn terminate(&mut self) -> u64 {
        if let Some(job) = self.job_guard.take() {
            job.terminate_all();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.generation = self.generation.saturating_add(1);
        self.generation
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyStopReport {
    pub reason: String,
    pub new_authority_epoch: u64,
    pub new_semantic_generation: u64,
    pub released_inputs: Vec<InputReleaseStep>,
    pub unresolved_inputs_remaining: usize,
    pub uncertain_actions_marked: usize,
    pub stopped_at: DateTime<Utc>,
}

/// Core cross-platform Rust NOCA-style computer controller.
pub struct SkycloakComputerController {
    mode: SkycloakMode,
    admission_open: bool,
    authority: PrincipalIdAuthority,
    state_store: BoundedStateStore,
    held_inputs: HeldInputLedger,
    idempotency: IdempotencyService,
    semantic_supervisor: SemanticSubprocessSupervisor,
    active_lease: Option<TargetLease>,
    next_obs_gen: u64,
    driver: Box<dyn SkycloakDriverBackend>,
}

impl Default for SkycloakComputerController {
    fn default() -> Self {
        Self::new(Box::new(BoundedLocalDriverBackend))
    }
}

impl SkycloakComputerController {
    pub fn new(driver: Box<dyn SkycloakDriverBackend>) -> Self {
        Self {
            mode: SkycloakMode::Guide,
            admission_open: true,
            authority: PrincipalIdAuthority::new(),
            state_store: BoundedStateStore::default(),
            held_inputs: HeldInputLedger::default(),
            idempotency: IdempotencyService::default(),
            semantic_supervisor: SemanticSubprocessSupervisor::default(),
            active_lease: None,
            next_obs_gen: 0,
            driver,
        }
    }

    pub const fn mode(&self) -> SkycloakMode {
        self.mode
    }

    pub const fn admission_open(&self) -> bool {
        self.admission_open
    }

    pub fn reopen_admission(&mut self) {
        self.admission_open = true;
    }

    pub fn authority_epoch(&self) -> u64 {
        self.authority.epoch()
    }

    pub fn semantic_generation(&self) -> u64 {
        self.semantic_supervisor.generation()
    }

    pub fn driver_name(&self) -> &str {
        self.driver.backend_name()
    }

    pub fn active_lease(&self) -> Option<&TargetLease> {
        self.active_lease.as_ref()
    }

    pub fn held_inputs(&self) -> &HeldInputLedger {
        &self.held_inputs
    }

    pub fn held_inputs_mut(&mut self) -> &mut HeldInputLedger {
        &mut self.held_inputs
    }

    pub fn stored_observation_count(&self) -> usize {
        self.state_store.total_count()
    }

    pub fn idempotency_record_count(&self) -> usize {
        self.idempotency.record_count()
    }

    pub fn uncertain_action_count(&self) -> usize {
        self.idempotency.uncertain_count()
    }

    pub fn set_mode(
        &mut self,
        mode: SkycloakMode,
        lease: Option<TargetLease>,
    ) -> Result<(), SkycloakError> {
        if mode == SkycloakMode::Act {
            let Some(l) = lease else {
                return Err(SkycloakError::TargetLeaseRequired);
            };
            if is_protected_surface(&l.app_id, &l.resource_key) {
                return Err(SkycloakError::ReconcileRejected(
                    ReconcileRejection::ProtectedSurfaceBlocked(l.app_id),
                ));
            }
            self.active_lease = Some(l);
        } else {
            self.active_lease = None;
        }
        self.mode = mode;
        Ok(())
    }

    /// Records a bounded visual + semantic capture and issues principal-bound HMAC IDs.
    pub fn record_observation(
        &mut self,
        principal_id: &str,
        live: &LiveTargetProbe,
        ttl_ms: u64,
        raw_elements: Vec<(String, String, String, WindowBounds, bool, bool)>,
    ) -> ReadableObservation {
        self.next_obs_gen = self.next_obs_gen.saturating_add(1);
        let generation = self.next_obs_gen;
        let sem_gen = self.semantic_supervisor.generation();
        let root_id = self
            .authority
            .issue_id(principal_id, "root", &live.resource_key, generation);
        let state_id =
            self.authority
                .issue_id(principal_id, "obs", &format!("s{generation}"), generation);
        let semantic_elements = raw_elements
            .into_iter()
            .map(
                |(raw_id, role, label, bounds, press, val)| SemanticElement {
                    handle_id: self
                        .authority
                        .issue_id(principal_id, "sem", &raw_id, sem_gen),
                    role,
                    label,
                    bounds,
                    supports_semantic_press: press,
                    supports_semantic_value: val,
                },
            )
            .collect();
        let obs = ReadableObservation {
            state_id,
            root_id,
            principal_id: principal_id.to_owned(),
            resource_key: live.resource_key.clone(),
            app_id: live.app_id.clone(),
            target_pid: live.target_pid,
            generation,
            resource_epoch: live.resource_epoch,
            bounds: live.bounds,
            occlusion_clear: live.occlusion_clear,
            protected_surface: is_protected_surface(&live.app_id, &live.resource_key),
            captured_mono_ms: live.now_mono_ms,
            deadline_mono_ms: live.now_mono_ms.saturating_add(ttl_ms),
            semantic_elements,
        };
        self.state_store.store(obs.clone());
        obs
    }

    pub fn read_observation(
        &self,
        principal_id: &str,
        state_id: &str,
    ) -> Option<&ReadableObservation> {
        self.state_store.read(principal_id, state_id)
    }

    /// Executes one strictly reconciled, idempotent, lease-checked action.
    pub fn execute_action(
        &mut self,
        principal_id: &str,
        idempotency_key: &str,
        state_id: &str,
        live: &LiveTargetProbe,
        request: &ControllerActionRequest,
    ) -> Result<ControllerActionReceipt, SkycloakError> {
        if !self.admission_open {
            return Err(SkycloakError::AdmissionClosed(
                "Controller was stopped; explicitly reopen before acting.".into(),
            ));
        }
        if self.held_inputs.has_unresolved_releases() {
            return Err(SkycloakError::UnresolvedHeldInputs);
        }
        let is_guide_only = matches!(
            request,
            ControllerActionRequest::Physical(PhysicalActionKind::GuideHighlight { .. })
        );
        if !is_guide_only && self.mode != SkycloakMode::Act {
            return Err(SkycloakError::TargetLeaseRequired);
        }
        if !is_guide_only {
            let Some(lease) = &self.active_lease else {
                return Err(SkycloakError::TargetLeaseRequired);
            };
            if Utc::now() > lease.expires_at
                || lease.app_id != live.app_id
                || lease.resource_key != live.resource_key
            {
                return Err(SkycloakError::TargetLeaseRequired);
            }
        }

        let sem_handle = match request {
            ControllerActionRequest::Semantic(
                SemanticActionKind::Press { handle_id }
                | SemanticActionKind::Focus { handle_id }
                | SemanticActionKind::SetValue { handle_id, .. },
            ) => Some(handle_id.as_str()),
            ControllerActionRequest::Physical(_) => None,
        };
        let target = StrictReconciler::reconcile_for_action(
            &self.authority,
            &self.state_store,
            principal_id,
            state_id,
            sem_handle,
            live,
        )
        .map_err(SkycloakError::ReconcileRejected)?;

        let owner_epoch = self.authority.epoch();
        match self.idempotency.claim(
            principal_id,
            idempotency_key,
            owner_epoch,
            &(state_id, request),
        )? {
            IdempotencyOutcome::Own => {}
            IdempotencyOutcome::Join => {
                return Err(SkycloakError::ActionUncertain(
                    idempotency_key.to_owned(),
                    "Identical action is already in flight.".into(),
                ));
            }
            IdempotencyOutcome::Replay(mut stored) => {
                stored.replayed = true;
                return Ok(stored);
            }
            IdempotencyOutcome::Conflict => {
                return Err(SkycloakError::IdempotencyConflict(
                    idempotency_key.to_owned(),
                ));
            }
            IdempotencyOutcome::Uncertain(reason) => {
                return Err(SkycloakError::ActionUncertain(
                    idempotency_key.to_owned(),
                    reason,
                ));
            }
        }

        let summary_res = match request {
            ControllerActionRequest::Semantic(sem) => self.driver.execute_semantic(&target, sem),
            ControllerActionRequest::Physical(phys) => {
                // Reserve mouse button press in HeldInputLedger for clicks before driver call.
                let hold_token = match phys {
                    PhysicalActionKind::Click { button, .. } => Some(
                        self.held_inputs
                            .reserve(InputClass::Button, button.clone())?,
                    ),
                    _ => None,
                };
                let res = self.driver.execute_physical(&target, phys);
                if let Some(tok) = hold_token {
                    match &res {
                        Ok(_) => {
                            self.held_inputs.mark_confirmed(&tok);
                            self.held_inputs.mark_released(&tok, true);
                        }
                        Err(_) => self.held_inputs.mark_uncertain(&tok),
                    }
                }
                res
            }
        };

        let summary = match summary_res {
            Ok(s) => s,
            Err(err) => {
                BasicSuccessorService::mark_owner_lost(
                    &mut self.idempotency,
                    owner_epoch,
                    &err.to_string(),
                );
                return Err(err);
            }
        };

        let receipt = ControllerActionReceipt {
            action_id: format!("act_{}", &Uuid::new_v4().simple().to_string()[..12]),
            state_id: target.state_id,
            root_id: target.root_id,
            summary,
            replayed: false,
            executed_at: Utc::now(),
        };
        self.idempotency
            .complete(principal_id, idempotency_key, receipt.clone());
        Ok(receipt)
    }

    /// Always-Reachable Stop & Contract 6/7 teardown: closes admission, revokes leases, rotates
    /// HMAC epoch, unwinds `HeldInputLedger` (`Buttons -> Keys -> Modifiers`), kills semantic child,
    /// clears overlays, and transitions any in-flight action to bounded `Uncertain`.
    pub fn emergency_stop(&mut self, reason: impl Into<String>) -> EmergencyStopReport {
        let reason_str = reason.into();
        let prev_epoch = self.authority.epoch();
        self.admission_open = false;
        self.mode = SkycloakMode::Guide;
        self.active_lease = None;
        let new_authority_epoch = self.authority.rotate_epoch();
        let new_semantic_generation = self.semantic_supervisor.terminate();
        self.state_store.clear_all();
        self.driver.clear_overlays();

        let plan = self.held_inputs.build_unwind_plan();
        let mut released_inputs = Vec::with_capacity(plan.len());
        for step in plan {
            let ok = self.driver.release_input(&step).is_ok();
            self.held_inputs.mark_released(&step.token_id, ok);
            if ok {
                released_inputs.push(step);
            }
        }
        let uncertain_actions_marked =
            BasicSuccessorService::mark_owner_lost(&mut self.idempotency, prev_epoch, &reason_str);

        EmergencyStopReport {
            reason: reason_str,
            new_authority_epoch,
            new_semantic_generation,
            released_inputs,
            unresolved_inputs_remaining: self.held_inputs.active_entries().len(),
            uncertain_actions_marked,
            stopped_at: Utc::now(),
        }
    }
}
