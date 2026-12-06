//! A chat request as the door takes it, checked as the Mac's `Asked.read`
//! checks it (`CloakDoor/Asked.swift:73`), the body that goes to the
//! provider (`Asked.body`, `:163`), and the answer as the app asked for it
//! (`Asked.answer`, `:281`).

use axum::http::StatusCode;
use serde_json::{Map, Value, json};

use crate::error::DoorFailure;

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
/// The most characters of text in one user message (decision 6, `Rewrite.maxCharacters`).
const MAX_CHARACTERS: usize = 10_000;

/// What the door reads from a chat request.
pub(crate) struct Asked {
    pub model: String,
    /// The app asked for server-sent events.
    pub streaming: bool,
}

impl Asked {
    pub fn read(bytes: &[u8]) -> Result<Self, DoorFailure> {
        let Ok(Value::Object(values)) = serde_json::from_slice::<Value>(bytes) else {
            return Err(DoorFailure::invalid("The body must be a JSON object."));
        };
        let model = match values.get("model") {
            Some(Value::String(model)) if !model.trim().is_empty() && model.len() <= 256 => {
                model.clone()
            }
            _ => return Err(DoorFailure::invalid("model is required.")),
        };
        let messages = match values.get("messages") {
            Some(Value::Array(items)) if !items.is_empty() => items,
            _ => return Err(DoorFailure::invalid("messages must be a nonempty array.")),
        };
        if messages.len() > MAX_MESSAGES {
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
        for message in messages {
            let role = message
                .get("role")
                .and_then(Value::as_str)
                .filter(|role| !role.is_empty())
                .ok_or_else(|| DoorFailure::invalid("Each message needs a role."))?;
            if !ROLES.contains(&role) {
                return Err(DoorFailure::invalid(format!(
                    "The role {role} is not one the provider takes."
                )));
            }
            if role == "user" {
                select(message)?;
            }
        }
        Ok(Self { model, streaming })
    }
}

/// The Mac's `Asked.select` (`CloakDoor/Asked.swift:113`) on one user
/// message: its content is text or a list of parts; each part is text, an
/// image or a file carried in the request itself, or audio; and its texts
/// hold at most 10,000 characters, counted as Unicode scalars.
fn select(message: &Value) -> Result<(), DoorFailure> {
    let texts = match message.get("content") {
        Some(Value::String(text)) => vec![text],
        Some(Value::Null) => return Ok(()),
        Some(Value::Array(parts)) => {
            let mut texts = Vec::new();
            for part in parts {
                let Value::Object(part) = part else {
                    return Err(DoorFailure::invalid(
                        "Each part of a message must be an object.",
                    ));
                };
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => match part.get("text") {
                        Some(Value::String(text)) => texts.push(text),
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
            texts
        }
        _ => {
            return Err(DoorFailure::invalid(
                "Each user message needs its content: text, or a list of parts.",
            ));
        }
    };
    let characters: usize = texts
        .iter()
        .filter(|text| !text.trim().is_empty())
        .map(|text| text.chars().count())
        .sum();
    if characters > MAX_CHARACTERS {
        return Err(too_long(characters));
    }
    Ok(())
}

/// The daemon's words for a message over decision 6's cap (`Failure.tooLong`).
fn too_long(characters: usize) -> DoorFailure {
    let digits = characters.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    DoorFailure::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "input_too_long",
        format!(
            "This message is {grouped} characters long, over the limit of 10,000 characters. Shorten it and try again."
        ),
    )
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
