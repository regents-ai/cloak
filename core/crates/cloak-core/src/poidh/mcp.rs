//! Supervised `cloak_poidh_*` Local Context MCP tools.
//!
//! Security boundary:
//! - 7 read-only tools (`REMOTE_MCP_POIDH_READ_TOOLS`) cover discovery, on-chain verification,
//!   claim inspection, account activity, pending withdrawals, and local proof preflight.
//! - 1 local-only proposal tool (`cloak_poidh_propose_tx`) prepares and simulates an unsigned
//!   POIDH v3 transaction into `data_dir/poidh/ops.json` for Personal Agent Home / foreground
//!   human Touch ID approval.
//! - Zero autonomous signing, zero broadcasting, zero remote proposals (`NoMcpAutoSigning`).

use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::poidh::{
    PoidhCanonicalId, PoidhError, PoidhExpectedSnapshot, PoidhFeedFilter, PoidhFeedSort,
    PoidhNetwork, PoidhOpStatus, PoidhPinningProvider, PoidhPrepareTxRequest, PoidhRpcPolicy,
    PoidhTxAction, evaluate_poidh_egress, fetch_poidh_account, fetch_poidh_bounties_feed,
    fetch_poidh_bounty_detail, list_poidh_drafts, list_poidh_ops, poidh_pinning_status,
    poidh_v3_contract_registry, poidh_wallet_status, preflight_proof_file,
    prepare_poidh_tx_proposal, query_bounty_claims_on_chain, query_pending_withdrawals,
    query_poidh_wallet_balance, validate_proof_url, verify_bounty_on_chain,
};
use crate::security_profile::SecurityProfile;

pub const REMOTE_MCP_POIDH_READ_TOOLS: &[&str] = &[
    "cloak_poidh_status",
    "cloak_poidh_list_bounties",
    "cloak_poidh_verify_bounty",
    "cloak_poidh_list_claims",
    "cloak_poidh_account_summary",
    "cloak_poidh_pending_withdrawals",
    "cloak_poidh_preflight_proof",
];

pub const REMOTE_MCP_POIDH_PROPOSE_TOOLS: &[&str] = &["cloak_poidh_propose_tx"];

#[derive(Debug, Clone)]
pub struct PoidhMcpContext<'a> {
    pub data_dir: &'a Path,
    pub is_remote: bool,
    pub security_profile: SecurityProfile,
    pub offline: bool,
    pub prefer_tor: bool,
    pub tor_socks_proxy: Option<&'a str>,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
    pub app_name: Option<&'a str>,
    pub policy_epoch: u64,
}

pub fn poidh_mcp_tool_definitions() -> Vec<Value> {
    use crate::app_platform::mcp_tool_def as td;
    vec![
        td(
            "cloak_poidh_status",
            concat!(
                "Return POIDH v3 contract registry (Ethereum, Base, Arbitrum), wallet/pinning readiness, ",
                "live egress posture, pending/stale proposal counts, and structured actionGraph guidance ",
                "(read-only; set includeBalances=true to inspect live ETH balances and pending withdrawals)."
            ),
            json!({
                "includeBalances": {
                    "type": "boolean",
                    "description": concat!(
                        "Optional: also query live ETH balances and pendingWithdrawals across ",
                        "Ethereum, Base, and Arbitrum when egress is allowed and wallet exists."
                    )
                }
            }),
            &[],
            true,
        ),
        td(
            "cloak_poidh_list_bounties",
            "Find paid work for an agent. Filter open POIDH v3 bounties on Ethereum, Base, and Arbitrum (read-only).",
            json!({
                "query": { "type": "string", "description": "Optional text filter across title, requirements, and album." },
                "network": { "type": "string", "enum": ["ethereum", "base", "arbitrum"] },
                "soloOnly": { "type": "boolean" },
                "openOnly": { "type": "boolean" },
                "zeroClaimsOnly": { "type": "boolean", "description": "Filter to bounties with zero competing claims." },
                "sort": { "type": "string", "enum": ["newest", "highestReward", "zeroClaimsFirst"] },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                "cursor": { "type": "string" }
            }),
            &[],
            true,
        ),
        td(
            "cloak_poidh_verify_bounty",
            "Verify a canonical POIDH v3 bounty URL (https://poidh.xyz/(mainnet|base|arbitrum)/bounty/<id>) against on-chain v3 contract state via eth_call.",
            json!({
                "url": { "type": "string", "description": "Canonical POIDH v3 bounty URL." },
                "expectedIssuer": { "type": "string", "description": "Optional indexed issuer 0x address." },
                "expectedAmountWei": { "type": "string", "description": "Optional indexed wei reward string." },
                "expectedStage": { "type": "string", "description": "Optional indexed stage (open, voting, accepted, canceled, completed)." }
            }),
            &["url"],
            true,
        ),
        td(
            "cloak_poidh_list_claims",
            "Inspect claims (both indexed proof URIs/identities and authoritative on-chain v3 claims) for a canonical POIDH v3 bounty URL (read-only).",
            json!({
                "url": { "type": "string", "description": "Canonical POIDH v3 bounty URL." },
                "offset": { "type": "integer", "minimum": 0, "description": "Optional on-chain pagination offset (default 0)." }
            }),
            &["url"],
            true,
        ),
        td(
            "cloak_poidh_account_summary",
            "Inspect a public POIDH account profile (bounties created, claims submitted/won, NFTs, score) and optional pending withdrawals (read-only). Defaults to the local POIDH Work Wallet address if omitted.",
            json!({
                "address": { "type": "string", "description": "Optional 0x EVM address (defaults to configured POIDH Work Wallet)." }
            }),
            &[],
            true,
        ),
        td(
            "cloak_poidh_pending_withdrawals",
            concat!(
                "Read pull-payment pendingWithdrawals(address) on a POIDH v3 contract ",
                "(strictly read-only; never signs or withdraws). Defaults to configured POIDH Work Wallet."
            ),
            json!({
                "network": { "type": "string", "enum": ["ethereum", "base", "arbitrum"] },
                "address": { "type": "string", "description": "Optional 0x EVM address (defaults to configured POIDH Work Wallet)." }
            }),
            &["network"],
            true,
        ),
        td(
            "cloak_poidh_preflight_proof",
            "Run local EXIF/metadata scrubbing and secret/PII disclosure preflight on a local proof file or validate a proof URI (https:// or ipfs://). Never uploads.",
            json!({
                "proofUrl": { "type": "string", "description": "Optional proof URI to validate (https:// or ipfs://)." },
                "filePath": { "type": "string", "description": "Optional local proof file path (local callers only; blocked remotely)." }
            }),
            &[],
            true,
        ),
        td(
            "cloak_poidh_propose_tx",
            "Prepare and simulate an unsigned POIDH v3 transaction proposal into Cloak's Personal Agent Home Proposals Inbox for human review and Touch ID approval. Never signs or broadcasts.",
            json!({
                "action": {
                    "type": "object",
                    "description": "Tagged POIDH v3 action object (e.g. { kind: 'createClaim', bountyUrl, name, description, proofUrl } or { kind: 'voteClaim', bountyUrl, voteYes })."
                },
                "rationale": {
                    "type": "string",
                    "description": "Concise human-readable reason shown in Cloak's approval inbox (1-500 chars)."
                },
                "proposedBy": {
                    "type": "string",
                    "description": "Optional agent label shown to the user."
                }
            }),
            &["action", "rationale"],
            false,
        ),
    ]
}

fn map_poidh_err(err: PoidhError) -> (u16, &'static str, String) {
    let status = match err {
        PoidhError::Blocked(_) | PoidhError::UnsafePath(_) => 403,
        PoidhError::RpcUnavailable(_) => 502,
        _ => 400,
    };
    (status, err.code(), err.to_string())
}

fn effective_policy_epoch(ctx: &PoidhMcpContext<'_>, live: Option<u64>) -> u64 {
    if ctx.policy_epoch > 0 {
        ctx.policy_epoch
    } else {
        live.unwrap_or(0)
    }
}

fn resolve_target_address(
    explicit: Option<&str>,
    data_dir: &Path,
) -> Result<String, (u16, &'static str, String)> {
    if let Some(a) = explicit {
        return Ok(a.to_string());
    }
    poidh_wallet_status(data_dir).wallet_address.ok_or_else(|| {
        (
            400,
            "wallet_not_created",
            "Provide an 0x address or create a POIDH Work Wallet in Cloak -> Work -> POIDH -> Wallet first."
                .into(),
        )
    })
}

fn status_blocker(code: &str, message: impl Into<String>, next_step: impl Into<String>) -> Value {
    json!({ "code": code, "message": message.into(), "nextStep": next_step.into() })
}

pub async fn dispatch_poidh_mcp_tool(
    name: &str,
    args: &Value,
    ctx: &PoidhMcpContext<'_>,
) -> Result<Value, (u16, &'static str, String)> {
    fn to_json<T: serde::Serialize>(v: T) -> Result<Value, (u16, &'static str, String)> {
        serde_json::to_value(v).map_err(|e| (500, "serialize_error", e.to_string()))
    }
    let opt = |k: &str| args.get(k).and_then(Value::as_str);
    let opt_trimmed = |k: &str| opt(k).map(str::trim).filter(|s| !s.is_empty());
    let req =
        |k: &str| opt(k).ok_or_else(|| (400u16, "invalid_argument", format!("{k} is required")));
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let policy = PoidhRpcPolicy {
        profile: ctx.security_profile,
        offline: ctx.offline,
        prefer_tor: ctx.prefer_tor,
        tor_socks_proxy: ctx.tor_socks_proxy.map(str::to_string),
        rpc_url_override: None,
        allow_loopback_rpc_for_test: false,
    };
    match name {
        "cloak_poidh_status" => {
            let wallet = poidh_wallet_status(ctx.data_dir);
            let pinning = poidh_pinning_status(ctx.data_dir);
            let egress = evaluate_poidh_egress(
                ctx.security_profile,
                ctx.offline,
                ctx.prefer_tor,
                ctx.tor_socks_proxy,
            );
            let now = Utc::now();
            let effective_epoch = effective_policy_epoch(ctx, wallet.live_policy_epoch);
            let ops = list_poidh_ops(ctx.data_dir).unwrap_or_default();
            let drafts_count = list_poidh_drafts(ctx.data_dir)
                .map(|d| d.len())
                .unwrap_or(0);
            let (mut pending_proposals, mut stale_proposals, mut inflight_ops) =
                (0usize, 0usize, 0usize);
            for op in &ops {
                if matches!(
                    op.status,
                    PoidhOpStatus::Dispatching | PoidhOpStatus::Submitted
                ) {
                    inflight_ops += 1;
                } else if op.status == PoidhOpStatus::Prepared && op.proposed_by.is_some() {
                    let expired = DateTime::parse_from_rfc3339(&op.expires_at_utc)
                        .ok()
                        .is_some_and(|exp| exp.with_timezone(&Utc) <= now);
                    let drifted = op
                        .policy_epoch
                        .is_none_or(|e| e == 0 || (effective_epoch > 0 && e != effective_epoch));
                    if expired || drifted {
                        stale_proposals += 1;
                    } else {
                        pending_proposals += 1;
                    }
                }
            }
            let pinning_allowed = match pinning.provider {
                Some(PoidhPinningProvider::LocalKubo) => {
                    !ctx.offline && ctx.security_profile == SecurityProfile::PrivateCloud
                }
                Some(PoidhPinningProvider::PinataJwt) => egress.allowed,
                None => false,
            };
            let can_propose =
                !ctx.is_remote && egress.allowed && wallet.configured && effective_epoch > 0;
            let mut blockers: Vec<Value> = Vec::new();
            if !egress.allowed {
                let next_step = match egress.code.as_str() {
                    "offline_session_active" => {
                        "Ask the user to turn off Strict Offline Session in Cloak."
                    }
                    "tor_not_running" => "Ask the user to start Tor in Cloak before retrying.",
                    _ => {
                        "Ask the user to switch Cloak Security Profile to All modes (Private Cloud)."
                    }
                };
                blockers.push(status_blocker(
                    &egress.code,
                    egress
                        .reason
                        .clone()
                        .unwrap_or_else(|| "POIDH network access is blocked.".into()),
                    next_step,
                ));
            }
            if ctx.is_remote {
                blockers.push(status_blocker(
                    "remote_caller_read_only",
                    "Remote MCP callers are limited to read-only POIDH inspection and URL preflight.",
                    "Run from a local connected agent in Cloak to propose unsigned transactions or inspect local proof files.",
                ));
            }
            if !wallet.configured {
                blockers.push(status_blocker(
                    "wallet_not_created",
                    "No POIDH Work Wallet has been created yet.",
                    "Ask the user to open Cloak -> Work -> POIDH -> Wallet and click 'Create POIDH Wallet'.",
                ));
            } else if effective_epoch == 0 && !ctx.is_remote {
                blockers.push(status_blocker(
                    "policy_epoch_uninitialized",
                    "Live security policy epoch is not initialized yet.",
                    "Open Cloak once to sync live security posture, then retry cloak_poidh_propose_tx.",
                ));
            }
            if !pinning.configured {
                blockers.push(status_blocker(
                    "pinning_not_configured",
                    "No IPFS pinning provider is configured (Pinata JWT or Local Kubo).",
                    concat!(
                        "Supply an existing https:// or ipfs:// proofUrl, or configure Pinata/Kubo ",
                        "in Cloak -> Work -> POIDH -> Wallet."
                    ),
                ));
            } else if !pinning_allowed {
                blockers.push(status_blocker(
                    "pinning_blocked_by_posture",
                    "Configured IPFS pinning provider is unavailable under the current security posture.",
                    "Switch to All modes with Offline off (or use an existing ipfs:///https:// proofUrl).",
                ));
            }
            let mut available_actions: Vec<&str> =
                vec!["cloak_poidh_status", "cloak_poidh_preflight_proof"];
            if egress.allowed {
                available_actions.extend_from_slice(&[
                    "cloak_poidh_list_bounties",
                    "cloak_poidh_verify_bounty",
                    "cloak_poidh_list_claims",
                    "cloak_poidh_account_summary",
                    "cloak_poidh_pending_withdrawals",
                ]);
            }
            if can_propose {
                available_actions.push("cloak_poidh_propose_tx");
            }
            let include_balances = flag("includeBalances");
            let mut balances_map = serde_json::Map::new();
            let (mut unfunded_chains, mut withdrawable_chains) = (Vec::new(), Vec::new());
            if include_balances
                && egress.allowed
                && let Some(addr) = wallet.wallet_address.as_deref()
            {
                for net in PoidhNetwork::ALL {
                    if let Ok(bal) = query_poidh_wallet_balance(net, addr, &policy).await {
                        if bal.balance_wei == "0" {
                            unfunded_chains.push(net.slug());
                        }
                        if bal.has_withdrawable {
                            withdrawable_chains.push(net.slug());
                        }
                        if let Ok(v) = serde_json::to_value(bal) {
                            balances_map.insert(net.slug().to_string(), v);
                        }
                    }
                }
                if unfunded_chains.len() == PoidhNetwork::ALL.len() {
                    let msg =
                        format!("POIDH wallet {addr} has 0 ETH on Ethereum, Base, and Arbitrum.");
                    let next = format!(
                        "Ask the user to fund {addr} on Base/Arbitrum (L2 gas <$0.01) \
                         or via Cloak -> Work -> POIDH -> Wallet -> Fund Privately."
                    );
                    blockers.push(status_blocker("wallet_unfunded", msg, next));
                }
            }
            Ok(json!({
                "readOnly": true,
                "canSign": false,
                "canSubmit": false,
                "canRead": egress.allowed,
                "canPropose": can_propose,
                "isRemote": ctx.is_remote,
                "walletConfigured": wallet.configured,
                "walletAddress": wallet.wallet_address,
                "pinningConfigured": pinning.configured,
                "pinningProvider": pinning.provider,
                "pinningAllowedInCurrentPosture": pinning_allowed,
                "policyEpoch": effective_epoch,
                "pendingProposalsCount": pending_proposals,
                "staleProposalsCount": stale_proposals,
                "inflightOpsCount": inflight_ops,
                "localDraftsCount": drafts_count,
                "egress": egress,
                "actionGraph": {
                    "availableActions": available_actions,
                    "blockedReasons": blockers,
                    "unfundedChains": unfunded_chains,
                    "withdrawableChains": withdrawable_chains,
                },
                "balances": if include_balances { Value::Object(balances_map) } else { Value::Null },
                "contracts": poidh_v3_contract_registry(),
            }))
        }
        "cloak_poidh_list_bounties" => {
            let network = opt_trimmed("network")
                .map(|raw| PoidhNetwork::parse_slug(raw).map_err(map_poidh_err))
                .transpose()?;
            let sort = match opt("sort").unwrap_or("newest") {
                "highestReward" => PoidhFeedSort::HighestReward,
                "zeroClaimsFirst" => PoidhFeedSort::ZeroClaimsFirst,
                _ => PoidhFeedSort::Newest,
            };
            let filter = PoidhFeedFilter {
                query: opt("query").map(str::to_string),
                network,
                solo_only: flag("soloOnly"),
                open_only: flag("openOnly"),
                zero_claims_only: flag("zeroClaimsOnly"),
                sort,
                limit: args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|n| (n as usize).clamp(1, 100)),
                cursor: opt("cursor").map(str::to_string),
                base_url_override: None,
            };
            to_json(
                fetch_poidh_bounties_feed(&filter, &policy)
                    .await
                    .map_err(map_poidh_err)?,
            )
        }
        "cloak_poidh_verify_bounty" => {
            let id = PoidhCanonicalId::parse_link(req("url")?).map_err(map_poidh_err)?;
            let expected = PoidhExpectedSnapshot {
                issuer: opt("expectedIssuer").map(str::to_string),
                amount_wei: opt("expectedAmountWei").map(str::to_string),
                stage: opt("expectedStage").map(str::to_string),
            };
            let has_expected = expected.issuer.is_some()
                || expected.amount_wei.is_some()
                || expected.stage.is_some();
            to_json(
                verify_bounty_on_chain(&id, has_expected.then_some(&expected), &policy)
                    .await
                    .map_err(map_poidh_err)?,
            )
        }
        "cloak_poidh_list_claims" => {
            let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let id = PoidhCanonicalId::parse_link(req("url")?).map_err(map_poidh_err)?;
            let on_chain_claims = query_bounty_claims_on_chain(&id, offset, &policy)
                .await
                .map_err(map_poidh_err)?;
            let indexed_claims = fetch_poidh_bounty_detail(&id, None, &policy)
                .await
                .ok()
                .and_then(|(v, _)| v.get("claims").cloned())
                .unwrap_or_else(|| json!([]));
            Ok(json!({
                "bountyUrl": id.canonical_url, "network": id.network, "contractId": id.contract_id,
                "offset": offset, "onChainClaims": on_chain_claims, "indexedClaims": indexed_claims, "readOnly": true,
            }))
        }
        "cloak_poidh_account_summary" => {
            let addr = resolve_target_address(opt_trimmed("address"), ctx.data_dir)?;
            let (account, verified_via_tor) = fetch_poidh_account(&addr, None, &policy)
                .await
                .map_err(map_poidh_err)?;
            Ok(json!({
                "address": addr, "verifiedViaTor": verified_via_tor, "account": account, "readOnly": true,
            }))
        }
        "cloak_poidh_pending_withdrawals" => {
            let network = PoidhNetwork::parse_slug(req("network")?).map_err(map_poidh_err)?;
            let addr = resolve_target_address(opt_trimmed("address"), ctx.data_dir)?;
            to_json(
                query_pending_withdrawals(network, &addr, &policy)
                    .await
                    .map_err(map_poidh_err)?,
            )
        }
        "cloak_poidh_preflight_proof" => {
            let (proof_url, file_path) = (opt_trimmed("proofUrl"), opt_trimmed("filePath"));
            if proof_url.is_none() && file_path.is_none() {
                return Err((
                    400,
                    "invalid_argument",
                    "Provide proofUrl and/or filePath.".into(),
                ));
            }
            if ctx.is_remote && file_path.is_some() {
                return Err((
                    403, "remote_host_path_forbidden",
                    "Reading local host proof files by path is not permitted over Remote MCP Bridge.".into(),
                ));
            }
            let url_report = proof_url
                .map(|u| validate_proof_url(u).map_err(map_poidh_err))
                .transpose()?;
            let file_report = file_path
                .map(|p| {
                    preflight_proof_file(
                        ctx.data_dir,
                        Path::new(p),
                        ctx.private_terms,
                        ctx.private_corpus,
                        None,
                    )
                    .map_err(map_poidh_err)
                })
                .transpose()?;
            Ok(json!({ "urlReport": url_report, "fileReport": file_report, "uploaded": false }))
        }
        "cloak_poidh_propose_tx" => {
            if ctx.is_remote {
                return Err((
                    403,
                    "remote_propose_forbidden",
                    "POIDH transaction proposals are only permitted for local connected agents."
                        .into(),
                ));
            }
            let action_val = args
                .get("action")
                .cloned()
                .ok_or_else(|| (400, "invalid_argument", "action object is required".into()))?;
            let action: PoidhTxAction = serde_json::from_value(action_val).map_err(|e| {
                (
                    400,
                    "invalid_argument",
                    format!("Invalid POIDH action payload: {e}"),
                )
            })?;
            let rationale = opt_trimmed("rationale").ok_or_else(|| {
                (
                    400,
                    "invalid_argument",
                    "rationale is required for human approval review".into(),
                )
            })?;
            let proposer = opt_trimmed("proposedBy")
                .or(ctx.app_name)
                .unwrap_or("Connected Agent");
            let wallet = poidh_wallet_status(ctx.data_dir);
            if !wallet.configured {
                return Err((
                    400,
                    "wallet_not_created",
                    "No POIDH Work Wallet exists yet. Open Cloak -> Work -> POIDH -> Wallet and click 'Create POIDH Wallet', then retry."
                        .into(),
                ));
            }
            let effective_epoch = effective_policy_epoch(ctx, wallet.live_policy_epoch);
            if effective_epoch == 0 {
                return Err((
                    409,
                    "policy_epoch_uninitialized",
                    "Cloak live security posture is not initialized yet. Open Cloak once so PolicyEpoch is synced, then retry."
                        .into(),
                ));
            }
            let req = PoidhPrepareTxRequest {
                data_dir: ctx.data_dir,
                action,
                policy: &policy,
                private_terms: ctx.private_terms,
                private_corpus: ctx.private_corpus,
            };
            let op = prepare_poidh_tx_proposal(&req, proposer, rationale, effective_epoch)
                .await
                .map_err(map_poidh_err)?;
            Ok(json!({
                "status": "awaiting_human_approval", "canSign": false, "submitted": false,
                "opId": op.op_id, "actionKind": op.action_kind, "actionLabel": op.action_label,
                "network": op.network, "reviewedIntentHash": op.reviewed_intent_hash,
                "summaryLines": op.summary_lines, "expiresAtUtc": op.expires_at_utc, "proposedBy": op.proposed_by,
                "message": "Simulated and queued for human review & Touch ID approval in Cloak -> Work -> POIDH.",
            }))
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown POIDH MCP tool '{name}'."),
        )),
    }
}
