//! `Private → Aztec` + `zk.money` + Revolut zkTLS desktop service domain.
//!
//! Security & lifecycle invariants:
//! - Spawns `cloak-aztec-helper` strictly inside 3-OS zero-network confinement (macOS
//!   `/usr/bin/sandbox-exec (deny network*)`, Linux `bwrap --unshare-net`, Windows AppContainer).
//! - SQLCipher DB key is sealed in OS Keychain / DPAPI / Secret Service via `SecretStore` and
//!   passed strictly over stdin (never CLI args or env vars).
//! - Every `broker_http` and `zk.money`/Oxide L1 `eth_call` routes through `cloak-core`'s
//!   `TorSocksResolver` (`no_proxy()`, `redirect::Policy::none()`) with zero clearnet fallback.
//! - Revolut zkTLS proof intake executes REAL cryptographic verification (`verify_zktls_proof`)
//!   and never trusts unverified client booleans.
//! - Unconditional teardown on lock, sleep, offline, `LocalOnly`, Tor loss, rail switch, or drop.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use cloak_core::TorSocksResolver;
use cloak_core::aztec::handoff::AztecClaimUpdate;
use cloak_core::aztec::{
    AztecActionGraph, AztecActionGraphInput, AztecCompanionSummary, AztecNetwork,
    AztecPersistedStatusSummary, AztecZkTlsApprovalIntent, AztecZkTlsCreateRequest,
    AztecZkTlsHandoffListResponse, AztecZkTlsHandoffSession, AztecZkTlsProofSubmission,
    AztecZkTlsStatus, ZkMoneyFundingAsset, ZkMoneyFundingQuote, ZkMoneyHandleLookup,
    ZkMoneyInspectedLink, ZkMoneyOxideVerification, ZkTlsVerifyConfig,
    approve_aztec_handoff_in_journal, create_aztec_handoff_in_journal,
    decline_aztec_handoff_in_journal, encode_v3_request_link, execute_aztec_broker_http,
    inspect_zkmoney_url, load_aztec_handoff_journal_read_only, load_aztec_status_read_only,
    mint_aztec_handoff_approval_binding, record_aztec_handoff_settlement,
    resolve_zkmoney_handle_tor, save_aztec_status_summary, submit_aztec_handoff_proof_in_journal,
    verify_oxide_enclave_and_portal_tor,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::verify_sidecar_before_spawn;
use cloak_core::storage::{
    ProcessJobObject, SecretStore, make_owner_only_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, spawn_managed_child, write_owner_only_atomically,
};
use cloak_core::trust_bundle::encode_standard_base64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::agent_home::{live_posture_from_meta, resolve_live_policy_for_mutation};
use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::custody_bridge::probe_private_funds_tor_socks;
use crate::service::{DesktopService, wire_to_profile};

const AZTEC_DB_KEY_FILE: &str = "aztec/db-key.enc";
const AZTEC_DB_KEY_AAD: &[u8] = b"regents-cloak/aztec-db-key/v1";
const MAX_HELPER_LINE_BYTES: usize = 8 * 1024 * 1024;
const MAX_BACKUP_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_BROKER_SUBCALLS_PER_OP: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecTokenBalanceView {
    pub symbol: String,
    pub contract_address: String,
    pub balance_atomic: String,
    pub decimals: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecBridgeClaimView {
    pub claim_id: String,
    pub symbol: String,
    pub amount_atomic: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecAuthWitView {
    pub id: String,
    pub caller_address: String,
    pub action_label: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecTxView {
    pub tx_id: String,
    pub kind: String,
    pub status: String,
    pub tx_hash: Option<String>,
    pub updated_at: String,
}

/// Secret-free snapshot of `Private → Aztec` + `zk.money` + Revolut zkTLS state.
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

enum ConfinedAztecChild {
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

impl ConfinedAztecChild {
    fn write_line(&mut self, line: &[u8]) -> Result<(), String> {
        match self {
            #[cfg(unix)]
            Self::Unix { stdin, .. } => stdin
                .write_all(line)
                .and_then(|_| stdin.write_all(b"\n"))
                .and_then(|_| stdin.flush())
                .map_err(|e| format!("Aztec helper stdin write failed: {e}")),
            #[cfg(windows)]
            Self::Windows { stdin, .. } => stdin
                .write_all(line)
                .and_then(|_| stdin.write_all(b"\n"))
                .and_then(|_| stdin.flush())
                .map_err(|e| format!("Aztec helper stdin write failed: {e}")),
        }
    }

    fn read_line_bounded(&mut self) -> Result<Vec<u8>, String> {
        let mut buf = Vec::new();
        let res = match self {
            #[cfg(unix)]
            Self::Unix { stdout, .. } => stdout
                .take(MAX_HELPER_LINE_BYTES as u64 + 1)
                .read_until(b'\n', &mut buf),
            #[cfg(windows)]
            Self::Windows { stdout, .. } => stdout
                .take(MAX_HELPER_LINE_BYTES as u64 + 1)
                .read_until(b'\n', &mut buf),
        };
        res.map_err(|e| format!("Aztec helper stdout read failed: {e}"))?;
        if buf.is_empty() || buf.len() > MAX_HELPER_LINE_BYTES {
            return Err("Aztec helper exited or exceeded 8 MiB IPC frame limit.".into());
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

impl Drop for ConfinedAztecChild {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[derive(Default)]
pub(crate) struct AztecRuntimeSlot {
    child: Option<ConfinedAztecChild>,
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

impl AztecRuntimeSlot {
    fn bridge_account(&self, network: AztecNetwork) -> Result<&str, ServiceError> {
        self.account_address
            .as_deref()
            .filter(|addr| {
                !addr.is_empty()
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
            );
            c.terminate();
        }
        self.account_open = false;
        self.account_address = None;
        self.account_type = None;
        self.balances.clear();
        self.pending_claims.clear();
        self.authwits.clear();
        self.recent_txs.clear();
        self.session_generation = self.session_generation.saturating_add(1);
    }
}

impl Drop for AztecRuntimeSlot {
    fn drop(&mut self) {
        self.teardown();
    }
}

fn locate_aztec_helper_binary(data_dir: &Path) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "cloak-aztec-helper.exe"
    } else {
        "cloak-aztec-helper"
    };
    #[cfg(debug_assertions)]
    if let Ok(env_path) = std::env::var("CLOAK_AZTEC_HELPER_BIN") {
        let p = PathBuf::from(env_path.trim());
        if p.is_file() && reject_symlink_path(&p).is_ok() {
            return Some(p);
        }
    }
    let mut cands = vec![
        data_dir
            .join("runtime-packs")
            .join("anon_funds_aztec")
            .join(bin_name),
        data_dir
            .join("packs")
            .join("anon_funds_aztec")
            .join(bin_name),
        data_dir.join("binaries").join(bin_name),
    ];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        cands.push(dir.join(bin_name));
        cands.push(dir.join("../Resources/anon_funds_aztec").join(bin_name));
    }
    cands.into_iter().find(|p| {
        fs::symlink_metadata(p)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0)
    })
}

fn aztec_db_path(data_dir: &Path, network: AztecNetwork) -> PathBuf {
    data_dir.join("aztec").join(format!(
        "custody-{}.sqlcipher",
        network.helper_network_arg()
    ))
}

fn load_or_create_aztec_db_key_hex(data_dir: &Path) -> Result<String, ServiceError> {
    let aztec_dir = data_dir.join("aztec");
    make_owner_only_dir(&aztec_dir)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not prepare aztec dir: {e}")))?;
    let key_path = data_dir.join(AZTEC_DB_KEY_FILE);
    reject_symlink_path(&key_path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe Aztec key path: {e}")))?;
    let store = SecretStore::new(data_dir);
    if let Some(sealed) = read_bounded_regular_file_if_present(&key_path, 4096, "Aztec DB key")
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read Aztec key: {e}")))?
    {
        let mut plain = store.unprotect(&sealed, AZTEC_DB_KEY_AAD).map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Could not unseal Aztec key: {e}"))
        })?;
        let out = hex::encode(&plain);
        plain.fill(0);
        if out.len() == 64 {
            return Ok(out);
        }
    }
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let sealed = store
        .protect(&raw, AZTEC_DB_KEY_AAD)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not seal Aztec key: {e}")))?;
    write_owner_only_atomically(&key_path, &sealed)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not persist Aztec key: {e}")))?;
    let out = hex::encode(raw);
    raw.fill(0);
    Ok(out)
}

#[cfg(target_os = "macos")]
fn build_macos_zero_net_seatbelt(canonical_aztec_dir: &Path) -> Result<String, String> {
    let p = canonical_aztec_dir.to_string_lossy();
    if p.bytes()
        .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | b'(' | b')'))
    {
        return Err("Unsafe characters in Aztec data path.".into());
    }
    Ok(format!(
        "(version 1)\n\
         (deny default)\n\
         (deny network*)\n\
         (allow process-exec)\n\
         (allow process-fork)\n\
         (allow signal (target self))\n\
         (allow sysctl-read)\n\
         (allow file-read*)\n\
         (allow file-write* (literal \"/dev/null\") (subpath \"{p}\"))\n"
    ))
}

fn spawn_confined_aztec_helper(
    binary: &Path,
    data_dir: &Path,
) -> Result<ConfinedAztecChild, String> {
    reject_symlink_path(binary).map_err(|e| format!("Unsafe Aztec helper path: {e}"))?;
    #[cfg(not(debug_assertions))]
    {
        let manifest = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| {
                "Bundled manifest.json is required to verify cloak-aztec-helper.".to_owned()
            })?;
        verify_sidecar_against_manifest(binary, &manifest)
            .map_err(|e| format!("Aztec helper SHA-256 manifest verification failed: {e}"))?;
    }
    verify_sidecar_before_spawn(binary)
        .map_err(|e| format!("Aztec helper binary integrity check failed: {e}"))?;

    let aztec_dir = data_dir.join("aztec");
    make_owner_only_dir(&aztec_dir)
        .map_err(|e| format!("Could not prepare owner-only Aztec directory: {e}"))?;
    let canonical_dir = fs::canonicalize(&aztec_dir)
        .map_err(|e| format!("Could not canonicalize Aztec dir: {e}"))?;
    let canonical_bin = fs::canonicalize(binary)
        .map_err(|e| format!("Could not canonicalize Aztec helper: {e}"))?;

    #[cfg(target_os = "macos")]
    {
        let profile = build_macos_zero_net_seatbelt(&canonical_dir)?;
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p")
            .arg(profile)
            .arg(&canonical_bin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_managed_child(cmd)
            .map_err(|e| format!("Could not spawn sandboxed cloak-aztec-helper: {e}"))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("Aztec helper stdio pipes unavailable.".into());
        };
        Ok(ConfinedAztecChild::Unix {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            _job: job,
        })
    }

    #[cfg(target_os = "linux")]
    {
        use cloak_core::linux_sandbox::{LinuxSandboxPolicy, wrap_command_with_bwrap};
        let parent = canonical_bin
            .parent()
            .ok_or_else(|| "Aztec helper has no parent directory.".to_owned())?;
        let policy = LinuxSandboxPolicy::zero_egress_worker(
            &canonical_bin,
            vec![parent.to_path_buf()],
            &canonical_dir,
        );
        let mut cmd = wrap_command_with_bwrap(&policy, &canonical_bin, &[])
            .map_err(|e| format!("Linux bwrap zero-network confinement failed: {e}"))?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_managed_child(cmd)
            .map_err(|e| format!("Could not spawn bwrap cloak-aztec-helper: {e}"))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("Aztec helper stdio pipes unavailable.".into());
        };
        Ok(ConfinedAztecChild::Unix {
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
        let parent = canonical_bin
            .parent()
            .ok_or_else(|| "Aztec helper has no parent directory.".to_owned())?;
        let spec = AppContainerSpawnSpec {
            profile: AppContainerProfileId::CloakAgentWorker,
            network: NetworkCapabilityPolicy::ZeroNetwork,
            stdio: StdioPolicy::PipedStdioNullStderr,
            executable: canonical_bin.clone(),
            args: Vec::new(),
            working_dir: parent.to_path_buf(),
            env: Vec::new(),
            readonly_dirs: vec![parent.to_path_buf()],
            readwrite_dirs: vec![canonical_dir],
            max_active_processes: Some(2),
            max_job_memory_bytes: Some(1024 * 1024 * 1024),
            allow_dynamic_code: false,
        };
        let mut child = spawn_in_appcontainer(&spec)
            .map_err(|e| format!("Windows AppContainer Aztec helper startup failed: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            let _ = child.terminate();
            return Err("Aztec helper stdio pipes unavailable.".into());
        };
        Ok(ConfinedAztecChild::Windows {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (canonical_dir, canonical_bin);
        Err("Zero-network confinement for cloak-aztec-helper is unsupported on this OS.".into())
    }
}

fn parse_balances_into_slot(slot: &mut AztecRuntimeSlot, val: &Value) {
    if let Some(addr) = val.get("accountAddress").and_then(Value::as_str) {
        slot.account_address = Some(addr.to_owned());
    }
    if let Some(kind) = val.get("accountType").and_then(Value::as_str) {
        slot.account_type = Some(kind.to_owned());
    }
    if let Some(blk) = val.get("syncedBlock").and_then(Value::as_u64) {
        slot.synced_block = blk;
    }
    if let Some(st) = val.get("status").and_then(Value::as_str) {
        slot.needs_reconcile = matches!(st, "reconciling" | "outcome_unknown");
    }
    if let Some(arr) = val.get("balances").and_then(Value::as_array) {
        slot.balances = arr
            .iter()
            .filter_map(|item| {
                Some(AztecTokenBalanceView {
                    symbol: item.get("symbol")?.as_str()?.to_owned(),
                    contract_address: item
                        .get("tokenAddress")
                        .or_else(|| item.get("contractAddress"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    balance_atomic: item
                        .get("balanceAtomic")
                        .or_else(|| item.get("amountAtomic"))
                        .and_then(Value::as_str)
                        .unwrap_or("0")
                        .to_owned(),
                    decimals: item.get("decimals").and_then(Value::as_u64).unwrap_or(18) as u8,
                })
            })
            .collect();
    }
    if let Some(arr) = val.get("pendingBridgeClaims").and_then(Value::as_array) {
        slot.pending_claims = arr
            .iter()
            .filter_map(|item| {
                Some(AztecBridgeClaimView {
                    claim_id: item.get("claimId")?.as_str()?.to_owned(),
                    symbol: item
                        .get("symbol")
                        .and_then(Value::as_str)
                        .unwrap_or("DAI")
                        .to_owned(),
                    amount_atomic: item
                        .get("amountAtomic")
                        .and_then(Value::as_str)
                        .unwrap_or("0")
                        .to_owned(),
                    status: item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("prepared")
                        .to_owned(),
                })
            })
            .collect();
    }
    if let Some(arr) = val.get("authwits").and_then(Value::as_array) {
        slot.authwits = arr
            .iter()
            .filter_map(|item| {
                Some(AztecAuthWitView {
                    id: item.get("id")?.as_str()?.to_owned(),
                    caller_address: item
                        .get("callerAddress")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    action_label: item
                        .get("actionLabel")
                        .and_then(Value::as_str)
                        .unwrap_or("AuthWit")
                        .to_owned(),
                    status: item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("active")
                        .to_owned(),
                })
            })
            .collect();
    }
    if let Some(arr) = val.get("recentTxs").and_then(Value::as_array) {
        slot.recent_txs = arr
            .iter()
            .filter_map(|item| {
                Some(AztecTxView {
                    tx_id: item
                        .get("txId")
                        .or_else(|| item.get("id"))?
                        .as_str()?
                        .to_owned(),
                    kind: item
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("send")
                        .to_owned(),
                    status: item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending")
                        .to_owned(),
                    tx_hash: item
                        .get("txHash")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    updated_at: item
                        .get("updatedAt")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                })
            })
            .collect();
    }
}

impl DesktopService {
    pub fn teardown_aztec_runtime(&self, _reason: &str) {
        if let Ok(mut slot) = self.aztec_runtime.lock() {
            slot.teardown();
        }
        let data_dir = self.data_dir();
        let mut summary = load_aztec_status_read_only(&data_dir);
        if summary.account_open {
            summary.account_open = false;
            summary.updated_at = Some(Utc::now().to_rfc3339());
            let _ = save_aztec_status_summary(&data_dir, summary);
        }
    }

    fn persist_aztec_status_from_slot(&self, slot: &AztecRuntimeSlot) {
        let data_dir = self.data_dir();
        let has_wallet = aztec_db_path(&data_dir, slot.network).is_file() || slot.account_open;
        let summary = AztecPersistedStatusSummary {
            schema_version: 1,
            network: slot.network,
            has_wallet,
            account_open: slot.account_open,
            needs_reconcile: slot.needs_reconcile,
            funded_token_count: slot
                .balances
                .iter()
                .filter(|b| b.balance_atomic.trim().parse::<u128>().unwrap_or(0) > 0)
                .count(),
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
        };
        let _ = save_aztec_status_summary(&data_dir, summary);
    }

    /// Strictly side-effect-free snapshot of Aztec + `zk.money` + Revolut zkTLS state.
    pub fn aztec_snapshot(&self, network: AztecNetwork) -> AztecServiceSnapshot {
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
        let tor_available = probe_private_funds_tor_socks(&data_dir).is_some();
        let helper_staged = locate_aztec_helper_binary(&data_dir).is_some();
        let has_wallet = aztec_db_path(&data_dir, network).is_file();
        let handoffs = load_aztec_handoff_journal_read_only(&data_dir)
            .map(|j| j.sessions)
            .unwrap_or_default();
        let now_ts = Utc::now().timestamp();
        let pending_handoff_count = handoffs
            .iter()
            .filter(|h| !h.effective_status(now_ts).is_terminal())
            .count();

        let slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        let helper_running = slot.child.is_some();
        let same_net = slot.network == network;
        let account_open = !locked && same_net && slot.account_open;
        let balances = if account_open {
            slot.balances.clone()
        } else {
            Vec::new()
        };
        let pending_claims = if account_open {
            slot.pending_claims.clone()
        } else {
            Vec::new()
        };
        let authwits = if account_open {
            slot.authwits.clone()
        } else {
            Vec::new()
        };
        let recent_txs = if account_open {
            slot.recent_txs.clone()
        } else {
            Vec::new()
        };
        let oxide = slot.oxide.clone();
        let needs_reconcile = same_net && slot.needs_reconcile;
        let synced_block = if same_net { slot.synced_block } else { 0 };
        let account_address = if account_open {
            slot.account_address.clone()
        } else {
            None
        };
        let account_type = if account_open {
            slot.account_type.clone()
        } else {
            None
        };
        drop(slot);

        let online = !locked && !offline && profile != SecurityProfile::LocalOnly;
        let input = AztecActionGraphInput {
            network,
            online,
            offline_session_enforced: offline,
            tor_available,
            pack_installed: helper_staged,
            pack_busy: false,
            has_local_helper_binary: helper_staged,
            has_wallet: has_wallet || account_open,
            account_open,
            needs_reconcile,
            p256_local_key_missing: false,
            prover_active: false,
            has_verified_bridge_tokens: true,
            funded_token_count: balances
                .iter()
                .filter(|b| b.balance_atomic.trim().parse::<u128>().unwrap_or(0) > 0)
                .count(),
            pending_claim_count: pending_claims.len(),
            claiming_bridge_count: 0,
            active_authwit_count: authwits.iter().filter(|a| a.status == "active").count(),
            recent_tx_count: recent_txs.len(),
            busy: false,
            proving: false,
            oxide_verified: oxide.as_ref().is_some_and(|o| o.pcr0_matches_on_chain),
            pending_handoff_count,
        };
        let action_graph = AztecActionGraph::evaluate(&input);

        AztecServiceSnapshot {
            network,
            helper_staged,
            helper_running,
            has_wallet: has_wallet || account_open,
            account_open,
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
                "Unlock Cloak before running Aztec wallet actions.".into(),
            ));
        }
        if !needs_net {
            return Ok(probe_private_funds_tor_socks(&data_dir));
        }
        if offline {
            return Err(ServiceError::ExecutionBlocked(
                "Aztec network actions are blocked while Offline Session is active.".into(),
            ));
        }
        if network == AztecNetwork::Sandbox {
            return Ok(probe_private_funds_tor_socks(&data_dir));
        }
        if profile == SecurityProfile::LocalOnly {
            return Err(ServiceError::ExecutionBlocked(
                "Aztec Testnet requires Private Cloud or Anon Cloud with Tor.".into(),
            ));
        }
        let tor = probe_private_funds_tor_socks(&data_dir).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Start Private Funds Tor before connecting to Aztec Testnet (clearnet fallback blocked)."
                    .into(),
            )
        })?;
        Ok(Some(tor))
    }

    fn call_aztec_helper_op(
        &self,
        network: AztecNetwork,
        op: &str,
        params: Value,
        tor_proxy: Option<String>,
    ) -> Result<Value, ServiceError> {
        let data_dir = self.data_dir();
        let bin = locate_aztec_helper_binary(&data_dir).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Install the SHA-256-verified anon_funds_aztec runtime pack first.".into(),
            )
        })?;
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        if slot.child.is_none() {
            let child = spawn_confined_aztec_helper(&bin, &data_dir)
                .map_err(ServiceError::ExecutionBlocked)?;
            slot.child = Some(child);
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
        let req_bytes = serde_json::to_vec(&req)
            .map_err(|e| ServiceError::Worker(format!("Failed encoding Aztec IPC request: {e}")))?;

        let Some(child) = slot.child.as_mut() else {
            return Err(ServiceError::Worker("Aztec helper is not running.".into()));
        };
        if let Err(err) = child.write_line(&req_bytes) {
            slot.teardown();
            return Err(ServiceError::Worker(err));
        }

        let mut broker_calls = 0usize;
        loop {
            let raw = match child.read_line_bounded() {
                Ok(b) => b,
                Err(err) => {
                    slot.teardown();
                    return Err(ServiceError::Worker(err));
                }
            };
            let frame: Value = serde_json::from_slice(&raw).map_err(|_| {
                ServiceError::Worker("Aztec helper returned malformed JSON frame.".into())
            })?;
            let msg_type = frame.get("type").and_then(Value::as_str).unwrap_or("");
            if msg_type == "broker_http" {
                broker_calls += 1;
                if broker_calls > MAX_BROKER_SUBCALLS_PER_OP {
                    slot.teardown();
                    return Err(ServiceError::Worker(
                        "Aztec helper exceeded broker_http subcall limit.".into(),
                    ));
                }
                let bid = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                let role = frame.get("role").and_then(Value::as_str).unwrap_or("");
                let method = frame
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("POST");
                let url = frame.get("url").and_then(Value::as_str).unwrap_or("");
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
                let tor_ref = tor_resolver.as_ref();
                let res = self.runtime_bridge().block_on(execute_aztec_broker_http(
                    tor_ref, network, role, method, url, &headers, body_b64,
                ));
                let reply = match res {
                    Ok(ok) => json!({ "type": "broker_http_reply", "id": bid, "ok": ok }),
                    Err(msg) => json!({
                        "type": "broker_http_reply",
                        "id": bid,
                        "error": { "code": "broker_blocked", "message": msg }
                    }),
                };
                let reply_bytes = serde_json::to_vec(&reply).map_err(|e| {
                    ServiceError::Worker(format!("Failed encoding broker reply: {e}"))
                })?;
                if let Err(err) = child.write_line(&reply_bytes) {
                    slot.teardown();
                    return Err(ServiceError::Worker(err));
                }
                continue;
            }
            if msg_type == "progress" {
                continue;
            }
            if msg_type == "response" {
                if matches!(
                    op,
                    "Balances" | "PrepareBridgeDeposit" | "ClaimBridgeDeposit"
                ) && frame.get("opId").and_then(Value::as_str) != Some(op_id.as_str())
                {
                    slot.teardown();
                    return Err(ServiceError::Worker(
                        "The Aztec reply did not match this request.".into(),
                    ));
                }
                if frame.get("ok").and_then(Value::as_bool) == Some(true) {
                    return Ok(frame.get("result").cloned().unwrap_or(Value::Null));
                }
                let msg = frame
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Aztec helper refused the request.");
                return Err(ServiceError::Worker(msg.to_owned()));
            }
        }
    }

    pub fn aztec_create_account(
        &self,
        network: AztecNetwork,
        account_type: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, false)?;
        let data_dir = self.data_dir();
        let db_path = aztec_db_path(&data_dir, network);
        let db_key_hex = load_or_create_aztec_db_key_hex(&data_dir)?;
        let res = self.call_aztec_helper_op(
            network,
            "CreateAccount",
            json!({
                "dbPath": db_path.to_string_lossy(),
                "dbKeyHex": db_key_hex,
                "accountType": account_type,
            }),
            tor,
        )?;
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            slot.network = network;
            slot.account_open = true;
            parse_balances_into_slot(&mut slot, &res);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_open_account(
        &self,
        network: AztecNetwork,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, false)?;
        let data_dir = self.data_dir();
        let db_path = aztec_db_path(&data_dir, network);
        if !db_path.is_file() {
            return Err(ServiceError::ExecutionBlocked(
                "No Aztec account exists yet for this network. Create or restore one first.".into(),
            ));
        }
        let db_key_hex = load_or_create_aztec_db_key_hex(&data_dir)?;
        let res = self.call_aztec_helper_op(
            network,
            "OpenAccount",
            json!({
                "dbPath": db_path.to_string_lossy(),
                "dbKeyHex": db_key_hex,
            }),
            tor.clone(),
        )?;
        let bal = self
            .call_aztec_helper_op(network, "Balances", json!({}), tor)
            .ok();
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            slot.network = network;
            slot.account_open = true;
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

    pub fn aztec_lock_account(&self, network: AztecNetwork) -> AztecServiceSnapshot {
        let _ = self.call_aztec_helper_op(network, "LockAccount", json!({}), None);
        self.teardown_aztec_runtime("owner lock");
        self.aztec_snapshot(network)
    }

    pub fn aztec_sync_and_balances(
        &self,
        network: AztecNetwork,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, true)?;
        let _ = self.call_aztec_helper_op(
            network,
            "SyncState",
            json!({ "offline": false }),
            tor.clone(),
        )?;
        let bal = self.call_aztec_helper_op(network, "Balances", json!({}), tor)?;
        self.record_aztec_claims(network, &bal)?;
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_reconcile(
        &self,
        network: AztecNetwork,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, true)?;
        let _ = self.call_aztec_helper_op(network, "Reconcile", json!({}), tor.clone())?;
        let bal = self.call_aztec_helper_op(network, "Balances", json!({}), tor)?;
        self.record_aztec_claims(network, &bal)?;
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_send_shielded(
        &self,
        req: &AztecSendRequest,
        presence: &PresenceEvidence,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.require_wallet_unlocked()?;
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
                return Err(ServiceError::PresenceFailed(
                    "Fresh verified OS owner presence is required before signing an Aztec transfer."
                        .into(),
                ));
            }
        }
        let tor = self.require_aztec_unlocked(req.network, true)?;
        let prep = self.call_aztec_helper_op(
            req.network,
            "PrepareAction",
            json!({
                "recipient": req.recipient.trim(),
                "tokenAddress": req.token_address.trim(),
                "amountAtomic": req.amount_atomic.trim(),
                "memo": req.memo.as_deref().unwrap_or(""),
            }),
            tor.clone(),
        )?;
        let review_id = prep
            .get("reviewId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ServiceError::Worker("Aztec helper PrepareAction missing reviewId.".into())
            })?;
        let approval_token = prep
            .get("approvalToken")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ServiceError::Worker("Aztec helper PrepareAction missing approvalToken.".into())
            })?;
        let auth = self.call_aztec_helper_op(
            req.network,
            "AuthorizePayment",
            json!({ "reviewId": review_id, "approvalToken": approval_token }),
            tor.clone(),
        )?;
        let auth_ticket = auth
            .get("authorizationTicket")
            .and_then(Value::as_str)
            .unwrap_or(review_id);
        let signed = self.call_aztec_helper_op(
            req.network,
            "SignAndPersist",
            json!({ "reviewId": review_id, "authorizationTicket": auth_ticket }),
            tor.clone(),
        )?;
        let tx_id = signed.get("txId").and_then(Value::as_str).unwrap_or("");
        let submit_res =
            self.call_aztec_helper_op(req.network, "Submit", json!({ "txId": tx_id }), tor.clone());
        // Always refresh balances even after a Submit error so `needsReconcile` updates immediately.
        if let Ok(bal) = self.call_aztec_helper_op(req.network, "Balances", json!({}), tor) {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        submit_res?;
        Ok(self.aztec_snapshot(req.network))
    }

    pub fn aztec_prepare_bridge_deposit(
        &self,
        network: AztecNetwork,
        token_symbol: &str,
        amount_atomic: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, false)?;
        let _ = self.call_aztec_helper_op(
            network,
            "PrepareBridgeDeposit",
            json!({ "symbol": token_symbol.trim(), "amountAtomic": amount_atomic.trim() }),
            tor.clone(),
        )?;
        if let Ok(bal) = self.call_aztec_helper_op(network, "Balances", json!({}), tor) {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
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
            let mut matches = claims.iter().filter(|entry| session.matches_claim(entry));
            if let Some(entry) = matches.next()
                && matches.next().is_none()
                && entry["claimId"]
                    .as_str()
                    .is_some_and(|id| !id.trim().is_empty())
                && claims
                    .iter()
                    .filter(|other| other["claimId"] == entry["claimId"])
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
        let tor = self.require_aztec_unlocked(network, true)?;
        let dir = self.data_dir();
        let claim_id = claim_id.trim();
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        let address = slot.bridge_account(network)?;
        let journal = load_aztec_handoff_journal_read_only(&dir)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        let linked = journal.sessions.iter().find(|session| {
            session.network == network.wire_name() && session.claim_id.as_deref() == Some(claim_id)
        });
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
        let bal = self.call_aztec_helper_op(network, "Balances", json!({}), tor)?;
        self.record_aztec_claims(network, &bal)?;
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_grant_authwit(
        &self,
        network: AztecNetwork,
        caller_address: &str,
        action_label: &str,
        ttl_secs: u64,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, false)?;
        let _ = self.call_aztec_helper_op(
            network,
            "GrantAuthWit",
            json!({
                "callerAddress": caller_address.trim(),
                "actionLabel": action_label.trim(),
                "ttlSecs": ttl_secs.clamp(60, 86_400),
            }),
            tor.clone(),
        )?;
        if let Ok(bal) = self.call_aztec_helper_op(network, "Balances", json!({}), tor) {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_revoke_authwit(
        &self,
        network: AztecNetwork,
        authwit_id: &str,
    ) -> Result<AztecServiceSnapshot, ServiceError> {
        let tor = self.require_aztec_unlocked(network, false)?;
        let _ = self.call_aztec_helper_op(
            network,
            "RevokeAuthWit",
            json!({ "id": authwit_id.trim() }),
            tor.clone(),
        )?;
        if let Ok(bal) = self.call_aztec_helper_op(network, "Balances", json!({}), tor) {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            parse_balances_into_slot(&mut slot, &bal);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    pub fn aztec_export_backup(
        &self,
        network: AztecNetwork,
        passphrase: &str,
        out_path: &Path,
    ) -> Result<PathBuf, ServiceError> {
        if passphrase.len() < 12 {
            return Err(ServiceError::ExecutionBlocked(
                "Backup passphrase must be at least 12 characters.".into(),
            ));
        }
        reject_symlink_path(out_path).map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Unsafe backup output path: {e}"))
        })?;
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
        if passphrase.len() < 12 {
            return Err(ServiceError::ExecutionBlocked(
                "Backup passphrase must be at least 12 characters.".into(),
            ));
        }
        reject_symlink_path(backup_path)
            .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe backup path: {e}")))?;
        let raw = read_bounded_regular_file_if_present(
            backup_path,
            MAX_BACKUP_FILE_BYTES,
            ".cloakaztec backup",
        )
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read backup: {e}")))?
        .ok_or_else(|| ServiceError::ExecutionBlocked("Backup file not found.".into()))?;
        let envelope_b64 = encode_standard_base64(&raw);
        let tor = self.require_aztec_unlocked(network, false)?;
        let data_dir = self.data_dir();
        let db_path = aztec_db_path(&data_dir, network);
        let db_key_hex = load_or_create_aztec_db_key_hex(&data_dir)?;
        let res = self.call_aztec_helper_op(
            network,
            "RestoreBackup",
            json!({
                "dbPath": db_path.to_string_lossy(),
                "dbKeyHex": db_key_hex,
                "passphrase": passphrase,
                "envelopeBase64": envelope_b64,
            }),
            tor,
        )?;
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            slot.network = network;
            slot.account_open = true;
            slot.needs_reconcile = true;
            parse_balances_into_slot(&mut slot, &res);
            self.persist_aztec_status_from_slot(&slot);
        }
        Ok(self.aztec_snapshot(network))
    }

    // -----------------------------------------------------------------------
    // zk.money v6 + Oxide live L1 verification & offline link/quote tools
    // -----------------------------------------------------------------------

    pub fn aztec_resolve_zkmoney_handle(
        &self,
        raw_handle: &str,
    ) -> Result<ZkMoneyHandleLookup, ServiceError> {
        let tor_str = self
            .require_aztec_unlocked(AztecNetwork::Testnet, true)?
            .ok_or_else(|| {
                ServiceError::ExecutionBlocked("Tor is required for zk.money handle lookup.".into())
            })?;
        let tor = TorSocksResolver::new(Some(tor_str));
        self.runtime_bridge()
            .block_on(resolve_zkmoney_handle_tor(&tor, raw_handle, None))
            .map_err(ServiceError::Worker)
    }

    pub fn aztec_verify_oxide_enclave(&self) -> Result<ZkMoneyOxideVerification, ServiceError> {
        let tor_str = self
            .require_aztec_unlocked(AztecNetwork::Testnet, true)?
            .ok_or_else(|| {
                ServiceError::ExecutionBlocked(
                    "Tor is required for Oxide AWS Nitro PCR0 verification.".into(),
                )
            })?;
        let tor = TorSocksResolver::new(Some(tor_str));
        let verified = self
            .runtime_bridge()
            .block_on(verify_oxide_enclave_and_portal_tor(&tor, None))
            .map_err(ServiceError::Worker)?;
        {
            let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
            slot.oxide = Some(verified.clone());
            self.persist_aztec_status_from_slot(&slot);
        }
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
        let portal_cap = self.aztec_runtime.lock().ok().and_then(|s| {
            s.oxide
                .as_ref()
                .and_then(|o| o.portal_tx_cap_atomic.clone())
        });
        ZkMoneyFundingQuote::evaluate(asset, amount_decimal, portal_cap.as_deref())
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

    // -----------------------------------------------------------------------
    // Revolut → zkTLS Handoff & `cloak-handoff` Companion Callback Dispatch
    // -----------------------------------------------------------------------

    pub fn aztec_companion_summary(&self) -> AztecCompanionSummary {
        let data_dir = self.data_dir();
        let (locked, profile, offline) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                g.meta.locked,
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
            )
        };
        let online = !offline && profile != SecurityProfile::LocalOnly;
        let tor_available = probe_private_funds_tor_socks(&data_dir).is_some();
        let helper_staged = locate_aztec_helper_binary(&data_dir).is_some();
        let (network, pxe_ready) = self
            .aztec_runtime
            .lock()
            .map(|s| (s.network, s.child.is_some() && s.account_open))
            .unwrap_or((AztecNetwork::Testnet, false));
        let now_ts = Utc::now().timestamp();
        let pending = load_aztec_handoff_journal_read_only(&data_dir)
            .map(|j| {
                j.sessions
                    .iter()
                    .filter(|s| !s.effective_status(now_ts).is_terminal())
                    .count()
            })
            .unwrap_or(0);
        let status = if !online {
            "offline"
        } else if locked {
            "locked"
        } else if !helper_staged {
            "pack_pending"
        } else if pxe_ready {
            "ready"
        } else {
            "not_configured"
        };
        AztecCompanionSummary {
            status: status.into(),
            network: network.wire_name().into(),
            is_preview_network: network.is_preview(),
            pxe_ready,
            tor_posture: if online && tor_available {
                "connected".into()
            } else {
                "offline".into()
            },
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
        let data_dir = self.data_dir();
        let journal = load_aztec_handoff_journal_read_only(&data_dir)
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
        let live_posture = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.require_wallet_unlocked()?;
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
                return Err(ServiceError::PresenceFailed(
                    "Fresh verified OS owner presence is required to settle a Revolut zkTLS handoff."
                        .into(),
                ));
            }
            live_posture_from_meta(&g.meta)
        };
        let now = Utc::now();
        let live_policy = resolve_live_policy_for_mutation(&data_dir, live_posture, now)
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
            &data_dir,
            &intent,
            &live_policy,
            self.owner_principal_id,
            &self.device_id,
            300,
            now,
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        let mut slot = self.aztec_runtime.lock().unwrap_or_else(|e| e.into_inner());
        if slot.bridge_account(net)? != account {
            return Err(ServiceError::ExecutionBlocked(
                "The Aztec account changed. Review the handoff again.".into(),
            ));
        }
        let proving = approve_aztec_handoff_in_journal(
            &data_dir,
            session_id,
            &account,
            &binding,
            &live_policy,
            tor.is_some(),
            Utc::now(),
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;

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
            &data_dir,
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
        let locked = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .meta
            .locked;
        if locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before declining Aztec handoffs.".into(),
            ));
        }
        decline_aztec_handoff_in_journal(&self.data_dir(), session_id, Utc::now())
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))
    }

    /// Dispatches Go `cloak-handoff` `companion-next` callbacks for `/v1/wallets/aztec/handoffs*`
    /// and returns `(http_status_code, json_body_bytes)`.
    pub fn handle_companion_aztec_request(
        &self,
        operation: &str,
        session_id: Option<&str>,
        raw_payload: Option<&Value>,
        desktop_fp: Option<&str>,
    ) -> (u16, Vec<u8>) {
        let json_reply = |code: u16, val: Value| {
            (
                code,
                serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec()),
            )
        };
        let err_reply = |code: u16, err: &str, msg: String| {
            json_reply(code, json!({ "error": err, "message": msg }))
        };
        let summary = self.aztec_companion_summary();
        let data_dir = self.data_dir();
        match operation {
            "aztec-handoffs-list" => {
                let handoffs = load_aztec_handoff_journal_read_only(&data_dir)
                    .map(|j| j.sessions)
                    .unwrap_or_default();
                let resp = AztecZkTlsHandoffListResponse {
                    handoffs,
                    network: summary.network,
                    is_preview_network: summary.is_preview_network,
                    pxe_ready: summary.pxe_ready,
                    tor_posture: summary.tor_posture,
                    revolut_rail_enabled: summary.revolut_rail_enabled,
                };
                json_reply(200, serde_json::to_value(resp).unwrap_or(Value::Null))
            }
            "aztec-handoff-get" => {
                let Some(sid) = session_id else {
                    return err_reply(400, "invalid_request", "Missing sessionId.".into());
                };
                let found = load_aztec_handoff_journal_read_only(&data_dir)
                    .ok()
                    .and_then(|j| {
                        j.sessions
                            .into_iter()
                            .find(|s| s.session_id.eq_ignore_ascii_case(sid))
                    });
                match found {
                    Some(s) => json_reply(200, serde_json::to_value(s).unwrap_or(Value::Null)),
                    None => err_reply(404, "not_found", "Aztec handoff session not found.".into()),
                }
            }
            "aztec-handoff-create" => {
                let Some(fp) = desktop_fp else {
                    return err_reply(
                        400,
                        "pairing_required",
                        "Pair Regents Mobile before creating an Aztec handoff QR.".into(),
                    );
                };
                let Some(req) = raw_payload
                    .cloned()
                    .and_then(|v| serde_json::from_value::<AztecZkTlsCreateRequest>(v).ok())
                else {
                    return err_reply(
                        400,
                        "invalid_request",
                        "Invalid Aztec handoff create payload.".into(),
                    );
                };
                match self.aztec_create_handoff(&req, fp) {
                    Ok(created) => {
                        json_reply(201, serde_json::to_value(created).unwrap_or(Value::Null))
                    }
                    Err(e) => err_reply(400, "handoff_create_failed", e.to_string()),
                }
            }
            "aztec-handoff-proof" => {
                let Some(mut sub) = raw_payload
                    .cloned()
                    .and_then(|v| serde_json::from_value::<AztecZkTlsProofSubmission>(v).ok())
                else {
                    return err_reply(
                        400,
                        "invalid_request",
                        "Invalid Aztec zkTLS proof submission payload.".into(),
                    );
                };
                if let Some(sid) = session_id
                    && !sub.session_id.eq_ignore_ascii_case(sid)
                {
                    return err_reply(
                        400,
                        "session_mismatch",
                        "Path sessionId does not match proof submission sessionId.".into(),
                    );
                }
                if sub.session_id.is_empty()
                    && let Some(sid) = session_id
                {
                    sub.session_id = sid.to_owned();
                }
                // Always enforce real cryptographic proof verification with zero bypasses.
                match self.aztec_submit_handoff_proof(&sub, &ZkTlsVerifyConfig::default()) {
                    Ok(updated) => {
                        json_reply(200, serde_json::to_value(updated).unwrap_or(Value::Null))
                    }
                    Err(e) => err_reply(422, "zktls_verification_failed", e.to_string()),
                }
            }
            _ => err_reply(
                404,
                "unknown_operation",
                format!("Unsupported op '{operation}'."),
            ),
        }
    }
}
