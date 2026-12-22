//! Provider-specific trust scopes, cryptographic receipt checks, and fail-closed
//! Incognito capability gating.

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use super::{
    OrbioError, OrbioEvidenceScope, OrbioServingProvider, OrbioVerificationOutcome,
    OrbioVerificationReceipt,
};
use crate::task_grant::CostStatus;

/// Canonical per-provider trust scope mirroring `@orbiodotso/incognito@0.1.0-alpha.9`.
/// Strictly preserves `key_custody_appraised: false`.
pub fn trust_scope_for(provider: OrbioServingProvider) -> OrbioEvidenceScope {
    let (sw, key_src, upstream, pinned, note) = match provider {
        OrbioServingProvider::Phala => (
            "phala", "https://inference.phala.com", "attested-gateway-assertion", false,
            "Phala gateway attestation, boot policy, and signed session receipt verified locally. \
             Account billing stays linked to Orbio; key custody is not appraised.",
        ),
        OrbioServingProvider::Near => (
            "near", "https://cloud-api.near.ai", "model-enclave-signature", false,
            "NEAR model enclave TDX/GPU attestation and request/response signature verified locally (E2EE v3). \
             Exact compose pinning is optional; key custody is not appraised.",
        ),
        OrbioServingProvider::OrbioPrivate => (
            "orbio", "orbio-gateway-relay", "model-enclave-signature", true,
            "Orbio-operated enclave TDX/GPU attestation, pinned compose measurement, and request/response signature \
             verified locally. Account billing stays linked to Orbio; key custody is not appraised.",
        ),
    };
    OrbioEvidenceScope {
        provider, software_trust: sw.into(), key_source: key_src.into(), upstream_evidence: upstream.into(),
        compose_pinned: pinned, key_custody_appraised: false, honesty_note: note.into(),
    }
}

/// Validates an OpenAI-compatible request body before dispatching to `orbio_incognito`.
pub fn validate_incognito_openai_compat_request(body: &Value) -> Result<(String, Option<u32>), OrbioError> {
    let unsup = |m: &str| OrbioError::CapabilityUnsupported(m.into());
    let obj = body.as_object().ok_or_else(|| unsup("non-object JSON payload"))?;
    if obj.get("stream").and_then(Value::as_bool) == Some(true) {
        return Err(unsup("streaming responses (`stream: true`)"));
    }
    for key in ["tools", "tool_choice", "functions", "function_call", "response_format", "audio", "modalities"] {
        if let Some(v) = obj.get(key) && !v.is_null() && !v.as_array().is_some_and(Vec::is_empty) {
            return Err(OrbioError::CapabilityUnsupported(format!("`{key}`")));
        }
    }
    let msgs = obj.get("messages").and_then(Value::as_array).filter(|m| !m.is_empty())
        .ok_or_else(|| unsup("missing `messages` array"))?;
    if msgs.len() != 1 {
        return Err(unsup("multi-turn or multi-role chat messages (Incognito accepts a single text prompt)"));
    }
    let msg = &msgs[0];
    if msg.get("role").and_then(Value::as_str) != Some("user") {
        return Err(unsup("non-`user` message roles (system/assistant/tool roles are not accepted by Incognito)"));
    }
    let prompt = match msg.get("content") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        Some(Value::Array(parts)) => {
            if parts.iter().any(|p| p.get("type").and_then(Value::as_str) != Some("text")) {
                return Err(unsup("image, audio, or non-text content parts"));
            }
            let joined = parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>().join("\n");
            if joined.trim().is_empty() { return Err(unsup("empty prompt text")); }
            joined
        }
        _ => return Err(unsup("empty or non-string prompt content")),
    };
    let max_tokens = obj.get("max_tokens").or_else(|| obj.get("max_completion_tokens"))
        .and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
    Ok((prompt, max_tokens))
}

fn parse_verification_checks(arr: Option<&Vec<Value>>, label: &str) -> Result<(Vec<String>, usize), OrbioError> {
    let Some(items) = arr else { return Ok((Vec::new(), 0)); };
    let (mut lines, mut passed) = (Vec::with_capacity(items.len()), 0usize);
    for item in items {
        if let Some(s) = item.as_str() {
            let trimmed = s.trim();
            if trimmed.is_empty() { continue; }
            let low = trimmed.to_ascii_lowercase();
            if ["fail", "error", "invalid", "mismatch", "denied", "unverified"].iter().any(|k| low.contains(k)) {
                return Err(OrbioError::VerificationFailed(format!("{label} check failed: {trimmed}")));
            }
            lines.push(trimmed.to_string());
            passed += 1;
            continue;
        }
        if let Some(obj) = item.as_object() {
            let id = obj.get("id").or_else(|| obj.get("name")).and_then(Value::as_str).unwrap_or("check");
            let status_str = obj.get("status").and_then(Value::as_str);
            let ok_bool = obj.get("ok").and_then(Value::as_bool);
            let failed = ok_bool == Some(false)
                || status_str.is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "fail" | "failed" | "error" | "invalid"));
            let ok_pass = ok_bool == Some(true)
                || status_str.is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "pass" | "passed" | "ok" | "verified"));
            let tag = status_str.unwrap_or(if ok_bool == Some(false) { "fail" } else if ok_pass { "pass" } else { "unknown" });
            let mut line = match (obj.get("section").and_then(Value::as_str), obj.get("title").and_then(Value::as_str)) {
                (Some(sec), Some(t)) => format!("[{tag}] {id} (§{sec}): {t}"),
                (None, Some(t)) => format!("[{tag}] {id}: {t}"),
                (Some(sec), None) => format!("[{tag}] {id} (§{sec})"),
                (None, None) => format!("[{tag}] {id}"),
            };
            if let Some(d) = obj.get("detail").or_else(|| obj.get("reason"))
                .and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
            {
                line.push_str(" — ");
                line.push_str(d);
            }
            if failed { return Err(OrbioError::VerificationFailed(format!("{label} check failed: {line}"))); }
            if ok_pass { passed += 1; }
            lines.push(line);
        }
    }
    Ok((lines, passed))
}

/// Validates and constructs an honest [`OrbioVerificationReceipt`] from the sandboxed Incognito worker.
pub fn verify_worker_evidence_payload(
    operation_id: Uuid, expected_provider: OrbioServingProvider, expected_model: &str, raw: &Value,
) -> Result<OrbioVerificationReceipt, OrbioError> {
    let ev = raw.get("evidence").and_then(Value::as_object)
        .ok_or_else(|| OrbioError::VerificationFailed("Worker response omitted cryptographic evidence object.".into()))?;
    let reported = ev.get("provider").and_then(Value::as_str).and_then(OrbioServingProvider::parse)
        .ok_or_else(|| OrbioError::VerificationFailed("Evidence omitted recognized serving provider.".into()))?;
    if reported != expected_provider {
        return Err(OrbioError::VerificationFailed(format!(
            "Serving provider mismatch: requested '{}', evidence attested '{}'.",
            expected_provider.as_str(), reported.as_str(),
        )));
    }
    let (attestation_checks, att_passed) = parse_verification_checks(ev.get("attestationChecks").and_then(Value::as_array), "Attestation")?;
    let (receipt_checks, rcpt_passed) = parse_verification_checks(ev.get("receiptChecks").and_then(Value::as_array), "Receipt")?;
    if attestation_checks.is_empty() || att_passed == 0 {
        return Err(OrbioError::VerificationFailed("Attestation verification produced zero passing check lines.".into()));
    }
    if receipt_checks.is_empty() || rcpt_passed == 0 {
        return Err(OrbioError::VerificationFailed("Receipt verification produced zero passing check lines.".into()));
    }
    let mut scope = trust_scope_for(expected_provider);
    if let Some(raw_scope) = ev.get("scope").and_then(Value::as_object) {
        if let Some(up) = raw_scope.get("upstreamEvidence").and_then(Value::as_str) && up != scope.upstream_evidence {
            return Err(OrbioError::TrustPolicyOutdated(format!(
                "Unexpected upstream evidence scope '{up}' for {} (expected '{}').",
                expected_provider.as_str(), scope.upstream_evidence,
            )));
        }
        if let Some(pinned) = raw_scope.get("composePinned").and_then(Value::as_bool) {
            if expected_provider == OrbioServingProvider::OrbioPrivate && !pinned {
                return Err(OrbioError::VerificationFailed("Orbio-Private enclave requires pinned compose measurements.".into()));
            }
            scope.compose_pinned = pinned;
        }
        scope.key_custody_appraised = false;
    }
    let usage = raw.get("usage").and_then(Value::as_object);
    let tok = |a, b| usage.and_then(|u| u.get(a).or_else(|| u.get(b))).and_then(Value::as_u64);
    Ok(OrbioVerificationReceipt {
        operation_id, receipt_id: raw.get("receiptId").and_then(Value::as_str).map(str::to_string),
        serving_provider: expected_provider,
        model: raw.get("model").and_then(Value::as_str).unwrap_or(expected_model).to_string(),
        protocol: expected_provider.protocol_label().to_string(),
        outcome: OrbioVerificationOutcome::EvidenceVerified, scope, attestation_checks, receipt_checks,
        prompt_tokens: tok("promptTokens", "prompt_tokens"),
        completion_tokens: tok("completionTokens", "completion_tokens"),
        cost_status: CostStatus::Estimated,
        charge_notice: Some("Billed to your Orbio balance (exact settled fee reconciled via account usage).".into()),
        recorded_at: Utc::now(),
    })
}
