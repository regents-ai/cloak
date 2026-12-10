//! Live Privacy Pools v2 session orchestrator for Base (8453), Ethereum (1), and Sepolia (11155111).
//! Enforces lazy sandboxed worker spawning, per-operation Tor `IsolateSOCKSAuth` scopes,
//! bulk-only ASP sync with on-chain Poseidon LeanIMT root verification, `0o400` SHA-256 circuit
//! pinning, single-use `planSha256` execution, and `CSW2` pre-broadcast recovery persistence.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use alloy::{
    primitives::{Address, B256, U256, keccak256},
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
        AssetRoute, BrokerHttpRequest, BrokerPolicy, BrokerRole, CeremonyTier,
        PINNED_APP_IDENTIFIER, PrivacyPoolsBroker, PrivacyPoolsChainManifest, PrivacyPoolsOpKind,
        SandboxedPrivacyPoolsWorker, VerifiedArtifactCache, VerifiedCircuitFiles, base64_decode,
        base64_encode, frozen_chain_manifests, pinned_circuit_artifacts,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteRecord, PrivacyPoolsNoteStatus, PrivacyPoolsRecoveryRow,
        PrivacyPoolsVaultState, PrivacyPoolsVaultStore,
    },
    privacy_pools_tx::{BuildSignedTxRequest, build_and_sign_eip1559_tx},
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsLiveState {
    pub supported_on_chain: bool, pub chain_id: u64, pub chain_name: String, pub worker_available: bool, pub worker_hint: String,
    pub artifacts_ready: bool, pub cached_circuits: Vec<String>, pub missing_circuits: Vec<String>, pub synced_block: u64,
    pub last_verified_asp_root: String, pub verifier_codehash_verified: bool, pub relayer_processor_verified: bool,
    pub per_tx_tor_isolated: bool, pub routes: Vec<AssetRoute>, pub notes: Vec<PrivacyPoolsNoteView>,
    pub in_flight_ops: Vec<PrivacyPoolsRecoveryRowView>, pub spendable_by_asset: BTreeMap<String, String>, pub pending_by_asset: BTreeMap<String, String>,
    #[serde(default)] pub asp_leaf_count: u64,
    #[serde(default)] pub keystore_registered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub viewing_public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub pool_stats: Option<PoolStatsSnapshot>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPrewarmRequest { #[serde(default)] pub circuits: Option<Vec<String>> }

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
    #[cfg(any(test, debug_assertions))]
    if let Ok(dir) = std::env::var("CLOAK_PRIVACY_POOLS_WORKER_DIR")
        && let Some(script) = find_script(Path::new(dir.trim()))
        && let Some(node) = find_node(None)
    {
        return Some((node, script));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
        && let Some(script) = find_script(&exe_dir.join("privacy-pools-worker"))
        && let Some(node) = find_node(Some(exe_dir.join(node_bin_name)))
    {
        return Some((node, script));
    }
    #[cfg(any(test, debug_assertions))]
    if let Some(script) = find_script(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../privacy-pools-worker"))
        && let Some(node) = find_node(None)
    {
        return Some((node, script));
    }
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
        if let Some(script) = find_script(&pack.join("worker"))
            && let Some(node) = find_node(Some(pack.join(node_bin_name)))
        {
            return Some((node, script));
        }
    }
    #[cfg(any(test, debug_assertions))]
    if let Some(script) = find_script(Path::new("wallet/privacy-pools-worker"))
        && let Some(node) = find_node(None)
    {
        return Some((node, script));
    }
    None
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
        notes: Vec::new(), in_flight_ops: Vec::new(), spendable_by_asset: BTreeMap::new(),
        pending_by_asset: BTreeMap::new(), asp_leaf_count: 0, keystore_registered: false, viewing_public_key: None, pool_stats: None,
    }
}

impl PrivacyPoolsLiveSession {
    pub fn open_if_supported(chain_id: u64, rpc_url: String, state_dir: &Path, vault_secret: &[u8; 32]) -> Result<Option<Self>, Failure> {
        let Some(manifest) = frozen_chain_manifests().into_iter().find(|m| m.chain_id == chain_id) else { return Ok(None); };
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

    /// Mainnet signing is only enabled after on-chain verifier codehashes and ASP root have been verified.
    fn allow_mainnet_signing(&self) -> bool {
        if self.manifest.chain_id == 11_155_111 {
            return false;
        }
        self.state.verifier_codehash_verified && !self.state.last_verified_asp_root.is_empty()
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
        let mut pending_raw: BTreeMap<String, (u128, u8)> = BTreeMap::new();
        let mut notes = Vec::with_capacity(self.state.notes.len());
        for n in &self.state.notes {
            let dec = self.decimals_for_note(n);
            match n.status {
                PrivacyPoolsNoteStatus::AspApprovedSpendable => {
                    let e = spendable_raw.entry(n.asset_symbol.clone()).or_insert((0, dec));
                    e.0 = e.0.saturating_add(n.amount_raw);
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
                ragequit_eligible: matches!(n.status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable)
                    && self.state.note_secrets.contains_key(&n.commitment),
                deposit_tx_hash: n.deposit_tx_hash.clone(),
                created_at_unix: crate::phase2_views::clamp_unix_timestamp(n.created_at_unix),
            });
        }
        let in_flight_ops = self.state.recovery_rows.values()
            .filter(|r| matches!(r.status.as_str(), "in_flight" | "outcome_unknown" | "deposit_asp_screening_pending"))
            .map(|r| PrivacyPoolsRecoveryRowView {
                op_id: r.op_id.clone(), kind: r.kind.clone(), status: r.status.clone(),
                tx_hash: r.tx_hash.clone(), created_at_unix: crate::phase2_views::clamp_unix_timestamp(r.created_at_unix),
            })
            .collect();
        PrivacyPoolsLiveState {
            supported_on_chain: true, chain_id: self.manifest.chain_id, chain_name: self.manifest.name.to_owned(),
            worker_available, worker_hint, artifacts_ready: missing.is_empty(), cached_circuits: cached,
            missing_circuits: missing, synced_block: self.state.last_synced_block,
            last_verified_asp_root: self.state.last_verified_asp_root.clone(),
            verifier_codehash_verified: self.state.verifier_codehash_verified,
            relayer_processor_verified: self.state.relayer_processor_verified,
            per_tx_tor_isolated: has_https_proxy(), routes: self.manifest.asset_routes.clone(), notes, in_flight_ops,
            spendable_by_asset: spendable_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            pending_by_asset: pending_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            asp_leaf_count: self.state.last_asp_leaf_count, keystore_registered: self.state.keystore_registered,
            viewing_public_key: (!self.state.viewing_public_key.is_empty()).then(|| self.state.viewing_public_key.clone()),
            pool_stats: self.cached_pool_stats.clone(),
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

    pub async fn sync(&mut self, signer: &PrivateKeySigner) -> Result<PrivacyPoolsLiveState, Failure> {
        self.ensure_worker_unlocked(signer).await?;
        let op_id = format!("sync-{}", random_hex_tag());
        for (addr, codehash) in [
            (self.manifest.deposit_verifier, self.manifest.deposit_verifier_codehash),
            (self.manifest.ragequit_verifier, self.manifest.ragequit_verifier_codehash),
        ] {
            let res = self.call_worker("check_contract_codehash", json!({
                "rpcUrl": self.rpc_url, "address": addr, "expectedCodehash": codehash, "opId": op_id,
            })).await?;
            if res["matches"] != Value::Bool(true) {
                self.state.verifier_codehash_verified = false;
                let _ = self.vault_store.save(&self.state);
                return Err(Failure::rejected("On-chain Privacy Pools verifier bytecode does not match Cloak's pinned ceremony hash.", "pp verifier codehash_mismatch"));
            }
        }
        self.state.verifier_codehash_verified = true;

        let rel = self.call_worker("verify_relayer_details", json!({
            "relayerBaseUrl": self.relayer_base_url, "chainId": self.manifest.chain_id,
            "expectedEntrypoint": self.manifest.entrypoint, "expectedPoolVault": self.manifest.pool_vault,
            "expectedRelay": self.manifest.privacy_pool_relay, "expectedRelayerAddress": self.manifest.relayer_signer_eoa,
            "opId": op_id,
        })).await?;
        if rel["processorValid"] != Value::Bool(true) {
            self.state.relayer_processor_verified = false;
            let _ = self.vault_store.save(&self.state);
            return Err(Failure::rejected("Relayer /v1/details contracts do not match the frozen manifest.", "pp relayer mismatch"));
        }
        self.state.relayer_processor_verified = true;

        let fin = self.call_worker("broker_rpc_finalized_block", json!({ "rpcUrl": self.rpc_url, "opId": op_id })).await?;
        let latest = self.call_worker("broker_rpc_block_number", json!({ "rpcUrl": self.rpc_url, "opId": op_id })).await?;
        let latest_block = parse_hex_u64_strict(latest["blockNumber"].as_str())
            .ok_or_else(|| Failure::network("pp rpc block_number"))?;
        let synced_block = if fin["status"] == "finalized" {
            parse_hex_u64_strict(fin["blockNumber"].as_str())
                .ok_or_else(|| Failure::network("pp rpc finalized_block"))?
        } else if self.require_finalized_block {
            return Err(Failure::rejected(
                "RPC finality tag is unavailable; refusing unsafe unfinalized Privacy Pools sync.",
                "pp rpc finality_unavailable",
            ));
        } else {
            latest_block
        };

        let owner_checksum = signer.address().to_checksum(None);
        let ks = self.call_worker("check_keystore_registration", json!({
            "rpcUrl": self.rpc_url, "keystore": self.manifest.keystore,
            "ownerAddress": owner_checksum, "opId": op_id,
        })).await?;
        self.state.keystore_registered = ks["authPolicyRegistered"] == Value::Bool(true)
            && ks["authPolicyMatchesLocal"] == Value::Bool(true)
            && ks["viewingKeyRegistered"] == Value::Bool(true)
            && ks["viewingKeyMatchesLocal"] == Value::Bool(true);
        if let Some(vk) = ks["viewingPublicKey"].as_str().filter(|s| s.starts_with("0x")) {
            self.state.viewing_public_key = vk.to_owned();
        }

        let tracked: Vec<String> = self.state.notes.iter()
            .filter(|n| n.status == PrivacyPoolsNoteStatus::AspScreeningPending)
            .map(|n| n.label.clone()).collect();
        let asp = self.call_worker("sync_bulk_asp", json!({
            "aspBaseUrl": self.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "entrypoint": self.manifest.entrypoint, "aspRegistry": self.manifest.asp_registry,
            "trackedLabels": tracked, "includeLeaves": true, "opId": op_id,
        })).await?;
        if asp["rootMatchesOnChain"] != Value::Bool(true) {
            return Err(Failure::rejected("ASP association-set leaves failed Poseidon LeanIMT verification against ASPRegistry.latestASPRoot().", "pp asp root_mismatch"));
        }
        if let Some(lh_map) = asp["trackedLabelHashes"].as_object() {
            for note in &self.state.notes {
                if let Some(lh) = lh_map.get(&note.label).and_then(Value::as_str) {
                    self.state.note_label_hashes.insert(note.commitment.clone(), lh.to_owned());
                }
            }
        }
        self.cached_asp_leaves = asp["leavesHex"].as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let leaf_count = asp["leafCount"].as_u64().unwrap_or(self.cached_asp_leaves.len() as u64);
        if leaf_count > 0 { self.state.last_asp_leaf_count = leaf_count; }
        let snapshot_block = self.refresh_merkle_trees(&op_id, latest_block).await?;
        let scan_from = if self.state.last_note_scan_block > 0 { self.state.last_note_scan_block.saturating_add(1) } else { self.manifest.from_block };
        let known_comms: Vec<String> = self.state.notes.iter().map(|n| n.commitment.clone()).collect();
        if let Ok(scan) = self.call_worker("scan_notes_for_account", json!({
            "aspBaseUrl": self.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "entrypoint": self.manifest.entrypoint, "poolVault": self.manifest.pool_vault,
            "ownerAddress": owner_checksum, "fromBlock": scan_from, "snapshotBlock": snapshot_block,
            "toBlock": latest_block, "knownCommitments": known_comms, "opId": op_id,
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
                    if ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS { self.state.note_created_timestamps.insert(c.to_owned(), ts); }
                    self.state.note_secrets.insert(c.to_owned(), sec.to_owned());
                    let status = if item["spent"] == Value::Bool(true) { PrivacyPoolsNoteStatus::Spent }
                        else if self.is_commitment_label_in_asp(c, Some(lbl)) { PrivacyPoolsNoteStatus::AspApprovedSpendable }
                        else { PrivacyPoolsNoteStatus::AspScreeningPending };
                    self.state.notes.push(PrivacyPoolsNoteRecord {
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

        let approved: BTreeSet<String> = asp["approvedLabels"].as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        for note in &mut self.state.notes {
            if note.status == PrivacyPoolsNoteStatus::AspScreeningPending && approved.contains(&note.label) {
                note.status = transition_note_status(note.status, PrivacyPoolsNoteStatus::AspApprovedSpendable)?;
                for row in self.state.recovery_rows.values_mut() {
                    if row.status == "deposit_asp_screening_pending" && row.output_commitments.contains(&note.commitment) {
                        row.status = "confirmed_on_chain".to_owned();
                    }
                }
            }
        }

        // Backfill authoritative on-chain PoolVault.commitments(commitment) timestamps for active notes.
        let need_ts: Vec<String> = self.state.notes.iter()
            .filter(|n| matches!(n.status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable))
            .filter(|n| self.state.note_created_timestamps.get(&n.commitment).copied().unwrap_or(0) < MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS)
            .map(|n| n.commitment.clone())
            .collect();
        if !need_ts.is_empty() {
            let ts_res = self.call_worker("get_commitment_timestamps", json!({
                "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
                "commitments": need_ts, "opId": op_id,
            })).await?;
            if let Some(map) = ts_res["timestamps"].as_object() {
                for (c, v) in map {
                    if let Some(ts) = v.as_str().and_then(|s| s.parse::<u64>().ok())
                        && ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS
                    {
                        self.state.note_created_timestamps.insert(c.clone(), ts);
                    }
                }
            }
        }

        // Self-heal note spend status against on-chain PoolVault.spentNullifiers.
        let active_nfs: Vec<String> = self.state.notes.iter()
            .filter(|n| matches!(n.status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable))
            .map(|n| n.nullifier.clone())
            .collect();
        if !active_nfs.is_empty() {
            let spent_res = self.call_worker("check_nullifiers_spent", json!({
                "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
                "nullifiers": active_nfs, "opId": op_id,
            })).await?;
            if let Some(map) = spent_res["results"].as_object() {
                for note in &mut self.state.notes {
                    if matches!(note.status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable)
                        && map.get(&note.nullifier) == Some(&Value::Bool(true))
                    {
                        note.status = PrivacyPoolsNoteStatus::Spent;
                    }
                }
            }
        }

        self.state.last_synced_block = synced_block;
        self.state.last_verified_asp_root = asp["onChainRoot"].as_str().unwrap_or_default().to_owned();
        self.reconcile_rows_inner(None).await?;
        self.vault_store.save(&self.state)?;
        Ok(self.live_state())
    }

    async fn refresh_merkle_trees(&mut self, op_id: &str, to_block: u64) -> Result<u64, Failure> {
        let trees = self.call_worker("sync_merkle_trees", json!({
            "aspBaseUrl": self.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "entrypoint": self.manifest.entrypoint,
            "poolVault": self.manifest.pool_vault, "keystore": self.manifest.keystore,
            "fromBlock": self.manifest.from_block, "toBlock": to_block, "opId": op_id,
        })).await?;
        if trees["stateRootKnownOnChain"] != Value::Bool(true) || trees["keystoreRootKnownOnChain"] != Value::Bool(true) {
            return Err(Failure::rejected(
                "Synced PoolVault or Keystore Merkle root is not recognized on-chain via isKnownRoot().",
                "pp trees unknown_root",
            ));
        }
        self.cached_state_leaves = trees["stateLeavesHex"].as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        self.cached_keystore_leaves = trees["keystoreLeavesHex"].as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        Ok(trees["snapshotBlockNumber"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0))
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
        if self.verified_circuit_on_disk(tier, needed_circuit).is_none() {
            return Err(Failure::rejected(
                format!("Pre-warm Privacy Pools circuits first (missing {needed_circuit})."),
                "pp prepare prewarm_required",
            ));
        }
        if !self.state.verifier_codehash_verified || self.state.last_verified_asp_root.is_empty() {
            return Err(Failure::rejected("Run Privacy Pools Sync to verify the ASP root and verifiers first.", "pp prepare sync_required"));
        }
        match req.kind {
            PrivacyPoolsOpKind::RagequitPublicExit if self.cached_keystore_leaves.is_empty() => {
                return Err(Failure::rejected("Run Privacy Pools Sync to reload keystore Merkle leaves before preparing Ragequit.", "pp prepare sync_required"));
            }
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer
                if self.cached_state_leaves.is_empty()
                    || self.cached_keystore_leaves.is_empty()
                    || self.cached_asp_leaves.is_empty() =>
            {
                return Err(Failure::rejected("Run Privacy Pools Sync to reload live state, keystore, and ASP Merkle trees before preparing.", "pp prepare sync_required"));
            }
            _ => {}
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

        let op_id = format!("prep-{}", random_hex_tag());
        let now = unix_now();
        self.prepared.retain(|_, p| p.plan.expires_at_unix > now);
        let in_flight_nullifiers: BTreeSet<&str> = self.state.recovery_rows.values()
            .filter(|r| matches!(r.status.as_str(), "in_flight" | "outcome_unknown"))
            .flat_map(|r| r.input_nullifiers.iter().map(String::as_str))
            .collect();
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
                        let yq = self.call_worker("quote_yield_deposit", json!({
                            "rpcUrl": self.rpc_url, "shareTokenAddress": share_token_address,
                            "ppRouterAddress": pp_router_address, "underlyingBudgetRaw": parsed_input_raw.to_string(), "opId": op_id,
                        })).await?;
                        let shares_raw = yq["sharesRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(|| Failure::network("pp yield quote shares"))?;
                        let max_in_raw = yq["maxUnderlyingInRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(|| Failure::network("pp yield quote max_in"))?;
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
                let note = self.select_spendable_note(&pool_asset_addr, parsed_input_raw, req.note_commitment.as_deref())?;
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

                let provisional_outputs: u8 = if req.kind == PrivacyPoolsOpKind::PrivateTransfer && note.amount_raw > parsed_input_raw { 2 } else { 1 };
                let q = self.call_worker("fetch_live_relayer_quote", json!({
                    "relayerBaseUrl": self.relayer_base_url, "chainId": self.manifest.chain_id,
                    "kind": if req.kind == PrivacyPoolsOpKind::RelayedWithdraw { "relayed_withdraw" } else { "private_transfer" },
                    "asset": pool_asset_addr, "amount": parsed_input_raw.to_string(),
                    "recipient": recipient_checked, "inputs": 1, "outputs": provisional_outputs, "opId": op_id,
                })).await?;
                let quoted_proc = q["processor"].as_str().unwrap_or("").to_owned();
                let effective_proc = match (&req.kind, &route) {
                    (PrivacyPoolsOpKind::PrivateTransfer, _) => {
                        if !quoted_proc.eq_ignore_ascii_case(self.manifest.relayer_signer_eoa)
                            && !quoted_proc.eq_ignore_ascii_case(self.manifest.privacy_pool_relay)
                        {
                            return Err(Failure::rejected("Relayer returned an unpinned transfer processor address.", "pp relayer processor_mismatch"));
                        }
                        quoted_proc
                    }
                    (PrivacyPoolsOpKind::RelayedWithdraw, AssetRoute::YieldShareWrapped { pp_router_address, .. }) => {
                        if !quoted_proc.eq_ignore_ascii_case(self.manifest.privacy_pool_relay)
                            && !quoted_proc.eq_ignore_ascii_case(pp_router_address)
                        {
                            return Err(Failure::rejected("Relayer returned an unpinned withdrawal processor address.", "pp relayer processor_mismatch"));
                        }
                        pp_router_address.clone()
                    }
                    (PrivacyPoolsOpKind::RelayedWithdraw, AssetRoute::DirectPoolAsset { .. }) => {
                        if !quoted_proc.eq_ignore_ascii_case(self.manifest.privacy_pool_relay) {
                            return Err(Failure::rejected("Relayer returned an unpinned withdrawal processor address.", "pp relayer processor_mismatch"));
                        }
                        self.manifest.privacy_pool_relay.to_owned()
                    }
                    _ => unreachable!(),
                };
                if q["feeCommitment"]["asset"].as_str().is_none_or(|a| !a.eq_ignore_ascii_case(&pool_asset_addr)) {
                    return Err(Failure::rejected("Relayer feeCommitment asset does not match selected pool asset.", "pp relayer asset_mismatch"));
                }
                let fee_u128 = q["feeAmount"].as_str()
                    .and_then(|s| s.parse::<u128>().ok())
                    .ok_or_else(|| Failure::rejected("Relayer quote returned a missing or invalid feeAmount.", "pp relayer invalid_fee"))?;
                if note.amount_raw < parsed_input_raw.saturating_add(fee_u128) {
                    return Err(Failure::rejected("ASP-approved note balance is too small to cover amount plus relayer fee.", "pp insufficient_balance"));
                }
                let change_raw = note.amount_raw.saturating_sub(parsed_input_raw.saturating_add(fee_u128));
                if req.kind == PrivacyPoolsOpKind::PrivateTransfer && change_raw > 0 && self.verified_circuit_on_disk(tier, "transact_1x2").is_none() {
                    return Err(Failure::rejected("Pre-warm Privacy Pools circuits first (missing transact_1x2 for private transfer with change).", "pp prepare prewarm_required"));
                }
                let fee_exp_secs = q["expirationMs"].as_i64()
                    .filter(|&ms| ms > 0)
                    .map(|ms| ms / 1000)
                    .ok_or_else(|| Failure::rejected("Relayer quote missing valid feeCommitment expiration.", "pp relayer invalid_expiry"))?;
                let exp_s = fee_exp_secs.min(now + DEFAULT_QUOTE_TTL_SECS);
                let (min_out, summary) = match (&req.kind, &route) {
                    (PrivacyPoolsOpKind::RelayedWithdraw, AssetRoute::YieldShareWrapped { share_token_address, pp_router_address, external_symbol, share_symbol, .. }) => {
                        let yw = self.call_worker("quote_yield_withdraw", json!({
                            "rpcUrl": self.rpc_url, "shareTokenAddress": share_token_address, "ppRouterAddress": pp_router_address,
                            "shareAmountRaw": parsed_input_raw.to_string(), "slippageBps": 100, "opId": op_id,
                        })).await?;
                        let min_u = yw["minUnderlyingOutRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(|| Failure::network("pp yield withdraw min_out"))?;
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
                        && matches!(n.status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable)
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
        if !req.owner_authenticated {
            return Err(Failure::rejected("Owner Touch ID / password authentication is required before execution.", "pp auth owner_required"));
        }
        if self.state.consumed_plan_hashes.contains(&req.plan_sha256) {
            return Err(Failure::rejected("This Privacy Pools plan was already submitted.", "pp plan replay"));
        }
        {
            let prep_ref = self.prepared.get(&req.op_id).ok_or_else(|| {
                Failure::rejected("Prepared Privacy Pools plan not found or already consumed.", "pp exec unprepared")
            })?;
            if prep_ref.plan.chain_id != self.manifest.chain_id {
                return Err(Failure::rejected("Prepared plan chain does not match active Privacy Pools session.", "pp exec chain_mismatch"));
            }
            if prep_ref.plan.plan_sha256 != req.plan_sha256 {
                return Err(Failure::rejected("Plan hash mismatch; prepare a fresh quote.", "pp exec plan_mismatch"));
            }
            if unix_now() >= prep_ref.plan.expires_at_unix {
                self.prepared.remove(&req.op_id);
                return Err(Failure::rejected("Prepared plan expired; refresh quote before sending.", "pp exec expired"));
            }
            if prep_ref.plan.kind == PrivacyPoolsOpKind::RagequitPublicExit && !req.explicit_ragequit_ack {
                return Err(Failure::rejected("Explicit acknowledgement of public deposit-to-exit linkability is required for Ragequit.", "pp ragequit ack_required"));
            }
        }
        let prep = self.prepared.remove(&req.op_id).expect("validated prepared plan");
        let live_selected_note = if prep.plan.kind != PrivacyPoolsOpKind::Deposit {
            Some(self.resolve_live_note_for_execute(&prep)?)
        } else {
            None
        };

        self.ensure_worker_unlocked(signer).await?;
        let tier = CeremonyTier::for_chain_id(self.manifest.chain_id)?;
        let exec_op_id = format!("exec-{}", random_hex_tag());
        let owner_addr = signer.address();
        let owner_checksum = owner_addr.to_checksum(None);

        report(Progress::Step { step: Step::Proving });
        let (tx_hash, status) = match prep.plan.kind {
            PrivacyPoolsOpKind::Deposit => {
                let files = self.verified_circuit_on_disk(tier, "deposit")
                    .ok_or_else(|| Failure::rejected("Missing pre-warmed deposit circuit.", "pp exec missing_circuit"))?;
                let note_secret = random_bn254_scalar_hex()?;
                let deposit_secret = random_bn254_scalar_hex()?;
                let (router_mode, value_wei, to_contract) = match &prep.route {
                    AssetRoute::DirectPoolAsset { pool_asset_address, .. } => {
                        let is_eth = pool_asset_address.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee");
                        (Value::Null, if is_eth { prep.amount_raw } else { 0 }, self.manifest.entrypoint.to_owned())
                    }
                    AssetRoute::YieldShareWrapped { pp_router_address, native_mode, .. } => {
                        if *native_mode { (json!("native"), prep.max_underlying_in.unwrap_or(prep.amount_raw), pp_router_address.clone()) }
                        else { (json!("erc20"), 0, pp_router_address.clone()) }
                    }
                };
                let dep = self.call_worker("prove_and_encode_deposit", json!({
                    "circuitFiles": circuit_files_json(&files),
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
                let commitment = dep["commitment"].as_str().unwrap_or_default().to_owned();
                let nullifier = dep["nullifier"].as_str().unwrap_or_default().to_owned();
                let label = dep["label"].as_str().unwrap_or_default().to_owned();
                let label_hash = dep["labelHash"].as_str().unwrap_or_default().to_owned();
                report(Progress::Step { step: Step::Sending });
                let mut nonce = self.broker_nonce(&exec_op_id, owner_addr).await?;
                let (max_fee, prio_fee) = self.broker_fees(&exec_op_id).await?;
                let allow_mainnet = self.allow_mainnet_signing();
                // Ensure on-chain Keystore registration (authPolicy + viewingKey) BEFORE deposit so
                // Ragequit, private spends, and inbound private transfers work on fresh accounts.
                self.ensure_keystore_registered(&exec_op_id, signer, &mut nonce, max_fee, prio_fee, allow_mainnet, report).await?;
                // Complete ERC-20 allowance approval BEFORE consuming plan_sha256 / committing preflight row.
                if let Some((erc20_addr, spender)) = erc20_approval_target(&prep.route, self.manifest.entrypoint) {
                    let allow = self.broker_erc20_allowance(&exec_op_id, erc20_addr, owner_addr, spender).await?;
                    let needed = prep.max_underlying_in.unwrap_or(prep.amount_raw);
                    if allow < U256::from(needed) {
                        report(Progress::Step { step: Step::Confirming });
                        self.broker_approve_and_confirm(&exec_op_id, erc20_addr, spender, needed, nonce, max_fee, prio_fee, allow_mainnet, signer).await?;
                        nonce = nonce.saturating_add(1);
                        report(Progress::Step { step: Step::Sending });
                    }
                }
                // Sign deposit transaction FIRST so its deterministic tx_hash and nonce are persisted
                // in CSW2 BEFORE broadcast — preventing secret loss if the broadcast reply drops.
                let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
                    chain_id: self.manifest.chain_id, to: to_contract,
                    calldata_hex: dep["calldata"].as_str().unwrap_or("").to_owned(),
                    value_wei: value_wei.to_string(), nonce, gas_limit: 1_500_000,
                    max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
                    allow_mainnet_signing: allow_mainnet,
                }, signer)?;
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
                if !self.state.notes.iter().any(|n| n.commitment == in_flight_note.commitment) {
                    self.state.notes.push(in_flight_note.clone());
                }
                let row_key = self.persist_preflight(
                    &exec_op_id,
                    &prep,
                    vec![],
                    vec![commitment.clone()],
                    Some(in_flight_note),
                    Some(signed.tx_hash.clone()),
                    Some(nonce),
                    None,
                    Some(owner_checksum.clone()),
                )?;
                let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
                if hash != signed.tx_hash {
                    if let Some(r) = self.state.recovery_rows.get_mut(&row_key) {
                        r.tx_hash = Some(hash.clone());
                    }
                    self.vault_store.save(&self.state)?;
                }
                report(Progress::Step { step: Step::Confirming });
                self.reconcile_after_broadcast(&exec_op_id, &row_key).await;
                self.vault_store.save(&self.state)?;
                let out_status = match self.state.recovery_rows.get(&row_key).map(|r| r.status.as_str()) {
                    Some("deposit_asp_screening_pending") => "asp_screening_pending",
                    Some("confirmed_on_chain") => "confirmed_on_chain",
                    Some("deposit_reverted") => "deposit_reverted",
                    _ => "in_flight_submitted",
                };
                (hash, out_status.to_owned())
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                let files = self.verified_circuit_on_disk(tier, "ragequit")
                    .ok_or_else(|| Failure::rejected("Missing pre-warmed ragequit circuit.", "pp exec missing_circuit"))?;
                let note = live_selected_note.clone().ok_or_else(|| Failure::rejected("No note selected for Ragequit.", "pp ragequit no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp ragequit missing_secret"))?;
                let label_hex = parse_bn254_label_hex(&note.label)?;
                let mut nonce = self.broker_nonce(&exec_op_id, owner_addr).await?;
                let (max_fee, prio_fee) = self.broker_fees(&exec_op_id).await?;
                let allow_mainnet = self.allow_mainnet_signing();
                let ks_check = self.ensure_keystore_registered(&exec_op_id, signer, &mut nonce, max_fee, prio_fee, allow_mainnet, report).await?;
                if ks_check.sent_tx || !self.cached_keystore_leaves.iter().any(|l| l.eq_ignore_ascii_case(&ks_check.keystore_leaf)) {
                    let latest = self.call_worker("broker_rpc_block_number", json!({ "rpcUrl": self.rpc_url, "opId": exec_op_id })).await?;
                    let latest_block = parse_hex_u64_strict(latest["blockNumber"].as_str())
                        .ok_or_else(|| Failure::network("pp rpc block_number"))?;
                    self.refresh_merkle_trees(&exec_op_id, latest_block).await?;
                }
                if self.cached_keystore_leaves.is_empty() {
                    return Err(Failure::rejected("Run Privacy Pools Sync to fetch live keystore Merkle leaves before Ragequit.", "pp exec sync_trees_required"));
                }
                let created_ts = self.state.note_created_timestamps.get(&note.commitment).copied().unwrap_or(0);
                let rq = self.call_worker("prove_and_encode_ragequit", json!({
                    "circuitFiles": circuit_files_json(&files), "ownerAddress": owner_checksum,
                    "tokenId": note.pool_asset_address, "valueHex": format!("0x{:x}", note.amount_raw),
                    "labelHex": label_hex, "noteSecretHex": secret_hex,
                    "keystoreLeavesHex": self.cached_keystore_leaves,
                    "requireSyncedTrees": true,
                    "createdAtBlockHex": format!("0x{:x}", created_ts.max(1)),
                    "txHashHex": note.deposit_tx_hash.clone().unwrap_or_else(|| format!("0x{}", "11".repeat(32))),
                    "verifyOnChain": { "rpcUrl": self.rpc_url, "verifierAddress": self.manifest.ragequit_verifier, "opId": exec_op_id },
                })).await?;
                if rq["localVerified"] != Value::Bool(true) || rq["onChainVerified"] != Value::Bool(true) {
                    return Err(Failure::rejected("Ragequit Groth16 proof failed verification.", "pp ragequit proof_failed"));
                }
                report(Progress::Step { step: Step::Sending });
                let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
                    chain_id: self.manifest.chain_id, to: self.manifest.pool_vault.to_owned(),
                    calldata_hex: rq["calldata"].as_str().unwrap_or("").to_owned(),
                    value_wei: "0".to_owned(), nonce, gas_limit: 1_000_000,
                    max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
                    allow_mainnet_signing: allow_mainnet,
                }, signer)?;
                let row_key = self.persist_preflight(
                    &exec_op_id,
                    &prep,
                    vec![note.nullifier.clone()],
                    vec![],
                    None,
                    Some(signed.tx_hash.clone()),
                    Some(nonce),
                    None,
                    Some(owner_checksum.clone()),
                )?;
                let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
                if hash != signed.tx_hash {
                    if let Some(r) = self.state.recovery_rows.get_mut(&row_key) {
                        r.tx_hash = Some(hash.clone());
                    }
                    self.vault_store.save(&self.state)?;
                }
                report(Progress::Step { step: Step::Confirming });
                self.reconcile_after_broadcast(&exec_op_id, &row_key).await;
                self.vault_store.save(&self.state)?;
                let out_status = match self.state.recovery_rows.get(&row_key).map(|r| r.status.as_str()) {
                    Some("confirmed_on_chain") => "ragequit_confirmed",
                    Some("reverted_on_chain") => "ragequit_reverted",
                    _ => "ragequit_in_flight",
                };
                (hash, out_status.to_owned())
            }
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                if self.cached_state_leaves.is_empty() || self.cached_keystore_leaves.is_empty() || self.cached_asp_leaves.is_empty() {
                    return Err(Failure::rejected("Run Privacy Pools Sync to fetch live state, keystore, and ASP Merkle trees before executing.", "pp exec sync_trees_required"));
                }
                let live_asp = self.call_worker("get_latest_asp_root", json!({
                    "rpcUrl": self.rpc_url, "aspRegistry": self.manifest.asp_registry, "opId": exec_op_id,
                })).await?;
                if live_asp["onChainRoot"].as_str() != Some(prep.asp_root_at_prepare.as_str())
                    || self.state.last_verified_asp_root != prep.asp_root_at_prepare
                {
                    return Err(Failure::rejected(
                        "On-chain ASP root drifted after quote preparation; re-sync and prepare a fresh plan.",
                        "pp exec asp_root_drift",
                    ));
                }
                let note = live_selected_note.clone().ok_or_else(|| Failure::rejected("No ASP-approved note selected.", "pp exec no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp exec missing_secret"))?;
                let mut created_ts = self.state.note_created_timestamps.get(&note.commitment).copied().unwrap_or(0);
                if created_ts < MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS
                    && let Ok(ts) = self.fetch_commitment_timestamp(&exec_op_id, &note.commitment).await
                    && ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS
                {
                    created_ts = ts;
                    self.state.note_created_timestamps.insert(note.commitment.clone(), ts);
                    let _ = self.vault_store.save(&self.state);
                }
                if created_ts < MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS {
                    return Err(Failure::rejected(
                        "Input note does not have a confirmed on-chain commitment timestamp yet; wait for confirmation and re-sync.",
                        "pp exec missing_commitment_timestamp",
                    ));
                }
                let change_secret = random_bn254_scalar_hex()?;
                let change_raw = note.amount_raw.saturating_sub(prep.amount_raw.saturating_add(prep.fee_raw));
                let label_hex = parse_bn254_label_hex(&note.label)?;
                let is_private_transfer = prep.plan.kind == PrivacyPoolsOpKind::PrivateTransfer;
                let circuit_name = if is_private_transfer && change_raw > 0 { "transact_1x2" } else { "transact_1x1" };
                let files = self.verified_circuit_on_disk(tier, circuit_name)
                    .ok_or_else(|| Failure::rejected(format!("Missing pre-warmed {circuit_name} circuit."), "pp exec missing_circuit"))?;
                let (recipient_addr, recipient_secret, recipient_val_hex, recipient_vk, amount_out_hex, payout_recipient) = if is_private_transfer {
                    let recip = prep.plan.recipient.as_deref()
                        .and_then(|r| hex_address(r.trim()))
                        .map(|a| a.to_checksum(None))
                        .ok_or_else(|| Failure::invalid_request("Valid recipient address is required for private transfer.", "pp exec recipient"))?;
                    let vk = prep.recipient_viewing_public_key.clone().ok_or_else(|| {
                        Failure::rejected("Recipient viewing public key missing from prepared plan.", "pp recipient viewing_key_unregistered")
                    })?;
                    (
                        Some(recip),
                        Some(random_bn254_scalar_hex()?),
                        Some(format!("0x{:x}", prep.amount_raw)),
                        Some(vk),
                        format!("0x{:x}", prep.fee_raw),
                        None,
                    )
                } else {
                    let payout = prep.plan.recipient.as_deref()
                        .and_then(|r| hex_address(r.trim()))
                        .map(|a| a.to_checksum(None))
                        .ok_or_else(|| Failure::invalid_request("Valid payout recipient address is required for withdrawal.", "pp exec recipient"))?;
                    (None, None, None, None, format!("0x{:x}", prep.amount_raw.saturating_add(prep.fee_raw)), Some(payout))
                };
                let tx_res = self.call_worker("prove_and_encode_transact", json!({
                    "circuitFiles": circuit_files_json(&files), "ownerAddress": owner_checksum,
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
                    "txHashHex": note.deposit_tx_hash.clone().unwrap_or_else(|| format!("0x{}", "11".repeat(32))),
                })).await?;
                if tx_res["localVerified"] != Value::Bool(true) {
                    return Err(Failure::rejected(format!("{circuit_name} Groth16 proof failed verification."), "pp transact proof_failed"));
                }
                let mut output_commitments = Vec::new();
                let pending_change_note = if change_raw > 0 {
                    let change_commitment = tx_res["changeCommitment"].as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| Failure::internal("pp transact missing change_commitment"))?
                        .to_owned();
                    let change_nullifier = tx_res["changeNullifier"].as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| Failure::internal("pp transact missing change_nullifier"))?
                        .to_owned();
                    let change_label = tx_res["changeLabel"].as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| note.label.clone());
                    let change_note = PrivacyPoolsNoteRecord {
                        commitment: change_commitment.clone(),
                        nullifier: change_nullifier,
                        label: change_label,
                        asset_symbol: prep.plan.asset_symbol.clone(),
                        pool_asset_address: prep.pool_asset_addr.clone(),
                        amount_raw: change_raw,
                        status: PrivacyPoolsNoteStatus::InFlight,
                        deposit_tx_hash: None,
                        created_at_unix: unix_now(),
                    };
                    self.state.note_secrets.insert(change_commitment.clone(), change_secret);
                    if let Some(lh) = self.state.note_label_hashes.get(&note.commitment).cloned() {
                        self.state.note_label_hashes.insert(change_commitment.clone(), lh);
                    }
                    if !self.state.notes.iter().any(|n| n.commitment == change_commitment) {
                        self.state.notes.push(change_note.clone());
                    }
                    output_commitments.push(change_commitment);
                    Some(change_note)
                } else {
                    None
                };
                let row_key = self.persist_preflight(
                    &exec_op_id,
                    &prep,
                    vec![note.nullifier.clone()],
                    output_commitments.clone(),
                    pending_change_note,
                    None,
                    None,
                    prep.fee_commitment_expires_at_unix,
                    Some(owner_checksum.clone()),
                )?;
                report(Progress::Step { step: Step::Sending });
                let endpoint = format!(
                    "{}/v1/relay/evm/{}/{}",
                    self.relayer_base_url.trim_end_matches('/'),
                    self.manifest.chain_id,
                    if prep.plan.kind == PrivacyPoolsOpKind::RelayedWithdraw { "withdrawal" } else { "transfer" }
                );
                let resp = self.broker_post_json(BrokerRole::PpRelayer, &exec_op_id, endpoint, &tx_res["relayPayload"]).await
                    .map_err(|_| Failure::new(Code::Network, "Relayer submission timed out or failed; recovery row saved in CSW2. Run Reconcile before retrying.", "pp relayer submit_ambiguous"))?;
                let hash = resp["txHash"].as_str().or_else(|| resp["hash"].as_str()).unwrap_or("").trim().to_owned();
                if !hash.starts_with("0x") || hash.len() != 66 {
                    return Err(Failure::network("pp relayer tx_hash"));
                }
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
                let out_status = match self.state.recovery_rows.get(&row_key).map(|r| r.status.as_str()) {
                    Some("confirmed_on_chain") => "confirmed_on_chain",
                    Some("reverted_on_chain") => "reverted_on_chain",
                    _ => "in_flight_submitted",
                };
                (hash, out_status.to_owned())
            }
        };

        self.evict_worker();
        Ok(PrivacyPoolsExecutedReply {
            op_id: exec_op_id.clone(),
            tx_hash,
            status,
            tor_circuit_scope: format!("pp-{exec_op_id}"),
            state: self.live_state(),
        })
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
        let (exec_op_id, owner_checksum, funding_addr) = (format!("exec-eph-{}", random_hex_tag()), main_owner_signer.address().to_checksum(None), funding_signer.address());
        let funding_checksum = funding_addr.to_checksum(None);
        let (router_mode, pool_amount_raw, max_underlying_in, value_wei, to_contract, display_amount) = match &route {
            AssetRoute::DirectPoolAsset { pool_asset_address, .. } => {
                if amount_units < min_pool_raw { return Err(Failure::rejected(format!("Minimum Privacy Pools deposit is {} {}.", format_units_decimal(min_pool_raw, pool_decimals), asset_symbol.to_uppercase()), "pp ephemeral min_amount")); }
                let is_eth = pool_asset_address.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee");
                (Value::Null, amount_units, None, if is_eth { amount_units } else { 0 }, self.manifest.entrypoint.to_owned(), format_units_decimal(amount_units, external_decimals))
            }
            AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_token_address, pp_router_address, native_mode, .. } => {
                let mut quote = self.call_worker("quote_yield_deposit", json!({ "rpcUrl": self.rpc_url, "shareTokenAddress": share_token_address, "ppRouterAddress": pp_router_address, "underlyingBudgetRaw": amount_units.to_string(), "opId": exec_op_id })).await?;
                let mut max_in_raw = quote["maxUnderlyingInRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(|| Failure::network("pp yield quote max_in"))?;
                if max_in_raw > amount_units {
                    quote = self.call_worker("quote_yield_deposit", json!({ "rpcUrl": self.rpc_url, "shareTokenAddress": share_token_address, "ppRouterAddress": pp_router_address, "underlyingBudgetRaw": (amount_units.saturating_mul(995) / 1000).to_string(), "opId": exec_op_id })).await?;
                    max_in_raw = quote["maxUnderlyingInRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(|| Failure::network("pp yield quote max_in"))?;
                }
                let shares_raw = quote["sharesRaw"].as_str().and_then(|s| s.parse::<u128>().ok()).ok_or_else(|| Failure::network("pp yield quote shares"))?;
                if shares_raw < min_pool_raw || max_in_raw > amount_units { return Err(Failure::rejected(format!("Minimum Privacy Pools deposit is {} {} shares (available {} {}).", format_units_decimal(min_pool_raw, pool_decimals), share_symbol, format_units_decimal(amount_units, external_decimals), external_symbol), "pp ephemeral min_amount")); }
                (if *native_mode { json!("native") } else { json!("erc20") }, shares_raw, Some(max_in_raw), if *native_mode { max_in_raw } else { 0 }, pp_router_address.clone(), format_units_decimal(max_in_raw, external_decimals))
            }
        };
        report(Progress::Step { step: Step::Proving });
        let (note_secret, deposit_secret) = (random_bn254_scalar_hex()?, random_bn254_scalar_hex()?);
        let dep = self.call_worker("prove_and_encode_deposit", json!({ "circuitFiles": circuit_files_json(&files), "ownerAddress": owner_checksum, "noteSecretHex": note_secret, "depositSecretHex": deposit_secret, "aspPublicKey": self.manifest.asp_x25519_public_key, "routerMode": router_mode, "maxUnderlyingIn": max_underlying_in.map(|v| v.to_string()), "witness": { "tokenId": pool_asset_addr, "value": format!("0x{:x}", pool_amount_raw), "context": "auto" }, "verifyOnChain": { "rpcUrl": self.rpc_url, "verifierAddress": self.manifest.deposit_verifier, "opId": exec_op_id } })).await?;
        if dep["localVerified"] != Value::Bool(true) || dep["onChainVerified"] != Value::Bool(true) { return Err(Failure::rejected("Deposit Groth16 proof failed verification.", "pp deposit proof_failed")); }
        let (commitment, nullifier, label, label_hash) = (dep["commitment"].as_str().unwrap_or_default().to_owned(), dep["nullifier"].as_str().unwrap_or_default().to_owned(), dep["label"].as_str().unwrap_or_default().to_owned(), dep["labelHash"].as_str().unwrap_or_default().to_owned());
        report(Progress::Step { step: Step::Sending });
        let (mut nonce, (max_fee, prio_fee), allow_mainnet) = (self.broker_nonce(&exec_op_id, funding_addr).await?, self.broker_fees(&exec_op_id).await?, self.allow_mainnet_signing());
        if let Some((erc20_addr, spender)) = erc20_approval_target(&route, self.manifest.entrypoint) {
            let needed = max_underlying_in.unwrap_or(pool_amount_raw);
            if self.broker_erc20_allowance(&exec_op_id, erc20_addr, funding_addr, spender).await? < U256::from(needed) {
                report(Progress::Step { step: Step::Confirming });
                self.broker_approve_and_confirm(&exec_op_id, erc20_addr, spender, needed, nonce, max_fee, prio_fee, allow_mainnet, funding_signer).await?;
                nonce = nonce.saturating_add(1);
                report(Progress::Step { step: Step::Sending });
            }
        }
        let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest { chain_id: self.manifest.chain_id, to: to_contract.clone(), calldata_hex: dep["calldata"].as_str().unwrap_or("").to_owned(), value_wei: value_wei.to_string(), nonce, gas_limit: 1_500_000, max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)), allow_mainnet_signing: allow_mainnet }, funding_signer)?;
        let in_flight_note = PrivacyPoolsNoteRecord { commitment: commitment.clone(), nullifier, label, asset_symbol: asset_symbol.to_uppercase(), pool_asset_address: pool_asset_addr.clone(), amount_raw: pool_amount_raw, status: PrivacyPoolsNoteStatus::InFlight, deposit_tx_hash: Some(signed.tx_hash.clone()), created_at_unix: unix_now() };
        self.state.note_secrets.insert(commitment.clone(), note_secret);
        if !label_hash.is_empty() { self.state.note_label_hashes.insert(commitment.clone(), label_hash); }
        if !self.state.notes.iter().any(|n| n.commitment == in_flight_note.commitment) { self.state.notes.push(in_flight_note.clone()); }
        let synth_prep = PreparedLiveOp { plan: PrivacyPoolsPreparedPlan { op_id: exec_op_id.clone(), chain_id: self.manifest.chain_id, kind: PrivacyPoolsOpKind::Deposit, asset_symbol: asset_symbol.to_uppercase(), route_label, amount_decimal: display_amount.clone(), recipient: None, processor_address: to_contract, fee_decimal: "0".into(), fee_symbol: "ETH".into(), expires_at_unix: unix_now() + 300, plan_sha256: format!("eph-{exec_op_id}"), privacy_impact_summary: "Ephemeral funding vault deposit into Privacy Pools v2 over Tor.".into(), tor_circuit_scope: format!("pp-{exec_op_id}"), requires_ragequit_ack: false }, route, pool_asset_addr, amount_raw: pool_amount_raw, fee_raw: 0, asp_root_at_prepare: self.state.last_verified_asp_root.clone(), selected_note: None, signed_fee_commitment: None, fee_commitment_expires_at_unix: None, recipient_viewing_public_key: None, max_underlying_in, min_underlying_out: None };
        let row_key = self.persist_preflight(&exec_op_id, &synth_prep, vec![], vec![commitment], Some(in_flight_note), Some(signed.tx_hash.clone()), Some(nonce), None, Some(funding_checksum))?;
        let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
        if hash != signed.tx_hash { if let Some(r) = self.state.recovery_rows.get_mut(&row_key) { r.tx_hash = Some(hash.clone()); } self.vault_store.save(&self.state)?; }
        report(Progress::Step { step: Step::Confirming });
        self.reconcile_after_broadcast(&exec_op_id, &row_key).await;
        self.vault_store.save(&self.state)?;
        self.evict_worker();
        let out_status = match self.state.recovery_rows.get(&row_key).map(|r| r.status.as_str()) { Some("deposit_asp_screening_pending") => "asp_screening_pending", Some("confirmed_on_chain") => "confirmed_on_chain", Some("deposit_reverted") => "deposit_reverted", _ => "in_flight_submitted" };
        Ok((hash, display_amount, out_status.to_owned()))
    }

    pub async fn reconcile(&mut self, op_id: Option<&str>, signer: &PrivateKeySigner) -> Result<PrivacyPoolsLiveState, Failure> {
        self.ensure_worker_unlocked(signer).await?;
        self.reconcile_rows_inner(op_id).await?;
        self.vault_store.save(&self.state)?;
        self.evict_worker();
        Ok(self.live_state())
    }

    fn resolve_live_note_for_execute(&self, prep: &PreparedLiveOp) -> Result<PrivacyPoolsNoteRecord, Failure> {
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
        if live.amount_raw != prep_note.amount_raw {
            return Err(Failure::rejected("Prepared note balance no longer matches local CSW2 vault.", "pp exec note_stale"));
        }
        let status_ok = match prep.plan.kind {
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                live.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
            }
            PrivacyPoolsOpKind::RagequitPublicExit => matches!(
                live.status,
                PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable
            ),
            PrivacyPoolsOpKind::Deposit => false,
        };
        if !status_ok {
            return Err(Failure::rejected(
                format!("Prepared note is no longer eligible for execution (current status: {:?}).", live.status),
                "pp exec note_status_stale",
            ));
        }
        if self.state.recovery_rows.values().any(|r| {
            matches!(r.status.as_str(), "in_flight" | "outcome_unknown")
                && r.input_nullifiers.iter().any(|nf| nf == &live.nullifier)
        }) {
            return Err(Failure::rejected(
                "Prepared note nullifier is already locked by an in-flight Privacy Pools operation.",
                "pp exec note_in_flight",
            ));
        }
        let now = unix_now();
        if self.prepared.values().any(|other| {
            other.plan.expires_at_unix > now
                && other.selected_note.as_ref().is_some_and(|n| n.nullifier == live.nullifier)
        }) {
            return Err(Failure::rejected(
                "Prepared note nullifier is already reserved by another active prepared plan.",
                "pp exec note_reserved",
            ));
        }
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
        self.apply_spend_reconcile_outcome(row_key, row, true, false)?;
        // Fetch real on-chain commitment timestamp for every confirmed change note.
        for comm in &row.output_commitments {
            let ts_op = format!("reconcile-ts-{}", random_hex_tag());
            if let Ok(ts) = self.fetch_commitment_timestamp(&ts_op, comm).await
                && ts >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS
            {
                self.state.note_created_timestamps.insert(comm.clone(), ts);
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
            let check = self.call_worker("check_nullifiers_spent", json!({
                "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
                "nullifiers": row.input_nullifiers, "opId": format!("reconcile-{}", random_hex_tag()),
            })).await?;
            let spent = check["anySpent"] == Value::Bool(true);
            let is_rq = row.kind == PrivacyPoolsOpKind::RagequitPublicExit;
            if spent {
                self.confirm_spent_row(&row_key, &row).await?;
                continue;
            }

            // Nullifier is NOT spent yet. Determine whether tx reverted, dropped/expired, or is still live!
            let revert_or_drop_status: Option<&'static str> = if let Some(txh) = row.tx_hash.as_deref() {
                let rec_op = format!("reconcile-tx-{}", random_hex_tag());
                match self.broker_tx_receipt(&rec_op, txh).await? {
                    Some(r) if r["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("0x1")) => {
                        continue;
                    }
                    Some(_) => Some("reverted_on_chain"),
                    None => {
                        if is_rq {
                            let nonce_consumed = if let (Some(tx_nonce), Some(signer_str)) = (row.tx_nonce, row.signer_address.as_deref())
                                && let Ok(addr) = signer_str.parse::<Address>()
                            {
                                self.broker_confirmed_nonce(&rec_op, addr).await.ok().is_some_and(|n| n > tx_nonce)
                            } else {
                                false
                            };
                            let vanished_after_grace = unix_now().saturating_sub(row.created_at_unix) >= DROPPED_TX_GRACE_SECS
                                && self.broker_tx_by_hash(&rec_op, txh).await.ok().flatten().is_none();
                            if nonce_consumed || vanished_after_grace {
                                // TOCTOU guard: our own tx may have mined between the receipt check and nonce check!
                                // Re-verify spentNullifiers AND receipt AFTER observing confirmed_nonce > tx_nonce.
                                let recheck_nf = self.call_worker("check_nullifiers_spent", json!({
                                    "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
                                    "nullifiers": row.input_nullifiers, "opId": format!("reconcile-recheck-{}", random_hex_tag()),
                                })).await?;
                                if recheck_nf["anySpent"] == Value::Bool(true) {
                                    self.confirm_spent_row(&row_key, &row).await?;
                                    continue;
                                }
                                match self.broker_tx_receipt(&format!("reconcile-recheck-{}", random_hex_tag()), txh).await? {
                                    Some(r) if r["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("0x1")) => continue,
                                    Some(_) => Some("reverted_on_chain"),
                                    None => Some("dropped_on_chain"),
                                }
                            } else {
                                continue;
                            }
                        } else {
                            let exp_at = row.fee_commitment_expires_at_unix
                                .unwrap_or(row.created_at_unix.saturating_add(DEFAULT_QUOTE_TTL_SECS));
                            let expired_past_grace = unix_now() > exp_at.saturating_add(RELAY_EXPIRY_GRACE_SECS);
                            let vanished = expired_past_grace
                                && self.broker_tx_by_hash(&rec_op, txh).await.ok().flatten().is_none();
                            if vanished {
                                Some("expired_not_spent")
                            } else {
                                continue;
                            }
                        }
                    }
                }
            } else {
                // Ambiguous relayer timeout (`tx_hash == None`): NEVER release input note or drop
                // pending change note until the relayer's signed fee commitment has expired + grace!
                let exp_at = row.fee_commitment_expires_at_unix
                    .unwrap_or(row.created_at_unix.saturating_add(DEFAULT_QUOTE_TTL_SECS));
                if unix_now() <= exp_at.saturating_add(RELAY_EXPIRY_GRACE_SECS) {
                    self.apply_spend_reconcile_outcome(&row_key, &row, false, false)?;
                    continue;
                }
                Some("expired_not_spent")
            };

            if let Some(final_status) = revert_or_drop_status {
                self.apply_spend_reconcile_outcome(&row_key, &row, false, true)?;
                if let Some(entry) = self.state.recovery_rows.get_mut(&row_key) {
                    entry.status = final_status.to_owned();
                }
            }
        }
        Ok(())
    }

    fn apply_spend_reconcile_outcome(
        &mut self,
        row_key: &str,
        row: &PrivacyPoolsRecoveryRow,
        spent: bool,
        receipt_reverted: bool,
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
                if let Some(entry) = self.state.recovery_rows.get_mut(row_key) {
                    entry.status = "outcome_unknown".to_owned();
                }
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
                self.state.notes.retain(|n| {
                    !(row.output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight)
                });
                for c in &row.output_commitments {
                    if !self.state.notes.iter().any(|n| &n.commitment == c) {
                        self.state.note_secrets.remove(c);
                        self.state.note_label_hashes.remove(c);
                    }
                }
            }
            if let Some(entry) = self.state.recovery_rows.get_mut(row_key) {
                entry.status = "reverted_on_chain".to_owned();
                entry.pending_output_note = None;
            }
            return Ok(());
        }

        let target_in_status = if is_rq { PrivacyPoolsNoteStatus::RagequitExited } else { PrivacyPoolsNoteStatus::Spent };
        for n in &mut self.state.notes {
            if row.input_nullifiers.contains(&n.nullifier) && n.status != target_in_status {
                n.status = transition_note_status(n.status, target_in_status)?;
            }
            if row.output_commitments.contains(&n.commitment) && n.status != PrivacyPoolsNoteStatus::AspApprovedSpendable {
                n.status = transition_note_status(n.status, PrivacyPoolsNoteStatus::AspApprovedSpendable)?;
                if n.deposit_tx_hash.is_none() { n.deposit_tx_hash = row.tx_hash.clone(); }
            }
        }
        if let Some(mut change_note) = row.pending_output_note.clone()
            && !self.state.notes.iter().any(|n| n.commitment == change_note.commitment)
        {
            if change_note.status != PrivacyPoolsNoteStatus::AspApprovedSpendable {
                change_note.status = transition_note_status(change_note.status, PrivacyPoolsNoteStatus::AspApprovedSpendable)?;
            }
            if change_note.deposit_tx_hash.is_none() { change_note.deposit_tx_hash = row.tx_hash.clone(); }
            self.state.notes.push(change_note);
        }
        if let Some(entry) = self.state.recovery_rows.get_mut(row_key) {
            entry.status = "confirmed_on_chain".to_owned();
            entry.pending_output_note = None;
        }
        Ok(())
    }

    async fn reconcile_deposit_row(&mut self, row_key: &str, row: &PrivacyPoolsRecoveryRow) -> Result<(), Failure> {
        let rec_op = format!("reconcile-dep-{}", random_hex_tag());
        if let Some(txh) = row.tx_hash.as_deref()
            && let Some(receipt) = self.broker_tx_receipt(&rec_op, txh).await?
        {
            if receipt["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("0x1")) {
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
                        self.state.note_created_timestamps.insert(comm.clone(), ts);
                    }
                    let approved = self.is_commitment_label_in_asp(comm, row.pending_output_note.as_ref().map(|n| n.label.as_str()));
                    if !approved { all_approved = false; }
                    let target_status = if approved { PrivacyPoolsNoteStatus::AspApprovedSpendable } else { PrivacyPoolsNoteStatus::AspScreeningPending };
                    for n in &mut self.state.notes {
                        if &n.commitment == comm && n.status == PrivacyPoolsNoteStatus::InFlight {
                            n.status = transition_note_status(n.status, target_status)?;
                            n.deposit_tx_hash = Some(txh.to_owned());
                        }
                    }
                    if let Some(mut pending) = row.pending_output_note.clone()
                        && &pending.commitment == comm
                        && !self.state.notes.iter().any(|n| n.commitment == pending.commitment)
                    {
                        pending.status = target_status;
                        pending.deposit_tx_hash = Some(txh.to_owned());
                        self.state.notes.push(pending);
                    }
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = if all_approved { "confirmed_on_chain" } else { "deposit_asp_screening_pending" }.to_owned();
                    e.pending_output_note = None;
                }
            } else {
                // Confirmed on-chain revert (status 0x0): safe to clean up InFlight note and its secret.
                self.state.notes.retain(|n| {
                    !(row.output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight)
                });
                for c in &row.output_commitments {
                    if !self.state.notes.iter().any(|n| &n.commitment == c) {
                        self.state.note_secrets.remove(c);
                        self.state.note_label_hashes.remove(c);
                    }
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = "deposit_reverted".to_owned();
                    e.pending_output_note = None;
                }
            }
            return Ok(());
        }

        // Receipt not available yet (or tx_hash missing from pre-fix vault).
        // Query PoolVault.commitments(commitment) on-chain AND check Poseidon labelHash in ASP!
        if let Some(mut pending) = row.pending_output_note.clone() {
            let on_chain_ts = self.fetch_commitment_timestamp(&rec_op, &pending.commitment).await.ok()
                .filter(|&t| t >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS);
            if let Some(ts) = on_chain_ts {
                self.state.note_created_timestamps.insert(pending.commitment.clone(), ts);
            }
            let in_asp = self.is_commitment_label_in_asp(&pending.commitment, Some(&pending.label));
            if in_asp || on_chain_ts.is_some() {
                let target_status = if in_asp { PrivacyPoolsNoteStatus::AspApprovedSpendable } else { PrivacyPoolsNoteStatus::AspScreeningPending };
                for n in &mut self.state.notes {
                    if n.commitment == pending.commitment && n.status != target_status {
                        n.status = transition_note_status(n.status, target_status)?;
                    }
                }
                pending.status = target_status;
                if !self.state.notes.iter().any(|n| n.commitment == pending.commitment) {
                    self.state.notes.push(pending);
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = if in_asp { "confirmed_on_chain" } else { "deposit_asp_screening_pending" }.to_owned();
                    e.pending_output_note = None;
                }
                return Ok(());
            }

            // Deposit not yet on-chain: only declare dropped if confirmed nonce proves this exact signed tx
            // can NEVER mine, OR tx vanished from mempool after DROPPED_TX_GRACE_SECS.
            // NEVER destroy note_secrets on an ambiguous timeout without proof of non-inclusion!
            let nonce_consumed = if let (Some(tx_nonce), Some(signer_str)) = (row.tx_nonce, row.signer_address.as_deref())
                && let Ok(addr) = signer_str.parse::<Address>()
            {
                self.broker_confirmed_nonce(&rec_op, addr).await.ok().is_some_and(|n| n > tx_nonce)
            } else {
                false
            };
            let vanished_after_grace = row.tx_hash.as_deref().is_some_and(|_| unix_now().saturating_sub(row.created_at_unix) >= DROPPED_TX_GRACE_SECS)
                && match row.tx_hash.as_deref() {
                    Some(txh) => self.broker_tx_by_hash(&rec_op, txh).await.ok().flatten().is_none(),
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
                if recheck_rcpt.is_some() {
                    return Box::pin(self.reconcile_deposit_row(row_key, row)).await;
                }
                let recheck_ts = self.fetch_commitment_timestamp(&recheck_op, &pending.commitment).await.ok()
                    .filter(|&t| t >= MIN_PLAUSIBLE_NOTE_TIMESTAMP_SECS);
                if recheck_ts.is_some() {
                    return Box::pin(self.reconcile_deposit_row(row_key, row)).await;
                }
                self.state.notes.retain(|n| {
                    !(row.output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight)
                });
                if nonce_consumed {
                    for c in &row.output_commitments {
                        if !self.state.notes.iter().any(|n| &n.commitment == c) {
                            self.state.note_secrets.remove(c);
                            self.state.note_label_hashes.remove(c);
                        }
                    }
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = "deposit_dropped".to_owned();
                    e.pending_output_note = None;
                }
            }
        }
        Ok(())
    }

    fn is_commitment_label_in_asp(&self, commitment: &str, _raw_label: Option<&str>) -> bool {
        let Some(lh) = self.state.note_label_hashes.get(commitment) else {
            return false;
        };
        let normalized_dec = lh.strip_prefix("0x").or_else(|| lh.strip_prefix("0X"))
            .and_then(|h| U256::from_str_radix(h, 16).ok())
            .map(|v| v.to_string());
        self.cached_asp_leaves.iter().any(|leaf| {
            leaf.eq_ignore_ascii_case(lh)
                || normalized_dec.as_deref().is_some_and(|d| leaf == d)
        })
    }

    async fn fetch_commitment_timestamp(&mut self, op_id: &str, commitment: &str) -> Result<u64, Failure> {
        let has_worker = { self.worker_slot.lock().await.worker.is_some() };
        if !has_worker {
            return Ok(0);
        }
        let res = self.call_worker("get_commitment_timestamps", json!({
            "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
            "commitments": [commitment], "opId": op_id,
        })).await?;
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

    #[allow(clippy::too_many_arguments)]
    async fn ensure_keystore_registered(
        &mut self, op_id: &str, signer: &PrivateKeySigner, nonce: &mut u64,
        max_fee: u128, prio_fee: u128, allow_mainnet: bool, report: &Report,
    ) -> Result<KeystoreCheckOutcome, Failure> {
        let ks = self.call_worker("check_keystore_registration", json!({
            "rpcUrl": self.rpc_url, "keystore": self.manifest.keystore,
            "ownerAddress": signer.address().to_checksum(None), "opId": op_id,
        })).await?;
        let keystore_leaf = ks["keystoreLeaf"].as_str().unwrap_or_default().to_owned();
        let (auth_reg, auth_match) = (ks["authPolicyRegistered"] == Value::Bool(true), ks["authPolicyMatchesLocal"] == Value::Bool(true));
        let (vk_reg, vk_match) = (ks["viewingKeyRegistered"] == Value::Bool(true), ks["viewingKeyMatchesLocal"] == Value::Bool(true));
        if auth_reg && !auth_match {
            return Err(Failure::rejected("This address already registered a different Privacy Pools v2 Keystore auth policy on-chain.", "pp keystore key_mismatch"));
        }
        let mut sent_tx = false;
        if !auth_reg {
            let cd = ks["setAuthPolicyCalldata"].as_str().filter(|s| s.starts_with("0x")).ok_or_else(|| Failure::internal("pp keystore setAuthPolicy calldata"))?;
            report(Progress::Step { step: Step::Confirming });
            self.broker_send_and_confirm_tx(op_id, self.manifest.keystore, cd, "0", *nonce, 500_000, max_fee, prio_fee, allow_mainnet, signer, "pp keystore set_auth_policy reverted").await?;
            *nonce = nonce.saturating_add(1);
            sent_tx = true;
            report(Progress::Step { step: Step::Sending });
        }
        if !vk_reg || !vk_match {
            let cd = ks["setViewingKeyCalldata"].as_str().filter(|s| s.starts_with("0x")).ok_or_else(|| Failure::internal("pp keystore setViewingKey calldata"))?;
            report(Progress::Step { step: Step::Confirming });
            self.broker_send_and_confirm_tx(op_id, self.manifest.keystore, cd, "0", *nonce, 150_000, max_fee, prio_fee, allow_mainnet, signer, "pp keystore set_viewing_key reverted").await?;
            *nonce = nonce.saturating_add(1);
            sent_tx = true;
            report(Progress::Step { step: Step::Sending });
        }
        self.state.keystore_registered = true;
        if let Some(vk) = ks["viewingPublicKey"].as_str().filter(|s| s.starts_with("0x")) {
            self.state.viewing_public_key = vk.to_owned();
        }
        Ok(KeystoreCheckOutcome { keystore_leaf, sent_tx })
    }

    async fn broker_rpc(&mut self, op_id: &str, method: &str, params: Value) -> Result<Value, Failure> {
        let resp = self.broker_post_json(BrokerRole::PpRpc, op_id, self.rpc_url.clone(), &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).await?;
        if let Some(err) = resp.get("error").filter(|e| !e.is_null()) {
            let detail = err["message"].as_str().unwrap_or("RPC error");
            return Err(Failure::new(Code::Network, format!("Privacy Pools RPC {method} error: {detail}"), "pp rpc error"));
        }
        Ok(resp["result"].clone())
    }

    async fn broker_nonce(&mut self, op_id: &str, addr: Address) -> Result<u64, Failure> {
        let res = self.broker_rpc(op_id, "eth_getTransactionCount", json!([format!("{addr:#x}"), "pending"])).await?;
        parse_hex_u64_strict(res.as_str()).ok_or_else(|| Failure::network("pp nonce"))
    }

    async fn broker_confirmed_nonce(&mut self, op_id: &str, addr: Address) -> Result<u64, Failure> {
        let res = self.broker_rpc(op_id, "eth_getTransactionCount", json!([format!("{addr:#x}"), "latest"])).await?;
        parse_hex_u64_strict(res.as_str()).ok_or_else(|| Failure::network("pp confirmed_nonce"))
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

    async fn broker_tx_receipt(&mut self, op_id: &str, tx_hash: &str) -> Result<Option<Value>, Failure> {
        let res = self.broker_rpc(op_id, "eth_getTransactionReceipt", json!([tx_hash])).await?;
        Ok((!res.is_null()).then_some(res))
    }

    async fn broker_tx_by_hash(&mut self, op_id: &str, tx_hash: &str) -> Result<Option<Value>, Failure> {
        let res = self.broker_rpc(op_id, "eth_getTransactionByHash", json!([tx_hash])).await?;
        Ok((!res.is_null()).then_some(res))
    }

    #[allow(clippy::too_many_arguments)]
    async fn broker_send_and_confirm_tx(
        &mut self, op_id: &str, to: &str, calldata_hex: &str, value_wei: &str, nonce: u64, gas_limit: u64,
        max_fee: u128, prio_fee: u128, allow_mainnet: bool, signer: &PrivateKeySigner, revert_place: &'static str,
    ) -> Result<String, Failure> {
        let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            chain_id: self.manifest.chain_id, to: to.to_owned(), calldata_hex: calldata_hex.to_owned(),
            value_wei: value_wei.to_owned(), nonce, gas_limit,
            max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
            allow_mainnet_signing: allow_mainnet,
        }, signer)?;
        let tx_hash = self.broadcast_raw_tx(op_id, &signed.raw_tx_hex).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            if let Some(r) = self.broker_tx_receipt(op_id, &tx_hash).await? {
                if r["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("0x1")) { return Ok(tx_hash); }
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
        let resp = self.broker_post_json(BrokerRole::PpRpc, op_id, self.rpc_url.clone(), &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_sendRawTransaction", "params": [raw_tx_hex] })).await?;
        if let Some(err) = resp.get("error").filter(|e| !e.is_null()) {
            let detail = err["message"].as_str().unwrap_or("broadcast rejected");
            return Err(Failure::new(Code::Network, format!("Privacy Pools RPC broadcast error: {detail}"), "pp rpc broadcast error"));
        }
        let hash = resp["result"].as_str().unwrap_or("").trim().to_owned();
        if !hash.starts_with("0x") || hash.len() != 66 { return Err(Failure::network("pp rpc tx_hash")); }
        Ok(hash)
    }

    async fn broker_post_json(&mut self, role: BrokerRole, op_id: &str, url: String, body: &Value) -> Result<Value, Failure> {
        let resp = self.broker.execute(&BrokerHttpRequest {
            role, op_id: op_id.to_owned(), method: "POST".to_owned(), url,
            headers: BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]),
            body_base64: Some(base64_encode(body.to_string().as_bytes())),
        }).await?;
        let bytes = base64_decode(&resp.body_base64).ok_or_else(|| Failure::internal("pp broker decode"))?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::network("pp broker json"))
    }

    async fn ensure_worker_unlocked(&mut self, signer: &PrivateKeySigner) -> Result<(), Failure> {
        let needs_unlock = {
            let mut guard = self.worker_slot.lock().await;
            if guard.worker.is_none() {
                let (node, script) = resolve_worker_paths().ok_or_else(|| Failure::rejected("Privacy Pools v2 runtime pack is not installed yet.", "pp worker missing"))?;
                let spawned = SandboxedPrivacyPoolsWorker::spawn(&node, &script, self.stderr_log.clone())?;
                guard.worker_pid.store(spawned.child_id(), Ordering::Release);
                guard.worker = Some(spawned);
                guard.unlocked = false;
            }
            guard.last_activity = Some(Instant::now());
            !guard.unlocked
        };
        if needs_unlock {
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
        let pin = pinned_circuit_artifacts(tier).iter().find(|p| p.circuit == circuit)?;
        let dir = self.artifact_cache.root_dir().join(tier.as_dir_name()).join(circuit);
        let (w, z, v) = (dir.join(format!("{circuit}.wasm")), dir.join(format!("{circuit}.zkey")), dir.join(format!("{circuit}.vkey.json")));
        let ok = |p: &Path, expected: &str| fs::read(p).ok().is_some_and(|b| hex::encode(Sha256::digest(&b)).eq_ignore_ascii_case(expected));
        (ok(&w, pin.wasm_sha256) && ok(&z, pin.proving_key_sha256) && ok(&v, pin.verification_key_sha256)).then(|| VerifiedCircuitFiles {
            circuit: circuit.to_owned(), ceremony_tier: tier, wasm_path: w, wasm_sha256: pin.wasm_sha256.to_owned(),
            proving_key_path: z, proving_key_sha256: pin.proving_key_sha256.to_owned(), verification_key_path: v, verification_key_sha256: pin.verification_key_sha256.to_owned(),
        })
    }

    fn symbol_for_pool_asset(&self, token_addr: &str) -> String {
        self.manifest.asset_routes.iter().find_map(|r| match r {
            AssetRoute::DirectPoolAsset { symbol, pool_asset_address, .. } if pool_asset_address.eq_ignore_ascii_case(token_addr) => Some(symbol.clone()),
            AssetRoute::YieldShareWrapped { external_symbol, share_token_address, .. } if share_token_address.eq_ignore_ascii_case(token_addr) => Some(external_symbol.clone()),
            _ => None,
        }).unwrap_or_else(|| "TOKEN".to_owned())
    }

    fn select_spendable_note(&self, pool_asset_addr: &str, min_raw: u128, requested_commitment: Option<&str>) -> Result<PrivacyPoolsNoteRecord, Failure> {
        let in_flight_nullifiers: BTreeSet<&str> = self.state.recovery_rows.values()
            .filter(|r| matches!(r.status.as_str(), "in_flight" | "outcome_unknown"))
            .flat_map(|r| r.input_nullifiers.iter().map(String::as_str))
            .collect();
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
        self.manifest.asset_routes.iter().find_map(|r| match r {
            AssetRoute::DirectPoolAsset { symbol, decimals, .. } if symbol.eq_ignore_ascii_case(sym) => Some(*decimals),
            AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_decimals, .. }
                if external_symbol.eq_ignore_ascii_case(sym) || share_symbol.eq_ignore_ascii_case(sym) =>
            {
                Some(*share_decimals)
            }
            _ => None,
        }).unwrap_or(18)
    }

    fn decimals_for_note(&self, note: &PrivacyPoolsNoteRecord) -> u8 {
        self.manifest.asset_routes.iter().find_map(|r| match r {
            AssetRoute::DirectPoolAsset { pool_asset_address, decimals, .. }
                if pool_asset_address.eq_ignore_ascii_case(&note.pool_asset_address) =>
            {
                Some(*decimals)
            }
            AssetRoute::YieldShareWrapped { share_token_address, share_decimals, .. }
                if share_token_address.eq_ignore_ascii_case(&note.pool_asset_address) =>
            {
                Some(*share_decimals)
            }
            _ => None,
        }).unwrap_or_else(|| self.decimals_for_asset(&note.asset_symbol))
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

fn sign_pp_secret_derivation(signer: &PrivateKeySigner) -> Result<(String, String, String), Failure> {
    let addr = signer.address().to_checksum(None);
    let address_hash = keccak256(signer.address().as_slice());
    let salt = keccak256(PINNED_APP_IDENTIFIER.as_bytes());
    let (mut dom, mut st, mut digest) = ([0u8; 160], [0u8; 96], [0u8; 66]);
    dom[0..32].copy_from_slice(keccak256(b"EIP712Domain(string name,string version,address verifyingContract,bytes32 salt)").as_slice());
    dom[32..64].copy_from_slice(keccak256(b"Standardized Secret Derivation").as_slice());
    dom[64..96].copy_from_slice(keccak256(b"1").as_slice()); dom[128..160].copy_from_slice(salt.as_slice());
    st[0..32].copy_from_slice(keccak256(b"SecretDerivation(string purpose,bytes32 addressHash)").as_slice());
    st[32..64].copy_from_slice(keccak256(PP_DERIVATION_PURPOSE.as_bytes()).as_slice()); st[64..96].copy_from_slice(address_hash.as_slice());
    digest[0] = 0x19; digest[1] = 0x01; digest[2..34].copy_from_slice(keccak256(dom).as_slice()); digest[34..66].copy_from_slice(keccak256(st).as_slice());
    let sig = signer.sign_hash_sync(&B256::from(keccak256(digest))).map_err(|_| Failure::internal("pp eip712"))?;
    Ok((format!("0x{}", hex::encode(sig.as_bytes())), addr, format!("0x{}", hex::encode(address_hash.as_slice()))))
}

fn erc20_approval_target(route: &AssetRoute, entrypoint: &str) -> Option<(Address, Address)> {
    match route {
        AssetRoute::DirectPoolAsset { pool_asset_address, .. } if !pool_asset_address.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee") => Some((pool_asset_address.parse().ok()?, entrypoint.parse().ok()?)),
        AssetRoute::YieldShareWrapped { external_token_address, pp_router_address, native_mode: false, .. } => Some((external_token_address.parse().ok()?, pp_router_address.parse().ok()?)),
        _ => None,
    }
}

fn circuit_files_json(f: &VerifiedCircuitFiles) -> Value {
    json!({ "wasmPath": f.wasm_path, "wasmSha256": f.wasm_sha256, "provingKeyPath": f.proving_key_path, "provingKeySha256": f.proving_key_sha256, "verificationKeyPath": f.verification_key_path, "verificationKeySha256": f.verification_key_sha256 })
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
    let t = raw.trim();
    let parsed = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).map_or_else(|| U256::from_str_radix(t, 10), |h| U256::from_str_radix(h, 16))
        .map_err(|_| Failure::rejected("Invalid BN254 Poseidon note label.", "pp label parse"))?;
    let modulus = U256::from_str_radix(BN254_FR_MODULUS_HEX, 16).expect("valid BN254 Fr modulus");
    if parsed.is_zero() { return Err(Failure::rejected("BN254 Poseidon note label cannot be zero.", "pp label zero")); }
    if parsed >= modulus {
        return Err(Failure::rejected("BN254 Poseidon note label exceeds scalar field modulus Fr.", "pp label noncanonical"));
    }
    Ok(format!("0x{parsed:x}"))
}

fn parse_hex_u64_strict(raw: Option<&str>) -> Option<u64> { u64::from_str_radix(raw?.trim().strip_prefix("0x")?, 16).ok() }
fn parse_hex_u128(raw: Option<&str>) -> Option<u128> { u128::from_str_radix(raw?.trim().strip_prefix("0x")?, 16).ok() }
fn random_bn254_scalar_hex() -> Result<String, Failure> { let mut b = [0u8; 32]; SysRng.try_fill_bytes(&mut b).map_err(|_| Failure::internal("pp rng"))?; b[0] &= 0x1f; Ok(format!("0x{}", hex::encode(b))) }
fn random_hex_tag() -> String { let mut b = [0u8; 6]; let _ = SysRng.try_fill_bytes(&mut b); hex::encode(b) }
fn short_prefix(s: &str) -> String { if s.len() > 14 { format!("{}…{}", &s[..6], &s[s.len() - 6..]) } else { s.to_owned() } }
fn has_https_proxy() -> bool { std::env::var("HTTPS_PROXY").is_ok_and(|v| !v.trim().is_empty()) }
fn unix_now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bn254_label_parses_full_254_bit_poseidon_values_and_rejects_noncanonical_fr() {
        let max_valid = "21888242871839275222246405745257275088548364400416034343698204186575808495616"; // Fr - 1
        let hex = parse_bn254_label_hex(max_valid).unwrap();
        assert_eq!(hex, "0x30644e72e131a029b85045b68181585d2833e84879b9709143e1f593f0000000");
        assert_eq!(parse_bn254_label_hex(&hex).unwrap(), hex);
        assert_eq!(parse_bn254_label_hex("0").unwrap_err().place, "pp label zero");
        assert_eq!(parse_bn254_label_hex("not-a-number").unwrap_err().place, "pp label parse");
        assert_eq!(
            parse_bn254_label_hex("21888242871839275222246405745257275088548364400416034343698204186575808495617").unwrap_err().place,
            "pp label noncanonical"
        );
        assert_eq!(parse_bn254_label_hex(&format!("0x{BN254_FR_MODULUS_HEX}")).unwrap_err().place, "pp label noncanonical");
        assert_eq!(parse_bn254_label_hex("0x30644e72e131a029b85045b68181585d2833e84879b9709143e1f593f0000002").unwrap_err().place, "pp label noncanonical");
    }

    #[test]
    fn hash_plan_binds_recipient_vk_commitment_and_yield_route() {
        let base = hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("0xvk1"), Some("comm1"), false);
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xBob"), Some("0xvk1"), Some("comm1"), false));
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("0xvk2"), Some("comm1"), false));
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("0xvk1"), Some("comm2"), false));
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("0xvk1"), Some("comm1"), true));
    }

    #[tokio::test]
    async fn execute_rejects_wrong_chain_and_preserves_in_flight_change_across_restart() {
        let dir = std::env::temp_dir().join(format!("pp-lifecycle-{}", random_hex_tag()));
        let secret = [0x55u8; 32];
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &secret).unwrap().unwrap();
        let signer = PrivateKeySigner::random();
        let rpc = QuorumRpc::new(&["http://127.0.0.1:1".parse().unwrap()]).unwrap();
        let noop: Report = Arc::new(|_| {});

        // Wrong chain in prepared plan MUST fail closed before proving/broadcast.
        let bad_plan = PrivacyPoolsPreparedPlan {
            op_id: "op-wrong-chain".into(), chain_id: 1, kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".into(), route_label: "USDC".into(), amount_decimal: "1".into(),
            recipient: Some("0x1111111111111111111111111111111111111111".into()),
            processor_address: sess.manifest.privacy_pool_relay.to_owned(), fee_decimal: "0.01".into(),
            fee_symbol: "USDC".into(), expires_at_unix: unix_now() + 300, plan_sha256: "a".repeat(64),
            privacy_impact_summary: String::new(), tor_circuit_scope: "pp-test".into(), requires_ragequit_ack: false,
        };
        let route = sess.manifest.asset_routes[0].clone();
        sess.prepared.insert("op-wrong-chain".into(), PreparedLiveOp {
            plan: bad_plan, route, pool_asset_addr: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913".into(),
            amount_raw: 1_000_000, fee_raw: 10_000, asp_root_at_prepare: "123".into(),
            selected_note: None, signed_fee_commitment: None, fee_commitment_expires_at_unix: None,
            recipient_viewing_public_key: None, max_underlying_in: None, min_underlying_out: None,
        });
        let err = sess.execute(&PrivacyPoolsExecuteRequest {
            op_id: "op-wrong-chain".into(), plan_sha256: "a".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false,
        }, &signer, &rpc, &noop).await.unwrap_err();
        assert_eq!(err.place, "pp exec chain_mismatch");

        // Persist deposit + spend-with-change recovery row to CSW2, restart session, verify change note survives.
        let change_note = PrivacyPoolsNoteRecord {
            commitment: "77777777777777777777".into(), nullifier: "88888888888888888888".into(),
            label: "123456789".into(), asset_symbol: "USDC".into(),
            pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(),
            amount_raw: 25_000_000_000_000_000_000, status: PrivacyPoolsNoteStatus::InFlight,
            deposit_tx_hash: Some(format!("0x{}", "ab".repeat(32))), created_at_unix: unix_now(),
        };
        sess.state.notes.push(change_note.clone());
        sess.state.note_secrets.insert(change_note.commitment.clone(), format!("0x{}", "cd".repeat(32)));
        sess.state.recovery_rows.insert("spend-row".into(), PrivacyPoolsRecoveryRow {
            op_id: "exec-spend-1".into(), kind: PrivacyPoolsOpKind::RelayedWithdraw, chain_id: 8453,
            processor_address: sess.manifest.privacy_pool_relay.to_owned(), plan_sha256: "b".repeat(64),
            asp_root: "root1".into(), input_nullifiers: vec!["5555555".into()],
            output_commitments: vec![change_note.commitment.clone()], status: "in_flight".into(),
            tx_hash: change_note.deposit_tx_hash.clone(), created_at_unix: unix_now(),
            pre_flight_note_statuses: BTreeMap::from([("5555555".into(), PrivacyPoolsNoteStatus::AspApprovedSpendable)]),
            pending_output_note: Some(change_note.clone()),
            tx_nonce: None, fee_commitment_expires_at_unix: Some(unix_now() + 180), signer_address: None,
        });
        sess.vault_store.save(&sess.state).unwrap();
        drop(sess);

        let reopened = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &secret).unwrap().unwrap();
        assert_eq!(reopened.state.notes.len(), 1);
        assert_eq!(reopened.state.notes[0].status, PrivacyPoolsNoteStatus::InFlight);
        assert_eq!(reopened.live_state().notes[0].amount_decimal, "25", "ppUSDC yield shares must format with 18 decimals");
        assert!(reopened.state.note_secrets.contains_key(&change_note.commitment));
        assert_eq!(reopened.state.recovery_rows["spend-row"].status, "in_flight");
        assert!(CORE_CIRCUITS.contains(&"transact_1x2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reconcile_recovers_deposit_via_hashed_asp_label_and_never_purges_ambiguous_secret() {
        let dir = std::env::temp_dir().join(format!("pp-rec-dep-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &[0x42u8; 32]).unwrap().unwrap();
        let label = "21888242871839275222246405745257275088548364400416034343698204186575808495610".to_owned();
        let label_hash = "0x11223344556677889900aabbccddeeff0011223344556677889900aabbccddeeff".to_owned();
        let pending = PrivacyPoolsNoteRecord {
            commitment: "999999999999999999999999999999999999999999999".to_owned(), nullifier: "12345".to_owned(), label: label.clone(),
            asset_symbol: "USDC".to_owned(), pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".to_owned(),
            amount_raw: 50_000_000_000_000_000_000, status: PrivacyPoolsNoteStatus::AspScreeningPending, deposit_tx_hash: None, created_at_unix: unix_now(),
        };
        sess.state.note_label_hashes.insert(pending.commitment.clone(), label_hash.clone());
        sess.state.recovery_rows.insert("dep-row".to_owned(), PrivacyPoolsRecoveryRow {
            op_id: "exec-dep-1".to_owned(), kind: PrivacyPoolsOpKind::Deposit, chain_id: 8453, processor_address: "0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3".to_owned(),
            plan_sha256: "abc".to_owned(), asp_root: "root".to_owned(), input_nullifiers: vec![], output_commitments: vec![pending.commitment.clone()],
            status: "in_flight".to_owned(), tx_hash: None, created_at_unix: unix_now(), pre_flight_note_statuses: BTreeMap::new(), pending_output_note: Some(pending.clone()),
            tx_nonce: None, fee_commitment_expires_at_unix: None, signer_address: None,
        });
        // Raw label MUST NOT match; only Poseidon label_hash matches!
        sess.cached_asp_leaves = vec![parse_bn254_label_hex(&label).unwrap()];
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.recovery_rows["dep-row"].status, "in_flight", "raw unhashed label must never flip ASP approval");

        sess.cached_asp_leaves = vec![label_hash];
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.notes.len(), 1);
        assert_eq!(sess.state.notes[0].commitment, pending.commitment);
        assert_eq!(sess.state.notes[0].status, PrivacyPoolsNoteStatus::AspApprovedSpendable);
        assert_eq!(sess.state.recovery_rows["dep-row"].status, "confirmed_on_chain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn execute_keeps_prepared_plan_when_ragequit_ack_missing_and_preserves_secret_without_tx_hash() {
        let dir = std::env::temp_dir().join(format!("pp-ack-stale-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &[0x33u8; 32]).unwrap().unwrap();
        let signer = PrivateKeySigner::random();
        let rpc = QuorumRpc::new(&["http://127.0.0.1:1".parse().unwrap()]).unwrap();
        let noop: Report = Arc::new(|_| {});

        let rq_plan = PrivacyPoolsPreparedPlan {
            op_id: "op-rq-1".into(), chain_id: 8453, kind: PrivacyPoolsOpKind::RagequitPublicExit,
            asset_symbol: "USDC".into(), route_label: "USDC".into(), amount_decimal: "1".into(), recipient: None,
            processor_address: sess.manifest.entrypoint.to_owned(), fee_decimal: "0".into(), fee_symbol: "ETH".into(),
            expires_at_unix: unix_now() + 300, plan_sha256: "c".repeat(64), privacy_impact_summary: String::new(),
            tor_circuit_scope: "pp-test".into(), requires_ragequit_ack: true,
        };
        sess.prepared.insert("op-rq-1".into(), PreparedLiveOp {
            plan: rq_plan, route: sess.manifest.asset_routes[0].clone(), pool_asset_addr: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913".into(),
            amount_raw: 1_000_000, fee_raw: 0, asp_root_at_prepare: "123".into(), selected_note: None, signed_fee_commitment: None,
            fee_commitment_expires_at_unix: None, recipient_viewing_public_key: None,
            max_underlying_in: None, min_underlying_out: None,
        });
        let err = sess.execute(&PrivacyPoolsExecuteRequest {
            op_id: "op-rq-1".into(), plan_sha256: "c".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false,
        }, &signer, &rpc, &noop).await.unwrap_err();
        assert_eq!(err.place, "pp ragequit ack_required");
        assert!(sess.prepared.contains_key("op-rq-1"), "failed ack check must not destructively consume prepared plan");

        // Ambiguous deposit with tx_hash = None (e.g., broadcast reply dropped) MUST NOT destroy note_secrets on timer!
        let orphan_note = PrivacyPoolsNoteRecord {
            commitment: "44444444444444444444".into(), nullifier: "55555555555555555555".into(), label: "777777".into(),
            asset_symbol: "USDC".into(), pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(),
            amount_raw: 10_000_000_000_000_000_000, status: PrivacyPoolsNoteStatus::InFlight, deposit_tx_hash: None, created_at_unix: unix_now() - 1200,
        };
        sess.state.notes.push(orphan_note.clone());
        sess.state.note_secrets.insert(orphan_note.commitment.clone(), format!("0x{}", "11".repeat(32)));
        sess.state.recovery_rows.insert("stale-dep".into(), PrivacyPoolsRecoveryRow {
            op_id: "exec-stale".into(), kind: PrivacyPoolsOpKind::Deposit, chain_id: 8453,
            processor_address: sess.manifest.entrypoint.to_owned(), plan_sha256: "d".repeat(64), asp_root: "root".into(),
            input_nullifiers: vec![], output_commitments: vec![orphan_note.commitment.clone()], status: "in_flight".into(),
            tx_hash: None, created_at_unix: unix_now() - 1200, pre_flight_note_statuses: BTreeMap::new(), pending_output_note: Some(orphan_note),
            tx_nonce: None, fee_commitment_expires_at_unix: None, signer_address: None,
        });
        // Ambiguous deposit without proof of nonce consumption MUST NEVER delete deposit secrets.
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.recovery_rows["stale-dep"].status, "in_flight", "ambiguous deposit without nonce consumption must stay in_flight");
        assert_eq!(sess.state.notes.len(), 1, "post-restart reconcile must preserve deposit note");
        assert!(sess.state.note_secrets.contains_key("44444444444444444444"), "note_secrets MUST NEVER be purged on ambiguous timeout");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn note_selection_honors_explicit_commitment_and_prefers_smallest_sufficient_note() {
        let dir = std::env::temp_dir().join(format!("pp-select-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &[0x77u8; 32]).unwrap().unwrap();
        let eth = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
        for (c, amt) in [("big", 500u128), ("small", 120u128), ("tiny", 40u128)] {
            sess.state.notes.push(PrivacyPoolsNoteRecord {
                commitment: c.into(), nullifier: format!("nf-{c}"), label: "99".into(), asset_symbol: "ETH".into(),
                pool_asset_address: eth.into(), amount_raw: amt, status: PrivacyPoolsNoteStatus::AspApprovedSpendable,
                deposit_tx_hash: None, created_at_unix: unix_now(),
            });
            sess.state.note_secrets.insert(c.into(), format!("0x{}", "11".repeat(32)));
        }
        sess.state.keystore_registered = true;
        sess.state.viewing_public_key = format!("0x{}", "aa".repeat(32));
        assert_eq!(sess.select_spendable_note(eth, 100, None).unwrap().commitment, "small");
        assert_eq!(sess.select_spendable_note(eth, 100, Some("big")).unwrap().commitment, "big");
        assert_eq!(sess.select_spendable_note(eth, 100, Some("tiny")).unwrap_err().place, "pp note unavailable");
        let view = sess.live_state();
        assert!(view.keystore_registered);
        assert_eq!(view.viewing_public_key.as_deref(), Some(format!("0x{}", "aa".repeat(32)).as_str()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ambiguous_relayer_timeout_preserves_change_note_and_stale_prepared_op_cannot_double_spend() {
        use PrivacyPoolsNoteStatus::*;
        assert!(transition_note_status(AspApprovedSpendable, InFlight).is_ok());
        assert!(transition_note_status(InFlight, Spent).is_ok());
        assert_eq!(transition_note_status(Spent, AspApprovedSpendable).unwrap_err().place, "pp note invalid_transition");
        assert_eq!(transition_note_status(RagequitExited, InFlight).unwrap_err().place, "pp note invalid_transition");
        assert_eq!(transition_note_status(AspScreeningPending, Spent).unwrap_err().place, "pp note invalid_transition");

        let dir = std::env::temp_dir().join(format!("pp-p0-reconcile-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &[0x77u8; 32]).unwrap().unwrap();
        let input_note = PrivacyPoolsNoteRecord {
            commitment: "11111".into(), nullifier: "nf-in-1".into(), label: "101".into(),
            asset_symbol: "USDC".into(), pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(),
            amount_raw: 100_000_000, status: InFlight, deposit_tx_hash: Some(format!("0x{}", "11".repeat(32))), created_at_unix: unix_now(),
        };
        let change_note = PrivacyPoolsNoteRecord {
            commitment: "22222".into(), nullifier: "nf-chg-1".into(), label: "101".into(),
            asset_symbol: "USDC".into(), pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(),
            amount_raw: 40_000_000, status: InFlight, deposit_tx_hash: None, created_at_unix: unix_now(),
        };
        sess.state.notes.push(input_note.clone());
        sess.state.notes.push(change_note.clone());
        sess.state.note_secrets.insert(change_note.commitment.clone(), format!("0x{}", "cc".repeat(32)));
        let row = PrivacyPoolsRecoveryRow {
            op_id: "exec-ambig-1".into(), kind: PrivacyPoolsOpKind::RelayedWithdraw, chain_id: 8453,
            processor_address: sess.manifest.privacy_pool_relay.to_owned(), plan_sha256: "e".repeat(64),
            asp_root: "root1".into(), input_nullifiers: vec![input_note.nullifier.clone()],
            output_commitments: vec![change_note.commitment.clone()], status: "in_flight".into(),
            tx_hash: None, created_at_unix: unix_now(),
            pre_flight_note_statuses: BTreeMap::from([(input_note.nullifier.clone(), AspApprovedSpendable)]),
            pending_output_note: Some(change_note.clone()),
            tx_nonce: None, fee_commitment_expires_at_unix: None, signer_address: None,
        };
        sess.state.recovery_rows.insert("ambig-row".into(), row.clone());

        // Ambiguous timeout (tx_hash == None, !spent, !receipt_reverted): MUST keep locked & preserve change note/secret.
        sess.apply_spend_reconcile_outcome("ambig-row", &row, false, false).unwrap();
        assert_eq!(sess.state.recovery_rows["ambig-row"].status, "outcome_unknown");
        assert!(sess.state.recovery_rows["ambig-row"].pending_output_note.is_some());
        assert_eq!(sess.state.notes[0].status, InFlight);
        assert_eq!(sess.state.notes[1].status, InFlight);
        assert!(sess.state.note_secrets.contains_key(&change_note.commitment));
        assert_eq!(sess.live_state().in_flight_ops.len(), 1);

        // If the delayed relayer tx later mines (spent == true), change note becomes spendable & input becomes Spent.
        let updated_row = sess.state.recovery_rows["ambig-row"].clone();
        sess.apply_spend_reconcile_outcome("ambig-row", &updated_row, true, false).unwrap();
        assert_eq!(sess.state.recovery_rows["ambig-row"].status, "confirmed_on_chain");
        assert_eq!(sess.state.notes[0].status, Spent);
        assert_eq!(sess.state.notes[1].status, AspApprovedSpendable);
        assert!(sess.state.note_secrets.contains_key(&change_note.commitment));

        // Stale PreparedLiveOp referencing the now-Spent note MUST fail closed inside execute().
        let mut stale_clone = input_note.clone();
        stale_clone.status = AspApprovedSpendable;
        let stale_plan = PrivacyPoolsPreparedPlan {
            op_id: "op-stale-1".into(), chain_id: 8453, kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".into(), route_label: "USDC".into(), amount_decimal: "50".into(),
            recipient: Some("0x1111111111111111111111111111111111111111".into()),
            processor_address: sess.manifest.privacy_pool_relay.to_owned(), fee_decimal: "0.01".into(),
            fee_symbol: "USDC".into(), expires_at_unix: unix_now() + 300, plan_sha256: "f".repeat(64),
            privacy_impact_summary: String::new(), tor_circuit_scope: "pp-test".into(), requires_ragequit_ack: false,
        };
        sess.prepared.insert("op-stale-1".into(), PreparedLiveOp {
            plan: stale_plan, route: sess.manifest.asset_routes[0].clone(),
            pool_asset_addr: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(),
            amount_raw: 50_000_000, fee_raw: 10_000, asp_root_at_prepare: "root1".into(),
            selected_note: Some(stale_clone), signed_fee_commitment: None,
            fee_commitment_expires_at_unix: None, recipient_viewing_public_key: None,
            max_underlying_in: None, min_underlying_out: None,
        });
        let signer = PrivateKeySigner::random();
        let rpc = QuorumRpc::new(&["http://127.0.0.1:1".parse().unwrap()]).unwrap();
        let noop: Report = Arc::new(|_| {});
        let err = sess.execute(&PrivacyPoolsExecuteRequest {
            op_id: "op-stale-1".into(), plan_sha256: "f".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false,
        }, &signer, &rpc, &noop).await.unwrap_err();
        assert_eq!(err.place, "pp exec note_status_stale");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn deposit_from_funding_signer_fails_closed_on_collision_and_missing_prewarm() {
        let dir = std::env::temp_dir().join(format!("cloak-pp-eph-{}", random_hex_tag()));
        fs::create_dir_all(&dir).unwrap();
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &[8u8; 32]).unwrap().unwrap();
        let main_signer = PrivateKeySigner::random();
        let eph_signer = PrivateKeySigner::random();
        let noop: Report = Arc::new(|_| {});
        let e1 = sess.deposit_from_funding_signer("ETH", 1_000_000_000_000_000, &main_signer, &main_signer, &noop).await.unwrap_err();
        assert_eq!(e1.place, "pp ephemeral collision");
        let e2 = sess.deposit_from_funding_signer("ETH", 0, &main_signer, &eph_signer, &noop).await.unwrap_err();
        assert_eq!(e2.place, "pp ephemeral zero_amount");
        let e3 = sess.deposit_from_funding_signer("ETH", 1_000_000_000_000_000, &main_signer, &eph_signer, &noop).await.unwrap_err();
        assert_eq!(e3.place, "pp ephemeral prewarm_required");
        let _ = fs::remove_dir_all(&dir);
    }
}
