//! Brokered Post-Quantum `FramesAccountAdapter` (Stage C).
//!
//! Orchestrates smart-account `CREATE2` prediction, on-chain deployment detection,
//! automatic first-use deployment frame insertion, EIP-8141 (`0x06`) encoding &
//! `LeanSPHINCS` (`PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`) signing, `CSW2`
//! `PqTxJournal` nonce reservation + intent pinning, and per-frame receipt reconciliation.
//! 100% of RPC traffic routes strictly through Cloak's shared Rust [`PrivacyPoolsBroker`].

use std::collections::BTreeMap;

use alloy::primitives::{Address, B256, U256, keccak256};
use cloak_lean_interop::{
    daisugi_rlp::{
        DaisugiFrame, DaisugiFrameSignature, DaisugiFrameTx, DaisugiMempoolWrapper,
        DaisugiWrapperContent, FRAME_MODE_DEFAULT, FRAME_MODE_SENDER, FRAME_MODE_VERIFY,
    },
    envelope::DependencyTriple,
};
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
        SignatureScheme, TaggedSignature, compute_daisugi_create2_address, daisugi_demo_manifest,
        encode_daisugi_deploy_calldata, interpret_frame_receipts,
    },
    privacy_pools::{
        BrokerHttpRequest, BrokerRole, PrivacyPoolsBroker, base64_decode, base64_encode,
    },
    protocol::{Code, Failure},
};

/// Deterministic init-code hash for the pinned Daisugi `LeanSPHINCS` proxy account.
pub fn daisugi_account_init_code_hash() -> B256 {
    let mut preimage = Vec::with_capacity(64);
    preimage.extend_from_slice(b"CLOAK_DAISUGI_LEAN_SPHINCS_PROXY_V5:");
    preimage.extend_from_slice(DAISUGI_NATIVE_IMPLEMENTATION.as_bytes());
    keccak256(&preimage)
}

const PROOF_FRAME_EXEC_GAS: u64 = 500_000;
const DEPLOY_FRAME_EXEC_GAS: u64 = 400_000;
const DEPLOY_FRAME_STATE_GAS: u64 = 100_000;
const VERIFY_FRAME_EXEC_GAS: u64 = 250_000;
const SENDER_FRAME_EXEC_GAS: u64 = 150_000;
const SENDER_FRAME_STATE_GAS: u64 = 50_000;
const VERIFY_APPROVAL_SCOPE_ALL: u8 = 0x03;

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
    #[serde(default)]
    pub nonce_keys: Vec<String>,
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

impl PreparedFramesPlan {
    pub fn with_nonce_keys(mut self, nonce_keys: &[[u8; 32]]) -> Result<Self, Failure> {
        self.nonce_keys = nonce_keys
            .iter()
            .map(|k| format!("0x{}", hex::encode(k)))
            .collect();
        self.approved_intent_sha256 = compute_plan_intent_sha256(&self)?;
        Ok(self)
    }
}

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
            .rpc_call_string(&format!("{}_code", req.op_id), "eth_getCode", json!([routing_hex, "latest"]))
            .await?;
        let account_deployed = code_hex != "0x" && code_hex.len() > 2;

        let nonce_hex = self
            .rpc_call_string(
                &format!("{}_nonce", req.op_id),
                "eth_getTransactionCount",
                json!([routing_hex, "pending"]),
            )
            .await?;
        let nonce = parse_hex_u128(&nonce_hex, "frames nonce")? as u64;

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

    fn validate_authorized_plan(
        &self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
        require_daisugi: bool,
    ) -> Result<String, Failure> {
        if require_daisugi
            && (self.frames_profile != FramesProfile::DaisugiDemo
                || plan.frames_profile != FramesProfile::DaisugiDemo)
        {
            return Err(Failure::rejected(
                "Daisugi submission is only valid under FramesProfile::DaisugiDemo.",
                "frames profile_chain_mismatch",
            ));
        }
        if !auth.owner_authenticated {
            return Err(Failure::rejected(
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
            return Err(Failure::rejected(
                "Prepared plan chain_id or Frames profile does not match adapter configuration.",
                "frames profile_chain_mismatch",
            ));
        }
        if plan.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION {
            return Err(Failure::rejected(
                "Prepared plan PROTOCOL_VERSION does not match pinned leanVM build.",
                "pq signer protocol_mismatch",
            ));
        }
        let recomputed_intent = compute_plan_intent_sha256(plan)?;
        if recomputed_intent != plan.approved_intent_sha256
            || auth.reviewed_intent_sha256 != plan.approved_intent_sha256
        {
            return Err(Failure::rejected(
                "Prepared PQ Frames intent differs from owner-reviewed intent SHA-256; renewed review required.",
                "pq journal intent_changed_review_required",
            ));
        }
        Ok(recomputed_intent)
    }

    fn reserve_plan_nonce(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
    ) -> Result<(), Failure> {
        self.journal.reserve_nonce(
            &plan.op_id,
            plan.chain_id,
            plan.frames_profile,
            plan.protocol_version,
            &plan.routing_address,
            plan.nonce,
            &plan.approved_intent_sha256,
            auth.now_unix,
        )
    }

    fn abort_on_err<T>(&mut self, op_id: &str, res: Result<T, Failure>) -> Result<T, Failure> {
        res.inspect_err(|_| {
            let _ = self.journal.abort_rejected(op_id);
        })
    }

    fn sign_and_verify_or_abort(
        &mut self,
        op_id: &str,
        digest: &[u8; 32],
    ) -> Result<TaggedSignature, Failure> {
        let expected_scheme = SignatureScheme::pinned_lean_sphincs();
        let tagged = self.abort_on_err(op_id, self.signer.sign_digest(digest, &expected_scheme))?;
        if tagged.signature_bytes.len() != LEAN_SPHINCS_SIGNATURE_LEN {
            let _ = self.journal.abort_rejected(op_id);
            return Err(Failure::internal("lean_sphincs sig_len"));
        }
        let verified = self.abort_on_err(op_id, self.signer.verify_digest(digest, &tagged))?;
        if !verified {
            let _ = self.journal.abort_rejected(op_id);
            return Err(Failure::internal("lean_sphincs pre_broadcast_verify"));
        }
        Ok(tagged)
    }

    #[allow(clippy::too_many_arguments)]
    async fn broadcast_and_record(
        &mut self,
        plan: &PreparedFramesPlan,
        recomputed_intent: &str,
        rpc_op_suffix: &str,
        rpc_method: &str,
        raw_tx_hex: String,
        canonical_tx_hash: String,
        accepted_alt_tx_hash: Option<&str>,
        sig_hash_hex: String,
        signature_len: usize,
    ) -> Result<SubmittedFramesTx, Failure> {
        self.journal
            .record_attempt(&plan.op_id, recomputed_intent, &canonical_tx_hash)?;
        let rpc_res = match self
            .rpc_call_string(
                &format!("{}_{rpc_op_suffix}", plan.op_id),
                rpc_method,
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
            let matches_canonical = rpc_res.eq_ignore_ascii_case(&canonical_tx_hash);
            let matches_alt = accepted_alt_tx_hash
                .is_some_and(|alt| rpc_res.eq_ignore_ascii_case(alt));
            if !matches_canonical && !matches_alt {
                // Keep the journal in `Submitted` with `canonical_tx_hash` so operators can
                // safely reconcile on-chain without risking double-signing.
                return Err(Failure::new(
                    Code::Network,
                    "The RPC endpoint returned a transaction hash that disagrees with the locally computed EIP-8141 canonical hash.",
                    "frames hash_mismatch",
                ));
            }
            if !matches_canonical {
                self.journal
                    .record_attempt(&plan.op_id, recomputed_intent, &rpc_res)?;
            }
            rpc_res
        } else {
            return Err(Failure::new(
                Code::Network,
                "The RPC endpoint returned an invalid transaction hash for the EIP-8141 submission.",
                "frames invalid_tx_hash",
            ));
        };
        Ok(SubmittedFramesTx {
            op_id: plan.op_id.clone(),
            tx_hash: final_tx_hash,
            sig_hash: sig_hash_hex,
            raw_tx_hex,
            signature_len,
            nonce: plan.nonce,
            includes_first_use_deployment: plan.includes_first_use_deployment,
        })
    }

    pub async fn authorize_and_submit(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
    ) -> Result<SubmittedFramesTx, Failure> {
        let recomputed_intent = self.validate_authorized_plan(plan, auth, false)?;
        let sig_hash = plan.unsigned_tx.compute_sig_hash()?;
        let sig_hash_hex = format!("{sig_hash:#x}");
        if sig_hash_hex != plan.sig_hash_hex {
            return Err(Failure::rejected(
                "Unsigned EIP-8141 transaction sig_hash drifted from prepared plan.",
                "pq journal intent_changed_review_required",
            ));
        }

        self.reserve_plan_nonce(plan, auth)?;
        let tagged = self.sign_and_verify_or_abort(&plan.op_id, &sig_hash.0)?;

        let mut signed_tx = plan.unsigned_tx.clone();
        if signed_tx.frames.first().is_none_or(|f| {
            f.mode != FrameMode::Proof || f.data.len() != 64 + LEAN_SPHINCS_SIGNATURE_LEN
        }) {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("frames missing_proof_frame"));
        }
        signed_tx.frames[0].data[64..].copy_from_slice(&tagged.signature_bytes);

        let post_embed = self.abort_on_err(&plan.op_id, signed_tx.compute_sig_hash())?;
        if post_embed != sig_hash {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("frames sig_hash_invariant"));
        }
        let raw_bytes = self.abort_on_err(&plan.op_id, signed_tx.encode_eip2718())?;
        let canonical_tx_hash =
            format!("{:#x}", self.abort_on_err(&plan.op_id, signed_tx.compute_tx_hash())?);
        let raw_envelope_hash = format!("{:#x}", keccak256(&raw_bytes));

        self.broadcast_and_record(
            plan,
            &recomputed_intent,
            "submit",
            "eth_sendRawTransaction",
            format!("0x{}", hex::encode(&raw_bytes)),
            canonical_tx_hash,
            Some(&raw_envelope_hash),
            sig_hash_hex,
            tagged.signature_bytes.len(),
        )
        .await
    }

    pub async fn reconcile(&mut self, op_id: &str) -> Result<ReconciledFramesReceipt, Failure> {
        self.reconcile_dual(op_id, None).await
    }

    /// Reconciles an EIP-8141 Frames receipt on the primary RPC and optionally cross-verifies
    /// `blockHash` and per-frame statuses against a secondary verifier RPC (failing closed on
    /// any disagreement).
    pub async fn reconcile_dual(
        &mut self,
        op_id: &str,
        secondary_rpc_url: Option<&str>,
    ) -> Result<ReconciledFramesReceipt, Failure> {
        validate_op_id(op_id)?;
        let entry = self.journal.get(op_id).cloned().ok_or_else(|| {
            Failure::rejected(
                "No persisted PQ Frames journal entry found for this operation.",
                "pq journal missing_entry",
            )
        })?;
        let tx_hash = entry.tx_hash.clone().ok_or_else(|| {
            Failure::rejected(
                "PQ Frames journal entry has not been submitted yet.",
                "pq journal not_submitted",
            )
        })?;

        let receipt = self
            .rpc_call_value(&format!("{op_id}_rcpt"), "eth_getTransactionReceipt", json!([tx_hash]))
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
        if let Some(sec_url) = secondary_rpc_url.map(str::trim).filter(|s| !s.is_empty()) {
            let sec_receipt = self
                .rpc_call_value_at(
                    sec_url,
                    &format!("{op_id}_rcpt2"),
                    "eth_getTransactionReceipt",
                    json!([tx_hash]),
                )
                .await?;
            if sec_receipt.is_null() {
                // Strict 2-of-2 dual-RPC quorum: do NOT collapse to 1-of-1 when secondary
                // has not indexed the receipt yet; return pending/inconclusive.
                return Ok(ReconciledFramesReceipt {
                    op_id: op_id.to_owned(),
                    tx_hash,
                    journal_status: entry.status,
                    outcome: None,
                    frame_statuses: Vec::new(),
                });
            }
            let sec_statuses = parse_frame_receipt_statuses(&sec_receipt)?;
            let primary_bh = receipt.get("blockHash").and_then(Value::as_str);
            let sec_bh = sec_receipt.get("blockHash").and_then(Value::as_str);
            if sec_statuses != frame_statuses
                || (primary_bh.is_some() || sec_bh.is_some()) && primary_bh != sec_bh
            {
                return Err(Failure::new(
                    Code::Network,
                    "Primary and secondary RPC endpoints disagreed on the EIP-8141 frame receipt.",
                    "frames dual_receipt_mismatch",
                ));
            }
        }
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
    pub async fn submit_daisugi_native_frame_tx(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
        nonce_keys: Vec<[u8; 32]>,
    ) -> Result<SubmittedFramesTx, Failure> {
        let recomputed_intent = self.validate_authorized_plan(plan, auth, true)?;
        verify_plan_nonce_keys(plan, &nonce_keys)?;
        let sender_arr: [u8; 20] = *self.signer.routing_address().as_ref();
        let (daisugi_frames, total_exec_gas) =
            map_plan_frames_to_daisugi(&plan.unsigned_tx.frames, sender_arr, true);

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
            return Err(Failure::rejected(
                "Computed Daisugi native frame total fee exceeds owner-approved maximum fee ceiling.",
                "frames fee_exceeds_ceiling",
            ));
        }
        let total_max_fee_wei = computed_total_fee
            .max(50_000_000_000_000_000u128.min(approved_ceiling))
            .min(approved_ceiling);

        self.reserve_plan_nonce(plan, auth)?;

        let mut daisugi_tx = DaisugiFrameTx {
            chain_id: plan.chain_id,
            nonce_keys: Some(nonce_keys),
            nonce: plan.nonce,
            sender: sender_arr,
            frames: daisugi_frames,
            signatures: vec![DaisugiFrameSignature {
                scheme: 0,
                signer: None,
                msg: Vec::new(),
                signature: vec![0u8; LEAN_SPHINCS_SIGNATURE_LEN],
            }],
            max_fee_per_gas: total_max_fee_wei,
            max_priority_fee_per_gas: prio_fee,
            blob_versioned_hashes: Vec::new(),
        };
        let sig_hash = daisugi_tx.compute_sig_hash();
        let tagged = self.sign_and_verify_or_abort(&plan.op_id, &sig_hash)?;
        daisugi_tx.signatures[0].signature = tagged.signature_bytes.clone();
        if daisugi_tx.compute_sig_hash() != sig_hash {
            let _ = self.journal.abort_rejected(&plan.op_id);
            return Err(Failure::internal("frames sig_hash_invariant"));
        }

        let raw_bytes = daisugi_tx.encode_eip2718(false);
        let raw_envelope_hash = format!("{:#x}", keccak256(&raw_bytes));
        self.broadcast_and_record(
            plan,
            &recomputed_intent,
            "submit",
            "eth_sendRawTransaction",
            format!("0x{}", hex::encode(&raw_bytes)),
            format!("0x{}", hex::encode(daisugi_tx.tx_hash())),
            Some(&raw_envelope_hash),
            format!("0x{}", hex::encode(sig_hash)),
            tagged.signature_bytes.len(),
        )
        .await
    }

    /// Unified Daisugi `devnet-0` (`Nethermind af50ed19`) EIP-8141 + EIP-8250 `nonce_keys` +
    /// EIP-8288 `MempoolWrapper` builder & brokered submitter (`eth_sendProofWrapper`).
    pub async fn submit_daisugi_proof_wrapper(
        &mut self,
        plan: &PreparedFramesPlan,
        auth: &OwnerFramesAuthorization,
        nonce_keys: Vec<[u8; 32]>,
    ) -> Result<SubmittedFramesTx, Failure> {
        let recomputed_intent = self.validate_authorized_plan(plan, auth, true)?;
        verify_plan_nonce_keys(plan, &nonce_keys)?;
        let approved_ceiling = if plan.max_fee_ceiling_wei > 0 {
            plan.max_fee_ceiling_wei
        } else {
            plan.estimated_fee_ceiling_wei
        };
        let total_gas: u128 = plan
            .unsigned_tx
            .frames
            .iter()
            .map(|f| u128::from(f.limits.execution).saturating_add(u128::from(f.limits.state)))
            .sum();
        let computed_total_fee = total_gas.saturating_mul(plan.max_fee_per_gas_wei);
        if computed_total_fee > approved_ceiling || plan.estimated_fee_ceiling_wei > approved_ceiling {
            return Err(Failure::rejected(
                "Computed Daisugi proof wrapper total fee exceeds owner-approved maximum fee ceiling.",
                "frames fee_exceeds_ceiling",
            ));
        }
        self.reserve_plan_nonce(plan, auth)?;

        let sender_arr: [u8; 20] = *self.signer.routing_address().as_ref();
        let pk_bytes = self.signer.public_key().0;
        let (exec_frames, _) =
            map_plan_frames_to_daisugi(&plan.unsigned_tx.frames, sender_arr, false);

        let frame_dep_triple = DependencyTriple {
            scheme: 0x10,
            data_hash: [0u8; 32],
            verification_key_hash: pk_bytes,
        };
        let mut all_frames = Vec::with_capacity(exec_frames.len() + 1);
        all_frames.push(DaisugiFrame::dep_verify(std::slice::from_ref(&frame_dep_triple)));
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
        let tagged = self.sign_and_verify_or_abort(&plan.op_id, &daisugi_sig_hash)?;

        let mut direct_witness = Vec::with_capacity(32 + tagged.signature_bytes.len());
        direct_witness.extend_from_slice(&pk_bytes);
        direct_witness.extend_from_slice(&tagged.signature_bytes);
        let inner_tx_hash = format!("0x{}", hex::encode(daisugi_tx.tx_hash()));
        let wrapper = DaisugiMempoolWrapper {
            transactions: vec![daisugi_tx],
            deps: vec![DependencyTriple {
                scheme: 0x10,
                data_hash: daisugi_sig_hash,
                verification_key_hash: pk_bytes,
            }],
            content: DaisugiWrapperContent::DirectWitnesses(vec![direct_witness]),
        };
        let wrapper_rlp = self.abort_on_err(
            &plan.op_id,
            wrapper
                .encode_rlp()
                .map_err(|_| Failure::internal("daisugi mempool wrapper encode")),
        )?;

        self.broadcast_and_record(
            plan,
            &recomputed_intent,
            "wrap",
            "eth_sendProofWrapper",
            format!("0x{}", hex::encode(&wrapper_rlp)),
            format!("{:#x}", keccak256(&wrapper_rlp)),
            Some(&inner_tx_hash),
            format!("0x{}", hex::encode(daisugi_sig_hash)),
            tagged.signature_bytes.len(),
        )
        .await
    }

    async fn rpc_call_value(
        &mut self,
        op_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, Failure> {
        let url = self.rpc_url.clone();
        self.rpc_call_value_at(&url, op_id, method, params).await
    }

    async fn rpc_call_value_at(
        &mut self,
        url: &str,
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
        let resp = self
            .broker
            .execute(&BrokerHttpRequest {
                role: BrokerRole::PpRpc,
                op_id: op_id.to_owned(),
                method: "POST".to_owned(),
                url: url.to_owned(),
                headers,
                body_base64: Some(base64_encode(&payload)),
            })
            .await?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(Failure::network("frames rpc http_status"));
        }
        let body = base64_decode(&resp.body_base64)
            .ok_or_else(|| Failure::network("frames rpc base64"))?;
        let parsed: Value =
            serde_json::from_slice(&body).map_err(|_| Failure::network("frames rpc json"))?;
        if let Some(err_obj) = parsed.get("error").filter(|e| !e.is_null()) {
            let msg = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if msg.contains("already known") || msg.contains("known transaction") {
                return Err(Failure::new(
                    Code::Network,
                    "Devnet RPC reported transaction already known; keeping journal entry Submitted for reconciliation.",
                    "frames rpc already_known",
                ));
            }
            return Err(Failure::rejected(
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
        self.rpc_call_value(op_id, method, params)
            .await?
            .as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| Failure::network("frames rpc string"))
    }
}

fn map_plan_frames_to_daisugi(
    frames: &[Eip8141Frame],
    sender_arr: [u8; 20],
    clamp_verify_gas: bool,
) -> (Vec<DaisugiFrame>, u64) {
    let mut out = Vec::new();
    let mut total_exec_gas = 0u64;
    for f in frames {
        let (mode, exec_gas, data) = match f.mode {
            FrameMode::Proof => continue,
            FrameMode::Default => (FRAME_MODE_DEFAULT, f.limits.execution, f.data.clone()),
            FrameMode::Verify => (
                FRAME_MODE_VERIFY,
                if clamp_verify_gas {
                    f.limits.execution.clamp(250_000, 450_000)
                } else {
                    f.limits.execution
                },
                Vec::new(),
            ),
            FrameMode::Sender => (FRAME_MODE_SENDER, f.limits.execution, f.data.clone()),
        };
        total_exec_gas = total_exec_gas.saturating_add(exec_gas);
        let target_arr: [u8; 20] = *f.target.as_ref();
        out.push(DaisugiFrame {
            mode,
            flags: f.flags,
            target: (target_arr != sender_arr).then_some(target_arr),
            execution_gas_limit: exec_gas,
            state_gas_limit: 0,
            value_wei: f.value.try_into().unwrap_or(u128::MAX),
            data,
        });
    }
    (out, total_exec_gas)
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
    let pk = PqPublicKey32(decode_hex_32(&req.authorized_pq_pubkey_hex)?);
    let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().expect("pinned verifier address");
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().expect("pinned factory address");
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
    let mut push_frame = |frame: Eip8141Frame, selector_hex: Option<String>, label: String| {
        summaries.push(PreparedFrameSummary {
            index: frames.len(),
            mode: frame.mode,
            flags: frame.flags,
            target: frame.target.to_checksum(None),
            value_wei: frame.value.to_string(),
            calldata_bytes: frame.data.len(),
            selector_hex,
            label,
        });
        frames.push(frame);
    };

    let mut proof_data = vec![0u8; 64 + LEAN_SPHINCS_SIGNATURE_LEN];
    proof_data[0..32].copy_from_slice(&pubkey.0);
    push_frame(
        Eip8141Frame {
            mode: FrameMode::Proof,
            flags: 0,
            target: verifier_address,
            limits: FrameGasLimits { execution: PROOF_FRAME_EXEC_GAS, state: 0 },
            value: U256::ZERO,
            data: proof_data,
        },
        None,
        "LeanSPHINCS PROOF frame (7,740B signature)".to_owned(),
    );

    let includes_first_use_deployment = !account_deployed;
    if includes_first_use_deployment {
        let salt = if frames_profile == FramesProfile::DaisugiDemo {
            B256::ZERO
        } else {
            keccak256(pubkey.0)
        };
        push_frame(
            Eip8141Frame {
                mode: FrameMode::Default,
                flags: 0,
                target: factory_address,
                limits: FrameGasLimits {
                    execution: DEPLOY_FRAME_EXEC_GAS,
                    state: DEPLOY_FRAME_STATE_GAS,
                },
                value: U256::ZERO,
                data: encode_daisugi_deploy_calldata(pubkey, salt).to_vec(),
            },
            Some(format!("0x{}", hex::encode(DAISUGI_FACTORY_DEPLOY_SELECTOR))),
            "First-use smart-account CREATE2 deployment".to_owned(),
        );
    }

    push_frame(
        Eip8141Frame {
            mode: FrameMode::Verify,
            flags: VERIFY_APPROVAL_SCOPE_ALL,
            target: routing_address,
            limits: FrameGasLimits { execution: VERIFY_FRAME_EXEC_GAS, state: 0 },
            value: U256::ZERO,
            data: b"VERIFY_PQ_FRAMES_V5".to_vec(),
        },
        None,
        "Verify LeanSPHINCS approval & self-paid fees".to_owned(),
    );

    for (call_idx, call) in calls.iter().enumerate() {
        let flags = if atomic_batch && call_idx + 1 < calls.len() {
            EIP8141_ATOMIC_BATCH_FLAG
        } else {
            0
        };
        let selector_hex =
            (call.data.len() >= 4).then(|| format!("0x{}", hex::encode(&call.data[0..4])));
        push_frame(
            Eip8141Frame {
                mode: FrameMode::Sender,
                flags,
                target: call.target,
                limits: FrameGasLimits {
                    execution: SENDER_FRAME_EXEC_GAS,
                    state: SENDER_FRAME_STATE_GAS,
                },
                value: call.value_wei,
                data: call.data.clone(),
            },
            selector_hex,
            call.label.clone(),
        );
    }

    let total_gas: u128 = frames
        .iter()
        .map(|f| u128::from(f.limits.execution).saturating_add(u128::from(f.limits.state)))
        .sum();
    let estimated_fee_ceiling_wei = total_gas.saturating_mul(max_fee_per_gas);
    if estimated_fee_ceiling_wei > max_fee_ceiling_wei {
        return Err(Failure::rejected(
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
    let sig_hash_hex = format!("{:#x}", unsigned_tx.compute_sig_hash()?);
    let routing_checksum = routing_address.to_checksum(None);

    let mut plan = PreparedFramesPlan {
        op_id: op_id.to_owned(),
        chain_id,
        frames_profile,
        protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
        routing_address: routing_checksum.clone(),
        authorized_pq_pubkey_hex: pubkey.to_hex(),
        authorized_pq_pubkey_fingerprint: pubkey.fingerprint_sha256(),
        account_deployed,
        includes_first_use_deployment,
        nonce,
        nonce_keys: Vec::new(),
        atomic_batch,
        fee_payer: routing_checksum,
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
        "nonceKeys": plan.nonce_keys,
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
            Failure::rejected(
                "EIP-8141 receipt missing required per-frame `frameReceipts` array.",
                "frames receipt_missing_per_frame",
            )
        })?;
    arr.iter()
        .map(|item| {
            let code_u8 = if let Some(s) = item.get("status").and_then(Value::as_str) {
                u8::from_str_radix(s.strip_prefix("0x").unwrap_or(s), 16).map_err(|_| {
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
            FrameReceiptStatus::from_code(code_u8)
        })
        .collect()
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

fn parse_hex_u128(raw: &str, place: &'static str) -> Result<u128, Failure> {
    let trimmed = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    if trimmed.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(trimmed, 16).map_err(|_| Failure::network(place))
}

fn verify_plan_nonce_keys(plan: &PreparedFramesPlan, nonce_keys: &[[u8; 32]]) -> Result<(), Failure> {
    let submitted: Vec<String> = nonce_keys
        .iter()
        .map(|k| format!("0x{}", hex::encode(k)))
        .collect();
    let matches = submitted.len() == plan.nonce_keys.len()
        && submitted
            .iter()
            .zip(&plan.nonce_keys)
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
    if !matches {
        return Err(Failure::rejected(
            "Submitted Daisugi nonce_keys differ from owner-approved plan nonce_keys; renewed review required.",
            "pq journal intent_changed_review_required",
        ));
    }
    Ok(())
}

fn decode_hex_32(raw: &str) -> Result<[u8; 32], Failure> {
    let trimmed = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    hex::decode(trimmed)
        .map_err(|_| Failure::invalid_request("Invalid 32-byte hex public key.", "pq pubkey"))?
        .try_into()
        .map_err(|_| Failure::invalid_request("PQ public key must be 32 bytes.", "pq pubkey"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_single_rpc(response_json: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response_json.len(),
                        response_json
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn nonce_keys_intent_binding_and_dual_rpc_quorum_and_already_known() {
        use crate::privacy_pools::BrokerPolicy;
        use std::time::Duration;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cloak-frames-unit-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let vault_key = [0x99u8; 32];

        let primary_rpc = spawn_single_rpc(
            r#"{"jsonrpc":"2.0","id":1,"result":{"blockHash":"0x1111111111111111111111111111111111111111111111111111111111111111","frameReceipts":[{"status":"0x1"}]}}"#,
        )
        .await;
        let secondary_null_rpc = spawn_single_rpc(r#"{"jsonrpc":"2.0","id":1,"result":null}"#).await;
        let already_known_rpc =
            spawn_single_rpc(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"already known"}}"#).await;

        let factory = Address::repeat_byte(0x11);
        let verifier = Address::repeat_byte(0x12);
        let signer = LeanSphincsAccountSigner::from_seed([0x42u8; 32], factory, B256::repeat_byte(0x22));
        let pubkey = signer.public_key();
        let plan = build_frames_plan(
            "op_nonce_bind",
            DAISUGI_DEVNET_CHAIN_ID,
            FramesProfile::DaisugiDemo,
            verifier,
            factory,
            signer.routing_address(),
            pubkey,
            true,
            0,
            10_000_000_000,
            1_000_000_000,
            u128::MAX,
            &[FramesActionCall {
                target: Address::repeat_byte(0x33),
                value_wei: U256::from(1u64),
                data: vec![],
                label: "call".into(),
            }],
            false,
        )
        .unwrap();
        let base_hash = plan.approved_intent_sha256.clone();
        let nk = [0xabu8; 32];
        let plan_with_nk = plan.clone().with_nonce_keys(&[nk]).unwrap();
        assert_ne!(plan_with_nk.approved_intent_sha256, base_hash);
        verify_plan_nonce_keys(&plan_with_nk, &[nk]).unwrap();
        assert!(verify_plan_nonce_keys(&plan_with_nk, &[[0xcdu8; 32]]).is_err());

        // Dual-RPC reconciliation must stay pending when secondary returns null.
        let mut policy = BrokerPolicy::new(Duration::from_secs(5));
        policy.allow_loopback_http_for_tests = true;
        policy.allow_url(BrokerRole::PpRpc, &primary_rpc).unwrap();
        policy.allow_url(BrokerRole::PpRpc, &secondary_null_rpc).unwrap();
        policy.allow_url(BrokerRole::PpRpc, &already_known_rpc).unwrap();
        let mut journal = PqTxJournal::open(&dir.join("dual"), DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
        let routing_hex = signer.routing_address().to_checksum(None);
        journal
            .reserve_nonce(
                "op_dual",
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                &routing_hex,
                0,
                "intent_1",
                1_700_000_000,
            )
            .unwrap();
        journal
            .record_attempt(
                "op_dual",
                "intent_1",
                "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            )
            .unwrap();
        let mut adapter = FramesAccountAdapter {
            chain_id: DAISUGI_DEVNET_CHAIN_ID,
            frames_profile: FramesProfile::DaisugiDemo,
            rpc_url: primary_rpc,
            verifier_address: verifier,
            factory_address: factory,
            signer,
            journal,
            broker: PrivacyPoolsBroker::new(policy.clone()),
        };
        let rec = adapter.reconcile_dual("op_dual", Some(&secondary_null_rpc)).await.unwrap();
        assert!(rec.outcome.is_none());
        assert_eq!(rec.journal_status, PqJournalEntryStatus::Submitted);

        // "already known" RPC response must NOT abort the Submitted journal entry.
        let mut adapter2 = FramesAccountAdapter {
            chain_id: DAISUGI_DEVNET_CHAIN_ID,
            frames_profile: FramesProfile::DaisugiDemo,
            rpc_url: already_known_rpc,
            verifier_address: verifier,
            factory_address: factory,
            signer: LeanSphincsAccountSigner::from_seed([0x42u8; 32], factory, B256::repeat_byte(0x22)),
            journal: PqTxJournal::open(&dir.join("ak"), DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap(),
            broker: PrivacyPoolsBroker::new(policy),
        };
        adapter2
            .journal
            .reserve_nonce(
                &plan.op_id,
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                &routing_hex,
                0,
                &plan.approved_intent_sha256,
                1_700_000_000,
            )
            .unwrap();
        let err = adapter2
            .broadcast_and_record(
                &plan,
                &plan.approved_intent_sha256,
                "submit",
                "eth_sendRawTransaction",
                "0x06".into(),
                "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                None,
                plan.sig_hash_hex.clone(),
                LEAN_SPHINCS_SIGNATURE_LEN,
            )
            .await
            .unwrap_err();
        assert!(matches!(err.code, Code::Network));
        assert_eq!(
            adapter2.journal.get(&plan.op_id).unwrap().status,
            PqJournalEntryStatus::Submitted
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
