//! Framed stdin/stdout bridge and custom Pi `Sender` implementation.
//!
//! Routes every model turn exclusively through the parent pipe (`ModelRequest` /
//! `ModelResult`) and rejects all direct HTTP or non-Responses endpoints.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use agent_protocol::{
    FrameError, HostEnvelope, MAX_FRAME_BYTES, PROTOCOL_VERSION, ProgressStage, ProtocolError,
    WorkerEnvelope, WorkerMessage, decode_payload, encode_frame,
};
use nanocode_http::header::{HeaderMap, HeaderName, HeaderValue};
use nanocode_http::layer::{Body, BoxFuture, Error as HttpError, Request, Response, Sender};
use nanocode_http::{Method, StatusCode};
use nanocode_sync::Stream;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

/// Reads one 4-byte big-endian length-prefixed JSON frame asynchronously.
pub async fn read_host_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<HostEnvelope>, FrameError> {
    let mut len_buf = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        let n = reader.read(&mut len_buf[read..]).await?;
        if n == 0 {
            return if read == 0 {
                Ok(None)
            } else {
                Err(FrameError::Eof)
            };
        }
        read += n;
    }
    let len = u32::from_be_bytes(len_buf) as usize;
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
    reader.read_exact(&mut payload).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            FrameError::Eof
        } else {
            FrameError::Io(err)
        }
    })?;
    Ok(Some(decode_payload(&payload)?))
}

/// Writes one 4-byte big-endian length-prefixed JSON frame asynchronously.
pub async fn write_worker_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    envelope: &WorkerEnvelope,
) -> Result<(), FrameError> {
    let bytes = encode_frame(envelope)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Reply delivered from host for an outstanding `ModelRequest`.
#[derive(Debug, Clone)]
pub struct ModelReply {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub error: Option<ProtocolError>,
}

/// Reply delivered from host for an outstanding `ToolRequest`.
#[derive(Debug, Clone)]
pub struct ToolReply {
    pub call_id: String,
    pub tool_name: String,
    pub ok: bool,
    pub output: String,
    pub staged_proposal: bool,
}

/// Shared worker-to-host pipe coordinator with active run tracking and cancellation.
pub struct PipeBridge {
    session_id: String,
    seq: AtomicU64,
    tx: Mutex<Option<mpsc::UnboundedSender<WorkerEnvelope>>>,
    active_run: Mutex<Option<String>>,
    pending_models: Mutex<HashMap<String, oneshot::Sender<ModelReply>>>,
    pending_tools: Mutex<HashMap<String, oneshot::Sender<ToolReply>>>,
    proposal_staged: AtomicBool,
    cancelled: AtomicBool,
    model_calls: AtomicU64,
    tool_calls: AtomicU64,
}

impl PipeBridge {
    pub fn new(session_id: String, tx: mpsc::UnboundedSender<WorkerEnvelope>) -> Self {
        Self {
            session_id,
            seq: AtomicU64::new(0),
            tx: Mutex::new(Some(tx)),
            active_run: Mutex::new(None),
            pending_models: Mutex::new(HashMap::new()),
            pending_tools: Mutex::new(HashMap::new()),
            proposal_staged: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            model_calls: AtomicU64::new(0),
            tool_calls: AtomicU64::new(0),
        }
    }

    /// Drops the output channel sender immediately so the writer task flushes and exits cleanly
    /// even if background SDK handles still retain an `Arc<PipeBridge>`.
    pub fn close_output(&self) {
        self.abort_pending();
        *self.tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn start_run(&self, run_id: String) {
        self.proposal_staged.store(false, Ordering::Release);
        self.cancelled.store(false, Ordering::Release);
        self.model_calls.store(0, Ordering::Release);
        self.tool_calls.store(0, Ordering::Release);
        *self.active_run.lock().unwrap_or_else(|e| e.into_inner()) = Some(run_id);
    }

    pub fn finish_run(&self) {
        self.abort_pending();
        *self.active_run.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn active_run_id(&self) -> Option<String> {
        self.active_run
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn mark_cancelled(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.abort_pending();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn mark_proposal_staged(&self) {
        self.proposal_staged.store(true, Ordering::Release);
        self.abort_pending();
    }

    pub fn is_proposal_staged(&self) -> bool {
        self.proposal_staged.load(Ordering::Acquire)
    }

    pub fn counts(&self) -> (u32, u32) {
        (
            u32::try_from(self.model_calls.load(Ordering::Acquire)).unwrap_or(u32::MAX),
            u32::try_from(self.tool_calls.load(Ordering::Acquire)).unwrap_or(u32::MAX),
        )
    }

    pub fn abort_pending(&self) {
        let mut models = self
            .pending_models
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        models.clear();
        let mut tools = self.pending_tools.lock().unwrap_or_else(|e| e.into_inner());
        tools.clear();
    }

    pub fn emit(&self, run_id: Option<String>, body: WorkerMessage) -> Result<(), String> {
        let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let env = WorkerEnvelope {
            version: PROTOCOL_VERSION,
            session_id: self.session_id.clone(),
            run_id,
            seq,
            body,
        };
        let guard = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = guard.as_ref() else {
            return Err("Host output pipe closed.".to_owned());
        };
        tx.send(env)
            .map_err(|_| "Host output pipe closed.".to_owned())
    }

    pub fn emit_progress(&self, stage: ProgressStage, detail: Option<String>) {
        if let Some(run_id) = self.active_run_id() {
            let _ = self.emit(
                Some(run_id),
                WorkerMessage::Progress {
                    stage,
                    detail,
                    elapsed_ms: None,
                },
            );
        }
    }

    pub fn deliver_model_result(&self, request_id: &str, reply: ModelReply) -> bool {
        let sender = self
            .pending_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(request_id);
        sender.is_some_and(|tx| tx.send(reply).is_ok())
    }

    pub fn deliver_tool_result(&self, request_id: &str, reply: ToolReply) -> bool {
        let sender = self
            .pending_tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(request_id);
        sender.is_some_and(|tx| tx.send(reply).is_ok())
    }

    pub async fn request_model(&self, body: Value) -> Result<ModelReply, String> {
        if self.is_cancelled() {
            return Err("Run cancelled before model request.".into());
        }
        if self.is_proposal_staged() {
            return Err("Run closed after staging a patch proposal.".into());
        }
        let run_id = self
            .active_run_id()
            .ok_or_else(|| "No active run for model request.".to_owned())?;
        let request_id = format!("mreq_{}", Uuid::new_v4().simple());
        let (tx, rx) = oneshot::channel();
        self.pending_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request_id.clone(), tx);
        self.model_calls.fetch_add(1, Ordering::AcqRel);
        self.emit_progress(ProgressStage::WaitingForModel, None);
        if let Err(err) = self.emit(
            Some(run_id),
            WorkerMessage::ModelRequest {
                request_id: request_id.clone(),
                endpoint_path: "/v1/responses".into(),
                body,
            },
        ) {
            self.pending_models
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&request_id);
            return Err(err);
        }
        match rx.await {
            Ok(reply) => Ok(reply),
            Err(_) => Err("Model request interrupted.".into()),
        }
    }

    pub async fn request_tool(
        &self,
        call_id: String,
        tool_name: String,
        arguments: Value,
    ) -> Result<ToolReply, String> {
        if self.is_cancelled() {
            return Err("Run cancelled before tool request.".into());
        }
        if self.is_proposal_staged() {
            return Err("Run closed after staging a patch proposal.".into());
        }
        let run_id = self
            .active_run_id()
            .ok_or_else(|| "No active run for tool request.".to_owned())?;
        let stage = match tool_name.as_str() {
            "read_file" => ProgressStage::ReadingFile,
            "propose_patch" => ProgressStage::ProposingPatch,
            "list_peers" | "peek_peer" | "propose_peer_message" => ProgressStage::BridgingPeer,
            "read_passages" => ProgressStage::SelectingPassages,
            _ => ProgressStage::ReadingFile,
        };
        let detail = arguments
            .get("path")
            .or_else(|| arguments.get("target"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.emit_progress(stage, detail);
        let request_id = format!("treq_{}", Uuid::new_v4().simple());
        let (tx, rx) = oneshot::channel();
        self.pending_tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request_id.clone(), tx);
        self.tool_calls.fetch_add(1, Ordering::AcqRel);
        if let Err(err) = self.emit(
            Some(run_id),
            WorkerMessage::ToolRequest {
                request_id: request_id.clone(),
                call_id,
                tool_name,
                arguments,
            },
        ) {
            self.pending_tools
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&request_id);
            return Err(err);
        }
        match rx.await {
            Ok(reply) => Ok(reply),
            Err(_) => Err("Tool request interrupted.".into()),
        }
    }
}

struct SingleChunkBody {
    bytes: Option<Vec<u8>>,
}

impl Stream for SingleChunkBody {
    type Item = Result<Vec<u8>, HttpError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.bytes.take().map(Ok))
    }
}

fn body_from_bytes(bytes: Vec<u8>) -> Body {
    Box::pin(SingleChunkBody {
        bytes: if bytes.is_empty() { None } else { Some(bytes) },
    })
}

fn non_retryable_error_response(status: u16, message: String) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("content-type"),
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        HeaderName::from_static("x-should-retry"),
        HeaderValue::from_static("false"),
    );
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    Response::new(code, headers, body_from_bytes(message.into_bytes()))
}

/// Custom Pi HTTP `Sender` that forwards ONLY `POST https://cloak.invalid/v1/responses`
/// over the parent pipe and refuses every other host or path.
pub struct PipeModelSender {
    bridge: Arc<PipeBridge>,
}

impl PipeModelSender {
    pub fn new(bridge: Arc<PipeBridge>) -> Self {
        Self { bridge }
    }
}

impl Sender for PipeModelSender {
    fn send(&self, request: Request) -> BoxFuture<'_, Result<Response, HttpError>> {
        let bridge = Arc::clone(&self.bridge);
        Box::pin(async move {
            if request.method != Method::POST || request.url != "https://cloak.invalid/v1/responses"
            {
                return Ok(non_retryable_error_response(
                    400,
                    format!(
                        "Refused unexpected worker model endpoint: {} {}",
                        request.method, request.url
                    ),
                ));
            }
            let raw = request.body.collect().await.map_err(|err| {
                HttpError::new(format!("Failed reading model request body: {err}"))
            })?;
            let json_body: Value = serde_json::from_slice(&raw)
                .map_err(|err| HttpError::new(format!("Invalid JSON model request: {err}")))?;
            let reply = match bridge.request_model(json_body).await {
                Ok(reply) => reply,
                Err(msg) => {
                    return Ok(non_retryable_error_response(499, msg));
                }
            };
            if let Some(err) = reply.error {
                let status = if reply.status >= 400 {
                    reply.status
                } else {
                    502
                };
                let payload = serde_json::json!({
                    "error": { "code": err.code, "message": err.message }
                })
                .to_string();
                return Ok(non_retryable_error_response(status, payload));
            }
            let mut headers = HeaderMap::new();
            let content_type = HeaderValue::from_str(&reply.content_type)
                .unwrap_or_else(|_| HeaderValue::from_static("text/event-stream"));
            headers.insert(HeaderName::from_static("content-type"), content_type);
            if reply.status >= 400 {
                headers.insert(
                    HeaderName::from_static("x-should-retry"),
                    HeaderValue::from_static("false"),
                );
            }
            let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
            Ok(Response::new(
                status,
                headers,
                body_from_bytes(reply.body.into_bytes()),
            ))
        })
    }
}

/// Explicit rejecting `Sender` installed on unused Pi providers so `native_sender()`
/// is never inherited.
pub struct RejectSender {
    reason: &'static str,
}

impl RejectSender {
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl Sender for RejectSender {
    fn send(&self, _request: Request) -> BoxFuture<'_, Result<Response, HttpError>> {
        let reason = self.reason;
        Box::pin(async move { Ok(non_retryable_error_response(403, reason.to_owned())) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nanocode_http::layer::RequestBody;

    #[tokio::test]
    async fn pipe_sender_rejects_external_urls() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let bridge = Arc::new(PipeBridge::new("sess_1".into(), tx));
        let sender = PipeModelSender::new(bridge);
        let req = Request {
            method: Method::POST,
            url: "https://api.openai.com/v1/responses".into(),
            headers: HeaderMap::new(),
            body: RequestBody::from(b"{}".to_vec()),
        };
        let resp = sender.send(req).await.unwrap();
        assert_eq!(resp.status.as_u16(), 400);
        assert_eq!(
            resp.headers
                .get("x-should-retry")
                .and_then(|v| v.to_str().ok()),
            Some("false")
        );
    }

    #[tokio::test]
    async fn reject_sender_blocks_disabled_providers() {
        let sender = RejectSender::new("disabled");
        let req = Request {
            method: Method::POST,
            url: "https://api.anthropic.com/v1/messages".into(),
            headers: HeaderMap::new(),
            body: RequestBody::from(b"{}".to_vec()),
        };
        let resp = sender.send(req).await.unwrap();
        assert_eq!(resp.status.as_u16(), 403);
    }
}
