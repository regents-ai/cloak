//! Shared framed UTF-8 JSON protocol types between the Cloak host and `cloak-agent` worker.
//!
//! Serialization, framing, and envelope validation only — zero SDK, database, or product logic.

use std::collections::HashSet;
use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Current wire protocol version negotiated during `hello` / `ready`.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum UTF-8 JSON payload size per length-prefixed frame (8 MiB).
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Opaque model identifier passed inside the worker to Pi so provider inference
/// always resolves to OpenAI Responses (`/v1/responses`) regardless of the
/// user's real local model name (e.g. Gemma, Inkling, Qwen).
pub const WORKER_INTERNAL_MODEL_ID: &str = "cloak-local-model";

/// Default tunable bounds from PRD v1.
pub const DEFAULT_MAX_TOOL_CALLS_PER_TURN: u32 = 8;
pub const DEFAULT_MAX_FILE_BYTES: usize = 256 * 1024;
pub const DEFAULT_MAX_CUMULATIVE_READ_BYTES: usize = 1024 * 1024;
pub const DEFAULT_MODEL_DEADLINE_SECS: u64 = 120;

/// Isolated worker profile fixed at process launch via `--profile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerProfile {
    ProjectAgent,
    SelectPassages,
    Workspace,
    Assistant,
    Consult,
}

#[derive(Clone, Copy)]
pub enum WorkerTool {
    ReadFile,
    ProposePatch,
    ListPeers,
    PeekPeer,
    ProposePeerMessage,
    FindIntegrations,
    UseIntegration,
    DelegateSubtask,
    ReadPassages,
}

impl WorkerTool {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadFile => "read_file",
            Self::ProposePatch => "propose_patch",
            Self::ListPeers => "list_peers",
            Self::PeekPeer => "peek_peer",
            Self::ProposePeerMessage => "propose_peer_message",
            Self::FindIntegrations => "find_integrations",
            Self::UseIntegration => "use_integration",
            Self::DelegateSubtask => "delegate_subtask",
            Self::ReadPassages => "read_passages",
        }
    }
}

pub fn profile_tools(profile: WorkerProfile, peer_handoffs_enabled: bool) -> Vec<WorkerTool> {
    match profile {
        WorkerProfile::ProjectAgent | WorkerProfile::Workspace => {
            let mut tools = vec![WorkerTool::ReadFile, WorkerTool::ProposePatch];
            if peer_handoffs_enabled {
                tools.extend([
                    WorkerTool::ListPeers,
                    WorkerTool::PeekPeer,
                    WorkerTool::ProposePeerMessage,
                ]);
            }
            if profile == WorkerProfile::Workspace {
                tools.extend([
                    WorkerTool::FindIntegrations,
                    WorkerTool::UseIntegration,
                    WorkerTool::DelegateSubtask,
                ]);
            }
            tools
        }
        WorkerProfile::Assistant => vec![
            WorkerTool::FindIntegrations,
            WorkerTool::UseIntegration,
            WorkerTool::DelegateSubtask,
        ],
        WorkerProfile::Consult => Vec::new(),
        WorkerProfile::SelectPassages => vec![WorkerTool::ReadPassages],
    }
}

impl WorkerProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProjectAgent => "project_agent",
            Self::SelectPassages => "select_passages",
            Self::Workspace => "workspace",
            Self::Assistant => "assistant",
            Self::Consult => "consult",
        }
    }

    pub fn parse_cli(raw: &str) -> Option<Self> {
        match raw.trim() {
            "project_agent" => Some(Self::ProjectAgent),
            "select_passages" => Some(Self::SelectPassages),
            "workspace" => Some(Self::Workspace),
            "assistant" => Some(Self::Assistant),
            "consult" => Some(Self::Consult),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberedPassage {
    pub index: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerCapabilities {
    pub profile: WorkerProfile,
    pub tools: Vec<String>,
    pub memory_only: bool,
    pub max_frame_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressStage {
    StartingModel,
    WaitingForModel,
    ReadingFile,
    ProposingPatch,
    BridgingPeer,
    SelectingPassages,
    Answering,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndStatus {
    Completed,
    StagedProposal,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageSummary {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub model_calls: u32,
    pub tool_calls: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
}

impl ProtocolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }
}

/// Outer frame sent from host to worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostEnvelope {
    pub version: u32,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub seq: u64,
    #[serde(flatten)]
    pub body: HostMessage,
}

/// Allowed host-to-worker message variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostMessage {
    Hello {
        request_id: String,
        profile: WorkerProfile,
        model_label: String,
        #[serde(default = "default_max_tool_calls")]
        max_tool_calls: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions_override: Option<String>,
        #[serde(default)]
        peer_handoffs_enabled: bool,
    },
    Turn {
        request_id: String,
        prompt: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        context_notes: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passages: Option<Vec<NumberedPassage>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passage_count: Option<usize>,
    },
    ModelResult {
        request_id: String,
        status: u16,
        content_type: String,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ProtocolError>,
    },
    ToolResult {
        request_id: String,
        call_id: String,
        tool_name: String,
        ok: bool,
        output: String,
        #[serde(default)]
        staged_proposal: bool,
    },
    Cancel {
        request_id: String,
        reason: String,
    },
    Close {
        request_id: String,
    },
}

fn default_max_tool_calls() -> u32 {
    DEFAULT_MAX_TOOL_CALLS_PER_TURN
}

impl HostMessage {
    pub fn request_id(&self) -> &str {
        match self {
            Self::Hello { request_id, .. }
            | Self::Turn { request_id, .. }
            | Self::ModelResult { request_id, .. }
            | Self::ToolResult { request_id, .. }
            | Self::Cancel { request_id, .. }
            | Self::Close { request_id } => request_id,
        }
    }

    pub const fn requires_run_id(&self) -> bool {
        matches!(
            self,
            Self::Turn { .. }
                | Self::ModelResult { .. }
                | Self::ToolResult { .. }
                | Self::Cancel { .. }
        )
    }

    pub const fn is_request(&self) -> bool {
        matches!(
            self,
            Self::Hello { .. } | Self::Turn { .. } | Self::Cancel { .. } | Self::Close { .. }
        )
    }
}

/// Outer frame sent from worker to host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerEnvelope {
    pub version: u32,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub seq: u64,
    #[serde(flatten)]
    pub body: WorkerMessage,
}

/// Allowed worker-to-host message variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerMessage {
    Ready {
        request_id: String,
        profile: WorkerProfile,
        capabilities: WorkerCapabilities,
    },
    ModelRequest {
        request_id: String,
        endpoint_path: String,
        body: Value,
    },
    ToolRequest {
        request_id: String,
        call_id: String,
        tool_name: String,
        arguments: Value,
    },
    Progress {
        stage: ProgressStage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed_ms: Option<u64>,
    },
    Answer {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected_passages: Option<Vec<usize>>,
    },
    TurnEnded {
        status: TurnEndStatus,
        idle: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected_passages: Option<Vec<usize>>,
        #[serde(default)]
        staged_proposal: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<UsageSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ProtocolError>,
    },
    CancelAck {
        request_id: String,
        idle: bool,
    },
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        error: ProtocolError,
        #[serde(default)]
        fatal: bool,
    },
}

impl WorkerMessage {
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Ready { request_id, .. }
            | Self::ModelRequest { request_id, .. }
            | Self::ToolRequest { request_id, .. }
            | Self::CancelAck { request_id, .. } => Some(request_id.as_str()),
            Self::Failed { request_id, .. } => request_id.as_deref(),
            Self::Progress { .. } | Self::Answer { .. } | Self::TurnEnded { .. } => None,
        }
    }

    pub const fn requires_run_id(&self) -> bool {
        matches!(
            self,
            Self::ModelRequest { .. }
                | Self::ToolRequest { .. }
                | Self::Progress { .. }
                | Self::Answer { .. }
                | Self::TurnEnded { .. }
                | Self::CancelAck { .. }
        )
    }

    pub const fn is_request(&self) -> bool {
        matches!(self, Self::ModelRequest { .. } | Self::ToolRequest { .. })
    }
}

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("frame payload is empty")]
    EmptyFrame,
    #[error("frame size {size} exceeds maximum {max} bytes")]
    OversizedFrame { size: usize, max: usize },
    #[error("unsupported protocol version {0} (expected {PROTOCOL_VERSION})")]
    UnsupportedVersion(u32),
    #[error("invalid UTF-8 JSON frame: {0}")]
    Json(#[from] serde_json::Error),
    #[error("non-monotonic sequence number {got} (last was {last})")]
    NonMonotonicSeq { got: u64, last: u64 },
    #[error("duplicate request_id '{0}'")]
    DuplicateRequestId(String),
    #[error("empty request_id")]
    EmptyRequestId,
    #[error("session_id mismatch (got '{got}', expected '{expected}')")]
    SessionMismatch { got: String, expected: String },
    #[error("missing required run_id")]
    MissingRunId,
    #[error("unexpected or mismatched run_id (got '{got}', expected '{expected}')")]
    RunMismatch { got: String, expected: String },
    #[error("unexpected EOF while reading frame")]
    Eof,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Encodes a message into a 4-byte big-endian length-prefixed UTF-8 JSON frame.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, FrameError> {
    let payload = serde_json::to_vec(value)?;
    if payload.is_empty() {
        return Err(FrameError::EmptyFrame);
    }
    if payload.len() > MAX_FRAME_BYTES {
        return Err(FrameError::OversizedFrame {
            size: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::OversizedFrame {
        size: payload.len(),
        max: MAX_FRAME_BYTES,
    })?;
    let mut framed = Vec::with_capacity(4 + payload.len());
    framed.extend_from_slice(&len.to_be_bytes());
    framed.extend_from_slice(&payload);
    Ok(framed)
}

/// Decodes a UTF-8 JSON payload (after stripping its 4-byte length prefix).
pub fn decode_payload<T: DeserializeOwned>(payload: &[u8]) -> Result<T, FrameError> {
    if payload.is_empty() {
        return Err(FrameError::EmptyFrame);
    }
    if payload.len() > MAX_FRAME_BYTES {
        return Err(FrameError::OversizedFrame {
            size: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    Ok(serde_json::from_slice(payload)?)
}

/// Reads one length-prefixed frame synchronously. Returns `Ok(None)` on clean EOF.
pub fn read_frame_sync<R: Read, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<Option<T>, FrameError> {
    let mut header = [0u8; 4];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(FrameError::Io(err)),
    }
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::OversizedFrame {
            size: len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            FrameError::Eof
        } else {
            FrameError::Io(err)
        }
    })?;
    Ok(Some(decode_payload(&payload)?))
}

/// Writes one length-prefixed frame synchronously and flushes.
pub fn write_frame_sync<W: Write, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), FrameError> {
    let bytes = encode_frame(value)?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

/// Validates incoming per-direction sequence numbers, protocol version, session ID,
/// run ID correlation, and duplicate request IDs before dispatch.
#[derive(Debug, Default)]
pub struct FrameValidator {
    expected_session: Option<String>,
    active_run: Option<String>,
    last_seq: u64,
    seen_request_ids: HashSet<String>,
}

impl FrameValidator {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            expected_session: Some(session_id.into()),
            active_run: None,
            last_seq: 0,
            seen_request_ids: HashSet::new(),
        }
    }

    pub fn set_session(&mut self, session_id: impl Into<String>) {
        self.expected_session = Some(session_id.into());
    }

    pub fn set_active_run(&mut self, run_id: Option<String>) {
        self.active_run = run_id;
    }

    pub fn validate_host(&mut self, env: &HostEnvelope) -> Result<(), FrameError> {
        self.check_common(
            env.version,
            &env.session_id,
            env.run_id.as_deref(),
            env.seq,
            env.body.requires_run_id(),
            matches!(env.body, HostMessage::Turn { .. }),
        )?;
        let req_id = env.body.request_id();
        if req_id.trim().is_empty() {
            return Err(FrameError::EmptyRequestId);
        }
        if env.body.is_request() && !self.seen_request_ids.insert(req_id.to_owned()) {
            return Err(FrameError::DuplicateRequestId(req_id.to_owned()));
        }
        Ok(())
    }

    pub fn validate_worker(&mut self, env: &WorkerEnvelope) -> Result<(), FrameError> {
        self.check_common(
            env.version,
            &env.session_id,
            env.run_id.as_deref(),
            env.seq,
            env.body.requires_run_id(),
            false,
        )?;
        if let Some(req_id) = env.body.request_id() {
            if req_id.trim().is_empty() {
                return Err(FrameError::EmptyRequestId);
            }
            if env.body.is_request() && !self.seen_request_ids.insert(req_id.to_owned()) {
                return Err(FrameError::DuplicateRequestId(req_id.to_owned()));
            }
        }
        Ok(())
    }

    fn check_common(
        &mut self,
        version: u32,
        session_id: &str,
        run_id: Option<&str>,
        seq: u64,
        requires_run: bool,
        starts_new_run: bool,
    ) -> Result<(), FrameError> {
        if version != PROTOCOL_VERSION {
            return Err(FrameError::UnsupportedVersion(version));
        }
        if seq <= self.last_seq {
            return Err(FrameError::NonMonotonicSeq {
                got: seq,
                last: self.last_seq,
            });
        }
        if let Some(expected) = &self.expected_session {
            if session_id != expected {
                return Err(FrameError::SessionMismatch {
                    got: session_id.to_owned(),
                    expected: expected.clone(),
                });
            }
        } else if session_id.trim().is_empty() {
            return Err(FrameError::SessionMismatch {
                got: session_id.to_owned(),
                expected: "<non-empty>".to_owned(),
            });
        }
        if requires_run {
            let Some(got_run) = run_id.filter(|r| !r.trim().is_empty()) else {
                return Err(FrameError::MissingRunId);
            };
            if !starts_new_run
                && let Some(expected_run) = &self.active_run
                && got_run != expected_run
            {
                return Err(FrameError::RunMismatch {
                    got: got_run.to_owned(),
                    expected: expected_run.clone(),
                });
            }
        }
        self.last_seq = seq;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn golden_host_and_worker_frames_roundtrip() {
        let host_frames = vec![
            HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: None,
                seq: 1,
                body: HostMessage::Hello {
                    request_id: "req_hello".into(),
                    profile: WorkerProfile::ProjectAgent,
                    model_label: "Inkling 2 Mini".into(),
                    max_tool_calls: DEFAULT_MAX_TOOL_CALLS_PER_TURN,
                    instructions_override: None,
                    peer_handoffs_enabled: false,
                },
            },
            HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 2,
                body: HostMessage::Turn {
                    request_id: "req_turn_1".into(),
                    prompt: "Read README.md and package.json.".into(),
                    context_notes: vec![],
                    passages: None,
                    passage_count: None,
                },
            },
            HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 3,
                body: HostMessage::ModelResult {
                    request_id: "mreq_1".into(),
                    status: 200,
                    content_type: "text/event-stream".into(),
                    body: "event: response.completed\ndata: {}\n\n".into(),
                    error: None,
                },
            },
            HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 4,
                body: HostMessage::ToolResult {
                    request_id: "treq_1".into(),
                    call_id: "call_1".into(),
                    tool_name: "read_file".into(),
                    ok: true,
                    output: "{\"file_ref\":\"fref_1\"}".into(),
                    staged_proposal: false,
                },
            },
            HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 5,
                body: HostMessage::Cancel {
                    request_id: "req_cancel_1".into(),
                    reason: "user_stop".into(),
                },
            },
            HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: None,
                seq: 6,
                body: HostMessage::Close {
                    request_id: "req_close_1".into(),
                },
            },
        ];

        let mut buf = Vec::new();
        for frame in &host_frames {
            write_frame_sync(&mut buf, frame).unwrap();
        }
        let mut cursor = Cursor::new(buf);
        let mut validator = FrameValidator::new("sess_1");
        validator.set_active_run(Some("run_1".into()));
        for expected in &host_frames {
            let decoded: HostEnvelope = read_frame_sync(&mut cursor).unwrap().unwrap();
            validator.validate_host(&decoded).unwrap();
            assert_eq!(&decoded, expected);
        }
        assert!(
            read_frame_sync::<_, HostEnvelope>(&mut cursor)
                .unwrap()
                .is_none()
        );

        let worker_frames = vec![
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: None,
                seq: 1,
                body: WorkerMessage::Ready {
                    request_id: "req_hello".into(),
                    profile: WorkerProfile::ProjectAgent,
                    capabilities: WorkerCapabilities {
                        profile: WorkerProfile::ProjectAgent,
                        tools: vec!["read_file".into(), "propose_patch".into()],
                        memory_only: true,
                        max_frame_bytes: MAX_FRAME_BYTES,
                    },
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 2,
                body: WorkerMessage::Progress {
                    stage: ProgressStage::WaitingForModel,
                    detail: None,
                    elapsed_ms: Some(12),
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 3,
                body: WorkerMessage::ModelRequest {
                    request_id: "mreq_1".into(),
                    endpoint_path: "/v1/responses".into(),
                    body: json!({"model": WORKER_INTERNAL_MODEL_ID, "input": []}),
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 4,
                body: WorkerMessage::ToolRequest {
                    request_id: "treq_1".into(),
                    call_id: "call_1".into(),
                    tool_name: "read_file".into(),
                    arguments: json!({"path": "README.md"}),
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 5,
                body: WorkerMessage::Answer {
                    text: "Use `pnpm test`.".into(),
                    reasoning: None,
                    selected_passages: None,
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 6,
                body: WorkerMessage::TurnEnded {
                    status: TurnEndStatus::Completed,
                    idle: true,
                    answer: Some("Use `pnpm test`.".into()),
                    selected_passages: None,
                    staged_proposal: false,
                    usage: Some(UsageSummary {
                        input_tokens: 100,
                        output_tokens: 20,
                        model_calls: 2,
                        tool_calls: 2,
                    }),
                    error: None,
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: Some("run_1".into()),
                seq: 7,
                body: WorkerMessage::CancelAck {
                    request_id: "req_cancel_1".into(),
                    idle: true,
                },
            },
            WorkerEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_1".into(),
                run_id: None,
                seq: 8,
                body: WorkerMessage::Failed {
                    request_id: None,
                    error: ProtocolError::new("worker_error", "stopped"),
                    fatal: false,
                },
            },
        ];

        let mut wbuf = Vec::new();
        for frame in &worker_frames {
            write_frame_sync(&mut wbuf, frame).unwrap();
        }
        let mut wcursor = Cursor::new(wbuf);
        let mut wval = FrameValidator::new("sess_1");
        wval.set_active_run(Some("run_1".into()));
        for expected in &worker_frames {
            let decoded: WorkerEnvelope = read_frame_sync(&mut wcursor).unwrap().unwrap();
            wval.validate_worker(&decoded).unwrap();
            assert_eq!(&decoded, expected);
        }
    }

    #[test]
    fn rejects_bad_version_oversized_duplicate_and_out_of_session() {
        let mut validator = FrameValidator::new("sess_ok");
        validator.set_active_run(Some("run_ok".into()));

        let bad_ver = HostEnvelope {
            version: 99,
            session_id: "sess_ok".into(),
            run_id: None,
            seq: 1,
            body: HostMessage::Close {
                request_id: "r1".into(),
            },
        };
        assert!(matches!(
            validator.validate_host(&bad_ver),
            Err(FrameError::UnsupportedVersion(99))
        ));

        let bad_sess = HostEnvelope {
            version: PROTOCOL_VERSION,
            session_id: "sess_other".into(),
            run_id: None,
            seq: 1,
            body: HostMessage::Close {
                request_id: "r2".into(),
            },
        };
        assert!(matches!(
            validator.validate_host(&bad_sess),
            Err(FrameError::SessionMismatch { .. })
        ));

        let ok_turn = HostEnvelope {
            version: PROTOCOL_VERSION,
            session_id: "sess_ok".into(),
            run_id: Some("run_ok".into()),
            seq: 1,
            body: HostMessage::Turn {
                request_id: "r_dup".into(),
                prompt: "hi".into(),
                context_notes: vec![],
                passages: None,
                passage_count: None,
            },
        };
        validator.validate_host(&ok_turn).unwrap();

        let non_mono = HostEnvelope {
            seq: 1,
            body: HostMessage::Close {
                request_id: "r3".into(),
            },
            ..ok_turn.clone()
        };
        assert!(matches!(
            validator.validate_host(&non_mono),
            Err(FrameError::NonMonotonicSeq { .. })
        ));

        let dup_req = HostEnvelope {
            seq: 2,
            ..ok_turn.clone()
        };
        assert!(matches!(
            validator.validate_host(&dup_req),
            Err(FrameError::DuplicateRequestId(_))
        ));

        let mut oversize = (MAX_FRAME_BYTES as u32 + 1).to_be_bytes().to_vec();
        oversize.extend_from_slice(b"{}");
        let mut cur = Cursor::new(oversize);
        assert!(matches!(
            read_frame_sync::<_, HostEnvelope>(&mut cur),
            Err(FrameError::OversizedFrame { .. })
        ));
    }

    #[test]
    fn rejects_unknown_fields_and_roundtrips_select_passages() {
        let bad_host = br#"{"version":1,"session_id":"s1","seq":1,"kind":"close","request_id":"r1","evil":true}"#;
        assert!(matches!(
            decode_payload::<HostEnvelope>(bad_host),
            Err(FrameError::Json(_))
        ));
        let bad_worker = br#"{"version":1,"session_id":"s1","run_id":"r1","seq":1,"kind":"cancel_ack","request_id":"c1","idle":true,"extra":1}"#;
        assert!(matches!(
            decode_payload::<WorkerEnvelope>(bad_worker),
            Err(FrameError::Json(_))
        ));

        let env = HostEnvelope {
            version: PROTOCOL_VERSION,
            session_id: "psess_1".into(),
            run_id: Some("prun_1".into()),
            seq: 2,
            body: HostMessage::Turn {
                request_id: "pt_1".into(),
                prompt: "Which passage answers notice?".into(),
                context_notes: vec![],
                passages: None,
                passage_count: Some(1),
            },
        };
        let bytes = encode_frame(&env).unwrap();
        let mut cur = Cursor::new(bytes);
        let decoded: HostEnvelope = read_frame_sync(&mut cur).unwrap().unwrap();
        assert_eq!(decoded, env);
    }
}
