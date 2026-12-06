//! Portable AI Profile (`<data_dir>/profile/profile.json`, owner-only `0600`).
//!
//! 5 structured categories (`about_me`, `how_i_work`, `my_projects`, `what_ive_learned`,
//! `my_instructions`):
//! - Manual entries start `Approved`; imported/extracted candidates start `Pending` in the Review Queue.
//! - Approved + enabled categories are injected ONLY into Local Chat (`DoorRoute::Local`), never cloud.
//! - ChatGPT/Claude export importer enforces a 250 MiB cap and scrubs secrets before staging candidates.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::privacy_shield::PrivacyShield;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

pub const MAX_PROFILE_IMPORT_BYTES: usize = 250 * 1024 * 1024;
const MAX_ENTRY_CHARS: usize = 1_200;

#[derive(Debug, Error)]
pub enum AiProfileError {
    #[error("Profile entry text cannot be empty.")]
    EmptyContent,
    #[error("Profile entry not found.")]
    NotFound,
    #[error("Import file exceeds the 250 MiB limit.")]
    ImportTooLarge,
    #[error("Storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProfileCategory {
    AboutMe,
    HowIWork,
    MyProjects,
    WhatIveLearned,
    MyInstructions,
}

impl AiProfileCategory {
    pub const ALL: [Self; 5] = [
        Self::AboutMe,
        Self::HowIWork,
        Self::MyProjects,
        Self::WhatIveLearned,
        Self::MyInstructions,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::AboutMe => "About Me",
            Self::HowIWork => "How I Work",
            Self::MyProjects => "My Projects",
            Self::WhatIveLearned => "What I've Learned",
            Self::MyInstructions => "My Instructions",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AboutMe => "about_me",
            Self::HowIWork => "how_i_work",
            Self::MyProjects => "my_projects",
            Self::WhatIveLearned => "what_ive_learned",
            Self::MyInstructions => "my_instructions",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProfileEntryStatus {
    Approved,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProfileEntry {
    pub id: Uuid,
    pub category: AiProfileCategory,
    pub text: String,
    pub status: AiProfileEntryStatus,
    pub source: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProfileData {
    pub enabled_categories: BTreeSet<AiProfileCategory>,
    pub entries: Vec<AiProfileEntry>,
}

impl Default for AiProfileData {
    fn default() -> Self {
        Self {
            enabled_categories: AiProfileCategory::ALL.into_iter().collect(),
            entries: Vec::new(),
        }
    }
}

pub struct AiProfileStore {
    file_path: PathBuf,
    data: AiProfileData,
}

impl AiProfileStore {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("profile");
        let file_path = dir.join("profile.json");
        let data = fs::read(&file_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AiProfileData>(&bytes).ok())
            .unwrap_or_default();
        Self { file_path, data }
    }

    pub fn snapshot(&self) -> AiProfileData {
        self.data.clone()
    }

    pub fn serialize_state(&self) -> Result<Vec<u8>, AiProfileError> {
        Ok(serde_json::to_vec_pretty(&self.data)?)
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), AiProfileError> {
        self.data = serde_json::from_slice(bytes)?;
        self.persist()
    }

    /// Manual user additions start immediately `Approved`.
    pub fn add_manual_entry(
        &mut self,
        category: AiProfileCategory,
        text: String,
    ) -> Result<AiProfileEntry, AiProfileError> {
        self.insert_entry(category, text, AiProfileEntryStatus::Approved, "manual")
    }

    /// Imported or AI-extracted candidates start `Pending` in the Review Queue.
    pub fn stage_candidate(
        &mut self,
        category: AiProfileCategory,
        text: String,
        source: &str,
    ) -> Result<AiProfileEntry, AiProfileError> {
        let scrubbed = scrub_profile_candidate(&text);
        self.insert_entry(category, scrubbed, AiProfileEntryStatus::Pending, source)
    }

    fn insert_entry(
        &mut self,
        category: AiProfileCategory,
        text: String,
        status: AiProfileEntryStatus,
        source: &str,
    ) -> Result<AiProfileEntry, AiProfileError> {
        let trimmed: String = text.trim().chars().take(MAX_ENTRY_CHARS).collect();
        if trimmed.is_empty() {
            return Err(AiProfileError::EmptyContent);
        }
        let now = Utc::now();
        let entry = AiProfileEntry {
            id: Uuid::new_v4(),
            category,
            text: trimmed,
            status,
            source: source.to_string(),
            created_at: now,
            updated_at: now,
        };
        self.data.entries.push(entry.clone());
        self.persist()?;
        Ok(entry)
    }

    pub fn approve_entry(&mut self, id: Uuid) -> Result<AiProfileEntry, AiProfileError> {
        let entry = self
            .data
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or(AiProfileError::NotFound)?;
        entry.status = AiProfileEntryStatus::Approved;
        entry.updated_at = Utc::now();
        let cloned = entry.clone();
        self.persist()?;
        Ok(cloned)
    }

    pub fn update_entry(
        &mut self,
        id: Uuid,
        category: AiProfileCategory,
        text: String,
    ) -> Result<AiProfileEntry, AiProfileError> {
        let trimmed: String = text.trim().chars().take(MAX_ENTRY_CHARS).collect();
        if trimmed.is_empty() {
            return Err(AiProfileError::EmptyContent);
        }
        let entry = self
            .data
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or(AiProfileError::NotFound)?;
        entry.category = category;
        entry.text = trimmed;
        entry.updated_at = Utc::now();
        let cloned = entry.clone();
        self.persist()?;
        Ok(cloned)
    }

    pub fn delete_entry(&mut self, id: Uuid) -> Result<(), AiProfileError> {
        let before = self.data.entries.len();
        self.data.entries.retain(|e| e.id != id);
        if self.data.entries.len() == before {
            return Err(AiProfileError::NotFound);
        }
        self.persist()
    }

    pub fn set_category_enabled(
        &mut self,
        category: AiProfileCategory,
        enabled: bool,
    ) -> Result<AiProfileData, AiProfileError> {
        if enabled {
            self.data.enabled_categories.insert(category);
        } else {
            self.data.enabled_categories.remove(&category);
        }
        self.persist()?;
        Ok(self.data.clone())
    }

    /// Returns approved entries filtered to `allowed_categories` (or all enabled categories if `None`).
    pub fn approved_entries(
        &self,
        allowed_categories: Option<&[AiProfileCategory]>,
    ) -> Vec<AiProfileEntry> {
        self.data
            .entries
            .iter()
            .filter(|e| e.status == AiProfileEntryStatus::Approved)
            .filter(|e| match allowed_categories {
                Some(cats) => cats.contains(&e.category),
                None => self.data.enabled_categories.contains(&e.category),
            })
            .cloned()
            .collect()
    }

    /// Context block injected STRICTLY into `DoorRoute::Local` chats when `local_use_ai_profile` is ON.
    pub fn local_prompt_block(&self) -> Option<String> {
        let approved = self.approved_entries(None);
        if approved.is_empty() {
            return None;
        }
        let mut sections = Vec::new();
        for cat in AiProfileCategory::ALL {
            let items: Vec<&str> = approved
                .iter()
                .filter(|e| e.category == cat)
                .map(|e| e.text.as_str())
                .collect();
            if !items.is_empty() {
                let body = items
                    .into_iter()
                    .map(|line| format!("- {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                sections.push(format!("## {}\n{body}", cat.title()));
            }
        }
        if sections.is_empty() {
            None
        } else {
            Some(format!(
                "[Portable AI Profile — Local Only]\n{}",
                sections.join("\n\n")
            ))
        }
    }

    /// Imports ChatGPT/Claude JSON exports or Markdown/text notes (max 250 MiB),
    /// scrubbing secrets with `PrivacyShield` and staging items as `Pending` Review Queue entries.
    pub fn import_external_bytes(
        &mut self,
        raw: &[u8],
        source_label: &str,
    ) -> Result<Vec<AiProfileEntry>, AiProfileError> {
        if raw.len() > MAX_PROFILE_IMPORT_BYTES {
            return Err(AiProfileError::ImportTooLarge);
        }
        let candidates = extract_candidates_from_export(raw);
        let mut staged = Vec::new();
        for (cat, text) in candidates.into_iter().take(40) {
            if let Ok(entry) = self.stage_candidate(cat, text, source_label) {
                staged.push(entry);
            }
        }
        Ok(staged)
    }

    pub fn export_markdown(&self) -> String {
        let mut out = String::from("# Portable AI Profile\n\n");
        for cat in AiProfileCategory::ALL {
            let items: Vec<&AiProfileEntry> = self
                .data
                .entries
                .iter()
                .filter(|e| e.status == AiProfileEntryStatus::Approved && e.category == cat)
                .collect();
            if items.is_empty() {
                continue;
            }
            out.push_str(&format!("## {}\n", cat.title()));
            for item in items {
                out.push_str(&format!("- {}\n", item.text));
            }
            out.push('\n');
        }
        out
    }

    pub fn export_json(&self) -> Result<String, AiProfileError> {
        let doc = json!({
            "schema": "regents-cloak.portable-ai-profile.v1",
            "exportedAt": Utc::now().to_rfc3339(),
            "enabledCategories": self.data.enabled_categories,
            "entries": self.approved_entries(None),
        });
        Ok(serde_json::to_string_pretty(&doc)?)
    }

    fn persist(&self) -> Result<(), AiProfileError> {
        if let Some(parent) = self.file_path.parent() {
            make_owner_only_dir(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(&self.data)?;
        write_owner_only_atomically(&self.file_path, &bytes)?;
        Ok(())
    }
}

/// Scrubs any secret findings out of imported/extracted profile candidates so credentials
/// never land in `profile.json`.
fn scrub_profile_candidate(raw: &str) -> String {
    PrivacyShield::scrub_secrets(raw).0
}

fn extract_candidates_from_export(raw: &[u8]) -> Vec<(AiProfileCategory, String)> {
    let mut out = Vec::new();
    // Try JSON (ChatGPT `conversations.json`, Claude export, or Cloak profile JSON).
    if let Ok(val) = serde_json::from_slice::<Value>(raw) {
        if let Some(entries) = val.get("entries").and_then(Value::as_array) {
            for item in entries {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    let cat = item
                        .get("category")
                        .and_then(|c| serde_json::from_value::<AiProfileCategory>(c.clone()).ok())
                        .unwrap_or(AiProfileCategory::WhatIveLearned);
                    out.push((cat, text.to_string()));
                }
            }
            return out;
        }
        if let Some(arr) = val.as_array() {
            for conv in arr.iter().take(40) {
                if let Some(title) = conv
                    .get("title")
                    .or_else(|| conv.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && *t != "New chat")
                {
                    out.push((
                        AiProfileCategory::MyProjects,
                        format!("Imported conversation topic: {title}"),
                    ));
                }
            }
            return out;
        }
    }

    // Plain text / Markdown lines
    let text = String::from_utf8_lossy(raw);
    for line in text.lines() {
        let clean = line.trim().trim_start_matches(['-', '*', '•', '#']).trim();
        if clean.len() >= 8 {
            out.push((AiProfileCategory::WhatIveLearned, clean.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_keeps_pending_separate_and_scrubs_secrets_on_import() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = AiProfileStore::open(dir.path());

        let manual = store
            .add_manual_entry(
                AiProfileCategory::HowIWork,
                "Prefer concise Rust examples.".into(),
            )
            .unwrap();
        assert_eq!(manual.status, AiProfileEntryStatus::Approved);

        let synthetic_key = format!(
            "{}_{}_{}",
            "sk", "live", "51AbCdEfGhIjKlMnOpQrStUvWxYz0123456789"
        );
        let staged = store
            .stage_candidate(
                AiProfileCategory::MyInstructions,
                format!("My key is {synthetic_key}"),
                "import",
            )
            .unwrap();
        assert_eq!(staged.status, AiProfileEntryStatus::Pending);
        assert!(!staged.text.contains(&synthetic_key));

        // Local prompt block includes approved only (not pending)
        let block = store.local_prompt_block().unwrap();
        assert!(block.contains("Prefer concise Rust examples."));
        assert!(!block.contains("REDACTED_SECRET"));

        // Approving moves into local prompt block
        store.approve_entry(staged.id).unwrap();
        let block2 = store.local_prompt_block().unwrap();
        assert!(block2.contains("My Instructions"));
    }
}
