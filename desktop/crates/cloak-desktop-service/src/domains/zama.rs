//! `Private → Zama` (Sepolia v1 & audited networks) desktop service domain.
//! Host-owned secp256k1 keys sealed per address (original `wallet-key.enc` preserved intact),
//! zero-network 3-OS confined `zama-worker`, volatile-only decrypted balances, host EIP-712 +
//! EIP-1559 signing with fresh OS presence and `ApprovalBindingV3`, and Tor-routed RPC.

use std::collections::BTreeMap;
#[cfg(feature = "pack-private-crypto")]
use std::fs;
#[cfg(feature = "pack-private-crypto")]
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(feature = "pack-private-crypto")]
use chrono::Utc;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::TorSocksResolver;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::integration_kit::{TypedStore, classify_tx_receipt_status, strip_0x};
#[cfg(feature = "pack-private-crypto")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::taskmarket::{EvmSecp256k1Signer, PaymentSigner};
#[cfg(feature = "pack-private-crypto")]
use cloak_core::zama::{
    ZamaAccessGrantRequest, ZamaApprovalIntent, ZamaBrokerHttpRequest, ZamaEndpointRole,
    ZamaExecuteRequest, ZamaOperationPhase, ZamaOperationRecord, ZamaProposalStatus,
    ZamaSignEip1559Request, ZamaSigningPosture, ZamaTokenObserverPolicy,
    ZamaUserDecryptSignRequest, advance_unwrap_to_ready_to_finish, complete_unwrap_finalization,
    encode_exact_erc20_approve_calldata, encode_zama_acl_delegate_calldata,
    encode_zama_acl_revoke_calldata, encode_zama_set_operator_calldata, evaluate_zama_egress,
    execute_verified_zama_action, execute_zama_broker_http,
    journal::{reconcile_zama_interrupted_on_startup, record_zama_operation},
    load_zama_journal_read_only, manage_zama_access_grant, persist_verified_wrapper,
    prepare_zama_approval_review, reconcile_zama_operation_receipt, sign_zama_eip1559_tx,
    sign_zama_user_decrypt_eip712, update_zama_proposal_status, validate_evm_address,
    zama_eth_rpc_call,
};
use cloak_core::zama::{
    ZamaDeploymentSnapshot, ZamaEgressDecision, ZamaJournal, ZamaNetwork, ZamaOperationKind,
    reviewed_zama_deployment,
};
#[cfg(feature = "pack-private-crypto")]
use cloak_pack_private_crypto::zama::{
    decode_observer_reply, decode_wrapper_registry_reply, encode_abi_addr_call,
    extract_prepared_tx_fields, parse_endpoint_role, parse_rpc_hex_u128, zama_data_digest,
    zama_key_file,
};
#[cfg(feature = "pack-private-crypto")]
use rand::RngCore;
use serde::{Deserialize, Serialize};
#[cfg(feature = "pack-private-crypto")]
use serde_json::{Value, json};
#[cfg(feature = "pack-private-crypto")]
use uuid::Uuid;

#[cfg(feature = "pack-private-crypto")]
use crate::domains::runtime_packs::select_private_runtime_pack_root;
#[cfg(feature = "pack-private-crypto")]
use crate::domains::types::{PresenceEvidence, ServiceError};
#[cfg(feature = "pack-private-crypto")]
use crate::domains::wallet_review::confined_worker::{
    ConfinedStdioChild, ConfinedWorkerSpec, WorkerFrameAction, load_sealed_secret_string,
    parse_broker_headers, run_confined_json_rpc, seal_secret_string,
    spawn_confined_zero_net_worker, worker_reply_err,
};
#[cfg(feature = "pack-private-crypto")]
use crate::domains::wallet_review::custody_bridge::{ZeroizingText, probe_private_funds_tor_socks};
#[cfg(all(feature = "pack-private-crypto", debug_assertions))]
use crate::domains::wallet_review::is_regular_non_symlink;
use crate::service::DesktopService;

#[cfg(feature = "pack-private-crypto")]
const ZAMA_WALLET_KEY_FILE: &str = "zama/wallet-key.enc";
#[cfg(feature = "pack-private-crypto")]
const ZAMA_WALLET_KEY_AAD: &[u8] = b"regents-cloak/zama-wallet-key/v1";
#[cfg(feature = "pack-private-crypto")]
const ZAMA_RELAYER_KEY_FILE: &str = "zama/relayer-key.enc";
#[cfg(feature = "pack-private-crypto")]
const ZAMA_RELAYER_KEY_AAD: &[u8] = b"regents-cloak/zama-relayer-key/v1";
#[cfg(feature = "pack-private-crypto")]
const ZAMA_WALLET_META_FILE: &str = "zama/wallet-meta.json";
#[cfg(feature = "pack-private-crypto")]
const MAX_WORKER_LINE_BYTES: usize = 4 * 1024 * 1024;
#[cfg(feature = "pack-private-crypto")]
const MAX_SUBCALLS_PER_OP: usize = 24;

#[cfg(feature = "pack-private-crypto")]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ZamaWalletMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wallet_address: Option<String>,
    #[serde(default)]
    is_watch_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaServiceSnapshot {
    pub network: ZamaNetwork,
    pub wallet_address: Option<String>,
    pub is_watch_only: bool,
    pub saved_signers: Vec<String>,
    pub has_original_signer: bool,
    pub has_relayer_api_key: bool,
    pub worker_staged: bool,
    pub deployment: ZamaDeploymentSnapshot,
    pub egress: ZamaEgressDecision,
    pub journal: ZamaJournal,
    pub volatile_balances: BTreeMap<String, String>,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

#[derive(Debug, Clone)]
pub struct ZamaActionRequest {
    pub network: ZamaNetwork,
    pub kind: ZamaOperationKind,
    pub asset_symbol: String,
    pub wrapper_address: String,
    pub underlying_token_address: Option<String>,
    pub recipient_or_target: String,
    pub amount_atomic: String,
    pub max_fee_wei: String,
    pub expiry_unix: Option<u64>,
    pub source_proposal_id: Option<String>,
    pub existing_op_id: Option<String>,
}

#[cfg(feature = "pack-private-crypto")]
#[derive(Default)]
pub(crate) struct ZamaRuntimeSlot {
    child: Option<ConfinedStdioChild>,
    next_id: u64,
    volatile_balances: BTreeMap<(String, String), String>,
}

#[cfg(feature = "pack-private-crypto")]
impl ZamaRuntimeSlot {
    pub(crate) fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }
    pub(crate) fn is_running(&self) -> bool {
        self.child.is_some()
    }
    fn teardown(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.write_line(
                br#"{"id":999999,"op":"lock_session","params":{}}"#,
                "Zama worker",
            );
            c.terminate();
        }
        for (_, mut v) in std::mem::take(&mut self.volatile_balances) {
            std::mem::take(&mut v).into_bytes().fill(0);
        }
    }
}

#[cfg(feature = "pack-private-crypto")]
impl Drop for ZamaRuntimeSlot {
    fn drop(&mut self) {
        self.teardown();
    }
}

#[cfg(feature = "pack-private-crypto")]
fn locate_zama_worker_pair(data_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let node_name = format!("node{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().ok();
    if let Some(base) =
        select_private_runtime_pack_root(data_dir, exe.as_deref(), "anon_funds_zama")
    {
        return Some((base.join(&node_name), base.join("worker/src/worker.mjs")));
    }
    #[cfg(debug_assertions)]
    if let (Ok(n), Ok(w)) = (
        std::env::var("CLOAK_ZAMA_NODE_BIN"),
        std::env::var("CLOAK_ZAMA_WORKER_SCRIPT"),
    ) {
        let (np, wp) = (PathBuf::from(n.trim()), PathBuf::from(w.trim()));
        if is_regular_non_symlink(&np) && is_regular_non_symlink(&wp) {
            return Some((np, wp));
        }
    }
    None
}

#[cfg(feature = "pack-private-crypto")]
fn zama_meta_store(data_dir: &Path) -> TypedStore<ZamaWalletMeta> {
    TypedStore::new(data_dir.join(ZAMA_WALLET_META_FILE))
}

#[cfg(feature = "pack-private-crypto")]
fn load_zama_wallet_meta(data_dir: &Path) -> ZamaWalletMeta {
    zama_meta_store(data_dir)
        .load_read_only()
        .unwrap_or_default()
}

#[cfg(feature = "pack-private-crypto")]
fn saved_zama_signers(data_dir: &Path) -> Vec<String> {
    let mut addresses = Vec::new();
    if let Ok(files) = fs::read_dir(data_dir.join("zama")) {
        for file in files.flatten() {
            let name = file.file_name();
            if let Some(addr) = name
                .to_str()
                .and_then(|n| n.strip_prefix("wallet-")?.strip_suffix(".enc"))
                && validate_evm_address(addr, "walletAddress").is_ok()
                && file.file_type().is_ok_and(|t| t.is_file())
            {
                addresses.push(addr.to_owned());
            }
        }
    }
    addresses.sort();
    addresses
}

#[cfg(feature = "pack-private-crypto")]
fn zama_selected_signer(data_dir: &Path, expected: &str) -> Result<String, ServiceError> {
    let meta = load_zama_wallet_meta(data_dir);
    if !meta.is_watch_only
        && let Some(address) = meta.wallet_address
        && address.eq_ignore_ascii_case(expected)
    {
        return Ok(address);
    }
    Err(ServiceError::ExecutionBlocked(
        "Zama signing account changed. Refresh and review the selected account.".into(),
    ))
}

#[cfg(feature = "pack-private-crypto")]
fn load_zama_signer(
    data_dir: &Path,
    expected: Option<&str>,
) -> Result<(String, ZeroizingText), ServiceError> {
    let path = expected
        .map(|a| validate_evm_address(a, "walletAddress"))
        .transpose()
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?
        .map(|a| zama_key_file(&a))
        .filter(|p| data_dir.join(p).is_file())
        .unwrap_or_else(|| ZAMA_WALLET_KEY_FILE.to_owned());
    let key = load_sealed_secret_string(data_dir, &path, ZAMA_WALLET_KEY_AAD, "Zama secret")?
        .ok_or_else(|| {
            ServiceError::ExecutionBlocked("The Zama signing key is unavailable.".into())
        })?;
    let key = ZeroizingText::new(key);
    let address = EvmSecp256k1Signer::from_private_key_hex(key.to_string())
        .map_err(|_| {
            ServiceError::ExecutionBlocked("Could not open this Zama signing key.".into())
        })?
        .payer_address()
        .to_owned();
    if expected.is_some_and(|a| !address.eq_ignore_ascii_case(a)) {
        return Err(ServiceError::ExecutionBlocked(
            "The saved key does not match this Zama account.".into(),
        ));
    }
    Ok((address, key))
}

#[cfg(feature = "pack-private-crypto")]
struct ZamaLiveEnv {
    profile: SecurityProfile,
    offline: bool,
    tor_proxy: Option<String>,
    has_relayer: bool,
    egress: ZamaEgressDecision,
}

#[cfg(feature = "pack-private-crypto")]
impl ZamaLiveEnv {
    fn signing_posture(&self) -> ZamaSigningPosture<'_> {
        ZamaSigningPosture {
            profile: self.profile,
            offline_enforced: self.offline,
            prefer_tor: self.egress.use_tor,
            tor_socks_proxy: self.tor_proxy.as_deref(),
            has_user_relayer_api_key: self.has_relayer,
        }
    }

    fn rpc(
        &self,
        svc: &DesktopService,
        tor: &TorSocksResolver,
        rpc_url: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, ServiceError> {
        svc.runtime_bridge()
            .block_on(zama_eth_rpc_call(
                tor,
                rpc_url,
                self.egress.use_tor,
                method,
                params,
            ))
            .map_err(ServiceError::Worker)
    }
}

#[cfg(feature = "pack-private-crypto")]
impl DesktopService {
    fn zama_env_state(&self, network: ZamaNetwork) -> (PathBuf, bool, u64, u64, ZamaLiveEnv) {
        let dir = self.data_dir();
        let (locked, profile, offline, sgen, epoch) = self.wallet_posture_meta();
        let tor_proxy = probe_private_funds_tor_socks(&dir);
        let has_relayer = dir.join(ZAMA_RELAYER_KEY_FILE).is_file();
        let egress = evaluate_zama_egress(
            profile,
            offline || locked,
            tor_proxy.is_some(),
            tor_proxy.as_deref(),
            network,
            has_relayer,
        );
        (
            dir,
            locked,
            sgen,
            epoch,
            ZamaLiveEnv {
                profile,
                offline,
                tor_proxy,
                has_relayer,
                egress,
            },
        )
    }

    pub fn reconcile_zama_on_startup(&self) {
        if let Err(err) = reconcile_zama_interrupted_on_startup(&self.data_dir(), Utc::now()) {
            eprintln!("Cloak could not finish Zama startup recovery ({err}). Review pending ops.");
        }
    }

    pub fn teardown_zama_runtime(&self, _reason: &str) {
        if let Ok(mut slot) = self.zama_runtime.lock() {
            slot.teardown();
        }
    }

    pub fn zama_snapshot(&self, network: ZamaNetwork) -> ZamaServiceSnapshot {
        let (dir, locked, sgen, epoch, env) = self.zama_env_state(network);
        let meta = if locked {
            ZamaWalletMeta::default()
        } else {
            load_zama_wallet_meta(&dir)
        };
        let volatile_balances = if locked || meta.is_watch_only {
            BTreeMap::new()
        } else {
            self.zama_runtime
                .lock()
                .map(|s| {
                    s.volatile_balances
                        .iter()
                        .filter(|((acct, _), _)| meta.wallet_address.as_ref() == Some(acct))
                        .map(|((_, w), bal)| (w.clone(), bal.clone()))
                        .collect()
                })
                .unwrap_or_default()
        };
        ZamaServiceSnapshot {
            network,
            wallet_address: meta.wallet_address,
            is_watch_only: meta.is_watch_only,
            saved_signers: if locked {
                Vec::new()
            } else {
                saved_zama_signers(&dir)
            },
            has_original_signer: !locked && dir.join(ZAMA_WALLET_KEY_FILE).is_file(),
            has_relayer_api_key: env.has_relayer,
            worker_staged: locate_zama_worker_pair(&dir).is_some(),
            deployment: reviewed_zama_deployment(network),
            egress: env.egress,
            journal: load_zama_journal_read_only(&dir).unwrap_or_default(),
            volatile_balances,
            service_generation: sgen,
            policy_epoch: epoch,
        }
    }

    fn select_zama_wallet(
        &self,
        address: String,
        watch_only: bool,
        new_key: Option<&str>,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        self.lock_inner().require_wallet_unlocked()?;
        let dir = self.data_dir();
        let save_err = |e: std::io::Error| {
            ServiceError::Worker(format!("Could not select the Zama wallet: {e}"))
        };
        zama_meta_store(&dir).mutate_typed(
            |meta| {
                // Serialize selection and key creation. Never replace an existing key.
                if let Some(key) = new_key {
                    let path = zama_key_file(&address);
                    if dir.join(&path).try_exists().map_err(save_err)? {
                        load_zama_signer(&dir, Some(&address))?;
                    } else {
                        seal_secret_string(
                            &dir,
                            "zama",
                            &path,
                            ZAMA_WALLET_KEY_AAD,
                            key,
                            "Zama secret",
                        )?;
                    }
                }
                (meta.wallet_address, meta.is_watch_only) = (Some(address), watch_only);
                Ok((true, ()))
            },
            save_err,
            save_err,
        )?;
        Ok(self.zama_snapshot(ZamaNetwork::Sepolia))
    }

    pub fn zama_create_wallet(&self) -> Result<ZamaServiceSnapshot, ServiceError> {
        self.lock_inner().require_wallet_unlocked()?;
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        let key = ZeroizingText::new(format!("0x{}", hex::encode(raw)));
        raw.fill(0);
        self.zama_import_wallet(&key)
    }

    pub fn zama_import_wallet(
        &self,
        raw_private_key: &str,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        self.lock_inner().require_wallet_unlocked()?;
        let key = raw_private_key.trim();
        let signer = EvmSecp256k1Signer::from_private_key_hex(key.to_owned())
            .map_err(|_| ServiceError::ExecutionBlocked("Invalid Zama signing key.".into()))?;
        self.select_zama_wallet(signer.payer_address().to_owned(), false, Some(key))
    }

    pub fn zama_select_signing_wallet(
        &self,
        address: Option<&str>,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        self.lock_inner().require_wallet_unlocked()?;
        let (addr, _) = load_zama_signer(&self.data_dir(), address)?;
        self.select_zama_wallet(addr, false, None)
    }

    pub fn zama_set_watch_only_wallet(
        &self,
        address: &str,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let valid = validate_evm_address(address, "walletAddress")
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        self.select_zama_wallet(valid, true, None)
    }

    pub fn zama_clear_watch_only_wallet(&self) -> Result<ZamaServiceSnapshot, ServiceError> {
        self.lock_inner().require_wallet_unlocked()?;
        let dir = self.data_dir();
        let save_err = |e: std::io::Error| {
            ServiceError::Worker(format!("Could not remove the watch-only Zama address: {e}"))
        };
        zama_meta_store(&dir).mutate_typed(
            |meta| {
                if !meta.is_watch_only {
                    return Err(ServiceError::ExecutionBlocked(
                        "No watch-only Zama address is active.".into(),
                    ));
                }
                (meta.wallet_address, meta.is_watch_only) = (None, false);
                Ok((true, ()))
            },
            save_err,
            save_err,
        )?;
        Ok(self.zama_snapshot(ZamaNetwork::Sepolia))
    }

    pub fn zama_save_relayer_api_key(&self, api_key: &str) -> Result<(), ServiceError> {
        let (dir, trimmed) = (self.data_dir(), api_key.trim());
        if trimmed.is_empty() {
            let _ = fs::remove_file(dir.join(ZAMA_RELAYER_KEY_FILE));
            return Ok(());
        }
        seal_secret_string(
            &dir,
            "zama",
            ZAMA_RELAYER_KEY_FILE,
            ZAMA_RELAYER_KEY_AAD,
            trimmed,
            "Zama secret",
        )
    }

    fn zama_live_egress(&self, network: ZamaNetwork) -> Result<ZamaLiveEnv, ServiceError> {
        self.zama_live_egress_with_fence(network)
            .map(|(env, _, _)| env)
    }

    fn zama_live_egress_with_fence(
        &self,
        network: ZamaNetwork,
    ) -> Result<(ZamaLiveEnv, u64, u64), ServiceError> {
        let (_, locked, sgen, epoch, env) = self.zama_env_state(network);
        if locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before running Zama operations.".into(),
            ));
        }
        if !env.egress.allowed {
            return Err(ServiceError::ExecutionBlocked(
                env.egress
                    .reason
                    .unwrap_or_else(|| "Zama operation blocked by live security posture.".into()),
            ));
        }
        Ok((env, sgen, epoch))
    }

    fn check_zama_fence(
        &self,
        network: ZamaNetwork,
        expected_gen: u64,
        expected_epoch: u64,
    ) -> Result<ZamaLiveEnv, ServiceError> {
        let (env, sgen, epoch) = self.zama_live_egress_with_fence(network)?;
        if (sgen, epoch) != (expected_gen, expected_epoch) {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: expected_epoch,
                got_rev: epoch,
                expected_gen,
                got_gen: sgen,
            });
        }
        Ok(env)
    }

    fn call_zama_worker_op(
        &self,
        network: ZamaNetwork,
        op: &str,
        params: Value,
    ) -> Result<Value, ServiceError> {
        let dir = self.data_dir();
        let (env, sgen, epoch) = self.zama_live_egress_with_fence(network)?;
        let dep = reviewed_zama_deployment(network);
        let (node_bin, worker_script) = locate_zama_worker_pair(&dir).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Install the SHA-256-verified anon_funds_zama runtime pack first.".into(),
            )
        })?;
        let tor = TorSocksResolver::new(env.tor_proxy.clone());
        let relayer_key = load_sealed_secret_string(
            &dir,
            ZAMA_RELAYER_KEY_FILE,
            ZAMA_RELAYER_KEY_AAD,
            "Zama secret",
        )?;

        let mut slot = self.zama_runtime.lock().unwrap_or_else(|e| e.into_inner());
        if slot.child.is_none() {
            let canon = fs::canonicalize(&worker_script)
                .map_err(|e| ServiceError::ExecutionBlocked(format!("canonicalize worker: {e}")))?;
            slot.child = Some(
                spawn_confined_zero_net_worker(&ConfinedWorkerSpec {
                    label: "Zama worker",
                    pack_name: "anon_funds_zama",
                    executable: &node_bin,
                    extra_verified_files: &[&worker_script],
                    args: vec!["--no-warnings".into(), canon.to_string_lossy().into_owned()],
                    writable_dir: None,
                    allow_macos_fork: false,
                    linux_empty_scratch_name: Some("cloak-zama-empty"),
                    win_max_processes: 1,
                    win_max_memory_bytes: 512 * 1024 * 1024,
                    win_allow_dynamic_code: true,
                })
                .map_err(ServiceError::ExecutionBlocked)?,
            );
        }
        slot.next_id = slot.next_id.saturating_add(1);
        let req = json!({
            "id": slot.next_id,
            "opId": format!("zama-{}", Uuid::new_v4().simple()),
            "op": op,
            "params": params,
        });
        let Some(child) = slot.child.as_mut() else {
            return Err(ServiceError::Worker("Zama worker is not running.".into()));
        };
        let mut subcalls = 0usize;
        let res =
            run_confined_json_rpc(child, "Zama worker", MAX_WORKER_LINE_BYTES, &req, |frame| {
                let id = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                match frame.get("type").and_then(Value::as_str).unwrap_or("") {
                    "broker_http" => {
                        let live_env = match self.check_zama_fence(network, sgen, epoch) {
                            Ok(env) => env,
                            Err(err) => return WorkerFrameAction::TeardownErr(err.to_string()),
                        };
                        subcalls += 1;
                        if subcalls > MAX_SUBCALLS_PER_OP {
                            return WorkerFrameAction::TeardownErr(
                                "Zama worker exceeded broker subcall cap.".into(),
                            );
                        }
                        let role_str = frame.get("role").and_then(Value::as_str).unwrap_or("");
                        let Some(role) = parse_endpoint_role(role_str) else {
                            return WorkerFrameAction::Reply(worker_reply_err(
                                "broker_http_reply",
                                id,
                                "invalid_role",
                                format!("Unknown role '{role_str}'"),
                            ));
                        };
                        let pinned = match role {
                            ZamaEndpointRole::ChainRpc => dep.default_chain_rpc_url.as_str(),
                            ZamaEndpointRole::FheCoprocessorRpc => dep.default_fhe_rpc_url.as_str(),
                            ZamaEndpointRole::RelayerApi => dep.default_relayer_url.as_str(),
                        };
                        let headers = parse_broker_headers(frame);
                        let reply = match self.runtime_bridge().block_on(execute_zama_broker_http(
                            &tor,
                            &ZamaBrokerHttpRequest {
                                role,
                                pinned_endpoint_url: pinned,
                                url: frame.get("url").and_then(Value::as_str).unwrap_or(""),
                                method: frame
                                    .get("method")
                                    .and_then(Value::as_str)
                                    .unwrap_or("POST"),
                                headers: &headers,
                                body_base64: frame.get("bodyBase64").and_then(Value::as_str),
                                relayer_api_key: relayer_key.as_deref(),
                                via_tor: live_env.egress.use_tor,
                            },
                        )) {
                            Ok(ok) => json!({ "type": "broker_http_reply", "id": id, "ok": ok }),
                            Err(msg) => {
                                worker_reply_err("broker_http_reply", id, "broker_blocked", msg)
                            }
                        };
                        WorkerFrameAction::Reply(reply)
                    }
                    "signer_request" => {
                        let live_env = match self.check_zama_fence(network, sgen, epoch) {
                            Ok(env) => env,
                            Err(err) => return WorkerFrameAction::TeardownErr(err.to_string()),
                        };
                        subcalls += 1;
                        let action = frame.get("action").and_then(Value::as_str).unwrap_or("");
                        if action != "sign_typed_data" {
                            return WorkerFrameAction::Reply(worker_reply_err(
                                "signer_reply",
                                id,
                                "unsupported_signer_action",
                                format!("Unsupported signer action '{action}'"),
                            ));
                        }
                        let p = frame.get("payload").unwrap_or(&Value::Null);
                        let holder = params
                            .get("holder")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let reply = match zama_selected_signer(&dir, holder)
                            .and_then(|a| load_zama_signer(&dir, Some(&a)))
                        {
                            Ok((_, mut pk)) => {
                                let str_f = |k| {
                                    p.get(k)
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_owned()
                                };
                                let req = ZamaUserDecryptSignRequest {
                                    network,
                                    private_key_hex: pk.take().into(),
                                    verifying_contract: str_f("verifyingContract"),
                                    public_key_hex: str_f("publicKeyHex"),
                                    contract_addresses: p
                                        .get("contractAddresses")
                                        .and_then(Value::as_array)
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(Value::as_str)
                                                .map(str::to_owned)
                                                .collect()
                                        })
                                        .unwrap_or_default(),
                                    start_timestamp: p
                                        .get("startTimestamp")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0),
                                    duration_days: p
                                        .get("durationDays")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(1),
                                };
                                match sign_zama_user_decrypt_eip712(live_env.signing_posture(), req)
                                {
                                    Ok(ok) => json!({ "type": "signer_reply", "id": id, "ok": ok }),
                                    Err(e) => worker_reply_err(
                                        "signer_reply",
                                        id,
                                        e.code(),
                                        e.to_string(),
                                    ),
                                }
                            }
                            Err(_) => worker_reply_err(
                                "signer_reply",
                                id,
                                "wallet_key_missing",
                                "Reopen the selected signing account.",
                            ),
                        };
                        WorkerFrameAction::Reply(reply)
                    }
                    "reply" => WorkerFrameAction::Done(if let Some(ok) = frame.get("ok") {
                        Ok(ok.clone())
                    } else {
                        let msg = frame
                            .get("error")
                            .and_then(|e| e.get("message"))
                            .and_then(Value::as_str)
                            .unwrap_or("Zama worker operation failed.");
                        Err(ServiceError::Worker(msg.to_owned()))
                    }),
                    _ => WorkerFrameAction::Ignore,
                }
            });
        res.map_err(|(td, err)| {
            if td {
                slot.teardown();
            }
            err
        })
    }

    pub fn zama_verify_wrapper_onchain(
        &self,
        network: ZamaNetwork,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let (env, dep, dir) = (
            self.zama_live_egress(network)?,
            reviewed_zama_deployment(network),
            self.data_dir(),
        );
        let registry = dep.wrapper_registry_address.as_deref().ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "No reviewed Zama wrapper registry for this network.".into(),
            )
        })?;
        let asset = dep.curated_assets.first().ok_or_else(|| {
            ServiceError::ExecutionBlocked("No curated Zama asset for this network.".into())
        })?;
        let (tor, rpc, wallet_meta) = (
            TorSocksResolver::new(env.tor_proxy.clone()),
            dep.default_chain_rpc_url.as_str(),
            load_zama_wallet_meta(&dir),
        );
        let eth_call = |to: &str, sig: &str, arg: &str| -> Result<Vec<u8>, ServiceError> {
            let data = encode_abi_addr_call(sig, arg).map_err(ServiceError::ExecutionBlocked)?;
            env.rpc(
                self,
                &tor,
                rpc,
                "eth_call",
                json!([{ "to": to, "data": data }, "latest"]),
            )
            .map(|v| hex::decode(strip_0x(v.as_str().unwrap_or_default())).unwrap_or_default())
        };
        let bytes = eth_call(
            registry,
            "getConfidentialToken(address)",
            &asset.underlying_address,
        )?;
        let (wrapper_opt, valid_inline) = decode_wrapper_registry_reply(&bytes);
        let is_valid = valid_inline.unwrap_or_else(|| {
            wrapper_opt.as_deref().is_some_and(|w| {
                eth_call(registry, "isValid(address)", w)
                    .ok()
                    .is_some_and(|b| b.last().copied().unwrap_or(0) != 0)
            })
        });
        let block_num = env
            .rpc(self, &tor, rpc, "eth_blockNumber", json!([]))
            .ok()
            .and_then(|v| parse_rpc_hex_u128(&v))
            .unwrap_or(0) as u64;
        let unknown_obs = |reason: &str| {
            Some(ZamaTokenObserverPolicy::Unknown {
                reason: reason.into(),
                holder_revocable: false,
            })
        };
        let checked_at_rfc3339 = Utc::now().to_rfc3339();
        let observer_policy = match (&wrapper_opt, &wallet_meta.wallet_address) {
            (Some(wrapper), Some(holder)) if is_valid => {
                match eth_call(wrapper, "observer(address)", holder) {
                    Ok(b) => Some(decode_observer_reply(&b, block_num, checked_at_rfc3339)),
                    Err(_) => unknown_obs("Observer query unavailable on this wrapper deployment."),
                }
            }
            _ => unknown_obs(
                "Create or select a Zama account before inspecting per-holder observers.",
            ),
        };
        persist_verified_wrapper(
            &dir,
            network,
            &asset.underlying_address,
            is_valid,
            wrapper_opt.as_deref(),
            observer_policy,
            Utc::now(),
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        Ok(self.zama_snapshot(network))
    }

    pub fn zama_reveal_balance(
        &self,
        network: ZamaNetwork,
        wrapper_address: &str,
        expected_holder: &str,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let holder = zama_selected_signer(&self.data_dir(), expected_holder)?;
        let dep = reviewed_zama_deployment(network);
        let res = self.call_zama_worker_op(
            network,
            "reveal_balance",
            json!({
                "network": network.as_str(),
                "wrapperAddress": wrapper_address,
                "holder": holder,
                "chainRpcUrl": dep.default_chain_rpc_url,
                "fheRpcUrl": dep.default_fhe_rpc_url,
                "relayerUrl": dep.default_relayer_url,
                "wrapperVerificationStatus": "verifiedValid",
            }),
        )?;
        let bal = res
            .get("clearBalanceAtomic")
            .or_else(|| res.get("balance"))
            .and_then(Value::as_str)
            .unwrap_or("0")
            .to_owned();
        if let Ok(mut slot) = self.zama_runtime.lock() {
            slot.volatile_balances
                .insert((holder, wrapper_address.to_ascii_lowercase()), bal);
        }
        Ok(self.zama_snapshot(network))
    }

    pub fn zama_execute_action(
        &self,
        req: &ZamaActionRequest,
        expected_sender: &str,
        presence: &PresenceEvidence,
    ) -> Result<ZamaOperationRecord, ServiceError> {
        let dir = self.data_dir();
        let sender = zama_selected_signer(&dir, expected_sender)?;
        let presence_posture = self.verify_owner_presence(
            presence,
            "Fresh verified OS owner presence is required to sign a Zama transaction.",
        )?;
        let (sgen, epoch) = (
            presence_posture.service_generation,
            presence_posture.policy_epoch,
        );
        let _ = self.check_zama_fence(req.network, sgen, epoch)?;
        let dep = reviewed_zama_deployment(req.network);
        let (_, mut pk_hex) = load_zama_signer(&dir, Some(&sender))?;
        let default_exp = || (Utc::now().timestamp() + 7 * 86_400) as u64;
        let acl_addr = || {
            dep.acl_contract_address.clone().ok_or_else(|| {
                ServiceError::ExecutionBlocked("No reviewed Zama ACL contract configured.".into())
            })
        };
        let local_tx = |to: String, res: Result<String, _>| -> Result<_, ServiceError> {
            let data = res.map_err(|e: cloak_core::zama::ZamaError| {
                ServiceError::ExecutionBlocked(e.to_string())
            })?;
            let dig = zama_data_digest(&data);
            Ok((to, data, dig, None))
        };
        let prep_worker = |op: &str, body: Value, err: &str| {
            let p = self.call_zama_worker_op(req.network, op, body)?;
            extract_prepared_tx_fields(&p, &req.wrapper_address, err).map_err(ServiceError::Worker)
        };
        let (target_to, calldata_hex, prepared_digest, approve_step) = match req.kind {
            ZamaOperationKind::GrantDecryption => local_tx(
                acl_addr()?,
                encode_zama_acl_delegate_calldata(
                    &req.recipient_or_target,
                    &req.wrapper_address,
                    req.expiry_unix.unwrap_or_else(default_exp),
                ),
            )?,
            ZamaOperationKind::RevokeDecryption => local_tx(
                acl_addr()?,
                encode_zama_acl_revoke_calldata(&req.recipient_or_target, &req.wrapper_address),
            )?,
            ZamaOperationKind::SetOperator | ZamaOperationKind::RevokeOperator => local_tx(
                req.wrapper_address.clone(),
                encode_zama_set_operator_calldata(
                    &req.recipient_or_target,
                    if req.kind == ZamaOperationKind::SetOperator {
                        req.expiry_unix.unwrap_or_else(default_exp)
                    } else {
                        0
                    },
                ),
            )?,
            ZamaOperationKind::MakeConfidential => {
                let amt: u128 = req.amount_atomic.trim().parse().map_err(|_| {
                    ServiceError::ExecutionBlocked("Invalid atomic wrap amount.".into())
                })?;
                let (to, data, dig) = prep_worker(
                    "prepare_wrap",
                    json!({
                        "network": req.network.as_str(),
                        "wrapperAddress": req.wrapper_address,
                        "recipient": sender,
                        "amountAtomic": req.amount_atomic,
                        "wrapperVerificationStatus": "verifiedValid",
                    }),
                    "Zama worker prepare_wrap missing data.",
                )?;
                let approve_pair = req
                    .underlying_token_address
                    .as_deref()
                    .map(|tok| {
                        encode_exact_erc20_approve_calldata(&req.wrapper_address, amt)
                            .map(|d| (tok.to_owned(), d))
                            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))
                    })
                    .transpose()?;
                (to, data, dig, approve_pair)
            }
            ZamaOperationKind::ConvertToPublic if req.existing_op_id.is_some() => {
                let op_id = req.existing_op_id.as_deref().unwrap_or_default();
                let journal = load_zama_journal_read_only(&dir)
                    .map_err(|e| ServiceError::Worker(e.to_string()))?;
                let op = journal
                    .operations
                    .iter()
                    .find(|o| o.op_id == op_id)
                    .ok_or_else(|| {
                        ServiceError::ExecutionBlocked("Unknown unwrap operation.".into())
                    })?;
                let handle = op.burnt_amount_handle.as_deref().ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "Unwrap has not produced a burntAmountHandle yet.".into(),
                    )
                })?;
                let (to, data, dig) = prep_worker(
                    "check_and_prepare_finalize_unwrap",
                    json!({
                        "network": req.network.as_str(),
                        "wrapperAddress": req.wrapper_address,
                        "burntAmountHandle": handle,
                        "relayerUrl": dep.default_relayer_url,
                        "wrapperVerificationStatus": "verifiedValid",
                    }),
                    "FinalizeUnwrap proof not ready yet.",
                )?;
                (to, data, dig, None)
            }
            ZamaOperationKind::ConfidentialTransfer | ZamaOperationKind::ConvertToPublic => {
                let worker_op = if req.kind == ZamaOperationKind::ConfidentialTransfer {
                    "prepare_confidential_transfer"
                } else {
                    "prepare_unwrap"
                };
                let (to, data, dig) = prep_worker(
                    worker_op,
                    json!({
                        "network": req.network.as_str(),
                        "wrapperAddress": req.wrapper_address,
                        "sender": sender,
                        "recipient": req.recipient_or_target,
                        "amountAtomic": req.amount_atomic,
                        "relayerUrl": dep.default_relayer_url,
                        "fheRpcUrl": dep.default_fhe_rpc_url,
                        "wrapperVerificationStatus": "verifiedValid",
                    }),
                    &format!("Zama worker {worker_op} missing data."),
                )?;
                (to, data, dig, None)
            }
        };

        let env = self.check_zama_fence(req.network, sgen, epoch)?;
        let now = Utc::now();
        let stage =
            if req.kind == ZamaOperationKind::ConvertToPublic && req.existing_op_id.is_some() {
                cloak_core::approval_contract::ApprovalStage::FinalPublish
            } else {
                cloak_core::approval_contract::ApprovalStage::Execute
            };
        let intent = ZamaApprovalIntent {
            network: req.network,
            kind: req.kind,
            stage,
            wrapper_address: req.wrapper_address.clone(),
            recipient_or_target: req.recipient_or_target.clone(),
            plaintext_amount_atomic: req.amount_atomic.clone(),
            max_fee_wei: req.max_fee_wei.clone(),
            max_cost_micro_usd: 0,
            currency: req.asset_symbol.clone(),
            prepared_tx_digest: prepared_digest,
        };
        let review = prepare_zama_approval_review(
            &dir,
            env.profile,
            env.offline,
            env.egress.use_tor,
            env.tor_proxy.as_deref(),
            env.has_relayer,
            &intent,
            req.source_proposal_id.as_deref(),
            self.owner_principal_id,
            &self.device_id,
            300,
            now,
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;

        let (tor, rpc) = (
            TorSocksResolver::new(env.tor_proxy.clone()),
            dep.default_chain_rpc_url.as_str(),
        );
        let mut nonce = parse_rpc_hex_u128(&env.rpc(
            self,
            &tor,
            rpc,
            "eth_getTransactionCount",
            json!([sender, "pending"]),
        )?)
        .unwrap_or(0) as u64;
        let base_fee = parse_rpc_hex_u128(&env.rpc(self, &tor, rpc, "eth_gasPrice", json!([]))?)
            .unwrap_or(1_500_000_000)
            .max(1_000_000);
        let priority_fee = (base_fee / 5).max(100_000_000);
        let max_fee = base_fee.saturating_mul(2).max(priority_fee);

        let sign_tx = |to: String,
                       data_hex: String,
                       tx_nonce: u64,
                       gas_limit: u64,
                       prior_fee: String,
                       approve_token: Option<String>,
                       key_hex: String|
         -> Result<_, ServiceError> {
            let live_env = self.check_zama_fence(req.network, sgen, epoch)?;
            zama_selected_signer(&dir, &sender)?;
            let signed = sign_zama_eip1559_tx(
                &dir,
                live_env.signing_posture(),
                ZamaSignEip1559Request {
                    binding: review.clone(),
                    intent: intent.clone(),
                    source_proposal_id: req.source_proposal_id.clone(),
                    private_key_hex: key_hex.into(),
                    to,
                    data_hex,
                    value_wei: "0".into(),
                    nonce: tx_nonce,
                    gas_limit,
                    max_priority_fee_per_gas_wei: priority_fee.to_string(),
                    max_fee_per_gas_wei: max_fee.to_string(),
                    prior_step_max_fee_wei: prior_fee,
                    allowed_approve_token: approve_token,
                    actual_cost_micro_usd: 0,
                },
                Utc::now(),
            )
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
            Ok((live_env, signed))
        };

        let mut prior_fee_wei = "0".to_owned();
        if let Some((erc20_token, approve_data)) = approve_step {
            let (live_env, signed_approve) = sign_tx(
                erc20_token.clone(),
                approve_data,
                nonce,
                90_000,
                "0".into(),
                Some(erc20_token),
                pk_hex.to_string(),
            )?;
            live_env.rpc(
                self,
                &tor,
                rpc,
                "eth_sendRawTransaction",
                json!([signed_approve.signed_raw_tx_hex]),
            )?;
            nonce = nonce.saturating_add(1);
            prior_fee_wei = signed_approve.max_possible_fee_wei;
        }
        let (live_env, signed_primary) = sign_tx(
            target_to,
            calldata_hex,
            nonce,
            650_000,
            prior_fee_wei,
            None,
            pk_hex.take(),
        )?;

        // Durably persist the signed transaction hash BEFORE external broadcast so disk errors
        // halt pre-send and network drops/crashes retain exact receipt reconciliation state.
        if req.kind == ZamaOperationKind::ConvertToPublic
            && let Some(op_id) = req.existing_op_id.as_deref()
        {
            let mut staged = load_zama_journal_read_only(&dir)
                .map_err(|e| ServiceError::Worker(e.to_string()))?
                .operations
                .into_iter()
                .find(|o| o.op_id == op_id)
                .ok_or_else(|| {
                    ServiceError::ExecutionBlocked("Unknown unwrap operation.".into())
                })?;
            staged.finalize_tx_hash = Some(signed_primary.tx_hash.clone());
            staged.approval_binding_digest = Some(signed_primary.approval_binding_digest.clone());
            staged.needs_reconcile_on_reopen = true;
            staged.updated_at = Utc::now().to_rfc3339();
            record_zama_operation(&dir, staged.clone())
                .map_err(|e| ServiceError::Worker(e.to_string()))?;
            let broadcast_res = live_env.rpc(
                self,
                &tor,
                rpc,
                "eth_sendRawTransaction",
                json!([signed_primary.signed_raw_tx_hex]),
            );
            let broadcast_hash = match broadcast_res {
                Ok(val) => val.as_str().unwrap_or(&signed_primary.tx_hash).to_owned(),
                Err(err) => {
                    staged.error_message = Some(format!(
                        "Finalize broadcast outcome uncertain ({err}); reconcile receipt before retrying."
                    ));
                    staged.updated_at = Utc::now().to_rfc3339();
                    let _ = record_zama_operation(&dir, staged);
                    return Err(err);
                }
            };
            return complete_unwrap_finalization(
                &dir,
                op_id,
                Some(&broadcast_hash),
                false,
                Some(&signed_primary.approval_binding_digest),
                Utc::now(),
            )
            .map_err(|e| ServiceError::Worker(e.to_string()));
        }

        let mut persisted = execute_verified_zama_action(
            &dir,
            live_env.profile,
            live_env.offline,
            live_env.egress.use_tor,
            live_env.tor_proxy.as_deref(),
            live_env.has_relayer,
            ZamaExecuteRequest {
                binding: review,
                intent,
                asset_symbol: req.asset_symbol.clone(),
                underlying_token: req.underlying_token_address.clone(),
                unwrap_request_id: None,
                burnt_amount_handle: None,
                existing_op_id: req.existing_op_id.clone(),
                source_proposal_id: req.source_proposal_id.clone(),
                broadcast_tx_hash: signed_primary.tx_hash.clone(),
                actual_cost_micro_usd: 0,
            },
            Utc::now(),
        )
        .map(|o| o.operation)
        .map_err(|e| ServiceError::Worker(e.to_string()))?;

        match live_env.rpc(
            self,
            &tor,
            rpc,
            "eth_sendRawTransaction",
            json!([signed_primary.signed_raw_tx_hex]),
        ) {
            Ok(val) => {
                if let Some(rpc_hash) = val
                    .as_str()
                    .filter(|h| !h.eq_ignore_ascii_case(&signed_primary.tx_hash))
                {
                    persisted.tx_hash = Some(rpc_hash.to_owned());
                    persisted.updated_at = Utc::now().to_rfc3339();
                    persisted = record_zama_operation(&dir, persisted)
                        .map_err(|e| ServiceError::Worker(e.to_string()))?;
                }
                Ok(persisted)
            }
            Err(err) => {
                persisted.needs_reconcile_on_reopen = true;
                persisted.error_message = Some(format!(
                    "Broadcast outcome uncertain ({err}); reconcile receipt before retrying."
                ));
                persisted.updated_at = Utc::now().to_rfc3339();
                let _ = record_zama_operation(&dir, persisted);
                Err(err)
            }
        }
    }

    pub fn zama_reconcile_receipts(
        &self,
        network: ZamaNetwork,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let (dir, env, dep) = (
            self.data_dir(),
            self.zama_live_egress(network)?,
            reviewed_zama_deployment(network),
        );
        let tor = TorSocksResolver::new(env.tor_proxy.clone());
        let journal =
            load_zama_journal_read_only(&dir).map_err(|e| ServiceError::Worker(e.to_string()))?;
        for op in journal
            .operations
            .into_iter()
            .filter(|o| o.network == network)
        {
            if matches!(
                op.phase,
                ZamaOperationPhase::Submitted | ZamaOperationPhase::Confirming
            ) && let Some(ref tx_hash) = op.tx_hash
                && let Ok(rcpt) = env.rpc(
                    self,
                    &tor,
                    &dep.default_chain_rpc_url,
                    "eth_getTransactionReceipt",
                    json!([tx_hash]),
                )
            {
                let (ok, blk) = if rcpt.is_null() {
                    (None, None)
                } else {
                    (
                        classify_tx_receipt_status(&rcpt),
                        rcpt.get("blockNumber")
                            .and_then(parse_rpc_hex_u128)
                            .map(|v| v as u64),
                    )
                };
                reconcile_zama_operation_receipt(&dir, &op.op_id, tx_hash, ok, blk, Utc::now())
                    .map_err(|e| ServiceError::Worker(e.to_string()))?;
            } else if op.phase == ZamaOperationPhase::WaitingForFinalization
                && let Some(ref handle) = op.burnt_amount_handle
                && let Ok(check) = self.call_zama_worker_op(
                    network,
                    "check_and_prepare_finalize_unwrap",
                    json!({
                        "network": network.as_str(),
                        "wrapperAddress": op.wrapper_address,
                        "burntAmountHandle": handle,
                        "relayerUrl": dep.default_relayer_url,
                        "wrapperVerificationStatus": "verifiedValid",
                    }),
                )
                && check.get("ready").and_then(Value::as_bool) == Some(true)
            {
                advance_unwrap_to_ready_to_finish(&dir, &op.op_id, handle, Utc::now())
                    .map_err(|e| ServiceError::Worker(e.to_string()))?;
            }
        }
        Ok(self.zama_snapshot(network))
    }

    pub fn zama_manage_access_grant_local(
        &self,
        req: ZamaAccessGrantRequest,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        if self.wallet_posture_meta().0 {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before updating Zama access grants.".into(),
            ));
        }
        let network = req
            .network
            .as_deref()
            .and_then(|n| ZamaNetwork::parse(n).ok())
            .unwrap_or(ZamaNetwork::Sepolia);
        manage_zama_access_grant(&self.data_dir(), req, Utc::now())
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        Ok(self.zama_snapshot(network))
    }

    pub fn zama_dismiss_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        update_zama_proposal_status(&self.data_dir(), proposal_id, ZamaProposalStatus::Dismissed)
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        Ok(self.zama_snapshot(ZamaNetwork::Sepolia))
    }
}

#[cfg(not(feature = "pack-private-crypto"))]
#[derive(Default)]
pub(crate) struct ZamaRuntimeSlot;

#[cfg(not(feature = "pack-private-crypto"))]
impl ZamaRuntimeSlot {
    pub(crate) fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self))
    }

    pub(crate) fn is_running(&self) -> bool {
        false
    }
}

#[cfg(not(feature = "pack-private-crypto"))]
impl DesktopService {
    pub fn reconcile_zama_on_startup(&self) {}

    pub fn teardown_zama_runtime(&self, _reason: &str) {}

    pub fn zama_snapshot(&self, network: ZamaNetwork) -> ZamaServiceSnapshot {
        let (_, _, _, sgen, epoch) = self.wallet_posture_meta();
        ZamaServiceSnapshot {
            network,
            wallet_address: None,
            is_watch_only: false,
            saved_signers: Vec::new(),
            has_original_signer: false,
            has_relayer_api_key: false,
            worker_staged: false,
            deployment: reviewed_zama_deployment(network),
            egress: ZamaEgressDecision {
                allowed: false,
                use_tor: true,
                code: "pack_unavailable".into(),
                reason: Some(
                    "Private Crypto pack is not installed in this build. Enable \
                     `pack-private-crypto` to use Zama Confidential Tokens."
                        .into(),
                ),
                identity_privacy_caveat: "Addresses and activity remain visible onchain.".into(),
                telemetry_disabled: true,
            },
            journal: ZamaJournal::default(),
            volatile_balances: BTreeMap::new(),
            service_generation: sgen,
            policy_epoch: epoch,
        }
    }
}
