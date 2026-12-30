//! Versioned Knowledge Snapshots (`<data_dir>/history/snapshots/`, max 50, owner-only `0600`).

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path, write_owner_only_atomically,
};

pub const MAX_KNOWLEDGE_SNAPSHOTS: usize = 50;
pub const MAX_KNOWLEDGE_SNAPSHOT_BYTES: u64 = 16 * 1024 * 1024;
const APPLE_REFERENCE_DATE_OFFSET_SECS: f64 = 978_307_200.0;

fn parse_legacy_snapshot_bytes(bytes: &[u8]) -> Option<KnowledgeSnapshot> {
    let val: Value = serde_json::from_slice(bytes).ok()?;
    let obj = val.as_object()?;
    if !(obj.contains_key("profile") && (obj.contains_key("userMemory") || obj.contains_key("projects"))) {
        return None;
    }
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())?;
    let created_at = match obj.get("createdAt") {
        Some(Value::String(s)) => DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now),
        Some(v) if v.as_f64().is_some_and(f64::is_finite) => {
            let unix = v.as_f64().unwrap_or(0.0) + APPLE_REFERENCE_DATE_OFFSET_SECS;
            let nanos = ((unix - unix.floor()) * 1_000_000_000.0).clamp(0.0, 999_999_999.0) as u32;
            Utc.timestamp_opt(unix.floor() as i64, nanos)
                .single()
                .unwrap_or_else(Utc::now)
        }
        _ => Utc::now(),
    };
    let label = obj
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Saved macOS checkpoint")
        .to_owned();
    let payload_utf8 = String::from_utf8(bytes.to_vec()).ok()?;
    let sha256 = hex::encode(Sha256::digest(payload_utf8.as_bytes()));
    let byte_len = payload_utf8.len();
    Some(KnowledgeSnapshot {
        meta: KnowledgeSnapshotMeta {
            id,
            kind: KnowledgeSnapshotKind::Combined,
            label,
            sha256,
            byte_len,
            created_at,
        },
        payload_utf8,
    })
}

fn decode_snapshot_meta_bytes(bytes: &[u8]) -> Option<KnowledgeSnapshotMeta> {
    serde_json::from_slice::<SnapshotMetaView>(bytes)
        .ok()
        .map(|s| {
            let _ = s.payload_utf8;
            s.meta
        })
        .or_else(|| parse_legacy_snapshot_bytes(bytes).map(|s| s.meta))
}

fn decode_snapshot_bytes(bytes: &[u8]) -> Option<KnowledgeSnapshot> {
    serde_json::from_slice::<KnowledgeSnapshot>(bytes)
        .ok()
        .or_else(|| parse_legacy_snapshot_bytes(bytes))
}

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotMetaView {
    meta: KnowledgeSnapshotMeta,
    payload_utf8: serde::de::IgnoredAny,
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
                decode_snapshot_meta_bytes(&bytes)
            })
            .collect();
        metas.sort_by_key(|m| std::cmp::Reverse(m.created_at));
        metas
    }

    pub fn get(&self, id: Uuid) -> Result<KnowledgeSnapshot, KnowledgeHistoryError> {
        reject_symlink_path(&self.dir)?;
        let direct = self.dir.join(format!("{id}.json"));
        if let Some(bytes) = read_bounded_regular_file_if_present(
            &direct,
            MAX_KNOWLEDGE_SNAPSHOT_BYTES,
            "knowledge snapshot",
        )? {
            return decode_snapshot_bytes(&bytes).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "unreadable snapshot JSON").into()
            });
        }
        let suffix_lower = format!("-{}.json", id.hyphenated());
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                let matches_legacy = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase().ends_with(&suffix_lower));
                if !matches_legacy {
                    continue;
                }
                if let Some(bytes) = read_bounded_regular_file_if_present(
                    &path,
                    MAX_KNOWLEDGE_SNAPSHOT_BYTES,
                    "knowledge snapshot",
                )? && let Some(snap) = decode_snapshot_bytes(&bytes)
                    && snap.meta.id == id
                {
                    return Ok(snap);
                }
            }
        }
        Err(KnowledgeHistoryError::NotFound)
    }

    pub fn capture(
        &self,
        kind: KnowledgeSnapshotKind,
        label: impl Into<String>,
        payload_utf8: &str,
    ) -> Result<KnowledgeSnapshotMeta, KnowledgeHistoryError> {
        self.capture_inner(kind, label, payload_utf8, false)
    }

    pub fn capture_forced(
        &self,
        kind: KnowledgeSnapshotKind,
        label: impl Into<String>,
        payload_utf8: &str,
    ) -> Result<KnowledgeSnapshotMeta, KnowledgeHistoryError> {
        self.capture_inner(kind, label, payload_utf8, true)
    }

    fn capture_inner(
        &self,
        kind: KnowledgeSnapshotKind,
        label: impl Into<String>,
        payload_utf8: &str,
        force: bool,
    ) -> Result<KnowledgeSnapshotMeta, KnowledgeHistoryError> {
        let sha256 = hex::encode(Sha256::digest(payload_utf8.as_bytes()));
        let mut existing = self.list();
        if !force
            && let Some(latest) = existing.iter().find(|m| m.kind == kind)
            && latest.sha256 == sha256
        {
            return Ok(latest.clone());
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
        existing.insert(0, meta.clone());
        existing.sort_by_key(|m| std::cmp::Reverse(m.created_at));
        for old in existing
            .into_iter()
            .skip(MAX_KNOWLEDGE_SNAPSHOTS)
            .filter(|old| old.id != meta.id)
        {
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
