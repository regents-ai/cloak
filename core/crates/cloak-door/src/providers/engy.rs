//! Engy SN53 (`https://api.engy.ai/v1`) provider adapter:
//! independent ZDR, region, and TOPLOC proof toggles; fail-closed `503` on no eligible worker;
//! TOPLOC proofs explicitly tagged `EvidenceStatus::ProofReceivedUnverified`.

use std::collections::BTreeMap;
use axum::http::StatusCode;
use cloak_core::EvidenceStatus;
use serde_json::{Value, json};
use crate::{error::DoorFailure, openai_compat::{OpenAiCompatHooks, default_http_error}};

pub const ENGY_API_BASE: &str = "https://api.engy.ai/v1";
pub const TOPLOC_UNVERIFIED_NOTE: &str = "Verifying TOPLOC requires rerunning the model on suitable hardware.";

#[derive(Debug, Clone, Default)]
pub struct EngyHooks {
    pub require_zdr: bool,
    pub allowed_regions: Vec<String>,
    pub request_toploc: bool,
}

impl OpenAiCompatHooks for EngyHooks {
    fn provider_id(&self) -> &'static str { "engy" }
    fn base_url(&self) -> String { ENGY_API_BASE.into() }
    fn extra_headers(&self) -> BTreeMap<String, String> {
        let mut h = BTreeMap::new();
        if self.require_zdr { h.insert("x-engy-zdr".into(), "true".into()); }
        let regions: Vec<String> = self.allowed_regions.iter().map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
        if !regions.is_empty() { h.insert("x-engy-regions".into(), regions.join(",")); }
        if self.request_toploc { h.insert("x-engy-proof".into(), "toploc".into()); }
        h
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        if let Some(obj) = body.as_object_mut() {
            let regions: Vec<String> = self.allowed_regions.iter().map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
            if self.require_zdr || !regions.is_empty() || self.request_toploc {
                let mut prov = obj.get("provider").and_then(Value::as_object).cloned().unwrap_or_default();
                if self.require_zdr { prov.insert("zdr".into(), json!(true)); }
                if !regions.is_empty() { prov.insert("regions".into(), json!(regions)); }
                if self.request_toploc { prov.insert("require_proof".into(), json!(true)); }
                obj.insert("provider".into(), Value::Object(prov));
            }
        }
        Ok(())
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        if status == 503 {
            let txt = String::from_utf8_lossy(body);
            return DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "engy_no_eligible_worker",
                "Engy has no eligible worker matching your ZDR/region constraints. Cloak refused to relax your constraints.").with_detail(txt.trim());
        }
        default_http_error(self.provider_id(), status, body)
    }
}

/// Extracts TOPLOC proof receipt metadata from response headers or completion JSON.
/// ALWAYS returns `EvidenceStatus::ProofReceivedUnverified` when a proof is present.
pub fn extract_toploc_evidence(headers: &BTreeMap<String, String>, body: &[u8]) -> EvidenceStatus {
    let has_hdr = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("x-engy-toploc-proof") && !v.trim().is_empty());
    let has_body = serde_json::from_slice::<Value>(body).ok()
        .is_some_and(|v| v.get("toploc_proof").or_else(|| v.pointer("/engy/toploc_proof")).is_some_and(|p| !p.is_null()));
    if has_hdr || has_body {
        EvidenceStatus::ProofReceivedUnverified { kind: "toploc".into(), note: TOPLOC_UNVERIFIED_NOTE.into() }
    } else {
        EvidenceStatus::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engy_independent_toggles_fail_closed_503_and_unverified_toploc_tag() {
        let hooks = EngyHooks { require_zdr: true, allowed_regions: vec!["eu-west".into()], request_toploc: true };
        let hdrs = hooks.extra_headers();
        assert_eq!((hdrs.get("x-engy-zdr").map(String::as_str), hdrs.get("x-engy-regions").map(String::as_str), hdrs.get("x-engy-proof").map(String::as_str)),
            (Some("true"), Some("eu-west"), Some("toploc")));
        let mut body = json!({"model": "deepseek-ai/DeepSeek-V3", "messages": []});
        hooks.prepare_chat_body(&mut body).unwrap();
        assert_eq!((&body["provider"]["zdr"], &body["provider"]["regions"], &body["provider"]["require_proof"]),
            (&json!(true), &json!(["eu-west"]), &json!(true)));
        let err = hooks.map_http_error(503, b"no worker in eu-west");
        assert_eq!(err.code, "engy_no_eligible_worker");
        assert!(crate::hold::nothing_charged(&err));
        let ev = extract_toploc_evidence(&BTreeMap::from([("x-engy-toploc-proof".into(), "proof-hex".into())]), b"{}");
        assert!(matches!(ev, EvidenceStatus::ProofReceivedUnverified { ref kind, .. } if kind == "toploc"));
        assert_eq!(extract_toploc_evidence(&BTreeMap::new(), b"{}"), EvidenceStatus::None);
    }
}
