//! Selective `.cloaklibrary` restore with pre-validation, safety snapshot, and LIFO rollback.

use std::path::{Path, PathBuf};

use cloak_core::library_archive::{decode_archive_plaintext, open_raw_envelope};
use cloak_core::private_inbox::PrivateInboxStore;
use cloak_core::projects::ProjectProfile;
use cloak_preferences::PreferencesDocument;
use serde_json::Value;
use uuid::Uuid;

use crate::domains::host_fs_ops::inspect_approved_folder_safe;
use crate::domains::knowledge_snapshots::profile_codec::preferences_doc_to_ai_profile;
use crate::domains::knowledge_snapshots::storage_io::{
    RawMemoryPair, read_memory_raw_pair, read_raw_file_if_present, restore_raw_file_or_remove,
    rollback_memory_raw_pair, write_memory_pair_atomic,
};
use crate::domains::kv_cache::{
    BUILTIN_RENEWAL_RECIPE_ID, DocumentRecipe, list_document_recipes_readonly,
    replace_all_document_recipes,
};
use crate::service::DesktopService;

use super::codec::{
    collect_recipes, extract_raw_v2_active_project, extract_raw_v2_profile, prefs_status_counts,
    read_archive_bytes_verified,
};
use super::{ArchiveRestoreOutcome, ArchiveRestoreSelection};

struct PreRestoreState {
    prefs: Option<UndoStep>,
    inbox: Option<UndoStep>,
    memory: Option<RawMemoryPair>,
    projects: Option<UndoStep>,
    recipes: Option<UndoStep>,
}

impl PreRestoreState {
    fn capture(
        svc: &DesktopService,
        data_dir: &Path,
        selection: &ArchiveRestoreSelection,
    ) -> Result<Self, String> {
        let prefs = selection
            .restore_profile
            .then(|| -> Result<_, String> {
                let raw = read_raw_file_if_present(
                    &data_dir.join("profile").join("profile.json"),
                    16 * 1024 * 1024,
                    "profile.json",
                )?;
                Ok(UndoStep::Profile(svc.preferences_snapshot(), raw))
            })
            .transpose()?;
        let inbox = selection
            .restore_inbox
            .then(|| {
                read_raw_file_if_present(
                    &data_dir.join("private-inbox").join("items.json"),
                    16 * 1024 * 1024,
                    "items.json",
                )
                .map(UndoStep::Inbox)
            })
            .transpose()?;
        let memory = selection
            .restore_memory
            .then(|| read_memory_raw_pair(data_dir))
            .transpose()?;
        let projects = selection
            .restore_projects
            .then(|| {
                svc.read_projects_checked(data_dir)
                    .map(|cur| UndoStep::Projects(cur.projects, cur.active_project_id))
            })
            .transpose()?;
        let recipes = selection
            .restore_recipes
            .then(|| {
                list_document_recipes_readonly(data_dir).map(|list| {
                    UndoStep::Recipes(
                        list.into_iter()
                            .filter(|r| !r.built_in && r.id != BUILTIN_RENEWAL_RECIPE_ID)
                            .collect(),
                    )
                })
            })
            .transpose()?;
        Ok(Self {
            prefs,
            inbox,
            memory,
            projects,
            recipes,
        })
    }
}

enum UndoStep {
    CreatedFolder(PathBuf),
    Profile(PreferencesDocument, Option<Vec<u8>>),
    Inbox(Option<Vec<u8>>),
    Memory(RawMemoryPair),
    Projects(Vec<ProjectProfile>, Option<Uuid>),
    Recipes(Vec<DocumentRecipe>),
}

#[derive(Default)]
struct UndoLog(Vec<UndoStep>);

impl UndoLog {
    fn push(&mut self, step: UndoStep) {
        self.0.push(step);
    }

    fn fail_with_rollback(
        mut self,
        svc: &DesktopService,
        data_dir: &Path,
        stage: &str,
        err: String,
    ) -> String {
        let mut rb_errs = Vec::new();
        while let Some(step) = self.0.pop() {
            match step {
                UndoStep::Recipes(prev) => {
                    if let Err(e) = replace_all_document_recipes(data_dir, prev) {
                        rb_errs.push(format!("recipes rollback: {e}"));
                    }
                }
                UndoStep::Projects(projs, active) => {
                    if let Err(e) = svc.mutate_config_projects(data_dir, |cfg| {
                        cfg.project_profiles = projs;
                        cfg.active_project_id = active;
                        Ok(())
                    }) {
                        rb_errs.push(format!("projects rollback: {e}"));
                    }
                }
                UndoStep::Memory(prev) => {
                    rb_errs.extend(rollback_memory_raw_pair(data_dir, &prev));
                }
                UndoStep::Inbox(prev_bytes) => {
                    let path = data_dir.join("private-inbox").join("items.json");
                    if let Err(e) =
                        restore_raw_file_or_remove(&path, prev_bytes.as_deref(), "items.json")
                    {
                        rb_errs.push(e);
                    }
                }
                UndoStep::Profile(prev_prefs, prev_file) => {
                    if let Err(e) =
                        svc.rollback_preferences_state(data_dir, prev_prefs, prev_file.as_deref())
                    {
                        rb_errs.push(e);
                    }
                }
                UndoStep::CreatedFolder(folder) => {
                    if let Err(e) = std::fs::remove_dir_all(&folder) {
                        rb_errs.push(format!("restored folder cleanup: {e}"));
                    }
                }
            }
        }
        if rb_errs.is_empty() {
            format!(
                "Restore failed during {stage}: {err}. Rolled back earlier categories so your \
                 workspace stayed unchanged."
            )
        } else {
            format!(
                "Restore failed during {stage}: {err}. Rollback encountered errors ({}); recover \
                 from the pre-restore Knowledge Snapshot in Memory & Projects.",
                rb_errs.join("; ")
            )
        }
    }
}

impl DesktopService {
    pub fn restore_library_archive(
        &self,
        archive_path: &Path,
        passphrase: &str,
        selection: &ArchiveRestoreSelection,
    ) -> Result<ArchiveRestoreOutcome, String> {
        let (expected_gen, data_dir) =
            self.guard_writable_library_session("restoring an encrypted backup")?;
        if !selection.any_selected() {
            return Err("Select at least one category to restore.".into());
        }
        if passphrase.is_empty() {
            return Err("Enter the archive passphrase first.".into());
        }
        let (bytes, actual_sha) = read_archive_bytes_verified(archive_path)?;
        if let Some(expected_sha) = selection.expected_archive_sha256.as_deref()
            && actual_sha != expected_sha
        {
            return Err(
                "The archive changed on disk since inspection. Inspect it again before restoring."
                    .into(),
            );
        }

        // Decrypt and validate everything BEFORE taking a snapshot or mutating any destination.
        let (version, plaintext) = open_raw_envelope(&bytes, passphrase)?;
        let opened = decode_archive_plaintext(version, &plaintext)?;
        let raw_root: Option<Value> = serde_json::from_slice(&plaintext).ok();
        let raw_intel = raw_root.as_ref().and_then(|v| v.get("intelligence"));
        let validated_parent = if selection.restore_collection {
            if opened.collection.is_none() {
                return Err("This archive does not contain a document folder collection.".into());
            }
            let parent = selection
                .collection_parent_dir
                .as_deref()
                .ok_or("Choose a destination folder to restore the archive's documents.")?;
            Some(inspect_approved_folder_safe(parent)?)
        } else {
            None
        };
        if selection.any_intelligence_selected() && opened.intelligence.is_none() {
            return Err(
                "This folder-only v1 archive does not contain profile or workspace data.".into(),
            );
        }
        if selection.restore_inbox
            && opened
                .intelligence
                .as_ref()
                .is_none_or(|i| i.inbox_items.is_none())
        {
            return Err("This backup does not contain Private Inbox items.".into());
        }
        let parsed_recipes = match (&opened.intelligence, selection.restore_recipes) {
            (Some(intel), true) => collect_recipes(&intel.recipes, true)?,
            _ => Vec::new(),
        };
        let next_profile_pair = if selection.restore_profile {
            let current_prefs = self.preferences_snapshot();
            let next_prefs = extract_raw_v2_profile(raw_intel, &current_prefs)?;
            let canonical = preferences_doc_to_ai_profile(&next_prefs);
            Some((next_prefs, canonical))
        } else {
            None
        };
        let archive_active_project = extract_raw_v2_active_project(raw_intel);

        // Capture full pre-restore state and pre-check writable owners before any write.
        let sync_hermes = self.hermes_memory_sync();
        let mut pre = PreRestoreState::capture(self, &data_dir, selection)?;
        let mut undo = UndoLog::default();
        self.require_writable_same_gen(expected_gen)?;

        // Restore document collection FIRST into a new folder: failure touches zero existing state.
        let mut parts = Vec::new();
        let restored_folder =
            if let (Some(collection), Some(parent)) = (opened.collection, validated_parent) {
                let folder = collection.restore(&parent)?;
                undo.push(UndoStep::CreatedFolder(folder.clone()));
                parts.push(format!("Documents ({})", folder.display()));
                Some(folder)
            } else {
                None
            };

        let file_name = archive_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive.cloaklibrary");
        let safety_snapshot_id = if selection.any_intelligence_selected() {
            match self.capture_knowledge_snapshot(&format!("Before restoring {file_name}"), true) {
                Ok(snap) => Some(snap.meta.id),
                Err(err) => {
                    return Err(undo.fail_with_rollback(
                        self,
                        &data_dir,
                        "pre-restore checkpoint",
                        err,
                    ));
                }
            }
        } else {
            None
        };
        if let Err(err) = self.require_writable_same_gen(expected_gen) {
            return Err(undo.fail_with_rollback(self, &data_dir, "session check", err));
        }

        let (mut restored_profile, mut restored_inbox, mut restored_memory) = (false, false, false);
        let (mut restored_projects, mut restored_recipes) = (false, false);

        if let Some(intel) = opened.intelligence {
            if let Some((next_prefs, canonical_profile)) = next_profile_pair {
                let (approved, pending, disabled, dismissed) = prefs_status_counts(&next_prefs);
                if let Err(err) =
                    self.persist_restored_preferences(&data_dir, next_prefs, &canonical_profile)
                {
                    return Err(undo.fail_with_rollback(self, &data_dir, "AI Profile", err));
                }
                if let Some(step) = pre.prefs.take() {
                    undo.push(step);
                }
                restored_profile = true;
                parts.push(format!(
                    "AI Profile ({approved} approved, {pending} pending, {disabled} disabled, \
                     {dismissed} dismissed)"
                ));
            }
            if selection.restore_inbox
                && let Some(mut items) = intel.inbox_items
            {
                items.sort_by_key(|i| std::cmp::Reverse(i.created_at));
                let count = items.len();
                let res = serde_json::to_vec_pretty(&items)
                    .map_err(|e| format!("Could not encode restored Inbox items: {e}"))
                    .and_then(|encoded| {
                        PrivateInboxStore::open(&data_dir)
                            .restore_state(&encoded)
                            .map_err(|e| format!("Could not restore Private Inbox: {e}"))
                    });
                if let Err(err) = res {
                    return Err(undo.fail_with_rollback(self, &data_dir, "Private Inbox", err));
                }
                if let Some(step) = pre.inbox.take() {
                    undo.push(step);
                }
                restored_inbox = true;
                parts.push(format!("Private Inbox ({count})"));
            }
            if let Some(mut previous) = pre.memory.take() {
                let mem_res = self.require_writable_same_gen(expected_gen).and_then(|()| {
                    write_memory_pair_atomic(
                        &data_dir,
                        &intel.user_memory,
                        &intel.notes_memory,
                        sync_hermes,
                        &mut previous,
                    )
                });
                if let Err(err) = mem_res {
                    return Err(undo.fail_with_rollback(self, &data_dir, "Local Memory", err));
                }
                undo.push(UndoStep::Memory(previous));
                restored_memory = true;
                parts.push("Memory (USER.md & MEMORY.md)".into());
            }
            if selection.restore_projects {
                let next_projects = intel.projects;
                let res = self.mutate_config_projects(&data_dir, |cfg| {
                    cfg.project_profiles = next_projects;
                    if let Some(explicit_active) = archive_active_project {
                        cfg.active_project_id = explicit_active;
                    }
                    Ok(())
                });
                match res {
                    Ok(saved) => {
                        if let Some(step) = pre.projects.take() {
                            undo.push(step);
                        }
                        restored_projects = true;
                        let active_note = saved
                            .active_project()
                            .map(|p| format!(", active: {}", p.name))
                            .unwrap_or_default();
                        parts.push(format!("Projects ({}{active_note})", saved.projects.len()));
                    }
                    Err(err) => {
                        return Err(undo.fail_with_rollback(
                            self,
                            &data_dir,
                            "Saved Projects",
                            err,
                        ));
                    }
                }
            }
            if selection.restore_recipes {
                match replace_all_document_recipes(&data_dir, parsed_recipes) {
                    Ok(count) => {
                        if let Some(step) = pre.recipes.take() {
                            undo.push(step);
                        }
                        restored_recipes = true;
                        parts.push(format!("Recipes ({count})"));
                    }
                    Err(err) => {
                        return Err(undo.fail_with_rollback(
                            self,
                            &data_dir,
                            "Document Recipes",
                            err,
                        ));
                    }
                }
            }
        }

        if selection.any_intelligence_selected() {
            let _ = self.capture_knowledge_snapshot(&format!("Restored {file_name}"), true);
        }
        self.notify_workspace_updated(None);

        let summary = if parts.is_empty() {
            "Archive restored.".into()
        } else {
            format!("Restored {}.", parts.join(", "))
        };
        Ok(ArchiveRestoreOutcome {
            summary,
            restored_folder,
            safety_snapshot_id,
            restored_profile,
            restored_inbox,
            restored_memory,
            restored_projects,
            restored_recipes,
        })
    }
}
