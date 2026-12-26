//! Milestone 1 saved-conversation service contract (`Protocol Rev 1.1`).
//!
//! All commands take an explicit `thread_id` (zero implicit active-thread fallback). Drafts,
//! ordered `WaitingItem` queues, `content_rev`/`draft_rev`/`latest_snapshot_seq`/
//! `acked_snapshot_seq` counters, and recent `req_id` idempotency entries persist per thread in an
//! AEAD-encrypted `<safe_id>.draft.sealed` sidecar via `HostGateStore` so `O(1)` draft saves never
//! reseal the full `.gatestore.sealed` transcript blob. Unsaved or paranoid-mode threads spill
//! zero bytes to disk.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use uuid::Uuid;

use super::gate_store::{GateSessionRetention, HostGateStore};
use super::project_commit::{ProjectCommit, ReviewState};
use super::{
    AgentRunState, ChatAttachment, ChatGuard, ChatMode, ConversationThread, GateRecordKind,
    LocalModelChoice, MessageCompletionStatus, PersistedAttachmentRecord, RouteLock, TurnNearProof,
    TurnSubmissionOutcome, WorkspaceAgentSnapshot, WorkspaceAgentState, WorkspaceMessage,
    finish_ws_update, new_empty_thread, reconstruct_thread_from_records, sha256_hex, short_now,
    validate_agent_attachments,
};
use crate::domains::types::{SaveAckScope, ServiceError, ThreadSaveAck};
use crate::service::{
    DesktopService, ServiceInner, broadcast_save_ack, broadcast_workspace_update,
};

pub(crate) const DRAFT_SIDECAR_SUFFIX: &str = "draft";
const MAX_ACCEPTED_TURNS_PER_THREAD: usize = 64;
const MAX_NOT_SENT_RUN_GENS: usize = 16;
const STREAM_CHECKPOINT_INTERVAL: Duration = Duration::from_millis(1_500);

/// Terminal classification passed by runtime callbacks into [`on_run_terminal_locked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunTerminalKind {
    Completed { transcript_persisted_ok: bool },
    PreservePartial,
    NotSent,
}

/// Snapshot of a waiting item currently being dispatched so `NotSent` can restore it into its
/// anchored position without clobbering the user's independent draft or concurrent queue edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingWaitingSend {
    pub item: WaitingItem,
    pub original_index: usize,
    pub prev_item_id: Option<String>,
    pub next_item_id: Option<String>,
    pub req_id: String,
    pub consumed_from_queue: bool,
}

/// One persisted waiting question/follow-up item queued against a specific thread.
/// Carries its own monotonic `rev` for atomic CAS edits/removals/sends across windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingItem {
    pub id: String,
    pub rev: u64,
    pub text: String,
    pub created_at: String,
}

/// Returned when a draft CAS edit/queue/start-turn observes a newer `draft_rev`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftConflict {
    pub current_rev: u64,
    pub current_text: String,
}

/// Returned when a waiting-item CAS edit/remove/send observes a newer `rev` or missing item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingItemConflict {
    pub current: Option<WaitingItem>,
}

/// Explicit recovery choice when deleting a thread that still has unresolved file operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteThreadAction {
    KeepRecoveryRecord,
    DiscardRecoveryRecord,
}

/// Deletion policy binding the recovery choice to the exact operation IDs the user reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteThreadPolicy {
    pub reviewed_op_ids: Vec<String>,
    pub action: DeleteThreadAction,
}

impl Default for DeleteThreadPolicy {
    fn default() -> Self {
        Self {
            reviewed_op_ids: Vec::new(),
            action: DeleteThreadAction::KeepRecoveryRecord,
        }
    }
}

/// Target `(thread_id, target_snapshot_seq)` requested during two-phase voluntary Quit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlushSaveTarget {
    pub thread_id: String,
    pub target_snapshot_seq: u64,
}

/// Per-thread result returned by [`DesktopService::chat_flush_pending_saves`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlushSaveResult {
    pub thread_id: String,
    pub target_snapshot_seq: u64,
    pub acked_snapshot_seq: u64,
    pub latest_snapshot_seq: u64,
    pub ok: bool,
    pub error: Option<String>,
}

/// Minimal recovery record retained outside the conversation lifecycle when a user deletes a
/// thread with `DeleteThreadAction::KeepRecoveryRecord` (never reassigned to another thread).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrphanedRecoveryRecord {
    pub operation_id: String,
    pub thread_id: String,
    pub patch_id: String,
    pub undo: bool,
    pub file_count: usize,
    pub summary: String,
}

impl OrphanedRecoveryRecord {
    pub(crate) fn from_commit(commit: &ProjectCommit, reconciled: &ReviewState) -> Self {
        let kind = if commit.undo { "undo" } else { "apply" };
        let summary = reconciled.uncertain_summary().unwrap_or_else(|| {
            format!(
                "Interrupted {kind} affecting {} file(s).",
                commit.changes.len()
            )
        });
        Self {
            operation_id: commit.operation.clone(),
            thread_id: commit.thread_id.clone(),
            patch_id: commit.patch_id.clone(),
            undo: commit.undo,
            file_count: commit.changes.len(),
            summary,
        }
    }
}

/// Authoritative per-thread view for Milestone 1 saved-conversation UI surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedThreadView {
    pub scope: SaveAckScope,
    pub thread: Arc<ConversationThread>,
    pub content_rev: u64,
    pub draft_rev: u64,
    pub stream_seq: u64,
    pub latest_snapshot_seq: u64,
    pub acked_snapshot_seq: u64,
    pub last_save_error: Option<String>,
    pub draft_unavailable: bool,
    pub draft: String,
    pub waiting_items: Vec<WaitingItem>,
    pub active_run_id: Option<String>,
    pub active_turn_id: Option<u64>,
    pub active_run_gen: u64,
    pub unresolved_op_ids: Vec<String>,
    pub has_pending_save: bool,
    pub tool_review: Option<String>,
    attachment_budget: Result<Option<usize>, &'static str>,
}

impl SavedThreadView {
    /// Include keystrokes still in the editor, even before the next draft save.
    pub fn attachment_issue(&self, prompt: &str) -> Option<&'static str> {
        self.attachment_budget
            .and_then(|limit| super::check_attachment_prompt(limit, prompt.trim()))
            .err()
    }
}

/// Result of [`DesktopService::chat_start_turn`] or [`DesktopService::chat_send_waiting_item`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartTurnResult {
    pub thread_id: String,
    pub run_id: String,
    pub turn_id: u64,
    pub run_gen: u64,
    pub deduplicated: bool,
    pub thread: SavedThreadView,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EditDraftError {
    #[error("conversation thread not found")]
    NotFound,
    #[error("draft changed concurrently (current rev {})", .0.current_rev)]
    DraftConflict(DraftConflict),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum QueueDraftError {
    #[error("Conversation or attachments unavailable. Unlock Cloak and check your files.")]
    NotFound,
    #[error("draft changed concurrently (current rev {})", .0.current_rev)]
    DraftConflict(DraftConflict),
    #[error("draft is empty")]
    EmptyDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WaitingItemError {
    #[error("conversation thread not found")]
    NotFound,
    #[error("waiting question is empty")]
    EmptyText,
    #[error("waiting question changed concurrently or was removed")]
    Conflict(WaitingItemConflict),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeleteThreadError {
    #[error("conversation thread not found")]
    NotFound,
    #[error("conversation has unreviewed file recovery operations")]
    UnreviewedOperations { op_ids: Vec<String> },
    #[error("storage error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StartTurnError {
    #[error("conversation thread not found")]
    NotFound,
    #[error("draft changed concurrently (current rev {})", .0.current_rev)]
    DraftConflict(DraftConflict),
    #[error("waiting question changed concurrently or was removed")]
    WaitingConflict(WaitingItemConflict),
    #[error("message is empty")]
    EmptyPrompt,
    #[error("a turn is already in progress on this conversation")]
    Busy,
    #[error("cloud disclosure approval required: {0}")]
    AwaitingDisclosure(String),
    #[error("{0}")]
    Rejected(String),
    #[error("storage error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AcceptedTurnRecord {
    pub req_id: String,
    pub run_id: String,
    pub turn_id: u64,
    pub run_gen: u64,
}

/// Active or interrupted turn sealed inside `gate_store/<safe_id>.draft.sealed` so mid-stream
/// checkpoints stay `O(1)` (without resealing `.gatestore.sealed`) and survive `SIGKILL`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedPartialTurn {
    pub run_gen: u64,
    pub user_msg_id: u64,
    pub user_text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user_created_at: String,
    pub asst_msg_id: u64,
    pub asst_text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asst_created_at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<String>,
    pub mode: ChatMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<RouteLock>,
    pub stream_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_status: Option<MessageCompletionStatus>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub completed: bool,
}

/// Monotonic stream-checkpoint timestamp ignored by structural thread equality.
#[derive(Debug, Clone, Default)]
pub(crate) struct StreamCheckpoint(pub Option<Instant>);

impl PartialEq for StreamCheckpoint {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for StreamCheckpoint {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolStep {
    run_gen: u64,
    #[serde(default)]
    user_msg_id: u64,
    call_id: String,
    name: String,
    result: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SentFile {
    id: String,
    name: String,
}

impl ToolStep {
    fn review(&self) -> String {
        let outcome = if self.result.is_some() {
            "Result received"
        } else {
            "Outcome unknown"
        };
        format!("{} · {outcome}", self.name)
    }
}

fn basename(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

impl ConversationThread {
    pub fn earlier_tool_review(&self, message_id: u64) -> Option<String> {
        self.save
            .tool_steps
            .iter()
            .rev()
            .find(|step| {
                step.user_msg_id == message_id && step.run_gen != self.active_run_generation
            })
            .map(ToolStep::review)
    }

    pub fn sent_attachment_names(&self, message_id: u64) -> Vec<String> {
        self.save
            .sent_files
            .get(&message_id)
            .into_iter()
            .flatten()
            .map(|f| f.name.clone())
            .collect()
    }

    pub fn waiting_attachment_names(&self, item_id: &str) -> Vec<String> {
        self.save
            .waiting_item_attachments
            .get(item_id)
            .into_iter()
            .flatten()
            .map(|f| basename(&f.name))
            .collect()
    }
}

/// Wire DTO sealed in `gate_store/<safe_id>.draft.sealed` (preserves exact Rev 1.1 JSON format).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DraftSidecar {
    pub thread_id: String,
    pub title: String,
    pub saved: bool,
    pub content_rev: u64,
    pub draft_rev: u64,
    pub stream_seq: u64,
    pub latest_snapshot_seq: u64,
    pub acked_snapshot_seq: u64,
    pub draft: String,
    pub waiting_items: Vec<WaitingItem>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub waiting_item_attachments: BTreeMap<String, Vec<PersistedAttachmentRecord>>,
    // None on older records. An explicit empty list supersedes chips in an older snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) attachments: Option<Vec<PersistedAttachmentRecord>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) sent_files: BTreeMap<u64, Vec<SentFile>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tool_steps: Vec<ToolStep>,
    pub accepted_turns: Vec<AcceptedTurnRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial_turn: Option<PersistedPartialTurn>,
    pub last_save_error: Option<String>,
}

fn make_save_ack(
    scope: SaveAckScope,
    snapshot_seq: u64,
    content_rev: u64,
    draft_rev: u64,
    error: Option<String>,
) -> ThreadSaveAck {
    ThreadSaveAck {
        scope,
        snapshot_seq,
        content_rev,
        draft_rev,
        ok: error.is_none(),
        error,
    }
}

impl DraftSidecar {
    fn from_thread(t: &ConversationThread) -> Self {
        let s = &t.save;
        Self {
            thread_id: t.id.clone(),
            title: t.title.clone(),
            saved: t.saved,
            content_rev: s.content_rev,
            draft_rev: s.draft_rev,
            stream_seq: s.stream_seq,
            latest_snapshot_seq: s.latest_snapshot_seq,
            acked_snapshot_seq: s.latest_snapshot_seq,
            draft: t.draft.clone(),
            waiting_items: s.waiting_items.clone(),
            waiting_item_attachments: s.waiting_item_attachments.clone(),
            attachments: Some(
                t.attachments
                    .iter()
                    .map(PersistedAttachmentRecord::from_chat_attachment)
                    .collect(),
            ),
            sent_files: s.sent_files.clone(),
            tool_steps: s.tool_steps.clone(),
            accepted_turns: s.accepted_turns.clone(),
            partial_turn: s.partial_turn.clone(),
            last_save_error: None,
        }
    }

    fn has_persistable_state(&self, has_messages: bool) -> bool {
        has_messages
            || !self.draft.is_empty()
            || self
                .attachments
                .as_ref()
                .is_some_and(|files| !files.is_empty())
            || !self.waiting_items.is_empty()
            || !self.accepted_turns.is_empty()
            || self.partial_turn.is_some()
            || (!self.title.is_empty() && self.title != "New conversation")
    }

    fn into_meta(self) -> SavedChatThreadMeta {
        SavedChatThreadMeta {
            content_rev: self.content_rev,
            draft_rev: self.draft_rev,
            stream_seq: self.stream_seq,
            latest_snapshot_seq: self.latest_snapshot_seq,
            acked_snapshot_seq: self.latest_snapshot_seq,
            waiting_items: self.waiting_items,
            waiting_item_attachments: self.waiting_item_attachments,
            sent_files: self.sent_files,
            tool_steps: self.tool_steps,
            accepted_turns: self.accepted_turns,
            partial_turn: self.partial_turn,
            ..SavedChatThreadMeta::default()
        }
    }
}

/// Unified per-thread revision, waiting-queue, partial-turn, and save-ack state owned directly
/// inside [`ConversationThread`] (single source of truth; no parallel side-map).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SavedChatThreadMeta {
    pub content_rev: u64,
    pub draft_rev: u64,
    pub stream_seq: u64,
    pub latest_snapshot_seq: u64,
    pub acked_snapshot_seq: u64,
    pub waiting_items: Vec<WaitingItem>,
    pub waiting_item_attachments: BTreeMap<String, Vec<PersistedAttachmentRecord>>,
    pub(crate) sent_files: BTreeMap<u64, Vec<SentFile>>,
    pub(crate) tool_steps: Vec<ToolStep>,
    pub accepted_turns: Vec<AcceptedTurnRecord>,
    pub partial_turn: Option<PersistedPartialTurn>,
    pub last_save_error: Option<String>,
    pub active_run_id: Option<String>,
    pub active_turn_id: Option<u64>,
    pub active_run_gen: u64,
    pub last_stream_checkpoint_at: StreamCheckpoint,
    pub last_stream_update: StreamCheckpoint,
    pub in_flight_turn: Option<SavedTurn>,
    pub in_flight_waiting_send: Option<PendingWaitingSend>,
    pub pending_waiting_sends: BTreeMap<u64, PendingWaitingSend>,
    pub not_sent_run_gens: BTreeSet<u64>,
    pub in_flight_draft: Option<String>,
    /// A failed user request. The saved flag still describes the last successful write.
    pub pending_retention: Option<GateSessionRetention>,
}

impl SavedChatThreadMeta {
    pub(super) fn stream_checkpoint_due(&self) -> bool {
        // Use the same frame time before and after taking the partial snapshot,
        // so a slow copy cannot switch the checkpoint to a synchronous write.
        let frame = self.last_stream_update.0.unwrap_or_else(Instant::now);
        self.last_stream_checkpoint_at
            .0
            .is_none_or(|at| frame.saturating_duration_since(at) >= STREAM_CHECKPOINT_INTERVAL)
    }

    // Keep every token in memory. The terminal event publishes the final text immediately.
    pub(super) fn take_stream_update(&mut self) -> bool {
        if self
            .last_stream_update
            .0
            .is_some_and(|at| at.elapsed() < Duration::from_millis(33))
        {
            return false;
        }
        self.last_stream_update = StreamCheckpoint(Some(Instant::now()));
        true
    }

    pub(crate) fn has_tool_attempt(&self, run_gen: u64) -> bool {
        self.tool_steps.iter().any(|step| step.run_gen == run_gen)
    }

    pub(crate) fn push_waiting(&mut self, id: String, text: String, files: &[ChatAttachment]) {
        if !files.is_empty() {
            let records = files
                .iter()
                .map(PersistedAttachmentRecord::from_chat_attachment)
                .collect();
            self.waiting_item_attachments.insert(id.clone(), records);
        }
        self.waiting_items.push(WaitingItem {
            id,
            rev: 1,
            text,
            created_at: Utc::now().to_rfc3339(),
        });
    }

    fn check_draft(&self, expected: u64, current_draft: &str) -> Result<(), DraftConflict> {
        if self.draft_rev == expected {
            return Ok(());
        }
        Err(DraftConflict {
            current_rev: self.draft_rev,
            current_text: current_draft.to_owned(),
        })
    }

    fn waiting_index(&self, id: &str, expected: u64) -> Result<usize, WaitingItemConflict> {
        let index = self.waiting_items.iter().position(|item| item.id == id);
        match index {
            Some(index) if self.waiting_items[index].rev == expected => Ok(index),
            _ => Err(WaitingItemConflict {
                current: index.map(|index| self.waiting_items[index].clone()),
            }),
        }
    }

    pub(crate) fn content_changed(&mut self) {
        self.content_rev = self.content_rev.saturating_add(1);
        self.latest_snapshot_seq = self.latest_snapshot_seq.saturating_add(1);
    }

    fn draft_changed(&mut self) {
        self.draft_rev = self.draft_rev.saturating_add(1);
        self.content_changed();
    }

    pub(crate) fn clear_active_run(&mut self) {
        self.active_run_id = None;
        self.active_turn_id = None;
    }

    /// Cleans up run tracking when a halt/teardown completes synchronously with no live task left
    /// to deliver [`on_run_terminal_locked`].
    pub(crate) fn clear_orphaned_run_state(&mut self) {
        self.clear_active_run();
        for (_, pending) in std::mem::take(&mut self.pending_waiting_sends) {
            if pending.consumed_from_queue {
                self.waiting_item_attachments.remove(&pending.item.id);
            }
        }
        if self.in_flight_turn.is_none() {
            self.in_flight_draft = None;
        }
    }

    fn save_ack(&self, scope: SaveAckScope, error: Option<String>) -> ThreadSaveAck {
        make_save_ack(
            scope,
            self.latest_snapshot_seq,
            self.content_rev,
            self.draft_rev,
            error,
        )
    }

    fn clear_dispatch_tracking(&mut self) {
        self.clear_active_run();
        self.in_flight_turn = None;
        self.in_flight_waiting_send = None;
        self.pending_waiting_sends.clear();
        self.in_flight_draft = None;
    }

    fn acknowledge_latest(&mut self) {
        self.acked_snapshot_seq = self.latest_snapshot_seq;
        self.last_save_error = None;
    }

    /// Applies `ack` only when `ack.scope == *expected_scope`.
    /// An older successful ack (e.g. `41`) advances `acked_snapshot_seq` monotonically but never
    /// clears a newer failure or marks `latest_snapshot_seq` (e.g. `43`) complete.
    pub fn apply_save_ack(&mut self, ack: &ThreadSaveAck, expected_scope: &SaveAckScope) -> bool {
        if ack.scope != *expected_scope
            || ack.snapshot_seq > self.latest_snapshot_seq
            || (ack.snapshot_seq == self.latest_snapshot_seq
                && (ack.content_rev != self.content_rev || ack.draft_rev != self.draft_rev))
        {
            return false;
        }
        if ack.ok {
            self.acked_snapshot_seq = self.acked_snapshot_seq.max(ack.snapshot_seq);
            if ack.snapshot_seq == self.latest_snapshot_seq {
                self.last_save_error = None;
            }
        } else if ack.snapshot_seq == self.latest_snapshot_seq {
            self.last_save_error = ack.error.clone().or_else(|| Some("Save failed.".into()));
        }
        true
    }

    pub(crate) fn find_accepted_turn(&self, req_id: &str) -> Option<&AcceptedTurnRecord> {
        self.accepted_turns
            .iter()
            .rfind(|turn| turn.req_id == req_id)
    }

    pub(crate) fn record_accepted_turn(&mut self, record: AcceptedTurnRecord) {
        self.accepted_turns.retain(|r| r.req_id != record.req_id);
        self.accepted_turns.push(record);
        if self.accepted_turns.len() > MAX_ACCEPTED_TURNS_PER_THREAD {
            let overflow = self.accepted_turns.len() - MAX_ACCEPTED_TURNS_PER_THREAD;
            self.accepted_turns.drain(0..overflow);
        }
    }
}

fn record_not_sent_run_gen(set: &mut BTreeSet<u64>, run_gen: u64) {
    set.insert(run_gen);
    while set.len() > MAX_NOT_SENT_RUN_GENS {
        set.pop_first();
    }
}

fn restore_waiting_item_anchored(
    items: &mut Vec<WaitingItem>,
    pending: PendingWaitingSend,
) -> bool {
    let position = |id: &str| items.iter().position(|item| item.id == id);
    if !pending.consumed_from_queue || position(&pending.item.id).is_some() {
        return false;
    }
    let index = pending
        .prev_item_id
        .as_deref()
        .and_then(position)
        .map(|index| index + 1)
        .or_else(|| pending.next_item_id.as_deref().and_then(position))
        .unwrap_or_else(|| pending.original_index.min(items.len()));
    let mut restored = pending.item;
    restored.rev = restored.rev.saturating_add(1);
    items.insert(index, restored);
    true
}

fn advance_hydrated_run_gen(t: &mut ConversationThread) {
    let partial_gen = t.save.partial_turn.as_ref().map_or(0, |pt| pt.run_gen);
    let accepted_gen = t
        .save
        .accepted_turns
        .iter()
        .map(|r| r.run_gen)
        .max()
        .unwrap_or(0);
    t.active_run_generation = t.active_run_generation.max(partial_gen).max(accepted_gen);
    t.save.active_run_gen = t.active_run_generation;
}

impl PersistedPartialTurn {
    fn present_in(&self, thread: &ConversationThread) -> bool {
        message_by_id(thread, self.user_msg_id)
            .is_some_and(|m| m.role == "user" && m.content == self.user_text)
            && message_by_id(thread, self.asst_msg_id).is_some_and(|m| {
                m.role == "assistant"
                    && !m.content.is_empty()
                    && (m.content == self.asst_text || !self.asst_text.starts_with(&m.content))
                    && (self.completed
                        || self.completion_status.is_none()
                        || m.completion_status.is_some())
            })
    }

    fn user_message(&self) -> WorkspaceMessage {
        let text = self.user_text.clone();
        let mut message =
            WorkspaceMessage::new(self.user_msg_id, "user", text, self.mode, Vec::new(), false);
        message.created_at.clone_from(&self.user_created_at);
        message
    }

    fn assistant_message(&self) -> WorkspaceMessage {
        let text = self.asst_text.clone();
        let mut message = WorkspaceMessage::new(
            self.asst_msg_id,
            "assistant",
            text,
            self.mode,
            self.citations.clone(),
            false,
        );
        message.created_at.clone_from(&self.asst_created_at);
        message.completion_status = self.completion_status;
        message
    }

    fn ensure_messages(&self, thread: &mut ConversationThread) {
        thread.clear_streaming_flags();
        thread.edit_messages(true, |messages| {
            for recovered in [self.user_message(), self.assistant_message()] {
                if let Some(pos) = messages.iter().position(|m| m.id == recovered.id) {
                    let existing = &mut messages[pos];
                    if existing.role != recovered.role {
                        continue;
                    }
                    if existing.content.is_empty() && recovered.content.is_empty() {
                        messages.remove(pos);
                    } else if recovered.content.starts_with(&existing.content) {
                        existing.content = recovered.content;
                        existing.completion_status =
                            recovered.completion_status.or(existing.completion_status);
                    }
                } else if !recovered.content.is_empty() {
                    let pos = messages
                        .iter()
                        .position(|m| m.id > recovered.id)
                        .unwrap_or(messages.len());
                    messages.insert(pos, recovered);
                }
            }
        });
    }
}

fn message_by_id(thread: &ConversationThread, id: u64) -> Option<&WorkspaceMessage> {
    thread.messages.iter().rfind(|message| message.id == id)
}

fn user_message_before(thread: &ConversationThread, asst_msg_id: u64) -> Option<&WorkspaceMessage> {
    thread
        .messages
        .iter()
        .rfind(|message| message.role == "user" && message.id < asst_msg_id)
}

fn effective_save_error(thread: &ConversationThread) -> Option<String> {
    thread
        .save
        .last_save_error
        .clone()
        .or_else(|| thread.persistence_error.clone())
}

fn thread_has_pending_save(thread: &ConversationThread, paranoid: bool) -> bool {
    thread.save.pending_retention.is_some()
        || (thread.saved
            && !paranoid
            && (thread.save.latest_snapshot_seq > thread.save.acked_snapshot_seq
                || thread.save.last_save_error.is_some()
                || thread.persistence_error.is_some()))
}

fn hydrate_attachments(
    records: impl IntoIterator<Item = PersistedAttachmentRecord>,
    prefix: &str,
) -> Vec<ChatAttachment> {
    records
        .into_iter()
        .enumerate()
        .map(|(i, record)| record.into_chat_attachment(format!("{prefix}-{i}")))
        .collect()
}

fn last_message_id(thread: &ConversationThread, role: &str) -> Option<u64> {
    thread
        .messages
        .iter()
        .rfind(|message| message.role == role)
        .map(|message| message.id)
}

fn is_partial_committed_in_gate_store(
    wa: &WorkspaceAgentState,
    thread_id: &str,
    pt: &PersistedPartialTurn,
) -> bool {
    if wa.gate_store.session_error(thread_id).is_some() {
        return false;
    }
    wa.gate_store
        .loaded_session(thread_id)
        .and_then(|(sid, seq, epoch, recs)| reconstruct_thread_from_records(sid, seq, epoch, recs))
        .is_some_and(|persisted| pt.present_in(&persisted))
}

/// Durably promotes any uncommitted `partial_turn` into `.gatestore.sealed` before reusing its
/// slot for a subsequent turn. Leaves `partial_turn` intact and refuses dispatch if saving fails.
pub(super) fn promote_partial_turn<'a>(
    service: &'a DesktopService,
    mut g: ChatGuard<'a>,
    thread_id: &str,
) -> Result<ChatGuard<'a>, StartTurnError> {
    let Some(pt) = g
        .workspace_agent
        .thread_by_id(thread_id)
        .and_then(|t| t.save.partial_turn.clone())
    else {
        return Ok(g);
    };
    let is_disk_saved = g
        .workspace_agent
        .thread_by_id(thread_id)
        .is_some_and(|t| t.saved)
        && !g.workspace_agent.paranoid_mode;
    if !is_disk_saved || is_partial_committed_in_gate_store(&g.workspace_agent, thread_id, &pt) {
        if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) {
            t.save.partial_turn = None;
        }
        return Ok(g);
    }
    if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) {
        pt.ensure_messages(t);
    }
    g = service.save_chat(g, thread_id, |g| {
        g.workspace_agent.persist_thread_snapshot(thread_id)
    });
    let error = g
        .workspace_agent
        .thread_by_id(thread_id)
        .and_then(|t| t.persistence_error.clone());
    if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) {
        if error.is_none() {
            t.save.partial_turn = None;
        }
        t.save.latest_snapshot_seq = t.save.latest_snapshot_seq.saturating_add(1);
    }
    g = service.save_sidecar(g, thread_id);
    if let Some(err) = error {
        broadcast_workspace_update(&mut g, Some(thread_id.to_owned()));
        return Err(StartTurnError::Storage(err));
    }
    Ok(g)
}

/// Initializes M1 saved-chat metadata and persists a thread created with a seeded draft (such as
/// Work handoffs or route-switch fresh chats) so it never masquerades as durably saved at rev 0.
pub(crate) fn seed_initial_draft_locked(g: &mut ServiceInner, thread_id: &str) {
    let paranoid = g.workspace_agent.paranoid_mode;
    let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) else {
        return;
    };
    if t.draft.is_empty() {
        return;
    }
    t.save.draft_rev = t.save.draft_rev.max(1);
    t.save.content_rev = t.save.content_rev.max(1);
    t.save.latest_snapshot_seq = t.save.latest_snapshot_seq.max(1);
    if !t.saved || paranoid {
        t.save.acknowledge_latest();
        return;
    }
    g.workspace_agent.persist_thread_meta(thread_id);
    request_sidecar(g, thread_id);
}

pub(crate) fn workspace_id_for_root(workspace_root: &Path) -> String {
    let digest = sha256_hex(workspace_root.to_string_lossy().as_bytes());
    format!("ws-{}", &digest[..16])
}

fn restore_partial_turn_onto_thread(
    t: &mut ConversationThread,
    partial_turn: &mut Option<PersistedPartialTurn>,
) {
    let Some(pt) = partial_turn.as_mut() else {
        return;
    };
    if pt.present_in(t) {
        *partial_turn = None;
        return;
    }
    if !pt.completed {
        pt.completion_status
            .get_or_insert(MessageCompletionStatus::Interrupted);
    }
    // Before the first answer there may be no completed turn to restore the route from.
    if t.messages.is_empty()
        && t.locked_route.is_none()
        && let Some(route) = &pt.route
    {
        t.mode = pt.mode;
        t.selected_route_id.clone_from(&route.route_id);
        t.selected_model_id.clone_from(&route.model_id);
        t.selected_model.clone_from(&route.model_name);
        t.locked_route = Some(route.clone());
    }
    t.title_from_first_prompt(&pt.user_text);
    pt.ensure_messages(t);
    if !pt.completed {
        // A tool can finish before the first answer token. A missing reply
        // does not prove that the user stopped the request.
        t.run_state = if t.save.has_tool_attempt(pt.run_gen)
            && pt.completion_status != Some(MessageCompletionStatus::Stopped)
        {
            AgentRunState::NeedsReview {
                reason: "The answer was interrupted after a tool request. Review the result before continuing.".into(),
            }
        } else {
            AgentRunState::Stopped
        };
        t.log_event(
            "interrupted",
            "Recovered saved progress. Nothing was resent.",
        );
    }
}

/// Hydrates encrypted `<safe_id>.draft.sealed` sidecars onto loaded threads during startup and
/// reconstructs draft-only saved threads (including default-titled `"New conversation"`).
pub(crate) fn hydrate_saved_chat_sidecars(
    gate_store: &mut HostGateStore,
    tombstones: &BTreeSet<String>,
    threads: &mut Vec<Arc<ConversationThread>>,
    default_local: &LocalModelChoice,
) {
    let mut index_by_id = std::collections::HashMap::with_capacity(threads.len());
    for (idx, t) in threads.iter().enumerate() {
        index_by_id.entry(t.id.clone()).or_insert(idx);
    }
    for safe_id in gate_store.list_sidecar_safe_ids(DRAFT_SIDECAR_SUFFIX) {
        let mut dto =
            match gate_store.load_sealed_sidecar::<DraftSidecar>(&safe_id, DRAFT_SIDECAR_SUFFIX) {
                Ok(Some(dto)) if HostGateStore::safe_id_matches(&dto.thread_id, &safe_id) => dto,
                Ok(None) => continue,
                _ => {
                    let has_thread = threads
                        .iter()
                        .any(|t| HostGateStore::safe_id_matches(&t.id, &safe_id));
                    gate_store.preserve_unreadable_draft(safe_id, has_thread);
                    continue;
                }
            };
        if tombstones.contains(&dto.thread_id) {
            continue;
        }
        let index = if let Some(&index) = index_by_id.get(&dto.thread_id) {
            index
        } else if dto.saved && dto.has_persistable_state(false) {
            let title = if dto.title.trim().is_empty() {
                "New conversation"
            } else {
                &dto.title
            };
            let mut restored =
                new_empty_thread(title, ChatMode::Ask, true, None, default_local.clone());
            restored.id.clone_from(&dto.thread_id);
            let index = threads.len();
            threads.push(Arc::new(restored));
            index_by_id.insert(dto.thread_id.clone(), index);
            index
        } else {
            continue;
        };
        let thread = Arc::make_mut(&mut threads[index]);
        thread.draft = dto.draft.clone();
        thread.saved |= dto.saved;
        if let Some(files) = dto.attachments.take() {
            thread.attachments = hydrate_attachments(files, "att-draft");
        }
        // The queue may have been consumed immediately before a crash.
        dto.waiting_item_attachments
            .retain(|id, _| dto.waiting_items.iter().any(|item| item.id == *id));
        thread.save = dto.into_meta();
        advance_hydrated_run_gen(thread);
        let mut partial = thread.save.partial_turn.take();
        restore_partial_turn_onto_thread(thread, &mut partial);
        thread.save.partial_turn = partial;
    }
}

pub(crate) fn scope_for_thread(g: &ServiceInner, t: &ConversationThread) -> SaveAckScope {
    SaveAckScope {
        service_gen: g.meta.service_generation,
        workspace_id: workspace_id_for_root(&g.workspace_agent.workspace_root),
        thread_id: t.id.clone(),
        thread_gen: t.thread_generation,
    }
}

pub(crate) fn matches_scope(g: &ServiceInner, scope: &SaveAckScope) -> bool {
    g.workspace_agent
        .thread_by_id(&scope.thread_id)
        .is_some_and(|t| scope_for_thread(g, t) == *scope)
}

pub(super) fn unlocked_matches_scope(g: &ServiceInner, scope: &SaveAckScope) -> bool {
    !g.meta.locked && matches_scope(g, scope)
}

fn is_paranoid_active(g: &ServiceInner) -> bool {
    g.workspace_agent.paranoid_mode || g.door_gateway.is_paranoid_enabled()
}

pub(super) fn check_chip_edit(
    g: &ServiceInner,
    scope: &SaveAckScope,
    rev: u64,
) -> Result<(), String> {
    if !unlocked_matches_scope(g, scope) {
        return Err("Unlock Cloak and reopen the conversation to change attachments.".into());
    }
    if g.workspace_agent
        .thread_by_id(&scope.thread_id)
        .map_or(0, |t| t.save.draft_rev)
        != rev
    {
        return Err("The draft changed. Review its attachments and try again.".into());
    }
    Ok(())
}

/// Recheck the same reservation after off-lock model discovery and Agent job storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedTurn {
    scope: SaveAckScope,
    req_id: String,
    expected_rev: u64,
    pub(super) item_id: Option<String>,
    agent_model: Option<String>,
}

enum TurnSource<'a> {
    Draft(&'a str),
    Waiting(&'a str),
}

impl SavedTurn {
    fn reserve<'a>(
        service: &'a DesktopService,
        g: ChatGuard<'a>,
        scope: &SaveAckScope,
        req_id: String,
        expected_rev: u64,
        prompt: &str,
        pending: Option<PendingWaitingSend>,
    ) -> Result<Self, StartTurnError> {
        let id = scope.thread_id.as_str();
        let thread = g
            .workspace_agent
            .thread_by_id(id)
            .ok_or(StartTurnError::NotFound)?;
        let item_id = pending.as_ref().map(|p| p.item.id.clone());
        if thread.pending_route_switch.is_some() || (thread.preparing_files && item_id.is_none()) {
            return Err(StartTurnError::Busy);
        }
        let queued = item_id
            .as_deref()
            .map(|item| waiting_attachments_for_item(&thread.save, item));
        let files = queued.as_deref().unwrap_or(&thread.attachments);
        let references = validate_agent_attachments(&g, thread, files, prompt)
            .map_err(|reason| StartTurnError::Rejected(reason.into()))?;
        let turn = Self {
            scope: scope.clone(),
            req_id,
            expected_rev,
            item_id,
            agent_model: references.map(|_| {
                thread
                    .effective_model_id()
                    .unwrap_or(thread.effective_model_name())
                    .to_owned()
            }),
        };
        let mut g = promote_partial_turn(service, g, id)?;
        if !unlocked_matches_scope(&g, scope) {
            return Err(StartTurnError::NotFound);
        }
        let t = g
            .workspace_agent
            .thread_mut_by_id(id)
            .ok_or(StartTurnError::NotFound)?;
        t.save.in_flight_turn = Some(turn.clone());
        t.save.in_flight_waiting_send = pending;
        t.save.in_flight_draft = Some(t.draft.clone());
        Ok(turn)
    }

    pub(super) fn current(&self, g: &ServiceInner) -> bool {
        let id = &self.scope.thread_id;
        let Some(t) = g.workspace_agent.thread_by_id(id) else {
            return false;
        };
        !g.meta.locked
            && scope_for_thread(g, t) == self.scope
            && t.pending_route_switch.is_none()
            && t.save.in_flight_turn.as_ref() == Some(self)
            && self.agent_model.as_deref().is_none_or(|model| {
                t.mode == ChatMode::Agent
                    && t.effective_model_id().unwrap_or(t.effective_model_name()) == model
            })
            && match self.item_id.as_deref() {
                Some(id) => t
                    .save
                    .waiting_items
                    .iter()
                    .any(|w| w.id == id && w.rev == self.expected_rev),
                None => t.save.draft_rev == self.expected_rev,
            }
    }
}

fn pending_save_targets_locked(g: &ServiceInner) -> Vec<FlushSaveTarget> {
    let paranoid = g.workspace_agent.paranoid_mode;
    g.workspace_agent
        .threads
        .iter()
        .filter(|t| thread_has_pending_save(t, paranoid))
        .map(|t| FlushSaveTarget {
            thread_id: t.id.clone(),
            target_snapshot_seq: t.save.latest_snapshot_seq,
        })
        .collect()
}

pub(super) fn unresolved_ops(
    wa: &WorkspaceAgentState,
    id: &str,
    mut ops: Vec<String>,
) -> Vec<String> {
    if let Some(reconciled) = wa.reconciled_intent_ops.get(id) {
        ops.extend_from_slice(reconciled);
    }
    ops.sort_unstable();
    ops.dedup();
    ops
}

/// Strictly side-effect-free projection of a thread's M1 saved-chat view.
fn build_thread_view_locked(g: &ServiceInner, thread_id: &str) -> Option<SavedThreadView> {
    let wa = &g.workspace_agent;
    let thread = wa.thread_arc(thread_id)?.clone();
    let scope = scope_for_thread(g, &thread);
    let s = &thread.save;
    let cached = wa
        .commit_intents
        .cached_unresolved_ops_for_thread(thread_id);
    let unresolved_op_ids = unresolved_ops(wa, thread_id, cached);
    let last_save_error = effective_save_error(&thread);
    let has_pending_save = thread_has_pending_save(&thread, wa.paranoid_mode);
    Some(SavedThreadView {
        attachment_budget: super::prepare_agent_attachments(g, &thread, &thread.attachments)
            .map(|(_, limit)| limit),
        scope,
        content_rev: s.content_rev,
        draft_rev: s.draft_rev,
        stream_seq: s.stream_seq,
        latest_snapshot_seq: s.latest_snapshot_seq,
        acked_snapshot_seq: s.acked_snapshot_seq,
        last_save_error,
        // An unreadable draft is protected by the store. It is not a pending write.
        draft_unavailable: wa.gate_store.draft_error(thread_id).is_some(),
        draft: thread.draft.clone(),
        waiting_items: s.waiting_items.clone(),
        active_run_id: s.active_run_id.clone(),
        active_turn_id: s.active_turn_id,
        active_run_gen: thread.active_run_generation.max(s.active_run_gen),
        unresolved_op_ids,
        tool_review: s
            .tool_steps
            .last()
            .filter(|step| {
                step.run_gen == thread.active_run_generation && !thread.run_state.is_active()
            })
            .map(ToolStep::review),
        has_pending_save,
        thread,
    })
}

pub(super) fn waiting_attachments_for_item(
    meta: &SavedChatThreadMeta,
    item_id: &str,
) -> Vec<ChatAttachment> {
    hydrate_attachments(
        meta.waiting_item_attachments
            .get(item_id)
            .into_iter()
            .flatten()
            .cloned(),
        &format!("att-wi-{item_id}"),
    )
}

pub(super) fn on_chip_edit_locked(g: &mut ServiceInner, thread_id: &str) {
    if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) {
        t.retire_edited_review(None);
        t.save.draft_changed();
        request_sidecar(g, thread_id);
    }
}

impl WorkspaceAgentState {
    // Keep the saved composer and transcript apart from temporary turns. A later full
    // snapshot includes messages, the generated title, summaries and attachment chips.
    pub(crate) fn set_paranoid_history(&mut self, enabled: bool, history: Option<bool>) {
        self.paranoid_mode = enabled;
        if let Some(history) = history {
            self.save_history_enabled = history;
        }
        for slot in &mut self.threads {
            if slot.pending_cloud_prompt.is_some() || slot.cloud_inspector.is_some() {
                let t = Arc::make_mut(slot);
                t.restore_cloud_draft();
                if matches!(t.run_state, AgentRunState::AwaitingApproval { .. }) {
                    t.run_state = AgentRunState::Ready;
                }
            }
            if enabled && slot.saved {
                if !self.before_paranoid.contains_key(&slot.id) {
                    let mut saved_copy = (**slot).clone();
                    saved_copy.save.clear_dispatch_tracking();
                    self.before_paranoid
                        .insert(slot.id.clone(), Arc::new(saved_copy));
                }
                let t = Arc::make_mut(slot);
                let active_run_gen = t.active_run_generation;
                t.draft.clear();
                t.attachments.clear();
                t.save = SavedChatThreadMeta {
                    active_run_gen,
                    ..SavedChatThreadMeta::default()
                };
            } else if !enabled && let Some(saved) = self.before_paranoid.remove(&slot.id) {
                let t = Arc::make_mut(slot);
                let live_draft_rev = t.save.draft_rev;
                let active_run_gen = t.active_run_generation;
                let saved = Arc::unwrap_or_clone(saved);
                t.messages = saved.messages;
                t.clear_streaming_flags();
                t.title = saved.title;
                t.reasoning_effort = saved.reasoning_effort;
                t.locked_route = saved.locked_route;
                t.compacted_summary = saved.compacted_summary;
                t.context_window_start_msg_id = saved.context_window_start_msg_id;
                t.turn_receipts = saved.turn_receipts;
                t.work_traces = saved.work_traces;
                t.estimated_cost_micros = saved.estimated_cost_micros;
                t.attachments = saved.attachments;
                t.draft = saved.draft;
                if t.saved && saved.save.pending_retention.is_none() {
                    t.persistence_error = saved.persistence_error;
                }
                t.pending_mode_upgrade_prompt = None;
                t.save = saved.save;
                t.save.draft_rev = t.save.draft_rev.max(live_draft_rev).saturating_add(1);
                t.save.active_run_gen = t.save.active_run_gen.max(active_run_gen);
            } else {
                continue;
            }
            let t = Arc::make_mut(slot);
            t.preparing_files = false;
            t.thread_generation = t.thread_generation.saturating_add(1);
            if let Some(cancel) = self.active_cancels.get(&t.id) {
                t.halt_run_state(true, true, false);
                cancel.request_stop();
            }
        }
        self.bump_search_revision();
        self.sync_worker_contract_for_active();
    }
}

fn capture_partial_turn_from_thread(
    t: &ConversationThread,
    run_gen: u64,
    asst_msg_id: u64,
    stream_seq: u64,
) -> Option<PersistedPartialTurn> {
    let user = user_message_before(t, asst_msg_id)?;
    let asst_msg = message_by_id(t, asst_msg_id);
    let asst_text = asst_msg.map(|m| m.content.clone()).unwrap_or_default();
    let completion_status = asst_msg.and_then(|m| m.completion_status);
    Some(PersistedPartialTurn {
        run_gen,
        user_msg_id: user.id,
        user_text: user.content.clone(),
        user_created_at: user.created_at.clone(),
        asst_msg_id,
        asst_text,
        asst_created_at: asst_msg.map(|m| m.created_at.clone()).unwrap_or_default(),
        citations: asst_msg.map(|m| m.citations.clone()).unwrap_or_default(),
        mode: t.mode,
        route: t.locked_route.clone(),
        stream_seq,
        completion_status,
        completed: false,
    })
}

pub(crate) fn clear_active_run_if_matching(
    wa: &mut WorkspaceAgentState,
    thread_id: &str,
    run_gen: u64,
) {
    if let Some(t) = wa.thread_mut_by_id(thread_id)
        && t.save.active_run_gen == run_gen
    {
        t.save.clear_active_run();
    }
}

/// Flush what was actually received. The worker's terminal callback owns the final status.
pub(super) fn checkpoint_before_stop(
    g: &mut ServiceInner,
    thread_id: &str,
    run_gen: u64,
    streaming: Option<u64>,
) {
    let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) else {
        return;
    };
    if t.active_run_generation != run_gen {
        return;
    }
    if let Some(id) = streaming {
        t.save.partial_turn = capture_partial_turn_from_thread(t, run_gen, id, t.save.stream_seq);
    }
    request_sidecar(g, thread_id);
}

/// Advances `stream_seq` and captures the live partial turn without bumping `draft_rev`,
/// `content_rev`, or `updated_at`. Persists immediately on the first chunk and then at most once
/// per `STREAM_CHECKPOINT_INTERVAL` (1.5 s); Stop and Quit flush any newer uncheckpointed seq.
pub(crate) fn on_stream_delta_locked(
    g: &mut ServiceInner,
    thread_id: &str,
    run_gen: u64,
    asst_msg_id: u64,
) {
    let wa = &mut g.workspace_agent;
    let queued = wa.chat_writes.contains_key(thread_id);
    let Some(t) = wa.thread_mut_by_id(thread_id) else {
        return;
    };
    if t.active_run_generation != run_gen {
        return;
    }
    t.save.stream_seq = t.save.stream_seq.saturating_add(1);
    t.save.latest_snapshot_seq = t.save.latest_snapshot_seq.saturating_add(1);
    let partial = capture_partial_turn_from_thread(t, run_gen, asst_msg_id, t.save.stream_seq);
    t.save.partial_turn = partial;
    if !t.save.stream_checkpoint_due() {
        return;
    }
    let snap = t.save.latest_snapshot_seq;
    request_sidecar(g, thread_id);
    if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id)
        && (queued || t.save.acked_snapshot_seq >= snap)
    {
        t.save.last_stream_checkpoint_at = StreamCheckpoint(Some(Instant::now()));
    }
}

/// Finalizes run lifetime and transcript/sidecar acknowledgment when a turn completes, fails, or
/// is confirmed stopped. Keeps `partial_turn` intact (including user-only prompts stopped before
/// the first token) when requested or if the durable transcript flush failed, and restores a
/// `NotSent` waiting item into its anchored queue slot without disturbing the independent draft.
pub(crate) fn on_run_terminal_locked(
    g: &mut ServiceInner,
    thread_id: &str,
    run_gen: u64,
    asst_msg_id: Option<u64>,
    kind: RunTerminalKind,
) {
    let wa = &mut g.workspace_agent;
    let writing = wa.chat_writes.contains_key(thread_id);
    let Some(t) = wa.thread_mut_by_id(thread_id) else {
        return;
    };
    if t.save.active_run_gen == run_gen {
        t.save.clear_active_run();
    }
    t.save.last_stream_checkpoint_at = StreamCheckpoint(None);
    t.save.last_stream_update = StreamCheckpoint(None);
    let waiting = t.save.pending_waiting_sends.remove(&run_gen);
    let in_flight_waiting = waiting.is_none() && t.save.in_flight_waiting_send.is_some();
    let dispatching = t.save.in_flight_turn.is_some() || in_flight_waiting;
    let direct_edited = t
        .save
        .in_flight_turn
        .as_ref()
        .is_some_and(|turn| turn.item_id.is_none() && t.save.draft_rev != turn.expected_rev);
    let restore_draft = waiting.is_some()
        || in_flight_waiting
        || (dispatching && (kind == RunTerminalKind::NotSent || direct_edited));

    let mut queue_restored = false;
    if kind == RunTerminalKind::NotSent {
        if let Some(pt) = t
            .save
            .partial_turn
            .as_ref()
            .filter(|pt| pt.run_gen == run_gen)
        {
            t.save.sent_files.remove(&pt.user_msg_id);
        }
        t.save
            .accepted_turns
            .retain(|record| record.run_gen != run_gen);
        if dispatching {
            record_not_sent_run_gen(&mut t.save.not_sent_run_gens, run_gen);
        }
        if let Some(pending) = waiting {
            t.save
                .accepted_turns
                .retain(|record| record.req_id != pending.req_id);
            queue_restored = restore_waiting_item_anchored(&mut t.save.waiting_items, pending);
        }
    } else if let Some(pending) = waiting
        && pending.consumed_from_queue
    {
        t.save.waiting_item_attachments.remove(&pending.item.id);
    }

    let mut mark_status = None;
    if t.save
        .partial_turn
        .as_ref()
        .is_none_or(|partial| partial.run_gen == run_gen)
    {
        let seq = t.save.stream_seq;
        match kind {
            RunTerminalKind::NotSent => t.save.partial_turn = None,
            RunTerminalKind::Completed {
                transcript_persisted_ok,
            } => {
                t.save.tool_steps.retain(|step| step.run_gen != run_gen);
                if transcript_persisted_ok && !writing {
                    t.save.partial_turn = None;
                } else if let Some(id) = asst_msg_id {
                    t.save.partial_turn = capture_partial_turn_from_thread(t, run_gen, id, seq)
                        .map(|mut partial| {
                            partial.completed = true;
                            partial.completion_status = None;
                            partial
                        });
                }
            }
            RunTerminalKind::PreservePartial => {
                t.save.partial_turn = asst_msg_id
                    .and_then(|id| capture_partial_turn_from_thread(t, run_gen, id, seq));
                let stopped = t.run_state == AgentRunState::Stopped;
                if let Some(partial) = &mut t.save.partial_turn
                    && partial.completion_status.is_none()
                {
                    let status = if stopped {
                        MessageCompletionStatus::Stopped
                    } else {
                        MessageCompletionStatus::Interrupted
                    };
                    partial.completion_status = Some(status);
                    mark_status = Some((partial.asst_msg_id, status));
                }
            }
        }
    }
    t.save.content_changed();
    if restore_draft && let Some(draft) = t.save.in_flight_draft.clone() {
        t.draft = draft;
    }
    if t.save.in_flight_turn.is_none() && t.save.pending_waiting_sends.is_empty() {
        t.save.in_flight_draft = None;
    }
    if let Some((id, status)) = mark_status {
        t.set_message_completion_status(id, status);
    }
    if queue_restored {
        wa.bump_search_revision();
    }
    request_sidecar(g, thread_id);
    crate::domains::quill::finish(
        g,
        thread_id,
        run_gen,
        asst_msg_id,
        matches!(
            kind,
            RunTerminalKind::Completed {
                transcript_persisted_ok: true
            }
        ),
    );
}

struct Sidecar {
    scope: SaveAckScope,
    dto: DraftSidecar,
    keep: bool,
    recovery_error: Option<String>,
}

impl Sidecar {
    fn prepare(g: &mut ServiceInner, id: &str) -> Option<Self> {
        let history = g.workspace_agent.thread_by_id(id).is_some_and(|t| {
            !t.messages.is_empty()
                || g.workspace_agent
                    .gate_store
                    .session_records(id)
                    .is_some_and(|r| !r.is_empty())
        });
        let paranoid = is_paranoid_active(g);
        let recovery_error = g.workspace_agent.gate_store.draft_error(id).cloned();
        let scope = scope_for_thread(g, g.workspace_agent.thread_by_id(id)?);
        let t = g.workspace_agent.thread_mut_by_id(id)?;
        if t.save.pending_retention.is_some() {
            return None;
        }
        if !t.saved || paranoid {
            t.save.acknowledge_latest();
            return None;
        }
        let dto = DraftSidecar::from_thread(t);
        Some(Self {
            scope,
            keep: dto.has_persistable_state(history),
            dto,
            recovery_error,
        })
    }

    fn write(&self, store: &HostGateStore) -> Result<(), String> {
        if let Some(error) = &self.recovery_error {
            return Err(error.clone());
        }
        let id = &self.scope.thread_id;
        if self.keep {
            store.save_sealed_sidecar(id, DRAFT_SIDECAR_SUFFIX, &self.dto)
        } else {
            store.remove_sealed_sidecar(id, DRAFT_SIDECAR_SUFFIX)
        }
        .map_err(|e| e.to_string())
    }

    fn commit(self, g: &mut ServiceInner, result: Result<(), String>) -> Result<u64, String> {
        let (id, m, wa) = (&self.scope.thread_id, &self.dto, &g.workspace_agent);
        if !matches_scope(g, &self.scope)
            || is_paranoid_active(g)
            || wa.gate_store.is_tombstoned(id)
            || !wa.thread_by_id(id).is_some_and(|t| {
                t.saved
                    && t.save.pending_retention.is_none()
                    && t.save.latest_snapshot_seq == m.latest_snapshot_seq
                    && t.save.content_rev == m.content_rev
                    && t.save.draft_rev == m.draft_rev
            })
        {
            return Err(result
                .err()
                .unwrap_or_else(|| "Conversation changed during save.".into()));
        }
        let error = result.err().or_else(|| wa.gate_store.session_error(id));
        let ack = make_save_ack(
            self.scope.clone(),
            m.latest_snapshot_seq,
            m.content_rev,
            m.draft_rev,
            error.clone(),
        );
        let t = g.workspace_agent.thread_mut_by_id(id).unwrap();
        t.save.apply_save_ack(&ack, &self.scope);
        t.persistence_error = error.clone();
        broadcast_save_ack(g, ack);
        error.map_or(Ok(m.latest_snapshot_seq), Err)
    }
}

pub(super) fn request_sidecar(g: &mut ServiceInner, id: &str) {
    if let Some(writer) = g.workspace_agent.chat_writes.get_mut(id) {
        writer.sidecar = true;
    } else if let Some(save) = Sidecar::prepare(g, id) {
        // Runtime callbacks borrow ServiceInner directly and cannot release its guard.
        let result = save.write(&g.workspace_agent.gate_store);
        let _ = save.commit(g, result);
    }
}

fn clear_committed_partial_turn(wa: &mut WorkspaceAgentState, id: &str) {
    if wa
        .thread_by_id(id)
        .and_then(|t| t.save.partial_turn.as_ref())
        .is_some_and(|pt| pt.completed && is_partial_committed_in_gate_store(wa, id, pt))
        && let Some(t) = wa.thread_mut_by_id(id)
    {
        t.save.partial_turn = None;
    }
}

impl DesktopService {
    // A slot belongs to one synchronous writer. Condvar::wait atomically releases ServiceInner;
    // neither readers nor writers of other chats wait for this thread's disk operation.
    fn lock_chat_while(
        &self,
        next: impl Fn(&WorkspaceAgentState) -> Option<&super::ChatWrite>,
    ) -> ChatGuard<'_> {
        let mut g = self.lock_inner();
        while let Some(w) = next(&g.workspace_agent) {
            let ready = w.ready.clone();
            g = ready.wait(g).expect("service lock");
        }
        g
    }

    pub(crate) fn lock_chat_history(&self) -> ChatGuard<'_> {
        self.lock_chat_while(|wa| wa.chat_writes.values().next())
    }

    pub(super) fn lock_chat_writer(&self, id: &str) -> ChatGuard<'_> {
        self.lock_chat_while(|wa| wa.chat_writes.get(id))
    }

    pub(super) fn save_chat<'a>(
        &'a self,
        mut g: ChatGuard<'a>,
        id: &str,
        prepare: impl FnOnce(&mut ServiceInner),
    ) -> ChatGuard<'a> {
        g.workspace_agent
            .chat_writes
            .insert(id.to_owned(), Default::default());
        prepare(&mut g);
        self.drain_chat(g, id)
    }

    pub(super) fn drain_chat<'a>(&'a self, g: ChatGuard<'a>, id: &str) -> ChatGuard<'a> {
        Self::drain_chat_writes(&self.inner, g, id)
    }

    pub(super) fn drain_chat_writes<'a>(
        inner: &'a std::sync::Mutex<ServiceInner>,
        mut g: ChatGuard<'a>,
        id: &str,
    ) -> ChatGuard<'a> {
        // A runtime callback may add the terminal event or request a newer checkpoint while
        // we are unlocked. Always finish the transcript before acknowledging the sidecar.
        loop {
            let wa = &mut g.workspace_agent;
            let pending = wa.chat_writes.get_mut(id).unwrap();
            if let Some((kind, payload, blobs)) = pending.event.take() {
                let saved = wa.thread_by_id(id).is_some_and(|t| t.saved);
                let mut io = wa.gate_store.writer(id, true);
                drop(g);
                let result = io.append_host_event_with_blobs(id, saved, kind, payload, blobs);
                g = inner.lock().expect("service lock");
                let wa = &mut g.workspace_agent;
                wa.gate_store.commit_writer(io);
                if result.is_ok() && kind == GateRecordKind::Event {
                    clear_committed_partial_turn(wa, id);
                }
                wa.commit_gate_event(id, result);
            } else if std::mem::take(&mut pending.sidecar)
                && let Some(save) = Sidecar::prepare(&mut g, id)
            {
                let io = g.workspace_agent.gate_store.writer(id, false);
                drop(g);
                let result = save.write(&io);
                g = inner.lock().expect("service lock");
                let _ = save.commit(&mut g, result);
            } else {
                let write = g.workspace_agent.chat_writes.remove(id).unwrap();
                write.ready.notify_all();
                return g;
            }
        }
    }

    fn save_sidecar<'a>(&'a self, g: ChatGuard<'a>, id: &str) -> ChatGuard<'a> {
        self.save_chat(g, id, |g| request_sidecar(g, id))
    }

    fn unsave<'a>(&'a self, mut g: ChatGuard<'a>, id: &str, bump: bool) -> ChatGuard<'a> {
        g = self.apply_thread_saved(g, id, false);
        let scope = scope_for_thread(&g, g.workspace_agent.thread_by_id(id).unwrap());
        let t = g.workspace_agent.thread_mut_by_id(id).unwrap();
        let error = t.save.last_save_error.clone();
        if bump {
            t.save.content_rev = t.save.content_rev.saturating_add(1);
        }
        if error.is_none() {
            t.save.acked_snapshot_seq = t.save.latest_snapshot_seq;
        } else if bump || t.save.latest_snapshot_seq <= t.save.acked_snapshot_seq {
            t.save.latest_snapshot_seq = t.save.latest_snapshot_seq.saturating_add(1);
        }
        let ack = t.save.save_ack(scope, error);
        broadcast_save_ack(&mut g, ack);
        g
    }

    fn retry_chat<'a>(&'a self, mut g: ChatGuard<'a>, id: &str) -> ChatGuard<'a> {
        let wa = &g.workspace_agent;
        let t = wa.thread_by_id(id).unwrap();
        match t.save.pending_retention {
            Some(GateSessionRetention::UnsavedRamOnly) => return self.unsave(g, id, false),
            Some(GateSessionRetention::SavedEncrypted) => {
                g = self.apply_thread_saved(g, id, true);
                return self.save_sidecar(g, id);
            }
            None => {}
        }
        if t.saved
            && !wa.paranoid_mode
            && !t.run_state.is_active()
            && wa.gate_store.session_error(id).is_some()
        {
            g = self.save_chat(g, id, |g| g.workspace_agent.persist_thread_snapshot(id));
            clear_committed_partial_turn(&mut g.workspace_agent, id);
        }
        self.save_sidecar(g, id)
    }
}

fn normalize_req_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        format!("req-{}", Uuid::new_v4().simple())
    } else {
        trimmed.to_owned()
    }
}

fn accepted_result(
    g: &ServiceInner,
    thread_id: &str,
    rec: &AcceptedTurnRecord,
    deduplicated: bool,
) -> Result<StartTurnResult, StartTurnError> {
    let thread = build_thread_view_locked(g, thread_id).ok_or(StartTurnError::NotFound)?;
    Ok(StartTurnResult {
        thread_id: thread_id.to_owned(),
        run_id: rec.run_id.clone(),
        turn_id: rec.turn_id,
        run_gen: rec.run_gen,
        deduplicated,
        thread,
    })
}

fn map_non_dispatch_outcome(
    outcome: Result<TurnSubmissionOutcome, ServiceError>,
) -> StartTurnError {
    match outcome {
        Ok(TurnSubmissionOutcome::AwaitingDisclosure { .. }) => StartTurnError::AwaitingDisclosure(
            "Approve cloud folder disclosure before sending.".into(),
        ),
        Ok(TurnSubmissionOutcome::Rejected { reason, .. }) => StartTurnError::Rejected(reason),
        Ok(TurnSubmissionOutcome::Queued { .. }) => StartTurnError::Busy,
        Ok(TurnSubmissionOutcome::Dispatched { .. }) => {
            StartTurnError::Rejected("Unexpected dispatch outcome.".into())
        }
        Err(ServiceError::NotFound(_)) => StartTurnError::NotFound,
        Err(err) => StartTurnError::Rejected(err.to_string()),
    }
}

impl DesktopService {
    fn lock_chat_scope(&self, scope: &SaveAckScope) -> Option<ChatGuard<'_>> {
        let g = self.lock_chat_writer(&scope.thread_id);
        unlocked_matches_scope(&g, scope).then_some(g)
    }

    fn save_chat_edit<'a>(
        &'a self,
        mut guard: ChatGuard<'a>,
        id: &str,
        snapshot: bool,
    ) -> Option<SavedThreadView> {
        guard.workspace_agent.bump_search_revision();
        guard = self.save_chat(guard, id, |guard| {
            if snapshot {
                guard.workspace_agent.persist_thread_snapshot(id);
            }
            request_sidecar(guard, id);
        });
        broadcast_workspace_update(&mut guard, Some(id.to_owned()));
        build_thread_view_locked(&guard, id)
    }

    /// Returns the authoritative M1 view for `thread_id` (strictly side-effect free).
    pub fn chat_get_thread(&self, thread_id: &str) -> Option<SavedThreadView> {
        build_thread_view_locked(&self.lock_inner(), thread_id)
    }

    pub fn chat_tool_results_for_review(
        &self,
        scope: &SaveAckScope,
        run_gen: u64,
    ) -> Option<Vec<(String, Option<String>)>> {
        let g = self.lock_chat_scope(scope)?;
        let t = g.workspace_agent.thread_by_id(&scope.thread_id)?;
        (t.active_run_generation == run_gen && !t.run_state.is_active()).then(|| {
            t.save
                .tool_steps
                .iter()
                .filter(|step| step.run_gen == run_gen)
                .map(|step| (step.name.clone(), step.result.clone()))
                .collect()
        })
    }

    pub fn chat_edit_draft_scoped(
        &self,
        scope: &SaveAckScope,
        expected_draft_rev: u64,
        text: &str,
    ) -> Result<SavedThreadView, EditDraftError> {
        let id = scope.thread_id.as_str();
        let mut g = self
            .lock_chat_scope(scope)
            .ok_or(EditDraftError::NotFound)?;
        let t = g
            .workspace_agent
            .thread_mut_by_id(id)
            .ok_or(EditDraftError::NotFound)?;
        t.save
            .check_draft(expected_draft_rev, &t.draft)
            .map_err(EditDraftError::DraftConflict)?;
        if t.draft == text {
            return build_thread_view_locked(&g, id).ok_or(EditDraftError::NotFound);
        }
        t.set_canonical_draft(text.to_owned());
        t.save.draft_changed();
        self.save_chat_edit(g, id, false)
            .ok_or(EditDraftError::NotFound)
    }

    pub fn chat_queue_draft_scoped(
        &self,
        scope: &SaveAckScope,
        expected_draft_rev: u64,
    ) -> Result<SavedThreadView, StartTurnError> {
        let thread_id = scope.thread_id.as_str();
        let mut g = self
            .lock_chat_scope(scope)
            .ok_or(StartTurnError::NotFound)?;
        let thread = g
            .workspace_agent
            .thread_by_id(thread_id)
            .ok_or(StartTurnError::NotFound)?;
        thread
            .save
            .check_draft(expected_draft_rev, &thread.draft)
            .map_err(StartTurnError::DraftConflict)?;
        if thread.draft_submission_busy()
            || thread.save.in_flight_turn.as_ref().is_some_and(|turn| {
                turn.item_id.is_none() && turn.expected_rev == expected_draft_rev
            })
        {
            return Err(StartTurnError::Busy);
        }
        let text = thread.draft.trim().to_owned();
        if text.is_empty() {
            return Err(StartTurnError::EmptyPrompt);
        }
        validate_agent_attachments(&g, thread, &thread.attachments, &text)
            .map_err(|reason| StartTurnError::Rejected(reason.into()))?;
        let thread = g
            .workspace_agent
            .thread_mut_by_id(thread_id)
            .expect("validated thread");
        let files = std::mem::take(&mut thread.attachments);
        let has_files = !files.is_empty();
        thread
            .save
            .push_waiting(format!("wi-{}", Uuid::new_v4().simple()), text, &files);
        thread.set_canonical_draft(String::new());
        thread.save.draft_changed();
        self.save_chat_edit(g, thread_id, has_files)
            .ok_or(StartTurnError::NotFound)
    }

    pub fn chat_edit_waiting_item_scoped(
        &self,
        scope: &SaveAckScope,
        item_id: &str,
        expected_rev: u64,
        text: &str,
    ) -> Result<SavedThreadView, WaitingItemError> {
        self.update_waiting_item(scope, item_id, expected_rev, Some(text))
    }

    pub fn chat_remove_waiting_item_scoped(
        &self,
        scope: &SaveAckScope,
        item_id: &str,
        expected_rev: u64,
    ) -> Result<SavedThreadView, WaitingItemError> {
        self.update_waiting_item(scope, item_id, expected_rev, None)
    }

    fn update_waiting_item(
        &self,
        scope: &SaveAckScope,
        item_id: &str,
        expected_rev: u64,
        replacement: Option<&str>,
    ) -> Result<SavedThreadView, WaitingItemError> {
        let id = scope.thread_id.as_str();
        let mut guard = self
            .lock_chat_scope(scope)
            .ok_or(WaitingItemError::NotFound)?;
        let replacement = replacement.map(str::trim);
        if replacement == Some("") {
            return Err(WaitingItemError::EmptyText);
        }
        let t = guard
            .workspace_agent
            .thread_mut_by_id(id)
            .ok_or(WaitingItemError::NotFound)?;
        let index = t
            .save
            .waiting_index(item_id, expected_rev)
            .map_err(WaitingItemError::Conflict)?;
        if let Some(text) = replacement {
            let item = &mut t.save.waiting_items[index];
            if item.text == text {
                return build_thread_view_locked(&guard, id).ok_or(WaitingItemError::NotFound);
            }
            item.text = text.to_owned();
            item.rev = item.rev.saturating_add(1);
        } else {
            t.save.waiting_items.remove(index);
            t.save.waiting_item_attachments.remove(item_id);
        }
        t.retire_edited_review(Some(item_id));
        t.save.content_changed();
        self.save_chat_edit(guard, id, false)
            .ok_or(WaitingItemError::NotFound)
    }

    /// Toggles durable encrypted retention for `thread_id`.
    pub fn chat_set_saved(
        &self,
        thread_id: &str,
        saved: bool,
    ) -> Result<SavedThreadView, ServiceError> {
        let mut g = self.lock_chat_writer(thread_id);
        if g.workspace_agent.thread_by_id(thread_id).is_none() {
            return Err(ServiceError::NotFound(thread_id.to_owned()));
        }
        if saved {
            g = self.apply_thread_saved(g, thread_id, true);
            if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) {
                t.save.content_changed();
            }
            g = self.save_sidecar(g, thread_id);
        } else {
            g = self.unsave(g, thread_id, true);
        }
        broadcast_workspace_update(&mut g, Some(thread_id.to_owned()));
        build_thread_view_locked(&g, thread_id)
            .ok_or_else(|| ServiceError::NotFound(thread_id.to_owned()))
    }

    pub fn chat_start_turn_scoped(
        &self,
        scope: &SaveAckScope,
        expected_draft_rev: u64,
        req_id: &str,
        prompt: &str,
    ) -> Result<StartTurnResult, StartTurnError> {
        self.submit_saved_turn(
            scope,
            expected_draft_rev,
            req_id,
            TurnSource::Draft(prompt),
            |tid, text, turn| self.execute_turn_internal(tid, text, None, Some(turn)),
        )
    }

    pub fn chat_send_waiting_item_scoped(
        &self,
        scope: &SaveAckScope,
        item_id: &str,
        expected_rev: u64,
        req_id: &str,
    ) -> Result<StartTurnResult, StartTurnError> {
        self.submit_saved_turn(
            scope,
            expected_rev,
            req_id,
            TurnSource::Waiting(item_id),
            |tid, text, turn| self.execute_turn_internal(tid, text, None, Some(turn)),
        )
    }

    pub(super) fn resume_saved_cloud_turn(
        &self,
        turn: &SavedTurn,
        prompt: &str,
        review: (u64, u64),
    ) -> Result<WorkspaceAgentSnapshot, ServiceError> {
        let source = match turn.item_id.as_deref() {
            Some(id) => TurnSource::Waiting(id),
            None => TurnSource::Draft(prompt),
        };
        match self.submit_saved_turn(
            &turn.scope,
            turn.expected_rev,
            &turn.req_id,
            source,
            |id, text, current| self.execute_turn_internal(id, text, Some(review), Some(current)),
        ) {
            Ok(_) | Err(StartTurnError::AwaitingDisclosure(_)) => {
                Ok(self.workspace_agent_snapshot())
            }
            Err(err) => Err(ServiceError::ExecutionBlocked(err.to_string())),
        }
    }

    fn submit_saved_turn(
        &self,
        scope: &SaveAckScope,
        expected_rev: u64,
        raw_req_id: &str,
        source: TurnSource<'_>,
        dispatch: impl FnOnce(&str, &str, &SavedTurn) -> Result<TurnSubmissionOutcome, ServiceError>,
    ) -> Result<StartTurnResult, StartTurnError> {
        let id = scope.thread_id.as_str();
        let req_id = normalize_req_id(raw_req_id);
        let guard = self
            .lock_chat_scope(scope)
            .ok_or(StartTurnError::NotFound)?;
        let thread = guard
            .workspace_agent
            .thread_by_id(id)
            .ok_or(StartTurnError::NotFound)?;
        let busy = thread.run_state.is_active();
        if let Some(prior) = thread.save.find_accepted_turn(&req_id).cloned() {
            return accepted_result(&guard, id, &prior, true);
        }
        if thread.save.in_flight_turn.is_some() || busy {
            return Err(StartTurnError::Busy);
        }

        let queued_text;
        let (prompt, pending) = match source {
            TurnSource::Draft(prompt) => {
                thread
                    .save
                    .check_draft(expected_rev, &thread.draft)
                    .map_err(StartTurnError::DraftConflict)?;
                (prompt.trim(), None)
            }
            TurnSource::Waiting(item_id) => {
                let index = thread
                    .save
                    .waiting_index(item_id, expected_rev)
                    .map_err(StartTurnError::WaitingConflict)?;
                let items = &thread.save.waiting_items;
                queued_text = items[index].text.trim().to_owned();
                let pending = PendingWaitingSend {
                    item: items[index].clone(),
                    original_index: index,
                    prev_item_id: items[..index].last().map(|item| item.id.clone()),
                    next_item_id: items.get(index + 1).map(|item| item.id.clone()),
                    req_id: req_id.clone(),
                    consumed_from_queue: false,
                };
                (queued_text.as_str(), Some(pending))
            }
        };
        if prompt.is_empty() {
            return Err(StartTurnError::EmptyPrompt);
        }
        let turn = SavedTurn::reserve(self, guard, scope, req_id, expected_rev, prompt, pending)?;
        let outcome = dispatch(id, prompt, &turn);
        self.finish_saved_turn(turn, outcome)
    }

    fn accept_turn(
        t: &mut ConversationThread,
        turn: SavedTurn,
        run_gen: u64,
        pending: Option<PendingWaitingSend>,
        guarded_draft: Option<String>,
    ) -> AcceptedTurnRecord {
        let run_id = format!("run-{}", Uuid::new_v4().simple());
        let turn_id = last_message_id(t, "user").unwrap_or(run_gen);
        let active = t.active_run_generation == run_gen && t.run_state.is_active();
        let partial = if active {
            let seq = t.save.stream_seq;
            last_message_id(t, "assistant")
                .and_then(|id| capture_partial_turn_from_thread(t, run_gen, id, seq))
        } else {
            None
        };
        let not_sent = t.save.not_sent_run_gens.remove(&run_gen);
        let draft_consumed =
            pending.is_none() && !not_sent && t.save.draft_rev == turn.expected_rev;
        if let Some(mut pending) = pending {
            // Never consume an independent draft or a newer edit of this question.
            let item_id = &pending.item.id;
            if let Some(pos) = t
                .save
                .waiting_items
                .iter()
                .position(|w| w.id == *item_id && w.rev == turn.expected_rev)
            {
                if not_sent {
                    let item = &mut t.save.waiting_items[pos];
                    item.rev = item.rev.saturating_add(1);
                } else {
                    t.save.waiting_items.remove(pos);
                    pending.consumed_from_queue = true;
                    if !active {
                        t.save.waiting_item_attachments.remove(item_id);
                    }
                }
            }
            if active && !not_sent {
                t.save.pending_waiting_sends.insert(run_gen, pending);
            }
        }
        if draft_consumed {
            t.draft.clear();
            t.save.draft_rev = t.save.draft_rev.saturating_add(1);
        } else if let Some(draft) = guarded_draft {
            t.draft = draft;
        }
        if !t.save.pending_waiting_sends.is_empty() {
            t.save.in_flight_draft = Some(t.draft.clone());
        }
        let receipt = AcceptedTurnRecord {
            req_id: turn.req_id,
            run_id,
            turn_id,
            run_gen,
        };
        if not_sent {
            t.save.accepted_turns.retain(|r| r.req_id != receipt.req_id);
        } else {
            if active {
                t.save.active_run_id = Some(receipt.run_id.clone());
                t.save.active_turn_id = Some(turn_id);
                t.save.active_run_gen = run_gen;
                t.save.last_stream_checkpoint_at = StreamCheckpoint(None);
                t.save.last_stream_update = StreamCheckpoint(None);
                t.save.partial_turn = partial;
            }
            t.save.record_accepted_turn(receipt.clone());
        }
        t.save.content_changed();
        receipt
    }

    /// Save the user message, consumed files and request identity together before the worker can start.
    pub(super) fn accept_chat_dispatch<'a>(
        &'a self,
        mut g: ChatGuard<'a>,
        id: &str,
        cancel: &super::ActiveRunCancel,
        asst_msg_id: u64,
        consume_attachments: bool,
    ) -> Result<(ChatGuard<'a>, Vec<ChatAttachment>), ServiceError> {
        let run_gen = cancel.run_gen;
        let policy_epoch = g.meta.policy_epoch;
        let t = g.workspace_agent.require_thread(id)?;
        let scope = scope_for_thread(&g, t);
        let epoch = t.gate_store_epoch;
        let grant = g
            .workspace_agent
            .project_grant(t)
            .map(|p| (p.id.clone(), p.generation));
        let t = g
            .workspace_agent
            .thread_mut_by_id(id)
            .ok_or_else(|| ServiceError::NotFound(id.to_owned()))?;
        let pending = t.save.in_flight_waiting_send.take();
        let draft = t.save.in_flight_draft.take();
        let files = if consume_attachments {
            std::mem::take(&mut t.attachments)
        } else {
            pending
                .as_ref()
                .map(|p| waiting_attachments_for_item(&t.save, &p.item.id))
                .unwrap_or_default()
        };
        let user = user_message_before(t, asst_msg_id)
            .expect("begin_async_turn inserted the prompt")
            .clone();
        if !files.is_empty() {
            t.save.sent_files.insert(
                user.id,
                files
                    .iter()
                    .map(|f| SentFile {
                        id: f.id.clone(),
                        name: basename(&f.filename),
                    })
                    .collect(),
            );
        }
        let reservation = t.save.in_flight_turn.take();
        let queued = pending.is_some();
        if let Some(turn) = reservation.clone() {
            Self::accept_turn(t, turn, run_gen, pending, draft.clone());
        } else {
            t.save.active_run_gen = run_gen;
            t.save.partial_turn =
                capture_partial_turn_from_thread(t, run_gen, asst_msg_id, t.save.stream_seq);
            t.save.draft_changed();
        }
        let seq = t.save.latest_snapshot_seq;
        let draft_rev = t.save.draft_rev;
        g = self.save_sidecar(g, id);

        // Stop and policy changes can run while the chat writer is off-lock. Never
        // release a replacement's handle or undo work in another history.
        let wa = &g.workspace_agent;
        let stale = || ServiceError::ExecutionBlocked("This request is no longer active.".into());
        if !wa
            .active_cancels
            .get(id)
            .is_some_and(|live| Arc::ptr_eq(&live.cancelled, &cancel.cancelled))
        {
            return Err(stale());
        }
        let Some(t) = wa.thread_by_id(id).filter(|t| {
            t.active_run_generation == run_gen
                && t.save.active_run_gen == run_gen
                && t.thread_generation == scope.thread_gen
                && t.gate_store_epoch == epoch
                && !wa.gate_store.is_tombstoned(id)
        }) else {
            let wa = &mut g.workspace_agent;
            wa.active_cancels.remove(id);
            if let Some(thread) = wa.thread_by_id(id)
                && thread.active_run_generation == run_gen
                && thread.run_state == AgentRunState::Stopping
            {
                wa.finish_stop(id, run_gen, Ok("Stopped before sending."));
                broadcast_workspace_update(&mut g, Some(id.to_owned()));
            }
            return Err(stale());
        };
        let permitted = matches_scope(&g, &scope)
            && !g.meta.locked
            && g.meta.policy_epoch == policy_epoch
            && g.preferences.revision_counter == t.preference_audit.preference_revision
            && t.mode == user.mode
            && (t.mode != ChatMode::Agent
                || grant.as_ref().is_some_and(|(id, generation)| {
                    t.project_grant_id.as_ref() == Some(id)
                        && wa.current_grant(id, *generation).is_some()
                }));
        if permitted
            && !cancel.is_cancelled()
            && t.run_state == AgentRunState::Preparing
            && t.save.draft_rev == draft_rev
            && t.save.latest_snapshot_seq == seq
            && t.save.acked_snapshot_seq == seq
            && t.save.last_save_error.is_none()
        {
            let dispatched = if consume_attachments {
                files
            } else {
                Vec::new()
            };
            if reservation.is_some() {
                let has_files = !dispatched.is_empty() || t.save.sent_files.contains_key(&user.id);
                crate::domains::quill::sent(&mut g, id, run_gen, &user, queued, has_files);
            }
            return Ok((g, dispatched));
        }

        let wa = &mut g.workspace_agent;
        wa.active_cancels.remove(id);
        let t = wa.thread_mut_by_id(id).unwrap();
        t.remove_messages_from(user.id);
        if consume_attachments && t.save.draft_rev == draft_rev {
            t.attachments = files;
            t.draft = draft.unwrap_or(user.content);
            t.save.draft_changed();
        }
        // The caller still owns the reservation. No worker will report an exit.
        t.save.in_flight_turn = reservation;
        let reason = if cancel.is_cancelled() {
            let reason = "Stopped before sending.";
            wa.finish_stop(id, run_gen, Ok(reason));
            reason
        } else {
            let reason = "Nothing was sent. Review your draft or queue.";
            t.mark_needs_review(reason.into(), None);
            reason
        };
        g = self.save_chat(g, id, |g| {
            on_run_terminal_locked(g, id, run_gen, None, RunTerminalKind::NotSent)
        });
        broadcast_workspace_update(&mut g, Some(id.to_owned()));
        Err(ServiceError::ExecutionBlocked(reason.into()))
    }

    pub(crate) fn checkpoint_chat_tool(
        &self,
        id: &str,
        run_gen: u64,
        call_id: &str,
        name: &str,
        result: Option<&str>,
    ) -> Result<(), String> {
        let mut g = self.lock_chat_writer(id);
        let stale = "This tool call is no longer active.";
        let live = |g: &ServiceInner| {
            !g.meta.locked
                && g.workspace_agent
                    .active_cancels
                    .get(id)
                    .is_some_and(|cancel| cancel.run_gen == run_gen && !cancel.is_cancelled())
        };
        if result.is_none() && (!live(&g) || call_id.trim().is_empty()) {
            return Err(stale.into());
        }
        let thread = g
            .workspace_agent
            .thread_by_id(id)
            .filter(|t| t.active_run_generation == run_gen)
            .ok_or(stale)?;
        let scope = scope_for_thread(&g, thread);
        let t = g.workspace_agent.thread_mut_by_id(id).unwrap();
        let user_msg_id = t
            .save
            .partial_turn
            .as_ref()
            .filter(|pt| pt.run_gen == run_gen)
            .map(|pt| pt.user_msg_id)
            .ok_or(stale)?;
        let steps = &mut t.save.tool_steps;
        let step = steps
            .iter_mut()
            .find(|s| s.run_gen == run_gen && s.call_id == call_id);
        match (step, result) {
            (None, None) => steps.push(ToolStep {
                run_gen,
                user_msg_id,
                call_id: call_id.to_owned(),
                name: name.to_owned(),
                result: None,
            }),
            (Some(step), Some(text)) if step.name == name && step.result.is_none() => {
                step.result = Some(text.to_owned());
            }
            _ => return Err("The tool call changed or was already handled.".into()),
        }
        t.save.content_changed();
        let seq = t.save.latest_snapshot_seq;
        g = self.save_sidecar(g, id);
        if !matches_scope(&g, &scope) {
            return Err(stale.into());
        }
        let t = g.workspace_agent.thread_by_id(id).unwrap();
        if t.save.acked_snapshot_seq < seq || t.save.last_save_error.is_some() {
            if result.is_none() {
                let t = g.workspace_agent.thread_mut_by_id(id).unwrap();
                t.save
                    .tool_steps
                    .retain(|s| s.run_gen != run_gen || s.call_id != call_id);
                t.save.content_changed();
                return Err("The tool didn’t run.".into());
            }
            return Err("Tool result received. Review it before continuing.".into());
        }
        if !live(&g) || t.active_run_generation != run_gen {
            return Err(stale.into());
        }
        Ok(())
    }

    fn finish_saved_turn(
        &self,
        turn: SavedTurn,
        outcome: Result<TurnSubmissionOutcome, ServiceError>,
    ) -> Result<StartTurnResult, StartTurnError> {
        let thread_id = turn.scope.thread_id.as_str();
        let mut g = self.lock_chat_writer(thread_id);
        let scope_ok = unlocked_matches_scope(&g, &turn.scope);
        // Async admission records and saves the turn before it hands work to a worker.
        if scope_ok
            && let Ok(TurnSubmissionOutcome::Dispatched { run_gen, .. }) = &outcome
            && let Some(t) = g.workspace_agent.thread_by_id(thread_id)
        {
            if let Some(record) = t
                .save
                .find_accepted_turn(&turn.req_id)
                .filter(|r| r.run_gen == *run_gen)
            {
                return accepted_result(&g, thread_id, record, false);
            }
            if t.save.in_flight_turn.is_none()
                && t.active_run_generation == *run_gen
                && let AgentRunState::NeedsReview { reason } = &t.run_state
            {
                return Err(StartTurnError::Rejected(reason.clone()));
            }
        }
        // Release only our reservation, even if a lock or restart invalidated the send.
        let t = g
            .workspace_agent
            .thread_mut_by_id(thread_id)
            .filter(|t| t.save.in_flight_turn.as_ref() == Some(&turn))
            .ok_or(StartTurnError::NotFound)?;
        t.save.in_flight_turn = None;
        let pending = t.save.in_flight_waiting_send.take();
        let guarded_draft = t.save.in_flight_draft.take();
        if !scope_ok {
            return Err(StartTurnError::NotFound);
        }
        let run_gen = match outcome {
            Ok(TurnSubmissionOutcome::Dispatched { run_gen, .. }) => run_gen,
            other => {
                if let Some(draft) = guarded_draft {
                    t.draft = draft;
                }
                if !t.save.pending_waiting_sends.is_empty() {
                    t.save.in_flight_draft = Some(t.draft.clone());
                }
                if other.is_err()
                    && let Some(err) = &t.save.last_save_error
                {
                    return Err(StartTurnError::Storage(err.clone()));
                }
                return Err(map_non_dispatch_outcome(other));
            }
        };
        let AcceptedTurnRecord {
            run_id, turn_id, ..
        } = Self::accept_turn(t, turn.clone(), run_gen, pending, guarded_draft);
        let thread = self
            .save_chat_edit(g, thread_id, false)
            .ok_or(StartTurnError::NotFound)?;
        Ok(StartTurnResult {
            thread_id: thread_id.to_owned(),
            run_id,
            turn_id,
            run_gen,
            deduplicated: false,
            thread,
        })
    }

    /// Stops `run_id` on `thread_id` (fenced to `run_id`; a stale `run_id` is a no-op).
    /// Preserves queued waiting items and the independent draft.
    pub fn chat_stop_run(&self, thread_id: &str, run_id: &str) -> Option<SavedThreadView> {
        let mut g = self.lock_inner();
        let t = g.workspace_agent.thread_by_id(thread_id)?;
        if t.save.active_run_id.as_deref() == Some(run_id) {
            let generation = t.save.active_run_gen;
            // The saved ID can outlive its run. Always return the current view to the caller.
            let _ = super::stop_thread_run_locked(&mut g, thread_id, Some(generation));
        }
        build_thread_view_locked(&g, thread_id)
    }

    /// Retries a failed change to encrypted retention,
    /// a failed `.gatestore.sealed` transcript write (only when idle), and/or the `.draft.sealed`
    /// sidecar write. Sidecar-only failures never append duplicate transcript snapshots.
    pub fn chat_retry_save(&self, thread_id: &str) -> Option<SavedThreadView> {
        let scope = self.chat_get_thread(thread_id)?.scope;
        self.chat_retry_save_scoped(&scope)
    }

    pub fn chat_retry_save_scoped(&self, scope: &SaveAckScope) -> Option<SavedThreadView> {
        let thread_id = scope.thread_id.as_str();
        let mut g = self.retry_chat(self.lock_chat_scope(scope)?, thread_id);
        if !unlocked_matches_scope(&g, scope) {
            return None;
        }
        broadcast_workspace_update(&mut g, Some(thread_id.to_owned()));
        build_thread_view_locked(&g, thread_id)
    }

    /// Lists outstanding writes, including failed requests to start or stop saving a chat.
    pub fn chat_pending_save_targets(&self) -> Vec<FlushSaveTarget> {
        let g = self.lock_inner();
        pending_save_targets_locked(&g)
    }

    /// Flushes all requested `(thread_id, target_snapshot_seq)` entries (or every thread with
    /// pending/errored saves when `targets` is empty) and reports per-thread outcomes without
    /// hiding failures.
    pub fn chat_flush_pending_saves(&self, targets: &[FlushSaveTarget]) -> Vec<FlushSaveResult> {
        let effective_targets = if targets.is_empty() {
            self.chat_pending_save_targets()
        } else {
            targets.to_vec()
        };

        let mut results = Vec::with_capacity(effective_targets.len());
        for target in effective_targets {
            let mut g = self.lock_chat_writer(&target.thread_id);
            let id = &target.thread_id;
            let unavailable = || FlushSaveResult {
                thread_id: id.clone(),
                target_snapshot_seq: target.target_snapshot_seq,
                acked_snapshot_seq: 0,
                latest_snapshot_seq: 0,
                ok: false,
                error: Some("Conversation changed during save.".into()),
            };
            let Some(t) = g.workspace_agent.thread_by_id(id) else {
                results.push(unavailable());
                continue;
            };
            let scope = scope_for_thread(&g, t);
            let wa = &g.workspace_agent;
            let need_retry = thread_has_pending_save(t, wa.paranoid_mode)
                || (t.saved
                    && !wa.paranoid_mode
                    && (wa.gate_store.session_error(id).is_some()
                        || t.save.acked_snapshot_seq < target.target_snapshot_seq));
            if need_retry {
                g = self.retry_chat(g, id);
            }
            let Some(t) = g
                .workspace_agent
                .thread_by_id(id)
                .filter(|t| scope_for_thread(&g, t) == scope)
            else {
                results.push(unavailable());
                continue;
            };
            let s = &t.save;
            let acked = s.acked_snapshot_seq;
            let latest = s.latest_snapshot_seq;
            let err = effective_save_error(t);
            let ok = err.is_none()
                && s.pending_retention.is_none()
                && (!t.saved
                    || g.workspace_agent.paranoid_mode
                    || acked >= target.target_snapshot_seq.max(latest));
            results.push(FlushSaveResult {
                thread_id: target.thread_id,
                target_snapshot_seq: target.target_snapshot_seq,
                acked_snapshot_seq: acked,
                latest_snapshot_seq: latest,
                ok,
                error: err,
            });
        }
        results
    }

    /// Deletes `thread_id` while enforcing explicit review of every unresolved project-file
    /// operation. Refuses deletion and returns `UnreviewedOperations` if any unresolved operation
    /// ID is absent from `policy.reviewed_op_ids`.
    pub fn chat_delete_thread(
        &self,
        thread_id: &str,
        policy: DeleteThreadPolicy,
    ) -> Result<WorkspaceAgentSnapshot, DeleteThreadError> {
        let mut g = self.lock_chat_writer(thread_id);
        if g.meta.locked {
            return Err(DeleteThreadError::Storage(
                "Cloak is locked; unlock before deleting a conversation.".into(),
            ));
        }
        let wa = &mut g.workspace_agent;
        if wa.thread_by_id(thread_id).is_none() {
            return Err(DeleteThreadError::NotFound);
        }
        let mut matching_commits = wa
            .commit_intents
            .list_unresolved_intents()
            .map_err(DeleteThreadError::Storage)?;
        matching_commits.retain(|commit| commit.thread_id == thread_id);
        let ops = matching_commits
            .iter()
            .map(|commit| commit.operation.clone())
            .collect();
        let live_op_ids = unresolved_ops(wa, thread_id, ops);
        let reviewed: BTreeSet<&str> = policy.reviewed_op_ids.iter().map(String::as_str).collect();
        let unreviewed: Vec<String> = live_op_ids
            .iter()
            .filter(|id| !reviewed.contains(id.as_str()))
            .cloned()
            .collect();
        if !unreviewed.is_empty() {
            return Err(DeleteThreadError::UnreviewedOperations { op_ids: unreviewed });
        }

        wa.halt_thread_run(thread_id, "thread_deleted");
        if let Err(err) = wa.gate_store.tombstone_delete_session(thread_id) {
            let msg = err.to_string();
            if let Some(t) = wa.thread_mut_by_id(thread_id) {
                t.persistence_error = Some(msg.clone());
                t.updated_at = short_now();
            }
            return Err(DeleteThreadError::Storage(msg));
        }

        // Deletion is committed. Keep any records that could not be discarded available for recovery.
        if policy.action == DeleteThreadAction::DiscardRecoveryRecord {
            let mut failed = BTreeSet::new();
            for op in &live_op_ids {
                if wa.commit_intents.clear_intent(op).is_err() {
                    failed.insert(op.as_str());
                }
            }
            if !failed.is_empty() {
                wa.gate_store.report_recovery_error(
                    "Chat deleted. Some file recovery records could not be removed.".into(),
                );
            }
            matching_commits.retain(|c| failed.contains(c.operation.as_str()));
            wa.orphaned_recovery
                .retain(|r| r.thread_id != thread_id || failed.contains(r.operation_id.as_str()));
        }
        for commit in &matching_commits {
            if !wa
                .orphaned_recovery
                .iter()
                .any(|r| r.operation_id == commit.operation)
            {
                wa.orphaned_recovery
                    .push(OrphanedRecoveryRecord::from_commit(
                        commit,
                        &commit.reconcile_interrupted(),
                    ));
            }
        }

        wa.reconciled_intent_ops.remove(thread_id);
        crate::domains::preferences::clear_chat_notes_for_thread(&mut g, thread_id);
        let trace_data_dir = super::active_data_dir(&g);
        remove_exported_near_trace_if_present(&trace_data_dir, thread_id);
        let wa = &mut g.workspace_agent;
        wa.before_paranoid.remove(thread_id);
        wa.deleted_thread_ids.insert(thread_id.to_owned());
        let removed_rev: u64 = wa
            .threads
            .iter()
            .filter(|t| t.id == thread_id)
            .map(|t| t.search_content_rev)
            .fold(0u64, u64::wrapping_add);
        wa.threads.retain(|t| t.id != thread_id);
        wa.search_revision = wa.search_revision.wrapping_add(removed_rev).wrapping_add(1);
        if wa.threads.is_empty() {
            let saved = wa.default_saved();
            let choice = wa.resolve_default_local_model_choice();
            let fresh = new_empty_thread("New conversation", ChatMode::Ask, saved, None, choice);
            let _ = wa.insert_and_activate_thread(fresh, 0);
        } else if wa.active_thread_id == thread_id {
            wa.active_thread_id = wa.threads[0].id.clone();
        }
        wa.sync_worker_contract_for_active();
        let displaced = wa.take_agent_session(thread_id);
        crate::domains::quill::remove_thread(&mut g, thread_id);
        let snap = finish_ws_update(&mut g, None);
        drop(g);
        self.dispose_opt_agent_session(displaced);
        Ok(snap)
    }

    /// Lists unresolved recovery records retained from deleted conversations (side-effect free).
    pub fn chat_list_orphaned_recovery(&self) -> Vec<OrphanedRecoveryRecord> {
        self.lock_inner().workspace_agent.orphaned_recovery.clone()
    }

    /// Lists all saved, non-pending-save NEAR Ask threads for opt-in Trace Commons export
    /// (strictly side-effect free).
    pub fn chat_list_near_exportable_threads(&self) -> Vec<Arc<ConversationThread>> {
        let g = self.lock_inner();
        if g.meta.locked || g.workspace_agent.paranoid_mode {
            return Vec::new();
        }
        g.workspace_agent
            .threads
            .iter()
            .filter(|t| {
                t.saved
                    && t.gate_store_seq > 0
                    && t.mode == ChatMode::Ask
                    && t.effective_route_id() == "near"
                    && is_valid_trace_thread_id(&t.id)
                    && !thread_has_pending_save(t, g.workspace_agent.paranoid_mode)
            })
            .cloned()
            .collect()
    }

    /// Returns recent live NEAR hardware/signature proofs across unlocked threads (side-effect free).
    pub fn list_recent_near_turn_proofs(
        &self,
        limit: usize,
    ) -> Vec<(String, String, String, TurnNearProof)> {
        let g = self.lock_inner();
        if g.meta.locked {
            return Vec::new();
        }
        let mut out = Vec::new();
        for thread in &g.workspace_agent.threads {
            for r in thread.turn_receipts.iter().rev() {
                if let Some(proof) = &r.near_proof {
                    out.push((
                        r.turn_id.clone(),
                        r.timestamp.clone(),
                        r.answering_model.clone(),
                        proof.clone(),
                    ));
                }
            }
        }
        out.truncate(limit);
        out
    }
}

fn is_valid_trace_thread_id(id: &str) -> bool {
    id.strip_prefix("thr-")
        .is_some_and(|hex| hex.len() == 10 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        || Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
}

fn remove_exported_near_trace_if_present(data_dir: &Path, thread_id: &str) {
    if !is_valid_trace_thread_id(thread_id) {
        return;
    }
    let dir = data_dir.join("Traces");
    if cloak_core::storage::reject_symlink_path(&dir).is_err() || !dir.is_dir() {
        return;
    }
    let path = dir.join(format!("{thread_id}.json"));
    if cloak_core::storage::reject_symlink_path(&path).is_ok() && path.is_file() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod saved_chat_rev1_1_tests {
    use super::*;
    use crate::domains::types::ServiceEventKind;
    use crate::domains::workspace_agent::TurnPreferenceAudit;
    use crate::domains::workspace_agent::project_commit::{FileChange, FileContent, ProjectRoot};
    use std::fs;
    use tempfile::TempDir;

    impl DesktopService {
        fn chat_scope(&self, thread_id: &str) -> Option<SaveAckScope> {
            let g = self.lock_inner();
            Some(scope_for_thread(
                &g,
                g.workspace_agent.thread_by_id(thread_id)?,
            ))
        }

        fn chat_edit_draft(
            &self,
            thread_id: &str,
            expected_draft_rev: u64,
            text: &str,
        ) -> Result<SavedThreadView, EditDraftError> {
            let scope = self.chat_scope(thread_id).ok_or(EditDraftError::NotFound)?;
            self.chat_edit_draft_scoped(&scope, expected_draft_rev, text)
        }

        fn chat_queue_draft(
            &self,
            thread_id: &str,
            expected_draft_rev: u64,
        ) -> Result<SavedThreadView, QueueDraftError> {
            let scope = self
                .chat_scope(thread_id)
                .ok_or(QueueDraftError::NotFound)?;
            self.chat_queue_draft_scoped(&scope, expected_draft_rev)
                .map_err(|err| match err {
                    StartTurnError::DraftConflict(c) => QueueDraftError::DraftConflict(c),
                    StartTurnError::EmptyPrompt => QueueDraftError::EmptyDraft,
                    _ => QueueDraftError::NotFound,
                })
        }

        fn chat_edit_waiting_item(
            &self,
            thread_id: &str,
            item_id: &str,
            expected_rev: u64,
            text: &str,
        ) -> Result<SavedThreadView, WaitingItemError> {
            let scope = self
                .chat_scope(thread_id)
                .ok_or(WaitingItemError::NotFound)?;
            self.chat_edit_waiting_item_scoped(&scope, item_id, expected_rev, text)
        }

        fn chat_remove_waiting_item(
            &self,
            thread_id: &str,
            item_id: &str,
            expected_rev: u64,
        ) -> Result<SavedThreadView, WaitingItemError> {
            let scope = self
                .chat_scope(thread_id)
                .ok_or(WaitingItemError::NotFound)?;
            self.chat_remove_waiting_item_scoped(&scope, item_id, expected_rev)
        }

        fn chat_message_status(
            &self,
            thread_id: &str,
            msg_id: u64,
        ) -> Option<MessageCompletionStatus> {
            let g = self.lock_inner();
            message_by_id(g.workspace_agent.thread_by_id(thread_id)?, msg_id)?.completion_status
        }

        fn chat_start_turn(
            &self,
            thread_id: &str,
            expected_draft_rev: u64,
            req_id: &str,
            prompt: &str,
        ) -> Result<StartTurnResult, StartTurnError> {
            let scope = self.chat_scope(thread_id).ok_or(StartTurnError::NotFound)?;
            self.chat_start_turn_scoped(&scope, expected_draft_rev, req_id, prompt)
        }

        fn chat_start_turn_impl(
            &self,
            scope: &SaveAckScope,
            expected_draft_rev: u64,
            raw_req_id: &str,
            prompt: &str,
            dispatch: impl FnOnce(&str, &str, &SavedTurn) -> Result<TurnSubmissionOutcome, ServiceError>,
        ) -> Result<StartTurnResult, StartTurnError> {
            self.submit_saved_turn(
                scope,
                expected_draft_rev,
                raw_req_id,
                TurnSource::Draft(prompt),
                dispatch,
            )
        }

        fn chat_send_waiting_item(
            &self,
            thread_id: &str,
            item_id: &str,
            expected_rev: u64,
            req_id: &str,
        ) -> Result<StartTurnResult, StartTurnError> {
            let scope = self.chat_scope(thread_id).ok_or(StartTurnError::NotFound)?;
            self.chat_send_waiting_item_scoped(&scope, item_id, expected_rev, req_id)
        }

        fn chat_send_waiting_item_impl(
            &self,
            scope: &SaveAckScope,
            item_id: &str,
            expected_rev: u64,
            raw_req_id: &str,
            dispatch: impl FnOnce(&str, &str, &SavedTurn) -> Result<TurnSubmissionOutcome, ServiceError>,
        ) -> Result<StartTurnResult, StartTurnError> {
            self.submit_saved_turn(
                scope,
                expected_rev,
                raw_req_id,
                TurnSource::Waiting(item_id),
                dispatch,
            )
        }
    }

    fn open_test_service() -> (TempDir, DesktopService, String) {
        let dir = TempDir::new().expect("temp dir");
        let svc = DesktopService::open_production(dir.path(), None).expect("open service");
        let tid = svc.workspace_agent_snapshot().active_thread_id;
        let _ = svc.chat_set_saved(&tid, true).expect("set saved");
        (dir, svc, tid)
    }

    fn simulate_local_dispatch(
        svc: &DesktopService,
        tid: &str,
        text: &str,
    ) -> Result<TurnSubmissionOutcome, ServiceError> {
        let mut g = svc.lock_inner();
        let (run_gen, _user_msg, _asst_id) = g.workspace_agent.begin_async_turn(
            tid,
            ChatMode::Ask,
            text,
            ("local", Some("test-local"), "Test Local"),
            TurnPreferenceAudit::default(),
            None,
        )?;
        let snap = g.workspace_agent.snapshot(&g.meta);
        Ok(TurnSubmissionOutcome::Dispatched {
            thread_id: tid.to_owned(),
            run_gen,
            snapshot: Box::new(snap),
        })
    }

    #[test]
    fn agent_attachments_require_complete_text_and_stay_out_of_messages_and_retries() {
        use crate::domains::workspace_agent::{
            AGENT_REFERENCE_HEADER, restore_unsent_draft, validate_agent_attachments,
        };

        let (_dir, svc, tid) = open_test_service();
        svc.workspace_set_mode(ChatMode::Agent);
        svc.lock_inner()
            .workspace_agent
            .thread_mut_by_id(&tid)
            .unwrap()
            .apply_local_model(Some("test-local".into()), "Test Local".into());
        let v = svc.chat_edit_draft(&tid, 0, "Review").unwrap();
        let text = format!("é\n\"{}", "a".repeat(20 * 1024));
        svc.workspace_attach_bytes_to_thread(&tid, "dir\\note.txt", text.as_bytes())
            .unwrap();
        let valid = svc.chat_get_thread(&tid).unwrap();
        let chip = &valid.thread.attachments[0];
        let big = "x".repeat(32 * 1024 + 1);
        for (name, body, warning) in [
            ("a.pdf", Some("page"), None),
            ("a.png", Some("pixels"), None),
            ("a.txt", None, None),
            ("a.txt", Some("a\0b"), None),
            ("a.txt", Some("part"), Some("Truncated")),
            ("a.txt", Some("short"), None),
            ("a.txt", Some(big.as_str()), None),
            ("a.txt", Some(&big[..32 * 1024 - 1]), None),
        ] {
            let mut bad = chip.clone();
            bad.filename = name.into();
            bad.text_content = body.map(str::to_owned);
            bad.byte_len = body.unwrap_or_default().len() as u64 + u64::from(body == Some("short"));
            bad.warning = warning.map(str::to_owned);
            svc.lock_inner()
                .workspace_agent
                .thread_mut_by_id(&tid)
                .unwrap()
                .attachments = vec![bad];
            let before = svc.chat_get_thread(&tid).unwrap();
            assert!(matches!(
                svc.chat_queue_draft_scoped(&v.scope, valid.draft_rev),
                Err(StartTurnError::Rejected(_))
            ));
            assert!(matches!(
                svc.chat_start_turn_scoped(&v.scope, valid.draft_rev, "try", "Review"),
                Err(StartTurnError::Rejected(_))
            ));
            assert_eq!(svc.chat_get_thread(&tid).unwrap(), before);
        }
        svc.lock_inner()
            .workspace_agent
            .thread_mut_by_id(&tid)
            .unwrap()
            .attachments = vec![chip.clone()];
        let q = svc
            .chat_queue_draft_scoped(&v.scope, valid.draft_rev)
            .unwrap();
        let mut g = svc.lock_inner();
        let chips = waiting_attachments_for_item(&q.thread.save, &q.waiting_items[0].id);
        let json = validate_agent_attachments(&g, &q.thread, &chips, "Review")
            .unwrap()
            .unwrap();
        let (_, msg, _) = g
            .workspace_agent
            .begin_async_turn(
                &tid,
                ChatMode::Agent,
                "Review",
                ("local", Some("test-local"), "Test Local"),
                TurnPreferenceAudit::default(),
                None,
            )
            .unwrap();
        let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
        let prompt = t.agent_turn_prompt(&msg.content, Some(&json));
        let data: serde_json::Value =
            serde_json::from_str(prompt.split_once(AGENT_REFERENCE_HEADER).unwrap().1).unwrap();
        assert_eq!(
            data,
            serde_json::json!([{"basename":"note.txt","sha256":sha256_hex(text.as_bytes()),
            "bytes":text.len(),"text":text}])
        );
        assert_eq!(t.messages[0].content, "Review");
        restore_unsent_draft(t, &prompt);
        assert_eq!(t.draft, "Review");
    }

    #[test]
    fn chip_revisions_and_scoped_mutations_reject_stale_writers() {
        let (_dir, svc, tid) = open_test_service();
        let v = svc.chat_edit_draft(&tid, 0, "keep").unwrap();
        svc.workspace_attach_bytes_to_thread(&tid, "a.txt", b"one")
            .unwrap();
        let attached = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(attached.draft_rev, v.draft_rev + 1);
        assert!(matches!(
            svc.chat_start_turn_scoped(&v.scope, v.draft_rev, "old", "keep"),
            Err(StartTurnError::DraftConflict(_))
        ));
        svc.workspace_remove_attachment(&attached.thread.attachments[0].id);
        let removed = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(removed.draft_rev, attached.draft_rev + 1);
        let mut stale = v.scope.clone();
        stale.thread_gen += 1;
        assert!(
            svc.chat_edit_draft_scoped(&stale, removed.draft_rev, "lost")
                .is_err()
        );
        assert!(
            svc.chat_queue_draft_scoped(&stale, removed.draft_rev)
                .is_err()
        );
        assert_eq!(svc.chat_get_thread(&tid).unwrap(), removed);
        let queued = svc
            .chat_queue_draft_scoped(&v.scope, removed.draft_rev)
            .unwrap();
        let item = &queued.waiting_items[0];
        assert!(
            svc.chat_remove_waiting_item_scoped(&stale, &item.id, item.rev)
                .is_err()
        );
        svc.lock_inner().meta.locked = true;
        assert!(
            svc.chat_edit_waiting_item_scoped(&v.scope, &item.id, item.rev, "lost")
                .is_err()
        );
        assert!(
            svc.chat_send_waiting_item_scoped(&v.scope, &item.id, item.rev, "locked")
                .is_err()
        );
        assert_eq!(svc.chat_get_thread(&tid).unwrap(), queued);
    }

    #[test]
    fn waiting_item_cas_conflict_returns_current_without_clobbering() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "first question").unwrap();
        let v2 = svc.chat_queue_draft(&tid, v1.draft_rev).unwrap();
        assert_eq!(v2.draft, "");
        assert_eq!(v2.waiting_items.len(), 1);
        let wi = &v2.waiting_items[0];
        assert_eq!(wi.rev, 1);

        let v3 = svc
            .chat_edit_waiting_item(&tid, &wi.id, 1, "window A edit")
            .unwrap();
        assert_eq!(v3.waiting_items[0].rev, 2);

        let conflict = svc
            .chat_edit_waiting_item(&tid, &wi.id, 1, "window B stale edit")
            .unwrap_err();
        match conflict {
            WaitingItemError::Conflict(c) => {
                assert_eq!(c.current.as_ref().map(|w| w.rev), Some(2));
                assert_eq!(
                    c.current.as_ref().map(|w| w.text.as_str()),
                    Some("window A edit")
                );
            }
            other => panic!("expected conflict, got {other:?}"),
        }

        assert!(matches!(
            svc.chat_remove_waiting_item(&tid, &wi.id, 1),
            Err(WaitingItemError::Conflict(_))
        ));
        assert!(matches!(
            svc.chat_send_waiting_item(&tid, &wi.id, 1, "req-stale"),
            Err(StartTurnError::WaitingConflict(_))
        ));
    }

    #[test]
    fn start_turn_req_id_idempotent_after_draft_cleared_and_send_waiting_preserves_draft() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "hello world").unwrap();
        let first = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-42",
                "hello world",
                |t, p, _| simulate_local_dispatch(&svc, t, p),
            )
            .unwrap();
        assert!(!first.deduplicated);
        assert_eq!(first.thread.draft, "");
        assert_eq!(first.thread.draft_rev, v1.draft_rev + 1);

        // Retry with the same req_id after draft has cleared & rev advanced.
        let retry = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-42",
                "hello world",
                |_, _, _| panic!("duplicate req_id must not re-dispatch"),
            )
            .unwrap();
        assert!(retry.deduplicated);
        assert_eq!(retry.run_id, first.run_id);
        assert_eq!(retry.turn_id, first.turn_id);
        assert_eq!(retry.run_gen, first.run_gen);

        // Stop is fenced to the matching run_id.
        let unchanged = svc.chat_stop_run(&tid, "run-wrong").unwrap();
        assert_eq!(
            unchanged.active_run_id.as_deref(),
            Some(first.run_id.as_str())
        );
        let stopped = svc.chat_stop_run(&tid, &first.run_id).unwrap();
        assert!(stopped.active_run_id.is_none());

        // Queue a waiting item, then type an independent draft and send the waiting item.
        let vq = svc
            .chat_edit_draft(&tid, stopped.draft_rev, "queued followup")
            .unwrap();
        let vq2 = svc.chat_queue_draft(&tid, vq.draft_rev).unwrap();
        let wi = vq2.waiting_items[0].clone();
        let vd = svc
            .chat_edit_draft(&tid, vq2.draft_rev, "keep my independent draft")
            .unwrap();

        let sent = svc
            .chat_send_waiting_item_impl(&vd.scope, &wi.id, wi.rev, "req-wait-1", |t, p, turn| {
                assert!(turn.item_id.is_some());
                simulate_local_dispatch(&svc, t, p)
            })
            .unwrap();
        assert_eq!(sent.thread.draft, "keep my independent draft");
        assert_eq!(sent.thread.thread.draft, "keep my independent draft");
        assert_eq!(sent.thread.draft_rev, vd.draft_rev);
        assert!(sent.thread.waiting_items.is_empty());

        // Retrying the same waiting-item req_id after removal resolves idempotently.
        let sent_retry = svc
            .chat_send_waiting_item_impl(&vd.scope, &wi.id, wi.rev, "req-wait-1", |_, _, _| {
                panic!("duplicate waiting-item req_id must not re-dispatch")
            })
            .unwrap();
        assert!(sent_retry.deduplicated);
        assert_eq!(sent_retry.run_id, sent.run_id);
    }

    #[test]
    fn draft_only_default_title_and_tombstones_survive_restart_and_events_are_monotonic() {
        let (dir, svc, tid) = open_test_service();
        let sub = svc.subscribe_events(None);
        let v1 = svc.chat_edit_draft(&tid, 0, "unsent thought").unwrap();
        assert_eq!(v1.thread.title, "New conversation");
        let events1 = svc.drain_subscriber(&sub).unwrap();
        let seq1 = events1
            .iter()
            .find_map(|e| match &e.kind {
                ServiceEventKind::WorkspaceUpdated { event_seq, .. } => Some(*event_seq),
                _ => None,
            })
            .expect("workspace updated event_seq");
        assert!(
            events1
                .iter()
                .any(|e| matches!(&e.kind, ServiceEventKind::SaveAck { ack } if ack.ok))
        );

        let _ = svc
            .chat_edit_draft(&tid, v1.draft_rev, "unsent thought 2")
            .unwrap();
        let events2 = svc.drain_subscriber(&sub).unwrap();
        let seq2 = events2
            .iter()
            .find_map(|e| match &e.kind {
                ServiceEventKind::WorkspaceUpdated { event_seq, .. } => Some(*event_seq),
                _ => None,
            })
            .expect("second event_seq");
        assert!(seq2 > seq1);
        drop(svc);

        let reopened = DesktopService::open_production(dir.path(), None).expect("reopen");
        let restored = reopened
            .chat_get_thread(&tid)
            .expect("draft-only thread restored");
        assert_eq!(restored.draft, "unsent thought 2");
        assert_eq!(restored.acked_snapshot_seq, restored.latest_snapshot_seq);
        assert!(reopened.chat_get_thread("does-not-exist").is_none());

        // Delete with empty policy (no unresolved ops), restart, verify tombstone persists.
        let _ = reopened
            .chat_delete_thread(&tid, DeleteThreadPolicy::default())
            .expect("delete");
        drop(reopened);

        let reopened2 = DesktopService::open_production(dir.path(), None).expect("reopen 2");
        assert!(reopened2.chat_get_thread(&tid).is_none());
        assert!(
            reopened2
                .lock_inner()
                .workspace_agent
                .deleted_thread_ids
                .contains(&tid)
        );
    }

    #[test]
    fn delete_checks_reviewed_op_ids_and_keeps_orphan_recovery_off_active_thread() {
        let (dir, svc, tid) = open_test_service();
        let _ = svc.chat_edit_draft(&tid, 0, "work in progress").unwrap();
        let other_tid = svc
            .workspace_new_thread(ChatMode::Ask, None)
            .expect("unlocked new thread")
            .0;
        let _ = svc.chat_set_saved(&other_tid, true).unwrap();

        let proj_dir = dir.path().join("sample_proj");
        fs::create_dir_all(&proj_dir).unwrap();
        let project = ProjectRoot::open(proj_dir).unwrap();
        let commit = ProjectCommit {
            operation: "op-uncertain-1".into(),
            thread_id: tid.clone(),
            patch_id: "patch-1".into(),
            project,
            changes: vec![FileChange {
                path: "notes.txt".into(),
                destination: None,
                before: None,
                after: Some(FileContent {
                    text: "hello".into(),
                    mode: 0o644,
                }),
                selected: true,
            }],
            undo: false,
        };
        svc.lock_inner()
            .workspace_agent
            .commit_intents
            .record_in_progress(&commit)
            .unwrap();

        let err = svc
            .chat_delete_thread(&tid, DeleteThreadPolicy::default())
            .unwrap_err();
        assert_eq!(
            err,
            DeleteThreadError::UnreviewedOperations {
                op_ids: vec!["op-uncertain-1".into()]
            }
        );

        let _ = svc
            .chat_delete_thread(
                &tid,
                DeleteThreadPolicy {
                    reviewed_op_ids: vec!["op-uncertain-1".into()],
                    action: DeleteThreadAction::KeepRecoveryRecord,
                },
            )
            .unwrap();
        let orphans = svc.chat_list_orphaned_recovery();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].operation_id, "op-uncertain-1");
        assert!(
            svc.chat_get_thread(&other_tid)
                .unwrap()
                .thread
                .review_state
                .is_none()
        );
        drop(svc);

        let reopened = DesktopService::open_production(dir.path(), None).expect("reopen");
        let orphans_after = reopened.chat_list_orphaned_recovery();
        assert_eq!(orphans_after.len(), 1);
        assert_eq!(orphans_after[0].operation_id, "op-uncertain-1");
        let active_id = reopened.workspace_agent_snapshot().active_thread_id;
        assert!(
            reopened
                .chat_get_thread(&active_id)
                .unwrap()
                .thread
                .review_state
                .is_none()
        );
    }

    #[test]
    fn failed_flush_keeps_acked_behind_and_older_ack_never_clears_newer_failure() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "ok").unwrap();
        assert_eq!(v1.acked_snapshot_seq, v1.latest_snapshot_seq);
        let prior_acked = v1.acked_snapshot_seq;

        // Replace `<tid>.draft.sealed` with a non-empty directory so atomic rename fails reliably.
        let sidecar = dir
            .path()
            .join("gate_store")
            .join(format!("{tid}.draft.sealed"));
        fs::remove_file(&sidecar).unwrap();
        fs::create_dir_all(&sidecar).unwrap();
        fs::write(sidecar.join("blocker"), b"x").unwrap();

        let v2 = svc
            .chat_edit_draft(&tid, v1.draft_rev, "unsaved edit")
            .unwrap();
        assert!(v2.latest_snapshot_seq > prior_acked);
        assert_eq!(v2.acked_snapshot_seq, prior_acked);
        assert!(v2.last_save_error.is_some());
        assert!(v2.has_pending_save);

        let flush_fail = svc.chat_flush_pending_saves(&[FlushSaveTarget {
            thread_id: tid.clone(),
            target_snapshot_seq: v2.latest_snapshot_seq,
        }]);
        assert_eq!(flush_fail.len(), 1);
        assert!(!flush_fail[0].ok);
        assert!(flush_fail[0].error.is_some());

        // Older ack 41 must leave newer snapshot 43 pending and preserve 43's failure.
        let scope = v2.scope.clone();
        let mut meta = SavedChatThreadMeta {
            latest_snapshot_seq: 43,
            acked_snapshot_seq: 40,
            last_save_error: Some("disk full".into()),
            ..SavedChatThreadMeta::default()
        };
        let older_ok = ThreadSaveAck {
            scope: scope.clone(),
            snapshot_seq: 41,
            content_rev: 10,
            draft_rev: 10,
            ok: true,
            error: None,
        };
        assert!(meta.apply_save_ack(&older_ok, &scope));
        assert_eq!(meta.acked_snapshot_seq, 41);
        assert_eq!(meta.last_save_error.as_deref(), Some("disk full"));

        // Remove blocker and verify retry succeeds.
        fs::remove_dir_all(&sidecar).unwrap();
        let recovered = svc.chat_retry_save(&tid).unwrap();
        assert_eq!(recovered.acked_snapshot_seq, recovered.latest_snapshot_seq);
        assert!(recovered.last_save_error.is_none());
        assert!(!recovered.has_pending_save);
    }

    #[test]
    fn clearing_only_draft_or_waiting_item_removes_sidecar_before_restart() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "ephemeral draft").unwrap();
        let v2 = svc.chat_edit_draft(&tid, v1.draft_rev, "").unwrap();
        assert_eq!(v2.draft, "");
        assert_eq!(v2.acked_snapshot_seq, v2.latest_snapshot_seq);
        let sidecar = dir
            .path()
            .join("gate_store")
            .join(format!("{tid}.draft.sealed"));
        assert!(!sidecar.exists(), "cleared sidecar must be removed");
        drop(svc);

        let reopened = DesktopService::open_production(dir.path(), None).expect("reopen");
        assert!(reopened.chat_get_thread(&tid).is_none());

        let tid2 = reopened.workspace_agent_snapshot().active_thread_id;
        let _ = reopened.chat_set_saved(&tid2, true).unwrap();
        let w1 = reopened.chat_edit_draft(&tid2, 0, "only queued").unwrap();
        let w2 = reopened.chat_queue_draft(&tid2, w1.draft_rev).unwrap();
        let wi = w2.waiting_items[0].clone();
        let w3 = reopened
            .chat_remove_waiting_item(&tid2, &wi.id, wi.rev)
            .unwrap();
        assert!(w3.waiting_items.is_empty());
        assert_eq!(w3.acked_snapshot_seq, w3.latest_snapshot_seq);
        drop(reopened);

        let reopened2 = DesktopService::open_production(dir.path(), None).expect("reopen 2");
        assert!(reopened2.chat_get_thread(&tid2).is_none());
    }

    #[test]
    fn stream_checkpoint_stop_race_and_transcript_save_ack_gating() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "ask something").unwrap();
        let started = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-stream",
                "ask something",
                |t, p, _| simulate_local_dispatch(&svc, t, p),
            )
            .unwrap();
        let asst_id = started
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;

        // First chunk checkpoints immediately and bumps stream_seq without bumping draft_rev.
        {
            let mut g = svc.lock_inner();
            g.workspace_agent
                .thread_mut_by_id(&tid)
                .unwrap()
                .append_streaming_delta(asst_id, "partial chunk");
            on_stream_delta_locked(&mut g, &tid, started.run_gen, asst_id);
        }
        let mid = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(mid.stream_seq, 1);
        assert_eq!(mid.draft_rev, started.thread.draft_rev);
        assert_eq!(mid.acked_snapshot_seq, mid.latest_snapshot_seq);

        // Simulate failed `.gatestore.sealed` flush on completion: SaveAck must be ok=false and
        // partial_turn must stay durable!
        let gate_file = dir
            .path()
            .join("gate_store")
            .join(format!("{tid}.gatestore.sealed"));
        fs::create_dir_all(&gate_file).unwrap();
        fs::write(gate_file.join("blocker"), b"x").unwrap();
        {
            let mut g = svc.lock_inner();
            let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            let user_msg = t.messages[0].clone();
            let asst_msg = t.finish_streaming_message(asst_id, "final reply".into(), Vec::new());
            t.run_state = AgentRunState::Ready;
            g.workspace_agent
                .persist_completed_turn(&tid, user_msg, asst_msg, None);
            let gate_ok = g
                .workspace_agent
                .gate_store
                .status_for(&tid, true)
                .last_error
                .is_none();
            assert!(!gate_ok);
            on_run_terminal_locked(
                &mut g,
                &tid,
                started.run_gen,
                Some(asst_id),
                RunTerminalKind::Completed {
                    transcript_persisted_ok: gate_ok,
                },
            );
        }
        let after_fail = svc.chat_get_thread(&tid).unwrap();
        assert!(after_fail.active_run_id.is_none());
        assert!(after_fail.last_save_error.is_some());
        assert!(after_fail.has_pending_save);

        // Stop racing after natural completion preserves `Ready` (no revert to `Stopped`).
        let raced = svc.chat_stop_run(&tid, &started.run_id).unwrap();
        assert_eq!(raced.thread.run_state, AgentRunState::Ready);
        assert!(raced.active_run_id.is_none());

        fs::remove_dir_all(&gate_file).unwrap();
        let retried = svc.chat_retry_save(&tid).unwrap();
        assert!(retried.last_save_error.is_none());
        assert!(!retried.has_pending_save);
    }

    #[cfg(unix)]
    #[test]
    fn sigkill_after_mid_stream_save_ack_restores_partial_text_on_restart() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};

        if let Ok(child_dir) = std::env::var("CLOAK_SAVED_CHAT_SIGKILL_CHILD") {
            let svc = DesktopService::open_production(Path::new(&child_dir), None).unwrap();
            let tid = svc.workspace_agent_snapshot().active_thread_id;
            let _ = svc.chat_set_saved(&tid, true).unwrap();
            let sub = svc.subscribe_events(None);
            let v1 = svc.chat_edit_draft(&tid, 0, "tell a story").unwrap();
            let started = svc
                .chat_start_turn_impl(
                    &v1.scope,
                    v1.draft_rev,
                    "req-kill",
                    "tell a story",
                    |t, p, _| simulate_local_dispatch(&svc, t, p),
                )
                .unwrap();
            let _ = svc.drain_subscriber(&sub).unwrap();
            let asst_id = started
                .thread
                .thread
                .messages
                .iter()
                .rev()
                .find(|m| m.role == "assistant")
                .unwrap()
                .id;
            {
                let mut g = svc.lock_inner();
                g.workspace_agent
                    .thread_mut_by_id(&tid)
                    .unwrap()
                    .append_streaming_delta(asst_id, "Once upon a SIGKILL");
                on_stream_delta_locked(&mut g, &tid, started.run_gen, asst_id);
            }
            let events = svc.drain_subscriber(&sub).unwrap();
            assert!(
                events
                    .iter()
                    .any(|e| matches!(&e.kind, ServiceEventKind::SaveAck { ack } if ack.ok)),
                "expected mid-stream SaveAck ok=true"
            );
            println!("ACKED {tid}");
            std::io::stdout().flush().unwrap();
            std::thread::sleep(Duration::from_secs(30));
            return;
        }

        let dir = TempDir::new().expect("temp dir");
        let exe = std::env::current_exe().expect("current test exe");
        let mut child = Command::new(exe)
            .args([
                "--exact",
                concat!(
                    "domains::workspace_agent::saved_chat::saved_chat_rev1_1_tests::",
                    "sigkill_after_mid_stream_save_ack_restores_partial_text_on_restart",
                ),
                "--nocapture",
            ])
            .env("CLOAK_SAVED_CHAT_SIGKILL_CHILD", dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child");
        let stdout = child.stdout.take().expect("child stdout");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut tid = None;
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some(rest) = line.trim().strip_prefix("ACKED ") {
                tid = Some(rest.to_owned());
                break;
            }
            line.clear();
        }
        let tid = tid.expect("child printed ACKED <tid>");
        child.kill().expect("SIGKILL child");
        let _ = child.wait();

        let reopened = DesktopService::open_production(dir.path(), None).expect("reopen");
        let restored = reopened.chat_get_thread(&tid).expect("thread restored");
        assert_eq!(restored.thread.run_state, AgentRunState::Stopped);
        assert!(restored.active_run_id.is_none());
        assert!(
            restored
                .thread
                .messages
                .iter()
                .any(|m| m.role == "assistant"
                    && !m.streaming
                    && m.content == "Once upon a SIGKILL")
        );
        assert!(
            restored
                .thread
                .messages
                .iter()
                .any(|m| m.role == "user" && m.content == "tell a story")
        );
    }

    #[test]
    fn partial_turn_a_promoted_before_send_b_with_failure_user_only_and_ids() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "turn A prompt").unwrap();
        let s_a = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-a",
                "turn A prompt",
                |t, p, _| simulate_local_dispatch(&svc, t, p),
            )
            .unwrap();
        let asst_a = s_a
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;
        {
            let mut g = svc.lock_inner();
            g.workspace_agent
                .thread_mut_by_id(&tid)
                .unwrap()
                .append_streaming_delta(asst_a, "partial A text");
            on_stream_delta_locked(&mut g, &tid, s_a.run_gen, asst_a);
            g.workspace_agent.thread_mut_by_id(&tid).unwrap().run_state = AgentRunState::Stopped;
            on_run_terminal_locked(
                &mut g,
                &tid,
                s_a.run_gen,
                Some(asst_a),
                RunTerminalKind::PreservePartial,
            );
        }
        drop(svc);

        // Restart 1: A is hydrated; block `.gatestore.sealed` so promoting A fails on send B.
        let svc2 = DesktopService::open_production(dir.path(), None).unwrap();
        let v_after = svc2.chat_get_thread(&tid).unwrap();
        let v_q = svc2
            .chat_edit_draft(&tid, v_after.draft_rev, "turn B waiting")
            .unwrap();
        let v_q = svc2.chat_queue_draft(&tid, v_q.draft_rev).unwrap();
        let wi_b = v_q.waiting_items[0].clone();
        let gate_file = dir
            .path()
            .join("gate_store")
            .join(format!("{tid}.gatestore.sealed"));
        fs::create_dir_all(&gate_file).unwrap();
        fs::write(gate_file.join("blocker"), b"x").unwrap();
        let err = svc2
            .chat_send_waiting_item_impl(&v_q.scope, &wi_b.id, wi_b.rev, "req-b", |t, p, _| {
                simulate_local_dispatch(&svc2, t, p)
            })
            .unwrap_err();
        assert!(matches!(err, StartTurnError::Storage(_)));
        assert_eq!(svc2.chat_get_thread(&tid).unwrap().waiting_items.len(), 1);
        assert!(
            svc2.lock_inner()
                .workspace_agent
                .thread_by_id(&tid)
                .is_some_and(|t| t.save.partial_turn.is_some()),
            "partial A must NOT be dropped on failed promotion"
        );

        // Unblock disk, send B via waiting item, stop B before first token (user-only).
        fs::remove_dir_all(&gate_file).unwrap();
        let s_b = svc2
            .chat_send_waiting_item_impl(&v_q.scope, &wi_b.id, wi_b.rev, "req-b", |t, p, _| {
                simulate_local_dispatch(&svc2, t, p)
            })
            .unwrap();
        assert!(s_b.run_gen > s_a.run_gen, "run_gen must advance past A");
        let asst_b = s_b
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;
        assert!(s_b.turn_id > asst_a, "B user_msg_id must exceed A asst_id");
        {
            let mut g = svc2.lock_inner();
            let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            t.remove_messages_from(asst_b);
            t.run_state = AgentRunState::Stopped;
            on_run_terminal_locked(
                &mut g,
                &tid,
                s_b.run_gen,
                Some(asst_b),
                RunTerminalKind::PreservePartial,
            );
        }
        drop(svc2);

        // Restart 2: both A (promoted to gate_store) and user-only B survive with monotonic IDs.
        let svc3 = DesktopService::open_production(dir.path(), None).unwrap();
        let view3 = svc3.chat_get_thread(&tid).unwrap();
        assert!(
            view3
                .thread
                .messages
                .iter()
                .any(|m| m.content == "partial A text"
                    && m.completion_status == Some(MessageCompletionStatus::Stopped))
        );
        assert_eq!(
            svc3.chat_message_status(&tid, asst_a),
            Some(MessageCompletionStatus::Stopped),
            "promoted stopped turn A must keep per-message Stopped status after newer turn B"
        );
        assert!(
            view3
                .thread
                .messages
                .iter()
                .any(|m| m.role == "user" && m.content == "turn B waiting")
        );
        assert!(
            !view3
                .thread
                .messages
                .iter()
                .any(|m| m.role == "assistant" && m.content.is_empty()),
            "must not synthesize an empty assistant message for user-only stopped turn"
        );
        assert!(svc3.lock_inner().workspace_agent.next_msg_id > asst_b);
        assert!(view3.thread.active_run_generation >= s_b.run_gen);
    }

    #[test]
    fn waiting_item_not_sent_restores_position_bumps_rev_preserves_draft_and_races() {
        let (_dir, svc, tid) = open_test_service();
        let v = svc.chat_edit_draft(&tid, 0, "Q1").unwrap();
        let v = svc.chat_queue_draft(&tid, v.draft_rev).unwrap();
        let v = svc.chat_edit_draft(&tid, v.draft_rev, "Q2").unwrap();
        let v = svc.chat_queue_draft(&tid, v.draft_rev).unwrap();
        let v = svc.chat_edit_draft(&tid, v.draft_rev, "Q3").unwrap();
        let v = svc.chat_queue_draft(&tid, v.draft_rev).unwrap();
        let v = svc.chat_edit_draft(&tid, v.draft_rev, "Draft D").unwrap();
        let q1 = v.waiting_items[0].clone();
        let q2 = v.waiting_items[1].clone();

        // 1. Async NotSent restores Q2 between edited Q1 and Q3, bumps rev, preserves D.
        let s1 = svc
            .chat_send_waiting_item_impl(&v.scope, &q2.id, q2.rev, "req-q2", |t, p, _| {
                simulate_local_dispatch(&svc, t, p)
            })
            .unwrap();
        assert_eq!(s1.thread.draft, "Draft D");
        assert_eq!(s1.thread.waiting_items.len(), 2);
        let _ = svc
            .chat_edit_waiting_item(&tid, &q1.id, q1.rev, "Q1 edited")
            .unwrap();
        {
            let mut g = svc.lock_inner();
            let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            t.remove_messages_from(s1.turn_id);
            t.run_state = AgentRunState::NeedsReview {
                reason: "server down".into(),
            };
            on_run_terminal_locked(&mut g, &tid, s1.run_gen, None, RunTerminalKind::NotSent);
        }
        let after_ns = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(after_ns.draft, "Draft D");
        assert_eq!(after_ns.waiting_items.len(), 3);
        assert_eq!(after_ns.waiting_items[0].text, "Q1 edited");
        assert_eq!(after_ns.waiting_items[1].id, q2.id);
        assert_eq!(after_ns.waiting_items[1].text, "Q2");
        assert_eq!(after_ns.waiting_items[1].rev, q2.rev + 1);
        assert_eq!(after_ns.waiting_items[2].text, "Q3");

        // 2. Fast-completion NotSent inside dispatch closure keeps Q2 with bumped rev & D intact,
        //    and reusing the old failed req_id is allowed (not deduplicated to the failed run).
        let q2_rev2 = after_ns.waiting_items[1].rev;
        let _ = svc
            .chat_send_waiting_item_impl(&v.scope, &q2.id, q2_rev2, "req-q2", |t, p, _| {
                let res = simulate_local_dispatch(&svc, t, p)?;
                if let TurnSubmissionOutcome::Dispatched { run_gen, .. } = &res {
                    let mut g = svc.lock_inner();
                    let th = g.workspace_agent.thread_mut_by_id(t).unwrap();
                    th.run_state = AgentRunState::NeedsReview {
                        reason: "fast down".into(),
                    };
                    on_run_terminal_locked(&mut g, t, *run_gen, None, RunTerminalKind::NotSent);
                }
                Ok(res)
            })
            .unwrap();
        let after_fast = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(after_fast.draft, "Draft D");
        assert_eq!(after_fast.waiting_items.len(), 3);
        assert_eq!(after_fast.waiting_items[1].rev, q2_rev2 + 1);

        // 3. Concurrent edit to Q2 during unlocked dispatch preserves the newer edit.
        let q2_rev3 = after_fast.waiting_items[1].rev;
        let _ = svc
            .chat_send_waiting_item_impl(&v.scope, &q2.id, q2_rev3, "req-q2-edit", |t, p, _| {
                let _ = svc
                    .chat_edit_waiting_item(t, &q2.id, q2_rev3, "Q2 concurrent edit")
                    .unwrap();
                simulate_local_dispatch(&svc, t, p)
            })
            .unwrap();
        let after_race = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(after_race.draft, "Draft D");
        assert_eq!(after_race.waiting_items[1].text, "Q2 concurrent edit");
    }

    #[test]
    fn work_and_route_change_seeded_drafts_persist_and_advance_rev() {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        let _ = svc.workspace_set_save_history(true);
        let work_snap =
            svc.workspace_open_isolated_work_thread("taskmarket", "tm-9", "Seeded work draft");
        let work_id = work_snap.active_thread_id.clone();
        let work_view = svc.chat_get_thread(&work_id).unwrap();
        assert_eq!(work_view.draft, "Seeded work draft");
        assert!(work_view.draft_rev >= 1);
        assert!(work_view.acked_snapshot_seq >= 1);
        assert!(!work_view.has_pending_save);

        let route_snap =
            svc.workspace_start_new_chat_for_route("local", "", Some("Seeded route excerpt"));
        let route_id = route_snap.active_thread_id.clone();
        let route_view = svc.chat_get_thread(&route_id).unwrap();
        assert_eq!(route_view.draft, "Seeded route excerpt");
        assert!(route_view.draft_rev >= 1);
        assert!(route_view.acked_snapshot_seq >= 1);
        drop(svc);

        let reopened = DesktopService::open_production(dir.path(), None).unwrap();
        assert_eq!(
            reopened.chat_get_thread(&work_id).unwrap().draft,
            "Seeded work draft"
        );
        assert_eq!(
            reopened.chat_get_thread(&route_id).unwrap().draft,
            "Seeded route excerpt"
        );

        // Unsaved seeded thread keeps draft in RAM at rev >= 1 without spilling to disk.
        let _ = reopened.workspace_set_save_history(false);
        let tmp_snap = reopened.workspace_open_isolated_work_thread("pearl", "p-1", "Temp seed");
        let tmp_id = tmp_snap.active_thread_id;
        assert_eq!(reopened.chat_get_thread(&tmp_id).unwrap().draft_rev, 1);
        assert!(
            !dir.path()
                .join("gate_store")
                .join(format!("{tmp_id}.draft.sealed"))
                .exists()
        );
    }

    #[test]
    fn projections_use_cached_intents_while_delete_confirms_live_disk() {
        let (dir, svc, tid) = open_test_service();
        let store_clone = svc.lock_inner().workspace_agent.commit_intents.clone();
        let before = store_clone.disk_list_query_count();
        for _ in 0..5 {
            let v = svc.chat_get_thread(&tid).unwrap();
            assert!(v.unresolved_op_ids.is_empty());
        }
        assert_eq!(
            store_clone.disk_list_query_count(),
            before,
            "chat_get_thread must not hit SQLite on disk"
        );

        let proj_dir = dir.path().join("cache_proj");
        fs::create_dir_all(&proj_dir).unwrap();
        let project = ProjectRoot::open(proj_dir).expect("open root");
        let commit = ProjectCommit {
            operation: "op-cache-1".into(),
            thread_id: tid.clone(),
            patch_id: "patch-1".into(),
            project,
            changes: vec![FileChange {
                path: "a.txt".into(),
                destination: None,
                before: None,
                after: Some(FileContent {
                    text: "hi".into(),
                    mode: 0o644,
                }),
                selected: true,
            }],
            undo: false,
        };
        store_clone.record_in_progress(&commit).unwrap();
        let after_rec = store_clone.disk_list_query_count();
        assert_eq!(after_rec, before);
        assert_eq!(
            svc.chat_get_thread(&tid).unwrap().unresolved_op_ids,
            vec!["op-cache-1".to_owned()]
        );
        assert_eq!(store_clone.disk_list_query_count(), before);

        // Delete MUST query live SQLite to confirm actual unresolved operations.
        let del_err = svc
            .chat_delete_thread(
                &tid,
                DeleteThreadPolicy {
                    action: DeleteThreadAction::DiscardRecoveryRecord,
                    reviewed_op_ids: vec![],
                },
            )
            .unwrap_err();
        assert!(matches!(
            del_err,
            DeleteThreadError::UnreviewedOperations { .. }
        ));
        assert_eq!(store_clone.disk_list_query_count(), before + 1);

        store_clone.clear_intent("op-cache-1").unwrap();
        assert!(
            svc.chat_get_thread(&tid)
                .unwrap()
                .unresolved_op_ids
                .is_empty()
        );
        assert_eq!(store_clone.disk_list_query_count(), before + 1);
    }

    #[test]
    fn sidecar_retry_does_not_bloat_transcript_and_preserves_retention_error() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "hello").unwrap();
        let s1 = svc
            .chat_start_turn_impl(&v1.scope, v1.draft_rev, "req-1", "hello", |t, p, _| {
                simulate_local_dispatch(&svc, t, p)
            })
            .unwrap();
        let asst_id = s1
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;
        {
            let mut g = svc.lock_inner();
            let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            let u = t.messages[0].clone();
            let a = t.finish_streaming_message(asst_id, "world".into(), Vec::new());
            t.run_state = AgentRunState::Ready;
            g.workspace_agent.persist_completed_turn(&tid, u, a, None);
            on_run_terminal_locked(
                &mut g,
                &tid,
                s1.run_gen,
                Some(asst_id),
                RunTerminalKind::Completed {
                    transcript_persisted_ok: true,
                },
            );
        }
        let gate_file = dir
            .path()
            .join("gate_store")
            .join(format!("{tid}.gatestore.sealed"));
        let draft_file = dir
            .path()
            .join("gate_store")
            .join(format!("{tid}.draft.sealed"));
        let initial_gate_bytes = fs::metadata(&gate_file).unwrap().len();
        assert!(initial_gate_bytes > 0);

        // Block ONLY `.draft.sealed` while leaving `.gatestore.sealed` writable.
        let _ = fs::remove_file(&draft_file);
        fs::create_dir_all(&draft_file).unwrap();
        fs::write(draft_file.join("blocker"), b"x").unwrap();
        let rev = svc.chat_get_thread(&tid).unwrap().draft_rev;
        let failed = svc.chat_edit_draft(&tid, rev, "unsaved draft").unwrap();
        assert!(failed.has_pending_save);
        assert!(failed.last_save_error.is_some());

        for _ in 0..3 {
            let retried = svc.chat_retry_save(&tid).unwrap();
            assert!(retried.has_pending_save);
            assert!(retried.last_save_error.is_some());
            assert_eq!(
                fs::metadata(&gate_file).unwrap().len(),
                initial_gate_bytes,
                "sidecar-only retry must never append duplicate transcript snapshots"
            );
        }
        let flushed = svc.chat_flush_pending_saves(&[]);
        assert_eq!(flushed.len(), 1);
        assert!(!flushed[0].ok);
        assert_eq!(fs::metadata(&gate_file).unwrap().len(), initial_gate_bytes);

        // Even with an active transcript error, retrying while streaming must NOT promote partial.
        let v_stream = svc.chat_edit_draft(&tid, failed.draft_rev, "live").unwrap();
        let s2 = svc
            .chat_start_turn_impl(
                &v_stream.scope,
                v_stream.draft_rev,
                "req-2",
                "live",
                |t, p, _| simulate_local_dispatch(&svc, t, p),
            )
            .unwrap();
        let live_asst = s2
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;
        {
            let mut g = svc.lock_inner();
            g.workspace_agent
                .thread_mut_by_id(&tid)
                .unwrap()
                .append_streaming_delta(live_asst, "streaming chunk");
            on_stream_delta_locked(&mut g, &tid, s2.run_gen, live_asst);
        }
        let _ = svc.chat_retry_save(&tid).unwrap();
        assert_eq!(fs::metadata(&gate_file).unwrap().len(), initial_gate_bytes);
        let _ = svc.chat_stop_run(&tid, &s2.run_id).unwrap();

        // Failing `chat_set_saved(false)` keeps error visible across retries until unlink succeeds.
        let unsaved_fail = svc.chat_set_saved(&tid, false).unwrap();
        assert!(unsaved_fail.thread.saved);
        assert!(unsaved_fail.has_pending_save);
        assert!(unsaved_fail.last_save_error.is_some());
        let retry_blocked = svc.chat_retry_save(&tid).unwrap();
        assert!(retry_blocked.thread.saved);
        assert!(retry_blocked.has_pending_save);
        assert!(retry_blocked.last_save_error.is_some());
        assert!(
            !gate_file.exists(),
            "retrying failed retention-off removal must never recreate .gatestore.sealed"
        );
        let flush_blocked = svc.chat_flush_pending_saves(&[]);
        assert!(flush_blocked.iter().any(|r| r.thread_id == tid && !r.ok));

        // Unblock `.draft.sealed`: retry finishes turning off retention and clears the error.
        fs::remove_dir_all(&draft_file).unwrap();
        let retry_ok = svc.chat_retry_save(&tid).unwrap();
        assert!(!retry_ok.thread.saved);
        assert!(!retry_ok.has_pending_save);
        assert!(retry_ok.last_save_error.is_none());
        assert!(!gate_file.exists());
        assert!(!draft_file.exists());

        // Temporary (unsaved) thread with a stale blocked sidecar also keeps & retries removal.
        fs::create_dir_all(&draft_file).unwrap();
        fs::write(draft_file.join("blocker"), b"x").unwrap();
        let tmp_fail = svc.chat_set_saved(&tid, false).unwrap();
        assert!(!tmp_fail.thread.saved);
        assert!(tmp_fail.has_pending_save);
        assert!(tmp_fail.last_save_error.is_some());
        assert!(
            svc.chat_flush_pending_saves(&[])
                .iter()
                .any(|r| r.thread_id == tid && !r.ok)
        );
        fs::remove_dir_all(&draft_file).unwrap();
        let tmp_ok = svc.chat_retry_save(&tid).unwrap();
        assert!(!tmp_ok.has_pending_save);
        assert!(tmp_ok.last_save_error.is_none());
    }

    #[test]
    fn looks_like_edit_request_uses_whole_words_without_workshop() {
        use super::super::looks_like_edit_request;
        for non_edit in [
            "Which workshops are full?",
            "List the workshop schedule",
            "Check my credit balance",
            "What is the file prefix?",
            "Explain the exchange rate",
            "Re-check the updated summary",
        ] {
            assert!(
                !looks_like_edit_request(non_edit),
                "unexpected edit trigger for {non_edit:?}"
            );
        }
        for edit in [
            "Please edit index.md",
            "Fix the typo.",
            "Can you PATCH config.toml?",
            "Update, then review",
        ] {
            assert!(
                looks_like_edit_request(edit),
                "expected edit trigger for {edit:?}"
            );
        }
    }

    #[test]
    fn sigkill_partial_retains_interrupted_status_across_newer_turn_and_restart() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "crash prompt").unwrap();
        let s1 = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-crash",
                "crash prompt",
                |t, p, _| simulate_local_dispatch(&svc, t, p),
            )
            .unwrap();
        let asst_1 = s1
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;
        {
            let mut g = svc.lock_inner();
            g.workspace_agent
                .thread_mut_by_id(&tid)
                .unwrap()
                .append_streaming_delta(asst_1, "halfway answer");
            on_stream_delta_locked(&mut g, &tid, s1.run_gen, asst_1);
        }
        // Drop without calling on_run_terminal_locked (simulates SIGKILL mid-stream).
        drop(svc);

        let svc2 = DesktopService::open_production(dir.path(), None).unwrap();
        assert_eq!(
            svc2.chat_message_status(&tid, asst_1),
            Some(MessageCompletionStatus::Interrupted)
        );
        let rev = svc2.chat_get_thread(&tid).unwrap().draft_rev;
        let v2 = svc2.chat_edit_draft(&tid, rev, "follow up").unwrap();
        let s2 = svc2
            .chat_start_turn_impl(
                &v2.scope,
                v2.draft_rev,
                "req-next",
                "follow up",
                |t, p, _| simulate_local_dispatch(&svc2, t, p),
            )
            .unwrap();
        let asst_2 = s2
            .thread
            .thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap()
            .id;
        {
            let mut g = svc2.lock_inner();
            let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            let u = t
                .messages
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .unwrap()
                .clone();
            let a = t.finish_streaming_message(asst_2, "done".into(), Vec::new());
            t.run_state = AgentRunState::Ready;
            g.workspace_agent.persist_completed_turn(&tid, u, a, None);
            on_run_terminal_locked(
                &mut g,
                &tid,
                s2.run_gen,
                Some(asst_2),
                RunTerminalKind::Completed {
                    transcript_persisted_ok: true,
                },
            );
        }
        drop(svc2);

        let svc3 = DesktopService::open_production(dir.path(), None).unwrap();
        assert_eq!(
            svc3.chat_message_status(&tid, asst_1),
            Some(MessageCompletionStatus::Interrupted)
        );
        assert_eq!(svc3.chat_message_status(&tid, asst_2), None);
    }

    #[test]
    fn direct_draft_fast_not_sent_preserves_draft_and_allows_retry() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "original draft").unwrap();

        // 1. NotSent fires before chat_start_turn_impl reacquires the lock with restored draft.
        let r1 = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-direct-1",
                "original draft",
                |t, p, _| {
                    let res = simulate_local_dispatch(&svc, t, p)?;
                    if let TurnSubmissionOutcome::Dispatched { run_gen, .. } = &res {
                        let mut g = svc.lock_inner();
                        let th = g.workspace_agent.thread_mut_by_id(t).unwrap();
                        th.draft = "original draft".into();
                        th.run_state = AgentRunState::NeedsReview {
                            reason: "offline".into(),
                        };
                        on_run_terminal_locked(&mut g, t, *run_gen, None, RunTerminalKind::NotSent);
                    }
                    Ok(res)
                },
            )
            .unwrap();
        assert_eq!(r1.thread.draft, "original draft");
        assert!(r1.thread.active_run_id.is_none());

        // Same req_id must NOT deduplicate to the failed unsent run.
        let mut dispatched_again = false;
        let r2 = svc
            .chat_start_turn_impl(
                &r1.thread.scope,
                r1.thread.draft_rev,
                "req-direct-1",
                "original draft",
                |t, p, _| {
                    dispatched_again = true;
                    simulate_local_dispatch(&svc, t, p)
                },
            )
            .unwrap();
        assert!(dispatched_again, "retry of fast-NotSent req_id must run");
        assert!(!r2.deduplicated);
        assert_eq!(r2.thread.draft, "");
        let _ = svc.chat_stop_run(&tid, &r2.run_id).unwrap();

        // 2. Concurrent edit during unlocked dispatch must survive fast-NotSent.
        let v3 = svc
            .chat_edit_draft(&tid, r2.thread.draft_rev, "sent text")
            .unwrap();
        let r3 = svc
            .chat_start_turn_impl(
                &v3.scope,
                v3.draft_rev,
                "req-direct-2",
                "sent text",
                |t, p, _| {
                    let res = simulate_local_dispatch(&svc, t, p)?;
                    let _ = svc
                        .chat_edit_draft(t, v3.draft_rev, "newer concurrent draft")
                        .unwrap();
                    if let TurnSubmissionOutcome::Dispatched { run_gen, .. } = &res {
                        let mut g = svc.lock_inner();
                        let th = g.workspace_agent.thread_mut_by_id(t).unwrap();
                        th.draft = "sent text".into();
                        th.run_state = AgentRunState::NeedsReview {
                            reason: "offline".into(),
                        };
                        on_run_terminal_locked(&mut g, t, *run_gen, None, RunTerminalKind::NotSent);
                    }
                    Ok(res)
                },
            )
            .unwrap();
        assert_eq!(r3.thread.draft, "newer concurrent draft");
    }

    #[test]
    fn scoped_reconcile_checks_only_target_thread_and_reviewed_ops_readonly() {
        let (dir, svc, tid_a) = open_test_service();
        let tid_b = svc
            .workspace_start_new_chat_for_route("local", "", None)
            .active_thread_id;
        assert_ne!(tid_a, tid_b);
        let proj_dir = dir.path().join("reconcile_proj");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join("a.txt"), "before").unwrap();
        let make_commit = |op: &str, tid: &str| {
            let root = ProjectRoot::open(proj_dir.clone()).expect("open root");
            let before = root.read("a.txt").expect("read before");
            let mode = before.as_ref().map_or(0o644, |f| f.mode);
            ProjectCommit {
                operation: op.into(),
                thread_id: tid.into(),
                patch_id: "p-1".into(),
                project: root,
                changes: vec![FileChange {
                    path: "a.txt".into(),
                    destination: None,
                    before,
                    after: Some(FileContent {
                        text: "after".into(),
                        mode,
                    }),
                    selected: true,
                }],
                undo: false,
            }
        };
        let store = svc.lock_inner().workspace_agent.commit_intents.clone();
        store
            .record_in_progress(&make_commit("op-a1", &tid_a))
            .unwrap();
        store
            .record_in_progress(&make_commit("op-a2", &tid_a))
            .unwrap();
        store
            .record_in_progress(&make_commit("op-b1", &tid_b))
            .unwrap();

        // Active thread is tid_b; checking tid_a with [op-a1, op-b1] must clear ONLY op-a1,
        // leave op-a2 (unreviewed) & op-b1 (wrong thread) untouched, and write zero bytes.
        let _ = svc
            .workspace_reconcile_uncertain_review_for_thread(
                &tid_a,
                &["op-a1".into(), "op-b1".into()],
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(proj_dir.join("a.txt")).unwrap(),
            "before"
        );
        let rem_a = svc.chat_get_thread(&tid_a).unwrap().unresolved_op_ids;
        let rem_b = svc.chat_get_thread(&tid_b).unwrap().unresolved_op_ids;
        assert_eq!(rem_a, vec!["op-a2".to_owned()]);
        assert_eq!(rem_b, vec!["op-b1".to_owned()]);
        // A stale/no-match scoped call must NOT reset `review_state` (Astra seq 19).
        {
            let mut g = svc.lock_inner();
            g.workspace_agent
                .thread_mut_by_id(&tid_a)
                .unwrap()
                .review_state =
                Some(crate::domains::workspace_agent::project_commit::ReviewState::Saved);
        }
        let _ = svc
            .workspace_reconcile_uncertain_review_for_thread(&tid_a, &["op-stale".into()])
            .unwrap();
        assert_eq!(
            svc.workspace_thread_by_id(&tid_a).unwrap().review_state,
            Some(crate::domains::workspace_agent::project_commit::ReviewState::Saved)
        );
        assert!(
            svc.workspace_reconcile_uncertain_review_for_thread("missing-tid", &[])
                .is_err()
        );
    }

    #[test]
    fn st1_attachments_isolate_blobs_waiting_items_cloud_and_new_project() {
        let (_dir, svc, tid_a) = open_test_service();
        let tid_b = svc
            .workspace_start_new_chat_for_route("local", "", None)
            .active_thread_id;

        // 1. Equal-size notes.md across two threads stay isolated with distinct blob refs & text.
        svc.workspace_attach_bytes_to_thread(&tid_a, "notes.md", b"alpha1")
            .expect("attach a");
        svc.workspace_attach_bytes_to_thread(&tid_b, "notes.md", b"bravo2")
            .expect("attach b");
        let (ref_a, txt_a, ref_b, txt_b) = {
            let g = svc.lock_inner();
            let a = &g.workspace_agent.thread_by_id(&tid_a).unwrap().attachments[0];
            let b = &g.workspace_agent.thread_by_id(&tid_b).unwrap().attachments[0];
            (
                a.blob_ref.clone(),
                a.text_content.clone(),
                b.blob_ref.clone(),
                b.text_content.clone(),
            )
        };
        assert_ne!(ref_a, ref_b);
        assert_eq!(txt_a.as_deref(), Some("alpha1"));
        assert_eq!(txt_b.as_deref(), Some("bravo2"));
        {
            let mut g = svc.lock_inner();
            g.workspace_agent
                .thread_mut_by_id(&tid_a)
                .unwrap()
                .attachments
                .clear();
        }

        // 2. Identical queued prompts (A, B) + draft C stay independent across fast-NotSent of B.
        svc.workspace_attach_bytes_to_thread(&tid_a, "a.txt", b"att-A")
            .unwrap();
        let r0 = svc.chat_get_thread(&tid_a).unwrap().draft_rev;
        let v1 = svc.chat_edit_draft(&tid_a, r0, "same prompt").unwrap();
        let q1 = svc.chat_queue_draft(&tid_a, v1.draft_rev).unwrap();
        assert!(q1.thread.attachments.is_empty());
        let wi_a = q1.waiting_items[0].id.clone();

        svc.workspace_attach_bytes_to_thread(&tid_a, "b.txt", b"att-B")
            .unwrap();
        let v2 = svc
            .chat_edit_draft(
                &tid_a,
                svc.chat_get_thread(&tid_a).unwrap().draft_rev,
                "same prompt",
            )
            .unwrap();
        let q2 = svc.chat_queue_draft(&tid_a, v2.draft_rev).unwrap();
        let wi_b = q2.waiting_items[1].id.clone();
        let wi_b_rev = q2.waiting_items[1].rev;

        svc.workspace_attach_bytes_to_thread(&tid_a, "c.txt", b"att-C")
            .unwrap();
        let v3 = svc
            .chat_edit_draft(
                &tid_a,
                svc.chat_get_thread(&tid_a).unwrap().draft_rev,
                "draft-C",
            )
            .unwrap();
        assert_eq!(v3.draft, "draft-C");

        let res_b = svc
            .chat_send_waiting_item_impl(&v3.scope, &wi_b, wi_b_rev, "req-st1-b", |t, p, _| {
                let res = simulate_local_dispatch(&svc, t, p)?;
                if let TurnSubmissionOutcome::Dispatched { run_gen, .. } = &res {
                    let mut g = svc.lock_inner();
                    let th = g.workspace_agent.thread_mut_by_id(t).unwrap();
                    th.run_state = AgentRunState::NeedsReview {
                        reason: "offline".into(),
                    };
                    on_run_terminal_locked(&mut g, t, *run_gen, None, RunTerminalKind::NotSent);
                }
                Ok(res)
            })
            .expect("send wi_b");
        assert!(res_b.thread.waiting_items.iter().any(|w| w.id == wi_a));
        assert!(res_b.thread.waiting_items.iter().any(|w| w.id == wi_b));
        assert_eq!(res_b.thread.draft, "draft-C");
        {
            let g = svc.lock_inner();
            let meta = &g.workspace_agent.thread_by_id(&tid_a).unwrap().save;
            assert_eq!(meta.waiting_item_attachments[&wi_a][0].name, "a.txt");
            assert_eq!(meta.waiting_item_attachments[&wi_b][0].name, "b.txt");
            assert_eq!(
                g.workspace_agent.thread_by_id(&tid_a).unwrap().attachments[0].filename,
                "c.txt"
            );
        }

        // 3. Cloud-locked thread rejects attachments (never sends local bytes to cloud).
        let tid_cloud = svc
            .workspace_start_new_chat_for_route("openrouter", "", None)
            .active_thread_id;
        svc.workspace_attach_bytes_to_thread(&tid_cloud, "secret-note.txt", b"stay-local")
            .unwrap();
        let rc = svc.chat_get_thread(&tid_cloud).unwrap().draft_rev;
        let vc = svc.chat_edit_draft(&tid_cloud, rc, "hello cloud").unwrap();
        assert!(matches!(
            svc.chat_start_turn(&tid_cloud, vc.draft_rev, "req-st1-cloud", "hello cloud"),
            Err(StartTurnError::Rejected(_))
        ));

        // 4. Opening a project in a fresh Agent thread preserves the previous chat.
        let _ = svc.workspace_select_thread(&tid_a);
        let before_title = svc.workspace_thread_by_id(&tid_a).unwrap().title.clone();
        let project = tempfile::tempdir().unwrap();
        svc.workspace_new_thread(ChatMode::Agent, None)
            .expect("new project");
        let snap = svc
            .workspace_grant_folder_path(project.path().to_str().unwrap())
            .expect("temporary project");
        assert_ne!(snap.active_thread_id, tid_a);
        let orig = svc.workspace_thread_by_id(&tid_a).unwrap();
        assert_eq!(orig.title, before_title);
        assert_eq!(orig.project_grant_id, None);
        assert_eq!(svc.chat_get_thread(&tid_a).unwrap().draft, "draft-C");
        let project_id = snap.active_thread_id;
        let project_thread = svc.workspace_thread_by_id(&project_id).unwrap();
        assert_eq!(project_thread.mode, ChatMode::Agent);
        assert!(project_thread.project_grant_id.is_some());

        // 5. Agent mode rejects direct and queued attachments without losing them.
        svc.workspace_attach_bytes_to_thread(&project_id, "outside.txt", b"New version")
            .unwrap();
        let rj = svc.chat_get_thread(&project_id).unwrap().draft_rev;
        let vj = svc
            .chat_edit_draft(&project_id, rj, "Check the release notes")
            .unwrap();
        assert!(matches!(
            svc.chat_start_turn(
                &project_id,
                vj.draft_rev,
                "req-st1-agent-dir",
                "Check the release notes"
            ),
            Err(StartTurnError::Rejected(_))
        ));
        assert_eq!(
            svc.chat_get_thread(&project_id).unwrap().draft,
            "Check the release notes"
        );
        assert_eq!(
            svc.workspace_thread_by_id(&project_id)
                .unwrap()
                .attachments
                .len(),
            1
        );
        assert!(
            svc.chat_queue_draft_scoped(&vj.scope, vj.draft_rev)
                .is_err()
        );
        svc.workspace_set_mode(ChatMode::Ask);
        let qj = svc
            .chat_queue_draft(
                &project_id,
                svc.chat_get_thread(&project_id).unwrap().draft_rev,
            )
            .unwrap();
        svc.workspace_set_mode(ChatMode::Agent);
        let wi_j = qj.waiting_items[0].clone();
        assert!(matches!(
            svc.chat_send_waiting_item(&project_id, &wi_j.id, wi_j.rev, "req-st1-agent-q"),
            Err(StartTurnError::Rejected(_))
        ));
        assert!(
            svc.chat_get_thread(&project_id)
                .unwrap()
                .waiting_items
                .iter()
                .any(|w| w.id == wi_j.id)
        );
    }

    #[test]
    fn locked_new_thread_and_delete_preserve_original_and_pending_targets() {
        let (_dir, svc, tid) = open_test_service();
        let _ = svc.chat_set_saved(&tid, true).unwrap();
        let _ = svc.chat_edit_draft(&tid, 0, "keep original draft").unwrap();
        {
            let mut g = svc.lock_inner();
            g.meta.locked = true;
        }
        assert!(
            svc.workspace_new_thread(ChatMode::Ask, Some("Blocked".into()))
                .is_none()
        );
        assert!(
            svc.chat_delete_thread(&tid, DeleteThreadPolicy::default())
                .is_err()
        );
        let preserved = svc
            .chat_get_thread(&tid)
            .expect("original thread survives lock");
        assert_eq!(preserved.draft, "keep original draft");
        {
            let mut g = svc.lock_inner();
            g.meta.locked = false;
            if let Some(t) = g.workspace_agent.thread_mut_by_id(&tid) {
                t.saved = false;
                t.save.pending_retention = Some(GateSessionRetention::UnsavedRamOnly);
            }
        }
        assert!(
            svc.chat_pending_save_targets()
                .iter()
                .any(|t| t.thread_id == tid)
        );
    }

    #[test]
    fn chat_only_notes_match_preview_and_ask_and_stay_scoped_to_thread() {
        let (_dir, svc, tid_a) = open_test_service();
        let (tid_b, _) = svc
            .workspace_new_thread(ChatMode::Ask, Some("Thread B".into()))
            .expect("thread b");
        {
            let mut g = svc.lock_inner();
            g.preferences.chat_personalization_enabled = true;
        }
        let phrase = "always reply in haiku format";
        let _ = svc
            .save_just_this_chat_preference_for_thread(&tid_a, phrase, None)
            .expect("save chat note");
        let req = cloak_preferences::ResolveRequest::for_local_chat();
        let rep_a = svc.provenance_breakdown_for_thread(&tid_a, &req).unwrap();
        let rep_b = svc.provenance_breakdown_for_thread(&tid_b, &req).unwrap();
        assert!(rep_a.included.iter().any(|r| r.text_preview == phrase));
        assert!(!rep_b.included.iter().any(|r| r.text_preview == phrase));
        {
            let g = svc.lock_inner();
            let (audit_a, prompt_a) = super::super::resolve_turn_preferences_for_thread(
                &g,
                &tid_a,
                ChatMode::Ask,
                false,
                false,
            );
            let (_, prompt_b) = super::super::resolve_turn_preferences_for_thread(
                &g,
                &tid_b,
                ChatMode::Ask,
                false,
                false,
            );
            let (_, prompt_cloud) = super::super::resolve_turn_preferences_for_thread(
                &g,
                &tid_a,
                ChatMode::Ask,
                true,
                false,
            );
            assert!(prompt_a.iter().any(|p| p == phrase));
            assert!(!audit_a.included_items.iter().any(|p| p == phrase));
            assert!(!prompt_b.iter().any(|p| p == phrase));
            assert!(!prompt_cloud.iter().any(|p| p == phrase));
        }
        svc.chat_delete_thread(&tid_a, DeleteThreadPolicy::default())
            .expect("delete tid_a");
        assert!(svc.ephemeral_chat_preferences_for_thread(&tid_a).is_empty());
    }

    #[test]
    fn waiting_item_sync_completion_and_project_preserve_independent_draft() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "queued check").unwrap();
        let q = svc.chat_queue_draft(&tid, v1.draft_rev).unwrap();
        let wi = q.waiting_items[0].clone();
        let vd = svc
            .chat_edit_draft(&tid, q.draft_rev, "keep my independent draft")
            .unwrap();

        // Simulate a synchronous completion that calls
        // `start_turn` and finishes Ready before `finish_saved_turn` acquires the lock.
        let sent = svc
            .chat_send_waiting_item_impl(&vd.scope, &wi.id, wi.rev, "req-sync-wi", |t, _p, _| {
                let mut g = svc.lock_inner();
                let th = g.workspace_agent.thread_mut_by_id(t).unwrap();
                let preserve = th.save.in_flight_waiting_send.is_some();
                th.start_turn(("local", None, "Fixture"), Default::default(), !preserve);
                let run_gen = th.active_run_generation;
                th.run_state = AgentRunState::ReviewReady;
                let snap = g.workspace_agent.snapshot(&g.meta);
                Ok(TurnSubmissionOutcome::Dispatched {
                    thread_id: t.to_owned(),
                    run_gen,
                    snapshot: Box::new(snap),
                })
            })
            .unwrap();
        assert_eq!(sent.thread.draft, "keep my independent draft");
        assert_eq!(sent.thread.thread.draft, "keep my independent draft");
        assert!(sent.thread.waiting_items.is_empty());
        assert!(
            svc.lock_inner()
                .workspace_agent
                .thread_by_id(&tid)
                .unwrap()
                .save
                .in_flight_draft
                .is_none()
        );
    }

    #[test]
    fn finish_saved_turn_lock_invalidation_clears_in_flight_draft_guard() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "pre-lock draft").unwrap();
        let err = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-lock",
                "pre-lock draft",
                |_, _, _| {
                    svc.lock_inner().meta.locked = true;
                    Err(ServiceError::ExecutionBlocked("locked".into()))
                },
            )
            .unwrap_err();
        assert!(matches!(err, StartTurnError::NotFound));
        {
            let mut g = svc.lock_inner();
            g.meta.locked = false;
            let t = g.workspace_agent.thread_by_id(&tid).unwrap();
            assert!(t.save.in_flight_turn.is_none());
            assert!(t.save.in_flight_draft.is_none());
        }
    }

    #[test]
    fn direct_draft_fast_completed_before_finish_does_not_resurrect_sent_prompt() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "prompt A").unwrap();
        let mut draft_after_terminal = String::new();
        let r1 = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-fast-ok",
                "prompt A",
                |t, p, _| {
                    let res = simulate_local_dispatch(&svc, t, p)?;
                    if let TurnSubmissionOutcome::Dispatched { run_gen, .. } = &res {
                        let mut g = svc.lock_inner();
                        let th = g.workspace_agent.thread_mut_by_id(t).unwrap();
                        let asst_id = th.messages.last().unwrap().id;
                        th.finish_streaming_message(asst_id, "done".into(), Vec::new());
                        th.run_state = AgentRunState::Ready;
                        on_run_terminal_locked(
                            &mut g,
                            t,
                            *run_gen,
                            Some(asst_id),
                            RunTerminalKind::Completed {
                                transcript_persisted_ok: true,
                            },
                        );
                        draft_after_terminal =
                            g.workspace_agent.thread_by_id(t).unwrap().draft.clone();
                    }
                    Ok(res)
                },
            )
            .unwrap();
        assert_eq!(
            draft_after_terminal, "",
            "fast Completed must never resurrect already-sent draft before finish_saved_turn"
        );
        assert_eq!(r1.thread.draft, "");
        assert_eq!(r1.thread.draft_rev, v1.draft_rev + 1);
    }

    #[test]
    fn workspace_save_thread_draft_during_waiting_send_survives_completion() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "queued Q").unwrap();
        let q = svc.chat_queue_draft(&tid, v1.draft_rev).unwrap();
        let wi = q.waiting_items[0].clone();
        let vd = svc.chat_edit_draft(&tid, q.draft_rev, "draft A").unwrap();

        let sent = svc
            .chat_send_waiting_item_impl(&vd.scope, &wi.id, wi.rev, "req-w-edit", |t, p, _| {
                simulate_local_dispatch(&svc, t, p)
            })
            .unwrap();
        svc.workspace_save_thread_draft(&tid, "draft B");
        {
            let mut g = svc.lock_inner();
            let th = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            let asst_id = th.messages.last().unwrap().id;
            th.finish_streaming_message(asst_id, "ok".into(), Vec::new());
            th.run_state = AgentRunState::Ready;
            on_run_terminal_locked(
                &mut g,
                &tid,
                sent.run_gen,
                Some(asst_id),
                RunTerminalKind::Completed {
                    transcript_persisted_ok: true,
                },
            );
        }
        let after = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(after.draft, "draft B");
        assert!(
            svc.lock_inner()
                .workspace_agent
                .thread_by_id(&tid)
                .unwrap()
                .save
                .in_flight_draft
                .is_none()
        );
    }

    #[test]
    fn double_paranoid_enable_preserves_saved_draft_and_waiting_items_on_exit() {
        let (_dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "waiting Q").unwrap();
        let q = svc.chat_queue_draft(&tid, v1.draft_rev).unwrap();
        let _ = svc
            .chat_edit_draft(&tid, q.draft_rev, "precious saved draft")
            .unwrap();

        {
            let mut g = svc.lock_inner();
            g.workspace_agent.set_paranoid_history(true, Some(false));
            // Second enable while already paranoid must NOT overwrite `before_paranoid`!
            g.workspace_agent.set_paranoid_history(true, Some(false));
            assert_eq!(g.workspace_agent.thread_by_id(&tid).unwrap().draft, "");
            assert!(
                g.workspace_agent
                    .thread_by_id(&tid)
                    .unwrap()
                    .save
                    .waiting_items
                    .is_empty()
            );
            g.workspace_agent.set_paranoid_history(false, Some(true));
        }
        let restored = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(restored.draft, "precious saved draft");
        assert_eq!(restored.waiting_items.len(), 1);
        assert_eq!(restored.waiting_items[0].text, "waiting Q");
    }

    #[test]
    fn busy_queued_followup_via_workspace_submit_persists_across_restart() {
        let (dir, svc, tid) = open_test_service();
        let v1 = svc.chat_edit_draft(&tid, 0, "first turn").unwrap();
        let _ = svc
            .chat_start_turn_impl(
                &v1.scope,
                v1.draft_rev,
                "req-busy-1",
                "first turn",
                |t, p, _| simulate_local_dispatch(&svc, t, p),
            )
            .unwrap();
        let out = svc
            .workspace_submit_turn_checked("queued while running")
            .unwrap();
        assert!(matches!(out, TurnSubmissionOutcome::Queued { .. }));
        let before = svc.chat_get_thread(&tid).unwrap();
        assert_eq!(before.waiting_items.len(), 1);
        assert_eq!(before.waiting_items[0].text, "queued while running");
        assert!(!before.has_pending_save);
        drop(svc);

        let reopened = DesktopService::open_production(dir.path(), None).unwrap();
        let after = reopened.chat_get_thread(&tid).unwrap();
        assert_eq!(after.waiting_items.len(), 1);
        assert_eq!(after.waiting_items[0].text, "queued while running");
    }

    #[test]
    fn stop_without_live_cancel_clears_active_run_and_pending_waiting_send() {
        let (_dir, svc, tid) = open_test_service();
        svc.workspace_attach_bytes_to_thread(&tid, "note.txt", b"payload")
            .unwrap();
        let r0 = svc.chat_get_thread(&tid).unwrap().draft_rev;
        let v1 = svc.chat_edit_draft(&tid, r0, "queued task").unwrap();
        let q = svc.chat_queue_draft(&tid, v1.draft_rev).unwrap();
        let wi = q.waiting_items[0].clone();
        let vd = svc.chat_edit_draft(&tid, q.draft_rev, "stay put").unwrap();
        let _ = svc
            .chat_send_waiting_item_impl(&vd.scope, &wi.id, wi.rev, "req-stop-wi", |t, p, _| {
                simulate_local_dispatch(&svc, t, p)
            })
            .unwrap();
        // No `active_cancels` entry exists for simulated dispatch; stopping must still clean up.
        let _ = svc.workspace_stop_active_run();
        let view = svc.chat_get_thread(&tid).unwrap();
        assert!(view.active_run_id.is_none());
        assert_eq!(view.draft, "stay put");
        let g = svc.lock_inner();
        let t = g.workspace_agent.thread_by_id(&tid).unwrap();
        assert!(t.save.pending_waiting_sends.is_empty());
        assert!(t.save.waiting_item_attachments.is_empty());
        assert!(t.save.in_flight_draft.is_none());
    }
}
