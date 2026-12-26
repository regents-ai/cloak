//! Live Privacy Pools v2 session orchestrator for Base (8453), Ethereum (1), and Sepolia (11155111).
//! Enforces lazy sandboxed worker spawning, per-operation Tor `IsolateSOCKSAuth` scopes,
//! bulk-only ASP sync with on-chain Poseidon LeanIMT root verification, `0o400` SHA-256 circuit
//! pinning, single-use `planSha256` execution, and `CSW2` pre-broadcast recovery persistence.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use alloy::{
    primitives::{Address, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
    sol_types::SolCall,
};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    action::hex_address,
    chain::{Erc20, QuorumRpc},
    phase3_swap_ai::{format_units_decimal, parse_decimal_to_units},
    privacy_pools::{
        AssetRoute, BrokerPolicy, BrokerRole, CeremonyTier, PINNED_APP_IDENTIFIER,
        PrivacyPoolsBroker, PrivacyPoolsChainManifest, PrivacyPoolsOpKind,
        SandboxedPrivacyPoolsWorker, VerifiedArtifactCache, VerifiedCircuitFiles, codehash_params,
        extract_verified_asp_root, is_receipt_success, nullifiers_spent_params,
        parse_hex_u64_strict, parse_hex_u128_strict as parse_hex_u128, parse_nonzero_tx_hash,
        parse_string_array, resolve_finalized_block, sync_bulk_asp_params,
        unix_now_i64 as unix_now, verify_relayer_details_params,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteRecord, PrivacyPoolsNoteStatus, PrivacyPoolsRecoveryRow,
        PrivacyPoolsVaultState, PrivacyPoolsVaultStore, random_bn254_scalar_hex,
    },
    privacy_pools_phase2::{eip712_digest, hash_words},
    privacy_pools_tx::{BuildSignedTxRequest, SignedPrivacyPoolsTx, build_and_sign_eip1559_tx},
    protocol::{Code, Failure, PoolStatsSnapshot, Progress, Step},
    session::Report,
};

const CORE_CIRCUITS: &[&str] = &["deposit", "ragequit", "transact_1x1", "transact_1x2"];
const BN254_FR_MODULUS_HEX: &str = "30644e72e131a029b85045b68181585d2833e84879b9709143e1f593f0000001";
const PINATA_IPFS_GATEWAY: &str = "https://gateway.pinata.cloud/ipfs";
const PP_DERIVATION_PURPOSE: &str = "This signature is used to deterministically derive application-specific secrets from your master seed. It is not a transaction and will not cost any gas.";
const DEFAULT_QUOTE_TTL_SECS: i64 = 180;
const RELAY_EXPIRY_GRACE_SECS: i64 = 60;
const DROPPED_TX_GRACE_SECS: i64 = 900;
const MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS: u64 = 1_000_000_000;
const WORKER_IDLE_EVICT: Duration = Duration::from_secs(90);
pub const WORKER_IDLE_REAPER_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsNoteView {
    pub commitment_prefix: String, pub commitment: String, pub label: String, pub asset_symbol: String, pub amount_decimal: String,
    pub status: PrivacyPoolsNoteStatus, pub spendable: bool, pub ragequit_eligible: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub deposit_tx_hash: Option<String>, pub created_at_unix: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsRecoveryRowView {
    pub op_id: String, pub kind: PrivacyPoolsOpKind, pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub tx_hash: Option<String>, pub created_at_unix: i64,
}

impl From<&PrivacyPoolsRecoveryRow> for PrivacyPoolsRecoveryRowView {
    fn from(row: &PrivacyPoolsRecoveryRow) -> Self {
        Self {
            op_id: row.op_id.clone(),
            kind: row.kind.clone(),
            status: row.status.clone(),
            tx_hash: row.tx_hash.clone(),
            created_at_unix: crate::phase2_views::clamp_unix_timestamp(row.created_at_unix),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrivacyPoolsStateRequest {
    #[serde(default)]
    pub transaction_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsLiveState {
    pub supported_on_chain: bool, pub chain_id: u64, pub chain_name: String, pub worker_available: bool, pub worker_hint: String,
    pub artifacts_ready: bool, pub cached_circuits: Vec<String>, pub missing_circuits: Vec<String>, pub synced_block: u64,
    pub last_verified_asp_root: String, pub verifier_codehash_verified: bool, pub relayer_processor_verified: bool,
    pub per_tx_tor_isolated: bool, pub routes: Vec<AssetRoute>, pub notes: Vec<PrivacyPoolsNoteView>,
    pub in_flight_ops: Vec<PrivacyPoolsRecoveryRowView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_op: Option<PrivacyPoolsRecoveryRowView>,
    pub spendable_by_asset: BTreeMap<String, String>,
    pub pending_by_asset: BTreeMap<String, String>,
    #[serde(default)] pub asp_leaf_count: u64,
    #[serde(default)] pub keystore_registered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub viewing_public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub pool_stats: Option<PoolStatsSnapshot>,
    #[serde(default)] pub trees_loaded_in_memory: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub max_spendable_note_by_asset: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub next_action: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPrewarmRequest { #[serde(default)] pub circuits: Option<Vec<String>> }

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsSyncRequest {
    #[serde(default, alias = "rescan_notes")]
    pub rescan_notes: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPrepareRequest {
    pub kind: PrivacyPoolsOpKind, #[serde(alias = "asset_symbol")] pub asset_symbol: String, #[serde(alias = "amount_decimal")] pub amount_decimal: String,
    #[serde(default)] pub recipient: Option<String>, #[serde(default, alias = "note_commitment")] pub note_commitment: Option<String>,
    #[serde(default, alias = "prefer_yield_route")] pub prefer_yield_route: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPreparedPlan {
    pub op_id: String, pub chain_id: u64, pub kind: PrivacyPoolsOpKind, pub asset_symbol: String, pub route_label: String, pub amount_decimal: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub recipient: Option<String>, pub processor_address: String, pub fee_decimal: String, pub fee_symbol: String,
    pub expires_at_unix: i64, pub plan_sha256: String, pub privacy_impact_summary: String, pub tor_circuit_scope: String, pub requires_ragequit_ack: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsExecuteRequest {
    #[serde(alias = "op_id")] pub op_id: String, #[serde(alias = "plan_sha256")] pub plan_sha256: String,
    #[serde(default, alias = "owner_authenticated")] pub owner_authenticated: bool, #[serde(default, alias = "explicit_ragequit_ack")] pub explicit_ragequit_ack: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsExecutedReply {
    pub op_id: String, pub tx_hash: String, pub status: String, pub tor_circuit_scope: String, pub state: PrivacyPoolsLiveState,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsReconcileRequest { #[serde(default, alias = "op_id")] pub op_id: Option<String> }

struct PreparedLiveOp {
    plan: PrivacyPoolsPreparedPlan, route: AssetRoute, pool_asset_addr: String, amount_raw: u128, fee_raw: u128,
    asp_root_at_prepare: String, selected_note: Option<PrivacyPoolsNoteRecord>, signed_fee_commitment: Option<Value>,
    fee_commitment_expires_at_unix: Option<i64>, recipient_viewing_public_key: Option<String>,
    max_underlying_in: Option<u128>, min_underlying_out: Option<u128>,
}

pub fn transition_note_status(
    current: PrivacyPoolsNoteStatus,
    next: PrivacyPoolsNoteStatus,
) -> Result<PrivacyPoolsNoteStatus, Failure> {
    use PrivacyPoolsNoteStatus::*;
    let allowed = matches!(
        (current, next),
        (AspScreeningPending, AspApprovedSpendable)
            | (AspScreeningPending, InFlight)
            | (AspApprovedSpendable, InFlight)
            | (InFlight, AspScreeningPending)
            | (InFlight, AspApprovedSpendable)
            | (InFlight, Spent)
            | (InFlight, RagequitExited)
    );
    if allowed {
        Ok(next)
    } else {
        Err(Failure::rejected(
            format!("Invalid Privacy Pools note state transition: {current:?} -> {next:?}."),
            "pp note invalid_transition",
        ))
    }
}

struct WorkerSlot {
    worker: Option<SandboxedPrivacyPoolsWorker>,
    worker_pid: Arc<AtomicU32>,
    unlocked: bool,
    last_activity: Option<Instant>,
}

impl WorkerSlot {
    fn evict(&mut self) {
        self.worker_pid.store(0, Ordering::Release);
        if let Some(w) = self.worker.take() { w.shutdown(); }
        self.unlocked = false;
        self.last_activity = None;
    }
    fn evict_if_idle(&mut self) -> bool {
        if self.worker.is_some() && self.last_activity.is_some_and(|t| t.elapsed() >= WORKER_IDLE_EVICT) { self.evict(); return true; }
        false
    }
}

fn terminate_child_pid(pid: u32) {
    if pid == 0 { return; }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("/bin/kill").args(["-TERM", &pid.to_string()]).status();
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).status();
    }
}

pub struct PrivacyPoolsLiveSession {
    manifest: PrivacyPoolsChainManifest, rpc_url: String, asp_base_url: String, relayer_base_url: String,
    require_finalized_block: bool, artifact_cache: VerifiedArtifactCache, vault_store: PrivacyPoolsVaultStore,
    state: PrivacyPoolsVaultState, broker: PrivacyPoolsBroker, stderr_log: PathBuf,
    worker_slot: Arc<tokio::sync::Mutex<WorkerSlot>>, worker_pid: Arc<AtomicU32>,
    reaper_abort: Option<tokio::task::AbortHandle>, prepared: BTreeMap<String, PreparedLiveOp>,
    cached_asp_leaves: Vec<String>, cached_state_leaves: Vec<String>,
    cached_keystore_leaves: Vec<String>, cached_pool_stats: Option<PoolStatsSnapshot>,
}

impl Drop for PrivacyPoolsLiveSession {
    fn drop(&mut self) {
        if let Some(h) = self.reaper_abort.take() { h.abort(); }
        if let Ok(mut g) = self.worker_slot.try_lock() {
            g.evict();
        } else {
            let pid = self.worker_pid.swap(0, Ordering::AcqRel);
            terminate_child_pid(pid);
        }
    }
}

/// Discovers `(node_bin, worker_script)` in strict priority order:
/// 1. `CLOAK_NODE_BIN` / `CLOAK_PRIVACY_POOLS_WORKER_DIR`
/// 2. Sibling `Contents/Helpers/{node, privacy-pools-worker}`
/// 3. Runtime pack `~/Library/Application Support/Regents Cloak/runtime-packs/anon_funds_ppv2/`
/// 4. Local repo dev fallback + `node` on standard macOS paths / `PATH`.
pub fn resolve_worker_paths() -> Option<(PathBuf, PathBuf)> {
    let find_script = |dir: &Path| -> Option<PathBuf> {
        let s1 = dir.join("src/worker.mjs");
        if s1.is_file() { return Some(s1); }
        let s2 = dir.join("worker.mjs");
        s2.is_file().then_some(s2)
    };
    let node_bin_name = if cfg!(windows) { "node.exe" } else { "node" };
    let find_node = |preferred: Option<PathBuf>| -> Option<PathBuf> {
        if let Some(p) = preferred.filter(|p| p.is_file()) { return Some(p); }
        #[cfg(any(test, debug_assertions))]
        if let Ok(p) = std::env::var("CLOAK_NODE_BIN") {
            let pb = PathBuf::from(p.trim());
            if pb.is_file() { return Some(pb); }
        }
        for c in ["/opt/homebrew/bin/node", "/usr/local/bin/node", "/usr/bin/node"] {
            let pb = PathBuf::from(c);
            if pb.is_file() { return Some(pb); }
        }
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths).map(|d| d.join(node_bin_name)).find(|p| p.is_file())
        })
    };
    let mut candidates: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    #[cfg(any(test, debug_assertions))]
    if let Ok(dir) = std::env::var("CLOAK_PRIVACY_POOLS_WORKER_DIR") {
        candidates.push((PathBuf::from(dir.trim()), None));
    }
    if let Ok(exe) = std::env::current_exe() && let Some(exe_dir) = exe.parent() {
        candidates.push((exe_dir.join("privacy-pools-worker"), Some(exe_dir.join(node_bin_name))));
    }
    #[cfg(any(test, debug_assertions))]
    candidates.push((PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../privacy-pools-worker"), None));
    let mut support_dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("CLOAK_APP_SUPPORT_DIR") { support_dirs.push(PathBuf::from(d)); }
    #[cfg(target_os = "macos")]
    if let Some(h) = std::env::var_os("HOME") { support_dirs.push(PathBuf::from(h).join("Library/Application Support/Regents Cloak")); }
    #[cfg(target_os = "linux")]
    {
        if let Some(d) = std::env::var_os("XDG_DATA_HOME") { support_dirs.push(PathBuf::from(d).join("sh.regents.cloak")); }
        if let Some(h) = std::env::var_os("HOME") { support_dirs.push(PathBuf::from(h).join(".local/share/sh.regents.cloak")); }
    }
    #[cfg(windows)]
    if let Some(d) = std::env::var_os("LOCALAPPDATA") { support_dirs.push(PathBuf::from(d).join("sh.regents.cloak")); }
    for support_dir in support_dirs {
        let pack = support_dir.join("runtime-packs/anon_funds_ppv2");
        candidates.push((pack.join("worker"), Some(pack.join(node_bin_name))));
    }
    #[cfg(any(test, debug_assertions))]
    candidates.push((PathBuf::from("wallet/privacy-pools-worker"), None));
    candidates.into_iter().find_map(|(dir, pref)| Some((find_node(pref)?, find_script(&dir)?)))
}

pub fn unsupported_chain_state(chain_id: u64, chain_name: &str) -> PrivacyPoolsLiveState {
    PrivacyPoolsLiveState {
        supported_on_chain: false, chain_id, chain_name: chain_name.to_owned(),
        worker_available: resolve_worker_paths().is_some(),
        worker_hint: "Switch to Base, Ethereum, or Sepolia to use Privacy Pools v2.".to_owned(),
        artifacts_ready: false, cached_circuits: Vec::new(),
        missing_circuits: CORE_CIRCUITS.iter().map(|s| (*s).to_owned()).collect(),
        synced_block: 0, last_verified_asp_root: String::new(), verifier_codehash_verified: false,
        relayer_processor_verified: false, per_tx_tor_isolated: has_https_proxy(), routes: Vec::new(),
        notes: Vec::new(), in_flight_ops: Vec::new(), recovery_op: None, spendable_by_asset: BTreeMap::new(),
        pending_by_asset: BTreeMap::new(), asp_leaf_count: 0, keystore_registered: false, viewing_public_key: None, pool_stats: None,
        trees_loaded_in_memory: false, max_spendable_note_by_asset: BTreeMap::new(), next_action: Some("switch_network".to_owned()),
    }
}

impl PrivacyPoolsLiveSession {
    pub fn open_if_supported(chain_id: u64, rpc_url: String, state_dir: &Path, vault_secret: &[u8; 32]) -> Result<Option<Self>, Failure> {
        let Some(manifest) = PrivacyPoolsChainManifest::find_chain(chain_id) else { return Ok(None); };
        let mut policy = BrokerPolicy::new(Duration::from_secs(45));
        policy.allow_url(BrokerRole::PpRpc, &rpc_url)?;
        policy.allow_url(BrokerRole::PpAsp, manifest.asp_base_url)?;
        policy.allow_url(BrokerRole::PpRelayer, manifest.relayer_base_url)?;
        policy.allow_url(BrokerRole::PpArtifact, PINATA_IPFS_GATEWAY)?;
        let artifact_cache = VerifiedArtifactCache::new(state_dir.join("pp-artifacts"), vec![PINATA_IPFS_GATEWAY.to_owned()])?;
        let vault_store = PrivacyPoolsVaultStore::new(state_dir, chain_id, vault_secret)?;
        let mut state = vault_store.load()?.unwrap_or_default();
        if state.chain_id == 0 { state.chain_id = chain_id; }
        let worker_pid = Arc::new(AtomicU32::new(0));
        let (asp_base_url, relayer_base_url) = (manifest.asp_base_url.to_owned(), manifest.relayer_base_url.to_owned());
        Ok(Some(Self {
            manifest, rpc_url, asp_base_url, relayer_base_url, require_finalized_block: true,
            artifact_cache, vault_store, state, broker: PrivacyPoolsBroker::new(policy),
            stderr_log: state_dir.join("pp-worker.stderr.log"),
            worker_slot: Arc::new(tokio::sync::Mutex::new(WorkerSlot {
                worker: None,
                worker_pid: Arc::clone(&worker_pid),
                unlocked: false,
                last_activity: None,
            })),
            worker_pid,
            reaper_abort: None,
            prepared: BTreeMap::new(),
            cached_asp_leaves: Vec::new(),
            cached_state_leaves: Vec::new(),
            cached_keystore_leaves: Vec::new(),
            cached_pool_stats: None,
        }))
    }

    #[doc(hidden)]
    pub fn configure_loopback_test_harness(&mut self, asp_base_url: String, relayer_base_url: String, artifact_cache_dir: Option<PathBuf>, require_finalized_block: bool) -> Result<(), Failure> {
        let is_loopback = |raw: &str| alloy::transports::http::reqwest::Url::parse(raw).ok().is_some_and(|u| u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "localhost")));
        if !is_loopback(&self.rpc_url) || !is_loopback(&asp_base_url) || !is_loopback(&relayer_base_url) {
            return Err(Failure::rejected("Loopback test harness refuses non-loopback URLs.", "pp test loopback_only"));
        }
        self.asp_base_url = asp_base_url.clone();
        self.relayer_base_url = relayer_base_url.clone();
        self.require_finalized_block = require_finalized_block;
        self.broker.policy_mut().allow_loopback_http_for_tests = true;
        self.broker.policy_mut().allow_url(BrokerRole::PpRpc, &self.rpc_url)?;
        self.broker.policy_mut().allow_url(BrokerRole::PpAsp, &asp_base_url)?;
        self.broker.policy_mut().allow_url(BrokerRole::PpRelayer, &relayer_base_url)?;
        if let Some(dir) = artifact_cache_dir { self.artifact_cache = VerifiedArtifactCache::new(dir, vec![PINATA_IPFS_GATEWAY.to_owned()])?; }
        Ok(())
    }

    pub fn manifest(&self) -> &PrivacyPoolsChainManifest { &self.manifest }
    pub fn asp_leaf_count(&self) -> u64 { self.state.last_asp_leaf_count }
    pub fn notes_records(&self) -> &[PrivacyPoolsNoteRecord] { &self.state.notes }
    pub fn vault_state(&self) -> &PrivacyPoolsVaultState { &self.state }
    pub fn set_cached_pool_stats(&mut self, stats: PoolStatsSnapshot) { self.cached_pool_stats = Some(stats); }

    pub fn recovery_row_outcome_by_tx(&self, tx_hash: &str) -> Option<&str> {
        self.state.recovery_rows.values()
            .find(|r| r.tx_hash.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(tx_hash)))
            .map(|r| r.status.as_str())
    }

    /// Mainnet signing is only enabled after on-chain verifier codehashes have been verified
    /// (and ASP root verified for non-Ragequit operations; Ragequit remains ASP-independent).
    fn allow_mainnet_signing(&self, for_ragequit: bool) -> bool {
        if self.manifest.chain_id == 11_155_111 {
            return false;
        }
        self.state.verifier_codehash_verified && (for_ragequit || !self.state.last_verified_asp_root.is_empty())
    }

    /// Spawns a 30s background idle reaper that shuts down the sandboxed PPv2 Node worker
    /// even when the engine is blocked waiting for stdin requests.
    pub fn spawn_idle_reaper(&mut self) {
        if self.reaper_abort.is_some() { return; }
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return; };
        let slot = Arc::clone(&self.worker_slot);
        let task = handle.spawn(async move {
            let mut ticker = tokio::time::interval(WORKER_IDLE_REAPER_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                if let Ok(mut guard) = slot.try_lock() { guard.evict_if_idle(); }
            }
        });
        self.reaper_abort = Some(task.abort_handle());
    }

    pub fn evict_worker(&mut self) {
        if let Ok(mut guard) = self.worker_slot.try_lock() {
            guard.evict();
        }
    }

    pub fn evict_worker_if_idle(&mut self) {
        if let Ok(mut guard) = self.worker_slot.try_lock() {
            guard.evict_if_idle();
        }
    }

    pub fn live_state(&self) -> PrivacyPoolsLiveState {
        self.live_state_for(&[])
    }

    // A finished operation leaves the pending list. Only return the unique row
    // requested by this poll, even when the wallet was closed before it finished.
    fn recovery_op(&self, refs: &[String]) -> Option<PrivacyPoolsRecoveryRowView> {
        if refs.is_empty() {
            return None;
        }
        let mut rows = self.state.recovery_rows.values().filter(|row| {
            row.chain_id == self.manifest.chain_id
                && refs.iter().filter(|id| !id.is_empty()).any(|id| {
                    row.op_id.eq_ignore_ascii_case(id)
                        || row.tx_hash.as_deref().is_some_and(|hash| hash.eq_ignore_ascii_case(id))
                })
        });
        let row = rows.next()?;
        rows.next().is_none().then(|| row.into())
    }

    pub(crate) fn live_state_for(&self, refs: &[String]) -> PrivacyPoolsLiveState {
        let tier = CeremonyTier::for_chain_id(self.manifest.chain_id).unwrap_or(CeremonyTier::Production);
        let (mut cached, mut missing) = (Vec::new(), Vec::new());
        for &c in CORE_CIRCUITS {
            if self.verified_circuit_on_disk(tier, c).is_some() { cached.push(c.to_owned()); }
            else { missing.push(c.to_owned()); }
        }
        let worker_available = resolve_worker_paths().is_some();
        let worker_hint = if worker_available {
            "Sandboxed Privacy Pools v2 worker ready (zero direct network access).".to_owned()
        } else {
            "Install the Privacy Pools v2 runtime pack in Cloak Private Funds to enable local proving and sync.".to_owned()
        };
        let mut spendable_raw: BTreeMap<String, (u128, u8)> = BTreeMap::new();
        let mut max_note_raw: BTreeMap<String, (u128, u8)> = BTreeMap::new();
        let mut pending_raw: BTreeMap<String, (u128, u8)> = BTreeMap::new();
        let mut notes = Vec::with_capacity(self.state.notes.len());
        for n in &self.state.notes {
            let dec = self.decimals_for_note(n);
            match n.status {
                PrivacyPoolsNoteStatus::AspApprovedSpendable => {
                    let e = spendable_raw.entry(n.asset_symbol.clone()).or_insert((0, dec));
                    e.0 = e.0.saturating_add(n.amount_raw);
                    let m = max_note_raw.entry(n.asset_symbol.clone()).or_insert((0, dec));
                    if n.amount_raw > m.0 { *m = (n.amount_raw, dec); }
                }
                PrivacyPoolsNoteStatus::AspScreeningPending => {
                    let e = pending_raw.entry(n.asset_symbol.clone()).or_insert((0, dec));
                    e.0 = e.0.saturating_add(n.amount_raw);
                }
                _ => {}
            }
            notes.push(PrivacyPoolsNoteView {
                commitment_prefix: short_prefix(&n.commitment),
                commitment: n.commitment.clone(),
                label: n.label.clone(),
                asset_symbol: n.asset_symbol.clone(),
                amount_decimal: format_units_decimal(n.amount_raw, dec),
                status: n.status,
                spendable: n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable,
                ragequit_eligible: is_active_note(n.status)
                    && self.state.note_secrets.contains_key(&n.commitment),
                deposit_tx_hash: n.deposit_tx_hash.clone(),
                created_at_unix: crate::phase2_views::clamp_unix_timestamp(n.created_at_unix),
            });
        }
        let in_flight_ops: Vec<PrivacyPoolsRecoveryRowView> = self.state.recovery_rows.values()
            .filter(|r| matches!(r.status.as_str(), "in_flight" | "outcome_unknown"))
            .map(PrivacyPoolsRecoveryRowView::from)
            .collect();
        let per_tx_tor_isolated = has_https_proxy();
        let trees_loaded_in_memory = !self.cached_state_leaves.is_empty()
            && !self.cached_keystore_leaves.is_empty()
            && !self.cached_asp_leaves.is_empty();
        let next_action = Some(match (
            worker_available,
            per_tx_tor_isolated,
            missing.is_empty(),
            self.state.verifier_codehash_verified && !self.state.last_verified_asp_root.is_empty() && trees_loaded_in_memory,
            in_flight_ops.is_empty(),
            spendable_raw.is_empty(),
            pending_raw.is_empty(),
        ) {
            (false, ..) => "install_runtime",
            (_, false, ..) => "connect_tor",
            (_, _, false, ..) => "prewarm_circuits",
            (_, _, _, false, ..) => "sync_asp",
            (_, _, _, _, false, ..) => "reconcile_in_flight",
            (_, _, _, _, _, true, false) => "wait_asp_or_ragequit",
            (_, _, _, _, _, true, true) => "deposit_funds",
            _ => "ready",
        }.to_owned());
        PrivacyPoolsLiveState {
            supported_on_chain: true, chain_id: self.manifest.chain_id, chain_name: self.manifest.name.to_owned(),
            worker_available, worker_hint, artifacts_ready: missing.is_empty(), cached_circuits: cached,
            missing_circuits: missing, synced_block: self.state.last_synced_block,
            last_verified_asp_root: self.state.last_verified_asp_root.clone(),
            verifier_codehash_verified: self.state.verifier_codehash_verified,
            relayer_processor_verified: self.state.relayer_processor_verified,
            per_tx_tor_isolated, routes: self.manifest.asset_routes.clone(), notes, in_flight_ops,
            recovery_op: self.recovery_op(refs),
            spendable_by_asset: spendable_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            pending_by_asset: pending_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            asp_leaf_count: self.state.last_asp_leaf_count, keystore_registered: self.state.keystore_registered,
            viewing_public_key: (!self.state.viewing_public_key.is_empty()).then(|| self.state.viewing_public_key.clone()),
            pool_stats: self.cached_pool_stats.clone(),
            trees_loaded_in_memory,
            max_spendable_note_by_asset: max_note_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            next_action,
        }
    }

    pub async fn prewarm(&mut self, circuits: Option<&[String]>, report: &Report) -> Result<PrivacyPoolsLiveState, Failure> {
        let tier = CeremonyTier::for_chain_id(self.manifest.chain_id)?;
        let list: Vec<String> = match circuits {
            Some(c) if !c.is_empty() => c.to_vec(),
            _ => CORE_CIRCUITS.iter().map(|s| (*s).to_owned()).collect(),
        };
        let total = list.len() as u64;
        for (i, circuit) in list.iter().enumerate() {
            report(Progress::Artifact { circuit: format!("pp:{circuit}"), done: i as u64, total });
            let op_id = format!("prewarm-{circuit}-{}", random_hex_tag());
            self.artifact_cache.ensure_circuit(tier, circuit, &op_id, &mut self.broker).await?;
            report(Progress::Artifact { circuit: format!("pp:{circuit}"), done: (i + 1) as u64, total });
        }
        Ok(self.live_state())
    }

    fn record_commitment_ts(&mut self, commitment: &str, ts: u64) {
        if ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS {
            self.state.note_created_timestamps.insert(commitment.to_owned(), ts);
        }
    }

    async fn latest_block_number(&mut self, op_id: &str) -> Result<u64, Failure> {
        let latest = self.call_worker("broker_rpc_block_number", json!({ "rpcUrl": self.rpc_url, "opId": op_id })).await?;
        parse_hex_u64_strict(latest["blockNumber"].as_str()).ok_or_else(|| Failure::network("pp rpc block_number"))
    }

    pub async fn sync(&mut self, signer: &PrivateKeySigner) -> Result<PrivacyPoolsLiveState, Failure> {
        self.sync_with_options(signer, false).await
    }

    pub async fn sync_with_options(&mut self, signer: &PrivateKeySigner, rescan_notes: bool) -> Result<PrivacyPoolsLiveState, Failure> {
        self.ensure_worker_unlocked(signer).await?;
        let op_id = format!("sync-{}", random_hex_tag());
        self.verify_verifier_codehashes(&op_id).await?;

        let rel = self.call_worker("verify_relayer_details", verify_relayer_details_params(&self.relayer_base_url, &self.manifest, &op_id)).await?;
        if rel["processorValid"] != Value::Bool(true) {
            self.state.relayer_processor_verified = false;
            let _ = self.vault_store.save(&self.state);
            return Err(Failure::rejected("Relayer /v1/details contracts do not match the frozen manifest.", "pp relayer mismatch"));
        }

        let fin = self.call_worker("broker_rpc_finalized_block", json!({ "rpcUrl": self.rpc_url, "opId": op_id })).await?;
        let latest_block = self.latest_block_number(&op_id).await?;
        let synced_block = resolve_finalized_block(&fin, self.require_finalized_block)?.unwrap_or(latest_block);

        let owner_checksum = signer.address().to_checksum(None);
        let ks = self.query_keystore_registration(&op_id, &owner_checksum).await?;
        let ks_registered = ["authPolicyRegistered", "authPolicyMatchesLocal", "viewingKeyRegistered", "viewingKeyMatchesLocal"]
            .iter()
            .all(|k| ks_bool(&ks, k));

        let asp = self.call_worker(
            "sync_bulk_asp",
            sync_bulk_asp_params(&self.asp_base_url, &self.rpc_url, &self.manifest, self.state.pending_asp_labels(), true, &op_id),
        ).await?;
        let on_chain_root = extract_verified_asp_root(&asp)?;
        self.state.relayer_processor_verified = true;
        self.state.keystore_registered = ks_registered;
        self.update_viewing_key(&ks);
        if let Some(lh_map) = asp["trackedLabelHashes"].as_object() {
            for note in &self.state.notes {
                if let Some(lh) = lh_map.get(&note.label).and_then(Value::as_str) {
                    self.state.note_label_hashes.insert(note.commitment.clone(), lh.to_owned());
                }
            }
        }
        self.cached_asp_leaves = parse_string_array(&asp["leavesHex"]);
        let leaf_count = asp["leafCount"].as_u64().unwrap_or(self.cached_asp_leaves.len() as u64);
        if leaf_count > 0 { self.state.last_asp_leaf_count = leaf_count; }
        let snapshot_block = self.sync_merkle_trees_inner(&op_id, latest_block, false).await?;
        let scan_from = if rescan_notes || self.state.last_note_scan_block == 0 {
            self.manifest.from_block
        } else {
            self.state.last_note_scan_block.saturating_add(1)
        };
        let known_comms: Vec<String> = self.state.notes.iter().map(|n| n.commitment.clone()).collect();
        if let Ok(scan) = self.call_worker("scan_notes_for_account", json!({
            "aspBaseUrl": self.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "entrypoint": self.manifest.entrypoint, "poolVault": self.manifest.pool_vault,
            "ownerAddress": owner_checksum, "fromBlock": scan_from, "snapshotBlock": snapshot_block,
            "toBlock": synced_block, "knownCommitments": known_comms, "opId": op_id,
        })).await {
            for item in scan["discoveredNotes"].as_array().into_iter().flatten() {
                if let (Some(c), Some(nf), Some(lbl), Some(sec), Some(tok), Some(val)) = (
                    item["commitment"].as_str(), item["nullifier"].as_str(), item["label"].as_str(),
                    item["noteSecret"].as_str(), item["tokenId"].as_str(),
                    item["value"].as_str().and_then(|s| s.parse::<u128>().ok()),
                ) && !self.state.notes.iter().any(|n| n.commitment == c) {
                    if let Some(lh) = item["labelHash"].as_str().filter(|s| !s.is_empty()) {
                        self.state.note_label_hashes.insert(c.to_owned(), lh.to_owned());
                    }
                    let ts = item["createdAtTimestamp"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    self.record_commitment_ts(c, ts);
                    self.state.note_secrets.insert(c.to_owned(), sec.to_owned());
                    let status = if item["spent"] == Value::Bool(true) { PrivacyPoolsNoteStatus::Spent }
                        else if self.is_commitment_label_in_asp(c, Some(lbl)) { PrivacyPoolsNoteStatus::AspApprovedSpendable }
                        else { PrivacyPoolsNoteStatus::AspScreeningPending };
                    self.state.push_note_unique(PrivacyPoolsNoteRecord {
                        commitment: c.to_owned(), nullifier: nf.to_owned(), label: lbl.to_owned(),
                        asset_symbol: self.symbol_for_pool_asset(tok), pool_asset_address: tok.to_owned(), amount_raw: val,
                        status, deposit_tx_hash: item["txHash"].as_str().map(str::to_owned),
                        created_at_unix: if ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS { ts as i64 } else { unix_now() },
                    });
                }
            }
            if scan["scanComplete"] == Value::Bool(true)
                && let Some(blk) = scan["scannedToBlock"].as_str().and_then(|s| s.parse::<u64>().ok())
            {
                self.state.last_note_scan_block = blk;
            }
        }

        let approved: BTreeSet<String> = parse_string_array(&asp["approvedLabels"]).into_iter().collect();
        for note in &mut self.state.notes {
            if note.status == PrivacyPoolsNoteStatus::AspScreeningPending && approved.contains(&note.label) {
                note.status = transition_note_status(note.status, PrivacyPoolsNoteStatus::AspApprovedSpendable)?;
            }
            if note.status != PrivacyPoolsNoteStatus::AspScreeningPending {
                for row in self.state.recovery_rows.values_mut() {
                    if row.status == "deposit_asp_screening_pending" && row.output_commitments.contains(&note.commitment) {
                        row.status = "confirmed_on_chain".to_owned();
                    }
                }
            }
        }

        // Backfill authoritative on-chain PoolVault.commitments(commitment) timestamps for active notes.
        let need_ts: Vec<String> = self.state.notes.iter()
            .filter(|n| is_active_note(n.status) && self.state.note_created_timestamps.get(&n.commitment).copied().unwrap_or(0) < MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS)
            .map(|n| n.commitment.clone())
            .collect();
        if !need_ts.is_empty() {
            let ts_res = self.query_commitment_timestamps(&op_id, &need_ts).await?;
            for (c, v) in ts_res["timestamps"].as_object().into_iter().flatten() {
                if let Some(ts) = v.as_str().and_then(|s| s.parse::<u64>().ok()) {
                    self.record_commitment_ts(c, ts);
                }
            }
        }

        self.state.last_synced_block = synced_block;
        self.state.last_verified_asp_root = on_chain_root;
        // Reconcile tracked in-flight rows BEFORE self-healing arbitrary spent nullifiers so
        // Ragequit rows transition cleanly (InFlight -> RagequitExited) without colliding with Spent.
        self.reconcile_rows_inner(None).await?;

        // Self-heal note spend status against on-chain PoolVault.spentNullifiers (skip in-flight notes).
        let locked_nfs: BTreeSet<String> = self.in_flight_nullifiers().into_iter().map(str::to_owned).collect();
        let active_nfs: Vec<String> = self.state.notes.iter()
            .filter(|n| is_active_note(n.status) && !locked_nfs.contains(&n.nullifier))
            .map(|n| n.nullifier.clone())
            .collect();
        if !active_nfs.is_empty() {
            let spent_res = self.check_nullifiers_spent_worker(&op_id, &active_nfs).await?;
            if let Some(map) = spent_res["results"].as_object() {
                for note in &mut self.state.notes {
                    if is_active_note(note.status)
                        && !locked_nfs.contains(&note.nullifier)
                        && map.get(&note.nullifier) == Some(&Value::Bool(true))
                    {
                        note.status = PrivacyPoolsNoteStatus::Spent;
                    }
                }
            }
        }

        self.vault_store.save(&self.state)?;
        Ok(self.live_state())
    }

    async fn verify_verifier_codehashes(&mut self, op_id: &str) -> Result<(), Failure> {
        let targets: [(&str, &str); 2] = [
            (self.manifest.deposit_verifier, self.manifest.deposit_verifier_codehash),
            (self.manifest.ragequit_verifier, self.manifest.ragequit_verifier_codehash),
        ];
        for (addr, codehash) in targets {
            let res = self.call_worker("check_contract_codehash", codehash_params(&self.rpc_url, addr, codehash, op_id)).await?;
            if res["matches"] != Value::Bool(true) {
                self.state.verifier_codehash_verified = false;
                let _ = self.vault_store.save(&self.state);
                return Err(Failure::rejected("On-chain Privacy Pools verifier bytecode does not match Cloak's pinned ceremony hash.", "pp verifier codehash_mismatch"));
            }
        }
        self.state.verifier_codehash_verified = true;
        Ok(())
    }

    async fn sync_merkle_trees_inner(&mut self, op_id: &str, to_block: u64, rpc_keystore_only: bool) -> Result<u64, Failure> {
        let mut params = json!({
            "aspBaseUrl": self.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "entrypoint": self.manifest.entrypoint, "poolVault": self.manifest.pool_vault,
            "keystore": self.manifest.keystore, "fromBlock": self.manifest.from_block,
            "toBlock": to_block, "opId": op_id,
        });
        if rpc_keystore_only {
            params["rpcOnly"] = Value::Bool(true);
            params["keystoreOnly"] = Value::Bool(true);
        }
        let trees = self.call_worker("sync_merkle_trees", params).await?;
        let roots_ok = trees["keystoreRootKnownOnChain"] == Value::Bool(true)
            && (rpc_keystore_only || trees["stateRootKnownOnChain"] == Value::Bool(true));
        if !roots_ok {
            return Err(Failure::rejected(
                "Synced PoolVault or Keystore Merkle root is not recognized on-chain via isKnownRoot().",
                "pp trees unknown_root",
            ));
        }
        if !rpc_keystore_only {
            self.cached_state_leaves = parse_string_array(&trees["stateLeavesHex"]);
        }
        self.cached_keystore_leaves = parse_string_array(&trees["keystoreLeavesHex"]);
        Ok(trees["snapshotBlockNumber"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0))
    }

    async fn refresh_keystore_tree_rpc_only(&mut self, op_id: &str) -> Result<(), Failure> {
        let latest_block = self.latest_block_number(op_id).await?;
        self.sync_merkle_trees_inner(op_id, latest_block, true).await?;
        Ok(())
    }

    async fn fetch_relayer_quote(
        &mut self, op_id: &str, quote_kind: &str, pool_asset_addr: &str,
        amount_raw: u128, recipient_checked: &str, outputs: u8,
    ) -> Result<(Value, u128, u128), Failure> {
        let q = self.call_worker("fetch_live_relayer_quote", json!({
            "relayerBaseUrl": self.relayer_base_url, "chainId": self.manifest.chain_id,
            "kind": quote_kind, "asset": pool_asset_addr, "amount": amount_raw.to_string(),
            "recipient": recipient_checked, "inputs": 1, "outputs": outputs, "opId": op_id,
        })).await?;
        let fee_u128 = q["feeAmount"].as_str().and_then(|s| s.parse::<u128>().ok())
            .ok_or_else(|| Failure::rejected("Relayer quote returned a missing or invalid feeAmount.", "pp relayer invalid_fee"))?;
        let total = amount_raw.checked_add(fee_u128)
            .ok_or_else(|| Failure::rejected("Amount plus relayer fee overflows u128.", "pp relayer fee_overflow"))?;
        Ok((q, fee_u128, total))
    }

    pub async fn prepare(
        &mut self,
        req: &PrivacyPoolsPrepareRequest,
        signer: &PrivateKeySigner,
        _rpc: &QuorumRpc,
    ) -> Result<PrivacyPoolsPreparedPlan, Failure> {
        let tier = CeremonyTier::for_chain_id(self.manifest.chain_id)?;
        let needed_circuit = match req.kind {
            PrivacyPoolsOpKind::Deposit => "deposit",
            PrivacyPoolsOpKind::RagequitPublicExit => "ragequit",
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => "transact_1x1",
        };
        Failure::reject_if(
            self.verified_circuit_on_disk(tier, needed_circuit).is_none(),
            format!("Pre-warm Privacy Pools circuits first (missing {needed_circuit})."),
            "pp prepare prewarm_required",
        )?;
        let op_id = format!("prep-{}", random_hex_tag());
        if req.kind == PrivacyPoolsOpKind::RagequitPublicExit {
            // Censorship-resistant public Ragequit must work even during 0xbow ASP/relayer outages.
            if !self.state.verifier_codehash_verified || self.cached_keystore_leaves.is_empty() {
                self.ensure_worker_unlocked(signer).await?;
                if !self.state.verifier_codehash_verified {
                    self.verify_verifier_codehashes(&op_id).await?;
                }
                if self.cached_keystore_leaves.is_empty() {
                    self.refresh_keystore_tree_rpc_only(&op_id).await?;
                }
            }
        } else {
            Failure::reject_any(&[
                (!self.state.verifier_codehash_verified || self.state.last_verified_asp_root.is_empty(), "Run Privacy Pools Sync to verify the ASP root and verifiers first.", "pp prepare sync_required"),
                (
                    matches!(req.kind, PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer)
                        && (self.cached_state_leaves.is_empty() || self.cached_keystore_leaves.is_empty() || self.cached_asp_leaves.is_empty()),
                    "Run Privacy Pools Sync to reload live state, keystore, and ASP Merkle trees before preparing.",
                    "pp prepare sync_required",
                ),
            ])?;
        }

        let (route, pool_asset_addr, external_decimals, pool_decimals, min_pool_raw, route_label) =
            self.select_route(&req.asset_symbol, req.prefer_yield_route)?;
        let input_decimals = match req.kind {
            PrivacyPoolsOpKind::Deposit => external_decimals,
            _ => pool_decimals,
        };
        let parsed_input_raw = parse_decimal_to_units(&req.amount_decimal, input_decimals)?;
        if parsed_input_raw == 0 && req.kind != PrivacyPoolsOpKind::RagequitPublicExit {
            return Err(Failure::invalid_request("Amount must be greater than zero.", "pp prepare amount"));
        }

        let now = unix_now();
        self.prepared.retain(|_, p| p.plan.expires_at_unix > now);
        let in_flight_nullifiers = self.in_flight_nullifiers();
        let (processor, pool_amount_raw, display_amount_decimal, fee_raw, fee_sym, expires, fee_exp_opt, summary, selected_note, signed_fee, recipient_vk, max_in, min_out) = match req.kind {
            PrivacyPoolsOpKind::Deposit => {
                let (max_fee, _) = self.broker_fees(&op_id).await?;
                let est_fee = max_fee.saturating_mul(650_000);
                match &route {
                    AssetRoute::DirectPoolAsset { .. } => {
                        if parsed_input_raw < min_pool_raw {
                            return Err(Failure::rejected(format!("Minimum deposit is {} {}.", format_units_decimal(min_pool_raw, pool_decimals), req.asset_symbol.to_uppercase()), "pp prepare min_amount"));
                        }
                        (self.manifest.entrypoint.to_owned(), parsed_input_raw, format_units_decimal(parsed_input_raw, external_decimals), est_fee, "ETH".to_owned(), now + DEFAULT_QUOTE_TTL_SECS, None,
                         "Broadcast over an isolated Tor circuit. Deposit enters ASP Screening Pending until bulk ASP sync confirms inclusion.".to_owned(), None, None, None, None, None)
                    }
                    AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_token_address, pp_router_address, .. } => {
                        self.ensure_worker_unlocked(signer).await?;
                        let (shares_raw, max_in_raw) = self.quote_yield_deposit_raw(&op_id, share_token_address, pp_router_address, parsed_input_raw).await?;
                        if shares_raw < min_pool_raw {
                            return Err(Failure::rejected(format!("Minimum yield deposit is {} {} shares (budget of {} {} mints {} {}).", format_units_decimal(min_pool_raw, pool_decimals), share_symbol, format_units_decimal(parsed_input_raw, external_decimals), external_symbol, format_units_decimal(shares_raw, pool_decimals), share_symbol), "pp prepare min_amount"));
                        }
                        let summary = format!("Wraps up to {} {} into {} {} shares via PPRouter over an isolated Tor circuit. Deposit enters ASP Screening Pending until bulk ASP sync confirms inclusion.", format_units_decimal(max_in_raw, external_decimals), external_symbol, format_units_decimal(shares_raw, pool_decimals), share_symbol);
                        (pp_router_address.clone(), shares_raw, format_units_decimal(parsed_input_raw, external_decimals), est_fee, "ETH".to_owned(), now + DEFAULT_QUOTE_TTL_SECS, None, summary, None, None, None, Some(max_in_raw), None)
                    }
                }
            }
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                let recipient_addr = {
                    let raw = req.recipient.as_deref().unwrap_or("").trim();
                    hex_address(raw).ok_or_else(|| Failure::invalid_request("Enter a valid destination 0x address.", "pp prepare recipient"))?
                };
                let recipient_checked = recipient_addr.to_checksum(None);
                let mut note = self.select_spendable_note(&pool_asset_addr, parsed_input_raw, req.note_commitment.as_deref())?;
                self.ensure_worker_unlocked(signer).await?;

                // For PrivateTransfer, require recipient's on-chain registered viewing public key BEFORE quoting/proving.
                let recip_vk = if req.kind == PrivacyPoolsOpKind::PrivateTransfer {
                    let vk_res = self.call_worker("get_recipient_viewing_key", json!({
                        "rpcUrl": self.rpc_url,
                        "keystore": self.manifest.keystore,
                        "recipientAddress": recipient_checked,
                        "opId": op_id,
                    })).await?;
                    if vk_res["registered"] != Value::Bool(true) {
                        return Err(Failure::rejected(
                            "Recipient has not registered a Privacy Pools v2 viewing key on-chain yet; ask them to initialize Privacy Pools v2 before sending a private transfer.",
                            "pp recipient viewing_key_unregistered",
                        ));
                    }
                    let vk = vk_res["viewingPublicKey"].as_str().filter(|s| s.starts_with("0x") && s.len() == 66)
                        .ok_or_else(|| Failure::rejected("Recipient viewing key read returned malformed data.", "pp recipient viewing_key_unregistered"))?;
                    Some(vk.to_owned())
                } else {
                    None
                };

                let quote_kind = if req.kind == PrivacyPoolsOpKind::RelayedWithdraw { "relayed_withdraw" } else { "private_transfer" };
                let mut provisional_outputs: u8 = if req.kind == PrivacyPoolsOpKind::PrivateTransfer && note.amount_raw > parsed_input_raw { 2 } else { 1 };
                let (mut q, mut fee_u128, mut total_needed) = self.fetch_relayer_quote(&op_id, quote_kind, &pool_asset_addr, parsed_input_raw, &recipient_checked, provisional_outputs).await?;
                // Fee-aware note re-selection: if no specific note was pinned and the smallest note
                // covers amount but not amount + fee, pick the smallest note covering amount + fee.
                if note.amount_raw < total_needed && req.note_commitment.as_deref().map(str::trim).unwrap_or("").is_empty()
                    && let Ok(larger) = self.select_spendable_note(&pool_asset_addr, total_needed, None)
                {
                    note = larger;
                    let needed_outputs: u8 = if req.kind == PrivacyPoolsOpKind::PrivateTransfer && note.amount_raw > total_needed { 2 } else { 1 };
                    if needed_outputs != provisional_outputs {
                        provisional_outputs = needed_outputs;
                        (q, fee_u128, total_needed) = self.fetch_relayer_quote(&op_id, quote_kind, &pool_asset_addr, parsed_input_raw, &recipient_checked, provisional_outputs).await?;
                    }
                }
                let quoted_proc = q["processor"].as_str().unwrap_or("").to_owned();
                let (allowed_proc, effective_proc, mismatch_msg) = match (&req.kind, &route) {
                    (PrivacyPoolsOpKind::PrivateTransfer, _) => (
                        quoted_proc.eq_ignore_ascii_case(self.manifest.relayer_signer_eoa)
                            || quoted_proc.eq_ignore_ascii_case(self.manifest.privacy_pool_relay),
                        quoted_proc,
                        "Relayer returned an unpinned transfer processor address.",
                    ),
                    (PrivacyPoolsOpKind::RelayedWithdraw, AssetRoute::YieldShareWrapped { pp_router_address, .. }) => (
                        quoted_proc.eq_ignore_ascii_case(self.manifest.privacy_pool_relay)
                            || quoted_proc.eq_ignore_ascii_case(pp_router_address),
                        pp_router_address.clone(),
                        "Relayer returned an unpinned withdrawal processor address.",
                    ),
                    (PrivacyPoolsOpKind::RelayedWithdraw, AssetRoute::DirectPoolAsset { .. }) => (
                        quoted_proc.eq_ignore_ascii_case(self.manifest.privacy_pool_relay),
                        self.manifest.privacy_pool_relay.to_owned(),
                        "Relayer returned an unpinned withdrawal processor address.",
                    ),
                    _ => unreachable!(),
                };
                Failure::reject_any(&[
                    (!allowed_proc, mismatch_msg, "pp relayer processor_mismatch"),
                    (q["feeCommitment"]["asset"].as_str().is_none_or(|a| !a.eq_ignore_ascii_case(&pool_asset_addr)), "Relayer feeCommitment asset does not match selected pool asset.", "pp relayer asset_mismatch"),
                ])?;
                if note.amount_raw < total_needed {
                    return Err(Failure::rejected("ASP-approved note balance is too small to cover amount plus relayer fee.", "pp insufficient_balance"));
                }
                let change_raw = note.amount_raw - total_needed;
                if req.kind == PrivacyPoolsOpKind::PrivateTransfer && change_raw > 0 && self.verified_circuit_on_disk(tier, "transact_1x2").is_none() {
                    return Err(Failure::rejected("Pre-warm Privacy Pools circuits first (missing transact_1x2 for private transfer with change).", "pp prepare prewarm_required"));
                }
                let fee_exp_secs = q["expirationMs"].as_i64()
                    .filter(|&ms| ms > 0)
                    .map(|ms| ms / 1000)
                    .ok_or_else(|| Failure::rejected("Relayer quote missing valid feeCommitment expiration.", "pp relayer invalid_expiry"))?;
                if fee_exp_secs <= now {
                    return Err(Failure::rejected("Relayer quote is already expired.", "pp relayer expired_quote"));
                }
                let exp_s = fee_exp_secs.min(now + DEFAULT_QUOTE_TTL_SECS);
                let (min_out, summary) = match (&req.kind, &route) {
                    (PrivacyPoolsOpKind::RelayedWithdraw, AssetRoute::YieldShareWrapped { share_token_address, pp_router_address, external_symbol, share_symbol, .. }) => {
                        let yw = self.call_worker("quote_yield_withdraw", json!({
                            "rpcUrl": self.rpc_url, "shareTokenAddress": share_token_address, "ppRouterAddress": pp_router_address,
                            "shareAmountRaw": parsed_input_raw.to_string(), "slippageBps": 100, "opId": op_id,
                        })).await?;
                        let min_u = json_u128(&yw, "minUnderlyingOutRaw", || Failure::network("pp yield withdraw min_out"))?;
                        let quoted_u = yw["quotedUnderlyingOutRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).unwrap_or(min_u);
                        (Some(min_u), format!("Unwraps {} {} shares into ~{} {} (min {} {}) via PPRouter over a fresh Tor circuit.", format_units_decimal(parsed_input_raw, pool_decimals), share_symbol, format_units_decimal(quoted_u, external_decimals), external_symbol, format_units_decimal(min_u, external_decimals), external_symbol))
                    }
                    _ => (None, "Relayed over a dedicated fresh Tor circuit. Your public wallet never signs or broadcasts on-chain.".to_owned()),
                };
                (effective_proc, parsed_input_raw, format_units_decimal(parsed_input_raw, pool_decimals), fee_u128, req.asset_symbol.to_uppercase(), exp_s, Some(fee_exp_secs), summary, Some(note), Some(q["feeCommitment"].clone()), recip_vk, None, min_out)
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                let note = self.state.notes.iter().find(|n| {
                    req.note_commitment.as_deref().is_none_or(|c| n.commitment == c)
                        && (n.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol) || n.pool_asset_address.eq_ignore_ascii_case(&pool_asset_addr))
                        && is_active_note(n.status)
                        && !in_flight_nullifiers.contains(n.nullifier.as_str())
                        && self.state.note_secrets.contains_key(&n.commitment)
                }).cloned().ok_or_else(|| Failure::rejected("No eligible unspent note found for Ragequit.", "pp ragequit no_note"))?;
                let (note_dec, note_amt_raw) = (self.decimals_for_note(&note), note.amount_raw);
                let (max_fee, _) = self.broker_fees(&op_id).await?;
                (self.manifest.pool_vault.to_owned(), note_amt_raw, format_units_decimal(note_amt_raw, note_dec), max_fee.saturating_mul(550_000), "ETH".to_owned(), now + DEFAULT_QUOTE_TTL_SECS, None,
                 "PUBLIC EXIT WARNING: Ragequit publicly links this withdrawal directly to your original deposit address on-chain.".to_owned(), Some(note), None, None, None, None)
            }
        };

        let fee_dec_scale = if fee_sym == "ETH" { 18 } else { pool_decimals };
        let plan_sha256 = hash_plan(
            &op_id, self.manifest.chain_id, &req.kind, &processor, &req.asset_symbol, pool_amount_raw, fee_raw, expires,
            &self.state.last_verified_asp_root, req.recipient.as_deref(), recipient_vk.as_deref(),
            req.note_commitment.as_deref().or_else(|| selected_note.as_ref().map(|n| n.commitment.as_str())), req.prefer_yield_route,
        );
        let plan = PrivacyPoolsPreparedPlan {
            op_id: op_id.clone(), chain_id: self.manifest.chain_id, kind: req.kind.clone(), asset_symbol: req.asset_symbol.to_uppercase(),
            route_label, amount_decimal: display_amount_decimal, recipient: req.recipient.clone(), processor_address: processor,
            fee_decimal: format_units_decimal(fee_raw, fee_dec_scale), fee_symbol: fee_sym, expires_at_unix: expires, plan_sha256,
            privacy_impact_summary: summary, tor_circuit_scope: format!("pp-{op_id}"), requires_ragequit_ack: req.kind == PrivacyPoolsOpKind::RagequitPublicExit,
        };
        if let Some(ref note) = selected_note {
            self.prepared.retain(|_, existing| {
                existing.selected_note.as_ref().is_none_or(|n| n.nullifier != note.nullifier)
            });
        }
        self.prepared.insert(op_id, PreparedLiveOp {
            plan: plan.clone(), route, pool_asset_addr, amount_raw: pool_amount_raw, fee_raw,
            asp_root_at_prepare: self.state.last_verified_asp_root.clone(), selected_note, signed_fee_commitment: signed_fee,
            fee_commitment_expires_at_unix: fee_exp_opt, recipient_viewing_public_key: recipient_vk,
            max_underlying_in: max_in, min_underlying_out: min_out,
        });
        Ok(plan)
    }

    pub fn prepared_withdraw_info(&self, op_id: &str) -> Option<(String, String, String)> {
        let p = &self.prepared.get(op_id)?.plan;
        (p.kind == PrivacyPoolsOpKind::RelayedWithdraw).then(|| Some((p.recipient.clone()?, p.asset_symbol.clone(), p.amount_decimal.clone()))).flatten()
    }

    pub async fn execute(
        &mut self,
        req: &PrivacyPoolsExecuteRequest,
        signer: &PrivateKeySigner,
        _rpc: &QuorumRpc,
        report: &Report,
    ) -> Result<PrivacyPoolsExecutedReply, Failure> {
        Failure::reject_any(&[
            (!req.owner_authenticated, "Owner Touch ID / password authentication is required before execution.", "pp auth owner_required"),
            (self.state.consumed_plan_hashes.contains(&req.plan_sha256), "This Privacy Pools plan was already submitted.", "pp plan replay"),
        ])?;
        {
            let prep_ref = self.prepared.get(&req.op_id).ok_or_else(|| {
                Failure::rejected(
                    "Prepared Privacy Pools plan not found or already consumed.",
                    "pp exec unprepared",
                )
            })?;
            Failure::reject_any(&[
                (prep_ref.plan.chain_id != self.manifest.chain_id, "Prepared plan chain does not match active Privacy Pools session.", "pp exec chain_mismatch"),
                (prep_ref.plan.plan_sha256 != req.plan_sha256, "Plan hash mismatch; prepare a fresh quote.", "pp exec plan_mismatch"),
            ])?;
            if unix_now() >= prep_ref.plan.expires_at_unix {
                self.prepared.remove(&req.op_id);
                return Err(Failure::rejected(
                    "Prepared plan expired; refresh quote before sending.",
                    "pp exec expired",
                ));
            }
            Failure::reject_if(
                prep_ref.plan.kind == PrivacyPoolsOpKind::RagequitPublicExit && !req.explicit_ragequit_ack,
                "Explicit acknowledgement of public deposit-to-exit linkability is required for Ragequit.",
                "pp ragequit ack_required",
            )?;
        }
        // Validate live note & unlock worker BEFORE removing prepared plan so transient pre-proving
        // failures never destroy an unconsumed quote.
        let live_selected_note = {
            let prep_ref = self.prepared.get(&req.op_id).expect("validated prepared plan");
            if prep_ref.plan.kind != PrivacyPoolsOpKind::Deposit {
                Some(self.resolve_live_note_for_execute(prep_ref, &req.op_id)?)
            } else {
                None
            }
        };
        self.ensure_worker_unlocked(signer).await?;
        let prep = self.prepared.remove(&req.op_id).expect("validated prepared plan");
        let tier = CeremonyTier::for_chain_id(self.manifest.chain_id)?;
        let exec_op_id = format!("exec-{}", random_hex_tag());
        let owner_addr = signer.address();
        let owner_checksum = owner_addr.to_checksum(None);

        report(Progress::Step { step: Step::Proving });
        let exec_res: Result<(String, String), Failure> = async {
            let pair = match prep.plan.kind {
            PrivacyPoolsOpKind::Deposit => {
                let files = self.require_exec_circuit(tier, "deposit")?;
                self.execute_deposit_core(&exec_op_id, &prep, &files, &owner_checksum, signer, true, report).await?
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                let files = self.require_exec_circuit(tier, "ragequit")?;
                let note = live_selected_note.clone().ok_or_else(|| Failure::rejected("No note selected for Ragequit.", "pp ragequit no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp ragequit missing_secret"))?;
                let label_hex = parse_bn254_label_hex(&note.label)?;
                let mut nonce = self.broker_nonce(&exec_op_id, owner_addr).await?;
                let (max_fee, prio_fee) = self.broker_fees(&exec_op_id).await?;
                let allow_mainnet = self.allow_mainnet_signing(true);
                let ks_check = self.ensure_keystore_registered(&exec_op_id, signer, &mut nonce, max_fee, prio_fee, allow_mainnet, report).await?;
                if ks_check.sent_tx || !self.cached_keystore_leaves.iter().any(|l| l.eq_ignore_ascii_case(&ks_check.keystore_leaf)) {
                    self.refresh_keystore_tree_rpc_only(&exec_op_id).await?;
                }
                Failure::reject_if(
                    self.cached_keystore_leaves.is_empty(),
                    "Run Privacy Pools Sync to fetch live keystore Merkle leaves before Ragequit.",
                    "pp exec sync_trees_required",
                )?;
                let created_ts = self.state.note_created_timestamps.get(&note.commitment).copied().unwrap_or(0);
                let rq = self.call_worker("prove_and_encode_ragequit", json!({
                    "circuitFiles": files.to_worker_json(), "ownerAddress": owner_checksum,
                    "tokenId": note.pool_asset_address, "valueHex": format!("0x{:x}", note.amount_raw),
                    "labelHex": label_hex, "noteSecretHex": secret_hex,
                    "keystoreLeavesHex": self.cached_keystore_leaves,
                    "requireSyncedTrees": true,
                    "createdAtBlockHex": format!("0x{:x}", created_ts.max(1)),
                    "txHashHex": note_tx_hash(&note),
                    "verifyOnChain": { "rpcUrl": self.rpc_url, "verifierAddress": self.manifest.ragequit_verifier, "opId": exec_op_id },
                })).await?;
                Failure::reject_if(
                    !ks_bool(&rq, "localVerified") || !ks_bool(&rq, "onChainVerified"),
                    "Ragequit Groth16 proof failed verification.",
                    "pp ragequit proof_failed",
                )?;
                report(Progress::Step { step: Step::Sending });
                let signed = self.sign_eip1559(
                    self.manifest.pool_vault.to_owned(),
                    rq["calldata"].as_str().unwrap_or("").to_owned(),
                    "0".to_owned(),
                    nonce, 1_000_000, max_fee, prio_fee, allow_mainnet, signer,
                )?;
                let row_key = self.persist_preflight(
                    &exec_op_id, &prep, vec![note.nullifier.clone()], vec![], None,
                    Some(signed.tx_hash.clone()), Some(nonce), None, Some(owner_checksum.clone()),
                )?;
                let hash = self.broadcast_and_reconcile_signed(&exec_op_id, &row_key, &signed.tx_hash, &signed.raw_tx_hex, report).await?;
                (hash, self.reply_status_for_row(&row_key, &prep.plan.kind).to_owned())
            }
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                Failure::reject_if(
                    self.cached_state_leaves.is_empty() || self.cached_keystore_leaves.is_empty() || self.cached_asp_leaves.is_empty(),
                    "Run Privacy Pools Sync to fetch live state, keystore, and ASP Merkle trees before executing.",
                    "pp exec sync_trees_required",
                )?;
                let live_asp = self.call_worker("get_latest_asp_root", json!({
                    "rpcUrl": self.rpc_url, "aspRegistry": self.manifest.asp_registry, "opId": exec_op_id,
                })).await?;
                Failure::reject_if(
                    live_asp["onChainRoot"].as_str() != Some(prep.asp_root_at_prepare.as_str())
                        || self.state.last_verified_asp_root != prep.asp_root_at_prepare,
                    "On-chain ASP root drifted after quote preparation; re-sync and prepare a fresh plan.",
                    "pp exec asp_root_drift",
                )?;
                let note = live_selected_note.clone().ok_or_else(|| Failure::rejected("No ASP-approved note selected.", "pp exec no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp exec missing_secret"))?;
                let mut created_ts = self.state.note_created_timestamps.get(&note.commitment).copied().unwrap_or(0);
                if created_ts < MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS
                    && let Ok(ts) = self.fetch_commitment_timestamp(&exec_op_id, &note.commitment).await
                    && ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS
                {
                    created_ts = ts;
                    self.record_commitment_ts(&note.commitment, ts);
                    let _ = self.vault_store.save(&self.state);
                }
                Failure::reject_if(
                    created_ts < MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS,
                    "Input note does not have a confirmed on-chain commitment timestamp yet; wait for confirmation and re-sync.",
                    "pp exec missing_commitment_timestamp",
                )?;
                let change_secret = random_bn254_scalar_hex()?;
                let change_raw = note.amount_raw.saturating_sub(prep.amount_raw.saturating_add(prep.fee_raw));
                let label_hex = parse_bn254_label_hex(&note.label)?;
                let is_private_transfer = prep.plan.kind == PrivacyPoolsOpKind::PrivateTransfer;
                let circuit_name = if is_private_transfer && change_raw > 0 { "transact_1x2" } else { "transact_1x1" };
                let files = self.require_exec_circuit(tier, circuit_name)?;
                let checked_recipient = prep.plan.recipient.as_deref()
                    .and_then(|r| hex_address(r.trim()))
                    .map(|a| a.to_checksum(None))
                    .ok_or_else(|| Failure::invalid_request(
                        if is_private_transfer { "Valid recipient address is required for private transfer." } else { "Valid payout recipient address is required for withdrawal." },
                        "pp exec recipient",
                    ))?;
                let (recipient_addr, recipient_secret, recipient_val_hex, recipient_vk, amount_out_hex, payout_recipient) = if is_private_transfer {
                    let vk = prep.recipient_viewing_public_key.clone().ok_or_else(|| {
                        Failure::rejected("Recipient viewing public key missing from prepared plan.", "pp recipient viewing_key_unregistered")
                    })?;
                    (Some(checked_recipient), Some(random_bn254_scalar_hex()?), Some(format!("0x{:x}", prep.amount_raw)), Some(vk), format!("0x{:x}", prep.fee_raw), None)
                } else {
                    (None, None, None, None, format!("0x{:x}", prep.amount_raw.saturating_add(prep.fee_raw)), Some(checked_recipient))
                };
                let tx_res = self.call_worker("prove_and_encode_transact", json!({
                    "circuitFiles": files.to_worker_json(), "ownerAddress": owner_checksum,
                    "tokenId": note.pool_asset_address, "inputValueHex": format!("0x{:x}", note.amount_raw),
                    "changeValueHex": format!("0x{:x}", change_raw),
                    "amountOutHex": amount_out_hex,
                    "labelHex": label_hex, "inputNoteSecretHex": secret_hex, "changeNoteSecretHex": change_secret,
                    "contextHex": "auto",
                    "processorAddress": prep.plan.processor_address,
                    "signedFeeCommitment": prep.signed_fee_commitment,
                    "payoutRecipientAddress": payout_recipient,
                    "feeAmount": prep.fee_raw.to_string(),
                    "extraGas": false,
                    "isWithdraw": !is_private_transfer,
                    "minUnderlyingOut": prep.min_underlying_out.map(|v| v.to_string()),
                    "aspLeavesHex": self.cached_asp_leaves,
                    "stateLeavesHex": self.cached_state_leaves,
                    "keystoreLeavesHex": self.cached_keystore_leaves,
                    "requireSyncedTrees": true,
                    "recipientAddress": recipient_addr,
                    "recipientNoteSecretHex": recipient_secret,
                    "recipientValueHex": recipient_val_hex,
                    "recipientViewingPublicKey": recipient_vk,
                    "createdAtTimestampHex": format!("0x{created_ts:x}"),
                    "txHashHex": note_tx_hash(&note),
                })).await?;
                Failure::reject_if(
                    !ks_bool(&tx_res, "localVerified"),
                    format!("{circuit_name} Groth16 proof failed verification."),
                    "pp transact proof_failed",
                )?;
                let mut output_commitments = Vec::new();
                let pending_change_note = if change_raw > 0 {
                    let req_str = |k, place| tx_res[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| Failure::internal(place));
                    let change_commitment = req_str("changeCommitment", "pp transact missing change_commitment")?;
                    let change_nullifier = req_str("changeNullifier", "pp transact missing change_nullifier")?;
                    let change_label = tx_res["changeLabel"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| note.label.clone());
                    let change_note = PrivacyPoolsNoteRecord {
                        commitment: change_commitment.clone(), nullifier: change_nullifier, label: change_label,
                        asset_symbol: prep.plan.asset_symbol.clone(), pool_asset_address: prep.pool_asset_addr.clone(),
                        amount_raw: change_raw, status: PrivacyPoolsNoteStatus::InFlight, deposit_tx_hash: None, created_at_unix: unix_now(),
                    };
                    self.state.note_secrets.insert(change_commitment.clone(), change_secret);
                    if let Some(lh) = self.state.note_label_hashes.get(&note.commitment).cloned() {
                        self.state.note_label_hashes.insert(change_commitment.clone(), lh);
                    }
                    self.state.push_note_unique(change_note.clone());
                    output_commitments.push(change_commitment);
                    Some(change_note)
                } else {
                    None
                };
                let row_key = self.persist_preflight(
                    &exec_op_id, &prep, vec![note.nullifier.clone()], output_commitments.clone(), pending_change_note,
                    None, None, prep.fee_commitment_expires_at_unix, Some(owner_checksum.clone()),
                )?;
                report(Progress::Step { step: Step::Sending });
                let endpoint = format!(
                    "{}/v1/relay/evm/{}/{}",
                    self.relayer_base_url.trim_end_matches('/'),
                    self.manifest.chain_id,
                    if prep.plan.kind == PrivacyPoolsOpKind::RelayedWithdraw { "withdrawal" } else { "transfer" }
                );
                let resp = self.broker.post_json(BrokerRole::PpRelayer, &exec_op_id, endpoint, &tx_res["relayPayload"], "pp broker json").await
                    .map_err(|_| Failure::new(Code::Network, "Relayer submission timed out or failed; recovery row saved in CSW2. Run Reconcile before retrying.", "pp relayer submit_ambiguous"))?;
                let hash = parse_nonzero_tx_hash(resp["txHash"].as_str().or_else(|| resp["hash"].as_str()), "pp relayer tx_hash")?;
                for n in &mut self.state.notes {
                    if output_commitments.contains(&n.commitment) {
                        n.deposit_tx_hash = Some(hash.clone());
                    }
                }
                if let Some(r) = self.state.recovery_rows.get_mut(&row_key) {
                    r.tx_hash = Some(hash.clone());
                    if let Some(ref mut pending_out) = r.pending_output_note {
                        pending_out.deposit_tx_hash = Some(hash.clone());
                    }
                }
                self.vault_store.save(&self.state)?;
                report(Progress::Step { step: Step::Confirming });
                let _ = self.reconcile_rows_inner(Some(&exec_op_id)).await;
                self.vault_store.save(&self.state)?;
                (hash, self.reply_status_for_row(&row_key, &prep.plan.kind).to_owned())
            }
            };
            Ok(pair)
        }.await;
        self.evict_worker();
        let (tx_hash, status) = exec_res?;
        Ok(PrivacyPoolsExecutedReply {
            op_id: exec_op_id.clone(),
            tx_hash,
            status,
            tor_circuit_scope: format!("pp-{exec_op_id}"),
            state: self.live_state(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_deposit_core(
        &mut self, exec_op_id: &str, prep: &PreparedLiveOp, files: &VerifiedCircuitFiles,
        owner_checksum: &str, funding_signer: &PrivateKeySigner, register_keystore: bool, report: &Report,
    ) -> Result<(String, String), Failure> {
        let (note_secret, deposit_secret) = (random_bn254_scalar_hex()?, random_bn254_scalar_hex()?);
        let (router_mode, value_wei, to_contract) = match &prep.route {
            AssetRoute::DirectPoolAsset { pool_asset_address, .. } => {
                (Value::Null, if AssetRoute::is_native_eth(pool_asset_address) { prep.amount_raw } else { 0 }, self.manifest.entrypoint.to_owned())
            }
            AssetRoute::YieldShareWrapped { pp_router_address, native_mode, .. } => {
                if *native_mode { (json!("native"), prep.max_underlying_in.unwrap_or(prep.amount_raw), pp_router_address.clone()) }
                else { (json!("erc20"), 0, pp_router_address.clone()) }
            }
        };
        let dep = self.call_worker("prove_and_encode_deposit", json!({
            "circuitFiles": files.to_worker_json(),
            "ownerAddress": owner_checksum,
            "noteSecretHex": note_secret,
            "depositSecretHex": deposit_secret,
            "aspPublicKey": self.manifest.asp_x25519_public_key,
            "routerMode": router_mode,
            "maxUnderlyingIn": prep.max_underlying_in.map(|v| v.to_string()),
            "witness": { "tokenId": prep.pool_asset_addr, "value": format!("0x{:x}", prep.amount_raw), "context": "auto" },
            "verifyOnChain": { "rpcUrl": self.rpc_url, "verifierAddress": self.manifest.deposit_verifier, "opId": exec_op_id },
        })).await?;
        if dep["localVerified"] != Value::Bool(true) || dep["onChainVerified"] != Value::Bool(true) {
            return Err(Failure::rejected("Deposit Groth16 proof failed verification.", "pp deposit proof_failed"));
        }
        let (commitment, nullifier, label, label_hash) = (
            dep["commitment"].as_str().unwrap_or_default().to_owned(),
            dep["nullifier"].as_str().unwrap_or_default().to_owned(),
            dep["label"].as_str().unwrap_or_default().to_owned(),
            dep["labelHash"].as_str().unwrap_or_default().to_owned(),
        );
        report(Progress::Step { step: Step::Sending });
        let funding_addr = funding_signer.address();
        let (mut nonce, (max_fee, prio_fee), allow_mainnet) = (
            self.broker_nonce(exec_op_id, funding_addr).await?,
            self.broker_fees(exec_op_id).await?,
            self.allow_mainnet_signing(false),
        );
        if register_keystore {
            // Ensure on-chain Keystore registration (authPolicy + viewingKey) BEFORE deposit so
            // Ragequit, private spends, and inbound private transfers work on fresh accounts.
            self.ensure_keystore_registered(exec_op_id, funding_signer, &mut nonce, max_fee, prio_fee, allow_mainnet, report).await?;
        }
        // Complete ERC-20 allowance approval BEFORE consuming plan_sha256 / committing preflight row.
        if let Some((erc20_addr, spender)) = erc20_approval_target(&prep.route, self.manifest.entrypoint) {
            let needed = prep.max_underlying_in.unwrap_or(prep.amount_raw);
            if self.broker_erc20_allowance(exec_op_id, erc20_addr, funding_addr, spender).await? < U256::from(needed) {
                report(Progress::Step { step: Step::Confirming });
                self.broker_approve_and_confirm(exec_op_id, erc20_addr, spender, needed, nonce, max_fee, prio_fee, allow_mainnet, funding_signer).await?;
                nonce = nonce.saturating_add(1);
                report(Progress::Step { step: Step::Sending });
            }
        }
        // Sign deposit transaction FIRST so its deterministic tx_hash and nonce are persisted
        // in CSW2 BEFORE broadcast — preventing secret loss if the broadcast reply drops.
        let signed = self.sign_eip1559(
            to_contract, dep["calldata"].as_str().unwrap_or("").to_owned(), value_wei.to_string(),
            nonce, 1_500_000, max_fee, prio_fee, allow_mainnet, funding_signer,
        )?;
        let in_flight_note = PrivacyPoolsNoteRecord {
            commitment: commitment.clone(), nullifier, label,
            asset_symbol: prep.plan.asset_symbol.clone(), pool_asset_address: prep.pool_asset_addr.clone(),
            amount_raw: prep.amount_raw, status: PrivacyPoolsNoteStatus::InFlight,
            deposit_tx_hash: Some(signed.tx_hash.clone()), created_at_unix: unix_now(),
        };
        self.state.note_secrets.insert(commitment.clone(), note_secret);
        if !label_hash.is_empty() {
            self.state.note_label_hashes.insert(commitment.clone(), label_hash);
        }
        self.state.push_note_unique(in_flight_note.clone());
        let row_key = self.persist_preflight(
            exec_op_id, prep, vec![], vec![commitment], Some(in_flight_note),
            Some(signed.tx_hash.clone()), Some(nonce), None, Some(funding_addr.to_checksum(None)),
        )?;
        let hash = self.broadcast_and_reconcile_signed(exec_op_id, &row_key, &signed.tx_hash, &signed.raw_tx_hex, report).await?;
        Ok((hash, self.reply_status_for_row(&row_key, &prep.plan.kind).to_owned()))
    }

    /// Deposits directly into Privacy Pools v2 from an isolated ephemeral `funding_signer`
    /// while binding private note ownership to `main_owner_signer` (zero on-chain main-EOA tx).
    pub async fn deposit_from_funding_signer(
        &mut self, asset_symbol: &str, amount_units: u128, main_owner_signer: &PrivateKeySigner,
        funding_signer: &PrivateKeySigner, report: &Report,
    ) -> Result<(String, String, String), Failure> {
        if funding_signer.address() == main_owner_signer.address() { return Err(Failure::rejected("Refused Privacy Pools deposit: ephemeral funding signer collides with main public EOA.", "pp ephemeral collision")); }
        if amount_units == 0 { return Err(Failure::invalid_request("Deposit amount must be greater than zero.", "pp ephemeral zero_amount")); }
        let tier = CeremonyTier::for_chain_id(self.manifest.chain_id)?;
        let files = self.verified_circuit_on_disk(tier, "deposit").ok_or_else(|| Failure::rejected("Pre-warm Privacy Pools circuits first (missing deposit).", "pp ephemeral prewarm_required"))?;
        if !self.state.verifier_codehash_verified || self.state.last_verified_asp_root.is_empty() { return Err(Failure::rejected("Run Privacy Pools Sync to verify the ASP root and verifiers first.", "pp ephemeral sync_required")); }
        let (route, pool_asset_addr, external_decimals, pool_decimals, min_pool_raw, route_label) = self.select_route(asset_symbol, false)?;
        self.ensure_worker_unlocked(main_owner_signer).await?;
        let (exec_op_id, owner_checksum) = (format!("exec-eph-{}", random_hex_tag()), main_owner_signer.address().to_checksum(None));
        let (pool_amount_raw, max_underlying_in, to_contract, display_amount) = match &route {
            AssetRoute::DirectPoolAsset { .. } => {
                if amount_units < min_pool_raw { return Err(Failure::rejected(format!("Minimum Privacy Pools deposit is {} {}.", format_units_decimal(min_pool_raw, pool_decimals), asset_symbol.to_uppercase()), "pp ephemeral min_amount")); }
                (amount_units, None, self.manifest.entrypoint.to_owned(), format_units_decimal(amount_units, external_decimals))
            }
            AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_token_address, pp_router_address, .. } => {
                let (mut shares_raw, mut max_in_raw) = self.quote_yield_deposit_raw(&exec_op_id, share_token_address, pp_router_address, amount_units).await?;
                if max_in_raw > amount_units {
                    (shares_raw, max_in_raw) = self.quote_yield_deposit_raw(&exec_op_id, share_token_address, pp_router_address, amount_units.saturating_mul(995) / 1000).await?;
                }
                if shares_raw < min_pool_raw || max_in_raw > amount_units { return Err(Failure::rejected(format!("Minimum Privacy Pools deposit is {} {} shares (available {} {}).", format_units_decimal(min_pool_raw, pool_decimals), share_symbol, format_units_decimal(amount_units, external_decimals), external_symbol), "pp ephemeral min_amount")); }
                (shares_raw, Some(max_in_raw), pp_router_address.clone(), format_units_decimal(max_in_raw, external_decimals))
            }
        };
        report(Progress::Step { step: Step::Proving });
        let synth_prep = PreparedLiveOp {
            plan: PrivacyPoolsPreparedPlan {
                op_id: exec_op_id.clone(), chain_id: self.manifest.chain_id, kind: PrivacyPoolsOpKind::Deposit,
                asset_symbol: asset_symbol.to_uppercase(), route_label, amount_decimal: display_amount.clone(),
                recipient: None, processor_address: to_contract, fee_decimal: "0".into(), fee_symbol: "ETH".into(),
                expires_at_unix: unix_now() + 300, plan_sha256: format!("eph-{exec_op_id}"),
                privacy_impact_summary: "Ephemeral funding vault deposit into Privacy Pools v2 over Tor.".into(),
                tor_circuit_scope: format!("pp-{exec_op_id}"), requires_ragequit_ack: false,
            },
            route, pool_asset_addr, amount_raw: pool_amount_raw, fee_raw: 0,
            asp_root_at_prepare: self.state.last_verified_asp_root.clone(), selected_note: None,
            signed_fee_commitment: None, fee_commitment_expires_at_unix: None,
            recipient_viewing_public_key: None, max_underlying_in, min_underlying_out: None,
        };
        let (hash, out_status) = self.execute_deposit_core(&exec_op_id, &synth_prep, &files, &owner_checksum, funding_signer, false, report).await?;
        self.evict_worker();
        Ok((hash, display_amount, out_status))
    }

    pub async fn reconcile(&mut self, op_id: Option<&str>, signer: &PrivateKeySigner) -> Result<PrivacyPoolsLiveState, Failure> {
        self.ensure_worker_unlocked(signer).await?;
        self.reconcile_rows_inner(op_id).await?;
        self.vault_store.save(&self.state)?;
        self.evict_worker();
        Ok(self.live_state_for(op_id.map(str::to_owned).as_slice()))
    }

    fn reply_status_for_row(&self, row_key: &str, kind: &PrivacyPoolsOpKind) -> &'static str {
        match (kind, self.state.recovery_rows.get(row_key).map(|r| r.status.as_str())) {
            (PrivacyPoolsOpKind::Deposit, Some("deposit_asp_screening_pending")) => "asp_screening_pending",
            (PrivacyPoolsOpKind::Deposit, Some("confirmed_on_chain")) => "confirmed_on_chain",
            (PrivacyPoolsOpKind::Deposit, Some("deposit_reverted")) => "deposit_reverted",
            (PrivacyPoolsOpKind::Deposit, Some("deposit_dropped")) => "deposit_dropped",
            (PrivacyPoolsOpKind::RagequitPublicExit, Some("confirmed_on_chain")) => "ragequit_confirmed",
            (PrivacyPoolsOpKind::RagequitPublicExit, Some("reverted_on_chain")) => "ragequit_reverted",
            (PrivacyPoolsOpKind::RagequitPublicExit, Some("dropped_on_chain")) => "dropped_on_chain",
            (PrivacyPoolsOpKind::RagequitPublicExit, _) => "ragequit_in_flight",
            (_, Some("confirmed_on_chain")) => "confirmed_on_chain",
            (_, Some("reverted_on_chain")) => "reverted_on_chain",
            (_, Some("dropped_on_chain")) => "dropped_on_chain",
            (_, Some("expired_not_spent")) => "expired_not_spent",
            (_, Some("outcome_unknown")) => "outcome_unknown",
            _ => "in_flight_submitted",
        }
    }

    fn resolve_live_note_for_execute(&self, prep: &PreparedLiveOp, current_op_id: &str) -> Result<PrivacyPoolsNoteRecord, Failure> {
        let prep_note = prep.selected_note.as_ref().ok_or_else(|| {
            if prep.plan.kind == PrivacyPoolsOpKind::RagequitPublicExit {
                Failure::rejected("No note selected for Ragequit.", "pp ragequit no_note")
            } else {
                Failure::rejected("No ASP-approved note selected.", "pp exec no_note")
            }
        })?;
        let live = self.state.notes.iter().find(|n| {
            n.commitment == prep_note.commitment && n.nullifier == prep_note.nullifier
        }).cloned().ok_or_else(|| {
            Failure::rejected("Prepared note is no longer present in local CSW2 vault.", "pp exec note_missing")
        })?;
        let status_ok = match prep.plan.kind {
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                live.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
            }
            PrivacyPoolsOpKind::RagequitPublicExit => is_active_note(live.status),
            PrivacyPoolsOpKind::Deposit => false,
        };
        let now = unix_now();
        let reserved_by_other = self.prepared.iter().any(|(id, other)| {
            id != current_op_id
                && other.plan.expires_at_unix > now
                && other.selected_note.as_ref().is_some_and(|n| n.nullifier == live.nullifier)
        });
        Failure::reject_if(
            live.amount_raw != prep_note.amount_raw,
            "Prepared note balance no longer matches local CSW2 vault.",
            "pp exec note_stale",
        )?;
        Failure::reject_if(
            !status_ok,
            format!("Prepared note is no longer eligible for execution (current status: {:?}).", live.status),
            "pp exec note_status_stale",
        )?;
        Failure::reject_any(&[
            (self.in_flight_nullifiers().contains(live.nullifier.as_str()), "Prepared note nullifier is already locked by an in-flight Privacy Pools operation.", "pp exec note_in_flight"),
            (reserved_by_other, "Prepared note nullifier is already reserved by another active prepared plan.", "pp exec note_reserved"),
        ])?;
        Ok(live)
    }

    async fn reconcile_after_broadcast(&mut self, exec_op_id: &str, row_key: &str) {
        for attempt in 0..5 {
            let _ = self.reconcile_rows_inner(Some(exec_op_id)).await;
            if self.state.recovery_rows.get(row_key).is_none_or(|r| r.status != "in_flight") {
                return;
            }
            if attempt < 4 {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
    }

    async fn confirm_spent_row(&mut self, row_key: &str, row: &PrivacyPoolsRecoveryRow) -> Result<(), Failure> {
        self.apply_spend_reconcile_outcome(row_key, row, true, false, false)?;
        // Fetch real on-chain commitment timestamp for every confirmed change note.
        for comm in &row.output_commitments {
            let ts_op = format!("reconcile-ts-{}", random_hex_tag());
            if let Ok(ts) = self.fetch_commitment_timestamp(&ts_op, comm).await {
                self.record_commitment_ts(comm, ts);
            }
        }
        Ok(())
    }

    async fn reconcile_rows_inner(&mut self, only_op: Option<&str>) -> Result<(), Failure> {
        let targets: Vec<(String, PrivacyPoolsRecoveryRow)> = self.state.recovery_rows.iter()
            .filter(|(_, r)| matches!(r.status.as_str(), "in_flight" | "outcome_unknown") && only_op.is_none_or(|id| r.op_id == id))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (row_key, row) in targets {
            if row.input_nullifiers.is_empty() {
                self.reconcile_deposit_row(&row_key, &row).await?;
                continue;
            }
            let check = self.check_nullifiers_spent_worker(&format!("reconcile-{}", random_hex_tag()), &row.input_nullifiers).await?;
            let spent = check["anySpent"] == Value::Bool(true);
            let is_rq = row.kind == PrivacyPoolsOpKind::RagequitPublicExit;
            if spent {
                self.confirm_spent_row(&row_key, &row).await?;
                continue;
            }

            // Nullifier is NOT spent yet. Determine whether tx reverted, dropped/expired, or is still live!
            let revert_or_drop_status: Option<(&'static str, bool)> =
                if let Some(txh) = row.tx_hash.as_deref() {
                    let rec_op = format!("reconcile-tx-{}", random_hex_tag());
                    match self.broker_tx_receipt(&rec_op, txh).await? {
                        Some(r) if is_receipt_success(&r) => {
                            if is_rq || !is_relayer_row_expired(&row) {
                                continue;
                            }
                            match self.verify_succeeded_receipt_state(&row, &r).await? {
                                ReceiptExpiryCheck::KeepInFlight => continue,
                                ReceiptExpiryCheck::ConfirmedSpent => {
                                    self.confirm_spent_row(&row_key, &row).await?;
                                    continue;
                                }
                                ReceiptExpiryCheck::ExpiredUnspent => {
                                    let recheck_op = format!("reconcile-recheck-{}", random_hex_tag());
                                    let recheck_nf = self
                                        .check_nullifiers_spent_worker(&recheck_op, &row.input_nullifiers)
                                        .await?;
                                    if recheck_nf["anySpent"] == Value::Bool(true) {
                                        self.confirm_spent_row(&row_key, &row).await?;
                                        continue;
                                    }
                                    // Preserve note_secrets on expired_not_spent as defense in depth.
                                    Some(("expired_not_spent", false))
                                }
                            }
                        }
                        Some(_) => Some(("reverted_on_chain", true)),
                        None => {
                            if is_rq {
                                let nonce_consumed = self.is_row_nonce_consumed(&rec_op, &row).await;
                                let vanished_after_grace =
                                    self.is_tx_vanished_after_grace(&rec_op, &row, txh).await;
                                if nonce_consumed || vanished_after_grace {
                                    // TOCTOU guard: our tx may have mined between receipt and nonce checks.
                                    // Re-verify spentNullifiers AND receipt after observing nonce/vanish.
                                    let nf_op = format!("reconcile-recheck-{}", random_hex_tag());
                                    let recheck_nf = self
                                        .check_nullifiers_spent_worker(&nf_op, &row.input_nullifiers)
                                        .await?;
                                    if recheck_nf["anySpent"] == Value::Bool(true) {
                                        self.confirm_spent_row(&row_key, &row).await?;
                                        continue;
                                    }
                                    let rc_op = format!("reconcile-recheck-{}", random_hex_tag());
                                    match self.broker_tx_receipt(&rc_op, txh).await? {
                                        Some(r) if is_receipt_success(&r) => continue,
                                        Some(_) => Some(("reverted_on_chain", true)),
                                        None => Some(("dropped_on_chain", nonce_consumed)),
                                    }
                                } else {
                                    continue;
                                }
                            } else if is_relayer_row_expired(&row)
                                && matches!(self.broker_tx_by_hash(&rec_op, txh).await, Ok(None))
                            {
                                Some(("expired_not_spent", false))
                            } else {
                                continue;
                            }
                        }
                    }
                } else {
                    // Ambiguous relayer timeout (`tx_hash == None`): NEVER release input note or drop
                    // pending change note until the relayer's signed fee commitment has expired + grace!
                    if !is_relayer_row_expired(&row) {
                        self.apply_spend_reconcile_outcome(&row_key, &row, false, false, false)?;
                        continue;
                    }
                    Some(("expired_not_spent", false))
                };

            if let Some((final_status, remove_secrets)) = revert_or_drop_status {
                self.apply_spend_reconcile_outcome(
                    &row_key,
                    &row,
                    false,
                    true,
                    remove_secrets,
                )?;
                self.set_row_status(&row_key, final_status, false);
            }
        }
        Ok(())
    }

    fn set_row_status(&mut self, row_key: &str, status: &str, clear_pending: bool) {
        if let Some(entry) = self.state.recovery_rows.get_mut(row_key) {
            entry.status = status.to_owned();
            if clear_pending {
                entry.pending_output_note = None;
            }
        }
    }

    async fn verify_succeeded_receipt_state(
        &mut self,
        row: &PrivacyPoolsRecoveryRow,
        receipt: &Value,
    ) -> Result<ReceiptExpiryCheck, Failure> {
        let Some(rcpt_block) = parse_hex_u64_strict(receipt["blockNumber"].as_str()) else {
            return Ok(ReceiptExpiryCheck::KeepInFlight);
        };
        let recheck_op = format!("reconcile-recheck-{}", random_hex_tag());
        let latest_blk = self
            .broker_rpc(&recheck_op, "eth_getBlockByNumber", json!(["latest", false]))
            .await?;
        let Some(latest_block) = parse_hex_u64_strict(latest_blk["number"].as_str()) else {
            return Ok(ReceiptExpiryCheck::KeepInFlight);
        };
        if latest_block < rcpt_block {
            return Ok(ReceiptExpiryCheck::KeepInFlight);
        }
        let block_tag = format!("0x{latest_block:x}");
        if self
            .are_any_nullifiers_spent_at_block(&recheck_op, &row.input_nullifiers, &block_tag)
            .await?
        {
            return Ok(ReceiptExpiryCheck::ConfirmedSpent);
        }
        let Some(latest_ts) = parse_hex_u64_strict(latest_blk["timestamp"].as_str())
            .and_then(|t| i64::try_from(t).ok())
        else {
            return Ok(ReceiptExpiryCheck::KeepInFlight);
        };
        if !is_relayer_row_expired_at(row, latest_ts) {
            return Ok(ReceiptExpiryCheck::KeepInFlight);
        }
        Ok(ReceiptExpiryCheck::ExpiredUnspent)
    }

    async fn is_tx_vanished_after_grace(
        &mut self,
        rec_op: &str,
        row: &PrivacyPoolsRecoveryRow,
        txh: &str,
    ) -> bool {
        unix_now().saturating_sub(row.created_at_unix) >= DROPPED_TX_GRACE_SECS
            && matches!(self.broker_tx_by_hash(rec_op, txh).await, Ok(None))
    }

    fn apply_spend_reconcile_outcome(
        &mut self,
        row_key: &str,
        row: &PrivacyPoolsRecoveryRow,
        spent: bool,
        receipt_reverted: bool,
        remove_secrets: bool,
    ) -> Result<(), Failure> {
        let is_rq = row.kind == PrivacyPoolsOpKind::RagequitPublicExit;
        let default_restore_status = if is_rq {
            PrivacyPoolsNoteStatus::AspScreeningPending
        } else {
            PrivacyPoolsNoteStatus::AspApprovedSpendable
        };
        if !spent {
            if !receipt_reverted {
                // Ambiguous relayer timeout (tx_hash is None) or pending: NEVER unlock input note
                // or delete the InFlight change note/secret without on-chain finality proof.
                self.set_row_status(row_key, "outcome_unknown", false);
                return Ok(());
            }
            for n in &mut self.state.notes {
                if row.input_nullifiers.contains(&n.nullifier) {
                    let target = row.pre_flight_note_statuses.get(&n.nullifier).copied().unwrap_or(default_restore_status);
                    if n.status != target {
                        n.status = transition_note_status(n.status, target)?;
                    }
                }
            }
            if !row.output_commitments.is_empty() {
                self.cleanup_in_flight_outputs(&row.output_commitments, remove_secrets);
            }
            self.set_row_status(row_key, "reverted_on_chain", remove_secrets);
            return Ok(());
        }

        let target_in_status = if is_rq { PrivacyPoolsNoteStatus::RagequitExited } else { PrivacyPoolsNoteStatus::Spent };
        let mut cleared_deposit_commitments = Vec::new();
        for n in &mut self.state.notes {
            if row.input_nullifiers.contains(&n.nullifier) && n.status != target_in_status {
                n.status = transition_note_status(n.status, target_in_status)?;
                cleared_deposit_commitments.push(n.commitment.clone());
            }
            if row.output_commitments.contains(&n.commitment) && n.status != PrivacyPoolsNoteStatus::AspApprovedSpendable {
                n.status = transition_note_status(n.status, PrivacyPoolsNoteStatus::AspApprovedSpendable)?;
                if n.deposit_tx_hash.is_none() { n.deposit_tx_hash = row.tx_hash.clone(); }
            }
        }
        for comm in &cleared_deposit_commitments {
            for r in self.state.recovery_rows.values_mut() {
                if r.status == "deposit_asp_screening_pending" && r.output_commitments.contains(comm) {
                    r.status = "confirmed_on_chain".to_owned();
                }
            }
        }
        if let Some(mut change_note) = row.pending_output_note.clone() {
            if change_note.status != PrivacyPoolsNoteStatus::AspApprovedSpendable {
                change_note.status = transition_note_status(change_note.status, PrivacyPoolsNoteStatus::AspApprovedSpendable)?;
            }
            if change_note.deposit_tx_hash.is_none() { change_note.deposit_tx_hash = row.tx_hash.clone(); }
            self.state.push_note_unique(change_note);
        }
        self.set_row_status(row_key, "confirmed_on_chain", true);
        Ok(())
    }

    async fn broadcast_and_reconcile_signed(&mut self, exec_op_id: &str, row_key: &str, expected_hash: &str, raw_tx_hex: &str, report: &Report) -> Result<String, Failure> {
        // Leave the persisted preflight row `in_flight` and preserve `note_secrets` on any
        // broadcast error: a raw RPC error string cannot prove non-inclusion under the
        // hostile-RPC threat model below. Reconcile clears it only after verified nonce
        // consumption or grace-window + TOCTOU re-checks.
        let hash = self.broadcast_raw_tx(exec_op_id, raw_tx_hex).await?;
        if !hash.eq_ignore_ascii_case(expected_hash) {
            // Fail closed: NEVER overwrite `expected_hash` with an RPC-supplied hash (a hostile RPC
            // could forward our real deposit while returning an unrelated reverted tx hash, causing
            // reconcile to delete `note_secrets` and permanently strand funds).
            return Err(Failure::new(
                Code::Network,
                "RPC returned a transaction hash that disagrees with the locally signed transaction; preserving local recovery state and note secrets.",
                "pp rpc tx_hash_mismatch",
            ));
        }
        report(Progress::Step { step: Step::Confirming });
        self.reconcile_after_broadcast(exec_op_id, row_key).await;
        self.vault_store.save(&self.state)?;
        Ok(expected_hash.to_owned())
    }

    async fn is_row_nonce_consumed(&mut self, rec_op: &str, row: &PrivacyPoolsRecoveryRow) -> bool {
        if let (Some(tx_nonce), Some(signer_str)) = (row.tx_nonce, row.signer_address.as_deref())
            && let Ok(addr) = signer_str.parse::<Address>()
        {
            self.broker_nonce_tag(rec_op, addr, "latest", "pp confirmed_nonce").await.ok().is_some_and(|n| n > tx_nonce)
        } else { false }
    }

    fn cleanup_reverted_in_flight_outputs(&mut self, output_commitments: &[String]) {
        self.cleanup_in_flight_outputs(output_commitments, true);
    }

    fn cleanup_in_flight_outputs(&mut self, output_commitments: &[String], remove_secrets: bool) {
        self.state.notes.retain(|n| !(output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight));
        if remove_secrets {
            for c in output_commitments {
                if !self.state.notes.iter().any(|n| &n.commitment == c) {
                    self.state.note_secrets.remove(c);
                    self.state.note_label_hashes.remove(c);
                }
            }
        }
    }

    fn promote_deposit_commitment(
        &mut self, comm: &str, target_status: PrivacyPoolsNoteStatus, tx_hash: Option<&str>,
        pending_note: Option<&PrivacyPoolsNoteRecord>, in_flight_only: bool,
    ) -> Result<(), Failure> {
        for n in &mut self.state.notes {
            let regressive = n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
                && target_status == PrivacyPoolsNoteStatus::AspScreeningPending;
            let eligible = !regressive && if in_flight_only { n.status == PrivacyPoolsNoteStatus::InFlight } else { n.status != target_status };
            if n.commitment == comm && eligible {
                n.status = transition_note_status(n.status, target_status)?;
                if let Some(txh) = tx_hash { n.deposit_tx_hash = Some(txh.to_owned()); }
            }
        }
        if let Some(mut pending) = pending_note.cloned() && pending.commitment == comm {
            pending.status = target_status;
            if let Some(txh) = tx_hash { pending.deposit_tx_hash = Some(txh.to_owned()); }
            self.state.push_note_unique(pending);
        }
        Ok(())
    }

    async fn reconcile_deposit_row(&mut self, row_key: &str, row: &PrivacyPoolsRecoveryRow) -> Result<(), Failure> {
        let rec_op = format!("reconcile-dep-{}", random_hex_tag());
        if let Some(txh) = row.tx_hash.as_deref()
            && let Some(receipt) = self.broker_tx_receipt(&rec_op, txh).await?
        {
            if is_receipt_success(&receipt) {
                let mut block_ts_fallback: Option<u64> = None;
                if let Some(blk_hex) = receipt["blockNumber"].as_str()
                    && let Ok(blk) = self.broker_rpc(&rec_op, "eth_getBlockByNumber", json!([blk_hex, false])).await
                {
                    block_ts_fallback = parse_hex_u64_strict(blk["timestamp"].as_str());
                }
                let mut all_approved = !row.output_commitments.is_empty();
                for comm in &row.output_commitments {
                    let on_chain_ts = self.fetch_commitment_timestamp(&rec_op, comm).await.ok().filter(|&t| t >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS)
                        .or(block_ts_fallback.filter(|&t| t >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS));
                    if let Some(ts) = on_chain_ts {
                        self.record_commitment_ts(comm, ts);
                    }
                    let approved = self.is_commitment_label_in_asp(comm, row.pending_output_note.as_ref().map(|n| n.label.as_str()));
                    if !approved { all_approved = false; }
                    let (target_status, _) = deposit_asp_outcome(approved);
                    self.promote_deposit_commitment(comm, target_status, Some(txh), row.pending_output_note.as_ref(), true)?;
                }
                self.set_row_status(row_key, deposit_asp_outcome(all_approved).1, true);
            } else {
                // Confirmed on-chain revert (status 0x0): safe to clean up InFlight note and its secret.
                self.cleanup_reverted_in_flight_outputs(&row.output_commitments);
                self.set_row_status(row_key, "deposit_reverted", true);
            }
            return Ok(());
        }

        // Receipt not available yet (or tx_hash missing from pre-fix vault).
        // Query PoolVault.commitments(commitment) on-chain AND check Poseidon labelHash in ASP!
        if let Some(pending) = row.pending_output_note.clone() {
            let on_chain_ts = self.fetch_commitment_timestamp(&rec_op, &pending.commitment).await.ok()
                .filter(|&t| t >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS);
            if let Some(ts) = on_chain_ts {
                self.record_commitment_ts(&pending.commitment, ts);
            }
            let in_asp = self.is_commitment_label_in_asp(&pending.commitment, Some(&pending.label));
            if in_asp || on_chain_ts.is_some() {
                let (target_status, row_status) = deposit_asp_outcome(in_asp);
                self.promote_deposit_commitment(&pending.commitment, target_status, None, Some(&pending), false)?;
                self.set_row_status(row_key, row_status, true);
                return Ok(());
            }

            // Deposit not yet on-chain: only declare dropped if confirmed nonce proves this exact signed tx
            // can NEVER mine, OR tx vanished from mempool after DROPPED_TX_GRACE_SECS.
            // NEVER destroy note_secrets on an ambiguous timeout without proof of non-inclusion!
            let nonce_consumed = self.is_row_nonce_consumed(&rec_op, row).await;
            let vanished_after_grace = match row.tx_hash.as_deref() {
                Some(txh) => self.is_tx_vanished_after_grace(&rec_op, row, txh).await,
                None => false,
            };
            if nonce_consumed || vanished_after_grace {
                // TOCTOU guard: our own deposit tx may have mined between receipt/commitment checks and nonce check!
                // Re-verify BOTH receipt AND PoolVault.commitments BEFORE ever marking dropped or deleting note_secrets!
                let recheck_op = format!("reconcile-dep-recheck-{}", random_hex_tag());
                let recheck_rcpt = match row.tx_hash.as_deref() {
                    Some(txh) => self.broker_tx_receipt(&recheck_op, txh).await?,
                    None => None,
                };
                if recheck_rcpt.is_some()
                    || self.fetch_commitment_timestamp(&recheck_op, &pending.commitment).await.ok()
                        .is_some_and(|t| t >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS)
                {
                    return Box::pin(self.reconcile_deposit_row(row_key, row)).await;
                }
                self.cleanup_in_flight_outputs(&row.output_commitments, nonce_consumed);
                self.set_row_status(row_key, "deposit_dropped", true);
            }
        }
        Ok(())
    }

    fn is_commitment_label_in_asp(&self, commitment: &str, _raw_label: Option<&str>) -> bool {
        let Some(lh) = self.state.note_label_hashes.get(commitment) else {
            return false;
        };
        let lh_val = parse_u256_dec_or_hex(lh);
        self.cached_asp_leaves.iter().any(|leaf| {
            leaf.eq_ignore_ascii_case(lh)
                || lh_val.is_some_and(|target| parse_u256_dec_or_hex(leaf) == Some(target))
        })
    }

    async fn query_commitment_timestamps(&mut self, op_id: &str, commitments: impl Serialize) -> Result<Value, Failure> {
        self.call_worker("get_commitment_timestamps", json!({
            "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
            "commitments": commitments, "opId": op_id,
        })).await
    }

    async fn fetch_commitment_timestamp(&mut self, op_id: &str, commitment: &str) -> Result<u64, Failure> {
        if self.ensure_worker_spawned().await.is_err() {
            return Ok(0);
        }
        let res = self.query_commitment_timestamps(op_id, &[commitment]).await?;
        Ok(res["timestamps"][commitment].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0))
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_preflight(
        &mut self, exec_op_id: &str, prep: &PreparedLiveOp, nullifiers: Vec<String>, commitments: Vec<String>,
        pending_out: Option<PrivacyPoolsNoteRecord>, tx_hash: Option<String>, tx_nonce: Option<u64>,
        fee_commitment_expires_at_unix: Option<i64>, signer_address: Option<String>,
    ) -> Result<String, Failure> {
        for n in &self.state.notes {
            if nullifiers.contains(&n.nullifier) {
                transition_note_status(n.status, PrivacyPoolsNoteStatus::InFlight)?;
            }
        }
        let row_key = self.vault_store.recovery_row_key(exec_op_id);
        let pre_statuses = self.state.notes.iter().filter(|n| nullifiers.contains(&n.nullifier)).map(|n| (n.nullifier.clone(), n.status)).collect();
        self.state.recovery_rows.insert(row_key.clone(), PrivacyPoolsRecoveryRow {
            op_id: exec_op_id.to_owned(), kind: prep.plan.kind.clone(), chain_id: self.manifest.chain_id,
            processor_address: prep.plan.processor_address.clone(), plan_sha256: prep.plan.plan_sha256.clone(),
            asp_root: prep.asp_root_at_prepare.clone(), input_nullifiers: nullifiers.clone(), output_commitments: commitments,
            status: "in_flight".to_owned(), tx_hash, created_at_unix: unix_now(),
            pre_flight_note_statuses: pre_statuses, pending_output_note: pending_out,
            tx_nonce, fee_commitment_expires_at_unix, signer_address,
        });
        self.state.consumed_plan_hashes.insert(prep.plan.plan_sha256.clone());
        for n in &mut self.state.notes {
            if nullifiers.contains(&n.nullifier) {
                n.status = transition_note_status(n.status, PrivacyPoolsNoteStatus::InFlight)?;
            }
        }
        self.vault_store.save(&self.state)?;
        Ok(row_key)
    }

    async fn query_keystore_registration(&mut self, op_id: &str, owner_checksum: &str) -> Result<Value, Failure> {
        self.call_worker("check_keystore_registration", json!({
            "rpcUrl": self.rpc_url, "keystore": self.manifest.keystore,
            "ownerAddress": owner_checksum, "opId": op_id,
        })).await
    }

    fn update_viewing_key(&mut self, ks: &Value) {
        if let Some(vk) = ks["viewingPublicKey"].as_str().filter(|s| s.starts_with("0x")) {
            self.state.viewing_public_key = vk.to_owned();
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn ensure_keystore_registered(
        &mut self, op_id: &str, signer: &PrivateKeySigner, nonce: &mut u64,
        max_fee: u128, prio_fee: u128, allow_mainnet: bool, report: &Report,
    ) -> Result<KeystoreCheckOutcome, Failure> {
        let ks = self.query_keystore_registration(op_id, &signer.address().to_checksum(None)).await?;
        let keystore_leaf = ks["keystoreLeaf"].as_str().unwrap_or_default().to_owned();
        let (auth_reg, auth_match) = (ks_bool(&ks, "authPolicyRegistered"), ks_bool(&ks, "authPolicyMatchesLocal"));
        let (vk_reg, vk_match) = (ks_bool(&ks, "viewingKeyRegistered"), ks_bool(&ks, "viewingKeyMatchesLocal"));
        Failure::reject_if(
            auth_reg && !auth_match,
            "This address already registered a different Privacy Pools v2 Keystore auth policy on-chain.",
            "pp keystore key_mismatch",
        )?;
        let mut sent_tx = false;
        for (needed, field, gas_limit, cd_place, rev_place) in [
            (!auth_reg, "setAuthPolicyCalldata", 500_000u64, "pp keystore setAuthPolicy calldata", "pp keystore set_auth_policy reverted"),
            (!vk_reg || !vk_match, "setViewingKeyCalldata", 150_000u64, "pp keystore setViewingKey calldata", "pp keystore set_viewing_key reverted"),
        ] {
            if !needed { continue; }
            let cd = ks[field].as_str().filter(|s| s.starts_with("0x")).ok_or_else(|| Failure::internal(cd_place))?;
            report(Progress::Step { step: Step::Confirming });
            self.broker_send_and_confirm_tx(op_id, self.manifest.keystore, cd, "0", *nonce, gas_limit, max_fee, prio_fee, allow_mainnet, signer, rev_place).await?;
            *nonce = nonce.saturating_add(1);
            sent_tx = true;
            report(Progress::Step { step: Step::Sending });
        }
        self.state.keystore_registered = true;
        self.update_viewing_key(&ks);
        let _ = self.vault_store.save(&self.state);
        Ok(KeystoreCheckOutcome { keystore_leaf, sent_tx })
    }

    fn in_flight_nullifiers(&self) -> BTreeSet<&str> {
        self.state.recovery_rows.values()
            .filter(|r| matches!(r.status.as_str(), "in_flight" | "outcome_unknown"))
            .flat_map(|r| r.input_nullifiers.iter().map(String::as_str))
            .collect()
    }

    async fn check_nullifiers_spent_worker(&mut self, op_id: &str, nullifiers: &[String]) -> Result<Value, Failure> {
        let params = nullifiers_spent_params(&self.rpc_url, self.manifest.pool_vault, nullifiers, op_id);
        self.call_worker("check_nullifiers_spent", params).await
    }

    async fn are_any_nullifiers_spent_at_block(
        &mut self,
        op_id: &str,
        nullifiers: &[String],
        block_tag: &str,
    ) -> Result<bool, Failure> {
        let selector = &keccak256(b"spentNullifiers(uint256)")[..4];
        for nf in nullifiers {
            let nf_u256 = parse_u256_dec_or_hex(nf)
                .ok_or_else(|| Failure::network("pp spent_nullifier parse"))?;
            let mut calldata = Vec::with_capacity(36);
            calldata.extend_from_slice(selector);
            calldata.extend_from_slice(&nf_u256.to_be_bytes::<32>());
            let call_obj = json!({
                "to": self.manifest.pool_vault,
                "data": format!("0x{}", hex::encode(calldata)),
            });
            let res = self
                .broker_rpc(op_id, "eth_call", json!([call_obj, block_tag]))
                .await?;
            let hex_str = res
                .as_str()
                .and_then(|s| s.trim().strip_prefix("0x"))
                .ok_or_else(|| Failure::network("pp spent_nullifier decode"))?;
            let bytes = hex::decode(hex_str)
                .map_err(|_| Failure::network("pp spent_nullifier decode"))?;
            if bytes.len() != 32 {
                return Err(Failure::network("pp spent_nullifier len"));
            }
            if U256::from_be_slice(&bytes) > U256::ZERO {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn quote_yield_deposit_raw(&mut self, op_id: &str, share_token: &str, router: &str, budget_raw: u128) -> Result<(u128, u128), Failure> {
        let yq = self.call_worker("quote_yield_deposit", json!({
            "rpcUrl": self.rpc_url, "shareTokenAddress": share_token,
            "ppRouterAddress": router, "underlyingBudgetRaw": budget_raw.to_string(), "opId": op_id,
        })).await?;
        let shares_raw = json_u128(&yq, "sharesRaw", || Failure::network("pp yield quote shares"))?;
        let max_in_raw = json_u128(&yq, "maxUnderlyingInRaw", || Failure::network("pp yield quote max_in"))?;
        Ok((shares_raw, max_in_raw))
    }

    #[allow(clippy::too_many_arguments)]
    fn sign_eip1559(
        &self, to: String, calldata_hex: String, value_wei: String, nonce: u64, gas_limit: u64,
        max_fee: u128, prio_fee: u128, allow_mainnet: bool, signer: &PrivateKeySigner,
    ) -> Result<SignedPrivacyPoolsTx, Failure> {
        let capped_max_fee = max_fee.max(1_000_000);
        build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            chain_id: self.manifest.chain_id, to, calldata_hex, value_wei, nonce, gas_limit,
            max_fee_per_gas_wei: capped_max_fee, max_priority_fee_per_gas_wei: prio_fee.min(capped_max_fee),
            allow_mainnet_signing: allow_mainnet,
        }, signer)
    }

    async fn broker_rpc(&mut self, op_id: &str, method: &str, params: Value) -> Result<Value, Failure> {
        self.broker.rpc_call(op_id, &self.rpc_url, method, params, "pp broker json", "pp rpc error").await
    }

    async fn broker_nonce_tag(&mut self, op_id: &str, addr: Address, tag: &str, place: &'static str) -> Result<u64, Failure> {
        let res = self.broker_rpc(op_id, "eth_getTransactionCount", json!([format!("{addr:#x}"), tag])).await?;
        parse_hex_u64_strict(res.as_str()).ok_or_else(|| Failure::network(place))
    }

    async fn broker_nonce(&mut self, op_id: &str, addr: Address) -> Result<u64, Failure> {
        self.broker_nonce_tag(op_id, addr, "pending", "pp nonce").await
    }

    async fn broker_fees(&mut self, op_id: &str) -> Result<(u128, u128), Failure> {
        let prio_val = self.broker_rpc(op_id, "eth_maxPriorityFeePerGas", json!([])).await?;
        let prio = parse_hex_u128(prio_val.as_str())
            .ok_or_else(|| Failure::network("pp priority_fee"))?;
        let blk = self.broker_rpc(op_id, "eth_getBlockByNumber", json!(["latest", false])).await?;
        let base = parse_hex_u128(blk["baseFeePerGas"].as_str())
            .ok_or_else(|| Failure::network("pp base_fee"))?;
        Ok((base.saturating_mul(2).saturating_add(prio), prio))
    }

    async fn broker_erc20_allowance(&mut self, op_id: &str, token: Address, owner: Address, spender: Address) -> Result<U256, Failure> {
        let data = format!("0x{}", hex::encode(Erc20::allowanceCall { owner, spender }.abi_encode()));
        let res = self.broker_rpc(op_id, "eth_call", json!([{ "to": format!("{token:#x}"), "data": data }, "latest"])).await?;
        let bytes = hex::decode(res.as_str().unwrap_or("").trim().trim_start_matches("0x")).map_err(|_| Failure::network("pp allowance decode"))?;
        Erc20::allowanceCall::abi_decode_returns(&bytes).map_err(|_| Failure::network("pp allowance abi"))
    }

    async fn broker_tx_lookup(&mut self, op_id: &str, method: &str, tx_hash: &str) -> Result<Option<Value>, Failure> {
        let res = self.broker_rpc(op_id, method, json!([tx_hash])).await?;
        Ok((!res.is_null()).then_some(res))
    }

    async fn broker_tx_receipt(&mut self, op_id: &str, tx_hash: &str) -> Result<Option<Value>, Failure> {
        let Some(r) = self.broker_tx_lookup(op_id, "eth_getTransactionReceipt", tx_hash).await? else {
            return Ok(None);
        };
        if let Some(got) = r["transactionHash"].as_str() && !got.eq_ignore_ascii_case(tx_hash) {
            return Err(Failure::new(
                Code::Network,
                "RPC returned a transaction receipt for a different transaction hash.",
                "pp receipt tx_hash_mismatch",
            ));
        }
        Ok(Some(r))
    }

    async fn broker_tx_by_hash(&mut self, op_id: &str, tx_hash: &str) -> Result<Option<Value>, Failure> {
        self.broker_tx_lookup(op_id, "eth_getTransactionByHash", tx_hash).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn broker_send_and_confirm_tx(
        &mut self, op_id: &str, to: &str, calldata_hex: &str, value_wei: &str, nonce: u64, gas_limit: u64,
        max_fee: u128, prio_fee: u128, allow_mainnet: bool, signer: &PrivateKeySigner, revert_place: &'static str,
    ) -> Result<String, Failure> {
        let signed = self.sign_eip1559(to.to_owned(), calldata_hex.to_owned(), value_wei.to_owned(), nonce, gas_limit, max_fee, prio_fee, allow_mainnet, signer)?;
        let tx_hash = self.broadcast_raw_tx(op_id, &signed.raw_tx_hex).await?;
        if !tx_hash.eq_ignore_ascii_case(&signed.tx_hash) {
            return Err(Failure::new(Code::Network, "RPC returned a transaction hash that disagrees with the locally signed prerequisite transaction.", "pp rpc tx_hash_mismatch"));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            if let Some(r) = self.broker_tx_receipt(op_id, &tx_hash).await? {
                if is_receipt_success(&r) { return Ok(tx_hash); }
                return Err(Failure::new(Code::Reverted, "Prerequisite Privacy Pools transaction reverted on-chain.", revert_place));
            }
            if tokio::time::Instant::now() >= deadline { return Err(Failure::network("pp prereq tx timeout")); }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn broker_approve_and_confirm(
        &mut self, op_id: &str, token: Address, spender: Address, amount: u128, nonce: u64,
        max_fee: u128, prio_fee: u128, allow_mainnet: bool, signer: &PrivateKeySigner,
    ) -> Result<String, Failure> {
        let calldata_hex = format!("0x{}", hex::encode(Erc20::approveCall { spender, value: U256::from(amount) }.abi_encode()));
        self.broker_send_and_confirm_tx(op_id, &token.to_checksum(None), &calldata_hex, "0", nonce, 120_000, max_fee, prio_fee, allow_mainnet, signer, "pp approve reverted").await
    }

    async fn broadcast_raw_tx(&mut self, op_id: &str, raw_tx_hex: &str) -> Result<String, Failure> {
        let res = self.broker.rpc_call(op_id, &self.rpc_url, "eth_sendRawTransaction", json!([raw_tx_hex]), "pp broker json", "pp rpc broadcast error").await?;
        parse_nonzero_tx_hash(res.as_str(), "pp rpc tx_hash")
    }

    async fn ensure_worker_spawned(&mut self) -> Result<bool, Failure> {
        let mut guard = self.worker_slot.lock().await;
        if guard.worker.is_none() {
            let (node, script) = resolve_worker_paths().ok_or_else(|| {
                Failure::rejected("Privacy Pools v2 runtime pack is not installed yet.", "pp worker missing")
            })?;
            let spawned = SandboxedPrivacyPoolsWorker::spawn(&node, &script, self.stderr_log.clone())?;
            guard.worker_pid.store(spawned.child_id(), Ordering::Release);
            guard.worker = Some(spawned);
            guard.unlocked = false;
        }
        guard.last_activity = Some(Instant::now());
        Ok(!guard.unlocked)
    }

    async fn ensure_worker_unlocked(&mut self, signer: &PrivateKeySigner) -> Result<(), Failure> {
        if self.ensure_worker_spawned().await? {
            let (sig, addr, addr_hash) = sign_pp_secret_derivation(signer)?;
            self.call_worker("derive_account", json!({ "signature": sig, "signerAddress": addr, "addressHash": addr_hash, "revocableKeyIndex": "0x0" })).await?;
            let mut guard = self.worker_slot.lock().await;
            guard.unlocked = true; guard.last_activity = Some(Instant::now());
        }
        Ok(())
    }

    async fn call_worker(&mut self, op: &str, params: Value) -> Result<Value, Failure> {
        let mut guard = self.worker_slot.lock().await;
        let worker = guard.worker.as_mut().ok_or_else(|| Failure::internal("pp worker absent"))?;
        let res = worker.call(op, params, &mut self.broker).await;
        if let Err(ref f) = res && (f.place.starts_with("pp worker ") || f.place.starts_with("pp ipc")) {
            guard.evict();
        } else {
            guard.last_activity = Some(Instant::now());
        }
        res
    }

    fn verified_circuit_on_disk(&self, tier: CeremonyTier, circuit: &str) -> Option<VerifiedCircuitFiles> {
        self.artifact_cache.verified_circuit_on_disk(tier, circuit)
    }

    fn require_exec_circuit(&self, tier: CeremonyTier, circuit: &str) -> Result<VerifiedCircuitFiles, Failure> {
        self.verified_circuit_on_disk(tier, circuit).ok_or_else(|| {
            Failure::rejected(format!("Missing pre-warmed {circuit} circuit."), "pp exec missing_circuit")
        })
    }

    fn symbol_for_pool_asset(&self, token_addr: &str) -> String {
        self.manifest.asset_routes.iter()
            .find(|r| r.pool_asset_address().eq_ignore_ascii_case(token_addr))
            .map(|r| r.external_symbol().to_owned())
            .unwrap_or_else(|| "TOKEN".to_owned())
    }

    fn select_spendable_note(&self, pool_asset_addr: &str, min_raw: u128, requested_commitment: Option<&str>) -> Result<PrivacyPoolsNoteRecord, Failure> {
        let in_flight_nullifiers = self.in_flight_nullifiers();
        let mut eligible = self.state.notes.iter().filter(|n| {
            n.pool_asset_address.eq_ignore_ascii_case(pool_asset_addr)
                && n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
                && !in_flight_nullifiers.contains(n.nullifier.as_str())
                && n.amount_raw >= min_raw
                && self.state.note_secrets.contains_key(&n.commitment)
        });
        if let Some(comm) = requested_commitment.map(str::trim).filter(|s| !s.is_empty()) {
            return eligible.find(|n| n.commitment == comm).cloned().ok_or_else(|| {
                Failure::rejected("Selected note is not ASP-approved spendable or does not cover this amount.", "pp note unavailable")
            });
        }
        eligible.min_by_key(|n| n.amount_raw).cloned().ok_or_else(|| {
            let has_pending = self.state.notes.iter().any(|n| n.pool_asset_address.eq_ignore_ascii_case(pool_asset_addr) && n.status == PrivacyPoolsNoteStatus::AspScreeningPending);
            if has_pending { Failure::rejected("Your deposit is still in ASP Screening Pending. Wait for ASP approval or initiate an explicit Ragequit.", "pp note asp_pending") }
            else { Failure::rejected("No single ASP-approved note covers this amount.", "pp insufficient_balance") }
        })
    }

    fn decimals_for_asset(&self, sym: &str) -> u8 {
        self.manifest.asset_routes.iter().find(|r| r.matches_symbol(sym)).map_or(18, AssetRoute::pool_decimals)
    }

    fn decimals_for_note(&self, note: &PrivacyPoolsNoteRecord) -> u8 {
        self.manifest.asset_routes.iter()
            .find(|r| r.pool_asset_address().eq_ignore_ascii_case(&note.pool_asset_address))
            .map(AssetRoute::pool_decimals)
            .unwrap_or_else(|| self.decimals_for_asset(&note.asset_symbol))
    }

    fn select_route(&self, symbol: &str, prefer_yield: bool) -> Result<(AssetRoute, String, u8, u8, u128, String), Failure> {
        let (mut direct, mut yield_r) = (None, None);
        let mut exact_share_match = false;
        for r in &self.manifest.asset_routes {
            match r {
                AssetRoute::DirectPoolAsset { symbol: s, pool_asset_address, decimals, min_amount_raw, .. } if s.eq_ignore_ascii_case(symbol) => {
                    direct = Some((r.clone(), pool_asset_address.clone(), *decimals, *decimals, min_amount_raw.parse().unwrap_or(0), format!("{s} (Direct pool)")));
                }
                AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_token_address, external_decimals, share_decimals, min_share_amount_raw, .. }
                    if external_symbol.eq_ignore_ascii_case(symbol) || share_symbol.eq_ignore_ascii_case(symbol) =>
                {
                    if share_symbol.eq_ignore_ascii_case(symbol) {
                        exact_share_match = true;
                    }
                    yield_r = Some((
                        r.clone(),
                        share_token_address.clone(),
                        *external_decimals,
                        *share_decimals,
                        min_share_amount_raw.parse().unwrap_or(0),
                        format!("{external_symbol} → {share_symbol} (Yield pool)"),
                    ));
                }
                _ => {}
            }
        }
        (if prefer_yield || exact_share_match { yield_r.or(direct) } else { direct.or(yield_r) })
            .ok_or_else(|| Failure::rejected("Asset is not supported in Privacy Pools v2 on this chain.", "pp asset unsupported"))
    }
}

struct KeystoreCheckOutcome {
    keystore_leaf: String,
    sent_tx: bool,
}

fn ks_bool(val: &Value, key: &str) -> bool {
    val[key] == Value::Bool(true)
}

fn is_active_note(status: PrivacyPoolsNoteStatus) -> bool {
    matches!(status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable)
}

fn deposit_asp_outcome(approved: bool) -> (PrivacyPoolsNoteStatus, &'static str) {
    if approved {
        (PrivacyPoolsNoteStatus::AspApprovedSpendable, "confirmed_on_chain")
    } else {
        (PrivacyPoolsNoteStatus::AspScreeningPending, "deposit_asp_screening_pending")
    }
}

fn json_u128(val: &Value, key: &str, err: impl FnOnce() -> Failure) -> Result<u128, Failure> {
    val[key].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(err)
}

fn parse_u256_dec_or_hex(raw: &str) -> Option<U256> {
    let t = raw.trim();
    t.strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .map_or_else(|| U256::from_str_radix(t, 10), |h| U256::from_str_radix(h, 16))
        .ok()
}

fn note_tx_hash(note: &PrivacyPoolsNoteRecord) -> String {
    note.deposit_tx_hash.clone().unwrap_or_else(|| format!("0x{}", "11".repeat(32)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiptExpiryCheck {
    KeepInFlight,
    ConfirmedSpent,
    ExpiredUnspent,
}

fn is_relayer_row_expired_at(row: &PrivacyPoolsRecoveryRow, now_unix: i64) -> bool {
    let exp_at = row
        .fee_commitment_expires_at_unix
        .unwrap_or(row.created_at_unix.saturating_add(DEFAULT_QUOTE_TTL_SECS));
    now_unix > exp_at.saturating_add(RELAY_EXPIRY_GRACE_SECS)
}

fn is_relayer_row_expired(row: &PrivacyPoolsRecoveryRow) -> bool {
    is_relayer_row_expired_at(row, unix_now())
}

fn sign_pp_secret_derivation(signer: &PrivateKeySigner) -> Result<(String, String, String), Failure> {
    let addr = signer.address().to_checksum(None);
    let address_hash = keccak256(signer.address().as_slice());
    let domain = hash_words(&[
        keccak256(b"EIP712Domain(string name,string version,address verifyingContract,bytes32 salt)").0,
        keccak256(b"Standardized Secret Derivation").0,
        keccak256(b"1").0,
        [0u8; 32],
        keccak256(PINNED_APP_IDENTIFIER.as_bytes()).0,
    ]);
    let struct_hash = hash_words(&[
        keccak256(b"SecretDerivation(string purpose,bytes32 addressHash)").0,
        keccak256(PP_DERIVATION_PURPOSE.as_bytes()).0,
        address_hash.0,
    ]);
    let sig = signer.sign_hash_sync(&eip712_digest(domain, struct_hash)).map_err(|_| Failure::internal("pp eip712"))?;
    Ok((format!("0x{}", hex::encode(sig.as_bytes())), addr, format!("0x{}", hex::encode(address_hash.as_slice()))))
}

fn erc20_approval_target(route: &AssetRoute, entrypoint: &str) -> Option<(Address, Address)> {
    match route {
        AssetRoute::DirectPoolAsset { pool_asset_address, .. } if !AssetRoute::is_native_eth(pool_asset_address) => Some((pool_asset_address.parse().ok()?, entrypoint.parse().ok()?)),
        AssetRoute::YieldShareWrapped { external_token_address, pp_router_address, native_mode: false, .. } => Some((external_token_address.parse().ok()?, pp_router_address.parse().ok()?)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn hash_plan(
    op_id: &str,
    chain_id: u64,
    kind: &PrivacyPoolsOpKind,
    proc_addr: &str,
    sym: &str,
    amt: u128,
    fee: u128,
    exp: i64,
    asp: &str,
    recipient: Option<&str>,
    recipient_vk: Option<&str>,
    note_commitment: Option<&str>,
    prefer_yield_route: bool,
) -> String {
    let mut h = Sha256::new();
    let (recip, rvk, comm, yf) = (
        recipient.unwrap_or("").trim().to_ascii_lowercase(),
        recipient_vk.unwrap_or("").trim().to_ascii_lowercase(),
        note_commitment.unwrap_or("").trim(),
        if prefer_yield_route { "1" } else { "0" },
    );
    h.update(format!("cloak.ppv2.live.v3\x1f{op_id}\x1f{chain_id}\x1f{kind:?}\x1f{}\x1f{}\x1f{amt}\x1f{fee}\x1f{exp}\x1f{asp}\x1f{recip}\x1f{rvk}\x1f{comm}\x1f{yf}", proc_addr.to_ascii_lowercase(), sym.to_ascii_uppercase()));
    hex::encode(h.finalize())
}

fn parse_bn254_label_hex(raw: &str) -> Result<String, Failure> {
    let parsed = parse_u256_dec_or_hex(raw)
        .ok_or_else(|| Failure::rejected("Invalid BN254 Poseidon note label.", "pp label parse"))?;
    let modulus = U256::from_str_radix(BN254_FR_MODULUS_HEX, 16).expect("valid BN254 Fr modulus");
    if parsed.is_zero() { return Err(Failure::rejected("BN254 Poseidon note label cannot be zero.", "pp label zero")); }
    if parsed >= modulus {
        return Err(Failure::rejected("BN254 Poseidon note label exceeds scalar field modulus Fr.", "pp label noncanonical"));
    }
    Ok(format!("0x{parsed:x}"))
}

fn random_hex_tag() -> String { let mut b = [0u8; 6]; let _ = SysRng.try_fill_bytes(&mut b); hex::encode(b) }
fn short_prefix(s: &str) -> String { if s.len() > 14 { format!("{}…{}", &s[..6], &s[s.len() - 6..]) } else { s.to_owned() } }
fn has_https_proxy() -> bool { crate::http::has_active_proxy() }

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
mod tests {
    use super::*;
    use std::fs;

    const PP_USDC: &str = "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094";
    const BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";

    fn open_test_sess(tag: &str, secret: u8) -> (PathBuf, PrivacyPoolsLiveSession) {
        let dir = std::env::temp_dir().join(format!("{tag}-{}", random_hex_tag()));
        let sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".into(), &dir, &[secret; 32]).unwrap().unwrap();
        (dir, sess)
    }

    fn mk_note(c: &str, nf: &str, label: &str, sym: &str, asset: &str, amount_raw: u128, status: PrivacyPoolsNoteStatus, tx: Option<String>, ts: i64) -> PrivacyPoolsNoteRecord {
        PrivacyPoolsNoteRecord { commitment: c.into(), nullifier: nf.into(), label: label.into(), asset_symbol: sym.into(), pool_asset_address: asset.into(), amount_raw, status, deposit_tx_hash: tx, created_at_unix: ts }
    }

    fn mk_row(op_id: &str, kind: PrivacyPoolsOpKind, proc_addr: &str, plan_sha: String, asp_root: &str, in_nfs: Vec<String>, out_cs: Vec<String>, tx_hash: Option<String>, ts: i64, pre: BTreeMap<String, PrivacyPoolsNoteStatus>, pending_out: Option<PrivacyPoolsNoteRecord>, fee_exp: Option<i64>) -> PrivacyPoolsRecoveryRow {
        PrivacyPoolsRecoveryRow { op_id: op_id.into(), kind, chain_id: 8453, processor_address: proc_addr.into(), plan_sha256: plan_sha, asp_root: asp_root.into(), input_nullifiers: in_nfs, output_commitments: out_cs, status: "in_flight".into(), tx_hash, created_at_unix: ts, pre_flight_note_statuses: pre, pending_output_note: pending_out, tx_nonce: None, fee_commitment_expires_at_unix: fee_exp, signer_address: None }
    }

    fn insert_prepared(sess: &mut PrivacyPoolsLiveSession, op_id: &str, chain_id: u64, kind: PrivacyPoolsOpKind, amt_dec: &str, recipient: Option<&str>, proc_addr: &str, fee_dec: &str, fee_sym: &str, sha: String, rq: bool, asset_addr: &str, amount_raw: u128, fee_raw: u128, selected: Option<PrivacyPoolsNoteRecord>) {
        let plan = PrivacyPoolsPreparedPlan { op_id: op_id.into(), chain_id, kind, asset_symbol: "USDC".into(), route_label: "USDC".into(), amount_decimal: amt_dec.into(), recipient: recipient.map(str::to_string), processor_address: proc_addr.into(), fee_decimal: fee_dec.into(), fee_symbol: fee_sym.into(), expires_at_unix: unix_now() + 300, plan_sha256: sha, privacy_impact_summary: String::new(), tor_circuit_scope: "pp-test".into(), requires_ragequit_ack: rq };
        let route = sess.manifest.asset_routes[0].clone();
        sess.prepared.insert(op_id.into(), PreparedLiveOp { plan, route, pool_asset_addr: asset_addr.into(), amount_raw, fee_raw, asp_root_at_prepare: "123".into(), selected_note: selected, signed_fee_commitment: None, fee_commitment_expires_at_unix: None, recipient_viewing_public_key: None, max_underlying_in: None, min_underlying_out: None });
    }

    #[test]
    fn bn254_label_parses_full_254_bit_poseidon_values_and_rejects_noncanonical_fr() {
        let max_valid = "21888242871839275222246405745257275088548364400416034343698204186575808495616";
        let hex = parse_bn254_label_hex(max_valid).unwrap();
        assert_eq!((hex.as_str(), parse_bn254_label_hex(&hex).unwrap().as_str()), ("0x30644e72e131a029b85045b68181585d2833e84879b9709143e1f593f0000000", hex.as_str()));
        for (input, place) in [
            ("0", "pp label zero"), ("not-a-number", "pp label parse"),
            ("21888242871839275222246405745257275088548364400416034343698204186575808495617", "pp label noncanonical"),
            (&format!("0x{BN254_FR_MODULUS_HEX}"), "pp label noncanonical"),
            ("0x30644e72e131a029b85045b68181585d2833e84879b9709143e1f593f0000002", "pp label noncanonical"),
        ] {
            assert_eq!(parse_bn254_label_hex(input).unwrap_err().place, place);
        }
    }

    #[test]
    fn hash_plan_binds_recipient_vk_commitment_and_yield_route() {
        let base = hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("0xvk1"), Some("comm1"), false);
        for (rcpt, vk, comm, yld) in [(Some("0xBob"), Some("0xvk1"), Some("comm1"), false), (Some("0xAlice"), Some("0xvk2"), Some("comm1"), false), (Some("0xAlice"), Some("0xvk1"), Some("comm2"), false), (Some("0xAlice"), Some("0xvk1"), Some("comm1"), true)] {
            assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", rcpt, vk, comm, yld));
        }
    }

    #[tokio::test]
    async fn execute_rejects_wrong_chain_and_preserves_in_flight_change_across_restart() {
        let (dir, mut sess) = open_test_sess("pp-lifecycle", 0x55);
        let (signer, rpc, noop): (_, _, Report) = (PrivateKeySigner::random(), QuorumRpc::new(&["http://127.0.0.1:1".parse().unwrap()]).unwrap(), Arc::new(|_| {}));
        let relay = sess.manifest.privacy_pool_relay.to_owned();
        insert_prepared(&mut sess, "op-wrong-chain", 1, PrivacyPoolsOpKind::RelayedWithdraw, "1", Some("0x1111111111111111111111111111111111111111"), &relay, "0.01", "USDC", "a".repeat(64), false, BASE_USDC, 1_000_000, 10_000, None);
        let err = sess.execute(&PrivacyPoolsExecuteRequest { op_id: "op-wrong-chain".into(), plan_sha256: "a".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false }, &signer, &rpc, &noop).await.unwrap_err();
        assert_eq!(err.place, "pp exec chain_mismatch");

        let change_note = mk_note("77777777777777777777", "88888888888888888888", "123456789", "USDC", PP_USDC, 25_000_000_000_000_000_000, PrivacyPoolsNoteStatus::InFlight, Some(format!("0x{}", "ab".repeat(32))), unix_now());
        sess.state.notes.push(change_note.clone());
        sess.state.note_secrets.insert(change_note.commitment.clone(), format!("0x{}", "cd".repeat(32)));
        sess.state.recovery_rows.insert("spend-row".into(), mk_row("exec-spend-1", PrivacyPoolsOpKind::RelayedWithdraw, &relay, "b".repeat(64), "root1", vec!["5555555".into()], vec![change_note.commitment.clone()], change_note.deposit_tx_hash.clone(), unix_now(), BTreeMap::from([("5555555".into(), PrivacyPoolsNoteStatus::AspApprovedSpendable)]), Some(change_note.clone()), Some(unix_now() + 180)));
        sess.vault_store.save(&sess.state).unwrap();
        drop(sess);

        let reopened = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".into(), &dir, &[0x55u8; 32]).unwrap().unwrap();
        assert_eq!((reopened.state.notes.len(), reopened.state.notes[0].status, reopened.live_state().notes[0].amount_decimal.as_str(), reopened.state.recovery_rows["spend-row"].status.as_str()), (1, PrivacyPoolsNoteStatus::InFlight, "25", "in_flight"));
        assert!(reopened.state.note_secrets.contains_key(&change_note.commitment) && CORE_CIRCUITS.contains(&"transact_1x2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reconcile_recovers_deposit_via_hashed_asp_label_and_never_purges_ambiguous_secret() {
        let (dir, mut sess) = open_test_sess("pp-rec-dep", 0x42);
        let label = "21888242871839275222246405745257275088548364400416034343698204186575808495610";
        let label_hash = "0x11223344556677889900aabbccddeeff0011223344556677889900aabbccddeeff".to_owned();
        let pending = mk_note("999999999999999999999999999999999999999999999", "12345", label, "USDC", PP_USDC, 50_000_000_000_000_000_000, PrivacyPoolsNoteStatus::AspScreeningPending, None, unix_now());
        sess.state.note_label_hashes.insert(pending.commitment.clone(), label_hash.clone());
        sess.state.recovery_rows.insert("dep-row".into(), mk_row("exec-dep-1", PrivacyPoolsOpKind::Deposit, "0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3", "abc".into(), "root", vec![], vec![pending.commitment.clone()], None, unix_now(), BTreeMap::new(), Some(pending.clone()), None));
        sess.cached_asp_leaves = vec![parse_bn254_label_hex(label).unwrap()];
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.recovery_rows["dep-row"].status, "in_flight", "raw unhashed label must never flip ASP approval");

        sess.cached_asp_leaves = vec![label_hash];
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!((sess.state.notes.len(), sess.state.notes[0].commitment.as_str(), sess.state.notes[0].status, sess.state.recovery_rows["dep-row"].status.as_str()), (1, pending.commitment.as_str(), PrivacyPoolsNoteStatus::AspApprovedSpendable, "confirmed_on_chain"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn execute_keeps_prepared_plan_when_ragequit_ack_missing_and_preserves_secret_without_tx_hash() {
        let (dir, mut sess) = open_test_sess("pp-ack-stale", 0x33);
        let (signer, rpc, noop): (_, _, Report) = (PrivateKeySigner::random(), QuorumRpc::new(&["http://127.0.0.1:1".parse().unwrap()]).unwrap(), Arc::new(|_| {}));
        let ep = sess.manifest.entrypoint.to_owned();
        insert_prepared(&mut sess, "op-rq-1", 8453, PrivacyPoolsOpKind::RagequitPublicExit, "1", None, &ep, "0", "ETH", "c".repeat(64), true, BASE_USDC, 1_000_000, 0, None);
        let err = sess.execute(&PrivacyPoolsExecuteRequest { op_id: "op-rq-1".into(), plan_sha256: "c".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false }, &signer, &rpc, &noop).await.unwrap_err();
        assert!(err.place == "pp ragequit ack_required" && sess.prepared.contains_key("op-rq-1"));

        let orphan = mk_note("44444444444444444444", "55555555555555555555", "777777", "USDC", PP_USDC, 10_000_000_000_000_000_000, PrivacyPoolsNoteStatus::InFlight, None, unix_now() - 1200);
        sess.state.notes.push(orphan.clone());
        sess.state.note_secrets.insert(orphan.commitment.clone(), format!("0x{}", "11".repeat(32)));
        sess.state.recovery_rows.insert("stale-dep".into(), mk_row("exec-stale", PrivacyPoolsOpKind::Deposit, &ep, "d".repeat(64), "root", vec![], vec![orphan.commitment.clone()], None, unix_now() - 1200, BTreeMap::new(), Some(orphan), None));
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!((sess.state.recovery_rows["stale-dep"].status.as_str(), sess.state.notes.len(), sess.state.note_secrets.contains_key("44444444444444444444")), ("in_flight", 1, true));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn note_selection_honors_explicit_commitment_and_prefers_smallest_sufficient_note() {
        let (dir, mut sess) = open_test_sess("pp-select", 0x77);
        let eth = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
        for (c, amt) in [("big", 500u128), ("small", 120u128), ("tiny", 40u128)] {
            sess.state.notes.push(mk_note(c, &format!("nf-{c}"), "99", "ETH", eth, amt, PrivacyPoolsNoteStatus::AspApprovedSpendable, None, unix_now()));
            sess.state.note_secrets.insert(c.into(), format!("0x{}", "11".repeat(32)));
        }
        sess.state.keystore_registered = true;
        sess.state.viewing_public_key = format!("0x{}", "aa".repeat(32));
        assert_eq!((sess.select_spendable_note(eth, 100, None).unwrap().commitment.as_str(), sess.select_spendable_note(eth, 100, Some("big")).unwrap().commitment.as_str(), sess.select_spendable_note(eth, 100, Some("tiny")).unwrap_err().place), ("small", "big", "pp note unavailable"));
        let view = sess.live_state();
        assert!(view.keystore_registered && view.viewing_public_key.as_deref() == Some(format!("0x{}", "aa".repeat(32)).as_str()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ambiguous_relayer_timeout_preserves_change_note_and_stale_prepared_op_cannot_double_spend() {
        use PrivacyPoolsNoteStatus::*;
        assert!(transition_note_status(AspApprovedSpendable, InFlight).is_ok() && transition_note_status(InFlight, Spent).is_ok());
        for (a, b) in [(Spent, AspApprovedSpendable), (RagequitExited, InFlight), (AspScreeningPending, Spent)] {
            assert_eq!(transition_note_status(a, b).unwrap_err().place, "pp note invalid_transition");
        }

        let (dir, mut sess) = open_test_sess("pp-p0-reconcile", 0x77);
        let relay = sess.manifest.privacy_pool_relay.to_owned();
        let input_note = mk_note("11111", "nf-in-1", "101", "USDC", PP_USDC, 100_000_000, InFlight, Some(format!("0x{}", "11".repeat(32))), unix_now());
        let change_note = mk_note("22222", "nf-chg-1", "101", "USDC", PP_USDC, 40_000_000, InFlight, None, unix_now());
        sess.state.notes.extend([input_note.clone(), change_note.clone()]);
        sess.state.note_secrets.insert(change_note.commitment.clone(), format!("0x{}", "cc".repeat(32)));
        let row = mk_row("exec-ambig-1", PrivacyPoolsOpKind::RelayedWithdraw, &relay, "e".repeat(64), "root1", vec![input_note.nullifier.clone()], vec![change_note.commitment.clone()], None, unix_now(), BTreeMap::from([(input_note.nullifier.clone(), AspApprovedSpendable)]), Some(change_note.clone()), None);
        sess.state.recovery_rows.insert("ambig-row".into(), row.clone());

        sess.apply_spend_reconcile_outcome("ambig-row", &row, false, false, false).unwrap();
        assert_eq!((sess.state.recovery_rows["ambig-row"].status.as_str(), sess.state.recovery_rows["ambig-row"].pending_output_note.is_some(), sess.state.notes[0].status, sess.state.notes[1].status, sess.state.note_secrets.contains_key(&change_note.commitment), sess.live_state().in_flight_ops.len()), ("outcome_unknown", true, InFlight, InFlight, true, 1));

        let updated_row = sess.state.recovery_rows["ambig-row"].clone();
        sess.apply_spend_reconcile_outcome("ambig-row", &updated_row, true, false, false).unwrap();
        assert_eq!((sess.state.recovery_rows["ambig-row"].status.as_str(), sess.state.notes[0].status, sess.state.notes[1].status, sess.state.note_secrets.contains_key(&change_note.commitment)), ("confirmed_on_chain", Spent, AspApprovedSpendable, true));

        let mut stale_clone = input_note;
        stale_clone.status = AspApprovedSpendable;
        insert_prepared(&mut sess, "op-stale-1", 8453, PrivacyPoolsOpKind::RelayedWithdraw, "50", Some("0x1111111111111111111111111111111111111111"), &relay, "0.01", "USDC", "f".repeat(64), false, PP_USDC, 50_000_000, 10_000, Some(stale_clone));
        let (signer, rpc, noop): (_, _, Report) = (PrivateKeySigner::random(), QuorumRpc::new(&["http://127.0.0.1:1".parse().unwrap()]).unwrap(), Arc::new(|_| {}));
        assert_eq!(sess.execute(&PrivacyPoolsExecuteRequest { op_id: "op-stale-1".into(), plan_sha256: "f".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false }, &signer, &rpc, &noop).await.unwrap_err().place, "pp exec note_status_stale");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn deposit_from_funding_signer_fails_closed_on_collision_and_missing_prewarm() {
        let (dir, mut sess) = open_test_sess("cloak-pp-eph", 8);
        let (main_signer, eph_signer, noop): (_, _, Report) = (PrivateKeySigner::random(), PrivateKeySigner::random(), Arc::new(|_| {}));
        assert_eq!(sess.deposit_from_funding_signer("ETH", 1_000_000_000_000_000, &main_signer, &main_signer, &noop).await.unwrap_err().place, "pp ephemeral collision");
        assert_eq!(sess.deposit_from_funding_signer("ETH", 0, &main_signer, &eph_signer, &noop).await.unwrap_err().place, "pp ephemeral zero_amount");
        assert_eq!(sess.deposit_from_funding_signer("ETH", 1_000_000_000_000_000, &main_signer, &eph_signer, &noop).await.unwrap_err().place, "pp ephemeral prewarm_required");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn settlement_outcome_preserves_in_flight_and_reverted_never_conflated_with_confirmed() {
        use PrivacyPoolsNoteStatus::*;
        let (dir, mut sess) = open_test_sess("cloak-pp-settle", 0x44);
        let relay = sess.manifest.privacy_pool_relay.to_owned();
        let in_note = mk_note("c-in", "nf-in", "7", "USDC", PP_USDC, 1_239_999, InFlight, Some(format!("0x{}", "11".repeat(32))), unix_now());
        let chg_note = mk_note("c-chg", "nf-chg", "7", "USDC", PP_USDC, 619_999, InFlight, None, unix_now());
        sess.state.notes.extend([in_note, chg_note.clone()]);
        sess.state.note_secrets.insert("c-chg".into(), format!("0x{}", "22".repeat(32)));
        sess.state.note_label_hashes.insert("c-chg".into(), format!("0x{}", "33".repeat(32)));
        let row = mk_row("op-rev", PrivacyPoolsOpKind::RelayedWithdraw, &relay, "a".repeat(64), "r1", vec!["nf-in".into()], vec!["c-chg".into()], Some(format!("0x{}", "aa".repeat(32))), unix_now(), BTreeMap::from([("nf-in".into(), AspApprovedSpendable)]), Some(chg_note), None);
        sess.state.recovery_rows.insert("r1".into(), row.clone());
        sess.apply_spend_reconcile_outcome("r1", &row, false, false, false).unwrap();
        assert_eq!((sess.state.recovery_rows["r1"].status.as_str(), sess.live_state().in_flight_ops.len()), ("outcome_unknown", 1));
        sess.apply_spend_reconcile_outcome("r1", &row, false, true, true).unwrap();
        assert_eq!((sess.state.recovery_rows["r1"].status.as_str(), sess.state.notes.len(), sess.state.notes[0].status), ("reverted_on_chain", 1, AspApprovedSpendable));
        assert!(sess.live_state().in_flight_ops.is_empty() && !sess.state.note_secrets.contains_key("c-chg") && !sess.state.note_label_hashes.contains_key("c-chg"));
        sess.state.notes.push(mk_note("c-dep", "nf-dep", "8", "USDC", PP_USDC, 1_239_999, InFlight, Some(format!("0x{}", "bb".repeat(32))), unix_now()));
        sess.state.note_secrets.insert("c-dep".into(), format!("0x{}", "44".repeat(32)));
        sess.cleanup_reverted_in_flight_outputs(&["c-dep".into()]);
        assert!(!sess.state.notes.iter().any(|n| n.commitment == "c-dep") && !sess.state.note_secrets.contains_key("c-dep"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_state_exposes_ram_trees_max_note_next_action_and_excludes_asp_pending_from_in_flight() {
        use PrivacyPoolsNoteStatus::*;
        let (dir, mut sess) = open_test_sess("cloak-pp-readiness", 0x55);
        sess.state.verifier_codehash_verified = true;
        sess.state.last_verified_asp_root = "0x1234".into();
        sess.state.notes.push(mk_note("c1", "nf1", "11", "USDC", PP_USDC, 25_000_000_000_000_000_000, AspApprovedSpendable, None, unix_now()));
        sess.state.notes.push(mk_note("c2", "nf2", "12", "USDC", PP_USDC, 75_000_000_000_000_000_000, AspApprovedSpendable, None, unix_now()));
        sess.state.notes.push(mk_note("c3", "nf3", "13", "ETH", "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", 50_000_000_000_000_000, AspScreeningPending, None, unix_now()));
        let dep_row = mk_row("dep-1", PrivacyPoolsOpKind::Deposit, sess.manifest.entrypoint, "d".repeat(64), "0x1234", vec![], vec!["c3".into()], Some(format!("0x{}", "cc".repeat(32))), unix_now(), BTreeMap::new(), None, None);
        sess.state.recovery_rows.insert("dep-row".into(), PrivacyPoolsRecoveryRow { status: "deposit_asp_screening_pending".into(), ..dep_row });

        let st_cold = sess.live_state();
        assert!(!st_cold.trees_loaded_in_memory);
        assert!(st_cold.in_flight_ops.is_empty(), "confirmed deposit_asp_screening_pending must not appear in in_flight_ops");
        assert_eq!(st_cold.max_spendable_note_by_asset.get("USDC").map(String::as_str), Some("75"));
        assert_eq!(st_cold.spendable_by_asset.get("USDC").map(String::as_str), Some("100"));

        sess.cached_asp_leaves.push("0x1".into());
        sess.cached_state_leaves.push("0x2".into());
        sess.cached_keystore_leaves.push("0x3".into());
        assert!(sess.live_state().trees_loaded_in_memory);

        sess.state.recovery_rows.insert("rq-1".into(), PrivacyPoolsRecoveryRow { status: "dropped_on_chain".into(), ..mk_row("rq-1", PrivacyPoolsOpKind::RagequitPublicExit, sess.manifest.pool_vault, "b".repeat(64), "0x1234", vec!["nf3".into()], vec![], None, unix_now(), BTreeMap::new(), None, None) });
        assert_eq!(sess.reply_status_for_row("rq-1", &PrivacyPoolsOpKind::RagequitPublicExit), "dropped_on_chain");
        let _ = fs::remove_dir_all(&dir);
    }

    fn spawn_mock_rpc<F>(max_requests: usize, handler: F) -> String
    where
        F: Fn(&Value) -> Value + Send + Sync + 'static,
    {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten().take(max_requests) {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                };
                let Some(end) = header_end else { continue };
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                let clen: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                while buf.len() < end + clen {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let req: Value = serde_json::from_slice(&buf[end..buf.len().min(end + clen)])
                    .unwrap_or(Value::Null);
                let body = handler(&req).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body,
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}/rpc")
    }

    #[tokio::test]
    async fn broadcast_error_and_rpc_lookup_failure_never_delete_note_secrets() {
        use PrivacyPoolsNoteStatus::*;
        let rpc_url = spawn_mock_rpc(2, |req| {
            json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "error": { "code": -32000, "message": "insufficient funds for gas * price + value" },
            })
        });
        let dir = std::env::temp_dir().join(format!("cloak-pp-bcast-err-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(
            8453,
            rpc_url.clone(),
            &dir,
            &[0x61; 32],
        )
        .unwrap()
        .unwrap();
        sess.configure_loopback_test_harness(rpc_url.clone(), rpc_url, None, false).unwrap();

        let dep_tx = format!("0x{}", "ab".repeat(32));
        let dep_note = mk_note("c-dep", "1001", "7", "USDC", PP_USDC, 500, InFlight, Some(dep_tx.clone()), unix_now());
        sess.state.notes.push(dep_note.clone());
        sess.state.note_secrets.insert("c-dep".into(), format!("0x{}", "11".repeat(32)));
        sess.state.note_label_hashes.insert("c-dep".into(), format!("0x{}", "22".repeat(32)));
        let dep_row = mk_row(
            "dep-1",
            PrivacyPoolsOpKind::Deposit,
            sess.manifest.entrypoint,
            "a".repeat(64),
            "r1",
            vec![],
            vec!["c-dep".into()],
            Some(dep_tx.clone()),
            unix_now(),
            BTreeMap::new(),
            Some(dep_note),
            None,
        );
        sess.state.recovery_rows.insert("dep-key".into(), dep_row);

        let rq_tx = format!("0x{}", "cd".repeat(32));
        let rq_note = mk_note("c-rq", "1002", "8", "USDC", PP_USDC, 500, InFlight, Some(rq_tx.clone()), unix_now());
        sess.state.notes.push(rq_note);
        let rq_row = mk_row(
            "rq-1",
            PrivacyPoolsOpKind::RagequitPublicExit,
            sess.manifest.pool_vault,
            "b".repeat(64),
            "r1",
            vec!["1002".into()],
            vec![],
            Some(rq_tx.clone()),
            unix_now(),
            BTreeMap::from([("1002".into(), AspScreeningPending)]),
            None,
            None,
        );
        sess.state.recovery_rows.insert("rq-key".into(), rq_row.clone());

        let noop: Report = Arc::new(|_| {});
        assert!(sess.broadcast_and_reconcile_signed("dep-1", "dep-key", &dep_tx, "0x02", &noop).await.is_err());
        assert_eq!(sess.state.recovery_rows["dep-key"].status, "in_flight");
        assert!(sess.state.recovery_rows["dep-key"].pending_output_note.is_some());
        assert!(sess.state.notes.iter().any(|n| n.commitment == "c-dep" && n.status == InFlight));
        assert!(sess.state.note_secrets.contains_key("c-dep"));
        assert!(sess.state.note_label_hashes.contains_key("c-dep"));

        assert!(sess.broadcast_and_reconcile_signed("rq-1", "rq-key", &rq_tx, "0x02", &noop).await.is_err());
        assert_eq!(sess.state.recovery_rows["rq-key"].status, "in_flight");
        assert!(sess.state.notes.iter().any(|n| n.commitment == "c-rq" && n.status == InFlight));

        // RPC lookup error on unreachable endpoint must NOT count as vanished after grace.
        let (closed_dir, mut closed_sess) = open_test_sess("cloak-pp-closed", 0x62);
        let old_row = PrivacyPoolsRecoveryRow {
            created_at_unix: unix_now() - DROPPED_TX_GRACE_SECS - 10,
            ..rq_row
        };
        assert!(!closed_sess.is_tx_vanished_after_grace("op-err", &old_row, &rq_tx).await);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&closed_dir);
    }

    #[tokio::test]
    async fn succeeded_receipt_expiry_requires_block_pinned_unspent_and_onchain_timestamp() {
        use PrivacyPoolsNoteStatus::*;
        use std::sync::Mutex;
        struct RpcState {
            latest_num: u64,
            latest_ts: u64,
            spent_val: u64,
            last_call_tag: Option<String>,
        }
        let shared = Arc::new(Mutex::new(RpcState { latest_num: 99, latest_ts: 5000, spent_val: 0, last_call_tag: None }));
        let shared_srv = Arc::clone(&shared);
        let rpc_url = spawn_mock_rpc(7, move |req| {
            let mut g = shared_srv.lock().unwrap();
            let res = match req["method"].as_str().unwrap_or("") {
                "eth_getBlockByNumber" => json!({
                    "number": format!("0x{:x}", g.latest_num),
                    "timestamp": format!("0x{:x}", g.latest_ts),
                }),
                "eth_call" => {
                    g.last_call_tag = req["params"][1].as_str().map(str::to_owned);
                    json!(format!("0x{:064x}", g.spent_val))
                }
                _ => Value::Null,
            };
            json!({ "jsonrpc": "2.0", "id": req["id"], "result": res })
        });
        let dir = std::env::temp_dir().join(format!("cloak-pp-rcpt-toctou-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, rpc_url.clone(), &dir, &[0x63; 32])
            .unwrap()
            .unwrap();
        sess.configure_loopback_test_harness(rpc_url.clone(), rpc_url, None, false).unwrap();

        let in_note = mk_note("c-in", "4242", "9", "USDC", PP_USDC, 1000, InFlight, None, 100);
        let chg_note = mk_note("c-chg", "4343", "9", "USDC", PP_USDC, 400, InFlight, None, 100);
        sess.state.notes.extend([in_note, chg_note.clone()]);
        sess.state.note_secrets.insert("c-chg".into(), format!("0x{}", "33".repeat(32)));
        sess.state.note_label_hashes.insert("c-chg".into(), format!("0x{}", "44".repeat(32)));
        let row = mk_row(
            "rel-1",
            PrivacyPoolsOpKind::RelayedWithdraw,
            sess.manifest.privacy_pool_relay,
            "c".repeat(64),
            "r1",
            vec!["4242".into()],
            vec!["c-chg".into()],
            Some(format!("0x{}", "ee".repeat(32))),
            100,
            BTreeMap::from([("4242".into(), AspApprovedSpendable)]),
            Some(chg_note),
            Some(1000),
        );
        sess.state.recovery_rows.insert("rel-key".into(), row.clone());
        let receipt = json!({ "status": "0x1", "blockNumber": "0x64" }); // block 100

        // 1. Lagging node (latest 99 < receipt 100) keeps in_flight without issuing eth_call.
        assert_eq!(sess.verify_succeeded_receipt_state(&row, &receipt).await.unwrap(), ReceiptExpiryCheck::KeepInFlight);
        assert_eq!(shared.lock().unwrap().last_call_tag, None);

        // 2. Synced node (block 100) reports nullifier spent -> ConfirmedSpent.
        {
            let mut g = shared.lock().unwrap();
            g.latest_num = 100;
            g.spent_val = 1;
        }
        assert_eq!(sess.verify_succeeded_receipt_state(&row, &receipt).await.unwrap(), ReceiptExpiryCheck::ConfirmedSpent);
        assert_eq!(shared.lock().unwrap().last_call_tag.as_deref(), Some("0x64"));

        // 3. Unspent at block 101, but on-chain timestamp (1060) is not past 1000 + 60 grace -> KeepInFlight.
        {
            let mut g = shared.lock().unwrap();
            g.latest_num = 101;
            g.latest_ts = 1060;
            g.spent_val = 0;
        }
        assert_eq!(sess.verify_succeeded_receipt_state(&row, &receipt).await.unwrap(), ReceiptExpiryCheck::KeepInFlight);

        // 4. Unspent at block 102 with on-chain timestamp (1061 > 1060) -> ExpiredUnspent (pinned to 0x66).
        {
            let mut g = shared.lock().unwrap();
            g.latest_num = 102;
            g.latest_ts = 1061;
        }
        assert_eq!(sess.verify_succeeded_receipt_state(&row, &receipt).await.unwrap(), ReceiptExpiryCheck::ExpiredUnspent);
        assert_eq!(shared.lock().unwrap().last_call_tag.as_deref(), Some("0x66"));

        // 5. Applying expired_not_spent with remove_secrets = false restores input and keeps change secret.
        sess.apply_spend_reconcile_outcome("rel-key", &row, false, true, false).unwrap();
        sess.set_row_status("rel-key", "expired_not_spent", false);
        assert_eq!(sess.state.recovery_rows["rel-key"].status, "expired_not_spent");
        assert!(sess.state.recovery_rows["rel-key"].pending_output_note.is_some());
        assert_eq!(sess.state.notes.len(), 1);
        assert_eq!(sess.state.notes[0].status, AspApprovedSpendable);
        assert!(sess.state.note_secrets.contains_key("c-chg"));
        assert!(sess.state.note_label_hashes.contains_key("c-chg"));
        let _ = fs::remove_dir_all(&dir);
    }
}
