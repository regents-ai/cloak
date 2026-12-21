//! Per-window Private Funds UI state backed by shared `WindowStateStore` (`cx.on_window_closed`
//! eviction from first mount), monotonic generation tokens, edge-triggered unconditional teardown,
//! and durable accounting.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering, compiler_fence};
use std::time::Duration;

use cloak_core::bridge::BridgeAsset;
use cloak_core::seal_exec::{verify_backup_file, verify_pinned_binary};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::{
    locate_bundled_manifest, locate_installed_sidecar, verify_sidecar_against_manifest,
    verify_sidecar_before_spawn,
};
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    AllRailsRuntimeStatus, EnsResolutionResult, EphemeralVaultStatus, LiveClearSignDispatchOutcome,
    LiveDefiState, LiveHardwareDevice, LiveSafeState, OWNED_CLIPBOARD_MARKER, PoolStatsSnapshot,
    PrivacyPoolsReadiness, PrivateQuotePreview, RailRuntimeStatus, SweepSimulation,
    VaultBackupResult, random_clipboard_salt, salted_clipboard_digest,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, MONERIUM_DEFAULT_DAILY_CAP_CENTS, MoneriumDailyCapLedger,
    PrivateClearSignPlan, PrivateFundsRailId, PrivateTransportPolicy, SealBackupGate,
    contains_banking_pii_or_secret,
};
use cloak_platform::chrome::PrivateFundsSubRoute;
use cloak_ui_kit::BreakUiMode;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use wallet_clear_sign_core::{
    U256, eip55_checksum, parse_checked_decimal, parse_eip55_or_hex_address,
};

use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum OverviewTab {
    #[default]
    Balances,
    Activity,
    FundAi,
    Swaps,
}

#[derive(Clone, Copy, PartialEq)]
pub enum WalletRead {
    Pool,
    PoolState,
    Prepare,
    Reconcile,
    Quote,
    Vaults,
    Sweep(u32),
}

impl WalletRead {
    pub(super) fn shows_balances(self) -> bool {
        matches!(
            self,
            Self::Pool | Self::Quote | Self::Vaults | Self::Sweep(_)
        )
    }
}

#[derive(Clone, Default)]
pub struct WalletViews {
    pub pending: Option<(WalletRead, u64)>,
    pub pool: Option<PoolStatsSnapshot>,
    pub quote: Option<PrivateQuotePreview>,
    pub vaults: Option<std::sync::Arc<[EphemeralVaultStatus]>>,
    pub sweep: Option<SweepSimulation>,
}

#[derive(Clone, Default)]
pub enum ActivityLoad {
    #[default]
    Idle,
    Reading(u64),
    Ready(std::sync::Arc<[super::models::ActivityEntry]>),
    Failed,
}

#[derive(Clone, Default)]
pub struct ActivityView {
    pub load: ActivityLoad,
    pub filter: &'static str,
    pub page: usize,
}

#[cfg(any(test, feature = "fixture-pilot"))]
#[derive(Clone, Copy, PartialEq)]
pub enum FixtureSweep {
    Ready,
    Pending,
    ReadFailed,
    Reverted,
    Confirmed,
}

pub fn quote_expiry(
    plan: &PrivateClearSignPlan,
    quote: Option<&PrivateQuotePreview>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let local = chrono::DateTime::parse_from_rfc3339(&plan.approval_binding.expires_at_rfc3339)
        .ok()?
        .to_utc();
    let expiry = match quote {
        Some(q) => local.min(chrono::DateTime::from_timestamp(q.expires_at_unix, 0)?),
        None => local,
    };
    (expiry > chrono::Utc::now()).then_some(expiry)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePrivateModal {
    #[default]
    None,
    ClearSign,
    HardwareSigner,
    AllowanceManager,
    PrivacyAudit,
    SeedRecovery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSignerSubTab {
    #[default]
    Allowances,
    SafeZodiac,
    LocalDeFi,
    HardwareClearSign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalDefiModule {
    #[default]
    Morpho,
    StakeEth,
    LadderCowTwap,
    Ens,
}

impl LocalDefiModule {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Morpho => "morpho",
            Self::StakeEth => "stake_eth",
            Self::LadderCowTwap => "cow_orders",
            Self::Ens => "ens",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Morpho => "Morpho",
            Self::StakeEth => "Stake ETH",
            Self::LadderCowTwap => "CoW TWAP",
            Self::Ens => "ENS",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Morpho => "MetaMorpho Vault Earn deposit/withdraw with exact atomic units.",
            Self::StakeEth => "Lido stETH / wstETH and Rocket Pool rETH staking over Tor.",
            Self::LadderCowTwap => "CoW TWAP / Ladder standing orders (requires Safe ERC-1271).",
            Self::Ens => "ENS primary reverse name, forward address, and text records over Tor.",
        }
    }

    pub const fn actions(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Morpho => &[
                ("earn_deposit", "Earn Deposit"),
                ("earn_withdraw", "Earn Withdraw"),
            ],
            Self::StakeEth => &[
                ("lido_stake", "Lido Stake ETH"),
                ("lido_wrap", "Wrap stETH"),
                ("lido_unwrap", "Unwrap wstETH"),
                ("rocketpool_stake", "Rocket Pool"),
            ],
            Self::LadderCowTwap => &[
                ("create_twap", "Create TWAP (Safe)"),
                ("cancel_order", "Cancel Order (Safe)"),
            ],
            Self::Ens => &[
                ("resolve", "Resolve (Tor)"),
                ("set_primary_name", "Set Primary Name"),
                ("set_addr", "Set Address"),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PqaiDevnetChoice {
    #[default]
    HegotaDevnet0,
    DaisugiArchived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AztecNetworkChoice {
    #[default]
    TestnetAlpha,
    LocalSandbox,
}

impl AztecNetworkChoice {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::TestnetAlpha => "aztec-testnet",
            Self::LocalSandbox => "aztec-sandbox",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TestnetAlpha => "Testnet Alpha",
            Self::LocalSandbox => "Local Sandbox",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoneriumEnvChoice {
    #[default]
    Sandbox,
    Production,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowanceItem {
    pub id: String,
    pub token_symbol: String,
    pub token_decimals: u8,
    pub token_address: String,
    pub spender_label: String,
    pub spender_address: String,
    pub amount_display: String,
    pub state: AllowanceBadgeState,
}

/// Validation hook strictly bound to one Clear-Sign `revision` — never mutates live state on dry-run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedConfirmEffect {
    MoneriumOrder {
        idem: String,
        cents: u64,
        is_prod: bool,
    },
    AllowanceRevoke {
        allowance_id: String,
    },
}

fn wipe_bytes<'a>(bytes: impl IntoIterator<Item = &'a mut u8>) {
    for byte in bytes {
        // SAFETY: each byte belongs to an exclusively borrowed buffer.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub fn wipe_secret_string(secret: &mut String) {
    // SAFETY: writing zero bytes produces valid UTF-8 before clearing the length to zero.
    wipe_bytes(unsafe { secret.as_bytes_mut() });
    secret.clear();
}

pub fn wipe_opt_secret(opt: &mut Option<String>) {
    if let Some(mut s) = opt.take() {
        wipe_secret_string(&mut s);
    }
}

/// Copies a sensitive secret to the OS clipboard and stores ONLY an opaque non-secret marker in
/// `DesktopService` (never persisting plaintext to SQLite). Scrubs the OS clipboard after 30s
/// (or on explicit teardown/lock/close) only if the clipboard still matches the salted digest.
pub fn copy_owned_secret_to_clipboard(
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
    service: &cloak_desktop_service::DesktopService,
    secret: &str,
) {
    let salt = random_clipboard_salt();
    let digest = salted_clipboard_digest(&salt, secret);
    let clip_seq = with_window_state(cx, window_id, |s| {
        s.owned_clipboard_seq = s.owned_clipboard_seq.saturating_add(1);
        s.owned_clipboard_digest = Some((salt, digest));
        s.pending_clipboard_scrub = false;
        s.owned_clipboard_seq
    });
    cx.write_to_clipboard(ClipboardItem::new_string(secret.to_owned()));
    let _ = service.set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
    let wid = window_id.to_owned();
    let svc = service.clone();
    cx.spawn(async move |_, cx| {
        cx.background_executor()
            .timer(Duration::from_secs(30))
            .await;
        cx.update(|cx| {
            let live_exists = cx
                .try_global::<PrivateFundsUiRegistry>()
                .is_some_and(|r| r.0.windows.contains_key(&wid));
            if live_exists {
                scrub_owned_clipboard_if_matching(cx, &wid, Some(clip_seq), &svc);
            } else {
                scrub_clipboard_digest(cx, (salt, digest));
                let _ = svc.set_owned_clipboard_secret(None);
            }
        });
    })
    .detach();
}

fn wipe_clipboard_digest((salt, digest): &mut ([u8; 16], [u8; 32])) {
    wipe_bytes(salt.iter_mut().chain(digest));
}

fn scrub_clipboard_digest(cx: &mut App, mut target: ([u8; 16], [u8; 32])) {
    if let Some(mut cur) = cx.read_from_clipboard().and_then(|item| item.text()) {
        let matches = salted_clipboard_digest(&target.0, &cur) == target.1;
        wipe_secret_string(&mut cur);
        if matches {
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        }
    }
    wipe_clipboard_digest(&mut target);
}

/// Clears the OS clipboard iff its current text matches the stored salted digest for this window,
/// then zeros the digest and clears the opaque marker on `DesktopService`.
pub fn scrub_owned_clipboard_if_matching(
    cx: &mut App,
    window_id: &str,
    expected_seq: Option<u64>,
    service: &cloak_desktop_service::DesktopService,
) {
    let target = with_window_state(cx, window_id, |s| {
        if let Some(exp) = expected_seq
            && s.owned_clipboard_seq != exp
        {
            return None;
        }
        s.pending_clipboard_scrub = false;
        s.owned_clipboard_digest.take()
    });
    let Some(target) = target else {
        return;
    };
    scrub_clipboard_digest(cx, target);
    let _ = service.set_owned_clipboard_secret(None);
}

pub fn parse_positive_decimal_units(raw: &str, decimals: u8) -> Result<U256, String> {
    let units = parse_checked_decimal(raw, decimals).map_err(|e| e.to_string())?;
    if units == U256::ZERO {
        return Err("Amount must be greater than zero.".into());
    }
    Ok(units)
}

pub fn parse_positive_micro_usd(raw: &str) -> Result<u64, String> {
    let units = parse_positive_decimal_units(raw, 6)?;
    units
        .to_dec_string()
        .parse::<u64>()
        .map_err(|_| "Amount exceeds u64 micro-USD limit.".into())
}

pub fn parse_nonzero_evm_addr(raw: &str) -> Result<String, String> {
    let bytes = parse_eip55_or_hex_address(raw).map_err(|e| e.to_string())?;
    if bytes == [0u8; 20] {
        return Err("Zero EVM address is blocked.".into());
    }
    Ok(eip55_checksum(&bytes))
}

fn regular_file(path: &Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| !m.file_type().is_symlink() && m.is_file() && m.len() > 0)
}

fn is_valid_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        regular_file(path).is_some_and(|meta| {
            let mode = meta.permissions().mode();
            (mode & 0o002) == 0 && (mode & 0o111) != 0
        })
    }
    #[cfg(not(unix))]
    regular_file(path).is_some()
}

fn find_regular_in_dirs(data_dir: &Path, subdirs: &[&str], names: &[&str]) -> Option<PathBuf> {
    subdirs.iter().find_map(|sub| {
        let dir = data_dir.join(sub);
        names
            .iter()
            .map(|n| dir.join(n))
            .find(|p| regular_file(p).is_some())
    })
}

fn find_sidecar(
    env: &str,
    names: &[&str],
    dirs: &[&str],
    data_dir: Option<&Path>,
) -> Option<PathBuf> {
    locate_installed_sidecar(env, names, dirs, dirs, &[], false)
        .filter(|p| regular_file(p).is_some())
        .or_else(|| find_regular_in_dirs(data_dir?, dirs, names))
}

pub fn locate_and_verify_sidecar_binary(
    env_var: &str,
    names: &[&str],
    data_dir: &Path,
    subdirs: &[&str],
) -> Result<PathBuf, String> {
    let label = names.first().copied().unwrap_or("sidecar");
    let manifest = std::env::current_exe()
        .ok()
        .and_then(|exe| locate_bundled_manifest(Some(&exe)));
    let installed_dir = manifest.as_ref().map(|_| data_dir);
    let Some(path) = find_sidecar(env_var, names, subdirs, installed_dir) else {
        return Err(format!(
            "{label} not installed (checked signed install dirs and {env_var})."
        ));
    };
    let display = path.display();
    if !is_valid_executable_file(&path) {
        return Err(format!(
            "{label} at {display} is not a non-empty, owner-safe executable file."
        ));
    }
    let Some(manifest_path) = manifest else {
        return Err(format!(
            "{label} found at {display}, but no bundled manifest.json SHA-256 pin is available to verify it."
        ));
    };
    verify_sidecar_against_manifest(&path, &manifest_path)
        .and_then(|()| verify_sidecar_before_spawn(&path))
        .map_err(|e| format!("Sidecar SHA-256 verification failed for {display}: {e}"))?;
    Ok(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDryRunRecord {
    pub id: String,
    pub rail: PrivateFundsRailId,
    pub headline: String,
    pub detail: String,
    pub amount_display: String,
}

#[derive(Debug, Clone)]
pub struct SharedInputs {
    pub filter: Entity<InputState>,
    pub amount: Entity<InputState>,
    pub recipient: Entity<InputState>,
    pub memo: Entity<InputState>,
    pub safe_addr: Entity<InputState>,
    pub safe_passkey_signer: Entity<InputState>,
    pub custom_token: Entity<InputState>,
    pub custom_spender: Entity<InputState>,
    pub seed_import: Entity<InputState>,
    pub vault_passphrase: Entity<InputState>,
    pub vault_path: Entity<InputState>,
    pub surface_focus: FocusHandle,
}

#[derive(Clone)]
pub struct PrivateFundsUiState {
    pub terms_accepted: bool,
    pub overview_tab: OverviewTab,
    pub activity: ActivityView,
    pub quote_source: BridgeAsset,
    pub quote_target: BridgeAsset,
    pub swap_to_base: bool,
    pub wallet_views: WalletViews,
    pub slippage_bps: u64,
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fixture_vaults: BTreeMap<uuid::Uuid, FixtureSweep>,
    pub active_rail: PrivateFundsRailId,
    pub rail_sidebar_open: bool,
    pub privacy_shield_hidden: bool,
    pub active_modal: ActivePrivateModal,
    pub ui_generation: u64,
    pub async_op_seq: u64,
    pub last_service_generation: u64,
    pub last_policy_epoch: u64,
    pub last_profile: Option<SecurityProfile>,
    pub last_offline: bool,
    pub last_locked: bool,
    pub last_tor_available: bool,
    pub tor_probe_gen: Option<u64>,
    pub status_banner: Option<String>,
    pub error_banner: Option<String>,
    pub clear_sign_plan: Option<PrivateClearSignPlan>,
    pub clear_sign_acks: BTreeSet<String>,
    pub clear_sign_mutated_banner: Option<String>,
    pub clear_sign_dry_run_confirmed: bool,
    pub clear_sign_revision: u64,
    pub clear_sign_dispatch_gen: Option<u64>,
    pub clear_sign_live_receipt: Option<LiveClearSignDispatchOutcome>,
    pub staged_effect: Option<(u64, StagedConfirmEffect)>,
    pub dry_run_records: Vec<LocalDryRunRecord>,
    pub filter_query: String,
    pub amount_draft: String,
    pub recipient_draft: String,
    pub memo_draft: String,
    pub safe_address_draft: String,
    pub inputs: Option<SharedInputs>,
    pub rail_list_scroll: UniformListScrollHandle,
    pub modal_allowance_scroll: UniformListScrollHandle,
    pub hw_scan_gen: Option<u64>,
    pub hw_scanned_once: bool,
    pub hw_sidecar_staged: Option<bool>,
    pub hw_live_devices: Vec<LiveHardwareDevice>,
    pub hw_selected_device_id: Option<String>,
    pub hw_scan_status: Option<String>,
    pub hw_challenge_message: Option<String>,
    pub hw_derivation_path: Option<String>,
    pub allowance_scan_gen: Option<u64>,
    pub allowance_scan_status: Option<String>,
    pub pending_revokes: BTreeMap<String, (u64, AllowanceBadgeState)>,
    pub ens_resolve_gen: Option<u64>,
    pub ens_last_result: Option<EnsResolutionResult>,
    pub seed_busy_gen: Option<u64>,
    pub seed_phrase_revealed: Option<String>,
    pub zcash_seed_revealed: Option<String>,
    pub seed_import_draft: String,
    pub vault_passphrase_draft: String,
    pub vault_restore_path_draft: String,
    pub vault_last_backup: Option<VaultBackupResult>,
    pub seed_status_note: Option<String>,
    pub railgun_vk_busy_gen: Option<u64>,
    pub rails_status_gen: Option<u64>,
    pub rails_status_loaded: bool,
    pub rails_runtime: AllRailsRuntimeStatus,
    pub zcash_spendable_zatoshis: u64,
    pub zcash_unified_address: Option<String>,
    pub wallet_public_address: Option<String>,
    pub wallet_private_address: Option<String>,
    pub wallet_chain_id: Option<u64>,
    pub seed_evm_chain_id: u64,
    pub(super) import_generation: u64,
    pub allowance_chain_ids: BTreeMap<String, u64>,
    pub owned_clipboard_digest: Option<([u8; 16], [u8; 32])>,
    pub owned_clipboard_seq: u64,
    pub pending_clipboard_scrub: bool,
    pub ppv2_chain: &'static str,
    pub(super) ppv2_pack_verified: bool,
    pub ppv2_ens_resolved: Option<(String, String)>,
    pub ppv2_unknown_outcome_pending: bool,
    pub(super) ppv2_readiness: Option<PrivacyPoolsReadiness>,
    pub railgun_viewing_key_revealed: Option<String>,
    pub railgun_self_link_warning: Option<String>,
    pub zcash_pack_installed: bool,
    pub zcash_synced_height: u64,
    pub zcash_tip_height: u64,
    pub zcash_unknown_outcome_txs: Vec<String>,
    pub pqai_devnet: PqaiDevnetChoice,
    pub pqai_dry_run_note: Option<String>,
    pub(super) tacit: super::tacit::TacitUiState,
    pub seal_backup_gate: SealBackupGate,
    pub seal_quote_ready: Option<String>,
    pub seal_quote_amount_snapshot: String,
    pub seal_quote_amount_exact: String,
    pub aztec_network: AztecNetworkChoice,
    pub aztec_pack_installed: bool,
    pub aztec_backup_exported: bool,
    pub aztec_revolut_step: u8,
    pub aztec_fiat_currency: &'static str,
    pub aztec_target_asset: &'static str,
    pub aztec_zktls_scheme: &'static str,
    pub aztec_revtag: String,
    pub aztec_handoff_qr: Option<String>,
    pub aztec_needs_reconcile: bool,
    pub zama_wrapper_valid: bool,
    pub zama_wrapper_revoked: bool,
    pub zama_unwrap_ready_to_finish: bool,
    pub zama_interrupted_reconcile_count: usize,
    pub zama_auditor_grant_active: bool,
    pub monerium_env: MoneriumEnvChoice,
    pub monerium_prod_opted_in: bool,
    pub monerium_oauth_connected: bool,
    pub monerium_iban_draft: String,
    pub monerium_eur_draft: String,
    pub monerium_sandbox_ledger: MoneriumDailyCapLedger,
    pub monerium_prod_ledger: MoneriumDailyCapLedger,
    pub gnosis_selected_dest: String,
    pub gnosis_connected: bool,
    pub gnosis_binaries_verified: bool,
    pub signer_sub_tab: NativeSignerSubTab,
    pub defi_module: LocalDefiModule,
    pub defi_action_index: usize,
    pub defi_read_gen: Option<u64>,
    pub defi_plan_gen: Option<u64>,
    pub defi_live_state: Option<LiveDefiState>,
    pub defi_status: Option<String>,
    pub safe_use_mode: bool,
    pub safe_state_gen: Option<u64>,
    pub safe_live_state: Option<LiveSafeState>,
    pub safe_state_status: Option<String>,
    pub safe_use_passkey: bool,
    pub safe_passkey_signer_draft: String,
    pub safe_passkey_status: Option<cloak_platform::passkey::SafePasskeyStatus>,
    pub safe_zodiac_cap_micro_usd: u64,
    pub custom_allowance_token_draft: String,
    pub custom_allowance_spender_draft: String,
    pub allowances: Vec<AllowanceItem>,
    pub selected_item_id: Option<String>,
    pub pending_input_sync: Option<PrivateFundsRailId>,
    pub pending_modal_focus: bool,
}

impl Default for PrivateFundsUiState {
    fn default() -> Self {
        let mk_ledger = || MoneriumDailyCapLedger {
            daily_cap_cents: MONERIUM_DEFAULT_DAILY_CAP_CENTS,
            ..MoneriumDailyCapLedger::default()
        };
        Self {
            terms_accepted: false,
            overview_tab: OverviewTab::Balances,
            activity: ActivityView::default(),
            quote_source: BridgeAsset::BaseUsdc,
            quote_target: BridgeAsset::EthereumEth,
            swap_to_base: true,
            wallet_views: WalletViews::default(),
            slippage_bps: 50,
            #[cfg(any(test, feature = "fixture-pilot"))]
            fixture_vaults: BTreeMap::new(),
            active_rail: PrivateFundsRailId::Overview,
            rail_sidebar_open: true,
            privacy_shield_hidden: false,
            active_modal: ActivePrivateModal::None,
            ui_generation: 1,
            async_op_seq: 1,
            last_service_generation: 0,
            last_policy_epoch: 0,
            last_profile: None,
            last_offline: false,
            last_locked: false,
            last_tor_available: false,
            tor_probe_gen: None,
            status_banner: None,
            error_banner: None,
            clear_sign_plan: None,
            clear_sign_acks: BTreeSet::new(),
            clear_sign_mutated_banner: None,
            clear_sign_dry_run_confirmed: false,
            clear_sign_revision: 1,
            clear_sign_dispatch_gen: None,
            clear_sign_live_receipt: None,
            staged_effect: None,
            dry_run_records: Vec::new(),
            filter_query: String::new(),
            amount_draft: String::new(),
            recipient_draft: String::new(),
            memo_draft: String::new(),
            safe_address_draft: String::new(),
            inputs: None,
            rail_list_scroll: UniformListScrollHandle::new(),
            modal_allowance_scroll: UniformListScrollHandle::new(),
            hw_scan_gen: None,
            hw_scanned_once: false,
            hw_sidecar_staged: None,
            hw_live_devices: Vec::new(),
            hw_selected_device_id: None,
            hw_scan_status: None,
            hw_challenge_message: None,
            hw_derivation_path: None,
            allowance_scan_gen: None,
            allowance_scan_status: None,
            pending_revokes: BTreeMap::new(),
            ens_resolve_gen: None,
            ens_last_result: None,
            seed_busy_gen: None,
            seed_phrase_revealed: None,
            zcash_seed_revealed: None,
            seed_import_draft: String::new(),
            vault_passphrase_draft: String::new(),
            vault_restore_path_draft: String::new(),
            vault_last_backup: None,
            seed_status_note: None,
            railgun_vk_busy_gen: None,
            rails_status_gen: None,
            rails_status_loaded: false,
            rails_runtime: AllRailsRuntimeStatus::default(),
            zcash_spendable_zatoshis: 0,
            zcash_unified_address: None,
            wallet_public_address: None,
            wallet_private_address: None,
            wallet_chain_id: None,
            seed_evm_chain_id: 8_453,
            import_generation: 0,
            allowance_chain_ids: BTreeMap::new(),
            owned_clipboard_digest: None,
            owned_clipboard_seq: 0,
            pending_clipboard_scrub: false,
            ppv2_chain: "Base",
            ppv2_pack_verified: false,
            ppv2_ens_resolved: None,
            ppv2_unknown_outcome_pending: false,
            ppv2_readiness: None,
            railgun_viewing_key_revealed: None,
            railgun_self_link_warning: None,
            zcash_pack_installed: false,
            zcash_synced_height: 0,
            zcash_tip_height: 0,
            zcash_unknown_outcome_txs: Vec::new(),
            pqai_devnet: PqaiDevnetChoice::HegotaDevnet0,
            pqai_dry_run_note: None,
            tacit: Default::default(),
            seal_backup_gate: SealBackupGate::NotExported,
            seal_quote_ready: None,
            seal_quote_amount_snapshot: String::new(),
            seal_quote_amount_exact: String::new(),
            aztec_network: AztecNetworkChoice::TestnetAlpha,
            aztec_pack_installed: false,
            aztec_backup_exported: false,
            aztec_revolut_step: 1,
            aztec_fiat_currency: "EUR",
            aztec_target_asset: "OXDAI",
            aztec_zktls_scheme: "peer_tee_nitro_v3",
            aztec_revtag: String::new(),
            aztec_handoff_qr: None,
            aztec_needs_reconcile: false,
            zama_wrapper_valid: false,
            zama_wrapper_revoked: false,
            zama_unwrap_ready_to_finish: false,
            zama_interrupted_reconcile_count: 0,
            zama_auditor_grant_active: false,
            monerium_env: MoneriumEnvChoice::Sandbox,
            monerium_prod_opted_in: false,
            monerium_oauth_connected: false,
            monerium_iban_draft: String::new(),
            monerium_eur_draft: String::new(),
            monerium_sandbox_ledger: mk_ledger(),
            monerium_prod_ledger: mk_ledger(),
            gnosis_selected_dest: String::new(),
            gnosis_connected: false,
            gnosis_binaries_verified: false,
            signer_sub_tab: NativeSignerSubTab::Allowances,
            defi_module: LocalDefiModule::Morpho,
            defi_action_index: 0,
            defi_read_gen: None,
            defi_plan_gen: None,
            defi_live_state: None,
            defi_status: None,
            safe_use_mode: true,
            safe_state_gen: None,
            safe_live_state: None,
            safe_state_status: None,
            safe_use_passkey: false,
            safe_passkey_signer_draft: String::new(),
            safe_passkey_status: None,
            safe_zodiac_cap_micro_usd: 500_000_000,
            custom_allowance_token_draft: String::new(),
            custom_allowance_spender_draft: String::new(),
            allowances: Vec::new(),
            selected_item_id: None,
            pending_input_sync: None,
            pending_modal_focus: false,
        }
    }
}

impl Drop for PrivateFundsUiState {
    fn drop(&mut self) {
        self.clear_revealed_secrets();
        if let Some(target) = &mut self.owned_clipboard_digest {
            wipe_clipboard_digest(target);
        }
    }
}

impl PrivateFundsUiState {
    pub fn select_overview(&mut self, tab: OverviewTab) {
        if self.overview_tab != tab {
            self.overview_tab = tab;
            self.activity = ActivityView::default();
            self.rail_list_scroll = UniformListScrollHandle::new();
            self.clear_overview_drafts();
            self.invalidate_clear_sign("Review the new request.");
        }
    }

    pub fn apply_sub_route(
        &mut self,
        sub: Option<&str>,
        item_id: Option<&str>,
    ) -> Option<PrivateFundsRailId> {
        use ActivePrivateModal as Modal;
        let lower = sub.map(|s| s.trim().to_ascii_lowercase());
        let slug = lower.as_deref();
        let target_rail = slug.and_then(|key| {
            use PrivateFundsSubRoute as Route;
            let mut open = |modal| {
                self.focus_modal(modal);
                None
            };
            let route = match key {
                "allowances" => return open(Modal::AllowanceManager),
                "hardware" => return open(Modal::HardwareSigner),
                "audit" | "vaultsaudit" | "vaults-audit" => return open(Modal::PrivacyAudit),
                "clear-sign" | "clearsign" => return open(Modal::ClearSign),
                "seed" | "vault" | "recovery" | "backup" => return open(Modal::SeedRecovery),
                "summary" | "" | "activity" | "fundai" | "fund-ai" | "swaps" => Route::Overview,
                "pool" | "privacy_pools_v2" => Route::PrivacyPools,
                "pqai_ethereum" => Route::PqaiEthereum,
                "sepa" => Route::Monerium,
                "gnosis_vpn" | "vpn" => Route::GnosisVpn,
                "native_signer_defi" => Route::HardwareCustody,
                _ => Route::from_alias(key)?,
            };
            PrivateFundsRailId::ALL
                .iter()
                .copied()
                .find(|r| r.key() == route.canonical_slug())
        });
        let switched_to = target_rail.filter(|target| *target != self.active_rail);
        if let Some(target) = switched_to {
            self.force_volatile_teardown(None, true);
            self.active_modal = ActivePrivateModal::None;
            self.status_banner = None;
            self.error_banner = None;
            self.active_rail = target;
            self.pending_input_sync = Some(target);
        }
        if target_rail == Some(PrivateFundsRailId::Overview) {
            self.select_overview(match slug {
                Some("activity") => OverviewTab::Activity,
                Some("fundai" | "fund-ai") => OverviewTab::FundAi,
                Some("swaps") => OverviewTab::Swaps,
                _ => OverviewTab::Balances,
            });
        }
        if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
        } else if switched_to.is_some() {
            self.selected_item_id = None;
        }
        switched_to
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.error_banner = None;
        self.status_banner = Some(msg.into());
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.status_banner = None;
        self.error_banner = Some(msg.into());
    }

    pub fn is_synthetic_preview_mode(mode: BreakUiMode) -> bool {
        matches!(
            mode,
            BreakUiMode::One | BreakUiMode::WorstCase | BreakUiMode::Huge
        )
    }

    pub(super) fn select_import_chain(&mut self, chain_id: u64) {
        if self.seed_evm_chain_id != chain_id {
            self.seed_evm_chain_id = chain_id;
            self.import_generation = self.import_generation.saturating_add(1);
        }
    }

    pub fn on_break_ui_mode_changed(&mut self, prev: BreakUiMode, next: BreakUiMode) {
        self.clear_overview_data();
        if prev != next {
            self.clear_sensitive_operations();
            self.reset_aztec_handoff();
            if matches!(
                self.gnosis_selected_dest.as_str(),
                "ch-zurich-hopr-01" | "de-frankfurt-hopr-02" | "jp-tokyo-hopr-03"
            ) {
                self.gnosis_selected_dest.clear();
            }
            self.dismiss_clear_sign();
            self.clear_sign_dispatch_gen = None;
            self.clear_sign_mutated_banner = None;
            self.clear_sign_dry_run_confirmed = false;
            self.staged_effect = None;
        }
    }

    pub fn bump_generation(&mut self) -> u64 {
        self.tacit.cancel_in_flight();
        self.discard_pool_review();
        self.tor_probe_gen = None;
        self.rails_status_gen = None;
        self.wallet_views = WalletViews::default();
        self.discard_quote();
        self.ui_generation = self.ui_generation.saturating_add(1);
        self.ui_generation
    }

    pub fn next_async_seq(&mut self) -> u64 {
        self.async_op_seq = self.async_op_seq.saturating_add(1);
        self.async_op_seq
    }

    pub fn wallet_sidecar_ready(&self) -> bool {
        self.rails_runtime
            .wallet_sidecar
            .as_ref()
            .is_some_and(|s| s.staged && s.verified)
            || self.hw_sidecar_staged == Some(true)
    }

    pub fn selected_hardware_device(&self) -> Option<LiveHardwareDevice> {
        let wanted = self.hw_selected_device_id.as_deref()?;
        self.hw_live_devices
            .iter()
            .find(|d| d.device_id == wanted && d.version_allowed)
            .cloned()
    }

    pub fn rail_runtime_status(&self, rail: PrivateFundsRailId) -> Option<&RailRuntimeStatus> {
        self.rails_runtime.rails.iter().find(|r| r.rail == rail)
    }

    pub fn apply_rails_runtime_status(&mut self, status: AllRailsRuntimeStatus) {
        if self.wallet_public_address != status.wallet_opened_address
            || self.wallet_chain_id != status.wallet_chain_id
            || self.rails_runtime.wallet_session != status.wallet_session
        {
            super::modals::clear_wallet_reviews(self);
        }
        if self.zcash_unified_address != status.zcash_unified_address
            && matches!(self.wallet_views.pending, Some((WalletRead::Reconcile, _)))
        {
            self.wallet_views.pending = None;
        }
        self.zcash_spendable_zatoshis = status.zcash_spendable_zatoshis;
        self.zcash_synced_height = status.zcash_synced_height;
        self.zcash_tip_height = status.zcash_tip_height;
        self.zcash_unified_address = status.zcash_unified_address.clone();
        if status.zcash_unified_address.is_some() || !status.zcash_pending_txids.is_empty() {
            self.zcash_unknown_outcome_txs = status.zcash_pending_txids.clone();
        }
        self.wallet_public_address = status.wallet_opened_address.clone();
        self.wallet_private_address = status.wallet_private_address.clone();
        self.wallet_chain_id = status.wallet_chain_id;
        self.zama_wrapper_valid = status.zama_wrapper_valid && !self.zama_wrapper_revoked;
        self.zama_interrupted_reconcile_count = status.zama_interrupted_count;
        self.gnosis_binaries_verified = status.gnosis_binaries_verified;
        if let Some(ref zc) = status.zcash_sidecar {
            self.zcash_pack_installed = zc.staged && zc.verified;
        }
        if let Some(ref ws) = status.wallet_sidecar {
            self.hw_sidecar_staged = Some(ws.staged && ws.verified);
        }
        self.rails_status_loaded = true;
        self.rails_runtime = status;
    }

    pub fn clear_revealed_secrets(&mut self) {
        wipe_opt_secret(&mut self.railgun_viewing_key_revealed);
        self.clear_recovery_secrets();
    }

    pub(super) fn clear_recovery_secrets(&mut self) {
        if !self.seed_import_draft.is_empty() || !self.vault_passphrase_draft.is_empty() {
            self.pending_input_sync = Some(self.active_rail);
        }
        wipe_opt_secret(&mut self.seed_phrase_revealed);
        wipe_opt_secret(&mut self.zcash_seed_revealed);
        wipe_secret_string(&mut self.seed_import_draft);
        wipe_secret_string(&mut self.vault_passphrase_draft);
    }

    pub fn active_monerium_ledger(&self) -> &MoneriumDailyCapLedger {
        self.monerium_ledger_for(self.monerium_env == MoneriumEnvChoice::Production)
    }

    pub fn monerium_ledger_for(&self, is_prod: bool) -> &MoneriumDailyCapLedger {
        if is_prod {
            &self.monerium_prod_ledger
        } else {
            &self.monerium_sandbox_ledger
        }
    }

    pub fn reset_aztec_handoff(&mut self) {
        self.aztec_handoff_qr = None;
        self.aztec_revolut_step = 1;
    }

    pub fn toggle_aztec_network(&mut self) {
        self.aztec_network = if self.aztec_network == AztecNetworkChoice::TestnetAlpha {
            AztecNetworkChoice::LocalSandbox
        } else {
            AztecNetworkChoice::TestnetAlpha
        };
        self.reset_aztec_handoff();
    }

    pub fn advance_aztec_stepper(&mut self, mode: BreakUiMode) {
        if !cfg!(debug_assertions) || !Self::is_synthetic_preview_mode(mode) {
            self.reset_aztec_handoff();
            self.set_status(if cfg!(debug_assertions) {
                "Handoff inputs passed PII checks. Use Regents → Mobile in a dev build to stage \
                 an unverified preview stub; live sidecar required for production."
            } else {
                "Revolut zkTLS preview handoff is disabled in production builds until the verified \
                 Aztec sidecar and zkTLS verifier ship."
            });
            return;
        }
        self.aztec_revolut_step = if self.aztec_revolut_step >= 4 {
            1
        } else {
            self.aztec_revolut_step + 1
        };
        let net = self.aztec_network.wire_name();
        self.aztec_handoff_qr = (self.aztec_revolut_step > 1).then(|| {
            format!(
                "regentsmobile://aztec-handoff?v=1&sessionId=550e8400-e29b-41d4-a716-446655440000\
                 &action=fund&network={net}&fp=9a8b7c6d5e4f3a2b&expiresAt=2026-12-31T23%3A59%3A59Z"
            )
        });
    }

    pub fn toggle_monerium_env(&mut self) {
        self.monerium_env = if self.monerium_env == MoneriumEnvChoice::Sandbox {
            MoneriumEnvChoice::Production
        } else {
            self.monerium_prod_opted_in = false;
            MoneriumEnvChoice::Sandbox
        };
        self.monerium_oauth_connected = false;
        self.invalidate_clear_sign("Monerium environment changed — re-stage order.");
    }

    pub fn verify_seal_backup_on_disk(&mut self, data_dir: &Path) {
        const SEAL_DIRS: &[&str] = &["seal-sepolia-dev", "seal-sepolia", "seal", "binaries", ""];
        const BKP_DIRS: &[&str] = &["seal-sepolia-dev", "seal-sepolia", "seal", ""];
        const BKP_NAMES: &[&str] = &["seal-sepolia-backup.json", "seal-sepolia.cloakseal"];
        let bin_names: &[&str] = if cfg!(windows) {
            &["seal.exe", "seal-cli.exe"]
        } else {
            &["seal", "seal-cli"]
        };
        let seal_dir = data_dir.join("seal-sepolia-dev");
        self.seal_backup_gate = SealBackupGate::NotExported;
        let explicit_bkp = std::env::var("CLOAK_SEAL_BACKUP_PATH").unwrap_or_default();
        let backup_path = match explicit_bkp.trim() {
            "" => find_regular_in_dirs(data_dir, BKP_DIRS, BKP_NAMES),
            raw => {
                let path = PathBuf::from(raw);
                if regular_file(&path).is_none() {
                    return self.set_error(format!(
                        "Refused CLOAK_SEAL_BACKUP_PATH ({}): must be a non-empty regular non-symlink file.",
                        path.display()
                    ));
                }
                Some(path)
            }
        };
        let receipt = if let Some(path) = backup_path {
            let bkp = path.to_string_lossy();
            let rec = match verify_backup_file(&bkp) {
                Ok(rec) => rec,
                Err(e) => return self.set_error(format!("Invalid SEAL backup {bkp}: {e}")),
            };
            if !u32::from_str_radix(&rec.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0) {
                return self.set_error(format!(
                    "Refused SEAL backup {bkp} (mode {}): owner-only 0600 permissions required.",
                    rec.mode_octal
                ));
            }
            self.seal_backup_gate = SealBackupGate::ExportedUnverified {
                backup_path: bkp.into_owned(),
            };
            Some(rec)
        } else {
            None
        };
        let bin_path = find_sidecar("CLOAK_SEAL_BIN", bin_names, SEAL_DIRS, Some(data_dir));
        let Some(bin) = bin_path else {
            return self.set_error(format!(
                "SEAL binary not installed (checked {} and CLOAK_SEAL_BIN). \
                 Install a SHA-256 pinned seal-cli binary and export a 0600 backup.",
                seal_dir.display()
            ));
        };
        let env_sha = std::env::var("CLOAK_SEAL_BIN_SHA256").unwrap_or_default();
        let pin = env_sha.trim();
        let expected_sha = pin.strip_prefix("sha256:").unwrap_or(pin);
        if expected_sha.is_empty() {
            return self.set_error(format!(
                "SEAL binary found at {}, but no 64-hex SHA-256 pin is configured \
                 (set CLOAK_SEAL_BIN_SHA256).",
                bin.display()
            ));
        }
        let Some(bkp_rec) = receipt else {
            return self.set_error(format!(
                "No encrypted 0600 SEAL backup found under {} \
                 (checked seal-sepolia-backup.json and seal-sepolia.cloakseal).",
                seal_dir.display()
            ));
        };
        let bin_str = bin.to_string_lossy();
        match verify_pinned_binary(&bin_str, expected_sha)
            .map_err(|e| e.to_string())
            .and_then(|v| SealBackupGate::verify_with_binary(&v.sha256_hex, &bkp_rec.sha256_hex))
        {
            Ok(v) => {
                self.seal_backup_gate = v;
                self.set_status(
                    "Verified pinned SEAL binary SHA-256 and encrypted 0600 backup on disk.",
                );
            }
            Err(e) => self.set_error(e),
        }
    }

    pub fn check_gnosis_binaries_on_disk(&mut self, data_dir: &Path) {
        const SUBS: &[&str] = &["gnosis-vpn", "binaries", ""];
        let ext = if cfg!(windows) { ".exe" } else { "" };
        let missing: Vec<_> = ["ctl", "root", "worker"]
            .into_iter()
            .filter_map(|role| {
                let env = format!("CLOAK_GNOSIS_VPN_{}_BIN", role.to_ascii_uppercase());
                let name = format!("gnosis_vpn-{role}{ext}");
                locate_and_verify_sidecar_binary(&env, &[&name], data_dir, SUBS).err()
            })
            .collect();
        self.gnosis_binaries_verified = missing.is_empty();
        if self.gnosis_binaries_verified {
            self.set_status("Verified SHA-256 pins for gnosis_vpn-{ctl,root,worker} on disk.");
        } else {
            self.gnosis_connected = false;
            self.set_error(format!(
                "Gnosis VPN binaries not verified ({}/3 missing or unpinned): {}",
                missing.len(),
                missing[0]
            ));
        }
    }

    pub fn record_local_preview(&mut self, p: &PrivateClearSignPlan) {
        self.dry_run_records.insert(
            0,
            LocalDryRunRecord {
                id: format!("dryrun-r{}-{}", p.revision, self.dry_run_records.len()),
                rail: p.rail,
                headline: p.headline.clone(),
                detail: format!(
                    "JCS {} · Chain {} · Not broadcast",
                    cloak_ui_kit::middle_truncate(&p.plan_jcs_sha256, 18),
                    p.chain_id
                ),
                amount_display: p.amount_display.clone(),
            },
        );
        self.dry_run_records.truncate(64);
    }

    fn overview_plan(&self) -> Option<&PrivateClearSignPlan> {
        self.clear_sign_plan
            .as_ref()
            .filter(|p| p.rail == PrivateFundsRailId::Overview)
    }

    pub(super) fn stage_review(
        &mut self,
        plan: PrivateClearSignPlan,
        effect: Option<StagedConfirmEffect>,
    ) {
        self.staged_effect = effect.map(|e| (plan.revision, e));
        self.clear_sign_plan = Some(plan);
        self.clear_sign_acks.clear();
        self.clear_sign_mutated_banner = None;
        self.clear_sign_dry_run_confirmed = false;
        self.clear_sign_live_receipt = None;
        self.error_banner = None;
        self.focus_modal(ActivePrivateModal::ClearSign);
    }

    pub(super) fn apply_pool_readiness(&mut self, ready: PrivacyPoolsReadiness) {
        let pending = &ready.in_flight_op_ids;
        if let Some(prior) = &self.ppv2_readiness
            && let Some(id) = prior
                .in_flight_op_ids
                .iter()
                .find(|id| !pending.contains(id))
        {
            self.set_status(format!(
                "The wallet no longer lists {id}. Check synced notes and Activity for its outcome."
            ));
        } else if self.ppv2_unknown_outcome_pending && pending.is_empty() {
            self.set_status(
                "No final receipt was returned. Check synced notes and Activity before retrying.",
            );
        }
        self.ppv2_unknown_outcome_pending = !pending.is_empty();
        self.ppv2_readiness = Some(ready);
    }

    pub(super) fn discard_pool_review(&mut self) {
        if matches!(self.wallet_views.pending, Some((WalletRead::Prepare, _))) {
            self.wallet_views.pending = None;
        }
        if self
            .clear_sign_plan
            .as_ref()
            .is_some_and(|p| p.rail == PrivateFundsRailId::PrivacyPoolsV2)
        {
            self.dismiss_clear_sign();
            self.clear_sign_dispatch_gen = None;
        }
    }

    pub(super) fn clear_pool(&mut self) {
        self.discard_pool_review();
        self.ppv2_readiness = None;
        self.ppv2_unknown_outcome_pending = false;
        if self.active_rail == PrivateFundsRailId::PrivacyPoolsV2 {
            self.wallet_views = WalletViews::default();
        }
    }

    pub(super) fn dismiss_clear_sign(&mut self) {
        self.clear_sign_plan = None;
        self.clear_sign_acks.clear();
        if self.active_modal == ActivePrivateModal::ClearSign {
            self.active_modal = ActivePrivateModal::None;
        }
    }

    pub fn discard_quote(&mut self) {
        self.wallet_views.quote = None;
        if matches!(self.wallet_views.pending, Some((WalletRead::Quote, _))) {
            self.wallet_views.pending = None;
        }
        if self.overview_plan().is_some() {
            self.dismiss_clear_sign();
        }
    }

    pub fn invalidate_clear_sign(&mut self, reason: &str) {
        self.discard_pool_review();
        self.discard_quote();
        self.staged_effect = None;
        self.clear_sign_live_receipt = None;
        self.clear_sign_dispatch_gen = None;
        if self.clear_sign_plan.is_some() {
            self.clear_sign_acks.clear();
            self.clear_sign_dry_run_confirmed = false;
            self.clear_sign_mutated_banner = Some(reason.to_owned());
        }
    }

    pub fn sync_with_session(&mut self, sess: &AppSession) {
        if self.active_modal != ActivePrivateModal::PrivacyAudit {
            self.wallet_views.vaults = None;
            self.wallet_views.sweep = None;
            if matches!(
                self.wallet_views.pending,
                Some((WalletRead::Vaults | WalletRead::Sweep(_), _))
            ) {
                self.wallet_views.pending = None;
            }
        }
        if self.privacy_shield_hidden {
            self.activity.load = ActivityLoad::Idle;
            self.wallet_views = WalletViews {
                pending: self
                    .wallet_views
                    .pending
                    .filter(|(kind, _)| !kind.shows_balances()),
                ..WalletViews::default()
            };
        }
        if self.privacy_shield_hidden || self.active_modal != ActivePrivateModal::ClearSign {
            self.discard_quote();
        } else if self
            .overview_plan()
            .is_some_and(|plan| quote_expiry(plan, self.wallet_views.quote.as_ref()).is_none())
        {
            self.discard_quote();
            self.set_status("Preview expired. Review the request again.");
        }
        let initial = self.last_profile.is_none();
        let restricted =
            sess.security_profile == SecurityProfile::LocalOnly || sess.offline_session_enforced;
        let was_restricted =
            self.last_offline || self.last_profile == Some(SecurityProfile::LocalOnly);
        let became_restricted = restricted && (initial || !was_restricted);
        let binding_changed = !initial
            && (self.last_service_generation != sess.service_generation
                || self.last_policy_epoch != sess.policy_epoch);
        let became_locked = sess.locked && !self.last_locked;
        let profile_changed = !initial && self.last_profile != Some(sess.security_profile);
        let tor_dropped = !initial && self.last_tor_available && !sess.tor_available;

        if became_restricted || became_locked || binding_changed || profile_changed {
            let notice = if sess.offline_session_enforced {
                Some("Offline Session enforced: rails, HOPR tunnel, and previews cleared.")
            } else if sess.security_profile == SecurityProfile::LocalOnly {
                Some("Local only active: rails, HOPR tunnel, and previews cleared.")
            } else if became_locked {
                Some("Private Funds locked: viewing keys, previews, and approvals cleared.")
            } else if binding_changed {
                Some("Security posture or generation changed: prior approvals invalidated.")
            } else {
                None
            };
            let disconnect = restricted || became_locked;
            self.force_volatile_teardown(notice, disconnect);
            if !disconnect {
                self.flag_stale_plan(sess.service_generation, sess.policy_epoch);
            }
        } else if tor_dropped {
            self.revoke_network_previews();
            if self.clear_sign_plan.as_ref().is_some_and(|p| {
                p.rail.spec().transport_policy == PrivateTransportPolicy::MandatoryTor
            }) {
                self.clear_sign_mutated_banner =
                    Some("Tor circuit dropped — acknowledgments cleared.".into());
            }
            self.set_status("Tor circuit dropped: pending quotes paused.");
        } else if restricted || sess.locked {
            self.rails_status_gen = None;
            self.cancel_pending_reviews();
            self.clear_sensitive_operations();
            self.disconnect_rails();
        }
        if self.active_modal != ActivePrivateModal::SeedRecovery
            && (self.seed_phrase_revealed.is_some()
                || self.zcash_seed_revealed.is_some()
                || !self.seed_import_draft.is_empty()
                || !self.vault_passphrase_draft.is_empty())
        {
            self.clear_recovery_secrets();
            self.pending_clipboard_scrub |= self.owned_clipboard_digest.is_some();
        }
        if sess.security_profile != SecurityProfile::PrivateCloud || sess.offline_session_enforced {
            self.tacit.pool_mining_opt_in = false;
            self.gnosis_connected = false;
            self.monerium_oauth_connected = false;
        }
        self.mark_session_synced(sess);
    }

    pub fn mark_session_synced(&mut self, sess: &AppSession) {
        self.last_service_generation = sess.service_generation;
        self.last_policy_epoch = sess.policy_epoch;
        self.last_profile = Some(sess.security_profile);
        self.last_offline = sess.offline_session_enforced;
        self.last_locked = sess.locked;
        self.last_tor_available = sess.tor_available;
    }

    pub fn clear_overview_data(&mut self) {
        self.discard_quote();
        self.wallet_views = WalletViews::default();
        self.clear_activity();
    }

    pub(super) fn clear_allowances(&mut self) {
        self.allowance_scan_gen = None;
        self.allowance_scan_status = None;
        self.allowances.clear();
        self.allowance_chain_ids.clear();
        self.pending_revokes.clear();
    }

    fn clear_activity(&mut self) {
        self.activity = ActivityView::default();
        #[cfg(any(test, feature = "fixture-pilot"))]
        self.fixture_vaults.clear();
    }

    fn cancel_pending_reviews(&mut self) {
        self.tor_probe_gen = None;
        self.allowance_scan_gen = None;
        self.clear_sign_dispatch_gen = None;
        self.ens_resolve_gen = None;
        self.clear_sign_acks.clear();
        self.staged_effect = None;
    }

    fn revoke_network_previews(&mut self) {
        self.bump_generation();
        self.clear_pool();
        self.cancel_pending_reviews();
        self.ppv2_ens_resolved = None;
        self.ens_last_result = None;
        self.clear_sign_dry_run_confirmed = false;
        self.seal_quote_ready = None;
        self.seal_quote_amount_snapshot.clear();
        self.seal_quote_amount_exact.clear();
    }

    fn clear_sensitive_operations(&mut self) {
        self.clear_pool();
        self.hw_scan_gen = None;
        self.safe_state_gen = None;
        self.defi_read_gen = None;
        self.defi_plan_gen = None;
        self.seed_busy_gen = None;
        self.railgun_vk_busy_gen = None;
        self.clear_revealed_secrets();
        self.pending_clipboard_scrub |= self.owned_clipboard_digest.is_some();
        self.clear_sign_live_receipt = None;
    }

    fn disconnect_rails(&mut self) {
        self.gnosis_connected = false;
        self.monerium_oauth_connected = false;
        self.monerium_prod_opted_in = false;
        self.dismiss_clear_sign();
        self.clear_sign_mutated_banner = None;
        if self.active_modal == ActivePrivateModal::SeedRecovery {
            self.active_modal = ActivePrivateModal::None;
        }
    }

    fn flag_stale_plan(&mut self, generation: u64, epoch: u64) {
        if let Some(p) = &self.clear_sign_plan
            && (p.service_generation != generation || p.policy_epoch != epoch)
        {
            self.clear_sign_mutated_banner =
                Some("Posture or generation changed — acknowledgments cleared.".into());
        }
    }

    pub fn force_volatile_teardown(&mut self, notice: Option<&str>, hard_disconnect: bool) {
        self.revoke_network_previews();
        self.tacit.teardown(hard_disconnect);
        self.clear_allowances();
        self.clear_activity();
        self.clear_sensitive_operations();
        self.railgun_self_link_warning = None;
        self.reset_aztec_handoff();
        if hard_disconnect {
            self.disconnect_rails();
            self.overview_tab = OverviewTab::Balances;
            self.clear_overview_drafts();
            self.hw_selected_device_id = None;
            self.hw_scanned_once = false;
            self.hw_derivation_path = None;
            self.hw_live_devices.clear();
            self.hw_scan_status = None;
            self.seed_status_note = None;
            self.vault_last_backup = None;
            self.pqai_dry_run_note = None;
            self.dry_run_records.clear();
            self.zama_wrapper_valid = false;
            self.zama_wrapper_revoked = false;
            self.zama_unwrap_ready_to_finish = false;
            self.zama_interrupted_reconcile_count = 0;
            self.zama_auditor_grant_active = false;
            self.wallet_public_address = None;
            self.wallet_private_address = None;
            self.wallet_chain_id = None;
            self.rails_status_loaded = false;
            self.rails_runtime = AllRailsRuntimeStatus::default();
            self.zcash_unified_address = None;
            self.zcash_spendable_zatoshis = 0;
            self.zcash_synced_height = 0;
            self.zcash_tip_height = 0;
            self.zcash_unknown_outcome_txs.clear();
            self.memo_draft.clear();
            self.safe_address_draft.clear();
            self.safe_live_state = None;
            self.safe_state_status = None;
            self.safe_passkey_signer_draft.clear();
            self.defi_live_state = None;
            self.defi_status = None;
            self.custom_allowance_token_draft.clear();
            self.custom_allowance_spender_draft.clear();
            self.monerium_iban_draft.clear();
            self.monerium_eur_draft.clear();
            self.aztec_revtag.clear();
            self.vault_restore_path_draft.clear();
        } else {
            self.flag_stale_plan(self.last_service_generation, self.last_policy_epoch);
        }
        if let Some(msg) = notice {
            self.set_status(msg);
        }
    }

    fn clear_overview_drafts(&mut self) {
        self.filter_query.clear();
        self.amount_draft.clear();
        self.recipient_draft.clear();
        self.pending_input_sync = Some(self.active_rail);
    }

    fn rail_drafts(&self, rail: PrivateFundsRailId) -> (&str, &str) {
        match rail {
            PrivateFundsRailId::Monerium => (&self.monerium_eur_draft, &self.monerium_iban_draft),
            PrivateFundsRailId::Aztec => (&self.amount_draft, &self.aztec_revtag),
            _ => (&self.amount_draft, &self.recipient_draft),
        }
    }

    fn invalidate_edited_field(&mut self, field: &str) {
        self.invalidate_clear_sign(&format!(
            "{field} edited — re-stage clear-sign preview before confirming."
        ));
    }

    fn create_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        wid: String,
        weak_win: WeakEntity<WorkspaceWindow>,
    ) -> Vec<Subscription> {
        let mut input = |ph: &'static str, value: &str, limit, masked| {
            cx.new(|cx| {
                let mut st = cloak_ui_kit::capped_input(window, cx, ph, limit).masked(masked);
                if !value.is_empty() {
                    st.set_value(value.to_owned(), window, cx);
                }
                st
            })
        };
        let (amount, recipient) = self.rail_drafts(self.active_rail);
        let inputs = SharedInputs {
            filter: input(
                "Filter rows, hashes, or exits…",
                &self.filter_query,
                256,
                false,
            ),
            amount: input("Exact amount (e.g. 25.00)", amount, 64, false),
            recipient: input("IBAN, @revtag, 0x, or .eth…", recipient, 256, false),
            memo: input("Memo (banking PII blocked)…", &self.memo_draft, 512, false),
            safe_addr: input(
                "Safe v1.4.1 address (0x…)",
                &self.safe_address_draft,
                128,
                false,
            ),
            safe_passkey_signer: input(
                "SafeWebAuthnSigner contract (0x…)",
                &self.safe_passkey_signer_draft,
                128,
                false,
            ),
            custom_token: input(
                "Custom ERC-20 token (0x…)",
                &self.custom_allowance_token_draft,
                128,
                false,
            ),
            custom_spender: input(
                "Custom spender (0x…)",
                &self.custom_allowance_spender_draft,
                128,
                false,
            ),
            seed_import: input(
                "12-word EVM or 24-word Zcash seed phrase…",
                &self.seed_import_draft,
                512,
                true,
            ),
            vault_passphrase: input(
                "Backup passphrase (>= 12 chars)…",
                &self.vault_passphrase_draft,
                256,
                true,
            ),
            vault_path: input(
                "Path to .cloakvault backup file…",
                &self.vault_restore_path_draft,
                4_096,
                false,
            ),
            surface_focus: cx.focus_handle(),
        };

        let mut sub = |ent: &Entity<InputState>, f: fn(&mut Self, String)| {
            let w = wid.clone();
            let weak = weak_win.clone();
            cx.subscribe(ent, move |st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    update_window_state(cx, &w, |s| f(s, v));
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            })
        };
        let subs = vec![
            sub(&inputs.filter, |s, v| {
                s.activity.page = 0;
                s.rail_list_scroll = UniformListScrollHandle::new();
                s.filter_query = v.chars().take(120).collect();
            }),
            sub(&inputs.amount, |s, v| {
                match s.active_rail {
                    PrivateFundsRailId::PrivacyPoolsV2 if s.amount_draft == v => return,
                    PrivateFundsRailId::Monerium => s.monerium_eur_draft = v,
                    PrivateFundsRailId::Aztec => {
                        s.amount_draft = v;
                        s.reset_aztec_handoff();
                    }
                    _ => s.amount_draft = v,
                }
                if s.seal_quote_ready.is_some() && s.seal_quote_amount_snapshot != s.amount_draft {
                    s.seal_quote_ready = None;
                }
                s.invalidate_edited_field("Amount");
            }),
            sub(&inputs.recipient, |s, v| {
                match s.active_rail {
                    PrivateFundsRailId::Monerium => s.monerium_iban_draft = v,
                    PrivateFundsRailId::Aztec => {
                        s.aztec_revtag = v.chars().take(64).collect();
                        s.reset_aztec_handoff();
                    }
                    _ => s.recipient_draft = v,
                }
                s.railgun_self_link_warning = None;
                s.ppv2_ens_resolved = None;
                s.ens_resolve_gen = None;
                s.invalidate_edited_field("Recipient");
            }),
            sub(&inputs.memo, |s, v| {
                s.memo_draft = v.chars().take(128).collect();
                s.invalidate_edited_field("Memo");
                if s.active_rail == PrivateFundsRailId::Aztec
                    || contains_banking_pii_or_secret(&s.memo_draft)
                {
                    s.reset_aztec_handoff();
                }
            }),
            sub(&inputs.safe_addr, |s, v| {
                s.safe_address_draft = v;
                s.safe_live_state = None;
                s.invalidate_edited_field("Safe address");
            }),
            sub(&inputs.safe_passkey_signer, |s, v| {
                s.safe_passkey_signer_draft = v;
                s.invalidate_edited_field("Safe passkey signer");
            }),
            sub(&inputs.custom_token, |s, v| {
                s.custom_allowance_token_draft = v;
            }),
            sub(&inputs.custom_spender, |s, v| {
                s.custom_allowance_spender_draft = v;
            }),
            sub(&inputs.seed_import, |s, mut v| {
                wipe_secret_string(&mut s.seed_import_draft);
                s.seed_import_draft = v.chars().take(512).collect();
                wipe_secret_string(&mut v);
            }),
            sub(&inputs.vault_passphrase, |s, mut v| {
                wipe_secret_string(&mut s.vault_passphrase_draft);
                s.vault_passphrase_draft = v.chars().take(256).collect();
                wipe_secret_string(&mut v);
            }),
            sub(&inputs.vault_path, |s, v| {
                s.vault_restore_path_draft = v.chars().take(512).collect();
            }),
        ];
        self.inputs = Some(inputs);
        subs
    }
}

cloak_ui_kit::impl_window_store_global!(tuple pub PrivateFundsUiRegistry, PrivateFundsUiState);

pub fn ensure_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
    cloak_ui_kit::ensure_global_window_eviction_with::<PrivateFundsUiState, PrivateFundsUiRegistry>(
        window_id,
        window,
        cx,
        teardown_window,
    );
}

pub fn with_window_state<R>(
    cx: &mut App,
    window_id: &str,
    f: impl FnOnce(&mut PrivateFundsUiState) -> R,
) -> R {
    f(cx.default_global::<PrivateFundsUiRegistry>()
        .0
        .entry_mut(window_id))
}

pub(crate) fn teardown_window_if_present(cx: &mut App, window_id: &str) {
    if cx.has_global::<PrivateFundsUiRegistry>() {
        cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
            if let Some(st) = reg.0.windows.get_mut(window_id) {
                teardown_window(st, cx);
            }
        });
    }
}

fn teardown_window(st: &mut PrivateFundsUiState, cx: &mut App) {
    st.force_volatile_teardown(None, true);
    st.pending_clipboard_scrub = false;
    if let Some(target) = st.owned_clipboard_digest.take() {
        scrub_clipboard_digest(cx, target);
    }
}

pub fn update_window_state(
    cx: &mut App,
    window_id: &str,
    f: impl FnOnce(&mut PrivateFundsUiState),
) {
    with_window_state(cx, window_id, f);
}

pub fn ensure_window_inputs(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
) {
    ensure_window_eviction(window_id, window, cx);
    let weak_win = cx.weak_entity();
    cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
        let state = reg.0.entry_mut(window_id);
        if state.inputs.is_none() {
            let subs = state.create_inputs(window, cx, window_id.to_owned(), weak_win);
            reg.0.extend_subscriptions(window_id, subs);
        }
    });
}

pub fn sync_inputs_for_rail(
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
    window_id: &str,
    rail: PrivateFundsRailId,
) {
    let fields = with_window_state(cx, window_id, |s| {
        let inputs = s.inputs.as_ref()?;
        let (amount, recipient) = s.rail_drafts(rail);
        let fields = [
            (&inputs.filter, ""),
            (&inputs.amount, amount),
            (&inputs.recipient, recipient),
            (&inputs.memo, &s.memo_draft),
            (&inputs.safe_addr, &s.safe_address_draft),
            (&inputs.safe_passkey_signer, &s.safe_passkey_signer_draft),
            (&inputs.custom_token, &s.custom_allowance_token_draft),
            (&inputs.custom_spender, &s.custom_allowance_spender_draft),
            (&inputs.seed_import, &s.seed_import_draft),
            (&inputs.vault_passphrase, &s.vault_passphrase_draft),
            (&inputs.vault_path, &s.vault_restore_path_draft),
        ];
        Some(fields.map(|(input, value)| (input.clone(), value.to_owned())))
    });
    if let Some(fields) = fields {
        for (input, value) in fields {
            if input.read(cx).value().as_str() != value {
                input.update(cx, |i, cx| i.set_value(value, window, cx));
            }
        }
    }
}
