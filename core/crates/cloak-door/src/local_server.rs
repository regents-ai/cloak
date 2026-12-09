use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use cloak_core::{SecurityProfile, storage::{default_data_dir, write_owner_only_atomically}};
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use thiserror::Error;
use url::{Host, Url};
use crate::chat_stream::{ChatStreamError, read_chat_stream};
/// Strictly validates that `raw_url` is plain HTTP targeting ONLY loopback
/// (`127.0.0.1`, `localhost`, or `[::1]`) with no credentials/userinfo.
/// Fail-closed: rejects HTTPS, remote IPs, RFC1918 LAN IPs, and malformed URLs.
pub fn is_loopback_url(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}
/// Distinguishes Cloak's owned on-device runtime from external loopback HTTP
/// servers whose execution locality Cloak cannot cryptographically prove
/// (e.g. LM Studio with LM Link or remote MCP forwarding).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionLocality {
    VerifiedOnDevice,
    #[default]
    ExternalLoopbackUnverified,
}
pub fn external_loopback_locality_note(kind: &str) -> String {
    if kind.eq_ignore_ascii_case("LM Studio") {
        "External loopback API — execution location is not verified by Cloak (LM Link or remote MCP tools may forward requests off-device).".into()
    } else {
        "External loopback API — execution location is not verified by Cloak (remote plugins or proxies configured in this server may leave this device).".into()
    }
}
/// Network-scoped exposure consent guard modeled on Llama-macOS's
/// `NetworkExposureGuard`: non-loopback serving requires explicit consent bound
/// to the current network fingerprint and auto-revokes on any network change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExposureScope {
    LoopbackOnly,
    LanWithConsent { network_fingerprint: String, granted_at_unix: u64 },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkExposureGuard {
    scope: ExposureScope,
}
impl Default for NetworkExposureGuard {
    fn default() -> Self { Self::new() }
}
impl NetworkExposureGuard {
    pub fn new() -> Self { Self { scope: ExposureScope::LoopbackOnly } }
    pub fn scope(&self) -> &ExposureScope { &self.scope }
    pub fn revoke(&mut self) { self.scope = ExposureScope::LoopbackOnly; }
    pub fn grant_for_network(&mut self, network_fingerprint: impl Into<String>) -> Result<(), LocalServerError> {
        let fp = network_fingerprint.into().trim().to_string();
        if fp.is_empty() {
            return Err(LocalServerError::MeshConfigInvalid("Network exposure consent requires a non-empty network fingerprint.".into()));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.scope = ExposureScope::LanWithConsent { network_fingerprint: fp, granted_at_unix: now };
        Ok(())
    }
    /// Returns `true` if non-loopback exposure is currently authorized for
    /// `current_network_fingerprint`; automatically revokes to `LoopbackOnly`
    /// and returns `false` if the network changed or became unknown.
    pub fn check_or_revoke(&mut self, current_network_fingerprint: Option<&str>) -> bool {
        match &self.scope {
            ExposureScope::LoopbackOnly => false,
            ExposureScope::LanWithConsent { network_fingerprint, .. } => {
                if current_network_fingerprint.map(str::trim) == Some(network_fingerprint.as_str()) {
                    true
                } else {
                    self.scope = ExposureScope::LoopbackOnly;
                    false
                }
            }
        }
    }
}
/// Request input modalities checked against exact target evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputModality { Text, Image, Audio }
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequirementMode { #[default] None, Optional, Required }
/// Provenance of a target's capability/context evidence; ordered from weakest to strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceSource { Unknown, NameInferred, ProviderDeclared, Qualified }
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRequirements {
    #[serde(default)] pub operation: String,
    #[serde(default)] pub required_input_modalities: Vec<InputModality>,
    #[serde(default)] pub tool_mode: RequirementMode,
    #[serde(default)] pub structured_output_mode: RequirementMode,
    #[serde(default)] pub requested_context_budget: Option<u32>,
    #[serde(default)] pub minimum_evidence: Option<EvidenceSource>,
    #[serde(default)] pub strict_capability_matching: bool,
}
impl ExecutionRequirements {
    pub fn has_strict_feature_requirements(&self) -> bool {
        self.required_input_modalities.iter().any(|m| *m != InputModality::Text)
            || self.tool_mode == RequirementMode::Required
            || self.structured_output_mode == RequirementMode::Required
            || self.requested_context_budget.is_some()
    }
}
/// Endpoint-specific capability & serving-context observation (distinct from model-family heuristics).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetEvidence {
    pub provider_id: String,
    pub endpoint_id: String,
    #[serde(default)] pub runtime_instance_id: Option<String>,
    pub exact_model_id: String,
    #[serde(default)] pub revision_or_artifact_id: Option<String>,
    #[serde(default)] pub advertised_capabilities: Vec<String>,
    #[serde(default)] pub qualified_capabilities: Vec<String>,
    #[serde(default)] pub serving_context_limit: Option<u32>,
    pub observed_at_unix: u64,
    #[serde(default)] pub expires_at_unix: Option<u64>,
    pub source: EvidenceSource,
    #[serde(default)] pub explicit_manual_legacy: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetRejection {
    pub endpoint_id: String,
    pub exact_model_id: String,
    pub reason: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetSelectionDecision {
    pub selected: Option<TargetEvidence>,
    pub eligible: Vec<TargetEvidence>,
    pub rejected: Vec<TargetRejection>,
    pub shadow_differs_from_legacy: bool,
    pub legacy_choice_endpoint_id: Option<String>,
    pub legacy_choice_model_id: Option<String>,
}
/// Estimates prompt tokens from an OpenAI-compatible JSON payload while preventing base64
/// image/audio data URIs from inflating the text token estimate.
fn estimate_prompt_tokens_excluding_media_blobs(v: &Value) -> u64 {
    match v {
        Value::String(s) => {
            if s.starts_with("data:image/") { 1_024 }
            else if s.starts_with("data:audio/") { 512 }
            else { (s.len() as u64).div_ceil(3) }
        }
        Value::Array(arr) => arr.iter().map(estimate_prompt_tokens_excluding_media_blobs).sum(),
        Value::Object(map) => {
            // Anthropic/OpenAI base64 audio/image payloads: count fixed patch budget, not raw base64 chars.
            if map.get("type").and_then(Value::as_str) == Some("base64") && map.contains_key("data") {
                return if map.get("media_type").and_then(Value::as_str).is_some_and(|m| m.starts_with("audio/")) { 512 } else { 1_024 };
            }
            if map.contains_key("input_audio") && map.get("type").and_then(Value::as_str) == Some("input_audio") {
                return 512;
            }
            let overhead = if map.contains_key("role") && map.contains_key("content") { 4 } else { 0 };
            overhead + map.iter().filter(|(k, _)| !matches!(k.as_str(), "max_tokens" | "max_completion_tokens" | "stream"))
                .map(|(_, val)| estimate_prompt_tokens_excluding_media_blobs(val)).sum::<u64>()
        }
        _ => 0,
    }
}
/// Extracts request requirements from an OpenAI-compatible JSON payload without storing prompt content.
pub fn extract_execution_requirements(body: &Value, operation: &str, strict: bool) -> ExecutionRequirements {
    let mut modalities = BTreeSet::from([InputModality::Text]);
    let scan_parts = |parts: &[Value], mods: &mut BTreeSet<InputModality>| {
        for p in parts {
            let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(ty, "image_url" | "image" | "input_image") || p.get("image_url").is_some() {
                mods.insert(InputModality::Image);
            }
            if matches!(ty, "input_audio" | "audio") || p.get("input_audio").is_some() {
                mods.insert(InputModality::Audio);
            }
        }
    };
    if let Some(msgs) = body.get("messages").and_then(Value::as_array) {
        for m in msgs {
            if let Some(arr) = m.get("content").and_then(Value::as_array) { scan_parts(arr, &mut modalities); }
        }
    }
    if let Some(inputs) = body.get("input").and_then(Value::as_array) {
        for item in inputs {
            if let Some(arr) = item.get("content").and_then(Value::as_array) { scan_parts(arr, &mut modalities); }
        }
    }
    let has_tools = body.get("tools").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
        || body.get("functions").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    let tool_choice_none = body.get("tool_choice").and_then(Value::as_str) == Some("none");
    let tool_mode = if !has_tools { RequirementMode::None } else if tool_choice_none { RequirementMode::Optional } else { RequirementMode::Required };
    let structured_output_mode = match body.get("response_format").and_then(|rf| rf.get("type")).and_then(Value::as_str) {
        Some("json_schema" | "json_object") => RequirementMode::Required,
        _ => RequirementMode::None,
    };
    let explicit_max_out = body.get("max_completion_tokens").or_else(|| body.get("max_tokens")).and_then(Value::as_u64);
    let requested_context_budget = explicit_max_out.map(|out| {
        let approx_prompt = estimate_prompt_tokens_excluding_media_blobs(body).max(1);
        approx_prompt.saturating_add(out).min(u32::MAX as u64) as u32
    });
    ExecutionRequirements {
        operation: operation.to_string(),
        required_input_modalities: modalities.into_iter().collect(),
        tool_mode, structured_output_mode, requested_context_budget,
        minimum_evidence: strict.then_some(EvidenceSource::ProviderDeclared),
        strict_capability_matching: strict,
    }
}
/// Applies LM Studio native `GET /api/v0/models` metadata (`loaded_context_length`, `type: "vlm"`,
/// `capabilities: ["tool_use"]`) to upgrade `TargetEvidence` to `ProviderDeclared`.
pub fn apply_lm_studio_v0_metadata(evidence: &mut [TargetEvidence], root: &Value) {
    let Some(items) = root.get("data").and_then(Value::as_array) else { return; };
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim) else { continue; };
        let Some(ev) = evidence.iter_mut().find(|t| t.exact_model_id == id) else { continue; };
        let mut caps: BTreeSet<String> = BTreeSet::new();
        let mut declared = false;
        if let Some(ty) = item.get("type").and_then(Value::as_str) {
            declared = true;
            match ty.to_ascii_lowercase().as_str() {
                "vlm" => { caps.insert("chat".into()); caps.insert("vision".into()); }
                "embeddings" => { caps.insert("embeddings".into()); }
                _ => { caps.insert("chat".into()); }
            }
        }
        if let Some(arr) = item.get("capabilities").and_then(Value::as_array) {
            declared = true;
            for c in arr.iter().filter_map(Value::as_str) { caps.insert(normalize_cap_token(c)); }
        }
        if let Some(ctx) = item.get("loaded_context_length").or_else(|| item.get("max_context_length"))
            .and_then(Value::as_u64).filter(|&n| n > 0)
        {
            declared = true;
            ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32);
        }
        if ev.revision_or_artifact_id.is_none() {
            ev.revision_or_artifact_id = item.get("quantization").and_then(Value::as_str).map(str::to_string);
        }
        if declared {
            if caps.is_empty() { caps.insert("chat".into()); }
            ev.advertised_capabilities = caps.into_iter().collect();
            ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
        }
    }
}
/// Applies Ollama native `POST /api/show` metadata (pure manifest read, never loads the model)
/// to upgrade `TargetEvidence` to `ProviderDeclared`.
pub fn apply_ollama_show_metadata(ev: &mut TargetEvidence, root: &Value) {
    let mut caps: BTreeSet<String> = BTreeSet::new();
    let mut declared = false;
    if let Some(arr) = root.get("capabilities").and_then(Value::as_array) {
        declared = true;
        for c in arr.iter().filter_map(Value::as_str) {
            let norm = normalize_cap_token(c);
            caps.insert(if norm == "completion" { "chat".into() } else { norm });
        }
    }
    if root.get("projector_info").is_some_and(Value::is_object) {
        declared = true;
        caps.insert("vision".into());
        caps.insert("chat".into());
    }
    let param_ctx = root.get("parameters").and_then(Value::as_str).and_then(|p| {
        p.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next() == Some("num_ctx")).then(|| parts.next()?.parse::<u64>().ok())?
        })
    });
    let info_ctx = root.get("model_info").and_then(Value::as_object).and_then(|map| {
        map.iter().find_map(|(k, v)| k.ends_with(".context_length").then(|| v.as_u64()).flatten())
    });
    if let Some(ctx) = param_ctx.or(info_ctx).filter(|&n| n > 0) {
        declared = true;
        ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32);
    }
    if ev.revision_or_artifact_id.is_none() {
        ev.revision_or_artifact_id = root.get("details").and_then(|d| d.get("quantization_level")).and_then(Value::as_str).map(str::to_string);
    }
    if declared {
        if caps.is_empty() { caps.insert("chat".into()); }
        ev.advertised_capabilities = caps.into_iter().collect();
        ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
    }
}
/// Applies `llama-server` native `GET /props` metadata (`default_generation_settings.n_ctx`,
/// `modalities.vision`, `modalities.audio`, `chat_template_caps`) to upgrade `TargetEvidence` to `ProviderDeclared`.
pub fn apply_llama_server_props_metadata(evidence: &mut [TargetEvidence], root: &Value) {
    let n_ctx = root.get("default_generation_settings").and_then(|s| s.get("n_ctx"))
        .or_else(|| root.get("n_ctx")).and_then(Value::as_u64).filter(|&n| n > 0);
    let mods = root.get("modalities").and_then(Value::as_object);
    let tmpl = root.get("chat_template_caps").and_then(Value::as_object);
    if n_ctx.is_none() && mods.is_none() && tmpl.is_none() { return; }
    for ev in evidence.iter_mut() {
        let mut caps: BTreeSet<String> = BTreeSet::from(["chat".into()]);
        if let Some(m) = mods {
            if m.get("vision").and_then(Value::as_bool) == Some(true) { caps.insert("vision".into()); }
            if m.get("audio").and_then(Value::as_bool) == Some(true) { caps.insert("audio".into()); }
        }
        if let Some(t) = tmpl {
            if t.get("supports_tools").and_then(Value::as_bool) == Some(true) { caps.insert("tools".into()); }
            if t.get("supports_structured_output").and_then(Value::as_bool) == Some(true) { caps.insert("structured_output".into()); }
        }
        if let Some(ctx) = n_ctx { ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32); }
        if ev.revision_or_artifact_id.is_none() {
            ev.revision_or_artifact_id = root.get("model_path").and_then(Value::as_str).map(str::to_string);
        }
        ev.advertised_capabilities = caps.into_iter().collect();
        ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
    }
}
/// Parses exact per-target capability & context evidence from a `/v1/models` JSON response.
/// Never upgrades `NameInferred` heuristics into `ProviderDeclared` or `Qualified`.
pub fn parse_target_evidence_from_models_list(
    provider_id: &str,
    endpoint_id: &str,
    root: &Value,
    now_unix: u64,
    ttl_secs: u64,
) -> Vec<TargetEvidence> {
    let Some(items) = root.get("data").and_then(Value::as_array) else { return Vec::new(); };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue; };
        let mut declared: BTreeSet<String> = BTreeSet::new();
        let mut has_declared = false;
        let spec = item.get("model_spec").unwrap_or(item);
        let cap_obj = spec.get("capabilities").or_else(|| item.get("capabilities"));
        if let Some(arr) = cap_obj.and_then(Value::as_array) {
            has_declared = true;
            for v in arr.iter().filter_map(Value::as_str) { declared.insert(normalize_cap_token(v)); }
        } else if let Some(map) = cap_obj.and_then(Value::as_object) {
            has_declared = true;
            for (k, v) in map {
                if v.as_bool() == Some(true) { declared.insert(normalize_cap_token(k)); }
            }
        }
        for key in ["modalities", "input_modalities"] {
            if let Some(arr) = item.get(key).or_else(|| spec.get(key)).and_then(Value::as_array) {
                has_declared = true;
                for v in arr.iter().filter_map(Value::as_str) { declared.insert(normalize_cap_token(v)); }
            }
        }
        for (flag, cap) in [
            ("supports_vision", "vision"), ("supportsVision", "vision"), ("vision", "vision"),
            ("supports_audio", "audio"), ("supportsAudio", "audio"),
            ("supports_tools", "tools"), ("supports_function_calling", "tools"), ("supportsFunctionCalling", "tools"),
            ("supports_structured_output", "structured_output"), ("supportsResponseSchema", "structured_output"), ("supports_response_schema", "structured_output"),
        ] {
            if let Some(b) = item.get(flag).or_else(|| spec.get(flag)).and_then(Value::as_bool) {
                has_declared = true;
                if b { declared.insert(cap.into()); }
            }
        }
        let serving_context_limit = ["serving_context_limit", "context_length", "max_model_len", "max_context_length", "availableContextTokens", "n_ctx"]
            .into_iter()
            .find_map(|k| item.get(k).or_else(|| spec.get(k)).and_then(Value::as_u64))
            .filter(|&n| n > 0)
            .map(|n| n.min(u32::MAX as u64) as u32);
        if serving_context_limit.is_some() { has_declared = true; }
        let revision_or_artifact_id = ["digest", "sha256", "revision", "artifact_id"]
            .into_iter().find_map(|k| item.get(k).and_then(Value::as_str)).map(str::to_string);
        let runtime_instance_id = item.get("runtime_instance_id").and_then(Value::as_str).map(str::to_string);
        let (advertised_capabilities, source) = if has_declared {
            if declared.is_empty() { declared.insert("chat".into()); }
            (declared.into_iter().collect(), EvidenceSource::ProviderDeclared)
        } else {
            let inferred = classify_discovered_model_capabilities(id);
            let src = if inferred.is_empty() { EvidenceSource::Unknown } else { EvidenceSource::NameInferred };
            (inferred, src)
        };
        out.push(TargetEvidence {
            provider_id: provider_id.to_string(),
            endpoint_id: endpoint_id.to_string(),
            runtime_instance_id,
            exact_model_id: id.to_string(),
            revision_or_artifact_id,
            advertised_capabilities,
            qualified_capabilities: Vec::new(),
            serving_context_limit,
            observed_at_unix: now_unix,
            expires_at_unix: (ttl_secs > 0).then(|| now_unix.saturating_add(ttl_secs)),
            source,
            explicit_manual_legacy: false,
        });
    }
    out
}
fn normalize_cap_token(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    match low.as_str() {
        "image" | "images" | "vision" | "supportsvision" | "supports_vision" | "multimodal" => "vision".into(),
        "audio" | "supportsaudio" | "supports_audio" => "audio".into(),
        "tool" | "tools" | "tool_use" | "function_calling" | "supportsfunctioncalling" | "supports_function_calling" | "supports_tools" => "tools".into(),
        "structured_output" | "json_schema" | "response_schema" | "supportsresponseschema" | "supports_response_schema" => "structured_output".into(),
        "embedding" | "embeddings" => "embeddings".into(),
        other => other.to_string(),
    }
}
/// Evaluates candidate targets against `ExecutionRequirements` without ever copying Mesh's
/// unsafe `media_capable_targets` fallback (strict mode returns `selected: None` when no target
/// proves eligibility). Also reports shadow-mode differences from legacy first-candidate selection.
pub fn evaluate_target_candidates(
    candidates: &[TargetEvidence],
    req: &ExecutionRequirements,
    now_unix: u64,
) -> TargetSelectionDecision {
    let legacy = candidates.first();
    let legacy_ep = legacy.map(|t| t.endpoint_id.clone());
    let legacy_model = legacy.map(|t| t.exact_model_id.clone());
    let min_src = req.minimum_evidence.unwrap_or(if req.strict_capability_matching {
        EvidenceSource::ProviderDeclared
    } else {
        EvidenceSource::Unknown
    });
    let mut eligible: Vec<(usize, TargetEvidence)> = Vec::new();
    let mut rejected: Vec<TargetRejection> = Vec::new();
    for (idx, t) in candidates.iter().enumerate() {
        if !req.strict_capability_matching && t.explicit_manual_legacy {
            eligible.push((idx, t.clone()));
            continue;
        }
        if let Some(exp) = t.expires_at_unix && exp <= now_unix && req.strict_capability_matching {
            rejected.push(TargetRejection { endpoint_id: t.endpoint_id.clone(), exact_model_id: t.exact_model_id.clone(), reason: "target capability evidence expired".into() });
            continue;
        }
        let needs_feature_proof = req.has_strict_feature_requirements();
        if (req.strict_capability_matching && needs_feature_proof || req.minimum_evidence.is_some()) && t.source < min_src {
            rejected.push(TargetRejection {
                endpoint_id: t.endpoint_id.clone(), exact_model_id: t.exact_model_id.clone(),
                reason: format!("evidence source {:?} is below required {:?}", t.source, min_src),
            });
            continue;
        }
        let has_cap = |cap: &str| -> bool {
            let norm = normalize_cap_token(cap);
            if min_src == EvidenceSource::Qualified {
                t.qualified_capabilities.iter().any(|c| normalize_cap_token(c) == norm)
            } else {
                t.qualified_capabilities.iter().chain(t.advertised_capabilities.iter()).any(|c| normalize_cap_token(c) == norm)
            }
        };
        let mut fail_reason: Option<String> = None;
        if req.required_input_modalities.contains(&InputModality::Image) && !has_cap("vision") {
            fail_reason = Some("target does not support required image input".into());
        } else if req.required_input_modalities.contains(&InputModality::Audio) && !has_cap("audio") {
            fail_reason = Some("target does not support required audio input".into());
        } else if req.tool_mode == RequirementMode::Required && !has_cap("tools") {
            fail_reason = Some("target does not support required tool calling".into());
        } else if req.structured_output_mode == RequirementMode::Required && !has_cap("structured_output") {
            fail_reason = Some("target does not support required structured output".into());
        } else if let Some(need) = req.requested_context_budget {
            match t.serving_context_limit {
                Some(limit) if limit < need => fail_reason = Some(format!("serving context limit {limit} is below requested {need}")),
                None if req.strict_capability_matching => fail_reason = Some("serving context limit is unknown".into()),
                _ => {}
            }
        }
        if let Some(reason) = fail_reason {
            rejected.push(TargetRejection { endpoint_id: t.endpoint_id.clone(), exact_model_id: t.exact_model_id.clone(), reason });
        } else {
            eligible.push((idx, t.clone()));
        }
    }
    eligible.sort_by(|(ia, a), (ib, b)| {
        b.source.cmp(&a.source)
            .then_with(|| b.serving_context_limit.unwrap_or(0).cmp(&a.serving_context_limit.unwrap_or(0)))
            .then_with(|| ia.cmp(ib))
    });
    let ranked: Vec<TargetEvidence> = eligible.into_iter().map(|(_, t)| t).collect();
    let selected = ranked.first().cloned();
    let shadow_differs = selected.as_ref().map(|s| (&s.endpoint_id, &s.exact_model_id))
        != legacy.map(|l| (&l.endpoint_id, &l.exact_model_id));
    TargetSelectionDecision {
        selected, eligible: ranked, rejected, shadow_differs_from_legacy: shadow_differs,
        legacy_choice_endpoint_id: legacy_ep, legacy_choice_model_id: legacy_model,
    }
}
/// Separate execution class for owned remote devices (`LocalOnly` always stays on this device).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteExecutionClass { ThisDeviceOnly, OwnedRemoteDevice }
/// Separates inference scope from model management, plugin installation, and wallet actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerAuthority { InferenceOnly, ModelManagement, PluginManagement, WalletActions }
/// Non-transitive approved device scope: can ONLY narrow via set intersection & revocation,
/// never expand from a remote peer's wider allowlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedDeviceScope {
    pub allowed_endpoint_ids: BTreeSet<String>,
    pub execution_class: RemoteExecutionClass,
    pub authority: PeerAuthority,
}
impl ApprovedDeviceScope {
    pub fn local_only() -> Self {
        Self { allowed_endpoint_ids: BTreeSet::new(), execution_class: RemoteExecutionClass::ThisDeviceOnly, authority: PeerAuthority::InferenceOnly }
    }
    pub fn for_owned_inference_devices(ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let allowed_endpoint_ids = ids.into_iter().map(|s| s.into().trim().to_string()).filter(|s| !s.is_empty()).collect();
        Self { allowed_endpoint_ids, execution_class: RemoteExecutionClass::OwnedRemoteDevice, authority: PeerAuthority::InferenceOnly }
    }
    /// Narrows this scope against live policy and revocations. Pure intersection: never expands.
    pub fn narrow_with(&self, current_policy_allowed: &BTreeSet<String>, revoked: &BTreeSet<String>) -> Self {
        let narrowed = self.allowed_endpoint_ids.iter()
            .filter(|id| current_policy_allowed.contains(*id) && !revoked.contains(*id))
            .cloned().collect();
        Self { allowed_endpoint_ids: narrowed, execution_class: self.execution_class, authority: self.authority }
    }
    /// Transport-boundary check executed before sending any request to an owned remote peer.
    pub fn authorize_destination(
        &self,
        endpoint_id: &str,
        required_authority: PeerAuthority,
        profile: SecurityProfile,
    ) -> Result<(), LocalServerError> {
        if profile == SecurityProfile::LocalOnly || self.execution_class == RemoteExecutionClass::ThisDeviceOnly {
            return Err(LocalServerError::ScopeDenied("LocalOnly execution forbids remote peer dispatch.".into()));
        }
        if required_authority != self.authority {
            return Err(LocalServerError::ScopeDenied(format!("Peer scope authority {:?} does not permit {:?}.", self.authority, required_authority)));
        }
        if !self.allowed_endpoint_ids.contains(endpoint_id) {
            return Err(LocalServerError::ScopeDenied(format!("Peer '{endpoint_id}' is outside the request's approved device scope.")));
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredLocalServer {
    pub kind: String, pub base_url: String, pub models: Vec<String>,
    #[serde(default)] pub model_capabilities: BTreeMap<String, Vec<String>>,
    #[serde(default)] pub execution_locality: ExecutionLocality,
    #[serde(default)] pub locality_note: String,
    #[serde(default)] pub target_evidence: Vec<TargetEvidence>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshPeerConfig {
    pub id: String, pub name: String, pub base_url: String, pub spki_sha256_pin: String,
    pub ed25519_pubkey_hex: String, #[serde(default)] pub hmac_secret_hex: Option<String>,
    #[serde(default)] pub tailscale_host: Option<String>, #[serde(default = "default_peer_enabled")] pub enabled: bool,
}
fn default_peer_enabled() -> bool { true }
impl MeshPeerConfig {
    pub fn validate(&self) -> Result<(), LocalServerError> {
        let url = Url::parse(&self.base_url).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))?;
        let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return Err(LocalServerError::MeshConfigInvalid("Mesh peers require credential-free https:// with pinned TLS 1.3 SPKI.".into()));
        }
        if !hex64(&self.spki_sha256_pin) || !hex64(&self.ed25519_pubkey_hex) || self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(LocalServerError::MeshConfigInvalid("Mesh peer requires non-empty id/name and 64-hex SPKI pin + Ed25519 key.".into()));
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct MeshPeerRegistry { path: PathBuf }
impl MeshPeerRegistry {
    pub fn default_path() -> PathBuf { default_data_dir().join("mesh-peers.json") }
    pub fn open(path: impl Into<PathBuf>) -> Self { Self { path: path.into() } }
    pub fn path(&self) -> &Path { &self.path }
    pub fn list(&self) -> Vec<MeshPeerConfig> {
        fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn pair(&self, peer: MeshPeerConfig) -> Result<MeshPeerConfig, LocalServerError> {
        peer.validate()?;
        let mut peers = self.list();
        peers.retain(|p| p.id != peer.id);
        peers.push(peer.clone());
        self.save(&peers)?;
        Ok(peer)
    }
    pub fn unpair(&self, peer_id: &str) -> Result<bool, LocalServerError> {
        let mut peers = self.list();
        let before = peers.len();
        peers.retain(|p| p.id != peer_id);
        if peers.len() == before { return Ok(false); }
        self.save(&peers)?;
        Ok(true)
    }
    fn save(&self, peers: &[MeshPeerConfig]) -> Result<(), LocalServerError> {
        let bytes = serde_json::to_vec_pretty(peers).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))?;
        write_owner_only_atomically(&self.path, &bytes).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))
    }
}
#[derive(Debug, Clone)]
pub struct CloakMeshClient { peer: MeshPeerConfig, http: Client }
type HmacSha256 = Hmac<Sha256>;
impl CloakMeshClient {
    pub fn new(peer: MeshPeerConfig) -> Result<Self, LocalServerError> {
        peer.validate()?;
        let http = Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy()
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(180))
            .build().map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        Ok(Self { peer, http })
    }
    pub fn peer(&self) -> &MeshPeerConfig { &self.peer }
    /// Honest transport capability marker: `reqwest` default client does not yet install
    /// a custom TLS SPKI verifier, so callers MUST NOT advertise transport-pinned verification.
    pub const fn transport_spki_pin_verified(&self) -> bool { false }
    pub fn auth_headers(&self, method: &str, path: &str, body: &[u8]) -> Vec<(&'static str, String)> {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.auth_headers_at(method, path, body, ts)
    }
    pub fn auth_headers_at(&self, method: &str, path: &str, body: &[u8], ts: u64) -> Vec<(&'static str, String)> {
        let (scheme, sig) = if let Some(secret) = self.peer.hmac_secret_hex.as_deref() {
            let key_bytes = hex::decode(secret).unwrap_or_else(|_| secret.as_bytes().to_vec());
            let mut mac = HmacSha256::new_from_slice(&key_bytes).expect("HMAC accepts any key size");
            mac.update(format!("{ts}|{method}|{path}|").as_bytes());
            mac.update(body);
            ("hmac-sha256", hex::encode(mac.finalize().into_bytes()))
        } else {
            let marker = hex::encode(cloak_core::sha256(&[self.peer.ed25519_pubkey_hex.as_bytes(), format!("|{ts}|{method}|{path}|").as_bytes(), body].concat()));
            ("unauthenticated-marker-no-hmac", marker)
        };
        vec![
            ("X-Cloak-Mesh-Peer", self.peer.id.clone()),
            ("X-Cloak-Mesh-Pin", self.peer.spki_sha256_pin.clone()),
            ("X-Cloak-Mesh-Ts", ts.to_string()),
            ("X-Cloak-Mesh-Sig", sig),
            ("X-Cloak-Mesh-Auth-Scheme", scheme.to_string()),
        ]
    }
    /// Constant-time HMAC-SHA256 verification with bounded replay window (`max_skew_secs`).
    #[allow(clippy::too_many_arguments)]
    pub fn verify_hmac_signature(&self, ts: u64, method: &str, path: &str, body: &[u8], sig_hex: &str, now_unix: u64, max_skew_secs: u64) -> bool {
        if now_unix.abs_diff(ts) > max_skew_secs { return false; }
        let Some(secret) = self.peer.hmac_secret_hex.as_deref() else { return false; };
        let Ok(sig_bytes) = hex::decode(sig_hex) else { return false; };
        let key_bytes = hex::decode(secret).unwrap_or_else(|_| secret.as_bytes().to_vec());
        let Ok(mut mac) = HmacSha256::new_from_slice(&key_bytes) else { return false; };
        mac.update(format!("{ts}|{method}|{path}|").as_bytes());
        mac.update(body);
        mac.verify_slice(&sig_bytes).is_ok()
    }
    pub async fn post_json(&self, path: &str, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        let mut req = self.http.post(format!("{}{path}", self.peer.base_url.trim_end_matches('/'))).header("Content-Type", "application/json");
        for (k, v) in self.auth_headers("POST", path, body) { req = req.header(k, v); }
        let resp = req.body(body.to_vec()).send().await.map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
    /// Enforces non-transitive `ApprovedDeviceScope` at the transport boundary before sending.
    pub async fn post_json_scoped(&self, scope: &ApprovedDeviceScope, profile: SecurityProfile, path: &str, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        scope.authorize_destination(&self.peer.id, PeerAuthority::InferenceOnly, profile)?;
        self.post_json(path, body).await
    }
}
#[derive(Debug, Error)]
pub enum LocalServerError {
    #[error(
        "Refused non-loopback local server address '{0}'. External local servers must listen on 127.0.0.1 only."
    )]
    NonLoopbackRejected(String),
    #[error("Invalid Cloak Mesh peer configuration: {0}")]
    MeshConfigInvalid(String),
    #[error("Peer request denied by approved device scope: {0}")]
    ScopeDenied(String),
    #[error("Local server unreachable: {0}")]
    Unreachable(String),
    #[error("Local server returned HTTP {0}.")]
    InvalidStatus(u16),
    #[error("{message}")]
    ClientError { status: u16, message: String },
    #[error("Local server reply failed: {0}")]
    Stream(#[from] ChatStreamError),
}
/// Loopback-only HTTP client for local OpenAI-compatible inference servers
/// (`Ollama`, `LM Studio`, `llama-server`, `Jan`). Never follows redirects and
/// never uses system HTTP proxies so local prompts cannot be diverted off-device.
#[derive(Debug, Clone)]
pub struct LocalLoopbackClient {
    base_url: String,
    http: Client,
}
impl LocalLoopbackClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, LocalServerError> {
        let raw = base_url.into();
        let trimmed = raw.trim().trim_end_matches('/').to_string();
        if !is_loopback_url(&trimmed) {
            return Err(LocalServerError::NonLoopbackRejected(trimmed));
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        Ok(Self {
            base_url: trimmed,
            http,
        })
    }
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    pub async fn fetch_models(&self) -> Result<Vec<u8>, LocalServerError> {
        if !is_loopback_url(&self.base_url) {
            return Err(LocalServerError::NonLoopbackRejected(self.base_url.clone()));
        }
        let endpoint = format!("{}/v1/models", self.base_url);
        let resp = self
            .http
            .get(&endpoint)
            .send()
            .await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(LocalServerError::InvalidStatus(resp.status().as_u16()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
    pub async fn chat_completions(&self, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        self.post_chat(body)
            .await?
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
    pub async fn embeddings(&self, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        if !is_loopback_url(&self.base_url) { return Err(LocalServerError::NonLoopbackRejected(self.base_url.clone())); }
        let resp = self.http.post(format!("{}/v1/embeddings", self.base_url))
            .header("Content-Type", "application/json").body(body.to_vec()).send().await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
    pub async fn chat_completions_stream(
        &self,
        body: &[u8],
        redaction_map: Option<cloak_core::RedactionMap>,
    ) -> Result<tokio::sync::mpsc::Receiver<crate::provider_stream::StreamEvent>, LocalServerError> {
        let mut parsed: Value = serde_json::from_slice(body).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = parsed.as_object_mut() { obj.insert("stream".into(), Value::Bool(true)); }
        let encoded = serde_json::to_vec(&parsed).unwrap_or_else(|_| body.to_vec());
        let mut resp = self.post_chat(&encoded).await?;
        let is_sse = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        let host = self.base_url.clone();
        tokio::spawn(async move {
            use crate::provider_stream::{IncrementalSseTranslator, StreamEvent};
            if is_sse {
                let mut tr = IncrementalSseTranslator::new(host, None, redaction_map);
                loop {
                    match resp.chunk().await {
                        Ok(Some(chunk)) => {
                            for ev in tr.push_bytes(&chunk) { if tx.send(ev).await.is_err() { return; } }
                        }
                        Ok(None) => {
                            let _ = tx.send(StreamEvent::Cancelled { upstream_confirmed: false }).await;
                            return;
                        }
                        Err(e) => {
                            let _ = tx.send(StreamEvent::Failed { code: "local_stream_failed".into(), message: e.to_string() }).await;
                            return;
                        }
                    }
                }
            } else if let Ok(raw) = resp.bytes().await {
                let (final_bytes, _) = match redaction_map { Some(ref m) => cloak_core::PrivacyShield::restore_completion_json(&raw, m), None => (raw.to_vec(), 0) };
                if let Ok(v) = serde_json::from_slice::<Value>(&final_bytes) {
                    let _ = tx.send(StreamEvent::Started { upstream_request_id: v.get("id").and_then(Value::as_str).map(str::to_string), served_host: host, model_version: v.get("model").and_then(Value::as_str).map(str::to_string) }).await;
                    if let Some(r) = v.pointer("/choices/0/message/reasoning_content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        let _ = tx.send(StreamEvent::ReasoningDelta { text: r.into() }).await;
                    }
                    if let Some(t) = v.pointer("/choices/0/message/content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        let _ = tx.send(StreamEvent::TextDelta { text: t.into() }).await;
                    }
                    if let Some(tcs) = v.pointer("/choices/0/message/tool_calls").and_then(Value::as_array) {
                        for (i, tc) in tcs.iter().enumerate() {
                            let _ = tx.send(StreamEvent::ToolCallDelta {
                                index: tc.get("index").and_then(Value::as_u64).unwrap_or(i as u64) as usize,
                                id: tc.get("id").and_then(Value::as_str).map(str::to_string),
                                name: tc.pointer("/function/name").and_then(Value::as_str).map(str::to_string),
                                arguments_delta: tc.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("").into(),
                            }).await;
                        }
                    }
                    let finish = v.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("stop").into();
                    let usage = v.get("usage").and_then(cloak_core::NormalizedTokenUsage::from_usage_value);
                    let _ = tx.send(StreamEvent::Completed { finish_reason: finish, usage, cost: None, tool_calls: Vec::new() }).await;
                } else {
                    let _ = tx.send(StreamEvent::Failed { code: "invalid_upstream_response".into(), message: "Local server returned unreadable JSON.".into() }).await;
                }
            }
        });
        Ok(rx)
    }
    /// Asks for a streamed reply (`body` sets `"stream": true`), hands each
    /// piece of its text to `on_text` as it arrives, and returns the whole text.
    /// Dropping the future closes the connection, which ends the reply.
    pub async fn stream_chat_completions(
        &self,
        body: &[u8],
        on_text: impl FnMut(&str),
    ) -> Result<String, LocalServerError> {
        let resp = self.post_chat(body).await?;
        Ok(read_chat_stream(resp, None, on_text).await?.text)
    }
    async fn post_chat(&self, body: &[u8]) -> Result<reqwest::Response, LocalServerError> {
        if !is_loopback_url(&self.base_url) {
            return Err(LocalServerError::NonLoopbackRejected(self.base_url.clone()));
        }
        let endpoint = format!("{}/v1/chat/completions", self.base_url);
        let resp = self
            .http
            .post(&endpoint)
            .header("Content-Type", "application/json")
            .body(body.to_vec())
            .send()
            .await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            if (400..500).contains(&status) {
                let text = resp.text().await.unwrap_or_default();
                let message = extract_local_error_message(&text)
                    .unwrap_or_else(|| format!("Local server rejected the request (HTTP {status})."));
                return Err(LocalServerError::ClientError { status, message });
            }
            return Err(LocalServerError::InvalidStatus(status));
        }
        Ok(resp)
    }
}
fn extract_local_error_message(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(msg) = v.get("error").and_then(|e| e.get("message").or(Some(e))).and_then(Value::as_str)
            && !msg.trim().is_empty()
        {
            return Some(msg.trim().chars().take(400).collect());
        }
        if let Some(msg) = v.get("message").and_then(Value::as_str)
            && !msg.trim().is_empty()
        {
            return Some(msg.trim().chars().take(400).collect());
        }
    }
    Some(trimmed.chars().take(400).collect())
}
/// Probes standard loopback OpenAI-compatible local AI servers (`127.0.0.1` only).
pub async fn discover_loopback_servers(timeout: Duration) -> Vec<DiscoveredLocalServer> {
    let targets = [
        ("Ollama", "http://127.0.0.1:11434"),
        ("LM Studio", "http://127.0.0.1:1234"),
        ("llama-server", "http://127.0.0.1:8080"),
        ("Splash", "http://127.0.0.1:8000"),
        ("Jan", "http://127.0.0.1:1337"),
    ];
    let Ok(client) = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(timeout)
        .build()
    else {
        return Vec::new();
    };
    let mut handles = Vec::with_capacity(targets.len());
    for (kind, base) in targets {
        let http = client.clone();
        handles.push(tokio::spawn(async move {
            let endpoint = format!("{base}/v1/models");
            let resp = http.get(&endpoint).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let bytes = resp.bytes().await.ok()?;
            let root = serde_json::from_slice::<Value>(&bytes).ok()?;
            let now_unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let mut target_evidence = parse_target_evidence_from_models_list(kind, base, &root, now_unix, 300);
            if target_evidence.is_empty() {
                return None;
            }
            // Enrich with loopback-only, zero-prompt native metadata endpoints so external local
            // runtimes emit ProviderDeclared capabilities & serving context instead of NameInferred.
            match kind {
                "LM Studio" => {
                    if let Ok(r) = http.get(format!("{base}/api/v0/models")).send().await
                        && r.status().is_success()
                        && let Ok(v) = r.json::<Value>().await
                    {
                        apply_lm_studio_v0_metadata(&mut target_evidence, &v);
                    }
                }
                "llama-server" => {
                    if let Ok(r) = http.get(format!("{base}/props")).send().await
                        && r.status().is_success()
                        && let Ok(v) = r.json::<Value>().await
                    {
                        apply_llama_server_props_metadata(&mut target_evidence, &v);
                    }
                }
                "Ollama" => {
                    for ev in target_evidence.iter_mut().take(12) {
                        let req_body = serde_json::json!({ "name": ev.exact_model_id });
                        if let Ok(r) = http.post(format!("{base}/api/show")).json(&req_body).send().await
                            && r.status().is_success()
                            && let Ok(v) = r.json::<Value>().await
                        {
                            apply_ollama_show_metadata(ev, &v);
                        }
                    }
                }
                _ => {}
            }
            let models: Vec<String> = target_evidence.iter().map(|t| t.exact_model_id.clone()).collect();
            let model_capabilities: BTreeMap<String, Vec<String>> = target_evidence.iter()
                .map(|t| (t.exact_model_id.clone(), t.advertised_capabilities.clone()))
                .collect();
            Some(DiscoveredLocalServer {
                kind: kind.to_string(),
                base_url: base.to_string(),
                models,
                model_capabilities,
                execution_locality: ExecutionLocality::ExternalLoopbackUnverified,
                locality_note: external_loopback_locality_note(kind),
                target_evidence,
            })
        }));
    }
    let mut discovered = Vec::new();
    for handle in handles {
        if let Ok(Some(item)) = handle.await {
            discovered.push(item);
        }
    }
    discovered
}
pub fn classify_discovered_model_capabilities(model_id: &str) -> Vec<String> {
    let low = model_id.to_ascii_lowercase();
    let mut caps: Vec<String> = [
        (["embed", "bge-", "nomic", "e5-"].iter().any(|k| low.contains(k)), "embeddings"),
        (["decision", "systemone", "jev"].iter().any(|k| low.contains(k)), "decision"),
        (low.contains("rerank"), "rerank"),
        (["vl", "vision", "inkling"].iter().any(|k| low.contains(k)), "vision"),
    ].into_iter().filter(|(on, _)| *on).map(|(_, c)| c.into()).collect();
    if caps.is_empty() || caps == ["vision"] { caps.push("chat".into()); }
    caps
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_validator_strictly_rejects_non_loopback_urls() {
        for ok in ["http://127.0.0.1:11434", "http://localhost:1234", "http://[::1]:8080"] { assert!(is_loopback_url(ok)); }
        for bad in ["https://127.0.0.1:11434", "http://0.0.0.0:11434", "http://192.168.1.50:11434", "http://10.0.0.5:11434", "http://api.openai.com/v1", "http://user:pass@127.0.0.1:11434", "not-a-url"] {
            assert!(!is_loopback_url(bad));
        }
        assert!(matches!(LocalLoopbackClient::new("http://192.168.1.10:11434"), Err(LocalServerError::NonLoopbackRejected(_))));
    }
    #[test]
    fn capability_tagging_and_mesh_peer_registry_pinning() {
        assert!(classify_discovered_model_capabilities("nomic-embed-text-v1.5").contains(&"embeddings".to_string()));
        assert!(classify_discovered_model_capabilities("jev-systemone-0.6b").contains(&"decision".to_string()));
        assert!(classify_discovered_model_capabilities("qwen3-8b").contains(&"chat".to_string()));
        let dir = tempfile::tempdir().unwrap();
        let reg = MeshPeerRegistry::open(dir.path().join("mesh-peers.json"));
        let mut peer = MeshPeerConfig {
            id: "home-rig".into(), name: "Home 4090".into(), base_url: "http://100.64.0.1:9443".into(),
            spki_sha256_pin: "a".repeat(64), ed25519_pubkey_hex: "b".repeat(64),
            hmac_secret_hex: Some("c".repeat(64)), tailscale_host: Some("home-rig.ts.net".into()), enabled: true,
        };
        assert!(matches!(reg.pair(peer.clone()), Err(LocalServerError::MeshConfigInvalid(_))));
        peer.base_url = "https://home-rig.ts.net:9443".into();
        reg.pair(peer.clone()).unwrap();
        let client = CloakMeshClient::new(peer).unwrap();
        assert!(!client.transport_spki_pin_verified());
        let hdrs = client.auth_headers_at("POST", "/v1/chat/stream", b"{}", 1_800_000_000);
        assert_eq!(hdrs.len(), 5);
        assert_eq!(hdrs[4], ("X-Cloak-Mesh-Auth-Scheme", "hmac-sha256".to_string()));
        assert!(client.verify_hmac_signature(1_800_000_000, "POST", "/v1/chat/stream", b"{}", &hdrs[3].1, 1_800_000_010, 60));
        assert!(!client.verify_hmac_signature(1_800_000_000, "POST", "/v1/chat/stream", b"{}", &hdrs[3].1, 1_800_000_500, 60));
        assert!(!client.verify_hmac_signature(1_800_000_000, "POST", "/v1/chat/stream", b"tampered", &hdrs[3].1, 1_800_000_010, 60));
        assert!(reg.list().len() == 1 && reg.unpair("home-rig").unwrap() && reg.list().is_empty());
    }
    #[test]
    fn exact_target_evidence_separates_identical_model_ids_and_forbids_unsafe_fallback() {
        let now = 1_800_000_000u64;
        let ep_text = TargetEvidence {
            provider_id: "Ollama".into(), endpoint_id: "http://127.0.0.1:11434".into(), runtime_instance_id: Some("r1".into()),
            exact_model_id: "qwen3-vl:8b".into(), revision_or_artifact_id: Some("sha256:aaa".into()),
            advertised_capabilities: vec!["chat".into()], qualified_capabilities: vec![],
            serving_context_limit: Some(4096), observed_at_unix: now, expires_at_unix: Some(now + 300),
            source: EvidenceSource::ProviderDeclared, explicit_manual_legacy: false,
        };
        let ep_vision = TargetEvidence {
            provider_id: "LM Studio".into(), endpoint_id: "http://127.0.0.1:1234".into(), runtime_instance_id: Some("r2".into()),
            exact_model_id: "qwen3-vl:8b".into(), revision_or_artifact_id: Some("sha256:bbb".into()),
            advertised_capabilities: vec!["chat".into(), "vision".into(), "tools".into()], qualified_capabilities: vec![],
            serving_context_limit: Some(32768), observed_at_unix: now, expires_at_unix: Some(now + 300),
            source: EvidenceSource::ProviderDeclared, explicit_manual_legacy: false,
        };
        let req = ExecutionRequirements {
            operation: "/v1/chat/completions".into(),
            required_input_modalities: vec![InputModality::Text, InputModality::Image],
            tool_mode: RequirementMode::Required, structured_output_mode: RequirementMode::None,
            requested_context_budget: Some(16384), minimum_evidence: Some(EvidenceSource::ProviderDeclared),
            strict_capability_matching: true,
        };
        // Two endpoints share the exact same model ID; strict selection picks ONLY the eligible endpoint & flags shadow diff!
        let decision = evaluate_target_candidates(&[ep_text.clone(), ep_vision.clone()], &req, now + 10);
        assert_eq!(decision.selected.as_ref().map(|s| s.endpoint_id.as_str()), Some("http://127.0.0.1:1234"));
        assert!(decision.shadow_differs_from_legacy);
        assert_eq!(decision.rejected.len(), 1);
        // When NO target satisfies mandatory image input, strict mode returns None (NEVER copies Mesh's unsafe fallback).
        let no_match = evaluate_target_candidates(std::slice::from_ref(&ep_text), &req, now + 10);
        assert!(no_match.selected.is_none());
        assert_eq!(no_match.rejected.len(), 1);
        // Name-inferred heuristic MUST NOT satisfy strict mandatory requirements.
        let inferred = TargetEvidence {
            source: EvidenceSource::NameInferred, advertised_capabilities: vec!["chat".into(), "vision".into(), "tools".into()],
            ..ep_vision.clone()
        };
        assert!(evaluate_target_candidates(&[inferred], &req, now + 10).selected.is_none());
        // Explicit manual legacy endpoint remains usable under non-strict explicit mode.
        let legacy = TargetEvidence { explicit_manual_legacy: true, ..ep_text };
        let non_strict = ExecutionRequirements { strict_capability_matching: false, minimum_evidence: None, ..req };
        assert_eq!(evaluate_target_candidates(&[legacy], &non_strict, now + 10).selected.as_ref().map(|s| s.endpoint_id.as_str()), Some("http://127.0.0.1:11434"));
    }
    #[test]
    fn approved_device_scope_only_narrows_and_enforces_local_only_and_authority() {
        let scope = ApprovedDeviceScope::for_owned_inference_devices(["laptop", "workstation"]);
        // A peer knowing "friend-box" cannot expand scope; revoking "workstation" narrows immediately.
        let peer_wide_policy = BTreeSet::from(["laptop".into(), "workstation".into(), "friend-box".into()]);
        let revoked = BTreeSet::from(["workstation".into()]);
        let narrowed = scope.narrow_with(&peer_wide_policy, &revoked);
        assert_eq!(narrowed.allowed_endpoint_ids, BTreeSet::from(["laptop".into()]));
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::InferenceOnly, SecurityProfile::PrivateCloud).is_ok());
        assert!(narrowed.authorize_destination("workstation", PeerAuthority::InferenceOnly, SecurityProfile::PrivateCloud).is_err());
        assert!(narrowed.authorize_destination("friend-box", PeerAuthority::InferenceOnly, SecurityProfile::PrivateCloud).is_err());
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::WalletActions, SecurityProfile::PrivateCloud).is_err());
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::InferenceOnly, SecurityProfile::LocalOnly).is_err());
    }
    #[test]
    fn base64_image_does_not_inflate_context_budget_and_native_local_probes_upgrade_evidence() {
        // 1. A 900 KB base64 PNG data URI with max_tokens=1024 MUST NOT look like 300k text tokens.
        let big_png = format!("data:image/png;base64,{}", "A".repeat(900_000));
        let body = serde_json::json!({
            "model": "qwen3-vl:8b", "max_tokens": 1024,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "Describe this chart."}, {"type": "image_url", "image_url": {"url": big_png}}]}]
        });
        let req = extract_execution_requirements(&body, "/v1/chat/completions", true);
        assert!(req.required_input_modalities.contains(&InputModality::Image));
        let budget = req.requested_context_budget.unwrap();
        assert!(budget > 2_000 && budget < 4_096, "expected ~2.1k tokens, got {budget}");
        // 2. Native metadata enrichment upgrades Ollama, LM Studio, and llama-server to ProviderDeclared.
        let raw_list = serde_json::json!({"data": [{"id": "qwen3-vl:8b"}]});
        let mut lm_ev = parse_target_evidence_from_models_list("LM Studio", "http://127.0.0.1:1234", &raw_list, 100, 300);
        assert_eq!(lm_ev[0].source, EvidenceSource::NameInferred);
        apply_lm_studio_v0_metadata(&mut lm_ev, &serde_json::json!({
            "data": [{"id": "qwen3-vl:8b", "type": "vlm", "quantization": "Q4_K_M", "max_context_length": 65536, "loaded_context_length": 16384, "capabilities": ["tool_use"]}]
        }));
        assert_eq!(lm_ev[0].source, EvidenceSource::ProviderDeclared);
        assert_eq!(lm_ev[0].serving_context_limit, Some(16384));
        assert!(lm_ev[0].advertised_capabilities.contains(&"vision".into()) && lm_ev[0].advertised_capabilities.contains(&"tools".into()));
        // Now the 900 KB base64 image request passes strict evaluation against this 16k target!
        assert!(evaluate_target_candidates(&lm_ev, &req, 110).selected.is_some());
        let mut ol_ev = parse_target_evidence_from_models_list("Ollama", "http://127.0.0.1:11434", &raw_list, 100, 300);
        apply_ollama_show_metadata(&mut ol_ev[0], &serde_json::json!({
            "capabilities": ["completion", "vision", "tools"], "parameters": "temperature 0.7\nnum_ctx 8192",
            "model_info": {"qwen3vl.context_length": 32768}, "details": {"quantization_level": "Q4_K_M"}
        }));
        assert_eq!(ol_ev[0].source, EvidenceSource::ProviderDeclared);
        assert_eq!(ol_ev[0].serving_context_limit, Some(8192));
        assert!(ol_ev[0].advertised_capabilities.contains(&"vision".into()) && ol_ev[0].advertised_capabilities.contains(&"tools".into()));
        let mut ll_ev = parse_target_evidence_from_models_list("llama-server", "http://127.0.0.1:8080", &raw_list, 100, 300);
        apply_llama_server_props_metadata(&mut ll_ev, &serde_json::json!({
            "default_generation_settings": {"n_ctx": 32768}, "modalities": {"vision": false, "audio": false},
            "chat_template_caps": {"supports_tools": true}, "model_path": "/models/qwen3-text.gguf"
        }));
        assert_eq!(ll_ev[0].source, EvidenceSource::ProviderDeclared);
        assert_eq!(ll_ev[0].serving_context_limit, Some(32768));
        assert!(!ll_ev[0].advertised_capabilities.contains(&"vision".into()));
        assert!(evaluate_target_candidates(&ll_ev, &req, 110).selected.is_none());
    }
    #[test]
    fn external_locality_and_network_exposure_guard_revoke_on_network_change() {
        assert!(external_loopback_locality_note("LM Studio").contains("LM Link"));
        assert!(external_loopback_locality_note("Ollama").contains("not verified"));
        let mut guard = NetworkExposureGuard::new();
        assert_eq!(guard.scope(), &ExposureScope::LoopbackOnly);
        assert!(!guard.check_or_revoke(Some("wifi:home-ssid")));
        assert!(guard.grant_for_network("   ").is_err());
        guard.grant_for_network("wifi:home-ssid").unwrap();
        assert!(guard.check_or_revoke(Some("wifi:home-ssid")));
        // Changing network (e.g. moving to coffee shop Wi-Fi or disconnecting) auto-revokes exposure.
        assert!(!guard.check_or_revoke(Some("wifi:cafe-guest")));
        assert_eq!(guard.scope(), &ExposureScope::LoopbackOnly);
        assert!(!guard.check_or_revoke(Some("wifi:home-ssid")));
    }
    #[tokio::test]
    async fn loopback_client_refuses_http_redirects_fail_closed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/v1/models\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        });
        let client = LocalLoopbackClient::new(format!("http://{addr}")).unwrap();
        assert!(matches!(client.fetch_models().await, Err(LocalServerError::InvalidStatus(302))));
        srv.await.unwrap();
    }
}
