//! zkAPI Anon Inference (`cloak-pay`) guest transport attachment, persisted deposit
//! expiry & opt-in auto-withdraw care, manual withdrawal review/approval/recovery,
//! and background 3-day pre-expiry guard.
//!
//! Invariants:
//! - Reads (`zkapi_deposit_snapshot`) are strictly side-effect free.
//! - `auto_withdraw_before_expiry` defaults to `false`; Cloak never claims or performs
//!   automatic withdrawal unless explicitly enabled and persisted.
//! - Unconditionally detaches guest transports and clears live wallet memory on lock,
//!   Offline Session, LocalOnly, pause, Tor disconnect, or shutdown.
//! - Never connects to non-loopback TCP endpoints, symlinks, or foreign-UID sockets.
//! - Manual withdrawal approval always revalidates session generation, policy epoch,
//!   quote expiry, and fresh OS owner presence (`request_owner_presence`) off-lock.

use super::*;
use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use chrono::{DateTime, Local, Utc};
use cloak_core::is_valid_evm_address;
use cloak_door::zkapi::approve_outcome_ambiguous;
use cloak_door::{
    PayPress, PayQuote, SenderSidecarClient, WithdrawalFeeEstimate, ZkApiClient, ZkApiState,
    ZkApiWallet, press_stop_words, quote_went_stale, read_stop_words,
};
use tokio::time::MissedTickBehavior;

const ZKAPI_CARE_FILE: &str = "zkapi-deposit-care.json";
const ZKAPI_CARE_VERSION: u32 = 1;
const ZKAPI_CARE_MAX_BYTES: u64 = 32 * 1024;
const AUTO_WITHDRAW_LEAD_SECS: u64 = 3 * 24 * 60 * 60;
const AUTO_WITHDRAW_DEFERRAL_COOLDOWN: Duration = Duration::from_secs(15 * 60);
const EXPIRY_GUARD_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MIN_PLAUSIBLE_EXPIRY_UNIX: u64 = 1_577_836_800; // 2020-01-01T00:00:00Z (1772 CloakDateFormat.minValidUnix)
const MAX_PLAUSIBLE_EXPIRY_UNIX: u64 = 4_102_444_800; // 2100-01-01T00:00:00Z
const MIN_PLAUSIBLE_QUOTE_MS: i64 = 1_577_836_800_000;
const MAX_PLAUSIBLE_QUOTE_MS: i64 = 4_102_444_800_000;
const MAX_QUOTE_TTL_MS: i64 = 5 * 60 * 1_000;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const MISSING_ZKAPI_HELPER_NOTE: &str = "Check the Sealed Linux VM in Runtime Packs and connect to Tor. \
    Start opens or creates your encrypted payment disk on this Mac.";
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
const MISSING_ZKAPI_HELPER_NOTE: &str = "Anon Inference requires a Mac with Apple silicon.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ZkApiCarePersisted {
    #[serde(default = "default_zkapi_care_version")]
    version: u32,
    #[serde(default)]
    auto_withdraw_before_expiry: Option<bool>,
    #[serde(default)]
    deposit_expires: Option<u64>,
    #[serde(default)]
    deposit_expires_cleared: bool,
}

const fn default_zkapi_care_version() -> u32 {
    ZKAPI_CARE_VERSION
}

#[derive(Clone)]
struct PendingZkApiWithdrawal {
    quote: PayQuote,
    funding_address: String,
    note_id: u64,
    short_of_fee: bool,
    service_generation: u64,
    policy_epoch: u64,
    zkapi_epoch: u64,
    client_ptr: usize,
    in_flight: bool,
}

#[derive(Default)]
struct AutoWithdrawRuntimeState {
    attempted_expiry: Option<u64>,
    deferred_expiry: Option<u64>,
    deferred_at: Option<Instant>,
    deferred_balance_wei: Option<String>,
    notified_estimate_err_expiry: Option<u64>,
    notified_shortfall_expiry: Option<u64>,
}

impl AutoWithdrawRuntimeState {
    fn clear_deferral(&mut self) {
        self.deferred_expiry = None;
        self.deferred_at = None;
        self.deferred_balance_wei = None;
    }

    fn reset_notifications_and_deferral(&mut self) {
        self.clear_deferral();
        self.notified_estimate_err_expiry = None;
        self.notified_shortfall_expiry = None;
    }
}

#[derive(Default)]
pub(super) struct ZkApiRuntimeCache {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    guest: Option<Arc<super::sealed_guest::SealedGuest>>,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    booting: Option<Arc<AtomicBool>>,
    manual_zkapi: Option<Arc<ZkApiClient>>,
    manual_vm_sender: Option<Arc<SenderSidecarClient>>,
    discovered_zkapi: Option<(String, Arc<ZkApiClient>)>,
    epoch: u64,
    last_client_ptr: Option<usize>,
    wallet: Option<ZkApiWallet>,
    last_checked_unix: Option<i64>,
    pending_withdrawal: Option<PendingZkApiWithdrawal>,
    op_in_flight: bool,
    op_is_auto: bool,
    op_cancel: Option<watch::Sender<bool>>,
    auto_state: AutoWithdrawRuntimeState,
    last_auto_withdraw_note: Option<String>,
    persistence_error: Option<String>,
}

impl ZkApiRuntimeCache {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn cancel_boot(&self) {
        if let Some(active) = &self.booting {
            active.store(true, Ordering::Release);
        }
    }

    fn cancel_active_pre_submit_op(&mut self) {
        if let Some(tx) = self.op_cancel.take() {
            let _ = tx.send(true);
        }
    }

    fn clear_live_client_state(&mut self, reset_attempted: bool) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel_active_pre_submit_op();
        self.wallet = None;
        self.last_checked_unix = None;
        self.pending_withdrawal = None;
        self.auto_state.reset_notifications_and_deferral();
        if reset_attempted {
            self.auto_state.attempted_expiry = None;
        }
    }
}

struct ZkApiOpGuard {
    rt: Arc<DoorGatewayRuntime>,
    op_epoch: u64,
}

impl Drop for ZkApiOpGuard {
    fn drop(&mut self) {
        let mut cache = lock_unpoison(&self.rt.zkapi_cache);
        cache.op_in_flight = false;
        cache.op_is_auto = false;
        cache.op_cancel = None;
        if let Some(pending) = cache.pending_withdrawal.as_mut()
            && pending.zkapi_epoch == self.op_epoch
        {
            pending.in_flight = false;
        }
    }
}

/// Side-effect-free projection of zkAPI deposit care, live connection state, and
/// real persisted expiry / auto-withdraw settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkApiDepositSnapshot {
    pub platform_supported: bool,
    pub can_start_on_mac: bool,
    pub client_attached: bool,
    pub auto_withdraw_before_expiry: bool,
    pub deposit_expires: Option<u64>,
    pub wallet: Option<ZkApiWallet>,
    pub wallet_state: Option<ZkApiState>,
    pub last_checked_unix: Option<i64>,
    pub last_auto_withdraw_note: Option<String>,
    pub missing_helper_note: Option<String>,
    pub persistence_error: Option<String>,
}

/// Reviewed 30-second withdrawal quote prepared from live `cloak-pay` state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZkApiWithdrawalQuoteView {
    pub quote: PayQuote,
    pub wallet_balance_wei: String,
    pub short_of_fee: bool,
    pub is_retry: bool,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

/// Outcome of an owner-verified zkAPI withdrawal approval call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZkApiWithdrawOutcome {
    pub phase: String,
    pub transaction_hash: Option<String>,
    pub snapshot: ZkApiDepositSnapshot,
}

fn is_plausible_expiry_unix(ts: u64) -> bool {
    (MIN_PLAUSIBLE_EXPIRY_UNIX..=MAX_PLAUSIBLE_EXPIRY_UNIX).contains(&ts)
}

fn quote_expires_at_ms(expires_at: i64) -> Option<i64> {
    (MIN_PLAUSIBLE_QUOTE_MS..=MAX_PLAUSIBLE_QUOTE_MS)
        .contains(&expires_at)
        .then_some(expires_at)
}

/// Converts a verified millisecond `PayQuote.expires_at` timestamp to Unix seconds,
/// returning `0` (expired) for zero, negative, or implausible non-millisecond values.
pub fn quote_expires_at_unix_secs(expires_at: i64) -> i64 {
    quote_expires_at_ms(expires_at).map_or(0, |ms| ms / 1_000)
}

pub fn format_eth_wei(raw: &str) -> String {
    let Ok(wei) = raw.trim().parse::<u128>() else {
        return "—".into();
    };
    if wei == 0 {
        return "0 ETH".into();
    }
    let whole = wei / 1_000_000_000_000_000_000;
    let frac = (wei % 1_000_000_000_000_000_000) / 1_000_000_000_000;
    if frac == 0 {
        if whole == 0 {
            "<0.000001 ETH".into()
        } else {
            format!("{whole} ETH")
        }
    } else {
        let s = format!("{frac:06}");
        format!("{whole}.{} ETH", s.trim_end_matches('0'))
    }
}

fn format_eth_wei_ceil(wei: u128) -> String {
    let micro = wei.div_ceil(1_000_000_000_000);
    let (whole, frac) = (micro / 1_000_000, micro % 1_000_000);
    if frac == 0 {
        format!("{whole} ETH")
    } else {
        let s = format!("{frac:06}");
        format!("{whole}.{} ETH", s.trim_end_matches('0'))
    }
}

pub(super) fn format_zkapi_expiry_short(expiry: u64, now_unix: u64) -> String {
    if expiry <= now_unix {
        return "Expired".into();
    }
    let rem = expiry.saturating_sub(now_unix);
    let days = rem / 86_400;
    let hours = (rem % 86_400) / 3_600;
    if days >= 2 {
        format!("Expires in {days}d")
    } else if days == 1 {
        format!("Expires in 1d {hours}h")
    } else if hours >= 1 {
        format!("Expires in {hours}h")
    } else {
        "Expires in <1h".into()
    }
}

pub fn format_zkapi_expiry_date(expiry: u64) -> Option<String> {
    if !is_plausible_expiry_unix(expiry) {
        return None;
    }
    let ts = i64::try_from(expiry).ok()?;
    let dt = DateTime::from_timestamp(ts, 0)?;
    Some(
        dt.with_timezone(&Local)
            .format("%b %-d, %Y %H:%M %Z")
            .to_string(),
    )
}

fn zkapi_care_path(data_dir: &Path) -> PathBuf {
    data_dir.join(ZKAPI_CARE_FILE)
}

pub(super) fn load_zkapi_care_overlay(data_dir: &Path, cfg: &mut CloakConfig) {
    let Some(care) = read_bounded_json_opt::<ZkApiCarePersisted>(
        &zkapi_care_path(data_dir),
        ZKAPI_CARE_MAX_BYTES,
        ZKAPI_CARE_FILE,
    ) else {
        return;
    };
    if let Some(auto) = care.auto_withdraw_before_expiry {
        cfg.auto_withdraw_before_expiry = auto;
    }
    if care.deposit_expires_cleared {
        cfg.deposit_expires = None;
    } else if let Some(exp) = care
        .deposit_expires
        .filter(|&ts| is_plausible_expiry_unix(ts))
    {
        cfg.deposit_expires = Some(exp);
    }
}

fn persist_zkapi_care_patch(
    data_dir: &Path,
    auto_withdraw: Option<bool>,
    deposit_expires: Option<Option<u64>>,
) -> Result<(), String> {
    let path = zkapi_care_path(data_dir);
    with_locked_gateway_file(&path, ZKAPI_CARE_FILE, || {
        let mut current = read_bounded_json_opt::<ZkApiCarePersisted>(
            &path,
            ZKAPI_CARE_MAX_BYTES,
            ZKAPI_CARE_FILE,
        )
        .unwrap_or_else(|| ZkApiCarePersisted {
            version: ZKAPI_CARE_VERSION,
            ..Default::default()
        });
        current.version = ZKAPI_CARE_VERSION;
        if let Some(enabled) = auto_withdraw {
            current.auto_withdraw_before_expiry = Some(enabled);
        }
        if let Some(exp_update) = deposit_expires {
            match exp_update {
                Some(ts) => {
                    current.deposit_expires = Some(ts);
                    current.deposit_expires_cleared = false;
                }
                None => {
                    current.deposit_expires = None;
                    current.deposit_expires_cleared = true;
                }
            }
        }
        let mut bytes = serde_json::to_vec_pretty(&current)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        bytes.push(b'\n');
        write_owner_only_atomically(&path, &bytes)
    })
    .map_err(|e| format!("Could not save {ZKAPI_CARE_FILE}: {e}"))
}

enum DiscoveredZkApiEndpoint {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(PathBuf, u64, u64),
}

impl DiscoveredZkApiEndpoint {
    fn key(&self) -> String {
        match self {
            Self::Tcp(addr) => format!("tcp:{addr}"),
            #[cfg(unix)]
            Self::Unix(p, dev, ino) => format!("unix:{}:{dev}:{ino}", p.display()),
        }
    }

    fn connect(self) -> Option<Arc<ZkApiClient>> {
        match self {
            Self::Tcp(addr) => ZkApiClient::connect_tcp(addr).ok().map(Arc::new),
            #[cfg(unix)]
            Self::Unix(path, _, _) => ZkApiClient::connect_unix(path).ok().map(Arc::new),
        }
    }
}

fn discover_zkapi_endpoint(
    data_dir: &Path,
    has_external_ro: bool,
) -> Option<DiscoveredZkApiEndpoint> {
    if let Ok(raw) = std::env::var("CLOAK_PAY_ADDR") {
        let trimmed = raw.trim();
        if let Ok(addr) = trimmed.parse::<SocketAddr>()
            && addr.ip().is_loopback()
        {
            return Some(DiscoveredZkApiEndpoint::Tcp(addr));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let unix_if_valid = |p: PathBuf| -> Option<DiscoveredZkApiEndpoint> {
            if !is_non_symlink_unix_socket(&p) {
                return None;
            }
            let meta = fs::symlink_metadata(&p).ok()?;
            Some(DiscoveredZkApiEndpoint::Unix(p, meta.dev(), meta.ino()))
        };
        if let Ok(raw) = std::env::var("CLOAK_PAY_SOCKET") {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && let Some(ep) = unix_if_valid(PathBuf::from(trimmed))
            {
                return Some(ep);
            }
        }
        if !has_external_ro
            && let Some(ep) = unix_if_valid(data_dir.join("run").join("cloak-pay.sock"))
        {
            return Some(ep);
        }
    }
    #[cfg(not(unix))]
    let _ = (data_dir, has_external_ro);
    None
}

fn resolve_discovered_zkapi_client(
    cache: &mut ZkApiRuntimeCache,
    data_dir: &Path,
    has_external_ro: bool,
) -> Option<Arc<ZkApiClient>> {
    let Some(endpoint) = discover_zkapi_endpoint(data_dir, has_external_ro) else {
        cache.discovered_zkapi = None;
        return None;
    };
    let key = endpoint.key();
    if let Some((cached_key, cached_client)) = cache.discovered_zkapi.as_ref()
        && cached_key == &key
    {
        return Some(Arc::clone(cached_client));
    }
    let client = endpoint.connect()?;
    cache.discovered_zkapi = Some((key, Arc::clone(&client)));
    Some(client)
}

fn discover_vm_sender_client(
    data_dir: &Path,
    has_external_ro: bool,
) -> Option<Arc<SenderSidecarClient>> {
    if let Ok(raw) = std::env::var("CLOAK_VM_SENDER_ADDR") {
        let trimmed = raw.trim();
        if let Ok(addr) = trimmed.parse::<SocketAddr>()
            && addr.ip().is_loopback()
            && let Ok(client) = SenderSidecarClient::connect_tcp(addr)
        {
            return Some(Arc::new(client));
        }
    }
    #[cfg(unix)]
    {
        if let Ok(raw) = std::env::var("CLOAK_VM_SENDER_SOCKET") {
            let p = PathBuf::from(raw.trim());
            if !raw.trim().is_empty()
                && is_non_symlink_unix_socket(&p)
                && let Ok(client) = SenderSidecarClient::connect_unix(p)
            {
                return Some(Arc::new(client));
            }
        }
        if !has_external_ro {
            let p = data_dir.join("run").join("cloak-vm-sender.sock");
            if is_non_symlink_unix_socket(&p)
                && let Ok(client) = SenderSidecarClient::connect_unix(p)
            {
                return Some(Arc::new(client));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (data_dir, has_external_ro);
    None
}

fn drop_inner_off_runtime(arc: Arc<Mutex<ServiceInner>>) {
    if Handle::try_current().is_ok()
        && let Ok(inner) = Arc::try_unwrap(arc)
    {
        let _ = std::thread::Builder::new()
            .name("cloak-inner-drop".into())
            .spawn(move || drop(inner));
    }
}

fn observed_wallet_expiry(wallet: &ZkApiWallet) -> Option<u64> {
    match wallet.state() {
        ZkApiState::None | ZkApiState::Taken => None,
        _ => wallet
            .view
            .wallet
            .note
            .as_ref()
            .map(|n| n.expiry_ts)
            .filter(|&ts| is_plausible_expiry_unix(ts))
            .or_else(|| {
                wallet
                    .view
                    .chain
                    .as_ref()
                    .and_then(|c| c.note.as_ref())
                    .map(|n| n.expiry_ts)
                    .filter(|&ts| is_plausible_expiry_unix(ts))
            }),
    }
}

fn short_of_fee(wallet: &ZkApiWallet, quote: &PayQuote) -> bool {
    let Ok(shortfall) = quote.shortfall_wei.trim().parse::<u128>() else {
        return true;
    };
    if shortfall > 0 {
        return true;
    }
    let bal = wallet
        .view
        .chain
        .as_ref()
        .and_then(|c| c.balance_wei.trim().parse::<u128>().ok())
        .or_else(|| wallet.funding.eth_balance.trim().parse::<u128>().ok());
    let fee = quote.required_fee_wei.trim().parse::<u128>().ok();
    match (bal, fee) {
        (Some(b), Some(f)) => b < f,
        _ => true,
    }
}

fn ensure_wallet_withdrawable(wallet: &ZkApiWallet) -> Result<(String, u64), String> {
    let allowed_state = match wallet.state() {
        ZkApiState::Ready => true,
        ZkApiState::Withdrawing { phase } => {
            matches!(phase.as_str(), "quoted" | "waiting_funds" | "reverted")
        }
        _ => false,
    };
    if !allowed_state {
        return Err(
            "No withdrawable active zkAPI deposit is currently ready. Refresh status first.".into(),
        );
    }
    let Some(chain) = wallet.view.chain.as_ref() else {
        return Err(
            "Could not verify on-chain zkAPI deposit status over Tor. Nothing was sent.".into(),
        );
    };
    if chain.paused {
        return Err("Deposits and withdrawals are paused by the zkAPI operator for now.".into());
    }
    if chain.note.as_ref().is_none_or(|n| n.status != "active") {
        return Err("This zkAPI deposit is no longer active on-chain.".into());
    }
    let funding_addr = wallet.funding.address.trim();
    if !is_valid_evm_address(funding_addr) {
        return Err("The zkAPI funding wallet address could not be verified.".into());
    }
    let note_id = wallet
        .view
        .wallet
        .note
        .as_ref()
        .map(|n| u64::from(n.note_id))
        .or(wallet.withdrawal.note_id)
        .ok_or_else(|| "Cloak hasn't loaded your zkAPI deposit note yet.".to_owned())?;
    Ok((funding_addr.to_owned(), note_id))
}

fn validate_withdrawal_quote(
    wallet: &ZkApiWallet,
    quote: &PayQuote,
    now_ms: i64,
) -> Result<(String, u64), String> {
    let (funding_addr, expected_note_id) = ensure_wallet_withdrawable(wallet)?;
    if quote.id.trim().is_empty() {
        return Err("The withdrawal quote had no quote ID. Nothing was sent.".into());
    }
    if quote.kind != "withdrawal" {
        return Err("Refused unexpected non-withdrawal quote. Nothing was sent.".into());
    }
    let Some(dest) = quote.destination.as_deref().map(str::trim) else {
        return Err("The withdrawal quote did not specify a recipient address.".into());
    };
    if !is_valid_evm_address(dest) || !dest.eq_ignore_ascii_case(&funding_addr) {
        return Err(
            "Refused withdrawal quote whose destination does not match your Cloak funding wallet."
                .into(),
        );
    }
    if quote.note_id != Some(expected_note_id) {
        return Err(
            "Refused withdrawal quote for a different deposit note. Refresh and try again.".into(),
        );
    }
    let Some(exp_ms) = quote_expires_at_ms(quote.expires_at) else {
        return Err("The withdrawal quote carried an invalid expiry timestamp.".into());
    };
    if exp_ms <= now_ms {
        return Err(
            "That 30-second quote was already expired. Nothing was sent. Get a new quote.".into(),
        );
    }
    if exp_ms > now_ms.saturating_add(MAX_QUOTE_TTL_MS) {
        return Err("Refused withdrawal quote with an unexpected expiry window.".into());
    }
    let principal = quote
        .principal_wei
        .trim()
        .parse::<u128>()
        .map_err(|_| "Could not verify withdrawal quote principal amount.".to_owned())?;
    if quote.amount > 0 && principal == 0 {
        return Err("Withdrawal quote principal amount was zero.".into());
    }
    if quote.required_fee_wei.trim().parse::<u128>().is_err()
        || quote.shortfall_wei.trim().parse::<u128>().is_err()
    {
        return Err("Could not verify withdrawal quote fee fields.".into());
    }
    Ok((funding_addr, expected_note_id))
}

fn wallet_state_keeps_pending_withdrawal(state: &ZkApiState) -> bool {
    match state {
        ZkApiState::Ready => true,
        ZkApiState::Withdrawing { phase } => {
            matches!(phase.as_str(), "quoted" | "waiting_funds" | "reverted")
        }
        _ => false,
    }
}

fn wallet_balance_wei_str(wallet: &ZkApiWallet) -> String {
    wallet
        .view
        .chain
        .as_ref()
        .map(|c| c.balance_wei.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| wallet.funding.eth_balance.clone())
}

impl DoorGatewayRuntime {
    fn is_session_locked(&self) -> bool {
        let Some(arc) = self.inner_weak.upgrade() else {
            return true;
        };
        let locked = lock_unpoison(&arc).meta.locked;
        drop_inner_off_runtime(arc);
        locked
    }

    fn is_chat_busy(&self) -> bool {
        let Some(arc) = self.inner_weak.upgrade() else {
            return true;
        };
        let busy = {
            let g = lock_unpoison(&arc);
            g.meta.locked || !g.workspace_agent.active_cancels.is_empty()
        };
        drop_inner_off_runtime(arc);
        busy
    }

    fn allow_zkapi_transport(&self, locked: bool) -> bool {
        if self.closed.load(Ordering::Acquire) || self.fixture_mode || locked {
            return false;
        }
        let st = lock_unpoison(&self.state);
        !st.offline
            && !st.suspended_by_lock
            && st.security_profile.allows_zkapi()
            && st.tor_available_flag
    }

    fn allow_vm_sender_transport(&self, locked: bool) -> bool {
        if self.closed.load(Ordering::Acquire) || self.fixture_mode || locked {
            return false;
        }
        let st = lock_unpoison(&self.state);
        !st.offline
            && !st.suspended_by_lock
            && st.security_profile.allows_any_cloud()
            && st.tor_available_flag
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn refresh_owned_guest(&self, allowed: bool) {
        let guest = {
            let cache = lock_unpoison(&self.zkapi_cache);
            if !allowed {
                cache.cancel_boot();
            }
            cache.guest.clone()
        };
        if let Some(vm) = guest {
            let cover = lock_unpoison(&self.state).policy.cover_traffic;
            if !allowed || !vm.is_current(self.discover_tor_proxy().as_deref(), cover) {
                let mut cache = lock_unpoison(&self.zkapi_cache);
                if cache
                    .guest
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &vm))
                {
                    cache.guest = None;
                }
            }
        }
    }

    pub(super) fn sync_guest_transports(&self) {
        self.sync_guest_transports_with_locked(self.is_session_locked());
    }

    pub(super) fn sync_guest_transports_with_locked(&self, locked: bool) {
        let zk_allowed = self.allow_zkapi_transport(locked);
        let vm_allowed = self.allow_vm_sender_transport(locked);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        self.refresh_owned_guest(zk_allowed);
        let (zk_client, manual_vm) = {
            let mut cache = lock_unpoison(&self.zkapi_cache);
            let manual_zk = cache.manual_zkapi.clone();
            let manual_vm = cache.manual_vm_sender.clone();
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            let (manual_zk, manual_vm) = if let Some(guest) = &cache.guest {
                (
                    manual_zk.or_else(|| Some(guest.payment.clone())),
                    manual_vm.or_else(|| Some(guest.sender.clone())),
                )
            } else {
                (manual_zk, manual_vm)
            };
            let zk_client = if zk_allowed {
                if let Some(c) = manual_zk {
                    cache.discovered_zkapi = None;
                    Some(c)
                } else {
                    resolve_discovered_zkapi_client(
                        &mut cache,
                        &self.data_dir,
                        self.has_external_readonly_host,
                    )
                }
            } else {
                cache.discovered_zkapi = None;
                None
            };
            let next_ptr = zk_client.as_ref().map(|c| Arc::as_ptr(c) as usize);
            let client_changed = cache.last_client_ptr != next_ptr;
            if !zk_allowed || next_ptr.is_none() || client_changed {
                cache.clear_live_client_state(client_changed);
            }
            cache.last_client_ptr = next_ptr;
            (zk_client, manual_vm)
        };
        let attached = zk_client.is_some();
        self.composite.set_zkapi_client(zk_client);
        self.zkapi_client_attached
            .store(attached, Ordering::Release);

        let vm_client = if vm_allowed {
            manual_vm.or_else(|| {
                discover_vm_sender_client(&self.data_dir, self.has_external_readonly_host)
            })
        } else {
            None
        };
        self.composite.set_vm_sender_client(vm_client);
    }

    pub(super) fn detach_guest_transports(&self) {
        self.composite.set_zkapi_client(None);
        self.composite.set_vm_sender_client(None);
        self.zkapi_client_attached.store(false, Ordering::Release);
        let mut cache = lock_unpoison(&self.zkapi_cache);
        cache.discovered_zkapi = None;
        cache.clear_live_client_state(false);
        cache.last_client_ptr = None;
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            cache.cancel_boot();
            let retired = cache.guest.take();
            drop(cache);
            drop(retired);
        }
    }

    pub(super) fn on_zkapi_lifecycle_change(&self) {
        self.sync_guest_transports();
        self.sync_door_config_and_readiness();
        self.zkapi_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn sync_observed_deposit_expiry(&self, wallet: &ZkApiWallet) {
        let next = observed_wallet_expiry(wallet);
        let prev = self.door_state.config().deposit_expires;
        if prev == next {
            return;
        }
        let updated = self.door_state.update_config(|c| c.deposit_expires = next);
        self.composite.sync_from_config(&updated);
        if !self.is_readonly_or_closed() {
            let _io = lock_unpoison(&self.policy_io_lock);
            let err = persist_zkapi_care_patch(&self.data_dir, None, Some(next)).err();
            lock_unpoison(&self.zkapi_cache).persistence_error = err;
        }
        self.zkapi_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn record_wallet_observation_if_current(
        &self,
        expected_epoch: u64,
        expected_client_ptr: usize,
        wallet: ZkApiWallet,
    ) -> bool {
        if self.closed.load(Ordering::Acquire) || self.is_session_locked() {
            return false;
        }
        let keep_pending = wallet_state_keeps_pending_withdrawal(&wallet.state());
        let accepted = {
            let mut cache = lock_unpoison(&self.zkapi_cache);
            if cache.epoch != expected_epoch || cache.last_client_ptr != Some(expected_client_ptr) {
                false
            } else {
                cache.wallet = Some(wallet.clone());
                cache.last_checked_unix = Some(Utc::now().timestamp());
                if !keep_pending
                    && cache
                        .pending_withdrawal
                        .as_ref()
                        .is_some_and(|p| !p.in_flight)
                {
                    cache.pending_withdrawal = None;
                }
                true
            }
        };
        if accepted {
            self.sync_observed_deposit_expiry(&wallet);
        }
        accepted
    }

    fn current_zkapi_epoch_for(&self, client: &Arc<ZkApiClient>) -> Option<(u64, usize)> {
        let ptr = Arc::as_ptr(client) as usize;
        let cache = lock_unpoison(&self.zkapi_cache);
        (cache.last_client_ptr == Some(ptr)).then_some((cache.epoch, ptr))
    }

    fn try_begin_zkapi_op(
        self: &Arc<Self>,
        client: &Arc<ZkApiClient>,
        is_auto: bool,
    ) -> Result<(ZkApiOpGuard, watch::Receiver<bool>, u64, usize), String> {
        let ptr = Arc::as_ptr(client) as usize;
        let mut cache = lock_unpoison(&self.zkapi_cache);
        if cache.last_client_ptr != Some(ptr) {
            return Err("The zkAPI payment service connection changed. Try again.".into());
        }
        if cache.op_in_flight {
            return Err(
                "Another zkAPI check or withdrawal is already in progress. Wait a moment or cancel it."
                    .into(),
            );
        }
        if is_auto && cache.pending_withdrawal.is_some() {
            return Err("A manual withdrawal review is already open.".into());
        }
        let (tx, rx) = watch::channel(false);
        cache.op_in_flight = true;
        cache.op_is_auto = is_auto;
        cache.op_cancel = Some(tx);
        let epoch = cache.epoch;
        Ok((
            ZkApiOpGuard {
                rt: Arc::clone(self),
                op_epoch: epoch,
            },
            rx,
            epoch,
            ptr,
        ))
    }

    fn set_auto_withdraw_note(&self, note: Option<String>) {
        lock_unpoison(&self.zkapi_cache).last_auto_withdraw_note = note;
        self.notify_ui();
    }

    /// Background opt-in pre-expiry withdrawal guard (1772 parity). Defaults OFF;
    /// never submits unless explicitly enabled, within 3 days of a plausible expiry,
    /// Tor + `cloak-pay` are live, no chat/Door/manual op is active, on-chain note is
    /// verified active and unpaused, gas reserve is sufficient, and quote validation passes.
    pub(super) fn resume_zkapi_expiry_guard(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut nudge = self.zkapi_nudge_tx.subscribe();
        self.runtime_handle.spawn(async move {
            let mut interval = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(15),
                EXPIRY_GUARD_INTERVAL,
            );
            interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    res = nudge.changed() => {
                        if res.is_err() {
                            break;
                        }
                    }
                }
                let Some(rt) = weak.upgrade() else { break };
                if rt.closed.load(Ordering::Acquire) {
                    break;
                }
                rt.run_zkapi_expiry_guard_step().await;
            }
        });
    }

    async fn run_zkapi_expiry_guard_step(self: &Arc<Self>) {
        if self.is_readonly_or_closed()
            || self.fixture_mode
            || !self.allow_zkapi_transport(self.is_session_locked())
            || self.discover_tor_proxy().is_none()
        {
            return;
        }
        self.sync_guest_transports();
        let cfg = self.door_state.config();
        let now_unix = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
        let Some(expiry) = cfg
            .deposit_expires
            .filter(|&ts| is_plausible_expiry_unix(ts))
        else {
            return;
        };
        if !cfg.auto_withdraw_before_expiry
            || now_unix < expiry.saturating_sub(AUTO_WITHDRAW_LEAD_SECS)
        {
            return;
        }
        let Some(client) = self.composite.zkapi_client() else {
            self.set_auto_withdraw_note(Some(
                "Auto-withdraw is on, but no zkAPI payment service (`cloak-pay`) is connected."
                    .into(),
            ));
            return;
        };
        if self.is_chat_busy() || client.has_active_requests() {
            return;
        }
        {
            let mut cache = lock_unpoison(&self.zkapi_cache);
            if cache.auto_state.attempted_expiry == Some(expiry)
                || cache.op_in_flight
                || cache.pending_withdrawal.is_some()
            {
                return;
            }
            if cache.auto_state.deferred_expiry == Some(expiry)
                && let Some(deferred_at) = cache.auto_state.deferred_at
            {
                let live_bal = cache
                    .wallet
                    .as_ref()
                    .map(|w| w.funding.eth_balance.as_str());
                let bal_changed = live_bal.is_some()
                    && cache.auto_state.deferred_balance_wei.as_deref() != live_bal;
                if bal_changed {
                    cache.auto_state.clear_deferral();
                } else if deferred_at.elapsed() < AUTO_WITHDRAW_DEFERRAL_COOLDOWN {
                    return;
                }
            }
        }
        let Ok((_op_guard, stop_rx, epoch, client_ptr)) = self.try_begin_zkapi_op(&client, true)
        else {
            return;
        };
        let Ok(wallet) = client.read_wallet_until(stop_rx.clone()).await else {
            return;
        };
        if !self.record_wallet_observation_if_current(epoch, client_ptr, wallet.clone()) {
            return;
        }
        if wallet.state() != ZkApiState::Ready
            || !wallet.view.wallet.has_note
            || wallet.view.wallet.pending_request
            || observed_wallet_expiry(&wallet) != Some(expiry)
            || self.is_chat_busy()
            || client.has_active_requests()
        {
            return;
        }
        let Some(chain) = wallet.view.chain.as_ref() else {
            return;
        };
        if chain.paused {
            {
                let mut c = lock_unpoison(&self.zkapi_cache);
                c.auto_state.deferred_expiry = Some(expiry);
                c.auto_state.deferred_at = Some(Instant::now());
            }
            self.set_auto_withdraw_note(Some(
                "zkAPI withdrawals are temporarily paused by the operator. Check before expiry."
                    .into(),
            ));
            return;
        }
        if chain.note.as_ref().is_none_or(|n| n.status != "active") {
            return;
        }
        let estimate = client
            .estimate_withdrawal_fee_until(stop_rx.clone())
            .await
            .ok();
        let still_ok = |rt: &DoorGatewayRuntime| -> bool {
            let live_cfg = rt.door_state.config();
            let epoch_ok = {
                let c = lock_unpoison(&rt.zkapi_cache);
                c.epoch == epoch && c.last_client_ptr == Some(client_ptr)
            };
            let same_client = rt
                .composite
                .zkapi_client()
                .is_some_and(|c| Arc::ptr_eq(&c, &client));
            live_cfg.auto_withdraw_before_expiry
                && live_cfg.deposit_expires == Some(expiry)
                && rt.allow_zkapi_transport(rt.is_session_locked())
                && rt.discover_tor_proxy().is_some()
                && !rt.is_chat_busy()
                && !client.has_active_requests()
                && epoch_ok
                && same_client
        };
        if !still_ok(self) {
            return;
        }
        let record_deferral = |bal: Option<String>| {
            let mut c = lock_unpoison(&self.zkapi_cache);
            c.auto_state.deferred_expiry = Some(expiry);
            c.auto_state.deferred_at = Some(Instant::now());
            c.auto_state.deferred_balance_wei = bal;
        };
        match estimate.as_ref() {
            None => {
                record_deferral(Some(wallet.funding.eth_balance.clone()));
                let should_notify = {
                    let mut c = lock_unpoison(&self.zkapi_cache);
                    if c.auto_state.notified_estimate_err_expiry != Some(expiry) {
                        c.auto_state.notified_estimate_err_expiry = Some(expiry);
                        true
                    } else {
                        false
                    }
                };
                if should_notify {
                    self.set_auto_withdraw_note(Some(
                        "Gas estimate unavailable. Cloak will retry. You can also withdraw manually.".into(),
                    ));
                }
                return;
            }
            Some(est) => match est.shortfall_wei.trim().parse::<u128>() {
                Ok(0) => {}
                Ok(shortfall) => {
                    record_deferral(Some(est.balance_wei.clone()));
                    let should_notify = {
                        let mut c = lock_unpoison(&self.zkapi_cache);
                        if c.auto_state.notified_shortfall_expiry != Some(expiry) {
                            c.auto_state.notified_shortfall_expiry = Some(expiry);
                            true
                        } else {
                            false
                        }
                    };
                    if should_notify {
                        self.set_auto_withdraw_note(Some(format!(
                            "Add at least {} more for Ethereum gas before automatic withdrawal can run.",
                            format_eth_wei_ceil(shortfall)
                        )));
                    }
                    return;
                }
                Err(_) => {
                    record_deferral(Some(wallet.funding.eth_balance.clone()));
                    self.set_auto_withdraw_note(Some(
                        "Could not verify Ethereum gas shortfall for automatic withdrawal. Withdraw manually before expiry.".into(),
                    ));
                    return;
                }
            },
        }
        lock_unpoison(&self.zkapi_cache).auto_state.clear_deferral();
        let Ok(quote) = client
            .quote_withdrawal_until(&wallet, stop_rx.clone())
            .await
        else {
            record_deferral(estimate.as_ref().map(|e| e.balance_wei.clone()));
            self.set_auto_withdraw_note(Some(
                "Could not prepare an automatic withdrawal quote. Withdraw manually before expiry."
                    .into(),
            ));
            return;
        };
        let now_ms = Utc::now().timestamp_millis();
        if validate_withdrawal_quote(&wallet, &quote, now_ms).is_err()
            || short_of_fee(&wallet, &quote)
        {
            record_deferral(estimate.as_ref().map(|e| e.balance_wei.clone()));
            self.set_auto_withdraw_note(Some(
                "Automatic withdrawal could not pass fee or recipient verification. Open Anon Inference to withdraw manually.".into(),
            ));
            return;
        }
        let Some(exp_ms) = quote_expires_at_ms(quote.expires_at) else {
            return;
        };
        if !still_ok(self) || Utc::now().timestamp_millis() >= exp_ms {
            return;
        }
        match client.approve_withdrawal(&quote.id).await {
            Ok(status) if status.phase != "waiting_funds" => {
                {
                    let mut c = lock_unpoison(&self.zkapi_cache);
                    c.auto_state.attempted_expiry = Some(expiry);
                    c.auto_state.clear_deferral();
                }
                self.set_auto_withdraw_note(Some(format!(
                    "Automatic pre-expiry withdrawal submitted ({}).",
                    status.phase
                )));
                if let Ok((refreshed, _)) = client.follow_wallet_until(false, stop_rx).await {
                    let _ = self.record_wallet_observation_if_current(epoch, client_ptr, refreshed);
                }
            }
            Err(err) if approve_outcome_ambiguous(&err) => {
                // Never implicitly repeat approval after an ambiguous network drop.
                {
                    let mut c = lock_unpoison(&self.zkapi_cache);
                    c.auto_state.attempted_expiry = Some(expiry);
                    c.auto_state.clear_deferral();
                }
                self.set_auto_withdraw_note(Some(
                    "Withdrawal may have been sent. Refresh Anon Inference before retrying.".into(),
                ));
            }
            _ => {
                record_deferral(estimate.as_ref().map(|e| e.balance_wei.clone()));
                self.set_auto_withdraw_note(Some(
                    "Automatic withdrawal needs your attention before the 30-day deposit expires."
                        .into(),
                ));
            }
        }
    }
}

impl ServiceInner {
    /// Lock-safe guest transport discovery for callers already holding `ServiceInner`.
    pub(crate) fn probe_guest_transports(&self) -> (bool, bool) {
        let Some(rt) = self.door_gateway.get() else {
            return (false, false);
        };
        rt.sync_guest_transports_with_locked(self.meta.locked);
        (
            rt.composite.vm_sender_client().is_some(),
            rt.composite.zkapi_client().is_some(),
        )
    }
}

impl DesktopService {
    /// Attaches or detaches a genuine zkAPI (`cloak-pay`) client and synchronizes readiness.
    pub fn attach_zkapi_client(&self, client: Option<Arc<ZkApiClient>>) {
        let rt = self.door_rt();
        lock_unpoison(&rt.zkapi_cache).manual_zkapi = client;
        rt.on_zkapi_lifecycle_change();
        rt.notify_ui();
    }

    /// Attaches or detaches a genuine Sealed VM guest `cloak-sender` client.
    pub fn attach_vm_sender_client(&self, client: Option<Arc<SenderSidecarClient>>) {
        let rt = self.door_rt();
        lock_unpoison(&rt.zkapi_cache).manual_vm_sender = client;
        rt.sync_guest_transports();
        rt.notify_ui();
    }

    pub(crate) fn sync_and_get_zkapi_client(&self) -> Option<Arc<ZkApiClient>> {
        let rt = self.door_rt();
        rt.sync_guest_transports();
        rt.composite.zkapi_client()
    }

    pub(crate) fn sync_and_get_vm_sender_client(&self) -> Option<Arc<SenderSidecarClient>> {
        let rt = self.door_rt();
        rt.sync_guest_transports();
        rt.composite.vm_sender_client()
    }

    /// Strictly side-effect-free snapshot of zkAPI connection, persisted deposit expiry,
    /// persisted `auto_withdraw_before_expiry` setting, and last observed live wallet.
    pub fn zkapi_deposit_snapshot(&self) -> ZkApiDepositSnapshot {
        let rt = self.door_rt();
        let platform_supported = zkapi_supported_on_platform(PlatformKind::current());
        let locked = self.lock_inner().meta.locked;
        let cfg = rt.door_state.config();
        let client_attached =
            !locked && !rt.fixture_mode && rt.zkapi_client_attached.load(Ordering::Acquire);
        let (wallet, last_checked_unix, last_auto_withdraw_note, persistence_error) = {
            let cache = lock_unpoison(&rt.zkapi_cache);
            if locked {
                (None, None, None, cache.persistence_error.clone())
            } else {
                (
                    cache.wallet.clone(),
                    cache.last_checked_unix,
                    cache.last_auto_withdraw_note.clone(),
                    cache.persistence_error.clone(),
                )
            }
        };
        let wallet_state = wallet.as_ref().map(ZkApiWallet::state);
        let deposit_expires = wallet
            .as_ref()
            .and_then(observed_wallet_expiry)
            .or_else(|| {
                cfg.deposit_expires
                    .filter(|&ts| is_plausible_expiry_unix(ts))
            });
        let missing_helper_note = (!client_attached).then(|| MISSING_ZKAPI_HELPER_NOTE.to_owned());
        ZkApiDepositSnapshot {
            platform_supported,
            can_start_on_mac: cfg!(all(target_os = "macos", target_arch = "aarch64"))
                && !rt.is_readonly_or_closed()
                && !client_attached
                && !locked,
            client_attached,
            auto_withdraw_before_expiry: cfg.auto_withdraw_before_expiry,
            deposit_expires,
            wallet,
            wallet_state,
            last_checked_unix,
            last_auto_withdraw_note,
            missing_helper_note,
            persistence_error,
        }
    }

    /// Cancels any active pre-submit zkAPI check/quote RPC and clears any unsubmitted
    /// withdrawal review bound to this service. Never interrupts an already-submitted broadcast.
    pub fn zkapi_cancel_pending_op(&self) {
        let rt = self.door_rt();
        let mut cache = lock_unpoison(&rt.zkapi_cache);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        cache.cancel_boot();
        let approving_now = cache
            .pending_withdrawal
            .as_ref()
            .is_some_and(|p| p.in_flight);
        if !approving_now {
            cache.cancel_active_pre_submit_op();
            cache.pending_withdrawal = None;
        }
    }

    /// Persists the opt-in `auto_withdraw_before_expiry` preference cleanly across relaunch.
    pub fn zkapi_set_auto_withdraw(&self, enabled: bool) -> Result<ZkApiDepositSnapshot, String> {
        let rt = self.door_rt();
        if self.lock_inner().meta.locked {
            return Err("Unlock Cloak before changing automatic withdrawal settings.".into());
        }
        if rt.is_readonly_or_closed() || rt.fixture_mode {
            return Err("Automatic withdrawal settings cannot be changed in this session.".into());
        }
        {
            let _io = lock_unpoison(&rt.policy_io_lock);
            persist_zkapi_care_patch(&rt.data_dir, Some(enabled), None)?;
        }
        let updated = rt
            .door_state
            .update_config(|c| c.auto_withdraw_before_expiry = enabled);
        rt.composite.sync_from_config(&updated);
        {
            let mut cache = lock_unpoison(&rt.zkapi_cache);
            cache.persistence_error = None;
            if !enabled {
                if cache.op_is_auto {
                    cache.cancel_active_pre_submit_op();
                }
                cache.auto_state.reset_notifications_and_deferral();
                cache.last_auto_withdraw_note = None;
            }
        }
        rt.zkapi_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
        rt.notify_ui();
        Ok(self.zkapi_deposit_snapshot())
    }

    fn check_zkapi_access(&self) -> Result<Arc<DoorGatewayRuntime>, String> {
        let rt = self.door_rt();
        if self.lock_inner().meta.locked {
            return Err("Unlock Cloak to inspect or manage your Anon Inference deposit.".into());
        }
        if rt.closed.load(Ordering::Acquire) || rt.fixture_mode {
            return Err("Anon Inference is unavailable in this session.".into());
        }
        let tor_flag = {
            let st = lock_unpoison(&rt.state);
            if st.offline {
                return Err(
                    "Cloak is in Offline Session. Go online with Tor to use Anon Inference.".into(),
                );
            }
            if !st.security_profile.allows_zkapi() {
                return Err(
                    "In Connections, select Anon only or Normal Web for Anon Inference.".into(),
                );
            }
            st.tor_available_flag
        };
        if !tor_flag || rt.discover_tor_proxy().is_none() {
            return Err(
                "Anon Inference requires a live Tor circuit. Start managed Tor in Settings first."
                    .into(),
            );
        }
        rt.sync_guest_transports();
        rt.sync_door_config_and_readiness();
        Ok(rt)
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    async fn start_payment_guest_if_needed(&self) -> Result<(), String> {
        let rt = self.check_zkapi_access()?;
        if rt.composite.zkapi_client().is_some() {
            return Ok(());
        }
        let session = || {
            let g = self.lock_inner();
            (
                g.meta.service_generation,
                g.meta.policy_epoch,
                g.meta.locked,
                rt.tor_gen.load(Ordering::Acquire),
            )
        };
        let before = session();
        let canceled = Arc::new(AtomicBool::new(false));
        {
            let mut cache = lock_unpoison(&rt.zkapi_cache);
            if cache.booting.is_some() {
                return Err("Anon Inference is already starting.".into());
            }
            cache.booting = Some(canceled.clone());
        }
        let runtime = rt.clone();
        let token = canceled.clone();
        let guest = tokio::task::spawn_blocking(move || {
            super::sealed_guest::SealedGuest::start(&runtime, &token)
        })
        .await
        .map_err(|_| "Couldn’t start Anon Inference.".to_string())
        .and_then(|g| g);
        let allowed = before == session() && rt.allow_zkapi_transport(rt.is_session_locked());
        {
            let mut cache = lock_unpoison(&rt.zkapi_cache);
            cache.booting = None;
            if !allowed || canceled.load(Ordering::Acquire) || cache.last_client_ptr.is_some() {
                return Err("Anon Inference startup canceled.".into());
            }
            cache.guest = Some(Arc::new(guest?));
        }
        rt.on_zkapi_lifecycle_change();
        Ok(())
    }

    fn require_live_zkapi_client(&self) -> Result<Arc<ZkApiClient>, String> {
        self.check_zkapi_access()?
            .composite
            .zkapi_client()
            .ok_or_else(|| MISSING_ZKAPI_HELPER_NOTE.to_owned())
    }

    /// Probes the attached `cloak-pay` service over Tor (`list_models` + `follow_wallet(false)`).
    pub async fn zkapi_probe_live(&self) -> Result<(String, Option<String>), String> {
        let client = self.require_live_zkapi_client()?;
        let rt = self.door_rt();
        let Some((epoch, client_ptr)) = rt.current_zkapi_epoch_for(&client) else {
            return Err("The Anon Inference payment service disconnected before probing.".into());
        };
        let models_raw = client
            .list_models()
            .await
            .map_err(|e| read_stop_words(&e))?;
        let model_count = serde_json::from_slice::<Value>(&models_raw)
            .ok()
            .and_then(|v| v.get("data")?.as_array().map(Vec::len));
        let (wallet, follow_stop) = client
            .follow_wallet(false)
            .await
            .map_err(|e| read_stop_words(&e))?;
        if rt.record_wallet_observation_if_current(epoch, client_ptr, wallet.clone()) {
            rt.notify_ui();
        }
        if let Some(stop) = follow_stop {
            return Err(read_stop_words(&stop));
        }
        let summary = match model_count {
            Some(n) => format!("Anon Inference payment service connected · {n} model(s) (via Tor)"),
            None => "Anon Inference payment service connected (via Tor)".into(),
        };
        let state_lbl = format!("{:?}", wallet.state());
        let detail = format!(
            "Wallet {} · ETH {} · State {state_lbl}",
            wallet.funding.address,
            format_eth_wei(&wallet_balance_wei_str(&wallet)),
        );
        Ok((summary, Some(detail)))
    }

    /// Refreshes zkAPI wallet & deposit status (`retry = true` attempts recovery of reverted steps).
    pub fn zkapi_refresh_wallet_async(
        &self,
        retry: bool,
    ) -> smol::channel::Receiver<Result<ZkApiDepositSnapshot, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let res = async {
                let s = svc.get();
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                s.start_payment_guest_if_needed().await?;
                let client = s.require_live_zkapi_client()?;
                let rt = s.door_rt();
                let (_op_guard, stop_rx, epoch, client_ptr) =
                    rt.try_begin_zkapi_op(&client, false)?;
                let (wallet, follow_stop) = client
                    .follow_wallet_until(retry, stop_rx)
                    .await
                    .map_err(|e| read_stop_words(&e))?;
                if !rt.record_wallet_observation_if_current(epoch, client_ptr, wallet) {
                    return Err(
                        "Anon Inference session changed before status refresh completed.".into(),
                    );
                }
                rt.notify_ui();
                if let Some(stop) = follow_stop {
                    return Err(read_stop_words(&stop));
                }
                Ok(s.zkapi_deposit_snapshot())
            }
            .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    /// Estimates Ethereum gas fee for withdrawing the active zkAPI deposit (sends nothing on-chain).
    pub fn zkapi_estimate_withdrawal_fee_async(
        &self,
    ) -> smol::channel::Receiver<Result<WithdrawalFeeEstimate, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let res = async {
                let s = svc.get();
                let client = s.require_live_zkapi_client()?;
                let rt = s.door_rt();
                let (_op_guard, stop_rx, epoch, client_ptr) =
                    rt.try_begin_zkapi_op(&client, false)?;
                let wallet = client
                    .read_wallet_until(stop_rx.clone())
                    .await
                    .map_err(|e| press_stop_words(PayPress::Quote, &e))?;
                if !rt.record_wallet_observation_if_current(epoch, client_ptr, wallet.clone()) {
                    return Err("zkAPI session changed before fee estimate completed.".into());
                }
                rt.notify_ui();
                let _ = ensure_wallet_withdrawable(&wallet)?;
                client
                    .estimate_withdrawal_fee_until(stop_rx)
                    .await
                    .map_err(|e| press_stop_words(PayPress::Quote, &e))
            }
            .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    /// Requests a fresh 30-second withdrawal quote, verifies recipient/note/fee/expiry invariants,
    /// and binds the reviewed quote inside `DoorGatewayRuntime` for owner-verified approval.
    pub fn zkapi_quote_withdrawal_async(
        &self,
    ) -> smol::channel::Receiver<Result<ZkApiWithdrawalQuoteView, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let res = async {
                let s = svc.get();
                let (service_generation, policy_epoch) = {
                    let g = s.lock_inner();
                    if g.meta.locked {
                        return Err("Unlock Cloak to review a zkAPI withdrawal.".into());
                    }
                    (g.meta.service_generation, g.meta.policy_epoch)
                };
                let client = s.require_live_zkapi_client()?;
                let rt = s.door_rt();
                let (_op_guard, stop_rx, epoch, client_ptr) =
                    rt.try_begin_zkapi_op(&client, false)?;
                let (wallet, follow_stop) = client
                    .follow_wallet_until(false, stop_rx.clone())
                    .await
                    .map_err(|e| press_stop_words(PayPress::Quote, &e))?;
                if !rt.record_wallet_observation_if_current(epoch, client_ptr, wallet.clone()) {
                    return Err("zkAPI session changed while loading deposit state.".into());
                }
                rt.notify_ui();
                if let Some(stop) = follow_stop {
                    return Err(press_stop_words(PayPress::Quote, &stop));
                }
                let _ = ensure_wallet_withdrawable(&wallet)?;
                let is_retry = wallet.withdrawal.phase == "reverted";
                let quote = client
                    .quote_withdrawal_until(&wallet, stop_rx)
                    .await
                    .map_err(|e| press_stop_words(PayPress::Quote, &e))?;
                let (funding_address, note_id) =
                    validate_withdrawal_quote(&wallet, &quote, Utc::now().timestamp_millis())?;
                {
                    let g = s.lock_inner();
                    if g.meta.locked
                        || g.meta.service_generation != service_generation
                        || g.meta.policy_epoch != policy_epoch
                    {
                        return Err(
                            "Session or privacy posture changed while quoting. Nothing was sent."
                                .into(),
                        );
                    }
                }
                let is_short = short_of_fee(&wallet, &quote);
                {
                    let mut cache = lock_unpoison(&rt.zkapi_cache);
                    if cache.epoch != epoch || cache.last_client_ptr != Some(client_ptr) {
                        return Err(
                            "zkAPI connection changed while quoting. Nothing was sent.".into()
                        );
                    }
                    cache.pending_withdrawal = Some(PendingZkApiWithdrawal {
                        quote: quote.clone(),
                        funding_address,
                        note_id,
                        short_of_fee: is_short,
                        service_generation,
                        policy_epoch,
                        zkapi_epoch: epoch,
                        client_ptr,
                        in_flight: false,
                    });
                }
                Ok(ZkApiWithdrawalQuoteView {
                    quote,
                    wallet_balance_wei: wallet_balance_wei_str(&wallet),
                    short_of_fee: is_short,
                    is_retry,
                    service_generation,
                    policy_epoch,
                })
            }
            .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    /// Confirms the server-bound reviewed zkAPI withdrawal quote after fresh OS owner presence
    /// verification, revalidating recipient, note, fee, expiry, lock/posture, and live Tor transport.
    /// Error tuple: `(stale_quote, ambiguous_submitted, message)`.
    pub fn zkapi_approve_withdrawal_async(
        &self,
        quote_id: String,
        expires_at: i64,
        expected_generation: u64,
        expected_policy_epoch: u64,
    ) -> smol::channel::Receiver<Result<ZkApiWithdrawOutcome, (bool, bool, String)>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let res = async {
                let s = svc.get();
                let rt = s.door_rt();
                let pre_client = s
                    .require_live_zkapi_client()
                    .map_err(|msg| (false, false, msg))?;
                let pre_client_ptr = Arc::as_ptr(&pre_client) as usize;
                let (pending, _op_guard) = {
                    let mut cache = lock_unpoison(&rt.zkapi_cache);
                    if cache.op_in_flight {
                        return Err((
                            false,
                            false,
                            "Another zkAPI operation is already in progress.".into(),
                        ));
                    }
                    let epoch = cache.epoch;
                    let client_matches = cache.last_client_ptr == Some(pre_client_ptr);
                    let Some(p) = cache.pending_withdrawal.as_mut() else {
                        return Err((
                            true,
                            false,
                            "No reviewed withdrawal quote is active. Get a new quote to try again."
                                .into(),
                        ));
                    };
                    if p.in_flight {
                        return Err((
                            false,
                            false,
                            "This withdrawal is already being confirmed.".into(),
                        ));
                    }
                    if p.quote.id != quote_id
                        || p.quote.expires_at != expires_at
                        || p.service_generation != expected_generation
                        || p.policy_epoch != expected_policy_epoch
                        || p.zkapi_epoch != epoch
                        || p.client_ptr != pre_client_ptr
                        || !client_matches
                    {
                        cache.pending_withdrawal = None;
                        return Err((
                            true,
                            false,
                            "That withdrawal quote no longer matches the active wallet or session. Get a new quote."
                                .into(),
                        ));
                    }
                    if p.short_of_fee {
                        return Err((
                            false,
                            false,
                            "Not enough ETH in this wallet to cover Ethereum Mainnet withdrawal gas. Add ETH, then try again."
                                .into(),
                        ));
                    }
                    let Some(exp_ms) = quote_expires_at_ms(p.quote.expires_at) else {
                        cache.pending_withdrawal = None;
                        return Err((
                            true,
                            false,
                            "That withdrawal quote had an invalid expiry. Get a new quote.".into(),
                        ));
                    };
                    if Utc::now().timestamp_millis() >= exp_ms {
                        cache.pending_withdrawal = None;
                        return Err((
                            true,
                            false,
                            "That 30-second quote expired before it went out. Nothing was sent. Get a new quote to try again.".into(),
                        ));
                    }
                    p.in_flight = true;
                    let cloned = p.clone();
                    cache.op_in_flight = true;
                    cache.op_is_auto = false;
                    let guard = ZkApiOpGuard {
                        rt: Arc::clone(&rt),
                        op_epoch: cloned.zkapi_epoch,
                    };
                    (cloned, guard)
                };
                {
                    let g = s.lock_inner();
                    if g.meta.locked
                        || g.meta.service_generation != pending.service_generation
                        || g.meta.policy_epoch != pending.policy_epoch
                    {
                        lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                        return Err((
                            true,
                            false,
                            "Your session or privacy posture changed before withdrawal approval. Review a new quote.".into(),
                        ));
                    }
                }
                let reason = format!(
                    "Approve zkAPI withdrawal of {} (note #{}, max gas {}) to your Cloak funding wallet {}",
                    format_eth_wei(&pending.quote.principal_wei),
                    pending.note_id,
                    format_eth_wei(&pending.quote.required_fee_wei),
                    pending.funding_address,
                );
                let svc_presence = svc.clone();
                let gen_for_presence = pending.service_generation;
                let evidence = tokio::task::spawn_blocking(move || {
                    svc_presence
                        .get()
                        .request_owner_presence(&reason, gen_for_presence)
                })
                .await
                .map_err(|_| (false, false, "Verification cancelled. Nothing was sent.".into()))?
                .map_err(|_| (false, false, "Verification cancelled. Nothing was sent.".into()))?;
                {
                    let mut g = s.lock_inner();
                    if g.meta.locked
                        || g.meta.service_generation != pending.service_generation
                        || g.meta.policy_epoch != pending.policy_epoch
                        || !s.presence_authorized(&g, &evidence)
                        || !g.pending_presence_nonces.remove(&evidence.nonce)
                    {
                        lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                        return Err((
                            true,
                            false,
                            "Verification expired or session changed. Nothing was sent.".into(),
                        ));
                    }
                }
                let post_client = s.require_live_zkapi_client().map_err(|msg| {
                    lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                    (true, false, msg)
                })?;
                let post_client_ptr = Arc::as_ptr(&post_client) as usize;
                let still_bound = {
                    let cache = lock_unpoison(&rt.zkapi_cache);
                    cache.epoch == pending.zkapi_epoch
                        && cache.last_client_ptr == Some(pending.client_ptr)
                        && post_client_ptr == pending.client_ptr
                        && cache.pending_withdrawal.as_ref().is_some_and(|p| {
                            p.quote.id == pending.quote.id
                                && p.in_flight
                                && p.zkapi_epoch == pending.zkapi_epoch
                        })
                };
                if !still_bound {
                    lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                    return Err((
                        true,
                        false,
                        "zkAPI connection or wallet changed during verification. Nothing was sent. Get a new quote."
                            .into(),
                    ));
                }
                let Some(exp_ms) = quote_expires_at_ms(pending.quote.expires_at) else {
                    lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                    return Err((
                        true,
                        false,
                        "That 30-second quote expired during verification. Nothing was sent. Get a new quote to try again.".into(),
                    ));
                };
                if Utc::now().timestamp_millis() >= exp_ms {
                    lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                    return Err((
                        true,
                        false,
                        "That 30-second quote expired during verification. Nothing was sent. Get a new quote to try again.".into(),
                    ));
                }
                let approve_res = post_client.approve_withdrawal(&pending.quote.id).await;
                // Consume the single-use quote regardless of outcome once broadcast is attempted.
                lock_unpoison(&rt.zkapi_cache).pending_withdrawal = None;
                let status = approve_res.map_err(|err| {
                    let stale = quote_went_stale(&err);
                    let ambiguous = approve_outcome_ambiguous(&err);
                    if ambiguous
                        && let Some(exp) = rt
                            .door_state
                            .config()
                            .deposit_expires
                            .filter(|&ts| is_plausible_expiry_unix(ts))
                    {
                        lock_unpoison(&rt.zkapi_cache).auto_state.attempted_expiry = Some(exp);
                    }
                    (stale, ambiguous, press_stop_words(PayPress::Approve, &err))
                })?;
                if let Ok((wallet, _)) = post_client.follow_wallet(false).await
                    && rt.record_wallet_observation_if_current(
                        pending.zkapi_epoch,
                        pending.client_ptr,
                        wallet,
                    )
                {
                    rt.notify_ui();
                }
                Ok(ZkApiWithdrawOutcome {
                    phase: status.phase,
                    transaction_hash: status.transaction_hash,
                    snapshot: s.zkapi_deposit_snapshot(),
                })
            }
            .await;
            let _ = tx.send(res).await;
        });
        rx
    }
}
