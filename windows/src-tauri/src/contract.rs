//! Shared Phase-1 IPC DTOs matching `docs/windows-plan.md` Section 3 and
//! `windows/src/types/cloak.ts` verbatim (`camelCase` JSON).
//!
//! All security, firewall, spend-guard, privacy-shield, and coding-agent domain
//! logic is delegated directly to `cloak_core` — this module is strictly the
//! typed wire-contract adapter layer for the Tauri v2 frontend.

use cloak_core::{
    AppSpendSummary, ConnectedAppDto as CoreConnectedAppDto, DoorConnectionCheck as CoreDoorCheck,
    PaymentNetworkId, SpendPolicy, SpendReceipt, SpendReceiptStatus,
    SpendSnapshot as CoreSpendSnapshot, WireOutcome as CoreWireOutcome, WiringMode,
};
use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorRoute {
    Local,
    Near,
    Venice,
    Tempo,
    Zkapi,
}

impl From<DoorRoute> for cloak_core::DoorRoute {
    fn from(value: DoorRoute) -> Self {
        match value {
            DoorRoute::Local => Self::Local,
            DoorRoute::Near => Self::Near,
            DoorRoute::Venice => Self::Venice,
            DoorRoute::Tempo => Self::Tempo,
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
            Self::Zkapi => "zkAPI",
        }
    }

    pub fn destination_host(self) -> &'static str {
        match self {
            Self::Local => "127.0.0.1 (Local loopback AI)",
            Self::Near => "cloud-api.near.ai (Intel TDX + GPU TEE)",
            Self::Venice => "api.venice.ai (Zero-retention)",
            Self::Tempo => "api.boundless.computer (Tempo MPP)",
            Self::Zkapi => "zkapi.regents.sh (Tor + 1-time ZK key)",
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
    pub network: String,
    pub asset: String,
    pub leaves_this_pc: String,
    pub authorized_max_micro_usd: u64,
    pub actual_charge_micro_usd: Option<u64>,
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
        Self {
            id: r.id.to_string(),
            timestamp: r.timestamp.to_rfc3339(),
            service: r.service.clone(),
            network: network_id_to_str(r.network).to_string(),
            asset: r.asset.clone(),
            leaves_this_pc: r.leaves_this_device.clone(),
            authorized_max_micro_usd: r.authorized_max_micro_usd,
            actual_charge_micro_usd: r.actual_charge_micro_usd,
            status: status.to_string(),
        }
    }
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

/// Master application state returned by `get_app_state` and mutating commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateSnapshot {
    pub security_profile: SecurityProfile,
    pub firewall_level: FirewallLevel,
    pub firewall_snapshot: FirewallSettingsSnapshot,
    pub firewall_custom_highlights: Vec<String>,
    pub door_port: u16,
    pub door_running: bool,
    pub door_paused: bool,
    pub default_route: DoorRoute,
    pub default_model: String,
    pub smart_auto_failover: bool,
    pub private_words: String,
    pub spend_snapshot: SpendSnapshot,
    pub spend_policy: SpendPolicyDto,
    pub platform: String,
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
    pub paused: bool,
    pub spent_today_micro_usd: u64,
    pub daily_limit_micro_usd: Option<u64>,
    pub created_at: String,
}

impl ConnectedAppDto {
    pub fn from_core(
        app: &CoreConnectedAppDto,
        key_fingerprint: String,
        default_route: DoorRoute,
        profile: SecurityProfile,
        spend: AppSpendSummary,
        global_daily_limit: Option<u64>,
    ) -> Self {
        let configured_route: Option<DoorRoute> = app.policy.route.map(Into::into);
        let candidate = configured_route.unwrap_or(default_route);
        let effective_route = if profile.allows_route(candidate) {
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
            paused: app.policy.is_paused,
            spent_today_micro_usd: spend.spent_today_micro_usd,
            daily_limit_micro_usd: app.policy.daily_limit_micro_usd.or(global_daily_limit),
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
                "[BLOCKED BEFORE SEND] {} on {} — detected [{}]; 0 bytes transmitted.",
                entry.endpoint,
                route.display_name(),
                entry.blocked_secret_kinds.join(", ")
            )
        } else if let Some(code) = entry.error_code.as_deref() {
            format!(
                "[HTTP {} · {code}] {} via {} ({} ms)",
                entry.status_code,
                entry.endpoint,
                route.display_name(),
                entry.duration_ms
            )
        } else {
            format!(
                "{} via {} · {} detail(s) masked, {} restored ({} ms) — raw prompts are never logged.",
                entry.endpoint,
                route.display_name(),
                entry.shielded_count,
                entry.restored_count,
                entry.duration_ms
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
            privacy_mode: format!("CloakDoor 127.0.0.1 · {}", route.display_name()),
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

/// Input payload for `send_chat_turn`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnRequest {
    pub route: DoorRoute,
    pub model: String,
    pub prompt: String,
    #[serde(default)]
    pub allow_scrub_and_send: bool,
    #[serde(default)]
    pub use_rag: Option<bool>,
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

/// Result of a Chat or Quick Bar turn with Privacy Shield pre-check metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnResponse {
    pub id: String,
    pub route: DoorRoute,
    pub model: String,
    pub reply: String,
    pub blocked: bool,
    pub block_reason: Option<String>,
    pub secrets_detected: u32,
    pub secret_kinds: Vec<String>,
    pub entities_masked: u32,
    pub cost_micro_usd: u64,
    pub signature_status: Option<String>,
    pub guarantees: Vec<String>,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citations: Option<Vec<RagCitationDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attestation_summary: Option<String>,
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
    pub near_sidecar_available: bool,
    pub near_sidecar_path: Option<String>,
    pub sender_sidecar_available: bool,
    pub tor_socks_available: bool,
    pub tor_socks_addr: Option<String>,
    pub active_local_server_url: Option<String>,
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
    Arc,
    Zkapi,
}

impl TryFrom<VaultWalletKind> for cloak_core::WalletKind {
    type Error = String;

    fn try_from(k: VaultWalletKind) -> Result<Self, Self::Error> {
        match k {
            VaultWalletKind::Tempo => Ok(Self::Tempo),
            VaultWalletKind::Venice => Ok(Self::Venice),
            VaultWalletKind::Arc => Ok(Self::Arc),
            VaultWalletKind::Zkapi => Err(
                "zkAPI uses a sealed LUKS2 payment disk inside the Phase-3 Hyper-V microVM rather than a host .cloakvault wallet. Create a Tempo, Venice, or Arc wallet here."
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
