//! Per-window Private Funds UI state backed by shared `WindowStateStore` (`cx.on_window_closed`
//! eviction from first mount), monotonic generation tokens, edge-triggered unconditional teardown,
//! and volatile secret zeroization.

mod session;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use cloak_core::bridge::BridgeAsset;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::ServiceSnapshot;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    AllRailsRuntimeStatus, AllocatedEphemeralRecipient, EnsResolutionResult, EphemeralVaultStatus,
    LeanPcsStatusSummary, LiveClearSignDispatchOutcome, LiveDefiState, LiveHardwareDevice,
    LiveSafeState, OWNED_CLIPBOARD_MARKER, PoolStatsSnapshot, PrivacyPoolsReadiness,
    PrivateQuotePreview, RailRuntimeStatus, RailgunArtifactStatus, RailgunWalletSnapshot,
    SweepSimulation, VaultBackupResult,
};
#[cfg(feature = "pack-private-crypto")]
use cloak_desktop_service::domains::wallet_review::private_funds_policy::SealBackupGate;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, PrivateClearSignPlan, PrivateFundsRailId, PrivateTransportPolicy,
};
use cloak_platform::chrome::PrivateFundsSubRoute;
use cloak_ui_kit::BreakUiMode;
use gpui_kit::component::{
    VirtualListScrollHandle,
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use wallet_clear_sign_core::{
    U256, eip55_checksum, parse_checked_decimal, parse_eip55_or_hex_address,
};

use crate::spheres::shared_integration::{
    ClipboardDigest, default_struct, make_clipboard_digest, scrub_clipboard_digest,
    wipe_clipboard_digest, wipe_opt_secret, wipe_secret_string,
};
use crate::state::AppSession;

pub const SAFE_ZODIAC_CAP_MICRO_USD: u64 = 500_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum OverviewTab {
    #[default]
    Balances,
    Payments,
    PrivateMoney,
    Activity,
    FundAi,
    Swaps,
}

#[derive(Clone, Copy, PartialEq)]
pub enum WalletRead {
    Pool,
    PoolState,
    Prewarm,
    Prepare,
    Reconcile,
    Quote,
    Vaults,
    Sweep(u32),
    EphemeralAlloc,
    RailgunSync,
    RailgunPrewarm,
    RailgunPrepare,
    LeanPcsStatus,
}

impl WalletRead {
    pub(super) fn shows_balances(self) -> bool {
        matches!(
            self,
            Self::Pool | Self::Quote | Self::Vaults | Self::Sweep(_) | Self::RailgunSync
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

type DefiAction = (&'static str, &'static str);
const DEFI_META: [(&str, &str, &str, &[DefiAction]); 4] = [
    (
        "morpho",
        "Morpho",
        "MetaMorpho Vault Earn deposit/withdraw with exact atomic units.",
        &[
            ("earn_deposit", "Earn Deposit"),
            ("earn_withdraw", "Earn Withdraw"),
        ],
    ),
    (
        "stake_eth",
        "Stake ETH",
        "Lido stETH / wstETH and Rocket Pool rETH staking over Tor.",
        &[
            ("lido_stake", "Lido Stake ETH"),
            ("lido_wrap", "Wrap stETH"),
            ("lido_unwrap", "Unwrap wstETH"),
            ("rocketpool_stake", "Rocket Pool"),
        ],
    ),
    (
        "cow_orders",
        "CoW TWAP",
        "CoW TWAP / Ladder standing orders (requires Safe ERC-1271).",
        &[
            ("create_twap", "Create TWAP (Safe)"),
            ("cancel_order", "Cancel Order (Safe)"),
        ],
    ),
    (
        "ens",
        "ENS",
        "ENS primary reverse name, forward address, and text records over Tor.",
        &[
            ("resolve", "Resolve (Tor)"),
            ("set_primary_name", "Set Primary Name"),
            ("set_addr", "Set Address"),
        ],
    ),
];

impl LocalDefiModule {
    pub const fn wire_name(self) -> &'static str {
        DEFI_META[self as usize].0
    }
    pub const fn label(self) -> &'static str {
        DEFI_META[self as usize].1
    }
    pub const fn description(self) -> &'static str {
        DEFI_META[self as usize].2
    }
    pub const fn actions(self) -> &'static [(&'static str, &'static str)] {
        DEFI_META[self as usize].3
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedConfirmEffect {
    AllowanceRevoke { allowance_id: String },
}

pub fn copy_owned_secret_to_clipboard<V: 'static>(
    cx: &mut Context<V>,
    window_id: &str,
    service: &cloak_desktop_service::DesktopService,
    secret: &str,
) {
    let target = make_clipboard_digest(secret);
    let clip_seq = with_window_state(cx, window_id, |s| {
        s.owned_clipboard_seq = s.owned_clipboard_seq.saturating_add(1);
        (s.owned_clipboard_digest, s.pending_clipboard_scrub) = (Some(target), false);
        s.owned_clipboard_seq
    });
    cx.write_to_clipboard(ClipboardItem::new_string(secret.to_owned()));
    let _ = service.set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
    let (wid, svc) = (window_id.to_owned(), service.clone());
    cx.spawn(async move |_, cx| {
        cx.background_executor()
            .timer(Duration::from_secs(30))
            .await;
        cx.update(|cx| {
            if cx
                .try_global::<PrivateFundsUiRegistry>()
                .is_some_and(|r| r.0.windows.contains_key(&wid))
            {
                scrub_owned_clipboard_if_matching(cx, &wid, Some(clip_seq), &svc);
            } else {
                scrub_clipboard_digest(cx, target);
                let _ = svc.set_owned_clipboard_secret(None);
            }
        });
    })
    .detach();
}

pub fn scrub_owned_clipboard_if_matching(
    cx: &mut App,
    window_id: &str,
    expected_seq: Option<u64>,
    service: &cloak_desktop_service::DesktopService,
) {
    let target = with_window_state(cx, window_id, |s| {
        if expected_seq.is_some_and(|exp| s.owned_clipboard_seq != exp) {
            return None;
        }
        s.pending_clipboard_scrub = false;
        s.owned_clipboard_digest.take()
    });
    if let Some(target) = target {
        scrub_clipboard_digest(cx, target);
        let _ = service.set_owned_clipboard_secret(None);
    }
}

pub fn parse_positive_decimal_units(raw: &str, decimals: u8) -> Result<U256, String> {
    let units = parse_checked_decimal(raw, decimals).map_err(|e| e.to_string())?;
    (units != U256::ZERO)
        .then_some(units)
        .ok_or_else(|| "Amount must be greater than zero.".into())
}

pub fn parse_positive_micro_usd(raw: &str) -> Result<u64, String> {
    parse_positive_decimal_units(raw, 6)?
        .to_dec_string()
        .parse::<u64>()
        .map_err(|_| "Amount exceeds u64 micro-USD limit.".into())
}

pub fn parse_nonzero_evm_addr(raw: &str) -> Result<String, String> {
    let bytes = parse_eip55_or_hex_address(raw).map_err(|e| e.to_string())?;
    (bytes != [0u8; 20])
        .then(|| eip55_checksum(&bytes))
        .ok_or_else(|| "Zero EVM address is blocked.".into())
}

pub(super) fn is_known_mainnet(chain_id: u64) -> bool {
    matches!(
        chain_id,
        1 | 10 | 56 | 100 | 137 | 250 | 324 | 8453 | 42161 | 43114 | 59144
    )
}

pub(super) fn replace_secret(dst: &mut String, mut val: String, cap: usize) {
    wipe_secret_string(dst);
    *dst = val.chars().take(cap).collect();
    wipe_secret_string(&mut val);
}

pub(super) struct InputBinder<'a, 'b> {
    window: &'a mut Window,
    cx: &'b mut App,
    wid: String,
    owner: EntityId,
    subs: Vec<Subscription>,
}

impl<'a, 'b> InputBinder<'a, 'b> {
    pub(super) fn new(
        window: &'a mut Window,
        cx: &'b mut App,
        wid: String,
        owner: EntityId,
    ) -> Self {
        Self {
            window,
            cx,
            wid,
            owner,
            subs: Vec::new(),
        }
    }

    pub(super) fn field(
        &mut self,
        ph: &'static str,
        init: &str,
        cap: usize,
        masked: bool,
        on_change: impl Fn(&mut PrivateFundsUiState, String) + 'static,
    ) -> Entity<InputState> {
        let ent = self.cx.new(|cx| {
            let mut st =
                cloak_ui_kit::InputCap::capped_input(self.window, cx, ph, cap).masked(masked);
            if !init.is_empty() {
                st.set_value(init.to_owned(), self.window, cx);
            }
            st
        });
        let (w, owner) = (self.wid.clone(), self.owner);
        let sub = self.cx.subscribe(&ent, move |st, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let v = st.read(cx).value().to_string();
                update_window_state(cx, &w, |s| on_change(s, v));
                cx.notify(owner);
            }
        });
        self.subs.push(sub);
        ent
    }

    pub(super) fn text(
        &mut self,
        ph: &'static str,
        init: &str,
        cap: usize,
        on_change: impl Fn(&mut PrivateFundsUiState, String) + 'static,
    ) -> Entity<InputState> {
        self.field(ph, init, cap, false, on_change)
    }

    pub(super) fn secret(
        &mut self,
        ph: &'static str,
        init: &str,
        cap: usize,
        on_change: impl Fn(&mut PrivateFundsUiState, String) + 'static,
    ) -> Entity<InputState> {
        self.field(ph, init, cap, true, on_change)
    }

    #[cfg(feature = "pack-private-crypto")]
    pub(super) fn indexed<const N: usize>(
        &mut self,
        specs: &[(&'static str, usize, bool, &'static str); N],
        drafts: &[String; N],
        on_edit: fn(&mut PrivateFundsUiState, usize, String),
    ) -> [Entity<InputState>; N] {
        std::array::from_fn(|i| {
            let (ph, cap, secret, _) = specs[i];
            self.field(ph, &drafts[i], cap, secret, move |s, v| on_edit(s, i, v))
        })
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.cx.focus_handle()
    }
    pub(super) fn finish(self) -> Vec<Subscription> {
        self.subs
    }
}

pub(super) fn ensure_rail_inputs<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    window_id: &str,
    init: impl FnOnce(&mut PrivateFundsUiState, InputBinder<'_, '_>) -> Option<Vec<Subscription>>,
) {
    ensure_window_eviction(window_id, window, cx);
    let owner = cx.entity_id();
    cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
        let st = reg.0.entry_mut(window_id);
        let binder = InputBinder::new(window, cx, window_id.to_owned(), owner);
        if let Some(subs) = init(st, binder) {
            reg.0.extend_subscriptions(window_id, subs);
        }
    });
}

pub(super) fn sync_input_pairs(
    window: &mut Window,
    cx: &mut App,
    pairs: impl IntoIterator<Item = (Entity<InputState>, String)>,
) {
    for (inp, val) in pairs {
        if inp.read(cx).value().as_str() != val {
            inp.update(cx, |i, cx| i.set_value(val, window, cx));
        }
    }
}

#[cfg(feature = "pack-private-crypto")]
pub(super) type IndexedInputsPick<'a, const N: usize> = (
    &'a mut bool,
    Option<&'a [Entity<InputState>; N]>,
    &'a [String; N],
);

#[cfg(feature = "pack-private-crypto")]
pub(super) fn sync_indexed_inputs<const N: usize>(
    window: &mut Window,
    cx: &mut App,
    window_id: &str,
    pick: fn(&mut PrivateFundsUiState) -> IndexedInputsPick<'_, N>,
) {
    let pairs = with_window_state(cx, window_id, |s| {
        let (pending, ins, drafts) = pick(s);
        *pending = false;
        let ins = ins?;
        Some(std::array::from_fn::<_, N, _>(|i| {
            (ins[i].clone(), drafts[i].clone())
        }))
    });
    sync_input_pairs(window, cx, pairs.into_iter().flatten());
}

#[cfg(feature = "pack-private-crypto")]
pub(super) fn apply_indexed_draft<const N: usize>(
    specs: &[(&str, usize, bool, &str); N],
    drafts: &mut [String; N],
    idx: usize,
    val: String,
) {
    let (_, cap, secret, _) = specs[idx];
    if secret {
        replace_secret(&mut drafts[idx], val, cap);
    } else {
        drafts[idx] = val;
    }
}

#[cfg(feature = "pack-private-crypto")]
pub(super) fn wipe_indexed_secrets<const N: usize>(
    specs: &[(&str, usize, bool, &str); N],
    drafts: &mut [String; N],
    pending_sync: &mut bool,
) {
    for (i, &(_, _, secret, _)) in specs.iter().enumerate() {
        if secret && !drafts[i].is_empty() {
            wipe_secret_string(&mut drafts[i]);
            *pending_sync = true;
        }
    }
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
    #[cfg(feature = "pack-private-crypto")]
    pub tacit_address: Entity<InputState>,
    #[cfg(feature = "pack-private-crypto")]
    pub tacit_eth: Entity<InputState>,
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

#[derive(Clone, Default)]
pub struct SessionSyncStamp {
    pub service_generation: u64,
    pub policy_epoch: u64,
    pub profile: Option<SecurityProfile>,
    pub offline: bool,
    pub locked: bool,
    pub tor_available: bool,
}

default_struct! {
    #[derive(Clone)]
    pub struct ClearSignState {
        pub plan: Option<PrivateClearSignPlan>,
        pub acks: BTreeSet<String>,
        pub mutated_banner: Option<String>,
        pub dry_run_confirmed: bool,
        pub revision: u64 = 1,
        pub dispatch_gen: Option<u64>,
        pub live_receipt: Option<LiveClearSignDispatchOutcome>,
        pub staged_effect: Option<(u64, StagedConfirmEffect)>,
    }
}

impl ClearSignState {
    pub fn bump_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }
}

#[derive(Clone, Default)]
pub struct HardwareState {
    pub scan_gen: Option<u64>,
    pub scanned_once: bool,
    pub sidecar_staged: Option<bool>,
    pub live_devices: Vec<LiveHardwareDevice>,
    pub selected_device_id: Option<String>,
    pub scan_status: Option<String>,
    pub challenge_message: Option<String>,
    pub derivation_path: Option<String>,
}

default_struct! {
    #[derive(Clone)]
    pub struct RecoveryState {
        pub busy_gen: Option<u64>,
        pub evm_seed: Option<String>,
        pub zcash_seed: Option<String>,
        pub import_draft: String,
        pub passphrase_draft: String,
        pub restore_path_draft: String,
        pub last_backup: Option<VaultBackupResult>,
        pub status_note: Option<String>,
        pub evm_chain_id: u64 = 8_453,
        pub import_generation: u64,
    }
}

#[derive(Clone, Default)]
pub struct AllowanceState {
    pub scan_gen: Option<u64>,
    pub scan_status: Option<String>,
    pub pending_revokes: BTreeMap<String, (u64, AllowanceBadgeState)>,
    pub chain_ids: BTreeMap<String, u64>,
    pub items: Vec<AllowanceItem>,
}

#[derive(Clone, Default)]
pub struct WalletRuntimeState {
    pub status_gen: Option<u64>,
    pub status_loaded: bool,
    pub all: AllRailsRuntimeStatus,
    pub zcash_spendable_zatoshis: u64,
    pub zcash_unified_address: Option<String>,
    pub public_address: Option<String>,
    pub private_address: Option<String>,
    pub chain_id: Option<u64>,
    pub zcash_synced_height: u64,
    pub zcash_tip_height: u64,
    pub zcash_unknown_outcome_txs: Vec<String>,
}

impl WalletRuntimeState {
    pub(super) fn clear_tor_custody_session(&mut self, keep_monerium: bool, keep_aztec: bool) {
        (self.status_loaded, self.status_gen) = (false, None);
        (
            self.all.wallet_session,
            self.all.wallet_opened_address,
            self.all.wallet_private_address,
            self.all.wallet_chain_id,
            self.all.wallet_synced_block,
            self.all.tor_endpoint,
        ) = (None, None, None, None, 0, None);
        if let Some(ws) = self.all.wallet_sidecar.as_mut() {
            ws.running = false;
        }
        if let Some(zc) = self.all.zcash_sidecar.as_mut() {
            zc.running = false;
        }
        (
            self.all.zcash_unified_address,
            self.all.zcash_spendable_zatoshis,
            self.all.zcash_synced_height,
            self.all.zcash_tip_height,
        ) = (None, 0, 0, 0);
        (
            self.zcash_unified_address,
            self.zcash_spendable_zatoshis,
            self.zcash_synced_height,
            self.zcash_tip_height,
            self.public_address,
            self.private_address,
            self.chain_id,
        ) = (None, 0, 0, 0, None, None, None);
        self.all.rails.retain(|r| {
            matches!(
                r.rail,
                PrivateFundsRailId::PqaiEthereum
                    | PrivateFundsRailId::GnosisVpn
                    | PrivateFundsRailId::Coinbase
            ) || (keep_monerium && r.rail == PrivateFundsRailId::Monerium)
                || (keep_aztec && r.rail == PrivateFundsRailId::Aztec)
        });
    }
}

default_struct! {
    #[derive(Clone)]
    pub struct PoolState {
        pub chain: &'static str = "Base",
        pub asset: &'static str = "USDC",
        pub ens_resolved: Option<(String, String)>,
        pub unknown_outcome_pending: bool,
        pub readiness: Option<PrivacyPoolsReadiness>,
        pub allocated_ephemeral: Option<AllocatedEphemeralRecipient>,
    }
}

default_struct! {
    #[derive(Clone)]
    pub struct PreviewRailsState {
        #[cfg(feature = "pack-private-crypto")]
        pub seal_backup_gate: SealBackupGate = SealBackupGate::NotExported,
        pub zama_wrapper_valid: bool,
        pub zama_wrapper_revoked: bool,
        pub zama_interrupted_reconcile_count: usize,
        pub signer_sub_tab: NativeSignerSubTab,
        pub defi_module: LocalDefiModule,
        pub use_eoa_mode: bool,
        pub railgun_chain: &'static str = "Ethereum",
        pub railgun_asset: &'static str = "USDC",
        pub railgun_snapshot: Option<RailgunWalletSnapshot>,
        pub railgun_artifacts: Option<RailgunArtifactStatus>,
        pub railgun_vk_busy_gen: Option<u64>,
        pub railgun_viewing_key_revealed: Option<String>,
        pub railgun_self_link_warning: Option<String>,
        pub lean_pcs_status: Option<LeanPcsStatusSummary>,
    }
}

default_struct! {
    #[derive(Clone)]
    pub struct PrivateFundsUiState {
        pub terms_accepted: bool,
        pub overview_tab: OverviewTab,
        pub activity: ActivityView,
        pub quote_source: BridgeAsset = BridgeAsset::BaseUsdc,
        pub quote_target: BridgeAsset = BridgeAsset::EthereumEth,
        pub swap_to_eth: bool,
        pub wallet_views: WalletViews,
        pub slippage_bps: u64 = 50,
        #[cfg(any(test, feature = "fixture-pilot"))]
        pub fixture_vaults: BTreeMap<uuid::Uuid, FixtureSweep>,
        pub active_rail: PrivateFundsRailId = PrivateFundsRailId::Overview,
        pub sidebar_hidden: bool,
        pub privacy_shield_hidden: bool,
        pub active_modal: ActivePrivateModal,
        pub ui_generation: u64,
        pub async_op_seq: u64,
        pub sync: SessionSyncStamp,
        pub tor_probe_gen: Option<u64>,
        pub status_banner: Option<String>,
        pub error_banner: Option<String>,
        pub cs: ClearSignState,
        pub dry_run_records: Vec<LocalDryRunRecord>,
        pub filter_query: String,
        pub amount_draft: String,
        pub recipient_draft: String,
        pub memo_draft: String,
        pub safe_address_draft: String,
        pub defi_action_index: usize,
        pub defi_read_gen: Option<u64>,
        pub defi_plan_gen: Option<u64>,
        pub defi_live_state: Option<LiveDefiState>,
        pub defi_status: Option<String>,
        pub safe_state_gen: Option<u64>,
        pub safe_live_state: Option<LiveSafeState>,
        pub safe_state_status: Option<String>,
        pub safe_use_passkey: bool,
        pub safe_passkey_signer_draft: String,
        pub safe_passkey_status: Option<cloak_platform::passkey::SafePasskeyStatus>,
        pub custom_allowance_token_draft: String,
        pub custom_allowance_spender_draft: String,
        pub inputs: Option<SharedInputs>,
        pub rail_list_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
        pub modal_allowance_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
        pub hw: HardwareState,
        pub allow: AllowanceState,
        pub ens_resolve_gen: Option<u64>,
        pub ens_last_result: Option<EnsResolutionResult>,
        pub recovery: RecoveryState,
        pub runtime: WalletRuntimeState,
        pub owned_clipboard_digest: Option<ClipboardDigest>,
        pub owned_clipboard_seq: u64,
        pub pending_clipboard_scrub: bool,
        pub ppv2: PoolState,
        #[cfg(feature = "pack-private-crypto")]
        pub(super) tacit: super::tacit::TacitUiState,
        #[cfg(feature = "pack-private-crypto")]
        pub(super) seal: super::seal::SealUiState,
        #[cfg(feature = "pack-private-crypto")]
        pub(super) monerium: super::monerium::MoneriumUiState,
        #[cfg(feature = "pack-private-crypto")]
        pub(super) aztec: super::aztec::AztecUiState,
        #[cfg(feature = "pack-private-crypto")]
        pub(super) zama: super::zama::ZamaUiState,
        pub(super) gnosis_vpn: super::gnosis_vpn::GnosisVpnPanelState,
        pub(super) coinbase: super::coinbase::CoinbasePanelState,
        pub preview: PreviewRailsState,
        pub selected_item_id: Option<String>,
        pub pending_input_sync: Option<PrivateFundsRailId>,
        pub pending_modal_focus: bool,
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
    pub fn money_section(&self) -> PrivateFundsSubRoute {
        use PrivateFundsSubRoute as Route;
        if self.active_rail != PrivateFundsRailId::Overview {
            return if super::is_account(self.active_rail) {
                Route::Overview
            } else {
                Route::PrivateMoney
            };
        }
        match self.overview_tab {
            OverviewTab::Balances => Route::Overview,
            OverviewTab::PrivateMoney => Route::PrivateMoney,
            _ => Route::Payments,
        }
    }

    pub fn select_overview(&mut self, tab: OverviewTab) {
        if self.overview_tab != tab {
            self.overview_tab = tab;
            self.activity = ActivityView::default();
            self.rail_list_scroll = VirtualListScrollHandle::new();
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
        use PrivateFundsSubRoute as Route;
        let lower = sub.map(|s| s.trim().to_ascii_lowercase());
        let slug = lower.as_deref();
        if let Some(m) = match slug {
            Some("allowances") => Some(Modal::AllowanceManager),
            Some("hardware") => Some(Modal::HardwareSigner),
            Some("audit" | "vaultsaudit" | "vaults-audit") => Some(Modal::PrivacyAudit),
            Some("clear-sign" | "clearsign") => Some(Modal::ClearSign),
            Some("seed" | "vault" | "recovery" | "backup") => Some(Modal::SeedRecovery),
            _ => None,
        } {
            self.focus_modal(m);
            return None;
        }
        let target_rail = slug.and_then(|key| {
            let route = match key {
                "summary" | "" | "activity" | "fundai" | "fund-ai" | "swaps" | "payments"
                | "private-money" | "privacy" => Route::Overview,
                "pool" | "privacy_pools_v2" => Route::PrivacyPools,
                "pqai_ethereum" => Route::PqaiEthereum,
                "sepa" => Route::Monerium,
                "gnosis_vpn" | "vpn" => Route::GnosisVpn,
                "coinbase" | "coinbase_cli" | "coinbase-cli" | "cdp" => Route::Coinbase,
                "native_signer_defi" => Route::HardwareCustody,
                _ => Route::from_alias(key)?,
            };
            PrivateFundsRailId::ALL
                .iter()
                .copied()
                .find(|r| r.key() == route.canonical_slug())
        });
        let switched = target_rail.filter(|t| *t != self.active_rail);
        if let Some(target) = switched {
            self.force_volatile_teardown(None, true);
            (self.active_modal, self.status_banner, self.error_banner) = (Modal::None, None, None);
            (self.active_rail, self.pending_input_sync) = (target, Some(target));
        }
        if target_rail == Some(PrivateFundsRailId::Overview) {
            self.select_overview(match slug {
                Some("payments") => OverviewTab::Payments,
                Some("private-money" | "privacy") => OverviewTab::PrivateMoney,
                Some("activity") => OverviewTab::Activity,
                Some("fundai" | "fund-ai") => OverviewTab::FundAi,
                Some("swaps") => OverviewTab::Swaps,
                _ => OverviewTab::Balances,
            });
        }
        if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
        } else if switched.is_some() {
            self.selected_item_id = None;
        }
        switched
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        (self.error_banner, self.status_banner) = (None, Some(msg.into()));
    }
    pub fn set_error(&mut self, msg: impl Into<String>) {
        (self.status_banner, self.error_banner) = (None, Some(msg.into()));
    }
    pub(super) fn select_import_chain(&mut self, chain_id: u64) {
        if self.recovery.evm_chain_id != chain_id {
            self.recovery.evm_chain_id = chain_id;
            self.recovery.import_generation = self.recovery.import_generation.saturating_add(1);
        }
    }

    pub fn on_break_ui_mode_changed(&mut self, prev: BreakUiMode, next: BreakUiMode) {
        self.clear_overview_data();
        if prev != next {
            self.clear_sensitive_operations();
            self.dismiss_clear_sign();
            (
                self.cs.dispatch_gen,
                self.cs.mutated_banner,
                self.cs.dry_run_confirmed,
                self.cs.staged_effect,
            ) = (None, None, false, None);
        }
    }

    pub fn bump_generation(&mut self) -> u64 {
        self.bump_generation_inner(false)
    }

    fn bump_generation_inner(&mut self, preserve_receipt: bool) -> u64 {
        #[cfg(feature = "pack-private-crypto")]
        {
            self.tacit.cancel_in_flight();
            self.seal.cancel_in_flight();
            self.monerium.cancel_in_flight();
            self.aztec.cancel_in_flight();
            self.zama.cancel_in_flight();
        }
        self.gnosis_vpn.cancel_in_flight();
        self.coinbase.cancel_in_flight();
        self.discard_pool_review_inner(preserve_receipt);
        (self.tor_probe_gen, self.runtime.status_gen) = (None, None);
        self.wallet_views = WalletViews::default();
        self.discard_quote_inner(preserve_receipt);
        self.ui_generation = self.ui_generation.saturating_add(1);
        self.ui_generation
    }

    pub fn next_async_seq(&mut self) -> u64 {
        self.async_op_seq = self.async_op_seq.saturating_add(1);
        self.async_op_seq
    }

    pub fn zcash_ready(&self, pack: Option<&crate::runtime_packs::RuntimePackStatus>) -> bool {
        use crate::runtime_packs::RuntimePackStatus as Pack;
        match pack {
            Some(Pack::InstalledVerified { .. }) => true,
            Some(Pack::InstalledUnverified { .. }) => self
                .runtime
                .all
                .zcash_sidecar
                .as_ref()
                .is_some_and(|s| s.staged && s.verified),
            _ => false,
        }
    }

    pub fn wallet_sidecar_ready(&self) -> bool {
        self.runtime
            .all
            .wallet_sidecar
            .as_ref()
            .is_some_and(|s| s.staged && s.verified)
            || self.hw.sidecar_staged == Some(true)
    }

    pub fn selected_hardware_device(&self) -> Option<LiveHardwareDevice> {
        let wanted = self.hw.selected_device_id.as_deref()?;
        self.hw
            .live_devices
            .iter()
            .find(|d| d.device_id == wanted && d.version_allowed)
            .cloned()
    }

    pub fn rail_runtime_status(&self, rail: PrivateFundsRailId) -> Option<&RailRuntimeStatus> {
        self.runtime.all.rails.iter().find(|r| r.rail == rail)
    }

    pub fn apply_rails_runtime_status(&mut self, status: AllRailsRuntimeStatus) {
        let rt = &mut self.runtime;
        if rt.public_address != status.wallet_opened_address
            || rt.chain_id != status.wallet_chain_id
            || rt.all.wallet_session != status.wallet_session
        {
            super::modals::clear_wallet_reviews(self);
        }
        let rt = &mut self.runtime;
        if rt.zcash_unified_address != status.zcash_unified_address
            && matches!(self.wallet_views.pending, Some((WalletRead::Reconcile, _)))
        {
            self.wallet_views.pending = None;
        }
        rt.zcash_spendable_zatoshis = status.zcash_spendable_zatoshis;
        rt.zcash_synced_height = status.zcash_synced_height;
        rt.zcash_tip_height = status.zcash_tip_height;
        rt.zcash_unified_address
            .clone_from(&status.zcash_unified_address);
        if status.zcash_unified_address.is_some() || !status.zcash_pending_txids.is_empty() {
            rt.zcash_unknown_outcome_txs
                .clone_from(&status.zcash_pending_txids);
        }
        rt.public_address.clone_from(&status.wallet_opened_address);
        rt.private_address
            .clone_from(&status.wallet_private_address);
        rt.chain_id = status.wallet_chain_id;
        self.preview.zama_wrapper_valid =
            status.zama_wrapper_valid && !self.preview.zama_wrapper_revoked;
        self.preview.zama_interrupted_reconcile_count = status.zama_interrupted_count;
        if let Some(ref ws) = status.wallet_sidecar {
            self.hw.sidecar_staged = Some(ws.staged && ws.verified);
        }
        rt.status_loaded = true;
        rt.all = status;
    }

    pub fn clear_revealed_secrets(&mut self) {
        wipe_opt_secret(&mut self.preview.railgun_viewing_key_revealed);
        #[cfg(feature = "pack-private-crypto")]
        {
            self.seal.clear_secrets();
            self.monerium.clear_secrets();
            self.aztec.clear_secrets();
            self.zama.clear_secrets();
        }
        self.clear_recovery_secrets();
    }

    pub(super) fn clear_recovery_secrets(&mut self) {
        if !self.recovery.import_draft.is_empty() || !self.recovery.passphrase_draft.is_empty() {
            self.pending_input_sync = Some(self.active_rail);
        }
        wipe_opt_secret(&mut self.recovery.evm_seed);
        wipe_opt_secret(&mut self.recovery.zcash_seed);
        wipe_secret_string(&mut self.recovery.import_draft);
        wipe_secret_string(&mut self.recovery.passphrase_draft);
    }

    pub fn recovery_seed_mut(&mut self, zcash: bool) -> &mut Option<String> {
        if zcash {
            &mut self.recovery.zcash_seed
        } else {
            &mut self.recovery.evm_seed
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
                    cloak_ui_kit::Format::middle_truncate(&p.plan_jcs_sha256, 18),
                    p.chain_id
                ),
                amount_display: p.amount_display.clone(),
            },
        );
        self.dry_run_records.truncate(64);
    }

    pub(super) fn stage_review(
        &mut self,
        plan: PrivateClearSignPlan,
        effect: Option<StagedConfirmEffect>,
    ) {
        self.cs.staged_effect = effect.map(|e| (plan.revision, e));
        self.cs.plan = Some(plan);
        self.cs.acks.clear();
        (
            self.cs.mutated_banner,
            self.cs.dry_run_confirmed,
            self.cs.live_receipt,
            self.error_banner,
        ) = (None, false, None, None);
        self.focus_modal(ActivePrivateModal::ClearSign);
    }

    pub(super) fn apply_pool_readiness(&mut self, ready: PrivacyPoolsReadiness) {
        let pending = &ready.in_flight_op_ids;
        if let Some(id) = self
            .ppv2
            .readiness
            .as_ref()
            .and_then(|p| p.in_flight_op_ids.iter().find(|id| !pending.contains(id)))
        {
            self.set_status(format!(
                "The wallet no longer lists {id}. Check synced notes and Activity for its outcome."
            ));
        } else if self.ppv2.unknown_outcome_pending && pending.is_empty() {
            self.set_status(
                "No final receipt was returned. Check synced notes and Activity before retrying.",
            );
        }
        self.ppv2.unknown_outcome_pending = !pending.is_empty();
        self.ppv2.readiness = Some(ready);
    }

    pub(super) fn discard_pool_review(&mut self) {
        self.discard_pool_review_inner(false);
    }

    fn discard_pool_review_inner(&mut self, preserve_receipt: bool) {
        if matches!(
            self.wallet_views.pending,
            Some((WalletRead::Prepare | WalletRead::RailgunPrepare, _))
        ) {
            self.wallet_views.pending = None;
        }
        if self.cs.plan.as_ref().is_some_and(|p| {
            matches!(
                p.rail,
                PrivateFundsRailId::PrivacyPoolsV2 | PrivateFundsRailId::Railgun
            )
        }) {
            if !(preserve_receipt && self.cs.live_receipt.is_some()) {
                self.dismiss_clear_sign();
            }
            self.cs.dispatch_gen = None;
        }
    }

    pub(super) fn clear_pool(&mut self) {
        self.clear_pool_inner(false);
    }

    fn clear_pool_inner(&mut self, preserve_recovery: bool) {
        self.discard_pool_review_inner(preserve_recovery);
        let had_in_flight = preserve_recovery
            && (self.ppv2.unknown_outcome_pending
                || self
                    .ppv2
                    .readiness
                    .as_ref()
                    .is_some_and(|r| !r.in_flight_op_ids.is_empty()));
        (
            self.ppv2.readiness,
            self.ppv2.unknown_outcome_pending,
            self.ppv2.allocated_ephemeral,
        ) = (None, had_in_flight, None);
        (
            self.preview.railgun_snapshot,
            self.preview.railgun_artifacts,
        ) = (None, None);
        if matches!(
            self.active_rail,
            PrivateFundsRailId::PrivacyPoolsV2 | PrivateFundsRailId::Railgun
        ) {
            self.wallet_views = WalletViews::default();
        }
    }

    pub(super) fn dismiss_clear_sign(&mut self) {
        self.cs.plan = None;
        self.cs.acks.clear();
        if self.active_modal == ActivePrivateModal::ClearSign {
            self.active_modal = ActivePrivateModal::None;
        }
    }

    pub fn discard_quote(&mut self) {
        self.discard_quote_inner(false);
    }

    fn discard_quote_inner(&mut self, preserve_receipt: bool) {
        self.wallet_views.quote = None;
        if matches!(self.wallet_views.pending, Some((WalletRead::Quote, _))) {
            self.wallet_views.pending = None;
        }
        if !(preserve_receipt && self.cs.live_receipt.is_some())
            && self
                .cs
                .plan
                .as_ref()
                .is_some_and(|p| p.rail == PrivateFundsRailId::Overview)
        {
            self.dismiss_clear_sign();
        }
    }

    pub fn invalidate_clear_sign(&mut self, reason: &str) {
        self.discard_pool_review();
        self.discard_quote();
        (
            self.cs.staged_effect,
            self.cs.live_receipt,
            self.cs.dispatch_gen,
        ) = (None, None, None);
        if self.cs.plan.is_some() {
            self.cs.acks.clear();
            (self.cs.dry_run_confirmed, self.cs.mutated_banner) = (false, Some(reason.to_owned()));
        }
    }

    pub fn clear_overview_data(&mut self) {
        self.discard_quote();
        self.wallet_views = WalletViews::default();
        self.clear_activity();
    }
    pub(super) fn clear_allowances(&mut self) {
        self.allow = AllowanceState::default();
    }
    fn clear_activity(&mut self) {
        self.activity = ActivityView::default();
        #[cfg(any(test, feature = "fixture-pilot"))]
        self.fixture_vaults.clear();
    }
    fn cancel_pending_reviews(&mut self) {
        (
            self.tor_probe_gen,
            self.allow.scan_gen,
            self.cs.dispatch_gen,
            self.ens_resolve_gen,
        ) = (None, None, None, None);
        self.cs.acks.clear();
        self.cs.staged_effect = None;
    }
    fn revoke_network_previews_inner(&mut self, preserve_recovery: bool) {
        self.bump_generation_inner(preserve_recovery);
        self.clear_pool_inner(preserve_recovery);
        self.discard_quote_inner(preserve_recovery);
        self.cancel_pending_reviews();
        (self.ppv2.ens_resolved, self.ens_last_result) = (None, None);
        if !preserve_recovery {
            self.preview.lean_pcs_status = None;
        }
        self.cs.dry_run_confirmed = false;
    }
    fn clear_sensitive_operations(&mut self) {
        self.clear_sensitive_operations_inner(false);
    }
    fn clear_sensitive_operations_inner(&mut self, preserve_recovery: bool) {
        self.clear_pool_inner(preserve_recovery);
        (
            self.hw.scan_gen,
            self.safe_state_gen,
            self.defi_read_gen,
            self.defi_plan_gen,
        ) = (None, None, None, None);
        (self.recovery.busy_gen, self.preview.railgun_vk_busy_gen) = (None, None);
        if !preserve_recovery {
            self.cs.live_receipt = None;
        }
        // A render copy also wipes its secrets on drop. Only the owner cancels the job.
        #[cfg(feature = "pack-private-crypto")]
        self.tacit.clear_wallet();
        self.clear_revealed_secrets();
        self.pending_clipboard_scrub |= self.owned_clipboard_digest.is_some();
    }
    fn disconnect_rails(&mut self) {
        self.dismiss_clear_sign();
        self.cs.mutated_banner = None;
        if self.active_modal == ActivePrivateModal::SeedRecovery {
            self.active_modal = ActivePrivateModal::None;
            self.pending_modal_focus = false;
        }
    }
    fn flag_stale_plan(&mut self, generation: u64, epoch: u64) {
        if self.cs.live_receipt.is_none()
            && self
                .cs
                .plan
                .as_ref()
                .is_some_and(|p| (p.service_generation, p.policy_epoch) != (generation, epoch))
        {
            self.cs.mutated_banner =
                Some("Posture or generation changed — acknowledgments cleared.".into());
        }
    }

    pub fn force_volatile_teardown(&mut self, notice: Option<&str>, hard_disconnect: bool) {
        let preserve_recovery = !hard_disconnect;
        self.revoke_network_previews_inner(preserve_recovery);
        #[cfg(feature = "pack-private-crypto")]
        {
            self.tacit.teardown(hard_disconnect);
            self.seal.teardown(hard_disconnect);
            self.monerium.teardown(hard_disconnect);
            self.aztec.teardown(hard_disconnect);
            self.zama.teardown(hard_disconnect);
        }
        self.gnosis_vpn.teardown(hard_disconnect);
        self.coinbase.teardown(hard_disconnect);
        self.clear_allowances();
        self.clear_activity();
        self.clear_sensitive_operations_inner(preserve_recovery);
        self.preview.railgun_self_link_warning = None;
        if hard_disconnect {
            self.disconnect_rails();
            self.active_modal = ActivePrivateModal::None;
            self.pending_modal_focus = false;
            (self.status_banner, self.error_banner, self.selected_item_id) = (None, None, None);
            self.overview_tab = OverviewTab::Balances;
            self.rail_list_scroll = VirtualListScrollHandle::new();
            self.modal_allowance_scroll = VirtualListScrollHandle::new();
            self.clear_overview_drafts();
            self.hw = HardwareState::default();
            (self.recovery.status_note, self.recovery.last_backup) = (None, None);
            self.recovery.restore_path_draft.clear();
            self.dry_run_records.clear();
            (
                self.preview.zama_wrapper_valid,
                self.preview.zama_wrapper_revoked,
                self.preview.zama_interrupted_reconcile_count,
            ) = (false, false, 0);
            self.runtime = WalletRuntimeState::default();
            (
                self.safe_live_state,
                self.safe_state_status,
                self.safe_passkey_status,
                self.defi_live_state,
                self.defi_status,
            ) = (None, None, None, None, None);
            for s in [
                &mut self.safe_address_draft,
                &mut self.memo_draft,
                &mut self.safe_passkey_signer_draft,
                &mut self.custom_allowance_token_draft,
                &mut self.custom_allowance_spender_draft,
            ] {
                s.clear();
            }
        }
        if let Some(msg) = notice {
            self.set_status(msg);
        }
    }

    fn clear_overview_drafts(&mut self) {
        for s in [
            &mut self.filter_query,
            &mut self.amount_draft,
            &mut self.recipient_draft,
        ] {
            s.clear();
        }
        self.pending_input_sync = Some(self.active_rail);
    }

    fn edit_invalidate(&mut self, label: &str) {
        self.invalidate_clear_sign(&format!(
            "{label} edited — re-stage clear-sign preview before confirming."
        ));
    }

    fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        let mut t = |ph, val: &str, cap, f: fn(&mut Self, String)| b.text(ph, val, cap, f);
        let inputs = SharedInputs {
            filter: t(
                "Filter rows, hashes, or exits…",
                &self.filter_query,
                256,
                |s, v| {
                    s.activity.page = 0;
                    s.rail_list_scroll = VirtualListScrollHandle::new();
                    s.filter_query = v.chars().take(120).collect();
                },
            ),
            amount: t(
                "Exact amount (e.g. 25.00)",
                &self.amount_draft,
                64,
                |s, v| {
                    if s.active_rail != PrivateFundsRailId::PrivacyPoolsV2 || s.amount_draft != v {
                        #[cfg(feature = "pack-private-crypto")]
                        if s.active_rail == PrivateFundsRailId::Tacit && s.amount_draft != v {
                            s.tacit.amount_edited();
                        }
                        s.amount_draft = v;
                        s.edit_invalidate("Amount");
                    }
                },
            ),
            recipient: t(
                "0x address or .eth name…",
                &self.recipient_draft,
                256,
                |s, v| {
                    s.recipient_draft = v;
                    (
                        s.preview.railgun_self_link_warning,
                        s.ppv2.ens_resolved,
                        s.ens_resolve_gen,
                    ) = (None, None, None);
                    s.edit_invalidate("Recipient");
                },
            ),
            #[cfg(feature = "pack-private-crypto")]
            tacit_address: t(
                "Public tacit1… or bp1… address",
                &self.tacit.pay_address,
                512,
                |s, v| s.tacit.edit_pay_address(v),
            ),
            #[cfg(feature = "pack-private-crypto")]
            tacit_eth: t("ETH amount", &self.tacit.pay_eth, 64, |s, v| {
                s.tacit.edit_pay_eth(v);
            }),
            memo: t(
                "Memo / param (0x or text)…",
                &self.memo_draft,
                256,
                |s, v| {
                    s.memo_draft = v;
                    s.edit_invalidate("Param");
                },
            ),
            safe_addr: t(
                "Safe v1.4.1 address (0x…)",
                &self.safe_address_draft,
                128,
                |s, v| {
                    s.safe_address_draft = v;
                    s.safe_live_state = None;
                    s.edit_invalidate("Safe address");
                },
            ),
            safe_passkey_signer: t(
                "SafeWebAuthnSigner contract (0x…)",
                &self.safe_passkey_signer_draft,
                128,
                |s, v| {
                    s.safe_passkey_signer_draft = v;
                    s.edit_invalidate("Safe passkey signer");
                },
            ),
            custom_token: t(
                "Custom ERC-20 token (0x…)",
                &self.custom_allowance_token_draft,
                128,
                |s, v| s.custom_allowance_token_draft = v,
            ),
            custom_spender: t(
                "Custom spender (0x…)",
                &self.custom_allowance_spender_draft,
                128,
                |s, v| s.custom_allowance_spender_draft = v,
            ),
            seed_import: b.secret(
                "12-word EVM or 24-word Zcash seed phrase…",
                &self.recovery.import_draft,
                512,
                |s, v| replace_secret(&mut s.recovery.import_draft, v, 512),
            ),
            vault_passphrase: b.secret(
                "Backup passphrase (>= 12 chars)…",
                &self.recovery.passphrase_draft,
                256,
                |s, v| replace_secret(&mut s.recovery.passphrase_draft, v, 256),
            ),
            vault_path: b.text(
                "Path to .cloakvault backup file…",
                &self.recovery.restore_path_draft,
                4_096,
                |s, v| s.recovery.restore_path_draft = v.chars().take(512).collect(),
            ),
            surface_focus: b.focus_handle(),
        };
        self.inputs = Some(inputs);
        b.finish()
    }
}

cloak_ui_kit::impl_window_store_global!(tuple pub PrivateFundsUiRegistry, PrivateFundsUiState);

pub fn ensure_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
    cloak_ui_kit::WindowStore::ensure_eviction_with::<PrivateFundsUiState, PrivateFundsUiRegistry>(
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

pub(super) fn money_destination(cx: &App, window_id: &str) -> PrivateFundsSubRoute {
    cx.try_global::<PrivateFundsUiRegistry>()
        .and_then(|reg| reg.0.windows.get(window_id))
        .map(|s| {
            if s.active_rail == PrivateFundsRailId::Overview {
                s.money_section()
            } else {
                super::private_funds_sub_route_for_rail(s.active_rail)
            }
        })
        .unwrap_or(PrivateFundsSubRoute::Overview)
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

pub(crate) fn sync_window_stamp_if_present(cx: &mut App, window_id: &str, snap: &ServiceSnapshot) {
    if cx.has_global::<PrivateFundsUiRegistry>() {
        cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, _| {
            if let Some(st) = reg.0.windows.get_mut(window_id) {
                st.sync = SessionSyncStamp {
                    service_generation: snap.service_generation,
                    policy_epoch: snap.policy_epoch,
                    profile: Some(snap.security_profile),
                    offline: snap.offline_session_enforced,
                    locked: snap.locked || !snap.private_unlocked,
                    tor_available: snap.tor_available,
                };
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

pub fn ensure_window_inputs<V: 'static>(window: &mut Window, cx: &mut Context<V>, window_id: &str) {
    ensure_rail_inputs(window, cx, window_id, |st, b| {
        st.inputs.is_none().then(|| st.create_inputs(b))
    });
}

pub fn sync_inputs_for_rail(
    window: &mut Window,
    cx: &mut App,
    window_id: &str,
    _rail: PrivateFundsRailId,
) {
    let fields = with_window_state(cx, window_id, |s| {
        let i = s.inputs.as_ref()?;
        Some(
            [
                (&i.filter, ""),
                (&i.amount, &s.amount_draft),
                (&i.recipient, &s.recipient_draft),
                #[cfg(feature = "pack-private-crypto")]
                (&i.tacit_address, &s.tacit.pay_address),
                #[cfg(feature = "pack-private-crypto")]
                (&i.tacit_eth, &s.tacit.pay_eth),
                (&i.memo, &s.memo_draft),
                (&i.safe_addr, &s.safe_address_draft),
                (&i.safe_passkey_signer, &s.safe_passkey_signer_draft),
                (&i.custom_token, &s.custom_allowance_token_draft),
                (&i.custom_spender, &s.custom_allowance_spender_draft),
                (&i.seed_import, &s.recovery.import_draft),
                (&i.vault_passphrase, &s.recovery.passphrase_draft),
                (&i.vault_path, &s.recovery.restore_path_draft),
            ]
            .map(|(inp, val)| (inp.clone(), val.to_owned())),
        )
    });
    sync_input_pairs(window, cx, fields.into_iter().flatten());
}
