//! `Private → Zama` (Sepolia v1 & audited networks) desktop service domain.
//!
//! Security & lifecycle invariants:
//! - Host-owned EVM secp256k1 keys sealed per address. The original wallet-key.enc stays intact.
//!   private keys NEVER cross into `wallet/zama-worker/src/worker.mjs`.
//! - Sandboxed `zama-worker` runs inside 3-OS zero-network confinement (macOS `sandbox-exec`,
//!   Linux `bwrap --unshare-net`, Windows AppContainer) with bidirectional `broker_http` +
//!   `signer_request` (host EIP-712 `UserDecryptRequestVerification` signing).
//! - Decrypted balances live strictly in volatile memory and are wiped immediately on lock,
//!   offline, `LocalOnly`, Tor loss, rail switch, or `Drop`.
//! - Every on-chain tx requires fresh verified OS `PresenceEvidence`, `VerifiedValid` registry
//!   status, `ApprovalBindingV3` revalidation, host `sign_zama_eip1559_tx`, and Tor-routed RPC.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use cloak_core::TorSocksResolver;
use cloak_core::app_platform::OwnerOnlyJournal;
use cloak_core::credentials::keccak256;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::verify_sidecar_before_spawn;
use cloak_core::storage::{
    ProcessJobObject, SecretStore, make_owner_only_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, spawn_managed_child, write_owner_only_atomically,
};
use cloak_core::taskmarket::{EvmSecp256k1Signer, PaymentSigner};
use cloak_core::zama::{
    ZamaAccessGrantRequest, ZamaApprovalIntent, ZamaBrokerHttpRequest, ZamaDeploymentSnapshot,
    ZamaEgressDecision, ZamaEndpointRole, ZamaExecuteRequest, ZamaJournal, ZamaNetwork,
    ZamaOperationKind, ZamaOperationPhase, ZamaOperationRecord, ZamaProposalStatus,
    ZamaSignEip1559Request, ZamaSigningPosture, ZamaTokenObserverPolicy,
    ZamaUserDecryptSignRequest, advance_unwrap_to_ready_to_finish, complete_unwrap_finalization,
    default_zama_journal_path, encode_exact_erc20_approve_calldata,
    encode_zama_acl_delegate_calldata, encode_zama_acl_revoke_calldata,
    encode_zama_set_operator_calldata, evaluate_zama_egress, execute_verified_zama_action,
    execute_zama_broker_http, load_zama_journal_read_only, manage_zama_access_grant,
    mark_interrupted_ops_for_reconcile, persist_verified_wrapper, prepare_zama_approval_review,
    reconcile_zama_operation_receipt, reviewed_zama_deployment, sign_zama_eip1559_tx,
    sign_zama_user_decrypt_eip712, update_zama_proposal_status, validate_evm_address,
    zama_eth_rpc_call,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::custody_bridge::{ZeroizingText, probe_private_funds_tor_socks};
use crate::service::{DesktopService, wire_to_profile};

const ZAMA_WALLET_KEY_FILE: &str = "zama/wallet-key.enc";
const ZAMA_WALLET_KEY_AAD: &[u8] = b"regents-cloak/zama-wallet-key/v1";
const ZAMA_RELAYER_KEY_FILE: &str = "zama/relayer-key.enc";
const ZAMA_RELAYER_KEY_AAD: &[u8] = b"regents-cloak/zama-relayer-key/v1";
const ZAMA_WALLET_META_FILE: &str = "zama/wallet-meta.json";
const MAX_WORKER_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SUBCALLS_PER_OP: usize = 24;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ZamaWalletMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wallet_address: Option<String>,
    #[serde(default)]
    is_watch_only: bool,
}

/// Secret-free snapshot of `Private → Zama` for GPUI rendering.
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
    /// Strictly volatile in-memory revealed balances (`wrapper_lower -> formatted_amount`).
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

enum ConfinedZamaChild {
    #[cfg(unix)]
    Unix {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
        _job: Option<ProcessJobObject>,
    },
    #[cfg(windows)]
    Windows {
        child: cloak_win_sandbox::ConfinedWinChild,
        stdin: std::fs::File,
        stdout: BufReader<std::fs::File>,
    },
}

impl ConfinedZamaChild {
    fn write_line(&mut self, line: &[u8]) -> Result<(), String> {
        match self {
            #[cfg(unix)]
            Self::Unix { stdin, .. } => stdin
                .write_all(line)
                .and_then(|_| stdin.write_all(b"\n"))
                .and_then(|_| stdin.flush())
                .map_err(|e| format!("Zama worker stdin failed: {e}")),
            #[cfg(windows)]
            Self::Windows { stdin, .. } => stdin
                .write_all(line)
                .and_then(|_| stdin.write_all(b"\n"))
                .and_then(|_| stdin.flush())
                .map_err(|e| format!("Zama worker stdin failed: {e}")),
        }
    }

    fn read_line_bounded(&mut self) -> Result<Vec<u8>, String> {
        let mut buf = Vec::new();
        let res = match self {
            #[cfg(unix)]
            Self::Unix { stdout, .. } => stdout
                .take(MAX_WORKER_LINE_BYTES as u64 + 1)
                .read_until(b'\n', &mut buf),
            #[cfg(windows)]
            Self::Windows { stdout, .. } => stdout
                .take(MAX_WORKER_LINE_BYTES as u64 + 1)
                .read_until(b'\n', &mut buf),
        };
        res.map_err(|e| format!("Zama worker stdout failed: {e}"))?;
        if buf.is_empty() || buf.len() > MAX_WORKER_LINE_BYTES {
            return Err("Zama worker exited or exceeded 4 MiB frame limit.".into());
        }
        Ok(buf)
    }

    fn terminate(&mut self) {
        match self {
            #[cfg(unix)]
            Self::Unix { child, .. } => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            Self::Windows { child, .. } => {
                let _ = child.terminate();
            }
        }
    }
}

impl Drop for ConfinedZamaChild {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[derive(Default)]
pub(crate) struct ZamaRuntimeSlot {
    child: Option<ConfinedZamaChild>,
    next_id: u64,
    volatile_balances: BTreeMap<(String, String), String>,
}

impl ZamaRuntimeSlot {
    pub(crate) fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }

    pub(crate) fn is_running(&self) -> bool {
        self.child.is_some()
    }

    fn teardown(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.write_line(br#"{"id":999999,"op":"lock_session","params":{}}"#);
            c.terminate();
        }
        for (_, mut v) in std::mem::take(&mut self.volatile_balances) {
            // Best-effort volatile wipe of revealed balances.
            let mut b = std::mem::take(&mut v).into_bytes();
            b.fill(0);
        }
    }
}

impl Drop for ZamaRuntimeSlot {
    fn drop(&mut self) {
        self.teardown();
    }
}

fn locate_zama_worker_pair(data_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let node_name = if cfg!(windows) { "node.exe" } else { "node" };
    let bases = [
        data_dir.join("runtime-packs").join("anon_funds_zama"),
        data_dir.join("packs").join("anon_funds_zama"),
    ];
    for base in bases {
        let node = base.join(node_name);
        let worker = base.join("worker/src/worker.mjs");
        if is_regular_non_symlink(&node) && is_regular_non_symlink(&worker) {
            return Some((node, worker));
        }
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

fn is_regular_non_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0)
}

fn spawn_confined_zama_worker(
    node_bin: &Path,
    worker_script: &Path,
) -> Result<ConfinedZamaChild, String> {
    reject_symlink_path(node_bin).map_err(|e| format!("Unsafe Zama node path: {e}"))?;
    reject_symlink_path(worker_script).map_err(|e| format!("Unsafe Zama worker path: {e}"))?;
    #[cfg(not(debug_assertions))]
    {
        let manifest = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| {
                "Bundled manifest.json is required to verify anon_funds_zama.".to_owned()
            })?;
        verify_sidecar_against_manifest(node_bin, &manifest)
            .map_err(|e| format!("Zama node SHA-256 verification failed: {e}"))?;
        verify_sidecar_against_manifest(worker_script, &manifest)
            .map_err(|e| format!("Zama worker SHA-256 verification failed: {e}"))?;
    }
    verify_sidecar_before_spawn(node_bin)
        .map_err(|e| format!("Zama node binary integrity check failed: {e}"))?;
    let canonical_node =
        fs::canonicalize(node_bin).map_err(|e| format!("canonicalize node: {e}"))?;
    let canonical_worker =
        fs::canonicalize(worker_script).map_err(|e| format!("canonicalize worker: {e}"))?;

    #[cfg(target_os = "macos")]
    {
        let profile = "(version 1)\n\
             (deny default)\n\
             (deny network*)\n\
             (allow process-exec)\n\
             (allow signal (target self))\n\
             (allow sysctl-read)\n\
             (allow file-read*)\n\
             (allow file-write* (literal \"/dev/null\"))\n";
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p")
            .arg(profile)
            .arg(&canonical_node)
            .arg(&canonical_worker)
            .env("NODE_OPTIONS", "--no-warnings")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_managed_child(cmd)
            .map_err(|e| format!("Could not spawn sandboxed Zama worker: {e}"))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("Zama worker stdio pipes unavailable.".into());
        };
        Ok(ConfinedZamaChild::Unix {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            _job: job,
        })
    }

    #[cfg(target_os = "linux")]
    {
        use cloak_core::linux_sandbox::{LinuxSandboxPolicy, wrap_command_with_bwrap};
        let pack_dir = canonical_node
            .parent()
            .ok_or_else(|| "Zama node missing parent dir.".to_owned())?;
        let scratch = std::env::temp_dir().join("cloak-zama-empty");
        let _ = make_owner_only_dir(&scratch);
        let policy = LinuxSandboxPolicy::zero_egress_worker(
            &canonical_node,
            vec![pack_dir.to_path_buf()],
            &scratch,
        );
        let args = vec![canonical_worker.to_string_lossy().to_string()];
        let mut cmd = wrap_command_with_bwrap(&policy, &canonical_node, &args)
            .map_err(|e| format!("Linux bwrap confinement for Zama worker failed: {e}"))?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_managed_child(cmd)
            .map_err(|e| format!("Could not spawn bwrap Zama worker: {e}"))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("Zama worker stdio pipes unavailable.".into());
        };
        Ok(ConfinedZamaChild::Unix {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            _job: job,
        })
    }

    #[cfg(windows)]
    {
        use cloak_win_sandbox::{
            AppContainerProfileId, AppContainerSpawnSpec, NetworkCapabilityPolicy, StdioPolicy,
            spawn_in_appcontainer,
        };
        let pack_dir = canonical_node
            .parent()
            .ok_or_else(|| "Zama node missing parent dir.".to_owned())?;
        let spec = AppContainerSpawnSpec {
            profile: AppContainerProfileId::CloakAgentWorker,
            network: NetworkCapabilityPolicy::ZeroNetwork,
            stdio: StdioPolicy::PipedStdioNullStderr,
            executable: canonical_node.clone(),
            args: vec![canonical_worker.to_string_lossy().to_string()],
            working_dir: pack_dir.to_path_buf(),
            env: Vec::new(),
            readonly_dirs: vec![pack_dir.to_path_buf()],
            readwrite_dirs: Vec::new(),
            max_active_processes: Some(1),
            max_job_memory_bytes: Some(512 * 1024 * 1024),
            allow_dynamic_code: true,
        };
        let mut child = spawn_in_appcontainer(&spec)
            .map_err(|e| format!("Windows AppContainer Zama worker failed: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            let _ = child.terminate();
            return Err("Zama worker stdio pipes unavailable.".into());
        };
        Ok(ConfinedZamaChild::Windows {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (canonical_node, canonical_worker);
        Err("Zero-network confinement for Zama worker is unsupported on this OS.".into())
    }
}

fn load_zama_wallet_meta(data_dir: &Path) -> ZamaWalletMeta {
    OwnerOnlyJournal::<ZamaWalletMeta>::new(data_dir.join(ZAMA_WALLET_META_FILE))
        .load_read_only()
        .unwrap_or_default()
}

fn zama_key_file(address: &str) -> String {
    format!("zama/wallet-{}.enc", address.to_ascii_lowercase())
}

fn saved_zama_signers(data_dir: &Path) -> Vec<String> {
    // Discover a completed key write even when selecting it was interrupted.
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

fn load_zama_signer(
    data_dir: &Path,
    expected: Option<&str>,
) -> Result<(String, ZeroizingText), ServiceError> {
    let path = expected
        .map(|addr| validate_evm_address(addr, "walletAddress"))
        .transpose()
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?
        .map(|addr| zama_key_file(&addr))
        .filter(|path| data_dir.join(path).is_file())
        .unwrap_or_else(|| ZAMA_WALLET_KEY_FILE.to_owned());
    let key =
        load_sealed_secret_string(data_dir, &path, ZAMA_WALLET_KEY_AAD)?.ok_or_else(|| {
            ServiceError::ExecutionBlocked("The Zama signing key is unavailable.".into())
        })?;
    let key = ZeroizingText::new(key);
    let signer = EvmSecp256k1Signer::from_private_key_hex(key.to_string()).map_err(|_| {
        ServiceError::ExecutionBlocked("Could not open this Zama signing key.".into())
    })?;
    let address = signer.payer_address().to_owned();
    if expected.is_some_and(|addr| !address.eq_ignore_ascii_case(addr)) {
        return Err(ServiceError::ExecutionBlocked(
            "The saved key does not match this Zama account.".into(),
        ));
    }
    Ok((address, key))
}

fn load_sealed_secret_string(
    data_dir: &Path,
    rel_path: &str,
    aad: &[u8],
) -> Result<Option<String>, ServiceError> {
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe Zama secret path: {e}")))?;
    let Some(sealed) = read_bounded_regular_file_if_present(&path, 4096, "Zama secret")
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read Zama secret: {e}")))?
    else {
        return Ok(None);
    };
    let mut plain = SecretStore::new(data_dir)
        .unprotect(&sealed, aad)
        .map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Could not unseal Zama secret: {e}"))
        })?;
    let text = String::from_utf8(plain.clone())
        .map_err(|_| ServiceError::ExecutionBlocked("Corrupt UTF-8 in Zama secret.".into()))?;
    plain.fill(0);
    Ok(Some(text))
}

fn seal_secret_string(
    data_dir: &Path,
    rel_path: &str,
    aad: &[u8],
    secret: &str,
) -> Result<(), ServiceError> {
    let dir = data_dir.join("zama");
    make_owner_only_dir(&dir)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not prepare zama dir: {e}")))?;
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe Zama secret path: {e}")))?;
    let sealed = SecretStore::new(data_dir)
        .protect(secret.as_bytes(), aad)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not seal Zama secret: {e}")))?;
    write_owner_only_atomically(&path, &sealed)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not save Zama secret: {e}")))
}

fn selector_hex(sig: &str) -> String {
    hex::encode(&keccak256(sig.as_bytes())[..4])
}

fn parse_rpc_hex_u128(val: &Value) -> Option<u128> {
    let s = val
        .as_str()?
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if s.is_empty() {
        return Some(0);
    }
    u128::from_str_radix(s, 16).ok()
}

fn abi_pad_address(addr: &str) -> Result<String, ServiceError> {
    let valid = validate_evm_address(addr, "address")
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
    Ok(format!("{:0>64}", &valid[2..]))
}

impl DesktopService {
    pub fn reconcile_zama_on_startup(&self) {
        let data_dir = self.data_dir();
        if default_zama_journal_path(&data_dir).is_file() {
            let journal =
                OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(&data_dir));
            let _ = journal.mutate(|j| {
                mark_interrupted_ops_for_reconcile(j, Utc::now());
                Ok(())
            });
        }
    }

    pub fn teardown_zama_runtime(&self, _reason: &str) {
        if let Ok(mut slot) = self.zama_runtime.lock() {
            slot.teardown();
        }
    }

    /// Strictly side-effect-free snapshot of `Private → Zama`.
    pub fn zama_snapshot(&self, network: ZamaNetwork) -> ZamaServiceSnapshot {
        let data_dir = self.data_dir();
        let (locked, profile, offline, sgen, epoch) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                g.meta.locked,
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
                g.meta.service_generation,
                g.meta.policy_epoch,
            )
        };
        let tor_proxy = probe_private_funds_tor_socks(&data_dir);
        let has_relayer_key = data_dir.join(ZAMA_RELAYER_KEY_FILE).is_file();
        let egress = evaluate_zama_egress(
            profile,
            offline || locked,
            tor_proxy.is_some(),
            tor_proxy.as_deref(),
            network,
            has_relayer_key,
        );
        let meta = if locked {
            ZamaWalletMeta::default()
        } else {
            load_zama_wallet_meta(&data_dir)
        };
        let journal = load_zama_journal_read_only(&data_dir).unwrap_or_default();
        let volatile_balances = if locked || meta.is_watch_only {
            BTreeMap::new()
        } else {
            self.zama_runtime
                .lock()
                .map(|s| {
                    s.volatile_balances
                        .iter()
                        .filter(|((account, _), _)| meta.wallet_address.as_ref() == Some(account))
                        .map(|((_, wrapper), balance)| (wrapper.clone(), balance.clone()))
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
                saved_zama_signers(&data_dir)
            },
            has_original_signer: !locked && data_dir.join(ZAMA_WALLET_KEY_FILE).is_file(),
            has_relayer_api_key: has_relayer_key,
            worker_staged: locate_zama_worker_pair(&data_dir).is_some(),
            deployment: reviewed_zama_deployment(network),
            egress,
            journal,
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
        let save_error = |e: std::io::Error| {
            ServiceError::Worker(format!("Could not select the Zama wallet: {e}"))
        };
        OwnerOnlyJournal::<ZamaWalletMeta>::new(dir.join(ZAMA_WALLET_META_FILE)).mutate_typed(
            |meta| {
                // Serialize selection and key creation. Never replace an existing key.
                if let Some(key) = new_key {
                    let path = zama_key_file(&address);
                    if dir.join(&path).try_exists().map_err(save_error)? {
                        load_zama_signer(&dir, Some(&address))?;
                    } else {
                        seal_secret_string(&dir, &path, ZAMA_WALLET_KEY_AAD, key)?;
                    }
                }
                meta.wallet_address = Some(address);
                meta.is_watch_only = watch_only;
                Ok((true, ()))
            },
            save_error,
            save_error,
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

    /// A missing address explicitly selects the original single-file account.
    pub fn zama_select_signing_wallet(
        &self,
        address: Option<&str>,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        self.lock_inner().require_wallet_unlocked()?;
        let (address, _) = load_zama_signer(&self.data_dir(), address)?;
        self.select_zama_wallet(address, false, None)
    }

    pub fn zama_set_watch_only_wallet(
        &self,
        address: &str,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let valid = validate_evm_address(address, "walletAddress")
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        self.select_zama_wallet(valid, true, None)
    }

    pub fn zama_save_relayer_api_key(&self, api_key: &str) -> Result<(), ServiceError> {
        let data_dir = self.data_dir();
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            let _ = fs::remove_file(data_dir.join(ZAMA_RELAYER_KEY_FILE));
            return Ok(());
        }
        seal_secret_string(
            &data_dir,
            ZAMA_RELAYER_KEY_FILE,
            ZAMA_RELAYER_KEY_AAD,
            trimmed,
        )
    }

    fn zama_live_egress(
        &self,
        network: ZamaNetwork,
    ) -> Result<
        (
            SecurityProfile,
            bool,
            Option<String>,
            bool,
            ZamaEgressDecision,
        ),
        ServiceError,
    > {
        let data_dir = self.data_dir();
        let (locked, profile, offline) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                g.meta.locked,
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
            )
        };
        if locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before running Zama operations.".into(),
            ));
        }
        let tor_proxy = probe_private_funds_tor_socks(&data_dir);
        let has_relayer = data_dir.join(ZAMA_RELAYER_KEY_FILE).is_file();
        let egress = evaluate_zama_egress(
            profile,
            offline,
            tor_proxy.is_some(),
            tor_proxy.as_deref(),
            network,
            has_relayer,
        );
        if !egress.allowed {
            return Err(ServiceError::ExecutionBlocked(
                egress
                    .reason
                    .unwrap_or_else(|| "Zama operation blocked by live security posture.".into()),
            ));
        }
        Ok((profile, offline, tor_proxy, has_relayer, egress))
    }

    /// Calls the zero-network sandboxed `wallet/zama-worker` over stdio JSON-RPC while
    /// answering `broker_http` (Tor-routed, telemetry stripped, host-only API key) and
    /// `signer_request` (`sign_typed_data` via host EIP-712 signer; key never leaves Rust).
    fn call_zama_worker_op(
        &self,
        network: ZamaNetwork,
        op: &str,
        params: Value,
    ) -> Result<Value, ServiceError> {
        let data_dir = self.data_dir();
        let (profile, offline, tor_proxy, has_relayer, egress) = self.zama_live_egress(network)?;
        let (node_bin, worker_script) = locate_zama_worker_pair(&data_dir).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Install the SHA-256-verified anon_funds_zama runtime pack first.".into(),
            )
        })?;
        let dep = reviewed_zama_deployment(network);
        let tor = TorSocksResolver::new(tor_proxy.clone());
        let relayer_key =
            load_sealed_secret_string(&data_dir, ZAMA_RELAYER_KEY_FILE, ZAMA_RELAYER_KEY_AAD)?;

        let mut slot = self.zama_runtime.lock().unwrap_or_else(|e| e.into_inner());
        if slot.child.is_none() {
            let child = spawn_confined_zama_worker(&node_bin, &worker_script)
                .map_err(ServiceError::ExecutionBlocked)?;
            slot.child = Some(child);
        }
        slot.next_id = slot.next_id.saturating_add(1);
        let req_id = slot.next_id;
        let op_id = format!("zama-{}", Uuid::new_v4().simple());
        let req_bytes = serde_json::to_vec(&json!({
            "id": req_id,
            "opId": op_id,
            "op": op,
            "params": params,
        }))
        .map_err(|e| ServiceError::Worker(format!("Failed encoding Zama worker request: {e}")))?;

        let Some(child) = slot.child.as_mut() else {
            return Err(ServiceError::Worker("Zama worker is not running.".into()));
        };
        if let Err(err) = child.write_line(&req_bytes) {
            slot.teardown();
            return Err(ServiceError::Worker(err));
        }

        let mut subcalls = 0usize;
        loop {
            let raw = match child.read_line_bounded() {
                Ok(b) => b,
                Err(err) => {
                    slot.teardown();
                    return Err(ServiceError::Worker(err));
                }
            };
            let frame: Value = serde_json::from_slice(&raw)
                .map_err(|_| ServiceError::Worker("Zama worker returned malformed JSON.".into()))?;
            match frame.get("type").and_then(Value::as_str).unwrap_or("") {
                "broker_http" => {
                    subcalls += 1;
                    if subcalls > MAX_SUBCALLS_PER_OP {
                        slot.teardown();
                        return Err(ServiceError::Worker(
                            "Zama worker exceeded broker subcall cap.".into(),
                        ));
                    }
                    let bid = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let role_str = frame.get("role").and_then(Value::as_str).unwrap_or("");
                    let (role, pinned) = match role_str {
                        "zama_chain_rpc" => (
                            ZamaEndpointRole::ChainRpc,
                            dep.default_chain_rpc_url.as_str(),
                        ),
                        "zama_fhe_rpc" => (
                            ZamaEndpointRole::FheCoprocessorRpc,
                            dep.default_fhe_rpc_url.as_str(),
                        ),
                        "zama_relayer" => (
                            ZamaEndpointRole::RelayerApi,
                            dep.default_relayer_url.as_str(),
                        ),
                        other => {
                            let err = json!({
                                "type": "broker_http_reply",
                                "id": bid,
                                "error": { "code": "invalid_role", "message": format!("Unknown role '{other}'") }
                            });
                            let _ = child.write_line(&serde_json::to_vec(&err).unwrap_or_default());
                            continue;
                        }
                    };
                    let url = frame.get("url").and_then(Value::as_str).unwrap_or("");
                    let method = frame
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("POST");
                    let body_b64 = frame.get("bodyBase64").and_then(Value::as_str);
                    let headers: BTreeMap<String, String> = frame
                        .get("headers")
                        .and_then(Value::as_object)
                        .map(|m| {
                            m.iter()
                                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                                .collect()
                        })
                        .unwrap_or_default();
                    let res = self.runtime_bridge().block_on(execute_zama_broker_http(
                        &tor,
                        &ZamaBrokerHttpRequest {
                            role,
                            pinned_endpoint_url: pinned,
                            url,
                            method,
                            headers: &headers,
                            body_base64: body_b64,
                            relayer_api_key: relayer_key.as_deref(),
                            via_tor: egress.use_tor,
                        },
                    ));
                    let reply = match res {
                        Ok(ok) => json!({ "type": "broker_http_reply", "id": bid, "ok": ok }),
                        Err(msg) => json!({
                            "type": "broker_http_reply",
                            "id": bid,
                            "error": { "code": "broker_blocked", "message": msg }
                        }),
                    };
                    if let Err(err) =
                        child.write_line(&serde_json::to_vec(&reply).unwrap_or_default())
                    {
                        slot.teardown();
                        return Err(ServiceError::Worker(err));
                    }
                }
                "signer_request" => {
                    subcalls += 1;
                    let sid = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let action = frame.get("action").and_then(Value::as_str).unwrap_or("");
                    let reply = if action == "sign_typed_data" {
                        let p = frame.get("payload").cloned().unwrap_or(Value::Null);
                        let holder = params
                            .get("holder")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let key_res = zama_selected_signer(&data_dir, holder)
                            .and_then(|addr| load_zama_signer(&data_dir, Some(&addr)));
                        match key_res {
                            Ok((_, mut pk)) => {
                                let req = ZamaUserDecryptSignRequest {
                                    network,
                                    private_key_hex: pk.take().into(),
                                    verifying_contract: p
                                        .get("verifyingContract")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_owned(),
                                    public_key_hex: p
                                        .get("publicKeyHex")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_owned(),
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
                                let posture = ZamaSigningPosture {
                                    profile,
                                    offline_enforced: offline,
                                    prefer_tor: egress.use_tor,
                                    tor_socks_proxy: tor_proxy.as_deref(),
                                    has_user_relayer_api_key: has_relayer,
                                };
                                match sign_zama_user_decrypt_eip712(posture, req) {
                                    Ok(signed) => {
                                        json!({ "type": "signer_reply", "id": sid, "ok": signed })
                                    }
                                    Err(e) => json!({
                                        "type": "signer_reply",
                                        "id": sid,
                                        "error": { "code": e.code(), "message": e.to_string() }
                                    }),
                                }
                            }
                            Err(_) => json!({
                                "type": "signer_reply",
                                "id": sid,
                                "error": { "code": "wallet_key_missing", "message": "Reopen the selected signing account." }
                            }),
                        }
                    } else {
                        json!({
                            "type": "signer_reply",
                            "id": sid,
                            "error": { "code": "unsupported_signer_action", "message": format!("Unsupported signer action '{action}'") }
                        })
                    };
                    if let Err(err) =
                        child.write_line(&serde_json::to_vec(&reply).unwrap_or_default())
                    {
                        slot.teardown();
                        return Err(ServiceError::Worker(err));
                    }
                }
                "reply" => {
                    if let Some(ok) = frame.get("ok") {
                        return Ok(ok.clone());
                    }
                    let msg = frame
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("Zama worker operation failed.");
                    return Err(ServiceError::Worker(msg.to_owned()));
                }
                _ => {}
            }
        }
    }

    /// Queries Zama's pinned onchain `ConfidentialTokenWrappersRegistry` (`isValid` + `wrapper`)
    /// and token observer policy strictly over Tor, then persists to the Zama journal.
    pub fn zama_verify_wrapper_onchain(
        &self,
        network: ZamaNetwork,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let (_, _, tor_proxy, _, egress) = self.zama_live_egress(network)?;
        let dep = reviewed_zama_deployment(network);
        let registry = dep.wrapper_registry_address.as_deref().ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "No reviewed Zama wrapper registry for this network.".into(),
            )
        })?;
        let asset = dep.curated_assets.first().ok_or_else(|| {
            ServiceError::ExecutionBlocked("No curated Zama asset for this network.".into())
        })?;
        let tor = TorSocksResolver::new(tor_proxy);
        let data_dir = self.data_dir();
        let wallet_meta = load_zama_wallet_meta(&data_dir);

        // getConfidentialToken(address) -> (address wrapper, bool isValid) or getWrapper(address)
        let call_data = format!(
            "0x{}{}",
            selector_hex("getConfidentialToken(address)"),
            abi_pad_address(&asset.underlying_address)?
        );
        let raw_res = self
            .runtime_bridge()
            .block_on(zama_eth_rpc_call(
                &tor,
                &dep.default_chain_rpc_url,
                egress.use_tor,
                "eth_call",
                json!([{ "to": registry, "data": call_data }, "latest"]),
            ))
            .map_err(ServiceError::Worker)?;
        let bytes = hex::decode(
            raw_res
                .as_str()
                .unwrap_or_default()
                .trim()
                .trim_start_matches("0x"),
        )
        .unwrap_or_default();
        let (wrapper_opt, is_valid) = if bytes.len() >= 64 {
            let w_addr = format!("0x{}", hex::encode(&bytes[12..32]));
            let valid_flag = bytes[63] != 0;
            (Some(w_addr), valid_flag)
        } else if bytes.len() >= 32 {
            let w_addr = format!("0x{}", hex::encode(&bytes[12..32]));
            let is_valid_call = format!(
                "0x{}{}",
                selector_hex("isValid(address)"),
                abi_pad_address(&w_addr).unwrap_or_default()
            );
            let flag_raw = self
                .runtime_bridge()
                .block_on(zama_eth_rpc_call(
                    &tor,
                    &dep.default_chain_rpc_url,
                    egress.use_tor,
                    "eth_call",
                    json!([{ "to": registry, "data": is_valid_call }, "latest"]),
                ))
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let flag = hex::decode(flag_raw.trim_start_matches("0x"))
                .ok()
                .is_some_and(|b| b.last().copied().unwrap_or(0) != 0);
            (Some(w_addr), flag)
        } else {
            (None, false)
        };

        let block_num = self
            .runtime_bridge()
            .block_on(zama_eth_rpc_call(
                &tor,
                &dep.default_chain_rpc_url,
                egress.use_tor,
                "eth_blockNumber",
                json!([]),
            ))
            .ok()
            .and_then(|v| parse_rpc_hex_u128(&v))
            .unwrap_or(0) as u64;

        let observer_policy = match (&wrapper_opt, &wallet_meta.wallet_address) {
            (Some(wrapper), Some(holder)) if is_valid => {
                let obs_call = format!(
                    "0x{}{}",
                    selector_hex("observer(address)"),
                    abi_pad_address(holder)?
                );
                match self.runtime_bridge().block_on(zama_eth_rpc_call(
                    &tor,
                    &dep.default_chain_rpc_url,
                    egress.use_tor,
                    "eth_call",
                    json!([{ "to": wrapper, "data": obs_call }, "latest"]),
                )) {
                    Ok(v) => {
                        let b = hex::decode(
                            v.as_str()
                                .unwrap_or_default()
                                .trim()
                                .trim_start_matches("0x"),
                        )
                        .unwrap_or_default();
                        if b.len() >= 32 && b[12..32].iter().any(|&x| x != 0) {
                            Some(ZamaTokenObserverPolicy::Appointed {
                                observer_address: format!("0x{}", hex::encode(&b[12..32])),
                                checked_at_block: block_num,
                                checked_at_rfc3339: Utc::now().to_rfc3339(),
                                holder_revocable: false,
                            })
                        } else if b.len() >= 32 {
                            Some(ZamaTokenObserverPolicy::NoneDetected {
                                checked_at_block: block_num,
                                checked_at_rfc3339: Utc::now().to_rfc3339(),
                                holder_revocable: false,
                            })
                        } else {
                            Some(ZamaTokenObserverPolicy::Unknown {
                                reason: "Wrapper did not expose observer(address).".into(),
                                holder_revocable: false,
                            })
                        }
                    }
                    Err(_) => Some(ZamaTokenObserverPolicy::Unknown {
                        reason: "Observer query unavailable on this wrapper deployment.".into(),
                        holder_revocable: false,
                    }),
                }
            }
            _ => Some(ZamaTokenObserverPolicy::Unknown {
                reason: "Create or select a Zama account before inspecting per-holder observers."
                    .into(),
                holder_revocable: false,
            }),
        };

        persist_verified_wrapper(
            &data_dir,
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

    /// Decrypts the confidential balance inside the zero-network worker using a host-signed
    /// EIP-712 `UserDecryptRequestVerification` and holds the result strictly in volatile memory.
    pub fn zama_reveal_balance(
        &self,
        network: ZamaNetwork,
        wrapper_address: &str,
        expected_holder: &str,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let data_dir = self.data_dir();
        let holder = zama_selected_signer(&data_dir, expected_holder)?;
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
        let bal_str = res
            .get("clearBalanceAtomic")
            .or_else(|| res.get("balance"))
            .and_then(Value::as_str)
            .unwrap_or("0")
            .to_owned();
        if let Ok(mut slot) = self.zama_runtime.lock() {
            slot.volatile_balances
                .insert((holder, wrapper_address.to_ascii_lowercase()), bal_str);
        }
        Ok(self.zama_snapshot(network))
    }

    /// Executes a reviewed Zama on-chain action (wrap, confidential send, 2-phase unwrap,
    /// finalize unwrap, ERC-7984 operator, or ACL delegated viewer) with fresh OS presence,
    /// `ApprovalBindingV3` revalidation, host secp256k1 EIP-1559 signing, and Tor RPC broadcast.
    pub fn zama_execute_action(
        &self,
        req: &ZamaActionRequest,
        expected_sender: &str,
        presence: &PresenceEvidence,
    ) -> Result<ZamaOperationRecord, ServiceError> {
        let data_dir = self.data_dir();
        let sender = zama_selected_signer(&data_dir, expected_sender)?;
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.require_wallet_unlocked()?;
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
                return Err(ServiceError::PresenceFailed(
                    "Fresh verified OS owner presence is required to sign a Zama transaction."
                        .into(),
                ));
            }
        }
        let (profile, offline, tor_proxy, has_relayer, egress) =
            self.zama_live_egress(req.network)?;
        let dep = reviewed_zama_deployment(req.network);
        let (_, mut pk_hex) = load_zama_signer(&data_dir, Some(&sender))?;

        // Build transaction calldata via host ABI encoder (for ACL/Operator/Approve) or sandboxed worker (FHE ops).
        let (target_to, calldata_hex, prepared_digest, approve_step) = match req.kind {
            ZamaOperationKind::GrantDecryption => {
                let acl = dep.acl_contract_address.clone().ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "No reviewed Zama ACL contract configured.".into(),
                    )
                })?;
                let exp = req
                    .expiry_unix
                    .unwrap_or_else(|| (Utc::now().timestamp() + 7 * 86_400) as u64);
                let data = encode_zama_acl_delegate_calldata(
                    &req.recipient_or_target,
                    &req.wrapper_address,
                    exp,
                )
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
                let dig = format!(
                    "sha256:{}",
                    cloak_core::trust_bundle::sha256_hex(data.as_bytes())
                );
                (acl, data, dig, None)
            }
            ZamaOperationKind::RevokeDecryption => {
                let acl = dep.acl_contract_address.clone().ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "No reviewed Zama ACL contract configured.".into(),
                    )
                })?;
                let data =
                    encode_zama_acl_revoke_calldata(&req.recipient_or_target, &req.wrapper_address)
                        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
                let dig = format!(
                    "sha256:{}",
                    cloak_core::trust_bundle::sha256_hex(data.as_bytes())
                );
                (acl, data, dig, None)
            }
            ZamaOperationKind::SetOperator => {
                let until = req
                    .expiry_unix
                    .unwrap_or_else(|| (Utc::now().timestamp() + 7 * 86_400) as u64);
                let data = encode_zama_set_operator_calldata(&req.recipient_or_target, until)
                    .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
                let dig = format!(
                    "sha256:{}",
                    cloak_core::trust_bundle::sha256_hex(data.as_bytes())
                );
                (req.wrapper_address.clone(), data, dig, None)
            }
            ZamaOperationKind::RevokeOperator => {
                let data = encode_zama_set_operator_calldata(&req.recipient_or_target, 0)
                    .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
                let dig = format!(
                    "sha256:{}",
                    cloak_core::trust_bundle::sha256_hex(data.as_bytes())
                );
                (req.wrapper_address.clone(), data, dig, None)
            }
            ZamaOperationKind::MakeConfidential => {
                let amt: u128 = req.amount_atomic.trim().parse().map_err(|_| {
                    ServiceError::ExecutionBlocked("Invalid atomic wrap amount.".into())
                })?;
                let prep = self.call_zama_worker_op(
                    req.network,
                    "prepare_wrap",
                    json!({
                        "network": req.network.as_str(),
                        "wrapperAddress": req.wrapper_address,
                        "recipient": sender,
                        "amountAtomic": req.amount_atomic,
                        "wrapperVerificationStatus": "verifiedValid",
                    }),
                )?;
                let tx = prep.get("transaction").cloned().unwrap_or(Value::Null);
                let to = tx
                    .get("to")
                    .and_then(Value::as_str)
                    .unwrap_or(&req.wrapper_address)
                    .to_owned();
                let data = tx
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServiceError::Worker("Zama worker prepare_wrap missing data.".into())
                    })?
                    .to_owned();
                let dig = prep
                    .get("preparedTxDigest")
                    .and_then(Value::as_str)
                    .unwrap_or(
                        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                    )
                    .to_owned();
                let step1 = req.underlying_token_address.as_deref().map(|tok| {
                    encode_exact_erc20_approve_calldata(&req.wrapper_address, amt)
                        .map(|approve_data| (tok.to_owned(), approve_data))
                });
                let approve_pair = match step1 {
                    Some(Ok(pair)) => Some(pair),
                    Some(Err(e)) => return Err(ServiceError::ExecutionBlocked(e.to_string())),
                    None => None,
                };
                (to, data, dig, approve_pair)
            }
            ZamaOperationKind::ConvertToPublic if req.existing_op_id.is_some() => {
                let op_id = req.existing_op_id.as_deref().ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "Unwrap finalization requires an existing operation ID.".into(),
                    )
                })?;
                let journal = load_zama_journal_read_only(&data_dir)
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
                let prep = self.call_zama_worker_op(
                    req.network,
                    "check_and_prepare_finalize_unwrap",
                    json!({
                        "network": req.network.as_str(),
                        "wrapperAddress": req.wrapper_address,
                        "burntAmountHandle": handle,
                        "relayerUrl": dep.default_relayer_url,
                        "wrapperVerificationStatus": "verifiedValid",
                    }),
                )?;
                let tx = prep.get("transaction").cloned().unwrap_or(Value::Null);
                let to = tx
                    .get("to")
                    .and_then(Value::as_str)
                    .unwrap_or(&req.wrapper_address)
                    .to_owned();
                let data = tx
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServiceError::Worker("FinalizeUnwrap proof not ready yet.".into())
                    })?
                    .to_owned();
                let dig = prep
                    .get("preparedTxDigest")
                    .and_then(Value::as_str)
                    .unwrap_or(
                        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                    )
                    .to_owned();
                (to, data, dig, None)
            }
            ZamaOperationKind::ConfidentialTransfer | ZamaOperationKind::ConvertToPublic => {
                let worker_op = if req.kind == ZamaOperationKind::ConfidentialTransfer {
                    "prepare_confidential_transfer"
                } else {
                    "prepare_unwrap"
                };
                let prep = self.call_zama_worker_op(
                    req.network,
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
                )?;
                let tx = prep.get("transaction").cloned().unwrap_or(Value::Null);
                let to = tx
                    .get("to")
                    .and_then(Value::as_str)
                    .unwrap_or(&req.wrapper_address)
                    .to_owned();
                let data = tx
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServiceError::Worker(format!("Zama worker {worker_op} missing data."))
                    })?
                    .to_owned();
                let dig = prep
                    .get("preparedTxDigest")
                    .and_then(Value::as_str)
                    .unwrap_or(
                        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                    )
                    .to_owned();
                (to, data, dig, None)
            }
        };

        let now = Utc::now();
        let intent = ZamaApprovalIntent {
            network: req.network,
            kind: req.kind,
            stage: cloak_core::approval_contract::ApprovalStage::Execute,
            wrapper_address: req.wrapper_address.clone(),
            recipient_or_target: req.recipient_or_target.clone(),
            plaintext_amount_atomic: req.amount_atomic.clone(),
            max_fee_wei: req.max_fee_wei.clone(),
            max_cost_micro_usd: 0,
            currency: req.asset_symbol.clone(),
            prepared_tx_digest: prepared_digest,
        };
        let review = prepare_zama_approval_review(
            &data_dir,
            profile,
            offline,
            egress.use_tor,
            tor_proxy.as_deref(),
            has_relayer,
            &intent,
            req.source_proposal_id.as_deref(),
            self.owner_principal_id,
            &self.device_id,
            300,
            now,
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;

        let tor = TorSocksResolver::new(tor_proxy.clone());
        let nonce_val = self
            .runtime_bridge()
            .block_on(zama_eth_rpc_call(
                &tor,
                &dep.default_chain_rpc_url,
                egress.use_tor,
                "eth_getTransactionCount",
                json!([sender, "pending"]),
            ))
            .map_err(ServiceError::Worker)?;
        let mut nonce = parse_rpc_hex_u128(&nonce_val).unwrap_or(0) as u64;
        let gas_price_val = self
            .runtime_bridge()
            .block_on(zama_eth_rpc_call(
                &tor,
                &dep.default_chain_rpc_url,
                egress.use_tor,
                "eth_gasPrice",
                json!([]),
            ))
            .map_err(ServiceError::Worker)?;
        let base_fee = parse_rpc_hex_u128(&gas_price_val)
            .unwrap_or(1_500_000_000)
            .max(1_000_000);
        let priority_fee = (base_fee / 5).max(100_000_000);
        let max_fee = base_fee.saturating_mul(2).max(priority_fee);

        let posture = ZamaSigningPosture {
            profile,
            offline_enforced: offline,
            prefer_tor: egress.use_tor,
            tor_socks_proxy: tor_proxy.as_deref(),
            has_user_relayer_api_key: has_relayer,
        };

        let mut prior_fee_wei = "0".to_owned();
        if let Some((erc20_token, approve_data)) = approve_step {
            zama_selected_signer(&data_dir, &sender)?;
            let signed_approve = sign_zama_eip1559_tx(
                &data_dir,
                posture,
                ZamaSignEip1559Request {
                    binding: review.clone(),
                    intent: intent.clone(),
                    source_proposal_id: req.source_proposal_id.clone(),
                    private_key_hex: pk_hex.to_string().into(),
                    to: erc20_token.clone(),
                    data_hex: approve_data,
                    value_wei: "0".into(),
                    nonce,
                    gas_limit: 90_000,
                    max_priority_fee_per_gas_wei: priority_fee.to_string(),
                    max_fee_per_gas_wei: max_fee.to_string(),
                    prior_step_max_fee_wei: "0".into(),
                    allowed_approve_token: Some(erc20_token),
                    actual_cost_micro_usd: 0,
                },
                now,
            )
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
            let _ = self
                .runtime_bridge()
                .block_on(zama_eth_rpc_call(
                    &tor,
                    &dep.default_chain_rpc_url,
                    egress.use_tor,
                    "eth_sendRawTransaction",
                    json!([signed_approve.signed_raw_tx_hex]),
                ))
                .map_err(ServiceError::Worker)?;
            nonce = nonce.saturating_add(1);
            prior_fee_wei = signed_approve.max_possible_fee_wei;
        }

        zama_selected_signer(&data_dir, &sender)?;
        let signed = sign_zama_eip1559_tx(
            &data_dir,
            posture,
            ZamaSignEip1559Request {
                binding: review.clone(),
                intent: intent.clone(),
                source_proposal_id: req.source_proposal_id.clone(),
                private_key_hex: pk_hex.take().into(),
                to: target_to,
                data_hex: calldata_hex,
                value_wei: "0".into(),
                nonce,
                gas_limit: 650_000,
                max_priority_fee_per_gas_wei: priority_fee.to_string(),
                max_fee_per_gas_wei: max_fee.to_string(),
                prior_step_max_fee_wei: prior_fee_wei,
                allowed_approve_token: None,
                actual_cost_micro_usd: 0,
            },
            now,
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;

        let broadcast_hash = self
            .runtime_bridge()
            .block_on(zama_eth_rpc_call(
                &tor,
                &dep.default_chain_rpc_url,
                egress.use_tor,
                "eth_sendRawTransaction",
                json!([signed.signed_raw_tx_hex]),
            ))
            .map_err(ServiceError::Worker)?
            .as_str()
            .unwrap_or(&signed.tx_hash)
            .to_owned();

        if req.kind == ZamaOperationKind::ConvertToPublic
            && let Some(op_id) = req.existing_op_id.as_deref()
        {
            return complete_unwrap_finalization(
                &data_dir,
                op_id,
                Some(&broadcast_hash),
                false,
                Some(&signed.approval_binding_digest),
                Utc::now(),
            )
            .map_err(|e| ServiceError::Worker(e.to_string()));
        }

        let outcome = execute_verified_zama_action(
            &data_dir,
            profile,
            offline,
            egress.use_tor,
            tor_proxy.as_deref(),
            has_relayer,
            ZamaExecuteRequest {
                binding: review,
                intent,
                asset_symbol: req.asset_symbol.clone(),
                underlying_token: req.underlying_token_address.clone(),
                unwrap_request_id: None,
                burnt_amount_handle: None,
                existing_op_id: req.existing_op_id.clone(),
                source_proposal_id: req.source_proposal_id.clone(),
                broadcast_tx_hash: broadcast_hash,
                actual_cost_micro_usd: 0,
            },
            Utc::now(),
        )
        .map_err(|e| ServiceError::Worker(e.to_string()))?;

        Ok(outcome.operation)
    }

    pub fn zama_reconcile_receipts(
        &self,
        network: ZamaNetwork,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        let data_dir = self.data_dir();
        let (_, _, tor_proxy, _, egress) = self.zama_live_egress(network)?;
        let dep = reviewed_zama_deployment(network);
        let tor = TorSocksResolver::new(tor_proxy);
        let journal = load_zama_journal_read_only(&data_dir)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        for op in journal.operations {
            if op.network != network {
                continue;
            }
            if matches!(
                op.phase,
                ZamaOperationPhase::Submitted | ZamaOperationPhase::Confirming
            ) && let Some(ref tx_hash) = op.tx_hash
            {
                if let Ok(rcpt) = self.runtime_bridge().block_on(zama_eth_rpc_call(
                    &tor,
                    &dep.default_chain_rpc_url,
                    egress.use_tor,
                    "eth_getTransactionReceipt",
                    json!([tx_hash]),
                )) {
                    let (succeeded, block_num) = if rcpt.is_null() {
                        (None, None)
                    } else {
                        let ok = rcpt.get("status").and_then(Value::as_str) == Some("0x1");
                        let blk = rcpt
                            .get("blockNumber")
                            .and_then(parse_rpc_hex_u128)
                            .map(|v| v as u64);
                        (Some(ok), blk)
                    };
                    let _ = reconcile_zama_operation_receipt(
                        &data_dir,
                        &op.op_id,
                        tx_hash,
                        succeeded,
                        block_num,
                        Utc::now(),
                    );
                }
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
                let _ = advance_unwrap_to_ready_to_finish(&data_dir, &op.op_id, handle, Utc::now());
            }
        }
        Ok(self.zama_snapshot(network))
    }

    pub fn zama_manage_access_grant_local(
        &self,
        req: ZamaAccessGrantRequest,
    ) -> Result<ZamaServiceSnapshot, ServiceError> {
        if self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .meta
            .locked
        {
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
