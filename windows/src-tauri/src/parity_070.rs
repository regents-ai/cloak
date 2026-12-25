//! macOS 0.7.0 Parity Runtime & Tauri v2 Commands for Windows: Surplus Intelligence,
//! Venice DIEM & Funds Activity, Private Inbox, Portable AI Profile, Knowledge History,
//! Secret Firewall Demo, Unified Activity, Personal Permission Center, Local Context API / MCP,
//! Floating Permission HUD, and Encrypted v2 `.cloaklibrary` backups.

use std::{collections::{HashMap, HashSet}, fs, path::{Path, PathBuf}, sync::{Arc, Mutex, MutexGuard}, time::Duration};
use chrono::{SecondsFormat, Utc};
use cloak_core::library_archive::{IntelligenceBundle, open_archive_bytes, save_archive, seal_intelligence_archive};
use cloak_core::{
    AiProfileCategory, AiProfileData, AiProfileEntry, AiProfileStore, CloudActivityEvent,
    CloudCostEstimate, CloudCreditGlance, ContextPermissionScope, KnowledgeHistoryStore,
    KnowledgeSnapshotKind, KnowledgeSnapshotMeta, PaymentNetworkId, PermissionAuditEntry, PermissionCenter,
    PermissionCheckOutcome, PermissionDuration, PermissionGrant, PrivateInboxItem,
    PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore, ProjectProfile,
    SecretFirewallDemoResult, SurplusCatalogModel, SurplusPermit2Status, SurplusProviderCatalog,
    SurplusRouteProbeResult, WalletKind, WalletSigningKey, compute_tray_credit_glance,
    estimate_cloud_cost, extract_docx_text, extract_odt_text, extract_rtf_text, format_micro_usd,
    is_refused_secret_file, read_pdf_pages,
    run_secret_firewall_demo as core_run_secret_firewall_demo, safe_library_slug,
};
use cloak_door::{
    BoxFuture, ContextBackend, ContextDraftRequest, ContextDraftResult, ContextMemorySnapshot,
    ContextPermissionDecision, ContextPermissionPrompt, ContextSearchHit, DoorFailure,
    SurplusClient, fresh_64_hex_identity,
};
use reqwest::StatusCode;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;
use uuid::Uuid;
use zeroize::Zeroizing;
use crate::contract::{CloudActivityExportDto, DoorRoute, ProviderCredentialsStatusDto, UnifiedActivityEntryDto};
use crate::{AppError, CloakRuntime, local_memory, lock_state, note_failure, platform_io, sync_tray_and_emit};

pub const EVENT_PERMISSION_PROMPT: &str = "cloak://permission-prompt";
const PERMISSION_PROMPT_TIMEOUT_SECS: u64 = 25;
const MAX_CLOUD_ACTIVITY_EVENTS: usize = 500;
const MAX_INBOX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_PROFILE_IMPORT_FILE_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug)]
struct PendingPermissionPrompt { prompt: ContextPermissionPrompt, responder: Option<oneshot::Sender<ContextPermissionDecision>> }

struct CloudActivityStore { path: PathBuf, events: Vec<CloudActivityEvent> }
impl CloudActivityStore {
    fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("cloud-activity.json");
        let events = platform_io::read_json(&path).unwrap_or_default();
        Self { path, events }
    }
    fn record(&mut self, event: CloudActivityEvent) {
        self.events.insert(0, event);
        self.events.truncate(MAX_CLOUD_ACTIVITY_EVENTS);
        let _ = platform_io::write_json(&self.path, &self.events);
    }
    fn list(&self) -> Vec<CloudActivityEvent> { self.events.clone() }
}

/// Decouples GUI permission-HUD window control from headless `#[test]` binaries.
type PermissionHudCallback = Arc<dyn Fn(Option<&ContextPermissionPrompt>) + Send + Sync>;
fn deny_decision() -> ContextPermissionDecision { ContextPermissionDecision { allowed: false, duration: None, allowed_profile_categories: Vec::new() } }
fn stor_err(e: impl std::fmt::Display) -> AppError { AppError::Storage(e.to_string()) }
fn input_err(e: impl std::fmt::Display) -> AppError { AppError::InvalidInput(e.to_string()) }
fn not_found_err(e: impl std::fmt::Display) -> AppError { AppError::NotFound(e.to_string()) }

pub struct Parity070State {
    data_dir: PathBuf,
    private_inbox: Mutex<PrivateInboxStore>,
    ai_profile: Mutex<AiProfileStore>,
    knowledge_history: KnowledgeHistoryStore,
    permissions: Mutex<PermissionCenter>,
    cloud_activity: Mutex<CloudActivityStore>,
    surplus_catalog_cache: Mutex<Vec<SurplusCatalogModel>>,
    hud_callback: Mutex<Option<PermissionHudCallback>>,
    app_handle: std::sync::OnceLock<AppHandle>,
    prompt_gate: tokio::sync::Mutex<()>,
    active_prompt: Mutex<Option<PendingPermissionPrompt>>,
}

impl Parity070State {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(), private_inbox: Mutex::new(PrivateInboxStore::open(data_dir)),
            ai_profile: Mutex::new(AiProfileStore::open(data_dir)), knowledge_history: KnowledgeHistoryStore::open(data_dir),
            permissions: Mutex::new(PermissionCenter::open(data_dir)), cloud_activity: Mutex::new(CloudActivityStore::open(data_dir)),
            surplus_catalog_cache: Mutex::new(Vec::new()), hud_callback: Mutex::new(None), app_handle: std::sync::OnceLock::new(),
            prompt_gate: tokio::sync::Mutex::new(()), active_prompt: Mutex::new(None),
        }
    }
    pub fn attach_app_handle(&self, handle: AppHandle) {
        let _ = self.app_handle.set(handle.clone());
        let cb: PermissionHudCallback = Arc::new(move |prompt: Option<&ContextPermissionPrompt>| match prompt {
            Some(prompt) => if let Some((win, _)) = crate::ensure_permission_window(&handle) {
                crate::position_hud_window(&win, 290.0);
                let _ = win.show();
                crate::emit_when_ready(&handle, "permission", EVENT_PERMISSION_PROMPT, prompt.clone());
            },
            None => crate::hide_and_hibernate(&handle, "permission", None),
        });
        if let Ok(mut g) = self.hud_callback.lock() { *g = Some(cb); }
    }
    fn emit_apps_changed(&self) { if let Some(app) = self.app_handle.get() { let _ = app.emit(crate::EVENT_APPS_CHANGED, ()); } }
    pub fn record_cloud_activity(&self, event: CloudActivityEvent) { if let Ok(mut s) = self.cloud_activity.lock() { s.record(event); } }
    pub fn compute_tray_glance(&self, deposit_expires: Option<u64>) -> Option<CloudCreditGlance> {
        compute_tray_credit_glance(deposit_expires, None, Utc::now().timestamp().max(0) as u64)
    }
    pub fn cached_surplus_model(&self, model_id: &str) -> Option<SurplusCatalogModel> {
        self.surplus_catalog_cache.lock().ok()?.iter().find(|m| m.id.eq_ignore_ascii_case(model_id)).cloned()
    }
    pub fn set_surplus_catalog(&self, models: Vec<SurplusCatalogModel>) { if let Ok(mut g) = self.surplus_catalog_cache.lock() { *g = models; } }
    pub fn list_permission_audit(&self) -> Vec<PermissionAuditEntry> { self.permissions.lock().map(|p| p.list_audit()).unwrap_or_default() }

    pub fn estimate_turn_cost_internal(
        &self, route: DoorRoute, model: &str, messages: &[String], cfg: &cloak_core::CloakConfig, has_venice_key: bool, has_surplus_key: bool,
    ) -> CloudCostEstimate {
        let (in_p, out_p) = if route == DoorRoute::Surplus {
            self.cached_surplus_model(model).map_or((None, None), |m| (m.surplus_input_usd_per_mtok.or(m.list_input_usd_per_mtok), m.surplus_output_usd_per_mtok.or(m.list_output_usd_per_mtok)))
        } else { (None, None) };
        let (funding_source, capacity_note, is_warning) = match route {
            DoorRoute::Local => ("Local PC ($0.00)", None, false),
            DoorRoute::Near => ("NEAR AI account", None, false),
            DoorRoute::Phala => ("Phala account", Some("Verified TEE gateway · zero retention".into()), false),
            DoorRoute::Pearl => ("Pearl prepaid USD key", Some("Dynamic catalog · Store prompts: Unknown / user declared".into()), false),
            DoorRoute::Blackthorn => (
                "Arcium Blackthorn key",
                Some(
                    "GPU-only CC + 3-party MPC (no CPU TEE); sealed via local blackthorn serve"
                        .into(),
                ),
                false,
            ),
            DoorRoute::Venice => match cfg.venice_pays {
                cloak_core::VenicePays::Key => ("Venice API key", (!has_venice_key).then(|| "No Venice key saved yet.".into()), !has_venice_key),
                cloak_core::VenicePays::Wallet => ("Venice Base USDC wallet", Some("Paid per turn on Base".into()), false),
            },
            DoorRoute::BoundlessX402 => ("Boundless Base USDC", Some(crate::BOUNDLESS_BASE_UNAVAILABLE.into()), true),
            DoorRoute::BoundlessKey => ("Boundless API key", Some("Billed to your Boundless account".into()), false),
            DoorRoute::Tempo => ("Boundless Tempo USDC.e", Some("Paid per turn from Tempo deposit".into()), false),
            DoorRoute::Surplus => (
                if has_surplus_key { "Surplus API key / Base USDC" } else { "Surplus Base USDC (x402)" },
                Some(format!("Per-turn cap {} · {}", format_micro_usd(cfg.surplus_max_turn_micro_usd), if cfg.surplus_require_zdr { "ZDR required" } else { "ZDR relaxed" })),
                cfg.surplus_uncertain_payment.is_some(),
            ),
            DoorRoute::Zkapi => ("zkAPI one-time key deposit", Some("Anonymous single-use key".into()), false),
            DoorRoute::PrimeInference => ("Prime Inference account (local spend cap)", Some(cloak_core::PRIME_LOCAL_SPEND_CAP_DISCLAIMER.into()), false),
            DoorRoute::OpenRouter => ("OpenRouter account (API key / PKCE)", Some(cloak_door::OpenRouterZdrStatus::evaluate(cfg.openrouter_require_zdr, None).badge().into()), false),
            DoorRoute::Engy => ("Engy (SN53) account credits", Some(if cfg.engy_require_zdr { "ZDR required (blocks if unavailable)" } else { "Standard Engy worker pool" }.into()), false),
            DoorRoute::DeepInfra => ("DeepInfra direct account", Some("Direct serving host (no gateway)".into()), false),
            DoorRoute::AkashMl => ("AkashML direct account", Some("Transient with up to 30-day error-log exception".into()), false),
            DoorRoute::Dolphin => (
                "Dolphin USD credits",
                Some("Lighthouse GPU pool; hardware faults fall back to OpenRouter ZDR".into()),
                false,
            ),
            DoorRoute::Fireworks => (
                "Fireworks prepaid USD credits",
                Some(if cfg.fireworks_residency == cloak_core::FireworksResidency::UsOnly {
                    "US-only serverless ZDR (us.api.fireworks.ai; Trail of Bits assessed; third-party Nexus models blocked)"
                } else {
                    "Global serverless ZDR (api.fireworks.ai; Trail of Bits assessed; third-party Nexus models blocked)"
                }.into()),
                false,
            ),
            DoorRoute::Lutheos => (
                "Lutheos prepaid USD credits",
                Some("Abliterated and standard open-weight models with contract ZDR (lutheos.com)".into()),
                false,
            ),
            DoorRoute::Fluence => ("Fluence credits", Some("Zero retention required.".into()), false),
            DoorRoute::OffRouter => ("OffRouter prepaid credits", Some("Retention varies by host.".into()), false),
            DoorRoute::Morph => (
                "Morph prepaid USD credits",
                Some("Fast open-weight coding models and approval-gated uncensored models (api.morphllm.com)".into()),
                false,
            ),
            DoorRoute::Malibu => ("Malibu API key (1M free tokens/day)", Some("Apple Silicon pool; hosts see plaintext, no compute integrity proofs".into()), false),
            DoorRoute::Gray => (
                "Gray.ai gCREDIT (MegaETH)",
                Some(
                    concat!(
                        "Intel TDX gateway · serving hosts see plaintext · ",
                        "receipts verifiable via gray-lane-verify"
                    )
                    .into(),
                ),
                false,
            ),
            DoorRoute::Antseed => (
                "Antseed Base USDC buyer deposit",
                Some("Local P2P buyer (127.0.0.1:8377); serving peers read prompt plaintext".into()),
                false,
            ),
            DoorRoute::Chutes => ("Chutes (SN64) account", Some(cloak_door::CHUTES_STANDARD_HTTPS_WARNING.into()), false),
            DoorRoute::OrbioIncognito => ("Orbio account (Incognito)", Some("Attested E2EE private text · local spend cap".into()), false),
            DoorRoute::OrbioGateway => ("Orbio account (Standard Cloud)", Some("Standard cloud gateway · plaintext visible to gateway & host".into()), false),
            DoorRoute::OpenGradientPrivate => ("OpenGradient Private (OHTTP · no wallet)", Some("Confidential OHTTP + RSA-PSS verified locally; upstream commercial model providers receive plaintext from the proxy enclave.".into()), false),
            DoorRoute::OpenGradientVerified => ("OpenGradient Verified (Base $OPG x402)", Some("Pinned enclave TLS + bounded Permit2 + RSA-PSS verified locally (defaults to PRIVATE settlement).".into()), false),
        };
        estimate_cloud_cost(route, model, messages, in_p, out_p, funding_source, capacity_note, is_warning)
    }

    fn lock_inbox(&self) -> Result<MutexGuard<'_, PrivateInboxStore>, AppError> { lock_state(&self.private_inbox) }
    fn lock_profile(&self) -> Result<MutexGuard<'_, AiProfileStore>, AppError> { lock_state(&self.ai_profile) }
    fn lock_perms(&self) -> Result<MutexGuard<'_, PermissionCenter>, AppError> { lock_state(&self.permissions) }

    fn capture_json(&self, kind: KnowledgeSnapshotKind, label: &str, value: &impl Serialize) -> Result<KnowledgeSnapshotMeta, AppError> {
        self.knowledge_history.capture(kind, label, &serde_json::to_string_pretty(value).map_err(stor_err)?).map_err(stor_err)
    }
    fn capture_snapshot(&self, kind: KnowledgeSnapshotKind, label: &str, cfg: Option<&cloak_core::CloakConfig>) -> Result<KnowledgeSnapshotMeta, AppError> {
        match kind {
            KnowledgeSnapshotKind::Profile => self.capture_json(kind, label, &self.lock_profile()?.snapshot()),
            KnowledgeSnapshotKind::Inbox => {
                let bytes = self.lock_inbox()?.serialize_state().map_err(stor_err)?;
                self.knowledge_history.capture(kind, label, &String::from_utf8_lossy(&bytes)).map_err(stor_err)
            }
            KnowledgeSnapshotKind::Memory => {
                let (user_md, memory_md) = local_memory::read_memory_pair(&self.data_dir, cfg.expect("memory snapshot config"));
                self.capture_json(kind, label, &MemorySnapshotPayload { user_md, memory_md })
            }
            KnowledgeSnapshotKind::Projects => self.capture_json(kind, label, &cfg.expect("projects snapshot config").project_profiles),
            KnowledgeSnapshotKind::Combined => {
                let cfg = cfg.expect("combined snapshot config");
                let (user_md, memory_md) = local_memory::read_memory_pair(&self.data_dir, cfg);
                self.capture_json(kind, label, &serde_json::json!({
                    "profile": self.lock_profile()?.snapshot(), "userMd": user_md, "memoryMd": memory_md, "projects": cfg.project_profiles,
                }))
            }
        }
    }
    fn set_permission_hud(&self, prompt: Option<&ContextPermissionPrompt>) {
        if let Some(cb) = self.hud_callback.lock().ok().and_then(|g| g.clone()) { cb(prompt); }
    }
    pub fn resolve_active_prompt(&self, prompt_id: Uuid, decision: ContextPermissionDecision) -> Result<(), AppError> {
        let (hide, responder) = {
            let mut g = lock_state(&self.active_prompt)?;
            match g.as_ref() {
                Some(p) if p.prompt.prompt_id == prompt_id => (true, g.take().and_then(|p| p.responder)),
                Some(_) => (false, None),
                None => (true, None),
            }
        };
        if hide { self.set_permission_hud(None); }
        if let Some(tx) = responder { let _ = tx.send(decision); }
        Ok(())
    }
    pub fn deny_active_prompt(&self) {
        if let Some(tx) = self.active_prompt.lock().ok().and_then(|mut g| g.take()).and_then(|p| p.responder) { let _ = tx.send(deny_decision()); }
    }
}

camel_struct!(@plain struct MemorySnapshotPayload { user_md: String, memory_md: String });

pub type TmProposalHook = Arc<dyn Fn(&serde_json::Value) + Send + Sync>;

pub struct TauriContextBackend {
    parity: Arc<Parity070State>, door_state: cloak_door::DoorState, rag_index: Arc<Mutex<cloak_core::LocalFolderRagIndex>>,
    tor_manager: Option<Arc<cloak_core::TorManager>>, taskmarket_gate: Option<Arc<tokio::sync::Mutex<()>>>,
    on_tm_proposal: Option<TmProposalHook>,
}
impl TauriContextBackend {
    pub fn new(parity: Arc<Parity070State>, door_state: cloak_door::DoorState, rag_index: Arc<Mutex<cloak_core::LocalFolderRagIndex>>) -> Self {
        Self { parity, door_state, rag_index, tor_manager: None, taskmarket_gate: None, on_tm_proposal: None }
    }
    pub fn with_taskmarket_runtime(mut self, tor_manager: Arc<cloak_core::TorManager>, taskmarket_gate: Arc<tokio::sync::Mutex<()>>) -> Self {
        self.tor_manager = Some(tor_manager); self.taskmarket_gate = Some(taskmarket_gate); self
    }
    pub fn with_taskmarket_proposal_hook(mut self, hook: TmProposalHook) -> Self {
        self.on_tm_proposal = Some(hook); self
    }
}

impl ContextBackend for TauriContextBackend {
    fn check_permission(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope) -> PermissionCheckOutcome {
        let Ok(mut center) = self.parity.permissions.lock() else { return PermissionCheckOutcome::HardBlocked { reason: "Permission store unavailable.".into() }; };
        center.check_and_consume(app_id, app_name, scope, Utc::now())
    }
    fn prompt_user<'a>(&'a self, app_id: Uuid, app_name: &'a str, scope: ContextPermissionScope, detail: &'a str) -> BoxFuture<'a, ContextPermissionDecision> {
        let (parity, app_name, detail) = (Arc::clone(&self.parity), app_name.to_string(), detail.to_string());
        Box::pin(async move {
            let _gate = parity.prompt_gate.lock().await;
            let prompt_id = Uuid::new_v4();
            let prompt = ContextPermissionPrompt { prompt_id, app_id, app_name, scope, scope_title: scope.title().into(), detail, timeout_seconds: PERMISSION_PROMPT_TIMEOUT_SECS };
            let (tx, rx) = oneshot::channel();
            if let Ok(mut active) = parity.active_prompt.lock() { *active = Some(PendingPermissionPrompt { prompt: prompt.clone(), responder: Some(tx) }); }
            parity.set_permission_hud(Some(&prompt));
            let outcome = tokio::time::timeout(Duration::from_secs(PERMISSION_PROMPT_TIMEOUT_SECS), rx).await;
            let cleared = parity.active_prompt.lock().is_ok_and(|mut a| if a.as_ref().is_some_and(|p| p.prompt.prompt_id == prompt_id) { *a = None; true } else { false });
            if cleared { parity.set_permission_hud(None); }
            outcome.ok().and_then(Result::ok).unwrap_or_else(deny_decision)
        })
    }
    fn record_grant_and_consume(&self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, decision: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String> {
        let mut center = self.parity.permissions.lock().map_err(|_| "Permission store lock failed.".to_string())?;
        let duration = decision.duration.unwrap_or(PermissionDuration::Once);
        let grant = center.grant(app_id, app_name, scope, duration, decision.allowed_profile_categories.clone(), Utc::now())?;
        if duration == PermissionDuration::Once { let _ = center.check_and_consume(app_id, app_name, scope, Utc::now()); }
        drop(center);
        self.parity.emit_apps_changed();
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
        let (user_md, memory_md) = if cfg.local_use_memory { local_memory::read_memory_pair(&self.parity.data_dir, &cfg) } else { (String::new(), String::new()) };
        ContextMemorySnapshot { user_md, memory_md }
    }
    fn read_projects(&self) -> Vec<ProjectProfile> { self.door_state.config().project_profiles }
    fn search_library(&self, query: &str, limit: usize) -> Vec<ContextSearchHit> {
        let Ok(idx) = self.rag_index.lock() else { return Vec::new(); };
        idx.hybrid_search(None, query, None, limit.clamp(1, 20)).unwrap_or_default().into_iter()
            .map(|h| ContextSearchHit { path: h.relative_path, title: h.title.unwrap_or(h.citation), snippet: h.snippet }).collect()
    }
    fn write_draft(&self, _app_id: Uuid, app_name: &str, request: &ContextDraftRequest, allowed_output_folder: Option<&str>) -> Result<ContextDraftResult, DoorFailure> {
        let fail = |s: StatusCode, code: &'static str, msg: &str| DoorFailure::new(s, code, msg);
        let forbidden = |msg: &str| fail(StatusCode::FORBIDDEN, "folder_not_approved", msg);
        let dest_kind = request.destination.as_deref().unwrap_or("inbox").trim().to_ascii_lowercase();
        if dest_kind == "folder" || request.folder_path.is_some() || allowed_output_folder.is_some() {
            let grant_raw = allowed_output_folder.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| forbidden("Writing drafts to a folder requires an explicit approved output folder grant."))?;
            let target_raw = request.folder_path.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(grant_raw);
            let target_canon = fs::canonicalize(target_raw).map_err(|_| forbidden("Target folder does not exist or is not approved."))?;
            let grant_canon = fs::canonicalize(grant_raw).map_err(|_| forbidden("Approved output folder does not exist."))?;
            if target_canon != grant_canon { return Err(forbidden("This grant only allows writing drafts to its approved output folder.")); }
            let folder_id = self.rag_index.lock().map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "library_unavailable", "Library index unavailable."))?
                .list_folders().unwrap_or_default().into_iter().find(|f| fs::canonicalize(&f.path).is_ok_and(|c| c == target_canon)).map(|f| f.id)
                .ok_or_else(|| forbidden("Target folder is not an approved Cloak Library folder."))?;
            let base_slug = safe_library_slug(&request.title);
            let stem = base_slug.strip_suffix(".md").unwrap_or(&base_slug);
            let (mut dest, mut suffix) = (target_canon.join(&base_slug), 2usize);
            while dest.exists() { dest = target_canon.join(format!("{stem}-{suffix}.md")); suffix += 1; }
            let md = format!("# {}\n\n- Drafted by: {app_name}\n- Created: {}\n\n{}\n", request.title.trim(), Utc::now().to_rfc3339(), request.content.trim());
            fs::write(&dest, md.as_bytes()).map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "write_failed", e.to_string()))?;
            if let Ok(mut idx) = self.rag_index.lock() { let _ = idx.reindex_folder(&folder_id); }
            return Ok(ContextDraftResult { destination: "folder".into(), title: request.title.trim().into(), path: Some(dest.to_string_lossy().into()), inbox_item_id: None });
        }
        let mut inbox = self.parity.private_inbox.lock().map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "inbox_unavailable", "Private Inbox is unavailable."))?;
        let item = inbox.add_item(Some(request.title.trim().into()), request.content.trim().into(), PrivateInboxSource::Note, Some(format!("Agent draft ({app_name})")))
            .map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", e.to_string()))?;
        Ok(ContextDraftResult { destination: "inbox".into(), title: item.title, path: None, inbox_item_id: Some(item.id) })
    }
    fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid) -> Option<u64> { self.parity.permissions.lock().ok()?.active_inference_budget_remaining_micro_usd(app_id, Utc::now()) }
    fn reserve_inference_budget(&self, app_id: Uuid, max_micro_usd: u64) -> Result<Option<Uuid>, String> { self.parity.permissions.lock().map_err(|_| "Permission store lock failed.".to_string())?.reserve_inference_budget(app_id, max_micro_usd, Utc::now()) }
    fn settle_inference_budget_hold(&self, hold_id: Uuid, actual_micro_usd: u64) { if let Ok(mut p) = self.parity.permissions.lock() { p.settle_inference_budget_hold(hold_id, actual_micro_usd, Utc::now()); } }
    fn charge_ambiguous_inference_budget_hold(&self, hold_id: Uuid) { if let Ok(mut p) = self.parity.permissions.lock() { p.charge_ambiguous_inference_budget_hold(hold_id, Utc::now()); } }
    fn release_inference_budget_hold(&self, hold_id: Uuid) { if let Ok(mut p) = self.parity.permissions.lock() { p.release_inference_budget_hold(hold_id); } }
    fn record_inference_spend(&self, app_id: Uuid, micro_usd: u64) { if let Ok(mut p) = self.parity.permissions.lock() { p.record_inference_spend(app_id, micro_usd, Utc::now()); } }
    fn taskmarket_data_dir(&self) -> PathBuf { self.parity.data_dir.clone() }
    fn taskmarket_runtime_context(&self) -> Option<(cloak_core::SecurityProfile, Option<u16>, Option<String>)> {
        let profile = self.door_state.config().effective_security_profile();
        let (port, unix) = self.tor_manager.as_ref().map_or((None, None), |tm| (tm.socks_addr().map(|a| a.port()), tm.status().unix_socks_path));
        Some((profile, port, unix))
    }
    fn offline_session_enforced(&self) -> bool { self.door_state.config().offline_session_enforced }
    fn taskmarket_gate(&self) -> Option<Arc<tokio::sync::Mutex<()>>> { self.taskmarket_gate.clone() }
    fn on_taskmarket_proposal(&self, operation: &serde_json::Value) {
        if let Some(ref hook) = self.on_tm_proposal { hook(operation); }
    }
    fn private_terms(&self) -> Vec<String> {
        cloak_core::PrivacyShieldPolicy::parse_private_terms(&self.door_state.config().effective_private_words(None))
    }
    fn route_via_tor(&self) -> bool {
        let cfg = self.door_state.config();
        cfg.security_profile().enforces_tor_and_cover() || cfg.firewall_snapshot.token_tor
    }
    fn dispatch_swarm_mcp_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        ctx: &cloak_core::DomainMcpCallContext,
    ) -> Result<serde_json::Value, (u16, &'static str, String)> {
        let home = cloak_core::user_home_dir().unwrap_or_else(|| self.parity.data_dir.clone());
        cloak_model_share::mcp::dispatch_swarm_mcp_tool(&self.parity.data_dir, &home, name, args, ctx)
    }
}

// Pillar 1 Commands: Surplus Intelligence (`@AskSurplus`)
blocking_rt_cmd!(pub set_surplus_api_key(api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
    lock_state(&rt.credentials)?.set_surplus_api_key(api_key).map_err(stor_err)?;
    rt.provider_credentials_status()
});

async fn make_surplus_client(runtime: &CloakRuntime, tor_msg: &str) -> Result<(cloak_core::CloakConfig, SurplusClient), AppError> {
    let cfg = runtime.door_state.config();
    if let Some(refusal) = cfg.effective_security_profile().route_refusal(DoorRoute::Surplus) { return Err(AppError::SecurityProfileBlocked(refusal)); }
    let via_tor = cfg.firewall_snapshot.token_tor;
    if via_tor && runtime.vm_sender().is_none() { return Err(AppError::Runtime(tor_msg.into())); }
    Ok((cfg, SurplusClient::new(runtime.ensure_sender_client().await?, fresh_64_hex_identity(), via_tor)))
}
fn map_surplus_err(err: DoorFailure) -> AppError { note_failure("surplus", &err); AppError::Runtime(err.message) }
fn update_surplus_guard(rt: &CloakRuntime, f: impl FnOnce(&mut Option<cloak_core::SurplusPaymentGuard>)) -> Result<(), AppError> {
    rt.save_config_and_sync(&rt.door_state.update_config(|c| f(&mut c.surplus_uncertain_payment)))
}

tauri_rt_cmd!(pub list_surplus_providers() -> SurplusProviderCatalog, |rt| {
    make_surplus_client(rt, "Start Cloak to load Surplus providers over Tor.").await?.1.fetch_providers().await.map_err(map_surplus_err)
});
tauri_rt_cmd!(pub surplus_permit2_status() -> SurplusPermit2Status, |rt| {
    let _lock = rt.surplus_gate.lock().await;
    let cfg = rt.door_state.config();
    crate::funds::ensure_token_wallet(&cfg, rt.vm_sender().is_some())?;
    let address = lock_state(&rt.credentials)?.wallet_address_for_kind(WalletKind::Surplus).map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("Create a Surplus wallet in Private Cloud first.".into()))?;
    let sender = rt.ensure_sender_client().await?;
    let status = sender.surplus_permit2_status(&address).await.map_err(map_surplus_err)?;
    if let Some(guard) = cfg.surplus_uncertain_payment {
        let nonce_settled = if let (Some(payer), Some(scheme), Some(nonce)) = (
            guard.address.as_deref(), guard.scheme.as_deref(), guard.nonce.as_deref(),
        ) {
            sender.surplus_payment_nonce_status(payer, scheme, nonce).await.ok().map(|r| r.settled)
        } else { None };
        let res = guard.evaluate_with_nonce(status.usdc_balance_micro_usd, nonce_settled, Utc::now().timestamp().max(0) as u64);
        if let Err(e) = update_surplus_guard(rt, |slot| {
            if slot.as_ref() != Some(&guard) { return; }
            match res {
                cloak_core::SurplusPaymentGuardResolution::Settled
                | cloak_core::SurplusPaymentGuardResolution::ExpiredUnchanged => *slot = None,
                cloak_core::SurplusPaymentGuardResolution::StillPending => if let Some(g) = slot { g.checked_unchanged = true; },
            }
        }) { crate::session_log::note("surplus", format!("failed persisting Surplus guard resolution: {e}")); }
    }
    Ok(status)
});
fn surplus_wallet_addr_and_key(rt: &CloakRuntime) -> Result<(String, Zeroizing<String>), AppError> {
    let g = lock_state(&rt.credentials)?;
    g.wallet_address_for_kind(WalletKind::Surplus)
        .zip(g.wallet_private_key_for_kind(WalletKind::Surplus))
        .map(|(a, k)| (a.to_string(), Zeroizing::new(k.to_string())))
        .ok_or_else(|| AppError::InvalidInput("Create a Surplus wallet in Private Cloud first.".into()))
}

#[tauri::command]
pub async fn surplus_permit2_approve(
    amount_micro_usd: u64,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<String, AppError> {
    let rt = &*runtime;
    let _lock = rt.surplus_gate.lock().await;
    let check_posture = || -> Result<(String, Zeroizing<String>), AppError> {
        let cfg = rt.door_state.config();
        crate::funds::ensure_token_wallet(&cfg, rt.vm_sender().is_some())?;
        if amount_micro_usd > 0 {
            crate::funds::ensure_spend_networks(&cfg, &[PaymentNetworkId::Base])?;
        }
        cloak_core::validate_permit2_approval_cap(
            amount_micro_usd,
            cfg.surplus_uncertain_payment.is_some(),
        )
        .map_err(input_err)?;
        surplus_wallet_addr_and_key(rt)
    };
    let (expected_addr, _) = check_posture()?;
    let prompt = if amount_micro_usd == 0 {
        "Confirm it's you to revoke your Surplus Permit2 allowance on Base.".to_string()
    } else {
        format!(
            "Confirm it's you to approve a ${:.2} Surplus Permit2 spending cap on Base.",
            amount_micro_usd as f64 / 1_000_000.0
        )
    };
    crate::funds::require_owner(
        &app,
        &prompt,
        "Owner verification was canceled, so the Surplus Permit2 transaction was not sent.",
    )
    .await?;
    let (current_addr, key) = check_posture()?;
    if !current_addr.eq_ignore_ascii_case(&expected_addr) {
        return Err(AppError::InvalidInput(
            "Surplus wallet changed during verification. Review again.".into(),
        ));
    }
    rt.ensure_sender_client()
        .await?
        .surplus_permit2_approve(&key, amount_micro_usd)
        .await
        .map_err(map_surplus_err)
}

fn select_surplus_probe_wallet<'a>(
    api_key: Option<&str>,
    wallet_authorized: bool,
    signing_wallet: Option<&'a (String, WalletSigningKey)>,
) -> Option<(&'a str, &'a WalletSigningKey)> {
    if api_key.is_some() || !wallet_authorized {
        return None;
    }
    signing_wallet.map(|(a, k)| (a.as_str(), k))
}

#[tauri::command]
pub async fn probe_surplus_route(
    model: Option<String>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<SurplusRouteProbeResult, AppError> {
    let rt = &*runtime;
    let _lock = rt.surplus_gate.lock().await;
    let (mut cfg, mut client) = make_surplus_client(rt, "Start Cloak to probe Surplus over Tor.").await?;
    if cfg.surplus_uncertain_payment.is_some() {
        return Err(AppError::InvalidInput("An earlier Surplus x402 payment has an uncertain status. Check your Base USDC balance and clear the alert before probing.".into()));
    }
    type SurplusProbeCreds = (Option<String>, Option<(String, WalletSigningKey)>);
    let read_creds = || -> Result<SurplusProbeCreds, AppError> {
        let g = lock_state(&rt.credentials)?;
        let w = g
            .wallet_address_for_kind(WalletKind::Surplus)
            .zip(g.wallet_private_key_for_kind(WalletKind::Surplus))
            .map(|(a, k)| (a.to_string(), WalletSigningKey::new(k.to_string())));
        Ok((g.surplus_api_key().map(str::to_string), w))
    };
    let (mut api_key, mut signing_wallet) = read_creds()?;
    let mut wallet_authorized = false;
    if api_key.is_none()
        && let Some((expected_addr, _)) = signing_wallet.as_ref()
    {
        let expected_addr = expected_addr.clone();
        crate::funds::ensure_wallet_terms(&cfg)?;
        crate::funds::ensure_spend_networks(&cfg, &[PaymentNetworkId::Base])?;
        crate::funds::require_owner(
            &app,
            "Confirm it's you to send a paid Surplus route test ($0.05 cap on Base).",
            "Owner verification was canceled, so the Surplus route test was not sent.",
        )
        .await?;
        (cfg, client) = make_surplus_client(rt, "Start Cloak to probe Surplus over Tor.").await?;
        if cfg.surplus_uncertain_payment.is_some() {
            return Err(AppError::InvalidInput("An earlier Surplus x402 payment has an uncertain status. Check your Base USDC balance and clear the alert before probing.".into()));
        }
        crate::funds::ensure_wallet_terms(&cfg)?;
        crate::funds::ensure_spend_networks(&cfg, &[PaymentNetworkId::Base])?;
        (api_key, signing_wallet) = read_creds()?;
        if api_key.is_none() {
            if signing_wallet
                .as_ref()
                .is_none_or(|(addr, _)| !addr.eq_ignore_ascii_case(&expected_addr))
            {
                return Err(AppError::InvalidInput(
                    "Surplus wallet changed during verification. Try again.".into(),
                ));
            }
            wallet_authorized = true;
        }
    }
    let authorized_wallet = select_surplus_probe_wallet(
        api_key.as_deref(),
        wallet_authorized,
        signing_wallet.as_ref(),
    );
    let target_model = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty())
        .or_else(|| cfg.chat_models.get(&DoorRoute::Surplus).cloned()).unwrap_or_else(|| "openai/gpt-4o-mini".into());
    let mut signed_guard = false;
    let probe = client.probe_route(
        &target_model, cfg.surplus_require_zdr, cfg.surplus_privacy_level, cfg.surplus_route_objective,
        cfg.surplus_min_discount_pct, cfg.surplus_provider_pin.as_deref(), api_key.as_deref(),
        authorized_wallet, cfg.surplus_prefer_permit2_upto, Some(&cfg.spend_policy),
        |guard| { signed_guard = true; update_surplus_guard(rt, |s| *s = Some(guard)).map_err(|e| e.to_string()) },
    ).await.map_err(map_surplus_err)?;
    if signed_guard && let Err(e) = update_surplus_guard(rt, |s| *s = None) { crate::session_log::note("surplus", format!("failed clearing Surplus guard: {e}")); }
    Ok(probe)
}

fn merged_cloud_activity_events(runtime: &CloakRuntime) -> Vec<CloudActivityEvent> {
    let mut events = runtime.parity.cloud_activity.lock().map(|s| s.list()).unwrap_or_default();
    let app_names: HashMap<Uuid, String> = runtime.door_state.list_apps().into_iter().map(|a| (a.id, a.name)).collect();
    for r in &runtime.door_state.spend_snapshot().recent_receipts {
        events.push(CloudActivityEvent::from_spend_receipt_with_app_name(r, r.app_id.and_then(|id| app_names.get(&id).map(String::as_str))));
    }
    events
}

// Pillar 3 Commands: Inbox, AI Profile, Knowledge History, Firewall Demo, Activity, Permissions & HUD
fn read_capped_plain_file(path: &str, max_bytes: u64, type_err: &str, size_err: &str, check_secret: bool) -> Result<(PathBuf, String, Vec<u8>), AppError> {
    let file_path = PathBuf::from(path.trim());
    let name = file_path.file_name().and_then(|s| s.to_str()).unwrap_or("file").to_string();
    if check_secret && is_refused_secret_file(&file_path) { return Err(AppError::SecurityProfileBlocked(format!("Refused sensitive file '{name}': Private Inbox never ingests .env or key material."))); }
    let meta = fs::symlink_metadata(&file_path).map_err(|_| AppError::InvalidInput("Could not read that file.".into()))?;
    if !meta.file_type().is_file() { return Err(AppError::InvalidInput(type_err.into())); }
    if meta.len() > max_bytes { return Err(AppError::InvalidInput(size_err.into())); }
    use std::io::Read;
    let mut bytes = Vec::with_capacity((meta.len().min(max_bytes)) as usize);
    fs::File::open(&file_path).map_err(|_| AppError::InvalidInput("Could not read file contents.".into()))?
        .take(max_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|_| AppError::InvalidInput("Could not read file contents.".into()))?;
    if bytes.len() as u64 > max_bytes { return Err(AppError::InvalidInput(size_err.into())); }
    Ok((file_path, name, bytes))
}

macro_rules! parity_cmds {
    (store $($n:ident ($($a:ident : $t:ty),*) -> $r:ty, $k:ident, $lbl:expr, $lk:ident, $err:ident, |$s:ident| $b:expr;)*) => {
        $( tauri_rt_cmd!(pub $n($($a: $t),*) -> $r, |rt| { let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::$k, $lbl, None); let mut $s = rt.parity.$lk()?; $b.map_err($err) }); )*
    };
}
parity_cmds! { store
    add_private_inbox_item(title: Option<String>, content: String, source: PrivateInboxSource, source_label: Option<String>) -> PrivateInboxItem, Inbox, "Before adding inbox item", lock_inbox, input_err, |s| s.add_item(title, content, source, source_label);
    delete_private_inbox_item(id: Uuid) -> (), Inbox, "Before deleting inbox item", lock_inbox, not_found_err, |s| s.delete(id);
    add_ai_profile_entry(category: AiProfileCategory, text: String) -> AiProfileEntry, Profile, "Before adding profile item", lock_profile, input_err, |s| s.add_manual_entry(category, text);
    approve_ai_profile_entry(id: Uuid) -> AiProfileEntry, Profile, "Before approving profile candidate", lock_profile, not_found_err, |s| s.approve_entry(id);
    delete_ai_profile_entry(id: Uuid) -> (), Profile, "Before deleting profile item", lock_profile, not_found_err, |s| s.delete_entry(id);
}
fn extract_inbox_file_text(file_path: &Path, bytes: &[u8]) -> Result<(String, PrivateInboxSource), AppError> {
    const BAD: &str = "Private Inbox accepts text, Markdown, PDF, DOCX, ODT, or RTF files with readable text.";
    let (text, source) = match file_path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("pdf") => (read_pdf_pages(bytes, 64_000).map_err(|r| AppError::InvalidInput(format!("Could not read PDF text ({r}).")))?.join(&[], 64_000), PrivateInboxSource::Pdf),
        Some("docx") => (extract_docx_text(bytes).map_err(|_| AppError::InvalidInput("Could not extract readable text from that DOCX file.".into()))?, PrivateInboxSource::File),
        Some("odt") => (extract_odt_text(bytes).map_err(|_| AppError::InvalidInput("Could not extract readable text from that ODT file.".into()))?, PrivateInboxSource::File),
        Some("rtf") => (extract_rtf_text(bytes).map_err(|_| AppError::InvalidInput("Could not extract readable text from that RTF file.".into()))?, PrivateInboxSource::File),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "mp3" | "mp4" | "wav" | "m4a" | "mov" | "zip" | "exe" | "dll" | "so" | "bin") => return Err(AppError::InvalidInput(BAD.into())),
        _ if bytes[..bytes.len().min(4096)].contains(&0) => return Err(AppError::InvalidInput(BAD.into())),
        _ => (std::str::from_utf8(bytes).map_err(|_| AppError::InvalidInput(BAD.into()))?.to_string(), PrivateInboxSource::File),
    };
    if text.trim().is_empty() { return Err(AppError::InvalidInput("This file has no extractable text to save in Private Inbox.".into())); }
    Ok((text, source))
}
blocking_rt_cmd!(pub add_private_inbox_file(path: String) -> PrivateInboxItem, |rt| {
    let (file_path, name, bytes) = read_capped_plain_file(&path, MAX_INBOX_FILE_BYTES, "Choose a plain file to drop into Private Inbox.", "Private Inbox files must be 25 MB or smaller.", true)?;
    let (content, source) = extract_inbox_file_text(&file_path, &bytes)?;
    let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Inbox, "Before file drop", None);
    rt.parity.lock_inbox()?.add_item(Some(name.clone()), content, source, Some(name)).map_err(input_err)
});
blocking_rt_cmd!(pub import_ai_profile_file(path: String) -> Vec<AiProfileEntry>, |rt| {
    let (_, label, bytes) = read_capped_plain_file(&path, MAX_PROFILE_IMPORT_FILE_BYTES, "Choose a ChatGPT/Claude JSON or Markdown file to import.", "Profile import files cannot exceed 250 MB.", false)?;
    let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Profile, &format!("Before importing {label}"), None);
    rt.parity.lock_profile()?.import_external_bytes(&bytes, &label).map_err(input_err)
});

fn restore_profile_bytes(rt: &CloakRuntime, bytes: &[u8], backup_label: &str) -> Result<(), AppError> {
    let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Profile, backup_label, None);
    rt.parity.lock_profile()?.restore_state(bytes).map_err(stor_err)
}
fn restore_memory_pair(rt: &CloakRuntime, user_md: &str, memory_md: &str, backup_label: &str) -> Result<(), AppError> {
    let cfg = rt.door_state.config();
    let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Memory, backup_label, Some(&cfg));
    local_memory::write_memory_pair(&rt.data_dir, &cfg, user_md, memory_md)
}

tauri_async_cmd!(pub run_secret_firewall_demo() -> Result<SecretFirewallDemoResult, AppError> => Ok(core_run_secret_firewall_demo()));

rt_cmds! { pub async
    list_private_inbox() -> Vec<PrivateInboxItem>, |rt| Ok(rt.parity.lock_inbox()?.list());
    set_private_inbox_status(id: Uuid, status: PrivateInboxStatus) -> PrivateInboxItem, |rt| rt.parity.lock_inbox()?.set_status(id, status).map_err(not_found_err);
    get_ai_profile() -> AiProfileData, |rt| Ok(rt.parity.lock_profile()?.snapshot());
    toggle_ai_profile_category(category: AiProfileCategory, enabled: bool) -> AiProfileData, |rt| rt.parity.lock_profile()?.set_category_enabled(category, enabled).map_err(stor_err);
    list_knowledge_snapshots() -> Vec<KnowledgeSnapshotMeta>, |rt| Ok(rt.parity.knowledge_history.list());
    list_permission_grants() -> Vec<PermissionGrant>, |rt| Ok(rt.parity.lock_perms()?.list_active_grants(Utc::now()));
    list_permission_audit() -> Vec<PermissionAuditEntry>, |rt| Ok(rt.parity.list_permission_audit());
    revoke_context_permission(grant_id: Uuid) -> bool, |rt| { let ok = rt.parity.lock_perms()?.revoke(grant_id); if ok { rt.emit_apps_changed(); } Ok(ok) };
    get_active_permission_prompt() -> Option<ContextPermissionPrompt>, |rt| Ok(lock_state(&rt.parity.active_prompt)?.as_ref().map(|p| p.prompt.clone()));
    respond_permission_prompt(prompt_id: Uuid, decision: ContextPermissionDecision) -> (), |rt| { rt.parity.resolve_active_prompt(prompt_id, decision)?; rt.emit_apps_changed(); Ok(()) };
    promote_inbox_item(id: Uuid, target: String, category: Option<AiProfileCategory>, folder_id: Option<String>) -> PrivateInboxItem, |rt| {
        let item = rt.parity.lock_inbox()?.get(id).cloned().ok_or_else(|| AppError::NotFound("Private Inbox item not found.".into()))?;
        let target_norm = target.trim().to_ascii_lowercase();
        match target_norm.as_str() {
            "ai_profile" | "profile" => {
                let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Profile, "Before promoting from Private Inbox", None);
                rt.parity.lock_profile()?.stage_candidate(category.unwrap_or(AiProfileCategory::WhatIveLearned), format!("{}: {}", item.title, item.content), "private_inbox").map_err(input_err)?;
            }
            "memory" => {
                let cfg = rt.door_state.config();
                let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Memory, "Before promoting from Private Inbox", Some(&cfg));
                let (user_md, mut memory_md) = local_memory::read_memory_pair(&rt.data_dir, &cfg);
                if !memory_md.trim().is_empty() { memory_md.push_str("\n\n"); }
                memory_md.push_str(&format!("- {}: {}", item.title, item.content));
                local_memory::write_memory_pair(&rt.data_dir, &cfg, &user_md, &memory_md)?;
            }
            "library" => {
                let folders = rt.list_rag_folders_internal()?;
                let chosen = match folder_id { Some(ref fid) => folders.into_iter().find(|f| &f.id == fid), None => folders.into_iter().next() }
                    .ok_or_else(|| AppError::InvalidInput("Add an approved folder in Library first before saving Inbox notes there.".into()))?;
                let (slug, target_dir) = (safe_library_slug(&item.title), PathBuf::from(&chosen.path));
                let mut dest = target_dir.join(&slug);
                if dest.exists() { dest = target_dir.join(format!("{}-{}.md", slug.strip_suffix(".md").unwrap_or("inbox-note"), Utc::now().format("%Y%m%d%H%M%S"))); }
                platform_io::write_export_atomically(&dest, format!("# {}\n\n{}\n", item.title, item.content).as_bytes()).map_err(stor_err)?;
                let _ = rt.reindex_rag_folder_internal(&chosen.id);
            }
            _ => return Err(AppError::InvalidInput("Promotion target must be 'ai_profile', 'memory', or 'library'.".into())),
        }
        rt.parity.lock_inbox()?.record_promotion(id, &target_norm).map_err(not_found_err)
    };
    export_ai_profile(format: String) -> CloudActivityExportDto, |rt| {
        let (g, stamp) = (rt.parity.lock_profile()?, Utc::now().format("%Y%m%d-%H%M%S"));
        let (ext, mime, content) = match format.trim().to_ascii_lowercase().as_str() {
            "markdown" | "md" => ("md", "text/markdown;charset=utf-8", g.export_markdown()),
            "json" => ("json", "application/json;charset=utf-8", g.export_json().map_err(stor_err)?),
            _ => return Err(AppError::InvalidInput("Export format must be 'markdown' or 'json'.".into())),
        };
        Ok(CloudActivityExportDto { filename: format!("cloak-ai-profile-{stamp}.{ext}"), mime_type: mime.into(), content })
    };
    capture_knowledge_snapshot(kind: KnowledgeSnapshotKind, label: Option<String>) -> KnowledgeSnapshotMeta, |rt| {
        let label = label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Manual snapshot".into());
        rt.parity.capture_snapshot(kind, &label, Some(&rt.door_state.config()))
    };
    rollback_knowledge_snapshot(snapshot_id: Uuid) -> KnowledgeSnapshotMeta, |rt| {
        let snap = rt.parity.knowledge_history.get(snapshot_id).map_err(not_found_err)?;
        match snap.meta.kind {
            KnowledgeSnapshotKind::Profile => restore_profile_bytes(rt, snap.payload_utf8.as_bytes(), "Auto-backup before rollback")?,
            KnowledgeSnapshotKind::Inbox => { let _ = rt.parity.capture_snapshot(KnowledgeSnapshotKind::Inbox, "Auto-backup before rollback", None); rt.parity.lock_inbox()?.restore_state(snap.payload_utf8.as_bytes()).map_err(stor_err)?; }
            KnowledgeSnapshotKind::Memory => { let p: MemorySnapshotPayload = serde_json::from_str(&snap.payload_utf8).map_err(stor_err)?; restore_memory_pair(rt, &p.user_md, &p.memory_md, "Auto-backup before rollback")?; }
            KnowledgeSnapshotKind::Projects => { let restored: Vec<ProjectProfile> = serde_json::from_str(&snap.payload_utf8).map_err(stor_err)?; rt.save_config_and_sync(&rt.door_state.update_config(|c| c.project_profiles = restored))?; }
            KnowledgeSnapshotKind::Combined => {
                let parsed: serde_json::Value = serde_json::from_str(&snap.payload_utf8).map_err(stor_err)?;
                if let Some(v) = parsed.get("profile") { restore_profile_bytes(rt, &serde_json::to_vec(v).map_err(stor_err)?, "Auto-backup before combined rollback")?; }
                if let (Some(u), Some(m)) = (parsed.get("userMd").and_then(|v| v.as_str()), parsed.get("memoryMd").and_then(|v| v.as_str())) { restore_memory_pair(rt, u, m, "Auto-backup before combined rollback")?; }
            }
        }
        Ok(snap.meta)
    };
    list_unified_activity(source_filter: Option<String>) -> Vec<UnifiedActivityEntryDto>, |rt| {
        let filter = source_filter.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all")).map(str::to_ascii_lowercase);
        let want = |s: &str| filter.as_deref().is_none_or(|f| f == s);
        let mut out = Vec::new();
        if want("door") { out.extend(rt.merged_recent_activity().into_iter().map(|e| UnifiedActivityEntryDto { id: format!("door-{}", e.id), timestamp: e.timestamp, source: "door".into(), actor: e.app_name, status: e.status, title: e.summary, detail: e.redacted_wire_preview, cost_text: (e.cost_micro_usd > 0).then(|| format_micro_usd(e.cost_micro_usd)) })); }
        if want("permission") { out.extend(rt.parity.list_permission_audit().into_iter().map(|a| UnifiedActivityEntryDto { id: format!("perm-{}", a.id), timestamp: a.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true), source: "permission".into(), actor: a.app_name, status: a.decision, title: a.scope.title().into(), detail: a.detail, cost_text: None })); }
        if want("spend") {
            out.extend(merged_cloud_activity_events(rt).into_iter().map(|ev| {
                let cost_text = if let Some(d) = ev.diem_credits_micro_usd && d > 0 { Some(format!("{} DIEM", format_micro_usd(d))) }
                    else if let Some(g) = ev.eth_spent_gwei && g > 0 { Some(format!("{:.6} ETH", g as f64 / 1_000_000_000.0)) }
                    else { ev.compute_value_micro_usd.map(format_micro_usd) };
                UnifiedActivityEntryDto { id: format!("spend-{}", ev.id), timestamp: ev.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true), source: "spend".into(), actor: ev.app_name, status: format!("{:?}", ev.status).to_ascii_lowercase(), title: format!("{} · {}", ev.provider, ev.model), detail: ev.note.unwrap_or_else(|| format!("{} ({})", ev.rail_label, ev.source)), cost_text }
            }));
        }
        out.sort_by(|a, b| platform_io::cmp_rfc3339_desc(&a.timestamp, &b.timestamp));
        out.truncate(120);
        Ok(out)
    };
    grant_context_permission(app_id: Uuid, scope: ContextPermissionScope, duration: PermissionDuration, allowed_profile_categories: Option<Vec<AiProfileCategory>>, allowed_output_folder: Option<String>, inference_budget_micro_usd: Option<u64>) -> PermissionGrant, |rt| {
        let app_name = rt.door_state.list_apps().into_iter().find(|a| a.id == app_id).map_or_else(|| "Connected App".into(), |a| a.name);
        let grant = rt.parity.lock_perms()?.grant_with_options(app_id, app_name, scope, duration, allowed_profile_categories.unwrap_or_default(), allowed_output_folder, inference_budget_micro_usd, Utc::now()).map_err(AppError::SecurityProfileBlocked)?;
        rt.emit_apps_changed();
        Ok(grant)
    };
    preview_permission_hud() -> ContextPermissionPrompt, |rt| {
        let Ok(_gate) = rt.parity.prompt_gate.try_lock() else { return Err(AppError::InvalidInput("A permission request is already active.".into())); };
        let prompt = ContextPermissionPrompt { prompt_id: Uuid::new_v4(), app_id: Uuid::new_v4(), app_name: "Claude Code".into(), scope: ContextPermissionScope::ReadAiProfile, scope_title: ContextPermissionScope::ReadAiProfile.title().into(), detail: "Preview: requesting approved Portable AI Profile categories via MCP".into(), timeout_seconds: PERMISSION_PROMPT_TIMEOUT_SECS };
        { let mut g = lock_state(&rt.parity.active_prompt)?; if g.as_ref().is_some_and(|p| p.responder.is_some()) { return Err(AppError::InvalidInput("A permission request is already active.".into())); } *g = Some(PendingPermissionPrompt { prompt: prompt.clone(), responder: None }); }
        rt.parity.set_permission_hud(Some(&prompt));
        Ok(prompt)
    };
}

// Encrypted v2 `.cloaklibrary` Intelligence Backup & Restore
camel_struct!(@default pub struct IntelligenceBackupExportResultDto {
    pub saved: bool, pub path: Option<String>, pub profile_items: usize, pub projects: usize, pub recipes: usize, pub inbox_items: usize,
});
camel_struct!(@default pub struct IntelligenceBackupRestoreResultDto {
    pub restored: bool, pub archive_version: u8, pub profile_items_restored: usize, pub memory_restored: bool,
    pub projects_restored: usize, pub recipes_restored: usize, pub inbox_items_restored: usize,
});

pub fn export_intelligence_backup_to_path(runtime: &CloakRuntime, dest: &Path, password: &str, include_inbox: bool) -> Result<IntelligenceBackupExportResultDto, AppError> {
    let (cfg, profile) = (runtime.door_state.config(), runtime.parity.lock_profile()?.snapshot());
    let (user_memory, notes_memory) = local_memory::read_memory_pair(&runtime.data_dir, &cfg);
    let recipes: Vec<serde_json::Value> = crate::recipes::list_all(&runtime.data_dir).unwrap_or_default().iter().filter_map(|r| serde_json::to_value(r).ok()).collect();
    let inbox_items = if include_inbox { Some(runtime.parity.lock_inbox()?.list()) } else { None };
    let (inbox_count, profile_count) = (inbox_items.as_ref().map_or(0, Vec::len), profile.entries.len());
    let bundle = IntelligenceBundle { profile, user_memory, notes_memory, projects: cfg.project_profiles, recipes, inbox_items, exported_at: Utc::now() };
    let bytes = seal_intelligence_archive(&bundle, None, password).map_err(AppError::InvalidInput)?;
    save_archive(dest, &bytes).map_err(AppError::InvalidInput)?;
    Ok(IntelligenceBackupExportResultDto {
        saved: true, path: Some(dest.to_string_lossy().into()), profile_items: profile_count,
        projects: bundle.projects.len(), recipes: bundle.recipes.len(), inbox_items: inbox_count,
    })
}

fn extend_unique_by_id<T>(target: &mut Vec<T>, incoming: impl IntoIterator<Item = T>, id_of: fn(&T) -> Uuid) -> usize {
    let existing: HashSet<Uuid> = target.iter().map(id_of).collect();
    let before = target.len();
    target.extend(incoming.into_iter().filter(|item| !existing.contains(&id_of(item))));
    target.len() - before
}

pub fn restore_intelligence_backup_from_path(runtime: &CloakRuntime, src: &Path, password: &str, merge_profile: bool) -> Result<IntelligenceBackupRestoreResultDto, AppError> {
    let opened = open_archive_bytes(&fs::read(src).map_err(input_err)?, password).map_err(AppError::InvalidInput)?;
    let bundle = opened.intelligence.ok_or_else(|| AppError::InvalidInput("This is a v1 folder-only archive. Use Restore collection to unpack it.".into()))?;
    let (state_to_save, profile_items_restored) = if merge_profile {
        let mut merged = runtime.parity.lock_profile()?.snapshot();
        let added = extend_unique_by_id(&mut merged.entries, bundle.profile.entries, |e| e.id);
        merged.enabled_categories.extend(bundle.profile.enabled_categories);
        (merged, added)
    } else { let n = bundle.profile.entries.len(); (bundle.profile, n) };
    restore_profile_bytes(runtime, &serde_json::to_vec(&state_to_save).map_err(stor_err)?, "Auto-backup before v2 intelligence restore")?;
    let memory_restored = !bundle.user_memory.trim().is_empty() || !bundle.notes_memory.trim().is_empty();
    if memory_restored { restore_memory_pair(runtime, &bundle.user_memory, &bundle.notes_memory, "Auto-backup before v2 intelligence restore")?; }
    let mut projects_restored = 0;
    if !bundle.projects.is_empty() {
        let updated = runtime.door_state.update_config(|cfg| projects_restored = extend_unique_by_id(&mut cfg.project_profiles, bundle.projects.clone(), |p| p.id));
        runtime.save_config_and_sync(&updated)?;
    }
    let recipes_restored = bundle.recipes.iter().filter(|raw| serde_json::from_value::<crate::recipes::Recipe>((*raw).clone()).ok().is_some_and(|r| crate::recipes::merge_if_absent(&runtime.data_dir, r).unwrap_or(false))).count();
    let mut inbox_items_restored = 0;
    if let Some(incoming_inbox) = bundle.inbox_items {
        let _ = runtime.parity.capture_snapshot(KnowledgeSnapshotKind::Inbox, "Auto-backup before v2 intelligence restore", None);
        let mut g = runtime.parity.lock_inbox()?;
        let mut merged = g.list();
        inbox_items_restored = extend_unique_by_id(&mut merged, incoming_inbox, |i| i.id);
        g.restore_state(&serde_json::to_vec(&merged).map_err(stor_err)?).map_err(stor_err)?;
    }
    Ok(IntelligenceBackupRestoreResultDto { restored: true, archive_version: opened.version, profile_items_restored, memory_restored, projects_restored, recipes_restored, inbox_items_restored })
}

#[tauri::command]
pub async fn export_intelligence_backup_v2(app: AppHandle, password: String, include_inbox: bool, runtime: State<'_, Arc<CloakRuntime>>) -> Result<IntelligenceBackupExportResultDto, AppError> {
    let Some(path) = platform_io::save_file_path_dialog(app, "Export encrypted intelligence backup (v2)", "Cloak-Intelligence.cloaklibrary", "Cloak Intelligence Archive", "cloaklibrary").await? else { return Ok(Default::default()); };
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || export_intelligence_backup_to_path(&rt, &path, &password, include_inbox)).await.map_err(|_| AppError::InvalidInput("Background export interrupted.".into()))?
}
#[tauri::command]
pub async fn restore_intelligence_backup_v2(app: AppHandle, password: String, merge_profile: bool, runtime: State<'_, Arc<CloakRuntime>>) -> Result<IntelligenceBackupRestoreResultDto, AppError> {
    let Some(path) = platform_io::pick_file_dialog(app.clone(), "Restore encrypted intelligence backup (.cloaklibrary)", "Cloak Intelligence Archive", "cloaklibrary").await? else { return Ok(Default::default()); };
    let rt = Arc::clone(&runtime);
    let res = tokio::task::spawn_blocking(move || restore_intelligence_backup_from_path(&rt, &path, &password, merge_profile)).await.map_err(|_| AppError::InvalidInput("Background restore interrupted.".into()))??;
    if res.restored { sync_tray_and_emit(&app, &runtime.snapshot()); }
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
        assert!(is_refused_secret_file(Path::new(".env.local")) && is_refused_secret_file(Path::new("wallet.cloakvault")) && !is_refused_secret_file(Path::new("notes.md")));
        let before = state.capture_snapshot(KnowledgeSnapshotKind::Profile, "Initial empty profile", None).unwrap();
        state.ai_profile.lock().unwrap().add_manual_entry(AiProfileCategory::HowIWork, "Prefer strict Rust clippy cleanliness.".into()).unwrap();
        assert_eq!(state.ai_profile.lock().unwrap().snapshot().entries.len(), 1);
        state.ai_profile.lock().unwrap().restore_state(state.knowledge_history.get(before.id).unwrap().payload_utf8.as_bytes()).unwrap();
        assert!(state.ai_profile.lock().unwrap().snapshot().entries.is_empty());
        let (app_id, mut center) = (Uuid::new_v4(), state.permissions.lock().unwrap());
        assert!(matches!(center.check_and_consume(app_id, "Codex", ContextPermissionScope::ReadFinancialInfo, Utc::now()), PermissionCheckOutcome::HardBlocked { .. }));
        assert!(center.grant(app_id, "Codex", ContextPermissionScope::ExternalPublication, PermissionDuration::OneHour, Vec::new(), Utc::now()).is_err());
    }

    #[test]
    fn cost_estimate_flags_uncertain_surplus_payment_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let state = Parity070State::open(dir.path());
        let cfg = CloakConfig {
            surplus_uncertain_payment: Some(SurplusPaymentGuard {
                address: Some("0x1111111111111111111111111111111111111111".into()), before_usdc_micro_usd: Some(1_000_000), amount_micro_usd: 42_000,
                expires_at_unix: Utc::now().timestamp().max(0) as u64 + 300, checked_unchanged: false, scheme: Some("exact".into()), nonce: Some(format!("0x{}", "ab".repeat(32))),
            }),
            ..CloakConfig::default()
        };
        let est = state.estimate_turn_cost_internal(DoorRoute::Surplus, "openai/gpt-4o-mini", &["Hello Surplus".into()], &cfg, false, false);
        assert!(est.is_capacity_warning && est.approx_input_tokens >= 5);
        let wallet = ("0x1111111111111111111111111111111111111111".to_string(), WalletSigningKey::new("0x".to_string() + &"11".repeat(32)));
        assert!(select_surplus_probe_wallet(Some("sk-surplus-key"), true, Some(&wallet)).is_none());
        assert!(select_surplus_probe_wallet(Some("sk-surplus-key"), false, Some(&wallet)).is_none());
        assert!(select_surplus_probe_wallet(None, false, Some(&wallet)).is_none());
        assert_eq!(select_surplus_probe_wallet(None, true, Some(&wallet)).map(|(a, _)| a), Some(wallet.0.as_str()));
    }

    #[tokio::test]
    async fn live_context_write_drafts_budget_and_v2_intelligence_backup_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home_dir, docs_dir) = (dir.path().join("cloak-data"), dir.path().join("home"), dir.path().join("docs"));
        fs::create_dir_all(&home_dir).unwrap(); fs::create_dir_all(&docs_dir).unwrap(); fs::write(docs_dir.join("notes.md"), "# Notes\nLocal-first.\n").unwrap();
        let rt = CloakRuntime::open_in_dir(data_dir, home_dir.clone());
        assert!(!rt.add_rag_folder_internal(docs_dir.to_str().unwrap()).unwrap().id.is_empty());
        let created = rt.door_state.create_app("Claude Code");
        let (app_id, api_key) = (created.app.id, created.one_time_api_key);
        let grant_drafts = |folder: Option<String>| { rt.parity.permissions.lock().unwrap().grant_with_options(app_id, "Claude Code", ContextPermissionScope::WriteDrafts, PermissionDuration::OneHour, Vec::new(), folder, Some(50_000), Utc::now()).unwrap(); };
        grant_drafts(None);
        {
            let mut perms = rt.parity.permissions.lock().unwrap();
            assert_eq!(perms.active_inference_budget_remaining_micro_usd(app_id, Utc::now()), Some(50_000));
            perms.record_inference_spend(app_id, 50_000, Utc::now());
            assert_eq!(perms.active_inference_budget_remaining_micro_usd(app_id, Utc::now()), Some(0));
        }
        let (server, client) = (cloak_door::DoorServer::bind(rt.door_state.clone(), 0).await.unwrap(), reqwest::Client::builder().no_proxy().build().unwrap());
        let post = |path: &str, body: serde_json::Value| client.post(format!("{}{path}", server.base_url())).header("Authorization", format!("Bearer {api_key}")).json(&body).send();
        let mcp_draft = |id: u64, content: &str| serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "cloak_write_draft", "arguments": { "title": "Notes", "content": content, "destination": "folder", "folderPath": docs_dir.to_string_lossy() } } });

        assert_eq!(post("/v1/context/drafts", serde_json::json!({ "title": "Exhausted", "content": "Blocked once budget hits zero.", "destination": "inbox" })).await.unwrap().status(), 403);
        grant_drafts(None);
        let draft_resp = post("/v1/context/drafts", serde_json::json!({ "title": "Weekly Update", "content": "Shipped v2 intelligence archives and CLI commands.", "destination": "inbox" })).await.unwrap();
        assert_eq!(draft_resp.status(), 200);
        let draft_json: serde_json::Value = draft_resp.json().await.unwrap();
        assert!(draft_json["destination"] == "inbox" && draft_json["inboxItemId"].is_string());
        let denied_json: serde_json::Value = post("/v1/context/mcp", mcp_draft(8, "Must be denied without folder grant.")).await.unwrap().json().await.unwrap();
        assert!(denied_json["error"].is_object() || denied_json["result"]["isError"] == true, "expected folder write rejection: {denied_json}");
        grant_drafts(Some(docs_dir.to_string_lossy().into()));
        let mcp_resp = post("/v1/context/mcp", mcp_draft(9, "Collision-safe second markdown draft.")).await.unwrap();
        assert_eq!(mcp_resp.status(), 200);
        let mcp_json: serde_json::Value = mcp_resp.json().await.unwrap();
        let written_path = mcp_json["result"]["structuredContent"]["path"].as_str().unwrap();
        assert!(written_path.ends_with("notes-2.md") && Path::new(written_path).is_file(), "{written_path}");

        let mem_dir = local_memory::memories_dir(&rt.data_dir);
        fs::create_dir_all(&mem_dir).unwrap(); fs::write(mem_dir.join("USER.md"), "Secret user profile").unwrap(); fs::write(mem_dir.join("MEMORY.md"), "Secret notes").unwrap();
        rt.door_state.update_config(|c| c.local_use_memory = false);
        let backend = TauriContextBackend::new(Arc::clone(&rt.parity), rt.door_state.clone(), Arc::clone(&rt.rag_index));
        let disabled_mem = backend.read_memory();
        assert!(backend.taskmarket_data_dir() == rt.data_dir && disabled_mem.user_md.is_empty() && disabled_mem.memory_md.is_empty());
        rt.door_state.update_config(|c| c.local_use_memory = true);
        assert!(backend.read_memory().user_md.contains("Secret user profile"));
        server.shutdown().await;

        rt.parity.ai_profile.lock().unwrap().add_manual_entry(AiProfileCategory::HowIWork, "Always verify wire compatibility.".into()).unwrap();
        let archive_path = dir.path().join("homebase-v2.cloaklibrary");
        let exported = export_intelligence_backup_to_path(&rt, &archive_path, "correct-horse-battery-staple", true).unwrap();
        let restored = restore_intelligence_backup_from_path(&CloakRuntime::open_in_dir(dir.path().join("restored-data"), home_dir), &archive_path, "correct-horse-battery-staple", false).unwrap();
        assert!(exported.saved && exported.profile_items == 1 && exported.inbox_items == 1 && restored.restored && restored.archive_version == 2 && restored.profile_items_restored == 1 && restored.inbox_items_restored == 1);
    }

    #[test]
    fn permission_hud_stale_prompt_id_does_not_hide_live_prompt_and_close_denies() {
        let dir = tempfile::tempdir().unwrap();
        let state = Parity070State::open(dir.path());
        let (hide_count, hides) = { let a = Arc::new(std::sync::atomic::AtomicUsize::new(0)); (Arc::clone(&a), a) };
        *state.hud_callback.lock().unwrap() = Some(Arc::new(move |p| if p.is_none() { hides.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }));
        let (live_id, stale_id, (tx, mut rx)) = (Uuid::new_v4(), Uuid::new_v4(), oneshot::channel());
        *state.active_prompt.lock().unwrap() = Some(PendingPermissionPrompt {
            prompt: ContextPermissionPrompt { prompt_id: live_id, app_id: Uuid::new_v4(), app_name: "Claude Code".into(), scope: ContextPermissionScope::ReadAiProfile, scope_title: "Read".into(), detail: "Test".into(), timeout_seconds: 25 },
            responder: Some(tx),
        });
        state.resolve_active_prompt(stale_id, deny_decision()).unwrap();
        assert!(hide_count.load(std::sync::atomic::Ordering::SeqCst) == 0 && rx.try_recv().is_err());
        state.deny_active_prompt();
        assert!(!rx.try_recv().expect("deny decision delivered").allowed);
    }
}
