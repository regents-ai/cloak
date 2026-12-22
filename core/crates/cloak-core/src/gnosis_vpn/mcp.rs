//! Local-only read and draft-proposal MCP tools for `Private → Gnosis VPN`.
//!
//! Security boundary:
//! - Strictly local-only (`remote_safe: false` in `DOMAIN_REGISTRY` and `mcp-authz-matrix.v1.json`).
//! - Agents can inspect binary verification, live mixnet status, exit destinations, and Gnosis
//!   Safe / HOPR funding readiness, or draft a destination switch / disconnect proposal for
//!   native owner approval in Cloak.
//! - Agents NEVER directly connect, disconnect, start/stop daemons, pin binaries, or spend Safe funds.

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};

use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, guard_untrusted_text, mcp_tool_def,
};
use crate::gnosis_vpn::policy::{
    GnosisVpnActionKind, GnosisVpnPostureInput, GnosisVpnProposalCreateRequest,
    GnosisVpnRuntimeEnv, create_agent_proposal, inspect_gnosis_vpn_status_with_runner,
};
use crate::gnosis_vpn::protocol::VerifiedProcessCtlRunner;
use crate::gnosis_vpn::verify::{
    DEFAULT_SOCKET_PATH, current_platform_label, standard_install_dirs,
};
use crate::security_profile::SecurityProfile;

pub const GNOSIS_VPN_MCP_READ_TOOLS: &[&str] = &[
    "cloak_gnosis_vpn_status",
    "cloak_gnosis_vpn_destinations",
    "cloak_gnosis_vpn_funding",
];

pub const GNOSIS_VPN_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_gnosis_vpn_propose_switch"];

pub fn gnosis_vpn_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_gnosis_vpn_status",
            concat!(
                "Inspect Gnosis VPN verified binary status, daemon reachability, ownership ",
                "conflicts (InUseByOtherUser), active HOPR mixnet connection, and Cloak Tor vs. ",
                "Mixnet posture (read-only; never changes system routing)."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_gnosis_vpn_destinations",
            concat!(
                "List discovered and configured Gnosis VPN HOPR mixnet exit nodes with route ",
                "health, hop count, country, quick-probe RTT, and slot availability (read-only)."
            ),
            json!({
                "query": {
                    "type": "string",
                    "description": "Optional substring filter matching exit ID, name, country, or address."
                },
                "country": {
                    "type": "string",
                    "description": "Optional 2-letter country filter (e.g. DE, CH)."
                },
                "readyOnly": {
                    "type": "boolean",
                    "description": "When true, return only ready/routable exit nodes."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 200,
                    "description": "Maximum exit nodes to return (default 50)."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_gnosis_vpn_funding",
            concat!(
                "Inspect Gnosis Chain (chainId 100) Safe and HOPR node funding readiness ",
                "(xDai gas, Safe wxHOPR, PIX pool balance, outbound channels). Read-only; never spends funds."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_gnosis_vpn_propose_switch",
            concat!(
                "Draft a proposal for the owner to connect/switch to a Gnosis VPN HOPR exit node ",
                "or disconnect the tunnel. Draft-only; owner approves execution in Cloak."
            ),
            json!({
                "action": {
                    "type": "string",
                    "enum": ["connect", "disconnect"],
                    "description": "Proposed state transition: connect (default) or disconnect."
                },
                "destinationId": {
                    "type": "string",
                    "description": "Target HOPR exit destination ID (required when action is connect)."
                },
                "rationale": {
                    "type": "string",
                    "description": "Short plain-English reason shown to the owner during review."
                },
                "ttlSeconds": {
                    "type": "integer",
                    "minimum": 60,
                    "maximum": 3600,
                    "description": "Proposal expiry window in seconds (default 600)."
                }
            }),
            &["rationale"],
            true,
        ),
    ]
}

pub fn dispatch_gnosis_vpn_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let runner = VerifiedProcessCtlRunner;
    let dirs = standard_install_dirs();
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &dirs,
        socket_path: Path::new(DEFAULT_SOCKET_PATH),
        platform: current_platform_label(),
        runner: &runner,
    };
    dispatch_gnosis_vpn_mcp_tool_with_runner(data_dir, name, args, ctx, env)
}

pub fn dispatch_gnosis_vpn_mcp_tool_with_runner(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
    env: GnosisVpnRuntimeEnv<'_>,
) -> Result<Value, (u16, &'static str, String)> {
    if ctx.is_remote {
        return Err((
            403,
            "remote_mcp_tool_forbidden",
            format!("Gnosis VPN MCP tool '{name}' is local-only and blocked on Remote MCP Bridge."),
        ));
    }
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let tor_running = ctx.tor_socks_unix_path.is_some() || ctx.tor_socks_port.is_some();
    let posture_in = GnosisVpnPostureInput {
        profile: eff_profile,
        offline_session_enforced: ctx.offline_session_enforced,
        cloak_tor_running: tor_running,
    };
    let now = Utc::now();

    match name {
        "cloak_gnosis_vpn_status" => {
            let snap = inspect_gnosis_vpn_status_with_runner(data_dir, posture_in, env, now)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            Ok(json!({
                "domain": "gnosis_vpn",
                "sphere": "privateFunds",
                "revision": snap.revision,
                "policyEpoch": snap.policy_epoch,
                "posture": snap.posture,
                "verification": snap.verification,
                "daemon": {
                    "reachability": snap.daemon.reachability,
                    "serviceErrorCode": snap.daemon.service_error_code,
                    "message": snap.daemon.message,
                    "daemonInfo": snap.daemon.daemon_info,
                    "runMode": snap.daemon.run_mode,
                    "hoprStatus": snap.daemon.hopr_status,
                    "mode": snap.daemon.mode,
                    "connection": snap.daemon.connection,
                    "destinationCount": snap.daemon.destinations.len(),
                    "otherVpns": snap.daemon.other_vpns,
                },
                "pendingProposalCount": snap.proposals.len(),
                "torVsMixnet": snap.tor_vs_mixnet,
                "boundaryNotice": snap.boundary_notice,
                "capabilities": {
                    "canInspectStatus": true,
                    "canListDestinations": true,
                    "canInspectFunding": true,
                    "canProposeDestinationSwitch": true,
                    "canConnectOrDisconnectDirectly": false,
                    "canSpendSafeFunds": false,
                }
            }))
        }
        "cloak_gnosis_vpn_destinations" => {
            let snap = inspect_gnosis_vpn_status_with_runner(data_dir, posture_in, env, now)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let country = args
                .get("country")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty());
            let ready_only = args
                .get("readyOnly")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;

            let total = snap.daemon.destinations.len();
            let filtered: Vec<_> = snap
                .daemon
                .destinations
                .into_iter()
                .filter(|d| !ready_only || d.ready_to_connect)
                .filter(|d| {
                    country.as_ref().is_none_or(|c| {
                        d.country
                            .as_deref()
                            .is_some_and(|dc| dc.eq_ignore_ascii_case(c))
                    })
                })
                .filter(|d| {
                    query.as_ref().is_none_or(|q| {
                        d.id.to_ascii_lowercase().contains(q)
                            || d.display_name.to_ascii_lowercase().contains(q)
                            || d.address.to_ascii_lowercase().contains(q)
                            || d.country
                                .as_deref()
                                .is_some_and(|c| c.to_ascii_lowercase().contains(q))
                    })
                })
                .take(limit)
                .collect();

            Ok(json!({
                "reachability": snap.daemon.reachability,
                "activeDestination": snap.daemon.connection.destination_id,
                "totalCount": total,
                "returnedCount": filtered.len(),
                "destinations": filtered,
            }))
        }
        "cloak_gnosis_vpn_funding" => {
            let snap = inspect_gnosis_vpn_status_with_runner(data_dir, posture_in, env, now)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            Ok(json!({
                "reachability": snap.daemon.reachability,
                "funding": snap.daemon.funding,
                "safeVaultIntegration": {
                    "sphere": "privateFunds",
                    "rail": "privacyPools",
                    "safeVersion": "1.4.1",
                    "note": "Review and sign any Gnosis Safe funding transaction explicitly in Cloak Private Funds."
                }
            }))
        }
        "cloak_gnosis_vpn_propose_switch" => {
            let action_str = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("connect")
                .trim()
                .to_ascii_lowercase();
            let action = match action_str.as_str() {
                "connect" | "switch" => GnosisVpnActionKind::Connect,
                "disconnect" => GnosisVpnActionKind::Disconnect,
                _ => {
                    return Err((
                        400,
                        "invalid_action",
                        "action must be 'connect' or 'disconnect'.".into(),
                    ));
                }
            };
            let dest = args
                .get("destinationId")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let rationale = args
                .get("rationale")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let verdict = guard_untrusted_text(
                rationale,
                DEFAULT_GUARD_MAX_BYTES,
                &ctx.private_terms,
                &ctx.private_corpus,
            );
            if !verdict.allowed || verdict.disclosure_blocked {
                return Err((
                    400,
                    "disclosure_blocked",
                    "Proposal rationale contains sensitive text and was blocked.".into(),
                ));
            }
            let ttl = args
                .get("ttlSeconds")
                .and_then(Value::as_i64)
                .unwrap_or(600);
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");
            let prop = create_agent_proposal(
                data_dir,
                GnosisVpnProposalCreateRequest {
                    action,
                    destination_id: dest,
                    proposed_by: caller,
                    rationale,
                    profile: eff_profile,
                    offline_session_enforced: ctx.offline_session_enforced,
                    ttl_seconds: ttl,
                },
                now,
            )
            .map_err(|e| (400, e.code(), e.to_string()))?;

            Ok(json!({
                "status": "pending_owner_approval",
                "proposal": prop,
                "nextStep": "Owner must review and approve this transition inside Cloak Private -> Gnosis VPN."
            }))
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Gnosis VPN MCP tool: {name}"),
        )),
    }
}
