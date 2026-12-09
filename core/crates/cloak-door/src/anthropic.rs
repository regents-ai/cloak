use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::DoorFailure;

#[derive(Debug, Clone)]
pub struct TranslatedAnthropic {
    pub openai_bytes: Vec<u8>,
    pub requested_model: String,
    pub streaming: bool,
}

/// Anthropic Messages API compatibility layer matching `Anthropic.swift` 1:1.
pub struct AnthropicBridge;

impl AnthropicBridge {
    pub fn translate_request(bytes: &[u8]) -> Result<TranslatedAnthropic, DoorFailure> {
        let bad_body = || DoorFailure::invalid("The body must be a JSON object.");
        let Value::Object(root) = std::str::from_utf8(bytes).ok().and_then(|s| serde_json::from_str::<Value>(s).ok()).ok_or_else(bad_body)? else { return Err(bad_body()); };
        let model = root.get("model").and_then(Value::as_str).filter(|m| !m.trim().is_empty() && m.len() <= 256).ok_or_else(|| DoorFailure::invalid("model is required."))?.to_string();
        let raw_messages = root.get("messages").and_then(Value::as_array).filter(|m| !m.is_empty()).ok_or_else(|| DoorFailure::invalid("messages must be a nonempty array."))?;
        let streaming = match root.get("stream") { None => false, Some(Value::Bool(b)) => *b, Some(_) => return Err(DoorFailure::invalid("stream must be a boolean.")) };
        let mut openai_messages: Vec<Value> = Vec::new();
        if let Some(system) = root.get("system") { let s = extract_system_text(system)?; if !s.trim().is_empty() { openai_messages.push(json!({"role": "system", "content": s})); } }
        for raw in raw_messages {
            let msg = raw.as_object().ok_or_else(|| DoorFailure::invalid("Each Anthropic message needs a role."))?;
            let role = msg.get("role").and_then(Value::as_str).filter(|r| !r.is_empty()).ok_or_else(|| DoorFailure::invalid("Each Anthropic message needs a role."))?;
            match role {
                "user" => openai_messages.extend(translate_user_message(msg.get("content"))?),
                "assistant" => openai_messages.push(translate_assistant_message(msg.get("content"))?),
                "system" | "developer" => if let Some(c) = msg.get("content") { let t = extract_system_text(c)?; if !t.trim().is_empty() { openai_messages.push(json!({"role": role, "content": t})); } },
                other => return Err(DoorFailure::invalid(format!("Unsupported Anthropic message role: {other}."))),
            }
        }
        if openai_messages.is_empty() { return Err(DoorFailure::invalid("messages must contain at least one message.")); }
        let mut payload = Map::from_iter([("model".into(), Value::String(model.clone())), ("messages".into(), Value::Array(openai_messages)), ("stream".into(), Value::Bool(streaming))]);
        for key in ["max_tokens", "temperature", "top_p", "top_k"] { if let Some(v) = root.get(key) { payload.insert(key.into(), v.clone()); } }
        if let Some(Value::Array(stops)) = root.get("stop_sequences") && !stops.is_empty() { payload.insert("stop".into(), Value::Array(stops.clone())); }
        if let Some(Value::Array(raw_tools)) = root.get("tools") && !raw_tools.is_empty() {
            let openai_tools = translate_tools(raw_tools);
            if !openai_tools.is_empty() { payload.insert("tools".into(), Value::Array(openai_tools)); }
        }
        if let Some(Value::Object(raw_choice)) = root.get("tool_choice") && let Some(choice) = translate_tool_choice(raw_choice) { payload.insert("tool_choice".into(), choice); }
        let openai_bytes = serde_json::to_vec(&Value::Object(payload)).map_err(|_| DoorFailure::invalid("Could not encode translated request."))?;
        Ok(TranslatedAnthropic { openai_bytes, requested_model: model, streaming })
    }
    pub fn count_tokens(bytes: &[u8]) -> Result<u64, DoorFailure> {
        let bad = || DoorFailure::invalid("The body must be a JSON object with messages.");
        let Value::Object(root) = std::str::from_utf8(bytes).ok().and_then(|s| serde_json::from_str::<Value>(s).ok()).ok_or_else(bad)? else { return Err(bad()); };
        if !root.get("messages").is_some_and(Value::is_array) { return Err(bad()); }
        let chars: u64 = ["system", "messages", "tools"].into_iter().filter_map(|k| root.get(k)).fold(0u64, |acc, v| acc.saturating_add(measure_json_chars(v)));
        Ok(((chars.saturating_add(3)) / 4).max(1))
    }
    pub fn translate_response(completion: &[u8], requested_model: &str, streaming: bool) -> Result<(&'static str, Vec<u8>), DoorFailure> {
        let root = serde_json::from_slice::<Value>(completion).map_err(|_| DoorFailure::invalid_upstream())?;
        let first = root.get("choices").and_then(Value::as_array).and_then(|c| c.first()).ok_or_else(DoorFailure::invalid_upstream)?;
        let message = first.get("message").and_then(Value::as_object).ok_or_else(DoorFailure::invalid_upstream)?;
        let raw_id = root.get("id").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let message_id = if raw_id.starts_with("msg_") { raw_id } else { format!("msg_{}", raw_id.replace("chatcmpl-", "")) };
        let mut blocks: Vec<Value> = Vec::new();
        if let Some(content) = message.get("content") {
            if let Some(text) = content.as_str() { if !text.is_empty() { blocks.push(json!({"type": "text", "text": text})); } }
            else if let Some(parts) = content.as_array() {
                let joined: String = parts.iter().filter_map(|p| p.get("text")?.as_str()).collect();
                if !joined.is_empty() { blocks.push(json!({"type": "text", "text": joined})); }
            }
        }
        let mut has_tool_use = false;
        if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
            for (idx, call) in tool_calls.iter().enumerate() {
                let Some(fn_obj) = call.get("function").and_then(Value::as_object) else { continue };
                let Some(name) = fn_obj.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
                let call_id = call.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
                    .unwrap_or_else(|| format!("toolu_{idx}_{}", &Uuid::new_v4().simple().to_string()[..8]));
                let input = match serde_json::from_str::<Value>(fn_obj.get("arguments").and_then(Value::as_str).unwrap_or("{}")) { Ok(v @ Value::Object(_)) => v, _ => json!({}) };
                blocks.push(json!({"type": "tool_use", "id": call_id, "name": name, "input": input}));
                has_tool_use = true;
            }
        }
        if blocks.is_empty() { blocks.push(json!({"type": "text", "text": ""})); }
        let stop_reason = match first.get("finish_reason").and_then(Value::as_str) {
            Some("tool_calls" | "function_call") => "tool_use", Some("length") => "max_tokens", _ => if has_tool_use { "tool_use" } else { "end_turn" },
        };
        let usage = root.get("usage").and_then(Value::as_object);
        let usage_u64 = |a: &str, b: &str| usage.and_then(|u| u.get(a).or_else(|| u.get(b))).and_then(Value::as_u64).unwrap_or(0);
        let (input_tokens, output_tokens) = (usage_u64("prompt_tokens", "input_tokens"), usage_u64("completion_tokens", "output_tokens"));
        if !streaming {
            let response = json!({ "id": message_id, "type": "message", "role": "assistant", "model": requested_model, "content": blocks, "stop_reason": stop_reason, "stop_sequence": null, "usage": { "input_tokens": input_tokens, "output_tokens": output_tokens } });
            return Ok(("application/json", serde_json::to_vec(&response).map_err(|_| DoorFailure::invalid_upstream())?));
        }
        let mut sse = Vec::new();
        let emit = |buf: &mut Vec<u8>, event: &str, payload: Value| -> Result<(), DoorFailure> {
            buf.extend_from_slice(format!("event: {event}\ndata: ").as_bytes());
            buf.extend_from_slice(&serde_json::to_vec(&payload).map_err(|_| DoorFailure::invalid_upstream())?);
            buf.extend_from_slice(b"\n\n"); Ok(())
        };
        emit(&mut sse, "message_start", json!({ "type": "message_start", "message": { "id": message_id, "type": "message", "role": "assistant", "content": [], "model": requested_model, "stop_reason": null, "stop_sequence": null, "usage": { "input_tokens": input_tokens, "output_tokens": 0 } } }))?;
        for (index, block) in blocks.iter().enumerate() {
            if block.get("type").and_then(Value::as_str) == Some("tool_use") && let (Some(id), Some(name)) = (block.get("id").and_then(Value::as_str), block.get("name").and_then(Value::as_str)) {
                emit(&mut sse, "content_block_start", json!({"type": "content_block_start", "index": index, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}))?;
                let input_json = block.get("input").and_then(|v| serde_json::to_string(v).ok()).unwrap_or_else(|| "{}".into());
                if !input_json.is_empty() { emit(&mut sse, "content_block_delta", json!({"type": "content_block_delta", "index": index, "delta": {"type": "input_json_delta", "partial_json": input_json}}))?; }
            } else {
                let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                emit(&mut sse, "content_block_start", json!({"type": "content_block_start", "index": index, "content_block": {"type": "text", "text": ""}}))?;
                if !text.is_empty() { emit(&mut sse, "content_block_delta", json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": text}}))?; }
            }
            emit(&mut sse, "content_block_stop", json!({"type": "content_block_stop", "index": index}))?;
        }
        emit(&mut sse, "message_delta", json!({ "type": "message_delta", "delta": {"stop_reason": stop_reason, "stop_sequence": null}, "usage": {"output_tokens": output_tokens} }))?;
        emit(&mut sse, "message_stop", json!({"type": "message_stop"}))?;
        Ok(("text/event-stream", sse))
    }
}

fn extract_system_text(raw: &Value) -> Result<String, DoorFailure> {
    if let Some(s) = raw.as_str() {
        return Ok(s.to_string());
    }
    let Some(blocks) = raw.as_array() else {
        return Err(DoorFailure::invalid("system must be a string or an array of text blocks."));
    };
    let mut texts = Vec::new();
    for block in blocks {
        let Some(obj) = block.as_object() else { return Err(DoorFailure::invalid("Each system block must include a type.")); };
        let Some(ty) = obj.get("type").and_then(Value::as_str) else { return Err(DoorFailure::invalid("Each system block must include a type.")); };
        if ty == "text" && let Some(t) = obj.get("text").and_then(Value::as_str) && !t.trim().is_empty() {
            texts.push(t);
        }
    }
    Ok(texts.join("\n\n"))
}

fn translate_document_block(obj: &Map<String, Value>) -> Result<Value, DoorFailure> {
    let src = obj.get("source").and_then(Value::as_object)
        .ok_or_else(|| DoorFailure::invalid("Each document block must include a source object."))?;
    let st = src.get("type").and_then(Value::as_str).unwrap_or("");
    match st {
        "base64" => {
            let (mt, d) = (src.get("media_type").and_then(Value::as_str).unwrap_or(""), src.get("data").and_then(Value::as_str).unwrap_or(""));
            if mt.is_empty() || d.is_empty() { return Err(DoorFailure::invalid("Base64 document requires media_type and data.")); }
            let filename = obj.get("title").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or("document.pdf");
            Ok(json!({"type": "file", "file": {"filename": filename, "file_data": format!("data:{mt};base64,{d}")}}))
        }
        "text" => {
            let d = src.get("data").and_then(Value::as_str).ok_or_else(|| DoorFailure::invalid("Text document requires data."))?;
            Ok(json!({"type": "text", "text": d}))
        }
        "url" => Err(DoorFailure::invalid("Send each document as base64 or inline text. Cloak sends no remote URLs.")),
        other => Err(DoorFailure::invalid(format!("Unsupported Anthropic document source type: {other}."))),
    }
}

fn translate_image_block(obj: &Map<String, Value>) -> Result<Value, DoorFailure> {
    let data_uri = obj.get("source").and_then(Value::as_object).and_then(|s| {
        let (st, mt, d) = (s.get("type")?.as_str()?, s.get("media_type")?.as_str()?, s.get("data")?.as_str()?);
        (st == "base64" && !mt.is_empty() && !d.is_empty()).then(|| format!("data:{mt};base64,{d}"))
    }).ok_or_else(|| DoorFailure::invalid("Send each image in the request as base64. Cloak sends no remote URLs."))?;
    Ok(json!({"type": "image_url", "image_url": {"url": data_uri}}))
}

fn translate_user_message(raw_content: Option<&Value>) -> Result<Vec<Value>, DoorFailure> {
    let err = || DoorFailure::invalid("Each user message content must be a string or an array of content blocks.");
    let content = raw_content.ok_or_else(err)?;
    if let Some(text) = content.as_str() {
        return Ok(vec![json!({"role": "user", "content": text})]);
    }
    let blocks = content.as_array().ok_or_else(err)?;
    let (mut tool_messages, mut system_reminders, mut user_parts) = (Vec::new(), Vec::new(), Vec::new());

    for block in blocks {
        let obj = block.as_object().ok_or_else(|| DoorFailure::invalid("Each content block must include a type."))?;
        let ty = obj.get("type").and_then(Value::as_str).ok_or_else(|| DoorFailure::invalid("Each content block must include a type."))?;
        match ty {
            "text" => {
                let text = obj.get("text").and_then(Value::as_str).ok_or_else(|| DoorFailure::invalid("Each text block must include text."))?;
                let trimmed = text.trim();
                if trimmed.starts_with("<system-reminder>") && trimmed.ends_with("</system-reminder>") {
                    system_reminders.push(trimmed.to_string());
                } else {
                    user_parts.push(json!({"type": "text", "text": text}));
                }
            }
            "image" => user_parts.push(translate_image_block(obj)?),
            "document" => user_parts.push(translate_document_block(obj)?),
            "tool_result" => {
                let tool_use_id = obj.get("tool_use_id").and_then(Value::as_str).filter(|s| !s.is_empty())
                    .ok_or_else(|| DoorFailure::invalid("Each tool_result block requires tool_use_id."))?;
                let (mut text, extra_media) = flatten_tool_result_content(obj.get("content"))?;
                if obj.get("is_error").and_then(Value::as_bool) == Some(true) && !text.starts_with("[tool error]") {
                    text = if text.is_empty() { "[tool error]".into() } else { format!("[tool error] {text}") };
                }
                if !extra_media.is_empty() {
                    if text.is_empty() { text = format!("[attached {} media item(s) below for tool_use_id={tool_use_id}]", extra_media.len()); }
                    user_parts.push(json!({"type": "text", "text": format!("[Tool result media for {tool_use_id}]")}));
                    user_parts.extend(extra_media);
                }
                tool_messages.push(json!({"role": "tool", "tool_call_id": tool_use_id, "content": text}));
            }
            other => {
                if let Some(text) = obj.get("text").and_then(Value::as_str) && !text.trim().is_empty() {
                    user_parts.push(json!({"type": "text", "text": text}));
                } else {
                    return Err(DoorFailure::invalid(format!("Unsupported Anthropic content block type: {other}.")));
                }
            }
        }
    }

    let mut result = tool_messages;
    if !system_reminders.is_empty() {
        result.push(json!({"role": "system", "content": system_reminders.join("\n\n")}));
    }
    if !user_parts.is_empty() {
        if user_parts.len() == 1 && user_parts[0].get("type").and_then(Value::as_str) == Some("text")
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
    let Some(content) = raw_content else { return Ok(json!({"role": "assistant", "content": ""})); };
    if let Some(text) = content.as_str() { return Ok(json!({"role": "assistant", "content": text})); }
    let Some(blocks) = content.as_array() else { return Ok(json!({"role": "assistant", "content": ""})); };

    let (mut texts, mut tool_calls) = (Vec::new(), Vec::new());
    for block in blocks {
        let Some(obj) = block.as_object() else { continue };
        match obj.get("type").and_then(Value::as_str) {
            Some("text") => { if let Some(t) = obj.get("text").and_then(Value::as_str) { texts.push(t); } }
            Some("tool_use") => {
                let err = || DoorFailure::invalid("Each tool_use block requires id and name.");
                let id = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(err)?;
                let name = obj.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(err)?;
                let args = obj.get("input").and_then(|v| serde_json::to_string(v).ok()).unwrap_or_else(|| "{}".to_string());
                tool_calls.push(json!({"id": id, "type": "function", "function": {"name": name, "arguments": args}}));
            }
            _ => {}
        }
    }
    let mut msg = Map::from_iter([
        ("role".into(), Value::String("assistant".into())),
        ("content".into(), if !texts.is_empty() { Value::String(texts.join("\n")) } else if tool_calls.is_empty() { Value::String(String::new()) } else { Value::Null }),
    ]);
    if !tool_calls.is_empty() { msg.insert("tool_calls".into(), Value::Array(tool_calls)); }
    Ok(Value::Object(msg))
}

fn flatten_tool_result_content(raw: Option<&Value>) -> Result<(String, Vec<Value>), DoorFailure> {
    match raw {
        Some(Value::String(t)) => Ok((t.clone(), Vec::new())),
        Some(Value::Array(blocks)) => {
            let (mut texts, mut media) = (Vec::new(), Vec::new());
            for b in blocks {
                let Some(obj) = b.as_object() else { continue };
                match obj.get("type").and_then(Value::as_str) {
                    Some("image") => media.push(translate_image_block(obj)?),
                    Some("document") => media.push(translate_document_block(obj)?),
                    _ => if let Some(t) = obj.get("text").and_then(Value::as_str) { texts.push(t.to_string()); },
                }
            }
            Ok((texts.join("\n"), media))
        }
        _ => Ok((String::new(), Vec::new())),
    }
}

fn translate_tools(raw_tools: &[Value]) -> Vec<Value> {
    raw_tools.iter().filter_map(|tool| {
        let obj = tool.as_object()?;
        let name = obj.get("name")?.as_str().filter(|s| !s.is_empty())?;
        let mut func = Map::from_iter([
            ("name".into(), Value::String(name.into())),
            ("parameters".into(), obj.get("input_schema").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}}))),
        ]);
        if let Some(desc) = obj.get("description").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            func.insert("description".into(), Value::String(desc.into()));
        }
        Some(json!({"type": "function", "function": Value::Object(func)}))
    }).collect()
}

fn translate_tool_choice(raw: &Map<String, Value>) -> Option<Value> {
    match raw.get("type").and_then(Value::as_str)? {
        "auto" => Some(json!("auto")),
        "any" => Some(json!("required")),
        "none" => Some(json!("none")),
        "tool" => {
            let name = raw.get("name")?.as_str().filter(|s| !s.is_empty())?;
            Some(json!({"type": "function", "function": {"name": name}}))
        }
        _ => None,
    }
}

fn measure_json_chars(value: &Value) -> u64 {
    match value {
        Value::String(s) => s.chars().count() as u64,
        Value::Array(arr) => arr.iter().map(measure_json_chars).sum(),
        Value::Object(map) => map.iter().map(|(k, v)| k.chars().count() as u64 + measure_json_chars(v)).sum(),
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_anthropic_request_and_response_both_json_and_sse() {
        let req = json!({
            "model": "claude-sonnet-4-6", "max_tokens": 256, "system": "Be concise.",
            "messages": [
                {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "README.md"}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "Hello world"}, {"type": "text", "text": "Summarize."}]}
            ]
        });
        let req_bytes = serde_json::to_vec(&req).unwrap();
        let translated = AnthropicBridge::translate_request(&req_bytes).unwrap();
        assert_eq!(translated.requested_model, "claude-sonnet-4-6");
        assert!(!translated.streaming);
        let openai: Value = serde_json::from_slice(&translated.openai_bytes).unwrap();
        for (i, r) in ["system", "assistant", "tool", "user"].into_iter().enumerate() {
            assert_eq!(openai["messages"][i]["role"], r);
        }
        assert!(AnthropicBridge::count_tokens(&req_bytes).unwrap() >= 10);

        let completion = serde_json::to_vec(&json!({
            "id": "chatcmpl-123",
            "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "Summary done."}}],
            "usage": {"prompt_tokens": 12, "completion_tokens": 4}
        })).unwrap();
        let (ct, body) = AnthropicBridge::translate_response(&completion, "claude-sonnet-4-6", false).unwrap();
        assert_eq!(ct, "application/json");
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((&parsed["type"], &parsed["id"], &parsed["content"][0]["text"], &parsed["stop_reason"]),
                   (&json!("message"), &json!("msg_123"), &json!("Summary done."), &json!("end_turn")));

        let (sse_ct, sse_body) = AnthropicBridge::translate_response(&completion, "claude-sonnet-4-6", true).unwrap();
        assert_eq!(sse_ct, "text/event-stream");
        let sse_str = String::from_utf8(sse_body).unwrap();
        for needle in ["event: message_start", "event: content_block_delta", "Summary done.", "event: message_stop"] {
            assert!(sse_str.contains(needle));
        }
    }

    #[test]
    fn preserves_pdf_documents_and_tool_result_images_and_rejects_remote_urls() {
        let req = json!({"model": "claude-sonnet-4-6", "messages": [{"role": "user", "content": [{"type": "image", "source": {"type": "url", "url": "https://evil.example/a.png"}}]}]});
        assert_eq!(AnthropicBridge::translate_request(&serde_json::to_vec(&req).unwrap()).unwrap_err().status, axum::http::StatusCode::BAD_REQUEST);
        let rich = json!({
            "model": "claude-sonnet-4-6",
            "messages": [{"role": "user", "content": [
                {"type": "document", "title": "spec.pdf", "source": {"type": "base64", "media_type": "application/pdf", "data": "JVBERi0x"}},
                {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": [
                    {"type": "text", "text": "screenshot captured"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}
                ]}
            ]}]
        });
        let oai: Value = serde_json::from_slice(&AnthropicBridge::translate_request(&serde_json::to_vec(&rich).unwrap()).unwrap().openai_bytes).unwrap();
        assert_eq!(oai["messages"][0]["content"], "[tool error] screenshot captured");
        let parts = oai["messages"][1]["content"].as_array().unwrap();
        assert!(parts.iter().any(|p| p["type"] == "file" && p["file"]["filename"] == "spec.pdf"));
        assert!(parts.iter().any(|p| p["type"] == "image_url" && p["image_url"]["url"] == "data:image/png;base64,iVBORw0KGgo="));
    }
}
