//! Per-window Cloud & Credits UI state backed by `cloak_ui_kit::WindowStateStore`,
//! with automatic `on_window_closed` eviction, posture-stamped notices, Pearl draft-before-save
//! URL validation, and durable UTC daily spend.

use super::schema::{CloudProviderKey, CloudTab, is_cloud_tab_allowed};
use chrono::Utc;
use cloak_core::bridge::{BridgeAsset, RelayBridgeQuote};
use cloak_core::cloud_usage::ActivityRangeFilter;
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::gray::GrayRoutingMode;
use cloak_core::pearl::{
    PEARL_EU_BASE_URL, PEARL_GLOBAL_BASE_URL, PearlConnectionProfile, PearlPersistedState,
    PearlResidency, StorePromptsPosture, preview_pearl_egress, validate_custom_base_url,
};
use cloak_core::privacy_shield::PrivacyShieldPolicy;
use cloak_core::provider_registry::{CloudPrivacyTag, RuntimePrivacyContext};
use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::ensure_global_window_eviction;
use gpui_kit::component::input::InputState;
use gpui_kit::{App, Entity, Subscription, Window};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrbioModeTab {
    #[default]
    Incognito,
    Gateway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpenGradientTab {
    #[default]
    PrivateOhttp,
    VerifiedX402,
}

#[derive(Debug, Clone)]
pub struct PearlReceiptRow {
    pub id: String,
    pub timestamp_label: String,
    pub residency: PearlResidency,
    pub model_id: String,
    pub cost_micro_usd: u64,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct NearTraceRow {
    pub id: String,
    pub model: String,
    pub stage_label: String,
    pub tdx_verified: bool,
    pub ed25519_verified: bool,
    pub gateway_tls_sha256: String,
    pub wire_receipt_sha256: String,
    pub latency_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudPostureStamp {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub local_gen: u64,
    pub effective_profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
}

impl CloudPostureStamp {
    fn cloud_blocked(self) -> bool {
        self.offline || self.effective_profile == SecurityProfile::LocalOnly
    }

    fn invalidates(self, saved: Self) -> bool {
        self.cloud_blocked() || self != saved
    }

    fn stale_proof(self, saved: Option<Self>, via_tor: bool) -> bool {
        saved.is_some_and(|old| self.invalidates(old) || (via_tor && !self.tor_available))
    }
}

#[derive(Debug, Clone)]
pub struct StampedNote {
    pub text: String,
    pub stamp: CloudPostureStamp,
}

impl StampedNote {
    pub fn current(&self, live: CloudPostureStamp) -> Option<&str> {
        (self.stamp == live).then_some(self.text.as_str())
    }
}

pub type CloudAbortSlot = crate::state::AbortSlot;

/// In-memory single-use OpenRouter PKCE session with redacted Debug and explicit clear.
#[derive(Clone)]
pub struct OpenRouterPendingPkce {
    pub auth_url: String,
    pub state: String,
    pub expires_at_unix: i64,
    verifier: Arc<Mutex<Option<SecretBuf>>>,
}

impl fmt::Debug for OpenRouterPendingPkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenRouterPendingPkce")
            .field("auth_url", &"<redacted>")
            .field("state", &"<redacted>")
            .field("expires_at_unix", &self.expires_at_unix)
            .field("verifier", &"<redacted>")
            .finish()
    }
}

impl OpenRouterPendingPkce {
    pub fn new(auth_url: String, state: String, expires_at_unix: i64, verifier: SecretBuf) -> Self {
        Self {
            auth_url,
            state,
            expires_at_unix,
            verifier: Arc::new(Mutex::new(Some(verifier))),
        }
    }

    pub fn take_verifier(&self) -> Option<SecretBuf> {
        self.verifier
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn clear(&self) {
        *self.verifier.lock().unwrap_or_else(|err| err.into_inner()) = None;
    }
}

/// Safe secret-free snapshot of `EncryptedCredentialStore` and Orbio OAuth state on disk.
#[derive(Debug, Clone, Default)]
pub struct ProviderVaultSnapshot {
    pub loaded: bool,
    pub configured_keys: BTreeMap<String, String>,
    pub wallet_addresses: BTreeMap<String, String>,
    pub backing_label: String,
    pub orbio_oauth_state: Option<String>,
    pub orbio_balance_label: Option<String>,
    pub opengradient_auth_present: bool,
    pub vault_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProviderHealthReport {
    pub ok: bool,
    pub summary: String,
    pub detail: Option<String>,
    pub stamp: CloudPostureStamp,
}

#[derive(Debug, Clone)]
pub struct VeniceLiveRateRow {
    pub model_id: String,
    pub tier: String,
    pub rpm: Option<u64>,
    pub tpm: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct VeniceLiveSnapshot {
    pub diem_balance: Option<String>,
    pub usd_balance: Option<String>,
    pub rates: Vec<VeniceLiveRateRow>,
    pub stamp: CloudPostureStamp,
}

#[derive(Debug, Clone)]
pub struct LiveBridgeQuoteView {
    pub quote: RelayBridgeQuote,
    pub circle_cctp_fee_bps: Option<u64>,
    pub policy_violation: Option<String>,
    pub wallet_ready: bool,
    pub via_tor: bool,
    pub stamp: CloudPostureStamp,
}

#[derive(Debug, Clone)]
pub struct VaultDiskReport {
    pub scanned_dir: String,
    pub valid_envelopes: usize,
    pub corrupt_envelopes: usize,
    pub symlink_refused: usize,
    pub keystore_status: String,
    pub keystore_corrupt: bool,
    pub local_wallet_count: usize,
    pub configured_key_count: usize,
    pub corrupt_details: Vec<String>,
}

pub(super) use cloak_desktop_service::discover_managed_tor_endpoint_in as discover_live_tor_proxy_in;

/// Masks a stored secret so raw API key characters never appear in UI, logs, or notices.
pub(super) fn mask_secret_hint(raw: &str) -> String {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count < 12 {
        return "•••••• (saved)".into();
    }
    let prefix: String = trimmed.chars().take(3).collect();
    let suffix: String = trimmed.chars().skip(count - 4).collect();
    format!("{prefix}••••{suffix}")
}

// As in Local, declare each field once with its nonstandard initial value.
macro_rules! cloud_ui_state {
    ($(pub $field:ident: $ty:ty $(= $initial:expr)?,)*) => {
        #[derive(Debug, Clone)]
        pub struct CloudUiState {
            $(pub $field: $ty,)*
        }

        impl Default for CloudUiState {
            fn default() -> Self {
                Self {
                    $($field: cloud_ui_state!(@init $($initial)?),)*
                }
            }
        }
    };
    (@init $initial:expr) => { $initial };
    (@init) => { Default::default() };
}

cloud_ui_state! {
    pub active_tab: CloudTab = CloudTab::Overview,
    pub providers_menu_open: bool,
    pub selected_tags: BTreeSet<CloudPrivacyTag>,
    pub analytics_range: ActivityRangeFilter = ActivityRangeFilter::ThirtyDays,
    pub refresh_generation: u64 = 1,
    pub last_observed_tor: Option<bool>,
    pub last_observed_posture: Option<(u64, u64, SecurityProfile, bool, bool)>,
    pub terms_accepted: bool,

    pub vault_panel_open: bool,
    pub vault_status_note: Option<String>,
    pub vault_snapshot: ProviderVaultSnapshot,
    pub vault_scan_gen: u64 = 1,
    pub vault_scan_busy: bool,
    pub vault_op_gen: u64 = 1,
    pub vault_busy: bool,
    pub session_observer_bound: bool,
    pub last_observed_locked: Option<bool>,
    pub vault_disk_report: Option<VaultDiskReport>,
    pub vault_passphrase_input: Option<Entity<InputState>>,
    pub vault_confirm_input: Option<Entity<InputState>>,
    pub pending_vault_passphrase: Option<Arc<Mutex<Option<SecretBuf>>>>,

    pub provider_key_inputs: BTreeMap<String, Entity<InputState>>,
    pub provider_key_busy: bool,
    pub provider_key_gen: u64 = 1,
    pub provider_health_gen: u64 = 1,
    pub provider_health_busy: Option<CloudProviderKey>,
    pub provider_health: HashMap<CloudProviderKey, ProviderHealthReport>,
    pub provider_health_abort: CloudAbortSlot,
    pub venice_live: Option<VeniceLiveSnapshot>,
    pub orbio_auth_url: Option<StampedNote>,
    pub openrouter_pending_pkce: Option<OpenRouterPendingPkce>,

    pub bridge_origin: BridgeAsset = BridgeAsset::BaseUsdc,
    pub bridge_dest: BridgeAsset = BridgeAsset::ArcUsdc,
    pub bridge_amount_preset: &'static str = BridgeAsset::BaseUsdc.presets()[2],
    pub bridge_status_note: Option<StampedNote>,
    pub bridge_quote_gen: u64 = 1,
    pub bridge_quote_busy: bool,
    pub bridge_live_quote: Option<LiveBridgeQuoteView>,
    pub bridge_quote_abort: CloudAbortSlot,
    pub bridge_journal_loaded: bool,
    pub bridge_journal_gen: u64 = 1,
    pub bridge_pending_burns_count: usize,
    pub bridge_journal_note: Option<String>,

    pub csv_export_preview_open: bool,
    pub hydrated_from_config: bool,
    pub token_tor: bool = true,
    pub orbio_tor: bool,
    pub prime_tor: bool,
    pub near_via_tor: bool,
    pub near_require_signature: bool = true,
    pub near_proof_inspector_open: bool,
    pub near_proof_verified_stamp: Option<CloudPostureStamp>,
    pub near_selected_trace_idx: usize,
    pub near_exports: Option<super::traces::TraceList>,
    pub near_traces_busy: bool,
    pub venice_pays_with_key: bool = true,
    pub venice_all_tiers: bool,
    pub venice_topup_open: bool,
    pub venice_rate_tier_filter: &'static str = "All",
    pub orbio_mode: OrbioModeTab = OrbioModeTab::Incognito,
    pub orbio_pkce_status: Option<StampedNote>,
    pub og_mode: OpenGradientTab = OpenGradientTab::PrivateOhttp,
    pub og_settlement_private: bool = true,
    pub surplus_require_zdr: bool = true,
    pub surplus_permit2_cap_micro_usd: u64 = 25_000_000,
    pub openrouter_require_zdr: bool = true,
    pub openrouter_pkce_status: Option<StampedNote>,
    pub engy_require_zdr: bool = true,
    pub engy_region: &'static str = "auto",
    pub prime_show_gateway: bool = true,
    pub chutes_e2ee_enabled: bool,
    pub malibu_selected_model: String = "glm-5.3-flash-uncensored".into(),
    pub malibu_attribution: bool,
    pub malibu_agent_route_note: Option<StampedNote>,

    pub pearl_residency: PearlResidency = PearlResidency::Global,
    pub pearl_saved_custom_url: Option<String>,
    pub pearl_custom_url_draft: String,
    pub pearl_url_input: Option<Entity<InputState>>,
    pub pearl_url_error: Option<String>,
    pub pearl_store_prompts: StorePromptsPosture = StorePromptsPosture::UnknownUserDeclared,
    pub pearl_via_tor: bool,
    pub pearl_daily_cap_micro_usd: u64 = 25_000_000,
    pub pearl_session_cap_micro_usd: u64 = 5_000_000,
    pub pearl_durable_utc_day: String = Utc::now().format("%Y-%m-%d").to_string(),
    pub pearl_durable_daily_spend_micro_usd: u64,
    pub pearl_session_spend_micro_usd: u64,
    pub pearl_receipts: Vec<PearlReceiptRow>,
    pub pearl_residency_verified_host: Option<String>,
    pub pearl_residency_verified_stamp: Option<CloudPostureStamp>,
    pub pearl_local_egress_preview: Option<String>,

    pub blackthorn_loopback_port: u16 = cloak_core::BLACKTHORN_DEFAULT_PORT,
    pub blackthorn_port_draft: String = cloak_core::BLACKTHORN_DEFAULT_PORT.to_string(),
    pub blackthorn_port_input: Option<Entity<InputState>>,
    pub blackthorn_port_error: Option<String>,
    pub blackthorn_via_tor: bool,
    pub blackthorn_attestation: Option<cloak_core::BlackthornAttestationBundle>,
    pub blackthorn_cli_report: Option<cloak_core::BlackthornCliVerifyReport>,
    pub blackthorn_cli_probe_started: bool,
    pub blackthorn_bridge_busy: bool,
    pub blackthorn_install_busy: bool,
    pub blackthorn_op_gen: u64 = 1,
    pub blackthorn_op_abort: CloudAbortSlot,
    pub blackthorn_policy_verified_stamp: Option<CloudPostureStamp>,
    pub blackthorn_verify_details_open: bool,
    pub blackthorn_rekor_index: i64 = -1,
    pub gray_routing_mode: GrayRoutingMode = GrayRoutingMode::Standard,
    pub gray_trusted_hosts: bool = true,
    pub gray_exclude_relay_changes: bool,
    pub gray_via_tor: bool,
    pub gray_pin_ref: Option<String>,

    pub selected_item_id: Option<String>,
    pub status_notice: Option<StampedNote>,
}

impl CloudUiState {
    /// Typed sub-route entry selecting the exact Cloud tab/provider & sub-mode while preserving
    /// case-sensitive `item_id`.
    pub fn apply_sub_route(&mut self, sub: Option<&str>, item_id: Option<&str>) {
        use CloudProviderKey as Key;
        use CloudTab::Provider;
        let route = sub.map(|slug| slug.trim().to_ascii_lowercase());
        match route.as_deref() {
            Some("orbio_incognito") => self.orbio_mode = OrbioModeTab::Incognito,
            Some("orbio_gateway") => self.orbio_mode = OrbioModeTab::Gateway,
            Some("opengradient_private") => self.og_mode = OpenGradientTab::PrivateOhttp,
            Some("opengradient_verified") => self.og_mode = OpenGradientTab::VerifiedX402,
            _ => {}
        }
        let target = match route.as_deref() {
            None => self.active_tab,
            Some("overview" | "wallets" | "") => CloudTab::Overview,
            Some("activity" | "usage" | "ledger") => CloudTab::Activity,
            Some("near-ai") => Provider(Key::Near),
            Some("og") => Provider(Key::OpenGradient),
            Some("pearl-enterprise") => Provider(Key::Pearl),
            Some("boundless") => Provider(Key::Boundless),
            Some("prime" | "prime-inference") => Provider(Key::PrimeInference),
            Some("sn53") => Provider(Key::Engy),
            Some("akash" | "akash_ml") => Provider(Key::AkashMl),
            Some("antseed_buyer") => Provider(Key::Antseed),
            Some("arcium") => Provider(Key::Blackthorn),
            Some(
                "gray.ai" | "grayai" | "gray_ai" | "gray-ai" | "megaeth_gray" | "megaeth-gray",
            ) => Provider(Key::Gray),
            Some(id) => Key::ALL
                .iter()
                .copied()
                .find(|key| key.id() == id || key.catalog_ids().contains(&id))
                .map_or(self.active_tab, Provider),
        };
        let tab_changed = self.active_tab != target;
        self.active_tab = target;
        self.providers_menu_open = false;
        if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
        } else if tab_changed {
            self.selected_item_id = None;
        }
    }

    pub fn privacy_context(&self, tor_running: bool) -> RuntimePrivacyContext {
        RuntimePrivacyContext {
            tor_running,
            token_tor: self.token_tor,
            near_tor: self.near_via_tor,
            orbio_tor: self.orbio_tor,
            prime_tor: self.prime_tor,
            surplus_require_zdr: self.surplus_require_zdr,
            venice_all_tiers: self.venice_all_tiers,
            openrouter_require_zdr: self.openrouter_require_zdr,
            engy_require_zdr: self.engy_require_zdr,
            prime_show_gateway: self.prime_show_gateway,
            chutes_e2ee_enabled: self.chutes_e2ee_enabled,
            gray_tor: self.gray_via_tor,
            gray_trusted_hosts: self.gray_trusted_hosts,
        }
    }

    pub fn live_stamp(
        &self,
        policy_epoch: u64,
        service_generation: u64,
        effective_profile: SecurityProfile,
        offline: bool,
        tor_available: bool,
    ) -> CloudPostureStamp {
        CloudPostureStamp {
            policy_epoch,
            service_generation,
            local_gen: self.refresh_generation,
            effective_profile,
            offline,
            tor_available,
        }
    }

    pub fn set_notice(&mut self, text: impl Into<String>, stamp: CloudPostureStamp) {
        self.status_notice = Some(StampedNote {
            text: text.into(),
            stamp,
        });
    }

    pub fn provider_uses_tor(&self, key: CloudProviderKey, profile: SecurityProfile) -> bool {
        if profile == SecurityProfile::AnonCloud || key == CloudProviderKey::Zkapi {
            return true;
        }
        match key {
            CloudProviderKey::Near => self.near_via_tor,
            CloudProviderKey::Orbio => self.orbio_tor,
            CloudProviderKey::PrimeInference => self.prime_tor,
            CloudProviderKey::Pearl => self.pearl_via_tor,
            CloudProviderKey::Blackthorn => self.blackthorn_via_tor,
            CloudProviderKey::Gray => self.gray_via_tor,
            CloudProviderKey::Antseed => false,
            _ => self.token_tor,
        }
    }

    pub(super) fn clear_blackthorn_checks(&mut self) {
        self.blackthorn_policy_verified_stamp = None;
        self.blackthorn_attestation = None;
        self.blackthorn_cli_report = None;
        self.blackthorn_rekor_index = -1;
        self.provider_health.remove(&CloudProviderKey::Blackthorn);
    }

    pub(super) fn blackthorn_busy(&self) -> bool {
        self.blackthorn_bridge_busy
            || self.blackthorn_install_busy
            || self.provider_health_busy.is_some()
    }

    pub(super) fn abort_blackthorn_op(&mut self) {
        self.blackthorn_op_abort.abort_now();
        self.blackthorn_op_gen = self.blackthorn_op_gen.saturating_add(1);
        self.blackthorn_bridge_busy = false;
        self.blackthorn_install_busy = false;
    }

    pub fn abort_in_flight_network_ops(&mut self) {
        self.abort_blackthorn_op();
        self.provider_health_abort.abort_now();
        self.bridge_quote_abort.abort_now();
        self.provider_health_gen = self.provider_health_gen.saturating_add(1);
        self.bridge_quote_gen = self.bridge_quote_gen.saturating_add(1);
        self.provider_health_busy = None;
        self.bridge_quote_busy = false;
    }

    pub fn hydrate_from_route_settings(&mut self, rs: &cloak_desktop_service::CloudRouteSettings) {
        self.token_tor = rs.token_tor;
        self.near_via_tor = rs.near_tor;
        self.orbio_tor = rs.orbio_tor;
        self.prime_tor = rs.prime_tor;
        self.near_require_signature = rs.near_require_signature;
        self.venice_all_tiers = rs.venice_all_tiers;
        self.surplus_require_zdr = rs.surplus_require_zdr;
        self.openrouter_require_zdr = rs.openrouter_require_zdr;
        self.engy_require_zdr = rs.engy_require_zdr;
        self.prime_show_gateway = rs.prime_show_gateway_models;
        self.chutes_e2ee_enabled = rs.chutes_e2ee_enabled;
        self.malibu_attribution = rs.malibu_attribution;
        self.pearl_residency = rs.pearl_residency;
        self.pearl_via_tor = rs.pearl_tor;
        self.pearl_saved_custom_url
            .clone_from(&rs.pearl_custom_base_url);
        self.pearl_custom_url_draft = rs.pearl_custom_base_url.clone().unwrap_or_default();
        self.pearl_url_error = None;
        self.pearl_residency_verified_host = None;
        self.pearl_residency_verified_stamp = None;
        self.blackthorn_loopback_port = rs.blackthorn_port;
        self.blackthorn_port_draft = rs.blackthorn_port.to_string();
        self.blackthorn_port_error = None;
        self.blackthorn_via_tor = rs.blackthorn_tor;
        self.gray_routing_mode = rs.gray_routing_mode;
        self.gray_trusted_hosts = rs.gray_trusted_hosts;
        self.gray_exclude_relay_changes = rs.gray_exclude_relay_changes;
        self.gray_via_tor = rs.gray_via_tor;
        self.gray_pin_ref.clone_from(&rs.gray_pin_ref);
        self.hydrated_from_config = true;
    }

    /// Immediately drops masked secret inputs, clears ephemeral PKCE material, aborts in-flight
    /// remote tasks, and fences pending vault/key operations whenever Cloak locks.
    pub fn on_session_locked(&mut self) {
        self.near_exports = None;
        self.near_proof_inspector_open = false;
        self.hydrated_from_config = false;
        self.last_observed_locked = Some(true);
        self.abort_in_flight_network_ops();
        self.provider_key_inputs.clear();
        self.vault_passphrase_input = None;
        self.vault_confirm_input = None;
        self.pearl_url_input = None;
        self.pearl_custom_url_draft.clear();
        self.blackthorn_port_input = None;
        self.blackthorn_port_draft.clear();
        self.blackthorn_port_error = None;
        self.blackthorn_cli_probe_started = false;
        self.blackthorn_verify_details_open = false;
        self.clear_blackthorn_checks();
        self.pearl_saved_custom_url = None;
        self.pearl_url_error = None;
        self.pearl_local_egress_preview = None;
        self.pearl_residency_verified_host = None;
        self.pearl_residency_verified_stamp = None;
        if let Some(slot) = self.pending_vault_passphrase.take()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
        if let Some(pkce) = self.openrouter_pending_pkce.take() {
            pkce.clear();
        }
        self.orbio_auth_url = None;
        self.provider_key_gen = self.provider_key_gen.saturating_add(1);
        self.provider_key_busy = false;
        self.vault_op_gen = self.vault_op_gen.saturating_add(1);
        self.vault_busy = false;
        self.vault_scan_gen = self.vault_scan_gen.saturating_add(1);
        self.vault_scan_busy = false;
        self.vault_snapshot = ProviderVaultSnapshot::default();
        self.venice_live = None;
        self.provider_health.clear();
        self.vault_status_note = None;
        self.vault_disk_report = None;
        self.bridge_live_quote = None;
        self.bridge_status_note = None;
        self.bridge_journal_gen = self.bridge_journal_gen.saturating_add(1);
        self.bridge_journal_loaded = false;
        self.bridge_pending_burns_count = 0;
        self.bridge_journal_note = None;
    }

    pub fn needs_reconcile(
        &self,
        epoch: u64,
        gen_id: u64,
        profile: SecurityProfile,
        offline: bool,
        tor: bool,
    ) -> bool {
        if self.last_observed_tor != Some(tor)
            || self.last_observed_posture != Some((epoch, gen_id, profile, offline, tor))
        {
            return true;
        }
        let stamp = self.live_stamp(epoch, gen_id, profile, offline, tor);
        if stamp.cloud_blocked() {
            if self.active_tab != CloudTab::Overview
                || self.provider_health_busy.is_some()
                || self.bridge_quote_busy
                || self.blackthorn_bridge_busy
                || self.blackthorn_install_busy
                || self.openrouter_pending_pkce.is_some()
            {
                return true;
            }
        } else if !is_cloud_tab_allowed(self.active_tab, profile, offline) {
            return true;
        }
        let notes = [
            &self.orbio_pkce_status,
            &self.orbio_auth_url,
            &self.openrouter_pkce_status,
            &self.bridge_status_note,
            &self.malibu_agent_route_note,
            &self.status_notice,
        ];
        self.provider_health
            .values()
            .any(|report| stamp.invalidates(report.stamp))
            || self
                .bridge_live_quote
                .as_ref()
                .is_some_and(|quote| stamp.invalidates(quote.stamp))
            || self
                .venice_live
                .as_ref()
                .is_some_and(|live| stamp.invalidates(live.stamp))
            || stamp.stale_proof(self.near_proof_verified_stamp, self.near_via_tor)
            || stamp.stale_proof(self.pearl_residency_verified_stamp, self.pearl_via_tor)
            || (self.pearl_residency_verified_host.is_some()
                && self.pearl_residency_verified_stamp.is_none())
            || stamp.stale_proof(
                self.blackthorn_policy_verified_stamp,
                self.blackthorn_via_tor,
            )
            || notes
                .into_iter()
                .flatten()
                .any(|note| stamp.invalidates(note.stamp))
    }

    pub fn reconcile_posture_persistent(
        &mut self,
        epoch: u64,
        gen_id: u64,
        profile: SecurityProfile,
        offline: bool,
        tor: bool,
    ) -> CloudPostureStamp {
        let posture_tuple = (epoch, gen_id, profile, offline, tor);
        let posture_changed = self
            .last_observed_posture
            .is_some_and(|prev| prev != posture_tuple);
        if self.last_observed_tor.is_some_and(|prev| prev != tor) {
            self.refresh_generation = self.refresh_generation.saturating_add(1);
        }
        self.last_observed_tor = Some(tor);
        self.last_observed_posture = Some(posture_tuple);
        let stamp = self.live_stamp(epoch, gen_id, profile, offline, tor);
        let clear = stamp.cloud_blocked();
        if clear || posture_changed {
            self.abort_in_flight_network_ops();
            self.clear_blackthorn_checks();
            self.near_exports = None;
        }
        if clear || !is_cloud_tab_allowed(self.active_tab, profile, offline) {
            self.active_tab = CloudTab::Overview;
            self.providers_menu_open = false;
            self.selected_item_id = None;
        }
        self.provider_health
            .retain(|_, report| !stamp.invalidates(report.stamp));
        self.venice_live
            .take_if(|live| stamp.invalidates(live.stamp));
        self.bridge_live_quote
            .take_if(|quote| stamp.invalidates(quote.stamp));
        if clear && let Some(pkce) = self.openrouter_pending_pkce.take() {
            pkce.clear();
        }
        for (proof, via_tor) in [
            (&mut self.near_proof_verified_stamp, self.near_via_tor),
            (&mut self.pearl_residency_verified_stamp, self.pearl_via_tor),
        ] {
            if stamp.stale_proof(*proof, via_tor) {
                *proof = None;
            }
        }
        if stamp.stale_proof(
            self.blackthorn_policy_verified_stamp,
            self.blackthorn_via_tor,
        ) {
            self.clear_blackthorn_checks();
        }
        if self.pearl_residency_verified_stamp.is_none() {
            self.pearl_residency_verified_host = None;
        }
        for slot in [
            &mut self.orbio_pkce_status,
            &mut self.orbio_auth_url,
            &mut self.openrouter_pkce_status,
            &mut self.bridge_status_note,
            &mut self.malibu_agent_route_note,
            &mut self.status_notice,
        ] {
            slot.take_if(|note| stamp.invalidates(note.stamp));
        }
        stamp
    }

    pub fn save_pearl_custom_url(
        &mut self,
        raw_draft: &str,
        live_stamp: CloudPostureStamp,
    ) -> Option<String> {
        self.pearl_custom_url_draft = raw_draft.to_owned();
        match validate_custom_base_url(raw_draft) {
            Ok(norm) => {
                self.pearl_saved_custom_url = Some(norm.clone());
                self.pearl_custom_url_draft = norm.clone();
                self.pearl_residency = PearlResidency::EnterpriseCustom;
                self.pearl_url_error = None;
                self.pearl_residency_verified_host = None;
                self.pearl_residency_verified_stamp = None;
                self.refresh_generation = self.refresh_generation.saturating_add(1);
                let next = CloudPostureStamp {
                    local_gen: self.refresh_generation,
                    ..live_stamp
                };
                self.set_notice(
                    format!("Saved validated Enterprise Custom HTTPS endpoint: {norm}"),
                    next,
                );
                Some(norm)
            }
            Err(err) => {
                self.pearl_url_error = Some(err.to_string());
                None
            }
        }
    }

    pub fn discard_pearl_custom_url(&mut self) -> String {
        let saved = self.pearl_saved_custom_url.clone().unwrap_or_default();
        self.pearl_custom_url_draft = saved.clone();
        self.pearl_url_error = None;
        saved
    }

    pub fn pearl_active_endpoint(&self) -> Result<String, String> {
        match self.pearl_residency {
            PearlResidency::Global => Ok(PEARL_GLOBAL_BASE_URL.into()),
            PearlResidency::EnterpriseEu => Ok(PEARL_EU_BASE_URL.into()),
            PearlResidency::EnterpriseCustom => self
                .pearl_saved_custom_url
                .clone()
                .ok_or_else(|| "Save a validated Enterprise Custom HTTPS URL first.".into()),
        }
    }

    pub fn run_pearl_local_egress_preview(&mut self) {
        let state = PearlPersistedState {
            profile: PearlConnectionProfile {
                residency: self.pearl_residency,
                custom_base_url: self.pearl_saved_custom_url.clone(),
                store_prompts: self.pearl_store_prompts,
                via_tor: self.pearl_via_tor,
                ..PearlConnectionProfile::default()
            },
            ..PearlPersistedState::default()
        };
        let sample = concat!(
            "Send Q4 invoice to alex.mercer@northstar.example ",
            "from /Users/alex/Finance/q4.csv for Northstar Holdings."
        );
        let policy = PrivacyShieldPolicy {
            block_secrets: true,
            mask_entities: true,
            private_terms: vec!["Northstar Holdings".into()],
            ..PrivacyShieldPolicy::default()
        };
        let prev = preview_pearl_egress(&state, Some("pearl-llama-70b"), "", sample, &policy);
        self.pearl_local_egress_preview = Some(if prev.allowed {
            format!(
                "$0 Local Preview (0 bytes sent · {} · {} · ~{} prompt tok · Local AI $0.00) · \
                 {} item(s) masked before leaving device: {}",
                prev.residency_host,
                prev.transport_label,
                prev.estimated_prompt_tokens,
                prev.masked_pii_count,
                prev.preview_prompt
            )
        } else {
            format!(
                "$0 Local Preview blocked payload before send ({}).",
                prev.blocked_secrets.join(", ")
            )
        });
    }

    pub fn clear_pearl_receipts_preserving_durable_spend(&mut self, live: CloudPostureStamp) {
        self.pearl_receipts.clear();
        self.set_notice(
            "Cleared presentation receipt history. Durable UTC daily spend and session caps remain enforced.",
            live,
        );
    }

    pub fn record_pearl_test_turn(
        &mut self,
        cost_micro_usd: u64,
        model_id: &str,
        live: CloudPostureStamp,
    ) {
        if !is_cloud_tab_allowed(
            CloudTab::Provider(CloudProviderKey::Pearl),
            live.effective_profile,
            live.offline,
        ) {
            return;
        }
        if self.pearl_via_tor && !live.tor_available {
            return self.set_notice(
                "Blocked: Pearl Tor routing is enabled while Tor is stopped.",
                live,
            );
        }
        if let Err(msg) = self.pearl_active_endpoint() {
            self.pearl_url_error = Some(msg);
            return;
        }
        let today = Utc::now().format("%Y-%m-%d").to_string();
        if self.pearl_durable_utc_day != today {
            self.pearl_durable_utc_day = today;
            self.pearl_durable_daily_spend_micro_usd = 0;
        }
        let next_daily = self
            .pearl_durable_daily_spend_micro_usd
            .saturating_add(cost_micro_usd);
        if next_daily > self.pearl_daily_cap_micro_usd {
            return self.set_notice(
                "Blocked by Pearl Durable Daily Spend Cap (UTC). Clearing receipts never resets this cap.",
                live,
            );
        }
        let next_sess = self
            .pearl_session_spend_micro_usd
            .saturating_add(cost_micro_usd);
        if next_sess > self.pearl_session_cap_micro_usd {
            return self.set_notice(
                "Blocked by Pearl Session Spend Cap. Increase cap or start a new session to continue.",
                live,
            );
        }
        self.pearl_durable_daily_spend_micro_usd = next_daily;
        self.pearl_session_spend_micro_usd = next_sess;
        self.pearl_receipts.insert(
            0,
            PearlReceiptRow {
                id: format!("prl-{}", self.pearl_receipts.len() + 1),
                timestamp_label: Utc::now().format("%H:%M UTC").to_string(),
                residency: self.pearl_residency,
                model_id: model_id.to_owned(),
                cost_micro_usd,
                status: "Settled (test)".into(),
            },
        );
    }
}

// GPUI global map holding per-window `CloudUiState` + eviction subscriptions.
cloak_ui_kit::impl_window_store_global!(tuple pub CloudSphereGlobal, CloudUiState);

impl CloudSphereGlobal {
    pub fn read_for(&self, window_id: &str) -> CloudUiState {
        self.0.read_for(window_id)
    }
    pub fn entry_mut(&mut self, window_id: &str) -> &mut CloudUiState {
        self.0.entry_mut(window_id)
    }
    pub fn add_subscription(&mut self, window_id: &str, sub: Subscription) {
        self.0.add_subscription(window_id, sub);
    }
    pub fn ensure_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
        ensure_global_window_eviction::<CloudUiState, Self>(window_id, window, cx);
    }
}
