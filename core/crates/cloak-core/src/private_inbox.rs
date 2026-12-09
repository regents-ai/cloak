//! Private Inbox (`<data_dir>/private-inbox/items.json`, owner-only `0600`).
//! Captures local notes/documents/transcripts while hard-refusing `.env` and key files.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

const MAX_INBOX_ITEM_CHARS: usize = 64_000;
const MAX_INBOX_TITLE_CHARS: usize = 200;

#[derive(Debug, Error)]
pub enum PrivateInboxError {
    #[error("Refused sensitive file '{0}': Private Inbox never ingests .env or key material.")]
    RefusedSecretFile(String),
    #[error("Private Inbox item text cannot be empty.")]
    EmptyContent,
    #[error("Private Inbox item not found.")]
    NotFound,
    #[error("Storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivateInboxSource {
    Note,
    Clipboard,
    File,
    Pdf,
    ImageOcr,
    AudioTranscript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PrivateInboxStatus {
    #[default]
    Inbox,
    Triaged,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateInboxItem {
    pub id: Uuid,
    pub title: String,
    pub content: String,
    pub source: PrivateInboxSource,
    #[serde(default)]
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
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || matches!(ext.as_str(), "pem" | "key" | "p12" | "pfx" | "keystore" | "jks" | "kdbx" | "cloakvault")
}

/// Produces a safe `.md` filename slug when promoting an inbox item into an Approved Library folder.
pub fn safe_library_slug(title: &str) -> String {
    let (mut out, mut last_dash) = (String::new(), false);
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 60 { break; }
    }
    let clean = out.trim_matches('-');
    if clean.is_empty() { "inbox-note.md".into() } else { format!("{clean}.md") }
}

pub struct PrivateInboxStore {
    file_path: PathBuf,
    items: Vec<PrivateInboxItem>,
}

impl PrivateInboxStore {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("private-inbox").join("items.json");
        let items = fs::read(&file_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file_path, items }
    }

    pub fn list(&self) -> Vec<PrivateInboxItem> {
        let mut out = self.items.clone();
        out.sort_by_key(|i| std::cmp::Reverse(i.created_at));
        out
    }

    pub fn get(&self, id: Uuid) -> Option<&PrivateInboxItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn serialize_state(&self) -> Result<Vec<u8>, PrivateInboxError> {
        Ok(serde_json::to_vec_pretty(&self.items)?)
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), PrivateInboxError> {
        self.items = serde_json::from_slice(bytes)?;
        self.persist()
    }

    pub fn add_item(
        &mut self,
        title: Option<String>,
        content: String,
        source: PrivateInboxSource,
        source_label: Option<String>,
    ) -> Result<PrivateInboxItem, PrivateInboxError> {
        if let Some(ref label) = source_label
            && matches!(source, PrivateInboxSource::File | PrivateInboxSource::Pdf | PrivateInboxSource::ImageOcr)
            && is_refused_secret_file(Path::new(label))
        {
            return Err(PrivateInboxError::RefusedSecretFile(label.clone()));
        }
        let trimmed = content.trim();
        if trimmed.is_empty() { return Err(PrivateInboxError::EmptyContent); }
        let clipped: String = trimmed.chars().take(MAX_INBOX_ITEM_CHARS).collect();
        let derived_title = title
            .map(|t| t.trim().chars().take(MAX_INBOX_TITLE_CHARS).collect::<String>())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| clipped.lines().next().unwrap_or("Untitled note").chars().take(72).collect());
        let now = Utc::now();
        let item = PrivateInboxItem {
            id: Uuid::new_v4(), title: derived_title, content: clipped, source, source_label,
            status: PrivateInboxStatus::Inbox, promoted_to: Vec::new(), created_at: now, updated_at: now,
        };
        self.items.push(item.clone());
        self.persist()?;
        Ok(item)
    }

    pub fn set_status(&mut self, id: Uuid, status: PrivateInboxStatus) -> Result<PrivateInboxItem, PrivateInboxError> {
        let item = self.items.iter_mut().find(|i| i.id == id).ok_or(PrivateInboxError::NotFound)?;
        item.status = status;
        item.updated_at = Utc::now();
        let cloned = item.clone();
        self.persist()?;
        Ok(cloned)
    }

    pub fn record_promotion(&mut self, id: Uuid, target: &str) -> Result<PrivateInboxItem, PrivateInboxError> {
        let item = self.items.iter_mut().find(|i| i.id == id).ok_or(PrivateInboxError::NotFound)?;
        if !item.promoted_to.iter().any(|t| t == target) { item.promoted_to.push(target.into()); }
        if item.status == PrivateInboxStatus::Inbox { item.status = PrivateInboxStatus::Triaged; }
        item.updated_at = Utc::now();
        let cloned = item.clone();
        self.persist()?;
        Ok(cloned)
    }

    pub fn delete(&mut self, id: Uuid) -> Result<(), PrivateInboxError> {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        if self.items.len() == before { return Err(PrivateInboxError::NotFound); }
        self.persist()
    }

    fn persist(&self) -> Result<(), PrivateInboxError> {
        if let Some(parent) = self.file_path.parent() { make_owner_only_dir(parent)?; }
        write_owner_only_atomically(&self.file_path, &serde_json::to_vec_pretty(&self.items)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_secret_files_and_persists_promotions() {
        for p in ["/app/.env", ".env.production", "server.pem", "private.key", "backup.cloakvault"] {
            assert!(is_refused_secret_file(Path::new(p)), "{p}");
        }
        assert!(!is_refused_secret_file(Path::new("meeting-notes.md")));

        let dir = tempfile::tempdir().unwrap();
        let mut store = PrivateInboxStore::open(dir.path());
        assert!(matches!(store.add_item(None, "API_KEY=secret".into(), PrivateInboxSource::File, Some(".env.local".into())), Err(PrivateInboxError::RefusedSecretFile(_))));
        let item = store.add_item(Some("Q4 Roadmap Notes".into()), "Ship Windows 0.7.0 parity cleanly.".into(), PrivateInboxSource::Note, None).unwrap();
        assert_eq!(safe_library_slug(&item.title), "q4-roadmap-notes.md");

        let promoted = store.record_promotion(item.id, "ai_profile").unwrap();
        assert_eq!((promoted.status, promoted.promoted_to.as_slice()), (PrivateInboxStatus::Triaged, &["ai_profile".to_string()][..]));
        assert_eq!(PrivateInboxStore::open(dir.path()).list().len(), 1);
    }
}
