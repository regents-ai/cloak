//! Shared IPC DTOs matching `docs/windows-plan.md` Sections 3–5 and
//! `windows/src/types/cloak.ts` verbatim (`camelCase` JSON).
//!
//! All security, firewall, spend-guard, privacy-shield, bridge, model-catalog,
//! Tor, Hyper-V, and coding-agent domain logic is delegated directly to
//! `cloak_core` / `cloak_door` — this module is strictly the typed wire-contract
//! adapter layer for the Tauri v2 frontend.

use cloak_core::control::Reason;
pub use cloak_core::{
    BridgeAsset, FreeMemory, NeuralPiiStatus, NeuralPiiStatusSnapshot, ProofFreshness,
    RagIndexSize, ResponseEffort, SmartPrivatePreset, VenicePays,
};
use cloak_core::{
    AdapterStatus, AppSpendSummary, BridgeExecutionKind, BridgeTransferRecord, ChainBalanceSummary,
    ChainId, CloudCostEstimate, CloudCreditGlance, CloudUsageReceipt,
    ConnectedAppDto as CoreConnectedAppDto, CrossRailBridgePolicy,
    DoorConnectionCheck as CoreDoorCheck, HyperVPreflightReport, InstalledModelStatus, ModelRole,
    PaymentNetworkId, RelayBridgeQuote, SpendCostSource, SpendFundingKind, SpendPolicy,
    SpendReceipt, SpendReceiptStatus, SpendSnapshot as CoreSpendSnapshot, StartupCheck,
    SurplusPaymentGuard, SurplusPrivacyLevel, SurplusRouteObjective, SurplusTurnReceipt, TorState,
    TorStatus, VmState, VmStatus, WireOutcome as CoreWireOutcome, WiringMode,
};
use cloak_door::RewriteStop;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Master app-wide Security & Privacy Profile governing allowed AI routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecurityProfile {
    /// Zero cloud AI traffic: Local PC only (built-in + 127.0.0.1 local servers).
    LocalOnly,
    /// Strictly anonymous cloud posture: Local PC + zkAPI only (Tor + Cover + Rewriting locked ON).
    AnonCloud,
    /// Full Private Cloud AI posture: Local + NEAR TEE, Direct Venice, Boundless Tempo, zkAPI.
    PrivateCloud,
}

impl From<SecurityProfile> for cloak_core::SecurityProfile {
    fn from(value: SecurityProfile) -> Self {
        match value {
            SecurityProfile::LocalOnly => Self::LocalOnly,
            SecurityProfile::AnonCloud => Self::AnonCloud,
            SecurityProfile::PrivateCloud => Self::PrivateCloud,
        }
    }
}

impl From<cloak_core::SecurityProfile> for SecurityProfile {
    fn from(value: cloak_core::SecurityProfile) -> Self {
        match value {
            cloak_core::SecurityProfile::LocalOnly => Self::LocalOnly,
            cloak_core::SecurityProfile::AnonCloud => Self::AnonCloud,
            cloak_core::SecurityProfile::PrivateCloud => Self::PrivateCloud,
        }
    }
}

impl SecurityProfile {
    pub fn allows_route(self, route: DoorRoute) -> bool {
        cloak_core::SecurityProfile::from(self).allows_route(route.into())
    }

    pub fn short_title(self) -> &'static str {
        cloak_core::SecurityProfile::from(self).short_title()
    }
}

/// The three plain-English protection presets selectable in Cloak Firewall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallPreset {
    Standard,
    Strict,
    Paranoid,
}

impl From<FirewallPreset> for cloak_core::FirewallPreset {
    fn from(value: FirewallPreset) -> Self {
        match value {
            FirewallPreset::Standard => Self::Standard,
            FirewallPreset::Strict => Self::Strict,
            FirewallPreset::Paranoid => Self::Paranoid,
        }
    }
}

/// Active protection posture shown in Cloak Settings (`standard`, `strict`, `paranoid`, `custom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallLevel {
    Standard,
    Strict,
    Paranoid,
    Custom,
}

impl From<cloak_core::FirewallLevel> for FirewallLevel {
    fn from(value: cloak_core::FirewallLevel) -> Self {
        match value {
            cloak_core::FirewallLevel::Standard => Self::Standard,
            cloak_core::FirewallLevel::Strict => Self::Strict,
            cloak_core::FirewallLevel::Paranoid => Self::Paranoid,
            cloak_core::FirewallLevel::Custom => Self::Custom,
        }
    }
}

impl From<FirewallLevel> for cloak_core::FirewallLevel {
    fn from(value: FirewallLevel) -> Self {
        match value {
            FirewallLevel::Standard => Self::Standard,
            FirewallLevel::Strict => Self::Strict,
            FirewallLevel::Paranoid => Self::Paranoid,
            FirewallLevel::Custom => Self::Custom,
        }
    }
}

impl FirewallLevel {
    pub fn title(self) -> &'static str {
        cloak_core::FirewallLevel::from(self).title()
    }

    pub fn detect(snapshot: &FirewallSettingsSnapshot) -> Self {
        let core_snap: cloak_core::FirewallSettingsSnapshot = snapshot.into();
        cloak_core::FirewallLevel::detect(&core_snap).into()
    }

    pub fn applying(
        preset: FirewallPreset,
        current: &FirewallSettingsSnapshot,
    ) -> FirewallSettingsSnapshot {
        let core_cur: cloak_core::FirewallSettingsSnapshot = current.into();
        cloak_core::FirewallLevel::applying(preset.into(), &core_cur).into()
    }

    pub fn custom_highlights(snapshot: &FirewallSettingsSnapshot) -> Vec<String> {
        let core_snap: cloak_core::FirewallSettingsSnapshot = snapshot.into();
        cloak_core::FirewallLevel::custom_highlights(&core_snap)
    }
}

/// Prompt-rewriting posture governed by Cloak Firewall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallRewriteMode {
    Review,
    Automatic,
    Off,
}

impl From<FirewallRewriteMode> for cloak_core::FirewallRewriteMode {
    fn from(value: FirewallRewriteMode) -> Self {
        match value {
            FirewallRewriteMode::Review => Self::Review,
            FirewallRewriteMode::Automatic => Self::Automatic,
            FirewallRewriteMode::Off => Self::Off,
        }
    }
}

impl From<cloak_core::FirewallRewriteMode> for FirewallRewriteMode {
    fn from(value: cloak_core::FirewallRewriteMode) -> Self {
        match value {
            cloak_core::FirewallRewriteMode::Review => Self::Review,
            cloak_core::FirewallRewriteMode::Automatic => Self::Automatic,
            cloak_core::FirewallRewriteMode::Off => Self::Off,
        }
    }
}

/// Destination rail for CloakDoor Connected Apps and Chat turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorRoute {
    Local,
    Near,
    Venice,
    Tempo,
    Surplus,
    Zkapi,
}

impl From<DoorRoute> for cloak_core::DoorRoute {
    fn from(value: DoorRoute) -> Self {
        match value {
            DoorRoute::Local => Self::Local,
            DoorRoute::Near => Self::Near,
            DoorRoute::Venice => Self::Venice,
            DoorRoute::Tempo => Self::Tempo,
            DoorRoute::Surplus => Self::Surplus,
            DoorRoute::Zkapi => Self::Zkapi,
        }
    }
}

impl From<cloak_core::DoorRoute> for DoorRoute {
    fn from(value: cloak_core::DoorRoute) -> Self {
        match value {
            cloak_core::DoorRoute::Local => Self::Local,
            cloak_core::DoorRoute::Near => Self::Near,
            cloak_core::DoorRoute::Venice => Self::Venice,
            cloak_core::DoorRoute::Tempo => Self::Tempo,
            cloak_core::DoorRoute::Surplus => Self::Surplus,
            cloak_core::DoorRoute::Zkapi => Self::Zkapi,
        }
    }
}

impl DoorRoute {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Local => "Local AI",
            Self::Near => "NEAR TEE",
            Self::Venice => "Direct Venice",
            Self::Tempo => "Boundless Tempo",
            Self::Surplus => "Surplus",
            Self::Zkapi => "zkAPI",
        }
    }

    pub fn destination_host(self) -> &'static str {
        match self {
            Self::Local => "This PC",
            Self::Near => "cloud-api.near.ai",
            Self::Venice => "api.venice.ai",
            Self::Tempo => "api.boundless.computer",
            Self::Surplus => "api.surplusintelligence.ai",
            Self::Zkapi => "zkapi.regents.sh",
        }
    }

    /// Whether a Chat message to this route is reworded on this PC before it leaves: zkAPI,
    /// as the Mac's V chats are, and Venice, Boundless, and Surplus (`Chat.swift:9`).
    /// Local AI and NEAR take it as written.
    pub fn rewords(self) -> bool {
        cloak_core::DoorRoute::from(self).rewords()
    }

    /// How a turn on this route is paid for, and in what detail; a Venice turn as
    /// `venice` says (`Chat.swift:1768`).
    pub fn spending(self, venice: VenicePays) -> (&'static str, &'static str) {
        match self {
            Self::Local => ("None", "Answered on this PC."),
            Self::Near => ("NEAR key", "Billed to your NEAR AI account."),
            Self::Venice => match venice {
                VenicePays::Key => ("Venice key", "Billed to your Venice key."),
                VenicePays::Wallet => {
                    ("Venice wallet", "Paid per message in USDC from your Venice wallet on Base.")
                }
            },
            Self::Tempo => ("Tempo wallet", "Paid per message in USDC.e from your Tempo wallet."),
            Self::Surplus => (
                "Surplus Base USDC",
                "Paid per message in USDC on Base from your isolated Surplus wallet (or Surplus API key).",
            ),
            Self::Zkapi => (
                "zkAPI deposit",
                "Each message uses a fresh one-time key from your zkAPI deposit.",
            ),
        }
    }
}

/// Complete snapshot of every underlying toggle governed by `FirewallLevel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallSettingsSnapshot {
    pub security_profile: SecurityProfile,
    pub block_secrets: bool,
    #[serde(alias = "tripwireHUD")]
    pub tripwire_hud: bool,
    pub mask_entities: bool,
    #[serde(alias = "neuralPIIFailurePolicyIsBlock")]
    pub neural_pii_failure_policy_is_block: bool,
    pub spend_guard_enabled: bool,
    pub rewrite_mode: FirewallRewriteMode,
    pub token_tor: bool,
    pub near_tor: bool,
    pub near_require_signature: bool,
    pub cover: bool,
    pub clipboard_secret_guard: bool,
    pub boundless_attribution: bool,
}

impl FirewallSettingsSnapshot {
    /// Matches a brand-new Cloak `v0.6.3` installation's defaults verbatim (`Standard`).
    pub fn fresh_defaults() -> Self {
        cloak_core::FirewallSettingsSnapshot::fresh_defaults().into()
    }
}

impl From<&FirewallSettingsSnapshot> for cloak_core::FirewallSettingsSnapshot {
    fn from(s: &FirewallSettingsSnapshot) -> Self {
        Self {
            security_profile: s.security_profile.into(),
            block_secrets: s.block_secrets,
            tripwire_hud: s.tripwire_hud,
            mask_entities: s.mask_entities,
            neural_pii_failure_policy_is_block: s.neural_pii_failure_policy_is_block,
            spend_guard_enabled: s.spend_guard_enabled,
            rewrite_mode: s.rewrite_mode.into(),
            token_tor: s.token_tor,
            near_tor: s.near_tor,
            near_require_signature: s.near_require_signature,
            cover: s.cover,
            clipboard_secret_guard: s.clipboard_secret_guard,
            boundless_attribution: s.boundless_attribution,
        }
    }
}

impl From<cloak_core::FirewallSettingsSnapshot> for FirewallSettingsSnapshot {
    fn from(s: cloak_core::FirewallSettingsSnapshot) -> Self {
        Self {
            security_profile: s.security_profile.into(),
            block_secrets: s.block_secrets,
            tripwire_hud: s.tripwire_hud,
            mask_entities: s.mask_entities,
            neural_pii_failure_policy_is_block: s.neural_pii_failure_policy_is_block,
            spend_guard_enabled: s.spend_guard_enabled,
            rewrite_mode: s.rewrite_mode.into(),
            token_tor: s.token_tor,
            near_tor: s.near_tor,
            near_require_signature: s.near_require_signature,
            cover: s.cover,
            clipboard_secret_guard: s.clipboard_secret_guard,
            boundless_attribution: s.boundless_attribution,
        }
    }
}

/// Partial update patch for `update_firewall_rule`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRulePatch {
    pub block_secrets: Option<bool>,
    #[serde(alias = "tripwireHUD")]
    pub tripwire_hud: Option<bool>,
    pub mask_entities: Option<bool>,
    #[serde(alias = "neuralPII")]
    pub neural_pii: Option<bool>,
    #[serde(alias = "neuralPIIFailurePolicyIsBlock")]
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

impl From<FirewallRulePatch> for cloak_core::FirewallRulePatch {
    fn from(p: FirewallRulePatch) -> Self {
        Self {
            block_secrets: p.block_secrets,
            tripwire_hud: p.tripwire_hud,
            mask_entities: p.mask_entities,
            neural_pii: p.neural_pii,
            neural_pii_failure_policy_is_block: p.neural_pii_failure_policy_is_block,
            spend_guard_enabled: p.spend_guard_enabled,
            rewrite_mode: p.rewrite_mode.map(Into::into),
            token_tor: p.token_tor,
            near_tor: p.near_tor,
            near_require_signature: p.near_require_signature,
            cover: p.cover,
            clipboard_secret_guard: p.clipboard_secret_guard,
            boundless_attribution: p.boundless_attribution,
            private_words: p.private_words,
        }
    }
}

/// Deterministic local spending policy (micro-USD: `$1.00 = 1_000_000`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicyDto {
    pub enabled: bool,
    #[serde(alias = "dailyLimitMicroUSD")]
    pub daily_limit_micro_usd: u64,
    #[serde(alias = "monthlyLimitMicroUSD")]
    pub monthly_limit_micro_usd: Option<u64>,
    #[serde(alias = "perCallLimitMicroUSD")]
    pub per_call_limit_micro_usd: u64,
    pub allowed_networks: Vec<String>,
}

impl From<&SpendPolicy> for SpendPolicyDto {
    fn from(policy: &SpendPolicy) -> Self {
        let mut nets: Vec<String> = policy
            .allowed_networks
            .iter()
            .map(|n| network_id_to_str(*n).to_string())
            .collect();
        nets.sort();
        Self {
            enabled: policy.enabled,
            daily_limit_micro_usd: policy.daily_limit_micro_usd,
            monthly_limit_micro_usd: policy.monthly_limit_micro_usd,
            per_call_limit_micro_usd: policy.per_call_limit_micro_usd,
            allowed_networks: nets,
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

/// Partial update patch for `update_spend_policy`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicyPatch {
    pub enabled: Option<bool>,
    #[serde(alias = "dailyLimitMicroUSD")]
    pub daily_limit_micro_usd: Option<u64>,
    #[serde(alias = "monthlyLimitMicroUSD")]
    pub monthly_limit_micro_usd: Option<u64>,
    pub clear_monthly_limit: Option<bool>,
    #[serde(alias = "perCallLimitMicroUSD")]
    pub per_call_limit_micro_usd: Option<u64>,
    pub allowed_networks: Option<Vec<String>>,
}

/// Privacy-safe payment receipt (never carries prompt text or local paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendReceiptDto {
    pub id: String,
    pub timestamp: String,
    pub service: String,
    pub provider: String,
    pub network: String,
    pub asset: String,
    pub funding_kind: String,
    pub cost_source: String,
    pub leaves_this_pc: String,
    pub authorized_max_micro_usd: u64,
    pub actual_charge_micro_usd: Option<u64>,
    pub diem_credits_micro_usd: Option<u64>,
    pub usd_credits_micro_usd: Option<u64>,
    pub rail_label: String,
    pub usage_detail_summary: Option<String>,
    pub status: String,
}

impl From<&SpendReceipt> for SpendReceiptDto {
    fn from(r: &SpendReceipt) -> Self {
        let status = match r.status {
            SpendReceiptStatus::Reserved => "reserved",
            SpendReceiptStatus::Settled => "settled",
            SpendReceiptStatus::Ambiguous => "ambiguous",
            SpendReceiptStatus::Released => "released",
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
            None => match r.status {
                SpendReceiptStatus::Ambiguous => "unknown",
                SpendReceiptStatus::Settled => "estimated",
                _ => "estimated",
            },
        };
        Self {
            id: r.id.to_string(),
            timestamp: r.timestamp.to_rfc3339(),
            service: r.service.clone(),
            provider: r.provider.clone(),
            network: r
                .network
                .map(network_id_to_str)
                .unwrap_or("account")
                .to_string(),
            asset: r.asset.clone(),
            funding_kind: funding_kind.to_string(),
            cost_source: cost_source.to_string(),
            leaves_this_pc: r.leaves_this_device.clone(),
            authorized_max_micro_usd: r.authorized_max_micro_usd,
            actual_charge_micro_usd: r.actual_charge_micro_usd,
            diem_credits_micro_usd: r.diem_credits_micro_usd,
            usd_credits_micro_usd: r.usd_credits_micro_usd,
            rail_label: r.rail_label(),
            usage_detail_summary: r.usage_detail_summary(),
            status: status.to_string(),
        }
    }
}

/// Result of exporting a privacy-safe cloud spend activity report (`0600` owner-only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSpendExportResultDto {
    pub file_name: String,
    pub entry_count: usize,
    pub format: String,
}

/// Current spend accounting snapshot and fail-closed corruption status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendSnapshot {
    #[serde(alias = "spentTodayMicroUSD")]
    pub spent_today_micro_usd: u64,
    #[serde(alias = "reservedMicroUSD")]
    pub reserved_micro_usd: u64,
    #[serde(alias = "spentThisMonthMicroUSD")]
    pub spent_this_month_micro_usd: u64,
    #[serde(alias = "reservedThisMonthMicroUSD")]
    pub reserved_this_month_micro_usd: u64,
    pub corrupt_ledger_reason: Option<String>,
    pub quarantined_file: Option<String>,
    pub recent_receipts: Vec<SpendReceiptDto>,
}

impl From<&CoreSpendSnapshot> for SpendSnapshot {
    fn from(s: &CoreSpendSnapshot) -> Self {
        Self {
            spent_today_micro_usd: s.spent_today_micro_usd,
            reserved_micro_usd: s.reserved_micro_usd,
            spent_this_month_micro_usd: s.spent_this_month_micro_usd,
            reserved_this_month_micro_usd: s.reserved_this_month_micro_usd,
            corrupt_ledger_reason: s.corruption.as_ref().map(|c| c.reason.clone()),
            quarantined_file: s
                .corruption
                .as_ref()
                .and_then(|c| c.quarantined_file.clone()),
            recent_receipts: s
                .recent_receipts
                .iter()
                .rev()
                .take(25)
                .map(SpendReceiptDto::from)
                .collect(),
        }
    }
}

/// Route preference saved on a project profile (`ProjectProfile.RoutePreference`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectRoutePreferenceDto {
    #[default]
    KeepCurrent,
    Local,
    Near,
    Venice,
    Tempo,
    Surplus,
    Zkapi,
}

impl From<cloak_core::ProjectRoutePreference> for ProjectRoutePreferenceDto {
    fn from(r: cloak_core::ProjectRoutePreference) -> Self {
        match r {
            cloak_core::ProjectRoutePreference::KeepCurrent => Self::KeepCurrent,
            cloak_core::ProjectRoutePreference::Local => Self::Local,
            cloak_core::ProjectRoutePreference::Near => Self::Near,
            cloak_core::ProjectRoutePreference::Venice => Self::Venice,
            cloak_core::ProjectRoutePreference::Tempo => Self::Tempo,
            cloak_core::ProjectRoutePreference::Surplus => Self::Surplus,
            cloak_core::ProjectRoutePreference::Zkapi => Self::Zkapi,
        }
    }
}

impl From<ProjectRoutePreferenceDto> for cloak_core::ProjectRoutePreference {
    fn from(r: ProjectRoutePreferenceDto) -> Self {
        match r {
            ProjectRoutePreferenceDto::KeepCurrent => Self::KeepCurrent,
            ProjectRoutePreferenceDto::Local => Self::Local,
            ProjectRoutePreferenceDto::Near => Self::Near,
            ProjectRoutePreferenceDto::Venice => Self::Venice,
            ProjectRoutePreferenceDto::Tempo => Self::Tempo,
            ProjectRoutePreferenceDto::Surplus => Self::Surplus,
            ProjectRoutePreferenceDto::Zkapi => Self::Zkapi,
        }
    }
}

/// Saved project profile DTO (`CloakChat/ProjectProfile.swift`, plan row 25).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectProfileDto {
    pub id: String,
    pub name: String,
    pub approved_folders: Vec<String>,
    pub private_terms: String,
    pub route: ProjectRoutePreferenceDto,
    pub door_model_override: String,
    pub local_notes: String,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&cloak_core::ProjectProfile> for ProjectProfileDto {
    fn from(p: &cloak_core::ProjectProfile) -> Self {
        Self {
            id: p.id.to_string(),
            name: p.name.clone(),
            approved_folders: p.approved_folders.clone(),
            private_terms: p.private_terms.clone(),
            route: p.route.into(),
            door_model_override: p.door_model_override.clone(),
            local_notes: p.local_notes.clone(),
            created_at: p.created_at.to_rfc3339(),
            updated_at: p.updated_at.to_rfc3339(),
        }
    }
}

/// Input payload for `upsert_project_profile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectProfileInputDto {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub approved_folders: Vec<String>,
    #[serde(default)]
    pub private_terms: String,
    #[serde(default)]
    pub route: ProjectRoutePreferenceDto,
    #[serde(default)]
    pub door_model_override: String,
    #[serde(default)]
    pub local_notes: String,
}

/// How the door for connected apps stands (the Mac's `Door.State`, `Door.swift:249`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DoorStateDto {
    Closed,
    Open { port: u16 },
    /// It could not open.
    Refused { refusal: DoorRefusalDto },
}

/// Why the door could not open (the Mac's `Door.Refusal`, `Door.swift:257`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DoorRefusalDto {
    /// Another app holds this port.
    PortTaken { port: u16 },
    /// The address could not be opened, for any other reason.
    Address,
}

/// Master application state returned by `get_app_state` and mutating commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateSnapshot {
    pub security_profile: SecurityProfile,
    pub firewall_level: FirewallLevel,
    pub firewall_snapshot: FirewallSettingsSnapshot,
    pub firewall_custom_highlights: Vec<String>,
    pub door_port: u16,
    pub door: DoorStateDto,
    pub door_paused: bool,
    pub default_route: DoorRoute,
    pub default_model: String,
    /// The server on this PC the person chose for Local AI, or none for Cloak's built-in model.
    pub local_server_url: Option<String>,
    /// The model every connected app is given when its own rules name none; empty is Auto.
    pub door_model: String,
    pub smart_auto_failover: bool,
    /// The model last picked in Chat for each cloud provider.
    pub chat_models: BTreeMap<DoorRoute, String>,
    pub private_words: String,
    pub local_voice_auto_speak: bool,
    /// Use the downloaded offline Supertonic 3 neural voice for read-aloud (`docs/windows-plan.md` row 36).
    pub local_use_downloaded_voice: bool,
    /// Enable on-device Smart masking (`NewmeanPII`, `docs/windows-plan.md` row 42).
    pub neural_pii: bool,
    /// How long local models that read it think before answering.
    pub response_effort: ResponseEffort,
    /// The welcome tour has been shown once.
    pub welcomed: bool,
    /// The non-blocking 3-step Coding-Agent Protection Quickstart has been completed once.
    pub completed_coding_agent_quickstart: bool,
    /// Venice's Anonymous models are listed beside its Private and TEE ones.
    pub venice_all_tiers: bool,
    /// How a new Venice chat is paid.
    pub venice_pays: VenicePays,
    /// How long a passed NEAR hardware check is used again.
    pub proof_freshness: ProofFreshness,
    /// How long the built-in model may go unused before it leaves memory.
    pub free_memory: FreeMemory,
    /// The Quick Bar's shortcut, as "Alt+Space", or none.
    pub quick_bar_shortcut: Option<String>,
    /// Why the shortcut last chosen is not the one working, naming what still is.
    pub quick_bar_refusal: Option<String>,
    /// Cloak looks for a Windows update once a day and offers it.
    pub check_updates_automatically: bool,
    /// The version the last automatic check found, waiting to be installed.
    pub update_available: Option<String>,
    /// The built-in model loads its Unfiltered adapter when it has one.
    pub unfiltered_local: bool,
    /// Saved project profiles and currently active project id (`ProjectProfile.swift`, row 25).
    pub project_profiles: Vec<ProjectProfileDto>,
    pub active_project_id: Option<String>,
    /// Opt-in NEAR AI Gateway trace export (`NearTraces.swift`, row 26).
    pub near_share_traces: bool,
    /// Local-only AI context flags (`LocalContext.swift`, rows 57 & 58).
    pub local_use_memory: bool,
    pub local_sync_hermes_memory: bool,
    pub local_share_machine_info: bool,
    /// Local wallet Terms of Service & Privacy Policy acceptance (`WalletTermsGate.swift`, row 69).
    pub wallet_terms_accepted: bool,
    pub wallet_terms_accepted_at: Option<String>,
    pub spend_snapshot: SpendSnapshot,
    pub spend_policy: SpendPolicyDto,
    pub platform: String,
    /// The person opted into withdrawing the zkAPI deposit 3 days before it expires (row 130).
    pub auto_withdraw_before_expiry: bool,
    /// Surplus Intelligence settings (macOS 0.7.0 parity).
    pub surplus_privacy_level: SurplusPrivacyLevel,
    pub surplus_require_zdr: bool,
    pub surplus_trusted_only: bool,
    pub surplus_route_objective: SurplusRouteObjective,
    pub surplus_min_discount_pct: Option<u8>,
    pub surplus_provider_pin: Option<String>,
    #[serde(rename = "surplusMaxTurnMicroUSD", alias = "surplusMaxTurnMicroUsd")]
    pub surplus_max_turn_micro_usd: u64,
    pub surplus_prefer_permit2_upto: bool,
    pub surplus_uncertain_payment: Option<SurplusPaymentGuard>,
    pub venice_uncertain_top_up: Option<cloak_core::VeniceTopUpGuard>,
    /// Inject approved Portable AI Profile categories into Local AI chats only (never cloud).
    pub local_use_ai_profile: bool,
    /// Highest-priority cloud credit glance for the tray header (Priority 1 zkAPI, Priority 2 Venice DIEM/key).
    pub tray_credit_glance: Option<CloudCreditGlance>,
}

/// Coding agent CLI/IDE detected locally or inside WSL2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedCodingTool {
    pub id: String,
    pub name: String,
    pub path: String,
    pub wired: bool,
    pub wsl: bool,
}

impl From<cloak_core::DetectedCodingTool> for DetectedCodingTool {
    fn from(t: cloak_core::DetectedCodingTool) -> Self {
        Self {
            id: t.id,
            name: t.name,
            path: t.path,
            wired: t.wired,
            wsl: t.wsl,
        }
    }
}

/// Outcome returned after 1-Click reversible wiring of a coding tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireOutcome {
    pub tool_id: String,
    pub tool_name: String,
    pub mode: String,
    pub config_path: String,
    pub summary: String,
    pub launch_hint: Option<String>,
}

impl From<CoreWireOutcome> for WireOutcome {
    fn from(o: CoreWireOutcome) -> Self {
        let mode = match o.mode {
            WiringMode::NativeConfig => "nativeConfig",
            WiringMode::EnvProfile => "envProfile",
        };
        Self {
            tool_id: o.tool_id,
            tool_name: o.tool_name,
            mode: mode.to_string(),
            config_path: o.config_path,
            summary: o.summary,
            launch_hint: o.launch_hint,
        }
    }
}

/// Result of verifying live localhost CloakDoor auth & latency (`test_door_connection`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorConnectionCheck {
    pub ok: bool,
    pub status_code: u16,
    pub latency_ms: u64,
    pub summary: String,
}

impl From<CoreDoorCheck> for DoorConnectionCheck {
    fn from(c: CoreDoorCheck) -> Self {
        Self {
            ok: c.ok,
            status_code: c.status_code,
            latency_ms: c.latency_ms,
            summary: c.summary,
        }
    }
}

/// Connected app registered with a scoped CloakDoor API key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppDto {
    pub id: String,
    pub name: String,
    pub key_prefix: String,
    pub route: Option<DoorRoute>,
    pub effective_route: DoorRoute,
    pub local_only: bool,
    pub model_override: Option<String>,
    pub allowed_alternatives: Vec<DoorRoute>,
    pub paused: bool,
    /// Shows the app's private cloud switch in the tray.
    pub pinned: bool,
    pub spent_today_micro_usd: u64,
    pub reserved_today_micro_usd: u64,
    pub spent_this_month_micro_usd: u64,
    pub reserved_this_month_micro_usd: u64,
    /// The app's own limits; `None` follows the global spending limits.
    pub daily_limit_micro_usd: Option<u64>,
    pub monthly_limit_micro_usd: Option<u64>,
    pub per_request_limit_micro_usd: Option<u64>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub created_at: String,
}

/// One connected app's rules as the rules dialog saves them (`AppPolicySheet` on the Mac).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRulesDto {
    /// Sent only when the dialog's switch was changed.
    pub local_only: Option<bool>,
    pub route: Option<DoorRoute>,
    pub model_override: String,
    pub allowed_alternatives: Vec<DoorRoute>,
    pub daily_limit_micro_usd: Option<u64>,
    pub monthly_limit_micro_usd: Option<u64>,
    pub per_request_limit_micro_usd: Option<u64>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub paused: bool,
}

impl ConnectedAppDto {
    pub fn from_core(
        app: &CoreConnectedAppDto,
        key_fingerprint: String,
        default_route: DoorRoute,
        profile: SecurityProfile,
        spend: AppSpendSummary,
    ) -> Self {
        let configured_route: Option<DoorRoute> = app.policy.route.map(Into::into);
        let candidate = configured_route.unwrap_or(default_route);
        let effective_route = if !app.policy.local_only && profile.allows_route(candidate) {
            candidate
        } else {
            DoorRoute::Local
        };
        Self {
            id: app.id.to_string(),
            name: app.name.clone(),
            key_prefix: key_fingerprint,
            route: configured_route,
            effective_route,
            local_only: app.policy.local_only,
            model_override: app.policy.model_override.clone(),
            allowed_alternatives: app
                .policy
                .allowed_alternatives
                .iter()
                .map(|&r| r.into())
                .collect(),
            paused: app.policy.is_paused,
            pinned: app.policy.pinned_to_menu_bar,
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

/// Returned once when a new Connected App is created so the user can copy its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAppResponse {
    pub app: ConnectedAppDto,
    pub one_time_api_key: String,
}

/// Redacted "What Cloak blocked or sent" receipt shown in Recent Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntryDto {
    pub id: String,
    pub timestamp: String,
    pub app_name: String,
    pub route: DoorRoute,
    pub model: String,
    pub status: String,
    pub secrets_blocked: u32,
    pub entities_masked: u32,
    pub secret_kinds: Vec<String>,
    pub cost_micro_usd: u64,
    pub summary: String,
    pub destination_host: String,
    pub privacy_mode: String,
    pub signature_status: Option<String>,
    pub redacted_wire_preview: String,
}

impl From<cloak_core::ActivityEntryDto> for ActivityEntryDto {
    fn from(entry: cloak_core::ActivityEntryDto) -> Self {
        let route: DoorRoute = entry.route.into();
        let status = match entry.stage.as_str() {
            "blocked" => "blocked",
            "answered" if entry.shielded_count > 0 => "scrubbed",
            "answered" => "allowed",
            other => other,
        };
        let wire_preview = if !entry.blocked_secret_kinds.is_empty() {
            format!(
                "Blocked before sending to {}. Found {}. Nothing was sent.",
                route.display_name(),
                entry.blocked_secret_kinds.join(", ")
            )
        } else if entry.error_code.is_some() {
            format!("{} didn't answer ({} ms).", route.display_name(), entry.duration_ms)
        } else {
            format!(
                "Answered by {} in {} ms. Cloak replaced {} personal details and restored {}. Prompts are never saved.",
                route.display_name(),
                entry.duration_ms,
                entry.shielded_count,
                entry.restored_count
            )
        };
        Self {
            id: entry.id.to_string(),
            timestamp: entry.timestamp.to_rfc3339(),
            app_name: entry.app_name,
            route,
            model: entry.model.unwrap_or_else(|| "default".to_string()),
            status: status.to_string(),
            secrets_blocked: entry.blocked_secret_kinds.len() as u32,
            entities_masked: entry.shielded_count as u32,
            secret_kinds: entry.blocked_secret_kinds,
            cost_micro_usd: 0,
            summary: entry.summary,
            destination_host: route.destination_host().to_string(),
            privacy_mode: format!("Through Cloak · {}", route.display_name()),
            signature_status: None,
            redacted_wire_preview: wire_preview,
        }
    }
}

/// Result of deterministic local Privacy Shield scrub preview (`scrub_preview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrubPreviewResult {
    pub scrubbed: String,
    pub secret_count: u32,
    pub secret_kinds: Vec<String>,
    pub entity_count: u32,
}

/// Speaker of an earlier message in a Chat conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatRole {
    User,
    Assistant,
}

/// Kind of local attachment read on this PC (`CloakChat/LocalContext.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatAttachmentKind {
    #[default]
    Text,
    Pdf,
    Document,
    Image,
    /// A recording, carried as its transcript.
    Audio,
    /// A video, carried as the transcript of its sound track.
    Video,
}

/// A local file, image or recording attached to a Chat message, read strictly on this PC
/// (`read_chat_attachment`). Its contents go only to a Local AI chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatAttachment {
    pub name: String,
    #[serde(default)]
    pub text: String,
    /// Only the first part of the file is kept.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub kind: ChatAttachmentKind,
    /// Optional human-readable detail (e.g. `"3 pages"`, `"640×480"`, `"DOCX"`, `"4m 12s · Transcript"`).
    #[serde(default)]
    pub detail: Option<String>,
    /// In-memory base64 image payload for Local AI vision models only (never saved to SQLite).
    #[serde(default)]
    pub image_data_base64: Option<String>,
    /// Verified image MIME type (e.g. `"image/png"`).
    #[serde(default)]
    pub image_mime_type: Option<String>,
}

/// An earlier message of the conversation, sent with each new Chat turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatHistoryMessage {
    pub role: ChatRole,
    pub content: String,
    /// On a message of the person's that was reworded on this PC, the text sent in its place.
    pub reworded: Option<String>,
    /// The files attached to it whose text Cloak still holds.
    pub attachments: Vec<ChatAttachment>,
}

impl ChatHistoryMessage {
    /// The text a cloud provider got for this message, and gets again with each new turn
    /// (`Chat.Turn.sent`).
    pub fn sent(&self) -> &str {
        self.reworded.as_deref().unwrap_or(&self.content)
    }
}

/// Which wording of its new message a Chat turn sends (plan row 19, `Chat.Turn.reworded`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TurnWording {
    /// As written, to a route that never rewords or with Never reword on.
    AsWritten,
    /// As written, because the person pressed Send Original Text for this turn.
    Original,
    /// Reworded on this PC; this text is sent in place of the prompt.
    Reworded { text: String },
}

/// Input payload for `send_chat_turn`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnRequest {
    /// Made by the front end; the turn's one id, on its events and its response.
    pub turn_id: uuid::Uuid,
    /// The chat the turn is asked in, whose Tor identity its Venice and
    /// Boundless requests carry.
    pub chat_id: String,
    pub route: DoorRoute,
    pub model: String,
    /// The new message as the person wrote it.
    pub prompt: String,
    /// Which wording of it is sent; `send_chat_turn` checks it before anything leaves.
    pub wording: TurnWording,
    /// Earlier messages of this conversation, oldest first.
    pub history: Vec<ChatHistoryMessage>,
    /// Files attached to this message.
    pub attachments: Vec<ChatAttachment>,
    #[serde(default)]
    pub allow_scrub_and_send: bool,
    /// Explicitly allow a single turn to proceed regex-only when Smart masking (`NewmeanPII`)
    /// is enabled in Block mode but unavailable (`docs/windows-plan.md` row 22).
    #[serde(default)]
    pub allow_degraded_neural: bool,
    /// Search the approved folders for notes to send with this turn.
    pub use_rag: bool,
    /// The chat was continued from a local chat; local notes stay on this PC.
    #[serde(default)]
    pub continued: bool,
    /// The fingerprint `review_chat_turn` gave when the person reviewed this
    /// request; a cloud request that no longer matches it is not sent.
    #[serde(default)]
    pub reviewed: Option<String>,
    /// How this chat's Venice turns are paid, kept from its first Venice turn;
    /// none takes the setting (`conversation?.venice?.pays ?? settings.venicePays`).
    #[serde(default)]
    pub pays: Option<VenicePays>,
}

/// One earlier message of a reviewed request, as the provider receives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewMessageDto {
    pub role: ChatRole,
    pub content: String,
}

/// Result of `review_chat_turn`: the exact request a cloud Chat turn would send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatTurnReviewDto {
    Ready {
        request: Box<SentRequestDto>,
        /// The earlier messages sent with it, oldest first.
        earlier: Vec<ReviewMessageDto>,
        /// Hands the reviewed request to `send_chat_turn` as `reviewed`.
        fingerprint: String,
        /// Zero-network pre-send cost estimate (excluded from `fingerprint`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_estimate: Option<Box<CloudCostEstimate>>,
        /// Set when Smart masking was unavailable and the request fell back to regex-only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        degraded_privacy_reason: Option<String>,
    },
    /// The secret scan or Smart masking fail-closed policy stops the turn before anything leaves.
    Blocked {
        reason: String,
        #[serde(default)]
        neural_pii_blocked: bool,
    },
}

/// Minimal line-cited local RAG reference attached to a Chat turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagCitationDto {
    pub relative_path: String,
    pub citation: String,
    pub snippet: String,
}

impl From<&cloak_core::RagHit> for RagCitationDto {
    fn from(hit: &cloak_core::RagHit) -> Self {
        Self {
            relative_path: hit.relative_path.clone(),
            citation: hit.citation.clone(),
            snippet: hit.snippet.clone(),
        }
    }
}

/// Why a Chat turn ended without an answer. Its `reply` then says what went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatTurnFailure {
    /// Cloak stopped before contacting the provider.
    NotSent,
    /// The request went out, and the provider returned an error or an empty completion.
    MayHaveSent,
}

/// Result of a Chat or Quick Bar turn with Privacy Shield pre-check metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnResponse {
    pub id: String,
    pub route: DoorRoute,
    pub model: String,
    pub reply: String,
    pub blocked: bool,
    pub block_reason: Option<String>,
    /// Set when the turn failed; `None` for an answer or a blocked turn.
    pub failure: Option<ChatTurnFailure>,
    /// The person stopped the turn (`stop_chat_turn`); `failure` then says
    /// whether its request had gone out.
    pub stopped: bool,
    pub secrets_detected: u32,
    pub secret_kinds: Vec<String>,
    pub entities_masked: u32,
    pub cost_micro_usd: u64,
    /// What the provider counted for the reply; `None` when it reported nothing.
    pub tokens: Option<cloak_door::Tokens>,
    /// Placeholders Cloak put back into the reply on this PC.
    pub restored_count: u32,
    /// The NEAR response signature result; `None` off NEAR or when nothing came back.
    pub near_signature: Option<NearSignatureDto>,
    /// What went to the provider; `None` when nothing left this PC.
    pub sent_request: Option<SentRequestDto>,
    pub guarantees: Vec<String>,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citations: Option<Vec<RagCitationDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attestation_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surplus_receipt: Option<SurplusTurnReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_receipt: Option<CloudUsageReceipt>,
    /// True when blocked because Smart masking (`NewmeanPII`) is enabled in Block mode and unavailable.
    #[serde(default)]
    pub neural_pii_blocked: bool,
    /// Non-empty when Smart masking was unavailable and this turn proceeded in regex-only mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded_privacy_reason: Option<String>,
}

/// The details of a NEAR response signature Cloak verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearSignedDto {
    pub completion: String,
    pub algorithm: String,
    pub signer_key: String,
    pub request_hash: String,
    pub response_hash: String,
}

/// The NEAR response signature result on one Chat reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum NearSignatureDto {
    ModelVerified(NearSignedDto),
    GatewayVerified(NearSignedDto),
    Unavailable { completion: Option<String> },
    /// The signature did not match the reply, so the reply was blocked.
    InvalidBlocked,
    /// Firewall rules require a verified signature and none came, so the reply was blocked.
    UnavailableBlocked,
}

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
    fn from(signature: cloak_door::NearResponseSignature) -> Self {
        match signature {
            cloak_door::NearResponseSignature::Verified {
                kind,
                chat_id,
                signing_algo,
                signing_address,
                request_hash,
                response_hash,
            } => {
                let signed = NearSignedDto {
                    completion: chat_id,
                    algorithm: signing_algo,
                    signer_key: signing_address,
                    request_hash,
                    response_hash,
                };
                match kind {
                    cloak_door::NearSigner::ModelServer => Self::ModelVerified(signed),
                    cloak_door::NearSigner::Gateway => Self::GatewayVerified(signed),
                }
            }
            cloak_door::NearResponseSignature::Unavailable { chat_id, .. } => {
                Self::Unavailable { completion: chat_id }
            }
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

/// What a cloud Chat turn handed to its provider, sent on `cloak://chat-outgoing`
/// just before the request goes out and kept on the turn's response. Never holds
/// a key, a header, or a detail Cloak replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SentRequestDto {
    pub turn_id: String,
    pub sent_at: String,
    pub route: DoorRoute,
    pub model: String,
    pub destination: String,
    pub via_tor: bool,
    /// The new message exactly as the provider receives it.
    pub message: String,
    /// The message was reworded on this PC before it was sent.
    pub rewritten_locally: bool,
    pub masked_count: u32,
    pub masked_kinds: Vec<String>,
    pub secrets_scrubbed: u32,
    pub secret_kinds: Vec<String>,
    pub earlier_messages: u32,
    /// Local notes sent with the message, by file.
    pub note_files: Vec<String>,
    pub spending_method: String,
    pub spending_detail: String,
}

/// Payload emitted to the non-activating Tripwire HUD window (`cloak://tripwire-prompt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TripwirePromptEvent {
    pub id: String,
    pub app_name: String,
    pub destination: String,
    pub secret_kinds: Vec<String>,
    pub can_reroute_local: bool,
    pub timeout_seconds: u32,
}

/// User decision from the Secret Tripwire HUD (`block` is always fail-closed default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TripwireDecision {
    Block,
    ScrubAndSend,
    RerouteLocal,
}

// ---------------------------------------------------------------------------
// Phase-2 IPC DTOs (docs/windows-plan.md Section 4 & windows/src/types/cloak.ts)
// ---------------------------------------------------------------------------

/// Live loopback (`127.0.0.1`) OpenAI-compatible local AI server discovered on this PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredLocalServerDto {
    pub kind: String,
    pub base_url: String,
    pub models: Vec<String>,
    /// The models here that read a response effort.
    pub effort_models: Vec<String>,
    pub active: bool,
}

/// Indexed local folder tracked by SQLite FTS5 + Obsidian RAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagFolderDto {
    pub id: String,
    pub path: String,
    pub name: String,
    pub file_count: usize,
    pub chunk_count: usize,
    pub tag_count: usize,
    pub wikilink_count: usize,
    pub last_indexed_at: Option<String>,
    pub watching: bool,
}

impl RagFolderDto {
    pub fn from_core(summary: cloak_core::RagFolderSummary, watching: bool) -> Self {
        Self {
            id: summary.id,
            path: summary.path,
            name: summary.name,
            file_count: summary.file_count,
            chunk_count: summary.chunk_count,
            tag_count: summary.tag_count,
            wikilink_count: summary.wikilink_count,
            last_indexed_at: if summary.last_indexed_at.is_empty() {
                None
            } else {
                Some(summary.last_indexed_at)
            },
            watching,
        }
    }
}

/// Line-cited BM25 search hit returned by `search_rag`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagHitDto {
    pub folder_id: String,
    pub relative_path: String,
    pub citation: String,
    pub snippet: String,
    pub score: f64,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub wikilinks: Vec<String>,
}

impl From<cloak_core::RagHit> for RagHitDto {
    fn from(h: cloak_core::RagHit) -> Self {
        Self {
            folder_id: h.folder_id,
            relative_path: h.relative_path,
            citation: h.citation,
            snippet: h.snippet,
            score: h.score,
            title: h.title,
            tags: h.tags,
            wikilinks: h.wikilinks,
        }
    }
}

/// Non-secret availability status for cloud keys, sidecars, Tor SOCKS5, and local server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCredentialsStatusDto {
    pub has_near_key: bool,
    pub has_venice_key: bool,
    pub has_surplus_key: bool,
    pub near_sidecar_available: bool,
    pub near_sidecar_path: Option<String>,
    pub sender_sidecar_available: bool,
    pub tor_socks_available: bool,
    pub tor_socks_addr: Option<String>,
    pub active_local_server_url: Option<String>,
}

/// One Smart Private Cloud preset's cloud provider for Chat (the Mac's
/// `SmartPrivateDecision`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartPrivateSuggestionDto {
    pub preset: SmartPrivatePreset,
    pub route: DoorRoute,
    /// The provider can answer now; otherwise it is the one to add funds or a key for.
    pub ready: bool,
}

/// Live hardware Intel TDX + GPU enclave attestation result from `verify_near_tee`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearAttestationResultDto {
    pub ok: bool,
    pub model: String,
    pub model_servers: usize,
    pub gpus: usize,
    pub model_key_fingerprint: Option<String>,
    pub gateway_tls_sha256: Option<String>,
    pub tls_protocol: Option<String>,
    pub tls_key_exchange: Option<String>,
    pub hybrid_pqc: bool,
    pub summary: String,
}

/// Live Direct Venice API key & model catalog verification (`test_venice_connection`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceConnectionCheckDto {
    pub ok: bool,
    pub model_count: usize,
    pub sample_models: Vec<String>,
    pub via_tor: bool,
    pub latency_ms: u64,
    pub summary: String,
}

/// Self-custodial wallet rail kind matching `WalletKind` & `.cloakvault` format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultWalletKind {
    Tempo,
    Venice,
    Surplus,
    Arc,
    Zkapi,
}

impl TryFrom<VaultWalletKind> for cloak_core::WalletKind {
    type Error = String;

    fn try_from(k: VaultWalletKind) -> Result<Self, Self::Error> {
        match k {
            VaultWalletKind::Tempo => Ok(Self::Tempo),
            VaultWalletKind::Venice => Ok(Self::Venice),
            VaultWalletKind::Surplus => Ok(Self::Surplus),
            VaultWalletKind::Arc => Ok(Self::Arc),
            VaultWalletKind::Zkapi => Err(
                "zkAPI uses a sealed LUKS2 payment disk inside the Phase-3 Hyper-V microVM rather than a host .cloakvault wallet. Create a Tempo, Venice, Surplus, or Arc wallet here."
                    .to_string(),
            ),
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

/// Safe public wallet DTO — structurally NEVER contains private key material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultWalletDto {
    pub id: String,
    pub kind: VaultWalletKind,
    pub address: String,
    pub label: String,
    pub created_at: String,
}

impl From<cloak_core::VaultWalletSummary> for VaultWalletDto {
    fn from(w: cloak_core::VaultWalletSummary) -> Self {
        Self {
            id: w.id.to_string(),
            kind: w.kind.into(),
            address: w.address,
            label: w.label,
            created_at: w.created_at.to_rfc3339(),
        }
    }
}

/// Outcome of exporting encrypted wallets into a portable `.cloakvault` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultExportResultDto {
    pub path: String,
    pub entry_count: usize,
    pub sha256_prefix: String,
    pub summary: String,
}

impl From<cloak_core::VaultExportSummary> for VaultExportResultDto {
    fn from(s: cloak_core::VaultExportSummary) -> Self {
        Self {
            path: s.path,
            entry_count: s.entry_count,
            sha256_prefix: s.sha256_prefix,
            summary: s.summary,
        }
    }
}

/// Pure read-only verification preview of a `.cloakvault` backup file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultInspectResultDto {
    pub version: u32,
    pub exported_at: String,
    pub entries: Vec<VaultWalletDto>,
}

impl From<cloak_core::VaultInspectSummary> for VaultInspectResultDto {
    fn from(s: cloak_core::VaultInspectSummary) -> Self {
        Self {
            version: s.version,
            exported_at: s.exported_at.to_rfc3339(),
            entries: s.entries.into_iter().map(VaultWalletDto::from).collect(),
        }
    }
}

/// Result of importing wallets from a verified `.cloakvault` backup file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultImportResultDto {
    pub imported_count: usize,
    pub skipped_duplicates: usize,
    pub wallets: Vec<VaultWalletDto>,
}

impl From<cloak_core::VaultImportSummary> for VaultImportResultDto {
    fn from(s: cloak_core::VaultImportSummary) -> Self {
        Self {
            imported_count: s.imported_count,
            skipped_duplicates: s.skipped_duplicates,
            wallets: s.wallets.into_iter().map(VaultWalletDto::from).collect(),
        }
    }
}

// ---------------------------------------------------------------------------
// Phase-2 Completion & Phase-3 DTOs (docs/windows-plan.md Section 5 verbatim)
// ---------------------------------------------------------------------------

/// Partial update patch for Surplus Intelligence routing & payment preferences.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusSettingsPatchDto {
    pub privacy_level: Option<SurplusPrivacyLevel>,
    pub require_zdr: Option<bool>,
    pub trusted_only: Option<bool>,
    pub route_objective: Option<SurplusRouteObjective>,
    pub min_discount_pct: Option<Option<u8>>,
    pub provider_pin: Option<Option<String>>,
    #[serde(rename = "maxTurnMicroUSD", alias = "maxTurnMicroUsd")]
    pub max_turn_micro_usd: Option<u64>,
    pub prefer_permit2_upto: Option<bool>,
}

/// Unified chronological Activity feed row merging Door requests, Permission audit, and Spend receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedActivityEntryDto {
    pub id: String,
    pub timestamp: String,
    /// `"door"` | `"permission"` | `"spend"`
    pub source: String,
    pub actor: String,
    pub status: String,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_text: Option<String>,
}

/// Serializable file export payload returned by CSV/JSON/Markdown export commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudActivityExportDto {
    pub filename: String,
    pub mime_type: String,
    pub content: String,
}

/// Single non-custodial chain balance row matching macOS `v0.6.4` `UnifiedBalanceSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainBalanceRowDto {
    pub id: String,
    pub name: String,
    pub asset_label: String,
    pub amount_text: String,
    pub detail_text: Option<String>,
    pub has_balance: bool,
    pub address: Option<String>,
}

/// Aggregated honest per-chain wallet balance summary across Arc, Base, Tempo, and Ethereum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainBalanceSummaryDto {
    pub total_formatted_usd: String,
    pub total_eth_text: Option<String>,
    pub is_eth_only: bool,
    pub is_low_balance: bool,
    pub exceeds_beta_guidance: bool,
    pub chains: Vec<ChainBalanceRowDto>,
}

/// Optional stored wallet addresses attached to per-chain balance rows (public EIP-55 only).
#[derive(Debug, Clone, Default)]
pub struct ChainWalletAddresses {
    pub arc: Option<String>,
    pub base: Option<String>,
    pub tempo: Option<String>,
    pub ethereum: Option<String>,
}

impl ChainBalanceSummaryDto {
    pub fn from_core(summary: ChainBalanceSummary, addresses: &ChainWalletAddresses) -> Self {
        let chains = summary
            .chains
            .into_iter()
            .map(|row| {
                let (id_str, address) = match row.id {
                    ChainId::Arc => ("arc", addresses.arc.clone()),
                    ChainId::Base => ("base", addresses.base.clone()),
                    ChainId::Tempo => ("tempo", addresses.tempo.clone()),
                    ChainId::Ethereum => ("ethereum", addresses.ethereum.clone()),
                };
                ChainBalanceRowDto {
                    id: id_str.to_string(),
                    name: row.name,
                    asset_label: row.asset_label,
                    amount_text: row.amount_text,
                    detail_text: row.detail_text,
                    has_balance: row.has_balance,
                    address,
                }
            })
            .collect();

        Self {
            total_formatted_usd: summary.total_formatted_usd,
            total_eth_text: summary.total_eth_text,
            is_eth_only: summary.is_eth_only,
            is_low_balance: summary.is_low_balance,
            exceeds_beta_guidance: summary.exceeds_beta_guidance,
            chains,
        }
    }
}

/// Request payload for `quote_chain_bridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeQuoteRequestDto {
    pub origin: BridgeAsset,
    pub destination: BridgeAsset,
    pub amount_text: String,
    #[serde(default)]
    pub custom_recipient: Option<String>,
}

/// Validated Relay.link cross-rail bridge quote presented for explicit user review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeQuoteDto {
    pub request_id: String,
    pub origin: BridgeAsset,
    pub destination: BridgeAsset,
    pub amount_in_formatted: String,
    pub amount_in_symbol: String,
    pub amount_out_formatted: String,
    pub amount_out_symbol: String,
    pub fee_usd: String,
    pub eta_seconds: u64,
    pub gasless_permit: bool,
    pub deposit_address: String,
    pub privacy_notice: String,
    pub circle_note: Option<String>,
}

impl BridgeQuoteDto {
    pub fn from_core(
        origin: BridgeAsset,
        destination: BridgeAsset,
        quote: &RelayBridgeQuote,
    ) -> Self {
        let deposit_address = quote
            .deposit_address
            .clone()
            .or_else(|| quote.base_permit.as_ref().map(|p| p.to.clone()))
            .unwrap_or_default();
        Self {
            request_id: quote.request_id.clone(),
            origin,
            destination,
            amount_in_formatted: quote.amount_in_formatted.clone(),
            amount_in_symbol: quote.amount_in_symbol.clone(),
            amount_out_formatted: quote.amount_out_formatted.clone(),
            amount_out_symbol: quote.amount_out_symbol.clone(),
            fee_usd: format!("${:.2}", quote.total_fee_usd()),
            eta_seconds: quote.time_estimate_seconds,
            gasless_permit: matches!(quote.execution_kind, BridgeExecutionKind::BaseEip3009Permit),
            deposit_address,
            privacy_notice: CrossRailBridgePolicy::privacy_notice(origin, destination),
            circle_note: CrossRailBridgePolicy::circle_alternative_note(origin, destination),
        }
    }
}

/// Request payload for `execute_chain_bridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeExecuteRequestDto {
    pub request_id: String,
    pub origin: BridgeAsset,
    pub destination: BridgeAsset,
    pub amount_text: String,
    #[serde(default)]
    pub custom_recipient: Option<String>,
}

/// Persistent cross-rail bridge transfer journal item shown in `BridgeModal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeTransferRecordDto {
    pub request_id: String,
    pub origin: BridgeAsset,
    pub destination: BridgeAsset,
    pub amount_in_formatted: String,
    pub amount_in_symbol: String,
    pub amount_out_formatted: String,
    pub amount_out_symbol: String,
    pub fee_usd: String,
    pub status: String,
    pub tx_hash: Option<String>,
    pub summary: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Normalizes Relay.link settlement statuses to the UI's canonical status badges.
pub fn normalize_bridge_status(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "success" | "completed" | "settled" => "completed".to_string(),
        "failure" | "failed" | "refund" | "refunded" => "failed".to_string(),
        "submitted" | "waiting" | "pending" | "depositing" | "delayed" | "" => "pending".to_string(),
        other => other.to_string(),
    }
}

impl BridgeTransferRecordDto {
    pub fn from_core(record: &BridgeTransferRecord, cached_fee_usd: Option<String>) -> Self {
        let normalized_status = normalize_bridge_status(&record.status);
        let tx_hash = record
            .destination_tx_hash
            .clone()
            .or_else(|| record.origin_tx_hash.clone());
        let mode_note = if record.gasless_permit {
            "gasless EIP-3009 permit"
        } else {
            "Relay deposit"
        };
        let summary = format!(
            "{} {} ({}) → {} {} ({}) via {mode_note} · {normalized_status}",
            record.amount_in_formatted,
            record.amount_in_symbol,
            record.origin.chain_name(),
            record.amount_out_formatted,
            record.amount_out_symbol,
            record.destination.chain_name(),
        );
        Self {
            request_id: record.request_id.clone(),
            origin: record.origin,
            destination: record.destination,
            amount_in_formatted: record.amount_in_formatted.clone(),
            amount_in_symbol: record.amount_in_symbol.clone(),
            amount_out_formatted: record.amount_out_formatted.clone(),
            amount_out_symbol: record.amount_out_symbol.clone(),
            fee_usd: cached_fee_usd.unwrap_or_else(|| "—".to_string()),
            status: normalized_status,
            tx_hash,
            summary,
            created_at: record.created_at.to_rfc3339(),
            updated_at: record.updated_at.to_rfc3339(),
        }
    }
}

/// Whether a local model reads a response effort, by the Mac's rule for model
/// names (`LocalModelCatalog.externalCapabilities`); spaces are ignored so
/// "Qwen 3.5" counts as Qwen3.
pub fn takes_response_effort(model: &str) -> bool {
    let name: String = model
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    ["inkling", "qwen3", "deepseek-r1", "daisyrose", "gpt-oss"]
        .iter()
        .any(|family| name.contains(family))
}

/// Curated GGUF model catalog row with SHA-256 provenance and disk install state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GgufModelStatusDto {
    pub id: String,
    pub name: String,
    pub role: String,
    pub quant: String,
    pub repo: String,
    pub filename: String,
    pub download_gb: f64,
    pub working_memory_gb: f64,
    /// Memory this PC needs to run the model: its working memory, 2 GB for the engine and
    /// 4 GB kept for Windows, the Mac's rule (`Manifest.swift` `localOverhead`, `Checks.swift`
    /// `keptForMacOS`).
    pub needs_memory_gb: u64,
    pub tested_context: String,
    pub capabilities: Vec<String>,
    pub has_vision_mmproj: bool,
    pub recommended: bool,
    pub installed: bool,
    /// Bytes already on this PC, a paused download's included; Continue picks up after them.
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub local_path: Option<String>,
    pub sha256_prefix: Option<String>,
    /// The model's optional Unfiltered adapter and how much of it is on this PC.
    pub unfiltered: Option<UnfilteredAdapterDto>,
}

/// An Unfiltered adapter: the id its download goes by (in command 94's progress events and for
/// Pause and Cancel), its size, what of it is on this PC and its Hugging Face repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnfilteredAdapterDto {
    pub id: String,
    pub repo: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub installed: bool,
}

impl From<&AdapterStatus> for UnfilteredAdapterDto {
    fn from(status: &AdapterStatus) -> Self {
        Self {
            id: status.spec.id.clone(),
            repo: status.spec.repo.clone(),
            total_bytes: status.spec.file.size,
            downloaded_bytes: status.downloaded_bytes,
            installed: status.installed,
        }
    }
}

/// The model that rewords a message on this PC (command 300), as the Mac's `ModelDownload` shows
/// it for `Manifest.rewordingModel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewordingModelDto {
    /// The id its download goes by, in command 94's progress events and for Pause and Cancel
    /// (commands 86 and 87).
    pub id: String,
    pub name: String,
    pub state: RewordingModelState,
    pub total_bytes: u64,
    /// Bytes already on this PC, a paused download's included; Download continues after them.
    pub downloaded_bytes: u64,
    /// Memory this PC needs while Cloak rewords: all of Cloak's and 4 GB kept for Windows, the
    /// Mac's rule (`Checks.hardwareCheck`).
    pub needs_memory_gb: u64,
    pub fits: bool,
    /// Why Download can't start, in the Mac's words (`DownloadSection.text`).
    pub blocked: Option<String>,
    /// Installed on a PC it fits.
    pub can_reword: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewordingModelState {
    Installed,
    NotInstalled,
    Downloading,
}

/// How a rewrite ended (command 303): its reworded texts, or why it stopped, with the words for
/// the screen (the Mac's `Chat.Stop`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RewordOutcomeDto {
    Reworded {
        texts: Vec<String>,
    },
    Stopped {
        reason: RewordStopReason,
        title: String,
        /// What to do next; empty when there is nothing to do.
        detail: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewordStopReason {
    TooLong,
    TimedOut,
    Refused,
    Cancelled,
    Stopped,
}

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
            ModelRole::Everyday => "everyday",
            ModelRole::FastSmall => "fastSmall",
            ModelRole::CodingTools => "codingTools",
            ModelRole::MoreModels => "specialist",
        };
        let primary_file = spec
            .files
            .iter()
            .find(|f| f.is_weights_gguf())
            .or_else(|| spec.files.first());
        let filename = primary_file.map(|f| f.path.clone()).unwrap_or_default();
        let sha256_prefix = primary_file
            .filter(|f| !f.sha256.trim().is_empty())
            .map(|f| f.sha256.chars().take(12).collect());
        let download_gb = ((spec.total_bytes as f64 / 1_073_741_824.0) * 10.0).round() / 10.0;
        let tested_context = format!("{}k", (spec.context_tokens / 1024).max(1));

        let mut capabilities = Vec::new();
        if spec.has_mmproj {
            capabilities.push("Photos".to_string());
        }
        match spec.id.as_str() {
            "smollm2-360m-instruct" => capabilities.push("Text chat".to_string()),
            "qwen3-4b" => {
                capabilities.extend(["Text chat".to_string(), "Library sources".to_string()]);
            }
            // The models the Mac's catalog lists as tested with tools (`LocalModelCatalog.swift`).
            "qwen35-4b" | "qwen38-27b" => capabilities.push("Coding tools".to_string()),
            _ => {}
        }
        if spec.role == ModelRole::MoreModels {
            capabilities.push("Cybersecurity".to_string());
        }
        if takes_response_effort(&spec.display_name) {
            capabilities.push("Thinking depth".to_string());
        }

        Self {
            id: spec.id.clone(),
            name: spec.display_name.clone(),
            role: role.to_string(),
            quant: spec.summary.clone(),
            repo: spec.repo.clone(),
            filename,
            download_gb,
            working_memory_gb: spec.memory_gib,
            needs_memory_gb: (spec.memory_gib + 2.0 + 4.0).ceil() as u64,
            tested_context,
            capabilities,
            has_vision_mmproj: spec.has_mmproj,
            recommended: spec.id == "inkling-2-mini-2.6",
            installed: status.installed,
            downloaded_bytes: status.installed_bytes.saturating_add(status.partial_bytes),
            total_bytes: spec.total_bytes,
            local_path: status
                .weights_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            sha256_prefix,
            unfiltered: status.unfiltered.as_ref().map(UnfilteredAdapterDto::from),
        }
    }
}

/// Snapshot of the curated local GGUF catalog, detected GPU backend, and `llama-server` presence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GgufCatalogSnapshotDto {
    pub gpu_backend: String,
    pub models_dir: String,
    pub llama_server_available: bool,
    pub llama_server_path: Option<String>,
    /// This PC's installed memory in whole GB; `None` when Windows doesn't report it.
    pub memory_gb: Option<u64>,
    #[serde(default)]
    pub active_downloads: Vec<String>,
    pub models: Vec<GgufModelStatusDto>,
}

/// Streaming GGUF download + SHA-256 verification progress event (`cloak://model-download-progress`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadProgressEvent {
    pub model_id: String,
    pub file_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
    pub phase: String,
    pub message: String,
}

/// Supervised loopback `llama-server` runtime status DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedLlamaStatusDto {
    pub running: bool,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub base_url: Option<String>,
    pub gpu_backend: String,
    pub has_vision_mmproj: bool,
    pub summary: String,
    /// Why the last start of a downloaded model stopped before it ran, until a start, a
    /// download or a delete of that model.
    pub stop: Option<ModelStopDto>,
}

impl ManagedLlamaStatusDto {
    pub fn new(s: cloak_door::ManagedLlamaStatus, stop: Option<ModelStopDto>) -> Self {
        Self {
            running: s.running,
            model_id: s.model_id,
            model_name: s.model_name,
            base_url: s.base_url,
            gpu_backend: s.gpu_backend.label().to_string(),
            has_vision_mmproj: s.has_vision_mmproj,
            summary: s.summary,
            stop,
        }
    }
}

/// The one fix beside a model stop (the Mac's `Fix`, `RegentsCloak/Fix.swift`). Both run the
/// model's download (command 42), which checks each file already on this PC against its
/// fingerprint and fetches again only those missing or changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelFix {
    /// **Download Model**.
    Download,
    /// **Repair Model**, with **Show in File Explorer** beside it on Local Models.
    Repair,
}

/// A downloaded model that could not start, in the Mac's words for its rewording model, with
/// the fix for it. Only these two failures have one; every other start failure is said as it
/// came.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStopDto {
    pub model_id: String,
    pub title: String,
    pub remedy: String,
    pub fix: ModelFix,
}

impl ModelStopDto {
    /// A file of the model is not on this PC (the Mac's `modelMissing`).
    pub fn missing(model_id: &str, model_name: &str) -> Self {
        Self {
            model_id: model_id.to_string(),
            title: format!("{model_name} isn't installed."),
            remedy: "Its download may not have finished. Download the model, then start again."
                .to_string(),
            fix: ModelFix::Download,
        }
    }

    /// A file of the model no longer matches its fingerprint (the Mac's `modelChanged`).
    pub fn changed(model_id: &str, model_name: &str) -> Self {
        Self {
            model_id: model_id.to_string(),
            title: format!("{model_name} has changed."),
            remedy: "A file in its folder may have been added or edited. Delete the model's \
                     folder, download it again, then start again."
                .to_string(),
            fix: ModelFix::Repair,
        }
    }
}

/// One row of the Sealed VM checklist in Private Cloud.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HyperVPreflightCheckItemDto {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

/// Host preflight report for Cloak's sealed NIC-less Windows HCS / Hyper-V Linux MicroVM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HyperVPreflightDto {
    pub ready: bool,
    pub os_supported: bool,
    pub os_version: String,
    pub vm_compute_available: bool,
    pub compute_core_dll_found: bool,
    pub guest_kernel_found: bool,
    pub guest_initrd_found: bool,
    pub payment_disk_found: bool,
    pub tor_binary_found: bool,
    pub nicless_guaranteed: bool,
    pub remediation_powershell: Option<String>,
    pub summary: String,
    pub checks: Vec<HyperVPreflightCheckItemDto>,
}

impl From<HyperVPreflightReport> for HyperVPreflightDto {
    fn from(r: HyperVPreflightReport) -> Self {
        let remediation_powershell = if r.remediation_commands.is_empty() {
            None
        } else {
            Some(r.remediation_commands.join("; "))
        };

        let found = |present: bool| if present { "Installed" } else { "Missing" }.to_string();
        let vm_platform_on = r.vm_platform_enabled && r.computecore_available;
        let checks = vec![
            HyperVPreflightCheckItemDto {
                id: "os".to_string(),
                label: "Windows version".to_string(),
                ok: r.supported_os,
                detail: r.os_version.clone(),
            },
            HyperVPreflightCheckItemDto {
                id: "vmcompute".to_string(),
                label: "Virtual Machine Platform".to_string(),
                ok: vm_platform_on,
                detail: if vm_platform_on { "On" } else { "Off" }.to_string(),
            },
            HyperVPreflightCheckItemDto {
                id: "guest".to_string(),
                label: "VM files".to_string(),
                ok: r.kernel_image_present && r.initrd_present,
                detail: found(r.kernel_image_present && r.initrd_present),
            },
            HyperVPreflightCheckItemDto {
                id: "tor".to_string(),
                label: "Tor".to_string(),
                ok: r.tor_binary_present,
                detail: found(r.tor_binary_present),
            },
            HyperVPreflightCheckItemDto {
                id: "disk".to_string(),
                label: "Payment disk".to_string(),
                ok: r.payment_disk_present,
                detail: if r.payment_disk_present { "Ready" } else { "Not created yet" }.to_string(),
            },
            HyperVPreflightCheckItemDto {
                id: "nicless".to_string(),
                label: "Network card".to_string(),
                ok: true,
                detail: "None. All traffic goes over Tor.".to_string(),
            },
        ];

        Self {
            ready: r.ready_to_boot,
            os_supported: r.supported_os,
            os_version: r.os_version,
            vm_compute_available: r.vm_platform_enabled,
            compute_core_dll_found: r.computecore_available,
            guest_kernel_found: r.kernel_image_present,
            guest_initrd_found: r.initrd_present,
            payment_disk_found: r.payment_disk_present,
            tor_binary_found: r.tor_binary_present,
            nicless_guaranteed: true,
            remediation_powershell,
            summary: r.summary,
            checks,
        }
    }
}

/// Why Tor or the Sealed VM stopped, in the words `cloak status` prints, and whether starting
/// again can fix it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopDto {
    pub title: String,
    pub remedy: String,
    pub start_again: bool,
}

impl From<Reason> for StopDto {
    fn from(reason: Reason) -> Self {
        Self {
            title: reason.title().to_string(),
            remedy: reason.remedy().to_string(),
            start_again: reason.starts_again(),
        }
    }
}

/// Phase-3 runtime snapshot covering managed Tor, locked-on Cover Traffic, and the Hyper-V MicroVM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase3RuntimeStatusDto {
    pub tor_state: String,
    pub tor_bootstrap_percent: u8,
    pub tor_summary: String,
    pub tor_socks_addr: Option<String>,
    pub tor_binary_path: Option<String>,
    pub cover_traffic_locked_on: bool,
    pub cover_target_count: usize,
    pub hyperv_preflight: HyperVPreflightDto,
    pub vm_state: String,
    pub vm_summary: String,
    pub zkapi_ready: bool,
    /// Why Tor is stopped, when it stopped for one.
    pub tor_stop: Option<StopDto>,
    /// Why the Sealed VM is stopped, when it stopped for one.
    pub vm_stop: Option<StopDto>,
    /// The Sealed VM's last startup check.
    pub vm_last_check: Option<StartupCheck>,
}

impl Phase3RuntimeStatusDto {
    pub fn from_core(
        tor: TorStatus,
        cover_locked: bool,
        cover_targets: usize,
        preflight: HyperVPreflightReport,
        vm: VmStatus,
    ) -> Self {
        let tor_state = match tor.state {
            TorState::Bootstrapped => "running",
            TorState::Starting => "bootstrapping",
            TorState::Failed => "error",
            TorState::Stopped | TorState::Unavailable => "stopped",
        };
        let vm_state = match vm.state {
            VmState::Running => "running",
            VmState::Starting => "starting",
            VmState::Stopped => "stopped",
            VmState::Unavailable => "unavailable",
        };
        let zkapi_ready = tor.state == TorState::Bootstrapped && vm.zkapi_ready;
        Self {
            tor_state: tor_state.to_string(),
            tor_bootstrap_percent: tor.bootstrap_percent,
            tor_summary: tor.summary,
            tor_socks_addr: tor.socks_addr,
            tor_binary_path: tor.binary_path,
            cover_traffic_locked_on: cover_locked,
            cover_target_count: cover_targets,
            hyperv_preflight: HyperVPreflightDto::from(preflight),
            vm_state: vm_state.to_string(),
            vm_summary: vm.summary,
            zkapi_ready,
            tor_stop: tor.stop_reason.map(StopDto::from),
            vm_stop: vm.stop_reason.map(StopDto::from),
            vm_last_check: vm.last_check,
        }
    }
}
