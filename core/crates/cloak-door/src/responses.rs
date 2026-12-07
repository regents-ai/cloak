//! OpenAI Responses API (`POST /v1/responses`) compatibility layer.
//! Translates Responses API requests into Chat Completions payloads for Cloak's
//! shared routing/rewriting/PrivacyShield pipeline, and translates completions
//! back into OpenAI Responses JSON or SSE streams.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::DoorFailure;

#[derive(Debug, Clone)]
pub struct TranslatedResponses {
    pub openai_bytes: Vec<u8>,
    pub requested_model: String,
    pub streaming: bool,
}

pub struct ResponsesBridge;

impl ResponsesBridge {
    pub fn translate_request(bytes: &[u8]) -> Result<TranslatedResponses, DoorFailure> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DoorFailure::invalid("The body must be a JSON object."))?;
        let Value::Object(root) = serde_json::from_str::<Value>(text)
            .map_err(|_| DoorFailure::invalid("The body must be a JSON object."))?
        else {
            return Err(DoorFailure::invalid("The body must be a JSON object."));
        };

        let model = root
            .get("model")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty() && m.len() <= 256)
            .ok_or_else(|| DoorFailure::invalid("model is required."))?
            .to_string();
        let streaming = match root.get("stream") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(DoorFailure::invalid("stream must be a boolean.")),
        };
        let input = root
            .get("input")
            .ok_or_else(|| DoorFailure::invalid("input is required."))?;

        let mut messages: Vec<Value> = Vec::new();
        if let Some(instr) = root.get("instructions").and_then(Value::as_str)
            && !instr.trim().is_empty()
        {
            messages.push(json!({"role": "system", "content": instr}));
        }

        match input {
            Value::String(s) => {
                if s.is_empty() {
                    return Err(DoorFailure::invalid("input must not be empty."));
                }
                messages.push(json!({"role": "user", "content": s}));
            }
            Value::Array(items) => {
                if items.is_empty() {
                    return Err(DoorFailure::invalid("input must be a nonempty array or string."));
                }
                for item in items {
                    translate_input_item(item, &mut messages)?;
                }
            }
            _ => return Err(DoorFailure::invalid("input must be a string or an array of items.")),
        }
        if messages.is_empty() {
            return Err(DoorFailure::invalid("input must contain at least one message."));
        }

        let mut payload = Map::from_iter([
            ("model".into(), Value::String(model.clone())),
            ("messages".into(), Value::Array(messages)),
            ("stream".into(), Value::Bool(streaming)),
        ]);
        if let Some(max_out) = root.get("max_output_tokens").or_else(|| root.get("max_tokens")) {
            payload.insert("max_tokens".into(), max_out.clone());
        }
        for key in ["temperature", "top_p", "metadata", "parallel_tool_calls"] {
            if let Some(v) = root.get(key) {
                payload.insert(key.into(), v.clone());
            }
        }
        if let Some(Value::Array(raw_tools)) = root.get("tools")
            && !raw_tools.is_empty()
        {
            let translated = translate_tools(raw_tools);
            if !translated.is_empty() {
                payload.insert("tools".into(), Value::Array(translated));
            }
        }
        if let Some(choice) = root.get("tool_choice").and_then(translate_tool_choice) {
            payload.insert("tool_choice".into(), choice);
        }

        let openai_bytes = serde_json::to_vec(&Value::Object(payload))
            .map_err(|_| DoorFailure::invalid("Could not encode translated responses request."))?;
        Ok(TranslatedResponses { openai_bytes, requested_model: model, streaming })
    }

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
        let resp_id = if raw_id.starts_with("resp_") {
            raw_id
        } else {
            format!("resp_{}", raw_id.replace("chatcmpl-", ""))
        };
        let created_at = root
            .get("created")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
            });

        let text = match message.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|p| p.get("text")?.as_str())
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        };

        let mut output_items: Vec<Value> = Vec::new();
        let msg_id = format!("msg_{}", &Uuid::new_v4().simple().to_string()[..16]);
        let mut tool_calls_out: Vec<(String, String, String, String)> = Vec::new();

        if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
            for (idx, call) in tool_calls.iter().enumerate() {
                let Some(fn_obj) = call.get("function").and_then(Value::as_object) else { continue };
                let Some(name) = fn_obj.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
                let call_id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{idx}_{}", &Uuid::new_v4().simple().to_string()[..8]));
                let args = fn_obj.get("arguments").and_then(Value::as_str).unwrap_or("{}").to_string();
                let item_id = format!("fc_{idx}_{}", &Uuid::new_v4().simple().to_string()[..12]);
                tool_calls_out.push((item_id, call_id, name.to_string(), args));
            }
        }

        let include_msg = !text.is_empty() || tool_calls_out.is_empty();
        if include_msg {
            output_items.push(json!({
                "id": msg_id,
                "type": "message",
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": text,
                    "annotations": []
                }]
            }));
        }
        for (item_id, call_id, name, args) in &tool_calls_out {
            output_items.push(json!({
                "id": item_id,
                "type": "function_call",
                "status": "completed",
                "call_id": call_id,
                "name": name,
                "arguments": args
            }));
        }

        let usage = root.get("usage").and_then(Value::as_object);
        let usage_u64 = |a: &str, b: &str| {
            usage.and_then(|u| u.get(a).or_else(|| u.get(b))).and_then(Value::as_u64).unwrap_or(0)
        };
        let input_tokens = usage_u64("prompt_tokens", "input_tokens");
        let output_tokens = usage_u64("completion_tokens", "output_tokens");
        let usage_json = json!({
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "total_tokens": input_tokens.saturating_add(output_tokens)
        });

        let full_response = json!({
            "id": resp_id,
            "object": "response",
            "created_at": created_at,
            "status": "completed",
            "model": requested_model,
            "output": output_items,
            "output_text": text,
            "usage": usage_json
        });

        if !streaming {
            return Ok((
                "application/json",
                serde_json::to_vec(&full_response).map_err(|_| DoorFailure::invalid_upstream())?,
            ));
        }

        let mut sse = Vec::new();
        let emit = |buf: &mut Vec<u8>, event: &str, payload: Value| -> Result<(), DoorFailure> {
            let data = serde_json::to_vec(&payload).map_err(|_| DoorFailure::invalid_upstream())?;
            buf.extend_from_slice(format!("event: {event}\ndata: ").as_bytes());
            buf.extend_from_slice(&data);
            buf.extend_from_slice(b"\n\n");
            Ok(())
        };

        let in_progress = json!({
            "id": resp_id,
            "object": "response",
            "created_at": created_at,
            "status": "in_progress",
            "model": requested_model,
            "output": []
        });
        emit(&mut sse, "response.created", json!({"type": "response.created", "response": in_progress}))?;
        emit(&mut sse, "response.in_progress", json!({"type": "response.in_progress", "response": in_progress}))?;

        let mut out_idx = 0usize;
        if include_msg {
            emit(&mut sse, "response.output_item.added", json!({
                "type": "response.output_item.added",
                "output_index": out_idx,
                "item": {"id": msg_id, "type": "message", "status": "in_progress", "role": "assistant", "content": []}
            }))?;
            emit(&mut sse, "response.content_part.added", json!({
                "type": "response.content_part.added",
                "item_id": msg_id,
                "output_index": out_idx,
                "content_index": 0,
                "part": {"type": "output_text", "text": "", "annotations": []}
            }))?;
            if !text.is_empty() {
                emit(&mut sse, "response.output_text.delta", json!({
                    "type": "response.output_text.delta",
                    "item_id": msg_id,
                    "output_index": out_idx,
                    "content_index": 0,
                    "delta": text
                }))?;
            }
            emit(&mut sse, "response.output_text.done", json!({
                "type": "response.output_text.done",
                "item_id": msg_id,
                "output_index": out_idx,
                "content_index": 0,
                "text": text
            }))?;
            emit(&mut sse, "response.content_part.done", json!({
                "type": "response.content_part.done",
                "item_id": msg_id,
                "output_index": out_idx,
                "content_index": 0,
                "part": {"type": "output_text", "text": text, "annotations": []}
            }))?;
            emit(&mut sse, "response.output_item.done", json!({
                "type": "response.output_item.done",
                "output_index": out_idx,
                "item": output_items[out_idx]
            }))?;
            out_idx += 1;
        }
        for (item_id, call_id, name, args) in &tool_calls_out {
            emit(&mut sse, "response.output_item.added", json!({
                "type": "response.output_item.added",
                "output_index": out_idx,
                "item": {"id": item_id, "type": "function_call", "status": "in_progress", "call_id": call_id, "name": name, "arguments": ""}
            }))?;
            if !args.is_empty() {
                emit(&mut sse, "response.function_call_arguments.delta", json!({
                    "type": "response.function_call_arguments.delta",
                    "item_id": item_id,
                    "output_index": out_idx,
                    "delta": args
                }))?;
            }
            emit(&mut sse, "response.function_call_arguments.done", json!({
                "type": "response.function_call_arguments.done",
                "item_id": item_id,
                "output_index": out_idx,
                "arguments": args
            }))?;
            emit(&mut sse, "response.output_item.done", json!({
                "type": "response.output_item.done",
                "output_index": out_idx,
                "item": output_items[out_idx]
            }))?;
            out_idx += 1;
        }
        emit(&mut sse, "response.completed", json!({"type": "response.completed", "response": full_response}))?;
        Ok(("text/event-stream", sse))
    }
}

fn translate_input_item(item: &Value, messages: &mut Vec<Value>) -> Result<(), DoorFailure> {
    if let Some(s) = item.as_str() {
        messages.push(json!({"role": "user", "content": s}));
        return Ok(());
    }
    let obj = item
        .as_object()
        .ok_or_else(|| DoorFailure::invalid("Each input item must be an object or string."))?;
    let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    match item_type {
        "function_call_output" => {
            let call_id = obj
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| DoorFailure::invalid("function_call_output requires call_id."))?;
            let content = match obj.get("output") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => serde_json::to_string(other).unwrap_or_default(),
                None => String::new(),
            };
            messages.push(json!({"role": "tool", "tool_call_id": call_id, "content": content}));
            return Ok(());
        }
        "function_call" => {
            let call_id = obj
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| DoorFailure::invalid("function_call requires call_id."))?;
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| DoorFailure::invalid("function_call requires name."))?;
            let arguments = obj
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}");
            messages.push(json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{"id": call_id, "type": "function", "function": {"name": name, "arguments": arguments}}]
            }));
            return Ok(());
        }
        "input_text" | "text" if obj.get("role").is_none() => {
            if let Some(t) = obj.get("text").and_then(Value::as_str) {
                messages.push(json!({"role": "user", "content": t}));
                return Ok(());
            }
        }
        _ => {}
    }

    let role = obj
        .get("role")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| DoorFailure::invalid("Each input message item requires a role."))?;
    if !matches!(role, "user" | "assistant" | "system" | "developer") {
        return Err(DoorFailure::invalid(format!("Unsupported input role: {role}.")));
    }
    let content = translate_content(obj.get("content"))?;
    messages.push(json!({"role": role, "content": content}));
    Ok(())
}

fn translate_content(raw: Option<&Value>) -> Result<Value, DoorFailure> {
    let Some(val) = raw else { return Ok(Value::String(String::new())); };
    if let Some(s) = val.as_str() {
        return Ok(Value::String(s.to_string()));
    }
    let Some(parts) = val.as_array() else {
        return Err(DoorFailure::invalid("Message content must be a string or array."));
    };
    let mut out_parts: Vec<Value> = Vec::new();
    for part in parts {
        let Some(pobj) = part.as_object() else { continue };
        match pobj.get("type").and_then(Value::as_str) {
            Some("input_text" | "output_text" | "text") => {
                if let Some(t) = pobj.get("text").and_then(Value::as_str) {
                    out_parts.push(json!({"type": "text", "text": t}));
                }
            }
            Some("input_image") => {
                if let Some(url) = pobj.get("image_url").and_then(Value::as_str)
                    && url.starts_with("data:")
                {
                    out_parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
                } else {
                    return Err(DoorFailure::invalid("Send each image as a base64 data URI. Cloak sends no remote URLs."));
                }
            }
            _ => {
                if let Some(t) = pobj.get("text").and_then(Value::as_str) {
                    out_parts.push(json!({"type": "text", "text": t}));
                }
            }
        }
    }
    if out_parts.len() == 1
        && out_parts[0].get("type").and_then(Value::as_str) == Some("text")
        && let Some(t) = out_parts[0].get("text").and_then(Value::as_str)
    {
        return Ok(Value::String(t.to_string()));
    }
    Ok(Value::Array(out_parts))
}

fn translate_tools(raw_tools: &[Value]) -> Vec<Value> {
    raw_tools
        .iter()
        .filter_map(|tool| {
            let obj = tool.as_object()?;
            if obj.get("type").and_then(Value::as_str) != Some("function") {
                return None;
            }
            if obj.get("function").is_some_and(Value::is_object) {
                return Some(tool.clone());
            }
            let name = obj.get("name")?.as_str().filter(|s| !s.is_empty())?;
            let mut func = Map::from_iter([
                ("name".into(), Value::String(name.into())),
                (
                    "parameters".into(),
                    obj.get("parameters")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                ),
            ]);
            if let Some(desc) = obj.get("description").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                func.insert("description".into(), Value::String(desc.into()));
            }
            Some(json!({"type": "function", "function": Value::Object(func)}))
        })
        .collect()
}

fn translate_tool_choice(raw: &Value) -> Option<Value> {
    if let Some(s) = raw.as_str() {
        return matches!(s, "auto" | "none" | "required").then(|| Value::String(s.into()));
    }
    let obj = raw.as_object()?;
    if obj.get("type").and_then(Value::as_str) == Some("function") {
        if obj.get("function").is_some_and(Value::is_object) {
            return Some(raw.clone());
        }
        let name = obj.get("name")?.as_str().filter(|s| !s.is_empty())?;
        return Some(json!({"type": "function", "function": {"name": name}}));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_responses_request_and_json_and_sse_replies() {
        let req = serde_json::to_vec(&json!({
            "model": "gpt-5-codex",
            "instructions": "Be concise.",
            "input": [
                {"role": "user", "content": [{"type": "input_text", "text": "Inspect repo"}]},
                {"type": "function_call", "call_id": "call_1", "name": "shell", "arguments": "{\"cmd\":\"ls\"}"},
                {"type": "function_call_output", "call_id": "call_1", "output": "README.md"}
            ],
            "tools": [{"type": "function", "name": "shell", "description": "Run command", "parameters": {"type": "object"}}],
            "tool_choice": {"type": "function", "name": "shell"},
            "max_output_tokens": 512,
            "stream": true
        })).unwrap();

        let tr = ResponsesBridge::translate_request(&req).unwrap();
        assert_eq!(tr.requested_model, "gpt-5-codex");
        assert!(tr.streaming);
        let oai: Value = serde_json::from_slice(&tr.openai_bytes).unwrap();
        assert_eq!(oai["messages"][0]["role"], "system");
        assert_eq!(oai["messages"][1]["content"], "Inspect repo");
        assert_eq!(oai["messages"][2]["tool_calls"][0]["function"]["name"], "shell");
        assert_eq!(oai["messages"][3]["role"], "tool");
        assert_eq!(oai["max_tokens"], 512);
        assert_eq!(oai["tools"][0]["function"]["name"], "shell");
        assert_eq!(oai["tool_choice"]["function"]["name"], "shell");

        let completion = serde_json::to_vec(&json!({
            "id": "chatcmpl-123",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "Running check.",
                    "tool_calls": [{"id": "call_2", "type": "function", "function": {"name": "shell", "arguments": "{\"cmd\":\"pwd\"}"}}]
                }
            }],
            "usage": {"prompt_tokens": 12, "completion_tokens": 8}
        })).unwrap();

        let (ct, body) = ResponsesBridge::translate_response(&completion, "gpt-5-codex", false).unwrap();
        assert_eq!(ct, "application/json");
        let rj: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(rj["object"], "response");
        assert_eq!(rj["id"], "resp_123");
        assert_eq!(rj["output_text"], "Running check.");
        assert_eq!(rj["output"][1]["type"], "function_call");
        assert_eq!(rj["output"][1]["call_id"], "call_2");
        assert_eq!(rj["usage"]["total_tokens"], 20);

        let (sct, sbody) = ResponsesBridge::translate_response(&completion, "gpt-5-codex", true).unwrap();
        assert_eq!(sct, "text/event-stream");
        let stext = String::from_utf8(sbody).unwrap();
        assert!(stext.contains("event: response.created"));
        assert!(stext.contains("event: response.output_text.delta"));
        assert!(stext.contains("event: response.function_call_arguments.done"));
        assert!(stext.contains("event: response.completed"));
    }
}
