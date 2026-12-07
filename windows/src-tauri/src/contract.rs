//! Shared IPC DTOs matching `windows/src/types/cloak.ts` (`camelCase` JSON).
//! Domain logic lives in `cloak_core` / `cloak_door`; this module is the typed wire adapter.

use cloak_core::control::Reason;
pub use cloak_core::{
    BridgeAsset, DetectedCodingTool, DoorConnectionCheck, DoorRoute, FirewallLevel,
    FirewallPreset, FirewallRewriteMode, FirewallRulePatch, FirewallSettingsSnapshot, FreeMemory,
    NeuralPiiStatus, NeuralPiiStatusSnapshot, ProjectRoutePreference as ProjectRoutePreferenceDto,
    ProofFreshness, RagCitation as RagCitationDto, RagHit as RagHitDto, RagIndexSize,
    ResponseEffort, SecurityProfile, SmartPrivatePreset,
    VaultExportSummary as VaultExportResultDto, VenicePays,
};
use cloak_core::{
    AdapterStatus, AppSpendSummary, BridgeExecutionKind, BridgeTransferRecord, ChainBalanceSummary,
    ChainId, CloudCostEstimate, CloudCreditGlance, CloudUsageReceipt,
    ConnectedAppDto as CoreConnectedAppDto, CrossRailBridgePolicy, HyperVPreflightReport,
    InstalledModelStatus, ModelRole, PaymentNetworkId, RelayBridgeQuote, SpendCostSource,
    SpendFundingKind, SpendPolicy, SpendReceipt, SpendReceiptStatus,
    SpendSnapshot as CoreSpendSnapshot, StartupCheck, SurplusPaymentGuard, SurplusPrivacyLevel,
    SurplusRouteObjective, SurplusTurnReceipt, TorState, TorStatus, VmState, VmStatus,
    WireOutcome as CoreWireOutcome, WiringMode,
};
use cloak_door::RewriteStop;
use std::collections::BTreeMap;

camel_struct!(pub struct SpendPolicyDto {
    pub enabled: bool,
    #[serde(alias = "dailyLimitMicroUSD")] pub daily_limit_micro_usd: u64,
    #[serde(alias = "monthlyLimitMicroUSD")] pub monthly_limit_micro_usd: Option<u64>,
    #[serde(alias = "perCallLimitMicroUSD")] pub per_call_limit_micro_usd: u64,
    pub allowed_networks: Vec<String>,
});

impl From<&SpendPolicy> for SpendPolicyDto {
    fn from(p: &SpendPolicy) -> Self {
        let mut nets: Vec<String> = p.allowed_networks.iter().map(|n| network_id_to_str(*n).to_string()).collect();
        nets.sort();
        Self {
            enabled: p.enabled, daily_limit_micro_usd: p.daily_limit_micro_usd,
            monthly_limit_micro_usd: p.monthly_limit_micro_usd,
            per_call_limit_micro_usd: p.per_call_limit_micro_usd, allowed_networks: nets,
        }
    }
}

pub fn network_id_to_str(id: PaymentNetworkId) -> &'static str {
    match id {
        PaymentNetworkId::Ethereum => "ethereum",
        PaymentNetworkId::Base => "base",
        PaymentNetworkId::Tempo => "tempo",
        PaymentNetworkId::Arc => "arc",
    }
}

pub fn parse_network_id(raw: &str) -> Option<PaymentNetworkId> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ethereum" | "eth" => Some(PaymentNetworkId::Ethereum),
        "base" => Some(PaymentNetworkId::Base),
        "tempo" => Some(PaymentNetworkId::Tempo),
        "arc" => Some(PaymentNetworkId::Arc),
        _ => None,
    }
}

camel_struct!(@plain #[derive(Default)] pub struct SpendPolicyPatch {
    pub enabled: Option<bool>,
    #[serde(alias = "dailyLimitMicroUSD")] pub daily_limit_micro_usd: Option<u64>,
    #[serde(alias = "monthlyLimitMicroUSD")] pub monthly_limit_micro_usd: Option<u64>,
    pub clear_monthly_limit: Option<bool>,
    #[serde(alias = "perCallLimitMicroUSD")] pub per_call_limit_micro_usd: Option<u64>,
    pub allowed_networks: Option<Vec<String>>,
});

camel_struct!(pub struct SpendReceiptDto {
    pub id: String, pub timestamp: String, pub service: String, pub provider: String,
    pub network: String, pub asset: String, pub funding_kind: String, pub cost_source: String,
    pub leaves_this_pc: String, pub authorized_max_micro_usd: u64,
    pub actual_charge_micro_usd: Option<u64>, pub diem_credits_micro_usd: Option<u64>,
    pub usd_credits_micro_usd: Option<u64>, pub rail_label: String,
    pub usage_detail_summary: Option<String>, pub status: String,
});

impl From<&SpendReceipt> for SpendReceiptDto {
    fn from(r: &SpendReceipt) -> Self {
        let status = match r.status {
            SpendReceiptStatus::Reserved => "reserved", SpendReceiptStatus::Settled => "settled",
            SpendReceiptStatus::Ambiguous => "ambiguous", SpendReceiptStatus::Released => "released",
            SpendReceiptStatus::Failed => "failed",
        };
        let funding_kind = match r.effective_funding_kind() {
            SpendFundingKind::WalletPayment => "walletPayment",
            SpendFundingKind::AccountCredit => "accountCredit",
        };
        let cost_source = match r.cost_source {
            Some(SpendCostSource::Reported) => "reported",
            Some(SpendCostSource::Estimated) => "estimated",
            Some(SpendCostSource::Unknown) => "unknown",
            None => if r.status == SpendReceiptStatus::Ambiguous { "unknown" } else { "estimated" },
        };
        Self {
            id: r.id.to_string(), timestamp: r.timestamp.to_rfc3339(),
            service: r.service.clone(), provider: r.provider.clone(),
            network: r.network.map(network_id_to_str).unwrap_or("account").to_string(),
            asset: r.asset.clone(), funding_kind: funding_kind.to_string(),
            cost_source: cost_source.to_string(), leaves_this_pc: r.leaves_this_device.clone(),
            authorized_max_micro_usd: r.authorized_max_micro_usd,
            actual_charge_micro_usd: r.actual_charge_micro_usd,
            diem_credits_micro_usd: r.diem_credits_micro_usd,
            usd_credits_micro_usd: r.usd_credits_micro_usd,
            rail_label: r.rail_label(), usage_detail_summary: r.usage_detail_summary(),
            status: status.to_string(),
        }
    }
}

camel_struct!(pub struct CloudSpendExportResultDto {
    pub file_name: String, pub entry_count: usize, pub format: String,
});

camel_struct!(pub struct SpendSnapshot {
    #[serde(alias = "spentTodayMicroUSD")] pub spent_today_micro_usd: u64,
    #[serde(alias = "reservedMicroUSD")] pub reserved_micro_usd: u64,
    #[serde(alias = "spentThisMonthMicroUSD")] pub spent_this_month_micro_usd: u64,
    #[serde(alias = "reservedThisMonthMicroUSD")] pub reserved_this_month_micro_usd: u64,
    pub corrupt_ledger_reason: Option<String>, pub quarantined_file: Option<String>,
    pub recent_receipts: Vec<SpendReceiptDto>,
});

impl From<&CoreSpendSnapshot> for SpendSnapshot {
    fn from(s: &CoreSpendSnapshot) -> Self {
        Self {
            spent_today_micro_usd: s.spent_today_micro_usd,
            reserved_micro_usd: s.reserved_micro_usd,
            spent_this_month_micro_usd: s.spent_this_month_micro_usd,
            reserved_this_month_micro_usd: s.reserved_this_month_micro_usd,
            corrupt_ledger_reason: s.corruption.as_ref().map(|c| c.reason.clone()),
            quarantined_file: s.corruption.as_ref().and_then(|c| c.quarantined_file.clone()),
            recent_receipts: s.recent_receipts.iter().rev().take(25).map(SpendReceiptDto::from).collect(),
        }
    }
}

camel_struct!(pub struct ProjectProfileDto {
    pub id: String, pub name: String, pub approved_folders: Vec<String>,
    pub private_terms: String, pub route: ProjectRoutePreferenceDto,
    pub door_model_override: String, pub local_notes: String,
    pub created_at: String, pub updated_at: String,
});

impl From<&cloak_core::ProjectProfile> for ProjectProfileDto {
    fn from(p: &cloak_core::ProjectProfile) -> Self {
        Self {
            id: p.id.to_string(), name: p.name.clone(),
            approved_folders: p.approved_folders.clone(), private_terms: p.private_terms.clone(),
            route: p.route, door_model_override: p.door_model_override.clone(),
            local_notes: p.local_notes.clone(),
            created_at: p.created_at.to_rfc3339(), updated_at: p.updated_at.to_rfc3339(),
        }
    }
}

camel_struct!(pub struct ProjectProfileInputDto {
    #[serde(default)] pub id: Option<String>, pub name: String,
    #[serde(default)] pub approved_folders: Vec<String>,
    #[serde(default)] pub private_terms: String,
    #[serde(default)] pub route: ProjectRoutePreferenceDto,
    #[serde(default)] pub door_model_override: String,
    #[serde(default)] pub local_notes: String,
});

camel_enum!(tagged_copy "state" pub enum DoorStateDto {
    Closed,
    Open { port: u16 },
    Refused { refusal: DoorRefusalDto },
});

camel_enum!(tagged_copy "kind" pub enum DoorRefusalDto {
    PortTaken { port: u16 },
    Address,
});

camel_struct!(pub struct AppStateSnapshot {
    pub security_profile: SecurityProfile, pub firewall_level: FirewallLevel,
    pub firewall_snapshot: FirewallSettingsSnapshot, pub firewall_custom_highlights: Vec<String>,
    pub door_port: u16, pub door: DoorStateDto, pub door_paused: bool,
    pub default_route: DoorRoute, pub default_model: String, pub local_server_url: Option<String>,
    pub door_model: String, pub smart_auto_failover: bool,
    pub chat_models: BTreeMap<DoorRoute, String>, pub private_words: String,
    pub local_voice_auto_speak: bool, pub local_use_downloaded_voice: bool,
    pub neural_pii: bool, pub response_effort: ResponseEffort, pub welcomed: bool,
    pub completed_coding_agent_quickstart: bool, pub venice_all_tiers: bool,
    pub venice_pays: VenicePays, pub proof_freshness: ProofFreshness,
    pub free_memory: FreeMemory, pub quick_bar_shortcut: Option<String>,
    pub quick_bar_refusal: Option<String>, pub check_updates_automatically: bool,
    pub update_available: Option<String>, pub unfiltered_local: bool,
    pub project_profiles: Vec<ProjectProfileDto>, pub active_project_id: Option<String>,
    pub near_share_traces: bool, pub local_use_memory: bool,
    pub local_sync_hermes_memory: bool, pub local_share_machine_info: bool,
    pub wallet_terms_accepted: bool, pub wallet_terms_accepted_at: Option<String>,
    pub spend_snapshot: SpendSnapshot, pub spend_policy: SpendPolicyDto, pub platform: String,
    pub auto_withdraw_before_expiry: bool, pub surplus_privacy_level: SurplusPrivacyLevel,
    pub surplus_require_zdr: bool, pub surplus_trusted_only: bool,
    pub surplus_route_objective: SurplusRouteObjective, pub surplus_min_discount_pct: Option<u8>,
    pub surplus_provider_pin: Option<String>,
    #[serde(rename = "surplusMaxTurnMicroUSD", alias = "surplusMaxTurnMicroUsd")]
    pub surplus_max_turn_micro_usd: u64,
    pub surplus_prefer_permit2_upto: bool,
    pub surplus_uncertain_payment: Option<SurplusPaymentGuard>,
    pub venice_uncertain_top_up: Option<cloak_core::VeniceTopUpGuard>,
    pub local_use_ai_profile: bool, pub tray_credit_glance: Option<CloudCreditGlance>,
});

camel_struct!(pub struct WireOutcome {
    pub tool_id: String, pub tool_name: String, pub mode: String,
    pub config_path: String, pub summary: String, pub launch_hint: Option<String>,
});

impl From<CoreWireOutcome> for WireOutcome {
    fn from(o: CoreWireOutcome) -> Self {
        let mode = match o.mode { WiringMode::NativeConfig => "nativeConfig", WiringMode::EnvProfile => "envProfile" };
        Self {
            tool_id: o.tool_id, tool_name: o.tool_name, mode: mode.to_string(),
            config_path: o.config_path, summary: o.summary, launch_hint: o.launch_hint,
        }
    }
}

camel_struct!(pub struct ConnectedAppDto {
    pub id: String, pub name: String, pub key_prefix: String, pub route: Option<DoorRoute>,
    pub effective_route: DoorRoute, pub local_only: bool, pub model_override: Option<String>,
    pub allowed_alternatives: Vec<DoorRoute>, pub paused: bool, pub pinned: bool,
    pub spent_today_micro_usd: u64, pub reserved_today_micro_usd: u64,
    pub spent_this_month_micro_usd: u64, pub reserved_this_month_micro_usd: u64,
    pub daily_limit_micro_usd: Option<u64>, pub monthly_limit_micro_usd: Option<u64>,
    pub per_request_limit_micro_usd: Option<u64>,
    #[serde(default)] pub project_id: Option<String>, pub created_at: String,
});

camel_struct!(pub struct AppRulesDto {
    pub local_only: Option<bool>, pub route: Option<DoorRoute>, pub model_override: String,
    pub allowed_alternatives: Vec<DoorRoute>, pub daily_limit_micro_usd: Option<u64>,
    pub monthly_limit_micro_usd: Option<u64>, pub per_request_limit_micro_usd: Option<u64>,
    #[serde(default)] pub project_id: Option<String>, pub paused: bool,
});

impl ConnectedAppDto {
    pub fn from_core(
        app: &CoreConnectedAppDto, key_fingerprint: String, default_route: DoorRoute,
        profile: SecurityProfile, spend: AppSpendSummary,
    ) -> Self {
        let configured_route = app.policy.route;
        let candidate = configured_route.unwrap_or(default_route);
        let effective_route = if !app.policy.local_only && profile.allows_route(candidate) {
            candidate
        } else {
            DoorRoute::Local
        };
        Self {
            id: app.id.to_string(), name: app.name.clone(), key_prefix: key_fingerprint,
            route: configured_route, effective_route, local_only: app.policy.local_only,
            model_override: app.policy.model_override.clone(),
            allowed_alternatives: app.policy.allowed_alternatives.clone(),
            paused: app.policy.is_paused, pinned: app.policy.pinned_to_menu_bar,
            spent_today_micro_usd: spend.spent_today_micro_usd,
            reserved_today_micro_usd: spend.reserved_micro_usd,
            spent_this_month_micro_usd: spend.spent_this_month_micro_usd,
            reserved_this_month_micro_usd: spend.reserved_this_month_micro_usd,
            daily_limit_micro_usd: app.policy.daily_limit_micro_usd,
            monthly_limit_micro_usd: app.policy.monthly_limit_micro_usd,
            per_request_limit_micro_usd: app.policy.per_request_limit_micro_usd,
            project_id: app.policy.project_id.map(|id| id.to_string()),
            created_at: app.added_at.to_rfc3339(),
        }
    }
}

camel_struct!(pub struct CreatedAppResponse { pub app: ConnectedAppDto, pub one_time_api_key: String });

camel_struct!(pub struct ActivityEntryDto {
    pub id: String, pub timestamp: String, pub app_name: String, pub route: DoorRoute,
    pub model: String, pub status: String, pub secrets_blocked: u32, pub entities_masked: u32,
    pub secret_kinds: Vec<String>, pub cost_micro_usd: u64, pub summary: String,
    pub destination_host: String, pub privacy_mode: String, pub signature_status: Option<String>,
    pub redacted_wire_preview: String,
});

impl From<cloak_core::ActivityEntryDto> for ActivityEntryDto {
    fn from(e: cloak_core::ActivityEntryDto) -> Self {
        let route = e.route;
        let status = match e.stage.as_str() {
            "blocked" => "blocked",
            "answered" if e.shielded_count > 0 => "scrubbed",
            "answered" => "allowed",
            other => other,
        };
        let wire_preview = if !e.blocked_secret_kinds.is_empty() {
            format!("Blocked before sending to {}. Found {}. Nothing was sent.", route.display_name(), e.blocked_secret_kinds.join(", "))
        } else if e.error_code.is_some() {
            format!("{} didn't answer ({} ms).", route.display_name(), e.duration_ms)
        } else {
            format!(
                "Answered by {} in {} ms. Cloak replaced {} personal details and restored {}. Prompts are never saved.",
                route.display_name(), e.duration_ms, e.shielded_count, e.restored_count
            )
        };
        Self {
            id: e.id.to_string(), timestamp: e.timestamp.to_rfc3339(), app_name: e.app_name, route,
            model: e.model.unwrap_or_else(|| "default".to_string()), status: status.to_string(),
            secrets_blocked: e.blocked_secret_kinds.len() as u32,
            entities_masked: e.shielded_count as u32, secret_kinds: e.blocked_secret_kinds,
            cost_micro_usd: 0, summary: e.summary,
            destination_host: route.destination_host().to_string(),
            privacy_mode: format!("Through Cloak · {}", route.display_name()),
            signature_status: None, redacted_wire_preview: wire_preview,
        }
    }
}

camel_struct!(pub struct ScrubPreviewResult {
    pub scrubbed: String, pub secret_count: u32, pub secret_kinds: Vec<String>, pub entity_count: u32,
});

camel_enum!(pub enum ChatRole { User, Assistant });

camel_enum!(#[derive(Default)] pub enum ChatAttachmentKind {
    #[default] Text, Pdf, Document, Image, Audio, Video,
});

camel_struct!(pub struct ChatAttachment {
    pub name: String,
    #[serde(default)] pub text: String,
    #[serde(default)] pub truncated: bool,
    #[serde(default)] pub kind: ChatAttachmentKind,
    #[serde(default)] pub detail: Option<String>,
    #[serde(default)] pub image_data_base64: Option<String>,
    #[serde(default)] pub image_mime_type: Option<String>,
});

camel_struct!(pub struct ChatHistoryMessage {
    pub role: ChatRole, pub content: String, pub reworded: Option<String>,
    pub attachments: Vec<ChatAttachment>,
});

impl ChatHistoryMessage {
    pub fn sent(&self) -> &str { self.reworded.as_deref().unwrap_or(&self.content) }
}

camel_enum!(tagged "kind" pub enum TurnWording { AsWritten, Original, Reworded { text: String } });

camel_struct!(pub struct ChatTurnRequest {
    pub turn_id: uuid::Uuid, pub chat_id: String, pub route: DoorRoute, pub model: String,
    pub prompt: String, pub wording: TurnWording, pub history: Vec<ChatHistoryMessage>,
    pub attachments: Vec<ChatAttachment>,
    #[serde(default)] pub allow_scrub_and_send: bool,
    #[serde(default)] pub allow_degraded_neural: bool,
    pub use_rag: bool,
    #[serde(default)] pub continued: bool,
    #[serde(default)] pub reviewed: Option<String>,
    #[serde(default)] pub pays: Option<VenicePays>,
});

camel_struct!(pub struct ReviewMessageDto { pub role: ChatRole, pub content: String });

camel_enum!(tagged "state" pub enum ChatTurnReviewDto {
    Ready {
        request: Box<SentRequestDto>, earlier: Vec<ReviewMessageDto>, fingerprint: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] cost_estimate: Option<Box<CloudCostEstimate>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] degraded_privacy_reason: Option<String>,
    },
    Blocked { reason: String, #[serde(default)] neural_pii_blocked: bool },
});

camel_enum!(pub enum ChatTurnFailure { NotSent, MayHaveSent });

camel_struct!(@f pub struct ChatTurnResponse {
    pub id: String, pub route: DoorRoute, pub model: String, pub reply: String,
    pub blocked: bool, pub block_reason: Option<String>, pub failure: Option<ChatTurnFailure>,
    pub stopped: bool, pub secrets_detected: u32, pub secret_kinds: Vec<String>,
    pub entities_masked: u32, pub cost_micro_usd: u64, pub tokens: Option<cloak_door::Tokens>,
    pub restored_count: u32, pub near_signature: Option<NearSignatureDto>,
    pub sent_request: Option<SentRequestDto>, pub guarantees: Vec<String>, pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub citations: Option<Vec<RagCitationDto>>,
    #[serde(skip_serializing_if = "Option::is_none")] pub attestation_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub surplus_receipt: Option<SurplusTurnReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub usage_receipt: Option<CloudUsageReceipt>,
    #[serde(default)] pub neural_pii_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub degraded_privacy_reason: Option<String>,
});

impl Default for ChatTurnResponse {
    fn default() -> Self {
        Self {
            id: String::new(), route: DoorRoute::Local, model: String::new(), reply: String::new(),
            blocked: false, block_reason: None, failure: None, stopped: false,
            secrets_detected: 0, secret_kinds: Vec::new(), entities_masked: 0, cost_micro_usd: 0,
            tokens: None, restored_count: 0, near_signature: None, sent_request: None,
            guarantees: Vec::new(), timestamp: String::new(), citations: None,
            attestation_summary: None, surplus_receipt: None, usage_receipt: None,
            neural_pii_blocked: false, degraded_privacy_reason: None,
        }
    }
}

camel_struct!(pub struct NearSignedDto {
    pub completion: String, pub algorithm: String, pub signer_key: String,
    pub request_hash: String, pub response_hash: String,
});

camel_enum!(tagged "state" pub enum NearSignatureDto {
    ModelVerified(NearSignedDto), GatewayVerified(NearSignedDto),
    Unavailable { completion: Option<String> }, InvalidBlocked, UnavailableBlocked,
});

impl NearSignatureDto {
    pub fn title(&self) -> &'static str {
        match self {
            Self::ModelVerified(_) => "Model signature verified",
            Self::GatewayVerified(_) => "Gateway signature verified",
            Self::Unavailable { .. } => "Signature unavailable",
            Self::InvalidBlocked => "Invalid signature · reply blocked",
            Self::UnavailableBlocked => "Signature unavailable · reply blocked",
        }
    }
}

impl From<cloak_door::NearResponseSignature> for NearSignatureDto {
    fn from(sig: cloak_door::NearResponseSignature) -> Self {
        match sig {
            cloak_door::NearResponseSignature::Verified {
                kind, chat_id, signing_algo, signing_address, request_hash, response_hash,
            } => {
                let s = NearSignedDto {
                    completion: chat_id, algorithm: signing_algo, signer_key: signing_address,
                    request_hash, response_hash,
                };
                match kind {
                    cloak_door::NearSigner::ModelServer => Self::ModelVerified(s),
                    cloak_door::NearSigner::Gateway => Self::GatewayVerified(s),
                }
            }
            cloak_door::NearResponseSignature::Unavailable { chat_id, .. } => Self::Unavailable { completion: chat_id },
        }
    }
}

impl From<cloak_door::NearSignatureBlock> for NearSignatureDto {
    fn from(block: cloak_door::NearSignatureBlock) -> Self {
        match block {
            cloak_door::NearSignatureBlock::Invalid => Self::InvalidBlocked,
            cloak_door::NearSignatureBlock::RequiredButUnavailable => Self::UnavailableBlocked,
        }
    }
}

camel_struct!(pub struct SentRequestDto {
    pub turn_id: String, pub sent_at: String, pub route: DoorRoute, pub model: String,
    pub destination: String, pub via_tor: bool, pub message: String, pub rewritten_locally: bool,
    pub masked_count: u32, pub masked_kinds: Vec<String>, pub secrets_scrubbed: u32,
    pub secret_kinds: Vec<String>, pub earlier_messages: u32, pub note_files: Vec<String>,
    pub spending_method: String, pub spending_detail: String,
});

camel_struct!(pub struct TripwirePromptEvent {
    pub id: String, pub app_name: String, pub destination: String, pub secret_kinds: Vec<String>,
    pub can_reroute_local: bool, pub timeout_seconds: u32,
});

camel_enum!(pub enum TripwireDecision { Block, ScrubAndSend, RerouteLocal });

camel_struct!(pub struct DiscoveredLocalServerDto {
    pub kind: String, pub base_url: String, pub models: Vec<String>,
    pub effort_models: Vec<String>, pub active: bool,
});

camel_struct!(pub struct RagFolderDto {
    pub id: String, pub path: String, pub name: String, pub file_count: usize,
    pub chunk_count: usize, pub tag_count: usize, pub wikilink_count: usize,
    pub last_indexed_at: Option<String>, pub watching: bool,
});

impl RagFolderDto {
    pub fn from_core(s: cloak_core::RagFolderSummary, watching: bool) -> Self {
        Self {
            id: s.id, path: s.path, name: s.name, file_count: s.file_count,
            chunk_count: s.chunk_count, tag_count: s.tag_count, wikilink_count: s.wikilink_count,
            last_indexed_at: (!s.last_indexed_at.is_empty()).then_some(s.last_indexed_at), watching,
        }
    }
}

camel_struct!(pub struct ProviderCredentialsStatusDto {
    pub has_near_key: bool, pub has_venice_key: bool, pub has_surplus_key: bool,
    pub near_sidecar_available: bool, pub near_sidecar_path: Option<String>,
    pub sender_sidecar_available: bool, pub tor_socks_available: bool,
    pub tor_socks_addr: Option<String>, pub active_local_server_url: Option<String>,
});

camel_struct!(pub struct SmartPrivateSuggestionDto {
    pub preset: SmartPrivatePreset, pub route: DoorRoute, pub ready: bool,
});

camel_struct!(#[derive(Default)] pub struct NearAttestationResultDto {
    pub ok: bool, pub model: String, pub model_servers: usize, pub gpus: usize,
    pub model_key_fingerprint: Option<String>, pub gateway_tls_sha256: Option<String>,
    pub tls_protocol: Option<String>, pub tls_key_exchange: Option<String>,
    pub hybrid_pqc: bool, pub summary: String,
});

camel_struct!(pub struct VeniceConnectionCheckDto {
    pub ok: bool, pub model_count: usize, pub sample_models: Vec<String>,
    pub via_tor: bool, pub latency_ms: u64, pub summary: String,
});

camel_enum!(#[derive(Hash)] pub enum VaultWalletKind { Tempo, Venice, Surplus, Arc, Zkapi });

impl TryFrom<VaultWalletKind> for cloak_core::WalletKind {
    type Error = String;
    fn try_from(k: VaultWalletKind) -> Result<Self, Self::Error> {
        match k {
            VaultWalletKind::Tempo => Ok(Self::Tempo),
            VaultWalletKind::Venice => Ok(Self::Venice),
            VaultWalletKind::Surplus => Ok(Self::Surplus),
            VaultWalletKind::Arc => Ok(Self::Arc),
            VaultWalletKind::Zkapi => Err("zkAPI uses a sealed LUKS2 payment disk inside the Phase-3 Hyper-V microVM rather than a host .cloakvault wallet. Create a Tempo, Venice, Surplus, or Arc wallet here.".to_string()),
        }
    }
}

impl From<cloak_core::WalletKind> for VaultWalletKind {
    fn from(k: cloak_core::WalletKind) -> Self {
        match k {
            cloak_core::WalletKind::Tempo => Self::Tempo,
            cloak_core::WalletKind::Venice => Self::Venice,
            cloak_core::WalletKind::Surplus => Self::Surplus,
            cloak_core::WalletKind::Arc => Self::Arc,
        }
    }
}

camel_struct!(pub struct VaultWalletDto {
    pub id: String, pub kind: VaultWalletKind, pub address: String,
    pub label: String, pub created_at: String,
});

impl From<cloak_core::VaultWalletSummary> for VaultWalletDto {
    fn from(w: cloak_core::VaultWalletSummary) -> Self {
        Self { id: w.id.to_string(), kind: w.kind.into(), address: w.address, label: w.label, created_at: w.created_at.to_rfc3339() }
    }
}

camel_struct!(pub struct VaultInspectResultDto {
    pub version: u32, pub exported_at: String, pub entries: Vec<VaultWalletDto>,
});

impl From<cloak_core::VaultInspectSummary> for VaultInspectResultDto {
    fn from(s: cloak_core::VaultInspectSummary) -> Self {
        Self { version: s.version, exported_at: s.exported_at.to_rfc3339(), entries: s.entries.into_iter().map(Into::into).collect() }
    }
}

camel_struct!(pub struct VaultImportResultDto {
    pub imported_count: usize, pub skipped_duplicates: usize, pub wallets: Vec<VaultWalletDto>,
});

impl From<cloak_core::VaultImportSummary> for VaultImportResultDto {
    fn from(s: cloak_core::VaultImportSummary) -> Self {
        Self { imported_count: s.imported_count, skipped_duplicates: s.skipped_duplicates, wallets: s.wallets.into_iter().map(Into::into).collect() }
    }
}

fn deserialize_some<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

camel_struct!(@plain #[derive(Default)] pub struct AppSettingsPatch {
    pub door_paused: Option<bool>, pub local_voice_auto_speak: Option<bool>, pub local_use_downloaded_voice: Option<bool>,
    pub response_effort: Option<ResponseEffort>, pub free_memory: Option<FreeMemory>, pub unfiltered_local: Option<bool>,
    pub door_model: Option<String>, pub venice_all_tiers: Option<bool>, pub venice_pays: Option<VenicePays>,
    pub proof_freshness: Option<ProofFreshness>, pub welcomed: Option<bool>, pub completed_coding_agent_quickstart: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_some")] pub quick_bar_shortcut: Option<Option<String>>,
    pub check_updates_automatically: Option<bool>, pub smart_private_preset: Option<SmartPrivatePreset>,
    pub auto_withdraw_before_expiry: Option<bool>, pub local_use_memory: Option<bool>,
    pub local_sync_hermes_memory: Option<bool>, pub local_share_machine_info: Option<bool>, pub local_use_ai_profile: Option<bool>,
    pub accept_wallet_terms: Option<bool>, pub clear_venice_uncertain_top_up: Option<bool>, pub clear_surplus_uncertain_payment: Option<bool>,
    pub surplus_privacy_level: Option<SurplusPrivacyLevel>, pub surplus_require_zdr: Option<bool>,
    pub surplus_trusted_only: Option<bool>, pub surplus_route_objective: Option<SurplusRouteObjective>,
    #[serde(default, deserialize_with = "deserialize_some")] pub surplus_min_discount_pct: Option<Option<u8>>,
    #[serde(default, deserialize_with = "deserialize_some")] pub surplus_provider_pin: Option<Option<String>>,
    #[serde(rename = "surplusMaxTurnMicroUSD", alias = "surplusMaxTurnMicroUsd")] pub surplus_max_turn_micro_usd: Option<u64>,
    pub surplus_prefer_permit2_upto: Option<bool>,
});

camel_struct!(pub struct UnifiedActivityEntryDto {
    pub id: String, pub timestamp: String, pub source: String, pub actor: String,
    pub status: String, pub title: String, pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub cost_text: Option<String>,
});

camel_struct!(pub struct CloudActivityExportDto { pub filename: String, pub mime_type: String, pub content: String });

camel_struct!(pub struct ChainBalanceRowDto {
    pub id: String, pub name: String, pub asset_label: String, pub amount_text: String,
    pub detail_text: Option<String>, pub has_balance: bool, pub address: Option<String>,
});

camel_struct!(pub struct ChainBalanceSummaryDto {
    pub total_formatted_usd: String, pub total_eth_text: Option<String>,
    pub is_eth_only: bool, pub is_low_balance: bool, pub exceeds_beta_guidance: bool,
    pub chains: Vec<ChainBalanceRowDto>,
});

#[derive(Debug, Clone, Default)]
pub struct ChainWalletAddresses {
    pub arc: Option<String>, pub base: Option<String>, pub tempo: Option<String>, pub ethereum: Option<String>,
}

impl ChainBalanceSummaryDto {
    pub fn from_core(s: ChainBalanceSummary, addrs: &ChainWalletAddresses) -> Self {
        let chains = s.chains.into_iter().map(|r| {
            let (id, address) = match r.id {
                ChainId::Arc => ("arc", addrs.arc.clone()),
                ChainId::Base => ("base", addrs.base.clone()),
                ChainId::Tempo => ("tempo", addrs.tempo.clone()),
                ChainId::Ethereum => ("ethereum", addrs.ethereum.clone()),
            };
            ChainBalanceRowDto {
                id: id.to_string(), name: r.name, asset_label: r.asset_label,
                amount_text: r.amount_text, detail_text: r.detail_text,
                has_balance: r.has_balance, address,
            }
        }).collect();
        Self {
            total_formatted_usd: s.total_formatted_usd, total_eth_text: s.total_eth_text,
            is_eth_only: s.is_eth_only, is_low_balance: s.is_low_balance,
            exceeds_beta_guidance: s.exceeds_beta_guidance, chains,
        }
    }
}

camel_struct!(pub struct BridgeQuoteRequestDto {
    pub origin: BridgeAsset, pub destination: BridgeAsset, pub amount_text: String,
    #[serde(default)] pub custom_recipient: Option<String>,
});

camel_struct!(pub struct BridgeQuoteDto {
    pub request_id: String, pub origin: BridgeAsset, pub destination: BridgeAsset,
    pub amount_in_formatted: String, pub amount_in_symbol: String,
    pub amount_out_formatted: String, pub amount_out_symbol: String,
    pub fee_usd: String, pub eta_seconds: u64, pub gasless_permit: bool,
    pub deposit_address: String, pub privacy_notice: String, pub circle_note: Option<String>,
});

impl BridgeQuoteDto {
    pub fn from_core(origin: BridgeAsset, destination: BridgeAsset, q: &RelayBridgeQuote) -> Self {
        let deposit_address = q.deposit_address.clone()
            .or_else(|| q.base_permit.as_ref().map(|p| p.to.clone())).unwrap_or_default();
        Self {
            request_id: q.request_id.clone(), origin, destination,
            amount_in_formatted: q.amount_in_formatted.clone(), amount_in_symbol: q.amount_in_symbol.clone(),
            amount_out_formatted: q.amount_out_formatted.clone(), amount_out_symbol: q.amount_out_symbol.clone(),
            fee_usd: format!("${:.2}", q.total_fee_usd()), eta_seconds: q.time_estimate_seconds,
            gasless_permit: matches!(q.execution_kind, BridgeExecutionKind::BaseEip3009Permit),
            deposit_address, privacy_notice: CrossRailBridgePolicy::privacy_notice(origin, destination),
            circle_note: CrossRailBridgePolicy::circle_alternative_note(origin, destination),
        }
    }
}

camel_struct!(pub struct BridgeExecuteRequestDto {
    pub request_id: String, pub origin: BridgeAsset, pub destination: BridgeAsset,
    pub amount_text: String, #[serde(default)] pub custom_recipient: Option<String>,
});

camel_struct!(pub struct BridgeTransferRecordDto {
    pub request_id: String, pub origin: BridgeAsset, pub destination: BridgeAsset,
    pub amount_in_formatted: String, pub amount_in_symbol: String,
    pub amount_out_formatted: String, pub amount_out_symbol: String,
    pub fee_usd: String, pub status: String, pub tx_hash: Option<String>,
    pub summary: String, pub created_at: String, pub updated_at: String,
});

pub fn normalize_bridge_status(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "success" | "completed" | "settled" => "completed",
        "failure" | "failed" | "refund" | "refunded" => "failed",
        "submitted" | "waiting" | "pending" | "depositing" | "delayed" | "" => "pending",
        other => other,
    }.to_string()
}

impl BridgeTransferRecordDto {
    pub fn from_core(r: &BridgeTransferRecord, cached_fee_usd: Option<String>) -> Self {
        let status = normalize_bridge_status(&r.status);
        let tx_hash = r.destination_tx_hash.clone().or_else(|| r.origin_tx_hash.clone());
        let mode = if r.gasless_permit { "gasless EIP-3009 permit" } else { "Relay deposit" };
        let summary = format!(
            "{} {} ({}) → {} {} ({}) via {mode} · {status}",
            r.amount_in_formatted, r.amount_in_symbol, r.origin.chain_name(),
            r.amount_out_formatted, r.amount_out_symbol, r.destination.chain_name(),
        );
        Self {
            request_id: r.request_id.clone(), origin: r.origin, destination: r.destination,
            amount_in_formatted: r.amount_in_formatted.clone(), amount_in_symbol: r.amount_in_symbol.clone(),
            amount_out_formatted: r.amount_out_formatted.clone(), amount_out_symbol: r.amount_out_symbol.clone(),
            fee_usd: cached_fee_usd.unwrap_or_else(|| "—".to_string()), status, tx_hash, summary,
            created_at: r.created_at.to_rfc3339(), updated_at: r.updated_at.to_rfc3339(),
        }
    }
}

pub fn takes_response_effort(model: &str) -> bool {
    let name: String = model.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    ["inkling", "qwen3", "deepseek-r1", "daisyrose", "gpt-oss"].iter().any(|f| name.contains(f))
}

camel_struct!(@f pub struct GgufModelStatusDto {
    pub id: String, pub name: String, pub role: String, pub quant: String, pub repo: String,
    pub filename: String, pub download_gb: f64, pub working_memory_gb: f64,
    pub needs_memory_gb: u64, pub tested_context: String, pub capabilities: Vec<String>,
    pub has_vision_mmproj: bool, pub recommended: bool, pub installed: bool,
    pub downloaded_bytes: u64, pub total_bytes: u64, pub local_path: Option<String>,
    pub sha256_prefix: Option<String>, pub unfiltered: Option<UnfilteredAdapterDto>,
});

camel_struct!(@f pub struct UnfilteredAdapterDto {
    pub id: String, pub repo: String, pub total_bytes: u64, pub downloaded_bytes: u64, pub installed: bool,
});

impl From<&AdapterStatus> for UnfilteredAdapterDto {
    fn from(s: &AdapterStatus) -> Self {
        Self {
            id: s.spec.id.clone(), repo: s.spec.repo.clone(), total_bytes: s.spec.file.size,
            downloaded_bytes: s.downloaded_bytes, installed: s.installed,
        }
    }
}

camel_struct!(pub struct RewordingModelDto {
    pub id: String, pub name: String, pub state: RewordingModelState, pub total_bytes: u64,
    pub downloaded_bytes: u64, pub needs_memory_gb: u64, pub fits: bool,
    pub blocked: Option<String>, pub can_reword: bool,
});

camel_enum!(pub enum RewordingModelState { Installed, NotInstalled, Downloading });

camel_enum!(tagged "outcome" pub enum RewordOutcomeDto {
    Reworded { texts: Vec<String> },
    Stopped { reason: RewordStopReason, title: String, detail: String },
});

camel_enum!(pub enum RewordStopReason { TooLong, TimedOut, Refused, Cancelled, Stopped });

impl From<Result<Vec<String>, RewriteStop>> for RewordOutcomeDto {
    fn from(outcome: Result<Vec<String>, RewriteStop>) -> Self {
        match outcome {
            Ok(texts) => Self::Reworded { texts },
            Err(stop) => Self::Stopped {
                reason: match stop {
                    RewriteStop::TooLong(_) => RewordStopReason::TooLong,
                    RewriteStop::TimedOut => RewordStopReason::TimedOut,
                    RewriteStop::Refused => RewordStopReason::Refused,
                    RewriteStop::Cancelled => RewordStopReason::Cancelled,
                    RewriteStop::Stopped => RewordStopReason::Stopped,
                },
                title: stop.to_string(),
                detail: stop.next(),
            },
        }
    }
}

impl From<&InstalledModelStatus> for GgufModelStatusDto {
    fn from(status: &InstalledModelStatus) -> Self {
        let spec = &status.spec;
        let role = match spec.role {
            ModelRole::Everyday => "everyday", ModelRole::FastSmall => "fastSmall",
            ModelRole::CodingTools => "codingTools", ModelRole::MoreModels => "specialist",
        };
        let primary = spec.files.iter().find(|f| f.is_weights_gguf()).or_else(|| spec.files.first());
        let filename = primary.map(|f| f.path.clone()).unwrap_or_default();
        let sha256_prefix = primary.filter(|f| !f.sha256.trim().is_empty()).map(|f| f.sha256.chars().take(12).collect());
        let download_gb = ((spec.total_bytes as f64 / 1_073_741_824.0) * 10.0).round() / 10.0;
        let mut capabilities = Vec::new();
        if spec.has_mmproj { capabilities.push("Photos".to_string()); }
        match spec.id.as_str() {
            "smollm2-360m-instruct" => capabilities.push("Text chat".to_string()),
            "qwen3-4b" => capabilities.extend(["Text chat".to_string(), "Library sources".to_string()]),
            "qwen35-4b" | "qwen38-27b" => capabilities.push("Coding tools".to_string()),
            _ => {}
        }
        if spec.role == ModelRole::MoreModels { capabilities.push("Cybersecurity".to_string()); }
        if takes_response_effort(&spec.display_name) { capabilities.push("Thinking depth".to_string()); }
        Self {
            id: spec.id.clone(), name: spec.display_name.clone(), role: role.to_string(),
            quant: spec.summary.clone(), repo: spec.repo.clone(), filename, download_gb,
            working_memory_gb: spec.memory_gib, needs_memory_gb: (spec.memory_gib + 2.0 + 4.0).ceil() as u64,
            tested_context: format!("{}k", (spec.context_tokens / 1024).max(1)), capabilities,
            has_vision_mmproj: spec.has_mmproj, recommended: spec.id == "inkling-2-mini-2.6",
            installed: status.installed,
            downloaded_bytes: status.installed_bytes.saturating_add(status.partial_bytes),
            total_bytes: spec.total_bytes,
            local_path: status.weights_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            sha256_prefix, unfiltered: status.unfiltered.as_ref().map(UnfilteredAdapterDto::from),
        }
    }
}

camel_struct!(@f pub struct GgufCatalogSnapshotDto {
    pub gpu_backend: String, pub models_dir: String, pub llama_server_available: bool,
    pub llama_server_path: Option<String>, pub memory_gb: Option<u64>,
    #[serde(default)] pub active_downloads: Vec<String>, pub models: Vec<GgufModelStatusDto>,
});

camel_struct!(@f pub struct ModelDownloadProgressEvent {
    pub model_id: String, pub file_name: String, pub downloaded_bytes: u64,
    pub total_bytes: u64, pub percent: f64, pub phase: String, pub message: String,
});

camel_struct!(pub struct ManagedLlamaStatusDto {
    pub running: bool, pub model_id: Option<String>, pub model_name: Option<String>,
    pub base_url: Option<String>, pub gpu_backend: String, pub has_vision_mmproj: bool,
    pub summary: String, pub stop: Option<ModelStopDto>,
});

impl ManagedLlamaStatusDto {
    pub fn new(s: cloak_door::ManagedLlamaStatus, stop: Option<ModelStopDto>) -> Self {
        Self {
            running: s.running, model_id: s.model_id, model_name: s.model_name, base_url: s.base_url,
            gpu_backend: s.gpu_backend.label().to_string(), has_vision_mmproj: s.has_vision_mmproj,
            summary: s.summary, stop,
        }
    }
}

camel_enum!(pub enum ModelFix { Download, Repair });

camel_struct!(pub struct ModelStopDto { pub model_id: String, pub title: String, pub remedy: String, pub fix: ModelFix });

impl ModelStopDto {
    pub fn missing(model_id: &str, model_name: &str) -> Self {
        Self {
            model_id: model_id.to_string(), title: format!("{model_name} isn't installed."),
            remedy: "Its download may not have finished. Download the model, then start again.".to_string(),
            fix: ModelFix::Download,
        }
    }

    pub fn changed(model_id: &str, model_name: &str) -> Self {
        Self {
            model_id: model_id.to_string(), title: format!("{model_name} has changed."),
            remedy: "A file in its folder may have been added or edited. Delete the model's \
                     folder, download it again, then start again.".to_string(),
            fix: ModelFix::Repair,
        }
    }
}

camel_struct!(pub struct HyperVPreflightCheckItemDto { pub id: String, pub label: String, pub ok: bool, pub detail: String });

camel_struct!(pub struct HyperVPreflightDto {
    pub ready: bool, pub os_supported: bool, pub os_version: String,
    pub vm_compute_available: bool, pub compute_core_dll_found: bool,
    pub guest_kernel_found: bool, pub guest_initrd_found: bool,
    pub payment_disk_found: bool, pub tor_binary_found: bool, pub nicless_guaranteed: bool,
    pub remediation_powershell: Option<String>, pub summary: String,
    pub checks: Vec<HyperVPreflightCheckItemDto>,
});

impl From<HyperVPreflightReport> for HyperVPreflightDto {
    fn from(r: HyperVPreflightReport) -> Self {
        let remediation_powershell = (!r.remediation_commands.is_empty()).then(|| r.remediation_commands.join("; "));
        let item = |id: &str, label: &str, ok: bool, detail: String| HyperVPreflightCheckItemDto {
            id: id.to_string(), label: label.to_string(), ok, detail,
        };
        let found = |p: bool| if p { "Installed" } else { "Missing" }.to_string();
        let vm_on = r.vm_platform_enabled && r.computecore_available;
        let guest_ok = r.kernel_image_present && r.initrd_present;
        let checks = vec![
            item("os", "Windows version", r.supported_os, r.os_version.clone()),
            item("vmcompute", "Virtual Machine Platform", vm_on, if vm_on { "On" } else { "Off" }.to_string()),
            item("guest", "VM files", guest_ok, found(guest_ok)),
            item("tor", "Tor", r.tor_binary_present, found(r.tor_binary_present)),
            item("disk", "Payment disk", r.payment_disk_present, if r.payment_disk_present { "Ready" } else { "Not created yet" }.to_string()),
            item("nicless", "Network card", true, "None. All traffic goes over Tor.".to_string()),
        ];
        Self {
            ready: r.ready_to_boot, os_supported: r.supported_os, os_version: r.os_version,
            vm_compute_available: r.vm_platform_enabled, compute_core_dll_found: r.computecore_available,
            guest_kernel_found: r.kernel_image_present, guest_initrd_found: r.initrd_present,
            payment_disk_found: r.payment_disk_present, tor_binary_found: r.tor_binary_present,
            nicless_guaranteed: true, remediation_powershell, summary: r.summary, checks,
        }
    }
}

camel_struct!(pub struct StopDto { pub title: String, pub remedy: String, pub start_again: bool });

impl From<Reason> for StopDto {
    fn from(r: Reason) -> Self {
        Self { title: r.title().to_string(), remedy: r.remedy().to_string(), start_again: r.starts_again() }
    }
}

camel_struct!(pub struct Phase3RuntimeStatusDto {
    pub tor_state: String, pub tor_bootstrap_percent: u8, pub tor_summary: String,
    pub tor_socks_addr: Option<String>, pub tor_binary_path: Option<String>,
    pub cover_traffic_locked_on: bool, pub cover_target_count: usize,
    pub hyperv_preflight: HyperVPreflightDto, pub vm_state: String, pub vm_summary: String,
    pub zkapi_ready: bool, pub tor_stop: Option<StopDto>, pub vm_stop: Option<StopDto>,
    pub vm_last_check: Option<StartupCheck>,
});

impl Phase3RuntimeStatusDto {
    pub fn from_core(tor: TorStatus, cover_locked: bool, cover_targets: usize, preflight: HyperVPreflightReport, vm: VmStatus) -> Self {
        let tor_state = match tor.state {
            TorState::Bootstrapped => "running", TorState::Starting => "bootstrapping",
            TorState::Failed => "error", TorState::Stopped | TorState::Unavailable => "stopped",
        };
        let vm_state = match vm.state {
            VmState::Running => "running", VmState::Starting => "starting",
            VmState::Stopped => "stopped", VmState::Unavailable => "unavailable",
        };
        let zkapi_ready = tor.state == TorState::Bootstrapped && vm.zkapi_ready;
        Self {
            tor_state: tor_state.to_string(), tor_bootstrap_percent: tor.bootstrap_percent,
            tor_summary: tor.summary, tor_socks_addr: tor.socks_addr, tor_binary_path: tor.binary_path,
            cover_traffic_locked_on: cover_locked, cover_target_count: cover_targets,
            hyperv_preflight: HyperVPreflightDto::from(preflight), vm_state: vm_state.to_string(),
            vm_summary: vm.summary, zkapi_ready,
            tor_stop: tor.stop_reason.map(StopDto::from), vm_stop: vm.stop_reason.map(StopDto::from),
            vm_last_check: vm.last_check,
        }
    }
}
