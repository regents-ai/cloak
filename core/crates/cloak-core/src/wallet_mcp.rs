//! Local-only read and propose-only MCP tools for `Private Funds` (`cloak_wallet_*`).
//!
//! Security boundaries:
//! 1. Zero secret material ever crosses MCP (never returns seeds, private keys, viewing keys,
//!    nullifiers, note secrets, or raw ZK witnesses).
//! 2. `cloak_wallet_propose_private_pay` ONLY stages a `PendingOwnerApproval` reservation in
//!    `ShieldedGrantLedger` (always `host_owner_approved: false`) with host-derived
//!    `GuardrailInput` and `ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly`.
//! 3. Strictly local-only (`remote_safe: false` in `DOMAIN_REGISTRY` and `mcp-authz-matrix.v1.json`).

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, guard_untrusted_text, mcp_tool_def,
};
use crate::privacy_guardrails::{GuardrailAction, GuardrailInput, PersonaAddress};
use crate::security_profile::SecurityProfile;
use crate::task_grant::{
    GrantDecision, ReceiptVisibilityPolicy, ShieldedGrantLedger, ShieldedReservationStatus,
    ShieldedSpendRequest,
};

pub const WALLET_MCP_READ_TOOLS: &[&str] =
    &["cloak_wallet_capabilities", "cloak_wallet_list_proposals"];
pub const WALLET_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_wallet_propose_private_pay"];

pub fn wallet_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_wallet_capabilities",
            concat!(
                "Inspect Cloak Private Funds rails, supported networks, Tor posture, active ",
                "shielded grant count, and pending owner proposals (read-only; zero keys or balances)."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_wallet_list_proposals",
            concat!(
                "List pending or resolved shielded private-payment proposals from the host ",
                "ShieldedGrantLedger (zero keys, viewing keys, note secrets, or pool balances)."
            ),
            json!({
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 50,
                    "description": "Maximum number of proposals to return (default 20)."
                },
                "includeResolved": {
                    "type": "boolean",
                    "description": "Include already settled or released proposals (default false)."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_wallet_propose_private_pay",
            concat!(
                "Stage a private-payment proposal in Cloak's Proposals Inbox for human Owner ",
                "Presence & Clear-Sign approval (propose-only; NEVER signs, broadcasts, or ",
                "reads wallet keys, viewing keys, or note witnesses)."
            ),
            json!({
                "grantId": {
                    "type": "string",
                    "description": "UUID of an active owner-created ShieldedAuthorityScope."
                },
                "merchantId": {
                    "type": "string",
                    "description": "Target merchant or AI provider identifier (1..=128 chars)."
                },
                "assetSymbol": {
                    "type": "string",
                    "description": "Asset symbol permitted by the scope (e.g. USDC or ETH)."
                },
                "amountAtomic": {
                    "type": "string",
                    "description": "Positive base-10 integer amount in atomic units (u128)."
                },
                "planSha256": {
                    "type": "string",
                    "description": "Canonical 16..=128 ASCII hex digest binding the payment plan."
                },
                "recipientAddress": {
                    "type": "string",
                    "description": "Optional EVM destination checked against host anti-linkability rules."
                },
                "requestedReceiptVisibility": {
                    "type": "string",
                    "enum": ["privateLocalEncryptedOnly", "merchantScopedRedacted"],
                    "description": "Receipt visibility (public stream is always blocked)."
                },
                "rationale": {
                    "type": "string",
                    "description": "Optional short note validated by Cloak's disclosure guard."
                }
            }),
            &[
                "grantId",
                "merchantId",
                "assetSymbol",
                "amountAtomic",
                "planSha256",
            ],
            true,
        ),
    ]
}

fn guard_text_field(
    raw: &str,
    ctx: &DomainMcpCallContext,
) -> Result<(), (u16, &'static str, String)> {
    let verdict = guard_untrusted_text(
        raw,
        DEFAULT_GUARD_MAX_BYTES,
        &ctx.private_terms,
        &ctx.private_corpus,
    );
    if !verdict.allowed {
        return Err((
            400,
            "disclosure_guard_blocked",
            verdict
                .findings
                .first()
                .cloned()
                .unwrap_or_else(|| "Input blocked by Cloak disclosure guard.".into()),
        ));
    }
    Ok(())
}

fn ledger_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("wallet").join("shielded-grants.json")
}

pub fn dispatch_wallet_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    if ctx.is_remote {
        return Err((
            403,
            "remote_mcp_tool_forbidden",
            format!("Private Funds MCP tool '{name}' is local-only and blocked over Remote MCP."),
        ));
    }
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let path = ledger_path(data_dir);
    let tor_ready = ctx.tor_socks_port.is_some()
        || ctx
            .tor_socks_unix_path
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

    match name {
        "cloak_wallet_capabilities" => {
            let (active_scopes, pending_proposals, ledger_corrupt) =
                ShieldedGrantLedger::read_only_counts(&path);
            let blockers: Vec<&'static str> = [
                ctx.offline_session_enforced
                    .then_some("strict_offline_session"),
                (eff_profile == SecurityProfile::LocalOnly).then_some("local_only_profile"),
                ledger_corrupt.then_some("shielded_grant_ledger_corrupt"),
                (active_scopes == 0).then_some("no_shielded_grant_scope"),
            ]
            .into_iter()
            .flatten()
            .collect();
            Ok(json!({
                "domain": "private_funds",
                "sphere": "privateFunds",
                "mode": "propose_only_owner_presence",
                "rails": [
                    "privacy-pools-v2-base-usdc",
                    "privacy-pools-v2-eth",
                    "railgun-sepolia",
                    "zcash-orchard-testnet-beta"
                ],
                "railPosture": {
                    "privacyPoolsV2": "live_tor_required",
                    "railgunMainnet": "audit_locked_preview_only",
                    "railgunSepolia": "testnet_live",
                    "zcashMainnet": "audit_locked_testnet_beta_only",
                    "leanPcs": "experimental_non_zk_lab_only"
                },
                "zeroSecretBoundary": true,
                "publicStreamForbidden": true,
                "readiness": {
                    "canPropose": blockers.is_empty(),
                    "securityProfile": eff_profile.as_str(),
                    "offlineSessionEnforced": ctx.offline_session_enforced,
                    "torReachable": tor_ready,
                    "activeGrantScopes": active_scopes,
                    "pendingOwnerProposals": pending_proposals,
                    "blockers": blockers,
                },
                "capabilities": {
                    "canInspectCapabilities": true,
                    "canListSanitizedProposals": true,
                    "canProposePrivatePay": true,
                    "canReadKeysOrBalances": false,
                    "canSignOrBroadcast": false
                }
            }))
        }
        "cloak_wallet_list_proposals" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 50) as usize;
            let include_resolved = args
                .get("includeResolved")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let rows = if include_resolved {
                let raw = crate::app_platform::read_bounded_json::<Value>(
                    &path,
                    DEFAULT_GUARD_MAX_BYTES as u64 * 64,
                )
                .ok()
                .flatten();
                raw.and_then(|v| v.get("reservations").cloned())
                    .and_then(|v| {
                        serde_json::from_value::<Vec<crate::task_grant::ShieldedReservation>>(v)
                            .ok()
                    })
                    .unwrap_or_default()
            } else {
                ShieldedGrantLedger::read_only_pending_proposals(&path)
            };
            let items: Vec<Value> = rows
                .into_iter()
                .filter(|r| {
                    include_resolved || r.status == ShieldedReservationStatus::PendingOwnerApproval
                })
                .take(limit)
                .map(|r| {
                    json!({
                        "reservationId": r.reservation_id,
                        "grantId": r.grant_id,
                        "callerLabel": r.caller_label,
                        "merchantId": r.merchant_id,
                        "assetSymbol": r.asset_symbol,
                        "amountAtomic": r.amount_atomic.to_string(),
                        "planSha256": r.plan_sha256,
                        "visibility": r.visibility,
                        "status": r.status,
                        "receiptRef": r.receipt_ref,
                        "createdAt": r.created_at.to_rfc3339(),
                        "updatedAt": r.updated_at.to_rfc3339(),
                    })
                })
                .collect();
            Ok(json!({
                "domain": "private_funds",
                "zeroSecretBoundary": true,
                "count": items.len(),
                "proposals": items,
            }))
        }
        "cloak_wallet_propose_private_pay" => {
            if ctx.offline_session_enforced || eff_profile == SecurityProfile::LocalOnly {
                return Err((
                    403,
                    "network_gate_blocked",
                    "Private payment proposals require Anon only (Tor) or All modes with Offline \
                     Session off."
                        .into(),
                ));
            }
            let grant_str = args
                .get("grantId")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_request", "Missing grantId UUID.".into()))?;
            let grant_id = Uuid::parse_str(grant_str.trim())
                .map_err(|_| (400, "invalid_request", "Invalid grantId UUID.".into()))?;
            let merchant_id = args
                .get("merchantId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| (400, "invalid_request", "Missing merchantId.".into()))?;
            guard_text_field(merchant_id, ctx)?;
            if let Some(rationale) = args.get("rationale").and_then(Value::as_str) {
                guard_text_field(rationale, ctx)?;
            }
            let asset_symbol = args
                .get("assetSymbol")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| (400, "invalid_request", "Missing assetSymbol.".into()))?;
            let amount_str = args
                .get("amountAtomic")
                .and_then(Value::as_str)
                .map(str::trim)
                .ok_or_else(|| {
                    (
                        400,
                        "invalid_request",
                        "Missing amountAtomic string.".into(),
                    )
                })?;
            let amount_atomic = amount_str
                .parse::<u128>()
                .ok()
                .filter(|&v| v > 0)
                .ok_or_else(|| {
                    (
                        400,
                        "invalid_request",
                        "amountAtomic must be a positive base-10 u128 string.".into(),
                    )
                })?;
            let plan_sha256 = args
                .get("planSha256")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_request", "Missing planSha256.".into()))?
                .to_owned();
            let recipient_address = args
                .get("recipientAddress")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let visibility = match args
                .get("requestedReceiptVisibility")
                .and_then(Value::as_str)
            {
                None | Some("privateLocalEncryptedOnly") => {
                    ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly
                }
                Some("merchantScopedRedacted") => ReceiptVisibilityPolicy::MerchantScopedRedacted,
                Some(_) => {
                    return Err((
                        403,
                        "private_receipt_public_stream_forbidden",
                        "Private-rail receipts may never flow into a public payment stream.".into(),
                    ));
                }
            };
            let mut known_personas = Vec::new();
            if let Ok(raw) = std::fs::read(data_dir.join("taskmarket").join("config.json"))
                && let Ok(v) = serde_json::from_slice::<Value>(&raw)
                && let Some(addr) = v
                    .pointer("/wallet/walletAddress")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            {
                known_personas.push(PersonaAddress {
                    label: "Taskmarket · Base".into(),
                    address: addr.into(),
                });
            }
            let sym = asset_symbol.to_ascii_uppercase();
            let decimals = if matches!(sym.as_str(), "USDC" | "USDT") {
                1e6
            } else {
                1e18
            };
            let guard_input = GuardrailInput {
                action: GuardrailAction::FundAi,
                token_symbol: sym,
                amount: (amount_atomic as f64) / decimals,
                available_balance: None,
                recipient_address,
                own_deposit_address: None,
                known_personas,
                own_deposits: vec![],
                recent_exits: vec![],
                pool_buckets: vec![],
                current_pool_leaves: None,
                uses_relayer: true,
                via_tor: tor_ready || eff_profile.enforces_tor_and_cover(),
                cross_wallet_gas_sponsor: None,
                now_unix: Utc::now().timestamp(),
            };
            let req = ShieldedSpendRequest {
                merchant_id: merchant_id.to_owned(),
                asset_symbol: asset_symbol.to_owned(),
                amount_atomic,
                host_owner_approved: false,
                requests_note_secret_or_witness: false,
                requested_receipt_visibility: visibility,
            };
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");
            match ShieldedGrantLedger::with_locked(path, |l| {
                l.propose_or_reserve(
                    grant_id,
                    caller,
                    &req,
                    plan_sha256,
                    Some(&guard_input),
                    false,
                    Utc::now(),
                )
            }) {
                Ok(Ok(receipt)) => Ok(json!({
                    "ok": true,
                    "domain": "private_funds",
                    "nextStep": "Owner must verify in Cloak Proposals Inbox and Clear-Sign in Private Funds.",
                    "receipt": receipt,
                })),
                Ok(Err(GrantDecision::Denied { code, reason })) => {
                    Err((403, "private_pay_denied", format!("{code}: {reason}")))
                }
                Ok(Err(GrantDecision::Allowed)) => Err((
                    500,
                    "internal_error",
                    "Unexpected shielded grant state.".into(),
                )),
                Err(e) => Err((500, "ledger_lock_failed", e)),
            }
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Private Funds MCP tool '{name}'."),
        )),
    }
}
