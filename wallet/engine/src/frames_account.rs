//! Brokered Post-Quantum `FramesAccountAdapter` (Stage C).
//!
//! Orchestrates smart-account `CREATE2` prediction, on-chain deployment detection,
//! automatic first-use deployment frame insertion, EIP-8141 (`0x06`) encoding &
//! `LeanSPHINCS` (`PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`) signing, `CSW2`
//! `PqTxJournal` nonce reservation + intent pinning, and per-frame receipt
//! reconciliation (`AllSucceeded` vs. `PartialRevert` vs. `AllFailed`).
//!
//! Transport invariant:
//! - 100% of RPC traffic routes strictly through Cloak's shared Rust
//!   [`PrivacyPoolsBroker`] (`BrokerRole::PpRpc`) backed by `crate::http::build_client`
//!   (TLS resumption disabled, zero pooling, zero redirects, fail-closed `HTTPS_PROXY`,
//!   per-operation `IsolateSOCKSAuth`). Zero direct HTTP/TCP/DNS calls exist here.

use std::collections::BTreeMap;

use alloy::primitives::{Address, B256, U256, keccak256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    pq_frames::{
        AccountCapabilityRegistry, AccountSigner, DAISUGI_DEVNET_CHAIN_ID,
        DAISUGI_FACTORY_DEPLOY_SELECTOR, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_IMPLEMENTATION,
        DAISUGI_NATIVE_VERIFIER, EIP8141_ATOMIC_BATCH_FLAG, Eip8141Frame, Eip8141FrameTx,
        FrameGasLimits, FrameMode, FrameReceiptStatus, FramesExecutionOutcome, FramesProfile,
        LEAN_SPHINCS_SIGNATURE_LEN, LeanSphincsAccountSigner, PINNED_LEAN_VM_PROTOCOL_VERSION,
        PQ_HONEST_SECURITY_LABEL, PqJournalEntryStatus, PqPublicKey32, PqTxJournal,
        SignatureScheme, compute_daisugi_create2_address, daisugi_demo_manifest,
        interpret_frame_receipts,
    },
    privacy_pools::{BrokerHttpRequest, BrokerRole, PrivacyPoolsBroker},
    protocol::{Code, Failure},
};

/// Deterministic init-code hash for the pinned Daisugi `LeanSPHINCS` proxy account
/// (`keccak256("CLOAK_DAISUGI_LEAN_SPHINCS_PROXY_V5" || DAISUGI_NATIVE_IMPLEMENTATION)`).
pub fn daisugi_account_init_code_hash() -> B256 {
    let mut preimage = Vec::with_capacity(64);
    preimage.extend_from_slice(b"CLOAK_DAISUGI_LEAN_SPHINCS_PROXY_V5:");
    preimage.extend_from_slice(DAISUGI_NATIVE_IMPLEMENTATION.as_bytes());
    keccak256(&preimage)
}

/// Default `Frames` gas budgets per frame mode.
const PROOF_FRAME_EXEC_GAS: u64 = 500_000;
const DEPLOY_FRAME_EXEC_GAS: u64 = 400_000;
const DEPLOY_FRAME_STATE_GAS: u64 = 100_000;
const VERIFY_FRAME_EXEC_GAS: u64 = 250_000;
const SENDER_FRAME_EXEC_GAS: u64 = 150_000;
const SENDER_FRAME_STATE_GAS: u64 = 50_000;
const VERIFY_APPROVAL_SCOPE_ALL: u8 = 0x03;
const FACTORY_DEPLOY_SELECTOR: [u8; 4] = DAISUGI_FACTORY_DEPLOY_SELECTOR;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FramesActionCall {
    pub target: Address,
    pub value_wei: U256,
    pub data: Vec<u8>,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareFramesRequest {
    pub op_id: String,
    pub calls: Vec<FramesActionCall>,
    pub atomic_batch: bool,
    pub max_fee_ceiling_wei: u128,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedFrameSummary {
    pub index: usize,
    pub mode: FrameMode,
    pub flags: u8,
    pub target: String,
    pub value_wei: String,
    pub calldata_bytes: usize,
    pub selector_hex: Option<String>,
    pub label: String,
}

/// Complete-intent reviewable plan produced by `prepare_intent`.
/// Covers every frame (proof, optional first-use deployment, verify, and all
/// subsequent sender frames) and pins `approved_intent_sha256` before signing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedFramesPlan {
    pub op_id: String,
    pub chain_id: u64,
    pub frames_profile: FramesProfile,
    pub protocol_version: u32,
    pub routing_address: String,
    pub authorized_pq_pubkey_hex: String,
    pub authorized_pq_pubkey_fingerprint: String,
    pub account_deployed: bool,
    pub includes_first_use_deployment: bool,
    pub nonce: u64,
    pub atomic_batch: bool,
    pub fee_payer: String,
    pub max_fee_per_gas_wei: u128,
    pub max_priority_fee_per_gas_wei: u128,
    pub estimated_fee_ceiling_wei: u128,
    #[serde(default)]
    pub max_fee_ceiling_wei: u128,
    pub frame_summaries: Vec<PreparedFrameSummary>,
    pub unsigned_tx: Eip8141FrameTx,
    pub sig_hash_hex: String,
    pub approved_intent_sha256: String,
    pub honest_label: String,
}

/// Explicit host authorization required before `LeanSPHINCS` signing & broadcast.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerFramesAuthorization {
    pub owner_authenticated: bool,
    pub reviewed_intent_sha256: String,
    pub now_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmittedFramesTx {
    pub op_id: String,
    pub tx_hash: String,
    pub sig_hash: String,
    pub raw_tx_hex: String,
    pub signature_len: usize,
    pub nonce: u64,
    pub includes_first_use_deployment: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciledFramesReceipt {
    pub op_id: String,
    pub tx_hash: String,
    pub journal_status: PqJournalEntryStatus,
    pub outcome: Option<FramesExecutionOutcome>,
    pub frame_statuses: Vec<FrameReceiptStatus>,
}

/// Brokered EIP-8141 `Frames` + `LeanSPHINCS` account adapter.
pub struct FramesAccountAdapter {
    chain_id: u64,
    frames_profile: FramesProfile,
    rpc_url: String,
    verifier_address: Address,
    factory_address: Address,
    signer: LeanSphincsAccountSigner,
    journal: PqTxJournal,
    broker: PrivacyPoolsBroker,
}

impl FramesAccountAdapter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        chain_id: u64,
        frames_profile: FramesProfile,
        rpc_url: String,
        verifier_address: Address,
        factory_address: Address,
        signer: LeanSphincsAccountSigner,
        journal: PqTxJournal,
        broker: PrivacyPoolsBroker,
    ) -> Result<Self, Failure> {
        AccountCapabilityRegistry::validate_frames_activation(
            chain_id,
            frames_profile,
            signer.scheme(),
        )?;
        Ok(Self {
            chain_id,
            frames_profile,
            rpc_url,
            verifier_address,
            factory_address,
            signer,
            journal,
            broker,
        })
    }

    pub fn signer(&self) -> &LeanSphincsAccountSigner {
        &self.signer
    }

    pub fn journal(&self) -> &PqTxJournal {
        &self.journal
    }

    pub fn broker(&self) -> &PrivacyPoolsBroker {
        &self.broker
    }

    /// Queries account deployment status, pending nonce, and gas price strictly via
    /// Cloak's shared Rust `PrivacyPoolsBroker` (`BrokerRole::PpRpc`), then builds
    /// a complete-intent [`PreparedFramesPlan`].
    pub async fn prepare_intent(
        &mut self,
        req: &PrepareFramesRequest,
    ) -> Result<PreparedFramesPlan, Failure> {
        validate_op_id(&req.op_id)?;
        AccountCapabilityRegistry::validate_frames_activation(
            self.chain_id,
            self.frames_profile,
            self.signer.scheme(),
        )?;
        if req.calls.is_empty() {
            return Err(Failure::invalid_request(
                "Frames intent must include at least one sender call.",
                "frames empty_calls",
            ));
        }

        let routing_hex = self.signer.routing_address().to_checksum(None);
        let code_hex = self
            .rpc_call_string(
                &format!("{}_code", req.op_id),
                "eth_getCode",
                json!([routing_hex, "latest"]),
            )
            .await?;
        let account_deployed = code_hex != "0x" && code_hex.len() > 2;

        let nonce_hex = self
            .rpc_call_string(
                &format!("{}_nonce", req.op_id),
                "eth_getTransactionCount",
                json!([routing_hex, "pending"]),
            )
            .await?;
        let nonce = parse_hex_u64(&nonce_hex, "frames nonce")?;

        let gas_price_hex = self
            .rpc_call_string(&format!("{}_gas", req.op_id), "eth_gasPrice", json!([]))
            .await?;
        let gas_price = parse_hex_u128(&gas_price_hex, "frames gas_price")?.max(1);
        let max_priority_fee_per_gas = (gas_price / 10).max(1);
        let max_fee_per_gas = gas_price.saturating_add(max_priority_fee_per_gas);

        build_frames_plan(
            &req.op_id,
            self.chain_id,
            self.frames_profile,
            self.verifier_address,
            self.factory_address,
            self.signer.routing_address(),
            self.signer.public_key(),
            account_deployed,
            nonce,
            max_fee_per_gas,
            max_priority_fee_per_gas,
            req.max_fee_ceiling_wei,
            &req.calls,
            req.atomic_batch,
        )
    }

    /// Verifies explicit owner authorization and exact intent SHA-256 binding, reserves
    /// `(routing_address, nonce)` in the encrypted `CSW2` `PqTxJournal`, signs `sig_hash`
    /// with real `LeanSPHINCS` (`7,740` bytes), verifies locally, and submits `0x06 || RLP`
    /// over `PrivacyPoolsBroker` (`BrokerRole::PpRpc`).
    pub async fn authorize_and_submit(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
    ) -> Result<SubmittedFramesTx, Failure> {
        if !auth.owner_authenticated {
            return Err(Failure::new(
                Code::Rejected,
                "Owner authentication (Touch ID / device unlock) is required before PQ Frames signing.",
                "frames owner_auth_required",
            ));
        }

        AccountCapabilityRegistry::validate_frames_activation(
            plan.chain_id,
            plan.frames_profile,
            self.signer.scheme(),
        )?;
        if plan.chain_id != self.chain_id || plan.frames_profile != self.frames_profile {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared plan chain_id or Frames profile does not match adapter configuration.",
                "frames profile_chain_mismatch",
            ));
        }
        if plan.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared plan PROTOCOL_VERSION does not match pinned leanVM build.",
                "pq signer protocol_mismatch",
            ));
        }

        let recomputed_intent = compute_plan_intent_sha256(plan)?;
        if recomputed_intent != plan.approved_intent_sha256
            || auth.reviewed_intent_sha256 != plan.approved_intent_sha256
        {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared PQ Frames intent differs from owner-reviewed intent SHA-256; renewed review required.",
                "pq journal intent_changed_review_required",
            ));
        }

        let sig_hash = plan.unsigned_tx.compute_sig_hash()?;
        let sig_hash_hex = format!("{sig_hash:#x}");
        if sig_hash_hex != plan.sig_hash_hex {
            return Err(Failure::new(
                Code::Rejected,
                "Unsigned EIP-8141 transaction sig_hash drifted from prepared plan.",
                "pq journal intent_changed_review_required",
            ));
        }

        // Reserve (routing_address, nonce) in encrypted CSW2 journal BEFORE signing/submission.
        self.journal.reserve_nonce(
            &plan.op_id,
            plan.chain_id,
            plan.frames_profile,
            plan.protocol_version,
            &plan.routing_address,
            plan.nonce,
            &plan.approved_intent_sha256,
            auth.now_unix,
        )?;

        let expected_scheme = SignatureScheme::pinned_lean_sphincs();
        let tagged = match self.signer.sign_digest(&sig_hash.0, &expected_scheme) {
            Ok(t) => t,
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        };
        if tagged.signature_bytes.len() != LEAN_SPHINCS_SIGNATURE_LEN {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("lean_sphincs sig_len"));
        }
        match self.signer.verify_digest(&sig_hash.0, &tagged) {
            Ok(true) => {}
            Ok(false) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(Failure::internal("lean_sphincs pre_broadcast_verify"));
            }
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        }

        let mut signed_tx = plan.unsigned_tx.clone();
        if signed_tx.frames.first().is_none_or(|f| {
            f.mode != FrameMode::Proof || f.data.len() != 64 + LEAN_SPHINCS_SIGNATURE_LEN
        }) {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("frames missing_proof_frame"));
        }
        signed_tx.frames[0].data[64..].copy_from_slice(&tagged.signature_bytes);

        // EIP-8141 proof-elision invariant: embedding signature bytes MUST NOT alter sig_hash!
        let post_embed_sig_hash = match signed_tx.compute_sig_hash() {
            Ok(h) => h,
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        };
        if post_embed_sig_hash != sig_hash {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("frames sig_hash_invariant"));
        }

        let raw_bytes = match signed_tx.encode_eip2718() {
            Ok(b) => b,
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        };
        let raw_tx_hex = format!("0x{}", hex::encode(&raw_bytes));
        let canonical_tx_hash = match signed_tx.compute_tx_hash() {
            Ok(h) => format!("{h:#x}"),
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        };

        // Persist submitted intent + canonical tx_hash before wire submission so a worker/RPC
        // drop can still reconcile cleanly after cold restart.
        self.journal
            .record_attempt(&plan.op_id, &recomputed_intent, &canonical_tx_hash)?;

        let rpc_tx_hash = match self
            .rpc_call_string(
                &format!("{}_submit", plan.op_id),
                "eth_sendRawTransaction",
                json!([raw_tx_hex]),
            )
            .await
        {
            Ok(hash) => hash,
            Err(err) => {
                // Only release the reserved nonce on definite RPC rejection; keep `Submitted`
                // on network/ambiguous timeouts so cold-restart `reconcile()` prevents nonce replay.
                if matches!(err.code, Code::Rejected) {
                    let _ = self.journal.abort_rejected(&plan.op_id);
                }
                return Err(err);
            }
        };

        // If the devnet node returned an explicit tx hash different from our local canonical
        // hash (e.g., draft Daisugi txhash derivation), record the node's lookup hash too.
        let final_tx_hash = if rpc_tx_hash.starts_with("0x") && rpc_tx_hash.len() == 66 {
            if !rpc_tx_hash.eq_ignore_ascii_case(&canonical_tx_hash) {
                self.journal
                    .record_attempt(&plan.op_id, &recomputed_intent, &rpc_tx_hash)?;
            }
            rpc_tx_hash
        } else {
            canonical_tx_hash
        };

        Ok(SubmittedFramesTx {
            op_id: plan.op_id.clone(),
            tx_hash: final_tx_hash,
            sig_hash: sig_hash_hex,
            raw_tx_hex,
            signature_len: tagged.signature_bytes.len(),
            nonce: plan.nonce,
            includes_first_use_deployment: plan.includes_first_use_deployment,
        })
    }

    /// Reconciles a submitted (or crash-interrupted) `CSW2` journal entry against
    /// `eth_getTransactionReceipt` over `PrivacyPoolsBroker`, strictly parsing
    /// per-frame statuses (`AllSucceeded` vs. `PartialRevert` vs. `AllFailed`).
    pub async fn reconcile(&mut self, op_id: &str) -> Result<ReconciledFramesReceipt, Failure> {
        validate_op_id(op_id)?;
        let entry = self.journal.get(op_id).cloned().ok_or_else(|| {
            Failure::new(
                Code::Rejected,
                "No persisted PQ Frames journal entry found for this operation.",
                "pq journal missing_entry",
            )
        })?;
        let tx_hash = entry.tx_hash.clone().ok_or_else(|| {
            Failure::new(
                Code::Rejected,
                "PQ Frames journal entry has not been submitted yet.",
                "pq journal not_submitted",
            )
        })?;

        let receipt = self
            .rpc_call_value(
                &format!("{op_id}_rcpt"),
                "eth_getTransactionReceipt",
                json!([tx_hash]),
            )
            .await?;

        if receipt.is_null() {
            return Ok(ReconciledFramesReceipt {
                op_id: op_id.to_owned(),
                tx_hash,
                journal_status: entry.status,
                outcome: None,
                frame_statuses: Vec::new(),
            });
        }

        let frame_statuses = parse_frame_receipt_statuses(&receipt)?;
        let outcome = interpret_frame_receipts(&frame_statuses)?;
        let journal_status = self.journal.reconcile_outcome(op_id, &outcome)?;

        Ok(ReconciledFramesReceipt {
            op_id: op_id.to_owned(),
            tx_hash,
            journal_status,
            outcome: Some(outcome),
            frame_statuses,
        })
    }

    /// Live-verified Daisugi `devnet-0` (`Nethermind af50ed19`) native EVM-verified
    /// EIP-8141/8250 Type `0x06` `LeanSPHINCS` (`7,740`-byte Keccak-256) submitter.
    ///
    /// Matches live `DAISUGI_NATIVE_FACTORY` 77-byte clone + `DAISUGI_NATIVE_VERIFIER`
    /// (`0x6965C62Ad830067492f1b5528AAeF376a4AC4f76`, selector `0xde12c640`):
    /// - EIP-8250 `nonce_keys: Some(nonce_keys)` (`vec![]` for account-nonce domain)
    /// - `VERIFY` frame (`mode = 1, flags = 0x03`, `execution_gas_limit <= 450_000` node budget)
    /// - `fees = [total_max_fee_wei, max_priority_fee_per_gas]`
    /// - `signatures = [DaisugiFrameSignature { scheme: 0, signer: None, msg: vec![], signature: sig_7740 }]`
    /// - Submits strictly via `PrivacyPoolsBroker` (`eth_sendRawTransaction`) and records
    ///   in the encrypted `CSW2` `PqTxJournal` for per-frame `reconcile(...)`.
    #[cfg(feature = "lean-pcs-experimental")]
    pub async fn submit_daisugi_native_frame_tx(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
        nonce_keys: Vec<[u8; 32]>,
    ) -> Result<SubmittedFramesTx, Failure> {
        use cloak_lean_interop::daisugi_rlp::{
            DaisugiFrame, DaisugiFrameSignature, DaisugiFrameTx, FRAME_MODE_DEFAULT,
            FRAME_MODE_SENDER, FRAME_MODE_VERIFY,
        };

        if self.frames_profile != FramesProfile::DaisugiDemo
            || plan.frames_profile != FramesProfile::DaisugiDemo
        {
            return Err(Failure::new(
                Code::Rejected,
                "Daisugi native Type 0x06 submission is only valid under FramesProfile::DaisugiDemo.",
                "frames profile_chain_mismatch",
            ));
        }
        if !auth.owner_authenticated {
            return Err(Failure::new(
                Code::Rejected,
                "Owner authentication (Touch ID / device unlock) is required before PQ Frames signing.",
                "frames owner_auth_required",
            ));
        }
        AccountCapabilityRegistry::validate_frames_activation(
            plan.chain_id,
            plan.frames_profile,
            self.signer.scheme(),
        )?;
        if plan.chain_id != self.chain_id {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared plan chain_id does not match adapter configuration.",
                "frames profile_chain_mismatch",
            ));
        }
        if plan.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared plan PROTOCOL_VERSION does not match pinned leanVM build.",
                "pq signer protocol_mismatch",
            ));
        }
        let recomputed_intent = compute_plan_intent_sha256(plan)?;
        if recomputed_intent != plan.approved_intent_sha256
            || auth.reviewed_intent_sha256 != plan.approved_intent_sha256
        {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared PQ Frames intent differs from owner-reviewed intent SHA-256; renewed review required.",
                "pq journal intent_changed_review_required",
            ));
        }

        let sender_arr: [u8; 20] = *self.signer.routing_address().as_ref();
        let mut daisugi_frames: Vec<DaisugiFrame> = Vec::new();
        let mut total_exec_gas: u64 = 0;
        for f in &plan.unsigned_tx.frames {
            let (mode, exec_gas, data) = match f.mode {
                FrameMode::Proof => continue,
                FrameMode::Default => (FRAME_MODE_DEFAULT, f.limits.execution, f.data.clone()),
                // Live Daisugi nativeImplementation requires empty VERIFY calldata (`CALLDATASIZE == 0`)
                // and execution gas <= 450,000 (node verification budget).
                FrameMode::Verify => (
                    FRAME_MODE_VERIFY,
                    f.limits.execution.clamp(250_000, 450_000),
                    Vec::new(),
                ),
                FrameMode::Sender => (FRAME_MODE_SENDER, f.limits.execution, f.data.clone()),
            };
            total_exec_gas = total_exec_gas.saturating_add(exec_gas);
            let target_arr: [u8; 20] = *f.target.as_ref();
            daisugi_frames.push(DaisugiFrame {
                mode,
                flags: f.flags,
                target: (target_arr != sender_arr).then_some(target_arr),
                execution_gas_limit: exec_gas,
                state_gas_limit: 0,
                value_wei: f.value.try_into().unwrap_or(u128::MAX),
                data,
            });
        }

        // Nethermind Type 0x06 fees tuple is `[total_max_fee_wei, max_priority_fee_per_gas]`.
        // Never silently clamp above the owner-approved fee ceiling!
        let approved_ceiling = if plan.max_fee_ceiling_wei > 0 {
            plan.max_fee_ceiling_wei
        } else {
            plan.estimated_fee_ceiling_wei
        };
        let prio_fee = plan.max_priority_fee_per_gas_wei.max(1_000_000_000);
        let effective_per_gas = plan.max_fee_per_gas_wei.max(prio_fee.saturating_mul(2));
        let computed_total_fee =
            u128::from(total_exec_gas.saturating_add(100_000)).saturating_mul(effective_per_gas);
        if computed_total_fee > approved_ceiling {
            return Err(Failure::new(
                Code::Rejected,
                "Computed Daisugi native frame total fee exceeds owner-approved maximum fee ceiling.",
                "frames fee_exceeds_ceiling",
            ));
        }
        let total_max_fee_wei = computed_total_fee
            .max(50_000_000_000_000_000u128.min(approved_ceiling))
            .min(approved_ceiling);

        // Reserve (routing_address, nonce) in CSW2 journal BEFORE signing/submission.
        self.journal.reserve_nonce(
            &plan.op_id,
            plan.chain_id,
            plan.frames_profile,
            plan.protocol_version,
            &plan.routing_address,
            plan.nonce,
            &plan.approved_intent_sha256,
            auth.now_unix,
        )?;

        let mut daisugi_tx = DaisugiFrameTx {
            chain_id: plan.chain_id,
            nonce_keys: Some(nonce_keys),
            nonce: plan.nonce,
            sender: sender_arr,
            frames: daisugi_frames,
            signatures: vec![DaisugiFrameSignature {
                scheme: 0, // EIP-8141 ARBITRARY scheme for on-chain nativeVerifier
                signer: None,
                msg: Vec::new(),
                signature: vec![0u8; LEAN_SPHINCS_SIGNATURE_LEN],
            }],
            max_fee_per_gas: total_max_fee_wei,
            max_priority_fee_per_gas: prio_fee,
            blob_versioned_hashes: Vec::new(),
        };

        let sig_hash = daisugi_tx.compute_sig_hash();
        let expected_scheme = SignatureScheme::pinned_lean_sphincs();
        let tagged = match self.signer.sign_digest(&sig_hash, &expected_scheme) {
            Ok(t) => t,
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        };
        match self.signer.verify_digest(&sig_hash, &tagged) {
            Ok(true) if tagged.signature_bytes.len() == LEAN_SPHINCS_SIGNATURE_LEN => {}
            Ok(_) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(Failure::internal("lean_sphincs pre_broadcast_verify"));
            }
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        }
        daisugi_tx.signatures[0].signature = tagged.signature_bytes.clone();
        if daisugi_tx.compute_sig_hash() != sig_hash {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("frames sig_hash_invariant"));
        }

        let raw_bytes = daisugi_tx.encode_eip2718(false);
        let raw_tx_hex = format!("0x{}", hex::encode(&raw_bytes));
        let canonical_tx_hash = format!("0x{}", hex::encode(daisugi_tx.tx_hash()));

        self.journal
            .record_attempt(&plan.op_id, &recomputed_intent, &canonical_tx_hash)?;

        let rpc_res = match self
            .rpc_call_string(
                &format!("{}_submit", plan.op_id),
                "eth_sendRawTransaction",
                json!([raw_tx_hex]),
            )
            .await
        {
            Ok(res) => res,
            Err(err) => {
                if matches!(err.code, Code::Rejected) {
                    let _ = self.journal.abort_rejected(&plan.op_id);
                }
                return Err(err);
            }
        };

        let final_tx_hash = if rpc_res.starts_with("0x") && rpc_res.len() == 66 {
            if !rpc_res.eq_ignore_ascii_case(&canonical_tx_hash) {
                self.journal
                    .record_attempt(&plan.op_id, &recomputed_intent, &rpc_res)?;
            }
            rpc_res
        } else {
            canonical_tx_hash
        };

        Ok(SubmittedFramesTx {
            op_id: plan.op_id.clone(),
            tx_hash: final_tx_hash,
            sig_hash: format!("0x{}", hex::encode(sig_hash)),
            raw_tx_hex,
            signature_len: tagged.signature_bytes.len(),
            nonce: plan.nonce,
            includes_first_use_deployment: plan.includes_first_use_deployment,
        })
    }

    /// Unified Daisugi `devnet-0` (`Nethermind af50ed19`) EIP-8141 + EIP-8250 `nonce_keys` +
    /// EIP-8288 `MempoolWrapper` builder & brokered submitter (`eth_sendProofWrapper`).
    ///
    /// Matches live `Nethermind af50ed19` (`Eip8288Constants.cs` & `MempoolWrapperValidator.cs`):
    /// - `DEP_VERIFY` (`mode = 4`) carries raw 32-byte `PK.seed || PK.root` (NOT `keccak256(pk)`)
    ///   and `data_hash = [0u8; 32]` (canonical `tx.compute_sig_hash()`).
    /// - Wrapper `deps[0]` carries `data_hash = daisugi_tx.compute_sig_hash()` and raw `pk`.
    /// - Note: live `Nethermind` `eth_sendProofWrapper` (`scheme = 0x10`) validates `32 + 6,176`-byte
    ///   Poseidon2 `leanSPHINCS` direct witnesses (`PK || sig_6176`), whereas live Keccak-256
    ///   `7,740`-byte `LeanSPHINCS` runs via [`Self::submit_daisugi_native_frame_tx`].
    #[cfg(feature = "lean-pcs-experimental")]
    pub async fn submit_daisugi_proof_wrapper(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
        nonce_keys: Vec<[u8; 32]>,
    ) -> Result<SubmittedFramesTx, Failure> {
        use cloak_lean_interop::{
            daisugi_rlp::{
                DaisugiFrame, DaisugiFrameTx, DaisugiMempoolWrapper, DaisugiWrapperContent,
                FRAME_MODE_DEFAULT, FRAME_MODE_SENDER, FRAME_MODE_VERIFY,
            },
            envelope::DependencyTriple,
        };

        if self.frames_profile != FramesProfile::DaisugiDemo
            || plan.frames_profile != FramesProfile::DaisugiDemo
        {
            return Err(Failure::new(
                Code::Rejected,
                "EIP-8250/8288 Daisugi proof wrapper is only valid under FramesProfile::DaisugiDemo.",
                "frames profile_chain_mismatch",
            ));
        }
        if !auth.owner_authenticated {
            return Err(Failure::new(
                Code::Rejected,
                "Owner authentication (Touch ID / device unlock) is required before PQ Frames signing.",
                "frames owner_auth_required",
            ));
        }
        AccountCapabilityRegistry::validate_frames_activation(
            plan.chain_id,
            plan.frames_profile,
            self.signer.scheme(),
        )?;
        if plan.chain_id != self.chain_id {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared plan chain_id does not match adapter configuration.",
                "frames profile_chain_mismatch",
            ));
        }
        if plan.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared plan PROTOCOL_VERSION does not match pinned leanVM build.",
                "pq signer protocol_mismatch",
            ));
        }
        let recomputed_intent = compute_plan_intent_sha256(plan)?;
        if recomputed_intent != plan.approved_intent_sha256
            || auth.reviewed_intent_sha256 != plan.approved_intent_sha256
        {
            return Err(Failure::new(
                Code::Rejected,
                "Prepared PQ Frames intent differs from owner-reviewed intent SHA-256; renewed review required.",
                "pq journal intent_changed_review_required",
            ));
        }

        // Reserve (routing_address, nonce) in CSW2 journal BEFORE signing/submission.
        self.journal.reserve_nonce(
            &plan.op_id,
            plan.chain_id,
            plan.frames_profile,
            plan.protocol_version,
            &plan.routing_address,
            plan.nonce,
            &plan.approved_intent_sha256,
            auth.now_unix,
        )?;

        let sender_arr: [u8; 20] = *self.signer.routing_address().as_ref();
        let pk_bytes = self.signer.public_key().0;

        // Build non-PROOF execution frames matching Nethermind af50ed19 tuple layout.
        let mut exec_frames: Vec<DaisugiFrame> = Vec::new();
        for f in &plan.unsigned_tx.frames {
            let (mode, data) = match f.mode {
                FrameMode::Proof => continue,
                FrameMode::Default => (FRAME_MODE_DEFAULT, f.data.clone()),
                FrameMode::Verify => (FRAME_MODE_VERIFY, Vec::new()),
                FrameMode::Sender => (FRAME_MODE_SENDER, f.data.clone()),
            };
            let target_arr: [u8; 20] = *f.target.as_ref();
            exec_frames.push(DaisugiFrame {
                mode,
                flags: f.flags,
                target: (target_arr != sender_arr).then_some(target_arr),
                execution_gas_limit: f.limits.execution,
                state_gas_limit: 0,
                value_wei: f.value.try_into().unwrap_or(u128::MAX),
                data,
            });
        }

        // EIP-8288 DEP_VERIFY (`mode = 4`): data_hash = [0; 32] (canonical sig_hash), vk = raw 32B pubkey.
        let frame_dep_triple = DependencyTriple {
            scheme: 0x10,
            data_hash: [0u8; 32],
            verification_key_hash: pk_bytes,
        };
        let mut all_frames = Vec::with_capacity(exec_frames.len() + 1);
        all_frames.push(DaisugiFrame::dep_verify(std::slice::from_ref(
            &frame_dep_triple,
        )));
        all_frames.extend(exec_frames);

        let daisugi_tx = DaisugiFrameTx {
            chain_id: plan.chain_id,
            nonce_keys: Some(nonce_keys),
            nonce: plan.nonce,
            sender: sender_arr,
            frames: all_frames,
            signatures: Vec::new(),
            max_fee_per_gas: plan.max_fee_per_gas_wei,
            max_priority_fee_per_gas: plan.max_priority_fee_per_gas_wei,
            blob_versioned_hashes: Vec::new(),
        };
        let daisugi_sig_hash = daisugi_tx.compute_sig_hash();
        let expected_scheme = SignatureScheme::pinned_lean_sphincs();
        let tagged = match self.signer.sign_digest(&daisugi_sig_hash, &expected_scheme) {
            Ok(t) => t,
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        };
        match self.signer.verify_digest(&daisugi_sig_hash, &tagged) {
            Ok(true) if tagged.signature_bytes.len() == LEAN_SPHINCS_SIGNATURE_LEN => {}
            Ok(_) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(Failure::internal("lean_sphincs pre_broadcast_verify"));
            }
            Err(err) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(err);
            }
        }

        let wrapper_dep_triple = DependencyTriple {
            scheme: 0x10,
            data_hash: daisugi_sig_hash,
            verification_key_hash: pk_bytes,
        };
        let mut direct_witness = Vec::with_capacity(32 + tagged.signature_bytes.len());
        direct_witness.extend_from_slice(&pk_bytes);
        direct_witness.extend_from_slice(&tagged.signature_bytes);
        let wrapper = DaisugiMempoolWrapper {
            transactions: vec![daisugi_tx],
            deps: vec![wrapper_dep_triple],
            content: DaisugiWrapperContent::DirectWitnesses(vec![direct_witness]),
        };
        let wrapper_rlp = match wrapper.encode_rlp() {
            Ok(rlp) => rlp,
            Err(_) => {
                let _ = self.journal.abort_rejected(&plan.op_id);
                return Err(Failure::internal("daisugi mempool wrapper encode"));
            }
        };
        let raw_tx_hex = format!("0x{}", hex::encode(&wrapper_rlp));
        let canonical_tx_hash = format!("{:#x}", keccak256(&wrapper_rlp));

        self.journal
            .record_attempt(&plan.op_id, &recomputed_intent, &canonical_tx_hash)?;

        let rpc_res = match self
            .rpc_call_string(
                &format!("{}_wrap", plan.op_id),
                "eth_sendProofWrapper",
                json!([raw_tx_hex]),
            )
            .await
        {
            Ok(res) => res,
            Err(err) => {
                if matches!(err.code, Code::Rejected) {
                    let _ = self.journal.abort_rejected(&plan.op_id);
                }
                return Err(err);
            }
        };

        let final_tx_hash = if rpc_res.starts_with("0x") && rpc_res.len() == 66 {
            if !rpc_res.eq_ignore_ascii_case(&canonical_tx_hash) {
                self.journal
                    .record_attempt(&plan.op_id, &recomputed_intent, &rpc_res)?;
            }
            rpc_res
        } else {
            canonical_tx_hash
        };

        Ok(SubmittedFramesTx {
            op_id: plan.op_id.clone(),
            tx_hash: final_tx_hash,
            sig_hash: format!("0x{}", hex::encode(daisugi_sig_hash)),
            raw_tx_hex,
            signature_len: tagged.signature_bytes.len(),
            nonce: plan.nonce,
            includes_first_use_deployment: plan.includes_first_use_deployment,
        })
    }

    async fn rpc_call_value(
        &mut self,
        op_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, Failure> {
        let payload = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        }))
        .map_err(|_| Failure::internal("frames rpc serialize"))?;

        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_owned(), "application/json".to_owned());

        let req = BrokerHttpRequest {
            role: BrokerRole::PpRpc,
            op_id: op_id.to_owned(),
            method: "POST".to_owned(),
            url: self.rpc_url.clone(),
            headers,
            body_base64: Some(base64_encode(&payload)),
        };
        let resp = self.broker.execute(&req).await?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(Failure::network("frames rpc http_status"));
        }
        let body = base64_decode(&resp.body_base64)
            .ok_or_else(|| Failure::network("frames rpc base64"))?;
        let parsed: Value =
            serde_json::from_slice(&body).map_err(|_| Failure::network("frames rpc json"))?;
        if parsed.get("error").is_some_and(|e| !e.is_null()) {
            return Err(Failure::new(
                Code::Rejected,
                "Devnet RPC rejected the Frames request.",
                "frames rpc error",
            ));
        }
        Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn rpc_call_string(
        &mut self,
        op_id: &str,
        method: &str,
        params: Value,
    ) -> Result<String, Failure> {
        let val = self.rpc_call_value(op_id, method, params).await?;
        val.as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| Failure::network("frames rpc string"))
    }
}

// MARK: - Dev-Only IPC Payloads & Offline Preview Builder

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqFramesCapabilitiesRequest {
    #[serde(default = "default_daisugi_chain_id")]
    pub chain_id: u64,
}

fn default_daisugi_chain_id() -> u64 {
    DAISUGI_DEVNET_CHAIN_ID
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PqFramesCapabilitiesReply {
    pub chain_id: u64,
    pub native_frames: bool,
    pub allowed_frames_profiles: Vec<FramesProfile>,
    pub protocol_version: u32,
    pub signature_bytes: usize,
    pub public_key_bytes: usize,
    pub atomic_batching: bool,
    pub first_use_deployment: bool,
    pub sponsorship: bool,
    pub pool_compatibility: bool,
    pub daisugi_manifest: crate::pq_frames::DaisugiProfileManifest,
    pub honest_label: String,
}

pub fn capabilities_reply(chain_id: u64) -> PqFramesCapabilitiesReply {
    let caps =
        AccountCapabilityRegistry::capabilities(chain_id, SignatureScheme::pinned_lean_sphincs());
    PqFramesCapabilitiesReply {
        chain_id,
        native_frames: caps.native_frames,
        allowed_frames_profiles: caps.allowed_frames_profiles,
        protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
        signature_bytes: LEAN_SPHINCS_SIGNATURE_LEN,
        public_key_bytes: 32,
        atomic_batching: caps.atomic_batching,
        first_use_deployment: caps.first_use_deployment,
        sponsorship: caps.sponsorship,
        pool_compatibility: caps.pool_compatibility,
        daisugi_manifest: daisugi_demo_manifest(),
        honest_label: PQ_HONEST_SECURITY_LABEL.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqFramesPlanPreviewRequest {
    pub op_id: String,
    pub chain_id: u64,
    pub frames_profile: FramesProfile,
    pub authorized_pq_pubkey_hex: String,
    pub account_deployed: bool,
    pub nonce: u64,
    pub max_fee_per_gas_wei: u128,
    pub max_priority_fee_per_gas_wei: u128,
    pub max_fee_ceiling_wei: u128,
    pub atomic_batch: bool,
    pub calls: Vec<FramesActionCall>,
}

/// Offline, pure preview builder for dev-only IPC & Swift review surfaces.
/// Enforces identical capability gating and fee-ceiling invariants as the live adapter.
pub fn build_dev_plan_preview(
    req: &PqFramesPlanPreviewRequest,
) -> Result<PreparedFramesPlan, Failure> {
    validate_op_id(&req.op_id)?;
    AccountCapabilityRegistry::validate_frames_activation(
        req.chain_id,
        req.frames_profile,
        SignatureScheme::pinned_lean_sphincs(),
    )?;
    if req.calls.is_empty() {
        return Err(Failure::invalid_request(
            "Frames preview must include at least one sender call.",
            "frames empty_calls",
        ));
    }
    let pk_bytes = decode_hex_32(&req.authorized_pq_pubkey_hex)?;
    let pk = PqPublicKey32(pk_bytes);
    let verifier: Address = DAISUGI_NATIVE_VERIFIER
        .parse()
        .expect("pinned verifier address");
    let factory: Address = DAISUGI_NATIVE_FACTORY
        .parse()
        .expect("pinned factory address");
    let implementation: Address = DAISUGI_NATIVE_IMPLEMENTATION
        .parse()
        .expect("pinned implementation address");
    let routing_address = compute_daisugi_create2_address(factory, implementation, pk, B256::ZERO);
    build_frames_plan(
        &req.op_id,
        req.chain_id,
        req.frames_profile,
        verifier,
        factory,
        routing_address,
        pk,
        req.account_deployed,
        req.nonce,
        req.max_fee_per_gas_wei,
        req.max_priority_fee_per_gas_wei,
        req.max_fee_ceiling_wei,
        &req.calls,
        req.atomic_batch,
    )
}

// MARK: - Plan Builder, Intent Digest & Receipt Parsing Helpers

#[allow(clippy::too_many_arguments)]
fn build_frames_plan(
    op_id: &str,
    chain_id: u64,
    frames_profile: FramesProfile,
    verifier_address: Address,
    factory_address: Address,
    routing_address: Address,
    pubkey: PqPublicKey32,
    account_deployed: bool,
    nonce: u64,
    max_fee_per_gas: u128,
    max_priority_fee_per_gas: u128,
    max_fee_ceiling_wei: u128,
    calls: &[FramesActionCall],
    atomic_batch: bool,
) -> Result<PreparedFramesPlan, Failure> {
    let mut frames = Vec::with_capacity(calls.len() + 3);
    let mut summaries = Vec::with_capacity(calls.len() + 3);

    // 1. Leading PROOF frame: 32B pubkey || 32B zero msg (bound to sig_hash) || 7740B proof slot.
    let mut proof_data = vec![0u8; 64 + LEAN_SPHINCS_SIGNATURE_LEN];
    proof_data[0..32].copy_from_slice(&pubkey.0);
    frames.push(Eip8141Frame {
        mode: FrameMode::Proof,
        flags: 0,
        target: verifier_address,
        limits: FrameGasLimits {
            execution: PROOF_FRAME_EXEC_GAS,
            state: 0,
        },
        value: U256::ZERO,
        data: proof_data,
    });
    summaries.push(PreparedFrameSummary {
        index: 0,
        mode: FrameMode::Proof,
        flags: 0,
        target: verifier_address.to_checksum(None),
        value_wei: "0".to_owned(),
        calldata_bytes: 64 + LEAN_SPHINCS_SIGNATURE_LEN,
        selector_hex: None,
        label: "LeanSPHINCS PROOF frame (7,740B signature)".to_owned(),
    });

    // 2. Optional automatic first-use factory deployment DEFAULT frame.
    // On DaisugiDemo, live `nativeFactory` deploys at `salt = B256::ZERO` matching
    // `LeanSphincsAccountSigner::from_seed_daisugi(_, B256::ZERO)` and `build_dev_plan_preview`.
    let includes_first_use_deployment = !account_deployed;
    if includes_first_use_deployment {
        let salt = if frames_profile == FramesProfile::DaisugiDemo {
            B256::ZERO
        } else {
            keccak256(pubkey.0)
        };
        let mut deploy_calldata = Vec::with_capacity(4 + 32 + 32);
        deploy_calldata.extend_from_slice(&FACTORY_DEPLOY_SELECTOR);
        deploy_calldata.extend_from_slice(&pubkey.0);
        deploy_calldata.extend_from_slice(salt.as_slice());
        let idx = frames.len();
        frames.push(Eip8141Frame {
            mode: FrameMode::Default,
            flags: 0,
            target: factory_address,
            limits: FrameGasLimits {
                execution: DEPLOY_FRAME_EXEC_GAS,
                state: DEPLOY_FRAME_STATE_GAS,
            },
            value: U256::ZERO,
            data: deploy_calldata.clone(),
        });
        summaries.push(PreparedFrameSummary {
            index: idx,
            mode: FrameMode::Default,
            flags: 0,
            target: factory_address.to_checksum(None),
            value_wei: "0".to_owned(),
            calldata_bytes: deploy_calldata.len(),
            selector_hex: Some(format!("0x{}", hex::encode(FACTORY_DEPLOY_SELECTOR))),
            label: "First-use smart-account CREATE2 deployment".to_owned(),
        });
    }

    // 3. VERIFY frame authorizing execution & self-paid fees.
    let verify_idx = frames.len();
    let verify_data = b"VERIFY_PQ_FRAMES_V5".to_vec();
    frames.push(Eip8141Frame {
        mode: FrameMode::Verify,
        flags: VERIFY_APPROVAL_SCOPE_ALL,
        target: routing_address,
        limits: FrameGasLimits {
            execution: VERIFY_FRAME_EXEC_GAS,
            state: 0,
        },
        value: U256::ZERO,
        data: verify_data.clone(),
    });
    summaries.push(PreparedFrameSummary {
        index: verify_idx,
        mode: FrameMode::Verify,
        flags: VERIFY_APPROVAL_SCOPE_ALL,
        target: routing_address.to_checksum(None),
        value_wei: "0".to_owned(),
        calldata_bytes: verify_data.len(),
        selector_hex: None,
        label: "Verify LeanSPHINCS approval & self-paid fees".to_owned(),
    });

    // 4. Subsequent SENDER frames (optionally atomic-batched via EIP-8141 ATOMIC_BATCH_FLAG).
    for (call_idx, call) in calls.iter().enumerate() {
        let is_last = call_idx + 1 == calls.len();
        let flags = if atomic_batch && !is_last {
            EIP8141_ATOMIC_BATCH_FLAG
        } else {
            0
        };
        let selector_hex =
            (call.data.len() >= 4).then(|| format!("0x{}", hex::encode(&call.data[0..4])));
        let idx = frames.len();
        frames.push(Eip8141Frame {
            mode: FrameMode::Sender,
            flags,
            target: call.target,
            limits: FrameGasLimits {
                execution: SENDER_FRAME_EXEC_GAS,
                state: SENDER_FRAME_STATE_GAS,
            },
            value: call.value_wei,
            data: call.data.clone(),
        });
        summaries.push(PreparedFrameSummary {
            index: idx,
            mode: FrameMode::Sender,
            flags,
            target: call.target.to_checksum(None),
            value_wei: call.value_wei.to_string(),
            calldata_bytes: call.data.len(),
            selector_hex,
            label: call.label.clone(),
        });
    }

    let total_gas: u128 = frames
        .iter()
        .map(|f| u128::from(f.limits.execution).saturating_add(u128::from(f.limits.state)))
        .sum();
    let estimated_fee_ceiling_wei = total_gas.saturating_mul(max_fee_per_gas);
    if estimated_fee_ceiling_wei > max_fee_ceiling_wei {
        return Err(Failure::new(
            Code::Rejected,
            "Estimated PQ Frames fee ceiling exceeds caller maximum fee budget.",
            "frames fee_exceeds_ceiling",
        ));
    }

    let unsigned_tx = Eip8141FrameTx {
        chain_id,
        nonce,
        sender: routing_address,
        frames,
        max_fee_per_gas,
        max_priority_fee_per_gas,
        blob_versioned_hashes: Vec::new(),
    };
    let sig_hash = unsigned_tx.compute_sig_hash()?;
    let sig_hash_hex = format!("{sig_hash:#x}");

    let mut plan = PreparedFramesPlan {
        op_id: op_id.to_owned(),
        chain_id,
        frames_profile,
        protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
        routing_address: routing_address.to_checksum(None),
        authorized_pq_pubkey_hex: pubkey.to_hex(),
        authorized_pq_pubkey_fingerprint: pubkey.fingerprint_sha256(),
        account_deployed,
        includes_first_use_deployment,
        nonce,
        atomic_batch,
        fee_payer: routing_address.to_checksum(None),
        max_fee_per_gas_wei: max_fee_per_gas,
        max_priority_fee_per_gas_wei: max_priority_fee_per_gas,
        estimated_fee_ceiling_wei,
        max_fee_ceiling_wei,
        frame_summaries: summaries,
        unsigned_tx,
        sig_hash_hex,
        approved_intent_sha256: String::new(),
        honest_label: PQ_HONEST_SECURITY_LABEL.to_owned(),
    };
    plan.approved_intent_sha256 = compute_plan_intent_sha256(&plan)?;
    Ok(plan)
}

/// Canonical SHA-256 over the complete reviewable intent (every frame, routing address,
/// PQ pubkey, nonce, deployment flag, batching flag, fee ceiling, and EIP-8141 `sig_hash`).
pub fn compute_plan_intent_sha256(plan: &PreparedFramesPlan) -> Result<String, Failure> {
    let canonical = serde_json::to_vec(&json!({
        "opId": plan.op_id,
        "chainId": plan.chain_id,
        "framesProfile": plan.frames_profile,
        "protocolVersion": plan.protocol_version,
        "routingAddress": plan.routing_address,
        "authorizedPqPubkeyHex": plan.authorized_pq_pubkey_hex,
        "includesFirstUseDeployment": plan.includes_first_use_deployment,
        "nonce": plan.nonce,
        "atomicBatch": plan.atomic_batch,
        "feePayer": plan.fee_payer,
        "maxFeePerGasWei": plan.max_fee_per_gas_wei,
        "maxPriorityFeePerGasWei": plan.max_priority_fee_per_gas_wei,
        "estimatedFeeCeilingWei": plan.estimated_fee_ceiling_wei,
        "sigHashHex": plan.sig_hash_hex,
        "frameSummaries": plan.frame_summaries,
    }))
    .map_err(|_| Failure::internal("frames intent_sha256"))?;
    Ok(hex::encode(Sha256::digest(&canonical)))
}

fn parse_frame_receipt_statuses(receipt: &Value) -> Result<Vec<FrameReceiptStatus>, Failure> {
    let arr = receipt
        .get("frameReceipts")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            Failure::new(
                Code::Rejected,
                "EIP-8141 receipt missing required per-frame `frameReceipts` array.",
                "frames receipt_missing_per_frame",
            )
        })?;
    let mut statuses = Vec::with_capacity(arr.len());
    for item in arr {
        let code_u8 = if let Some(s) = item.get("status").and_then(Value::as_str) {
            let trimmed = s.strip_prefix("0x").unwrap_or(s);
            u8::from_str_radix(trimmed, 16).map_err(|_| {
                Failure::invalid_request("Malformed hex frame status.", "frames receipt_status")
            })?
        } else if let Some(n) = item.get("status").and_then(Value::as_u64) {
            u8::try_from(n).map_err(|_| {
                Failure::invalid_request("Out-of-range frame status.", "frames receipt_status")
            })?
        } else {
            return Err(Failure::invalid_request(
                "Missing status field in EIP-8141 frame receipt.",
                "frames receipt_status",
            ));
        };
        statuses.push(FrameReceiptStatus::from_code(code_u8)?);
    }
    Ok(statuses)
}

fn validate_op_id(op_id: &str) -> Result<(), Failure> {
    if op_id.trim().is_empty()
        || op_id.len() > 54
        || !op_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Failure::invalid_request(
            "Invalid PQ Frames operation ID (must be 1..=54 ASCII [A-Za-z0-9_-]).",
            "frames invalid_op_id",
        ));
    }
    Ok(())
}

fn parse_hex_u64(raw: &str, place: &'static str) -> Result<u64, Failure> {
    let trimmed = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(trimmed, 16).map_err(|_| Failure::network(place))
}

fn parse_hex_u128(raw: &str, place: &'static str) -> Result<u128, Failure> {
    let trimmed = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    if trimmed.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(trimmed, 16).map_err(|_| Failure::network(place))
}

fn decode_hex_32(raw: &str) -> Result<[u8; 32], Failure> {
    let trimmed = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    let bytes = hex::decode(trimmed)
        .map_err(|_| Failure::invalid_request("Invalid 32-byte hex public key.", "pq pubkey"))?;
    bytes
        .try_into()
        .map_err(|_| Failure::invalid_request("PQ public key must be 32 bytes.", "pq pubkey"))
}

// Minimal RFC 4648 base64 codec matching `privacy_pools.rs` (zero extra deps).
const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHABET[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHABET[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks_exact(4) {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &c) in chunk.iter().enumerate() {
            if c == b'=' {
                pad += 1;
                vals[i] = 0;
            } else {
                vals[i] = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
            }
        }
        let triple = (u32::from(vals[0]) << 18)
            | (u32::from(vals[1]) << 12)
            | (u32::from(vals[2]) << 6)
            | u32::from(vals[3]);
        out.push(((triple >> 16) & 0xFF) as u8);
        if pad < 2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if pad < 1 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Some(out)
}
