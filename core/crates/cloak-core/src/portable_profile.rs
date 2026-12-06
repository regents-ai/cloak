//! Portable AI Profile, Hermes-compatible Local Memory (`USER.md` / `MEMORY.md`),
//! and ChatGPT/Claude conversation export parsing — cross-platform parity with
//! macOS `PortableAIProfile.swift` and `ConversationExportImporter.swift`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::privacy_shield::PrivacyShield;
use crate::storage::{
    StorageError, default_data_dir, make_owner_only_dir, write_owner_only_atomically,
};

pub const AI_PROFILE_MAX_TEXT_LENGTH: usize = 500;
pub const AI_PROFILE_MAX_QUOTE_LENGTH: usize = 320;
pub const LOCAL_MEMORY_USER_LIMIT: usize = 1_375;
pub const LOCAL_MEMORY_NOTES_LIMIT: usize = 2_200;

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("{0}")]
    Validation(String),
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Five durable categories of a user's Portable AI Profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AIProfileCategory {
    #[serde(rename = "about_me")]
    AboutMe,
    #[serde(rename = "how_i_work")]
    HowIWork,
    #[serde(rename = "my_projects")]
    MyProjects,
    #[serde(rename = "what_ive_learned")]
    WhatIveLearned,
    #[serde(rename = "my_instructions")]
    MyInstructions,
}

impl AIProfileCategory {
    pub const ALL: [Self; 5] = [
        Self::AboutMe,
        Self::HowIWork,
        Self::MyProjects,
        Self::WhatIveLearned,
        Self::MyInstructions,
    ];

    pub fn raw_key(self) -> &'static str {
        match self {
            Self::AboutMe => "about_me",
            Self::HowIWork => "how_i_work",
            Self::MyProjects => "my_projects",
            Self::WhatIveLearned => "what_ive_learned",
            Self::MyInstructions => "my_instructions",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::AboutMe => "About me",
            Self::HowIWork => "How I work",
            Self::MyProjects => "My projects",
            Self::WhatIveLearned => "What I've learned",
            Self::MyInstructions => "My instructions",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw
            .trim()
            .to_lowercase()
            .replace('’', "'")
            .replace(['-', ' '], "_");
        match normalized.as_str() {
            "about_me" | "aboutme" | "about" | "background" | "bio" | "preferences" => {
                Some(Self::AboutMe)
            }
            "how_i_work" | "howiwork" | "working_style" | "workflow" | "tools" | "style" => {
                Some(Self::HowIWork)
            }
            "my_projects" | "myprojects" | "projects" | "goals" | "work" => Some(Self::MyProjects),
            "what_ive_learned"
            | "what_i've_learned"
            | "what_i_have_learned"
            | "what_ve_learned"
            | "what_learned"
            | "learned"
            | "knowledge"
            | "research" => Some(Self::WhatIveLearned),
            "my_instructions"
            | "myinstructions"
            | "instructions"
            | "rules"
            | "preferences_for_ai"
            | "interaction" => Some(Self::MyInstructions),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AIProfileReviewState {
    Pending,
    Approved,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AIProfileSourceKind {
    Manual,
    #[serde(rename = "chatGPT")]
    ChatGpt,
    Claude,
    Memory,
    VoiceNote,
    PrivateInbox,
}

impl AIProfileSourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Added manually",
            Self::ChatGpt => "ChatGPT export",
            Self::Claude => "Claude export",
            Self::Memory => "Local memory",
            Self::VoiceNote => "Voice note",
            Self::PrivateInbox => "Private Inbox",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AIProfileProvenance {
    pub kind: AIProfileSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_date: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default)]
    pub flags: Vec<String>,
}

impl AIProfileProvenance {
    pub fn manual() -> Self {
        Self {
            kind: AIProfileSourceKind::Manual,
            source_title: None,
            source_date: None,
            quote: None,
            flags: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AIProfileItem {
    pub id: Uuid,
    pub category: AIProfileCategory,
    pub text: String,
    #[serde(default = "default_true")]
    pub is_enabled: bool,
    pub review_state: AIProfileReviewState,
    pub provenance: AIProfileProvenance,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_true() -> bool {
    true
}

impl AIProfileItem {
    pub fn clamp_text(raw: &str) -> String {
        raw.trim()
            .chars()
            .take(AI_PROFILE_MAX_TEXT_LENGTH)
            .collect()
    }

    pub fn clamp_quote(raw: &str) -> String {
        raw.trim()
            .chars()
            .take(AI_PROFILE_MAX_QUOTE_LENGTH)
            .collect()
    }

    pub fn new(
        category: AIProfileCategory,
        text: impl Into<String>,
        review_state: AIProfileReviewState,
        provenance: AIProfileProvenance,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            category,
            text: Self::clamp_text(&text.into()),
            is_enabled: true,
            review_state,
            provenance,
            created_at: now,
            updated_at: now,
        }
    }

    fn normalized_key(&self) -> String {
        let words: Vec<&str> = self.text.split_whitespace().collect();
        format!(
            "{}|{}",
            self.category.raw_key(),
            words.join(" ").to_lowercase()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableAIProfile {
    #[serde(default = "default_profile_version")]
    pub version: u32,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub items: Vec<AIProfileItem>,
}

fn default_profile_version() -> u32 {
    1
}

impl Default for PortableAIProfile {
    fn default() -> Self {
        Self::empty()
    }
}

impl PortableAIProfile {
    pub fn empty() -> Self {
        Self {
            version: 1,
            updated_at: Utc::now(),
            items: Vec::new(),
        }
    }

    pub fn approved_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.review_state == AIProfileReviewState::Approved)
            .count()
    }

    pub fn pending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.review_state == AIProfileReviewState::Pending)
            .count()
    }

    pub fn active_items(&self, categories: &HashSet<AIProfileCategory>) -> Vec<&AIProfileItem> {
        self.items
            .iter()
            .filter(|i| {
                i.review_state == AIProfileReviewState::Approved
                    && i.is_enabled
                    && categories.contains(&i.category)
            })
            .collect()
    }

    /// Merges new candidate items as `.pending` without duplicating existing items.
    pub fn merging_candidates(&self, candidates: Vec<AIProfileItem>) -> (Self, usize, usize) {
        let mut seen: HashSet<String> = self.items.iter().map(AIProfileItem::normalized_key).collect();
        let mut next = self.clone();
        let mut added = 0usize;
        let mut skipped = 0usize;
        for mut cand in candidates {
            cand.text = AIProfileItem::clamp_text(&cand.text);
            if cand.text.is_empty() {
                continue;
            }
            cand.review_state = AIProfileReviewState::Pending;
            let key = cand.normalized_key();
            if seen.insert(key) {
                next.items.insert(0, cand);
                added += 1;
            } else {
                skipped += 1;
            }
        }
        if added > 0 {
            next.updated_at = Utc::now();
        }
        (next, added, skipped)
    }

    /// Concise Markdown context block containing approved, enabled items in `categories`.
    pub fn context_block(
        &self,
        categories: &HashSet<AIProfileCategory>,
        max_chars: usize,
    ) -> Option<String> {
        if categories.is_empty() || max_chars == 0 {
            return None;
        }
        let mut sections = Vec::new();
        let mut total_chars = 0usize;
        for cat in AIProfileCategory::ALL {
            if !categories.contains(&cat) {
                continue;
            }
            let entries: Vec<&AIProfileItem> = self
                .items
                .iter()
                .filter(|i| {
                    i.category == cat
                        && i.review_state == AIProfileReviewState::Approved
                        && i.is_enabled
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            let header = format!("### {}\n", cat.title());
            let mut lines = Vec::new();
            let mut cost = header.chars().count();
            for entry in entries {
                let bullet = format!("- {}", entry.text);
                let line_cost = bullet.chars().count() + 1;
                if total_chars + cost + line_cost > max_chars
                    && !(sections.is_empty() && lines.is_empty())
                {
                    break;
                }
                lines.push(bullet);
                cost += line_cost;
            }
            if !lines.is_empty() {
                sections.push(format!("{header}{}", lines.join("\n")));
                total_chars += cost + 2;
                if total_chars >= max_chars {
                    break;
                }
            }
        }
        if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n"))
        }
    }

    pub fn export_markdown(&self, categories: &HashSet<AIProfileCategory>) -> String {
        let mut blocks = vec!["# Portable AI Profile".to_string()];
        for cat in AIProfileCategory::ALL {
            if !categories.contains(&cat) {
                continue;
            }
            let entries: Vec<&AIProfileItem> = self
                .items
                .iter()
                .filter(|i| {
                    i.category == cat
                        && i.review_state == AIProfileReviewState::Approved
                        && i.is_enabled
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            let bullets: Vec<String> = entries.iter().map(|e| format!("- {}", e.text)).collect();
            blocks.push(format!("## {}\n\n{}", cat.title(), bullets.join("\n")));
        }
        if blocks.len() == 1 {
            blocks.push("_No approved items selected._".to_string());
        }
        format!("{}\n", blocks.join("\n\n"))
    }
}

/// Owner-only local persistence for `PortableAIProfile`.
#[derive(Debug, Clone)]
pub struct PortableAIProfileStore {
    folder: PathBuf,
}

impl PortableAIProfileStore {
    pub fn default_folder() -> PathBuf {
        default_data_dir().join("ai-profile")
    }

    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    pub fn default_store() -> Self {
        Self::new(Self::default_folder())
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn file_path(&self) -> PathBuf {
        self.folder.join("profile.json")
    }

    pub fn load(&self) -> PortableAIProfile {
        let Ok(data) = fs::read(self.file_path()) else {
            return PortableAIProfile::empty();
        };
        serde_json::from_slice(&data).unwrap_or_else(|_| PortableAIProfile::empty())
    }

    pub fn save(&self, profile: &PortableAIProfile) -> Result<(), ProfileError> {
        ensure_private_dir(&self.folder)?;
        let mut next = profile.clone();
        next.updated_at = Utc::now();
        let bytes = serde_json::to_vec_pretty(&next)?;
        write_owner_only_atomically(&self.file_path(), &bytes)?;
        Ok(())
    }

    pub fn add_manual_item(
        &self,
        category: AIProfileCategory,
        text: &str,
    ) -> Result<AIProfileItem, ProfileError> {
        let cleaned = AIProfileItem::clamp_text(text);
        if cleaned.is_empty() {
            return Err(ProfileError::Validation(
                "Profile item text cannot be empty.".into(),
            ));
        }
        let item = AIProfileItem::new(
            category,
            cleaned,
            AIProfileReviewState::Approved,
            AIProfileProvenance::manual(),
        );
        let mut profile = self.load();
        profile.items.insert(0, item.clone());
        self.save(&profile)?;
        Ok(item)
    }

    pub fn stage_candidates(
        &self,
        candidates: Vec<AIProfileItem>,
    ) -> Result<(PortableAIProfile, usize, usize), ProfileError> {
        let current = self.load();
        let (merged, added, skipped) = current.merging_candidates(candidates);
        if added > 0 {
            self.save(&merged)?;
        }
        Ok((merged, added, skipped))
    }

    pub fn review_candidate(
        &self,
        id: Uuid,
        state: AIProfileReviewState,
    ) -> Result<bool, ProfileError> {
        let mut profile = self.load();
        let Some(item) = profile.items.iter_mut().find(|i| i.id == id) else {
            return Ok(false);
        };
        item.review_state = state;
        item.updated_at = Utc::now();
        self.save(&profile)?;
        Ok(true)
    }
}

/// Hermes-compatible local memory (`USER.md` & `MEMORY.md`), owner-only on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMemoryContents {
    pub user: String,
    pub memory: String,
}

#[derive(Debug, Clone)]
pub struct LocalMemoryStore {
    folder: PathBuf,
}

impl LocalMemoryStore {
    pub fn default_folder() -> PathBuf {
        default_data_dir().join("memories")
    }

    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    pub fn default_store() -> Self {
        Self::new(Self::default_folder())
    }

    pub fn load(&self) -> LocalMemoryContents {
        let user = fs::read_to_string(self.folder.join("USER.md"))
            .unwrap_or_default()
            .trim()
            .chars()
            .take(LOCAL_MEMORY_USER_LIMIT)
            .collect();
        let memory = fs::read_to_string(self.folder.join("MEMORY.md"))
            .unwrap_or_default()
            .trim()
            .chars()
            .take(LOCAL_MEMORY_NOTES_LIMIT)
            .collect();
        LocalMemoryContents { user, memory }
    }

    pub fn save(&self, contents: &LocalMemoryContents) -> Result<(), ProfileError> {
        ensure_private_dir(&self.folder)?;
        let user: String = contents
            .user
            .trim()
            .chars()
            .take(LOCAL_MEMORY_USER_LIMIT)
            .collect();
        let memory: String = contents
            .memory
            .trim()
            .chars()
            .take(LOCAL_MEMORY_NOTES_LIMIT)
            .collect();
        write_owner_only_atomically(&self.folder.join("USER.md"), user.as_bytes())?;
        write_owner_only_atomically(&self.folder.join("MEMORY.md"), memory.as_bytes())?;
        Ok(())
    }
}

/// One parsed conversation from a local ChatGPT or Claude JSON export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedConversation {
    pub id: String,
    pub provider: AIProfileSourceKind,
    pub title: String,
    pub user_messages: Vec<String>,
    pub detected_secret_kinds: Vec<String>,
}

/// Parses ChatGPT (`mapping` tree) or Claude (`chat_messages`) JSON conversation exports locally.
pub fn parse_conversation_export_json(
    data: &[u8],
) -> Result<Vec<ImportedConversation>, ProfileError> {
    let raw: serde_json::Value = serde_json::from_slice(data)?;
    let arr = raw.as_array().ok_or_else(|| {
        ProfileError::Validation(
            "Expected a ChatGPT or Claude conversations JSON array.".into(),
        )
    })?;
    let mut out = Vec::new();
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if let Some(mapping) = obj.get("mapping").and_then(|v| v.as_object()) {
            // ChatGPT export shape
            let title = obj
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled conversation")
                .to_string();
            let id = obj
                .get("id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("chatgpt-{idx}"));
            let mut user_messages = Vec::new();
            let mut secrets = HashSet::new();
            for node in mapping.values() {
                let Some(msg) = node.get("message").and_then(|v| v.as_object()) else {
                    continue;
                };
                let role = msg
                    .get("author")
                    .and_then(|a| a.get("role"))
                    .and_then(|r| r.as_str())
                    .unwrap_or("");
                if role != "user" {
                    continue;
                }
                if let Some(parts) = msg
                    .get("content")
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.as_array())
                {
                    let text: String = parts
                        .iter()
                        .filter_map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        for hit in PrivacyShield::detect_secrets(trimmed) {
                            secrets.insert(hit.kind);
                        }
                        user_messages.push(trimmed.to_string());
                    }
                }
            }
            if !user_messages.is_empty() {
                let mut secret_list: Vec<String> = secrets.into_iter().collect();
                secret_list.sort();
                out.push(ImportedConversation {
                    id,
                    provider: AIProfileSourceKind::ChatGpt,
                    title,
                    user_messages,
                    detected_secret_kinds: secret_list,
                });
            }
        } else if let Some(messages) = obj.get("chat_messages").and_then(|v| v.as_array()) {
            // Claude export shape
            let title = obj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled conversation")
                .to_string();
            let id = obj
                .get("uuid")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("claude-{idx}"));
            let mut user_messages = Vec::new();
            let mut secrets = HashSet::new();
            for msg in messages {
                let sender = msg.get("sender").and_then(|s| s.as_str()).unwrap_or("");
                if sender != "human" {
                    continue;
                }
                let text = msg.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
                if !text.is_empty() {
                    for hit in PrivacyShield::detect_secrets(text) {
                        secrets.insert(hit.kind);
                    }
                    user_messages.push(text.to_string());
                }
            }
            if !user_messages.is_empty() {
                let mut secret_list: Vec<String> = secrets.into_iter().collect();
                secret_list.sort();
                out.push(ImportedConversation {
                    id,
                    provider: AIProfileSourceKind::Claude,
                    title,
                    user_messages,
                    detected_secret_kinds: secret_list,
                });
            }
        }
    }
    Ok(out)
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), StorageError> {
    make_owner_only_dir(dir)?;
    let never_index = dir.join(".metadata_never_index");
    if !never_index.exists() {
        let _ = write_owner_only_atomically(&never_index, b"");
    }
    Ok(())
}
