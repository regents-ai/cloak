//! Fail-closed native OS owner authorization (Windows Hello / Linux Polkit) and
//! exact `proposalHash` + `policyEpoch` binding for consequential Taskmarket actions.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::{
    CloakConfig, OpKind, OpPhase, PolicySnapshot, TaskmarketController, TaskmarketOperation,
    format_micro_usd, jcs::sha256_prefixed_jcs,
};
use serde_json::{Value, json};
use tauri::AppHandle;
use uuid::Uuid;

use crate::{AppError, CloakRuntime, agent_home_policy, funds, lock_state};

const ATTESTATION_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
struct BoundOwnerAttestation {
    proposal_hash: String,
    policy_epoch: u64,
    posture_hash: String,
    attested_at: Instant,
}

/// Single-use, short-lived, host-in-memory record of a native OS owner confirmation
/// (Windows Hello / Linux Polkit) bound to an exact `(op_id, proposal_hash, policy_epoch)`.
/// Prevents double-prompting during one-click "Approve & Send" while ensuring direct
/// `execute_op` calls, post-restart sends, or posture-drifted ops always require fresh OS auth.
#[derive(Default)]
pub(crate) struct TaskmarketOwnerAttestations {
    entries: Mutex<HashMap<Uuid, BoundOwnerAttestation>>,
}

impl TaskmarketOwnerAttestations {
    pub(crate) fn record(
        &self,
        op_id: Uuid,
        proposal_hash: String,
        policy: &PolicySnapshot,
    ) -> Result<(), AppError> {
        self.record_at(op_id, proposal_hash, policy, Instant::now())
    }

    fn record_at(
        &self,
        op_id: Uuid,
        proposal_hash: String,
        policy: &PolicySnapshot,
        now: Instant,
    ) -> Result<(), AppError> {
        let mut guard = lock_state(&self.entries)?;
        guard.retain(|_, v| now.saturating_duration_since(v.attested_at) <= ATTESTATION_TTL);
        guard.insert(
            op_id,
            BoundOwnerAttestation {
                proposal_hash,
                policy_epoch: policy.policy_epoch,
                posture_hash: policy.posture_hash.clone(),
                attested_at: now,
            },
        );
        Ok(())
    }

    pub(crate) fn take_matching(
        &self,
        op_id: Uuid,
        proposal_hash: &str,
        policy: &PolicySnapshot,
    ) -> Result<bool, AppError> {
        self.take_matching_at(op_id, proposal_hash, policy, Instant::now())
    }

    fn take_matching_at(
        &self,
        op_id: Uuid,
        proposal_hash: &str,
        policy: &PolicySnapshot,
        now: Instant,
    ) -> Result<bool, AppError> {
        let mut guard = lock_state(&self.entries)?;
        guard.retain(|_, v| now.saturating_duration_since(v.attested_at) <= ATTESTATION_TTL);
        let Some(existing) = guard.remove(&op_id) else {
            return Ok(false);
        };
        Ok(existing.proposal_hash == proposal_hash
            && existing.policy_epoch == policy.policy_epoch
            && existing.posture_hash == policy.posture_hash
            && now.saturating_duration_since(existing.attested_at) <= ATTESTATION_TTL)
    }

    pub(crate) fn invalidate(&self, op_id: Uuid) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.remove(&op_id);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ExpectedBinding {
    pub(crate) proposal_hash: Option<String>,
    pub(crate) policy_epoch: Option<u64>,
}

pub(crate) fn extract_and_strip_binding(params: &mut Value) -> ExpectedBinding {
    let Some(obj) = params.as_object_mut() else {
        return ExpectedBinding::default();
    };
    let proposal_hash = obj
        .remove("expectedProposalHash")
        .and_then(|v| v.as_str().map(str::trim).map(str::to_string))
        .filter(|s| !s.is_empty());
    let policy_epoch = obj.remove("expectedPolicyEpoch").and_then(|v| v.as_u64());
    ExpectedBinding {
        proposal_hash,
        policy_epoch,
    }
}

pub(crate) fn canonical_action_alias(action: &str) -> &str {
    match action {
        "execute_proposal" => "execute_op",
        "accept_legal_tos" => "legal_accept",
        other => other,
    }
}

pub(crate) fn observe_live_policy(
    rt: &CloakRuntime,
    cfg: &CloakConfig,
) -> Result<PolicySnapshot, AppError> {
    let ctx = agent_home_policy::host_policy_context(rt, cfg);
    agent_home_policy::observe_live_policy(&rt.data_dir, cfg, &ctx, Utc::now())
        .map_err(|e| AppError::InvalidInput(format!("{}: {e}", e.code())))
}

/// Deterministic artifact SHA-256 map that stays identical across `Prepared` -> `Approved` -> `Execute`
/// while still detecting any artifact tampering or missing staged file.
fn resolved_artifact_hashes(
    c: &TaskmarketController,
    op: &TaskmarketOperation,
    extra_artifact_id: Option<&str>,
) -> BTreeMap<String, String> {
    let mut target_aids = op.effective_artifact_ids();
    if let Some(aid) = extra_artifact_id.map(str::trim).filter(|s| !s.is_empty())
        && !target_aids.iter().any(|x| x == aid)
    {
        target_aids.insert(0, aid.to_string());
    }
    let mut hashes = BTreeMap::new();
    for aid in target_aids {
        if let Some(h) = op.approved_artifact_hashes.get(&aid) {
            hashes.insert(aid, h.clone());
        } else if let Some(art) = c.artifacts.get(&aid) {
            hashes.insert(aid, art.frozen_sha256.clone());
        }
    }
    hashes
}

/// Computes the canonical RFC 8785 JCS `"sha256:<hex>"` proposal digest for a Taskmarket op
/// bound to the active `PolicySnapshot` (`policyEpoch` + `postureHash`).
pub(crate) fn op_proposal_hash(
    c: &TaskmarketController,
    op: &TaskmarketOperation,
    extra_artifact_id: Option<&str>,
    policy: &PolicySnapshot,
) -> Result<String, AppError> {
    let mut artifact_ids = op.effective_artifact_ids();
    if let Some(aid) = extra_artifact_id.map(str::trim).filter(|s| !s.is_empty())
        && !artifact_ids.iter().any(|x| x == aid)
    {
        artifact_ids.insert(0, aid.to_string());
    }
    let artifact_hashes = resolved_artifact_hashes(c, op, extra_artifact_id);
    sha256_prefixed_jcs(&json!({
        "schemaVersion": 3,
        "domain": "taskmarket",
        "opId": op.op_id,
        "kind": op.kind,
        "chainId": op.chain_id,
        "taskId": op.task_id,
        "workerAddress": op.worker_address,
        "submissionId": op.submission_id,
        "artifactIds": artifact_ids,
        "artifactHashes": artifact_hashes,
        "requestPath": op.request_path,
        "requestBodyJson": op.request_body_json,
        "escrowMicroUsd": op.escrow_micro_usd,
        "feeCeilingMicroUsd": op.fee_ceiling_micro_usd,
        "approvedMaxMicroUsd": op.approved_max_micro_usd,
        "idempotencyKey": op.idempotency_key,
        "exactEffect": op.exact_effect,
        "inspectedTermsDigest": op.inspected_terms_digest,
        "policyEpoch": policy.policy_epoch,
        "postureHash": policy.posture_hash,
    }))
    .map_err(|e| AppError::Runtime(format!("failed to hash Taskmarket proposal: {e}")))
}

/// Computes a canonical JCS `"sha256:<hex>"` binding digest for non-journal consequential actions
/// (legal acceptance, withdrawal pin, wallet import/reuse, Tor private deposit, diff apply).
pub(crate) fn action_proposal_hash(
    action: &str,
    payload: &Value,
    policy: &PolicySnapshot,
) -> Result<String, AppError> {
    sha256_prefixed_jcs(&json!({
        "schemaVersion": 3,
        "domain": "taskmarket",
        "action": action,
        "payload": payload,
        "policyEpoch": policy.policy_epoch,
        "postureHash": policy.posture_hash,
    }))
    .map_err(|e| AppError::Runtime(format!("failed to hash Taskmarket action: {e}")))
}

pub(crate) fn verify_expected_binding(
    expected: &ExpectedBinding,
    computed_hash: &str,
    live: &PolicySnapshot,
    require_explicit: bool,
) -> Result<(), AppError> {
    match expected.policy_epoch {
        Some(exp) if exp != live.policy_epoch => {
            return Err(AppError::InvalidInput(format!(
                "policy_epoch_drift: expected epoch {exp}, live epoch is {}. Review and confirm again under the current security posture.",
                live.policy_epoch
            )));
        }
        None if require_explicit => {
            return Err(AppError::InvalidInput(
                "policy_epoch_required: expectedPolicyEpoch is required for OS-authorized Taskmarket actions."
                    .into(),
            ));
        }
        _ => {}
    }
    match expected.proposal_hash.as_deref() {
        Some(exp) if exp != computed_hash => {
            return Err(AppError::InvalidInput(
                "proposal_hash_mismatch: operation details or security posture changed since review. Re-review before authorizing."
                    .into(),
            ));
        }
        None if require_explicit => {
            return Err(AppError::InvalidInput(
                "proposal_hash_required: expectedProposalHash is required for OS-authorized Taskmarket actions."
                    .into(),
            ));
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn owner_auth_os_label() -> &'static str {
    if cfg!(windows) {
        "Windows Hello"
    } else if cfg!(target_os = "linux") {
        "Linux Polkit"
    } else {
        "OS owner authentication"
    }
}

pub(crate) fn owner_auth_mode_wire() -> &'static str {
    if cfg!(windows) {
        "windowsHello"
    } else if cfg!(target_os = "linux") {
        "linuxPolkit"
    } else {
        "osAuthUnavailable"
    }
}

fn op_kind_label(kind: OpKind) -> &'static str {
    match kind {
        OpKind::CreateTask => "Post Task",
        OpKind::ClaimTask => "Claim Task",
        OpKind::SubmitWork => "Submit Work",
        OpKind::SubmitBid => "Submit Auction Bid",
        OpKind::SelectBidWinner => "Finalize Auction Winner",
        OpKind::SubmitPitch => "Submit Pitch",
        OpKind::SelectPitch => "Select Winning Pitch",
        OpKind::EnterCampaign => "Enter Campaign",
        OpKind::CampaignPause => "Pause Campaign",
        OpKind::CampaignResume => "Resume Campaign",
        OpKind::CampaignSettle => "Settle Campaign Entries",
        OpKind::CampaignTopUp => "Top Up Campaign Budget",
        OpKind::AcceptSubmission => "Accept Submission & Pay Worker",
        OpKind::AcceptSubmissions => "Accept Submissions & Split Pay",
        OpKind::ReleaseTask => "Release Claim",
        OpKind::RejectDelivery => "Reject Delivery",
        OpKind::RejectSubmission => "Reject Entry",
        OpKind::RequestRevision => "Request Revision",
        OpKind::SettleTask => "Settle Lapsed Review",
        OpKind::RefundExpired => "Refund Expired Task",
        OpKind::RequesterTimeout => "Requester Timeout",
        OpKind::ForfeitClaim => "Forfeit Claim",
        OpKind::CancelTask => "Cancel Task",
        OpKind::RateTask => "Rate Completed Work",
        OpKind::DeclineHire => "Decline Hire Offer",
        OpKind::StartReview => "Start Review Window",
        OpKind::AppealVerdict => "Appeal Evaluator Verdict",
        OpKind::UpdateTask => "Update Open Task",
        OpKind::HookCall => "Call Task Hook",
        OpKind::SetWithdrawalAddress => "Register Withdrawal Address",
        OpKind::Withdraw => "Withdraw Funds",
    }
}

fn short_digest(hash: &str) -> &str {
    let hex = hash.strip_prefix("sha256:").unwrap_or(hash);
    &hex[..hex.len().min(12)]
}

/// Builds a controlled OS confirmation prompt that never interpolates raw untrusted text
/// that could misroute Linux Polkit away from `sh.regents.cloak.authorize-tx`.
pub(crate) fn build_op_prompt(
    verb: &str,
    op: &TaskmarketOperation,
    proposal_hash: &str,
    policy_epoch: u64,
) -> String {
    let cap = format_micro_usd(op.approved_max_micro_usd);
    format!(
        "{verb} Taskmarket {} (up to {cap} on chain {} · epoch {policy_epoch} · digest {})",
        op_kind_label(op.kind),
        op.chain_id,
        short_digest(proposal_hash)
    )
}

pub(crate) fn build_action_prompt(
    action_label: &str,
    proposal_hash: &str,
    policy_epoch: u64,
) -> String {
    format!(
        "{action_label} (epoch {policy_epoch} · digest {})",
        short_digest(proposal_hash)
    )
}

/// Pure fail-closed enforcement core shared by runtime & unit tests:
/// - `Ok(false)` (cancelled) -> `Err(AppError::Vault)`
/// - `Err(e)` (OS auth unavailable / Polkit missing / Hello error) -> `Err(e)` (NEVER fails open!)
/// - `Ok(true)` with drifted `policy_epoch` or `posture_hash` -> `Err(AppError::InvalidInput("policy_epoch_drift: ..."))`
pub(crate) fn enforce_owner_auth_result(
    auth_result: Result<bool, AppError>,
    before: &PolicySnapshot,
    after: &PolicySnapshot,
) -> Result<(), AppError> {
    match auth_result {
        Ok(true) => {
            if after.policy_epoch != before.policy_epoch
                || after.posture_hash != before.posture_hash
            {
                return Err(AppError::InvalidInput(format!(
                    "policy_epoch_drift: security posture changed during {} confirmation (epoch {} -> {}). Review and approve again.",
                    owner_auth_os_label(),
                    before.policy_epoch,
                    after.policy_epoch
                )));
            }
            Ok(())
        }
        Ok(false) => Err(AppError::Vault(format!(
            "{} authentication was cancelled — action was NOT executed.",
            owner_auth_os_label()
        ))),
        Err(err) => Err(err),
    }
}

pub(crate) async fn verify_owner_and_recheck_epoch(
    rt: &CloakRuntime,
    app: &AppHandle,
    prompt: &str,
    before: &PolicySnapshot,
) -> Result<(), AppError> {
    let auth_result = funds::confirm_owner_for(app, prompt).await;
    let after_cfg = rt.door_state.config();
    let after = observe_live_policy(rt, &after_cfg)?;
    enforce_owner_auth_result(auth_result, before, &after)
}

pub(crate) fn attach_op_binding(
    val: &mut Value,
    c: &TaskmarketController,
    op: &TaskmarketOperation,
    policy: &PolicySnapshot,
) -> Result<(), AppError> {
    let hash = op_proposal_hash(c, op, None, policy)?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("proposalHash".into(), json!(hash));
        obj.insert("policyEpoch".into(), json!(policy.policy_epoch));
    }
    Ok(())
}

pub(crate) fn attach_snapshot_bindings(
    snapshot_val: &mut Value,
    c: &TaskmarketController,
    policy: &PolicySnapshot,
) -> Result<(), AppError> {
    let mut hashes_by_id: HashMap<String, String> = HashMap::new();
    for op in c.journal.operations() {
        let hash = op_proposal_hash(c, op, None, policy)?;
        hashes_by_id.insert(op.op_id.to_string(), hash);
    }
    if let Some(obj) = snapshot_val.as_object_mut() {
        obj.insert("policyEpoch".into(), json!(policy.policy_epoch));
        obj.insert("postureHash".into(), json!(policy.posture_hash));
        if let Some(ops) = obj.get_mut("operations").and_then(Value::as_array_mut) {
            for item in ops {
                if let Some(op_obj) = item.as_object_mut()
                    && let Some(id) = op_obj.get("opId").and_then(Value::as_str)
                    && let Some(hash) = hashes_by_id.get(id)
                {
                    op_obj.insert("proposalHash".into(), json!(hash));
                    op_obj.insert("policyEpoch".into(), json!(policy.policy_epoch));
                }
            }
        }
    }
    Ok(())
}

/// Authorizes every consequential shared Taskmarket action before `dispatch_taskmarket_action`.
/// Runs strictly fail-closed via native `confirm_owner_for` when `app` is `Some` (real desktop IPC).
pub(crate) async fn authorize_shared_action(
    rt: &CloakRuntime,
    app: Option<&AppHandle>,
    c: &TaskmarketController,
    action: &str,
    params: &Value,
    expected: &ExpectedBinding,
    live: &PolicySnapshot,
) -> Result<(), AppError> {
    match action {
        "execute_op" => {
            let op_id = parse_op_id(params)?;
            let op = c
                .journal
                .get(op_id)
                .ok_or_else(|| AppError::NotFound(format!("Taskmarket op {op_id} not found")))?;
            let proposal_hash = op_proposal_hash(c, op, None, live)?;
            verify_expected_binding(expected, &proposal_hash, live, app.is_some())?;
            if let Some(app_ref) = app {
                if op.phase != OpPhase::Approved || !op.approved_by_human || !op.biometric_verified
                {
                    return Err(AppError::Vault(format!(
                        "Taskmarket action must be approved via {} before execution.",
                        owner_auth_os_label()
                    )));
                }
                if !rt
                    .taskmarket_attestations
                    .take_matching(op_id, &proposal_hash, live)?
                {
                    let prompt = build_op_prompt("Execute", op, &proposal_hash, live.policy_epoch);
                    verify_owner_and_recheck_epoch(rt, app_ref, &prompt, live).await?;
                }
            }
            Ok(())
        }
        "legal_accept"
        | "pin_withdrawal"
        | "import_wallet"
        | "reuse_wallet"
        | "tap_enrol"
        | "tap_import_key"
        | "tap_remove_key"
        | "apply_reintegration"
        | "set_display_name"
        | "update_agent_listing"
        | "create_wakeup_filter"
        | "add_private_viewer" => {
            let (payload, prompt_label) = match action {
                "legal_accept" => (
                    json!({
                        "walletAddress": c.config.wallet.wallet_address,
                        "baseUrl": c.config.base_url,
                        "confirmedByHuman": params
                            .get("confirmedByHuman")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    }),
                    "Sign and accept Taskmarket Legal Terms".to_string(),
                ),
                "pin_withdrawal" => {
                    let chain_id = params
                        .get("chainId")
                        .and_then(Value::as_u64)
                        .unwrap_or(c.config.chain_id);
                    let address = params.get("address").and_then(Value::as_str).unwrap_or("");
                    (
                        json!({ "chainId": chain_id, "address": address }),
                        format!("Pin Taskmarket withdrawal address on chain {chain_id}"),
                    )
                }
                "import_wallet" | "reuse_wallet" => (
                    json!({ "chainId": c.config.chain_id, "action": action }),
                    if action == "reuse_wallet" {
                        "Reuse existing Cloak wallet for Taskmarket".to_string()
                    } else {
                        "Seal imported Taskmarket signing wallet".to_string()
                    },
                ),
                "tap_enrol" => (
                    json!({
                        "chainId": c.config.chain_id,
                        "walletAddress": c.config.wallet.wallet_address,
                    }),
                    "Enroll Visa TAP signing key for Taskmarket".to_string(),
                ),
                "tap_import_key" => (
                    json!({
                        "chainId": c.config.chain_id,
                        "walletAddress": c.config.wallet.wallet_address,
                        "keyId": params.get("keyId").cloned().unwrap_or(Value::Null),
                    }),
                    "Seal imported Visa TAP signing key".to_string(),
                ),
                "tap_remove_key" => (
                    json!({
                        "chainId": c.config.chain_id,
                        "walletAddress": c.config.wallet.wallet_address,
                    }),
                    "Remove Visa TAP signing key from Cloak vault".to_string(),
                ),
                "apply_reintegration" => {
                    let session_id = params
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let manifest_sha = params
                        .get("approvedManifestSha256")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    (
                        json!({
                            "sessionId": session_id,
                            "approvedManifestSha256": manifest_sha,
                        }),
                        "Apply Taskmarket de-abstracted diff to local project".to_string(),
                    )
                }
                "set_display_name" => (
                    json!({
                        "walletAddress": c.config.wallet.wallet_address,
                        "displayName": params.get("displayName").cloned().unwrap_or(Value::Null),
                    }),
                    "Sign Taskmarket agent display name update".to_string(),
                ),
                "update_agent_listing" => (
                    json!({
                        "walletAddress": c.config.wallet.wallet_address,
                        "change": params.get("change").cloned().unwrap_or(Value::Null),
                    }),
                    "Sign Taskmarket public agent storefront listing update".to_string(),
                ),
                "create_wakeup_filter" => (
                    json!({
                        "walletAddress": c.config.wallet.wallet_address,
                        "name": params.get("name").cloned().unwrap_or(Value::Null),
                        "matcher": params.get("matcher").cloned().unwrap_or(Value::Null),
                    }),
                    "Sign Taskmarket market-event wakeup filter rule".to_string(),
                ),
                _ => (
                    json!({
                        "walletAddress": c.config.wallet.wallet_address,
                        "taskId": params.get("taskId").cloned().unwrap_or(Value::Null),
                        "viewerAddress": params.get("viewerAddress").cloned().unwrap_or(Value::Null),
                    }),
                    "Grant viewer access to private Taskmarket task".to_string(),
                ),
            };
            let proposal_hash = action_proposal_hash(action, &payload, live)?;
            verify_expected_binding(expected, &proposal_hash, live, false)?;
            if let Some(app_ref) = app {
                let prompt =
                    build_action_prompt(&prompt_label, &proposal_hash, live.policy_epoch);
                verify_owner_and_recheck_epoch(rt, app_ref, &prompt, live).await?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(crate) fn parse_op_id(params: &Value) -> Result<Uuid, AppError> {
    let raw = params
        .get("opId")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::InvalidInput("opId is required".into()))?;
    Uuid::parse_str(raw).map_err(|e| AppError::InvalidInput(format!("invalid opId: {e}")))
}

pub(crate) async fn open_snapshot_readonly(
    rt: &CloakRuntime,
    cfg: &CloakConfig,
) -> Result<cloak_core::TaskmarketController, AppError> {
    let data_dir = rt.data_dir.clone();
    let mut c = tokio::task::spawn_blocking(move || {
        cloak_core::TaskmarketController::open_readonly(data_dir)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("taskmarket open join error: {e}")))??;
    c.config.security_profile = cfg.effective_security_profile();
    c.config.tor_socks_port = rt.tor_manager.socks_addr().map(|a| a.port());
    c.config.tor_socks_unix_path = rt.tor_manager.status().unix_socks_path;
    Ok(c)
}

pub(crate) async fn open_controller_synced(
    rt: &CloakRuntime,
    cfg: &CloakConfig,
) -> Result<(cloak_core::TaskmarketController, cloak_core::SecurityProfile, Option<u16>, Option<String>), AppError> {
    let data_dir = rt.data_dir.clone();
    let mut c = tokio::task::spawn_blocking(move || cloak_core::TaskmarketController::open(data_dir))
        .await
        .map_err(|e| AppError::Runtime(format!("taskmarket open join error: {e}")))??;
    let profile = cfg.effective_security_profile();
    let tor_port = rt.tor_manager.socks_addr().map(|a| a.port());
    let tor_unix = rt.tor_manager.status().unix_socks_path;
    let profile_changed = c.config.security_profile != profile;
    if profile_changed || c.config.tor_socks_port != tor_port || c.config.tor_socks_unix_path != tor_unix {
        c.config.security_profile = profile;
        c.config.tor_socks_port = tor_port;
        c.config.tor_socks_unix_path = tor_unix.clone();
        if profile_changed {
            c.invalidate_cache();
        }
        let _ = c.save_config();
    }
    Ok((c, profile, tor_port, tor_unix))
}

pub(crate) fn merge_firewall_private_terms(
    c: &mut cloak_core::TaskmarketController,
    cfg: &CloakConfig,
) -> usize {
    let orig_len = c.config.private_terms.len();
    let words = cfg.effective_private_words(None);
    for term in cloak_core::PrivacyShieldPolicy::parse_private_terms(&words) {
        if !c.config.private_terms.iter().any(|x| x.eq_ignore_ascii_case(&term)) {
            c.config.private_terms.push(term);
        }
    }
    orig_len
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{FinancialCertainty, OutcomeTrack, PolicyDimensions, SecurityProfile};

    fn sample_policy(epoch: u64, profile: SecurityProfile) -> PolicySnapshot {
        let dims = PolicyDimensions {
            security_profile: profile,
            ..Default::default()
        };
        PolicySnapshot::build(epoch, dims, Utc::now()).expect("policy snapshot")
    }

    fn sample_op(kind: OpKind, phase: OpPhase) -> TaskmarketOperation {
        let now = Utc::now();
        TaskmarketOperation {
            op_id: Uuid::new_v4(),
            kind,
            phase,
            chain_id: 8453,
            task_id: Some("task-100".into()),
            worker_address: Some("0x1111111111111111111111111111111111111111".into()),
            submission_id: None,
            artifact_id: None,
            artifact_ids: vec![],
            approved_artifact_sha256: None,
            approved_artifact_hashes: BTreeMap::new(),
            idempotency_key: "idem-1".into(),
            request_method: "POST".into(),
            request_path: "/tasks/task-100/claim".into(),
            request_body_json: "{}".into(),
            approval_summary: "Claim task-100".into(),
            exact_effect: "Commit this device to work on task-100".into(),
            approved_by_human: phase == OpPhase::Approved,
            biometric_verified: phase == OpPhase::Approved,
            approved_at: None,
            approval_expires_at: None,
            inspected_terms_digest: None,
            acceptance_scope: None,
            proposed_by: Some("Codex".into()),
            remote_approval_id: None,
            draft_id: None,
            approved_max_micro_usd: 50_000,
            escrow_micro_usd: 0,
            fee_ceiling_micro_usd: 50_000,
            spend_reservation_id: None,
            payment_credential_hash: None,
            payment_tx_hash: None,
            remote_intent_id: None,
            remote_intent_status: None,
            refund_tx_hash: None,
            payment_outcome: OutcomeTrack::NotStarted,
            task_action_outcome: OutcomeTrack::NotStarted,
            indexing_outcome: OutcomeTrack::NotStarted,
            refund_outcome: OutcomeTrack::NotApplicable,
            error_class: None,
            financial_certainty: FinancialCertainty::NoneSent,
            retry_after_secs: None,
            fee_spend_recorded: false,
            user_message: None,
            last_error: None,
            response_json: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn owner_auth_enforcement_is_strictly_fail_closed_and_detects_toctou_epoch_drift() {
        let p1 = sample_policy(3, SecurityProfile::PrivateCloud);
        let p1_same = sample_policy(3, SecurityProfile::PrivateCloud);
        let p2_drifted = sample_policy(4, SecurityProfile::LocalOnly);

        // Verified + unchanged epoch succeeds.
        assert!(enforce_owner_auth_result(Ok(true), &p1, &p1_same).is_ok());

        // Cancelled by user MUST fail closed.
        let cancelled = enforce_owner_auth_result(Ok(false), &p1, &p1_same).unwrap_err();
        assert!(matches!(cancelled, AppError::Vault(_)));

        // Windows Hello unavailable / Linux Polkit missing MUST fail closed (never fall back!).
        for msg in [
            "Windows Hello isn't set up on this PC.",
            "Linux Polkit (pkcheck) isn't installed on this PC.",
            "Cloak's Polkit policy (sh.regents.cloak.authorize-tx) is not installed",
            "Your Linux desktop couldn't show an authentication prompt",
        ] {
            let err = enforce_owner_auth_result(Err(AppError::Vault(msg.into())), &p1, &p1_same)
                .unwrap_err();
            assert_eq!(err.to_string(), msg);
        }

        // Security posture change while OS auth dialog was open MUST fail closed.
        let drift = enforce_owner_auth_result(Ok(true), &p1, &p2_drifted).unwrap_err();
        assert!(drift.to_string().contains("policy_epoch_drift"));
    }

    #[test]
    fn expected_binding_rejects_missing_hash_epoch_mismatch_and_hash_drift() {
        let p = sample_policy(5, SecurityProfile::PrivateCloud);
        let h = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        assert!(
            verify_expected_binding(
                &ExpectedBinding {
                    proposal_hash: Some(h.into()),
                    policy_epoch: Some(5),
                },
                h,
                &p,
                true,
            )
            .is_ok()
        );

        assert!(
            verify_expected_binding(&ExpectedBinding::default(), h, &p, true)
                .unwrap_err()
                .to_string()
                .contains("policy_epoch_required")
        );

        assert!(
            verify_expected_binding(
                &ExpectedBinding {
                    proposal_hash: None,
                    policy_epoch: Some(5),
                },
                h,
                &p,
                true,
            )
            .unwrap_err()
            .to_string()
            .contains("proposal_hash_required")
        );

        assert!(
            verify_expected_binding(
                &ExpectedBinding {
                    proposal_hash: Some(h.into()),
                    policy_epoch: Some(4),
                },
                h,
                &p,
                true,
            )
            .unwrap_err()
            .to_string()
            .contains("policy_epoch_drift")
        );

        assert!(
            verify_expected_binding(
                &ExpectedBinding {
                    proposal_hash: Some("sha256:deadbeef".into()),
                    policy_epoch: Some(5),
                },
                h,
                &p,
                true,
            )
            .unwrap_err()
            .to_string()
            .contains("proposal_hash_mismatch")
        );
    }

    #[test]
    fn owner_attestation_is_single_use_epoch_bound_and_expires() {
        let store = TaskmarketOwnerAttestations::default();
        let op_id = Uuid::new_v4();
        let p1 = sample_policy(2, SecurityProfile::PrivateCloud);
        let p2 = sample_policy(3, SecurityProfile::PrivateCloud);
        let hash = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let t0 = Instant::now();

        store.record_at(op_id, hash.into(), &p1, t0).unwrap();
        // Wrong hash or drifted epoch consumes/rejects and never validates.
        assert!(!store.take_matching_at(op_id, hash, &p2, t0).unwrap());

        // Matching record validates ONCE, then replay is rejected.
        store.record_at(op_id, hash.into(), &p1, t0).unwrap();
        assert!(store.take_matching_at(op_id, hash, &p1, t0).unwrap());
        assert!(!store.take_matching_at(op_id, hash, &p1, t0).unwrap());

        // Expired record is rejected.
        store.record_at(op_id, hash.into(), &p1, t0).unwrap();
        assert!(
            !store
                .take_matching_at(
                    op_id,
                    hash,
                    &p1,
                    t0 + ATTESTATION_TTL + Duration::from_secs(1)
                )
                .unwrap()
        );
    }

    #[test]
    fn prompts_never_emit_polkit_misrouting_keywords() {
        let mut op = sample_op(OpKind::SubmitWork, OpPhase::Prepared);
        op.exact_effect = "Reveal private key secret export unlock recovery phrase".into();
        let prompt = build_op_prompt(
            "Approve",
            &op,
            "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
            7,
        );
        let lower = prompt.to_ascii_lowercase();
        for forbidden in [
            "private key",
            "recovery phrase",
            "export",
            "backup",
            "unlock",
            "secret",
            "ssh key",
            "log into",
        ] {
            assert!(
                !lower.contains(forbidden),
                "prompt leaked Polkit misrouting keyword '{forbidden}': {prompt}"
            );
        }
        assert!(prompt.contains("epoch 7"));
        assert!(prompt.contains("digest abcdef012345"));
    }

    #[test]
    fn canonical_aliases_and_strip_binding_work_cleanly() {
        assert_eq!(canonical_action_alias("execute_proposal"), "execute_op");
        assert_eq!(canonical_action_alias("accept_legal_tos"), "legal_accept");
        assert_eq!(canonical_action_alias("approve_op"), "approve_op");

        let mut p = json!({
            "opId": "11111111-1111-4111-8111-111111111111",
            "expectedProposalHash": "sha256:1234",
            "expectedPolicyEpoch": 9,
        });
        let b = extract_and_strip_binding(&mut p);
        assert_eq!(b.proposal_hash.as_deref(), Some("sha256:1234"));
        assert_eq!(b.policy_epoch, Some(9));
        assert!(p.get("expectedProposalHash").is_none());
        assert!(p.get("expectedPolicyEpoch").is_none());
    }

    #[test]
    fn observe_live_policy_shares_agent_home_schema_with_no_epoch_ping_pong() {
        let dir = crate::TempDirGuard::new("tm-policy-epoch-sync");
        let rt = CloakRuntime::open_in_dir(dir.path().join("data"), dir.path().join("home"));
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.private_words = "Project Atlas, Secret Deal".into();

        let ctx = agent_home_policy::host_policy_context(&rt, &cfg);
        let from_agent_home =
            agent_home_policy::observe_live_policy(&rt.data_dir, &cfg, &ctx, Utc::now()).unwrap();
        let from_taskmarket = observe_live_policy(&rt, &cfg).unwrap();
        let from_agent_home_again =
            agent_home_policy::observe_live_policy(&rt.data_dir, &cfg, &ctx, Utc::now()).unwrap();

        assert_eq!(from_taskmarket.policy_epoch, from_agent_home.policy_epoch);
        assert_eq!(from_taskmarket.posture_hash, from_agent_home.posture_hash);
        assert_eq!(from_agent_home_again.policy_epoch, from_agent_home.policy_epoch);
        assert_eq!(from_agent_home_again.posture_hash, from_agent_home.posture_hash);
    }
}
