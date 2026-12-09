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
    plan: PrivacyPoolsPreparedPlan, route: AssetRoute, pool_asset_addr: String, amount_raw: u128, fee_raw: u128, asp_root_at_prepare: String,
    selected_note: Option<PrivacyPoolsNoteRecord>, signed_fee_commitment: Option<Value>, max_underlying_in: Option<u128>, min_underlying_out: Option<u128>,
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
    manifest: PrivacyPoolsChainManifest, rpc_url: String, artifact_cache: VerifiedArtifactCache, vault_store: PrivacyPoolsVaultStore,
    state: PrivacyPoolsVaultState, broker: PrivacyPoolsBroker, stderr_log: PathBuf, worker_slot: Arc<tokio::sync::Mutex<WorkerSlot>>,
    worker_pid: Arc<AtomicU32>,
    reaper_abort: Option<tokio::task::AbortHandle>, prepared: BTreeMap<String, PreparedLiveOp>,
    trees_synced: bool,
    cached_asp_leaves: Vec<String>, cached_state_leaves: Vec<String>, cached_keystore_leaves: Vec<String>,
    cached_pool_stats: Option<PoolStatsSnapshot>,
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
    if let Some(script) = find_script(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../privacy-pools-worker"))
        && let Some(node) = find_node(None)
    {
        return Some((node, script));
    }
    if let Some(script) = find_script(Path::new("wallet/privacy-pools-worker"))
        && let Some(node) = find_node(None)
    {
        return Some((node, script));
    }
    None
}

pub fn unsupported_chain_state(chain_id: u64, chain_name: &str) -> PrivacyPoolsLiveState {
    PrivacyPoolsLiveState {
        supported_on_chain: false,
        chain_id,
        chain_name: chain_name.to_owned(),
        worker_available: resolve_worker_paths().is_some(),
        worker_hint: "Switch to Base, Ethereum, or Sepolia to use Privacy Pools v2.".to_owned(),
        artifacts_ready: false,
        cached_circuits: Vec::new(),
        missing_circuits: CORE_CIRCUITS.iter().map(|s| (*s).to_owned()).collect(),
        synced_block: 0,
        last_verified_asp_root: String::new(),
        verifier_codehash_verified: false,
        relayer_processor_verified: false,
        per_tx_tor_isolated: has_https_proxy(),
        routes: Vec::new(),
        notes: Vec::new(),
        in_flight_ops: Vec::new(),
        spendable_by_asset: BTreeMap::new(),
        pending_by_asset: BTreeMap::new(),
        asp_leaf_count: 0,
        pool_stats: None,
    }
}

impl PrivacyPoolsLiveSession {
    pub fn open_if_supported(
        chain_id: u64,
        rpc_url: String,
        state_dir: &Path,
        vault_secret: &[u8; 32],
    ) -> Result<Option<Self>, Failure> {
        let Some(manifest) = frozen_chain_manifests().into_iter().find(|m| m.chain_id == chain_id) else {
            return Ok(None);
        };
        let mut policy = BrokerPolicy::new(Duration::from_secs(45));
        policy.allow_url(BrokerRole::PpRpc, &rpc_url)?;
        policy.allow_url(BrokerRole::PpAsp, manifest.asp_base_url)?;
        policy.allow_url(BrokerRole::PpRelayer, manifest.relayer_base_url)?;
        policy.allow_url(BrokerRole::PpArtifact, PINATA_IPFS_GATEWAY)?;
        let artifact_cache = VerifiedArtifactCache::new(
            state_dir.join("pp-artifacts"),
            vec![PINATA_IPFS_GATEWAY.to_owned()],
        )?;
        let vault_store = PrivacyPoolsVaultStore::new(state_dir, chain_id, vault_secret)?;
        let mut state = vault_store.load()?.unwrap_or_default();
        if state.chain_id == 0 { state.chain_id = chain_id; }
        let worker_pid = Arc::new(AtomicU32::new(0));
        Ok(Some(Self {
            manifest,
            rpc_url,
            artifact_cache,
            vault_store,
            state,
            broker: PrivacyPoolsBroker::new(policy),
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
            trees_synced: false,
            cached_asp_leaves: Vec::new(),
            cached_state_leaves: Vec::new(),
            cached_keystore_leaves: Vec::new(),
            cached_pool_stats: None,
        }))
    }

    pub fn manifest(&self) -> &PrivacyPoolsChainManifest { &self.manifest }
    pub fn asp_leaf_count(&self) -> u64 { self.state.last_asp_leaf_count }
    pub fn notes_records(&self) -> &[PrivacyPoolsNoteRecord] { &self.state.notes }
    pub fn set_cached_pool_stats(&mut self, stats: PoolStatsSnapshot) { self.cached_pool_stats = Some(stats); }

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
            let dec = self.decimals_for_asset(&n.asset_symbol);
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
            supported_on_chain: true,
            chain_id: self.manifest.chain_id,
            chain_name: self.manifest.name.to_owned(),
            worker_available,
            worker_hint,
            artifacts_ready: missing.is_empty(),
            cached_circuits: cached,
            missing_circuits: missing,
            synced_block: self.state.last_synced_block,
            last_verified_asp_root: self.state.last_verified_asp_root.clone(),
            verifier_codehash_verified: self.state.verifier_codehash_verified,
            relayer_processor_verified: self.state.relayer_processor_verified,
            per_tx_tor_isolated: has_https_proxy(),
            routes: self.manifest.asset_routes.clone(),
            notes,
            in_flight_ops,
            spendable_by_asset: spendable_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            pending_by_asset: pending_raw.into_iter().map(|(k, (v, d))| (k, format_units_decimal(v, d))).collect(),
            asp_leaf_count: self.state.last_asp_leaf_count,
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
            "relayerBaseUrl": self.manifest.relayer_base_url, "chainId": self.manifest.chain_id,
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
        let synced_block = if fin["status"] == "finalized" {
            parse_hex_u64(fin["blockNumber"].as_str())
        } else {
            let lat = self.call_worker("broker_rpc_block_number", json!({ "rpcUrl": self.rpc_url, "opId": op_id })).await?;
            parse_hex_u64(lat["blockNumber"].as_str())
        };

        let tracked: Vec<String> = self.state.notes.iter()
            .filter(|n| n.status == PrivacyPoolsNoteStatus::AspScreeningPending)
            .map(|n| n.label.clone()).collect();
        let asp = self.call_worker("sync_bulk_asp", json!({
            "aspBaseUrl": self.manifest.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "entrypoint": self.manifest.entrypoint, "aspRegistry": self.manifest.asp_registry,
            "trackedLabels": tracked, "includeLeaves": true, "opId": op_id,
        })).await?;
        if asp["rootMatchesOnChain"] != Value::Bool(true) {
            return Err(Failure::rejected("ASP association-set leaves failed Poseidon LeanIMT verification against ASPRegistry.latestASPRoot().", "pp asp root_mismatch"));
        }
        self.cached_asp_leaves = asp["leavesHex"].as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let leaf_count = asp["leafCount"].as_u64().unwrap_or(self.cached_asp_leaves.len() as u64);
        if leaf_count > 0 { self.state.last_asp_leaf_count = leaf_count; }
        let trees = self.call_worker("sync_merkle_trees", json!({
            "aspBaseUrl": self.manifest.asp_base_url, "rpcUrl": self.rpc_url, "chainId": self.manifest.chain_id,
            "poolVault": self.manifest.pool_vault, "keystore": self.manifest.keystore,
            "fromBlock": self.manifest.from_block, "toBlock": synced_block, "opId": op_id,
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
        self.trees_synced = true;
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
        self.state.last_synced_block = synced_block;
        self.state.last_verified_asp_root = asp["onChainRoot"].as_str().unwrap_or_default().to_owned();
        self.reconcile_rows_inner(None).await?;
        self.vault_store.save(&self.state)?;
        Ok(self.live_state())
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

        let (route, pool_asset_addr, decimals, min_raw, route_label) = self.select_route(&req.asset_symbol, req.prefer_yield_route)?;
        let amount_raw = parse_decimal_to_units(&req.amount_decimal, decimals)?;
        if amount_raw == 0 {
            return Err(Failure::invalid_request("Amount must be greater than zero.", "pp prepare amount"));
        }

        let op_id = format!("prep-{}", random_hex_tag());
        let now = unix_now();
        self.prepared.retain(|_, p| p.plan.expires_at_unix > now);
        let in_flight_nullifiers: BTreeSet<&str> = self.state.recovery_rows.values()
            .filter(|r| matches!(r.status.as_str(), "in_flight" | "outcome_unknown"))
            .flat_map(|r| r.input_nullifiers.iter().map(String::as_str))
            .collect();
        let (processor, fee_raw, fee_sym, expires, summary, selected_note, signed_fee, max_in, min_out) = match req.kind {
            PrivacyPoolsOpKind::Deposit => {
                if let AssetRoute::DirectPoolAsset { .. } = &route && amount_raw < min_raw {
                    return Err(Failure::rejected(format!("Minimum deposit is {} {}.", format_units_decimal(min_raw, decimals), req.asset_symbol.to_uppercase()), "pp prepare min_amount"));
                }
                let (max_fee, _) = self.broker_fees(&op_id).await?;
                let est_fee = max_fee.saturating_mul(650_000);
                let (proc_addr, max_in) = match &route {
                    AssetRoute::DirectPoolAsset { .. } => (self.manifest.entrypoint.to_owned(), None),
                    AssetRoute::YieldShareWrapped { pp_router_address, .. } => {
                        (pp_router_address.clone(), Some(amount_raw.saturating_add(amount_raw / 100).max(amount_raw + 1)))
                    }
                };
                (
                    proc_addr, est_fee, "ETH".to_owned(), now + DEFAULT_QUOTE_TTL_SECS,
                    "Broadcast over an isolated Tor circuit. Deposit enters ASP Screening Pending until bulk ASP sync confirms inclusion.".to_owned(),
                    None, None, max_in, None,
                )
            }
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                let recipient_checked = {
                    let raw = req.recipient.as_deref().unwrap_or("").trim();
                    let addr = hex_address(raw).ok_or_else(|| Failure::invalid_request("Enter a valid destination 0x address.", "pp prepare recipient"))?;
                    Some(addr.to_checksum(None))
                };
                let note = self.state.notes.iter().find(|n| {
                    n.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol)
                        && n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
                        && !in_flight_nullifiers.contains(n.nullifier.as_str())
                        && n.amount_raw >= amount_raw
                        && self.state.note_secrets.contains_key(&n.commitment)
                }).cloned().ok_or_else(|| {
                    let has_pending = self.state.notes.iter().any(|n| n.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol) && n.status == PrivacyPoolsNoteStatus::AspScreeningPending);
                    if has_pending {
                        Failure::rejected("Your deposit is still in ASP Screening Pending. Wait for ASP approval or initiate an explicit Ragequit.", "pp note asp_pending")
                    } else {
                        Failure::rejected("No single ASP-approved note covers this amount.", "pp insufficient_balance")
                    }
                })?;
                let provisional_outputs: u8 = if req.kind == PrivacyPoolsOpKind::PrivateTransfer && note.amount_raw > amount_raw { 2 } else { 1 };
                self.ensure_worker_unlocked(signer).await?;
                let q = self.call_worker("fetch_live_relayer_quote", json!({
                    "relayerBaseUrl": self.manifest.relayer_base_url, "chainId": self.manifest.chain_id,
                    "kind": if req.kind == PrivacyPoolsOpKind::RelayedWithdraw { "relayed_withdraw" } else { "private_transfer" },
                    "asset": pool_asset_addr, "amount": amount_raw.to_string(),
                    "recipient": recipient_checked, "inputs": 1, "outputs": provisional_outputs, "opId": op_id,
                })).await?;
                let proc_addr = q["processor"].as_str().unwrap_or("").to_owned();
                if !proc_addr.eq_ignore_ascii_case(self.manifest.privacy_pool_relay) {
                    return Err(Failure::rejected("Relayer returned an unpinned processor address.", "pp relayer processor_mismatch"));
                }
                if q["feeCommitment"]["asset"].as_str().is_none_or(|a| !a.eq_ignore_ascii_case(&pool_asset_addr)) {
                    return Err(Failure::rejected("Relayer feeCommitment asset does not match selected pool asset.", "pp relayer asset_mismatch"));
                }
                let fee_u128 = q["feeAmount"].as_str().unwrap_or("0").parse::<u128>().unwrap_or(0);
                if note.amount_raw < amount_raw.saturating_add(fee_u128) {
                    return Err(Failure::rejected("ASP-approved note balance is too small to cover amount plus relayer fee.", "pp insufficient_balance"));
                }
                let change_raw = note.amount_raw.saturating_sub(amount_raw.saturating_add(fee_u128));
                if req.kind == PrivacyPoolsOpKind::PrivateTransfer && change_raw > 0 && self.verified_circuit_on_disk(tier, "transact_1x2").is_none() {
                    return Err(Failure::rejected("Pre-warm Privacy Pools circuits first (missing transact_1x2 for private transfer with change).", "pp prepare prewarm_required"));
                }
                let exp_s = q["expirationMs"].as_i64().map(|ms| ms / 1000).unwrap_or(now + DEFAULT_QUOTE_TTL_SECS).min(now + DEFAULT_QUOTE_TTL_SECS);
                let min_out = matches!(route, AssetRoute::YieldShareWrapped { .. }).then_some(amount_raw.saturating_sub(amount_raw / 100));
                (
                    proc_addr, fee_u128, req.asset_symbol.to_uppercase(), exp_s,
                    "Relayed over a dedicated fresh Tor circuit. Your public wallet never signs or broadcasts on-chain.".to_owned(),
                    Some(note), Some(q["feeCommitment"].clone()), None, min_out,
                )
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                let note = self.state.notes.iter().find(|n| {
                    req.note_commitment.as_deref().is_none_or(|c| n.commitment == c)
                        && n.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol)
                        && matches!(n.status, PrivacyPoolsNoteStatus::AspScreeningPending | PrivacyPoolsNoteStatus::AspApprovedSpendable)
                        && !in_flight_nullifiers.contains(n.nullifier.as_str())
                        && self.state.note_secrets.contains_key(&n.commitment)
                }).cloned().ok_or_else(|| Failure::rejected("No eligible unspent note found for Ragequit.", "pp ragequit no_note"))?;
                let (max_fee, _) = self.broker_fees(&op_id).await?;
                (
                    self.manifest.pool_vault.to_owned(), max_fee.saturating_mul(550_000), "ETH".to_owned(), now + DEFAULT_QUOTE_TTL_SECS,
                    "PUBLIC EXIT WARNING: Ragequit publicly links this withdrawal directly to your original deposit address on-chain.".to_owned(),
                    Some(note), None, None, None,
                )
            }
        };

        let fee_dec_scale = if fee_sym == "ETH" { 18 } else { decimals };
        let plan_sha256 = hash_plan(
            &op_id,
            self.manifest.chain_id,
            &req.kind,
            &processor,
            &req.asset_symbol,
            amount_raw,
            fee_raw,
            expires,
            &self.state.last_verified_asp_root,
            req.recipient.as_deref(),
            req.note_commitment.as_deref().or_else(|| selected_note.as_ref().map(|n| n.commitment.as_str())),
            req.prefer_yield_route,
        );
        let plan = PrivacyPoolsPreparedPlan {
            op_id: op_id.clone(),
            chain_id: self.manifest.chain_id,
            kind: req.kind.clone(),
            asset_symbol: req.asset_symbol.to_uppercase(),
            route_label,
            amount_decimal: format_units_decimal(selected_note.as_ref().filter(|_| req.kind == PrivacyPoolsOpKind::RagequitPublicExit).map_or(amount_raw, |n| n.amount_raw), decimals),
            recipient: req.recipient.clone(),
            processor_address: processor,
            fee_decimal: format_units_decimal(fee_raw, fee_dec_scale),
            fee_symbol: fee_sym,
            expires_at_unix: expires,
            plan_sha256,
            privacy_impact_summary: summary,
            tor_circuit_scope: format!("pp-{op_id}"),
            requires_ragequit_ack: req.kind == PrivacyPoolsOpKind::RagequitPublicExit,
        };
        if let Some(ref note) = selected_note {
            self.prepared.retain(|_, existing| {
                existing.selected_note.as_ref().is_none_or(|n| n.nullifier != note.nullifier)
            });
        }
        self.prepared.insert(op_id, PreparedLiveOp {
            plan: plan.clone(), route, pool_asset_addr, amount_raw, fee_raw,
            asp_root_at_prepare: self.state.last_verified_asp_root.clone(),
            selected_note, signed_fee_commitment: signed_fee, max_underlying_in: max_in, min_underlying_out: min_out,
        });
        Ok(plan)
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
                        if *native_mode { (json!("native"), prep.amount_raw, pp_router_address.clone()) }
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
                report(Progress::Step { step: Step::Sending });
                let mut nonce = self.broker_nonce(&exec_op_id, owner_addr).await?;
                let (max_fee, prio_fee) = self.broker_fees(&exec_op_id).await?;
                // Complete ERC-20 allowance approval BEFORE consuming plan_sha256 / committing preflight row
                // so a reverted or timed-out approval never strands an unbroadcast deposit recovery row.
                if let Some((erc20_addr, spender)) = erc20_approval_target(&prep.route, self.manifest.entrypoint) {
                    let allow = self.broker_erc20_allowance(&exec_op_id, erc20_addr, owner_addr, spender).await?;
                    let needed = prep.max_underlying_in.unwrap_or(prep.amount_raw);
                    if allow < U256::from(needed) {
                        report(Progress::Step { step: Step::Confirming });
                        self.broker_approve_and_confirm(&exec_op_id, erc20_addr, spender, needed, nonce, max_fee, prio_fee, signer).await?;
                        nonce = nonce.saturating_add(1);
                        report(Progress::Step { step: Step::Sending });
                    }
                }
                let pending_note = PrivacyPoolsNoteRecord {
                    commitment: commitment.clone(), nullifier, label,
                    asset_symbol: prep.plan.asset_symbol.clone(), pool_asset_address: prep.pool_asset_addr.clone(),
                    amount_raw: prep.amount_raw, status: PrivacyPoolsNoteStatus::InFlight,
                    deposit_tx_hash: None, created_at_unix: unix_now(),
                };
                self.state.note_secrets.insert(commitment.clone(), note_secret);
                self.state.note_created_blocks.insert(commitment.clone(), self.state.last_synced_block.max(1));
                let row_key = self.persist_preflight(&exec_op_id, &prep, vec![], vec![commitment.clone()], Some(pending_note.clone()))?;
                let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
                    chain_id: self.manifest.chain_id, to: to_contract,
                    calldata_hex: dep["calldata"].as_str().unwrap_or("").to_owned(),
                    value_wei: value_wei.to_string(), nonce, gas_limit: 1_500_000,
                    max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
                    allow_mainnet_signing: true,
                }, signer)?;
                let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
                let mut in_flight_note = pending_note;
                in_flight_note.deposit_tx_hash = Some(hash.clone());
                if !self.state.notes.iter().any(|n| n.commitment == in_flight_note.commitment) {
                    self.state.notes.push(in_flight_note.clone());
                }
                if let Some(r) = self.state.recovery_rows.get_mut(&row_key) {
                    r.tx_hash = Some(hash.clone());
                    r.pending_output_note = Some(in_flight_note);
                }
                self.vault_store.save(&self.state)?;
                report(Progress::Step { step: Step::Confirming });
                let _ = self.reconcile_rows_inner(Some(&exec_op_id)).await;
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
                if self.cached_keystore_leaves.is_empty() {
                    return Err(Failure::rejected("Run Privacy Pools Sync to fetch live keystore Merkle leaves before Ragequit.", "pp exec sync_trees_required"));
                }
                let note = live_selected_note.clone().ok_or_else(|| Failure::rejected("No note selected for Ragequit.", "pp ragequit no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp ragequit missing_secret"))?;
                let label_hex = parse_bn254_label_hex(&note.label)?;
                let created_blk = self.state.note_created_blocks.get(&note.commitment).copied().unwrap_or(self.state.last_synced_block.max(1));
                let rq = self.call_worker("prove_and_encode_ragequit", json!({
                    "circuitFiles": circuit_files_json(&files), "ownerAddress": owner_checksum,
                    "tokenId": note.pool_asset_address, "valueHex": format!("0x{:x}", note.amount_raw),
                    "labelHex": label_hex, "noteSecretHex": secret_hex,
                    "keystoreLeavesHex": self.cached_keystore_leaves,
                    "requireSyncedTrees": true,
                    "createdAtBlockHex": format!("0x{created_blk:x}"),
                    "txHashHex": note.deposit_tx_hash.clone().unwrap_or_else(|| format!("0x{}", "11".repeat(32))),
                    "verifyOnChain": { "rpcUrl": self.rpc_url, "verifierAddress": self.manifest.ragequit_verifier, "opId": exec_op_id },
                })).await?;
                if rq["localVerified"] != Value::Bool(true) || rq["onChainVerified"] != Value::Bool(true) {
                    return Err(Failure::rejected("Ragequit Groth16 proof failed verification.", "pp ragequit proof_failed"));
                }
                let row_key = self.persist_preflight(&exec_op_id, &prep, vec![note.nullifier.clone()], vec![], None)?;
                report(Progress::Step { step: Step::Sending });
                let nonce = self.broker_nonce(&exec_op_id, owner_addr).await?;
                let (max_fee, prio_fee) = self.broker_fees(&exec_op_id).await?;
                let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
                    chain_id: self.manifest.chain_id, to: self.manifest.pool_vault.to_owned(),
                    calldata_hex: rq["calldata"].as_str().unwrap_or("").to_owned(),
                    value_wei: "0".to_owned(), nonce, gas_limit: 1_000_000,
                    max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
                    allow_mainnet_signing: true,
                }, signer)?;
                let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
                // Keep note InFlight and row in_flight until on-chain nullifier/receipt confirmation
                // so a reverted Ragequit can be reconciled back to its pre-flight status.
                if let Some(r) = self.state.recovery_rows.get_mut(&row_key) {
                    r.tx_hash = Some(hash.clone());
                }
                self.vault_store.save(&self.state)?;
                report(Progress::Step { step: Step::Confirming });
                let _ = self.reconcile_rows_inner(Some(&exec_op_id)).await;
                self.vault_store.save(&self.state)?;
                let confirmed = self.state.recovery_rows.get(&row_key).is_some_and(|r| r.status == "confirmed_on_chain");
                (hash, if confirmed { "ragequit_confirmed" } else { "ragequit_in_flight" }.to_owned())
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
                let change_secret = random_bn254_scalar_hex()?;
                let change_raw = note.amount_raw.saturating_sub(prep.amount_raw.saturating_add(prep.fee_raw));
                let label_hex = parse_bn254_label_hex(&note.label)?;
                let created_blk = self.state.note_created_blocks.get(&note.commitment).copied().unwrap_or(self.state.last_synced_block.max(1));
                let is_private_transfer = prep.plan.kind == PrivacyPoolsOpKind::PrivateTransfer;
                let circuit_name = if is_private_transfer && change_raw > 0 { "transact_1x2" } else { "transact_1x1" };
                let files = self.verified_circuit_on_disk(tier, circuit_name)
                    .ok_or_else(|| Failure::rejected(format!("Missing pre-warmed {circuit_name} circuit."), "pp exec missing_circuit"))?;
                let (recipient_addr, recipient_secret, recipient_val_hex, amount_out_hex, payout_recipient) = if is_private_transfer {
                    let recip = prep.plan.recipient.as_deref()
                        .and_then(|r| hex_address(r.trim()))
                        .map(|a| a.to_checksum(None))
                        .ok_or_else(|| Failure::invalid_request("Valid recipient address is required for private transfer.", "pp exec recipient"))?;
                    (
                        Some(recip),
                        Some(random_bn254_scalar_hex()?),
                        Some(format!("0x{:x}", prep.amount_raw)),
                        format!("0x{:x}", prep.fee_raw),
                        None,
                    )
                } else {
                    let payout = prep.plan.recipient.as_deref()
                        .and_then(|r| hex_address(r.trim()))
                        .map(|a| a.to_checksum(None))
                        .ok_or_else(|| Failure::invalid_request("Valid payout recipient address is required for withdrawal.", "pp exec recipient"))?;
                    (None, None, None, format!("0x{:x}", prep.amount_raw.saturating_add(prep.fee_raw)), Some(payout))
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
                    "createdAtBlockHex": format!("0x{created_blk:x}"),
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
                    self.state.note_created_blocks.insert(change_commitment.clone(), self.state.last_synced_block.max(1));
                    if !self.state.notes.iter().any(|n| n.commitment == change_commitment) {
                        self.state.notes.push(change_note.clone());
                    }
                    output_commitments.push(change_commitment);
                    Some(change_note)
                } else {
                    None
                };
                let row_key = self.persist_preflight(&exec_op_id, &prep, vec![note.nullifier.clone()], output_commitments.clone(), pending_change_note)?;
                report(Progress::Step { step: Step::Sending });
                let endpoint = format!(
                    "{}/v1/relay/evm/{}/{}",
                    self.manifest.relayer_base_url.trim_end_matches('/'),
                    self.manifest.chain_id,
                    if prep.plan.kind == PrivacyPoolsOpKind::RelayedWithdraw { "receive" } else { "transfer" }
                );
                let resp = self.broker_post_json(BrokerRole::PpRelayer, &exec_op_id, endpoint, &tx_res["relayPayload"]).await
                    .map_err(|_| Failure::new(Code::Network, "Relayer submission timed out or failed; recovery row saved in CSW2. Run Reconcile before retrying.", "pp relayer submit_ambiguous"))?;
                let hash = resp["txHash"].as_str().or_else(|| resp["hash"].as_str()).unwrap_or("").trim().to_owned();
                if !hash.starts_with("0x") || hash.len() != 66 {
                    return Err(Failure::network("pp relayer tx_hash"));
                }
                // Keep input & change notes InFlight until on-chain nullifier/receipt confirmation.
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
                let confirmed = self.state.recovery_rows.get(&row_key).is_some_and(|r| r.status == "confirmed_on_chain");
                (hash, if confirmed { "confirmed_on_chain" } else { "in_flight_submitted" }.to_owned())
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
            let receipt_reverted = if !spent {
                if let Some(txh) = row.tx_hash.as_deref() {
                    let rec_op = format!("reconcile-tx-{}", random_hex_tag());
                    match self.broker_tx_receipt(&rec_op, txh).await? {
                        None => continue,
                        Some(r) if r["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("0x1")) => continue,
                        Some(_) => true,
                    }
                } else {
                    false
                }
            } else {
                false
            };
            self.apply_spend_reconcile_outcome(&row_key, &row, spent, receipt_reverted)?;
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
                for n in &mut self.state.notes {
                    if row.output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight {
                        n.status = transition_note_status(n.status, PrivacyPoolsNoteStatus::AspScreeningPending)?;
                        n.deposit_tx_hash = Some(txh.to_owned());
                    }
                }
                if let Some(mut pending) = row.pending_output_note.clone() {
                    pending.status = PrivacyPoolsNoteStatus::AspScreeningPending;
                    pending.deposit_tx_hash = Some(txh.to_owned());
                    if !self.state.notes.iter().any(|n| n.commitment == pending.commitment) {
                        self.state.notes.push(pending);
                    }
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = "deposit_asp_screening_pending".to_owned();
                    e.pending_output_note = None;
                }
            } else {
                self.state.notes.retain(|n| {
                    !(row.output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight)
                });
                for c in &row.output_commitments {
                    if !self.state.notes.iter().any(|n| &n.commitment == c) { self.state.note_secrets.remove(c); }
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = "deposit_reverted".to_owned();
                    e.pending_output_note = None;
                }
            }
            return Ok(());
        }
        if let Some(mut pending) = row.pending_output_note.clone() {
            let label_hex = parse_bn254_label_hex(&pending.label).ok();
            let in_asp = label_hex.as_deref().is_some_and(|lh| self.cached_asp_leaves.iter().any(|l| l.eq_ignore_ascii_case(lh)))
                || self.cached_asp_leaves.iter().any(|l| l == &pending.label);
            let comm_hex = U256::from_str_radix(&pending.commitment, 10).ok().map(|v| format!("0x{v:x}"));
            let in_state = comm_hex.as_deref().is_some_and(|ch| self.cached_state_leaves.iter().any(|l| l.eq_ignore_ascii_case(ch)))
                || self.cached_state_leaves.iter().any(|l| l == &pending.commitment);
            if in_asp || in_state {
                let target_status = if in_asp { PrivacyPoolsNoteStatus::AspApprovedSpendable } else { PrivacyPoolsNoteStatus::AspScreeningPending };
                for n in &mut self.state.notes {
                    if n.commitment == pending.commitment && n.status != target_status {
                        n.status = transition_note_status(n.status, target_status)?;
                    }
                }
                pending.status = target_status;
                if !self.state.notes.iter().any(|n| n.commitment == pending.commitment) { self.state.notes.push(pending); }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = if in_asp { "confirmed_on_chain" } else { "deposit_asp_screening_pending" }.to_owned();
                    e.pending_output_note = None;
                }
            } else if self.trees_synced && row.tx_hash.is_none() && unix_now().saturating_sub(row.created_at_unix) >= DEFAULT_QUOTE_TTL_SECS {
                // Unbroadcast pre-flight deposit older than quote TTL and absent from synced trees: clean up.
                self.state.notes.retain(|n| {
                    !(row.output_commitments.contains(&n.commitment) && n.status == PrivacyPoolsNoteStatus::InFlight)
                });
                for c in &row.output_commitments {
                    if !self.state.notes.iter().any(|n| &n.commitment == c) { self.state.note_secrets.remove(c); }
                }
                if let Some(e) = self.state.recovery_rows.get_mut(row_key) {
                    e.status = "deposit_not_broadcast".to_owned();
                    e.pending_output_note = None;
                }
            }
        }
        Ok(())
    }

    fn persist_preflight(&mut self, exec_op_id: &str, prep: &PreparedLiveOp, nullifiers: Vec<String>, commitments: Vec<String>, pending_out: Option<PrivacyPoolsNoteRecord>) -> Result<String, Failure> {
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
            status: "in_flight".to_owned(), tx_hash: None, created_at_unix: unix_now(), pre_flight_note_statuses: pre_statuses, pending_output_note: pending_out,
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

    async fn broker_rpc(&mut self, op_id: &str, method: &str, params: Value) -> Result<Value, Failure> {
        let resp = self.broker_post_json(BrokerRole::PpRpc, op_id, self.rpc_url.clone(), &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).await?;
        if resp.get("error").is_some_and(|e| !e.is_null()) { return Err(Failure::network("pp rpc error")); }
        Ok(resp["result"].clone())
    }

    async fn broker_nonce(&mut self, op_id: &str, addr: Address) -> Result<u64, Failure> {
        let res = self.broker_rpc(op_id, "eth_getTransactionCount", json!([format!("{addr:#x}"), "pending"])).await?;
        parse_hex_u64_strict(res.as_str()).ok_or_else(|| Failure::network("pp nonce"))
    }

    async fn broker_fees(&mut self, op_id: &str) -> Result<(u128, u128), Failure> {
        let prio = self.broker_rpc(op_id, "eth_maxPriorityFeePerGas", json!([])).await.ok().and_then(|v| parse_hex_u128(v.as_str())).unwrap_or(1_000_000_000);
        if let Ok(blk) = self.broker_rpc(op_id, "eth_getBlockByNumber", json!(["latest", false])).await && let Some(base) = parse_hex_u128(blk["baseFeePerGas"].as_str()) {
            return Ok((base.saturating_mul(2).saturating_add(prio), prio));
        }
        let gp = parse_hex_u128(self.broker_rpc(op_id, "eth_gasPrice", json!([])).await?.as_str()).ok_or_else(|| Failure::network("pp gas_price"))?;
        Ok((gp.max(prio), prio.min(gp.max(prio))))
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

    #[allow(clippy::too_many_arguments)]
    async fn broker_approve_and_confirm(&mut self, op_id: &str, token: Address, spender: Address, amount: u128, nonce: u64, max_fee: u128, prio_fee: u128, signer: &PrivateKeySigner) -> Result<String, Failure> {
        let calldata_hex = format!("0x{}", hex::encode(Erc20::approveCall { spender, value: U256::from(amount) }.abi_encode()));
        let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            chain_id: self.manifest.chain_id, to: token.to_checksum(None), calldata_hex, value_wei: "0".to_owned(), nonce, gas_limit: 120_000,
            max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)), allow_mainnet_signing: true,
        }, signer)?;
        let tx_hash = self.broadcast_raw_tx(op_id, &signed.raw_tx_hex).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            if let Some(r) = self.broker_tx_receipt(op_id, &tx_hash).await? {
                if r["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("0x1")) { return Ok(tx_hash); }
                return Err(Failure::new(Code::Reverted, "ERC-20 approval transaction reverted.", "pp approve reverted"));
            }
            if tokio::time::Instant::now() >= deadline { return Err(Failure::network("pp approve timeout")); }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn broadcast_raw_tx(&mut self, op_id: &str, raw_tx_hex: &str) -> Result<String, Failure> {
        let resp = self.broker_post_json(BrokerRole::PpRpc, op_id, self.rpc_url.clone(), &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_sendRawTransaction", "params": [raw_tx_hex] })).await?;
        if resp.get("error").is_some_and(|e| !e.is_null()) { return Err(Failure::network("pp rpc broadcast error")); }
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

    fn decimals_for_asset(&self, sym: &str) -> u8 {
        self.manifest.asset_routes.iter().find_map(|r| match r {
            AssetRoute::DirectPoolAsset { symbol, decimals, .. } if symbol.eq_ignore_ascii_case(sym) => Some(*decimals),
            AssetRoute::YieldShareWrapped { external_symbol, external_decimals, .. } if external_symbol.eq_ignore_ascii_case(sym) => Some(*external_decimals),
            _ => None,
        }).unwrap_or(18)
    }

    fn select_route(&self, symbol: &str, prefer_yield: bool) -> Result<(AssetRoute, String, u8, u128, String), Failure> {
        let (mut direct, mut yield_r) = (None, None);
        for r in &self.manifest.asset_routes {
            match r {
                AssetRoute::DirectPoolAsset { symbol: s, pool_asset_address, decimals, min_amount_raw, .. } if s.eq_ignore_ascii_case(symbol) => {
                    direct = Some((r.clone(), pool_asset_address.clone(), *decimals, min_amount_raw.parse().unwrap_or(0), format!("{s} (Direct pool)")));
                }
                AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_token_address, external_decimals, min_share_amount_raw, .. } if external_symbol.eq_ignore_ascii_case(symbol) => {
                    yield_r = Some((r.clone(), share_token_address.clone(), *external_decimals, min_share_amount_raw.parse().unwrap_or(0), format!("{external_symbol} → {share_symbol} (Yield pool)")));
                }
                _ => {}
            }
        }
        (if prefer_yield { yield_r.or(direct) } else { direct.or(yield_r) })
            .ok_or_else(|| Failure::rejected("Asset is not supported in Privacy Pools v2 on this chain.", "pp asset unsupported"))
    }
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
fn hash_plan(op_id: &str, chain_id: u64, kind: &PrivacyPoolsOpKind, proc_addr: &str, sym: &str, amt: u128, fee: u128, exp: i64, asp: &str, recipient: Option<&str>, note_commitment: Option<&str>, prefer_yield_route: bool) -> String {
    let mut h = Sha256::new();
    let (recip, comm, yf) = (recipient.unwrap_or("").trim().to_ascii_lowercase(), note_commitment.unwrap_or("").trim(), if prefer_yield_route { "1" } else { "0" });
    h.update(format!("cloak.ppv2.live.v2\x1f{op_id}\x1f{chain_id}\x1f{kind:?}\x1f{}\x1f{}\x1f{amt}\x1f{fee}\x1f{exp}\x1f{asp}\x1f{recip}\x1f{comm}\x1f{yf}", proc_addr.to_ascii_lowercase(), sym.to_ascii_uppercase()));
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
fn parse_hex_u64(raw: Option<&str>) -> u64 { u64::from_str_radix(raw.unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or(0) }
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
    fn hash_plan_binds_recipient_commitment_and_yield_route() {
        let base = hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("comm1"), false);
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xBob"), Some("comm1"), false));
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("comm2"), false));
        assert_ne!(base, hash_plan("op1", 8453, &PrivacyPoolsOpKind::RelayedWithdraw, "0xProc", "USDC", 100, 5, 999, "root1", Some("0xAlice"), Some("comm1"), true));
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
            selected_note: None, signed_fee_commitment: None, max_underlying_in: None, min_underlying_out: None,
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
            amount_raw: 25_000_000, status: PrivacyPoolsNoteStatus::InFlight,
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
        });
        sess.vault_store.save(&sess.state).unwrap();
        drop(sess);

        let reopened = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &secret).unwrap().unwrap();
        assert_eq!(reopened.state.notes.len(), 1);
        assert_eq!(reopened.state.notes[0].status, PrivacyPoolsNoteStatus::InFlight);
        assert!(reopened.state.note_secrets.contains_key(&change_note.commitment));
        assert_eq!(reopened.state.recovery_rows["spend-row"].status, "in_flight");
        assert!(CORE_CIRCUITS.contains(&"transact_1x2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reconcile_recovers_empty_nullifier_deposit_from_synced_leaves() {
        let dir = std::env::temp_dir().join(format!("pp-rec-dep-{}", random_hex_tag()));
        let mut sess = PrivacyPoolsLiveSession::open_if_supported(8453, "http://127.0.0.1:1".to_owned(), &dir, &[0x42u8; 32]).unwrap().unwrap();
        let label = "21888242871839275222246405745257275088548364400416034343698204186575808495610".to_owned();
        let pending = PrivacyPoolsNoteRecord {
            commitment: "999999999999999999999999999999999999999999999".to_owned(), nullifier: "12345".to_owned(), label: label.clone(),
            asset_symbol: "USDC".to_owned(), pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".to_owned(),
            amount_raw: 50_000_000, status: PrivacyPoolsNoteStatus::AspScreeningPending, deposit_tx_hash: None, created_at_unix: unix_now(),
        };
        sess.state.recovery_rows.insert("dep-row".to_owned(), PrivacyPoolsRecoveryRow {
            op_id: "exec-dep-1".to_owned(), kind: PrivacyPoolsOpKind::Deposit, chain_id: 8453, processor_address: "0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3".to_owned(),
            plan_sha256: "abc".to_owned(), asp_root: "root".to_owned(), input_nullifiers: vec![], output_commitments: vec![pending.commitment.clone()],
            status: "in_flight".to_owned(), tx_hash: None, created_at_unix: unix_now(), pre_flight_note_statuses: BTreeMap::new(), pending_output_note: Some(pending.clone()),
        });
        sess.cached_asp_leaves = vec![parse_bn254_label_hex(&label).unwrap()];
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.notes.len(), 1);
        assert_eq!(sess.state.notes[0].commitment, pending.commitment);
        assert_eq!(sess.state.notes[0].status, PrivacyPoolsNoteStatus::AspApprovedSpendable);
        assert_eq!(sess.state.recovery_rows["dep-row"].status, "confirmed_on_chain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn execute_keeps_prepared_plan_when_ragequit_ack_missing_and_cleans_stale_unbroadcast_deposit() {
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
            max_underlying_in: None, min_underlying_out: None,
        });
        let err = sess.execute(&PrivacyPoolsExecuteRequest {
            op_id: "op-rq-1".into(), plan_sha256: "c".repeat(64), owner_authenticated: true, explicit_ragequit_ack: false,
        }, &signer, &rpc, &noop).await.unwrap_err();
        assert_eq!(err.place, "pp ragequit ack_required");
        assert!(sess.prepared.contains_key("op-rq-1"), "failed ack check must not destructively consume prepared plan");

        // Stale unbroadcast deposit (> 15 min old, tx_hash = None, absent from trees) reconciles cleanly.
        let orphan_note = PrivacyPoolsNoteRecord {
            commitment: "44444444444444444444".into(), nullifier: "55555555555555555555".into(), label: "777777".into(),
            asset_symbol: "USDC".into(), pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(),
            amount_raw: 10_000_000, status: PrivacyPoolsNoteStatus::InFlight, deposit_tx_hash: None, created_at_unix: unix_now() - 1200,
        };
        sess.state.notes.push(orphan_note.clone());
        sess.state.note_secrets.insert(orphan_note.commitment.clone(), format!("0x{}", "11".repeat(32)));
        sess.state.recovery_rows.insert("stale-dep".into(), PrivacyPoolsRecoveryRow {
            op_id: "exec-stale".into(), kind: PrivacyPoolsOpKind::Deposit, chain_id: 8453,
            processor_address: sess.manifest.entrypoint.to_owned(), plan_sha256: "d".repeat(64), asp_root: "root".into(),
            input_nullifiers: vec![], output_commitments: vec![orphan_note.commitment.clone()], status: "in_flight".into(),
            tx_hash: None, created_at_unix: unix_now() - 1200, pre_flight_note_statuses: BTreeMap::new(), pending_output_note: Some(orphan_note),
        });
        // Before full sync (right after restart, trees_synced == false), NEVER delete deposit secrets.
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.recovery_rows["stale-dep"].status, "in_flight");
        assert_eq!(sess.state.notes.len(), 1, "post-restart reconcile before sync must preserve deposit note");
        assert!(sess.state.note_secrets.contains_key("44444444444444444444"));

        // Once trees are synced in this session, stale unbroadcast deposit absent from trees cleans up.
        sess.trees_synced = true;
        sess.reconcile_rows_inner(None).await.unwrap();
        assert_eq!(sess.state.recovery_rows["stale-dep"].status, "deposit_not_broadcast");
        assert!(sess.state.notes.is_empty(), "unbroadcast deposit note should be purged after sync");
        assert!(sess.state.note_secrets.is_empty());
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
            selected_note: Some(stale_clone), signed_fee_commitment: None, max_underlying_in: None, min_underlying_out: None,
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
}
