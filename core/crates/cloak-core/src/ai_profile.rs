//! Portable AI Profile (`<data_dir>/profile/profile.json`, owner-only `0600`).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;
use crate::privacy_shield::PrivacyShield;
use crate::storage::SyncedJsonStore;

pub const MAX_PROFILE_IMPORT_BYTES: usize = 250 * 1024 * 1024;
const MAX_ENTRY_CHARS: usize = 1_200;
const MAX_IMPORT_CANDIDATES: usize = 40;
#[derive(Debug, Error)]
pub enum AiProfileError {
    #[error("{0}")] ImportFormat(String),
    #[error("Profile entry text cannot be empty.")] EmptyContent,
    #[error("Profile entry not found.")] NotFound,
    #[error("Import file exceeds the 250 MiB limit.")] ImportTooLarge,
    #[error("AI Profile file could not be read ({0}); stopped to protect your saved data until recovered.")] Corrupted(String),
    #[error("Storage error: {0}")] Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")] Serde(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProfileCategory { AboutMe, HowIWork, MyProjects, WhatIveLearned, MyInstructions }

impl AiProfileCategory {
    pub const ALL: [Self; 5] = [Self::AboutMe, Self::HowIWork, Self::MyProjects, Self::WhatIveLearned, Self::MyInstructions];
    pub const fn title(self) -> &'static str {
        match self { Self::AboutMe => "About Me", Self::HowIWork => "How I Work", Self::MyProjects => "My Projects", Self::WhatIveLearned => "What I've Learned", Self::MyInstructions => "My Instructions" }
    }
    pub const fn as_str(self) -> &'static str {
        match self { Self::AboutMe => "about_me", Self::HowIWork => "how_i_work", Self::MyProjects => "my_projects", Self::WhatIveLearned => "what_ive_learned", Self::MyInstructions => "my_instructions" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProfileEntryStatus { Approved, Pending }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProfileEntry {
    pub id: Uuid, pub category: AiProfileCategory, pub text: String, pub status: AiProfileEntryStatus,
    pub source: String, pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProfileData {
    pub enabled_categories: BTreeSet<AiProfileCategory>,
    pub entries: Vec<AiProfileEntry>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_entry_ids: BTreeSet<Uuid>,
}

impl Default for AiProfileData {
    fn default() -> Self {
        Self {
            enabled_categories: AiProfileCategory::ALL.into_iter().collect(),
            entries: Vec::new(),
            disabled_entry_ids: BTreeSet::new(),
        }
    }
}

impl<'de> Deserialize<'de> for AiProfileData {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct MacItem {
            id: Uuid,
            category: AiProfileCategory,
            text: String,
            is_enabled: bool,
            review_state: String,
            provenance: Source,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
        }
        #[derive(Deserialize)]
        struct Source {
            kind: String,
        }
        #[derive(Deserialize)]
        #[serde(untagged, rename_all_fields = "camelCase")]
        enum Saved {
            Current {
                enabled_categories: BTreeSet<AiProfileCategory>,
                entries: Vec<AiProfileEntry>,
                #[serde(default)]
                disabled_entry_ids: BTreeSet<Uuid>,
            },
            Mac {
                version: u32,
                items: Vec<MacItem>,
            },
        }
        let items = match Saved::deserialize(d)? {
            Saved::Current { enabled_categories, entries, disabled_entry_ids } => {
                return Ok(Self { enabled_categories, entries, disabled_entry_ids });
            }
            Saved::Mac { version: 1, items } => items,
            Saved::Mac { .. } => return Err(serde::de::Error::custom("Unsupported profile version")),
        };
        let mut data = Self::default();
        for item in items {
            let status = match item.review_state.as_str() {
                "approved" => AiProfileEntryStatus::Approved,
                "dismissed" => continue,
                _ => AiProfileEntryStatus::Pending,
            };
            if !item.is_enabled {
                data.disabled_entry_ids.insert(item.id);
            }
            data.entries.push(AiProfileEntry {
                id: item.id,
                category: item.category,
                text: item.text,
                status,
                source: item.provenance.kind,
                created_at: item.created_at,
                updated_at: item.updated_at,
            });
        }
        Ok(data)
    }
}

pub struct AiProfileStore {
    store: SyncedJsonStore<AiProfileData>,
}

impl AiProfileStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("profile").join("profile.json");
        Self { store: SyncedJsonStore::open(path, "AI Profile", "ai-profile") }
    }
    pub fn is_corrupted(&self) -> bool { self.store.is_corrupted() }
    pub fn corrupt_reason(&self) -> Option<&str> { self.store.corrupt_reason() }
    pub fn quarantined_path(&self) -> Option<&Path> { self.store.quarantined_path() }
    fn mutate<R>(&mut self, f: impl FnOnce(&mut AiProfileData) -> Result<R, AiProfileError>) -> Result<R, AiProfileError> {
        self.store.mutate_locked(AiProfileError::Corrupted, f)
    }
    pub fn snapshot(&self) -> AiProfileData { self.store.fresh() }
    pub fn serialize_state(&self) -> Result<Vec<u8>, AiProfileError> { Ok(serde_json::to_vec_pretty(&self.store.fresh())?) }
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), AiProfileError> { self.store.restore_locked(bytes) }
    pub fn add_manual_entry(
        &mut self,
        category: AiProfileCategory,
        text: String,
    ) -> Result<AiProfileEntry, AiProfileError> {
        self.insert_entry(
            category,
            &text,
            AiProfileEntryStatus::Approved,
            "manual",
            false,
        )
    }
    pub fn stage_candidate(
        &mut self,
        category: AiProfileCategory,
        text: String,
        source: &str,
    ) -> Result<AiProfileEntry, AiProfileError> {
        self.insert_entry(category, &text, AiProfileEntryStatus::Pending, source, true)
    }
    fn insert_entry(
        &mut self,
        category: AiProfileCategory,
        text: &str,
        status: AiProfileEntryStatus,
        source: &str,
        scrub_secrets: bool,
    ) -> Result<AiProfileEntry, AiProfileError> {
        let entry = build_entry(category, text, status, source, scrub_secrets)?;
        self.mutate(|d| {
            d.entries.push(entry.clone());
            Ok(entry)
        })
    }
    pub fn approve_entry(&mut self, id: Uuid) -> Result<AiProfileEntry, AiProfileError> {
        self.mutate(|d| {
            let e = d.entries.iter_mut().find(|e| e.id == id).ok_or(AiProfileError::NotFound)?;
            e.status = AiProfileEntryStatus::Approved;
            e.updated_at = Utc::now();
            d.disabled_entry_ids.remove(&id);
            Ok(e.clone())
        })
    }
    pub fn set_entry_enabled(&mut self, id: Uuid, enabled: bool) -> Result<AiProfileEntry, AiProfileError> {
        self.mutate(|d| {
            let e = d.entries.iter_mut().find(|e| e.id == id).ok_or(AiProfileError::NotFound)?;
            if enabled {
                d.disabled_entry_ids.remove(&id);
            } else {
                d.disabled_entry_ids.insert(id);
            }
            e.updated_at = Utc::now();
            Ok(e.clone())
        })
    }
    pub fn replace_data(&mut self, data: AiProfileData) -> Result<(), AiProfileError> {
        let bytes = serde_json::to_vec_pretty(&data)?;
        self.store.restore_locked(&bytes)
    }
    pub fn delete_entry(&mut self, id: Uuid) -> Result<(), AiProfileError> {
        self.mutate(|d| {
            let before = d.entries.len();
            d.entries.retain(|e| e.id != id);
            d.disabled_entry_ids.remove(&id);
            if d.entries.len() == before { Err(AiProfileError::NotFound) } else { Ok(()) }
        })
    }
    pub fn set_category_enabled(&mut self, category: AiProfileCategory, enabled: bool) -> Result<AiProfileData, AiProfileError> {
        self.mutate(|d| { if enabled { d.enabled_categories.insert(category); } else { d.enabled_categories.remove(&category); } Ok(d.clone()) })
    }
    pub fn approved_entries(&self, allowed_categories: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> {
        let d = self.store.fresh();
        let disabled = d.disabled_entry_ids;
        let enabled_cats = d.enabled_categories;
        d.entries
            .into_iter()
            .filter(|e| e.status == AiProfileEntryStatus::Approved && !disabled.contains(&e.id))
            .filter(|e| allowed_categories.map_or_else(|| enabled_cats.contains(&e.category), |c| c.contains(&e.category)))
            .collect()
    }
    /// Context block injected STRICTLY into `DoorRoute::Local` chats when `local_use_ai_profile` is ON.
    pub fn local_prompt_block(&self) -> Option<String> {
        let sections = format_sections(&self.approved_entries(None));
        (!sections.is_empty()).then(|| format!("[Portable AI Profile — Local Only]\n{}", sections.join("\n\n")))
    }
    pub fn import_external_bytes(
        &mut self,
        raw: &[u8],
        source_label: &str,
    ) -> Result<Vec<AiProfileEntry>, AiProfileError> {
        if raw.len() > MAX_PROFILE_IMPORT_BYTES {
            return Err(AiProfileError::ImportTooLarge);
        }
        let json_array = raw.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[');
        let (label, candidates) = if raw.starts_with(b"PK") || json_array {
            let suggestions = crate::conversation_export::suggestions(raw)
                .map_err(AiProfileError::ImportFormat)?;
            let resolved_label = if source_label.trim().is_empty() {
                suggestions.source
            } else {
                source_label
            };
            (resolved_label, suggestions.items)
        } else {
            (source_label, extract_candidates_from_export(raw))
        };
        let entries: Vec<AiProfileEntry> = candidates
            .into_iter()
            .map(|(category, text)| {
                build_entry(category, &text, AiProfileEntryStatus::Pending, label, true)
            })
            .collect::<Result<_, _>>()?;
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        self.mutate(|d| {
            d.entries.extend(entries.iter().cloned());
            Ok(entries)
        })
    }
    pub fn export_markdown(&self) -> String {
        let d = self.store.fresh();
        let approved: Vec<AiProfileEntry> = d
            .entries
            .into_iter()
            .filter(|e| e.status == AiProfileEntryStatus::Approved && !d.disabled_entry_ids.contains(&e.id))
            .collect();
        let sections = format_sections(&approved);
        if sections.is_empty() { "# Portable AI Profile\n\n".into() } else { format!("# Portable AI Profile\n\n{}\n\n", sections.join("\n\n")) }
    }
    pub fn export_json(&self) -> Result<String, AiProfileError> {
        let d = self.store.fresh();
        Ok(serde_json::to_string_pretty(&json!({ "schema": "regents-cloak.portable-ai-profile.v1", "exportedAt": Utc::now().to_rfc3339(), "enabledCategories": d.enabled_categories, "entries": self.approved_entries(None) }))?)
    }
}

fn build_entry(
    category: AiProfileCategory,
    text: &str,
    status: AiProfileEntryStatus,
    source: &str,
    scrub_secrets: bool,
) -> Result<AiProfileEntry, AiProfileError> {
    let cleaned = if scrub_secrets {
        Cow::Owned(PrivacyShield::scrub_secrets(text).0)
    } else {
        Cow::Borrowed(text)
    };
    let trimmed: String = cleaned.trim().chars().take(MAX_ENTRY_CHARS).collect();
    if trimmed.is_empty() {
        return Err(AiProfileError::EmptyContent);
    }
    let now = Utc::now();
    Ok(AiProfileEntry {
        id: Uuid::new_v4(),
        category,
        text: trimmed,
        status,
        source: source.into(),
        created_at: now,
        updated_at: now,
    })
}

fn format_sections(entries: &[AiProfileEntry]) -> Vec<String> {
    AiProfileCategory::ALL.into_iter().filter_map(|cat| {
        let lines: Vec<String> = entries.iter().filter(|e| e.category == cat).map(|e| format!("- {}", e.text)).collect();
        (!lines.is_empty()).then(|| format!("## {}\n{}", cat.title(), lines.join("\n")))
    }).collect()
}

fn extract_candidates_from_export(raw: &[u8]) -> Vec<(AiProfileCategory, String)> {
    if let Ok(val) = serde_json::from_slice::<Value>(raw) {
        if let Some(entries) = val.get("entries").and_then(Value::as_array) {
            return entries.iter().filter_map(|item| {
                let text = item.get("text")?.as_str()?.to_string();
                let cat = item.get("category").and_then(|c| serde_json::from_value(c.clone()).ok()).unwrap_or(AiProfileCategory::WhatIveLearned);
                Some((cat, text))
            }).take(MAX_IMPORT_CANDIDATES).collect();
        }
    }
    String::from_utf8_lossy(raw).lines().filter_map(|line| {
        let clean = line.trim().trim_start_matches(['-', '*', '•', '#']).trim();
        (clean.len() >= 8).then(|| (AiProfileCategory::WhatIveLearned, clean.to_string()))
    }).take(MAX_IMPORT_CANDIDATES).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn profile_keeps_pending_separate_and_scrubs_secrets_on_import() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = AiProfileStore::open(dir.path());
        assert_eq!(store.add_manual_entry(AiProfileCategory::HowIWork, "Prefer concise Rust examples.".into()).unwrap().status, AiProfileEntryStatus::Approved);
        let key = format!("{}_{}_{}", "sk", "live", "51AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
        let staged = store.stage_candidate(AiProfileCategory::MyInstructions, format!("My key is {key}"), "import").unwrap();
        assert!(staged.status == AiProfileEntryStatus::Pending && !staged.text.contains(&key));
        let block = store.local_prompt_block().unwrap();
        assert!(block.contains("Prefer concise Rust examples.") && !block.contains("REDACTED_SECRET"));
        store.approve_entry(staged.id).unwrap();
        assert!(store.local_prompt_block().unwrap().contains("My Instructions"));
        // CR2-2 & CR2-4: CLI sibling write preserved + corrupt profile fails closed.
        AiProfileStore::open(dir.path()).add_manual_entry(AiProfileCategory::AboutMe, "CLI note".into()).unwrap();
        store.add_manual_entry(AiProfileCategory::MyProjects, "GUI note".into()).unwrap();
        assert_eq!(AiProfileStore::open(dir.path()).snapshot().entries.len(), 4);
        let cdir = tempfile::tempdir().unwrap();
        let p = cdir.path().join("profile").join("profile.json");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"{bad").unwrap();
        let mut bad = AiProfileStore::open(cdir.path());
        assert!(bad.is_corrupted() && bad.quarantined_path().is_some_and(|q| q.exists()));
        assert!(matches!(bad.add_manual_entry(AiProfileCategory::AboutMe, "x".into()), Err(AiProfileError::Corrupted(_))));
        assert_eq!(fs::read(&p).unwrap(), b"{bad");
    }
}
