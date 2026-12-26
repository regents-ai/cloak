//! Full encrypted `.cloaklibrary` v1/v2 backup export, read-only inspect & selective restore (#3).
//!
//! Wrong passphrases and malformed archives fail before any disk mutation or snapshot capture.
//! Restores automatically save a pre-restore Knowledge Snapshot checkpoint and write atomically
//! through the existing domain owners.

mod codec;
mod restore;

use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::ai_profile::AiProfileStore;
use cloak_core::library_archive::{
    Collection, IntelligenceBundle, decode_archive_plaintext, encode_intelligence_v2_json,
    open_raw_envelope, save_archive, seal_raw_envelope,
};
use cloak_core::private_inbox::PrivateInboxStore;
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::storage::reject_symlink_path;
use cloak_preferences::PreferencesDocument;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::host_fs_ops::{
    inspect_approved_folder_safe, paths_refer_to_same_dir, reject_windows_reparse_points,
};
use crate::domains::knowledge_snapshots::profile_codec::{
    is_fresh_preferences_doc, preferences_doc_to_ai_profile,
};
use crate::domains::knowledge_snapshots::storage_io::read_memory_pair_readonly;
use crate::domains::kv_cache::{BUILTIN_RENEWAL_RECIPE_ID, list_document_recipes_readonly};
use crate::domains::workspace_agent::open_grant_root;
use crate::domains::workspace_agent::project_commit::ProjectRoot;
use crate::service::DesktopService;

use self::codec::{
    append_dismissed_items_for_mac, collect_recipes, extract_raw_v2_active_project,
    extract_raw_v2_profile, prefs_status_counts, read_archive_bytes_verified,
};

fn verify_active_export_grant(
    svc: &DesktopService,
    grant_id: &str,
    grant_gen: u64,
    root: &ProjectRoot,
) -> Result<(), String> {
    let still_active = svc
        .workspace_agent_snapshot()
        .grants
        .iter()
        .any(|g| g.id == grant_id && g.generation == grant_gen && !g.revoked);
    if !still_active {
        return Err("Selected folder is no longer approved for export.".into());
    }
    root.root()?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveRestorePreview {
    pub archive_path: PathBuf,
    pub archive_sha256: String,
    pub version: u8,
    pub exported_at: Option<String>,
    pub has_collection: bool,
    pub collection_file_count: usize,
    pub collection_bytes: usize,
    pub has_intelligence: bool,
    pub profile_approved_count: usize,
    pub profile_pending_count: usize,
    pub profile_disabled_count: usize,
    #[serde(default)]
    pub profile_dismissed_count: usize,
    pub has_user_memory: bool,
    pub user_memory_chars: usize,
    pub has_notes_memory: bool,
    pub notes_memory_chars: usize,
    pub project_count: usize,
    pub project_names: Vec<String>,
    #[serde(default)]
    pub active_project_name: Option<String>,
    pub recipe_count: usize,
    pub recipe_titles: Vec<String>,
    pub has_inbox: bool,
    pub inbox_count: usize,
}

impl ArchiveRestorePreview {
    pub fn profile_total(&self) -> usize {
        self.profile_approved_count
            + self.profile_pending_count
            + self.profile_disabled_count
            + self.profile_dismissed_count
    }

    pub fn has_memory(&self) -> bool {
        self.has_user_memory || self.has_notes_memory
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchiveRestoreSelection {
    pub restore_profile: bool,
    pub restore_inbox: bool,
    pub restore_memory: bool,
    pub restore_projects: bool,
    pub restore_recipes: bool,
    pub restore_collection: bool,
    pub collection_parent_dir: Option<PathBuf>,
    pub expected_archive_sha256: Option<String>,
}

impl ArchiveRestoreSelection {
    pub fn from_preview(preview: &ArchiveRestorePreview) -> Self {
        Self {
            restore_profile: preview.profile_total() > 0,
            restore_inbox: preview.has_inbox && preview.inbox_count > 0,
            restore_memory: preview.has_memory(),
            restore_projects: preview.project_count > 0,
            restore_recipes: preview.recipe_count > 0,
            restore_collection: preview.has_collection,
            collection_parent_dir: None,
            expected_archive_sha256: Some(preview.archive_sha256.clone()),
        }
    }

    pub fn any_intelligence_selected(&self) -> bool {
        self.restore_profile
            || self.restore_inbox
            || self.restore_memory
            || self.restore_projects
            || self.restore_recipes
    }

    pub fn any_selected(&self) -> bool {
        self.any_intelligence_selected() || self.restore_collection
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveRestoreOutcome {
    pub summary: String,
    pub restored_folder: Option<PathBuf>,
    pub safety_snapshot_id: Option<Uuid>,
    pub restored_profile: bool,
    pub restored_inbox: bool,
    pub restored_memory: bool,
    pub restored_projects: bool,
    pub restored_recipes: bool,
}

impl DesktopService {
    /// Strictly read-only inspection of a `.cloaklibrary` v1 or v2 archive.
    /// Wrong passphrases fail immediately with zero writes to disk.
    pub fn inspect_library_archive(
        &self,
        archive_path: &Path,
        passphrase: &str,
    ) -> Result<ArchiveRestorePreview, String> {
        if passphrase.is_empty() {
            return Err("Enter the archive passphrase first.".into());
        }
        let (bytes, archive_sha256) = read_archive_bytes_verified(archive_path)?;
        let (version, plaintext) = open_raw_envelope(&bytes, passphrase)?;
        let opened = decode_archive_plaintext(version, &plaintext)?;
        let (has_collection, collection_file_count, collection_bytes) = match &opened.collection {
            Some(c) => (true, c.file_count(), c.total_bytes()),
            None => (false, 0, 0),
        };
        let Some(intel) = opened.intelligence else {
            return Ok(ArchiveRestorePreview {
                archive_path: archive_path.to_path_buf(),
                archive_sha256,
                version: opened.version,
                has_collection,
                collection_file_count,
                collection_bytes,
                ..Default::default()
            });
        };
        let raw_root: Option<Value> = serde_json::from_slice(&plaintext).ok();
        let raw_intel = raw_root.as_ref().and_then(|v| v.get("intelligence"));
        let preview_prefs = extract_raw_v2_profile(raw_intel, &PreferencesDocument::default())?;
        let (
            profile_approved_count,
            profile_pending_count,
            profile_disabled_count,
            profile_dismissed_count,
        ) = prefs_status_counts(&preview_prefs);
        let parsed_recipes = collect_recipes(&intel.recipes, false)?;
        let active_project_name = extract_raw_v2_active_project(raw_intel)
            .flatten()
            .and_then(|aid| intel.projects.iter().find(|p| p.id == aid))
            .map(|p| p.name.clone());
        let user_chars = intel.user_memory.trim().chars().count();
        let notes_chars = intel.notes_memory.trim().chars().count();
        let (has_inbox, inbox_count) = match &intel.inbox_items {
            Some(items) => (true, items.len()),
            None => (false, 0),
        };
        Ok(ArchiveRestorePreview {
            archive_path: archive_path.to_path_buf(),
            archive_sha256,
            version: opened.version,
            exported_at: Some(intel.exported_at.format("%Y-%m-%d %H:%M UTC").to_string()),
            has_collection,
            collection_file_count,
            collection_bytes,
            has_intelligence: true,
            profile_approved_count,
            profile_pending_count,
            profile_disabled_count,
            profile_dismissed_count,
            has_user_memory: user_chars > 0,
            user_memory_chars: user_chars,
            has_notes_memory: notes_chars > 0,
            notes_memory_chars: notes_chars,
            project_count: intel.projects.len(),
            project_names: intel.projects.iter().map(|p| p.name.clone()).collect(),
            active_project_name,
            recipe_count: parsed_recipes.len(),
            recipe_titles: parsed_recipes.iter().map(|r| r.title.clone()).collect(),
            has_inbox,
            inbox_count,
        })
    }

    pub fn export_full_library_archive(
        &self,
        dest_path: &Path,
        passphrase: &str,
        include_folder: Option<&Path>,
    ) -> Result<String, String> {
        let (expected_gen, data_dir) =
            self.guard_writable_library_session("exporting an encrypted backup")?;
        reject_symlink_path(dest_path)
            .map_err(|e| format!("Refusing unsafe export destination: {e}"))?;
        reject_windows_reparse_points(dest_path, "Choose a regular destination file.")?;

        let prefs = self.preferences_snapshot();
        let fresh_ledger = is_fresh_preferences_doc(&prefs);
        let mut profile = preferences_doc_to_ai_profile(&prefs);
        if fresh_ledger && profile.entries.is_empty() {
            let file_store = AiProfileStore::open(&data_dir);
            if !file_store.is_corrupted() {
                let on_disk = file_store.snapshot();
                if !on_disk.entries.is_empty() {
                    profile = on_disk;
                }
            }
        }
        let (user_memory, notes_memory) =
            read_memory_pair_readonly(&data_dir, self.hermes_memory_sync())?;
        let saved_projects = self.read_projects_checked(&data_dir)?;
        let projects = saved_projects.projects;
        let active_project_id = saved_projects.active_project_id;
        let recipes: Vec<Value> = list_document_recipes_readonly(&data_dir)?
            .into_iter()
            .filter(|r| !r.built_in && r.id != BUILTIN_RENEWAL_RECIPE_ID)
            .map(|r| json!({ "title": r.title, "phrases": r.phrases }))
            .collect();
        let inbox_store = PrivateInboxStore::open(&data_dir);
        if inbox_store.is_corrupted() {
            return Err(format!(
                "Private Inbox is unreadable ({}); repair it before exporting.",
                inbox_store.corrupt_reason().unwrap_or("corrupt items.json")
            ));
        }
        let inbox_list = inbox_store.list();
        let inbox_items = (!inbox_list.is_empty()).then_some(inbox_list);

        // Require an active unrevoked folder grant (never historical project folder strings)
        // and verify folder identity before indexing, after indexing, and before saving.
        let (collection, verified_grant) = if let Some(folder) = include_folder {
            let canon = inspect_approved_folder_safe(folder)?;
            let grant = self
                .workspace_agent_snapshot()
                .grants
                .into_iter()
                .find(|g| !g.revoked && paths_refer_to_same_dir(&g.root_path, &canon))
                .ok_or("Selected folder is no longer approved for export.")?;
            let root = open_grant_root(&grant)?;
            if !paths_refer_to_same_dir(&root.path, &canon) {
                return Err("Selected folder changed before export could begin.".into());
            }
            let mut idx = LocalFolderRagIndex::in_memory()
                .map_err(|e| format!("Could not index folder for export: {e}"))?;
            let summary = idx
                .add_and_index_folder(&root.path)
                .map_err(|e| format!("Could not index folder for export: {e}"))?;
            let col = Collection::from_folder(&mut idx, &summary.id)?;
            verify_active_export_grant(self, &grant.id, grant.generation, &root)?;
            (Some(col), Some((grant.id, grant.generation, root)))
        } else {
            (None, None)
        };

        let bundle_empty = profile.entries.is_empty()
            && fresh_ledger
            && user_memory.trim().is_empty()
            && notes_memory.trim().is_empty()
            && projects.is_empty()
            && recipes.is_empty()
            && inbox_items.is_none();
        if bundle_empty && collection.is_none() {
            return Err(
                "Nothing to export yet: add profile items, memory, inbox notes, projects, recipes, \
                 or include an approved folder."
                    .into(),
            );
        }

        let bundle = IntelligenceBundle {
            profile,
            user_memory,
            notes_memory,
            projects,
            recipes,
            inbox_items,
            exported_at: Utc::now(),
        };
        let mut payload = encode_intelligence_v2_json(&bundle, collection);
        if let Some(intel_obj) = payload.get_mut("intelligence") {
            append_dismissed_items_for_mac(intel_obj, &prefs);
            if let Some(map) = intel_obj.as_object_mut() {
                map.insert(
                    "activeProjectId".into(),
                    match active_project_id {
                        Some(id) => Value::String(id.to_string()),
                        None => Value::Null,
                    },
                );
                if !fresh_ledger {
                    map.insert(
                        "preferencesDocument".into(),
                        serde_json::to_value(&prefs)
                            .map_err(|e| format!("Could not encode preferences for backup: {e}"))?,
                    );
                }
            }
        }
        let plain_bytes = serde_json::to_vec(&payload)
            .map_err(|e| format!("Could not encode backup payload: {e}"))?;
        let sealed = seal_raw_envelope(2, passphrase, &plain_bytes)?;
        self.require_writable_same_gen(expected_gen)?;
        if let Some((grant_id, grant_gen, root)) = verified_grant {
            verify_active_export_grant(self, &grant_id, grant_gen, &root)?;
        }
        save_archive(dest_path, &sealed)?;
        Ok(format!(
            "Exported encrypted full backup (.cloaklibrary v2) to {}.",
            dest_path.display()
        ))
    }
}
