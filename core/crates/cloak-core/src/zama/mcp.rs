//! Local-only propose/inspect MCP tools for `Private → Zama`.
//!
//! Enforces Sean's exact agent boundaries:
//! 1. Agents can inspect supported assets and public token policies (`cloak_zama_status`).
//! 2. Agents can inspect non-secret operation states (`cloak_zama_list_activity`).
//! 3. Agents can prepare payment proposals for owner approval (`cloak_zama_propose_payment`),
//!    NEVER signing, broadcasting, or changing permissions.
//! 4. Reading a decrypted balance is a disclosure even without a transaction:
//!    `cloak_zama_read_balance_status` fails closed (`403 balance_disclosure_grant_required`)
//!    unless an explicit, non-expired `ZamaAgentBalanceGrant` exists for that caller & wrapper.
//! 5. Strictly local-only (`remote_safe: false` in `DOMAIN_REGISTRY` and `mcp-authz-matrix.v1.json`).

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_home::PolicyEpochStore;
use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, OwnerOnlyJournal, guard_untrusted_text,
};
use crate::security_profile::SecurityProfile;
use crate::zama::journal::{
    ZAMA_MAX_PROPOSALS, ZamaJournal, ZamaProposalStatus, build_zama_agent_proposal,
    default_zama_journal_path, load_zama_journal_read_only,
};
use crate::zama::policy::{ZamaNetwork, evaluate_zama_egress, validate_evm_address};
use crate::zama::registry::{
    ZamaWrapperVerificationStatus, build_zama_disclosure_summary, reviewed_zama_deployment,
};

pub const ZAMA_MCP_READ_TOOLS: &[&str] = &[
    "cloak_zama_status",
    "cloak_zama_list_activity",
    "cloak_zama_read_balance_status",
];
pub const ZAMA_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_zama_propose_payment"];

pub fn zama_mcp_tool_definitions() -> Vec<Value> {
    use crate::app_platform::mcp_tool_def as td;
    vec![
        td(
            "cloak_zama_status",
            concat!(
                "Inspect supported Zama confidential token deployments, public observer policies, ",
                "and live Cloak egress posture (read-only; NEVER reveals decrypted balances or signs transactions)."
            ),
            json!({
                "network": {
                    "type": "string",
                    "description": "Optional network: sepolia (default), ethereumMainnet, or polygonMainnet."
                }
            }),
            &[],
            true,
        ),
        td(
            "cloak_zama_list_activity",
            concat!(
                "List persisted Zama confidential-token operations and pending owner-approval proposals ",
                "without exposing decrypted balances."
            ),
            json!({
                "limit": {
                    "type": "integer", "minimum": 1, "maximum": 50,
                    "description": "Maximum number of operations to return (default 20)."
                }
            }),
            &[],
            true,
        ),
        td(
            "cloak_zama_propose_payment",
            concat!(
                "Prepare a single or batch confidential Zama token payment proposal for native owner ",
                "approval in Cloak (propose-only; NEVER signs, broadcasts, or modifies permissions)."
            ),
            json!({
                "network": { "type": "string", "description": "Target network (default sepolia)." },
                "assetSymbol": { "type": "string", "description": "Confidential asset symbol (e.g. cUSDC)." },
                "wrapperAddress": { "type": "string", "description": "Verified ERC-7984 confidential wrapper contract address (0x...)." },
                "recipient": { "type": "string", "description": "Recipient EVM address (0x...) for a single payment." },
                "amountAtomic": { "type": "string", "description": "Positive integer token amount in atomic units for a single payment." },
                "maxFeeWei": { "type": "string", "description": "Positive integer max network fee ceiling in wei per transaction." },
                "maxCostMicroUsd": {
                    "type": "integer", "minimum": 0,
                    "description": "Optional max cost ceiling in micro-USD for ApprovalBindingV3."
                },
                "rationale": { "type": "string", "description": "Short human-readable purpose shown in the native Cloak review." },
                "batchLabel": { "type": "string", "description": "Optional batch title when submitting multiple payments." },
                "payments": {
                    "type": "array", "minItems": 1, "maxItems": 16,
                    "description": "Optional batch list of recipient payments (each requires individual owner signing).",
                    "items": {
                        "type": "object",
                        "properties": {
                            "recipient": { "type": "string" },
                            "amountAtomic": { "type": "string" },
                            "rationale": { "type": "string" }
                        },
                        "required": ["recipient", "amountAtomic"],
                        "additionalProperties": false
                    }
                },
                "ttlSeconds": {
                    "type": "integer", "minimum": 60, "maximum": 3600,
                    "description": "Proposal expiry window in seconds (default 600)."
                }
            }),
            &["assetSymbol", "wrapperAddress", "maxFeeWei"],
            true,
        ),
        td(
            "cloak_zama_read_balance_status",
            concat!(
                "Check whether an explicit, non-expired owner data-access grant authorizes balance disclosure ",
                "for a Zama wrapper. Blocked without an explicit grant; never reads wallet keys."
            ),
            json!({
                "network": { "type": "string", "description": "Target network (default sepolia)." },
                "wrapperAddress": { "type": "string", "description": "Confidential wrapper contract address (0x...)." }
            }),
            &["wrapperAddress"],
            true,
        ),
    ]
}

pub fn dispatch_zama_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    if ctx.is_remote {
        return Err((
            403,
            "remote_mcp_tool_forbidden",
            format!("Zama MCP tool '{name}' is local-only and blocked on Remote MCP Bridge."),
        ));
    }
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let tor_proxy = ctx.tor_socks_unix_path.clone().or_else(|| {
        ctx.tor_socks_port
            .map(|p| format!("socks5h://127.0.0.1:{p}"))
    });
    let prefer_tor = tor_proxy.is_some();
    let now = Utc::now();

    match name {
        "cloak_zama_status" => {
            let network = args
                .get("network")
                .and_then(Value::as_str)
                .map(ZamaNetwork::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(ZamaNetwork::Sepolia);
            let deployment = reviewed_zama_deployment(network);
            let egress = evaluate_zama_egress(
                eff_profile,
                ctx.offline_session_enforced,
                prefer_tor,
                tor_proxy.as_deref(),
                network,
                false,
            );
            let journal = load_zama_journal_read_only(data_dir)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");
            let active_balance_grants: Vec<String> = journal
                .agent_balance_grants
                .iter()
                .filter(|g| {
                    g.network == network
                        && g.caller_label.eq_ignore_ascii_case(caller)
                        && g.is_active_at(now)
                })
                .map(|g| g.wrapper_address.clone())
                .collect();
            let pending_proposals = journal
                .proposals
                .iter()
                .filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval)
                .count();
            let in_flight_ops = journal
                .operations
                .iter()
                .filter(|o| o.phase.is_in_flight())
                .count();
            Ok(json!({
                "domain": "zama",
                "sphere": "privateFunds",
                "postureSupport": "privateCloudOnly",
                "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced,
                "egress": egress,
                "deployment": deployment,
                "verifiedWrappers": journal.verified_wrappers.iter().filter(|w| w.network == network).collect::<Vec<_>>(),
                "pendingProposalCount": pending_proposals,
                "inFlightOperationCount": in_flight_ops,
                "balanceDisclosurePolicy": "Explicit owner data-access grant required per wrapper; decrypted balances are never returned by cloak_zama_status.",
                "activeBalanceGrantWrappersForCaller": active_balance_grants,
                "capabilities": {
                    "canInspectPublicPolicies": true,
                    "canPreparePaymentProposals": true,
                    "canReadDecryptedBalances": !active_balance_grants.is_empty(),
                    "canSignOrSend": false,
                    "canModifyAccessPermissions": false
                }
            }))
        }
        "cloak_zama_list_activity" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 50) as usize;
            let journal = load_zama_journal_read_only(data_dir)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let ops: Vec<Value> = journal
                .operations
                .iter()
                .take(limit)
                .map(|op| {
                    json!({
                        "opId": op.op_id,
                        "network": op.network,
                        "kind": op.kind,
                        "phase": op.phase,
                        "phaseLabel": op.phase.display_label(),
                        "assetSymbol": op.asset_symbol,
                        "wrapperAddress": op.wrapper_address,
                        "txHash": op.tx_hash,
                        "finalizeTxHash": op.finalize_tx_hash,
                        "needsReconcileOnReopen": op.needs_reconcile_on_reopen,
                        "updatedAt": op.updated_at,
                    })
                })
                .collect();
            let proposals: Vec<Value> = journal
                .proposals
                .iter()
                .filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval)
                .map(|p| {
                    json!({
                        "proposalId": p.proposal_id,
                        "network": p.network,
                        "assetSymbol": p.asset_symbol,
                        "wrapperAddress": p.wrapper_address,
                        "recipient": p.recipient,
                        "status": p.status,
                        "proposedBy": p.proposed_by,
                        "expiresAt": p.expires_at,
                    })
                })
                .collect();
            Ok(json!({
                "domain": "zama",
                "operations": ops,
                "pendingProposals": proposals,
                "decryptedBalancesOmitted": true
            }))
        }
        "cloak_zama_read_balance_status" => {
            let network = args
                .get("network")
                .and_then(Value::as_str)
                .map(ZamaNetwork::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(ZamaNetwork::Sepolia);
            let wrapper_raw = args
                .get("wrapperAddress")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_params", "missing wrapperAddress".into()))?;
            let wrapper = validate_evm_address(wrapper_raw, "wrapperAddress")
                .map_err(|e| (400, e.code(), e.to_string()))?;
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");
            let journal = load_zama_journal_read_only(data_dir)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let active_grant = journal.agent_balance_grants.iter().find(|g| {
                g.network == network
                    && g.caller_label.eq_ignore_ascii_case(caller)
                    && g.wrapper_address.eq_ignore_ascii_case(&wrapper)
                    && g.is_active_at(now)
            });
            let Some(grant) = active_grant else {
                return Err((
                    403,
                    "balance_disclosure_grant_required",
                    format!(
                        "Revealing Zama confidential balance for {wrapper} to '{caller}' requires an explicit owner data-access grant in Private → Zama → Access."
                    ),
                ));
            };
            Ok(json!({
                "domain": "zama",
                "disclosureAuthorized": true,
                "grantId": grant.grant_id,
                "callerLabel": grant.caller_label,
                "network": network,
                "wrapperAddress": wrapper,
                "expiresAt": grant.expires_at,
                "storageBoundary": "Decrypted balances are held strictly in volatile memory while Cloak's Zama session is unlocked and never persisted to disk."
            }))
        }
        "cloak_zama_propose_payment" => {
            let network = args
                .get("network")
                .and_then(Value::as_str)
                .map(ZamaNetwork::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(ZamaNetwork::Sepolia);
            let asset_symbol = args
                .get("assetSymbol")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 32)
                .ok_or_else(|| {
                    (
                        400,
                        "invalid_params",
                        "missing or invalid assetSymbol".into(),
                    )
                })?;
            let wrapper_raw = args
                .get("wrapperAddress")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_params", "missing wrapperAddress".into()))?;
            let max_fee_wei = args
                .get("maxFeeWei")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_params", "missing maxFeeWei".into()))?;
            let max_cost_micro_usd = args
                .get("maxCostMicroUsd")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let ttl_seconds = args
                .get("ttlSeconds")
                .and_then(Value::as_i64)
                .unwrap_or(600);
            let default_rationale = args
                .get("rationale")
                .and_then(Value::as_str)
                .unwrap_or("Confidential token transfer prepared by agent");

            let scrub =
                |raw: &str, max_len: usize| -> Result<String, (u16, &'static str, String)> {
                    let g = guard_untrusted_text(
                        raw,
                        DEFAULT_GUARD_MAX_BYTES.min(max_len),
                        &ctx.private_terms,
                        &ctx.private_corpus,
                    );
                    if !g.allowed {
                        return Err((
                        400,
                        "disclosure_guard_blocked",
                        g.findings.first().cloned().unwrap_or_else(|| {
                            "Proposal rationale blocked by Cloak disclosure/injection guard.".into()
                        }),
                    ));
                    }
                    Ok(g.scrubbed_text)
                };

            let wrapper = validate_evm_address(wrapper_raw, "wrapperAddress")
                .map_err(|e| (400, e.code(), e.to_string()))?;

            let existing_journal = load_zama_journal_read_only(data_dir)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let Some(verified_entry) = existing_journal.verified_wrappers.iter().find(|w| {
                w.network == network
                    && w.wrapper_address.eq_ignore_ascii_case(&wrapper)
                    && w.verification_status == ZamaWrapperVerificationStatus::VerifiedValid
            }) else {
                return Err((
                    400,
                    "wrapper_revoked_or_invalid",
                    format!(
                        "Wrapper {wrapper} is unverified or revoked in Zama's registry. Check the token wrapper in Private → Zama before proposing payments."
                    ),
                ));
            };
            let observer_policy = verified_entry.observer_policy.clone();
            let active_viewers = existing_journal
                .decryption_grants
                .iter()
                .filter(|g| {
                    g.status == crate::zama::registry::ZamaGrantStatus::Active
                        && g.expires_at_unix.is_none_or(|exp| exp > now.timestamp())
                })
                .count();
            let disclosure = build_zama_disclosure_summary(active_viewers, &observer_policy, false);
            let policy_epoch = PolicyEpochStore::open(data_dir)
                .current(now)
                .ok()
                .flatten()
                .map(|s| s.policy_epoch)
                .unwrap_or(1);
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");

            let batch_label = match args
                .get("batchLabel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => Some(scrub(raw, 128)?),
                None => None,
            };
            let mut items: Vec<(String, String, String)> = Vec::new();
            let mut batch_id: Option<String> = None;
            if let Some(arr) = args.get("payments").and_then(Value::as_array) {
                if arr.is_empty() || arr.len() > 16 {
                    return Err((
                        400,
                        "invalid_params",
                        "payments batch must contain 1..=16 items.".into(),
                    ));
                }
                batch_id = Some(format!("zama_batch_{}", Uuid::new_v4().simple()));
                for item in arr {
                    let rec = item
                        .get("recipient")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            (400, "invalid_params", "batch item missing recipient".into())
                        })?;
                    let amt = item
                        .get("amountAtomic")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            (
                                400,
                                "invalid_params",
                                "batch item missing amountAtomic".into(),
                            )
                        })?;
                    let rat = scrub(
                        item.get("rationale")
                            .and_then(Value::as_str)
                            .unwrap_or(default_rationale),
                        1024,
                    )?;
                    items.push((rec.to_owned(), amt.to_owned(), rat));
                }
            } else {
                let recipient_raw = args
                    .get("recipient")
                    .and_then(Value::as_str)
                    .ok_or_else(|| (400, "invalid_params", "missing recipient".into()))?;
                let amount_atomic = args
                    .get("amountAtomic")
                    .and_then(Value::as_str)
                    .ok_or_else(|| (400, "invalid_params", "missing amountAtomic".into()))?;
                items.push((
                    recipient_raw.to_owned(),
                    amount_atomic.to_owned(),
                    scrub(default_rationale, 1024)?,
                ));
            }

            let mut built = Vec::with_capacity(items.len());
            for (rec, amt, rat) in items {
                let mut prop = build_zama_agent_proposal(
                    network,
                    asset_symbol,
                    &wrapper,
                    &rec,
                    &amt,
                    max_fee_wei,
                    max_cost_micro_usd,
                    caller,
                    &rat,
                    eff_profile,
                    ctx.offline_session_enforced,
                    policy_epoch,
                    disclosure.clone(),
                    ttl_seconds,
                    now,
                )
                .map_err(|e| (400, e.code(), e.to_string()))?;
                prop.batch_id = batch_id.clone();
                prop.batch_label = batch_label.clone();
                built.push(prop);
            }

            let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir));
            let saved = journal
                .mutate(|j| {
                    for p in built.iter().rev() {
                        j.proposals.insert(0, p.clone());
                    }
                    j.proposals.truncate(ZAMA_MAX_PROPOSALS);
                    Ok(built)
                })
                .map_err(|e| (500, "zama_journal_error", e.to_string()))?;

            Ok(json!({
                "domain": "zama",
                "status": "pendingOwnerApproval",
                "ownerApprovalRequired": true,
                "signedOrBroadcast": false,
                "batchId": batch_id,
                "batchLabel": batch_label,
                "proposal": saved.first(),
                "proposals": saved
            }))
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Zama MCP tool '{name}'."),
        )),
    }
}
