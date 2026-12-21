//! Host-side Local Context API (`/v1/context/*`) & Streamable HTTP MCP (`/v1/context/mcp`).

use std::path::PathBuf;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use cloak_core::app_platform::mcp_tool_def;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, DomainMcpCallContext, ImdMcpContext,
    PermissionCheckOutcome, PermissionDuration, PoidhMcpContext, PrivacyShield, ProjectProfile,
    SecurityProfile, all_domain_mcp_tool_definitions, dispatch_domain_mcp_tool_sync,
    dispatch_imd_mcp_tool, dispatch_poidh_mcp_tool, domain_needs_private_corpus, storage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::DoorFailure;
use crate::server::{BoxFuture, CONTEXT_CALL, check_context_request};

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
    fn offline_session_enforced(&self) -> bool { false }
    fn taskmarket_gate(&self) -> Option<Arc<tokio::sync::Mutex<()>>> { None }
    fn on_taskmarket_proposal(&self, _operation: &Value) {}
    fn on_agent_home_proposal(&self) {}
    fn on_science_mutation(&self, _tool: &str) {}
    fn pearl_has_api_key(&self) -> bool { cloak_core::has_stored_pearl_api_key(&self.taskmarket_data_dir()) }
    fn private_terms(&self) -> Vec<String> { Vec::new() }
    fn route_via_tor(&self) -> bool { false }
    fn dispatch_swarm_mcp_tool(
        &self,
        name: &str,
        _args: &Value,
        _ctx: &DomainMcpCallContext,
    ) -> Result<Value, (u16, &'static str, String)> {
        Err((501, "swarm_mcp_unavailable", format!("OpenFace Swarm MCP tool '{name}' is not attached to this backend.")))
    }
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
    let grant = match backend.check_permission(app_id, app_name, scope) {
        PermissionCheckOutcome::Allowed { grant } => Ok(AuthorizedScopeGrant {
            allowed_profile_categories: grant.allowed_profile_categories,
            allowed_output_folder: grant.allowed_output_folder,
        }),
        PermissionCheckOutcome::HardBlocked { reason } => Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", reason)),
        PermissionCheckOutcome::NeedsPrompt => {
            let decision = backend.prompt_user(app_id, app_name, scope, detail).await;
            check_context_request(app_id)?;
            if !decision.allowed {
                backend.record_denial(app_id, app_name, scope, "Denied or timed out in Permission Center.");
                return Err(DoorFailure::new(StatusCode::FORBIDDEN, "permission_denied", format!("Access to {} was denied.", scope.title())));
            }
            let cats = backend.record_grant_and_consume(app_id, app_name, scope, &decision)
                .map_err(|msg| DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", msg))?;
            Ok(AuthorizedScopeGrant { allowed_profile_categories: cats, allowed_output_folder: None })
        }
    }?;
    check_context_request(app_id)?;
    Ok(grant)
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
    check_context_request(app_id)?;
    backend.write_draft(app_id, app_name, req, allowed_output_folder)
}

fn collect_private_corpus(backend: &Arc<dyn ContextBackend>) -> Vec<(String, String)> {
    let mut corpus = Vec::new();
    for p in backend.read_projects() {
        let body = p.local_notes.trim().to_string();
        if !body.is_empty() {
            corpus.push((format!("Project: {}", p.name), body));
        }
    }
    let mem = backend.read_memory();
    if !mem.user_md.trim().is_empty() {
        corpus.push(("USER.md".into(), mem.user_md));
    }
    if !mem.memory_md.trim().is_empty() {
        corpus.push(("MEMORY.md".into(), mem.memory_md));
    }
    corpus
}

fn collect_project_private_terms(backend: &Arc<dyn ContextBackend>, include_backend: bool) -> Vec<String> {
    let mut merged = if include_backend { backend.private_terms() } else { Vec::new() };
    for term in backend
        .read_projects()
        .into_iter()
        .flat_map(|p| cloak_core::PrivacyShieldPolicy::parse_private_terms(&p.private_terms))
    {
        if !include_backend || !merged.iter().any(|x| x.eq_ignore_ascii_case(&term)) {
            merged.push(term);
        }
    }
    merged
}

fn mcp_err((st, code, msg): (u16, &'static str, String), default_status: StatusCode) -> DoorFailure {
    DoorFailure::new(StatusCode::from_u16(st).unwrap_or(default_status), code, msg)
}

fn validate_remote_mcp(
    tool: &str,
    is_remote: bool,
    profile: Option<SecurityProfile>,
    offline: bool,
) -> Result<(), DoorFailure> {
    cloak_core::validate_remote_domain_mcp_call(tool, is_remote, profile, offline)
        .map(|_| ())
        .map_err(|e| mcp_err(e, StatusCode::FORBIDDEN))
}

fn tor_proxy_url(tor_port: Option<u16>, tor_unix: Option<String>) -> Option<String> {
    tor_unix.or_else(|| tor_port.map(|p| format!("socks5h://127.0.0.1:{p}")))
}

async fn write_inbox_only_draft(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    tool_name: &str,
    title: String,
    content: String,
    forbidden_msg: &'static str,
) -> Result<Value, DoorFailure> {
    let req = ContextDraftRequest { title, content, destination: Some("inbox".into()), folder_path: None };
    let grant = authorize_scope_grant(
        backend,
        app_id,
        app_name,
        ContextPermissionScope::WriteDrafts,
        &format!("MCP tool {tool_name}"),
    )
    .await?;
    if grant.allowed_output_folder.is_some() {
        return Err(DoorFailure::new(StatusCode::FORBIDDEN, "folder_not_approved", forbidden_msg));
    }
    validate_and_write_draft(backend, app_id, app_name, &req, None)
        .map(|r| serde_json::to_value(r).unwrap_or(json!({})))
}

/// Tool descriptions before per-client filtering. Does not start the API or grant access.
pub fn context_mcp_tools(include_local_only: bool) -> Vec<Value> {
    let mut tools = vec![
        mcp_tool_def(
            "cloak_get_profile",
            "Read approved categories from the user's local Portable AI Profile.",
            json!({}),
            &[],
            false,
        ),
        mcp_tool_def(
            "cloak_search_library",
            "Search approved local Library files on this PC.",
            json!({"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 20}}),
            &["query"],
            false,
        ),
        mcp_tool_def("cloak_get_memory", "Read local USER.md and MEMORY.md notes.", json!({}), &[], false),
        mcp_tool_def("cloak_get_projects", "Read saved local Cloak project profiles.", json!({}), &[], false),
        mcp_tool_def(
            "cloak_write_draft",
            "Write a new non-overwriting Markdown draft into Private Inbox or an approved output Library folder (secrets are blocked).",
            json!({
                "title": {"type": "string"},
                "content": {"type": "string"},
                "destination": {"type": "string", "enum": ["inbox", "folder"]},
                "folderPath": {"type": "string"}
            }),
            &["title", "content"],
            false,
        ),
    ];
    if include_local_only {
        tools.extend([
            mcp_tool_def(
                "cloak_tacit_review",
                "Save an offline Tacit/STARFISH/Prove/PQ review checklist in Private Inbox with draft permission. No wallet access.",
                json!({"path": {"type": "string", "enum": ["Pay", "STARFISH", "Prove", "PQ"]}}),
                &["path"],
                false,
            ),
            mcp_tool_def(
                "cloak_tacit_registry",
                concat!(
                    "Read Cloak's pinned Tacit/STARFISH V2 + ERC-8810 mainnet contract registry, ",
                    "quantum status notice, and action-graph unblock preconditions. ",
                    "Offline, zero wallet access."
                ),
                json!({}),
                &[],
                false,
            ),
            mcp_tool_def(
                "cloak_starfish_verify_archive",
                concat!(
                    "Verify a public STARFISH V2 migration archive offline (SHA-256 tacit-v2-list, ",
                    "state chain, u128 totals). Does not verify SP1/Ziren ZK proofs; ",
                    "zero wallet access or network."
                ),
                json!({"rawJson": {"type": "string"}}),
                &["rawJson"],
                false,
            ),
            mcp_tool_def(
                "cloak_tacit_journal_status",
                concat!(
                    "Read recovered STARFISH V2 archive bookmarks, live share valuations, ",
                    "exodus/successor recovery advisory, and staged operation journal status. ",
                    "Read-only, zero private keys."
                ),
                json!({}),
                &[],
                false,
            ),
            mcp_tool_def(
                "cloak_seal_registry",
                concat!(
                    "Read Cloak's pinned Sepolia SEAL deployment, private Aave V3 earn positions, ",
                    "prover headroom, and disclosures. No wallet access or network calls."
                ),
                json!({}),
                &[],
                false,
            ),
            mcp_tool_def(
                "cloak_seal_validate_address",
                concat!(
                    "Validate a 1,758-character SEAL_... stealth payment address locally ",
                    "(suite, checksum, field and ML-KEM checks). No wallet access or network calls."
                ),
                json!({"address": {"type": "string"}}),
                &["address"],
                false,
            ),
            mcp_tool_def(
                "cloak_seal_draft_review",
                concat!(
                    "Save a Sepolia SEAL payment, Aave earn convert, swap, or backup review draft ",
                    "in Private Inbox. No wallet access; execution requires Touch ID in Cloak."
                ),
                json!({
                    "kind": {
                        "type": "string",
                        "enum": [
                            "deposit", "send_reclaimable", "send_final",
                            "convert", "withdraw", "rfq", "backup"
                        ]
                    },
                    "position": {"type": "string"},
                    "amountHuman": {"type": "string"},
                    "recipientSeal": {"type": "string"}
                }),
                &["kind"],
                false,
            ),
            mcp_tool_def(
                "cloak_wallet_propose_tx",
                concat!(
                    "Queue an ERC-7730 Clear-Sign wallet proposal (ERC-20 revoke, Gnosis Safe v1.4.1 execTransaction, ",
                    "or EVM call) into Cloak Agent Home -> Wallet Review for owner biometric approval. ",
                    "Never accesses private keys or broadcasts autonomously."
                ),
                json!({
                    "kind": {"type": "string", "enum": ["erc20_revoke", "safe_exec", "evm_call"]},
                    "chainId": {"type": "integer", "minimum": 1},
                    "targetAddress": {"type": "string"},
                    "spenderAddress": {"type": "string"},
                    "safeAddress": {"type": "string"},
                    "safeNonce": {"type": "integer", "minimum": 0},
                    "safeOperation": {"type": "integer", "enum": [0, 1]},
                    "valueWei": {"type": "string"},
                    "calldataHex": {"type": "string"},
                    "tokenSymbol": {"type": "string"},
                    "tokenDecimals": {"type": "integer", "minimum": 0, "maximum": 18},
                    "summary": {"type": "string"},
                    "idempotencyKey": {"type": "string"}
                }),
                &["kind", "targetAddress"],
                false,
            ),
        ]);
    }
    tools.extend(all_domain_mcp_tool_definitions());
    tools
}

pub fn capabilities_json() -> Value {
    let mut mcp_tools: Vec<String> = vec![
        "cloak_get_profile", "cloak_search_library", "cloak_get_memory", "cloak_get_projects",
        "cloak_write_draft",
    ].into_iter().map(str::to_string).collect();
    for def in all_domain_mcp_tool_definitions() {
        if let Some(n) = def.get("name").and_then(Value::as_str) { mcp_tools.push(n.to_string()); }
    }
    mcp_tools.extend([
        "cloak_tacit_review".to_string(),
        "cloak_tacit_registry".to_string(),
        "cloak_starfish_verify_archive".to_string(),
        "cloak_tacit_journal_status".to_string(),
        "cloak_seal_registry".to_string(),
        "cloak_seal_validate_address".to_string(),
        "cloak_seal_draft_review".to_string(),
        "cloak_wallet_propose_tx".to_string(),
    ]);
    json!({
        "schema": "regents-cloak.context-api.v1",
        "timestamp": Utc::now().to_rfc3339(),
        "endpoints": {
            "capabilities": "/v1/context/capabilities", "profile": "/v1/context/profile",
            "memory": "/v1/context/memory", "projects": "/v1/context/projects",
            "search": "/v1/context/search", "drafts": "/v1/context/drafts", "mcp": "/v1/context/mcp"
        },
        "grantableScopes": ["read_library_files", "read_ai_profile", "read_memory", "read_projects", "write_drafts"],
        "hardBlockedScopes": ["read_financial_info", "external_publication", "modify_security_posture"],
        "mcpTools": mcp_tools,
        "uiSettings": cloak_core::ui_settings_spec::ui_setting_specs_json()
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

fn build_domain_mcp_ctx(
    backend: &Arc<dyn ContextBackend>,
    app_name: &str,
    is_remote: bool,
    offline: bool,
    rt: &Option<(SecurityProfile, Option<u16>, Option<String>)>,
    private_terms: Vec<String>,
    private_corpus: Vec<(String, String)>,
) -> DomainMcpCallContext {
    let profile = rt
        .as_ref()
        .map(|(sp, _, _)| if offline { SecurityProfile::LocalOnly } else { *sp });
    DomainMcpCallContext {
        caller_label: Some(app_name.to_string()),
        is_remote,
        security_profile: profile,
        offline_session_enforced: offline,
        require_tor: Some(backend.route_via_tor()),
        tor_socks_port: rt.as_ref().and_then(|(_, p, _)| *p),
        tor_socks_unix_path: rt.as_ref().and_then(|(_, _, u)| u.clone()),
        private_terms,
        private_corpus,
    }
}

async fn spawn_mcp_blocking<F>(
    join_code: &'static str,
    f: F,
) -> Result<Value, DoorFailure>
where
    F: FnOnce() -> Result<Value, (u16, &'static str, String)> + Send + 'static,
{
    // A queued blocking worker can outlive the HTTP task which admitted it.
    let call = CONTEXT_CALL.try_with(Clone::clone).ok();
    tokio::task::spawn_blocking(move || {
        if let Some((state, id, Some(revision))) = call {
            state.check_registration(id, revision)?;
        }
        f().map_err(|e| mcp_err(e, StatusCode::BAD_REQUEST))
    })
        .await
        .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, join_code, e.to_string()))?
}

async fn dispatch_mcp_tool_call(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    app_name: &str,
    name: &str,
    args: &Value,
    is_remote: bool,
) -> Result<Option<Value>, DoorFailure> {
    let str_arg = |k: &str| args.get(k).and_then(Value::as_str);
    let tool_reason = format!("MCP tool {name}");
    let auth = |scope: ContextPermissionScope| {
        authorize_scope(backend, app_id, app_name, scope, &tool_reason)
    };
    let offline = backend.offline_session_enforced()
        || CONTEXT_CALL.try_with(|(state, id, rev)| rev.is_some() && state.app_local_only(*id)).unwrap_or(false);
    let rt = backend.taskmarket_runtime_context();
    let eff_profile = rt
        .as_ref()
        .map(|(sp, _, _)| if offline { SecurityProfile::LocalOnly } else { *sp });

    let out = match name {
        "cloak_get_profile" => {
            let cats = auth(ContextPermissionScope::ReadAiProfile).await?;
            Ok(json!({"entries": backend.read_profile((!cats.is_empty()).then_some(cats.as_slice()))}))
        }
        "cloak_search_library" => {
            let query = str_arg("query").unwrap_or("").trim();
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(8).clamp(1, 20) as usize;
            let reason = format!("MCP tool cloak_search_library ({query})");
            authorize_scope(
                backend, app_id, app_name, ContextPermissionScope::ReadLibraryFiles, &reason,
            )
            .await?;
            Ok(json!({"hits": backend.search_library(query, limit)}))
        }
        "cloak_get_memory" => {
            auth(ContextPermissionScope::ReadMemory).await?;
            Ok(serde_json::to_value(backend.read_memory()).unwrap_or(json!({})))
        }
        "cloak_get_projects" => {
            auth(ContextPermissionScope::ReadProjects).await?;
            Ok(json!({"projects": backend.read_projects()}))
        }
        "cloak_write_draft" => {
            let draft_req = ContextDraftRequest {
                title: str_arg("title").unwrap_or_default().into(),
                content: str_arg("content").unwrap_or_default().into(),
                destination: str_arg("destination").map(str::to_string),
                folder_path: str_arg("folderPath").or_else(|| str_arg("folder_path")).map(str::to_string),
            };
            let reason = format!("MCP tool cloak_write_draft ({})", draft_req.title.trim());
            let grant = authorize_scope_grant(backend, app_id, app_name, ContextPermissionScope::WriteDrafts, &reason).await?;
            let res = validate_and_write_draft(backend, app_id, app_name, &draft_req, grant.allowed_output_folder.as_deref())?;
            Ok(serde_json::to_value(res).unwrap_or(json!({})))
        }
        "cloak_tacit_review" if !is_remote => {
            let (title, content) = cloak_core::starfish::review_checklist(str_arg("path").unwrap_or(""))
                .map_err(|msg| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_path", msg))?;
            write_inbox_only_draft(
                backend, app_id, app_name, "cloak_tacit_review", title.into(), content.into(),
                concat!(
                    "cloak_tacit_review may only write drafts to Private Inbox. ",
                    "Grant unscoped write_drafts (Private Inbox) in Cloak Permission Center to unblock."
                ),
            )
            .await
        }
        "cloak_tacit_registry" if !is_remote => {
            auth(ContextPermissionScope::ReadProjects).await?;
            Ok(serde_json::to_value(cloak_core::starfish::registry_snapshot()).unwrap_or(json!({})))
        }
        "cloak_starfish_verify_archive" if !is_remote => {
            let raw = str_arg("rawJson").or_else(|| str_arg("raw_json")).unwrap_or("");
            auth(ContextPermissionScope::ReadProjects).await?;
            let report = cloak_core::starfish::verify_archive(raw).map_err(|msg| {
                DoorFailure::new(
                    StatusCode::BAD_REQUEST,
                    "invalid_archive",
                    format!(
                        "{msg} Provide a complete public STARFISH JSON archive \
                         from genesis (<= 1 MiB) and do not retry an uncertain move."
                    ),
                )
            })?;
            Ok(json!({
                "report": report,
                "zkProofsVerifiedOffline": false,
                "note": concat!(
                    "Verified SHA-256 tacit-v2-list commitments, state chain, ",
                    "and u128 totals offline. SP1/Ziren ZK proofs are NOT verified offline."
                )
            }))
        }
        "cloak_tacit_journal_status" if !is_remote => {
            auth(ContextPermissionScope::ReadProjects).await?;
            let view = cloak_core::starfish_journal::build_journal_view(
                &backend.taskmarket_data_dir(),
                Utc::now(),
            )
            .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, e.code, e.message))?;
            Ok(serde_json::to_value(view).unwrap_or(json!({})))
        }
        "cloak_seal_registry" if !is_remote => {
            auth(ContextPermissionScope::ReadProjects).await?;
            Ok(serde_json::to_value(cloak_core::seal::registry_snapshot(16 * 1_073_741_824)).unwrap_or(json!({})))
        }
        "cloak_seal_validate_address" if !is_remote => {
            auth(ContextPermissionScope::ReadProjects).await?;
            let summary = cloak_core::seal::validate_seal_address(str_arg("address").unwrap_or(""))
                .map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, e.code, e.message))?;
            Ok(serde_json::to_value(summary).unwrap_or(json!({})))
        }
        "cloak_seal_draft_review" if !is_remote => {
            let (title, content) = cloak_core::seal::review_draft(
                str_arg("kind").unwrap_or(""), str_arg("position"), str_arg("amountHuman"), str_arg("recipientSeal"),
            )
            .map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, e.code, e.message))?;
            write_inbox_only_draft(
                backend, app_id, app_name, "cloak_seal_draft_review", title, content,
                "cloak_seal_draft_review may only write drafts to Private Inbox.",
            )
            .await
        }
        "cloak_wallet_propose_tx" if !is_remote => {
            auth(ContextPermissionScope::WriteDrafts).await?;
            queue_agent_wallet_proposal(&backend.taskmarket_data_dir(), app_id, app_name, args)
        }
        n if n.starts_with("cloak_imd_") => {
            validate_remote_mcp(n, is_remote, eff_profile, offline)?;
            let is_draft = matches!(n, "cloak_imd_draft_request" | "cloak_imd_propose_request");
            let scope = if is_draft { ContextPermissionScope::WriteDrafts } else { ContextPermissionScope::ReadProjects };
            auth(scope).await?;
            let private_corpus = if is_draft { collect_private_corpus(backend) } else { Vec::new() };
            let (profile, tor_port, tor_unix) = rt.unwrap_or((SecurityProfile::LocalOnly, None, None));
            let tor_proxy = tor_proxy_url(tor_port, tor_unix);
            let private_terms = backend.private_terms();
            let ctx = ImdMcpContext {
                data_dir: &backend.taskmarket_data_dir(), security_profile: profile, offline,
                via_tor: profile.enforces_tor_and_cover() || backend.route_via_tor(),
                tor_proxy: tor_proxy.as_deref(), private_terms: &private_terms, private_corpus: &private_corpus,
            };
            check_context_request(app_id)?;
            dispatch_imd_mcp_tool(n, args, &ctx).await.map_err(|e| mcp_err(e, StatusCode::BAD_REQUEST))
        }
        n if n.starts_with("cloak_tm_") => {
            validate_remote_mcp(n, is_remote, eff_profile, offline)?;
            let scope = match n {
                "cloak_tm_stage_and_check" if is_remote && args.get("inlineContent").is_some() => {
                    ContextPermissionScope::WriteDrafts
                }
                "cloak_tm_stage_and_check" => ContextPermissionScope::ReadLibraryFiles,
                "cloak_tm_abstract_task"
                | "cloak_tm_draft_task_request"
                | "cloak_tm_register_holdout_suite"
                | "cloak_tm_deabstract_submission"
                | "cloak_tm_propose_action"
                | "cloak_tm_record_dead_end" => ContextPermissionScope::WriteDrafts,
                "cloak_tm_get_task" if args.get("createWorkspace").and_then(Value::as_bool).unwrap_or(false) => {
                    ContextPermissionScope::WriteDrafts
                }
                _ => ContextPermissionScope::ReadProjects,
            };
            auth(scope).await?;
            let gate = backend.taskmarket_gate();
            let _guard = match gate { Some(ref g) => Some(g.lock().await), None => None };
            let private_corpus = if domain_needs_private_corpus(n) { collect_private_corpus(backend) } else { Vec::new() };
            let runtime_sync = if offline { Some((SecurityProfile::LocalOnly, None, None)) } else { rt };
            let ctx = cloak_core::TaskmarketMcpContext {
                caller_label: Some(app_name.to_string()), is_remote, runtime_sync, private_corpus,
            };
            check_context_request(app_id)?;
            let val = cloak_core::dispatch_taskmarket_mcp_tool_with_context(&backend.taskmarket_data_dir(), n, args, &ctx)
                .await
                .map_err(|e| mcp_err(e, StatusCode::BAD_REQUEST))?;
            if n == "cloak_tm_propose_action" && let Some(op) = val.get("operation") {
                backend.on_taskmarket_proposal(op);
            } else if n == "cloak_tm_notify_match"
                && val.get("notified").and_then(Value::as_bool) == Some(true)
                && let Some(alert) = val.get("alert")
            {
                backend.on_taskmarket_proposal(alert);
            }
            Ok(val)
        }
        n if n.starts_with("cloak_poidh_") => {
            let (profile, tor_port, tor_unix) = rt.unwrap_or((SecurityProfile::LocalOnly, None, None));
            let eff_p = if offline { SecurityProfile::LocalOnly } else { profile };
            validate_remote_mcp(n, is_remote, Some(eff_p), offline)?;
            let scope = if n == "cloak_poidh_propose_tx" {
                ContextPermissionScope::WriteDrafts
            } else if n == "cloak_poidh_preflight_proof"
                && str_arg("filePath").is_some_and(|s| !s.trim().is_empty())
            {
                ContextPermissionScope::ReadLibraryFiles
            } else {
                ContextPermissionScope::ReadProjects
            };
            auth(scope).await?;
            let needs = domain_needs_private_corpus(n);
            let private_corpus = if needs { collect_private_corpus(backend) } else { Vec::new() };
            let private_terms = if needs { collect_project_private_terms(backend, false) } else { Vec::new() };
            let data_dir = backend.taskmarket_data_dir();
            let tor_proxy = tor_proxy_url(tor_port, tor_unix);
            let policy_epoch = cloak_core::agent_home::PolicyEpochStore::open(&data_dir)
                .current(Utc::now()).ok().flatten().map(|s| s.policy_epoch).unwrap_or(0);
            let ctx = PoidhMcpContext {
                data_dir: &data_dir, is_remote, security_profile: eff_p, offline,
                prefer_tor: eff_p.enforces_tor_and_cover() || backend.route_via_tor(),
                tor_socks_proxy: tor_proxy.as_deref(), private_terms: &private_terms,
                private_corpus: &private_corpus, app_name: Some(app_name), policy_epoch,
            };
            check_context_request(app_id)?;
            let value = dispatch_poidh_mcp_tool(n, args, &ctx).await.map_err(|e| mcp_err(e, StatusCode::BAD_REQUEST))?;
            if n == "cloak_poidh_propose_tx" {
                backend.on_agent_home_proposal();
            }
            Ok(value)
        }
        n if n.starts_with("cloak_swarm_") => {
            validate_remote_mcp(n, is_remote, eff_profile, offline)?;
            let scope = match n {
                "cloak_swarm_dedupe_scan" => ContextPermissionScope::ReadLibraryFiles,
                "cloak_swarm_propose_download" | "cloak_swarm_export_hf_cache" => ContextPermissionScope::WriteDrafts,
                _ => ContextPermissionScope::ReadProjects,
            };
            auth(scope).await?;
            let ctx = build_domain_mcp_ctx(backend, app_name, is_remote, offline, &rt, backend.private_terms(), Vec::new());
            let (backend_c, tool_name, args_owned) = (Arc::clone(backend), n.to_string(), args.clone());
            spawn_mcp_blocking("swarm_mcp_join", move || backend_c.dispatch_swarm_mcp_tool(&tool_name, &args_owned, &ctx)).await
        }
        n if cloak_core::find_domain_for_tool(n).is_some_and(|d| {
            !matches!(
                d.domain_id,
                "taskmarket" | "imd" | "pearl" | "poidh" | "model_swarm" | "agent_home"
            )
        }) => {
            let action = str_arg("action");
            let required_scopes: &[ContextPermissionScope] = match n {
                "cloak_regents_describe" | "cloak_regents_prepare" => &[],
                "cloak_mol_stage_upload" if is_remote && args.get("inlineContent").is_some() => {
                    &[ContextPermissionScope::WriteDrafts]
                }
                "cloak_mol_stage_upload" | "cloak_notebook_attach_file" | "cloak_yukon_inspect_checkout" => {
                    &[ContextPermissionScope::ReadLibraryFiles]
                }
                "cloak_bio_stage_openlabs_post"
                | "cloak_bio_propose_openlabs_post"
                | "cloak_bio_propose_launch_action"
                | "cloak_mol_propose_upload"
                | "cloak_mol_propose_role_change"
                | "cloak_mol_propose_tokenization"
                | "cloak_science_reconcile_op"
                | "cloak_arkhai_propose_deal"
                | "cloak_yukon_propose_submission"
                | "cloak_zama_propose_payment"
                | "cloak_monerium_draft_sepa_order"
                | "cloak_darkbloom_switch_model"
                | "cloak_darkbloom_autopilot"
                | "cloak_antseed_propose_action"
                | "cloak_visa_draft_save"
                | "cloak_visa_propose_submission"
                | "cloak_siwa_propose_grant"
                | "cloak_wallet_propose_private_pay" => &[ContextPermissionScope::WriteDrafts],
                "cloak_notebook_list"
                | "cloak_notebook_get"
                | "cloak_notebook_get_cells"
                | "cloak_notebook_get_outputs" => &[ContextPermissionScope::ReadProjects],
                _ if n.starts_with("cloak_notebook_") => &[ContextPermissionScope::WriteDrafts],
                "cloak_models_adopt_scan" if str_arg("adoptPath").is_some() => &[ContextPermissionScope::WriteDrafts],
                "cloak_models_adopt_scan" => &[ContextPermissionScope::ReadLibraryFiles],
                "cloak_sessions_import_scrub" | "cloak_kv_cache_inspect" => &[ContextPermissionScope::ReadMemory],
                "cloak_lora_plan_or_propose" if action == Some("propose") => &[ContextPermissionScope::WriteDrafts],
                "cloak_routines_manage" if matches!(action, Some("upsert" | "remove")) => {
                    &[ContextPermissionScope::WriteDrafts]
                }
                "cloak_speculative_check"
                    if args.get("baselineTps").and_then(Value::as_f64).is_none()
                        || args.get("draftTps").and_then(Value::as_f64).is_none() =>
                {
                    &[ContextPermissionScope::ReadLibraryFiles]
                }
                "cloak_yukon_stage_candidate" => {
                    &[ContextPermissionScope::ReadLibraryFiles, ContextPermissionScope::WriteDrafts]
                }
                "cloak_yukon_ledger" if action != Some("list") => &[ContextPermissionScope::WriteDrafts],
                _ => &[ContextPermissionScope::ReadProjects],
            };
            for &scope in required_scopes {
                auth(scope).await?;
            }
            let needs = domain_needs_private_corpus(n);
            let private_corpus = if needs { collect_private_corpus(backend) } else { Vec::new() };
            let private_terms = if needs { collect_project_private_terms(backend, true) } else { Vec::new() };
            let ctx = build_domain_mcp_ctx(backend, app_name, is_remote, offline, &rt, private_terms, private_corpus);
            let data_dir = backend.taskmarket_data_dir();
            let home = cloak_core::user_home_dir().unwrap_or_else(|| data_dir.clone());
            let (tool_name, args_owned) = (n.to_string(), args.clone());
            let out = spawn_mcp_blocking("mcp_worker_error", move || {
                dispatch_domain_mcp_tool_sync(&data_dir, &home, &tool_name, &args_owned, &ctx)
            })
            .await?;
            if (n.starts_with("cloak_bio_")
                || n.starts_with("cloak_mol_")
                || n.starts_with("cloak_science_")
                || n.starts_with("cloak_notebook_"))
                && !matches!(
                    n,
                    "cloak_bio_search_research"
                        | "cloak_bio_get_project"
                        | "cloak_bio_get_research_result"
                        | "cloak_bio_list_launches"
                        | "cloak_bio_research"
                        | "cloak_mol_list_labs"
                        | "cloak_mol_get_lab"
                        | "cloak_mol_list_files"
                        | "cloak_mol_get_provenance"
                        | "cloak_mol_get_tokenization"
                        | "cloak_science_list_ops"
                        | "cloak_science_get_op"
                        | "cloak_notebook_list"
                        | "cloak_notebook_get"
                        | "cloak_notebook_get_cells"
                        | "cloak_notebook_get_outputs"
                )
            {
                backend.on_science_mutation(n);
            }
            Ok(out)
        }
        n if n.starts_with("cloak_pack_") => {
            validate_remote_mcp(n, is_remote, eff_profile, offline)?;
            let scope = if n == "cloak_pack_rehearse_handoff" {
                ContextPermissionScope::WriteDrafts
            } else {
                ContextPermissionScope::ReadProjects
            };
            auth(scope).await?;
            let (data_dir, tool_name, args_owned) = (backend.taskmarket_data_dir(), n.to_string(), args.clone());
            let ctx = cloak_core::AgentHomeMcpContext {
                principal_id: Some(app_id), caller_label: app_name.to_string(), harness_id: None, is_remote,
                security_profile: rt.map(|(sp, _, _)| sp), offline_session_enforced: offline,
            };
            let response = spawn_mcp_blocking("agent_home_mcp_join", move || {
                cloak_core::dispatch_agent_home_mcp_tool(&data_dir, &tool_name, &args_owned, &ctx)
                    .map_err(|e| (e.http_status(), e.code(), e.to_string()))
            })
            .await;
            if response.is_ok() && n == "cloak_pack_rehearse_handoff" {
                backend.on_agent_home_proposal();
            }
            response
        }
        n if n.starts_with("cloak_pearl_") => {
            let scope = if n == "cloak_pearl_propose_run" {
                ContextPermissionScope::WriteDrafts
            } else {
                ContextPermissionScope::ReadProjects
            };
            auth(scope).await?;
            let profile = if offline {
                SecurityProfile::LocalOnly
            } else {
                rt.as_ref().map_or(SecurityProfile::LocalOnly, |c| c.0)
            };
            validate_remote_mcp(n, is_remote, Some(profile), offline)?;
            if offline && (is_remote || n == "cloak_pearl_propose_run") {
                return Err(DoorFailure::new(
                    StatusCode::FORBIDDEN,
                    "network_gate_blocked",
                    "Strict Offline Session blocks Pearl cloud runs and remote MCP access.",
                ));
            }
            let data_dir = backend.taskmarket_data_dir();
            let tor_running = rt.is_some_and(|(_, port, unix)| {
                port.is_some() || unix.as_deref().is_some_and(|s| !s.is_empty())
            });
            let p_ctx = cloak_core::PearlMcpDispatchContext {
                data_dir: &data_dir, security_profile: profile,
                has_api_key: backend.pearl_has_api_key(),
                is_remote_lease: is_remote, offline_session_enforced: offline,
                tor_running,
            };
            check_context_request(app_id)?;
            cloak_core::dispatch_pearl_mcp_tool(&p_ctx, n, args)
                .map_err(|e| mcp_err((e.http_status(), e.code(), e.to_string()), StatusCode::BAD_REQUEST))
        }
        _ => return Ok(None),
    };
    Ok(Some(out?))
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
    let all_tools = context_mcp_tools(allowed_tools.is_none());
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
                return (
                    rpc_err(
                        id, -32003,
                        format!("Tool '{name}' is not enabled on this Remote MCP Bridge lease."),
                        Some(json!({"code": "remote_mcp_tool_forbidden"})),
                    ),
                    0,
                );
            }
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            match dispatch_mcp_tool_call(backend, app_id, app_name, name, &args, allowed_tools.is_some()).await {
                Ok(None) => (rpc_err(id, -32601, format!("Unknown tool '{name}'"), None), 0),
                Ok(Some(mut data)) => {
                    let mut redacted = 0usize;
                    if redact_secrets_on_response {
                        let Ok(raw) = serde_json::to_vec(&data) else {
                            return (
                                rpc_err(
                                    id,
                                    -32003,
                                    "Blocked Remote MCP response: payload serialization failed before redaction.",
                                    Some(json!({"code": "remote_mcp_redaction_failed"})),
                                ),
                                0,
                            );
                        };
                        match cloak_core::redact_remote_mcp_json_secrets_strict(&raw) {
                            Ok((clean, n)) => {
                                if n > 0 {
                                    match serde_json::from_slice::<Value>(&clean) {
                                        Ok(v) => {
                                            data = v;
                                            redacted = n;
                                        }
                                        Err(_) => {
                                            return (
                                                rpc_err(
                                                    id,
                                                    -32003,
                                                    "Blocked Remote MCP response: redacted payload could not be verified.",
                                                    Some(json!({"code": "remote_mcp_redaction_failed"})),
                                                ),
                                                0,
                                            );
                                        }
                                    }
                                }
                            }
                            Err(msg) => {
                                return (
                                    rpc_err(
                                        id,
                                        -32003,
                                        msg,
                                        Some(json!({"code": "remote_mcp_redaction_failed"})),
                                    ),
                                    0,
                                );
                            }
                        }
                    }
                    let text = serde_json::to_string_pretty(&data).unwrap_or_default();
                    let payload = json!({"content": [{"type": "text", "text": text}], "structuredContent": data});
                    (rpc_ok(id, payload), redacted)
                }
                Err(err) => (rpc_err(id, -32003, err.message, Some(json!({"code": err.code}))), 0),
            }
        }
        _ => (rpc_err(id, -32601, format!("Method '{method}' not found"), None), 0),
    }
}

fn is_valid_nonzero_evm_hex(raw: &str) -> bool {
    let Some(hex) = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X")) else {
        return false;
    };
    hex.len() == 40
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
        && !hex.bytes().all(|b| b == b'0')
}

fn queue_agent_wallet_proposal(
    data_dir: &std::path::Path,
    app_id: Uuid,
    app_name: &str,
    args: &Value,
) -> Result<Value, DoorFailure> {
    const PINNED_MULTISEND_CALL_ONLY_V141: &str = "0x9641d764fc13c8B624c04430C7356C1C7C8102e2";
    let bad = |code: &'static str, msg: &str| DoorFailure::new(StatusCode::BAD_REQUEST, code, msg);
    let str_arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim);
    let kind = str_arg("kind").unwrap_or("");
    if !matches!(kind, "erc20_revoke" | "safe_exec" | "evm_call") {
        return Err(bad("invalid_kind", "kind must be erc20_revoke, safe_exec, or evm_call."));
    }
    let chain_id = args.get("chainId").and_then(Value::as_u64).unwrap_or(1);
    if chain_id == 0 {
        return Err(bad("invalid_chain_id", "chainId must be >= 1."));
    }
    let target = str_arg("targetAddress").unwrap_or("");
    if !is_valid_nonzero_evm_hex(target) {
        return Err(bad("invalid_target", "targetAddress must be a valid non-zero 0x EVM address."));
    }
    let spender = str_arg("spenderAddress");
    if kind == "erc20_revoke" && !spender.is_some_and(is_valid_nonzero_evm_hex) {
        return Err(bad("invalid_spender", "erc20_revoke requires a non-zero spenderAddress."));
    }
    let safe_addr = str_arg("safeAddress");
    let safe_op = args.get("safeOperation").and_then(Value::as_u64).unwrap_or(0);
    if kind == "safe_exec" {
        if !safe_addr.is_some_and(is_valid_nonzero_evm_hex) {
            return Err(bad("invalid_safe", "safe_exec requires a non-zero safeAddress."));
        }
        if safe_op > 1 {
            return Err(bad("invalid_safe_op", "safeOperation must be 0 (CALL) or 1 (MultiSendCallOnly)."));
        }
        if safe_op == 1 && !target.eq_ignore_ascii_case(PINNED_MULTISEND_CALL_ONLY_V141) {
            return Err(bad(
                "delegatecall_blocked",
                "Safe DELEGATECALL is blocked except to pinned MultiSendCallOnly v1.4.1.",
            ));
        }
    }
    let value_wei = str_arg("valueWei").unwrap_or("0");
    if value_wei.is_empty() || value_wei.len() > 78 || !value_wei.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad("invalid_value", "valueWei must be a canonical non-negative base-10 integer string."));
    }
    let calldata = str_arg("calldataHex").unwrap_or("0x");
    let cd_hex = calldata.strip_prefix("0x").or_else(|| calldata.strip_prefix("0X")).ok_or_else(|| {
        bad("invalid_calldata", "calldataHex must start with 0x.")
    })?;
    if cd_hex.len() > 32_768 || cd_hex.len() % 2 != 0 || !cd_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("invalid_calldata", "calldataHex must be valid even-length hex <= 16 KiB."));
    }

    let wallet_dir = data_dir.join("wallet");
    storage::reject_symlink_path(&wallet_dir)
        .map_err(|e| bad("symlink_blocked", &e.to_string()))?;
    let path = wallet_dir.join("agent-proposals.json");
    storage::reject_symlink_path(&path).map_err(|e| bad("symlink_blocked", &e.to_string()))?;

    let mut rows: Vec<Value> = cloak_core::app_platform::read_bounded_json(
        &path,
        cloak_core::app_platform::DEFAULT_JOURNAL_MAX_BYTES,
    )
    .ok()
    .flatten()
    .unwrap_or_default();

    let proposal_id = format!("mcp-wallet-{}", Uuid::new_v4().simple());
    let caller_id = format!("mcp.app.{app_id}");
    let idem = str_arg("idempotencyKey")
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| proposal_id.clone());
    if let Some(existing) = rows.iter().find(|r| {
        r.get("callerId").and_then(Value::as_str) == Some(caller_id.as_str())
            && r.get("idempotencyKey").and_then(Value::as_str) == Some(idem.as_str())
    }) {
        let existing_id = existing.get("proposalId").and_then(Value::as_str).unwrap_or(&proposal_id);
        return Ok(json!({
            "queued": true,
            "deduplicated": true,
            "proposalId": existing_id,
            "requiresOwnerReview": true,
        }));
    }

    let record = json!({
        "proposalId": proposal_id,
        "callerId": caller_id,
        "callerLabel": app_name,
        "idempotencyKey": idem,
        "kind": kind,
        "chainId": chain_id,
        "targetAddress": target,
        "spenderAddress": spender,
        "safeAddress": safe_addr,
        "safeNonce": args.get("safeNonce").and_then(Value::as_u64).unwrap_or(0),
        "safeOperation": safe_op,
        "valueWei": value_wei,
        "calldataHex": calldata,
        "tokenSymbol": str_arg("tokenSymbol").map(|s| s.chars().take(24).collect::<String>()),
        "tokenDecimals": args.get("tokenDecimals").and_then(Value::as_u64).map(|d| d.min(18)),
        "summary": str_arg("summary").map(|s| s.chars().take(240).collect::<String>()),
        "createdAt": chrono::Utc::now().to_rfc3339(),
    });
    rows.push(record);
    if rows.len() > 64 {
        let drop_n = rows.len() - 64;
        rows.drain(0..drop_n);
    }
    let bytes = serde_json::to_vec_pretty(&rows)
        .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "encode_failed", e.to_string()))?;
    storage::write_owner_only_atomically(&path, &bytes)
        .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "write_failed", e.to_string()))?;
    Ok(json!({
        "queued": true,
        "proposalId": proposal_id,
        "requiresOwnerReview": true,
        "note": concat!(
            "Queued in Cloak Agent Home -> Wallet Review. Private keys are never accessible ",
            "to agents; the owner must review ERC-7730 effects and verify with OS biometrics before signing."
        )
    }))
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
            fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
                Some((SecurityProfile::PrivateCloud, None, None))
            }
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

    #[tokio::test]
    async fn imd_mcp_enforces_backend_private_terms_and_policy_derived_via_tor() {
        struct ImdPolicyBackend { dir: PathBuf, profile: SecurityProfile, via_tor: bool, terms: Vec<String> }
        impl ContextBackend for ImdPolicyBackend {
            fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> PermissionCheckOutcome { PermissionCheckOutcome::NeedsPrompt }
            fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, ContextPermissionDecision> {
                Box::pin(async { ContextPermissionDecision { allowed: true, duration: None, allowed_profile_categories: vec![] } })
            }
            fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String> { Ok(vec![]) }
            fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
            fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> { vec![] }
            fn read_memory(&self) -> ContextMemorySnapshot { ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() } }
            fn read_projects(&self) -> Vec<ProjectProfile> { vec![] }
            fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> { vec![] }
            fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
            fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> { Some((self.profile, None, None)) }
            fn private_terms(&self) -> Vec<String> { self.terms.clone() }
            fn route_via_tor(&self) -> bool { self.via_tor }
        }
        let tmp = tempfile::tempdir().unwrap();
        let direct_backend: Arc<dyn ContextBackend> = Arc::new(ImdPolicyBackend {
            dir: tmp.path().to_path_buf(), profile: SecurityProfile::PrivateCloud, via_tor: false, terms: vec!["Project Obsidian".into()],
        });

        // 1. Configured private_terms MUST block leaking drafts instead of silently passing `&[]`.
        let blocked = call_mcp(&direct_backend, json!({"jsonrpc":"2.0","id":301,"method":"tools/call","params":{"name":"cloak_imd_draft_request","arguments":{
            "outputKind":"report","brief":"Summarize findings from Project Obsidian benchmarks"
        }}})).await;
        assert_eq!(blocked["error"]["data"]["code"], json!("disclosure_blocked"));

        // 2. Policy-derived via_tor=false under PrivateCloud allows direct public IMD reads even without Tor running.
        let status_direct = &call_mcp(&direct_backend, json!({"jsonrpc":"2.0","id":302,"method":"tools/call","params":{"name":"cloak_imd_status","arguments":{}}})).await["result"]["structuredContent"];
        assert_eq!(status_direct["capabilities"]["publicReadsAllowed"], json!(true));
        assert!(status_direct["capabilities"]["blockedReason"].is_null());

        // 3. Policy-derived via_tor=true without Tor fails closed asking to start Tor.
        let tor_backend: Arc<dyn ContextBackend> = Arc::new(ImdPolicyBackend {
            dir: tmp.path().to_path_buf(), profile: SecurityProfile::PrivateCloud, via_tor: true, terms: vec![],
        });
        let status_tor = &call_mcp(&tor_backend, json!({"jsonrpc":"2.0","id":303,"method":"tools/call","params":{"name":"cloak_imd_status","arguments":{}}})).await["result"]["structuredContent"];
        assert_eq!(status_tor["capabilities"]["publicReadsAllowed"], json!(false));
        assert!(status_tor["capabilities"]["blockedReason"].as_str().unwrap_or("").contains("Start Tor"));

        // 4. AnonCloud still blocks public IMD reads fail-closed even when route_via_tor=false.
        let anon_backend: Arc<dyn ContextBackend> = Arc::new(ImdPolicyBackend {
            dir: tmp.path().to_path_buf(), profile: SecurityProfile::AnonCloud, via_tor: false, terms: vec![],
        });
        let status_anon = &call_mcp(&anon_backend, json!({"jsonrpc":"2.0","id":304,"method":"tools/call","params":{"name":"cloak_imd_status","arguments":{}}})).await["result"]["structuredContent"];
        assert_eq!(status_anon["capabilities"]["publicReadsAllowed"], json!(false));
    }

    struct ScopeRecordingBackend {
        dir: PathBuf,
        allowed: std::collections::HashSet<ContextPermissionScope>,
        profile: SecurityProfile,
        offline: bool,
        requested: std::sync::Mutex<Vec<ContextPermissionScope>>,
    }

    impl ContextBackend for ScopeRecordingBackend {
        fn check_permission(
            &self,
            _: Uuid,
            _: &str,
            _: ContextPermissionScope,
        ) -> PermissionCheckOutcome {
            PermissionCheckOutcome::NeedsPrompt
        }

        fn prompt_user<'a>(
            &'a self,
            _: Uuid,
            _: &'a str,
            scope: ContextPermissionScope,
            _: &'a str,
        ) -> BoxFuture<'a, ContextPermissionDecision> {
            self.requested.lock().unwrap().push(scope);
            let allowed = self.allowed.contains(&scope);
            Box::pin(async move {
                ContextPermissionDecision {
                    allowed,
                    duration: None,
                    allowed_profile_categories: vec![],
                }
            })
        }

        fn record_grant_and_consume(
            &self,
            _: Uuid,
            _: &str,
            _: ContextPermissionScope,
            _: &ContextPermissionDecision,
        ) -> Result<Vec<AiProfileCategory>, String> {
            Ok(vec![])
        }

        fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
        fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> {
            vec![]
        }
        fn read_memory(&self) -> ContextMemorySnapshot {
            ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() }
        }
        fn read_projects(&self) -> Vec<ProjectProfile> {
            vec![]
        }
        fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> {
            vec![]
        }
        fn taskmarket_data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn taskmarket_runtime_context(
            &self,
        ) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
            Some((self.profile, None, None))
        }
        fn offline_session_enforced(&self) -> bool {
            self.offline
        }
    }

    #[tokio::test]
    async fn antseed_propose_action_requires_write_drafts_and_blocks_remote_mcp() {
        let tmp = tempfile::tempdir().unwrap();
        let read_only = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::ReadProjects]),
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let read_only_dyn: Arc<dyn ContextBackend> = read_only.clone();

        let health = call_mcp(
            &read_only_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 401,
                "method": "tools/call",
                "params": {"name": "cloak_antseed_health", "arguments": {}}
            }),
        )
        .await;
        assert!(health.get("error").is_none(), "expected health read to succeed: {health}");
        assert_eq!(
            *read_only.requested.lock().unwrap(),
            vec![ContextPermissionScope::ReadProjects]
        );

        let propose_args = json!({
            "action": "buyer_start",
            "destination": "local://antseed/buyer",
            "summary": "Start local Antseed buyer peer discovery",
            "maxCostMicroUsd": 0,
            "arguments": {}
        });
        read_only.requested.lock().unwrap().clear();
        let denied = call_mcp(
            &read_only_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 402,
                "method": "tools/call",
                "params": {"name": "cloak_antseed_propose_action", "arguments": propose_args}
            }),
        )
        .await;
        assert_eq!(denied["error"]["data"]["code"], json!("permission_denied"));
        assert_eq!(
            *read_only.requested.lock().unwrap(),
            vec![ContextPermissionScope::WriteDrafts]
        );
        let inbox = cloak_core::collect_pending_proposals(
            tmp.path(),
            SecurityProfile::PrivateCloud,
            false,
            1,
        );
        assert!(
            inbox.items.iter().all(|item| item.domain_id != "antseed"),
            "denied propose call must not persist an Antseed proposal"
        );

        let write_granted = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::WriteDrafts]),
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let write_granted_dyn: Arc<dyn ContextBackend> = write_granted.clone();
        let staged = call_mcp(
            &write_granted_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 403,
                "method": "tools/call",
                "params": {
                    "name": "cloak_antseed_propose_action",
                    "arguments": {
                        "action": "buyer_start",
                        "destination": "local://antseed/buyer",
                        "summary": "Start local Antseed buyer peer discovery",
                        "maxCostMicroUsd": 0,
                        "arguments": {}
                    }
                }
            }),
        )
        .await;
        assert!(staged.get("error").is_none(), "expected authorized propose to succeed: {staged}");
        assert_eq!(
            staged["result"]["structuredContent"]["status"],
            json!("pendingOwnerApproval")
        );
        assert_eq!(staged["result"]["structuredContent"]["executed"], json!(false));
        assert_eq!(
            *write_granted.requested.lock().unwrap(),
            vec![ContextPermissionScope::WriteDrafts]
        );

        write_granted.requested.lock().unwrap().clear();
        let allow = vec!["cloak_antseed_propose_action".to_string()];
        let (remote_resp, _) = handle_mcp_jsonrpc_scoped(
            &write_granted_dyn,
            Uuid::new_v4(),
            "[Remote Agent]",
            json!({
                "jsonrpc": "2.0",
                "id": 404,
                "method": "tools/call",
                "params": {"name": "cloak_antseed_propose_action", "arguments": {}}
            })
            .to_string()
            .as_bytes(),
            Some(&allow),
            true,
        )
        .await;
        let remote_val: Value =
            serde_json::from_slice(&to_bytes(remote_resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(remote_val["error"]["data"]["code"], json!("remote_mcp_tool_forbidden"));
        assert!(write_granted.requested.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cloak_pack_routes_to_agent_home_arm_with_write_drafts_principal_id_and_remote_gate() {
        let tmp = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let project_id = Uuid::new_v4();
        let mut pack_store = cloak_core::ProjectContextPackStore::open(tmp.path()).unwrap();
        pack_store
            .upsert_pack(
                cloak_core::ProjectContextPack {
                    project_id,
                    name: "Context Routing Spec".into(),
                    pack_version: 1,
                    pack_sha256: String::new(),
                    approved_folders: vec![],
                    output_folder: None,
                    private_terms: vec![],
                    local_notes: "Pack notes".into(),
                    allowed_providers: vec![],
                    max_task_cost_micro_usd: Some(0),
                    handoff_artifacts: vec![],
                    updated_at: now,
                },
                now,
            )
            .unwrap();

        let read_only = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::ReadProjects]),
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let read_only_dyn: Arc<dyn ContextBackend> = read_only.clone();

        let got = call_mcp(
            &read_only_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 501,
                "method": "tools/call",
                "params": {"name": "cloak_pack_get", "arguments": {"projectId": project_id}}
            }),
        )
        .await;
        assert!(got.get("error").is_none(), "expected cloak_pack_get to succeed: {got}");
        assert_eq!(got["result"]["structuredContent"]["projectId"], json!(project_id));

        let listed = call_mcp(
            &read_only_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 502,
                "method": "tools/call",
                "params": {"name": "cloak_pack_list_handoffs", "arguments": {"projectId": project_id}}
            }),
        )
        .await;
        assert!(listed.get("error").is_none(), "expected cloak_pack_list_handoffs to succeed: {listed}");
        assert_eq!(
            *read_only.requested.lock().unwrap(),
            vec![ContextPermissionScope::ReadProjects, ContextPermissionScope::ReadProjects]
        );

        read_only.requested.lock().unwrap().clear();
        let denied_rehearse = call_mcp(
            &read_only_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 503,
                "method": "tools/call",
                "params": {
                    "name": "cloak_pack_rehearse_handoff",
                    "arguments": {
                        "projectId": project_id,
                        "title": "Next Step",
                        "content": "Finish scope routing verification."
                    }
                }
            }),
        )
        .await;
        assert_eq!(denied_rehearse["error"]["data"]["code"], json!("permission_denied"));
        assert_eq!(
            *read_only.requested.lock().unwrap(),
            vec![ContextPermissionScope::WriteDrafts]
        );

        let caller_app_id = Uuid::new_v4();
        let write_granted = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::WriteDrafts]),
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let write_granted_dyn: Arc<dyn ContextBackend> = write_granted.clone();
        let resp = handle_mcp_jsonrpc(
            &write_granted_dyn,
            caller_app_id,
            "Claude Code",
            json!({
                "jsonrpc": "2.0",
                "id": 504,
                "method": "tools/call",
                "params": {
                    "name": "cloak_pack_rehearse_handoff",
                    "arguments": {
                        "projectId": project_id,
                        "title": "Next Step",
                        "content": "Finish scope routing verification."
                    }
                }
            })
            .to_string()
            .as_bytes(),
        )
        .await;
        let rehearse_val: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert!(
            rehearse_val.get("error").is_none(),
            "expected authorized rehearse to succeed: {rehearse_val}"
        );
        let sc = &rehearse_val["result"]["structuredContent"];
        assert_eq!(sc["awaitingHumanApproval"], json!(true));
        assert_eq!(sc["proposal"]["principalId"], json!(caller_app_id));
        assert_eq!(
            sc["proposal"]["approvalBindingV3"]["approvingPrincipalId"],
            json!(caller_app_id)
        );
        assert_eq!(
            *write_granted.requested.lock().unwrap(),
            vec![ContextPermissionScope::WriteDrafts]
        );

        // Remote MCP gates reject rehearse, unknown cloak_pack_* tools, and offline pack reads before prompting.
        write_granted.requested.lock().unwrap().clear();
        let remote_rehearse = dispatch_mcp_tool_call(
            &write_granted_dyn,
            caller_app_id,
            "[Remote Agent]",
            "cloak_pack_rehearse_handoff",
            &json!({"projectId": project_id, "title": "Remote", "content": "Blocked"}),
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(remote_rehearse.code, "remote_mcp_tool_forbidden");

        let remote_unknown = dispatch_mcp_tool_call(
            &write_granted_dyn,
            caller_app_id,
            "[Remote Agent]",
            "cloak_pack_unknown",
            &json!({}),
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(remote_unknown.code, "remote_mcp_tool_forbidden");
        assert!(write_granted.requested.lock().unwrap().is_empty());

        let offline_backend = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::ReadProjects]),
            profile: SecurityProfile::PrivateCloud,
            offline: true,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let offline_dyn: Arc<dyn ContextBackend> = offline_backend.clone();
        let offline_remote_get = dispatch_mcp_tool_call(
            &offline_dyn,
            caller_app_id,
            "[Remote Agent]",
            "cloak_pack_get",
            &json!({"projectId": project_id}),
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(offline_remote_get.code, "network_gate_blocked");
        assert!(offline_backend.requested.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn monerium_draft_tool_requires_write_drafts_scope() {
        let tmp = tempfile::tempdir().unwrap();
        let read_only = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::ReadProjects]),
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let read_only_dyn: Arc<dyn ContextBackend> = read_only.clone();
        let draft_args = json!({
            "environment": "sandbox",
            "chain": "base",
            "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
            "recipientName": "Northwind GmbH",
            "recipientIban": "DE89370400440532013000",
            "amountEur": "42.00",
            "rationale": "Monthly invoice"
        });
        let denied = call_mcp(
            &read_only_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 901,
                "method": "tools/call",
                "params": {"name": "cloak_monerium_draft_sepa_order", "arguments": draft_args}
            }),
        )
        .await;
        assert_eq!(denied["error"]["data"]["code"], json!("permission_denied"));
        assert_eq!(
            *read_only.requested.lock().unwrap(),
            vec![ContextPermissionScope::WriteDrafts]
        );
        let journal = cloak_core::load_monerium_journal_read_only(
            tmp.path(),
            cloak_core::MoneriumEnvironment::Sandbox,
        )
        .unwrap();
        assert!(journal.drafts.is_empty());

        cloak_core::agent_home::PolicyEpochStore::open(tmp.path())
            .observe(
                cloak_core::agent_home::PolicyDimensions::default(),
                chrono::Utc::now(),
            )
            .unwrap();
        let write_ok = Arc::new(ScopeRecordingBackend {
            dir: tmp.path().to_path_buf(),
            allowed: std::collections::HashSet::from([ContextPermissionScope::WriteDrafts]),
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            requested: std::sync::Mutex::new(Vec::new()),
        });
        let write_ok_dyn: Arc<dyn ContextBackend> = write_ok.clone();
        let staged = call_mcp(
            &write_ok_dyn,
            json!({
                "jsonrpc": "2.0",
                "id": 902,
                "method": "tools/call",
                "params": {"name": "cloak_monerium_draft_sepa_order", "arguments": draft_args}
            }),
        )
        .await;
        assert!(staged.get("error").is_none(), "expected write-granted draft: {staged}");
        assert_eq!(
            *write_ok.requested.lock().unwrap(),
            vec![ContextPermissionScope::WriteDrafts]
        );
        let saved = cloak_core::load_monerium_journal_read_only(
            tmp.path(),
            cloak_core::MoneriumEnvironment::Sandbox,
        )
        .unwrap();
        assert_eq!(saved.drafts.len(), 1);
    }
}
