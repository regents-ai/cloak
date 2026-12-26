//! Local connected apps can submit only a structured draft. No wallet adapter is attached.
use super::{
    Arc, ContextBackend, ContextDraftRequest, ContextPermissionScope, DoorFailure, Uuid, Value,
    authorize_scope_grant, json, mcp_tool_def, validate_and_write_draft,
};
use cloak_core::starfish_proposal::{ACTIONS, ASSETS, from_arguments};

pub(super) const TOOL: &str = "cloak_starfish_propose_tx";

pub(super) fn tool_definition() -> Value {
    mcp_tool_def(
        TOOL,
        "Save an unsigned Starfish Beta proposal for Ethereum in Private Inbox. Requires \
         draft_starfish_tx. For deposit supply asset and token amount only. For send or withdraw \
         supply asset, pool share amount and full recipient. Emergency exit takes only action and \
         covers every asset. The draft stores the supplied details. Never provide secrets. \
         Cannot access a wallet, approve, sign or broadcast.",
        json!({
            "action": {"type":"string", "enum":ACTIONS},
            "asset": {"type":"string", "enum":ASSETS},
            "amount": {
                "type":"string", "maxLength":21,
                "description":"Positive decimal with up to eight fractional digits. No exponent."
            },
            "recipient": {
                "type":"string", "maxLength":2515,
                "description":"Full tacit2: Beta address for send, 0x address for withdraw."
            }
        }),
        &["action"],
        true,
    )
}

pub(super) async fn dispatch(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    args: &Value,
) -> Result<Value, DoorFailure> {
    let proposal = from_arguments(args)
        .map_err(|msg| DoorFailure::bad_request("invalid_starfish_proposal", msg))?;
    let grant = authorize_scope_grant(
        backend,
        app_id,
        app_name,
        ContextPermissionScope::DraftStarfishTx,
        "Drafts include the action, asset, amount and full recipient address when supplied. \
         This permission gives no wallet access. Only you can approve a transaction separately.",
    )
    .await?;
    if grant.allowed_output_folder.is_some() {
        return Err(DoorFailure::forbidden(
            "folder_not_approved",
            "Starfish proposals can only go to Private Inbox.",
        ));
    }
    let request = ContextDraftRequest {
        title: "Starfish Beta · Review proposal".into(),
        content: proposal.inbox_text(),
        destination: Some("inbox".into()),
        folder_path: None,
    };
    let saved = validate_and_write_draft(backend, app_id, app_name, &request, None)?;
    Ok(json!({
        "status":"draft_saved", "inboxItemId":saved.inbox_item_id,
        "requiresOwnerReview":true, "canExecute":false
    }))
}
