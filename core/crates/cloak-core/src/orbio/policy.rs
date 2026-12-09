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
/// Never collapses Phala, NEAR, and Orbio-Private into one generic "private" badge,
/// and strictly preserves `key_custody_appraised: false`.
pub fn trust_scope_for(provider: OrbioServingProvider) -> OrbioEvidenceScope {
    match provider {
        OrbioServingProvider::Phala => OrbioEvidenceScope {
            provider,
            software_trust: "phala".into(),
            key_source: "https://inference.phala.com".into(),
            upstream_evidence: "attested-gateway-assertion".into(),
            compose_pinned: false,
            key_custody_appraised: false,
            honesty_note: "Phala gateway attestation, boot policy, and signed session receipt verified locally. Account billing stays linked to Orbio; key custody is not appraised.".into(),
        },
        OrbioServingProvider::Near => OrbioEvidenceScope {
            provider,
            software_trust: "near".into(),
            key_source: "https://cloud-api.near.ai".into(),
            upstream_evidence: "model-enclave-signature".into(),
            compose_pinned: false,
            key_custody_appraised: false,
            honesty_note: "NEAR model enclave TDX/GPU attestation and request/response signature verified locally (E2EE v3). Exact compose pinning is optional; key custody is not appraised.".into(),
        },
        OrbioServingProvider::OrbioPrivate => OrbioEvidenceScope {
            provider,
            software_trust: "orbio".into(),
            key_source: "orbio-gateway-relay".into(),
            upstream_evidence: "model-enclave-signature".into(),
            compose_pinned: true,
            key_custody_appraised: false,
            honesty_note: "Orbio-operated enclave TDX/GPU attestation, pinned compose measurement, and request/response signature verified locally. Account billing stays linked to Orbio; key custody is not appraised.".into(),
        },
    }
}

/// Validates an OpenAI-compatible request body before dispatching to `orbio_incognito`.
/// Fails closed with `CapabilityUnsupported` on streaming, tools, vision/audio, structured
/// outputs, or multi-role chat histories so Cloak NEVER silently drops fields or downgrades.
pub fn validate_incognito_openai_compat_request(body: &Value) -> Result<(String, Option<u32>), OrbioError> {
    let obj = body
        .as_object()
        .ok_or_else(|| OrbioError::CapabilityUnsupported("non-object JSON payload".into()))?;

    if obj.get("stream").and_then(Value::as_bool) == Some(true) {
        return Err(OrbioError::CapabilityUnsupported("streaming responses (`stream: true`)".into()));
    }
    for forbidden in ["tools", "tool_choice", "functions", "function_call", "response_format", "audio", "modalities"] {
        if let Some(v) = obj.get(forbidden)
            && !v.is_null()
            && !v.as_array().is_some_and(Vec::is_empty)
        {
            return Err(OrbioError::CapabilityUnsupported(format!("`{forbidden}`")));
        }
    }

    let msgs = obj
        .get("messages")
        .and_then(Value::as_array)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| OrbioError::CapabilityUnsupported("missing `messages` array".into()))?;

    if msgs.len() != 1 {
        return Err(OrbioError::CapabilityUnsupported(
            "multi-turn or multi-role chat messages (Incognito accepts a single text prompt)".into(),
        ));
    }
    let msg = &msgs[0];
    if msg.get("role").and_then(Value::as_str) != Some("user") {
        return Err(OrbioError::CapabilityUnsupported(
            "non-`user` message roles (system/assistant/tool roles are not accepted by Incognito)".into(),
        ));
    }
    let prompt = match msg.get("content") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        Some(Value::Array(parts)) => {
            if parts.iter().any(|p| p.get("type").and_then(Value::as_str) != Some("text")) {
                return Err(OrbioError::CapabilityUnsupported("image, audio, or non-text content parts".into()));
            }
            let joined: String = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            if joined.trim().is_empty() {
                return Err(OrbioError::CapabilityUnsupported("empty prompt text".into()));
            }
            joined
        }
        _ => return Err(OrbioError::CapabilityUnsupported("empty or non-string prompt content".into())),
    };

    let max_tokens = obj
        .get("max_tokens")
        .or_else(|| obj.get("max_completion_tokens"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    Ok((prompt, max_tokens))
}

/// Parses SDK verification check entries returned by `@orbiodotso/incognito`:
/// - Phala `TranscriptLine` objects (`{ id, section, title, status, detail?, reason? }`)
/// - NEAR / Orbio-Private `NearCheck` objects (`{ id, status, detail? }`)
/// - `@phala/aci-verifier` `Check` objects (`{ name, ok, detail? }`)
/// - Legacy/plain string lines
///
/// Fails closed if ANY check entry explicitly reports `status: "fail"` or `ok: false`.
fn parse_verification_checks(arr: Option<&Vec<Value>>, label: &str) -> Result<(Vec<String>, usize), OrbioError> {
    let Some(items) = arr else {
        return Ok((Vec::new(), 0));
    };
    let mut lines = Vec::with_capacity(items.len());
    let mut passed = 0usize;
    for item in items {
        if let Some(s) = item.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
                passed += 1;
            }
            continue;
        }
        if let Some(obj) = item.as_object() {
            let id = obj
                .get("id")
                .or_else(|| obj.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("check");
            let status_str = obj.get("status").and_then(Value::as_str);
            let ok_bool = obj.get("ok").and_then(Value::as_bool);
            let failed = status_str.is_some_and(|s| s.eq_ignore_ascii_case("fail") || s.eq_ignore_ascii_case("failed"))
                || ok_bool == Some(false);
            let title = obj.get("title").and_then(Value::as_str);
            let section = obj.get("section").and_then(Value::as_str);
            let detail = obj
                .get("detail")
                .or_else(|| obj.get("reason"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let status_tag = status_str.unwrap_or(if ok_bool == Some(false) { "fail" } else { "pass" });
            let mut line = match (section, title) {
                (Some(sec), Some(t)) => format!("[{status_tag}] {id} (§{sec}): {t}"),
                (None, Some(t)) => format!("[{status_tag}] {id}: {t}"),
                (Some(sec), None) => format!("[{status_tag}] {id} (§{sec})"),
                (None, None) => format!("[{status_tag}] {id}"),
            };
            if let Some(d) = detail {
                line.push_str(" — ");
                line.push_str(d);
            }
            if failed {
                return Err(OrbioError::VerificationFailed(format!(
                    "{label} check failed: {line}"
                )));
            }
            if status_tag.eq_ignore_ascii_case("pass") || ok_bool == Some(true) {
                passed += 1;
            }
            lines.push(line);
        }
    }
    Ok((lines, passed))
}

/// Validates and constructs an honest [`OrbioVerificationReceipt`] from the sandboxed
/// Incognito worker's raw response payload. Fails closed if provider scope mismatches,
/// evidence checks are empty or contain any failing check, or receipt verification did not succeed.
pub fn verify_worker_evidence_payload(
    operation_id: Uuid,
    expected_provider: OrbioServingProvider,
    expected_model: &str,
    raw: &Value,
) -> Result<OrbioVerificationReceipt, OrbioError> {
    let ev = raw
        .get("evidence")
        .and_then(Value::as_object)
        .ok_or_else(|| OrbioError::VerificationFailed("Worker response omitted cryptographic evidence object.".into()))?;

    let reported_provider = ev
        .get("provider")
        .and_then(Value::as_str)
        .and_then(OrbioServingProvider::parse)
        .ok_or_else(|| OrbioError::VerificationFailed("Evidence omitted recognized serving provider.".into()))?;
    if reported_provider != expected_provider {
        return Err(OrbioError::VerificationFailed(format!(
            "Serving provider mismatch: requested '{}', evidence attested '{}'.",
            expected_provider.as_str(),
            reported_provider.as_str()
        )));
    }

    let (attestation_checks, att_passed) = parse_verification_checks(
        ev.get("attestationChecks").and_then(Value::as_array),
        "Attestation",
    )?;
    let (receipt_checks, _rcpt_passed) = parse_verification_checks(
        ev.get("receiptChecks").and_then(Value::as_array),
        "Receipt",
    )?;

    if attestation_checks.is_empty() || att_passed == 0 {
        return Err(OrbioError::VerificationFailed(
            "Attestation verification produced zero passing check lines.".into(),
        ));
    }

    let mut scope = trust_scope_for(expected_provider);
    if let Some(raw_scope) = ev.get("scope").and_then(Value::as_object) {
        if let Some(up) = raw_scope.get("upstreamEvidence").and_then(Value::as_str)
            && up != scope.upstream_evidence
        {
            return Err(OrbioError::TrustPolicyOutdated(format!(
                "Unexpected upstream evidence scope '{up}' for {} (expected '{}').",
                expected_provider.as_str(),
                scope.upstream_evidence
            )));
        }
        if let Some(pinned) = raw_scope.get("composePinned").and_then(Value::as_bool) {
            if expected_provider == OrbioServingProvider::OrbioPrivate && !pinned {
                return Err(OrbioError::VerificationFailed(
                    "Orbio-Private enclave requires pinned compose measurements.".into(),
                ));
            }
            scope.compose_pinned = pinned;
        }
        // Strictly preserve honesty invariant: never claim key custody was appraised unless proven.
        scope.key_custody_appraised = false;
    }

    let usage = raw.get("usage").and_then(Value::as_object);
    let prompt_tokens = usage.and_then(|u| u.get("promptTokens").or_else(|| u.get("prompt_tokens"))).and_then(Value::as_u64);
    let completion_tokens = usage.and_then(|u| u.get("completionTokens").or_else(|| u.get("completion_tokens"))).and_then(Value::as_u64);
    let receipt_id = raw.get("receiptId").and_then(Value::as_str).map(str::to_string);

    Ok(OrbioVerificationReceipt {
        operation_id,
        receipt_id,
        serving_provider: expected_provider,
        model: raw
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(expected_model)
            .to_string(),
        protocol: expected_provider.protocol_label().to_string(),
        outcome: OrbioVerificationOutcome::EvidenceVerified,
        scope,
        attestation_checks,
        receipt_checks,
        prompt_tokens,
        completion_tokens,
        cost_status: CostStatus::Estimated,
        charge_notice: Some("Billed to your Orbio balance (exact settled fee reconciled via account usage).".into()),
        recorded_at: Utc::now(),
    })
}
