use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::firewall::{FirewallLevel, FirewallPreset, FirewallRewriteMode, FirewallSettingsSnapshot};
use crate::privacy_shield::PrivacyShieldPolicy;
use crate::projects::{ProjectProfile, effective_door_model, merged_private_terms_raw};
use crate::security_profile::{DoorRoute, SecurityProfile};
use crate::spend_guard::{PaymentNetworkId, SpendPolicy};
use crate::storage;
use crate::surplus::{
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SurplusPaymentGuard, SurplusPrivacyLevel, SurplusRouteObjective,
};

pub const DEFAULT_DOOR_PORT: u16 = 8742;
/// Current local wallet terms version required before showing Funds (`WalletTermsGateView.swift`).
pub const CURRENT_WALLET_TERMS_VERSION: u32 = 1;
pub const CURRENT_ANON_FUNDS_TERMS_VERSION: u32 = 1;

/// Generates a fresh one-time Connected App bearer key (`cloak-<64 lowercase hex>`).
pub fn generate_app_api_key() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("cloak-{}", hex::encode(bytes))
}

/// The 32-byte SHA-256 digest of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Computes the 32-byte SHA-256 fingerprint of an API key.
pub fn hash_api_key(key: &str) -> [u8; 32] {
    sha256(key.as_bytes())
}

/// Constant-time byte-slice equality (never short-circuits on first differing byte).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (&x, &y)| acc | (x ^ y)) == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppPolicy {
    pub route: Option<DoorRoute>,
    pub model_override: Option<String>,
    #[serde(default)] pub allowed_alternatives: Vec<DoorRoute>,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")] pub daily_limit_micro_usd: Option<u64>,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")] pub monthly_limit_micro_usd: Option<u64>,
    #[serde(rename = "perRequestLimitMicroUSD", alias = "perRequestLimitMicroUsd")] pub per_request_limit_micro_usd: Option<u64>,
    pub is_paused: bool,
    #[serde(default)] pub pinned_to_menu_bar: bool,
    #[serde(default)] pub local_only: bool,
    /// These apply to structured inference messages routed through Cloak, not the client's own OS permissions.
    #[serde(default)] pub text_replies_only: bool,
    #[serde(default)] pub local_tool_results: bool,
    #[serde(default)] pub lean_local_mode: bool,
    #[serde(default)] pub thinking_budget_tokens: Option<u32>,
    #[serde(default)] pub repetition_guard_enabled: bool,
    #[serde(default)] pub project_id: Option<Uuid>,
}

/// Persisted record for one Connected App. Stores ONLY the SHA-256 hex digest of its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppRecord {
    pub id: Uuid,
    pub name: String,
    pub added_at: DateTime<Utc>,
    pub key_sha256_hex: String,
    /// Only registrations created and owned by `cloak agents wire` are removed by the CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_tool: Option<String>,
    #[serde(default)] pub requests: u64,
    pub last_used: Option<DateTime<Utc>>,
    #[serde(default)] pub policy: ConnectedAppPolicy,
}

impl ConnectedAppRecord {
    pub fn new(name: impl Into<String>, raw_key: &str) -> Self {
        Self {
            id: Uuid::new_v4(), name: name.into(), added_at: Utc::now(),
            key_sha256_hex: hex::encode(hash_api_key(raw_key)),
            cli_tool: None,
            requests: 0, last_used: None,
            // Older records can omit the whole policy or this field. Only new connections start with it on.
            policy: ConnectedAppPolicy { local_tool_results: true, ..Default::default() },
        }
    }

    pub fn matches_key(&self, presented_key: &str) -> bool {
        hex::decode(&self.key_sha256_hex).is_ok_and(|stored| constant_time_eq(&stored, &hash_api_key(presented_key)))
    }

    pub fn to_dto(&self) -> ConnectedAppDto {
        ConnectedAppDto {
            id: self.id, name: self.name.clone(), added_at: self.added_at,
            requests: self.requests, last_used: self.last_used, policy: self.policy.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppDto {
    pub id: Uuid,
    pub name: String,
    pub added_at: DateTime<Utc>,
    pub requests: u64,
    pub last_used: Option<DateTime<Utc>>,
    pub policy: ConnectedAppPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAppResponse {
    pub app: ConnectedAppDto,
    pub one_time_api_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntryDto {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub app_id: Option<Uuid>,
    pub app_name: String,
    pub route: DoorRoute,
    pub model: Option<String>,
    pub endpoint: String,
    pub stage: String,
    pub status_code: u16,
    pub shielded_count: usize,
    pub restored_count: usize,
    pub blocked_secret_kinds: Vec<String>,
    pub error_code: Option<String>,
    pub summary: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub cached_prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub cache_write_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorConnectionCheck {
    pub ok: bool,
    pub status_code: u16,
    pub latency_ms: u64,
    #[serde(default)] pub model_count: usize,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrubPreviewResult {
    pub scrubbed: String,
    pub secret_count: usize,
    pub secret_kinds: Vec<String>,
    pub entity_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnRequest {
    pub route: DoorRoute,
    pub model: Option<String>,
    pub prompt: String,
    #[serde(default)] pub system_prompt: Option<String>,
    pub use_rag: bool,
    #[serde(default)] pub allow_degraded_neural: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnResponse {
    pub answer: String,
    pub route: DoorRoute,
    pub model: String,
    pub shielded_count: usize,
    pub restored_count: usize,
    pub blocked_secret_kinds: Vec<String>,
    #[serde(default)] pub citations: Vec<crate::rag::RagCitation>,
    #[serde(default)] pub attestation_summary: Option<String>,
    #[serde(default)] pub neural_pii_blocked: bool,
    #[serde(default)] pub degraded_privacy_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRulePatch {
    pub block_secrets: Option<bool>,
    #[serde(rename = "tripwireHUD", alias = "tripwireHud")] pub tripwire_hud: Option<bool>,
    pub mask_entities: Option<bool>,
    #[serde(rename = "neuralPII", alias = "neuralPii")] pub neural_pii: Option<bool>,
    #[serde(rename = "neuralPIIFailurePolicyIsBlock", alias = "neuralPiiFailurePolicyIsBlock")]
    pub neural_pii_failure_policy_is_block: Option<bool>,
    pub spend_guard_enabled: Option<bool>,
    pub rewrite_mode: Option<FirewallRewriteMode>,
    pub token_tor: Option<bool>,
    pub near_tor: Option<bool>,
    pub near_require_signature: Option<bool>,
    pub cover: Option<bool>,
    pub clipboard_secret_guard: Option<bool>,
    pub boundless_attribution: Option<bool>,
    pub prime_tor: Option<bool>,
    pub private_words: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicyDto {
    pub enabled: bool,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")] pub daily_limit_micro_usd: u64,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")] pub monthly_limit_micro_usd: Option<u64>,
    #[serde(rename = "perCallLimitMicroUSD", alias = "perCallLimitMicroUsd")] pub per_call_limit_micro_usd: u64,
    pub allowed_networks: Vec<PaymentNetworkId>,
    pub allowed_providers: Vec<String>,
    pub allowed_recipients: Vec<String>,
}

impl From<&SpendPolicy> for SpendPolicyDto {
    fn from(p: &SpendPolicy) -> Self {
        Self {
            enabled: p.enabled, daily_limit_micro_usd: p.daily_limit_micro_usd,
            monthly_limit_micro_usd: p.monthly_limit_micro_usd, per_call_limit_micro_usd: p.per_call_limit_micro_usd,
            allowed_networks: p.allowed_networks.iter().copied().collect(),
            allowed_providers: p.allowed_providers.iter().cloned().collect(),
            allowed_recipients: p.allowed_recipients.iter().cloned().collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicyPatch {
    pub enabled: Option<bool>,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")] pub daily_limit_micro_usd: Option<u64>,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")] pub monthly_limit_micro_usd: Option<Option<u64>>,
    #[serde(rename = "perCallLimitMicroUSD", alias = "perCallLimitMicroUsd")] pub per_call_limit_micro_usd: Option<u64>,
    pub allowed_networks: Option<Vec<PaymentNetworkId>>,
    pub allowed_providers: Option<Vec<String>>,
    pub allowed_recipients: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceTopUpGuard {
    pub address: String,
    pub amount_micro_usd: u64,
    pub started_at_unix: u64,
    pub expires_at_unix: u64,
    #[serde(default)] pub before_usdc_micro_usd: Option<u64>,
    #[serde(default)] pub before_credit_micro_usd: Option<u64>,
}

/// Persisted core Cloak configuration stored in an owner-only JSON file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloakConfig {
    pub firewall_snapshot: FirewallSettingsSnapshot,
    pub door_port: u16,
    pub door_paused: bool,
    pub default_route: DoorRoute,
    pub default_model: String,
    pub smart_auto_failover: bool,
    #[serde(default)] pub smart_private_preset: SmartPrivatePreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_backup_plan: Option<CloudBackupPlan>,
    pub private_words: String,
    pub spend_policy: SpendPolicy,
    #[serde(default)] pub local_server_url: Option<String>,
    #[serde(default)] pub local_voice_auto_speak: bool,
    #[serde(default)] pub local_use_downloaded_voice: bool,
    #[serde(default)] pub neural_pii: bool,
    #[serde(default)] pub welcomed: bool,
    #[serde(default)] pub completed_coding_agent_quickstart: bool,
    #[serde(default)] pub chat_models: BTreeMap<DoorRoute, String>,
    #[serde(default)] pub response_effort: ResponseEffort,
    #[serde(default)] pub door_model: String,
    #[serde(default)] pub venice_all_tiers: bool,
    #[serde(default)] pub venice_pays: VenicePays,
    #[serde(default)] pub proof_freshness: ProofFreshness,
    #[serde(default)] pub free_memory: FreeMemory,
    #[serde(default = "default_quick_bar_shortcut")] pub quick_bar_shortcut: Option<String>,
    #[serde(default)] pub check_updates_automatically: bool,
    #[serde(default)] pub unfiltered_local: bool,
    #[serde(default)] pub project_profiles: Vec<ProjectProfile>,
    #[serde(default)] pub active_project_id: Option<Uuid>,
    #[serde(default)] pub near_share_traces: bool,
    #[serde(default)] pub local_use_memory: bool,
    #[serde(default)] pub local_sync_hermes_memory: bool,
    #[serde(default)] pub local_share_machine_info: bool,
    #[serde(default)] pub wallet_terms_version: u32,
    #[serde(default)] pub wallet_terms_accepted_at: Option<String>,
    #[serde(default)] pub anon_funds_terms_version: u32,
    #[serde(default)] pub anon_funds_terms_accepted_at: Option<String>,
    #[serde(default)] pub offline_data_levels: BTreeMap<String, u8>,
    #[serde(default)] pub auto_withdraw_before_expiry: bool,
    #[serde(default)] pub deposit_expires: Option<u64>,
    #[serde(default = "default_surplus_privacy_level")] pub surplus_privacy_level: SurplusPrivacyLevel,
    #[serde(default = "default_true_flag")] pub surplus_require_zdr: bool,
    #[serde(default = "default_true_flag")] pub surplus_trusted_only: bool,
    #[serde(default)] pub surplus_route_objective: SurplusRouteObjective,
    #[serde(default)] pub surplus_min_discount_pct: Option<u8>,
    #[serde(default)] pub surplus_provider_pin: Option<String>,
    #[serde(default = "default_surplus_max_turn_micro_usd")] pub surplus_max_turn_micro_usd: u64,
    #[serde(default)] pub surplus_prefer_permit2_upto: bool,
    #[serde(default)] pub surplus_uncertain_payment: Option<SurplusPaymentGuard>,
    #[serde(default)] pub venice_uncertain_top_up: Option<VeniceTopUpGuard>,
    #[serde(default)] pub local_use_ai_profile: bool,
    #[serde(default)] pub prime_tor: bool,
    #[serde(default)] pub prime_team_id: Option<String>,
    #[serde(default = "default_true_flag")] pub prime_show_gateway_models: bool,
    #[serde(default)] pub openrouter_require_zdr: bool,
    #[serde(default)] pub openrouter_allowed_hosts: Vec<String>,
    #[serde(default)] pub openrouter_attribution: bool,
    #[serde(default)] pub malibu_attribution: bool,
    #[serde(default = "default_true_flag")] pub engy_require_zdr: bool,
    #[serde(default)] pub engy_allowed_regions: Vec<String>,
    #[serde(default)] pub engy_request_toploc: bool,
    #[serde(default)] pub chutes_e2ee_enabled: bool,
    #[serde(default)] pub orbio_tor: bool,
    #[serde(default)] pub pearl_residency: crate::pearl::PearlResidency,
    #[serde(default)] pub pearl_custom_base_url: Option<String>,
    #[serde(default)] pub pearl_tor: bool,
    #[serde(default)] pub blackthorn_connection_mode: crate::blackthorn::BlackthornConnectionMode,
    #[serde(default = "default_blackthorn_port")] pub blackthorn_port: u16,
    #[serde(default)] pub blackthorn_tor: bool,
    #[serde(default = "default_true_flag")] pub blackthorn_require_attestation: bool,
    #[serde(default)] pub gray_routing_mode: crate::gray::GrayRoutingMode,
    #[serde(default = "default_true_flag")] pub gray_trusted_hosts: bool,
    #[serde(default)] pub gray_exclude_relay_changes: bool,
    #[serde(default)] pub gray_via_tor: bool,
    #[serde(default)] pub gray_pin_ref: Option<String>,
    #[serde(default)] pub fireworks_residency: crate::fireworks::FireworksResidency,
    #[serde(default)] pub offline_session_enforced: bool,
    #[serde(default)] pub paranoid_mode_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub paranoid_saved_posture: Option<ParanoidSavedPosture>,
    #[serde(skip)] pub config_load_error: Option<String>,
    #[serde(skip)] pub quarantined_config_path: Option<PathBuf>,
}

/// Snapshot of user posture saved before enabling Paranoid Mode so turning it off restores cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParanoidSavedPosture {
    pub security_profile: SecurityProfile,
    pub token_tor: bool,
    pub cover: bool,
    pub rewrite_mode: FirewallRewriteMode,
    pub boundless_attribution: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProofFreshness { EveryMessage, #[default] TenMinutes, OneHour }

impl ProofFreshness {
    pub fn seconds(self) -> u64 {
        match self { Self::EveryMessage => 0, Self::TenMinutes => 600, Self::OneHour => 3600 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VenicePays { #[default] Wallet, Key }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SmartPrivatePreset { Fast, #[default] Coding, Reasoning }

impl SmartPrivatePreset {
    pub const fn backup_routes(self) -> [DoorRoute; 4] {
        use DoorRoute::{Near, Tempo, Venice, Zkapi};
        match self {
            Self::Fast => [Near, Venice, Tempo, Zkapi],
            Self::Coding => [Near, Tempo, Venice, Zkapi],
            Self::Reasoning => [Zkapi, Near, Tempo, Venice],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloudBackup {
    pub route: DoorRoute,
    pub weight: u8,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloudBackupPlan {
    pub tiers: [Vec<CloudBackup>; 2],
    pub weighted: [bool; 2],
}

impl From<SmartPrivatePreset> for CloudBackupPlan {
    fn from(preset: SmartPrivatePreset) -> Self {
        let [a, b, c, d] = preset.backup_routes().map(|route| CloudBackup { route, weight: 1 });
        Self { tiers: [vec![a, b], vec![c, d]], weighted: [false; 2] }
    }
}

impl Default for CloudBackupPlan {
    fn default() -> Self {
        SmartPrivatePreset::default().into()
    }
}

impl CloudBackupPlan {
    pub fn is_valid(&self) -> bool {
        let mut expected = SmartPrivatePreset::default().backup_routes().to_vec();
        for item in self.tiers.iter().flatten() {
            let Some(index) = expected.iter().position(|&route| route == item.route) else { return false };
            if !(1..=5).contains(&item.weight) {
                return false;
            }
            expected.swap_remove(index);
        }
        expected.is_empty()
    }
}

fn default_quick_bar_shortcut() -> Option<String> { Some("Alt+Space".to_string()) }
fn default_true_flag() -> bool { true }
fn default_blackthorn_port() -> u16 { crate::blackthorn::BLACKTHORN_DEFAULT_PORT }
fn default_surplus_privacy_level() -> SurplusPrivacyLevel { SurplusPrivacyLevel::ZeroRetention }
fn default_surplus_max_turn_micro_usd() -> u64 { SURPLUS_DEFAULT_MAX_TURN_MICRO_USD }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FreeMemory { #[default] TwoMinutes, FiveMinutes, FifteenMinutes, OneHour, Never }

impl FreeMemory {
    pub fn after(self) -> Option<std::time::Duration> {
        let mins = match self {
            Self::TwoMinutes => 2, Self::FiveMinutes => 5, Self::FifteenMinutes => 15, Self::OneHour => 60, Self::Never => return None,
        };
        Some(std::time::Duration::from_secs(mins * 60))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseEffort { Low, #[default] Medium, High }

impl Default for CloakConfig {
    fn default() -> Self {
        Self {
            firewall_snapshot: FirewallSettingsSnapshot::fresh_defaults(),
            door_port: DEFAULT_DOOR_PORT, door_paused: false,
            default_route: DoorRoute::Local, default_model: "cloak-local".into(),
            smart_auto_failover: false, smart_private_preset: SmartPrivatePreset::Coding, cloud_backup_plan: None,
            private_words: String::new(), spend_policy: SpendPolicy::enabled_defaults(),
            local_server_url: None, local_voice_auto_speak: false, local_use_downloaded_voice: false,
            neural_pii: false, welcomed: false, completed_coding_agent_quickstart: false,
            chat_models: BTreeMap::new(), response_effort: ResponseEffort::Medium, door_model: String::new(),
            venice_all_tiers: false, venice_pays: VenicePays::Wallet, proof_freshness: ProofFreshness::TenMinutes,
            free_memory: FreeMemory::TwoMinutes, quick_bar_shortcut: default_quick_bar_shortcut(),
            check_updates_automatically: false, unfiltered_local: false,
            project_profiles: Vec::new(), active_project_id: None,
            near_share_traces: false, local_use_memory: false, local_sync_hermes_memory: false,
            local_share_machine_info: false, wallet_terms_version: 0, wallet_terms_accepted_at: None,
            anon_funds_terms_version: 0, anon_funds_terms_accepted_at: None,
            offline_data_levels: BTreeMap::new(), auto_withdraw_before_expiry: false, deposit_expires: None,
            surplus_privacy_level: default_surplus_privacy_level(), surplus_require_zdr: true,
            surplus_trusted_only: true, surplus_route_objective: SurplusRouteObjective::Price,
            surplus_min_discount_pct: None, surplus_provider_pin: None,
            surplus_max_turn_micro_usd: SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, surplus_prefer_permit2_upto: false,
            surplus_uncertain_payment: None, venice_uncertain_top_up: None, local_use_ai_profile: false,
            prime_tor: false, prime_team_id: None, prime_show_gateway_models: true,
            openrouter_require_zdr: false, openrouter_allowed_hosts: Vec::new(), openrouter_attribution: false,
            malibu_attribution: false, engy_require_zdr: true, engy_allowed_regions: Vec::new(),
            engy_request_toploc: false, chutes_e2ee_enabled: false, orbio_tor: false,
            pearl_residency: crate::pearl::PearlResidency::Global, pearl_custom_base_url: None, pearl_tor: false,
            blackthorn_connection_mode: crate::blackthorn::BlackthornConnectionMode::DirectCvm,
            blackthorn_port: default_blackthorn_port(), blackthorn_tor: false, blackthorn_require_attestation: true,
            gray_routing_mode: crate::gray::GrayRoutingMode::Standard, gray_trusted_hosts: true,
            gray_exclude_relay_changes: false, gray_via_tor: false, gray_pin_ref: None,
            fireworks_residency: crate::fireworks::FireworksResidency::Global,
            offline_session_enforced: false, paranoid_mode_enabled: false, paranoid_saved_posture: None,
            config_load_error: None, quarantined_config_path: None,
        }
    }
}

macro_rules! set_opt {
    ($($dst:expr => $src:expr),* $(,)?) => {
        $(if let Some(v) = $src { $dst = v; })*
    };
}

impl CloakConfig {
    pub fn cloud_backups(&self) -> CloudBackupPlan {
        self.cloud_backup_plan.as_ref().filter(|p| p.is_valid()).cloned().unwrap_or_else(|| self.smart_private_preset.into())
    }

    pub fn default_path() -> PathBuf {
        storage::default_data_dir().join("config.json")
    }

    /// Fail-closed default used when an existing `config.json` fails to read or parse (`WL6`/`CMN-5`).
    pub fn fail_closed_default(reason: String, quarantined: Option<PathBuf>) -> Self {
        Self {
            firewall_snapshot: FirewallSettingsSnapshot::fail_closed_defaults(),
            default_route: DoorRoute::Local,
            config_load_error: Some(reason),
            quarantined_config_path: quarantined,
            ..Self::default()
        }
    }

    pub fn is_corrupt_fail_closed(&self) -> bool { self.config_load_error.is_some() }

    pub fn acknowledge_corrupt_config(&mut self) -> Option<PathBuf> {
        self.config_load_error = None;
        self.quarantined_config_path.take()
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Self>(&bytes) {
                Ok(mut cfg) => {
                    cfg.enforce_paranoid_locks();
                    cfg
                }
                Err(err) => {
                    let backup = storage::quarantine_corrupt_file(path, &bytes, "config");
                    Self::fail_closed_default(format!("Could not parse {}: {err}", path.display()), backup)
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => Self::fail_closed_default(format!("Could not read {}: {err}", path.display()), None),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(reason) = &self.config_load_error {
            return Err(std::io::Error::other(format!(
                "Refusing to overwrite unreadable config until acknowledged ({reason})."
            )));
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        storage::write_owner_only_atomically(path, &bytes)
    }

    pub fn security_profile(&self) -> SecurityProfile {
        self.firewall_snapshot.security_profile
    }

    /// Returns the runtime-enforced security profile, coercing to `LocalOnly` whenever
    /// an Offline Session is active and locking to `AnonCloud` whenever Paranoid Mode is active.
    pub fn effective_security_profile(&self) -> SecurityProfile {
        if self.offline_session_enforced {
            SecurityProfile::LocalOnly
        } else if self.paranoid_mode_enabled {
            SecurityProfile::AnonCloud
        } else {
            self.security_profile()
        }
    }

    /// Re-applies all Paranoid Mode hard locks whenever `paranoid_mode_enabled` is true.
    pub fn enforce_paranoid_locks(&mut self) {
        if !self.paranoid_mode_enabled {
            return;
        }
        self.firewall_snapshot.security_profile = SecurityProfile::AnonCloud;
        self.firewall_snapshot.token_tor = true;
        self.firewall_snapshot.cover = true;
        self.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Review;
        self.firewall_snapshot.boundless_attribution = false;
        if !SecurityProfile::AnonCloud.allows_route(self.default_route) {
            self.default_route = DoorRoute::Local;
        }
    }

    /// Toggles Paranoid Mode on or off, saving the prior posture on enable and restoring it on disable.
    pub fn set_paranoid_mode(&mut self, enabled: bool) {
        if enabled {
            if !self.paranoid_mode_enabled {
                self.paranoid_saved_posture = Some(ParanoidSavedPosture {
                    security_profile: self.firewall_snapshot.security_profile,
                    token_tor: self.firewall_snapshot.token_tor,
                    cover: self.firewall_snapshot.cover,
                    rewrite_mode: self.firewall_snapshot.rewrite_mode,
                    boundless_attribution: self.firewall_snapshot.boundless_attribution,
                });
                self.paranoid_mode_enabled = true;
            }
            self.enforce_paranoid_locks();
        } else {
            self.paranoid_mode_enabled = false;
            if let Some(saved) = self.paranoid_saved_posture.take() {
                self.firewall_snapshot.security_profile = saved.security_profile;
                self.firewall_snapshot.token_tor = saved.token_tor;
                self.firewall_snapshot.cover = saved.cover;
                self.firewall_snapshot.rewrite_mode = saved.rewrite_mode;
                self.firewall_snapshot.boundless_attribution =
                    saved.boundless_attribution && saved.security_profile.allows_boundless_attribution();
                if saved.security_profile == SecurityProfile::AnonCloud {
                    self.firewall_snapshot.token_tor = true;
                    self.firewall_snapshot.cover = true;
                    if self.firewall_snapshot.rewrite_mode == FirewallRewriteMode::Off {
                        self.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Review;
                    }
                }
            }
        }
    }

    /// Validates and applies a `SecurityProfile` transition, refusing changes away from `AnonCloud`
    /// while Paranoid Mode is active.
    pub fn try_set_security_profile(&mut self, profile: SecurityProfile) -> Result<(), &'static str> {
        if self.paranoid_mode_enabled && profile != SecurityProfile::AnonCloud {
            return Err("Connections are locked to Anonymous Cloud (Tor) while Paranoid Mode is on. Turn off Paranoid Mode first.");
        }
        self.set_security_profile(profile);
        Ok(())
    }

    /// Rejects any firewall patch that would weaken Tor, cover traffic, prompt rewriting,
    /// or attribution headers while Paranoid Mode is active.
    pub fn validate_firewall_patch(&self, patch: &FirewallRulePatch) -> Result<(), &'static str> {
        if !self.paranoid_mode_enabled {
            return Ok(());
        }
        if matches!(patch.rewrite_mode, Some(FirewallRewriteMode::Off | FirewallRewriteMode::Automatic)) {
            return Err("Prompt rewriting stays locked to Review before sending while Paranoid Mode is on.");
        }
        if patch.token_tor == Some(false) {
            return Err("Tor routing stays on while Paranoid Mode is on.");
        }
        if patch.cover == Some(false) {
            return Err("Cover traffic stays on while Paranoid Mode is on.");
        }
        if patch.boundless_attribution == Some(true) {
            return Err("Boundless attribution stays off while Paranoid Mode is on.");
        }
        Ok(())
    }

    pub fn set_security_profile(&mut self, profile: SecurityProfile) {
        if self.paranoid_mode_enabled {
            self.enforce_paranoid_locks();
            return;
        }
        self.firewall_snapshot.security_profile = profile;
        if profile == SecurityProfile::AnonCloud {
            self.firewall_snapshot.token_tor = true;
            self.firewall_snapshot.cover = true;
        }
        if !profile.allows_boundless_attribution() {
            self.firewall_snapshot.boundless_attribution = false;
        }
    }

    pub fn apply_firewall_preset(&mut self, preset: FirewallPreset) {
        self.firewall_snapshot = FirewallLevel::applying(preset, &self.firewall_snapshot);
        self.spend_policy.enabled = self.firewall_snapshot.spend_guard_enabled;
        self.enforce_paranoid_locks();
    }

    pub fn apply_firewall_patch(&mut self, patch: FirewallRulePatch) {
        let f = &mut self.firewall_snapshot;
        set_opt!(
            f.block_secrets => patch.block_secrets,
            f.tripwire_hud => patch.tripwire_hud,
            f.mask_entities => patch.mask_entities,
            self.neural_pii => patch.neural_pii,
            f.neural_pii_failure_policy_is_block => patch.neural_pii_failure_policy_is_block,
            f.rewrite_mode => patch.rewrite_mode,
            f.token_tor => patch.token_tor,
            f.near_tor => patch.near_tor,
            f.near_require_signature => patch.near_require_signature,
            f.cover => patch.cover,
            f.clipboard_secret_guard => patch.clipboard_secret_guard,
            self.prime_tor => patch.prime_tor,
            self.private_words => patch.private_words,
        );
        if let Some(v) = patch.spend_guard_enabled {
            self.firewall_snapshot.spend_guard_enabled = v;
            self.spend_policy.enabled = v;
        }
        if let Some(v) = patch.boundless_attribution {
            self.firewall_snapshot.boundless_attribution =
                v && self.firewall_snapshot.security_profile.allows_boundless_attribution();
        }
        self.enforce_paranoid_locks();
    }

    pub fn apply_spend_policy_patch(&mut self, patch: SpendPolicyPatch) {
        set_opt!(
            self.spend_policy.daily_limit_micro_usd => patch.daily_limit_micro_usd,
            self.spend_policy.monthly_limit_micro_usd => patch.monthly_limit_micro_usd,
            self.spend_policy.per_call_limit_micro_usd => patch.per_call_limit_micro_usd,
        );
        if let Some(enabled) = patch.enabled {
            self.spend_policy.enabled = enabled;
            self.firewall_snapshot.spend_guard_enabled = enabled;
        }
        if let Some(nets) = patch.allowed_networks {
            self.spend_policy.allowed_networks = nets.into_iter().collect();
        }
        if let Some(providers) = patch.allowed_providers {
            self.spend_policy.allowed_providers = providers.into_iter().map(|s| s.to_lowercase()).collect();
        }
        if let Some(recipients) = patch.allowed_recipients {
            self.spend_policy.allowed_recipients = recipients.into_iter().map(|s| s.to_lowercase()).collect();
        }
    }

    pub fn active_project(&self) -> Option<&ProjectProfile> {
        self.project_by_id(self.active_project_id?)
    }

    pub fn project_by_id(&self, id: Uuid) -> Option<&ProjectProfile> {
        self.project_profiles.iter().find(|p| p.id == id)
    }

    pub fn resolved_project(&self, project_id: Option<Uuid>) -> Option<&ProjectProfile> {
        project_id.map_or_else(|| self.active_project(), |id| self.project_by_id(id))
    }

    pub fn effective_private_words(&self, project_id: Option<Uuid>) -> String {
        merged_private_terms_raw(&self.private_words, self.resolved_project(project_id))
    }

    pub fn effective_door_model(&self, project_id: Option<Uuid>) -> String {
        effective_door_model(&self.door_model, self.resolved_project(project_id))
    }

    pub fn wallet_terms_accepted(&self) -> bool {
        self.wallet_terms_version >= CURRENT_WALLET_TERMS_VERSION
    }

    pub fn anon_funds_terms_accepted(&self) -> bool {
        self.anon_funds_terms_version >= CURRENT_ANON_FUNDS_TERMS_VERSION
    }

    pub fn privacy_shield_policy(&self) -> PrivacyShieldPolicy {
        self.privacy_shield_policy_for_project(None)
    }

    pub fn privacy_shield_policy_for_project(&self, project_id: Option<Uuid>) -> PrivacyShieldPolicy {
        let merged = self.effective_private_words(project_id);
        PrivacyShieldPolicy {
            block_secrets: self.firewall_snapshot.block_secrets,
            mask_entities: self.firewall_snapshot.mask_entities,
            neural_pii: self.neural_pii,
            neural_pii_failure_policy: if self.firewall_snapshot.neural_pii_failure_policy_is_block {
                crate::privacy_shield::NeuralPIIFailurePolicy::Block
            } else {
                crate::privacy_shield::NeuralPIIFailurePolicy::AllowDegradedRegexOnly
            },
            private_terms: PrivacyShieldPolicy::parse_private_terms(&merged),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_format_and_constant_time_verification() {
        let key = generate_app_api_key();
        assert!(key.starts_with("cloak-") && key.len() == 70 && key[6..].bytes().all(|b| b.is_ascii_hexdigit()));
        let app = ConnectedAppRecord::new("Claude Code", &key);
        assert!(app.matches_key(&key) && !app.matches_key("cloak-0000"));
        assert!(!serde_json::to_string(&app).unwrap().contains(&key));
        // WL6 / CMN-5: corrupt config fails closed to LocalOnly, quarantines, and refuses overwrite
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        fs::write(&cfg_path, b"{corrupt-json").unwrap();
        let mut loaded = CloakConfig::load_or_default(&cfg_path);
        assert!(loaded.is_corrupt_fail_closed() && loaded.security_profile() == SecurityProfile::LocalOnly);
        assert!(loaded.quarantined_config_path.as_ref().is_some_and(|p| p.exists()));
        assert!(loaded.save(&cfg_path).is_err() && fs::read(&cfg_path).unwrap() == b"{corrupt-json");
        assert!(loaded.acknowledge_corrupt_config().is_some() && !loaded.is_corrupt_fail_closed());
        assert!(loaded.save(&cfg_path).is_ok());
    }

    #[test]
    fn corrupt_config_quarantines_and_fails_closed_to_local_only_and_anon_cloud_enforces_tor_cover() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        fs::write(&cfg_path, b"{truncated-config").unwrap();
        let loaded = CloakConfig::load_or_default(&cfg_path);
        assert_eq!(loaded.security_profile(), SecurityProfile::LocalOnly);
        assert_eq!(loaded.default_route, DoorRoute::Local);
        let quarantined = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains("corrupt"));
        assert!(quarantined, "corrupt config.json should be quarantined");

        let mut cfg = CloakConfig::default();
        cfg.firewall_snapshot.token_tor = false;
        cfg.firewall_snapshot.cover = false;
        cfg.firewall_snapshot.boundless_attribution = true;
        cfg.set_security_profile(SecurityProfile::AnonCloud);
        assert!(cfg.firewall_snapshot.token_tor);
        assert!(cfg.firewall_snapshot.cover);
        assert!(!cfg.firewall_snapshot.boundless_attribution);
    }

    #[test]
    fn effective_security_profile_coerces_to_local_only_when_offline_enforced() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::PrivateCloud);
        cfg.offline_session_enforced = true;
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::LocalOnly);
        cfg.set_security_profile(SecurityProfile::AnonCloud);
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::LocalOnly);
        cfg.offline_session_enforced = false;
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::AnonCloud);
    }

    #[test]
    fn paranoid_mode_hard_locks_posture_rejects_downgrades_and_restores_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");

        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.firewall_snapshot.token_tor = false;
        cfg.firewall_snapshot.cover = false;
        cfg.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Off;
        cfg.firewall_snapshot.boundless_attribution = true;

        cfg.set_paranoid_mode(true);
        assert!(cfg.paranoid_mode_enabled);
        assert_eq!(cfg.security_profile(), SecurityProfile::AnonCloud);
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::AnonCloud);
        assert!(cfg.firewall_snapshot.token_tor);
        assert!(cfg.firewall_snapshot.cover);
        assert_eq!(cfg.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Review);
        assert!(!cfg.firewall_snapshot.boundless_attribution);

        cfg.set_paranoid_mode(true);
        assert_eq!(
            cfg.paranoid_saved_posture.as_ref().map(|s| s.security_profile),
            Some(SecurityProfile::PrivateCloud)
        );

        assert!(cfg.try_set_security_profile(SecurityProfile::PrivateCloud).is_err());
        assert!(cfg.try_set_security_profile(SecurityProfile::LocalOnly).is_err());
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        assert_eq!(cfg.security_profile(), SecurityProfile::AnonCloud);

        for bad_patch in [
            FirewallRulePatch { cover: Some(false), ..Default::default() },
            FirewallRulePatch { token_tor: Some(false), ..Default::default() },
            FirewallRulePatch { rewrite_mode: Some(FirewallRewriteMode::Off), ..Default::default() },
            FirewallRulePatch { rewrite_mode: Some(FirewallRewriteMode::Automatic), ..Default::default() },
            FirewallRulePatch { boundless_attribution: Some(true), ..Default::default() },
        ] {
            assert!(cfg.validate_firewall_patch(&bad_patch).is_err());
            cfg.apply_firewall_patch(bad_patch);
            assert!(cfg.firewall_snapshot.cover);
            assert!(cfg.firewall_snapshot.token_tor);
            assert_eq!(cfg.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Review);
            assert!(!cfg.firewall_snapshot.boundless_attribution);
        }

        cfg.offline_session_enforced = true;
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::LocalOnly);
        cfg.offline_session_enforced = false;
        assert_eq!(cfg.effective_security_profile(), SecurityProfile::AnonCloud);

        cfg.save(&cfg_path).unwrap();
        let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        raw["firewallSnapshot"]["securityProfile"] = serde_json::json!("privateCloud");
        raw["firewallSnapshot"]["cover"] = serde_json::json!(false);
        raw["firewallSnapshot"]["tokenTor"] = serde_json::json!(false);
        raw["firewallSnapshot"]["rewriteMode"] = serde_json::json!("off");
        fs::write(&cfg_path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let mut reloaded = CloakConfig::load_or_default(&cfg_path);
        assert!(reloaded.paranoid_mode_enabled);
        assert_eq!(reloaded.security_profile(), SecurityProfile::AnonCloud);
        assert!(reloaded.firewall_snapshot.cover);
        assert!(reloaded.firewall_snapshot.token_tor);
        assert_eq!(reloaded.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Review);

        reloaded.set_paranoid_mode(false);
        assert!(!reloaded.paranoid_mode_enabled);
        assert!(reloaded.paranoid_saved_posture.is_none());
        assert_eq!(reloaded.security_profile(), SecurityProfile::PrivateCloud);
        assert!(!reloaded.firewall_snapshot.token_tor);
        assert!(!reloaded.firewall_snapshot.cover);
        assert_eq!(reloaded.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Off);
        assert!(reloaded.firewall_snapshot.boundless_attribution);
    }
}
