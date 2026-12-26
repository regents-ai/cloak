//! Host-owned AI Profile & Onefold v0.2.3 Portable Preferences domain methods on `DesktopService`.

use chrono::Utc;
use cloak_core::ai_profile::AiProfileCategory;
use cloak_core::privacy_shield::PrivacyShield;
use cloak_preferences::model::{MAX_GUIDE_BODY_BYTES, MAX_SHORT_PREFERENCE_CHARS};
use cloak_preferences::{
    self as cp, GuideSource, OmitReason, OnefoldImportPreview, PreferenceGuide, PreferenceItem,
    PreferenceScope, PreferenceSource, PreferenceStatus, PreferencesDocument, PreferencesError,
    PreferencesPreview, RemovePlanPreview, RemoveResult, ResolutionDestination, ResolveRequest,
    ShareApplyResult, ShareCheckReport, SharePlanPreview, ShareTargetApp,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use uuid::Uuid;

use crate::domains::types::{SaveAckScope, ServiceError};
use crate::domains::workspace_agent::saved_chat::matches_scope;
use crate::preferences::{
    JUNIPER_REVOKED_NOTICE, JuniperAgentRun, apply_juniper_run_patch, execute_juniper_pottery_check,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliberateCaptureProposal {
    pub proposed_text: String,
    pub project_fact_warning: Option<String>,
}

pub enum PendingPreference<'a> {
    Candidate(Uuid),
    Guide(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LosslessSaveOutcome {
    ShortItem(PreferenceItem),
    LongGuide(PreferenceGuide),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnefoldConflictItem {
    pub kind: String,
    pub target: String,
    pub detail: String,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnefoldImportPreviewWithConflicts {
    pub preview: OnefoldImportPreview,
    pub conflicts: Vec<OnefoldConflictItem>,
    pub standalone_pi_notice: String,
    pub read_only_verified: bool,
}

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

fn chat_note_key(g: &ServiceInner, tid: &str) -> Option<(String, u64)> {
    g.workspace_agent
        .thread_by_id(tid)
        .map(|t| (t.id.clone(), t.thread_generation))
}

pub(crate) fn chat_notes_for_thread(g: &ServiceInner, tid: &str) -> Vec<EphemeralChatPreference> {
    chat_note_key(g, tid)
        .and_then(|k| g.ephemeral_chat_notes.get(&k))
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn clear_chat_notes_for_thread(g: &mut ServiceInner, tid: &str) {
    g.ephemeral_chat_notes.retain(|(id, _), _| id != tid);
}

pub(crate) fn clear_all_chat_notes(g: &mut ServiceInner) -> usize {
    let n = g.ephemeral_chat_notes.values().map(Vec::len).sum();
    g.ephemeral_chat_notes.clear();
    n
}

fn chat_pref_bytes_after(used: usize, text: &str) -> usize {
    used + if used == 0 {
        CHAT_PREFS_HEADER.len()
    } else {
        1
    } + 2
        + text.len()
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
    budget: usize,
) -> (Vec<EphemeralChatPreference>, Vec<EphemeralChatPreference>) {
    let mut used = base_items
        .iter()
        .fold(0, |n, t| chat_pref_bytes_after(n, t));
    notes
        .iter()
        .cloned()
        .partition(|n| include_chat_note(&mut used, n, budget))
}

fn strip_capture_prefix(raw: &str) -> String {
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
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    for p in PREFIXES {
        if lower.starts_with(p) {
            let mut chars = trimmed[p.len()..].trim().chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_uppercase(), chars.as_str());
            }
        }
    }
    trimmed.to_owned()
}

fn contains_clock_time(lower: &str) -> bool {
    let b = lower.as_bytes();
    b.iter().enumerate().any(|(i, c)| {
        c.is_ascii_digit()
            && match &b[i + 1..] {
                [b':', b'0'..=b'9', b'0'..=b'9', ..] => true,
                [b'a' | b'p', b'm', rest @ ..] | [b' ', b'a' | b'p', b'm', rest @ ..] => {
                    rest.first().is_none_or(|n| !n.is_ascii_alphanumeric())
                }
                _ => false,
            }
    })
}

fn detect_project_or_oneoff_fact(text: &str) -> Option<String> {
    const KW: &[&str] = &[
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
    ];
    let lower = text.to_ascii_lowercase();
    (contains_clock_time(&lower) || KW.iter().any(|k| lower.contains(k))).then(|| {
        concat!(
            "This looks like a project detail, event time, or one-off instruction. ",
            "Keep project facts in your project folder or choose 'Just this chat' ",
            "instead of saving a standing preference."
        )
        .to_owned()
    })
}

fn verify_onefold_dir_has_no_escaping_symlinks(folder: &Path) -> Result<(), PreferencesError> {
    let meta = std::fs::symlink_metadata(folder)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(PreferencesError::Onefold(format!(
            "Selected Onefold folder must be a real directory (not a symlink): {}",
            folder.display()
        )));
    }
    let canon = std::fs::canonicalize(folder)?;
    let (mut stack, mut visited) = (vec![(folder.to_path_buf(), 0usize)], 0usize);
    while let Some((dir, depth)) = stack.pop() {
        if depth > 8 || visited > 2_048 {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for p in rd.flatten().map(|e| e.path()) {
            visited += 1;
            if visited > 2_048 {
                break;
            }
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if m.file_type().is_symlink() {
                if !std::fs::canonicalize(&p).is_ok_and(|t| t.starts_with(&canon)) {
                    return Err(PreferencesError::Onefold(format!(
                        "Refused Onefold folder containing symlink escaping the selected directory: {}",
                        p.display()
                    )));
                }
            } else if m.is_dir() {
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
    (run.patch_invalidated, run.revoked, run.notice) =
        (true, true, Some(JUNIPER_REVOKED_NOTICE.to_owned()));
}

fn prov_row(
    id: String,
    label: impl Into<String>,
    text_preview: String,
    source_label: String,
    reason_detail: impl Into<String>,
    bytes: usize,
) -> ProvenanceRow {
    ProvenanceRow {
        id,
        label: label.into(),
        text_preview,
        source_label,
        reason_detail: reason_detail.into(),
        bytes,
    }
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
            .filter(|r| r.run_id == id)
            .cloned()
            .ok_or_else(|| ServiceError::NotFound(id.to_owned()))
    }

    fn apply_revocation(
        &mut self,
        revs: impl IntoIterator<Item = String>,
        disable_chat: bool,
    ) -> Result<(u64, usize), ServiceError> {
        let mut p = self.preferences.clone();
        revs.into_iter().for_each(|r| p.revoke_revision(r));
        if disable_chat {
            p.chat_personalization_enabled = false;
        }
        p.agent_personalization_enabled = false;
        let rev = p.revision_counter;
        self.persist_preferences(p)?;
        self.workspace_agent.enforce_preference_revocation(rev);
        Ok((rev, clear_all_chat_notes(self)))
    }
}

macro_rules! inner_clone_getters {
    ($($vis:vis fn $name:ident(&self) -> $ret:ty { $field:ident })+) => {
        $($vis fn $name(&self) -> $ret { self.lock_inner().$field.clone() })+
    };
}

macro_rules! pref_commit_ops {
    ($(pub fn $name:ident(&self $(, $arg:ident : $ty:ty)*) => $mode:ident |$p:ident| $body:expr;)+) => {
        $(pub fn $name(&self $(, $arg: $ty)*) -> Result<(), ServiceError> { self.$mode(|$p| $body) })+
    };
}

impl DesktopService {
    inner_clone_getters! {
        pub fn preferences_snapshot(&self) -> PreferencesDocument { preferences }
        pub fn disposable_apps_home(&self) -> PathBuf { disposable_apps_home }
        pub fn cloak_onefold_data_dir(&self) -> PathBuf { cloak_onefold_data_dir }
        pub fn last_juniper_run(&self) -> Option<JuniperAgentRun> { last_juniper_run }
    }

    pub fn quarantined_spend_ledger(&self) -> Option<PathBuf> {
        self.door_spend_sink()?
            .quarantined_spend_ledger()
            .filter(|p| p.symlink_metadata().is_ok_and(|m| m.is_file()))
    }

    fn active_thread_id(&self) -> String {
        self.lock_inner().workspace_agent.active_thread_id.clone()
    }

    fn unlocked_pref(&self, action: &str) -> Result<MutexGuard<'_, ServiceInner>, ServiceError> {
        let g = self.lock_inner();
        if g.meta.locked {
            return Err(ServiceError::Locked(format!(
                "Unlock Cloak before {action}."
            )));
        }
        Ok(g)
    }

    fn external_share_dirs(
        &self,
        unlock: Option<&str>,
    ) -> Result<(PathBuf, PathBuf), ServiceError> {
        let g = match unlock {
            Some(a) => self.unlocked_pref(a)?,
            None => self.lock_inner(),
        };
        Ok((
            g.disposable_apps_home.clone(),
            g.cloak_onefold_data_dir.clone(),
        ))
    }

    fn commit_preferences<T>(
        &self,
        mutate: impl FnOnce(&mut PreferencesDocument) -> Result<T, ServiceError>,
    ) -> Result<T, ServiceError> {
        let mut g = self.unlocked_pref("updating preferences")?;
        let mut proposed = g.preferences.clone();
        let out = mutate(&mut proposed)?;
        g.persist_preferences(proposed)?;
        broadcast_workspace_update(&mut g, None);
        Ok(out)
    }

    /// Exports and Inbox notes always enter the same review queue as local suggestions.
    pub fn review_conversation_export(
        &self,
        generation: u64,
        path: &std::path::Path,
    ) -> Result<String, String> {
        use cloak_core::{
            ai_profile::MAX_PROFILE_IMPORT_BYTES, conversation_export, private_inbox, storage,
        };
        if private_inbox::is_refused_secret_file(path)
            || storage::reject_symlink_path(path).is_err()
        {
            return Err("Choose an original conversation export.".into());
        }
        let raw = storage::read_bounded_regular_file_if_present(
            path,
            MAX_PROFILE_IMPORT_BYTES as u64,
            "conversation export",
        )
        .map_err(|e| e.to_string())?
        .ok_or("The export moved. Choose it again.")?;
        let suggestions = conversation_export::suggestions(&raw)?;
        if suggestions.items.is_empty() {
            return Ok("No preferences found in your messages.".into());
        }
        let count = self
            .suggest_local_preferences(generation, suggestions.source, suggestions.items)
            .map_err(|e| e.to_string())?;
        Ok(match count {
            0 => "These preferences are already in your profile.".into(),
            1 => "1 suggestion to review".into(),
            n => format!("{n} suggestions to review"),
        })
    }

    pub fn suggest_local_preferences(
        &self,
        generation: u64,
        source: &str,
        items: Vec<(AiProfileCategory, String)>,
    ) -> Result<usize, ServiceError> {
        let mut g = self.unlocked_pref("reviewing suggestions")?;
        if g.meta.service_generation != generation {
            return Err(ServiceError::ExecutionBlocked(
                "Reopen AI Profile to continue.".into(),
            ));
        }
        let mut doc = g.preferences.clone();
        let mut added = 0;
        for (category, text) in items {
            let text = PrivacyShield::scrub_secrets(text.trim()).0;
            if text.is_empty() || doc.items.iter().any(|p| p.text == text) {
                continue;
            }
            let item = PreferenceItem::new_candidate(
                category,
                text,
                PreferenceScope::LocalChat,
                PreferenceSource::SuggestedFromChat {
                    conversation_label: source.to_owned(),
                },
            )?;
            doc.add_or_update_item(item);
            added += 1;
        }
        if added != 0 {
            g.persist_preferences(doc)?;
            broadcast_workspace_update(&mut g, None);
        }
        Ok(added)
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

    pref_commit_ops! {
        pub fn dismiss_candidate_preference(&self, id: Uuid)
            => commit_preferences |p| Ok(p.dismiss_item(id)?);
        pub fn set_preference_enabled(&self, id: Uuid, enabled: bool)
            => commit_preferences |p| Ok(p.set_item_enabled(id, enabled)?);
        pub fn set_chat_personalization_enabled(&self, enabled: bool)
            => commit_rev |p| { p.chat_personalization_enabled = enabled; Ok(()) };
        pub fn set_agent_personalization_enabled(&self, enabled: bool)
            => commit_rev |p| { p.agent_personalization_enabled = enabled; Ok(()) };
        pub fn delete_preference_item(&self, id: Uuid)
            => commit_rev |p| remove_matching(&mut p.items, id, |i| i.id == id);
        pub fn approve_guide(&self, id: &str)
            => commit_preferences |p| Ok(p.approve_guide(id)?);
        pub fn dismiss_guide(&self, id: &str)
            => commit_preferences |p| Ok(p.dismiss_guide(id)?);
        pub fn set_preference_category_enabled(&self, cat: AiProfileCategory, enabled: bool)
            => commit_rev |p| {
                if enabled { p.enabled_categories.insert(cat); } else { p.enabled_categories.remove(&cat); }
                Ok(())
            };
        pub fn set_guide_enabled(&self, id: &str, enabled: bool)
            => commit_rev |p| {
                let g = guide_mut(p, id)?;
                (g.enabled, g.updated_at) = (enabled, Utc::now());
                if !enabled { p.active_agent_guide_id.take_if(|a| a == id); }
                Ok(())
            };
        pub fn delete_guide(&self, id: &str)
            => commit_rev |p| {
                remove_matching(&mut p.guides, id, |g| g.id == id)?;
                p.active_agent_guide_id.take_if(|a| a == id);
                Ok(())
            };
    }

    pub fn save_preference_for_agent(
        &self,
        pending_id: Option<Uuid>,
        edited_text: &str,
    ) -> Result<LosslessSaveOutcome, ServiceError> {
        let text = scrub_and_validate_text(edited_text, "preference")?;
        self.commit_preferences(|p| {
            let out = if text.chars().count() <= MAX_SHORT_PREFERENCE_CHARS {
                let item = match pending_id {
                    Some(id) => p.approve_item_with_text(id, Some(&text))?,
                    None => {
                        let item = PreferenceItem::new_approved(
                            AiProfileCategory::HowIWork,
                            &text,
                            PreferenceScope::OnThisDeviceCloakAgent,
                            PreferenceSource::Manual,
                        )?;
                        p.add_or_update_item(item.clone());
                        item
                    }
                };
                LosslessSaveOutcome::ShortItem(item)
            } else {
                let guide = build_lossless_guide(&text, PreferenceStatus::Approved);
                if let Some(id) = pending_id {
                    p.dismiss_item(id)?;
                }
                p.active_agent_guide_id = Some(guide.id.clone());
                p.upsert_guide(guide.clone());
                LosslessSaveOutcome::LongGuide(guide)
            };
            p.agent_personalization_enabled = true;
            Ok(out)
        })
    }

    /// Review text lives in the editor until the owner chooses where to keep it.
    pub fn propose_preference_from_utterance(
        &self,
        utterance: &str,
    ) -> Result<DeliberateCaptureProposal, ServiceError> {
        let proposed_text =
            scrub_and_validate_text(&strip_capture_prefix(utterance), "preference")?;
        Ok(DeliberateCaptureProposal {
            project_fact_warning: detect_project_or_oneoff_fact(&proposed_text),
            proposed_text,
        })
    }

    pub fn save_just_this_chat_preference_for_thread(
        &self,
        thread_id: &str,
        text: &str,
        dismiss_candidate_id: Option<Uuid>,
    ) -> Result<EphemeralChatPreference, ServiceError> {
        let view = self
            .chat_get_thread(thread_id)
            .ok_or_else(|| ServiceError::NotFound(thread_id.to_owned()))?;
        let source = dismiss_candidate_id.map(PendingPreference::Candidate);
        self.save_chat_note(&view.scope, text, source)
    }

    pub fn save_chat_note(
        &self,
        scope: &SaveAckScope,
        text: &str,
        source: Option<PendingPreference<'_>>,
    ) -> Result<EphemeralChatPreference, ServiceError> {
        let text = scrub_and_validate_text(text, "session note")?;
        let mut g = self.unlocked_pref("saving a preference for this chat")?;
        if !matches_scope(&g, scope) {
            return Err(ServiceError::ExecutionBlocked(
                "Reopen the chat to add this note.".into(),
            ));
        }
        let key = (scope.thread_id.clone(), scope.thread_gen);
        if g.ephemeral_chat_notes
            .get(&key)
            .is_some_and(|notes| notes.len() >= 64)
        {
            return Err(ServiceError::ExecutionBlocked(
                "This chat has 64 temporary preferences. Remove one before adding another.".into(),
            ));
        }
        // Remove older, persisted proposals before publishing a chat-only copy.
        if let Some(source) = source {
            let mut prefs = g.preferences.clone();
            match source {
                PendingPreference::Candidate(id) => remove_matching(&mut prefs.items, id, |i| {
                    i.id == id && i.status == PreferenceStatus::Pending
                })?,
                PendingPreference::Guide(id) => remove_matching(&mut prefs.guides, id, |g| {
                    g.id == id && g.status == PreferenceStatus::Pending
                })?,
            }
            prefs.revision_counter = prefs.revision_counter.saturating_add(1);
            g.persist_preferences(prefs)?;
        }
        let entry = EphemeralChatPreference {
            id: Uuid::new_v4(),
            text,
            created_at: Utc::now().format("%H:%M:%S").to_string(),
        };
        g.ephemeral_chat_notes
            .entry(key)
            .or_default()
            .push(entry.clone());
        broadcast_workspace_update(&mut g, Some(scope.thread_id.clone()));
        Ok(entry)
    }

    pub fn ephemeral_chat_preferences_for_thread(
        &self,
        thread_id: &str,
    ) -> Vec<EphemeralChatPreference> {
        chat_notes_for_thread(&self.lock_inner(), thread_id)
    }

    pub fn remove_ephemeral_chat_preference(&self, scope: &SaveAckScope, id: Uuid) {
        let mut g = self.lock_inner();
        if g.meta.locked || !matches_scope(&g, scope) {
            return;
        }
        let key = (scope.thread_id.clone(), scope.thread_gen);
        if let Some(notes) = g.ephemeral_chat_notes.get_mut(&key) {
            notes.retain(|n| n.id != id);
            if notes.is_empty() {
                g.ephemeral_chat_notes.remove(&key);
            }
            broadcast_workspace_update(&mut g, Some(scope.thread_id.clone()));
        }
    }

    pub fn set_active_agent_guide(&self, guide_id: Option<String>) -> Result<(), ServiceError> {
        self.commit_rev(|p| {
            if let Some(gid) = &guide_id
                && !p
                    .guides
                    .iter()
                    .any(|g| g.id == *gid && g.status == PreferenceStatus::Approved && g.enabled)
            {
                return Err(PreferencesError::NotFound(gid.clone()).into());
            }
            p.active_agent_guide_id = guide_id;
            Ok(())
        })
    }

    pub fn approve_pending_guide_for_agent(
        &self,
        id: &str,
        edited_body: Option<&str>,
    ) -> Result<PreferenceGuide, ServiceError> {
        self.commit_preferences(|p| {
            let saved = approve_guide_body_in_doc(p, id, edited_body)?;
            p.agent_personalization_enabled = true;
            p.active_agent_guide_id = Some(saved.id.clone());
            Ok(saved)
        })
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
        Ok(cp::preview_preferences(
            &self.lock_inner().preferences,
            req,
        )?)
    }

    pub fn provenance_breakdown(
        &self,
        req: &ResolveRequest,
    ) -> Result<PreferenceProvenanceReport, ServiceError> {
        self.provenance_breakdown_for_thread(&self.active_thread_id(), req)
    }

    pub fn provenance_breakdown_for_thread(
        &self,
        thread_id: &str,
        req: &ResolveRequest,
    ) -> Result<PreferenceProvenanceReport, ServiceError> {
        let (doc, notes, isolated) = {
            let g = self.lock_inner();
            let iso = g
                .workspace_agent
                .thread_by_id(thread_id)
                .is_some_and(|t| t.exclude_personal_context);
            (
                g.preferences.clone(),
                chat_notes_for_thread(&g, thread_id),
                iso,
            )
        };
        let res = cp::resolve_preferences(&doc, req)?;
        let mut est = res.estimated_bytes;
        let mut included: Vec<_> = res
            .selected_items
            .into_iter()
            .map(|i| {
                let rsn = if i.kind == "guide" {
                    "Included in this request as selected optional guide (relevance only; never grants tool authority)."
                } else {
                    "Included in this request (approved, enabled, within budget)."
                };
                prov_row(i.id, i.label, i.text, i.source_label, rsn, i.bytes)
            })
            .collect();
        let (mut available, mut excluded) = (Vec::new(), Vec::new());
        let mut used = included
            .iter()
            .fold(0, |n, r| chat_pref_bytes_after(n, &r.text_preview));
        for note in notes {
            let mut bytes = 0;
            let (rows, detail) = if req.destination == ResolutionDestination::LocalCloakAgent {
                (
                    &mut available,
                    "Session-only note for Local Chat (not sent to Local Agent).",
                )
            } else if isolated {
                (&mut excluded, "Excluded for isolated work thread.")
            } else if !res.personalization_active {
                (
                    &mut excluded,
                    "Excluded because Chat personalization is turned off.",
                )
            } else if include_chat_note(&mut used, &note, req.budget_bytes) {
                est = est.max(used);
                bytes = 2 + note.text.len();
                (&mut included, "Included for this chat session only.")
            } else {
                (
                    &mut excluded,
                    "Excluded because it exceeds the local chat preference budget.",
                )
            };
            rows.push(prov_row(
                format!("chat-only:{}", note.id),
                "Just this chat",
                note.text,
                format!("Session only · {} (not saved to disk)", note.created_at),
                detail,
                bytes,
            ));
        }
        for om in res.omitted_items {
            let (text, src) = preference_details(&doc, &om.id);
            let preview = if om.reason == OmitReason::SecretBlocked {
                "[redacted secret-like item]"
            } else {
                text
            };
            let row = prov_row(om.id, om.label, preview.into(), src, om.detail, 0);
            if matches!(
                om.reason,
                OmitReason::GuideNotSelected | OmitReason::ScopeExcluded
            ) {
                available.push(row);
            } else {
                excluded.push(row);
            }
        }
        Ok(PreferenceProvenanceReport {
            destination_label: match req.destination {
                ResolutionDestination::LocalCloakAgent => "Local Cloak Agent".into(),
                ResolutionDestination::LocalChat => "Local Chat".into(),
            },
            personalization_active: res.personalization_active,
            revision: res.revision,
            estimated_bytes: est,
            budget_bytes: req.budget_bytes,
            estimated_tokens: est.div_ceil(4),
            included,
            available,
            excluded,
            warnings: res.warnings,
        })
    }

    pub fn run_juniper_pottery_check(
        &self,
        req_override: Option<ResolveRequest>,
    ) -> Result<JuniperAgentRun, ServiceError> {
        let mut g = self.unlocked_pref("running the Juniper check")?;
        let req = req_override.unwrap_or_else(|| {
            ResolveRequest::for_local_agent(g.preferences.active_agent_guide_id.clone())
        });
        let run = execute_juniper_pottery_check(&g.preferences, &g.juniper_project, &req)?;
        g.last_juniper_run = Some(run.clone());
        Ok(run)
    }

    pub fn apply_juniper_patch(
        &self,
        run_id: &str,
        expected_revision: &str,
    ) -> Result<JuniperAgentRun, ServiceError> {
        let g = &mut *self.unlocked_pref("applying Juniper changes")?;
        let mut run = g.juniper_run(run_id)?;
        apply_juniper_run_patch(
            &g.preferences,
            &mut g.juniper_project,
            &mut run,
            expected_revision,
        )?;
        g.last_juniper_run = Some(run.clone());
        Ok(run)
    }

    pub fn revoke_active_agent_preferences(
        &self,
        run_id: &str,
    ) -> Result<JuniperAgentRun, ServiceError> {
        let mut g = self.lock_inner();
        let mut run = g.juniper_run(run_id)?;
        g.apply_revocation([run.pinned_revision.clone()], false)?;
        revoke_juniper_run(&mut run);
        g.last_juniper_run = Some(run.clone());
        self.finish_preference_revocation(g);
        Ok(run)
    }

    fn finish_preference_revocation(&self, mut g: MutexGuard<'_, ServiceInner>) {
        let sessions = g.workspace_agent.take_all_agent_sessions();
        broadcast_workspace_update(&mut g, None);
        drop(g);
        self.dispose_agent_sessions(sessions, false);
    }

    pub fn revoke_all_active_preferences(
        &self,
        reason: &str,
    ) -> Result<RevocationReport, ServiceError> {
        let mut g = self.lock_inner();
        let mut revs = BTreeSet::new();
        for req in [
            ResolveRequest::for_local_agent(g.preferences.active_agent_guide_id.clone()),
            ResolveRequest::for_local_chat(),
        ] {
            if let Ok(r) = cp::resolve_preferences(&g.preferences, &req) {
                revs.insert(r.revision);
            }
        }
        if let Some(run) = &g.last_juniper_run {
            revs.insert(run.pinned_revision.clone());
        }
        let revoked_revisions_count = revs.len();
        let (invalidated_share_plan, invalidated_juniper_run) =
            (g.pending_share_plan.is_some(), g.last_juniper_run.is_some());
        let (new_revision_counter, cleared_ephemeral_count) = g.apply_revocation(revs, true)?;
        if let Some(run) = &mut g.last_juniper_run {
            revoke_juniper_run(run);
        }
        self.finish_preference_revocation(g);
        let why = match reason.trim() {
            "" => "Revoked active preferences.",
            text => text,
        };
        Ok(RevocationReport {
            new_revision_counter,
            revoked_revisions_count,
            cleared_ephemeral_count,
            invalidated_juniper_run,
            invalidated_share_plan,
            notice: format!(
                "{why} Active runs and caches were invalidated (rev {new_revision_counter}). \
                 Changes apply to new conversations; revocation cannot retract copies \
                 already saved in another app."
            ),
        })
    }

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
        let (doc, iso) = self.with_inner(|g| {
            (
                g.preferences.clone(),
                g.cloak_onefold_data_dir.join("readonly_probe_isolated"),
            )
        });
        let preview = cp::inspect_onefold_folder_readonly(
            &iso.join("home"),
            folder,
            &iso.join("data"),
            &iso.join("t3_disabled"),
        )?;
        let mut conflicts = Vec::new();
        let mut push = |k: &str, t: &str, d: String| {
            conflicts.push(OnefoldConflictItem {
                kind: k.into(),
                target: t.into(),
                detail: d,
            });
        };
        let existing: BTreeSet<_> = doc
            .items
            .iter()
            .map(|i| normalize_ws_lower(&i.text))
            .collect();
        for frag in &preview.core_fragments {
            for (_, clean) in onefold_lines(&frag.text) {
                let chars = clean.chars().count();
                if existing.contains(&normalize_ws_lower(clean)) {
                    push(
                        "duplicate_core",
                        &frag.layer_label,
                        format!("Already exists locally (skipped cleanly on import): {clean:.72}"),
                    );
                } else if chars > MAX_SHORT_PREFERENCE_CHARS {
                    push(
                        "long_core_entry",
                        &frag.layer_label,
                        format!(
                            "Long entry ({chars} chars > 500) will be preserved losslessly as a full-length guide instead of truncating."
                        ),
                    );
                }
            }
        }
        for c in &preview.guide_candidates {
            if let Some(ex) = doc.guides.iter().find(|g| g.id == c.id) {
                let same = matches!(
                    &ex.source,
                    GuideSource::OnefoldLocalCopy { original_path, .. } if original_path == &c.source_path
                );
                if same && ex.body_sha256 != c.sha256 {
                    push(
                        "upstream_changed",
                        &c.id,
                        "Upstream file changed since last import — will stage as Pending for fresh review.".into(),
                    );
                } else if !same {
                    push(
                        "id_collision",
                        &c.id,
                        "Matches an existing local guide ID — import keeps BOTH under a separate ID.".into(),
                    );
                }
            }
            if !c.restricted_runtimes.is_empty() {
                let pi = if c
                    .restricted_runtimes
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case("pi"))
                {
                    " Standalone Pi targets never grant access to embedded Nanocode."
                } else {
                    ""
                };
                push(
                    "runtime_scoped",
                    &c.id,
                    format!(
                        "Scoped to external runtime ({}) — excluded unless explicitly selected as a local copy.{pi}",
                        c.restricted_runtimes.join(", ")
                    ),
                );
            }
        }
        if preview.excluded_references_count > 0 {
            let n = preview.excluded_references_count;
            let noun = if n == 1 { "file" } else { "files" };
            push(
                "references_excluded",
                "references/",
                format!("{n} reference {noun} excluded by default for safety."),
            );
        }
        Ok(OnefoldImportPreviewWithConflicts {
            preview,
            conflicts,
            standalone_pi_notice: concat!(
                "Onefold v0.2.3 read-only import: standalone Pi targets never grant access ",
                "to embedded Nanocode. Cloak never writes external instruction files or ",
                "installs the Onefold CLI."
            )
            .into(),
            read_only_verified: true,
        })
    }

    pub fn accept_onefold_import_if_unchanged(
        &self,
        preview: &OnefoldImportPreview,
        selected_core_indices: &BTreeSet<usize>,
        selected_guide_ids: &BTreeSet<String>,
        auto_approve: bool,
    ) -> Result<OnefoldAcceptOutcome, ServiceError> {
        drop(self.unlocked_pref("importing preferences")?);
        let fresh = self.inspect_onefold_folder_root(Path::new(&preview.config_dir))?;
        if fresh.preview.input_sha256 != preview.input_sha256 {
            return Ok(OnefoldAcceptOutcome::Stale {
                refreshed: Box::new(fresh),
            });
        }
        let (items, guides) = self.commit_preferences(|p| {
            let mut short = fresh.preview.clone();
            let mut extra = 0;
            let st = if auto_approve {
                PreferenceStatus::Approved
            } else {
                PreferenceStatus::Pending
            };
            for frag in short
                .core_fragments
                .iter_mut()
                .filter(|f| selected_core_indices.contains(&f.index))
            {
                let mut kept = Vec::new();
                for (raw, clean) in onefold_lines(&frag.text) {
                    if clean.chars().count() <= MAX_SHORT_PREFERENCE_CHARS {
                        kept.push(raw);
                        continue;
                    }
                    let sha = sha256_prefixed(clean);
                    let dup = p.guides.iter().any(|g| {
                        matches!(
                            &g.source,
                            GuideSource::OnefoldLocalCopy { original_path, original_sha256, .. }
                                if original_path == &frag.source_path && original_sha256 == &sha
                        )
                    });
                    if dup || clean.len() > MAX_GUIDE_BODY_BYTES {
                        continue;
                    }
                    let mut guide = build_lossless_guide(clean, st);
                    guide.source = GuideSource::OnefoldLocalCopy {
                        original_path: frag.source_path.clone(),
                        layer_label: frag.layer_label.clone(),
                        original_sha256: sha,
                        repurposed_from_runtimes: Vec::new(),
                    };
                    p.upsert_guide(guide);
                    extra += 1;
                }
                frag.text = kept.join("\n");
            }
            let (ia, ga) = cp::accept_onefold_import(
                p,
                &short,
                selected_core_indices,
                selected_guide_ids,
                auto_approve,
            )?;
            Ok((ia, ga + extra))
        })?;
        Ok(OnefoldAcceptOutcome::Imported { items, guides })
    }

    pub fn plan_external_share(
        &self,
        targets: &[ShareTargetApp],
    ) -> Result<SharePlanPreview, ServiceError> {
        let mut g = self.lock_inner();
        let pending = cp::plan_share_to_apps(
            &g.preferences,
            targets,
            &g.disposable_apps_home,
            &g.cloak_onefold_data_dir,
        )?;
        let preview = pending.preview.clone();
        g.pending_share_plan = Some(pending);
        Ok(preview)
    }

    pub fn apply_external_share(
        &self,
        plan_id: &str,
        expected_digest: &str,
        owner_approved: bool,
    ) -> Result<ShareApplyResult, ServiceError> {
        let mut g = self.unlocked_pref("sharing preferences")?;
        let pending = g
            .pending_share_plan
            .take_if(|p| p.preview.plan_id == plan_id)
            .ok_or_else(|| PreferencesError::SharePlanNotFound(plan_id.to_owned()))?;
        if pending.preview.source_revision_counter != g.preferences.revision_counter {
            return Err(PreferencesError::SharePlanDigestMismatch.into());
        }
        drop(g);
        Ok(cp::apply_share_plan(
            pending,
            expected_digest,
            owner_approved,
        )?)
    }

    pub fn check_external_share(&self) -> Result<ShareCheckReport, ServiceError> {
        let (h, d) = self.external_share_dirs(None)?;
        Ok(cp::check_shared_targets(&h, &d)?)
    }

    pub fn plan_external_remove(&self) -> Result<RemovePlanPreview, ServiceError> {
        let (h, d) = self.external_share_dirs(None)?;
        Ok(cp::plan_remove_targets(&h, &d)?)
    }

    pub fn apply_external_remove(
        &self,
        owner_approved: bool,
    ) -> Result<RemoveResult, ServiceError> {
        let (h, d) = self.external_share_dirs(Some("removing shared preferences"))?;
        Ok(cp::apply_remove_plan(&h, &d, owner_approved)?)
    }
}

fn sha256_prefixed(text: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(text.as_bytes())))
}

fn scrub_and_validate_text(raw: &str, kind: &str) -> Result<String, ServiceError> {
    let text = PrivacyShield::scrub_secrets(raw)
        .0
        .replace("\r\n", "\n")
        .trim()
        .to_owned();
    if text.is_empty() {
        return Err(PreferencesError::EmptyText.into());
    }
    if text.len() > MAX_GUIDE_BODY_BYTES {
        return Err(PreferencesError::InvalidGuide(format!(
            "{kind} exceeds maximum size of {MAX_GUIDE_BODY_BYTES} bytes"
        ))
        .into());
    }
    Ok(text)
}

fn remove_matching<T>(
    entries: &mut Vec<T>,
    id: impl ToString,
    pred: impl Fn(&T) -> bool,
) -> Result<(), ServiceError> {
    let before = entries.len();
    entries.retain(|e| !pred(e));
    (entries.len() < before)
        .then_some(())
        .ok_or_else(|| PreferencesError::NotFound(id.to_string()).into())
}

fn guide_mut<'a>(
    doc: &'a mut PreferencesDocument,
    id: &str,
) -> Result<&'a mut PreferenceGuide, PreferencesError> {
    doc.guides
        .iter_mut()
        .find(|g| g.id == id)
        .ok_or_else(|| PreferencesError::NotFound(id.to_owned()))
}

fn approve_guide_body_in_doc(
    doc: &mut PreferencesDocument,
    id: &str,
    edited_body: Option<&str>,
) -> Result<PreferenceGuide, ServiceError> {
    let g = guide_mut(doc, id)?;
    if let Some(raw) = edited_body {
        let body = scrub_and_validate_text(raw, "guide")?;
        g.body_sha256 = sha256_prefixed(&body);
        if g.id.starts_with("profile-long-") {
            g.when = long_profile_description(&body);
        }
        g.body = body;
    }
    (g.status, g.enabled, g.updated_at) = (PreferenceStatus::Approved, true, Utc::now());
    let out = g.clone();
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
    let cat = AiProfileCategory::HowIWork.title();
    let preview = body.lines().next().unwrap_or(cat);
    PreferenceGuide {
        id: format!("profile-long-{}", Uuid::new_v4().simple()),
        title: format!("{cat} · {preview:.48}"),
        when: long_profile_description(body),
        inline_hint: Some("Preserved whole across Swift 500-char & Rust 1,200-char stores.".into()),
        body: body.to_owned(),
        status,
        enabled: status == PreferenceStatus::Approved,
        scopes: BTreeSet::from([PreferenceScope::OnThisDeviceCloakAgent]),
        approved_share_targets: BTreeSet::new(),
        source: GuideSource::LocalManual,
        body_sha256: sha256_prefixed(body),
        references_excluded: false,
        updated_at: Utc::now(),
    }
}

fn preference_details<'a>(doc: &'a PreferencesDocument, id: &str) -> (&'a str, String) {
    if let Some(gid) = id.strip_prefix("guide:") {
        return match doc.guides.iter().find(|g| g.id == gid) {
            Some(g) => (
                &g.body,
                match &g.source {
                    GuideSource::LocalManual => "Optional guide · Local".into(),
                    GuideSource::OnefoldLocalCopy { layer_label, .. } => {
                        format!("Optional guide · Onefold ({layer_label})")
                    }
                },
            ),
            None => ("", "Optional guide".into()),
        };
    }
    match doc.items.iter().find(|i| i.id.to_string() == id) {
        Some(i) => (&i.text, i.source.display_label()),
        None => ("", "AI Profile".into()),
    }
}
