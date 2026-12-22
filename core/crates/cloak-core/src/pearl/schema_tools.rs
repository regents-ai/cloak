//! Bounded local JSON Schema validation, safe tool-call canonicalization/gating, and vision data URI validation.

use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::privacy_shield::PrivacyShield;

use super::PearlError;

pub const MAX_SCHEMA_DEPTH: usize = 32;
pub const MAX_SCHEMA_PATTERN_LEN: usize = 512;
pub const MAX_REGEX_SIZE_BYTES: usize = 256 * 1024;
pub const MAX_TOOL_ARGS_BYTES: usize = 256 * 1024;
pub const MAX_VISION_DATA_URI_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaValidationError {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaValidationResult {
    pub valid: bool,
    pub validated_by: String,
    pub errors: Vec<SchemaValidationError>,
}

pub fn validate_json_against_schema(value: &Value, schema: &Value) -> SchemaValidationResult {
    let mut errors = Vec::new();
    validate_node(value, schema, "$", 0, &mut errors);
    SchemaValidationResult { valid: errors.is_empty(), validated_by: "Cloak".into(), errors }
}

fn push_err(errors: &mut Vec<SchemaValidationError>, path: impl Into<String>, message: impl Into<String>) {
    errors.push(SchemaValidationError { path: path.into(), message: message.into() });
}

fn count_matching_branches(value: &Value, branches: &[Value], path: &str, depth: usize) -> usize {
    branches.iter().filter(|sub| {
        let mut tmp = Vec::new();
        validate_node(value, sub, path, depth + 1, &mut tmp);
        tmp.is_empty()
    }).count()
}

fn check_len_bounds(
    obj: &Map<String, Value>,
    len: u64,
    (min_k, max_k, label): (&str, &str, &str),
    path: &str,
    errors: &mut Vec<SchemaValidationError>,
) {
    if let Some(min) = obj.get(min_k).and_then(Value::as_u64) && len < min {
        push_err(errors, path, format!("{label} {len} < {min_k} {min}."));
    }
    if let Some(max) = obj.get(max_k).and_then(Value::as_u64) && len > max {
        push_err(errors, path, format!("{label} {len} > {max_k} {max}."));
    }
}

fn validate_node(value: &Value, schema: &Value, path: &str, depth: usize, errors: &mut Vec<SchemaValidationError>) {
    if depth > MAX_SCHEMA_DEPTH {
        return push_err(errors, path, format!("Schema nesting exceeded maximum depth ({MAX_SCHEMA_DEPTH})."));
    }
    let Some(obj) = schema.as_object() else {
        if schema == &Value::Bool(false) {
            push_err(errors, path, "Schema is false (all values disallowed).");
        }
        return;
    };
    if let Some(expected_type) = obj.get("type") {
        let ok = match expected_type {
            Value::String(t) => matches_json_type(value, t),
            Value::Array(arr) => arr.iter().filter_map(Value::as_str).any(|t| matches_json_type(value, t)),
            _ => true,
        };
        if !ok {
            return push_err(errors, path, format!("Expected JSON type {expected_type}."));
        }
    }
    if obj.get("const").is_some_and(|c| value != c) {
        push_err(errors, path, "Value does not match schema const.");
    }
    if obj.get("enum").and_then(Value::as_array).is_some_and(|vals| !vals.contains(value)) {
        push_err(errors, path, "Value is not in schema enum.");
    }
    if let Some(s) = value.as_str() {
        check_len_bounds(obj, s.chars().count() as u64, ("minLength", "maxLength", "String length"), path, errors);
        if let Some(pat) = obj.get("pattern").and_then(Value::as_str) {
            if pat.len() > MAX_SCHEMA_PATTERN_LEN {
                push_err(errors, path, format!("Schema pattern exceeds {MAX_SCHEMA_PATTERN_LEN} bytes (rejected)."));
            } else {
                match RegexBuilder::new(pat).size_limit(MAX_REGEX_SIZE_BYTES).dfa_size_limit(MAX_REGEX_SIZE_BYTES).build() {
                    Ok(re) if !re.is_match(s) => push_err(errors, path, "String does not match schema pattern."),
                    Ok(_) => {}
                    Err(_) => push_err(errors, path, "Schema regex pattern invalid or exceeded compile bounds (rejected)."),
                }
            }
        }
    }
    if let Some(n) = value.as_f64() {
        if let Some(min) = obj.get("minimum").and_then(Value::as_f64) && n < min {
            push_err(errors, path, format!("Number {n} < minimum {min}."));
        }
        if let Some(max) = obj.get("maximum").and_then(Value::as_f64) && n > max {
            push_err(errors, path, format!("Number {n} > maximum {max}."));
        }
    }
    if let Some(map) = value.as_object() {
        if let Some(req) = obj.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str).filter(|r| !map.contains_key(*r)) {
                push_err(errors, format!("{path}.{r}"), format!("Missing required property '{r}'."));
            }
        }
        let props = obj.get("properties").and_then(Value::as_object);
        let addl_disallowed = obj.get("additionalProperties") == Some(&Value::Bool(false));
        for (k, v) in map {
            let child_path = format!("{path}.{k}");
            if let Some(sub) = props.and_then(|p| p.get(k)) {
                validate_node(v, sub, &child_path, depth + 1, errors);
            } else if addl_disallowed {
                push_err(errors, child_path, format!("Additional property '{k}' is not allowed."));
            }
        }
    }
    if let Some(arr) = value.as_array() {
        check_len_bounds(obj, arr.len() as u64, ("minItems", "maxItems", "Array length"), path, errors);
        if let Some(item_schema) = obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                validate_node(item, item_schema, &format!("{path}[{idx}]"), depth + 1, errors);
            }
        }
    }
    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            validate_node(value, sub, path, depth + 1, errors);
        }
    }
    if let Some(any_of) = obj.get("anyOf").and_then(Value::as_array)
        && count_matching_branches(value, any_of, path, depth) == 0
    {
        push_err(errors, path, "Value did not satisfy any branch of anyOf.");
    }
    if let Some(one_of) = obj.get("oneOf").and_then(Value::as_array) {
        let count = count_matching_branches(value, one_of, path, depth);
        if count != 1 {
            push_err(errors, path, format!("Value matched {count} branches of oneOf (expected exactly 1)."));
        }
    }
}

fn matches_json_type(v: &Value, t: &str) -> bool {
    match t {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolRiskTier {
    ReadOnly,
    Mutating,
    HighRisk,
    SecretBearing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum ToolApprovalDecision {
    AutoAllowedReadOnly,
    PendingHumanApproval {
        #[serde(rename = "riskTier")]
        risk_tier: ToolRiskTier,
        reason: String,
    },
    Blocked { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallGateResult {
    pub tool_name: String,
    pub canonical_args_json: String,
    pub risk_tier: ToolRiskTier,
    pub decision: ToolApprovalDecision,
    #[serde(default)]
    pub schema_errors: Vec<SchemaValidationError>,
    #[serde(default)]
    pub detected_secret_kinds: Vec<String>,
}

fn gate_blocked(
    tool_name: String,
    canonical_args_json: impl Into<String>,
    risk_tier: ToolRiskTier,
    reason: impl Into<String>,
    schema_errors: Vec<SchemaValidationError>,
    detected_secret_kinds: Vec<String>,
) -> ToolCallGateResult {
    ToolCallGateResult {
        tool_name,
        canonical_args_json: canonical_args_json.into(),
        risk_tier,
        decision: ToolApprovalDecision::Blocked { reason: reason.into() },
        schema_errors,
        detected_secret_kinds,
    }
}

fn canonicalize_value(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), canonicalize_value(&map[k]))).collect())
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize_value).collect()),
        other => other.clone(),
    }
}

fn classify_tool_risk(name: &str, canonical_args: &str) -> ToolRiskTier {
    let (low, args_low) = (name.to_ascii_lowercase(), canonical_args.to_ascii_lowercase());
    const HIGH: &[&str] = &[
        "exec", "shell", "bash", "terminal", "delete", "rm", "drop", "transfer",
        "send_payment", "sign", "publish", "deploy", "sudo", "chmod", "chown", "curl", "wget",
    ];
    if HIGH.iter().any(|k| low.contains(k)) || args_low.contains("rm -rf") || args_low.contains("sudo ") {
        return ToolRiskTier::HighRisk;
    }
    const MUTATING: &[&str] = &[
        "write", "edit", "create", "update", "patch", "save", "set_",
        "put_", "post_", "commit", "push", "install", "move", "rename", "run",
    ];
    if MUTATING.iter().any(|k| low.contains(k)) { ToolRiskTier::Mutating } else { ToolRiskTier::ReadOnly }
}

pub fn canonicalize_and_gate_tool_call(
    name: &str,
    raw_args: &str,
    declared_schema: Option<&Value>,
) -> ToolCallGateResult {
    let clean_name = name.trim().to_string();
    let reject = |reason: String| gate_blocked(clean_name.clone(), "{}", ToolRiskTier::HighRisk, reason, Vec::new(), Vec::new());
    let valid_name = !clean_name.is_empty()
        && clean_name.len() <= 128
        && clean_name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'));
    if !valid_name {
        return reject("Invalid or unsafe tool name.".into());
    }
    if raw_args.len() > MAX_TOOL_ARGS_BYTES {
        return reject(format!("Tool arguments exceed {MAX_TOOL_ARGS_BYTES} byte limit."));
    }
    let parsed: Value = match serde_json::from_str::<Value>(if raw_args.trim().is_empty() { "{}" } else { raw_args }) {
        Ok(v) if v.is_object() => v,
        _ => return reject("Tool call arguments must be a valid JSON object.".into()),
    };
    let canonical = serde_json::to_string(&canonicalize_value(&parsed)).unwrap_or_else(|_| "{}".into());
    if let Some(schema) = declared_schema {
        let res = validate_json_against_schema(&parsed, schema);
        if !res.valid {
            return gate_blocked(
                clean_name, canonical, ToolRiskTier::HighRisk,
                "Tool call arguments failed local JSON Schema validation.", res.errors, Vec::new(),
            );
        }
    }
    let secret_kinds: Vec<String> = PrivacyShield::detect_secrets(&canonical).into_iter().map(|s| s.kind).collect();
    if !secret_kinds.is_empty() {
        let reason = format!("Blocked secret-bearing tool arguments ({}).", secret_kinds.join(", "));
        return gate_blocked(
            clean_name, "[redacted — contains detected secret]", ToolRiskTier::SecretBearing,
            reason, Vec::new(), secret_kinds,
        );
    }
    let risk_tier = classify_tool_risk(&clean_name, &canonical);
    let decision = match risk_tier {
        ToolRiskTier::ReadOnly => ToolApprovalDecision::AutoAllowedReadOnly,
        ToolRiskTier::Mutating | ToolRiskTier::HighRisk => ToolApprovalDecision::PendingHumanApproval {
            risk_tier,
            reason: format!("Tool '{clean_name}' requires explicit human approval before execution."),
        },
        ToolRiskTier::SecretBearing => ToolApprovalDecision::Blocked { reason: "Secret-bearing tool call blocked.".into() },
    };
    ToolCallGateResult {
        tool_name: clean_name, canonical_args_json: canonical, risk_tier, decision,
        schema_errors: Vec::new(), detected_secret_kinds: Vec::new(),
    }
}

/// Strictly allows inline base64 data URIs for local vision attachments; rejects arbitrary remote URLs.
pub fn validate_vision_image_data_uri(uri: &str) -> Result<(), PearlError> {
    const ALLOWED: &[&str] = &[
        "data:image/png;base64,", "data:image/jpeg;base64,",
        "data:image/webp;base64,", "data:image/gif;base64,",
    ];
    let trimmed = uri.trim();
    let Some(prefix) = ALLOWED.iter().find(|p| trimmed.starts_with(*p)) else {
        return Err(PearlError::BadRequest(
            "Pearl vision only accepts inline base64 data URIs (png/jpeg/webp/gif); remote image URLs are blocked.".into(),
        ));
    };
    if trimmed.len() > MAX_VISION_DATA_URI_BYTES {
        return Err(PearlError::BadRequest("Inline vision image exceeds 2 MiB limit.".into()));
    }
    if trimmed[prefix.len()..].is_empty() {
        return Err(PearlError::BadRequest("Inline vision image payload is empty.".into()));
    }
    Ok(())
}
