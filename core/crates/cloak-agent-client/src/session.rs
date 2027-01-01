//! Host-owned session state machine, strict tool correlation, cancellation, and passage selection.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_protocol::{
    DEFAULT_MAX_TOOL_CALLS_PER_TURN, DEFAULT_MODEL_DEADLINE_SECS, FrameValidator, HostEnvelope,
    HostMessage, MAX_FRAME_BYTES, NumberedPassage, PROTOCOL_VERSION, ProgressStage, ProtocolError,
    TurnEndStatus, WorkerEnvelope, WorkerMessage, WorkerProfile, decode_payload, encode_frame,
};
use chrono::{DateTime, Utc};
use cloak_core::agent_home::PolicySnapshot;
use cloak_core::skycloak::{
    CompletionAssessment, EvidenceLedger, ObservationSourceKind, PacingDecision,
    PredictionPacingGate, ToolMutationClass, UncertainCallRecord, assess_completion,
    classify_tool_mutation,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard, watch};
use uuid::Uuid;

use crate::confinement::{
    ConfinedWorkerProcess, locate_agent_worker_binary, spawn_confined_worker,
};
use crate::error::AgentClientError;
use crate::files::{FileReadLimits, ProjectGrant, ReadFileRecord, read_project_file};
use crate::patch::{
    ApplyOutcome, OperationLedger, StagedProposal, apply_staged_proposal, stage_patch_proposal,
};
use crate::transport::{HostModelTransport, HostResponsesRequest, ObservedToolCall};

const STOP_GRACE_PERIOD: Duration = Duration::from_secs(3);
const WORKER_RELEASE_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_SOURCE_EXCERPT_BYTES: usize = 64 * 1024;

pub const SAMPLE_PROJECT_NAME: &str = "Download page";
pub const SAMPLE_PROMPT: &str =
    "Check the download version against the release notes. Show me the correction before saving.";

const SAMPLE_INDEX_MD: &str = concat!(
    "# Download page\n\n",
    "Install the desktop app for your platform.\n\n",
    "## Current version\n\n",
    "Download version 2.3.0 for Mac, Windows or Linux.\n",
);

const SAMPLE_RELEASES_MD: &str = concat!(
    "# Release notes\n\n",
    "Desktop app version 2.3.1 fixes a startup issue on all platforms.\n",
);

/// Host-verified file content read during the active session for Review source evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceExcerpt {
    pub relative_path: String,
    pub file_name: String,
    pub line_count: usize,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Empty,
    Ready,
    Running,
    Review,
    Applying,
    Applied,
    Stopping,
    StopUnconfirmed,
    FinishingSave,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    pub available: bool,
    pub worker_found: bool,
    pub worker_path: Option<String>,
    pub confinement_summary: String,
    pub memory_only: bool,
    pub conversation_saved: bool,
    pub max_tool_calls: u32,
    pub max_file_bytes: usize,
    pub max_cumulative_read_bytes: usize,
    pub model_deadline_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    pub id: Uuid,
    pub role: String,
    pub text: String,
    #[serde(default)]
    pub sources_read: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTimings {
    pub first_activity_ms: u64,
    pub total_ms: u64,
    pub model_calls: u32,
    pub tool_calls: u32,
    pub buffered_sse: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSnapshot {
    pub session_id: String,
    pub generation: u64,
    #[serde(default)]
    pub revision: u64,
    pub phase: SessionPhase,
    pub project_root: Option<String>,
    pub project_name: Option<String>,
    pub is_sample_project: bool,
    pub sample_files: Vec<String>,
    pub suggested_prompt: Option<String>,
    pub pinned_model: Option<String>,
    pub pinned_model_label: Option<String>,
    pub progress_stage: Option<ProgressStage>,
    pub progress_detail: Option<String>,
    pub messages: Vec<AgentMessage>,
    pub sources_read: Vec<String>,
    pub source_excerpts: Vec<SourceExcerpt>,
    pub staged_proposal: Option<StagedProposal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<Uuid>,
    pub last_apply: Option<ApplyOutcome>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub last_timings: Option<TurnTimings>,
    #[serde(default)]
    pub uncertain_calls: Vec<UncertainCallRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_assessment: Option<CompletionAssessment>,
    #[serde(default)]
    pub eligible_observation_count: usize,
}

/// Configurable bounds and runtime overrides for `AgentService`.
#[derive(Debug, Clone)]
pub struct AgentServiceConfig {
    pub worker_binary: Option<PathBuf>,
    pub device_id: String,
    pub max_tool_calls: u32,
    pub read_limits: FileReadLimits,
    pub model_deadline: Duration,
}

impl Default for AgentServiceConfig {
    fn default() -> Self {
        Self {
            worker_binary: None,
            device_id: default_device_id(),
            max_tool_calls: DEFAULT_MAX_TOOL_CALLS_PER_TURN,
            read_limits: FileReadLimits::default(),
            model_deadline: Duration::from_secs(DEFAULT_MODEL_DEADLINE_SECS),
        }
    }
}

fn default_device_id() -> String {
    if cfg!(target_os = "macos") {
        "macos-local".into()
    } else if cfg!(windows) {
        "windows-local".into()
    } else {
        "linux-local".into()
    }
}

struct LiveWorker {
    session_id: String,
    process: ConfinedWorkerProcess,
    host_seq: u64,
    validator: FrameValidator,
}

#[derive(Default)]
struct WorkerSlot {
    live: Option<LiveWorker>,
    closing: Option<watch::Receiver<()>>,
}

enum Shutdown {
    Cancel(String),
    Close,
    Kill,
}

impl LiveWorker {
    async fn cancel(&mut self, run_id: &str) -> bool {
        let id = format!("cancel_{}", Uuid::new_v4().simple());
        tokio::time::timeout(STOP_GRACE_PERIOD, async {
            if self
                .send(
                    Some(run_id.to_owned()),
                    HostMessage::Cancel {
                        request_id: id.clone(),
                        reason: "user_stop".into(),
                    },
                )
                .await
                .is_err()
            {
                return false;
            }
            while let Ok(Some(env)) = self.recv().await {
                if let WorkerMessage::CancelAck { request_id, idle } = env.body
                    && request_id == id
                    && env.run_id.as_deref() == Some(run_id)
                {
                    return idle;
                }
            }
            false
        })
        .await
        .unwrap_or(false)
    }

    async fn close(&mut self) -> bool {
        let grace = Duration::from_millis(500);
        tokio::time::timeout(grace, async {
            let _ = self
                .send(
                    None,
                    HostMessage::Close {
                        request_id: format!("close_{}", Uuid::new_v4().simple()),
                    },
                )
                .await;
            self.process.wait_with_timeout(grace).await.unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    async fn send(
        &mut self,
        run_id: Option<String>,
        body: HostMessage,
    ) -> Result<(), AgentClientError> {
        self.host_seq = self.host_seq.saturating_add(1);
        let env = HostEnvelope {
            version: PROTOCOL_VERSION,
            session_id: self.session_id.clone(),
            run_id,
            seq: self.host_seq,
            body,
        };
        let bytes = encode_frame(&env).map_err(|e| AgentClientError::Protocol(e.to_string()))?;
        self.process
            .stdin
            .write_all(&bytes)
            .await
            .map_err(|e| AgentClientError::WorkerFailed(format!("Failed writing frame: {e}")))?;
        self.process
            .stdin
            .flush()
            .await
            .map_err(|e| AgentClientError::WorkerFailed(format!("Failed flushing frame: {e}")))?;
        Ok(())
    }

    async fn send_model_result(
        &mut self,
        run_id: &str,
        request_id: String,
        status: u16,
        content_type: String,
        body: String,
        error: Option<ProtocolError>,
    ) -> Result<(), AgentClientError> {
        self.send(
            Some(run_id.to_owned()),
            HostMessage::ModelResult {
                request_id,
                status,
                content_type,
                body,
                error,
            },
        )
        .await
    }

    async fn send_tool_result(
        &mut self,
        run_id: &str,
        ids: (String, String, String),
        ok: bool,
        output: String,
        staged_proposal: bool,
    ) -> Result<(), AgentClientError> {
        let (request_id, call_id, tool_name) = ids;
        self.send(
            Some(run_id.to_owned()),
            HostMessage::ToolResult {
                request_id,
                call_id,
                tool_name,
                ok,
                output,
                staged_proposal,
            },
        )
        .await
    }

    async fn recv(&mut self) -> Result<Option<WorkerEnvelope>, AgentClientError> {
        let maybe = read_worker_frame(&mut self.process.stdout).await?;
        if let Some(ref env) = maybe {
            self.validator
                .validate_worker(env)
                .map_err(|e| AgentClientError::Protocol(e.to_string()))?;
        }
        Ok(maybe)
    }
}

async fn read_worker_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<WorkerEnvelope>, AgentClientError> {
    let mut len_buf = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        let n = reader
            .read(&mut len_buf[read..])
            .await
            .map_err(|e| AgentClientError::WorkerFailed(e.to_string()))?;
        if n == 0 {
            return if read == 0 {
                Ok(None)
            } else {
                Err(AgentClientError::WorkerFailed(
                    "Worker closed pipe mid-frame.".into(),
                ))
            };
        }
        read += n;
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(AgentClientError::Protocol(format!(
            "Worker emitted invalid frame length {len}."
        )));
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .await
        .map_err(|e| AgentClientError::WorkerFailed(e.to_string()))?;
    let env: WorkerEnvelope =
        decode_payload(&payload).map_err(|e| AgentClientError::Protocol(e.to_string()))?;
    Ok(Some(env))
}

struct SessionState {
    session_id: String,
    generation: u64,
    revision: u64,
    phase: SessionPhase,
    grant: Option<ProjectGrant>,
    is_sample_project: bool,
    sample_files: Vec<String>,
    suggested_prompt: Option<String>,
    _sample_dir: Option<tempfile::TempDir>,
    pinned_model: Option<String>,
    pinned_model_label: Option<String>,
    progress_stage: Option<ProgressStage>,
    progress_detail: Option<String>,
    messages: Vec<AgentMessage>,
    sources_read: Vec<String>,
    source_excerpts: Vec<SourceExcerpt>,
    file_refs: HashMap<String, ReadFileRecord>,
    staged_proposal: Option<StagedProposal>,
    pending_request: Option<Uuid>,
    last_apply: Option<ApplyOutcome>,
    pending_context_notes: Vec<String>,
    last_error: Option<String>,
    last_error_code: Option<String>,
    last_timings: Option<TurnTimings>,
    evidence_ledger: EvidenceLedger,
    uncertain_calls: Vec<UncertainCallRecord>,
    completion_assessment: Option<CompletionAssessment>,
    active_run_id: Option<String>,
    in_atomic_commit: bool,
}

impl SessionState {
    fn empty(generation: u64) -> Self {
        Self {
            session_id: format!("sess_{}", Uuid::new_v4().simple()),
            generation,
            revision: 0,
            phase: SessionPhase::Empty,
            grant: None,
            is_sample_project: false,
            sample_files: Vec::new(),
            suggested_prompt: None,
            _sample_dir: None,
            pinned_model: None,
            pinned_model_label: None,
            progress_stage: None,
            progress_detail: None,
            messages: Vec::new(),
            sources_read: Vec::new(),
            source_excerpts: Vec::new(),
            file_refs: HashMap::new(),
            staged_proposal: None,
            pending_request: None,
            last_apply: None,
            pending_context_notes: Vec::new(),
            last_error: None,
            last_error_code: None,
            last_timings: None,
            evidence_ledger: EvidenceLedger::default(),
            uncertain_calls: Vec::new(),
            completion_assessment: None,
            active_run_id: None,
            in_atomic_commit: false,
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    fn snapshot(&self) -> AgentSessionSnapshot {
        AgentSessionSnapshot {
            session_id: self.session_id.clone(),
            generation: self.generation,
            revision: self.revision,
            phase: self.phase,
            project_root: self
                .grant
                .as_ref()
                .map(|g| g.root.to_string_lossy().into_owned()),
            project_name: self.grant.as_ref().map(|g| g.display_name.clone()),
            is_sample_project: self.is_sample_project,
            sample_files: self.sample_files.clone(),
            suggested_prompt: self.suggested_prompt.clone(),
            pinned_model: self.pinned_model.clone(),
            pinned_model_label: self.pinned_model_label.clone(),
            progress_stage: self.progress_stage,
            progress_detail: self.progress_detail.clone(),
            messages: self.messages.clone(),
            sources_read: self.sources_read.clone(),
            source_excerpts: self.source_excerpts.clone(),
            staged_proposal: self.staged_proposal.clone(),
            pending_request: self.pending_request,
            last_apply: self.last_apply.clone(),
            last_error: self.last_error.clone(),
            last_error_code: self.last_error_code.clone(),
            last_timings: self.last_timings.clone(),
            uncertain_calls: self.uncertain_calls.clone(),
            completion_assessment: self.completion_assessment.clone(),
            eligible_observation_count: self.evidence_ledger.eligible_observation_ids().len(),
        }
    }
}

/// Outcome returned by a host-attached Peer Bridge tool handler (`list_peers`, `peek_peer`,
/// `propose_peer_message`) during an opt-in Nanocode session.
#[derive(Debug, Clone)]
pub struct PeerToolOutcome {
    pub output_json: String,
    pub summary: String,
    pub proposal_id: Option<Uuid>,
}

pub struct TaskToolOutcome {
    pub output_json: String,
    pub pending_request: Option<Uuid>,
}

/// Optional host callback that executes Nanocode's project-scoped Peer Bridge tools.
pub trait PeerToolHandler: Send + Sync {
    fn execute_peer_tool(
        &self,
        project_root: &Path,
        tool_name: &str,
        arguments: &Value,
        policy: &PolicySnapshot,
    ) -> Result<PeerToolOutcome, String>;
}

/// A turn borrows the host's tools. The worker receives data, never a credential.
pub trait TaskTools: Send + Sync {
    fn voice_assignment(&self) -> bool { false }

    /// Narrow the model's tool list for this prediction. Execution still checks each grant.
    fn filter_menu(&self, _menu: &mut Vec<Value>) {}

    fn execute<'a>(
        &'a self,
        call_id: &'a str,
        name: &'a str,
        arguments: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<TaskToolOutcome, AgentClientError>> + Send + 'a>>;
}

/// Host-owned Cloak Agent service shared across CLI, Swift FFI, Tauri, and future GPUI.
pub struct AgentService {
    profile: WorkerProfile,
    config: AgentServiceConfig,
    worker_binary_override: Mutex<Option<PathBuf>>,
    pacing_gate: Mutex<Option<PredictionPacingGate>>,
    peer_handler: Mutex<Option<Arc<dyn PeerToolHandler>>>,
    state: Mutex<SessionState>,
    worker: Arc<AsyncMutex<WorkerSlot>>,
    ledger: OperationLedger,
    cancel_requested: AtomicBool,
    cancel_notify: Notify,
    next_generation: AtomicU64,
}

impl AgentService {
    pub fn new(config: AgentServiceConfig) -> Self {
        let initial_worker = config.worker_binary.clone();
        Self {
            profile: WorkerProfile::ProjectAgent,
            config,
            worker_binary_override: Mutex::new(initial_worker),
            pacing_gate: Mutex::new(None),
            peer_handler: Mutex::new(None),
            state: Mutex::new(SessionState::empty(1)),
            worker: Arc::new(AsyncMutex::new(WorkerSlot::default())),
            ledger: OperationLedger::default(),
            cancel_requested: AtomicBool::new(false),
            cancel_notify: Notify::new(),
            next_generation: AtomicU64::new(2),
        }
    }

    /// A workspace retains its folder grant and adds the desktop's per-turn tools.
    pub fn workspace(config: AgentServiceConfig) -> Self {
        Self {
            profile: WorkerProfile::Workspace,
            ..Self::new(config)
        }
    }

    /// An isolated assignment has no folder. A consultation has no tools either.
    pub fn assignment(
        config: AgentServiceConfig,
        model: &str,
        consult: bool,
    ) -> Result<Self, AgentClientError> {
        if model.trim().is_empty() {
            return Err(AgentClientError::NoModelSelected);
        }
        let mut service = Self::new(config);
        service.profile = if consult {
            WorkerProfile::Consult
        } else {
            WorkerProfile::Assistant
        };
        let st = service.state.get_mut().unwrap_or_else(|e| e.into_inner());
        st.phase = SessionPhase::Ready;
        st.pinned_model = Some(model.to_owned());
        Ok(service)
    }

    fn has_folder(&self) -> bool {
        matches!(
            self.profile,
            WorkerProfile::ProjectAgent | WorkerProfile::Workspace
        )
    }

    /// Attaches an optional host Peer Bridge tool handler for opt-in project peer handoffs.
    pub fn set_peer_tool_handler(&self, handler: Option<Arc<dyn PeerToolHandler>>) {
        *self.peer_handler.lock().unwrap_or_else(|e| e.into_inner()) = handler;
    }

    pub fn has_peer_tool_handler(&self) -> bool {
        self.peer_handler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn current_peer_handler(&self) -> Option<Arc<dyn PeerToolHandler>> {
        self.peer_handler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Attaches an optional Skycloak Guide `before_prediction` pacing gate for this session.
    pub fn set_pacing_gate(&self, gate: Option<PredictionPacingGate>) {
        *self.pacing_gate.lock().unwrap_or_else(|e| e.into_inner()) = gate;
    }

    /// Pins the verified worker binary path resolved by the host shell so `capabilities`
    /// and `start_turn` always use the same binary.
    pub fn set_worker_binary(&self, path: PathBuf) {
        *self
            .worker_binary_override
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    fn resolve_worker_bin(&self) -> Option<PathBuf> {
        self.worker_binary_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .or_else(locate_agent_worker_binary)
    }

    /// `capabilities` — reports worker availability, confinement posture, and bounds.
    pub fn capabilities(&self) -> AgentCapabilities {
        let bin = self.resolve_worker_bin();
        let worker_found = bin.as_ref().is_some_and(|p| p.is_file());
        let confinement_summary = if cfg!(target_os = "macos") {
            "macOS Seatbelt sandbox (no network, no disk writes)".into()
        } else if cfg!(windows) {
            "Windows AppContainer (zero network, job-object confined)".into()
        } else {
            cloak_core::probe_linux_sandbox_capabilities().summary
        };
        AgentCapabilities {
            available: worker_found,
            worker_found,
            worker_path: bin.map(|p| p.to_string_lossy().into_owned()),
            confinement_summary,
            memory_only: true,
            conversation_saved: false,
            max_tool_calls: self.config.max_tool_calls,
            max_file_bytes: self.config.read_limits.max_file_bytes,
            max_cumulative_read_bytes: self.config.read_limits.max_cumulative_turn_bytes,
            model_deadline_secs: self.config.model_deadline.as_secs(),
        }
    }

    /// `choose_project` — establishes a session-scoped read grant and pins the local model.
    /// Changing project or model requires ending/clearing any existing active conversation first.
    pub fn choose_project(
        &self,
        dir: &Path,
        pinned_model: impl Into<String>,
        model_label: impl Into<String>,
    ) -> Result<AgentSessionSnapshot, AgentClientError> {
        let model = pinned_model.into();
        if model.trim().is_empty() {
            return Err(AgentClientError::NoModelSelected);
        }
        let label = model_label.into();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(
            st.phase,
            SessionPhase::Running
                | SessionPhase::Stopping
                | SessionPhase::Applying
                | SessionPhase::FinishingSave
        ) {
            return Err(AgentClientError::Busy);
        }
        if st.phase == SessionPhase::StopUnconfirmed {
            return Err(AgentClientError::StopUnconfirmed);
        }
        if st.phase == SessionPhase::Review {
            return Err(AgentClientError::ReviewPending);
        }
        if !st.messages.is_empty()
            && (st.pinned_model.as_deref() != Some(model.as_str())
                || st
                    .grant
                    .as_ref()
                    .is_some_and(|g| std::fs::canonicalize(dir).ok().as_ref() != Some(&g.root)))
        {
            return Err(AgentClientError::InvalidProject(
                "Clear the current conversation before changing the folder or model.".into(),
            ));
        }

        let session_gen = self.next_generation.fetch_add(1, Ordering::AcqRel);
        let grant = ProjectGrant::open(dir, session_gen)?;
        *st = SessionState::empty(session_gen);
        st.grant = Some(grant);
        st.pinned_model = Some(model);
        st.pinned_model_label = Some(if label.trim().is_empty() {
            st.pinned_model.clone().unwrap_or_default()
        } else {
            label
        });
        st.phase = SessionPhase::Ready;
        st.bump();
        Ok(st.snapshot())
    }

    /// Creates a temporary project for checking a download page
    /// (`index.md` + `releases.md`) without requesting access to any personal folder.
    /// The temporary copy is automatically deleted on `clear()` or drop.
    pub fn choose_sample_project(
        &self,
        pinned_model: impl Into<String>,
        model_label: impl Into<String>,
    ) -> Result<AgentSessionSnapshot, AgentClientError> {
        let model = pinned_model.into();
        if model.trim().is_empty() {
            return Err(AgentClientError::NoModelSelected);
        }
        let label = model_label.into();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(
            st.phase,
            SessionPhase::Running
                | SessionPhase::Stopping
                | SessionPhase::Applying
                | SessionPhase::FinishingSave
        ) {
            return Err(AgentClientError::Busy);
        }
        if st.phase == SessionPhase::StopUnconfirmed {
            return Err(AgentClientError::StopUnconfirmed);
        }
        if st.phase == SessionPhase::Review {
            return Err(AgentClientError::ReviewPending);
        }
        if !st.messages.is_empty() {
            return Err(AgentClientError::InvalidProject(
                "Clear the current conversation before starting the sample project.".into(),
            ));
        }

        let tmp = tempfile::Builder::new()
            .prefix("cloak-agent-draft-")
            .tempdir()
            .map_err(|e| AgentClientError::Io(e.to_string()))?;
        std::fs::write(tmp.path().join("index.md"), SAMPLE_INDEX_MD)
            .map_err(|e| AgentClientError::Io(e.to_string()))?;
        std::fs::write(tmp.path().join("releases.md"), SAMPLE_RELEASES_MD)
            .map_err(|e| AgentClientError::Io(e.to_string()))?;

        let session_gen = self.next_generation.fetch_add(1, Ordering::AcqRel);
        let mut grant = ProjectGrant::open(tmp.path(), session_gen)?;
        grant.display_name = SAMPLE_PROJECT_NAME.to_owned();
        *st = SessionState::empty(session_gen);
        st.grant = Some(grant);
        st.is_sample_project = true;
        st.sample_files = vec!["index.md".into(), "releases.md".into()];
        st.suggested_prompt = Some(SAMPLE_PROMPT.to_owned());
        st._sample_dir = Some(tmp);
        st.pinned_model = Some(model);
        st.pinned_model_label = Some(if label.trim().is_empty() {
            st.pinned_model.clone().unwrap_or_default()
        } else {
            label
        });
        st.phase = SessionPhase::Ready;
        st.bump();
        Ok(st.snapshot())
    }

    /// Revokes the active folder grant immediately (e.g., folder access revoked during read).
    pub fn revoke_project_grant(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut g) = st.grant {
            g.revoked = true;
        }
        st.staged_proposal = None;
        st.file_refs.clear();
        st.bump();
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_waiters();
    }

    /// `observe` — side-effect-free read of the current session state.
    pub fn observe(&self) -> AgentSessionSnapshot {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }

    /// `review` — returns the currently staged proposal waiting for approval.
    pub fn review(&self) -> Option<StagedProposal> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .staged_proposal
            .clone()
    }

    /// `discard` — destroys the staged proposal and returns the session to `Ready`.
    pub fn discard(&self, operation_id: Uuid) -> Result<AgentSessionSnapshot, AgentClientError> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(prop) = st.staged_proposal.as_ref() else {
            return Err(AgentClientError::ProposalNotFound(operation_id.to_string()));
        };
        if prop.operation_id != operation_id {
            return Err(AgentClientError::ProposalNotFound(operation_id.to_string()));
        }
        let path = prop.relative_path.clone();
        st.staged_proposal = None;
        st.phase = SessionPhase::Ready;
        st.progress_stage = None;
        st.progress_detail = None;
        st.pending_context_notes.push(format!(
            "User discarded the proposed edit to {path}. The file was not modified."
        ));
        st.bump();
        Ok(st.snapshot())
    }

    /// Appends host-verified context notes to be delivered on the next turn.
    pub fn push_context_notes(&self, notes: Vec<String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut added = false;
        for note in notes {
            let trimmed = note.trim();
            if !trimmed.is_empty() {
                st.pending_context_notes.push(trimmed.to_owned());
                added = true;
            }
        }
        if added {
            st.bump();
        }
    }

    /// Resolves a host-owned external review action (Apply, Undo, or Discard committed by a
    /// desktop shell such as GPUI's `ProjectCommit`) so the live worker returns from `Review`
    /// to `Ready` and receives the verified outcome on the next turn.
    pub fn resolve_external_review(&self, note: Option<String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.staged_proposal = None;
        if st.phase == SessionPhase::Review {
            st.phase = SessionPhase::Ready;
            st.progress_stage = None;
            st.progress_detail = None;
        }
        if let Some(text) = note {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                st.pending_context_notes.push(trimmed.to_owned());
            }
        }
        st.bump();
    }

    /// `apply` — interactive-host-only atomic patch application by `operation_id`.
    pub fn apply(
        &self,
        operation_id: Uuid,
        live_policy: &PolicySnapshot,
    ) -> Result<ApplyOutcome, AgentClientError> {
        // Idempotent replay fast path even after proposal was cleared from Review.
        if let Some(existing) = self.ledger.get(operation_id) {
            return Ok(match existing {
                ApplyOutcome::Applied {
                    operation_id,
                    relative_path,
                    result_sha256,
                    ..
                } => ApplyOutcome::Applied {
                    operation_id,
                    relative_path,
                    result_sha256,
                    idempotent_replay: true,
                },
                other => other,
            });
        }

        let (grant, session_gen, proposal) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.phase == SessionPhase::StopUnconfirmed {
                return Err(AgentClientError::StopUnconfirmed);
            }
            let Some(prop) = st.staged_proposal.clone() else {
                return Err(AgentClientError::ProposalNotFound(operation_id.to_string()));
            };
            if prop.operation_id != operation_id {
                return Err(AgentClientError::ProposalNotFound(operation_id.to_string()));
            }
            let Some(grant) = st.grant.clone() else {
                return Err(AgentClientError::NoProjectSelected);
            };
            st.phase = SessionPhase::Applying;
            st.in_atomic_commit = true;
            st.bump();
            (grant, st.generation, prop)
        };

        let result = apply_staged_proposal(
            &grant,
            session_gen,
            &proposal,
            live_policy,
            &self.ledger,
            Utc::now(),
        );

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.in_atomic_commit = false;
        if st.generation != session_gen {
            return result;
        }
        match &result {
            Ok(outcome) => {
                st.last_apply = Some(outcome.clone());
                st.staged_proposal = None;
                match outcome {
                    ApplyOutcome::Applied { relative_path, .. } => {
                        st.phase = SessionPhase::Applied;
                        st.pending_context_notes.push(format!(
                            "User approved and applied your patch to {relative_path}. Re-read it before proposing further edits."
                        ));
                    }
                    ApplyOutcome::Unchanged { reason, .. }
                    | ApplyOutcome::NeedsInspection { reason, .. } => {
                        st.phase = SessionPhase::Failed;
                        st.last_error = Some(reason.clone());
                        st.last_error_code = Some("apply_reconciliation".into());
                    }
                }
            }
            Err(err) => {
                st.phase = SessionPhase::Review;
                st.last_error = Some(err.to_string());
                st.last_error_code = Some(err.code().to_owned());
            }
        }
        st.bump();
        result
    }

    async fn worker_slot(&self) -> Result<OwnedMutexGuard<WorkerSlot>, AgentClientError> {
        tokio::time::timeout(WORKER_RELEASE_TIMEOUT, async {
            loop {
                let slot = self.worker.clone().lock_owned().await;
                let Some(mut closed) = slot.closing.clone() else {
                    return Ok(slot);
                };
                // A closed sender with the marker still present means cleanup aborted.
                if closed.has_changed().is_err() {
                    return Err(AgentClientError::StopUnconfirmed);
                }
                drop(slot);
                let _ = closed.changed().await;
            }
        })
        .await
        .map_err(|_| AgentClientError::StopUnconfirmed)?
    }

    // A dropped Stop or turn must not cancel process cleanup. The cleanup task
    // hands back the slot so the caller can publish its result before another run.
    async fn shutdown_worker(
        &self,
        mut slot: OwnedMutexGuard<WorkerSlot>,
        action: Shutdown,
    ) -> (OwnedMutexGuard<WorkerSlot>, Result<bool, AgentClientError>) {
        let Some(mut worker) = slot.live.take() else {
            return (slot, Ok(false));
        };
        let (done, closing) = watch::channel(());
        slot.closing = Some(closing);
        drop(slot);
        let workers = self.worker.clone();
        let cleanup = tokio::spawn(async move {
            let idle = match &action {
                Shutdown::Cancel(id) => worker.cancel(id).await,
                _ => false,
            };
            let closed = matches!(action, Shutdown::Close) && worker.close().await;
            let result = if idle || closed {
                Ok(false)
            } else {
                worker.process.force_kill().await.map(|()| true)
            };
            let mut slot = workers.lock_owned().await;
            if idle || result.is_err() {
                slot.live = Some(worker);
            }
            slot.closing = None;
            drop(done);
            (slot, result)
        });
        match cleanup.await {
            Ok(finished) => finished,
            Err(_) => (
                self.worker.clone().lock_owned().await,
                Err(AgentClientError::StopUnconfirmed),
            ),
        }
    }

    /// Stop only the run that was active when this request was accepted.
    pub async fn stop(&self) -> Result<AgentSessionSnapshot, AgentClientError> {
        let (session_gen, run_id) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.in_atomic_commit {
                st.phase = SessionPhase::FinishingSave;
                st.bump();
                return Ok(st.snapshot());
            }
            // Repeated Stop calls join the same shutdown. The generation and
            // run check after acquiring the slot keeps a later turn untouched.
            st.staged_proposal = None;
            st.bump();
            let Some(run_id) = st.active_run_id.clone() else {
                if st.phase == SessionPhase::Review {
                    st.phase = SessionPhase::Ready;
                }
                return Ok(st.snapshot());
            };
            st.phase = SessionPhase::Stopping;
            self.cancel_requested.store(true, Ordering::Release);
            (st.generation, run_id)
        };
        self.cancel_notify.notify_waiters();

        // A continuing turn handles its own cancellation. If its future was dropped,
        // the worker is still in the slot and we complete the same protocol here.
        let slot = self.worker_slot().await;
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.generation != session_gen
                || st.active_run_id.as_ref() != Some(&run_id)
                || st.phase != SessionPhase::Stopping
            {
                return Ok(st.snapshot());
            }
        }
        let Ok(slot) = slot else {
            self.finish_failed(session_gen, &run_id, &AgentClientError::StopUnconfirmed);
            return Ok(self.observe());
        };
        let (_slot, result) = self
            .shutdown_worker(slot, Shutdown::Cancel(run_id.clone()))
            .await;
        match result {
            Ok(true) => self.reset_after_forced_kill(session_gen),
            Ok(false) => self.finish_failed(session_gen, &run_id, &AgentClientError::Cancelled),
            Err(err) => self.finish_failed(session_gen, &run_id, &err),
        }
        Ok(self.observe())
    }

    fn reset_after_forced_kill(&self, expected_gen: u64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation == expected_gen {
            let next_gen = self.next_generation.fetch_add(1, Ordering::AcqRel);
            *st = SessionState::empty(next_gen);
            st.last_error = Some(
                "The worker did not confirm Stop. Cloak terminated it and reset the session."
                    .into(),
            );
            st.last_error_code = Some("worker_killed_on_stop".into());
            st.bump();
        }
    }

    /// `clear` — cancels active work, invalidates session generation, closes worker,
    /// and discards all in-memory state.
    pub async fn clear(&self) -> AgentSessionSnapshot {
        let next_gen = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let next_gen = self.next_generation.fetch_add(1, Ordering::AcqRel);
            self.cancel_requested.store(true, Ordering::Release);
            *st = SessionState::empty(next_gen);
            st.phase = SessionPhase::Stopping;
            next_gen
        };
        self.cancel_notify.notify_waiters();
        self.ledger.clear();

        let result = match self.worker_slot().await {
            Ok(slot) if self.current_gen() == next_gen => {
                self.shutdown_worker(slot, Shutdown::Close).await.1
            }
            Ok(_) => return self.observe(),
            Err(err) => Err(err),
        };
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation == next_gen {
            if let Err(err) = result {
                st.phase = SessionPhase::StopUnconfirmed;
                st.last_error = Some("Cloak could not confirm the agent worker exited.".into());
                st.last_error_code = Some(err.code().to_owned());
            } else {
                st.phase = SessionPhase::Empty;
                self.cancel_requested.store(false, Ordering::Release);
            }
            st.bump();
        }
        st.snapshot()
    }

    async fn ensure_worker(
        &self,
        slot: &mut Option<LiveWorker>,
        session_id: &str,
        model_label: &str,
    ) -> Result<(), AgentClientError> {
        if let Some(existing) = slot.as_ref()
            && existing.session_id == session_id
        {
            return Ok(());
        }
        let binary = self.resolve_worker_bin().ok_or_else(|| {
            AgentClientError::ConfinementFailed(
                "Could not locate verified cloak-agent worker binary.".into(),
            )
        })?;
        let process = spawn_confined_worker(&binary, self.profile)?;
        // The desktop can drop the turn future at any await, even during startup.
        let live = slot.insert(LiveWorker {
            session_id: session_id.to_owned(),
            process,
            host_seq: 0,
            validator: FrameValidator::new(session_id.to_owned()),
        });
        let hello_id = format!("hello_{}", Uuid::new_v4().simple());
        let peer_handoffs_enabled = self.has_folder() && self.has_peer_tool_handler();
        live.send(
            None,
            HostMessage::Hello {
                request_id: hello_id.clone(),
                profile: self.profile,
                model_label: model_label.to_owned(),
                max_tool_calls: self.config.max_tool_calls,
                instructions_override: None,
                peer_handoffs_enabled,
            },
        )
        .await?;
        let ready = tokio::time::timeout(Duration::from_secs(10), live.recv())
            .await
            .map_err(|_| {
                AgentClientError::WorkerFailed("Worker timed out during protocol handshake.".into())
            })??;
        match ready.map(|env| env.body) {
            Some(WorkerMessage::Ready {
                request_id,
                profile,
                capabilities,
            }) if request_id == hello_id
                && capabilities.memory_only
                && profile == self.profile
                && capabilities.profile == self.profile =>
            {
                Ok(())
            }
            other => Err(AgentClientError::Protocol(format!(
                "Unexpected worker handshake response: {other:?}"
            ))),
        }
    }

    /// `start_turn` — runs one bounded agent turn through the confined worker & host transport.
    pub async fn start_turn(
        &self,
        prompt: impl Into<String>,
        transport: Arc<dyn HostModelTransport>,
        policy_provider: Arc<dyn Fn() -> PolicySnapshot + Send + Sync>,
    ) -> Result<AgentSessionSnapshot, AgentClientError> {
        self.start_turn_with_tool_checkpoint(prompt, transport, policy_provider, |_, _, _| Ok(()))
            .await
    }

    /// Record an observed call before it runs and its minimal receipt before the worker
    /// can continue. File contents and patch arguments stay in the live session.
    pub async fn start_turn_with_tool_checkpoint(
        &self,
        prompt: impl Into<String>,
        transport: Arc<dyn HostModelTransport>,
        policy_provider: Arc<dyn Fn() -> PolicySnapshot + Send + Sync>,
        checkpoint: impl Fn(&str, &str, Option<&str>) -> Result<(), String> + Send + Sync,
    ) -> Result<AgentSessionSnapshot, AgentClientError> {
        self.run_turn(
            prompt.into(),
            transport,
            Some(policy_provider),
            None,
            checkpoint,
        )
        .await
    }

    pub async fn run_turn(
        &self,
        prompt_text: String,
        transport: Arc<dyn HostModelTransport>,
        policy_provider: Option<Arc<dyn Fn() -> PolicySnapshot + Send + Sync>>,
        tools: Option<&dyn TaskTools>,
        checkpoint: impl Fn(&str, &str, Option<&str>) -> Result<(), String> + Send + Sync,
    ) -> Result<AgentSessionSnapshot, AgentClientError> {
        if prompt_text.trim().is_empty() {
            return Err(AgentClientError::Protocol("Prompt cannot be empty.".into()));
        }

        let (session_id, session_gen, run_id, pinned_model, model_label, context_notes) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match st.phase {
                SessionPhase::Running
                | SessionPhase::Stopping
                | SessionPhase::Applying
                | SessionPhase::FinishingSave => return Err(AgentClientError::Busy),
                SessionPhase::Review => return Err(AgentClientError::ReviewPending),
                SessionPhase::StopUnconfirmed => return Err(AgentClientError::StopUnconfirmed),
                SessionPhase::Empty => return Err(AgentClientError::NoProjectSelected),
                SessionPhase::Ready | SessionPhase::Applied | SessionPhase::Failed => {}
            }
            if self.has_folder() {
                st.grant
                    .as_ref()
                    .ok_or(AgentClientError::NoProjectSelected)?
                    .ensure_valid(st.generation)?;
            }
            let Some(model) = st.pinned_model.clone() else {
                return Err(AgentClientError::NoModelSelected);
            };
            let label = st
                .pinned_model_label
                .clone()
                .unwrap_or_else(|| model.clone());
            let run_id = format!("run_{}", Uuid::new_v4().simple());
            self.cancel_requested.store(false, Ordering::Release);
            st.phase = SessionPhase::Running;
            st.active_run_id = Some(run_id.clone());
            st.progress_stage = Some(ProgressStage::StartingModel);
            st.progress_detail = None;
            st.last_error = None;
            st.last_error_code = None;
            st.staged_proposal = None;
            st.pending_request = None;
            st.messages.push(AgentMessage {
                id: Uuid::new_v4(),
                role: "user".into(),
                text: prompt_text.clone(),
                sources_read: Vec::new(),
                created_at: Utc::now(),
            });
            let notes = std::mem::take(&mut st.pending_context_notes);
            st.bump();
            (
                st.session_id.clone(),
                st.generation,
                run_id,
                model,
                label,
                notes,
            )
        };

        let turn_started = Instant::now();
        let mut first_activity_ms: Option<u64> = None;
        let mut buffered_sse = false;
        let mut model_calls: u32 = 0;
        let mut tool_calls_executed: u32 = 0;
        let mut cumulative_read_bytes: usize = 0;
        let mut turn_sources_read: Vec<String> = Vec::new();
        let mut delegated = false;
        let mut direction: Option<String> = None;
        let mut observed_batch: Vec<ObservedToolCall> = Vec::new();
        let mut used_call_ids: HashSet<String> = HashSet::new();
        let mut run_closed_for_review = false;
        let mut pending_request = None;
        let mut turn_evidence = EvidenceLedger::default();
        let pacing_gate = self
            .pacing_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let quill_stopped = || async {
            match &pacing_gate {
                Some(gate) => gate.stopped().await,
                None => std::future::pending::<()>().await,
            }
        };
        let mut worker_slot = self.turn_worker_slot(session_gen, &run_id).await?;
        if worker_slot
            .live
            .as_ref()
            .is_some_and(|worker| worker.session_id != session_id)
        {
            let (slot, result) = self.shutdown_worker(worker_slot, Shutdown::Kill).await;
            worker_slot = slot;
            if let Err(err) = result {
                self.finish_failed(session_gen, &run_id, &err);
                return Err(err);
            }
        }
        let interrupted = self.cancel_notify.notified();
        tokio::pin!(interrupted);
        interrupted.as_mut().enable();
        let startup = async {
            if self.cancel_requested.load(Ordering::Acquire) || self.current_gen() != session_gen {
                return Err(AgentClientError::Cancelled);
            }
            self.ensure_worker(&mut worker_slot.live, &session_id, &model_label)
                .await?;
            if self.cancel_requested.load(Ordering::Acquire) || self.current_gen() != session_gen {
                return Err(AgentClientError::Cancelled);
            }
            let worker = worker_slot.live.as_mut().expect("worker initialized");
            worker.validator.set_active_run(Some(run_id.clone()));
            worker
                .send(
                    Some(run_id.clone()),
                    HostMessage::Turn {
                        request_id: format!("turn_{}", Uuid::new_v4().simple()),
                        prompt: prompt_text,
                        context_notes,
                        passages: None,
                        passage_count: None,
                    },
                )
                .await
        };
        let started = tokio::select! {
            biased;
            () = &mut interrupted => Err(AgentClientError::Cancelled),
            result = startup => result,
        };
        if let Err(err) = started {
            let (_slot, result) = self.shutdown_worker(worker_slot, Shutdown::Kill).await;
            let err = result.err().unwrap_or(err);
            self.finish_failed(session_gen, &run_id, &err);
            return Err(err);
        }
        let mut final_answer: Option<String> = None;
        let mut fatal_err: Option<AgentClientError> = None;
        let mut reset_worker = false;
        let mut cancel_worker = false;
        let voice_gate = pacing_gate.as_ref().filter(|gate| gate.local_voice_source().is_some());
        let reviewer = self.profile == WorkerProfile::Consult;
        let mut retry_empty = voice_gate.is_some() && !reviewer && tools.is_some_and(TaskTools::voice_assignment);
        let superseded = |revision| voice_gate.is_some_and(|gate| gate.input_changed(revision));
        let mut prediction_revision = 0;

        'turn: loop {
            let cancel_fut = self.cancel_notify.notified();
            tokio::pin!(cancel_fut);
            cancel_fut.as_mut().enable();

            if self.cancel_requested.load(Ordering::Acquire) || self.current_gen() != session_gen {
                fatal_err = Some(if self.ensure_grant_alive(session_gen).is_err() {
                    reset_worker = true;
                    AgentClientError::GrantRevoked
                } else {
                    cancel_worker = true;
                    AgentClientError::Cancelled
                });
                break;
            }

            let worker = worker_slot.live.as_mut().expect("worker started");
            let next_env = tokio::select! {
                biased;
                () = &mut cancel_fut => {
                    continue;
                }
                () = quill_stopped() => {
                    cancel_worker = true;
                    fatal_err = Some(AgentClientError::Cancelled);
                    break;
                }
                res = worker.recv() => res,
            };

            let env = match next_env {
                Ok(Some(env)) => env,
                Ok(None) => {
                    reset_worker = true;
                    fatal_err = Some(AgentClientError::WorkerFailed(
                        "Worker disconnected before finishing the turn.".into(),
                    ));
                    break;
                }
                Err(err) => {
                    reset_worker = true;
                    fatal_err = Some(err);
                    break;
                }
            };

            match env.body {
                WorkerMessage::Progress { stage, detail, .. } => {
                    self.update_progress(session_gen, stage, detail);
                }
                WorkerMessage::ModelRequest {
                    request_id,
                    endpoint_path,
                    mut body,
                } => {
                    if run_closed_for_review {
                        let err = AgentClientError::Protocol(
                            "Worker requested a model turn after staging a proposal.".into(),
                        );
                        reset_worker = true;
                        fatal_err = Some(err);
                        break;
                    }
                    if endpoint_path != "/v1/responses" {
                        let err = AgentClientError::Protocol(format!(
                            "Unexpected worker model endpoint '{endpoint_path}'."
                        ));
                        reset_worker = true;
                        fatal_err = Some(err);
                        break;
                    }
                    if let Err(err) = self.ensure_grant_alive(session_gen) {
                        reset_worker = true;
                        fatal_err = Some(err);
                        break;
                    }
                    // A spoken correction can replace only an in-flight local prediction.
                    // Reuse the worker request and its original step allowance, never replay tools.
                    let transport_res = loop {
                        // A file-free task may only continue after an observed tool request.
                        // A silent nudge from the model loop is not a new user request.
                        if model_calls > self.config.max_tool_calls
                            || (!self.has_folder() && model_calls > tool_calls_executed)
                        {
                            fatal_err = Some(AgentClientError::LimitExceeded(
                                "Model step limit reached.".to_owned(),
                            ));
                            reset_worker = true;
                            break 'turn;
                        }
                        if let Some(gate) = pacing_gate.as_ref() {
                            let p_cancel = self.cancel_notify.notified();
                            tokio::pin!(p_cancel);
                            p_cancel.as_mut().enable();
                            let (decision, revision) = if self.cancel_requested.load(Ordering::Acquire) {
                                (PacingDecision::Stopped("host_cancelled".into()), 0)
                            } else {
                                tokio::select! {
                                    biased;
                                    () = &mut p_cancel => (PacingDecision::Stopped("host_cancelled".into()), 0),
                                    d = gate.admit_with_revision(!reviewer) => d,
                                }
                            };
                            prediction_revision = revision;
                            match decision {
                                PacingDecision::Proceed => {}
                                PacingDecision::ProceedWithRedirect(note) => {
                                    direction = Some(note);
                                    final_answer = None;
                                    turn_evidence.record_observation(
                                        // A user instruction is context, never proof of work.
                                        (ObservationSourceKind::StepHistory, ToolMutationClass::ReadOnly),
                                        "skycloak_redirect",
                                        "Applied task direction.".to_owned(),
                                        None,
                                        0,
                                        true,
                                    );
                                }
                                PacingDecision::Stopped(_) => {
                                    self.cancel_requested.store(true, Ordering::Release);
                                    continue 'turn;
                                }
                            }
                        }
                        let mut request_body = if voice_gate.is_some() && !reviewer {
                            body.clone()
                        } else {
                            std::mem::take(&mut body)
                        };
                        if let Some(note) = direction.as_deref() {
                            inject_redirect_into_responses_body(&mut request_body, note);
                        }
                        if let Some(host) = tools
                            && let Some(menu) =
                                request_body.get_mut("tools").and_then(Value::as_array_mut)
                        {
                            host.filter_menu(menu);
                        }
                        model_calls = model_calls.saturating_add(1);
                        self.update_progress(session_gen, ProgressStage::WaitingForModel, None);

                        let req = HostResponsesRequest {
                            session_id: session_id.clone(),
                            run_id: run_id.clone(),
                            pinned_model: pinned_model.clone(),
                            body: request_body,
                            deadline: self.config.model_deadline,
                        };
                        let t_cancel = self.cancel_notify.notified();
                        tokio::pin!(t_cancel);
                        t_cancel.as_mut().enable();
                        let changed = async {
                            if let Some(gate) = voice_gate {
                                gate.wait_for_new_input(prediction_revision).await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        };
                        let response = if self.cancel_requested.load(Ordering::Acquire) {
                            Err(AgentClientError::Cancelled)
                        } else {
                            tokio::select! {
                                biased;
                                () = &mut t_cancel => Err(AgentClientError::Cancelled),
                                () = quill_stopped() => Err(AgentClientError::Cancelled),
                                () = changed => Err(AgentClientError::Cancelled),
                                res = transport.responses(req) => res,
                            }
                        };
                        if superseded(prediction_revision) {
                            if reviewer {
                                self.cancel_requested.store(true, Ordering::Release);
                                continue 'turn;
                            }
                            continue;
                        }
                        // A local decoder can finish without returning words or a tool.
                        // Repeat only that prediction once per assignment. The loop counts
                        // both attempts and rechecks Stop and any new spoken direction.
                        if retry_empty
                            && let Ok(reply) = &response
                            && reply.status == 502
                            && serde_json::from_str::<Value>(&reply.body)
                                .is_ok_and(|v| v["error"]["code"] == "empty_result")
                        {
                            retry_empty = false;
                            continue;
                        }
                        break response;
                    };
                    match transport_res {
                        Ok(reply) => {
                            if first_activity_ms.is_none() {
                                first_activity_ms = Some(reply.first_activity_ms);
                            }
                            if reply.buffered_sse {
                                buffered_sse = true;
                            }
                            if !(200..300).contains(&reply.status) {
                                let detail = serde_json::from_str::<Value>(&reply.body).ok();
                                let message = detail.as_ref()
                                    .and_then(|v| v.pointer("/error/message").or_else(|| v.get("message")))
                                    .and_then(Value::as_str)
                                    .unwrap_or_else(|| if detail.is_none() { &reply.body } else { "No details available." });
                                let err = AgentClientError::ModelTransport {
                                    code: format!("http_{}", reply.status),
                                    message: message.chars().take(400).collect(),
                                };
                                let _ = worker
                                    .send_model_result(
                                        &run_id,
                                        request_id,
                                        reply.status,
                                        reply.content_type,
                                        reply.body,
                                        Some(ProtocolError::new(err.code(), err.to_string())),
                                    )
                                    .await;
                                reset_worker = true;
                                fatal_err = Some(err);
                                break;
                            }
                            // Prevalidate observed tool batch: reject repeated call IDs or mixed batches.
                            let calls = &reply.observed_calls;
                            let validation = if calls.iter().any(|c| is_task_tool(&c.name)) {
                                if calls.len() == 1
                                    && tools.is_some()
                                    && matches!(
                                        self.profile,
                                        WorkerProfile::Workspace | WorkerProfile::Assistant
                                    )
                                {
                                    Ok(())
                                } else {
                                    Err(AgentClientError::InvalidToolCall(
                                        "Choose one available action at a time.".into(),
                                    ))
                                }
                            } else if !self.has_folder() && !calls.is_empty() {
                                Err(AgentClientError::InvalidToolCall(
                                    "This task has no project tools.".into(),
                                ))
                            } else {
                                validate_observed_batch(calls, self.has_peer_tool_handler())
                            };
                            if let Err(err) = validation {
                                reset_worker = true;
                                fatal_err = Some(err);
                                break;
                            }
                            observed_batch = reply.observed_calls;
                            let _ = worker
                                .send_model_result(
                                    &run_id,
                                    request_id,
                                    reply.status,
                                    reply.content_type,
                                    reply.body,
                                    None,
                                )
                                .await;
                        }
                        Err(AgentClientError::Cancelled) => {
                            continue;
                        }
                        Err(err) => {
                            let _ = worker
                                .send_model_result(
                                    &run_id,
                                    request_id,
                                    502,
                                    "application/json".into(),
                                    String::new(),
                                    Some(ProtocolError::new(err.code(), err.to_string())),
                                )
                                .await;
                            reset_worker = true;
                            fatal_err = Some(err);
                            break;
                        }
                    }
                }
                WorkerMessage::ToolRequest {
                    request_id,
                    call_id,
                    tool_name,
                    arguments,
                } => {
                    if run_closed_for_review {
                        let err = AgentClientError::Protocol(
                            "Worker requested a tool call after staging a proposal.".into(),
                        );
                        reset_worker = true;
                        fatal_err = Some(err);
                        break;
                    }
                    if tool_calls_executed >= self.config.max_tool_calls {
                        let err = AgentClientError::LimitExceeded(format!(
                            "Reached the limit of {} tool calls in one turn.",
                            self.config.max_tool_calls
                        ));
                        let _ = worker
                            .send_tool_result(
                                &run_id,
                                (request_id, call_id, tool_name),
                                false,
                                err.to_string(),
                                false,
                            )
                            .await;
                        reset_worker = true;
                        fatal_err = Some(err);
                        break;
                    }
                    let matched = match correlate_tool_call(
                        &observed_batch,
                        &mut used_call_ids,
                        &call_id,
                        &tool_name,
                        &arguments,
                    ) {
                        Ok(m) => m,
                        Err(err) => {
                            reset_worker = true;
                            fatal_err = Some(err);
                            break;
                        }
                    };
                    // The host can save or check policy without a session or worker lock.
                    // Both writes use the observed ID, even when Pi supplies a composite ID.
                    drop(worker_slot);
                    let record =
                        |result: Option<&str>| checkpoint(&matched.call_id, &matched.name, result);
                    let attempt = record(None);
                    let policy = (attempt.is_ok()
                        && matches!(
                            matched.name.as_str(),
                            "propose_patch" | "list_peers" | "peek_peer" | "propose_peer_message"
                        ))
                    .then(|| policy_provider.as_ref().map(|provide| provide()))
                    .flatten();
                    worker_slot = self.turn_worker_slot(session_gen, &run_id).await?;
                    if let Err(err) = attempt {
                        reset_worker = true;
                        fatal_err = Some(AgentClientError::Io(err));
                        break;
                    }
                    if self.cancel_requested.load(Ordering::Acquire) {
                        continue;
                    }
                    tool_calls_executed = tool_calls_executed.saturating_add(1);
                    let tool_started = Instant::now();
                    let mutation_class = classify_tool_mutation(&matched.name, None);
                    turn_evidence.begin_in_flight_call(call_id.clone());
                    let mut skipped = superseded(prediction_revision);
                    let outcome = match (matched.name.as_str(), policy) {
                        _ if skipped => {
                            turn_evidence.finish_in_flight_call(&call_id);
                            Err(AgentClientError::Cancelled)
                        }
                        ("read_file", _) => {
                            let rel_path =
                                arguments.get("path").and_then(Value::as_str).unwrap_or("");
                            self.update_progress(
                                session_gen,
                                ProgressStage::ReadingFile,
                                Some(rel_path.to_owned()),
                            );
                            let res = self.snapshot_grant(session_gen).and_then(|grant| {
                                read_project_file(
                                    &grant,
                                    session_gen,
                                    rel_path,
                                    cumulative_read_bytes,
                                    self.config.read_limits,
                                    || self.ensure_grant_alive(session_gen),
                                )
                            });
                            turn_evidence.finish_in_flight_call(&call_id);
                            let step_ms =
                                u64::try_from(tool_started.elapsed().as_millis()).unwrap_or(0);
                            match res {
                                Ok(rec) => {
                                    cumulative_read_bytes =
                                        cumulative_read_bytes.saturating_add(rec.byte_len);
                                    if !turn_sources_read.contains(&rec.relative_path) {
                                        turn_sources_read.push(rec.relative_path.clone());
                                    }
                                    turn_evidence.record_observation(
                                        (
                                            ObservationSourceKind::LiveToolObservation,
                                            mutation_class,
                                        ),
                                        "read_file",
                                        rec.relative_path.clone(),
                                        Some(rec.base_sha256.clone()),
                                        step_ms,
                                        true,
                                    );
                                    let tool_json = json!({
                                        "file_ref": rec.file_ref,
                                        "path": rec.relative_path,
                                        "base_sha256": rec.base_sha256,
                                        "content": rec.content,
                                    })
                                    .to_string();
                                    self.record_read_file(session_gen, rec);
                                    Ok((tool_json, "Project file read.".to_owned()))
                                }
                                Err(err) => {
                                    turn_evidence.record_observation(
                                        (
                                            ObservationSourceKind::LiveToolObservation,
                                            mutation_class,
                                        ),
                                        "read_file",
                                        err.to_string(),
                                        None,
                                        step_ms,
                                        false,
                                    );
                                    Err(err)
                                }
                            }
                        }
                        ("propose_patch", Some(policy)) => {
                            self.update_progress(session_gen, ProgressStage::ProposingPatch, None);
                            let field = |key: &str| {
                                arguments.get(key).and_then(Value::as_str).unwrap_or("")
                            };
                            let file_ref = field("file_ref");
                            let base_sha = field("base_sha256");
                            let res = self.stage_proposal_from_tool(
                                session_gen,
                                &session_id,
                                file_ref,
                                base_sha,
                                field("unified_diff"),
                                &policy,
                            );
                            turn_evidence.finish_in_flight_call(&call_id);
                            let step_ms =
                                u64::try_from(tool_started.elapsed().as_millis()).unwrap_or(0);
                            match res {
                                Ok(prop) => {
                                    run_closed_for_review = true;
                                    turn_evidence.record_observation(
                                        (
                                            ObservationSourceKind::LiveToolObservation,
                                            mutation_class,
                                        ),
                                        "propose_patch",
                                        format!(
                                            "{} (+{} / -{})",
                                            prop.relative_path,
                                            prop.added_lines,
                                            prop.removed_lines
                                        ),
                                        Some(prop.base_sha256.clone()),
                                        step_ms,
                                        true,
                                    );
                                    let receipt = json!({
                                        "status": "staged_for_review",
                                        "operation_id": prop.operation_id.to_string(),
                                        "path": prop.relative_path,
                                        "message": "Proposal staged for user review. File has not been modified."
                                    })
                                    .to_string();
                                    let summary = format!(
                                        "Edit {} staged for review. No file changed.",
                                        prop.operation_id
                                    );
                                    Ok((receipt, summary))
                                }
                                Err(err) => {
                                    turn_evidence.record_observation(
                                        (
                                            ObservationSourceKind::LiveToolObservation,
                                            mutation_class,
                                        ),
                                        "propose_patch",
                                        err.to_string(),
                                        None,
                                        step_ms,
                                        false,
                                    );
                                    Err(err)
                                }
                            }
                        }
                        (
                            peer_tool @ ("list_peers" | "peek_peer" | "propose_peer_message"),
                            Some(policy),
                        ) if peer_tool != "propose_peer_message" || tools.is_none() => {
                            let target_detail = arguments
                                .get("target")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            self.update_progress(
                                session_gen,
                                ProgressStage::BridgingPeer,
                                target_detail,
                            );
                            let res = match (
                                self.current_peer_handler(),
                                self.snapshot_grant(session_gen),
                            ) {
                                (Some(handler), Ok(grant)) => {
                                    self.ensure_grant_alive(session_gen).and_then(|_| {
                                        handler
                                            .execute_peer_tool(
                                                &grant.root,
                                                peer_tool,
                                                &arguments,
                                                &policy,
                                            )
                                            .map_err(AgentClientError::InvalidToolCall)
                                    })
                                }
                                (_, Err(err)) => Err(err),
                                (None, Ok(_)) => Err(AgentClientError::InvalidToolCall(
                                    "Peer handoffs are disabled for this project.".into(),
                                )),
                            };
                            turn_evidence.finish_in_flight_call(&call_id);
                            let step_ms =
                                u64::try_from(tool_started.elapsed().as_millis()).unwrap_or(0);
                            match res {
                                Ok(peer_out) => {
                                    if peer_out.proposal_id.is_some() {
                                        pending_request = peer_out.proposal_id;
                                        run_closed_for_review = true;
                                    }
                                    turn_evidence.record_observation(
                                        (
                                            ObservationSourceKind::LiveToolObservation,
                                            mutation_class,
                                        ),
                                        peer_tool,
                                        peer_out.summary.clone(),
                                        None,
                                        step_ms,
                                        true,
                                    );
                                    Ok((peer_out.output_json, peer_out.summary))
                                }
                                Err(err) => {
                                    turn_evidence.record_observation(
                                        (
                                            ObservationSourceKind::LiveToolObservation,
                                            mutation_class,
                                        ),
                                        peer_tool,
                                        err.to_string(),
                                        None,
                                        step_ms,
                                        false,
                                    );
                                    Err(err)
                                }
                            }
                        }
                        (name, _)
                            if (is_task_tool(name) || name == "propose_peer_message")
                                && let Some(handler) = tools =>
                        {
                            let summary = match name {
                                "find_integrations" => "Finding actions",
                                "delegate_subtask" => "Asking a subagent",
                                _ => "Using an integration",
                            };
                            self.update_progress(
                                session_gen,
                                ProgressStage::BridgingPeer,
                                Some(summary.to_owned()),
                            );
                            // An approval, tool or child may take time. Let Stop own the worker while waiting.
                            drop(worker_slot);
                            let interrupted = self.cancel_notify.notified();
                            tokio::pin!(interrupted);
                            interrupted.as_mut().enable();
                            let result = if self.cancel_requested.load(Ordering::Acquire) {
                                Err(AgentClientError::Cancelled)
                            } else if name == "delegate_subtask"
                                && std::mem::replace(&mut delegated, true)
                            {
                                Err(AgentClientError::LimitExceeded(
                                    "One independent review per turn.".into(),
                                ))
                            } else {
                                tokio::select! {
                                    biased;
                                    () = &mut interrupted => Err(AgentClientError::Cancelled),
                                    // A reviewer observes this same stop. Let it finish its own shutdown and journal.
                                    () = quill_stopped(), if name != "delegate_subtask" => Err(AgentClientError::Cancelled),
                                    out = handler.execute(&matched.call_id, name, &arguments) => out,
                                }
                            };
                            worker_slot = self.turn_worker_slot(session_gen, &run_id).await?;
                            turn_evidence.finish_in_flight_call(&call_id);
                            skipped = name == "delegate_subtask"
                                && matches!(result, Err(AgentClientError::Cancelled))
                                && superseded(prediction_revision);
                            // The child journal and checkpoint record a withdrawn review. It
                            // neither proves completion nor counts as a failed requested action.
                            if !skipped {
                                turn_evidence.record_observation(
                                    (ObservationSourceKind::LiveToolObservation, mutation_class),
                                    name,
                                    summary.to_owned(),
                                    arguments
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .map(|action| crate::files::sha256_hex(action.as_bytes())),
                                    u64::try_from(tool_started.elapsed().as_millis()).unwrap_or(0),
                                    result.is_ok(),
                                );
                            }
                            result.map(|out| {
                                if out.pending_request.is_some() {
                                    pending_request = out.pending_request;
                                    run_closed_for_review = true;
                                }
                                (out.output_json, summary.to_owned())
                            })
                        }
                        (other, _) => {
                            turn_evidence.finish_in_flight_call(&call_id);
                            reset_worker = true;
                            fatal_err = Some(AgentClientError::InvalidToolCall(format!(
                                "Unknown or disallowed tool '{other}'."
                            )));
                            break;
                        }
                    };

                    drop(worker_slot);
                    let saved = match &outcome {
                        _ if skipped => record(Some("Skipped after a change of direction.")),
                        Ok((_, receipt)) => record(Some(receipt)),
                        Err(err) => record(Some(&format!("Tool failed ({}).", err.code()))),
                    };
                    worker_slot = self.turn_worker_slot(session_gen, &run_id).await?;
                    if let Err(err) = saved {
                        reset_worker = true;
                        fatal_err = Some(AgentClientError::Io(err));
                        break;
                    }
                    if self.cancel_requested.load(Ordering::Acquire) {
                        continue;
                    }
                    let (ok, output) = match outcome {
                        _ if skipped => {
                            final_answer = None;
                            (false, "Direction changed. Recheck the current state before continuing.".into())
                        }
                        Ok((body, _)) => (true, body),
                        // A model can correct malformed arguments. Never prompt or pay for a
                        // follow-up after an action was denied or its one reviewer failed.
                        Err(err)
                            if matches!(
                                err,
                                AgentClientError::GrantRevoked | AgentClientError::Cancelled
                            ) || matched.name == "delegate_subtask"
                                || (is_task_tool(&matched.name)
                                    && !matches!(err, AgentClientError::InvalidToolCall(_))) =>
                        {
                            reset_worker = true;
                            fatal_err = Some(err);
                            break;
                        }
                        Err(err) => (false, err.to_string()),
                    };
                    let worker = worker_slot.live.as_mut().expect("worker started");
                    if let Err(err) = worker
                        .send_tool_result(
                            &run_id,
                            (request_id, call_id, tool_name),
                            ok,
                            output,
                            run_closed_for_review,
                        )
                        .await
                    {
                        reset_worker = true;
                        fatal_err = Some(err);
                        break;
                    }
                }
                WorkerMessage::Answer { text, .. } => {
                    self.update_progress(session_gen, ProgressStage::Answering, None);
                    final_answer = Some(text);
                }
                WorkerMessage::TurnEnded {
                    status,
                    idle,
                    answer,
                    staged_proposal,
                    error,
                    ..
                } => {
                    if !idle {
                        reset_worker = true;
                    }
                    // A staged action still needs human review even if the user took over.
                    if !run_closed_for_review && superseded(prediction_revision) {
                        final_answer = None;
                        reset_worker = true;
                        fatal_err = Some(AgentClientError::Cancelled);
                        break;
                    }
                    if let Some(text) = answer {
                        final_answer = Some(text);
                    }
                    match status {
                        TurnEndStatus::Completed | TurnEndStatus::StagedProposal => {
                            if staged_proposal {
                                run_closed_for_review = true;
                            }
                        }
                        TurnEndStatus::Cancelled => {
                            fatal_err = Some(AgentClientError::Cancelled);
                        }
                        TurnEndStatus::Failed => {
                            let msg = error.map_or_else(
                                || "Turn failed inside worker.".to_owned(),
                                |e| e.message,
                            );
                            fatal_err = Some(AgentClientError::WorkerFailed(msg));
                        }
                    }
                    break;
                }
                WorkerMessage::Failed { error, .. } => {
                    // Failure alone says nothing about whether the worker is idle.
                    reset_worker = true;
                    fatal_err = Some(AgentClientError::WorkerFailed(error.message));
                    break;
                }
                WorkerMessage::Ready { .. } | WorkerMessage::CancelAck { .. } => {}
            }
        }

        let mut killed_on_stop = false;
        if reset_worker || cancel_worker {
            let action = if cancel_worker {
                Shutdown::Cancel(run_id.clone())
            } else {
                Shutdown::Kill
            };
            let (slot, result) = self.shutdown_worker(worker_slot, action).await;
            worker_slot = slot;
            match result {
                Ok(killed) => killed_on_stop = cancel_worker && killed,
                Err(err) => fatal_err = Some(err),
            }
        }
        // Publish the result before releasing the protocol to a concurrent stop.
        let _finished_worker = worker_slot;

        let total_ms = u64::try_from(turn_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let timings = TurnTimings {
            first_activity_ms: first_activity_ms.unwrap_or(total_ms),
            total_ms,
            model_calls,
            tool_calls: tool_calls_executed,
            buffered_sse,
        };

        if !run_closed_for_review && fatal_err.is_none() {
            // Prose cannot settle a failed action. A successful retry of that action can.
            let mut seen = HashSet::new();
            if turn_evidence
                .steps()
                .iter()
                .rev()
                .filter(|step| is_task_tool(&step.tool_name))
                .any(|step| seen.insert((&step.tool_name, &step.target_sha256)) && !step.ok)
            {
                fatal_err = Some(AgentClientError::InvalidToolCall(
                    "A requested action did not complete.".into(),
                ));
            }
        }
        if let Some(err) = fatal_err {
            if killed_on_stop {
                self.reset_after_forced_kill(session_gen);
            } else if matches!(err, AgentClientError::GrantRevoked) {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.generation == session_gen {
                    let next_gen = self.next_generation.fetch_add(1, Ordering::AcqRel);
                    *st = SessionState::empty(next_gen);
                    st.last_error = Some(err.to_string());
                    st.last_error_code = Some(err.code().to_owned());
                    st.bump();
                }
            } else {
                self.finish_failed(session_gen, &run_id, &err);
            }
            return Err(err);
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != session_gen {
            return Err(AgentClientError::Cancelled);
        }
        st.active_run_id = None;
        st.progress_stage = None;
        st.progress_detail = None;
        st.last_timings = Some(timings);
        let assessment = assess_completion(&turn_evidence, &[], &st.uncertain_calls);
        st.evidence_ledger = turn_evidence;
        st.completion_assessment = Some(assessment);
        st.pending_request = pending_request;
        if pending_request.is_some() {
            // The request belongs to the host journal. There is no file patch to apply.
            final_answer = Some("Review requested.".into());
        }
        if run_closed_for_review && st.staged_proposal.is_some() {
            st.phase = SessionPhase::Review;
            let path = st
                .staged_proposal
                .as_ref()
                .map(|p| p.relative_path.clone())
                .unwrap_or_default();
            st.messages.push(AgentMessage {
                id: Uuid::new_v4(),
                role: "assistant".into(),
                text: format!("Review the change to {path} before editing another file."),
                sources_read: turn_sources_read,
                created_at: Utc::now(),
            });
        } else {
            st.phase = SessionPhase::Ready;
            if let Some(text) = final_answer {
                st.messages.push(AgentMessage {
                    id: Uuid::new_v4(),
                    role: "assistant".into(),
                    text,
                    sources_read: turn_sources_read,
                    created_at: Utc::now(),
                });
            }
        }
        st.bump();
        Ok(st.snapshot())
    }

    // Stop or Clear can take the worker while a host checkpoint is saving.
    // A late callback must never resume or terminate a successor's worker.
    async fn turn_worker_slot(
        &self,
        session_gen: u64,
        run_id: &str,
    ) -> Result<OwnedMutexGuard<WorkerSlot>, AgentClientError> {
        let slot = self.worker_slot().await.inspect_err(|err| {
            self.finish_failed(session_gen, run_id, err);
        })?;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != session_gen || st.active_run_id.as_deref() != Some(run_id) {
            return Err(AgentClientError::Cancelled);
        }
        if st.phase == SessionPhase::StopUnconfirmed {
            return Err(AgentClientError::StopUnconfirmed);
        }
        Ok(slot)
    }

    fn current_gen(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    fn ensure_grant_alive(&self, expected_gen: u64) -> Result<(), AgentClientError> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != expected_gen {
            return Err(AgentClientError::GrantRevoked);
        }
        if !self.has_folder() {
            return Ok(());
        }
        let Some(grant) = st.grant.as_ref() else {
            return Err(AgentClientError::GrantRevoked);
        };
        grant.ensure_valid(expected_gen)
    }

    fn snapshot_grant(&self, expected_gen: u64) -> Result<ProjectGrant, AgentClientError> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != expected_gen {
            return Err(AgentClientError::GrantRevoked);
        }
        let Some(grant) = st.grant.clone() else {
            return Err(AgentClientError::GrantRevoked);
        };
        grant.ensure_valid(expected_gen)?;
        Ok(grant)
    }

    fn update_progress(&self, expected_gen: u64, stage: ProgressStage, detail: Option<String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation == expected_gen && st.phase == SessionPhase::Running {
            st.progress_stage = Some(stage);
            st.progress_detail = detail;
            st.bump();
        }
    }

    fn record_read_file(&self, expected_gen: u64, rec: ReadFileRecord) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation == expected_gen {
            if !st.sources_read.contains(&rec.relative_path) {
                st.sources_read.push(rec.relative_path.clone());
            }
            let file_name = Path::new(&rec.relative_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&rec.relative_path)
                .to_owned();
            let mut end = rec.content.len().min(MAX_SOURCE_EXCERPT_BYTES);
            while !rec.content.is_char_boundary(end) {
                end -= 1;
            }
            let excerpt = SourceExcerpt {
                relative_path: rec.relative_path.clone(),
                file_name,
                line_count: rec.content.lines().count(),
                content: rec.content[..end].to_owned(),
            };
            if let Some(existing) = st
                .source_excerpts
                .iter_mut()
                .find(|e| e.relative_path == rec.relative_path)
            {
                *existing = excerpt;
            } else {
                st.source_excerpts.push(excerpt);
            }
            st.file_refs.insert(rec.file_ref.clone(), rec);
            st.bump();
        }
    }

    fn stage_proposal_from_tool(
        &self,
        expected_gen: u64,
        session_id: &str,
        file_ref: &str,
        base_sha: &str,
        diff: &str,
        live_policy: &PolicySnapshot,
    ) -> Result<StagedProposal, AgentClientError> {
        let (grant, read_rec) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.generation != expected_gen {
                return Err(AgentClientError::GrantRevoked);
            }
            let grant = st
                .grant
                .clone()
                .ok_or(AgentClientError::NoProjectSelected)?;
            grant.ensure_valid(expected_gen)?;
            let rec = st.file_refs.get(file_ref).cloned().ok_or_else(|| {
                AgentClientError::InvalidPatch(
                    "Unknown file_ref. Call read_file before propose_patch.".into(),
                )
            })?;
            (grant, rec)
        };
        let prop = stage_patch_proposal(
            session_id,
            &grant,
            &read_rec,
            base_sha,
            diff,
            live_policy,
            &self.config.device_id,
        )?;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != expected_gen {
            return Err(AgentClientError::GrantRevoked);
        }
        if st.phase != SessionPhase::Running || self.cancel_requested.load(Ordering::Acquire) {
            return Err(AgentClientError::Cancelled);
        }
        st.staged_proposal = Some(prop.clone());
        st.bump();
        Ok(prop)
    }

    fn finish_failed(&self, expected_gen: u64, run_id: &str, err: &AgentClientError) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != expected_gen || st.active_run_id.as_deref() != Some(run_id) {
            return;
        }
        if !matches!(err, AgentClientError::StopUnconfirmed) {
            st.active_run_id = None;
        }
        st.progress_stage = None;
        st.progress_detail = None;
        st.staged_proposal = None;
        if matches!(err, AgentClientError::Cancelled) {
            st.last_error = None;
            st.last_error_code = None;
            st.phase = if st.grant.is_some() {
                SessionPhase::Ready
            } else {
                SessionPhase::Empty
            };
        } else {
            st.phase = if matches!(err, AgentClientError::StopUnconfirmed) {
                SessionPhase::StopUnconfirmed
            } else {
                SessionPhase::Failed
            };
            st.last_error = Some(err.to_string());
            st.last_error_code = Some(err.code().to_owned());
        }
        st.bump();
    }
}

fn is_task_tool(name: &str) -> bool {
    matches!(
        name,
        "find_integrations" | "use_integration" | "delegate_subtask"
    )
}

fn validate_observed_batch(
    calls: &[ObservedToolCall],
    allow_peer_tools: bool,
) -> Result<(), AgentClientError> {
    if calls.is_empty() {
        return Ok(());
    }
    let mut seen_ids = HashSet::new();
    let mut has_read = false;
    let mut has_patch = false;
    let mut has_peer_propose = false;
    for call in calls {
        if !seen_ids.insert(call.call_id.as_str()) {
            return Err(AgentClientError::InvalidToolCall(format!(
                "Model emitted duplicate tool call_id '{}'.",
                call.call_id
            )));
        }
        match call.name.as_str() {
            "read_file" => has_read = true,
            "propose_patch" => has_patch = true,
            "list_peers" | "peek_peer" if allow_peer_tools => has_read = true,
            "propose_peer_message" if allow_peer_tools => has_peer_propose = true,
            other => {
                return Err(AgentClientError::InvalidToolCall(format!(
                    "Model called unsupported tool '{other}'. Check Local Models."
                )));
            }
        }
    }
    if has_read && (has_patch || has_peer_propose) {
        return Err(AgentClientError::InvalidToolCall(
            "Rejected mixed read and proposal tool batch.".into(),
        ));
    }
    if has_patch && has_peer_propose {
        return Err(AgentClientError::InvalidToolCall(
            "Rejected mixed propose_patch and propose_peer_message batch.".into(),
        ));
    }
    if (has_patch || has_peer_propose) && calls.len() > 1 {
        return Err(AgentClientError::InvalidToolCall(
            "Ask for one file change at a time. No files were changed.".into(),
        ));
    }
    Ok(())
}

fn correlate_tool_call<'a>(
    observed: &'a [ObservedToolCall],
    used: &mut HashSet<String>,
    worker_call_id: &str,
    tool_name: &str,
    arguments: &Value,
) -> Result<&'a ObservedToolCall, AgentClientError> {
    let mut matches = observed
        .iter()
        .filter(|c| c.matches_worker_call_id(worker_call_id) && c.name == tool_name);
    let (Some(found), None) = (matches.next(), matches.next()) else {
        return Err(AgentClientError::InvalidToolCall(
            "The worker request did not identify exactly one observed model call.".into(),
        ));
    };
    if !used.insert(found.call_id.clone()) {
        return Err(AgentClientError::InvalidToolCall(format!(
            "Duplicate tool execution attempt for call_id '{}'.",
            found.call_id
        )));
    }
    if found.arguments != *arguments {
        return Err(AgentClientError::InvalidToolCall(format!(
            "Worker tool arguments for '{}' did not match observed model arguments.",
            found.call_id
        )));
    }
    Ok(found)
}

/// Parameters for one isolated passage-selection run in `cloak-agent --profile select_passages`.
pub struct PassageSelectionRequest<'a> {
    pub worker_binary: &'a Path,
    pub question: &'a str,
    pub pinned_model: &'a str,
    pub passage_count: usize,
    pub transport: Arc<dyn HostModelTransport>,
    pub deadline: Duration,
}

/// Runs one isolated passage-selection request in a fresh confined `cloak-agent --profile select_passages`
/// process with zero project tools and strict revocation + ID range validation.
pub async fn select_passages_with_worker<F>(
    worker_binary: &Path,
    question: &str,
    pinned_model: &str,
    passages: &[NumberedPassage],
    transport: Arc<dyn HostModelTransport>,
    deadline: Duration,
    is_valid: F,
) -> Result<Vec<usize>, AgentClientError>
where
    F: Fn() -> Result<(), AgentClientError>,
{
    let owned = passages.to_vec();
    let req = PassageSelectionRequest {
        worker_binary,
        question,
        pinned_model,
        passage_count: owned.len(),
        transport,
        deadline,
    };
    select_passages_lazy_with_worker(req, is_valid, move || Ok(owned.clone())).await
}

/// Runs one isolated passage-selection request, fetching authorized passage text lazily only
/// after the model emits a verified structured `read_passages` tool call.
pub async fn select_passages_lazy_with_worker<F, P>(
    req: PassageSelectionRequest<'_>,
    is_valid: F,
    fetch_passages: P,
) -> Result<Vec<usize>, AgentClientError>
where
    F: Fn() -> Result<(), AgentClientError>,
    P: Fn() -> Result<Vec<NumberedPassage>, AgentClientError>,
{
    let PassageSelectionRequest {
        worker_binary,
        question,
        pinned_model,
        passage_count,
        transport,
        deadline,
    } = req;
    if passage_count == 0 || passage_count > 24 || question.trim().is_empty() {
        return Err(AgentClientError::Protocol(
            "Passage selection requires 1..=24 passages and a non-empty question.".into(),
        ));
    }
    is_valid()?;
    let session_id = format!("psess_{}", Uuid::new_v4().simple());
    let run_id = format!("prun_{}", Uuid::new_v4().simple());
    let process = spawn_confined_worker(worker_binary, WorkerProfile::SelectPassages)?;
    let mut worker = LiveWorker {
        session_id: session_id.clone(),
        process,
        host_seq: 0,
        validator: FrameValidator::new(session_id.clone()),
    };

    let result = tokio::time::timeout(deadline, async {
        let hello_id = format!("phello_{}", Uuid::new_v4().simple());
        worker
            .send(
                None,
                HostMessage::Hello {
                    request_id: hello_id.clone(),
                    profile: WorkerProfile::SelectPassages,
                    model_label: pinned_model.to_owned(),
                    max_tool_calls: 2,
                    instructions_override: None,
                    peer_handoffs_enabled: false,
                },
            )
            .await?;
        let ready = worker.recv().await?;
        match ready.map(|e| e.body) {
            Some(WorkerMessage::Ready {
                request_id,
                profile: WorkerProfile::SelectPassages,
                capabilities,
            }) if request_id == hello_id && capabilities.tools == vec!["read_passages"] => {}
            other => {
                return Err(AgentClientError::Protocol(format!(
                    "Unexpected passage worker handshake: {other:?}"
                )));
            }
        }

        worker.validator.set_active_run(Some(run_id.clone()));
        worker
            .send(
                Some(run_id.clone()),
                HostMessage::Turn {
                    request_id: format!("pturn_{}", Uuid::new_v4().simple()),
                    prompt: question.to_owned(),
                    context_notes: Vec::new(),
                    passages: None,
                    passage_count: Some(passage_count),
                },
            )
            .await?;

        let mut observed: Vec<ObservedToolCall> = Vec::new();
        let mut used_ids = HashSet::new();
        let mut supplied_passages = false;
        while let Some(env) = worker.recv().await? {
            is_valid()?;
            match env.body {
                WorkerMessage::ModelRequest {
                    request_id,
                    endpoint_path,
                    body,
                } => {
                    if endpoint_path != "/v1/responses" {
                        return Err(AgentClientError::Protocol(
                            "Invalid endpoint requested by passage worker.".into(),
                        ));
                    }
                    let reply = transport
                        .responses(HostResponsesRequest {
                            session_id: session_id.clone(),
                            run_id: run_id.clone(),
                            pinned_model: pinned_model.to_owned(),
                            body,
                            deadline,
                        })
                        .await?;
                    is_valid()?;
                    observed = reply.observed_calls;
                    worker
                        .send_model_result(
                            &run_id,
                            request_id,
                            reply.status,
                            reply.content_type,
                            reply.body,
                            (!(200..300).contains(&reply.status))
                                .then(|| ProtocolError::new("model_error", "Model failed.")),
                        )
                        .await?;
                }
                WorkerMessage::ToolRequest {
                    request_id,
                    call_id,
                    tool_name,
                    arguments,
                } => {
                    if tool_name != "read_passages" || supplied_passages {
                        return Err(AgentClientError::InvalidToolCall(format!(
                            "Disallowed passage worker tool request '{tool_name}'."
                        )));
                    }
                    correlate_tool_call(
                        &observed,
                        &mut used_ids,
                        &call_id,
                        &tool_name,
                        &arguments,
                    )?;
                    is_valid()?;
                    let fetched = fetch_passages()?;
                    if fetched.len() != passage_count {
                        return Err(AgentClientError::GrantRevoked);
                    }
                    is_valid()?;
                    let payload = serde_json::to_string(&fetched)
                        .map_err(|e| AgentClientError::Protocol(e.to_string()))?;
                    supplied_passages = true;
                    worker
                        .send_tool_result(
                            &run_id,
                            (request_id, call_id, tool_name),
                            true,
                            payload,
                            false,
                        )
                        .await?;
                }
                WorkerMessage::TurnEnded {
                    status: TurnEndStatus::Completed,
                    idle: true,
                    selected_passages: Some(ids),
                    ..
                } => {
                    if !supplied_passages {
                        return Err(AgentClientError::InvalidToolCall(
                            "Passage selection completed without reading authorized passages."
                                .into(),
                        ));
                    }
                    let mut uniq = HashSet::new();
                    for &id in &ids {
                        if id == 0 || id > passage_count || !uniq.insert(id) {
                            return Err(AgentClientError::InvalidToolCall(
                                "Model returned invalid passage IDs.".into(),
                            ));
                        }
                    }
                    return Ok(ids);
                }
                WorkerMessage::TurnEnded { error, .. } => {
                    return Err(AgentClientError::WorkerFailed(
                        error.map_or_else(|| "Passage selection failed.".into(), |e| e.message),
                    ));
                }
                WorkerMessage::Failed { error, .. } => {
                    return Err(AgentClientError::WorkerFailed(error.message));
                }
                _ => {}
            }
        }
        Err(AgentClientError::WorkerFailed(
            "Passage worker exited before returning verified selections.".into(),
        ))
    })
    .await
    .map_err(|_| AgentClientError::Cancelled);

    worker.process.force_kill().await?;
    result?
}

fn inject_redirect_into_responses_body(body: &mut Value, note: &str) {
    // A connected client can steer within its task. It cannot issue system or owner instructions.
    // The worker rebuilds input from its own history each round, so keep the latest direction for
    // this turn only and supply it at user priority on each remaining parent prediction.
    let update = json!({"role":"user", "content":format!("Task update: {note}")});
    match body.get_mut("input") {
        Some(Value::Array(messages)) => messages.push(update),
        Some(Value::String(prompt)) => {
            let original = std::mem::take(prompt);
            body["input"] = json!([{"role":"user", "content":original}, update]);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_correlates_tool_batches_strictly() {
        let reads = vec![
            ObservedToolCall {
                call_id: "c1".into(),
                item_id: Some("fc_1".into()),
                name: "read_file".into(),
                arguments: json!({"path": "README.md"}),
            },
            ObservedToolCall {
                call_id: "c2".into(),
                item_id: Some("fc_2".into()),
                name: "read_file".into(),
                arguments: json!({"path": "package.json"}),
            },
        ];
        assert!(validate_observed_batch(&reads, false).is_ok());

        let mut used = HashSet::new();
        assert!(
            correlate_tool_call(
                &reads,
                &mut used,
                "c1|fc_1",
                "read_file",
                &json!({"path": "README.md"})
            )
            .is_ok()
        );
        // Replaying the same call_id fails.
        assert!(
            correlate_tool_call(
                &reads,
                &mut used,
                "c1|fc_1",
                "read_file",
                &json!({"path": "README.md"})
            )
            .is_err()
        );
        // Tampered arguments fail.
        assert!(
            correlate_tool_call(
                &reads,
                &mut used,
                "c2|fc_2",
                "read_file",
                &json!({"path": ".env"})
            )
            .is_err()
        );

        // Mixed batch rejected.
        let mixed = vec![
            reads[0].clone(),
            ObservedToolCall {
                call_id: "c3".into(),
                item_id: None,
                name: "propose_patch".into(),
                arguments: json!({}),
            },
        ];
        assert!(matches!(
            validate_observed_batch(&mixed, false),
            Err(AgentClientError::InvalidToolCall(_))
        ));

        // Duplicate call_ids in batch rejected.
        let dup = vec![reads[0].clone(), reads[0].clone()];
        assert!(matches!(
            validate_observed_batch(&dup, false),
            Err(AgentClientError::InvalidToolCall(_))
        ));
    }
}
