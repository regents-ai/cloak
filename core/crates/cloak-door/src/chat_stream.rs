//! Hardened streaming SSE parser for OpenAI-compatible chat completions:
//! supports `tool_calls` delta accumulation, `reasoning_content`, trailing usage chunks,
//! inline HTTP `200` error frames, duplicate `[DONE]` dedup, and empty-reply detection.

use cloak_core::NormalizedTokenUsage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const MAX_STREAM_TOOL_CALL_INDEX: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

impl Tokens {
    pub fn from_usage(usage: &Value) -> Option<Self> {
        let input = usage.get("prompt_tokens").or_else(|| usage.get("input_tokens"))?.as_u64()?;
        let output = usage.get("completion_tokens").or_else(|| usage.get("output_tokens"))?.as_u64()?;
        Some(Self { input, output })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceCost {
    pub usd: Option<f64>,
    pub diem: Option<f64>,
}

impl VeniceCost {
    fn parse_non_negative(v: Option<&Value>) -> Option<f64> {
        let num = match v {
            Some(Value::Number(n)) => n.as_f64()?,
            Some(Value::String(s)) => s.trim().parse::<f64>().ok()?,
            _ => return None,
        };
        (num.is_finite() && num >= 0.0).then_some(num)
    }
    pub fn from_value(cost: &Value) -> Option<Self> {
        let (usd, diem) = (Self::parse_non_negative(cost.get("usd")), Self::parse_non_negative(cost.get("diem")));
        (usd.is_some() || diem.is_some()).then_some(Self { usd, diem })
    }
    pub fn from_completion_json(bytes: &[u8]) -> Option<Self> {
        Self::from_value(serde_json::from_slice::<Value>(bytes).ok()?.get("cost")?)
    }
    pub fn has_reported_component(&self) -> bool { self.usd.is_some() || self.diem.is_some() }
    pub fn diem_micro_units(&self) -> Option<u64> { self.diem.filter(|&d| d > 0.0).map(|d| (d * 1_000_000.0).round() as u64) }
    pub fn usd_micro_units(&self) -> Option<u64> { self.usd.filter(|&u| u > 0.0).map(|u| (u * 1_000_000.0).round() as u64) }
    pub fn total_compute_micro_usd(&self) -> Option<u64> {
        self.has_reported_component()
            .then(|| self.diem_micro_units().unwrap_or(0).saturating_add(self.usd_micro_units().unwrap_or(0)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamToolCall {
    pub index: usize,
    pub id: Option<String>,
    pub kind: String,
    pub name: String,
    pub arguments: String,
}

/// Captured after local tool pruning, shared by buffered and streaming completions.
pub(crate) struct ReplyTools {
    pub names: Vec<String>,
    text_only: bool,
    parallel: bool,
    block_secrets: bool,
}

impl ReplyTools {
    pub fn from_request(bytes: &[u8], text_only: bool, block_secrets: bool) -> Self {
        let request = if text_only { Value::Null } else { serde_json::from_slice(bytes).unwrap_or(Value::Null) };
        Self {
            names: cloak_core::local_ai_power::declared_tool_names(&request),
            text_only,
            parallel: request["parallel_tool_calls"] != false,
            block_secrets,
        }
    }

    pub fn refusal(&self, calls: &[StreamToolCall]) -> Option<&'static str> {
        if calls.is_empty() { return None; }
        if self.text_only { return Some("Text replies only is on for this app."); }
        if !self.parallel && calls.len() > 1 { return Some("This request allows one tool call at a time."); }
        for call in calls {
            if !self.names.contains(&call.name) { return Some("The model requested a tool outside the app’s selection."); }
            if self.block_secrets && !cloak_core::PrivacyShield::detect_secrets(&call.arguments).is_empty() {
                return Some("A tool call contained a possible credential.");
            }
        }
        None
    }

    pub fn choice_refusal(&self, choice: &Value) -> Option<&'static str> {
        let message = &choice["message"];
        if !message["function_call"].is_null() { return Some("This app requires structured tool calls."); }
        if message["tool_calls"].is_null() { return None; }
        match complete_calls(choice) {
            Ok(calls) => self.refusal(&calls),
            Err(_) => Some("Cloak could not verify the complete set of tool calls."),
        }
    }
}

/// Validate the entire batch before exposing any call to a connected app.
fn validate_calls(calls: &[StreamToolCall], finish: Option<&str>) -> Result<(), ChatStreamError> {
    if calls.is_empty() {
        return matches!(finish, Some("stop" | "length" | "content_filter") | None)
            .then_some(()).ok_or(ChatStreamError::Unfinished);
    }
    if !matches!(finish, Some("tool_calls" | "function_call" | "stop")) { return Err(ChatStreamError::Unfinished); }
    let mut ids = std::collections::HashSet::new();
    for call in calls {
        let id = call.id.as_deref().filter(|s| !s.trim().is_empty()).ok_or(ChatStreamError::Unfinished)?;
        if !ids.insert(id) || call.kind != "function" || call.name.trim().is_empty()
            || cloak_core::jcs::parse_strict_tool_arguments_json(&call.arguments).is_err()
        {
            return Err(ChatStreamError::Unreadable);
        }
    }
    Ok(())
}

pub(crate) fn complete_calls(choice: &Value) -> Result<Vec<StreamToolCall>, crate::DoorFailure> {
    let invalid = crate::DoorFailure::invalid_upstream;
    if !choice["message"].is_object() || choice.get("index").is_some_and(|v| v.as_u64() != Some(0)) { return Err(invalid()); }
    let items = match choice.pointer("/message/tool_calls") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(items)) => items.as_slice(),
        _ => return Err(invalid()),
    };
    let mut calls = Vec::with_capacity(items.len());
    for (position, item) in items.iter().enumerate() {
        let index = call_index(item, position).map_err(|_| invalid())?;
        if calls.iter().any(|c: &StreamToolCall| c.index == index) { return Err(invalid()); }
        let kind = match item.get("type") {
            Some(k) => k.as_str().ok_or_else(invalid)?.to_owned(),
            None => "function".into(),
        };
        calls.push(StreamToolCall {
            index,
            id: Some(item["id"].as_str().ok_or_else(invalid)?.to_owned()),
            kind,
            name: item["function"]["name"].as_str().ok_or_else(invalid)?.to_owned(),
            arguments: item["function"]["arguments"].as_str().ok_or_else(invalid)?.to_owned(),
        });
    }
    if !calls.is_empty() && choice["message"]["refusal"].as_str().is_some_and(|s| !s.trim().is_empty()) { return Err(invalid()); }
    validate_calls(&calls, choice["finish_reason"].as_str()).map_err(|_| invalid())?;
    calls.sort_by_key(|c| c.index);
    Ok(calls)
}

fn call_index(item: &Value, position: usize) -> Result<usize, ChatStreamError> {
    let index = match item.get("index") {
        Some(v) => v.as_u64().ok_or(ChatStreamError::Unreadable)?,
        None => position as u64,
    };
    (index <= MAX_STREAM_TOOL_CALL_INDEX as u64).then_some(index as usize).ok_or(ChatStreamError::Unreadable)
}

#[derive(Debug, Clone, PartialEq)]
pub struct StreamedReply {
    pub text: String,
    pub reasoning_text: String,
    pub tool_calls: Vec<StreamToolCall>,
    pub finish_reason: Option<String>,
    pub tokens: Option<Tokens>,
    pub normalized_usage: Option<NormalizedTokenUsage>,
    pub cost: Option<VeniceCost>,
    pub upstream_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChatStreamError {
    #[error("a piece of the reply could not be read")] Unreadable,
    #[error("the provider ended the reply: {0}")] Failed(String),
    #[error("the provider blocked the reply with content_filter")] ContentFiltered,
    #[error("the provider returned an empty reply")] EmptyReply,
    #[error("the model reached its limit before returning text")] ThinkingLimit,
    #[error("the reply broke off before it finished")] Unfinished,
    #[error("the reply came from a different model")] OtherModel,
}

fn extract_inline_error(err: &Value) -> String {
    err.get("message")
        .or_else(|| err.get("code"))
        .unwrap_or(err)
        .as_str()
        .unwrap_or("the provider sent an error")
        .to_owned()
}

// Some compatible servers omit the model. A declared identity must match the
// wire ID exactly, including a managed llama-server's configured --alias.
pub(crate) fn check_envelope(reply: &Value, expected: Option<&str>) -> Result<(), ChatStreamError> {
    if let Some(err) = reply.get("error").filter(|v| !v.is_null()) {
        return Err(ChatStreamError::Failed(extract_inline_error(err)));
    }
    if let Some(choices) = reply.get("choices").and_then(Value::as_array) {
        for choice in choices {
            if let Some(err) = choice.get("error").filter(|v| !v.is_null()) {
                return Err(ChatStreamError::Failed(extract_inline_error(err)));
            }
            if choice.get("finish_reason").and_then(Value::as_str) == Some("error") {
                return Err(ChatStreamError::Failed("finish reason error".into()));
            }
        }
    }
    if let Some(model) = expected {
        match reply.get("model") {
            None | Some(Value::Null) => {}
            Some(Value::String(name)) if name == model => {}
            Some(Value::String(_)) => return Err(ChatStreamError::OtherModel),
            Some(_) => return Err(ChatStreamError::Unreadable),
        }
    }
    Ok(())
}

fn visible_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect(),
        _ => String::new(),
    }
}

fn is_empty_json(v: Option<&Value>, allow_str: bool, allow_arr: bool) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) if allow_str => s.is_empty(),
        Some(Value::Array(a)) if allow_arr => a.is_empty(),
        Some(_) => false,
    }
}

fn is_inert_post_finish_choice(choice: &Value, prev_finish: &str) -> bool {
    if choice.get("delta").is_some_and(|v| !v.is_object() && !v.is_null()) { return false; }
    let finish_ok = match choice.get("finish_reason") {
        None | Some(Value::Null) => true,
        Some(Value::String(r)) => r == prev_finish,
        Some(_) => false,
    };
    let reasoning_ok = match choice.pointer("/delta/reasoning") {
        Some(Value::Object(m)) => m.get("text").or_else(|| m.get("content")).and_then(Value::as_str).is_none_or(str::is_empty),
        other => is_empty_json(other, true, false),
    };
    finish_ok && reasoning_ok
        && is_empty_json(choice.pointer("/delta/content"), true, true)
        && is_empty_json(choice.pointer("/delta/reasoning_content"), true, false)
        && is_empty_json(choice.pointer("/delta/refusal"), true, false)
        && is_empty_json(choice.pointer("/delta/tool_calls"), false, true)
        && choice.pointer("/delta/function_call").is_none_or(Value::is_null)
}

/// Validate the response before presentation, alias restoration or local tool repair.
/// Gateway callers keep the original bytes, including refusals, limits and valid calls.
pub fn local_completion_text(bytes: &[u8], model: &str, text_only: bool) -> Result<String, ChatStreamError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| ChatStreamError::Unreadable)?;
    check_envelope(&root, Some(model))?;
    let Some([choice]) = root["choices"].as_array().map(Vec::as_slice) else { return Err(ChatStreamError::Unreadable); };
    let msg = &choice["message"];
    let calls = complete_calls(choice).map_err(|_| ChatStreamError::Unreadable)?;
    if !msg["function_call"].is_null() || (text_only && !calls.is_empty()) {
        return Err(ChatStreamError::Failed("unexpected tool call in a text reply".into()));
    }
    let finish = choice["finish_reason"].as_str().ok_or(ChatStreamError::Unfinished)?;
    let text = visible_text(&msg["content"]);
    if finish == "content_filter" || msg["refusal"].as_str().is_some_and(|s| !s.trim().is_empty()) {
        if text_only || !calls.is_empty() { return Err(ChatStreamError::ContentFiltered); }
    } else if text_only && text.trim().is_empty() {
        return Err(if finish == "length" { ChatStreamError::ThinkingLimit } else { ChatStreamError::EmptyReply });
    } else if !text_only && text.trim().is_empty() && calls.is_empty() && finish != "length" {
        return Err(ChatStreamError::EmptyReply);
    }
    Ok(text)
}

pub(crate) trait Pieces {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, ChatStreamError>;
}

impl Pieces for reqwest::Response {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, ChatStreamError> {
        Ok(self.chunk().await.map_err(|_| ChatStreamError::Unfinished)?.map(|b| b.to_vec()))
    }
}

pub(crate) async fn read_chat_stream(
    body: impl Pieces, model: Option<&str>, on_text: impl FnMut(&str),
) -> Result<StreamedReply, ChatStreamError> {
    read_reply(body, model, on_text, false).await
}

pub(crate) async fn read_reply(
    mut body: impl Pieces, model: Option<&str>, mut on_text: impl FnMut(&str), text_only: bool,
) -> Result<StreamedReply, ChatStreamError> {
    let mut s = ChatStream::new(model.map(str::to_string));
    while let Some(bytes) = body.next_piece().await? {
        let piece = s.push(&bytes)?;
        if text_only && !s.tool_calls.is_empty() {
            return Err(ChatStreamError::Failed("unexpected tool call in a text reply".into()));
        }
        if !piece.is_empty() { on_text(&piece); }
        if s.done { break; }
    }
    if !s.done { return Err(ChatStreamError::Unfinished); }
    if text_only && s.text.trim().is_empty() {
        return Err(if s.finish.as_deref() == Some("length") { ChatStreamError::ThinkingLimit } else { ChatStreamError::EmptyReply });
    }
    Ok(StreamedReply {
        text: s.text, reasoning_text: s.reasoning_text, tool_calls: s.tool_calls, finish_reason: s.finish,
        tokens: s.tokens, normalized_usage: s.normalized_usage, cost: s.cost, upstream_id: s.upstream_id,
    })
}

#[derive(Debug, Default)]
pub(crate) struct ChatStream {
    model: Option<String>, observed_model: Option<String>, upstream_id: Option<String>, seen_chunk: bool,
    line: Vec<u8>, data: Vec<String>, text: String, reasoning_text: String, tool_calls: Vec<StreamToolCall>,
    finish: Option<String>, tokens: Option<Tokens>, normalized_usage: Option<NormalizedTokenUsage>,
    cost: Option<VeniceCost>, done: bool,
}

impl ChatStream {
    pub fn new(model: Option<String>) -> Self { Self { model, ..Self::default() } }
    pub fn is_done(&self) -> bool { self.done }
    pub fn seen_any_chunk(&self) -> bool { self.seen_chunk }
    pub fn upstream_id(&self) -> Option<&str> { self.upstream_id.as_deref() }
    pub fn observed_model(&self) -> Option<&str> { self.observed_model.as_deref() }
    pub fn finish_reason(&self) -> Option<&str> { self.finish.as_deref() }
    pub fn reasoning_text(&self) -> &str { &self.reasoning_text }
    pub fn tool_calls(&self) -> &[StreamToolCall] { &self.tool_calls }
    pub fn normalized_usage(&self) -> Option<&NormalizedTokenUsage> { self.normalized_usage.as_ref() }
    pub fn cost(&self) -> Option<VeniceCost> { self.cost }

    pub fn push(&mut self, bytes: &[u8]) -> Result<String, ChatStreamError> {
        let mut piece = String::new();
        for &byte in bytes {
            if self.done { break; }
            if byte != b'\n' { self.line.push(byte); continue; }
            if self.line.last() == Some(&b'\r') { self.line.pop(); }
            let line = std::str::from_utf8(&self.line).map_err(|_| ChatStreamError::Unreadable)?.to_owned();
            self.line.clear();
            if line.is_empty() {
                if !self.data.is_empty() {
                    let event = self.data.join("\n");
                    self.data.clear();
                    piece.push_str(&self.event(&event)?);
                }
            } else if let Some(v) = line.strip_prefix("data:") {
                self.data.push(v.strip_prefix(' ').unwrap_or(v).to_string());
            }
        }
        Ok(piece)
    }

    fn event(&mut self, event: &str) -> Result<String, ChatStreamError> {
        if event == "[DONE]" {
            if self.done { return Ok(String::new()); }
            validate_calls(&self.tool_calls, self.finish.as_deref())?;
            return match self.finish.as_deref() {
                Some("stop") if self.tool_calls.is_empty() && self.text.trim().is_empty()
                    && self.reasoning_text.trim().is_empty() => Err(ChatStreamError::EmptyReply),
                Some("stop" | "length" | "tool_calls" | "function_call") => { self.done = true; Ok(String::new()) }
                Some("content_filter") => Err(ChatStreamError::ContentFiltered),
                other => Err(ChatStreamError::Failed(format!("finish reason {}", other.unwrap_or("missing")))),
            };
        }
        let chunk: Value = serde_json::from_str(event).map_err(|_| ChatStreamError::Unreadable)?;
        self.seen_chunk = true;
        check_envelope(&chunk, self.model.as_deref())?;
        if self.upstream_id.is_none() && let Some(id) = chunk.get("id").and_then(Value::as_str) {
            self.upstream_id = Some(id.to_string());
        }
        if let Some(named) = chunk.get("model").and_then(Value::as_str) { self.observed_model = Some(named.to_string()); }
        let mut piece = String::new();
        let choices = chunk.get("choices").and_then(Value::as_array);
        if choices.is_some_and(|items| items.len() > 1) { return Err(ChatStreamError::Unreadable); }
        for choice in choices.into_iter().flatten() {
            if choice.get("index").is_some_and(|i| i.as_u64() != Some(0)) { return Err(ChatStreamError::Unreadable); }
            if let Some(prev_finish) = self.finish.as_deref() {
                if !is_inert_post_finish_choice(choice, prev_finish) { return Err(ChatStreamError::Unreadable); }
                continue;
            }
            if !choice["delta"]["function_call"].is_null() { return Err(ChatStreamError::Unreadable); }
            if choice["delta"]["refusal"].as_str().is_some_and(|s| !s.is_empty()) { return Err(ChatStreamError::ContentFiltered); }
            if let Some(c) = choice.pointer("/delta/content") {
                match c { Value::String(s) => piece.push_str(s), Value::Array(_) => piece.push_str(&visible_text(c)), _ => {} }
            }
            let reasoning = choice.pointer("/delta/reasoning_content").and_then(Value::as_str)
                .or_else(|| match choice.pointer("/delta/reasoning") {
                    Some(Value::String(s)) => Some(s.as_str()),
                    Some(Value::Object(m)) => m.get("text").or_else(|| m.get("content")).and_then(Value::as_str),
                    _ => None,
                })
                .or_else(|| choice.pointer("/delta/reasoning_text").and_then(Value::as_str));
            if let Some(r) = reasoning { self.reasoning_text.push_str(r); }
            if let Some(raw) = choice.pointer("/delta/tool_calls").filter(|v| !v.is_null()) {
                fn opt_str(v: Option<&Value>) -> Result<Option<&str>, ChatStreamError> {
                    match v {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::String(s)) => Ok(Some(s.as_str())),
                        Some(_) => Err(ChatStreamError::Unreadable),
                    }
                }
                for (position, tc) in raw.as_array().ok_or(ChatStreamError::Unreadable)?.iter().enumerate() {
                    if !tc.is_object() || tc.get("function").is_some_and(|v| !v.is_object()) {
                        return Err(ChatStreamError::Unreadable);
                    }
                    let index = call_index(tc, position)?;
                    let slot = match self.tool_calls.binary_search_by_key(&index, |call| call.index) {
                        Ok(i) => &mut self.tool_calls[i],
                        Err(i) => {
                            self.tool_calls.insert(i, StreamToolCall {
                                index, id: None, kind: "function".into(), name: String::new(), arguments: String::new(),
                            });
                            &mut self.tool_calls[i]
                        }
                    };
                    if let Some(id) = opt_str(tc.get("id"))? && !id.is_empty() {
                        match slot.id.as_deref() {
                            None => slot.id = Some(id.to_owned()),
                            Some(existing) if existing == id => {}
                            Some(_) => return Err(ChatStreamError::Unreadable),
                        }
                    }
                    if let Some(kind) = opt_str(tc.get("type"))? { slot.kind = kind.to_owned(); }
                    if let Some(name) = opt_str(tc.pointer("/function/name"))? { slot.name.push_str(name); }
                    if let Some(args) = opt_str(tc.pointer("/function/arguments"))? { slot.arguments.push_str(args); }
                }
            }
            if let Some(r) = choice.get("finish_reason").and_then(Value::as_str) { self.finish = Some(r.to_string()); }
        }
        if let Some(u) = chunk.get("usage") {
            if let Some(tokens) = Tokens::from_usage(u) { self.tokens = Some(tokens); }
            if let Some(norm) = NormalizedTokenUsage::from_usage_value(u) { self.normalized_usage = Some(norm); }
        }
        if let Some(cost) = chunk.get("cost").and_then(VeniceCost::from_value) { self.cost = Some(cost); }
        self.text.push_str(&piece);
        Ok(piece)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = concat!(
        ": keep-alive\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\" dich\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\" again\"}}]}\n\n",
    );
    fn response(body: &'static str) -> reqwest::Response { reqwest::Response::from(http::Response::new(body)) }

    #[tokio::test]
    async fn a_streamed_reply_reads_to_done() {
        let mut shown = String::new();
        let text = read_chat_stream(response(REPLY), None, |p| shown.push_str(p)).await.map(|r| r.text);
        assert_eq!(text, Ok("Grüß dich".to_string()));
        assert_eq!(shown, "Grüß dich");
    }

    #[test]
    fn bytes_cut_anywhere_show_each_piece_whole_once_its_event_ends() {
        for size in 1..=REPLY.len() {
            let (mut s, mut shown) = (ChatStream::default(), Vec::new());
            for bytes in REPLY.as_bytes().chunks(size) {
                let p = s.push(bytes).unwrap();
                if !p.is_empty() { shown.push(p); }
            }
            assert!(s.done);
            assert_eq!(shown.concat(), "Grüß dich");
            if size == 1 { assert_eq!(shown, ["Grüß", " dich"]); }
        }
    }

    #[tokio::test]
    async fn handles_tool_calls_trailing_usage_reasoning_content_filter_and_empty_reply() {
        let tc = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think\",\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"NYC\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":8,\"prompt_tokens_details\":{\"cached_tokens\":12},\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
            "data: [DONE]\n\n",
        );
        let r = read_chat_stream(response(tc), None, |_| {}).await.unwrap();
        assert_eq!((r.reasoning_text.as_str(), r.tool_calls.len(), r.tool_calls[0].name.as_str(), r.tool_calls[0].arguments.as_str()), ("think", 1, "get_weather", "{\"city\":\"NYC\"}"));
        assert_eq!(r.normalized_usage.as_ref().unwrap().cached_prompt_tokens, Some(12));
        assert_eq!(r.normalized_usage.as_ref().unwrap().reasoning_tokens, Some(3));

        assert_eq!(read_chat_stream(response("data: {\"choices\":[{\"delta\":{\"content\":\"\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"), None, |_| {}).await, Err(ChatStreamError::EmptyReply));
        assert_eq!(read_chat_stream(response("data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"},\"finish_reason\":\"content_filter\"}]}\n\ndata: [DONE]\n\n"), None, |_| {}).await, Err(ChatStreamError::ContentFiltered));
        assert_eq!(read_chat_stream(response("data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"}}]}\n\n"), None, |_| {}).await, Err(ChatStreamError::Unfinished));
        assert!(matches!(read_chat_stream(response("data: [DONE]\n\n"), None, |_| {}).await, Err(ChatStreamError::Failed(_))));
        assert!(matches!(read_chat_stream(response("data: {\"error\":{\"message\":\"rate limited\"}}\n\n"), None, |_| {}).await, Err(ChatStreamError::Failed(_))));
        assert_eq!(read_chat_stream(response("data: {\"choices\":\n\n"), None, |_| {}).await, Err(ChatStreamError::Unreadable));
        // P0: Unbounded tool_calls index (> 128) must fail closed without OOM allocation!
        assert_eq!(
            read_chat_stream(response("data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":999999999,\"function\":{\"name\":\"boom\"}}]}}]}\n\n"), None, |_| {}).await,
            Err(ChatStreamError::Unreadable)
        );
        let named = "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        assert!(read_chat_stream(response(named), Some("m"), |_| {}).await.is_ok());
        assert_eq!(read_chat_stream(response(named), Some("M"), |_| {}).await, Err(ChatStreamError::OtherModel));
    }

    #[tokio::test]
    async fn venice_stream_retains_diem_and_usd_cost_components() {
        let diem = "data: {\"model\":\"qwen\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: {\"model\":\"qwen\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4},\"cost\":{\"usd\":0,\"diem\":0.25}}\n\ndata: [DONE]\n\n";
        let r = read_chat_stream(response(diem), Some("qwen"), |_| {}).await.unwrap();
        let c = r.cost.unwrap();
        assert_eq!((r.text.as_str(), r.tokens, c.diem_micro_units(), c.usd_micro_units(), c.total_compute_micro_usd()),
                   ("Hi", Some(Tokens { input: 12, output: 4 }), Some(250_000), None, Some(250_000)));
        let mixed = "data: {\"choices\":[{\"delta\":{\"content\":\"Ok\"},\"finish_reason\":\"stop\"}],\"cost\":{\"usd\":\"0.025\",\"diem\":\"0.10\"}}\n\ndata: [DONE]\n\n";
        let cm = read_chat_stream(response(mixed), None, |_| {}).await.unwrap().cost.unwrap();
        assert_eq!((cm.diem_micro_units(), cm.usd_micro_units(), cm.total_compute_micro_usd()), (Some(100_000), Some(25_000), Some(125_000)));
    }
}
