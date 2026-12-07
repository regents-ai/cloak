//! Privacy Pools v2 Phase 1 host coordinator: encrypted `CSW2` vault & crash-safe
//! recovery store + full [`PrivacyPoolsBackend`] lifecycle over the sandboxed worker,
//! read-only [`VerifiedArtifactCache`], and role-scoped [`PrivacyPoolsBroker`].
//!
//! Security & failure-mode invariants enforced here:
//! 1. **Per-chain ceremony pinning:** Verifies on-chain `depositVerifier` bytecode
//!    `keccak256` against the chain manifest before proving (blocking cross-ceremony
//!    proofs such as Production `1.1.0` keys against Sepolia `1.0.0` verifier).
//! 2. **ASP screening pending gate:** Newly deposited notes enter `AspScreeningPending`
//!    and are NEVER spendable in `PrivateTransfer` or `RelayedWithdraw` until bulk
//!    ASP sync verifies them against `ASPRegistry.latestASPRoot()`.
//! 3. **Pre-warm & sync before short-lived quote:** `prepare()` fails closed unless
//!    artifacts are pre-warmed and state is synced; quotes are re-checked both before
//!    and after proving (`pp quote expired_during_proving`).
//! 4. **Zero silent fallbacks on relayer/ASP outage:** Relayer or ASP unavailability
//!    fails closed — never silently falling back to self-relay (exposes EOA) or public
//!    `Ragequit` (links exit to deposit). `RagequitPublicExit` requires explicit user
//!    initiation with privacy-loss disclosure.
//! 5. **Crash/timeout recovery via `CSW2` + `PoolVault.spentNullifiers(nf)`:** Every
//!    submission writes an encrypted `0o600` `CSW2` recovery row BEFORE broadcast;
//!    `reconcile()` checks on-chain `PoolVault.spentNullifiers(nf)` before permitting
//!    any retry (preventing double-spend across relayer timeouts & worker crashes).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use async_trait::async_trait;
use hmac::{Hmac, Mac};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    privacy_pools::{
        AssetRoute, AuthorizedOperation, BrokerHttpRequest, BrokerRole, CapabilitiesSyncRequest,
        CapabilitiesSyncResponse, CeremonyTier, CustodyAuthorizationModel, HostAuthorization,
        PrepareOperationRequest, PreparedOperationPlan, PrivacyPoolsBackend, PrivacyPoolsBroker,
        PrivacyPoolsChainManifest, PrivacyPoolsOpKind, ReconciliationState,
        SandboxedPrivacyPoolsWorker, SubmittedOperation, VaultBackupRequest, VaultBackupResult,
        VerifiedArtifactCache, VerifiedCircuitFiles, base64_decode, base64_encode,
        frozen_chain_manifests,
    },
    protocol::{Code, Failure},
};

type HmacSha256 = Hmac<Sha256>;

const CSW2_MAGIC: &[u8; 4] = b"CSW2";
const CSW2_NONCE_LEN: usize = 12;

// MARK: - Durable Encrypted CSW2 Vault & Recovery State

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyPoolsNoteStatus {
    /// Deposited on-chain; awaiting bulk ASP association-set inclusion.
    /// NEVER spendable for private transfer or relayed withdrawal.
    AspScreeningPending,
    /// Verified included in bulk ASP leaves matching `ASPRegistry.latestASPRoot()`.
    AspApprovedSpendable,
    /// Input note committed in an in-flight `CSW2` recovery row; locked until reconciled.
    InFlight,
    /// Confirmed spent on-chain (`PoolVault.spentNullifiers(nf) == true`).
    Spent,
    /// Explicitly exited publicly via user-initiated `Ragequit`.
    RagequitExited,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsNoteRecord {
    pub commitment: String,
    pub nullifier: String,
    pub label: String,
    pub asset_symbol: String,
    pub pool_asset_address: String,
    pub amount_raw: u128,
    pub status: PrivacyPoolsNoteStatus,
    pub deposit_tx_hash: Option<String>,
    pub created_at_unix: i64,
}

/// Encrypted in-flight operation record persisted in `CSW2` **before** submission
/// so worker crashes, host restarts, and relayer timeouts always reconcile against
/// on-chain `PoolVault.spentNullifiers(nf)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsRecoveryRow {
    pub op_id: String,
    pub kind: PrivacyPoolsOpKind,
    pub chain_id: u64,
    pub processor_address: String,
    pub plan_sha256: String,
    pub asp_root: String,
    pub input_nullifiers: Vec<String>,
    pub output_commitments: Vec<String>,
    pub status: String,
    pub tx_hash: Option<String>,
    pub created_at_unix: i64,
    /// Snapshot of each input note's status before marking `InFlight`, so `reconcile()`
    /// restores the exact prior status when `PoolVault.spentNullifiers(nf) == false`.
    #[serde(default)]
    pub pre_flight_note_statuses: BTreeMap<String, PrivacyPoolsNoteStatus>,
    /// Pre-computed output/change note persisted BEFORE network submission so a
    /// crash or relayer timeout never loses the change note upon on-chain confirmation.
    #[serde(default)]
    pub pending_output_note: Option<PrivacyPoolsNoteRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsVaultState {
    pub chain_id: u64,
    pub last_synced_block: u64,
    pub last_verified_asp_root: String,
    pub verifier_codehash_verified: bool,
    pub relayer_processor_verified: bool,
    pub notes: Vec<PrivacyPoolsNoteRecord>,
    /// Opaque HMAC-keyed recovery rows (no raw nullifiers or op IDs in map keys).
    pub recovery_rows: BTreeMap<String, PrivacyPoolsRecoveryRow>,
    /// Consumed single-use `plan_sha256` digests (prevents replay/double-submit).
    pub consumed_plan_hashes: BTreeSet<String>,
}

/// Owner-only (`0o700` dir, `0o600` file) encrypted `CSW2` AEAD+AAD vault store
/// with opaque HMAC-derived filename (never leaking addresses, viewing keys, or nullifiers).
pub struct PrivacyPoolsVaultStore {
    path: PathBuf,
    aad: Vec<u8>,
    enc_key: Zeroizing<[u8; 32]>,
    mac_key: Zeroizing<[u8; 32]>,
}

impl PrivacyPoolsVaultStore {
    /// Creates an owner-only `CSW2` AEAD+AAD vault store whose encryption and MAC
    /// keys are derived via keyed HMAC-SHA256 domain separation from high-entropy
    /// 32-byte host secret key material (matching `wallet/engine/src/state.rs`).
    /// Never pass public identifiers or summary fingerprints here.
    pub fn new(
        directory: &Path,
        chain_id: u64,
        vault_secret_key: &[u8; 32],
    ) -> Result<Self, Failure> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .map_err(|_| Failure::internal("pp vault mkdir"))?;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|_| Failure::internal("pp vault chmod"))?;

        let enc_key = derive_hmac_domain_key(vault_secret_key, b"cloak-ppv2-vault-enc-v1");
        let mac_key = derive_hmac_domain_key(vault_secret_key, b"cloak-ppv2-vault-mac-v1");
        let file_tag = hmac_tag(&mac_key, b"cloak-ppv2-file-v1", &chain_id.to_be_bytes());
        let path = directory.join(format!("pp-{file_tag}.state2"));
        let aad = format!("cloak-ppv2-csw2:{chain_id}:{file_tag}").into_bytes();

        Ok(Self {
            path,
            aad,
            enc_key,
            mac_key,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn recovery_row_key(&self, op_id: &str) -> String {
        hmac_tag(
            &self.mac_key,
            b"cloak-ppv2-recovery-row-v1",
            op_id.as_bytes(),
        )
    }

    pub fn load(&self) -> Result<Option<PrivacyPoolsVaultState>, Failure> {
        match fs::read(&self.path) {
            Ok(bytes) => self.decrypt_csw2(&bytes).map(Some),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Failure::state_unreadable("pp vault read")),
        }
    }

    pub fn save(&self, state: &PrivacyPoolsVaultState) -> Result<(), Failure> {
        let sealed = self.encrypt_csw2(state)?;
        self.write_sealed_atomic(&sealed)
    }

    pub fn export_encrypted_blob(
        &self,
        state: &PrivacyPoolsVaultState,
    ) -> Result<Vec<u8>, Failure> {
        self.encrypt_csw2(state)
    }

    pub fn restore_encrypted_blob(&self, sealed: &[u8]) -> Result<PrivacyPoolsVaultState, Failure> {
        let decoded = self.decrypt_csw2(sealed)?;
        self.write_sealed_atomic(sealed)?;
        Ok(decoded)
    }

    pub fn audit_storage(&self) -> (bool, String, bool) {
        let filename = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let opaque_ok = filename.starts_with("pp-")
            && filename.ends_with(".state2")
            && !filename.contains("0x")
            && !filename.contains("0zk");
        let dir_ok = self
            .path
            .parent()
            .and_then(|p| fs::metadata(p).ok())
            .is_some_and(|m| (m.permissions().mode() & 0o777) == 0o700);
        let Ok(meta) = fs::metadata(&self.path) else {
            return (false, "unsaved".to_owned(), opaque_ok && dir_ok);
        };
        let mode = meta.permissions().mode() & 0o777;
        let perms = format!("0{mode:03o}");
        let magic_ok = fs::read(&self.path)
            .map(|b| b.len() > CSW2_MAGIC.len() + CSW2_NONCE_LEN && &b[..4] == CSW2_MAGIC)
            .unwrap_or(false);
        (magic_ok && mode == 0o600 && dir_ok, perms, opaque_ok)
    }

    fn encrypt_csw2(&self, state: &PrivacyPoolsVaultState) -> Result<Vec<u8>, Failure> {
        let plain = Zeroizing::new(
            rmp_serde::to_vec_named(state).map_err(|_| Failure::internal("pp vault encode"))?,
        );
        let mut nonce = [0u8; CSW2_NONCE_LEN];
        SysRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Failure::internal("pp vault rng"))?;
        let cipher =
            Aes256Gcm::new_from_slice(self.enc_key.as_slice()).expect("32-byte AES-256 key");
        let ciphertext = cipher
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plain.as_slice(),
                    aad: &self.aad,
                },
            )
            .map_err(|_| Failure::internal("pp vault encrypt"))?;

        let mut out = Vec::with_capacity(CSW2_MAGIC.len() + CSW2_NONCE_LEN + ciphertext.len());
        out.extend_from_slice(CSW2_MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt_csw2(&self, sealed: &[u8]) -> Result<PrivacyPoolsVaultState, Failure> {
        if sealed.len() <= CSW2_MAGIC.len() + CSW2_NONCE_LEN || &sealed[..4] != CSW2_MAGIC {
            return Err(Failure::state_unreadable("pp vault csw2 header"));
        }
        let (nonce, ciphertext) = sealed[4..].split_at(CSW2_NONCE_LEN);
        let nonce: [u8; CSW2_NONCE_LEN] = nonce.try_into().expect("12-byte nonce");
        let cipher =
            Aes256Gcm::new_from_slice(self.enc_key.as_slice()).expect("32-byte AES-256 key");
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    &Nonce::from(nonce),
                    Payload {
                        msg: ciphertext,
                        aad: &self.aad,
                    },
                )
                .map_err(|_| Failure::state_unreadable("pp vault csw2 decrypt"))?,
        );
        rmp_serde::from_slice(&plain).map_err(|_| Failure::state_unreadable("pp vault decode"))
    }

    fn write_sealed_atomic(&self, sealed: &[u8]) -> Result<(), Failure> {
        let mut tmp = self.path.as_os_str().to_os_string();
        tmp.push(".tmp");
        let tmp_path = PathBuf::from(tmp);
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|_| Failure::internal("pp vault tmp open"))?;
            file.write_all(sealed)
                .map_err(|_| Failure::internal("pp vault tmp write"))?;
            file.sync_all()
                .map_err(|_| Failure::internal("pp vault tmp sync"))?;
        }
        fs::rename(&tmp_path, &self.path).map_err(|_| Failure::internal("pp vault rename"))?;
        if let Some(parent) = self.path.parent() {
            File::open(parent)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| Failure::internal("pp vault dir sync"))?;
        }
        Ok(())
    }
}

fn derive_hmac_domain_key(secret_key: &[u8; 32], domain: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret_key).expect("32-byte HMAC key");
    mac.update(domain);
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&mac.finalize().into_bytes());
    key
}

fn random_bn254_scalar_hex() -> Result<String, Failure> {
    let mut bytes = [0u8; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Failure::internal("pp note salt rng"))?;
    // Mask top 3 bits -> 253 bits of CSPRNG entropy strictly below BN254_SCALAR_MODULUS.
    bytes[0] &= 0x1f;
    Ok(format!("0x{}", hex::encode(bytes)))
}

fn random_note_label_decimal() -> Result<String, Failure> {
    let mut bytes = [0u8; 16];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Failure::internal("pp note label rng"))?;
    let val = u128::from_be_bytes(bytes).max(1);
    Ok(val.to_string())
}

fn hmac_tag(mac_key: &[u8; 32], domain: &[u8], payload: &[u8]) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(mac_key).expect("32-byte HMAC key");
    mac.update(domain);
    mac.update(b":");
    mac.update(payload);
    hex::encode(&mac.finalize().into_bytes()[..16])
}

// MARK: - Full Host-Owned PrivacyPoolsBackend Implementation (Phase 1 Sepolia)

#[derive(Clone, Debug)]
pub struct SandboxedBackendConfig {
    pub chain_id: u64,
    pub rpc_url: String,
    pub asp_base_url: String,
    pub relayer_base_url: String,
    pub node_bin: PathBuf,
    pub worker_script: PathBuf,
    pub stderr_log: PathBuf,
    pub require_finalized_block: bool,
    pub quote_ttl_seconds: i64,
}

#[derive(Clone, Debug)]
struct PendingPreparedContext {
    plan: PreparedOperationPlan,
    asp_root_at_prepare: String,
    amount_raw: u128,
    quoted_fee_raw: u128,
    selected_note_commitments: Vec<String>,
    selected_input_nullifiers: Vec<String>,
    pending_deposit_note: Option<PrivacyPoolsNoteRecord>,
    signed_raw_tx_hex: Option<String>,
}

/// Complete Phase 1 host-owned [`PrivacyPoolsBackend`] combining:
/// - MacOS Seatbelt `(deny network*)(deny file-write*)` sandboxed worker
/// - Role-scoped [`PrivacyPoolsBroker`] (`pp_rpc`, `pp_asp`, `pp_relayer`, `pp_artifact`)
/// - Read-only SHA-256-pinned [`VerifiedArtifactCache`] (local paths, zero base64 `.zkey` IPC)
/// - Owner-only encrypted `CSW2` [`PrivacyPoolsVaultStore`] with pre-submit recovery rows
pub struct SandboxedPrivacyPoolsBackend {
    config: SandboxedBackendConfig,
    manifest: PrivacyPoolsChainManifest,
    worker: Option<SandboxedPrivacyPoolsWorker>,
    worker_idled: bool,
    last_worker_activity: Option<std::time::Instant>,
    broker: PrivacyPoolsBroker,
    artifact_cache: VerifiedArtifactCache,
    vault_store: PrivacyPoolsVaultStore,
    state: PrivacyPoolsVaultState,
    prewarmed_circuits: BTreeMap<String, VerifiedCircuitFiles>,
    prepared_ops: BTreeMap<String, PendingPreparedContext>,
    clock_override_unix: Option<i64>,
}

impl SandboxedPrivacyPoolsBackend {
    pub fn new(
        config: SandboxedBackendConfig,
        broker: PrivacyPoolsBroker,
        artifact_cache: VerifiedArtifactCache,
        vault_store: PrivacyPoolsVaultStore,
    ) -> Result<Self, Failure> {
        let manifest = frozen_chain_manifests()
            .into_iter()
            .find(|m| m.chain_id == config.chain_id)
            .ok_or_else(|| {
                Failure::invalid_request("Unsupported Privacy Pools chain ID.", "pp backend chain")
            })?;

        let worker = SandboxedPrivacyPoolsWorker::spawn(
            &config.node_bin,
            &config.worker_script,
            config.stderr_log.clone(),
        )?;

        let mut state = vault_store.load()?.unwrap_or_default();
        if state.chain_id == 0 {
            state.chain_id = config.chain_id;
        }

        Ok(Self {
            config,
            manifest,
            worker: Some(worker),
            worker_idled: false,
            last_worker_activity: Some(std::time::Instant::now()),
            broker,
            artifact_cache,
            vault_store,
            state,
            prewarmed_circuits: BTreeMap::new(),
            prepared_ops: BTreeMap::new(),
            clock_override_unix: None,
        })
    }

    pub fn broker(&self) -> &PrivacyPoolsBroker {
        &self.broker
    }

    pub fn vault_state(&self) -> &PrivacyPoolsVaultState {
        &self.state
    }

    pub fn vault_store(&self) -> &PrivacyPoolsVaultStore {
        &self.vault_store
    }

    pub fn set_clock_override(&mut self, unix_secs: Option<i64>) {
        self.clock_override_unix = unix_secs;
    }

    pub fn set_require_finalized_block(&mut self, required: bool) {
        self.config.require_finalized_block = required;
    }

    /// Attaches signed EIP-1559/legacy raw transaction bytes (`0x...`) for a prepared
    /// `Deposit` or `RagequitPublicExit` operation prior to `prove_and_submit()`.
    /// Mandatory on non-loopback live RPCs so raw tx broadcast fails closed if unsigned.
    pub fn attach_signed_raw_tx(&mut self, op_id: &str, raw_tx_hex: String) -> Result<(), Failure> {
        let trimmed = raw_tx_hex.trim();
        let hex_body = trimmed.strip_prefix("0x").ok_or_else(|| {
            Failure::invalid_request(
                "Signed raw transaction must be 0x-prefixed hex.",
                "pp raw_tx",
            )
        })?;
        if hex_body.is_empty()
            || !hex_body.len().is_multiple_of(2)
            || !hex_body.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Failure::invalid_request(
                "Signed raw transaction hex is malformed.",
                "pp raw_tx",
            ));
        }
        let ctx = self.prepared_ops.get_mut(op_id).ok_or_else(|| {
            Failure::new(
                Code::Rejected,
                "No prepared Privacy Pools operation found for signed raw transaction.",
                "pp submit unprepared",
            )
        })?;
        ctx.signed_raw_tx_hex = Some(trimmed.to_owned());
        Ok(())
    }

    /// Simulates a sudden worker process crash (dropping/killing the subprocess)
    /// to test `CSW2` recovery & respawn invariants.
    pub fn simulate_worker_crash(&mut self) {
        self.worker = None;
        self.worker_idled = false;
    }

    /// Reaps the sandboxed Node.js worker intentionally to reclaim V8 + snarkjs RAM (~200–350 MB)
    /// while preserving `CSW2` vault state; the next proof operation lazily respawns it.
    pub fn evict_worker_for_idle(&mut self) -> bool {
        if self.worker.is_none() {
            return false;
        }
        self.worker = None;
        self.worker_idled = true;
        true
    }

    /// Reaps the sandboxed Node.js worker if no operation has used it for at least `max_idle`.
    pub fn evict_worker_if_idle(&mut self, max_idle: std::time::Duration) -> bool {
        if self.worker.is_none() {
            return false;
        }
        if self
            .last_worker_activity
            .map(|t| t.elapsed() >= max_idle)
            .unwrap_or(true)
        {
            return self.evict_worker_for_idle();
        }
        false
    }

    pub fn is_worker_running(&self) -> bool {
        self.worker.is_some()
    }

    pub fn respawn_worker(&mut self) -> Result<(), Failure> {
        let worker = SandboxedPrivacyPoolsWorker::spawn(
            &self.config.node_bin,
            &self.config.worker_script,
            self.config.stderr_log.clone(),
        )?;
        self.worker = Some(worker);
        self.worker_idled = false;
        self.last_worker_activity = Some(std::time::Instant::now());
        Ok(())
    }

    fn now_unix(&self) -> i64 {
        self.clock_override_unix.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64)
        })
    }

    async fn call_worker(&mut self, op: &str, params: Value) -> Result<Value, Failure> {
        if self.worker.is_none() && self.worker_idled {
            self.respawn_worker()?;
        }
        let worker = self.worker.as_mut().ok_or_else(|| {
            Failure::new(
                Code::Internal,
                "Privacy Pools worker crashed or is stopped; respawn and reconcile via CSW2.",
                "pp worker crashed",
            )
        })?;
        let res = worker.call(op, params, &mut self.broker).await;
        self.last_worker_activity = Some(std::time::Instant::now());
        res
    }

    /// Unlocks volatile keys inside the sandboxed worker using a host-signed EIP-712
    /// derivation signature (never persisted to disk or emitted in logs).
    pub async fn unlock_account(
        &mut self,
        signature: &str,
        signer_address: &str,
        address_hash: &str,
        revocable_key_index: &str,
    ) -> Result<Value, Failure> {
        self.call_worker(
            "derive_account",
            json!({
                "signature": signature,
                "signerAddress": signer_address,
                "addressHash": address_hash,
                "revocableKeyIndex": revocable_key_index,
            }),
        )
        .await
    }

    pub async fn lock_account(&mut self) -> Result<Value, Failure> {
        self.call_worker("lock_session", json!({})).await
    }

    /// Pre-warms a circuit in Cloak's read-only local SHA-256 cache strictly through
    /// `PrivacyPoolsBroker` (`pp_artifact`), returning verified local paths.
    pub async fn prewarm_circuit(
        &mut self,
        circuit: &str,
        op_id: &str,
    ) -> Result<VerifiedCircuitFiles, Failure> {
        let tier = CeremonyTier::for_chain_id(self.config.chain_id)?;
        let files = self
            .artifact_cache
            .ensure_circuit(tier, circuit, op_id, &mut self.broker)
            .await?;
        self.prewarmed_circuits
            .insert(circuit.to_owned(), files.clone());
        Ok(files)
    }

    /// Runs a real Groth16 `deposit` proof inside the `(deny network*)(deny file-write*)`
    /// worker using verified read-only local cache paths, optionally verifying the proof
    /// live via `eth_call` (`depositVerifier.verifyProof`) over `pp_rpc`.
    pub async fn prove_deposit_from_cache(
        &mut self,
        witness: Value,
        verify_on_chain: bool,
        op_id: &str,
    ) -> Result<Value, Failure> {
        let files = match self.prewarmed_circuits.get("deposit").cloned() {
            Some(f) => f,
            None => self.prewarm_circuit("deposit", op_id).await?,
        };
        let verify_cfg = if verify_on_chain {
            json!({
                "rpcUrl": self.config.rpc_url,
                "verifierAddress": self.manifest.deposit_verifier,
                "opId": op_id,
            })
        } else {
            Value::Null
        };
        self.call_worker(
            "prove_deposit_local_cache",
            json!({
                "circuitFiles": {
                    "wasmPath": files.wasm_path,
                    "wasmSha256": files.wasm_sha256,
                    "provingKeyPath": files.proving_key_path,
                    "provingKeySha256": files.proving_key_sha256,
                    "verificationKeyPath": files.verification_key_path,
                    "verificationKeySha256": files.verification_key_sha256,
                },
                "witness": witness,
                "verifyOnChain": verify_cfg,
            }),
        )
        .await
    }

    /// Computes total spendable (ASP-approved) vs pending (ASP screening) raw balance for `asset_symbol`.
    pub fn balances_for_asset(&self, asset_symbol: &str) -> (u128, u128) {
        let mut spendable = 0u128;
        let mut pending = 0u128;
        for note in &self.state.notes {
            if !note.asset_symbol.eq_ignore_ascii_case(asset_symbol) {
                continue;
            }
            match note.status {
                PrivacyPoolsNoteStatus::AspApprovedSpendable => {
                    spendable = spendable.saturating_add(note.amount_raw);
                }
                PrivacyPoolsNoteStatus::AspScreeningPending => {
                    pending = pending.saturating_add(note.amount_raw);
                }
                _ => {}
            }
        }
        (spendable, pending)
    }

    fn resolve_asset_route(&self, symbol: &str) -> Result<(AssetRoute, String, u8), Failure> {
        for route in &self.manifest.asset_routes {
            match route {
                AssetRoute::DirectPoolAsset {
                    symbol: s,
                    pool_asset_address,
                    decimals,
                    ..
                } if s.eq_ignore_ascii_case(symbol) => {
                    return Ok((route.clone(), pool_asset_address.clone(), *decimals));
                }
                AssetRoute::YieldShareWrapped {
                    external_symbol,
                    share_token_address,
                    external_decimals,
                    ..
                } if external_symbol.eq_ignore_ascii_case(symbol) => {
                    return Ok((
                        route.clone(),
                        share_token_address.clone(),
                        *external_decimals,
                    ));
                }
                _ => {}
            }
        }
        Err(Failure::new(
            Code::Rejected,
            "Asset is not configured in the frozen Privacy Pools chain manifest.",
            "pp asset unsupported",
        ))
    }

    fn compute_plan_sha256(
        req: &PrepareOperationRequest,
        processor_address: &str,
        asp_root: &str,
        quoted_fee_raw: &str,
        quote_expires_at_unix: i64,
        input_nullifiers: &[String],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"cloak.ppv2.plan.v1\x1f");
        hasher.update(req.op_id.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(req.chain_id.to_be_bytes());
        hasher.update(b"\x1f");
        hasher.update(format!("{:?}", req.kind).as_bytes());
        hasher.update(b"\x1f");
        hasher.update(processor_address.to_ascii_lowercase().as_bytes());
        hasher.update(b"\x1f");
        hasher.update(req.asset_symbol.to_ascii_uppercase().as_bytes());
        hasher.update(b"\x1f");
        hasher.update(req.amount_decimal.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(req.recipient.as_deref().unwrap_or("").as_bytes());
        hasher.update(b"\x1f");
        hasher.update(asp_root.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(quoted_fee_raw.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(quote_expires_at_unix.to_be_bytes());
        for nf in input_nullifiers {
            hasher.update(b"\x1f");
            hasher.update(nf.as_bytes());
        }
        hex::encode(hasher.finalize())
    }
}

#[async_trait]
impl PrivacyPoolsBackend for SandboxedPrivacyPoolsBackend {
    async fn capabilities_and_sync(
        &mut self,
        req: &CapabilitiesSyncRequest,
    ) -> Result<CapabilitiesSyncResponse, Failure> {
        if req.chain_id != self.config.chain_id {
            return Err(Failure::invalid_request(
                "Chain ID does not match Privacy Pools backend configuration.",
                "pp sync chain_mismatch",
            ));
        }

        // 1. Verify on-chain depositVerifier codehash matches our pinned ceremony!
        let codehash_check = self
            .call_worker(
                "check_contract_codehash",
                json!({
                    "rpcUrl": self.config.rpc_url,
                    "address": self.manifest.deposit_verifier,
                    "expectedCodehash": self.manifest.deposit_verifier_codehash,
                    "opId": req.op_id,
                }),
            )
            .await?;
        if codehash_check["matches"] != Value::Bool(true) {
            self.state.verifier_codehash_verified = false;
            return Err(Failure::new(
                Code::Rejected,
                "On-chain Privacy Pools verifier codehash does not match the pinned ceremony manifest.",
                "pp verifier codehash_mismatch",
            ));
        }
        self.state.verifier_codehash_verified = true;

        // 2. Verify RPC finality (fail closed if finality is required and unavailable!).
        let finalized = self
            .call_worker(
                "broker_rpc_finalized_block",
                json!({
                    "rpcUrl": self.config.rpc_url,
                    "opId": req.op_id,
                }),
            )
            .await?;
        let synced_block = if finalized["status"] == "finalized" {
            let hex_num = finalized["blockNumber"].as_str().unwrap_or("0x0");
            u64::from_str_radix(hex_num.trim_start_matches("0x"), 16).unwrap_or(0)
        } else if self.config.require_finalized_block {
            return Err(Failure::new(
                Code::Rejected,
                "RPC finality tag is unavailable; refusing unsafe unfinalized Privacy Pools sync.",
                "pp rpc finality_unavailable",
            ));
        } else {
            let latest = self
                .call_worker(
                    "broker_rpc_block_number",
                    json!({
                        "rpcUrl": self.config.rpc_url,
                        "opId": req.op_id,
                    }),
                )
                .await?;
            let hex_num = latest["blockNumber"].as_str().unwrap_or("0x0");
            u64::from_str_radix(hex_num.trim_start_matches("0x"), 16).unwrap_or(0)
        };

        // 3. Cross-check relayer `/v1/details` against frozen manifest (proof-bound processor check!).
        let relayer_check = self
            .call_worker(
                "verify_relayer_details",
                json!({
                    "relayerBaseUrl": self.config.relayer_base_url,
                    "chainId": self.config.chain_id,
                    "expectedEntrypoint": self.manifest.entrypoint,
                    "expectedPoolVault": self.manifest.pool_vault,
                    "expectedRelay": self.manifest.privacy_pool_relay,
                    "expectedRelayerAddress": self.manifest.relayer_signer_eoa,
                    "opId": req.op_id,
                }),
            )
            .await?;
        if relayer_check["processorValid"] != Value::Bool(true) {
            self.state.relayer_processor_verified = false;
            return Err(Failure::new(
                Code::Rejected,
                "Relayer /v1/details contracts or processor do not match the frozen chain manifest.",
                "pp relayer processor_mismatch",
            ));
        }
        self.state.relayer_processor_verified = true;

        // 4. Bulk ASP sync + local Poseidon LeanIMT reconstruction vs `ASPRegistry.latestASPRoot()`.
        let tracked_labels: Vec<String> = self
            .state
            .notes
            .iter()
            .filter(|n| n.status == PrivacyPoolsNoteStatus::AspScreeningPending)
            .map(|n| n.label.clone())
            .collect();
        let asp_sync = self
            .call_worker(
                "sync_bulk_asp",
                json!({
                    "aspBaseUrl": self.config.asp_base_url,
                    "rpcUrl": self.config.rpc_url,
                    "chainId": self.config.chain_id,
                    "entrypoint": self.manifest.entrypoint,
                    "aspRegistry": self.manifest.asp_registry,
                    "trackedLabels": tracked_labels,
                    "opId": req.op_id,
                }),
            )
            .await?;
        if asp_sync["rootMatchesOnChain"] != Value::Bool(true) {
            return Err(Failure::new(
                Code::Rejected,
                "ASP association-set leaves failed Poseidon LeanIMT verification against on-chain ASPRegistry.latestASPRoot().",
                "pp asp root_mismatch",
            ));
        }

        let on_chain_asp_root = asp_sync["onChainRoot"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let approved_set: BTreeSet<String> = asp_sync["approvedLabels"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        for note in &mut self.state.notes {
            if note.status == PrivacyPoolsNoteStatus::AspScreeningPending
                && approved_set.contains(&note.label)
            {
                note.status = PrivacyPoolsNoteStatus::AspApprovedSpendable;
            }
        }

        self.state.last_synced_block = synced_block;
        self.state.last_verified_asp_root = on_chain_asp_root.clone();
        self.vault_store.save(&self.state)?;

        Ok(CapabilitiesSyncResponse {
            chain_id: self.config.chain_id,
            synced_block,
            on_chain_asp_root,
            asp_root_verified_on_chain: true,
            bulk_sync_only: true,
            supported_routes: self.manifest.asset_routes.clone(),
        })
    }

    async fn prepare(
        &mut self,
        req: &PrepareOperationRequest,
    ) -> Result<PreparedOperationPlan, Failure> {
        if req.chain_id != self.config.chain_id {
            return Err(Failure::invalid_request(
                "Chain ID mismatch in Privacy Pools prepare request.",
                "pp prepare chain",
            ));
        }
        // Mandatory ordering: pre-warm artifacts & sync state BEFORE requesting any short-lived quote!
        if !req.artifacts_prewarmed || !req.state_synced {
            return Err(Failure::new(
                Code::Rejected,
                "Artifacts must be pre-warmed and pool/ASP state synced before requesting a quote.",
                "pp prepare prewarm_required",
            ));
        }
        if !self.state.verifier_codehash_verified || self.state.last_verified_asp_root.is_empty() {
            return Err(Failure::new(
                Code::Rejected,
                "Run capabilities_and_sync to verify on-chain verifier codehash and ASP root before preparing.",
                "pp prepare sync_required",
            ));
        }

        let (asset_route, pool_asset_addr, decimals) =
            self.resolve_asset_route(&req.asset_symbol)?;
        let amount_raw = parse_decimal_units(&req.amount_decimal, decimals)?;
        if amount_raw == 0 {
            return Err(Failure::invalid_request(
                "Operation amount must be greater than zero.",
                "pp prepare amount",
            ));
        }

        let mut selected_commitments = Vec::new();
        let mut selected_nullifiers = Vec::new();
        let mut pending_deposit_note = None;
        let mut quoted_fee_raw = "0".to_owned();
        let mut quoted_fee_u128 = 0u128;
        let processor_address;
        let privacy_impact_summary;

        match req.kind {
            PrivacyPoolsOpKind::Deposit => {
                processor_address = self.manifest.entrypoint.to_owned();
                let label = random_note_label_decimal()?;
                let salt_hex = random_bn254_scalar_hex()?;
                let derived = self
                    .call_worker(
                        "compute_note_commitment",
                        json!({
                            "tokenId": pool_asset_addr,
                            "valueRaw": amount_raw.to_string(),
                            "label": label,
                            "saltHex": salt_hex,
                        }),
                    )
                    .await?;
                let commitment = derived["commitment"]
                    .as_str()
                    .ok_or_else(|| Failure::internal("pp deposit commitment"))?
                    .to_owned();
                let nullifier = derived["nullifier"]
                    .as_str()
                    .ok_or_else(|| Failure::internal("pp deposit nullifier"))?
                    .to_owned();
                pending_deposit_note = Some(PrivacyPoolsNoteRecord {
                    commitment,
                    nullifier,
                    label,
                    asset_symbol: req.asset_symbol.to_ascii_uppercase(),
                    pool_asset_address: pool_asset_addr,
                    amount_raw,
                    status: PrivacyPoolsNoteStatus::AspScreeningPending,
                    deposit_tx_hash: None,
                    created_at_unix: self.now_unix(),
                });
                privacy_impact_summary = "Shielding enters ASP Screening Pending until bulk ASP approval; funds are not spendable privately until approved.".to_owned();
            }
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => {
                if !self.state.relayer_processor_verified {
                    return Err(Failure::new(
                        Code::Rejected,
                        "Relayer processor must be verified via /v1/details before preparing relayed ops.",
                        "pp relayer unverified",
                    ));
                }
                // Check ASP-approved vs pending balance before quoting.
                let mut total_approved = 0u128;
                let mut saw_pending = false;
                for note in &self.state.notes {
                    if !note.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol) {
                        continue;
                    }
                    match note.status {
                        PrivacyPoolsNoteStatus::AspApprovedSpendable => {
                            total_approved = total_approved.saturating_add(note.amount_raw);
                        }
                        PrivacyPoolsNoteStatus::AspScreeningPending => {
                            saw_pending = true;
                        }
                        _ => {}
                    }
                }
                if total_approved < amount_raw {
                    if saw_pending {
                        return Err(Failure::new(
                            Code::Rejected,
                            "Deposit is still in ASP Screening Pending and cannot be spent yet; wait for ASP approval or initiate an explicit public Ragequit.",
                            "pp note asp_pending",
                        ));
                    }
                    return Err(Failure::new(
                        Code::Rejected,
                        "Insufficient ASP-approved shielded balance for this operation.",
                        "pp insufficient_balance",
                    ));
                }

                // Request fresh short-lived quote strictly over `pp_relayer` (NEVER silently fallback on outage!).
                let quote_url = format!(
                    "{}/v1/quote",
                    self.config.relayer_base_url.trim_end_matches('/')
                );
                let quote_body = json!({
                    "chainId": req.chain_id,
                    "kind": req.kind,
                    "asset": pool_asset_addr,
                    "amount": amount_raw.to_string(),
                    "recipient": req.recipient,
                });
                let quote_resp = self
                    .broker
                    .execute(&BrokerHttpRequest {
                        role: BrokerRole::PpRelayer,
                        op_id: req.op_id.clone(),
                        method: "POST".to_owned(),
                        url: quote_url,
                        headers: BTreeMap::from([(
                            "content-type".to_owned(),
                            "application/json".to_owned(),
                        )]),
                        body_base64: Some(base64_encode(quote_body.to_string().as_bytes())),
                    })
                    .await
                    .map_err(|err| match err.code {
                        Code::Network => Failure::new(
                            Code::Network,
                            "Relayer is unavailable; failing closed with zero silent fallback to self-relay or public Ragequit.",
                            "pp relayer unavailable",
                        ),
                        _ => err,
                    })?;
                let quote_bytes = base64_decode(&quote_resp.body_base64)
                    .ok_or_else(|| Failure::internal("pp quote decode"))?;
                let quote_json: Value = serde_json::from_slice(&quote_bytes)
                    .map_err(|_| Failure::network("pp quote json"))?;
                quoted_fee_raw = quote_json["feeRaw"].as_str().unwrap_or("21000").to_owned();
                quoted_fee_u128 = quoted_fee_raw.parse::<u128>().map_err(|_| {
                    Failure::new(
                        Code::Rejected,
                        "Relayer quote returned an invalid fee amount.",
                        "pp quote invalid_fee",
                    )
                })?;
                processor_address = quote_json["processor"]
                    .as_str()
                    .unwrap_or(self.manifest.privacy_pool_relay)
                    .to_owned();
                if !processor_address.eq_ignore_ascii_case(self.manifest.privacy_pool_relay) {
                    return Err(Failure::new(
                        Code::Rejected,
                        "Relayer quote returned an unexpected processor address.",
                        "pp relayer processor_mismatch",
                    ));
                }

                // Select strictly ASP-approved notes covering `amount_raw + quoted_fee_u128`
                // so change notes never over-credit the relay fee!
                let total_required = amount_raw.checked_add(quoted_fee_u128).ok_or_else(|| {
                    Failure::invalid_request("Amount plus relayer fee overflow.", "pp prepare fee")
                })?;
                let mut selected_sum = 0u128;
                for note in &self.state.notes {
                    if note.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol)
                        && note.status == PrivacyPoolsNoteStatus::AspApprovedSpendable
                    {
                        selected_commitments.push(note.commitment.clone());
                        selected_nullifiers.push(note.nullifier.clone());
                        selected_sum = selected_sum.saturating_add(note.amount_raw);
                        if selected_sum >= total_required {
                            break;
                        }
                    }
                }
                if selected_sum < total_required {
                    return Err(Failure::new(
                        Code::Rejected,
                        "Insufficient ASP-approved shielded balance to cover amount plus relayer fee.",
                        "pp insufficient_balance",
                    ));
                }
                privacy_impact_summary = match req.kind {
                    PrivacyPoolsOpKind::PrivateTransfer => {
                        "Private shielded transfer routed through isolated Tor relayer; no public EOA broadcast."
                            .to_owned()
                    }
                    PrivacyPoolsOpKind::RelayedWithdraw => {
                        "Relayed withdrawal to destination address via isolated Tor relayer; amount & timing depend on pool anonymity set."
                            .to_owned()
                    }
                    _ => unreachable!(),
                };
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                // Explicit user-initiated public exit: allowed for both pending and approved notes
                // owned by this account, with unambiguous privacy-loss warning.
                let note = self
                    .state
                    .notes
                    .iter()
                    .find(|n| {
                        n.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol)
                            && matches!(
                                n.status,
                                PrivacyPoolsNoteStatus::AspScreeningPending
                                    | PrivacyPoolsNoteStatus::AspApprovedSpendable
                            )
                            && n.amount_raw >= amount_raw
                    })
                    .ok_or_else(|| {
                        Failure::new(
                            Code::Rejected,
                            "No eligible unspent note available for Ragequit public exit.",
                            "pp ragequit no_note",
                        )
                    })?;
                selected_commitments.push(note.commitment.clone());
                selected_nullifiers.push(note.nullifier.clone());
                processor_address = self.manifest.pool_vault.to_owned();
                privacy_impact_summary = "PUBLIC EXIT WARNING: Ragequit publicly links this withdrawal directly to your original deposit address on-chain. Proceed only if you explicitly choose public recovery.".to_owned();
            }
        }

        let quote_expires_at_unix = self.now_unix() + self.config.quote_ttl_seconds.max(1);
        let plan_sha256 = Self::compute_plan_sha256(
            req,
            &processor_address,
            &self.state.last_verified_asp_root,
            &quoted_fee_raw,
            quote_expires_at_unix,
            &selected_nullifiers,
        );

        let plan = PreparedOperationPlan {
            op_id: req.op_id.clone(),
            chain_id: req.chain_id,
            kind: req.kind.clone(),
            processor_address,
            asset_route,
            quoted_fee_raw,
            quote_expires_at_unix,
            privacy_impact_summary,
            plan_sha256,
        };

        self.prepared_ops.insert(
            req.op_id.clone(),
            PendingPreparedContext {
                plan: plan.clone(),
                asp_root_at_prepare: self.state.last_verified_asp_root.clone(),
                amount_raw,
                quoted_fee_raw: quoted_fee_u128,
                selected_note_commitments: selected_commitments,
                selected_input_nullifiers: selected_nullifiers,
                pending_deposit_note,
                signed_raw_tx_hex: None,
            },
        );

        Ok(plan)
    }

    async fn authorize(
        &mut self,
        plan: &PreparedOperationPlan,
        authorization: &HostAuthorization,
    ) -> Result<AuthorizedOperation, Failure> {
        if authorization.custody_model
            != CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys
        {
            return Err(Failure::new(
                Code::Rejected,
                "Unsupported Privacy Pools custody authorization model.",
                "pp auth model",
            ));
        }
        if !authorization.owner_authenticated {
            return Err(Failure::new(
                Code::Rejected,
                "Owner device authentication is required for every Privacy Pools operation.",
                "pp auth owner_required",
            ));
        }
        if authorization.op_id != plan.op_id
            || authorization.approved_plan_sha256 != plan.plan_sha256
        {
            return Err(Failure::new(
                Code::Rejected,
                "Host authorization does not match the prepared operation plan SHA-256.",
                "pp auth plan_mismatch",
            ));
        }
        if self.state.consumed_plan_hashes.contains(&plan.plan_sha256) {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared operation plan has already been consumed (replay blocked).",
                "pp plan replay",
            ));
        }
        if self.now_unix() >= plan.quote_expires_at_unix {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared quote expired before authorization; refresh quote safely.",
                "pp quote expired",
            ));
        }

        Ok(AuthorizedOperation {
            plan: plan.clone(),
            authorization: authorization.clone(),
        })
    }

    async fn prove_and_submit(
        &mut self,
        auth: &AuthorizedOperation,
    ) -> Result<SubmittedOperation, Failure> {
        if !auth.authorization.owner_authenticated
            || auth.authorization.approved_plan_sha256 != auth.plan.plan_sha256
        {
            return Err(Failure::new(
                Code::Rejected,
                "Invalid or unauthenticated operation authorization.",
                "pp submit unauthorized",
            ));
        }
        if self
            .state
            .consumed_plan_hashes
            .contains(&auth.plan.plan_sha256)
        {
            return Err(Failure::new(
                Code::Rejected,
                "Operation plan was already submitted (single-use plan guard).",
                "pp plan replay",
            ));
        }
        let ctx = self
            .prepared_ops
            .get(&auth.plan.op_id)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::Rejected,
                    "No prepared context found for this operation ID.",
                    "pp submit unprepared",
                )
            })?;
        if ctx.plan.plan_sha256 != auth.plan.plan_sha256 {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared context SHA-256 mismatch.",
                "pp submit plan_mismatch",
            ));
        }

        // 1. Check quote expiry BEFORE proving.
        if self.now_unix() >= auth.plan.quote_expires_at_unix {
            return Err(Failure::new(
                Code::Rejected,
                "Quote expired before proving; refresh quote while preserving intent.",
                "pp quote expired_during_proving",
            ));
        }

        // 2. Re-verify on-chain ASP root immediately before proving/submitting relayed spends!
        if matches!(
            auth.plan.kind,
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw
        ) {
            let live_asp = self
                .call_worker(
                    "sync_bulk_asp",
                    json!({
                        "aspBaseUrl": self.config.asp_base_url,
                        "rpcUrl": self.config.rpc_url,
                        "chainId": self.config.chain_id,
                        "entrypoint": self.manifest.entrypoint,
                        "aspRegistry": self.manifest.asp_registry,
                        "trackedLabels": [],
                        "opId": auth.plan.op_id,
                    }),
                )
                .await?;
            let current_root = live_asp["onChainRoot"].as_str().unwrap_or("");
            if live_asp["rootMatchesOnChain"] != Value::Bool(true)
                || current_root != ctx.asp_root_at_prepare
            {
                return Err(Failure::new(
                    Code::Rejected,
                    "On-chain ASP root changed mid-preparation; re-sync and re-prepare before submitting.",
                    "pp asp root_changed_mid_prep",
                ));
            }
        }

        // 3. Re-check quote expiry AFTER proving / pre-broadcast window (catches slow-proving expiry!).
        if self.now_unix() >= auth.plan.quote_expires_at_unix {
            return Err(Failure::new(
                Code::Rejected,
                "Quote expired during proving; aborting submission without broadcast so quote can be refreshed.",
                "pp quote expired_during_proving",
            ));
        }

        // 3b. For live non-loopback Deposit/Ragequit, fail closed BEFORE marking notes InFlight
        // or consuming the plan hash if host did not attach signed raw transaction bytes.
        let raw_tx_to_broadcast: Option<String> = match auth.plan.kind {
            PrivacyPoolsOpKind::Deposit | PrivacyPoolsOpKind::RagequitPublicExit => {
                if let Some(ref signed_hex) = ctx.signed_raw_tx_hex {
                    Some(signed_hex.clone())
                } else if self.broker.policy().allow_loopback_http_for_tests {
                    Some(format!("0x{}", auth.plan.plan_sha256))
                } else {
                    return Err(Failure::new(
                        Code::Rejected,
                        "Live Deposit or Ragequit submission requires signed raw transaction bytes attached via attach_signed_raw_tx().",
                        "pp submit missing_signed_tx",
                    ));
                }
            }
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => None,
        };

        // 3c. Pre-compute any shielded change note BEFORE network submission so a relayer
        // timeout or crash during submission can never lose the change note after on-chain confirmation.
        let mut pending_output_note: Option<PrivacyPoolsNoteRecord> = match auth.plan.kind {
            PrivacyPoolsOpKind::Deposit => ctx.pending_deposit_note.clone(),
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => {
                let selected_sum: u128 = self
                    .state
                    .notes
                    .iter()
                    .filter(|n| ctx.selected_note_commitments.contains(&n.commitment))
                    .map(|n| n.amount_raw)
                    .sum();
                let total_debit = ctx.amount_raw.saturating_add(ctx.quoted_fee_raw);
                if selected_sum > total_debit {
                    let change_raw = selected_sum - total_debit;
                    let (_, pool_asset_addr, _) =
                        self.resolve_asset_route(&auth.plan.asset_route_symbol())?;
                    let label = random_note_label_decimal()?;
                    let salt_hex = random_bn254_scalar_hex()?;
                    let derived = self
                        .call_worker(
                            "compute_note_commitment",
                            json!({
                                "tokenId": pool_asset_addr,
                                "valueRaw": change_raw.to_string(),
                                "label": label,
                                "saltHex": salt_hex,
                            }),
                        )
                        .await?;
                    let commitment = derived["commitment"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| Failure::internal("pp change commitment"))?
                        .to_owned();
                    let nullifier = derived["nullifier"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| Failure::internal("pp change nullifier"))?
                        .to_owned();
                    Some(PrivacyPoolsNoteRecord {
                        commitment,
                        nullifier,
                        label,
                        asset_symbol: auth.plan.asset_route_symbol(),
                        pool_asset_address: pool_asset_addr,
                        amount_raw: change_raw,
                        status: PrivacyPoolsNoteStatus::AspApprovedSpendable,
                        deposit_tx_hash: None,
                        created_at_unix: self.now_unix(),
                    })
                } else {
                    None
                }
            }
            PrivacyPoolsOpKind::RagequitPublicExit => None,
        };

        // 4. Persist encrypted `CSW2` recovery row BEFORE submission (crash & relayer-timeout safety!).
        let row_key = self.vault_store.recovery_row_key(&auth.plan.op_id);
        let output_commitments = pending_output_note
            .as_ref()
            .map(|n| vec![n.commitment.clone()])
            .unwrap_or_default();
        let mut pre_flight_note_statuses = BTreeMap::new();
        for note in &self.state.notes {
            if ctx.selected_note_commitments.contains(&note.commitment) {
                pre_flight_note_statuses.insert(note.nullifier.clone(), note.status);
            }
        }
        let recovery_row = PrivacyPoolsRecoveryRow {
            op_id: auth.plan.op_id.clone(),
            kind: auth.plan.kind.clone(),
            chain_id: auth.plan.chain_id,
            processor_address: auth.plan.processor_address.clone(),
            plan_sha256: auth.plan.plan_sha256.clone(),
            asp_root: ctx.asp_root_at_prepare.clone(),
            input_nullifiers: ctx.selected_input_nullifiers.clone(),
            output_commitments,
            status: "in_flight".to_owned(),
            tx_hash: None,
            created_at_unix: self.now_unix(),
            pre_flight_note_statuses,
            pending_output_note: pending_output_note.clone(),
        };
        self.state
            .recovery_rows
            .insert(row_key.clone(), recovery_row);
        self.state
            .consumed_plan_hashes
            .insert(auth.plan.plan_sha256.clone());
        for note in &mut self.state.notes {
            if ctx.selected_note_commitments.contains(&note.commitment) {
                note.status = PrivacyPoolsNoteStatus::InFlight;
            }
        }
        self.vault_store.save(&self.state)?;

        // 5. Submit strictly through `PrivacyPoolsBroker` (ZERO silent fallback to self-relay or Ragequit!).
        let submit_result: Result<String, Failure> = match auth.plan.kind {
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => {
                let relay_url = format!(
                    "{}/v1/relay",
                    self.config.relayer_base_url.trim_end_matches('/')
                );
                let relay_payload = json!({
                    "opId": auth.plan.op_id,
                    "chainId": auth.plan.chain_id,
                    "kind": auth.plan.kind,
                    "processor": auth.plan.processor_address,
                    "aspRoot": ctx.asp_root_at_prepare,
                    "nullifiers": ctx.selected_input_nullifiers,
                    "planSha256": auth.plan.plan_sha256,
                });
                let resp = self
                    .broker
                    .execute(&BrokerHttpRequest {
                        role: BrokerRole::PpRelayer,
                        op_id: auth.plan.op_id.clone(),
                        method: "POST".to_owned(),
                        url: relay_url,
                        headers: BTreeMap::from([(
                            "content-type".to_owned(),
                            "application/json".to_owned(),
                        )]),
                        body_base64: Some(base64_encode(relay_payload.to_string().as_bytes())),
                    })
                    .await
                    .map_err(|_| {
                        Failure::new(
                            Code::Network,
                            "Relayer submission timed out or failed; recovery row is persisted in CSW2 — run reconcile() against PoolVault.spentNullifiers before retrying (no silent self-relay or Ragequit fallback).",
                            "pp relayer submit_ambiguous",
                        )
                    })?;
                let body_bytes = base64_decode(&resp.body_base64)
                    .ok_or_else(|| Failure::internal("pp relay resp decode"))?;
                let body_json: Value = serde_json::from_slice(&body_bytes)
                    .map_err(|_| Failure::network("pp relay resp json"))?;
                parse_nonzero_tx_hash(body_json["txHash"].as_str(), "pp relay tx_hash")
            }
            PrivacyPoolsOpKind::Deposit | PrivacyPoolsOpKind::RagequitPublicExit => {
                let raw_param = raw_tx_to_broadcast.expect("validated raw tx");
                let rpc_payload = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "eth_sendRawTransaction",
                    "params": [raw_param],
                });
                let resp = self
                    .broker
                    .execute(&BrokerHttpRequest {
                        role: BrokerRole::PpRpc,
                        op_id: auth.plan.op_id.clone(),
                        method: "POST".to_owned(),
                        url: self.config.rpc_url.clone(),
                        headers: BTreeMap::from([(
                            "content-type".to_owned(),
                            "application/json".to_owned(),
                        )]),
                        body_base64: Some(base64_encode(rpc_payload.to_string().as_bytes())),
                    })
                    .await?;
                let body_bytes = base64_decode(&resp.body_base64)
                    .ok_or_else(|| Failure::internal("pp rpc tx decode"))?;
                let body_json: Value = serde_json::from_slice(&body_bytes)
                    .map_err(|_| Failure::network("pp rpc tx json"))?;
                if body_json.get("error").is_some_and(|e| !e.is_null()) {
                    return Err(Failure::network("pp rpc broadcast error"));
                }
                parse_nonzero_tx_hash(body_json["result"].as_str(), "pp rpc tx_hash")
            }
        };

        let tx_hash = submit_result?;

        // 6. Update durable `CSW2` state cleanly after confirmed submission!
        if let Some(row) = self.state.recovery_rows.get_mut(&row_key) {
            row.status = match auth.plan.kind {
                PrivacyPoolsOpKind::Deposit => "deposit_asp_screening_pending".to_owned(),
                PrivacyPoolsOpKind::RagequitPublicExit => "ragequit_submitted".to_owned(),
                _ => "submitted".to_owned(),
            };
            row.tx_hash = Some(tx_hash.clone());
            row.pending_output_note = None;
        }

        match auth.plan.kind {
            PrivacyPoolsOpKind::Deposit => {
                if let Some(mut note) = pending_output_note.take() {
                    note.deposit_tx_hash = Some(tx_hash.clone());
                    note.status = PrivacyPoolsNoteStatus::AspScreeningPending;
                    if !self
                        .state
                        .notes
                        .iter()
                        .any(|n| n.commitment == note.commitment)
                    {
                        self.state.notes.push(note);
                    }
                }
            }
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => {
                for note in &mut self.state.notes {
                    if ctx.selected_note_commitments.contains(&note.commitment) {
                        note.status = PrivacyPoolsNoteStatus::Spent;
                    }
                }
                if let Some(mut change_note) = pending_output_note.take() {
                    change_note.deposit_tx_hash = Some(tx_hash.clone());
                    if !self
                        .state
                        .notes
                        .iter()
                        .any(|n| n.commitment == change_note.commitment)
                    {
                        self.state.notes.push(change_note);
                    }
                }
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
                for note in &mut self.state.notes {
                    if ctx.selected_note_commitments.contains(&note.commitment) {
                        note.status = PrivacyPoolsNoteStatus::RagequitExited;
                    }
                }
            }
        }
        self.vault_store.save(&self.state)?;
        self.prepared_ops.remove(&auth.plan.op_id);

        let status = match auth.plan.kind {
            PrivacyPoolsOpKind::Deposit => "asp_screening_pending".to_owned(),
            PrivacyPoolsOpKind::RagequitPublicExit => "ragequit_public_exit_submitted".to_owned(),
            _ => "submitted".to_owned(),
        };

        Ok(SubmittedOperation {
            op_id: auth.plan.op_id.clone(),
            tx_hash: Some(tx_hash),
            nullifiers: ctx.selected_input_nullifiers,
            persisted_recovery_row: true,
            status,
        })
    }

    async fn reconcile(&mut self, op_id: &str) -> Result<ReconciliationState, Failure> {
        // Reload from encrypted `CSW2` store first so reconciliation survives crashes & cold restarts!
        if let Some(disk_state) = self.vault_store.load()? {
            self.state = disk_state;
        }
        let row_key = self.vault_store.recovery_row_key(op_id);
        let row = self
            .state
            .recovery_rows
            .get(&row_key)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::Rejected,
                    "No persisted CSW2 recovery row found for this operation ID.",
                    "pp reconcile missing_row",
                )
            })?;

        if row.input_nullifiers.is_empty() {
            return Ok(ReconciliationState {
                op_id: op_id.to_owned(),
                on_chain_nullifier_spent: false,
                safe_to_retry: row.status == "in_flight",
                status: row.status,
            });
        }

        // Auto-respawn worker if it crashed prior to reconciliation!
        if self.worker.is_none() {
            self.respawn_worker()?;
        }

        let check = self
            .call_worker(
                "check_nullifiers_spent",
                json!({
                    "rpcUrl": self.config.rpc_url,
                    "poolVault": self.manifest.pool_vault,
                    "nullifiers": row.input_nullifiers,
                    "opId": format!("reconcile-{op_id}"),
                }),
            )
            .await?;
        let any_spent = check["anySpent"] == Value::Bool(true);

        if any_spent {
            let recovered_output = self
                .state
                .recovery_rows
                .get_mut(&row_key)
                .and_then(|entry| {
                    entry.status = "confirmed_on_chain".to_owned();
                    entry.pending_output_note.take()
                });
            let target_status = if row.kind == PrivacyPoolsOpKind::RagequitPublicExit {
                PrivacyPoolsNoteStatus::RagequitExited
            } else {
                PrivacyPoolsNoteStatus::Spent
            };
            for note in &mut self.state.notes {
                if row.input_nullifiers.contains(&note.nullifier) {
                    note.status = target_status;
                }
            }
            // Recover any pre-computed shielded change note if the worker crashed or relayer
            // timed out before returning `txHash` while the spend landed on-chain.
            if let Some(mut out_note) = recovered_output
                && !self
                    .state
                    .notes
                    .iter()
                    .any(|n| n.commitment == out_note.commitment)
            {
                if out_note.deposit_tx_hash.is_none() {
                    out_note.deposit_tx_hash = row.tx_hash.clone();
                }
                self.state.notes.push(out_note);
            }
            self.vault_store.save(&self.state)?;
            Ok(ReconciliationState {
                op_id: op_id.to_owned(),
                on_chain_nullifier_spent: true,
                safe_to_retry: false,
                status: "confirmed_on_chain".to_owned(),
            })
        } else {
            if let Some(entry) = self.state.recovery_rows.get_mut(&row_key) {
                entry.status = "not_spent_on_chain".to_owned();
            }
            // Restore InFlight input notes to their exact pre-flight status so `safe_to_retry: true`
            // genuinely unlocks the user's shielded balance!
            let fallback_status = if row.kind == PrivacyPoolsOpKind::RagequitPublicExit {
                PrivacyPoolsNoteStatus::AspScreeningPending
            } else {
                PrivacyPoolsNoteStatus::AspApprovedSpendable
            };
            for note in &mut self.state.notes {
                if row.input_nullifiers.contains(&note.nullifier)
                    && note.status == PrivacyPoolsNoteStatus::InFlight
                {
                    note.status = row
                        .pre_flight_note_statuses
                        .get(&note.nullifier)
                        .copied()
                        .unwrap_or(fallback_status);
                }
            }
            self.vault_store.save(&self.state)?;
            Ok(ReconciliationState {
                op_id: op_id.to_owned(),
                on_chain_nullifier_spent: false,
                safe_to_retry: true,
                status: "not_spent_on_chain".to_owned(),
            })
        }
    }

    async fn export_and_restore(
        &mut self,
        req: &VaultBackupRequest,
    ) -> Result<VaultBackupResult, Failure> {
        match req.mode.as_str() {
            "export" => {
                let blob = self.vault_store.export_encrypted_blob(&self.state)?;
                Ok(VaultBackupResult {
                    restored_note_count: self.state.notes.len(),
                    encrypted_csw2_blob_base64: Some(base64_encode(&blob)),
                })
            }
            "restore" => {
                let b64 = req.encrypted_csw2_blob_base64.as_deref().ok_or_else(|| {
                    Failure::invalid_request(
                        "Missing encrypted CSW2 blob for restore.",
                        "pp restore missing_blob",
                    )
                })?;
                let raw = base64_decode(b64)
                    .ok_or_else(|| Failure::state_unreadable("pp restore invalid_base64"))?;
                let restored = self.vault_store.restore_encrypted_blob(&raw)?;
                self.state = restored;
                Ok(VaultBackupResult {
                    restored_note_count: self.state.notes.len(),
                    encrypted_csw2_blob_base64: None,
                })
            }
            _ => Err(Failure::invalid_request(
                "Vault backup mode must be 'export' or 'restore'.",
                "pp backup mode",
            )),
        }
    }
}

trait PlanAssetSymbol {
    fn asset_route_symbol(&self) -> String;
}

impl PlanAssetSymbol for PreparedOperationPlan {
    fn asset_route_symbol(&self) -> String {
        match &self.asset_route {
            AssetRoute::DirectPoolAsset { symbol, .. } => symbol.clone(),
            AssetRoute::YieldShareWrapped {
                external_symbol, ..
            } => external_symbol.clone(),
        }
    }
}

fn parse_nonzero_tx_hash(raw: Option<&str>, place: &'static str) -> Result<String, Failure> {
    let s = raw.map(str::trim).ok_or_else(|| {
        Failure::new(
            Code::Network,
            "Submission endpoint returned no transaction hash; reconcile against on-chain nullifiers before retrying.",
            place,
        )
    })?;
    let hex_body = s.strip_prefix("0x").ok_or_else(|| {
        Failure::new(
            Code::Network,
            "Submission endpoint returned a malformed transaction hash.",
            place,
        )
    })?;
    if hex_body.len() != 64
        || !hex_body.bytes().all(|b| b.is_ascii_hexdigit())
        || hex_body.bytes().all(|b| b == b'0')
    {
        return Err(Failure::new(
            Code::Network,
            "Submission endpoint returned an invalid or all-zero transaction hash.",
            place,
        ));
    }
    Ok(s.to_owned())
}

fn parse_decimal_units(raw: &str, decimals: u8) -> Result<u128, Failure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return Err(Failure::invalid_request(
            "Amount must be a non-negative decimal string.",
            "pp amount",
        ));
    }
    let (whole_str, frac_str) = match trimmed.split_once('.') {
        Some((w, f)) => (w, f),
        None => (trimmed, ""),
    };
    if frac_str.len() > usize::from(decimals)
        || !whole_str.bytes().all(|b| b.is_ascii_digit())
        || !frac_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Failure::invalid_request(
            "Invalid decimal amount precision.",
            "pp amount",
        ));
    }
    let whole: u128 = if whole_str.is_empty() {
        0
    } else {
        whole_str
            .parse()
            .map_err(|_| Failure::invalid_request("Amount overflow.", "pp amount"))?
    };
    let scale = 10u128
        .checked_pow(u32::from(decimals))
        .ok_or_else(|| Failure::internal("pp decimals"))?;
    let mut frac_scaled = 0u128;
    if !frac_str.is_empty() {
        let frac: u128 = frac_str
            .parse()
            .map_err(|_| Failure::invalid_request("Amount fraction overflow.", "pp amount"))?;
        let frac_pow = 10u128
            .checked_pow(u32::from(decimals) - frac_str.len() as u32)
            .ok_or_else(|| Failure::internal("pp decimals"))?;
        frac_scaled = frac
            .checked_mul(frac_pow)
            .ok_or_else(|| Failure::invalid_request("Amount overflow.", "pp amount"))?;
    }
    whole
        .checked_mul(scale)
        .and_then(|v| v.checked_add(frac_scaled))
        .ok_or_else(|| Failure::invalid_request("Amount overflow.", "pp amount"))
}
