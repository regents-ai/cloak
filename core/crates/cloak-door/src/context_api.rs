//! Authenticated localhost Context API (REST + Streamable HTTP MCP JSON-RPC 2.0)
//! served inside `CloakDoor` on `127.0.0.1:<port>/v1/context/*` and enforced at the
//! execution boundary by [`PermissionCenter`] — 1:1 wire parity with macOS `LocalContextAPI.swift`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use cloak_core::{
    AIProfileCategory, AgentPermissionScope, LocalFolderRagIndex, LocalMemoryContents,
    PermissionCenter, PermissionCheckResult, PortableAIProfile, PrivacyShield, PrivateInboxItem,
    PrivateInboxSource, PrivateInboxStore, ProjectProfile,
};
use serde_json::{Value, json};
use uuid::Uuid;

pub const MAX_CONTEXT_SEARCH_HITS: usize = 12;

/// Fresh local-only personal knowledge snapshot resolved at execution time for one Connected App.
#[derive(Debug, Clone)]
pub struct LocalContextSnapshot {
    pub approved_folders: Vec<PathBuf>,
    pub profile: PortableAIProfile,
    pub shared_profile_categories: HashSet<AIProfileCategory>,
    pub memory_enabled: bool,
    pub memory: LocalMemoryContents,
    pub scoped_project: Option<ProjectProfile>,
    pub rag_db_path: Option<PathBuf>,
    pub inbox_store: PrivateInboxStore,
}

impl Default for LocalContextSnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

impl LocalContextSnapshot {
    pub fn empty() -> Self {
        Self {
            approved_folders: Vec::new(),
            profile: PortableAIProfile::empty(),
            shared_profile_categories: AIProfileCategory::ALL.into_iter().collect(),
            memory_enabled: false,
            memory: LocalMemoryContents::default(),
            scoped_project: None,
            rag_db_path: None,
            inbox_store: PrivateInboxStore::default_store(),
        }
    }
}

pub type ContextProvider = Arc<dyn Fn(Option<Uuid>) -> LocalContextSnapshot + Send + Sync>;

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn into_response(self) -> Response {
        json_response(
            self.status,
            json!({
                "error": {
                    "code": self.code,
                    "message": self.message,
                }
            }),
        )
    }
}

pub(crate) fn header_purpose(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-cloak-purpose")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub(crate) fn parse_query_map(raw_query: Option<&str>) -> HashMap<String, String> {
    let Some(raw) = raw_query else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = &input[i + 1..i + 3];
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub(crate) fn parse_categories(raw: Option<&str>) -> HashSet<AIProfileCategory> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return AIProfileCategory::ALL.into_iter().collect();
    };
    raw.split(',')
        .filter_map(AIProfileCategory::parse)
        .collect()
}

pub(crate) fn handle_capabilities(
    app_id: Uuid,
    app_name: &str,
    permissions: &PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let now = Utc::now();
    let grants: Vec<Value> = permissions
        .active_grants_for_app(app_id)
        .into_iter()
        .map(|g| {
            let mut scopes: Vec<&str> = g.scopes.iter().map(|s| s.raw_key()).collect();
            scopes.sort_unstable();
            let cats: Vec<&str> = AIProfileCategory::ALL
                .into_iter()
                .filter(|c| g.allowed_profile_categories.contains(c))
                .map(AIProfileCategory::raw_key)
                .collect();
            let mut obj = json!({
                "id": g.id.to_string(),
                "scopes": scopes,
                "allowed_profile_categories": cats,
                "duration": g.duration.raw_key(),
                "expiry": g.expiry_summary(now),
            });
            if let Some(ref out) = g.allowed_output_folder
                && let Some(name) = Path::new(out).file_name().and_then(|n| n.to_str())
            {
                obj["allowed_output_folder_name"] = json!(name);
            }
            if let Some(rem) = g.remaining_inference_budget_micro_usd() {
                obj["remaining_inference_budget_micro_usd"] = json!(rem);
            }
            obj
        })
        .collect();

    let folder_names: Vec<String> = snapshot
        .approved_folders
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(ToString::to_string))
        .collect();
    let hard_blocked: Vec<&str> = AgentPermissionScope::HARD_BLOCKED_SCOPES
        .into_iter()
        .map(AgentPermissionScope::raw_key)
        .collect();

    let mut payload = json!({
        "app_id": app_id.to_string(),
        "app_name": app_name,
        "endpoints": {
            "capabilities": "/v1/context/capabilities",
            "profile": "/v1/context/profile",
            "memory": "/v1/context/memory",
            "projects": "/v1/context/projects",
            "search": "/v1/context/search",
            "drafts": "/v1/context/drafts",
            "mcp": "/v1/context/mcp",
        },
        "active_grants": grants,
        "hard_blocked_scopes": hard_blocked,
        "approved_folder_names": folder_names,
    });
    if let Some(rem) = permissions.active_inference_budget_remaining_micro_usd(app_id) {
        payload["remaining_inference_budget_micro_usd"] = json!(rem);
    }
    json_response(StatusCode::OK, payload)
}

pub(crate) fn handle_profile(
    app_id: Uuid,
    app_name: &str,
    query: &HashMap<String, String>,
    header_purpose: Option<String>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let requested = parse_categories(query.get("categories").map(String::as_str));
    let purpose = query.get("purpose").cloned().or(header_purpose);
    match profile_data(
        app_id,
        app_name,
        "/v1/context/profile",
        purpose.as_deref(),
        &requested,
        permissions,
        snapshot,
    ) {
        Ok(val) => json_response(StatusCode::OK, val),
        Err(err) => err.into_response(),
    }
}

pub(crate) fn handle_memory(
    app_id: Uuid,
    app_name: &str,
    query: &HashMap<String, String>,
    header_purpose: Option<String>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let purpose = query.get("purpose").cloned().or(header_purpose);
    match memory_data(
        app_id,
        app_name,
        "/v1/context/memory",
        purpose.as_deref(),
        permissions,
        snapshot,
    ) {
        Ok(val) => json_response(StatusCode::OK, val),
        Err(err) => err.into_response(),
    }
}

pub(crate) fn handle_projects(
    app_id: Uuid,
    app_name: &str,
    query: &HashMap<String, String>,
    header_purpose: Option<String>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let purpose = query.get("purpose").cloned().or(header_purpose);
    match projects_data(
        app_id,
        app_name,
        "/v1/context/projects",
        purpose.as_deref(),
        permissions,
        snapshot,
    ) {
        Ok(val) => json_response(StatusCode::OK, val),
        Err(err) => err.into_response(),
    }
}

pub(crate) fn handle_search(
    app_id: Uuid,
    app_name: &str,
    body: &[u8],
    header_purpose: Option<String>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let Ok(obj) = serde_json::from_slice::<Value>(body) else {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Send JSON containing a \"query\" string.",
        )
        .into_response();
    };
    let Some(query_str) = obj.get("query").and_then(Value::as_str) else {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Send JSON containing a \"query\" string.",
        )
        .into_response();
    };
    let max_hits = obj
        .get("max_hits")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(6);
    let purpose = obj
        .get("purpose")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or(header_purpose);
    match search_data(
        app_id,
        app_name,
        "/v1/context/search",
        query_str,
        max_hits,
        purpose.as_deref(),
        permissions,
        snapshot,
    ) {
        Ok(val) => json_response(StatusCode::OK, val),
        Err(err) => err.into_response(),
    }
}

pub(crate) fn handle_write_draft(
    app_id: Uuid,
    app_name: &str,
    body: &[u8],
    header_purpose: Option<String>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let Ok(obj) = serde_json::from_slice::<Value>(body) else {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Send JSON containing \"title\" and \"content\" strings.",
        )
        .into_response();
    };
    let (Some(title), Some(content)) = (
        obj.get("title").and_then(Value::as_str),
        obj.get("content").and_then(Value::as_str),
    ) else {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Send JSON containing \"title\" and \"content\" strings.",
        )
        .into_response();
    };
    let folder_name = obj.get("folder_name").and_then(Value::as_str);
    let purpose = obj
        .get("purpose")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or(header_purpose);
    match write_draft_data(
        app_id,
        app_name,
        "/v1/context/drafts",
        title,
        content,
        folder_name,
        purpose.as_deref(),
        permissions,
        snapshot,
    ) {
        Ok(val) => json_response(StatusCode::OK, val),
        Err(err) => err.into_response(),
    }
}

pub(crate) fn handle_hard_blocked(
    app_id: Uuid,
    app_name: &str,
    scope: AgentPermissionScope,
    endpoint: &str,
    purpose: Option<&str>,
    permissions: &mut PermissionCenter,
) -> Response {
    match permissions.authorize(app_id, app_name, scope, endpoint, purpose, None) {
        PermissionCheckResult::Denied { code, message } => {
            json_response(StatusCode::FORBIDDEN, json!({ "error": { "code": code, "message": message } }))
        }
        PermissionCheckResult::Allowed(_) => ApiError::new(
            StatusCode::FORBIDDEN,
            "permission_forbidden",
            format!("{} is not permitted.", scope.title()),
        )
        .into_response(),
    }
}

pub(crate) fn handle_mcp(
    app_id: Uuid,
    app_name: &str,
    body: &[u8],
    header_purpose: Option<String>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Response {
    let Ok(rpc) = serde_json::from_slice::<Value>(body) else {
        return mcp_error(Value::Null, -32700, "Invalid JSON-RPC 2.0 request.");
    };
    let Some(method) = rpc.get("method").and_then(Value::as_str) else {
        return mcp_error(Value::Null, -32700, "Invalid JSON-RPC 2.0 request.");
    };
    let id = rpc.get("id").cloned().unwrap_or(Value::Null);
    let params = rpc.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => mcp_result(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "serverInfo": {
                    "name": "cloak-context",
                    "version": "1.0.0",
                },
                "capabilities": {
                    "tools": {},
                },
            }),
        ),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "tools/list" => mcp_result(id, json!({ "tools": mcp_tool_definitions() })),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return mcp_error(id, -32602, "Missing tool name.");
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let purpose = args
                .get("purpose")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or(header_purpose);
            let endpoint = format!("mcp:{tool_name}");

            let outcome = match tool_name {
                "cloak_get_profile" => {
                    let raw_cats = if let Some(arr) = args.get("categories").and_then(Value::as_array) {
                        let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                        Some(joined.join(","))
                    } else {
                        args.get("categories").and_then(Value::as_str).map(ToString::to_string)
                    };
                    let requested = parse_categories(raw_cats.as_deref());
                    profile_data(
                        app_id,
                        app_name,
                        &endpoint,
                        purpose.as_deref(),
                        &requested,
                        permissions,
                        snapshot,
                    )
                }
                "cloak_search_library" => {
                    let query = args.get("query").and_then(Value::as_str).unwrap_or("");
                    let max_hits = args
                        .get("max_hits")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .unwrap_or(6);
                    search_data(
                        app_id,
                        app_name,
                        &endpoint,
                        query,
                        max_hits,
                        purpose.as_deref(),
                        permissions,
                        snapshot,
                    )
                }
                "cloak_get_memory" => memory_data(
                    app_id,
                    app_name,
                    &endpoint,
                    purpose.as_deref(),
                    permissions,
                    snapshot,
                ),
                "cloak_get_projects" => projects_data(
                    app_id,
                    app_name,
                    &endpoint,
                    purpose.as_deref(),
                    permissions,
                    snapshot,
                ),
                "cloak_write_draft" => {
                    let title = args.get("title").and_then(Value::as_str).unwrap_or("");
                    let content = args.get("content").and_then(Value::as_str).unwrap_or("");
                    let folder_name = args.get("folder_name").and_then(Value::as_str);
                    write_draft_data(
                        app_id,
                        app_name,
                        &endpoint,
                        title,
                        content,
                        folder_name,
                        purpose.as_deref(),
                        permissions,
                        snapshot,
                    )
                }
                other => return mcp_error(id, -32601, &format!("Unknown Cloak Context tool: {other}")),
            };

            match outcome {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
                    mcp_result(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "isError": false,
                        }),
                    )
                }
                Err(err) => {
                    let code = if err.status == StatusCode::FORBIDDEN {
                        -32003
                    } else {
                        -32602
                    };
                    mcp_error(id, code, &err.message)
                }
            }
        }
        other => mcp_error(id, -32601, &format!("Unsupported MCP method: {other}")),
    }
}

// MARK: - Core Context Data Handlers

fn profile_data(
    app_id: Uuid,
    app_name: &str,
    endpoint: &str,
    purpose: Option<&str>,
    requested_categories: &HashSet<AIProfileCategory>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Result<Value, ApiError> {
    let grant = match permissions.authorize(
        app_id,
        app_name,
        AgentPermissionScope::ReadAIProfile,
        endpoint,
        purpose,
        Some(requested_categories),
    ) {
        PermissionCheckResult::Allowed(g) => g,
        PermissionCheckResult::Denied { code, message } => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                if code == "permission_forbidden" {
                    "permission_forbidden"
                } else {
                    "permission_denied"
                },
                message,
            ));
        }
    };

    let effective: HashSet<AIProfileCategory> = requested_categories
        .iter()
        .copied()
        .filter(|c| {
            grant.allowed_profile_categories.contains(c)
                && snapshot.shared_profile_categories.contains(c)
        })
        .collect();
    let ordered: Vec<&str> = AIProfileCategory::ALL
        .into_iter()
        .filter(|c| effective.contains(c))
        .map(AIProfileCategory::raw_key)
        .collect();
    let items: Vec<Value> = snapshot
        .profile
        .active_items(&effective)
        .into_iter()
        .map(|i| {
            json!({
                "id": i.id.to_string(),
                "category": i.category.raw_key(),
                "category_title": i.category.title(),
                "text": i.text,
            })
        })
        .collect();
    let markdown = snapshot.profile.export_markdown(&effective);
    permissions.append_outcome_audit(
        app_id,
        endpoint,
        AgentPermissionScope::ReadAIProfile,
        format!(
            "Returned {} approved profile items across {} categories.",
            items.len(),
            ordered.len()
        ),
    );
    Ok(json!({
        "categories": ordered,
        "item_count": items.len(),
        "items": items,
        "markdown": markdown,
    }))
}

fn memory_data(
    app_id: Uuid,
    app_name: &str,
    endpoint: &str,
    purpose: Option<&str>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Result<Value, ApiError> {
    if let PermissionCheckResult::Denied { message, .. } = permissions.authorize(
        app_id,
        app_name,
        AgentPermissionScope::ReadMemory,
        endpoint,
        purpose,
        None,
    ) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "permission_denied", message));
    }
    if !snapshot.memory_enabled {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "memory_disabled",
            "Local Memory sharing is turned off in Cloak.",
        ));
    }
    permissions.append_outcome_audit(
        app_id,
        endpoint,
        AgentPermissionScope::ReadMemory,
        format!(
            "Returned USER.md ({} chars) and MEMORY.md ({} chars).",
            snapshot.memory.user.len(),
            snapshot.memory.memory.len()
        ),
    );
    Ok(json!({
        "user_md": snapshot.memory.user,
        "memory_md": snapshot.memory.memory,
    }))
}

fn projects_data(
    app_id: Uuid,
    app_name: &str,
    endpoint: &str,
    purpose: Option<&str>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Result<Value, ApiError> {
    if let PermissionCheckResult::Denied { message, .. } = permissions.authorize(
        app_id,
        app_name,
        AgentPermissionScope::ReadProjects,
        endpoint,
        purpose,
        None,
    ) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "permission_denied", message));
    }
    if let Some(ref project) = snapshot.scoped_project {
        let folder_names: Vec<String> = project
            .approved_folders
            .iter()
            .filter_map(|p| {
                Path::new(p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(ToString::to_string)
            })
            .collect();
        permissions.append_outcome_audit(
            app_id,
            endpoint,
            AgentPermissionScope::ReadProjects,
            format!("Returned project summary for {}.", project.name),
        );
        return Ok(json!({
            "project": {
                "id": project.id.to_string(),
                "name": project.name,
                "local_notes": project.local_notes,
                "approved_folder_names": folder_names,
                "route": project.route,
            }
        }));
    }
    permissions.append_outcome_audit(
        app_id,
        endpoint,
        AgentPermissionScope::ReadProjects,
        "No active project assigned.".into(),
    );
    Ok(json!({ "project": Value::Null }))
}

#[allow(clippy::too_many_arguments)]
fn search_data(
    app_id: Uuid,
    app_name: &str,
    endpoint: &str,
    query: &str,
    max_hits: usize,
    purpose: Option<&str>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Result<Value, ApiError> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 1_000 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Provide a search query of 1–1,000 characters.",
        ));
    }
    let grant = match permissions.authorize(
        app_id,
        app_name,
        AgentPermissionScope::ReadLibraryFiles,
        endpoint,
        purpose,
        None,
    ) {
        PermissionCheckResult::Allowed(g) => g,
        PermissionCheckResult::Denied { message, .. } => {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "permission_denied", message));
        }
    };

    let effective_folders: Vec<PathBuf> = if grant.allowed_folders.is_empty() {
        snapshot.approved_folders.clone()
    } else {
        let allowed_set: HashSet<String> = grant.allowed_folders.into_iter().collect();
        snapshot
            .approved_folders
            .iter()
            .filter(|f| {
                let canon = fs::canonicalize(f)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| f.to_string_lossy().to_string());
                allowed_set.contains(&canon)
            })
            .cloned()
            .collect()
    };

    let Some(ref db_path) = snapshot.rag_db_path else {
        return Ok(json!({
            "query": trimmed,
            "folder_count": effective_folders.len(),
            "hit_count": 0,
            "hits": [],
        }));
    };
    if effective_folders.is_empty() {
        return Ok(json!({
            "query": trimmed,
            "folder_count": 0,
            "hit_count": 0,
            "hits": [],
        }));
    }

    let limit = max_hits.clamp(1, MAX_CONTEXT_SEARCH_HITS);
    let index = LocalFolderRagIndex::open(db_path).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "search_failed",
            e.to_string(),
        )
    })?;
    let hits = index.search(trimmed, limit).unwrap_or_default();
    let hit_payloads: Vec<Value> = hits
        .into_iter()
        .map(|h| {
            json!({
                "relative_path": h.relative_path,
                "citation": h.citation,
                "snippet": h.snippet,
                "score": h.score,
            })
        })
        .collect();
    permissions.append_outcome_audit(
        app_id,
        endpoint,
        AgentPermissionScope::ReadLibraryFiles,
        format!(
            "Returned {} passages across {} folders.",
            hit_payloads.len(),
            effective_folders.len()
        ),
    );
    Ok(json!({
        "query": trimmed,
        "folder_count": effective_folders.len(),
        "hit_count": hit_payloads.len(),
        "hits": hit_payloads,
    }))
}

#[allow(clippy::too_many_arguments)]
fn write_draft_data(
    app_id: Uuid,
    app_name: &str,
    endpoint: &str,
    title: &str,
    content: &str,
    folder_name: Option<&str>,
    purpose: Option<&str>,
    permissions: &mut PermissionCenter,
    snapshot: &LocalContextSnapshot,
) -> Result<Value, ApiError> {
    let clean_title = title.trim();
    let clean_content = content.trim();
    if clean_title.is_empty() || clean_title.chars().count() > 120 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_title",
            "Provide a draft title of 1–120 characters.",
        ));
    }
    if clean_content.is_empty() || clean_content.chars().count() > 40_000 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_content",
            "Provide draft content of 1–40,000 characters.",
        ));
    }
    let secrets = PrivacyShield::detect_secrets(clean_content);
    if !secrets.is_empty() {
        let mut kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect();
        kinds.sort();
        kinds.dedup();
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "secret_detected",
            format!(
                "Refused to write draft containing credentials ({}). Remove secrets first.",
                kinds.join(", ")
            ),
        ));
    }

    let requested_folder = folder_name.map(str::trim).filter(|s| !s.is_empty());
    let resolved_requested: Option<PathBuf> = if let Some(name) = requested_folder {
        if name.contains('/') || name.contains('\\') || name.contains("..") {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "folder_not_approved",
                "Specify a single approved Library folder name without path separators.",
            ));
        }
        let found = snapshot.approved_folders.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        let Some(path) = found else {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "folder_not_approved",
                "That output folder is not approved in Cloak Library.",
            ));
        };
        Some(fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
    } else {
        None
    };

    let grant = match permissions.authorize(
        app_id,
        app_name,
        AgentPermissionScope::WriteDrafts,
        endpoint,
        purpose,
        None,
    ) {
        PermissionCheckResult::Allowed(g) => g,
        PermissionCheckResult::Denied { message, .. } => {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "permission_denied", message));
        }
    };

    let target_folder: Option<PathBuf> = if let Some(ref grant_out) = grant.allowed_output_folder {
        let grant_canon = fs::canonicalize(grant_out).unwrap_or_else(|_| PathBuf::from(grant_out));
        if let Some(ref req_path) = resolved_requested
            && *req_path != grant_canon
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "folder_not_approved",
                "This grant only allows writing drafts to its approved output folder.",
            ));
        }
        let still_approved = snapshot.approved_folders.iter().any(|f| {
            fs::canonicalize(f)
                .map(|c| c == grant_canon)
                .unwrap_or(false)
        });
        if !still_approved {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "folder_not_approved",
                "Granted output folder is no longer approved in Cloak.",
            ));
        }
        Some(grant_canon)
    } else if resolved_requested.is_some() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "folder_not_approved",
            "This grant only permits saving drafts to Private Inbox.",
        ));
    } else {
        None
    };

    if let Some(folder_path) = target_folder {
        let item = PrivateInboxItem::new(
            clean_title,
            clean_content,
            PrivateInboxSource::Note,
            Some(format!("Agent: {app_name}")),
            None,
        );
        let saved_url = snapshot
            .inbox_store
            .save_to_approved_library_folder(&item, &folder_path, &snapshot.approved_folders)
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "write_failed", e.to_string()))?;
        let folder_label = folder_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Library");
        let file_name = saved_url
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("draft.md");
        permissions.append_outcome_audit(
            app_id,
            endpoint,
            AgentPermissionScope::WriteDrafts,
            format!(
                "Saved new draft {file_name} to {folder_label} ({} chars).",
                clean_content.len()
            ),
        );
        Ok(json!({
            "destination": "approved_folder",
            "folder_name": folder_label,
            "file_name": file_name,
            "title": clean_title,
            "characters": clean_content.len(),
        }))
    } else {
        let saved = snapshot
            .inbox_store
            .capture(
                clean_title,
                clean_content,
                PrivateInboxSource::Note,
                Some(format!("Agent: {app_name}")),
                None,
            )
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "write_failed", e.to_string()))?;
        permissions.append_outcome_audit(
            app_id,
            endpoint,
            AgentPermissionScope::WriteDrafts,
            format!(
                "Saved draft \"{}\" to Private Inbox ({} chars).",
                saved.title,
                clean_content.len()
            ),
        );
        Ok(json!({
            "destination": "private_inbox",
            "item_id": saved.id.to_string(),
            "title": saved.title,
            "characters": clean_content.len(),
        }))
    }
}

fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "cloak_get_profile",
            "description": "Retrieve approved items from the user's Portable AI Profile (filtered by categories granted in Cloak Permission Center).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "categories": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional subset: about_me, how_i_work, my_projects, what_ive_learned, my_instructions."
                    },
                    "purpose": { "type": "string" }
                }
            }
        },
        {
            "name": "cloak_search_library",
            "description": "Search user-approved local Library folders on this device and return cited passages.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "max_hits": { "type": "integer" },
                    "purpose": { "type": "string" }
                }
            }
        },
        {
            "name": "cloak_get_memory",
            "description": "Read local Hermes-compatible USER.md and MEMORY.md when granted in Cloak Permission Center.",
            "inputSchema": {
                "type": "object",
                "properties": { "purpose": { "type": "string" } }
            }
        },
        {
            "name": "cloak_get_projects",
            "description": "Read the active or app-scoped Project Profile summary and notes when granted.",
            "inputSchema": {
                "type": "object",
                "properties": { "purpose": { "type": "string" } }
            }
        },
        {
            "name": "cloak_write_draft",
            "description": "Save a new Markdown draft to Cloak Private Inbox (default) or a specifically granted approved Library folder without overwriting existing files.",
            "inputSchema": {
                "type": "object",
                "required": ["title", "content"],
                "properties": {
                    "title": { "type": "string" },
                    "content": { "type": "string" },
                    "folder_name": { "type": "string" },
                    "purpose": { "type": "string" }
                }
            }
        }
    ])
}

fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    (
        status,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

fn mcp_result(id: Value, result: Value) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
    )
}

fn mcp_error(id: Value, code: i64, message: &str) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            },
        }),
    )
}
