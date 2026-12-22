//! Stateless FFI dispatchers for Private Funds domains (`aztec.*` and `zama.*`).

use std::path::PathBuf;

use chrono::Utc;
use cloak_core::app_platform::{DomainMcpCallContext, OwnerOnlyJournal};
use cloak_core::approval_contract::{ApprovalBindingV3, ApprovalStage};
use cloak_core::aztec_zktls_verifier::{
    AztecZkTlsScheme, ZkTlsVerifyConfig, ZkTlsVerifyInput, verify_zktls_proof,
};
use cloak_core::zama::{
    ZamaAccessGrantRequest, ZamaApprovalIntent, ZamaExecuteRequest, ZamaJournal, ZamaNetwork,
    ZamaPreparedTxSpec, ZamaProposalStatus, ZamaSignEip1559Request, ZamaSigningPosture,
    ZamaStageSignedOpRequest, ZamaTokenObserverPolicy, ZamaUserDecryptSignRequest,
    advance_unwrap_to_ready_to_finish, complete_unwrap_finalization, default_zama_journal_path,
    dismiss_zama_proposal_batch, dispatch_zama_mcp_tool, evaluate_zama_egress,
    execute_verified_zama_action, load_zama_journal_read_only, manage_zama_access_grant,
    mark_interrupted_ops_for_reconcile, mark_zama_operation_broadcast, persist_verified_wrapper,
    prepare_zama_approval_review, reconcile_zama_operation_receipt, reviewed_zama_deployment,
    sign_zama_eip1559_tx, sign_zama_user_decrypt_eip712, stage_zama_signed_operation,
    update_zama_proposal_status,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{JsonParams, McpCommonParams, ZamaNetParams, mcp_err, parse_corpus_pairs, resolve_dir};
use crate::{FfiError, FfiResult, parse_params, val};

pub(super) fn dispatch_aztec(op: &str, params: Value) -> FfiResult {
    match op {
        "aztec.verify_zktls_proof" => {
            let p = ffi_params!(params;
                scheme: AztecZkTlsScheme,
                session_id: String,
                intent_hash: String,
                nullifier_hash: String,
                fiat_currency: String,
                fiat_amount_minor: i64,
                proof_commitment: String,
                proof_payload_base64: String,
                #[serde(default)] allowed_nitro_pcr0_hex: Vec<String>,
                #[serde(default)] trusted_notary_pubkeys: Vec<String>,
                #[serde(default)] trusted_dkim_pubkeys: Vec<String>,
            );
            let cfg = ZkTlsVerifyConfig {
                allowed_nitro_pcr0_hex: p.allowed_nitro_pcr0_hex,
                trusted_notary_pubkeys: p.trusted_notary_pubkeys,
                trusted_dkim_pubkeys: p.trusted_dkim_pubkeys,
            };
            let input = ZkTlsVerifyInput {
                scheme: p.scheme,
                session_id: &p.session_id,
                intent_hash: &p.intent_hash,
                nullifier_hash: &p.nullifier_hash,
                fiat_currency: &p.fiat_currency,
                fiat_amount_minor: p.fiat_amount_minor,
                proof_commitment: &p.proof_commitment,
                proof_payload_base64: &p.proof_payload_base64,
                now: Utc::now(),
            };
            let verified = verify_zktls_proof(&input, &cfg)
                .map_err(|e| FfiError::new("zktls_verify_failed", e.to_string()))?;
            val(verified)
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported aztec op: {op}"),
        )),
    }
}

pub(super) fn dispatch_zama(op: &str, params: Value) -> FfiResult {
    let map_err = |e: cloak_core::zama::ZamaError| FfiError::new(e.code(), e.to_string());
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let now = Utc::now();
    match op {
        "zama.status" => {
            let net: ZamaNetParams = parse_params(params.clone())?;
            let (dir, profile, offline) = net.resolve();
            let network = jp
                .opt("network")
                .map(ZamaNetwork::parse)
                .transpose()
                .map_err(map_err)?
                .unwrap_or(ZamaNetwork::Sepolia);
            let egress = evaluate_zama_egress(
                profile,
                offline,
                net.tor.prefer_tor,
                net.tor.tor_socks_proxy.as_deref(),
                network,
                net.has_user_relayer_api_key,
            );
            Ok(json!({
                "egress": egress,
                "deployment": reviewed_zama_deployment(network),
                "journal": load_zama_journal_read_only(&dir).map_err(map_err)?,
                "mainnetAudited": cloak_core::zama::ZAMA_MAINNET_AUDITED,
            }))
        }
        "zama.verify_wrapper_result" => {
            let p = ffi_params!(params;
                network: String, underlying_token: String, registry_is_valid: bool,
                returned_wrapper: Option<String>, observer_policy: Option<ZamaTokenObserverPolicy>,
            );
            let network = ZamaNetwork::parse(&p.network).map_err(map_err)?;
            let (status, wrapper, observer, checked_at) = persist_verified_wrapper(
                &dir,
                network,
                &p.underlying_token,
                p.registry_is_valid,
                p.returned_wrapper.as_deref(),
                p.observer_policy,
                now,
            )
            .map_err(map_err)?;
            Ok(json!({
                "verificationStatus": status,
                "wrapperAddress": wrapper,
                "observerPolicy": observer,
                "checkedAt": checked_at,
            }))
        }
        "zama.mark_interrupted_reconcile" => {
            let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(&dir));
            let marked = journal
                .mutate(|j| Ok(mark_interrupted_ops_for_reconcile(j, now)))
                .map_err(|e| FfiError::new("zama_journal_error", e.to_string()))?;
            Ok(json!({ "markedCount": marked }))
        }
        "zama.advance_unwrap_ready" => {
            let out = advance_unwrap_to_ready_to_finish(
                &dir,
                jp.req_raw("opId")?,
                jp.req_raw("burntAmountHandle")?,
                now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.complete_unwrap" => {
            let out = complete_unwrap_finalization(
                &dir,
                jp.req_raw("opId")?,
                jp.opt("finalizeTxHash"),
                jp.bool("alreadyFinalizedOnchain", false),
                None,
                now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.prepare_approval_review" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: ZamaNetParams, intent: ZamaApprovalIntent,
                source_proposal_id: Option<String>, approving_principal_id: Uuid,
                approving_device_id: String, ttl_seconds: Option<i64>,
            );
            let (dir, profile, offline) = p.net.resolve();
            let out = prepare_zama_approval_review(
                &dir,
                profile,
                offline,
                p.net.tor.prefer_tor,
                p.net.tor.tor_socks_proxy.as_deref(),
                p.net.has_user_relayer_api_key,
                &p.intent,
                p.source_proposal_id.as_deref(),
                p.approving_principal_id,
                &p.approving_device_id,
                p.ttl_seconds.unwrap_or(300),
                now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.execute_verified_action" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: ZamaNetParams, #[serde(flatten)] req: ZamaExecuteRequest,
            );
            let (dir, profile, offline) = p.net.resolve();
            let out = execute_verified_zama_action(
                &dir,
                profile,
                offline,
                p.net.tor.prefer_tor,
                p.net.tor.tor_socks_proxy.as_deref(),
                p.net.has_user_relayer_api_key,
                p.req,
                now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.sign_eip1559_tx" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: ZamaNetParams,
                binding: ApprovalBindingV3, intent: ZamaApprovalIntent,
                source_proposal_id: Option<String>, private_key_hex: String,
                to: String, data_hex: String, #[serde(default)] value_wei: Option<String>,
                nonce: u64, gas_limit: u64, max_priority_fee_per_gas_wei: String,
                max_fee_per_gas_wei: String, #[serde(default)] prior_step_max_fee_wei: Option<String>,
                allowed_approve_token: Option<String>, prepared_txs: Vec<ZamaPreparedTxSpec>,
                tx_index: usize, #[serde(default)] expected_burnt_amount_handle: Option<String>,
                #[serde(default)] actual_cost_micro_usd: u64,
            );
            let (dir, profile, offline) = p.net.resolve();
            let posture = ZamaSigningPosture {
                profile,
                offline_enforced: offline,
                prefer_tor: p.net.tor.prefer_tor,
                tor_socks_proxy: p.net.tor.tor_socks_proxy.as_deref(),
                has_user_relayer_api_key: p.net.has_user_relayer_api_key,
            };
            let req = ZamaSignEip1559Request {
                binding: p.binding,
                intent: p.intent,
                source_proposal_id: p.source_proposal_id,
                private_key_hex: p.private_key_hex.into(),
                to: p.to,
                data_hex: p.data_hex,
                value_wei: p.value_wei.unwrap_or_else(|| "0".into()),
                nonce: p.nonce,
                gas_limit: p.gas_limit,
                max_priority_fee_per_gas_wei: p.max_priority_fee_per_gas_wei,
                max_fee_per_gas_wei: p.max_fee_per_gas_wei,
                prior_step_max_fee_wei: p.prior_step_max_fee_wei.unwrap_or_else(|| "0".into()),
                allowed_approve_token: p.allowed_approve_token,
                prepared_txs: p.prepared_txs,
                tx_index: p.tx_index,
                expected_burnt_amount_handle: p.expected_burnt_amount_handle,
                actual_cost_micro_usd: p.actual_cost_micro_usd,
            };
            val(sign_zama_eip1559_tx(&dir, posture, req, now).map_err(map_err)?)
        }
        "zama.sign_user_decrypt_eip712" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: ZamaNetParams,
                network: String, private_key_hex: String, authorized_wrapper: String,
                verifying_contract: String, public_key_hex: String,
                contract_addresses: Vec<String>, start_timestamp: u64, duration_days: u64,
            );
            let (dir, profile, offline) = p.net.resolve();
            let posture = ZamaSigningPosture {
                profile,
                offline_enforced: offline,
                prefer_tor: p.net.tor.prefer_tor,
                tor_socks_proxy: p.net.tor.tor_socks_proxy.as_deref(),
                has_user_relayer_api_key: p.net.has_user_relayer_api_key,
            };
            let req = ZamaUserDecryptSignRequest {
                network: ZamaNetwork::parse(&p.network).map_err(map_err)?,
                private_key_hex: p.private_key_hex.into(),
                authorized_wrapper: p.authorized_wrapper,
                verifying_contract: p.verifying_contract,
                public_key_hex: p.public_key_hex,
                contract_addresses: p.contract_addresses,
                start_timestamp: p.start_timestamp,
                duration_days: p.duration_days,
            };
            val(sign_zama_user_decrypt_eip712(&dir, posture, req).map_err(map_err)?)
        }
        "zama.stage_signed_operation" => {
            let req: ZamaStageSignedOpRequest = parse_params(params)?;
            val(stage_zama_signed_operation(&dir, req, now).map_err(map_err)?)
        }
        "zama.mark_operation_broadcast" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, op_id: String, tx_hash: String,
                stage: ApprovalStage, #[serde(default)] source_proposal_id: Option<String>,
            );
            let dir = resolve_dir(p.data_dir);
            val(mark_zama_operation_broadcast(
                &dir,
                &p.op_id,
                &p.tx_hash,
                p.stage,
                p.source_proposal_id.as_deref(),
                now,
            )
            .map_err(map_err)?)
        }
        "zama.reconcile_operation_receipt" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, op_id: String, tx_hash: String,
                receipt_succeeded: Option<bool>, block_number: Option<u64>,
            );
            let dir = resolve_dir(p.data_dir);
            val(reconcile_zama_operation_receipt(
                &dir,
                &p.op_id,
                &p.tx_hash,
                p.receipt_succeeded,
                p.block_number,
                now,
            )
            .map_err(map_err)?)
        }
        "zama.update_proposal_status" => {
            let status: ZamaProposalStatus = parse_params(jp.field("status")?)?;
            val(
                update_zama_proposal_status(&dir, jp.req_raw("proposalId")?, status)
                    .map_err(map_err)?,
            )
        }
        "zama.dismiss_proposal_batch" => {
            let dismissed =
                dismiss_zama_proposal_batch(&dir, jp.req_raw("batchId")?).map_err(map_err)?;
            Ok(json!({ "dismissedCount": dismissed }))
        }
        "zama.manage_access_grant" => {
            let req: ZamaAccessGrantRequest = parse_params(params)?;
            manage_zama_access_grant(&dir, req, now).map_err(map_err)
        }
        "zama.mcp_call" => {
            let p: McpCommonParams = parse_params(params)?;
            let (profile, offline) = p.resolve_strict_policy()?;
            let dir = resolve_dir(p.data_dir);
            let ctx = DomainMcpCallContext {
                caller_label: p.caller_label,
                is_remote: p.is_remote,
                security_profile: Some(profile),
                offline_session_enforced: offline,
                require_tor: None,
                tor_socks_port: p.tor_socks_port,
                tor_socks_unix_path: p.tor_socks_unix_path,
                private_terms: p.private_terms,
                private_corpus: parse_corpus_pairs(p.private_corpus),
            };
            dispatch_zama_mcp_tool(&dir, &p.name, &p.arguments, &ctx).map_err(mcp_err)
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported zama op: {op}"),
        )),
    }
}
