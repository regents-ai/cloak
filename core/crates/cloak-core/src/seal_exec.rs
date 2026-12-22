//! Confined execution engine & authenticated loopback JSON-RPC bridge for the SEAL rail.
//!
//! Upstream `seal-cli` compiles `reqwest` without `socks` or `system-proxy`, and calls
//! `eth_chainId` even during `account export`. Cloak confines `seal` per OS (macOS
//! `sandbox-exec`, Linux `bubblewrap` + Landlock ABI v4+ TCP port restriction, Windows
//! single-process kill-on-close Job Object with UI restrictions), stages a SHA-256-verified
//! owner-only copy in `work_dir` (eliminating TOCTOU), writes pinned Sepolia
//! `testnet-config.json` and RAII-zeroized `0600` ephemeral keys, and serves JSON-RPC
//! on a per-run 256-bit-token-authenticated loopback endpoint (`eth_chainId` offline for
//! `account export`, or isolated Tor pinned Sepolia HTTPS for live actions).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, oneshot, watch};
use zeroize::Zeroizing;

use crate::credentials::{
    SealedEvmWalletSpec, SealedWalletError, WalletSigningKey, normalize_secp256k1_key_hex,
};
use crate::seal::{
    MAX_BACKUP_BYTES, MAX_CLI_OUTPUT_BYTES, SealAction, SealBackupReceipt, SealBalanceSnapshot,
    SealError, SealProverMemoryStatus, build_cli_invocation, build_loopback_rpc_seatbelt_profile,
    canonical_sepolia_config_json, canonicalize_seatbelt_path, check_prover_memory_with_reserved,
    ensure, err, parse_balance_envelope, parse_cli_envelope, redact_seal_secrets,
    reject_http_redirect_status, validate_encrypted_backup_bytes, validate_safe_path,
    write_atomic_owner_file, write_encrypted_backup_atomic,
};
use crate::security_profile::SecurityProfile;
use crate::storage::{
    SecretBackingStatus, SecretStore, read_bounded_regular_file_if_present, with_file_lock,
};
use crate::taskmarket_tempo::TorSocksResolver;
use crate::work_http::read_bounded_bytes;

pub const MAX_SEAL_BINARY_BYTES: u64 = 256 * 1024 * 1024;
pub const SEAL_SIGNER_AAD: &[u8] = b"cloak-seal-sepolia-signer-v1";
const MAX_SEAL_SIGNER_BYTES: u64 = 64 * 1024;
const MAX_RPC_HEADER_BYTES: usize = 16 * 1024;
const MAX_RPC_REQUEST_BYTES: usize = 1_048_576;
const MAX_RPC_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 65_536;
const ALLOWED_RPC_METHODS: &[&str] = &[
    "eth_chainId",
    "eth_getBlockByNumber",
    "eth_getLogs",
    "eth_call",
    "eth_estimateGas",
    "eth_getTransactionCount",
    "eth_gasPrice",
    "eth_sendRawTransaction",
    "eth_getTransactionReceipt",
];

/// Enforces the per-mode JSON-RPC method allowlist: offline export permits only `eth_chainId`,
/// and `eth_sendRawTransaction` is permitted only when `allow_broadcast` (`--execute` + Touch ID).
pub fn rpc_method_allowed(method: &str, offline_export: bool, allow_broadcast: bool) -> bool {
    if offline_export {
        return method == "eth_chainId";
    }
    ALLOWED_RPC_METHODS.contains(&method) && (allow_broadcast || method != "eth_sendRawTransaction")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealVerifiedBinary {
    pub executable_path: String,
    pub sha256_hex: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealSignerStatus {
    pub configured: bool,
    pub address: Option<String>,
    pub backing: SecretBackingStatus,
}

pub fn seal_signer_path(work_dir: &Path) -> PathBuf {
    work_dir.join("signer-wallet.seal")
}

fn map_sealed_wallet_err(e: SealedWalletError) -> SealError {
    match e {
        SealedWalletError::AlreadyExists | SealedWalletError::DifferentWalletExists => {
            SealError::new(
                "seal_signer_exists",
                "SEAL Sepolia signer already exists; refusing to overwrite.",
            )
        }
        SealedWalletError::Corrupted(m) => SealError::new(
            "seal_signer_corrupted",
            format!("SEAL signer unreadable: {m}"),
        ),
        SealedWalletError::InvalidKey(m) => SealError::new(
            "seal_invalid_signer_key",
            format!("Invalid SEAL signer key: {m}"),
        ),
        SealedWalletError::Storage(m) => {
            SealError::new("seal_io_error", format!("SEAL signer storage error: {m}"))
        }
    }
}

/// Strictly side-effect-free read of the dedicated cross-platform SEAL Sepolia signer status.
pub fn seal_signer_status(data_dir: &Path, work_dir: &Path) -> Result<SealSignerStatus, SealError> {
    let store = SecretStore::new(data_dir);
    let path = seal_signer_path(work_dir);
    let ct = read_bounded_regular_file_if_present(&path, MAX_SEAL_SIGNER_BYTES, "SEAL signer")
        .map_err(map_err("seal_io_error", "Cannot read SEAL signer"))?;
    let Some(bytes) = ct else {
        return Ok(SealSignerStatus {
            configured: false,
            address: None,
            backing: store.backing_status(),
        });
    };
    let pt = Zeroizing::new(store.unprotect(&bytes, SEAL_SIGNER_AAD).map_err(map_err(
        "seal_signer_corrupted",
        "Cannot unlock SEAL signer",
    ))?);
    let text = Zeroizing::new(
        String::from_utf8(pt.to_vec())
            .map_err(map_err("seal_signer_corrupted", "Malformed SEAL signer"))?,
    );
    let (_, addr) = normalize_secp256k1_key_hex(&text)
        .map_err(|m| SealError::new("seal_signer_corrupted", m))?;
    let backing = SecretStore::envelope_backing(&bytes)
        .map(SecretBackingStatus::from_backing)
        .unwrap_or_else(|| store.backing_status());
    Ok(SealSignerStatus {
        configured: true,
        address: Some(addr),
        backing,
    })
}

/// Idempotently creates a dedicated SEAL Sepolia secp256k1 signer key protected by `SecretStore`.
pub fn provision_seal_signer(
    data_dir: &Path,
    work_dir: &Path,
) -> Result<SealSignerStatus, SealError> {
    let clean_work = prepare_owner_only_dir(work_dir)?;
    let path = seal_signer_path(&clean_work);
    let store = SecretStore::new(data_dir);
    let addr = with_file_lock::<Result<String, SealError>, std::io::Error>(&path, || {
        let spec = SealedEvmWalletSpec {
            seal_path: &path,
            store: &store,
            aad: SEAL_SIGNER_AAD,
            max_bytes: MAX_SEAL_SIGNER_BYTES,
        };
        Ok(spec.create_idempotent().map_err(map_sealed_wallet_err))
    })
    .map_err(map_err("seal_io_error", "SEAL signer lock error"))??;
    Ok(SealSignerStatus {
        configured: true,
        address: Some(addr),
        backing: store.backing_status(),
    })
}

/// Unseals the dedicated SEAL Sepolia signer key for confined worker execution.
pub fn load_seal_signer_key(
    data_dir: &Path,
    work_dir: &Path,
) -> Result<Option<(String, WalletSigningKey)>, SealError> {
    let path = seal_signer_path(work_dir);
    let store = SecretStore::new(data_dir);
    with_file_lock::<Result<Option<(String, WalletSigningKey)>, SealError>, std::io::Error>(
        &path,
        || {
            let spec = SealedEvmWalletSpec {
                seal_path: &path,
                store: &store,
                aad: SEAL_SIGNER_AAD,
                max_bytes: MAX_SEAL_SIGNER_BYTES,
            };
            Ok(spec
                .unseal(false)
                .map_err(map_sealed_wallet_err)
                .map(|opt| {
                    opt.map(|(clean, addr, _)| {
                        (addr, Zeroizing::new(format!("0x{}", clean.as_str())))
                    })
                }))
        },
    )
    .map_err(map_err("seal_io_error", "SEAL signer lock error"))?
}

/// Reports the honest active process confinement posture for `seal` on this host OS.
pub fn seal_confinement_summary() -> String {
    #[cfg(target_os = "macos")]
    {
        "macOS Seatbelt (loopback RPC port only, RW state dir only)".into()
    }
    #[cfg(target_os = "linux")]
    {
        let caps = crate::linux_sandbox::probe_linux_sandbox_capabilities();
        match (
            caps.landlock_abi,
            caps.bwrap_path.is_some() && caps.unprivileged_userns_allowed != Some(false),
        ) {
            (Some(abi), true) if abi >= 4 => format!(
                "Linux bubblewrap + Landlock v{abi} (loopback RPC port only, RW state dir only)"
            ),
            (Some(abi), false) if abi >= 4 => format!(
                "Linux Landlock v{abi} (FS + loopback RPC port only; install bubblewrap for namespaces)"
            ),
            _ => "Linux Landlock ABI v4+ (kernel >= 6.7) required for confined loopback-only SEAL"
                .into(),
        }
    }
    #[cfg(windows)]
    {
        "Windows Job Object (kill-on-close, 8 UI limits, cleared env, loopback RPC bridge)".into()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        "Confined SEAL worker execution is not supported on this platform".into()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealExecuteRequest {
    pub action: SealAction,
    pub binary_path: String,
    pub expected_binary_sha256: String,
    pub work_dir: String,
    pub security_profile: SecurityProfile,
    #[serde(default)]
    pub offline_session_enforced: bool,
    pub tor_socks_proxy: Option<String>,
    pub rpc_url: String,
    pub signer_key_hex: Option<String>,
    pub recovery_words: Option<String>,
    pub backup_dest_path: Option<String>,
    #[serde(default)]
    pub touch_id_confirmed: bool,
    #[serde(default)]
    pub host_ram_bytes: Option<u64>,
    #[serde(default)]
    pub active_governor_bytes: Option<u64>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealExecuteResult {
    pub data: Value,
    pub balances: Option<SealBalanceSnapshot>,
    pub backup_receipt: Option<SealBackupReceipt>,
    pub recovery_words: Option<String>,
    pub payment_file_path: Option<String>,
    pub prover_memory: SealProverMemoryStatus,
    pub disclosures: Vec<String>,
    #[serde(default)]
    pub broadcast_attempted: bool,
}

struct ActiveExecSlot {
    id: u64,
    work_dir: PathBuf,
    network_run: bool,
    tx: watch::Sender<bool>,
}

fn active_exec_slots() -> &'static StdMutex<Vec<ActiveExecSlot>> {
    static SLOTS: OnceLock<StdMutex<Vec<ActiveExecSlot>>> = OnceLock::new();
    SLOTS.get_or_init(|| StdMutex::new(Vec::new()))
}

fn work_dir_mutex(work_dir: &Path) -> Arc<AsyncMutex<()>> {
    static LOCKS: OnceLock<StdMutex<BTreeMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| StdMutex::new(BTreeMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        guard
            .entry(work_dir.to_path_buf())
            .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
    )
}

struct CancelSlotGuard(u64);

impl Drop for CancelSlotGuard {
    fn drop(&mut self) {
        let mut slots = active_exec_slots()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots.retain(|s| s.id != self.0);
    }
}

fn register_exec_cancel(
    work_dir: &Path,
    network_run: bool,
) -> (CancelSlotGuard, watch::Receiver<bool>) {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = watch::channel(false);
    active_exec_slots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(ActiveExecSlot {
            id,
            work_dir: work_dir.to_path_buf(),
            network_run,
            tx,
        });
    (CancelSlotGuard(id), rx)
}

fn cancel_executions_matching(work_dir: Option<&Path>, network_only: bool) -> usize {
    let target = work_dir.map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf()));
    let slots = active_exec_slots()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut count = 0usize;
    for slot in slots.iter() {
        let dir_ok = target.as_ref().is_none_or(|t| &slot.work_dir == t);
        if dir_ok && (!network_only || slot.network_run) && !*slot.tx.borrow() {
            let _ = slot.tx.send(true);
            count += 1;
        }
    }
    count
}

/// Immediately cancels active confined SEAL executions and their loopback RPC bridges.
/// When `network_only` is true, offline zero-network backup exports are preserved.
pub fn cancel_active_executions(network_only: bool) -> usize {
    cancel_executions_matching(None, network_only)
}

/// Immediately cancels active confined SEAL executions bound to a specific `work_dir`.
pub fn cancel_work_dir_executions(work_dir: &Path, network_only: bool) -> usize {
    cancel_executions_matching(Some(work_dir), network_only)
}

struct TempFileGuard {
    path: PathBuf,
    zeroize_bytes: usize,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf, zeroize_bytes: usize) -> Self {
        Self {
            path,
            zeroize_bytes,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.zeroize_bytes > 0 {
            let mut opts = OpenOptions::new();
            opts.write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(libc::O_NOFOLLOW);
            }
            if let Ok(mut f) = opts.open(&self.path) {
                let mut remaining = f
                    .metadata()
                    .map(|m| m.len() as usize)
                    .unwrap_or(self.zeroize_bytes)
                    .max(self.zeroize_bytes);
                let _ = f.seek(SeekFrom::Start(0));
                let zeros = [0u8; 4096];
                while remaining > 0 {
                    let n = remaining.min(zeros.len());
                    if f.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    remaining -= n;
                }
                let _ = f.sync_all();
            }
        }
        if fs::remove_file(&self.path).is_err()
            && fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_dir())
        {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn map_err<E: std::fmt::Display>(
    code: &'static str,
    ctx: &'static str,
) -> impl FnOnce(E) -> SealError {
    move |e| SealError::new(code, format!("{ctx}: {e}"))
}

fn seal_cancelled() -> SealError {
    SealError::new(
        "seal_cancelled",
        "SEAL worker stopped because security policy changed or Private Funds closed.",
    )
}

fn open_nofollow(path: &str, dir: bool) -> Result<File, SealError> {
    #[cfg(windows)]
    crate::storage::reject_symlink_path(Path::new(path)).map_err(|_| {
        SealError::new("seal_symlink_rejected", "Refused symlink or reparse point.")
    })?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | if dir { libc::O_DIRECTORY } else { 0 });
    }
    let _ = dir;
    opts.open(path)
        .map_err(map_err("seal_io_error", "Cannot open path safely"))
}

/// Prepares an owner-only (`0700`) directory, rejecting symlinks, non-owner dirs, and loose perms.
pub fn prepare_owner_only_dir(path: &Path) -> Result<PathBuf, SealError> {
    let raw = path
        .to_str()
        .ok_or_else(|| SealError::new("seal_unsafe_path", "Directory path must be UTF-8."))?;
    let clean = validate_safe_path(raw, true)?;
    let dir = PathBuf::from(&clean);
    let existed = match fs::symlink_metadata(&dir) {
        Ok(md) => {
            ensure(
                !md.file_type().is_symlink(),
                "seal_symlink_rejected",
                "Refused symlink work dir.",
            )?;
            ensure(
                md.file_type().is_dir(),
                "seal_unsafe_path",
                "Expected a directory for work dir.",
            )?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(&dir)
                .map_err(map_err("seal_unsafe_path", "Cannot create work dir"))?;
            false
        }
        Err(e) => {
            return err("seal_unsafe_path", format!("Cannot stat work dir: {e}"));
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let handle = open_nofollow(&clean, true)?;
        let md = handle
            .metadata()
            .map_err(map_err("seal_unsafe_path", "Cannot stat work dir"))?;
        ensure(
            md.uid() == unsafe { libc::geteuid() },
            "seal_unsafe_path",
            "SEAL work directory must be owned by the current user.",
        )?;
        if existed {
            ensure(
                (md.permissions().mode() & 0o077) == 0,
                "seal_unsafe_path",
                "Existing SEAL work directory must be owner-only (0700).",
            )?;
        } else {
            handle
                .set_permissions(fs::Permissions::from_mode(0o700))
                .map_err(map_err("seal_unsafe_path", "fchmod 0700 failed"))?;
        }
    }
    let _ = existed;
    if cfg!(windows) {
        Ok(fs::canonicalize(&dir).unwrap_or(dir))
    } else {
        Ok(PathBuf::from(canonicalize_seatbelt_path(&clean)?))
    }
}

fn read_regular_file_nofollow_with_mode(
    path: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, String), SealError> {
    let raw = path
        .to_str()
        .ok_or_else(|| SealError::new("seal_unsafe_path", "File path must be UTF-8."))?;
    let clean = validate_safe_path(raw, true)?;
    let mut f = open_nofollow(&clean, false)?;
    let md = f
        .metadata()
        .map_err(map_err("seal_io_error", "Cannot stat file"))?;
    ensure(
        md.file_type().is_file(),
        "seal_unsafe_path",
        "Expected a regular file.",
    )?;
    #[cfg(unix)]
    let mode_octal = {
        use std::os::unix::fs::PermissionsExt;
        format!("{:04o}", md.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let mode_octal = "0600".into();
    let mut buf = Vec::new();
    (&mut f)
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(map_err("seal_io_error", "Read failed"))?;
    ensure(
        buf.len() <= max_bytes,
        "seal_output_too_large",
        "File exceeded maximum allowed size.",
    )?;
    Ok((buf, mode_octal))
}

fn read_regular_file_nofollow(path: &Path, max_bytes: usize) -> Result<Vec<u8>, SealError> {
    read_regular_file_nofollow_with_mode(path, max_bytes).map(|(buf, _)| buf)
}

#[cfg(target_os = "macos")]
fn try_clonefile_nofollow(src: &Path, dst: &Path) -> bool {
    const CLONE_NOFOLLOW_FLAGS: u32 = 0x0001 | 0x0008; // CLONE_NOFOLLOW | CLONE_NOFOLLOW_ANY
    let (Ok(src_c), Ok(dst_c)) = (
        std::ffi::CString::new(src.as_os_str().as_encoded_bytes()),
        std::ffi::CString::new(dst.as_os_str().as_encoded_bytes()),
    ) else {
        return false;
    };
    unsafe { libc::clonefile(src_c.as_ptr(), dst_c.as_ptr(), CLONE_NOFOLLOW_FLAGS) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn try_clonefile_nofollow(_src: &Path, _dst: &Path) -> bool {
    false
}

/// Removes orphaned ephemeral `.cloak-seal-*` and staging files older than `max_age`.
/// Never follows symlinks and never touches durable state (`seal-wallet*.json`, `payment-*.json`).
pub fn sweep_stale_ephemeral_files(work_dir: &Path, max_age: Duration) -> usize {
    let now = std::time::SystemTime::now();
    let targets: [(PathBuf, &[&str]); 2] = [
        (work_dir.to_path_buf(), &[".cloak-seal-"]),
        (work_dir.join("state"), &["export-", "words-"]),
    ];
    let mut swept = 0usize;
    for (dir, prefixes) in targets {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !prefixes.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            let Ok(md) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !md.file_type().is_file() {
                continue;
            }
            let is_stale = max_age.is_zero()
                || md
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .is_some_and(|age| age >= max_age);
            if !is_stale {
                continue;
            }
            let sensitive = name.contains("key")
                || name.contains("words")
                || name.contains("import")
                || name.contains("payment-in");
            drop(TempFileGuard::new(
                path,
                if sensitive {
                    md.len().max(1) as usize
                } else {
                    0
                },
            ));
            swept += 1;
        }
    }
    swept
}

fn verify_or_stage_binary(
    path: &str,
    expected_sha256_hex: &str,
    stage_dir: Option<&Path>,
) -> Result<(SealVerifiedBinary, Option<TempFileGuard>), SealError> {
    let expected = hex::decode(expected_sha256_hex.trim().to_ascii_lowercase())
        .ok()
        .filter(|b| b.len() == 32)
        .ok_or_else(|| SealError::new("seal_invalid_pin", "Expected 64-hex SHA-256 binary pin."))?;
    let clean = validate_safe_path(path, true)?;
    let mut src = open_nofollow(&clean, false)
        .map_err(|e| SealError::new("seal_binary_unreadable", e.message))?;
    let md = src
        .metadata()
        .map_err(map_err("seal_binary_unreadable", "Cannot stat binary"))?;
    ensure(
        md.file_type().is_file(),
        "seal_unsafe_path",
        "SEAL binary must be a regular file.",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = md.permissions().mode();
        let euid = unsafe { libc::geteuid() };
        ensure(
            md.uid() == euid || md.uid() == 0,
            "seal_unsafe_path",
            "Binary must be user/root-owned.",
        )?;
        ensure(
            (mode & 0o002) == 0,
            "seal_unsafe_path",
            "Refused world-writable SEAL binary.",
        )?;
        ensure(
            (mode & 0o111) != 0,
            "seal_binary_unreadable",
            "SEAL binary is not executable.",
        )?;
    }

    let mut cloned_guard: Option<TempFileGuard> = None;
    let mut staged: Option<(File, TempFileGuard)> = None;
    if let Some(dir) = stage_dir {
        let ext = if cfg!(windows) { ".exe" } else { "" };
        let dest = dir.join(format!(".cloak-seal-bin-{}{ext}", uuid::Uuid::new_v4()));
        if try_clonefile_nofollow(Path::new(&clean), &dest) {
            let guard = TempFileGuard::new(dest.clone(), 0);
            let cloned = open_nofollow(&dest.to_string_lossy(), false)
                .map_err(|e| SealError::new("seal_io_error", e.message))?;
            let cmd = cloned
                .metadata()
                .map_err(map_err("seal_io_error", "Cannot stat cloned binary"))?;
            ensure(
                cmd.file_type().is_file(),
                "seal_unsafe_path",
                "Cloned SEAL binary must be a regular file.",
            )?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                ensure(
                    cmd.uid() == unsafe { libc::geteuid() },
                    "seal_unsafe_path",
                    "Cloned SEAL binary must be user-owned.",
                )?;
                cloned
                    .set_permissions(fs::Permissions::from_mode(0o500))
                    .map_err(map_err("seal_io_error", "fchmod 0500 failed"))?;
            }
            src = cloned;
            cloned_guard = Some(guard);
        } else {
            let mut wopts = OpenOptions::new();
            wopts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                wopts.mode(0o700).custom_flags(libc::O_NOFOLLOW);
            }
            let f = wopts
                .open(&dest)
                .map_err(map_err("seal_io_error", "Cannot stage binary"))?;
            staged = Some((f, TempFileGuard::new(dest, 0)));
        }
    }

    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut chunk = [0u8; 65_536];
    loop {
        let n = src
            .read(&mut chunk)
            .map_err(map_err("seal_binary_unreadable", "Read error"))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        ensure(
            total <= MAX_SEAL_BINARY_BYTES,
            "seal_binary_unreadable",
            "Binary exceeded 256 MiB.",
        )?;
        hasher.update(&chunk[..n]);
        if let Some((f, _)) = staged.as_mut() {
            f.write_all(&chunk[..n])
                .map_err(map_err("seal_io_error", "Stage write failed"))?;
        }
    }
    ensure(total > 0, "seal_binary_unreadable", "SEAL binary is empty.")?;
    let actual = hasher.finalize();
    ensure(
        ct_eq(actual.as_slice(), &expected),
        "seal_binary_pin_mismatch",
        format!(
            "SEAL binary SHA-256 mismatch (got {}…).",
            &hex::encode(actual)[..16]
        ),
    )?;

    let guard = if let Some((f, guard)) = staged {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o500))
                .map_err(map_err("seal_io_error", "fchmod 0500 failed"))?;
        }
        drop(f);
        #[cfg(windows)]
        let _ = crate::storage::set_owner_only_file_permissions(&guard.path);
        Some(guard)
    } else {
        cloned_guard
    };
    Ok((
        SealVerifiedBinary {
            executable_path: clean,
            sha256_hex: hex::encode(actual),
            size_bytes: total,
        },
        guard,
    ))
}

/// Verifies a SEAL binary via `O_NOFOLLOW` + `fstat` + streaming SHA-256 without executing it.
pub fn verify_pinned_binary(
    path: &str,
    expected_sha256_hex: &str,
) -> Result<SealVerifiedBinary, SealError> {
    verify_or_stage_binary(path, expected_sha256_hex, None).map(|(v, _)| v)
}

/// Validates an encrypted `seal-account` backup file on disk via `O_NOFOLLOW` + `fstat`.
pub fn verify_backup_file(path: &str) -> Result<SealBackupReceipt, SealError> {
    let (bytes, mode_octal) =
        read_regular_file_nofollow_with_mode(Path::new(path), MAX_BACKUP_BYTES)?;
    let (format, stack) = validate_encrypted_backup_bytes(&bytes)?;
    Ok(SealBackupReceipt {
        path: path.trim().into(),
        bytes: bytes.len(),
        sha256_hex: hex::encode(Sha256::digest(&bytes)),
        mode_octal,
        format,
        stack,
    })
}

fn write_ephemeral_secret(
    dir: &Path,
    prefix: &str,
    content: &[u8],
) -> Result<TempFileGuard, SealError> {
    let path = dir.join(format!(".cloak-seal-{prefix}-{}", uuid::Uuid::new_v4()));
    let mut f = crate::storage::create_new_owner_only_file(&path).map_err(|e| {
        SealError::new(
            "seal_io_error",
            format!("Cannot create ephemeral file: {e}"),
        )
    })?;
    let guard = TempFileGuard::new(path, content.len().max(1));
    f.write_all(content)
        .and_then(|()| f.sync_all())
        .map_err(|e| SealError::new("seal_io_error", format!("Ephemeral write failed: {e}")))?;
    Ok(guard)
}

fn normalize_signer_key_hex(raw: &str) -> Result<Zeroizing<String>, SealError> {
    let hex_body = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    ensure(
        hex_body.len() == 64 && hex_body.bytes().all(|b| b.is_ascii_hexdigit()),
        "seal_invalid_signer_key",
        "SEAL signer key must be a 32-byte hexadecimal secp256k1 key.",
    )?;
    Ok(Zeroizing::new(format!("0x{hex_body}\n")))
}

#[derive(Clone)]
enum RpcBridgeMode {
    OfflineChainIdOnly,
    TorPinnedSepolia {
        client: reqwest::Client,
        upstream_url: String,
        allow_broadcast: bool,
        broadcast_attempted: Arc<AtomicBool>,
    },
}

struct SealLoopbackRpcBridge {
    port: u16,
    token: String,
    broadcast_attempted: Arc<AtomicBool>,
    _shutdown: oneshot::Sender<()>,
    _tor_resolver: Option<TorSocksResolver>,
}

impl SealLoopbackRpcBridge {
    async fn start(
        mode: RpcBridgeMode,
        tor_resolver: Option<TorSocksResolver>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<Self, SealError> {
        let broadcast_attempted = match &mode {
            RpcBridgeMode::OfflineChainIdOnly => Arc::new(AtomicBool::new(false)),
            RpcBridgeMode::TorPinnedSepolia {
                broadcast_attempted,
                ..
            } => Arc::clone(broadcast_attempted),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
            SealError::new(
                "seal_rpc_bridge_error",
                format!("Loopback bind failed: {e}"),
            )
        })?;
        let port = listener
            .local_addr()
            .map_err(|e| SealError::new("seal_rpc_bridge_error", format!("Bind addr failed: {e}")))?
            .port();
        let mut raw_tok = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw_tok);
        let token = hex::encode(raw_tok);
        let expected_path = Arc::new(format!("/{token}"));
        let sem = Arc::new(Semaphore::new(16));
        let (tx, mut rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            loop {
                if *cancel_rx.borrow() {
                    break;
                }
                tokio::select! {
                    _ = &mut rx => break,
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let Ok(permit) = sem.clone().try_acquire_owned() else { continue };
                        let (path, m, c_rx) = (Arc::clone(&expected_path), mode.clone(), cancel_rx.clone());
                        tokio::spawn(async move { let _p = permit; let _ = handle_rpc_conn(stream, &path, &m, c_rx).await; });
                    }
                }
            }
        });
        Ok(Self {
            port,
            token,
            broadcast_attempted,
            _shutdown: tx,
            _tor_resolver: tor_resolver,
        })
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/{}", self.port, self.token)
    }

    fn broadcast_attempted(&self) -> bool {
        self.broadcast_attempted.load(Ordering::SeqCst)
    }
}

async fn write_http_json(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let hdr = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn handle_rpc_conn(
    mut stream: TcpStream,
    expected_path: &str,
    mode: &RpcBridgeMode,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<(), ()> {
    let (mut buf, mut chunk) = (Vec::with_capacity(2048), [0u8; 2048]);
    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_RPC_HEADER_BYTES {
            write_http_json(&mut stream, "431 Request Header Fields Too Large", b"{}").await;
            return Err(());
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).map_err(|_| ())?;
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().ok_or(())?.split_whitespace();
    let (method, path, ver) = (
        parts.next().ok_or(())?,
        parts.next().ok_or(())?,
        parts.next().ok_or(())?,
    );
    if method != "POST" || !ver.starts_with("HTTP/1.") {
        write_http_json(&mut stream, "405 Method Not Allowed", b"{}").await;
        return Err(());
    }
    if !ct_eq(path.as_bytes(), expected_path.as_bytes()) {
        write_http_json(&mut stream, "403 Forbidden", b"{}").await;
        return Err(());
    }
    let mut content_len: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            if key.eq_ignore_ascii_case("transfer-encoding")
                || (key.eq_ignore_ascii_case("content-length") && content_len.is_some())
            {
                write_http_json(&mut stream, "400 Bad Request", b"{}").await;
                return Err(());
            }
            if key.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(clen) = content_len else {
        write_http_json(&mut stream, "411 Length Required", b"{}").await;
        return Err(());
    };
    if clen > MAX_RPC_REQUEST_BYTES {
        write_http_json(&mut stream, "413 Payload Too Large", b"{}").await;
        return Err(());
    }
    let mut body = buf.split_off(header_end + 4);
    while body.len() < clen {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(clen);
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        write_http_json(&mut stream, "400 Bad Request", b"{}").await;
        return Err(());
    };
    if !parsed.is_object() {
        write_http_json(&mut stream, "400 Bad Request", b"{}").await;
        return Err(());
    }
    let rpc_method = parsed.get("method").and_then(Value::as_str).unwrap_or("");
    let id = parsed.get("id").cloned().unwrap_or_else(|| json!(1));
    match mode {
        RpcBridgeMode::OfflineChainIdOnly => {
            if rpc_method_allowed(rpc_method, true, false) {
                let resp = json!({"jsonrpc": "2.0", "id": id, "result": "0xaa36a7"}).to_string();
                write_http_json(&mut stream, "200 OK", resp.as_bytes()).await;
            } else {
                let resp = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "offline export allows eth_chainId only"}}).to_string();
                write_http_json(&mut stream, "403 Forbidden", resp.as_bytes()).await;
            }
        }
        RpcBridgeMode::TorPinnedSepolia {
            client,
            upstream_url,
            allow_broadcast,
            broadcast_attempted,
        } => {
            if *cancel_rx.borrow() {
                let resp = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "SEAL request cancelled by security policy"}}).to_string();
                write_http_json(&mut stream, "403 Forbidden", resp.as_bytes()).await;
                return Ok(());
            }
            if !rpc_method_allowed(rpc_method, false, *allow_broadcast) {
                let msg = if rpc_method == "eth_sendRawTransaction" && !*allow_broadcast {
                    "eth_sendRawTransaction requires Touch ID --execute"
                } else {
                    "method not on SEAL allowlist"
                };
                let resp =
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": msg}})
                        .to_string();
                write_http_json(&mut stream, "403 Forbidden", resp.as_bytes()).await;
                return Ok(());
            }
            if rpc_method == "eth_sendRawTransaction" {
                broadcast_attempted.store(true, Ordering::SeqCst);
            }
            let send_fut = client
                .post(upstream_url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body)
                .send();
            let send_res = tokio::select! {
                _ = cancel_rx.changed() => {
                    let resp = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "SEAL request cancelled by security policy"}}).to_string();
                    write_http_json(&mut stream, "403 Forbidden", resp.as_bytes()).await;
                    return Ok(());
                }
                res = send_fut => res,
            };
            let Ok(mut resp) = send_res else {
                let resp = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "Sepolia Tor RPC unreachable"}}).to_string();
                write_http_json(&mut stream, "502 Bad Gateway", resp.as_bytes()).await;
                return Ok(());
            };
            if reject_http_redirect_status(resp.status().as_u16()).is_err() {
                write_http_json(&mut stream, "502 Bad Gateway", b"{}").await;
                return Ok(());
            }
            let status_code = resp.status();
            let Ok(resp_bytes) = read_bounded_bytes(&mut resp, MAX_RPC_RESPONSE_BYTES).await else {
                write_http_json(&mut stream, "502 Bad Gateway", b"{}").await;
                return Ok(());
            };
            let status_line = format!(
                "{} {}",
                status_code.as_u16(),
                status_code.canonical_reason().unwrap_or("OK")
            );
            write_http_json(&mut stream, &status_line, &resp_bytes).await;
        }
    }
    Ok(())
}

async fn read_bounded_pipe<R: tokio::io::AsyncRead + Unpin>(
    mut r: R,
    max_bytes: usize,
) -> Result<Vec<u8>, bool> {
    let (mut out, mut buf) = (Vec::new(), [0u8; 16_384]);
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return Ok(out),
            Ok(n) if out.len().saturating_add(n) > max_bytes => return Err(true),
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// Runs a verified `seal` binary inside macOS `sandbox-exec` with authenticated loopback JSON-RPC.
pub async fn execute_confined(mut req: SealExecuteRequest) -> Result<SealExecuteResult, SealError> {
    let signer_key_in = req.signer_key_hex.take().map(Zeroizing::new);
    let recovery_words_in = req.recovery_words.take().map(Zeroizing::new);
    let work_dir = prepare_owner_only_dir(Path::new(&req.work_dir))?;
    let is_offline_export = matches!(req.action, SealAction::AccountExport { .. });
    let (_cancel_guard, mut cancel_rx) = register_exec_cancel(&work_dir, !is_offline_export);
    let dir_lock = work_dir_mutex(&work_dir);
    let _db_guard = tokio::select! {
        _ = cancel_rx.changed() => return Err(seal_cancelled()),
        guard = dir_lock.lock() => guard,
    };
    if *cancel_rx.borrow() {
        return Err(seal_cancelled());
    }

    let state_dir = prepare_owner_only_dir(&work_dir.join("state"))?;
    let _ = sweep_stale_ephemeral_files(&work_dir, Duration::from_secs(600));
    let config_path = work_dir.join("testnet-config.json");
    write_atomic_owner_file(&config_path, canonical_sepolia_config_json()?.as_bytes())?;
    let db_path = state_dir.join(format!(
        "seal-wallet-{}.json",
        crate::seal::pins().deployment_id
    ));

    let (_verified, staged_bin_guard) = verify_or_stage_binary(
        &req.binary_path,
        &req.expected_binary_sha256,
        Some(&work_dir),
    )?;
    let staged_bin_path = staged_bin_guard
        .as_ref()
        .map(|g| g.path.clone())
        .ok_or_else(|| SealError::new("seal_io_error", "Missing staged SEAL binary."))?;

    // `Positions` requires no wallet DB or signer key; all other upstream `seal-cli` commands
    // derive the `seal-wallet.json` AES-256-GCM key via HKDF(signer_key), while the loopback RPC
    // bridge independently blocks `eth_sendRawTransaction` whenever `!invocation.executes_on_chain`.
    let mut guards: Vec<TempFileGuard> = Vec::new();
    let key_file_path = if matches!(req.action, SealAction::Positions) {
        work_dir.join(".cloak-seal-unused.key")
    } else {
        let raw_key = signer_key_in.as_deref().ok_or_else(|| {
            SealError::new(
                "seal_signer_key_required",
                "Cloak Sepolia signer key is required.",
            )
        })?;
        let g = write_ephemeral_secret(
            &work_dir,
            "key",
            normalize_signer_key_hex(raw_key)?.as_bytes(),
        )?;
        let p = g.path.clone();
        guards.push(g);
        p
    };
    drop(signer_key_in);

    let (
        mut export_staging,
        mut export_dest,
        mut words_out_staging,
        mut payment_out_path,
        mut payment_file_guard,
    ) = (None, None, None, None, None);
    let effective_action = match req.action {
        SealAction::AccountExport { .. } => {
            let dest = req.backup_dest_path.as_deref().ok_or_else(|| {
                SealError::new("seal_unsafe_path", "Backup destination path is required.")
            })?;
            export_dest = Some(validate_safe_path(dest, true)?);
            let stg = state_dir.join(format!("export-{}.json", uuid::Uuid::new_v4()));
            guards.push(TempFileGuard::new(stg.clone(), 0));
            export_staging = Some(stg.clone());
            SealAction::AccountExport {
                output_path: stg.to_string_lossy().into_owned(),
            }
        }
        SealAction::AccountNew { .. } => {
            let wp = state_dir.join(format!("words-{}.txt", uuid::Uuid::new_v4()));
            guards.push(TempFileGuard::new(wp.clone(), 4096));
            words_out_staging = Some(wp.clone());
            SealAction::AccountNew {
                words_out: wp.to_string_lossy().into_owned(),
            }
        }
        SealAction::AccountImportBackup { input_path } => {
            let raw = read_regular_file_nofollow(Path::new(&input_path), MAX_BACKUP_BYTES)?;
            let _ = validate_encrypted_backup_bytes(&raw)?;
            let g = write_ephemeral_secret(&work_dir, "import", &raw)?;
            let p = g.path.to_string_lossy().into_owned();
            guards.push(g);
            SealAction::AccountImportBackup { input_path: p }
        }
        SealAction::AccountImportWords { .. } => {
            let words = recovery_words_in.unwrap_or_else(|| Zeroizing::new(String::new()));
            ensure(
                words.split_whitespace().count() == 24 && words.is_ascii(),
                "seal_invalid_words",
                "Recovery import requires exactly 24 ASCII words.",
            )?;
            let g = write_ephemeral_secret(&work_dir, "words-in", words.as_bytes())?;
            let p = g.path.to_string_lossy().into_owned();
            guards.push(g);
            SealAction::AccountImportWords { words_file: p }
        }
        SealAction::PaymentImport { input_path } => {
            let raw = read_regular_file_nofollow(Path::new(&input_path), MAX_BACKUP_BYTES)?;
            let parsed = serde_json::from_slice::<Value>(&raw).map_err(|_| {
                SealError::new(
                    "seal_invalid_payment_file",
                    "SEAL payment file must be valid JSON.",
                )
            })?;
            ensure(
                parsed.is_object(),
                "seal_invalid_payment_file",
                "SEAL payment file must be a JSON object.",
            )?;
            let g = write_ephemeral_secret(&work_dir, "payment-in", &raw)?;
            let p = g.path.to_string_lossy().into_owned();
            guards.push(g);
            SealAction::PaymentImport { input_path: p }
        }
        SealAction::PaymentSend {
            position,
            shares,
            recipient_seal,
            direct_final,
            execute,
            ..
        } => {
            let p_buf = state_dir.join(format!("payment-{}.json", uuid::Uuid::new_v4()));
            let p = p_buf.to_string_lossy().into_owned();
            payment_file_guard = Some(TempFileGuard::new(p_buf, 0));
            if execute {
                payment_out_path = Some(p.clone());
            }
            SealAction::PaymentSend {
                position,
                shares,
                recipient_seal,
                output_path: p,
                direct_final,
                execute,
            }
        }
        other => other,
    };

    let host_ram = req.host_ram_bytes.unwrap_or(16 * 1_073_741_824);
    let active_gov = req.active_governor_bytes.unwrap_or(0);
    let mut invocation = build_cli_invocation(
        &effective_action,
        req.security_profile,
        req.offline_session_enforced,
        req.tor_socks_proxy.as_deref(),
        &req.rpc_url,
        &config_path.to_string_lossy(),
        &db_path.to_string_lossy(),
        &key_file_path.to_string_lossy(),
        &state_dir.to_string_lossy(),
        req.touch_id_confirmed,
        host_ram,
    )?;
    invocation.prover_memory = check_prover_memory_with_reserved(host_ram, active_gov, None);
    let needs_prover = invocation.executes_on_chain
        || matches!(
            effective_action,
            SealAction::RfqLegPreview { execute: true, .. }
        );
    ensure(
        !needs_prover || invocation.prover_memory.sufficient,
        "seal_insufficient_memory",
        "SEAL prover requires at least 750 MiB of available RAM. Pause local AI models and retry.",
    )?;

    let bridge = if is_offline_export {
        SealLoopbackRpcBridge::start(RpcBridgeMode::OfflineChainIdOnly, None, cancel_rx.clone())
            .await?
    } else {
        let normalized_tor = invocation
            .tor_proxy_env
            .strip_prefix("unix://")
            .or_else(|| invocation.tor_proxy_env.strip_prefix("unix:"))
            .unwrap_or(&invocation.tor_proxy_env)
            .to_string();
        let resolver = TorSocksResolver::new(Some(normalized_tor));
        let client = resolver.build_http_client(
            true,
            Duration::from_secs(25),
            Some("cloak-seal/0.2"),
            "Start Cloak's isolated Tor transport first.",
            |m| SealError::new("seal_needs_tor", m),
            |m| SealError::new("seal_rpc_bridge_error", m),
        )?;
        SealLoopbackRpcBridge::start(
            RpcBridgeMode::TorPinnedSepolia {
                client,
                upstream_url: req.rpc_url.trim().into(),
                allow_broadcast: invocation.executes_on_chain,
                broadcast_attempted: Arc::new(AtomicBool::new(false)),
            },
            Some(resolver),
            cancel_rx.clone(),
        )
        .await?
    };

    if let Some(idx) = invocation.argv.iter().position(|a| a == "--rpc-url")
        && idx + 1 < invocation.argv.len()
    {
        invocation.argv[idx + 1] = bridge.url();
    }
    let sbpl = if cfg!(target_os = "macos") {
        build_loopback_rpc_seatbelt_profile(&state_dir.to_string_lossy(), bridge.port)?
    } else {
        String::new()
    };
    let proc_res = run_sandboxed_process(
        SandboxedProcessSpec {
            binary: &staged_bin_path,
            argv: &invocation.argv,
            seatbelt_profile: &sbpl,
            work_dir: &work_dir,
            state_dir: &state_dir,
            bridge_port: bridge.port,
            timeout_secs: req.timeout_secs.unwrap_or(120).clamp(5, 300),
        },
        cancel_rx,
    )
    .await;
    let broadcast_attempted = bridge.broadcast_attempted();
    drop(bridge);
    drop(staged_bin_guard);

    let (exit_code, stdout, stderr) = match proc_res {
        Ok(triple) => triple,
        Err(e) if broadcast_attempted => {
            return err(
                "seal_post_broadcast_error",
                format!(
                    "{} A Sepolia transaction was broadcast before this interruption — sync balances and export an updated encrypted backup.",
                    e.message
                ),
            );
        }
        Err(e) => return Err(e),
    };

    let raw_stdout = String::from_utf8_lossy(&stdout);
    if exit_code != 0 {
        let err_code = if broadcast_attempted {
            "seal_post_broadcast_error"
        } else {
            "seal_cli_error"
        };
        let post_note = if broadcast_attempted {
            " A Sepolia transaction was broadcast before this error — sync balances and export an updated encrypted backup."
        } else {
            ""
        };
        if !raw_stdout.trim().is_empty()
            && let Err(env_err) = parse_cli_envelope(&raw_stdout)
            && env_err.code == "seal_cli_error"
        {
            return err(err_code, format!("{}{post_note}", env_err.message));
        }
        let detail = redact_seal_secrets(&String::from_utf8_lossy(&stderr));
        let fallback = if !detail.trim().is_empty() {
            detail
        } else if !raw_stdout.trim().is_empty() {
            redact_seal_secrets(&raw_stdout)
        } else {
            format!("SEAL worker exited with status {exit_code}.")
        };
        return err(err_code, format!("{fallback}{post_note}"));
    }
    if raw_stdout.trim().is_empty() {
        let code = if broadcast_attempted {
            "seal_post_broadcast_error"
        } else {
            "seal_invalid_envelope"
        };
        return err(code, "SEAL worker exited without emitting a JSON envelope.");
    }
    let mut data = parse_cli_envelope(&raw_stdout)?;
    if let Some(map) = data.as_object_mut() {
        map.remove("wordsFile");
    }

    let balances = if matches!(
        effective_action,
        SealAction::Balance
            | SealAction::Sync
            | SealAction::AccountImportBackup { .. }
            | SealAction::AccountImportWords { .. }
            | SealAction::PaymentImport { .. }
    ) {
        Some(parse_balance_envelope(&raw_stdout)?)
    } else {
        None
    };
    let backup_receipt = if let (Some(stg), Some(dest)) = (export_staging, export_dest) {
        let exported = read_regular_file_nofollow(&stg, MAX_BACKUP_BYTES)?;
        Some(write_encrypted_backup_atomic(&dest, &exported)?)
    } else {
        None
    };
    let recovery_words = if let Some(wp) = words_out_staging {
        let raw_w = Zeroizing::new(read_regular_file_nofollow(&wp, 4096)?);
        let text = String::from_utf8_lossy(&raw_w).trim().to_string();
        (!text.is_empty()).then_some(text)
    } else {
        None
    };
    if payment_out_path.is_some()
        && let Some(mut g) = payment_file_guard
    {
        g.disarm();
    }
    drop(guards);
    Ok(SealExecuteResult {
        data,
        balances,
        backup_receipt,
        recovery_words,
        payment_file_path: payment_out_path,
        prover_memory: invocation.prover_memory,
        disclosures: invocation.disclosures,
        broadcast_attempted,
    })
}

#[cfg(unix)]
struct ProcessGroupGuard(Option<u32>);

#[cfg(unix)]
impl ProcessGroupGuard {
    fn kill_now(&mut self) {
        if let Some(pid) = self.0.take()
            && let Ok(pgid) = i32::try_from(pid)
            && pgid > 0
        {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(unix)]
impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

struct ChildTeardownGuard {
    #[cfg(unix)]
    pg: ProcessGroupGuard,
    #[cfg(windows)]
    job: crate::storage::ProcessJobObject,
}

impl ChildTeardownGuard {
    fn kill_now(&mut self) {
        #[cfg(unix)]
        self.pg.kill_now();
        #[cfg(windows)]
        self.job.terminate_all();
    }
}

async fn kill_worker(
    out_abort: &tokio::task::AbortHandle,
    err_abort: &tokio::task::AbortHandle,
    guard: &mut ChildTeardownGuard,
    child: &mut tokio::process::Child,
) {
    out_abort.abort();
    err_abort.abort();
    guard.kill_now();
    let _ = child.kill().await;
    let _ = child.wait().await;
}

async fn drain_and_wait_child(
    mut child: tokio::process::Child,
    mut guard: ChildTeardownGuard,
    timeout_secs: u64,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<(i32, Vec<u8>, Vec<u8>), SealError> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| SealError::new("seal_launch_failed", "Missing stdout."))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| SealError::new("seal_launch_failed", "Missing stderr."))?;
    let mut out_task = tokio::spawn(read_bounded_pipe(stdout, MAX_CLI_OUTPUT_BYTES));
    let err_task = tokio::spawn(async move {
        let (mut collected, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let rem = MAX_STDERR_BYTES.saturating_sub(collected.len());
            if rem > 0 {
                collected.extend_from_slice(&buf[..n.min(rem)]);
            }
        }
        collected
    });
    let (out_abort, err_abort) = (out_task.abort_handle(), err_task.abort_handle());
    if *cancel_rx.borrow() {
        kill_worker(&out_abort, &err_abort, &mut guard, &mut child).await;
        return Err(seal_cancelled());
    }
    let wait_err = |e: std::io::Error| {
        SealError::new("seal_launch_failed", format!("Worker wait failed: {e}"))
    };
    let wait_res = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let (status, stdout_bytes) = tokio::select! {
            _ = cancel_rx.changed() => {
                kill_worker(&out_abort, &err_abort, &mut guard, &mut child).await;
                return Err(seal_cancelled());
            }
            out = &mut out_task => {
                let Ok(bytes) = out.unwrap_or(Ok(Vec::new())) else {
                    kill_worker(&out_abort, &err_abort, &mut guard, &mut child).await;
                    return err(
                        "seal_output_too_large",
                        "SEAL worker output exceeded 1 MiB safety limit.",
                    );
                };
                let status = child.wait().await.map_err(wait_err)?;
                // Reap any orphaned grandchildren that could keep pipes open past worker exit.
                guard.kill_now();
                (status, bytes)
            }
            status_res = child.wait() => {
                let status = status_res.map_err(wait_err)?;
                // Worker exited while stdout may still be held open by an orphaned grandchild.
                guard.kill_now();
                let bytes = match tokio::time::timeout(Duration::from_secs(2), out_task).await {
                    Ok(Ok(Ok(bytes))) => bytes,
                    Ok(Ok(Err(_))) => {
                        err_abort.abort();
                        return err(
                            "seal_output_too_large",
                            "SEAL worker output exceeded 1 MiB safety limit.",
                        );
                    }
                    _ => {
                        out_abort.abort();
                        Vec::new()
                    }
                };
                (status, bytes)
            }
        };
        let stderr_bytes = match tokio::time::timeout(Duration::from_secs(2), err_task).await {
            Ok(Ok(bytes)) => bytes,
            _ => {
                err_abort.abort();
                Vec::new()
            }
        };
        Ok((status.code().unwrap_or(-1), stdout_bytes, stderr_bytes))
    })
    .await;
    match wait_res {
        Ok(res) => res,
        Err(_) => {
            kill_worker(&out_abort, &err_abort, &mut guard, &mut child).await;
            err(
                "seal_worker_timeout",
                "SEAL worker timed out and was stopped.",
            )
        }
    }
}

struct SandboxedProcessSpec<'a> {
    binary: &'a Path,
    argv: &'a [String],
    seatbelt_profile: &'a str,
    work_dir: &'a Path,
    state_dir: &'a Path,
    bridge_port: u16,
    timeout_secs: u64,
}

#[cfg(target_os = "macos")]
async fn run_sandboxed_process(
    spec: SandboxedProcessSpec<'_>,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(i32, Vec<u8>, Vec<u8>), SealError> {
    let _ = (spec.work_dir, spec.bridge_port);
    if *cancel_rx.borrow() {
        return Err(seal_cancelled());
    }
    let child = tokio::process::Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(spec.seatbelt_profile)
        .arg(spec.binary)
        .args(spec.argv)
        .current_dir(spec.state_dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", spec.state_dir)
        .env("TMPDIR", spec.state_dir)
        .env("NO_PROXY", "*")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            SealError::new(
                "seal_launch_failed",
                format!("Could not start SEAL worker: {e}"),
            )
        })?;
    let guard = ChildTeardownGuard {
        pg: ProcessGroupGuard(child.id()),
    };
    drain_and_wait_child(child, guard, spec.timeout_secs, cancel_rx).await
}

#[cfg(target_os = "linux")]
fn build_seal_linux_landlock_fd(
    work_dir: &Path,
    state_dir: &Path,
    bridge_port: u16,
    include_fs: bool,
) -> Result<std::os::unix::io::OwnedFd, SealError> {
    use landlock::{
        ABI, Access, AccessFs, AccessNet, NetPort, Ruleset, RulesetAttr, RulesetCreatedAttr,
        path_beneath_rules,
    };
    let map_ll = |e: landlock::RulesetError| {
        SealError::new(
            "seal_sandbox_unavailable",
            format!("Linux Landlock setup failed: {e}"),
        )
    };
    let mut builder = Ruleset::default();
    if include_fs {
        builder = builder
            .handle_access(AccessFs::from_all(ABI::V5))
            .map_err(map_ll)?;
    }
    let mut created = builder
        .handle_access(AccessNet::from_all(ABI::V5))
        .map_err(map_ll)?
        .create()
        .map_err(map_ll)?
        .add_rule(NetPort::new(bridge_port, AccessNet::ConnectTcp))
        .map_err(map_ll)?;
    if include_fs {
        let mut ro: Vec<PathBuf> = crate::linux_sandbox::STANDARD_READ_ONLY_SYSTEM_PATHS
            .iter()
            .copied()
            .chain(["/bin", "/etc/alternatives", "/proc"])
            .map(PathBuf::from)
            .collect();
        ro.push(work_dir.to_path_buf());
        let rw = vec![state_dir.to_path_buf(), PathBuf::from("/dev/null")];
        created = created
            .add_rules(path_beneath_rules(&ro, AccessFs::from_read(ABI::V5)))
            .map_err(map_ll)?
            .add_rules(path_beneath_rules(&rw, AccessFs::from_all(ABI::V5)))
            .map_err(map_ll)?;
    }
    let fd: Option<std::os::unix::io::OwnedFd> = created.into();
    fd.ok_or_else(|| {
        SealError::new(
            "seal_sandbox_unavailable",
            "Kernel did not enforce Linux Landlock ruleset.",
        )
    })
}

#[cfg(target_os = "linux")]
async fn run_sandboxed_process(
    spec: SandboxedProcessSpec<'_>,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(i32, Vec<u8>, Vec<u8>), SealError> {
    use std::os::unix::io::AsRawFd;
    let _ = spec.seatbelt_profile;
    let (binary, argv, work_dir, state_dir, bridge_port, timeout_secs) = (
        spec.binary,
        spec.argv,
        spec.work_dir,
        spec.state_dir,
        spec.bridge_port,
        spec.timeout_secs,
    );
    if *cancel_rx.borrow() {
        return Err(seal_cancelled());
    }
    let caps = crate::linux_sandbox::probe_linux_sandbox_capabilities();
    ensure(
        caps.landlock_abi.is_some_and(|abi| abi >= 4),
        "seal_sandbox_unavailable",
        "Confined SEAL execution on Linux requires Landlock ABI v4+ (kernel >= 6.7) to restrict TCP to Cloak's loopback RPC port.",
    )?;
    let bwrap = caps
        .bwrap_path
        .filter(|_| caps.unprivileged_userns_allowed != Some(false));
    let ruleset_fd =
        build_seal_linux_landlock_fd(work_dir, state_dir, bridge_port, bwrap.is_none())?;
    let mut cmd = if let Some(bwrap_bin) = bwrap {
        let mut bargs: Vec<String> = vec![
            "--unshare-pid".into(),
            "--unshare-ipc".into(),
            "--unshare-uts".into(),
            "--clearenv".into(),
            "--die-with-parent".into(),
            "--new-session".into(),
            "--proc".into(),
            "/proc".into(),
            "--dev".into(),
            "/dev".into(),
            "--tmpfs".into(),
            "/tmp".into(),
            "--chdir".into(),
            state_dir.to_string_lossy().into_owned(),
            "--setenv".into(),
            "PATH".into(),
            "/usr/bin:/bin".into(),
            "--setenv".into(),
            "HOME".into(),
            state_dir.to_string_lossy().into_owned(),
            "--setenv".into(),
            "TMPDIR".into(),
            state_dir.to_string_lossy().into_owned(),
            "--setenv".into(),
            "NO_PROXY".into(),
            "*".into(),
        ];
        for p in crate::linux_sandbox::STANDARD_READ_ONLY_SYSTEM_PATHS
            .iter()
            .copied()
            .filter(|&p| p != "/dev/urandom")
            .chain(["/bin", "/etc/alternatives"])
        {
            bargs.extend(["--ro-bind-try".into(), p.into(), p.into()]);
        }
        let work_s = work_dir.to_string_lossy().into_owned();
        let state_s = state_dir.to_string_lossy().into_owned();
        bargs.extend(["--ro-bind".into(), work_s.clone(), work_s]);
        bargs.extend(["--bind".into(), state_s.clone(), state_s]);
        bargs.push("--".into());
        bargs.push(binary.to_string_lossy().into_owned());
        bargs.extend(argv.iter().cloned());
        let mut c = tokio::process::Command::new(bwrap_bin);
        c.args(bargs);
        c
    } else {
        let mut c = tokio::process::Command::new(binary);
        c.args(argv);
        c
    };
    cmd.current_dir(state_dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", state_dir)
        .env("TMPDIR", state_dir)
        .env("NO_PROXY", "*")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let parent_pid = unsafe { libc::getpid() };
    unsafe {
        cmd.pre_exec(move || {
            let _ = libc::prctl(
                libc::PR_SET_DUMPABLE,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            );
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGTERM as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent_pid {
                libc::_exit(128 + libc::SIGTERM);
            }
            if libc::prctl(
                libc::PR_SET_NO_NEW_PRIVS,
                1 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(
                libc::SYS_landlock_restrict_self,
                ruleset_fd.as_raw_fd(),
                0u32,
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(|e| {
        SealError::new(
            "seal_launch_failed",
            format!("Could not start confined Linux SEAL worker: {e}"),
        )
    })?;
    let guard = ChildTeardownGuard {
        pg: ProcessGroupGuard(child.id()),
    };
    drain_and_wait_child(child, guard, timeout_secs, cancel_rx).await
}

#[cfg(windows)]
async fn run_sandboxed_process(
    spec: SandboxedProcessSpec<'_>,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(i32, Vec<u8>, Vec<u8>), SealError> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = (spec.seatbelt_profile, spec.work_dir, spec.bridge_port);
    let (binary, argv, state_dir, timeout_secs) =
        (spec.binary, spec.argv, spec.state_dir, spec.timeout_secs);
    if *cancel_rx.borrow() {
        return Err(seal_cancelled());
    }
    let job = crate::storage::ProcessJobObject::new_kill_on_close().map_err(|e| {
        SealError::new(
            "seal_launch_failed",
            format!("Could not create Windows Job Object for SEAL worker: {e}"),
        )
    })?;
    let mut cmd = tokio::process::Command::new(binary);
    cmd.args(argv)
        .current_dir(state_dir)
        .env_clear()
        .env("HOME", state_dir)
        .env("USERPROFILE", state_dir)
        .env("TEMP", state_dir)
        .env("TMP", state_dir)
        .env("NO_PROXY", "*")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(sys_root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", sys_root);
    }
    let mut child = cmd.spawn().map_err(|e| {
        SealError::new(
            "seal_launch_failed",
            format!("Could not start Windows SEAL worker: {e}"),
        )
    })?;
    let Some(pid) = child.id() else {
        let _ = child.kill().await;
        return err(
            "seal_launch_failed",
            "Windows SEAL worker exited before Job Object attach.",
        );
    };
    if let Err(e) = job.assign_pid(pid) {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return err(
            "seal_launch_failed",
            format!("Could not attach Windows SEAL worker to Job Object: {e}"),
        );
    }
    let guard = ChildTeardownGuard { job };
    drain_and_wait_child(child, guard, timeout_secs, cancel_rx).await
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
async fn run_sandboxed_process(
    spec: SandboxedProcessSpec<'_>,
    _cancel_rx: watch::Receiver<bool>,
) -> Result<(i32, Vec<u8>, Vec<u8>), SealError> {
    let _ = (
        spec.binary,
        spec.argv,
        spec.seatbelt_profile,
        spec.work_dir,
        spec.state_dir,
        spec.bridge_port,
        spec.timeout_secs,
    );
    err(
        "seal_unsupported_platform",
        "Confined SEAL worker execution is supported on macOS, Linux, and Windows.",
    )
}
