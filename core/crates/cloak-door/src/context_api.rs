//! Host-side Local Context API (`/v1/context/*`) & Streamable HTTP MCP (`/v1/context/mcp`).

use std::path::PathBuf;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCheckOutcome,
    PermissionDuration, PrivacyShield, ProjectProfile, SecurityProfile,
    storage, taskmarket_mcp_tool_definitions,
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
    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> { None }
    fn taskmarket_gate(&self) -> Option<Arc<tokio::sync::Mutex<()>>> { None }
    fn on_taskmarket_proposal(&self, _operation: &Value) {}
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
        "mcpTools": ["cloak_get_profile", "cloak_search_library", "cloak_get_memory", "cloak_get_projects", "cloak_write_draft", "cloak_tm_status", "cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions", "cloak_tm_abstract_task", "cloak_tm_draft_task_request", "cloak_tm_register_holdout_suite", "cloak_tm_inspect_submission", "cloak_tm_deabstract_submission", "cloak_tm_stage_and_check", "cloak_tm_propose_action", "cloak_tm_list_ops", "cloak_tm_get_op", "cloak_tm_action_queue", "cloak_tm_poll_events", "cloak_tm_reconcile_op", "cloak_tm_search_playbooks", "cloak_tm_record_dead_end", "cloak_tm_notify_match"]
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
    let mut all_tools = vec![
        json!({"name": "cloak_get_profile", "description": "Read approved categories from the user's local Portable AI Profile.", "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "cloak_search_library", "description": "Search approved local Library files on this PC.", "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 20}}, "required": ["query"]}}),
        json!({"name": "cloak_get_memory", "description": "Read local USER.md and MEMORY.md notes.", "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "cloak_get_projects", "description": "Read saved local Cloak project profiles.", "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "cloak_write_draft", "description": "Write a new non-overwriting Markdown draft into Private Inbox or an approved output Library folder (secrets are blocked).", "inputSchema": {"type": "object", "properties": {"title": {"type": "string"}, "content": {"type": "string"}, "destination": {"type": "string", "enum": ["inbox", "folder"]}, "folderPath": {"type": "string"}}, "required": ["title", "content"]}}),
    ];
    all_tools.extend(taskmarket_mcp_tool_definitions());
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
                    allow.iter().any(|a| a == n) && cloak_core::is_remote_mcp_safe_tool(n)
                }).collect(),
                None => all_tools,
            };
            (rpc_ok(id, json!({"tools": tools})), 0)
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if let Some(allow) = allowed_tools
                && (!allow.iter().any(|a| a == name) || !cloak_core::is_remote_mcp_safe_tool(name))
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
                n if n.starts_with("cloak_tm_") => {
                    let is_remote = allowed_tools.is_some();
                    let required_scope = match n {
                        "cloak_tm_stage_and_check" => if is_remote && args.get("inlineContent").is_some() { ContextPermissionScope::WriteDrafts } else { ContextPermissionScope::ReadLibraryFiles },
                        "cloak_tm_abstract_task" | "cloak_tm_draft_task_request" | "cloak_tm_register_holdout_suite" | "cloak_tm_deabstract_submission" | "cloak_tm_propose_action" | "cloak_tm_record_dead_end" => ContextPermissionScope::WriteDrafts,
                        "cloak_tm_get_task" if args.get("createWorkspace").and_then(Value::as_bool).unwrap_or(false) => ContextPermissionScope::WriteDrafts,
                        _ => ContextPermissionScope::ReadProjects,
                    };
                    match authorize_scope(backend, app_id, app_name, required_scope, &format!("MCP tool {n}")).await {
                        Ok(_) => {
                            let gate = backend.taskmarket_gate();
                            let _guard = match gate { Some(ref g) => Some(g.lock().await), None => None };
                            let mut private_corpus: Vec<(String, String)> = Vec::new();
                            if matches!(n, "cloak_tm_abstract_task" | "cloak_tm_draft_task_request" | "cloak_tm_stage_and_check") {
                                for p in backend.read_projects() {
                                    let body = p.local_notes.trim().to_string();
                                    if !body.is_empty() { private_corpus.push((format!("Project: {}", p.name), body)); }
                                }
                                let mem = backend.read_memory();
                                if !mem.user_md.trim().is_empty() { private_corpus.push(("USER.md".into(), mem.user_md)); }
                                if !mem.memory_md.trim().is_empty() { private_corpus.push(("MEMORY.md".into(), mem.memory_md)); }
                            }
                            let ctx = cloak_core::TaskmarketMcpContext {
                                caller_label: Some(app_name.to_string()),
                                is_remote,
                                runtime_sync: backend.taskmarket_runtime_context(),
                                private_corpus,
                            };
                            let res = cloak_core::dispatch_taskmarket_mcp_tool_with_context(&backend.taskmarket_data_dir(), n, &args, &ctx)
                                .await
                                .map_err(|(st, code, msg)| DoorFailure::new(StatusCode::from_u16(st).unwrap_or(StatusCode::BAD_REQUEST), code, msg));
                            if n == "cloak_tm_propose_action"
                                && let Ok(ref val) = res
                                && let Some(op) = val.get("operation")
                            {
                                backend.on_taskmarket_proposal(op);
                            } else if n == "cloak_tm_notify_match"
                                && let Ok(ref val) = res
                                && val.get("notified").and_then(Value::as_bool) == Some(true)
                                && let Some(alert) = val.get("alert")
                            {
                                backend.on_taskmarket_proposal(alert);
                            }
                            res
                        }
                        Err(e) => Err(e),
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use cloak_core::TaskmarketController;
    struct DummyBackend { dir: PathBuf, allow: bool }
    impl ContextBackend for DummyBackend {
        fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> PermissionCheckOutcome { PermissionCheckOutcome::NeedsPrompt }
        fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, ContextPermissionDecision> {
            let allow = self.allow;
            Box::pin(async move { ContextPermissionDecision { allowed: allow, duration: None, allowed_profile_categories: vec![] } })
        }
        fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String> { Ok(vec![]) }
        fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
        fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> { vec![] }
        fn read_memory(&self) -> ContextMemorySnapshot { ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() } }
        fn read_projects(&self) -> Vec<ProjectProfile> { vec![] }
        fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> { vec![] }
        fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
    }
    async fn call_mcp(b: &Arc<dyn ContextBackend>, body: Value) -> Value {
        let resp = handle_mcp_jsonrpc(b, Uuid::nil(), "test-agent", body.to_string().as_bytes()).await;
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
    }
    #[tokio::test]
    async fn mcp_taskmarket_tools_are_read_and_propose_only_with_leak_scan() {
        let tmp = tempfile::tempdir().unwrap();
        // Unauthorized app MUST be denied before reaching any Taskmarket tool handler.
        let denied_backend: Arc<dyn ContextBackend> = Arc::new(DummyBackend { dir: tmp.path().to_path_buf(), allow: false });
        for tool in ["cloak_tm_list_tasks", "cloak_tm_stage_and_check", "cloak_tm_propose_action"] {
            let resp = call_mcp(&denied_backend, json!({"jsonrpc":"2.0","id":99,"method":"tools/call","params":{"name":tool,"arguments":{}}})).await;
            assert_eq!(resp["error"]["data"]["code"], json!("permission_denied"), "tool {tool} bypassed PermissionCenter");
        }

        let b: Arc<dyn ContextBackend> = Arc::new(DummyBackend { dir: tmp.path().to_path_buf(), allow: true });
        let list = call_mcp(&b, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for n in ["cloak_tm_status", "cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions", "cloak_tm_stage_and_check", "cloak_tm_propose_action", "cloak_tm_list_ops", "cloak_tm_get_op", "cloak_tm_action_queue", "cloak_tm_poll_events", "cloak_tm_reconcile_op"] { assert!(names.contains(&n), "missing MCP tool {n}"); }
        let st = &call_mcp(&b, json!({"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"cloak_tm_status","arguments":{}}})).await["result"]["structuredContent"];
        assert_eq!(st["enabled"], json!(false));
        // Disabled by default -> MCP tools fail closed!
        let disabled = call_mcp(&b, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"claimTask","taskId":"t1","body":{}}}})).await;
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
        assert_eq!((op["phase"].clone(), op["approvedByHuman"].clone(), op["biometricVerified"].clone(), op["proposedBy"].clone()), (json!("prepared"), json!(false), json!(false), json!("test-agent")));
        let op_id = op["opId"].as_str().unwrap();
        assert_eq!(call_mcp(&b, json!({"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"cloak_tm_get_op","arguments":{"opId":op_id}}})).await["result"]["structuredContent"]["operation"]["opId"], json!(op_id));
        assert_eq!(call_mcp(&b, json!({"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"cloak_tm_list_ops","arguments":{"phase":"prepared"}}})).await["result"]["structuredContent"]["count"], json!(1));
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":43,"method":"tools/call","params":{"name":"cloak_tm_reconcile_op","arguments":{"opId":op_id}}})).await.get("error").is_some());
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"withdraw","body":{}}}})).await.get("error").is_some());

        // Paused blocks new claims via MCP!
        {
            let mut c = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
            c.update_config(cloak_core::TaskmarketConfigPatch { paused: Some(true), ..Default::default() }).unwrap();
        }
        assert!(call_mcp(&b, json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"claimTask","taskId":"t2","body":{}}}})).await.get("error").is_some());
    }

    #[tokio::test]
    async fn general_local_and_cloud_agent_taskmarket_requester_and_remote_isolation() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let mut c = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
            c.update_config(cloak_core::TaskmarketConfigPatch {
                enabled: Some(true),
                worker_paused: Some(true),
                private_terms: Some(vec!["ProjectHelios".into()]),
                ..Default::default()
            }).unwrap();
            c.create_dedicated_wallet().unwrap();
        }
        struct CorpusBackend { dir: PathBuf, proposals: std::sync::Mutex<Vec<String>> }
        impl ContextBackend for CorpusBackend {
            fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> PermissionCheckOutcome { PermissionCheckOutcome::NeedsPrompt }
            fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, ContextPermissionDecision> {
                Box::pin(async { ContextPermissionDecision { allowed: true, duration: None, allowed_profile_categories: vec![] } })
            }
            fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String> { Ok(vec![]) }
            fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
            fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> { vec![] }
            fn read_memory(&self) -> ContextMemorySnapshot { ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() } }
            fn read_projects(&self) -> Vec<ProjectProfile> {
                vec![ProjectProfile {
                    id: Uuid::new_v4(), name: "InternalProof".into(), approved_folders: vec![], private_terms: String::new(),
                    route: cloak_core::ProjectRoutePreference::KeepCurrent, door_model_override: String::new(),
                    local_notes: "Our proprietary lemma proves zeta zero density bounds using novel spectral sieve weights".into(),
                    escalation_policy: Default::default(), allowed_providers: vec![], allowed_hosts: vec![],
                    retention_requirement: Default::default(), max_task_cost_micro_usd: None,
                    pinned_model_ids: Default::default(), created_at: Utc::now(), updated_at: Utc::now(),
                }]
            }
            fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> { vec![] }
            fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
            fn on_taskmarket_proposal(&self, op: &Value) {
                if let Some(id) = op.get("opId").and_then(Value::as_str) { self.proposals.lock().unwrap().push(id.to_string()); }
            }
        }
        let cb = Arc::new(CorpusBackend { dir: tmp.path().to_path_buf(), proposals: std::sync::Mutex::new(Vec::new()) });
        let b: Arc<dyn ContextBackend> = cb.clone();

        // 1. Raw unscanned createTask via MCP MUST fail with draft_required!
        let raw_create = call_mcp(&b, json!({"jsonrpc":"2.0","id":101,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"createTask","body":{"description":"raw"},"escrowMicroUsd":1_000_000}}})).await;
        assert_eq!(raw_create["error"]["data"]["code"], json!("draft_required"));

        // 2. worker_paused blocks ClaimTask while still permitting Requester CreateTask!
        let blocked_claim = call_mcp(&b, json!({"jsonrpc":"2.0","id":102,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"claimTask","taskId":"t-worker","body":{}}}})).await;
        assert!(blocked_claim.get("error").is_some());

        // 3. Draft catching private_terms + private Project corpus overlap!
        let dirty_draft = &call_mcp(&b, json!({"jsonrpc":"2.0","id":103,"method":"tools/call","params":{"name":"cloak_tm_draft_task_request","arguments":{
            "title":"Clean CSV dataset for ProjectHelios",
            "description":"Note: Our proprietary lemma proves zeta zero density bounds using novel spectral sieve weights in section 3.",
            "tags":["csv"], "rewardMicroUsd":2_000_000, "checks":[{"kind":"nonEmptyText"}]
        }}})).await["result"]["structuredContent"];
        assert_eq!(dirty_draft["readyToPropose"], json!(false));
        assert!(!dirty_draft["disclosureScan"]["privateTermHits"].as_array().unwrap().is_empty());
        assert!(!dirty_draft["disclosureScan"]["corpusOverlapHits"].as_array().unwrap().is_empty());
        let dirty_id = dirty_draft["draft"]["draftId"].as_str().unwrap();
        let blocked_dirty = call_mcp(&b, json!({"jsonrpc":"2.0","id":104,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"createTask","draftId":dirty_id}}})).await;
        assert_eq!(blocked_dirty["error"]["data"]["code"], json!("disclosure_blocked"));

        // 4. Clean vetted draft proposes cleanly with publicVisibilityWarning even while worker_paused = true!
        let clean_draft = &call_mcp(&b, json!({"jsonrpc":"2.0","id":105,"method":"tools/call","params":{"name":"cloak_tm_draft_task_request","arguments":{
            "title":"Normalize public climate CSV",
            "description":"Normalize columns to ISO-8601 dates and UTF-8 JSON.",
            "tags":["csv","json"], "rewardMicroUsd":3_000_000, "checks":[{"kind":"jsonValid"}]
        }}})).await["result"]["structuredContent"];
        assert_eq!(clean_draft["readyToPropose"], json!(true));
        let clean_id = clean_draft["draft"]["draftId"].as_str().unwrap();
        let proposed = &call_mcp(&b, json!({"jsonrpc":"2.0","id":106,"method":"tools/call","params":{"name":"cloak_tm_propose_action","arguments":{"kind":"createTask","draftId":clean_id,"feeCeilingMicroUsd":5_000}}})).await["result"]["structuredContent"];
        assert_eq!(proposed["operation"]["phase"], json!("prepared"));
        assert!(proposed["operation"]["exactEffect"].as_str().unwrap().contains("PUBLIC TASK"));
        assert_eq!(cb.proposals.lock().unwrap().len(), 1, "expected on_taskmarket_proposal hook to fire");

        // 5. Cloud / Remote agent lease isolation: MUST reject host sourcePath & createWorkspace, MUST allow bounded inlineContent!
        let allow: Vec<String> = cloak_core::REMOTE_MCP_TASKMARKET_READ_TOOLS.iter().chain(cloak_core::REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS.iter()).map(|s| (*s).to_string()).collect();
        let call_remote = |body: Value| {
            let b = Arc::clone(&b);
            let allow = allow.clone();
            async move {
                let (resp, _) = handle_mcp_jsonrpc_scoped(&b, Uuid::new_v4(), "[Remote Agent: Cloud Codex]", body.to_string().as_bytes(), Some(&allow), true).await;
                serde_json::from_slice::<Value>(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
            }
        };
        let host_file = tmp.path().join("ok.json");
        std::fs::write(&host_file, "{\"ok\":true}").unwrap();
        let remote_path_err = call_remote(json!({"jsonrpc":"2.0","id":201,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{"taskId":"t-cloud","sourcePath":host_file}}})).await;
        assert_eq!(remote_path_err["error"]["data"]["code"], json!("remote_host_path_forbidden"));
        let remote_ws_err = call_remote(json!({"jsonrpc":"2.0","id":202,"method":"tools/call","params":{"name":"cloak_tm_get_task","arguments":{"taskId":"t-cloud","createWorkspace":true}}})).await;
        assert_eq!(remote_ws_err["error"]["data"]["code"], json!("remote_host_path_forbidden"));
        let remote_att_err = call_remote(json!({"jsonrpc":"2.0","id":203,"method":"tools/call","params":{"name":"cloak_tm_draft_task_request","arguments":{
            "title":"Remote draft", "description":"Clean brief", "tags":["data"], "rewardMicroUsd":1_000_000,
            "attachments":[{"fileName":"ok.json","sourcePath":host_file}]
        }}})).await;
        assert_eq!(remote_att_err["error"]["data"]["code"], json!("remote_host_path_forbidden"));
        let remote_inline = &call_remote(json!({"jsonrpc":"2.0","id":204,"method":"tools/call","params":{"name":"cloak_tm_stage_and_check","arguments":{
            "taskId":"t-cloud", "fileName":"result.json", "inlineContent":"{\"answer\":42}", "checks":[{"kind":"jsonValid"}]
        }}})).await["result"]["structuredContent"];
        assert_eq!(remote_inline["readyToPropose"], json!(true));
        assert_eq!(remote_inline["passedChecks"], json!(true));

        // 6. Wave 2 MCP tools: Clean-Room abstract -> draft with holdouts -> remote de-abstract text-only allowed, remote projectRoot BLOCKED!
        let tools_list = call_mcp(&b, json!({"jsonrpc":"2.0","id":205,"method":"tools/list","params":{}})).await["result"]["tools"].as_array().cloned().unwrap();
        for name in ["cloak_tm_abstract_task", "cloak_tm_register_holdout_suite", "cloak_tm_deabstract_submission"] {
            assert!(tools_list.iter().any(|t| t["name"] == json!(name)), "missing MCP tool {name}");
        }
        let abs = &call_mcp(&b, json!({"jsonrpc":"2.0","id":206,"method":"tools/call","params":{"name":"cloak_tm_abstract_task","arguments":{
            "brief":"Optimize ProjectHelios matrix step",
            "customAliases":[{"original":"ProjectHelios","alias":"MatrixEngineX","category":"symbol"}]
        }}})).await["result"]["structuredContent"]["result"];
        let cr_id = abs["cleanRoomId"].as_str().unwrap();
        assert_eq!(abs["abstractedBrief"], json!("Optimize MatrixEngineX matrix step"));
        let hs = &call_mcp(&b, json!({"jsonrpc":"2.0","id":207,"method":"tools/call","params":{"name":"cloak_tm_register_holdout_suite","arguments":{
            "taskId":"t-wave2-mcp", "passThresholdPct":100,
            "checks":[{"id":"h1","label":"Check answer","spec":{"kind":"jsonPointerEquals","pointer":"/answer","expected":42}}]
        }}})).await["result"]["structuredContent"]["holdoutSuite"];
        assert_eq!(hs["checkCount"], json!(1));
        let remote_deabs_ok = &call_remote(json!({"jsonrpc":"2.0","id":208,"method":"tools/call","params":{"name":"cloak_tm_deabstract_submission","arguments":{
            "cleanRoomOrTaskId":cr_id, "files":[{"fileName":"out.txt","content":"MatrixEngineX done"}]
        }}})).await["result"]["structuredContent"]["result"];
        assert_eq!(remote_deabs_ok["files"][0]["deabstractedContent"], json!("ProjectHelios done"));
        let remote_deabs_blocked = call_remote(json!({"jsonrpc":"2.0","id":209,"method":"tools/call","params":{"name":"cloak_tm_deabstract_submission","arguments":{
            "cleanRoomOrTaskId":cr_id, "files":[{"fileName":"out.txt","content":"MatrixEngineX done"}], "projectRoot":tmp.path()
        }}})).await;
        assert_eq!(remote_deabs_blocked["error"]["data"]["code"], json!("remote_host_path_forbidden"));

        // 7. Wave 3 MCP tools: all 19 cloak_tm_* tools, cross-harness dead-end bus round-trip,
        // and read-only Cloud Scout lease isolation (can call search_playbooks & notify_match, FORBIDDEN from record_dead_end & propose_action).
        for name in ["cloak_tm_search_playbooks", "cloak_tm_record_dead_end", "cloak_tm_notify_match"] {
            assert!(tools_list.iter().any(|t| t["name"] == json!(name)), "missing Wave 3 MCP tool {name}");
        }
        let rec_de = &call_mcp(&b, json!({"jsonrpc":"2.0","id":210,"method":"tools/call","params":{"name":"cloak_tm_record_dead_end","arguments":{
            "scope":"csv-normalization","title":"Avoid naive comma split","attemptedApproach":"line.split(',')",
            "failureSymptom":"Corrupts quoted addresses","avoidanceRule":"Use RFC 4180 CSV parser.","tags":["csv"]
        }}})).await["result"]["structuredContent"];
        assert!(rec_de["deadEnd"]["id"].as_str().unwrap().starts_with("de-"));
        let searched = &call_mcp(&b, json!({"jsonrpc":"2.0","id":211,"method":"tools/call","params":{"name":"cloak_tm_search_playbooks","arguments":{"scope":"csv-normalization","query":"RFC 4180"}}})).await["result"]["structuredContent"];
        assert_eq!(searched["knownDeadEnds"].as_array().unwrap().len(), 1);

        let scout_only: Vec<String> = cloak_core::REMOTE_MCP_TASKMARKET_READ_TOOLS.iter().map(|s| (*s).to_string()).collect();
        assert!(scout_only.contains(&"cloak_tm_search_playbooks".into()) && scout_only.contains(&"cloak_tm_notify_match".into()));
        assert!(!scout_only.contains(&"cloak_tm_record_dead_end".into()) && !scout_only.contains(&"cloak_tm_propose_action".into()));
        let (scout_de_resp, _) = handle_mcp_jsonrpc_scoped(
            &b, Uuid::new_v4(), "[Remote Agent: ReadOnly Scout]",
            json!({"jsonrpc":"2.0","id":212,"method":"tools/call","params":{"name":"cloak_tm_record_dead_end","arguments":{"scope":"x","title":"y","avoidanceRule":"z"}}}).to_string().as_bytes(),
            Some(&scout_only), true,
        ).await;
        let scout_de_val: Value = serde_json::from_slice(&to_bytes(scout_de_resp.into_body(), 1024 * 1024).await.unwrap()).unwrap();
        assert_eq!(scout_de_val["error"]["data"]["code"], json!("remote_mcp_tool_forbidden"));
    }
}
