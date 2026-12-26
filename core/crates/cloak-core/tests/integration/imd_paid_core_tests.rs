//! Comprehensive PR 4 paid-requester core tests for `cloak_core::imd::{eip712, journal}`
//! (external uncapped integration test suite, 0 production LOC).

use base64::Engine as _;
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use cloak_core::credentials::WalletSigningKey;
use cloak_core::imd::eip712::{
    AtomicTokenAmount, IMD_EXACT_PERMIT2_PROXY, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN,
    IMD_MAINNET_TOKEN_DECIMALS, IMD_MAINNET_TOKEN_SYMBOL, IMD_PERMIT2_CONTRACT,
    ImdExactPermit2Transfer, ImdPaidSubmissionRequest, ImdPaymentError, ImdQuoteApproval,
    PayerAccountKind, ReviewedPaymentInput, canonical_payment_hash_sha256,
    encode_bounded_permit2_approve_calldata, exact_permit2_signing_digest, format_atomic_units,
    parse_exact_402_challenge, parse_u256_be, permit2_domain_separator,
    quote_approval_signing_digest, sign_imd_paid_submission, u256_checked_add,
    u256_is_unlimited_approval, u256_to_decimal, validate_payer_code_hex,
};
use cloak_core::imd::journal::{
    BeginImdOperationParams, ImdBearerCustody, ImdJournalError, ImdOperationJournal,
    ImdReconcileSnapshot, ImdTokenSpendPolicy, OrderAdmissionTrack, OrderPaymentTrack,
    PaidByIndexOrder, validate_imd_secondary_rpc_url,
};
use cloak_core::storage::SecretStore;
use cloak_core::surplus::{
    SURPLUS_BASE_USDC, SURPLUS_UPTO_PERMIT2_PROXY, SurplusPermit2Transfer,
    base_permit2_domain_separator, permit2_signing_digest, recover_eth_signer, sign_permit2_upto,
};

const TEST_PK: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const TEST_PAYER: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
const IMD_PAY_TO: &str = "0x4E0fa57bDe726079356537E2F34D671E9f41aDBC";
const ZERO_HASH: &str = "0x1111111111111111111111111111111111111111111111111111111111111111";
const QUOTE_HASH: &str = "0x2222222222222222222222222222222222222222222222222222222222222222";
const SCOPE_HASH: &str = "0x3333333333333333333333333333333333333333333333333333333333333333";

fn sample_key() -> WalletSigningKey {
    Zeroizing::new(TEST_PK.to_string())
}

fn sample_challenge_bytes(amount: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "x402Version": 2,
        "resource": {
            "url": "https://api.imd.fun/requests/req_01/submit",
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
    .unwrap()
}

fn sample_review(amount: &str) -> ReviewedPaymentInput {
    ReviewedPaymentInput {
        normalized_input_hash: ZERO_HASH.into(),
        payer: TEST_PAYER.into(),
        quote_id: "q_01".into(),
        quote_hash: QUOTE_HASH.into(),
        action: "job.open".into(),
        chain_id: IMD_MAINNET_CHAIN_ID,
        token_address: IMD_MAINNET_TOKEN.into(),
        amount_atomic: amount.into(),
        pay_to: IMD_PAY_TO.into(),
        expires_at: 1_800_000_600,
    }
}

#[test]
fn u256_atomic_math_formats_and_checks_overflow_beyond_u128() {
    assert!(
        AtomicTokenAmount::new(
            "1",
            IMD_MAINNET_CHAIN_ID,
            "0x0x1111111111111111111111111111111111111111",
            18,
            "IMD",
        )
        .is_err()
    );
    // 1.25 IMD in 18-decimal atomic units
    let amt = AtomicTokenAmount::new(
        "1250000000000000000",
        IMD_MAINNET_CHAIN_ID,
        IMD_MAINNET_TOKEN,
        IMD_MAINNET_TOKEN_DECIMALS,
        IMD_MAINNET_TOKEN_SYMBOL,
    )
    .unwrap();
    assert_eq!(amt.format_display().unwrap(), "1.25 IMD");
    assert_eq!(
        format_atomic_units("5000000000000000", 18, "IMD").unwrap(),
        "0.005 IMD"
    );
    assert_eq!(format_atomic_units("0", 18, "IMD").unwrap(), "0 IMD");

    // Full 256-bit arithmetic > u128::MAX without precision loss
    let big = "1000000000000000000000000000000000000000000"; // 10^42 > u128::MAX
    let w = parse_u256_be(big).unwrap();
    let doubled = u256_checked_add(w, w).unwrap();
    assert_eq!(
        u256_to_decimal(&doubled),
        "2000000000000000000000000000000000000000000"
    );

    // Overflow past 2^256 - 1 returns None
    let max_word = [0xff; 32];
    let one = parse_u256_be("1").unwrap();
    assert!(u256_checked_add(max_word, one).is_none());

    // Unlimited approval floor (>= 2^255) blocks 2^255, 2^256-10, and uint256::MAX
    let mut two_255 = [0u8; 32];
    two_255[0] = 0x80;
    assert!(u256_is_unlimited_approval(&two_255));
    assert!(u256_is_unlimited_approval(&max_word));
    assert_eq!(
        encode_bounded_permit2_approve_calldata(&u256_to_decimal(&two_255)),
        Err(ImdPaymentError::UnlimitedApprovalForbidden)
    );
    assert_eq!(
        encode_bounded_permit2_approve_calldata(&u256_to_decimal(&max_word)),
        Err(ImdPaymentError::UnlimitedApprovalForbidden)
    );

    // Bounded positive cap & explicit 0 revoke produce exact 68-byte ERC-20 approve calldata
    let revoke = encode_bounded_permit2_approve_calldata("0").unwrap();
    assert_eq!(revoke.len(), 68);
    assert_eq!(&revoke[..4], &[0x09, 0x5e, 0xa7, 0xb3]);
    assert!(revoke[36..68].iter().all(|&b| b == 0));

    let bounded = encode_bounded_permit2_approve_calldata("5000000000000000000").unwrap();
    assert_eq!(bounded.len(), 68);
    assert_eq!(
        format!("0x{}", hex::encode(&bounded[16..36])).to_ascii_lowercase(),
        IMD_PERMIT2_CONTRACT.to_ascii_lowercase()
    );
}

#[test]
fn payer_code_check_accepts_eoa_and_eip7702_but_rejects_safe_contracts() {
    assert_eq!(validate_payer_code_hex("").unwrap(), PayerAccountKind::Eoa);
    assert_eq!(
        validate_payer_code_hex("0x").unwrap(),
        PayerAccountKind::Eoa
    );
    // EIP-7702 delegation designator: 0xef0100 + 20-byte delegate address
    let eip7702 = "0xef01001111111111111111111111111111111111111111";
    assert_eq!(
        validate_payer_code_hex(eip7702).unwrap(),
        PayerAccountKind::Eip7702Delegated
    );
    // Gnosis Safe proxy bytecode or malformed lengths must fail closed
    assert_eq!(
        validate_payer_code_hex("0x608060405234801561001057600080fd5b50"),
        Err(ImdPaymentError::UnsupportedContractPayer)
    );
    assert_eq!(
        validate_payer_code_hex("0xef01001122"),
        Err(ImdPaymentError::UnsupportedContractPayer)
    );
}

#[test]
fn exact_permit2_and_quote_approval_pass_independently_of_base_surplus_upto() {
    let key = sample_key();
    let amount = "1250000000000000000"; // 1.25 IMD (18 dec)
    let challenge = parse_exact_402_challenge(&sample_challenge_bytes(amount)).unwrap();
    let review = sample_review(amount);
    let review_hash = review.reviewed_payload_hash_hex().unwrap();

    // 1. Domain separators are distinct (Ethereum Mainnet chainId 1 vs Base chainId 8453)
    assert_ne!(
        permit2_domain_separator(1).unwrap(),
        base_permit2_domain_separator()
    );

    // 2. Dual-sign IMD exact Permit2 + 10-field QuoteApproval
    let signed = sign_imd_paid_submission(
        &key,
        &ImdPaidSubmissionRequest {
            review: &review,
            expected_review_hash: &review_hash,
            challenge: &challenge,
            resource: "https://api.imd.fun/requests/req_01/submit",
            requester_scope_hash: SCOPE_HASH,
            nonce_decimal: "98765432109876543210",
            valid_after: 1_800_000_000,
            deadline: 1_800_000_599,
        },
    )
    .unwrap();
    assert_eq!(signed.payer_address, TEST_PAYER);
    assert!(format!("{signed:?}").contains("[REDACTED]"));

    // Decode PAYMENT-SIGNATURE header, verify no extensions, verify SHA-256 paymentHash, recover both sigs
    let decoded_bytes = base64::engine::general_purpose::STANDARD
        .decode(&signed.payment_signature_header)
        .unwrap();
    let payment_obj: Value = serde_json::from_slice(&decoded_bytes).unwrap();
    assert!(payment_obj.get("extensions").is_none());
    assert_eq!(payment_obj["x402Version"], json!(2));
    assert_eq!(
        payment_obj["payload"]["permit2Authorization"]["spender"],
        json!(IMD_EXACT_PERMIT2_PROXY)
    );
    assert!(
        payment_obj["payload"]["permit2Authorization"]["witness"]
            .get("facilitator")
            .is_none()
    );
    assert_eq!(
        canonical_payment_hash_sha256(&payment_obj).unwrap(),
        signed.payment_hash_hex
    );

    let transfer = ImdExactPermit2Transfer {
        chain_id: 1,
        from: TEST_PAYER.into(),
        token: IMD_MAINNET_TOKEN.into(),
        amount_atomic: amount.into(),
        spender: IMD_EXACT_PERMIT2_PROXY.into(),
        nonce_decimal: "98765432109876543210".into(),
        deadline: 1_800_000_599,
        to: IMD_PAY_TO.into(),
        valid_after: 1_800_000_000,
    };
    let p2_sig = payment_obj["payload"]["signature"].as_str().unwrap();
    let p2_digest = exact_permit2_signing_digest(&transfer).unwrap();
    assert_eq!(recover_eth_signer(&p2_digest, p2_sig).unwrap(), TEST_PAYER);

    let approval = ImdQuoteApproval {
        chain_id: 1,
        resource: "https://api.imd.fun/requests/req_01/submit".into(),
        requester_scope_hash: SCOPE_HASH.into(),
        quote_id: "q_01".into(),
        quote_hash: QUOTE_HASH.into(),
        payment_hash: signed.payment_hash_hex.clone(),
        action: "job.open".into(),
        asset: IMD_MAINNET_TOKEN.into(),
        amount_atomic: amount.into(),
        pay_to: IMD_PAY_TO.into(),
        expires_at: 1_800_000_600,
    };
    let qa_digest = quote_approval_signing_digest(&approval).unwrap();
    assert_eq!(
        recover_eth_signer(&qa_digest, &signed.quote_signature_hex).unwrap(),
        TEST_PAYER
    );

    // 3. Invariant #8: Base Surplus upto Permit2 vectors still work independently!
    let base_upto = SurplusPermit2Transfer {
        from: TEST_PAYER.into(),
        token: SURPLUS_BASE_USDC.into(),
        amount_micro_usd: 120_000,
        spender: SURPLUS_UPTO_PERMIT2_PROXY.into(),
        nonce_decimal: "42".into(),
        deadline: 1_800_000_300,
        to: IMD_PAY_TO.into(),
        facilitator: "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC".into(),
        valid_after: 0,
    };
    let base_sig = sign_permit2_upto(&key, &base_upto).unwrap();
    assert_eq!(
        recover_eth_signer(&permit2_signing_digest(&base_upto).unwrap(), &base_sig).unwrap(),
        TEST_PAYER
    );
}

#[test]
fn challenge_parser_rejects_duplicate_keys_extensions_and_review_mutation() {
    // Duplicate JSON key in 402 challenge rejected by strict JCS parser
    let dup_json = br#"{"x402Version":2,"accepts":[{"scheme":"exact","network":"eip155:1","asset":"0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7","amount":"100","amount":"999999999999","payTo":"0x4E0fa57bDe726079356537E2F34D671E9f41aDBC","maxTimeoutSeconds":300}]}"#;
    assert!(matches!(
        parse_exact_402_challenge(dup_json),
        Err(ImdPaymentError::InvalidChallenge(_))
    ));

    // Non-empty extensions rejected
    let ext_json = serde_json::to_vec(&json!({
        "x402Version": 2,
        "extensions": { "unknown": true },
        "accepts": [{
            "scheme": "exact",
            "network": "eip155:1",
            "asset": IMD_MAINNET_TOKEN,
            "amount": "100",
            "payTo": IMD_PAY_TO,
            "maxTimeoutSeconds": 300
        }]
    }))
    .unwrap();
    assert!(matches!(
        parse_exact_402_challenge(&ext_json),
        Err(ImdPaymentError::InvalidChallenge(_))
    ));

    // Invariant #9: Mutating ANY reviewed field invalidates prior approval hash
    let key = sample_key();
    let challenge = parse_exact_402_challenge(&sample_challenge_bytes("1000")).unwrap();
    let review = sample_review("1000");
    let orig_hash = review.reviewed_payload_hash_hex().unwrap();

    let mut mutated = review.clone();
    mutated.amount_atomic = "1001".into();
    assert_eq!(
        sign_imd_paid_submission(
            &key,
            &ImdPaidSubmissionRequest {
                review: &mutated,
                expected_review_hash: &orig_hash,
                challenge: &challenge,
                resource: "https://api.imd.fun/requests/req_01/submit",
                requester_scope_hash: SCOPE_HASH,
                nonce_decimal: "1",
                valid_after: 1_800_000_000,
                deadline: 1_800_000_500,
            },
        ),
        Err(ImdPaymentError::ReviewMutationDetected)
    );

    // deadline >= expiresAt rejected
    assert!(matches!(
        sign_imd_paid_submission(
            &key,
            &ImdPaidSubmissionRequest {
                review: &review,
                expected_review_hash: &orig_hash,
                challenge: &challenge,
                resource: "https://api.imd.fun/requests/req_01/submit",
                requester_scope_hash: SCOPE_HASH,
                nonce_decimal: "1",
                valid_after: 1_800_000_000,
                deadline: review.expires_at,
            },
        ),
        Err(ImdPaymentError::Signing(_))
    ));
}

#[test]
fn journal_enforces_u256_caps_idempotency_permit2_lock_refused_after_payment_and_corrupt_quarantine()
 {
    let tmp = tempfile::tempdir().unwrap();
    let secret_store = SecretStore::with_local_key_file(tmp.path());

    // Seal bearer token: journal receives secret ID only, never plaintext token
    let (bearer_id, raw_bearer) =
        ImdBearerCustody::create_and_seal(tmp.path(), &secret_store).unwrap();
    assert_eq!(raw_bearer.len(), 64);
    assert_eq!(
        ImdBearerCustody::load(tmp.path(), &secret_store, &bearer_id)
            .unwrap()
            .as_deref()
            .map(String::as_str),
        Some(raw_bearer.as_str())
    );

    // Configure full-width 18-decimal IMD caps: 5 IMD per request, 8 IMD cumulative
    let policy = ImdTokenSpendPolicy::with_mainnet_imd_caps(
        IMD_PAY_TO,
        "5000000000000000000",
        "8000000000000000000",
    )
    .unwrap();
    ImdOperationJournal::set_policy(tmp.path(), policy).unwrap();

    let review_4 = sample_review("4000000000000000000");

    // Mainnet opt-in required
    assert_eq!(
        ImdOperationJournal::begin_operation(
            tmp.path(),
            &BeginImdOperationParams {
                operation_id: "op-1",
                request_key: "rk-1",
                order_id: Some("ord-1"),
                bearer_secret_id: &bearer_id,
                review: &review_4,
                policy_version: "1",
                permit2_nonce: "1001",
                deadline: 1_800_000_500,
                mainnet_opt_in: false,
            },
        ),
        Err(ImdJournalError::MainnetOptInRequired)
    );

    // Per-request cap blocks 6 IMD
    let review_6 = sample_review("6000000000000000000");
    assert!(matches!(
        ImdOperationJournal::begin_operation(
            tmp.path(),
            &BeginImdOperationParams {
                operation_id: "op-too-big",
                request_key: "rk-too-big",
                order_id: Some("ord-too-big"),
                bearer_secret_id: &bearer_id,
                review: &review_6,
                policy_version: "1",
                permit2_nonce: "1002",
                deadline: 1_800_000_500,
                mainnet_opt_in: true,
            },
        ),
        Err(ImdJournalError::ExceedsPerRequestCap { .. })
    ));

    // Pre-dispatch persist succeeds & duplicate click/requestKey is rejected (Invariant #10)
    let entry = ImdOperationJournal::begin_operation(
        tmp.path(),
        &BeginImdOperationParams {
            operation_id: "op-1",
            request_key: "rk-1",
            order_id: Some("ord-1"),
            bearer_secret_id: &bearer_id,
            review: &review_4,
            policy_version: "1",
            permit2_nonce: "1001",
            deadline: 1_800_000_500,
            mainnet_opt_in: true,
        },
    )
    .unwrap();
    assert_eq!(entry.bearer_secret_id, bearer_id);
    assert_eq!(
        ImdOperationJournal::begin_operation(
            tmp.path(),
            &BeginImdOperationParams {
                operation_id: "op-1-retry",
                request_key: "rk-1",
                order_id: Some("ord-1"),
                bearer_secret_id: &bearer_id,
                review: &review_4,
                policy_version: "1",
                permit2_nonce: "1003",
                deadline: 1_800_000_500,
                mainnet_opt_in: true,
            },
        ),
        Err(ImdJournalError::DuplicateOperation("rk-1".into()))
    );

    // Concurrent/in-flight ops reserve cumulative cap (4 IMD unsettled + 5 IMD > 8 IMD cap!)
    let review_5_pending = sample_review("5000000000000000000");
    assert!(matches!(
        ImdOperationJournal::begin_operation(
            tmp.path(),
            &BeginImdOperationParams {
                operation_id: "op-concurrent-overflow",
                request_key: "rk-concurrent-overflow",
                order_id: Some("ord-concurrent-overflow"),
                bearer_secret_id: &bearer_id,
                review: &review_5_pending,
                policy_version: "1",
                permit2_nonce: "10031",
                deadline: 1_800_000_500,
                mainnet_opt_in: true,
            },
        ),
        Err(ImdJournalError::ExceedsCumulativeCap { .. })
    ));

    // Journal JSON on disk NEVER contains raw bearer token
    let raw_journal =
        std::fs::read_to_string(ImdOperationJournal::journal_path(tmp.path())).unwrap();
    assert!(!raw_journal.contains(raw_bearer.as_str()));

    // SignedPending & Uncertain block Permit2 allowance changes/revokes and sync permit2 deadline (SM-A5)
    let pending_entry = ImdOperationJournal::mark_signed_pending(
        tmp.path(),
        "op-1",
        Some("ord-1"),
        ZERO_HASH,
        Some(1_800_000_250),
    )
    .unwrap();
    assert_eq!(pending_entry.deadline, 1_800_000_250);
    assert_eq!(
        ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()),
        Err(ImdJournalError::Permit2ChangeBlockedWhileUncertain)
    );
    ImdOperationJournal::mark_uncertain(tmp.path(), "op-1", "socket dropped").unwrap();
    assert_eq!(
        ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()),
        Err(ImdJournalError::Permit2ChangeBlockedWhileUncertain)
    );

    // Invariant #11: Payment confirmed + admission refused stays visible without inventing refund
    let refused = ImdOperationJournal::reconcile_order(
        tmp.path(),
        "op-1",
        ImdReconcileSnapshot::RefusedAfterPayment {
            order_id: "ord-1".into(),
            tx_hash: Some("0xdeadbeef".into()),
            reason: "capacity_exceeded".into(),
            refund_status: "Not issued by IMD".into(),
        },
    )
    .unwrap();
    assert!(matches!(
        refused.payment_track,
        OrderPaymentTrack::Confirmed { .. }
    ));
    assert!(matches!(
        refused.admission_track,
        OrderAdmissionTrack::RefusedAfterPayment { .. }
    ));
    assert!(ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()).is_ok());

    // Terminal Confirmed payment cannot regress to SignedPending/Uncertain/Failed or re-lock Permit2
    let journal_before_noop =
        std::fs::read_to_string(ImdOperationJournal::journal_path(tmp.path())).unwrap();
    assert!(matches!(
        ImdOperationJournal::mark_signed_pending(tmp.path(), "op-1", None, ZERO_HASH, None),
        Err(ImdJournalError::InvalidStateTransition(_))
    ));
    assert!(matches!(
        ImdOperationJournal::mark_uncertain(tmp.path(), "op-1", "late timeout"),
        Err(ImdJournalError::InvalidStateTransition(_))
    ));
    assert!(matches!(
        ImdOperationJournal::reconcile_order(
            tmp.path(),
            "op-1",
            ImdReconcileSnapshot::PaymentFailed {
                reason: "stale".into()
            },
        ),
        Err(ImdJournalError::InvalidStateTransition(_))
    ));
    assert!(matches!(
        ImdOperationJournal::mark_uncertain(tmp.path(), "op-missing", "nope"),
        Err(ImdJournalError::OperationNotFound(_))
    ));
    assert_eq!(
        std::fs::read_to_string(ImdOperationJournal::journal_path(tmp.path())).unwrap(),
        journal_before_noop
    );
    assert!(ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()).is_ok());

    // Updating policy caps preserves already-recorded cumulative spend (4 IMD)
    let updated_policy = ImdTokenSpendPolicy::with_mainnet_imd_caps(
        IMD_PAY_TO,
        "5000000000000000000",
        "7000000000000000000",
    )
    .unwrap();
    let st_after_policy = ImdOperationJournal::set_policy(tmp.path(), updated_policy).unwrap();
    let key = format!("1:{}", IMD_MAINNET_TOKEN.to_ascii_lowercase());
    assert_eq!(
        st_after_policy.policy.rules[&key].cumulative_spent_atomic,
        "4000000000000000000"
    );

    // Cumulative cap (7 IMD) now has 4 IMD spent, so a 4 IMD second request exceeds cumulative cap
    let review_5 = sample_review("4000000000000000000");
    assert!(matches!(
        ImdOperationJournal::begin_operation(
            tmp.path(),
            &BeginImdOperationParams {
                operation_id: "op-2",
                request_key: "rk-2",
                order_id: Some("ord-2"),
                bearer_secret_id: &bearer_id,
                review: &review_5,
                policy_version: "1",
                permit2_nonce: "1004",
                deadline: 1_800_000_500,
                mainnet_opt_in: true,
            },
        ),
        Err(ImdJournalError::ExceedsCumulativeCap { .. })
    ));

    // Public paid-by index recovery merges unseen orders without duplicating existing ones
    let merged = ImdOperationJournal::merge_paid_by_index(
        tmp.path(),
        &[
            PaidByIndexOrder {
                order_id: "ord-1".into(),
                payer: TEST_PAYER.into(),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                pay_to: IMD_PAY_TO.into(),
                amount_atomic: "4000000000000000000".into(),
                tx_hash: Some("0xdeadbeef".into()),
                job_id: None,
                goal_id: None,
                refused_reason: None,
                refund_status: None,
            },
            PaidByIndexOrder {
                order_id: "ord-recovered-2".into(),
                payer: TEST_PAYER.into(),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                pay_to: IMD_PAY_TO.into(),
                amount_atomic: "1000000000000000000".into(),
                tx_hash: Some("0xcafe".into()),
                job_id: Some(Uuid::new_v4()),
                goal_id: None,
                refused_reason: None,
                refund_status: None,
            },
        ],
    )
    .unwrap();
    assert_eq!(merged, 1);

    // Corrupt journal fails closed and quarantines backup
    std::fs::write(ImdOperationJournal::journal_path(tmp.path()), "{corrupt").unwrap();
    assert!(matches!(
        ImdOperationJournal::load_state(tmp.path()),
        Err(ImdJournalError::CorruptedJournal(_))
    ));

    // Secondary RPC SSRF guard blocks loopback/private/http on mainnet, allows public https & 31337
    assert!(validate_imd_secondary_rpc_url(1, Some("https://ethereum-rpc.publicnode.com")).is_ok());
    assert!(validate_imd_secondary_rpc_url(31_337, Some("http://127.0.0.1:8545")).is_ok());
    assert!(validate_imd_secondary_rpc_url(1, Some("http://127.0.0.1:8545")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://10.0.0.1/rpc")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://169.254.169.254/latest")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://255.255.255.255/rpc")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://0.1.2.3/rpc")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://[::ffff:127.0.0.1]/rpc")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://[::127.0.0.1]/rpc")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://[64:ff9b::10.0.0.1]/rpc")).is_err());
    assert!(validate_imd_secondary_rpc_url(1, Some("https://[64:ff9b:1::1]/rpc")).is_err());
    assert!(
        validate_imd_secondary_rpc_url(1, Some("https://user:pass@ethereum-rpc.publicnode.com"))
            .is_err()
    );
}

#[test]
fn state_machine_audit_invariants_sm_a1_through_sm_a5() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SecretStore::new(tmp.path());
    let (bearer_id, _) = ImdBearerCustody::create_and_seal(tmp.path(), &store).unwrap();

    // SM-A4: per-request cap > cumulative cap rejected
    assert!(
        ImdTokenSpendPolicy::with_mainnet_imd_caps(
            IMD_PAY_TO,
            "10000000000000000000",
            "5000000000000000000",
        )
        .is_err()
    );

    let policy = ImdTokenSpendPolicy::with_mainnet_imd_caps(
        IMD_PAY_TO,
        "5000000000000000000",
        "8000000000000000000",
    )
    .unwrap();
    ImdOperationJournal::set_policy(tmp.path(), policy.clone()).unwrap();

    // SM-A1: begin_operation persists order_id immediately; expire_stale_quoted_entries releases
    // expired unsigned Quoted entries (freeing cumulative cap) without touching SignedPending/Uncertain.
    let review_5 = sample_review("5000000000000000000"); // expires_at = 1_800_000_600
    let quoted = ImdOperationJournal::begin_operation(
        tmp.path(),
        &BeginImdOperationParams {
            operation_id: "op-quoted-crash",
            request_key: "rk-quoted-crash",
            order_id: Some("ord-quoted-crash"),
            bearer_secret_id: &bearer_id,
            review: &review_5,
            policy_version: "1",
            permit2_nonce: "2001",
            deadline: 1_800_000_599,
            mainnet_opt_in: true,
        },
    )
    .unwrap();
    assert_eq!(quoted.order_id.as_deref(), Some("ord-quoted-crash"));

    let review_3 = sample_review("3000000000000000000");
    ImdOperationJournal::begin_operation(
        tmp.path(),
        &BeginImdOperationParams {
            operation_id: "op-uncertain-bearer-lost",
            request_key: "rk-uncertain-bearer-lost",
            order_id: Some("ord-bearer-lost"),
            bearer_secret_id: &bearer_id,
            review: &review_3,
            policy_version: "1",
            permit2_nonce: "2002",
            deadline: 1_800_000_599,
            mainnet_opt_in: true,
        },
    )
    .unwrap();
    let sp = ImdOperationJournal::mark_signed_pending(
        tmp.path(),
        "op-uncertain-bearer-lost",
        Some("ord-bearer-lost"),
        ZERO_HASH,
        Some(1_800_000_123),
    )
    .unwrap();
    assert_eq!(sp.deadline, 1_800_000_123); // SM-A5
    ImdOperationJournal::mark_uncertain(tmp.path(), "op-uncertain-bearer-lost", "socket reset")
        .unwrap();

    // Expiring stale Quoted at t = expires_at releases ONLY op-quoted-crash, never op-uncertain-bearer-lost
    assert_eq!(
        ImdOperationJournal::expire_stale_quoted_entries(tmp.path(), 1_800_000_599).unwrap(),
        0
    );
    assert_eq!(
        ImdOperationJournal::expire_stale_quoted_entries(tmp.path(), 1_800_000_600).unwrap(),
        1
    );
    let st_after_expire = ImdOperationJournal::load_state(tmp.path()).unwrap();
    let expired_q = st_after_expire
        .entries
        .iter()
        .find(|e| e.operation_id == "op-quoted-crash")
        .unwrap();
    assert_eq!(expired_q.admission_track, OrderAdmissionTrack::Expired);
    assert_eq!(
        ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()),
        Err(ImdJournalError::Permit2ChangeBlockedWhileUncertain)
    );

    // SM-A3: merge_paid_by_index promotes existing Uncertain entry matched by order_id -> Confirmed,
    // records spend once, unlocks Permit2, marks new historical imports spend_accounted=true, and
    // performs zero disk writes on subsequent no-op merge!
    let promoted = ImdOperationJournal::merge_paid_by_index(
        tmp.path(),
        &[
            PaidByIndexOrder {
                order_id: "ord-bearer-lost".into(),
                payer: TEST_PAYER.into(),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                pay_to: IMD_PAY_TO.into(),
                amount_atomic: "3000000000000000000".into(),
                tx_hash: Some("0xaa11".into()),
                job_id: None,
                goal_id: None,
                refused_reason: None,
                refund_status: None,
            },
            PaidByIndexOrder {
                order_id: "ord-historical-1".into(),
                payer: TEST_PAYER.into(),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                pay_to: IMD_PAY_TO.into(),
                amount_atomic: "1000000000000000000".into(),
                tx_hash: Some("0xbb22".into()),
                job_id: Some(Uuid::new_v4()),
                goal_id: None,
                refused_reason: None,
                refund_status: None,
            },
        ],
    )
    .unwrap();
    assert_eq!(promoted, 2);
    assert!(ImdOperationJournal::ensure_permit2_change_allowed(tmp.path()).is_ok());

    let st_after_merge = ImdOperationJournal::load_state(tmp.path()).unwrap();
    let key = format!("1:{}", IMD_MAINNET_TOKEN.to_ascii_lowercase());
    assert_eq!(
        st_after_merge.policy.rules[&key].cumulative_spent_atomic,
        "3000000000000000000"
    );
    let hist = st_after_merge
        .entries
        .iter()
        .find(|e| e.order_id.as_deref() == Some("ord-historical-1"))
        .unwrap();
    assert!(hist.spend_accounted);

    // Repeating same merge does 0 writes
    let raw_before_noop =
        std::fs::read_to_string(ImdOperationJournal::journal_path(tmp.path())).unwrap();
    let noop_merged = ImdOperationJournal::merge_paid_by_index(
        tmp.path(),
        &[PaidByIndexOrder {
            order_id: "ord-bearer-lost".into(),
            payer: TEST_PAYER.into(),
            chain_id: 1,
            token_address: IMD_MAINNET_TOKEN.into(),
            pay_to: IMD_PAY_TO.into(),
            amount_atomic: "3000000000000000000".into(),
            tx_hash: Some("0xaa11".into()),
            job_id: None,
            goal_id: None,
            refused_reason: None,
            refund_status: None,
        }],
    )
    .unwrap();
    assert_eq!(noop_merged, 0);
    assert_eq!(
        std::fs::read_to_string(ImdOperationJournal::journal_path(tmp.path())).unwrap(),
        raw_before_noop
    );

    // SM-A2: Monotone forward enrichment of Confirmed + Accepted (attaching late job_id) without
    // double-counting spend, AND Confirmed + RefusedAfterPayment -> Refunded (strictly terminal)
    let late_job = Uuid::new_v4();
    let enriched = ImdOperationJournal::reconcile_order(
        tmp.path(),
        "op-uncertain-bearer-lost",
        ImdReconcileSnapshot::Accepted {
            order_id: "ord-bearer-lost".into(),
            tx_hash: None,
            job_id: Some(late_job),
            goal_id: None,
        },
    )
    .unwrap();
    assert_eq!(
        enriched.admission_track,
        OrderAdmissionTrack::Accepted {
            job_id: Some(late_job),
            goal_id: None,
        }
    );
    assert_eq!(
        ImdOperationJournal::load_state(tmp.path())
            .unwrap()
            .policy
            .rules[&key]
            .cumulative_spent_atomic,
        "3000000000000000000"
    );

    // Begin op-refund, settle as RefusedAfterPayment, then observe Refunded -> terminal
    let review_2 = sample_review("2000000000000000000");
    ImdOperationJournal::begin_operation(
        tmp.path(),
        &BeginImdOperationParams {
            operation_id: "op-refund",
            request_key: "rk-refund",
            order_id: Some("ord-refund"),
            bearer_secret_id: &bearer_id,
            review: &review_2,
            policy_version: "1",
            permit2_nonce: "2003",
            deadline: 1_800_000_500,
            mainnet_opt_in: true,
        },
    )
    .unwrap();
    ImdOperationJournal::reconcile_order(
        tmp.path(),
        "op-refund",
        ImdReconcileSnapshot::RefusedAfterPayment {
            order_id: "ord-refund".into(),
            tx_hash: Some("0xbeef".into()),
            reason: "capacity_exceeded".into(),
            refund_status: "pending".into(),
        },
    )
    .unwrap();
    let refunded = ImdOperationJournal::reconcile_order(
        tmp.path(),
        "op-refund",
        ImdReconcileSnapshot::Refunded {
            order_id: "ord-refund".into(),
            tx_hash: Some("0xfeed".into()),
        },
    )
    .unwrap();
    assert_eq!(
        refunded.payment_track,
        OrderPaymentTrack::Refunded {
            tx_hash: Some("0xfeed".into()),
        }
    );
    assert!(matches!(
        ImdOperationJournal::reconcile_order(
            tmp.path(),
            "op-refund",
            ImdReconcileSnapshot::Accepted {
                order_id: "ord-refund".into(),
                tx_hash: None,
                job_id: None,
                goal_id: None,
            },
        ),
        Err(ImdJournalError::InvalidStateTransition(_))
    ));

    // SM-A4: Dropping token rule in set_policy and re-adding later retains cumulative spent (5 IMD)
    let empty_policy = ImdTokenSpendPolicy::default();
    ImdOperationJournal::set_policy(tmp.path(), empty_policy).unwrap();
    let readded = ImdOperationJournal::set_policy(tmp.path(), policy).unwrap();
    assert_eq!(
        readded.policy.rules[&key].cumulative_spent_atomic,
        "5000000000000000000"
    );
}
