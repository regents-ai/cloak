//! Comprehensive PR 4B / PR 5 paid-requester engine & wallet custody tests
//! (external uncapped integration test suite, 0 production LOC).

use std::collections::VecDeque;
use std::sync::Mutex;

use base64::Engine as _;
use chrono::{TimeZone, Utc};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use cloak_core::credentials::WalletSigningKey;
use cloak_core::imd::ImdController;
use cloak_core::imd::client::{BoxFuture, ImdNetworkPolicy};
use cloak_core::imd::eip712::{
    IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, IMD_PERMIT2_CONTRACT, ImdPaymentError,
    PayerAccountKind,
};
use cloak_core::imd::journal::{
    ImdJournalError, ImdOperationJournal, ImdTokenSpendPolicy, OrderAdmissionTrack,
    OrderPaymentTrack,
};
use cloak_core::imd::paid_flow::{
    ApprovedSubmitContext, ApprovedSubmitParams, CLOAK_TESTED_MAX_GOAL_STEPS,
    CreateImdProposalParams, ImdGoalBounds, ImdPaidController, ImdPaidFlowError,
    ImdPaidHttpTransport, ImdPaidRawResponse, ImdProposalState, ImdProposalStore,
    PreflightCheckParams, QuoteRequestParams,
};
use cloak_core::imd::wallet::{
    ImdEvmRpcTransport, ImdPermit2ApproveParams, ImdWalletCustody, ImdWalletError,
    fetch_mainnet_imd_status, send_bounded_imd_permit2_approve,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::SecretStore;

const TEST_PK: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const TEST_PAYER: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
const IMD_PAY_TO: &str = "0x4E0fa57bDe726079356537E2F34D671E9f41aDBC";
const INPUT_HASH: &str = "0x1111111111111111111111111111111111111111111111111111111111111111";
const QUOTE_HASH: &str = "0x2222222222222222222222222222222222222222222222222222222222222222";
const SCOPE_HASH: &str = "0x3333333333333333333333333333333333333333333333333333333333333333";

fn sample_key() -> WalletSigningKey {
    Zeroizing::new(TEST_PK.to_string())
}

fn allowed_policy() -> ImdNetworkPolicy {
    ImdNetworkPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        via_tor: true,
        tor_ready: true,
    }
}

fn anon_cloud_policy() -> ImdNetworkPolicy {
    ImdNetworkPolicy {
        profile: SecurityProfile::AnonCloud,
        offline: false,
        via_tor: true,
        tor_ready: true,
    }
}

#[derive(Debug, Clone)]
struct RecordedHttpCall {
    method: String,
    path: String,
    had_bearer: bool,
    had_payment_sig: bool,
    body: Option<Value>,
}

struct MockPaidHttp {
    responses: Mutex<VecDeque<Result<ImdPaidRawResponse, ImdPaidFlowError>>>,
    calls: Mutex<Vec<RecordedHttpCall>>,
}

impl MockPaidHttp {
    fn new(responses: Vec<Result<ImdPaidRawResponse, ImdPaidFlowError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<RecordedHttpCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl ImdPaidHttpTransport for MockPaidHttp {
    fn get<'a>(
        &'a self,
        path: &'a str,
        bearer_token: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ImdPaidRawResponse, ImdPaidFlowError>> {
        self.calls.lock().unwrap().push(RecordedHttpCall {
            method: "GET".into(),
            path: path.into(),
            had_bearer: bearer_token.is_some(),
            had_payment_sig: false,
            body: None,
        });
        let next = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ImdPaidFlowError::Unreachable("no mock response".into())));
        Box::pin(async move { next })
    }

    fn post<'a>(
        &'a self,
        path: &'a str,
        bearer_token: Option<&'a str>,
        payment_signature: Option<&'a str>,
        body: &'a Value,
    ) -> BoxFuture<'a, Result<ImdPaidRawResponse, ImdPaidFlowError>> {
        self.calls.lock().unwrap().push(RecordedHttpCall {
            method: "POST".into(),
            path: path.into(),
            had_bearer: bearer_token.is_some(),
            had_payment_sig: payment_signature.is_some(),
            body: Some(body.clone()),
        });
        let next = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ImdPaidFlowError::Unreachable("no mock response".into())));
        Box::pin(async move { next })
    }
}

struct MockRpc {
    responses: Mutex<VecDeque<Result<Vec<u8>, ImdWalletError>>>,
    calls: Mutex<Vec<Value>>,
}

impl MockRpc {
    fn new(responses: Vec<Result<Vec<u8>, ImdWalletError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<Value> {
        self.calls.lock().unwrap().clone()
    }
}

impl ImdEvmRpcTransport for MockRpc {
    fn post_rpc<'a>(&'a self, payload: Value) -> BoxFuture<'a, Result<Vec<u8>, ImdWalletError>> {
        self.calls.lock().unwrap().push(payload);
        let next = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ImdWalletError::Rpc("no mock rpc response".into())));
        Box::pin(async move { next })
    }
}

fn ok_json_response(status: u16, val: Value) -> Result<ImdPaidRawResponse, ImdPaidFlowError> {
    Ok(ImdPaidRawResponse {
        status,
        retry_after: None,
        payment_required: None,
        body: serde_json::to_vec(&val).unwrap(),
    })
}

fn sample_402_header_response(
    order_id: &str,
    amount: &str,
) -> Result<ImdPaidRawResponse, ImdPaidFlowError> {
    let challenge = serde_json::to_vec(&json!({
        "x402Version": 2,
        "resource": {
            "url": format!("https://api.imd.fun/requests/{order_id}/submit"),
            "mimeType": "application/json"
        },
        "accepts": [{
            "scheme": "exact",
            "network": "eip155:1",
            "asset": IMD_MAINNET_TOKEN,
            "amount": amount,
            "payTo": IMD_PAY_TO,
            "maxTimeoutSeconds": 300
        }]
    }))
    .unwrap();
    Ok(ImdPaidRawResponse {
        status: 402,
        retry_after: None,
        payment_required: Some(base64::engine::general_purpose::STANDARD.encode(&challenge)),
        body: Vec::new(),
    })
}

fn rpc_eoa_code_ok() -> Result<Vec<u8>, ImdWalletError> {
    Ok(serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "result": "0x"})).unwrap())
}

fn rpc_contract_code_ok() -> Result<Vec<u8>, ImdWalletError> {
    Ok(serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "result": "0x6080604052"})).unwrap())
}

#[test]
fn wallet_custody_enforces_no_overwrite_and_fail_closed_corruption() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SecretStore::new(tmp.path());

    assert!(
        !ImdWalletCustody::wallet_status(tmp.path(), &store)
            .unwrap()
            .configured
    );

    // Idempotent creation returns the exact same address without overwriting wallet.seal
    let first = ImdWalletCustody::create_dedicated_wallet(tmp.path(), &store).unwrap();
    let second = ImdWalletCustody::create_dedicated_wallet(tmp.path(), &store).unwrap();
    assert!(first.configured);
    assert_eq!(first.address, second.address);

    // Importing without overwrite_existing=true refuses to clobber existing sealed wallet
    assert!(matches!(
        ImdWalletCustody::import_dedicated_wallet(tmp.path(), &store, TEST_PK, false),
        Err(ImdWalletError::WalletAlreadyExists)
    ));

    // Explicit overwrite_existing=true succeeds and derives expected EIP-55 address
    let imported =
        ImdWalletCustody::import_dedicated_wallet(tmp.path(), &store, TEST_PK, true).unwrap();
    assert_eq!(imported.address.as_deref(), Some(TEST_PAYER));

    // Corrupted wallet.seal fails closed instead of generating a replacement wallet
    std::fs::write(
        ImdWalletCustody::wallet_seal_path(tmp.path()),
        b"corrupt-seal",
    )
    .unwrap();
    assert!(matches!(
        ImdWalletCustody::create_dedicated_wallet(tmp.path(), &store),
        Err(ImdWalletError::CorruptedWallet(_))
    ));
}

#[tokio::test]
async fn onchain_status_and_bounded_permit2_approve_enforce_privacy_locks_caps_and_gas_ceiling() {
    let tmp = tempfile::tempdir().unwrap();
    let policy = allowed_policy();

    // AnonCloud MUST remain blocked for IMD Ethereum RPC calls
    let dummy_rpc = MockRpc::new(vec![]);
    let anon = anon_cloud_policy();
    assert!(matches!(
        fetch_mainnet_imd_status(&dummy_rpc, TEST_PAYER, &anon, || anon.clone()).await,
        Err(ImdWalletError::Blocked(_))
    ));
    assert!(dummy_rpc.calls().is_empty());

    // Full-width U256 balanceOf (10 IMD), unlimited Permit2 allowance (2^255), 0.01 ETH, EOA
    let batch_reply = serde_json::to_vec(&json!([
        {"jsonrpc":"2.0","id":1,"result":"0x0000000000000000000000000000000000000000000000008ac7230489e80000"},
        {"jsonrpc":"2.0","id":2,"result":"0x8000000000000000000000000000000000000000000000000000000000000000"},
        {"jsonrpc":"2.0","id":3,"result":"0x2386f26fc10000"},
        {"jsonrpc":"2.0","id":4,"result":"0x"}
    ]))
    .unwrap();
    let rpc = MockRpc::new(vec![Ok(batch_reply)]);
    let st = fetch_mainnet_imd_status(&rpc, TEST_PAYER, &policy, || policy.clone())
        .await
        .unwrap();
    assert_eq!(st.payer_kind, PayerAccountKind::Eoa);
    assert_eq!(st.token_balance_display, "10 IMD");
    assert!(st.unlimited_allowance_detected);
    assert!(st.has_minimum_gas);

    // Configure spend policy: 5 IMD per request, 8 IMD cumulative cap
    let spend_pol = ImdTokenSpendPolicy::with_mainnet_imd_caps(
        IMD_PAY_TO,
        "5000000000000000000",
        "8000000000000000000",
    )
    .unwrap();
    ImdOperationJournal::set_policy(tmp.path(), spend_pol).unwrap();

    // Mainnet opt-in required
    let key = sample_key();
    let empty_rpc = MockRpc::new(vec![]);
    assert!(matches!(
        send_bounded_imd_permit2_approve(
            tmp.path(),
            &empty_rpc,
            &key,
            &ImdPermit2ApproveParams {
                chain_id: IMD_MAINNET_CHAIN_ID,
                token_address: IMD_MAINNET_TOKEN.into(),
                expected_payer: TEST_PAYER.into(),
                amount_atomic: "5000000000000000000".into(),
                mainnet_opt_in: false,
            },
            &policy,
            || policy.clone(),
        )
        .await,
        Err(ImdWalletError::Journal(
            ImdJournalError::MainnetOptInRequired
        ))
    ));

    // Non-revoke Permit2 grant exceeding cumulative cap (9 IMD > 8 IMD) rejected before RPC
    assert!(matches!(
        send_bounded_imd_permit2_approve(
            tmp.path(),
            &empty_rpc,
            &key,
            &ImdPermit2ApproveParams {
                chain_id: IMD_MAINNET_CHAIN_ID,
                token_address: IMD_MAINNET_TOKEN.into(),
                expected_payer: TEST_PAYER.into(),
                amount_atomic: "9000000000000000000".into(),
                mainnet_opt_in: true,
            },
            &policy,
            || policy.clone(),
        )
        .await,
        Err(ImdWalletError::Journal(
            ImdJournalError::ExceedsCumulativeCap { .. }
        ))
    ));

    // 500 gwei gas ceiling blocks malicious/compromised RPC gasPrice
    let extreme_gas = serde_json::to_vec(&json!([
        {"jsonrpc":"2.0","id":1,"result":"0x"},
        {"jsonrpc":"2.0","id":2,"result":"0x1"},
        {"jsonrpc":"2.0","id":3,"result":"0xba43b74000"}
    ]))
    .unwrap();
    let gas_rpc = MockRpc::new(vec![Ok(extreme_gas)]);
    assert!(matches!(
        send_bounded_imd_permit2_approve(
            tmp.path(),
            &gas_rpc,
            &key,
            &ImdPermit2ApproveParams {
                chain_id: IMD_MAINNET_CHAIN_ID,
                token_address: IMD_MAINNET_TOKEN.into(),
                expected_payer: TEST_PAYER.into(),
                amount_atomic: "0".into(),
                mainnet_opt_in: true,
            },
            &policy,
            || policy.clone(),
        )
        .await,
        Err(ImdWalletError::Rpc(msg)) if msg.contains("500 gwei")
    ));

    // Valid bounded revoke (cap = 0) succeeds even when mainnet_opt_in == false (strictly reduces risk)
    let good_prep = serde_json::to_vec(&json!([
        {"jsonrpc":"2.0","id":1,"result":"0x"},
        {"jsonrpc":"2.0","id":2,"result":"0x3"},
        {"jsonrpc":"2.0","id":3,"result":"0x3b9aca00"}
    ]))
    .unwrap();
    let tx_hash = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let good_send = serde_json::to_vec(&json!({"jsonrpc":"2.0","id":4,"result":tx_hash})).unwrap();
    let ok_rpc = MockRpc::new(vec![Ok(good_prep), Ok(good_send)]);
    let receipt = send_bounded_imd_permit2_approve(
        tmp.path(),
        &ok_rpc,
        &key,
        &ImdPermit2ApproveParams {
            chain_id: IMD_MAINNET_CHAIN_ID,
            token_address: IMD_MAINNET_TOKEN.into(),
            expected_payer: TEST_PAYER.into(),
            amount_atomic: "0".into(),
            mainnet_opt_in: false,
        },
        &policy,
        || policy.clone(),
    )
    .await
    .unwrap();
    assert!(receipt.is_revoke);
    assert_eq!(receipt.spender, IMD_PERMIT2_CONTRACT);
    assert_eq!(receipt.tx_hash, tx_hash);
}

#[test]
fn proposal_store_enforces_disclosure_firewall_v1_goal_bounds_and_terminal_guards() {
    let tmp = tempfile::tempdir().unwrap();

    // Purchased child jobs strictly rejected in v1
    assert!(matches!(
        ImdGoalBounds::validate_v1(Some(4), true, Some(10)),
        Err(ImdPaidFlowError::UnsupportedInV1(_))
    ));
    assert_eq!(
        ImdGoalBounds::validate_v1(None, false, Some(20))
            .unwrap()
            .max_steps,
        CLOAK_TESTED_MAX_GOAL_STEPS
    );
    assert_eq!(
        ImdGoalBounds::validate_v1(None, false, Some(5))
            .unwrap()
            .max_steps,
        5
    );

    // Disclosure firewall blocks private terms before persisting any proposal
    assert!(matches!(
        ImdProposalStore::create_proposal(
            tmp.path(),
            &CreateImdProposalParams {
                output_kind: "research_goal",
                brief: "Research Project Phoenix public docs",
                public_source_url: None,
                requested_goal_steps: Some(4),
                allow_purchased_child_jobs: false,
                private_terms: &["Project Phoenix".into()],
                private_corpus: &[],
            },
        ),
        Err(ImdPaidFlowError::DisclosureBlocked { .. })
    ));
    assert_eq!(ImdProposalStore::pending_count(tmp.path()).unwrap(), 0);

    // Clean proposal persists as Prepared and refuses terminal regression with 0 disk writes
    let created = ImdProposalStore::create_proposal(
        tmp.path(),
        &CreateImdProposalParams {
            output_kind: "research_goal",
            brief: "Summarize public Ethereum EIP-7702 specifications",
            public_source_url: Some("https://eips.ethereum.org/EIPS/eip-7702"),
            requested_goal_steps: Some(4),
            allow_purchased_child_jobs: false,
            private_terms: &[],
            private_corpus: &[],
        },
    )
    .unwrap();
    assert_eq!(created.state, ImdProposalState::Prepared);
    assert_eq!(created.goal_bounds.as_ref().unwrap().max_steps, 4);
    assert_eq!(ImdProposalStore::pending_count(tmp.path()).unwrap(), 1);

    let dismissed =
        ImdProposalStore::dismiss(tmp.path(), &created.proposal_id, "not needed").unwrap();
    assert!(dismissed.state.is_terminal());
    let disk_before =
        std::fs::read_to_string(ImdProposalStore::proposals_path(tmp.path())).unwrap();
    assert!(matches!(
        ImdProposalStore::mark_approved(tmp.path(), &created.proposal_id, "op-1"),
        Err(ImdPaidFlowError::InvalidProposalTransition(_))
    ));
    assert_eq!(
        std::fs::read_to_string(ImdProposalStore::proposals_path(tmp.path())).unwrap(),
        disk_before
    );
}

#[tokio::test]
async fn end_to_end_paid_flow_handles_preflight_quote_tampering_safe_reject_uncertain_reconcile_and_recovery()
 {
    let tmp = tempfile::tempdir().unwrap();
    let store = SecretStore::new(tmp.path());
    let policy = allowed_policy();
    let now = Utc.with_ymd_and_hms(2026, 12, 14, 15, 0, 0).unwrap();
    let expires_at = u64::try_from(now.timestamp()).unwrap() + 600;

    let spend_pol = ImdTokenSpendPolicy::with_mainnet_imd_caps(
        IMD_PAY_TO,
        "5000000000000000000",
        "8000000000000000000",
    )
    .unwrap();
    ImdOperationJournal::set_policy(tmp.path(), spend_pol).unwrap();

    // Step 1: Local check + remote preflight (rejects tampered draft token!)
    let brief = "Write a sourced report on public Ethereum consensus specs";
    let local = ImdController::check_draft_disclosure("report", brief, None, &[], &[]).unwrap();
    let empty_http = MockPaidHttp::new(vec![]);
    assert!(matches!(
        ImdPaidController::check_request_preflight(
            &empty_http,
            &PreflightCheckParams {
                output_kind: "report",
                brief: "Mutated brief after local disclosure check",
                public_source_url: None,
                draft_check_token: &local.draft_check_token,
                requested_goal_steps: None,
                allow_purchased_child_jobs: false,
                private_terms: &[],
                private_corpus: &[],
            },
            &policy,
            || policy.clone(),
            now,
        )
        .await,
        Err(ImdPaidFlowError::DraftMutationDetected)
    ));
    assert!(empty_http.calls().is_empty());

    // Server proposing purchased child jobs is rejected fail-closed
    let child_http = MockPaidHttp::new(vec![ok_json_response(
        200,
        json!({
            "kind": "research_goal",
            "normalizedInputHash": INPUT_HASH,
            "children": [{"kind": "job.open"}]
        }),
    )]);
    let goal_local =
        ImdController::check_draft_disclosure("research_goal", brief, None, &[], &[]).unwrap();
    assert!(matches!(
        ImdPaidController::check_request_preflight(
            &child_http,
            &PreflightCheckParams {
                output_kind: "research_goal",
                brief,
                public_source_url: None,
                draft_check_token: &goal_local.draft_check_token,
                requested_goal_steps: None,
                allow_purchased_child_jobs: false,
                private_terms: &[],
                private_corpus: &[],
            },
            &policy,
            || policy.clone(),
            now,
        )
        .await,
        Err(ImdPaidFlowError::UnsupportedInV1(_))
    ));

    // Step 2: Request quote (4 IMD) — seals bearer token without returning raw secret
    let quote_http = MockPaidHttp::new(vec![ok_json_response(
        200,
        json!({
            "orderId": "ord-tamper-test",
            "quoteId": "q-tamper",
            "quoteHash": QUOTE_HASH,
            "requesterScopeHash": SCOPE_HASH,
            "action": "job.open",
            "network": "eip155:1",
            "asset": IMD_MAINNET_TOKEN,
            "amount": "4000000000000000000",
            "payTo": IMD_PAY_TO,
            "expiresAt": expires_at
        }),
    )]);
    let prepared_tamper = ImdPaidController::request_quote(
        tmp.path(),
        &store,
        &quote_http,
        &QuoteRequestParams {
            output_kind: "report",
            brief,
            public_source_url: None,
            normalized_input_hash: INPUT_HASH,
            payer_address: TEST_PAYER,
            requested_goal_steps: None,
            allow_purchased_child_jobs: false,
            mainnet_opt_in: true,
        },
        &policy,
        || policy.clone(),
        now,
    )
    .await
    .unwrap();

    // Safe/contract wallet rejected BEFORE journal write or signing
    let key = sample_key();
    let safe_rpc = MockRpc::new(vec![rpc_contract_code_ok()]);
    let safe_http = MockPaidHttp::new(vec![]);
    assert!(matches!(
        ImdPaidController::submit_approved_quote(
            &ApprovedSubmitContext {
                data_dir: tmp.path(),
                secret_store: &store,
                http_transport: &safe_http,
                rpc_transport: &safe_rpc,
                wallet_key: &key,
                initial_policy: &policy,
            },
            &ApprovedSubmitParams {
                prepared: &prepared_tamper,
                expected_reviewed_payload_hash: &prepared_tamper.reviewed_payload_hash,
                mainnet_opt_in: true,
                proposal_id: None,
                now,
            },
            || policy.clone(),
        )
        .await,
        Err(ImdPaidFlowError::Wallet(ImdWalletError::Payment(
            ImdPaymentError::UnsupportedContractPayer
        )))
    ));
    assert!(safe_http.calls().is_empty());

    // Tampered 402 price (5 IMD instead of quoted 4 IMD) fails BEFORE signing and releases cap!
    let tamper_rpc = MockRpc::new(vec![rpc_eoa_code_ok()]);
    let tamper_http = MockPaidHttp::new(vec![sample_402_header_response(
        "ord-tamper-test",
        "5000000000000000000",
    )]);
    assert!(matches!(
        ImdPaidController::submit_approved_quote(
            &ApprovedSubmitContext {
                data_dir: tmp.path(),
                secret_store: &store,
                http_transport: &tamper_http,
                rpc_transport: &tamper_rpc,
                wallet_key: &key,
                initial_policy: &policy,
            },
            &ApprovedSubmitParams {
                prepared: &prepared_tamper,
                expected_reviewed_payload_hash: &prepared_tamper.reviewed_payload_hash,
                mainnet_opt_in: true,
                proposal_id: None,
                now,
            },
            || policy.clone(),
        )
        .await,
        Err(ImdPaidFlowError::ChallengeMismatch(_))
    ));
    // Only Phase 1 empty-body POST occurred (never sent PAYMENT-SIGNATURE!) & Permit2 unlocked
    assert_eq!(tamper_http.calls().len(), 1);
    assert!(!tamper_http.calls()[0].had_payment_sig);
    assert!(ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()).is_ok());

    // Step 3: Create a local proposal, then run full quote -> 402 -> dual sign -> transport drop
    // (Uncertain + Permit2 locked + proposal immediately marked ApprovedByHuman to block double-buy!)
    // -> GET /requests/:id reconciliation -> RefusedAfterPayment (confirmed spend, no fake refund!)
    let linked_proposal = ImdProposalStore::create_proposal(
        tmp.path(),
        &CreateImdProposalParams {
            output_kind: "report",
            brief,
            public_source_url: None,
            requested_goal_steps: None,
            allow_purchased_child_jobs: false,
            private_terms: &[],
            private_corpus: &[],
        },
    )
    .unwrap();
    let quote2_http = MockPaidHttp::new(vec![ok_json_response(
        200,
        json!({
            "orderId": "ord-drop-1",
            "quoteId": "q-drop-1",
            "quoteHash": QUOTE_HASH,
            "requesterScopeHash": SCOPE_HASH,
            "action": "job.open",
            "network": "eip155:1",
            "asset": IMD_MAINNET_TOKEN,
            "amount": "4000000000000000000",
            "payTo": IMD_PAY_TO,
            "expiresAt": expires_at
        }),
    )]);
    let prepared2 = ImdPaidController::request_quote(
        tmp.path(),
        &store,
        &quote2_http,
        &QuoteRequestParams {
            output_kind: "report",
            brief,
            public_source_url: None,
            normalized_input_hash: INPUT_HASH,
            payer_address: TEST_PAYER,
            requested_goal_steps: None,
            allow_purchased_child_jobs: false,
            mainnet_opt_in: true,
        },
        &policy,
        || policy.clone(),
        now,
    )
    .await
    .unwrap();

    let drop_rpc = MockRpc::new(vec![rpc_eoa_code_ok()]);
    let drop_http = MockPaidHttp::new(vec![
        sample_402_header_response("ord-drop-1", "4000000000000000000"),
        Err(ImdPaidFlowError::Unreachable(
            "socket dropped mid-submit".into(),
        )),
    ]);
    assert!(matches!(
        ImdPaidController::submit_approved_quote(
            &ApprovedSubmitContext {
                data_dir: tmp.path(),
                secret_store: &store,
                http_transport: &drop_http,
                rpc_transport: &drop_rpc,
                wallet_key: &key,
                initial_policy: &policy,
            },
            &ApprovedSubmitParams {
                prepared: &prepared2,
                expected_reviewed_payload_hash: &prepared2.reviewed_payload_hash,
                mainnet_opt_in: true,
                proposal_id: Some(&linked_proposal.proposal_id),
                now,
            },
            || policy.clone(),
        )
        .await,
        Err(ImdPaidFlowError::Unreachable(_))
    ));
    assert_eq!(drop_http.calls().len(), 2);
    assert_eq!(drop_http.calls()[0].method, "POST");
    assert_eq!(drop_http.calls()[0].path, "/requests/ord-drop-1/submit");
    assert!(drop_http.calls()[1].had_payment_sig);
    assert!(
        drop_http.calls()[1]
            .body
            .as_ref()
            .and_then(|b| b.get("quoteSignature"))
            .is_some()
    );
    // SM-A5: journal deadline matches exact signed Permit2 deadline (now + maxTimeoutSeconds=300),
    // not the looser quote expiresAt - 1 (now + 599).
    let expected_signed_deadline = u64::try_from(now.timestamp()).unwrap() + 300;
    let pending_st = ImdOperationJournal::load_state(tmp.path()).unwrap();
    let pending_entry = pending_st
        .entries
        .iter()
        .find(|e| e.operation_id == prepared2.operation_id)
        .unwrap();
    assert_eq!(pending_entry.deadline, expected_signed_deadline);
    // Linked proposal is immediately consumed pre-broadcast so a second approve cannot double-buy
    assert_eq!(ImdProposalStore::pending_count(tmp.path()).unwrap(), 0);
    assert!(matches!(
        ImdProposalStore::ensure_prepared(tmp.path(), &linked_proposal.proposal_id),
        Err(ImdPaidFlowError::InvalidProposalTransition(_))
    ));
    // Permit2 changes MUST be blocked while uncertain
    assert_eq!(
        ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()),
        Err(ImdJournalError::Permit2ChangeBlockedWhileUncertain)
    );

    // Step 4: Reconcile via GET /requests/ord-drop-1 -> PaymentConfirmed + RefusedAfterPayment
    let rec_http = MockPaidHttp::new(vec![ok_json_response(
        200,
        json!({
            "orderId": "ord-drop-1",
            "status": "refused_after_payment",
            "paymentSettled": true,
            "txHash": "0xbeef",
            "refusalReason": "capacity_exceeded",
            "refundStatus": "Not issued by IMD"
        }),
    )]);
    let reconciled = ImdPaidController::reconcile_operation_remote(
        tmp.path(),
        &store,
        &rec_http,
        &prepared2.operation_id,
        &policy,
        || policy.clone(),
        now,
    )
    .await
    .unwrap();
    assert!(matches!(
        reconciled.payment_track,
        OrderPaymentTrack::Confirmed { .. }
    ));
    assert!(matches!(
        reconciled.admission_track,
        OrderAdmissionTrack::RefusedAfterPayment { .. }
    ));
    assert!(ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()).is_ok());

    // Sanitized summary omits bearer_secret_id
    let summary_json =
        serde_json::to_string(&ImdPaidController::sanitized_order_summary(&reconciled)).unwrap();
    assert!(!summary_json.contains(&prepared2.bearer_secret_id));

    // SM-A2: Re-polling Confirmed + RefusedAfterPayment can observe a later Refunded settlement,
    // transitioning to OrderPaymentTrack::Refunded without double-counting spend.
    let refund_http = MockPaidHttp::new(vec![ok_json_response(
        200,
        json!({
            "orderId": "ord-drop-1",
            "status": "refunded",
            "refundTxHash": "0xfeed"
        }),
    )]);
    let refunded = ImdPaidController::reconcile_operation_remote(
        tmp.path(),
        &store,
        &refund_http,
        &prepared2.operation_id,
        &policy,
        || policy.clone(),
        now,
    )
    .await
    .unwrap();
    assert_eq!(
        refunded.payment_track,
        OrderPaymentTrack::Refunded {
            tx_hash: Some("0xfeed".into()),
        }
    );
    assert_eq!(refund_http.calls().len(), 1);

    // Re-polling an already-terminal Refunded operation is a zero-network no-op
    let noop_http = MockPaidHttp::new(vec![]);
    let same = ImdPaidController::reconcile_operation_remote(
        tmp.path(),
        &store,
        &noop_http,
        &prepared2.operation_id,
        &policy,
        || policy.clone(),
        now,
    )
    .await
    .unwrap();
    assert_eq!(same.payment_track, refunded.payment_track);
    assert!(noop_http.calls().is_empty());

    // SM-B4a: request_quote rejects empty or >8000-char briefs locally without hitting HTTP
    let unused_http = MockPaidHttp::new(vec![]);
    assert!(matches!(
        ImdPaidController::request_quote(
            tmp.path(),
            &store,
            &unused_http,
            &QuoteRequestParams {
                output_kind: "report",
                brief: "   ",
                public_source_url: None,
                normalized_input_hash: INPUT_HASH,
                payer_address: TEST_PAYER,
                requested_goal_steps: None,
                allow_purchased_child_jobs: false,
                mainnet_opt_in: true,
            },
            &policy,
            || policy.clone(),
            now,
        )
        .await,
        Err(ImdPaidFlowError::Blocked(_))
    ));
    let long_brief = "a".repeat(8_001);
    assert!(matches!(
        ImdPaidController::request_quote(
            tmp.path(),
            &store,
            &unused_http,
            &QuoteRequestParams {
                output_kind: "report",
                brief: &long_brief,
                public_source_url: None,
                normalized_input_hash: INPUT_HASH,
                payer_address: TEST_PAYER,
                requested_goal_steps: None,
                allow_purchased_child_jobs: false,
                mainnet_opt_in: true,
            },
            &policy,
            || policy.clone(),
            now,
        )
        .await,
        Err(ImdPaidFlowError::Blocked(_))
    ));
    assert!(unused_http.calls().is_empty());

    // Step 5: Public bearer-less GET /requests/paid-by/:address recovery merges unseen orders
    let rec_job_id = Uuid::new_v4();
    let paid_by_http = MockPaidHttp::new(vec![ok_json_response(
        200,
        json!({
            "orders": [
                {
                    "orderId": "ord-drop-1",
                    "chainId": 1,
                    "asset": IMD_MAINNET_TOKEN,
                    "payTo": IMD_PAY_TO,
                    "amount": "4000000000000000000",
                    "txHash": "0xbeef"
                },
                {
                    "orderId": "ord-restored-99",
                    "chainId": 1,
                    "asset": IMD_MAINNET_TOKEN,
                    "payTo": IMD_PAY_TO,
                    "amount": "1000000000000000000",
                    "txHash": "0xcafe",
                    "jobId": rec_job_id.hyphenated().to_string()
                }
            ]
        }),
    )]);
    let merged = ImdPaidController::recover_orders_by_payer_remote(
        tmp.path(),
        &paid_by_http,
        TEST_PAYER,
        &policy,
        || policy.clone(),
        now,
    )
    .await
    .unwrap();
    assert_eq!(merged, 1);
    assert!(!paid_by_http.calls()[0].had_bearer);
}
