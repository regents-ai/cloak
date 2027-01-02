//! Sanitized chat request validation, per-client rewording transcript cache, and SSE framing.

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};
use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use crate::cloud::cloak_stopped;
use crate::error::DoorFailure;
use crate::rewrite::{MAX_CHARACTERS, RewriteStop, characters, grouped};
use crate::sender::fresh_64_hex_identity;
use crate::server::Reworder;

const ROLES: [&str; 6] = ["system", "developer", "user", "assistant", "tool", "function"];
const MAX_MESSAGES: usize = 4096;
const MAX_TRANSCRIPT: usize = 8 << 20;

pub(crate) struct Asked {
    pub model: String,
    pub streaming: bool,
    messages: Vec<Message>,
    rest: Map<String, Value>,
}

struct Message { value: Value, user: bool, has_draft: bool }
struct Draft { indices: Option<Vec<usize>>, texts: Vec<String> }

impl Asked {
    pub fn read(bytes: &[u8]) -> Result<Self, DoorFailure> {
        let (mut values, model, streaming) = parse_bridge_request_object(bytes)?;
        let items = match values.remove("messages") {
            Some(Value::Array(items)) if !items.is_empty() => items,
            _ => return Err(DoorFailure::invalid("messages must be a nonempty array.")),
        };
        if items.len() > MAX_MESSAGES { return Err(DoorFailure::invalid("At most 4,096 messages go in one request.")); }
        match values.get("n") {
            None | Some(Value::Null) => {}
            Some(Value::Number(n)) if n.as_u64() == Some(1) => {}
            Some(_) => return Err(DoorFailure::invalid("Cloak gives one answer per request. Leave n out, or set it to 1.")),
        }
        if values.get("store") == Some(&Value::Bool(true)) {
            return Err(DoorFailure::invalid("Cloak stores nothing with the provider. Leave store out."));
        }
        let messages = items.into_iter().map(|value| {
            let role = value.get("role").and_then(Value::as_str).filter(|r| !r.is_empty())
                .ok_or_else(|| DoorFailure::invalid("Each message needs a role."))?;
            if !ROLES.contains(&role) { return Err(DoorFailure::invalid(format!("The role {role} is not one the provider takes."))); }
            let user = role == "user";
            let has_draft = user && parse_user_draft(&value, false)?.is_some();
            Ok(Message { value, user, has_draft })
        }).collect::<Result<_, _>>()?;
        Ok(Self { model, streaming, messages, rest: values })
    }
    pub fn has_tool_results(&self) -> bool {
        self.messages.iter().any(|m| matches!(m.value["role"].as_str(), Some("tool" | "function")))
    }
    pub fn drafts(&self) -> usize { self.messages.iter().filter(|m| m.has_draft).count() }
    pub fn into_body_with_messages(mut self, messages: Vec<Value>) -> Vec<u8> {
        self.rest.insert("messages".into(), Value::Array(messages));
        serde_json::to_vec(&self.rest).unwrap_or_default()
    }
}

fn parse_user_draft(message: &Value, collect_texts: bool) -> Result<Option<Draft>, DoorFailure> {
    let draft = match message.get("content") {
        Some(Value::String(t)) if t.trim().is_empty() => return Ok(None),
        Some(Value::String(t)) => Draft {
            indices: None,
            texts: if collect_texts { vec![t.clone()] } else { Vec::new() },
        },
        Some(Value::Null) => return Ok(None),
        Some(Value::Array(parts)) => {
            let (mut indices, mut texts, mut has_text) = (Vec::new(), Vec::new(), false);
            for (index, part) in parts.iter().enumerate() {
                let Value::Object(part) = part else {
                    return Err(DoorFailure::invalid("Each part of a message must be an object."));
                };
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => match part.get("text") {
                        Some(Value::String(t)) if t.trim().is_empty() => {}
                        Some(Value::String(t)) => {
                            has_text = true;
                            if collect_texts {
                                indices.push(index);
                                texts.push(t.clone());
                            }
                        }
                        _ => return Err(DoorFailure::invalid("Each text part needs its text.")),
                    },
                    Some("image_url") => {
                        if !part.get("image_url").and_then(|i| i.get("url")).and_then(Value::as_str)
                            .is_some_and(|u| u.starts_with("data:"))
                        {
                            return Err(DoorFailure::invalid("Send each image in the request, as a data: URL. Cloak sends no links."));
                        }
                    }
                    Some("file") => {
                        let ok = part.get("file").and_then(Value::as_object)
                            .is_some_and(|f| f.get("file_data").is_some_and(Value::is_string) && !f.contains_key("file_id"));
                        if !ok {
                            return Err(DoorFailure::invalid("Send each file in the request, as file_data. Cloak sends no stored files."));
                        }
                    }
                    Some("input_audio") => {}
                    _ => return Err(DoorFailure::invalid(
                        "Each part must be text, an image, audio or a file. Others can't be reworded, so nothing was sent.",
                    )),
                }
            }
            if !has_text { return Ok(None); }
            Draft { indices: collect_texts.then_some(indices), texts }
        }
        _ => return Err(DoorFailure::invalid("Each user message needs its content: text, or a list of parts.")),
    };
    Ok(Some(draft))
}

fn apply_reworded(message: &Value, indices: Option<&[usize]>, reworded: Vec<String>) -> Option<Value> {
    let mut msg = message.clone();
    let content = msg.get_mut("content")?;
    match indices {
        None if reworded.len() == 1 => *content = Value::String(reworded.into_iter().next()?),
        Some(indices) if reworded.len() == indices.len() => {
            for (&i, text) in indices.iter().zip(reworded) {
                *content.get_mut(i)?.get_mut("text")? = Value::String(text);
            }
        }
        _ => return None,
    }
    Some(msg)
}

fn json_sha256(value: &Value) -> [u8; 32] {
    let mut hasher = Sha256::new();
    if serde_json::to_writer(&mut hasher, value).is_err() { return Sha256::digest([]).into(); }
    hasher.finalize().into()
}

fn json_byte_len(value: &Value) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> { self.0 += buf.len(); Ok(buf.len()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut c = Counter(0);
    if serde_json::to_writer(&mut c, value).is_ok() { c.0 } else { 0 }
}

type PendingDraft = (usize, Option<Vec<usize>>, Vec<String>);

async fn rewrite_pending(pending: Vec<PendingDraft>, reword: &Reworder) -> Result<VecDeque<PendingDraft>, DoorFailure> {
    const MAX_PARALLEL_REWRITES: usize = 4;
    if pending.is_empty() { return Ok(VecDeque::new()); }
    if pending.len() == 1 {
        let (idx, indices, texts) = pending.into_iter().next().ok_or(RewriteStop::Refused)?;
        let expected = texts.len();
        let out = reword(texts).await?;
        if out.len() != expected { return Err(RewriteStop::Refused.into()); }
        return Ok(VecDeque::from([(idx, indices, out)]));
    }
    let (mut iter, mut in_flight, mut done) = (pending.into_iter(), tokio::task::JoinSet::new(), Vec::new());
    let spawn_one = |set: &mut tokio::task::JoinSet<_>, (idx, indices, texts): PendingDraft| {
        let (expected, fut) = (texts.len(), reword(texts));
        set.spawn(async move { (idx, indices, expected, fut.await) });
    };
    for item in iter.by_ref().take(MAX_PARALLEL_REWRITES) { spawn_one(&mut in_flight, item); }
    while let Some(joined) = in_flight.join_next().await {
        let (idx, indices, expected, res) = joined.map_err(|_| DoorFailure::from(RewriteStop::Stopped))?;
        let out = res?;
        if out.len() != expected { return Err(RewriteStop::Refused.into()); }
        done.push((idx, indices, out));
        if let Some(next) = iter.next() { spawn_one(&mut in_flight, next); }
    }
    done.sort_unstable_by_key(|(idx, _, _)| *idx);
    Ok(VecDeque::from(done))
}

#[derive(Default)]
pub(crate) struct Memory { identity: Option<String>, transcript: Vec<Entry> }
struct Entry { digest: [u8; 32], user: Option<Value> }

impl Memory {
    pub async fn rewrite(&mut self, asked: &Asked, reword: &Reworder) -> Result<(String, Vec<Value>), DoorFailure> {
        let digests: Vec<[u8; 32]> = asked.messages.iter().map(|m| json_sha256(&m.value)).collect();
        let continues = self.transcript.len() <= asked.messages.len()
            && self.transcript.iter().zip(&digests).all(|(e, &d)| e.digest == d);
        let identity = self.identity.as_ref().filter(|_| continues).cloned().unwrap_or_else(fresh_64_hex_identity);
        let mut pending = Vec::new();
        for (index, message) in asked.messages.iter().enumerate() {
            let has_replay = continues && self.transcript.get(index).is_some_and(|e| e.user.is_some());
            if message.user && !has_replay && message.has_draft {
                let draft = parse_user_draft(&message.value, true)?.ok_or(RewriteStop::Refused)?;
                let count = characters(&draft.texts);
                if count > MAX_CHARACTERS { return Err(too_long(count)); }
                pending.push((index, draft.indices, draft.texts));
            }
        }
        let mut rewritten = rewrite_pending(pending, reword).await?;
        let (mut messages, mut transcript, mut size) =
            (Vec::with_capacity(asked.messages.len()), Vec::with_capacity(asked.messages.len()), 0usize);
        for (index, (message, digest)) in asked.messages.iter().zip(digests).enumerate() {
            if !message.user {
                messages.push(message.value.clone());
                transcript.push(Entry { digest, user: None });
                continue;
            }
            let user = if rewritten.front().is_some_and(|(i, _, _)| *i == index) {
                let (_, indices, texts) = rewritten.pop_front().ok_or(RewriteStop::Refused)?;
                apply_reworded(&message.value, indices.as_deref(), texts).ok_or(RewriteStop::Refused)?
            } else {
                continues.then(|| self.transcript.get(index)).flatten().and_then(|e| e.user.clone())
                    .unwrap_or_else(|| message.value.clone())
            };
            size += json_byte_len(&user);
            if size > MAX_TRANSCRIPT { return Err(DoorFailure::invalid("The conversation is over 8 MiB as reworded.")); }
            messages.push(user.clone());
            transcript.push(Entry { digest, user: Some(user) });
        }
        self.identity = Some(identity.clone());
        self.transcript = transcript;
        Ok((identity, messages))
    }
    pub fn rotate_identity(&mut self) { self.identity = None; }
    pub fn reworded(&self) -> Option<String> {
        let user = self.transcript.iter().rev().find_map(|e| e.user.as_ref())?;
        match user.get("content")? {
            Value::String(t) => Some(t.clone()),
            Value::Array(parts) => {
                let texts: Vec<&str> = parts.iter()
                    .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|p| p.get("text")?.as_str()).filter(|t| !t.trim().is_empty()).collect();
                (!texts.is_empty()).then(|| texts.join("\n"))
            }
            _ => None,
        }
    }
}

fn too_long(characters: usize) -> DoorFailure {
    DoorFailure::new(
        StatusCode::PAYLOAD_TOO_LARGE, "input_too_long",
        format!(
            "This message is {} characters long, over the limit of {} characters. Shorten it and try again.",
            grouped(characters), grouped(MAX_CHARACTERS),
        ),
    )
}

impl From<RewriteStop> for DoorFailure {
    fn from(stop: RewriteStop) -> Self {
        match stop {
            RewriteStop::TooLong(c) => too_long(c),
            RewriteStop::TimedOut => Self::new(
                StatusCode::GATEWAY_TIMEOUT, "rewrite_timed_out", "Rewording on this PC took too long, so nothing was sent.",
            ),
            RewriteStop::Refused => Self::bad_gateway("rewrite_failed", "Rewording on this PC gave no usable text, so nothing was sent."),
            RewriteStop::Cancelled | RewriteStop::Stopped => cloak_stopped(),
        }
    }
}

pub(crate) fn outbound(body: &[u8], model: &str, text_only: bool) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut m)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    m.insert("model".into(), Value::String(model.into()));
    m.insert("stream".into(), Value::Bool(false));
    m.remove("stream_options");
    if text_only {
        for key in ["tools", "tool_choice", "parallel_tool_calls", "functions", "function_call"] { m.remove(key); }
    }
    Ok(serde_json::to_vec(&m).unwrap_or_default())
}

pub fn answer(completion: Vec<u8>, streaming: bool) -> Result<(&'static str, Vec<u8>), DoorFailure> {
    let Ok(Value::Object(mut chunk)) = serde_json::from_slice::<Value>(&completion) else { return Err(DoorFailure::invalid_upstream()); };
    let Some([choice]) = chunk.get("choices").and_then(Value::as_array).map(Vec::as_slice) else {
        return Err(DoorFailure::invalid_upstream());
    };
    crate::chat_stream::complete_calls(choice)?;
    if !streaming { return Ok(("application/json", completion)); }
    let choice = chunk["choices"][0].as_object_mut().ok_or_else(DoorFailure::invalid_upstream)?;
    let mut delta = choice.remove("message").ok_or_else(DoorFailure::invalid_upstream)?;
    if let Some(calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) {
        for (i, call) in calls.iter_mut().enumerate() {
            if let Value::Object(call) = call { call.entry("index").or_insert(json!(i)); }
        }
    }
    choice.insert("delta".into(), delta);
    chunk.insert("object".into(), json!("chat.completion.chunk"));
    let mut body = b"data: ".to_vec();
    body.extend(serde_json::to_vec(&chunk).map_err(|_| DoorFailure::invalid_upstream())?);
    body.extend_from_slice(b"\n\ndata: [DONE]\n\n");
    Ok(("text/event-stream", body))
}

pub(crate) fn parse_bridge_request_object(bytes: &[u8]) -> Result<(Map<String, Value>, String, bool), DoorFailure> {
    let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(bytes) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    let model = root.get("model").and_then(Value::as_str)
        .filter(|m| !m.trim().is_empty() && m.len() <= 256)
        .ok_or_else(|| DoorFailure::invalid("model is required."))?.to_string();
    let streaming = match root.get("stream") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(DoorFailure::invalid("stream must be a boolean.")),
    };
    Ok((root, model, streaming))
}

pub(crate) struct ParsedOpenAiCompletion {
    pub raw_id: String,
    pub created_at: u64,
    pub text: String,
    pub refusal: Option<String>,
    pub finish_reason: Option<String>,
    pub tool_calls: Vec<crate::chat_stream::StreamToolCall>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl ParsedOpenAiCompletion {
    pub fn parse(completion: &[u8]) -> Result<Self, DoorFailure> {
        let root = serde_json::from_slice::<Value>(completion).map_err(|_| DoorFailure::invalid_upstream())?;
        let Some([first]) = root["choices"].as_array().map(Vec::as_slice) else { return Err(DoorFailure::invalid_upstream()); };
        let message = first.get("message").and_then(Value::as_object).ok_or_else(DoorFailure::invalid_upstream)?;
        let raw_id = root.get("id").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let created_at = root.get("created").and_then(Value::as_u64)
            .unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
        let text = match message.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts.iter().filter_map(|p| p.get("text")?.as_str()).collect(),
            _ => String::new(),
        };
        let refusal = message.get("refusal").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string);
        let tool_calls = crate::chat_stream::complete_calls(first)?;
        let usage = root.get("usage").and_then(Value::as_object);
        let usage_u64 = |a: &str, b: &str| usage.and_then(|u| u.get(a).or_else(|| u.get(b))).and_then(Value::as_u64).unwrap_or(0);
        Ok(Self {
            raw_id, created_at, text, refusal,
            finish_reason: first.get("finish_reason").and_then(Value::as_str).map(str::to_string),
            tool_calls,
            input_tokens: usage_u64("prompt_tokens", "input_tokens"),
            output_tokens: usage_u64("completion_tokens", "output_tokens"),
        })
    }
}

pub(crate) fn push_sse_event(buf: &mut Vec<u8>, event: &str, payload: Value) -> Result<(), DoorFailure> {
    buf.extend_from_slice(format!("event: {event}\ndata: ").as_bytes());
    buf.extend_from_slice(&serde_json::to_vec(&payload).map_err(|_| DoorFailure::invalid_upstream())?);
    buf.extend_from_slice(b"\n\n");
    Ok(())
}

pub(crate) fn flatten_single_text_part(parts: Vec<Value>) -> Value {
    if parts.len() == 1 && parts[0].get("type").and_then(Value::as_str) == Some("text")
        && let Some(text) = parts[0].get("text").and_then(Value::as_str)
    {
        return Value::String(text.to_string());
    }
    Value::Array(parts)
}

pub(crate) fn build_openai_function_tool(obj: &Map<String, Value>, schema_key: &str) -> Option<Value> {
    let name = obj.get("name")?.as_str().filter(|s| !s.is_empty())?;
    let mut func = Map::from_iter([
        ("name".into(), Value::String(name.into())),
        ("parameters".into(), obj.get(schema_key).cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}}))),
    ]);
    if let Some(desc) = obj.get("description").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        func.insert("description".into(), Value::String(desc.into()));
    }
    Some(json!({"type": "function", "function": Value::Object(func)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_user(message: Value) -> Result<Asked, DoorFailure> {
        Asked::read(&serde_json::to_vec(&json!({"model": "cloak-local", "messages": [message]})).unwrap())
    }
    fn refusal(message: Value) -> (StatusCode, &'static str) {
        let f = read_user(message).err().expect("the door refuses it");
        (f.status, f.code)
    }

    #[test]
    fn user_content_the_mac_would_not_send_is_refused() {
        let invalid = (StatusCode::BAD_REQUEST, "invalid_request_error");
        for content in [
            json!(42), json!({"text": "hello"}), json!(["hello"]), json!([{"type": "text"}]),
            json!([{"type": "text", "text": 7}]), json!([{"text": "a part with no type"}]),
            json!([{"type": "video_url", "video_url": {"url": "data:video/mp4;base64,AAAA"}}]),
            json!([{"type": "image_url", "image_url": {"url": "https://example.com/cat.png"}}]),
            json!([{"type": "image_url", "image_url": "data:image/png;base64,AAAA"}]),
            json!([{"type": "file", "file": {"file_id": "file-abc"}}]),
            json!([{"type": "file", "file": {"file_data": "data:application/pdf;base64,AAAA", "file_id": "file-abc"}}]),
        ] {
            assert_eq!(refusal(json!({"role": "user", "content": content})), invalid, "{content}");
        }
        assert_eq!(refusal(json!({"role": "user"})), invalid);
    }

    #[test]
    fn user_content_the_mac_sends_is_read() {
        let parts = json!([
            {"type": "text", "text": "Describe these."},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            {"type": "file", "file": {"file_data": "data:application/pdf;base64,AAAA", "filename": "a.pdf"}},
            {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}},
        ]);
        let long_split = json!([
            {"type": "text", "text": "a".repeat(6_000)},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            {"type": "text", "text": "b".repeat(4_001)},
        ]);
        let allowed = [
            json!(null),
            json!("\u{e9}".repeat(10_000)),
            json!("\u{e9}".repeat(12_000)),
            json!(" ".repeat(20_000)),
            parts,
            long_split,
        ];
        for content in allowed {
            assert!(read_user(json!({"role": "user", "content": content})).is_ok());
        }
    }

    #[tokio::test]
    async fn memory_rewrite_refuses_messages_over_10000_chars() {
        let reword: Reworder = std::sync::Arc::new(|t| Box::pin(async move { Ok(t) }));
        let split = json!([
            {"type": "text", "text": "a".repeat(6_000)},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            {"type": "text", "text": "b".repeat(4_001)},
        ]);
        for content in [json!("\u{e9}".repeat(10_001)), split] {
            let asked = read_user(json!({"role": "user", "content": content})).unwrap();
            let err = Memory::default().rewrite(&asked, &reword).await.unwrap_err();
            assert_eq!((err.status, err.code), (StatusCode::PAYLOAD_TOO_LARGE, "input_too_long"));
        }
        let ok_asked = read_user(json!({"role": "user", "content": "\u{e9}".repeat(10_000)})).unwrap();
        assert!(Memory::default().rewrite(&ok_asked, &reword).await.is_ok());
    }
}
