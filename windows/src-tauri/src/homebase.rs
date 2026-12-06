//! Cross-platform Personal AI Homebase Tauri commands and live `CloakDoor` wiring.
//!
//! Bridges `cloak-core` (`PortableAIProfileStore`, `PrivateInboxStore`, `PermissionCenter`,
//! v2 `IntelligenceBundle` archives) and `cloak-door` (`ContextProvider`, `/v1/context/*`,
//! Streamable HTTP MCP `/v1/context/mcp`) directly into the Windows/Linux Tauri desktop shell.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use cloak_core::library_archive::{
    IntelligenceBundle, open_archive_bytes, save_archive, seal_intelligence_archive,
};
use cloak_core::{
    AIProfileCategory, AIProfileItem, AIProfileProvenance, AIProfileReviewState,
    AgentPermissionScope, ImportedConversation, LocalFolderRagIndex, LocalMemoryContents,
    LocalMemoryStore, NewPermissionGrant, PermissionAuditEvent, PermissionCenter,
    PermissionDuration, PermissionGrant, PortableAIProfile, PortableAIProfileStore,
    PrivacyShield, PrivacyShieldPolicy, PrivateInboxItem, PrivateInboxSource, PrivateInboxStore,
    RedactionMap, make_owner_only_dir, parse_conversation_export_json,
    write_owner_only_atomically,
};
use cloak_door::{DoorState, LocalContextSnapshot};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::contract::DoorStateDto;
use crate::{AppError, CloakRuntime, local_memory, recipes, sync_tray_and_emit};

/// Persisted owner-only preferences governing Portable AI Profile sharing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomebaseSettings {
    #[serde(default = "default_shared_categories")]
    pub shared_categories: Vec<AIProfileCategory>,
    #[serde(default)]
    pub share_profile_with_local_chat: bool,
}

fn default_shared_categories() -> Vec<AIProfileCategory> {
    AIProfileCategory::ALL.to_vec()
}

impl Default for HomebaseSettings {
    fn default() -> Self {
        Self {
            shared_categories: default_shared_categories(),
            share_profile_with_local_chat: false,
        }
    }
}

pub fn profile_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("ai-profile")
}

pub fn inbox_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("private-inbox")
}

pub fn permissions_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("permissions")
}

fn settings_path(data_dir: &Path) -> PathBuf {
    profile_dir(data_dir).join("settings.json")
}

pub fn load_settings(data_dir: &Path) -> HomebaseSettings {
    let Ok(bytes) = fs::read(settings_path(data_dir)) else {
        return HomebaseSettings::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_settings(data_dir: &Path, settings: &HomebaseSettings) -> Result<(), AppError> {
    let dir = profile_dir(data_dir);
    make_owner_only_dir(&dir).map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    write_owner_only_atomically(&settings_path(data_dir), &bytes)
        .map_err(|e| AppError::InvalidInput(e.to_string()))
}

/// Wires `PermissionCenter` and a live `ContextProvider` onto `CloakRuntime`'s `DoorState`
/// so every authenticated `/v1/context/*` and `/v1/context/mcp` call evaluates live local state.
pub fn wire_door_homebase(
    data_dir: PathBuf,
    door_state: &DoorState,
    rag_index: Arc<Mutex<LocalFolderRagIndex>>,
) {
    door_state.set_permission_center(PermissionCenter::open(permissions_dir(&data_dir)));

    let state_for_provider = door_state.clone();
    door_state.set_context_provider(Arc::new(move |app_id| {
        let cfg = state_for_provider.config();
        let settings = load_settings(&data_dir);
        let profile = PortableAIProfileStore::new(profile_dir(&data_dir)).load();
        let shared_profile_categories: HashSet<AIProfileCategory> =
            settings.shared_categories.into_iter().collect();

        let mem_snap = local_memory::snapshot_from_disk(&data_dir, &cfg);
        let memory = LocalMemoryContents {
            user: mem_snap.user_md,
            memory: mem_snap.memory_md,
        };

        let approved_folders: Vec<PathBuf> = rag_index
            .lock()
            .ok()
            .and_then(|idx| idx.list_folders().ok())
            .unwrap_or_default()
            .into_iter()
            .map(|f| PathBuf::from(f.path))
            .collect();

        let app_project_id = app_id.and_then(|id| {
            state_for_provider
                .list_apps()
                .into_iter()
                .find(|a| a.id == id)
                .and_then(|a| a.policy.project_id)
        });
        let target_project_id = app_project_id.or(cfg.active_project_id);
        let scoped_project = target_project_id.and_then(|pid| {
            cfg.project_profiles
                .iter()
                .find(|p| p.id == pid)
                .cloned()
        });

        LocalContextSnapshot {
            approved_folders,
            profile,
            shared_profile_categories,
            memory_enabled: cfg.local_use_memory,
            memory,
            scoped_project,
            rag_db_path: Some(data_dir.join("local-rag.sqlite3")),
            inbox_store: PrivateInboxStore::new(inbox_dir(&data_dir)),
        }
    }));
}

/// Optional Local-AI-only prompt block rendering approved, shared Portable AI Profile items.
/// Strictly never invoked on cloud routes.
pub fn build_local_profile_prefix(data_dir: &Path) -> Option<String> {
    let settings = load_settings(data_dir);
    if !settings.share_profile_with_local_chat {
        return None;
    }
    let profile = PortableAIProfileStore::new(profile_dir(data_dir)).load();
    let allowed: HashSet<AIProfileCategory> = settings.shared_categories.into_iter().collect();
    let approved: Vec<&AIProfileItem> = profile
        .items
        .iter()
        .filter(|i| {
            i.review_state == AIProfileReviewState::Approved
                && i.is_enabled
                && allowed.contains(&i.category)
        })
        .collect();
    if approved.is_empty() {
        return None;
    }
    Some(profile.export_markdown(&allowed))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSnapshotDto {
    pub profile: PortableAIProfile,
    pub shared_categories: Vec<AIProfileCategory>,
    pub share_profile_with_local_chat: bool,
    pub approved_count: usize,
    pub pending_count: usize,
    pub dismissed_count: usize,
    pub category_counts: BTreeMap<String, usize>,
}

fn build_profile_snapshot(data_dir: &Path) -> ProfileSnapshotDto {
    let profile = PortableAIProfileStore::new(profile_dir(data_dir)).load();
    let settings = load_settings(data_dir);
    let mut approved_count = 0usize;
    let mut pending_count = 0usize;
    let mut dismissed_count = 0usize;
    let mut category_counts: BTreeMap<String, usize> = BTreeMap::new();
    for cat in AIProfileCategory::ALL {
        category_counts.insert(cat.raw_key().to_string(), 0);
    }
    for item in &profile.items {
        match item.review_state {
            AIProfileReviewState::Approved => {
                approved_count += 1;
                *category_counts
                    .entry(item.category.raw_key().to_string())
                    .or_insert(0) += 1;
            }
            AIProfileReviewState::Pending => pending_count += 1,
            AIProfileReviewState::Dismissed => dismissed_count += 1,
        }
    }
    ProfileSnapshotDto {
        profile,
        shared_categories: settings.shared_categories,
        share_profile_with_local_chat: settings.share_profile_with_local_chat,
        approved_count,
        pending_count,
        dismissed_count,
        category_counts,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportConversationsResultDto {
    pub cancelled: bool,
    pub file_name: Option<String>,
    pub conversations_parsed: usize,
    pub candidates_staged: usize,
    pub duplicates_skipped: usize,
    pub secrets_redacted_conversations: usize,
    pub snapshot: ProfileSnapshotDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionsSnapshotDto {
    pub door_port: u16,
    pub door_open: bool,
    pub context_base_url: String,
    pub mcp_url: String,
    pub grants: Vec<PermissionGrant>,
    pub audit_log: Vec<PermissionAuditEvent>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantPermissionRequestDto {
    pub app_id: Uuid,
    pub scopes: Vec<AgentPermissionScope>,
    #[serde(default)]
    pub allowed_profile_categories: Vec<AIProfileCategory>,
    #[serde(default)]
    pub allowed_folders: Vec<String>,
    #[serde(default)]
    pub allowed_output_folder: Option<String>,
    #[serde(default)]
    pub inference_budget_micro_usd: Option<u64>,
    #[serde(default)]
    pub purpose: Option<String>,
    pub duration: PermissionDuration,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntelligenceExportResultDto {
    pub saved: bool,
    pub path: Option<String>,
    pub profile_items: usize,
    pub projects: usize,
    pub recipes: usize,
    pub inbox_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntelligenceRestoreResultDto {
    pub restored: bool,
    pub archive_version: u8,
    pub profile_items_restored: usize,
    pub memory_restored: bool,
    pub projects_restored: usize,
    pub recipes_restored: usize,
    pub inbox_items_restored: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallDemoResultDto {
    pub passed: bool,
    pub secret_blocked: bool,
    pub bytes_sent: usize,
    pub detected_secret_kinds: Vec<String>,
    pub masked_entity_count: usize,
    pub masked_outbound_prompt: String,
    pub restored_local_reply: String,
}

async fn run_blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| AppError::InvalidInput("Background Homebase work was interrupted.".into()))?
}

// ---------------------------------------------------------------------------
// Portable AI Profile Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn homebase_get_profile(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProfileSnapshotDto, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || Ok(build_profile_snapshot(&dir))).await
}

#[tauri::command]
pub async fn homebase_add_profile_item(
    category: AIProfileCategory,
    text: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProfileSnapshotDto, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Enter profile text before adding an item.".into(),
            ));
        }
        let secrets = PrivacyShield::detect_secrets(trimmed);
        if !secrets.is_empty() {
            let kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect();
            return Err(AppError::InvalidInput(format!(
                "Cloak refused to store a secret in AI Profile ({}).",
                kinds.join(", ")
            )));
        }
        let store = PortableAIProfileStore::new(profile_dir(&dir));
        store
            .add_manual_item(category, trimmed)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(build_profile_snapshot(&dir))
    })
    .await
}

#[tauri::command]
pub async fn homebase_set_profile_item_state(
    id: Uuid,
    review_state: AIProfileReviewState,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProfileSnapshotDto, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let store = PortableAIProfileStore::new(profile_dir(&dir));
        let changed = store
            .review_candidate(id, review_state)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        if !changed {
            return Err(AppError::InvalidInput("Profile item not found.".into()));
        }
        Ok(build_profile_snapshot(&dir))
    })
    .await
}

#[tauri::command]
pub async fn homebase_delete_profile_item(
    id: Uuid,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProfileSnapshotDto, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let store = PortableAIProfileStore::new(profile_dir(&dir));
        let mut profile = store.load();
        let before = profile.items.len();
        profile.items.retain(|i| i.id != id);
        if profile.items.len() == before {
            return Err(AppError::InvalidInput("Profile item not found.".into()));
        }
        store
            .save(&profile)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(build_profile_snapshot(&dir))
    })
    .await
}

#[tauri::command]
pub async fn homebase_update_profile_settings(
    shared_categories: Option<Vec<AIProfileCategory>>,
    share_profile_with_local_chat: Option<bool>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProfileSnapshotDto, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let mut settings = load_settings(&dir);
        if let Some(cats) = shared_categories {
            let mut deduped = Vec::new();
            for c in cats {
                if !deduped.contains(&c) {
                    deduped.push(c);
                }
            }
            settings.shared_categories = deduped;
        }
        if let Some(share) = share_profile_with_local_chat {
            settings.share_profile_with_local_chat = share;
        }
        save_settings(&dir, &settings)?;
        Ok(build_profile_snapshot(&dir))
    })
    .await
}

#[tauri::command]
pub async fn homebase_import_conversations_dialog(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ImportConversationsResultDto, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Import ChatGPT or Claude conversation export (JSON)")
            .add_filter("Conversation Export JSON", &["json"]);
        let Some(file_path) = dialog.blocking_pick_file() else {
            return Ok(ImportConversationsResultDto {
                cancelled: true,
                file_name: None,
                conversations_parsed: 0,
                candidates_staged: 0,
                duplicates_skipped: 0,
                secrets_redacted_conversations: 0,
                snapshot: build_profile_snapshot(&dir),
            });
        };
        let path = file_path
            .into_path()
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        import_conversations_from_path(&dir, &path)
    })
    .await
}

pub fn import_conversations_from_path(
    data_dir: &Path,
    path: &Path,
) -> Result<ImportConversationsResultDto, AppError> {
    const MAX_EXPORT_BYTES: u64 = 128 * 1024 * 1024;
    let meta = fs::metadata(path).map_err(|e| AppError::InvalidInput(e.to_string()))?;
    if meta.len() > MAX_EXPORT_BYTES {
        return Err(AppError::InvalidInput(
            "Conversation export exceeds the 128 MB local import limit.".into(),
        ));
    }
    let bytes = fs::read(path).map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let convs = parse_conversation_export_json(&bytes)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let secrets_redacted_conversations = convs
        .iter()
        .filter(|c| !c.detected_secret_kinds.is_empty())
        .count();
    let candidates = extract_candidates_from_conversations(&convs);
    let store = PortableAIProfileStore::new(profile_dir(data_dir));
    let (_, added, skipped) = store
        .stage_candidates(candidates)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    Ok(ImportConversationsResultDto {
        cancelled: false,
        file_name: path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string),
        conversations_parsed: convs.len(),
        candidates_staged: added,
        duplicates_skipped: skipped,
        secrets_redacted_conversations,
        snapshot: build_profile_snapshot(data_dir),
    })
}

/// Deterministic, secret-safe local candidate extraction from parsed ChatGPT/Claude
/// user messages, verifying each quote strictly inside a single admitted user message.
fn extract_candidates_from_conversations(convs: &[ImportedConversation]) -> Vec<AIProfileItem> {
    let mut out = Vec::new();
    for conv in convs {
        for raw_msg in &conv.user_messages {
            // Safety belt: never stage any candidate from a user message containing a raw secret.
            if !PrivacyShield::detect_secrets(raw_msg).is_empty() {
                continue;
            }
            for sentence in raw_msg.split(['\n', '.', '!', '?']) {
                let clean = sentence.trim();
                let len = clean.chars().count();
                if !(20..=280).contains(&len) {
                    continue;
                }
                let lower = clean.to_ascii_lowercase();
                let category = if lower.starts_with("always ")
                    || lower.starts_with("never ")
                    || lower.contains("please respond")
                    || lower.contains("keep answers")
                    || lower.contains("don't use")
                    || lower.contains("do not use")
                {
                    Some(AIProfileCategory::MyInstructions)
                } else if lower.contains("i'm building")
                    || lower.contains("i am building")
                    || lower.contains("working on ")
                    || lower.contains("my project")
                {
                    Some(AIProfileCategory::MyProjects)
                } else if lower.contains("i prefer ")
                    || lower.contains("i use ")
                    || lower.contains("my workflow")
                    || lower.contains("my stack")
                {
                    Some(AIProfileCategory::HowIWork)
                } else if lower.starts_with("i live ")
                    || lower.starts_with("i'm based ")
                    || lower.starts_with("i am based ")
                    || lower.starts_with("i work as ")
                {
                    Some(AIProfileCategory::AboutMe)
                } else if lower.contains("i learned ")
                    || lower.contains("key takeaway")
                    || lower.contains("note to self")
                {
                    Some(AIProfileCategory::WhatIveLearned)
                } else {
                    None
                };

                if let Some(cat) = category {
                    let quote = AIProfileItem::clamp_quote(clean);
                    // Strict single-user-message provenance check.
                    if !raw_msg.contains(quote.as_str()) {
                        continue;
                    }
                    let mut flags = Vec::new();
                    if !conv.detected_secret_kinds.is_empty() {
                        flags.push("Source conversation contained redacted secrets".to_string());
                    }
                    out.push(AIProfileItem::new(
                        cat,
                        AIProfileItem::clamp_text(clean),
                        AIProfileReviewState::Pending,
                        AIProfileProvenance {
                            kind: conv.provider,
                            source_title: Some(conv.title.clone()),
                            source_date: None,
                            quote: Some(quote),
                            flags,
                        },
                    ));
                    if out.len() >= 100 {
                        return out;
                    }
                }
            }
        }
    }
    out
}

#[tauri::command]
pub async fn homebase_export_profile_markdown(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<String, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let profile = PortableAIProfileStore::new(profile_dir(&dir)).load();
        let all_cats: HashSet<AIProfileCategory> = AIProfileCategory::ALL.into_iter().collect();
        Ok(profile.export_markdown(&all_cats))
    })
    .await
}

// ---------------------------------------------------------------------------
// Private Inbox Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn homebase_list_inbox(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PrivateInboxItem>, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || Ok(PrivateInboxStore::new(inbox_dir(&dir)).load_all())).await
}

#[tauri::command]
pub async fn homebase_capture_inbox_note(
    title: Option<String>,
    body: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PrivateInboxItem>, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let store = PrivateInboxStore::new(inbox_dir(&dir));
        store
            .capture(
                title.as_deref().unwrap_or(""),
                &body,
                PrivateInboxSource::Note,
                None,
                None,
            )
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(store.load_all())
    })
    .await
}

#[tauri::command]
pub async fn homebase_capture_inbox_file_dialog(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Option<Vec<PrivateInboxItem>>, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Import text file into Private Inbox")
            .add_filter("Text & Markdown", &["txt", "md", "markdown", "json", "csv", "log"]);
        let Some(file_path) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let path = file_path
            .into_path()
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        let store = PrivateInboxStore::new(inbox_dir(&dir));
        store
            .capture_file(&path)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(Some(store.load_all()))
    })
    .await
}

#[tauri::command]
pub async fn homebase_triage_inbox_to_profile(
    id: Uuid,
    category: AIProfileCategory,
    text: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PrivateInboxItem>, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let store = PrivateInboxStore::new(inbox_dir(&dir));
        let item = store
            .load_all()
            .into_iter()
            .find(|i| i.id == id)
            .ok_or_else(|| AppError::InvalidInput("Private Inbox item not found.".into()))?;
        let candidate_text = text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(item.body.as_str());
        let secrets = PrivacyShield::detect_secrets(candidate_text);
        if !secrets.is_empty() {
            let kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect();
            return Err(AppError::InvalidInput(format!(
                "Cloak refused to stage a secret into AI Profile ({}).",
                kinds.join(", ")
            )));
        }
        let profile_store = PortableAIProfileStore::new(profile_dir(&dir));
        store
            .stage_in_profile_review_queue(&item, category, candidate_text, &profile_store)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(store.load_all())
    })
    .await
}

#[tauri::command]
pub async fn homebase_triage_inbox_to_memory(
    id: Uuid,
    note_line: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PrivateInboxItem>, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let store = PrivateInboxStore::new(inbox_dir(&dir));
        let item = store
            .load_all()
            .into_iter()
            .find(|i| i.id == id)
            .ok_or_else(|| AppError::InvalidInput("Private Inbox item not found.".into()))?;
        let line = note_line
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(item.body.as_str());
        let mem_store = LocalMemoryStore::new(local_memory::memories_dir(&dir));
        store
            .append_to_memory(&item, line, &mem_store)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(store.load_all())
    })
    .await
}

#[tauri::command]
pub async fn homebase_triage_inbox_to_library(
    id: Uuid,
    folder_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PrivateInboxItem>, AppError> {
    let dir = runtime.data_dir.clone();
    let rag = runtime.rag_index.clone();
    run_blocking(move || {
        let store = PrivateInboxStore::new(inbox_dir(&dir));
        let item = store
            .load_all()
            .into_iter()
            .find(|i| i.id == id)
            .ok_or_else(|| AppError::InvalidInput("Private Inbox item not found.".into()))?;

        let (target_path, approved_folders) = {
            let db = rag
                .lock()
                .map_err(|_| AppError::InvalidInput("The Library is unavailable.".into()))?;
            let folders = db
                .list_folders()
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            let target = folders
                .iter()
                .find(|f| f.id == folder_id)
                .map(|f| PathBuf::from(&f.path))
                .ok_or_else(|| AppError::InvalidInput("Choose an approved Library folder.".into()))?;
            let approved: Vec<PathBuf> = folders.into_iter().map(|f| PathBuf::from(f.path)).collect();
            (target, approved)
        };

        store
            .save_to_approved_library_folder(&item, &target_path, &approved_folders)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;

        if let Ok(mut db) = rag.lock() {
            let _ = db.reindex_folder(&folder_id);
        }
        Ok(store.load_all())
    })
    .await
}

#[tauri::command]
pub async fn homebase_delete_inbox_item(
    id: Uuid,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PrivateInboxItem>, AppError> {
    let dir = runtime.data_dir.clone();
    run_blocking(move || {
        let store = PrivateInboxStore::new(inbox_dir(&dir));
        let mut items = store.load_all();
        let before = items.len();
        items.retain(|i| i.id != id);
        if items.len() == before {
            return Err(AppError::InvalidInput("Private Inbox item not found.".into()));
        }
        store
            .replace_all(items)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(store.load_all())
    })
    .await
}

// ---------------------------------------------------------------------------
// Personal Permission Center & Context API Commands
// ---------------------------------------------------------------------------

fn build_permissions_snapshot(runtime: &CloakRuntime) -> PermissionsSnapshotDto {
    let port = runtime.door_state.config().door_port;
    let door_open = matches!(
        runtime.door.lock().map(|d| *d).unwrap_or(DoorStateDto::Closed),
        DoorStateDto::Open { .. }
    );
    let grants = runtime.door_state.active_permissions();
    let audit_log = runtime.door_state.permission_audit_log();
    PermissionsSnapshotDto {
        door_port: port,
        door_open,
        context_base_url: format!("http://127.0.0.1:{port}/v1/context"),
        mcp_url: format!("http://127.0.0.1:{port}/v1/context/mcp"),
        grants,
        audit_log,
    }
}

#[tauri::command]
pub async fn homebase_get_permissions(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PermissionsSnapshotDto, AppError> {
    Ok(build_permissions_snapshot(&runtime))
}

#[tauri::command]
pub async fn homebase_grant_permission(
    request: GrantPermissionRequestDto,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PermissionsSnapshotDto, AppError> {
    let app = runtime
        .door_state
        .list_apps()
        .into_iter()
        .find(|a| a.id == request.app_id)
        .ok_or_else(|| {
            AppError::InvalidInput(
                "Choose an existing Connected App before issuing a permission grant.".into(),
            )
        })?;

    if request.scopes.iter().any(|s| s.is_hard_blocked()) {
        return Err(AppError::InvalidInput(
            "Private financial information and external publication are hard-blocked and cannot be granted."
                .into(),
        ));
    }
    let scopes: HashSet<AgentPermissionScope> = request.scopes.into_iter().collect();
    if scopes.is_empty() {
        return Err(AppError::InvalidInput(
            "Select at least one permission scope to grant.".into(),
        ));
    }

    let allowed_profile_categories: HashSet<AIProfileCategory> =
        if request.allowed_profile_categories.is_empty() {
            AIProfileCategory::ALL.into_iter().collect()
        } else {
            request.allowed_profile_categories.into_iter().collect()
        };

    let spec = NewPermissionGrant {
        app_id: app.id,
        app_name: app.name,
        scopes,
        allowed_profile_categories,
        allowed_folders: request.allowed_folders,
        allowed_output_folder: request
            .allowed_output_folder
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        inference_budget_micro_usd: request.inference_budget_micro_usd.filter(|&v| v > 0),
        purpose: request.purpose,
        duration: request.duration,
    };

    runtime.door_state.grant_permission(spec);

    Ok(build_permissions_snapshot(&runtime))
}

#[tauri::command]
pub async fn homebase_revoke_permission(
    grant_id: Uuid,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PermissionsSnapshotDto, AppError> {
    let revoked = runtime.door_state.revoke_permission(grant_id);
    if !revoked {
        return Err(AppError::InvalidInput(
            "Permission grant not found or already revoked.".into(),
        ));
    }
    Ok(build_permissions_snapshot(&runtime))
}

// ---------------------------------------------------------------------------
// Encrypted v2 `.cloaklibrary` Intelligence Backup & Restore
// ---------------------------------------------------------------------------

pub fn export_intelligence_to_path(
    runtime: &CloakRuntime,
    dest: &Path,
    password: &str,
    include_inbox: bool,
) -> Result<IntelligenceExportResultDto, AppError> {
    let cfg = runtime.door_state.config();
    let profile = PortableAIProfileStore::new(profile_dir(&runtime.data_dir)).load();
    let mem = local_memory::snapshot_from_disk(&runtime.data_dir, &cfg);
    let saved_recipes = recipes::list_all(&runtime.data_dir).unwrap_or_default();
    let recipe_values: Vec<serde_json::Value> = saved_recipes
        .iter()
        .filter_map(|r| serde_json::to_value(r).ok())
        .collect();
    let inbox_items = if include_inbox {
        Some(PrivateInboxStore::new(inbox_dir(&runtime.data_dir)).load_all())
    } else {
        None
    };

    let inbox_count = inbox_items.as_ref().map_or(0, Vec::len);
    let bundle = IntelligenceBundle {
        profile: profile.clone(),
        user_memory: mem.user_md,
        notes_memory: mem.memory_md,
        projects: cfg.project_profiles.clone(),
        recipes: recipe_values,
        inbox_items,
        exported_at: Utc::now(),
    };

    let bytes = seal_intelligence_archive(&bundle, None, password)
        .map_err(AppError::InvalidInput)?;
    save_archive(dest, &bytes).map_err(AppError::InvalidInput)?;

    Ok(IntelligenceExportResultDto {
        saved: true,
        path: Some(dest.to_string_lossy().to_string()),
        profile_items: profile.items.len(),
        projects: bundle.projects.len(),
        recipes: bundle.recipes.len(),
        inbox_items: inbox_count,
    })
}

pub fn restore_intelligence_from_path(
    runtime: &CloakRuntime,
    src: &Path,
    password: &str,
    merge_profile: bool,
) -> Result<IntelligenceRestoreResultDto, AppError> {
    let bytes = fs::read(src).map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let opened = open_archive_bytes(&bytes, password).map_err(AppError::InvalidInput)?;
    let Some(bundle) = opened.intelligence else {
        return Err(AppError::InvalidInput(
            "This is a v1 folder-only archive. Use Library → Restore collection to unpack it."
                .into(),
        ));
    };

    // 1. Portable AI Profile
    let profile_store = PortableAIProfileStore::new(profile_dir(&runtime.data_dir));
    let profile_items_restored = if merge_profile {
        let mut current = profile_store.load();
        let existing_ids: HashSet<Uuid> = current.items.iter().map(|i| i.id).collect();
        let mut added = 0usize;
        for item in bundle.profile.items {
            if !existing_ids.contains(&item.id) {
                current.items.push(item);
                added += 1;
            }
        }
        profile_store
            .save(&current)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        added
    } else {
        let count = bundle.profile.items.len();
        profile_store
            .save(&bundle.profile)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        count
    };

    // 2. Local Memory (`USER.md` & `MEMORY.md`)
    let memory_restored = !bundle.user_memory.trim().is_empty()
        || !bundle.notes_memory.trim().is_empty();
    if memory_restored {
        let mem_store = LocalMemoryStore::new(local_memory::memories_dir(&runtime.data_dir));
        mem_store
            .save(&LocalMemoryContents {
                user: bundle.user_memory,
                memory: bundle.notes_memory,
            })
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    }

    // 3. Projects (dedup by ID)
    let mut projects_restored = 0usize;
    if !bundle.projects.is_empty() {
        let updated = runtime.door_state.update_config(|cfg| {
            let existing: HashSet<Uuid> = cfg.project_profiles.iter().map(|p| p.id).collect();
            for proj in &bundle.projects {
                if !existing.contains(&proj.id) {
                    cfg.project_profiles.push(proj.clone());
                    projects_restored += 1;
                }
            }
        });
        runtime.save_config_and_sync(&updated)?;
    }

    // 4. Recipes (merge any valid Windows Recipe entries)
    let mut recipes_restored = 0usize;
    for raw in &bundle.recipes {
        if let Ok(recipe) = serde_json::from_value::<recipes::Recipe>(raw.clone())
            && recipes::merge_if_absent(&runtime.data_dir, recipe).unwrap_or(false)
        {
            recipes_restored += 1;
        }
    }

    // 5. Optional Private Inbox captures (merge by ID)
    let mut inbox_items_restored = 0usize;
    if let Some(incoming_inbox) = bundle.inbox_items {
        let inbox_store = PrivateInboxStore::new(inbox_dir(&runtime.data_dir));
        let mut existing = inbox_store.load_all();
        let existing_ids: HashSet<Uuid> = existing.iter().map(|i| i.id).collect();
        for item in incoming_inbox {
            if !existing_ids.contains(&item.id) {
                existing.push(item);
                inbox_items_restored += 1;
            }
        }
        inbox_store
            .replace_all(existing)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    }

    Ok(IntelligenceRestoreResultDto {
        restored: true,
        archive_version: opened.version,
        profile_items_restored,
        memory_restored,
        projects_restored,
        recipes_restored,
        inbox_items_restored,
    })
}

#[tauri::command]
pub async fn homebase_export_intelligence_backup(
    app: AppHandle,
    password: String,
    include_inbox: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<IntelligenceExportResultDto, AppError> {
    let rt = runtime.inner().clone();
    run_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Export encrypted intelligence backup (v2)")
            .set_file_name("Cloak-Intelligence.cloaklibrary")
            .add_filter("Cloak Intelligence Archive", &["cloaklibrary"]);
        let Some(dest) = dialog.blocking_save_file() else {
            return Ok(IntelligenceExportResultDto {
                saved: false,
                path: None,
                profile_items: 0,
                projects: 0,
                recipes: 0,
                inbox_items: 0,
            });
        };
        let path = dest
            .into_path()
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        export_intelligence_to_path(&rt, &path, &password, include_inbox)
    })
    .await
}

#[tauri::command]
pub async fn homebase_restore_intelligence_backup(
    app: AppHandle,
    password: String,
    merge_profile: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<IntelligenceRestoreResultDto, AppError> {
    let rt = runtime.inner().clone();
    let app_for_emit = app.clone();
    let res = run_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Restore encrypted intelligence backup (.cloaklibrary)")
            .add_filter("Cloak Intelligence Archive", &["cloaklibrary"]);
        let Some(src) = dialog.blocking_pick_file() else {
            return Ok(IntelligenceRestoreResultDto {
                restored: false,
                archive_version: 0,
                profile_items_restored: 0,
                memory_restored: false,
                projects_restored: 0,
                recipes_restored: 0,
                inbox_items_restored: 0,
            });
        };
        let path = src
            .into_path()
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        restore_intelligence_from_path(&rt, &path, &password, merge_profile)
    })
    .await?;
    if res.restored {
        let snapshot = runtime.snapshot();
        sync_tray_and_emit(&app_for_emit, &snapshot);
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// Zero-Network Firewall Verification (Demo 03)
// ---------------------------------------------------------------------------

pub fn execute_firewall_demo() -> FirewallDemoResultDto {
    let synthetic_stripe = ["sk_live_", "DEMO9876543210ABCDEF123456"].concat();
    let synthetic_aws = ["AKIA", "DEMO1234567890AB"].concat();
    let leaky = format!(
        "Summarize my contract. Key: {synthetic_stripe} and AWS {synthetic_aws}"
    );
    let leaky_payload = serde_json::to_vec(&serde_json::json!({
        "model": "qwen/qwen3-coder",
        "messages": [{ "role": "user", "content": leaky }]
    }))
    .unwrap_or_default();

    let detected_secret_kinds: Vec<String> = PrivacyShield::detect_secrets(&leaky)
        .into_iter()
        .map(|s| s.kind)
        .collect();
    let policy = PrivacyShieldPolicy {
        block_secrets: true,
        mask_entities: true,
        neural_pii: false,
        private_terms: vec!["Northstar Holdings".to_string()],
        ..PrivacyShieldPolicy::default()
    };
    let mut leak_map = RedactionMap::new();
    let secret_blocked =
        PrivacyShield::protect_request_json(&leaky_payload, &mut leak_map, &policy).is_err();

    let original = "Email alex.mercer@northstar.example with /Users/alex/northstar-contracts/lease.md about the Northstar Holdings renewal.";
    let clean_payload = serde_json::to_vec(&serde_json::json!({
        "model": "qwen/qwen3-coder",
        "messages": [{ "role": "user", "content": original }]
    }))
    .unwrap_or_default();
    let mut mask_map = RedactionMap::new();
    let (masked_outbound_prompt, masked_entity_count) =
        match PrivacyShield::protect_request_json(&clean_payload, &mut mask_map, &policy) {
            Ok(protected) => {
                let content = serde_json::from_slice::<serde_json::Value>(&protected.data)
                    .ok()
                    .and_then(|v| {
                        v["messages"][0]["content"]
                            .as_str()
                            .map(ToString::to_string)
                    })
                    .unwrap_or_else(|| original.to_string());
                (content, protected.masked_count)
            }
            Err(_) => (original.to_string(), 0),
        };
    let restored_local_reply =
        mask_map.restore(&format!("Drafted reply referencing: {masked_outbound_prompt}"));
    let passed = secret_blocked
        && !detected_secret_kinds.is_empty()
        && masked_entity_count >= 3
        && !masked_outbound_prompt.contains("alex.mercer@northstar.example")
        && restored_local_reply.contains("alex.mercer@northstar.example");

    FirewallDemoResultDto {
        passed,
        secret_blocked,
        bytes_sent: 0,
        detected_secret_kinds,
        masked_entity_count,
        masked_outbound_prompt,
        restored_local_reply,
    }
}

#[tauri::command]
pub async fn homebase_run_firewall_demo() -> Result<FirewallDemoResultDto, AppError> {
    Ok(execute_firewall_demo())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{ProjectProfile, ProjectRoutePreference};
    use cloak_door::DoorServer;

    #[tokio::test]
    async fn runtime_wires_live_context_api_permissions_and_v2_backup() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("cloak-data");
        let home_dir = dir.path().join("home");
        let docs_dir = dir.path().join("contracts");
        fs::create_dir_all(&home_dir).unwrap();
        fs::create_dir_all(&docs_dir).unwrap();
        fs::write(
            docs_dir.join("msa.md"),
            "# Master Services Agreement\nRenewal requires 45 days written notice.\n",
        )
        .unwrap();

        let runtime = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
        let added = runtime
            .add_rag_folder_internal(docs_dir.to_str().unwrap())
            .unwrap();
        assert!(!added.id.is_empty());

        // Add an approved AI Profile item and a Private Inbox note.
        let profile_store = PortableAIProfileStore::new(profile_dir(&data_dir));
        profile_store
            .add_manual_item(
                AIProfileCategory::HowIWork,
                "Prefers concise Rust and TypeScript diffs.",
            )
            .unwrap();
        let inbox_store = PrivateInboxStore::new(inbox_dir(&data_dir));
        let note = inbox_store
            .capture(
                "Q4 checklist",
                "Verify Windows Tauri Homebase parity before release.",
                PrivateInboxSource::Note,
                None,
                None,
            )
            .unwrap();
        assert_eq!(inbox_store.load_all().len(), 1);
        inbox_store
            .stage_in_profile_review_queue(
                &note,
                AIProfileCategory::MyProjects,
                "Shipping Windows Tauri Homebase UI parity.",
                &profile_store,
            )
            .unwrap();

        // Bind a live DoorServer backed by CloakRuntime's DoorState.
        let created = runtime.door_state.create_app("Claude Code");
        let app_id = created.app.id;
        let api_key = created.one_time_api_key;
        let server = DoorServer::bind(runtime.door_state.clone(), 0)
            .await
            .unwrap();
        let base = server.base_url();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Before grant: profile is denied (403 permission_denied).
        let denied = client
            .get(format!("{base}/v1/context/profile"))
            .header("authorization", format!("Bearer {api_key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), 403);

        // Grant ReadAIProfile + WriteDrafts via PermissionCenter.
        runtime.door_state.grant_permission(NewPermissionGrant::new(
            app_id,
            "Claude Code",
            [
                AgentPermissionScope::ReadAIProfile,
                AgentPermissionScope::WriteDrafts,
            ],
            PermissionDuration::OneHour,
        ));

        // Now profile returns ONLY approved items (pending inbox candidate stays hidden).
        let ok_prof: serde_json::Value = client
            .get(format!("{base}/v1/context/profile"))
            .header("authorization", format!("Bearer {api_key}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ok_prof["items"].as_array().unwrap().len(), 1);
        assert!(
            ok_prof["items"][0]["text"]
                .as_str()
                .unwrap()
                .contains("concise Rust")
        );

        // Write draft into Private Inbox via Context API.
        let draft_resp = client
            .post(format!("{base}/v1/context/drafts"))
            .header("authorization", format!("Bearer {api_key}"))
            .json(&serde_json::json!({
                "title": "Weekly Status",
                "content": "Windows Homebase UI wired and verified.",
                "destination": "inbox"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(draft_resp.status(), 200);
        assert_eq!(inbox_store.load_all().len(), 2);

        server.shutdown().await;

        // v2 Intelligence Backup export + restore into a brand-new CloakRuntime.
        let proj = ProjectProfile {
            id: Uuid::new_v4(),
            name: "Windows Homebase".into(),
            approved_folders: vec![docs_dir.to_string_lossy().to_string()],
            private_terms: "Northstar".into(),
            route: ProjectRoutePreference::Local,
            door_model_override: String::new(),
            local_notes: "Keep everything owner-only.".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let updated_cfg = runtime.door_state.update_config(|cfg| {
            cfg.project_profiles.push(proj.clone());
        });
        runtime.save_config_and_sync(&updated_cfg).unwrap();

        let archive_path = dir.path().join("backup.cloaklibrary");
        let exported = export_intelligence_to_path(
            &runtime,
            &archive_path,
            "correct-horse-battery-staple",
            true,
        )
        .unwrap();
        assert!(exported.saved);
        assert_eq!(exported.profile_items, 2);
        assert_eq!(exported.projects, 1);
        assert_eq!(exported.inbox_items, 2);

        let restore_dir = dir.path().join("cloak-restored");
        let restored_rt = CloakRuntime::open_in_dir(restore_dir.clone(), home_dir);
        let restored = restore_intelligence_from_path(
            &restored_rt,
            &archive_path,
            "correct-horse-battery-staple",
            false,
        )
        .unwrap();
        assert!(restored.restored);
        assert_eq!(restored.archive_version, 2);
        assert_eq!(restored.profile_items_restored, 2);
        assert_eq!(restored.projects_restored, 1);
        assert_eq!(restored.inbox_items_restored, 2);

        // Firewall Demo 03 zero-network check passes.
        let demo = execute_firewall_demo();
        assert!(demo.passed);
        assert!(demo.secret_blocked);
        assert_eq!(demo.bytes_sent, 0);
        assert!(demo.masked_entity_count >= 3);
    }
}
