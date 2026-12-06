//! A chat request as the door takes it, checked as the Mac's `Asked.read`
//! checks it (`CloakDoor/Asked.swift:73`), its messages reworded as the Mac's
//! `Memory.rewrite` rewords them (`:244`), the body that goes to the provider
//! (`Asked.body`, `:163`), and the answer as the app asked for it
//! (`Asked.answer`, `:281`).
//!
//! On a provider that rewords, every message whose role is "user" is reworded,
//! or replayed as reworded before; none is sent as written. Its text is a
//! string content, or each of its non-blank text parts; its image, audio and
//! file parts, and a message with no text, go as they are. Every other
//! message, system, developer, assistant and tool, goes as the app sent it.

use axum::http::StatusCode;
use cloak_core::sha256;
use serde_json::{Map, Value, json};

use crate::cloud::cloak_stopped;
use crate::error::DoorFailure;
use crate::rewrite::{MAX_CHARACTERS, RewriteStop, characters, grouped};
use crate::sender::fresh_64_hex_identity;
use crate::server::Reworder;

/// The roles the provider takes (`Asked.roles`).
const ROLES: [&str; 6] = [
    "system",
    "developer",
    "user",
    "assistant",
    "tool",
    "function",
];
/// The most messages in one request (`Asked.maxMessages`).
const MAX_MESSAGES: usize = 4096;
/// The most a conversation's user messages may come to as reworded (`Asked.maxTranscript`).
const MAX_TRANSCRIPT: usize = 8 << 20;

/// What the door reads from a chat request.
pub(crate) struct Asked {
    pub model: String,
    /// The app asked for server-sent events.
    pub streaming: bool,
    messages: Vec<Message>,
}

/// One message of a request (`Asked.Message`).
struct Message {
    value: Value,
    /// SHA-256 of the message as it is written back.
    digest: [u8; 32],
    user: bool,
    /// A user message's texts; `None` when it has none, or is not a user's.
    draft: Option<Draft>,
}

/// One user message's texts to reword (`Asked.Draft`).
struct Draft {
    /// Where the texts are among the content's parts; `None` when the content is one string.
    indices: Option<Vec<usize>>,
    texts: Vec<String>,
}

impl Asked {
    pub fn read(bytes: &[u8]) -> Result<Self, DoorFailure> {
        let Ok(Value::Object(mut values)) = serde_json::from_slice::<Value>(bytes) else {
            return Err(DoorFailure::invalid("The body must be a JSON object."));
        };
        let model = match values.get("model") {
            Some(Value::String(model)) if !model.trim().is_empty() && model.len() <= 256 => {
                model.clone()
            }
            _ => return Err(DoorFailure::invalid("model is required.")),
        };
        let items = match values.remove("messages") {
            Some(Value::Array(items)) if !items.is_empty() => items,
            _ => return Err(DoorFailure::invalid("messages must be a nonempty array.")),
        };
        if items.len() > MAX_MESSAGES {
            return Err(DoorFailure::invalid(
                "At most 4,096 messages go in one request.",
            ));
        }
        let streaming = match values.get("stream") {
            None => false,
            Some(Value::Bool(stream)) => *stream,
            Some(_) => return Err(DoorFailure::invalid("stream must be a boolean.")),
        };
        match values.get("n") {
            None | Some(Value::Null) => {}
            Some(Value::Number(n)) if n.as_u64() == Some(1) => {}
            Some(_) => {
                return Err(DoorFailure::invalid(
                    "Cloak gives one answer per request. Leave n out, or set it to 1.",
                ));
            }
        }
        if values.get("store") == Some(&Value::Bool(true)) {
            return Err(DoorFailure::invalid(
                "Cloak stores nothing with the provider. Leave store out.",
            ));
        }
        let messages = items
            .into_iter()
            .map(|value| {
                let role = value
                    .get("role")
                    .and_then(Value::as_str)
                    .filter(|role| !role.is_empty())
                    .ok_or_else(|| DoorFailure::invalid("Each message needs a role."))?;
                if !ROLES.contains(&role) {
                    return Err(DoorFailure::invalid(format!(
                        "The role {role} is not one the provider takes."
                    )));
                }
                let user = role == "user";
                let draft = if user { select(&value)? } else { None };
                let digest = sha256(&serde_json::to_vec(&value).unwrap_or_default());
                Ok(Message {
                    value,
                    digest,
                    user,
                    draft,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            model,
            streaming,
            messages,
        })
    }

    /// The user messages with text to reword.
    pub fn drafts(&self) -> usize {
        self.messages.iter().filter(|message| message.draft.is_some()).count()
    }
}

/// The Mac's `Asked.select` (`CloakDoor/Asked.swift:113`) on one user
/// message: its content is text or a list of parts; each part is text, an
/// image or a file carried in the request itself, or audio; and its texts
/// hold at most 10,000 characters, counted as Unicode scalars. Its non-blank
/// texts, or `None` when it has none.
fn select(message: &Value) -> Result<Option<Draft>, DoorFailure> {
    let draft = match message.get("content") {
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
        Some(Value::String(text)) => Draft {
            indices: None,
            texts: vec![text.clone()],
        },
        Some(Value::Null) => return Ok(None),
        Some(Value::Array(parts)) => {
            let (mut indices, mut texts) = (Vec::new(), Vec::new());
            for (index, part) in parts.iter().enumerate() {
                let Value::Object(part) = part else {
                    return Err(DoorFailure::invalid(
                        "Each part of a message must be an object.",
                    ));
                };
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => match part.get("text") {
                        Some(Value::String(text)) if text.trim().is_empty() => {}
                        Some(Value::String(text)) => {
                            indices.push(index);
                            texts.push(text.clone());
                        }
                        _ => return Err(DoorFailure::invalid("Each text part needs its text.")),
                    },
                    Some("image_url") => {
                        let url = part.get("image_url").and_then(|image| image.get("url"));
                        if !url
                            .and_then(Value::as_str)
                            .is_some_and(|url| url.starts_with("data:"))
                        {
                            return Err(DoorFailure::invalid(
                                "Send each image in the request, as a data: URL. Cloak sends no links.",
                            ));
                        }
                    }
                    Some("file") => {
                        let carried = part.get("file").and_then(Value::as_object).is_some_and(
                            |file| {
                                file.get("file_data").is_some_and(Value::is_string)
                                    && !file.contains_key("file_id")
                            },
                        );
                        if !carried {
                            return Err(DoorFailure::invalid(
                                "Send each file in the request, as file_data. Cloak sends no stored files.",
                            ));
                        }
                    }
                    Some("input_audio") => {}
                    _ => {
                        return Err(DoorFailure::invalid(
                            "Each part must be text, an image, audio or a file. Others can't be reworded, so nothing was sent.",
                        ));
                    }
                }
            }
            if texts.is_empty() {
                return Ok(None);
            }
            Draft {
                indices: Some(indices),
                texts,
            }
        }
        _ => {
            return Err(DoorFailure::invalid(
                "Each user message needs its content: text, or a list of parts.",
            ));
        }
    };
    let count = characters(&draft.texts);
    if count > MAX_CHARACTERS {
        return Err(too_long(count));
    }
    Ok(Some(draft))
}

impl Draft {
    /// `message` with each of these texts in its place reworded, everything else as written
    /// (`Draft.message`); `None` unless there is one reworded text for each text.
    fn message(&self, message: &Value, reworded: Vec<String>) -> Option<Value> {
        if reworded.len() != self.texts.len() {
            return None;
        }
        let mut message = message.clone();
        let content = message.get_mut("content")?;
        match &self.indices {
            None => *content = Value::String(reworded.into_iter().next()?),
            Some(indices) => {
                for (&index, text) in indices.iter().zip(reworded) {
                    *content.get_mut(index)?.get_mut("text")? = Value::String(text);
                }
            }
        }
        Some(message)
    }
}

/// What the door remembers of one app's, or one agent conversation's, last request, in
/// memory only (`Memory`): the conversation's Tor identity, each message's digest, and each
/// user message as it was sent, reworded. No message as written is kept.
#[derive(Default)]
pub(crate) struct Memory {
    /// `None` before the first request, and after a rotate.
    identity: Option<String>,
    transcript: Vec<Entry>,
}

struct Entry {
    digest: [u8; 32],
    /// The user message as sent; `None` for any other.
    user: Option<Value>,
}

impl Memory {
    /// `Memory.identity(for:)`, then `Memory.rewrite`: when the last request's messages begin
    /// this one, the last Tor identity, and each user message replayed as reworded before;
    /// else a new identity, and each user message reworded through `reword`, one call per
    /// message; every other message as written. Returns the identity and the messages to
    /// send; both identity and transcript are kept only once every message is done. The
    /// transcript's digests are the Mac's `digests`.
    pub async fn rewrite(
        &mut self,
        asked: &Asked,
        reword: &Reworder,
    ) -> Result<(String, Vec<Value>), DoorFailure> {
        let continues = self.transcript.len() <= asked.messages.len()
            && self
                .transcript
                .iter()
                .zip(&asked.messages)
                .all(|(entry, message)| entry.digest == message.digest);
        let identity = match &self.identity {
            Some(identity) if continues => identity.clone(),
            // 32 random bytes, as hex, as Chat's conversations have.
            _ => fresh_64_hex_identity(),
        };
        let (mut messages, mut transcript, mut size) = (Vec::new(), Vec::new(), 0);
        for (index, message) in asked.messages.iter().enumerate() {
            if !message.user {
                messages.push(message.value.clone());
                transcript.push(Entry {
                    digest: message.digest,
                    user: None,
                });
                continue;
            }
            let replay = continues
                .then(|| self.transcript.get(index))
                .flatten()
                .and_then(|entry| entry.user.clone());
            let user = match (replay, &message.draft) {
                (Some(replay), _) => replay,
                (None, Some(draft)) => {
                    let reworded = reword(draft.texts.clone()).await?;
                    draft
                        .message(&message.value, reworded)
                        .ok_or(RewriteStop::Refused)?
                }
                // No text to reword: an empty message, or images, audio and files only.
                (None, None) => message.value.clone(),
            };
            size += serde_json::to_vec(&user).unwrap_or_default().len();
            if size > MAX_TRANSCRIPT {
                return Err(DoorFailure::invalid(
                    "The conversation is over 8 MiB as reworded.",
                ));
            }
            messages.push(user.clone());
            transcript.push(Entry {
                digest: message.digest,
                user: Some(user),
            });
        }
        self.identity = Some(identity.clone());
        self.transcript = transcript;
        Ok((identity, messages))
    }

    /// `Memory.rotateIdentity`: the next request goes on a fresh Tor circuit, its turns
    /// replayed as reworded before.
    pub fn rotate_identity(&mut self) {
        self.identity = None;
    }

    /// The last user message as it was sent (`Door.reworded(for:)`, `Door.text(ofUser:)`): its
    /// content when that is text, or its non-blank text parts on lines of their own; `None`
    /// when there is none, or it has no text.
    pub fn reworded(&self) -> Option<String> {
        let user = self.transcript.iter().rev().find_map(|entry| entry.user.as_ref())?;
        match user.get("content")? {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => {
                let texts: Vec<&str> = parts
                    .iter()
                    .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|part| part.get("text")?.as_str())
                    .filter(|text| !text.trim().is_empty())
                    .collect();
                (!texts.is_empty()).then(|| texts.join("\n"))
            }
            _ => None,
        }
    }
}

/// The daemon's words for a message over decision 6's cap (`Failure.tooLong`).
fn too_long(characters: usize) -> DoorFailure {
    DoorFailure::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "input_too_long",
        format!(
            "This message is {} characters long, over the limit of {} characters. Shorten it and try again.",
            grouped(characters),
            grouped(MAX_CHARACTERS)
        ),
    )
}

/// A rewrite that ended without reworded texts, so nothing was sent
/// (`Failure.init(_: RewriteStop)`, `CloakDoor/Failure.swift:60`).
impl From<RewriteStop> for DoorFailure {
    fn from(stop: RewriteStop) -> Self {
        match stop {
            RewriteStop::TooLong(characters) => too_long(characters),
            RewriteStop::TimedOut => Self::new(
                StatusCode::GATEWAY_TIMEOUT,
                "rewrite_timed_out",
                "Rewording on this PC took too long, so nothing was sent.",
            ),
            RewriteStop::Refused => Self::new(
                StatusCode::BAD_GATEWAY,
                "rewrite_failed",
                "Rewording on this PC gave no usable text, so nothing was sent.",
            ),
            RewriteStop::Cancelled | RewriteStop::Stopped => cloak_stopped(),
        }
    }
}

/// The request with `messages` in place of its own.
pub(crate) fn with_messages(body: &[u8], messages: Vec<Value>) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut members)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    members.insert("messages".to_string(), Value::Array(messages));
    Ok(serde_json::to_vec(&members).unwrap_or_default())
}

/// The body that goes to the provider: the request with the model Cloak
/// chose and `"stream": false`, without `stream_options`, which then has no
/// use. The door sends no request that streams (`Asked.body`).
pub(crate) fn outbound(body: &[u8], model: &str) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut members)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    members.insert("model".to_string(), Value::String(model.to_string()));
    members.insert("stream".to_string(), Value::Bool(false));
    members.remove("stream_options");
    Ok(serde_json::to_vec(&members).unwrap_or_default())
}

/// The provider's completion as the app asked for it: as it came, or as one
/// server-sent chunk and `[DONE]` (`Asked.answer`). Returns the content type
/// and the body.
pub(crate) fn answer(
    completion: Vec<u8>,
    streaming: bool,
) -> Result<(&'static str, Vec<u8>), DoorFailure> {
    let Ok(Value::Object(mut chunk)) = serde_json::from_slice::<Value>(&completion) else {
        return Err(DoorFailure::invalid_upstream());
    };
    if !streaming {
        return Ok(("application/json", completion));
    }
    let Some(Value::Array(choices)) = chunk.remove("choices") else {
        return Err(DoorFailure::invalid_upstream());
    };
    let choices = choices
        .into_iter()
        .map(|choice| match choice {
            Value::Object(choice) => Some(delta_choice(choice)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(DoorFailure::invalid_upstream)?;
    chunk.insert("object".to_string(), json!("chat.completion.chunk"));
    chunk.insert("choices".to_string(), Value::Array(choices));
    let mut body = b"data: ".to_vec();
    body.extend(serde_json::to_vec(&chunk).map_err(|_| DoorFailure::invalid_upstream())?);
    body.extend_from_slice(b"\n\ndata: [DONE]\n\n");
    Ok(("text/event-stream", body))
}

/// One choice with its `message` as the chunk's `delta`, each tool call
/// numbered by its place unless it has a number.
fn delta_choice(mut choice: Map<String, Value>) -> Value {
    let mut delta = match choice.remove("message") {
        Some(Value::Object(message)) => message,
        _ => Map::new(),
    };
    if let Some(Value::Array(calls)) = delta.get_mut("tool_calls")
        && calls.iter().all(Value::is_object)
    {
        for (index, call) in calls.iter_mut().enumerate() {
            if let Value::Object(call) = call {
                call.entry("index").or_insert(json!(index));
            }
        }
    }
    choice.insert("delta".to_string(), Value::Object(delta));
    Value::Object(choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_user(message: Value) -> Result<Asked, DoorFailure> {
        let body = json!({"model": "cloak-local", "messages": [message]});
        Asked::read(&serde_json::to_vec(&body).unwrap())
    }

    fn refusal(message: Value) -> (StatusCode, &'static str) {
        let failure = read_user(message).err().expect("the door refuses it");
        (failure.status, failure.code)
    }

    #[test]
    fn user_content_the_mac_would_not_send_is_refused() {
        let invalid = (StatusCode::BAD_REQUEST, "invalid_request_error");
        let too_long = (StatusCode::PAYLOAD_TOO_LARGE, "input_too_long");
        for content in [
            json!(42),
            json!({"text": "hello"}),
            json!(["hello"]),
            json!([{"type": "text"}]),
            json!([{"type": "text", "text": 7}]),
            json!([{"text": "a part with no type"}]),
            json!([{"type": "video_url", "video_url": {"url": "data:video/mp4;base64,AAAA"}}]),
            json!([{"type": "image_url", "image_url": {"url": "https://example.com/cat.png"}}]),
            json!([{"type": "image_url", "image_url": "data:image/png;base64,AAAA"}]),
            json!([{"type": "file", "file": {"file_id": "file-abc"}}]),
            json!([{"type": "file", "file": {"file_data": "data:application/pdf;base64,AAAA", "file_id": "file-abc"}}]),
        ] {
            assert_eq!(refusal(json!({"role": "user", "content": content})), invalid, "{content}");
        }
        assert_eq!(refusal(json!({"role": "user"})), invalid);

        // Counted as characters, not bytes, across every text part.
        assert_eq!(refusal(json!({"role": "user", "content": "\u{e9}".repeat(10_001)})), too_long);
        let split = json!([
            {"type": "text", "text": "a".repeat(6_000)},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            {"type": "text", "text": "b".repeat(4_001)},
        ]);
        assert_eq!(refusal(json!({"role": "user", "content": split})), too_long);
    }

    #[test]
    fn user_content_the_mac_sends_is_read() {
        let parts = json!([
            {"type": "text", "text": "Describe these."},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            {"type": "file", "file": {"file_data": "data:application/pdf;base64,AAAA", "filename": "a.pdf"}},
            {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}},
        ]);
        for content in [
            json!(null),
            json!("\u{e9}".repeat(10_000)),
            json!(" ".repeat(20_000)),
            parts,
        ] {
            assert!(read_user(json!({"role": "user", "content": content})).is_ok());
        }
    }
}
