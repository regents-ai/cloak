//! Local-only read and propose-only MCP tools for `Private Funds` (`cloak_wallet_*`).
//!
//! Security boundaries:
//! 1. Zero secret material ever crosses MCP (never returns seeds, private keys, viewing keys,
//!    nullifiers, note secrets, or raw ZK witnesses).
//! 2. `cloak_wallet_propose_private_pay` ONLY stages a `PendingOwnerApproval` reservation in
//!    `ShieldedGrantLedger` (always `host_owner_approved: false`) with host-derived
//!    `GuardrailInput` and `ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly`.
//! 3. Strictly local-only (`remote_safe: false` in `DOMAIN_REGISTRY` and `mcp-authz-matrix.v1.json`).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, read_bounded_json, reject_symlink_path,
};
use crate::integration_kit::{
    McpArgs, McpErr, McpProp, McpToolSpec, build_mcp_tools, guard_mcp_text, mcp_caller_label,
    mcp_has_tor, mcp_reject_remote,
};
use crate::privacy_guardrails::{GuardrailAction, GuardrailInput, PersonaAddress};
use crate::security_profile::SecurityProfile;
use crate::task_grant::{
    GrantDecision, ReceiptVisibilityPolicy, ShieldedAuthorityScope, ShieldedGrantLedger,
    ShieldedReservation, ShieldedReservationStatus, ShieldedSpendRequest,
};

pub const WALLET_MCP_READ_TOOLS: &[&str] = &[
    "cloak_wallet_capabilities",
    "cloak_wallet_list_proposals",
    "cloak_wallet_privacy_pools_status",
    "cloak_wallet_railgun_status",
    "cloak_wallet_zcash_status",
];
pub const WALLET_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_wallet_propose_private_pay"];

const VISIBILITY_ENUM: &[&str] = &["privateLocalEncryptedOnly", "merchantScopedRedacted"];

pub fn wallet_mcp_tool_definitions() -> Vec<Value> {
    build_mcp_tools(&[
        McpToolSpec::no_args(
            "cloak_wallet_capabilities",
            concat!(
                "Inspect Cloak Private Funds rails, supported networks, Tor posture, active ",
                "shielded grant count, and pending owner proposals (read-only; zero keys or balances)."
            ),
        ),
        McpToolSpec::strict(
            "cloak_wallet_list_proposals",
            concat!(
                "List pending or resolved shielded private-payment proposals from the host ",
                "ShieldedGrantLedger (zero keys, viewing keys, note secrets, or pool balances)."
            ),
            &[
                McpProp::int_range(
                    "limit",
                    1,
                    50,
                    Some("Maximum number of proposals to return (default 20)."),
                ),
                McpProp::bool(
                    "includeResolved",
                    "Include already settled or released proposals (default false).",
                ),
            ],
            &[],
        ),
        McpToolSpec::strict(
            "cloak_wallet_propose_private_pay",
            concat!(
                "Stage a private-payment proposal in Cloak's Proposals Inbox for human Owner ",
                "Presence & Clear-Sign approval (propose-only; NEVER signs, broadcasts, or ",
                "reads wallet keys, viewing keys, or note witnesses)."
            ),
            &[
                McpProp::str(
                    "grantId",
                    "UUID of an active owner-created ShieldedAuthorityScope.",
                ),
                McpProp::str(
                    "merchantId",
                    "Target merchant or AI provider identifier (1..=128 chars).",
                ),
                McpProp::str(
                    "assetSymbol",
                    "Asset symbol permitted by the scope (e.g. USDC or ETH).",
                ),
                McpProp::str(
                    "amountAtomic",
                    "Positive base-10 integer amount in atomic units (u128).",
                ),
                McpProp::str(
                    "planSha256",
                    "Canonical 16..=128 ASCII hex digest binding the payment plan.",
                ),
                McpProp::str(
                    "recipientAddress",
                    "Optional EVM destination checked against host anti-linkability rules.",
                ),
                McpProp::enum_str(
                    "requestedReceiptVisibility",
                    VISIBILITY_ENUM,
                    Some("Receipt visibility (public stream is always blocked)."),
                ),
                McpProp::str(
                    "rationale",
                    "Optional short note validated by Cloak's disclosure guard.",
                ),
            ],
            &[
                "grantId",
                "merchantId",
                "assetSymbol",
                "amountAtomic",
                "planSha256",
            ],
        ),
        McpToolSpec::no_args(
            "cloak_wallet_privacy_pools_status",
            concat!(
                "Read-only local status of Privacy Pools v2 (0xbow): local store/journal ",
                "presence, supported networks (Base, Ethereum), pending proposal count, ",
                "Tor-mandatory posture, and owner-confirmation requirement (zero keys, ",
                "viewing keys, note secrets, or balances)."
            ),
        ),
        McpToolSpec::no_args(
            "cloak_wallet_railgun_status",
            concat!(
                "Read-only local status of RAILGUN (Kohaku): local vault/state file ",
                "presence, supported networks (Ethereum, Arbitrum, Polygon), pending ",
                "proposal count, Tor-mandatory posture, and owner-confirmation requirement ",
                "(never reads or decrypts keys, viewing keys, or balances)."
            ),
        ),
        McpToolSpec::no_args(
            "cloak_wallet_zcash_status",
            concat!(
                "Read-only local status of Zcash (Orchard): isolated ZIP-32 SQLCipher ",
                "vault file presence, pending proposal count, Tor sync posture ",
                "(lightwalletd / Zaino), and owner-confirmation requirement (never opens ",
                "or reads seed, keys, or balances)."
            ),
        ),
    ])
}

fn has_regular_file(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && fs::symlink_metadata(path)
            .is_ok_and(|m| m.file_type().is_file() && !m.file_type().is_symlink())
}

fn has_non_symlink_dir(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && fs::symlink_metadata(path)
            .is_ok_and(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
}

fn dir_has_matching_file(dir: &Path, pred: impl Fn(&str) -> bool) -> bool {
    if !has_non_symlink_dir(dir) {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.take(256).flatten().any(|entry| {
        entry
            .file_type()
            .is_ok_and(|ft| ft.is_file() && !ft.is_symlink())
            && entry.file_name().to_str().is_some_and(&pred)
    })
}

fn shielded_wallet_dir(data_dir: &Path) -> Result<PathBuf, McpErr> {
    crate::storage::shielded_wallet_dir(data_dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            (409, "wallet_history_conflict", e.to_string())
        } else {
            (
                500,
                "wallet_storage_unavailable",
                "Could not read wallet storage.".into(),
            )
        }
    })
}

fn read_grant_store_json(path: &Path) -> std::io::Result<Option<Value>> {
    read_bounded_json::<Value>(path, DEFAULT_GUARD_MAX_BYTES as u64 * 64)
}

fn json_vec_field<T: DeserializeOwned>(raw: &Value, key: &str) -> Vec<T> {
    raw.get(key)
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Strictly side-effect-free per-rail scope & pending-proposal counts from `shielded-grants.json`.
fn read_only_rail_grant_counts(path: &Path, rail_prefixes: &[&str]) -> (usize, usize, bool) {
    let raw = match read_grant_store_json(path) {
        Ok(Some(v)) => v,
        Ok(None) => return (0, 0, false),
        Err(_) => return (0, 0, true),
    };
    let scopes: Vec<ShieldedAuthorityScope> = json_vec_field(&raw, "scopes");
    let reservations: Vec<ShieldedReservation> = json_vec_field(&raw, "reservations");
    let now = Utc::now();
    let mut matching_grants = HashSet::new();
    let mut active_scopes = 0usize;
    for scope in &scopes {
        let low = scope.rail_id.to_ascii_lowercase();
        if rail_prefixes.iter().any(|p| low.starts_with(p)) {
            matching_grants.insert(scope.grant_id);
            if scope.revoked_at.is_none()
                && scope.expires_at.is_none_or(|e| now < e)
                && scope.remaining_budget_atomic > 0
            {
                active_scopes += 1;
            }
        }
    }
    let pending = reservations
        .iter()
        .filter(|r| {
            r.status == ShieldedReservationStatus::PendingOwnerApproval
                && matching_grants.contains(&r.grant_id)
        })
        .count();
    (active_scopes, pending, false)
}

fn tor_policy_posture(
    eff_profile: SecurityProfile,
    offline_enforced: bool,
    tor_ready: bool,
) -> Value {
    let allowed = !offline_enforced && eff_profile != SecurityProfile::LocalOnly && tor_ready;
    let blockers: Vec<&'static str> = [
        offline_enforced.then_some("strict_offline_session"),
        (eff_profile == SecurityProfile::LocalOnly).then_some("local_only_profile"),
        (!tor_ready).then_some("tor_not_running"),
    ]
    .into_iter()
    .flatten()
    .collect();
    json!({
        "torMandatory": true,
        "clearnetFallbackAllowed": false,
        "torReachable": tor_ready,
        "securityProfile": eff_profile.as_str(),
        "offlineSessionEnforced": offline_enforced,
        "networkReadyNow": allowed,
        "blockers": blockers,
    })
}

fn guard_text(raw: &str, ctx: &DomainMcpCallContext) -> Result<(), McpErr> {
    guard_mcp_text(raw, ctx, "Input blocked by Cloak disclosure guard.")
}

fn req_trimmed<'a>(a: McpArgs<'a>, key: &str, msg: &str) -> Result<&'a str, McpErr> {
    a.opt_str(key)
        .ok_or_else(|| (400, "invalid_request", msg.into()))
}

pub fn dispatch_wallet_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, McpErr> {
    mcp_reject_remote(
        ctx,
        format!("Private Funds MCP tool '{name}' is local-only and blocked over Remote MCP."),
    )?;
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let path = data_dir.join("wallet").join("shielded-grants.json");
    let tor_ready = mcp_has_tor(ctx);
    let a = McpArgs(args);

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
            let limit = a.clamped_usize("limit", 20, 1, 50);
            let include_resolved = a.bool_or("includeResolved", false);
            let rows = if include_resolved {
                read_grant_store_json(&path)
                    .ok()
                    .flatten()
                    .map(|raw| json_vec_field::<ShieldedReservation>(&raw, "reservations"))
                    .unwrap_or_default()
            } else {
                ShieldedGrantLedger::read_only_pending_proposals(&path)
            };
            let items: Vec<Value> = rows
                .into_iter()
                .filter(|r| include_resolved || r.status == ShieldedReservationStatus::PendingOwnerApproval)
                .take(limit)
                .map(|r| {
                    json!({
                        "reservationId": r.reservation_id, "grantId": r.grant_id,
                        "callerLabel": r.caller_label, "merchantId": r.merchant_id,
                        "assetSymbol": r.asset_symbol, "amountAtomic": r.amount_atomic.to_string(),
                        "planSha256": r.plan_sha256, "visibility": r.visibility,
                        "status": r.status, "receiptRef": r.receipt_ref,
                        "createdAt": r.created_at.to_rfc3339(), "updatedAt": r.updated_at.to_rfc3339(),
                    })
                })
                .collect();
            Ok(json!({
                "domain": "private_funds", "zeroSecretBoundary": true,
                "count": items.len(), "proposals": items,
            }))
        }
        "cloak_wallet_propose_private_pay" => {
            if ctx.offline_session_enforced || eff_profile == SecurityProfile::LocalOnly {
                return Err((
                    403,
                    "network_gate_blocked",
                    "Private payment proposals require Anon only (Tor) or All modes with Offline Session off.".into(),
                ));
            }
            let grant_str = a
                .opt_str_raw("grantId")
                .ok_or_else(|| (400, "invalid_request", "Missing grantId UUID.".into()))?;
            let grant_id = Uuid::parse_str(grant_str.trim())
                .map_err(|_| (400, "invalid_request", "Invalid grantId UUID.".into()))?;
            let merchant_id = req_trimmed(a, "merchantId", "Missing merchantId.")?;
            guard_text(merchant_id, ctx)?;
            if let Some(rationale) = a.opt_str_raw("rationale") {
                guard_text(rationale, ctx)?;
            }
            let asset_symbol = req_trimmed(a, "assetSymbol", "Missing assetSymbol.")?;
            let amount_str = a
                .opt_str_raw("amountAtomic")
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
            let plan_sha256 = a
                .opt_str_raw("planSha256")
                .ok_or_else(|| (400, "invalid_request", "Missing planSha256.".into()))?
                .to_owned();
            let recipient_address = a.opt_str("recipientAddress").map(str::to_owned);
            let visibility = match a.opt_str_raw("requestedReceiptVisibility") {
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
            let known_personas: Vec<PersonaAddress> =
                std::fs::read(data_dir.join("taskmarket").join("config.json"))
                    .ok()
                    .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
                    .and_then(|v| {
                        v.pointer("/wallet/walletAddress")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(|addr| PersonaAddress {
                                label: "Taskmarket · Base".into(),
                                address: addr.into(),
                            })
                    })
                    .into_iter()
                    .collect();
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
            let caller = ctx.caller_label.as_deref().unwrap_or(mcp_caller_label(ctx));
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
                    "ok": true, "domain": "private_funds",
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
        "cloak_wallet_privacy_pools_status" => {
            let dir = shielded_wallet_dir(data_dir)?;
            let vault_store_exists =
                dir_has_matching_file(&dir, |n| n.starts_with("pp-") && n.ends_with(".state2"))
                    || dir_has_matching_file(&data_dir.join("wallet"), |n| {
                        n.starts_with("pp-") && n.ends_with(".state2")
                    });
            let grant_journal_exists = has_regular_file(&path);
            let artifacts_cache_exists = has_non_symlink_dir(&dir.join("pp-artifacts"));
            let runtime_pack_exists =
                has_non_symlink_dir(&data_dir.join("runtime-packs").join("anon_funds_ppv2"));
            let (active_scopes, pending_proposals, ledger_corrupt) =
                read_only_rail_grant_counts(&path, &["privacy-pools", "ppv2"]);
            Ok(json!({
                "domain": "private_funds",
                "rail": "privacy_pools_v2",
                "provider": "0xbow",
                "railPosture": "live_tor_required",
                "supportedNetworks": ["Base", "Ethereum"],
                "testnetNetworks": ["Sepolia"],
                "localState": {
                    "storeOrJournalExists": vault_store_exists || grant_journal_exists,
                    "vaultStoreExists": vault_store_exists,
                    "grantJournalExists": grant_journal_exists,
                    "artifactsCacheExists": artifacts_cache_exists,
                    "runtimePackExists": runtime_pack_exists,
                    "ledgerCorrupt": ledger_corrupt,
                },
                "activeGrantScopes": active_scopes,
                "pendingProposalCount": pending_proposals,
                "torPolicy": tor_policy_posture(eff_profile, ctx.offline_session_enforced, tor_ready),
                "ownerConfirmationRequired": true,
                "ownerConfirmationNote": concat!(
                    "Shielding, withdrawals, and signing on Privacy Pools v2 require explicit ",
                    "human Owner Presence and Clear-Sign confirmation inside Cloak Private Funds. ",
                    "MCP callers cannot read keys, viewing keys, note secrets, or balances."
                ),
                "zeroSecretBoundary": true,
                "zeroNetworkEgress": true,
            }))
        }
        "cloak_wallet_railgun_status" => {
            let vault_state_exists =
                dir_has_matching_file(&shielded_wallet_dir(data_dir)?, |n| {
                    n.ends_with(".state2") && !n.contains('-')
                }) || dir_has_matching_file(&data_dir.join("railgun"), |n| n.ends_with(".state2"));
            let (active_scopes, pending_proposals, ledger_corrupt) =
                read_only_rail_grant_counts(&path, &["railgun"]);
            Ok(json!({
                "domain": "private_funds",
                "rail": "railgun",
                "engine": "Kohaku",
                "railPosture": {
                    "mainnet": "audit_locked_preview_only",
                    "sepolia": "testnet_live",
                },
                "supportedNetworks": ["Ethereum", "Arbitrum", "Polygon"],
                "testnetNetworks": ["Sepolia"],
                "localState": {
                    "vaultStateFilesExist": vault_state_exists,
                    "ledgerCorrupt": ledger_corrupt,
                },
                "activeGrantScopes": active_scopes,
                "pendingProposalCount": pending_proposals,
                "torPolicy": tor_policy_posture(eff_profile, ctx.offline_session_enforced, tor_ready),
                "ownerConfirmationRequired": true,
                "ownerConfirmationNote": concat!(
                    "Shielding, transfers, and signing on RAILGUN require explicit human Owner ",
                    "Presence and Clear-Sign confirmation inside Cloak Private Funds. Vault keys, ",
                    "viewing keys, and decrypted balances are never readable over MCP."
                ),
                "zeroSecretBoundary": true,
                "zeroNetworkEgress": true,
            }))
        }
        "cloak_wallet_zcash_status" => {
            let is_zcash_vault_file = |n: &str| {
                n == "db.key.sealed"
                    || n == "seed.cloakzcash"
                    || n == "dbkey.cloakzcash"
                    || n.ends_with(".sqlcipher")
                    || n.ends_with(".sqlite")
                    || n.ends_with(".sqlite3")
                    || n.ends_with(".db")
            };
            let zcash_vault_exists =
                dir_has_matching_file(&data_dir.join("zcash"), is_zcash_vault_file)
                    || dir_has_matching_file(
                        &data_dir.join("Zcash Wallet").join("testnet"),
                        is_zcash_vault_file,
                    )
                    || dir_has_matching_file(
                        &data_dir.join("Zcash Wallet").join("mainnet"),
                        is_zcash_vault_file,
                    );
            let runtime_pack_exists =
                has_non_symlink_dir(&data_dir.join("runtime-packs").join("anon_funds_zcash"))
                    || has_non_symlink_dir(&data_dir.join("packs").join("anon_funds_zcash"));
            let (active_scopes, pending_proposals, ledger_corrupt) =
                read_only_rail_grant_counts(&path, &["zcash", "orchard"]);
            let tor_policy =
                tor_policy_posture(eff_profile, ctx.offline_session_enforced, tor_ready);
            Ok(json!({
                "domain": "private_funds",
                "rail": "zcash_orchard",
                "protocol": "Orchard",
                "vaultFormat": "isolated_zip32_sqlcipher",
                "railPosture": {
                    "mainnet": "audit_locked_testnet_beta_only",
                    "testnet": "testnet_beta_live",
                },
                "supportedNetworks": ["Testnet Beta"],
                "transparentSpendsBlocked": true,
                "saplingSpendsSupported": false,
                "localState": {
                    "sqlcipherVaultExists": zcash_vault_exists,
                    "runtimePackExists": runtime_pack_exists,
                    "ledgerCorrupt": ledger_corrupt,
                },
                "activeGrantScopes": active_scopes,
                "pendingProposalCount": pending_proposals,
                "torSyncPosture": {
                    "syncBackends": ["lightwalletd", "Zaino"],
                    "policy": tor_policy,
                },
                "ownerConfirmationRequired": true,
                "ownerConfirmationNote": concat!(
                    "Shielding, spending, and signing on Zcash Orchard require explicit human ",
                    "Owner Presence and Clear-Sign confirmation inside Cloak Private Funds. ",
                    "Isolated ZIP-32 seeds, viewing keys, SQLCipher keys, and balances are never ",
                    "opened or readable over MCP."
                ),
                "zeroSecretBoundary": true,
                "zeroNetworkEgress": true,
            }))
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Private Funds MCP tool '{name}'."),
        )),
    }
}
