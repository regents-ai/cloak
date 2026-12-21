//! Local-only read-only MCP tool (`cloak_aztec_status`) for `Private → Aztec` & `zk.money`.
//!
//! Zero wallet keys, zero decrypted balances, zero signing authority, zero mutations.

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};

use crate::app_platform::{DomainMcpCallContext, mcp_tool_def};
use crate::aztec::action_graph::{
    AztecActionGraph, AztecActionGraphInput, load_aztec_status_read_only,
};
use crate::aztec::handoff::load_aztec_handoff_journal_read_only;
use crate::aztec::zkmoney::{ZkMoneyFundingAsset, ZkMoneyFundingQuote, inspect_zkmoney_url};
use crate::security_profile::SecurityProfile;

pub const AZTEC_MCP_READ_TOOLS: &[&str] = &["cloak_aztec_status"];
pub const AZTEC_MCP_PROPOSE_TOOLS: &[&str] = &[];

pub fn aztec_mcp_tool_definitions() -> Vec<Value> {
    vec![mcp_tool_def(
        "cloak_aztec_status",
        concat!(
            "Read Aztec Private & zk.money workspace phase, structured human/agent actionGraph ",
            "unblock preconditions, pinned Oxide/zk.money v6 contracts, and optionally decode a ",
            "wallet.zk.money link or quote DAI/USDC/USDT funding caps offline. ",
            "Zero wallet keys, zero decrypted balances, zero bearer secrets."
        ),
        json!({
            "inspectUrl": {
                "type": "string",
                "description": "Optional wallet.zk.money/request# or /paylink# URL to inspect offline."
            },
            "fundingAsset": {
                "type": "string",
                "enum": ["DAI", "USDC", "USDT"]
            },
            "fundingAmountDecimal": {
                "type": "string",
                "description": "Optional positive decimal amount to check against zk.money caps."
            }
        }),
        &[],
        true,
    )]
}

fn has_staged_aztec_helper(data_dir: &Path) -> bool {
    let bin = if cfg!(windows) {
        "cloak-aztec-helper.exe"
    } else {
        "cloak-aztec-helper"
    };
    let candidates = [
        data_dir
            .join("runtime-packs")
            .join("anon_funds_aztec")
            .join(bin),
        data_dir.join("packs").join("anon_funds_aztec").join(bin),
        data_dir.join("binaries").join(bin),
    ];
    candidates.iter().any(|p| {
        std::fs::symlink_metadata(p)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0)
    })
}

pub fn dispatch_aztec_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    if name != "cloak_aztec_status" {
        return Err((
            404,
            "unknown_tool",
            format!("Unknown Aztec MCP tool '{name}'."),
        ));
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
        .map(|j| {
            j.sessions
                .iter()
                .filter(|s| !s.effective_status(now_ts).is_terminal())
                .count()
        })
        .unwrap_or(0);
    let helper_present = has_staged_aztec_helper(data_dir);
    let tor_available = ctx.tor_socks_port.is_some()
        || ctx
            .tor_socks_unix_path
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
    let online =
        !ctx.offline_session_enforced && ctx.security_profile != Some(SecurityProfile::LocalOnly);

    let input = AztecActionGraphInput {
        network: persisted.network,
        online,
        offline_session_enforced: ctx.offline_session_enforced,
        tor_available,
        pack_installed: helper_present,
        pack_busy: false,
        has_local_helper_binary: helper_present,
        has_wallet: persisted.has_wallet,
        account_open: persisted.account_open,
        needs_reconcile: persisted.needs_reconcile,
        p256_local_key_missing: false,
        prover_active: false,
        has_verified_bridge_tokens: true,
        funded_token_count: persisted.funded_token_count,
        pending_claim_count: persisted.pending_claim_count,
        claiming_bridge_count: 0,
        active_authwit_count: persisted.active_authwit_count,
        recent_tx_count: 0,
        busy: false,
        proving: false,
        oxide_verified: persisted.oxide_verified,
        pending_handoff_count,
    };
    let graph = AztecActionGraph::evaluate(&input);

    let inspect_url = args
        .get("inspectUrl")
        .or_else(|| args.get("inspect_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let inspected_link = match inspect_url {
        Some(raw) => Some(inspect_zkmoney_url(raw).ok_or_else(|| {
            (
                400,
                "invalid_zkmoney_link",
                "URL is not a valid wallet.zk.money/request# or /paylink# link.".into(),
            )
        })?),
        None => None,
    };

    let funding_quote = match (
        args.get("fundingAsset")
            .or_else(|| args.get("funding_asset"))
            .and_then(Value::as_str),
        args.get("fundingAmountDecimal")
            .or_else(|| args.get("funding_amount_decimal"))
            .and_then(Value::as_str),
    ) {
        (Some(a), Some(amt)) => {
            let asset = ZkMoneyFundingAsset::parse(a).ok_or_else(|| {
                (
                    400,
                    "invalid_funding_asset",
                    "fundingAsset must be DAI, USDC, or USDT.".into(),
                )
            })?;
            let quote = ZkMoneyFundingQuote::evaluate(asset, amt, None)
                .map_err(|msg| (400, "invalid_funding_amount", msg))?;
            Some(quote)
        }
        _ => None,
    };

    Ok(graph.to_agent_json(&input, inspected_link.as_ref(), funding_quote.as_ref()))
}
