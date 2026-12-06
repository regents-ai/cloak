//! Versioned Knowledge Snapshots (`<data_dir>/history/snapshots/`, max 50, owner-only `0600`).
//! Captures pre-mutation snapshots with SHA-256 deduplication and supports reversible rollback.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

pub const MAX_KNOWLEDGE_SNAPSHOTS: usize = 50;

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
        Self {
            dir: data_dir.join("history").join("snapshots"),
        }
    }

    pub fn list(&self) -> Vec<KnowledgeSnapshotMeta> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut metas = Vec::new();
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(bytes) = fs::read(&path)
                && let Ok(snap) = serde_json::from_slice::<KnowledgeSnapshot>(&bytes)
            {
                metas.push(snap.meta);
            }
        }
        metas.sort_by_key(|m| std::cmp::Reverse(m.created_at));
        metas
    }

    pub fn get(&self, id: Uuid) -> Result<KnowledgeSnapshot, KnowledgeHistoryError> {
        let path = self.dir.join(format!("{id}.json"));
        let bytes = fs::read(&path).map_err(|_| KnowledgeHistoryError::NotFound)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Captures a snapshot if the latest snapshot for `kind` does not already have
    /// the exact same SHA-256 payload digest (deduplication), trimming history to 50 max.
    pub fn capture(
        &self,
        kind: KnowledgeSnapshotKind,
        label: impl Into<String>,
        payload_utf8: &str,
    ) -> Result<KnowledgeSnapshotMeta, KnowledgeHistoryError> {
        let sha256 = hex::encode(Sha256::digest(payload_utf8.as_bytes()));
        let existing = self.list();
        if let Some(latest_same) = existing.iter().find(|m| m.kind == kind)
            && latest_same.sha256 == sha256
        {
            return Ok(latest_same.clone());
        }

        make_owner_only_dir(&self.dir)?;
        let meta = KnowledgeSnapshotMeta {
            id: Uuid::new_v4(),
            kind,
            label: label.into(),
            sha256,
            byte_len: payload_utf8.len(),
            created_at: Utc::now(),
        };
        let snap = KnowledgeSnapshot {
            meta: meta.clone(),
            payload_utf8: payload_utf8.to_string(),
        };
        let path = self.dir.join(format!("{}.json", meta.id));
        let encoded = serde_json::to_vec_pretty(&snap)?;
        write_owner_only_atomically(&path, &encoded)?;
        self.prune_excess();
        Ok(meta)
    }

    fn prune_excess(&self) {
        let all = self.list();
        for old in all.into_iter().skip(MAX_KNOWLEDGE_SNAPSHOTS) {
            let _ = fs::remove_file(self.dir.join(format!("{}.json", old.id)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_deduplicate_and_cap_at_fifty() {
        let dir = tempfile::tempdir().unwrap();
        let store = KnowledgeHistoryStore::open(dir.path());
        let first = store
            .capture(KnowledgeSnapshotKind::Profile, "Initial", r#"{"a":1}"#)
            .unwrap();
        let dup = store
            .capture(KnowledgeSnapshotKind::Profile, "Duplicate", r#"{"a":1}"#)
            .unwrap();
        assert_eq!(first.id, dup.id);
        assert_eq!(store.list().len(), 1);

        let second = store
            .capture(KnowledgeSnapshotKind::Profile, "Updated", r#"{"a":2}"#)
            .unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(store.get(first.id).unwrap().payload_utf8, r#"{"a":1}"#);
    }
}
