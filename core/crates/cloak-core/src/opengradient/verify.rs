//! Byte-exact OpenGradient request canonicalization and local RSA-PSS-SHA256 verification.
//!
//! Mirrors `opengradient-ohttp/_verify.py` and `tee-gateway` signing:
//!   - `tee_id = "0x" + hex(keccak256(spki_der))`
//!   - `request_hash = keccak256(python_json_dumps_sorted(canonical_request))`
//!   - `output_hash  = keccak256(response_content_utf8)`
//!   - `msg_hash     = keccak256(request_hash_32 || output_hash_32 || uint256_be(timestamp))`
//!   - Verify `RSA-PSS-SHA256(salt_length=32)` via `ring` over `msg_hash` using registry SPKI key.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ring::signature;
use serde_json::{Map, Value, json};

use super::OpenGradientError;
use crate::credentials::keccak256;

const SIGNED_OPTIONAL_FIELDS: &[&str] = &["stop", "tools", "response_format", "aspect_ratio", "resolution"];
const WIRE_ONLY_FIELDS: &[&str] = &["tool_choice"];

#[derive(Debug, Clone)]
pub struct PreparedCall {
    pub wire: Value,
    pub canonical: Value,
    pub stream: bool,
    pub bare_model: String,
    pub upstream_provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedTeeProof {
    pub tee_id: String,
    pub request_hash: String,
    pub output_hash: String,
    pub timestamp: u64,
    pub signature_b64: String,
}

pub fn tee_id_for_der(spki_der: &[u8]) -> String {
    format!("0x{}", hex::encode(keccak256(spki_der)))
}

pub fn split_model(model: &str) -> (String, String) {
    if let Some((prov, bare)) = model.split_once('/') && !bare.trim().is_empty() {
        return (bare.trim().to_string(), prov.trim().to_ascii_lowercase());
    }
    let m = model.trim().to_string();
    let inferred = if m.starts_with("gpt") || m.starts_with("o3") || m.starts_with("o4") {
        "openai"
    } else if m.starts_with("claude") {
        "anthropic"
    } else if m.starts_with("gemini") {
        "google"
    } else if m.starts_with("grok") {
        "x-ai"
    } else {
        "unknown"
    };
    (m, inferred.to_string())
}

fn canonical_user_content(content: &Value) -> Value {
    match content {
        Value::String(s) => Value::String(s.clone()),
        Value::Array(parts) => {
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                if let Some(obj) = part.as_object() {
                    if obj.get("type").and_then(Value::as_str) == Some("text") {
                        let txt = obj.get("text").and_then(Value::as_str).unwrap_or("");
                        out.push(json!({ "type": "text", "text": txt }));
                    } else {
                        let mut entry = Map::new();
                        entry.insert("type".into(), obj.get("type").cloned().unwrap_or(Value::Null));
                        let fname = obj
                            .get("file")
                            .and_then(Value::as_object)
                            .and_then(|f| f.get("filename"))
                            .or_else(|| obj.get("filename"))
                            .and_then(Value::as_str);
                        if let Some(f) = fname && !f.is_empty() {
                            entry.insert("filename".into(), Value::String(f.into()));
                        }
                        out.push(Value::Object(entry));
                    }
                } else {
                    out.push(json!({ "type": "text", "text": part.to_string() }));
                }
            }
            Value::Array(out)
        }
        other => Value::String(other.to_string()),
    }
}

fn canonical_message(msg: &Value) -> Result<Value, OpenGradientError> {
    let obj = msg.as_object().ok_or_else(|| OpenGradientError::UnsupportedRequest("each message must be a JSON object".into()))?;
    let role = obj.get("role").and_then(Value::as_str).unwrap_or("");
    match role {
        "system" | "developer" => Ok(json!({ "role": "system", "content": obj.get("content").cloned().unwrap_or(Value::Null) })),
        "user" => Ok(json!({ "role": "user", "content": canonical_user_content(obj.get("content").unwrap_or(&Value::Null)) })),
        "assistant" => {
            let mut out = Map::new();
            out.insert("role".into(), Value::String("assistant".into()));
            let content = match obj.get("content") {
                Some(Value::String(s)) => Value::String(s.clone()),
                Some(v) if !v.is_null() => v.clone(),
                _ => Value::String(String::new()),
            };
            out.insert("content".into(), content);
            if let Some(tcs) = obj.get("tool_calls").and_then(Value::as_array) && !tcs.is_empty() {
                let norm: Vec<Value> = tcs
                    .iter()
                    .map(|tc| {
                        let fn_obj = tc.get("function").and_then(Value::as_object);
                        json!({
                            "id": tc.get("id").and_then(Value::as_str).unwrap_or(""),
                            "type": tc.get("type").and_then(Value::as_str).unwrap_or("function"),
                            "function": {
                                "name": fn_obj.and_then(|f| f.get("name")).and_then(Value::as_str).unwrap_or(""),
                                "arguments": fn_obj.and_then(|f| f.get("arguments")).and_then(Value::as_str).unwrap_or(""),
                            }
                        })
                    })
                    .collect();
                out.insert("tool_calls".into(), Value::Array(norm));
            }
            Ok(Value::Object(out))
        }
        "tool" => Ok(json!({
            "role": "tool",
            "content": obj.get("content").cloned().unwrap_or(Value::Null),
            "tool_call_id": obj.get("tool_call_id").cloned().unwrap_or(Value::Null),
        })),
        "function" => Ok(json!({
            "role": "function",
            "content": obj.get("content").cloned().unwrap_or(Value::Null),
            "name": obj.get("name").cloned().unwrap_or(Value::Null),
        })),
        other => Err(OpenGradientError::UnsupportedRequest(format!("unknown message role '{other}'"))),
    }
}

/// Builds `(wire, canonical)` matching `opengradient-ohttp/_verify.py:build_inner_request`.
pub fn prepare_chat_call(body: &Value) -> Result<PreparedCall, OpenGradientError> {
    let obj = body.as_object().ok_or_else(|| OpenGradientError::UnsupportedRequest("request body must be a JSON object".into()))?;
    let model = obj.get("model").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
        .ok_or_else(|| OpenGradientError::UnsupportedRequest("request is missing 'model'".into()))?;
    let messages = obj.get("messages").and_then(Value::as_array).filter(|a| !a.is_empty())
        .ok_or_else(|| OpenGradientError::UnsupportedRequest("request is missing 'messages'".into()))?;
    if let Some(n) = obj.get("n").and_then(Value::as_u64) && n != 1 {
        return Err(OpenGradientError::UnsupportedRequest("only n=1 is supported on OpenGradient".into()));
    }
    let (bare_model, upstream_provider) = split_model(model);
    let temp = obj.get("temperature").and_then(Value::as_f64).unwrap_or(0.0);
    let canon_msgs: Vec<Value> = messages.iter().map(canonical_message).collect::<Result<_, _>>()?;

    let mut canonical = Map::new();
    canonical.insert("model".into(), Value::String(bare_model.clone()));
    canonical.insert("messages".into(), Value::Array(canon_msgs.clone()));
    canonical.insert("temperature".into(), json!(temp));

    if let Some(mt) = obj.get("max_tokens").or_else(|| obj.get("max_completion_tokens")).filter(|v| !v.is_null()) {
        canonical.insert("max_tokens".into(), mt.clone());
    }
    for &field in SIGNED_OPTIONAL_FIELDS {
        if let Some(v) = obj.get(field) && is_truthy(v) {
            if field == "tools" && !v.is_array() {
                return Err(OpenGradientError::UnsupportedRequest("'tools' must be a JSON array".into()));
            }
            canonical.insert(field.into(), v.clone());
        }
    }
    if obj.get("web_search").and_then(Value::as_bool) == Some(true) {
        canonical.insert("web_search".into(), Value::Bool(true));
    }
    if let Some(re) = obj.get("reasoning_effort").filter(|v| !v.is_null()) {
        canonical.insert("reasoning_effort".into(), re.clone());
    }

    let mut wire = canonical.clone();
    // Restore original user message content (attachments) on wire; only hash strips attachment bytes.
    let wire_msgs: Vec<Value> = canon_msgs
        .into_iter()
        .zip(messages.iter())
        .map(|(mut cm, orig)| {
            if cm.get("role").and_then(Value::as_str) == Some("user")
                && let Some(m) = cm.as_object_mut()
                && let Some(orig_content) = orig.get("content")
            {
                m.insert("content".into(), orig_content.clone());
            }
            cm
        })
        .collect();
    wire.insert("messages".into(), Value::Array(wire_msgs));
    for &field in WIRE_ONLY_FIELDS {
        if let Some(v) = obj.get(field).filter(|v| !v.is_null()) {
            wire.insert(field.into(), v.clone());
        }
    }
    let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if stream {
        wire.insert("stream".into(), Value::Bool(true));
    }

    Ok(PreparedCall {
        wire: Value::Object(wire),
        canonical: Value::Object(canonical),
        stream,
        bare_model,
        upstream_provider,
    })
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
    }
}

/// Emits exact Python `json.dumps(value, sort_keys=True)` output: `", "` and `": "` separators,
/// ASCII-escaped `\uXXXX` (including surrogate pairs), and lexicographically sorted object keys.
pub fn python_json_dumps_sorted(v: &Value) -> String {
    let mut out = String::new();
    write_py_json(v, &mut out);
    out
}

fn write_py_json(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(f) = n.as_f64() {
                let s = format!("{f}");
                out.push_str(&s);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    out.push_str(".0");
                }
            }
        }
        Value::String(s) => write_py_escaped_str(s, out),
        Value::Array(arr) => {
            out.push('[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 { out.push_str(", "); }
                write_py_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            out.push('{');
            for (i, (k, val)) in sorted.into_iter().enumerate() {
                if i > 0 { out.push_str(", "); }
                write_py_escaped_str(k, out);
                out.push_str(": ");
                write_py_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_py_escaped_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) <= 0x7f => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
        }
    }
    out.push('"');
}

pub fn response_content_for_hash(response_body: &Value) -> String {
    let choice = response_body.get("choices").and_then(Value::as_array).and_then(|a| a.first());
    let Some(msg) = choice.and_then(|c| c.get("message")).and_then(Value::as_object) else {
        return String::new();
    };
    if choice.and_then(|c| c.get("finish_reason")).and_then(Value::as_str) == Some("tool_calls")
        && let Some(tcs) = msg.get("tool_calls").filter(|v| v.is_array())
    {
        return python_json_dumps_sorted(tcs);
    }
    flatten_content(msg.get("content"))
}

pub fn flatten_content(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .map(|p| p.get("text").and_then(Value::as_str).unwrap_or(""))
            .collect::<String>(),
        _ => String::new(),
    }
}

/// Extracts raw `RSAPublicKey` DER SEQUENCE from an ASN.1 SubjectPublicKeyInfo (SPKI) DER blob.
pub fn extract_rsa_pubkey_from_spki(spki_der: &[u8]) -> Result<&[u8], OpenGradientError> {
    let (tag, body, rem) = read_der_tlv(spki_der)?;
    if tag != 0x30 || !rem.is_empty() {
        return Err(OpenGradientError::VerificationFailed("SPKI outer tag is not SEQUENCE".into()));
    }
    // First element: AlgorithmIdentifier SEQUENCE
    let (alg_tag, _, rest) = read_der_tlv(body)?;
    if alg_tag != 0x30 {
        return Err(OpenGradientError::VerificationFailed("SPKI missing AlgorithmIdentifier".into()));
    }
    // Second element: BIT STRING (leading 0x00 unused-bits byte + RSAPublicKey SEQUENCE)
    let (bs_tag, bs_val, trailing) = read_der_tlv(rest)?;
    if bs_tag != 0x03 || !trailing.is_empty() || bs_val.len() < 2 || bs_val[0] != 0x00 {
        return Err(OpenGradientError::VerificationFailed("SPKI missing valid subjectPublicKey BIT STRING".into()));
    }
    Ok(&bs_val[1..])
}

fn read_der_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), OpenGradientError> {
    let &tag = input.first().ok_or_else(|| OpenGradientError::VerificationFailed("truncated DER tag".into()))?;
    let &len_byte = input.get(1).ok_or_else(|| OpenGradientError::VerificationFailed("truncated DER length".into()))?;
    let (len, hdr_len) = if len_byte & 0x80 == 0 {
        (usize::from(len_byte), 2)
    } else {
        let count = usize::from(len_byte & 0x7f);
        if count == 0 || count > 4 || input.len() < 2 + count {
            return Err(OpenGradientError::VerificationFailed("invalid DER length encoding".into()));
        }
        let mut l = 0usize;
        for &b in &input[2..2 + count] {
            l = (l << 8) | usize::from(b);
        }
        (l, 2 + count)
    };
    let end = hdr_len.checked_add(len).ok_or_else(|| OpenGradientError::VerificationFailed("DER length overflow".into()))?;
    let val = input.get(hdr_len..end).ok_or_else(|| OpenGradientError::VerificationFailed("DER value truncated".into()))?;
    Ok((tag, val, &input[end..]))
}

fn norm_hex(s: &str) -> String {
    s.trim().strip_prefix("0x").or_else(|| s.trim().strip_prefix("0X")).unwrap_or(s.trim()).to_ascii_lowercase()
}

/// Cryptographically verifies a decrypted TEE response against the on-chain registry key.
pub fn verify_tee_response(
    canonical_request: &Value,
    response_body: &Value,
    response_content: &str,
    signing_key_spki_der: &[u8],
    expected_tee_id: &str,
) -> Result<VerifiedTeeProof, OpenGradientError> {
    let req_str = |k: &str| -> Result<&str, OpenGradientError> {
        response_body.get(k).and_then(Value::as_str).ok_or_else(|| {
            OpenGradientError::VerificationFailed(format!("response missing required string '{k}'"))
        })
    };
    let signature_b64 = req_str("tee_signature")?;
    let reported_req_hash = req_str("tee_request_hash")?;
    let reported_out_hash = req_str("tee_output_hash")?;
    let reported_tee_id = req_str("tee_id")?;
    let timestamp = match response_body.get("tee_timestamp") {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.parse::<u64>().ok(),
        _ => None,
    }
    .ok_or_else(|| OpenGradientError::VerificationFailed("response missing integer 'tee_timestamp'".into()))?;

    let key_tee_id = tee_id_for_der(signing_key_spki_der);
    if norm_hex(reported_tee_id) != norm_hex(&key_tee_id) {
        return Err(OpenGradientError::VerificationFailed(format!(
            "tee_id mismatch: response claims {reported_tee_id}, registry signing key is {key_tee_id}"
        )));
    }
    if norm_hex(reported_tee_id) != norm_hex(expected_tee_id) {
        return Err(OpenGradientError::VerificationFailed(format!(
            "tee_id mismatch: response claims {reported_tee_id}, request was sealed to {expected_tee_id}"
        )));
    }

    let canon_json = python_json_dumps_sorted(canonical_request);
    let computed_req = keccak256(canon_json.as_bytes());
    let computed_req_hex = hex::encode(computed_req);
    if computed_req_hex != norm_hex(reported_req_hash) {
        return Err(OpenGradientError::VerificationFailed(format!(
            "request hash mismatch (computed {computed_req_hex}, signed {reported_req_hash})"
        )));
    }

    let computed_out = keccak256(response_content.as_bytes());
    let computed_out_hex = hex::encode(computed_out);
    if computed_out_hex != norm_hex(reported_out_hash) {
        return Err(OpenGradientError::VerificationFailed(format!(
            "output hash mismatch (computed {computed_out_hex}, signed {reported_out_hash})"
        )));
    }

    let mut preimage = [0u8; 96];
    preimage[0..32].copy_from_slice(&computed_req);
    preimage[32..64].copy_from_slice(&computed_out);
    preimage[88..96].copy_from_slice(&timestamp.to_be_bytes());
    let msg_hash = keccak256(&preimage);

    let sig_bytes = BASE64
        .decode(signature_b64.trim())
        .map_err(|_| OpenGradientError::VerificationFailed("tee_signature is not valid base64".into()))?;
    let rsa_der = extract_rsa_pubkey_from_spki(signing_key_spki_der)?;
    let verifier = signature::UnparsedPublicKey::new(&signature::RSA_PSS_2048_8192_SHA256, rsa_der);
    verifier
        .verify(&msg_hash, &sig_bytes)
        .map_err(|_| OpenGradientError::VerificationFailed("RSA-PSS-SHA256 enclave signature verification failed".into()))?;

    Ok(VerifiedTeeProof {
        tee_id: reported_tee_id.to_string(),
        request_hash: computed_req_hex,
        output_hash: computed_out_hex,
        timestamp,
        signature_b64: signature_b64.to_string(),
    })
}

pub type VerifiedSseStream = (String, Vec<Value>, Option<String>, Value, VerifiedTeeProof);

/// Parses a decrypted SSE stream (buffered via `verify_before_release`) and verifies the final signed frame.
pub fn parse_and_verify_sse_stream(
    canonical_request: &Value,
    sse_bytes: &[u8],
    signing_key_spki_der: &[u8],
    expected_tee_id: &str,
) -> Result<VerifiedSseStream, OpenGradientError> {
    let text = std::str::from_utf8(sse_bytes)
        .map_err(|_| OpenGradientError::VerificationFailed("decrypted SSE stream is not valid UTF-8".into()))?;
    let mut content = String::new();
    let mut tool_calls: BTreeMap<usize, Value> = BTreeMap::new();
    let mut last_finish_reason: Option<String> = None;
    let mut verified: Option<(Value, VerifiedTeeProof)> = None;

    for raw_line in text.split('\n') {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("data:") else { continue };
        let payload = rest.trim();
        if payload.is_empty() { continue; }
        if payload == "[DONE]" {
            if verified.is_none() {
                return Err(OpenGradientError::VerificationFailed("stream reached [DONE] without signed final frame".into()));
            }
            break;
        }
        let Ok(frame) = serde_json::from_str::<Value>(payload) else { continue };
        if let Some(err) = frame.get("error") && !err.is_null() {
            return Err(OpenGradientError::Upstream {
                status: 502,
                code: "tee_stream_error".into(),
                message: err.to_string(),
                retryable: false,
            });
        }
        let choice = frame.get("choices").and_then(Value::as_array).and_then(|a| a.first());
        let delta = choice.and_then(|c| c.get("delta"));
        let delta_text = flatten_content(delta.and_then(|d| d.get("content")));
        let delta_tcs = delta.and_then(|d| d.get("tool_calls")).and_then(Value::as_array);
        if verified.is_some() {
            if !delta_text.is_empty() || delta_tcs.is_some_and(|a| !a.is_empty()) {
                return Err(OpenGradientError::VerificationFailed("stream carried content after TEE signed final frame".into()));
            }
            continue;
        }
        content.push_str(&delta_text);
        if let Some(fr) = choice.and_then(|c| c.get("finish_reason")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            last_finish_reason = Some(fr.to_string());
        }
        if let Some(frags) = delta_tcs {
            for f in frags {
                let idx = f.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let slot = tool_calls.entry(idx).or_insert_with(|| json!({"id":"","type":"function","function":{"name":"","arguments":""}}));
                if let Some(id) = f.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) { slot["id"] = json!(id); }
                if let Some(ty) = f.get("type").and_then(Value::as_str).filter(|s| !s.is_empty()) { slot["type"] = json!(ty); }
                if let Some(name) = f.pointer("/function/name").and_then(Value::as_str).filter(|s| !s.is_empty()) { slot["function"]["name"] = json!(name); }
                if let Some(args) = f.pointer("/function/arguments").and_then(Value::as_str) {
                    let prev = slot["function"]["arguments"].as_str().unwrap_or("").to_string();
                    slot["function"]["arguments"] = json!(format!("{prev}{args}"));
                }
            }
        }
        if frame.get("tee_signature").and_then(Value::as_str).is_some()
            || frame.get("tee_output_hash").and_then(Value::as_str).is_some()
        {
            let eff_finish = choice
                .and_then(|c| c.get("finish_reason"))
                .and_then(Value::as_str)
                .or(last_finish_reason.as_deref());
            let signed_content = if eff_finish == Some("tool_calls") && !tool_calls.is_empty() {
                let ordered: Vec<Value> = tool_calls.values().cloned().collect();
                python_json_dumps_sorted(&Value::Array(ordered))
            } else {
                content.clone()
            };
            let proof = verify_tee_response(canonical_request, &frame, &signed_content, signing_key_spki_der, expected_tee_id)?;
            verified = Some((frame, proof));
        }
    }

    let (final_frame, proof) = verified.ok_or_else(|| {
        OpenGradientError::VerificationFailed("stream ended without TEE signed final frame".into())
    })?;
    let ordered_tool_calls: Vec<Value> = tool_calls.into_values().collect();
    Ok((content, ordered_tool_calls, last_finish_reason, final_frame, proof))
}
