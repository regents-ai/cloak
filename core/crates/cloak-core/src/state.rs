use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::firewall::{
    FirewallLevel, FirewallPreset, FirewallRewriteMode, FirewallSettingsSnapshot,
};
use crate::privacy_shield::PrivacyShieldPolicy;
use crate::projects::{ProjectProfile, effective_door_model, merged_private_terms_raw};
use crate::security_profile::{DoorRoute, SecurityProfile};
use crate::spend_guard::{PaymentNetworkId, SpendPolicy};
use crate::storage;
use crate::surplus::{
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SurplusPaymentGuard, SurplusPrivacyLevel,
    SurplusRouteObjective,
};

pub const DEFAULT_DOOR_PORT: u16 = 8742;
/// Current local wallet terms version required before showing Funds (`WalletTermsGateView.swift`).
pub const CURRENT_WALLET_TERMS_VERSION: u32 = 1;

/// Generates a fresh one-time Connected App bearer key (`cloak-<64 lowercase hex>`).
/// Only its SHA-256 hash should ever be persisted.
pub fn generate_app_api_key() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("cloak-{}", hex::encode(bytes))
}

/// The 32-byte SHA-256 digest of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Computes the 32-byte SHA-256 fingerprint of an API key.
pub fn hash_api_key(key: &str) -> [u8; 32] {
    sha256(key.as_bytes())
}

/// Constant-time byte-slice equality (never short-circuits on first differing byte).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Per-app routing, pause, and spending overrides persisted alongside a Connected App.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppPolicy {
    pub route: Option<DoorRoute>,
    pub model_override: Option<String>,
    #[serde(default)]
    pub allowed_alternatives: Vec<DoorRoute>,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")]
    pub daily_limit_micro_usd: Option<u64>,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")]
    pub monthly_limit_micro_usd: Option<u64>,
    #[serde(rename = "perRequestLimitMicroUSD", alias = "perRequestLimitMicroUsd")]
    pub per_request_limit_micro_usd: Option<u64>,
    pub is_paused: bool,
    /// Shows the app's private cloud switch in the tray (the Mac's menu bar).
    #[serde(default)]
    pub pinned_to_menu_bar: bool,
    /// Sends the app's requests to the local model without losing its cloud rules.
    #[serde(default)]
    pub local_only: bool,
    /// Optional saved project pinned to this app (overrides the active global project for private terms).
    #[serde(default)]
    pub project_id: Option<Uuid>,
}

/// Internal persisted record for one Connected App. Stores ONLY the SHA-256 hex digest
/// of its one-time key — never the plaintext key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppRecord {
    pub id: Uuid,
    pub name: String,
    pub added_at: DateTime<Utc>,
    pub key_sha256_hex: String,
    #[serde(default)]
    pub requests: u64,
    pub last_used: Option<DateTime<Utc>>,
    #[serde(default)]
    pub policy: ConnectedAppPolicy,
}

impl ConnectedAppRecord {
    pub fn new(name: impl Into<String>, raw_key: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            added_at: Utc::now(),
            key_sha256_hex: hex::encode(hash_api_key(raw_key)),
            requests: 0,
            last_used: None,
            policy: ConnectedAppPolicy::default(),
        }
    }

    pub fn matches_key(&self, presented_key: &str) -> bool {
        let Ok(stored) = hex::decode(&self.key_sha256_hex) else {
            return false;
        };
        let presented = hash_api_key(presented_key);
        constant_time_eq(&stored, &presented)
    }

    pub fn to_dto(&self) -> ConnectedAppDto {
        ConnectedAppDto {
            id: self.id,
            name: self.name.clone(),
            added_at: self.added_at,
            requests: self.requests,
            last_used: self.last_used,
            policy: self.policy.clone(),
        }
    }
}

/// Public IPC DTO for one Connected App (structurally omits key hash and raw key).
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

/// Response from `create_connected_app(name)` returning the one-time bearer key once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAppResponse {
    pub app: ConnectedAppDto,
    pub one_time_api_key: String,
}

/// Structurally redacted "What Cloak blocked or sent" receipt for Connected Apps.
/// Never contains raw secrets or unredacted prompt text.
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
}

/// Result of testing live loopback connectivity (`test_door_connection`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorConnectionCheck {
    pub ok: bool,
    pub status_code: u16,
    pub latency_ms: u64,
    pub summary: String,
}

/// Result of `scrub_preview(text, maskEntities)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrubPreviewResult {
    pub scrubbed: String,
    pub secret_count: usize,
    pub secret_kinds: Vec<String>,
    pub entity_count: usize,
}

/// Request DTO for `send_chat_turn`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnRequest {
    pub route: DoorRoute,
    pub model: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub use_rag: bool,
    /// Explicitly allow a single turn to proceed regex-only when Smart masking (Neural PII)
    /// is enabled but unavailable (`docs/windows-plan.md` row 22).
    #[serde(default)]
    pub allow_degraded_neural: bool,
}

/// Response DTO for `send_chat_turn`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnResponse {
    pub answer: String,
    pub route: DoorRoute,
    pub model: String,
    pub shielded_count: usize,
    pub restored_count: usize,
    pub blocked_secret_kinds: Vec<String>,
    #[serde(default)]
    pub citations: Vec<crate::rag::RagCitation>,
    #[serde(default)]
    pub attestation_summary: Option<String>,
    /// True when the turn was blocked before sending because Smart masking (Neural PII)
    /// is enabled in Block mode but the on-device model is unavailable.
    #[serde(default)]
    pub neural_pii_blocked: bool,
    /// Non-empty when Smart masking was enabled and unavailable, and this turn proceeded
    /// in degraded regex-only mode (either via policy or explicit user confirmation).
    #[serde(default)]
    pub degraded_privacy_reason: Option<String>,
}

/// Patch DTO for `update_firewall_rule(patch)` matching `docs/windows-plan.md` Section 3.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRulePatch {
    pub block_secrets: Option<bool>,
    #[serde(rename = "tripwireHUD", alias = "tripwireHud")]
    pub tripwire_hud: Option<bool>,
    pub mask_entities: Option<bool>,
    #[serde(rename = "neuralPII", alias = "neuralPii")]
    pub neural_pii: Option<bool>,
    #[serde(
        rename = "neuralPIIFailurePolicyIsBlock",
        alias = "neuralPiiFailurePolicyIsBlock"
    )]
    pub neural_pii_failure_policy_is_block: Option<bool>,
    pub spend_guard_enabled: Option<bool>,
    pub rewrite_mode: Option<FirewallRewriteMode>,
    pub token_tor: Option<bool>,
    pub near_tor: Option<bool>,
    pub near_require_signature: Option<bool>,
    pub cover: Option<bool>,
    pub clipboard_secret_guard: Option<bool>,
    pub boundless_attribution: Option<bool>,
    pub private_words: Option<String>,
}

/// Public Spend Policy DTO matching `docs/windows-plan.md` Section 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicyDto {
    pub enabled: bool,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")]
    pub daily_limit_micro_usd: u64,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")]
    pub monthly_limit_micro_usd: Option<u64>,
    #[serde(rename = "perCallLimitMicroUSD", alias = "perCallLimitMicroUsd")]
    pub per_call_limit_micro_usd: u64,
    pub allowed_networks: Vec<PaymentNetworkId>,
    pub allowed_providers: Vec<String>,
    pub allowed_recipients: Vec<String>,
}

impl From<&SpendPolicy> for SpendPolicyDto {
    fn from(policy: &SpendPolicy) -> Self {
        Self {
            enabled: policy.enabled,
            daily_limit_micro_usd: policy.daily_limit_micro_usd,
            monthly_limit_micro_usd: policy.monthly_limit_micro_usd,
            per_call_limit_micro_usd: policy.per_call_limit_micro_usd,
            allowed_networks: policy.allowed_networks.iter().copied().collect(),
            allowed_providers: policy.allowed_providers.iter().cloned().collect(),
            allowed_recipients: policy.allowed_recipients.iter().cloned().collect(),
        }
    }
}

/// Patch DTO for `update_spend_policy(patch)`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicyPatch {
    pub enabled: Option<bool>,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")]
    pub daily_limit_micro_usd: Option<u64>,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")]
    pub monthly_limit_micro_usd: Option<Option<u64>>,
    #[serde(rename = "perCallLimitMicroUSD", alias = "perCallLimitMicroUsd")]
    pub per_call_limit_micro_usd: Option<u64>,
    pub allowed_networks: Option<Vec<PaymentNetworkId>>,
    pub allowed_providers: Option<Vec<String>>,
    pub allowed_recipients: Option<Vec<String>>,
}

/// Persisted anti-double-charge guard for an ambiguously submitted Venice x402 credit top-up.
/// Kept across Restore Defaults (never cleared while uncertain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceTopUpGuard {
    pub address: String,
    pub amount_micro_usd: u64,
    pub started_at_unix: u64,
    pub expires_at_unix: u64,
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
    /// The Smart Private Cloud preset last picked in Chat, whose order connected apps
    /// fail over in (the Mac's `smartPrivatePreset`).
    #[serde(default)]
    pub smart_private_preset: SmartPrivatePreset,
    pub private_words: String,
    pub spend_policy: SpendPolicy,
    #[serde(default)]
    pub local_server_url: Option<String>,
    #[serde(default)]
    pub local_voice_auto_speak: bool,
    /// Use the downloaded offline Supertonic 3 neural voice for read-aloud (`docs/windows-plan.md` row 36).
    #[serde(default)]
    pub local_use_downloaded_voice: bool,
    /// Enable on-device Smart masking (`NewmeanPII`, `docs/windows-plan.md` row 42).
    #[serde(default)]
    pub neural_pii: bool,
    /// The welcome tour has been shown once.
    #[serde(default)]
    pub welcomed: bool,
    /// The non-blocking 3-step Coding-Agent Protection Quickstart has been completed once.
    /// A fact kept, not a setting: Restore Defaults leaves it.
    #[serde(default)]
    pub completed_coding_agent_quickstart: bool,
    /// The model last picked in Chat for each cloud provider.
    #[serde(default)]
    pub chat_models: BTreeMap<DoorRoute, String>,
    /// How long local models that read it think before answering.
    #[serde(default)]
    pub response_effort: ResponseEffort,
    /// The model every connected app is given when its own rules name none; empty is Auto
    /// (the Mac's `doorModel`).
    #[serde(default)]
    pub door_model: String,
    /// Venice's Anonymous models are listed beside its Private and TEE ones, in Chat and
    /// for connected apps (the Mac's `veniceAllTiers`).
    #[serde(default)]
    pub venice_all_tiers: bool,
    /// How a new Venice chat is paid; each chat keeps the choice it began with (the
    /// Mac's `venicePays`).
    #[serde(default)]
    pub venice_pays: VenicePays,
    /// How long a passed NEAR hardware check is used again (the Mac's `proofFreshness`).
    #[serde(default)]
    pub proof_freshness: ProofFreshness,
    /// How long the built-in model may go unused before it leaves memory (the Mac's `freeMemory`).
    #[serde(default)]
    pub free_memory: FreeMemory,
    /// The Quick Bar's shortcut, as "Alt+Space", or none (the Mac's `shortcut`).
    #[serde(default = "default_quick_bar_shortcut")]
    pub quick_bar_shortcut: Option<String>,
    /// Cloak looks for a Windows update once a day and offers it, off until turned on
    /// (the Mac's `checksAutomatically`).
    #[serde(default)]
    pub check_updates_automatically: bool,
    /// The built-in model loads its Unfiltered adapter when it has one (the Mac's
    /// `unfilteredLocal`); off until turned on.
    #[serde(default)]
    pub unfiltered_local: bool,
    /// Saved project profiles (plan row 25).
    #[serde(default)]
    pub project_profiles: Vec<ProjectProfile>,
    /// Currently selected global project profile id (plan row 25).
    #[serde(default)]
    pub active_project_id: Option<Uuid>,
    /// Opt-in NEAR AI Gateway trace export toggle (plan row 26).
    #[serde(default)]
    pub near_share_traces: bool,
    /// Inject local USER.md & MEMORY.md into Local AI chats only (plan row 57).
    #[serde(default)]
    pub local_use_memory: bool,
    /// Mirror local memory edits with `~/.hermes/memories/` (plan row 57).
    #[serde(default)]
    pub local_sync_hermes_memory: bool,
    /// Inject basic PC specs and local time into Local AI chats only (plan row 58).
    #[serde(default)]
    pub local_share_machine_info: bool,
    /// Local wallet Terms of Service & Privacy Policy acceptance version (plan row 69).
    #[serde(default)]
    pub wallet_terms_version: u32,
    /// RFC 3339 timestamp when local wallet terms were signed (plan row 69).
    #[serde(default)]
    pub wallet_terms_accepted_at: Option<String>,
    /// The scale picked for each offline dataset, by its id (the Mac's
    /// `OfflineDataManager.selectedLevel`, plan row 62).
    #[serde(default)]
    pub offline_data_levels: BTreeMap<String, u8>,
    /// The person opted into withdrawing an untouched zkAPI deposit to their own funding
    /// wallet 3 days before it expires (the Mac's `autoWithdrawBeforeExpiry`, plan row 130).
    #[serde(default)]
    pub auto_withdraw_before_expiry: bool,
    /// The zkAPI deposit's expiry as the last read gave it, in seconds since 1970, kept
    /// for its reminders and the automatic withdrawal (the Mac's `depositExpires`).
    #[serde(default)]
    pub deposit_expires: Option<u64>,
    /// Surplus Intelligence minimum upstream privacy tier (`SurplusPrivacyLevel`).
    #[serde(default = "default_surplus_privacy_level")]
    pub surplus_privacy_level: SurplusPrivacyLevel,
    /// Surplus Intelligence Zero Data Retention requirement (fail-closed, default true).
    #[serde(default = "default_true_flag")]
    pub surplus_require_zdr: bool,
    /// Surplus Intelligence trusted upstream providers only (default true).
    #[serde(default = "default_true_flag")]
    pub surplus_trusted_only: bool,
    /// Surplus Intelligence routing optimization objective (`X-SI-Route-Objective`).
    #[serde(default)]
    pub surplus_route_objective: SurplusRouteObjective,
    /// Optional minimum discount threshold (`1..=99`, e.g. `25` -> `/min25/...`).
    #[serde(default)]
    pub surplus_min_discount_pct: Option<u8>,
    /// Optional pinned upstream provider ID for Surplus requests.
    #[serde(default)]
    pub surplus_provider_pin: Option<String>,
    /// Per-turn x402 Base USDC cap for Surplus Intelligence (micro-USD, default $0.25).
    #[serde(default = "default_surplus_max_turn_micro_usd")]
    pub surplus_max_turn_micro_usd: u64,
    /// Opt-in Permit2 `upto` exact-usage billing (default false = gasless EIP-3009 `exact`).
    #[serde(default)]
    pub surplus_prefer_permit2_upto: bool,
    /// Persisted anti-double-spend guard for an ambiguous Surplus x402 submission.
    /// Kept across Restore Defaults (never cleared while uncertain).
    #[serde(default)]
    pub surplus_uncertain_payment: Option<SurplusPaymentGuard>,
    /// Persisted anti-double-charge guard for an ambiguous Venice x402 credit top-up.
    /// Kept across Restore Defaults (never cleared while uncertain).
    #[serde(default)]
    pub venice_uncertain_top_up: Option<VeniceTopUpGuard>,
    /// Inject approved Portable AI Profile categories into Local AI chats only (never cloud).
    #[serde(default)]
    pub local_use_ai_profile: bool,
}

/// How long a passed NEAR hardware check is used again before NEAR is checked anew: the
/// helper's `proof_age` (the Mac's `ProofFreshness`, `CloakChat/Near.swift:32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProofFreshness {
    EveryMessage,
    #[default]
    TenMinutes,
    OneHour,
}

impl ProofFreshness {
    /// The helper's `proof_age`, in seconds; 0 uses and keeps no proof.
    pub fn seconds(self) -> u64 {
        match self {
            Self::EveryMessage => 0,
            Self::TenMinutes => 600,
            Self::OneHour => 3600,
        }
    }
}

/// What pays for a Venice chat: the Venice wallet's USDC on Base, signed in per request,
/// or a saved Venice API key (the Mac's `VeniceChat.Pays`, `CloakChat/Venice.swift:125`).
/// The wallet when none was picked, as on the Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VenicePays {
    #[default]
    Wallet,
    Key,
}

/// A Smart Private Cloud preset, which picks a cloud provider by its own order (the Mac's
/// `SmartPrivatePreset`, `CloakChat/SmartPrivateRouter.swift:7`). Coding when none was
/// picked, as the Mac's door reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SmartPrivatePreset {
    Fast,
    #[default]
    Coding,
    Reasoning,
}

fn default_quick_bar_shortcut() -> Option<String> {
    Some("Alt+Space".to_string())
}

fn default_true_flag() -> bool {
    true
}

fn default_surplus_privacy_level() -> SurplusPrivacyLevel {
    SurplusPrivacyLevel::ZeroRetention
}

fn default_surplus_max_turn_micro_usd() -> u64 {
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD
}

/// When the built-in model leaves memory after going unused; the Mac's Free memory choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FreeMemory {
    #[default]
    TwoMinutes,
    FiveMinutes,
    FifteenMinutes,
    OneHour,
    Never,
}

impl FreeMemory {
    /// `None`: the model stays in memory while it runs.
    pub fn after(self) -> Option<std::time::Duration> {
        match self {
            Self::TwoMinutes => Some(std::time::Duration::from_secs(2 * 60)),
            Self::FiveMinutes => Some(std::time::Duration::from_secs(5 * 60)),
            Self::FifteenMinutes => Some(std::time::Duration::from_secs(15 * 60)),
            Self::OneHour => Some(std::time::Duration::from_secs(60 * 60)),
            Self::Never => None,
        }
    }
}

/// Response effort for local models that read one; the Mac's Quick, Standard and Thorough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseEffort {
    Low,
    #[default]
    Medium,
    High,
}

impl Default for CloakConfig {
    fn default() -> Self {
        Self {
            firewall_snapshot: FirewallSettingsSnapshot::fresh_defaults(),
            door_port: DEFAULT_DOOR_PORT,
            door_paused: false,
            default_route: DoorRoute::Local,
            default_model: "cloak-local".to_string(),
            smart_auto_failover: false,
            smart_private_preset: SmartPrivatePreset::Coding,
            private_words: String::new(),
            spend_policy: SpendPolicy::enabled_defaults(),
            local_server_url: None,
            local_voice_auto_speak: false,
            local_use_downloaded_voice: false,
            neural_pii: false,
            welcomed: false,
            completed_coding_agent_quickstart: false,
            chat_models: BTreeMap::new(),
            response_effort: ResponseEffort::Medium,
            door_model: String::new(),
            venice_all_tiers: false,
            venice_pays: VenicePays::Wallet,
            proof_freshness: ProofFreshness::TenMinutes,
            free_memory: FreeMemory::TwoMinutes,
            quick_bar_shortcut: default_quick_bar_shortcut(),
            check_updates_automatically: false,
            unfiltered_local: false,
            project_profiles: Vec::new(),
            active_project_id: None,
            near_share_traces: false,
            local_use_memory: false,
            local_sync_hermes_memory: false,
            local_share_machine_info: false,
            wallet_terms_version: 0,
            wallet_terms_accepted_at: None,
            offline_data_levels: BTreeMap::new(),
            auto_withdraw_before_expiry: false,
            deposit_expires: None,
            surplus_privacy_level: default_surplus_privacy_level(),
            surplus_require_zdr: true,
            surplus_trusted_only: true,
            surplus_route_objective: SurplusRouteObjective::Price,
            surplus_min_discount_pct: None,
            surplus_provider_pin: None,
            surplus_max_turn_micro_usd: SURPLUS_DEFAULT_MAX_TURN_MICRO_USD,
            surplus_prefer_permit2_upto: false,
            surplus_uncertain_payment: None,
            venice_uncertain_top_up: None,
            local_use_ai_profile: false,
        }
    }
}

impl CloakConfig {
    pub fn default_path() -> PathBuf {
        storage::default_data_dir().join("config.json")
    }

    pub fn load_or_default(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        storage::write_owner_only_atomically(path, &bytes)
    }

    pub fn security_profile(&self) -> SecurityProfile {
        self.firewall_snapshot.security_profile
    }

    pub fn set_security_profile(&mut self, profile: SecurityProfile) {
        self.firewall_snapshot.security_profile = profile;
        if !profile.allows_boundless_attribution() {
            self.firewall_snapshot.boundless_attribution = false;
        }
    }

    pub fn apply_firewall_preset(&mut self, preset: FirewallPreset) {
        self.firewall_snapshot = FirewallLevel::applying(preset, &self.firewall_snapshot);
        self.spend_policy.enabled = self.firewall_snapshot.spend_guard_enabled;
    }

    pub fn apply_firewall_patch(&mut self, patch: FirewallRulePatch) {
        if let Some(v) = patch.block_secrets {
            self.firewall_snapshot.block_secrets = v;
        }
        if let Some(v) = patch.tripwire_hud {
            self.firewall_snapshot.tripwire_hud = v;
        }
        if let Some(v) = patch.mask_entities {
            self.firewall_snapshot.mask_entities = v;
        }
        if let Some(v) = patch.neural_pii {
            self.neural_pii = v;
        }
        if let Some(v) = patch.neural_pii_failure_policy_is_block {
            self.firewall_snapshot.neural_pii_failure_policy_is_block = v;
        }
        if let Some(v) = patch.spend_guard_enabled {
            self.firewall_snapshot.spend_guard_enabled = v;
            self.spend_policy.enabled = v;
        }
        if let Some(v) = patch.rewrite_mode {
            self.firewall_snapshot.rewrite_mode = v;
        }
        if let Some(v) = patch.token_tor {
            self.firewall_snapshot.token_tor = v;
        }
        if let Some(v) = patch.near_tor {
            self.firewall_snapshot.near_tor = v;
        }
        if let Some(v) = patch.near_require_signature {
            self.firewall_snapshot.near_require_signature = v;
        }
        if let Some(v) = patch.cover {
            self.firewall_snapshot.cover = v;
        }
        if let Some(v) = patch.clipboard_secret_guard {
            self.firewall_snapshot.clipboard_secret_guard = v;
        }
        if let Some(v) = patch.boundless_attribution {
            self.firewall_snapshot.boundless_attribution =
                v && self.firewall_snapshot.security_profile.allows_boundless_attribution();
        }
        if let Some(words) = patch.private_words {
            self.private_words = words;
        }
    }

    pub fn apply_spend_policy_patch(&mut self, patch: SpendPolicyPatch) {
        if let Some(enabled) = patch.enabled {
            self.spend_policy.enabled = enabled;
            self.firewall_snapshot.spend_guard_enabled = enabled;
        }
        if let Some(daily) = patch.daily_limit_micro_usd {
            self.spend_policy.daily_limit_micro_usd = daily;
        }
        if let Some(monthly) = patch.monthly_limit_micro_usd {
            self.spend_policy.monthly_limit_micro_usd = monthly;
        }
        if let Some(per_call) = patch.per_call_limit_micro_usd {
            self.spend_policy.per_call_limit_micro_usd = per_call;
        }
        if let Some(nets) = patch.allowed_networks {
            self.spend_policy.allowed_networks = nets.into_iter().collect();
        }
        if let Some(providers) = patch.allowed_providers {
            self.spend_policy.allowed_providers =
                providers.into_iter().map(|s| s.to_lowercase()).collect();
        }
        if let Some(recipients) = patch.allowed_recipients {
            self.spend_policy.allowed_recipients =
                recipients.into_iter().map(|s| s.to_lowercase()).collect();
        }
    }

    pub fn active_project(&self) -> Option<&ProjectProfile> {
        let id = self.active_project_id?;
        self.project_profiles.iter().find(|p| p.id == id)
    }

    pub fn project_by_id(&self, id: Uuid) -> Option<&ProjectProfile> {
        self.project_profiles.iter().find(|p| p.id == id)
    }

    /// Resolves the project applying to an app or chat: pinned project id wins, else active global project.
    pub fn resolved_project(&self, project_id: Option<Uuid>) -> Option<&ProjectProfile> {
        match project_id {
            Some(id) => self.project_by_id(id),
            None => self.active_project(),
        }
    }

    /// Global private words merged with the resolved project's private terms.
    pub fn effective_private_words(&self, project_id: Option<Uuid>) -> String {
        merged_private_terms_raw(&self.private_words, self.resolved_project(project_id))
    }

    /// Door model override with active/pinned project precedence.
    pub fn effective_door_model(&self, project_id: Option<Uuid>) -> String {
        effective_door_model(&self.door_model, self.resolved_project(project_id))
    }

    pub fn wallet_terms_accepted(&self) -> bool {
        self.wallet_terms_version >= CURRENT_WALLET_TERMS_VERSION
    }

    pub fn privacy_shield_policy(&self) -> PrivacyShieldPolicy {
        self.privacy_shield_policy_for_project(None)
    }

    pub fn privacy_shield_policy_for_project(
        &self,
        project_id: Option<Uuid>,
    ) -> PrivacyShieldPolicy {
        let merged = self.effective_private_words(project_id);
        PrivacyShieldPolicy {
            block_secrets: self.firewall_snapshot.block_secrets,
            mask_entities: self.firewall_snapshot.mask_entities,
            neural_pii: self.neural_pii,
            neural_pii_failure_policy: if self.firewall_snapshot.neural_pii_failure_policy_is_block
            {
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
        assert!(key.starts_with("cloak-"));
        assert_eq!(key.len(), 6 + 64);
        assert!(key[6..].bytes().all(|b| b.is_ascii_hexdigit()));

        let app = ConnectedAppRecord::new("Claude Code", &key);
        assert!(app.matches_key(&key));
        assert!(!app.matches_key("cloak-0000"));
        assert!(!serde_json::to_string(&app).unwrap().contains(&key));
    }
}
