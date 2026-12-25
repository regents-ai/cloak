//! Host-owned model transport routing worker requests through CloakDoor `/v1/responses`.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use cloak_door::is_loopback_url;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AgentClientError;

/// Structured tool call observed directly by the host in `/v1/responses` output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedToolCall {
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub name: String,
    pub arguments: Value,
}

impl ObservedToolCall {
    /// Matches either the raw `call_id` or Pi's `{call_id}|{item_id}` composite ID.
    pub fn matches_worker_call_id(&self, worker_call_id: &str) -> bool {
        if worker_call_id == self.call_id {
            return true;
        }
        if let Some(item_id) = &self.item_id
            && worker_call_id == format!("{}|{item_id}", self.call_id)
        {
            return true;
        }
        worker_call_id
            .split_once('|')
            .is_some_and(|(cid, _)| cid == self.call_id)
    }
}

/// Request handed by the host client to the injected `HostModelTransport`.
#[derive(Debug, Clone)]
pub struct HostResponsesRequest {
    pub session_id: String,
    pub run_id: String,
    pub pinned_model: String,
    pub body: Value,
    pub deadline: Duration,
}

/// Reply returned by the host transport, including observed structured calls and timings.
#[derive(Debug, Clone)]
pub struct HostResponsesReply {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub observed_calls: Vec<ObservedToolCall>,
    pub first_activity_ms: u64,
    pub total_ms: u64,
    pub buffered_sse: bool,
}

pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HostResponsesReply, AgentClientError>> + Send + 'a>>;

/// Injected host-owned model transport (implemented by CloakDoor HTTP on desktop/CLI,
/// CloakDoor Swift bridge on macOS, or deterministic fixtures in tests).
pub trait HostModelTransport: Send + Sync {
    fn responses(&self, req: HostResponsesRequest) -> TransportFuture<'_>;
}

/// Loopback CloakDoor `/v1/responses` HTTP transport enforcing strict project-agent policy.
pub struct DoorHttpTransport {
    base_url: String,
    bearer_token: String,
    policy_header: String,
    client: reqwest::Client,
}

impl DoorHttpTransport {
    pub fn new(
        base_url: impl Into<String>,
        bearer_token: impl Into<String>,
    ) -> Result<Self, AgentClientError> {
        Self::with_policy(base_url, bearer_token, "project_agent")
    }

    pub fn with_policy(
        base_url: impl Into<String>,
        bearer_token: impl Into<String>,
        policy_header: impl Into<String>,
    ) -> Result<Self, AgentClientError> {
        let base = base_url.into().trim_end_matches('/').to_owned();
        if !is_loopback_url(&base) {
            return Err(AgentClientError::ModelTransport {
                code: "non_loopback_endpoint".into(),
                message: "Cloak Agent only connects to Cloak's local loopback gateway.".into(),
            });
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| AgentClientError::ModelTransport {
                code: "client_init_failed".into(),
                message: e.to_string(),
            })?;
        Ok(Self {
            base_url: base,
            bearer_token: bearer_token.into(),
            policy_header: policy_header.into(),
            client,
        })
    }
}

/// Rewrites the worker's `/v1/responses` payload on the host to enforce the pinned local
/// model and `parallel_tool_calls: false`.
pub fn prepare_host_responses_payload(mut body: Value, pinned_model: &str) -> Value {
    if let Some(obj) = body.as_object_mut() {
        obj.insert("model".into(), Value::String(pinned_model.to_owned()));
        obj.insert("store".into(), Value::Bool(false));
        if obj
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|t| !t.is_empty())
        {
            obj.insert("parallel_tool_calls".into(), Value::Bool(false));
        }
    }
    body
}

impl HostModelTransport for DoorHttpTransport {
    fn responses(&self, req: HostResponsesRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            let started = Instant::now();
            let payload = prepare_host_responses_payload(req.body, &req.pinned_model);
            let url = format!("{}/v1/responses", self.base_url);
            let mut builder = self
                .client
                .post(&url)
                .timeout(req.deadline)
                .header("content-type", "application/json")
                .header("x-cloak-route", "local")
                .header("x-cloak-agent-policy", &self.policy_header)
                .header("x-cloak-session-id", &req.session_id)
                .json(&payload);
            if !self.bearer_token.trim().is_empty() {
                builder = builder.bearer_auth(&self.bearer_token);
            }
            let mut resp = builder.send().await.map_err(|e| {
                let code = if e.is_timeout() {
                    "model_timeout"
                } else {
                    "door_unreachable"
                };
                AgentClientError::ModelTransport {
                    code: code.into(),
                    message: e.to_string(),
                }
            })?;
            let status = resp.status().as_u16();
            let content_type = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/json")
                .to_owned();
            let mut first_activity_ms: Option<u64> = None;
            let mut chunk_count = 0usize;
            let mut bytes = Vec::new();
            while let Some(chunk) =
                resp.chunk()
                    .await
                    .map_err(|e| AgentClientError::ModelTransport {
                        code: "stream_read_error".into(),
                        message: e.to_string(),
                    })?
            {
                if !chunk.is_empty() {
                    if first_activity_ms.is_none() {
                        first_activity_ms =
                            Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    }
                    chunk_count += 1;
                    bytes.extend_from_slice(&chunk);
                }
            }
            let total_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let first_ms = first_activity_ms.unwrap_or(total_ms);
            let body = String::from_utf8(bytes).map_err(|_| AgentClientError::ModelTransport {
                code: "invalid_utf8_response".into(),
                message: "Model gateway returned non-UTF-8 response bytes.".into(),
            })?;
            let observed_calls = if (200..300).contains(&status) {
                parse_observed_tool_calls(&content_type, &body)?
            } else {
                Vec::new()
            };
            let buffered_sse = content_type
                .to_ascii_lowercase()
                .contains("text/event-stream")
                && chunk_count <= 1;
            Ok(HostResponsesReply {
                status,
                content_type,
                body,
                observed_calls,
                first_activity_ms: first_ms,
                total_ms,
                buffered_sse,
            })
        })
    }
}

/// Extracts structured `function_call` items emitted in a `/v1/responses` JSON or SSE body.
pub fn parse_observed_tool_calls(
    content_type: &str,
    body: &str,
) -> Result<Vec<ObservedToolCall>, AgentClientError> {
    response_calls(content_type, body, false)
}

/// A connected task can be billed per prediction. End it on an unusable answer
/// before the agent's automatic retry or continuation can start another call.
pub fn assignment_calls(
    content_type: &str,
    body: &str,
) -> Result<Vec<ObservedToolCall>, AgentClientError> {
    response_calls(content_type, body, true)
}

fn check_assignment_reply(response: &Value, mut has_calls: bool) -> Result<(), AgentClientError> {
    let mut text = false;
    let mut refused = response
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
        == Some("content_filter");
    for item in response["output"].as_array().into_iter().flatten() {
        has_calls |= item["type"] == "function_call";
        for part in item["content"].as_array().into_iter().flatten() {
            refused |= part["type"] == "refusal";
            text |= part["text"].as_str().is_some_and(|s| !s.trim().is_empty());
        }
    }
    let (code, message) = if refused {
        ("model_refused", "The model declined this task.")
    } else if response["status"] != "completed" {
        ("incomplete_result", "The model stopped before finishing.")
    } else if !text && !has_calls {
        ("empty_result", "The model returned no answer.")
    } else {
        return Ok(());
    };
    Err(AgentClientError::ModelTransport {
        code: code.into(),
        message: message.into(),
    })
}

fn response_calls(
    content_type: &str,
    body: &str,
    assigned: bool,
) -> Result<Vec<ObservedToolCall>, AgentClientError> {
    let mut calls = Vec::new();
    let is_sse = content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
        || body.trim_start().starts_with("event:")
        || body.trim_start().starts_with("data:");
    if is_sse {
        let mut saw_item_done = false;
        let mut completed_output: Option<Vec<Value>> = None;
        for block in body.split("\n\n") {
            let mut data_lines = Vec::new();
            for line in block.lines() {
                let line = line.trim_end_matches('\r');
                if let Some(rest) = line.strip_prefix("data:") {
                    data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
                }
            }
            if data_lines.is_empty() {
                continue;
            }
            let data = data_lines.join("\n");
            let trimmed = data.trim();
            if trimmed.is_empty() || trimmed == "[DONE]" {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            match val.get("type").and_then(Value::as_str).unwrap_or("") {
                "response.output_item.done" => {
                    saw_item_done = true;
                    if let Some(item) = val.get("item")
                        && let Some(call) = parse_function_call_item(item)?
                    {
                        calls.push(call);
                    }
                }
                "response.completed" | "response.done" | "response.incomplete" => {
                    if assigned {
                        check_assignment_reply(&val["response"], !calls.is_empty())?;
                    }
                    if let Some(arr) = val.pointer("/response/output").and_then(Value::as_array) {
                        completed_output = Some(arr.clone());
                    }
                }
                _ => {}
            }
        }
        if !saw_item_done && let Some(items) = completed_output {
            for item in &items {
                if let Some(call) = parse_function_call_item(item)? {
                    calls.push(call);
                }
            }
        }
        return Ok(calls);
    }

    let root: Value = serde_json::from_str(body).map_err(|_| {
        AgentClientError::InvalidToolCall(
            "Could not parse JSON response from /v1/responses.".into(),
        )
    })?;
    if let Some(items) = root.get("output").and_then(Value::as_array) {
        for item in items {
            if let Some(call) = parse_function_call_item(item)? {
                calls.push(call);
            }
        }
    }
    if assigned {
        check_assignment_reply(&root, !calls.is_empty())?;
    }
    Ok(calls)
}

fn parse_function_call_item(item: &Value) -> Result<Option<ObservedToolCall>, AgentClientError> {
    if item.get("type").and_then(Value::as_str) != Some("function_call") {
        return Ok(None);
    }
    let call_id = item
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            AgentClientError::InvalidToolCall("Model emitted function_call without call_id.".into())
        })?
        .to_owned();
    let item_id = item
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            AgentClientError::InvalidToolCall("Model emitted function_call without name.".into())
        })?
        .to_owned();
    let raw_args = item
        .get("arguments")
        .and_then(Value::as_str)
        .unwrap_or("{}");
    let parsed_args: Value = serde_json::from_str(raw_args).map_err(|e| {
        AgentClientError::InvalidToolCall(format!(
            "Model emitted malformed JSON arguments for tool '{name}': {e}. Check Local Models."
        ))
    })?;
    if !parsed_args.is_object() {
        return Err(AgentClientError::InvalidToolCall(format!(
            "Model emitted non-object arguments for tool '{name}'. Check Local Models."
        )));
    }
    Ok(Some(ObservedToolCall {
        call_id,
        item_id,
        name,
        arguments: parsed_args,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_sse_and_json_function_calls_and_rejects_malformed_args() {
        let sse = format!(
            "event: response.output_item.done\ndata: {}\n\nevent: response.completed\ndata: {}\n\n",
            json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": {
                    "id": "fc_0_abc",
                    "type": "function_call",
                    "status": "completed",
                    "call_id": "call_1",
                    "name": "read_file",
                    "arguments": "{\"path\":\"README.md\"}"
                }
            }),
            json!({"type": "response.completed", "response": {"status": "completed", "output": []}})
        );
        let calls = parse_observed_tool_calls("text/event-stream", &sse).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].call_id, "call_1");
        assert!(calls[0].matches_worker_call_id("call_1"));
        assert!(calls[0].matches_worker_call_id("call_1|fc_0_abc"));
        assert!(!calls[0].matches_worker_call_id("call_2"));

        let bad_json = json!({
            "output": [{
                "type": "function_call",
                "call_id": "call_bad",
                "name": "read_file",
                "arguments": "{not-json"
            }]
        })
        .to_string();
        assert!(matches!(
            parse_observed_tool_calls("application/json", &bad_json),
            Err(AgentClientError::InvalidToolCall(_))
        ));
    }

    #[test]
    fn door_transport_rejects_non_loopback_urls() {
        assert!(DoorHttpTransport::new("https://example.com", "tok").is_err());
        assert!(DoorHttpTransport::new("http://127.0.0.1:8742", "tok").is_ok());
    }
}
