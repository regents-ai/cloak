use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::DoorFailure;

/// Translated Anthropic `/v1/messages` request ready for OpenAI `/v1/chat/completions`.
#[derive(Debug, Clone)]
pub struct TranslatedAnthropic {
    pub openai_bytes: Vec<u8>,
    pub requested_model: String,
    pub streaming: bool,
}

/// Anthropic Messages API compatibility layer matching `Anthropic.swift` 1:1.
pub struct AnthropicBridge;

impl AnthropicBridge {
    /// Translates an Anthropic `POST /v1/messages` JSON body into an OpenAI
    /// `/v1/chat/completions` JSON payload.
    pub fn translate_request(bytes: &[u8]) -> Result<TranslatedAnthropic, DoorFailure> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DoorFailure::invalid("The body must be a JSON object."))?;
        let root: Map<String, Value> = match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(obj)) => obj,
            _ => return Err(DoorFailure::invalid("The body must be a JSON object.")),
        };

        let model = root
            .get("model")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty() && m.len() <= 256)
            .ok_or_else(|| DoorFailure::invalid("model is required."))?
            .to_string();

        let raw_messages = root
            .get("messages")
            .and_then(Value::as_array)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| DoorFailure::invalid("messages must be a nonempty array."))?;

        let streaming = match root.get("stream") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(DoorFailure::invalid("stream must be a boolean.")),
        };

        let mut openai_messages: Vec<Value> = Vec::new();

        if let Some(system) = root.get("system") {
            let system_text = extract_system_text(system)?;
            if !system_text.trim().is_empty() {
                openai_messages.push(json!({"role": "system", "content": system_text}));
            }
        }

        for raw in raw_messages {
            let Some(msg_obj) = raw.as_object() else {
                return Err(DoorFailure::invalid("Each Anthropic message needs a role."));
            };
            let role = msg_obj
                .get("role")
                .and_then(Value::as_str)
                .filter(|r| !r.is_empty())
                .ok_or_else(|| DoorFailure::invalid("Each Anthropic message needs a role."))?;

            match role {
                "user" => {
                    openai_messages.extend(translate_user_message(msg_obj.get("content"))?);
                }
                "assistant" => {
                    openai_messages.push(translate_assistant_message(msg_obj.get("content"))?);
                }
                "system" | "developer" => {
                    if let Some(content) = msg_obj.get("content") {
                        let text = extract_system_text(content)?;
                        if !text.trim().is_empty() {
                            openai_messages.push(json!({"role": role, "content": text}));
                        }
                    }
                }
                other => {
                    return Err(DoorFailure::invalid(format!(
                        "Unsupported Anthropic message role: {other}."
                    )));
                }
            }
        }

        if openai_messages.is_empty() {
            return Err(DoorFailure::invalid(
                "messages must contain at least one message.",
            ));
        }

        let mut payload = Map::new();
        payload.insert("model".to_string(), Value::String(model.clone()));
        payload.insert("messages".to_string(), Value::Array(openai_messages));
        payload.insert("stream".to_string(), Value::Bool(streaming));

        for key in ["max_tokens", "temperature", "top_p", "top_k"] {
            if let Some(v) = root.get(key) {
                payload.insert(key.to_string(), v.clone());
            }
        }
        if let Some(Value::Array(stops)) = root.get("stop_sequences")
            && !stops.is_empty()
        {
            payload.insert("stop".to_string(), Value::Array(stops.clone()));
        }
        if let Some(Value::Array(raw_tools)) = root.get("tools")
            && !raw_tools.is_empty()
        {
            let openai_tools = translate_tools(raw_tools);
            if !openai_tools.is_empty() {
                payload.insert("tools".to_string(), Value::Array(openai_tools));
            }
        }
        if let Some(Value::Object(raw_choice)) = root.get("tool_choice")
            && let Some(choice) = translate_tool_choice(raw_choice)
        {
            payload.insert("tool_choice".to_string(), choice);
        }

        let openai_bytes = serde_json::to_vec(&Value::Object(payload))
            .map_err(|_| DoorFailure::invalid("Could not encode translated request."))?;
        Ok(TranslatedAnthropic {
            openai_bytes,
            requested_model: model,
            streaming,
        })
    }

    /// Strictly local token count estimate for `POST /v1/messages/count_tokens`.
    /// Zero network calls.
    pub fn count_tokens(bytes: &[u8]) -> Result<u64, DoorFailure> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DoorFailure::invalid("The body must be a JSON object with messages."))?;
        let root: Map<String, Value> = match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(obj)) if obj.get("messages").is_some_and(Value::is_array) => obj,
            _ => {
                return Err(DoorFailure::invalid(
                    "The body must be a JSON object with messages.",
                ));
            }
        };

        let mut chars = 0u64;
        for key in ["system", "messages", "tools"] {
            if let Some(val) = root.get(key) {
                chars = chars.saturating_add(measure_json_chars(val));
            }
        }
        Ok(((chars.saturating_add(3)) / 4).max(1))
    }

    /// Translates an OpenAI Chat Completion JSON response into an Anthropic Messages
    /// JSON response or SSE event stream. Returns `(content_type, body_bytes)`.
    pub fn translate_response(
        completion: &[u8],
        requested_model: &str,
        streaming: bool,
    ) -> Result<(&'static str, Vec<u8>), DoorFailure> {
        let root = serde_json::from_slice::<Value>(completion)
            .map_err(|_| DoorFailure::invalid_upstream())?;
        let first = root
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .ok_or_else(DoorFailure::invalid_upstream)?;
        let message = first
            .get("message")
            .and_then(Value::as_object)
            .ok_or_else(DoorFailure::invalid_upstream)?;

        let raw_id = root
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let message_id = if raw_id.starts_with("msg_") {
            raw_id
        } else {
            format!("msg_{}", raw_id.replace("chatcmpl-", ""))
        };

        let mut blocks: Vec<Value> = Vec::new();
        if let Some(content) = message.get("content") {
            if let Some(text) = content.as_str() {
                if !text.is_empty() {
                    blocks.push(json!({"type": "text", "text": text}));
                }
            } else if let Some(parts) = content.as_array() {
                let joined: String = parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect();
                if !joined.is_empty() {
                    blocks.push(json!({"type": "text", "text": joined}));
                }
            }
        }

        let mut has_tool_use = false;
        if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
            for (idx, call) in tool_calls.iter().enumerate() {
                let Some(fn_obj) = call.get("function").and_then(Value::as_object) else {
                    continue;
                };
                let Some(name) = fn_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let call_id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        let short = &Uuid::new_v4().simple().to_string()[..8];
                        format!("toolu_{idx}_{short}")
                    });
                let args_str = fn_obj
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                let parsed_input = match serde_json::from_str::<Value>(args_str) {
                    Ok(v @ Value::Object(_)) => v,
                    _ => json!({}),
                };
                blocks.push(json!({
                    "type": "tool_use",
                    "id": call_id,
                    "name": name,
                    "input": parsed_input,
                }));
                has_tool_use = true;
            }
        }

        if blocks.is_empty() {
            blocks.push(json!({"type": "text", "text": ""}));
        }

        let finish_reason = first.get("finish_reason").and_then(Value::as_str);
        let stop_reason = match finish_reason {
            Some("tool_calls" | "function_call") => "tool_use",
            Some("length") => "max_tokens",
            _ => {
                if has_tool_use {
                    "tool_use"
                } else {
                    "end_turn"
                }
            }
        };

        let usage = root.get("usage").and_then(Value::as_object);
        let input_tokens = usage
            .and_then(|u| u.get("prompt_tokens").or_else(|| u.get("input_tokens")))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output_tokens = usage
            .and_then(|u| u.get("completion_tokens").or_else(|| u.get("output_tokens")))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        if !streaming {
            let response = json!({
                "id": message_id,
                "type": "message",
                "role": "assistant",
                "model": requested_model,
                "content": blocks,
                "stop_reason": stop_reason,
                "stop_sequence": null,
                "usage": {
                    "input_tokens": input_tokens,
                    "output_tokens": output_tokens,
                }
            });
            let data = serde_json::to_vec(&response).map_err(|_| DoorFailure::invalid_upstream())?;
            return Ok(("application/json", data));
        }

        // Anthropic Server-Sent Events sequence.
        let mut sse = Vec::new();
        let emit = |buf: &mut Vec<u8>, event: &str, payload: Value| -> Result<(), DoorFailure> {
            let data = serde_json::to_vec(&payload).map_err(|_| DoorFailure::invalid_upstream())?;
            buf.extend_from_slice(format!("event: {event}\ndata: ").as_bytes());
            buf.extend_from_slice(&data);
            buf.extend_from_slice(b"\n\n");
            Ok(())
        };

        emit(
            &mut sse,
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": message_id,
                    "type": "message",
                    "role": "assistant",
                    "content": [],
                    "model": requested_model,
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": {
                        "input_tokens": input_tokens,
                        "output_tokens": 0,
                    }
                }
            }),
        )?;

        for (index, block) in blocks.iter().enumerate() {
            let block_type = block.get("type").and_then(Value::as_str).unwrap_or("text");
            if block_type == "tool_use"
                && let (Some(id), Some(name)) = (
                    block.get("id").and_then(Value::as_str),
                    block.get("name").and_then(Value::as_str),
                )
            {
                emit(
                    &mut sse,
                    "content_block_start",
                    json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": {}
                        }
                    }),
                )?;
                let input_json = block
                    .get("input")
                    .and_then(|v| serde_json::to_string(v).ok())
                    .unwrap_or_else(|| "{}".to_string());
                if !input_json.is_empty() {
                    emit(
                        &mut sse,
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {
                                "type": "input_json_delta",
                                "partial_json": input_json,
                            }
                        }),
                    )?;
                }
                emit(
                    &mut sse,
                    "content_block_stop",
                    json!({"type": "content_block_stop", "index": index}),
                )?;
            } else {
                let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                emit(
                    &mut sse,
                    "content_block_start",
                    json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": { "type": "text", "text": "" }
                    }),
                )?;
                if !text.is_empty() {
                    emit(
                        &mut sse,
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {
                                "type": "text_delta",
                                "text": text,
                            }
                        }),
                    )?;
                }
                emit(
                    &mut sse,
                    "content_block_stop",
                    json!({"type": "content_block_stop", "index": index}),
                )?;
            }
        }

        emit(
            &mut sse,
            "message_delta",
            json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": stop_reason,
                    "stop_sequence": null,
                },
                "usage": {
                    "output_tokens": output_tokens,
                }
            }),
        )?;
        emit(&mut sse, "message_stop", json!({"type": "message_stop"}))?;

        Ok(("text/event-stream", sse))
    }
}

fn extract_system_text(raw: &Value) -> Result<String, DoorFailure> {
    if let Some(s) = raw.as_str() {
        return Ok(s.to_string());
    }
    if let Some(blocks) = raw.as_array() {
        let mut texts = Vec::new();
        for block in blocks {
            let Some(obj) = block.as_object() else {
                return Err(DoorFailure::invalid(
                    "Each system block must include a type.",
                ));
            };
            let Some(ty) = obj.get("type").and_then(Value::as_str) else {
                return Err(DoorFailure::invalid(
                    "Each system block must include a type.",
                ));
            };
            if ty == "text"
                && let Some(t) = obj.get("text").and_then(Value::as_str)
                && !t.trim().is_empty()
            {
                texts.push(t);
            }
        }
        return Ok(texts.join("\n\n"));
    }
    Err(DoorFailure::invalid(
        "system must be a string or an array of text blocks.",
    ))
}

fn translate_user_message(raw_content: Option<&Value>) -> Result<Vec<Value>, DoorFailure> {
    let Some(content) = raw_content else {
        return Err(DoorFailure::invalid(
            "Each user message content must be a string or an array of content blocks.",
        ));
    };
    if let Some(text) = content.as_str() {
        return Ok(vec![json!({"role": "user", "content": text})]);
    }
    let Some(blocks) = content.as_array() else {
        return Err(DoorFailure::invalid(
            "Each user message content must be a string or an array of content blocks.",
        ));
    };

    let mut tool_messages = Vec::new();
    let mut system_reminders = Vec::new();
    let mut user_parts = Vec::new();

    for block in blocks {
        let Some(obj) = block.as_object() else {
            return Err(DoorFailure::invalid(
                "Each content block must include a type.",
            ));
        };
        let Some(ty) = obj.get("type").and_then(Value::as_str) else {
            return Err(DoorFailure::invalid(
                "Each content block must include a type.",
            ));
        };
        match ty {
            "text" => {
                let text = obj
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| DoorFailure::invalid("Each text block must include text."))?;
                let trimmed = text.trim();
                if trimmed.starts_with("<system-reminder>")
                    && trimmed.ends_with("</system-reminder>")
                {
                    system_reminders.push(trimmed.to_string());
                } else {
                    user_parts.push(json!({"type": "text", "text": text}));
                }
            }
            "image" => {
                let source = obj.get("source").and_then(Value::as_object);
                let ok_source = source.and_then(|s| {
                    let s_type = s.get("type")?.as_str()?;
                    let media_type = s.get("media_type")?.as_str()?;
                    let data = s.get("data")?.as_str()?;
                    if s_type == "base64" && !media_type.is_empty() && !data.is_empty() {
                        Some(format!("data:{media_type};base64,{data}"))
                    } else {
                        None
                    }
                });
                let data_uri = ok_source.ok_or_else(|| {
                    DoorFailure::invalid(
                        "Send each image in the request as base64. Cloak sends no remote URLs.",
                    )
                })?;
                user_parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": data_uri }
                }));
            }
            "tool_result" => {
                let tool_use_id = obj
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        DoorFailure::invalid("Each tool_result block requires tool_use_id.")
                    })?;
                let content_text = flatten_tool_result_content(obj.get("content"));
                tool_messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_use_id,
                    "content": content_text,
                }));
            }
            _ => {
                if let Some(text) = obj.get("text").and_then(Value::as_str)
                    && !text.trim().is_empty()
                {
                    user_parts.push(json!({"type": "text", "text": text}));
                }
            }
        }
    }

    let mut result = tool_messages;
    if !system_reminders.is_empty() {
        result.push(json!({"role": "system", "content": system_reminders.join("\n\n")}));
    }
    if !user_parts.is_empty() {
        if user_parts.len() == 1
            && user_parts[0].get("type").and_then(Value::as_str) == Some("text")
            && let Some(single) = user_parts[0].get("text").and_then(Value::as_str)
        {
            result.push(json!({"role": "user", "content": single}));
        } else {
            result.push(json!({"role": "user", "content": user_parts}));
        }
    }
    Ok(result)
}

fn translate_assistant_message(raw_content: Option<&Value>) -> Result<Value, DoorFailure> {
    let Some(content) = raw_content else {
        return Ok(json!({"role": "assistant", "content": ""}));
    };
    if let Some(text) = content.as_str() {
        return Ok(json!({"role": "assistant", "content": text}));
    }
    let Some(blocks) = content.as_array() else {
        return Ok(json!({"role": "assistant", "content": ""}));
    };

    let mut texts = Vec::new();
    let mut tool_calls = Vec::new();

    for block in blocks {
        let Some(obj) = block.as_object() else {
            continue;
        };
        let Some(ty) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        match ty {
            "text" => {
                if let Some(t) = obj.get("text").and_then(Value::as_str) {
                    texts.push(t);
                }
            }
            "tool_use" => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        DoorFailure::invalid("Each tool_use block requires id and name.")
                    })?;
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        DoorFailure::invalid("Each tool_use block requires id and name.")
                    })?;
                let args_json = obj
                    .get("input")
                    .and_then(|v| serde_json::to_string(v).ok())
                    .unwrap_or_else(|| "{}".to_string());
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": args_json,
                    }
                }));
            }
            _ => {}
        }
    }

    let mut msg = Map::new();
    msg.insert("role".to_string(), Value::String("assistant".to_string()));
    if texts.is_empty() {
        msg.insert(
            "content".to_string(),
            if tool_calls.is_empty() {
                Value::String(String::new())
            } else {
                Value::Null
            },
        );
    } else {
        msg.insert("content".to_string(), Value::String(texts.join("\n")));
    }
    if !tool_calls.is_empty() {
        msg.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }
    Ok(Value::Object(msg))
}

fn flatten_tool_result_content(raw: Option<&Value>) -> String {
    let Some(val) = raw else {
        return String::new();
    };
    if let Some(text) = val.as_str() {
        return text.to_string();
    }
    if let Some(blocks) = val.as_array() {
        let parts: Vec<&str> = blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect();
        return parts.join("\n");
    }
    String::new()
}

fn translate_tools(raw_tools: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for tool in raw_tools {
        let Some(obj) = tool.as_object() else {
            continue;
        };
        let Some(name) = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut func = Map::new();
        func.insert("name".to_string(), Value::String(name.to_string()));
        func.insert(
            "parameters".to_string(),
            obj.get("input_schema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
        );
        if let Some(desc) = obj
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            func.insert("description".to_string(), Value::String(desc.to_string()));
        }
        out.push(json!({"type": "function", "function": Value::Object(func)}));
    }
    out
}

fn translate_tool_choice(raw: &Map<String, Value>) -> Option<Value> {
    match raw.get("type").and_then(Value::as_str)? {
        "auto" => Some(json!("auto")),
        "any" => Some(json!("required")),
        "none" => Some(json!("none")),
        "tool" => {
            let name = raw
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?;
            Some(json!({"type": "function", "function": {"name": name}}))
        }
        _ => None,
    }
}

fn measure_json_chars(value: &Value) -> u64 {
    match value {
        Value::String(s) => s.chars().count() as u64,
        Value::Array(arr) => arr.iter().map(measure_json_chars).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| k.chars().count() as u64 + measure_json_chars(v))
            .sum(),
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_anthropic_request_and_response_both_json_and_sse() {
        let req = json!({
            "model": "claude-sonnet-4-6",
            "max_tokens": 256,
            "system": "Be concise.",
            "messages": [
                {
                    "role": "assistant",
                    "content": [{"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "README.md"}}]
                },
                {
                    "role": "user",
                    "content": [
                        {"type": "tool_result", "tool_use_id": "toolu_1", "content": "Hello world"},
                        {"type": "text", "text": "Summarize."}
                    ]
                }
            ]
        });
        let translated =
            AnthropicBridge::translate_request(&serde_json::to_vec(&req).unwrap()).unwrap();
        assert_eq!(translated.requested_model, "claude-sonnet-4-6");
        assert!(!translated.streaming);

        let openai: Value = serde_json::from_slice(&translated.openai_bytes).unwrap();
        assert_eq!(openai["messages"][0]["role"], "system");
        assert_eq!(openai["messages"][1]["role"], "assistant");
        assert_eq!(openai["messages"][2]["role"], "tool");
        assert_eq!(openai["messages"][3]["role"], "user");

        // Token count
        let tokens = AnthropicBridge::count_tokens(&serde_json::to_vec(&req).unwrap()).unwrap();
        assert!(tokens >= 10);

        // OpenAI completion -> Anthropic JSON and SSE
        let completion = serde_json::to_vec(&json!({
            "id": "chatcmpl-123",
            "choices": [{
                "finish_reason": "stop",
                "message": { "role": "assistant", "content": "Summary done." }
            }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 4 }
        }))
        .unwrap();

        let (ct, body) =
            AnthropicBridge::translate_response(&completion, "claude-sonnet-4-6", false).unwrap();
        assert_eq!(ct, "application/json");
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["type"], "message");
        assert_eq!(parsed["id"], "msg_123");
        assert_eq!(parsed["content"][0]["text"], "Summary done.");
        assert_eq!(parsed["stop_reason"], "end_turn");

        let (sse_ct, sse_body) =
            AnthropicBridge::translate_response(&completion, "claude-sonnet-4-6", true).unwrap();
        assert_eq!(sse_ct, "text/event-stream");
        let sse_str = String::from_utf8(sse_body).unwrap();
        assert!(sse_str.contains("event: message_start"));
        assert!(sse_str.contains("event: content_block_delta"));
        assert!(sse_str.contains("Summary done."));
        assert!(sse_str.contains("event: message_stop"));
    }

    #[test]
    fn rejects_remote_image_urls_fail_closed() {
        let req = json!({
            "model": "claude-sonnet-4-6",
            "messages": [{
                "role": "user",
                "content": [{
                    "type": "image",
                    "source": {"type": "url", "url": "https://evil.example/a.png"}
                }]
            }]
        });
        let err = AnthropicBridge::translate_request(&serde_json::to_vec(&req).unwrap()).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
    }
}
