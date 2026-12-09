//! Portable AI Profile (`<data_dir>/profile/profile.json`, owner-only `0600`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;
use crate::privacy_shield::PrivacyShield;
use crate::storage::{self, make_owner_only_dir, write_owner_only_atomically};

pub const MAX_PROFILE_IMPORT_BYTES: usize = 250 * 1024 * 1024;
const MAX_ENTRY_CHARS: usize = 1_200;

#[derive(Debug, Error)]
pub enum AiProfileError {
    #[error("Profile entry text cannot be empty.")] EmptyContent,
    #[error("Profile entry not found.")] NotFound,
    #[error("Import file exceeds the 250 MiB limit.")] ImportTooLarge,
    #[error("AI Profile file could not be read fail-closed ({0}); refusing to overwrite until recovered.")] Corrupted(String),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProfileData { pub enabled_categories: BTreeSet<AiProfileCategory>, pub entries: Vec<AiProfileEntry> }

impl Default for AiProfileData {
    fn default() -> Self { Self { enabled_categories: AiProfileCategory::ALL.into_iter().collect(), entries: Vec::new() } }
}

pub struct AiProfileStore {
    file_path: PathBuf, data: AiProfileData, disk_stamp: Option<(std::time::SystemTime, u64)>,
    corrupt_reason: Option<String>, quarantined_path: Option<PathBuf>,
}

fn load_profile_file(path: &Path) -> (AiProfileData, Option<String>, Option<PathBuf>) {
    match fs::read(path) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(data) => (data, None, None),
            Err(e) => (AiProfileData::default(), Some(format!("unparseable AI Profile JSON: {e}")), storage::quarantine_corrupt_file(path, &b, "ai-profile")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (AiProfileData::default(), None, None),
        Err(e) => (AiProfileData::default(), Some(format!("unreadable AI Profile file: {e}")), None),
    }
}

impl AiProfileStore {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("profile").join("profile.json");
        let (data, corrupt_reason, quarantined_path) = load_profile_file(&file_path);
        Self { disk_stamp: storage::file_stamp(&file_path), file_path, data, corrupt_reason, quarantined_path }
    }
    pub fn is_corrupted(&self) -> bool { self.corrupt_reason.is_some() }
    pub fn corrupt_reason(&self) -> Option<&str> { self.corrupt_reason.as_deref() }
    pub fn quarantined_path(&self) -> Option<&Path> { self.quarantined_path.as_deref() }
    pub fn acknowledge_corrupt_reset(&mut self) -> Result<(), AiProfileError> { self.corrupt_reason = None; self.data = AiProfileData::default(); self.persist() }
    fn reload_if_changed(&mut self) {
        let cur = storage::file_stamp(&self.file_path);
        if cur != self.disk_stamp {
            let (data, corrupt_reason, q) = load_profile_file(&self.file_path);
            self.data = data; self.corrupt_reason = corrupt_reason;
            if q.is_some() { self.quarantined_path = q; }
            self.disk_stamp = cur;
        }
    }
    fn mutate<R>(&mut self, f: impl FnOnce(&mut AiProfileData) -> Result<R, AiProfileError>) -> Result<R, AiProfileError> {
        let path = self.file_path.clone();
        storage::with_file_lock::<R, AiProfileError>(&path, || {
            self.reload_if_changed();
            if let Some(ref reason) = self.corrupt_reason { return Err(AiProfileError::Corrupted(reason.clone())); }
            let out = f(&mut self.data)?;
            self.persist()?;
            Ok(out)
        })
    }
    fn fresh_data(&self) -> AiProfileData {
        if storage::file_stamp(&self.file_path) != self.disk_stamp { load_profile_file(&self.file_path).0 } else { self.data.clone() }
    }
    pub fn snapshot(&self) -> AiProfileData { self.fresh_data() }
    pub fn serialize_state(&self) -> Result<Vec<u8>, AiProfileError> { Ok(serde_json::to_vec_pretty(&self.fresh_data())?) }
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), AiProfileError> {
        let parsed: AiProfileData = serde_json::from_slice(bytes)?;
        let path = self.file_path.clone();
        storage::with_file_lock::<(), AiProfileError>(&path, || { self.corrupt_reason = None; self.data = parsed; self.persist() })
    }
    pub fn add_manual_entry(&mut self, category: AiProfileCategory, text: String) -> Result<AiProfileEntry, AiProfileError> {
        self.insert_entry(category, text, AiProfileEntryStatus::Approved, "manual")
    }
    pub fn stage_candidate(&mut self, category: AiProfileCategory, text: String, source: &str) -> Result<AiProfileEntry, AiProfileError> {
        self.insert_entry(category, PrivacyShield::scrub_secrets(&text).0, AiProfileEntryStatus::Pending, source)
    }
    fn insert_entry(&mut self, category: AiProfileCategory, text: String, status: AiProfileEntryStatus, source: &str) -> Result<AiProfileEntry, AiProfileError> {
        let trimmed: String = text.trim().chars().take(MAX_ENTRY_CHARS).collect();
        if trimmed.is_empty() { return Err(AiProfileError::EmptyContent); }
        let now = Utc::now();
        let entry = AiProfileEntry { id: Uuid::new_v4(), category, text: trimmed, status, source: source.into(), created_at: now, updated_at: now };
        self.mutate(|d| { d.entries.push(entry.clone()); Ok(entry) })
    }
    pub fn approve_entry(&mut self, id: Uuid) -> Result<AiProfileEntry, AiProfileError> {
        self.mutate(|d| { let e = d.entries.iter_mut().find(|e| e.id == id).ok_or(AiProfileError::NotFound)?; e.status = AiProfileEntryStatus::Approved; e.updated_at = Utc::now(); Ok(e.clone()) })
    }
    pub fn update_entry(&mut self, id: Uuid, category: AiProfileCategory, text: String) -> Result<AiProfileEntry, AiProfileError> {
        let trimmed: String = text.trim().chars().take(MAX_ENTRY_CHARS).collect();
        if trimmed.is_empty() { return Err(AiProfileError::EmptyContent); }
        self.mutate(|d| { let e = d.entries.iter_mut().find(|e| e.id == id).ok_or(AiProfileError::NotFound)?; e.category = category; e.text = trimmed; e.updated_at = Utc::now(); Ok(e.clone()) })
    }
    pub fn delete_entry(&mut self, id: Uuid) -> Result<(), AiProfileError> {
        self.mutate(|d| { let before = d.entries.len(); d.entries.retain(|e| e.id != id); if d.entries.len() == before { Err(AiProfileError::NotFound) } else { Ok(()) } })
    }
    pub fn set_category_enabled(&mut self, category: AiProfileCategory, enabled: bool) -> Result<AiProfileData, AiProfileError> {
        self.mutate(|d| { if enabled { d.enabled_categories.insert(category); } else { d.enabled_categories.remove(&category); } Ok(d.clone()) })
    }
    pub fn approved_entries(&self, allowed_categories: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> {
        let d = self.fresh_data();
        d.entries.into_iter().filter(|e| e.status == AiProfileEntryStatus::Approved)
            .filter(|e| allowed_categories.map_or_else(|| d.enabled_categories.contains(&e.category), |c| c.contains(&e.category)))
            .collect()
    }
    /// Context block injected STRICTLY into `DoorRoute::Local` chats when `local_use_ai_profile` is ON.
    pub fn local_prompt_block(&self) -> Option<String> {
        let sections = format_sections(&self.approved_entries(None));
        (!sections.is_empty()).then(|| format!("[Portable AI Profile — Local Only]\n{}", sections.join("\n\n")))
    }
    pub fn import_external_bytes(&mut self, raw: &[u8], source_label: &str) -> Result<Vec<AiProfileEntry>, AiProfileError> {
        if raw.len() > MAX_PROFILE_IMPORT_BYTES { return Err(AiProfileError::ImportTooLarge); }
        Ok(extract_candidates_from_export(raw).into_iter().take(40).filter_map(|(c, t)| self.stage_candidate(c, t, source_label).ok()).collect())
    }
    pub fn export_markdown(&self) -> String {
        let approved: Vec<AiProfileEntry> = self.fresh_data().entries.into_iter().filter(|e| e.status == AiProfileEntryStatus::Approved).collect();
        let sections = format_sections(&approved);
        if sections.is_empty() { "# Portable AI Profile\n\n".into() } else { format!("# Portable AI Profile\n\n{}\n\n", sections.join("\n\n")) }
    }
    pub fn export_json(&self) -> Result<String, AiProfileError> {
        let d = self.fresh_data();
        Ok(serde_json::to_string_pretty(&json!({ "schema": "regents-cloak.portable-ai-profile.v1", "exportedAt": Utc::now().to_rfc3339(), "enabledCategories": d.enabled_categories, "entries": self.approved_entries(None) }))?)
    }
    fn persist(&mut self) -> Result<(), AiProfileError> {
        if let Some(ref reason) = self.corrupt_reason { return Err(AiProfileError::Corrupted(reason.clone())); }
        if let Some(parent) = self.file_path.parent() { make_owner_only_dir(parent)?; }
        write_owner_only_atomically(&self.file_path, &serde_json::to_vec_pretty(&self.data)?)?;
        self.disk_stamp = storage::file_stamp(&self.file_path);
        Ok(())
    }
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
            }).collect();
        }
        if let Some(arr) = val.as_array() {
            return arr.iter().take(40).filter_map(|conv| {
                let title = conv.get("title").or_else(|| conv.get("name"))?.as_str()?.trim();
                (!title.is_empty() && title != "New chat").then(|| (AiProfileCategory::MyProjects, format!("Imported conversation topic: {title}")))
            }).collect();
        }
    }
    String::from_utf8_lossy(raw).lines().filter_map(|line| {
        let clean = line.trim().trim_start_matches(['-', '*', '•', '#']).trim();
        (clean.len() >= 8).then(|| (AiProfileCategory::WhatIveLearned, clean.to_string()))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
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
