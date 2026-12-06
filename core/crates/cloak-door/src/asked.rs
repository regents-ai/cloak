//! A chat request as the door takes it, checked as the Mac's `Asked.read`
//! checks it (`CloakDoor/Asked.swift:73`), the body that goes to the
//! provider (`Asked.body`, `:163`), and the answer as the app asked for it
//! (`Asked.answer`, `:281`).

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
        }
        Ok(Self { model, streaming })
    }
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
