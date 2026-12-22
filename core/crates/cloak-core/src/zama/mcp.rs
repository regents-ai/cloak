//! Local-only propose/inspect MCP tools for `Private → Zama`.

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app_platform::{DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, guard_untrusted_text};
use crate::integration_kit::{
    McpArgs, McpErr, McpProp as P, McpToolSpec as S, TypedStore, build_mcp_tools,
    current_policy_epoch_and_hash, mcp_caller_label, mcp_reject_remote, mcp_resolve_tor_proxy,
};
use crate::security_profile::SecurityProfile;
use crate::zama::journal::{
    ZAMA_MAX_PROPOSALS, ZamaJournal, ZamaProposalStatus, build_zama_agent_proposal,
    default_zama_journal_path, load_zama_journal_read_only,
};
use crate::zama::policy::{ZamaNetwork, evaluate_zama_egress, validate_evm_address};
use crate::zama::registry::{
    ZamaGrantStatus, ZamaWrapperVerificationStatus, build_zama_disclosure_summary,
    reviewed_zama_deployment,
};

pub const ZAMA_MCP_READ_TOOLS: &[&str] = &["cloak_zama_status", "cloak_zama_list_activity", "cloak_zama_read_balance_status"];
pub const ZAMA_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_zama_propose_payment"];

pub fn zama_mcp_tool_definitions() -> Vec<Value> {
    let mut defs = build_mcp_tools(&[
        S::strict(
            "cloak_zama_status",
            "Inspect supported Zama confidential token deployments, public observer policies, \
             and live Cloak egress posture (read-only; NEVER reveals decrypted balances or signs transactions).",
            &[P::str("network", "Optional network: sepolia (default), ethereumMainnet, or polygonMainnet.")],
            &[],
        ),
        S::strict(
            "cloak_zama_list_activity",
            "List persisted Zama confidential-token operations and pending owner-approval \
             proposals without exposing decrypted balances.",
            &[P::int_range("limit", 1, 50, Some("Maximum number of operations to return (default 20)."))],
            &[],
        ),
        S::strict(
            "cloak_zama_propose_payment",
            "Prepare a single or batch confidential Zama token payment proposal for native owner \
             approval in Cloak (propose-only; NEVER signs, broadcasts, or modifies permissions).",
            &[
                P::str("network", "Target network (default sepolia)."),
                P::str("assetSymbol", "Confidential asset symbol (e.g. cUSDC)."),
                P::str("wrapperAddress", "Verified ERC-7984 confidential wrapper contract address (0x...)."),
                P::str("recipient", "Recipient EVM address (0x...) for a single payment."),
                P::str("amountAtomic", "Positive integer token amount in atomic units for a single payment."),
                P::str("maxFeeWei", "Positive integer max network fee ceiling in wei per transaction."),
                P::int_min("maxCostMicroUsd", 0, Some("Optional max cost ceiling in micro-USD for ApprovalBindingV3.")),
                P::str("rationale", "Short human-readable purpose shown in the native Cloak review."),
                P::str("batchLabel", "Optional batch title when submitting multiple payments."),
                P::int_range("ttlSeconds", 60, 3600, Some("Proposal expiry window in seconds (default 600).")),
            ],
            &["assetSymbol", "wrapperAddress", "maxFeeWei"],
        ),
        S::strict(
            "cloak_zama_read_balance_status",
            "Check whether an explicit, non-expired owner data-access grant authorizes balance \
             disclosure for a Zama wrapper. Blocked without an explicit grant; never reads wallet keys.",
            &[
                P::str("network", "Target network (default sepolia)."),
                P::str("wrapperAddress", "Confidential wrapper contract address (0x...)."),
            ],
            &["wrapperAddress"],
        ),
    ]);
    defs[2]["inputSchema"]["properties"]["payments"] = json!({
        "type": "array", "minItems": 1, "maxItems": 16,
        "description": "Optional batch list of recipient payments (each requires individual owner signing).",
        "items": {
            "type": "object",
            "properties": {
                "recipient": { "type": "string" },
                "amountAtomic": { "type": "string" },
                "rationale": { "type": "string" }
            },
            "required": ["recipient", "amountAtomic"], "additionalProperties": false
        }
    });
    defs
}

fn parse_network(a: McpArgs<'_>) -> Result<ZamaNetwork, McpErr> {
    a.opt_str_raw("network").map(ZamaNetwork::parse).transpose()
        .map_err(|e| (400, e.code(), e.to_string())).map(|o| o.unwrap_or(ZamaNetwork::Sepolia))
}

fn load_journal(data_dir: &Path) -> Result<ZamaJournal, McpErr> {
    load_zama_journal_read_only(data_dir).map_err(|e| (500, e.code(), e.to_string()))
}

pub fn dispatch_zama_mcp_tool(data_dir: &Path, name: &str, args: &Value, ctx: &DomainMcpCallContext) -> Result<Value, McpErr> {
    mcp_reject_remote(ctx, format!("Zama MCP tool '{name}' is local-only and blocked on Remote MCP Bridge."))?;
    let (eff_profile, tor_proxy, caller, now, a) = (
        ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly),
        mcp_resolve_tor_proxy(ctx), mcp_caller_label(ctx), Utc::now(), McpArgs(args),
    );

    match name {
        "cloak_zama_status" => {
            let (network, journal) = (parse_network(a)?, load_journal(data_dir)?);
            let active_grants: Vec<String> = journal.agent_balance_grants.iter()
                .filter(|g| g.network == network && g.caller_label.eq_ignore_ascii_case(caller) && g.is_active_at(now))
                .map(|g| g.wrapper_address.clone()).collect();
            let pending = journal.proposals.iter().filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval).count();
            let in_flight = journal.operations.iter().filter(|o| o.phase.is_in_flight()).count();
            Ok(json!({
                "domain": "zama", "sphere": "privateFunds", "postureSupport": "privateCloudOnly",
                "securityProfile": eff_profile.as_str(), "offlineSessionEnforced": ctx.offline_session_enforced,
                "egress": evaluate_zama_egress(
                    eff_profile, ctx.offline_session_enforced,
                    tor_proxy.is_some(), tor_proxy.as_deref(), network, false,
                ),
                "deployment": reviewed_zama_deployment(network),
                "verifiedWrappers": journal.verified_wrappers.iter().filter(|w| w.network == network).collect::<Vec<_>>(),
                "pendingProposalCount": pending, "inFlightOperationCount": in_flight,
                "balanceDisclosurePolicy": "Explicit owner data-access grant required per wrapper; \
                                            decrypted balances are never returned by cloak_zama_status.",
                "activeBalanceGrantWrappersForCaller": active_grants,
                "capabilities": {
                    "canInspectPublicPolicies": true, "canPreparePaymentProposals": true,
                    "canReadDecryptedBalances": !active_grants.is_empty(), "canSignOrSend": false, "canModifyAccessPermissions": false
                }
            }))
        }
        "cloak_zama_list_activity" => {
            let journal = load_journal(data_dir)?;
            let ops: Vec<Value> = journal.operations.iter().take(a.clamped_usize("limit", 20, 1, 50)).map(|op| json!({
                "opId": op.op_id, "network": op.network, "kind": op.kind, "phase": op.phase,
                "phaseLabel": op.phase.display_label(), "assetSymbol": op.asset_symbol,
                "wrapperAddress": op.wrapper_address, "txHash": op.tx_hash, "finalizeTxHash": op.finalize_tx_hash,
                "needsReconcileOnReopen": op.needs_reconcile_on_reopen, "updatedAt": op.updated_at,
            })).collect();
            let proposals: Vec<Value> = journal.proposals.iter()
                .filter(|p| p.status == ZamaProposalStatus::PendingOwnerApproval)
                .map(|p| json!({
                    "proposalId": p.proposal_id, "network": p.network, "assetSymbol": p.asset_symbol,
                    "wrapperAddress": p.wrapper_address, "recipient": p.recipient,
                    "status": p.status, "proposedBy": p.proposed_by, "expiresAt": p.expires_at,
                })).collect();
            Ok(json!({ "domain": "zama", "operations": ops, "pendingProposals": proposals, "decryptedBalancesOmitted": true }))
        }
        "cloak_zama_read_balance_status" => {
            let network = parse_network(a)?;
            let wrapper_raw = a.opt_str_raw("wrapperAddress").ok_or_else(|| (400, "invalid_params", "missing wrapperAddress".into()))?;
            let wrapper = validate_evm_address(wrapper_raw, "wrapperAddress").map_err(|e| (400, e.code(), e.to_string()))?;
            let journal = load_journal(data_dir)?;
            let grant = journal.agent_balance_grants.iter().find(|g| {
                g.network == network && g.caller_label.eq_ignore_ascii_case(caller)
                    && g.wrapper_address.eq_ignore_ascii_case(&wrapper) && g.is_active_at(now)
            }).ok_or_else(|| (403, "balance_disclosure_grant_required", format!(
                "Revealing Zama confidential balance for {wrapper} to '{caller}' requires \
                 an explicit owner data-access grant in Private → Zama → Access."
            )))?;
            Ok(json!({
                "domain": "zama", "disclosureAuthorized": true, "grantId": grant.grant_id,
                "callerLabel": grant.caller_label, "network": network, "wrapperAddress": wrapper, "expiresAt": grant.expires_at,
                "storageBoundary": "Decrypted balances are held strictly in volatile memory while \
                                    Cloak's Zama session is unlocked and never persisted to disk."
            }))
        }
        "cloak_zama_propose_payment" => {
            let network = parse_network(a)?;
            let asset_symbol = a.opt_str("assetSymbol").filter(|s| s.len() <= 32)
                .ok_or_else(|| (400, "invalid_params", "missing or invalid assetSymbol".into()))?;
            let wrapper_raw = a.opt_str_raw("wrapperAddress").ok_or_else(|| (400, "invalid_params", "missing wrapperAddress".into()))?;
            let max_fee_wei = a.opt_str_raw("maxFeeWei").ok_or_else(|| (400, "invalid_params", "missing maxFeeWei".into()))?;
            let max_cost_micro_usd = a.opt_u64("maxCostMicroUsd").unwrap_or(0);
            let ttl_seconds = args.get("ttlSeconds").and_then(Value::as_i64).unwrap_or(600);
            let default_rat = a.opt_str_raw("rationale").unwrap_or("Confidential token transfer prepared by agent");
            let scrub = |raw: &str, max_len: usize| -> Result<String, McpErr> {
                let g = guard_untrusted_text(
                    raw,
                    DEFAULT_GUARD_MAX_BYTES.min(max_len),
                    &ctx.private_terms,
                    &ctx.private_corpus,
                );
                if !g.allowed {
                    let msg = g.findings.first().cloned().unwrap_or_else(|| {
                        "Proposal rationale blocked by Cloak disclosure/injection guard.".into()
                    });
                    return Err((400, "disclosure_guard_blocked", msg));
                }
                Ok(g.scrubbed_text)
            };

            let wrapper = validate_evm_address(wrapper_raw, "wrapperAddress").map_err(|e| (400, e.code(), e.to_string()))?;
            let existing = load_journal(data_dir)?;
            let verified = existing.verified_wrappers.iter().find(|w| {
                w.network == network && w.wrapper_address.eq_ignore_ascii_case(&wrapper)
                    && w.verification_status == ZamaWrapperVerificationStatus::VerifiedValid
            }).ok_or_else(|| (400, "wrapper_revoked_or_invalid", format!(
                "Wrapper {wrapper} is unverified or revoked in Zama's registry. \
                 Check the token wrapper in Private → Zama before proposing payments."
            )))?;
            let active_viewers = existing.decryption_grants.iter()
                .filter(|g| g.status == ZamaGrantStatus::Active && g.expires_at_unix.is_none_or(|exp| exp > now.timestamp())).count();
            let disclosure = build_zama_disclosure_summary(active_viewers, &verified.observer_policy, false);
            let (policy_epoch, _) = current_policy_epoch_and_hash(data_dir, eff_profile, ctx.offline_session_enforced, now);
            let batch_label = a.opt_str("batchLabel").map(|raw| scrub(raw, 128)).transpose()?;

            let (batch_id, items) = if let Some(arr) = args.get("payments").and_then(Value::as_array) {
                if arr.is_empty() || arr.len() > 16 {
                    return Err((400, "invalid_params", "payments batch must contain 1..=16 items.".into()));
                }
                let mut rows = Vec::with_capacity(arr.len());
                for item in arr {
                    let ia = McpArgs(item);
                    let rec = ia
                        .opt_str_raw("recipient")
                        .ok_or_else(|| (400, "invalid_params", "batch item missing recipient".into()))?;
                    let amt = ia
                        .opt_str_raw("amountAtomic")
                        .ok_or_else(|| (400, "invalid_params", "batch item missing amountAtomic".into()))?;
                    rows.push((rec.to_owned(), amt.to_owned(), scrub(ia.opt_str_raw("rationale").unwrap_or(default_rat), 1024)?));
                }
                (Some(format!("zama_batch_{}", Uuid::new_v4().simple())), rows)
            } else {
                let rec = a.opt_str_raw("recipient").ok_or_else(|| (400, "invalid_params", "missing recipient".into()))?;
                let amt = a.opt_str_raw("amountAtomic").ok_or_else(|| (400, "invalid_params", "missing amountAtomic".into()))?;
                (None, vec![(rec.to_owned(), amt.to_owned(), scrub(default_rat, 1024)?)])
            };

            let mut built = Vec::with_capacity(items.len());
            for (rec, amt, rat) in items {
                let mut prop = build_zama_agent_proposal(
                    network, asset_symbol, &wrapper, &rec, &amt, max_fee_wei, max_cost_micro_usd,
                    caller, &rat, eff_profile, ctx.offline_session_enforced, policy_epoch,
                    disclosure.clone(), ttl_seconds, now,
                ).map_err(|e| (400, e.code(), e.to_string()))?;
                prop.batch_id = batch_id.clone();
                prop.batch_label = batch_label.clone();
                built.push(prop);
            }
            let saved = TypedStore::<ZamaJournal>::new(default_zama_journal_path(data_dir)).mutate(|j| {
                for p in built.iter().rev() { j.proposals.insert(0, p.clone()); }
                j.proposals.truncate(ZAMA_MAX_PROPOSALS);
                Ok(built)
            }).map_err(|e| (500, "zama_journal_error", e.to_string()))?;
            Ok(json!({
                "domain": "zama", "status": "pendingOwnerApproval", "ownerApprovalRequired": true, "signedOrBroadcast": false,
                "batchId": batch_id, "batchLabel": batch_label, "proposal": saved.first(), "proposals": saved
            }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Zama MCP tool '{name}'."))),
    }
}
