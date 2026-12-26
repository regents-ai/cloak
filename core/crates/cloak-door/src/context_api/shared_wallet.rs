//! This boundary requires both a live, local Door registration and a separate
//! per-account owner grant. A tool argument, app label or generic draft grant
//! is never an identity. Only the native desktop attaches an unlock epoch.
use super::{Arc, CONTEXT_CALL, ContextBackend, DoorFailure, Uuid, Value, json, mcp_tool_def};
use cloak_core::wallet_access::{Access, WalletAccess};
use serde::Deserialize;

pub(super) const LIST: &str = "cloak_wallet_list_accounts";
pub(super) const PROPOSE: &str = "cloak_wallet_propose_usdc";

pub(super) fn list_definition() -> Value {
    mcp_tool_def(
        LIST,
        "List Base receive addresses shared with this app in Wallets. Unlock Private first. No balances or keys.",
        json!({}),
        &[],
        true,
    )
}

pub(super) fn proposal_definition() -> Value {
    mcp_tool_def(
        PROPOSE,
        concat!(
            "Save an unsigned native USDC payment draft on Base (8453) in Wallets. ",
            "Requires Propose access and unlocked Private. No signing or broadcast. ",
            "Retry with the same requestId.",
        ),
        json!({
            "accountId": {
                "type":"string", "format":"uuid",
                "description":"An account from cloak_wallet_list_accounts with canPropose true."
            },
            "recipient": {"type":"string", "pattern":"^0x[0-9a-fA-F]{40}$"},
            "amountMicroUsdc": {
                "type":"string", "pattern":"^[1-9][0-9]{0,19}$",
                "description":"Positive integer in millionths of one USDC."
            },
            "requestId": {
                "type":"string", "format":"uuid",
                "description":"Fresh UUID for this payment. Reuse only for identical retries."
            }
        }),
        &["accountId", "recipient", "amountMicroUsdc", "requestId"],
        true,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proposal {
    account_id: Uuid,
    recipient: String,
    amount_micro_usdc: String,
    request_id: Uuid,
}

impl Proposal {
    fn parse(args: &Value) -> Result<(Self, u64), DoorFailure> {
        let invalid = || {
            DoorFailure::invalid(
                "Provide accountId, recipient, amountMicroUsdc and requestId. Use a positive integer string.",
            )
        };
        let input: Self = serde_json::from_value(args.clone()).map_err(|_| invalid())?;
        let amount = &input.amount_micro_usdc;
        if input.account_id.is_nil()
            || input.request_id.is_nil()
            || amount.len() > 20
            || amount.starts_with('0')
            || !amount.bytes().all(|d| d.is_ascii_digit())
        {
            return Err(invalid());
        }
        let amount = amount.parse::<u64>().map_err(|_| invalid())?;
        Ok((input, amount))
    }
}

const DENIED: &str = "Unlock Private and check this app’s account permission in Wallets.";

pub(super) async fn dispatch(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    name: &str,
    args: &Value,
) -> Result<Value, DoorFailure> {
    let denied = || DoorFailure::forbidden("wallet_access_denied", DENIED);
    let Ok((state, id, Some(revision))) = CONTEXT_CALL.try_with(Clone::clone) else {
        return Err(denied());
    };
    if id != app_id {
        return Err(denied());
    }
    let action = match name {
        LIST if args.is_null() || args.as_object().is_some_and(|o| o.is_empty()) => None,
        PROPOSE => Some(Proposal::parse(args)?),
        _ => return Err(DoorFailure::invalid("This tool takes no arguments.")),
    };
    let epoch = backend.wallet_access_epoch().ok_or_else(denied)?;
    let b = Arc::clone(backend);
    let value = super::spawn_mcp_blocking("wallet_access_error", move || {
        let active = || b.wallet_access_epoch() == Some(epoch)
            && state.check_registration(app_id, revision).is_ok();
        let blocked = || (403, "wallet_access_denied", DENIED.to_owned());
        if !active() { return Err(blocked()); }
        let wallet = WalletAccess::at(&b.taskmarket_data_dir());
        let reply = if let Some((tx, amount)) = action {
            let proposal = wallet.propose(app_id, tx.account_id, &tx.recipient, amount, tx.request_id, active)
                .map_err(|_| {
                    let message = "Check wallet access, recipient, draft limit and request ID. \
                        Reuse the same ID for identical retries only.";
                    (403, "wallet_proposal_refused", message.to_owned())
                })?;
            if proposal.created { b.on_wallet_proposal(); }
            json!({"proposalId":proposal.id, "status":"draft_saved", "requiresOwnerReview":true, "canExecute":false})
        } else {
            let accounts = wallet.authorized(app_id).map_err(|_| blocked())?
                .into_iter().map(|row| json!({
                    "accountId":row.account_id, "address":row.address,
                    "canPropose":row.access == Access::Propose, "expiresAt":row.expires_at
                })).collect::<Vec<_>>();
            json!({"chainId":8453, "asset":"USDC", "accounts":accounts, "canExecute":false})
        };
        if !active() { return Err(blocked()); }
        Ok(reply)
    }).await?;
    super::check_context_request(app_id)?;
    if backend.wallet_access_epoch() != Some(epoch) {
        return Err(denied());
    }
    Ok(value)
}

#[test]
fn wallet_access_parser_rejects_ambiguous_amounts_and_authority_fields() {
    let valid = json!({
        "accountId":Uuid::new_v4(),"recipient":"0x1111111111111111111111111111111111111111",
        "amountMicroUsdc":"1250000","requestId":Uuid::new_v4()
    });
    assert_eq!(Proposal::parse(&valid).unwrap().1, 1_250_000);
    for amount in [
        json!(0),
        json!(1),
        json!("0"),
        json!("01"),
        json!("1e6"),
        json!("1.2"),
        json!("-1"),
        json!("18446744073709551616"),
    ] {
        let mut bad = valid.clone();
        bad["amountMicroUsdc"] = amount;
        assert!(Proposal::parse(&bad).is_err());
    }
    for key in [
        "appId",
        "callerLabel",
        "calldata",
        "chainId",
        "spender",
        "summary",
        "execute",
    ] {
        let mut bad = valid.clone();
        bad[key] = json!("untrusted");
        assert!(Proposal::parse(&bad).is_err());
    }
}
