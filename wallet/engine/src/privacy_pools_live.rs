//! Live Privacy Pools v2 session orchestrator for Base (8453), Ethereum (1), and Sepolia (11155111).
//! Enforces lazy sandboxed worker spawning, per-operation Tor `IsolateSOCKSAuth` scopes,
//! bulk-only ASP sync with on-chain Poseidon LeanIMT root verification, `0o400` SHA-256 circuit
//! pinning, single-use `planSha256` execution, and `CSW2` pre-broadcast recovery persistence.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use alloy::{
    eips::BlockId,
    primitives::{Address, B256, U256, keccak256},
    providers::Provider,
    signers::{SignerSync, local::PrivateKeySigner},
};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    action::hex_address,
    chain::{self, Erc20, QuorumRpc},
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

const CORE_CIRCUITS: &[&str] = &["deposit", "ragequit", "transact_1x1"];
const PINATA_IPFS_GATEWAY: &str = "https://gateway.pinata.cloud/ipfs";
const PP_DERIVATION_PURPOSE: &str = "This signature is used to deterministically derive application-specific secrets from your master seed. It is not a transaction and will not cost any gas.";
const DEFAULT_QUOTE_TTL_SECS: i64 = 180;
const WORKER_IDLE_EVICT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsNoteView {
    pub commitment_prefix: String,
    pub commitment: String,
    pub label: String,
    pub asset_symbol: String,
    pub amount_decimal: String,
    pub status: PrivacyPoolsNoteStatus,
    pub spendable: bool,
    pub ragequit_eligible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deposit_tx_hash: Option<String>,
    pub created_at_unix: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsRecoveryRowView {
    pub op_id: String,
    pub kind: PrivacyPoolsOpKind,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    pub created_at_unix: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsLiveState {
    pub supported_on_chain: bool,
    pub chain_id: u64,
    pub chain_name: String,
    pub worker_available: bool,
    pub worker_hint: String,
    pub artifacts_ready: bool,
    pub cached_circuits: Vec<String>,
    pub missing_circuits: Vec<String>,
    pub synced_block: u64,
    pub last_verified_asp_root: String,
    pub verifier_codehash_verified: bool,
    pub relayer_processor_verified: bool,
    pub per_tx_tor_isolated: bool,
    pub routes: Vec<AssetRoute>,
    pub notes: Vec<PrivacyPoolsNoteView>,
    pub in_flight_ops: Vec<PrivacyPoolsRecoveryRowView>,
    pub spendable_by_asset: BTreeMap<String, String>,
    pub pending_by_asset: BTreeMap<String, String>,
    #[serde(default)]
    pub asp_leaf_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_stats: Option<PoolStatsSnapshot>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPrewarmRequest {
    #[serde(default)]
    pub circuits: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPrepareRequest {
    pub kind: PrivacyPoolsOpKind,
    #[serde(alias = "asset_symbol")]
    pub asset_symbol: String,
    #[serde(alias = "amount_decimal")]
    pub amount_decimal: String,
    #[serde(default)]
    pub recipient: Option<String>,
    #[serde(default, alias = "note_commitment")]
    pub note_commitment: Option<String>,
    #[serde(default, alias = "prefer_yield_route")]
    pub prefer_yield_route: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsPreparedPlan {
    pub op_id: String,
    pub chain_id: u64,
    pub kind: PrivacyPoolsOpKind,
    pub asset_symbol: String,
    pub route_label: String,
    pub amount_decimal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    pub processor_address: String,
    pub fee_decimal: String,
    pub fee_symbol: String,
    pub expires_at_unix: i64,
    pub plan_sha256: String,
    pub privacy_impact_summary: String,
    pub tor_circuit_scope: String,
    pub requires_ragequit_ack: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsExecuteRequest {
    #[serde(alias = "op_id")]
    pub op_id: String,
    #[serde(alias = "plan_sha256")]
    pub plan_sha256: String,
    #[serde(default, alias = "owner_authenticated")]
    pub owner_authenticated: bool,
    #[serde(default, alias = "explicit_ragequit_ack")]
    pub explicit_ragequit_ack: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsExecutedReply {
    pub op_id: String,
    pub tx_hash: String,
    pub status: String,
    pub tor_circuit_scope: String,
    pub state: PrivacyPoolsLiveState,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsReconcileRequest {
    #[serde(default, alias = "op_id")]
    pub op_id: Option<String>,
}

struct PreparedLiveOp {
    plan: PrivacyPoolsPreparedPlan,
    route: AssetRoute,
    pool_asset_addr: String,
    amount_raw: u128,
    fee_raw: u128,
    asp_root_at_prepare: String,
    selected_note: Option<PrivacyPoolsNoteRecord>,
    signed_fee_commitment: Option<Value>,
    max_underlying_in: Option<u128>,
    min_underlying_out: Option<u128>,
}

pub struct PrivacyPoolsLiveSession {
    manifest: PrivacyPoolsChainManifest,
    rpc_url: String,
    artifact_cache: VerifiedArtifactCache,
    vault_store: PrivacyPoolsVaultStore,
    state: PrivacyPoolsVaultState,
    broker: PrivacyPoolsBroker,
    stderr_log: PathBuf,
    worker: Option<SandboxedPrivacyPoolsWorker>,
    worker_unlocked: bool,
    last_activity: Option<Instant>,
    prepared: BTreeMap<String, PreparedLiveOp>,
    cached_asp_leaves: Vec<String>,
    cached_pool_stats: Option<PoolStatsSnapshot>,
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
            std::env::split_paths(&paths).map(|d| d.join("node")).find(|p| p.is_file())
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
        && let Some(node) = find_node(Some(exe_dir.join("node")))
    {
        return Some((node, script));
    }
    let support_dir = std::env::var_os("CLOAK_APP_SUPPORT_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Regents Cloak")));
    if let Some(pack) = support_dir.map(|d| d.join("runtime-packs/anon_funds_ppv2"))
        && let Some(script) = find_script(&pack.join("worker"))
        && let Some(node) = find_node(Some(pack.join("node")))
    {
        return Some((node, script));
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
        Ok(Some(Self {
            manifest,
            rpc_url,
            artifact_cache,
            vault_store,
            state,
            broker: PrivacyPoolsBroker::new(policy),
            stderr_log: state_dir.join("pp-worker.stderr.log"),
            worker: None,
            worker_unlocked: false,
            last_activity: None,
            prepared: BTreeMap::new(),
            cached_asp_leaves: Vec::new(),
            cached_pool_stats: None,
        }))
    }

    pub fn manifest(&self) -> &PrivacyPoolsChainManifest {
        &self.manifest
    }

    pub fn asp_leaf_count(&self) -> u64 {
        self.state.last_asp_leaf_count
    }

    pub fn notes_records(&self) -> &[PrivacyPoolsNoteRecord] {
        &self.state.notes
    }

    pub fn set_cached_pool_stats(&mut self, stats: PoolStatsSnapshot) {
        self.cached_pool_stats = Some(stats);
    }

    pub fn evict_worker(&mut self) {
        if let Some(w) = self.worker.take() { w.shutdown(); }
        self.worker_unlocked = false;
        self.last_activity = None;
    }

    pub fn evict_worker_if_idle(&mut self) {
        if self.last_activity.is_some_and(|t| t.elapsed() >= WORKER_IDLE_EVICT) {
            self.evict_worker();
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
            "Install the Privacy Pools v2 runtime pack in Anon Funds to enable local proving and sync.".to_owned()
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
            .filter(|r| r.status == "in_flight" || r.status == "deposit_asp_screening_pending")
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
        let leaf_count = asp["leafCount"]
            .as_u64()
            .unwrap_or(self.cached_asp_leaves.len() as u64);
        if leaf_count > 0 {
            self.state.last_asp_leaf_count = leaf_count;
        }
        let approved: BTreeSet<String> = asp["approvedLabels"].as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        for note in &mut self.state.notes {
            if note.status == PrivacyPoolsNoteStatus::AspScreeningPending && approved.contains(&note.label) {
                note.status = PrivacyPoolsNoteStatus::AspApprovedSpendable;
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
        rpc: &QuorumRpc,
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

        let (route, pool_asset_addr, decimals, min_raw, route_label) = self.select_route(&req.asset_symbol, req.prefer_yield_route)?;
        let amount_raw = parse_decimal_to_units(&req.amount_decimal, decimals)?;
        if amount_raw == 0 {
            return Err(Failure::invalid_request("Amount must be greater than zero.", "pp prepare amount"));
        }

        let op_id = format!("prep-{}", random_hex_tag());
        let now = unix_now();
        let (processor, fee_raw, fee_sym, expires, summary, selected_note, signed_fee, max_in, min_out) = match req.kind {
            PrivacyPoolsOpKind::Deposit => {
                if let AssetRoute::DirectPoolAsset { .. } = &route && amount_raw < min_raw {
                    return Err(Failure::rejected(format!("Minimum deposit is {} {}.", format_units_decimal(min_raw, decimals), req.asset_symbol.to_uppercase()), "pp prepare min_amount"));
                }
                let (max_fee, _) = chain::fees(rpc.primary()).await?;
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
                let recipient_checked = if req.kind == PrivacyPoolsOpKind::RelayedWithdraw {
                    let raw = req.recipient.as_deref().unwrap_or("").trim();
                    let addr = hex_address(raw).ok_or_else(|| Failure::invalid_request("Enter a valid destination 0x address.", "pp prepare recipient"))?;
                    Some(addr.to_checksum(None))
                } else {
                    req.recipient.clone()
                };
                let note = self.state.notes.iter().find(|n| {
                    n.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol)
                        && n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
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
                self.ensure_worker_unlocked(signer).await?;
                let q = self.call_worker("fetch_live_relayer_quote", json!({
                    "relayerBaseUrl": self.manifest.relayer_base_url, "chainId": self.manifest.chain_id,
                    "kind": if req.kind == PrivacyPoolsOpKind::RelayedWithdraw { "relayed_withdraw" } else { "private_transfer" },
                    "asset": pool_asset_addr, "amount": amount_raw.to_string(),
                    "recipient": recipient_checked, "opId": op_id,
                })).await?;
                let proc_addr = q["processor"].as_str().unwrap_or("").to_owned();
                if !proc_addr.eq_ignore_ascii_case(self.manifest.privacy_pool_relay) {
                    return Err(Failure::rejected("Relayer returned an unpinned processor address.", "pp relayer processor_mismatch"));
                }
                let fee_u128 = q["feeAmount"].as_str().unwrap_or("0").parse::<u128>().unwrap_or(0);
                if note.amount_raw < amount_raw.saturating_add(fee_u128) {
                    return Err(Failure::rejected("ASP-approved note balance is too small to cover amount plus relayer fee.", "pp insufficient_balance"));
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
                        && self.state.note_secrets.contains_key(&n.commitment)
                }).cloned().ok_or_else(|| Failure::rejected("No eligible unspent note found for Ragequit.", "pp ragequit no_note"))?;
                let (max_fee, _) = chain::fees(rpc.primary()).await?;
                (
                    self.manifest.pool_vault.to_owned(), max_fee.saturating_mul(550_000), "ETH".to_owned(), now + DEFAULT_QUOTE_TTL_SECS,
                    "PUBLIC EXIT WARNING: Ragequit publicly links this withdrawal directly to your original deposit address on-chain.".to_owned(),
                    Some(note), None, None, None,
                )
            }
        };

        let fee_dec_scale = if fee_sym == "ETH" { 18 } else { decimals };
        let plan_sha256 = hash_plan(&op_id, self.manifest.chain_id, &req.kind, &processor, &req.asset_symbol, amount_raw, fee_raw, expires, &self.state.last_verified_asp_root);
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
        rpc: &QuorumRpc,
        report: &Report,
    ) -> Result<PrivacyPoolsExecutedReply, Failure> {
        if !req.owner_authenticated {
            return Err(Failure::rejected("Owner Touch ID / password authentication is required before execution.", "pp auth owner_required"));
        }
        if self.state.consumed_plan_hashes.contains(&req.plan_sha256) {
            return Err(Failure::rejected("This Privacy Pools plan was already submitted.", "pp plan replay"));
        }
        let prep = self.prepared.remove(&req.op_id).ok_or_else(|| {
            Failure::rejected("Prepared Privacy Pools plan not found or already consumed.", "pp exec unprepared")
        })?;
        if prep.plan.plan_sha256 != req.plan_sha256 {
            return Err(Failure::rejected("Plan hash mismatch; prepare a fresh quote.", "pp exec plan_mismatch"));
        }
        if unix_now() >= prep.plan.expires_at_unix {
            return Err(Failure::rejected("Prepared plan expired; refresh quote before sending.", "pp exec expired"));
        }
        if prep.plan.kind == PrivacyPoolsOpKind::RagequitPublicExit && !req.explicit_ragequit_ack {
            return Err(Failure::rejected("Explicit acknowledgement of public deposit-to-exit linkability is required for Ragequit.", "pp ragequit ack_required"));
        }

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
                let pending_note = PrivacyPoolsNoteRecord {
                    commitment: commitment.clone(), nullifier, label,
                    asset_symbol: prep.plan.asset_symbol.clone(), pool_asset_address: prep.pool_asset_addr.clone(),
                    amount_raw: prep.amount_raw, status: PrivacyPoolsNoteStatus::AspScreeningPending,
                    deposit_tx_hash: None, created_at_unix: unix_now(),
                };
                self.state.note_secrets.insert(commitment.clone(), note_secret);
                self.state.note_created_blocks.insert(commitment.clone(), self.state.last_synced_block.max(1));
                let row_key = self.persist_preflight(&exec_op_id, &prep, vec![], vec![commitment], Some(pending_note.clone()))?;

                report(Progress::Step { step: Step::Sending });
                let mut nonce = rpc.primary().get_transaction_count(owner_addr).await.map_err(|_| Failure::network("pp nonce"))?;
                if let Some((erc20_addr, spender)) = erc20_approval_target(&prep.route, self.manifest.entrypoint) {
                    let allow = rpc.read_required(erc20_addr, Erc20::allowanceCall { owner: owner_addr, spender }, BlockId::latest()).await?;
                    let needed = prep.max_underlying_in.unwrap_or(prep.amount_raw);
                    if allow < U256::from(needed) {
                        let approve_tx = chain::approve(erc20_addr, spender, needed).from(owner_addr);
                        let pending = chain::broadcast(rpc.primary(), signer, self.manifest.chain_id, vec![approve_tx]).await?;
                        chain::confirm(pending).await?;
                        nonce = nonce.saturating_add(1);
                    }
                }
                let (max_fee, prio_fee) = chain::fees(rpc.primary()).await?;
                let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
                    chain_id: self.manifest.chain_id, to: to_contract,
                    calldata_hex: dep["calldata"].as_str().unwrap_or("").to_owned(),
                    value_wei: value_wei.to_string(), nonce, gas_limit: 1_500_000,
                    max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
                    allow_mainnet_signing: true,
                }, signer)?;
                let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
                let mut saved_note = pending_note;
                saved_note.deposit_tx_hash = Some(hash.clone());
                self.state.notes.push(saved_note);
                self.finalize_row(&row_key, "deposit_asp_screening_pending", &hash)?;
                (hash, "asp_screening_pending".to_owned())
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                let files = self.verified_circuit_on_disk(tier, "ragequit")
                    .ok_or_else(|| Failure::rejected("Missing pre-warmed ragequit circuit.", "pp exec missing_circuit"))?;
                let note = prep.selected_note.clone().ok_or_else(|| Failure::rejected("No note selected for Ragequit.", "pp ragequit no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp ragequit missing_secret"))?;
                let label_hex = format!("0x{:x}", note.label.parse::<u128>().unwrap_or(1));
                let created_blk = self.state.note_created_blocks.get(&note.commitment).copied().unwrap_or(self.state.last_synced_block.max(1));
                let rq = self.call_worker("prove_and_encode_ragequit", json!({
                    "circuitFiles": circuit_files_json(&files), "ownerAddress": owner_checksum,
                    "tokenId": note.pool_asset_address, "valueHex": format!("0x{:x}", note.amount_raw),
                    "labelHex": label_hex, "noteSecretHex": secret_hex,
                    "createdAtBlockHex": format!("0x{created_blk:x}"),
                    "txHashHex": note.deposit_tx_hash.clone().unwrap_or_else(|| format!("0x{}", "11".repeat(32))),
                    "verifyOnChain": { "rpcUrl": self.rpc_url, "verifierAddress": self.manifest.ragequit_verifier, "opId": exec_op_id },
                })).await?;
                if rq["localVerified"] != Value::Bool(true) || rq["onChainVerified"] != Value::Bool(true) {
                    return Err(Failure::rejected("Ragequit Groth16 proof failed verification.", "pp ragequit proof_failed"));
                }
                let row_key = self.persist_preflight(&exec_op_id, &prep, vec![note.nullifier.clone()], vec![], None)?;
                report(Progress::Step { step: Step::Sending });
                let nonce = rpc.primary().get_transaction_count(owner_addr).await.map_err(|_| Failure::network("pp nonce"))?;
                let (max_fee, prio_fee) = chain::fees(rpc.primary()).await?;
                let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
                    chain_id: self.manifest.chain_id, to: self.manifest.pool_vault.to_owned(),
                    calldata_hex: rq["calldata"].as_str().unwrap_or("").to_owned(),
                    value_wei: "0".to_owned(), nonce, gas_limit: 1_000_000,
                    max_fee_per_gas_wei: max_fee.max(1_000_000), max_priority_fee_per_gas_wei: prio_fee.min(max_fee.max(1_000_000)),
                    allow_mainnet_signing: true,
                }, signer)?;
                let hash = self.broadcast_raw_tx(&exec_op_id, &signed.raw_tx_hex).await?;
                for n in &mut self.state.notes {
                    if n.commitment == note.commitment { n.status = PrivacyPoolsNoteStatus::RagequitExited; }
                }
                self.finalize_row(&row_key, "ragequit_submitted", &hash)?;
                (hash, "ragequit_public_exit_submitted".to_owned())
            }
            PrivacyPoolsOpKind::RelayedWithdraw | PrivacyPoolsOpKind::PrivateTransfer => {
                let files = self.verified_circuit_on_disk(tier, "transact_1x1")
                    .ok_or_else(|| Failure::rejected("Missing pre-warmed transact_1x1 circuit.", "pp exec missing_circuit"))?;
                let note = prep.selected_note.clone().ok_or_else(|| Failure::rejected("No ASP-approved note selected.", "pp exec no_note"))?;
                let secret_hex = self.state.note_secrets.get(&note.commitment).cloned()
                    .ok_or_else(|| Failure::rejected("Note secret missing from local CSW2 vault.", "pp exec missing_secret"))?;
                let change_secret = random_bn254_scalar_hex()?;
                let change_raw = note.amount_raw.saturating_sub(prep.amount_raw.saturating_add(prep.fee_raw));
                let label_hex = format!("0x{:x}", note.label.parse::<u128>().unwrap_or(1));
                let created_blk = self.state.note_created_blocks.get(&note.commitment).copied().unwrap_or(self.state.last_synced_block.max(1));
                let tx_res = self.call_worker("prove_and_encode_transact_1x1", json!({
                    "circuitFiles": circuit_files_json(&files), "ownerAddress": owner_checksum,
                    "tokenId": note.pool_asset_address, "inputValueHex": format!("0x{:x}", note.amount_raw),
                    "changeValueHex": format!("0x{:x}", change_raw),
                    "amountOutHex": format!("0x{:x}", prep.amount_raw.saturating_add(prep.fee_raw)),
                    "labelHex": label_hex, "inputNoteSecretHex": secret_hex, "changeNoteSecretHex": change_secret,
                    "contextHex": format!("0x{}", &prep.plan.plan_sha256[..64]),
                    "processorAddress": prep.plan.processor_address,
                    "signedFeeCommitment": prep.signed_fee_commitment,
                    "minUnderlyingOut": prep.min_underlying_out.map(|v| v.to_string()),
                    "aspLeavesHex": if self.cached_asp_leaves.is_empty() { Value::Null } else { json!(self.cached_asp_leaves) },
                    "createdAtBlockHex": format!("0x{created_blk:x}"),
                    "txHashHex": note.deposit_tx_hash.clone().unwrap_or_else(|| format!("0x{}", "11".repeat(32))),
                })).await?;
                if tx_res["localVerified"] != Value::Bool(true) {
                    return Err(Failure::rejected("Transact 1x1 Groth16 proof failed verification.", "pp transact proof_failed"));
                }
                let row_key = self.persist_preflight(&exec_op_id, &prep, vec![note.nullifier.clone()], vec![], None)?;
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
                for n in &mut self.state.notes {
                    if n.commitment == note.commitment { n.status = PrivacyPoolsNoteStatus::Spent; }
                }
                self.finalize_row(&row_key, "submitted", &hash)?;
                (hash, "submitted".to_owned())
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

    async fn reconcile_rows_inner(&mut self, only_op: Option<&str>) -> Result<(), Failure> {
        let targets: Vec<(String, PrivacyPoolsRecoveryRow)> = self.state.recovery_rows.iter()
            .filter(|(_, r)| r.status == "in_flight" && only_op.is_none_or(|id| r.op_id == id) && !r.input_nullifiers.is_empty())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (row_key, row) in targets {
            let check = self.call_worker("check_nullifiers_spent", json!({
                "rpcUrl": self.rpc_url, "poolVault": self.manifest.pool_vault,
                "nullifiers": row.input_nullifiers, "opId": format!("reconcile-{}", random_hex_tag()),
            })).await?;
            let spent = check["anySpent"] == Value::Bool(true);
            let is_rq = row.kind == PrivacyPoolsOpKind::RagequitPublicExit;
            if let Some(entry) = self.state.recovery_rows.get_mut(&row_key) {
                entry.status = if spent { "confirmed_on_chain" } else { "not_spent_on_chain" }.to_owned();
            }
            for n in &mut self.state.notes {
                if row.input_nullifiers.contains(&n.nullifier) {
                    n.status = if spent {
                        if is_rq { PrivacyPoolsNoteStatus::RagequitExited } else { PrivacyPoolsNoteStatus::Spent }
                    } else {
                        row.pre_flight_note_statuses.get(&n.nullifier).copied().unwrap_or(PrivacyPoolsNoteStatus::AspApprovedSpendable)
                    };
                }
            }
        }
        Ok(())
    }

    fn persist_preflight(
        &mut self,
        exec_op_id: &str,
        prep: &PreparedLiveOp,
        nullifiers: Vec<String>,
        commitments: Vec<String>,
        pending_out: Option<PrivacyPoolsNoteRecord>,
    ) -> Result<String, Failure> {
        let row_key = self.vault_store.recovery_row_key(exec_op_id);
        let pre_statuses = self.state.notes.iter()
            .filter(|n| nullifiers.contains(&n.nullifier))
            .map(|n| (n.nullifier.clone(), n.status)).collect();
        self.state.recovery_rows.insert(row_key.clone(), PrivacyPoolsRecoveryRow {
            op_id: exec_op_id.to_owned(), kind: prep.plan.kind.clone(), chain_id: self.manifest.chain_id,
            processor_address: prep.plan.processor_address.clone(), plan_sha256: prep.plan.plan_sha256.clone(),
            asp_root: prep.asp_root_at_prepare.clone(), input_nullifiers: nullifiers.clone(),
            output_commitments: commitments, status: "in_flight".to_owned(), tx_hash: None,
            created_at_unix: unix_now(), pre_flight_note_statuses: pre_statuses, pending_output_note: pending_out,
        });
        self.state.consumed_plan_hashes.insert(prep.plan.plan_sha256.clone());
        for n in &mut self.state.notes {
            if nullifiers.contains(&n.nullifier) { n.status = PrivacyPoolsNoteStatus::InFlight; }
        }
        self.vault_store.save(&self.state)?;
        Ok(row_key)
    }

    fn finalize_row(&mut self, row_key: &str, status: &str, tx_hash: &str) -> Result<(), Failure> {
        if let Some(row) = self.state.recovery_rows.get_mut(row_key) {
            row.status = status.to_owned();
            row.tx_hash = Some(tx_hash.to_owned());
            row.pending_output_note = None;
        }
        self.vault_store.save(&self.state)
    }

    async fn broadcast_raw_tx(&mut self, op_id: &str, raw_tx_hex: &str) -> Result<String, Failure> {
        let resp = self.broker_post_json(BrokerRole::PpRpc, op_id, self.rpc_url.clone(), &json!({
            "jsonrpc": "2.0", "id": 1, "method": "eth_sendRawTransaction", "params": [raw_tx_hex],
        })).await?;
        if resp.get("error").is_some_and(|e| !e.is_null()) {
            return Err(Failure::network("pp rpc broadcast error"));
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
        if self.worker.is_none() {
            let (node, script) = resolve_worker_paths().ok_or_else(|| {
                Failure::rejected("Privacy Pools v2 runtime pack is not installed yet.", "pp worker missing")
            })?;
            self.worker = Some(SandboxedPrivacyPoolsWorker::spawn(&node, &script, self.stderr_log.clone())?);
            self.worker_unlocked = false;
        }
        if !self.worker_unlocked {
            let (sig, addr, addr_hash) = sign_pp_secret_derivation(signer)?;
            self.call_worker("derive_account", json!({
                "signature": sig, "signerAddress": addr, "addressHash": addr_hash, "revocableKeyIndex": "0x0",
            })).await?;
            self.worker_unlocked = true;
        }
        self.last_activity = Some(Instant::now());
        Ok(())
    }

    async fn call_worker(&mut self, op: &str, params: Value) -> Result<Value, Failure> {
        let worker = self.worker.as_mut().ok_or_else(|| Failure::internal("pp worker absent"))?;
        let res = worker.call(op, params, &mut self.broker).await;
        self.last_activity = Some(Instant::now());
        res
    }

    fn verified_circuit_on_disk(&self, tier: CeremonyTier, circuit: &str) -> Option<VerifiedCircuitFiles> {
        let pin = pinned_circuit_artifacts(tier).iter().find(|p| p.circuit == circuit)?;
        let dir = self.artifact_cache.root_dir().join(tier.as_dir_name()).join(circuit);
        let (w, z, v) = (dir.join(format!("{circuit}.wasm")), dir.join(format!("{circuit}.zkey")), dir.join(format!("{circuit}.vkey.json")));
        let ok = |p: &Path, expected: &str| fs::read(p).ok().is_some_and(|b| hex::encode(Sha256::digest(&b)).eq_ignore_ascii_case(expected));
        (ok(&w, pin.wasm_sha256) && ok(&z, pin.proving_key_sha256) && ok(&v, pin.verification_key_sha256)).then(|| VerifiedCircuitFiles {
            circuit: circuit.to_owned(), ceremony_tier: tier,
            wasm_path: w, wasm_sha256: pin.wasm_sha256.to_owned(),
            proving_key_path: z, proving_key_sha256: pin.proving_key_sha256.to_owned(),
            verification_key_path: v, verification_key_sha256: pin.verification_key_sha256.to_owned(),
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
        let mut direct = None;
        let mut yield_r = None;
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
    let mut dom = [0u8; 160];
    dom[0..32].copy_from_slice(keccak256(b"EIP712Domain(string name,string version,address verifyingContract,bytes32 salt)").as_slice());
    dom[32..64].copy_from_slice(keccak256(b"Standardized Secret Derivation").as_slice());
    dom[64..96].copy_from_slice(keccak256(b"1").as_slice());
    dom[128..160].copy_from_slice(salt.as_slice());
    let mut st = [0u8; 96];
    st[0..32].copy_from_slice(keccak256(b"SecretDerivation(string purpose,bytes32 addressHash)").as_slice());
    st[32..64].copy_from_slice(keccak256(PP_DERIVATION_PURPOSE.as_bytes()).as_slice());
    st[64..96].copy_from_slice(address_hash.as_slice());
    let mut digest = [0u8; 66];
    digest[0] = 0x19;
    digest[1] = 0x01;
    digest[2..34].copy_from_slice(keccak256(dom).as_slice());
    digest[34..66].copy_from_slice(keccak256(st).as_slice());
    let sig = signer.sign_hash_sync(&B256::from(keccak256(digest))).map_err(|_| Failure::internal("pp eip712"))?;
    Ok((format!("0x{}", hex::encode(sig.as_bytes())), addr, format!("0x{}", hex::encode(address_hash.as_slice()))))
}

fn erc20_approval_target(route: &AssetRoute, entrypoint: &str) -> Option<(Address, Address)> {
    match route {
        AssetRoute::DirectPoolAsset { pool_asset_address, .. } if !pool_asset_address.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee") => {
            Some((pool_asset_address.parse().ok()?, entrypoint.parse().ok()?))
        }
        AssetRoute::YieldShareWrapped { external_token_address, pp_router_address, native_mode: false, .. } => {
            Some((external_token_address.parse().ok()?, pp_router_address.parse().ok()?))
        }
        _ => None,
    }
}

fn circuit_files_json(f: &VerifiedCircuitFiles) -> Value {
    json!({
        "wasmPath": f.wasm_path, "wasmSha256": f.wasm_sha256,
        "provingKeyPath": f.proving_key_path, "provingKeySha256": f.proving_key_sha256,
        "verificationKeyPath": f.verification_key_path, "verificationKeySha256": f.verification_key_sha256,
    })
}

#[allow(clippy::too_many_arguments)]
fn hash_plan(op_id: &str, chain_id: u64, kind: &PrivacyPoolsOpKind, proc_addr: &str, sym: &str, amt: u128, fee: u128, exp: i64, asp: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("cloak.ppv2.live.v1\x1f{op_id}\x1f{chain_id}\x1f{kind:?}\x1f{}\x1f{}\x1f{amt}\x1f{fee}\x1f{exp}\x1f{asp}", proc_addr.to_ascii_lowercase(), sym.to_ascii_uppercase()));
    hex::encode(h.finalize())
}

fn random_bn254_scalar_hex() -> Result<String, Failure> {
    let mut b = [0u8; 32];
    SysRng.try_fill_bytes(&mut b).map_err(|_| Failure::internal("pp rng"))?;
    b[0] &= 0x1f;
    Ok(format!("0x{}", hex::encode(b)))
}

fn random_hex_tag() -> String {
    let mut b = [0u8; 6];
    let _ = SysRng.try_fill_bytes(&mut b);
    hex::encode(b)
}

fn parse_hex_u64(raw: Option<&str>) -> u64 {
    u64::from_str_radix(raw.unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or(0)
}

fn short_prefix(s: &str) -> String {
    if s.len() > 14 { format!("{}…{}", &s[..6], &s[s.len() - 6..]) } else { s.to_owned() }
}

fn has_https_proxy() -> bool {
    std::env::var("HTTPS_PROXY").is_ok_and(|v| !v.trim().is_empty())
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}
