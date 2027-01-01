pub mod nanocode;
pub mod probe;

use std::collections::{BTreeMap, BTreeSet, HashMap}; use std::fs; use std::path::{Path, PathBuf}; use std::sync::{Mutex, OnceLock}; use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use cloak_core::{SecurityProfile, storage::{default_data_dir, write_owner_only_atomically}}; use hmac::{Hmac, Mac}; use reqwest::Client; use serde::{Deserialize, Serialize};
use serde_json::Value; use sha2::Sha256; use thiserror::Error; use url::{Host, Url}; use crate::chat_stream::{ChatStreamError, local_completion_text, read_reply};
fn parse_plain_http_url(raw_url: &str) -> Option<Url> {
    let url = Url::parse(raw_url.trim()).ok()?;
    (url.scheme() == "http" && url.username().is_empty() && url.password().is_none()
        && url.query().is_none() && url.fragment().is_none())
        .then_some(url)
}

/// Strictly validates that `raw_url` is plain HTTP targeting ONLY loopback
/// (`127.0.0.1`, `localhost`, or `[::1]`) with no credentials/userinfo, query, or fragment.
/// Rejects HTTPS, remote IPs, RFC1918 LAN IPs, and malformed URLs.
pub fn is_loopback_url(raw_url: &str) -> bool {
    parse_plain_http_url(raw_url).is_some_and(|url| match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    })
}

/// Strictly validates that `raw_url` targets a numeric loopback IP (`127.0.0.1` or `[::1]`)
/// with plain HTTP and zero userinfo, query, or fragment (eliminates `localhost` DNS rebinding).
pub fn is_numeric_loopback_url(raw_url: &str) -> bool {
    parse_plain_http_url(raw_url).is_some_and(|url| match url.host() {
        Some(Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        _ => false,
    })
}

/// Rewrites validated loopback URLs (`localhost`, `127.x.x.x`, `[::1]`) to a canonical numeric
/// loopback URL (`http://127.0.0.1[:port]` or `http://[::1][:port]`) without trailing slash.
pub fn canonicalize_loopback_to_numeric(raw_url: &str) -> Option<String> {
    if !is_loopback_url(raw_url) { return None; }
    let mut url = Url::parse(raw_url.trim()).ok()?;
    if matches!(url.host(), Some(Host::Domain(_))) { url.set_host(Some("127.0.0.1")).ok()?; }
    Some(url.as_str().trim_end_matches('/').to_string())
}

/// Parses a `major.minor.patch` semver tuple from server version strings like `"v26.12.4"`.
pub fn parse_semver_triple(raw: &str) -> Option<(u32, u32, u32)> {
    let core = raw.trim().trim_start_matches(['v', 'V']).split(['-', '+', ' ']).next()?;
    let mut parts = core.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next().unwrap_or("0").parse().ok()?))
}

/// Minimum `oMLX` release with Muse Glimmer inline MP4 video (`#6713`), per-request LoRA
/// switching (`#6361`), NemoChonk Flash -30 GB (`#6626`), and `/v1/systemone` prefix reuse (`#6250`).
pub const OMLX_MIN_V088: (u32, u32, u32) = (0, 8, 8);

/// Model types that support native inline MP4 video in `oMLX >= 0.8.8` (`omlx/utils/video.py`).
pub const OMLX_NATIVE_VIDEO_MODEL_TYPES: &[&str] = &["muse_glimmer", "qwen4_moe", "qwen3_5", "qwen3_5_moe"];

/// Returns `true` when `version` parses as `oMLX >= 0.8.8`.
pub fn omlx_supports_v088(version: Option<&str>) -> bool {
    version.and_then(parse_semver_triple).is_some_and(|triple| triple >= OMLX_MIN_V088)
}

/// Returns `true` when an `oMLX` `/v1/models` `model_type` supports native inline video input.
pub fn is_omlx_native_video_model_type(model_type: &str) -> bool {
    OMLX_NATIVE_VIDEO_MODEL_TYPES.contains(&model_type.trim().to_ascii_lowercase().as_str())
}

/// Applies `oMLX` `/v1/models` (`model_type`, `max_model_len`, `:adapter` profiles) metadata
/// to upgrade `TargetEvidence` accurately without over-claiming capabilities on older builds.
pub fn apply_omlx_models_metadata(evidence: &mut [TargetEvidence], root: &Value, version: Option<&str>) {
    let Some(items) = root.get("data").and_then(Value::as_array) else { return; };
    let is_088 = omlx_supports_v088(version);
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim) else { continue; };
        let Some(ev) = evidence.iter_mut().find(|t| t.exact_model_id == id) else { continue; };
        let mut caps: BTreeSet<String> = ev.advertised_capabilities.iter().cloned().collect();
        let mut declared = false;
        if let Some(mt) = item.get("model_type").and_then(Value::as_str) {
            let low = mt.trim().to_ascii_lowercase();
            declared = true;
            let extra: &[&str] = if is_088 && is_omlx_native_video_model_type(&low) {
                &["chat", "vision", "video"]
            } else {
                match low.as_str() {
                    "decision" | "hindsight" | "clef" | "openjev" | "d1" | "systemone" => &["decision"],
                    "vlm" => &["chat", "vision"],
                    "embedding" | "embeddings" => &["embeddings"],
                    "reranker" | "rerank" => &["rerank"],
                    _ => &[],
                }
            };
            caps.extend(extra.iter().map(|s| (*s).into()));
        }
        if is_088 && id.contains(':') && !id.ends_with(':') { caps.insert("lora_profile".into()); }
        if let Some(ctx) = item.get("max_model_len").and_then(Value::as_u64).filter(|&n| n > 0) {
            ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32);
        }
        if declared {
            if caps.is_empty() { caps.insert("chat".into()); }
            ev.advertised_capabilities = caps.into_iter().collect();
            ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
        } else if !caps.is_empty() {
            ev.advertised_capabilities = caps.into_iter().collect();
        }
    }
}

/// Applies provider-specific static capability/metadata enrichment (`mlx-exl3`, `oMLX`,
/// `muse-inference`) so `cloak-door` and `cloak-desktop-service` share one source of truth.
pub fn apply_static_provider_evidence(
    kind: &str,
    evidence: &mut [TargetEvidence],
    root: &Value,
    version: Option<&str>,
) {
    match kind {
        "mlx-exl3" => {
            for ev in evidence {
                ev.advertised_capabilities = vec!["chat".into()];
                ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
            }
        }
        "oMLX" => apply_omlx_models_metadata(evidence, root, version),
        "muse-inference" => {
            for ev in evidence {
                let mut caps: BTreeSet<String> = ev.advertised_capabilities.iter().cloned().collect();
                caps.extend(["chat", "vision", "video", "tools"].into_iter().map(str::to_string));
                ev.advertised_capabilities = caps.into_iter().collect();
            }
        }
        _ => {}
    }
}

/// Capability guard for external loopback runtimes before dispatch.
/// Enforces text-only / no-`response_format` / no-tools on preview `mlx-exl3`.
pub fn check_external_capability_guard(kind: &str, body: &Value) -> Result<(), LocalServerError> {
    if !kind.eq_ignore_ascii_case("mlx-exl3") { return Ok(()); }
    let req = extract_execution_requirements(body, "/v1/chat/completions", true);
    let msg = if req.required_input_modalities.iter().any(|m| *m != InputModality::Text) {
        Some("mlx-exl3 preview supports text-only inputs; image/audio attachments are not supported.")
    } else if req.structured_output_mode != RequirementMode::None {
        Some("mlx-exl3 preview does not support response_format / JSON schema constraints.")
    } else if req.tool_mode != RequirementMode::None {
        Some("mlx-exl3 preview does not support tool calling; choose a qualified tool-capable model.")
    } else {
        None
    };
    match msg {
        Some(m) => Err(LocalServerError::ClientError { status: 422, message: m.into() }),
        None => Ok(()),
    }
}

/// Rejects silent model substitution or missing model echo under strict model-ID verification.
pub fn verify_strict_model_echo(requested_model: &str, echoed_model: Option<&str>) -> Result<(), LocalServerError> {
    let req = requested_model.trim();
    let Some(echo) = echoed_model.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(LocalServerError::ClientError {
            status: 404,
            message: format!("Server omitted echoed model ID for strict request '{req}' (enable --strict-model-ids on mlx-serve)."),
        });
    };
    if !echo.eq_ignore_ascii_case(req) {
        return Err(LocalServerError::ClientError {
            status: 404,
            message: format!("Server answered with model '{echo}' instead of requested '{req}' (enable --strict-model-ids on mlx-serve)."),
        });
    }
    Ok(())
}
/// Distinguishes Cloak's owned on-device runtime from external loopback HTTP
/// servers whose execution locality Cloak cannot cryptographically prove
/// (e.g. LM Studio with LM Link or remote MCP forwarding).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum ExecutionLocality { VerifiedOnDevice, #[default]
    ExternalLoopbackUnverified, }
pub fn external_loopback_locality_note(kind: &str) -> String {
    if kind.eq_ignore_ascii_case("LM Studio") {
        concat!(
            "External loopback API — execution location is not verified by Cloak ",
            "(LM Link or remote MCP tools may forward requests off-device).",
        )
        .into()
    } else if kind.eq_ignore_ascii_case("Darkbloom Local") {
        concat!(
            "External Darkbloom loopback API — loopback alone does not verify ",
            "local-only media routing (full or corrupt GPU cache or daemon route ",
            "settings may reject or forward media).",
        )
        .into()
    } else {
        concat!(
            "External loopback API — execution location is not verified by Cloak ",
            "(remote plugins or proxies configured in this server may leave this device).",
        )
        .into()
    }
}
/// Network-scoped exposure consent guard modeled on Llama-macOS's
/// `NetworkExposureGuard`: non-loopback serving requires explicit consent bound
/// to the current network fingerprint and auto-revokes on any network change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum ExposureScope { LoopbackOnly,
    LanWithConsent { network_fingerprint: String, granted_at_unix: u64 }, }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct NetworkExposureGuard { scope: ExposureScope, }
impl Default for NetworkExposureGuard {
    fn default() -> Self { Self::new() } }
impl NetworkExposureGuard {
    pub fn new() -> Self { Self { scope: ExposureScope::LoopbackOnly } }
    pub fn scope(&self) -> &ExposureScope { &self.scope }
    pub fn revoke(&mut self) { self.scope = ExposureScope::LoopbackOnly; }
    pub fn grant_for_network(&mut self, network_fingerprint: impl Into<String>) -> Result<(), LocalServerError> { let fp = network_fingerprint.into().trim().to_string();
        if fp.is_empty() { return Err(LocalServerError::MeshConfigInvalid("Network exposure consent requires a non-empty network fingerprint.".into())); }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.scope = ExposureScope::LanWithConsent { network_fingerprint: fp, granted_at_unix: now }; Ok(()) }
    /// Returns `true` if non-loopback exposure is currently authorized for
    /// `current_network_fingerprint`; automatically revokes to `LoopbackOnly`
    /// and returns `false` if the network changed or became unknown.
    pub fn check_or_revoke(&mut self, current_network_fingerprint: Option<&str>) -> bool { match &self.scope { ExposureScope::LoopbackOnly => false,
            ExposureScope::LanWithConsent { network_fingerprint, .. } => { if current_network_fingerprint.map(str::trim) == Some(network_fingerprint.as_str()) { true } else {
                    self.scope = ExposureScope::LoopbackOnly; false } } } } }
/// Request input modalities checked against exact target evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputModality {
    Text,
    Image,
    Audio,
    Video,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum RequirementMode { #[default] None, Optional, Required }
/// Provenance of a target's capability/context evidence; ordered from weakest to strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum EvidenceSource { Unknown, NameInferred, ProviderDeclared, Qualified }
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ExecutionRequirements {
    #[serde(default)] pub operation: String, #[serde(default)] pub required_input_modalities: Vec<InputModality>, #[serde(default)] pub tool_mode: RequirementMode,
    #[serde(default)] pub structured_output_mode: RequirementMode, #[serde(default)] pub requested_context_budget: Option<u32>,
    #[serde(default)] pub minimum_evidence: Option<EvidenceSource>, #[serde(default)] pub strict_capability_matching: bool, }
impl ExecutionRequirements {
    pub fn has_strict_feature_requirements(&self) -> bool { self.required_input_modalities.iter().any(|m| *m != InputModality::Text) || self.tool_mode == RequirementMode::Required
            || self.structured_output_mode == RequirementMode::Required || self.requested_context_budget.is_some() } }
/// Endpoint-specific capability & serving-context observation (distinct from model-family heuristics).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct TargetEvidence { pub provider_id: String, pub endpoint_id: String,
    #[serde(default)] pub runtime_instance_id: Option<String>, pub exact_model_id: String, #[serde(default)] pub revision_or_artifact_id: Option<String>,
    #[serde(default)] pub advertised_capabilities: Vec<String>, #[serde(default)] pub qualified_capabilities: Vec<String>, #[serde(default)] pub serving_context_limit: Option<u32>,
    pub observed_at_unix: u64, #[serde(default)] pub expires_at_unix: Option<u64>, pub source: EvidenceSource, #[serde(default)] pub explicit_manual_legacy: bool, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct TargetRejection { pub endpoint_id: String, pub exact_model_id: String,
    pub reason: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct TargetSelectionDecision { pub selected: Option<TargetEvidence>,
    pub eligible: Vec<TargetEvidence>, pub rejected: Vec<TargetRejection>, pub shadow_differs_from_legacy: bool, pub legacy_choice_endpoint_id: Option<String>,
    pub legacy_choice_model_id: Option<String>, }
/// Estimates prompt tokens from an OpenAI-compatible JSON payload while preventing base64
/// image/audio data URIs from inflating the text token estimate.
fn estimate_prompt_tokens_excluding_media_blobs(v: &Value) -> u64 { match v { Value::String(s) => { if s.starts_with("data:image/") { 1_024 }
            else if s.starts_with("data:video/") { 2_048 }
            else if s.starts_with("data:audio/") { 512 } else { (s.len() as u64).div_ceil(3) } }
        Value::Array(arr) => arr.iter().map(estimate_prompt_tokens_excluding_media_blobs).sum(), Value::Object(map) => {
            // Anthropic/OpenAI base64 audio/image/video payloads: count fixed patch budget, not raw base64 chars.
            if map.get("type").and_then(Value::as_str) == Some("base64") && map.contains_key("data") {
                return match map.get("media_type").and_then(Value::as_str) {
                    Some(m) if m.starts_with("audio/") => 512,
                    Some(m) if m.starts_with("video/") => 2_048,
                    _ => 1_024,
                }; }
            if map.contains_key("input_audio") && map.get("type").and_then(Value::as_str) == Some("input_audio") { return 512; }
            let overhead = if map.contains_key("role") && map.contains_key("content") { 4 } else { 0 };
            overhead + map.iter().filter(|(k, _)| !matches!(k.as_str(), "max_tokens" | "max_completion_tokens" | "stream"))
                .map(|(_, val)| estimate_prompt_tokens_excluding_media_blobs(val)).sum::<u64>() } _ => 0, } }
/// Extracts request requirements from an OpenAI-compatible JSON payload without storing prompt content.
pub fn extract_execution_requirements(body: &Value, operation: &str, strict: bool) -> ExecutionRequirements { let mut modalities = BTreeSet::from([InputModality::Text]);
    let scan_parts = |parts: &[Value], mods: &mut BTreeSet<InputModality>| { for p in parts { let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(ty, "image_url" | "image" | "input_image") || p.get("image_url").is_some() { mods.insert(InputModality::Image); }
            if matches!(ty, "video_url" | "video" | "input_video") || p.get("video_url").is_some() { mods.insert(InputModality::Video); }
            if matches!(ty, "input_audio" | "audio") || p.get("input_audio").is_some() { mods.insert(InputModality::Audio); } } };
    if let Some(msgs) = body.get("messages").and_then(Value::as_array) { for m in msgs {
            if let Some(arr) = m.get("content").and_then(Value::as_array) { scan_parts(arr, &mut modalities); } } }
    if let Some(inputs) = body.get("input").and_then(Value::as_array) { for item in inputs {
            if let Some(arr) = item.get("content").and_then(Value::as_array) { scan_parts(arr, &mut modalities); } } }
    let has_tools = body.get("tools").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) || body.get("functions").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    let tool_choice_none = body.get("tool_choice").and_then(Value::as_str) == Some("none");
    let tool_mode = if !has_tools { RequirementMode::None } else if tool_choice_none { RequirementMode::Optional } else { RequirementMode::Required };
    let structured_output_mode = match body.get("response_format").and_then(|rf| rf.get("type")).and_then(Value::as_str) {
        Some("json_schema" | "json_object") => RequirementMode::Required, _ => RequirementMode::None, };
    let explicit_max_out = body.get("max_completion_tokens").or_else(|| body.get("max_tokens")).and_then(Value::as_u64); let requested_context_budget = explicit_max_out.map(|out| {
        let approx_prompt = estimate_prompt_tokens_excluding_media_blobs(body).max(1); approx_prompt.saturating_add(out).min(u32::MAX as u64) as u32 }); ExecutionRequirements {
        operation: operation.to_string(), required_input_modalities: modalities.into_iter().collect(), tool_mode, structured_output_mode, requested_context_budget,
        minimum_evidence: strict.then_some(EvidenceSource::ProviderDeclared), strict_capability_matching: strict, } }
/// Applies LM Studio native `GET /api/v0/models` metadata (`loaded_context_length`, `type: "vlm"`,
/// `capabilities: ["tool_use"]`) to upgrade `TargetEvidence` to `ProviderDeclared`.
pub fn apply_lm_studio_v0_metadata(evidence: &mut [TargetEvidence], root: &Value) { let Some(items) = root.get("data").and_then(Value::as_array) else { return; };
    for item in items { let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim) else { continue; };
        let Some(ev) = evidence.iter_mut().find(|t| t.exact_model_id == id) else { continue; }; let mut caps: BTreeSet<String> = BTreeSet::new(); let mut declared = false;
        if let Some(ty) = item.get("type").and_then(Value::as_str) { declared = true; match ty.to_ascii_lowercase().as_str() {
                "vlm" => { caps.insert("chat".into()); caps.insert("vision".into()); } "embeddings" => { caps.insert("embeddings".into()); } _ => { caps.insert("chat".into()); } }
        }
        if let Some(arr) = item.get("capabilities").and_then(Value::as_array) { declared = true;
            for c in arr.iter().filter_map(Value::as_str) { caps.insert(normalize_cap_token(c)); } }
        if let Some(ctx) = item.get("loaded_context_length").or_else(|| item.get("max_context_length")).and_then(Value::as_u64).filter(|&n| n > 0) { declared = true;
            ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32); }
        if ev.revision_or_artifact_id.is_none() { ev.revision_or_artifact_id = item.get("quantization").and_then(Value::as_str).map(str::to_string); }
        if declared { if caps.is_empty() { caps.insert("chat".into()); } ev.advertised_capabilities = caps.into_iter().collect();
            ev.source = ev.source.max(EvidenceSource::ProviderDeclared); } } }
/// Applies Ollama native `POST /api/show` metadata (pure manifest read, never loads the model)
/// to upgrade `TargetEvidence` to `ProviderDeclared`.
pub fn apply_ollama_show_metadata(ev: &mut TargetEvidence, root: &Value) { let mut caps: BTreeSet<String> = BTreeSet::new(); let mut declared = false;
    if let Some(arr) = root.get("capabilities").and_then(Value::as_array) { declared = true; for c in arr.iter().filter_map(Value::as_str) { let norm = normalize_cap_token(c);
            caps.insert(if norm == "completion" { "chat".into() } else { norm }); } }
    if root.get("projector_info").is_some_and(Value::is_object) { declared = true; caps.insert("vision".into()); caps.insert("chat".into()); }
    let param_ctx = root.get("parameters").and_then(Value::as_str).and_then(|p| { p.lines().find_map(|line| { let mut parts = line.split_whitespace();
            (parts.next() == Some("num_ctx")).then(|| parts.next()?.parse::<u64>().ok())? }) }); let info_ctx = root.get("model_info").and_then(Value::as_object).and_then(|map| {
        map.iter().find_map(|(k, v)| k.ends_with(".context_length").then(|| v.as_u64()).flatten()) }); if let Some(ctx) = param_ctx.or(info_ctx).filter(|&n| n > 0) {
        declared = true; ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32); }
    if ev.revision_or_artifact_id.is_none() {
        ev.revision_or_artifact_id = root.get("details").and_then(|d| d.get("quantization_level")).and_then(Value::as_str).map(str::to_string); }
    if declared { if caps.is_empty() { caps.insert("chat".into()); } ev.advertised_capabilities = caps.into_iter().collect();
        ev.source = ev.source.max(EvidenceSource::ProviderDeclared); } }
/// Applies `llama-server` native `GET /props` metadata (`default_generation_settings.n_ctx`,
/// `modalities.vision`, `modalities.audio`, `chat_template_caps`) to upgrade `TargetEvidence` to `ProviderDeclared`.
pub fn apply_llama_server_props_metadata(evidence: &mut [TargetEvidence], root: &Value) { let n_ctx = root.get("default_generation_settings").and_then(|s| s.get("n_ctx"))
        .or_else(|| root.get("n_ctx")).and_then(Value::as_u64).filter(|&n| n > 0); let mods = root.get("modalities").and_then(Value::as_object);
    let tmpl = root.get("chat_template_caps").and_then(Value::as_object); if n_ctx.is_none() && mods.is_none() && tmpl.is_none() { return; } for ev in evidence.iter_mut() {
        let mut caps: BTreeSet<String> = BTreeSet::from(["chat".into()]); if let Some(m) = mods {
            if m.get("vision").and_then(Value::as_bool) == Some(true) { caps.insert("vision".into()); }
            if m.get("audio").and_then(Value::as_bool) == Some(true) { caps.insert("audio".into()); } }
        if let Some(t) = tmpl { if t.get("supports_tools").and_then(Value::as_bool) == Some(true) { caps.insert("tools".into()); }
            if t.get("supports_structured_output").and_then(Value::as_bool) == Some(true) { caps.insert("structured_output".into()); } }
        if let Some(ctx) = n_ctx { ev.serving_context_limit = Some(ctx.min(u32::MAX as u64) as u32); }
        if ev.revision_or_artifact_id.is_none() { ev.revision_or_artifact_id = root.get("model_path").and_then(Value::as_str).map(str::to_string); }
        ev.advertised_capabilities = caps.into_iter().collect(); ev.source = ev.source.max(EvidenceSource::ProviderDeclared); } }
/// Parses exact per-target capability & context evidence from a `/v1/models` JSON response.
/// Never upgrades `NameInferred` heuristics into `ProviderDeclared` or `Qualified`.
pub fn parse_target_evidence_from_models_list(provider_id: &str, endpoint_id: &str, root: &Value, now_unix: u64, ttl_secs: u64,) -> Vec<TargetEvidence> {
    let Some(items) = root.get("data").and_then(Value::as_array) else { return Vec::new(); }; let mut out = Vec::with_capacity(items.len()); for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue; }; let mut declared: BTreeSet<String> = BTreeSet::new();
        let mut has_declared = false; let spec = item.get("model_spec").unwrap_or(item); let cap_obj = spec.get("capabilities").or_else(|| item.get("capabilities"));
        if let Some(arr) = cap_obj.and_then(Value::as_array) { has_declared = true; for v in arr.iter().filter_map(Value::as_str) { declared.insert(normalize_cap_token(v)); }
        } else if let Some(map) = cap_obj.and_then(Value::as_object) { has_declared = true; for (k, v) in map {
                if v.as_bool() == Some(true) { declared.insert(normalize_cap_token(k)); } } }
        for key in ["modalities", "input_modalities", "input_types"] {
            if let Some(arr) = item.get(key).or_else(|| spec.get(key)).and_then(Value::as_array) { has_declared = true;
                for v in arr.iter().filter_map(Value::as_str) { declared.insert(normalize_cap_token(v)); } } } for (flag, cap) in [
            ("supports_vision", "vision"), ("supportsVision", "vision"), ("vision", "vision"), ("supports_audio", "audio"), ("supportsAudio", "audio"),
            ("supports_tools", "tools"), ("supports_function_calling", "tools"), ("supportsFunctionCalling", "tools"),
            ("supports_structured_output", "structured_output"), ("supportsResponseSchema", "structured_output"), ("supports_response_schema", "structured_output"),] {
            if let Some(b) = item.get(flag).or_else(|| spec.get(flag)).and_then(Value::as_bool) { has_declared = true; if b { declared.insert(cap.into()); } } }
        if let Some(arches) = item.get("architectures").or_else(|| spec.get("architectures")).and_then(Value::as_array) {
            for arch in arches.iter().filter_map(Value::as_str) {
                let low = arch.to_ascii_lowercase();
                if low.contains("nemotronfordecision") || low.contains("decision") {
                    has_declared = true;
                    declared.insert("decision".into());
                }
            }
        }
        let serving_context_limit = ["serving_context_limit", "context_length", "max_model_len", "max_context_length", "availableContextTokens", "n_ctx"].into_iter()
            .find_map(|k| item.get(k).or_else(|| spec.get(k)).and_then(Value::as_u64)).filter(|&n| n > 0).map(|n| n.min(u32::MAX as u64) as u32);
        let revision_or_artifact_id = ["digest", "sha256", "revision", "artifact_id"]
            .into_iter().find_map(|k| item.get(k).and_then(Value::as_str)).map(str::to_string);
        let runtime_instance_id = item.get("runtime_instance_id").and_then(Value::as_str).map(str::to_string); let (advertised_capabilities, source) = if has_declared {
            if declared.is_empty() {
                for cap in classify_discovered_model_capabilities(id) { declared.insert(cap); }
            }
            (declared.into_iter().collect(), EvidenceSource::ProviderDeclared) } else {
            let inferred = classify_discovered_model_capabilities(id); let src = if inferred.is_empty() { EvidenceSource::Unknown } else { EvidenceSource::NameInferred };
            (inferred, src) }; out.push(TargetEvidence { provider_id: provider_id.to_string(), endpoint_id: endpoint_id.to_string(), runtime_instance_id,
            exact_model_id: id.to_string(), revision_or_artifact_id, advertised_capabilities, qualified_capabilities: Vec::new(), serving_context_limit, observed_at_unix: now_unix,
            expires_at_unix: (ttl_secs > 0).then(|| now_unix.saturating_add(ttl_secs)), source, explicit_manual_legacy: false, }); } out }
fn normalize_cap_token(raw: &str) -> String { let low = raw.trim().to_ascii_lowercase(); match low.as_str() {
        "image" | "images" | "vision" | "supportsvision" | "supports_vision" | "multimodal" => "vision".into(),
        "video" | "videos" | "supportsvideo" | "supports_video" => "video".into(),
        "audio" | "supportsaudio" | "supports_audio" => "audio".into(),
        "tool" | "tools" | "tool_use" | "function_calling" | "supportsfunctioncalling" | "supports_function_calling" | "supports_tools" => "tools".into(),
        "structured_output" | "json_schema" | "response_schema" | "supportsresponseschema" | "supports_response_schema" => "structured_output".into(),
        "embedding" | "embeddings" => "embeddings".into(),
        "decision" | "decisions" | "systemone" => "decision".into(), other => other.to_string(), } }
/// Evaluates candidate targets against `ExecutionRequirements` without ever copying Mesh's
/// unsafe `media_capable_targets` fallback (strict mode returns `selected: None` when no target
/// proves eligibility). Also reports shadow-mode differences from legacy first-candidate selection.
pub fn evaluate_target_candidates(candidates: &[TargetEvidence], req: &ExecutionRequirements, now_unix: u64,) -> TargetSelectionDecision { let legacy = candidates.first();
    let legacy_ep = legacy.map(|t| t.endpoint_id.clone()); let legacy_model = legacy.map(|t| t.exact_model_id.clone());
    let min_src = req.minimum_evidence.unwrap_or(if req.strict_capability_matching { EvidenceSource::ProviderDeclared } else { EvidenceSource::Unknown });
    let mut eligible: Vec<(usize, TargetEvidence)> = Vec::new(); let mut rejected: Vec<TargetRejection> = Vec::new(); for (idx, t) in candidates.iter().enumerate() {
        if !req.strict_capability_matching && t.explicit_manual_legacy { eligible.push((idx, t.clone())); continue; }
        if let Some(exp) = t.expires_at_unix && exp <= now_unix && req.strict_capability_matching {
            rejected.push(TargetRejection { endpoint_id: t.endpoint_id.clone(), exact_model_id: t.exact_model_id.clone(), reason: "target capability evidence expired".into() });
            continue; } let needs_feature_proof = req.has_strict_feature_requirements();
        if (req.strict_capability_matching && needs_feature_proof || req.minimum_evidence.is_some()) && t.source < min_src { rejected.push(TargetRejection {
                endpoint_id: t.endpoint_id.clone(), exact_model_id: t.exact_model_id.clone(), reason: format!("evidence source {:?} is below required {:?}", t.source, min_src), });
            continue; } let has_cap = |cap: &str| -> bool { let norm = normalize_cap_token(cap); if min_src == EvidenceSource::Qualified {
                t.qualified_capabilities.iter().any(|c| normalize_cap_token(c) == norm) } else {
                t.qualified_capabilities.iter().chain(t.advertised_capabilities.iter()).any(|c| normalize_cap_token(c) == norm) } }; let mut fail_reason: Option<String> = None;
        if req.required_input_modalities.contains(&InputModality::Image) && !has_cap("vision") {
            fail_reason = Some("target does not support required image input".into());
        } else if req.required_input_modalities.contains(&InputModality::Video) && !has_cap("video") {
            fail_reason = Some("target does not support required video input".into());
        } else if req.required_input_modalities.contains(&InputModality::Audio) && !has_cap("audio") {
            fail_reason = Some("target does not support required audio input".into());
        } else if req.tool_mode == RequirementMode::Required && !has_cap("tools") { fail_reason = Some("target does not support required tool calling".into());
        } else if req.structured_output_mode == RequirementMode::Required && !has_cap("structured_output") {
            fail_reason = Some("target does not support required structured output".into()); } else if let Some(need) = req.requested_context_budget {
            match t.serving_context_limit { Some(limit) if limit < need => fail_reason = Some(format!("serving context limit {limit} is below requested {need}")),
                None if req.strict_capability_matching => fail_reason = Some("serving context limit is unknown".into()), _ => {} } }
        if let Some(reason) = fail_reason { rejected.push(TargetRejection { endpoint_id: t.endpoint_id.clone(), exact_model_id: t.exact_model_id.clone(), reason }); } else {
            eligible.push((idx, t.clone())); } } eligible.sort_by(|(ia, a), (ib, b)| { b.source.cmp(&a.source)
            .then_with(|| b.serving_context_limit.unwrap_or(0).cmp(&a.serving_context_limit.unwrap_or(0))).then_with(|| ia.cmp(ib)) });
    let ranked: Vec<TargetEvidence> = eligible.into_iter().map(|(_, t)| t).collect(); let selected = ranked.first().cloned();
    let shadow_differs = selected.as_ref().map(|s| (&s.endpoint_id, &s.exact_model_id)) != legacy.map(|l| (&l.endpoint_id, &l.exact_model_id)); TargetSelectionDecision {
        selected, eligible: ranked, rejected, shadow_differs_from_legacy: shadow_differs, legacy_choice_endpoint_id: legacy_ep, legacy_choice_model_id: legacy_model, } }
/// Separate execution class for owned remote devices (`LocalOnly` always stays on this device).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum RemoteExecutionClass { ThisDeviceOnly, OwnedRemoteDevice }
/// Separates inference scope from model management, plugin installation, and wallet actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum PeerAuthority { InferenceOnly, ModelManagement, PluginManagement, WalletActions }
/// Non-transitive approved device scope: can ONLY narrow via set intersection & revocation,
/// never expand from a remote peer's wider allowlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ApprovedDeviceScope { pub allowed_endpoint_ids: BTreeSet<String>,
    pub execution_class: RemoteExecutionClass, pub authority: PeerAuthority, }
impl ApprovedDeviceScope {
    pub fn local_only() -> Self { Self { allowed_endpoint_ids: BTreeSet::new(), execution_class: RemoteExecutionClass::ThisDeviceOnly, authority: PeerAuthority::InferenceOnly } }
    pub fn for_owned_inference_devices(ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let allowed_endpoint_ids = ids.into_iter().map(|s| s.into().trim().to_string()).filter(|s| !s.is_empty()).collect();
        Self { allowed_endpoint_ids, execution_class: RemoteExecutionClass::OwnedRemoteDevice, authority: PeerAuthority::InferenceOnly } }
    /// Narrows this scope against live policy and revocations. Pure intersection: never expands.
    pub fn narrow_with(&self, current_policy_allowed: &BTreeSet<String>, revoked: &BTreeSet<String>) -> Self { let narrowed = self.allowed_endpoint_ids.iter()
            .filter(|id| current_policy_allowed.contains(*id) && !revoked.contains(*id)).cloned().collect();
        Self { allowed_endpoint_ids: narrowed, execution_class: self.execution_class, authority: self.authority } }
    /// Transport-boundary check executed before sending any request to an owned remote peer.
    pub fn authorize_destination(&self, endpoint_id: &str, required_authority: PeerAuthority, profile: SecurityProfile) -> Result<(), LocalServerError> {
        if profile != SecurityProfile::PrivateCloud || self.execution_class == RemoteExecutionClass::ThisDeviceOnly {
            return Err(LocalServerError::ScopeDenied(format!("Remote peer dispatch requires PrivateCloud (blocked under {profile:?}).")));
        }
        if required_authority != self.authority {
            return Err(LocalServerError::ScopeDenied(format!("Peer scope authority {:?} does not permit {:?}.", self.authority, required_authority))); }
        if !self.allowed_endpoint_ids.contains(endpoint_id) {
            return Err(LocalServerError::ScopeDenied(format!("Peer '{endpoint_id}' is outside the request's approved device scope."))); } Ok(()) } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct DiscoveredLocalServer {
    pub kind: String, pub base_url: String, pub models: Vec<String>, #[serde(default)] pub model_capabilities: BTreeMap<String, Vec<String>>,
    #[serde(default)] pub execution_locality: ExecutionLocality, #[serde(default)] pub locality_note: String, #[serde(default)] pub target_evidence: Vec<TargetEvidence>,
    #[serde(default)] pub health_status: Option<String>, #[serde(default)] pub server_version: Option<String>, #[serde(default)] pub caveat_badges: Vec<String>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MeshPeerConfig {
    pub id: String, pub name: String, pub base_url: String, pub spki_sha256_pin: String, pub ed25519_pubkey_hex: String, #[serde(default)] pub hmac_secret_hex: Option<String>,
    #[serde(default)] pub tailscale_host: Option<String>, #[serde(default = "default_peer_enabled")] pub enabled: bool, }
fn default_peer_enabled() -> bool { true }
impl MeshPeerConfig {
    /// A display copy for the CLI and desktop. Only the connection code needs the
    /// shared key or any private path and query components in the endpoint.
    pub fn for_display(mut self) -> Self {
        self.hmac_secret_hex = None;
        self.base_url = Url::parse(&self.base_url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        self
    }
    pub fn validate(&self) -> Result<(), LocalServerError> { let url = Url::parse(&self.base_url).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))?;
        let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()); if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return Err(LocalServerError::MeshConfigInvalid("Mesh peers require credential-free https:// with pinned TLS 1.3 SPKI.".into())); }
        if !hex64(&self.spki_sha256_pin) || !hex64(&self.ed25519_pubkey_hex) || self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(LocalServerError::MeshConfigInvalid("Mesh peer requires non-empty id/name and 64-hex SPKI pin + Ed25519 key.".into())); } Ok(()) } }
#[derive(Debug, Clone)] pub struct MeshPeerRegistry { path: PathBuf }
impl MeshPeerRegistry {
    pub fn default_path() -> PathBuf { default_data_dir().join("mesh-peers.json") }
    pub fn open(path: impl Into<PathBuf>) -> Self { Self { path: path.into() } }
    pub fn path(&self) -> &Path { &self.path }
    pub fn list(&self) -> Vec<MeshPeerConfig> {
        self.read().unwrap_or_default()
    }

    fn read(&self) -> Result<Vec<MeshPeerConfig>, LocalServerError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(LocalServerError::MeshConfigInvalid("Cannot read the paired hosts file.".into())),
        };
        serde_json::from_slice(&bytes)
            .map_err(|_| LocalServerError::MeshConfigInvalid("Cannot decode the paired hosts file.".into()))
    }

    pub fn display_peers(&self) -> Result<Vec<MeshPeerConfig>, LocalServerError> {
        Ok(self.read()?.into_iter().map(MeshPeerConfig::for_display).collect())
    }

    pub fn pair(&self, peer: MeshPeerConfig) -> Result<MeshPeerConfig, LocalServerError> {
        peer.validate()?;
        let mut peers = self.read()?;
        peers.retain(|p| p.id != peer.id);
        peers.push(peer.clone());
        self.save(&peers)?;
        Ok(peer)
    }

    pub fn unpair(&self, peer_id: &str) -> Result<bool, LocalServerError> {
        let mut peers = self.read()?;
        let before = peers.len();
        peers.retain(|p| p.id != peer_id);
        if peers.len() == before {
            return Ok(false);
        }
        self.save(&peers)?;
        Ok(true)
    }

    fn save(&self, peers: &[MeshPeerConfig]) -> Result<(), LocalServerError> {
        let bytes = serde_json::to_vec_pretty(peers).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))?;
        write_owner_only_atomically(&self.path, &bytes).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string())) } }
fn shared_mesh_http_client() -> Result<&'static Client, LocalServerError> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(600))
                .pool_max_idle_per_host(8)
                .pool_idle_timeout(Duration::from_secs(90))
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| LocalServerError::Unreachable(e.clone()))
}

fn shared_loopback_client() -> Result<&'static Client, LocalServerError> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .connect_timeout(Duration::from_secs(5))
                .read_timeout(Duration::from_secs(600))
                .pool_max_idle_per_host(8)
                .pool_idle_timeout(Duration::from_secs(90))
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| LocalServerError::Unreachable(e.clone()))
}

/// Shared pooled loopback HTTP client for short-lived health/discovery probes
/// (callers attach per-request `.timeout(...)`; never follows redirects or uses proxies).
pub(crate) fn pooled_loopback_probe_client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .pool_max_idle_per_host(8)
                .pool_idle_timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(String::clone)
}

#[derive(Debug, Clone)] pub struct CloakMeshClient { peer: MeshPeerConfig, http: Client } type HmacSha256 = Hmac<Sha256>;
impl CloakMeshClient {
    pub fn new(peer: MeshPeerConfig) -> Result<Self, LocalServerError> {
        peer.validate()?;
        let http = shared_mesh_http_client()?.clone();
        Ok(Self { peer, http })
    }
    pub fn peer(&self) -> &MeshPeerConfig { &self.peer }
    /// Honest transport capability marker: `reqwest` default client does not yet install
    /// a custom TLS SPKI verifier, so callers MUST NOT advertise transport-pinned verification.
    pub const fn transport_spki_pin_verified(&self) -> bool { false }
    pub fn auth_headers(&self, method: &str, path: &str, body: &[u8]) -> Vec<(&'static str, String)> {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()); self.auth_headers_at(method, path, body, ts) }
    pub fn auth_headers_at(&self, method: &str, path: &str, body: &[u8], ts: u64) -> Vec<(&'static str, String)> {
        let (scheme, sig) = if let Some(secret) = self.peer.hmac_secret_hex.as_deref() { let key_bytes = hex::decode(secret).unwrap_or_else(|_| secret.as_bytes().to_vec());
            let mut mac = HmacSha256::new_from_slice(&key_bytes).expect("HMAC accepts any key size"); mac.update(format!("{ts}|{method}|{path}|").as_bytes()); mac.update(body);
            ("hmac-sha256", hex::encode(mac.finalize().into_bytes())) } else {
            let marker = hex::encode(cloak_core::sha256(&[self.peer.ed25519_pubkey_hex.as_bytes(), format!("|{ts}|{method}|{path}|").as_bytes(), body].concat()));
            ("unauthenticated-marker-no-hmac", marker) }; vec![("X-Cloak-Mesh-Peer", self.peer.id.clone()), ("X-Cloak-Mesh-Pin", self.peer.spki_sha256_pin.clone()),
            ("X-Cloak-Mesh-Ts", ts.to_string()), ("X-Cloak-Mesh-Sig", sig), ("X-Cloak-Mesh-Auth-Scheme", scheme.to_string()),] }
    /// Constant-time HMAC-SHA256 verification with bounded replay window (`max_skew_secs`).
    #[allow(clippy::too_many_arguments)]
    pub fn verify_hmac_signature(&self, ts: u64, method: &str, path: &str, body: &[u8], sig_hex: &str, now_unix: u64, max_skew_secs: u64) -> bool {
        if now_unix.abs_diff(ts) > max_skew_secs { return false; } let Some(secret) = self.peer.hmac_secret_hex.as_deref() else { return false; };
        let Ok(sig_bytes) = hex::decode(sig_hex) else { return false; }; let key_bytes = hex::decode(secret).unwrap_or_else(|_| secret.as_bytes().to_vec());
        let Ok(mut mac) = HmacSha256::new_from_slice(&key_bytes) else { return false; }; mac.update(format!("{ts}|{method}|{path}|").as_bytes()); mac.update(body);
        mac.verify_slice(&sig_bytes).is_ok() }
    pub async fn post_json(&self, path: &str, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        let mut req = self.http.post(format!("{}{path}", self.peer.base_url.trim_end_matches('/'))).header("Content-Type", "application/json");
        for (k, v) in self.auth_headers("POST", path, body) { req = req.header(k, v); }
        let resp = req.body(body.to_vec()).send().await.map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string())) } }
#[derive(Debug, Error)] pub enum LocalServerError { #[error("Refused non-loopback local server address '{0}'. External local servers must listen on 127.0.0.1 only.")]
    NonLoopbackRejected(String), #[error("Invalid Cloak Mesh peer configuration: {0}")] MeshConfigInvalid(String), #[error("Peer request denied by approved device scope: {0}")]
    ScopeDenied(String),
    #[error("Couldn’t connect to the local server.")]
    NotConnected,
    #[error("Local server unreachable: {0}")]
    Unreachable(String),
    #[error("Local server returned HTTP {0}.")]
    InvalidStatus(u16),
    #[error("{message}")]
    ClientError { status: u16, message: String }, #[error("Local server reply failed: {0}")] Stream(#[from] ChatStreamError), }
// Translate only on engines that Cloak has identified. Third-party servers can
// reuse model names and may reject unfamiliar fields.
#[derive(Debug, Clone, Copy)]
enum ChatFormat {
    OpenAi,
    BundledLlama,
    Nanocode,
}

impl ChatFormat {
    fn body(self, body: &[u8]) -> Result<Vec<u8>, ChatStreamError> {
        let key = match self {
            Self::OpenAi => return Ok(body.to_vec()),
            // llama.cpp b13595 applies this field in the sampler, outside the chat template.
            Self::BundledLlama => "reasoning_budget_tokens",
            Self::Nanocode => "thinking_budget",
        };
        let mut request: serde_json::Map<String, Value> =
            serde_json::from_slice(body).map_err(|_| ChatStreamError::Unreadable)?;
        if matches!(self, Self::Nanocode)
            && request.get("reasoning_effort").and_then(Value::as_str) == Some("max")
        {
            request.insert("reasoning_effort".into(), Value::from("xhigh"));
        }
        if let Some(budget) = request.remove("reasoning_max_tokens") {
            request.insert(key.into(), budget);
        }
        serde_json::to_vec(&request).map_err(|_| ChatStreamError::Unreadable)
    }
}

/// Loopback-only HTTP client for local OpenAI-compatible inference servers
/// (`Ollama`, `LM Studio`, `llama-server`, `Jan`). Never follows redirects and
/// never uses system HTTP proxies so local prompts cannot be diverted off-device.
#[derive(Debug, Clone)]
pub struct LocalLoopbackClient {
    base_url: String,
    http: Client,
    affinity: Option<String>,
    chat_format: ChatFormat,
}
impl LocalLoopbackClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, LocalServerError> {
        Self::connect(base_url.into(), None)
    }

    pub fn for_bundled_llama(base_url: &str) -> Result<Self, LocalServerError> {
        let mut client = Self::new(base_url)?;
        client.chat_format = ChatFormat::BundledLlama;
        Ok(client)
    }

    /// The key exists only for this child. Keep it out of arguments, URLs and saved endpoint metadata.
    pub fn for_managed_engine(port: u16, install: impl FnOnce(&str) -> Result<(), String>) -> Result<Self, String> {
        use zeroize::Zeroizing;
        let key = Zeroizing::new(format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()));
        install(key.as_str())?;
        let bearer = Zeroizing::new(format!("Bearer {}", key.as_str()));
        let mut value = reqwest::header::HeaderValue::from_bytes(bearer.as_bytes())
            .map_err(|_| "Could not prepare local inference authentication.")?;
        value.set_sensitive(true);
        Self::connect(format!("http://127.0.0.1:{port}"), Some(value)).map_err(|e| e.to_string())
    }

    fn connect(base_url: String, auth: Option<reqwest::header::HeaderValue>) -> Result<Self, LocalServerError> {
        let trimmed = base_url.trim().trim_end_matches('/').to_string();
        let canonical = canonicalize_loopback_to_numeric(&trimmed)
            .ok_or(LocalServerError::NonLoopbackRejected(trimmed))?;
        let http = match auth {
            None => shared_loopback_client()?.clone(),
            Some(auth) => {
                let mut headers = reqwest::header::HeaderMap::new();
                headers.insert(reqwest::header::AUTHORIZATION, auth);
                Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .default_headers(headers)
                    .connect_timeout(Duration::from_secs(5))
                    .read_timeout(Duration::from_secs(600))
                    .build()
                    .map_err(|e| LocalServerError::Unreachable(e.to_string()))?
            }
        };
        Ok(Self { base_url: canonical, http, affinity: None, chat_format: ChatFormat::OpenAi })
    }
    pub(crate) fn with_local_identity(mut self, identity: &str) -> Self {
        if let Some(token) = identity.strip_prefix("basalt:") {
            use sha2::Digest;
            let hash = Sha256::new().chain_update(token).chain_update(&self.base_url).finalize();
            self.affinity = Some(hex::encode(hash));
        }
        self
    }
    pub fn base_url(&self) -> &str { &self.base_url }
    fn checked_url(&self, path: &str) -> Result<String, LocalServerError> {
        is_loopback_url(&self.base_url)
            .then(|| format!("{}{path}", self.base_url))
            .ok_or_else(|| LocalServerError::NonLoopbackRejected(self.base_url.clone()))
    }
    pub async fn fetch_models(&self) -> Result<Vec<u8>, LocalServerError> {
        let resp = self.http.get(self.checked_url("/v1/models")?).send().await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
    /// Bounded loopback probe of `oMLX`'s `GET /api/status` (returns `None` on non-200 / auth).
    pub async fn fetch_omlx_status(&self) -> Option<Value> {
        let url = self.checked_url("/api/status").ok()?;
        let resp = tokio::time::timeout(Duration::from_secs(2), self.http.get(url).send()).await.ok()?.ok()?;
        if !resp.status().is_success() { return None; }
        serde_json::from_slice(&read_response_bounded(resp, MAX_HEALTH_PROBE_BYTES).await).ok()
    }
    pub async fn chat_completions(&self, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        let model = request_model(body)?;
        let raw = self.post_chat(body).await?.bytes().await.map_err(|_| ChatStreamError::Unfinished)?;
        local_completion_text(&raw, &model, false)?;
        Ok(raw.to_vec())
    }
    pub async fn embeddings(&self, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        let resp = self.http.post(self.checked_url("/v1/embeddings")?)
            .header("Content-Type", "application/json").body(body.to_vec()).send().await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
    /// Asks for a streamed reply (`body` sets `"stream": true`), hands each
    /// piece of its text to `on_text` as it arrives, and returns the whole text.
    /// Dropping the future closes the connection, which ends the reply.
    pub async fn stream_chat_completions(&self, body: &[u8], mut on_text: impl FnMut(&str)) -> Result<String, LocalServerError> {
        let model = request_model(body)?;
        let resp = self.post_chat(body).await?;
        if !is_event_stream(&resp) {
            let raw = resp.bytes().await.map_err(|_| ChatStreamError::Unfinished)?;
            let text = local_completion_text(&raw, &model, true)?;
            on_text(&text);
            return Ok(text);
        }
        Ok(read_reply(resp, Some(&model), on_text, true).await?.text)
    }
    pub(crate) async fn post_chat(&self, body: &[u8]) -> Result<reqwest::Response, LocalServerError> {
        let mut request = self.http.post(self.checked_url("/v1/chat/completions")?)
            .header("Content-Type", "application/json");
        if let Some(token) = &self.affinity
            && let Ok(model) = request_model(body)
            && let Some(props) = cached_basalt_props(&self.http, &self.base_url).await
            && !props.is_sleeping && props.model_alias == model
        {
            request = request.header("X-Session-Id", token).header("X-Session-Conversations", "1");
        }
        let payload = self.chat_format.body(body)?;
        let resp = request.body(payload).send().await.map_err(|e| {
            if e.is_connect() { LocalServerError::NotConnected } else { LocalServerError::Unreachable(e.to_string()) }
        })?;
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
fn request_model(body: &[u8]) -> Result<String, ChatStreamError> {
    #[derive(Deserialize)]
    struct Request { model: String }
    let req = serde_json::from_slice::<Request>(body).map_err(|_| ChatStreamError::Unreadable)?;
    if req.model.trim().is_empty() { return Err(ChatStreamError::Unreadable); }
    Ok(req.model)
}

pub(crate) fn is_event_stream(resp: &reqwest::Response) -> bool {
    resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
}

#[derive(Debug, Clone)]
struct BasaltPropsCache { model_alias: String, is_sleeping: bool }

const BASALT_PROPS_TTL: Duration = Duration::from_secs(30);
type BasaltPropsMap = HashMap<String, (Instant, Option<BasaltPropsCache>)>;

fn basalt_props_cache() -> &'static Mutex<BasaltPropsMap> {
    static CACHE: OnceLock<Mutex<BasaltPropsMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn basalt_props_from_value(props: &Value) -> Option<BasaltPropsCache> {
    if !cuda_basalt(props) { return None; }
    Some(BasaltPropsCache {
        model_alias: props["model_alias"].as_str()?.to_owned(),
        is_sleeping: props["is_sleeping"].as_bool()?,
    })
}

fn cache_basalt_props(base_url: &str, entry: Option<BasaltPropsCache>) {
    if let Ok(mut map) = basalt_props_cache().lock() {
        let now = Instant::now();
        map.retain(|_, (ts, _)| now.duration_since(*ts) < BASALT_PROPS_TTL);
        if map.len() >= 32 { map.clear(); }
        map.insert(base_url.to_owned(), (now, entry));
    }
}

async fn cached_basalt_props(http: &Client, base_url: &str) -> Option<BasaltPropsCache> {
    if let Ok(map) = basalt_props_cache().lock()
        && let Some((ts, cached)) = map.get(base_url) && ts.elapsed() < BASALT_PROPS_TTL
    {
        return cached.clone();
    }
    let fetched = tokio::time::timeout(
        Duration::from_millis(500),
        server_metadata(http, base_url, "props", Duration::from_millis(500)),
    )
    .await
    .ok()
    .flatten();
    let parsed = fetched.as_ref().and_then(basalt_props_from_value);
    cache_basalt_props(base_url, parsed.clone());
    parsed
}

fn extract_local_error_message(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() { return None; }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        let found = v.get("error").and_then(|e| e.get("message").or(Some(e)))
            .or_else(|| v.get("message")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if let Some(msg) = found { return Some(msg.chars().take(400).collect()); }
    }
    Some(trimmed.chars().take(400).collect())
}

const GENERIC_SERVER: &str = "Local server";
pub const WELL_KNOWN_LOCAL_SERVERS: &[(&str, u16, &str)] = &[
    ("Ollama", 11434, "Ollama OpenAI + /api/show"),
    ("LM Studio", 1234, "LM Studio OpenAI + /api/v0/models"),
    ("mlx-serve", 11234, "mlx-serve OpenAI + /health"),
    ("Splash", 8000, "Splash / vLLM / oMLX / muse-inference"),
    (
        GENERIC_SERVER,
        8080,
        "llama-server / Gufo / OpenVINO / Loom / TensorFold / Basalt / Strata / Kinetic",
    ),
    (GENERIC_SERVER, 18753, "Ciru RCS"),
    ("Jan", 1337, "Jan local API"),
    ("SGLang", 30000, "SGLang local API"),
];

const MAX_HEALTH_PROBE_BYTES: usize = 64 * 1024;

async fn server_metadata(http: &Client, base: &str, path: &str, timeout: Duration) -> Option<Value> {
    http.get(format!("{base}/{path}")).timeout(timeout).send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

/// Returns `true` when `/props` JSON identifies a `Basalt CUDA` server.
pub fn is_cuda_basalt_props(props: &Value) -> bool {
    props["basalt"]["capabilities"].is_array()
        && props["model_alias"].is_string()
        && props["is_sleeping"].is_boolean()
}

/// Returns the shared lowercase `owned_by` value when `/v1/models` has one uniform owner.
pub fn uniform_models_owner(models: &Value) -> Option<String> {
    let rows = models["data"].as_array().filter(|r| !r.is_empty())?;
    let owner = rows[0]["owned_by"].as_str().unwrap_or_default().to_ascii_lowercase();
    (!rows.iter().any(|row| !row["owned_by"].as_str().unwrap_or_default().eq_ignore_ascii_case(&owner)))
        .then_some(owner)
}

fn cuda_basalt(props: &Value) -> bool {
    is_cuda_basalt_props(props)
}

async fn read_response_bounded(mut resp: reqwest::Response, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let take = max_bytes.saturating_sub(out.len()).min(chunk.len());
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= max_bytes { break; }
    }
    out
}

#[derive(Debug, Default)]
pub struct HealthProbeInfo {
    pub status: Option<String>,
    pub version: Option<String>,
    pub body_json: Option<Value>,
    pub server_header: Option<String>,
}

/// Parses a `/health` HTTP response without ever equating loading/warming/failed payloads
/// (including `allow_loading=1` HTTP 200 responses) with readiness.
pub fn parse_health_probe(
    code: u16,
    bytes: &[u8],
    server_header: Option<String>,
    mlx_version_header: Option<String>,
) -> HealthProbeInfo {
    let body_json = serde_json::from_slice::<Value>(bytes).ok();
    let low = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let json_state = body_json
        .as_ref()
        .and_then(|v| {
            v.get("status")
                .or_else(|| v.get("state"))
                .or_else(|| v.pointer("/error/code"))
                .and_then(Value::as_str)
        })
        .map(str::to_ascii_lowercase);
    let json_not_ready = body_json
        .as_ref()
        .and_then(|v| v.get("loading"))
        .and_then(Value::as_bool)
        == Some(true)
        || body_json
            .as_ref()
            .and_then(|v| v.get("ready"))
            .and_then(Value::as_bool)
            == Some(false);
    let non_ready = || match json_state.as_deref() {
        Some(s) if s.contains("warm") => "warming",
        Some(s) if s.contains("load") || s.contains("start") => "loading",
        Some(s) if s.contains("fail") || s.contains("err") => "failed",
        _ if low.contains("warming") => "warming",
        _ if low.contains("model_loading") || low.contains("loading") => "loading",
        _ if low.contains("model_failed") || low.contains("failed") || low.contains("error") => "failed",
        _ => "unavailable",
    };
    let status = match code {
        200 => match json_state.as_deref() {
            Some(s) if s.contains("warm") => Some("warming"),
            Some(s) if s.contains("load") || s.contains("start") => Some("loading"),
            Some(s) if s.contains("fail") || s.contains("err") => Some("failed"),
            _ if json_not_ready => Some("loading"),
            _ => Some("ready"),
        },
        503 => Some(non_ready()),
        _ => None,
    }
    .map(str::to_string);
    let hdr_ver = mlx_version_header.as_deref().or(server_header.as_deref());
    let version = body_json
        .as_ref()
        .and_then(|v| {
            v.get("version")
                .or_else(|| v.get("server_version"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| hdr_ver.and_then(|h| h.split('/').nth(1)).map(str::to_string));
    HealthProbeInfo { status, version, body_json, server_header }
}

/// Resolves an explicit non-ready status when `/v1/models` returns 503 or no model list.
/// Never reports `"ready"` before an actual non-empty `/v1/models` response.
pub fn early_health_status(models_status: u16, models_body: &[u8], health: &HealthProbeInfo) -> Option<String> {
    if matches!(health.status.as_deref(), Some("loading" | "warming" | "failed")) {
        return health.status.clone();
    }
    if models_status == 503 {
        let low = String::from_utf8_lossy(models_body).to_ascii_lowercase();
        let state = if low.contains("warming") {
            "warming"
        } else if low.contains("model_loading") || low.contains("loading") {
            "loading"
        } else if low.contains("model_failed") || low.contains("failed") {
            "failed"
        } else {
            "unavailable"
        };
        return Some(state.to_string());
    }
    match health.status.as_deref() {
        Some("ready") | None => Some("unavailable".to_string()),
        Some(other) => Some(other.to_string()),
    }
}

/// Returns `true` only when a discovered server lists at least one model and is not loading/failed.
pub fn is_discovered_server_ready(models: &[String], health_status: Option<&str>) -> bool {
    !models.is_empty()
        && !matches!(
            health_status,
            Some("loading" | "warming" | "failed" | "unavailable" | "no_models")
        )
}

async fn probe_server_health(http: &Client, base: &str, timeout: Duration) -> HealthProbeInfo {
    let Ok(resp) = http.get(format!("{base}/health")).timeout(timeout).send().await else {
        return HealthProbeInfo::default();
    };
    let code = resp.status().as_u16();
    let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let server_header = header("server");
    let mlx_version_header = header("x-mlx-serve-version");
    let bytes = read_response_bounded(resp, MAX_HEALTH_PROBE_BYTES).await;
    parse_health_probe(code, &bytes, server_header, mlx_version_header)
}

// Both Basalt projects advertise owned_by=basalt. CUDA also emulates llama.cpp /props.
async fn identify_server(
    http: &Client,
    base: &str,
    hint: &'static str,
    models: &Value,
    timeout: Duration,
) -> (&'static str, Option<Value>) {
    let Some(owner) = uniform_models_owner(models) else { return (hint, None); };
    match owner.as_str() {
        "basalt" => {
            let props = server_metadata(http, base, "props", timeout).await;
            let cached = props.as_ref().and_then(basalt_props_from_value);
            cache_basalt_props(base, cached.clone());
            if cached.is_some() { return ("Basalt CUDA", props); }
            if let Some(ready) = server_metadata(http, base, "health/ready", timeout).await
                && ready["status"] == "ready" && ready["waiting"].is_array()
            { return ("Basalt Mac", None); }
            ("Basalt", None)
        }
        "llamacpp" | "llama.cpp" | "llama-server" => {
            ("llama-server", server_metadata(http, base, "props", timeout).await)
        }
        _ => (classify_server_tag(&owner).unwrap_or(hint), None),
    }
}

pub fn classify_server_tag(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "tensorfold" => Some("TensorFold"),
        "ciru" | "ciru-rcs" | "ciru rcs" | "ciru_rcs" => Some("Ciru RCS"),
        "mlx-serve" | "mlx_serve" => Some("mlx-serve"),
        "omlx" => Some("oMLX"),
        "mlx-exl3" | "mlx_exl3" | "exl3" => Some("mlx-exl3"),
        "executorch" | "muse-inference" | "muse_inference" => Some("muse-inference"),
        "vllm" => Some("vLLM"),
        "sglang" => Some("SGLang"),
        _ => None,
    }
}

pub fn identify_from_health(health: &HealthProbeInfo) -> Option<&'static str> {
    if let Some(tag) = health
        .body_json
        .as_ref()
        .and_then(|v| v.get("server").or_else(|| v.get("engine")).or_else(|| v.get("service")))
        .and_then(Value::as_str)
        && let Some(kind) = classify_server_tag(tag)
    {
        return Some(kind);
    }
    let product = health.server_header.as_deref()?.split('/').next()?.trim();
    classify_server_tag(product)
}

pub fn probes_health(kind: &str) -> bool {
    matches!(kind, GENERIC_SERVER | "TensorFold" | "mlx-serve" | "oMLX" | "mlx-exl3" | "muse-inference")
}

pub fn qualify_server_caveats(kind: &str, root: &Value, health: &HealthProbeInfo) -> (Option<String>, Vec<String>) {
    let mut caveats = vec!["External · Unverified".to_string()];
    let rows = root.get("data").and_then(Value::as_array);
    let version = health.version.clone()
        .or_else(|| root.get("server_version").or_else(|| root.get("version")).and_then(Value::as_str).map(str::to_string))
        .or_else(|| rows.and_then(|r| r.iter().find_map(|x| x.get("server_version").and_then(Value::as_str).map(str::to_string))));
    let hjson = health.body_json.as_ref();
    let hbool = |k| hjson.and_then(|v| v.get(k)).and_then(Value::as_bool);
    let reported = |field: &str, value: &str| {
        rows.is_some_and(|rs| rs.iter().any(|r| r[field].as_str().is_some_and(|v| v.eq_ignore_ascii_case(value))))
    };
    match kind {
        "Ciru RCS" => {
            caveats.push("Closed binary · Check INT8 settings in Ciru".into());
        }
        "TensorFold" => {
            match health.status.as_deref() {
                Some("loading") => caveats.push("Loading model (HTTP 503) — wait until /v1/models is ready".into()),
                Some("warming") => caveats.push("Warming model (HTTP 503) — wait until /v1/models is ready".into()),
                Some("failed") => caveats.push("Startup failed (HTTP 503) — check TensorFold".into()),
                _ => {}
            }
            // Discovery never sends credentials. Only report open listing when /v1/models returned rows.
            if rows.is_some_and(|r| !r.is_empty()) {
                caveats.push("Model list accessible without a key".into());
            }
            if version.as_deref().and_then(parse_semver_triple).is_some_and(|v| v < (1, 4, 8)) {
                caveats.push("Update TensorFold to 1.4.8+ for scoped access".into());
            }
            if hbool("recall") == Some(true) || hjson.and_then(|v| v.pointer("/recall/enabled")).and_then(Value::as_bool) == Some(true) {
                caveats.push("Recall enabled · Prompts may be saved".into());
            }
            if hbool("session_dir_enabled") == Some(true)
                || hbool("auto_park") == Some(true)
                || hjson.and_then(|v| v.pointer("/sessions/enabled")).and_then(Value::as_bool) == Some(true)
            {
                caveats.push("Session persistence enabled · Prompts may be saved".into());
            }
            for format in ["EXL3", "oQ4", "oQ6", "oQ8", "NVFP4"] {
                if reported("quantization", format) {
                    caveats.push(format.into());
                }
            }
            if hbool("dflash2") == Some(true) {
                caveats.push("DFlash 2".into());
            }
            if reported("model_type", "clef") || reported("architecture", "clef") {
                caveats.push("Clef · SystemOne".into());
            }
        }
        "mlx-serve" => {
            if matches!(health.status.as_deref(), Some("warming" | "loading")) {
                caveats.push("Warming model (HTTP 503) — wait for /health 200".into());
            }
            let nemo = rows.is_some_and(|rs| rs.iter().any(|r| {
                r["id"].as_str().is_some_and(|id| id.to_ascii_lowercase().contains("nemochonk"))
            })) || reported("model_type", "mistral_large5");
            if nemo && version.as_deref().and_then(parse_semver_triple).is_some_and(|t| t < (26, 12, 6)) {
                caveats.push("Update mlx-serve to 26.12.6+ to reduce NemoChonk memory use".into());
            } else if let Some(ver) = version.as_deref() && parse_semver_triple(ver).is_some_and(|t| t < (26, 12, 4)) {
                caveats.push(format!("Upgrade mlx-serve {ver} to v26.12.4+ (fixes #1752 >32K KV prefix bug)"));
            }
            if hbool("int8_experts") == Some(true)
                || rows.is_some_and(|rs| rs.iter().any(|r| r.get("int8_experts").and_then(Value::as_bool) == Some(true)))
            {
                caveats.push("Lossy INT8+Experts mode active".into());
            }
            if hbool("recall") == Some(true) { caveats.push("Disk recall persistence enabled".into()); }
            if hbool("strict_model_ids") == Some(false) { caveats.push("Non-strict model IDs (may substitute default model)".into()); }
        }
        "oMLX" => {
            let disk_cache = hjson.and_then(|v| v.get("disk_cache").or_else(|| v.pointer("/prefix_cache/disk_cache")))
                .and_then(Value::as_bool)
                .or_else(|| root.get("disk_cache").and_then(Value::as_bool))
                .or_else(|| {
                    hjson.and_then(|v| v.get("kv_cache_mode").or_else(|| v.pointer("/prefix_cache/mode")))
                        .and_then(Value::as_str)
                        .and_then(|m| match m.trim().to_ascii_lowercase().as_str() {
                            "ram_only" | "ram" | "memory" | "none" => Some(false),
                            "disk" | "hybrid" | "ssd" => Some(true),
                            _ => None,
                        })
                });
            caveats.push(match disk_cache {
                Some(false) => "RAM-Only KV",
                Some(true) => "Disk KV spill enabled · Prompt data may stay on disk",
                None => "Prefix cache posture unverified",
            }.into());
            if disk_cache == Some(true)
                && hjson.and_then(|v| v.pointer("/prefix_cache/unbounded")).and_then(Value::as_bool) == Some(true)
            {
                caveats.push("No disk limit · Set a cache limit in oMLX".into());
            }
            let compressed = hbool("cache_compression") == Some(true)
                || hjson
                    .and_then(|v| {
                        v.pointer("/prefix_cache/cache_compression")
                            .or_else(|| v.pointer("/prefix_cache/compression"))
                    })
                    .and_then(Value::as_bool)
                    == Some(true);
            if compressed && disk_cache != Some(false) {
                caveats.push("Compressed disk KV cache (not encrypted)".into());
            }
            if hbool("model_fallback") == Some(true) {
                caveats.push("Model fallback enabled (may substitute default model)".into());
            }
            if let Some(ver) = version.as_deref() && let Some(triple) = parse_semver_triple(ver) {
                if triple >= OMLX_MIN_V088 {
                    caveats.extend([
                        "oMLX 0.8.8+ · Per-request LoRA (model:adapter)".into(),
                        "Local Video (Muse Glimmer / Qwen4 / Qwen3.5 · inline MP4, no mixed media)".into(),
                        "/v1/systemone prefix cache reuse".into(),
                    ]);
                    let has_nemochonk = rows.is_some_and(|rs| rs.iter().any(|r| {
                        let id = r.get("id").and_then(Value::as_str).unwrap_or("");
                        let mt = r.get("model_type").and_then(Value::as_str).unwrap_or("");
                        id.to_ascii_lowercase().contains("nemochonk") || mt.to_ascii_lowercase().contains("mistral_large5")
                    }));
                    if has_nemochonk {
                        caveats.push("NemoChonk Flash -30 GB · Nano 64 GB offload · MCP hyphens fixed".into());
                    }
                } else {
                    caveats.push(format!(
                        "Upgrade oMLX {ver} to v0.8.8+ (adds Muse Glimmer video, per-request \
                         LoRA switching, NemoChonk -30 GB, /v1/systemone prefix cache)"
                    ));
                }
            }
        }
        "mlx-exl3" => caveats.extend([
            "Preview · EXL3 Greedy Verifier (not exact distribution)".into(),
            "Text-Only (no tools or response_format)".into(),
        ]),
        "muse-inference" => caveats.extend([
            "ExecuTorch · Local Video + Vision (MP4 ≤20 MiB with vision export)".into(),
            "DFlash2 · PNG/JPEG/MP4 only (no WebP)".into(),
        ]),
        "Darkbloom Local" => {
            caveats.push("Downstream route unverified · Check Darkbloom route & GPU cache posture".into());
        }
        _ => {}
    }
    (version, caveats)
}

/// Translates `muse-inference` video/vision 4xx responses into actionable on-device remedies.
pub fn format_muse_inference_error(raw: &str) -> Option<String> {
    let low = raw.to_ascii_lowercase();
    let msg = if low.contains("20 mib") || low.contains("20mb") || low.contains("combined") && low.contains("media") {
        "Video/image attachments exceeded muse-inference's 20 MiB combined media cap. Trim or compress the MP4 clip and retry."
    } else if low.contains("resized") && low.contains("pixel") || low.contains("trim or split") {
        "Clip exceeded muse-inference's resized-pixel budget (2 FPS, up to 600 sampled \
         frames). Trim or split the MP4 clip into shorter segments."
    } else if low.contains("decode") && low.contains("pixel") || low.contains("reduce frame rate") {
        "Video exceeded muse-inference's source-decode limit (max 18,000 source frames / \
         8 GiB decoded pixels). Reduce resolution or frame rate."
    } else if (low.contains("video_url") || low.contains("image_url") || low.contains("vision"))
        && ["not enabled", "unsupported", "text-only", "pos_embed"].iter().any(|k| low.contains(k))
    {
        "The running muse-inference export does not have vision/video enabled. Start a \
         vision export (`metal-int4-text-vision` or `cuda-int4-text-vision` with \
         `pos_embed.bin`)."
    } else if low.contains("webp") {
        "muse-inference accepts PNG and JPEG images (not WebP) plus MP4 videos."
    } else {
        return None;
    };
    Some(msg.into())
}

/// Translates `oMLX v0.8.8+` video, LoRA adapter, `409` loading/unload, and `oQ` quantization errors.
pub fn format_omlx_error(raw: &str) -> Option<String> {
    let low = raw.to_ascii_lowercase();
    let msg = if low.contains("mixed") && low.contains("video")
        || (low.contains("video") && low.contains("image") && low.contains("unsupported"))
    {
        "oMLX 0.8.8 does not support mixing video with image or audio attachments in the \
         same request. Send the MP4 clip alone or split into separate turns."
    } else if low.contains("busy with oq quantization") {
        "oMLX is busy running oQ quantization (HTTP 503). Retry once quantization completes."
    } else if low.contains("still loading") || low.contains("currently loading") || low.contains("is loading") {
        "oMLX is still loading this model (HTTP 409). Wait for loading to finish and retry."
    } else if low.contains("unloading") || low.contains("being unloaded") {
        "oMLX is unloading this model (HTTP 409). Wait for unload to finish or select another model."
    } else if (low.contains("not loaded") || low.contains("unloaded")) && low.contains("model") {
        "The requested model is not loaded in oMLX. Load it in oMLX or select another served model."
    } else if low.contains("adapter") && ["unknown", "not found", "invalid"].iter().any(|k| low.contains(k)) {
        "oMLX could not find the requested LoRA adapter profile (`model:adapter`). Verify \
         the adapter name in oMLX Model Settings."
    } else if low.contains("video") && (low.contains("not support") || low.contains("unsupported")) {
        "This oMLX model does not support native inline video. Use Muse Glimmer 1.5, Qwen4, \
         or Qwen3.5/3.6/3.8 on oMLX 0.8.8+."
    } else {
        return None;
    };
    Some(msg.into())
}

/// Formats a local loopback request error using runtime-specific remedies (`muse-inference`,
/// `oMLX`, HTTP `409` load/unload conflicts) before falling back to a clear server message.
pub fn format_local_request_error(server: &str, status: u16, raw: &str) -> String {
    format_muse_inference_error(raw)
        .or_else(|| format_omlx_error(raw))
        .unwrap_or_else(|| {
            if status == 409 {
                format!(
                    "Local server at {server} reported a model state conflict (HTTP 409: {raw}). \
                     Wait for load or unload to finish and retry."
                )
            } else {
                format!("Local server at {server} could not answer ({raw}).")
            }
        })
}

/// Probes standard loopback OpenAI-compatible local AI servers (`127.0.0.1` only).
pub async fn discover_loopback_servers(timeout: Duration) -> Vec<DiscoveredLocalServer> {
    discover_loopback_servers_with_custom(timeout, &[]).await
}

/// Probes standard loopback servers (including `mlx-serve` on `127.0.0.1:11234`) plus up to
/// 8 user-configured numeric loopback endpoints (`oMLX`, `mlx-exl3`, etc.), deduplicated by URL.
pub async fn discover_loopback_servers_with_custom(timeout: Duration, custom_endpoints: &[String]) -> Vec<DiscoveredLocalServer> {
    let mut targets: Vec<_> = WELL_KNOWN_LOCAL_SERVERS.iter()
        .map(|&(kind, port, _)| (kind, format!("http://127.0.0.1:{port}")))
        .collect();
    let mut seen_urls: BTreeSet<String> = targets.iter().map(|(_, u)| u.clone()).collect();
    for canon in custom_endpoints.iter().take(8).filter_map(|r| canonicalize_loopback_to_numeric(r)) {
        if seen_urls.insert(canon.clone()) { targets.push((GENERIC_SERVER, canon)); }
    }
    let Ok(client) = pooled_loopback_probe_client() else {
        return Vec::new();
    };
    let mut handles = Vec::with_capacity(targets.len());
    for (hint, base) in targets {
        let http = client.clone();
        handles.push(tokio::spawn(async move {
            let resp = http.get(format!("{base}/v1/models")).timeout(timeout).send().await.ok()?;
            let models_status = resp.status().as_u16();
            let models_bytes = read_response_bounded(resp, 2 * 1024 * 1024).await;
            let root_opt = (200..300)
                .contains(&models_status)
                .then(|| serde_json::from_slice::<Value>(&models_bytes).ok())
                .flatten()
                .filter(|v| v["data"].is_array());
            let Some(root) = root_opt else {
                if !(matches!(hint, "mlx-serve" | GENERIC_SERVER) || (hint == "Splash" && models_status == 503)) {
                    return None;
                }
                let mut health = probe_server_health(&http, &base, timeout).await;
                let tagged = identify_from_health(&health);
                let status = early_health_status(models_status, &models_bytes, &health);
                let early = matches!(status.as_deref(), Some("loading" | "warming" | "failed"));
                if tagged.is_none() && !(hint == "mlx-serve" && early) {
                    return None;
                }
                health.status = status;
                let kind = tagged.unwrap_or(hint);
                let empty = serde_json::json!({ "data": [] });
                let (server_version, caveat_badges) = qualify_server_caveats(kind, &empty, &health);
                return Some(DiscoveredLocalServer {
                    kind: kind.to_string(),
                    base_url: base,
                    models: Vec::new(),
                    model_capabilities: BTreeMap::new(),
                    execution_locality: ExecutionLocality::ExternalLoopbackUnverified,
                    locality_note: external_loopback_locality_note(kind),
                    target_evidence: Vec::new(),
                    health_status: health.status,
                    server_version,
                    caveat_badges,
                });
            };
            let (mut kind, props) = identify_server(&http, &base, hint, &root, timeout).await;
            let mut health = if probes_health(kind) {
                probe_server_health(&http, &base, timeout).await
            } else { HealthProbeInfo::default() };
            if kind == "oMLX"
                && (health.version.is_none() || health.body_json.is_none())
                && let Some(status) = server_metadata(&http, &base, "api/status", timeout).await
            {
                if health.version.is_none() {
                    health.version = status.get("version").and_then(Value::as_str).map(str::to_string);
                }
                if health.body_json.is_none() {
                    health.body_json = Some(status);
                }
            }
            if kind == GENERIC_SERVER && let Some(from_health) = identify_from_health(&health) { kind = from_health; }
            let now_unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let mut target_evidence = parse_target_evidence_from_models_list(kind, &base, &root, now_unix, 300);
            if target_evidence.is_empty() { return None; }
            match kind {
                "LM Studio" => if let Some(v) = server_metadata(&http, &base, "api/v0/models", timeout).await {
                    apply_lm_studio_v0_metadata(&mut target_evidence, &v);
                },
                "llama-server" | "Basalt CUDA" => if let Some(props) = props {
                    apply_llama_server_props_metadata(&mut target_evidence, &props);
                },
                "Ollama" => for ev in target_evidence.iter_mut().take(12) {
                    let body = serde_json::json!({ "name": ev.exact_model_id });
                    if let Ok(r) = http.post(format!("{base}/api/show")).timeout(timeout).json(&body).send().await
                        && r.status().is_success() && let Ok(v) = r.json::<Value>().await
                    {
                        apply_ollama_show_metadata(ev, &v);
                    }
                },
                _ => apply_static_provider_evidence(kind, &mut target_evidence, &root, health.version.as_deref()),
            }
            let (server_version, caveat_badges) = qualify_server_caveats(kind, &root, &health);
            let models: Vec<String> = target_evidence.iter().map(|t| t.exact_model_id.clone()).collect();
            let model_capabilities: BTreeMap<String, Vec<String>> = target_evidence.iter()
                .map(|t| (t.exact_model_id.clone(), t.advertised_capabilities.clone())).collect();
            Some(DiscoveredLocalServer {
                kind: kind.to_string(), base_url: base, models, model_capabilities,
                execution_locality: ExecutionLocality::ExternalLoopbackUnverified,
                locality_note: external_loopback_locality_note(kind),
                target_evidence, health_status: health.status, server_version, caveat_badges,
            })
        }));
    }
    let mut discovered = Vec::new();
    for handle in handles { if let Ok(Some(item)) = handle.await { discovered.push(item); } }
    discovered
}

pub fn classify_discovered_model_capabilities(model_id: &str) -> Vec<String> {
    let low = model_id.to_ascii_lowercase();
    let has_any = |keys: &[&str]| keys.iter().any(|k| low.contains(k));
    let mut caps: Vec<String> = [
        (has_any(&["embed", "bge-", "nomic", "e5-"]), "embeddings"),
        (has_any(&[
            "decision", "systemone", "jev", "nemotron-3.5-decision",
            "nemotronfordecision", "hs-decide", "hindsight", "clef", "openjev",
        ]), "decision"),
        (low.contains("rerank"), "rerank"),
        (has_any(&["vl", "vision", "inkling", "glimmer_1_5", "glimmer-1.5", "muse-glimmer"]), "vision"),
    ].into_iter().filter(|&(on, _)| on).map(|(_, c)| c.into()).collect();
    if caps.is_empty() || caps == ["vision"] { caps.push("chat".into()); }
    caps
}
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn loopback_validator_strictly_rejects_non_loopback_urls() {
        for ok in ["http://127.0.0.1:11434", "http://localhost:1234", "http://[::1]:8080"] { assert!(is_loopback_url(ok)); }
        for bad in ["https://127.0.0.1:11434", "http://0.0.0.0:11434", "http://192.168.1.50:11434", "http://10.0.0.5:11434", "http://api.openai.com/v1", "http://user:pass@127.0.0.1:11434", "not-a-url"] {
            assert!(!is_loopback_url(bad)); } assert!(matches!(LocalLoopbackClient::new("http://192.168.1.10:11434"), Err(LocalServerError::NonLoopbackRejected(_)))); }
    #[test]
    fn capability_tagging_and_mesh_peer_registry_pinning() { assert!(classify_discovered_model_capabilities("nomic-embed-text-v1.5").contains(&"embeddings".to_string()));
        assert!(classify_discovered_model_capabilities("jev-systemone-0.6b").contains(&"decision".to_string()));
        let nemotron_caps = classify_discovered_model_capabilities("nvidia/NVIDIA-Nemotron-3.5-Decision-8B-NVFP4");
        assert!(nemotron_caps.contains(&"decision".to_string()) && !nemotron_caps.contains(&"chat".to_string()));
        assert!(classify_discovered_model_capabilities("NemotronForDecision").contains(&"decision".to_string()));
        let vllm_models = serde_json::json!({ "data": [{ "id": "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-NVFP4", "owned_by": "vllm", "max_model_len": 131072, "architectures": ["NemotronForDecision"] }] });
        let vllm_ev = parse_target_evidence_from_models_list("vLLM", "http://127.0.0.1:8000", &vllm_models, 100, 300);
        assert_eq!(vllm_ev.len(), 1);
        assert!(vllm_ev[0].advertised_capabilities.contains(&"decision".to_string()) && vllm_ev[0].serving_context_limit == Some(131072));
        assert!(classify_discovered_model_capabilities("qwen3-8b").contains(&"chat".to_string())); let dir = tempfile::tempdir().unwrap();
        let reg = MeshPeerRegistry::open(dir.path().join("mesh-peers.json")); let mut peer = MeshPeerConfig {
            id: "home-rig".into(), name: "Home 4090".into(), base_url: "http://100.64.0.1:9443".into(), spki_sha256_pin: "a".repeat(64), ed25519_pubkey_hex: "b".repeat(64),
            hmac_secret_hex: Some("c".repeat(64)), tailscale_host: Some("home-rig.ts.net".into()), enabled: true, };
        assert!(matches!(reg.pair(peer.clone()), Err(LocalServerError::MeshConfigInvalid(_)))); peer.base_url = "https://home-rig.ts.net:9443".into();
        reg.pair(peer.clone()).unwrap(); let client = CloakMeshClient::new(peer).unwrap(); assert!(!client.transport_spki_pin_verified());
        let hdrs = client.auth_headers_at("POST", "/v1/chat/stream", b"{}", 1_800_000_000); assert_eq!(hdrs.len(), 5);
        assert_eq!(hdrs[4], ("X-Cloak-Mesh-Auth-Scheme", "hmac-sha256".to_string()));
        assert!(client.verify_hmac_signature(1_800_000_000, "POST", "/v1/chat/stream", b"{}", &hdrs[3].1, 1_800_000_010, 60));
        assert!(!client.verify_hmac_signature(1_800_000_000, "POST", "/v1/chat/stream", b"{}", &hdrs[3].1, 1_800_000_500, 60));
        assert!(!client.verify_hmac_signature(1_800_000_000, "POST", "/v1/chat/stream", b"tampered", &hdrs[3].1, 1_800_000_010, 60));
        assert!(reg.list().len() == 1 && reg.unpair("home-rig").unwrap() && reg.list().is_empty()); }
    #[test]
    fn exact_target_evidence_separates_identical_model_ids_and_forbids_unsafe_fallback() { let now = 1_800_000_000u64; let ep_text = TargetEvidence {
            provider_id: "Ollama".into(), endpoint_id: "http://127.0.0.1:11434".into(), runtime_instance_id: Some("r1".into()),
            exact_model_id: "qwen3-vl:8b".into(), revision_or_artifact_id: Some("sha256:aaa".into()), advertised_capabilities: vec!["chat".into()], qualified_capabilities: vec![],
            serving_context_limit: Some(4096), observed_at_unix: now, expires_at_unix: Some(now + 300), source: EvidenceSource::ProviderDeclared, explicit_manual_legacy: false, };
        let ep_vision = TargetEvidence { provider_id: "LM Studio".into(), endpoint_id: "http://127.0.0.1:1234".into(), runtime_instance_id: Some("r2".into()),
            exact_model_id: "qwen3-vl:8b".into(), revision_or_artifact_id: Some("sha256:bbb".into()),
            advertised_capabilities: vec!["chat".into(), "vision".into(), "tools".into()], qualified_capabilities: vec![],
            serving_context_limit: Some(32768), observed_at_unix: now, expires_at_unix: Some(now + 300), source: EvidenceSource::ProviderDeclared, explicit_manual_legacy: false, };
        let req = ExecutionRequirements { operation: "/v1/chat/completions".into(), required_input_modalities: vec![InputModality::Text, InputModality::Image],
            tool_mode: RequirementMode::Required, structured_output_mode: RequirementMode::None,
            requested_context_budget: Some(16384), minimum_evidence: Some(EvidenceSource::ProviderDeclared), strict_capability_matching: true, };
        // Two endpoints share the exact same model ID; strict selection picks ONLY the eligible endpoint & flags shadow diff!
        let decision = evaluate_target_candidates(&[ep_text.clone(), ep_vision.clone()], &req, now + 10);
        assert_eq!(decision.selected.as_ref().map(|s| s.endpoint_id.as_str()), Some("http://127.0.0.1:1234")); assert!(decision.shadow_differs_from_legacy);
        assert_eq!(decision.rejected.len(), 1);
        // When NO target satisfies mandatory image input, strict mode returns None (NEVER copies Mesh's unsafe fallback).
        let no_match = evaluate_target_candidates(std::slice::from_ref(&ep_text), &req, now + 10); assert!(no_match.selected.is_none()); assert_eq!(no_match.rejected.len(), 1);
        // Name-inferred heuristic MUST NOT satisfy strict mandatory requirements.
        let inferred = TargetEvidence { source: EvidenceSource::NameInferred, advertised_capabilities: vec!["chat".into(), "vision".into(), "tools".into()],..ep_vision.clone() };
        assert!(evaluate_target_candidates(&[inferred], &req, now + 10).selected.is_none());
        // Explicit manual legacy endpoint remains usable under non-strict explicit mode.
        let legacy = TargetEvidence { explicit_manual_legacy: true, ..ep_text };
        let non_strict = ExecutionRequirements { strict_capability_matching: false, minimum_evidence: None, ..req };
        assert_eq!(evaluate_target_candidates(&[legacy], &non_strict, now + 10).selected.as_ref().map(|s| s.endpoint_id.as_str()), Some("http://127.0.0.1:11434")); }
    #[test]
    fn approved_device_scope_only_narrows_and_enforces_local_only_and_authority() { let scope = ApprovedDeviceScope::for_owned_inference_devices(["laptop", "workstation"]);
        // A peer knowing "friend-box" cannot expand scope; revoking "workstation" narrows immediately.
        let peer_wide_policy = BTreeSet::from(["laptop".into(), "workstation".into(), "friend-box".into()]); let revoked = BTreeSet::from(["workstation".into()]);
        let narrowed = scope.narrow_with(&peer_wide_policy, &revoked); assert_eq!(narrowed.allowed_endpoint_ids, BTreeSet::from(["laptop".into()]));
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::InferenceOnly, SecurityProfile::PrivateCloud).is_ok());
        assert!(narrowed.authorize_destination("workstation", PeerAuthority::InferenceOnly, SecurityProfile::PrivateCloud).is_err());
        assert!(narrowed.authorize_destination("friend-box", PeerAuthority::InferenceOnly, SecurityProfile::PrivateCloud).is_err());
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::WalletActions, SecurityProfile::PrivateCloud).is_err());
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::InferenceOnly, SecurityProfile::LocalOnly).is_err());
        assert!(narrowed.authorize_destination("laptop", PeerAuthority::InferenceOnly, SecurityProfile::AnonCloud).is_err()); }
    #[test]
    fn approved_device_scope_blocks_anon_cloud_fail_closed() {
        let scope = ApprovedDeviceScope::for_owned_inference_devices(["lan-peer-1"]);
        let err = scope.authorize_destination("lan-peer-1", PeerAuthority::InferenceOnly, SecurityProfile::AnonCloud).unwrap_err();
        assert!(matches!(err, LocalServerError::ScopeDenied(msg) if msg.contains("PrivateCloud")));
    }
    #[test]
    fn base64_image_does_not_inflate_context_budget_and_native_local_probes_upgrade_evidence() {
        // 1. A 900 KB base64 PNG data URI with max_tokens=1024 MUST NOT look like 300k text tokens.
        let big_png = format!("data:image/png;base64,{}", "A".repeat(900_000)); let body = serde_json::json!({ "model": "qwen3-vl:8b", "max_tokens": 1024,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "Describe this chart."}, {"type": "image_url", "image_url": {"url": big_png}}]}] });
        let req = extract_execution_requirements(&body, "/v1/chat/completions", true); assert!(req.required_input_modalities.contains(&InputModality::Image));
        let budget = req.requested_context_budget.unwrap(); assert!(budget > 2_000 && budget < 4_096, "expected ~2.1k tokens, got {budget}");
        // 2. Native metadata enrichment upgrades Ollama, LM Studio, and llama-server to ProviderDeclared.
        let raw_list = serde_json::json!({"data": [{"id": "qwen3-vl:8b"}]});
        let mut lm_ev = parse_target_evidence_from_models_list("LM Studio", "http://127.0.0.1:1234", &raw_list, 100, 300);
        assert_eq!(lm_ev[0].source, EvidenceSource::NameInferred); apply_lm_studio_v0_metadata(&mut lm_ev, &serde_json::json!({
            "data": [{"id": "qwen3-vl:8b", "type": "vlm", "quantization": "Q4_K_M", "max_context_length": 65536, "loaded_context_length": 16384, "capabilities": ["tool_use"]}] }));
        assert_eq!(lm_ev[0].source, EvidenceSource::ProviderDeclared); assert_eq!(lm_ev[0].serving_context_limit, Some(16384));
        assert!(lm_ev[0].advertised_capabilities.contains(&"vision".into()) && lm_ev[0].advertised_capabilities.contains(&"tools".into()));
        // Now the 900 KB base64 image request passes strict evaluation against this 16k target!
        assert!(evaluate_target_candidates(&lm_ev, &req, 110).selected.is_some());
        let mut ol_ev = parse_target_evidence_from_models_list("Ollama", "http://127.0.0.1:11434", &raw_list, 100, 300);
        apply_ollama_show_metadata(&mut ol_ev[0], &serde_json::json!({ "capabilities": ["completion", "vision", "tools"], "parameters": "temperature 0.7\nnum_ctx 8192",
            "model_info": {"qwen3vl.context_length": 32768}, "details": {"quantization_level": "Q4_K_M"} })); assert_eq!(ol_ev[0].source, EvidenceSource::ProviderDeclared);
        assert_eq!(ol_ev[0].serving_context_limit, Some(8192));
        assert!(ol_ev[0].advertised_capabilities.contains(&"vision".into()) && ol_ev[0].advertised_capabilities.contains(&"tools".into()));
        let mut ll_ev = parse_target_evidence_from_models_list("llama-server", "http://127.0.0.1:8080", &raw_list, 100, 300);
        apply_llama_server_props_metadata(&mut ll_ev, &serde_json::json!({ "default_generation_settings": {"n_ctx": 32768}, "modalities": {"vision": false, "audio": false},
            "chat_template_caps": {"supports_tools": true}, "model_path": "/models/qwen3-text.gguf" })); assert_eq!(ll_ev[0].source, EvidenceSource::ProviderDeclared);
        assert_eq!(ll_ev[0].serving_context_limit, Some(32768)); assert!(!ll_ev[0].advertised_capabilities.contains(&"vision".into()));
        assert!(evaluate_target_candidates(&ll_ev, &req, 110).selected.is_none());
        // 3. llama-server router /v1/models with context_length only MUST NOT fabricate ProviderDeclared ["chat"]-only capability claims.
        let router_list = serde_json::json!({"data": [{"id": "Qwen4-35B-A3B-UD-Q4_K_XL-Vision", "owned_by": "llamacpp", "context_length": 1_048_576}]});
        let router_ev = parse_target_evidence_from_models_list("On this Mac", "local", &router_list, 100, 60);
        assert_eq!(router_ev[0].source, EvidenceSource::NameInferred);
        assert_eq!(router_ev[0].serving_context_limit, Some(1_048_576)); }
    #[test]
    fn external_locality_and_network_exposure_guard_revoke_on_network_change() { assert!(external_loopback_locality_note("LM Studio").contains("LM Link"));
        assert!(external_loopback_locality_note("Ollama").contains("not verified")); let mut guard = NetworkExposureGuard::new();
        assert_eq!(guard.scope(), &ExposureScope::LoopbackOnly); assert!(!guard.check_or_revoke(Some("wifi:home-ssid"))); assert!(guard.grant_for_network("   ").is_err());
        guard.grant_for_network("wifi:home-ssid").unwrap(); assert!(guard.check_or_revoke(Some("wifi:home-ssid")));
        // Changing network (e.g. moving to coffee shop Wi-Fi or disconnecting) auto-revokes exposure.
        assert!(!guard.check_or_revoke(Some("wifi:cafe-guest"))); assert_eq!(guard.scope(), &ExposureScope::LoopbackOnly); assert!(!guard.check_or_revoke(Some("wifi:home-ssid")));
    }
    #[tokio::test]
    async fn loopback_client_refuses_http_redirects_fail_closed() { use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = listener.local_addr().unwrap(); let srv = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap(); let mut buf = [0u8; 1024]; let _ = s.read(&mut buf).await;
            let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/v1/models\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await; });
        let client = LocalLoopbackClient::new(format!("http://{addr}")).unwrap(); assert!(matches!(client.fetch_models().await, Err(LocalServerError::InvalidStatus(302))));
        srv.await.unwrap(); } }
