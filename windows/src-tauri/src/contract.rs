//! Shared IPC DTOs matching `windows/src/types/cloak.ts` (`camelCase` JSON).
//! Domain logic lives in `cloak_core` / `cloak_door`; this module is the typed wire adapter.

use std::collections::BTreeMap;
use cloak_core::control::Reason;
pub use cloak_core::{
    BridgeAsset, DetectedCodingTool, DoorConnectionCheck, DoorRoute, FirewallLevel, FirewallPreset, FirewallRewriteMode,
    FirewallRulePatch, FirewallSettingsSnapshot, FreeMemory, NeuralPiiStatus, NeuralPiiStatusSnapshot,
    ProjectProfile as ProjectProfileDto, ProjectRoutePreference as ProjectRoutePreferenceDto, ProofFreshness,
    RagCitation as RagCitationDto, RagHit as RagHitDto, RagIndexSize, ResponseEffort, ScrubPreviewResult, SecurityProfile,
    SmartPrivatePreset, VaultExportSummary as VaultExportResultDto, VaultImportSummary as VaultImportResultDto,
    VaultInspectSummary as VaultInspectResultDto, VaultWalletSummary as VaultWalletDto, VenicePays, WireOutcome,
};
use cloak_core::{
    AdapterStatus, AppSpendSummary, BridgeExecutionKind, BridgeTransferRecord, CatalogCategory,
    ChainBalanceRow, ChainBalanceSummary, ChainId,
    CloudCostEstimate, CloudCreditGlance, CloudUsageReceipt, ConnectedAppDto as CoreConnectedAppDto, CrossRailBridgePolicy,
    HyperVPreflightReport, InstalledModelStatus, ModelRole, PaymentNetworkId, RelayBridgeQuote, SpendCostSource,
    SpendFundingKind, SpendPolicy, SpendReceipt, SpendReceiptStatus, SpendSnapshot as CoreSpendSnapshot, StartupCheck,
    SurplusPaymentGuard, SurplusPrivacyLevel, SurplusRouteObjective, SurplusTurnReceipt, TorState, TorStatus, VmState, VmStatus,
};
use cloak_door::RewriteStop;

macro_rules! pub_dtos {
    (@emit $d:tt $( $(#[$m:meta])* struct $n:ident { $($(#[$fm:meta])* $f:ident : $t:ty),* $(,)? } )*) => {
        $( pub_dtos!(@one $d $(#[$m])* struct $n { $($(#[$fm])* $f : $t,)* }); )*
    };
    (@one [$($d:path),+] $(#[$m:meta])* struct $n:ident { $($(#[$fm:meta])* $f:ident : $t:ty,)* }) => {
        #[derive($($d),+)] #[serde(rename_all = "camelCase")] $(#[$m])* pub struct $n { $($(#[$fm])* pub $f: $t,)* }
    };
    (@f $($r:tt)*) => { pub_dtos!(@emit [Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize] $($r)*); };
    (@plain $($r:tt)*) => { pub_dtos!(@emit [Debug, Clone, serde::Serialize, serde::Deserialize] $($r)*); };
    ($($r:tt)*) => { pub_dtos!(@emit [Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize] $($r)*); };
}

fn deserialize_some<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> { T::deserialize(d).map(Some) }
pub fn network_id_to_str(id: PaymentNetworkId) -> &'static str {
    match id { PaymentNetworkId::Ethereum => "ethereum", PaymentNetworkId::Base => "base", PaymentNetworkId::Tempo => "tempo", PaymentNetworkId::Arc => "arc" }
}
pub fn parse_network_id(raw: &str) -> Option<PaymentNetworkId> {
    match raw.trim().to_ascii_lowercase().as_str() { "ethereum" | "eth" => Some(PaymentNetworkId::Ethereum), "base" => Some(PaymentNetworkId::Base), "tempo" => Some(PaymentNetworkId::Tempo), "arc" => Some(PaymentNetworkId::Arc), _ => None }
}
pub fn normalize_bridge_status(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "success" | "completed" | "settled" => "completed", "failure" | "failed" | "refund" | "refunded" => "failed",
        "submitted" | "waiting" | "pending" | "depositing" | "delayed" | "" => "pending", other => other,
    }.into()
}
pub fn takes_response_effort(model: &str) -> bool {
    let name: String = model.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    [
        "inkling", "qwen4", "qwen3", "deepseek-r1", "deepseek-v4",
        "deepseekv4", "daisyrose", "gpt-oss", "glimmer", "nemochonk",
    ]
    .iter()
    .any(|f| name.contains(f))
}

camel_enum!(tagged_copy "state" pub enum DoorStateDto { Closed, Open { port: u16 }, Refused { refusal: DoorRefusalDto } });
camel_enum!(tagged_copy "kind" pub enum DoorRefusalDto { PortTaken { port: u16 }, Address });
camel_enum!(pub enum ChatRole { User, Assistant });
camel_enum!(#[derive(Default)] pub enum ChatAttachmentKind { #[default] Text, Pdf, Document, Image, Audio, Video });
camel_enum!(tagged "kind" pub enum TurnWording { AsWritten, Original, Reworded { text: String } });
camel_enum!(pub enum ChatTurnFailure { NotSent, MayHaveSent });
camel_enum!(pub enum TripwireDecision { Block, ScrubAndSend, RerouteLocal });
camel_enum!(pub enum RewordingModelState { Installed, NotInstalled, Downloading });
camel_enum!(pub enum RewordStopReason { TooLong, TimedOut, Refused, Cancelled, Stopped });
camel_enum!(pub enum ModelFix { Download, Repair });
camel_enum!(tagged "outcome" pub enum RewordOutcomeDto { Reworded { texts: Vec<String> }, Stopped { reason: RewordStopReason, title: String, detail: String } });
camel_enum!(tagged "state" pub enum NearSignatureDto { ModelVerified(NearSignedDto), GatewayVerified(NearSignedDto), Unavailable { completion: Option<String> }, InvalidBlocked, UnavailableBlocked });
camel_enum!(tagged "state" pub enum ChatTurnReviewDto {
    Ready { request: Box<SentRequestDto>, earlier: Vec<ReviewMessageDto>, fingerprint: String, #[serde(default, skip_serializing_if = "Option::is_none")] cost_estimate: Option<Box<CloudCostEstimate>>, #[serde(default, skip_serializing_if = "Option::is_none")] degraded_privacy_reason: Option<String> },
    Blocked { reason: String, #[serde(default)] neural_pii_blocked: bool },
});

pub_dtos! {
    struct SecretBackingDto { backing_label: String, degraded_fallback: bool, #[serde(default, skip_serializing_if = "Option::is_none")] warning: Option<String> }
    struct SpendPolicyDto { enabled: bool, #[serde(alias = "dailyLimitMicroUSD")] daily_limit_micro_usd: u64, #[serde(alias = "monthlyLimitMicroUSD")] monthly_limit_micro_usd: Option<u64>, #[serde(alias = "perCallLimitMicroUSD")] per_call_limit_micro_usd: u64, allowed_networks: Vec<String> }
    struct SpendReceiptDto {
        id: String, timestamp: String, service: String, provider: String, network: String, asset: String, funding_kind: String, cost_source: String,
        leaves_this_pc: String, authorized_max_micro_usd: u64, actual_charge_micro_usd: Option<u64>, diem_credits_micro_usd: Option<u64>,
        usd_credits_micro_usd: Option<u64>, rail_label: String, usage_detail_summary: Option<String>, status: String,
    }
    struct CloudSpendExportResultDto { file_name: String, entry_count: usize, format: String }
    struct SpendSnapshot {
        #[serde(alias = "spentTodayMicroUSD")] spent_today_micro_usd: u64, #[serde(alias = "reservedMicroUSD")] reserved_micro_usd: u64,
        #[serde(alias = "spentThisMonthMicroUSD")] spent_this_month_micro_usd: u64, #[serde(alias = "reservedThisMonthMicroUSD")] reserved_this_month_micro_usd: u64,
        corrupt_ledger_reason: Option<String>, quarantined_file: Option<String>, recent_receipts: Vec<SpendReceiptDto>,
    }
    struct ProjectProfileInputDto {
        #[serde(default)] id: Option<String>, name: String, #[serde(default)] approved_folders: Vec<String>, #[serde(default)] private_terms: String,
        #[serde(default)] route: ProjectRoutePreferenceDto, #[serde(default)] door_model_override: String, #[serde(default)] local_notes: String,
    }
    struct AppStateSnapshot {
        security_profile: SecurityProfile, firewall_level: FirewallLevel, firewall_snapshot: FirewallSettingsSnapshot, firewall_custom_highlights: Vec<String>,
        door_port: u16, door: DoorStateDto, door_paused: bool, default_route: DoorRoute, default_model: String, local_server_url: Option<String>,
        door_model: String, smart_auto_failover: bool, chat_models: BTreeMap<DoorRoute, String>, private_words: String, local_voice_auto_speak: bool,
        local_use_downloaded_voice: bool, neural_pii: bool, response_effort: ResponseEffort, welcomed: bool, completed_coding_agent_quickstart: bool,
        venice_all_tiers: bool, venice_pays: VenicePays, proof_freshness: ProofFreshness, free_memory: FreeMemory, quick_bar_shortcut: Option<String>,
        quick_bar_refusal: Option<String>, check_updates_automatically: bool, update_available: Option<String>, unfiltered_local: bool,
        project_profiles: Vec<ProjectProfileDto>, active_project_id: Option<String>, near_share_traces: bool, local_use_memory: bool,
        local_sync_hermes_memory: bool, local_share_machine_info: bool, wallet_terms_accepted: bool, wallet_terms_accepted_at: Option<String>,
        anon_funds_terms_accepted: bool, anon_funds_terms_accepted_at: Option<String>, spend_snapshot: SpendSnapshot, spend_policy: SpendPolicyDto,
        platform: String, auto_withdraw_before_expiry: bool, surplus_privacy_level: SurplusPrivacyLevel, surplus_require_zdr: bool,
        surplus_trusted_only: bool, surplus_route_objective: SurplusRouteObjective, surplus_min_discount_pct: Option<u8>, surplus_provider_pin: Option<String>,
        #[serde(rename = "surplusMaxTurnMicroUSD", alias = "surplusMaxTurnMicroUsd")] surplus_max_turn_micro_usd: u64,
        surplus_prefer_permit2_upto: bool, surplus_uncertain_payment: Option<SurplusPaymentGuard>, venice_uncertain_top_up: Option<cloak_core::VeniceTopUpGuard>,
        local_use_ai_profile: bool, tray_credit_glance: Option<CloudCreditGlance>,
        prime_tor: bool, prime_team_id: Option<String>, prime_show_gateway_models: bool,
        openrouter_require_zdr: bool, openrouter_allowed_hosts: Vec<String>, openrouter_attribution: bool,
        malibu_attribution: bool,
        engy_require_zdr: bool, engy_allowed_regions: Vec<String>, engy_request_toploc: bool,
        chutes_e2ee_enabled: bool, offline_session_enforced: bool, paranoid_mode_enabled: bool, orbio_tor: bool,
        pearl_residency: String, pearl_store_prompts: String, pearl_tor: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] config_load_error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] quarantined_config_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] secret_backing: Option<SecretBackingDto>,
        #[serde(default)] credentials_locked: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] credentials_locked_reason: Option<String>,
    }
    struct ConnectedAppDto {
        id: String, name: String, key_prefix: String, route: Option<DoorRoute>, effective_route: DoorRoute, #[serde(default)] route_blocked: bool, local_only: bool, model_override: Option<String>,
        allowed_alternatives: Vec<DoorRoute>, paused: bool, pinned: bool, spent_today_micro_usd: u64, reserved_today_micro_usd: u64,
        spent_this_month_micro_usd: u64, reserved_this_month_micro_usd: u64, daily_limit_micro_usd: Option<u64>, monthly_limit_micro_usd: Option<u64>,
        per_request_limit_micro_usd: Option<u64>, #[serde(default)] project_id: Option<String>, created_at: String,
        #[serde(default)] requests: u64, #[serde(default, skip_serializing_if = "Option::is_none")] last_used: Option<String>,
    }
    struct DetectedCodingToolStatusDto {
        #[serde(flatten)] tool: DetectedCodingTool, #[serde(default, skip_serializing_if = "Option::is_none")] linked_app_id: Option<String>,
        #[serde(default)] context_mcp_wired: bool, #[serde(default)] supports_context_mcp: bool,
    }
    struct AppRulesDto {
        local_only: Option<bool>, route: Option<DoorRoute>, model_override: String, allowed_alternatives: Vec<DoorRoute>,
        daily_limit_micro_usd: Option<u64>, monthly_limit_micro_usd: Option<u64>, per_request_limit_micro_usd: Option<u64>,
        #[serde(default)] project_id: Option<String>, paused: bool,
    }
    struct CreatedAppResponse { app: ConnectedAppDto, one_time_api_key: String }
    struct ActivityEntryDto {
        id: String, timestamp: String, app_name: String, route: DoorRoute, model: String, status: String, secrets_blocked: u32, entities_masked: u32,
        secret_kinds: Vec<String>, cost_micro_usd: u64, summary: String, destination_host: String, privacy_mode: String,
        signature_status: Option<String>, redacted_wire_preview: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] prompt_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] completion_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] cached_prompt_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] cache_write_tokens: Option<u64>,
    }
    struct ChatAttachment {
        name: String, #[serde(default)] text: String, #[serde(default)] truncated: bool, #[serde(default)] kind: ChatAttachmentKind,
        #[serde(default)] detail: Option<String>, #[serde(default)] image_data_base64: Option<String>, #[serde(default)] image_mime_type: Option<String>,
        #[serde(default)] video_data_uri: Option<String>,
    }
    struct ChatHistoryMessage { role: ChatRole, content: String, reworded: Option<String>, attachments: Vec<ChatAttachment> }
    struct ChatTurnRequest {
        turn_id: uuid::Uuid, chat_id: String, route: DoorRoute, model: String, prompt: String, wording: TurnWording, history: Vec<ChatHistoryMessage>,
        attachments: Vec<ChatAttachment>, #[serde(default)] allow_scrub_and_send: bool, #[serde(default)] allow_degraded_neural: bool,
        use_rag: bool, #[serde(default)] continued: bool, #[serde(default)] reviewed: Option<String>, #[serde(default)] pays: Option<VenicePays>,
        #[serde(default)] local_server_url: Option<String>, #[serde(default)] omit_local_context: bool,
    }
    struct ReviewMessageDto { role: ChatRole, content: String }
    struct NearSignedDto { completion: String, algorithm: String, signer_key: String, request_hash: String, response_hash: String }
    struct SentRequestDto {
        turn_id: String, sent_at: String, route: DoorRoute, model: String, destination: String, via_tor: bool, message: String, rewritten_locally: bool,
        masked_count: u32, masked_kinds: Vec<String>, secrets_scrubbed: u32, secret_kinds: Vec<String>, earlier_messages: u32, note_files: Vec<String>,
        spending_method: String, spending_detail: String,
    }
    struct TripwirePromptEvent { id: String, app_name: String, destination: String, secret_kinds: Vec<String>, can_reroute_local: bool, timeout_seconds: u32 }
    struct DiscoveredLocalServerDto { kind: String, base_url: String, models: Vec<String>, effort_models: Vec<String>, active: bool, #[serde(default)] execution_locality: String, #[serde(default)] locality_note: String, #[serde(default)] target_evidence: Vec<cloak_door::TargetEvidence> }
    struct RagFolderDto { id: String, path: String, name: String, file_count: usize, chunk_count: usize, tag_count: usize, wikilink_count: usize, last_indexed_at: Option<String>, watching: bool }
    struct ProviderCredentialsStatusDto { has_near_key: bool, has_venice_key: bool, has_surplus_key: bool, configured_providers: Vec<String>, provider_key_meta: BTreeMap<String, cloak_core::ProviderKeyMetadata>, near_sidecar_available: bool, near_sidecar_path: Option<String>, sender_sidecar_available: bool, tor_socks_available: bool, tor_socks_addr: Option<String>, active_local_server_url: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] secret_backing: Option<SecretBackingDto>, #[serde(default)] credentials_locked: bool, #[serde(default, skip_serializing_if = "Option::is_none")] credentials_locked_reason: Option<String> }
    struct SmartPrivateSuggestionDto { preset: SmartPrivatePreset, route: DoorRoute, ready: bool }
    #[derive(Default)] struct NearAttestationResultDto { ok: bool, model: String, model_servers: usize, gpus: usize, model_key_fingerprint: Option<String>, gateway_tls_sha256: Option<String>, tls_protocol: Option<String>, tls_key_exchange: Option<String>, hybrid_pqc: bool, summary: String }
    struct PhalaCheckResultDto { ok: bool, summary: String, proof: Option<cloak_door::PhalaProof> }
    struct VeniceConnectionCheckDto { ok: bool, model_count: usize, sample_models: Vec<String>, via_tor: bool, latency_ms: u64, summary: String }
    struct UnifiedActivityEntryDto { id: String, timestamp: String, source: String, actor: String, status: String, title: String, detail: String, #[serde(default, skip_serializing_if = "Option::is_none")] cost_text: Option<String> }
    struct CloudActivityExportDto { filename: String, mime_type: String, content: String }
    struct ChainBalanceRowDto { #[serde(flatten)] row: ChainBalanceRow, address: Option<String>, #[serde(default)] unavailable: bool, #[serde(default, skip_serializing_if = "Option::is_none")] error: Option<String> }
    struct ChainBalanceSummaryDto { total_formatted_usd: String, total_eth_text: Option<String>, is_eth_only: bool, is_low_balance: bool, exceeds_beta_guidance: bool, #[serde(default)] has_unavailable_chains: bool, chains: Vec<ChainBalanceRowDto> }
    struct BridgeQuoteRequestDto { origin: BridgeAsset, destination: BridgeAsset, amount_text: String, #[serde(default)] custom_recipient: Option<String> }
    struct BridgeExecuteRequestDto { request_id: String, #[serde(flatten)] quote: BridgeQuoteRequestDto }
    struct BridgeQuoteDto { request_id: String, origin: BridgeAsset, destination: BridgeAsset, amount_in_formatted: String, amount_in_symbol: String, amount_out_formatted: String, amount_out_symbol: String, fee_usd: String, eta_seconds: u64, gasless_permit: bool, deposit_address: String, privacy_notice: String, circle_note: Option<String> }
    struct BridgeTransferRecordDto { request_id: String, origin: BridgeAsset, destination: BridgeAsset, amount_in_formatted: String, amount_in_symbol: String, amount_out_formatted: String, amount_out_symbol: String, fee_usd: String, status: String, tx_hash: Option<String>, summary: String, created_at: String, updated_at: String }
    struct RewordingModelDto { id: String, name: String, state: RewordingModelState, total_bytes: u64, downloaded_bytes: u64, needs_memory_gb: u64, fits: bool, blocked: Option<String>, can_reword: bool }
    struct ShredKvCacheOutcomeDto { shredded_count: usize, status: cloak_core::EncryptedKvCacheStatus }
    struct ManagedLlamaStatusDto { running: bool, model_id: Option<String>, model_name: Option<String>, base_url: Option<String>, gpu_backend: String, has_vision_mmproj: bool, summary: String, stop: Option<ModelStopDto> }
    struct ModelStopDto { model_id: String, title: String, remedy: String, fix: ModelFix }
    struct HyperVPreflightCheckItemDto { id: String, label: String, ok: bool, detail: String }
    struct HyperVPreflightDto { ready: bool, os_supported: bool, os_version: String, vm_compute_available: bool, compute_core_dll_found: bool, guest_kernel_found: bool, guest_initrd_found: bool, payment_disk_found: bool, tor_binary_found: bool, nicless_guaranteed: bool, #[serde(default)] zkapi_supported: bool, remediation_powershell: Option<String>, summary: String, checks: Vec<HyperVPreflightCheckItemDto> }
    struct StopDto { title: String, remedy: String, start_again: bool }
    struct Phase3RuntimeStatusDto { tor_state: String, tor_bootstrap_percent: u8, tor_summary: String, tor_socks_addr: Option<String>, tor_binary_path: Option<String>, cover_traffic_locked_on: bool, cover_target_count: usize, hyperv_preflight: HyperVPreflightDto, vm_state: String, vm_summary: String, zkapi_ready: bool, #[serde(default)] zkapi_supported: bool, tor_stop: Option<StopDto>, vm_stop: Option<StopDto>, vm_last_check: Option<StartupCheck> }
}

pub_dtos!(@plain
    #[derive(Default)] struct SpendPolicyPatch {
        enabled: Option<bool>, #[serde(alias = "dailyLimitMicroUSD")] daily_limit_micro_usd: Option<u64>,
        #[serde(alias = "monthlyLimitMicroUSD")] monthly_limit_micro_usd: Option<u64>, clear_monthly_limit: Option<bool>,
        #[serde(alias = "perCallLimitMicroUSD")] per_call_limit_micro_usd: Option<u64>, allowed_networks: Option<Vec<String>>,
    }
    #[derive(Default)] struct AppSettingsPatch {
        door_paused: Option<bool>, local_voice_auto_speak: Option<bool>, local_use_downloaded_voice: Option<bool>, response_effort: Option<ResponseEffort>,
        free_memory: Option<FreeMemory>, unfiltered_local: Option<bool>, door_model: Option<String>, venice_all_tiers: Option<bool>,
        venice_pays: Option<VenicePays>, proof_freshness: Option<ProofFreshness>, welcomed: Option<bool>, completed_coding_agent_quickstart: Option<bool>,
        #[serde(default, deserialize_with = "deserialize_some")] quick_bar_shortcut: Option<Option<String>>,
        check_updates_automatically: Option<bool>, smart_private_preset: Option<SmartPrivatePreset>, auto_withdraw_before_expiry: Option<bool>,
        local_use_memory: Option<bool>, local_sync_hermes_memory: Option<bool>, local_share_machine_info: Option<bool>, local_use_ai_profile: Option<bool>,
        accept_wallet_terms: Option<bool>, accept_anon_funds_terms: Option<bool>, clear_venice_uncertain_top_up: Option<bool>,
        clear_surplus_uncertain_payment: Option<bool>, surplus_privacy_level: Option<SurplusPrivacyLevel>, surplus_require_zdr: Option<bool>,
        surplus_trusted_only: Option<bool>, surplus_route_objective: Option<SurplusRouteObjective>,
        #[serde(default, deserialize_with = "deserialize_some")] surplus_min_discount_pct: Option<Option<u8>>,
        #[serde(default, deserialize_with = "deserialize_some")] surplus_provider_pin: Option<Option<String>>,
        #[serde(rename = "surplusMaxTurnMicroUSD", alias = "surplusMaxTurnMicroUsd")] surplus_max_turn_micro_usd: Option<u64>,
        surplus_prefer_permit2_upto: Option<bool>,
        prime_tor: Option<bool>,
        #[serde(default, deserialize_with = "deserialize_some")] prime_team_id: Option<Option<String>>,
        prime_show_gateway_models: Option<bool>,
        openrouter_require_zdr: Option<bool>, openrouter_allowed_hosts: Option<Vec<String>>,
        openrouter_attribution: Option<bool>,
        malibu_attribution: Option<bool>,
        engy_require_zdr: Option<bool>,
        engy_allowed_regions: Option<Vec<String>>, engy_request_toploc: Option<bool>,
        chutes_e2ee_enabled: Option<bool>, offline_session_enforced: Option<bool>, orbio_tor: Option<bool>,
        pearl_tor: Option<bool>,
    }
);

pub_dtos!(@f
    struct ChatTurnResponse {
        id: String, route: DoorRoute, model: String, reply: String, blocked: bool, block_reason: Option<String>, failure: Option<ChatTurnFailure>,
        stopped: bool, secrets_detected: u32, secret_kinds: Vec<String>, entities_masked: u32, cost_micro_usd: u64, tokens: Option<cloak_door::Tokens>,
        restored_count: u32, near_signature: Option<NearSignatureDto>, sent_request: Option<SentRequestDto>, guarantees: Vec<String>, timestamp: String,
        #[serde(skip_serializing_if = "Option::is_none")] citations: Option<Vec<RagCitationDto>>,
        #[serde(skip_serializing_if = "Option::is_none")] attestation_summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] surplus_receipt: Option<SurplusTurnReceipt>,
        #[serde(default, skip_serializing_if = "Option::is_none")] usage_receipt: Option<CloudUsageReceipt>,
        #[serde(default)] neural_pii_blocked: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] degraded_privacy_reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] phala_receipt: Option<cloak_door::PhalaReceipt>,
        #[serde(default, skip_serializing_if = "Option::is_none")] phala_proof: Option<cloak_door::PhalaProof>,
    }
    struct UnfilteredAdapterDto { id: String, repo: String, total_bytes: u64, downloaded_bytes: u64, installed: bool }
    struct GgufModelStatusDto {
        id: String, name: String, role: String, #[serde(default)] catalog_category: String, #[serde(default)] engine: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] external_runtime_note: Option<String>,
        quant: String, repo: String, filename: String, download_gb: f64, working_memory_gb: f64,
        needs_memory_gb: u64, tested_context: String, capabilities: Vec<String>, has_vision_mmproj: bool, recommended: bool, installed: bool,
        downloaded_bytes: u64, total_bytes: u64, #[serde(default)] has_partials: bool, local_path: Option<String>, sha256_prefix: Option<String>, unfiltered: Option<UnfilteredAdapterDto>,
        #[serde(default)] gguf_capabilities: Vec<String>, #[serde(default)] pinned: bool, #[serde(default)] hardware_recommended: bool, #[serde(default)] is_user_override: bool,
    }
    struct GgufCatalogSnapshotDto {
        gpu_backend: String, models_dir: String, llama_server_available: bool, llama_server_path: Option<String>, memory_gb: Option<u64>,
        #[serde(default)] free_disk_bytes: Option<u64>, #[serde(default)] active_downloads: Vec<String>, models: Vec<GgufModelStatusDto>,
    }
    struct LocalModelsEnhancedDto { catalog: GgufCatalogSnapshotDto, recommended_model_ids: Vec<String>, pinned_model_ids: Vec<String>, user_overrides: cloak_core::UserModelOverridesReport, kv_cache: cloak_core::EncryptedKvCacheStatus, memory_governor: cloak_core::MemoryGovernorSnapshot }
    struct ModelDownloadProgressEvent { model_id: String, file_name: String, downloaded_bytes: u64, total_bytes: u64, percent: f64, phase: String, message: String }
);

#[derive(Debug, Clone, Default)]
pub struct ChainWalletAddresses { pub arc: Option<String>, pub base: Option<String>, pub tempo: Option<String>, pub ethereum: Option<String> }
impl ChatHistoryMessage { pub fn sent(&self) -> &str { self.reworded.as_deref().unwrap_or(&self.content) } }

impl Default for ChatTurnResponse {
    fn default() -> Self {
        Self {
            id: String::new(), route: DoorRoute::Local, model: String::new(), reply: String::new(), blocked: false, block_reason: None, failure: None,
            stopped: false, secrets_detected: 0, secret_kinds: Vec::new(), entities_masked: 0, cost_micro_usd: 0, tokens: None, restored_count: 0,
            near_signature: None, sent_request: None, guarantees: Vec::new(), timestamp: String::new(), citations: None, attestation_summary: None,
            surplus_receipt: None, usage_receipt: None, neural_pii_blocked: false, degraded_privacy_reason: None, phala_receipt: None, phala_proof: None,
        }
    }
}

impl From<&SpendPolicy> for SpendPolicyDto {
    fn from(p: &SpendPolicy) -> Self {
        let mut allowed_networks: Vec<String> = p.allowed_networks.iter().map(|n| network_id_to_str(*n).into()).collect();
        allowed_networks.sort();
        Self { enabled: p.enabled, daily_limit_micro_usd: p.daily_limit_micro_usd, monthly_limit_micro_usd: p.monthly_limit_micro_usd, per_call_limit_micro_usd: p.per_call_limit_micro_usd, allowed_networks }
    }
}
impl From<&SpendReceipt> for SpendReceiptDto {
    fn from(r: &SpendReceipt) -> Self {
        let status = match r.status { SpendReceiptStatus::Reserved => "reserved", SpendReceiptStatus::Settled => "settled", SpendReceiptStatus::Ambiguous => "ambiguous", SpendReceiptStatus::Released => "released", SpendReceiptStatus::Failed => "failed" };
        let funding_kind = match r.effective_funding_kind() { SpendFundingKind::WalletPayment => "walletPayment", SpendFundingKind::AccountCredit => "accountCredit" };
        let cost_source = match r.cost_source { Some(SpendCostSource::Reported) => "reported", Some(SpendCostSource::Estimated) => "estimated", Some(SpendCostSource::Unknown) => "unknown", None if r.status == SpendReceiptStatus::Ambiguous => "unknown", None => "estimated" };
        Self {
            id: r.id.to_string(), timestamp: r.timestamp.to_rfc3339(), service: r.service.clone(), provider: r.provider.clone(),
            network: r.network.map(network_id_to_str).unwrap_or("account").into(), asset: r.asset.clone(), funding_kind: funding_kind.into(),
            cost_source: cost_source.into(), leaves_this_pc: r.leaves_this_device.clone(), authorized_max_micro_usd: r.authorized_max_micro_usd,
            actual_charge_micro_usd: r.actual_charge_micro_usd, diem_credits_micro_usd: r.diem_credits_micro_usd, usd_credits_micro_usd: r.usd_credits_micro_usd,
            rail_label: r.rail_label(), usage_detail_summary: r.usage_detail_summary(), status: status.into(),
        }
    }
}
impl From<&CoreSpendSnapshot> for SpendSnapshot {
    fn from(s: &CoreSpendSnapshot) -> Self {
        Self {
            spent_today_micro_usd: s.spent_today_micro_usd, reserved_micro_usd: s.reserved_micro_usd,
            spent_this_month_micro_usd: s.spent_this_month_micro_usd, reserved_this_month_micro_usd: s.reserved_this_month_micro_usd,
            corrupt_ledger_reason: s.corruption.as_ref().map(|c| c.reason.clone()), quarantined_file: s.corruption.as_ref().and_then(|c| c.quarantined_file.clone()),
            recent_receipts: s.recent_receipts.iter().rev().take(25).map(SpendReceiptDto::from).collect(),
        }
    }
}
impl From<cloak_core::SecretBackingStatus> for SecretBackingDto {
    fn from(s: cloak_core::SecretBackingStatus) -> Self { Self { backing_label: s.label, degraded_fallback: s.degraded_fallback, warning: s.warning } }
}
impl ConnectedAppDto {
    pub fn from_core(app: &CoreConnectedAppDto, key_prefix: String, default_route: DoorRoute, profile: SecurityProfile, smart_auto_failover: bool, spend: AppSpendSummary) -> Self {
        let (p, cand) = (&app.policy, app.policy.route.unwrap_or(default_route));
        let (effective_route, route_blocked) = if p.local_only { (DoorRoute::Local, false) }
            else if matches!(cand, DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey) { (cand, true) }
            else if profile.allows_route(cand) { (cand, false) }
            else if let Some(&alt) = p.allowed_alternatives.iter()
                .find(|&&r| !matches!(r, DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey) && profile.allows_route(r)) { (alt, false) }
            else if smart_auto_failover && cand.is_cloud() && profile.allows_route(DoorRoute::Zkapi) { (DoorRoute::Zkapi, false) }
            else { (cand, true) };
        Self {
            id: app.id.to_string(), name: app.name.clone(), key_prefix, route: p.route, effective_route, route_blocked,
            local_only: p.local_only, model_override: p.model_override.clone(), allowed_alternatives: p.allowed_alternatives.clone(),
            paused: p.is_paused, pinned: p.pinned_to_menu_bar, spent_today_micro_usd: spend.spent_today_micro_usd,
            reserved_today_micro_usd: spend.reserved_micro_usd, spent_this_month_micro_usd: spend.spent_this_month_micro_usd,
            reserved_this_month_micro_usd: spend.reserved_this_month_micro_usd, daily_limit_micro_usd: p.daily_limit_micro_usd,
            monthly_limit_micro_usd: p.monthly_limit_micro_usd, per_request_limit_micro_usd: p.per_request_limit_micro_usd,
            project_id: p.project_id.map(|id| id.to_string()), created_at: app.added_at.to_rfc3339(),
            requests: app.requests, last_used: app.last_used.map(|t| t.to_rfc3339()),
        }
    }
}
impl From<cloak_core::ActivityEntryDto> for ActivityEntryDto {
    fn from(e: cloak_core::ActivityEntryDto) -> Self {
        let (route, name) = (e.route, e.route.display_name());
        let status = match e.stage.as_str() { "blocked" => "blocked", "answered" if e.shielded_count > 0 => "scrubbed", "answered" => "allowed", other => other };
        let redacted_wire_preview = if !e.blocked_secret_kinds.is_empty() { format!("Blocked before sending to {name}. Found {}. Nothing was sent.", e.blocked_secret_kinds.join(", ")) }
            else if e.error_code.is_some() { format!("{name} didn't answer ({} ms).", e.duration_ms) }
            else { format!("Answered by {name} in {} ms. Cloak replaced {} personal details and restored {}. Prompts are never saved.", e.duration_ms, e.shielded_count, e.restored_count) };
        Self {
            id: e.id.to_string(), timestamp: e.timestamp.to_rfc3339(), app_name: e.app_name, route, model: e.model.unwrap_or_else(|| "default".into()),
            status: status.into(), secrets_blocked: e.blocked_secret_kinds.len() as u32, entities_masked: e.shielded_count as u32,
            secret_kinds: e.blocked_secret_kinds, cost_micro_usd: 0, summary: e.summary, destination_host: route.destination_host().into(),
            privacy_mode: format!("Through Cloak · {name}"), signature_status: None, redacted_wire_preview,
            prompt_tokens: e.prompt_tokens, completion_tokens: e.completion_tokens,
            cached_prompt_tokens: e.cached_prompt_tokens, cache_write_tokens: e.cache_write_tokens,
        }
    }
}
impl NearSignatureDto {
    pub fn title(&self) -> &'static str {
        match self { Self::ModelVerified(_) => "Model signature verified", Self::GatewayVerified(_) => "Gateway signature verified", Self::Unavailable { .. } => "Signature unavailable", Self::InvalidBlocked => "Invalid signature · reply blocked", Self::UnavailableBlocked => "Signature unavailable · reply blocked" }
    }
}
impl From<cloak_door::NearResponseSignature> for NearSignatureDto {
    fn from(sig: cloak_door::NearResponseSignature) -> Self {
        match sig {
            cloak_door::NearResponseSignature::Verified { kind, chat_id, signing_algo, signing_address, request_hash, response_hash } => {
                let s = NearSignedDto { completion: chat_id, algorithm: signing_algo, signer_key: signing_address, request_hash, response_hash };
                match kind { cloak_door::NearSigner::ModelServer => Self::ModelVerified(s), cloak_door::NearSigner::Gateway => Self::GatewayVerified(s) }
            }
            cloak_door::NearResponseSignature::Unavailable { chat_id, .. } => Self::Unavailable { completion: chat_id },
        }
    }
}
impl From<cloak_door::NearSignatureBlock> for NearSignatureDto {
    fn from(b: cloak_door::NearSignatureBlock) -> Self { match b { cloak_door::NearSignatureBlock::Invalid => Self::InvalidBlocked, cloak_door::NearSignatureBlock::RequiredButUnavailable => Self::UnavailableBlocked } }
}
impl RagFolderDto {
    pub fn from_core(s: cloak_core::RagFolderSummary, watching: bool) -> Self {
        Self { id: s.id, path: s.path, name: s.name, file_count: s.file_count, chunk_count: s.chunk_count, tag_count: s.tag_count, wikilink_count: s.wikilink_count, last_indexed_at: (!s.last_indexed_at.is_empty()).then_some(s.last_indexed_at), watching }
    }
}
impl ChainBalanceSummaryDto {
    pub fn from_core(s: ChainBalanceSummary, addrs: &ChainWalletAddresses) -> Self {
        let chains = s.chains.into_iter().map(|row| ChainBalanceRowDto {
            address: match row.id { ChainId::Arc => &addrs.arc, ChainId::Base => &addrs.base, ChainId::Tempo => &addrs.tempo, ChainId::Ethereum => &addrs.ethereum }.clone(),
            row, unavailable: false, error: None,
        }).collect();
        Self { total_formatted_usd: s.total_formatted_usd, total_eth_text: s.total_eth_text, is_eth_only: s.is_eth_only, is_low_balance: s.is_low_balance, exceeds_beta_guidance: s.exceeds_beta_guidance, has_unavailable_chains: false, chains }
    }
    pub fn mark_unavailable(&mut self, id: ChainId, err: String) {
        if let Some(c) = self.chains.iter_mut().find(|c| c.row.id == id) { c.unavailable = true; c.error = Some(err); self.has_unavailable_chains = true; }
    }
}
impl BridgeQuoteDto {
    pub fn from_core(origin: BridgeAsset, destination: BridgeAsset, q: &RelayBridgeQuote) -> Self {
        Self {
            request_id: q.request_id.clone(), origin, destination, amount_in_formatted: q.amount_in_formatted.clone(), amount_in_symbol: q.amount_in_symbol.clone(),
            amount_out_formatted: q.amount_out_formatted.clone(), amount_out_symbol: q.amount_out_symbol.clone(), fee_usd: format!("${:.2}", q.total_fee_usd()),
            eta_seconds: q.time_estimate_seconds, gasless_permit: matches!(q.execution_kind, BridgeExecutionKind::BaseEip3009Permit),
            deposit_address: q.deposit_address.clone().or_else(|| q.base_permit.as_ref().map(|p| p.to.clone())).unwrap_or_default(),
            privacy_notice: CrossRailBridgePolicy::privacy_notice(origin, destination), circle_note: CrossRailBridgePolicy::circle_alternative_note(origin, destination),
        }
    }
}
impl BridgeTransferRecordDto {
    pub fn from_core(r: &BridgeTransferRecord, cached_fee_usd: Option<String>) -> Self {
        let (status, mode) = (normalize_bridge_status(&r.status), if r.gasless_permit { "gasless EIP-3009 permit" } else { "Relay deposit" });
        let summary = format!("{} {} ({}) → {} {} ({}) via {mode} · {status}", r.amount_in_formatted, r.amount_in_symbol, r.origin.chain_name(), r.amount_out_formatted, r.amount_out_symbol, r.destination.chain_name());
        Self {
            request_id: r.request_id.clone(), origin: r.origin, destination: r.destination, amount_in_formatted: r.amount_in_formatted.clone(),
            amount_in_symbol: r.amount_in_symbol.clone(), amount_out_formatted: r.amount_out_formatted.clone(), amount_out_symbol: r.amount_out_symbol.clone(),
            fee_usd: cached_fee_usd.unwrap_or_else(|| "—".into()), status, tx_hash: r.destination_tx_hash.clone().or_else(|| r.origin_tx_hash.clone()),
            summary, created_at: r.created_at.to_rfc3339(), updated_at: r.updated_at.to_rfc3339(),
        }
    }
}
impl From<&AdapterStatus> for UnfilteredAdapterDto {
    fn from(s: &AdapterStatus) -> Self { Self { id: s.spec.id.clone(), repo: s.spec.repo.clone(), total_bytes: s.spec.file.size, downloaded_bytes: s.downloaded_bytes, installed: s.installed } }
}
impl From<Result<Vec<String>, RewriteStop>> for RewordOutcomeDto {
    fn from(outcome: Result<Vec<String>, RewriteStop>) -> Self {
        match outcome {
            Ok(texts) => Self::Reworded { texts },
            Err(s) => Self::Stopped {
                reason: match s { RewriteStop::TooLong(_) => RewordStopReason::TooLong, RewriteStop::TimedOut => RewordStopReason::TimedOut, RewriteStop::Refused => RewordStopReason::Refused, RewriteStop::Cancelled => RewordStopReason::Cancelled, RewriteStop::Stopped => RewordStopReason::Stopped },
                title: s.to_string(), detail: s.next(),
            },
        }
    }
}
impl From<&InstalledModelStatus> for GgufModelStatusDto {
    fn from(status: &InstalledModelStatus) -> Self {
        let spec = &status.spec;
        let role = match spec.role { ModelRole::Everyday => "everyday", ModelRole::FastSmall => "fastSmall", ModelRole::CodingTools => "codingTools", ModelRole::MoreModels => "specialist" };
        let catalog_category = match spec.catalog_category {
            CatalogCategory::FastDecisions => "fastDecisions",
            CatalogCategory::EverydayAgentic => "everydayAgentic",
            CatalogCategory::SmarterSlower => "smarterSlower",
            CatalogCategory::Scientific => "scientific",
            CatalogCategory::UncensoredAbliterated => "uncensoredAbliterated",
        };
        let primary = spec.files.iter().find(|f| f.is_weights_gguf()).or_else(|| spec.files.first());
        let mut capabilities = Vec::new();
        if spec.has_mmproj { capabilities.push("Photos".into()); }
        match spec.id.as_str() {
            "nvidia-nemotron-3.5-decision-8b-nvfp4" => capabilities.extend(["Decision".into(), "NVFP4".into(), "/v1/systemone".into()]),
            "smollm2-360m-instruct" => capabilities.push("Text chat".into()),
            "qwen3-4b" => capabilities.extend(["Text chat".into(), "Library sources".into()]),
            "qwen35-4b" | "qwen38-27b" => capabilities.push("Coding tools".into()),
            "qwen4-35b-a3b-ud-q3" => capabilities.extend(["Text chat".into(), "Coding tools".into(), "MoE".into()]),
            "deepseek-v41-flash-1214-iq1m" | "deepseek-v41-flash-1214-iq1s" => {
                capabilities.extend(["1-bit MoE".into(), "SSD-streamed Engram".into()])
            }
            _ => {}
        }
        if spec.role == ModelRole::MoreModels && spec.id.contains("cyber") { capabilities.push("Cybersecurity".into()); }
        if takes_response_effort(&spec.display_name) { capabilities.push("Thinking depth".into()); }
        let external_runtime_note = spec.is_external_decision_runtime()
            .then(|| "NVIDIA Blackwell GPU · vLLM / SGLang · /v1/systemone".into());
        Self {
            id: spec.id.clone(), name: spec.display_name.clone(), role: role.into(), catalog_category: catalog_category.into(),
            engine: spec.engine.clone(), external_runtime_note, quant: spec.summary.clone(), repo: spec.repo.clone(),
            filename: primary.map(|f| f.path.clone()).unwrap_or_default(), download_gb: ((spec.total_bytes as f64 / 1_073_741_824.0) * 10.0).round() / 10.0,
            working_memory_gb: spec.memory_gib, needs_memory_gb: if spec.requires_engram_ssd_streaming() { 64 } else { (spec.memory_gib + 6.0).ceil() as u64 }, tested_context: format!("{}k", (spec.context_tokens / 1024).max(1)),
            capabilities, has_vision_mmproj: spec.has_mmproj, recommended: spec.id == "inkling-2-mini-2.6", installed: status.installed,
            downloaded_bytes: status.installed_bytes.saturating_add(status.partial_bytes), total_bytes: spec.total_bytes, has_partials: status.has_partials,
            local_path: status.weights_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            sha256_prefix: primary.filter(|f| !f.sha256.trim().is_empty()).map(|f| f.sha256.chars().take(12).collect()),
            unfiltered: status.unfiltered.as_ref().map(UnfilteredAdapterDto::from),
            gguf_capabilities: Vec::new(), pinned: false, hardware_recommended: false, is_user_override: false,
        }
    }
}
impl ManagedLlamaStatusDto {
    pub fn new(s: cloak_door::ManagedLlamaStatus, stop: Option<ModelStopDto>) -> Self {
        Self { running: s.running, model_id: s.model_id, model_name: s.model_name, base_url: s.base_url, gpu_backend: s.gpu_backend.label().into(), has_vision_mmproj: s.has_vision_mmproj, summary: s.summary, stop }
    }
}
impl ModelStopDto {
    pub fn missing(model_id: &str, name: &str) -> Self { Self { model_id: model_id.into(), title: format!("{name} isn't installed."), remedy: "Its download may not have finished. Download the model, then start again.".into(), fix: ModelFix::Download } }
    pub fn changed(model_id: &str, name: &str) -> Self { Self { model_id: model_id.into(), title: format!("{name} has changed."), remedy: "A file in its folder may have been added or edited. Delete the model's folder, download it again, then start again.".into(), fix: ModelFix::Repair } }
}
impl From<HyperVPreflightReport> for HyperVPreflightDto {
    fn from(r: HyperVPreflightReport) -> Self {
        let zkapi_supported = cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current());
        let (vm_on, guest_ok, found) = (r.vm_platform_enabled && r.computecore_available, r.kernel_image_present && r.initrd_present, |p: bool| if p { "Installed" } else { "Missing" }.into());
        let mk = |(id, label, ok, detail): (&str, &str, bool, String)| HyperVPreflightCheckItemDto { id: id.into(), label: label.into(), ok, detail };
        let (checks, nicless_guaranteed, summary, remediation_powershell) = if cfg!(target_os = "linux") {
            ([("os", "Platform", false, "Linux (Sealed VM runtime is not yet available on Linux)".into()), ("vmcompute", "Sealed VM", false, "Not yet available on Linux (Tor works independently)".into()),
              ("tor", "Tor", r.tor_binary_present, found(r.tor_binary_present)), ("disk", "Payment disk", false, "Not yet available on Linux (zkAPI unavailable)".into()), ("nicless", "Network isolation", false, "Sealed VM not active on Linux".into())].into_iter().map(mk).collect(),
             false, "The Sealed VM runtime and zkAPI are not yet available on Linux. Tor and local models work independently.".into(), None)
        } else {
            ([("os", "Windows version", r.supported_os, r.os_version.clone()), ("vmcompute", "Virtual Machine Platform", vm_on, if vm_on { "On" } else { "Off" }.into()),
              ("guest", "VM files", guest_ok, found(guest_ok)), ("tor", "Tor", r.tor_binary_present, found(r.tor_binary_present)),
              ("disk", "Payment disk", r.payment_disk_present, if r.payment_disk_present { "Ready" } else { "Not available on Windows yet (zkAPI unavailable)" }.into()),
              ("nicless", "Network card", cfg!(windows), if cfg!(windows) { "None. All traffic goes over Tor." } else { "Sealed VM not active on this OS." }.into())].into_iter().map(mk).collect(),
             cfg!(windows), r.summary, (!r.remediation_commands.is_empty()).then(|| r.remediation_commands.join("; ")))
        };
        Self {
            ready: r.ready_to_boot, os_supported: r.supported_os, os_version: r.os_version, vm_compute_available: r.vm_platform_enabled,
            compute_core_dll_found: r.computecore_available, guest_kernel_found: r.kernel_image_present, guest_initrd_found: r.initrd_present,
            payment_disk_found: r.payment_disk_present, tor_binary_found: r.tor_binary_present, nicless_guaranteed, zkapi_supported,
            remediation_powershell, summary, checks,
        }
    }
}
impl From<Reason> for StopDto { fn from(r: Reason) -> Self { Self { title: r.title().into(), remedy: r.remedy().into(), start_again: r.starts_again() } } }
impl Phase3RuntimeStatusDto {
    pub fn from_core(tor: TorStatus, cover_locked: bool, cover_targets: usize, preflight: HyperVPreflightReport, vm: VmStatus) -> Self {
        let tor_state = match tor.state { TorState::Bootstrapped => "running", TorState::Starting => "bootstrapping", TorState::Failed => "error", TorState::Stopped | TorState::Unavailable => "stopped" };
        let vm_state = match vm.state { VmState::Running => "running", VmState::Starting => "starting", VmState::Stopped => "stopped", VmState::Unavailable => "unavailable" };
        let zkapi_supported = cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current());
        Self {
            tor_state: tor_state.into(), tor_bootstrap_percent: tor.bootstrap_percent, tor_summary: tor.summary, tor_socks_addr: tor.socks_addr,
            tor_binary_path: tor.binary_path, cover_traffic_locked_on: cover_locked, cover_target_count: cover_targets, hyperv_preflight: preflight.into(),
            vm_state: vm_state.into(), vm_summary: vm.summary, zkapi_ready: zkapi_supported && tor.state == TorState::Bootstrapped && vm.zkapi_ready, zkapi_supported,
            tor_stop: tor.stop_reason.map(Into::into), vm_stop: vm.stop_reason.map(Into::into), vm_last_check: vm.last_check,
        }
    }
}
