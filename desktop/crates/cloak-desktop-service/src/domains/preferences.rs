//! Host-owned AI Profile & Onefold v0.2.3 Portable Preferences domain methods on `DesktopService`.

use chrono::Utc;
use cloak_core::ai_profile::AiProfileCategory;
use cloak_core::privacy_shield::PrivacyShield;
use cloak_preferences::model::{MAX_GUIDE_BODY_BYTES, MAX_SHORT_PREFERENCE_CHARS};
use cloak_preferences::{
    GuideSource, OmitReason, OnefoldImportPreview, PreferenceGuide, PreferenceItem,
    PreferenceScope, PreferenceSource, PreferenceStatus, PreferencesDocument, PreferencesError,
    PreferencesPreview, RemovePlanPreview, RemoveResult, ResolutionDestination, ResolveRequest,
    ResolvedPreferences, ShareApplyResult, ShareCheckReport, SharePlanPreview, ShareTargetApp,
    accept_onefold_import, apply_remove_plan, apply_share_plan, check_shared_targets,
    inspect_onefold_folder_readonly, plan_remove_targets, plan_share_to_apps, preview_preferences,
    resolve_preferences,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use uuid::Uuid;

use crate::domains::types::ServiceError;
use crate::preferences::{
    JUNIPER_REVOKED_NOTICE, JuniperAgentRun, JuniperProjectFixture, apply_juniper_run_patch,
    execute_juniper_pottery_check,
};
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update};

/// Maximum characters preserved in Rust `AiProfileStore` records without truncation.
pub const MAX_RUST_PROFILE_ENTRY_CHARS: usize = 1_200;

/// Session-only preference ("Just this chat") kept strictly in process memory, never persisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralChatPreference {
    pub id: Uuid,
    pub text: String,
    pub created_at: String,
}

/// Editable proposal produced by deliberate capture ("Remember that I want the change first").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliberateCaptureProposal {
    pub candidate: Option<PreferenceItem>,
    pub long_guide: Option<PreferenceGuide>,
    pub proposed_text: String,
    pub char_count: usize,
    pub storage_tier: &'static str,
    pub looks_like_project_fact: bool,
    pub project_fact_warning: Option<String>,
}

/// Outcome of lossless preference storage across Swift 500-char and Rust 1,200-char records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LosslessSaveOutcome {
    ShortItem(PreferenceItem),
    LongGuide(PreferenceGuide),
}

/// Conflict or boundary notice identified during read-only Onefold folder inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnefoldConflictItem {
    pub kind: String,
    pub target: String,
    pub detail: String,
}

/// Outcome of [`DesktopService::accept_onefold_import_if_unchanged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnefoldAcceptOutcome {
    Imported {
        items: usize,
        guides: usize,
    },
    Stale {
        refreshed: Box<OnefoldImportPreviewWithConflicts>,
    },
}

/// Read-only Onefold v0.2.3 folder preview augmented with live conflict & boundary checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnefoldImportPreviewWithConflicts {
    pub preview: OnefoldImportPreview,
    pub conflicts: Vec<OnefoldConflictItem>,
    pub standalone_pi_notice: String,
    pub read_only_verified: bool,
}

/// Immediate revocation result across runs, caches, ephemeral chat notes, and pending shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationReport {
    pub new_revision_counter: u64,
    pub revoked_revisions_count: usize,
    pub cleared_ephemeral_count: usize,
    pub invalidated_juniper_run: bool,
    pub invalidated_share_plan: bool,
    pub notice: String,
}

/// Preference preview row distinguishing eligible, available and excluded items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvenanceRow {
    pub id: String,
    pub label: String,
    pub text_preview: String,
    pub source_label: String,
    pub reason_detail: String,
    pub bytes: usize,
}

/// Preference preview for AI Profile and Chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceProvenanceReport {
    pub destination_label: String,
    pub personalization_active: bool,
    pub revision: String,
    pub estimated_bytes: usize,
    pub budget_bytes: usize,
    pub estimated_tokens: usize,
    pub included: Vec<ProvenanceRow>,
    pub available: Vec<ProvenanceRow>,
    pub excluded: Vec<ProvenanceRow>,
    pub warnings: Vec<String>,
}

const CHAT_PREFS_HEADER: &str = "Follow these user preferences when answering:\n";

fn chat_note_key_for_thread(g: &ServiceInner, thread_id: &str) -> Option<(String, u64)> {
    g.workspace_agent
        .thread_by_id(thread_id)
        .map(|t| (t.id.clone(), t.thread_generation))
}

pub(crate) fn chat_notes_for_thread(
    g: &ServiceInner,
    thread_id: &str,
) -> Vec<EphemeralChatPreference> {
    chat_note_key_for_thread(g, thread_id)
        .and_then(|key| g.ephemeral_chat_notes.get(&key))
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn clear_chat_notes_for_thread(g: &mut ServiceInner, thread_id: &str) {
    g.ephemeral_chat_notes
        .retain(|(tid, _), _| tid != thread_id);
}

pub(crate) fn clear_all_chat_notes(g: &mut ServiceInner) -> usize {
    let cleared: usize = g.ephemeral_chat_notes.values().map(Vec::len).sum();
    g.ephemeral_chat_notes.clear();
    cleared
}

// The prompt has a header, "- " before every item, and newlines only between items.
fn chat_pref_bytes_after(used: usize, text: &str) -> usize {
    let prefix = if used == 0 { CHAT_PREFS_HEADER } else { "\n" };
    used + prefix.len() + 2 + text.len()
}

fn include_chat_note(used: &mut usize, note: &EphemeralChatPreference, budget: usize) -> bool {
    let next = chat_pref_bytes_after(*used, &note.text);
    if next > budget {
        return false;
    }
    *used = next;
    true
}

pub(crate) fn partition_chat_notes_for_budget(
    base_items: &[String],
    notes: &[EphemeralChatPreference],
    budget_bytes: usize,
) -> (Vec<EphemeralChatPreference>, Vec<EphemeralChatPreference>) {
    let mut used = base_items
        .iter()
        .fold(0, |n, text| chat_pref_bytes_after(n, text));
    notes
        .iter()
        .cloned()
        .partition(|note| include_chat_note(&mut used, note, budget_bytes))
}

fn strip_capture_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "please remember that ",
        "always remember that ",
        "remember that ",
        "please remember to ",
        "always remember to ",
        "remember to ",
        "remember: ",
        "remember ",
        "note that ",
    ];
    for prefix in PREFIXES {
        if lower.starts_with(prefix) {
            let mut chars = trimmed[prefix.len()..].trim().chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_uppercase(), chars.as_str());
            }
        }
    }
    trimmed.to_owned()
}

fn contains_clock_time(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    bytes.iter().enumerate().any(|(index, byte)| {
        if !byte.is_ascii_digit() {
            return false;
        }
        match &bytes[index + 1..] {
            [b':', b'0'..=b'9', b'0'..=b'9', ..] => true,
            [b'a' | b'p', b'm', rest @ ..] | [b' ', b'a' | b'p', b'm', rest @ ..] => rest
                .first()
                .is_none_or(|next| !next.is_ascii_alphanumeric()),
            _ => false,
        }
    })
}

fn detect_project_or_oneoff_fact(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let has_event_or_customer = [
        "workshop",
        "rsvp",
        "customer",
        "client list",
        "invoice",
        "tomorrow",
        "today only",
        "just once",
        "for this one",
        "deadline",
        "meeting at",
        "saturday",
        "sunday",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    (contains_clock_time(&lower) || has_event_or_customer).then(|| {
        "This looks like a project detail, event time, or one-off instruction. \
         Keep project facts in your project folder or choose 'Just this chat' \
         instead of saving a standing preference."
            .to_owned()
    })
}

fn verify_onefold_dir_has_no_escaping_symlinks(folder: &Path) -> Result<(), PreferencesError> {
    let root_meta = std::fs::symlink_metadata(folder)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(PreferencesError::Onefold(format!(
            "Selected Onefold folder must be a real directory (not a symlink): {}",
            folder.display()
        )));
    }
    let canon_root = std::fs::canonicalize(folder)?;
    let mut stack: Vec<(PathBuf, usize)> = vec![(folder.to_path_buf(), 0)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 8 || visited > 2_048 {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            visited += 1;
            if visited > 2_048 {
                break;
            }
            let p = ent.path();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                if !std::fs::canonicalize(&p).is_ok_and(|target| target.starts_with(&canon_root)) {
                    return Err(PreferencesError::Onefold(format!(
                        "Refused Onefold folder containing symlink escaping the selected directory: {}",
                        p.display()
                    )));
                }
            } else if meta.is_dir() {
                stack.push((p, depth + 1));
            }
        }
    }
    Ok(())
}

fn onefold_lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|raw| {
        let clean = raw.trim().trim_start_matches(['-', '*', '•']).trim();
        (!clean.is_empty() && !clean.starts_with('#')).then_some((raw, clean))
    })
}

fn normalize_ws_lower(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn revoke_juniper_run(run: &mut JuniperAgentRun) {
    run.patch_invalidated = true;
    run.revoked = true;
    run.notice = Some(JUNIPER_REVOKED_NOTICE.to_owned());
}

impl ServiceInner {
    fn persist_preferences(&mut self, proposed: PreferencesDocument) -> Result<(), ServiceError> {
        self.ledger.save_preferences(&proposed)?;
        self.preferences = proposed;
        self.pending_share_plan = None;
        Ok(())
    }

    fn juniper_run(&self, id: &str) -> Result<JuniperAgentRun, ServiceError> {
        self.last_juniper_run
            .as_ref()
            .filter(|run| run.run_id == id)
            .cloned()
            .ok_or_else(|| ServiceError::NotFound(id.to_owned()))
    }
}

impl DesktopService {
    pub fn preferences_snapshot(&self) -> PreferencesDocument {
        self.lock_inner().preferences.clone()
    }

    pub fn preferences_revision(&self) -> u64 {
        self.lock_inner().preferences.revision_counter
    }

    pub fn disposable_apps_home(&self) -> PathBuf {
        self.lock_inner().disposable_apps_home.clone()
    }

    pub fn quarantined_spend_ledger(&self) -> Option<PathBuf> {
        self.door_spend_sink()?
            .quarantined_spend_ledger()
            .filter(|path| path.symlink_metadata().is_ok_and(|m| m.is_file()))
    }

    pub fn cloak_onefold_data_dir(&self) -> PathBuf {
        self.lock_inner().cloak_onefold_data_dir.clone()
    }

    pub fn juniper_project(&self) -> JuniperProjectFixture {
        self.lock_inner().juniper_project.clone()
    }

    pub fn last_juniper_run(&self) -> Option<JuniperAgentRun> {
        self.lock_inner().last_juniper_run.clone()
    }

    fn unlocked_preference_session(
        &self,
        action: &str,
    ) -> Result<MutexGuard<'_, ServiceInner>, ServiceError> {
        let state = self.lock_inner();
        if state.meta.locked {
            return Err(ServiceError::Locked(format!(
                "Unlock Cloak before {action}."
            )));
        }
        Ok(state)
    }

    fn commit_preferences<T>(
        &self,
        mutate: impl FnOnce(&mut PreferencesDocument) -> Result<T, ServiceError>,
    ) -> Result<T, ServiceError> {
        let mut state = self.unlocked_preference_session("updating preferences")?;
        let mut proposed = state.preferences.clone();
        let out = mutate(&mut proposed)?;
        state.persist_preferences(proposed)?;
        broadcast_workspace_update(&mut state, None);
        Ok(out)
    }

    fn commit_rev(
        &self,
        mutate: impl FnOnce(&mut PreferencesDocument) -> Result<(), ServiceError>,
    ) -> Result<(), ServiceError> {
        self.commit_preferences(|p| {
            mutate(p)?;
            p.revision_counter = p.revision_counter.saturating_add(1);
            Ok(())
        })
    }

    /// Approves a pending candidate preference with optional user-edited text.
    /// Saving a Cloak preference NEVER touches any external coding-app files!
    pub fn save_candidate_preference(
        &self,
        id: Uuid,
        edited_text: Option<&str>,
    ) -> Result<PreferenceItem, ServiceError> {
        self.commit_preferences(|p| Ok(p.approve_item_with_text(id, edited_text)?))
    }

    /// Atomically saves a pending candidate preference for Local Cloak Agent (preserving >500-char
    /// edits losslessly as a full-length guide while dismissing the short candidate) and enables
    /// agent personalization in a single persisted write.
    pub fn save_pending_candidate_for_agent(
        &self,
        id: Uuid,
        edited_text: &str,
    ) -> Result<LosslessSaveOutcome, ServiceError> {
        let scrubbed = scrub_and_validate_text(edited_text, "preference")?;
        self.commit_preferences(|proposed| {
            let outcome = if scrubbed.chars().count() <= MAX_SHORT_PREFERENCE_CHARS {
                let item = proposed.approve_item_with_text(id, Some(&scrubbed))?;
                LosslessSaveOutcome::ShortItem(item)
            } else {
                let guide = build_lossless_guide(&scrubbed, PreferenceStatus::Approved);
                proposed.dismiss_item(id)?;
                proposed.upsert_guide(guide.clone());
                proposed.active_agent_guide_id = Some(guide.id.clone());
                LosslessSaveOutcome::LongGuide(guide)
            };
            proposed.agent_personalization_enabled = true;
            Ok(outcome)
        })
    }

    pub fn dismiss_candidate_preference(&self, id: Uuid) -> Result<(), ServiceError> {
        self.commit_preferences(|p| Ok(p.dismiss_item(id)?))
    }

    /// Saves the proposal locally for review. Approval is a separate step.
    ///
    /// Preserves Swift 500-char short items AND Rust 1,200-char long entries losslessly!
    pub fn propose_preference_from_utterance(
        &self,
        utterance: &str,
        conversation_label: &str,
    ) -> Result<DeliberateCaptureProposal, ServiceError> {
        let cleaned = strip_capture_prefix(utterance);
        let scrubbed = scrub_and_validate_text(&cleaned, "preference")?;
        let char_count = scrubbed.chars().count();
        let project_fact_warning = detect_project_or_oneoff_fact(&scrubbed);
        let (candidate, long_guide, storage_tier) = if char_count <= MAX_SHORT_PREFERENCE_CHARS {
            let item = self.add_candidate_preference(
                AiProfileCategory::HowIWork,
                &scrubbed,
                PreferenceScope::OnThisDeviceCloakAgent,
                conversation_label,
            )?;
            (
                Some(item),
                None,
                "Short preference (<= 500 chars · Swift & Rust compatible)",
            )
        } else {
            let guide = self.commit_preferences(|proposed| {
                let guide = build_lossless_guide(&scrubbed, PreferenceStatus::Pending);
                proposed.upsert_guide(guide.clone());
                Ok(guide)
            })?;
            let tier = if char_count <= MAX_RUST_PROFILE_ENTRY_CHARS {
                "Long AI Profile record (501–1,200 chars · kept whole without truncation)"
            } else {
                "Optional Guide (> 1,200 chars · kept whole in separate protected storage)"
            };
            (None, Some(guide), tier)
        };
        Ok(DeliberateCaptureProposal {
            candidate,
            long_guide,
            proposed_text: scrubbed,
            char_count,
            storage_tier,
            looks_like_project_fact: project_fact_warning.is_some(),
            project_fact_warning,
        })
    }

    /// Keeps the note in memory for this chat. The original proposal stays on disk.
    pub fn save_just_this_chat_preference(
        &self,
        text: &str,
        dismiss_candidate_id: Option<Uuid>,
    ) -> Result<EphemeralChatPreference, ServiceError> {
        let tid = self.lock_inner().workspace_agent.active_thread_id.clone();
        self.save_just_this_chat_preference_for_thread(&tid, text, dismiss_candidate_id)
    }

    /// Saves a session-only preference scoped strictly to `(thread_id, thread_generation)` in RAM.
    pub fn save_just_this_chat_preference_for_thread(
        &self,
        thread_id: &str,
        text: &str,
        dismiss_candidate_id: Option<Uuid>,
    ) -> Result<EphemeralChatPreference, ServiceError> {
        let scrubbed = scrub_and_validate_text(text, "session note")?;
        let mut state = self.unlocked_preference_session("saving a preference for this chat")?;
        let key = chat_note_key_for_thread(&state, thread_id)
            .ok_or_else(|| ServiceError::NotFound(thread_id.to_owned()))?;
        let entry = EphemeralChatPreference {
            id: Uuid::new_v4(),
            text: scrubbed,
            created_at: Utc::now().format("%H:%M:%S").to_string(),
        };
        let notes = state.ephemeral_chat_notes.entry(key).or_default();
        if notes.len() >= 64 {
            return Err(ServiceError::ExecutionBlocked(
                "This chat has 64 temporary preferences. Remove one before adding another.".into(),
            ));
        }
        notes.push(entry.clone());
        if let Some(cand_id) = dismiss_candidate_id {
            let mut proposed = state.preferences.clone();
            if proposed.dismiss_item(cand_id).is_ok() && state.persist_preferences(proposed).is_ok()
            {
                broadcast_workspace_update(&mut state, None);
            }
        }
        Ok(entry)
    }

    /// Saves a pending long guide/proposal for "Just this chat" in memory and dismisses it on disk.
    pub fn save_just_this_chat_from_guide(
        &self,
        guide_id: &str,
        edited_text: &str,
    ) -> Result<EphemeralChatPreference, ServiceError> {
        let entry = self.save_just_this_chat_preference(edited_text, None)?;
        let _ = self.dismiss_guide(guide_id);
        Ok(entry)
    }

    /// Strictly read-only listing of ephemeral "Just this chat" preferences for the active chat.
    pub fn ephemeral_chat_preferences(&self) -> Vec<EphemeralChatPreference> {
        let state = self.lock_inner();
        chat_notes_for_thread(&state, &state.workspace_agent.active_thread_id)
    }

    /// Strictly read-only listing of ephemeral "Just this chat" preferences for `thread_id`.
    pub fn ephemeral_chat_preferences_for_thread(
        &self,
        thread_id: &str,
    ) -> Vec<EphemeralChatPreference> {
        chat_notes_for_thread(&self.lock_inner(), thread_id)
    }

    pub fn remove_ephemeral_chat_preference(&self, id: Uuid) {
        let tid = self.lock_inner().workspace_agent.active_thread_id.clone();
        self.remove_ephemeral_chat_preference_for_thread(&tid, id);
    }

    pub fn remove_ephemeral_chat_preference_for_thread(&self, thread_id: &str, id: Uuid) {
        let mut state = self.lock_inner();
        if state.meta.locked {
            return;
        }
        let Some(key) = chat_note_key_for_thread(&state, thread_id) else {
            return;
        };
        if let Some(notes) = state.ephemeral_chat_notes.get_mut(&key) {
            notes.retain(|note| note.id != id);
            if notes.is_empty() {
                state.ephemeral_chat_notes.remove(&key);
            }
        }
    }

    pub fn add_manual_preference(
        &self,
        category: AiProfileCategory,
        text: &str,
        scope: PreferenceScope,
    ) -> Result<PreferenceItem, ServiceError> {
        self.commit_preferences(|p| {
            let item =
                PreferenceItem::new_approved(category, text, scope, PreferenceSource::Manual)?;
            p.add_or_update_item(item.clone());
            Ok(item)
        })
    }

    pub fn add_candidate_preference(
        &self,
        category: AiProfileCategory,
        text: &str,
        scope: PreferenceScope,
        conversation_label: &str,
    ) -> Result<PreferenceItem, ServiceError> {
        self.commit_preferences(|p| {
            let item = PreferenceItem::new_candidate(
                category,
                text,
                scope,
                PreferenceSource::SuggestedFromChat {
                    conversation_label: conversation_label.to_owned(),
                },
            )?;
            p.add_or_update_item(item.clone());
            Ok(item)
        })
    }

    pub fn set_preference_enabled(&self, id: Uuid, enabled: bool) -> Result<(), ServiceError> {
        self.commit_preferences(|p| Ok(p.set_item_enabled(id, enabled)?))
    }

    pub fn edit_approved_preference(
        &self,
        original: &PreferenceItem,
        text: &str,
        category: AiProfileCategory,
    ) -> Result<(), ServiceError> {
        let text = scrub_and_validate_text(text, "preference")?;
        if text.chars().count() > MAX_SHORT_PREFERENCE_CHARS {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Keep this preference to {MAX_SHORT_PREFERENCE_CHARS} characters or fewer."
            )));
        }
        self.commit_rev(|p| {
            let item = approved_item_mut(p, original.id)?;
            if item.text != original.text || item.category != original.category {
                return Err(ServiceError::ExecutionBlocked(
                    "This preference changed. Reopen it before editing.".into(),
                ));
            }
            item.text = text;
            item.category = category;
            item.updated_at = Utc::now();
            Ok(())
        })
    }

    pub fn set_preference_local_chat(&self, id: Uuid, enabled: bool) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            let item = approved_item_mut(p, id)?;
            if enabled {
                item.scopes.insert(PreferenceScope::LocalChat);
            } else {
                item.scopes.remove(&PreferenceScope::LocalChat);
            }
            item.updated_at = Utc::now();
            Ok(())
        })
    }

    /// Field-scoped mutation for Chat personalization toggle (avoids stale read-modify-write).
    pub fn set_chat_personalization_enabled(&self, enabled: bool) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            p.chat_personalization_enabled = enabled;
            Ok(())
        })
    }

    /// Field-scoped mutation for Local Agent personalization toggle (avoids stale read-modify-write).
    pub fn set_agent_personalization_enabled(&self, enabled: bool) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            p.agent_personalization_enabled = enabled;
            Ok(())
        })
    }

    /// Field-scoped mutation for an AI Profile category toggle.
    pub fn set_preference_category_enabled(
        &self,
        category: AiProfileCategory,
        enabled: bool,
    ) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            if enabled {
                p.enabled_categories.insert(category);
            } else {
                p.enabled_categories.remove(&category);
            }
            Ok(())
        })
    }

    /// Deletes a saved preference item and invalidates any stale share plans.
    pub fn delete_preference_item(&self, id: Uuid) -> Result<(), ServiceError> {
        self.commit_rev(|p| remove_matching(&mut p.items, id, |item| item.id == id))
    }

    /// Field-scoped enable/disable toggle for an optional guide.
    pub fn set_guide_enabled(&self, id: &str, enabled: bool) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            let guide = guide_mut(p, id)?;
            guide.enabled = enabled;
            guide.updated_at = Utc::now();
            if !enabled {
                p.active_agent_guide_id.take_if(|active| active == id);
            }
            Ok(())
        })
    }

    pub fn set_personalization_toggles(
        &self,
        chat_enabled: bool,
        agent_enabled: bool,
    ) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            p.chat_personalization_enabled = chat_enabled;
            p.agent_personalization_enabled = agent_enabled;
            Ok(())
        })
    }

    pub fn set_active_agent_guide(&self, guide_id: Option<String>) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            if let Some(gid) = &guide_id
                && !p.guides.iter().any(|guide| {
                    guide.id == *gid && guide.status == PreferenceStatus::Approved && guide.enabled
                })
            {
                return Err(PreferencesError::NotFound(gid.clone()).into());
            }
            p.active_agent_guide_id = guide_id;
            Ok(())
        })
    }

    pub fn approve_guide(&self, id: &str) -> Result<(), ServiceError> {
        self.commit_preferences(|p| Ok(p.approve_guide(id)?))
    }

    /// Approves a pending guide with optional edited body text (lossless up to `MAX_GUIDE_BODY_BYTES`).
    pub fn approve_guide_with_body(
        &self,
        id: &str,
        edited_body: Option<&str>,
    ) -> Result<PreferenceGuide, ServiceError> {
        self.commit_preferences(|p| approve_guide_body_in_doc(p, id, edited_body))
    }

    /// Atomically approves a pending guide (with optional edited body), enables Local Cloak Agent
    /// personalization, and selects it as the active agent guide in a single persisted write.
    pub fn approve_pending_guide_for_agent(
        &self,
        id: &str,
        edited_body: Option<&str>,
    ) -> Result<PreferenceGuide, ServiceError> {
        self.commit_preferences(|proposed| {
            let saved = approve_guide_body_in_doc(proposed, id, edited_body)?;
            proposed.agent_personalization_enabled = true;
            proposed.active_agent_guide_id = Some(saved.id.clone());
            Ok(saved)
        })
    }

    /// Deletes a local manual guide and clears active selection if needed.
    pub fn delete_guide(&self, id: &str) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            remove_matching(&mut p.guides, id, |guide| guide.id == id)?;
            p.active_agent_guide_id.take_if(|active| active == id);
            Ok(())
        })
    }

    pub fn dismiss_guide(&self, id: &str) -> Result<(), ServiceError> {
        self.commit_preferences(|p| Ok(p.dismiss_guide(id)?))
    }

    pub fn set_preference_share_target(
        &self,
        id: Uuid,
        app: ShareTargetApp,
        allowed: bool,
    ) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            let item = p
                .items
                .iter_mut()
                .find(|i| i.id == id)
                .ok_or_else(|| PreferencesError::NotFound(id.to_string()))?;
            if allowed {
                item.scopes.insert(PreferenceScope::ShareableExternal);
                item.approved_share_targets.insert(app);
            } else {
                item.approved_share_targets.remove(&app);
                if item.approved_share_targets.is_empty() {
                    item.scopes.remove(&PreferenceScope::ShareableExternal);
                }
            }
            item.updated_at = Utc::now();
            Ok(())
        })
    }

    pub fn preview_preferences_for(
        &self,
        req: &ResolveRequest,
    ) -> Result<PreferencesPreview, ServiceError> {
        Ok(preview_preferences(&self.lock_inner().preferences, req)?)
    }

    pub fn resolve_preferences_for(
        &self,
        req: &ResolveRequest,
    ) -> Result<ResolvedPreferences, ServiceError> {
        Ok(resolve_preferences(&self.lock_inner().preferences, req)?)
    }

    /// Previews eligibility without sending a request.
    pub fn provenance_breakdown(
        &self,
        req: &ResolveRequest,
    ) -> Result<PreferenceProvenanceReport, ServiceError> {
        let tid = self.lock_inner().workspace_agent.active_thread_id.clone();
        self.provenance_breakdown_for_thread(&tid, req)
    }

    /// Thread-scoped plain-English provenance report using the same note-budget rule as Local Ask.
    pub fn provenance_breakdown_for_thread(
        &self,
        thread_id: &str,
        req: &ResolveRequest,
    ) -> Result<PreferenceProvenanceReport, ServiceError> {
        let (doc, notes, isolated) = {
            let state = self.lock_inner();
            let iso = state
                .workspace_agent
                .thread_by_id(thread_id)
                .is_some_and(|t| t.exclude_personal_context);
            (
                state.preferences.clone(),
                chat_notes_for_thread(&state, thread_id),
                iso,
            )
        };
        let resolved = resolve_preferences(&doc, req)?;
        let mut estimated_bytes = resolved.estimated_bytes;
        let mut included: Vec<_> = resolved
            .selected_items
            .into_iter()
            .map(|item| ProvenanceRow {
                id: item.id,
                label: item.label,
                text_preview: item.text,
                source_label: item.source_label,
                reason_detail: if item.kind == "guide" {
                    "Selected guide. It grants no tool permissions.".into()
                } else {
                    "Approved, enabled and within the size limit.".into()
                },
                bytes: item.bytes,
            })
            .collect();
        let mut available = Vec::new();
        let mut excluded = Vec::new();
        let mut used = included
            .iter()
            .fold(0, |n, row| chat_pref_bytes_after(n, &row.text_preview));
        for note in notes {
            let mut bytes = 0;
            let (rows, detail) = if req.destination == ResolutionDestination::LocalCloakAgent {
                (
                    &mut available,
                    "Session-only note for Local Chat (not sent to Local Agent).",
                )
            } else if isolated {
                (&mut excluded, "Excluded for isolated work thread.")
            } else if !resolved.personalization_active {
                (
                    &mut excluded,
                    "Excluded because Chat personalization is turned off.",
                )
            } else if include_chat_note(&mut used, &note, req.budget_bytes) {
                estimated_bytes = estimated_bytes.max(used);
                bytes = 2 + note.text.len();
                (&mut included, "Included for this chat session only.")
            } else {
                (
                    &mut excluded,
                    "Excluded because it exceeds the local chat preference budget.",
                )
            };
            rows.push(ProvenanceRow {
                id: format!("chat-only:{}", note.id),
                label: "Just this chat".into(),
                text_preview: note.text,
                source_label: format!("Temporary note · {}", note.created_at),
                reason_detail: detail.into(),
                bytes,
            });
        }
        for om in resolved.omitted_items {
            let (text, source_label) = preference_details(&doc, &om.id);
            let text_preview = if om.reason == OmitReason::SecretBlocked {
                "[redacted secret-like item]".to_owned()
            } else {
                text.to_owned()
            };
            let row = ProvenanceRow {
                id: om.id,
                label: om.label,
                text_preview,
                source_label,
                reason_detail: om.detail,
                bytes: 0,
            };
            match om.reason {
                OmitReason::GuideNotSelected | OmitReason::ScopeExcluded => available.push(row),
                _ => excluded.push(row),
            }
        }

        let destination_label = match req.destination {
            ResolutionDestination::LocalCloakAgent => "Local Cloak Agent".into(),
            ResolutionDestination::LocalChat => "Local Chat".into(),
        };

        Ok(PreferenceProvenanceReport {
            destination_label,
            personalization_active: resolved.personalization_active,
            revision: resolved.revision,
            estimated_bytes,
            budget_bytes: req.budget_bytes,
            estimated_tokens: estimated_bytes.div_ceil(4),
            included,
            available,
            excluded,
            warnings: resolved.warnings,
        })
    }

    /// Runs the two-tool (`read_file` + `propose_patch`) Juniper Pottery check without ever
    /// auto-writing files.
    pub fn run_juniper_pottery_check(
        &self,
        req_override: Option<ResolveRequest>,
    ) -> Result<JuniperAgentRun, ServiceError> {
        let mut state = self.unlocked_preference_session("running the Juniper check")?;
        let req = req_override.unwrap_or_else(|| {
            ResolveRequest::for_local_agent(state.preferences.active_agent_guide_id.clone())
        });
        let run = execute_juniper_pottery_check(&state.preferences, &state.juniper_project, &req)?;
        state.last_juniper_run = Some(run.clone());
        Ok(run)
    }

    /// Explicitly applies the proposed Juniper Pottery patch after verifying revision and file hash.
    pub fn apply_juniper_patch(
        &self,
        run_id: &str,
        expected_revision: &str,
    ) -> Result<JuniperAgentRun, ServiceError> {
        let state = &mut *self.unlocked_preference_session("applying Juniper changes")?;
        let mut run = state.juniper_run(run_id)?;
        apply_juniper_run_patch(
            &state.preferences,
            &mut state.juniper_project,
            &mut run,
            expected_revision,
        )?;
        state.last_juniper_run = Some(run.clone());
        Ok(run)
    }

    /// Revokes the demo revision, turns off Agent personalization, requests Stop across
    /// chats, invalidates pending edits and clears temporary notes.
    pub fn revoke_active_agent_preferences(
        &self,
        run_id: &str,
    ) -> Result<JuniperAgentRun, ServiceError> {
        let mut state = self.lock_inner();
        let mut run = state.juniper_run(run_id)?;
        let mut proposed = state.preferences.clone();
        proposed.revoke_revision(run.pinned_revision.clone());
        proposed.agent_personalization_enabled = false;
        let new_rev = proposed.revision_counter;
        state.persist_preferences(proposed)?;
        state.workspace_agent.enforce_preference_revocation(new_rev);
        clear_all_chat_notes(&mut state);
        revoke_juniper_run(&mut run);
        state.last_juniper_run = Some(run.clone());
        broadcast_workspace_update(&mut state, None);
        Ok(run)
    }

    /// Immediate global preference revocation: invalidates active runs, derived caches,
    /// ephemeral session notes, pending Juniper patches, and staged share plans.
    pub fn revoke_all_active_preferences(
        &self,
        reason: &str,
    ) -> Result<RevocationReport, ServiceError> {
        let mut state = self.lock_inner();
        let mut revs_to_revoke = BTreeSet::new();
        for req in [
            ResolveRequest::for_local_agent(state.preferences.active_agent_guide_id.clone()),
            ResolveRequest::for_local_chat(),
        ] {
            if let Ok(res) = resolve_preferences(&state.preferences, &req) {
                revs_to_revoke.insert(res.revision);
            }
        }
        let mut proposed = state.preferences.clone();
        if let Some(run) = &state.last_juniper_run {
            revs_to_revoke.insert(run.pinned_revision.clone());
        }
        let revoked_count = revs_to_revoke.len();
        for rev in revs_to_revoke {
            proposed.revoke_revision(rev);
        }
        proposed.chat_personalization_enabled = false;
        proposed.agent_personalization_enabled = false;
        let new_rev = proposed.revision_counter;
        let invalidated_share_plan = state.pending_share_plan.is_some();
        let invalidated_juniper_run = state.last_juniper_run.is_some();
        state.persist_preferences(proposed)?;
        if let Some(run) = &mut state.last_juniper_run {
            revoke_juniper_run(run);
        }
        state.workspace_agent.enforce_preference_revocation(new_rev);
        let cleared_ephemeral_count = clear_all_chat_notes(&mut state);
        broadcast_workspace_update(&mut state, None);
        drop(state);

        let why = if reason.trim().is_empty() {
            "Revoked active preferences."
        } else {
            reason.trim()
        };
        Ok(RevocationReport {
            new_revision_counter: new_rev,
            revoked_revisions_count: revoked_count,
            cleared_ephemeral_count,
            invalidated_juniper_run,
            invalidated_share_plan,
            notice: format!(
                "{why} Active runs and caches were invalidated (rev {new_rev}). \
                 Changes apply to new conversations; revocation cannot retract copies \
                 already saved in another app."
            ),
        })
    }

    /// Host-only read-only Onefold folder inspection (never auto-discovers `$HOME`).
    pub fn inspect_onefold_folder(
        &self,
        explicit_home_dir: &Path,
        explicit_config_dir: &Path,
        explicit_data_dir: &Path,
        explicit_t3_dir: &Path,
    ) -> Result<OnefoldImportPreview, ServiceError> {
        Ok(inspect_onefold_folder_readonly(
            explicit_home_dir,
            explicit_config_dir,
            explicit_data_dir,
            explicit_t3_dir,
        )?)
    }

    /// Strictly read-only Onefold v0.2.3 folder preview for a user-selected directory.
    ///
    /// Never writes external instruction files, never installs the Onefold CLI, never runs T3
    /// discovery, and surfaces resolved layers, conflicts, excluded references, and Pi boundaries.
    pub fn inspect_onefold_folder_root(
        &self,
        folder: &Path,
    ) -> Result<OnefoldImportPreviewWithConflicts, ServiceError> {
        if !folder.is_dir() {
            return Err(PreferencesError::Onefold(format!(
                "Selected Onefold folder does not exist or is not a directory: {}",
                folder.display()
            ))
            .into());
        }
        verify_onefold_dir_has_no_escaping_symlinks(folder)?;
        let (doc, isolated_root) = {
            let state = self.lock_inner();
            (
                state.preferences.clone(),
                state.cloak_onefold_data_dir.join("readonly_probe_isolated"),
            )
        };
        let preview = inspect_onefold_folder_readonly(
            &isolated_root.join("home"),
            folder,
            &isolated_root.join("data"),
            &isolated_root.join("t3_disabled"),
        )?;

        let mut conflicts = Vec::new();
        let mut report = |kind: &str, target: &str, detail: String| {
            conflicts.push(OnefoldConflictItem {
                kind: kind.into(),
                target: target.into(),
                detail,
            });
        };
        let existing_text: BTreeSet<_> = doc
            .items
            .iter()
            .map(|item| normalize_ws_lower(&item.text))
            .collect();
        for frag in &preview.core_fragments {
            for (_, clean) in onefold_lines(&frag.text) {
                let chars = clean.chars().count();
                if existing_text.contains(&normalize_ws_lower(clean)) {
                    report(
                        "duplicate_core",
                        &frag.layer_label,
                        format!("Already exists locally (skipped cleanly on import): {clean:.72}"),
                    );
                } else if chars > MAX_SHORT_PREFERENCE_CHARS {
                    report(
                        "long_core_entry",
                        &frag.layer_label,
                        format!(
                            "Long entry ({chars} chars > 500) will be preserved losslessly as a full-length guide instead of truncating."
                        ),
                    );
                }
            }
        }
        for cand in &preview.guide_candidates {
            if let Some(existing) = doc.guides.iter().find(|guide| guide.id == cand.id) {
                let same_source = matches!(
                    &existing.source,
                    GuideSource::OnefoldLocalCopy { original_path, .. }
                        if original_path == &cand.source_path
                );
                if same_source && existing.body_sha256 != cand.sha256 {
                    report("upstream_changed", &cand.id,
                        "Upstream file changed since last import — will stage as Pending for fresh review.".into());
                } else if !same_source {
                    report("id_collision", &cand.id,
                        "Matches an existing local guide ID — import keeps BOTH under a separate ID.".into());
                }
            }
            if !cand.restricted_runtimes.is_empty() {
                let has_pi = cand
                    .restricted_runtimes
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case("pi"));
                let pi_suffix = if has_pi {
                    " Standalone Pi targets never grant access to embedded Nanocode."
                } else {
                    ""
                };
                report(
                    "runtime_scoped",
                    &cand.id,
                    format!(
                        "Scoped to external runtime ({}) — excluded unless explicitly selected as a local copy.{pi_suffix}",
                        cand.restricted_runtimes.join(", ")
                    ),
                );
            }
        }
        let count = preview.excluded_references_count;
        if count > 0 {
            let noun = if count == 1 { "file" } else { "files" };
            report(
                "references_excluded",
                "references/",
                format!("{count} reference {noun} excluded by default for safety."),
            );
        }

        Ok(OnefoldImportPreviewWithConflicts {
            preview,
            conflicts,
            standalone_pi_notice:
                "Onefold v0.2.3 read-only import: standalone Pi targets never grant access \
                to embedded Nanocode. Cloak never writes external instruction files or \
                installs the Onefold CLI."
                    .to_owned(),
            read_only_verified: true,
        })
    }

    pub fn accept_onefold_import(
        &self,
        preview: &OnefoldImportPreview,
        selected_core_indices: &BTreeSet<usize>,
        selected_guide_ids: &BTreeSet<String>,
        auto_approve: bool,
    ) -> Result<(usize, usize), ServiceError> {
        self.commit_preferences(|proposed| {
            // Separate >500-char core lines so they are preserved losslessly as full-length guides
            // instead of being truncated at 500 chars by `PreferenceItem::new_candidate`.
            let mut short_preview = preview.clone();
            let mut extra_long_guides = 0;
            let status = if auto_approve {
                PreferenceStatus::Approved
            } else {
                PreferenceStatus::Pending
            };
            for frag in &mut short_preview.core_fragments {
                if !selected_core_indices.contains(&frag.index) {
                    continue;
                }
                let mut kept_short_lines = Vec::new();
                for (raw, clean) in onefold_lines(&frag.text) {
                    if clean.chars().count() <= MAX_SHORT_PREFERENCE_CHARS {
                        kept_short_lines.push(raw);
                        continue;
                    }
                    let body_sha = sha256_prefixed(clean);
                    let already = proposed.guides.iter().any(|guide| matches!(
                        &guide.source,
                        GuideSource::OnefoldLocalCopy { original_path, original_sha256, .. }
                            if original_path == &frag.source_path && original_sha256 == &body_sha
                    ));
                    if already || clean.len() > MAX_GUIDE_BODY_BYTES {
                        continue;
                    }
                    let mut guide = build_lossless_guide(clean, status);
                    guide.source = GuideSource::OnefoldLocalCopy {
                        original_path: frag.source_path.clone(),
                        layer_label: frag.layer_label.clone(),
                        original_sha256: body_sha,
                        repurposed_from_runtimes: Vec::new(),
                    };
                    proposed.upsert_guide(guide);
                    extra_long_guides += 1;
                }
                frag.text = kept_short_lines.join("\n");
            }

            let (items_added, guides_added) = accept_onefold_import(
                proposed,
                &short_preview,
                selected_core_indices,
                selected_guide_ids,
                auto_approve,
            )?;
            Ok((items_added, guides_added + extra_long_guides))
        })
    }

    /// Re-inspects `preview.config_dir` read-only and commits selected items only if the folder's
    /// `input_sha256` still matches `preview.input_sha256`. When the source changed during review,
    /// leaves existing preferences untouched and returns [`OnefoldAcceptOutcome::Stale`].
    pub fn accept_onefold_import_if_unchanged(
        &self,
        preview: &OnefoldImportPreview,
        selected_core_indices: &BTreeSet<usize>,
        selected_guide_ids: &BTreeSet<String>,
        auto_approve: bool,
    ) -> Result<OnefoldAcceptOutcome, ServiceError> {
        drop(self.unlocked_preference_session("importing preferences")?);
        let fresh = self.inspect_onefold_folder_root(Path::new(&preview.config_dir))?;
        if fresh.preview.input_sha256 != preview.input_sha256 {
            return Ok(OnefoldAcceptOutcome::Stale {
                refreshed: Box::new(fresh),
            });
        }
        let (items, guides) = self.accept_onefold_import(
            &fresh.preview,
            selected_core_indices,
            selected_guide_ids,
            auto_approve,
        )?;
        Ok(OnefoldAcceptOutcome::Imported { items, guides })
    }

    /// Host-only preview for sharing approved preferences to external apps in the isolated home.
    pub fn plan_external_share(
        &self,
        target_apps: &[ShareTargetApp],
    ) -> Result<SharePlanPreview, ServiceError> {
        let mut state = self.lock_inner();
        let pending = plan_share_to_apps(
            &state.preferences,
            target_apps,
            &state.disposable_apps_home,
            &state.cloak_onefold_data_dir,
        )?;
        let preview = pending.preview.clone();
        state.pending_share_plan = Some(pending);
        Ok(preview)
    }

    pub fn apply_external_share(
        &self,
        plan_id: &str,
        expected_digest: &str,
        owner_approved: bool,
    ) -> Result<ShareApplyResult, ServiceError> {
        let mut state = self.unlocked_preference_session("sharing preferences")?;
        let pending = state
            .pending_share_plan
            .take_if(|plan| plan.preview.plan_id == plan_id)
            .ok_or_else(|| PreferencesError::SharePlanNotFound(plan_id.to_owned()))?;
        if pending.preview.source_revision_counter != state.preferences.revision_counter {
            return Err(PreferencesError::SharePlanDigestMismatch.into());
        }
        drop(state);
        Ok(apply_share_plan(pending, expected_digest, owner_approved)?)
    }

    pub fn check_external_share(&self) -> Result<ShareCheckReport, ServiceError> {
        let state = self.lock_inner();
        Ok(check_shared_targets(
            &state.disposable_apps_home,
            &state.cloak_onefold_data_dir,
        )?)
    }

    pub fn plan_external_remove(&self) -> Result<RemovePlanPreview, ServiceError> {
        let state = self.lock_inner();
        Ok(plan_remove_targets(
            &state.disposable_apps_home,
            &state.cloak_onefold_data_dir,
        )?)
    }

    pub fn apply_external_remove(
        &self,
        owner_approved: bool,
    ) -> Result<RemoveResult, ServiceError> {
        let (home, data_dir) = {
            let state = self.unlocked_preference_session("removing shared preferences")?;
            (
                state.disposable_apps_home.clone(),
                state.cloak_onefold_data_dir.clone(),
            )
        };
        Ok(apply_remove_plan(&home, &data_dir, owner_approved)?)
    }
}

fn sha256_prefixed(text: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(text.as_bytes())))
}

fn scrub_and_validate_text(raw: &str, kind_label: &str) -> Result<String, ServiceError> {
    let scrubbed = PrivacyShield::scrub_secrets(raw)
        .0
        .replace("\r\n", "\n")
        .trim()
        .to_owned();
    if scrubbed.is_empty() {
        return Err(PreferencesError::EmptyText.into());
    }
    if scrubbed.len() > MAX_GUIDE_BODY_BYTES {
        return Err(PreferencesError::InvalidGuide(format!(
            "{kind_label} exceeds maximum size of {MAX_GUIDE_BODY_BYTES} bytes"
        ))
        .into());
    }
    Ok(scrubbed)
}

fn remove_matching<T>(
    entries: &mut Vec<T>,
    id: impl ToString,
    matches: impl Fn(&T) -> bool,
) -> Result<(), ServiceError> {
    let before = entries.len();
    entries.retain(|entry| !matches(entry));
    (entries.len() < before)
        .then_some(())
        .ok_or_else(|| PreferencesError::NotFound(id.to_string()).into())
}

fn approved_item_mut(
    doc: &mut PreferencesDocument,
    id: Uuid,
) -> Result<&mut PreferenceItem, ServiceError> {
    doc.items
        .iter_mut()
        .find(|item| item.id == id && item.status == PreferenceStatus::Approved)
        .ok_or_else(|| {
            ServiceError::ExecutionBlocked("This preference is no longer available.".into())
        })
}

fn guide_mut<'a>(
    doc: &'a mut PreferencesDocument,
    id: &str,
) -> Result<&'a mut PreferenceGuide, PreferencesError> {
    doc.guides
        .iter_mut()
        .find(|guide| guide.id == id)
        .ok_or_else(|| PreferencesError::NotFound(id.to_owned()))
}

fn approve_guide_body_in_doc(
    doc: &mut PreferencesDocument,
    id: &str,
    edited_body: Option<&str>,
) -> Result<PreferenceGuide, ServiceError> {
    let guide = guide_mut(doc, id)?;
    if let Some(raw) = edited_body {
        let scrubbed = scrub_and_validate_text(raw, "guide")?;
        guide.body_sha256 = sha256_prefixed(&scrubbed);
        if guide.id.starts_with("profile-long-") {
            guide.when = long_profile_description(&scrubbed);
        }
        guide.body = scrubbed;
    }
    guide.status = PreferenceStatus::Approved;
    guide.enabled = true;
    guide.updated_at = Utc::now();
    let out = guide.clone();
    doc.revision_counter = doc.revision_counter.saturating_add(1);
    Ok(out)
}

fn long_profile_description(body: &str) -> String {
    format!(
        "Saved How I Work entry ({} chars, preserved losslessly without truncation)",
        body.chars().count()
    )
}

fn build_lossless_guide(body: &str, status: PreferenceStatus) -> PreferenceGuide {
    let category = AiProfileCategory::HowIWork.title();
    let body_sha256 = sha256_prefixed(body);
    let title_preview = body.lines().next().unwrap_or(category);
    PreferenceGuide {
        id: format!("profile-long-{}", Uuid::new_v4().simple()),
        title: format!("{category} · {title_preview:.48}"),
        when: long_profile_description(body),
        inline_hint: Some("Preserved whole across Swift 500-char & Rust 1,200-char stores.".into()),
        body: body.to_owned(),
        status,
        enabled: status == PreferenceStatus::Approved,
        scopes: BTreeSet::from([PreferenceScope::OnThisDeviceCloakAgent]),
        approved_share_targets: BTreeSet::new(),
        source: GuideSource::LocalManual,
        body_sha256,
        references_excluded: false,
        updated_at: Utc::now(),
    }
}

fn preference_details<'a>(doc: &'a PreferencesDocument, id: &str) -> (&'a str, String) {
    if let Some(guide_id) = id.strip_prefix("guide:") {
        let Some(guide) = doc.guides.iter().find(|guide| guide.id == guide_id) else {
            return ("", "Optional guide".into());
        };
        let source = match &guide.source {
            GuideSource::LocalManual => "Optional guide · Local".into(),
            GuideSource::OnefoldLocalCopy { layer_label, .. } => {
                format!("Optional guide · Onefold ({layer_label})")
            }
        };
        return (&guide.body, source);
    }
    match doc.items.iter().find(|item| item.id.to_string() == id) {
        Some(item) => (&item.text, item.source.display_label()),
        None => ("", "AI Profile".into()),
    }
}
