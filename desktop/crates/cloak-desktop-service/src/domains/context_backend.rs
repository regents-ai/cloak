//! Local context and MCP permissions shared by all windows on this gateway.

use super::door_gateway::discover_managed_tor_endpoint_in;
use super::types::{ContextPermissionPromptDto, ServiceEvent, ServiceEventKind};
use super::workspace_agent::project_commit::ProjectRoot;
use crate::service::{DesktopService, ServiceInner, broadcast_event, broadcast_workspace_update};
use chrono::Utc;
use cloak_core::permissions::PermissionGrant;
use cloak_core::storage::{open_regular_file_no_follow, reject_symlink_path};
use cloak_core::{
    AiProfileCategory, AiProfileEntry, AiProfileStore, CloakConfig, ContextPermissionScope,
    DomainMcpCallContext, LocalFolderRagIndex, PermissionCenter, PermissionCheckOutcome,
    PermissionDuration, PrivacyShieldPolicy, PrivateInboxSource, PrivateInboxStore, ProjectProfile,
    SecurityProfile, TorManager, safe_library_slug,
};
use cloak_door::{
    BoxFuture, ContextBackend, ContextDraftRequest, ContextDraftResult, ContextMemorySnapshot,
    ContextPermissionDecision, ContextSearchHit, DoorFailure, DoorState,
};
use cloak_model_share::runtime::ShareRuntimeManager;
use rusqlite::{Connection, DatabaseName, OpenFlags};
use serde_json::Value;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use uuid::Uuid;

const PROMPT_TIMEOUT: Duration = Duration::from_secs(60);
const LOCKED: &str =
    "Cloak is locked. Unlock Cloak before apps can access local context or MCP tools.";

// A connected app can run concurrent tasks. Bind an open prompt to the task that actually asked.
tokio::task_local! {
    pub(super) static REQUESTING_TASK: Uuid;
}

struct PendingContextPrompt {
    prompt: ContextPermissionPromptDto,
    task_id: Option<Uuid>,
    generation: u64,
    // Only the prompt currently shown to the owner can accept a response.
    responder: Option<oneshot::Sender<ContextPermissionDecision>>,
}

pub(crate) struct DesktopContextBackend {
    data_dir: PathBuf,
    // DoorState owns the backend. Detach its return reference when the gateway shuts down.
    door_state: Mutex<Option<DoorState>>,
    tor_manager: Arc<TorManager>,
    inner_weak: Weak<Mutex<ServiceInner>>,
    read_only: bool,
    share_manager: Arc<ShareRuntimeManager>,
    swarm_proposals_epoch: Arc<AtomicU64>,
    permissions: Arc<Mutex<PermissionCenter>>,
    ai_profile: Arc<Mutex<AiProfileStore>>,
    private_inbox: Arc<Mutex<PrivateInboxStore>>,
    taskmarket_gate: Arc<AsyncMutex<()>>,
    prompt_gate: Arc<AsyncMutex<()>>,
    prompts: Mutex<Vec<PendingContextPrompt>>,
}

fn parse_tor_proxy(raw: &str) -> (Option<u16>, Option<String>) {
    let trimmed = raw.trim();
    if let Some(unix) = trimmed.strip_prefix("unix:") {
        return (None, Some(unix.to_owned()));
    }
    let host_port = trimmed
        .strip_prefix("socks5h://")
        .or_else(|| trimmed.strip_prefix("socks5://"))
        .unwrap_or(trimmed);
    let port = host_port
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok());
    (port, None)
}

fn deny() -> ContextPermissionDecision {
    ContextPermissionDecision {
        allowed: false,
        duration: None,
        allowed_profile_categories: Vec::new(),
    }
}

// Also withdraw the prompt if the requester disconnects and its future is dropped.
struct PromptWait<'a> {
    backend: &'a DesktopContextBackend,
    prompt_id: Uuid,
}

impl Drop for PromptWait<'_> {
    fn drop(&mut self) {
        self.backend.finish_prompt(Some(self.prompt_id), deny());
    }
}

impl ServiceInner {
    // Window hiding and rail changes lock the session without suspending the gateway.
    pub(crate) fn cancel_locked_context_prompt(&mut self) {
        if let Some(rt) = self.door_gateway.get() {
            rt.context_backend
                .finish_prompt_locked(Some(self), None, deny());
        }
    }
}

fn revoke_grant_in_center(center: &mut PermissionCenter, grant_id: Uuid) -> Result<bool, String> {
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

impl DesktopContextBackend {
    pub(super) fn new(
        data_dir: &Path,
        door_state: DoorState,
        tor_manager: Arc<TorManager>,
        inner_weak: Weak<Mutex<ServiceInner>>,
        read_only: bool,
        share_manager: Arc<ShareRuntimeManager>,
        swarm_proposals_epoch: Arc<AtomicU64>,
    ) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
            door_state: Mutex::new(Some(door_state)),
            tor_manager,
            inner_weak,
            read_only,
            share_manager,
            swarm_proposals_epoch,
            permissions: Arc::new(Mutex::new(PermissionCenter::open(data_dir))),
            ai_profile: Arc::new(Mutex::new(AiProfileStore::open(data_dir))),
            private_inbox: Arc::new(Mutex::new(PrivateInboxStore::open(data_dir))),
            taskmarket_gate: Arc::default(),
            prompt_gate: Arc::default(),
            prompts: Mutex::default(),
        }
    }

    #[cfg(feature = "pack-work-markets")]
    pub(crate) fn taskmarket_gate_arc(&self) -> Arc<AsyncMutex<()>> {
        Arc::clone(&self.taskmarket_gate)
    }

    // Keep admission and the permission write on the same side of a concurrent
    // revocation. Never hold these locks while waiting for a person's answer.
    fn with_app_permission<T>(
        &self,
        app_id: Uuid,
        action: impl FnOnce(&mut PermissionCenter) -> T,
    ) -> Result<T, String> {
        let inner = self.inner_weak.upgrade().ok_or(LOCKED)?;
        let g = inner.lock().map_err(|_| LOCKED)?;
        if g.meta.locked || g.meta.apps_paused || self.read_only() {
            return Err("App access is unavailable in this session.".into());
        }
        let state = self
            .door_state
            .lock()
            .map_err(|_| LOCKED)?
            .clone()
            .ok_or(LOCKED)?;
        let mut center = self
            .permissions
            .lock()
            .map_err(|_| "Permission store unavailable.")?;
        if center.is_grants_corrupted() {
            return Err("Permission grants are unreadable.".into());
        }
        state
            .with_current_app_request(app_id, || action(&mut center))
            .ok_or_else(|| "App access changed. Start a new request.".into())
    }

    pub(crate) fn grant_scope(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        duration: PermissionDuration,
        categories: Vec<AiProfileCategory>,
    ) -> Result<PermissionGrant, String> {
        let grant = self.with_app_permission(app_id, |center| {
            center.grant(app_id, app_name, scope, duration, categories, Utc::now())
        })??;
        self.notify(ServiceEventKind::AgentHomeUpdated {
            announcement: format!("Granted {app_name} access to {}.", scope.title()),
        });
        Ok(grant)
    }

    pub(crate) fn revoke_grant(&self, grant_id: Uuid) -> Result<bool, String> {
        if self.is_locked() {
            return Err("Unlock Cloak before revoking Context API permissions.".into());
        }
        if self.read_only() {
            return Err("Context API permissions are read-only in this session.".into());
        }
        let mut center = self
            .permissions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let revoked = revoke_grant_in_center(&mut center, grant_id)?;
        drop(center);
        if revoked {
            self.notify(ServiceEventKind::AgentHomeUpdated {
                announcement: "Revoked Context API permission grant.".into(),
            });
        }
        Ok(revoked)
    }

    pub(super) fn detach(&self) {
        self.door_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }

    fn config(&self) -> Option<CloakConfig> {
        let state = self.door_state.lock().ok()?.clone()?;
        Some(state.config())
    }

    fn unlocked_generation(&self) -> Option<u64> {
        let inner = self.inner_weak.upgrade()?;
        let g = inner.lock().ok()?;
        self.door_state.lock().ok()?.as_ref()?;
        (!g.meta.locked).then_some(g.meta.service_generation)
    }

    fn is_locked(&self) -> bool {
        self.unlocked_generation().is_none()
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn is_unavailable(&self) -> bool {
        self.read_only() || self.is_locked()
    }

    fn emit(g: &mut ServiceInner, kind: ServiceEventKind) {
        let event = ServiceEvent {
            seq: 0,
            service_generation: g.meta.service_generation,
            kind,
        };
        broadcast_event(g, event);
    }

    fn notify(&self, kind: ServiceEventKind) {
        if let Some(inner) = self.inner_weak.upgrade()
            && let Ok(mut g) = inner.lock()
            && !g.meta.locked
        {
            Self::emit(&mut g, kind);
        }
    }

    pub(super) fn active_prompt(&self) -> Option<ContextPermissionPromptDto> {
        let generation = self.unlocked_generation()?;
        self.prompts
            .lock()
            .ok()?
            .iter()
            .find(|p| p.responder.is_some() && p.generation == generation)
            .map(|p| p.prompt.clone())
    }

    pub(super) fn task_prompt_scope(
        &self,
        task: Uuid,
        app: Uuid,
        generation: u64,
    ) -> Option<ContextPermissionScope> {
        self.prompts
            .lock()
            .ok()?
            .iter()
            .find(|p| {
                p.task_id == Some(task) && p.prompt.app_id == app && p.generation == generation
            })
            .map(|p| p.prompt.scope)
    }

    fn begin_prompt(
        &self,
        id: Uuid,
        generation: u64,
    ) -> Option<oneshot::Receiver<ContextPermissionDecision>> {
        let inner = self.inner_weak.upgrade()?;
        let mut g = inner.lock().ok()?;
        if g.meta.locked || g.meta.apps_paused || g.meta.service_generation != generation {
            return None;
        }
        let mut prompts = self.prompts.lock().ok()?;
        let pending = prompts.iter_mut().find(|p| p.prompt.prompt_id == id)?;
        let state = self.door_state.lock().ok()?.clone()?;
        state.with_current_app_request(pending.prompt.app_id, || ())?;
        let (responder, rx) = oneshot::channel();
        pending.responder = Some(responder);
        let prompt = pending.prompt.clone();
        drop(prompts);
        Self::emit(
            &mut g,
            ServiceEventKind::ContextPermissionPromptChanged {
                prompt: Some(prompt),
            },
        );
        Some(rx)
    }

    fn finish_prompt(&self, id: Option<Uuid>, decision: ContextPermissionDecision) -> bool {
        let inner = self.inner_weak.upgrade();
        let mut service = inner.as_ref().and_then(|inner| inner.lock().ok());
        self.finish_prompt_locked(service.as_deref_mut(), id, decision)
    }

    fn finish_prompt_locked(
        &self,
        service: Option<&mut ServiceInner>,
        id: Option<Uuid>,
        decision: ContextPermissionDecision,
    ) -> bool {
        let mut prompts = self.prompts.lock().unwrap_or_else(|e| e.into_inner());
        if id.is_none() {
            // Lock or shutdown also withdraws requests waiting behind the visible one.
            prompts.retain(|p| p.responder.is_some());
        }
        let Some(i) = prompts
            .iter()
            .position(|p| id.is_none_or(|id| p.prompt.prompt_id == id))
        else {
            return false;
        };
        let pending = prompts.swap_remove(i);
        drop(prompts);
        let Some(responder) = pending.responder else {
            return false;
        };
        let locked = service.as_ref().is_none_or(|g| {
            g.meta.locked || g.meta.apps_paused || g.meta.service_generation != pending.generation
        });
        let sent = responder
            .send(if locked { deny() } else { decision })
            .is_ok();
        if let Some(g) = service {
            Self::emit(
                g,
                ServiceEventKind::ContextPermissionPromptChanged { prompt: None },
            );
        }
        sent && !locked
    }

    #[cfg(feature = "pack-work-markets")]
    pub(crate) fn live_private_terms(&self) -> Vec<String> {
        <Self as ContextBackend>::private_terms(self)
    }

    pub(super) fn cancel_pending_prompt(&self) {
        self.finish_prompt(None, deny());
    }

    pub(super) fn respond(
        &self,
        prompt_id: Uuid,
        allow: bool,
        duration: Option<PermissionDuration>,
    ) -> bool {
        let decision = ContextPermissionDecision {
            allowed: allow,
            duration,
            allowed_profile_categories: Vec::new(),
        };
        self.finish_prompt(Some(prompt_id), decision)
    }

    fn budget_center(&self) -> Option<MutexGuard<'_, PermissionCenter>> {
        (!self.is_unavailable()).then(|| self.permissions.lock().ok())?
    }

    fn library_path(&self) -> Option<PathBuf> {
        let path = self.data_dir.join("local-rag.sqlite3");
        check_path(&path).ok()?;
        open_regular_file_no_follow(&path, "Library index").ok()??;
        for suffix in ["-shm", "-wal", "-journal"] {
            let sidecar = self.data_dir.join(format!("local-rag.sqlite3{suffix}"));
            check_path(&sidecar).ok()?;
            open_regular_file_no_follow(&sidecar, "Library index file").ok()?;
        }
        Some(path)
    }

    fn write_folder_draft(
        &self,
        app_name: &str,
        request: &ContextDraftRequest,
        allowed_output_folder: Option<&str>,
    ) -> Result<ContextDraftResult, DoorFailure> {
        let forbidden = || {
            draft_error(
                403,
                "folder_not_approved",
                "Choose the approved output folder in your Library.",
            )
        };
        let grant = allowed_output_folder
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(forbidden)?;
        let target = request
            .folder_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(grant);
        let canonical = |raw: &str| {
            let path = Path::new(raw);
            check_path(path).ok()?;
            path.canonicalize().ok()
        };
        let approved = canonical(grant).ok_or_else(forbidden)?;
        if canonical(target).as_ref() != Some(&approved) {
            return Err(forbidden());
        }
        let root = ProjectRoot::open(approved.clone()).map_err(|_| forbidden())?;
        let mut index = LocalFolderRagIndex::open(&self.library_path().ok_or_else(forbidden)?)
            .map_err(|_| draft_error(503, "library_unavailable", "Library index unavailable."))?;
        let folder = index
            .list_folders()
            .unwrap_or_default()
            .into_iter()
            .find(|f| canonical(&f.path).as_ref() == Some(&approved))
            .ok_or_else(forbidden)?;
        let dir = root.root().map_err(|_| forbidden())?;
        let slug = safe_library_slug(&request.title);
        let stem = slug.strip_suffix(".md").unwrap_or(&slug);
        let title = request.title.trim();
        let body = format!(
            "# {title}\n\n- Drafted by: {app_name}\n- Created: {}\n\n{}\n",
            Utc::now().to_rfc3339(),
            request.content.trim()
        );
        let mut options = cap_std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let failed = |_| {
            draft_error(
                500,
                "write_failed",
                "Could not save the draft in the approved folder.",
            )
        };
        let mut name = slug.clone();
        let mut suffix = 2usize;
        loop {
            if self.is_locked() {
                return Err(DoorFailure::security_profile_blocked(LOCKED));
            }
            match dir.open_with(&name, &options) {
                Ok(mut file) => {
                    file.write_all(body.as_bytes()).map_err(failed)?;
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    name = format!("{stem}-{suffix}.md");
                    suffix += 1;
                }
                Err(e) => return Err(failed(e)),
            }
        }
        let _ = index.reindex_folder(&folder.id);
        Ok(ContextDraftResult {
            destination: "folder".into(),
            title: title.into(),
            path: Some(approved.join(name).to_string_lossy().into_owned()),
            inbox_item_id: None,
        })
    }
}

fn draft_error(status: u16, code: &'static str, message: &str) -> DoorFailure {
    DoorFailure::new(status.try_into().expect("valid HTTP status"), code, message)
}

fn check_path(path: &Path) -> io::Result<()> {
    reject_symlink_path(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        for ancestor in path.ancestors().filter(|p| p.file_name().is_some()) {
            match ancestor.symlink_metadata() {
                Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

impl ContextBackend for DesktopContextBackend {
    fn granted_scopes(&self, app: Uuid) -> Option<Vec<ContextPermissionScope>> {
        self.with_app_permission(app, |center| center.granted_scopes(app, Utc::now()))
            .ok()
            .flatten()
    }

    fn pending_scopes(&self, app: Uuid) -> Vec<ContextPermissionScope> {
        let Some(generation) = self.unlocked_generation() else {
            return Vec::new();
        };
        self.prompts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|p| p.prompt.app_id == app && p.generation == generation)
            .map(|p| p.prompt.scope)
            .collect()
    }

    fn wallet_access_epoch(&self) -> Option<(u64, u64)> {
        let inner = self.inner_weak.upgrade()?;
        let g = inner.lock().ok()?;
        self.door_state.lock().ok()?.as_ref()?;
        (!g.fixture_mode && !self.read_only() && !g.meta.apps_paused && g.is_private_unlocked())
            .then_some((g.meta.service_generation, g.presence_lock_epoch))
    }

    fn supports_assignments(&self) -> bool {
        !self.read_only() && cloak_agent_client::locate_agent_worker_binary().is_some()
    }

    fn assignment(
        &self,
        request: cloak_door::delegate_mcp::assignment::Request,
    ) -> BoxFuture<'_, Result<Value, DoorFailure>> {
        Box::pin(REQUESTING_TASK.scope(
            request.task_id,
            super::nanocode::assignment(
                self.inner_weak.clone(),
                &self.data_dir,
                self.read_only(),
                request,
            ),
        ))
    }

    fn check_permission(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
    ) -> PermissionCheckOutcome {
        self.with_app_permission(app_id, |center| {
            center.check_and_consume(app_id, app_name, scope, Utc::now())
        })
        .unwrap_or_else(|reason| PermissionCheckOutcome::HardBlocked { reason })
    }

    fn prompt_user<'a>(
        &'a self,
        app_id: Uuid,
        app_name: &'a str,
        scope: ContextPermissionScope,
        detail: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision> {
        Box::pin(async move {
            let Some(generation) = self.unlocked_generation() else {
                return deny();
            };
            if self.read_only() {
                return deny();
            }
            let prompt_id = Uuid::new_v4();
            let prompt = ContextPermissionPromptDto {
                prompt_id,
                app_id,
                app_name: app_name.to_owned(),
                scope,
                scope_title: scope.title().into(),
                detail: detail.to_owned(),
                timeout_seconds: PROMPT_TIMEOUT.as_secs(),
            };
            let task_id = REQUESTING_TASK.try_with(|id| *id).ok();
            let queued = {
                let mut prompts = self.prompts.lock().unwrap_or_else(|e| e.into_inner());
                prompts.push(PendingContextPrompt {
                    prompt,
                    task_id,
                    generation,
                    responder: None,
                });
                prompts.len() > 1
            };
            let wait = PromptWait {
                backend: self,
                prompt_id,
            };
            if queued && task_id.is_some() {
                self.notify(ServiceEventKind::AgentHomeUpdated {
                    announcement: String::new(),
                });
            }
            let _gate = self.prompt_gate.lock().await;
            // Withdraw while queued on cancellation, and dismiss before letting the next request through.
            let _wait = wait;
            let Some(rx) = self.begin_prompt(prompt_id, generation) else {
                return deny();
            };
            match tokio::time::timeout(PROMPT_TIMEOUT, rx).await {
                Ok(Ok(decision)) if self.unlocked_generation() == Some(generation) => decision,
                _ => deny(),
            }
        })
    }

    fn record_grant_and_consume(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        decision: &ContextPermissionDecision,
    ) -> Result<Vec<AiProfileCategory>, String> {
        if !decision.allowed {
            return Err("Permission declined.".into());
        }
        self.with_app_permission(app_id, |center| {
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
                let used = center.check_and_consume(app_id, app_name, scope, Utc::now());
                if !matches!(used, PermissionCheckOutcome::Allowed { grant: g } if g.id == grant.id)
                {
                    return Err("The one-time permission is no longer available.".into());
                }
            }
            Ok(grant.allowed_profile_categories)
        })?
    }

    fn record_denial(
        &self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        detail: &str,
    ) {
        if !self.read_only()
            && let Ok(mut center) = self.permissions.lock()
        {
            center.record_audit(app_id, app_name, scope, "denied", detail);
        }
    }

    fn read_profile(
        &self,
        allowed_categories: Option<&[AiProfileCategory]>,
    ) -> Vec<AiProfileEntry> {
        if self.is_unavailable() {
            return Vec::new();
        }
        let mut entries = self
            .ai_profile
            .lock()
            .map(|p| p.approved_entries(allowed_categories))
            .unwrap_or_default();
        let Some(inner) = self.inner_weak.upgrade() else {
            return Vec::new();
        };
        let Ok(g) = inner.lock() else {
            return Vec::new();
        };
        let prefs = &g.preferences;
        entries.retain(|e| {
            !prefs.imported_mac_items.contains(&e.id)
                || (prefs.chat_personalization_enabled
                    && prefs.enabled_categories.contains(&e.category)
                    && prefs.items.iter().any(|item| {
                        item.id == e.id
                            && item.enabled
                            && item.status == cloak_preferences::PreferenceStatus::Approved
                            && item.category == e.category
                            && item.text == e.text
                    }))
        });
        entries
    }

    fn read_memory(&self) -> ContextMemorySnapshot {
        let mut memory = ContextMemorySnapshot {
            user_md: String::new(),
            memory_md: String::new(),
        };
        if self.is_unavailable() {
            return memory;
        }
        let Some(config) = self.config().filter(|cfg| cfg.local_use_memory) else {
            return memory;
        };
        let read_note = |path: PathBuf, limit| {
            check_path(&path).ok()?;
            super::memory::read_memory_note(&path, limit, config.local_sync_hermes_memory).ok()
        };
        // Prefer the GPUI editor's memories/ directory. Never mix notes from two roots.
        let mut dir = self.data_dir.join("memories");
        if dir
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            dir = self.data_dir.join("memory");
        }
        memory.user_md = read_note(dir.join("USER.md"), 1_375).unwrap_or_default();
        memory.memory_md = read_note(dir.join("MEMORY.md"), 2_200).unwrap_or_default();
        memory
    }

    fn read_projects(&self) -> Vec<ProjectProfile> {
        if self.is_unavailable() {
            return Vec::new();
        }
        self.config()
            .map(|cfg| cfg.project_profiles)
            .unwrap_or_default()
    }

    fn search_library(&self, query: &str, limit: usize) -> Vec<ContextSearchHit> {
        let Some(generation) = self.unlocked_generation() else {
            return Vec::new();
        };
        if self.read_only() || query.trim().is_empty() {
            return Vec::new();
        }
        let search = || {
            let path = self.library_path()?;
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
            let source = Connection::open_with_flags(path, flags).ok()?;
            // Keep the snapshot alive while copying the WAL. Initialize its schema
            // after the copy so old search tokens are upgraded only in memory.
            let snapshot = PathBuf::from(format!(
                "file:cloak-{}?mode=memory&cache=shared",
                Uuid::new_v4()
            ));
            let _keeper = Connection::open(&snapshot).ok()?;
            source.backup(DatabaseName::Main, &snapshot, None).ok()?;
            LocalFolderRagIndex::open(&snapshot)
                .ok()?
                .hybrid_search(None, query, None, limit.clamp(1, 20))
                .ok()
        };
        let hits = search().unwrap_or_default();
        if self.unlocked_generation() != Some(generation) {
            return Vec::new();
        }
        hits.into_iter()
            .map(|hit| ContextSearchHit {
                path: hit.relative_path,
                title: hit.title.unwrap_or(hit.citation),
                snippet: hit.snippet,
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
        if self.is_unavailable() {
            return Err(draft_error(
                403,
                "permission_forbidden",
                "Drafts cannot be saved in this session.",
            ));
        }
        let destination = request.destination.as_deref().unwrap_or("inbox").trim();
        if destination.eq_ignore_ascii_case("folder")
            || request.folder_path.is_some()
            || allowed_output_folder.is_some()
        {
            return self.write_folder_draft(app_name, request, allowed_output_folder);
        }
        let mut inbox = self
            .private_inbox
            .lock()
            .map_err(|_| draft_error(503, "inbox_unavailable", "Private Inbox is unavailable."))?;
        let item = inbox
            .add_item(
                Some(request.title.trim().into()),
                request.content.trim().into(),
                PrivateInboxSource::Note,
                Some(format!("Agent draft ({app_name})")),
            )
            .map_err(|e| DoorFailure::invalid(e.to_string()))?;
        Ok(ContextDraftResult {
            destination: "inbox".into(),
            title: item.title,
            path: None,
            inbox_item_id: Some(item.id),
        })
    }

    fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid) -> Option<u64> {
        self.budget_center()?
            .active_inference_budget_remaining_micro_usd(app_id, Utc::now())
    }

    fn reserve_inference_budget(
        &self,
        app_id: Uuid,
        max_micro_usd: u64,
    ) -> Result<Option<Uuid>, String> {
        if self.is_unavailable() {
            return Ok(None);
        }
        self.permissions
            .lock()
            .map_err(|_| "Permission store unavailable.")?
            .reserve_inference_budget(app_id, max_micro_usd, Utc::now())
    }

    fn settle_inference_budget_hold(&self, hold_id: Uuid, actual_micro_usd: u64) {
        if let Some(mut center) = self.budget_center() {
            center.settle_inference_budget_hold(hold_id, actual_micro_usd, Utc::now());
        }
    }

    fn charge_ambiguous_inference_budget_hold(&self, hold_id: Uuid) {
        if let Some(mut center) = self.budget_center() {
            center.charge_ambiguous_inference_budget_hold(hold_id, Utc::now());
        }
    }

    fn release_inference_budget_hold(&self, hold_id: Uuid) {
        if let Some(mut center) = self.budget_center() {
            center.release_inference_budget_hold(hold_id);
        }
    }

    fn record_inference_spend(&self, app_id: Uuid, micro_usd: u64) {
        if let Some(mut center) = self.budget_center() {
            center.record_inference_spend(app_id, micro_usd, Utc::now());
        }
    }

    fn taskmarket_data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
        let cfg = self.config()?;
        if self.is_locked() {
            return Some((SecurityProfile::LocalOnly, None, None));
        }
        let profile = cfg.effective_security_profile();
        if cfg.offline_session_enforced {
            return Some((profile, None, None));
        }
        let mut port = self.tor_manager.socks_addr().map(|addr| addr.port());
        let mut unix = self.tor_manager.status().unix_socks_path;
        if port.is_none() && unix.is_none() {
            let tor_ok = self
                .inner_weak
                .upgrade()
                .is_some_and(|arc| arc.lock().is_ok_and(|g| g.meta.tor_available));
            if let Some(raw) = discover_managed_tor_endpoint_in(&self.data_dir, tor_ok) {
                let (p, u) = parse_tor_proxy(&raw);
                port = p;
                unix = u;
            }
        }
        Some((profile, port, unix))
    }

    fn offline_session_enforced(&self) -> bool {
        self.config().is_none_or(|cfg| cfg.offline_session_enforced)
    }

    fn taskmarket_gate(&self) -> Option<Arc<AsyncMutex<()>>> {
        Some(Arc::clone(&self.taskmarket_gate))
    }

    fn private_terms(&self) -> Vec<String> {
        self.config()
            .map(|cfg| PrivacyShieldPolicy::parse_private_terms(&cfg.effective_private_words(None)))
            .unwrap_or_default()
    }

    fn route_via_tor(&self) -> bool {
        self.config().is_some_and(|cfg| {
            cfg.security_profile().enforces_tor_and_cover() || cfg.firewall_snapshot.token_tor
        })
    }

    fn dispatch_swarm_mcp_tool(
        &self,
        name: &str,
        args: &Value,
        ctx: &DomainMcpCallContext,
    ) -> Result<Value, (u16, &'static str, String)> {
        let home = cloak_core::user_home_dir().unwrap_or_else(|| self.data_dir.clone());
        let res = cloak_model_share::mcp::dispatch_swarm_mcp_tool_with_manager(
            &self.data_dir,
            &home,
            &self.share_manager,
            name,
            args,
            ctx,
        );
        if res.is_ok()
            && name == "cloak_swarm_propose_download"
            && let Some(inner) = self.inner_weak.upgrade()
        {
            self.swarm_proposals_epoch.fetch_add(1, Ordering::Release);
            if let Ok(mut g) = inner.lock()
                && !g.meta.locked
            {
                broadcast_workspace_update(&mut g, None);
            }
        }
        res
    }

    fn dispatch_peer_mcp_tool(
        &self,
        app_id: Uuid,
        name: &str,
        args: &Value,
        ctx: &DomainMcpCallContext,
    ) -> Result<(Value, bool), (u16, &'static str, String)> {
        super::peer_bridge::dispatch_peer_mcp_tool(
            app_id,
            &self.data_dir,
            &self.inner_weak,
            name,
            args,
            ctx,
        )
    }

    fn on_science_mutation(&self, tool: &str) {
        self.notify(ServiceEventKind::ScienceUpdated {
            tool: tool.to_owned(),
        });
    }

    fn on_wallet_proposal(&self) {
        self.notify(ServiceEventKind::AgentHomeUpdated {
            announcement: "New payment proposal in Wallets.".into(),
        });
    }

    fn on_agent_home_proposal(&self) {
        self.notify(ServiceEventKind::AgentHomeUpdated {
            announcement: "New proposal in Agent Home.".into(),
        });
    }

    fn on_taskmarket_proposal(&self, _operation: &Value) {
        self.notify(ServiceEventKind::AgentHomeUpdated {
            announcement: "New Taskmarket proposal.".into(),
        });
    }
}

impl DesktopService {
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
        revoke_grant_in_center(&mut center, grant_id)
    }

    #[cfg(feature = "pack-work-markets")]
    pub(crate) fn taskmarket_gate(&self) -> Arc<AsyncMutex<()>> {
        self.door_context_backend()
            .map(|b| b.taskmarket_gate_arc())
            .unwrap_or_else(|| Arc::new(AsyncMutex::new(())))
    }
}
