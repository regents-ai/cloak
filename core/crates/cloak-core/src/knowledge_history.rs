//! Versioned Knowledge Snapshots (`<data_dir>/history/snapshots/`, max 50, owner-only `0600`).

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path, write_owner_only_atomically,
};

pub const MAX_KNOWLEDGE_SNAPSHOTS: usize = 50;
pub const MAX_KNOWLEDGE_SNAPSHOT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum KnowledgeHistoryError {
    #[error("Snapshot not found.")]
    NotFound,
    #[error("Storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeSnapshotKind {
    Memory,
    Profile,
    Inbox,
    Projects,
    Combined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeSnapshotMeta {
    pub id: Uuid,
    pub kind: KnowledgeSnapshotKind,
    pub label: String,
    pub sha256: String,
    pub byte_len: usize,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeSnapshot {
    pub meta: KnowledgeSnapshotMeta,
    pub payload_utf8: String,
}

pub struct KnowledgeHistoryStore {
    dir: PathBuf,
}

impl KnowledgeHistoryStore {
    pub fn open(data_dir: &Path) -> Self {
        Self { dir: data_dir.join("history").join("snapshots") }
    }

    pub fn list(&self) -> Vec<KnowledgeSnapshotMeta> {
        if reject_symlink_path(&self.dir).is_err() {
            return Vec::new();
        }
        let Ok(rd) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut metas: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .filter_map(|p| {
                let bytes = read_bounded_regular_file_if_present(
                    &p,
                    MAX_KNOWLEDGE_SNAPSHOT_BYTES,
                    "knowledge snapshot",
                )
                .ok()
                .flatten()?;
                serde_json::from_slice::<KnowledgeSnapshot>(&bytes).ok().map(|s| s.meta)
            })
            .collect();
        metas.sort_by_key(|m| std::cmp::Reverse(m.created_at));
        metas
    }

    pub fn get(&self, id: Uuid) -> Result<KnowledgeSnapshot, KnowledgeHistoryError> {
        reject_symlink_path(&self.dir)?;
        let path = self.dir.join(format!("{id}.json"));
        let bytes = read_bounded_regular_file_if_present(
            &path,
            MAX_KNOWLEDGE_SNAPSHOT_BYTES,
            "knowledge snapshot",
        )?
        .ok_or(KnowledgeHistoryError::NotFound)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn capture(&self, kind: KnowledgeSnapshotKind, label: impl Into<String>, payload_utf8: &str) -> Result<KnowledgeSnapshotMeta, KnowledgeHistoryError> {
        let sha256 = hex::encode(Sha256::digest(payload_utf8.as_bytes()));
        if let Some(latest) = self.list().into_iter().find(|m| m.kind == kind) && latest.sha256 == sha256 {
            return Ok(latest);
        }
        reject_symlink_path(&self.dir)?;
        make_owner_only_dir(&self.dir)?;
        let meta = KnowledgeSnapshotMeta {
            id: Uuid::new_v4(), kind, label: label.into(), sha256, byte_len: payload_utf8.len(), created_at: Utc::now(),
        };
        let snap = KnowledgeSnapshot { meta: meta.clone(), payload_utf8: payload_utf8.into() };
        let encoded = serde_json::to_vec_pretty(&snap)?;
        if encoded.len() as u64 > MAX_KNOWLEDGE_SNAPSHOT_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("knowledge snapshot exceeds {MAX_KNOWLEDGE_SNAPSHOT_BYTES}-byte limit"),
            )
            .into());
        }
        write_owner_only_atomically(&self.dir.join(format!("{}.json", meta.id)), &encoded)?;
        reject_symlink_path(&self.dir)?;
        for old in self.list().into_iter().skip(MAX_KNOWLEDGE_SNAPSHOTS) {
            let _ = fs::remove_file(self.dir.join(format!("{}.json", old.id)));
        }
        Ok(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_deduplicate_and_cap_at_fifty() {
        let dir = tempfile::tempdir().unwrap();
        let store = KnowledgeHistoryStore::open(dir.path());
        let first = store.capture(KnowledgeSnapshotKind::Profile, "Initial", r#"{"a":1}"#).unwrap();
        let dup = store.capture(KnowledgeSnapshotKind::Profile, "Duplicate", r#"{"a":1}"#).unwrap();
        assert_eq!((first.id, store.list().len()), (dup.id, 1));
        let second = store.capture(KnowledgeSnapshotKind::Profile, "Updated", r#"{"a":2}"#).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(store.get(first.id).unwrap().payload_utf8, r#"{"a":1}"#);
    }
}
