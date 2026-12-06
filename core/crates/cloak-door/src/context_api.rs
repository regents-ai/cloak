//! Host-side Local Context API (`/v1/context/*`) & Streamable HTTP MCP (`/v1/context/mcp`).
//!
//! Security boundary:
//! - Mounted STRICTLY on `Side::Host` (`127.0.0.1:<door_port>`) — never exposed inside the Sealed VM.
//! - Every endpoint requires a valid Connected App bearer key (`check_browser_origin` + constant-time key check).
//! - Hard-blocked scopes (`/v1/context/financial`, `/v1/context/publish`) ALWAYS fail closed with
//!   `403 permission_forbidden` and write an audit entry.
//! - Grantable scopes (`read_library_files`, `read_ai_profile`, `read_memory`, `read_projects`)
//!   check `PermissionCenter` and, when ungranted, invoke an async fail-closed `ContextBackend::request_permission`
//!   prompt (25s timeout -> Deny).

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCheckOutcome,
    PermissionDuration, PrivacyShield, ProjectProfile,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::DoorFailure;
use crate::server::BoxFuture;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPermissionPrompt {
    pub prompt_id: Uuid,
    pub app_id: Uuid,
    pub app_name: String,
    pub scope: ContextPermissionScope,
    pub scope_title: String,
    pub detail: String,
    pub timeout_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPermissionDecision {
    pub allowed: bool,
    pub duration: Option<PermissionDuration>,
    #[serde(default)]
    pub allowed_profile_categories: Vec<AiProfileCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSearchHit {
    pub path: String,
    pub title: String,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMemorySnapshot {
    pub user_md: String,
    pub memory_md: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextDraftRequest {
    pub title: String,
    pub content: String,
    /// `"inbox"` (default) or `"folder"`.
    #[serde(default)]
    pub destination: Option<String>,
    /// Optional target approved Library folder path when `destination == "folder"`.
    #[serde(default)]
    pub folder_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextDraftResult {
    pub destination: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_item_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizedScopeGrant {
    pub allowed_profile_categories: Vec<AiProfileCategory>,
    pub allowed_output_folder: Option<String>,
}

/// Host-side seam implemented by the Windows Tauri runtime (and mockable in unit tests)
/// backing `/v1/context/*` and `/v1/context/mcp`.
pub trait ContextBackend: Send + Sync {
    fn check_permission(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
    ) -> PermissionCheckOutcome;

    /// Requests interactive user approval (e.g. non-activating floating Permission HUD).
    /// Implementations MUST fail closed (`allowed: false`) on timeout (25s) or cancellation.
    fn prompt_user<'a>(
        &'a self,
        app_id: Uuid,
        app_name: &'a str,
        scope: ContextPermissionScope,
        detail: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision>;

    fn record_grant_and_consume(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        decision: &ContextPermissionDecision,
    ) -> Result<Vec<AiProfileCategory>, String>;

    fn record_denial(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        detail: &str,
    );

    fn read_profile(&self, allowed_categories: Option<&[AiProfileCategory]>)
    -> Vec<AiProfileEntry>;
    fn read_memory(&self) -> ContextMemorySnapshot;
    fn read_projects(&self) -> Vec<ProjectProfile>;
    fn search_library(&self, query: &str, limit: usize) -> Vec<ContextSearchHit>;

    /// Writes a non-overwriting secret-checked Markdown draft into Private Inbox or a granted
    /// approved Library folder (`write_drafts` scope).
    fn write_draft(
        &self,
        _app_id: Uuid,
        _app_name: &str,
        _request: &ContextDraftRequest,
        _allowed_output_folder: Option<&str>,
    ) -> Result<ContextDraftResult, DoorFailure> {
        Err(DoorFailure::new(
            StatusCode::NOT_IMPLEMENTED,
            "write_drafts_unavailable",
            "Draft writing is not attached to this Context API backend.",
        ))
    }

    /// Returns the tightest remaining temporary inference budget (micro-USD) for `app_id`, if any.
    fn active_inference_budget_remaining_micro_usd(&self, _app_id: Uuid) -> Option<u64> {
        None
    }

    /// Deducts settled cloud inference spend against any active temporary grant budget for `app_id`.
    fn record_inference_spend(&self, _app_id: Uuid, _micro_usd: u64) {}
}

/// Evaluates permission for `(app_id, scope)`, prompting interactively when needed,
/// returning both allowed profile categories and any approved output folder constraint.
pub async fn authorize_scope_grant(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    scope: ContextPermissionScope,
    detail: &str,
) -> Result<AuthorizedScopeGrant, DoorFailure> {
    if scope.is_hard_blocked() {
        let _ = backend.check_permission(app_id, app_name, scope);
        return Err(DoorFailure::new(
            StatusCode::FORBIDDEN,
            "permission_forbidden",
            format!(
                "{} is permanently blocked by Cloak's Personal Permission Center.",
                scope.title()
            ),
        ));
    }

    match backend.check_permission(app_id, app_name, scope) {
        PermissionCheckOutcome::Allowed { grant } => Ok(AuthorizedScopeGrant {
            allowed_profile_categories: grant.allowed_profile_categories,
            allowed_output_folder: grant.allowed_output_folder,
        }),
        PermissionCheckOutcome::HardBlocked { reason } => Err(DoorFailure::new(
            StatusCode::FORBIDDEN,
            "permission_forbidden",
            reason,
        )),
        PermissionCheckOutcome::NeedsPrompt => {
            let decision = backend.prompt_user(app_id, app_name, scope, detail).await;
            if !decision.allowed {
                backend.record_denial(
                    app_id,
                    app_name,
                    scope,
                    "Denied or timed out in Permission Center.",
                );
                return Err(DoorFailure::new(
                    StatusCode::FORBIDDEN,
                    "permission_denied",
                    format!("Access to {} was denied.", scope.title()),
                ));
            }
            let cats = backend
                .record_grant_and_consume(app_id, app_name, scope, &decision)
                .map_err(|msg| {
                    DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", msg)
                })?;
            Ok(AuthorizedScopeGrant {
                allowed_profile_categories: cats,
                allowed_output_folder: None,
            })
        }
    }
}

/// Evaluates permission for `(app_id, scope)`, prompting interactively when needed.
pub async fn authorize_scope(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    scope: ContextPermissionScope,
    detail: &str,
) -> Result<Vec<AiProfileCategory>, DoorFailure> {
    authorize_scope_grant(backend, app_id, app_name, scope, detail)
        .await
        .map(|g| g.allowed_profile_categories)
}

/// Validates a draft request (non-empty, bounded, zero secrets) before delegating to `ContextBackend`.
pub fn validate_and_write_draft(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    req: &ContextDraftRequest,
    allowed_output_folder: Option<&str>,
) -> Result<ContextDraftResult, DoorFailure> {
    let title = req.title.trim();
    let content = req.content.trim();
    if title.is_empty() || content.is_empty() {
        return Err(DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Draft title and content are required.",
        ));
    }
    if title.chars().count() > 140 || content.chars().count() > 64_000 {
        return Err(DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Draft exceeds size limits (max 140 title chars / 64,000 content chars).",
        ));
    }
    let mut secrets = PrivacyShield::detect_secrets(title);
    secrets.extend(PrivacyShield::detect_secrets(content));
    if !secrets.is_empty() {
        let mut kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect();
        kinds.sort();
        kinds.dedup();
        return Err(DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "secret_detected",
            format!(
                "Cloak blocked writing a draft containing sensitive credentials ({}).",
                kinds.join(", ")
            ),
        ));
    }
    backend.write_draft(app_id, app_name, req, allowed_output_folder)
}

pub fn capabilities_json() -> Value {
    json!({
        "schema": "regents-cloak.context-api.v1",
        "timestamp": Utc::now().to_rfc3339(),
        "endpoints": {
            "capabilities": "/v1/context/capabilities",
            "profile": "/v1/context/profile",
            "memory": "/v1/context/memory",
            "projects": "/v1/context/projects",
            "search": "/v1/context/search",
            "drafts": "/v1/context/drafts",
            "mcp": "/v1/context/mcp"
        },
        "grantableScopes": [
            "read_library_files",
            "read_ai_profile",
            "read_memory",
            "read_projects",
            "write_drafts"
        ],
        "hardBlockedScopes": [
            "read_financial_info",
            "external_publication"
        ],
        "mcpTools": [
            "cloak_get_profile",
            "cloak_search_library",
            "cloak_get_memory",
            "cloak_get_projects",
            "cloak_write_draft"
        ]
    })
}

pub fn json_ok(val: Value) -> Response {
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec()),
    )
        .into_response()
}

/// Handles one JSON-RPC 2.0 Streamable HTTP MCP request on `POST /v1/context/mcp`.
pub async fn handle_mcp_jsonrpc(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    body: &[u8],
) -> Response {
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return json_ok(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32700, "message": "Parse error" }
        }));
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");

    match method {
        "initialize" => json_ok(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2025-03-26",
                "serverInfo": { "name": "regents-cloak-context", "version": "0.7.0" },
                "capabilities": { "tools": {} }
            }
        })),
        "tools/list" => json_ok(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [
                    {
                        "name": "cloak_get_profile",
                        "description": "Read approved categories from the user's local Portable AI Profile.",
                        "inputSchema": { "type": "object", "properties": {} }
                    },
                    {
                        "name": "cloak_search_library",
                        "description": "Search approved local Library files on this PC.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "query": { "type": "string" },
                                "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
                            },
                            "required": ["query"]
                        }
                    },
                    {
                        "name": "cloak_get_memory",
                        "description": "Read local USER.md and MEMORY.md notes.",
                        "inputSchema": { "type": "object", "properties": {} }
                    },
                    {
                        "name": "cloak_get_projects",
                        "description": "Read saved local Cloak project profiles.",
                        "inputSchema": { "type": "object", "properties": {} }
                    },
                    {
                        "name": "cloak_write_draft",
                        "description": "Write a new non-overwriting Markdown draft into Private Inbox or an approved output Library folder (secrets are blocked).",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "content": { "type": "string" },
                                "destination": { "type": "string", "enum": ["inbox", "folder"] },
                                "folderPath": { "type": "string" }
                            },
                            "required": ["title", "content"]
                        }
                    }
                ]
            }
        })),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            let outcome: Result<Value, DoorFailure> = match name {
                "cloak_get_profile" => {
                    match authorize_scope(
                        backend,
                        app_id,
                        app_name,
                        ContextPermissionScope::ReadAiProfile,
                        "MCP tool cloak_get_profile",
                    )
                    .await
                    {
                        Ok(cats) => {
                            let filter = (!cats.is_empty()).then_some(cats.as_slice());
                            let entries = backend.read_profile(filter);
                            Ok(json!({ "entries": entries }))
                        }
                        Err(e) => Err(e),
                    }
                }
                "cloak_search_library" => {
                    let query = args
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let limit = args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(8)
                        .clamp(1, 20) as usize;
                    match authorize_scope(
                        backend,
                        app_id,
                        app_name,
                        ContextPermissionScope::ReadLibraryFiles,
                        &format!("MCP tool cloak_search_library ({query})"),
                    )
                    .await
                    {
                        Ok(_) => Ok(json!({ "hits": backend.search_library(query, limit) })),
                        Err(e) => Err(e),
                    }
                }
                "cloak_get_memory" => {
                    match authorize_scope(
                        backend,
                        app_id,
                        app_name,
                        ContextPermissionScope::ReadMemory,
                        "MCP tool cloak_get_memory",
                    )
                    .await
                    {
                        Ok(_) => {
                            Ok(serde_json::to_value(backend.read_memory()).unwrap_or(json!({})))
                        }
                        Err(e) => Err(e),
                    }
                }
                "cloak_get_projects" => {
                    match authorize_scope(
                        backend,
                        app_id,
                        app_name,
                        ContextPermissionScope::ReadProjects,
                        "MCP tool cloak_get_projects",
                    )
                    .await
                    {
                        Ok(_) => Ok(json!({ "projects": backend.read_projects() })),
                        Err(e) => Err(e),
                    }
                }
                "cloak_write_draft" => {
                    let req = ContextDraftRequest {
                        title: args
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        content: args
                            .get("content")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        destination: args
                            .get("destination")
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                        folder_path: args
                            .get("folderPath")
                            .or_else(|| args.get("folder_path"))
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                    };
                    match authorize_scope_grant(
                        backend,
                        app_id,
                        app_name,
                        ContextPermissionScope::WriteDrafts,
                        &format!("MCP tool cloak_write_draft ({})", req.title.trim()),
                    )
                    .await
                    {
                        Ok(grant) => validate_and_write_draft(
                            backend,
                            app_id,
                            app_name,
                            &req,
                            grant.allowed_output_folder.as_deref(),
                        )
                        .map(|res| serde_json::to_value(res).unwrap_or(json!({}))),
                        Err(e) => Err(e),
                    }
                }
                _ => {
                    return json_ok(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": format!("Unknown tool '{name}'") }
                    }));
                }
            };
            match outcome {
                Ok(data) => json_ok(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }],
                        "structuredContent": data
                    }
                })),
                Err(err) => json_ok(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32003, "message": err.message, "data": { "code": err.code } }
                })),
            }
        }
        _ => json_ok(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method '{method}' not found") }
        })),
    }
}
