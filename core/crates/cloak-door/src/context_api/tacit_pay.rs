//! Review public inputs only. This module has no wallet or journal adapter.
use super::{
    Arc, ContextBackend, ContextDraftRequest, ContextPermissionScope, Deserialize, DoorFailure,
    Uuid, Value, authorize_scope_grant, json, mcp_tool_def, validate_and_write_draft,
};

pub(super) const CHECK: &str = "cloak_tacit_check_pay";
pub(super) const DRAFT: &str = "cloak_tacit_draft_pay";

fn tool(name: &str, description: &str) -> Value {
    mcp_tool_def(
        name,
        description,
        json!({
            "address": {
                "type": "string", "maxLength": 432,
                "description": "Public tacit1 or bp1 address only. Never send links or secrets."
            },
            "amountEth": {
                "type": "string", "maxLength": 40,
                "description": "Positive decimal ETH, up to 18 fractional digits."
            },
            "chainId": {"type": "integer", "enum": [1]}
        }),
        &["address", "amountEth", "chainId"],
        true,
    )
}

pub(super) fn check_tool() -> Value {
    tool(
        CHECK,
        "Check a Tacit Pay address format and exact ETH amount offline on Ethereum. \
         Requires check_tacit_pay. No saved data, wallet access or network. Returns a comparison code only for review.",
    )
}

pub(super) fn draft_tool() -> Value {
    tool(
        DRAFT,
        "Save an Ethereum Tacit Pay review with amount and comparison code in Private Inbox \
         using draft_tacit_pay. Omits the address. Cannot approve, sign or send a payment.",
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input<'a> {
    address: &'a str,
    amount_eth: &'a str,
    chain_id: u64,
}

pub(super) async fn dispatch(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    name: &str,
    args: &Value,
) -> Result<Value, DoorFailure> {
    let input = Input::deserialize(args).map_err(|_| {
        DoorFailure::bad_request(
            "invalid_tacit_pay",
            "Supply only address, amountEth as a decimal string, and chainId 1.",
        )
    })?;
    let review = cloak_core::tacit_pay::review(input.address, input.amount_eth, input.chain_id)
        .map_err(|msg| DoorFailure::bad_request("invalid_tacit_pay", msg))?;
    let (scope, detail) = match name {
        CHECK => (
            ContextPermissionScope::CheckTacitPay,
            "Check only the address and ETH amount supplied by this app. No wallet access.",
        ),
        DRAFT => (
            ContextPermissionScope::DraftTacitPay,
            "Save the ETH amount and comparison code without the address. No wallet access or payment.",
        ),
        _ => {
            return Err(DoorFailure::bad_request(
                "unknown_tool",
                "Unknown Pay tool.",
            ));
        }
    };
    let grant = authorize_scope_grant(backend, app_id, app_name, scope, detail).await?;
    if grant.allowed_output_folder.is_some() {
        return Err(DoorFailure::forbidden(
            "folder_not_approved",
            "Folder grants cannot be used for Tacit Pay reviews.",
        ));
    }
    if name == CHECK {
        return Ok(json!({
            "status": "format_checked", "asset": "ETH", "chainId": 1,
            "review": review, "notice": review.notice(), "canExecute": false
        }));
    }
    let request = ContextDraftRequest {
        title: "Tacit Pay · Review only".into(),
        content: review.inbox_text(),
        destination: Some("inbox".into()),
        folder_path: None,
    };
    let receipt = validate_and_write_draft(backend, app_id, app_name, &request, None)?;
    Ok(json!({
        "status": "draft_saved", "receipt": receipt,
        "reviewCode": review.review_code, "canExecute": false
    }))
}
