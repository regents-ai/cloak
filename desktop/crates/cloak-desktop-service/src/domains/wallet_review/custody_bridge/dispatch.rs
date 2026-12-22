//! Clear-sign broadcast dispatch, hardware signing, Zcash/EVM reconciliation,
//! and sidecar reply decoding helpers.

use std::collections::BTreeSet;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt as _;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::approval_contract::{
    ApprovalStage, ExecutionRevalidationInput, verify_approval_binding_for_execution,
};
use cloak_core::seal_exec::verify_backup_file;
use cloak_core::sidecar_integrity::{env_override_binary, locate_installed_sidecar};
use cloak_core::storage::reject_symlink_path;
use cloak_core::vault::is_valid_evm_address;
use serde_json::{Map, Value, json};
use uuid::Uuid;
use wallet_clear_sign_core::{
    AssetAmount, PrecisionProvenance, ReviewPlanV1, ReviewSemantics, TxObservation, TxStatus, U256,
    eip55_checksum, format_exact_decimal, parse_eip55_or_hex_address,
    types::UNCERTAIN_DISPATCH_MESSAGE,
};

use super::sidecar::{SupervisedSidecar, custody_slot_for_service, verify_resolved_sidecar_path};
use super::{
    BROADCAST_RPC_TIMEOUT, CustodyBridgeError, DEFAULT_RPC_TIMEOUT, LiveAttemptDispatchResult,
    LiveClearSignDispatchOutcome, LiveHardwareDevice, LiveStatusPoll, PREWARM_RPC_TIMEOUT,
    PrivacyPoolsReadiness, RailgunTokenBalance, RailgunWalletSnapshot, blocked,
    encode_erc20_addr_uint, extract_tx_hash_from_text, j_bool, j_nonempty, j_str, j_str_vec,
    parse_eip155_chain_id, proto_err, rej_err, require_nonzero_evm_addr,
};
use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::private_funds_policy::{
    PrivateClearSignPlan, PrivateFundsRailId,
};
use crate::domains::wallet_review::{is_pool_plan, is_zcash_plan};
use crate::ledger::{AttemptRecord, ClearSignActivityRecord, ProposalRecord};
use crate::service::{DesktopService, build_policy_snapshot};

impl DesktopService {
    fn preview_safe_tx(
        &self,
        safe_tx: &Value,
        expected_hash: Option<&str>,
        mismatch_msg: &str,
    ) -> Result<Value, CustodyBridgeError> {
        let preview = self.wallet_rpc("safeTxPreview", json!({ "safeTx": safe_tx }), false)?;
        if let Some(exp) = expected_hash.filter(|h| !h.is_empty())
            && !j_str(&preview, "safeTxHashHex").is_some_and(|got| got.eq_ignore_ascii_case(exp))
        {
            return Err(rej_err("rejected", mismatch_msg));
        }
        preview
            .get("binding")
            .cloned()
            .ok_or_else(|| proto_err("Sidecar safeTxPreview missing review binding."))
    }

    fn preview_eip1559_tx(
        &self,
        chain_id: u64,
        to: &str,
        value_wei: &str,
        data_hex: &str,
        from: Option<&str>,
        sec_profile: &str,
    ) -> Result<(Value, Value), CustodyBridgeError> {
        let mut tx = build_unsigned_eip1559_json(chain_id, to, value_wei, data_hex, from);
        let preview = self.wallet_rpc(
            "clearSignPreview",
            json!({ "tx": tx, "simulate": true, "securityProfile": sec_profile }),
            true,
        )?;
        if let Some(updated) = preview.get("tx").filter(|v| v.is_object()) {
            tx = updated.clone();
        }
        let binding = preview
            .get("binding")
            .cloned()
            .ok_or_else(|| proto_err("Sidecar clearSignPreview missing review binding."))?;
        Ok((tx, binding))
    }

    pub fn list_clear_sign_outcomes(&self) -> Vec<ClearSignActivityRecord> {
        self.wallet_lock()
            .ledger
            .list_clear_sign_outcomes(64)
            .unwrap_or_default()
    }

    pub fn record_clear_sign_outcome(
        &self,
        rec: &ClearSignActivityRecord,
    ) -> Result<(), ServiceError> {
        self.wallet_lock().ledger.upsert_clear_sign_outcome(rec)?;
        Ok(())
    }

    fn persist_clear_sign_dispatch_outcome(
        &self,
        plan: &PrivateClearSignPlan,
        outcome: &LiveClearSignDispatchOutcome,
    ) -> Result<(), ServiceError> {
        let tx_tag = outcome
            .tx_hash
            .as_deref()
            .map(|h| {
                let n = h.chars().count();
                if n > 18 {
                    let head: String = h.chars().take(10).collect();
                    let tail: String = h.chars().skip(n - 6).collect();
                    format!("{head}…{tail}")
                } else {
                    h.to_owned()
                }
            })
            .unwrap_or_else(|| "pending-hash".into());
        let typed = outcome.activity_outcome();
        let label = match outcome.stage.as_str() {
            "asp_screening_pending" => "Deposit screening pending",
            "failed" => "Failed before broadcast",
            _ => typed.label(),
        };
        self.record_clear_sign_outcome(&ClearSignActivityRecord {
            attempt_id: outcome.attempt_id.clone(),
            proposal_id: outcome.proposal_id.clone(),
            rail_key: format!("{:?}", plan.rail),
            headline: plan.headline.clone(),
            detail: format!("{tx_tag} · Chain {} · {label}", plan.chain_id),
            amount_display: plan.amount_display.clone(),
            outcome: typed,
            tx_hash: outcome.tx_hash.clone(),
            updated_at: Utc::now().to_rfc3339(),
        })
    }

    /// Record the attempt before sending. Once sent, retain the wallet's outcome even if the dialog closed.
    fn broadcast_wallet_op_durable(
        &self,
        plan: &PrivateClearSignPlan,
        ids: (&str, &str),
        rpc_op: &str,
        mut request: Value,
        pool_sidecar: Option<&SupervisedSidecar>,
        hardware_packets_hex: Vec<String>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let posture = self.custody_posture();
        if posture.locked {
            return Err(ServiceError::Locked(
                "Private Funds locked before custody broadcast.".into(),
            ));
        }
        if posture.network_blocked() {
            return Err(blocked(
                "Custody broadcast blocked in Local only or Offline Session.",
            ));
        }
        if !posture.tor_available {
            return Err(ServiceError::Worker(super::TOR_UNAVAILABLE_ERR.to_owned()));
        }
        if posture.sgen != plan.service_generation || posture.epoch != plan.policy_epoch {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: plan.revision,
                got_rev: plan.revision,
                expected_gen: posture.sgen,
                got_gen: plan.service_generation,
            });
        }
        if let Some(sidecar) = pool_sidecar
            && !sidecar.is_running()
        {
            return Err(blocked(
                "Wallet sidecar closed before broadcast. Prepare a fresh review.",
            ));
        }
        let (proposal_id, attempt_id) = ids;
        request["attemptId"] = json!(attempt_id);
        let revoke = rpc_op == "allowanceRevokeBroadcast";
        let mut outcome = LiveClearSignDispatchOutcome {
            pool_readiness: None,
            proposal_id: proposal_id.to_owned(),
            attempt_id: attempt_id.to_owned(),
            stage: "submitted".into(),
            tx_hash: None,
            receipt_verified: false,
            routed_via_tor: false,
            hardware_packets_hex,
            summary: String::new(),
        };
        self.persist_clear_sign_dispatch_outcome(plan, &outcome)?;
        let rpc_timeout = if matches!(rpc_op, "privacyPoolsExecute" | "send") {
            PREWARM_RPC_TIMEOUT
        } else {
            BROADCAST_RPC_TIMEOUT
        };
        let result = if let Some(sidecar) = pool_sidecar {
            request["op"] = json!(rpc_op);
            sidecar
                .call_request(rpc_op, request, None, rpc_timeout)
                .map(|(reply, _)| reply)
        } else {
            self.call_wallet_json(rpc_op, request, true, rpc_timeout)
        }
        .and_then(|resp| Self::apply_broadcast_reply(&mut outcome, plan, &resp));
        if let Err(err) = result {
            let refused = err.is_pre_broadcast();
            if !revoke && pool_sidecar.is_none() {
                outcome.stage = if refused { "failed" } else { "outcome_unknown" }.into();
                let persist_err = self
                    .persist_clear_sign_dispatch_outcome(plan, &outcome)
                    .err();
                let mut svc_err: ServiceError = err.into();
                if let Some(pe) = persist_err {
                    svc_err = ServiceError::Runtime(format!(
                        "{svc_err} (Additionally failed updating Activity record: {pe})"
                    ));
                }
                return Err(svc_err);
            }
            outcome.stage = if refused { "failed" } else { "outcome_unknown" }.into();
            outcome.summary = match err {
                CustodyBridgeError::SidecarRejected { code, message } if code == "network" => {
                    outcome.tx_hash = extract_tx_hash_from_text(&message);
                    format!("{UNCERTAIN_DISPATCH_MESSAGE} {message}")
                }
                err if refused => err.to_string(),
                _ => UNCERTAIN_DISPATCH_MESSAGE.to_owned(),
            };
        }
        if let Err(err) = self.persist_clear_sign_dispatch_outcome(plan, &outcome) {
            if !revoke && pool_sidecar.is_none() {
                return Err(err);
            }
            outcome
                .summary
                .push_str(&format!(" Could not update Activity. {err}"));
        }
        Ok(outcome)
    }

    fn sign_and_broadcast_built_tx(
        &self,
        plan: &PrivateClearSignPlan,
        ids: (&str, &str),
        rpc_op: &str,
        sec_profile: String,
        hw: (Option<&LiveHardwareDevice>, Option<&str>),
        payload: (Value, Value),
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let (tx_val, binding_val) = payload;
        let mut req = json!({
            "tx": tx_val,
            "binding": binding_val,
            "allowMainnet": plan.is_mainnet,
            "riskAcknowledged": true,
            "securityProfile": sec_profile,
        });
        let hw_packets = match self.maybe_sign_with_hardware(
            plan,
            ids,
            hw.0,
            hw.1,
            &req["binding"],
            (Some(&req["tx"]), None),
        )? {
            HardwareSignStep::ProceedSoftware => Vec::new(),
            HardwareSignStep::ProceedHardware {
                signature_hex,
                signer_address,
                packets_hex,
            } => {
                req["hardwareSignatureHex"] = json!(signature_hex);
                req["hardwareSignerAddress"] = json!(signer_address);
                packets_hex
            }
            HardwareSignStep::AwaitingSignature(outcome) => return Ok(outcome),
        };
        self.broadcast_wallet_op_durable(plan, ids, rpc_op, req, None, hw_packets)
    }

    /// Executes a staged `PrivateClearSignPlan` via the verified custody sidecar after fresh OS
    /// Owner Presence verification and `ApprovalBindingV3` revalidation (NEVER fabricates success!).
    /// For revokes, `Err` means nothing was sent. An uncertain broadcast returns `outcome_unknown`.
    pub fn dispatch_live_clear_sign_plan(
        &self,
        plan: &PrivateClearSignPlan,
        presence: &PresenceEvidence,
        acknowledgments: &BTreeSet<String>,
        hardware_device: Option<&LiveHardwareDevice>,
        hardware_signature_hex: Option<&str>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        self.dispatch_live_clear_sign_plan_ext(
            plan,
            presence,
            acknowledgments,
            hardware_device,
            hardware_signature_hex,
            None,
        )
    }

    /// Extended live Clear-Sign dispatcher supporting optional native OS P-256 `SafeWebAuthnSigner`
    /// EIP-1271 contract signing for `safe.v141.execTransaction`.
    pub fn dispatch_live_clear_sign_plan_ext(
        &self,
        plan: &PrivateClearSignPlan,
        presence: &PresenceEvidence,
        acknowledgments: &BTreeSet<String>,
        hardware_device: Option<&LiveHardwareDevice>,
        hardware_signature_hex: Option<&str>,
        safe_passkey_signer_addr: Option<&str>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let (live_gen, live_epoch) = self.verify_and_consume_presence(
            presence,
            "clear_sign_live_dispatch",
            &format!(
                "Authorized Clear-Sign live custody dispatch for {} rev {}.",
                plan.operation_kind, plan.revision
            ),
        )?;
        if plan.service_generation != live_gen || plan.policy_epoch != live_epoch {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: plan.revision,
                got_rev: plan.revision,
                expected_gen: live_gen,
                got_gen: plan.service_generation,
            });
        }
        let op = plan.operation_kind.as_str();
        let pool = plan.prepared_pool.as_deref();
        let railgun = plan.prepared_railgun.as_deref();
        if op.starts_with("ppv2.")
            || pool.is_some()
            || plan.rail == PrivateFundsRailId::PrivacyPoolsV2
        {
            Self::verify_bound_prepared_plan(
                plan,
                pool,
                pool.and_then(|p| p.binding.as_ref()),
                pool.map(|p| p.expires_at_unix),
                acknowledgments,
                pool.filter(|p| p.requires_ragequit_ack)
                    .map(|_| "ragequit_public_exit"),
                "Quote expired. Prepare a fresh review.",
            )?;
        } else if op.starts_with("railgun.") || railgun.is_some() {
            Self::verify_bound_prepared_plan(
                plan,
                railgun,
                railgun.and_then(|r| r.binding.as_ref()),
                railgun.map(|r| r.expires_at_unix),
                acknowledgments,
                None,
                "RAILGUN quote expired. Prepare a fresh review.",
            )?;
        }
        let (sec_profile, live_policy) = {
            let g = self.wallet_lock();
            (
                g.meta.security_profile.clone(),
                build_policy_snapshot(&g.meta)?,
            )
        };
        let proposal_id =
            crate::ledger::clear_sign_proposal_id(plan.revision, &plan.plan_jcs_sha256);
        let attempt_id = format!("att-pf-r{}-{}", plan.revision, Uuid::new_v4().simple());
        let expected_dest_prefix = format!("eip155:{}:", plan.chain_id);
        let bound_addr = plan
            .approval_binding
            .destination
            .strip_prefix(&expected_dest_prefix)
            .ok_or_else(|| {
                ServiceError::ApprovalRevalidation(
                    "Approval binding destination chain ID mismatches plan.".into(),
                )
            })?;
        let addr_matches = match (
            parse_eip55_or_hex_address(bound_addr),
            parse_eip55_or_hex_address(&plan.target_display),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => bound_addr.eq_ignore_ascii_case(&plan.target_display),
        };
        if !addr_matches {
            return Err(ServiceError::ApprovalRevalidation(
                "Approval binding destination address mismatches displayed target.".into(),
            ));
        }
        verify_approval_binding_for_execution(
            &plan.approval_binding,
            &ExecutionRevalidationInput {
                live_policy: &live_policy,
                expected_operation_kind: &plan.operation_kind,
                expected_stage: ApprovalStage::from_op_id(&plan.operation_kind),
                expected_destination: &plan.approval_binding.destination,
                live_artifact_or_args_sha256: &plan.plan_jcs_sha256,
                actual_cost_micro_usd: plan.requested_micro_usd.unwrap_or(0),
                expected_currency: if plan.requested_micro_usd.is_some() {
                    "USD"
                } else {
                    "UNVALUED"
                },
                now: Utc::now(),
            },
        )
        .map_err(|e| ServiceError::ApprovalRevalidation(e.to_string()))?;

        let ids = (proposal_id.as_str(), attempt_id.as_str());
        if op == "evm.allowance.revoke" {
            let spender = plan
                .decoded_call
                .as_ref()
                .ok_or_else(|| blocked("Missing decoded ERC-20 revoke intent."))?
                .counterparty
                .as_deref()
                .ok_or_else(|| blocked("Missing spender address for allowance revoke."))?;
            let payload = self.build_allowance_revoke(
                plan.chain_id,
                &plan.target_display,
                spender,
                &sec_profile,
            )?;
            self.sign_and_broadcast_built_tx(
                plan,
                ids,
                "allowanceRevokeBroadcast",
                sec_profile,
                (hardware_device, hardware_signature_hex),
                payload,
            )
        } else if op == "safe.v141.execTransaction" {
            let safe_tx = plan.safe_tx.as_ref().ok_or_else(|| {
                blocked("Missing Safe v1.4.1 transaction payload for live execution.")
            })?;
            if safe_tx.chain_id != plan.chain_id {
                return Err(blocked("Safe transaction chain ID mismatches plan."));
            }
            let safe_tx_val = serde_json::to_value(safe_tx)
                .map_err(|e| blocked(format!("Encode Safe tx: {e}")))?;
            let binding_val = self
                .preview_safe_tx(
                    &safe_tx_val,
                    plan.safe_hashes
                        .as_ref()
                        .map(|h| h.safe_tx_hash_hex.as_str()),
                    "Sidecar Safe EIP-712 hash mismatched locally verified clear-sign hash.",
                )
                .map_err(|err| match err {
                    CustodyBridgeError::SidecarRejected { message, .. } => blocked(message),
                    other => other.into(),
                })?;
            let mut hw_packets = Vec::new();
            let signatures = if hardware_device.is_none()
                && let Some(signer_contract) = safe_passkey_signer_addr
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let checked_signer = parse_eip55_or_hex_address(signer_contract)
                    .map_err(|e| ServiceError::ExecutionBlocked(format!("Passkey signer: {e}")))?;
                if checked_signer == [0u8; 20] {
                    return Err(ServiceError::ExecutionBlocked(
                        "SafeWebAuthnSigner contract address must be non-zero.".into(),
                    ));
                }
                let hash_hex = binding_val
                    .get("safeTxHashHex")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServiceError::Worker("Sidecar safeTxPreview missing safeTxHashHex.".into())
                    })?;
                let hash_bytes = hex::decode(hash_hex.trim_start_matches("0x"))
                    .ok()
                    .and_then(|b| <[u8; 32]>::try_from(b).ok())
                    .ok_or_else(|| {
                        ServiceError::Worker("Invalid 32-byte safeTxHashHex from sidecar.".into())
                    })?;
                let assertion = cloak_platform::passkey::sign_safe_tx_hash_with_passkey(
                    cloak_platform::passkey::DEFAULT_SAFE_PASSKEY_TAG,
                    hash_bytes,
                    &format!("Sign Gnosis Safe transaction for {}", plan.headline),
                )
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
                json!([{
                    "kind": "contract_eip1271",
                    "signer": eip55_checksum(&checked_signer),
                    "signatureDataHex": assertion.signature_data_hex,
                }])
            } else {
                match self.maybe_sign_with_hardware(
                    plan,
                    ids,
                    hardware_device,
                    hardware_signature_hex,
                    &binding_val,
                    (None, Some(&safe_tx_val)),
                )? {
                    HardwareSignStep::ProceedSoftware => json!([{ "kind": "local_wallet" }]),
                    HardwareSignStep::ProceedHardware {
                        signature_hex,
                        signer_address,
                        packets_hex,
                    } => {
                        hw_packets = packets_hex;
                        json!([{
                            "kind": "eoa",
                            "signer": signer_address,
                            "signatureHex": signature_hex,
                        }])
                    }
                    HardwareSignStep::AwaitingSignature(outcome) => return Ok(outcome),
                }
            };
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "safeTxExecute",
                json!({
                    "safeTx": safe_tx_val,
                    "binding": binding_val,
                    "signatures": signatures,
                    "allowMainnet": plan.is_mainnet,
                    "riskAcknowledged": true,
                    "securityProfile": sec_profile,
                }),
                None,
                hw_packets,
            )
        } else if let Some(pool) = pool {
            let sidecar = self.acquire_bound_wallet_sidecar(pool.binding.as_ref())?;
            let mut req = json!({
                "opId": pool.op_id,
                "planSha256": pool.plan_sha256,
                "ownerAuthenticated": true,
            });
            if pool.kind == "ragequit_public_exit" && pool.requires_ragequit_ack {
                req["explicitRagequitAck"] = json!(true);
            }
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "privacyPoolsExecute",
                req,
                Some(&sidecar),
                Vec::new(),
            )
        } else if plan.rail == PrivateFundsRailId::Seal || op.starts_with("seal.") {
            Err(blocked(
                "SEAL operations run only through the confined SEAL worker, never as raw EVM transactions.",
            ))
        } else if let Some(rg) = railgun {
            let sidecar = self.acquire_bound_wallet_sidecar(rg.binding.as_ref())?;
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "send",
                json!({ "quote": rg.quote_json }),
                Some(&sidecar),
                Vec::new(),
            )
        } else {
            let target = require_nonzero_evm_addr(&plan.target_display, "target EVM address")?;
            let value_wei = Some(plan.value_wei_dec.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("0");
            let data_hex = Some(plan.calldata_hex.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("0x");
            let payload = self.preview_eip1559_tx(
                plan.chain_id,
                &target,
                value_wei,
                data_hex,
                self.opened_wallet_address().as_deref(),
                &sec_profile,
            )?;
            self.sign_and_broadcast_built_tx(
                plan,
                ids,
                "eip1559SignAndBroadcast",
                sec_profile,
                (hardware_device, hardware_signature_hex),
                payload,
            )
        }
    }

    fn apply_broadcast_reply(
        outcome: &mut LiveClearSignDispatchOutcome,
        plan: &PrivateClearSignPlan,
        resp: &Value,
    ) -> Result<(), CustodyBridgeError> {
        if plan.prepared_railgun.is_some() {
            let first_tx = resp
                .get("transactions")
                .and_then(Value::as_array)
                .and_then(|arr| arr.iter().filter_map(Value::as_str).find(|s| !s.is_empty()))
                .map(str::to_owned);
            outcome.tx_hash = first_tx;
            outcome.routed_via_tor = true;
            if outcome.tx_hash.is_some() && resp.get("snapshot").is_some() {
                outcome.stage = "confirmed".to_owned();
                outcome.receipt_verified = true;
                outcome.summary = "RAILGUN transaction confirmed over isolated Tor.".to_owned();
            } else {
                outcome.stage = "outcome_unknown".to_owned();
                outcome.receipt_verified = false;
                outcome.summary = UNCERTAIN_DISPATCH_MESSAGE.to_owned();
            }
            return Ok(());
        }
        let raw_status = j_str(resp, "status")
            .unwrap_or_default()
            .to_ascii_lowercase();
        outcome.tx_hash = j_nonempty(resp, "txHash").map(str::to_owned);
        outcome.routed_via_tor = if plan.operation_kind.starts_with("ppv2.") {
            let isolated = resp
                .get("state")
                .and_then(|s| j_bool(s, "perTxTorIsolated"));
            let explicit = j_bool(resp, "routedViaTor");
            if isolated == Some(false) || explicit == Some(false) {
                return Err(proto_err(
                    "Refused Privacy Pools response reporting non-Tor routing.",
                ));
            }
            isolated.or(explicit).unwrap_or(false)
        } else if plan.chain_id != 31_337 {
            if j_bool(resp, "routedViaTor") != Some(true) {
                return Err(proto_err(
                    "Refused custody broadcast response missing verified Tor routing confirmation.",
                ));
            }
            true
        } else {
            j_bool(resp, "routedViaTor").unwrap_or(false)
        };
        let stage = match sidecar_stage(&raw_status) {
            "confirmed" if outcome.tx_hash.is_some() => "confirmed",
            s @ ("asp_screening_pending" | "submitted" | "reverted_with_fees" | "expired") => s,
            "failed" | "rejected" => "failed",
            _ => "outcome_unknown",
        };
        outcome.stage = stage.to_owned();
        if plan.prepared_pool.is_some() {
            let mut ready = PrivacyPoolsReadiness::from_state(&resp["state"], plan.chain_id)
                .map_err(|e| proto_err(e.to_string()))?;
            if matches!(stage, "submitted" | "outcome_unknown")
                && let Some(id) = j_nonempty(resp, "opId")
                && !ready.in_flight_op_ids.iter().any(|k| k == id)
            {
                ready.in_flight_op_ids.push(id.to_owned());
            }
            outcome.pool_readiness = Some(Box::new(ready));
        }
        outcome.receipt_verified = stage == "confirmed";
        outcome.summary = match stage {
            "asp_screening_pending" => "Wait for screening before spending this deposit.",
            "outcome_unknown" => UNCERTAIN_DISPATCH_MESSAGE,
            "failed" => "The wallet rejected the transaction.",
            _ => j_str(resp, "actionSummary").unwrap_or_else(|| outcome.activity_outcome().label()),
        }
        .to_owned();
        Ok(())
    }

    fn maybe_sign_with_hardware(
        &self,
        plan: &PrivateClearSignPlan,
        dispatch_ids: (&str, &str),
        hardware_device: Option<&LiveHardwareDevice>,
        hardware_signature_hex: Option<&str>,
        binding_val: &Value,
        payloads: (Option<&Value>, Option<&Value>),
    ) -> Result<HardwareSignStep, ServiceError> {
        let Some(hw) = hardware_device else {
            return Ok(HardwareSignStep::ProceedSoftware);
        };
        if !hw.version_allowed {
            return Err(blocked(format!(
                "Blocked hardware signer {} {} cannot be used.",
                hw.vendor, hw.model
            )));
        }
        let device_addr = payloads
            .0
            .and_then(|tv| j_nonempty(tv, "from"))
            .filter(|s| is_valid_evm_address(s))
            .map(str::to_owned)
            .or_else(|| self.opened_wallet_address())
            .ok_or_else(|| {
                blocked("Open or bind a hardware signer account address before USB Clear-Sign.")
            })?;
        let mut sig = hardware_signature_hex
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut req = json!({
            "deviceId": hw.device_id,
            "vendor": hw.vendor,
            "model": hw.model,
            "transport": hw.transport,
            "firmwareVersion": hw.firmware_version,
            "appVersion": hw.app_version,
            "accountIndex": 0,
            "deviceAddress": device_addr,
            "binding": binding_val,
            "executeOverUsb": sig.is_none(),
        });
        if let Some(tv) = payloads.0 {
            req["tx"] = tv.clone();
        }
        if let Some(stv) = payloads.1 {
            req["safeTx"] = stv.clone();
        }
        if let Some(ref s) = sig {
            req["signatureHex"] = json!(s);
        }
        let resp = self.call_wallet_json("hardwareSignTx", req, false, BROADCAST_RPC_TIMEOUT)?;
        let packets_hex = j_str_vec(&resp, "hidPacketsHex");
        sig = sig.or_else(|| {
            j_nonempty(&resp, "signatureHex")
                .or_else(|| j_nonempty(&resp, "verifiedSignatureHex"))
                .map(str::to_owned)
        });
        if let Some(signature_hex) = sig {
            Ok(HardwareSignStep::ProceedHardware {
                signature_hex,
                signer_address: device_addr,
                packets_hex,
            })
        } else {
            let outcome = LiveClearSignDispatchOutcome {
                pool_readiness: None,
                proposal_id: dispatch_ids.0.to_owned(),
                attempt_id: dispatch_ids.1.to_owned(),
                stage: "awaiting_hardware_signature".into(),
                tx_hash: None,
                receipt_verified: false,
                routed_via_tor: true,
                hardware_packets_hex: packets_hex,
                summary: format!(
                    "Prepared USB HID Clear-Sign packets for {} {}; confirm signature on hardware device before broadcast.",
                    hw.vendor, hw.model
                ),
            };
            self.persist_clear_sign_dispatch_outcome(plan, &outcome)?;
            Ok(HardwareSignStep::AwaitingSignature(outcome))
        }
    }

    /// Dispatches a Lock #2 authorized durable `AttemptRecord` to the verified attached custody
    /// sidecar in non-fixture production mode (NEVER holds `self.inner.lock()` across I/O!).
    pub(crate) fn dispatch_attempt_to_live_custody(
        &self,
        attempt: &AttemptRecord,
        rec: &ProposalRecord,
    ) -> LiveAttemptDispatchResult {
        let plan = &rec.plan;
        let rpc_res = if is_zcash_plan(plan) {
            self.call_zcash_op(
                "Broadcast",
                json!({
                    "attemptId": attempt.attempt_id,
                    "proposalId": plan.proposal_id,
                    "operationKind": plan.operation_kind,
                    "caip2": plan.chain_context.caip2,
                    "transactionIds": attempt.expected_tx_refs,
                }),
                true,
                BROADCAST_RPC_TIMEOUT,
            )
            .map_err(DispatchRpcError::Uncertain)
        } else {
            self.dispatch_wallet_attempt(attempt, rec)
        };
        match rpc_res {
            Ok(val) => interpret_live_dispatch_reply(attempt, plan, &val),
            Err(DispatchRpcError::PreBroadcast(CustodyBridgeError::TorRequired(msg)))
            | Err(DispatchRpcError::Uncertain(CustodyBridgeError::TorRequired(msg))) => {
                LiveAttemptDispatchResult::TorUnavailable(msg)
            }
            Err(DispatchRpcError::PreBroadcast(err)) => {
                LiveAttemptDispatchResult::FailedPreBroadcast(err.to_string())
            }
            Err(DispatchRpcError::Uncertain(err)) if err.is_pre_broadcast() => {
                let detail = match err {
                    CustodyBridgeError::NotStaged { detail, .. }
                    | CustodyBridgeError::IntegrityFailed(detail)
                    | CustodyBridgeError::PostureBlocked(detail) => detail,
                    CustodyBridgeError::SidecarRejected { code, message } => {
                        format!("{code}: {message}")
                    }
                    other => other.to_string(),
                };
                LiveAttemptDispatchResult::FailedPreBroadcast(detail)
            }
            Err(DispatchRpcError::Uncertain(CustodyBridgeError::SidecarRejected {
                code,
                message,
            })) => LiveAttemptDispatchResult::OutcomeUnknown(format!(
                "{UNCERTAIN_DISPATCH_MESSAGE} ({code}: {message})"
            )),
            Err(DispatchRpcError::Uncertain(_)) => {
                LiveAttemptDispatchResult::OutcomeUnknown(UNCERTAIN_DISPATCH_MESSAGE.to_owned())
            }
        }
    }

    fn dispatch_wallet_attempt(
        &self,
        attempt: &AttemptRecord,
        rec: &ProposalRecord,
    ) -> Result<Value, DispatchRpcError> {
        let plan = &rec.plan;
        let sec_profile = self.custody_posture().profile_wire;
        let opened_from = self.opened_wallet_address();
        let pre = DispatchRpcError::PreBroadcast;
        if matches!(plan.semantics, ReviewSemantics::PrivateMultiTx { .. }) {
            return Err(pre(proto_err(
                "A wallet-prepared plan or quote is required for private sends.",
            )));
        }
        let chain_id = require_eip155_chain_id(&plan.chain_context.caip2)?;
        let set_tx = |f: &mut Map<String, Value>, (tx, binding): (Value, Value)| {
            f.insert("tx".into(), tx);
            f.insert("binding".into(), binding);
        };
        let preview_eip1559 = |f: &mut Map<String, Value>,
                               to: &str,
                               val_wei: &str,
                               data: &str,
                               from: Option<&str>|
         -> Result<&'static str, DispatchRpcError> {
            let pair = self
                .preview_eip1559_tx(chain_id, to, val_wei, data, from, &sec_profile)
                .map_err(pre)?;
            set_tx(f, pair);
            Ok("eip1559SignAndBroadcast")
        };
        let mut fields = Map::from_iter([
            ("attemptId".into(), json!(attempt.attempt_id)),
            ("proposalId".into(), json!(rec.proposal_id)),
            ("planDigestSha256".into(), json!(rec.plan_digest)),
            ("operationKind".into(), json!(plan.operation_kind)),
            ("caip2".into(), json!(plan.chain_context.caip2)),
            (
                "allowMainnet".into(),
                json!(!plan.chain_context.network_class.is_test_environment()),
            ),
            ("riskAcknowledged".into(), json!(true)),
            ("securityProfile".into(), json!(sec_profile)),
        ]);
        if let Some(ref binding_json) = rec.decision_binding_json {
            fields.insert("approvalBindingJson".into(), json!(binding_json));
        }

        let op_name = match &plan.semantics {
            ReviewSemantics::EvmAllowanceChange {
                token_contract,
                spender_address,
                requested_allowance,
                ..
            } if requested_allowance.atomic_decimal.trim() == "0" => {
                let pair = self
                    .build_allowance_revoke(chain_id, token_contract, spender_address, &sec_profile)
                    .map_err(pre)?;
                set_tx(&mut fields, pair);
                fields.insert("token".into(), json!(token_contract));
                fields.insert("spender".into(), json!(spender_address));
                "allowanceRevokeBroadcast"
            }
            ReviewSemantics::EvmAllowanceChange {
                token_contract,
                spender_address,
                requested_allowance,
                ..
            } => {
                let data = encode_erc20_addr_uint(
                    "095ea7b3",
                    spender_address,
                    &requested_allowance.atomic_decimal,
                )
                .map_err(pre)?;
                preview_eip1559(
                    &mut fields,
                    token_contract,
                    "0",
                    &data,
                    opened_from.as_deref(),
                )?
            }
            ReviewSemantics::SafeBatchV141(safe) => {
                if safe.outer_operation == 1 && !safe.pinned_multisend_call_only {
                    return Err(pre(rej_err(
                        "rejected",
                        "Blocked Safe DELEGATECALL without pinned MultiSendCallOnly.",
                    )));
                }
                if safe.outer_operation != 0 {
                    return Err(pre(rej_err(
                        "invalid-request",
                        "Cannot dispatch Safe multi-send batch without raw calldata.",
                    )));
                }
                let safe_tx = json!({
                    "chainId": chain_id,
                    "safeAddress": safe.safe_address,
                    "to": safe.outer_target,
                    "valueWei": "0",
                    "dataHex": "0x",
                    "operation": safe.outer_operation,
                    "safeTxGas": "0",
                    "baseGas": "0",
                    "gasPrice": "0",
                    "gasToken": "0x0000000000000000000000000000000000000000",
                    "refundReceiver": "0x0000000000000000000000000000000000000000",
                    "nonce": safe.nonce,
                });
                let binding = self
                    .preview_safe_tx(
                        &safe_tx,
                        Some(&safe.safe_tx_hash_hex),
                        "Safe batch calldata/value is missing or hash mismatched.",
                    )
                    .map_err(pre)?;
                fields.insert("safeTx".into(), safe_tx);
                fields.insert("binding".into(), binding);
                fields.insert("signatures".into(), json!([{ "kind": "local_wallet" }]));
                fields.insert("safeAddress".into(), json!(safe.safe_address));
                fields.insert("safeTxHashHex".into(), json!(safe.safe_tx_hash_hex));
                fields.insert("nonce".into(), json!(safe.nonce));
                "safeTxExecute"
            }
            ReviewSemantics::PrivateMultiTx { .. } => unreachable!(),
            ReviewSemantics::EvmTransfer {
                from_address,
                to_address,
                token_contract,
                amount,
                ..
            } => {
                let from_ref = (!from_address.trim().is_empty())
                    .then_some(from_address.as_str())
                    .or(opened_from.as_deref());
                let (to_target, val_wei, data) = match token_contract.as_deref() {
                    Some(tok) if !tok.trim().is_empty() => (
                        tok.to_owned(),
                        "0".to_owned(),
                        encode_erc20_addr_uint("a9059cbb", to_address, &amount.atomic_decimal)
                            .map_err(pre)?,
                    ),
                    _ => (
                        to_address.clone(),
                        amount.atomic_decimal.clone(),
                        "0x".into(),
                    ),
                };
                fields.insert("to".into(), json!(to_address));
                fields.insert("token".into(), json!(token_contract));
                fields.insert("amountAtomic".into(), json!(amount.atomic_decimal));
                preview_eip1559(&mut fields, &to_target, &val_wei, &data, from_ref)?
            }
            ReviewSemantics::EvmUnknownCall {
                target_address,
                calldata_byte_len,
                value_amount,
                ..
            } => {
                if *calldata_byte_len > 0 {
                    return Err(pre(rej_err(
                        "invalid-request",
                        "Cannot dispatch EvmUnknownCall without full calldata bytes.",
                    )));
                }
                preview_eip1559(
                    &mut fields,
                    target_address,
                    &value_amount.atomic_decimal,
                    "0x",
                    opened_from.as_deref(),
                )?
            }
        };

        self.call_wallet_json(op_name, Value::Object(fields), true, BROADCAST_RPC_TIMEOUT)
            .map_err(DispatchRpcError::Uncertain)
    }

    pub fn reconcile_zcash_pending(
        &self,
        address: &str,
        ids: &[String],
    ) -> Result<Vec<String>, ServiceError> {
        let (reply, receipts, pending) = self.poll_zcash(Some(address), ids)?;
        let attempts = self.wallet_lock().ledger.list_attempts()?;
        for att in attempts
            .into_iter()
            .filter(|a| a.expected_tx_refs.iter().any(|id| ids.contains(id)))
        {
            let plan = self.wallet_lock().wallet_proposal(&att.proposal_id)?.plan;
            if is_zcash_plan(&plan)
                && let Some(poll) = zcash_attempt_status(&att, &plan, &reply, &receipts)
            {
                self.apply_observations_and_reconcile(
                    &att.attempt_id,
                    poll.observations,
                    poll.chain_instance,
                )?;
            }
        }
        Ok(pending)
    }

    fn poll_zcash(
        &self,
        address: Option<&str>,
        ids: &[String],
    ) -> Result<(Value, Vec<TxObservation>, Vec<String>), ServiceError> {
        let slot = custody_slot_for_service(self);
        let changed = || blocked("Refresh the open Zcash wallet.");
        let wallet = slot
            .zcash_opened
            .lock()
            .expect("Zcash session")
            .clone()
            .ok_or_else(changed)?;
        if ids.is_empty()
            || address.is_some_and(|a| {
                a != wallet.unified_address
                    || ids
                        .iter()
                        .any(|id| id.is_empty() || !wallet.pending_txids.contains(id))
            })
        {
            return Err(changed());
        }
        let (reply, instance) = self.call_zcash_op_with_id(
            "Reconcile",
            json!({ "transactionIds": ids }),
            true,
            DEFAULT_RPC_TIMEOUT,
        )?;
        if instance != wallet.instance_id || reply["routedViaTor"] == false {
            return Err(changed());
        }
        let mut receipts = zcash_observations(&reply);
        for row in reply["entries"].as_array().into_iter().flatten() {
            if let (Some(id), Some(status)) = (row["txHash"].as_str(), row["status"].as_str())
                && row["receiptVerified"] != false
                && status != "failed"
                && !receipts.iter().any(|tx| tx.tx_ref == id)
            {
                receipts.push(observed_tx(id, status, true));
            }
        }
        receipts.retain(|tx| ids.contains(&tx.tx_ref));
        let mut opened = slot.zcash_opened.lock().expect("Zcash session");
        let current = opened
            .as_mut()
            .filter(|w| {
                w.instance_id == instance
                    && w.wallet_id == wallet.wallet_id
                    && w.unified_address == wallet.unified_address
            })
            .ok_or_else(changed)?;
        current.pending_txids.retain(|id| {
            !receipts.iter().any(|tx| {
                tx.tx_ref == *id
                    && tx.receipt_verified
                    && matches!(
                        tx.status,
                        TxStatus::Confirmed | TxStatus::RevertedWithFees | TxStatus::Expired
                    )
            })
        });
        Ok((reply, receipts, current.pending_txids.clone()))
    }

    /// Queries the live custody sidecar for updated status on a previously dispatched attempt.
    pub(crate) fn query_live_attempt_status(
        &self,
        attempt: &AttemptRecord,
        plan: &ReviewPlanV1,
    ) -> Result<Option<LiveStatusPoll>, ServiceError> {
        if is_zcash_plan(plan) {
            let (reply, receipts, _) = self.poll_zcash(None, &attempt.expected_tx_refs)?;
            return Ok(zcash_attempt_status(attempt, plan, &reply, &receipts));
        }
        let pools = is_pool_plan(plan);
        let reply = if pools {
            let chain = parse_eip155_chain_id(&plan.chain_context.caip2)
                .ok_or_else(|| blocked("Missing Privacy Pools network."))?;
            let (state, wallet) =
                self.wallet_preview_op("privacyPoolsState", Some(chain), None, json!({}))?;
            let known = known_tx_refs(attempt);
            let Some(id) = state["inFlightOps"].as_array().and_then(|rows| {
                rows.iter().find_map(|row| {
                    let id = j_nonempty(row, "opId")?;
                    let hash = j_str(row, "txHash").unwrap_or_default();
                    (known.contains(&id.to_ascii_lowercase())
                        || known.contains(&hash.to_ascii_lowercase()))
                    .then_some(id)
                })
            }) else {
                return Ok(None);
            };
            let (state, _) = self.wallet_preview_op(
                "privacyPoolsReconcile",
                Some(chain),
                Some(wallet.session),
                json!({ "opId": id }),
            )?;
            if state["chainId"] != chain || state["perTxTorIsolated"] != true {
                return Ok(None);
            }
            state
        } else {
            self.wallet_rpc("activityHistory", json!({}), true)?
        };
        if let Some(observations) = extract_reconcile_observations(attempt, plan, &reply) {
            return Ok(Some(LiveStatusPoll {
                observations,
                chain_instance: j_str(&reply, "chainInstanceGen").map(str::to_owned),
            }));
        }
        if pools {
            return Ok(None);
        }
        match interpret_live_dispatch_reply(attempt, plan, &reply) {
            LiveAttemptDispatchResult::Observations {
                observations,
                chain_instance,
            } => Ok(Some(LiveStatusPoll {
                observations,
                chain_instance,
            })),
            _ => Ok(None),
        }
    }
}

enum HardwareSignStep {
    ProceedSoftware,
    ProceedHardware {
        signature_hex: String,
        signer_address: String,
        packets_hex: Vec<String>,
    },
    AwaitingSignature(LiveClearSignDispatchOutcome),
}

enum DispatchRpcError {
    PreBroadcast(CustodyBridgeError),
    Uncertain(CustodyBridgeError),
}

fn require_eip155_chain_id(caip2: &str) -> Result<u64, DispatchRpcError> {
    parse_eip155_chain_id(caip2).ok_or_else(|| {
        DispatchRpcError::PreBroadcast(rej_err(
            "invalid-request",
            format!("Invalid CAIP-2 EVM chain ID '{caip2}'."),
        ))
    })
}

fn build_unsigned_eip1559_json(
    chain_id: u64,
    to: &str,
    value_wei: &str,
    data_hex: &str,
    from: Option<&str>,
) -> Value {
    let mut tx = json!({
        "chainId": chain_id,
        "nonce": 0u64,
        "maxPriorityFeePerGasWei": "0",
        "maxFeePerGasWei": "0",
        "gasLimit": if data_hex == "0x" { 21_000u64 } else { 250_000u64 },
        "to": to,
        "valueWei": value_wei,
        "dataHex": data_hex,
    });
    if let Some(addr) = from.filter(|s| is_valid_evm_address(s)) {
        tx["from"] = json!(addr);
    }
    tx
}

pub(super) fn is_definitive_pre_broadcast_code(code: &str, message: &str) -> bool {
    let low_msg = message.to_ascii_lowercase();
    if low_msg.contains("outcome is unknown") || low_msg.contains("uncertain") {
        return false;
    }
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "invalid-request"
            | "invalid_request"
            | "invalid-secret"
            | "invalid-address"
            | "invalid-amount"
            | "view-only"
            | "insufficient-funds"
            | "wrong-chain"
            | "not-test-chain"
            | "rejected"
            | "spec-mismatch"
            | "non-zk-prototype-guard"
            | "incomplete-recovery"
            | "state-unreadable"
    )
}

pub(super) fn summarize_wallet_snapshot(snapshot: &Value) -> Option<String> {
    let mut parts = Vec::new();
    for (bucket, label) in [("private", "shielded"), ("public", "public")] {
        for item in snapshot
            .get(bucket)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(sym) = j_nonempty(item, "symbol").or_else(|| j_nonempty(item, "tokenSymbol"))
            else {
                continue;
            };
            let decimals = item
                .get("decimals")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .unwrap_or(18);
            let raw = j_nonempty(item, "available")
                .or_else(|| j_nonempty(item, "amount"))
                .or_else(|| j_nonempty(item, "balance"));
            let formatted = if let Some(r) = raw
                && let Ok(units) = U256::from_ascii_digits(r)
            {
                if units == U256::ZERO {
                    continue;
                }
                format_exact_decimal(units, decimals, true)
            } else if let Some(f) =
                j_nonempty(item, "formatted").filter(|s| !matches!(*s, "0" | "0.0"))
            {
                f.to_owned()
            } else {
                continue;
            };
            parts.push(format!("{formatted} {sym} ({label})"));
            if parts.len() >= 3 {
                return Some(parts.join(", "));
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub(super) fn railgun_token_meta(chain_id: u64, symbol: &str) -> Option<(&'static str, u8)> {
    match (chain_id, symbol.to_ascii_uppercase().as_str()) {
        (1, "USDC") => Some(("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", 6)),
        (1, "ETH" | "WETH") => Some(("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", 18)),
        (42_161, "USDC") => Some(("0xaf88d065e77c8cC2239327C5EDb3A432268e5831", 6)),
        (42_161, "ETH" | "WETH") => Some(("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1", 18)),
        (137, "USDC") => Some(("0x3c499c542cEF5E3811e1192ce70d8cC03d5c3359", 6)),
        (137, "POL" | "WPOL" | "ETH") => Some(("0x0d500B1d8E8eF31E21C99d1Db9A6444d3ADf1270", 18)),
        (11_155_111, "USDC") => Some(("0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", 6)),
        (11_155_111, "ETH" | "WETH") => Some(("0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14", 18)),
        _ => None,
    }
}

fn decode_railgun_balances(arr: Option<&Vec<Value>>, is_private: bool) -> Vec<RailgunTokenBalance> {
    let Some(items) = arr else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let symbol = j_nonempty(item, "symbol")?.to_owned();
            let decimals = item
                .get("decimals")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .unwrap_or(18);
            let fmt_raw = |key: &str| -> String {
                j_nonempty(item, key)
                    .and_then(|r| U256::from_ascii_digits(r).ok())
                    .map(|u| format_exact_decimal(u, decimals, true))
                    .unwrap_or_else(|| "0".into())
            };
            let available_decimal = if is_private {
                fmt_raw("available")
            } else {
                fmt_raw("amount")
            };
            let pending_decimal = if is_private {
                fmt_raw("pending")
            } else {
                "0".into()
            };
            Some(RailgunTokenBalance {
                symbol,
                decimals,
                available_decimal,
                pending_decimal,
            })
        })
        .collect()
}

pub(super) fn decode_railgun_snapshot(
    chain_id: u64,
    snap_val: &Value,
    notes_val: &Value,
) -> RailgunWalletSnapshot {
    let synced_block = snap_val.get("block").and_then(Value::as_u64).unwrap_or(0);
    let private_balances =
        decode_railgun_balances(snap_val.get("private").and_then(Value::as_array), true);
    let public_balances =
        decode_railgun_balances(snap_val.get("public").and_then(Value::as_array), false);
    let mut notes_total = 0usize;
    let mut notes_spendable = 0usize;
    let mut notes_poi_standby = 0usize;
    let mut notes_in_flight = 0usize;
    if let Some(notes) = notes_val.get("notes").and_then(Value::as_array) {
        for note in notes {
            let kind = note
                .pointer("/lockReason/kind")
                .and_then(Value::as_str)
                .unwrap_or("");
            if kind == "spent" {
                continue;
            }
            notes_total += 1;
            match kind {
                "spendable" => notes_spendable += 1,
                "poiStandby" => notes_poi_standby += 1,
                "inFlightBroadcast" => notes_in_flight += 1,
                _ => {}
            }
        }
    }
    RailgunWalletSnapshot {
        chain_id,
        synced_block,
        private_balances,
        public_balances,
        notes_total,
        notes_spendable,
        notes_poi_standby,
        notes_in_flight,
        artifacts: None,
    }
}

pub(super) fn is_pinned_sidecar_present(
    env_var: &str,
    names: &[&str],
    subdirs: &[&str],
    manifest: Option<&Path>,
) -> bool {
    let (Some(manifest), Some(found)) = (
        manifest,
        locate_installed_sidecar(env_var, names, subdirs, subdirs, &[], false),
    ) else {
        return false;
    };
    let env_ovr = env_override_binary(env_var);
    if env_ovr.as_deref() == Some(found.as_path()) && reject_symlink_path(&found).is_err() {
        return false;
    }
    verify_resolved_sidecar_path(found, Some(manifest), None, None).is_ok()
}

fn sidecar_stage(status: &str) -> &str {
    match status {
        "confirmed_on_chain" | "ragequit_confirmed" => "confirmed",
        "deposit_asp_screening_pending" => "asp_screening_pending",
        "broadcast"
        | "pending"
        | "awaiting_confirmation"
        | "in_flight"
        | "in_flight_submitted"
        | "ragequit_in_flight"
        | "ragequit_submitted"
        | "ragequit_public_exit_submitted" => "submitted",
        "reverted" | "deposit_reverted" | "reverted_on_chain" | "ragequit_reverted" => {
            "reverted_with_fees"
        }
        "expired_not_spent" | "deposit_dropped" | "dropped_on_chain" => "expired",
        other => other,
    }
}

fn map_status_str_to_tx(status_str: &str, has_hash: bool) -> (TxStatus, bool, &'static str) {
    match sidecar_stage(status_str) {
        "confirmed" | "mined" | "verified" | "settled" | "completed" if has_hash => (
            TxStatus::Confirmed,
            true,
            "Confirmed on chain (custody sidecar receipt verified).",
        ),
        "reverted_with_fees" | "failed" => (
            TxStatus::RevertedWithFees,
            true,
            "Transaction reverted on chain; network fee was charged.",
        ),
        "expired" => (
            TxStatus::Expired,
            true,
            "Transaction expired before block inclusion; no network fee was charged.",
        ),
        "reorged" | "reorged_missing" => (
            TxStatus::ReorgedMissing,
            false,
            "Previously confirmed receipt disappeared after a reorg.",
        ),
        "asp_screening_pending" => (
            TxStatus::AwaitingConfirmation,
            false,
            "Wait for screening before spending this deposit.",
        ),
        "submitted" => (
            TxStatus::Submitted,
            false,
            "Broadcast by custody sidecar; awaiting on-chain confirmation.",
        ),
        _ => (TxStatus::OutcomeUnknown, false, UNCERTAIN_DISPATCH_MESSAGE),
    }
}

fn parse_observed_fee(
    val: &Value,
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    zcash: bool,
) -> Option<AssetAmount> {
    let keys: &[&str] = if zcash {
        &["actualFeeZat", "feeZatoshis"]
    } else {
        &["actualFeeWei", "feeChargedWei"]
    };
    let atomic = keys.iter().find_map(|k| match val.get(*k)? {
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(s.clone())
        }
        Value::Number(n) if zcash => n.as_u64().map(|u| u.to_string()),
        _ => None,
    })?;
    let mut tpl = attempt
        .reserved_fee
        .clone()
        .or_else(|| plan.max_fees.first().cloned())
        .unwrap_or_else(|| {
            let (slip44, sym, dec) = if zcash {
                (133, "ZEC", 8)
            } else {
                (60, "ETH", 18)
            };
            AssetAmount {
                chain_ref: plan.chain_context.caip2.clone(),
                asset_id: format!("{}/slip44:{slip44}", plan.chain_context.caip2),
                display_symbol: Some(sym.into()),
                decimals: dec,
                atomic_decimal: "0".into(),
                precision: PrecisionProvenance::VerifiedOnChainMetadata,
            }
        });
    tpl.atomic_decimal = atomic;
    Some(tpl)
}

fn known_tx_refs(attempt: &AttemptRecord) -> BTreeSet<String> {
    attempt
        .expected_tx_refs
        .iter()
        .chain(attempt.tx_observations.iter().map(|o| &o.tx_ref))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .chain(
            attempt
                .last_error
                .as_deref()
                .and_then(extract_tx_hash_from_text),
        )
        .collect()
}

fn observed_tx(id: &str, status: &str, has_hash: bool) -> TxObservation {
    let (status, receipt_verified, message) = map_status_str_to_tx(status, has_hash);
    TxObservation {
        tx_ref: id.to_owned(),
        status,
        status_message: message.to_owned(),
        block_ref: None,
        fee_charged: None,
        principal_settled: status == TxStatus::Confirmed,
        receipt_verified,
    }
}

fn zcash_observations(reply: &Value) -> Vec<TxObservation> {
    let (mut obs, mut seen) = (Vec::new(), BTreeSet::new());
    for key in [
        "outcomeUnknown",
        "pending",
        "submitted",
        "confirmed",
        "expired",
    ] {
        for id in reply[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !id.is_empty() && seen.insert(id) {
                obs.push(observed_tx(id, key, true));
            }
        }
    }
    obs
}

fn zcash_attempt_status(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    reply: &Value,
    receipts: &[TxObservation],
) -> Option<LiveStatusPoll> {
    let mut observations: Vec<_> = receipts
        .iter()
        .filter(|tx| attempt.expected_tx_refs.contains(&tx.tx_ref))
        .cloned()
        .collect();
    if receipts.len() == 1
        && let [tx] = observations.as_mut_slice()
        && tx.status != TxStatus::Expired
    {
        tx.fee_charged = parse_observed_fee(reply, attempt, plan, true);
    }
    (!observations.is_empty()).then(|| LiveStatusPoll {
        observations,
        chain_instance: j_str(reply, "chainInstanceGen").map(str::to_owned),
    })
}

fn extract_reconcile_observations(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    reply: &Value,
) -> Option<Vec<TxObservation>> {
    let known = known_tx_refs(attempt);
    let (mut obs, mut seen) = (Vec::new(), BTreeSet::new());
    let ops = reply
        .get("inFlightOps")
        .unwrap_or(&reply["state"]["inFlightOps"]);
    for (pool, rows) in [(is_pool_plan(plan), &reply["entries"]), (true, ops)] {
        for row in rows.as_array().into_iter().flatten() {
            let hash = j_str(row, "txHash").unwrap_or_default().trim();
            let op = j_str(row, "opId").unwrap_or_default().trim();
            let matched = known.contains(&hash.to_ascii_lowercase())
                || if pool {
                    known.contains(&op.to_ascii_lowercase())
                } else {
                    j_nonempty(row, "id") == Some(attempt.attempt_id.as_str())
                };
            let id = if pool && hash.is_empty() { op } else { hash };
            if !matched || id.is_empty() || !seen.insert(id.to_ascii_lowercase()) {
                continue;
            }
            let status = j_str(row, "status")
                .unwrap_or("submitted")
                .to_ascii_lowercase();
            let mut tx = observed_tx(id, &status, !hash.is_empty());
            if tx.status != TxStatus::Expired {
                tx.fee_charged = parse_observed_fee(row, attempt, plan, false);
            }
            obs.push(tx);
        }
    }
    (!obs.is_empty()).then_some(obs)
}

fn interpret_live_dispatch_reply(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    val: &Value,
) -> LiveAttemptDispatchResult {
    let observed_instance = j_str(val, "chainInstanceGen").map(str::to_owned);
    if is_zcash_plan(plan) {
        let mut observations = zcash_observations(val);
        if !observations.is_empty() {
            if val["routedViaTor"] == false {
                return LiveAttemptDispatchResult::OutcomeUnknown(
                    UNCERTAIN_DISPATCH_MESSAGE.to_owned(),
                );
            }
            if let [tx] = observations.as_mut_slice()
                && tx.status != TxStatus::Expired
            {
                tx.fee_charged = parse_observed_fee(val, attempt, plan, true);
            }
            return LiveAttemptDispatchResult::Observations {
                observations,
                chain_instance: observed_instance,
            };
        }
    }

    let clearnet = j_bool(val, "routedViaTor") == Some(false)
        || val.get("state").and_then(|s| j_bool(s, "perTxTorIsolated")) == Some(false);
    if clearnet {
        return match j_nonempty(val, "txHash") {
            Some(h) => LiveAttemptDispatchResult::OutcomeUnknown(format!(
                "Sidecar reported non-Tor routing for {h}; holds retained pending inspection."
            )),
            None => LiveAttemptDispatchResult::FailedPreBroadcast(
                "Sidecar reported non-Tor routing.".into(),
            ),
        };
    }

    let status_str = j_str(val, "status")
        .unwrap_or("submitted")
        .to_ascii_lowercase();
    if matches!(status_str.as_str(), "failed" | "rejected") {
        let reason = j_str(val, "reason")
            .or_else(|| j_str(val, "actionSummary"))
            .unwrap_or("Custody sidecar rejected execution before broadcast.");
        return LiveAttemptDispatchResult::FailedPreBroadcast(reason.to_owned());
    }

    let mut tx_refs: Vec<String> = j_nonempty(val, "txHash")
        .map(str::to_owned)
        .into_iter()
        .collect();
    for h in j_str_vec(val, "transactions") {
        if !h.is_empty() && !tx_refs.iter().any(|e| e == &h) {
            tx_refs.push(h);
        }
    }
    if tx_refs.is_empty() {
        return LiveAttemptDispatchResult::OutcomeUnknown(UNCERTAIN_DISPATCH_MESSAGE.to_owned());
    }
    let per_tx_fee = (map_status_str_to_tx(&status_str, true).0 != TxStatus::Expired
        && tx_refs.len() == 1)
        .then(|| parse_observed_fee(val, attempt, plan, false))
        .flatten();
    let block_ref = val
        .get("blockRef")
        .or_else(|| val.get("blockNumber"))
        .map(|b| match b {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });
    let observations = tx_refs
        .into_iter()
        .map(|tx_ref| {
            let mut tx = observed_tx(&tx_ref, &status_str, true);
            tx.block_ref = block_ref.clone();
            tx.fee_charged = per_tx_fee.clone();
            tx
        })
        .collect();
    LiveAttemptDispatchResult::Observations {
        observations,
        chain_instance: observed_instance,
    }
}

pub(super) fn has_verified_seal_backup(data_dir: &Path) -> bool {
    ["seal-sepolia-dev", "seal-sepolia", "seal", ""]
        .into_iter()
        .flat_map(|sub| {
            let d = if sub.is_empty() {
                data_dir.to_path_buf()
            } else {
                data_dir.join(sub)
            };
            [
                d.join("seal-sepolia-backup.json"),
                d.join("seal-sepolia.cloakseal"),
            ]
        })
        .any(|p| {
            reject_symlink_path(&p).is_ok()
                && fs::symlink_metadata(&p)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file())
                && verify_backup_file(&p.to_string_lossy()).is_ok_and(|r| {
                    u32::from_str_radix(&r.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0)
                })
        })
}

pub(super) fn probe_gnosis_vpn_daemon_socket(data_dir: &Path) -> bool {
    #[cfg(unix)]
    {
        [
            data_dir.join("gnosis-vpn/gnosis_vpn.sock"),
            PathBuf::from("/var/run/gnosis_vpn.sock"),
        ]
        .iter()
        .any(|p| {
            reject_symlink_path(p).is_ok()
                && fs::symlink_metadata(p)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_socket())
                && UnixStream::connect(p).is_ok()
        })
    }
    #[cfg(not(unix))]
    {
        let _ = data_dir;
        false
    }
}
