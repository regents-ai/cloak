//! Local-only read-only MCP tool (`cloak_aztec_status`) for `Private → Aztec` & `zk.money`.
//!
//! Zero wallet keys, zero decrypted balances, zero signing authority, zero mutations.

use std::path::Path;

use chrono::Utc;
use serde_json::Value;

use crate::app_platform::DomainMcpCallContext;
use crate::aztec::action_graph::{
    AztecActionGraph, AztecActionGraphInput, load_aztec_status_read_only,
};
use crate::aztec::handoff::load_aztec_handoff_journal_read_only;
use crate::aztec::zkmoney::{ZkMoneyFundingAsset, ZkMoneyFundingQuote, inspect_zkmoney_url};
use crate::integration_kit::{McpArgs, McpErr, McpProp as P, McpToolSpec as S, build_mcp_tools, mcp_has_tor};
use crate::security_profile::SecurityProfile;

pub const AZTEC_MCP_READ_TOOLS: &[&str] = &["cloak_aztec_status"];
pub const AZTEC_MCP_PROPOSE_TOOLS: &[&str] = &[];

pub fn aztec_mcp_tool_definitions() -> Vec<Value> {
    build_mcp_tools(&[S::strict(
        "cloak_aztec_status",
        concat!(
            "Read Aztec Private & zk.money workspace phase, structured human/agent actionGraph ",
            "unblock preconditions, pinned Oxide/zk.money v6 contracts, and optionally decode a ",
            "wallet.zk.money link or quote DAI/USDC/USDT funding caps offline. ",
            "Zero wallet keys, zero decrypted balances, zero bearer secrets."
        ),
        &[
            P::str("inspectUrl", "Optional wallet.zk.money/request# or /paylink# URL to inspect offline."),
            P::enum_str("fundingAsset", &["DAI", "USDC", "USDT"], None),
            P::str("fundingAmountDecimal", "Optional positive decimal amount to check against zk.money caps."),
        ],
        &[],
    )])
}

fn has_staged_aztec_helper(data_dir: &Path) -> bool {
    let bin = if cfg!(windows) { "cloak-aztec-helper.exe" } else { "cloak-aztec-helper" };
    [
        data_dir.join("runtime-packs/anon_funds_aztec").join(bin),
        data_dir.join("packs/anon_funds_aztec").join(bin),
        data_dir.join("binaries").join(bin),
    ]
    .iter()
    .any(|p| {
        std::fs::symlink_metadata(p)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0)
    })
}

pub fn dispatch_aztec_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, McpErr> {
    if name != "cloak_aztec_status" {
        return Err((404, "unknown_tool", format!("Unknown Aztec MCP tool '{name}'.")));
    }
    if ctx.is_remote {
        return Err((
            403,
            "local_only_tool",
            "cloak_aztec_status is strictly local-only and cannot be called remotely.".into(),
        ));
    }
    let persisted = load_aztec_status_read_only(data_dir);
    let now_ts = Utc::now().timestamp();
    let pending_handoff_count = load_aztec_handoff_journal_read_only(data_dir)
        .map(|j| j.sessions.iter().filter(|s| !s.effective_status(now_ts).is_terminal()).count())
        .unwrap_or(0);
    let helper_present = has_staged_aztec_helper(data_dir);
    let online =
        !ctx.offline_session_enforced && ctx.security_profile != Some(SecurityProfile::LocalOnly);

    let input = AztecActionGraphInput {
        network: persisted.network,
        online,
        offline_session_enforced: ctx.offline_session_enforced,
        tor_available: mcp_has_tor(ctx),
        pack_installed: helper_present,
        has_local_helper_binary: helper_present,
        has_wallet: persisted.has_wallet,
        account_open: persisted.account_open,
        needs_reconcile: persisted.needs_reconcile,
        has_verified_bridge_tokens: true,
        funded_token_count: persisted.funded_token_count,
        pending_claim_count: persisted.pending_claim_count,
        active_authwit_count: persisted.active_authwit_count,
        oxide_verified: persisted.oxide_verified,
        pending_handoff_count,
        ..Default::default()
    };
    let graph = AztecActionGraph::evaluate(&input);
    let a = McpArgs(args);
    let inspected_link = a
        .opt_str("inspectUrl")
        .or_else(|| a.opt_str("inspect_url"))
        .map(|raw| {
            inspect_zkmoney_url(raw).ok_or_else(|| {
                (
                    400,
                    "invalid_zkmoney_link",
                    "URL is not a valid wallet.zk.money/request# or /paylink# link.".into(),
                )
            })
        })
        .transpose()?;
    let funding_quote = match (
        a.opt_str_raw("fundingAsset").or_else(|| a.opt_str_raw("funding_asset")),
        a.opt_str_raw("fundingAmountDecimal").or_else(|| a.opt_str_raw("funding_amount_decimal")),
    ) {
        (Some(asset_raw), Some(amt)) => {
            let asset = ZkMoneyFundingAsset::parse(asset_raw).ok_or_else(|| {
                (400, "invalid_funding_asset", "fundingAsset must be DAI, USDC, or USDT.".into())
            })?;
            Some(
                ZkMoneyFundingQuote::evaluate(asset, amt, None)
                    .map_err(|msg| (400, "invalid_funding_amount", msg))?,
            )
        }
        _ => None,
    };
    Ok(graph.to_agent_json(&input, inspected_link.as_ref(), funding_quote.as_ref()))
}
