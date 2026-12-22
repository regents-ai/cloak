//! `Private → Aztec` + `zk.money` + Revolut zkTLS desktop service domain.
//! Zero-network 3-OS confinement, OS-sealed SQLCipher key over stdin, Tor-only broker HTTP,
//! real cryptographic Revolut zkTLS proof verification, and unconditional teardown.

#[cfg(feature = "pack-private-crypto")]
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(feature = "pack-private-crypto")]
use chrono::Utc;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::TorSocksResolver;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::aztec::handoff::AztecClaimUpdate;
use cloak_core::aztec::{
    AztecActionGraph, AztecCompanionSummary, AztecNetwork, AztecZkTlsHandoffSession,
    ZkMoneyOxideVerification,
};
#[cfg(feature = "pack-private-crypto")]
use cloak_core::aztec::{
    AztecActionGraphInput, AztecPersistedStatusSummary, AztecZkTlsApprovalIntent,
    AztecZkTlsCreateRequest, AztecZkTlsHandoffListResponse, AztecZkTlsProofSubmission,
    AztecZkTlsStatus, ZkMoneyFundingAsset, ZkMoneyFundingQuote, ZkMoneyHandleLookup,
    ZkMoneyInspectedLink, ZkTlsVerifyConfig, approve_aztec_handoff_in_journal,
    create_aztec_handoff_in_journal, decline_aztec_handoff_in_journal, encode_v3_request_link,
    execute_aztec_broker_http, inspect_zkmoney_url, load_aztec_handoff_journal_read_only,
    load_aztec_status_read_only, mint_aztec_handoff_approval_binding,
    record_aztec_handoff_settlement, resolve_zkmoney_handle_tor, save_aztec_status_summary,
    submit_aztec_handoff_proof_in_journal, verify_oxide_enclave_and_portal_tor,
};
#[cfg(feature = "pack-private-crypto")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::storage::{
    read_bounded_regular_file_if_present, reject_symlink_path, write_owner_only_atomically,
};
#[cfg(feature = "pack-private-crypto")]
use cloak_core::trust_bundle::encode_standard_base64;
#[cfg(feature = "pack-private-crypto")]
use cloak_pack_private_crypto::aztec::{
    companion_status_label, count_funded_atomic, extract_helper_header, pending_handoff_count,
    validate_backup_passphrase,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(feature = "pack-private-crypto")]
use uuid::Uuid;

#[cfg(feature = "pack-private-crypto")]
use crate::domains::agent_home::resolve_live_policy_for_mutation;
#[cfg(feature = "pack-private-crypto")]
use crate::domains::runtime_packs::select_private_runtime_pack_root;
#[cfg(feature = "pack-private-crypto")]
use crate::domains::types::{PresenceEvidence, ServiceError};
#[cfg(feature = "pack-private-crypto")]
use crate::domains::wallet_review::confined_worker::{
    ConfinedStdioChild, ConfinedWorkerSpec, WorkerFrameAction, parse_broker_headers,
    run_confined_json_rpc, spawn_confined_zero_net_worker, worker_reply_err,
};
#[cfg(feature = "pack-private-crypto")]
use crate::domains::wallet_review::custody_bridge::probe_private_funds_tor_socks;
#[cfg(feature = "pack-private-crypto")]
use crate::domains::wallet_review::{is_regular_non_symlink, load_or_create_sealed_32b_hex};
use crate::service::DesktopService;

#[cfg(feature = "pack-private-crypto")]
const AZTEC_DB_KEY_FILE: &str = "aztec/db-key.enc";
#[cfg(feature = "pack-private-crypto")]
const AZTEC_DB_KEY_AAD: &[u8] = b"regents-cloak/aztec-db-key/v1";
#[cfg(feature = "pack-private-crypto")]
const MAX_HELPER_LINE_BYTES: usize = 8 * 1024 * 1024;
#[cfg(feature = "pack-private-crypto")]
const MAX_BACKUP_FILE_BYTES: u64 = 2 * 1024 * 1024;
#[cfg(feature = "pack-private-crypto")]
const MAX_BROKER_SUBCALLS_PER_OP: usize = 32;

macro_rules! def_str {
    ($($name:ident => $val:expr),* $(,)?) => { $(fn $name() -> String { $val.into() })* };
}
def_str!(
    default_zero => "0", default_dai => "DAI", default_prepared => "prepared",
    default_authwit => "AuthWit", default_active => "active",
    default_send => "send", default_pending => "pending",
);
fn default_18() -> u8 {
    18
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecTokenBalanceView {
    pub symbol: String,
    #[serde(default, alias = "tokenAddress")]
    pub contract_address: String,
    #[serde(default = "default_zero", alias = "amountAtomic")]
    pub balance_atomic: String,
    #[serde(default = "default_18")]
    pub decimals: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecBridgeClaimView {
    pub claim_id: String,
    #[serde(default = "default_dai")]
    pub symbol: String,
    #[serde(default = "default_zero")]
    pub amount_atomic: String,
    #[serde(default = "default_prepared")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecAuthWitView {
    pub id: String,
    #[serde(default)]
    pub caller_address: String,
    #[serde(default = "default_authwit")]
    pub action_label: String,
    #[serde(default = "default_active")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecTxView {
    #[serde(alias = "id")]
    pub tx_id: String,
    #[serde(default = "default_send")]
    pub kind: String,
    #[serde(default = "default_pending")]
    pub status: String,
    #[serde(default)]
    pub tx_hash: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecServiceSnapshot {
    pub network: AztecNetwork,
    pub helper_staged: bool,
    pub helper_running: bool,
    pub has_wallet: bool,
    pub account_open: bool,
    pub account_address: Option<String>,
    pub account_type: Option<String>,
    pub needs_reconcile: bool,
    pub synced_block: u64,
    pub balances: Vec<AztecTokenBalanceView>,
    pub pending_claims: Vec<AztecBridgeClaimView>,
    pub authwits: Vec<AztecAuthWitView>,
    pub recent_txs: Vec<AztecTxView>,
    pub oxide: Option<ZkMoneyOxideVerification>,
    pub action_graph: AztecActionGraph,
    pub handoffs: Vec<AztecZkTlsHandoffSession>,
    pub tor_available: bool,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

#[derive(Debug, Clone)]
pub struct AztecSendRequest {
    pub network: AztecNetwork,
    pub recipient: String,
    pub token_address: String,
    pub amount_atomic: String,
    pub memo: Option<String>,
}

#[cfg(feature = "pack-private-crypto")]
#[derive(Default)]
pub(crate) struct AztecRuntimeSlot {
    child: Option<ConfinedStdioChild>,
    pub(crate) network: AztecNetwork,
    session_generation: u64,
    route_epoch: String,
    pub(crate) account_open: bool,
    account_address: Option<String>,
    account_type: Option<String>,
    needs_reconcile: bool,
    synced_block: u64,
    pub(crate) balances: Vec<AztecTokenBalanceView>,
    pending_claims: Vec<AztecBridgeClaimView>,
    authwits: Vec<AztecAuthWitView>,
    recent_txs: Vec<AztecTxView>,
    oxide: Option<ZkMoneyOxideVerification>,
}

#[cfg(feature = "pack-private-crypto")]
impl AztecRuntimeSlot {
    fn bridge_account(&self, network: AztecNetwork) -> Result<&str, ServiceError> {
        self.account_address
            .as_deref()
            .filter(|a| {
                !a.is_empty()
                    && self.network == network
                    && self.account_open
                    && self.child.is_some()
            })
            .ok_or_else(|| {
                ServiceError::ExecutionBlocked(
                    "Open the Aztec account on this network first.".into(),
                )
            })
    }
    pub(crate) fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }
    pub(crate) fn is_running(&self) -> bool {
        self.child.is_some()
    }
    fn teardown(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.write_line(
                br#"{"type":"request","schemaVersion":1,"opId":"teardown","op":"Disconnect","params":{}}"#,
                "Aztec helper",
            );
            c.terminate();
        }
        (self.account_open, self.account_address, self.account_type) = (false, None, None);
        self.balances.clear();
        self.pending_claims.clear();
        self.authwits.clear();
        self.recent_txs.clear();
        self.session_generation = self.session_generation.saturating_add(1);
    }
}

#[cfg(feature = "pack-private-crypto")]
impl Drop for AztecRuntimeSlot {
    fn drop(&mut self) {
        self.teardown();
    }
}

#[cfg(feature = "pack-private-crypto")]
fn locate_aztec_helper_binary(data_dir: &Path) -> Option<PathBuf> {
    let bin = format!("cloak-aztec-helper{}", std::env::consts::EXE_SUFFIX);
    #[cfg(debug_assertions)]
    if let Ok(env_path) = std::env::var("CLOAK_AZTEC_HELPER_BIN") {
        let p = PathBuf::from(env_path.trim());
        if is_regular_non_symlink(&p) {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok();
    if let Some(root) =
        select_private_runtime_pack_root(data_dir, exe.as_deref(), "anon_funds_aztec")
    {
        return Some(root.join(&bin));
    }
    let mut legacy = vec![data_dir.join("binaries").join(&bin)];
    if let Some(dir) = exe.as_deref().and_then(Path::parent) {
        legacy.push(dir.join(&bin));
    }
    legacy.into_iter().find(|p| is_regular_non_symlink(p))
}

#[cfg(feature = "pack-private-crypto")]
fn aztec_db_path(data_dir: &Path, network: AztecNetwork) -> PathBuf {
    data_dir.join("aztec").join(format!(
        "custody-{}.sqlcipher",
        network.helper_network_arg()
    ))
}

#[cfg(feature = "pack-private-crypto")]
fn check_backup_args(passphrase: &str, path: &Path, label: &str) -> Result<(), ServiceError> {
    validate_backup_passphrase(passphrase)
        .map_err(|msg| ServiceError::ExecutionBlocked(msg.into()))?;
    reject_symlink_path(path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label}: {e}")))
}

#[cfg(feature = "pack-private-crypto")]
fn parse_view_vec<T: serde::de::DeserializeOwned>(val: &Value, key: &str) -> Option<Vec<T>> {
    Some(
        val.get(key)?
            .as_array()?
            .iter()
            .filter_map(|i| serde_json::from_value(i.clone()).ok())
            .collect(),
    )
}

#[cfg(feature = "pack-private-crypto")]
fn parse_balances_into_slot(slot: &mut AztecRuntimeSlot, val: &Value) {
    let hdr = extract_helper_header(val);
    if hdr.account_address.is_some() {
        slot.account_address = hdr.account_address;
    }
    if hdr.account_type.is_some() {
        slot.account_type = hdr.account_type;
    }
    if let Some(b) = hdr.synced_block {
        slot.synced_block = b;
    }
    if let Some(needs) = hdr.needs_reconcile {
        slot.needs_reconcile = needs;
    }
    if let Some(v) = parse_view_vec(val, "balances") {
        slot.balances = v;
    }
    if let Some(v) = parse_view_vec(val, "pendingBridgeClaims") {
        slot.pending_claims = v;
    }
    if let Some(v) = parse_view_vec(val, "authwits") {
        slot.authwits = v;
    }
    if let Some(v) = parse_view_vec(val, "recentTxs") {
        slot.recent_txs = v;
    }
}

#[cfg(feature = "pack-private-crypto")]
fn funded_balance_count(balances: &[AztecTokenBalanceView]) -> usize {
    count_funded_atomic(balances.iter().map(|b| b.balance_atomic.as_str()))
}

#[cfg(feature = "pack-private-crypto")]
impl DesktopService {
    pub fn teardown_aztec_runtime(&self, _reason: &str) {
        if let Ok(mut slot) = self.aztec_runtime.lock() {
            slot.teardown();
        }
        let dir = self.data_dir();
        let mut summary = load_aztec_status_read_only(&dir);
        if summary.account_open {
            summary.account_open = false;
            summary.updated_at = Some(Utc::now().to_rfc3339());
            let _ = save_aztec_status_summary(&dir, summary);
        }
    }

    fn persist_aztec_status_from_slot(&self, slot: &AztecRuntimeSlot) {
        let dir = self.data_dir();
        let _ = save_aztec_status_summary(
            &dir,
            AztecPersistedStatusSummary {
                schema_version: 1,
                network: slot.network,
                has_wallet: aztec_db_path(&dir, slot.network).is_file() || slot.account_open,
                account_open: slot.account_open,
                needs_reconcile: slot.needs_reconcile,
                funded_token_count: funded_balance_count(&slot.balances),
                pending_claim_count: slot.pending_claims.len(),
                active_authwit_count: slot
                    .authwits
                    .iter()
                    .filter(|a| a.status == "active")
                    .count(),
                oxide_verified: slot.oxide.as_ref().is_some_and(|o| o.pcr0_matches_on_chain),
                last_verified_pcr0_hash: slot
                    .oxide
                    .as_ref()
                    .map(|o| o.on_chain_pcr0_hash_hex.clone()),
                updated_at: Some(Utc::now().to_rfc3339()),
            },
        );
    }

    /// Strictly side-effect-free snapshot of Aztec + `zk.money` + Revolut zkTLS state.
    pub fn aztec_snapshot(&self, network: AztecNetwork) -> AztecServiceSnapshot {
        let dir = self.data_dir();
        let (locked, profile, offline, sgen, epoch) = self.wallet_posture_meta();
        let (tor_available, helper_staged) = (
            probe_private_funds_tor_socks(&dir).is_some(),
            locate_aztec_helper_binary(&dir).is_some(),
        );
        let handoffs = load_aztec_handoff_journal_read_only(&dir)
            .map(|j| j.sessions)
            .unwrap_or_default();
        let pending_handoff_count = pending_handoff_count(&handoffs, Utc::now().timestamp());
        let slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        let same = slot.network == network;
        let open = !locked && same && slot.account_open;
        let (balances, pending_claims, authwits, recent_txs, account_address, account_type) =
            if open {
                (
                    slot.balances.clone(),
                    slot.pending_claims.clone(),
                    slot.authwits.clone(),
                    slot.recent_txs.clone(),
                    slot.account_address.clone(),
                    slot.account_type.clone(),
                )
            } else {
                Default::default()
            };
        let (helper_running, oxide, needs_reconcile, synced_block) = (
            slot.child.is_some(),
            slot.oxide.clone(),
            same && slot.needs_reconcile,
            if same { slot.synced_block } else { 0 },
        );
        drop(slot);
        let has_wallet = aztec_db_path(&dir, network).is_file() || open;
        let action_graph = AztecActionGraph::evaluate(&AztecActionGraphInput {
            network,
            online: !locked && !offline && profile != SecurityProfile::LocalOnly,
            offline_session_enforced: offline,
            tor_available,
            pack_installed: helper_staged,
            pack_busy: false,
            has_local_helper_binary: helper_staged,
            has_wallet,
            account_open: open,
            needs_reconcile,
            p256_local_key_missing: false,
            prover_active: false,
            has_verified_bridge_tokens: true,
            funded_token_count: funded_balance_count(&balances),
            pending_claim_count: pending_claims.len(),
            claiming_bridge_count: 0,
            active_authwit_count: authwits.iter().filter(|a| a.status == "active").count(),
            recent_tx_count: recent_txs.len(),
            busy: false,
            proving: false,
            oxide_verified: oxide.as_ref().is_some_and(|o| o.pcr0_matches_on_chain),
            pending_handoff_count,
        });
        AztecServiceSnapshot {
            network,
            helper_staged,
            helper_running,
            has_wallet,
            account_open: open,
            account_address,
            account_type,
            needs_reconcile,
            synced_block,
            balances,
            pending_claims,
            authwits,
            recent_txs,
            oxide,
            action_graph,
            handoffs,
            tor_available,
            service_generation: sgen,
            policy_epoch: epoch,
        }
    }

    fn require_aztec_unlocked(
        &self,
        network: AztecNetwork,
        needs_net: bool,
    ) -> Result<Option<String>, ServiceError> {
        if !network.is_mainnet_allowed() {
            return Err(ServiceError::ExecutionBlocked(
                "Aztec mainnet L2 signing is locked off until security audit completes.".into(),
            ));
        }
        let dir = self.data_dir();
        let (locked, profile, offline, _, _) = self.wallet_posture_meta();
        if locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before running Aztec wallet actions.".into(),
            ));
        }
        if needs_net && offline {
            return Err(ServiceError::ExecutionBlocked(
                "Aztec network actions are blocked while Offline Session is active.".into(),
            ));
        }
        if !needs_net || network == AztecNetwork::Sandbox {
            return Ok(probe_private_funds_tor_socks(&dir));
        }
        if profile == SecurityProfile::LocalOnly {
            return Err(ServiceError::ExecutionBlocked(
                "Aztec Testnet requires Private Cloud or Anon Cloud with Tor.".into(),
            ));
        }
        probe_private_funds_tor_socks(&dir).map(Some).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Start Private Funds Tor before connecting to Aztec Testnet (clearnet fallback blocked).".into(),
            )
        })
    }

    fn check_aztec_fence(
        &self,
        network: AztecNetwork,
        needs_net: bool,
        expected_gen: u64,
        expected_epoch: u64,
    ) -> Result<Option<String>, ServiceError> {
        let tor = self.require_aztec_unlocked(network, needs_net)?;
        let (_, _, _, sgen, epoch) = self.wallet_posture_meta();
        if (sgen, epoch) != (expected_gen, expected_epoch) {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: expected_epoch,
                got_rev: epoch,
                expected_gen,
                got_gen: sgen,
            });
        }
        Ok(tor)
    }

    fn call_aztec_helper_op(
        &self,
        network: AztecNetwork,
        op: &str,
        params: Value,
        tor_proxy: Option<String>,
    ) -> Result<Value, ServiceError> {
        let dir = self.data_dir();
        let bin = locate_aztec_helper_binary(&dir).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Install the SHA-256-verified anon_funds_aztec runtime pack first.".into(),
            )
        })?;
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        if slot.child.is_none() {
            if self.wallet_posture_meta().0 && op != "LockAccount" {
                return Err(ServiceError::Locked(
                    "Unlock Cloak before starting the Aztec helper.".into(),
                ));
            }
            let aztec_dir = dir.join("aztec");
            slot.child = Some(
                spawn_confined_zero_net_worker(&ConfinedWorkerSpec {
                    label: "Aztec helper",
                    pack_name: "anon_funds_aztec",
                    executable: &bin,
                    extra_verified_files: &[],
                    args: Vec::new(),
                    writable_dir: Some(&aztec_dir),
                    allow_macos_fork: true,
                    linux_empty_scratch_name: None,
                    win_max_processes: 2,
                    win_max_memory_bytes: 1024 * 1024 * 1024,
                    win_allow_dynamic_code: false,
                })
                .map_err(ServiceError::ExecutionBlocked)?,
            );
            slot.network = network;
            if slot.route_epoch.is_empty() {
                slot.route_epoch = Uuid::new_v4().to_string();
            }
        }
        self.request_aztec_helper(&mut slot, network, op, params, tor_proxy)
    }

    fn request_aztec_helper(
        &self,
        slot: &mut AztecRuntimeSlot,
        network: AztecNetwork,
        op: &str,
        params: Value,
        tor_proxy: Option<String>,
    ) -> Result<Value, ServiceError> {
        let tor_resolver = tor_proxy.map(|p| TorSocksResolver::new(Some(p)));
        let op_id = format!("aztec-{}", Uuid::new_v4().simple());
        let req = json!({
            "type": "request",
            "schemaVersion": 1,
            "opId": op_id,
            "walletId": "default",
            "network": network.helper_network_arg(),
            "sessionGeneration": slot.session_generation,
            "routeEpoch": slot.route_epoch,
            "op": op,
            "params": params,
        });
        let Some(child) = slot.child.as_mut() else {
            return Err(ServiceError::Worker("Aztec helper is not running.".into()));
        };
        let mut broker_calls = 0usize;
        let res = run_confined_json_rpc(
            child,
            "Aztec helper",
            MAX_HELPER_LINE_BYTES,
            &req,
            |frame| match frame.get("type").and_then(Value::as_str).unwrap_or("") {
                "broker_http" => {
                    if let Err(err) = self.require_aztec_unlocked(network, true) {
                        return WorkerFrameAction::TeardownErr(err.to_string());
                    }
                    broker_calls += 1;
                    if broker_calls > MAX_BROKER_SUBCALLS_PER_OP {
                        return WorkerFrameAction::TeardownErr(
                            "Aztec helper exceeded broker_http subcall limit.".into(),
                        );
                    }
                    let bid = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let reply = match self.runtime_bridge().block_on(execute_aztec_broker_http(
                        tor_resolver.as_ref(),
                        network,
                        frame.get("role").and_then(Value::as_str).unwrap_or(""),
                        frame
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or("POST"),
                        frame.get("url").and_then(Value::as_str).unwrap_or(""),
                        &parse_broker_headers(frame),
                        frame.get("bodyBase64").and_then(Value::as_str),
                    )) {
                        Ok(ok) => json!({ "type": "broker_http_reply", "id": bid, "ok": ok }),
                        Err(msg) => {
                            worker_reply_err("broker_http_reply", bid, "broker_blocked", msg)
                        }
                    };
                    WorkerFrameAction::Reply(reply)
                }
                "response" => {
                    if matches!(
                        op,
                        "Balances" | "PrepareBridgeDeposit" | "ClaimBridgeDeposit"
                    ) && frame.get("opId").and_then(Value::as_str) != Some(op_id.as_str())
                    {
                        return WorkerFrameAction::TeardownErr(
                            "The Aztec reply did not match this request.".into(),
                        );
                    }
                    WorkerFrameAction::Done(
                        if frame.get("ok").and_then(Value::as_bool) == Some(true) {
                            Ok(frame.get("result").cloned().unwrap_or(Value::Null))
                        } else {
                            let msg = frame
                                .get("error")
                                .and_then(|e| e.get("message"))
                                .and_then(Value::as_str)
                                .unwrap_or("Aztec helper refused the request.");
                            Err(ServiceError::Worker(msg.to_owned()))
                        },
                    )
                }
                _ => WorkerFrameAction::Ignore,
            },
        );
        res.map_err(|(td, err)| {
            if td {
                slot.teardown();
            }
            err
        })
    }

    fn aztec_open_with_db(
        &self,
        network: AztecNetwork,
        op: &str,
        extra: &[(&str, Value)],
        flags: [bool; 3],
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let [require_existing_db, mark_reconcile, fetch_balances] = flags;
        let tor = self.require_aztec_unlocked(network, false)?;
        let dir = self.data_dir();
        let db_path = aztec_db_path(&dir, network);
        if require_existing_db && !db_path.is_file() {
            return Err(ServiceError::ExecutionBlocked(
                "No Aztec account exists yet for this network. Create or restore one first.".into(),
            ));
        }
        let db_key_hex = load_or_create_sealed_32b_hex(
            &dir,
            "aztec",
            AZTEC_DB_KEY_FILE,
            AZTEC_DB_KEY_AAD,
            "Aztec DB key",
        )?;
        let mut params = json!({ "dbPath": db_path.to_string_lossy(), "dbKeyHex": db_key_hex });
        if let Some(obj) = params.as_object_mut() {
            for (k, v) in extra {
                obj.insert((*k).to_owned(), v.clone());
            }
        }
        let res = self.call_aztec_helper_op(network, op, params, tor.clone())?;
        let bal = fetch_balances
            .then(|| {
                self.call_aztec_helper_op(network, "Balances", json!({}), tor)
                    .ok()
            })
            .flatten();
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            (slot.network, slot.account_open) = (network, true);
            slot.needs_reconcile |= mark_reconcile;
            parse_balances_into_slot(&mut slot, &res);
            if let Some(ref b) = bal {
                parse_balances_into_slot(&mut slot, b);
            }
            self.persist_aztec_status_from_slot(&slot);
        }
        if let Some(balances) = bal {
            self.record_aztec_claims(network, &balances)?;
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_create_account(
        &self,
        network: AztecNetwork,
        account_type: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_open_with_db(
            network,
            "CreateAccount",
            &[("accountType", json!(account_type))],
            [false, false, false],
        )
    }

    pub fn aztec_open_account(
        &self,
        network: AztecNetwork,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_open_with_db(network, "OpenAccount", &[], [true, false, true])
    }

    pub fn aztec_lock_account(&self, network: AztecNetwork) -> AztecServiceSnapshot {
        let _ = self.call_aztec_helper_op(network, "LockAccount", json!({}), None);
        self.teardown_aztec_runtime("owner lock");
        self.aztec_snapshot(network)
    }

    fn aztec_refresh_balances(
        &self,
        network: AztecNetwork,
        tor: Option<String>,
        record_claims: bool,
        best_effort: bool,
    ) -> Result<(), ServiceError> {
        let bal = match self.call_aztec_helper_op(network, "Balances", json!({}), tor) {
            Ok(b) => b,
            Err(_) if best_effort => return Ok(()),
            Err(e) => return Err(e),
        };
        if record_claims {
            self.record_aztec_claims(network, &bal)?;
        }
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        parse_balances_into_slot(&mut slot, &bal);
        self.persist_aztec_status_from_slot(&slot);
        Ok(())
    }

    fn aztec_op_and_refresh(
        &self,
        network: AztecNetwork,
        op: &str,
        params: Value,
        flags: [bool; 3],
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let [needs_net, record_claims, best_effort] = flags;
        let tor = self.require_aztec_unlocked(network, needs_net)?;
        let _ = self.call_aztec_helper_op(network, op, params, tor.clone())?;
        self.aztec_refresh_balances(network, tor, record_claims, best_effort)?;
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_sync_and_balances(
        &self,
        network: AztecNetwork,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_op_and_refresh(
            network,
            "SyncState",
            json!({ "offline": false }),
            [true, true, false],
        )
    }

    pub fn aztec_reconcile(
        &self,
        network: AztecNetwork,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_op_and_refresh(network, "Reconcile", json!({}), [true, true, false])
    }

    pub fn aztec_send_shielded(
        &self,
        req: &AztecSendRequest,
        presence: &PresenceEvidence,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let live = self.verify_owner_presence(
            presence,
            "Fresh verified OS owner presence is required before signing an Aztec transfer.",
        )?;
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        let tor = self.check_aztec_fence(req.network, true, sgen, epoch)?;
        let call = |op, p| self.call_aztec_helper_op(req.network, op, p, tor.clone());
        let prep = call(
            "PrepareAction",
            json!({
                "recipient": req.recipient.trim(),
                "tokenAddress": req.token_address.trim(),
                "amountAtomic": req.amount_atomic.trim(),
                "memo": req.memo.as_deref().unwrap_or(""),
            }),
        )?;
        let need_str = |k: &str| {
            prep.get(k).and_then(Value::as_str).ok_or_else(|| {
                ServiceError::Worker(format!("Aztec helper PrepareAction missing {k}."))
            })
        };
        let (review_id, approval_token) = (need_str("reviewId")?, need_str("approvalToken")?);
        self.check_aztec_fence(req.network, true, sgen, epoch)?;
        let auth = call(
            "AuthorizePayment",
            json!({ "reviewId": review_id, "approvalToken": approval_token }),
        )?;
        let ticket = auth
            .get("authorizationTicket")
            .and_then(Value::as_str)
            .unwrap_or(review_id);
        self.check_aztec_fence(req.network, true, sgen, epoch)?;
        let signed = call(
            "SignAndPersist",
            json!({ "reviewId": review_id, "authorizationTicket": ticket }),
        )?;
        let tx_id = signed.get("txId").and_then(Value::as_str).unwrap_or("");
        self.check_aztec_fence(req.network, true, sgen, epoch)?;
        let submit_res = call("Submit", json!({ "txId": tx_id }));
        // Always refresh balances even after a Submit error so `needsReconcile` updates immediately.
        let _ = self.aztec_refresh_balances(req.network, tor, false, true);
        submit_res?;
        Ok(self.aztec_snapshot(req.network))
    }

    pub fn aztec_prepare_bridge_deposit(
        &self,
        network: AztecNetwork,
        token_symbol: &str,
        amount_atomic: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_op_and_refresh(
            network,
            "PrepareBridgeDeposit",
            json!({ "symbol": token_symbol.trim(), "amountAtomic": amount_atomic.trim() }),
            [false, false, true],
        )
    }

    fn record_aztec_claims(
        &self,
        network: AztecNetwork,
        balances: &Value,
    ) -> Result<(), ServiceError> {
        let (Some(account), Some(claims)) = (
            balances["accountAddress"].as_str(),
            balances["pendingBridgeClaims"].as_array(),
        ) else {
            return Ok(());
        };
        let dir = self.data_dir();
        let journal = load_aztec_handoff_journal_read_only(&dir)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        for session in &journal.sessions {
            if session.status != AztecZkTlsStatus::ProvingAztecNote
                || session.network != network.wire_name()
                || session.claim_account.is_none()
                || !session.matches_account(account)
            {
                continue;
            }
            let mut matches = claims.iter().filter(|e| session.matches_claim(e));
            if let Some(entry) = matches.next()
                && matches.next().is_none()
                && entry["claimId"]
                    .as_str()
                    .is_some_and(|id| !id.trim().is_empty())
                && claims
                    .iter()
                    .filter(|o| o["claimId"] == entry["claimId"])
                    .count()
                    == 1
            {
                record_aztec_handoff_settlement(
                    &dir,
                    session,
                    AztecClaimUpdate::Report(entry),
                    Utc::now(),
                )
                .map_err(|e| ServiceError::Worker(e.to_string()))?;
            }
        }
        Ok(())
    }

    pub fn aztec_claim_bridge_deposit(
        &self,
        network: AztecNetwork,
        claim_id: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let (_, _, _, sgen, epoch) = self.wallet_posture_meta();
        let _ = self.check_aztec_fence(network, true, sgen, epoch)?;
        let (dir, claim_id) = (self.data_dir(), claim_id.trim());
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        self.check_aztec_fence(network, true, sgen, epoch)?;
        let address = slot.bridge_account(network)?;
        let journal = load_aztec_handoff_journal_read_only(&dir)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        let linked = journal
            .sessions
            .iter()
            .find(|s| s.network == network.wire_name() && s.claim_id.as_deref() == Some(claim_id));
        let claiming = if let Some(session) = linked {
            if !session.matches_account(address) {
                return Err(ServiceError::ExecutionBlocked(
                    "Open the original Aztec account.".into(),
                ));
            }
            Some(
                record_aztec_handoff_settlement(&dir, session, AztecClaimUpdate::Start, Utc::now())
                    .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?,
            )
        } else {
            None
        };
        let tor = self.check_aztec_fence(network, true, sgen, epoch)?;
        let reply = self.request_aztec_helper(
            &mut slot,
            network,
            "ClaimBridgeDeposit",
            json!({ "claimId": claim_id }),
            tor.clone(),
        )?;
        if let Some(session) = claiming
            && session.matches_claim(&reply)
        {
            record_aztec_handoff_settlement(
                &dir,
                &session,
                AztecClaimUpdate::Report(&reply),
                Utc::now(),
            )
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        }
        drop(slot);
        self.aztec_refresh_balances(network, tor, true, false)?;
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_grant_authwit(
        &self,
        network: AztecNetwork,
        caller_address: &str,
        action_label: &str,
        ttl_secs: u64,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_op_and_refresh(
            network,
            "GrantAuthWit",
            json!({
                "callerAddress": caller_address.trim(),
                "actionLabel": action_label.trim(),
                "ttlSecs": ttl_secs.clamp(60, 86_400),
            }),
            [false, false, true],
        )
    }

    pub fn aztec_revoke_authwit(
        &self,
        network: AztecNetwork,
        authwit_id: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        self.aztec_op_and_refresh(
            network,
            "RevokeAuthWit",
            json!({ "id": authwit_id.trim() }),
            [false, false, true],
        )
    }

    pub fn aztec_export_backup(
        &self,
        network: AztecNetwork,
        passphrase: &str,
        out_path: &Path,
    ) -> Result<PathBuf, ServiceError> {
        check_backup_args(passphrase, out_path, "backup output path")?;
        let tor = self.require_aztec_unlocked(network, false)?;
        let res = self.call_aztec_helper_op(
            network,
            "ExportBackup",
            json!({ "passphrase": passphrase }),
            tor,
        )?;
        let bytes = serde_json::to_vec_pretty(&res)
            .map_err(|e| ServiceError::Worker(format!("Failed serializing backup: {e}")))?;
        write_owner_only_atomically(out_path, &bytes)
            .map_err(|e| ServiceError::Worker(format!("Failed writing 0600 .cloakaztec: {e}")))?;
        Ok(out_path.to_path_buf())
    }

    pub fn aztec_restore_backup(
        &self,
        network: AztecNetwork,
        passphrase: &str,
        backup_path: &Path,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        check_backup_args(passphrase, backup_path, "backup path")?;
        let raw = read_bounded_regular_file_if_present(
            backup_path,
            MAX_BACKUP_FILE_BYTES,
            ".cloakaztec backup",
        )
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read backup: {e}")))?
        .ok_or_else(|| ServiceError::ExecutionBlocked("Backup file not found.".into()))?;
        self.aztec_open_with_db(
            network,
            "RestoreBackup",
            &[
                ("passphrase", json!(passphrase)),
                ("envelopeBase64", json!(encode_standard_base64(&raw))),
            ],
            [false, true, false],
        )
    }

    fn aztec_tor_resolver(&self, missing_msg: &str) -> Result<TorSocksResolver, ServiceError> {
        let tor = self
            .require_aztec_unlocked(AztecNetwork::Testnet, true)?
            .ok_or_else(|| ServiceError::ExecutionBlocked(missing_msg.into()))?;
        Ok(TorSocksResolver::new(Some(tor)))
    }

    pub fn aztec_resolve_zkmoney_handle(
        &self,
        raw_handle: &str,
    ) -> Result<ZkMoneyHandleLookup, ServiceError> {
        let tor = self.aztec_tor_resolver("Tor is required for zk.money handle lookup.")?;
        self.runtime_bridge()
            .block_on(resolve_zkmoney_handle_tor(&tor, raw_handle, None))
            .map_err(ServiceError::Worker)
    }

    pub fn aztec_verify_oxide_enclave(&self) -> Result<ZkMoneyOxideVerification, ServiceError> {
        let tor =
            self.aztec_tor_resolver("Tor is required for Oxide AWS Nitro PCR0 verification.")?;
        let verified = self
            .runtime_bridge()
            .block_on(verify_oxide_enclave_and_portal_tor(&tor, None))
            .map_err(ServiceError::Worker)?;
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        slot.oxide = Some(verified.clone());
        self.persist_aztec_status_from_slot(&slot);
        Ok(verified)
    }

    pub fn aztec_inspect_zkmoney_link(
        &self,
        url: &str,
    ) -> Result<ZkMoneyInspectedLink, ServiceError> {
        inspect_zkmoney_url(url).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Link is not a valid wallet.zk.money/request# or /paylink# URL.".into(),
            )
        })
    }

    pub fn aztec_quote_zkmoney_funding(
        &self,
        asset: ZkMoneyFundingAsset,
        amount_decimal: &str,
    ) -> Result<ZkMoneyFundingQuote, ServiceError> {
        let cap = self
            .aztec_runtime
            .lock()
            .ok()
            .and_then(|s| s.oxide.as_ref()?.portal_tx_cap_atomic.clone());
        ZkMoneyFundingQuote::evaluate(asset, amount_decimal, cap.as_deref())
            .map_err(ServiceError::ExecutionBlocked)
    }

    pub fn aztec_encode_request_link(
        &self,
        requester_tag: &str,
        amount_atomic: u128,
        symbol: &str,
        decimals: u8,
        note: Option<&str>,
        network: AztecNetwork,
    ) -> Result<String, ServiceError> {
        let addr = self
            .aztec_runtime
            .lock()
            .ok()
            .and_then(|s| s.account_address.clone());
        encode_v3_request_link(
            requester_tag,
            amount_atomic,
            symbol,
            decimals,
            note,
            network.helper_network_arg(),
            addr.as_deref(),
            None,
        )
        .ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Invalid tag or amount for zk.money v3 request link.".into(),
            )
        })
    }

    pub fn aztec_companion_summary(&self) -> AztecCompanionSummary {
        let dir = self.data_dir();
        let (locked, profile, offline, _, _) = self.wallet_posture_meta();
        let online = !offline && profile != SecurityProfile::LocalOnly;
        let (tor_available, helper_staged) = (
            probe_private_funds_tor_socks(&dir).is_some(),
            locate_aztec_helper_binary(&dir).is_some(),
        );
        let (network, pxe_ready) = self
            .aztec_runtime
            .lock()
            .map(|s| (s.network, s.child.is_some() && s.account_open))
            .unwrap_or((AztecNetwork::Testnet, false));
        let pending = load_aztec_handoff_journal_read_only(&dir)
            .map(|j| pending_handoff_count(&j.sessions, Utc::now().timestamp()))
            .unwrap_or(0);
        let status = companion_status_label(online, locked, helper_staged, pxe_ready);
        AztecCompanionSummary {
            status: status.into(),
            network: network.wire_name().into(),
            is_preview_network: network.is_preview(),
            pxe_ready,
            tor_posture: if online && tor_available {
                "connected"
            } else {
                "offline"
            }
            .into(),
            shielded_balance_text: None,
            revolut_rail_enabled: online && tor_available && helper_staged && !locked,
            pending_handoff_count: pending,
        }
    }

    pub fn aztec_create_handoff(
        &self,
        req: &AztecZkTlsCreateRequest,
        desktop_fp: &str,
    ) -> Result<AztecZkTlsHandoffSession, ServiceError> {
        let net = AztecNetwork::parse(&req.network).unwrap_or(AztecNetwork::Testnet);
        let tor = self.require_aztec_unlocked(net, true)?;
        let recipient = self
            .aztec_runtime
            .lock()
            .ok()
            .and_then(|s| s.account_address.clone());
        create_aztec_handoff_in_journal(
            &self.data_dir(),
            req,
            desktop_fp,
            recipient.as_deref(),
            tor.is_some(),
            Utc::now(),
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))
    }

    pub fn aztec_submit_handoff_proof(
        &self,
        submission: &AztecZkTlsProofSubmission,
        verify_cfg: &ZkTlsVerifyConfig,
    ) -> Result<AztecZkTlsHandoffSession, ServiceError> {
        let tor = self.require_aztec_unlocked(AztecNetwork::Testnet, true)?;
        let (session, _) = submit_aztec_handoff_proof_in_journal(
            &self.data_dir(),
            submission,
            verify_cfg,
            tor.is_some(),
            Utc::now(),
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        Ok(session)
    }

    pub fn aztec_approve_and_settle_handoff(
        &self,
        session_id: &str,
        presence: &PresenceEvidence,
    ) -> Result<AztecZkTlsHandoffSession, ServiceError> {
        let dir = self.data_dir();
        let journal = load_aztec_handoff_journal_read_only(&dir)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        let session = journal
            .sessions
            .iter()
            .find(|s| s.session_id.eq_ignore_ascii_case(session_id))
            .ok_or_else(|| ServiceError::ExecutionBlocked("Handoff session not found.".into()))?;
        let net = AztecNetwork::parse(&session.network)
            .ok_or_else(|| ServiceError::ExecutionBlocked("Unknown Aztec network.".into()))?;
        let tor = self.require_aztec_unlocked(net, true)?;
        if !session.local_proof_verified
            || session.effective_status(Utc::now().timestamp())
                != AztecZkTlsStatus::AwaitingDesktopApproval
        {
            return Err(ServiceError::ExecutionBlocked(
                "This handoff is not awaiting approval.".into(),
            ));
        }
        // A stale slot can outlive its helper. Verify the open account before consuming approval.
        let account = {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            let account = slot.bridge_account(net)?.to_owned();
            let check =
                self.request_aztec_helper(&mut slot, net, "Balances", json!({}), tor.clone())?;
            if !session.can_approve_for(&account)
                || check["accountAddress"].as_str() != Some(account.as_str())
            {
                return Err(ServiceError::ExecutionBlocked(
                    "Reopen the original Aztec account.".into(),
                ));
            }
            account
        };
        let live_posture = self.verify_owner_presence(
            presence,
            "Fresh verified OS owner presence is required to settle a Revolut zkTLS handoff.",
        )?;
        let now = Utc::now();
        let live_policy = resolve_live_policy_for_mutation(&dir, live_posture, now)
            .map_err(ServiceError::ExecutionBlocked)?;
        let intent = AztecZkTlsApprovalIntent {
            session_id: session.session_id.clone(),
            network: session.network.clone(),
            intent_hash: session.intent_hash.clone(),
            proof_commitment: session.proof_commitment.clone().unwrap_or_default(),
            nullifier_hash: session.nullifier_hash.clone().unwrap_or_default(),
            fiat_currency: session.fiat_currency,
            fiat_amount_minor: session.fiat_amount_minor,
            max_cost_micro_usd: (session.fiat_amount_minor.max(0) as u64).saturating_mul(10_000),
        };
        let binding = mint_aztec_handoff_approval_binding(
            &dir,
            &intent,
            &live_policy,
            self.owner_principal_id,
            &self.device_id,
            300,
            now,
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        let tor = self.check_aztec_fence(
            net,
            true,
            live_posture.service_generation,
            live_posture.policy_epoch,
        )?;
        if slot.bridge_account(net)? != account {
            return Err(ServiceError::ExecutionBlocked(
                "The Aztec account changed. Review the handoff again.".into(),
            ));
        }
        let proving = approve_aztec_handoff_in_journal(
            &dir,
            session_id,
            &account,
            &binding,
            &live_policy,
            tor.is_some(),
            Utc::now(),
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        let tor = self.check_aztec_fence(
            net,
            true,
            live_posture.service_generation,
            live_posture.policy_epoch,
        )?;
        let prepared = self.request_aztec_helper(
            &mut slot,
            net,
            "PrepareBridgeDeposit",
            json!({
                "symbol": "OXDAI",
                "amountAtomic": (proving.fiat_amount_minor.max(1) as u128 * 10u128.pow(16)).to_string(),
                "handoffSessionId": proving.session_id,
                "nullifierHash": proving.nullifier_hash,
            }),
            tor,
        )?;
        record_aztec_handoff_settlement(
            &dir,
            &proving,
            AztecClaimUpdate::Prepared(&prepared),
            Utc::now(),
        )
        .map_err(|e| ServiceError::Worker(e.to_string()))
    }

    pub fn aztec_decline_handoff(
        &self,
        session_id: &str,
    ) -> Result<AztecZkTlsHandoffSession, ServiceError> {
        if self.wallet_posture_meta().0 {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before declining Aztec handoffs.".into(),
            ));
        }
        decline_aztec_handoff_in_journal(&self.data_dir(), session_id, Utc::now())
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))
    }

    pub fn handle_companion_aztec_request(
        &self,
        operation: &str,
        session_id: Option<&str>,
        raw_payload: Option<&Value>,
        desktop_fp: Option<&str>,
    ) -> (u16, Vec<u8>) {
        fn reply_json<T: Serialize>(code: u16, val: T) -> (u16, Vec<u8>) {
            (
                code,
                serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec()),
            )
        }
        fn parse_body<T: serde::de::DeserializeOwned>(raw: Option<&Value>) -> Option<T> {
            serde_json::from_value(raw?.clone()).ok()
        }
        let err = |code: u16, e: &str, msg: String| {
            reply_json(code, json!({ "error": e, "message": msg }))
        };
        let (summary, dir) = (self.aztec_companion_summary(), self.data_dir());
        match operation {
            "aztec-handoffs-list" => {
                let handoffs = load_aztec_handoff_journal_read_only(&dir)
                    .map(|j| j.sessions)
                    .unwrap_or_default();
                reply_json(
                    200,
                    AztecZkTlsHandoffListResponse {
                        handoffs,
                        network: summary.network,
                        is_preview_network: summary.is_preview_network,
                        pxe_ready: summary.pxe_ready,
                        tor_posture: summary.tor_posture,
                        revolut_rail_enabled: summary.revolut_rail_enabled,
                    },
                )
            }
            "aztec-handoff-get" => {
                let Some(sid) = session_id else {
                    return err(400, "invalid_request", "Missing sessionId.".into());
                };
                match load_aztec_handoff_journal_read_only(&dir)
                    .ok()
                    .and_then(|j| {
                        j.sessions
                            .into_iter()
                            .find(|s| s.session_id.eq_ignore_ascii_case(sid))
                    }) {
                    Some(s) => reply_json(200, s),
                    None => err(404, "not_found", "Aztec handoff session not found.".into()),
                }
            }
            "aztec-handoff-create" => {
                let Some(fp) = desktop_fp else {
                    return err(
                        400,
                        "pairing_required",
                        "Pair Regents Mobile before creating an Aztec handoff QR.".into(),
                    );
                };
                let Some(req) = parse_body::<AztecZkTlsCreateRequest>(raw_payload) else {
                    return err(
                        400,
                        "invalid_request",
                        "Invalid Aztec handoff create payload.".into(),
                    );
                };
                match self.aztec_create_handoff(&req, fp) {
                    Ok(created) => reply_json(201, created),
                    Err(e) => err(400, "handoff_create_failed", e.to_string()),
                }
            }
            "aztec-handoff-proof" => {
                let Some(mut sub) = parse_body::<AztecZkTlsProofSubmission>(raw_payload) else {
                    return err(
                        400,
                        "invalid_request",
                        "Invalid Aztec zkTLS proof submission payload.".into(),
                    );
                };
                if let Some(sid) = session_id {
                    if sub.session_id.is_empty() {
                        sub.session_id = sid.to_owned();
                    } else if !sub.session_id.eq_ignore_ascii_case(sid) {
                        return err(
                            400,
                            "session_mismatch",
                            "Path sessionId does not match proof submission sessionId.".into(),
                        );
                    }
                }
                match self.aztec_submit_handoff_proof(&sub, &ZkTlsVerifyConfig::default()) {
                    Ok(updated) => reply_json(200, updated),
                    Err(e) => err(422, "zktls_verification_failed", e.to_string()),
                }
            }
            _ => err(
                404,
                "unknown_operation",
                format!("Unsupported op '{operation}'."),
            ),
        }
    }
}

#[cfg(not(feature = "pack-private-crypto"))]
#[derive(Default)]
pub(crate) struct AztecRuntimeSlot {
    pub(crate) network: AztecNetwork,
    pub(crate) account_open: bool,
    pub(crate) balances: Vec<AztecTokenBalanceView>,
}

#[cfg(not(feature = "pack-private-crypto"))]
impl AztecRuntimeSlot {
    pub(crate) fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }

    pub(crate) fn is_running(&self) -> bool {
        false
    }
}

#[cfg(not(feature = "pack-private-crypto"))]
impl DesktopService {
    pub fn teardown_aztec_runtime(&self, _reason: &str) {}

    pub fn aztec_companion_summary(&self) -> AztecCompanionSummary {
        AztecCompanionSummary {
            status: "pack_unavailable".into(),
            network: AztecNetwork::Testnet.wire_name().into(),
            is_preview_network: true,
            pxe_ready: false,
            tor_posture: "offline".into(),
            shielded_balance_text: None,
            revolut_rail_enabled: false,
            pending_handoff_count: 0,
        }
    }

    pub fn handle_companion_aztec_request(
        &self,
        _operation: &str,
        _session_id: Option<&str>,
        _raw_payload: Option<&Value>,
        _desktop_fp: Option<&str>,
    ) -> (u16, Vec<u8>) {
        let body = json!({
            "error": "pack_unavailable",
            "message": "Private Crypto pack is not installed in this build."
        });
        (
            501,
            serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec()),
        )
    }
}
