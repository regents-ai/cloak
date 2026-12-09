//! Privacy Pools v2 Phase 1 host coordinator: encrypted `CSW2` vault & crash-safe
//! recovery store + full [`PrivacyPoolsBackend`] lifecycle over the sandboxed worker,
//! read-only [`VerifiedArtifactCache`], and role-scoped [`PrivacyPoolsBroker`].

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    phase3_swap_ai::parse_decimal_to_units,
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
    state::csw2,
};

// MARK: - Durable Encrypted CSW2 Vault & Recovery State

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyPoolsNoteStatus {
    AspScreeningPending,
    AspApprovedSpendable,
    InFlight,
    Spent,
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
    #[serde(default)]
    pub pre_flight_note_statuses: BTreeMap<String, PrivacyPoolsNoteStatus>,
    #[serde(default)]
    pub pending_output_note: Option<PrivacyPoolsNoteRecord>,
    #[serde(default)]
    pub tx_nonce: Option<u64>,
    #[serde(default)]
    pub fee_commitment_expires_at_unix: Option<i64>,
    #[serde(default)]
    pub signer_address: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsVaultState {
    pub chain_id: u64,
    pub last_synced_block: u64,
    pub last_verified_asp_root: String,
    pub verifier_codehash_verified: bool,
    pub relayer_processor_verified: bool,
    #[serde(default)]
    pub keystore_registered: bool,
    pub notes: Vec<PrivacyPoolsNoteRecord>,
    pub recovery_rows: BTreeMap<String, PrivacyPoolsRecoveryRow>,
    pub consumed_plan_hashes: BTreeSet<String>,
    #[serde(default)]
    pub note_secrets: BTreeMap<String, String>,
    #[serde(default)]
    pub note_created_blocks: BTreeMap<String, u64>,
    #[serde(default)]
    pub note_created_timestamps: BTreeMap<String, u64>,
    #[serde(default)]
    pub note_label_hashes: BTreeMap<String, String>,
    #[serde(default)]
    pub last_asp_leaf_count: u64,
    #[serde(default)]
    pub last_note_scan_block: u64,
    #[serde(default)]
    pub viewing_public_key: String,
}

/// Owner-only (`0o700` dir, `0o600` file) encrypted `CSW2` AEAD+AAD vault store.
pub struct PrivacyPoolsVaultStore {
    path: PathBuf,
    aad: Vec<u8>,
    enc_key: Zeroizing<[u8; 32]>,
    mac_key: Zeroizing<[u8; 32]>,
}

impl PrivacyPoolsVaultStore {
    pub fn new(
        directory: &Path,
        chain_id: u64,
        vault_secret_key: &[u8; 32],
    ) -> Result<Self, Failure> {
        csw2::prepare_owner_dir(directory, "pp vault dir")?;
        let enc_key = csw2::derive_hmac_domain_key(vault_secret_key, b"cloak-ppv2-vault-enc-v1");
        let mac_key = csw2::derive_hmac_domain_key(vault_secret_key, b"cloak-ppv2-vault-mac-v1");
        let file_tag = csw2::hmac_tag(&mac_key, b"cloak-ppv2-file-v1", &chain_id.to_be_bytes());
        Ok(Self {
            path: directory.join(format!("pp-{file_tag}.state2")),
            aad: format!("cloak-ppv2-csw2:{chain_id}:{file_tag}").into_bytes(),
            enc_key,
            mac_key,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn recovery_row_key(&self, op_id: &str) -> String {
        csw2::hmac_tag(&self.mac_key, b"cloak-ppv2-recovery-row-v1", op_id.as_bytes())
    }

    pub fn load(&self) -> Result<Option<PrivacyPoolsVaultState>, Failure> {
        csw2::load_optional(&self.path, &self.enc_key, &self.aad, "pp vault")
    }

    pub fn save(&self, state: &PrivacyPoolsVaultState) -> Result<(), Failure> {
        let sealed = csw2::encrypt(&self.enc_key, &self.aad, state, "pp vault")?;
        csw2::write_atomic(&self.path, &sealed, "pp vault")
    }

    pub fn export_encrypted_blob(
        &self,
        state: &PrivacyPoolsVaultState,
    ) -> Result<Vec<u8>, Failure> {
        csw2::encrypt(&self.enc_key, &self.aad, state, "pp vault")
    }

    pub fn restore_encrypted_blob(&self, sealed: &[u8]) -> Result<PrivacyPoolsVaultState, Failure> {
        let decoded: PrivacyPoolsVaultState =
            csw2::decrypt(&self.enc_key, &self.aad, sealed, "pp vault")?;
        csw2::write_atomic(&self.path, sealed, "pp vault")?;
        Ok(decoded)
    }

    pub fn audit_storage(&self) -> (bool, String, bool) {
        csw2::audit_file(&self.path, Some("pp-"))
    }
}

fn random_bn254_scalar_hex() -> Result<String, Failure> {
    let mut bytes = [0u8; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Failure::internal("pp note salt rng"))?;
    bytes[0] &= 0x1f;
    Ok(format!("0x{}", hex::encode(bytes)))
}

fn random_note_label_decimal() -> Result<String, Failure> {
    let mut bytes = [0u8; 16];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Failure::internal("pp note label rng"))?;
    Ok(u128::from_be_bytes(bytes).max(1).to_string())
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

pub struct SandboxedPrivacyPoolsBackend {
    config: SandboxedBackendConfig,
    manifest: PrivacyPoolsChainManifest,
    worker: Option<SandboxedPrivacyPoolsWorker>,
    worker_idled: bool,
    worker_unlocked: bool,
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
            worker_unlocked: false,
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

    pub fn attach_signed_raw_tx(&mut self, op_id: &str, raw_tx_hex: String) -> Result<(), Failure> {
        let trimmed = raw_tx_hex.trim();
        let hex_body = trimmed.strip_prefix("0x").ok_or_else(|| {
            Failure::invalid_request("Signed raw transaction must be 0x-prefixed hex.", "pp raw_tx")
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
            Failure::rejected(
                "No prepared Privacy Pools operation found for signed raw transaction.",
                "pp submit unprepared",
            )
        })?;
        ctx.signed_raw_tx_hex = Some(trimmed.to_owned());
        Ok(())
    }

    pub fn simulate_worker_crash(&mut self) {
        self.worker = None;
        self.worker_idled = false;
        self.worker_unlocked = false;
    }

    /// Reaps the sandboxed Node.js worker intentionally to reclaim V8 + snarkjs RAM (~200–350 MB)
    /// while preserving `CSW2` vault state; the next proof operation lazily respawns it.
    pub fn evict_worker_for_idle(&mut self) -> bool {
        if self.worker.is_none() {
            return false;
        }
        self.worker = None;
        self.worker_idled = true;
        self.worker_unlocked = false;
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
        self.worker_unlocked = false;
        self.last_worker_activity = Some(std::time::Instant::now());
        Ok(())
    }

    pub fn is_worker_unlocked(&self) -> bool {
        self.worker.is_some() && self.worker_unlocked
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
        match &res {
            Ok(_) => {
                if op == "derive_account" {
                    self.worker_unlocked = true;
                } else if op == "lock_session" {
                    self.worker_unlocked = false;
                }
                self.last_worker_activity = Some(std::time::Instant::now());
            }
            Err(f) if f.place.starts_with("pp worker ") || f.place.starts_with("pp ipc") => {
                self.worker = None;
                self.worker_idled = false;
                self.worker_unlocked = false;
            }
            Err(_) => {
                self.last_worker_activity = Some(std::time::Instant::now());
            }
        }
        res
    }

    async fn sync_bulk_asp(
        &mut self,
        op_id: &str,
        tracked_labels: Vec<String>,
    ) -> Result<Value, Failure> {
        self.call_worker(
            "sync_bulk_asp",
            json!({
                "aspBaseUrl": self.config.asp_base_url,
                "rpcUrl": self.config.rpc_url,
                "chainId": self.config.chain_id,
                "entrypoint": self.manifest.entrypoint,
                "aspRegistry": self.manifest.asp_registry,
                "trackedLabels": tracked_labels,
                "opId": op_id,
            }),
        )
        .await
    }

    async fn derive_note(
        &mut self,
        asset_symbol: String,
        pool_asset_address: String,
        amount_raw: u128,
        status: PrivacyPoolsNoteStatus,
        commitment_place: &'static str,
        nullifier_place: &'static str,
    ) -> Result<PrivacyPoolsNoteRecord, Failure> {
        let label = random_note_label_decimal()?;
        let salt_hex = random_bn254_scalar_hex()?;
        let derived = self
            .call_worker(
                "compute_note_commitment",
                json!({
                    "tokenId": pool_asset_address,
                    "valueRaw": amount_raw.to_string(),
                    "label": label,
                    "saltHex": salt_hex,
                }),
            )
            .await?;
        let commitment = derived["commitment"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Failure::internal(commitment_place))?
            .to_owned();
        let nullifier = derived["nullifier"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Failure::internal(nullifier_place))?
            .to_owned();
        Ok(PrivacyPoolsNoteRecord {
            commitment,
            nullifier,
            label,
            asset_symbol,
            pool_asset_address,
            amount_raw,
            status,
            deposit_tx_hash: None,
            created_at_unix: self.now_unix(),
        })
    }

    async fn broker_post_json(
        &mut self,
        role: BrokerRole,
        op_id: &str,
        url: String,
        body: &Value,
        decode_place: &'static str,
        json_place: &'static str,
    ) -> Result<Value, Failure> {
        let resp = self
            .broker
            .execute(&BrokerHttpRequest {
                role,
                op_id: op_id.to_owned(),
                method: "POST".to_owned(),
                url,
                headers: BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]),
                body_base64: Some(base64_encode(body.to_string().as_bytes())),
            })
            .await?;
        let bytes =
            base64_decode(&resp.body_base64).ok_or_else(|| Failure::internal(decode_place))?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::network(json_place))
    }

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
        self.prewarmed_circuits.insert(circuit.to_owned(), files.clone());
        Ok(files)
    }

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

    pub fn balances_for_asset(&self, asset_symbol: &str) -> (u128, u128) {
        let (mut spendable, mut pending) = (0u128, 0u128);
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
                    return Ok((route.clone(), share_token_address.clone(), *external_decimals));
                }
                _ => {}
            }
        }
        Err(Failure::rejected(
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
        let mut h = Sha256::new();
        h.update(b"cloak.ppv2.plan.v1\x1f");
        h.update(req.op_id.as_bytes());
        h.update(b"\x1f");
        h.update(req.chain_id.to_be_bytes());
        h.update(b"\x1f");
        h.update(format!("{:?}", req.kind).as_bytes());
        h.update(b"\x1f");
        h.update(processor_address.to_ascii_lowercase().as_bytes());
        h.update(b"\x1f");
        h.update(req.asset_symbol.to_ascii_uppercase().as_bytes());
        h.update(b"\x1f");
        h.update(req.amount_decimal.as_bytes());
        h.update(b"\x1f");
        h.update(req.recipient.as_deref().unwrap_or("").as_bytes());
        h.update(b"\x1f");
        h.update(asp_root.as_bytes());
        h.update(b"\x1f");
        h.update(quoted_fee_raw.as_bytes());
        h.update(b"\x1f");
        h.update(quote_expires_at_unix.to_be_bytes());
        for nf in input_nullifiers {
            h.update(b"\x1f");
            h.update(nf.as_bytes());
        }
        hex::encode(h.finalize())
    }

    fn push_note_unique(&mut self, note: PrivacyPoolsNoteRecord) {
        if !self.state.notes.iter().any(|n| n.commitment == note.commitment) {
            self.state.notes.push(note);
        }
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
            return Err(Failure::rejected(
                "On-chain Privacy Pools verifier codehash does not match the pinned ceremony manifest.",
                "pp verifier codehash_mismatch",
            ));
        }
        self.state.verifier_codehash_verified = true;

        let finalized = self
            .call_worker(
                "broker_rpc_finalized_block",
                json!({ "rpcUrl": self.config.rpc_url, "opId": req.op_id }),
            )
            .await?;
        let parse_block = |v: &Value| {
            u64::from_str_radix(v["blockNumber"].as_str().unwrap_or("0x0").trim_start_matches("0x"), 16)
                .unwrap_or(0)
        };
        let synced_block = if finalized["status"] == "finalized" {
            parse_block(&finalized)
        } else if self.config.require_finalized_block {
            return Err(Failure::rejected(
                "RPC finality tag is unavailable; refusing unsafe unfinalized Privacy Pools sync.",
                "pp rpc finality_unavailable",
            ));
        } else {
            let latest = self
                .call_worker(
                    "broker_rpc_block_number",
                    json!({ "rpcUrl": self.config.rpc_url, "opId": req.op_id }),
                )
                .await?;
            parse_block(&latest)
        };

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
            return Err(Failure::rejected(
                "Relayer /v1/details contracts or processor do not match the frozen chain manifest.",
                "pp relayer processor_mismatch",
            ));
        }
        self.state.relayer_processor_verified = true;

        let tracked_labels: Vec<String> = self
            .state
            .notes
            .iter()
            .filter(|n| n.status == PrivacyPoolsNoteStatus::AspScreeningPending)
            .map(|n| n.label.clone())
            .collect();
        let asp_sync = self.sync_bulk_asp(&req.op_id, tracked_labels).await?;
        if asp_sync["rootMatchesOnChain"] != Value::Bool(true) {
            return Err(Failure::rejected(
                "ASP association-set leaves failed Poseidon LeanIMT verification against on-chain ASPRegistry.latestASPRoot().",
                "pp asp root_mismatch",
            ));
        }

        let on_chain_asp_root = asp_sync["onChainRoot"].as_str().unwrap_or_default().to_owned();
        let approved_set: BTreeSet<String> = asp_sync["approvedLabels"]
            .as_array()
            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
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
        if !req.artifacts_prewarmed || !req.state_synced {
            return Err(Failure::rejected(
                "Artifacts must be pre-warmed and pool/ASP state synced before requesting a quote.",
                "pp prepare prewarm_required",
            ));
        }
        if !self.state.verifier_codehash_verified || self.state.last_verified_asp_root.is_empty() {
            return Err(Failure::rejected(
                "Run capabilities_and_sync to verify on-chain verifier codehash and ASP root before preparing.",
                "pp prepare sync_required",
            ));
        }

        let (asset_route, pool_asset_addr, decimals) = self.resolve_asset_route(&req.asset_symbol)?;
        let amount_raw = parse_decimal_to_units(&req.amount_decimal, decimals)
            .map_err(|e| Failure::invalid_request(e.message, "pp amount"))?;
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
                pending_deposit_note = Some(
                    self.derive_note(
                        req.asset_symbol.to_ascii_uppercase(),
                        pool_asset_addr,
                        amount_raw,
                        PrivacyPoolsNoteStatus::AspScreeningPending,
                        "pp deposit commitment",
                        "pp deposit nullifier",
                    )
                    .await?,
                );
                privacy_impact_summary = "Shielding enters ASP Screening Pending until bulk ASP approval; funds are not spendable privately until approved.".to_owned();
            }
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => {
                if !self.state.relayer_processor_verified {
                    return Err(Failure::rejected(
                        "Relayer processor must be verified via /v1/details before preparing relayed ops.",
                        "pp relayer unverified",
                    ));
                }
                let (total_approved, total_pending) = self.balances_for_asset(&req.asset_symbol);
                if total_approved < amount_raw {
                    if total_pending > 0 {
                        return Err(Failure::rejected(
                            "Deposit is still in ASP Screening Pending and cannot be spent yet; wait for ASP approval or initiate an explicit public Ragequit.",
                            "pp note asp_pending",
                        ));
                    }
                    return Err(Failure::rejected(
                        "Insufficient ASP-approved shielded balance for this operation.",
                        "pp insufficient_balance",
                    ));
                }

                let quote_url = format!("{}/v1/quote", self.config.relayer_base_url.trim_end_matches('/'));
                let quote_body = json!({
                    "chainId": req.chain_id,
                    "kind": req.kind,
                    "asset": pool_asset_addr,
                    "amount": amount_raw.to_string(),
                    "recipient": req.recipient,
                });
                let quote_json = self
                    .broker_post_json(
                        BrokerRole::PpRelayer,
                        &req.op_id,
                        quote_url,
                        &quote_body,
                        "pp quote decode",
                        "pp quote json",
                    )
                    .await
                    .map_err(|err| match err.code {
                        Code::Network => Failure::new(
                            Code::Network,
                            "Relayer is unavailable; failing closed with zero silent fallback to self-relay or public Ragequit.",
                            "pp relayer unavailable",
                        ),
                        _ => err,
                    })?;
                quoted_fee_raw = quote_json["feeRaw"].as_str().unwrap_or("21000").to_owned();
                quoted_fee_u128 = quoted_fee_raw.parse::<u128>().map_err(|_| {
                    Failure::rejected(
                        "Relayer quote returned an invalid fee amount.",
                        "pp quote invalid_fee",
                    )
                })?;
                processor_address = quote_json["processor"]
                    .as_str()
                    .unwrap_or(self.manifest.privacy_pool_relay)
                    .to_owned();
                if !processor_address.eq_ignore_ascii_case(self.manifest.privacy_pool_relay) {
                    return Err(Failure::rejected(
                        "Relayer quote returned an unexpected processor address.",
                        "pp relayer processor_mismatch",
                    ));
                }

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
                    return Err(Failure::rejected(
                        "Insufficient ASP-approved shielded balance to cover amount plus relayer fee.",
                        "pp insufficient_balance",
                    ));
                }
                privacy_impact_summary = match req.kind {
                    PrivacyPoolsOpKind::PrivateTransfer => {
                        "Private shielded transfer routed through isolated Tor relayer; no public EOA broadcast."
                    }
                    PrivacyPoolsOpKind::RelayedWithdraw => {
                        "Relayed withdrawal to destination address via isolated Tor relayer; amount & timing depend on pool anonymity set."
                    }
                    _ => unreachable!(),
                }
                .to_owned();
            }
            PrivacyPoolsOpKind::RagequitPublicExit => {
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
                        Failure::rejected(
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
            return Err(Failure::rejected(
                "Unsupported Privacy Pools custody authorization model.",
                "pp auth model",
            ));
        }
        if !authorization.owner_authenticated {
            return Err(Failure::rejected(
                "Owner device authentication is required for every Privacy Pools operation.",
                "pp auth owner_required",
            ));
        }
        if authorization.op_id != plan.op_id || authorization.approved_plan_sha256 != plan.plan_sha256 {
            return Err(Failure::rejected(
                "Host authorization does not match the prepared operation plan SHA-256.",
                "pp auth plan_mismatch",
            ));
        }
        if self.state.consumed_plan_hashes.contains(&plan.plan_sha256) {
            return Err(Failure::rejected(
                "Prepared operation plan has already been consumed (replay blocked).",
                "pp plan replay",
            ));
        }
        if self.now_unix() >= plan.quote_expires_at_unix {
            return Err(Failure::rejected(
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
            return Err(Failure::rejected(
                "Invalid or unauthenticated operation authorization.",
                "pp submit unauthorized",
            ));
        }
        if self.state.consumed_plan_hashes.contains(&auth.plan.plan_sha256) {
            return Err(Failure::rejected(
                "Operation plan was already submitted (single-use plan guard).",
                "pp plan replay",
            ));
        }
        let ctx = self.prepared_ops.get(&auth.plan.op_id).cloned().ok_or_else(|| {
            Failure::rejected(
                "No prepared context found for this operation ID.",
                "pp submit unprepared",
            )
        })?;
        if ctx.plan.plan_sha256 != auth.plan.plan_sha256 {
            return Err(Failure::rejected(
                "Prepared context SHA-256 mismatch.",
                "pp submit plan_mismatch",
            ));
        }
        if self.now_unix() >= auth.plan.quote_expires_at_unix {
            return Err(Failure::rejected(
                "Quote expired before proving; refresh quote while preserving intent.",
                "pp quote expired_during_proving",
            ));
        }

        if matches!(
            auth.plan.kind,
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw
        ) {
            let live_asp = self.sync_bulk_asp(&auth.plan.op_id, Vec::new()).await?;
            if live_asp["rootMatchesOnChain"] != Value::Bool(true)
                || live_asp["onChainRoot"].as_str().unwrap_or("") != ctx.asp_root_at_prepare
            {
                return Err(Failure::rejected(
                    "On-chain ASP root changed mid-preparation; re-sync and re-prepare before submitting.",
                    "pp asp root_changed_mid_prep",
                ));
            }
        }
        if self.now_unix() >= auth.plan.quote_expires_at_unix {
            return Err(Failure::rejected(
                "Quote expired during proving; aborting submission without broadcast so quote can be refreshed.",
                "pp quote expired_during_proving",
            ));
        }

        let raw_tx_to_broadcast: Option<String> = match auth.plan.kind {
            PrivacyPoolsOpKind::Deposit | PrivacyPoolsOpKind::RagequitPublicExit => {
                if let Some(ref signed_hex) = ctx.signed_raw_tx_hex {
                    Some(signed_hex.clone())
                } else if self.broker.policy().allow_loopback_http_for_tests {
                    Some(format!("0x{}", auth.plan.plan_sha256))
                } else {
                    return Err(Failure::rejected(
                        "Live Deposit or Ragequit submission requires signed raw transaction bytes attached via attach_signed_raw_tx().",
                        "pp submit missing_signed_tx",
                    ));
                }
            }
            _ => None,
        };

        let mut pending_output_note = match auth.plan.kind {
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
                    let sym = auth.plan.asset_route_symbol();
                    let (_, pool_asset_addr, _) = self.resolve_asset_route(&sym)?;
                    Some(
                        self.derive_note(
                            sym,
                            pool_asset_addr,
                            selected_sum - total_debit,
                            PrivacyPoolsNoteStatus::AspApprovedSpendable,
                            "pp change commitment",
                            "pp change nullifier",
                        )
                        .await?,
                    )
                } else {
                    None
                }
            }
            PrivacyPoolsOpKind::RagequitPublicExit => None,
        };

        // Persist encrypted `CSW2` recovery row BEFORE submission.
        let row_key = self.vault_store.recovery_row_key(&auth.plan.op_id);
        let output_commitments = pending_output_note
            .as_ref()
            .map(|n| vec![n.commitment.clone()])
            .unwrap_or_default();
        let pre_flight_note_statuses = self
            .state
            .notes
            .iter()
            .filter(|n| ctx.selected_note_commitments.contains(&n.commitment))
            .map(|n| (n.nullifier.clone(), n.status))
            .collect();
        self.state.recovery_rows.insert(
            row_key.clone(),
            PrivacyPoolsRecoveryRow {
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
                tx_nonce: None,
                fee_commitment_expires_at_unix: None,
                signer_address: None,
            },
        );
        self.state.consumed_plan_hashes.insert(auth.plan.plan_sha256.clone());
        for note in &mut self.state.notes {
            if ctx.selected_note_commitments.contains(&note.commitment) {
                note.status = PrivacyPoolsNoteStatus::InFlight;
            }
        }
        self.vault_store.save(&self.state)?;

        let tx_hash = match auth.plan.kind {
            PrivacyPoolsOpKind::PrivateTransfer | PrivacyPoolsOpKind::RelayedWithdraw => {
                let relay_url =
                    format!("{}/v1/relay", self.config.relayer_base_url.trim_end_matches('/'));
                let relay_payload = json!({
                    "opId": auth.plan.op_id,
                    "chainId": auth.plan.chain_id,
                    "kind": auth.plan.kind,
                    "processor": auth.plan.processor_address,
                    "aspRoot": ctx.asp_root_at_prepare,
                    "nullifiers": ctx.selected_input_nullifiers,
                    "planSha256": auth.plan.plan_sha256,
                });
                let body_json = self
                    .broker_post_json(
                        BrokerRole::PpRelayer,
                        &auth.plan.op_id,
                        relay_url,
                        &relay_payload,
                        "pp relay resp decode",
                        "pp relay resp json",
                    )
                    .await
                    .map_err(|_| {
                        Failure::new(
                            Code::Network,
                            "Relayer submission timed out or failed; recovery row is persisted in CSW2 — run reconcile() against PoolVault.spentNullifiers before retrying (no silent self-relay or Ragequit fallback).",
                            "pp relayer submit_ambiguous",
                        )
                    })?;
                parse_nonzero_tx_hash(body_json["txHash"].as_str(), "pp relay tx_hash")?
            }
            PrivacyPoolsOpKind::Deposit | PrivacyPoolsOpKind::RagequitPublicExit => {
                let rpc_payload = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "eth_sendRawTransaction",
                    "params": [raw_tx_to_broadcast.expect("validated raw tx")],
                });
                let body_json = self
                    .broker_post_json(
                        BrokerRole::PpRpc,
                        &auth.plan.op_id,
                        self.config.rpc_url.clone(),
                        &rpc_payload,
                        "pp rpc tx decode",
                        "pp rpc tx json",
                    )
                    .await?;
                if body_json.get("error").is_some_and(|e| !e.is_null()) {
                    return Err(Failure::network("pp rpc broadcast error"));
                }
                parse_nonzero_tx_hash(body_json["result"].as_str(), "pp rpc tx_hash")?
            }
        };

        if let Some(row) = self.state.recovery_rows.get_mut(&row_key) {
            row.status = match auth.plan.kind {
                PrivacyPoolsOpKind::Deposit => "deposit_asp_screening_pending",
                PrivacyPoolsOpKind::RagequitPublicExit => "ragequit_submitted",
                _ => "submitted",
            }
            .to_owned();
            row.tx_hash = Some(tx_hash.clone());
            row.pending_output_note = None;
        }

        match auth.plan.kind {
            PrivacyPoolsOpKind::Deposit => {
                if let Some(mut note) = pending_output_note.take() {
                    note.deposit_tx_hash = Some(tx_hash.clone());
                    note.status = PrivacyPoolsNoteStatus::AspScreeningPending;
                    self.push_note_unique(note);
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
                    self.push_note_unique(change_note);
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
            PrivacyPoolsOpKind::Deposit => "asp_screening_pending",
            PrivacyPoolsOpKind::RagequitPublicExit => "ragequit_public_exit_submitted",
            _ => "submitted",
        }
        .to_owned();

        Ok(SubmittedOperation {
            op_id: auth.plan.op_id.clone(),
            tx_hash: Some(tx_hash),
            nullifiers: ctx.selected_input_nullifiers,
            persisted_recovery_row: true,
            status,
        })
    }

    async fn reconcile(&mut self, op_id: &str) -> Result<ReconciliationState, Failure> {
        if let Some(disk_state) = self.vault_store.load()? {
            self.state = disk_state;
        }
        let row_key = self.vault_store.recovery_row_key(op_id);
        let row = self.state.recovery_rows.get(&row_key).cloned().ok_or_else(|| {
            Failure::rejected(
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
        let is_ragequit = row.kind == PrivacyPoolsOpKind::RagequitPublicExit;

        if any_spent {
            let recovered_output = self.state.recovery_rows.get_mut(&row_key).and_then(|e| {
                e.status = "confirmed_on_chain".to_owned();
                e.pending_output_note.take()
            });
            let target_status = if is_ragequit {
                PrivacyPoolsNoteStatus::RagequitExited
            } else {
                PrivacyPoolsNoteStatus::Spent
            };
            for note in &mut self.state.notes {
                if row.input_nullifiers.contains(&note.nullifier) {
                    note.status = target_status;
                }
            }
            if let Some(mut out_note) = recovered_output {
                if out_note.deposit_tx_hash.is_none() {
                    out_note.deposit_tx_hash = row.tx_hash.clone();
                }
                self.push_note_unique(out_note);
            }
        } else {
            if let Some(entry) = self.state.recovery_rows.get_mut(&row_key) {
                entry.status = "not_spent_on_chain".to_owned();
            }
            let fallback_status = if is_ragequit {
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
        }
        self.vault_store.save(&self.state)?;
        Ok(ReconciliationState {
            op_id: op_id.to_owned(),
            on_chain_nullifier_spent: any_spent,
            safe_to_retry: !any_spent,
            status: if any_spent { "confirmed_on_chain" } else { "not_spent_on_chain" }.to_owned(),
        })
    }

    async fn export_and_restore(
        &mut self,
        req: &VaultBackupRequest,
    ) -> Result<VaultBackupResult, Failure> {
        match req.mode.as_str() {
            "export" => Ok(VaultBackupResult {
                restored_note_count: self.state.notes.len(),
                encrypted_csw2_blob_base64: Some(base64_encode(
                    &self.vault_store.export_encrypted_blob(&self.state)?,
                )),
            }),
            "restore" => {
                let b64 = req.encrypted_csw2_blob_base64.as_deref().ok_or_else(|| {
                    Failure::invalid_request(
                        "Missing encrypted CSW2 blob for restore.",
                        "pp restore missing_blob",
                    )
                })?;
                let raw = base64_decode(b64)
                    .ok_or_else(|| Failure::state_unreadable("pp restore invalid_base64"))?;
                self.state = self.vault_store.restore_encrypted_blob(&raw)?;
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
            AssetRoute::YieldShareWrapped { external_symbol, .. } => external_symbol.clone(),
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
        Failure::new(Code::Network, "Submission endpoint returned a malformed transaction hash.", place)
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
