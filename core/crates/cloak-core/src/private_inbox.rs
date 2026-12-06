//! Owner-only Private Inbox for local capture and triage into Portable AI Profile
//! (Review Queue), Local Memory (`MEMORY.md`), or approved Library folders —
//! cross-platform parity with macOS `PrivateInboxStore.swift`.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::portable_profile::{
    AIProfileCategory, AIProfileItem, AIProfileProvenance, AIProfileReviewState,
    AIProfileSourceKind, LOCAL_MEMORY_NOTES_LIMIT, LocalMemoryStore, PortableAIProfileStore,
    ensure_private_dir,
};
use crate::storage::{StorageError, default_data_dir, write_owner_only_atomically};

pub const PRIVATE_INBOX_MAX_TITLE_LENGTH: usize = 140;
pub const PRIVATE_INBOX_MAX_BODY_LENGTH: usize = 40_000;

#[derive(Debug, Error)]
pub enum PrivateInboxError {
    #[error("{0}")]
    Validation(String),
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("profile error: {0}")]
    Profile(#[from] crate::portable_profile::ProfileError),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrivateInboxSource {
    #[serde(rename = "note")]
    Note,
    #[serde(rename = "clipboard")]
    Clipboard,
    #[serde(rename = "file")]
    File,
    #[serde(rename = "pdf")]
    Pdf,
    #[serde(rename = "image_ocr")]
    ImageOcr,
    #[serde(rename = "audio_transcript")]
    AudioTranscript,
}

impl PrivateInboxSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Clipboard => "Clipboard",
            Self::File => "Document",
            Self::Pdf => "PDF",
            Self::ImageOcr => "Image OCR",
            Self::AudioTranscript => "Audio Transcript",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrivateInboxStatus {
    Inbox,
    Triaged,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateInboxItem {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub title: String,
    pub body: String,
    pub source: PrivateInboxSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_badge: Option<String>,
    pub status: PrivateInboxStatus,
    #[serde(default)]
    pub promoted_to: Vec<String>,
}

impl PrivateInboxItem {
    pub fn new(
        title: &str,
        body: &str,
        source: PrivateInboxSource,
        source_name: Option<String>,
        detail_badge: Option<String>,
    ) -> Self {
        let now = Utc::now();
        let trimmed_body: String = body
            .trim()
            .chars()
            .take(PRIVATE_INBOX_MAX_BODY_LENGTH)
            .collect();
        let resolved_title = if title.trim().is_empty() {
            derive_title(&trimmed_body, source.label())
        } else {
            title
                .trim()
                .chars()
                .take(PRIVATE_INBOX_MAX_TITLE_LENGTH)
                .collect()
        };
        Self {
            id: Uuid::new_v4(),
            created_at: now,
            updated_at: now,
            title: resolved_title,
            body: trimmed_body,
            source,
            source_name: source_name.and_then(|s| {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            }),
            detail_badge: detail_badge.and_then(|s| {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            }),
            status: PrivateInboxStatus::Inbox,
            promoted_to: Vec::new(),
        }
    }
}

fn derive_title(body: &str, fallback: &str) -> String {
    let first_line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let stripped = first_line.trim_start_matches('#').trim();
    if stripped.is_empty() {
        return fallback.to_string();
    }
    if stripped.chars().count() > 72 {
        let prefix: String = stripped.chars().take(72).collect();
        format!("{prefix}…")
    } else {
        stripped.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct PrivateInboxStore {
    folder: PathBuf,
}

impl PrivateInboxStore {
    pub fn default_folder() -> PathBuf {
        default_data_dir().join("private-inbox")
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
        self.folder.join("items.json")
    }

    pub fn load_all(&self) -> Vec<PrivateInboxItem> {
        let Ok(data) = fs::read(self.file_path()) else {
            return Vec::new();
        };
        serde_json::from_slice(&data).unwrap_or_default()
    }

    pub fn pending_count(&self) -> usize {
        self.load_all()
            .into_iter()
            .filter(|i| i.status == PrivateInboxStatus::Inbox)
            .count()
    }

    pub fn capture(
        &self,
        title: &str,
        body: &str,
        source: PrivateInboxSource,
        source_name: Option<String>,
        detail_badge: Option<String>,
    ) -> Result<PrivateInboxItem, PrivateInboxError> {
        if body.trim().is_empty() {
            return Err(PrivateInboxError::Validation(
                "Enter or paste text before saving to Private Inbox.".into(),
            ));
        }
        let item = PrivateInboxItem::new(title, body, source, source_name, detail_badge);
        let mut items = self.load_all();
        items.insert(0, item.clone());
        self.persist(&items)?;
        Ok(item)
    }

    /// Captures a local text/Markdown/JSON file into Private Inbox, refusing credential/key files.
    pub fn capture_file(&self, path: &Path) -> Result<PrivateInboxItem, PrivateInboxError> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let lower = name.to_ascii_lowercase();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if lower == ".env"
            || lower.starts_with(".env.")
            || matches!(
                ext.as_str(),
                "pem" | "key" | "p12" | "pfx" | "keystore" | "jks"
            )
        {
            return Err(PrivateInboxError::Validation(format!(
                "Cloak does not import credential or key files ({name}) into Private Inbox."
            )));
        }
        let text = fs::read_to_string(path)?;
        if text.trim().is_empty() {
            return Err(PrivateInboxError::Validation(format!(
                "No readable text found in {name}."
            )));
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&name)
            .to_string();
        self.capture(&stem, &text, PrivateInboxSource::File, Some(name), None)
    }

    pub fn record_promotion(
        &self,
        id: Uuid,
        destination: &str,
        mark_triaged: bool,
    ) -> Result<(), PrivateInboxError> {
        let dest = destination.trim();
        if dest.is_empty() {
            return Ok(());
        }
        let mut items = self.load_all();
        if let Some(item) = items.iter_mut().find(|i| i.id == id) {
            if !item.promoted_to.iter().any(|d| d == dest) {
                item.promoted_to.push(dest.to_string());
            }
            if mark_triaged && item.status == PrivateInboxStatus::Inbox {
                item.status = PrivateInboxStatus::Triaged;
            }
            item.updated_at = Utc::now();
            self.persist(&items)?;
        }
        Ok(())
    }

    pub fn stage_in_profile_review_queue(
        &self,
        item: &PrivateInboxItem,
        category: AIProfileCategory,
        text: &str,
        profile_store: &PortableAIProfileStore,
    ) -> Result<AIProfileItem, PrivateInboxError> {
        let clean = text.trim();
        if clean.is_empty() {
            return Err(PrivateInboxError::Validation(
                "Enter profile text before sending to the Review Queue.".into(),
            ));
        }
        let candidate = AIProfileItem::new(
            category,
            clean,
            AIProfileReviewState::Pending,
            AIProfileProvenance {
                kind: AIProfileSourceKind::PrivateInbox,
                source_title: Some(item.title.clone()),
                source_date: Some(item.created_at),
                quote: Some(AIProfileItem::clamp_quote(&item.body)),
                flags: Vec::new(),
            },
        );
        profile_store.stage_candidates(vec![candidate.clone()])?;
        self.record_promotion(item.id, &format!("AI Profile ({})", category.title()), true)?;
        Ok(candidate)
    }

    pub fn append_to_memory(
        &self,
        item: &PrivateInboxItem,
        note_line: &str,
        memory_store: &LocalMemoryStore,
    ) -> Result<(), PrivateInboxError> {
        let clean = note_line
            .replace("\r\n", " ")
            .replace('\n', " ")
            .trim()
            .to_string();
        if clean.is_empty() {
            return Err(PrivateInboxError::Validation(
                "Enter a concise memory bullet first.".into(),
            ));
        }
        let mut current = memory_store.load();
        let bullet = format!("- {clean}");
        let next = if current.memory.trim().is_empty() {
            bullet
        } else {
            format!("{}\n{bullet}", current.memory.trim())
        };
        if next.chars().count() > LOCAL_MEMORY_NOTES_LIMIT {
            return Err(PrivateInboxError::Validation(format!(
                "MEMORY.md exceeds its {LOCAL_MEMORY_NOTES_LIMIT}-character Hermes limit."
            )));
        }
        current.memory = next;
        memory_store.save(&current)?;
        self.record_promotion(item.id, "Memory", true)?;
        Ok(())
    }

    /// Saves a Private Inbox capture as a brand-new collision-safe `.md` file inside an approved
    /// Library folder (canonical check against `approved_folders`, zero overwrites).
    pub fn save_to_approved_library_folder(
        &self,
        item: &PrivateInboxItem,
        folder_path: &Path,
        approved_folders: &[PathBuf],
    ) -> Result<PathBuf, PrivateInboxError> {
        let canonical_target = fs::canonicalize(folder_path).map_err(|_| {
            PrivateInboxError::Validation("Choose an approved Library folder first.".into())
        })?;
        let is_approved = approved_folders.iter().any(|f| {
            fs::canonicalize(f)
                .map(|c| c == canonical_target)
                .unwrap_or(false)
        });
        if !is_approved || !canonical_target.is_dir() {
            return Err(PrivateInboxError::Validation(
                "Choose an approved Library folder first.".into(),
            ));
        }

        let slug = safe_filename_slug(&item.title);
        let mut dest = canonical_target.join(format!("{slug}.md"));
        let mut suffix = 2usize;
        while dest.exists() {
            dest = canonical_target.join(format!("{slug}-{suffix}.md"));
            suffix += 1;
        }

        let source_line = match &item.source_name {
            Some(name) => format!("{} ({name})", item.source.label()),
            None => item.source.label().to_string(),
        };
        let markdown = format!(
            "# {}\n\n- Captured: {}\n- Source: {}\n\n{}\n",
            item.title,
            item.created_at.to_rfc3339(),
            source_line,
            item.body
        );
        fs::write(&dest, markdown.as_bytes())?;
        let folder_name = canonical_target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Library");
        self.record_promotion(item.id, &format!("Library: {folder_name}"), true)?;
        Ok(dest)
    }

    pub fn replace_all(&self, mut items: Vec<PrivateInboxItem>) -> Result<(), PrivateInboxError> {
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        self.persist(&items)
    }

    fn persist(&self, items: &[PrivateInboxItem]) -> Result<(), PrivateInboxError> {
        ensure_private_dir(&self.folder)?;
        let bytes = serde_json::to_vec_pretty(items)?;
        write_owner_only_atomically(&self.file_path(), &bytes)?;
        Ok(())
    }
}

fn safe_filename_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !prev_dash && !slug.is_empty()
        {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    let trimmed = slug.trim_matches(['-', '.', '_']).to_string();
    if trimmed.is_empty() {
        "inbox-note".to_string()
    } else {
        trimmed
    }
}
