//! MegaETH Gray.ai (`https://api.gray.ai/v1`) OpenAI-compatible gateway adapter.
use std::collections::BTreeMap;
use std::path::Path;
use axum::http::StatusCode;
use cloak_core::{
    EvidenceStatus, GRAY_API_BASE, GRAY_DEFAULT_MODEL, GRAY_LANE_VERIFY_VERSION,
    GrayChatAdmissionRequest, GrayRoutingHeaderConfig, GrayRoutingMode,
    is_gray_v1_model_chat_compatible, is_valid_gray_ref_hex, load_cached_gray_catalog_snapshot,
    validate_gray_chat_admission,
};
use serde_json::{Value, json};
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

const MAX_GRAY_CVM_BODY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct GrayHooks {
    pub routing_mode: GrayRoutingMode,
    pub trusted_hosts: bool,
    pub exclude_relay_changes: bool,
    pub pin_ref: Option<String>,
}
impl Default for GrayHooks {
    fn default() -> Self {
        Self { routing_mode: GrayRoutingMode::Standard, trusted_hosts: true, exclude_relay_changes: false, pin_ref: None }
    }
}
impl GrayHooks {
    pub fn routing_config(&self) -> GrayRoutingHeaderConfig {
        let only_refs = self.pin_ref.as_deref().map(str::trim).filter(|s| is_valid_gray_ref_hex(s))
            .map(|s| vec![s.to_ascii_lowercase()]).unwrap_or_default();
        GrayRoutingHeaderConfig {
            mode: self.routing_mode, trusted_hosts: self.trusted_hosts, exclude_relay_changes: self.exclude_relay_changes,
            allow_fallbacks: only_refs.is_empty(), session_affinity: true, only_refs,
            max_input_microusd_per_million: None, max_output_microusd_per_million: None,
        }
    }
}

/// Collects capabilities required by an outbound OpenAI Chat request so Gray eligibility
/// is verified per individual offer rather than by model-level capability union.
fn required_chat_capabilities(body: &Value) -> Vec<&'static str> {
    let mut caps = Vec::new();
    if body.get("tools").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
        caps.push("tools");
    }
    if body.get("response_format").is_some_and(|v| !v.is_null()) {
        caps.push("structured_output");
    }
    let has_image = body
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("content").and_then(Value::as_array))
        .flatten()
        .any(|p| matches!(p.get("type").and_then(Value::as_str), Some("image_url" | "input_image")));
    if has_image {
        caps.push("vision");
    }
    caps
}

/// Validates an outbound Gray `/v1/chat/completions` body against cached catalog offer
/// metadata before any upstream POST (blocks non-chat models, unavailable offers,
/// client-restricted offers such as Claude Code-only, and missing per-offer capabilities).
pub fn preflight_gray_chat_body(
    data_dir: Option<&Path>,
    body: &Value,
    pin_ref: Option<&str>,
    require_confidential: bool,
) -> Result<(), DoorFailure> {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "cloak-local")
        .unwrap_or(GRAY_DEFAULT_MODEL);
    let snap = data_dir.and_then(load_cached_gray_catalog_snapshot);
    let Some(ref catalog) = snap else {
        if require_confidential {
            return Err(DoorFailure::unprocessable(
                "gray_route_ineligible",
                "Confidential Gray routing requires a fresh catalog confirming a verifiable OpenAI Chat offer; blocked before sending.",
            ));
        }
        return Ok(());
    };
    let req_caps = required_chat_capabilities(body);
    let req = GrayChatAdmissionRequest {
        model_id: model,
        pin_ref,
        client_id: "other-agent",
        require_confidential,
        require_native_endpoint: false,
        required_capabilities: &req_caps,
    };
    validate_gray_chat_admission(catalog, &req)
        .map(|_| ())
        .map_err(|reason| DoorFailure::unprocessable("gray_route_ineligible", reason))
}

/// Extracts Gray's `x-receipt-id` header as `EvidenceStatus::ProofReceivedUnverified`.
pub fn extract_gray_receipt_evidence(headers: &BTreeMap<String, String>) -> EvidenceStatus {
    headers.iter()
        .find_map(|(k, v)| (k.eq_ignore_ascii_case("x-receipt-id") && super::is_valid_proof_token(v, Some(160))).then(|| v.trim()))
        .map_or(EvidenceStatus::None, |id| EvidenceStatus::ProofReceivedUnverified {
            kind: "gray_tdx_receipt".into(),
            note: format!(
                "Gray receipt {id} received (unverified by Cloak; standard routes may retain \
                 Activity history; verify within 30 days with gray-lane-verify v{ver}).",
                ver = GRAY_LANE_VERIFY_VERSION,
            ),
        })
}

impl OpenAiCompatHooks for GrayHooks {
    fn provider_id(&self) -> &'static str { "gray" }
    fn base_url(&self) -> String { GRAY_API_BASE.into() }
    fn extra_headers(&self) -> BTreeMap<String, String> {
        let mut h = BTreeMap::from([("x-gray-client".into(), "other-agent".into())]);
        if let Ok(hdr) = self.routing_config().build_header_json() { h.insert("x-gray-routing".into(), hdr); }
        h
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::require_json_object(body, "Gray request body must be a JSON object.")?;
        super::set_default_model_if_missing(obj, GRAY_DEFAULT_MODEL);
        if obj.get("stream").and_then(Value::as_bool) == Some(true)
            && let Some(m) = obj.entry("stream_options").or_insert_with(|| json!({})).as_object_mut()
        {
            m.insert("include_usage".into(), json!(true));
        }
        if serde_json::to_vec(obj).is_ok_and(|enc| enc.len() > MAX_GRAY_CVM_BODY_BYTES) {
            return Err(DoorFailure::new(
                StatusCode::PAYLOAD_TOO_LARGE, "request_body_limit",
                "Gray confidential VM rejects request bodies over 32 MiB (16 MiB when translated).",
            ));
        }
        Ok(())
    }
    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        let validated = super::validate_models_json(body, "Gray", true)?;
        super::chat_models_only(&validated, |row| {
            if !is_gray_v1_model_chat_compatible(row) {
                return false;
            }
            if let Some(ppm) = row.get("pricing_per_million").and_then(Value::as_object).cloned() {
                let mut p = serde_json::Map::new();
                if let Some(v) = ppm.get("prompt").or_else(|| ppm.get("input")) {
                    p.insert("input".into(), v.clone());
                }
                if let Some(v) = ppm.get("completion").or_else(|| ppm.get("output")) {
                    p.insert("output".into(), v.clone());
                }
                if !p.is_empty() {
                    row["pricing"] = Value::Object(p);
                }
            }
            true
        })
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let code = serde_json::from_slice::<Value>(body).ok()
            .and_then(|v| v.pointer("/error/code").and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase()))
            .filter(|s| !s.is_empty());
        let (st, err_code, msg) = match (status, code.as_deref()) {
            (400, Some("routing_unknown_provider")) => (StatusCode::BAD_REQUEST, "routing_unknown_provider",
                "Unknown 64-hex Gray provider_ref or supplier_ref (refused without falling back to open market)."),
            (400, Some("routing_filter_excluded_all")) => (StatusCode::BAD_REQUEST, "routing_filter_excluded_all",
                "No live Gray provider matched your x-gray-routing constraints (e.g. Trusted hosts only or pinned ref)."),
            (400, Some("unsupported_capability")) => (StatusCode::BAD_REQUEST, "unsupported_capability",
                "No eligible Gray route proved the requested capability (tools, vision, structured output, or reasoning)."),
            (401, _) => (StatusCode::UNAUTHORIZED, "gray_unauthorized",
                "Gray rejected your API key (gray_key_...). Replace it in Cloud AI → MegaETH Gray.ai."),
            (402, Some("insufficient_allocated_budget")) => (StatusCode::PAYMENT_REQUIRED, "gray_insufficient_balance",
                concat!("Gray pre-request hold exceeded your available balance ",
                    "(avoid running multiple parallel turns on a small welcome credit, or add gCREDIT at gray.ai/app/credits/add).")),
            (402, _) => (StatusCode::PAYMENT_REQUIRED, "gray_insufficient_balance",
                concat!("Gray workspace balance is insufficient or in debt. ",
                    "Add gCREDIT via MegaETH USDm, Base USDC, or card at gray.ai/app/credits/add.")),
            (403, _) => (StatusCode::FORBIDDEN, "gray_forbidden",
                "Gray key or workspace is restricted for this model. Check allowed models in gray.ai/app/keys."),
            (404, _) => (StatusCode::NOT_FOUND, "model_not_found",
                "Model not found on Gray. Use full <vendor>/<model> ID (e.g. deepseek/deepseek-v4.1-flash)."),
            (413, _) => (StatusCode::PAYLOAD_TOO_LARGE, "request_body_limit",
                "Request exceeded Gray's confidential VM body limit (32 MiB, or 16 MiB when translated)."),
            (429, Some("key_spend_limit")) => (StatusCode::TOO_MANY_REQUESTS, "gray_key_spend_limit",
                "Gray API key spend cap reached. Check limit_remaining via GET /v1/key or gray.ai/app/keys."),
            (429, _) => (StatusCode::TOO_MANY_REQUESTS, "rate_limited",
                "Gray rate limit reached. Honor Retry-After before retrying."),
            (502, Some("upstream_usage_exceeds_limit")) => (StatusCode::BAD_GATEWAY, "upstream_usage_exceeds_limit",
                "Upstream provider exceeded the request output cap and was refused uncharged by Gray."),
            (503, _) => (StatusCode::SERVICE_UNAVAILABLE, "gray_upstream_unavailable",
                "No ready Gray provider could serve this turn right now (nothing charged; hold released)."),
            _ => return DoorFailure::bad_gateway(
                "gray_upstream_error", "MegaETH Gray.ai could not complete the request (failed turns are never charged).",
            ).with_detail(format!("Gray returned HTTP {status}")),
        };
        DoorFailure::new(st, err_code, msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_hooks_inject_routing_header_stream_usage_and_receipt_evidence() {
        let hooks = GrayHooks {
            routing_mode: GrayRoutingMode::Interactive,
            trusted_hosts: true,
            exclude_relay_changes: true,
            pin_ref: None,
        };
        let hdrs = hooks.extra_headers();
        let routing: Value = serde_json::from_str(&hdrs["x-gray-routing"]).unwrap();
        assert_eq!(routing["mode"], "interactive");
        assert_eq!(routing["trusted_hosts"], true);
        assert_eq!(routing["relay_changes"], "exclude");

        let mut body = json!({"model": "cloak-local", "stream": true, "messages": []});
        hooks.prepare_chat_body(&mut body).unwrap();
        assert_eq!(body["model"], GRAY_DEFAULT_MODEL);
        assert_eq!(body["stream_options"]["include_usage"], true);

        let err = hooks.map_http_error(
            400,
            br#"{"error":{"code":"routing_filter_excluded_all","message":"none"}}"#,
        );
        assert_eq!(err.code, "routing_filter_excluded_all");
        let bal = hooks.map_http_error(
            402,
            br#"{"error":{"code":"insufficient_allocated_budget"}}"#,
        );
        assert_eq!(bal.code, "gray_insufficient_balance");

        let ev = extract_gray_receipt_evidence(&BTreeMap::from([(
            "X-Receipt-Id".into(),
            "rcpt_9f0c1234".into(),
        )]));
        assert!(matches!(
            ev,
            EvidenceStatus::ProofReceivedUnverified { ref kind, ref note }
                if kind == "gray_tdx_receipt" && note.contains("rcpt_9f0c1234")
        ));
    }
}
