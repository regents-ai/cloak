//! Knowledge Snapshot capture & rollback plus Saved Projects / Active Project persistence (#4).
//!
//! Reuses existing authoritative owners (`HostLedger` preferences, `AiProfileStore`,
//! `memories/{USER,MEMORY}.md`, `CloakConfig` + live `DoorState`, and `KnowledgeHistoryStore`).

pub(super) mod profile_codec;
pub(super) mod storage_io;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::ai_profile::{AiProfileData, AiProfileStore};
use cloak_core::knowledge_history::{
    KnowledgeHistoryStore, KnowledgeSnapshotKind, KnowledgeSnapshotMeta,
};
use cloak_core::projects::{ProjectProfile, ProjectRoutePreference};
use cloak_core::state::CloakConfig;
use cloak_core::storage::with_file_lock;
use cloak_preferences::PreferencesDocument;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::door_gateway::load_readonly_cloak_config;
use crate::domains::host_fs_ops::paths_refer_to_same_dir;
use crate::service::{DesktopService, broadcast_workspace_update};

use self::profile_codec::{
    DecodedSnapshot, decode_snapshot_payload, preferences_doc_to_ai_profile,
    reconcile_restored_preferences,
};
use self::storage_io::{
    check_safe_path, read_memory_pair_readonly, read_memory_raw_pair, read_raw_file_if_present,
    restore_raw_file_or_remove, rollback_memory_raw_pair, write_memory_pair_atomic,
};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedProjectsSnapshot {
    pub projects: Vec<ProjectProfile>,
    pub active_project_id: Option<Uuid>,
}

impl SavedProjectsSnapshot {
    pub fn active_project(&self) -> Option<&ProjectProfile> {
        let id = self.active_project_id?;
        self.projects.iter().find(|p| p.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeRollbackPayload {
    pub schema_version: u32,
    pub preferences: PreferencesDocument,
    pub ai_profile: AiProfileData,
    pub user_memory: String,
    pub notes_memory: String,
    #[serde(default)]
    pub projects: Vec<ProjectProfile>,
    #[serde(default, alias = "activeProjectID")]
    pub active_project_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeCaptureOutcome {
    pub meta: KnowledgeSnapshotMeta,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeRestoreOutcome {
    pub restored_label: String,
    pub safety_snapshot_id: Uuid,
    pub restored_profile_items: usize,
    pub restored_memory: bool,
    pub restored_projects: usize,
    pub active_project_name: Option<String>,
    pub legacy_preferences_only: bool,
}

impl DesktopService {
    pub(super) fn guard_writable_library_session(
        &self,
        action: &str,
    ) -> Result<(u64, PathBuf), String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(format!("Unlock Cloak before {action}."));
        }
        let dir = g
            .db_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
        if g.readonly_host_dir
            .as_deref()
            .is_some_and(|ro| !paths_refer_to_same_dir(ro, &dir))
        {
            return Err(format!(
                "Cannot {action} while inspecting a read-only host folder."
            ));
        }
        Ok((g.meta.service_generation, dir))
    }

    pub(super) fn require_writable_same_gen(&self, expected_gen: u64) -> Result<(), String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked || g.meta.service_generation != expected_gen {
            return Err(
                "Cloak locked or changed sessions. Try again in an unlocked window.".into(),
            );
        }
        Ok(())
    }

    fn commit_ledger_preferences(
        &self,
        require_unlocked: bool,
        err_prefix: &str,
        build: impl FnOnce(&PreferencesDocument) -> PreferencesDocument,
    ) -> Result<PreferencesDocument, String> {
        let mut g = self.inner.lock().expect("service lock");
        if require_unlocked && g.meta.locked {
            return Err("Cloak locked before preferences could be saved.".into());
        }
        let prev = g.preferences.clone();
        let next = build(&prev);
        g.ledger
            .save_preferences(&next)
            .map_err(|e| format!("{err_prefix}: {e}"))?;
        g.preferences = next;
        g.pending_share_plan = None;
        broadcast_workspace_update(&mut g, None);
        Ok(prev)
    }

    pub(super) fn persist_restored_preferences(
        &self,
        data_dir: &Path,
        mut next_prefs: PreferencesDocument,
        ai_profile: &AiProfileData,
    ) -> Result<(), String> {
        let profile_path = data_dir.join("profile").join("profile.json");
        check_safe_path(&profile_path, "AI Profile path")?;
        let profile_bytes = serde_json::to_vec_pretty(ai_profile)
            .map_err(|e| format!("Could not serialize AI Profile JSON: {e}"))?;
        let prev_prefs =
            self.commit_ledger_preferences(true, "Could not save restored preferences", |prev| {
                next_prefs.revision_counter = next_prefs
                    .revision_counter
                    .max(prev.revision_counter.saturating_add(1));
                next_prefs
                    .revoked_revisions
                    .extend(prev.revoked_revisions.iter().cloned());
                // Track every restored entry written to profile.json under HostLedger authority so
                // subsequent disable/edit/delete/category-mute actions stay enforced in Local Context.
                next_prefs
                    .imported_mac_items
                    .extend(prev.imported_mac_items.iter().copied());
                next_prefs
                    .imported_mac_items
                    .extend(ai_profile.entries.iter().map(|e| e.id));
                next_prefs
                    .imported_mac_items
                    .extend(next_prefs.items.iter().map(|i| i.id));
                next_prefs
            })?;
        if let Err(err) = AiProfileStore::open(data_dir).restore_state(&profile_bytes) {
            let _ = self.commit_ledger_preferences(false, "preferences rollback", |_| prev_prefs);
            return Err(format!("Could not save AI Profile file: {err}"));
        }
        Ok(())
    }

    pub(super) fn rollback_preferences_state(
        &self,
        data_dir: &Path,
        prev_prefs: PreferencesDocument,
        prev_profile_bytes: Option<&[u8]>,
    ) -> Result<(), String> {
        self.commit_ledger_preferences(false, "preferences ledger rollback", |_| prev_prefs)?;
        restore_raw_file_or_remove(
            &data_dir.join("profile").join("profile.json"),
            prev_profile_bytes,
            "profile.json",
        )
    }

    pub(super) fn read_projects_checked(
        &self,
        data_dir: &Path,
    ) -> Result<SavedProjectsSnapshot, String> {
        let cfg_path = data_dir.join("config.json");
        check_safe_path(&cfg_path, "config path")?;
        if !cfg_path.exists() {
            return Ok(SavedProjectsSnapshot::default());
        }
        let cfg = CloakConfig::load_or_default(&cfg_path);
        if let Some(reason) = cfg.config_load_error {
            return Err(format!(
                "Refusing to proceed while config.json is unreadable ({reason})."
            ));
        }
        Ok(SavedProjectsSnapshot {
            projects: cfg.project_profiles,
            active_project_id: cfg.active_project_id,
        })
    }

    pub(super) fn mutate_config_projects(
        &self,
        data_dir: &Path,
        mutate: impl FnOnce(&mut CloakConfig) -> Result<(), String>,
    ) -> Result<SavedProjectsSnapshot, String> {
        let cfg_path = data_dir.join("config.json");
        check_safe_path(&cfg_path, "config path")?;
        let snapshot = with_file_lock(&cfg_path, || -> std::io::Result<SavedProjectsSnapshot> {
            let mut cfg = if cfg_path.exists() {
                CloakConfig::load_or_default(&cfg_path)
            } else {
                CloakConfig::default()
            };
            if let Some(reason) = cfg.config_load_error {
                return Err(std::io::Error::other(format!(
                    "Refusing to overwrite unreadable config.json ({reason})."
                )));
            }
            mutate(&mut cfg).map_err(std::io::Error::other)?;
            cfg.project_profiles = cfg
                .project_profiles
                .into_iter()
                .map(ProjectProfile::normalized)
                .filter(|p| !p.name.is_empty())
                .collect();
            if let Some(active) = cfg.active_project_id
                && !cfg.project_profiles.iter().any(|p| p.id == active)
            {
                cfg.active_project_id = None;
            }
            cfg.save(&cfg_path)?;
            Ok(SavedProjectsSnapshot {
                projects: cfg.project_profiles,
                active_project_id: cfg.active_project_id,
            })
        })
        .map_err(|e| format!("Could not update saved projects: {e}"))?;

        if let Some(ds) = self.door_spend_sink() {
            let (projects, active) = (snapshot.projects.clone(), snapshot.active_project_id);
            ds.update_config(|c| {
                c.project_profiles = projects;
                c.active_project_id = active;
            });
        }
        self.notify_workspace_updated(None);
        Ok(snapshot)
    }

    /// Side-effect-free read of saved project profiles and the active project ID.
    pub fn saved_projects_snapshot(&self) -> SavedProjectsSnapshot {
        let dir = self.data_dir();
        let ro = {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked {
                return SavedProjectsSnapshot::default();
            }
            g.readonly_host_dir.clone()
        };
        let cfg = load_readonly_cloak_config(&dir, ro.as_deref());
        SavedProjectsSnapshot {
            projects: cfg.project_profiles,
            active_project_id: cfg.active_project_id,
        }
    }

    pub fn create_project_profile(
        &self,
        name: &str,
        local_notes: &str,
        set_active: bool,
    ) -> Result<SavedProjectsSnapshot, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("Enter a project name first.".into());
        }
        let (expected_gen, data_dir) = self.guard_writable_library_session("creating a project")?;
        let now = Utc::now();
        let project = ProjectProfile {
            id: Uuid::new_v4(),
            name: clean_name.to_owned(),
            approved_folders: Vec::new(),
            private_terms: String::new(),
            route: ProjectRoutePreference::KeepCurrent,
            door_model_override: String::new(),
            local_notes: local_notes.trim().to_owned(),
            escalation_policy: Default::default(),
            allowed_providers: Vec::new(),
            allowed_hosts: Vec::new(),
            retention_requirement: Default::default(),
            max_task_cost_micro_usd: None,
            pinned_model_ids: BTreeMap::new(),
            created_at: now,
            updated_at: now,
        }
        .normalized();
        let id = project.id;
        self.require_writable_same_gen(expected_gen)?;
        self.mutate_config_projects(&data_dir, |cfg| {
            if cfg
                .project_profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&project.name))
            {
                return Err(format!(
                    "A project named '{}' already exists.",
                    project.name
                ));
            }
            cfg.project_profiles.push(project);
            if set_active {
                cfg.active_project_id = Some(id);
            }
            Ok(())
        })
    }

    pub fn set_active_project_profile(
        &self,
        project_id: Option<Uuid>,
    ) -> Result<SavedProjectsSnapshot, String> {
        let (expected_gen, data_dir) =
            self.guard_writable_library_session("switching the active project")?;
        self.require_writable_same_gen(expected_gen)?;
        self.mutate_config_projects(&data_dir, |cfg| {
            if let Some(target) = project_id
                && !cfg.project_profiles.iter().any(|p| p.id == target)
            {
                return Err("Selected project no longer exists.".into());
            }
            cfg.active_project_id = project_id;
            Ok(())
        })
    }

    pub fn delete_project_profile(
        &self,
        project_id: Uuid,
    ) -> Result<SavedProjectsSnapshot, String> {
        let (expected_gen, data_dir) = self.guard_writable_library_session("deleting a project")?;
        self.require_writable_same_gen(expected_gen)?;
        self.mutate_config_projects(&data_dir, |cfg| {
            let before = cfg.project_profiles.len();
            cfg.project_profiles.retain(|p| p.id != project_id);
            if cfg.project_profiles.len() == before {
                return Err("Project not found.".into());
            }
            if cfg.active_project_id == Some(project_id) {
                cfg.active_project_id = None;
            }
            Ok(())
        })
    }

    pub fn capture_knowledge_snapshot(
        &self,
        label: &str,
        force: bool,
    ) -> Result<KnowledgeCaptureOutcome, String> {
        let (expected_gen, data_dir) =
            self.guard_writable_library_session("capturing a knowledge snapshot")?;
        check_safe_path(
            &data_dir.join("history").join("snapshots"),
            "snapshots folder",
        )?;
        let preferences = self.preferences_snapshot();
        let ai_profile = preferences_doc_to_ai_profile(&preferences);
        let (user_memory, notes_memory) =
            read_memory_pair_readonly(&data_dir, self.hermes_memory_sync())?;
        let saved_projects = self.read_projects_checked(&data_dir)?;
        let payload = KnowledgeRollbackPayload {
            schema_version: 2,
            preferences,
            ai_profile,
            user_memory,
            notes_memory,
            projects: saved_projects.projects,
            active_project_id: saved_projects.active_project_id,
        };
        let payload_utf8 = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("Could not encode snapshot payload: {e}"))?;
        self.require_writable_same_gen(expected_gen)?;
        let store = KnowledgeHistoryStore::open(&data_dir);
        let prev_latest_id = store
            .list()
            .into_iter()
            .find(|m| m.kind == KnowledgeSnapshotKind::Combined)
            .map(|m| m.id);
        let clean_label = if label.trim().is_empty() {
            "Manual workspace snapshot"
        } else {
            label.trim()
        };
        let meta = if force {
            store.capture_forced(KnowledgeSnapshotKind::Combined, clean_label, &payload_utf8)
        } else {
            store.capture(KnowledgeSnapshotKind::Combined, clean_label, &payload_utf8)
        }
        .map_err(|e| format!("Could not save Knowledge Snapshot: {e}"))?;
        let deduplicated = !force && prev_latest_id == Some(meta.id);
        Ok(KnowledgeCaptureOutcome { meta, deduplicated })
    }

    pub fn restore_knowledge_snapshot(
        &self,
        snapshot_id: Uuid,
    ) -> Result<KnowledgeRestoreOutcome, String> {
        let (expected_gen, data_dir) =
            self.guard_writable_library_session("restoring a knowledge snapshot")?;
        check_safe_path(
            &data_dir.join("history").join("snapshots"),
            "snapshots folder",
        )?;

        let target = KnowledgeHistoryStore::open(&data_dir)
            .get(snapshot_id)
            .map_err(|e| format!("Could not load snapshot {snapshot_id}: {e}"))?;
        let current_prefs = self.preferences_snapshot();
        let decoded = decode_snapshot_payload(&target.payload_utf8, &current_prefs)?;
        self.require_writable_same_gen(expected_gen)?;

        let safety = self.capture_knowledge_snapshot(
            &format!("Before restoring \"{}\"", target.meta.label),
            true,
        )?;
        self.require_writable_same_gen(expected_gen)?;

        match decoded {
            DecodedSnapshot::Full(payload) => {
                let _prev_projects = self.read_projects_checked(&data_dir)?;
                let prev_profile_bytes = read_raw_file_if_present(
                    &data_dir.join("profile").join("profile.json"),
                    16 * 1024 * 1024,
                    "profile.json",
                )?;
                let sync_hermes = self.hermes_memory_sync();
                let mut prev_memory = read_memory_raw_pair(&data_dir)?;
                let item_count = self.apply_snapshot_preferences(
                    &data_dir,
                    payload.preferences,
                    &current_prefs,
                )?;
                let mem_res = self.require_writable_same_gen(expected_gen).and_then(|()| {
                    write_memory_pair_atomic(
                        &data_dir,
                        &payload.user_memory,
                        &payload.notes_memory,
                        sync_hermes,
                        &mut prev_memory,
                    )
                });
                if let Err(err) = mem_res {
                    let rb = self.rollback_preferences_state(
                        &data_dir,
                        current_prefs,
                        prev_profile_bytes.as_deref(),
                    );
                    return Err(format_snapshot_rollback_err(
                        "writing Memory",
                        err,
                        "preferences",
                        rb.err().into_iter().collect(),
                    ));
                }
                let (restored_projects, restored_active) =
                    (payload.projects, payload.active_project_id);
                let saved = match self.mutate_config_projects(&data_dir, |cfg| {
                    cfg.project_profiles = restored_projects;
                    cfg.active_project_id = restored_active;
                    Ok(())
                }) {
                    Ok(saved) => saved,
                    Err(err) => {
                        let mut rb_errs = rollback_memory_raw_pair(&data_dir, &prev_memory);
                        if let Err(e) = self.rollback_preferences_state(
                            &data_dir,
                            current_prefs,
                            prev_profile_bytes.as_deref(),
                        ) {
                            rb_errs.push(e);
                        }
                        return Err(format_snapshot_rollback_err(
                            "updating Projects",
                            err,
                            "Memory and Preferences",
                            rb_errs,
                        ));
                    }
                };
                Ok(KnowledgeRestoreOutcome {
                    restored_label: target.meta.label,
                    safety_snapshot_id: safety.meta.id,
                    restored_profile_items: item_count,
                    restored_memory: true,
                    restored_projects: saved.projects.len(),
                    active_project_name: saved.active_project().map(|p| p.name.clone()),
                    legacy_preferences_only: false,
                })
            }
            DecodedSnapshot::LegacyPreferencesOnly(prefs) => {
                let item_count =
                    self.apply_snapshot_preferences(&data_dir, *prefs, &current_prefs)?;
                Ok(KnowledgeRestoreOutcome {
                    restored_label: target.meta.label,
                    safety_snapshot_id: safety.meta.id,
                    restored_profile_items: item_count,
                    restored_memory: false,
                    restored_projects: 0,
                    active_project_name: None,
                    legacy_preferences_only: true,
                })
            }
        }
    }

    fn apply_snapshot_preferences(
        &self,
        data_dir: &Path,
        next: PreferencesDocument,
        current: &PreferencesDocument,
    ) -> Result<usize, String> {
        let restored = reconcile_restored_preferences(next, current, false);
        let item_count = restored.items.len();
        let ai_profile = preferences_doc_to_ai_profile(&restored);
        self.persist_restored_preferences(data_dir, restored, &ai_profile)?;
        Ok(item_count)
    }
}

fn format_snapshot_rollback_err(
    stage: &str,
    err: String,
    scope: &str,
    rb_errs: Vec<String>,
) -> String {
    if rb_errs.is_empty() {
        format!(
            "Snapshot restore failed while {stage} ({err}). Rolled back {scope} so your \
             workspace stayed unchanged."
        )
    } else {
        format!(
            "Snapshot restore failed while {stage} ({err}); rollback errors: {}. Recover using \
             the pre-restore safety snapshot.",
            rb_errs.join("; ")
        )
    }
}
