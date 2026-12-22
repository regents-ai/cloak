//! Narrowly scoped, PermissionCenter-gated `cloak_imd_*` MCP tools (PR 1–2:
//! public/cached read inspection + local disclosure-checked request drafting only;
//! zero signing, zero payment, zero owner-control authority).

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};

use crate::imd::client::ImdClientError;
use crate::imd::models::{ImdRoute, parse_imd_lookup};
use crate::imd::paid_flow::{
    CreateImdProposalParams, ImdPaidController, ImdPaidFlowError, ImdProposalStore,
    ReqwestImdPaidTransport,
};
use crate::imd::{ImdController, ImdPolicyInput};
use crate::security_profile::SecurityProfile;
use crate::storage::SecretStore;

// `cloak_imd_reconcile_order` is intentionally excluded (local-only): it returns private
// payer/txHash/amount details and unseals local bearer secrets to update `imd/journal.json`.
pub const REMOTE_MCP_IMD_READ_TOOLS: &[&str] = &[
    "cloak_imd_status",
    "cloak_imd_list_workers",
    "cloak_imd_get_worker",
    "cloak_imd_list_activity",
    "cloak_imd_get_work_detail",
];

pub const REMOTE_MCP_IMD_PROPOSE_TOOLS: &[&str] =
    &["cloak_imd_draft_request", "cloak_imd_propose_request"];

pub fn imd_mcp_tool_definitions() -> Vec<Value> {
    use crate::integration_kit::{McpProp as P, McpToolSpec as S, build_mcp_tools};
    const KINDS: &[&str] = &["report", "website", "research_goal"];
    const LIM: &[P] = &[P::int_range("limit", 1, 50, None)];
    build_mcp_tools(&[
        S::strict(
            "cloak_imd_status",
            "Read IMD capability posture, watchlist counts, cached routes, and guided \
             human/agent action graph (zero keys or financial secrets).",
            &[],
            &[],
        ),
        S::strict("cloak_imd_list_workers", "Read cached or public IMD swarm worker summary (respects Offline/LocalOnly).", LIM, &[]),
        S::strict(
            "cloak_imd_get_worker",
            "Inspect one IMD worker seat by numeric seat ID (e.g. 17) or a public 0x wallet address to see its owned Seat NFTs.",
            &[P::str_plain("seatId")],
            &["seatId"],
        ),
        S::strict("cloak_imd_list_activity", "Read cached or public recent IMD jobs summary (respects Offline/LocalOnly).", LIM, &[]),
        S::strict(
            "cloak_imd_get_work_detail",
            "Inspect one public IMD job or goal by UUID or canonical explorer.imd.fun URL.",
            &[P::str_plain("target")],
            &["target"],
        ),
        S::strict(
            "cloak_imd_draft_request",
            "Run local Two-Way Disclosure Firewall on a candidate IMD brief. Cannot sign or spend.",
            &[
                P::enum_str("outputKind", KINDS, None),
                P::str_len("brief", Some(1), Some(8000)),
                P::str_len("publicSourceUrl", None, Some(512)),
            ],
            &["outputKind", "brief"],
        ),
        S::strict(
            "cloak_imd_propose_request",
            "Stage a disclosure-checked IMD request proposal for human GUI review. Cannot sign or spend.",
            &[
                P::enum_str("outputKind", KINDS, None),
                P::str_len("brief", Some(1), Some(8000)),
                P::str_len("publicSourceUrl", None, Some(512)),
                P::int_range("requestedGoalSteps", 1, 8, None),
                P::bool_plain("allowPurchasedChildJobs"),
            ],
            &["outputKind", "brief"],
        ),
        S::strict(
            "cloak_imd_reconcile_order",
            "Reconcile an existing IMD paid operation by operationId without creating or signing anything.",
            &[P::str_len("operationId", Some(1), Some(128))],
            &["operationId"],
        ),
    ])
}

pub struct ImdMcpContext<'a> {
    pub data_dir: &'a Path,
    pub security_profile: SecurityProfile,
    pub offline: bool,
    pub via_tor: bool,
    pub tor_proxy: Option<&'a str>,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
}

async fn read_route(
    route: &ImdRoute,
    policy: &ImdPolicyInput,
    ctx: &ImdMcpContext<'_>,
    limit: Option<usize>,
) -> Result<Value, (u16, &'static str, String)> {
    let reply = ImdController::inspect_or_cached(ctx.data_dir, route, policy, None)
        .await
        .map_err(|e| {
            let st = if matches!(e, ImdClientError::Blocked(_)) {
                403
            } else {
                400
            };
            (st, e.code(), e.to_string())
        })?;
    let mut page = reply.page;
    if let Some(lim) = limit {
        for sec in &mut page.sections {
            sec.rows.truncate(lim);
        }
    }
    let notice =
        "Untrusted public IMD data — ownership, admission, payment, and finality are not verified.";
    let mut obj = json!({
        "untrustedDataNotice": notice,
        "fromCache": reply.from_cache,
        "asOf": reply.as_of,
        "summary": reply.summary,
        "page": page,
    });
    if let Some(lim) = limit {
        obj["limit"] = json!(lim);
    }
    Ok(obj)
}

pub async fn dispatch_imd_mcp_tool(
    name: &str,
    args: &Value,
    ctx: &ImdMcpContext<'_>,
) -> Result<Value, (u16, &'static str, String)> {
    let policy = ImdPolicyInput {
        security_profile: ctx.security_profile,
        offline_session_enforced: ctx.offline,
        via_tor: ctx.via_tor,
        tor_socks_proxy: ctx.tor_proxy.map(str::to_string),
    };
    match name {
        "cloak_imd_status" => {
            let state = ImdController::load_state(ctx.data_dir, &policy);
            let graph = ImdController::build_action_graph(ctx.data_dir, &policy);
            let notice = concat!(
                "Untrusted public IMD metadata + local readiness flags; agents can draft and ",
                "propose requests, while only the human can approve quotes or sign payments via Touch ID."
            );
            Ok(json!({
                "untrustedDataNotice": notice,
                "capabilities": state.capabilities,
                "watchlistCount": state.watched_count,
                "watchedWalletsCount": graph.watched_wallets_count,
                "watchedSeatsCount": graph.watched_seats_count,
                "cachedRoutes": state.cached_routes,
                "actionGraph": graph,
            }))
        }
        "cloak_imd_list_workers" => {
            let lim = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(25)
                .clamp(1, 50) as usize;
            read_route(&ImdRoute::Workers, &policy, ctx, Some(lim)).await
        }
        "cloak_imd_get_worker" => {
            let raw = args.get("seatId").and_then(Value::as_str).unwrap_or("");
            let Some(route @ (ImdRoute::Worker(_) | ImdRoute::Wallet(_))) = parse_imd_lookup(raw)
            else {
                return Err((
                    400,
                    "invalid_seat_id",
                    "Supply a valid numeric seatId (e.g. 17) or 42-char 0x wallet address.".into(),
                ));
            };
            read_route(&route, &policy, ctx, None).await
        }
        "cloak_imd_list_activity" => {
            let lim = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 50) as usize;
            read_route(&ImdRoute::Activity, &policy, ctx, Some(lim)).await
        }
        "cloak_imd_get_work_detail" => {
            let raw = args.get("target").and_then(Value::as_str).unwrap_or("");
            let Some(route @ (ImdRoute::Job(_) | ImdRoute::Goal(_))) = parse_imd_lookup(raw) else {
                return Err((
                    400,
                    "invalid_target",
                    "Supply a valid IMD job/goal UUID or URL.".into(),
                ));
            };
            read_route(&route, &policy, ctx, None).await
        }
        "cloak_imd_draft_request" => {
            let kind = args.get("outputKind").and_then(Value::as_str).unwrap_or("");
            let brief = args.get("brief").and_then(Value::as_str).unwrap_or("");
            let source = args.get("publicSourceUrl").and_then(Value::as_str);
            let check = ImdController::check_draft_disclosure(
                kind,
                brief,
                source,
                ctx.private_terms,
                ctx.private_corpus,
            )
            .map_err(|msg| (400, "invalid_draft", msg))?;
            if !check.disclosure_scan.passed {
                return Err((
                    403,
                    "disclosure_blocked",
                    format!(
                        "Blocked by Two-Way Disclosure Firewall ({} finding(s)): {}",
                        check.disclosure_scan.findings.len(),
                        check.disclosure_scan.findings.join("; ")
                    ),
                ));
            }
            Ok(
                json!({ "state": "draft_checked_only", "submitted": false, "signed": false, "check": check }),
            )
        }
        "cloak_imd_propose_request" => {
            let kind = args.get("outputKind").and_then(Value::as_str).unwrap_or("");
            let brief = args.get("brief").and_then(Value::as_str).unwrap_or("");
            let source = args.get("publicSourceUrl").and_then(Value::as_str);
            let steps = args
                .get("requestedGoalSteps")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let allow_child = args
                .get("allowPurchasedChildJobs")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let proposal = ImdProposalStore::create_proposal(
                ctx.data_dir,
                &CreateImdProposalParams {
                    output_kind: kind,
                    brief,
                    public_source_url: source,
                    requested_goal_steps: steps,
                    allow_purchased_child_jobs: allow_child,
                    private_terms: ctx.private_terms,
                    private_corpus: ctx.private_corpus,
                },
            )
            .map_err(|e| match e {
                ImdPaidFlowError::DisclosureBlocked { .. } => {
                    (403, "disclosure_blocked", e.to_string())
                }
                ImdPaidFlowError::UnsupportedInV1(_) => (400, "unsupported_in_v1", e.to_string()),
                other => (400, "invalid_proposal", other.to_string()),
            })?;
            Ok(json!({
                "state": "proposed_for_human_approval",
                "submitted": false,
                "signed": false,
                "proposal": proposal,
            }))
        }
        "cloak_imd_reconcile_order" => {
            let op_id = args
                .get("operationId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    (
                        400,
                        "invalid_operation_id",
                        "Supply a valid operationId.".into(),
                    )
                })?;
            let net = policy.to_network_policy();
            let transport =
                ReqwestImdPaidTransport::new(net.via_tor, policy.tor_socks_proxy.clone()).map_err(
                    |e| {
                        let st = if matches!(e, ImdPaidFlowError::Blocked(_)) {
                            403
                        } else {
                            400
                        };
                        (st, "imd_blocked", e.to_string())
                    },
                )?;
            let store = SecretStore::new(ctx.data_dir);
            let entry = ImdPaidController::reconcile_operation_remote(
                ctx.data_dir,
                &store,
                &transport,
                op_id,
                &net,
                || net.clone(),
                Utc::now(),
            )
            .await
            .map_err(|e| {
                let (st, code) = match e {
                    ImdPaidFlowError::Blocked(_) => (403, "imd_blocked"),
                    ImdPaidFlowError::RateLimited { .. } => (429, "imd_rate_limited"),
                    _ => (400, "imd_reconcile_error"),
                };
                (st, code, e.to_string())
            })?;
            let notice = "Reconciled IMD order state; no payment was signed or created.";
            Ok(json!({
                "untrustedDataNotice": notice,
                "order": ImdPaidController::sanitized_order_summary(&entry),
            }))
        }
        _ => Err((
            404,
            "unknown_imd_tool",
            format!("Unknown IMD MCP tool '{name}'."),
        )),
    }
}
