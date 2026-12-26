//! Private Inbox (`<data_dir>/private-inbox/items.json`, owner-only `0600`).
//! Captures local notes/documents/transcripts while hard-refusing `.env` and key files.

use std::path::Path;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use crate::storage::SyncedJsonStore;

const MAX_INBOX_ITEM_CHARS: usize = 64_000;
const MAX_INBOX_TITLE_CHARS: usize = 200;
#[derive(Debug, Error)]
pub enum PrivateInboxError {
    #[error("Refused sensitive file '{0}': Private Inbox never ingests .env or key material.")] RefusedSecretFile(String),
    #[error("Private Inbox item text cannot be empty.")] EmptyContent,
    #[error("Private Inbox item not found.")] NotFound,
    #[error("This note changed. Copy your edits and reopen it.")] Changed,
    #[error("Use at most 64,000 characters.")] TooLong,
    #[error("Private Inbox file could not be read ({0}); stopped to protect your saved data until recovered.")] Corrupted(String),
    #[error("Storage error: {0}")] Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")] Serde(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivateInboxSource {
    Note,
    Clipboard,
    File,
    Pdf,
    #[serde(alias = "imageOCR")]
    ImageOcr,
    #[serde(alias = "audioTranscript")]
    AudioTranscript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PrivateInboxStatus { #[default] Inbox, Triaged, Archived }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateInboxItem {
    pub id: Uuid,
    pub title: String,
    #[serde(alias = "body")]
    pub content: String,
    pub source: PrivateInboxSource,
    #[serde(default, alias = "sourceName")]
    pub source_label: Option<String>,
    pub status: PrivateInboxStatus,
    #[serde(default)]
    pub promoted_to: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Returns `true` if `path` looks like an environment secret or cryptographic key file.
pub fn is_refused_secret_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
        || matches!(ext.as_str(), "pem" | "key" | "p12" | "pfx" | "keystore" | "jks" | "kdbx" | "cloakvault")
}

/// Produces a safe `.md` filename slug when promoting an inbox item into an Approved Library folder.
pub fn safe_library_slug(title: &str) -> String {
    let (mut out, mut last_dash) = (String::new(), false);
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() { out.push(ch.to_ascii_lowercase()); last_dash = false; }
        else if !last_dash && !out.is_empty() { out.push('-'); last_dash = true; }
        if out.len() >= 60 { break; }
    }
    let clean = out.trim_matches('-');
    if clean.is_empty() { "inbox-note.md".into() } else { format!("{clean}.md") }
}

pub struct PrivateInboxStore {
    store: SyncedJsonStore<Vec<PrivateInboxItem>>,
}

impl PrivateInboxStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("private-inbox").join("items.json");
        Self { store: SyncedJsonStore::open(path, "Private Inbox", "private-inbox") }
    }
    pub fn is_corrupted(&self) -> bool { self.store.is_corrupted() }
    pub fn corrupt_reason(&self) -> Option<&str> { self.store.corrupt_reason() }
    pub fn quarantined_path(&self) -> Option<&Path> { self.store.quarantined_path() }
    fn mutate<R>(&mut self, f: impl FnOnce(&mut Vec<PrivateInboxItem>) -> Result<R, PrivateInboxError>) -> Result<R, PrivateInboxError> {
        self.store.mutate_locked(PrivateInboxError::Corrupted, f)
    }
    pub fn list(&self) -> Vec<PrivateInboxItem> { let mut out = self.store.fresh(); out.sort_by_key(|i| std::cmp::Reverse(i.created_at)); out }
    pub fn get(&self, id: Uuid) -> Option<&PrivateInboxItem> { self.store.data.iter().find(|i| i.id == id) }
    pub fn serialize_state(&self) -> Result<Vec<u8>, PrivateInboxError> { Ok(serde_json::to_vec_pretty(&self.store.fresh())?) }
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), PrivateInboxError> { self.store.restore_locked(bytes) }
    pub fn add_item(&mut self, title: Option<String>, content: String, source: PrivateInboxSource, source_label: Option<String>) -> Result<PrivateInboxItem, PrivateInboxError> {
        if let Some(ref label) = source_label && matches!(source, PrivateInboxSource::File | PrivateInboxSource::Pdf | PrivateInboxSource::ImageOcr) && is_refused_secret_file(Path::new(label)) {
            return Err(PrivateInboxError::RefusedSecretFile(label.clone()));
        }
        let trimmed = content.trim();
        if trimmed.is_empty() { return Err(PrivateInboxError::EmptyContent); }
        let clipped: String = trimmed.chars().take(MAX_INBOX_ITEM_CHARS).collect();
        let derived_title = title.map(|t| t.trim().chars().take(MAX_INBOX_TITLE_CHARS).collect::<String>()).filter(|t| !t.is_empty())
            .unwrap_or_else(|| clipped.lines().next().unwrap_or("Untitled note").chars().take(72).collect());
        let now = Utc::now();
        let item = PrivateInboxItem { id: Uuid::new_v4(), title: derived_title, content: clipped, source, source_label, status: PrivateInboxStatus::Inbox, promoted_to: Vec::new(), created_at: now, updated_at: now };
        self.mutate(|items| { items.push(item.clone()); Ok(item) })
    }
    pub fn edit_body(&mut self, id: Uuid, original: &str, text: &str) -> Result<(), PrivateInboxError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(PrivateInboxError::EmptyContent);
        }
        if text.chars().count() > MAX_INBOX_ITEM_CHARS {
            return Err(PrivateInboxError::TooLong);
        }
        self.mutate(|items| {
            let item = items.iter_mut().find(|i| i.id == id).ok_or(PrivateInboxError::NotFound)?;
            if item.content != original {
                return Err(PrivateInboxError::Changed);
            }
            if item.title == original.lines().next().unwrap_or_default().chars().take(72).collect::<String>() {
                item.title = text.lines().next().unwrap_or_default().chars().take(72).collect();
            }
            item.content = text.to_owned();
            item.updated_at = Utc::now();
            Ok(())
        })
    }
    pub fn set_status(&mut self, id: Uuid, status: PrivateInboxStatus) -> Result<PrivateInboxItem, PrivateInboxError> {
        self.mutate(|items| {
            let item = items.iter_mut().find(|i| i.id == id).ok_or(PrivateInboxError::NotFound)?;
            item.status = status; item.updated_at = Utc::now(); Ok(item.clone())
        })
    }
    pub fn replace_all(&mut self, mut items: Vec<PrivateInboxItem>) -> Result<(), PrivateInboxError> {
        items.sort_by_key(|i| std::cmp::Reverse(i.created_at));
        let bytes = serde_json::to_vec_pretty(&items)?;
        self.store.restore_locked(&bytes)
    }
    pub fn record_promotion(&mut self, id: Uuid, target: &str) -> Result<PrivateInboxItem, PrivateInboxError> {
        self.mutate(|items| {
            let item = items.iter_mut().find(|i| i.id == id).ok_or(PrivateInboxError::NotFound)?;
            if !item.promoted_to.iter().any(|t| t == target) { item.promoted_to.push(target.into()); }
            if item.status == PrivateInboxStatus::Inbox { item.status = PrivateInboxStatus::Triaged; }
            item.updated_at = Utc::now(); Ok(item.clone())
        })
    }
    pub fn delete(&mut self, id: Uuid) -> Result<(), PrivateInboxError> {
        self.mutate(|items| { let before = items.len(); items.retain(|i| i.id != id); if items.len() == before { Err(PrivateInboxError::NotFound) } else { Ok(()) } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn refuses_secret_files_and_persists_promotions() {
        for p in ["/app/.env", ".env.production", "server.pem", "private.key", "backup.cloakvault"] { assert!(is_refused_secret_file(Path::new(p)), "{p}"); }
        assert!(!is_refused_secret_file(Path::new("meeting-notes.md")));
        let dir = tempfile::tempdir().unwrap();
        let mut store = PrivateInboxStore::open(dir.path());
        assert!(matches!(store.add_item(None, "API_KEY=secret".into(), PrivateInboxSource::File, Some(".env.local".into())), Err(PrivateInboxError::RefusedSecretFile(_))));
        let item = store.add_item(Some("Q4 Roadmap Notes".into()), "Ship Windows 0.7.0 parity cleanly.".into(), PrivateInboxSource::Note, None).unwrap();
        assert_eq!(safe_library_slug(&item.title), "q4-roadmap-notes.md");
        let promoted = store.record_promotion(item.id, "ai_profile").unwrap();
        assert_eq!((promoted.status, promoted.promoted_to.as_slice()), (PrivateInboxStatus::Triaged, &["ai_profile".to_string()][..]));
        // CR2-2: Concurrent CLI write is preserved when GUI handle mutates later.
        PrivateInboxStore::open(dir.path()).add_item(Some("From CLI".into()), "Captured via CLI".into(), PrivateInboxSource::Note, None).unwrap();
        store.add_item(Some("From GUI".into()), "Captured via GUI".into(), PrivateInboxSource::Note, None).unwrap();
        assert_eq!(PrivateInboxStore::open(dir.path()).list().len(), 3);
        // CR2-4: Corrupt file quarantines fail-closed and refuses overwrite.
        let cdir = tempfile::tempdir().unwrap();
        let p = cdir.path().join("private-inbox").join("items.json");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"{corrupt").unwrap();
        let mut bad = PrivateInboxStore::open(cdir.path());
        assert!(bad.is_corrupted() && bad.quarantined_path().is_some_and(|q| q.exists()));
        assert!(matches!(bad.add_item(None, "x".into(), PrivateInboxSource::Note, None), Err(PrivateInboxError::Corrupted(_))));
        assert_eq!(fs::read(&p).unwrap(), b"{corrupt");
    }
}
