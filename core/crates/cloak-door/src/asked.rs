//! Sanitized chat request validation, per-client rewording transcript cache, and SSE framing.
use axum::http::StatusCode;
use cloak_core::sha256;
use serde_json::{Map, Value, json};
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
}
struct Message {
    value: Value,
    digest: [u8; 32],
    user: bool,
    draft: Option<Draft>,
}
struct Draft {
    indices: Option<Vec<usize>>,
    texts: Vec<String>,
}
impl Asked {
    pub fn read(bytes: &[u8]) -> Result<Self, DoorFailure> {
        let Ok(Value::Object(mut values)) = serde_json::from_slice::<Value>(bytes) else {
            return Err(DoorFailure::invalid("The body must be a JSON object."));
        };
        let model = match values.get("model") {
            Some(Value::String(m)) if !m.trim().is_empty() && m.len() <= 256 => m.clone(),
            _ => return Err(DoorFailure::invalid("model is required.")),
        };
        let items = match values.remove("messages") {
            Some(Value::Array(items)) if !items.is_empty() => items,
            _ => return Err(DoorFailure::invalid("messages must be a nonempty array.")),
        };
        if items.len() > MAX_MESSAGES {
            return Err(DoorFailure::invalid("At most 4,096 messages go in one request."));
        }
        let streaming = match values.get("stream") {
            None => false,
            Some(Value::Bool(s)) => *s,
            Some(_) => return Err(DoorFailure::invalid("stream must be a boolean.")),
        };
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
            if !ROLES.contains(&role) {
                return Err(DoorFailure::invalid(format!("The role {role} is not one the provider takes.")));
            }
            let user = role == "user";
            let draft = if user { select(&value)? } else { None };
            let digest = sha256(&serde_json::to_vec(&value).unwrap_or_default());
            Ok(Message { value, digest, user, draft })
        }).collect::<Result<_, _>>()?;
        Ok(Self { model, streaming, messages })
    }
    pub fn drafts(&self) -> usize {
        self.messages.iter().filter(|m| m.draft.is_some()).count()
    }
}
fn select(message: &Value) -> Result<Option<Draft>, DoorFailure> {
    let draft = match message.get("content") {
        Some(Value::String(t)) if t.trim().is_empty() => return Ok(None),
        Some(Value::String(t)) => Draft { indices: None, texts: vec![t.clone()] },
        Some(Value::Null) => return Ok(None),
        Some(Value::Array(parts)) => {
            let (mut indices, mut texts) = (Vec::new(), Vec::new());
            for (index, part) in parts.iter().enumerate() {
                let Value::Object(part) = part else {
                    return Err(DoorFailure::invalid("Each part of a message must be an object."));
                };
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => match part.get("text") {
                        Some(Value::String(t)) if t.trim().is_empty() => {}
                        Some(Value::String(t)) => { indices.push(index); texts.push(t.clone()); }
                        _ => return Err(DoorFailure::invalid("Each text part needs its text.")),
                    },
                    Some("image_url") => {
                        if !part.get("image_url").and_then(|i| i.get("url")).and_then(Value::as_str).is_some_and(|u| u.starts_with("data:")) {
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
                    _ => return Err(DoorFailure::invalid("Each part must be text, an image, audio or a file. Others can't be reworded, so nothing was sent.")),
                }
            }
            if texts.is_empty() { return Ok(None); }
            Draft { indices: Some(indices), texts }
        }
        _ => return Err(DoorFailure::invalid("Each user message needs its content: text, or a list of parts.")),
    };
    Ok(Some(draft))
}
impl Draft {
    fn message(&self, message: &Value, reworded: Vec<String>) -> Option<Value> {
        if reworded.len() != self.texts.len() { return None; }
        let mut msg = message.clone();
        let content = msg.get_mut("content")?;
        match &self.indices {
            None => *content = Value::String(reworded.into_iter().next()?),
            Some(indices) => {
                for (&i, text) in indices.iter().zip(reworded) {
                    *content.get_mut(i)?.get_mut("text")? = Value::String(text);
                }
            }
        }
        Some(msg)
    }
}
#[derive(Default)]
pub(crate) struct Memory {
    identity: Option<String>,
    transcript: Vec<Entry>,
}
struct Entry { digest: [u8; 32], user: Option<Value> }
impl Memory {
    pub async fn rewrite(&mut self, asked: &Asked, reword: &Reworder) -> Result<(String, Vec<Value>), DoorFailure> {
        let continues = self.transcript.len() <= asked.messages.len()
            && self.transcript.iter().zip(&asked.messages).all(|(e, m)| e.digest == m.digest);
        let identity = match &self.identity {
            Some(id) if continues => id.clone(),
            _ => fresh_64_hex_identity(),
        };
        let (mut messages, mut transcript, mut size) = (Vec::new(), Vec::new(), 0);
        for (index, message) in asked.messages.iter().enumerate() {
            if !message.user {
                messages.push(message.value.clone());
                transcript.push(Entry { digest: message.digest, user: None });
                continue;
            }
            let replay = continues.then(|| self.transcript.get(index)).flatten().and_then(|e| e.user.clone());
            let user = match (replay, &message.draft) {
                (Some(r), _) => r,
                (None, Some(draft)) => {
                    let count = characters(&draft.texts);
                    if count > MAX_CHARACTERS { return Err(too_long(count)); }
                    draft.message(&message.value, reword(draft.texts.clone()).await?).ok_or(RewriteStop::Refused)?
                }
                (None, None) => message.value.clone(),
            };
            size += serde_json::to_vec(&user).unwrap_or_default().len();
            if size > MAX_TRANSCRIPT {
                return Err(DoorFailure::invalid("The conversation is over 8 MiB as reworded."));
            }
            messages.push(user.clone());
            transcript.push(Entry { digest: message.digest, user: Some(user) });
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
                    .filter_map(|p| p.get("text")?.as_str())
                    .filter(|t| !t.trim().is_empty())
                    .collect();
                (!texts.is_empty()).then(|| texts.join("\n"))
            }
            _ => None,
        }
    }
}
fn too_long(characters: usize) -> DoorFailure {
    DoorFailure::new(StatusCode::PAYLOAD_TOO_LARGE, "input_too_long",
        format!("This message is {} characters long, over the limit of {} characters. Shorten it and try again.",
                grouped(characters), grouped(MAX_CHARACTERS)))
}
impl From<RewriteStop> for DoorFailure {
    fn from(stop: RewriteStop) -> Self {
        match stop {
            RewriteStop::TooLong(c) => too_long(c),
            RewriteStop::TimedOut => Self::new(StatusCode::GATEWAY_TIMEOUT, "rewrite_timed_out", "Rewording on this PC took too long, so nothing was sent."),
            RewriteStop::Refused => Self::new(StatusCode::BAD_GATEWAY, "rewrite_failed", "Rewording on this PC gave no usable text, so nothing was sent."),
            RewriteStop::Cancelled | RewriteStop::Stopped => cloak_stopped(),
        }
    }
}
pub(crate) fn with_messages(body: &[u8], messages: Vec<Value>) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut m)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    m.insert("messages".into(), Value::Array(messages));
    Ok(serde_json::to_vec(&m).unwrap_or_default())
}
pub(crate) fn outbound(body: &[u8], model: &str) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut m)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    m.insert("model".into(), Value::String(model.into()));
    m.insert("stream".into(), Value::Bool(false));
    m.remove("stream_options");
    Ok(serde_json::to_vec(&m).unwrap_or_default())
}
pub(crate) fn answer(completion: Vec<u8>, streaming: bool) -> Result<(&'static str, Vec<u8>), DoorFailure> {
    let Ok(Value::Object(mut chunk)) = serde_json::from_slice::<Value>(&completion) else {
        return Err(DoorFailure::invalid_upstream());
    };
    if !streaming { return Ok(("application/json", completion)); }
    let Some(Value::Array(choices)) = chunk.remove("choices") else { return Err(DoorFailure::invalid_upstream()); };
    let choices = choices.into_iter().map(|c| match c {
        Value::Object(choice) => Some(delta_choice(choice)),
        _ => None,
    }).collect::<Option<Vec<_>>>().ok_or_else(DoorFailure::invalid_upstream)?;
    chunk.insert("object".into(), json!("chat.completion.chunk"));
    chunk.insert("choices".into(), Value::Array(choices));
    let mut body = b"data: ".to_vec();
    body.extend(serde_json::to_vec(&chunk).map_err(|_| DoorFailure::invalid_upstream())?);
    body.extend_from_slice(b"\n\ndata: [DONE]\n\n");
    Ok(("text/event-stream", body))
}
fn delta_choice(mut choice: Map<String, Value>) -> Value {
    let mut delta = match choice.remove("message") {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if let Some(Value::Array(calls)) = delta.get_mut("tool_calls") && calls.iter().all(Value::is_object) {
        for (i, call) in calls.iter_mut().enumerate() {
            if let Value::Object(call) = call { call.entry("index").or_insert(json!(i)); }
        }
    }
    choice.insert("delta".into(), Value::Object(delta));
    Value::Object(choice)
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
        // >10,000-char messages are accepted by Asked::read (so non-rewording routes like Local/NEAR work).
        assert!(read_user(json!({"role": "user", "content": "\u{e9}".repeat(15_000)})).is_ok());
        let split = json!([{"type": "text", "text": "a".repeat(6_000)}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}, {"type": "text", "text": "b".repeat(4_001)}]);
        assert!(read_user(json!({"role": "user", "content": split})).is_ok());
    }
    #[tokio::test]
    async fn memory_rewrite_refuses_messages_over_10000_chars() {
        let reword: Reworder = std::sync::Arc::new(|t| Box::pin(async move { Ok(t) }));
        for content in [
            json!("\u{e9}".repeat(10_001)),
            json!([{"type": "text", "text": "a".repeat(6_000)}, {"type": "text", "text": "b".repeat(4_001)}]),
        ] {
            let asked = read_user(json!({"role": "user", "content": content})).unwrap();
            let err = Memory::default().rewrite(&asked, &reword).await.unwrap_err();
            assert_eq!((err.status, err.code), (StatusCode::PAYLOAD_TOO_LARGE, "input_too_long"));
        }
    }
    #[test]
    fn user_content_the_mac_sends_is_read() {
        let parts = json!([
            {"type": "text", "text": "Describe these."},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            {"type": "file", "file": {"file_data": "data:application/pdf;base64,AAAA", "filename": "a.pdf"}},
            {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}},
        ]);
        for content in [json!(null), json!("\u{e9}".repeat(10_000)), json!(" ".repeat(20_000)), parts] {
            assert!(read_user(json!({"role": "user", "content": content})).is_ok());
        }
    }
}
