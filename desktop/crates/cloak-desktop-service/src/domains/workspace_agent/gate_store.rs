//! Host-backed encrypted `GateStore` (`PRD §11.1`):
//! single-writer per session, monotonic `seq`, atomic `epoch` CAS, OS-key AEAD with session AAD,
//! strict RAM-only cap with zero disk spill for unsaved sessions, refcounted blobs, and tombstones.

use chrono::Utc;
use cloak_core::storage::{SecretBacking, SecretStore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const MAX_UNSAVED_SESSION_RAM_BYTES: usize = 16 * 1024 * 1024;

const LEGACY_AAD: &[u8] = b"cloak.gatestore.v1|legacy_meta";
const TOMBSTONES_AAD: &[u8] = b"cloak.gatestore.v1|tombstones";
const SESSION_SUFFIX: &str = ".gatestore.sealed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateRecordKind {
    Event,
    Record,
    Summary,
    Snapshot,
    Attachment,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateSessionRetention {
    SavedEncrypted,
    UnsavedRamOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateRecordEntry {
    pub record_id: String,
    pub session_id: String,
    pub seq: u64,
    pub epoch: u64,
    pub kind: GateRecordKind,
    pub payload_json: String,
    pub blob_refs: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SealedSessionPayload {
    session_id: String,
    epoch: u64,
    last_seq: u64,
    records: Vec<GateRecordEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateStoreStatus {
    pub session_id: String,
    pub retention: GateSessionRetention,
    pub backing_label: String,
    pub record_count: usize,
    pub last_seq: u64,
    pub epoch: u64,
    pub ram_bytes_used: usize,
    pub ram_cap_bytes: usize,
    pub disk_bytes_written: u64,
    pub tombstoned: bool,
    pub writer_locked: bool,
    pub near_ram_limit: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Error)]
pub enum GateStoreError {
    #[error("session '{0}' was deleted (tombstoned); late event rejected")]
    SessionTombstoned(String),
    #[error("writer lock conflict on session '{0}' (single writer per session enforced)")]
    WriterConflict(String),
    #[error("epoch CAS mismatch on session '{session_id}' (expected {expected}, live {live})")]
    EpochMismatch {
        session_id: String,
        expected: u64,
        live: u64,
    },
    #[error("unsaved session RAM limit ({limit} B) reached; export or enable saved history")]
    UnsavedRamLimitExceeded { limit: usize },
    #[error("encryption / persistence error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportedSessionOutcome {
    Inserted,
    AlreadyPresent,
    SkippedTombstoned,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct LegacyGateMetaPayload {
    chat_saving_enabled: Option<bool>,
    #[serde(default)]
    chat_saving_imported: bool,
    #[serde(default)]
    chat_restore_prompt_dismissed: bool,
}

#[derive(Debug, Clone)]
struct GateSessionBucket {
    retention: GateSessionRetention,
    writer_token: String,
    epoch: u64,
    last_seq: u64,
    records: Vec<GateRecordEntry>,
    ram_bytes: usize,
    disk_bytes: u64,
    backing: Option<SecretBacking>,
    last_error: Option<String>,
}

// Read the sealed header only when loading or writing history. UI snapshots must never
// probe the system keyring, which can launch a process and block the service lock.
fn sealed_file_stats(path: &Path) -> (u64, Option<SecretBacking>) {
    use std::io::Read as _;

    let Ok(mut file) = fs::File::open(path) else {
        return (0, None);
    };
    let bytes = file.metadata().map_or(0, |m| m.len());
    let mut header = [0; 8];
    let backing = file
        .read_exact(&mut header)
        .ok()
        .and_then(|()| SecretStore::envelope_backing(&header));
    (bytes, backing)
}

fn record_bytes(payload: &str) -> usize {
    payload.len().saturating_add(128)
}

impl GateSessionBucket {
    fn append(
        &mut self,
        session_id: &str,
        kind: GateRecordKind,
        payload_json: String,
        blob_refs: Vec<String>,
        created_at: String,
    ) -> (u64, u64) {
        self.last_seq = self.last_seq.saturating_add(1);
        self.epoch = self.epoch.saturating_add(1);
        self.ram_bytes = self.ram_bytes.saturating_add(record_bytes(&payload_json));
        self.records.push(GateRecordEntry {
            record_id: format!("rec-{session_id}-{}", self.last_seq),
            session_id: session_id.to_owned(),
            seq: self.last_seq,
            epoch: self.epoch,
            kind,
            payload_json,
            blob_refs,
            created_at,
        });
        (self.last_seq, self.epoch)
    }
}

pub struct HostGateStore {
    workspace_root: PathBuf,
    root_dir: PathBuf,
    secret_store: SecretStore,
    sessions: BTreeMap<String, GateSessionBucket>,
    tombstoned_sessions: BTreeSet<String>,
    tombstones_loaded_ok: bool,
    legacy_meta_loaded_ok: bool,
    session_scan_failed: bool,
    unreadable_session_ids: BTreeSet<String>,
    draft_errors: BTreeMap<String, String>,
    shared_blobs: BTreeMap<String, (Vec<u8>, usize)>,
    load_errors: Vec<String>,
    legacy_chat_saving: Option<bool>,
    legacy_chat_saving_imported: bool,
    legacy_chat_restore_dismissed: bool,
}

impl HostGateStore {
    pub fn new(workspace_root: &Path) -> Self {
        let mut store = Self::empty(workspace_root);
        store.reload_sealed_sessions();
        store
    }

    fn empty(workspace_root: &Path) -> Self {
        Self {
            workspace_root: workspace_root.to_path_buf(),
            root_dir: workspace_root.join("gate_store"),
            secret_store: SecretStore::new(workspace_root),
            sessions: BTreeMap::new(),
            tombstoned_sessions: BTreeSet::new(),
            tombstones_loaded_ok: true,
            legacy_meta_loaded_ok: true,
            session_scan_failed: false,
            unreadable_session_ids: BTreeSet::new(),
            draft_errors: BTreeMap::new(),
            shared_blobs: BTreeMap::new(),
            load_errors: Vec::new(),
            legacy_chat_saving: None,
            legacy_chat_saving_imported: false,
            legacy_chat_restore_dismissed: false,
        }
    }

    // The caller owns this session's write slot. Draft-only writes never copy the transcript.
    pub(super) fn writer(&self, id: &str, transcript: bool) -> Self {
        let mut io = Self::empty(&self.workspace_root);
        io.tombstones_loaded_ok = self.tombstones_loaded_ok;
        io.session_scan_failed = self.session_scan_failed;
        let safe = Self::sanitize_session_id(id);
        if self.unreadable_session_ids.contains(&safe) {
            io.unreadable_session_ids.insert(safe);
        }
        if self.is_tombstoned(id) {
            io.tombstoned_sessions.insert(id.to_owned());
        }
        if transcript && let Some(bucket) = self.sessions.get(id) {
            io.sessions.insert(id.to_owned(), bucket.clone());
        }
        io
    }

    pub(super) fn session_error(&self, id: &str) -> Option<String> {
        self.sessions.get(id)?.last_error.clone()
    }

    pub(super) fn commit_writer(&mut self, io: Self) {
        self.sessions.extend(io.sessions);
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn legacy_chat_saving(&self) -> Option<bool> {
        self.legacy_chat_saving
    }

    pub fn legacy_chat_saving_imported(&self) -> bool {
        self.legacy_chat_saving_imported
    }

    pub fn legacy_chat_restore_dismissed(&self) -> bool {
        self.legacy_chat_restore_dismissed
    }

    /// Persists the user's explicit dismissal/opt-out of the Chat first-launch restore banner
    /// without altering `chat_saving` or touching legacy source files.
    pub fn set_legacy_chat_restore_dismissed(
        &mut self,
        dismissed: bool,
    ) -> Result<(), GateStoreError> {
        if !self.legacy_meta_loaded_ok {
            return Err(GateStoreError::Storage(
                "Could not read previous import preferences. The saved preference was left untouched.".into(),
            ));
        }
        let payload = LegacyGateMetaPayload {
            chat_saving_enabled: self.legacy_chat_saving,
            chat_saving_imported: self.legacy_chat_saving_imported,
            chat_restore_prompt_dismissed: dismissed,
        };
        self.save_json(
            &self.root_dir.join("legacy-import-meta.sealed"),
            &payload,
            LEGACY_AAD,
        )
        .map_err(GateStoreError::Storage)?;
        self.legacy_chat_restore_dismissed = dismissed;
        Ok(())
    }

    /// Persists the legacy `chat_saving` preference ONLY on first-time import.
    /// Returns `Ok(true)` if applied on first import, `Ok(false)` if already imported so
    /// repeat/resume imports never overwrite the user's live GPUI preference.
    pub fn import_legacy_chat_saving_once(
        &mut self,
        enabled: bool,
    ) -> Result<bool, GateStoreError> {
        if !self.legacy_meta_loaded_ok {
            return Err(GateStoreError::Storage(
                "Could not read previous import preferences. The saved preference was left untouched.".into(),
            ));
        }
        if self.legacy_chat_saving_imported || self.legacy_chat_saving.is_some() {
            return Ok(false);
        }
        let payload = LegacyGateMetaPayload {
            chat_saving_enabled: Some(enabled),
            chat_saving_imported: true,
            chat_restore_prompt_dismissed: self.legacy_chat_restore_dismissed,
        };
        self.save_json(
            &self.root_dir.join("legacy-import-meta.sealed"),
            &payload,
            LEGACY_AAD,
        )
        .map_err(GateStoreError::Storage)?;
        self.legacy_chat_saving = Some(enabled);
        self.legacy_chat_saving_imported = true;
        Ok(true)
    }

    pub fn session_records(&self, session_id: &str) -> Option<&[GateRecordEntry]> {
        self.sessions.get(session_id).map(|b| b.records.as_slice())
    }

    /// Inserts an imported legacy session strictly once.
    /// If `session_id` already has persisted/live records in `HostGateStore`, treats the existing
    /// session as authoritative (`AlreadyPresent`) and NEVER replaces `bucket.records` wholesale
    /// or wipes native GPUI events appended after initial import.
    pub fn upsert_imported_session(
        &mut self,
        session_id: &str,
        snapshot_json: String,
        attachment_records_json: Vec<String>,
    ) -> Result<ImportedSessionOutcome, GateStoreError> {
        self.checked_session_id(session_id)?;
        if self.tombstoned_sessions.contains(session_id) {
            return Ok(ImportedSessionOutcome::SkippedTombstoned);
        }
        let previous = self.sessions.get(session_id);
        if previous.is_some_and(|bucket| !bucket.records.is_empty()) {
            return Ok(ImportedSessionOutcome::AlreadyPresent);
        }

        let prev_bucket = previous.cloned();
        self.ensure_session(session_id, GateSessionRetention::SavedEncrypted)?;
        let now = Utc::now().to_rfc3339();
        let bucket = self.bucket_mut(session_id)?;
        bucket.retention = GateSessionRetention::SavedEncrypted;
        let snapshot = (GateRecordKind::Snapshot, snapshot_json);
        let attachments = attachment_records_json
            .into_iter()
            .map(|json| (GateRecordKind::Attachment, json));
        for (kind, json) in std::iter::once(snapshot).chain(attachments) {
            bucket.append(session_id, kind, json, Vec::new(), now.clone());
        }
        if let Err(err) = self.flush_encrypted_session(session_id) {
            if let Some(prev) = prev_bucket {
                self.sessions.insert(session_id.to_owned(), prev);
            } else {
                self.sessions.remove(session_id);
            }
            return Err(err);
        }
        Ok(ImportedSessionOutcome::Inserted)
    }

    fn reload_sealed_sessions(&mut self) {
        // The loader distinguishes a missing file from inaccessible or corrupt data.
        match self.secret_store.load_sealed_json::<LegacyGateMetaPayload>(
            &self.root_dir.join("legacy-import-meta.sealed"),
            LEGACY_AAD,
        ) {
            Ok(Some(meta)) => {
                self.legacy_chat_saving = meta.chat_saving_enabled;
                self.legacy_chat_saving_imported =
                    meta.chat_saving_imported || meta.chat_saving_enabled.is_some();
                self.legacy_chat_restore_dismissed = meta.chat_restore_prompt_dismissed;
            }
            Ok(None) => {}
            Err(e) => {
                self.legacy_meta_loaded_ok = false;
                self.load_errors.push(format!(
                    "Could not read saved legacy import preferences: {e}"
                ));
            }
        }
        match self.secret_store.load_sealed_json::<BTreeSet<String>>(
            &self.root_dir.join("tombstones.sealed"),
            TOMBSTONES_AAD,
        ) {
            Ok(Some(ids)) => self.tombstoned_sessions = ids,
            Ok(None) => {}
            Err(e) => {
                self.tombstones_loaded_ok = false;
                self.load_errors
                    .push(format!("Could not read deleted-chat history: {e}"));
                // A deleted chat may still have files on disk pending cleanup.
                return;
            }
        }
        let entries = match fs::read_dir(&self.root_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                self.session_scan_failed = true;
                self.load_errors
                    .push(format!("Could not read encrypted chat store: {e}"));
                return;
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    self.session_scan_failed = true;
                    self.load_errors
                        .push(format!("Could not list encrypted chats: {err}"));
                    return;
                }
            };
            if entry
                .file_name()
                .as_encoded_bytes()
                .ends_with(SESSION_SUFFIX.as_bytes())
            {
                paths.push(entry.path());
            }
        }
        paths.sort();
        for path in paths {
            if let Some(safe_id) = sealed_file_id(&path, SESSION_SUFFIX)
                && let Err(err) = self.replay_session(&path, safe_id)
            {
                self.unreadable_session_ids.insert(safe_id.to_owned());
                self.load_errors.push(err);
            }
        }
    }

    fn read_session(
        &self,
        path: &Path,
        safe_id: &str,
    ) -> Result<Option<SealedSessionPayload>, String> {
        let aad = format!("cloak.gatestore.v1|{safe_id}");
        self.secret_store
            .load_sealed_json::<SealedSessionPayload>(path, aad.as_bytes())
            .map_err(|err| format!("Could not decrypt saved chat '{safe_id}': {err}"))
    }

    pub(crate) fn saved_history_is_current(&self, id: &str) -> Result<bool, String> {
        let path = self.sealed_path(id);
        let Some((_, seq, epoch, records)) = self.loaded_session(id) else {
            return path
                .try_exists()
                .map(|exists| !exists)
                .map_err(|e| e.to_string());
        };
        let saved = self.read_session(&path, &Self::sanitize_session_id(id))?;
        Ok(saved.is_some_and(|p| {
            p.session_id == id
                && p.last_seq == seq
                && p.epoch.max(1) == epoch
                && p.records == records
        }))
    }

    fn replay_session(&mut self, path: &Path, safe_id: &str) -> Result<(), String> {
        let Some(payload) = self.read_session(path, safe_id)? else {
            return Ok(());
        };
        let id = payload.session_id;
        if self.is_tombstoned(&id) {
            return Ok(());
        }
        if !Self::safe_id_matches(&id, safe_id) {
            return Err(format!(
                "Ignored sealed chat '{safe_id}': session ID mismatch."
            ));
        }
        let mut prev_seq = 0;
        let mut ram_bytes = 0;
        for record in &payload.records {
            if record.session_id != id || record.seq <= prev_seq || record.seq > payload.last_seq {
                return Err(format!(
                    "Ignored sealed chat '{safe_id}': corrupted sequence order."
                ));
            }
            prev_seq = record.seq;
            ram_bytes += record_bytes(&record.payload_json);
        }
        let (disk_bytes, backing) = sealed_file_stats(path);
        let bucket = GateSessionBucket {
            retention: GateSessionRetention::SavedEncrypted,
            writer_token: format!("writer-{id}"),
            epoch: payload.epoch.max(1),
            last_seq: payload.last_seq,
            records: payload.records,
            ram_bytes,
            disk_bytes,
            backing,
            last_error: None,
        };
        self.sessions.insert(id, bucket);
        Ok(())
    }

    fn saved_view<'a>(
        id: &'a str,
        b: &'a GateSessionBucket,
    ) -> Option<(&'a str, u64, u64, &'a [GateRecordEntry])> {
        (b.retention == GateSessionRetention::SavedEncrypted).then_some((
            id,
            b.last_seq,
            b.epoch,
            b.records.as_slice(),
        ))
    }

    pub fn loaded_sessions(&self) -> Vec<(&str, u64, u64, &[GateRecordEntry])> {
        self.sessions
            .iter()
            .filter_map(|(id, b)| Self::saved_view(id, b))
            .collect()
    }

    pub fn loaded_session(&self, session_id: &str) -> Option<(&str, u64, u64, &[GateRecordEntry])> {
        let (id, b) = self.sessions.get_key_value(session_id)?;
        Self::saved_view(id, b)
    }

    pub fn load_errors(&self) -> &[String] {
        &self.load_errors
    }

    pub(super) fn report_recovery_error(&mut self, message: String) {
        self.load_errors.insert(0, message);
    }

    pub(super) fn preserve_unreadable_draft(&mut self, safe_id: String, has_thread: bool) {
        let error = format!(
            "Could not read the draft for chat '{safe_id}'. The original file was left untouched."
        );
        // A draft without a readable chat has no row where we can flag it.
        if !has_thread {
            self.load_errors.push(error.clone());
        }
        self.draft_errors.insert(safe_id, error);
    }

    pub(super) fn draft_error(&self, id: &str) -> Option<&String> {
        if self.draft_errors.is_empty() {
            return None;
        }
        self.draft_errors.get(&Self::sanitize_session_id(id))
    }

    pub(super) fn clear_draft_error(&mut self, id: &str) {
        if let Some(error) = self.draft_errors.remove(&Self::sanitize_session_id(id)) {
            self.load_errors.retain(|e| e != &error);
        }
    }

    fn checked_session_id(&self, session_id: &str) -> Result<String, GateStoreError> {
        if !self.tombstones_loaded_ok {
            return Err(GateStoreError::Storage(
                "Could not read the list of deleted chats. Saved history is unavailable.".into(),
            ));
        }
        if self.session_scan_failed {
            return Err(GateStoreError::Storage(
                "Could not list saved chats. Saved history is unavailable.".into(),
            ));
        }
        let safe_id = Self::sanitize_session_id(session_id);
        if self.unreadable_session_ids.contains(&safe_id) {
            return Err(GateStoreError::Storage(format!(
                "Could not read saved chat '{safe_id}'. Its files were left untouched."
            )));
        }
        Ok(safe_id)
    }

    fn backing_label(retention: GateSessionRetention, backing: Option<SecretBacking>) -> String {
        match retention {
            GateSessionRetention::UnsavedRamOnly => "RAM only · 0 bytes on disk".into(),
            GateSessionRetention::SavedEncrypted => match backing {
                None => "Encrypted history".into(),
                Some(SecretBacking::MacosKeychain) => "Encrypted · macOS Keychain (AEAD)".into(),
                Some(SecretBacking::WindowsDpapi) => "Encrypted · Windows DPAPI (AEAD)".into(),
                Some(SecretBacking::SecretService) => "Encrypted · Secret Service (AEAD)".into(),
                Some(SecretBacking::PassphraseDerived) => {
                    "Encrypted · Passphrase key (AEAD)".into()
                }
                Some(SecretBacking::LocalKeyFile) => "Encrypted · Local sealed key (AEAD)".into(),
            },
        }
    }

    pub(crate) fn ensure_session(
        &mut self,
        session_id: &str,
        retention: GateSessionRetention,
    ) -> Result<(String, u64), GateStoreError> {
        if self.tombstoned_sessions.contains(session_id) {
            return Err(GateStoreError::SessionTombstoned(session_id.to_owned()));
        }
        let b = self
            .sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| GateSessionBucket {
                retention,
                writer_token: format!("writer-{session_id}"),
                epoch: 1,
                last_seq: 0,
                records: Vec::new(),
                ram_bytes: 0,
                disk_bytes: 0,
                backing: None,
                last_error: None,
            });
        Ok((b.writer_token.clone(), b.epoch))
    }

    fn bucket_mut(&mut self, id: &str) -> Result<&mut GateSessionBucket, GateStoreError> {
        self.sessions
            .get_mut(id)
            .ok_or_else(|| GateStoreError::WriterConflict(id.to_owned()))
    }

    pub(crate) fn set_session_retention(
        &mut self,
        session_id: &str,
        retention: GateSessionRetention,
    ) -> Result<(), GateStoreError> {
        self.checked_session_id(session_id)?;
        self.ensure_session(session_id, retention)?;
        if retention == GateSessionRetention::UnsavedRamOnly {
            self.remove_session_files(session_id, "Could not remove encrypted history file")?;
            let bucket = self.bucket_mut(session_id)?;
            bucket.retention = retention;
            bucket.disk_bytes = 0;
            bucket.backing = None;
            bucket.last_error = None;
            return Ok(());
        }
        let bucket = self.bucket_mut(session_id)?;
        let previous = std::mem::replace(&mut bucket.retention, retention);
        if !bucket.records.is_empty()
            && let Err(err) = self.flush_encrypted_session(session_id)
        {
            self.bucket_mut(session_id)?.retention = previous;
            return Err(err);
        }
        Ok(())
    }

    pub(crate) fn retain_shared_blob(&mut self, bytes: &[u8]) -> String {
        let digest = hex::encode(Sha256::digest(bytes));
        let entry = self
            .shared_blobs
            .entry(digest.clone())
            .or_insert_with(|| (bytes.to_vec(), 0));
        entry.1 = entry.1.saturating_add(1);
        digest
    }

    /// Side-effect-free read of a RAM-only shared attachment blob by SHA-256 digest.
    pub(crate) fn get_shared_blob(&self, digest: &str) -> Option<&[u8]> {
        self.shared_blobs
            .get(digest)
            .map(|(bytes, _)| bytes.as_slice())
    }

    pub(crate) fn append_host_event_with_blobs(
        &mut self,
        session_id: &str,
        saved: bool,
        kind: GateRecordKind,
        payload_json: String,
        blob_refs: Vec<String>,
    ) -> Result<(u64, u64), GateStoreError> {
        let retention = super::retention_for(saved);
        let (token, expected_epoch) = self.ensure_session(session_id, retention)?;
        let bucket = self.bucket_mut(session_id)?;
        if bucket.retention != retention || bucket.writer_token != token {
            return Err(GateStoreError::WriterConflict(session_id.to_owned()));
        }
        if bucket.epoch != expected_epoch {
            return Err(GateStoreError::EpochMismatch {
                session_id: session_id.to_owned(),
                expected: expected_epoch,
                live: bucket.epoch,
            });
        }
        let entry_bytes = record_bytes(&payload_json);
        if bucket.retention == GateSessionRetention::UnsavedRamOnly
            && bucket.ram_bytes.saturating_add(entry_bytes) > MAX_UNSAVED_SESSION_RAM_BYTES
        {
            return Err(GateStoreError::UnsavedRamLimitExceeded {
                limit: MAX_UNSAVED_SESSION_RAM_BYTES,
            });
        }
        let previous = (bucket.last_seq, bucket.epoch, bucket.ram_bytes);
        let next = bucket.append(
            session_id,
            kind,
            payload_json,
            blob_refs,
            Utc::now().to_rfc3339(),
        );
        if bucket.retention == GateSessionRetention::SavedEncrypted
            && let Err(err) = self.flush_encrypted_session(session_id)
        {
            let bucket = self.bucket_mut(session_id)?;
            bucket.records.pop();
            (bucket.last_seq, bucket.epoch, bucket.ram_bytes) = previous;
            return Err(err);
        }
        Ok(next)
    }

    pub(crate) fn tombstone_delete_session(
        &mut self,
        session_id: &str,
    ) -> Result<(), GateStoreError> {
        self.checked_session_id(session_id)?;
        // Record deletion before removing either file. A failed cleanup can be retried
        // without letting a restart or legacy import restore the conversation.
        let mut next_tombstones = self.tombstoned_sessions.clone();
        next_tombstones.insert(session_id.to_owned());
        self.save_json(
            &self.root_dir.join("tombstones.sealed"),
            &next_tombstones,
            TOMBSTONES_AAD,
        )
        .map_err(|err| self.storage_error(session_id, err))?;
        self.tombstoned_sessions = next_tombstones;
        self.remove_session_files(session_id, "Could not delete encrypted chat file")?;
        self.clear_draft_error(session_id);
        if let Some(removed) = self.sessions.remove(session_id) {
            for blob_id in removed
                .records
                .into_iter()
                .flat_map(|record| record.blob_refs)
            {
                if let Some((_, count)) = self.shared_blobs.get_mut(&blob_id) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        self.shared_blobs.remove(&blob_id);
                    }
                }
            }
        }
        Ok(())
    }

    fn remove_session_files(&mut self, id: &str, message: &str) -> Result<(), GateStoreError> {
        remove_if_present(self.sealed_path(id), message)
            .map_err(|err| self.storage_error(id, err))?;
        self.remove_sealed_sidecar(id, "draft").inspect_err(|err| {
            if let Some(bucket) = self.sessions.get_mut(id) {
                bucket.last_error = Some(err.to_string());
            }
        })
    }

    fn storage_error(&mut self, id: &str, message: String) -> GateStoreError {
        if let Some(bucket) = self.sessions.get_mut(id) {
            bucket.last_error = Some(message.clone());
        }
        GateStoreError::Storage(message)
    }

    fn save_json<T: Serialize>(&self, path: &Path, value: &T, aad: &[u8]) -> Result<(), String> {
        fs::create_dir_all(&self.root_dir)
            .map_err(|err| format!("create gate_store dir: {err}"))?;
        self.secret_store
            .save_sealed_json(path, value, aad)
            .map_err(|err| err.to_string())
    }

    pub(crate) fn is_tombstoned(&self, session_id: &str) -> bool {
        self.tombstoned_sessions.contains(session_id)
    }

    pub(crate) fn tombstoned_sessions(&self) -> &BTreeSet<String> {
        &self.tombstoned_sessions
    }

    pub(crate) fn safe_id_matches(session_id: &str, safe_id: &str) -> bool {
        !safe_id.is_empty() && Self::sanitize_session_id(session_id) == safe_id
    }

    fn sidecar_parts(&self, safe_id: &str, suffix: &str) -> (PathBuf, String) {
        (
            self.root_dir.join(format!("{safe_id}.{suffix}.sealed")),
            format!("cloak.gatestore.v1|{safe_id}|{suffix}"),
        )
    }

    pub(crate) fn save_sealed_sidecar<T: Serialize>(
        &self,
        session_id: &str,
        suffix: &str,
        value: &T,
    ) -> Result<(), GateStoreError> {
        let safe_id = self.checked_session_id(session_id)?;
        if self.is_tombstoned(session_id) {
            return Err(GateStoreError::SessionTombstoned(session_id.to_owned()));
        }
        if safe_id.is_empty() {
            return Err(GateStoreError::Storage("Invalid empty session ID.".into()));
        }
        let (path, aad) = self.sidecar_parts(&safe_id, suffix);
        self.save_json(&path, value, aad.as_bytes())
            .map_err(GateStoreError::Storage)
    }

    pub(crate) fn load_sealed_sidecar<T: serde::de::DeserializeOwned>(
        &self,
        session_id: &str,
        suffix: &str,
    ) -> Result<Option<T>, GateStoreError> {
        let safe_id = self.checked_session_id(session_id)?;
        if self.is_tombstoned(session_id) || safe_id.is_empty() {
            return Ok(None);
        }
        let (path, aad) = self.sidecar_parts(&safe_id, suffix);
        self.secret_store
            .load_sealed_json(&path, aad.as_bytes())
            .map_err(|e| GateStoreError::Storage(e.to_string()))
    }

    pub(crate) fn remove_sealed_sidecar(
        &self,
        session_id: &str,
        suffix: &str,
    ) -> Result<(), GateStoreError> {
        let safe_id = self.checked_session_id(session_id)?;
        if safe_id.is_empty() {
            return Ok(());
        }
        let (path, _) = self.sidecar_parts(&safe_id, suffix);
        remove_if_present(path, "Could not remove encrypted sidecar file")
            .map_err(GateStoreError::Storage)
    }

    pub(crate) fn list_sidecar_safe_ids(&self, suffix: &str) -> Vec<String> {
        let tail = format!(".{suffix}.sealed");
        let Ok(entries) = fs::read_dir(&self.root_dir) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|entry| sealed_file_id(&entry.path(), &tail).map(str::to_owned))
            .collect();
        ids.sort();
        ids
    }

    pub(crate) fn status_for(&self, session_id: &str, default_saved: bool) -> GateStoreStatus {
        let bucket = self.sessions.get(session_id);
        let retention = bucket.map_or_else(
            || super::retention_for(default_saved),
            |bucket| bucket.retention,
        );
        let ram_bytes_used = bucket.map_or(0, |bucket| bucket.ram_bytes);
        let last_error = bucket.and_then(|bucket| bucket.last_error.clone());
        GateStoreStatus {
            session_id: session_id.to_owned(),
            retention,
            backing_label: if last_error.is_some() {
                "Save error · kept in RAM only".into()
            } else {
                Self::backing_label(retention, bucket.and_then(|b| b.backing))
            },
            record_count: bucket.map_or(0, |bucket| bucket.records.len()),
            last_seq: bucket.map_or(0, |bucket| bucket.last_seq),
            epoch: bucket.map_or(0, |bucket| bucket.epoch),
            ram_bytes_used,
            ram_cap_bytes: MAX_UNSAVED_SESSION_RAM_BYTES,
            disk_bytes_written: bucket.map_or(0, |bucket| bucket.disk_bytes),
            tombstoned: self.is_tombstoned(session_id),
            writer_locked: bucket.is_some(),
            near_ram_limit: retention == GateSessionRetention::UnsavedRamOnly
                && ram_bytes_used >= MAX_UNSAVED_SESSION_RAM_BYTES * 8 / 10,
            last_error,
        }
    }

    fn sanitize_session_id(session_id: &str) -> String {
        session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect()
    }

    fn sealed_path(&self, session_id: &str) -> PathBuf {
        let safe_id = Self::sanitize_session_id(session_id);
        self.root_dir.join(format!("{safe_id}{SESSION_SUFFIX}"))
    }

    fn flush_encrypted_session(&mut self, session_id: &str) -> Result<(), GateStoreError> {
        let Some(bucket) = self.sessions.get(session_id) else {
            return Ok(());
        };
        if bucket.retention != GateSessionRetention::SavedEncrypted {
            return Ok(());
        }
        let safe_id = self.checked_session_id(session_id)?;
        if safe_id.is_empty() {
            return Err(GateStoreError::Storage("Invalid empty session ID.".into()));
        }
        let payload = SealedSessionPayload {
            session_id: session_id.to_owned(),
            epoch: bucket.epoch,
            last_seq: bucket.last_seq,
            records: bucket.records.clone(),
        };
        let path = self.sealed_path(session_id);
        let aad = format!("cloak.gatestore.v1|{safe_id}");
        self.save_json(&path, &payload, aad.as_bytes())
            .map_err(|err| self.storage_error(session_id, err))?;
        let bucket = self.bucket_mut(session_id)?;
        (bucket.disk_bytes, bucket.backing) = sealed_file_stats(&path);
        bucket.last_error = None;
        Ok(())
    }
}

fn sealed_file_id<'a>(path: &'a Path, suffix: &str) -> Option<&'a str> {
    path.file_name()?
        .to_str()?
        .strip_suffix(suffix)
        .filter(|id| !id.is_empty())
}

fn remove_if_present(path: PathBuf, message: &str) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("{message}: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_sealed_sidecar_checks_tombstone_before_empty_sanitized_id() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut store = HostGateStore::new(dir.path());
        // Non-tombstoned empty-sanitizing ID fails with Storage("Invalid empty session ID.").
        let err = store
            .save_sealed_sidecar("!!!", "draft", &"hello")
            .unwrap_err();
        assert!(
            matches!(err, GateStoreError::Storage(ref msg) if msg.contains("empty")),
            "expected empty ID storage error, got {err:?}"
        );
        // Once tombstoned, Tombstone error MUST take precedence over empty-sanitized check.
        store.tombstone_delete_session("!!!").unwrap();
        let tomb_err = store
            .save_sealed_sidecar("!!!", "draft", &"hello")
            .unwrap_err();
        assert!(
            matches!(tomb_err, GateStoreError::SessionTombstoned(ref id) if id == "!!!"),
            "expected SessionTombstoned, got {tomb_err:?}"
        );
        assert_eq!(
            store.load_sealed_sidecar::<String>("!!!", "draft").unwrap(),
            None
        );
    }
}
