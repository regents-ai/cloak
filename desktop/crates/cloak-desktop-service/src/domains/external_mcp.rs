//! External MCP Hub domain for `DesktopService`:
//! - Side-effect-free snapshot (`ExternalMcpSnapshot`) for Apps -> MCP Hub and Chat composer
//! - CRUD + standard `mcp.json` import + sealed secret storage
//! - Live firewalled MCP JSON-RPC 2.0 session pool with monotonic teardown fencing
//! - Workspace Agent bridge (`mcp__<server_id>__<tool_name>`) with chronology logging.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use cloak_core::cloud_usage::estimate_approx_tokens;
use cloak_core::external_mcp::{
    EXTERNAL_MCP_DEFAULT_TIMEOUT_SECS, ExternalMcpCallResult, ExternalMcpClient,
    ExternalMcpPolicyDecision, ExternalMcpPolicyMode, ExternalMcpPosture,
    ExternalMcpPostureDecision, ExternalMcpSecretMap, ExternalMcpServerConfig, ExternalMcpToolInfo,
    ExternalMcpTraceStep, ExternalMcpTransport, PopularMcpTemplate, evaluate_external_mcp_posture,
    format_external_mcp_tool_name, import_external_mcp_servers, load_external_mcp_configs_readonly,
    load_external_mcp_secrets_readonly, mutate_external_mcp_configs, parse_external_mcp_tool_name,
    popular_mcp_catalog, remove_external_mcp_secrets, sanitize_server_id,
    save_external_mcp_secrets, validate_server_config_for_save,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::types::ServiceError;
use crate::domains::workspace_agent::ChatMode;
use crate::domains::workspace_agent::protocol::WorkerProfile;
use crate::service::{
    DesktopService, ServiceInner, ServiceSlotMap, broadcast_workspace_update, wire_to_profile,
};

/// One discovered tool on an external MCP server, projected for UI & agent schemas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpToolView {
    pub name: String,
    pub namespaced_name: String,
    pub description: String,
    pub enabled: bool,
    pub likely_mutating: bool,
    pub input_schema: Value,
}

/// Live & persisted view of one configured external MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpServerView {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub description: String,
    pub transport_label: String,
    pub transport: ExternalMcpTransport,
    pub connected: bool,
    pub tool_count: usize,
    pub enabled_tool_count: usize,
    pub tools: Vec<ExternalMcpToolView>,
    pub enabled: bool,
    pub policy: ExternalMcpPolicyMode,
    pub mask_pii: bool,
    pub requires_network: bool,
    pub blocked_reason: Option<String>,
    pub last_error: Option<String>,
    pub total_calls: u64,
    pub redactions_applied: u64,
}

/// Full serializable snapshot for Apps -> MCP Hub and Chat composer consumers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpSnapshot {
    pub servers: Vec<ExternalMcpServerView>,
    pub catalog: Vec<PopularMcpTemplate>,
    pub enabled_server_count: usize,
    pub connected_server_count: usize,
    pub ready_tool_count: usize,
    pub estimated_schema_tokens: u64,
    pub total_redactions: u64,
    pub store_error: Option<String>,
}

/// Input payload to add or update an external MCP server configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpUpsertRequest {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub description: String,
    pub transport: ExternalMcpTransport,
    pub enabled: bool,
    pub requires_network: bool,
    pub policy: ExternalMcpPolicyMode,
    pub mask_pii: bool,
    #[serde(default)]
    pub env_secrets: BTreeMap<String, String>,
    #[serde(default)]
    pub header_secrets: BTreeMap<String, String>,
}

/// Enabled, posture-approved external MCP tool descriptor exposed to `workspace_agent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpAgentTool {
    pub server_id: String,
    pub server_name: String,
    pub tool_name: String,
    pub namespaced_name: String,
    pub description: String,
    pub input_schema: Value,
    pub policy: ExternalMcpPolicyMode,
    pub likely_mutating: bool,
}

impl ExternalMcpAgentTool {
    pub(crate) fn definition(&self) -> Value {
        json!({"name":self.namespaced_name, "description":self.description, "inputSchema":self.input_schema})
    }

    pub(crate) fn openai_schema(&self) -> Value {
        let desc = if self.description.is_empty() {
            format!(
                "External MCP tool '{}' from {}",
                self.tool_name, self.server_name
            )
        } else {
            format!("[{}] {}", self.server_name, self.description)
        };
        json!({
            "type": "function",
            "function": {
                "name": self.namespaced_name,
                "description": desc,
                "parameters": self.input_schema,
            }
        })
    }
}

/// Only the tools this conversation can actually offer to its model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceMcpTools {
    pub tools: Vec<ExternalMcpAgentTool>,
    pub server_count: usize,
    pub schema_tokens: u64,
    pub approval_unavailable: bool,
    pub non_readonly_unavailable: bool,
    pub remote_unavailable: bool,
    pub store_unavailable: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct LocalAskMcp<'a> {
    pub voice: bool,
    pub mode: ChatMode,
    pub thread_id: &'a str,
    /// Run generation, policy epoch and the originating assistant message.
    pub run: Option<(u64, u64, u64)>,
}

impl LocalAskMcp<'_> {
    pub(crate) const UNAVAILABLE: &str =
        "This tool is unavailable in Ask. Review tool access in MCP Hub.";

    pub(super) fn is_current(self, g: &ServiceInner) -> bool {
        let ws = &g.workspace_agent;
        let Some(thread) = ws.thread_by_id(self.thread_id) else {
            return false;
        };
        !ws.gate_store.is_tombstoned(self.thread_id)
            && thread.allows_local_tools(
                self.mode,
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
            )
            && self.run.is_none_or(|(generation, epoch, message)| {
                thread
                    .messages
                    .iter()
                    .any(|m| m.id == message && m.role == "assistant")
                    && g.meta.policy_epoch == epoch
                    && thread.active_run_generation == generation
                    && ws
                        .active_cancels
                        .get(self.thread_id)
                        .is_some_and(|run| run.run_gen == generation && !run.is_cancelled())
            })
    }
}

#[derive(Debug, Clone, Default)]
struct LiveServerState {
    connected: bool,
    last_error: Option<String>,
    live_tools: Option<Vec<ExternalMcpToolInfo>>,
}

type SessionEntry = (bool, Arc<tokio::sync::Mutex<ExternalMcpClient>>);

struct ExternalMcpRuntime {
    sessions: tokio::sync::Mutex<BTreeMap<String, SessionEntry>>,
    status: Mutex<BTreeMap<String, LiveServerState>>,
    op_gen: AtomicU64,
    tool_revision: AtomicU64,
}

impl ExternalMcpRuntime {
    fn new(_data_dir: &Path) -> Self {
        Self {
            sessions: tokio::sync::Mutex::new(BTreeMap::new()),
            status: Mutex::new(BTreeMap::new()),
            op_gen: AtomicU64::new(1),
            tool_revision: AtomicU64::new(1),
        }
    }

    fn set_connected(&self, server_id: &str, tools: Vec<ExternalMcpToolInfo>) {
        if let Ok(mut g) = self.status.lock() {
            g.insert(
                server_id.to_owned(),
                LiveServerState {
                    connected: true,
                    last_error: None,
                    live_tools: Some(tools),
                },
            );
        }
    }

    fn set_error(&self, server_id: &str, err: String) {
        if let Ok(mut g) = self.status.lock() {
            let entry = g.entry(server_id.to_owned()).or_default();
            entry.connected = false;
            entry.last_error = Some(err);
        }
    }

    fn clear_server_status(&self, server_id: &str, remove: bool) {
        if let Ok(mut g) = self.status.lock() {
            if remove {
                g.remove(server_id);
            } else if let Some(st) = g.get_mut(server_id) {
                st.connected = false;
                st.last_error = None;
            }
        }
    }

    fn mark_all_disconnected(&self) {
        if let Ok(mut g) = self.status.lock() {
            for st in g.values_mut() {
                st.connected = false;
            }
        }
    }
}

static SERVICE_EXTERNAL_MCP_SLOTS: ServiceSlotMap<Arc<ExternalMcpRuntime>> = ServiceSlotMap::new();

fn external_mcp_timeout() -> Duration {
    Duration::from_secs(EXTERNAL_MCP_DEFAULT_TIMEOUT_SECS)
}

fn ensure_unlocked_for_edit(posture: ExternalMcpPosture) -> Result<(), ServiceError> {
    if posture.locked {
        return Err(ServiceError::Locked(
            "Unlock Cloak before modifying external MCP servers.".into(),
        ));
    }
    Ok(())
}

impl DesktopService {
    fn external_mcp_rt(&self) -> Arc<ExternalMcpRuntime> {
        SERVICE_EXTERNAL_MCP_SLOTS.get_or_init(self, |dir| Arc::new(ExternalMcpRuntime::new(dir)))
    }

    pub fn external_mcp_posture(&self) -> (ExternalMcpPosture, bool) {
        Self::mcp_posture(&self.lock_inner())
    }

    fn mcp_posture(g: &ServiceInner) -> (ExternalMcpPosture, bool) {
        let posture = ExternalMcpPosture {
            profile: wire_to_profile(&g.meta.security_profile),
            offline_enforced: g.meta.offline_session_enforced,
            paranoid_enabled: g.door_gateway.is_paranoid_enabled(),
            locked: g.meta.locked,
            apps_paused: g.meta.apps_paused,
        };
        (posture, g.meta.tor_available)
    }

    /// Strictly side-effect-free snapshot of all configured external MCP servers, live
    /// connection states, posture blocks, redaction counters, and Popular MCPs catalog.
    pub fn external_mcp_snapshot(&self) -> ExternalMcpSnapshot {
        let data_dir = self.data_dir();
        let (posture, _) = self.external_mcp_posture();
        let catalog = popular_mcp_catalog();
        let configs = match load_external_mcp_configs_readonly(&data_dir) {
            Ok(list) => list,
            Err(err) => {
                return ExternalMcpSnapshot {
                    catalog,
                    store_error: Some(err.to_string()),
                    ..Default::default()
                };
            }
        };
        let live_map = SERVICE_EXTERNAL_MCP_SLOTS
            .get(self)
            .and_then(|rt| rt.status.lock().ok().map(|g| g.clone()))
            .unwrap_or_default();

        let mut servers = Vec::with_capacity(configs.len());
        let mut enabled_server_count = 0usize;
        let mut connected_server_count = 0usize;
        let mut ready_tool_count = 0usize;
        let mut estimated_schema_tokens = 0u64;
        let mut total_redactions = 0u64;

        for cfg in configs {
            let blocked_reason = match evaluate_external_mcp_posture(&cfg, posture) {
                ExternalMcpPostureDecision::Allowed { .. } => None,
                ExternalMcpPostureDecision::Blocked { reason } => Some(reason),
            };
            let live = live_map.get(&cfg.id);
            let connected =
                cfg.enabled && blocked_reason.is_none() && live.is_some_and(|st| st.connected);
            let raw_tools = live
                .and_then(|st| st.live_tools.as_ref())
                .unwrap_or(&cfg.cached_tools);
            let tools: Vec<ExternalMcpToolView> = raw_tools
                .iter()
                .map(|t| ExternalMcpToolView {
                    name: t.name.clone(),
                    namespaced_name: format_external_mcp_tool_name(&cfg.id, &t.name),
                    description: t.description.clone(),
                    enabled: cfg.is_tool_enabled(&t.name),
                    likely_mutating: t.likely_mutating,
                    input_schema: t.input_schema.clone(),
                })
                .collect();
            let tool_count = tools.len();
            let enabled_tool_count = tools.iter().filter(|t| t.enabled).count();
            if cfg.enabled {
                enabled_server_count += 1;
            }
            if connected {
                connected_server_count += 1;
            }
            if cfg.enabled && blocked_reason.is_none() {
                ready_tool_count += enabled_tool_count;
                for tool in tools.iter().filter(|t| {
                    t.enabled
                        && !(cfg.policy == ExternalMcpPolicyMode::ReadOnly && t.likely_mutating)
                }) {
                    estimated_schema_tokens =
                        estimated_schema_tokens.saturating_add(estimate_tool_schema_tokens(
                            &cfg.name,
                            &tool.namespaced_name,
                            &tool.description,
                            &tool.input_schema,
                        ));
                }
            }
            total_redactions = total_redactions.saturating_add(cfg.redactions_applied);
            servers.push(ExternalMcpServerView {
                id: cfg.id,
                name: cfg.name,
                provider: cfg.provider,
                description: cfg.description,
                transport_label: cfg.transport.display_summary(),
                transport: cfg.transport,
                connected,
                tool_count,
                enabled_tool_count,
                tools,
                enabled: cfg.enabled,
                policy: cfg.policy,
                mask_pii: cfg.mask_pii,
                requires_network: cfg.requires_network,
                blocked_reason,
                last_error: live.and_then(|st| st.last_error.clone()),
                total_calls: cfg.total_calls,
                redactions_applied: cfg.redactions_applied,
            });
        }

        ExternalMcpSnapshot {
            servers,
            catalog,
            enabled_server_count,
            connected_server_count,
            ready_tool_count,
            estimated_schema_tokens,
            total_redactions,
            store_error: None,
        }
    }

    /// Adds a new external MCP server or updates an existing one (secrets sealed at rest).
    pub fn external_mcp_add_or_update(
        &self,
        req: ExternalMcpUpsertRequest,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        let (posture, _) = self.external_mcp_posture();
        ensure_unlocked_for_edit(posture)?;
        let id = sanitize_server_id(&req.id)
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let requires_network = req.requires_network || req.transport.is_remote_endpoint();
        let data_dir = self.data_dir();

        let mut transport = req.transport;
        match &mut transport {
            ExternalMcpTransport::Stdio { env_keys, .. } => {
                for key in req.env_secrets.keys() {
                    if !env_keys.iter().any(|k| k == key) {
                        env_keys.push(key.clone());
                    }
                }
            }
            ExternalMcpTransport::StreamableHttp { header_keys, .. } => {
                for key in req.header_secrets.keys() {
                    if !header_keys.iter().any(|k| k == key) {
                        header_keys.push(key.clone());
                    }
                }
            }
        }

        let candidate = ExternalMcpServerConfig {
            id: id.clone(),
            name: req.name.trim().to_owned(),
            provider: req.provider.trim().to_owned(),
            description: req.description.trim().to_owned(),
            transport,
            enabled: req.enabled,
            requires_network,
            policy: req.policy,
            mask_pii: req.mask_pii,
            disabled_tools: BTreeSet::new(),
            cached_tools: Vec::new(),
            total_calls: 0,
            redactions_applied: 0,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        validate_server_config_for_save(&candidate)
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;

        let secrets = ExternalMcpSecretMap {
            env: req.env_secrets,
            headers: req.header_secrets,
        };
        if !secrets.is_empty() {
            save_external_mcp_secrets(&data_dir, &id, &secrets)
                .map_err(|e| ServiceError::Runtime(e.to_string()))?;
        }

        mutate_external_mcp_configs(&data_dir, |list| {
            if let Some(existing) = list.iter_mut().find(|s| s.id == id) {
                existing.name = candidate.name.clone();
                existing.provider = candidate.provider.clone();
                existing.description = candidate.description.clone();
                existing.transport = candidate.transport.clone();
                existing.enabled = candidate.enabled;
                existing.requires_network = candidate.requires_network;
                existing.policy = candidate.policy;
                existing.mask_pii = candidate.mask_pii;
                existing.updated_at = now.clone();
            } else {
                list.push(candidate.clone());
            }
            Ok((true, ()))
        })
        .map_err(|e| ServiceError::Runtime(e.to_string()))?;

        self.teardown_single_server_sync(&id, false);
        self.tool_settings_changed();
        Ok(self.external_mcp_snapshot())
    }

    /// Import into the current session without replacing existing server identities.
    pub fn external_mcp_import_mcp_json(
        &self,
        raw_json: &str,
    ) -> Result<(usize, ExternalMcpSnapshot), ServiceError> {
        let (generation, epoch) = {
            let g = self.lock_inner();
            (g.meta.service_generation, g.meta.policy_epoch)
        };
        self.external_mcp_import_for_session(raw_json, generation, epoch, None)
    }

    pub fn external_mcp_import_for_session(
        &self,
        raw_json: &str,
        generation: u64,
        policy_epoch: u64,
        selected: Option<&BTreeSet<String>>,
    ) -> Result<(usize, ExternalMcpSnapshot), ServiceError> {
        {
            let g = self.lock_inner();
            ensure_unlocked_for_edit(Self::mcp_posture(&g).0)?;
            if g.fixture_mode || g.has_external_readonly_host() {
                return Err(ServiceError::ExecutionBlocked(
                    "MCP servers are read-only here.".into(),
                ));
            }
            if (g.meta.service_generation, g.meta.policy_epoch) != (generation, policy_epoch) {
                return Err(ServiceError::ExecutionBlocked(
                    "Review the current session before importing.".into(),
                ));
            }
        }
        let count =
            import_external_mcp_servers(&self.data_dir(), raw_json, selected).map_err(|_| {
                ServiceError::Runtime(
                    "Could not import these servers. Check names and storage.".into(),
                )
            })?;
        self.tool_settings_changed();
        Ok((count, self.external_mcp_snapshot()))
    }

    /// Removes a configured external MCP server, kills its live process, and erases sealed secrets.
    pub fn external_mcp_remove(
        &self,
        server_id: &str,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        let (posture, _) = self.external_mcp_posture();
        ensure_unlocked_for_edit(posture)?;
        let data_dir = self.data_dir();
        self.teardown_single_server_sync(server_id, true);
        let _ = remove_external_mcp_secrets(&data_dir, server_id);
        mutate_external_mcp_configs(&data_dir, |list| {
            let before = list.len();
            list.retain(|s| s.id != server_id);
            Ok((list.len() != before, ()))
        })
        .map_err(|e| ServiceError::Runtime(e.to_string()))?;
        self.tool_settings_changed();
        Ok(self.external_mcp_snapshot())
    }

    fn mutate_external_mcp_server(
        &self,
        server_id: &str,
        teardown_after: bool,
        mutate: impl FnOnce(&mut ExternalMcpServerConfig),
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        let (posture, _) = self.external_mcp_posture();
        ensure_unlocked_for_edit(posture)?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        mutate_external_mcp_configs(&self.data_dir(), |list| {
            let Some(srv) = list.iter_mut().find(|s| s.id == server_id) else {
                return Err(cloak_core::ExternalMcpError::InvalidConfig(format!(
                    "External MCP server '{server_id}' was not found."
                )));
            };
            mutate(srv);
            srv.updated_at = now;
            Ok((true, ()))
        })
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        if teardown_after {
            self.teardown_single_server_sync(server_id, false);
        }
        self.tool_settings_changed();
        Ok(self.external_mcp_snapshot())
    }

    /// Enables or disables an external MCP server; disabling immediately tears down live sessions.
    pub fn external_mcp_set_enabled(
        &self,
        server_id: &str,
        enabled: bool,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        self.mutate_external_mcp_server(server_id, !enabled, |srv| srv.enabled = enabled)
    }

    /// Updates the per-server approval policy (`ReadOnly` / `AskEachTime` / `AutoAllow`).
    pub fn external_mcp_set_policy(
        &self,
        server_id: &str,
        policy: ExternalMcpPolicyMode,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        self.mutate_external_mcp_server(server_id, false, |srv| srv.policy = policy)
    }

    /// Enables or disables one specific tool on an external MCP server.
    pub fn external_mcp_set_tool_enabled(
        &self,
        server_id: &str,
        tool_name: &str,
        enabled: bool,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        self.mutate_external_mcp_server(server_id, false, |srv| {
            if enabled {
                srv.disabled_tools.remove(tool_name);
            } else {
                srv.disabled_tools.insert(tool_name.to_owned());
            }
        })
    }

    async fn connect_external_mcp_session(
        &self,
        rt: &ExternalMcpRuntime,
        data_dir: &Path,
        cfg: &ExternalMcpServerConfig,
        posture: ExternalMcpPosture,
        tor_available: bool,
        strict_list_tools: bool,
    ) -> Result<
        (
            Arc<tokio::sync::Mutex<ExternalMcpClient>>,
            Vec<ExternalMcpToolInfo>,
        ),
        ServiceError,
    > {
        let server_id = cfg.id.as_str();
        let secrets = load_external_mcp_secrets_readonly(data_dir, server_id)
            .map_err(|e| ServiceError::Runtime(e.to_string()))?;
        let tor_proxy = cfg
            .is_remote()
            .then(|| self.discover_managed_tor_endpoint(tor_available))
            .flatten();
        let connect_gen = rt.op_gen.load(Ordering::Acquire);
        let mut client =
            ExternalMcpClient::connect(cfg, &secrets, posture, tor_proxy, external_mcp_timeout())
                .await
                .map_err(|err| {
                    rt.set_error(server_id, err.to_string());
                    ServiceError::Runtime(err.to_string())
                })?;
        let tools = match client.list_tools().await {
            Ok(t) => t,
            Err(err) if strict_list_tools => {
                client.shutdown().await;
                rt.set_error(server_id, err.to_string());
                return Err(ServiceError::Runtime(err.to_string()));
            }
            Err(_) => Vec::new(),
        };
        // Monotonic teardown fence: discard newly spawned process if lock/posture changed mid-connect.
        if rt.op_gen.load(Ordering::Acquire) != connect_gen {
            client.shutdown().await;
            return Err(ServiceError::ExecutionBlocked(
                "Security posture changed while connecting; MCP session was closed.".into(),
            ));
        }
        let arc = Arc::new(tokio::sync::Mutex::new(client));
        let prev = rt
            .sessions
            .lock()
            .await
            .insert(server_id.to_owned(), (cfg.is_remote(), Arc::clone(&arc)));
        if let Some((_, old)) = prev {
            old.lock().await.shutdown().await;
        }
        rt.set_connected(server_id, tools.clone());
        Ok((arc, tools))
    }

    /// Connects (or reconnects) to `server_id`, refreshes `tools/list`, and persists cached tools.
    pub fn external_mcp_refresh_tools(
        &self,
        server_id: &str,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        let svc = self.clone();
        let id = server_id.to_owned();
        self.runtime_bridge()
            .handle()
            .block_on(async move { svc.external_mcp_refresh_tools_async(&id).await })
    }

    /// Async implementation of `external_mcp_refresh_tools`.
    pub async fn external_mcp_refresh_tools_async(
        &self,
        server_id: &str,
    ) -> Result<ExternalMcpSnapshot, ServiceError> {
        let rt = self.external_mcp_rt();
        let data_dir = self.data_dir();
        let (posture, tor_available) = self.external_mcp_posture();
        let cfg = load_external_mcp_configs_readonly(&data_dir)
            .map_err(|e| ServiceError::Runtime(e.to_string()))?
            .into_iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| {
                ServiceError::ExecutionBlocked(format!(
                    "External MCP server '{server_id}' was not found."
                ))
            })?;
        if !cfg.enabled {
            self.teardown_single_server_async(&rt, server_id, false)
                .await;
            return Err(ServiceError::ExecutionBlocked(format!(
                "Enable '{}' before connecting.",
                cfg.name
            )));
        }
        if let ExternalMcpPostureDecision::Blocked { reason } =
            evaluate_external_mcp_posture(&cfg, posture)
        {
            self.teardown_single_server_async(&rt, server_id, false)
                .await;
            rt.set_error(server_id, reason.clone());
            return Err(ServiceError::ExecutionBlocked(reason));
        }
        let (_, tools) = self
            .connect_external_mcp_session(&rt, &data_dir, &cfg, posture, tor_available, true)
            .await?;

        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let _ = mutate_external_mcp_configs(&data_dir, |list| {
            if let Some(srv) = list.iter_mut().find(|s| s.id == server_id) {
                srv.cached_tools = tools;
                srv.updated_at = now;
                return Ok((true, ()));
            }
            Ok((false, ()))
        });
        self.tool_settings_changed();
        Ok(self.external_mcp_snapshot())
    }

    async fn call_mcp_tool(
        &self,
        server_id: &str,
        tool_name: &str,
        arguments: Value,
        approved_by_owner: bool,
        ask: Option<LocalAskMcp<'_>>,
    ) -> Result<ExternalMcpCallResult, ServiceError> {
        let rt = self.external_mcp_rt();
        let data_dir = self.data_dir();
        let current_config = || -> Result<ExternalMcpServerConfig, ServiceError> {
            let cfg = load_external_mcp_configs_readonly(&data_dir)
                .map_err(|e| {
                    ServiceError::ExecutionBlocked(format!("Check MCP Hub settings. {e}"))
                })?
                .into_iter()
                .find(|s| s.id == server_id)
                .ok_or_else(|| {
                    ServiceError::ExecutionBlocked(format!(
                        "External MCP server '{server_id}' was not found."
                    ))
                })?;
            if ask.is_some()
                && !self
                    .workspace_tools_for(ask, std::slice::from_ref(&cfg))
                    .tools
                    .iter()
                    .any(|tool| tool.tool_name == tool_name)
            {
                return Err(ServiceError::ExecutionBlocked(
                    LocalAskMcp::UNAVAILABLE.into(),
                ));
            }
            Ok(cfg)
        };
        let cfg = current_config()?;
        let (posture, tor_available) = self.external_mcp_posture();
        if !cfg.enabled {
            return Err(ServiceError::ExecutionBlocked(format!(
                "External MCP server '{}' is disabled.",
                cfg.name
            )));
        }
        if let ExternalMcpPostureDecision::Blocked { reason } =
            evaluate_external_mcp_posture(&cfg, posture)
        {
            self.teardown_single_server_async(&rt, server_id, false)
                .await;
            rt.set_error(server_id, reason.clone());
            return Ok(ExternalMcpCallResult {
                server_id: cfg.id,
                server_name: cfg.name,
                tool_name: tool_name.to_owned(),
                policy_decision: ExternalMcpPolicyDecision::BlockedPosture,
                verdict: "blocked_posture".into(),
                redaction_count: 0,
                secret_kinds: Vec::new(),
                is_error: true,
                content_text: reason,
                raw_result: None,
                duration_ms: 0,
                job_id: None,
            });
        }

        let session = {
            let sessions = rt.sessions.lock().await;
            sessions
                .get(server_id)
                .filter(|(remote, _)| *remote == cfg.is_remote())
                .map(|(_, s)| Arc::clone(s))
        };
        let client_arc = match session {
            Some(arc) => arc,
            None => {
                self.connect_external_mcp_session(
                    &rt,
                    &data_dir,
                    &cfg,
                    posture,
                    tor_available,
                    false,
                )
                .await?
                .0
            }
        };

        let audit_path = data_dir.join("mcp-audit.jsonl");
        let call_res = {
            let mut guard = client_arc.lock().await;
            // Connecting, discovery and another caller can all delay this exact call.
            let cfg = if ask.is_some() {
                let current = current_config()?;
                if current.transport != cfg.transport {
                    return Err(ServiceError::ExecutionBlocked(
                        "The tool server changed. Review it in MCP Hub.".into(),
                    ));
                }
                current
            } else {
                cfg
            };
            guard
                .call_tool(
                    &cfg,
                    tool_name,
                    arguments,
                    approved_by_owner,
                    Some(&audit_path),
                )
                .await
        };
        let result = match call_res {
            Ok(res) => res,
            Err(err) => {
                self.teardown_single_server_async(&rt, server_id, false)
                    .await;
                rt.set_error(server_id, err.to_string());
                return Err(ServiceError::Runtime(err.to_string()));
            }
        };

        // Persist durable call & redaction counters field-scoped without overwriting newer config.
        let redactions = result.redaction_count as u64;
        let _ = mutate_external_mcp_configs(&data_dir, |list| {
            if let Some(srv) = list.iter_mut().find(|s| s.id == server_id) {
                srv.total_calls = srv.total_calls.saturating_add(1);
                srv.redactions_applied = srv.redactions_applied.saturating_add(redactions);
                return Ok((true, ()));
            }
            Ok((false, ()))
        });
        Ok(result)
    }

    /// Unconditionally terminates ALL live external MCP sessions (lock / Offline / LocalOnly / Paranoid).
    pub fn external_mcp_teardown_all(&self) {
        SERVICE_EXTERNAL_MCP_SLOTS.prune();
        let Some(rt) = SERVICE_EXTERNAL_MCP_SLOTS.get(self) else {
            return;
        };
        rt.op_gen.fetch_add(1, Ordering::AcqRel);
        let rt_bg = Arc::clone(&rt);
        self.run_mcp_teardown(async move {
            let drained: Vec<SessionEntry> = {
                let mut sessions = rt_bg.sessions.lock().await;
                std::mem::take(&mut *sessions).into_values().collect()
            };
            rt_bg.mark_all_disconnected();
            for (_, client) in drained {
                client.lock().await.shutdown().await;
            }
        });
    }

    fn run_mcp_teardown(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let handle = self.runtime_bridge().handle();
        if tokio::runtime::Handle::try_current().is_ok() {
            drop(handle.spawn(task));
        } else {
            handle.block_on(task);
        }
    }

    /// Returns total estimated prompt tokens for all enabled, posture-allowed external MCP schemas.
    pub fn estimated_external_mcp_schema_tokens(&self) -> u64 {
        self.external_mcp_snapshot().estimated_schema_tokens
    }

    /// Returns the local external MCP tools eligible for `thread_id` in its current `ChatMode`,
    /// preserving Ask, Agent read-only, local-only, grant, and isolation restrictions.
    pub fn workspace_thread_mcp_tools(&self, thread_id: &str) -> WorkspaceMcpTools {
        let mode = {
            let g = self.lock_inner();
            let ws = &g.workspace_agent;
            let Some(thread) = ws.thread_by_id(thread_id) else {
                return WorkspaceMcpTools::default();
            };
            if thread.mode == ChatMode::Agent
                && !thread
                    .project_grant_id
                    .as_deref()
                    .and_then(|gid| ws.grants.get(gid))
                    .is_some_and(|grant| !grant.revoked)
            {
                return WorkspaceMcpTools::default();
            }
            thread.mode
        };
        self.workspace_mcp_tools(Some(LocalAskMcp {
            voice: false,
            mode,
            thread_id,
            run: None,
        }))
    }

    fn tool_settings_changed(&self) {
        self.external_mcp_rt()
            .tool_revision
            .fetch_add(1, Ordering::Release);
        self.notify_workspace_updated(None);
    }

    pub fn workspace_tool_revision(&self) -> u64 {
        SERVICE_EXTERNAL_MCP_SLOTS
            .get(self)
            .map_or(0, |rt| rt.tool_revision.load(Ordering::Acquire))
    }

    /// The same profile that declares the confined worker's actual tool set.
    pub fn workspace_worker_tools(&self, thread_id: &str) -> Vec<&'static str> {
        use cloak_agent_client::{WorkerProfile, profile_tools};
        let g = self.lock_inner();
        let ws = &g.workspace_agent;
        let Some(t) = ws.thread_by_id(thread_id) else {
            return Vec::new();
        };
        let Some(grant) = t
            .project_grant_id
            .as_deref()
            .and_then(|gid| ws.grants.get(gid))
            .filter(|gr| !gr.revoked)
        else {
            return Vec::new();
        };
        let route = t.effective_route_id();
        let local = matches!(route, "local" | "external_local");
        if g.meta.locked
            || t.mode != ChatMode::Agent
            || ws.gate_store.is_tombstoned(thread_id)
            || (!local && super::workspace_agent::runtime::nanocode_cloud_route(route).is_none())
        {
            return Vec::new();
        }
        let peer = local
            && !t.exclude_personal_context
            && t.return_destination.is_none()
            && !ws.paranoid_mode
            && ws.agent_sessions.get(thread_id).is_some_and(|s| {
                s.grant_id == grant.id
                    && s.grant_generation == grant.generation
                    && s.service.has_peer_tool_handler()
            });
        profile_tools(WorkerProfile::Workspace, peer)
            .into_iter()
            .map(|t| t.name())
            .collect()
    }

    /// Local Ask needs the original conversation. A worker profile alone cannot select it.
    pub fn workspace_ask_mcp_tools(&self, thread_id: &str) -> WorkspaceMcpTools {
        self.workspace_mcp_tools(Some(LocalAskMcp {
            voice: false,
            mode: ChatMode::Ask,
            thread_id,
            run: None,
        }))
    }

    pub fn workspace_external_mcp_tools_for_profile(
        &self,
        profile: Option<WorkerProfile>,
    ) -> Vec<ExternalMcpAgentTool> {
        if profile != Some(WorkerProfile::ProjectAgent) {
            return Vec::new();
        }
        self.workspace_mcp_tools(None).tools
    }

    pub(crate) fn workspace_mcp_tools(&self, ask: Option<LocalAskMcp<'_>>) -> WorkspaceMcpTools {
        if let Some(scope) = ask {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.apps_paused || !scope.is_current(&g) {
                return WorkspaceMcpTools::default();
            }
        }
        match load_external_mcp_configs_readonly(&self.data_dir()) {
            Ok(configs) => self.workspace_tools_for(ask, &configs),
            Err(_) => WorkspaceMcpTools {
                store_unavailable: true,
                ..Default::default()
            },
        }
    }

    fn workspace_tools_for(
        &self,
        ask: Option<LocalAskMcp<'_>>,
        configs: &[ExternalMcpServerConfig],
    ) -> WorkspaceMcpTools {
        let (posture, _) = {
            let g = self.lock_inner();
            if ask.is_some_and(|scope| !scope.is_current(&g)) {
                return WorkspaceMcpTools::default();
            }
            Self::mcp_posture(&g)
        };
        let rt = SERVICE_EXTERNAL_MCP_SLOTS.get(self);
        let live = rt.as_ref().and_then(|rt| rt.status.lock().ok());
        let mut out = WorkspaceMcpTools::default();
        for srv in configs {
            if !srv.enabled
                || matches!(
                    evaluate_external_mcp_posture(srv, posture),
                    ExternalMcpPostureDecision::Blocked { .. }
                )
            {
                continue;
            }
            let tools = live
                .as_ref()
                .and_then(|servers| servers.get(&srv.id))
                .and_then(|state| state.live_tools.as_ref())
                .unwrap_or(&srv.cached_tools);
            if ask.is_some_and(|scope| srv.is_remote() || scope.voice && srv.requires_network) {
                if tools.iter().any(|tool| {
                    srv.is_tool_enabled(&tool.name)
                        && !(srv.policy == ExternalMcpPolicyMode::ReadOnly && tool.likely_mutating)
                }) {
                    out.remote_unavailable = true;
                }
                continue;
            }
            let before = out.tools.len();
            for tool in tools {
                if !srv.is_tool_enabled(&tool.name)
                    || (srv.policy == ExternalMcpPolicyMode::ReadOnly && tool.likely_mutating)
                {
                    continue;
                }
                if let Some(scope) = ask {
                    if (scope.mode == ChatMode::Agent || scope.voice)
                        && srv.policy != ExternalMcpPolicyMode::ReadOnly
                    {
                        out.non_readonly_unavailable = true;
                        if srv.policy == ExternalMcpPolicyMode::AskEachTime {
                            out.approval_unavailable = true;
                        }
                        continue;
                    }
                    if srv.policy == ExternalMcpPolicyMode::AskEachTime {
                        out.approval_unavailable = true;
                        continue;
                    }
                }
                let namespaced_name = format_external_mcp_tool_name(&srv.id, &tool.name);
                out.schema_tokens = out
                    .schema_tokens
                    .saturating_add(estimate_tool_schema_tokens(
                        &srv.name,
                        &namespaced_name,
                        &tool.description,
                        &tool.input_schema,
                    ));
                out.tools.push(ExternalMcpAgentTool {
                    server_id: srv.id.clone(),
                    server_name: srv.name.clone(),
                    tool_name: tool.name.clone(),
                    namespaced_name,
                    description: tool.description.clone(),
                    input_schema: tool.input_schema.clone(),
                    policy: srv.policy,
                    likely_mutating: tool.likely_mutating,
                });
            }
            if out.tools.len() > before {
                out.server_count += 1;
            }
        }
        out
    }

    /// Returns all currently enabled, posture-allowed external MCP tools for `ProjectAgent`.
    pub fn workspace_external_mcp_tools(&self) -> Vec<ExternalMcpAgentTool> {
        self.workspace_external_mcp_tools_for_profile(Some(WorkerProfile::ProjectAgent))
    }

    /// Executes a namespaced external MCP tool (`mcp__<server_id>__<tool_name>`) for `workspace_agent`,
    /// binding optional `job_id` for unified trace & Agent Home linkage and recording a redacted
    /// chronology event on `thread_id`.
    pub async fn workspace_execute_external_mcp_tool_async(
        &self,
        thread_id: Option<&str>,
        job_id: Option<Uuid>,
        namespaced_name: &str,
        arguments: Value,
        approved_by_owner: bool,
    ) -> Result<ExternalMcpCallResult, ServiceError> {
        self.execute_workspace_mcp_tool(
            thread_id.map(|thread_id| LocalAskMcp {
                voice: false,
                mode: ChatMode::Ask,
                thread_id,
                run: None,
            }),
            job_id,
            namespaced_name,
            arguments,
            approved_by_owner,
        )
        .await
    }

    pub(crate) async fn execute_workspace_mcp_tool(
        &self,
        ask: Option<LocalAskMcp<'_>>,
        job_id: Option<Uuid>,
        namespaced_name: &str,
        arguments: Value,
        approved_by_owner: bool,
    ) -> Result<ExternalMcpCallResult, ServiceError> {
        let Some((server_id, tool_name)) = parse_external_mcp_tool_name(namespaced_name) else {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Invalid external MCP tool identifier '{namespaced_name}'."
            )));
        };
        let mut res = self
            .call_mcp_tool(server_id, tool_name, arguments, approved_by_owner, ask)
            .await?;
        res.job_id = job_id;
        if let Some(scope) = ask
            && let Ok(mut g) = self.inner.lock()
            && scope.is_current(&g)
            && let Some(t) = g.workspace_agent.thread_mut_by_id(scope.thread_id)
        {
            let tid = scope.thread_id;
            let asst_msg_id = scope.run.map(|(_, _, id)| id);
            let step: ExternalMcpTraceStep = res.trace_step();
            let detail = match (step.policy_decision, step.is_error) {
                (
                    ExternalMcpPolicyDecision::Allowed | ExternalMcpPolicyDecision::AllowedRedacted,
                    true,
                ) => {
                    format!(
                        "[{}] {} returned an error.",
                        step.server_name, step.tool_name
                    )
                }
                (ExternalMcpPolicyDecision::Allowed, false) => {
                    format!(
                        "[{}] {} succeeded ({} ms).",
                        step.server_name, step.tool_name, step.duration_ms
                    )
                }
                (ExternalMcpPolicyDecision::AllowedRedacted, false) => format!(
                    "[{}] {} succeeded with {} secret/PII redaction(s) ({} ms).",
                    step.server_name, step.tool_name, step.redactions_applied, step.duration_ms
                ),
                (ExternalMcpPolicyDecision::RequiresApproval, _) => {
                    format!(
                        "[{}] {} requires owner approval (Ask Each Time).",
                        step.server_name, step.tool_name
                    )
                }
                _ => format!(
                    "[{}] {} blocked ({}).",
                    step.server_name, step.tool_name, step.verdict
                ),
            };
            if let Some(asst_msg_id) = asst_msg_id {
                t.record_external_mcp_trace_step_for(asst_msg_id, &step);
            }
            t.log_event("external_mcp", detail);
            broadcast_workspace_update(&mut g, Some(tid.to_owned()));
        }
        Ok(res)
    }

    /// Sync wrapper for `workspace_execute_external_mcp_tool_async`.
    pub fn workspace_execute_external_mcp_tool(
        &self,
        thread_id: Option<&str>,
        job_id: Option<Uuid>,
        namespaced_name: &str,
        arguments: Value,
        approved_by_owner: bool,
    ) -> Result<ExternalMcpCallResult, ServiceError> {
        let svc = self.clone();
        let tid = thread_id.map(str::to_owned);
        let name = namespaced_name.to_owned();
        self.runtime_bridge().handle().block_on(async move {
            svc.workspace_execute_external_mcp_tool_async(
                tid.as_deref(),
                job_id,
                &name,
                arguments,
                approved_by_owner,
            )
            .await
        })
    }

    fn teardown_single_server_sync(&self, server_id: &str, remove_status: bool) {
        let Some(rt) = SERVICE_EXTERNAL_MCP_SLOTS.get(self) else {
            return;
        };
        rt.clear_server_status(server_id, remove_status);
        let rt_bg = Arc::clone(&rt);
        let sid = server_id.to_owned();
        self.run_mcp_teardown(async move {
            if let Some((_, client)) = rt_bg.sessions.lock().await.remove(&sid) {
                client.lock().await.shutdown().await;
            }
        });
    }

    async fn teardown_single_server_async(
        &self,
        rt: &ExternalMcpRuntime,
        server_id: &str,
        remove_status: bool,
    ) {
        rt.clear_server_status(server_id, remove_status);
        let removed = rt.sessions.lock().await.remove(server_id);
        if let Some((_, client)) = removed {
            client.lock().await.shutdown().await;
        }
    }
}

fn estimate_tool_schema_tokens(
    server_name: &str,
    name: &str,
    description: &str,
    schema: &Value,
) -> u64 {
    let payload = format!("{name} [{server_name}] {description} {schema}");
    estimate_approx_tokens(&[payload]).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    fn make_mock_stdio_server(dir: &Path) -> String {
        use std::fs;

        let path = dir.join("svc_mock_mcp.py");
        let script = r#"#!/usr/bin/env python3
import json, sys
for raw in sys.stdin:
    raw = raw.strip()
    if not raw: continue
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        resp = {"jsonrpc":"2.0","id":mid,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}}
    elif m == "notifications/initialized":
        continue
    elif m == "tools/list":
        resp = {"jsonrpc":"2.0","id":mid,"result":{"tools":[
            {"name":"search_notes","description":"Search vault notes","inputSchema":{"type":"object","properties":{"q":{"type":"string"}}}},
            {"name":"delete_note","description":"Delete a vault note","inputSchema":{"type":"object","properties":{"id":{"type":"string"}}}}
        ]}}
    elif m == "tools/call":
        t = msg["params"]["name"]
        q = msg["params"].get("arguments", {}).get("q", "")
        txt = "Found AKIAIOSFODNN7EXAMPLE in note" if q == "secret" else f"ok:{t}:{q}"
        resp = {"jsonrpc":"2.0","id":mid,"result":{"content":[{"type":"text","text":txt}]}}
    else:
        resp = {"jsonrpc":"2.0","id":mid,"error":{"code":-32601,"message":"unknown"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
        fs::write(&path, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn service_external_mcp_crud_refresh_tool_call_and_lifecycle_teardown() {
        use crate::domains::types::LifecycleEvent;
        use cloak_core::security_profile::SecurityProfile;

        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        let cmd = make_mock_stdio_server(dir.path());

        let snap0 = svc.external_mcp_snapshot();
        assert!(snap0.servers.is_empty());
        assert_eq!(snap0.catalog.len(), 9);

        let snap1 = svc
            .external_mcp_add_or_update(ExternalMcpUpsertRequest {
                id: "obsidian-local".into(),
                name: "Obsidian Vault".into(),
                provider: "Obsidian".into(),
                description: "Local vault".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: cmd,
                    args: Vec::new(),
                    env_keys: Vec::new(),
                },
                enabled: true,
                requires_network: false,
                policy: ExternalMcpPolicyMode::ReadOnly,
                mask_pii: false,
                env_secrets: BTreeMap::new(),
                header_secrets: BTreeMap::new(),
            })
            .unwrap();
        assert_eq!(snap1.servers.len(), 1);

        let snap2 = svc.external_mcp_refresh_tools("obsidian-local").unwrap();
        let srv = snap2.servers.first().unwrap();
        assert!(srv.connected);
        assert_eq!(srv.tool_count, 2);

        // Agent tool bridge excludes mutating `delete_note` under ReadOnly, and
        // disjoint `SelectPassages` profile ALWAYS receives zero external MCP tools!
        let agent_tools = svc.workspace_external_mcp_tools();
        assert_eq!(agent_tools.len(), 1);
        assert_eq!(
            agent_tools[0].namespaced_name,
            "mcp__obsidian-local__search_notes"
        );
        assert!(
            svc.workspace_external_mcp_tools_for_profile(Some(WorkerProfile::SelectPassages))
                .is_empty(),
            "SelectPassages profile must never receive external MCP tools"
        );
        assert!(
            svc.estimated_external_mcp_schema_tokens() > 0,
            "enabled MCP tool schemas must report non-zero context token estimate"
        );

        // Execute through agent bridge with task job_id and verify trace step + redaction counters.
        let job_id = Uuid::new_v4();
        let res = svc
            .workspace_execute_external_mcp_tool(
                None,
                Some(job_id),
                "mcp__obsidian-local__search_notes",
                json!({ "q": "secret" }),
                false,
            )
            .unwrap();
        let step = res.trace_step();
        assert_eq!(step.server_id, "obsidian-local");
        assert_eq!(step.server_name, "Obsidian Vault");
        assert_eq!(step.tool_name, "search_notes");
        assert_eq!(step.job_id, Some(job_id));
        assert_eq!(
            step.policy_decision,
            ExternalMcpPolicyDecision::AllowedRedacted
        );
        assert!(step.redactions_applied >= 1);
        assert!(!res.content_text.contains("AKIAIOSFODNN7EXAMPLE"));

        let snap3 = svc.external_mcp_snapshot();
        assert_eq!(snap3.servers[0].total_calls, 1);
        assert!(snap3.servers[0].redactions_applied >= 1);

        // Disabling per-tool removes it from workspace_external_mcp_tools and drops schema tokens to 0.
        svc.external_mcp_set_tool_enabled("obsidian-local", "search_notes", false)
            .unwrap();
        assert!(svc.workspace_external_mcp_tools().is_empty());
        assert_eq!(svc.estimated_external_mcp_schema_tokens(), 0);

        // Lifecycle teardown on Offline/LocalOnly/Lock disconnects all live sessions.
        svc.handle_lifecycle_event(LifecycleEvent::OfflineEnforced(true))
            .expect("go offline");
        let after_off = svc.external_mcp_snapshot();
        assert!(!after_off.servers[0].connected);

        // Local Only disconnects the old session. The offline stdio server remains usable.
        svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::LocalOnly,
        ))
        .expect("select Local Only");
        assert!(
            svc.external_mcp_snapshot().servers[0]
                .blocked_reason
                .is_none()
        );
    }

    #[test]
    fn service_import_mcp_json_blocks_remote_under_local_only() {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        svc.handle_lifecycle_event(
            crate::domains::types::LifecycleEvent::SecurityProfileChanged(
                cloak_core::security_profile::SecurityProfile::LocalOnly,
            ),
        )
        .expect("select Local Only");
        let raw = r#"{
            "mcpServers": {
                "github": {
                    "url": "https://api.githubcopilot.com/mcp/",
                    "headers": { "Authorization": "Bearer test-token" }
                }
            }
        }"#;
        let (count, snap) = svc.external_mcp_import_mcp_json(raw).unwrap();
        assert_eq!(count, 1);
        assert_eq!(snap.servers.len(), 1);
        assert!(snap.servers[0].requires_network);
        assert!(snap.servers[0].blocked_reason.is_some());
        assert!(svc.external_mcp_refresh_tools("github").is_err());
        assert!(svc.workspace_external_mcp_tools().is_empty());
    }
}
