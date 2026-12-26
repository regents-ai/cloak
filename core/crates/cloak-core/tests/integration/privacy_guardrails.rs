use chrono::Utc;
use cloak_core::{
    GrantDecision, GuardrailAction, GuardrailInput, LinkabilityRisk, OwnDepositSignal, OwnExitSignal,
    PersonaAddress, PoolBucketCount, PrivacyShield, ReceiptVisibilityPolicy, RedactionMap,
    ShieldedAuthorityScope, ShieldedGrantLedger, ShieldedReservationStatus, ShieldedSpendRequest,
    evaluate_privacy_guardrails, plan_offline_privacy_schedule, suggest_clean_bucket,
};
use uuid::Uuid;

fn base_input() -> GuardrailInput {
    GuardrailInput {
        action: GuardrailAction::Withdraw, token_symbol: "USDC".into(), amount: 100.0, available_balance: Some(250.0),
        recipient_address: Some("0x1111111111111111111111111111111111111111".into()), own_deposit_address: Some("0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        known_personas: vec![PersonaAddress { label: "Taskmarket · Base".into(), address: "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into() }],
        own_deposits: vec![OwnDepositSignal { amount: 250.0, timestamp_unix: 1_700_000_000, depositor_address: Some("0xaaaa".into()), pool_leaves_at_deposit: Some(100) }],
        recent_exits: vec![], current_pool_leaves: Some(140), uses_relayer: true, via_tor: true, cross_wallet_gas_sponsor: None, now_unix: 1_700_200_000,
        pool_buckets: vec![PoolBucketCount { amount: 10.0, label: "10".into(), deposit_count: 80, exit_count: 75 }, PoolBucketCount { amount: 50.0, label: "50".into(), deposit_count: 60, exit_count: 55 }, PoolBucketCount { amount: 100.0, label: "100".into(), deposit_count: 120, exit_count: 110 }],
    }
}

#[test]
fn guardrails_catch_all_footguns_and_plan_offline_schedule() {
    let clean = evaluate_privacy_guardrails(&base_input());
    assert_eq!(clean.risk, LinkabilityRisk::Low); assert!(!clean.requires_explicit_ack && clean.findings.is_empty());

    let mut coll = base_input(); coll.recipient_address = coll.own_deposit_address.clone();
    assert!(evaluate_privacy_guardrails(&coll).findings.iter().any(|f| f.code == "self_address_collision"));
    coll.recipient_address = Some("0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()); coll.cross_wallet_gas_sponsor = Some("Venice · Base".into());
    let r2 = evaluate_privacy_guardrails(&coll);
    assert!(r2.findings.iter().any(|f| f.code == "cross_persona_collision") && r2.findings.iter().any(|f| f.code == "cross_wallet_gas_sponsor"));

    let mut j = base_input();
    j.own_deposits = vec![OwnDepositSignal { amount: 73.12, timestamp_unix: 1_700_199_000, depositor_address: Some("0x1".into()), pool_leaves_at_deposit: Some(135) }, OwnDepositSignal { amount: 64.30, timestamp_unix: 1_700_199_500, depositor_address: Some("0x2".into()), pool_leaves_at_deposit: Some(137) }];
    j.amount = 137.42; j.available_balance = Some(137.42);
    let rj = evaluate_privacy_guardrails(&j);
    assert!(rj.requires_explicit_ack && ["subset_sum_round_trip", "cooldown_too_soon", "jagged_full_exit", "cross_depositor_merge"].iter().all(|c| rj.findings.iter().any(|f| f.code == *c)));
    assert_eq!(rj.suggested_bucket.as_ref().unwrap().suggested_amount, "100");

    let mut sp = base_input(); sp.own_deposits = vec![OwnDepositSignal { amount: 147.83, timestamp_unix: 1_700_000_000, depositor_address: None, pool_leaves_at_deposit: Some(100) }];
    sp.recent_exits = vec![OwnExitSignal { amount: 100.0, timestamp_unix: 1_700_198_000 }]; sp.amount = 47.83;
    assert!(evaluate_privacy_guardrails(&sp).findings.iter().any(|f| f.code == "split_exit_round_trip"));

    let s = suggest_clean_bucket(0.0378142, "ETH", &[], false).unwrap();
    assert_eq!((s.suggested_amount.as_str(), s.remainder_formatted.as_deref()), ("0.01", Some("0.0278 ETH")));
    let sched = plan_offline_privacy_schedule(362.45, "USDC", &[], 1_700_000_000);
    assert_eq!(sched.legs.iter().map(|l| l.amount.as_str()).collect::<Vec<_>>(), vec!["250", "100", "10"]);
    assert_eq!(sched.unshielded_remainder.as_deref(), Some("2.45 USDC")); assert!(sched.total_wait_hours >= 12);
}

#[test]
fn shielded_grant_ledger_and_private_data_mask_enforce_boundaries() {
    let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("shielded-grants.json"); let now = Utc::now();
    let scope = ShieldedAuthorityScope { grant_id: Uuid::new_v4(), rail_id: "privacy-pools-v2".into(), asset_symbol: "USDC".into(), max_single_spend_atomic: 50_000_000, remaining_budget_atomic: 75_000_000, allowed_merchants: vec!["venice.x402".into()], requires_host_owner_approval: true, receipt_visibility: ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly, expires_at: None, revoked_at: None };
    let gid = scope.grant_id; let mut ledger = ShieldedGrantLedger::open(path.clone()); ledger.upsert_scope(scope).unwrap();
    let req = ShieldedSpendRequest { merchant_id: "venice.x402".into(), asset_symbol: "USDC".into(), amount_atomic: 40_000_000, host_owner_approved: false, requests_note_secret_or_witness: false, requested_receipt_visibility: ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly };
    let digest = "sha256:0123456789abcdef0123456789abcdef".to_string();
    let prop = ledger.propose_or_reserve(gid, "Hermes", &req, digest.clone(), None, false, now).unwrap();
    assert_eq!((prop.status, ledger.scopes()[0].remaining_budget_atomic), (ShieldedReservationStatus::PendingOwnerApproval, 75_000_000));
    assert!(matches!(ledger.approve_pending(prop.reservation_id, "sha256:wrong", now), Err(GrantDecision::Denied { code, .. }) if code == "plan_digest_mismatch"));
    assert_eq!(ledger.approve_pending(prop.reservation_id, &digest, now).unwrap().status, ShieldedReservationStatus::Reserved);
    let mut reopened = ShieldedGrantLedger::open(path); let mut appr = req.clone(); appr.host_owner_approved = true;
    assert!(matches!(reopened.propose_or_reserve(gid, "Hermes", &appr, digest.clone(), None, false, now), Err(GrantDecision::Denied { code, .. }) if code == "budget_exceeded"));
    assert_eq!(reopened.release_reservation(prop.reservation_id, now).unwrap().status, ShieldedReservationStatus::Released);
    assert_eq!(reopened.scopes()[0].remaining_budget_atomic, 75_000_000);

    let mut bad = base_input(); bad.recipient_address = bad.own_deposit_address.clone();
    assert!(matches!(reopened.propose_or_reserve(gid, "Claude", &req, digest.clone(), Some(&bad), false, now), Err(GrantDecision::Denied { code, .. }) if code == "privacy_guardrail_blocked"));
    // SM-1: crash recovery (Reserved -> OutcomeUnknown preserves hold), non-eviction under pending flood, corrupt quarantine fail-closed, and cycle-aware large planner.
    let p2 = reopened.propose_or_reserve(gid, "Hermes", &req, digest.clone(), None, false, now).unwrap();
    reopened.approve_pending(p2.reservation_id, &digest, now).unwrap();
    assert_eq!(reopened.recover_stale_reserved(now, now).unwrap(), 1);
    assert_eq!(reopened.reservations().iter().find(|r| r.reservation_id == p2.reservation_id).unwrap().status, ShieldedReservationStatus::OutcomeUnknown);
    assert_eq!(reopened.scopes()[0].remaining_budget_atomic, 35_000_000);
    for i in 0..64 { let r_small = ShieldedSpendRequest { amount_atomic: 1_000_000, ..req.clone() }; reopened.propose_or_reserve(gid, "Flood", &r_small, format!("{digest}{i:02}"), None, false, now).unwrap(); }
    assert!(matches!(reopened.propose_or_reserve(gid, "Flood", &ShieldedSpendRequest { amount_atomic: 1_000_000, ..req.clone() }, format!("{digest}ff"), None, false, now), Err(GrantDecision::Denied { code, .. }) if code == "pending_queue_full"));
    assert!(reopened.reservations().iter().any(|r| r.reservation_id == p2.reservation_id));
    assert_eq!(reopened.settle_reservation(p2.reservation_id, "0xtx".into(), now).unwrap().status, ShieldedReservationStatus::Settled);
    let corrupt_path = dir.path().join("corrupt-grants.json"); std::fs::write(&corrupt_path, b"{not json").unwrap();
    let mut bad_l = ShieldedGrantLedger::open(corrupt_path); assert!(bad_l.is_corrupt());
    assert!(matches!(bad_l.propose_or_reserve(gid, "Hermes", &req, digest, None, false, now), Err(GrantDecision::Denied { code, .. }) if code == "ledger_corrupt"));
    let big = plan_offline_privacy_schedule(12_345_678.90, "USDC", &[], 1_700_000_000);
    assert!(big.truncated_cycles_note.as_deref().unwrap_or("").contains("cycles") && big.unshielded_remainder.as_deref() == Some("3.9 USDC"));

    assert!(PrivacyShield::detect_secrets("nullifyingKey=0x1111111111111111111111111111111111111111111111111111111111111111").iter().any(|f| f.kind == "Shielded Wallet Secret"));
    let mut map = RedactionMap::new();
    let text = "Send to 0zk1qyq9x2k3m4n5p6q7r8s9t0u2v3w4x5y6z7a8c9d0e2f3g4h5j6k7m8n9p0q2r3s4 and commitment: 0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let (masked, count) = map.mask(text, &[]);
    assert!(count >= 2 && masked.contains("[SHIELDED_ADDR_1]") && masked.contains("[NOTE_REF_1]") && map.restore(&masked) == text);
}

#[test]
fn audit_overlay_tightening_path_boundaries_and_chat_history_purge() {
    use cloak_core::provider_registry::{ProviderOverlayEntry, ProviderRegistry, SignedCatalogOverlay};
    use cloak_core::storage::{NON_FINANCIAL_DATA_REL_PATHS, ProcessJobObject, purge_non_financial_app_data};
    use cloak_core::SecurityProfile;

    let mut reg = ProviderRegistry::bundled().clone();
    assert!(reg.validate_url("prime_inference", "https://api.pinference.ai/api/v1/models").is_ok());
    assert!(reg.validate_url("prime_inference", "https://api.pinference.ai/api/v1-evil/models").is_err());
    assert!(reg.validate_url("phala", "https://inference.phala.com/v1/models").is_ok());
    assert!(reg.validate_url("phala", "https://inference.phala.com/v1-evil/models").is_err());

    let tighten = SignedCatalogOverlay {
        catalog_revision: "2026-12-13.1".into(),
        providers: vec![ProviderOverlayEntry {
            id: "venice".into(),
            display_name: None,
            allowed_origins: Some(vec![]),
            required_profile: Some(SecurityProfile::PrivateCloud),
            capabilities: None,
            privacy_matrix: None,
        }],
    };
    reg.apply_overlay(&tighten).unwrap();
    assert!(reg.get("venice").unwrap().allowed_origins.is_empty());
    assert_eq!(reg.get("venice").unwrap().required_profile, SecurityProfile::PrivateCloud);
    assert!(reg.validate_url("venice", "https://api.venice.ai/api/v1/models").is_err());

    assert!(NON_FINANCIAL_DATA_REL_PATHS.contains(&"chat-history.sqlite3"));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("chat-history.sqlite3"), b"db").unwrap();
    std::fs::write(dir.path().join("credentials.enc"), b"keep").unwrap();
    std::fs::write(dir.path().join("spend-ledger.json"), b"keep").unwrap();
    purge_non_financial_app_data(dir.path()).unwrap();
    assert!(!dir.path().join("chat-history.sqlite3").exists());
    assert!(dir.path().join("credentials.enc").exists() && dir.path().join("spend-ledger.json").exists());
    assert!(ProcessJobObject::attach_pid(std::process::id()).is_err());
}
