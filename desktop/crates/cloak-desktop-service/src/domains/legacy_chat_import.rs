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
use std::collections::{BTreeMap, HashMap, HashSet};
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
    AnswerComparisonLink, ChatMode, MessageCompletionStatus, RouteLock, TurnNearProof, TurnReceipt,
    UsageKind, WorkTraceStep, WorkTraceStepKind, WorkTraceSummary, WorkTraceVerdict,
    WorkspaceMessage, reconstruct_thread_from_records,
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

/// Read-only non-interactive summary of importable legacy 0.11.x chat history on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyChatProbe {
    pub store_kind: LegacyStoreKind,
    pub source_path: PathBuf,
    pub total_conversations: usize,
    pub pending_conversations: usize,
    pub already_imported: usize,
    pub skipped_tombstoned: usize,
    pub total_bytes: u64,
    pub chat_saving_preference: Option<bool>,
    pub dismissed: bool,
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

#[derive(Default)]
struct PreparedImportExtras {
    work_traces_by_thread: HashMap<String, BTreeMap<u64, WorkTraceSummary>>,
    comparisons_by_thread: HashMap<String, AnswerComparisonLink>,
}

#[derive(Serialize)]
struct WireImportedSnapshot<'a> {
    #[serde(flatten)]
    base: &'a ImportedThreadSnapshot,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    work_traces: &'a BTreeMap<u64, WorkTraceSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer_comparison: Option<&'a AnswerComparisonLink>,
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
    /// Strictly read-only, non-interactive probe checking whether legacy 0.11.x chat history
    /// exists on disk (never touches Keychain / DPAPI / Secret Service or modifies originals).
    pub fn probe_legacy_chat_history(&self, dev_namespace: bool) -> Option<LegacyChatProbe> {
        let isolated = dev_namespace || self.data_dir() != default_data_dir();
        let dir_override = isolated.then(|| self.data_dir());
        let source = LegacyChatSource::detect_for_dir(dir_override, None, isolated);
        let (dismissed, existing, tombstoned) = {
            let g = self.lock_chat_history();
            if g.meta.locked
                || g.workspace_agent.paranoid_mode
                || g.door_gateway.is_paranoid_enabled()
            {
                return None;
            }
            let store = &g.workspace_agent.gate_store;
            let existing: HashSet<String> = store
                .loaded_sessions()
                .into_iter()
                .map(|(id, ..)| id.to_owned())
                .collect();
            let tombstoned: HashSet<String> = store.tombstoned_sessions().iter().cloned().collect();
            (store.legacy_chat_restore_dismissed(), existing, tombstoned)
        };
        probe_legacy_source_readonly(&source, dismissed, &existing, &tombstoned)
    }

    /// Imports legacy encrypted chat history into `HostGateStore` and live workspace threads
    /// without holding the service mutex during legacy disk/Keychain I/O.
    pub fn import_legacy_chat_history(
        &self,
        source: &LegacyChatSource,
        generation: u64,
    ) -> Result<LegacyChatImportReport, LegacyImportError> {
        let check_allowed = |g: &crate::service::ServiceInner| -> Result<(), LegacyImportError> {
            if g.meta.locked || g.meta.service_generation != generation {
                return Err(LegacyImportError::GateStore(
                    "Session changed. Reopen chat import.".into(),
                ));
            }
            if g.workspace_agent.paranoid_mode || g.door_gateway.is_paranoid_enabled() {
                return Err(LegacyImportError::GateStore(
                    "Turn off Paranoid Mode before importing saved chat history.".into(),
                ));
            }
            Ok(())
        };
        {
            let g = self.lock_chat_history();
            check_allowed(&g)?;
        }
        let (batch, extras) = read_legacy_batch_readonly(source)?;
        let (workspace_root, committed) = {
            let mut g = self.lock_chat_history();
            check_allowed(&g)?;
            let ws_root = g.workspace_agent.workspace_root.clone();
            let store = &mut g.workspace_agent.gate_store;
            let candidate_ids: Vec<_> = batch
                .snapshots
                .iter()
                .filter(|s| store.session_records(&s.id).is_none_or(|r| r.is_empty()))
                .map(|s| s.id.clone())
                .collect();
            let committed = commit_batch_with_extras(batch, &extras, store);

            let mut existing: HashSet<String> = g
                .workspace_agent
                .threads
                .iter()
                .map(|t| t.id.clone())
                .collect();
            let mut max_msg_id = g.workspace_agent.next_msg_id;
            let mut imported_threads = Vec::new();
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
                imported_threads.push(Arc::new(thread));
            }
            g.workspace_agent.next_msg_id = max_msg_id;
            if !imported_threads.is_empty() {
                imported_threads.sort_by(|a, b| {
                    b.pinned
                        .cmp(&a.pinned)
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
                let select_first = g.workspace_agent.active_thread().is_some_and(|t| {
                    t.messages.is_empty()
                        && t.draft.trim().is_empty()
                        && t.attachments.is_empty()
                        && !t.has_pending_work()
                });
                let first_imported = imported_threads.first().map(|t| t.id.clone());
                for (i, t) in imported_threads.into_iter().enumerate() {
                    g.workspace_agent.threads.insert(i, t);
                }
                if select_first && let Some(tid) = first_imported {
                    g.workspace_agent.active_thread_id = tid;
                    g.workspace_agent.sync_worker_contract_for_active();
                }
                g.workspace_agent.search_revision =
                    g.workspace_agent.search_revision.wrapping_add(1);
                broadcast_workspace_update(&mut g, None);
            }
            (ws_root, committed?)
        };

        let (mut report, _, inserted_snapshots, saving_to_seed) = committed;
        let expected = report.imported_thread_ids.len();
        let visible = verify_relaunch_visibility_with_extras(
            &workspace_root,
            &report.imported_thread_ids,
            &inserted_snapshots,
            &extras,
        );
        if visible < expected {
            return Err(LegacyImportError::GateStore(format!(
                "Only {visible} of {expected} chats could be verified after reopening. Keep the original history and retry."
            )));
        }
        report.transcripts_visible_after_relaunch = visible;
        if report.unreadable_entries.is_empty()
            && (report.conversations_imported > 0
                || report.conversations_already_present > 0
                || report.conversations_skipped_tombstoned > 0)
        {
            let mut g = self.lock_chat_history();
            if !g.meta.locked
                && g.meta.service_generation == generation
                && !g.workspace_agent.paranoid_mode
                && !g.door_gateway.is_paranoid_enabled()
            {
                let _ = g
                    .workspace_agent
                    .gate_store
                    .set_legacy_chat_restore_dismissed(true);
            }
        }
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

fn probe_legacy_source_readonly(
    source: &LegacyChatSource,
    dismissed: bool,
    existing: &HashSet<String>,
    tombstoned: &HashSet<String>,
) -> Option<LegacyChatProbe> {
    if reject_symlink_path(source.source_dir()).is_err() {
        return None;
    }
    match source {
        LegacyChatSource::MacOs {
            source_dir,
            original_profile,
            key_source,
        } => {
            let conv_dir = resolve_macos_conversations_dir(source_dir)?;
            if reject_symlink_path(&conv_dir).is_err() {
                return None;
            }
            let (mut total, mut pending, mut already, mut skipped, mut bytes) = (0, 0, 0, 0, 0u64);
            for entry in fs::read_dir(&conv_dir).ok()?.flatten() {
                if !entry
                    .file_name()
                    .as_encoded_bytes()
                    .ends_with(b".conversation")
                {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                total += 1;
                bytes = bytes.saturating_add(meta.len());
                let stem = file_stem_lossy(&path);
                let tid = Uuid::parse_str(&stem)
                    .map(|u| deterministic_legacy_thread_id(original_profile, &upper_uuid(u)))
                    .ok();
                match tid {
                    Some(id) if tombstoned.contains(&id) => skipped += 1,
                    Some(id) if existing.contains(&id) => already += 1,
                    _ => pending += 1,
                }
            }
            if total == 0 {
                return None;
            }
            #[cfg(target_os = "macos")]
            let chat_saving_preference = {
                let mut batch = PreparedImportBatch::empty(
                    LegacyStoreKind::MacOsConversations,
                    original_profile,
                    &conv_dir,
                );
                read_macos_chat_saving(source_dir, &mut batch);
                if !batch.unreadable_entries.is_empty() {
                    return None;
                }
                batch.chat_saving_preference
            };
            #[cfg(not(target_os = "macos"))]
            let chat_saving_preference = None;
            let _ = key_source;
            Some(LegacyChatProbe {
                store_kind: LegacyStoreKind::MacOsConversations,
                source_path: conv_dir,
                total_conversations: total,
                pending_conversations: pending,
                already_imported: already,
                skipped_tombstoned: skipped,
                total_bytes: bytes,
                chat_saving_preference,
                dismissed,
            })
        }
        LegacyChatSource::WindowsLinux {
            source_dir,
            original_profile,
            ..
        } => {
            let db_path = if is_sqlite_path(source_dir) {
                source_dir.to_path_buf()
            } else {
                source_dir.join("chat-history.sqlite3")
            };
            let meta = fs::symlink_metadata(&db_path).ok()?;
            if !meta.is_file() {
                return None;
            }
            let mut bytes = meta.len();
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut name = db_path.as_os_str().to_owned();
                name.push(suffix);
                if let Ok(m) = fs::symlink_metadata(Path::new(&name))
                    && m.is_file()
                {
                    bytes = bytes.saturating_add(m.len());
                }
            }
            let scratch = tempfile::tempdir().ok()?;
            make_owner_only_dir(scratch.path()).ok()?;
            let db = backup_legacy_sqlite(&db_path, &scratch.path().join("probe.sqlite3")).ok()?;
            let saving = db
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type='table' \
                     AND name='chat_saving' COLLATE NOCASE)",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .and_then(|exists| {
                    if exists {
                        db.query_row("SELECT EXISTS (SELECT 1 FROM chat_saving)", [], |r| {
                            r.get(0)
                        })
                    } else {
                        Ok(false)
                    }
                })
                .ok()?;
            let mut stmt = db.prepare("SELECT id FROM chats").ok()?;
            let ids: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .ok()?
                .flatten()
                .collect();
            if ids.is_empty() {
                return None;
            }
            let (mut pending, mut already, mut skipped) = (0, 0, 0);
            for cid in &ids {
                let tid = deterministic_legacy_thread_id(original_profile, cid);
                if tombstoned.contains(&tid) {
                    skipped += 1;
                } else if existing.contains(&tid) {
                    already += 1;
                } else {
                    pending += 1;
                }
            }
            Some(LegacyChatProbe {
                store_kind: LegacyStoreKind::WindowsLinuxSqlite,
                source_path: db_path,
                total_conversations: ids.len(),
                pending_conversations: pending,
                already_imported: already,
                skipped_tombstoned: skipped,
                total_bytes: bytes,
                chat_saving_preference: Some(saving),
                dismissed,
            })
        }
    }
}

pub(crate) fn seed_save_chat_history_if_absent(
    workspace_root: &Path,
    saving: bool,
) -> io::Result<bool> {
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

#[cfg(test)]
fn commit_batch_to_gate_store(
    batch: PreparedImportBatch,
    store: &mut HostGateStore,
) -> Result<CommitBatchResult, LegacyImportError> {
    commit_batch_with_extras(batch, &PreparedImportExtras::default(), store)
}

fn commit_batch_with_extras(
    batch: PreparedImportBatch,
    extras: &PreparedImportExtras,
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
    let empty_traces = BTreeMap::new();

    for snap in batch.snapshots {
        if !seen_ids.insert(snap.id.clone()) {
            continue;
        }
        let traces = extras
            .work_traces_by_thread
            .get(&snap.id)
            .unwrap_or(&empty_traces);
        let comparison = extras.comparisons_by_thread.get(&snap.id);
        let wire = WireImportedSnapshot {
            base: &snap,
            work_traces: traces,
            answer_comparison: comparison,
        };
        let snap_json = serde_json::to_string(&wire)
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

#[cfg(test)]
fn verify_relaunch_visibility(
    workspace_root: &Path,
    expected_thread_ids: &[String],
    expected_inserted: &HashMap<String, ImportedThreadSnapshot>,
) -> usize {
    verify_relaunch_visibility_with_extras(
        workspace_root,
        expected_thread_ids,
        expected_inserted,
        &PreparedImportExtras::default(),
    )
}

fn verify_relaunch_visibility_with_extras(
    workspace_root: &Path,
    expected_thread_ids: &[String],
    expected_inserted: &HashMap<String, ImportedThreadSnapshot>,
    extras: &PreparedImportExtras,
) -> usize {
    if expected_thread_ids.is_empty() {
        return 0;
    }
    let reopened = HostGateStore::new(workspace_root);
    expected_thread_ids
        .iter()
        .filter(|sid| {
            verify_session_reconstructable(
                &reopened,
                sid,
                expected_inserted.get(*sid),
                extras.work_traces_by_thread.get(*sid),
                extras.comparisons_by_thread.get(*sid),
            )
        })
        .count()
}

fn verify_session_reconstructable(
    store: &HostGateStore,
    session_id: &str,
    expected_inserted: Option<&ImportedThreadSnapshot>,
    expected_traces: Option<&BTreeMap<u64, WorkTraceSummary>>,
    expected_comparison: Option<&AnswerComparisonLink>,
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
            || expected_traces.is_some_and(|wt| &t.work_traces != wt)
            || expected_comparison.is_some_and(|cmp| t.answer_comparison.as_ref() != Some(cmp))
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
) -> Result<(PreparedImportBatch, PreparedImportExtras), LegacyImportError> {
    if let Err(e) = reject_symlink_path(source.source_dir()) {
        let mut batch = PreparedImportBatch::empty(
            source.store_kind(),
            source.original_profile(),
            source.source_dir(),
        );
        batch.skip_file(source.source_dir(), e);
        return Ok((batch, PreparedImportExtras::default()));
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

#[cfg(target_os = "macos")]
pub(crate) fn earlier_mac_key(dev: bool) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    match read_macos_keychain_conversation_key_readonly(dev) {
        ResolvedMacOsKey::Key(key) => Ok(zeroize::Zeroizing::new(key)),
        ResolvedMacOsKey::MissingOrLocked(_, _) => {
            Err("Unlock the original Mac keychain, then choose Restore again.".into())
        }
    }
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
                 0.11.x; source files were left untouched.",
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
                            "Signed Cloak 0.11.x builds store '{service}' in the macOS Data \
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
    visa_work_key: Option<String>,
    #[serde(default)]
    visa_boundless_model: Option<String>,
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
    #[serde(default, rename = "continuedFromTurnID")]
    continued_from_turn_id: Option<Uuid>,
    #[serde(default)]
    continuation_model: Option<String>,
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
    interrupted_answer: Option<String>,
    #[serde(default)]
    handoff_assistant_only: Option<bool>,
    #[serde(default)]
    handoff_model: Option<String>,
    #[serde(default)]
    steps: Option<Vec<Value>>,
    #[serde(default)]
    tokens: Option<SwiftTokens>,
    #[serde(default)]
    near_signature: Option<SwiftNearResponseSignature>,
    #[serde(default)]
    near_proof: Option<SwiftNearProof>,
    #[serde(default)]
    surplus_receipt: Option<SwiftSurplusTurnReceipt>,
    #[serde(default)]
    attachments: Option<Vec<SwiftAttachment>>,
    #[serde(default)]
    cloud_usage: Option<SwiftCloudUsageReceipt>,
    #[serde(default, rename = "cloudProviderID")]
    cloud_provider_id: Option<String>,
    #[serde(default, rename = "cloudModelID")]
    cloud_model_id: Option<String>,
    #[serde(default)]
    boundless_network: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_swift_date")]
    answered_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftCloudUsageReceipt {
    #[serde(default)]
    cost_source: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "computeValueMicroUSD")]
    compute_value_micro_usd: Option<u64>,
    #[serde(default, rename = "diemCreditsMicroUSD")]
    diem_credits_micro_usd: Option<u64>,
    #[serde(default, rename = "usdCreditsMicroUSD")]
    usd_credits_micro_usd: Option<u64>,
    #[serde(default, rename = "ethSpentGwei")]
    eth_spent_gwei: Option<u64>,
    #[serde(default)]
    rail_label: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftNearResponseSignature {
    status: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    signing_algo: Option<String>,
    #[serde(default)]
    signing_address: Option<String>,
    #[serde(default)]
    request_hash: Option<String>,
    #[serde(default)]
    response_hash: Option<String>,
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftNearProof {
    #[serde(default, deserialize_with = "deserialize_opt_swift_date")]
    passed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    model_servers: usize,
    #[serde(default)]
    gpus: usize,
    #[serde(default)]
    model_key: Option<String>,
    #[serde(default)]
    gateway_tls_key_sha256: Option<String>,
    #[serde(default)]
    tls_protocol: Option<String>,
    #[serde(default)]
    tls_key_exchange: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftSurplusTurnReceipt {
    #[serde(default)]
    served_by: Option<String>,
    #[serde(default)]
    provider_family: Option<String>,
    #[serde(default)]
    buyer_cost_micro: Option<u64>,
    #[serde(default)]
    model_requested: Option<String>,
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
fn read_macos_chat_saving(source_dir: &Path, batch: &mut PreparedImportBatch) {
    let path = match crate::mac_upgrade::preferences_path(source_dir) {
        Ok(path) => path,
        Err(err) => return batch.skip_file(source_dir, err),
    };
    let data = cloak_core::storage::read_bounded_regular_file_if_present(
        &path,
        16 << 20,
        "Mac chat settings",
    );
    match data.and_then(|bytes| {
        bytes
            .as_deref()
            .map(crate::mac_upgrade::saved_chats)
            .transpose()
    }) {
        Ok(saved) => batch.chat_saving_preference = saved,
        Err(err) => batch.skip_file(&path, err),
    }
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
            "Restore this conversation from a Time Machine or device backup; the damaged file was preserved untouched.",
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
) -> Result<(PreparedImportBatch, PreparedImportExtras), LegacyImportError> {
    let conv_dir = resolve_macos_conversations_dir(source_dir);
    let mut batch = PreparedImportBatch::empty(
        LegacyStoreKind::MacOsConversations,
        original_profile,
        conv_dir.as_deref().unwrap_or(source_dir),
    );
    let mut extras = PreparedImportExtras::default();
    if let Some(dir) = &conv_dir
        && let Err(e) = reject_symlink_path(dir)
    {
        batch.skip_file(dir, e);
        return Ok((batch, extras));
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
    read_macos_chat_saving(source_dir, &mut batch);
    #[cfg(not(target_os = "macos"))]
    if !files.is_empty()
        && fs::symlink_metadata(source_dir.join("sh.regents.cloak.plist"))
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        batch.chat_saving_preference = Some(true);
    }
    if files.is_empty() {
        return Ok((batch, extras));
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
            return Ok((batch, extras));
        }
    };

    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| LegacyImportError::Source(format!("invalid ChaCha20-Poly1305 key: {e}")))?;
    let mut decoded_convs = Vec::new();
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
            Ok(conv) => decoded_convs.push(conv),
            Err((id, reason, guidance)) => {
                batch.push_unreadable(path, id, byte_len, reason, guidance);
            }
        }
    }

    let mut by_conv_turn: HashMap<(Uuid, Uuid), LegacyTurnLookup> = HashMap::new();
    let mut by_conv_latest: HashMap<Uuid, LegacyTurnLookup> = HashMap::new();
    let mut pending_links: Vec<PendingSwiftComparison> = Vec::new();
    for conv in decoded_convs {
        let conv_id = conv.id;
        let cont_local = conv.continued_from_local_id;
        let cont_turn = conv.continued_from_turn_id;
        let cont_title = conv.continued_from_title.clone();
        let draft_model = swift_base_draft_model(&conv).map(str::to_owned);
        let first_q = conv
            .turns
            .first()
            .map(|t| {
                if t.original.trim().is_empty() {
                    t.reworded.as_deref().unwrap_or("").trim()
                } else {
                    t.original.trim()
                }
            })
            .filter(|s| !s.is_empty())
            .or_else(|| {
                conv.draft
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_owned);
        let Some((snap, traces, turn_records)) = convert_swift_conversation(original_profile, conv)
        else {
            continue;
        };
        let snap_id = snap.id.clone();
        let snap_title = snap.title.clone();
        let snap_model = snap.selected_model.clone();
        for (turn_uuid, asst_msg_id, question, answer) in turn_records {
            let rec = LegacyTurnLookup {
                turn_id: upper_uuid(turn_uuid),
                title: snap_title.clone(),
                model: snap_model.clone(),
                message_id: asst_msg_id,
                question,
                answer,
            };
            by_conv_turn.insert((conv_id, turn_uuid), rec.clone());
            by_conv_latest.insert(conv_id, rec);
        }
        if !traces.is_empty() {
            extras.work_traces_by_thread.insert(snap_id.clone(), traces);
        }
        if let Some(source_local_id) = cont_local {
            pending_links.push(PendingSwiftComparison {
                thread_id: snap_id,
                source_local_id,
                source_turn_id: cont_turn,
                source_title: cont_title,
                fallback_question: first_q,
                target_model: draft_model
                    .or_else(|| (!snap_model.trim().is_empty()).then_some(snap_model.clone())),
            });
        }
        batch.snapshots.push(snap);
    }

    for link in pending_links {
        let matched = match link.source_turn_id {
            Some(tid) => by_conv_turn.get(&(link.source_local_id, tid)),
            None => by_conv_latest.get(&link.source_local_id),
        };
        let legacy_src = upper_uuid(link.source_local_id);
        let source_thread_id = deterministic_legacy_thread_id(original_profile, &legacy_src);
        let cmp = AnswerComparisonLink {
            source_thread_id,
            source_thread_title: link
                .source_title
                .or_else(|| matched.map(|m| m.title.clone())),
            source_turn_id: link
                .source_turn_id
                .map(upper_uuid)
                .or_else(|| matched.map(|m| m.turn_id.clone())),
            source_message_id: matched.map(|m| m.message_id),
            source_model: matched
                .map(|m| m.model.clone())
                .filter(|s| !s.trim().is_empty()),
            question: link
                .fallback_question
                .or_else(|| matched.map(|m| m.question.clone()))
                .filter(|s| !s.trim().is_empty()),
            local_answer: matched
                .map(|m| m.answer.clone())
                .filter(|s| !s.trim().is_empty()),
            target_model: link.target_model.filter(|s| !s.trim().is_empty()),
        };
        extras.comparisons_by_thread.insert(link.thread_id, cmp);
    }
    Ok((batch, extras))
}

#[derive(Clone)]
struct LegacyTurnLookup {
    turn_id: String,
    title: String,
    model: String,
    message_id: u64,
    question: String,
    answer: String,
}

struct PendingSwiftComparison {
    thread_id: String,
    source_local_id: Uuid,
    source_turn_id: Option<Uuid>,
    source_title: Option<String>,
    fallback_question: Option<String>,
    target_model: Option<String>,
}

fn swift_base_draft_model(conv: &SwiftConversation) -> Option<&str> {
    if conv.visa_work_key.is_some() {
        conv.visa_boundless_model.as_deref()
    } else {
        conv.continuation_model.as_deref()
    }
    .map(str::trim)
    .filter(|s| !s.is_empty())
}

fn format_legacy_step_tool(raw: &str) -> (WorkTraceStepKind, String) {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "bash" | "shell" => (WorkTraceStepKind::Nanocode, "Ran".into()),
        "read" | "read_file" => (WorkTraceStepKind::Nanocode, "Read".into()),
        "edit" | "edit_file" => (WorkTraceStepKind::Nanocode, "Edited".into()),
        "write" | "write_file" => (WorkTraceStepKind::Nanocode, "Wrote".into()),
        _ if lower.starts_with("mcp__") || lower.starts_with("mcp:") => {
            (WorkTraceStepKind::McpTool, trimmed.to_owned())
        }
        _ if lower.contains("privacy") || lower.contains("shield") => {
            (WorkTraceStepKind::Route, trimmed.to_owned())
        }
        _ if !trimmed.is_empty() => {
            let mut chars = trimmed.chars();
            let label = match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Step".into(),
            };
            (WorkTraceStepKind::Nanocode, label)
        }
        _ => (WorkTraceStepKind::Nanocode, "Step".into()),
    }
}

fn parse_legacy_step_verdict(val: Option<&str>) -> WorkTraceVerdict {
    match val.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("approved") => WorkTraceVerdict::Approved,
        Some("masked" | "scrubbed" | "redacted") => WorkTraceVerdict::Masked,
        Some("staged") => WorkTraceVerdict::Staged,
        Some("blocked" | "denied" | "error" | "failed") => WorkTraceVerdict::Blocked,
        _ => WorkTraceVerdict::Allowed,
    }
}

fn parse_legacy_steps(raw_steps: &[Value]) -> Option<WorkTraceSummary> {
    let mut steps = Vec::with_capacity(raw_steps.len());
    let mut total_elapsed = 0u64;
    for item in raw_steps {
        let raw_tool = first_field(item, &["tool", "tool_name", "toolName", "name", "action"])
            .and_then(Value::as_str)
            .unwrap_or("");
        let detail = first_field(item, &["detail", "summary"])
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let outcome = first_field(item, &["outcome", "result", "output"])
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let summary = match (detail, outcome) {
            (Some(d), Some(o)) if d != o => format!("{d} — {o}"),
            (Some(d), _) => d.to_owned(),
            (None, Some(o)) => o.to_owned(),
            (None, None) => String::new(),
        };
        if raw_tool.trim().is_empty() && summary.is_empty() {
            continue;
        }
        let (kind, tool_name) = format_legacy_step_tool(raw_tool);
        let elapsed_ms = first_field(
            item,
            &["elapsed_ms", "elapsedMs", "duration_ms", "durationMs"],
        )
        .and_then(Value::as_u64)
        .unwrap_or(0);
        total_elapsed = total_elapsed.saturating_add(elapsed_ms);
        let verdict = parse_legacy_step_verdict(
            first_field(item, &["verdict", "status"]).and_then(Value::as_str),
        );
        let redaction_count = first_field(item, &["redaction_count", "redactionCount"])
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        steps.push(WorkTraceStep {
            kind,
            tool_name,
            summary,
            elapsed_ms,
            verdict,
            redaction_count,
        });
    }
    (!steps.is_empty()).then_some(WorkTraceSummary {
        elapsed_ms: total_elapsed,
        steps,
    })
}

fn format_legacy_diem(micro: u64) -> String {
    let whole = micro / 1_000_000;
    let frac = (micro % 1_000_000) / 100;
    format!("{whole}.{frac:04} DIEM")
}

fn format_legacy_eth_gwei(gwei: u64) -> String {
    let whole = gwei / 1_000_000_000;
    let frac = (gwei % 1_000_000_000) / 1_000;
    if whole == 0 {
        format!("0.{frac:06} ETH")
    } else {
        format!("{whole}.{frac:06} ETH")
    }
}

fn build_near_proof_and_status(
    proof: Option<&SwiftNearProof>,
    sig: Option<&SwiftNearResponseSignature>,
) -> Option<(TurnNearProof, String)> {
    if proof.is_none() && sig.is_none() {
        return None;
    }
    let signer_kind = sig
        .and_then(|s| s.kind.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let signature_verified =
        sig.is_some_and(|s| s.status.eq_ignore_ascii_case("verified") && signer_kind.is_some());
    let tls_detail = proof.and_then(|p| {
        match (
            p.tls_protocol.as_deref().filter(|s| !s.trim().is_empty()),
            p.tls_key_exchange
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
        ) {
            (Some(pr), Some(kx)) => Some(format!("{pr} · {kx}")),
            (Some(pr), None) => Some(pr.to_owned()),
            (None, Some(kx)) => Some(kx.to_owned()),
            (None, None) => None,
        }
    });
    let near_proof = TurnNearProof {
        passed_at: proof
            .and_then(|p| p.passed_at)
            .map(|d| d.timestamp().max(0) as u64)
            .unwrap_or(0),
        model_servers: proof.map_or(0, |p| p.model_servers),
        gpus: proof.map_or(0, |p| p.gpus),
        model_key: proof
            .and_then(|p| p.model_key.as_deref())
            .unwrap_or_default()
            .to_owned(),
        gateway_tls_key_sha256: proof
            .and_then(|p| p.gateway_tls_key_sha256.as_deref())
            .unwrap_or_default()
            .to_owned(),
        hybrid_pqc: proof
            .and_then(|p| p.tls_key_exchange.as_deref())
            .is_some_and(|k| k.to_ascii_uppercase().contains("MLKEM")),
        signature_verified,
        signer_kind: signer_kind.clone(),
        signing_algo: sig.and_then(|s| s.signing_algo.clone()),
        signing_address: sig.and_then(|s| s.signing_address.clone()),
        request_hash: sig.and_then(|s| s.request_hash.clone()),
        response_hash: sig.and_then(|s| s.response_hash.clone()),
        signature_detail: sig
            .and_then(|s| s.detail.clone())
            .filter(|s| !s.trim().is_empty())
            .or(tls_detail),
    };
    let status = if signature_verified {
        match signer_kind.as_deref() {
            Some("provider_tee") => "Model TEE signed".to_owned(),
            Some("gateway") => "Gateway signed".to_owned(),
            _ => "Response signed".to_owned(),
        }
    } else if sig.is_some() {
        "Signature unavailable".to_owned()
    } else {
        "TEE attestation recorded".to_owned()
    };
    Some((near_proof, status))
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

    fn push_message_with_status(
        &mut self,
        role: &str,
        content: &str,
        citations: Vec<String>,
        completion_status: Option<MessageCompletionStatus>,
    ) -> u64 {
        let id = self.messages.len() as u64 + 1;
        self.messages.push(WorkspaceMessage {
            id,
            role: role.into(),
            content: content.into(),
            mode: self.mode,
            citations,
            streaming: false,
            created_at: self.updated_at.clone(),
            completion_status,
        });
        id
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
    } else if conv.token == Some(true) || swift_base_draft_model(conv).is_some() {
        let raw_provider = match conv.token_provider.as_deref() {
            Some(name) if !name.is_empty() => name,
            _ if conv.surplus.is_some() => "surplus",
            _ if conv.venice.is_some() => "venice",
            _ => conv
                .turns
                .iter()
                .rev()
                .find_map(|t| t.cloud_provider_id.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or("boundless"),
        };
        let provider = if raw_provider == "boundless" {
            let net = conv
                .turns
                .iter()
                .rev()
                .find_map(|t| t.boundless_network.as_deref())
                .map(str::trim);
            match net {
                Some(n) if n.eq_ignore_ascii_case("base") => "boundless_x402",
                Some(n) if n.eq_ignore_ascii_case("tempo") => "tempo",
                _ if swift_base_draft_model(conv).is_some() => "boundless_x402",
                _ => "tempo",
            }
        } else {
            raw_provider
        };
        let model = conv
            .turns
            .iter()
            .rev()
            .find_map(|t| {
                t.handoff_model
                    .as_deref()
                    .or(t.cloud_model_id.as_deref())
                    .or_else(|| {
                        t.surplus_receipt
                            .as_ref()
                            .and_then(|s| s.model_requested.as_deref())
                    })
                    .filter(|s| !s.trim().is_empty())
            })
            .or_else(|| swift_base_draft_model(conv))
            .unwrap_or(provider);
        (provider, model, true, "Private cloud")
    } else if conv.llama == Some(true) {
        ("local", "Local model", false, "Local only")
    } else {
        ("zkapi", "zkAPI", true, "Anonymous cloud")
    }
}

fn build_swift_turn_receipt(
    snap: &ImportedThreadSnapshot,
    turn: &SwiftTurn,
    turn_id: String,
    turn_ts: String,
    default_model: &str,
    privacy: &str,
) -> Option<TurnReceipt> {
    let usage = turn.cloud_usage.as_ref();
    let surplus = turn.surplus_receipt.as_ref();
    let near = build_near_proof_and_status(turn.near_proof.as_ref(), turn.near_signature.as_ref());
    if turn.tokens.is_none() && usage.is_none() && surplus.is_none() && near.is_none() {
        return None;
    }
    let in_tok = turn
        .tokens
        .as_ref()
        .map(|t| t.input)
        .or_else(|| usage.and_then(|u| u.prompt_tokens));
    let out_tok = turn
        .tokens
        .as_ref()
        .map(|t| t.output)
        .or_else(|| usage.and_then(|u| u.completion_tokens));
    let usage_unresolved = usage.is_some_and(|u| {
        u.status
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("unresolved"))
            || u.cost_source
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("unknown"))
    });
    let usage_estimated = usage.is_some_and(|u| {
        u.cost_source
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("estimated"))
            || u.status
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("estimated"))
    });
    let paid_non_usd = usage.is_some_and(|u| {
        u.diem_credits_micro_usd.unwrap_or(0) > 0 || u.eth_spent_gwei.unwrap_or(0) > 0
    });
    let cost_micros = surplus.and_then(|s| s.buyer_cost_micro).or_else(|| {
        if usage_unresolved {
            None
        } else {
            usage.and_then(|u| {
                u.usd_credits_micro_usd.filter(|&v| v > 0).or_else(|| {
                    (!paid_non_usd)
                        .then_some(u.compute_value_micro_usd)
                        .flatten()
                })
            })
        }
    });
    let usage_kind = if usage_estimated {
        UsageKind::Estimated
    } else if in_tok.is_some() || out_tok.is_some() || cost_micros.is_some() {
        UsageKind::Observed
    } else {
        UsageKind::Unavailable
    };

    let mut parts: Vec<String> = Vec::new();
    let near_proof = if let Some((proof, status)) = near {
        parts.push(status);
        Some(proof)
    } else {
        None
    };
    if surplus.and_then(|s| s.buyer_cost_micro).is_some() {
        parts.push("Settled".into());
    } else if let Some(u) = usage {
        if usage_unresolved {
            let note = u.note.as_deref().map(str::trim).filter(|s| !s.is_empty());
            parts.push(note.unwrap_or("Cost unknown").to_owned());
        } else if usage_estimated {
            parts.push("Estimated cost".into());
        } else if cost_micros.is_some() {
            parts.push("Reported cost".into());
        }
        if let Some(diem) = u.diem_credits_micro_usd.filter(|&v| v > 0) {
            parts.push(format_legacy_diem(diem));
        }
        if let Some(gwei) = u.eth_spent_gwei.filter(|&v| v > 0) {
            parts.push(format_legacy_eth_gwei(gwei));
        }
        if parts.is_empty()
            && let Some(note) = u.note.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            parts.push(note.to_owned());
        }
    }
    if parts.is_empty() {
        parts.push("Imported from macOS chat".into());
    }

    let requested_model = surplus
        .and_then(|s| s.model_requested.as_deref())
        .or(turn.cloud_model_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let observed_model = turn
        .handoff_model
        .as_deref()
        .or_else(|| surplus.and_then(|s| s.served_by.as_deref()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let answering_model = observed_model
        .clone()
        .or_else(|| requested_model.clone())
        .unwrap_or_else(|| default_model.to_owned());
    let served_host = surplus
        .and_then(|s| s.provider_family.as_deref())
        .or_else(|| usage.and_then(|u| u.rail_label.as_deref()))
        .or(turn.cloud_provider_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(TurnReceipt {
        turn_id,
        timestamp: turn_ts,
        route_id: snap.selected_route_id.clone(),
        answering_model,
        requested_model,
        observed_model,
        served_host,
        privacy_label: privacy.into(),
        usage_kind,
        input_tokens: in_tok,
        output_tokens: out_tok,
        cost_micros,
        verification_status: parts.join(" · "),
        near_proof,
    })
}

type ConvertedSwiftConversation = (
    ImportedThreadSnapshot,
    BTreeMap<u64, WorkTraceSummary>,
    Vec<(Uuid, u64, String, String)>,
);

fn convert_swift_conversation(
    original_profile: &str,
    conv: SwiftConversation,
) -> Option<ConvertedSwiftConversation> {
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
    if conv
        .turns
        .iter()
        .any(|t| t.steps.as_ref().is_some_and(|s| !s.is_empty()))
    {
        snap.mode = ChatMode::Agent;
    }
    let (route, model, is_cloud, privacy) = swift_route(&conv);
    snap.selected_route_id = route.into();
    snap.selected_model = model.into();
    snap.exclude_personal_context =
        conv.omit_local_context == Some(true) || conv.taskmarket_title.is_some();

    let mut work_traces = BTreeMap::new();
    let mut turn_records = Vec::new();
    for turn in &conv.turns {
        let turn_ts = turn
            .answered_at
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| snap.updated_at.clone());
        let prompt = if turn.original.is_empty() {
            turn.reworded.as_deref().unwrap_or_default()
        } else {
            turn.original.as_str()
        };
        if turn.handoff_assistant_only != Some(true) && !prompt.is_empty() {
            snap.push_message_with_status("user", prompt, Vec::new(), None);
        }
        let trace = turn.steps.as_deref().and_then(parse_legacy_steps);
        let asst_id = if let Some(answer) = &turn.answer {
            snap.updated_at.clone_from(&turn_ts);
            let mid = snap.push_message_with_status("assistant", answer, Vec::new(), None);
            if !answer.trim().is_empty() {
                turn_records.push((turn.id, mid, prompt.to_owned(), answer.clone()));
            }
            Some(mid)
        } else if let Some(partial) = turn
            .interrupted_answer
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            snap.updated_at.clone_from(&turn_ts);
            Some(snap.push_message_with_status(
                "assistant",
                partial,
                Vec::new(),
                Some(MessageCompletionStatus::Interrupted),
            ))
        } else if trace.is_some() {
            snap.updated_at.clone_from(&turn_ts);
            Some(snap.push_message_with_status(
                "assistant",
                "(No final answer recorded)",
                Vec::new(),
                Some(MessageCompletionStatus::Stopped),
            ))
        } else {
            None
        };
        if let (Some(mid), Some(tr)) = (asst_id, trace) {
            snap.mode = ChatMode::Agent;
            work_traces.insert(mid, tr);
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
        let receipt_turn_id = asst_id
            .map(|mid| format!("turn-{mid}"))
            .unwrap_or_else(|| upper_uuid(turn.id));
        if let Some(receipt) =
            build_swift_turn_receipt(&snap, turn, receipt_turn_id, turn_ts, model, privacy)
        {
            if let Some(c) = receipt.cost_micros {
                snap.estimated_cost_micros = snap.estimated_cost_micros.saturating_add(c);
            }
            snap.turn_receipts.push(receipt);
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
        .map(|done| (done, work_traces, turn_records))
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
) -> Result<(PreparedImportBatch, PreparedImportExtras), LegacyImportError> {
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
    let mut extras = PreparedImportExtras::default();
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
                return Ok((batch, extras));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if suffix.is_empty() {
                    return Ok((batch, extras));
                }
            }
            Err(e) => {
                batch.skip_file(path, e);
                return Ok((batch, extras));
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
            return Ok((batch, extras));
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
                "Verify this is a Cloak 0.11.x chat-history.sqlite3 file. The original was left untouched.",
            );
            return Ok((batch, extras));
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
        return Ok((batch, extras));
    }

    let mut latest_by_thread: HashMap<String, (String, String, u64, String, String)> =
        HashMap::new();
    let mut pending_links: Vec<(String, LegacyContinuedFrom, Option<String>, Option<String>)> =
        Vec::new();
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
            Ok(msgs) => {
                if let Some((snap, traces)) = convert_winlinux_chat(
                    original_profile,
                    &chat_id,
                    created_raw,
                    continued_from,
                    msgs,
                ) {
                    if let Some(asst) = snap
                        .messages
                        .iter()
                        .rev()
                        .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
                    {
                        let q = snap
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.id < asst.id && m.role == "user")
                            .map(|m| m.content.clone())
                            .unwrap_or_default();
                        latest_by_thread.insert(
                            snap.id.clone(),
                            (
                                snap.title.clone(),
                                snap.selected_model.clone(),
                                asst.id,
                                q,
                                asst.content.clone(),
                            ),
                        );
                    }
                    if !traces.is_empty() {
                        extras.work_traces_by_thread.insert(snap.id.clone(), traces);
                    }
                    if let Some(cf) = snap.continued_from.clone() {
                        let first_q = snap
                            .messages
                            .iter()
                            .find(|m| m.role == "user" && !m.content.trim().is_empty())
                            .map(|m| m.content.clone());
                        let target = (!snap.selected_model.trim().is_empty())
                            .then(|| snap.selected_model.clone());
                        pending_links.push((snap.id.clone(), cf, first_q, target));
                    }
                    batch.snapshots.push(snap);
                }
            }
            Err(reason) => batch.push_unreadable(
                db_path.clone(),
                chat_id,
                entry_bytes,
                reason,
                SQLITE_KEY_GUIDANCE,
            ),
        }
    }
    for (tid, cf, first_q, target_model) in pending_links {
        let matched = latest_by_thread.get(&cf.deterministic_thread_id);
        let cmp = AnswerComparisonLink {
            source_thread_id: cf.deterministic_thread_id,
            source_thread_title: (!cf.title.trim().is_empty())
                .then_some(cf.title)
                .or_else(|| matched.map(|m| m.0.clone())),
            source_turn_id: None,
            source_message_id: matched.map(|m| m.2),
            source_model: matched
                .map(|m| m.1.clone())
                .filter(|s| !s.trim().is_empty()),
            question: first_q
                .or_else(|| matched.map(|m| m.3.clone()))
                .filter(|s| !s.trim().is_empty()),
            local_answer: matched
                .map(|m| m.4.clone())
                .filter(|s| !s.trim().is_empty()),
            target_model,
        };
        extras.comparisons_by_thread.insert(tid, cmp);
    }
    Ok((batch, extras))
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
) -> Option<(ImportedThreadSnapshot, BTreeMap<u64, WorkTraceSummary>)> {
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
    let mut work_traces = BTreeMap::new();

    for v in &raw_messages {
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
        let trace = v["steps"].as_array().and_then(|s| parse_legacy_steps(s));
        let (msg_text, msg_status) = if role == "assistant" && text.is_empty() && trace.is_some() {
            (
                "(No final answer recorded)",
                Some(MessageCompletionStatus::Stopped),
            )
        } else {
            (text, None)
        };
        let msg_id = snap.push_message_with_status(role, msg_text, citations, msg_status);
        if role == "assistant"
            && let Some(tr) = trace
        {
            snap.mode = ChatMode::Agent;
            work_traces.insert(msg_id, tr);
        }

        let in_tok = v.pointer("/tokens/input").and_then(Value::as_u64);
        let out_tok = v.pointer("/tokens/output").and_then(Value::as_u64);
        let cost = first_field(v, &["costMicroUsd", "cost_micros"]).and_then(Value::as_u64);
        let near_proof_raw = first_field(v, &["nearProof", "near_proof"])
            .and_then(|x| serde_json::from_value::<SwiftNearProof>(x.clone()).ok());
        let near_sig_raw = first_field(v, &["nearSignature", "near_signature"])
            .and_then(|x| serde_json::from_value::<SwiftNearResponseSignature>(x.clone()).ok());
        let near = build_near_proof_and_status(near_proof_raw.as_ref(), near_sig_raw.as_ref());
        if let Some(c) = cost {
            snap.estimated_cost_micros = snap.estimated_cost_micros.saturating_add(c);
        }
        if role == "assistant"
            && (in_tok.is_some() || out_tok.is_some() || cost.is_some() || near.is_some())
        {
            let answering = if snap.selected_model.is_empty() {
                snap.selected_route_id.clone()
            } else {
                snap.selected_model.clone()
            };
            let usage_kind = match first_field(v, &["usageKind", "costSource", "cost_source"])
                .and_then(Value::as_str)
                .map(|s| s.to_ascii_lowercase())
                .as_deref()
            {
                Some("estimated") => UsageKind::Estimated,
                Some("unavailable" | "unknown") => UsageKind::Unavailable,
                _ if in_tok.is_some() || out_tok.is_some() || cost.is_some() => UsageKind::Observed,
                _ => UsageKind::Unavailable,
            };
            let explicit_status = first_field(v, &["verificationStatus", "verification_status"])
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let (near_proof, status) = match near {
                Some((p, s)) => (Some(p), explicit_status.unwrap_or(s)),
                None => (
                    None,
                    explicit_status.unwrap_or_else(|| "Imported from previous chat".into()),
                ),
            };
            let privacy = winlinux_route_privacy_label(&snap.selected_route_id);
            snap.turn_receipts.push(TurnReceipt {
                turn_id: format!("turn-{msg_id}"),
                timestamp: snap.updated_at.clone(),
                route_id: snap.selected_route_id.clone(),
                answering_model: answering,
                requested_model: first_field(v, &["requestedModel", "requested_model"])
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                observed_model: first_field(v, &["observedModel", "observed_model"])
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                served_host: first_field(v, &["servedHost", "served_host"])
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                privacy_label: privacy.into(),
                usage_kind,
                input_tokens: in_tok,
                output_tokens: out_tok,
                cost_micros: cost,
                verification_status: status,
                near_proof,
            });
        }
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
        .map(|done| (done, work_traces))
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
