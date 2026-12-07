//! macOS 0.7.0 Parity Runtime & Tauri v2 Commands for Windows: Surplus Intelligence,
//! Venice DIEM & Funds Activity, Private Inbox, Portable AI Profile, Knowledge History,
//! Secret Firewall Demo, Unified Activity, Personal Permission Center, Local Context API / MCP,
//! Floating Permission HUD, and Encrypted v2 `.cloaklibrary` backups.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use cloak_core::library_archive::{IntelligenceBundle, open_archive_bytes, save_archive, seal_intelligence_archive};
use cloak_core::{
    ActivityRangeFilter, AiProfileCategory, AiProfileData, AiProfileEntry, AiProfileStore,
    CloudActivityEvent, CloudCostEstimate, CloudCreditGlance, CloudSpendAnalytics,
    ContextPermissionScope, KnowledgeHistoryStore, KnowledgeSnapshotKind, KnowledgeSnapshotMeta,
    PermissionAuditEntry, PermissionCenter, PermissionCheckOutcome, PermissionDuration,
    PermissionGrant, PrivateInboxItem, PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore,
    ProjectProfile, SecretFirewallDemoResult, SurplusCatalogModel, SurplusPermit2Status,
    SurplusProviderCatalog, SurplusRouteProbeResult, VeniceAccountStatus, WalletKind,
    WalletSigningKey, build_cloud_spend_analytics, compute_tray_credit_glance, estimate_cloud_cost,
    format_cloud_activity_csv, format_cloud_activity_json, format_micro_usd,
    is_refused_secret_file, run_secret_firewall_demo as core_run_secret_firewall_demo,
    safe_library_slug, storage,
};
use cloak_door::{
    BoxFuture, ContextBackend, ContextDraftRequest, ContextDraftResult, ContextMemorySnapshot,
    ContextPermissionDecision, ContextPermissionPrompt, ContextSearchHit, DoorFailure,
    SurplusClient, VeniceClient, fresh_64_hex_identity,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::contract::{
    AppStateSnapshot, CloudActivityExportDto, DoorRoute, ProviderCredentialsStatusDto,
    SurplusSettingsPatchDto, UnifiedActivityEntryDto,
};
use crate::{AppError, CloakRuntime, local_memory, lock_state, note_failure, sync_tray_and_emit};

pub const EVENT_PERMISSION_PROMPT: &str = "cloak://permission-prompt";
const PERMISSION_PROMPT_TIMEOUT_SECS: u64 = 25;
const MAX_CLOUD_ACTIVITY_EVENTS: usize = 500;
const MAX_INBOX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_PROFILE_IMPORT_FILE_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug)]
struct PendingPermissionPrompt {
    prompt: ContextPermissionPrompt,
    responder: Option<oneshot::Sender<ContextPermissionDecision>>,
}

/// Owner-only persistent native cloud activity metadata (`<data_dir>/cloud-activity.json`).
struct CloudActivityStore {
    path: PathBuf,
    events: Vec<CloudActivityEvent>,
}

impl CloudActivityStore {
    fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("cloud-activity.json");
        let events = fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, events }
    }
    fn record(&mut self, event: CloudActivityEvent) {
        self.events.insert(0, event);
        self.events.truncate(MAX_CLOUD_ACTIVITY_EVENTS);
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.events) {
            let _ = storage::write_owner_only_atomically(&self.path, &bytes);
        }
    }
    fn list(&self) -> Vec<CloudActivityEvent> { self.events.clone() }
}

/// Decouples GUI permission-HUD window control from headless `#[test]` binaries
/// (prevents Windows `STATUS_ENTRYPOINT_NOT_FOUND` `0xc0000139` under `cargo test --lib`).
type PermissionHudCallback = Arc<dyn Fn(Option<&ContextPermissionPrompt>) + Send + Sync>;

pub struct Parity070State {
    data_dir: PathBuf,
    private_inbox: Mutex<PrivateInboxStore>,
    ai_profile: Mutex<AiProfileStore>,
    knowledge_history: KnowledgeHistoryStore,
    permissions: Mutex<PermissionCenter>,
    cloud_activity: Mutex<CloudActivityStore>,
    venice_status_cache: Mutex<Option<VeniceAccountStatus>>,
    surplus_catalog_cache: Mutex<Vec<SurplusCatalogModel>>,
    hud_callback: Mutex<Option<PermissionHudCallback>>,
    prompt_gate: tokio::sync::Mutex<()>,
    active_prompt: Mutex<Option<PendingPermissionPrompt>>,
}

impl Parity070State {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            private_inbox: Mutex::new(PrivateInboxStore::open(data_dir)),
            ai_profile: Mutex::new(AiProfileStore::open(data_dir)),
            knowledge_history: KnowledgeHistoryStore::open(data_dir),
            permissions: Mutex::new(PermissionCenter::open(data_dir)),
            cloud_activity: Mutex::new(CloudActivityStore::open(data_dir)),
            venice_status_cache: Mutex::new(None),
            surplus_catalog_cache: Mutex::new(Vec::new()),
            hud_callback: Mutex::new(None),
            prompt_gate: tokio::sync::Mutex::new(()),
            active_prompt: Mutex::new(None),
        }
    }

    pub fn attach_app_handle(&self, handle: AppHandle) {
        let cb: PermissionHudCallback = Arc::new(move |prompt: Option<&ContextPermissionPrompt>| {
            if let Some(prompt) = prompt {
                if let Some((win, created)) = crate::ensure_permission_window(&handle) {
                    position_permission_window(&win);
                    let _ = win.show();
                    let _ = handle.emit(EVENT_PERMISSION_PROMPT, prompt);
                    if created {
                        let (h, p) = (handle.clone(), prompt.clone());
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            let _ = h.emit(EVENT_PERMISSION_PROMPT, &p);
                        });
                    }
                }
            } else if let Some(win) = handle.get_webview_window("permission") {
                let _ = win.hide();
                crate::schedule_window_hibernation(&handle, "permission");
            }
        });
        if let Ok(mut g) = self.hud_callback.lock() { *g = Some(cb); }
    }

    pub fn record_cloud_activity(&self, event: CloudActivityEvent) {
        if let Ok(mut store) = self.cloud_activity.lock() { store.record(event); }
    }
    pub fn cached_venice_status(&self) -> Option<VeniceAccountStatus> {
        self.venice_status_cache.lock().ok().and_then(|g| g.clone())
    }
    pub fn set_venice_status(&self, status: VeniceAccountStatus) {
        if let Ok(mut g) = self.venice_status_cache.lock() { *g = Some(status); }
    }
    pub fn compute_tray_glance(&self, deposit_expires: Option<u64>) -> Option<CloudCreditGlance> {
        let venice = self.cached_venice_status();
        compute_tray_credit_glance(deposit_expires, venice.as_ref(), Utc::now().timestamp().max(0) as u64)
    }
    pub fn cached_surplus_model(&self, model_id: &str) -> Option<SurplusCatalogModel> {
        self.surplus_catalog_cache.lock().ok().and_then(|models| {
            models.iter().find(|m| m.id.eq_ignore_ascii_case(model_id)).cloned()
        })
    }
    pub fn set_surplus_catalog(&self, models: Vec<SurplusCatalogModel>) {
        if let Ok(mut g) = self.surplus_catalog_cache.lock() { *g = models; }
    }
    pub fn list_permission_audit(&self) -> Vec<PermissionAuditEntry> {
        self.permissions.lock().map(|p| p.list_audit()).unwrap_or_default()
    }

    pub fn estimate_turn_cost_internal(
        &self, route: DoorRoute, model: &str, messages: &[String],
        cfg: &cloak_core::CloakConfig, has_venice_key: bool, has_surplus_key: bool,
    ) -> CloudCostEstimate {
        let (in_p, out_p) = match route {
            DoorRoute::Surplus => self.cached_surplus_model(model).map(|m| (
                m.surplus_input_usd_per_mtok.or(m.list_input_usd_per_mtok),
                m.surplus_output_usd_per_mtok.or(m.list_output_usd_per_mtok),
            )).unwrap_or((None, None)),
            _ => (None, None),
        };
        let (funding_source, capacity_note, is_warning) = match route {
            DoorRoute::Local => ("Local PC ($0.00)".to_string(), None, false),
            DoorRoute::Near => ("NEAR AI account".to_string(), None, false),
            DoorRoute::Venice => match cfg.venice_pays {
                cloak_core::VenicePays::Key => if let Some(s) = self.cached_venice_status() {
                    let note = match (s.diem_balance, s.usd_balance) {
                        (Some(d), Some(u)) => Some(format!("Venice key: {d:.3} DIEM · ${u:.2} USD credits")),
                        (Some(d), None) => Some(format!("Venice key: {d:.3} DIEM remaining")),
                        (None, Some(u)) => Some(format!("Venice key: ${u:.2} USD credits")),
                        (None, None) => None,
                    };
                    let low = !s.access_permitted || (s.diem_balance.unwrap_or(1.0) <= 0.01 && s.usd_balance.unwrap_or(1.0) <= 0.05);
                    ("Venice API key (DIEM / USD)".to_string(), note, low)
                } else {
                    ("Venice API key".to_string(), (!has_venice_key).then(|| "No Venice key saved yet.".to_string()), !has_venice_key)
                },
                cloak_core::VenicePays::Wallet => ("Venice Base USDC wallet".to_string(), Some("Paid per turn on Base".to_string()), false),
            },
            DoorRoute::Tempo => ("Boundless Tempo USDC.e".to_string(), Some("Paid per turn from Tempo deposit".to_string()), false),
            DoorRoute::Surplus => {
                let src = if has_surplus_key { "Surplus API key / Base USDC" } else { "Surplus Base USDC (x402)" }.to_string();
                let note = Some(format!(
                    "Per-turn cap {} · {}",
                    format_micro_usd(cfg.surplus_max_turn_micro_usd),
                    if cfg.surplus_require_zdr { "ZDR required" } else { "ZDR relaxed" }
                ));
                (src, note, cfg.surplus_uncertain_payment.is_some())
            }
            DoorRoute::Zkapi => ("zkAPI one-time key deposit".to_string(), Some("Anonymous single-use key".to_string()), false),
        };
        estimate_cloud_cost(route, model, messages, in_p, out_p, funding_source, capacity_note, is_warning)
    }

    fn lock_inbox(&self) -> Result<MutexGuard<'_, PrivateInboxStore>, AppError> { lock_state(&self.private_inbox) }
    fn lock_profile(&self) -> Result<MutexGuard<'_, AiProfileStore>, AppError> { lock_state(&self.ai_profile) }
    fn lock_perms(&self) -> Result<MutexGuard<'_, PermissionCenter>, AppError> { lock_state(&self.permissions) }

    fn capture_json(&self, kind: KnowledgeSnapshotKind, label: &str, value: &impl Serialize) -> Result<KnowledgeSnapshotMeta, AppError> {
        let payload = serde_json::to_string_pretty(value).map_err(|e| AppError::Storage(e.to_string()))?;
        self.knowledge_history.capture(kind, label, &payload).map_err(|e| AppError::Storage(e.to_string()))
    }
    fn capture_profile_snapshot(&self, label: &str) -> Result<KnowledgeSnapshotMeta, AppError> {
        self.capture_json(KnowledgeSnapshotKind::Profile, label, &self.lock_profile()?.snapshot())
    }
    fn capture_inbox_snapshot(&self, label: &str) -> Result<KnowledgeSnapshotMeta, AppError> {
        let bytes = self.lock_inbox()?.serialize_state().map_err(|e| AppError::Storage(e.to_string()))?;
        self.knowledge_history.capture(KnowledgeSnapshotKind::Inbox, label, &String::from_utf8_lossy(&bytes))
            .map_err(|e| AppError::Storage(e.to_string()))
    }
    fn capture_memory_snapshot(&self, cfg: &cloak_core::CloakConfig, label: &str) -> Result<KnowledgeSnapshotMeta, AppError> {
        let (user_md, memory_md) = local_memory::read_memory_pair(&self.data_dir, cfg);
        self.capture_json(KnowledgeSnapshotKind::Memory, label, &MemorySnapshotPayload { user_md, memory_md })
    }
    fn set_permission_hud(&self, prompt: Option<&ContextPermissionPrompt>) {
        if let Some(cb) = self.hud_callback.lock().ok().and_then(|g| g.clone()) { cb(prompt); }
    }

    pub fn resolve_active_prompt(&self, prompt_id: Uuid, decision: ContextPermissionDecision) -> Result<(), AppError> {
        let (matched, has_other, responder) = {
            let mut g = lock_state(&self.active_prompt)?;
            match g.as_ref() {
                Some(pending) if pending.prompt.prompt_id == prompt_id => (true, false, g.take().and_then(|p| p.responder)),
                Some(_) => (false, true, None),
                None => (false, false, None),
            }
        };
        if matched || !has_other {
            self.set_permission_hud(None);
        }
        if let Some(tx) = responder { let _ = tx.send(decision); }
        Ok(())
    }

    pub fn deny_active_prompt(&self) {
        let responder = self.active_prompt.lock().ok()
            .and_then(|mut g| g.take())
            .and_then(|p| p.responder);
        if let Some(tx) = responder {
            let _ = tx.send(ContextPermissionDecision {
                allowed: false, duration: None, allowed_profile_categories: Vec::new(),
            });
        }
    }
}

camel_struct!(@plain struct MemorySnapshotPayload { user_md: String, memory_md: String });

fn position_permission_window(window: &WebviewWindow) {
    if let Ok(Some(monitor)) = window.current_monitor() {
        let (work, scale) = (monitor.work_area(), monitor.scale_factor().max(1.0));
        let (hud_w, margin) = ((440.0 * scale).round() as i32, (16.0 * scale).round() as i32);
        let x = (work.position.x + work.size.width as i32 - hud_w - margin).max(work.position.x);
        #[cfg(target_os = "windows")]
        let y = (work.position.y + work.size.height as i32 - (290.0 * scale).round() as i32 - margin).max(work.position.y);
        #[cfg(not(target_os = "windows"))]
        let y = work.position.y + margin;
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
}

pub struct TauriContextBackend {
    parity: Arc<Parity070State>,
    door_state: cloak_door::DoorState,
    rag_index: Arc<Mutex<cloak_core::LocalFolderRagIndex>>,
}

impl TauriContextBackend {
    pub fn new(parity: Arc<Parity070State>, door_state: cloak_door::DoorState, rag_index: Arc<Mutex<cloak_core::LocalFolderRagIndex>>) -> Self {
        Self { parity, door_state, rag_index }
    }
}

impl ContextBackend for TauriContextBackend {
    fn check_permission(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope) -> PermissionCheckOutcome {
        let Ok(mut center) = self.parity.permissions.lock() else {
            return PermissionCheckOutcome::HardBlocked { reason: "Permission store unavailable.".to_string() };
        };
        center.check_and_consume(app_id, app_name, scope, Utc::now())
    }

    fn prompt_user<'a>(
        &'a self, app_id: Uuid, app_name: &'a str, scope: ContextPermissionScope, detail: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision> {
        let (parity, app_name, detail) = (Arc::clone(&self.parity), app_name.to_string(), detail.to_string());
        Box::pin(async move {
            let _gate = parity.prompt_gate.lock().await;
            let prompt_id = Uuid::new_v4();
            let prompt = ContextPermissionPrompt {
                prompt_id, app_id, app_name, scope,
                scope_title: scope.title().to_string(), detail,
                timeout_seconds: PERMISSION_PROMPT_TIMEOUT_SECS,
            };
            let (tx, rx) = oneshot::channel();
            if let Ok(mut active) = parity.active_prompt.lock() {
                *active = Some(PendingPermissionPrompt { prompt: prompt.clone(), responder: Some(tx) });
            }
            parity.set_permission_hud(Some(&prompt));
            let outcome = tokio::time::timeout(Duration::from_secs(PERMISSION_PROMPT_TIMEOUT_SECS), rx).await;
            let mut cleared_ours = false;
            if let Ok(mut active) = parity.active_prompt.lock()
                && active.as_ref().is_some_and(|p| p.prompt.prompt_id == prompt_id)
            {
                *active = None;
                cleared_ours = true;
            }
            if cleared_ours {
                parity.set_permission_hud(None);
            }
            match outcome {
                Ok(Ok(decision)) => decision,
                _ => ContextPermissionDecision { allowed: false, duration: None, allowed_profile_categories: Vec::new() },
            }
        })
    }

    fn record_grant_and_consume(
        &self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, decision: &ContextPermissionDecision,
    ) -> Result<Vec<AiProfileCategory>, String> {
        let mut center = self.parity.permissions.lock().map_err(|_| "Permission store lock failed.".to_string())?;
        let duration = decision.duration.unwrap_or(PermissionDuration::Once);
        let grant = center.grant(app_id, app_name.to_string(), scope, duration, decision.allowed_profile_categories.clone(), Utc::now())?;
        if duration == PermissionDuration::Once {
            let _ = center.check_and_consume(app_id, app_name, scope, Utc::now());
        }
        Ok(grant.allowed_profile_categories)
    }

    fn record_denial(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, detail: &str) {
        if let Ok(mut c) = self.parity.permissions.lock() { c.record_audit(app_id, app_name, scope, "denied", detail); }
    }
    fn read_profile(&self, allowed_categories: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> {
        self.parity.ai_profile.lock().map(|p| p.approved_entries(allowed_categories)).unwrap_or_default()
    }
    fn read_memory(&self) -> ContextMemorySnapshot {
        let cfg = self.door_state.config();
        if !cfg.local_use_memory {
            return ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() };
        }
        let (user_md, memory_md) = local_memory::read_memory_pair(&self.parity.data_dir, &cfg);
        ContextMemorySnapshot { user_md, memory_md }
    }
    fn read_projects(&self) -> Vec<ProjectProfile> { self.door_state.config().project_profiles }
    fn search_library(&self, query: &str, limit: usize) -> Vec<ContextSearchHit> {
        let Ok(idx) = self.rag_index.lock() else { return Vec::new(); };
        idx.hybrid_search(None, query, None, limit.clamp(1, 20)).unwrap_or_default().into_iter()
            .map(|h| ContextSearchHit { path: h.relative_path, title: h.title.unwrap_or(h.citation), snippet: h.snippet })
            .collect()
    }

    fn write_draft(
        &self, _app_id: Uuid, app_name: &str, request: &ContextDraftRequest, allowed_output_folder: Option<&str>,
    ) -> Result<ContextDraftResult, DoorFailure> {
        let destination = request.destination.as_deref().unwrap_or("inbox").trim().to_ascii_lowercase();
        let forbidden = |msg: &str| DoorFailure::new(reqwest::StatusCode::FORBIDDEN, "folder_not_approved", msg);
        if destination == "folder" || request.folder_path.is_some() || allowed_output_folder.is_some() {
            let Some(grant_raw) = allowed_output_folder.map(str::trim).filter(|s| !s.is_empty()) else {
                return Err(forbidden("Writing drafts to a folder requires an explicit approved output folder grant."));
            };
            let target_raw = request.folder_path.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(grant_raw);
            let target_canon = fs::canonicalize(target_raw)
                .map_err(|_| forbidden("Target folder does not exist or is not approved."))?;
            let grant_canon = fs::canonicalize(grant_raw)
                .map_err(|_| forbidden("Approved output folder does not exist."))?;
            if target_canon != grant_canon {
                return Err(forbidden("This grant only allows writing drafts to its approved output folder."));
            }
            let folder_id = {
                let idx = self.rag_index.lock().map_err(|_| {
                    DoorFailure::new(reqwest::StatusCode::SERVICE_UNAVAILABLE, "library_unavailable", "Library index unavailable.")
                })?;
                idx.list_folders().unwrap_or_default().into_iter()
                    .find(|f| fs::canonicalize(&f.path).map(|c| c == target_canon).unwrap_or(false))
                    .map(|f| f.id)
            }.ok_or_else(|| forbidden("Target folder is not an approved Cloak Library folder."))?;
            let base_slug = safe_library_slug(&request.title);
            let stem = base_slug.strip_suffix(".md").unwrap_or(&base_slug);
            let (mut dest, mut suffix) = (target_canon.join(&base_slug), 2usize);
            while dest.exists() { dest = target_canon.join(format!("{stem}-{suffix}.md")); suffix += 1; }
            let md = format!("# {}\n\n- Drafted by: {app_name}\n- Created: {}\n\n{}\n",
                request.title.trim(), Utc::now().to_rfc3339(), request.content.trim());
            fs::write(&dest, md.as_bytes()).map_err(|e| DoorFailure::new(reqwest::StatusCode::INTERNAL_SERVER_ERROR, "write_failed", e.to_string()))?;
            if let Ok(mut idx) = self.rag_index.lock() { let _ = idx.reindex_folder(&folder_id); }
            return Ok(ContextDraftResult {
                destination: "folder".to_string(), title: request.title.trim().to_string(),
                path: Some(dest.to_string_lossy().to_string()), inbox_item_id: None,
            });
        }
        let mut inbox = self.parity.private_inbox.lock().map_err(|_| {
            DoorFailure::new(reqwest::StatusCode::SERVICE_UNAVAILABLE, "inbox_unavailable", "Private Inbox is unavailable.")
        })?;
        let item = inbox.add_item(
            Some(request.title.trim().to_string()), request.content.trim().to_string(),
            PrivateInboxSource::Note, Some(format!("Agent draft ({app_name})")),
        ).map_err(|e| DoorFailure::new(reqwest::StatusCode::BAD_REQUEST, "invalid_request", e.to_string()))?;
        Ok(ContextDraftResult { destination: "inbox".to_string(), title: item.title, path: None, inbox_item_id: Some(item.id) })
    }

    fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid) -> Option<u64> {
        self.parity.permissions.lock().ok().and_then(|p| p.active_inference_budget_remaining_micro_usd(app_id, Utc::now()))
    }
    fn record_inference_spend(&self, app_id: Uuid, micro_usd: u64) {
        if let Ok(mut p) = self.parity.permissions.lock() { p.record_inference_spend(app_id, micro_usd, Utc::now()); }
    }
}

// ---------------------------------------------------------------------------
// Pillar 1 Commands: Surplus Intelligence (`@AskSurplus`)
// ---------------------------------------------------------------------------

blocking_rt_cmd!(pub set_surplus_api_key(api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
    lock_state(&rt.credentials)?.set_surplus_api_key(api_key).map_err(|e| AppError::Storage(e.to_string()))?;
    rt.provider_credentials_status()
});

#[tauri::command]
pub async fn update_surplus_settings(
    patch: SurplusSettingsPatchDto, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    if let Some(Some(pct)) = patch.min_discount_pct && !(1..=99).contains(&pct) {
        return Err(AppError::InvalidInput("Minimum discount must be between 1% and 99%.".to_string()));
    }
    if patch.max_turn_micro_usd == Some(0) {
        return Err(AppError::InvalidInput("Per-turn cap must be greater than $0.00.".to_string()));
    }
    let updated = runtime.door_state.update_config(|cfg| {
        if let Some(v) = patch.privacy_level { cfg.surplus_privacy_level = v; }
        if let Some(v) = patch.require_zdr { cfg.surplus_require_zdr = v; }
        if let Some(v) = patch.trusted_only { cfg.surplus_trusted_only = v; }
        if let Some(v) = patch.route_objective { cfg.surplus_route_objective = v; }
        if let Some(v) = patch.min_discount_pct { cfg.surplus_min_discount_pct = v; }
        if let Some(v) = patch.provider_pin { cfg.surplus_provider_pin = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()); }
        if let Some(v) = patch.max_turn_micro_usd { cfg.surplus_max_turn_micro_usd = v; }
        if let Some(v) = patch.prefer_permit2_upto { cfg.surplus_prefer_permit2_upto = v; }
    });
    runtime.save_config_and_sync(&updated)?;
    let snap = runtime.snapshot();
    sync_tray_and_emit(&app, &snap);
    Ok(snap)
}

async fn make_surplus_client(runtime: &CloakRuntime, tor_required_msg: &str) -> Result<(cloak_core::CloakConfig, SurplusClient), AppError> {
    let cfg = runtime.door_state.config();
    if let Some(refusal) = cfg.security_profile().route_refusal(cloak_core::DoorRoute::Surplus) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let via_tor = cfg.firewall_snapshot.token_tor;
    if via_tor && runtime.vm_sender().is_none() {
        return Err(AppError::Runtime(tor_required_msg.to_string()));
    }
    Ok((cfg, SurplusClient::new(runtime.ensure_sender_client().await?, fresh_64_hex_identity(), via_tor)))
}

fn map_surplus_err(err: DoorFailure) -> AppError { note_failure("surplus", &err); AppError::Runtime(err.message) }

tauri_rt_cmd!(pub list_surplus_models() -> Vec<SurplusCatalogModel>, |rt| {
    let (_, client) = make_surplus_client(rt, "Start Cloak to load Surplus models over Tor.").await?;
    let api_key = lock_state(&rt.credentials)?.surplus_api_key().map(str::to_string);
    let (_, models) = client.fetch_catalog(api_key.as_deref()).await.map_err(map_surplus_err)?;
    rt.parity.set_surplus_catalog(models.clone());
    Ok(models)
});

tauri_rt_cmd!(pub list_surplus_providers() -> SurplusProviderCatalog, |rt| {
    let (_, client) = make_surplus_client(rt, "Start Cloak to load Surplus providers over Tor.").await?;
    client.fetch_providers().await.map_err(map_surplus_err)
});

tauri_rt_cmd!(pub surplus_permit2_status() -> SurplusPermit2Status, |rt| {
    let cfg = rt.door_state.config();
    crate::funds::ensure_token_wallet(&cfg, rt.vm_sender().is_some())?;
    let address = lock_state(&rt.credentials)?.wallet_address_for_kind(WalletKind::Surplus).map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("Create a Surplus wallet in Private Cloud first.".to_string()))?;
    let sender = rt.ensure_sender_client().await?;
    let status = sender.surplus_permit2_status(&address).await.map_err(map_surplus_err)?;
    if let Some(guard) = cfg.surplus_uncertain_payment {
        let nonce_settled = if let (Some(scheme), Some(nonce)) = (guard.scheme.as_deref(), guard.nonce.as_deref()) {
            sender.surplus_payment_nonce_status(&address, scheme, nonce).await.ok().map(|r| r.settled)
        } else { None };
        let updated = match guard.evaluate_with_nonce(status.usdc_balance_micro_usd, nonce_settled, Utc::now().timestamp().max(0) as u64) {
            cloak_core::SurplusPaymentGuardResolution::Settled | cloak_core::SurplusPaymentGuardResolution::ExpiredUnchanged =>
                rt.door_state.update_config(|c| c.surplus_uncertain_payment = None),
            cloak_core::SurplusPaymentGuardResolution::StillPending =>
                rt.door_state.update_config(|c| if let Some(ref mut g) = c.surplus_uncertain_payment { g.checked_unchanged = true; }),
        };
        let _ = rt.save_config_and_sync(&updated);
    }
    Ok(status)
});

tauri_rt_cmd!(pub surplus_permit2_approve(amount_micro_usd: u64) -> String, |rt| {
    let _surplus_lock = rt.surplus_gate.lock().await;
    let cfg = rt.door_state.config();
    crate::funds::ensure_token_wallet(&cfg, rt.vm_sender().is_some())?;
    cloak_core::validate_permit2_approval_cap(amount_micro_usd, cfg.surplus_uncertain_payment.is_some())
        .map_err(|err| AppError::InvalidInput(err.to_string()))?;
    let mut key = lock_state(&rt.credentials)?.wallet_private_key_for_kind(WalletKind::Surplus).map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("Create a Surplus wallet in Private Cloud first.".to_string()))?;
    let sender = match rt.ensure_sender_client().await {
        Ok(s) => s,
        Err(err) => { crate::wipe_secret_string(&mut key); return Err(err); }
    };
    let res = sender.surplus_permit2_approve(&key, amount_micro_usd).await.map_err(map_surplus_err);
    crate::wipe_secret_string(&mut key);
    res
});

tauri_rt_cmd!(pub probe_surplus_route(model: Option<String>) -> SurplusRouteProbeResult, |rt| {
    let _surplus_lock = rt.surplus_gate.lock().await;
    let (cfg, client) = make_surplus_client(rt, "Start Cloak to probe Surplus over Tor.").await?;
    if cfg.surplus_uncertain_payment.is_some() {
        return Err(AppError::InvalidInput(
            "An earlier Surplus x402 payment has an uncertain status. Check your Base USDC balance and clear the alert before probing.".to_string(),
        ));
    }
    let (api_key, wallet_pair) = {
        let g = lock_state(&rt.credentials)?;
        let w = g.wallet_address_for_kind(WalletKind::Surplus).zip(g.wallet_private_key_for_kind(WalletKind::Surplus))
            .map(|(a, k)| (a.to_string(), k.to_string()));
        (g.surplus_api_key().map(str::to_string), w)
    };
    let signing_wallet = wallet_pair.map(|(addr, hex_key)| (addr, WalletSigningKey::new(hex_key)));
    let target_model = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty())
        .or_else(|| cfg.chat_models.get(&cloak_core::DoorRoute::Surplus).cloned())
        .unwrap_or_else(|| "openai/gpt-4o-mini".to_string());
    let mut signed_guard = false;
    let res = client.probe_route(
        &target_model, cfg.surplus_require_zdr, cfg.surplus_privacy_level, cfg.surplus_route_objective,
        cfg.surplus_min_discount_pct, cfg.surplus_provider_pin.as_deref(), api_key.as_deref(),
        signing_wallet.as_ref().map(|(a, k)| (a.as_str(), k)), cfg.surplus_prefer_permit2_upto, Some(&cfg.spend_policy),
        |guard| {
            signed_guard = true;
            let updated = rt.door_state.update_config(|c| c.surplus_uncertain_payment = Some(guard));
            rt.save_config_and_sync(&updated).map_err(|e| e.to_string())
        },
    ).await;
    match res {
        Ok(probe) => {
            if signed_guard {
                let cleared = rt.door_state.update_config(|c| c.surplus_uncertain_payment = None);
                let _ = rt.save_config_and_sync(&cleared);
            }
            Ok(probe)
        }
        Err(err) => Err(map_surplus_err(err)),
    }
});

#[tauri::command]
pub async fn clear_surplus_uncertain_payment(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    let updated = runtime.door_state.update_config(|cfg| cfg.surplus_uncertain_payment = None);
    runtime.save_config_and_sync(&updated)?;
    let snap = runtime.snapshot();
    sync_tray_and_emit(&app, &snap);
    Ok(snap)
}

// ---------------------------------------------------------------------------
// Pillar 2 Commands: Venice DIEM, Cost Estimates, Funds Activity & Tray Glance
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_venice_account_status(
    refresh: Option<bool>, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceAccountStatus, AppError> {
    if !refresh.unwrap_or(true) && let Some(cached) = runtime.parity.cached_venice_status() { return Ok(cached); }
    let cfg = runtime.door_state.config();
    if let Some(refusal) = cfg.security_profile().route_refusal(cloak_core::DoorRoute::Venice) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let key = lock_state(&runtime.credentials)?.venice_api_key().map(str::to_string).ok_or_else(|| {
        AppError::InvalidInput("Save a Venice API key first to check DIEM credits and rate limits.".to_string())
    })?;
    let via_tor = cfg.firewall_snapshot.token_tor;
    if via_tor && runtime.vm_sender().is_none() { return Err(AppError::Runtime(crate::START_CLOAK_WORDS.to_string())); }
    let client = VeniceClient::new(runtime.ensure_sender_client().await?, fresh_64_hex_identity(), via_tor);
    let status = client.fetch_account_status(&key).await.map_err(|err| { note_failure("venice", &err); AppError::Runtime(err.message) })?;
    runtime.parity.set_venice_status(status.clone());
    sync_tray_and_emit(&app, &runtime.snapshot());
    Ok(status)
}

tauri_rt_cmd!(pub estimate_cloud_turn_cost(route: DoorRoute, model: String, messages: Vec<String>) -> CloudCostEstimate, |rt| {
    let cfg = rt.door_state.config();
    let (has_v, has_s) = { let g = lock_state(&rt.credentials)?; (g.has_venice_key(), g.has_surplus_key()) };
    Ok(rt.parity.estimate_turn_cost_internal(route, &model, &messages, &cfg, has_v, has_s))
});

fn merged_cloud_activity_events(runtime: &CloakRuntime) -> Vec<CloudActivityEvent> {
    let mut events = runtime.parity.cloud_activity.lock().map(|s| s.list()).unwrap_or_default();
    let app_names: HashMap<Uuid, String> = runtime.door_state.list_apps().into_iter().map(|a| (a.id, a.name)).collect();
    for receipt in &runtime.door_state.spend_snapshot().recent_receipts {
        let app_name = receipt.app_id.and_then(|id| app_names.get(&id).map(String::as_str));
        events.push(CloudActivityEvent::from_spend_receipt_with_app_name(receipt, app_name));
    }
    events
}

tauri_rt_cmd!(pub get_cloud_spend_analytics(range: Option<ActivityRangeFilter>, provider_filter: Option<String>) -> CloudSpendAnalytics, |rt| {
    Ok(build_cloud_spend_analytics(&merged_cloud_activity_events(rt), range.unwrap_or_default(), provider_filter.as_deref(), Utc::now()))
});

tauri_rt_cmd!(pub export_cloud_activity(format: String, range: Option<ActivityRangeFilter>, provider_filter: Option<String>) -> CloudActivityExportDto, |rt| {
    let analytics = build_cloud_spend_analytics(&merged_cloud_activity_events(rt), range.unwrap_or_default(), provider_filter.as_deref(), Utc::now());
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    match format.trim().to_ascii_lowercase().as_str() {
        "csv" => Ok(CloudActivityExportDto {
            filename: format!("cloak-cloud-activity-{stamp}.csv"), mime_type: "text/csv;charset=utf-8".to_string(),
            content: format_cloud_activity_csv(&analytics.recent_events),
        }),
        "json" => Ok(CloudActivityExportDto {
            filename: format!("cloak-cloud-activity-{stamp}.json"), mime_type: "application/json;charset=utf-8".to_string(),
            content: format_cloud_activity_json(&analytics).map_err(|e| AppError::Storage(e.to_string()))?,
        }),
        _ => Err(AppError::InvalidInput("Export format must be 'csv' or 'json'.".to_string())),
    }
});

tauri_rt_cmd!(pub get_tray_credit_glance() -> Option<CloudCreditGlance>, |rt| {
    Ok(rt.parity.compute_tray_glance(rt.door_state.config().deposit_expires))
});

// ---------------------------------------------------------------------------
// Pillar 3 Commands: Private Inbox, Portable AI Profile, Knowledge History,
// Secret Firewall Demo, Unified Activity, Personal Permission Center & HUD
// ---------------------------------------------------------------------------

tauri_rt_cmd!(pub list_private_inbox() -> Vec<PrivateInboxItem>, |rt| Ok(rt.parity.lock_inbox()?.list()));

tauri_rt_cmd!(pub add_private_inbox_item(title: Option<String>, content: String, source: PrivateInboxSource, source_label: Option<String>) -> PrivateInboxItem, |rt| {
    let _ = rt.parity.capture_inbox_snapshot("Before adding inbox item");
    rt.parity.lock_inbox()?.add_item(title, content, source, source_label).map_err(|e| AppError::InvalidInput(e.to_string()))
});

tauri_rt_cmd!(pub add_private_inbox_file(path: String) -> PrivateInboxItem, |rt| {
    let file_path = PathBuf::from(path.trim());
    let name = file_path.file_name().and_then(|s| s.to_str()).unwrap_or("Dropped file").to_string();
    if is_refused_secret_file(&file_path) {
        return Err(AppError::SecurityProfileBlocked(format!("Refused sensitive file '{name}': Private Inbox never ingests .env or key material.")));
    }
    let meta = fs::symlink_metadata(&file_path).map_err(|_| AppError::InvalidInput("Could not read that file.".to_string()))?;
    if !meta.file_type().is_file() { return Err(AppError::InvalidInput("Choose a plain file to drop into Private Inbox.".to_string())); }
    if meta.len() > MAX_INBOX_FILE_BYTES { return Err(AppError::InvalidInput("Private Inbox files must be 25 MB or smaller.".to_string())); }
    let bytes = fs::read(&file_path).map_err(|_| AppError::InvalidInput("Could not read file contents.".to_string()))?;
    let source = if file_path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        PrivateInboxSource::Pdf
    } else { PrivateInboxSource::File };
    let _ = rt.parity.capture_inbox_snapshot("Before file drop");
    rt.parity.lock_inbox()?.add_item(Some(name.clone()), String::from_utf8_lossy(&bytes).into_owned(), source, Some(name))
        .map_err(|e| AppError::InvalidInput(e.to_string()))
});

tauri_rt_cmd!(pub set_private_inbox_status(id: Uuid, status: PrivateInboxStatus) -> PrivateInboxItem, |rt| {
    rt.parity.lock_inbox()?.set_status(id, status).map_err(|e| AppError::NotFound(e.to_string()))
});

tauri_rt_cmd!(pub promote_inbox_item(id: Uuid, target: String, category: Option<AiProfileCategory>, folder_id: Option<String>) -> PrivateInboxItem, |rt| {
    let item = rt.parity.lock_inbox()?.get(id).cloned().ok_or_else(|| AppError::NotFound("Private Inbox item not found.".to_string()))?;
    let target_norm = target.trim().to_ascii_lowercase();
    match target_norm.as_str() {
        "ai_profile" | "profile" => {
            let _ = rt.parity.capture_profile_snapshot("Before promoting from Private Inbox");
            rt.parity.lock_profile()?.stage_candidate(
                category.unwrap_or(AiProfileCategory::WhatIveLearned), format!("{}: {}", item.title, item.content), "private_inbox",
            ).map_err(|e| AppError::InvalidInput(e.to_string()))?;
        }
        "memory" => {
            let cfg = rt.door_state.config();
            let _ = rt.parity.capture_memory_snapshot(&cfg, "Before promoting from Private Inbox");
            let (user_md, mut memory_md) = local_memory::read_memory_pair(&rt.data_dir, &cfg);
            if !memory_md.trim().is_empty() { memory_md.push_str("\n\n"); }
            memory_md.push_str(&format!("- {}: {}", item.title, item.content));
            local_memory::write_memory_pair(&rt.data_dir, &cfg, &user_md, &memory_md)?;
        }
        "library" => {
            let folders = rt.list_rag_folders_internal()?;
            let chosen = match folder_id { Some(ref fid) => folders.into_iter().find(|f| &f.id == fid), None => folders.into_iter().next() }
                .ok_or_else(|| AppError::InvalidInput("Add an approved folder in Library first before saving Inbox notes there.".to_string()))?;
            let (slug, target_dir) = (safe_library_slug(&item.title), PathBuf::from(&chosen.path));
            let mut dest = target_dir.join(&slug);
            if dest.exists() {
                let stem = slug.strip_suffix(".md").unwrap_or("inbox-note");
                dest = target_dir.join(format!("{stem}-{}.md", Utc::now().format("%Y%m%d%H%M%S")));
            }
            storage::write_owner_only_atomically(&dest, format!("# {}\n\n{}\n", item.title, item.content).as_bytes())
                .map_err(|e| AppError::Storage(e.to_string()))?;
            let _ = rt.reindex_rag_folder_internal(&chosen.id);
        }
        _ => return Err(AppError::InvalidInput("Promotion target must be 'ai_profile', 'memory', or 'library'.".to_string())),
    }
    rt.parity.lock_inbox()?.record_promotion(id, &target_norm).map_err(|e| AppError::NotFound(e.to_string()))
});

tauri_rt_cmd!(pub delete_private_inbox_item(id: Uuid) -> (), |rt| {
    let _ = rt.parity.capture_inbox_snapshot("Before deleting inbox item");
    rt.parity.lock_inbox()?.delete(id).map_err(|e| AppError::NotFound(e.to_string()))
});

tauri_rt_cmd!(pub get_ai_profile() -> AiProfileData, |rt| Ok(rt.parity.lock_profile()?.snapshot()));
tauri_rt_cmd!(pub add_ai_profile_entry(category: AiProfileCategory, text: String) -> AiProfileEntry, |rt| {
    let _ = rt.parity.capture_profile_snapshot("Before adding profile item");
    rt.parity.lock_profile()?.add_manual_entry(category, text).map_err(|e| AppError::InvalidInput(e.to_string()))
});
tauri_rt_cmd!(pub approve_ai_profile_entry(id: Uuid) -> AiProfileEntry, |rt| {
    let _ = rt.parity.capture_profile_snapshot("Before approving profile candidate");
    rt.parity.lock_profile()?.approve_entry(id).map_err(|e| AppError::NotFound(e.to_string()))
});
tauri_rt_cmd!(pub update_ai_profile_entry(id: Uuid, category: AiProfileCategory, text: String) -> AiProfileEntry, |rt| {
    let _ = rt.parity.capture_profile_snapshot("Before editing profile item");
    rt.parity.lock_profile()?.update_entry(id, category, text).map_err(|e| AppError::InvalidInput(e.to_string()))
});
tauri_rt_cmd!(pub delete_ai_profile_entry(id: Uuid) -> (), |rt| {
    let _ = rt.parity.capture_profile_snapshot("Before deleting profile item");
    rt.parity.lock_profile()?.delete_entry(id).map_err(|e| AppError::NotFound(e.to_string()))
});
tauri_rt_cmd!(pub toggle_ai_profile_category(category: AiProfileCategory, enabled: bool) -> AiProfileData, |rt| {
    rt.parity.lock_profile()?.set_category_enabled(category, enabled).map_err(|e| AppError::Storage(e.to_string()))
});

tauri_rt_cmd!(pub import_ai_profile_file(path: String) -> Vec<AiProfileEntry>, |rt| {
    let file_path = PathBuf::from(path.trim());
    let meta = fs::symlink_metadata(&file_path).map_err(|_| AppError::InvalidInput("Could not read that import file.".to_string()))?;
    if !meta.file_type().is_file() { return Err(AppError::InvalidInput("Choose a ChatGPT/Claude JSON or Markdown file to import.".to_string())); }
    if meta.len() > MAX_PROFILE_IMPORT_FILE_BYTES { return Err(AppError::InvalidInput("Profile import files cannot exceed 250 MB.".to_string())); }
    let bytes = fs::read(&file_path).map_err(|_| AppError::InvalidInput("Could not read import bytes.".to_string()))?;
    let label = file_path.file_name().and_then(|s| s.to_str()).unwrap_or("external-export").to_string();
    let _ = rt.parity.capture_profile_snapshot(&format!("Before importing {label}"));
    rt.parity.lock_profile()?.import_external_bytes(&bytes, &label).map_err(|e| AppError::InvalidInput(e.to_string()))
});

tauri_rt_cmd!(pub export_ai_profile(format: String) -> CloudActivityExportDto, |rt| {
    let guard = rt.parity.lock_profile()?;
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    match format.trim().to_ascii_lowercase().as_str() {
        "markdown" | "md" => Ok(CloudActivityExportDto {
            filename: format!("cloak-ai-profile-{stamp}.md"), mime_type: "text/markdown;charset=utf-8".to_string(),
            content: guard.export_markdown(),
        }),
        "json" => Ok(CloudActivityExportDto {
            filename: format!("cloak-ai-profile-{stamp}.json"), mime_type: "application/json;charset=utf-8".to_string(),
            content: guard.export_json().map_err(|e| AppError::Storage(e.to_string()))?,
        }),
        _ => Err(AppError::InvalidInput("Export format must be 'markdown' or 'json'.".to_string())),
    }
});

tauri_rt_cmd!(pub list_knowledge_snapshots() -> Vec<KnowledgeSnapshotMeta>, |rt| Ok(rt.parity.knowledge_history.list()));

tauri_rt_cmd!(pub capture_knowledge_snapshot(kind: KnowledgeSnapshotKind, label: Option<String>) -> KnowledgeSnapshotMeta, |rt| {
    let label_text = label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Manual snapshot".to_string());
    match kind {
        KnowledgeSnapshotKind::Profile => rt.parity.capture_profile_snapshot(&label_text),
        KnowledgeSnapshotKind::Inbox => rt.parity.capture_inbox_snapshot(&label_text),
        KnowledgeSnapshotKind::Memory => rt.parity.capture_memory_snapshot(&rt.door_state.config(), &label_text),
        KnowledgeSnapshotKind::Projects => rt.parity.capture_json(KnowledgeSnapshotKind::Projects, &label_text, &rt.door_state.config().project_profiles),
        KnowledgeSnapshotKind::Combined => {
            let cfg = rt.door_state.config();
            let (user_md, memory_md) = local_memory::read_memory_pair(&rt.data_dir, &cfg);
            let profile = rt.parity.lock_profile()?.snapshot();
            rt.parity.capture_json(KnowledgeSnapshotKind::Combined, &label_text, &serde_json::json!({
                "profile": profile, "userMd": user_md, "memoryMd": memory_md, "projects": cfg.project_profiles,
            }))
        }
    }
});

tauri_rt_cmd!(pub rollback_knowledge_snapshot(snapshot_id: Uuid) -> KnowledgeSnapshotMeta, |rt| {
    let snap = rt.parity.knowledge_history.get(snapshot_id).map_err(|e| AppError::NotFound(e.to_string()))?;
    let stor = |e: serde_json::Error| AppError::Storage(e.to_string());
    match snap.meta.kind {
        KnowledgeSnapshotKind::Profile => {
            let _ = rt.parity.capture_profile_snapshot("Auto-backup before rollback");
            rt.parity.lock_profile()?.restore_state(snap.payload_utf8.as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        KnowledgeSnapshotKind::Inbox => {
            let _ = rt.parity.capture_inbox_snapshot("Auto-backup before rollback");
            rt.parity.lock_inbox()?.restore_state(snap.payload_utf8.as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        KnowledgeSnapshotKind::Memory => {
            let cfg = rt.door_state.config();
            let _ = rt.parity.capture_memory_snapshot(&cfg, "Auto-backup before rollback");
            let parsed: MemorySnapshotPayload = serde_json::from_str(&snap.payload_utf8).map_err(stor)?;
            local_memory::write_memory_pair(&rt.data_dir, &cfg, &parsed.user_md, &parsed.memory_md)?;
        }
        KnowledgeSnapshotKind::Projects => {
            let restored: Vec<ProjectProfile> = serde_json::from_str(&snap.payload_utf8).map_err(stor)?;
            let updated = rt.door_state.update_config(|cfg| cfg.project_profiles = restored);
            rt.save_config_and_sync(&updated)?;
        }
        KnowledgeSnapshotKind::Combined => {
            let parsed: serde_json::Value = serde_json::from_str(&snap.payload_utf8).map_err(stor)?;
            if let Some(profile_val) = parsed.get("profile") {
                let _ = rt.parity.capture_profile_snapshot("Auto-backup before combined rollback");
                let bytes = serde_json::to_vec(profile_val).map_err(stor)?;
                rt.parity.lock_profile()?.restore_state(&bytes).map_err(|e| AppError::Storage(e.to_string()))?;
            }
            if let (Some(u), Some(m)) = (parsed.get("userMd").and_then(|v| v.as_str()), parsed.get("memoryMd").and_then(|v| v.as_str())) {
                let cfg = rt.door_state.config();
                let _ = rt.parity.capture_memory_snapshot(&cfg, "Auto-backup before combined rollback");
                local_memory::write_memory_pair(&rt.data_dir, &cfg, u, m)?;
            }
        }
    }
    Ok(snap.meta)
});

tauri_async_cmd!(pub run_secret_firewall_demo() -> Result<SecretFirewallDemoResult, AppError> => Ok(core_run_secret_firewall_demo()));

tauri_rt_cmd!(pub list_unified_activity(source_filter: Option<String>) -> Vec<UnifiedActivityEntryDto>, |rt| {
    let filter = source_filter.as_deref().map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all")).map(str::to_ascii_lowercase);
    let mut out = Vec::new();
    if filter.as_deref().is_none_or(|f| f == "door") {
        for e in rt.merged_recent_activity() {
            out.push(UnifiedActivityEntryDto {
                id: format!("door-{}", e.id), timestamp: e.timestamp, source: "door".to_string(),
                actor: e.app_name, status: e.status, title: e.summary, detail: e.redacted_wire_preview,
                cost_text: (e.cost_micro_usd > 0).then(|| format_micro_usd(e.cost_micro_usd)),
            });
        }
    }
    if filter.as_deref().is_none_or(|f| f == "permission") {
        for a in rt.parity.list_permission_audit() {
            out.push(UnifiedActivityEntryDto {
                id: format!("perm-{}", a.id), timestamp: a.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true),
                source: "permission".to_string(), actor: a.app_name, status: a.decision,
                title: a.scope.title().to_string(), detail: a.detail, cost_text: None,
            });
        }
    }
    if filter.as_deref().is_none_or(|f| f == "spend") {
        for ev in merged_cloud_activity_events(rt) {
            let cost_text = if let Some(d) = ev.diem_credits_micro_usd && d > 0 {
                Some(format!("{} DIEM", format_micro_usd(d)))
            } else if let Some(g) = ev.eth_spent_gwei && g > 0 {
                Some(format!("{:.6} ETH", g as f64 / 1_000_000_000.0))
            } else { ev.compute_value_micro_usd.map(format_micro_usd) };
            out.push(UnifiedActivityEntryDto {
                id: format!("spend-{}", ev.id), timestamp: ev.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true),
                source: "spend".to_string(), actor: ev.app_name, status: format!("{:?}", ev.status).to_ascii_lowercase(),
                title: format!("{} · {}", ev.provider, ev.model),
                detail: ev.note.unwrap_or_else(|| format!("{} ({})", ev.rail_label, ev.source)), cost_text,
            });
        }
    }
    out.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    out.truncate(120);
    Ok(out)
});

tauri_rt_cmd!(pub list_permission_grants() -> Vec<PermissionGrant>, |rt| Ok(rt.parity.lock_perms()?.list_active_grants(Utc::now())));
tauri_rt_cmd!(pub list_permission_audit() -> Vec<PermissionAuditEntry>, |rt| Ok(rt.parity.list_permission_audit()));
tauri_rt_cmd!(pub grant_context_permission(
    app_id: Uuid, scope: ContextPermissionScope, duration: PermissionDuration,
    allowed_profile_categories: Option<Vec<AiProfileCategory>>, allowed_output_folder: Option<String>,
    inference_budget_micro_usd: Option<u64>,
) -> PermissionGrant, |rt| {
    let app_name = rt.door_state.list_apps().into_iter().find(|a| a.id == app_id)
        .map(|a| a.name).unwrap_or_else(|| "Connected App".to_string());
    rt.parity.lock_perms()?.grant_with_options(
        app_id, app_name, scope, duration, allowed_profile_categories.unwrap_or_default(),
        allowed_output_folder, inference_budget_micro_usd, Utc::now(),
    ).map_err(AppError::SecurityProfileBlocked)
});
tauri_rt_cmd!(pub revoke_context_permission(grant_id: Uuid) -> bool, |rt| Ok(rt.parity.lock_perms()?.revoke(grant_id)));
tauri_rt_cmd!(pub get_active_permission_prompt() -> Option<ContextPermissionPrompt>, |rt| {
    Ok(lock_state(&rt.parity.active_prompt)?.as_ref().map(|p| p.prompt.clone()))
});
tauri_rt_cmd!(pub respond_permission_prompt(prompt_id: Uuid, decision: ContextPermissionDecision) -> (), |rt| {
    rt.parity.resolve_active_prompt(prompt_id, decision)
});
tauri_rt_cmd!(pub preview_permission_hud() -> ContextPermissionPrompt, |rt| {
    let Ok(_gate) = rt.parity.prompt_gate.try_lock() else {
        return Err(AppError::InvalidInput("A permission request is already active.".to_string()));
    };
    let prompt = ContextPermissionPrompt {
        prompt_id: Uuid::new_v4(), app_id: Uuid::new_v4(), app_name: "Claude Code".to_string(),
        scope: ContextPermissionScope::ReadAiProfile, scope_title: ContextPermissionScope::ReadAiProfile.title().to_string(),
        detail: "Preview: requesting approved Portable AI Profile categories via MCP".to_string(),
        timeout_seconds: PERMISSION_PROMPT_TIMEOUT_SECS,
    };
    {
        let mut g = lock_state(&rt.parity.active_prompt)?;
        if g.as_ref().is_some_and(|p| p.responder.is_some()) {
            return Err(AppError::InvalidInput("A permission request is already active.".to_string()));
        }
        *g = Some(PendingPermissionPrompt { prompt: prompt.clone(), responder: None });
    }
    rt.parity.set_permission_hud(Some(&prompt));
    Ok(prompt)
});

// ---------------------------------------------------------------------------
// Encrypted v2 `.cloaklibrary` Intelligence Backup & Restore
// ---------------------------------------------------------------------------

camel_struct!(@default pub struct IntelligenceBackupExportResultDto {
    pub saved: bool, pub path: Option<String>, pub profile_items: usize,
    pub projects: usize, pub recipes: usize, pub inbox_items: usize,
});

camel_struct!(@default pub struct IntelligenceBackupRestoreResultDto {
    pub restored: bool, pub archive_version: u8, pub profile_items_restored: usize,
    pub memory_restored: bool, pub projects_restored: usize, pub recipes_restored: usize,
    pub inbox_items_restored: usize,
});

pub fn export_intelligence_backup_to_path(
    runtime: &CloakRuntime, dest: &Path, password: &str, include_inbox: bool,
) -> Result<IntelligenceBackupExportResultDto, AppError> {
    let cfg = runtime.door_state.config();
    let profile = runtime.parity.lock_profile()?.snapshot();
    let (user_memory, notes_memory) = local_memory::read_memory_pair(&runtime.data_dir, &cfg);
    let recipes: Vec<serde_json::Value> = crate::recipes::list_all(&runtime.data_dir)
        .unwrap_or_default().iter().filter_map(|r| serde_json::to_value(r).ok()).collect();
    let inbox_items = if include_inbox { Some(runtime.parity.lock_inbox()?.list()) } else { None };
    let (inbox_count, profile_count) = (inbox_items.as_ref().map_or(0, Vec::len), profile.entries.len());
    let bundle = IntelligenceBundle {
        profile, user_memory, notes_memory, projects: cfg.project_profiles.clone(),
        recipes, inbox_items, exported_at: Utc::now(),
    };
    let bytes = seal_intelligence_archive(&bundle, None, password).map_err(AppError::InvalidInput)?;
    save_archive(dest, &bytes).map_err(AppError::InvalidInput)?;
    Ok(IntelligenceBackupExportResultDto {
        saved: true, path: Some(dest.to_string_lossy().to_string()), profile_items: profile_count,
        projects: bundle.projects.len(), recipes: bundle.recipes.len(), inbox_items: inbox_count,
    })
}

fn extend_unique_by_id<T>(target: &mut Vec<T>, incoming: impl IntoIterator<Item = T>, id_of: fn(&T) -> Uuid) -> usize {
    let existing: std::collections::HashSet<Uuid> = target.iter().map(id_of).collect();
    let mut added = 0;
    for item in incoming { if !existing.contains(&id_of(&item)) { target.push(item); added += 1; } }
    added
}

pub fn restore_intelligence_backup_from_path(
    runtime: &CloakRuntime, src: &Path, password: &str, merge_profile: bool,
) -> Result<IntelligenceBackupRestoreResultDto, AppError> {
    let bytes = fs::read(src).map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let opened = open_archive_bytes(&bytes, password).map_err(AppError::InvalidInput)?;
    let Some(bundle) = opened.intelligence else {
        return Err(AppError::InvalidInput("This is a v1 folder-only archive. Use Restore collection to unpack it.".into()));
    };
    let _ = runtime.parity.capture_profile_snapshot("Auto-backup before v2 intelligence restore");
    let profile_items_restored = {
        let mut g = runtime.parity.lock_profile()?;
        let (state_to_save, count) = if merge_profile {
            let mut merged = g.snapshot();
            let added = extend_unique_by_id(&mut merged.entries, bundle.profile.entries, |e| e.id);
            merged.enabled_categories.extend(bundle.profile.enabled_categories);
            (merged, added)
        } else { let count = bundle.profile.entries.len(); (bundle.profile, count) };
        let encoded = serde_json::to_vec(&state_to_save).map_err(|e| AppError::Storage(e.to_string()))?;
        g.restore_state(&encoded).map_err(|e| AppError::Storage(e.to_string()))?;
        count
    };
    let memory_restored = !bundle.user_memory.trim().is_empty() || !bundle.notes_memory.trim().is_empty();
    if memory_restored {
        let cfg = runtime.door_state.config();
        let _ = runtime.parity.capture_memory_snapshot(&cfg, "Auto-backup before v2 intelligence restore");
        local_memory::write_memory_pair(&runtime.data_dir, &cfg, &bundle.user_memory, &bundle.notes_memory)?;
    }
    let mut projects_restored = 0;
    if !bundle.projects.is_empty() {
        let updated = runtime.door_state.update_config(|cfg| {
            projects_restored = extend_unique_by_id(&mut cfg.project_profiles, bundle.projects.clone(), |p| p.id);
        });
        runtime.save_config_and_sync(&updated)?;
    }
    let recipes_restored = bundle.recipes.iter().filter(|raw| {
        serde_json::from_value::<crate::recipes::Recipe>((*raw).clone()).ok()
            .is_some_and(|r| crate::recipes::merge_if_absent(&runtime.data_dir, r).unwrap_or(false))
    }).count();
    let mut inbox_items_restored = 0;
    if let Some(incoming_inbox) = bundle.inbox_items {
        let _ = runtime.parity.capture_inbox_snapshot("Auto-backup before v2 intelligence restore");
        let mut g = runtime.parity.lock_inbox()?;
        let mut merged = g.list();
        inbox_items_restored = extend_unique_by_id(&mut merged, incoming_inbox, |i| i.id);
        let encoded = serde_json::to_vec(&merged).map_err(|e| AppError::Storage(e.to_string()))?;
        g.restore_state(&encoded).map_err(|e| AppError::Storage(e.to_string()))?;
    }
    Ok(IntelligenceBackupRestoreResultDto {
        restored: true, archive_version: opened.version, profile_items_restored,
        memory_restored, projects_restored, recipes_restored, inbox_items_restored,
    })
}

#[tauri::command]
pub async fn export_intelligence_backup_v2(
    app: AppHandle, password: String, include_inbox: bool, runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<IntelligenceBackupExportResultDto, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || {
        let Some(dest) = app.dialog().file().set_title("Export encrypted intelligence backup (v2)")
            .set_file_name("Cloak-Intelligence.cloaklibrary").add_filter("Cloak Intelligence Archive", &["cloaklibrary"])
            .blocking_save_file() else { return Ok(IntelligenceBackupExportResultDto::default()); };
        let path = dest.into_path().map_err(|e| AppError::InvalidInput(e.to_string()))?;
        export_intelligence_backup_to_path(&rt, &path, &password, include_inbox)
    }).await.map_err(|_| AppError::InvalidInput("Background export interrupted.".into()))?
}

#[tauri::command]
pub async fn restore_intelligence_backup_v2(
    app: AppHandle, password: String, merge_profile: bool, runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<IntelligenceBackupRestoreResultDto, AppError> {
    let (rt, app_for_emit) = (Arc::clone(&runtime), app.clone());
    let res = tokio::task::spawn_blocking(move || {
        let Some(src) = app.dialog().file().set_title("Restore encrypted intelligence backup (.cloaklibrary)")
            .add_filter("Cloak Intelligence Archive", &["cloaklibrary"]).blocking_pick_file()
        else { return Ok(IntelligenceBackupRestoreResultDto::default()); };
        let path = src.into_path().map_err(|e| AppError::InvalidInput(e.to_string()))?;
        restore_intelligence_backup_from_path(&rt, &path, &password, merge_profile)
    }).await.map_err(|_| AppError::InvalidInput("Background restore interrupted.".into()))??;
    if res.restored { sync_tray_and_emit(&app_for_emit, &runtime.snapshot()); }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{CloakConfig, SurplusPaymentGuard};

    #[test]
    fn parity_state_persists_inbox_profile_history_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let state = Parity070State::open(dir.path());
        assert!(is_refused_secret_file(Path::new(".env.local")));
        assert!(is_refused_secret_file(Path::new("wallet.cloakvault")));
        assert!(!is_refused_secret_file(Path::new("notes.md")));

        let before = state.capture_profile_snapshot("Initial empty profile").unwrap();
        state.ai_profile.lock().unwrap().add_manual_entry(AiProfileCategory::HowIWork, "Prefer strict Rust clippy cleanliness.".into()).unwrap();
        assert_eq!(state.ai_profile.lock().unwrap().snapshot().entries.len(), 1);
        let snap = state.knowledge_history.get(before.id).unwrap();
        state.ai_profile.lock().unwrap().restore_state(snap.payload_utf8.as_bytes()).unwrap();
        assert!(state.ai_profile.lock().unwrap().snapshot().entries.is_empty());

        let app_id = Uuid::new_v4();
        let mut center = state.permissions.lock().unwrap();
        assert!(matches!(center.check_and_consume(app_id, "Codex", ContextPermissionScope::ReadFinancialInfo, Utc::now()), PermissionCheckOutcome::HardBlocked { .. }));
        assert!(center.grant(app_id, "Codex", ContextPermissionScope::ExternalPublication, PermissionDuration::OneHour, Vec::new(), Utc::now()).is_err());
    }

    #[test]
    fn cost_estimate_flags_uncertain_surplus_payment_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let state = Parity070State::open(dir.path());
        let cfg = CloakConfig {
            surplus_uncertain_payment: Some(SurplusPaymentGuard {
                address: Some("0x1111111111111111111111111111111111111111".to_string()),
                before_usdc_micro_usd: Some(1_000_000), amount_micro_usd: 42_000,
                expires_at_unix: Utc::now().timestamp().max(0) as u64 + 300, checked_unchanged: false,
                scheme: Some("exact".to_string()), nonce: Some(format!("0x{}", "ab".repeat(32))),
            }),
            ..CloakConfig::default()
        };
        let est = state.estimate_turn_cost_internal(DoorRoute::Surplus, "openai/gpt-4o-mini", &["Hello Surplus".to_string()], &cfg, false, false);
        assert!(est.is_capacity_warning && est.approx_input_tokens >= 5);
    }

    #[tokio::test]
    async fn live_context_write_drafts_budget_and_v2_intelligence_backup_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home_dir, docs_dir) = (dir.path().join("cloak-data"), dir.path().join("home"), dir.path().join("docs"));
        fs::create_dir_all(&home_dir).unwrap();
        fs::create_dir_all(&docs_dir).unwrap();
        fs::write(docs_dir.join("notes.md"), "# Notes\nLocal-first.\n").unwrap();

        let runtime = CloakRuntime::open_in_dir(data_dir, home_dir.clone());
        assert!(!runtime.add_rag_folder_internal(docs_dir.to_str().unwrap()).unwrap().id.is_empty());
        let created = runtime.door_state.create_app("Claude Code");
        let (app_id, api_key) = (created.app.id, created.one_time_api_key);

        {
            let mut perms = runtime.parity.permissions.lock().unwrap();
            perms.grant_with_options(app_id, "Claude Code", ContextPermissionScope::WriteDrafts, PermissionDuration::OneHour, Vec::new(), None, Some(50_000), Utc::now()).unwrap();
            assert_eq!(perms.active_inference_budget_remaining_micro_usd(app_id, Utc::now()), Some(50_000));
            perms.record_inference_spend(app_id, 50_000, Utc::now());
            assert_eq!(perms.active_inference_budget_remaining_micro_usd(app_id, Utc::now()), Some(0));
        }

        let server = cloak_door::DoorServer::bind(runtime.door_state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Exhausted inference budget on the grant must fail closed (403) before renewal.
        let exhausted_resp = client.post(format!("{}/v1/context/drafts", server.base_url()))
            .header("Authorization", format!("Bearer {api_key}"))
            .json(&serde_json::json!({ "title": "Exhausted", "content": "Blocked once budget hits zero.", "destination": "inbox" }))
            .send().await.unwrap();
        assert_eq!(exhausted_resp.status(), 403);

        // Renew active WriteDrafts grant (still with no approved output folder) so inbox drafts succeed.
        {
            let mut perms = runtime.parity.permissions.lock().unwrap();
            perms.grant_with_options(app_id, "Claude Code", ContextPermissionScope::WriteDrafts, PermissionDuration::OneHour, Vec::new(), None, Some(50_000), Utc::now()).unwrap();
        }

        let draft_resp = client.post(format!("{}/v1/context/drafts", server.base_url()))
            .header("Authorization", format!("Bearer {api_key}"))
            .json(&serde_json::json!({ "title": "Weekly Update", "content": "Shipped v2 intelligence archives and CLI commands.", "destination": "inbox" }))
            .send().await.unwrap();
        assert_eq!(draft_resp.status(), 200);
        let draft_json: serde_json::Value = draft_resp.json().await.unwrap();
        assert_eq!(draft_json["destination"], "inbox");
        assert!(draft_json["inboxItemId"].is_string());

        // Folder write MUST be rejected when `allowed_output_folder` is `None`.
        let denied_mcp = client.post(format!("{}/v1/context/mcp", server.base_url()))
            .header("Authorization", format!("Bearer {api_key}"))
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": { "name": "cloak_write_draft", "arguments": {
                    "title": "Notes", "content": "Must be denied without folder grant.",
                    "destination": "folder", "folderPath": docs_dir.to_string_lossy()
                } }
            })).send().await.unwrap();
        let denied_json: serde_json::Value = denied_mcp.json().await.unwrap();
        assert!(denied_json["error"].is_object() || denied_json["result"]["isError"] == true, "expected folder write rejection: {denied_json}");

        // Grant explicit approved output folder and verify collision-safe write succeeds.
        {
            let mut perms = runtime.parity.permissions.lock().unwrap();
            perms.grant_with_options(
                app_id, "Claude Code", ContextPermissionScope::WriteDrafts, PermissionDuration::OneHour,
                Vec::new(), Some(docs_dir.to_string_lossy().to_string()), Some(50_000), Utc::now(),
            ).unwrap();
        }
        let mcp_resp = client.post(format!("{}/v1/context/mcp", server.base_url()))
            .header("Authorization", format!("Bearer {api_key}"))
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": { "name": "cloak_write_draft", "arguments": {
                    "title": "Notes", "content": "Collision-safe second markdown draft.",
                    "destination": "folder", "folderPath": docs_dir.to_string_lossy()
                } }
            })).send().await.unwrap();
        assert_eq!(mcp_resp.status(), 200);
        let mcp_json: serde_json::Value = mcp_resp.json().await.unwrap();
        let written_path = mcp_json["result"]["structuredContent"]["path"].as_str().unwrap();
        assert!(written_path.ends_with("notes-2.md"), "{written_path}");
        assert!(Path::new(written_path).is_file());

        // `read_memory` MUST return empty when `local_use_memory` is disabled.
        let mem_dir = local_memory::memories_dir(&runtime.data_dir);
        fs::create_dir_all(&mem_dir).unwrap();
        fs::write(mem_dir.join("USER.md"), "Secret user profile").unwrap();
        fs::write(mem_dir.join("MEMORY.md"), "Secret notes").unwrap();
        runtime.door_state.update_config(|c| c.local_use_memory = false);
        let backend = TauriContextBackend::new(Arc::clone(&runtime.parity), runtime.door_state.clone(), Arc::clone(&runtime.rag_index));
        let disabled_mem = backend.read_memory();
        assert!(disabled_mem.user_md.is_empty() && disabled_mem.memory_md.is_empty());
        runtime.door_state.update_config(|c| c.local_use_memory = true);
        let enabled_mem = backend.read_memory();
        assert!(enabled_mem.user_md.contains("Secret user profile"));

        server.shutdown().await;

        runtime.parity.ai_profile.lock().unwrap().add_manual_entry(AiProfileCategory::HowIWork, "Always verify wire compatibility.".into()).unwrap();
        let archive_path = dir.path().join("homebase-v2.cloaklibrary");
        let exported = export_intelligence_backup_to_path(&runtime, &archive_path, "correct-horse-battery-staple", true).unwrap();
        assert!(exported.saved && exported.profile_items == 1 && exported.inbox_items == 1);

        let restored_rt = CloakRuntime::open_in_dir(dir.path().join("restored-data"), home_dir);
        let restored = restore_intelligence_backup_from_path(&restored_rt, &archive_path, "correct-horse-battery-staple", false).unwrap();
        assert!(restored.restored && restored.archive_version == 2 && restored.profile_items_restored == 1 && restored.inbox_items_restored == 1);
    }

    #[test]
    fn permission_hud_stale_prompt_id_does_not_hide_live_prompt_and_close_denies() {
        let dir = tempfile::tempdir().unwrap();
        let state = Parity070State::open(dir.path());
        let hide_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hides = Arc::clone(&hide_count);
        *state.hud_callback.lock().unwrap() = Some(Arc::new(move |p| {
            if p.is_none() { hides.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
        }));

        let live_id = Uuid::new_v4();
        let stale_id = Uuid::new_v4();
        let (tx, mut rx) = oneshot::channel();
        *state.active_prompt.lock().unwrap() = Some(PendingPermissionPrompt {
            prompt: ContextPermissionPrompt {
                prompt_id: live_id, app_id: Uuid::new_v4(), app_name: "Claude Code".into(),
                scope: ContextPermissionScope::ReadAiProfile, scope_title: "Read".into(),
                detail: "Test".into(), timeout_seconds: 25,
            },
            responder: Some(tx),
        });

        // Stale prompt_id must neither consume the active prompt nor hide the HUD.
        state.resolve_active_prompt(stale_id, ContextPermissionDecision { allowed: false, duration: None, allowed_profile_categories: Vec::new() }).unwrap();
        assert_eq!(hide_count.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(rx.try_recv().is_err());

        // Closing the permission window resolves active prompt fail-closed as Deny.
        state.deny_active_prompt();
        let decision = rx.try_recv().expect("deny decision delivered");
        assert!(!decision.allowed);
    }
}
