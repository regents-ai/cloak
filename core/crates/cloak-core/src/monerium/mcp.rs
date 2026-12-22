//! Local-only read and draft-only MCP tools for `Private -> Monerium` (`cloak_monerium_*`).
//!
//! Security boundaries:
//! - Strictly local-only (`remote_safe: false`, `remote_propose_safe: false`).
//! - Agents may inspect IBAN provisioning status, cached balances, order receipts, and draft
//!   outgoing EURe -> SEPA Instant wire intents (`cloak_monerium_draft_sepa_order`).
//! - Agents can NEVER access OAuth tokens, sign EIP-191/SIWE messages, switch to Production
//!   unilaterally, or execute SEPA orders. ONLY the human owner with biometric / OS confirmation
//!   inside Cloak can sign and submit orders.

use std::path::Path;

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, OwnerOnlyJournal, guard_untrusted_text,
    mcp_tool_def,
};
use crate::monerium::client::{MoneriumClient, load_monerium_config_read_only};
use crate::monerium::journal::{
    MONERIUM_MAX_DRAFTS, MoneriumJournal, MoneriumOrderDraft, MoneriumProposalStatus,
    default_monerium_journal_path, load_monerium_accounting_read_only,
    load_monerium_journal_read_only, require_live_policy,
};
use crate::monerium::policy::evaluate_monerium_egress;
use crate::monerium::types::{
    ClearSignPreviewInput, MoneriumAccountKind, MoneriumChain, MoneriumEnvironment,
    MoneriumRecipientKind, build_clear_sign_preview, build_counterpart_details_json,
    format_iban_display, parse_eur_to_cents, resolve_recipient_country,
    validate_and_normalize_iban, validate_evm_address,
};
use crate::security_profile::SecurityProfile;

pub const MONERIUM_MCP_READ_TOOLS: &[&str] = &[
    "cloak_monerium_status",
    "cloak_monerium_list_ibans",
    "cloak_monerium_list_orders",
];
pub const MONERIUM_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_monerium_draft_sepa_order"];

pub fn monerium_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_monerium_status",
            concat!(
                "Inspect Monerium EURe / SEPA Instant connection state, supported chains ",
                "(Gnosis, Base, Ethereum, Polygon), daily EUR cap remaining, and egress posture ",
                "(read-only; never exposes OAuth tokens or private keys)."
            ),
            json!({
                "environment": {
                    "type": "string",
                    "description": "Optional environment: sandbox (default) or production."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_monerium_list_ibans",
            concat!(
                "List locally cached Monerium dedicated SEPA IBANs, provisioning states, and ",
                "linked EVM chains/addresses (read-only)."
            ),
            json!({
                "environment": {
                    "type": "string",
                    "description": "Optional environment: sandbox (default) or production."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_monerium_list_orders",
            concat!(
                "List cached incoming SEPA Instant -> EURe mint receipts, outgoing EURe -> SEPA ",
                "wires, and pending owner-approval SEPA drafts (read-only)."
            ),
            json!({
                "environment": {
                    "type": "string",
                    "description": "Optional environment: sandbox (default) or production."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 50,
                    "description": "Maximum number of orders to return (default 20)."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_monerium_draft_sepa_order",
            concat!(
                "Draft an outgoing EURe -> SEPA Instant payment intent with a local ERC-7730 ",
                "clear-sign preview for human owner biometric approval in Cloak Private -> Monerium ",
                "(draft-only; NEVER signs or executes transfers)."
            ),
            json!({
                "environment": {
                    "type": "string",
                    "description": "Target environment: sandbox (default) or production."
                },
                "chain": {
                    "type": "string",
                    "description": "Source chain: gnosis (default), base, ethereum, or polygon."
                },
                "accountKind": {
                    "type": "string",
                    "description": "Optional account kind: selfCustodyEoa (default), safeV141, or privateFundsBridge."
                },
                "sourceAddress": {
                    "type": "string",
                    "description": "Linked source EVM or Safe address (0x...)."
                },
                "recipientName": {
                    "type": "string",
                    "description": "Recipient legal or personal name on the target SEPA IBAN."
                },
                "recipientKind": {
                    "type": "string",
                    "description": "Optional recipient type: company (default) or individual."
                },
                "recipientCountry": {
                    "type": "string",
                    "description": "Optional 2-letter ISO country code (defaults to IBAN prefix)."
                },
                "recipientIban": {
                    "type": "string",
                    "description": "Target SEPA IBAN (validated locally with ISO 13616 MOD-97)."
                },
                "amountEur": {
                    "type": "string",
                    "description": "Positive EUR decimal amount (e.g. \"125.50\")."
                },
                "memo": {
                    "type": "string",
                    "description": "Optional SEPA invoice or payment reference."
                },
                "rationale": {
                    "type": "string",
                    "description": "Short plain-English purpose shown to the owner during review."
                },
                "ttlSeconds": {
                    "type": "integer",
                    "minimum": 60,
                    "maximum": 3600,
                    "description": "Draft expiry window in seconds (default 600)."
                }
            }),
            &[
                "sourceAddress",
                "recipientName",
                "recipientIban",
                "amountEur",
            ],
            true,
        ),
    ]
}

pub fn dispatch_monerium_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    if ctx.is_remote {
        return Err((
            403,
            "remote_mcp_tool_forbidden",
            format!("Monerium MCP tool '{name}' is local-only and blocked on Remote MCP Bridge."),
        ));
    }
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let tor_proxy = ctx.tor_socks_unix_path.clone().or_else(|| {
        ctx.tor_socks_port
            .map(|p| format!("socks5h://127.0.0.1:{p}"))
    });
    let prefer_tor = load_monerium_config_read_only(data_dir)
        .map(|c| c.use_tor)
        .unwrap_or(true);
    let now = Utc::now();

    match name {
        "cloak_monerium_status" => {
            let env = args
                .get("environment")
                .and_then(Value::as_str)
                .map(MoneriumEnvironment::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumEnvironment::Sandbox);
            let client = MoneriumClient::new(data_dir.to_path_buf(), env, tor_proxy.clone());
            let session = client.session_status(now);
            let egress = evaluate_monerium_egress(
                eff_profile,
                ctx.offline_session_enforced,
                prefer_tor,
                tor_proxy.as_deref(),
                env,
                false,
                false,
            );
            let journal = load_monerium_journal_read_only(data_dir, env)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let accounting = load_monerium_accounting_read_only(data_dir)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let daily_spend = accounting.summary_for(env, now);
            let pending_drafts = journal.pending_drafts().count();
            let chains: Vec<Value> = MoneriumChain::ALL
                .iter()
                .map(|&c| {
                    json!({
                        "chain": c.api_name(),
                        "wireChain": c.wire_name_for(env),
                        "displayName": c.display_name(),
                        "chainId": c.chain_id(env),
                        "eureContract": c.eure_contract_address(env),
                    })
                })
                .collect();
            Ok(json!({
                "domain": "monerium",
                "sphere": "privateFunds",
                "environment": env.as_str(),
                "apiBase": env.api_base(),
                "apiVersionHeader": "application/vnd.monerium.api-v2+json",
                "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced,
                "egress": egress,
                "clientIdConfigured": !session.client_id.trim().is_empty(),
                "session": session,
                "supportedChains": chains,
                "ibanCount": journal.ibans.len(),
                "balanceCount": journal.balances.len(),
                "pendingDraftCount": pending_drafts,
                "dailySpend": daily_spend,
                "capabilities": {
                    "canInspectIbanStatus": true,
                    "canInspectOrders": true,
                    "canDraftSepaOrder": true,
                    "canSignOrExecute": false,
                    "canReadOAuthTokens": false
                }
            }))
        }
        "cloak_monerium_list_ibans" => {
            let env = args
                .get("environment")
                .and_then(Value::as_str)
                .map(MoneriumEnvironment::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumEnvironment::Sandbox);
            let journal = load_monerium_journal_read_only(data_dir, env)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let ibans: Vec<Value> = journal
                .ibans
                .iter()
                .map(|i| {
                    json!({
                        "iban": i.iban,
                        "ibanDisplay": format_iban_display(&i.iban),
                        "bic": i.bic,
                        "address": i.address,
                        "chain": i.chain,
                        "state": i.state,
                        "name": i.name,
                    })
                })
                .collect();
            Ok(json!({
                "domain": "monerium",
                "ibans": ibans,
                "balances": journal.balances,
                "lastSyncedAt": journal.last_synced_at,
            }))
        }
        "cloak_monerium_list_orders" => {
            let env = args
                .get("environment")
                .and_then(Value::as_str)
                .map(MoneriumEnvironment::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumEnvironment::Sandbox);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 50) as usize;
            let journal = load_monerium_journal_read_only(data_dir, env)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let orders: Vec<_> = journal.orders.iter().take(limit).collect();
            let pending_drafts: Vec<_> = journal.pending_drafts().collect();
            let unresolved: Vec<_> = journal
                .intents
                .iter()
                .filter(|i| i.is_unresolved())
                .take(limit)
                .map(|i| {
                    json!({
                        "intentId": i.intent_id, "draftId": i.source_draft_id,
                        "phase": i.phase, "statusAvailable": journal.can_check_status(i),
                    })
                })
                .collect();
            Ok(json!({
                "domain": "monerium",
                "orders": orders,
                "unresolved": unresolved,
                "pendingDrafts": pending_drafts,
                "lastSyncedAt": journal.last_synced_at,
            }))
        }
        "cloak_monerium_draft_sepa_order" => {
            let env = args
                .get("environment")
                .and_then(Value::as_str)
                .map(MoneriumEnvironment::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumEnvironment::Sandbox);
            let chain = args
                .get("chain")
                .and_then(Value::as_str)
                .map(MoneriumChain::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumChain::Gnosis);
            let account_kind = args
                .get("accountKind")
                .and_then(Value::as_str)
                .map(MoneriumAccountKind::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumAccountKind::SelfCustodyEoa);
            let source_raw = args
                .get("sourceAddress")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_params", "missing sourceAddress".into()))?;
            let source_addr = validate_evm_address(source_raw, "sourceAddress")
                .map_err(|e| (400, e.code(), e.to_string()))?;
            let recipient_name = args
                .get("recipientName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 140)
                .ok_or_else(|| {
                    (
                        400,
                        "invalid_params",
                        "missing or invalid recipientName".into(),
                    )
                })?;
            let recipient_kind = args
                .get("recipientKind")
                .and_then(Value::as_str)
                .map(MoneriumRecipientKind::parse)
                .transpose()
                .map_err(|e| (400, e.code(), e.to_string()))?
                .unwrap_or(MoneriumRecipientKind::Company);
            let recipient_country_raw = args.get("recipientCountry").and_then(Value::as_str);
            let iban_raw = args
                .get("recipientIban")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_params", "missing recipientIban".into()))?;
            let iban = validate_and_normalize_iban(iban_raw)
                .map_err(|e| (400, e.code(), e.to_string()))?;
            let _ = build_counterpart_details_json(
                recipient_kind,
                recipient_name,
                recipient_country_raw,
                &iban,
            )
            .map_err(|e| (400, e.code(), e.to_string()))?;
            let recipient_country = resolve_recipient_country(recipient_country_raw, &iban)
                .map_err(|e| (400, e.code(), e.to_string()))?;
            let amount_raw = args
                .get("amountEur")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "invalid_params", "missing amountEur".into()))?;
            let amount_cents =
                parse_eur_to_cents(amount_raw).map_err(|e| (400, e.code(), e.to_string()))?;
            let memo_raw = args.get("memo").and_then(Value::as_str);
            let rationale_raw = args
                .get("rationale")
                .and_then(Value::as_str)
                .unwrap_or("SEPA wire draft prepared by agent");
            let ttl_seconds = args
                .get("ttlSeconds")
                .and_then(Value::as_i64)
                .unwrap_or(600)
                .clamp(60, 3_600);

            let combined_text = format!(
                "{recipient_name} {} {rationale_raw}",
                memo_raw.unwrap_or("")
            );
            let guard = guard_untrusted_text(
                &combined_text,
                DEFAULT_GUARD_MAX_BYTES.min(2_048),
                &ctx.private_terms,
                &ctx.private_corpus,
            );
            if !guard.allowed {
                return Err((
                    400,
                    "disclosure_guard_blocked",
                    guard.findings.first().cloned().unwrap_or_else(|| {
                        "Draft blocked by Cloak disclosure and secret guard.".into()
                    }),
                ));
            }

            let existing = load_monerium_journal_read_only(data_dir, env)
                .map_err(|e| (500, e.code(), e.to_string()))?;
            let is_first_time = !existing
                .known_ibans
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&iban));
            let preview = build_clear_sign_preview(&ClearSignPreviewInput {
                env,
                chain,
                account_kind,
                source_address: &source_addr,
                recipient_name,
                recipient_iban: &iban,
                amount_cents,
                memo: memo_raw,
                is_first_time_iban: is_first_time,
                via_tor: prefer_tor,
                placed_at: now,
            })
            .map_err(|e| (400, e.code(), e.to_string()))?;

            let policy_epoch = require_live_policy(data_dir, now)
                .map_err(|e| (503, e.code(), e.to_string()))?
                .policy_epoch;
            let caller = ctx.caller_label.as_deref().unwrap_or("Connected Agent");
            let draft = MoneriumOrderDraft {
                draft_id: Uuid::new_v4().to_string(),
                environment: env,
                chain,
                account_kind,
                source_address: source_addr,
                recipient_name: recipient_name.to_string(),
                recipient_kind,
                recipient_country: Some(recipient_country),
                recipient_iban: iban,
                amount_cents,
                memo: preview.memo.clone(),
                rationale: rationale_raw.trim().chars().take(240).collect(),
                proposed_by: caller.to_string(),
                status: MoneriumProposalStatus::PendingOwnerApproval,
                policy_epoch,
                preview,
                created_at: now.to_rfc3339(),
                expires_at: (now + Duration::seconds(ttl_seconds)).to_rfc3339(),
            };

            let journal = OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(
                data_dir, env,
            ));
            let saved = journal
                .mutate(|j| {
                    j.drafts.insert(0, draft.clone());
                    if j.drafts.len() > MONERIUM_MAX_DRAFTS {
                        let mut older = j.drafts.split_off(MONERIUM_MAX_DRAFTS);
                        older.retain(|d| j.has_open_order(&d.draft_id));
                        j.drafts.extend(older);
                    }
                    Ok(draft)
                })
                .map_err(|e| (500, "monerium_journal_error", e.to_string()))?;

            Ok(json!({
                "domain": "monerium",
                "status": "pendingOwnerApproval",
                "ownerApprovalRequired": true,
                "signedOrSubmitted": false,
                "draft": saved
            }))
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Monerium MCP tool '{name}'."),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_ctx() -> DomainMcpCallContext {
        DomainMcpCallContext {
            caller_label: Some("Invoice Agent".into()),
            is_remote: false,
            security_profile: Some(SecurityProfile::PrivateCloud),
            offline_session_enforced: false,
            require_tor: Some(true),
            tor_socks_port: Some(9050),
            tor_socks_unix_path: None,
            private_terms: vec!["TOPSECRET_PROJECT".into()],
            private_corpus: vec![],
        }
    }

    #[test]
    fn mcp_tools_are_strictly_local_only_and_draft_only() {
        let tmp = tempfile::tempdir().unwrap();
        let mut remote_ctx = local_ctx();
        remote_ctx.is_remote = true;
        let remote_err = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_status",
            &json!({}),
            &remote_ctx,
        )
        .unwrap_err();
        assert_eq!(remote_err.0, 403);
        assert_eq!(remote_err.1, "remote_mcp_tool_forbidden");

        let status = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_status",
            &json!({}),
            &local_ctx(),
        )
        .unwrap();
        assert_eq!(status["capabilities"]["canSignOrExecute"], json!(false));
        assert_eq!(status["capabilities"]["canReadOAuthTokens"], json!(false));

        // Secret/private-term leak in draft rationale is blocked by disclosure guard!
        let leak_err = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_draft_sepa_order",
            &json!({
                "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                "recipientName": "Acme GmbH",
                "recipientIban": "DE89370400440532013000",
                "amountEur": "42.00",
                "rationale": "Pay TOPSECRET_PROJECT contractor"
            }),
            &local_ctx(),
        )
        .unwrap_err();
        assert_eq!(leak_err.1, "disclosure_guard_blocked");

        // Unknown accountKind must be rejected with 400 (never silently defaulted).
        let bad_kind = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_draft_sepa_order",
            &json!({
                "accountKind": "custodial_hack",
                "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                "recipientName": "Northwind GmbH",
                "recipientIban": "DE89370400440532013000",
                "amountEur": "10.00"
            }),
            &local_ctx(),
        )
        .unwrap_err();
        assert_eq!(bad_kind.0, 400);

        // Uninitialized PolicyEpochStore must reject with 503, never fabricate epoch 1.
        let uninit_err = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_draft_sepa_order",
            &json!({
                "chain": "base",
                "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                "recipientName": "Northwind GmbH",
                "recipientIban": "DE89370400440532013000",
                "amountEur": "120.50"
            }),
            &local_ctx(),
        )
        .unwrap_err();
        assert_eq!(uninit_err.0, 503);
        assert_eq!(uninit_err.1, "approval_revalidation_failed");

        crate::agent_home::PolicyEpochStore::open(tmp.path())
            .observe(crate::agent_home::PolicyDimensions::default(), Utc::now())
            .unwrap();

        // Clean draft persists in pendingOwnerApproval and NEVER signs/submits!
        let drafted = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_draft_sepa_order",
            &json!({
                "chain": "base",
                "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                "recipientName": "Northwind GmbH",
                "recipientIban": "DE89370400440532013000",
                "amountEur": "120.50",
                "memo": "Invoice 42",
                "rationale": "Monthly European server hosting invoice"
            }),
            &local_ctx(),
        )
        .unwrap();
        assert_eq!(drafted["status"], json!("pendingOwnerApproval"));
        assert_eq!(drafted["signedOrSubmitted"], json!(false));
        assert_eq!(
            drafted["draft"]["preview"]["amountEurFormatted"],
            json!("€120.50")
        );

        let listed = dispatch_monerium_mcp_tool(
            tmp.path(),
            "cloak_monerium_list_orders",
            &json!({}),
            &local_ctx(),
        )
        .unwrap();
        assert_eq!(listed["pendingDrafts"].as_array().unwrap().len(), 1);
    }
}
