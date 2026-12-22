//! Arcium Blackthorn confidential GPU-only LLM inference domain module.
//!
//! Blackthorn removes the CPU TEE (Intel TDX / AMD SEV-SNP) and host operator
//! from the trust chain by splitting trust across:
//! 1. NVIDIA Confidential Computing GPUs (Hopper H100 / Blackwell B300), and
//! 2. Arcium's 3-party MPC network (Ed25519 roster holding SPDM channel key shares).
//!
//! Architecture & honesty boundaries:
//! - Remote `https://bt-api.arcium.com` serves public attestation policy at
//!   `/v1/attestation/policy` and only accepts encrypted GPU-CC/MPC sessions.
//! - Local `blackthorn serve` (`http://127.0.0.1:<port>/v1`, default `8000`)
//!   performs AES-256-GCM sealing + 11-step hardware/OCSP/CoRIM/Rekor attestation
//!   locally before relaying ciphertext to `bt-api.arcium.com`.
//! - All reads (`load_blackthorn_state`, `blackthorn_active_spend_summary`) are
//!   strictly side-effect free.
//! - Durable spend accounting (`spend_ledger`) is stored independently from
//!   clearable UI/audit receipt history (`receipts`).

pub mod bridge;
pub mod mcp;
pub mod network;
pub mod policy;
pub mod sigstore;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Utc};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::credentials::EncryptedCredentialStore;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    SecretStore, make_owner_only_dir, reject_symlink_path, write_owner_only_atomically,
};

pub use bridge::{
    BlackthornBridgeStatus, blackthorn_bridge_status, record_blackthorn_bridge_probe,
    start_managed_blackthorn_bridge, stop_managed_blackthorn_bridge,
};
pub use mcp::{
    BLACKTHORN_MCP_READ_TOOLS, BLACKTHORN_MCP_TOOLS, BlackthornMcpDispatchContext,
    blackthorn_mcp_tool_definitions, dispatch_blackthorn_mcp_tool, evaluate_blackthorn_readiness,
};
pub use network::{
    BLACKTHORN_CLI_DOWNLOAD_BASE, BlackthornBridgeProbe, BlackthornCliInfo,
    BlackthornGatewayAttestationSummary, blackthorn_cli_platform_asset, detect_blackthorn_cli,
    detect_blackthorn_cli_in, fetch_and_verify_blackthorn_attestation, install_blackthorn_cli,
    managed_blackthorn_cli_path, probe_blackthorn_bridge, probe_blackthorn_direct_cvm,
    run_blackthorn_cli_verify, run_blackthorn_cli_verify_in,
};
pub use policy::{
    BlackthornAttestationBundle, BlackthornCliVerifyReport, BlackthornPolicySummary,
    BlackthornTransparencyStatement, BlackthornVerifyCheck, compute_policy_sha256,
    parse_blackthorn_cli_verify_json, parse_blackthorn_cli_verify_report, parse_gateway_policy,
    verify_policy_against_transparency,
};
pub use sigstore::{
    VerifiedSigstoreBundle, is_full_sigstore_bundle, verify_blackthorn_cli_sigstore_bundle,
    verify_sigstore_bundle,
};

pub const BLACKTHORN_DEFAULT_PORT: u16 = 8000;
pub const BLACKTHORN_HOST: &str = "bt-api.arcium.com";
pub const BLACKTHORN_DIRECT_CVM_BASE_URL: &str = "https://bt-api.arcium.com/v1";
pub const BLACKTHORN_POLICY_URL: &str = "https://bt-api.arcium.com/v1/attestation/policy";
pub const BLACKTHORN_GATEWAY_ATTESTATION_URL: &str =
    "https://bt-api.arcium.com/v1/gateway/attestation";
pub const BLACKTHORN_PORTAL_URL: &str = "https://www.arcium.com/blackthorn/portal";
pub const BLACKTHORN_DOCS_URL: &str = "https://docs.arcium.com/blackthorn";
pub const BLACKTHORN_CVM_DOCS_URL: &str = "https://docs.arcium.com/blackthorn/cvm-mode";
pub const BLACKTHORN_TRANSPARENCY_REPO_URL: &str =
    "https://github.com/arcium-hq/blackthorn-transparency";
pub const BLACKTHORN_TRANSPARENCY_RAW_BASE: &str =
    "https://raw.githubusercontent.com/arcium-hq/blackthorn-transparency/main/policies";
pub const BLACKTHORN_DEFAULT_CVM_MODEL: &str = "deepseek-ai/DeepSeek-V4.1-Flash-1214";
pub const BLACKTHORN_DEFAULT_MODEL: &str = "qwen4-35b-a3b-bllm";
pub const BLACKTHORN_MAX_CONTEXT_TOKENS: u64 = 262_144;
pub const BLACKTHORN_CVM_MAX_CONTEXT_TOKENS: u64 = 1_048_576;
pub const BLACKTHORN_MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;
pub const BLACKTHORN_MAX_RECEIPTS: usize = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlackthornConnectionMode {
    /// Call `https://bt-api.arcium.com/v1` directly for CVM models (Intel TDX + Blackwell B300)
    /// with no local CLI installation required.
    #[default]
    DirectCvm,
    /// Route through local `blackthorn serve` (`127.0.0.1:<port>`) for Sealed GPU-only MPC
    /// and client-attested CVM sessions.
    LocalBridge,
}

impl BlackthornConnectionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectCvm => "directCvm",
            Self::LocalBridge => "localBridge",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "directcvm" | "direct_cvm" | "cvm" | "direct" => Some(Self::DirectCvm),
            "localbridge" | "local_bridge" | "bridge" | "sealed" | "cli" => Some(Self::LocalBridge),
            _ => None,
        }
    }

    pub const fn default_model_id(self) -> &'static str {
        match self {
            Self::DirectCvm => BLACKTHORN_DEFAULT_CVM_MODEL,
            Self::LocalBridge => BLACKTHORN_DEFAULT_MODEL,
        }
    }
}

pub fn is_blackthorn_sealed_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower.ends_with("-bllm") || matches!(lower.as_str(), "qwen4-35b-a3b-bllm" | "qwen3.8-27b-bllm")
}

pub fn is_blackthorn_cvm_model(model: &str) -> bool {
    let trimmed = model.trim();
    !trimmed.is_empty() && !is_blackthorn_sealed_model(trimmed)
}

/// Built-in 3-party Arcium MPC Ed25519 roster verified in `arcium-hq/blackthorn-transparency`.
pub const BLACKTHORN_PINNED_MPC_PARTIES: [&str; 3] = [
    "1b883e5e7630dbdaadf98b3e8af085b361fcdb9536be60766c483650e2fad6e1",
    "3949a1c05ed361a648c28efa0e8d09584e413f25daa4589699a869dffeb7d58e",
    "78f340eb309ceeac89bfadf8ba7395f944b99696c4da65df0fffcf3b110c1c3b",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornModelSpec {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub mode: String,
    pub weights_sha256: String,
    pub context_tokens: u64,
    pub max_output_tokens: u64,
    pub default_temperature: String,
    pub hardware: String,
    pub huggingface_url: Option<String>,
    pub text_only: bool,
    pub supports_tools: bool,
    pub supports_streaming: bool,
    pub supports_prefix_cache: bool,
}

/// Known published Blackthorn models from `docs.arcium.com/blackthorn/models`
/// and `arcium-hq/blackthorn-transparency`.
pub fn known_blackthorn_models() -> Vec<BlackthornModelSpec> {
    vec![
        BlackthornModelSpec {
            id: BLACKTHORN_DEFAULT_CVM_MODEL.into(),
            display_name: "DeepSeek V4.1 Flash 1214 (CVM · TDX + Blackwell B300)".into(),
            mode: "cvm".into(),
            weights_sha256: "pinned-in-rtmr3-weights-manifest".into(),
            context_tokens: BLACKTHORN_CVM_MAX_CONTEXT_TOKENS,
            max_output_tokens: 65_536,
            default_temperature: "provider default (reasoning_effort optional)".into(),
            hardware: "Intel TDX CVM + 8x NVIDIA Blackwell B300 CC GPUs".into(),
            huggingface_url: Some(
                "https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214".into(),
            ),
            text_only: false,
            supports_tools: true,
            supports_streaming: true,
            supports_prefix_cache: true,
        },
        BlackthornModelSpec {
            id: "qwen4-35b-a3b-bllm".into(),
            display_name: "Qwen4-35B-A3B Abliterated (Sealed · GPU-Only MPC)".into(),
            mode: "blackthorn".into(),
            weights_sha256: "3692f52c127d8f4cfc768525f6bb5cba10eebfb20e3e2f75452388b98a3d6243"
                .into(),
            context_tokens: BLACKTHORN_MAX_CONTEXT_TOKENS,
            max_output_tokens: 65_536,
            default_temperature: "0.6 (top_p 0.9, top_k 20)".into(),
            hardware: "NVIDIA H100 NVL / Blackwell CC GPU (No CPU TEE)".into(),
            huggingface_url: Some("https://huggingface.co/arcium-hq/qwen4-35b-a3b-bllm".into()),
            text_only: true,
            supports_tools: true,
            supports_streaming: true,
            supports_prefix_cache: true,
        },
        BlackthornModelSpec {
            id: "qwen3.8-27b-bllm".into(),
            display_name: "Qwen 3.8 27B Abliterated (Sealed · GPU-Only MPC)".into(),
            mode: "blackthorn".into(),
            weights_sha256: "34a1dde68b39bba474caceb334bedb57f2a6fdc8aff61e83096ca06622d12262"
                .into(),
            context_tokens: BLACKTHORN_MAX_CONTEXT_TOKENS,
            max_output_tokens: 4_096,
            default_temperature: "0 (greedy)".into(),
            hardware: "NVIDIA H100 NVL / Blackwell CC GPU (No CPU TEE)".into(),
            huggingface_url: Some("https://huggingface.co/arcium-hq/qwen3.8-27b-bllm".into()),
            text_only: true,
            supports_tools: true,
            supports_streaming: true,
            supports_prefix_cache: true,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BlackthornError {
    #[error("{0}")]
    ProfileBlocked(String),
    #[error("{0}")]
    OfflineBlocked(String),
    #[error("{0}")]
    InvalidConfig(String),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    PolicyParseError(String),
    #[error("{0}")]
    VerificationFailed(String),
    #[error("{0}")]
    NetworkError(String),
    #[error("{0}")]
    IoError(String),
}

impl BlackthornError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ProfileBlocked(_) => "blackthorn_profile_blocked",
            Self::OfflineBlocked(_) => "blackthorn_offline_blocked",
            Self::InvalidConfig(_) => "blackthorn_invalid_config",
            Self::InvalidRequest(_) => "blackthorn_invalid_request",
            Self::PolicyParseError(_) => "blackthorn_policy_parse_error",
            Self::VerificationFailed(_) => "blackthorn_verification_failed",
            Self::NetworkError(_) => "blackthorn_network_error",
            Self::IoError(_) => "blackthorn_io_error",
        }
    }

    pub const fn http_status(&self) -> u16 {
        match self {
            Self::ProfileBlocked(_) | Self::OfflineBlocked(_) => 403,
            Self::InvalidConfig(_) | Self::InvalidRequest(_) => 400,
            Self::PolicyParseError(_) | Self::VerificationFailed(_) => 502,
            Self::NetworkError(_) => 503,
            Self::IoError(_) => 500,
        }
    }
}

pub fn enforce_blackthorn_network_allowed(
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<(), BlackthornError> {
    if offline_session_enforced {
        return Err(BlackthornError::OfflineBlocked(
            "Offline Session is active — Arcium Blackthorn cloud and attestation requests are paused."
                .into(),
        ));
    }
    if profile != SecurityProfile::PrivateCloud {
        return Err(BlackthornError::ProfileBlocked(format!(
            "Arcium Blackthorn is blocked under '{}'. Switch Allowed connections to Cloud allowed in Settings -> General.",
            profile.short_title()
        )));
    }
    Ok(())
}

pub fn validate_blackthorn_port(port: u16) -> Result<u16, BlackthornError> {
    if port < 1024 {
        return Err(BlackthornError::InvalidConfig(
            "Blackthorn local bridge port must be between 1024 and 65535.".into(),
        ));
    }
    Ok(port)
}

pub fn blackthorn_bridge_base_url(port: u16) -> String {
    let safe_port = if port >= 1024 {
        port
    } else {
        BLACKTHORN_DEFAULT_PORT
    };
    format!("http://127.0.0.1:{safe_port}/v1")
}

/// Strictly validates loopback `blackthorn serve` URLs (`127.0.0.1` / `localhost`,
/// HTTP only, no credentials, non-privileged port, pinned OpenAI/Anthropic API paths).
pub fn validate_blackthorn_bridge_url(
    raw_url: &str,
    expected_port: u16,
) -> Result<Url, BlackthornError> {
    let port = validate_blackthorn_port(expected_port)?;
    let parsed = Url::parse(raw_url).map_err(|_| {
        BlackthornError::InvalidConfig("Blackthorn bridge URL is not a valid URL.".into())
    })?;
    let scheme_ok = parsed.scheme() == "http";
    let host_ok = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
    let port_ok = parsed.port() == Some(port);
    let creds_ok = parsed.username().is_empty() && parsed.password().is_none();
    let path_ok = matches!(
        parsed.path(),
        "/v1/models"
            | "/v1/chat/completions"
            | "/v1/responses"
            | "/v1/messages"
            | "/v1/messages/count_tokens"
    );
    if !(scheme_ok && host_ok && port_ok && creds_ok && path_ok) {
        return Err(BlackthornError::InvalidConfig(format!(
            "Blackthorn inference is pinned strictly to loopback http://127.0.0.1:{port}/v1."
        )));
    }
    Ok(parsed)
}

/// Strictly validates Direct CVM API URLs (`https://bt-api.arcium.com/v1/...`, no credentials,
/// no port overrides, pinned OpenAI-compatible + gateway attestation paths).
pub fn validate_blackthorn_direct_cvm_url(raw_url: &str) -> Result<Url, BlackthornError> {
    let parsed = Url::parse(raw_url).map_err(|_| {
        BlackthornError::InvalidConfig("Blackthorn Direct CVM URL is not a valid URL.".into())
    })?;
    let scheme_ok = parsed.scheme() == "https";
    let host_ok = parsed.host_str() == Some(BLACKTHORN_HOST);
    let port_ok = parsed.port().is_none() || parsed.port() == Some(443);
    let creds_ok = parsed.username().is_empty() && parsed.password().is_none();
    let path = parsed.path();
    let path_ok = matches!(
        path,
        "/v1/models"
            | "/v1/chat/completions"
            | "/v1/responses"
            | "/v1/completions"
            | "/v1/gateway/attestation"
    ) || path.starts_with("/v1/models/");
    if !(scheme_ok && host_ok && port_ok && creds_ok && path_ok) {
        return Err(BlackthornError::InvalidConfig(format!(
            "Blackthorn Direct CVM inference is pinned strictly to {BLACKTHORN_DIRECT_CVM_BASE_URL}."
        )));
    }
    Ok(parsed)
}

pub fn validate_blackthorn_url_for_mode(
    raw_url: &str,
    mode: BlackthornConnectionMode,
    expected_port: u16,
) -> Result<Url, BlackthornError> {
    match mode {
        BlackthornConnectionMode::DirectCvm => validate_blackthorn_direct_cvm_url(raw_url),
        BlackthornConnectionMode::LocalBridge => {
            validate_blackthorn_bridge_url(raw_url, expected_port)
        }
    }
}

/// Validates and sanitizes an OpenAI-compatible chat request for Blackthorn.
///
/// Enforces Blackthorn's documented API rules per privacy tier:
/// - Sealed models (`*-bllm`): text-only, `n == 1`, strips `frequency_penalty`,
///   `presence_penalty`, `logprobs`, `top_logprobs`, and requires `LocalBridge`.
/// - CVM models (`deepseek-ai/DeepSeek-V4.1-Flash-1214`, `deepseek-v4.1-flash`):
///   supports images, `logprobs`, `top_logprobs`, penalties, `response_format`, and
///   `reasoning_effort` (`low`, `high`, `max`).
pub fn sanitize_blackthorn_chat_body(body: &mut Value) -> Result<(), BlackthornError> {
    sanitize_blackthorn_chat_body_for_mode(body, BlackthornConnectionMode::LocalBridge)
}

pub fn sanitize_blackthorn_chat_body_for_mode(
    body: &mut Value,
    mode: BlackthornConnectionMode,
) -> Result<(), BlackthornError> {
    let serialized_len = serde_json::to_vec(body).map(|v| v.len()).unwrap_or(0);
    if serialized_len > BLACKTHORN_MAX_REQUEST_BYTES {
        return Err(BlackthornError::InvalidRequest(
            "Blackthorn request body exceeds Cloak's 2 MiB safety limit.".into(),
        ));
    }
    let Some(obj) = body.as_object_mut() else {
        return Err(BlackthornError::InvalidRequest(
            "Blackthorn request body must be a JSON object.".into(),
        ));
    };
    match obj.get("n") {
        None | Some(Value::Null) => {}
        Some(v) if v.as_u64() == Some(1) => {}
        Some(_) => {
            return Err(BlackthornError::InvalidRequest(
                "Arcium Blackthorn only supports n = 1 per completion request.".into(),
            ));
        }
    }
    let missing_or_virtual = obj.get("model").and_then(Value::as_str).is_none_or(|m| {
        let t = m.trim();
        t.is_empty()
            || matches!(
                t,
                "cloak" | "cloak/cloak" | "cloak-local" | "cloak/cloak-local"
            )
    });
    if missing_or_virtual {
        obj.insert("model".into(), json!(mode.default_model_id()));
    }
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(mode.default_model_id())
        .trim()
        .to_string();
    let sealed_model = is_blackthorn_sealed_model(&model);
    if mode == BlackthornConnectionMode::DirectCvm && sealed_model {
        return Err(BlackthornError::InvalidRequest(format!(
            "Model '{model}' runs in Sealed GPU+MPC mode and requires the local Blackthorn CLI \
             bridge. Switch to Local CLI Bridge in Cloud AI -> Blackthorn or choose a CVM model \
             such as {BLACKTHORN_DEFAULT_CVM_MODEL}."
        )));
    }
    if sealed_model {
        if let Some(messages) = obj.get("messages").and_then(Value::as_array) {
            for msg in messages {
                if let Some(parts) = msg.get("content").and_then(Value::as_array) {
                    for part in parts {
                        let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
                        if matches!(kind, "image_url" | "input_image" | "image" | "input_audio") {
                            return Err(BlackthornError::InvalidRequest(
                                "Sealed Arcium Blackthorn models are text-only. Switch to CVM mode \
                                 (DeepSeek V4.1 Flash) for image inputs."
                                    .into(),
                            ));
                        }
                    }
                }
            }
        }
        for unsupported in [
            "frequency_penalty",
            "presence_penalty",
            "logprobs",
            "top_logprobs",
        ] {
            obj.remove(unsupported);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornConfig {
    #[serde(default)]
    pub connection_mode: BlackthornConnectionMode,
    pub bridge_port: u16,
    pub attestation_host: String,
    pub selected_model_id: String,
    pub via_tor_attestation: bool,
    pub require_verified_attestation: bool,
    pub daily_spend_cap_micro_usd: u64,
    pub per_request_cap_micro_usd: u64,
}

impl Default for BlackthornConfig {
    fn default() -> Self {
        Self {
            connection_mode: BlackthornConnectionMode::DirectCvm,
            bridge_port: BLACKTHORN_DEFAULT_PORT,
            attestation_host: BLACKTHORN_HOST.into(),
            selected_model_id: BLACKTHORN_DEFAULT_CVM_MODEL.into(),
            via_tor_attestation: false,
            require_verified_attestation: true,
            daily_spend_cap_micro_usd: 10_000_000,
            per_request_cap_micro_usd: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornReceiptRecord {
    pub id: String,
    pub timestamp: String,
    pub model: String,
    pub prompt_tokens: u64,
    pub cached_prompt_tokens: u64,
    pub completion_tokens: u64,
    pub estimated_micro_usd: u64,
    pub policy_sha256: Option<String>,
    pub weights_sha256: Option<String>,
    pub gpu_hardware: String,
    pub mpc_party_count: usize,
    pub verified: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BlackthornSpendLedger {
    /// Durable UTC date (`YYYY-MM-DD`) -> total settled spend in micro-USD.
    /// Kept independent of clearable receipt presentation lists.
    pub settled_by_day_micro_usd: BTreeMap<String, u64>,
    pub total_requests: u64,
    pub total_cached_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornSpendSummary {
    pub utc_day: String,
    pub settled_today_micro_usd: u64,
    pub daily_cap_micro_usd: u64,
    pub remaining_today_micro_usd: Option<u64>,
    pub total_requests: u64,
    pub total_cached_tokens: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BlackthornPersistedState {
    pub revision: u64,
    pub config: BlackthornConfig,
    pub last_attestation: Option<BlackthornAttestationBundle>,
    pub last_cvm_attestation: Option<BlackthornGatewayAttestationSummary>,
    pub last_cvm_models: Vec<String>,
    pub last_bridge_models: Vec<String>,
    pub last_bridge_checked_at: Option<String>,
    pub spend_ledger: BlackthornSpendLedger,
    pub receipts: Vec<BlackthornReceiptRecord>,
}

pub fn blackthorn_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("blackthorn.json")
}

pub fn has_stored_blackthorn_api_key(data_dir: &Path) -> bool {
    let path = data_dir.join("credentials.enc");
    reject_symlink_path(&path).is_ok()
        && path.is_file()
        && EncryptedCredentialStore::open(path, SecretStore::new(data_dir))
            .is_ok_and(|store| store.provider_api_key("blackthorn").is_some())
}

/// Strictly side-effect-free read of persisted Blackthorn state.
/// Preserves existing Sealed local-bridge users whose older `blackthorn.json` predates
/// `connectionMode` while defaulting new installs to `DirectCvm`.
pub fn load_blackthorn_state(data_dir: &Path) -> BlackthornPersistedState {
    let path = blackthorn_state_path(data_dir);
    let Ok(bytes) = fs::read(&path) else {
        return BlackthornPersistedState::default();
    };
    let legacy_has_mode = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.pointer("/config/connectionMode").cloned())
        .is_some();
    let mut state: BlackthornPersistedState = serde_json::from_slice(&bytes).unwrap_or_default();
    if !legacy_has_mode
        && is_blackthorn_sealed_model(&state.config.selected_model_id)
        && (state.last_bridge_checked_at.is_some() || !state.last_bridge_models.is_empty())
    {
        state.config.connection_mode = BlackthornConnectionMode::LocalBridge;
    }
    state
}

pub fn save_blackthorn_state(
    data_dir: &Path,
    state: &BlackthornPersistedState,
) -> Result<(), BlackthornError> {
    make_owner_only_dir(data_dir).map_err(|e| BlackthornError::IoError(e.to_string()))?;
    let path = blackthorn_state_path(data_dir);
    let bytes =
        serde_json::to_vec_pretty(state).map_err(|e| BlackthornError::IoError(e.to_string()))?;
    write_owner_only_atomically(&path, &bytes).map_err(|e| BlackthornError::IoError(e.to_string()))
}

fn state_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Field-scoped atomic state mutation that bumps `revision` against live disk state.
pub fn mutate_blackthorn_state<F>(
    data_dir: &Path,
    mutator: F,
) -> Result<BlackthornPersistedState, BlackthornError>
where
    F: FnOnce(&mut BlackthornPersistedState) -> Result<(), BlackthornError>,
{
    let _guard = state_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut live = load_blackthorn_state(data_dir);
    mutator(&mut live)?;
    live.revision = live.revision.saturating_add(1);
    save_blackthorn_state(data_dir, &live)?;
    Ok(live)
}

/// Applies a Blackthorn connection-mode switch to `st`, updating the default model when switching
/// away from a mode-incompatible model. Returns `true` if a managed local bridge should be stopped.
pub fn apply_blackthorn_connection_mode(
    st: &mut BlackthornPersistedState,
    mode: BlackthornConnectionMode,
    explicit_model: bool,
) -> bool {
    if st.config.connection_mode == mode {
        return false;
    }
    st.config.connection_mode = mode;
    if !explicit_model
        && ((mode == BlackthornConnectionMode::DirectCvm
            && is_blackthorn_sealed_model(&st.config.selected_model_id))
            || (mode == BlackthornConnectionMode::LocalBridge
                && st.config.selected_model_id.trim().is_empty()))
    {
        st.config.selected_model_id = mode.default_model_id().to_string();
    }
    mode == BlackthornConnectionMode::DirectCvm
}

/// Persists a verified Direct CVM gateway attestation + live CVM model list atomically.
pub fn record_blackthorn_cvm_probe(
    data_dir: &Path,
    summary: BlackthornGatewayAttestationSummary,
) -> Result<BlackthornPersistedState, BlackthornError> {
    mutate_blackthorn_state(data_dir, |st| {
        st.last_cvm_models.clone_from(&summary.cvm_models);
        st.last_cvm_attestation = Some(summary);
        Ok(())
    })
}

/// Clears UI receipt history WITHOUT touching durable spend accounting (`spend_ledger`).
pub fn clear_blackthorn_receipts_preserving_spend(
    data_dir: &Path,
) -> Result<BlackthornPersistedState, BlackthornError> {
    mutate_blackthorn_state(data_dir, |st| {
        st.receipts.clear();
        Ok(())
    })
}

/// Records a completed Blackthorn inference receipt and updates durable daily spend accounting.
pub fn record_blackthorn_receipt(
    data_dir: &Path,
    receipt: BlackthornReceiptRecord,
    now: DateTime<Utc>,
) -> Result<BlackthornPersistedState, BlackthornError> {
    let day = now.format("%Y-%m-%d").to_string();
    mutate_blackthorn_state(data_dir, |st| {
        let entry = st
            .spend_ledger
            .settled_by_day_micro_usd
            .entry(day)
            .or_insert(0);
        *entry = entry.saturating_add(receipt.estimated_micro_usd);
        st.spend_ledger.total_requests = st.spend_ledger.total_requests.saturating_add(1);
        st.spend_ledger.total_cached_tokens = st
            .spend_ledger
            .total_cached_tokens
            .saturating_add(receipt.cached_prompt_tokens);
        st.receipts.insert(0, receipt);
        if st.receipts.len() > BLACKTHORN_MAX_RECEIPTS {
            st.receipts.truncate(BLACKTHORN_MAX_RECEIPTS);
        }
        Ok(())
    })
}

/// Side-effect-free summary of durable daily spend vs cap.
pub fn blackthorn_active_spend_summary(
    state: &BlackthornPersistedState,
    now: DateTime<Utc>,
) -> BlackthornSpendSummary {
    let utc_day = now.format("%Y-%m-%d").to_string();
    let settled = state
        .spend_ledger
        .settled_by_day_micro_usd
        .get(&utc_day)
        .copied()
        .unwrap_or(0);
    let cap = state.config.daily_spend_cap_micro_usd;
    let rem = (cap > 0).then(|| cap.saturating_sub(settled));
    BlackthornSpendSummary {
        utc_day,
        settled_today_micro_usd: settled,
        daily_cap_micro_usd: cap,
        remaining_today_micro_usd: rem,
        total_requests: state.spend_ledger.total_requests,
        total_cached_tokens: state.spend_ledger.total_cached_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_loopback_bridge_urls_and_rejects_external_or_privileged_ports() {
        assert!(validate_blackthorn_bridge_url("http://127.0.0.1:8000/v1/models", 8000).is_ok());
        assert!(
            validate_blackthorn_bridge_url("http://localhost:8000/v1/chat/completions", 8000)
                .is_ok()
        );
        assert!(validate_blackthorn_bridge_url("http://127.0.0.1:8123/v1/responses", 8123).is_ok());
        for bad in [
            "https://bt-api.arcium.com/v1/chat/completions",
            "http://127.0.0.1:8001/v1/models",
            "http://127.0.0.1:80/v1/models",
            "http://user:pass@127.0.0.1:8000/v1/models",
            "https://127.0.0.1:8000/v1/models",
            "http://127.0.0.1:8000/v1/admin",
        ] {
            assert!(
                validate_blackthorn_bridge_url(bad, 8000).is_err(),
                "must reject {bad}"
            );
        }
    }

    #[test]
    fn sanitizes_unsupported_params_and_blocks_images_or_multi_choice() {
        let mut ok_body = json!({
            "model": "qwen4-35b-a3b-bllm",
            "messages": [{"role": "user", "content": "hello"}],
            "frequency_penalty": 0.5,
            "presence_penalty": 0.2,
            "logprobs": true,
            "top_logprobs": 3,
            "temperature": 0.2
        });
        sanitize_blackthorn_chat_body(&mut ok_body).unwrap();
        assert!(ok_body.get("frequency_penalty").is_none());
        assert!(ok_body.get("presence_penalty").is_none());
        assert!(ok_body.get("logprobs").is_none());
        assert_eq!(ok_body["temperature"], json!(0.2));

        let mut bad_n = json!({"model": "qwen4-35b-a3b-bllm", "n": 2, "messages": []});
        assert!(sanitize_blackthorn_chat_body(&mut bad_n).is_err());

        let mut bad_img = json!({
            "model": "qwen4-35b-a3b-bllm",
            "messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]
        });
        assert!(sanitize_blackthorn_chat_body(&mut bad_img).is_err());
    }

    #[test]
    fn clearing_receipts_preserves_durable_daily_spend_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let receipt = BlackthornReceiptRecord {
            id: "bt-1".into(),
            timestamp: now.to_rfc3339(),
            model: BLACKTHORN_DEFAULT_MODEL.into(),
            prompt_tokens: 1_200,
            cached_prompt_tokens: 900,
            completion_tokens: 180,
            estimated_micro_usd: 45_000,
            policy_sha256: Some("538eff8b".into()),
            weights_sha256: Some("3692f52c".into()),
            gpu_hardware: "NVIDIA H100 NVL".into(),
            mpc_party_count: 3,
            verified: true,
        };
        let after = record_blackthorn_receipt(dir.path(), receipt, now).unwrap();
        assert_eq!(after.receipts.len(), 1);
        assert_eq!(
            blackthorn_active_spend_summary(&after, now).settled_today_micro_usd,
            45_000
        );
        let cleared = clear_blackthorn_receipts_preserving_spend(dir.path()).unwrap();
        assert!(cleared.receipts.is_empty());
        assert_eq!(
            blackthorn_active_spend_summary(&cleared, now).settled_today_micro_usd,
            45_000
        );
        assert_eq!(cleared.spend_ledger.total_cached_tokens, 900);
    }

    #[test]
    fn enforces_local_only_anon_cloud_and_offline_session_blocks() {
        assert!(enforce_blackthorn_network_allowed(SecurityProfile::LocalOnly, false).is_err());
        assert!(enforce_blackthorn_network_allowed(SecurityProfile::AnonCloud, false).is_err());
        assert!(enforce_blackthorn_network_allowed(SecurityProfile::PrivateCloud, true).is_err());
        assert!(enforce_blackthorn_network_allowed(SecurityProfile::PrivateCloud, false).is_ok());
    }
}
