//! PRD §11.2 lossless legacy encrypted chat history continuity importer for:
//! - macOS 0.11.5 `.conversation` ChaCha20-Poly1305 stores (`sh.regents.cloak.conversations`)
//! - Windows / Linux 0.11.5 `chat-history.sqlite3` stores (`cloak_core::SecretStore`)
//!
//! Reads legacy stores without checkpointing SQLite or generating replacement keys, derives
//! deterministic stable thread IDs from `(original_profile, legacy_conversation_id)`, and
//! preserves message order, timestamps, roles, `continued_from`, attachments, drafts, and opt-in
//! `chat_saving` preference.

pub use chacha20poly1305::ChaCha20Poly1305;

use chacha20poly1305::Nonce;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chrono::{DateTime, TimeZone, Utc};
use cloak_core::storage::{
    SecretStore, create_new_owner_only_file, default_data_dir, make_owner_only_dir,
    open_regular_file_no_follow, read_bounded_regular_file_if_present, reject_symlink_path,
    with_file_lock, write_owner_only_atomically,
};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

use crate::domains::workspace_agent::gate_store::{
    GateRecordKind, HostGateStore, ImportedSessionOutcome,
};
use crate::domains::workspace_agent::saved_chat::{DRAFT_SIDECAR_SUFFIX, DraftSidecar};
use crate::domains::workspace_agent::{
    ChatMode, RouteLock, TurnReceipt, UsageKind, WorkspaceMessage, reconstruct_thread_from_records,
};
use crate::service::{DesktopService, broadcast_workspace_update};

pub const MACOS_CONVERSATION_KEYCHAIN_SERVICE: &str = "sh.regents.cloak.conversations";
pub const MACOS_CONVERSATION_KEYCHAIN_ACCOUNT: &str = "conversations";
const LEGACY_WIN_LINUX_LINK_KEY: &str = "continued-from";
const APPLE_REFERENCE_EPOCH_UNIX_SECS: f64 = 978_307_200.0;
const SKIP_GUIDANCE: &str = "Select the original files without symbolic links. Check permissions \
    and available disk space before retrying.";
const SQLITE_KEY_GUIDANCE: &str = "Unlock your OS secret store (DPAPI / Secret Service / original \
    .cloak-secret-key) and retry. Existing SQLite records were kept untouched without generating a \
    replacement key.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyStoreKind {
    MacOsConversations,
    WindowsLinuxSqlite,
}

impl LegacyStoreKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::MacOsConversations => "macOS (.conversation)",
            Self::WindowsLinuxSqlite => "Windows / Linux (chat-history.sqlite3)",
        }
    }
}

/// Read-only key resolution mode for macOS `.conversation` ChaCha20-Poly1305 stores.
/// NEVER creates, rotates, or overwrites a Keychain item.
#[derive(Clone)]
pub enum MacOsLegacyKeySource {
    SystemKeychain { dev_namespace: bool },
    ExplicitKey([u8; 32]),
    Unavailable(String),
}

impl std::fmt::Debug for MacOsLegacyKeySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SystemKeychain { dev_namespace } => f
                .debug_struct("SystemKeychain")
                .field("dev_namespace", dev_namespace)
                .finish(),
            Self::ExplicitKey(_) => f.write_str("ExplicitKey([REDACTED])"),
            Self::Unavailable(msg) => f.debug_tuple("Unavailable").field(msg).finish(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum LegacyChatSource {
    MacOs {
        source_dir: PathBuf,
        original_profile: String,
        key_source: MacOsLegacyKeySource,
    },
    WindowsLinux {
        source_dir: PathBuf,
        original_profile: String,
        passphrase: Option<String>,
    },
}

fn is_sqlite_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("sqlite3"))
}

fn upper_uuid(id: Uuid) -> String {
    id.hyphenated().to_string().to_ascii_uppercase()
}

impl LegacyChatSource {
    pub fn store_kind(&self) -> LegacyStoreKind {
        match self {
            Self::MacOs { .. } => LegacyStoreKind::MacOsConversations,
            Self::WindowsLinux { .. } => LegacyStoreKind::WindowsLinuxSqlite,
        }
    }

    pub fn original_profile(&self) -> &str {
        match self {
            Self::MacOs {
                original_profile, ..
            }
            | Self::WindowsLinux {
                original_profile, ..
            } => original_profile,
        }
    }

    pub fn source_dir(&self) -> &Path {
        match self {
            Self::MacOs { source_dir, .. } | Self::WindowsLinux { source_dir, .. } => source_dir,
        }
    }

    /// Detects the legacy store source for the current OS (or an explicit directory override).
    pub fn detect_for_dir(
        dir_override: Option<PathBuf>,
        kind_override: Option<LegacyStoreKind>,
        dev_namespace: bool,
    ) -> Self {
        let source_dir = dir_override.unwrap_or_else(default_data_dir);
        let kind = kind_override.unwrap_or_else(|| {
            let direct = reject_symlink_path(&source_dir).is_ok();
            if is_sqlite_path(&source_dir)
                || (direct && fs::symlink_metadata(source_dir.join("chat-history.sqlite3")).is_ok())
            {
                LegacyStoreKind::WindowsLinuxSqlite
            } else if cfg!(target_os = "macos")
                || (direct && resolve_macos_conversations_dir(&source_dir).is_some())
            {
                LegacyStoreKind::MacOsConversations
            } else {
                LegacyStoreKind::WindowsLinuxSqlite
            }
        });
        let base = match kind {
            LegacyStoreKind::MacOsConversations => "macos-0115",
            LegacyStoreKind::WindowsLinuxSqlite if cfg!(target_os = "windows") => "windows-0115",
            LegacyStoreKind::WindowsLinuxSqlite => "linux-0115",
        };
        let original_profile = if dev_namespace {
            format!("{base}-dev")
        } else {
            base.to_owned()
        };
        match kind {
            LegacyStoreKind::MacOsConversations => Self::MacOs {
                source_dir,
                original_profile,
                key_source: MacOsLegacyKeySource::SystemKeychain { dev_namespace },
            },
            LegacyStoreKind::WindowsLinuxSqlite => Self::WindowsLinux {
                source_dir,
                original_profile,
                passphrase: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyAttachmentMeta {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyContinuedFrom {
    pub legacy_id: String,
    pub deterministic_thread_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadableLegacyEntry {
    pub store_kind: LegacyStoreKind,
    pub source_path: PathBuf,
    pub legacy_id: String,
    pub byte_len: u64,
    pub reason: String,
    pub recovery_guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyChatImportReport {
    pub store_kind: LegacyStoreKind,
    pub original_profile: String,
    pub source_path: PathBuf,
    pub bytes_preserved: u64,
    pub records_imported: usize,
    pub transcripts_visible_after_relaunch: usize,
    pub conversations_imported: usize,
    pub conversations_already_present: usize,
    #[serde(default)]
    pub conversations_drifted: usize,
    #[serde(default)]
    pub conversations_skipped_tombstoned: usize,
    pub messages_imported: usize,
    pub drafts_preserved: usize,
    pub attachments_preserved: usize,
    pub continued_links_preserved: usize,
    pub chat_saving_preference: Option<bool>,
    pub unreadable_entries: Vec<UnreadableLegacyEntry>,
    pub imported_thread_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drifted_thread_ids: Vec<String>,
}

/// Lossless `GateRecordKind::Snapshot` payload wire-compatible with `PersistedThreadSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedThreadSnapshot {
    pub id: String,
    pub title: String,
    pub mode: ChatMode,
    pub pinned: bool,
    pub parent_thread_id: Option<String>,
    pub selected_route_id: String,
    #[serde(default)]
    pub selected_model_id: Option<String>,
    pub selected_model: String,
    pub locked_route: Option<RouteLock>,
    pub exclude_personal_context: bool,
    pub return_destination: Option<String>,
    #[serde(default)]
    pub work_task_id: Option<String>,
    #[serde(default)]
    pub work_source_context: Option<String>,
    pub updated_at: String,
    pub messages: Vec<WorkspaceMessage>,
    pub compacted_summary: Option<String>,
    pub turn_receipts: Vec<TurnReceipt>,
    pub estimated_cost_micros: u64,
    #[serde(default)]
    pub draft: Option<String>,
    #[serde(default)]
    pub continued_from: Option<LegacyContinuedFrom>,
    #[serde(default)]
    pub attachments: Vec<LegacyAttachmentMeta>,
    #[serde(default)]
    pub legacy_profile: Option<String>,
    #[serde(default)]
    pub legacy_conversation_id: Option<String>,
    #[serde(default)]
    pub legacy_created_at: Option<String>,
}

#[derive(Debug, Error)]
pub enum LegacyImportError {
    #[error("Legacy import source error: {0}")]
    Source(String),
    #[error("GateStore persistence error: {0}")]
    GateStore(String),
}

pub fn deterministic_legacy_thread_id(
    original_profile: &str,
    legacy_conversation_id: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"cloak.legacy.thread.v1|");
    hasher.update(original_profile.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"|");
    hasher.update(
        legacy_conversation_id
            .trim()
            .to_ascii_lowercase()
            .as_bytes(),
    );
    format!("legacy-{}", &hex::encode(hasher.finalize())[..24])
}

pub fn read_imported_thread_snapshot(
    store: &HostGateStore,
    session_id: &str,
) -> Option<ImportedThreadSnapshot> {
    let snap = store
        .session_records(session_id)?
        .iter()
        .rev()
        .find(|r| r.kind == GateRecordKind::Snapshot)?;
    serde_json::from_str(&snap.payload_json).ok()
}

struct PreparedImportBatch {
    store_kind: LegacyStoreKind,
    original_profile: String,
    source_path: PathBuf,
    bytes_preserved: u64,
    chat_saving_preference: Option<bool>,
    snapshots: Vec<ImportedThreadSnapshot>,
    unreadable_entries: Vec<UnreadableLegacyEntry>,
}

impl PreparedImportBatch {
    fn empty(store_kind: LegacyStoreKind, profile: &str, source_path: &Path) -> Self {
        Self {
            store_kind,
            original_profile: profile.to_owned(),
            source_path: source_path.to_path_buf(),
            bytes_preserved: 0,
            chat_saving_preference: None,
            snapshots: Vec::new(),
            unreadable_entries: Vec::new(),
        }
    }

    fn push_unreadable(
        &mut self,
        source_path: PathBuf,
        legacy_id: impl Into<String>,
        byte_len: u64,
        reason: impl Into<String>,
        recovery_guidance: impl Into<String>,
    ) {
        self.unreadable_entries.push(UnreadableLegacyEntry {
            store_kind: self.store_kind,
            source_path,
            legacy_id: legacy_id.into(),
            byte_len,
            reason: reason.into(),
            recovery_guidance: recovery_guidance.into(),
        });
    }

    fn skip_file(&mut self, path: &Path, reason: impl std::fmt::Display) {
        self.push_unreadable(
            path.to_path_buf(),
            file_stem_lossy(path),
            0,
            format!("Cloak skipped this item ({reason})."),
            SKIP_GUIDANCE,
        );
    }
}

fn reconstruct_session(
    store: &HostGateStore,
    session_id: &str,
) -> Option<crate::domains::workspace_agent::ConversationThread> {
    store
        .loaded_session(session_id)
        .and_then(|(s, seq, ep, recs)| reconstruct_thread_from_records(s, seq, ep, recs))
}

impl DesktopService {
    /// Imports legacy encrypted chat history into `HostGateStore` and live workspace threads
    /// without holding the service mutex during legacy disk/Keychain I/O.
    pub fn import_legacy_chat_history(
        &self,
        source: &LegacyChatSource,
        generation: u64,
    ) -> Result<LegacyChatImportReport, LegacyImportError> {
        let batch = read_legacy_batch_readonly(source)?;
        let (workspace_root, committed) = {
            let mut g = self.lock_chat_history();
            if g.meta.locked || g.meta.service_generation != generation {
                return Err(LegacyImportError::GateStore(
                    "Session changed. Reopen chat import.".into(),
                ));
            }
            let ws_root = g.workspace_agent.workspace_root.clone();
            let store = &mut g.workspace_agent.gate_store;
            let candidate_ids: Vec<_> = batch
                .snapshots
                .iter()
                .filter(|s| store.session_records(&s.id).is_none_or(|r| r.is_empty()))
                .map(|s| s.id.clone())
                .collect();
            let committed = commit_batch_to_gate_store(batch, store);

            let mut existing: HashSet<String> = g
                .workspace_agent
                .threads
                .iter()
                .map(|t| t.id.clone())
                .collect();
            let mut max_msg_id = g.workspace_agent.next_msg_id;
            let mut added = false;
            for sid in candidate_ids {
                if g.workspace_agent.deleted_thread_ids.contains(&sid)
                    || !existing.insert(sid.clone())
                {
                    continue;
                }
                let Some(thread) = reconstruct_session(&g.workspace_agent.gate_store, &sid) else {
                    existing.remove(&sid);
                    continue;
                };
                for m in thread.messages.iter() {
                    max_msg_id = max_msg_id.max(m.id.saturating_add(1));
                }
                g.workspace_agent.threads.push(Arc::new(thread));
                added = true;
            }
            g.workspace_agent.next_msg_id = max_msg_id;
            if added {
                g.workspace_agent.search_revision =
                    g.workspace_agent.search_revision.wrapping_add(1);
                broadcast_workspace_update(&mut g, None);
            }
            (ws_root, committed?)
        };

        let (mut report, _, inserted_snapshots, saving_to_seed) = committed;
        let expected = report.imported_thread_ids.len();
        let visible = verify_relaunch_visibility(
            &workspace_root,
            &report.imported_thread_ids,
            &inserted_snapshots,
        );
        if visible < expected {
            return Err(LegacyImportError::GateStore(format!(
                "Only {visible} of {expected} chats could be verified after reopening. Keep the original history and retry."
            )));
        }
        report.transcripts_visible_after_relaunch = visible;
        if let Some(saving) = saving_to_seed
            && seed_save_chat_history_if_absent(&workspace_root, saving).map_err(|err| {
                LegacyImportError::GateStore(format!(
                    "Chat import verified, but the new-chat preference could not be saved ({err}). Set it in Settings."
                ))
            })?
        {
            self.workspace_set_default_save_history(saving);
        }
        Ok(report)
    }
}

fn seed_save_chat_history_if_absent(workspace_root: &Path, saving: bool) -> io::Result<bool> {
    let path = workspace_root.join("settings-prefs.json");
    reject_symlink_path(&path)?;
    with_file_lock(&path, || {
        let mut prefs: serde_json::Map<String, Value> =
            match open_regular_file_no_follow(&path, "settings")? {
                Some((file, _)) => serde_json::from_reader(file)?,
                None => serde_json::Map::new(),
            };
        let is_recorded = |key: &str| prefs.get(key).is_some_and(|v| !v.is_null());
        if is_recorded("saveChatHistory") || is_recorded("save_chat_history") {
            return Ok(false);
        }
        prefs.remove("save_chat_history");
        prefs.insert("saveChatHistory".into(), Value::Bool(saving));
        write_owner_only_atomically(&path, &serde_json::to_vec_pretty(&prefs)?)?;
        Ok(true)
    })
}

type CommitBatchResult = (
    LegacyChatImportReport,
    HashSet<String>,
    HashMap<String, ImportedThreadSnapshot>,
    Option<bool>,
);

fn commit_batch_to_gate_store(
    batch: PreparedImportBatch,
    store: &mut HostGateStore,
) -> Result<CommitBatchResult, LegacyImportError> {
    let mut report = LegacyChatImportReport {
        store_kind: batch.store_kind,
        original_profile: batch.original_profile,
        source_path: batch.source_path,
        bytes_preserved: batch.bytes_preserved,
        records_imported: 0,
        transcripts_visible_after_relaunch: 0,
        conversations_imported: 0,
        conversations_already_present: 0,
        conversations_drifted: 0,
        conversations_skipped_tombstoned: 0,
        messages_imported: 0,
        drafts_preserved: 0,
        attachments_preserved: 0,
        continued_links_preserved: 0,
        chat_saving_preference: batch.chat_saving_preference,
        unreadable_entries: batch.unreadable_entries,
        imported_thread_ids: Vec::with_capacity(batch.snapshots.len()),
        drifted_thread_ids: Vec::new(),
    };
    let (mut inserted_ids, mut inserted_snapshots, mut seen_ids) =
        (HashSet::new(), HashMap::new(), HashSet::new());

    for snap in batch.snapshots {
        if !seen_ids.insert(snap.id.clone()) {
            continue;
        }
        let snap_json = serde_json::to_string(&snap)
            .map_err(|e| LegacyImportError::GateStore(format!("serialize snapshot: {e}")))?;
        let att_records: Vec<String> = snap
            .attachments
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<_, _>>()
            .map_err(|e| LegacyImportError::GateStore(format!("serialize attachments: {e}")))?;
        let outcome = store
            .upsert_imported_session(&snap.id, snap_json, att_records)
            .map_err(|e| LegacyImportError::GateStore(e.to_string()))?;

        match outcome {
            ImportedSessionOutcome::Inserted => {
                let has_draft = snap.draft.as_deref().is_some_and(|d| !d.trim().is_empty());
                let (att_count, msg_count) = (snap.attachments.len(), snap.messages.len());
                report.conversations_imported += 1;
                report.messages_imported += msg_count;
                let logical = msg_count
                    .saturating_add(usize::from(has_draft))
                    .saturating_add(att_count)
                    .max(1);
                report.records_imported = report.records_imported.saturating_add(logical);
                report.drafts_preserved += usize::from(has_draft);
                report.attachments_preserved += att_count;
                report.continued_links_preserved += usize::from(snap.continued_from.is_some());
                inserted_ids.insert(snap.id.clone());
                report.imported_thread_ids.push(snap.id.clone());
                inserted_snapshots.insert(snap.id.clone(), snap);
            }
            ImportedSessionOutcome::AlreadyPresent => {
                report.conversations_already_present += 1;
                report.imported_thread_ids.push(snap.id.clone());
                let existing_snap = read_imported_thread_snapshot(store, &snap.id);
                let existing_thread = reconstruct_session(store, &snap.id);
                let sidecar = store
                    .load_sealed_sidecar::<DraftSidecar>(&snap.id, DRAFT_SIDECAR_SUFFIX)
                    .ok()
                    .flatten();
                let live_draft = sidecar
                    .as_ref()
                    .map(|m| m.draft.as_str())
                    .or_else(|| existing_thread.as_ref().map(|t| t.draft.as_str()))
                    .unwrap_or("");
                let has_post_import_events = store.session_records(&snap.id).is_some_and(|recs| {
                    recs.iter().any(|r| {
                        !matches!(
                            r.kind,
                            GateRecordKind::Snapshot | GateRecordKind::Attachment
                        )
                    })
                });
                if has_post_import_events
                    || live_draft != snap.draft.as_deref().unwrap_or("")
                    || existing_snap.as_ref() != Some(&snap)
                {
                    report.conversations_drifted += 1;
                    report.drifted_thread_ids.push(snap.id.clone());
                }
                report.drafts_preserved += usize::from(!live_draft.trim().is_empty());
                if let Some(prev) = existing_snap.as_ref() {
                    report.attachments_preserved += existing_thread
                        .as_ref()
                        .map_or(prev.attachments.len(), |t| t.attachments.len());
                    report.continued_links_preserved += usize::from(prev.continued_from.is_some());
                }
            }
            ImportedSessionOutcome::SkippedTombstoned => {
                report.conversations_skipped_tombstoned += 1;
            }
        }
    }

    let saving_to_seed = match report.chat_saving_preference {
        Some(saving) if report.unreadable_entries.is_empty() => {
            store
                .import_legacy_chat_saving_once(saving)
                .map_err(|e| LegacyImportError::GateStore(e.to_string()))?;
            store.legacy_chat_saving()
        }
        _ => None,
    };
    Ok((report, inserted_ids, inserted_snapshots, saving_to_seed))
}

fn verify_relaunch_visibility(
    workspace_root: &Path,
    expected_thread_ids: &[String],
    expected_inserted: &HashMap<String, ImportedThreadSnapshot>,
) -> usize {
    if expected_thread_ids.is_empty() {
        return 0;
    }
    let reopened = HostGateStore::new(workspace_root);
    expected_thread_ids
        .iter()
        .filter(|sid| verify_session_reconstructable(&reopened, sid, expected_inserted.get(*sid)))
        .count()
}

fn verify_session_reconstructable(
    store: &HostGateStore,
    session_id: &str,
    expected_inserted: Option<&ImportedThreadSnapshot>,
) -> bool {
    let Some((_, last_seq, epoch, records)) = store.loaded_session(session_id) else {
        return false;
    };
    if records.is_empty() {
        return false;
    }
    let mut prev_seq = 0u64;
    for rec in records {
        if rec.session_id != session_id || rec.seq <= prev_seq {
            return false;
        }
        prev_seq = rec.seq;
    }
    let Some(t) = reconstruct_thread_from_records(session_id, last_seq, epoch, records) else {
        return false;
    };
    if let Some(expected) = expected_inserted {
        let Some(persisted) = read_imported_thread_snapshot(store, session_id) else {
            return false;
        };
        if &persisted != expected
            || t.title != expected.title
            || t.messages.len() != expected.messages.len()
            || t.draft != expected.draft.as_deref().unwrap_or("")
            || t.attachments.len() != expected.attachments.len()
        {
            return false;
        }
    }
    !t.title.trim().is_empty()
        && (!t.messages.is_empty()
            || !t.draft.trim().is_empty()
            || t.parent_thread_id.is_some()
            || !t.attachments.is_empty()
            || t.compacted_summary
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()))
}

fn read_legacy_batch_readonly(
    source: &LegacyChatSource,
) -> Result<PreparedImportBatch, LegacyImportError> {
    if let Err(e) = reject_symlink_path(source.source_dir()) {
        let mut batch = PreparedImportBatch::empty(
            source.store_kind(),
            source.original_profile(),
            source.source_dir(),
        );
        batch.skip_file(source.source_dir(), e);
        return Ok(batch);
    }
    match source {
        LegacyChatSource::MacOs {
            source_dir,
            original_profile,
            key_source,
        } => read_macos_conversations_readonly(source_dir, original_profile, key_source),
        LegacyChatSource::WindowsLinux {
            source_dir,
            original_profile,
            passphrase,
        } => read_winlinux_sqlite_readonly(source_dir, original_profile, passphrase.as_deref()),
    }
}

// macOS `.conversation` ChaCha20-Poly1305 Reader

fn resolve_macos_conversations_dir(source_dir: &Path) -> Option<PathBuf> {
    let has_files = fs::read_dir(source_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.ends_with(".conversation"))
        });
    if has_files
        || (source_dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("conversations"))
            && source_dir.is_dir())
    {
        return Some(source_dir.to_path_buf());
    }
    ["conversations", "Conversations"]
        .into_iter()
        .map(|name| source_dir.join(name))
        .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() || m.is_symlink()))
}

enum ResolvedMacOsKey {
    Key([u8; 32]),
    MissingOrLocked(String, String),
}

fn key_err(reason: impl Into<String>, guidance: impl Into<String>) -> ResolvedMacOsKey {
    ResolvedMacOsKey::MissingOrLocked(reason.into(), guidance.into())
}

fn resolve_macos_key_readonly(source: &MacOsLegacyKeySource) -> ResolvedMacOsKey {
    match source {
        MacOsLegacyKeySource::ExplicitKey(k) => ResolvedMacOsKey::Key(*k),
        MacOsLegacyKeySource::Unavailable(reason) => key_err(
            reason.clone(),
            "Unlock or restore macOS Keychain item 'sh.regents.cloak.conversations' and retry. \
             No replacement key was generated.",
        ),
        MacOsLegacyKeySource::SystemKeychain { dev_namespace } => {
            read_macos_keychain_conversation_key_readonly(*dev_namespace)
        }
    }
}

fn read_macos_keychain_conversation_key_readonly(dev_namespace: bool) -> ResolvedMacOsKey {
    #[cfg(target_os = "macos")]
    {
        use cloak_platform::macos::{MACOS_KEYCHAIN_ACCESS_GROUP, MacOsKeychainVault};
        use cloak_platform::macos_keychain::{
            DataProtectionKeychainError as DpErr, read_generic_password_data_protection,
        };

        let vault = MacOsKeychainVault {
            is_dev: dev_namespace,
            read_only: true,
            ..MacOsKeychainVault::default()
        };
        let service = vault.service_name(MACOS_CONVERSATION_KEYCHAIN_SERVICE);
        let explicit_kc = std::env::var_os("CLOAK_MACOS_KEYCHAIN_PATH").filter(|v| !v.is_empty());
        let resolve = |key: Option<[u8; 32]>, source: &str| match key {
            Some(k) => ResolvedMacOsKey::Key(k),
            None => key_err(
                format!(
                    "{source} item '{service}' returned an unexpected key length (expected 32 bytes)."
                ),
                "Verify the original 'sh.regents.cloak.conversations' Keychain item from Cloak \
                 0.11.5; source files were left untouched.",
            ),
        };
        let cancelled = || {
            key_err(
                "macOS Keychain access was cancelled.",
                "Retry import and allow read-only Keychain access to decrypt legacy conversations.",
            )
        };
        const KEPT_TAIL: &str = "Existing .conversation files were kept untouched and no replacement key was generated.";

        let (mut dp_entitlement_unavailable, mut dp_keychain_unavailable) = (false, false);
        if !dev_namespace && explicit_kc.is_none() {
            match read_generic_password_data_protection(
                &service,
                MACOS_CONVERSATION_KEYCHAIN_ACCOUNT,
                Some(MACOS_KEYCHAIN_ACCESS_GROUP),
            ) {
                Ok(raw) => {
                    return resolve(
                        decode_raw_keychain_key_bytes(&raw),
                        "Data Protection Keychain",
                    );
                }
                Err(DpErr::NotFound | DpErr::InvalidInput(_) | DpErr::Unsupported) => {}
                Err(DpErr::EntitlementUnavailable { .. }) => dp_entitlement_unavailable = true,
                Err(DpErr::KeychainUnavailable { .. }) => dp_keychain_unavailable = true,
                Err(DpErr::Locked { .. }) => {
                    return key_err(
                        "macOS Data Protection Keychain is locked and cannot prompt interactively.",
                        format!("Unlock your Mac session and retry import. {KEPT_TAIL}"),
                    );
                }
                Err(DpErr::AuthCanceled { .. }) => return cancelled(),
                Err(DpErr::OsStatus { status }) => {
                    return key_err(
                        format!("macOS Data Protection Keychain read failed (OSStatus {status})."),
                        "Unlock your Mac Keychain and retry import. Legacy .conversation files remain untouched.",
                    );
                }
            }
        }

        if vault.should_skip_legacy_keychain() {
            return key_err(
                "macOS Keychain is unavailable in this isolated dev session.",
                "Sign into your macOS login Keychain so 'sh.regents.cloak.conversations' can be read without replacing it.",
            );
        }
        let mut cmd = std::process::Command::new("/usr/bin/security");
        cmd.args([
            "find-generic-password",
            "-s",
            &service,
            "-a",
            MACOS_CONVERSATION_KEYCHAIN_ACCOUNT,
            "-w",
        ]);
        if let Some(kc_path) = explicit_kc {
            cmd.arg(kc_path);
        }
        match cmd.output() {
            Ok(res) if res.status.success() => {
                resolve(decode_macos_keychain_key_bytes(&res.stdout), "Keychain")
            }
            Ok(res) => {
                let stderr = String::from_utf8_lossy(&res.stderr);
                let code = res.status.code();
                if stderr.contains("could not be found") || code == Some(44) {
                    let prefix = if dp_entitlement_unavailable {
                        format!(
                            "Signed Cloak 0.11.5 builds store '{service}' in the macOS Data \
                             Protection Keychain (access group {MACOS_KEYCHAIN_ACCESS_GROUP}), \
                             which requires a signed Cloak bundle with the matching Keychain \
                             access group entitlement."
                        )
                    } else if dp_keychain_unavailable {
                        format!(
                            "The macOS Data Protection Keychain was unavailable in this session \
                             and '{service}' was not found in the login keychain. Sign into an \
                             unlocked macOS user session and retry."
                        )
                    } else {
                        "Restore your macOS Keychain backup containing \
                         'sh.regents.cloak.conversations' and retry."
                            .into()
                    };
                    key_err(
                        format!("macOS Keychain key '{service}' was not found."),
                        format!("{prefix} {KEPT_TAIL}"),
                    )
                } else if stderr.contains("User canceled") || code == Some(128) {
                    cancelled()
                } else if stderr.contains("interaction is not allowed") || code == Some(36) {
                    key_err(
                        "macOS Keychain is locked and cannot prompt interactively.",
                        "Unlock your macOS login Keychain in Keychain Access and retry import. \
                         Existing .conversation files were left untouched.",
                    )
                } else {
                    key_err(
                        format!("macOS Keychain is locked or denied access (status {code:?})."),
                        "Unlock your macOS login Keychain in Keychain Access and retry import. \
                         Legacy files remain untouched.",
                    )
                }
            }
            Err(e) => key_err(
                format!("Could not invoke macOS Keychain lookup: {e}"),
                "Ensure macOS Keychain services are available and retry import.",
            ),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dev_namespace;
        key_err(
            "macOS Keychain lookup is only available on macOS.",
            "Run this import on the Mac that owns the Keychain item, or supply the 32-byte \
             recovery key explicitly.",
        )
    }
}

#[cfg(target_os = "macos")]
fn decode_raw_keychain_key_bytes(raw: &[u8]) -> Option<[u8; 32]> {
    raw.try_into().ok().or_else(|| {
        let text = std::str::from_utf8(raw).ok()?.trim();
        let mut key = [0; 32];
        hex::decode_to_slice(text.strip_prefix("0x").unwrap_or(text), &mut key).ok()?;
        Some(key)
    })
}

/// Decodes `/usr/bin/security -w` stdout: strip `\n` BEFORE checking 32-byte binary key so keys
/// ending in `0x0d` are never truncated to 31 bytes.
#[cfg(target_os = "macos")]
fn decode_macos_keychain_key_bytes(stdout: &[u8]) -> Option<[u8; 32]> {
    let trimmed = stdout.strip_suffix(b"\n").unwrap_or(stdout);
    trimmed
        .try_into()
        .ok()
        .or_else(|| decode_raw_keychain_key_bytes(trimmed.strip_suffix(b"\r").unwrap_or(trimmed)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftConversation {
    id: Uuid,
    #[serde(deserialize_with = "deserialize_swift_date")]
    created: DateTime<Utc>,
    #[serde(default)]
    turns: Vec<SwiftTurn>,
    #[serde(default)]
    handoff_title: Option<String>,
    #[serde(default)]
    taskmarket_title: Option<String>,
    #[serde(default)]
    omit_local_context: Option<bool>,
    #[serde(default)]
    token: Option<bool>,
    #[serde(default)]
    venice: Option<Value>,
    #[serde(default)]
    surplus: Option<Value>,
    #[serde(default)]
    token_provider: Option<String>,
    #[serde(default)]
    near: Option<bool>,
    #[serde(default)]
    near_model: Option<String>,
    #[serde(default)]
    llama: Option<bool>,
    #[serde(default, rename = "continuedFromLocalID")]
    continued_from_local_id: Option<Uuid>,
    #[serde(default)]
    continued_from_title: Option<String>,
    #[serde(default)]
    compacted_summary: Option<String>,
    #[serde(default)]
    draft: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftTurn {
    id: Uuid,
    #[serde(default)]
    original: String,
    #[serde(default)]
    reworded: Option<String>,
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    handoff_assistant_only: Option<bool>,
    #[serde(default)]
    handoff_model: Option<String>,
    #[serde(default)]
    steps: Option<Vec<Value>>,
    #[serde(default)]
    tokens: Option<SwiftTokens>,
    #[serde(default)]
    attachments: Option<Vec<SwiftAttachment>>,
    #[serde(default, deserialize_with = "deserialize_opt_swift_date")]
    answered_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct SwiftTokens {
    input: u64,
    output: u64,
}

#[derive(Deserialize)]
struct SwiftAttachment {
    id: Uuid,
    name: String,
    kind: String,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    detail: Option<String>,
}

fn deserialize_swift_date<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
    parse_timestamp(&Value::deserialize(d)?, true)
        .ok_or_else(|| serde::de::Error::custom("invalid Swift Date timestamp"))
}

fn deserialize_opt_swift_date<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<DateTime<Utc>>, D::Error> {
    Ok(parse_timestamp(&Value::deserialize(d)?, true))
}

fn parse_timestamp(val: &Value, swift_date: bool) -> Option<DateTime<Utc>> {
    match val {
        Value::String(s) => DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc)),
        Value::Number(n) => {
            let f = n.as_f64().filter(|f| f.is_finite())?;
            let unix_secs = if f.abs() >= 1_000_000_000_000.0 {
                f / 1000.0
            } else if swift_date && f < 1_500_000_000.0 {
                f + APPLE_REFERENCE_EPOCH_UNIX_SECS
            } else {
                f
            };
            let mut secs = unix_secs.floor() as i64;
            let mut nanos = ((unix_secs - secs as f64).clamp(0.0, 1.0) * 1e9).round() as u32;
            if nanos >= 1_000_000_000 {
                secs = secs.checked_add(1)?;
                nanos = 0;
            }
            Utc.timestamp_opt(secs, nanos).single()
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn read_saved_chats(mut file: fs::File) -> io::Result<bool> {
    use std::io::Seek;
    use std::process::Command;

    let mut plutil = |args: &[&str]| {
        file.rewind()?;
        Command::new("/usr/bin/plutil")
            .args(args)
            .arg("-")
            .stdin(file.try_clone()?)
            .output()
    };
    let kind = plutil(&["-type", "savedChats"])?;
    if !kind.status.success() {
        let xml = plutil(&["-convert", "xml1", "-o", "-"])?;
        if xml.status.success()
            && String::from_utf8_lossy(&xml.stdout)
                .split_once(r#"<plist version="1.0">"#)
                .is_some_and(|(_, root)| root.trim_start().starts_with("<dict"))
        {
            return Ok(true);
        }
    } else if matches!(kind.stdout.trim_ascii(), b"bool" | b"integer" | b"string") {
        let value = plutil(&["-extract", "savedChats", "raw", "-o", "-"])?;
        if value.status.success() {
            match value.stdout.trim_ascii() {
                b"true" | b"1" => return Ok(true),
                b"false" | b"0" => return Ok(false),
                _ => {}
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "unreadable savedChats preference",
    ))
}

#[cfg(target_os = "macos")]
fn read_macos_chat_saving(
    source_dir: &Path,
    key_source: &MacOsLegacyKeySource,
    has_conversations: bool,
    batch: &mut PreparedImportBatch,
) {
    const PLIST: &str = "sh.regents.cloak.plist";
    let host = match key_source {
        MacOsLegacyKeySource::SystemKeychain {
            dev_namespace: false,
        } => std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Preferences").join(PLIST)),
        _ => None,
    };
    for path in std::iter::once(source_dir.join(PLIST)).chain(host) {
        match open_regular_file_no_follow(&path, "legacy preferences")
            .and_then(|e| e.map(|(f, _)| read_saved_chats(f)).transpose())
        {
            Ok(None) => continue,
            Ok(saving) => batch.chat_saving_preference = saving,
            Err(err) => batch.skip_file(&path, err),
        }
        return;
    }
    batch.chat_saving_preference = has_conversations.then_some(true);
}

fn decrypt_swift_conversation(
    cipher: &ChaCha20Poly1305,
    stem: &str,
    raw: &[u8],
) -> Result<SwiftConversation, (String, String, &'static str)> {
    let file_uuid = Uuid::parse_str(stem).map_err(|_| {
        (
            stem.to_owned(),
            "Filename is not a valid legacy conversation UUID.".into(),
            "Restore the original <UUID>.conversation filename before retrying; source file was left untouched.",
        )
    })?;
    let aad_str = upper_uuid(file_uuid);
    if raw.len() < 28 {
        return Err((
            aad_str,
            "Sealed .conversation file is truncated (< 28-byte AEAD header + tag).".into(),
            "Restore this conversation from a Time Machine or .cloaklibrary backup; the damaged file was preserved untouched.",
        ));
    }
    let payload = Payload {
        msg: &raw[12..],
        aad: aad_str.as_bytes(),
    };
    let plaintext =
        cipher
            .decrypt(Nonce::from_slice(&raw[..12]), payload)
            .map_err(|_| {
                (
            aad_str.clone(),
            "ChaCha20-Poly1305 authentication failed (wrong Keychain key or corrupted data)."
                .into(),
            "Verify the original macOS Keychain key 'sh.regents.cloak.conversations' and retry. \
             File was kept untouched without generating a replacement key.",
        )
            })?;
    let conv: SwiftConversation = serde_json::from_slice(&plaintext).map_err(|e| {
        (
            aad_str.clone(),
            format!("Decrypted conversation JSON could not be parsed: {e}"),
            "Source file was preserved untouched. Restore from backup before retrying.",
        )
    })?;
    if conv.id != file_uuid {
        return Err((
            aad_str,
            "Conversation UUID inside payload does not match filename UUID.".into(),
            "Source file was preserved untouched to prevent cross-thread substitution.",
        ));
    }
    Ok(conv)
}

fn read_macos_conversations_readonly(
    source_dir: &Path,
    original_profile: &str,
    key_source: &MacOsLegacyKeySource,
) -> Result<PreparedImportBatch, LegacyImportError> {
    let conv_dir = resolve_macos_conversations_dir(source_dir);
    let mut batch = PreparedImportBatch::empty(
        LegacyStoreKind::MacOsConversations,
        original_profile,
        conv_dir.as_deref().unwrap_or(source_dir),
    );
    if let Some(dir) = &conv_dir
        && let Err(e) = reject_symlink_path(dir)
    {
        batch.skip_file(dir, e);
        return Ok(batch);
    }
    let mut files = Vec::new();
    if let Some(conv_dir) = &conv_dir {
        let read_err = |e| LegacyImportError::Source(format!("read {}: {e}", conv_dir.display()));
        for entry in fs::read_dir(conv_dir).map_err(read_err)? {
            let entry = entry.map_err(read_err)?;
            if !entry
                .file_name()
                .as_encoded_bytes()
                .ends_with(b".conversation")
            {
                continue;
            }
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => files.push((path, meta.len())),
                Ok(_) => batch.skip_file(&path, "expected a regular conversation file"),
                Err(e) => batch.skip_file(&path, e),
            }
        }
    }
    #[cfg(target_os = "macos")]
    read_macos_chat_saving(source_dir, key_source, !files.is_empty(), &mut batch);
    #[cfg(not(target_os = "macos"))]
    if !files.is_empty()
        && fs::symlink_metadata(source_dir.join("sh.regents.cloak.plist"))
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        batch.chat_saving_preference = Some(true);
    }
    if files.is_empty() {
        return Ok(batch);
    }
    files.sort();

    let key = match resolve_macos_key_readonly(key_source) {
        ResolvedMacOsKey::Key(k) => k,
        ResolvedMacOsKey::MissingOrLocked(reason, guidance) => {
            for (path, len) in files {
                batch.bytes_preserved = batch.bytes_preserved.saturating_add(len);
                let stem = file_stem_lossy(&path);
                batch.push_unreadable(path, stem, len, reason.clone(), guidance.clone());
            }
            return Ok(batch);
        }
    };

    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| LegacyImportError::Source(format!("invalid ChaCha20-Poly1305 key: {e}")))?;
    for (path, len) in files {
        let stem = file_stem_lossy(&path);
        let raw = match read_bounded_regular_file_if_present(&path, len, "conversation") {
            Ok(Some(b)) => b,
            Ok(None) => {
                batch.skip_file(&path, "the conversation file is no longer available");
                continue;
            }
            Err(e) => {
                batch.skip_file(&path, e);
                continue;
            }
        };
        let byte_len = raw.len() as u64;
        batch.bytes_preserved = batch.bytes_preserved.saturating_add(byte_len);
        match decrypt_swift_conversation(&cipher, &stem, &raw) {
            Ok(conv) => batch
                .snapshots
                .extend(convert_swift_conversation(original_profile, conv)),
            Err((id, reason, guidance)) => {
                batch.push_unreadable(path, id, byte_len, reason, guidance);
            }
        }
    }
    Ok(batch)
}

fn file_stem_lossy(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned()
}

impl ImportedThreadSnapshot {
    fn for_import(
        profile: &str,
        legacy_id: String,
        created_at: String,
        continued_from: Option<LegacyContinuedFrom>,
    ) -> Self {
        Self {
            id: deterministic_legacy_thread_id(profile, &legacy_id),
            title: String::new(),
            mode: ChatMode::Ask,
            pinned: false,
            parent_thread_id: continued_from
                .as_ref()
                .map(|l| l.deterministic_thread_id.clone()),
            selected_route_id: "local".into(),
            selected_model_id: None,
            selected_model: String::new(),
            locked_route: None,
            exclude_personal_context: false,
            return_destination: None,
            work_task_id: None,
            work_source_context: continued_from
                .as_ref()
                .map(|l| format!("Continued from local chat: {}", l.title)),
            updated_at: created_at.clone(),
            messages: Vec::new(),
            compacted_summary: None,
            turn_receipts: Vec::new(),
            estimated_cost_micros: 0,
            draft: None,
            continued_from,
            attachments: Vec::new(),
            legacy_profile: Some(profile.to_owned()),
            legacy_conversation_id: Some(legacy_id),
            legacy_created_at: Some(created_at),
        }
    }

    fn push_message(&mut self, role: &str, content: &str, citations: Vec<String>) {
        self.messages.push(WorkspaceMessage {
            id: self.messages.len() as u64 + 1,
            role: role.into(),
            content: content.into(),
            mode: self.mode,
            citations,
            streaming: false,
            created_at: self.updated_at.clone(),
            completion_status: None,
        });
    }

    fn push_receipt(
        &mut self,
        id_and_ts: (String, String),
        models: (String, Option<String>),
        privacy_label: &str,
        tokens: (Option<u64>, Option<u64>, Option<u64>),
        verification_status: &str,
    ) {
        self.turn_receipts.push(TurnReceipt {
            turn_id: id_and_ts.0,
            timestamp: id_and_ts.1,
            route_id: self.selected_route_id.clone(),
            answering_model: models.0,
            requested_model: None,
            observed_model: models.1,
            served_host: None,
            privacy_label: privacy_label.into(),
            usage_kind: UsageKind::Observed,
            input_tokens: tokens.0,
            output_tokens: tokens.1,
            cost_micros: tokens.2,
            verification_status: verification_status.into(),
            near_proof: None,
        });
    }

    fn finish(mut self, privacy_label: &str, is_cloud: bool) -> Option<Self> {
        if !self.messages.is_empty() {
            self.locked_route = Some(RouteLock {
                route_id: self.selected_route_id.clone(),
                model_id: None,
                model_name: self.selected_model.clone(),
                privacy_label: privacy_label.into(),
                is_cloud,
            });
        } else if self.draft.is_none()
            && self.continued_from.is_none()
            && self.compacted_summary.is_none()
            && self.attachments.is_empty()
        {
            return None;
        }
        Some(self)
    }
}

fn swift_route(conv: &SwiftConversation) -> (&str, &str, bool, &'static str) {
    if conv.near == Some(true) {
        (
            "near",
            conv.near_model.as_deref().unwrap_or("NEAR Private AI"),
            true,
            "Anonymous cloud (NEAR TEE)",
        )
    } else if conv.token == Some(true) {
        let provider = match conv.token_provider.as_deref() {
            Some(name) if !name.is_empty() => name,
            _ if conv.surplus.is_some() => "surplus",
            _ if conv.venice.is_some() => "venice",
            _ => "boundless",
        };
        let model = conv
            .turns
            .iter()
            .rev()
            .find_map(|t| t.handoff_model.as_deref())
            .unwrap_or(provider);
        (provider, model, true, "Private cloud")
    } else if conv.llama == Some(true) {
        ("local", "Local model", false, "Local only")
    } else {
        ("zkapi", "zkAPI", true, "Anonymous cloud")
    }
}

fn convert_swift_conversation(
    original_profile: &str,
    conv: SwiftConversation,
) -> Option<ImportedThreadSnapshot> {
    let continued_from = conv.continued_from_local_id.map(|id| {
        let legacy_id = upper_uuid(id);
        LegacyContinuedFrom {
            deterministic_thread_id: deterministic_legacy_thread_id(original_profile, &legacy_id),
            legacy_id,
            title: conv
                .continued_from_title
                .clone()
                .unwrap_or_else(|| "Continued local chat".into()),
        }
    });
    let mut snap = ImportedThreadSnapshot::for_import(
        original_profile,
        upper_uuid(conv.id),
        conv.created.to_rfc3339(),
        continued_from,
    );
    if conv.turns.first().is_some_and(|t| t.steps.is_some()) {
        snap.mode = ChatMode::Agent;
    }
    let (route, model, is_cloud, privacy) = swift_route(&conv);
    snap.selected_route_id = route.into();
    snap.selected_model = model.into();
    snap.exclude_personal_context =
        conv.omit_local_context == Some(true) || conv.taskmarket_title.is_some();

    for turn in &conv.turns {
        let turn_ts = turn
            .answered_at
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| snap.updated_at.clone());
        if turn.handoff_assistant_only != Some(true) {
            let prompt = if turn.original.is_empty() {
                turn.reworded.as_deref().unwrap_or_default()
            } else {
                turn.original.as_str()
            };
            if !prompt.is_empty() {
                snap.push_message("user", prompt, Vec::new());
            }
        }
        if let Some(answer) = &turn.answer {
            snap.updated_at.clone_from(&turn_ts);
            snap.push_message("assistant", answer, Vec::new());
        }
        for att in turn.attachments.iter().flatten() {
            snap.attachments.push(LegacyAttachmentMeta {
                id: upper_uuid(att.id),
                name: att.name.clone(),
                kind: att.kind.clone(),
                truncated: att.truncated,
                detail: att.detail.clone(),
            });
        }
        if let Some(tok) = &turn.tokens {
            snap.push_receipt(
                (upper_uuid(turn.id), turn_ts),
                (
                    turn.handoff_model.as_deref().unwrap_or(model).into(),
                    turn.handoff_model.clone(),
                ),
                privacy,
                (Some(tok.input), Some(tok.output), None),
                "Imported from macOS 0.11.5",
            );
        }
    }

    snap.compacted_summary = conv
        .compacted_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    snap.draft = conv
        .draft
        .as_ref()
        .filter(|d| !d.trim().is_empty())
        .cloned();
    snap.title = [&conv.taskmarket_title, &conv.handoff_title]
        .into_iter()
        .flatten()
        .find_map(|t| {
            let s = t.trim();
            (!s.is_empty()).then(|| s.to_owned())
        })
        .unwrap_or_else(|| {
            let first = conv.turns.first().and_then(|t| {
                if t.handoff_assistant_only == Some(true) {
                    t.answer.as_deref()
                } else {
                    Some(t.original.as_str())
                }
            });
            imported_title(
                first,
                snap.draft.as_deref(),
                None,
                snap.attachments.first(),
                "Imported macOS chat",
            )
        });
    snap.finish(privacy, is_cloud)
}

fn imported_title(
    first: Option<&str>,
    draft: Option<&str>,
    parent: Option<&LegacyContinuedFrom>,
    attachment: Option<&LegacyAttachmentMeta>,
    default_title: &str,
) -> String {
    for (text, prefix, limit) in [(first, "", 16), (draft, "Draft: ", 12)] {
        if let Some(text) = text.filter(|s| !s.trim().is_empty()) {
            let words: Vec<_> = text.split_whitespace().take(limit).collect();
            return format!("{prefix}{}", words.join(" "));
        }
    }
    if let Some(link) = parent {
        return format!("Continued from {}", link.title);
    }
    if let Some(att) = attachment.filter(|a| !a.name.trim().is_empty()) {
        return format!("Attachment: {}", att.name.trim());
    }
    default_title.into()
}

// Windows / Linux `chat-history.sqlite3` Reader

#[derive(Deserialize)]
struct LegacySqliteChatLink {
    id: String,
    title: String,
}

#[cfg(not(windows))]
fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf {
        // SAFETY: valid mutable byte reference within owned buffer.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

/// Strictly read-only decryption for legacy Windows/Linux SQLite blobs.
fn unprotect_legacy_sqlite_blob_readonly(
    key_dir: &Path,
    secret_store: &SecretStore,
    blob: &[u8],
    entropy: &[u8],
) -> Result<Vec<u8>, String> {
    #[cfg(not(windows))]
    if blob.starts_with(b"CLKSEC01") {
        let key_path = key_dir.join(".cloak-secret-key");
        match fs::symlink_metadata(&key_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err("legacy .cloak-secret-key is not a regular file".into());
                }
                if blob.len() < 36 {
                    return Err("invalid secret envelope header".into());
                }
                let mut key_bytes =
                    read_bounded_regular_file_if_present(&key_path, 32, "legacy key")
                        .map_err(|e| format!("read .cloak-secret-key: {e}"))?
                        .ok_or("legacy key file no longer present")?;
                let cipher_res = if key_bytes.len() != 32 {
                    Err("legacy .cloak-secret-key has invalid length".into())
                } else {
                    ChaCha20Poly1305::new_from_slice(&key_bytes)
                        .map_err(|e| format!("invalid legacy cipher key: {e}"))
                };
                zeroize_bytes(&mut key_bytes);
                let payload = Payload {
                    msg: &blob[20..],
                    aad: entropy,
                };
                return cipher_res?
                    .decrypt(Nonce::from_slice(&blob[8..20]), payload)
                    .map_err(|_| "authentication failed".into());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("inspect .cloak-secret-key: {e}")),
        }
    }
    #[cfg(windows)]
    let _ = key_dir;
    secret_store
        .unprotect(blob, entropy)
        .map_err(|e| e.to_string())
}

fn backup_legacy_sqlite(source: &Path, destination: &Path) -> io::Result<Connection> {
    #[cfg(target_os = "macos")]
    let (ref source, ref destination) = {
        let physical = |p: &Path| match p.strip_prefix("/") {
            Ok(rest) if rest.starts_with("tmp") || rest.starts_with("var") => {
                Path::new("/private").join(rest)
            }
            _ => p.to_path_buf(),
        };
        (physical(source), physical(destination))
    };
    let read_only = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let source = Connection::open_with_flags(source, read_only).map_err(io::Error::other)?;
    source
        .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .map_err(io::Error::other)?;
    create_new_owner_only_file(destination)?;
    {
        let mut copy = Connection::open_with_flags(destination, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(io::Error::other)?;
        let backup = Backup::new(&source, &mut copy).map_err(io::Error::other)?;
        if backup.step(-1).map_err(io::Error::other)? != StepResult::Done {
            return Err(io::Error::other(
                "Chat history is busy. Close Cloak and retry.",
            ));
        }
    }
    Connection::open_with_flags(destination, read_only).map_err(io::Error::other)
}

fn read_winlinux_sqlite_readonly(
    source_dir: &Path,
    original_profile: &str,
    passphrase: Option<&str>,
) -> Result<PreparedImportBatch, LegacyImportError> {
    let (key_dir, db_path) = if is_sqlite_path(source_dir) {
        (
            source_dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            source_dir.to_path_buf(),
        )
    } else {
        (
            source_dir.to_path_buf(),
            source_dir.join("chat-history.sqlite3"),
        )
    };
    let mut batch = PreparedImportBatch::empty(
        LegacyStoreKind::WindowsLinuxSqlite,
        original_profile,
        &db_path,
    );
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = db_path.as_os_str().to_owned();
        name.push(suffix);
        let path = Path::new(&name);
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => {
                batch.bytes_preserved = batch.bytes_preserved.saturating_add(meta.len());
            }
            Ok(_) => {
                batch.skip_file(path, "expected a regular SQLite file");
                return Ok(batch);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if suffix.is_empty() {
                    return Ok(batch);
                }
            }
            Err(e) => {
                batch.skip_file(path, e);
                return Ok(batch);
            }
        }
    }
    let scratch = tempfile::tempdir()
        .map_err(|e| LegacyImportError::Source(format!("create temporary import folder: {e}")))?;
    make_owner_only_dir(scratch.path())
        .map_err(|e| LegacyImportError::Source(format!("make import folder private: {e}")))?;
    let secret_store = match passphrase {
        Some(pass) => SecretStore::with_passphrase(&key_dir, pass)
            .map_err(|e| LegacyImportError::Source(format!("invalid passphrase: {e}")))?,
        None => SecretStore::new(&key_dir),
    };
    let fail_db = |batch: &mut PreparedImportBatch, id: &str, reason: String, guidance: &str| {
        let n = batch.bytes_preserved;
        batch.push_unreadable(db_path.clone(), id, n, reason, guidance);
    };
    let db = match backup_legacy_sqlite(&db_path, &scratch.path().join("chat-history.sqlite3")) {
        Ok(c) => c,
        Err(e) => {
            fail_db(
                &mut batch,
                "chat-history.sqlite3",
                format!("Could not take a consistent copy of chat history ({e})."),
                "Close the older Cloak app and check access to the database and its WAL files.",
            );
            return Ok(batch);
        }
    };

    let saving = db
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type='table' AND name='chat_saving' COLLATE NOCASE)",
            [],
            |r| r.get::<_, bool>(0),
        )
        .and_then(|exists| {
            if exists {
                db.query_row("SELECT EXISTS (SELECT 1 FROM chat_saving)", [], |r| r.get(0))
            } else {
                Ok(false)
            }
        });
    match saving {
        Ok(value) => batch.chat_saving_preference = Some(value),
        Err(e) => batch.skip_file(&db_path, e),
    }

    let chats: Vec<(String, i64, Option<Vec<u8>>)> = match db
        .prepare("SELECT id, created, continued_from FROM chats ORDER BY created DESC, rowid DESC")
        .and_then(|mut s| {
            s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        }) {
        Ok(c) => c,
        Err(e) => {
            fail_db(
                &mut batch,
                "chats",
                format!("Legacy SQLite schema unreadable: {e}"),
                "Verify this is a Cloak 0.11.5 chat-history.sqlite3 file. The original was left untouched.",
            );
            return Ok(batch);
        }
    };

    let mut msgs_by_chat: HashMap<String, Vec<(String, Vec<u8>)>> = HashMap::new();
    let msgs_res = db
        .prepare("SELECT chat, id, sealed FROM chat_messages ORDER BY rowid ASC")
        .and_then(|mut s| {
            let mut rows = s.query([])?;
            while let Some(row) = rows.next()? {
                msgs_by_chat
                    .entry(row.get(0)?)
                    .or_default()
                    .push((row.get(1)?, row.get(2)?));
            }
            Ok(())
        });
    if let Err(e) = msgs_res {
        fail_db(
            &mut batch,
            "chat_messages",
            format!("Could not read chat_messages table: {e}"),
            "Keep the SQLite file intact and verify backup integrity before retrying.",
        );
        return Ok(batch);
    }

    for (chat_id, created_raw, sealed_link) in chats {
        let raw_messages = msgs_by_chat.remove(&chat_id).unwrap_or_default();
        let entry_bytes: u64 = sealed_link
            .as_ref()
            .map_or(0, |b| b.len() as u64)
            .saturating_add(
                raw_messages
                    .iter()
                    .map(|(_, b)| b.len() as u64)
                    .sum::<u64>(),
            );
        let decrypt = |item_id: &str, blob: &[u8]| {
            let aad = format!("regents-cloak/chat/v1/{chat_id}/{item_id}");
            unprotect_legacy_sqlite_blob_readonly(&key_dir, &secret_store, blob, aad.as_bytes())
        };
        let continued_from = match sealed_link {
            Some(blob) => {
                let Some(link) = decrypt(LEGACY_WIN_LINUX_LINK_KEY, &blob)
                    .ok()
                    .and_then(|p| serde_json::from_slice::<LegacySqliteChatLink>(&p).ok())
                else {
                    batch.push_unreadable(
                        db_path.clone(),
                        chat_id,
                        entry_bytes,
                        "Could not decrypt sealed continued_from metadata \
                         (OS secret store locked, wrong key, or corrupted blob).",
                        "Sign into the original Windows account (DPAPI) or unlock your Linux \
                         Secret Service keyring and retry. No replacement key was generated.",
                    );
                    continue;
                };
                Some(LegacyContinuedFrom {
                    deterministic_thread_id: deterministic_legacy_thread_id(
                        original_profile,
                        &link.id,
                    ),
                    legacy_id: link.id,
                    title: link.title,
                })
            }
            None => None,
        };
        let decoded: Result<Vec<Value>, String> = raw_messages
            .into_iter()
            .map(|(msg_id, blob)| {
                let plain = decrypt(&msg_id, &blob)
                    .map_err(|e| format!("Could not decrypt sealed message '{msg_id}': {e}"))?;
                serde_json::from_slice::<Value>(&plain)
                    .map_err(|e| format!("Decrypted message '{msg_id}' JSON was invalid: {e}"))
            })
            .collect();
        match decoded {
            Ok(msgs) => batch.snapshots.extend(convert_winlinux_chat(
                original_profile,
                &chat_id,
                created_raw,
                continued_from,
                msgs,
            )),
            Err(reason) => batch.push_unreadable(
                db_path.clone(),
                chat_id,
                entry_bytes,
                reason,
                SQLITE_KEY_GUIDANCE,
            ),
        }
    }
    Ok(batch)
}

fn first_field<'a>(row: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|&k| row.get(k))
}

fn convert_winlinux_chat(
    original_profile: &str,
    chat_id: &str,
    created_raw: i64,
    continued_from: Option<LegacyContinuedFrom>,
    raw_messages: Vec<Value>,
) -> Option<ImportedThreadSnapshot> {
    let created_dt = if created_raw.abs() >= 1_000_000_000_000 {
        Utc.timestamp_millis_opt(created_raw)
    } else {
        Utc.timestamp_opt(created_raw, 0)
    }
    .single()
    .unwrap_or_else(Utc::now);
    let created_rfc3339 = created_dt.to_rfc3339();
    let mut snap = ImportedThreadSnapshot::for_import(
        original_profile,
        chat_id.to_owned(),
        created_rfc3339.clone(),
        continued_from,
    );
    snap.messages.reserve(raw_messages.len());

    for (ix, v) in raw_messages.iter().enumerate() {
        if v["agent"].as_bool() == Some(true)
            || v["steps"].as_array().is_some_and(|s| !s.is_empty())
        {
            snap.mode = ChatMode::Agent;
        }
        let nonblank = |k: &str| v[k].as_str().filter(|s| !s.trim().is_empty());
        if let Some(route) = nonblank("route") {
            route.trim().clone_into(&mut snap.selected_route_id);
        }
        if let Some(model) = nonblank("model") {
            model.trim().clone_into(&mut snap.selected_model);
        }
        if v["source"].as_str() == Some("taskmarket") {
            snap.exclude_personal_context = true;
        }
        if let Some(value) = nonblank("draft") {
            snap.draft = Some(value.to_owned());
        }

        let role = nonblank("role").unwrap_or("user");
        let text = first_field(v, &["text", "content"])
            .and_then(Value::as_str)
            .unwrap_or("");
        snap.updated_at = first_field(v, &["createdAt", "created_at", "timestamp", "created"])
            .and_then(|ts| parse_timestamp(ts, false))
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_else(|| created_rfc3339.clone());

        for att in v["attachments"].as_array().into_iter().flatten() {
            let f = |k: &str, d: &str| att[k].as_str().unwrap_or(d).to_owned();
            snap.attachments.push(LegacyAttachmentMeta {
                id: f("id", "att"),
                name: f("name", "attachment"),
                kind: f("kind", "file"),
                truncated: att["truncated"].as_bool() == Some(true),
                detail: att["detail"].as_str().map(str::to_owned),
            });
        }
        if role.eq_ignore_ascii_case("draft") {
            if !text.trim().is_empty() {
                snap.draft = Some(text.to_owned());
            }
            continue;
        }

        let citations = v["citations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                c.as_str()
                    .or_else(|| first_field(c, &["citation", "path", "label"])?.as_str())
            })
            .map(str::to_owned)
            .collect();
        let in_tok = v.pointer("/tokens/input").and_then(Value::as_u64);
        let out_tok = v.pointer("/tokens/output").and_then(Value::as_u64);
        let cost = v["costMicroUsd"].as_u64();
        if let Some(c) = cost {
            snap.estimated_cost_micros = snap.estimated_cost_micros.saturating_add(c);
        }
        if role == "assistant" && (in_tok.is_some() || out_tok.is_some() || cost.is_some()) {
            let turn_id = v["id"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("turn-{}", ix + 1));
            let answering = if snap.selected_model.is_empty() {
                snap.selected_route_id.clone()
            } else {
                snap.selected_model.clone()
            };
            let ts = snap.updated_at.clone();
            let privacy = winlinux_route_privacy_label(&snap.selected_route_id);
            snap.push_receipt(
                (turn_id, ts),
                (answering, None),
                privacy,
                (in_tok, out_tok, cost),
                "Imported from SQLite 0.11.5",
            );
        }
        snap.push_message(role, text, citations);
    }

    snap.title = imported_title(
        snap.messages.first().map(|m| m.content.as_str()),
        snap.draft.as_deref(),
        snap.continued_from.as_ref(),
        snap.attachments.first(),
        "Imported SQLite chat",
    );
    if snap.selected_model.is_empty() {
        snap.selected_model = "Local model".into();
    }
    let is_cloud = snap.selected_route_id != "local";
    let privacy = winlinux_route_privacy_label(&snap.selected_route_id);
    snap.finish(privacy, is_cloud)
}

fn winlinux_route_privacy_label(route_id: &str) -> &'static str {
    match route_id {
        "local" => "Local only",
        "near" | "zkapi" | "orbio_incognito" => "Anonymous cloud",
        _ => "Private cloud",
    }
}

#[cfg(test)]
mod legacy_import_drift_tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_snapshot(
        id: &str,
        draft: Option<&str>,
        attachments: Vec<LegacyAttachmentMeta>,
    ) -> ImportedThreadSnapshot {
        ImportedThreadSnapshot {
            id: id.to_owned(),
            title: "Imported chat".into(),
            mode: ChatMode::Ask,
            pinned: false,
            parent_thread_id: None,
            selected_route_id: "local".into(),
            selected_model_id: None,
            selected_model: "Local".into(),
            locked_route: None,
            exclude_personal_context: false,
            return_destination: None,
            work_task_id: None,
            work_source_context: None,
            updated_at: "2026-12-17T00:00:00Z".into(),
            messages: vec![WorkspaceMessage::new(
                1,
                "user",
                "hello".into(),
                ChatMode::Ask,
                vec![],
                false,
            )],
            compacted_summary: None,
            turn_receipts: vec![],
            estimated_cost_micros: 0,
            draft: draft.map(str::to_owned),
            continued_from: None,
            attachments,
            legacy_profile: Some("macos-0115".into()),
            legacy_conversation_id: Some("conv-1".into()),
            legacy_created_at: Some("2026-12-17T00:00:00Z".into()),
        }
    }

    fn batch_with(snap: ImportedThreadSnapshot, root: &Path) -> PreparedImportBatch {
        PreparedImportBatch {
            store_kind: LegacyStoreKind::MacOsConversations,
            original_profile: "macos-0115".into(),
            source_path: root.to_path_buf(),
            bytes_preserved: 128,
            chat_saving_preference: Some(true),
            snapshots: vec![snap],
            unreadable_entries: vec![],
        }
    }

    #[test]
    fn reimport_after_dest_edit_and_source_attachment_reports_drift_without_inflating_counts() {
        let dir = TempDir::new().unwrap();
        let mut store = HostGateStore::new(dir.path());
        let id = deterministic_legacy_thread_id("macos-0115", "conv-1");

        // 1. Initial import with a draft and zero attachments.
        let s1 = sample_snapshot(&id, Some("orig draft"), vec![]);
        let (r1, _, ins1, _) =
            commit_batch_to_gate_store(batch_with(s1, dir.path()), &mut store).unwrap();
        assert_eq!(r1.conversations_imported, 1);
        assert_eq!(r1.conversations_drifted, 0);
        assert_eq!(r1.drafts_preserved, 1);
        assert_eq!(r1.attachments_preserved, 0);
        assert_eq!(
            verify_relaunch_visibility(dir.path(), &r1.imported_thread_ids, &ins1),
            1
        );

        // 2. Edit destination draft to empty via M1 sidecar.
        let cleared_meta = DraftSidecar {
            thread_id: id.clone(),
            title: "Imported chat".into(),
            saved: true,
            draft: String::new(),
            draft_rev: 1,
            content_rev: 1,
            latest_snapshot_seq: 1,
            acked_snapshot_seq: 1,
            ..DraftSidecar::default()
        };
        store
            .save_sealed_sidecar(&id, DRAFT_SIDECAR_SUFFIX, &cleared_meta)
            .unwrap();

        // 3. Add an attachment to the source and reimport twice.
        let extra_att = LegacyAttachmentMeta {
            id: "att-1".into(),
            name: "extra.txt".into(),
            kind: "text".into(),
            truncated: false,
            detail: None,
        };
        for _ in 0..2 {
            let s2 = sample_snapshot(&id, Some("orig draft"), vec![extra_att.clone()]);
            let (r2, _, ins2, _) =
                commit_batch_to_gate_store(batch_with(s2, dir.path()), &mut store).unwrap();
            assert_eq!(r2.conversations_imported, 0);
            assert_eq!(r2.conversations_already_present, 1);
            assert_eq!(r2.conversations_drifted, 1);
            assert_eq!(r2.drifted_thread_ids, vec![id.clone()]);
            assert_eq!(r2.drafts_preserved, 0, "must reflect cleared dest draft");
            assert_eq!(
                r2.attachments_preserved, 0,
                "must not count un-imported source att"
            );
            assert!(ins2.is_empty());
        }

        // 4. Destination edit was preserved.
        let sidecar = store
            .load_sealed_sidecar::<DraftSidecar>(&id, DRAFT_SIDECAR_SUFFIX)
            .unwrap()
            .unwrap();
        assert_eq!(sidecar.draft, "");

        // 5. Changing only `selected_model` or `exclude_personal_context` on an unchanged thread
        //    must also report drift while preserving the local winning snapshot.
        let id2 = deterministic_legacy_thread_id("macos-0115", "conv-2");
        let base = sample_snapshot(&id2, None, vec![]);
        let (rb1, _, _, _) =
            commit_batch_to_gate_store(batch_with(base.clone(), dir.path()), &mut store).unwrap();
        assert_eq!(rb1.conversations_imported, 1);

        let mut model_changed = base.clone();
        model_changed.selected_model = "Other-Model".into();
        let (rb2, _, _, _) =
            commit_batch_to_gate_store(batch_with(model_changed, dir.path()), &mut store).unwrap();
        assert_eq!(rb2.conversations_imported, 0);
        assert_eq!(rb2.conversations_drifted, 1);
        assert_eq!(
            read_imported_thread_snapshot(&store, &id2)
                .unwrap()
                .selected_model,
            "Local"
        );

        let mut ctx_changed = base;
        ctx_changed.exclude_personal_context = true;
        let (rb3, _, _, _) =
            commit_batch_to_gate_store(batch_with(ctx_changed, dir.path()), &mut store).unwrap();
        assert_eq!(rb3.conversations_imported, 0);
        assert_eq!(rb3.conversations_drifted, 1);
        assert!(
            !read_imported_thread_snapshot(&store, &id2)
                .unwrap()
                .exclude_personal_context
        );
    }
}
