//! Local-only read and draft-proposal MCP tools for `Private -> Coinbase` (`cloak_coinbase_*`).
//!
//! Security boundaries:
//! - Strictly local-only (`remote_safe: false` in `DOMAIN_REGISTRY` and `mcp-authz-matrix.v1.json`).
//! - Never bypasses Coinbase CLI's interactive-TTY Device Login check or accesses Keychain tokens.
//! - Live balance/preview queries require Normal Web (`PrivateCloud`) + online.
//! - Agents NEVER place orders or execute x402 payments directly; `cloak_coinbase_propose_action`
//!   stages a `PolicyEpoch`-pinned proposal for OS owner approval inside Cloak.

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};

use crate::app_platform::{DomainMcpCallContext, mcp_tool_def};
use crate::coinbase_cli::{
    CoinbaseActionKind, CoinbasePosture, inspect_coinbase_workspace, preview_coinbase_order,
    stage_coinbase_proposal, validate_spot_order, validate_x402_pay,
};
use crate::security_profile::SecurityProfile;

pub const COINBASE_MCP_READ_TOOLS: &[&str] = &[
    "cloak_coinbase_status",
    "cloak_coinbase_balances",
    "cloak_coinbase_preview_order",
];

pub const COINBASE_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_coinbase_propose_action"];

pub fn coinbase_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_coinbase_status",
            concat!(
                "Inspect installed Coinbase CLI (`@coinbase/coinbase-cli`), Device Login or ",
                "API-key session status, Coinbase agent-controls spend limits, and pending ",
                "owner-approval proposals (read-only)."
            ),
            json!({
                "env": {
                    "type": "string",
                    "description": "Optional Coinbase CLI environment (`live` or `live-<label>`)."
                },
                "includeControls": {
                    "type": "boolean",
                    "description": "When true in Normal Web online, also inspect Coinbase agent-controls limits."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_coinbase_balances",
            concat!(
                "Read live Coinbase Spot portfolio balances via the signed-in Coinbase CLI ",
                "session (requires Normal Web + online; read-only, never moves funds)."
            ),
            json!({
                "env": {
                    "type": "string",
                    "description": "Optional Coinbase CLI environment (`live` or `live-<label>`)."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_coinbase_preview_order",
            concat!(
                "Run a non-executing Coinbase Spot order preview (`coinbase orders preview`) ",
                "to inspect estimated price, fees, slippage, and spend-limit checks."
            ),
            json!({
                "productId": {
                    "type": "string",
                    "description": "Spot pair, e.g. BTC-USDC or ETH-USD."
                },
                "side": {
                    "type": "string",
                    "enum": ["BUY", "SELL"],
                    "description": "Order side."
                },
                "orderType": {
                    "type": "string",
                    "enum": ["market", "limit"],
                    "description": "Order type (default `market`)."
                },
                "quoteSize": {
                    "type": "string",
                    "description": "Quote currency size (e.g. `25.00`)."
                },
                "baseSize": {
                    "type": "string",
                    "description": "Base currency size (e.g. `0.01`)."
                },
                "limitPrice": {
                    "type": "string",
                    "description": "Limit price (required when orderType is `limit`)."
                },
                "env": {
                    "type": "string",
                    "description": "Optional Coinbase CLI environment (`live` or `live-<label>`)."
                }
            }),
            &["productId", "side"],
            true,
        ),
        mcp_tool_def(
            "cloak_coinbase_propose_action",
            concat!(
                "Stage a Coinbase Spot order or x402 USDC payment proposal for owner review ",
                "and OS-presence confirmation in Cloak Private Funds / Agent Home (never executes silently)."
            ),
            json!({
                "action": {
                    "type": "string",
                    "enum": ["spot_order", "x402_pay"],
                    "description": "Action kind: `spot_order` or `x402_pay`."
                },
                "rationale": {
                    "type": "string",
                    "description": "Short plain-English explanation shown to the owner during review."
                },
                "productId": {
                    "type": "string",
                    "description": "Spot pair (required for `spot_order`, e.g. BTC-USDC)."
                },
                "side": {
                    "type": "string",
                    "enum": ["BUY", "SELL"],
                    "description": "Order side (required for `spot_order`)."
                },
                "orderType": {
                    "type": "string",
                    "enum": ["market", "limit"],
                    "description": "Order type for `spot_order` (default `market`)."
                },
                "quoteSize": { "type": "string" },
                "baseSize": { "type": "string" },
                "limitPrice": { "type": "string" },
                "resourceUrl": {
                    "type": "string",
                    "description": "HTTPS x402 resource URL (required for `x402_pay`)."
                },
                "amountUsdc": {
                    "type": "string",
                    "description": "Optional USDC amount for `x402_pay`."
                },
                "portfolioId": {
                    "type": "string",
                    "description": "Optional Spot portfolio UUID for `x402_pay`."
                },
                "env": {
                    "type": "string",
                    "description": "Optional Coinbase CLI environment (`live` or `live-<label>`)."
                },
                "ttlSeconds": {
                    "type": "integer",
                    "minimum": 60,
                    "maximum": 3600,
                    "description": "Proposal expiry window in seconds (default 600)."
                }
            }),
            &["action", "rationale"],
            true,
        ),
    ]
}

fn str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn dispatch_coinbase_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    if ctx.is_remote {
        return Err((
            403,
            "remote_mcp_tool_forbidden",
            format!("Coinbase MCP tool '{name}' is local-only and blocked on Remote MCP Bridge."),
        ));
    }
    let posture = CoinbasePosture {
        profile: ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly),
        offline_session_enforced: ctx.offline_session_enforced,
    };
    let env_override = str_arg(args, &["env"]);
    let now = Utc::now();

    match name {
        "cloak_coinbase_status" => {
            let include_controls = args
                .get("includeControls")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let snap =
                inspect_coinbase_workspace(data_dir, env_override, posture, include_controls, now)
                    .map_err(|m| (400, "coinbase_status_failed", m))?;
            Ok(json!({
                "domain": "coinbase",
                "sphere": "privateFunds",
                "cliInstalled": snap.cli_installed,
                "cliVersion": snap.cli_version,
                "env": snap.env_name,
                "loginCommand": snap.login_command,
                "authState": snap.auth_state,
                "networkAllowed": snap.network_allowed,
                "postureBlockReason": snap.posture_block_reason,
                "agentControls": snap.agent_controls,
                "pendingProposalCount": snap.proposals.iter().filter(|p| {
                    p.status == crate::coinbase_cli::CoinbaseProposalStatus::PendingOwnerApproval
                }).count(),
                "policyEpoch": snap.policy_epoch,
                "custodyNotice": concat!(
                    "Coinbase is a custodial exchange account over direct HTTPS (Normal Web). ",
                    "Sign in interactively via `coinbase env <env> --login`; Cloak never stores API keys."
                ),
            }))
        }
        "cloak_coinbase_balances" => {
            if let Some(reason) = posture.block_reason() {
                return Err((403, "network_gate_blocked", reason.to_owned()));
            }
            let snap = inspect_coinbase_workspace(data_dir, env_override, posture, true, now)
                .map_err(|m| (400, "coinbase_balances_failed", m))?;
            if !snap.cli_installed {
                return Err((
                    503,
                    "coinbase_cli_missing",
                    "Coinbase CLI is not installed. Run `npm install -g @coinbase/coinbase-cli`."
                        .into(),
                ));
            }
            if !snap.auth_state.is_authenticated() {
                return Err((
                    401,
                    "coinbase_not_signed_in",
                    format!(
                        "Coinbase CLI is not signed in. Run `{}` in your terminal first.",
                        snap.login_command
                    ),
                ));
            }
            if let Some(err) = snap.live_error {
                return Err((502, "coinbase_balances_failed", err));
            }
            Ok(json!({
                "domain": "coinbase",
                "env": snap.env_name,
                "portfolioId": snap.portfolio_id,
                "balances": snap.balances,
                "agentControls": snap.agent_controls,
            }))
        }
        "cloak_coinbase_preview_order" => {
            let pid = str_arg(args, &["productId", "product_id"])
                .ok_or_else(|| (400, "invalid_args", "productId is required.".into()))?;
            let side = str_arg(args, &["side"])
                .ok_or_else(|| (400, "invalid_args", "side is required.".into()))?;
            let order_type = str_arg(args, &["orderType", "order_type"]).unwrap_or("market");
            let action = validate_spot_order(
                pid,
                side,
                order_type,
                str_arg(args, &["quoteSize", "quote_size"]),
                str_arg(args, &["baseSize", "base_size"]),
                str_arg(args, &["limitPrice", "limit_price"]),
            )
            .map_err(|m| (400, "invalid_order", m))?;
            let snap = inspect_coinbase_workspace(data_dir, env_override, posture, false, now)
                .map_err(|m| (400, "coinbase_status_failed", m))?;
            let preview = preview_coinbase_order(&snap.env_name, posture, &action)
                .map_err(|m| (400, "coinbase_preview_failed", m))?;
            Ok(json!({
                "domain": "coinbase",
                "env": snap.env_name,
                "preview": preview,
                "executed": false,
            }))
        }
        "cloak_coinbase_propose_action" => {
            let kind = str_arg(args, &["action"])
                .ok_or_else(|| (400, "invalid_args", "action is required.".into()))?;
            let rationale = str_arg(args, &["rationale"])
                .ok_or_else(|| (400, "invalid_args", "rationale is required.".into()))?;
            let ttl_seconds = args
                .get("ttlSeconds")
                .and_then(Value::as_u64)
                .unwrap_or(600);
            let action = match kind {
                "spot_order" => {
                    let pid = str_arg(args, &["productId", "product_id"]).ok_or_else(|| {
                        (
                            400,
                            "invalid_args",
                            "productId is required for spot_order.".into(),
                        )
                    })?;
                    let side = str_arg(args, &["side"]).ok_or_else(|| {
                        (
                            400,
                            "invalid_args",
                            "side is required for spot_order.".into(),
                        )
                    })?;
                    let order_type =
                        str_arg(args, &["orderType", "order_type"]).unwrap_or("market");
                    validate_spot_order(
                        pid,
                        side,
                        order_type,
                        str_arg(args, &["quoteSize", "quote_size"]),
                        str_arg(args, &["baseSize", "base_size"]),
                        str_arg(args, &["limitPrice", "limit_price"]),
                    )
                    .map_err(|m| (400, "invalid_order", m))?
                }
                "x402_pay" => {
                    let url = str_arg(args, &["resourceUrl", "resource_url"]).ok_or_else(|| {
                        (
                            400,
                            "invalid_args",
                            "resourceUrl is required for x402_pay.".into(),
                        )
                    })?;
                    validate_x402_pay(
                        url,
                        str_arg(args, &["amountUsdc", "amount_usdc"]),
                        str_arg(args, &["portfolioId", "portfolio_id"]),
                    )
                    .map_err(|m| (400, "invalid_x402_pay", m))?
                }
                other => {
                    return Err((
                        400,
                        "invalid_action",
                        format!("Unsupported action '{other}'. Use 'spot_order' or 'x402_pay'."),
                    ));
                }
            };

            let snap = inspect_coinbase_workspace(data_dir, env_override, posture, false, now)
                .map_err(|m| (400, "coinbase_status_failed", m))?;
            let preview_summary = if matches!(action, CoinbaseActionKind::SpotOrder { .. })
                && snap.auth_state.is_authenticated()
                && posture.network_allowed()
            {
                preview_coinbase_order(&snap.env_name, posture, &action)
                    .ok()
                    .map(|p| {
                        format!(
                            "Est. total {} · fee {}",
                            p.order_total.as_deref().unwrap_or("n/a"),
                            p.commission_total.as_deref().unwrap_or("n/a"),
                        )
                    })
            } else {
                None
            };
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");
            let prop = stage_coinbase_proposal(
                data_dir,
                Some(&snap.env_name),
                posture,
                action,
                rationale,
                preview_summary,
                caller,
                ttl_seconds,
                now,
            )
            .map_err(|m| (400, "coinbase_stage_failed", m))?;
            Ok(json!({
                "status": "staged_for_review",
                "proposalId": prop.proposal_id,
                "env": prop.env_name,
                "title": prop.action.title(),
                "summary": prop.action.summary(),
                "previewSummary": prop.preview_summary,
                "expiresAt": prop.expires_at.to_rfc3339(),
                "policyEpoch": prop.policy_epoch,
                "message": "Staged in Cloak Private -> Coinbase and Agent Home for owner approval. Nothing was executed.",
            }))
        }
        other => Err((
            404,
            "unknown_coinbase_tool",
            format!("Unknown Coinbase MCP tool '{other}'."),
        )),
    }
}
