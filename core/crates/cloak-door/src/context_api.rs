//! Host-side Local Context API (`/v1/context/*`) & Streamable HTTP MCP (`/v1/context/mcp`).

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
    #[serde(default)]
    pub destination: Option<String>,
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

pub trait ContextBackend: Send + Sync {
    fn check_permission(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope) -> PermissionCheckOutcome;
    fn prompt_user<'a>(&'a self, app_id: Uuid, app_name: &'a str, scope: ContextPermissionScope, detail: &'a str) -> BoxFuture<'a, ContextPermissionDecision>;
    fn record_grant_and_consume(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, decision: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String>;
    fn record_denial(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, detail: &str);
    fn read_profile(&self, allowed_categories: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry>;
    fn read_memory(&self) -> ContextMemorySnapshot;
    fn read_projects(&self) -> Vec<ProjectProfile>;
    fn search_library(&self, query: &str, limit: usize) -> Vec<ContextSearchHit>;

    fn write_draft(&self, _app_id: Uuid, _app_name: &str, _request: &ContextDraftRequest, _allowed_output_folder: Option<&str>) -> Result<ContextDraftResult, DoorFailure> {
        Err(DoorFailure::new(StatusCode::NOT_IMPLEMENTED, "write_drafts_unavailable", "Draft writing is not attached to this Context API backend."))
    }
    fn active_inference_budget_remaining_micro_usd(&self, _app_id: Uuid) -> Option<u64> { None }
    fn reserve_inference_budget(&self, _app_id: Uuid, _max_micro_usd: u64) -> Result<Option<Uuid>, String> { Ok(None) }
    fn settle_inference_budget_hold(&self, _hold_id: Uuid, _actual_micro_usd: u64) {}
    fn charge_ambiguous_inference_budget_hold(&self, _hold_id: Uuid) {}
    fn release_inference_budget_hold(&self, _hold_id: Uuid) {}
    fn record_inference_spend(&self, _app_id: Uuid, _micro_usd: u64) {}
}

pub async fn authorize_scope_grant(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    scope: ContextPermissionScope,
    detail: &str,
) -> Result<AuthorizedScopeGrant, DoorFailure> {
    if scope.is_hard_blocked() {
        let _ = backend.check_permission(app_id, app_name, scope);
        return Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden",
            format!("{} is permanently blocked by Cloak's Personal Permission Center.", scope.title())));
    }
    match backend.check_permission(app_id, app_name, scope) {
        PermissionCheckOutcome::Allowed { grant } => Ok(AuthorizedScopeGrant {
            allowed_profile_categories: grant.allowed_profile_categories,
            allowed_output_folder: grant.allowed_output_folder,
        }),
        PermissionCheckOutcome::HardBlocked { reason } => Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", reason)),
        PermissionCheckOutcome::NeedsPrompt => {
            let decision = backend.prompt_user(app_id, app_name, scope, detail).await;
            if !decision.allowed {
                backend.record_denial(app_id, app_name, scope, "Denied or timed out in Permission Center.");
                return Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_denied", format!("Access to {} was denied.", scope.title())));
            }
            let cats = backend.record_grant_and_consume(app_id, app_name, scope, &decision)
                .map_err(|msg| DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", msg))?;
            Ok(AuthorizedScopeGrant { allowed_profile_categories: cats, allowed_output_folder: None })
        }
    }
}

pub async fn authorize_scope(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    scope: ContextPermissionScope,
    detail: &str,
) -> Result<Vec<AiProfileCategory>, DoorFailure> {
    authorize_scope_grant(backend, app_id, app_name, scope, detail).await.map(|g| g.allowed_profile_categories)
}

pub fn validate_and_write_draft(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    req: &ContextDraftRequest,
    allowed_output_folder: Option<&str>,
) -> Result<ContextDraftResult, DoorFailure> {
    let (title, content) = (req.title.trim(), req.content.trim());
    if title.is_empty() || content.is_empty() {
        return Err(DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Draft title and content are required."));
    }
    if title.chars().count() > 140 || content.chars().count() > 64_000 {
        return Err(DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Draft exceeds size limits (max 140 title chars / 64,000 content chars)."));
    }
    let mut kinds: Vec<String> = PrivacyShield::detect_secrets(title)
        .into_iter()
        .chain(PrivacyShield::detect_secrets(content))
        .map(|s| s.kind)
        .collect();
    if !kinds.is_empty() {
        kinds.sort();
        kinds.dedup();
        return Err(DoorFailure::new(StatusCode::BAD_REQUEST, "secret_detected",
            format!("Cloak blocked writing a draft containing sensitive credentials ({}).", kinds.join(", "))));
    }
    backend.write_draft(app_id, app_name, req, allowed_output_folder)
}

pub fn capabilities_json() -> Value {
    json!({
        "schema": "regents-cloak.context-api.v1",
        "timestamp": Utc::now().to_rfc3339(),
        "endpoints": {
            "capabilities": "/v1/context/capabilities", "profile": "/v1/context/profile",
            "memory": "/v1/context/memory", "projects": "/v1/context/projects",
            "search": "/v1/context/search", "drafts": "/v1/context/drafts", "mcp": "/v1/context/mcp"
        },
        "grantableScopes": ["read_library_files", "read_ai_profile", "read_memory", "read_projects", "write_drafts"],
        "hardBlockedScopes": ["read_financial_info", "external_publication"],
        "mcpTools": ["cloak_get_profile", "cloak_search_library", "cloak_get_memory", "cloak_get_projects", "cloak_write_draft"]
    })
}

pub fn json_ok(val: Value) -> Response {
    (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/json")], serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec())).into_response()
}

fn rpc_ok(id: Value, result: Value) -> Response { json_ok(json!({"jsonrpc": "2.0", "id": id, "result": result})) }
fn rpc_err(id: Value, code: i32, msg: impl Into<String>, data: Option<Value>) -> Response {
    let mut err = json!({"code": code, "message": msg.into()});
    if let Some(d) = data { err["data"] = d; }
    json_ok(json!({"jsonrpc": "2.0", "id": id, "error": err}))
}

pub async fn handle_mcp_jsonrpc(backend: &Arc<dyn ContextBackend>, app_id: Uuid, app_name: &str, body: &[u8]) -> Response {
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return rpc_err(Value::Null, -32700, "Parse error", None);
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    match method {
        "initialize" => rpc_ok(id, json!({
            "protocolVersion": "2025-03-26",
            "serverInfo": {"name": "regents-cloak-context", "version": "0.8.0"},
            "capabilities": {"tools": {}}
        })),
        "tools/list" => rpc_ok(id, json!({"tools": [
            {"name": "cloak_get_profile", "description": "Read approved categories from the user's local Portable AI Profile.", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "cloak_search_library", "description": "Search approved local Library files on this PC.", "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 20}}, "required": ["query"]}},
            {"name": "cloak_get_memory", "description": "Read local USER.md and MEMORY.md notes.", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "cloak_get_projects", "description": "Read saved local Cloak project profiles.", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "cloak_write_draft", "description": "Write a new non-overwriting Markdown draft into Private Inbox or an approved output Library folder (secrets are blocked).", "inputSchema": {"type": "object", "properties": {"title": {"type": "string"}, "content": {"type": "string"}, "destination": {"type": "string", "enum": ["inbox", "folder"]}, "folderPath": {"type": "string"}}, "required": ["title", "content"]}},
        ]})),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            let outcome: Result<Value, DoorFailure> = match name {
                "cloak_get_profile" => authorize_scope(backend, app_id, app_name, ContextPermissionScope::ReadAiProfile, "MCP tool cloak_get_profile").await
                    .map(|cats| json!({"entries": backend.read_profile((!cats.is_empty()).then_some(cats.as_slice()))})),
                "cloak_search_library" => {
                    let query = args.get("query").and_then(Value::as_str).unwrap_or("").trim();
                    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(8).clamp(1, 20) as usize;
                    authorize_scope(backend, app_id, app_name, ContextPermissionScope::ReadLibraryFiles, &format!("MCP tool cloak_search_library ({query})")).await
                        .map(|_| json!({"hits": backend.search_library(query, limit)}))
                }
                "cloak_get_memory" => authorize_scope(backend, app_id, app_name, ContextPermissionScope::ReadMemory, "MCP tool cloak_get_memory").await
                    .map(|_| serde_json::to_value(backend.read_memory()).unwrap_or(json!({}))),
                "cloak_get_projects" => authorize_scope(backend, app_id, app_name, ContextPermissionScope::ReadProjects, "MCP tool cloak_get_projects").await
                    .map(|_| json!({"projects": backend.read_projects()})),
                "cloak_write_draft" => {
                    let str_arg = |k: &str| args.get(k).and_then(Value::as_str).map(ToString::to_string);
                    let draft_req = ContextDraftRequest {
                        title: str_arg("title").unwrap_or_default(),
                        content: str_arg("content").unwrap_or_default(),
                        destination: str_arg("destination"),
                        folder_path: str_arg("folderPath").or_else(|| str_arg("folder_path")),
                    };
                    match authorize_scope_grant(backend, app_id, app_name, ContextPermissionScope::WriteDrafts, &format!("MCP tool cloak_write_draft ({})", draft_req.title.trim())).await {
                        Ok(grant) => validate_and_write_draft(backend, app_id, app_name, &draft_req, grant.allowed_output_folder.as_deref())
                            .map(|res| serde_json::to_value(res).unwrap_or(json!({}))),
                        Err(e) => Err(e),
                    }
                }
                _ => return rpc_err(id, -32601, format!("Unknown tool '{name}'"), None),
            };
            match outcome {
                Ok(data) => rpc_ok(id, json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default()}], "structuredContent": data})),
                Err(err) => rpc_err(id, -32003, err.message, Some(json!({"code": err.code}))),
            }
        }
        _ => rpc_err(id, -32601, format!("Method '{method}' not found"), None),
    }
}
