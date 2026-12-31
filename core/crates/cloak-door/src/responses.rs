//! OpenAI Responses API (`POST /v1/responses`) compatibility layer.
//! Translates Responses API requests into Chat Completions payloads for Cloak's
//! shared routing/rewriting/PrivacyShield pipeline, and translates completions
//! back into OpenAI Responses JSON or SSE streams.

use std::collections::HashMap;
use serde_json::{Map, Value, json};
use uuid::Uuid;
use crate::asked::{
    ParsedOpenAiCompletion, build_openai_function_tool, flatten_single_text_part,
    parse_bridge_request_object, push_sse_event,
};
use crate::error::DoorFailure;

const MAX_NAMESPACE_DEPTH: usize = 2;

#[derive(Debug, Clone)]
pub(crate) struct ResponseToolBinding {
    pub original_name: String,
    pub namespace: Option<String>,
    pub is_custom: bool,
    pub input_wrapper: bool,
}

pub(crate) type ResponseToolMap = HashMap<String, ResponseToolBinding>;

#[derive(Debug, Clone)]
pub struct TranslatedResponses {
    pub openai_bytes: Vec<u8>,
    pub requested_model: String,
    pub streaming: bool,
    pub(crate) tool_bindings: ResponseToolMap,
}

pub struct ResponsesBridge;

impl ResponsesBridge {
    pub fn translate_request(bytes: &[u8]) -> Result<TranslatedResponses, DoorFailure> {
        let (root, model, streaming) = parse_bridge_request_object(bytes)?;
        let input = root.get("input").ok_or_else(|| DoorFailure::invalid("input is required."))?;
        let mut messages: Vec<Value> = Vec::new();
        if let Some(instr) = root.get("instructions").and_then(Value::as_str) && !instr.trim().is_empty() {
            messages.push(json!({"role": "system", "content": instr}));
        }
        match input {
            Value::String(s) if !s.is_empty() => messages.push(json!({"role": "user", "content": s})),
            Value::String(_) => return Err(DoorFailure::invalid("input must not be empty.")),
            Value::Array(items) if !items.is_empty() => {
                for item in items { translate_input_item(item, &mut messages)?; }
            }
            Value::Array(_) => return Err(DoorFailure::invalid("input must be a nonempty array or string.")),
            _ => return Err(DoorFailure::invalid("input must be a string or an array of items.")),
        }
        if messages.is_empty() { return Err(DoorFailure::invalid("input must contain at least one message.")); }
        let mut payload = Map::from_iter([
            ("model".into(), Value::String(model.clone())),
            ("messages".into(), Value::Array(messages)),
            ("stream".into(), Value::Bool(streaming)),
        ]);
        if let Some(max_out) = ["max_output_tokens", "max_completion_tokens", "max_tokens"].into_iter().find_map(|k| root.get(k)) {
            payload.insert("max_tokens".into(), max_out.clone());
        }
        for key in [
            "temperature", "top_p", "seed", "stop", "presence_penalty", "frequency_penalty",
            "metadata", "parallel_tool_calls", "reasoning_effort", "response_format",
        ] {
            if let Some(v) = root.get(key) { payload.insert(key.into(), v.clone()); }
        }
        if !payload.contains_key("reasoning_effort")
            && let Some(effort) = root.get("reasoning").and_then(|r| r.get("effort")).and_then(Value::as_str)
            && !effort.trim().is_empty()
        {
            payload.insert("reasoning_effort".into(), Value::String(effort.trim().to_string()));
        }
        if !payload.contains_key("response_format")
            && let Some(fmt) = root.get("text").and_then(|t| t.get("format")).and_then(translate_text_format)
        {
            payload.insert("response_format".into(), fmt);
        }
        let mut tool_bindings = ResponseToolMap::new();
        if let Some(Value::Array(raw_tools)) = root.get("tools") && !raw_tools.is_empty() {
            let translated = translate_tools(raw_tools, &mut tool_bindings);
            if !translated.is_empty() { payload.insert("tools".into(), Value::Array(translated)); }
        }
        if let Some(choice) = root.get("tool_choice").and_then(translate_tool_choice) { payload.insert("tool_choice".into(), choice); }
        let openai_bytes = serde_json::to_vec(&Value::Object(payload))
            .map_err(|_| DoorFailure::invalid("Could not encode translated responses request."))?;
        Ok(TranslatedResponses { openai_bytes, requested_model: model, streaming, tool_bindings })
    }
    pub fn translate_response(completion: &[u8], requested_model: &str, streaming: bool) -> Result<(&'static str, Vec<u8>), DoorFailure> {
        Self::translate_response_with_tools(completion, requested_model, streaming, None)
    }
    pub(crate) fn translate_response_with_tools(
        completion: &[u8],
        requested_model: &str,
        streaming: bool,
        tool_bindings: Option<&ResponseToolMap>,
    ) -> Result<(&'static str, Vec<u8>), DoorFailure> {
        let c = ParsedOpenAiCompletion::parse(completion)?;
        let resp_id = if c.raw_id.starts_with("resp_") { c.raw_id } else { format!("resp_{}", c.raw_id.replace("chatcmpl-", "")) };
        let (created_at, text, refusal) = (c.created_at, c.text, c.refusal.as_deref());
        let msg_id = format!("msg_{}", &Uuid::new_v4().simple().to_string()[..16]);
        let mut tool_calls_out = Vec::with_capacity(c.tool_calls.len());
        for call in c.tool_calls {
            let call_id = call.id.ok_or_else(DoorFailure::invalid_upstream)?;
            let binding = tool_bindings.and_then(|map| map.get(&call.name));
            let is_custom = binding.is_some_and(|b| b.is_custom);
            let prefix = if is_custom { "ctc" } else { "fc" };
            let item_id = format!("{prefix}_{}_{}", call.index, &Uuid::new_v4().simple().to_string()[..12]);
            let wire_name = binding.map_or_else(|| call.name.clone(), |b| b.original_name.clone());
            let namespace = binding.and_then(|b| b.namespace.clone());
            let wire_payload = if is_custom {
                extract_custom_tool_input(&call.arguments, binding.is_some_and(|b| b.input_wrapper))
            } else {
                call.arguments
            };
            tool_calls_out.push((item_id, call_id, namespace, wire_name, wire_payload, is_custom));
        }
        let incomplete = match c.finish_reason.as_deref() {
            Some("length") => Some("max_output_tokens"),
            Some("content_filter") => Some("content_filter"),
            _ => None,
        };
        let status = if incomplete.is_some() { "incomplete" } else { "completed" };
        let include_msg = !text.is_empty() || tool_calls_out.is_empty();
        let part = match refusal {
            Some(reason) => json!({"type": "refusal", "refusal": reason}),
            None => json!({"type": "output_text", "text": text, "annotations": []}),
        };
        let mut output_items: Vec<Value> = Vec::new();
        if include_msg {
            output_items.push(json!({"id": msg_id, "type": "message", "status": status, "role": "assistant", "content": [part]}));
        }
        for (item_id, call_id, namespace, name, payload, is_custom) in &tool_calls_out {
            output_items.push(build_response_tool_call_item(
                item_id,
                call_id,
                namespace.as_deref(),
                name,
                payload,
                status,
                *is_custom,
            ));
        }
        let usage = json!({
            "input_tokens": c.input_tokens, "output_tokens": c.output_tokens,
            "total_tokens": c.input_tokens.saturating_add(c.output_tokens)
        });
        let full_response = json!({
            "id": resp_id, "object": "response", "created_at": created_at, "status": status,
            "incomplete_details": incomplete.map(|r| json!({"reason": r})),
            "model": requested_model, "output": output_items, "output_text": text, "usage": usage
        });
        if !streaming {
            return Ok(("application/json", serde_json::to_vec(&full_response).map_err(|_| DoorFailure::invalid_upstream())?));
        }
        let mut sse = Vec::new();
        let mut emit = |event: &str, mut body: Value| -> Result<(), DoorFailure> {
            body["type"] = json!(event);
            push_sse_event(&mut sse, event, body)
        };
        let in_progress = json!({
            "id": resp_id, "object": "response", "created_at": created_at, "status": "in_progress", "model": requested_model, "output": []
        });
        emit("response.created", json!({"response": in_progress}))?;
        emit("response.in_progress", json!({"response": in_progress}))?;
        let mut out_idx = 0usize;
        if include_msg {
            emit("response.output_item.added", json!({
                "output_index": out_idx,
                "item": {"id": msg_id, "type": "message", "status": "in_progress", "role": "assistant", "content": []}
            }))?;
            let (field, delta_ev, done_ev, value) = match refusal {
                Some(r) => ("refusal", "response.refusal.delta", "response.refusal.done", r),
                None => ("text", "response.output_text.delta", "response.output_text.done", text.as_str()),
            };
            let mut initial = part.clone();
            initial[field] = json!("");
            emit("response.content_part.added", json!({"item_id": msg_id, "output_index": out_idx, "content_index": 0, "part": initial}))?;
            if !value.is_empty() {
                emit(delta_ev, json!({"item_id": msg_id, "output_index": out_idx, "content_index": 0, "delta": value}))?;
            }
            emit(done_ev, json!({"item_id": msg_id, "output_index": out_idx, "content_index": 0, (field): value}))?;
            emit("response.content_part.done", json!({"item_id": msg_id, "output_index": out_idx, "content_index": 0, "part": part}))?;
            emit("response.output_item.done", json!({"output_index": out_idx, "item": output_items[out_idx]}))?;
            out_idx += 1;
        }
        for (item_id, call_id, namespace, name, payload, is_custom) in &tool_calls_out {
            let initial_item = build_response_tool_call_item(
                item_id,
                call_id,
                namespace.as_deref(),
                name,
                "",
                "in_progress",
                *is_custom,
            );
            emit("response.output_item.added", json!({"output_index": out_idx, "item": initial_item}))?;
            let (delta_ev, done_ev, done_field) = if *is_custom {
                ("response.custom_tool_call_input.delta", "response.custom_tool_call_input.done", "input")
            } else {
                ("response.function_call_arguments.delta", "response.function_call_arguments.done", "arguments")
            };
            if !payload.is_empty() {
                emit(delta_ev, json!({"item_id": item_id, "output_index": out_idx, "delta": payload}))?;
            }
            emit(done_ev, json!({"item_id": item_id, "output_index": out_idx, (done_field): payload}))?;
            emit("response.output_item.done", json!({"output_index": out_idx, "item": output_items[out_idx]}))?;
            out_idx += 1;
        }
        emit(if incomplete.is_some() { "response.incomplete" } else { "response.completed" }, json!({"response": full_response}))?;
        Ok(("text/event-stream", sse))
    }
}

fn build_response_tool_call_item(
    item_id: &str,
    call_id: &str,
    namespace: Option<&str>,
    name: &str,
    payload: &str,
    status: &str,
    is_custom: bool,
) -> Value {
    let mut item = if is_custom {
        json!({
            "id": item_id,
            "type": "custom_tool_call",
            "status": status,
            "call_id": call_id,
            "name": name,
            "input": payload,
        })
    } else {
        json!({
            "id": item_id,
            "type": "function_call",
            "status": status,
            "call_id": call_id,
            "name": name,
            "arguments": payload,
        })
    };
    if let Some(ns) = normalize_namespace(namespace)
        && let Some(obj) = item.as_object_mut()
    {
        obj.insert("namespace".into(), Value::String(ns.to_string()));
    }
    item
}

fn extract_custom_tool_input(args: &str, wrapped: bool) -> String {
    if !wrapped {
        return args.to_string();
    }
    if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(args)
        && obj.len() == 1
        && let Some(Value::String(input)) = obj.remove("input")
    {
        return input;
    }
    args.to_string()
}

fn push_assistant_tool_call(messages: &mut Vec<Value>, tc: Value) {
    // CDR-6: Merge consecutive parallel tool calls into one assistant message's `tool_calls`.
    if let Some(Value::Object(prev)) = messages.last_mut()
        && prev.get("role").and_then(Value::as_str) == Some("assistant")
    {
        if let Some(Value::Array(arr)) = prev.get_mut("tool_calls") {
            arr.push(tc);
        } else {
            prev.insert("tool_calls".into(), Value::Array(vec![tc]));
        }
    } else {
        messages.push(json!({"role": "assistant", "content": null, "tool_calls": [tc]}));
    }
}

fn flatten_tool_output(raw: Option<&Value>) -> String {
    match raw {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) if !parts.is_empty() => {
            let texts: Option<Vec<&str>> = parts
                .iter()
                .map(|part| {
                    let obj = part.as_object()?;
                    let kind = obj.get("type").and_then(Value::as_str);
                    if matches!(kind, Some("input_text" | "output_text" | "text") | None) {
                        obj.get("text").and_then(Value::as_str)
                    } else {
                        None
                    }
                })
                .collect();
            match texts {
                Some(items) => items.join("\n"),
                None => serde_json::to_string(parts).unwrap_or_default(),
            }
        }
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
        None => String::new(),
    }
}

fn stringify_call_arguments(raw: Option<&Value>) -> String {
    match raw {
        Some(Value::String(s)) => s.clone(),
        Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
        _ => "{}".into(),
    }
}

fn translate_input_item(item: &Value, messages: &mut Vec<Value>) -> Result<(), DoorFailure> {
    if let Some(s) = item.as_str() { messages.push(json!({"role": "user", "content": s})); return Ok(()); }
    let obj = item.as_object().ok_or_else(|| DoorFailure::invalid("Each input item must be an object or string."))?;
    let req_str = |k: &str, msg: &str| {
        obj.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| DoorFailure::invalid(msg))
    };
    let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    match item_type {
        "function_call_output" | "custom_tool_call_output" => {
            let call_id = req_str("call_id", &format!("{item_type} requires call_id."))?;
            let content = flatten_tool_output(obj.get("output"));
            messages.push(json!({"role": "tool", "tool_call_id": call_id, "content": content}));
            return Ok(());
        }
        "function_call" => {
            let call_id = req_str("call_id", "function_call requires call_id.")?;
            let name = req_str("name", "function_call requires name.")?;
            let full_name = qualify_tool_name(obj.get("namespace").and_then(Value::as_str), name);
            let arguments = stringify_call_arguments(obj.get("arguments"));
            let tc = json!({"id": call_id, "type": "function", "function": {"name": full_name, "arguments": arguments}});
            push_assistant_tool_call(messages, tc);
            return Ok(());
        }
        "custom_tool_call" => {
            let call_id = req_str("call_id", "custom_tool_call requires call_id.")?;
            let name = req_str("name", "custom_tool_call requires name.")?;
            let full_name = qualify_tool_name(obj.get("namespace").and_then(Value::as_str), name);
            let arguments = match obj.get("input") {
                Some(Value::String(s)) => serde_json::to_string(&json!({"input": s})).unwrap_or_else(|_| "{}".into()),
                Some(Value::Object(_)) => stringify_call_arguments(obj.get("input")),
                Some(other) if !other.is_null() => {
                    serde_json::to_string(&json!({"input": other})).unwrap_or_else(|_| "{}".into())
                }
                _ => stringify_call_arguments(obj.get("arguments")),
            };
            let tc = json!({"id": call_id, "type": "function", "function": {"name": full_name, "arguments": arguments}});
            push_assistant_tool_call(messages, tc);
            return Ok(());
        }
        // Multi-turn OpenAI Responses clients replay prior `reasoning` and `additional_tools` items without a role.
        "reasoning" | "additional_tools" => return Ok(()),
        "item_reference" => return Err(DoorFailure::invalid(
            "item_reference requires provider-side storage, which Cloak disables. Pass full message items instead.",
        )),
        "input_text" | "text" if obj.get("role").is_none() => {
            if let Some(t) = obj.get("text").and_then(Value::as_str) {
                messages.push(json!({"role": "user", "content": t}));
                return Ok(());
            }
        }
        _ => {}
    }
    let role = req_str("role", "Each input message item requires a role.")?;
    if !matches!(role, "user" | "assistant" | "system" | "developer") {
        return Err(DoorFailure::invalid(format!("Unsupported input role: {role}.")));
    }
    // Normalize OpenAI Responses `developer` messages to `system` so local Jinja
    // chat templates (Inkling 2 Mini, Qwen, vMLX) accept Pi system prompts cleanly.
    let wire_role = if role == "developer" { "system" } else { role };
    messages.push(json!({"role": wire_role, "content": translate_content(obj.get("content"))?}));
    Ok(())
}

fn translate_content(raw: Option<&Value>) -> Result<Value, DoorFailure> {
    let Some(val) = raw else { return Ok(Value::String(String::new())); };
    if let Some(s) = val.as_str() { return Ok(Value::String(s.to_string())); }
    let Some(parts) = val.as_array() else { return Err(DoorFailure::invalid("Message content must be a string or array.")); };
    let mut out_parts = Vec::new();
    for pobj in parts.iter().filter_map(Value::as_object) {
        match pobj.get("type").and_then(Value::as_str) {
            Some("input_image") => {
                if let Some(url) = pobj.get("image_url").and_then(Value::as_str) && url.starts_with("data:") {
                    out_parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
                } else { return Err(DoorFailure::invalid("Send each image as a base64 data URI. Cloak sends no remote URLs.")); }
            }
            Some("refusal") => if let Some(t) = pobj.get("refusal").and_then(Value::as_str) {
                out_parts.push(json!({"type": "text", "text": t}));
            },
            _ => if let Some(t) = pobj.get("text").and_then(Value::as_str) {
                out_parts.push(json!({"type": "text", "text": t}));
            },
        }
    }
    Ok(flatten_single_text_part(out_parts))
}

fn normalize_namespace(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("functions"))
}

fn join_namespace(parent: Option<&str>, child: Option<&str>) -> Option<String> {
    match (normalize_namespace(parent), normalize_namespace(child)) {
        (None, None) => None,
        (Some(p), None) => Some(p.to_string()),
        (None, Some(c)) => Some(c.to_string()),
        (Some(p), Some(c)) => {
            let prefix = format!("{p}__");
            if c.starts_with(&prefix) {
                Some(c.to_string())
            } else {
                Some(format!("{prefix}{c}"))
            }
        }
    }
}

fn qualify_tool_name(namespace: Option<&str>, name: &str) -> String {
    match normalize_namespace(namespace) {
        Some(ns) => {
            let prefix = format!("{ns}__");
            if name.starts_with(&prefix) {
                name.to_string()
            } else {
                format!("{prefix}{name}")
            }
        }
        None => name.to_string(),
    }
}

fn combine_tool_description(ns: Option<&str>, tool_desc: Option<&str>, ns_desc: Option<&str>) -> Option<String> {
    let tool_d = tool_desc.map(str::trim).filter(|s| !s.is_empty());
    let ns_d = ns_desc.map(str::trim).filter(|s| !s.is_empty());
    let base = tool_d.or(ns_d);
    match (normalize_namespace(ns), base) {
        (Some(n), Some(d)) => {
            let tag = format!("[{n}]");
            if d.starts_with(&tag) {
                Some(d.to_string())
            } else {
                Some(format!("{tag} {d}"))
            }
        }
        (Some(n), None) => Some(format!("[{n}]")),
        (None, Some(d)) => Some(d.to_string()),
        (None, None) => None,
    }
}

fn default_custom_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "input": {"type": "string"}
        },
        "required": ["input"]
    })
}

fn build_custom_tool(
    obj: &Map<String, Value>,
    ns: Option<&str>,
    ns_desc: Option<&str>,
    bindings: &mut ResponseToolMap,
) -> Option<Value> {
    let raw_name = obj.get("name")?.as_str().filter(|s| !s.is_empty())?;
    let flat_name = qualify_tool_name(ns, raw_name);
    let (parameters, input_wrapper) = if let Some(p) = obj.get("parameters").filter(|v| v.is_object()) {
        (p.clone(), false)
    } else if let Some(fmt) = obj.get("format").and_then(Value::as_object) {
        if let Some(schema) = fmt.get("schema").filter(|v| v.is_object()) {
            (schema.clone(), false)
        } else if fmt.get("type").and_then(Value::as_str) == Some("object") {
            (Value::Object(fmt.clone()), false)
        } else {
            (default_custom_input_schema(), true)
        }
    } else {
        (default_custom_input_schema(), true)
    };
    let mut func = Map::from_iter([
        ("name".into(), Value::String(flat_name.clone())),
        ("parameters".into(), parameters),
    ]);
    let tool_desc = obj.get("description").and_then(Value::as_str);
    if let Some(desc) = combine_tool_description(ns, tool_desc, ns_desc) {
        func.insert("description".into(), Value::String(desc));
    }
    bindings.insert(
        flat_name,
        ResponseToolBinding {
            original_name: raw_name.to_string(),
            namespace: normalize_namespace(ns).map(str::to_string),
            is_custom: true,
            input_wrapper,
        },
    );
    Some(json!({"type": "function", "function": Value::Object(func)}))
}

fn build_function_tool(
    tool: &Value,
    obj: &Map<String, Value>,
    ns: Option<&str>,
    ns_desc: Option<&str>,
    bindings: &mut ResponseToolMap,
) -> Option<Value> {
    let mut built = if obj.get("function").is_some_and(Value::is_object) {
        tool.clone()
    } else {
        build_openai_function_tool(obj, "parameters")?
    };
    let func = built.get_mut("function")?.as_object_mut()?;
    let raw_name = func.get("name")?.as_str().filter(|s| !s.is_empty())?.to_string();
    let flat_name = qualify_tool_name(ns, &raw_name);
    func.insert("name".into(), Value::String(flat_name.clone()));
    let existing_desc = func.get("description").and_then(Value::as_str).map(str::to_string);
    if let Some(desc) = combine_tool_description(ns, existing_desc.as_deref(), ns_desc) {
        func.insert("description".into(), Value::String(desc));
    }
    if let Some(norm_ns) = normalize_namespace(ns) {
        bindings.insert(
            flat_name,
            ResponseToolBinding {
                original_name: raw_name,
                namespace: Some(norm_ns.to_string()),
                is_custom: false,
                input_wrapper: false,
            },
        );
    }
    Some(built)
}

fn flatten_tools(
    raw_tools: &[Value],
    ns: Option<&str>,
    ns_desc: Option<&str>,
    depth: usize,
    out: &mut Vec<Value>,
    bindings: &mut ResponseToolMap,
) {
    for tool in raw_tools {
        let Some(obj) = tool.as_object() else { continue };
        match obj.get("type").and_then(Value::as_str) {
            Some("namespace") => {
                if depth >= MAX_NAMESPACE_DEPTH {
                    continue;
                }
                let child_ns = join_namespace(ns, obj.get("name").and_then(Value::as_str));
                let child_desc = obj
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(ns_desc);
                if let Some(nested) = obj.get("tools").and_then(Value::as_array) {
                    flatten_tools(nested, child_ns.as_deref(), child_desc, depth + 1, out, bindings);
                }
            }
            Some("function") => {
                if let Some(item) = build_function_tool(tool, obj, ns, ns_desc, bindings) {
                    out.push(item);
                }
            }
            Some("custom") => {
                if let Some(item) = build_custom_tool(obj, ns, ns_desc, bindings) {
                    out.push(item);
                }
            }
            _ => {}
        }
    }
}

fn translate_tools(raw_tools: &[Value], bindings: &mut ResponseToolMap) -> Vec<Value> {
    let mut out = Vec::new();
    flatten_tools(raw_tools, None, None, 0, &mut out, bindings);
    out
}

fn translate_text_format(raw: &Value) -> Option<Value> {
    let obj = raw.as_object()?;
    match obj.get("type").and_then(Value::as_str)? {
        "json_object" => Some(json!({"type": "json_object"})),
        "json_schema" => {
            if obj.get("json_schema").is_some_and(Value::is_object) { return Some(raw.clone()); }
            let schema_obj: Map<String, Value> = ["name", "description", "schema", "strict"].into_iter()
                .filter_map(|k| obj.get(k).map(|v| (k.into(), v.clone()))).collect();
            (!schema_obj.is_empty()).then(|| json!({"type": "json_schema", "json_schema": Value::Object(schema_obj)}))
        }
        _ => None,
    }
}

fn translate_tool_choice(raw: &Value) -> Option<Value> {
    if let Some(s) = raw.as_str() { return matches!(s, "auto" | "none" | "required").then(|| Value::String(s.into())); }
    if raw["type"] == "allowed_tools" {
        let tools: Vec<_> = raw["tools"].as_array().into_iter().flatten().filter_map(named_tool_choice).collect();
        if tools.is_empty() { return Some(json!("none")); }
        return Some(json!({"type":"allowed_tools", "allowed_tools":{"mode":raw["mode"], "tools":tools}}));
    }
    named_tool_choice(raw)
}

fn named_tool_choice(raw: &Value) -> Option<Value> {
    let obj = raw.as_object()?;
    let kind = obj.get("type").and_then(Value::as_str)?;
    if !matches!(kind, "function" | "custom") { return None; }
    if obj.get("function").is_some_and(Value::is_object) { return Some(raw.clone()); }
    let name = obj.get("name")?.as_str().filter(|s| !s.is_empty())?;
    let full_name = qualify_tool_name(obj.get("namespace").and_then(Value::as_str), name);
    Some(json!({"type": "function", "function": {"name": full_name}}))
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
                {"type": "function_call", "call_id": "call_1b", "name": "read", "arguments": "{\"path\":\"README.md\"}"},
                {"type": "function_call_output", "call_id": "call_1", "output": "README.md"},
                {"type": "function_call_output", "call_id": "call_1b", "output": "# Cloak"}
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
        assert_eq!(oai["messages"][2]["tool_calls"].as_array().unwrap().len(), 2);
        assert_eq!(oai["messages"][2]["tool_calls"][0]["function"]["name"], "shell");
        assert_eq!(oai["messages"][2]["tool_calls"][1]["function"]["name"], "read");
        assert_eq!((&oai["messages"][3]["role"], &oai["messages"][4]["role"]), (&json!("tool"), &json!("tool")));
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

    #[test]
    fn normalizes_developer_role_and_round_trips_project_agent_tools_json_and_sse() {
        let req = serde_json::to_vec(&json!({
            "model": "inkling-mini-jangh2",
            "stream": true,
            "parallel_tool_calls": false,
            "input": [
                {"role": "developer", "content": "You are Cloak Agent running offline."},
                {"role": "user", "content": [{"type": "input_text", "text": "Read README.md"}]},
                {
                    "type": "function_call",
                    "id": "fc_0",
                    "call_id": "call_readme",
                    "name": "read_file",
                    "arguments": "{\"path\":\"README.md\"}",
                    "status": "completed"
                },
                {
                    "type": "function_call_output",
                    "call_id": "call_readme",
                    "output": "{\"file_ref\":\"fref_1\",\"content\":\"Run the tests with npm test.\\n\"}"
                }
            ],
            "tools": [{
                "type": "function",
                "name": "read_file",
                "description": "Read a project text file.",
                "parameters": {
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"],
                    "additionalProperties": false
                },
                "strict": false
            }],
            "tool_choice": "auto"
        }))
        .unwrap();
        let tr = ResponsesBridge::translate_request(&req).unwrap();
        assert_eq!(tr.requested_model, "inkling-mini-jangh2");
        assert!(tr.streaming);
        let oai: Value = serde_json::from_slice(&tr.openai_bytes).unwrap();
        assert_eq!(oai["messages"][0]["role"], "system");
        assert_eq!(oai["parallel_tool_calls"], false);
        assert_eq!(oai["tools"][0]["type"], "function");
        assert_eq!(oai["tools"][0]["function"]["name"], "read_file");
        assert_eq!(oai["messages"][2]["role"], "assistant");
        assert_eq!(oai["messages"][2]["tool_calls"][0]["id"], "call_readme");
        assert_eq!(oai["messages"][3]["role"], "tool");
        assert_eq!(oai["messages"][3]["tool_call_id"], "call_readme");

        let completion = serde_json::to_vec(&json!({
            "id": "chatcmpl-agent-1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_pkg",
                        "type": "function",
                        "function": {
                            "name": "read_file",
                            "arguments": "{\"path\":\"package.json\"}"
                        }
                    }]
                }
            }],
            "usage": {"prompt_tokens": 40, "completion_tokens": 12}
        }))
        .unwrap();
        let (ct, json_body) =
            ResponsesBridge::translate_response(&completion, "inkling-mini-jangh2", false).unwrap();
        assert_eq!(ct, "application/json");
        let parsed: Value = serde_json::from_slice(&json_body).unwrap();
        assert_eq!(parsed["output"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["output"][0]["type"], "function_call");
        assert_eq!(parsed["output"][0]["call_id"], "call_pkg");
        assert_eq!(parsed["output"][0]["name"], "read_file");
        assert_eq!(parsed["output"][0]["arguments"], "{\"path\":\"package.json\"}");

        let (sct, sse_body) =
            ResponsesBridge::translate_response(&completion, "inkling-mini-jangh2", true).unwrap();
        assert_eq!(sct, "text/event-stream");
        let sse = String::from_utf8(sse_body).unwrap();
        assert!(sse.contains("\"type\":\"function_call\""));
        assert!(sse.contains("\"call_id\":\"call_pkg\""));
        assert!(sse.contains("event: response.output_item.done"));
        assert!(sse.contains("event: response.completed"));
    }
}
