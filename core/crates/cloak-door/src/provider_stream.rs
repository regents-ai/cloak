//! Hardened incremental SSE streaming (`StreamEvent`) with live text-only PII alias restoration
//! (never restoring aliases inside `tool_calls` arguments) and OpenAI SSE frame encoding.

use cloak_core::{NormalizedTokenUsage, RedactionMap, StreamingUnscrubber};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use crate::{chat_stream::{ChatStream, ChatStreamError, StreamToolCall, VeniceCost}, error::DoorFailure};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(tag = "type", rename_all = "camelCase")]
pub enum StreamEvent {
    Started { upstream_request_id: Option<String>, served_host: String, model_version: Option<String> },
    TextDelta { text: String },
    ReasoningDelta { text: String },
    ToolCallDelta { index: usize, id: Option<String>, name: Option<String>, arguments_delta: String },
    UsageUpdate { usage: NormalizedTokenUsage, cost: Option<VeniceCost> },
    Completed { finish_reason: String, usage: Option<NormalizedTokenUsage>, cost: Option<VeniceCost>, tool_calls: Vec<StreamToolCall> },
    Failed { code: String, message: String },
    Cancelled { upstream_confirmed: bool },
}

/// Drives incremental OpenAI-compatible SSE bytes into [`StreamEvent`]s (text-only alias restoration).
pub struct IncrementalSseTranslator {
    parser: ChatStream, unscrubber: Option<StreamingUnscrubber>, reasoning_unscrubber: Option<StreamingUnscrubber>,
    served_host: String, started: bool, finished: bool, emitted_tool_state: Vec<(bool, usize, usize)>,
}

impl IncrementalSseTranslator {
    pub fn new(served_host: impl Into<String>, model: Option<String>, redaction_map: Option<RedactionMap>) -> Self {
        let reasoning_unscrubber = redaction_map.clone().map(StreamingUnscrubber::new);
        Self { parser: ChatStream::new(model), unscrubber: redaction_map.map(StreamingUnscrubber::new), reasoning_unscrubber, served_host: served_host.into(), started: false, finished: false, emitted_tool_state: Vec::new() }
    }
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        if self.finished { return Vec::new(); }
        let (mut out, prev_r, prev_u) = (Vec::new(), self.parser.reasoning_text().len(), self.parser.normalized_usage().cloned());
        match self.parser.push(bytes) {
            Ok(delta_text) => {
                if !self.started && (self.parser.seen_any_chunk() || !delta_text.is_empty()) {
                    self.started = true;
                    out.push(StreamEvent::Started { upstream_request_id: self.parser.upstream_id().map(str::to_string), served_host: self.served_host.clone(), model_version: self.parser.observed_model().map(str::to_string) });
                }
                if !delta_text.is_empty() {
                    let safe = match &mut self.unscrubber { Some(u) => u.push(&delta_text), None => delta_text };
                    if !safe.is_empty() { out.push(StreamEvent::TextDelta { text: safe }); }
                }
                let r_all = self.parser.reasoning_text();
                if r_all.len() > prev_r {
                    let raw_r = &r_all[prev_r..];
                    let safe_r = match &mut self.reasoning_unscrubber { Some(u) => u.push(raw_r), None => raw_r.to_string() };
                    if !safe_r.is_empty() { out.push(StreamEvent::ReasoningDelta { text: safe_r }); }
                }
                for tc in self.parser.tool_calls() {
                    if self.emitted_tool_state.len() <= tc.index { self.emitted_tool_state.resize(tc.index + 1, (false, 0, 0)); }
                    let (emitted_id, emitted_name_len, emitted_args_len) = self.emitted_tool_state[tc.index];
                    let id_delta = (!emitted_id).then(|| tc.id.clone()).flatten();
                    let name_delta = (tc.name.len() > emitted_name_len).then(|| tc.name[emitted_name_len..].to_string());
                    let arguments_delta = if tc.arguments.len() > emitted_args_len { tc.arguments[emitted_args_len..].to_string() } else { String::new() };
                    if id_delta.is_some() || name_delta.is_some() || !arguments_delta.is_empty() {
                        self.emitted_tool_state[tc.index] = (emitted_id || id_delta.is_some(), tc.name.len(), tc.arguments.len());
                        out.push(StreamEvent::ToolCallDelta { index: tc.index, id: id_delta, name: name_delta, arguments_delta });
                    }
                }
                if self.parser.normalized_usage() != prev_u.as_ref() && let Some(usage) = self.parser.normalized_usage().cloned() {
                    out.push(StreamEvent::UsageUpdate { usage, cost: self.parser.cost() });
                }
                if self.parser.is_done() {
                    self.finished = true;
                    if let Some(u) = &mut self.unscrubber { let tail = u.finish(); if !tail.is_empty() { out.push(StreamEvent::TextDelta { text: tail }); } }
                    if let Some(u) = &mut self.reasoning_unscrubber { let tail = u.finish(); if !tail.is_empty() { out.push(StreamEvent::ReasoningDelta { text: tail }); } }
                    out.push(StreamEvent::Completed { finish_reason: self.parser.finish_reason().unwrap_or("stop").into(), usage: self.parser.normalized_usage().cloned(), cost: self.parser.cost(), tool_calls: self.parser.tool_calls().to_vec() });
                }
            }
            Err(err) => { self.finished = true; out.push(stream_error_event(&err)); }
        }
        out
    }
    pub fn cancel(&mut self, upstream_confirmed: bool) -> StreamEvent { self.finished = true; StreamEvent::Cancelled { upstream_confirmed } }
}

pub fn stream_error_event(err: &ChatStreamError) -> StreamEvent {
    let code = match err { ChatStreamError::EmptyReply => "empty_reply", ChatStreamError::ContentFiltered => "content_filter", ChatStreamError::OtherModel => "other_model", ChatStreamError::Unfinished => "stream_unfinished", ChatStreamError::Unreadable => "stream_unreadable", ChatStreamError::Failed(_) => "provider_stream_error" };
    StreamEvent::Failed { code: code.into(), message: err.to_string() }
}
pub fn encode_openai_sse_chunk(model: &str, ev: &StreamEvent) -> Option<String> {
    let payload: Value = match ev {
        StreamEvent::TextDelta { text } => json!({"object":"chat.completion.chunk","model":model,"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]}),
        StreamEvent::ReasoningDelta { text } => json!({"object":"chat.completion.chunk","model":model,"choices":[{"index":0,"delta":{"reasoning_content":text},"finish_reason":null}]}),
        StreamEvent::ToolCallDelta { index, id, name, arguments_delta } => {
            let mut fn_obj = serde_json::Map::new();
            if let Some(n) = name { fn_obj.insert("name".into(), json!(n)); }
            if !arguments_delta.is_empty() || (id.is_none() && name.is_none()) { fn_obj.insert("arguments".into(), json!(arguments_delta)); }
            let mut tc_obj = serde_json::Map::new();
            tc_obj.insert("index".into(), json!(index));
            if let Some(i) = id { tc_obj.insert("id".into(), json!(i)); tc_obj.insert("type".into(), json!("function")); }
            tc_obj.insert("function".into(), Value::Object(fn_obj));
            json!({"object":"chat.completion.chunk","model":model,"choices":[{"index":0,"delta":{"tool_calls":[Value::Object(tc_obj)]},"finish_reason":null}]})
        }
        StreamEvent::Completed { finish_reason, usage, .. } => {
            let mut v = json!({"object":"chat.completion.chunk","model":model,"choices":[{"index":0,"delta":{},"finish_reason":finish_reason}]});
            if let Some(u) = usage { v["usage"] = json!({"prompt_tokens":u.prompt_tokens,"completion_tokens":u.completion_tokens,"total_tokens":u.total_tokens}); }
            return Some(format!("data: {v}\n\ndata: [DONE]\n\n"));
        }
        StreamEvent::Failed { code, message } => json!({"error":{"code":code,"message":message}}),
        StreamEvent::Cancelled { .. } => return Some("data: [DONE]\n\n".into()),
        _ => return None,
    };
    Some(format!("data: {payload}\n\n"))
}
pub fn failure_to_stream_event(err: &DoorFailure) -> StreamEvent { StreamEvent::Failed { code: err.code.into(), message: err.message.clone() } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_translator_restores_text_aliases_but_never_tool_call_arguments() {
        let mut map = RedactionMap::new();
        let (masked, _) = map.mask("Email alice@example.com", &[]);
        assert!(masked.contains("[EMAIL_1]"));
        let mut tr = IncrementalSseTranslator::new("openrouter.ai", Some("m".into()), Some(map));
        let sse = concat!(
            "data: {\"id\":\"gen-1\",\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"Hi [EM\"}}]}\n\n",
            "data: {\"id\":\"gen-1\",\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"AIL_1]!\"}}]}\n\n",
            "data: {\"id\":\"gen-1\",\"model\":\"m\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"to\\\":\\\"[EM\"}}]}}]}\n\n",
            "data: {\"id\":\"gen-1\",\"model\":\"m\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"AIL_1]\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"gen-1\",\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"prompt_tokens_details\":{\"cached_tokens\":4}}}\n\n",
            "data: [DONE]\n\ndata: [DONE]\n\n",
        );
        let events = tr.push_bytes(sse.as_bytes());
        let text: String = events.iter().filter_map(|e| match e { StreamEvent::TextDelta { text } => Some(text.as_str()), _ => None }).collect();
        assert_eq!(text, "Hi alice@example.com!");
        let done: Vec<_> = events.iter().filter(|e| matches!(e, StreamEvent::Completed { .. })).collect();
        assert_eq!(done.len(), 1);
        if let StreamEvent::Completed { finish_reason, usage, tool_calls, .. } = done[0] {
            assert_eq!((finish_reason.as_str(), usage.as_ref().unwrap().cached_prompt_tokens, tool_calls[0].arguments.as_str()), ("tool_calls", Some(4), "{\"to\":\"[EMAIL_1]\"}"));
        }
    }
}
