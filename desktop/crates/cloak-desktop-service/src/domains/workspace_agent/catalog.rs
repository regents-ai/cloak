//! Schema-driven Cloak Route & Model Catalog (`PRD §3.2, §4.2, §7.3`) covering built-in Local,
//! External Loopback Server, Antseed local P2P buyer, and all Cloud routes.
//!
//! Resolves canonical provider metadata (`auth_type`, `required_profile`, `tor_support`, `base_url`)
//! from `cloak_core::ProviderRegistry::bundled()` by stable `route_id` (never positional index).

use cloak_core::app_platform::read_bounded_json;
use cloak_core::models::{CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, load_curated_catalog};
use cloak_core::pearl::{
    PearlConnectionProfile, PearlModelRecord, PearlPersistedState, pearl_state_path,
};
use cloak_core::provider_registry::{ProviderDefinition, ProviderRegistry, TorSupportPolicy};
use cloak_core::security_profile::SecurityProfile;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Clone, Default)]
pub struct PearlPickerCatalog {
    pub has_api_key: bool,
    pub profile: Option<std::sync::Arc<PearlConnectionProfile>>,
    pub models: Option<std::sync::Arc<[PearlModelRecord]>>,
}

impl crate::DesktopService {
    /// Cloud and Chat use the same endpoint and transport, even before the first catalog save.
    pub fn pearl_state_readonly(&self) -> std::io::Result<PearlPersistedState> {
        let path = pearl_state_path(&self.data_dir());
        if let Some(saved) = read_bounded_json(&path, 4 * 1024 * 1024)? {
            return Ok(saved);
        }
        let seed = self.door_route_settings();
        let mut initial = PearlPersistedState::default();
        initial.profile.residency = seed.pearl_residency;
        initial.profile.custom_base_url = seed.pearl_custom_base_url;
        initial.profile.via_tor = seed.pearl_tor;
        Ok(initial)
    }

    pub fn pearl_picker_catalog(&self) -> PearlPickerCatalog {
        let Ok(state) = self.pearl_state_readonly() else {
            return PearlPickerCatalog::default();
        };
        let has_api_key =
            super::runtime::with_readonly_credential_stores(&self.data_dir(), None, |store| {
                store
                    .provider_api_key("pearl")
                    .filter(|key| !key.trim().is_empty())
                    .map(|_| ())
            })
            .is_ok_and(|key| key.is_some());
        let models = state
            .cached_catalog
            .filter(|cat| !cat.models.is_empty())
            .map(|mut cat| {
                let sel = state.profile.selected_model_id.as_deref();
                cat.models.sort_by_key(|m| sel != Some(m.id.as_str()));
                cat.models.truncate(24);
                cat.models.into()
            });
        PearlPickerCatalog {
            has_api_key,
            profile: Some(state.profile.into()),
            models,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveProviderModel {
    pub id: String,
    pub display_name: String,
    pub context_window: Option<u64>,
    pub input_usd_per_mtok: Option<String>,
    pub output_usd_per_mtok: Option<String>,
    pub tools: Option<bool>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteModelDef {
    pub id: &'static str,
    pub display_name: &'static str,
    pub context_k: u32,
    pub input_micro_usd_per_1k: u64,
    pub output_micro_usd_per_1k: u64,
    pub supports_tools: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteCatalogDef {
    pub route_id: &'static str,
    pub provider_group: &'static str,
    pub display_name: &'static str,
    pub privacy_label: &'static str,
    pub destination_host: &'static str,
    pub retention_summary: &'static str,
    pub required_profile: SecurityProfile,
    pub is_cloud: bool,
    pub is_external_loopback: bool,
    pub requires_tor: bool,
    pub supports_tools: bool,
    pub privacy_tags: &'static [&'static str],
    pub models: &'static [RouteModelDef],
}

/// Looks up canonical bundled provider metadata from `cloak-core` by stable `route_id`.
pub fn provider_definition(route_id: &str) -> Option<&'static ProviderDefinition> {
    ProviderRegistry::bundled().get(route_id)
}

impl RouteCatalogDef {
    pub fn effective_required_profile(&self) -> SecurityProfile {
        provider_definition(self.route_id)
            .map(|p| p.required_profile)
            .unwrap_or(self.required_profile)
    }

    pub fn blocks_tor(&self) -> bool {
        provider_definition(self.route_id)
            .is_some_and(|p| p.tor_support == TorSupportPolicy::BlockedByProvider)
    }

    pub fn is_allowed(&self, profile: SecurityProfile, offline: bool) -> bool {
        if offline && (self.is_cloud || self.is_external_loopback) {
            return false;
        }
        match (profile, self.effective_required_profile()) {
            (SecurityProfile::LocalOnly, SecurityProfile::LocalOnly) => true,
            (SecurityProfile::LocalOnly, _) => false,
            (SecurityProfile::AnonCloud, SecurityProfile::PrivateCloud) => false,
            _ => true,
        }
    }
}

/// Live built-in / imported local model surfaced in Chat's model picker and default selection.
/// Backed directly by `cloak_core::models::load_curated_catalog(None)`,
/// `scan_all_installed_models(&models_dir, None)`, `imported_local_models`, and
/// `ManagedLlamaRuntime::status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPickerModel {
    pub model_id: String,
    pub manifest_name: String,
    pub display_name: String,
    pub engine: String,
    pub total_bytes: u64,
    pub context_tokens: u32,
    pub installed: bool,
    pub runnable_on_host: bool,
    pub running: bool,
    pub imported: bool,
}

/// Returns whether a local model is tool-capable for Nanocode / Agent runs on `llama_build`
/// (`None` assumes Cloak's bundled `llama.cpp b13595` runtime, which includes PR `#35283` so
/// Muse Glimmer 1.5 30B is tool-capable on `>= b13580`).
pub fn local_model_supports_tools(model_id: &str, llama_build: Option<u32>) -> bool {
    crate::domains::frontier_local_models::supports_tool_calling(model_id, llama_build)
}

impl LocalPickerModel {
    /// Returns whether this local picker entry is runnable on this host and tool-capable for
    /// Nanocode (exposing Muse Glimmer 1.5 30B on `llama.cpp >= b13580`, satisfied by `b13595`).
    pub fn supports_nanocode_tools(&self, llama_build: Option<u32>) -> bool {
        self.runnable_on_host
            && local_model_supports_tools(&self.model_id, llama_build)
            && local_model_supports_tools(&self.manifest_name, llama_build)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingModelRecommendation {
    pub model_id: String,
    pub display_name: String,
    pub quant_label: String,
    pub size_bytes: u64,
    pub available_disk_bytes: Option<u64>,
    pub download_url: String,
    pub sha256_prefix: String,
    pub alternative_models: Vec<String>,
    pub offline_blocked_reason: &'static str,
}

const RECOMMENDED_CURATED_IDS: &[&str] =
    &["qwen3-4b", "smollm2-360m-instruct", "qwen4-35b-a3b-ud-q3"];

/// Cached embedded curated model catalog (`load_curated_catalog(None)` parses static manifests,
/// so parsing once per process eliminates repeated JSON parsing on UI/service calls).
pub(crate) fn curated_catalog() -> &'static [CatalogModelSpec] {
    static CATALOG: OnceLock<Vec<CatalogModelSpec>> = OnceLock::new();
    CATALOG.get_or_init(|| load_curated_catalog(None).unwrap_or_default())
}

fn find_spec<'a>(catalog: &'a [CatalogModelSpec], id: &str) -> Option<&'a CatalogModelSpec> {
    catalog.iter().find(|m| m.id == id || m.manifest_name == id)
}

impl MissingModelRecommendation {
    pub fn tested_default(available_disk_bytes: Option<u64>) -> Self {
        const OFFLINE_MSG: &str = concat!(
            "Offline mode is active — downloads are blocked. ",
            "Import a local GGUF or MLX folder from disk instead."
        );
        let catalog = curated_catalog();
        let (qwen3_4b, smol) = (
            find_spec(catalog, "qwen3-4b"),
            find_spec(catalog, "smollm2-360m-instruct"),
        );
        let small_disk = available_disk_bytes
            .zip(qwen3_4b)
            .is_some_and(|(free, model)| free < model.total_bytes);
        let primary = if small_disk {
            smol.or(qwen3_4b)
        } else {
            qwen3_4b.or(smol)
        }
        .or_else(|| catalog.iter().find(|m| m.is_gguf))
        .or_else(|| catalog.first());

        let Some(spec) = primary else {
            return Self {
                model_id: "qwen3-4b".into(),
                display_name: "Qwen3 4B".into(),
                quant_label: "GGUF · llama.cpp".into(),
                size_bytes: 2_497_280_256,
                available_disk_bytes,
                download_url: format!(
                    "{DEFAULT_HUGGINGFACE_BASE_URL}/Qwen/Qwen3-4B-GGUF/resolve/\
                     bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf"
                ),
                sha256_prefix: "sha256:7485fe6f...verified".into(),
                alternative_models: vec![
                    "SmolLM2 360M Instruct (smollm2-360m-instruct)".into(),
                    "Qwen4 35B-A3B (Vision · MoE) (qwen4-35b-a3b-ud-q3)".into(),
                ],
                offline_blocked_reason: OFFLINE_MSG,
            };
        };

        let weights = spec
            .files
            .iter()
            .find(|f| f.is_weights_gguf())
            .or_else(|| spec.files.first());
        let (download_url, sha256_prefix) = match weights {
            Some(f) => (
                f.download_url(DEFAULT_HUGGINGFACE_BASE_URL),
                format!("sha256:{}...verified", &f.sha256[..8.min(f.sha256.len())]),
            ),
            None => (
                format!(
                    "{DEFAULT_HUGGINGFACE_BASE_URL}/{}/tree/{}",
                    spec.repo, spec.revision
                ),
                "Pinned SHA-256 verified".into(),
            ),
        };
        let prefix = if spec.is_gguf { "GGUF · " } else { "" };
        Self {
            model_id: spec.id.clone(),
            display_name: spec.display_name.clone(),
            quant_label: format!("{prefix}{} · Pinned SHA-256", spec.engine),
            size_bytes: spec.total_bytes,
            available_disk_bytes,
            download_url,
            sha256_prefix,
            alternative_models: RECOMMENDED_CURATED_IDS
                .iter()
                .filter(|&&cid| cid != spec.id)
                .filter_map(|&cid| find_spec(catalog, cid))
                .map(|alt| format!("{} ({})", alt.display_name, alt.id))
                .collect(),
            offline_blocked_reason: OFFLINE_MSG,
        }
    }
}

const fn route_model(
    id: &'static str,
    display_name: &'static str,
    context_k: u32,
    input_micro_usd_per_1k: u64,
    output_micro_usd_per_1k: u64,
    supports_tools: bool,
) -> RouteModelDef {
    RouteModelDef {
        id,
        display_name,
        context_k,
        input_micro_usd_per_1k,
        output_micro_usd_per_1k,
        supports_tools,
    }
}

const fn base_route(
    (route_id, provider_group, display_name): (&'static str, &'static str, &'static str),
    (privacy_label, destination_host, retention_summary): (
        &'static str,
        &'static str,
        &'static str,
    ),
    privacy_tags: &'static [&'static str],
    models: &'static [RouteModelDef],
) -> RouteCatalogDef {
    RouteCatalogDef {
        route_id,
        provider_group,
        display_name,
        privacy_label,
        destination_host,
        retention_summary,
        required_profile: SecurityProfile::PrivateCloud,
        is_cloud: true,
        is_external_loopback: false,
        requires_tor: false,
        supports_tools: true,
        privacy_tags,
        models,
    }
}

/// Declarative route catalog builder preserving exact `RouteCatalogDef` values while eliminating
/// repetitive multi-line struct boilerplate across 23 routes.
macro_rules! route_catalog {
    ($(
        $id:literal / $group:literal => $name:literal | $priv:literal | $host:literal
            | $ret:literal
            | [$($tag:literal),* $(,)?]
            $(| { $($ov_field:ident: $ov_val:expr),* $(,)? })?
            | [$(($mid:literal, $mname:literal, $ctx:expr, $in_u:expr, $out_u:expr $(, tools: $mtools:expr)?)),* $(,)?];
    )*) => {
        pub const ROUTE_CATALOG: &[RouteCatalogDef] = &[$(
            RouteCatalogDef {
                $($($ov_field: $ov_val,)*)?
                ..base_route(
                    ($id, $group, $name),
                    ($priv, $host, $ret),
                    &[$($tag),*],
                    &[$(route_catalog!(@model $mid, $mname, $ctx, $in_u, $out_u $(, $mtools)?)),*],
                )
            },
        )*];
    };
    (@model $id:literal, $name:literal, $ctx:expr, $in_u:expr, $out_u:expr) => {
        route_model($id, $name, $ctx, $in_u, $out_u, true)
    };
    (@model $id:literal, $name:literal, $ctx:expr, $in_u:expr, $out_u:expr, $tools:expr) => {
        route_model($id, $name, $ctx, $in_u, $out_u, $tools)
    };
}

route_catalog! {
    // Built-in local models are projected live on `WorkspaceAgentSnapshot.local_models`.
    "local" / "Local" => "On this device (Built-in)" | "On this device"
        | "This computer (built-in engine)"
        | "Nothing leaves your computer."
        | ["On this device"]
        | { required_profile: SecurityProfile::LocalOnly, is_cloud: false }
        | [];
    "external_local" / "Local" => "External Local Server (127.0.0.1)" | "Loopback server"
        | "http://127.0.0.1 (external server — may forward)"
        | "Controlled by your external loopback server (Ollama / LM Studio / vLLM)."
        | ["Loopback"]
        | { required_profile: SecurityProfile::LocalOnly, is_cloud: false, is_external_loopback: true }
        | [("local", "Server default", 0, 0, 0)];
    "zkapi" / "Anonymous Cloud" => "zkAPI (Tor)" | "Anonymous cloud"
        | "zkapi.regents.sh (via Tor)"
        | "One-time tickets over Tor. Retention varies by model host."
        | ["Anon Net"]
        | { required_profile: SecurityProfile::AnonCloud, requires_tor: true }
        | [("zkapi:qwen3-235b", "Qwen3 235B (zkAPI)", 128, 450, 1_800)];
    "blackthorn" / "Private Cloud" => "Arcium Blackthorn" | "Encrypted to the GPU"
        | "http://127.0.0.1:8000/v1"
        | "The local bridge encrypts prompts for the GPU at bt-api.arcium.com. Arcium tracks usage by account."
        | ["E2EE", "Attested"]
        | { is_external_loopback: true }
        | [
            ("blackthorn:qwen4-35b-a3b-bllm", "Qwen4-35B-A3B Abliterated (Blackthorn GPU-CC)", 262, 400, 1_200),
        ];
    // Round fractional microdollars up for the picker's per-1k estimates.
    "gray" / "Private Cloud" => "MegaETH Gray.ai" | "Routed gateway" | "api.gray.ai"
        | "Model hosts can read prompts and set their own retention terms. Cloak records receipt IDs without verifying them."
        | ["Standard"]
        | [
            ("gray:deepseek/deepseek-v4.1-flash", "DeepSeek V4.1 Flash (Gray.ai)", 131, 174, 693),
            ("gray:anthropic/claude-sonnet-5.5", "Claude Sonnet 5.5 (Gray.ai)", 1_000, 588, 2_940),
            ("gray:anthropic/claude-opus-5.5", "Claude Opus 5.5 (Gray.ai)", 1_000, 1_187, 5_933),
            ("gray:openai/gpt-6.3-astra", "GPT-6.3 Astra (Gray.ai)", 400, 1_500, 6_000),
        ];
    "near" / "Private Cloud" => "NEAR AI (TEE · E2EE v4)" | "Hardware TEE · E2EE"
        | "cloud-api.near.ai"
        | "Whole-body E2EE v4 to attested Intel TDX/GPU enclave; ZDR contract."
        | ["E2EE", "Attested", "ZDR"]
        | [
            ("near:deepseek-v3.1", "DeepSeek V3.1 (NEAR TEE)", 128, 400, 1_250),
            ("near:glm-5.3-flash", "GLM 5.3 Flash (NEAR TEE)", 128, 200, 600),
        ];
    "venice" / "Private Cloud" => "Venice (Private ZDR)" | "Private ZDR" | "api.venice.ai"
        | "Contractual zero retention; Venice proxy sees plaintext over TLS."
        | ["ZDR"]
        | [("venice:llama-3.3-70b", "Llama 3.3 70B (Venice Private)", 128, 350, 1_100)];
    "phala" / "Private Cloud" => "Phala (Verified TEE)" | "Verified TEE · ZDR"
        | "inference.phala.com"
        | "Gateway hardware verified locally + signed receipts; ZDR requested."
        | ["Attested", "ZDR"]
        | [("phala:deepseek-v3.2", "DeepSeek V3.2 (Phala TEE)", 128, 350, 1_100)];
    "pearl" / "Private Cloud" => "Pearl Inference Platform" | "Prepaid Cloud (US/EU)"
        | "inference.pearlresearch.ai"
        | "Prepaid USD balance; supports strict Enterprise EU host pinning."
        | ["Standard"]
        | [("pearl:qwen3-coder-480b", "Qwen3 Coder 480B (Pearl)", 128, 450, 1_500)];
    "malibu" / "Private Cloud" => "Malibu (Apple Silicon Pool)" | "Apple Silicon Pool"
        | "api.malibu.tech"
        | "Serving hosts read plaintext; free allowances depend on account entitlement and live model availability."
        | ["Standard"]
        | [("malibu:glm-5.3-flash-uncensored", "GLM 5.3 Flash Uncensored (Malibu)", 128, 0, 0)];
    "antseed" / "Private Cloud" => "Antseed (P2P Buyer)" | "Antseed Colony & P2P (127.0.0.1:8377)"
        | "http://127.0.0.1:8377/v1"
        | "Local Antseed buyer proxy for Colony & peer inference; Privacy Shield masks secrets before peers read plaintext."
        | ["Standard", "Loopback"]
        | { is_external_loopback: true }
        | [("antseed:qwen3-32b", "Antseed P2P Peer (127.0.0.1:8377)", 128, 0, 0)];
    "surplus" / "Private Cloud" => "Surplus (:zdr x402)" | "Zero Retention"
        | "api.surplusintelligence.ai"
        | "Strict /zdr route with x-si-require: data.zdr."
        | ["ZDR"]
        | [("surplus:claude-sonnet-4.5:zdr", "Claude Sonnet 4.5 (:zdr)", 200, 3_000, 15_000)];
    "tempo" / "Private Cloud" => "Boundless (Tempo MPP)" | "Accountless Wallet"
        | "api.boundless.computer"
        | "Accountless pay-per-prompt in USDC.e; supports 1-hour custom caps and Nanocode tool loops."
        | ["ZDR on eligible models"]
        | [("tempo:qwen3-235b", "Qwen3 235B (Boundless Tempo)", 128, 450, 1_800)];
    "boundless_x402" / "Private Cloud" => "Boundless (Base x402)" | "Exact Base USDC"
        | "api.inference.boundless.network"
        | "Exact EIP-3009 Base USDC quotes with custom 1-hour caps and Nanocode function tools."
        | ["ZDR on eligible models"]
        | [
            ("boundless_x402:deepseek/deepseek-v4-flash-0731", "DeepSeek V4 Flash (Boundless Base)", 131, 180, 720),
            ("boundless_x402:qwen/qwen3-235b-a22b", "Qwen3 235B A22B (Boundless Base)", 131, 450, 1_800),
        ];
    "boundless_key" / "Private Cloud" => "Boundless (API key)" | "Prepaid Credits"
        | "api.inference.boundless.network"
        | "Prepaid Boundless API key credits over Direct HTTPS or Tor; supports streaming and Nanocode tools."
        | ["ZDR on eligible models"]
        | [
            ("boundless_key:deepseek/deepseek-v4-flash-0731", "DeepSeek V4 Flash (Boundless API)", 131, 180, 720),
            ("boundless_key:qwen/qwen3-235b-a22b", "Qwen3 235B A22B (Boundless API)", 131, 450, 1_800),
        ];
    "prime_inference" / "Private Cloud" => "Prime Inference" | "Standard Cloud"
        | "api.pinference.ai"
        | "Prime Hosted / Prime Gateway; Cloak local spend cap enforced."
        | ["Standard"]
        | [("prime_inference:qwen/qwen3-235b-a22b", "Qwen3 235B A22B (Prime Hosted)", 131, 450, 1_800)];
    "openrouter" / "Private Cloud" => "OpenRouter" | "Routed Gateway" | "openrouter.ai"
        | "Supports ZDR pinning (allow_fallbacks: false); check account settings."
        | ["ZDR", "Standard"]
        | [("openrouter:anthropic/claude-sonnet-4.5", "Claude Sonnet 4.5 (OpenRouter)", 200, 3_000, 15_000)];
    "fluence" / "Private Cloud" => "Fluence" | "Zero retention" | "api.fluence.cloud"
        | "Cloak requires zero retention. Fluence and the selected host process the request."
        | ["ZDR"]
        | [
            ("fluence:openai/gpt-oss-120b", "GPT-OSS 120B (Fluence)", 131, 50, 282),
            ("fluence:deepseek/deepseek-v4.1-flash", "DeepSeek V4.1 Flash (Fluence)", 1_048, 79, 313),
            ("fluence:qwen/qwen3.6-35b-a3b", "Qwen 3.6 35B A3B (Fluence)", 262, 100, 597),
            ("fluence:anthropic/claude-sonnet-5.6", "Claude Sonnet 5.6 (Fluence)", 1_000, 2_201, 11_001),
        ];
    "offrouter" / "Private Cloud" => "OffRouter" | "Prepaid API key" | "offrouter.org"
        | "OffRouter can read requests. Privacy varies by model."
        | ["Standard"]
        | [
            ("offrouter:gpt-oss-120b", "GPT-OSS 120B (OffRouter)", 131, 144, 576),
            ("offrouter:deepseek-v4.1-flash", "DeepSeek V4.1 Flash (OffRouter)", 200, 288, 1_152),
            ("offrouter:qwen3.6-35b-a3b", "Qwen 3.6 35B A3B (OffRouter)", 200, 192, 1_220),
            ("offrouter:glm-5.3-flash", "GLM 5.3 Flash (OffRouter)", 200, 144, 480),
            ("offrouter:kimi-k3.1-pro", "Kimi K3.1 Pro (OffRouter)", 200, 1_920, 9_600),
        ];
    "engy" / "Private Cloud" => "Engy (SN53 · Certified ZDR)" | "Certified ZDR" | "api.engy.ai"
        | "Certified ZDR (strict 503 if unavailable) + TOPLOC math proof."
        | ["ZDR"]
        | [("engy:deepseek-ai/DeepSeek-V3", "DeepSeek V3 (Engy SN53)", 131, 300, 900)];
    "deepinfra" / "Private Cloud" => "DeepInfra" | "Direct API" | "api.deepinfra.com"
        | "Direct hosted models document ZDR with third-party exceptions."
        | ["Standard"]
        | [("deepinfra:Qwen/Qwen3-235B-A22B", "Qwen3 235B A22B (DeepInfra)", 131, 250, 950)];
    "akashml" / "Private Cloud" => "AkashML" | "Direct API" | "api.akashml.com"
        | "Transient inputs with up to 30-day error-log retention exception."
        | ["Standard"]
        | [("akashml:meta-llama/Llama-3.3-70B-Instruct", "Llama 3.3 70B (AkashML)", 131, 200, 600)];
    "dolphin" / "Private Cloud" => "Dolphin" | "Lighthouse Pool" | "lighthouse.dphn.ai"
        | "Decentralized GPU pool via Lighthouse; hardware faults fall back to OpenRouter ZDR."
        | ["Standard"]
        | [("dolphin:deepseek-ai/DeepSeek-V4.1-Flash", "DeepSeek V4.1 Flash (Dolphin)", 1_048, 100, 450)];
    "fireworks" / "Private Cloud" => "Fireworks" | "Audited Serverless ZDR" | "api.fireworks.ai"
        | "Default serverless ZDR assessed by Trail of Bits; third-party Nexus models blocked."
        | ["ZDR"]
        | [
            ("fireworks:accounts/fireworks/models/deepseek-v4p1-flash-1017", "DeepSeek V4.1 Flash 1017 (Fireworks)", 262, 300, 1_200),
            ("fireworks:accounts/fireworks/models/kimi-k3p1-pro", "Kimi K3.1 Pro (Fireworks)", 262, 2_000, 10_000),
            ("fireworks:accounts/fireworks/models/glm-5p3", "GLM 5.3 (Fireworks)", 131, 1_400, 4_400),
            ("fireworks:accounts/fireworks/models/glm-5p3-flash", "GLM 5.3 Flash (Fireworks)", 131, 150, 500),
            ("fireworks:accounts/fireworks/models/qwen4-max", "Qwen 4 Max (Fireworks)", 262, 1_500, 4_500),
        ];
    "lutheos" / "Private Cloud" => "Lutheos" | "Normal & Abliterated · ZDR" | "lutheos.com"
        | "Abliterated and standard open-weight models with contract ZDR across GPU partners."
        | ["ZDR", "Normal", "Abliterated"]
        | [
            ("lutheos:deepseek-v4.1-flash-abliterated", "DeepSeek V4.1 Flash 1214 Abliterated (Lutheos)", 1_000, 100, 400),
            ("lutheos:qwen4-35b-abliterated", "Qwen4 35B Abliterated (Lutheos)", 1_000, 45, 150),
            ("lutheos:glm-5.3-abliterated", "GLM 5.3 Abliterated (Lutheos)", 1_000, 900, 1_800),
            ("lutheos:kimi-k3.1-pro-abliterated", "Kimi K3.1 Pro Abliterated (Lutheos)", 1_000, 1_750, 3_500),
            ("lutheos:deepseek-v4.1-flash", "DeepSeek V4.1 Flash 1214 (Lutheos)", 1_000, 80, 320),
            ("lutheos:glm-5.3-flash", "GLM 5.3 Flash (Lutheos)", 1_000, 80, 420),
        ];
    "morph" / "Private Cloud" => "Morph" | "Normal & Abliterated" | "api.morphllm.com"
        | "Fast open-weight coding models plus approval-gated uncensored/abliterated models."
        | ["Standard", "Normal", "Abliterated"]
        | [
            ("morph:morph-dsv41flash-1214", "DeepSeek V4.1 Flash 1214 (Morph)", 1_048, 90, 347),
            ("morph:morph-kimik31", "Kimi K3.1 Pro (Morph)", 1_048, 1_431, 9_318),
            ("morph:morph-glm53-744b", "GLM-5.3 744B (Morph)", 1_048, 1_800, 5_800),
            ("morph:morph-qwen4-35b-a3b", "Qwen4 35B A3B (Morph)", 1_048, 60, 360),
            ("morph:morph-dsv41flash-1214-abliterated", "DeepSeek V4.1 Flash 1214 Uncensored (Morph)", 1_048, 0, 0),
            ("morph:morph-kimik3-abliterated", "Kimi K3.1 Pro Uncensored (Morph)", 1_048, 0, 0),
            ("morph:morph-ergo-abliterated", "Amazon Ergo Uncensored (Morph)", 1_048, 0, 0),
        ];
    "chutes" / "Private Cloud" => "Chutes (SN64)" | "Standard HTTPS" | "llm.chutes.ai"
        | "Standard HTTPS active; gateway sees routing & billing metadata."
        | ["Standard"]
        | [("chutes:deepseek-ai/DeepSeek-R1-TEE", "DeepSeek R1 TEE (Chutes)", 131, 500, 2_000)];
    "orbio_incognito" / "Orbio" => "Orbio Incognito (TEE)" | "Attested TEE · E2EE"
        | "api.orbio.so"
        | "Encrypted to attested enclave; text-only (tools unsupported)."
        | ["E2EE", "Attested", "ZDR"]
        | { supports_tools: false }
        | [("orbio_incognito:phala/deepseek/deepseek-v3.2", "DeepSeek V3.2 (Orbio TEE)", 131, 350, 1_100, tools: false)];
    "orbio_gateway" / "Orbio" => "Orbio Gateway (737 Models)" | "Standard Gateway"
        | "api.orbio.so"
        | "Standard OAuth gateway over TLS; gateway & host see plaintext."
        | ["Standard"]
        | [("orbio_gateway:anthropic/claude-sonnet-4.5", "Claude Sonnet 4.5 (Orbio Gateway)", 200, 3_000, 15_000)];
    "opengradient_private" / "OpenGradient" => "OpenGradient Private (OHTTP)"
        | "Confidential OHTTP" | "chat-api.memchat.io"
        | "OHTTP hides client IP from enclave; upstream commercial host sees plaintext."
        | ["Anon Net"]
        | [("opengradient_private:anthropic/claude-haiku-4-5", "Claude Haiku 4.5 (OG OHTTP)", 200, 1_000, 5_000)];
    "opengradient_verified" / "OpenGradient" => "OpenGradient Verified ($OPG x402)"
        | "Signature Verified · x402" | "ogevmdevnet.opengradient.ai"
        | "Pinned TLS + RSA-PSS verification over Base $OPG x402."
        | ["Standard"]
        | [("opengradient_verified:anthropic/claude-haiku-4-5", "Claude Haiku 4.5 (OG $OPG)", 200, 1_000, 5_000)];
}

/// Resolves a route strictly by stable `route_id` (falling back to `"local"` by ID, never index).
pub fn route_by_id(route_id: &str) -> &'static RouteCatalogDef {
    ROUTE_CATALOG
        .iter()
        .find(|r| r.route_id == route_id)
        .or_else(|| ROUTE_CATALOG.iter().find(|r| r.route_id == "local"))
        .expect("local route present in ROUTE_CATALOG")
}
