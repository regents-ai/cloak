//! Host-side `cloak_door::ContextBackend` implementation for the GPUI desktop service.
//!
//! Connects CloakDoor (`/v1/context/*` and `/v1/context/mcp`) to live GPUI session posture,
//! `PermissionCenter` grants & interactive prompts, AI Profile, local memory (`USER.md` /
//! `MEMORY.md`), Library RAG search, Private Inbox drafts, OpenFace Swarm MCP, and all
//! 19 reviewed domain MCP tools (`cloak_tm_*`, `cloak_imd_*`, `cloak_poidh_*`, etc.).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use chrono::Utc;
use cloak_core::ai_profile::{AiProfileCategory, AiProfileEntry, AiProfileStore};
use cloak_core::permissions::{
    ContextPermissionScope, PermissionCenter, PermissionCheckOutcome, PermissionDuration,
    PermissionGrant,
};
use cloak_core::private_inbox::{PrivateInboxSource, PrivateInboxStore};
use cloak_core::projects::ProjectProfile;
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::read_bounded_regular_file_if_present;
use cloak_core::{DomainMcpCallContext, PrivacyShieldPolicy, TorManager};
use cloak_door::{
    BoxFuture, ContextBackend, ContextDraftRequest, ContextDraftResult, ContextMemorySnapshot,
    ContextPermissionDecision, ContextPermissionPrompt, ContextSearchHit, DoorFailure, DoorState,
};
use serde_json::Value;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::domains::door_gateway::discover_managed_tor_endpoint_in;
use crate::domains::types::{ServiceEvent, ServiceEventKind};
use crate::service::{DesktopService, ServiceInner, broadcast_event};

const PERMISSION_PROMPT_TIMEOUT_SECS: u64 = 60;
const MAX_MEMORY_FILE_BYTES: u64 = 32 * 1024;

struct PendingPermissionPrompt {
    prompt: ContextPermissionPrompt,
    responder: Option<oneshot::Sender<ContextPermissionDecision>>,
}

pub(crate) struct DesktopContextBackend {
    data_dir: PathBuf,
    door_state: DoorState,
    tor_manager: Arc<TorManager>,
    inner_weak: Weak<Mutex<ServiceInner>>,
    permissions: Mutex<PermissionCenter>,
    prompt_gate: tokio::sync::Mutex<()>,
    active_prompt: Mutex<Option<PendingPermissionPrompt>>,
    taskmarket_gate: Arc<tokio::sync::Mutex<()>>,
}

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn deny_decision() -> ContextPermissionDecision {
    ContextPermissionDecision {
        allowed: false,
        duration: None,
        allowed_profile_categories: Vec::new(),
    }
}

fn door_err(base: DoorFailure, code: &'static str, msg: impl Into<String>) -> DoorFailure {
    DoorFailure::new(base.status, code, msg)
}

fn safe_library_slug(title: &str) -> String {
    let mut slug: String = title
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let trimmed = slug.trim_matches('-');
    let base: String = if trimmed.is_empty() {
        "agent-draft".into()
    } else {
        trimmed.chars().take(64).collect()
    };
    format!("{base}.md")
}

fn read_memory_note(data_dir: &Path, name: &str) -> String {
    for candidate in [
        data_dir.join("memory").join(name),
        data_dir.join("memories").join(name),
        data_dir.join(name),
    ] {
        if let Ok(Some(bytes)) =
            read_bounded_regular_file_if_present(&candidate, MAX_MEMORY_FILE_BYTES, "local memory")
            && let Ok(text) = String::from_utf8(bytes)
            && !text.trim().is_empty()
        {
            return text;
        }
    }
    String::new()
}

fn existing_rag_db(data_dir: &Path) -> Option<PathBuf> {
    [
        data_dir.join("library").join("index.sqlite3"),
        data_dir.join("websites").join("index.sqlite3"),
        data_dir.join("rag.sqlite"),
        data_dir.join("library.sqlite"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

fn parse_tor_proxy(raw: &str) -> (Option<u16>, Option<String>) {
    if let Some(port) = raw
        .strip_prefix("socks5h://127.0.0.1:")
        .or_else(|| raw.strip_prefix("socks5://127.0.0.1:"))
        .and_then(|s| s.parse::<u16>().ok())
    {
        (Some(port), None)
    } else {
        (None, Some(raw.to_owned()))
    }
}

impl DesktopContextBackend {
    pub(crate) fn new(
        data_dir: PathBuf,
        door_state: DoorState,
        tor_manager: Arc<TorManager>,
        inner_weak: Weak<Mutex<ServiceInner>>,
    ) -> Arc<Self> {
        let permissions = PermissionCenter::open(&data_dir);
        Arc::new(Self {
            data_dir,
            door_state,
            tor_manager,
            inner_weak,
            permissions: Mutex::new(permissions),
            prompt_gate: tokio::sync::Mutex::new(()),
            active_prompt: Mutex::new(None),
            taskmarket_gate: Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub(crate) fn taskmarket_gate_arc(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.taskmarket_gate)
    }

    pub(crate) fn active_prompt(&self) -> Option<ContextPermissionPrompt> {
        if self.is_locked() {
            return None;
        }
        lock_unpoison(&self.active_prompt)
            .as_ref()
            .map(|p| p.prompt.clone())
    }

    pub(crate) fn respond_prompt(
        &self,
        prompt_id: Uuid,
        decision: ContextPermissionDecision,
    ) -> bool {
        let tx = {
            let mut slot = lock_unpoison(&self.active_prompt);
            let matches = slot
                .as_ref()
                .is_some_and(|p| p.prompt.prompt_id == prompt_id);
            if !matches {
                return false;
            }
            slot.take().and_then(|p| p.responder)
        };
        if let Some(tx) = tx {
            let _ = tx.send(decision);
        }
        self.emit_agent_home_update("Updated Context Permission prompt.");
        true
    }

    pub(crate) fn cancel_active_prompt(&self) {
        let tx = lock_unpoison(&self.active_prompt)
            .take()
            .and_then(|p| p.responder);
        if let Some(tx) = tx {
            let _ = tx.send(deny_decision());
        }
    }

    pub(crate) fn grant_scope(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        duration: PermissionDuration,
        categories: Vec<AiProfileCategory>,
    ) -> Result<PermissionGrant, String> {
        if self.is_locked() {
            return Err("Unlock Cloak before granting Context API permissions.".into());
        }
        let grant = lock_unpoison(&self.permissions).grant(
            app_id,
            app_name,
            scope,
            duration,
            categories,
            Utc::now(),
        )?;
        self.emit_agent_home_update(format!("Granted {} to {app_name}.", scope.title()));
        Ok(grant)
    }

    pub(crate) fn revoke_grant(&self, grant_id: Uuid) -> Result<bool, String> {
        if self.is_locked() {
            return Err("Unlock Cloak before revoking Context API permissions.".into());
        }
        let mut center = lock_unpoison(&self.permissions);
        if center.is_grants_corrupted() {
            return Err(
                "Permission grant store is corrupted; fix permissions/grants.json before modifying grants."
                    .into(),
            );
        }
        let revoked = center.revoke(grant_id);
        if let Some(err) = center.last_persistence_error() {
            return Err(format!("Could not persist grant revocation: {err}"));
        }
        drop(center);
        if revoked {
            self.emit_agent_home_update("Revoked Context API permission grant.");
        }
        Ok(revoked)
    }

    pub(crate) fn live_private_terms(&self) -> Vec<String> {
        if self.is_locked() {
            return Vec::new();
        }
        PrivacyShieldPolicy::parse_private_terms(
            &self.door_state.config().effective_private_words(None),
        )
    }

    fn is_locked(&self) -> bool {
        self.inner_weak
            .upgrade()
            .map(|arc| lock_unpoison(&arc).meta.locked)
            .unwrap_or(true)
    }

    fn emit_agent_home_update(&self, announcement: impl Into<String>) {
        if let Some(arc) = self.inner_weak.upgrade() {
            let mut g = lock_unpoison(&arc);
            let ev = ServiceEvent {
                seq: 0,
                service_generation: g.meta.service_generation,
                kind: ServiceEventKind::AgentHomeUpdated {
                    announcement: announcement.into(),
                },
            };
            broadcast_event(&mut g, ev);
        }
    }

    fn live_tor_endpoint(&self) -> (Option<u16>, Option<String>) {
        let cfg = self.door_state.config();
        if self.is_locked() || cfg.offline_session_enforced {
            return (None, None);
        }
        if let Some(addr) = self.tor_manager.socks_addr() {
            return (Some(addr.port()), self.tor_manager.status().unix_socks_path);
        }
        if let Some(unix) = self.tor_manager.status().unix_socks_path {
            return (None, Some(unix));
        }
        let tor_ok = self
            .inner_weak
            .upgrade()
            .is_some_and(|arc| lock_unpoison(&arc).meta.tor_available);
        discover_managed_tor_endpoint_in(&self.data_dir, tor_ok)
            .map(|raw| parse_tor_proxy(&raw))
            .unwrap_or((None, None))
    }
}

impl ContextBackend for DesktopContextBackend {
    fn check_permission(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
    ) -> PermissionCheckOutcome {
        if self.is_locked() {
            return PermissionCheckOutcome::HardBlocked {
                reason: "Cloak is locked; unlock before allowing Context API access.".into(),
            };
        }
        lock_unpoison(&self.permissions).check_and_consume(app_id, app_name, scope, Utc::now())
    }

    fn prompt_user<'a>(
        &'a self,
        app_id: Uuid,
        app_name: &'a str,
        scope: ContextPermissionScope,
        detail: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision> {
        let (app_name, detail) = (app_name.to_owned(), detail.to_owned());
        Box::pin(async move {
            if self.is_locked() {
                return deny_decision();
            }
            let _gate = self.prompt_gate.lock().await;
            if self.is_locked() {
                return deny_decision();
            }
            let prompt_id = Uuid::new_v4();
            let prompt = ContextPermissionPrompt {
                prompt_id,
                app_id,
                app_name: app_name.clone(),
                scope,
                scope_title: scope.title().into(),
                detail,
                timeout_seconds: PERMISSION_PROMPT_TIMEOUT_SECS,
            };
            let (tx, rx) = oneshot::channel();
            *lock_unpoison(&self.active_prompt) = Some(PendingPermissionPrompt {
                prompt,
                responder: Some(tx),
            });
            self.emit_agent_home_update(format!(
                "{app_name} requested {} permission.",
                scope.title()
            ));
            let outcome =
                tokio::time::timeout(Duration::from_secs(PERMISSION_PROMPT_TIMEOUT_SECS), rx).await;
            let cleared = {
                let mut slot = lock_unpoison(&self.active_prompt);
                if slot
                    .as_ref()
                    .is_some_and(|p| p.prompt.prompt_id == prompt_id)
                {
                    *slot = None;
                    true
                } else {
                    false
                }
            };
            if cleared {
                self.emit_agent_home_update("Context Permission prompt closed.");
            }
            if self.is_locked() {
                return deny_decision();
            }
            outcome
                .ok()
                .and_then(Result::ok)
                .unwrap_or_else(deny_decision)
        })
    }

    fn record_grant_and_consume(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        decision: &ContextPermissionDecision,
    ) -> Result<Vec<AiProfileCategory>, String> {
        let mut center = lock_unpoison(&self.permissions);
        let duration = decision.duration.unwrap_or(PermissionDuration::Once);
        let grant = center.grant(
            app_id,
            app_name,
            scope,
            duration,
            decision.allowed_profile_categories.clone(),
            Utc::now(),
        )?;
        if duration == PermissionDuration::Once {
            let _ = center.check_and_consume(app_id, app_name, scope, Utc::now());
        }
        drop(center);
        self.emit_agent_home_update(format!("Granted {} to {app_name}.", scope.title()));
        Ok(grant.allowed_profile_categories)
    }

    fn record_denial(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        detail: &str,
    ) {
        lock_unpoison(&self.permissions).record_audit(app_id, app_name, scope, "denied", detail);
    }

    fn read_profile(
        &self,
        allowed_categories: Option<&[AiProfileCategory]>,
    ) -> Vec<AiProfileEntry> {
        if self.is_locked() || !self.data_dir.join("profile").join("profile.json").is_file() {
            return Vec::new();
        }
        AiProfileStore::open(&self.data_dir).approved_entries(allowed_categories)
    }

    fn read_memory(&self) -> ContextMemorySnapshot {
        let cfg = self.door_state.config();
        if self.is_locked() || !cfg.local_use_memory {
            return ContextMemorySnapshot {
                user_md: String::new(),
                memory_md: String::new(),
            };
        }
        ContextMemorySnapshot {
            user_md: read_memory_note(&self.data_dir, "USER.md"),
            memory_md: read_memory_note(&self.data_dir, "MEMORY.md"),
        }
    }

    fn read_projects(&self) -> Vec<ProjectProfile> {
        if self.is_locked() {
            return Vec::new();
        }
        self.door_state.config().project_profiles
    }

    fn search_library(&self, query: &str, limit: usize) -> Vec<ContextSearchHit> {
        if self.is_locked() {
            return Vec::new();
        }
        let Some(db_path) = existing_rag_db(&self.data_dir) else {
            return Vec::new();
        };
        let Ok(idx) = LocalFolderRagIndex::open(&db_path) else {
            return Vec::new();
        };
        idx.hybrid_search(None, query, None, limit.clamp(1, 20))
            .unwrap_or_default()
            .into_iter()
            .map(|h| ContextSearchHit {
                path: h.relative_path,
                title: h.title.unwrap_or(h.citation),
                snippet: h.snippet,
            })
            .collect()
    }

    fn write_draft(
        &self,
        _app_id: Uuid,
        app_name: &str,
        request: &ContextDraftRequest,
        allowed_output_folder: Option<&str>,
    ) -> Result<ContextDraftResult, DoorFailure> {
        if self.is_locked() {
            return Err(door_err(
                DoorFailure::security_profile_blocked(""),
                "wallet_locked",
                "Unlock Cloak before writing agent drafts.",
            ));
        }
        let forbidden = |msg: &str| {
            door_err(
                DoorFailure::security_profile_blocked(""),
                "folder_not_approved",
                msg,
            )
        };
        let dest_kind = request
            .destination
            .as_deref()
            .unwrap_or("inbox")
            .trim()
            .to_ascii_lowercase();
        if dest_kind == "folder" || request.folder_path.is_some() || allowed_output_folder.is_some()
        {
            let grant_raw = allowed_output_folder
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    forbidden(
                        "Writing drafts to a folder requires an approved output folder grant.",
                    )
                })?;
            let target_raw = request
                .folder_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(grant_raw);
            let target_canon = fs::canonicalize(target_raw)
                .map_err(|_| forbidden("Target folder does not exist or is not approved."))?;
            let grant_canon = fs::canonicalize(grant_raw)
                .map_err(|_| forbidden("Approved output folder does not exist."))?;
            if target_canon != grant_canon {
                return Err(forbidden(
                    "This grant only allows writing drafts to its approved output folder.",
                ));
            }
            let db_path = existing_rag_db(&self.data_dir)
                .ok_or_else(|| forbidden("Target folder is not an approved Library folder."))?;
            let mut idx = LocalFolderRagIndex::open(&db_path).map_err(|_| {
                door_err(
                    DoorFailure::connected_apps_paused(),
                    "library_unavailable",
                    "Library index is unavailable.",
                )
            })?;
            let folder_id = idx
                .list_folders()
                .unwrap_or_default()
                .into_iter()
                .find(|f| fs::canonicalize(&f.path).is_ok_and(|c| c == target_canon))
                .map(|f| f.id)
                .ok_or_else(|| forbidden("Target folder is not an approved Library folder."))?;
            let base_slug = safe_library_slug(&request.title);
            let stem = base_slug.strip_suffix(".md").unwrap_or(&base_slug);
            let (mut dest, mut suffix) = (target_canon.join(&base_slug), 2usize);
            while dest.exists() {
                dest = target_canon.join(format!("{stem}-{suffix}.md"));
                suffix += 1;
            }
            let md = format!(
                "# {}\n\n- Drafted by: {app_name}\n- Created: {}\n\n{}\n",
                request.title.trim(),
                Utc::now().to_rfc3339(),
                request.content.trim()
            );
            fs::write(&dest, md.as_bytes()).map_err(|e| {
                door_err(
                    DoorFailure::connected_apps_paused(),
                    "write_failed",
                    e.to_string(),
                )
            })?;
            let _ = idx.reindex_folder(&folder_id);
            return Ok(ContextDraftResult {
                destination: "folder".into(),
                title: request.title.trim().into(),
                path: Some(dest.to_string_lossy().into()),
                inbox_item_id: None,
            });
        }
        let mut inbox = PrivateInboxStore::open(&self.data_dir);
        let item = inbox
            .add_item(
                Some(request.title.trim().into()),
                request.content.trim().into(),
                PrivateInboxSource::Note,
                Some(format!("Agent draft ({app_name})")),
            )
            .map_err(|e| door_err(DoorFailure::invalid(""), "invalid_request", e.to_string()))?;
        Ok(ContextDraftResult {
            destination: "inbox".into(),
            title: item.title,
            path: None,
            inbox_item_id: Some(item.id),
        })
    }

    fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid) -> Option<u64> {
        lock_unpoison(&self.permissions)
            .active_inference_budget_remaining_micro_usd(app_id, Utc::now())
    }

    fn reserve_inference_budget(
        &self,
        app_id: Uuid,
        max_micro_usd: u64,
    ) -> Result<Option<Uuid>, String> {
        lock_unpoison(&self.permissions).reserve_inference_budget(app_id, max_micro_usd, Utc::now())
    }

    fn settle_inference_budget_hold(&self, hold_id: Uuid, actual_micro_usd: u64) {
        lock_unpoison(&self.permissions).settle_inference_budget_hold(
            hold_id,
            actual_micro_usd,
            Utc::now(),
        );
    }

    fn charge_ambiguous_inference_budget_hold(&self, hold_id: Uuid) {
        lock_unpoison(&self.permissions)
            .charge_ambiguous_inference_budget_hold(hold_id, Utc::now());
    }

    fn release_inference_budget_hold(&self, hold_id: Uuid) {
        lock_unpoison(&self.permissions).release_inference_budget_hold(hold_id);
    }

    fn record_inference_spend(&self, app_id: Uuid, micro_usd: u64) {
        lock_unpoison(&self.permissions).record_inference_spend(app_id, micro_usd, Utc::now());
    }

    fn taskmarket_data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
        if self.is_locked() {
            return Some((SecurityProfile::LocalOnly, None, None));
        }
        let profile = self.door_state.config().effective_security_profile();
        let (port, unix) = self.live_tor_endpoint();
        Some((profile, port, unix))
    }

    fn offline_session_enforced(&self) -> bool {
        self.is_locked() || self.door_state.config().offline_session_enforced
    }

    fn taskmarket_gate(&self) -> Option<Arc<tokio::sync::Mutex<()>>> {
        Some(Arc::clone(&self.taskmarket_gate))
    }

    fn on_taskmarket_proposal(&self, _operation: &Value) {
        self.emit_agent_home_update("New Taskmarket proposal staged for owner review.");
    }

    fn on_agent_home_proposal(&self) {
        self.emit_agent_home_update("New Agent Home proposal staged for owner review.");
    }

    fn on_science_mutation(&self, tool: &str) {
        self.emit_agent_home_update(format!("Bio & Molecule updated via {tool}."));
    }

    fn private_terms(&self) -> Vec<String> {
        self.live_private_terms()
    }

    fn route_via_tor(&self) -> bool {
        let cfg = self.door_state.config();
        cfg.effective_security_profile().enforces_tor_and_cover() || cfg.firewall_snapshot.token_tor
    }

    fn dispatch_swarm_mcp_tool(
        &self,
        name: &str,
        args: &Value,
        ctx: &DomainMcpCallContext,
    ) -> Result<Value, (u16, &'static str, String)> {
        let home = cloak_core::user_home_dir().unwrap_or_else(|| self.data_dir.clone());
        cloak_model_share::mcp::dispatch_swarm_mcp_tool(&self.data_dir, &home, name, args, ctx)
    }
}

impl DesktopService {
    pub fn active_context_permission_prompt(&self) -> Option<ContextPermissionPrompt> {
        self.door_context_backend()?.active_prompt()
    }

    pub fn respond_context_permission_prompt(
        &self,
        prompt_id: Uuid,
        decision: ContextPermissionDecision,
    ) -> bool {
        self.door_context_backend()
            .is_some_and(|b| b.respond_prompt(prompt_id, decision))
    }

    pub fn grant_context_permission(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        duration: PermissionDuration,
        categories: Vec<AiProfileCategory>,
    ) -> Result<PermissionGrant, String> {
        let backend = self
            .door_context_backend()
            .ok_or_else(|| "Context API backend is not initialized yet.".to_owned())?;
        backend.grant_scope(app_id, app_name, scope, duration, categories)
    }

    pub fn revoke_context_permission_grant(&self, grant_id: Uuid) -> Result<bool, String> {
        if let Some(backend) = self.door_context_backend() {
            return backend.revoke_grant(grant_id);
        }
        let (locked, data_dir) = {
            let g = self.lock_inner();
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| "Profile data directory is unavailable.".to_owned())?;
            (g.meta.locked, dir)
        };
        if locked {
            return Err("Unlock Cloak before revoking Context API permissions.".into());
        }
        let mut center = PermissionCenter::open(&data_dir);
        if center.is_grants_corrupted() {
            return Err(
                "Permission grant store is corrupted; fix permissions/grants.json before modifying grants."
                    .into(),
            );
        }
        let revoked = center.revoke(grant_id);
        if let Some(err) = center.last_persistence_error() {
            return Err(format!("Could not persist grant revocation: {err}"));
        }
        Ok(revoked)
    }

    pub(crate) fn taskmarket_gate(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.door_context_backend()
            .map(|b| b.taskmarket_gate_arc())
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())))
    }
}
