//! Byte-exact OpenGradient request canonicalization and local RSA-PSS-SHA256 verification.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ring::signature;
use serde_json::{Map, Value, json};

use super::OpenGradientError;
use crate::{credentials::keccak256, integration_kit::{encode_hex_0x, strip_0x}};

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

pub fn tee_id_for_der(spki_der: &[u8]) -> String { encode_hex_0x(&keccak256(spki_der)) }

pub fn split_model(model: &str) -> (String, String) {
    if let Some((prov, bare)) = model.split_once('/') && !bare.trim().is_empty() {
        return (bare.trim().to_string(), prov.trim().to_ascii_lowercase());
    }
    let m = model.trim().to_string();
    let prov = if m.starts_with("gpt") || m.starts_with("o3") || m.starts_with("o4") { "openai" }
        else if m.starts_with("claude") { "anthropic" }
        else if m.starts_with("gemini") { "google" }
        else if m.starts_with("grok") { "x-ai" }
        else { "unknown" };
    (m, prov.to_string())
}

fn canonical_user_content(content: &Value) -> Value {
    match content {
        Value::String(s) => Value::String(s.clone()),
        Value::Array(parts) => Value::Array(parts.iter().map(|part| {
            let Some(obj) = part.as_object() else { return json!({ "type": "text", "text": part.to_string() }); };
            if obj.get("type").and_then(Value::as_str) == Some("text") {
                return json!({ "type": "text", "text": obj.get("text").and_then(Value::as_str).unwrap_or("") });
            }
            let mut entry = Map::from_iter([("type".into(), obj.get("type").cloned().unwrap_or(Value::Null))]);
            if let Some(f) = obj.get("file").and_then(|f| f.get("filename")).or_else(|| obj.get("filename"))
                .and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                entry.insert("filename".into(), Value::String(f.into()));
            }
            Value::Object(entry)
        }).collect()),
        other => Value::String(other.to_string()),
    }
}

fn canonical_message(msg: &Value) -> Result<Value, OpenGradientError> {
    let obj = msg.as_object().ok_or_else(|| OpenGradientError::UnsupportedRequest("each message must be a JSON object".into()))?;
    let role = obj.get("role").and_then(Value::as_str).unwrap_or("");
    let get = |k: &str| obj.get(k).cloned().unwrap_or(Value::Null);
    match role {
        "system" | "developer" => Ok(json!({ "role": "system", "content": get("content") })),
        "user" => Ok(json!({ "role": "user", "content": canonical_user_content(obj.get("content").unwrap_or(&Value::Null)) })),
        "assistant" => {
            let content = obj.get("content").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!(""));
            let mut out = Map::from_iter([("role".into(), json!("assistant")), ("content".into(), content)]);
            if let Some(tcs) = obj.get("tool_calls").and_then(Value::as_array) && !tcs.is_empty() {
                let norm = tcs.iter().map(|tc| {
                    let f = tc.get("function");
                    json!({
                        "id": tc.get("id").and_then(Value::as_str).unwrap_or(""),
                        "type": tc.get("type").and_then(Value::as_str).unwrap_or("function"),
                        "function": {
                            "name": f.and_then(|x| x.get("name")).and_then(Value::as_str).unwrap_or(""),
                            "arguments": f.and_then(|x| x.get("arguments")).and_then(Value::as_str).unwrap_or(""),
                        }
                    })
                }).collect();
                out.insert("tool_calls".into(), Value::Array(norm));
            }
            Ok(Value::Object(out))
        }
        "tool" => Ok(json!({ "role": "tool", "content": get("content"), "tool_call_id": get("tool_call_id") })),
        "function" => Ok(json!({ "role": "function", "content": get("content"), "name": get("name") })),
        other => Err(OpenGradientError::UnsupportedRequest(format!("unknown message role '{other}'"))),
    }
}

/// Builds `(wire, canonical)` matching `opengradient-ohttp/_verify.py:build_inner_request`.
pub fn prepare_chat_call(body: &Value) -> Result<PreparedCall, OpenGradientError> {
    let unsup = |m: &str| OpenGradientError::UnsupportedRequest(m.into());
    let obj = body.as_object().ok_or_else(|| unsup("request body must be a JSON object"))?;
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| unsup("request is missing 'model'"))?;
    let messages = obj
        .get("messages")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| unsup("request is missing 'messages'"))?;
    if obj.get("n").and_then(Value::as_u64).is_some_and(|n| n != 1) { return Err(unsup("only n=1 is supported on OpenGradient")); }
    let (bare_model, upstream_provider) = split_model(model);
    let temp = obj.get("temperature").and_then(Value::as_f64).unwrap_or(0.0);
    let canon_msgs: Vec<Value> = messages.iter().map(canonical_message).collect::<Result<_, _>>()?;

    let mut canonical = Map::from_iter([
        ("model".into(), Value::String(bare_model.clone())),
        ("messages".into(), Value::Array(canon_msgs.clone())),
        ("temperature".into(), json!(temp)),
    ]);
    if let Some(mt) = obj.get("max_tokens").or_else(|| obj.get("max_completion_tokens")).filter(|v| !v.is_null()) {
        canonical.insert("max_tokens".into(), mt.clone());
    }
    for &field in SIGNED_OPTIONAL_FIELDS {
        if let Some(v) = obj.get(field) && is_truthy(v) {
            if field == "tools" && !v.is_array() { return Err(unsup("'tools' must be a JSON array")); }
            canonical.insert(field.into(), v.clone());
        }
    }
    if obj.get("web_search").and_then(Value::as_bool) == Some(true) { canonical.insert("web_search".into(), Value::Bool(true)); }
    if let Some(re) = obj.get("reasoning_effort").filter(|v| !v.is_null()) { canonical.insert("reasoning_effort".into(), re.clone()); }

    let mut wire = canonical.clone();
    // Restore original user message content (attachments) on wire; only hash strips attachment bytes.
    let wire_msgs = canon_msgs.into_iter().zip(messages.iter()).map(|(mut cm, orig)| {
        if cm.get("role").and_then(Value::as_str) == Some("user")
            && let (Some(m), Some(orig_c)) = (cm.as_object_mut(), orig.get("content"))
        {
            m.insert("content".into(), orig_c.clone());
        }
        cm
    }).collect();
    wire.insert("messages".into(), Value::Array(wire_msgs));
    for &field in WIRE_ONLY_FIELDS {
        if let Some(v) = obj.get(field).filter(|v| !v.is_null()) { wire.insert(field.into(), v.clone()); }
    }
    let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if stream { wire.insert("stream".into(), Value::Bool(true)); }
    Ok(PreparedCall { wire: Value::Object(wire), canonical: Value::Object(canonical), stream, bare_model, upstream_provider })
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

pub(crate) use crate::jcs::python_json_dumps_sorted;

pub fn response_content_for_hash(response_body: &Value) -> String {
    let choice = response_body.get("choices").and_then(Value::as_array).and_then(|a| a.first());
    let Some(msg) = choice.and_then(|c| c.get("message")).and_then(Value::as_object) else { return String::new(); };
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
        Some(Value::Array(parts)) => parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect(),
        _ => String::new(),
    }
}

fn verify_err(msg: impl Into<String>) -> OpenGradientError { OpenGradientError::VerificationFailed(msg.into()) }

/// Extracts raw `RSAPublicKey` DER SEQUENCE from an ASN.1 SubjectPublicKeyInfo (SPKI) DER blob.
pub fn extract_rsa_pubkey_from_spki(spki_der: &[u8]) -> Result<&[u8], OpenGradientError> {
    let (tag, body, rem) = read_der_tlv(spki_der)?;
    if tag != 0x30 || !rem.is_empty() { return Err(verify_err("SPKI outer tag is not SEQUENCE")); }
    let (alg_tag, _, rest) = read_der_tlv(body)?;
    if alg_tag != 0x30 { return Err(verify_err("SPKI missing AlgorithmIdentifier")); }
    let (bs_tag, bs_val, trailing) = read_der_tlv(rest)?;
    if bs_tag != 0x03 || !trailing.is_empty() || bs_val.len() < 2 || bs_val[0] != 0x00 {
        return Err(verify_err("SPKI missing valid subjectPublicKey BIT STRING"));
    }
    Ok(&bs_val[1..])
}

fn read_der_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), OpenGradientError> {
    let &tag = input.first().ok_or_else(|| verify_err("truncated DER tag"))?;
    let &lb = input.get(1).ok_or_else(|| verify_err("truncated DER length"))?;
    let (len, hdr) = if lb & 0x80 == 0 {
        (usize::from(lb), 2)
    } else {
        let count = usize::from(lb & 0x7f);
        if count == 0 || count > 4 || input.len() < 2 + count { return Err(verify_err("invalid DER length encoding")); }
        (input[2..2 + count].iter().fold(0usize, |a, &b| (a << 8) | usize::from(b)), 2 + count)
    };
    let end = hdr.checked_add(len).ok_or_else(|| verify_err("DER length overflow"))?;
    let val = input.get(hdr..end).ok_or_else(|| verify_err("DER value truncated"))?;
    Ok((tag, val, &input[end..]))
}

fn check_hex_eq(a: &str, b: &str, msg: impl FnOnce() -> String) -> Result<(), OpenGradientError> {
    if !strip_0x(a).eq_ignore_ascii_case(strip_0x(b)) { return Err(verify_err(msg())); }
    Ok(())
}

/// Cryptographically verifies a decrypted TEE response against the on-chain registry key.
pub fn verify_tee_response(
    canonical_request: &Value,
    response_body: &Value,
    response_content: &str,
    signing_key_spki_der: &[u8],
    expected_tee_id: &str,
) -> Result<VerifiedTeeProof, OpenGradientError> {
    let req_str = |k: &str| {
        response_body
            .get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| verify_err(format!("response missing required string '{k}'")))
    };
    let (sig_b64, rep_req) = (req_str("tee_signature")?, req_str("tee_request_hash")?);
    let (rep_out, rep_tee) = (req_str("tee_output_hash")?, req_str("tee_id")?);
    let timestamp = match response_body.get("tee_timestamp") {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.parse::<u64>().ok(),
        _ => None,
    }.ok_or_else(|| verify_err("response missing integer 'tee_timestamp'"))?;

    let key_tee = tee_id_for_der(signing_key_spki_der);
    check_hex_eq(rep_tee, &key_tee, || format!("tee_id mismatch: response claims {rep_tee}, registry key is {key_tee}"))?;
    check_hex_eq(rep_tee, expected_tee_id, || {
        format!("tee_id mismatch: response claims {rep_tee}, request was sealed to {expected_tee_id}")
    })?;
    let computed_req = keccak256(python_json_dumps_sorted(canonical_request).as_bytes());
    let computed_req_hex = hex::encode(computed_req);
    check_hex_eq(&computed_req_hex, rep_req, || format!("request hash mismatch (computed {computed_req_hex}, signed {rep_req})"))?;
    let computed_out = keccak256(response_content.as_bytes());
    let computed_out_hex = hex::encode(computed_out);
    check_hex_eq(&computed_out_hex, rep_out, || format!("output hash mismatch (computed {computed_out_hex}, signed {rep_out})"))?;

    let mut preimage = [0u8; 96];
    preimage[0..32].copy_from_slice(&computed_req);
    preimage[32..64].copy_from_slice(&computed_out);
    preimage[88..96].copy_from_slice(&timestamp.to_be_bytes());
    let sig_bytes = BASE64.decode(sig_b64.trim()).map_err(|_| verify_err("tee_signature is not valid base64"))?;
    let rsa_der = extract_rsa_pubkey_from_spki(signing_key_spki_der)?;
    signature::UnparsedPublicKey::new(&signature::RSA_PSS_2048_8192_SHA256, rsa_der)
        .verify(&keccak256(&preimage), &sig_bytes)
        .map_err(|_| verify_err("RSA-PSS-SHA256 enclave signature verification failed"))?;
    Ok(VerifiedTeeProof {
        tee_id: rep_tee.to_string(), request_hash: computed_req_hex,
        output_hash: computed_out_hex, timestamp, signature_b64: sig_b64.to_string(),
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
    let text = std::str::from_utf8(sse_bytes).map_err(|_| verify_err("decrypted SSE stream is not valid UTF-8"))?;
    let (mut content, mut tool_calls) = (String::new(), BTreeMap::<usize, Value>::new());
    let (mut last_finish, mut verified) = (None::<String>, None);

    for raw_line in text.split('\n') {
        let Some(payload) = raw_line.trim().strip_prefix("data:").map(str::trim).filter(|s| !s.is_empty()) else { continue };
        if payload == "[DONE]" {
            if verified.is_none() { return Err(verify_err("stream reached [DONE] without signed final frame")); }
            break;
        }
        let Ok(frame) = serde_json::from_str::<Value>(payload) else { continue };
        if let Some(err) = frame.get("error") && !err.is_null() {
            return Err(OpenGradientError::upstream(502, "tee_stream_error", err.to_string()));
        }
        let choice = frame.get("choices").and_then(Value::as_array).and_then(|a| a.first());
        let delta = choice.and_then(|c| c.get("delta"));
        let delta_text = flatten_content(delta.and_then(|d| d.get("content")));
        let delta_tcs = delta.and_then(|d| d.get("tool_calls")).and_then(Value::as_array);
        if verified.is_some() {
            if !delta_text.is_empty() || delta_tcs.is_some_and(|a| !a.is_empty()) {
                return Err(verify_err("stream carried content after TEE signed final frame"));
            }
            continue;
        }
        content.push_str(&delta_text);
        if let Some(fr) = choice.and_then(|c| c.get("finish_reason")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            last_finish = Some(fr.to_string());
        }
        for f in delta_tcs.into_iter().flatten() {
            let idx = f.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let slot = tool_calls.entry(idx).or_insert_with(|| {
                json!({"id":"","type":"function","function":{"name":"","arguments":""}})
            });
            if let Some(id) = f.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) { slot["id"] = json!(id); }
            if let Some(ty) = f.get("type").and_then(Value::as_str).filter(|s| !s.is_empty()) { slot["type"] = json!(ty); }
            if let Some(name) = f.pointer("/function/name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                slot["function"]["name"] = json!(name);
            }
            if let Some(args) = f.pointer("/function/arguments").and_then(Value::as_str) {
                let prev = slot["function"]["arguments"].as_str().unwrap_or("");
                slot["function"]["arguments"] = json!(format!("{prev}{args}"));
            }
        }
        if frame.get("tee_signature").and_then(Value::as_str).is_some()
            || frame.get("tee_output_hash").and_then(Value::as_str).is_some()
        {
            let eff = choice.and_then(|c| c.get("finish_reason")).and_then(Value::as_str).or(last_finish.as_deref());
            let signed_content = if eff == Some("tool_calls") && !tool_calls.is_empty() {
                python_json_dumps_sorted(&Value::Array(tool_calls.values().cloned().collect()))
            } else {
                content.clone()
            };
            let proof = verify_tee_response(canonical_request, &frame, &signed_content, signing_key_spki_der, expected_tee_id)?;
            verified = Some((frame, proof));
        }
    }
    let (final_frame, proof) = verified.ok_or_else(|| verify_err("stream ended without TEE signed final frame"))?;
    Ok((content, tool_calls.into_values().collect(), last_finish, final_frame, proof))
}
