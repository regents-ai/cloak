//! Host-side Local Context API (`/v1/context/*`) & Streamable HTTP MCP (`/v1/context/mcp`).

use std::path::PathBuf;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, CheckStatus, ContextPermissionScope, OpKind,
    PermissionCheckOutcome, PermissionDuration, PrepareOpRequest, PrivacyShield, ProjectProfile,
    TaskCheckSpec, TaskFilter, TaskmarketController, detect_system_memory_gib,
    parse_rich_task_detail, parse_rich_task_list, recommend_model_for_task, storage,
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
    fn taskmarket_data_dir(&self) -> PathBuf { storage::default_data_dir() }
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
        "mcpTools": ["cloak_get_profile", "cloak_search_library", "cloak_get_memory", "cloak_get_projects", "cloak_write_draft", "cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions", "cloak_tm_stage_and_check", "cloak_tm_propose_action"]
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
    handle_mcp_jsonrpc_scoped(backend, app_id, app_name, body, None, false).await.0
}

pub async fn handle_mcp_jsonrpc_scoped(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    body: &[u8],
    allowed_tools: Option<&[String]>,
    redact_secrets_on_response: bool,
) -> (Response, usize) {
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return (rpc_err(Value::Null, -32700, "Parse error", None), 0);
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let all_tools = vec![
        json!({"name": "cloak_get_profile", "description": "Read approved categories from the user's local Portable AI Profile.", "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "cloak_search_library", "description": "Search approved local Library files on this PC.", "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 20}}, "required": ["query"]}}),
        json!({"name": "cloak_get_memory", "description": "Read local USER.md and MEMORY.md notes.", "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "cloak_get_projects", "description": "Read saved local Cloak project profiles.", "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "cloak_write_draft", "description": "Write a new non-overwriting Markdown draft into Private Inbox or an approved output Library folder (secrets are blocked).", "inputSchema": {"type": "object", "properties": {"title": {"type": "string"}, "content": {"type": "string"}, "destination": {"type": "string", "enum": ["inbox", "folder"]}, "folderPath": {"type": "string"}}, "required": ["title", "content"]}}),
        json!({"name": "cloak_tm_list_tasks", "description": "Read-only: list live Taskmarket tasks with economics, eligibility, and prompt-injection safety.", "inputSchema": {"type": "object", "properties": {"status": {"type": "string"}, "mode": {"type": "string"}, "tags": {"type": "string"}, "q": {"type": "string"}, "limit": {"type": "integer"}, "chainId": {"type": "integer"}}}}),
        json!({"name": "cloak_tm_get_task", "description": "Read-only: inspect a Taskmarket task, get local model recommendation & playbook hints, and optionally create an isolated workspace.", "inputSchema": {"type": "object", "properties": {"taskId": {"type": "string"}, "createWorkspace": {"type": "boolean"}}, "required": ["taskId"]}}),
        json!({"name": "cloak_tm_list_submissions", "description": "Read-only: list submissions and artifact metadata for a Taskmarket task.", "inputSchema": {"type": "object", "properties": {"taskId": {"type": "string"}}, "required": ["taskId"]}}),
        json!({"name": "cloak_tm_stage_and_check", "description": "Local-only: stage a deliverable artifact, run narrow structured checks + PrivacyShield leak scan, and return exact failing checks for self-repair.", "inputSchema": {"type": "object", "properties": {"taskId": {"type": "string"}, "sourcePath": {"type": "string"}, "fileName": {"type": "string"}, "mimeType": {"type": "string"}, "role": {"type": "string"}, "checks": {"type": "array"}}, "required": ["taskId", "sourcePath"]}}),
        json!({"name": "cloak_tm_propose_action", "description": "Propose-only: prepare an unapproved Taskmarket operation awaiting human + biometric approval in Cloak GUI. Never executes or accesses wallet keys.", "inputSchema": {"type": "object", "properties": {"kind": {"type": "string"}, "taskId": {"type": "string"}, "workerAddress": {"type": "string"}, "submissionId": {"type": "string"}, "artifactId": {"type": "string"}, "body": {"type": "object"}, "escrowMicroUsd": {"type": "integer"}, "feeCeilingMicroUsd": {"type": "integer"}}, "required": ["kind"]}}),
    ];
    let mut all_tools = all_tools;
    all_tools.extend(cloak_core::local_ai_mcp_tool_definitions());
    match method {
        "initialize" => (rpc_ok(id, json!({
            "protocolVersion": "2025-03-26",
            "serverInfo": {"name": "regents-cloak-context", "version": "0.9.7"},
            "capabilities": {"tools": {}}
        })), 0),
        "tools/list" => {
            let tools: Vec<Value> = match allowed_tools {
                Some(allow) => all_tools.into_iter().filter(|t| {
                    let n = t["name"].as_str().unwrap_or("");
                    allow.iter().any(|a| a == n) && cloak_core::HERMES_REMOTE_MCP_SAFE_TOOLS.contains(&n)
                }).collect(),
                None => all_tools,
            };
            (rpc_ok(id, json!({"tools": tools})), 0)
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if let Some(allow) = allowed_tools
                && (!allow.iter().any(|a| a == name) || !cloak_core::HERMES_REMOTE_MCP_SAFE_TOOLS.contains(&name))
            {
                return (rpc_err(id, -32003, format!("Tool '{name}' is not enabled on this Remote MCP Bridge lease."), Some(json!({"code": "remote_mcp_tool_forbidden"}))), 0);
            }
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
                "cloak_tm_list_tasks" | "cloak_tm_get_task" | "cloak_tm_list_submissions" | "cloak_tm_stage_and_check" | "cloak_tm_propose_action" => {
                    handle_tm_mcp_tool(backend, app_id, app_name, name, &args).await
                }
                "cloak_models_matrix" | "cloak_models_adopt_scan" | "cloak_sessions_import_scrub"
                | "cloak_kv_cache_inspect" | "cloak_lora_plan_or_propose"
                | "cloak_speculative_check" | "cloak_routines_manage" => {
                    let home = cloak_core::user_home_dir().unwrap_or_else(|| backend.taskmarket_data_dir());
                    cloak_core::dispatch_local_ai_mcp_tool(
                        &backend.taskmarket_data_dir(), &home, name, &args, cloak_core::SecurityProfile::LocalOnly,
                    ).map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, "local_ai_mcp_error", e))
                }
                _ => return (rpc_err(id, -32601, format!("Unknown tool '{name}'"), None), 0),
            };
            match outcome {
                Ok(mut data) => {
                    let mut redacted = 0usize;
                    if redact_secrets_on_response {
                        let raw = serde_json::to_vec(&data).unwrap_or_default();
                        let (clean, n) = cloak_core::redact_remote_mcp_json_secrets(&raw);
                        if n > 0 && let Ok(v) = serde_json::from_slice::<Value>(&clean) { data = v; redacted = n; }
                    }
                    (rpc_ok(id, json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default()}], "structuredContent": data})), redacted)
                }
                Err(err) => (rpc_err(id, -32003, err.message, Some(json!({"code": err.code}))), 0),
            }
        }
        _ => (rpc_err(id, -32601, format!("Method '{method}' not found"), None), 0),
    }
}

fn tm_door_err(e: impl std::fmt::Display) -> DoorFailure { DoorFailure::new(StatusCode::BAD_REQUEST, "taskmarket_error", e.to_string()) }
fn tm_req_str<'a>(args: &'a Value, k: &str) -> Result<&'a str, DoorFailure> {
    args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", format!("{k} is required")))
}

fn is_sensitive_staging_path(data_dir: &std::path::Path, candidate: &std::path::Path) -> bool {
    let Ok(canon) = std::fs::canonicalize(candidate) else {
        return true;
    };
    if let Ok(tm_dir) = std::fs::canonicalize(data_dir.join("taskmarket")) {
        let workspaces_dir = tm_dir.join("workspaces");
        if canon.starts_with(&tm_dir) && !canon.starts_with(&workspaces_dir) {
            return true;
        }
    }
    let low = canon.to_string_lossy().to_ascii_lowercase();
    let fname = canon
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    const BLOCKED_SUBSTRS: &[&str] = &[
        "wallet.seal",
        "legal-receipts.seal",
        "pending-pay-",
        "spend-ledger",
        "credentials",
        ".cloakvault",
        "cli-wallet",
        "/.ssh/",
        "\\.ssh\\",
        "/.aws/",
        "\\.aws\\",
        "/.gnupg/",
        "\\.gnupg\\",
        "keychain",
    ];
    if BLOCKED_SUBSTRS.iter().any(|p| low.contains(p)) {
        return true;
    }
    fname == ".env"
        || fname.starts_with(".env.")
        || fname == "id_rsa"
        || fname == "id_ed25519"
        || fname == "id_ecdsa"
        || fname.ends_with(".pem")
        || fname.ends_with(".p12")
        || fname.ends_with(".pfx")
        || fname.ends_with(".seal")
}

async fn handle_tm_mcp_tool(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    name: &str,
    args: &Value,
) -> Result<Value, DoorFailure> {
    let data_dir = backend.taskmarket_data_dir();
    let mut c = TaskmarketController::open(data_dir.clone()).map_err(tm_door_err)?;
    if !c.config.enabled {
        return Err(DoorFailure::new(
            StatusCode::FORBIDDEN,
            "taskmarket_disabled",
            "Taskmarket is disabled in Cloak settings; enable Taskmarket before invoking MCP Taskmarket tools.",
        ));
    }
    match name {
        "cloak_tm_list_tasks" => {
            let mut filter: TaskFilter = serde_json::from_value(args.clone()).unwrap_or_default();
            if filter.chain_id.is_none() {
                filter.chain_id = Some(c.config.chain_id);
            }
            let auth = c.resolve_read_auth(None);
            let raw = c.build_adapter(0).map_err(tm_door_err)?.list_tasks(&filter, auth.as_ref()).await.map_err(tm_door_err)?;
            let tasks = parse_rich_task_list(&raw, Utc::now());
            Ok(json!({ "count": tasks.len(), "tasks": tasks }))
        }
        "cloak_tm_get_task" => {
            let auth = c.resolve_read_auth(None);
            let raw = c.build_adapter(0).map_err(tm_door_err)?.get_task(tm_req_str(args, "taskId")?, auth.as_ref()).await.map_err(tm_door_err)?;
            let detail = parse_rich_task_detail(&raw, Utc::now());
            let workspace = if args.get("createWorkspace").and_then(Value::as_bool).unwrap_or(false) { Some(c.create_isolated_workspace(&detail).map_err(tm_door_err)?) } else { None };
            let rec = recommend_model_for_task(&detail, detect_system_memory_gib().unwrap_or(16), &[]);
            let examples = c.match_playbook_examples(detail.summary.category.as_deref().unwrap_or(""), &detail.summary.tags, 3);
            Ok(json!({ "task": detail, "workspace": workspace, "recommendation": rec, "playbookExamples": examples }))
        }
        "cloak_tm_list_submissions" => c.list_submissions_and_verify(tm_req_str(args, "taskId")?, None).await.map_err(tm_door_err),
        "cloak_tm_stage_and_check" => {
            let (tid, src) = (tm_req_str(args, "taskId")?, tm_req_str(args, "sourcePath")?);
            let _grant = authorize_scope_grant(
                backend,
                app_id,
                app_name,
                ContextPermissionScope::ReadLibraryFiles,
                &format!("MCP tool cloak_tm_stage_and_check ({tid}: {src})"),
            )
            .await?;
            let path = PathBuf::from(src);
            if is_sensitive_staging_path(&data_dir, &path) {
                return Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", "Refusing to stage sensitive credential, key, or Taskmarket internal paths."));
            }
            let fname = args.get("fileName").and_then(Value::as_str).map(str::to_string).or_else(|| path.file_name().and_then(|n| n.to_str()).map(str::to_string)).unwrap_or_else(|| "artifact.bin".into());
            let checks: Vec<TaskCheckSpec> = args.get("checks").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            let art = c.stage_artifact(tid, &path, &fname, args.get("mimeType").and_then(Value::as_str).unwrap_or("application/octet-stream"), args.get("role").and_then(Value::as_str).unwrap_or("final"), &checks).map_err(tm_door_err)?;
            let failing: Vec<_> = art.check_report.results.iter().filter(|r| r.status != CheckStatus::Passed).cloned().collect();
            Ok(json!({
                "artifact": art,
                "passedChecks": art.check_report.passed,
                "failingChecks": failing,
                "leakScan": art.leak_scan,
                "binaryUnscanned": art.leak_scan.binary_unscanned,
                "readyToPropose": art.check_report.passed && art.leak_scan.passed && art.leak_scan.secret_count == 0
            }))
        }
        "cloak_tm_propose_action" => {
            let req: PrepareOpRequest = serde_json::from_value(args.clone()).map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", format!("invalid propose args: {e}")))?;
            if matches!(req.kind, OpKind::Withdraw | OpKind::SetWithdrawalAddress) { return Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", "Owner-only withdrawal actions cannot be proposed via MCP.")); }
            let op = c.prepare_op(req).map_err(tm_door_err)?;
            Ok(json!({ "operation": op, "status": "awaiting_human_approval", "note": "Proposed only. Human + biometric approval in Cloak GUI is required before execution." }))
        }
        _ => Err(DoorFailure::new(StatusCode::BAD_REQUEST, "unknown_tool", format!("Unknown tool '{name}'"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    struct DummyBackend { data_dir: PathBuf, allow_library_read: bool }
    impl ContextBackend for DummyBackend {
        fn check_permission(&self, _: Uuid, _: &str, scope: ContextPermissionScope) -> PermissionCheckOutcome {
            if self.allow_library_read && scope == ContextPermissionScope::ReadLibraryFiles {
                PermissionCheckOutcome::Allowed {
                    grant: cloak_core::PermissionGrant {
                        id: Uuid::nil(),
                        app_id: Uuid::nil(),
                        app_name: "test-agent".into(),
                        scope: ContextPermissionScope::ReadLibraryFiles,
                        duration: PermissionDuration::UntilRevoked,
                        granted_at: Utc::now(),
                        expires_at: None,
                        remaining_uses: None,
                        allowed_profile_categories: vec![],
                        allowed_output_folder: None,
                        inference_budget_micro_usd: None,
                        inference_spent_micro_usd: 0,
                    },
                }
            } else {
                PermissionCheckOutcome::NeedsPrompt
            }
        }
        fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, ContextPermissionDecision> { Box::pin(async { ContextPermissionDecision { allowed: false, duration: None, allowed_profile_categories: vec![] } }) }
        fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String> { Ok(vec![]) }
        fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
        fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> { vec![] }
        fn read_memory(&self) -> ContextMemorySnapshot { ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() } }
        fn read_projects(&self) -> Vec<ProjectProfile> { vec![] }
        fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> { vec![] }
        fn taskmarket_data_dir(&self) -> PathBuf { self.data_dir.clone() }
    }
    async fn call_mcp(b: &Arc<dyn ContextBackend>, body: Value) -> Value {
        let resp = handle_mcp_jsonrpc(b, Uuid::nil(), "test-agent", body.to_string().as_bytes()).await;
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
    }
    #[tokio::test]
    async fn mcp_taskmarket_tools_are_read_and_propose_only_with_leak_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let denied_backend: Arc<dyn ContextBackend> = Arc::new(DummyBackend { data_dir: tmp.path().to_path_buf(), allow_library_read: false });
        let b: Arc<dyn ContextBackend> = Arc::new(DummyBackend { data_dir: tmp.path().to_path_buf(), allow_library_read: true });
        let list = call_mcp(&denied_backend, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for n in ["cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions", "cloak_tm_stage_and_check", "cloak_tm_propose_action"] { assert!(names.contains(&n)); }
        // Disabled by default -> MCP tools fail closed!
        let disabled = call_mcp(&denied_backend, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"claimTask","taskId":"t1","body":{}}}})).await;
        assert_eq!(disabled["error"]["data"]["code"], json!("taskmarket_disabled"));

        // Enable Taskmarket (still LocalOnly)
        {
            let mut c = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
            c.update_config(cloak_core::TaskmarketConfigPatch { enabled: Some(true), ..Default::default() }).unwrap();
            c.create_dedicated_wallet().unwrap();
        }
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"cloak_tm_list_tasks","arguments":{}}})).await.get("error").is_some());

        // WL3: Unapproved caller MUST be denied on cloak_tm_stage_and_check before reading/staging any host file!
        let unauth_file = tmp.path().join("notes.txt");
        std::fs::write(&unauth_file, "hello").unwrap();
        let unauth = call_mcp(&denied_backend, json!({"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t1","sourcePath":unauth_file}}})).await;
        assert_eq!(unauth["error"]["data"]["code"], json!("permission_denied"));

        // Sensitive paths (wallet.seal, .env, symlink to wallet.seal) MUST still be blocked even when granted!
        let seal_path = tmp.path().join("taskmarket").join("wallet.seal");
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t1","sourcePath":seal_path}}})).await.get("error").is_some());
        let env_path = tmp.path().join(".env");
        std::fs::write(&env_path, "SECRET=123").unwrap();
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t1","sourcePath":env_path}}})).await.get("error").is_some());
        #[cfg(unix)]
        {
            let link = tmp.path().join("innocent.txt");
            std::os::unix::fs::symlink(&seal_path, &link).unwrap();
            assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t1","sourcePath":link}}})).await.get("error").is_some());
        }

        // Binary file is marked binaryUnscanned = true and readyToPropose = false!
        let bin = tmp.path().join("img.bin");
        std::fs::write(&bin, [0xffu8, 0xfe, 0x00, 0x01]).unwrap();
        let bin_sc = &call_mcp(&b, json!({"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t1","sourcePath":bin}}})).await["result"]["structuredContent"];
        assert_eq!(bin_sc["binaryUnscanned"], json!(true));
        assert_eq!(bin_sc["readyToPropose"], json!(false));

        let leak = tmp.path().join("bad.json");
        std::fs::write(&leak, format!("{{\"k\":\"{}_{}\"}}", "sk_live", "0123456789abcdefghijklmno")).unwrap();
        let sc = &call_mcp(&b, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t1","sourcePath":leak,"checks":[{"kind":"jsonValid"}]}}})).await["result"]["structuredContent"];
        assert_eq!((sc["passedChecks"].clone(), sc["readyToPropose"].clone(), sc["leakScan"]["secretCount"].as_u64().unwrap() >= 1), (json!(true), json!(false), true));
        let op = &call_mcp(&b, json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"claimTask","taskId":"t1","body":{"workerAddress":"0x000000000000000000000000000000000000dEaD"}}}})).await["result"]["structuredContent"]["operation"];
        assert_eq!((op["phase"].clone(), op["approvedByHuman"].clone(), op["biometricVerified"].clone()), (json!("prepared"), json!(false), json!(false)));
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"withdraw","body":{}}}})).await.get("error").is_some());

        // Paused blocks new claims via MCP!
        {
            let mut c = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
            c.update_config(cloak_core::TaskmarketConfigPatch { paused: Some(true), ..Default::default() }).unwrap();
        }
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"claimTask","taskId":"t2","body":{}}}})).await.get("error").is_some());
    }
}
