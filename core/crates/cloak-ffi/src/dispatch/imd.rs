//! IMD (Inference Markets / Paid Research) FFI dispatch submodule extracted from `dispatch.rs`.

use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::SecurityProfile;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    JsonParams, async_val, default_true, effective_regents_policy, ffi_runtime, mcp_err,
    resolve_dir,
};
use crate::{FfiError, FfiResult, b64_decode, parse_params, val};

fn imd_err(e: cloak_core::imd::client::ImdClientError) -> FfiError {
    match &e {
        cloak_core::imd::client::ImdClientError::RateLimited {
            retry_after_rfc3339,
            ..
        } => FfiError::new(
            format!("imd_rate_limited:{retry_after_rfc3339}"),
            e.to_string(),
        ),
        cloak_core::imd::client::ImdClientError::UnsupportedProtocol(v) => {
            FfiError::new(format!("imd_unsupported_protocol:{v}"), e.to_string())
        }
        _ => FfiError::new(e.code(), e.to_string()),
    }
}

fn imd_wallet_err(e: cloak_core::imd::wallet::ImdWalletError) -> FfiError {
    use cloak_core::imd::journal::ImdJournalError;
    use cloak_core::imd::wallet::ImdWalletError;
    let code = match &e {
        ImdWalletError::Blocked(_) => "imd_blocked",
        ImdWalletError::WalletAlreadyExists => "imd_wallet_exists",
        ImdWalletError::WalletNotConfigured => "imd_wallet_missing",
        ImdWalletError::Journal(ImdJournalError::Permit2ChangeBlockedWhileUncertain) => {
            "imd_permit2_locked"
        }
        ImdWalletError::Journal(ImdJournalError::MainnetOptInRequired) => "imd_mainnet_opt_in",
        _ => "imd_wallet_error",
    };
    FfiError::new(code, e.to_string())
}

fn imd_paid_err(e: cloak_core::imd::paid_flow::ImdPaidFlowError) -> FfiError {
    use cloak_core::imd::journal::ImdJournalError;
    use cloak_core::imd::paid_flow::ImdPaidFlowError;
    match &e {
        ImdPaidFlowError::RateLimited {
            retry_after_rfc3339,
            ..
        } => FfiError::new(
            format!("imd_rate_limited:{retry_after_rfc3339}"),
            e.to_string(),
        ),
        ImdPaidFlowError::Blocked(_) => FfiError::new("imd_blocked", e.to_string()),
        ImdPaidFlowError::PolicyChanged => FfiError::new("imd_policy_changed", e.to_string()),
        ImdPaidFlowError::DisclosureBlocked { .. } => {
            FfiError::new("disclosure_blocked", e.to_string())
        }
        ImdPaidFlowError::QuoteExpired => FfiError::new("imd_quote_expired", e.to_string()),
        ImdPaidFlowError::ChallengeMismatch(_) => {
            FfiError::new("imd_challenge_mismatch", e.to_string())
        }
        ImdPaidFlowError::Journal(ImdJournalError::Permit2ChangeBlockedWhileUncertain) => {
            FfiError::new("imd_permit2_locked", e.to_string())
        }
        ImdPaidFlowError::Journal(ImdJournalError::MainnetOptInRequired) => {
            FfiError::new("imd_mainnet_opt_in", e.to_string())
        }
        _ => FfiError::new("imd_paid_error", e.to_string()),
    }
}

fn imd_live_policy(
    base: &ImdPolicyParams,
    policy: &cloak_core::imd::ImdPolicyInput,
) -> impl Fn() -> cloak_core::imd::client::ImdNetworkPolicy + Send + Sync + use<> {
    let tor_ready = policy.to_network_policy().tor_ready;
    let req_prof = base.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let (req_off, via_tor) = (base.offline_session_enforced, base.via_tor);
    move || {
        let (lp, lo) = effective_regents_policy(req_prof, req_off);
        cloak_core::imd::client::ImdNetworkPolicy {
            profile: lp,
            offline: lo,
            via_tor,
            tor_ready,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImdPolicyParams {
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(default)]
    security_profile: Option<SecurityProfile>,
    #[serde(default)]
    offline_session_enforced: bool,
    #[serde(default = "default_true")]
    via_tor: bool,
    #[serde(default)]
    tor_socks_proxy: Option<String>,
}

impl ImdPolicyParams {
    fn resolve(&self) -> (PathBuf, cloak_core::imd::ImdPolicyInput) {
        let (profile, offline) = effective_regents_policy(
            self.security_profile.unwrap_or(SecurityProfile::LocalOnly),
            self.offline_session_enforced,
        );
        let dir = resolve_dir(self.data_dir.clone());
        let policy = cloak_core::imd::ImdPolicyInput {
            security_profile: profile,
            offline_session_enforced: offline,
            via_tor: self.via_tor,
            tor_socks_proxy: self.tor_socks_proxy.clone(),
        };
        (dir, policy)
    }

    fn resolve_paid(
        &self,
    ) -> (
        PathBuf,
        cloak_core::imd::ImdPolicyInput,
        cloak_core::imd::client::ImdNetworkPolicy,
        impl Fn() -> cloak_core::imd::client::ImdNetworkPolicy + Send + Sync + use<>,
        cloak_core::storage::SecretStore,
    ) {
        let (dir, policy) = self.resolve();
        let net = policy.to_network_policy();
        let live = imd_live_policy(self, &policy);
        let store = cloak_core::storage::SecretStore::new(&dir);
        (dir, policy, net, live, store)
    }
}

fn imd_resolve_payer(
    dir: &Path,
    store: &cloak_core::storage::SecretStore,
    override_addr: Option<String>,
) -> FfiResult<String> {
    if let Some(addr) = override_addr.filter(|s| !s.trim().is_empty()) {
        return Ok(addr);
    }
    cloak_core::imd::wallet::ImdWalletCustody::wallet_status(dir, store)
        .map_err(imd_wallet_err)?
        .address
        .ok_or_else(|| FfiError::new("imd_wallet_missing", "Create a dedicated IMD wallet first."))
}

fn imd_load_signing_key(
    dir: &Path,
    store: &cloak_core::storage::SecretStore,
) -> FfiResult<(String, cloak_core::credentials::WalletSigningKey)> {
    cloak_core::imd::wallet::ImdWalletCustody::load_signing_key(dir, store)
        .map_err(imd_wallet_err)?
        .ok_or_else(|| FfiError::new("imd_wallet_missing", "Create a dedicated IMD wallet first."))
}

fn imd_paid_http(
    policy: &cloak_core::imd::ImdPolicyInput,
    net: &cloak_core::imd::client::ImdNetworkPolicy,
) -> FfiResult<cloak_core::imd::paid_flow::ReqwestImdPaidTransport> {
    cloak_core::imd::paid_flow::ReqwestImdPaidTransport::new(
        net.via_tor,
        policy.tor_socks_proxy.clone(),
    )
    .map_err(imd_paid_err)
}

fn imd_evm_rpc(
    chain_id: u64,
    rpc_url: Option<&str>,
    policy: &cloak_core::imd::ImdPolicyInput,
    net: &cloak_core::imd::client::ImdNetworkPolicy,
) -> FfiResult<cloak_core::imd::wallet::ReqwestImdEvmRpcTransport> {
    cloak_core::imd::wallet::ReqwestImdEvmRpcTransport::new(
        chain_id,
        rpc_url,
        net.via_tor,
        policy.tor_socks_proxy.clone(),
    )
    .map_err(imd_wallet_err)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImdBriefFields {
    output_kind: String,
    brief: String,
    #[serde(default)]
    public_source_url: Option<String>,
    #[serde(default)]
    requested_goal_steps: Option<u32>,
    #[serde(default)]
    allow_purchased_child_jobs: bool,
}

#[inline(never)]
pub(super) fn dispatch(op: &str, params: Value) -> FfiResult {
    use cloak_core::imd::{
        ImdController, ImdMcpContext,
        client::quarantine_deliverable_bytes,
        eip712::{IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN},
        journal::{ImdOperationJournal, ImdTokenCapRule, ImdTokenSpendPolicy, OrderPaymentTrack},
        models::{ImdRoute, parse_imd_lookup},
        paid_flow::{
            ApprovedSubmitContext, ApprovedSubmitParams, CreateImdProposalParams,
            ImdPaidController, ImdPreparedQuote, ImdProposalStore, PreflightCheckParams,
            QuoteRequestParams,
        },
        wallet::{
            ImdPermit2ApproveParams, ImdWalletCustody, fetch_mainnet_imd_status,
            send_bounded_imd_permit2_approve,
        },
    };
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let store = || cloak_core::storage::SecretStore::new(&dir);
    match op {
        "imd.state" => {
            let (dir, policy) = parse_params::<ImdPolicyParams>(params)?.resolve();
            val(ImdController::load_state(&dir, &policy))
        }
        "imd.inspect" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, route: ImdRoute,
                #[serde(default)] request_id: Option<String>,
            );
            let (dir, policy, _, live, _) = p.base.resolve_paid();
            async_val(
                ImdController::inspect_or_cached_live(
                    &dir,
                    &p.route,
                    &policy,
                    live,
                    p.request_id.as_deref(),
                ),
                imd_err,
            )
        }
        "imd.cancel" => {
            ImdController::cancel(jp.req_raw("requestId")?);
            Ok(json!({ "cancelled": true }))
        }
        "imd.watch_add" => {
            val(
                ImdController::add_watch_target(&dir, jp.req_raw("input")?, jp.opt("label"))
                    .map_err(FfiError::invalid)?,
            )
        }
        "imd.watch_remove" => {
            let out =
                ImdController::remove_watch_target(&dir, jp.req_raw("kind")?, jp.req_raw("value")?)
                    .map_err(FfiError::invalid)?;
            val(out)
        }
        "imd.parse_lookup" => Ok(json!({ "route": parse_imd_lookup(jp.req_raw("input")?) })),
        "imd.check_draft" => {
            let p = ffi_params!(params;
                output_kind: String, brief: String, #[serde(default)] public_source_url: Option<String>,
                #[serde(default)] private_terms: Vec<String>, #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            val(ImdController::check_draft_disclosure(
                &p.output_kind,
                &p.brief,
                p.public_source_url.as_deref(),
                &p.private_terms,
                &p.private_corpus,
            )
            .map_err(FfiError::invalid)?)
        }
        "imd.quarantine_preview" => {
            let p = ffi_params!(params;
                #[serde(default)] data_dir: Option<PathBuf>, job_id: Uuid, file_name: String,
                bytes_base64: String, #[serde(default)] expected_sha256: Option<String>,
            );
            let bytes = b64_decode(&p.bytes_base64)?;
            let dir = resolve_dir(p.data_dir);
            let out = quarantine_deliverable_bytes(
                &dir,
                p.job_id,
                &p.file_name,
                &bytes,
                p.expected_sha256.as_deref(),
            )
            .map_err(FfiError::invalid)?;
            val(out)
        }
        "imd.mcp_tools" => Ok(json!({ "tools": cloak_core::imd_mcp_tool_definitions() })),
        "imd.mcp_call" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, name: String, #[serde(default)] arguments: Value,
                #[serde(default)] is_remote: bool, #[serde(default)] private_terms: Vec<String>,
                #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            let (dir, policy) = p.base.resolve();
            let eff_sp = Some(if policy.offline_session_enforced {
                SecurityProfile::LocalOnly
            } else {
                policy.security_profile
            });
            cloak_core::validate_remote_domain_mcp_call(
                &p.name,
                p.is_remote,
                eff_sp,
                policy.offline_session_enforced,
            )
            .map_err(mcp_err)?;
            let ctx = ImdMcpContext {
                data_dir: &dir,
                security_profile: policy.security_profile,
                offline: policy.offline_session_enforced,
                via_tor: policy.via_tor,
                tor_proxy: policy.tor_socks_proxy.as_deref(),
                private_terms: &p.private_terms,
                private_corpus: &p.private_corpus,
            };
            ffi_runtime()
                .block_on(cloak_core::dispatch_imd_mcp_tool(
                    &p.name,
                    &p.arguments,
                    &ctx,
                ))
                .map_err(mcp_err)
        }
        "imd.wallet_status" => {
            val(ImdWalletCustody::wallet_status(&dir, &store()).map_err(imd_wallet_err)?)
        }
        "imd.wallet_create" => {
            val(ImdWalletCustody::create_dedicated_wallet(&dir, &store())
                .map_err(imd_wallet_err)?)
        }
        "imd.wallet_import" => val(ImdWalletCustody::import_dedicated_wallet(
            &dir,
            &store(),
            jp.req_raw("privateKeyHex")?,
            jp.bool("overwriteExisting", false),
        )
        .map_err(imd_wallet_err)?),
        "imd.export_wallet_entry" => {
            val(ImdWalletCustody::export_wallet_entry_in(&dir).map_err(imd_wallet_err)?)
        }
        "imd.onchain_status" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams,
                #[serde(default)] payer_address: Option<String>, #[serde(default)] rpc_url: Option<String>,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let payer = imd_resolve_payer(&dir, &store, p.payer_address)?;
            let rpc = imd_evm_rpc(IMD_MAINNET_CHAIN_ID, p.rpc_url.as_deref(), &policy, &net)?;
            async_val(
                fetch_mainnet_imd_status(&rpc, &payer, &net, live),
                imd_wallet_err,
            )
        }
        "imd.permit2_approve" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, amount_atomic: String, #[serde(default)] mainnet_opt_in: bool,
                #[serde(default)] chain_id: Option<u64>, #[serde(default)] token_address: Option<String>,
                #[serde(default)] rpc_url: Option<String>,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
            let _ = ImdOperationJournal::expire_stale_quoted_entries(&dir, now_secs);
            let (payer, key) = imd_load_signing_key(&dir, &store)?;
            let chain_id = p.chain_id.unwrap_or(IMD_MAINNET_CHAIN_ID);
            let token_address = p
                .token_address
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| IMD_MAINNET_TOKEN.to_string());
            let rpc = imd_evm_rpc(chain_id, p.rpc_url.as_deref(), &policy, &net)?;
            let req = ImdPermit2ApproveParams {
                chain_id,
                token_address,
                expected_payer: payer,
                amount_atomic: p.amount_atomic,
                mainnet_opt_in: p.mainnet_opt_in,
            };
            async_val(
                send_bounded_imd_permit2_approve(&dir, &rpc, &key, &req, &net, live),
                imd_wallet_err,
            )
        }
        "imd.policy_set" => {
            let p = ffi_params!(params;
                #[serde(default)] data_dir: Option<PathBuf>, allowed_recipients: Vec<String>,
                per_request_cap_atomic: String, cumulative_cap_atomic: String,
                #[serde(default = "default_true")] mainnet_opt_in_required: bool,
            );
            let mut pol = ImdTokenSpendPolicy {
                allowed_chains: vec![IMD_MAINNET_CHAIN_ID],
                allowed_recipients: Vec::new(),
                mainnet_opt_in_required: p.mainnet_opt_in_required,
                rules: std::collections::BTreeMap::new(),
            };
            for r in &p.allowed_recipients {
                let t = r.trim();
                if !t.is_empty() {
                    let bytes = cloak_core::imd::eip712::parse_nonzero_address(t)
                        .map_err(|e| FfiError::invalid(e.to_string()))?;
                    pol.allowed_recipients
                        .push(cloak_core::credentials::to_eip55_checksum(&bytes));
                }
            }
            if pol.allowed_recipients.is_empty() {
                return Err(FfiError::invalid(
                    "Enter at least one allowed payTo 0x recipient address.",
                ));
            }
            let rule = ImdTokenCapRule::new(
                IMD_MAINNET_CHAIN_ID,
                IMD_MAINNET_TOKEN,
                &p.per_request_cap_atomic,
                &p.cumulative_cap_atomic,
            )
            .map_err(|e| FfiError::invalid(e.to_string()))?;
            pol.rules.insert(
                ImdTokenCapRule::key(IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN),
                rule,
            );
            val(
                ImdOperationJournal::set_policy(&resolve_dir(p.data_dir), pol)
                    .map_err(|e| FfiError::invalid(e.to_string()))?
                    .policy,
            )
        }
        "imd.journal_state" => {
            let st = ImdOperationJournal::load_state(&dir)
                .map_err(|e| FfiError::invalid(e.to_string()))?;
            let orders: Vec<_> = st
                .entries
                .iter()
                .map(ImdPaidController::sanitized_order_summary)
                .collect();
            let has_uncertain = st.entries.iter().any(|e| {
                matches!(
                    e.payment_track,
                    OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. }
                )
            });
            let proposals = ImdProposalStore::load_all(&dir).map_err(imd_paid_err)?;
            Ok(json!({
                "policy": st.policy,
                "orders": orders,
                "proposals": proposals,
                "hasUncertain": has_uncertain,
            }))
        }
        "imd.proposals_list" => val(ImdProposalStore::load_all(&dir).map_err(imd_paid_err)?),
        "imd.proposal_create" => {
            let p = ffi_params!(params;
                #[serde(default)] data_dir: Option<PathBuf>, #[serde(flatten)] b: ImdBriefFields,
                #[serde(default)] private_terms: Vec<String>, #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            val(ImdProposalStore::create_proposal(
                &resolve_dir(p.data_dir),
                &CreateImdProposalParams {
                    output_kind: &p.b.output_kind,
                    brief: &p.b.brief,
                    public_source_url: p.b.public_source_url.as_deref(),
                    requested_goal_steps: p.b.requested_goal_steps,
                    allow_purchased_child_jobs: p.b.allow_purchased_child_jobs,
                    private_terms: &p.private_terms,
                    private_corpus: &p.private_corpus,
                },
            )
            .map_err(imd_paid_err)?)
        }
        "imd.proposal_dismiss" => {
            let out = ImdProposalStore::dismiss(
                &dir,
                jp.req_raw("proposalId")?,
                jp.opt("reason").unwrap_or(""),
            )
            .map_err(imd_paid_err)?;
            val(out)
        }
        "imd.preflight" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, #[serde(flatten)] b: ImdBriefFields, draft_check_token: String,
                #[serde(default)] private_terms: Vec<String>, #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            let (_, policy, net, live, _) = p.base.resolve_paid();
            let http = imd_paid_http(&policy, &net)?;
            let req = PreflightCheckParams {
                output_kind: &p.b.output_kind,
                brief: &p.b.brief,
                public_source_url: p.b.public_source_url.as_deref(),
                draft_check_token: &p.draft_check_token,
                requested_goal_steps: p.b.requested_goal_steps,
                allow_purchased_child_jobs: p.b.allow_purchased_child_jobs,
                private_terms: &p.private_terms,
                private_corpus: &p.private_corpus,
            };
            async_val(
                ImdPaidController::check_request_preflight(&http, &req, &net, live, Utc::now()),
                imd_paid_err,
            )
        }
        "imd.quote" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, #[serde(flatten)] b: ImdBriefFields,
                normalized_input_hash: String, #[serde(default)] mainnet_opt_in: bool,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
            let _ = ImdOperationJournal::expire_stale_quoted_entries(&dir, now_secs);
            let payer = imd_resolve_payer(&dir, &store, None)?;
            let http = imd_paid_http(&policy, &net)?;
            let req = QuoteRequestParams {
                output_kind: &p.b.output_kind,
                brief: &p.b.brief,
                public_source_url: p.b.public_source_url.as_deref(),
                normalized_input_hash: &p.normalized_input_hash,
                payer_address: &payer,
                requested_goal_steps: p.b.requested_goal_steps,
                allow_purchased_child_jobs: p.b.allow_purchased_child_jobs,
                mainnet_opt_in: p.mainnet_opt_in,
            };
            async_val(
                ImdPaidController::request_quote(&dir, &store, &http, &req, &net, live, Utc::now()),
                imd_paid_err,
            )
        }
        "imd.submit_approved" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, prepared: ImdPreparedQuote, expected_reviewed_payload_hash: String,
                #[serde(default)] mainnet_opt_in: bool, #[serde(default)] proposal_id: Option<String>,
                #[serde(default)] rpc_url: Option<String>,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
            if p.prepared.review.expires_at < cloak_core::imd::models::MIN_VALID_UNIX_SECS as u64
                || p.prepared.review.expires_at <= now_secs
            {
                return Err(imd_paid_err(
                    cloak_core::imd::paid_flow::ImdPaidFlowError::QuoteExpired,
                ));
            }
            let _ = ImdOperationJournal::expire_stale_quoted_entries(&dir, now_secs);
            let (payer, key) = imd_load_signing_key(&dir, &store)?;
            if !payer.eq_ignore_ascii_case(p.prepared.review.payer.trim()) {
                return Err(FfiError::new(
                    "imd_payer_mismatch",
                    "The IMD wallet does not match the reviewed payer.",
                ));
            }
            let http = imd_paid_http(&policy, &net)?;
            let rpc = imd_evm_rpc(
                p.prepared.review.chain_id,
                p.rpc_url.as_deref(),
                &policy,
                &net,
            )?;
            let ctx = ApprovedSubmitContext {
                data_dir: &dir,
                secret_store: &store,
                http_transport: &http,
                rpc_transport: &rpc,
                wallet_key: &key,
                initial_policy: &net,
            };
            let req = ApprovedSubmitParams {
                prepared: &p.prepared,
                expected_reviewed_payload_hash: &p.expected_reviewed_payload_hash,
                mainnet_opt_in: p.mainnet_opt_in,
                proposal_id: p.proposal_id.as_deref(),
                now: Utc::now(),
            };
            let entry = ffi_runtime()
                .block_on(ImdPaidController::submit_approved_quote(&ctx, &req, live))
                .map_err(imd_paid_err)?;
            val(ImdPaidController::sanitized_order_summary(&entry))
        }
        "imd.reconcile_order" => {
            let p =
                ffi_params!(params; #[serde(flatten)] base: ImdPolicyParams, operation_id: String);
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let http = imd_paid_http(&policy, &net)?;
            let entry = ffi_runtime()
                .block_on(ImdPaidController::reconcile_operation_remote(
                    &dir,
                    &store,
                    &http,
                    &p.operation_id,
                    &net,
                    live,
                    Utc::now(),
                ))
                .map_err(imd_paid_err)?;
            val(ImdPaidController::sanitized_order_summary(&entry))
        }
        "imd.recover_paid_by" => {
            let p = ffi_params!(params; #[serde(flatten)] base: ImdPolicyParams, #[serde(default)] payer_address: Option<String>);
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let payer = imd_resolve_payer(&dir, &store, p.payer_address)?;
            let http = imd_paid_http(&policy, &net)?;
            let merged = ffi_runtime()
                .block_on(ImdPaidController::recover_orders_by_payer_remote(
                    &dir,
                    &http,
                    &payer,
                    &net,
                    live,
                    Utc::now(),
                ))
                .map_err(imd_paid_err)?;
            Ok(json!({ "merged": merged }))
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported imd op: {op}"),
        )),
    }
}
