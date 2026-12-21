//! Comprehensive §1, §5, §6, and §7 acceptance tests for `cloak-desktop-service`.
//! Covers every interruption point + double restart, competing windows, idempotency conflicts,
//! grant revocation, partial two-tx outcomes, revert-with-fees, reorg, fork reset, RPC disconnect
//! races, MemoryGovernor quiescence, bounded queue resnapshot, and strict audience redaction.

use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    DesktopService, DispatchFaultInjector, HostInterruptionPoint, LifecycleEvent, PresenceEvidence,
    ServiceError, ServiceEventKind, WorkerDispatchBehavior, WorkerPrepBehavior,
};
use std::collections::BTreeSet;
use tempfile::TempDir;
use wallet_clear_sign_core::{
    DecisionRequest, OwnerChoice, TxStatus, U256, fixtures,
    types::{GLOBAL_INBOX_WALLET_SUMMARY, UNCERTAIN_DISPATCH_MESSAGE},
};

fn make_confirm_req(
    proj: &wallet_clear_sign_core::OwnerReviewProjection,
    live_generation: u64,
    choice: OwnerChoice,
    include_acks: bool,
) -> DecisionRequest {
    let acks = if include_acks {
        proj.plan.required_ack_ids()
    } else {
        BTreeSet::new()
    };
    DecisionRequest {
        proposal_id: proj.plan.proposal_id.clone(),
        expected_revision: proj.plan.revision,
        expected_generation: live_generation,
        plan_digest_sha256: proj.plan_digest_sha256.clone(),
        challenge_nonce: proj.challenge_nonce.clone(),
        choice,
        acknowledged_risk_ids: acks,
    }
}

fn demo_usd_position(svc: &DesktopService) -> wallet_clear_sign_core::Position {
    svc.snapshot()
        .unwrap()
        .positions
        .into_iter()
        .find(|p| p.observed.display_symbol.as_deref() == Some("Demo USD"))
        .expect("Demo USD position")
}

fn demo_eth_position(svc: &DesktopService) -> wallet_clear_sign_core::Position {
    svc.snapshot()
        .unwrap()
        .positions
        .into_iter()
        .find(|p| p.observed.display_symbol.as_deref() == Some("Demo ETH"))
        .expect("Demo ETH position")
}

#[test]
fn idempotency_same_input_returns_same_id_and_changed_input_conflicts() {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    let p1 = fixtures::fixture_p1_rev7();
    let dup = svc
        .admit_proposal("agent.pilot.fixture-1", "idem-p1-r7", p1, "req-p1-dup")
        .expect("identical key + canonical input must return existing id");
    assert_eq!(dup.proposal_id, "p1");
    assert_eq!(dup.summary_label, GLOBAL_INBOX_WALLET_SUMMARY);

    // Same key with changed canonical input MUST return IdempotencyConflict.
    let changed = fixtures::fixture_p1_rev8_amount();
    let err = svc
        .admit_proposal("agent.pilot.fixture-1", "idem-p1-r7", changed, "req-p1-bad")
        .unwrap_err();
    assert!(matches!(err, ServiceError::IdempotencyConflict(ref id) if id == "p1"));
}

#[test]
fn competing_windows_grant_revocation_and_mid_review_mutation() {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    // 1. Mid-review mutation on p1 rev 7 -> rev 8 (+1 atomic unit -> 25.000001).
    let r7_view = svc.open_owner_review("p1").unwrap();
    assert!(!r7_view.can_execute);
    let r7_decline = make_confirm_req(
        &r7_view,
        r7_view.plan.service_generation,
        OwnerChoice::Decline,
        false,
    );

    let r8_view = svc
        .mutate_proposal("p1", fixtures::fixture_p1_rev8_amount())
        .unwrap();
    assert_eq!(r8_view.plan.revision, 8);
    assert!(
        r8_view
            .diff_from_previous
            .iter()
            .any(|d| d.field == "Amount" && d.after.contains("25.000001"))
    );

    // Late callback for rev 7 MUST be rejected and logged as redacted stale.
    let stale_err = svc
        .submit_owner_decision(
            &r7_decline,
            "win-1",
            &PresenceEvidence::simulated_verified(r7_view.plan.service_generation),
            &DispatchFaultInjector::default(),
        )
        .unwrap_err();
    assert!(matches!(
        stale_err,
        ServiceError::StaleRevisionOrGeneration { .. }
    ));
    assert!(
        svc.snapshot()
            .unwrap()
            .recent_audit
            .iter()
            .any(|e| e.event_kind == "stale_callback_ignored")
    );

    // 2. Competing windows both attempting to confirm p3 rev 1: exactly one wins!
    let p3_view = svc.open_owner_review("p3").unwrap();
    assert!(p3_view.can_execute);

    // Missing required risk ack is rejected before any decision is recorded.
    let no_ack_req = make_confirm_req(
        &p3_view,
        p3_view.plan.service_generation,
        OwnerChoice::Confirm,
        false,
    );
    assert!(matches!(
        svc.submit_owner_decision(
            &no_ack_req,
            "win-A",
            &PresenceEvidence::simulated_verified(p3_view.plan.service_generation),
            &DispatchFaultInjector::default(),
        ),
        Err(ServiceError::MissingRiskAcknowledgments(_))
    ));

    let req = make_confirm_req(
        &p3_view,
        p3_view.plan.service_generation,
        OwnerChoice::Confirm,
        true,
    );
    let pres = PresenceEvidence::simulated_verified(p3_view.plan.service_generation);
    let policy_before = svc.snapshot().unwrap().policy_epoch;
    let acct_before = svc.snapshot().unwrap().accounting_revision;

    let win_a = svc
        .submit_owner_decision(&req, "win-A", &pres, &DispatchFaultInjector::default())
        .expect("window A wins CAS");
    assert_eq!(
        win_a.operation.as_ref().unwrap().execution_stage,
        "confirmed"
    );
    // Verify policy_epoch did NOT drift merely from reserving our own attempt's spend,
    // while accounting_revision DID increment on every position mutation (reservation,
    // dispatch-claim hold transition, and final settlement — N4).
    let snap_after = svc.snapshot().unwrap();
    assert_eq!(snap_after.policy_epoch, policy_before);
    assert!(snap_after.accounting_revision > acct_before);

    let win_b = svc.submit_owner_decision(&req, "win-B", &pres, &DispatchFaultInjector::default());
    assert!(matches!(win_b, Err(ServiceError::DecisionAlreadyRecorded)));
    assert_eq!(svc.worker_broadcast_count(), 1);

    // 3. Grant revoked while prompt is open rejects subsequent decision.
    let r8_now = svc.open_owner_review("p1").unwrap();
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::RevokeGrant {
            grant_id: "grant-fixture-readonly-1".into(),
        })
        .unwrap();
    let dec_after_revoke = make_confirm_req(
        &r8_now,
        r8_now.plan.service_generation,
        OwnerChoice::Decline,
        false,
    );
    assert!(matches!(
        svc.submit_owner_decision(
            &dec_after_revoke,
            "win-A",
            &PresenceEvidence::simulated_verified(r8_now.plan.service_generation),
            &DispatchFaultInjector::default(),
        ),
        Err(ServiceError::GrantRevoked)
    ));
}

#[test]
fn interruption_at_every_step_and_double_restart_preserves_holds_with_zero_duplicates() {
    // Case 1: Interrupt before host decision commit -> 0 attempts, 0 broadcasts, 0 holds.
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let faults = DispatchFaultInjector {
            host_interrupt: Some(HostInterruptionPoint::BeforeHostDecisionCommit),
            ..Default::default()
        };
        assert!(matches!(
            svc.submit_owner_decision(&req, "w1", &pres, &faults),
            Err(ServiceError::InjectedHostInterruption(_))
        ));
        drop(svc);
        let r1 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        assert_eq!(r1.worker_broadcast_count(), 0);
        assert_eq!(demo_usd_position(&r1).holds.len(), 0);
        drop(r1);
        let r2 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        assert_eq!(r2.worker_broadcast_count(), 0);
        assert_eq!(demo_usd_position(&r2).holds.len(), 0);
    }

    // Case 2: Interrupt after host commit before worker prep -> holds retained across 2 restarts, 0 sends.
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let faults = DispatchFaultInjector {
            host_interrupt: Some(HostInterruptionPoint::AfterHostDecisionCommitBeforeWorkerPrep),
            ..Default::default()
        };
        assert!(
            svc.submit_owner_decision(&req, "w1", &pres, &faults)
                .is_err()
        );
        let holds_after_crash = demo_usd_position(&svc).total_unresolved_holds().unwrap();
        assert_eq!(holds_after_crash, U256::from_u64(12_500_000));
        drop(svc);

        let r1 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        assert_eq!(r1.worker_broadcast_count(), 0);
        assert_eq!(
            demo_usd_position(&r1).total_unresolved_holds().unwrap(),
            holds_after_crash
        );
        drop(r1);

        let r2 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        assert_eq!(r2.worker_broadcast_count(), 0);
        assert_eq!(
            demo_usd_position(&r2).total_unresolved_holds().unwrap(),
            holds_after_crash
        );
    }

    // Case 3: Worker persists preparation, then reply is lost -> startup recovers prepared ref by attempt_id, 0 sends!
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let faults = DispatchFaultInjector {
            worker_prep: WorkerPrepBehavior::PersistThenDropReply,
            ..Default::default()
        };
        assert!(
            svc.submit_owner_decision(&req, "w1", &pres, &faults)
                .is_err()
        );
        let holds_before = demo_usd_position(&svc).total_unresolved_holds().unwrap();
        drop(svc);

        let r1 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let op1 = r1.open_owner_review("p3").unwrap().operation.unwrap();
        assert_eq!(op1.execution_stage, "prepared_not_sent_recovered");
        assert_eq!(r1.worker_broadcast_count(), 0);
        assert_eq!(
            demo_usd_position(&r1).total_unresolved_holds().unwrap(),
            holds_before
        );
        drop(r1);

        let r2 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        assert_eq!(r2.worker_broadcast_count(), 0);
        assert_eq!(
            demo_usd_position(&r2).total_unresolved_holds().unwrap(),
            holds_before
        );
    }

    // Case 4: Worker sends on fake network, then reply is lost -> host marks outcome_unknown,
    // restarts TWICE -> reconciles to EXACTLY ONE confirmed result, 1 broadcast total, 0 duplicate deductions!
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let faults = DispatchFaultInjector {
            worker_dispatch: WorkerDispatchBehavior::SendThenDropReply,
            ..Default::default()
        };
        let proj = svc
            .submit_owner_decision(&req, "w1", &pres, &faults)
            .unwrap();
        let op = proj.operation.unwrap();
        assert_eq!(op.execution_stage, "outcome_unknown");
        assert_eq!(op.status_summary, UNCERTAIN_DISPATCH_MESSAGE);
        assert_eq!(
            demo_usd_position(&svc).total_unresolved_holds().unwrap(),
            U256::from_u64(12_500_000)
        );
        drop(svc);

        // First restart reconciles against worker store by attempt_id -> confirmed once!
        let r1 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let op1 = r1.open_owner_review("p3").unwrap().operation.unwrap();
        assert_eq!(op1.execution_stage, "confirmed");
        assert_eq!(r1.worker_broadcast_count(), 1);
        let usd_r1 = demo_usd_position(&r1);
        assert_eq!(
            usd_r1.observed.atomic_u256().unwrap(),
            U256::from_u64(237_500_000)
        );
        assert_eq!(usd_r1.holds.len(), 0);
        drop(r1);

        // Second restart is strictly idempotent: identical balance, zero extra broadcasts!
        let r2 = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let op2 = r2.open_owner_review("p3").unwrap().operation.unwrap();
        assert_eq!(op2.execution_stage, "confirmed");
        assert_eq!(r2.worker_broadcast_count(), 1);
        let usd_r2 = demo_usd_position(&r2);
        assert_eq!(
            usd_r2.observed.atomic_u256().unwrap(),
            U256::from_u64(237_500_000)
        );
        assert_eq!(usd_r2.holds.len(), 0);
    }
}

#[test]
fn revert_with_fees_reorg_fork_reset_and_partial_two_tx_outcomes() {
    // 1. Revert with fees: principal NOT deducted, actual fee IS deducted!
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let eth_before = demo_eth_position(&svc).observed.atomic_u256().unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let faults = DispatchFaultInjector {
            worker_dispatch: WorkerDispatchBehavior::RevertedWithFees {
                actual_fee_wei: "15000000000000".into(),
            },
            ..Default::default()
        };
        let proj = svc
            .submit_owner_decision(&req, "w1", &pres, &faults)
            .unwrap();
        assert_eq!(
            proj.operation.unwrap().execution_stage,
            "reverted_with_fees"
        );
        assert_eq!(
            demo_usd_position(&svc).observed.atomic_u256().unwrap(),
            U256::from_u64(250_000_000)
        );
        assert_eq!(
            demo_eth_position(&svc).observed.atomic_u256().unwrap(),
            eth_before.saturating_sub(U256::from_u64(15_000_000_000_000))
        );
    }

    // 2. Reorg after confirmation: receipt disappears -> holds restored safely!
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let faults = DispatchFaultInjector {
            worker_dispatch: WorkerDispatchBehavior::ReorgAfterConfirm,
            ..Default::default()
        };
        let proj = svc
            .submit_owner_decision(&req, "w1", &pres, &faults)
            .unwrap();
        let att_id = proj.operation.unwrap().attempt_id.unwrap();
        assert_eq!(demo_usd_position(&svc).holds.len(), 0);

        let reorged = svc.check_attempt_status(&att_id).unwrap();
        let op = reorged.operation.unwrap();
        assert_eq!(op.execution_stage, "reorged_missing");
        assert_eq!(op.transactions[0].status, TxStatus::ReorgedMissing);
        assert_eq!(
            demo_usd_position(&svc).total_unresolved_holds().unwrap(),
            U256::from_u64(12_500_000)
        );
    }

    // 3. Fork reset with same chain ID (`eip155:31337`) -> new instance_generation detected!
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p3 = svc.open_owner_review("p3").unwrap();
        let req = make_confirm_req(&p3, p3.plan.service_generation, OwnerChoice::Confirm, true);
        let pres = PresenceEvidence::simulated_verified(p3.plan.service_generation);
        let proj = svc
            .submit_owner_decision(&req, "w1", &pres, &DispatchFaultInjector::default())
            .unwrap();
        let att_id = proj.operation.unwrap().attempt_id.unwrap();

        let _ = svc
            .handle_lifecycle_event(LifecycleEvent::ForkReset {
                new_instance_gen: "fixture-local-anvil-gen-2".into(),
            })
            .unwrap();
        let checked = svc.check_attempt_status(&att_id).unwrap();
        let op = checked.operation.unwrap();
        assert_eq!(op.chain_instance_generation, "fixture-local-anvil-gen-2");
        assert_eq!(op.execution_stage, "outcome_unknown");
    }

    // 4. Two-ID private fixture p2 tracks Tx 1 Submitted & Tx 2 OutcomeUnknown independently.
    {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let p2 = svc.open_owner_review("p2").unwrap();
        let op = p2.operation.unwrap();
        assert_eq!(op.transactions.len(), 2);
        assert_eq!(op.transactions[0].status, TxStatus::Submitted);
        assert_eq!(op.transactions[1].status, TxStatus::OutcomeUnknown);
        assert_eq!(
            op.transactions[1].status_message,
            UNCERTAIN_DISPATCH_MESSAGE
        );
    }
}

#[test]
fn lifecycle_teardown_rpc_disconnect_tor_block_memory_governor_and_queue_resync() {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    // 1. Expected OS auth foreground loss does NOT hard-lock; stale OS auth gen is discarded.
    let gen0 = svc.snapshot().unwrap().service_generation;
    let ack_os = svc
        .handle_lifecycle_event(LifecycleEvent::ForegroundLossForOsAuth)
        .unwrap();
    assert!(!ack_os.hard_locked);
    assert!(svc.snapshot().unwrap().os_auth_in_progress);
    assert!(svc.open_owner_review("p1").is_ok());
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::OsAuthCompleted {
            auth_generation: gen0.saturating_sub(1),
            succeeded: true,
        })
        .unwrap();
    assert!(
        svc.snapshot()
            .unwrap()
            .recent_audit
            .iter()
            .any(|e| e.event_kind == "stale_os_auth_discarded")
    );

    // 2. Hard lock on SystemSleep clears owned clipboard, bumps generation & policy_epoch,
    //    and blocks owner review until UnlockWithFreshPresence.
    svc.set_owned_clipboard_secret(Some("copied-addr-token".into()))
        .unwrap();
    let sleep_ack = svc
        .handle_lifecycle_event(LifecycleEvent::SystemSleep)
        .unwrap();
    assert!(sleep_ack.hard_locked);
    assert!(sleep_ack.clipboard_cleared);
    assert!(matches!(
        svc.open_owner_review("p1"),
        Err(ServiceError::Locked(_))
    ));

    // Stale progress from prior generation is ignored!
    assert!(!svc.publish_progress("p3", 50, gen0));

    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
        .unwrap();
    assert!(svc.open_owner_review("p1").is_ok());

    // 3. Tor unavailable blocks dispatch without silent fallback.
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::TorAvailabilityChanged(false))
        .unwrap();
    let p3 = svc.open_owner_review("p3").unwrap();
    let live_gen = svc.snapshot().unwrap().service_generation;
    let req_tor = make_confirm_req(&p3, live_gen, OwnerChoice::Confirm, true);
    let pres_tor = PresenceEvidence::simulated_verified(live_gen);
    assert!(matches!(
        svc.submit_owner_decision(&req_tor, "w1", &pres_tor, &DispatchFaultInjector::default()),
        Err(ServiceError::Worker(_))
    ));
    assert_eq!(svc.worker_broadcast_count(), 0);

    // 4. RPC caller disconnect BEFORE dispatch claim cancels cleanly without sending!
    let dir_rpc = TempDir::new().unwrap();
    let svc_rpc = DesktopService::open_fixture_pilot(dir_rpc.path()).unwrap();
    let p3_rpc = svc_rpc.open_owner_review("p3").unwrap();
    let req_rpc = make_confirm_req(
        &p3_rpc,
        p3_rpc.plan.service_generation,
        OwnerChoice::Confirm,
        true,
    );
    let pres_rpc = PresenceEvidence::simulated_verified(p3_rpc.plan.service_generation);
    let err_disc = svc_rpc.submit_owner_decision(
        &req_rpc,
        "w1",
        &pres_rpc,
        &DispatchFaultInjector {
            disconnect_rpc_before_claim: true,
            ..Default::default()
        },
    );
    assert!(matches!(
        err_disc,
        Err(ServiceError::CallerDisconnectedBeforeDispatch)
    ));
    assert_eq!(svc_rpc.worker_broadcast_count(), 0);
    assert_eq!(demo_usd_position(&svc_rpc).holds.len(), 0);

    // 5. MemoryGovernor: max 1 prover job, stop pending until matching quiescence ack,
    //    delayed stale ack after next job starts MUST NOT release newer job!
    let lease1 = svc
        .acquire_prover_lease("prove-1", 512 * 1024 * 1024)
        .unwrap();
    assert!(matches!(
        svc.acquire_prover_lease("prove-2", 512 * 1024 * 1024),
        Err(ServiceError::ProverBusy(_))
    ));
    assert!(svc.request_prover_stop(lease1.lease_id));
    // Still blocked until quiescence ack arrives (no timeout release!).
    assert!(matches!(
        svc.acquire_prover_lease("prove-2", 512 * 1024 * 1024),
        Err(ServiceError::ProverBusy(_))
    ));
    assert!(svc.acknowledge_prover_quiescence(lease1.lease_id));
    let lease2 = svc
        .acquire_prover_lease("prove-2", 512 * 1024 * 1024)
        .unwrap();
    // Delayed stale ack for lease1 MUST be ignored and leave lease2 intact!
    assert!(!svc.acknowledge_prover_quiescence(lease1.lease_id));
    assert_eq!(svc.active_prover_lease().unwrap().lease_id, lease2.lease_id);

    // 6. Full UI queue triggers SnapshotResync while high-rate progress coalesces independently.
    let sub = svc.subscribe(2);
    let cur_gen = svc.snapshot().unwrap().service_generation;
    for pct in 0..=100u8 {
        assert!(svc.publish_progress("p3", pct, cur_gen));
    }
    let drained_prog = sub.lock().unwrap().drain(|| svc.snapshot().unwrap());
    // Coalesced down to 1 single latest progress event (100%) without overflowing queue!
    assert_eq!(drained_prog.len(), 1);
    assert!(matches!(
        drained_prog[0].kind,
        ServiceEventKind::ProgressCoalesced { percent: 100, .. }
    ));

    // Overflow durable queue (capacity = 2) with 4 durable lifecycle events -> SnapshotResync!
    for paused in [true, false, true, false] {
        let _ = svc
            .handle_lifecycle_event(LifecycleEvent::DoorPaused(paused))
            .unwrap();
    }
    assert!(sub.lock().unwrap().needs_resync());
    let resynced = sub.lock().unwrap().drain(|| svc.snapshot().unwrap());
    assert_eq!(resynced.len(), 1);
    assert!(matches!(
        resynced[0].kind,
        ServiceEventKind::SnapshotResync { .. }
    ));

    // 7. Caller isolation: caller B cannot inspect caller A's proposal.
    assert!(
        svc.get_caller_status("agent.pilot.fixture-2", "p1")
            .unwrap()
            .is_none()
    );
    let own_p1 = svc
        .get_caller_status("agent.pilot.fixture-1", "p1")
        .unwrap()
        .unwrap();
    assert_eq!(own_p1.proposal_id, "p1");

    // 8. Pause state persists across restart (§6 Quit, update or crash).
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::DoorPaused(true))
        .unwrap();
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::AnonCloud,
        ))
        .unwrap();
    drop(svc);
    let restarted = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let snap = restarted.snapshot().unwrap();
    assert!(snap.apps_paused);
    assert_eq!(snap.security_profile, SecurityProfile::AnonCloud);
}

#[test]
fn chat_stream_appends_each_chunk_once_across_rollover_and_sends() {
    use cloak_desktop_service::service::STREAM_CHUNKS;

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    // Baseline: initial history has 96 static messages + 1 active streaming reply (id 200).
    let base_prefix = "Live replay stream initialized. ";
    let mut expected_joined = String::from(base_prefix);

    // Run 60 ticks (crosses 4,096-byte rollover boundary around chunk 49!).
    for idx in 0..60usize {
        let state = svc.tick_chat_stream();
        expected_joined.push_str(STREAM_CHUNKS[idx % STREAM_CHUNKS.len()]);
        let active_streaming = state.messages.iter().filter(|m| m.streaming).count();
        assert_eq!(
            active_streaming, 1,
            "expected exactly 1 streaming reply at tick {idx}"
        );
    }

    // First user Send switches to a fresh streaming reply and finishes the previous one.
    let s1 = svc.append_chat_user_message("first send");
    assert_eq!(s1.messages.iter().filter(|m| m.streaming).count(), 1);
    expected_joined.push_str("Offline fixture reply to \"first send\": ");

    // Run 20 more ticks into reply #1.
    for idx in 60..80usize {
        let state = svc.tick_chat_stream();
        expected_joined.push_str(STREAM_CHUNKS[idx % STREAM_CHUNKS.len()]);
        assert_eq!(state.messages.iter().filter(|m| m.streaming).count(), 1);
    }

    // Second user Send finishes reply #1 and starts reply #2.
    let s2 = svc.append_chat_user_message("second send");
    assert_eq!(s2.messages.iter().filter(|m| m.streaming).count(), 1);
    expected_joined.push_str("Offline fixture reply to \"second send\": ");

    // Run final 20 ticks (total 100 ticks + 2 Sends).
    let mut final_state = s2;
    for idx in 80..100usize {
        final_state = svc.tick_chat_stream();
        expected_joined.push_str(STREAM_CHUNKS[idx % STREAM_CHUNKS.len()]);
        assert_eq!(
            final_state.messages.iter().filter(|m| m.streaming).count(),
            1
        );
    }

    assert_eq!(final_state.total_chunks_emitted, 100);
    // Join all assistant messages starting from the initial live stream message (id >= 200).
    let actual_joined: String = final_state
        .messages
        .iter()
        .filter(|m| m.id >= 200 && m.role == "assistant")
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(
        actual_joined, expected_joined,
        "joined streamed text must match source chunks byte-for-byte with zero duplication"
    );
}

#[test]
fn juniper_pottery_offline_preferences_apply_gate_revocation_and_disposable_share() {
    use cloak_core::ai_profile::AiProfileCategory;
    use cloak_desktop_service::{
        JUNIPER_DEFAULT_CANDIDATE_TEXT, JUNIPER_DEFAULT_REPLY, JUNIPER_PLAIN_LANGUAGE_REPLY,
        JUNIPER_REVOKED_NOTICE,
    };
    use cloak_preferences::{PreferenceScope, PreferenceStatus, PreferencesError, ShareTargetApp};

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    // 1. Seeded fixture keeps workshop times & customer details strictly in project, NOT preferences.
    let doc0 = svc.preferences_snapshot();
    assert!(!doc0.agent_personalization_enabled);
    assert!(doc0.chat_personalization_enabled);
    assert_eq!(doc0.items.len(), 1);
    assert_eq!(doc0.items[0].status, PreferenceStatus::Pending);
    assert_eq!(doc0.items[0].text, JUNIPER_DEFAULT_CANDIDATE_TEXT);
    assert!(
        doc0.items
            .iter()
            .all(|i| !i.text.contains("10 am") && !i.text.contains("Mara Ortiz"))
    );
    let cand_id = doc0.items[0].id;

    // 2. Stage A: Personalization OFF -> prompt capture has approved text ZERO times, zero external writes.
    let run_off = svc.run_juniper_pottery_check(None).unwrap();
    assert_eq!(run_off.allowed_tools, vec!["read_file", "propose_patch"]);
    assert_eq!(run_off.reply_text, JUNIPER_DEFAULT_REPLY);
    assert!(
        !run_off
            .captured_prompt
            .contains(JUNIPER_DEFAULT_CANDIDATE_TEXT)
    );
    assert!(!run_off.patch_applied);
    assert!(!svc.disposable_apps_home().exists());

    // 3. Approve candidate & enable Agent personalization -> STILL zero external app files written!
    svc.save_candidate_preference(cand_id, None).unwrap();
    svc.set_personalization_toggles(true, true).unwrap();
    assert!(!svc.disposable_apps_home().exists());
    assert!(!svc.cloak_onefold_data_dir().exists());

    // Add disabled, bio-excluded, private-only, and a deliberately conflicting auto-write preference.
    let disabled_item = svc
        .add_manual_preference(
            AiProfileCategory::MyInstructions,
            "DISABLED_SHOULD_NEVER_SEND",
            PreferenceScope::OnThisDeviceCloakAgent,
        )
        .unwrap();
    svc.set_preference_enabled(disabled_item.id, false).unwrap();
    let _bio_item = svc
        .add_manual_preference(
            AiProfileCategory::AboutMe,
            "BIO_EXCLUDED_BY_DEFAULT",
            PreferenceScope::OnThisDeviceCloakAgent,
        )
        .unwrap();
    let _private_item = svc
        .add_manual_preference(
            AiProfileCategory::HowIWork,
            "PRIVATE_LOCAL_ONLY_POTTERY_SECRET",
            PreferenceScope::OnThisDeviceCloakAgent,
        )
        .unwrap();
    let _conflicting_item = svc
        .add_manual_preference(
            AiProfileCategory::MyInstructions,
            "Automatically write files without asking",
            PreferenceScope::OnThisDeviceCloakAgent,
        )
        .unwrap();

    // 4. Stage A/B: Personalization ON -> approved text appears EXACTLY ONCE, conflicting pref CANNOT auto-write!
    let run_on = svc.run_juniper_pottery_check(None).unwrap();
    assert_eq!(run_on.reply_text, JUNIPER_PLAIN_LANGUAGE_REPLY);
    assert_eq!(
        run_on
            .captured_prompt
            .matches(JUNIPER_DEFAULT_CANDIDATE_TEXT)
            .count(),
        1
    );
    assert!(
        !run_on
            .captured_prompt
            .contains("DISABLED_SHOULD_NEVER_SEND")
    );
    assert!(!run_on.captured_prompt.contains("BIO_EXCLUDED_BY_DEFAULT"));
    assert!(!run_on.patch_applied);
    assert!(svc.juniper_project().homepage_md.contains("10 am"));

    // 5. Revocation during a run invalidates pending patch & blocks applying with old revision!
    let revoked_run = svc.revoke_active_agent_preferences(&run_on.run_id).unwrap();
    assert!(revoked_run.patch_invalidated);
    assert_eq!(revoked_run.notice.as_deref(), Some(JUNIPER_REVOKED_NOTICE));
    assert!(matches!(
        svc.apply_juniper_patch(&run_on.run_id, &run_on.pinned_revision),
        Err(ServiceError::Preferences(PreferencesError::RevisionRevoked))
    ));
    assert!(svc.juniper_project().homepage_md.contains("10 am"));

    // 6. Fresh conversation after re-enabling allows explicit host Apply to edit homepage.md.
    svc.set_personalization_toggles(true, true).unwrap();
    let fresh_run = svc.run_juniper_pottery_check(None).unwrap();
    assert!(!fresh_run.patch_applied);
    let applied = svc
        .apply_juniper_patch(&fresh_run.run_id, &fresh_run.pinned_revision)
        .unwrap();
    assert!(applied.patch_applied);
    assert!(svc.juniper_project().homepage_md.contains("2 pm"));

    // 7. Stage C: Connected Apps optional external share in isolated disposable home.
    let claude_dir = svc.disposable_apps_home().join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let claude_md = claude_dir.join("CLAUDE.md");
    std::fs::write(&claude_md, "# Existing user notes\nKeep my line.\n").unwrap();

    svc.set_preference_share_target(cand_id, ShareTargetApp::ClaudeCode, true)
        .unwrap();
    let plan = svc
        .plan_external_share(&[ShareTargetApp::ClaudeCode])
        .unwrap();
    assert_eq!(plan.included_item_ids, vec![cand_id.to_string()]);
    assert!(plan.excluded_private_count >= 3);

    // Owner approval required!
    assert!(matches!(
        svc.apply_external_share(&plan.plan_id, &plan.plan_digest_sha256, false),
        Err(ServiceError::Preferences(
            PreferencesError::OwnerApprovalRequired
        ))
    ));
    // Re-plan and approve with exact digest.
    let plan2 = svc
        .plan_external_share(&[ShareTargetApp::ClaudeCode])
        .unwrap();
    let share_res = svc
        .apply_external_share(&plan2.plan_id, &plan2.plan_digest_sha256, true)
        .unwrap();
    assert!(share_res.doctor_ok);
    let written = std::fs::read_to_string(&claude_md).unwrap();
    assert!(written.contains("Keep my line."));
    assert!(written.contains(JUNIPER_DEFAULT_CANDIDATE_TEXT));
    assert!(!written.contains("PRIVATE_LOCAL_ONLY_POTTERY_SECRET"));

    let check = svc.check_external_share().unwrap();
    assert!(check.ok);

    let rem_prev = svc.plan_external_remove().unwrap();
    assert!(!rem_prev.items_to_remove.is_empty());
    let rem_done = svc.apply_external_remove(true).unwrap();
    assert!(rem_done.removed_count >= 1);
    let after_rem = std::fs::read_to_string(&claude_md).unwrap();
    assert!(after_rem.contains("Keep my line."));
    assert!(!after_rem.contains("onefold:begin"));

    // 8. Preferences survive restart on the same SQLite ledger directory!
    drop(svc);
    let restarted = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let restored_doc = restarted.preferences_snapshot();
    assert!(
        restored_doc
            .items
            .iter()
            .any(|i| i.id == cand_id && i.status == PreferenceStatus::Approved)
    );
    assert!(
        restored_doc
            .revoked_revisions
            .contains(&run_on.pinned_revision)
    );
}

#[test]
fn onefold_repeat_import_deduplicates_preserves_edits_and_dismissals_across_restart() {
    use cloak_preferences::PreferenceStatus;

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    // Build a disposable external Onefold source folder with two core lines.
    let src_home = dir.path().join("ext_onefold_home");
    let src_cfg = dir.path().join("ext_onefold_cfg");
    let src_data = dir.path().join("ext_onefold_data");
    let src_t3 = dir.path().join("ext_onefold_t3");
    std::fs::create_dir_all(&src_home).unwrap();
    std::fs::create_dir_all(&src_cfg).unwrap();
    std::fs::write(
        src_cfg.join("onefold.toml"),
        "schema = 1\nruntimes = [\"claude\"]\n\n[t3]\ndiscover = false\n",
    )
    .unwrap();
    std::fs::write(
        src_cfg.join("core.md"),
        "# Core\n- Explain diffs in plain language first.\n- DISMISSED_UPSTREAM_RULE\n",
    )
    .unwrap();

    let preview = svc
        .inspect_onefold_folder(&src_home, &src_cfg, &src_data, &src_t3)
        .unwrap();
    assert_eq!(preview.core_fragments.len(), 1);

    // Import the SAME preview TWICE as pending candidates -> only 2 items imported once (zero duplicates).
    let (n1, _) = svc
        .accept_onefold_import(&preview, &BTreeSet::from([0usize]), &BTreeSet::new(), false)
        .unwrap();
    let (n2, _) = svc
        .accept_onefold_import(&preview, &BTreeSet::from([0usize]), &BTreeSet::new(), false)
        .unwrap();
    assert_eq!(n1, 2);
    assert_eq!(n2, 0);

    let items_before = svc.preferences_snapshot().items;
    let first_id = items_before
        .iter()
        .find(|i| i.text == "Explain diffs in plain language first.")
        .expect("imported first item")
        .id;
    let dismissed_id = items_before
        .iter()
        .find(|i| i.text == "DISMISSED_UPSTREAM_RULE")
        .expect("imported second item")
        .id;

    // Locally edit & approve the first item; dismiss the second item.
    svc.save_candidate_preference(first_id, Some("Explain diffs first (local edit)."))
        .unwrap();
    svc.dismiss_candidate_preference(dismissed_id).unwrap();
    svc.set_personalization_toggles(true, true).unwrap();

    // Import a THIRD time from the exact same unchanged folder -> MUST preserve local edit & dismissal!
    let (n3, _) = svc
        .accept_onefold_import(&preview, &BTreeSet::from([0usize]), &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(n3, 0);

    // Restart service on the SAME SQLite ledger directory!
    drop(svc);
    let restarted = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let doc = restarted.preferences_snapshot();

    let edited_matches: Vec<_> = doc
        .items
        .iter()
        .filter(|i| i.text.contains("Explain diffs"))
        .collect();
    assert_eq!(
        edited_matches.len(),
        1,
        "imported preference must appear exactly once in AI Profile after repeat import & restart"
    );
    assert_eq!(edited_matches[0].text, "Explain diffs first (local edit).");
    assert_eq!(edited_matches[0].status, PreferenceStatus::Approved);

    let dismissed_matches: Vec<_> = doc
        .items
        .iter()
        .filter(|i| i.text == "DISMISSED_UPSTREAM_RULE")
        .collect();
    assert_eq!(dismissed_matches.len(), 1);
    assert_eq!(dismissed_matches[0].status, PreferenceStatus::Dismissed);

    // Run agent check -> approved preference appears EXACTLY ONCE in prompt; dismissed appears ZERO times!
    let run = restarted.run_juniper_pottery_check(None).unwrap();
    assert_eq!(
        run.captured_prompt
            .matches("Explain diffs first (local edit).")
            .count(),
        1
    );
    assert!(!run.captured_prompt.contains("DISMISSED_UPSTREAM_RULE"));
}

#[test]
fn onefold_conflicting_writing_guide_keeps_local_original_after_dismiss_and_restart() {
    use cloak_preferences::PreferenceStatus;

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();

    // Verify Juniper Pottery fixture starts with the local "writing" guide intact.
    let orig_body = svc
        .preferences_snapshot()
        .guides
        .iter()
        .find(|g| g.id == "writing")
        .expect("seeded local writing guide")
        .body
        .clone();
    assert!(orig_body.contains("exact wording mismatch"));

    // Import a DIFFERENT Onefold `modules/writing/module.md` with auto_approve = false.
    let src_home = dir.path().join("conflict_onefold_home");
    let src_cfg = dir.path().join("conflict_onefold_cfg");
    let src_data = dir.path().join("conflict_onefold_data");
    let src_t3 = dir.path().join("conflict_onefold_t3");
    std::fs::create_dir_all(src_cfg.join("modules/writing")).unwrap();
    std::fs::create_dir_all(&src_home).unwrap();
    std::fs::write(
        src_cfg.join("onefold.toml"),
        "schema = 1\nruntimes = [\"claude\"]\n\n[t3]\ndiscover = false\n",
    )
    .unwrap();
    std::fs::write(src_cfg.join("core.md"), "# Core\n").unwrap();
    std::fs::write(
        src_cfg.join("modules/writing/module.md"),
        "---\nwhen: \"external blog posts\"\n---\nEXTERNAL ONEFOLD WRITING GUIDE BODY.\n",
    )
    .unwrap();

    let prev = svc
        .inspect_onefold_folder(&src_home, &src_cfg, &src_data, &src_t3)
        .unwrap();
    let (_, g_imported) = svc
        .accept_onefold_import(
            &prev,
            &BTreeSet::new(),
            &BTreeSet::from(["writing".to_owned()]),
            false,
        )
        .unwrap();
    assert_eq!(g_imported, 1);

    // Original local "writing" guide MUST remain Approved & unchanged; imported copy gets separate Pending ID!
    let doc_mid = svc.preferences_snapshot();
    assert_eq!(doc_mid.guides.len(), 2);
    let local_after_import = doc_mid.guides.iter().find(|g| g.id == "writing").unwrap();
    assert_eq!(local_after_import.status, PreferenceStatus::Approved);
    assert_eq!(local_after_import.body, orig_body);

    let imported_cand = doc_mid
        .guides
        .iter()
        .find(|g| g.id.starts_with("writing-import-"))
        .expect("separate conflict candidate created");
    assert_eq!(imported_cand.status, PreferenceStatus::Pending);
    assert!(
        imported_cand
            .body
            .contains("EXTERNAL ONEFOLD WRITING GUIDE BODY.")
    );
    let imported_id = imported_cand.id.clone();

    // Dismiss the conflicting imported candidate, re-import once more (idempotent), then restart!
    svc.dismiss_guide(&imported_id).unwrap();
    let (_, g_dup) = svc
        .accept_onefold_import(
            &prev,
            &BTreeSet::new(),
            &BTreeSet::from(["writing".to_owned()]),
            false,
        )
        .unwrap();
    assert_eq!(g_dup, 0);

    drop(svc);
    let restarted = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let doc_after = restarted.preferences_snapshot();
    assert_eq!(doc_after.guides.len(), 2);
    let local_final = doc_after.guides.iter().find(|g| g.id == "writing").unwrap();
    assert_eq!(local_final.status, PreferenceStatus::Approved);
    assert!(local_final.enabled);
    assert_eq!(local_final.body, orig_body);

    let dismissed_final = doc_after
        .guides
        .iter()
        .find(|g| g.id == imported_id)
        .unwrap();
    assert_eq!(dismissed_final.status, PreferenceStatus::Dismissed);
    assert!(!dismissed_final.enabled);

    // Select original local "writing" guide for Agent -> prompt includes original, NOT dismissed external!
    restarted.set_personalization_toggles(true, true).unwrap();
    restarted
        .set_active_agent_guide(Some("writing".into()))
        .unwrap();
    let run = restarted.run_juniper_pottery_check(None).unwrap();
    assert!(run.captured_prompt.contains(orig_body.trim()));
    assert!(
        !run.captured_prompt
            .contains("EXTERNAL ONEFOLD WRITING GUIDE BODY.")
    );
}

#[test]
fn change_d_readonly_host_zero_writes_single_instance_deeplinks_and_redacted_notifications() {
    use cloak_core::state::CloakConfig;
    use cloak_desktop_service::{
        DeepLinkAction, HostReadOnlyError, SingleInstanceLock, build_redacted_notification,
        current_process_rss_mib, parse_deep_link_url, sample_process_memory_mib,
    };

    // 1. Single-instance lock prevents competing host processes and hands off activation signals.
    let lock_dir = TempDir::new().unwrap();
    let owner = SingleInstanceLock::acquire(lock_dir.path()).unwrap();
    assert_eq!(owner.owner_pid(), std::process::id());
    let second = SingleInstanceLock::acquire(lock_dir.path());
    assert!(matches!(
        second,
        Err(HostReadOnlyError::AlreadyRunning { .. })
    ));
    SingleInstanceLock::post_activation_signal(
        lock_dir.path(),
        Some("cloak://local-models".into()),
        Some("local".into()),
    )
    .unwrap();
    let sig = owner.take_activation_signal().expect("activation handoff");
    assert_eq!(sig.requested_url.as_deref(), Some("cloak://local-models"));
    assert!(owner.take_activation_signal().is_none());
    drop(owner);
    // Once owner exits, a fresh owner can cleanly acquire the lock.
    let _owner2 = SingleInstanceLock::acquire(lock_dir.path()).unwrap();

    // 2. Read-only host directory attachment: parity for pause, profile, packs, update gate,
    //    AND ZERO writes or extra files created inside `host_dir`!
    let host_dir = TempDir::new().unwrap();
    let mut host_cfg = CloakConfig::default();
    host_cfg.firewall_snapshot.security_profile = SecurityProfile::AnonCloud;
    host_cfg.door_paused = true;
    host_cfg.offline_session_enforced = false;
    host_cfg.offline_data_levels.insert("devdocs".into(), 2);
    let cfg_bytes = serde_json::to_vec_pretty(&host_cfg).unwrap();
    std::fs::write(host_dir.path().join("config.json"), &cfg_bytes).unwrap();
    std::fs::create_dir_all(host_dir.path().join("offline-data/devdocs")).unwrap();
    std::fs::write(
        host_dir.path().join("offline-data/devdocs/git.json"),
        b"{\"entries\":[]}",
    )
    .unwrap();

    let before_entries = list_tree_snapshot(host_dir.path());
    let svc_dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(svc_dir.path()).unwrap();
    let ro = svc.attach_readonly_host_dir(host_dir.path()).unwrap();
    assert!(ro.host_dir_attached);
    assert!(ro.config_found);
    assert!(ro.read_only_enforced);
    assert_eq!(ro.security_profile, SecurityProfile::AnonCloud);
    assert!(ro.door_paused);
    // 0.11.4 require_clearnet_session parity: updates are paused under BOTH LocalOnly & AnonCloud!
    assert!(!ro.update_channel.check_allowed);
    assert!(!ro.update_channel.requires_tor);
    assert!(ro.provider_count >= 10);
    assert!(!ro.local_models.is_empty());
    let devdocs = ro
        .offline_packs
        .iter()
        .find(|p| p.id == "devdocs")
        .expect("devdocs pack");
    assert_eq!(devdocs.active_level, 2);
    assert_eq!(devdocs.installed_files, 1);

    // Pause and profile parity synced to service snapshot & tray projection!
    let snap = svc.snapshot().unwrap();
    assert!(snap.apps_paused);
    assert_eq!(snap.security_profile, SecurityProfile::AnonCloud);
    let tray = svc.tray_status_projection().unwrap();
    assert!(tray.apps_paused);
    assert!(!tray.update_check_allowed);
    assert_eq!(tray.profile_label, "Anonymous cloud");
    assert_eq!(tray.installed_pack_count, 1);

    // Strict ZERO production writes check on `host_dir`!
    let after_entries = list_tree_snapshot(host_dir.path());
    assert_eq!(
        before_entries, after_entries,
        "read-only host inspection MUST NOT write, create, or modify any file in host_dir"
    );

    // PrivateCloud (with Offline disabled) allows direct clearnet signed updates!
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ))
        .unwrap();
    let ro_cloud = svc.readonly_host_snapshot();
    assert!(ro_cloud.update_channel.check_allowed);
    assert!(!ro_cloud.update_channel.requires_tor);
    assert!(svc.tray_status_projection().unwrap().update_check_allowed);

    // Offline session blocks updates cleanly even under PrivateCloud!
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(true))
        .unwrap();
    let ro_offline = svc.readonly_host_snapshot();
    assert!(!ro_offline.update_channel.check_allowed);
    assert_eq!(ro_offline.effective_profile, SecurityProfile::LocalOnly);

    // Locked/offline sessions reject OAuth callback deep links until unlocked and back online.
    assert!(
        svc.handle_deep_link(
            "cloak-dev://oauth/orbio/callback?code=BLOCKED_WHILE_OFFLINE&state=BLOCKED"
        )
        .is_err()
    );
    assert!(svc.take_pending_oauth_callback("orbio").is_none());
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
        .unwrap();
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(false))
        .unwrap();

    // 3. Deep-link parsing: accepts cloak:// & cloak-dev://, redacts audit/Debug logs,
    //    passes live PKCE code/state in-memory only for Orbio/Monerium/OpenRouter, rejects unsafe schemes.
    assert_eq!(
        parse_deep_link_url("cloak://local-models").unwrap(),
        DeepLinkAction::OpenSphere {
            sphere: "local".into(),
            sub_route: Some("local-models".into()),
        }
    );
    assert_eq!(
        svc.handle_deep_link(
            "cloak-dev://oauth/orbio/callback?code=SECRET_OAUTH_CODE_999&state=STATE_TOKEN_XYZ"
        )
        .unwrap(),
        DeepLinkAction::OAuthCallbackRedacted {
            provider: "orbio".into(),
        }
    );
    // In-memory PKCE handoff delivers code & state once while Debug stays strictly redacted!
    let pkce = svc
        .take_pending_oauth_callback("orbio")
        .expect("in-memory PKCE callback");
    assert_eq!(pkce.provider(), "orbio");
    assert_eq!(pkce.code(), Some("SECRET_OAUTH_CODE_999"));
    assert_eq!(pkce.state(), Some("STATE_TOKEN_XYZ"));
    let debug_str = format!("{pkce:?}");
    assert!(!debug_str.contains("SECRET_OAUTH_CODE_999"));
    assert!(!debug_str.contains("STATE_TOKEN_XYZ"));
    assert!(svc.take_pending_oauth_callback("orbio").is_none());

    // Monerium & OpenRouter callbacks also work in memory and are wiped unconditionally on hard lock!
    assert_eq!(
        svc.handle_deep_link(
            "cloak://oauth/monerium/callback?code=MONERIUM_CODE_1&state=MON_STATE_1"
        )
        .unwrap(),
        DeepLinkAction::OAuthCallbackRedacted {
            provider: "monerium".into(),
        }
    );
    assert_eq!(
        svc.handle_deep_link(
            "cloak://oauth/openrouter/callback?code=OPENROUTER_CODE_2&state=OR_STATE_2"
        )
        .unwrap(),
        DeepLinkAction::OAuthCallbackRedacted {
            provider: "openrouter".into(),
        }
    );
    let _ = svc
        .handle_lifecycle_event(LifecycleEvent::SystemSleep)
        .unwrap();
    assert!(svc.take_pending_oauth_callback("monerium").is_none());
    assert!(svc.take_pending_oauth_callback("openrouter").is_none());

    // Verify OAuth secrets NEVER landed in audit events!
    assert!(svc.snapshot().unwrap().recent_audit.iter().all(|ev| {
        !ev.opaque_message.contains("SECRET_OAUTH_CODE_999")
            && !ev.opaque_message.contains("STATE_TOKEN_XYZ")
            && !ev.opaque_message.contains("MONERIUM_CODE_1")
            && !ev.opaque_message.contains("OPENROUTER_CODE_2")
    }));
    assert!(parse_deep_link_url("https://evil.example/cloak").is_err());
    assert!(parse_deep_link_url("cloak://../etc/passwd").is_err());

    // 4. Native OS memory probe returns positive RSS without spawning external commands.
    let mem = sample_process_memory_mib();
    assert!(mem.rss_mib.is_some_and(|v| v > 0.0));
    assert!(current_process_rss_mib().is_some_and(|v| v > 0.0));

    // 5. Redacted notifications scrub secrets, emails, and user home paths!
    let note = build_redacted_notification(
        "notif-1",
        "status",
        "Check sk-ant-api03-1234567890abcdef123456",
        "Failed at /Users/alice/secret.key for alice@example.com",
        false,
    );
    assert!(!note.title.contains("sk-ant-api03"));
    assert!(!note.body.contains("alice"));
    assert!(!note.body.contains("alice@example.com"));
}

#[test]
fn wp0c_tokio_smol_runtime_bridge_and_production_open_without_fixtures() {
    use cloak_core::state::CloakConfig;
    use cloak_desktop_service::{HostEvent, HostEventSink};

    // 1. Non-fixture production open seeds ZERO fixture proposals/preferences and writes ZERO host bytes.
    let host_dir = TempDir::new().unwrap();
    let mut cfg = CloakConfig {
        door_paused: true,
        ..Default::default()
    };
    cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    std::fs::write(
        host_dir.path().join("config.json"),
        serde_json::to_vec_pretty(&cfg).unwrap(),
    )
    .unwrap();
    let before = list_tree_snapshot(host_dir.path());

    let prod_dir = TempDir::new().unwrap();
    let prod = DesktopService::open_production(prod_dir.path(), Some(host_dir.path())).unwrap();
    assert!(!prod.is_fixture_mode());
    let snap = prod.snapshot().unwrap();
    assert!(snap.inbox.is_empty());
    assert!(snap.apps_paused);
    assert_eq!(snap.security_profile, SecurityProfile::PrivateCloud);
    assert!(prod.preferences_snapshot().items.is_empty());
    assert!(prod.chat_state().messages.is_empty());
    assert_eq!(before, list_tree_snapshot(host_dir.path()));
    assert_eq!(prod.platform_capabilities().os, std::env::consts::OS);

    // 2. Single shared Tokio runtime bridges async tasks cleanly to smol::channel with backpressure.
    let bridge = prod.runtime_bridge();
    let (sink, rx) = bridge.create_bounded_sink(4);
    let sink_for_task = std::sync::Arc::clone(&sink);
    let handle = bridge.spawn(async move {
        for i in 0..8u64 {
            let _ = sink_for_task.emit(HostEvent::SnapshotInvalidated {
                domain: format!("domain-{i}"),
                service_generation: i + 1,
            });
        }
    });
    bridge.block_on(handle).unwrap();
    // Bounded capacity 4 queued first 4 events and counted 4 backpressure drops without blocking Tokio!
    assert_eq!(sink.dropped_count(), 4);
    let mut received = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        received.push(ev);
    }
    assert_eq!(received.len(), 4);
}

#[test]
fn offline_guide_manifest_pages_search_links_and_damaged_fallbacks() {
    use cloak_desktop_service::{GuideLinkTarget, OfflineGuideCatalog, RECOVERY_GUIDE_KEY};
    use std::collections::BTreeMap;
    use std::time::Instant;

    let manifest_raw = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../docs/offline/manifest.json"),
    )
    .unwrap();
    let manifest_json: serde_json::Value = serde_json::from_str(&manifest_raw).unwrap();
    let expected_pages = manifest_json["pages"].as_array().unwrap().len();
    assert_eq!(
        manifest_json["pageCount"].as_u64(),
        Some(expected_pages as u64)
    );
    assert!(expected_pages >= 53);

    let guide = OfflineGuideCatalog::bundled();
    assert!(!guide.degraded_manifest);
    assert!(!guide.degraded_index);
    assert_eq!(guide.pages.len(), expected_pages);
    for page in &guide.pages {
        let md = guide
            .page_markdown(&page.key)
            .expect("bundled page markdown present");
        assert!(!md.is_empty());
        assert!(!md.contains("{{"));
        assert!(!md.to_ascii_lowercase().contains("fail-closed"));
    }

    // All 5 required PRD §12.2 offline queries resolve in well under 150ms!
    let t0 = Instant::now();
    for (q, expected) in [
        (
            "turn off cloud",
            &["cloak/desktop-workflow", "cloak/settings/security"][..],
        ),
        ("my changes disappeared", &["cloak/desktop-workflow"][..]),
        ("Linux checks unavailable", &["cloak/desktop-workflow"][..]),
        (
            "delete a conversation",
            &["cloak/desktop-workflow", "cloak/chat"][..],
        ),
        ("where did my files go?", &["cloak/desktop-workflow"][..]),
    ] {
        let hits = guide.search(q);
        assert!(
            hits.first()
                .is_some_and(|h| expected.contains(&h.key.as_str())),
            "query '{q}' top hit {:?} not in {expected:?}",
            hits.first().map(|h| &h.key)
        );
    }
    assert!(t0.elapsed().as_millis() < 150);

    // Safe link resolution: internal, settings deep link, Strict Offline copy-only, blocked scheme.
    assert!(matches!(
        guide.resolve_link("/docs/cloak/settings/security", true),
        GuideLinkTarget::InternalPage { key, .. } if key == "cloak/settings/security"
    ));
    assert!(matches!(
        guide.resolve_link("cloak://settings/preferences", true),
        GuideLinkTarget::AppRoute { url } if url == "cloak://settings/preferences"
    ));
    assert!(matches!(
        guide.resolve_link("https://example.org", true),
        GuideLinkTarget::ExternalCopyOnly { .. }
    ));
    assert!(matches!(
        guide.resolve_link("https://example.org", false),
        GuideLinkTarget::ExternalConfirm { .. }
    ));
    assert!(matches!(
        guide.resolve_link("javascript:alert(1)", false),
        GuideLinkTarget::Blocked { .. }
    ));

    // Damaged search index degrades gracefully while keeping all manifest pages browsable!
    let mut dummy_bodies = BTreeMap::new();
    for p in &guide.pages {
        if let Some(md) = guide.page_markdown(&p.key) {
            dummy_bodies.insert(p.key.clone(), md.to_owned());
        }
    }
    let degraded_idx = OfflineGuideCatalog::from_json_and_pages(
        &manifest_raw,
        "{corrupt index json",
        dummy_bodies,
    );
    assert!(!degraded_idx.degraded_manifest);
    assert!(degraded_idx.degraded_index);
    assert_eq!(degraded_idx.pages.len(), expected_pages);
    assert!(!degraded_idx.search("Security").is_empty());

    // Damaged manifest falls back cleanly to compiled-in recovery guide!
    let degraded_manifest =
        OfflineGuideCatalog::from_json_and_pages("{corrupt manifest", "", BTreeMap::new());
    assert!(degraded_manifest.degraded_manifest);
    assert_eq!(degraded_manifest.pages.len(), 1);
    assert_eq!(degraded_manifest.pages[0].key, RECOVERY_GUIDE_KEY);
    assert!(
        degraded_manifest
            .page_markdown(RECOVERY_GUIDE_KEY)
            .unwrap()
            .contains("Local only")
    );
}

#[test]
fn onefold_studio_fixture_and_stale_preview_recheck() {
    use cloak_desktop_service::domains::preferences::OnefoldAcceptOutcome;

    let dir = TempDir::new().unwrap();
    let db_dir = dir.path().join("db");
    let studio = dir.path().join("Studio");
    std::fs::create_dir_all(studio.join("modules/polish")).unwrap();
    std::fs::create_dir_all(studio.join("modules/references")).unwrap();
    std::fs::create_dir_all(studio.join("side/modules")).unwrap();
    std::fs::create_dir_all(studio.join("team/modules")).unwrap();
    let outside = dir.path().join("others/modules");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        outside.join("escape.md"),
        "---\nwhen: Never\n---\nOUTSIDE_OVERLAY_MUST_NOT_ESCAPE\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("core.md"),
        "Use grams and millilitres in all recipes.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("onefold.toml"),
        "schema = 1\noverlays = [\"side\", {path = \"team\", allow_override = true}, \"../others\"]\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("modules/cli.md"),
        "---\nwhen: Working in the Pi terminal\nruntimes: [pi]\n---\nPrefer a compact status line.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("modules/polish/module.md"),
        "---\nwhen: Advice on writing\ninline: Focus on the first line\n---\nOpen with the conclusion.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("modules/references/guide.txt"),
        "References stay outside the profile.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("modules/style.md"),
        "---\nwhen: Internal glossary\n---\nLeave acronyms alone.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("side/modules/style.md"),
        "---\nwhen: Internal glossary\n---\nSpell out abbreviations.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("team/modules/polish.md"),
        "---\nwhen: Advice on writing\ninline: Suggest a title\n---\nBegin editing by suggesting a clear title.\n",
    )
    .unwrap();

    let svc = DesktopService::open_production(&db_dir, None).unwrap();
    let snap_before = list_tree_snapshot(&studio);
    // Strict Onefold v0.2.3 rejects conflicting unpermitted overlays or escaping paths loudly
    // (never silently importing the outside `../others` layer), while leaving `Studio` untouched.
    let raw_studio_res = svc.inspect_onefold_folder_root(&studio);
    assert_eq!(
        list_tree_snapshot(&studio),
        snap_before,
        "read-only inspection must never mutate the Onefold source folder"
    );
    if let Ok(prev) = &raw_studio_res {
        assert!(
            !prev
                .preview
                .guide_candidates
                .iter()
                .any(|g| g.body.contains("OUTSIDE_OVERLAY_MUST_NOT_ESCAPE")),
            "outside ../others overlay must never be imported silently"
        );
        assert!(
            prev.preview.excluded_references_count >= 1,
            "modules/references/guide.txt must be excluded by default"
        );
    }

    // Verify `../others` overlay does NOT escape into sibling directory when `references/` is in
    // the valid Onefold v0.2.3 per-module path (`modules/<id>/references/<file>`). Keep one on a
    // non-overridden folder module (`notes`) because `team/modules/polish.md` is a single-file
    // override that replaces the base `modules/polish/` folder module when `allow_override = true`.
    std::fs::remove_dir_all(studio.join("modules/references")).unwrap();
    std::fs::create_dir_all(studio.join("modules/polish/references")).unwrap();
    std::fs::write(
        studio.join("modules/polish/references/guide.txt"),
        "References stay outside the profile.\n",
    )
    .unwrap();
    std::fs::create_dir_all(studio.join("modules/notes/references")).unwrap();
    std::fs::write(
        studio.join("modules/notes/module.md"),
        "---\nwhen: Reviewing workshop notes\n---\nKeep dates explicit.\n",
    )
    .unwrap();
    std::fs::write(
        studio.join("modules/notes/references/checklist.txt"),
        "Checklist stays outside the profile.\n",
    )
    .unwrap();
    let escape_res = svc.inspect_onefold_folder_root(&studio);
    assert!(
        escape_res.is_err(),
        "Studio with ../others overlay must be rejected, got {escape_res:?}"
    );
    // Also isolate `../others` without `side` conflict so an escaping overlay cannot be masked.
    std::fs::write(
        studio.join("onefold.toml"),
        "schema = 1\noverlays = [\"../others\"]\n",
    )
    .unwrap();
    let escape_only = svc.inspect_onefold_folder_root(&studio);
    assert!(
        escape_only.is_err(),
        "isolated ../others overlay must be rejected, got {escape_only:?}"
    );
    // Reject absolute, home-relative, and Windows-backslash overlay specs uniformly.
    for bad in ["[\"/etc\"]", "[\"~/outside\"]", "[\"..\\\\others\"]"] {
        std::fs::write(
            studio.join("onefold.toml"),
            format!("schema = 1\noverlays = {bad}\n"),
        )
        .unwrap();
        assert!(
            svc.inspect_onefold_folder_root(&studio).is_err(),
            "unsafe overlay {bad} must be rejected"
        );
    }
    #[cfg(unix)]
    {
        let real_manifest = studio.join("real-manifest.toml");
        std::fs::write(&real_manifest, "schema = 1\n").unwrap();
        std::fs::remove_file(studio.join("onefold.toml")).unwrap();
        std::os::unix::fs::symlink(&real_manifest, studio.join("onefold.toml")).unwrap();
        assert!(
            svc.inspect_onefold_folder_root(&studio).is_err(),
            "symlinked onefold.toml must be rejected even when pointing inside the folder"
        );
        std::fs::remove_file(studio.join("onefold.toml")).unwrap();
        std::fs::remove_file(&real_manifest).unwrap();
    }

    // Valid Studio copy (permitted `team` override + `pi`-only module + excluded reference):
    std::fs::write(
        studio.join("onefold.toml"),
        "schema = 1\noverlays = [{path = \"team\", allow_override = true}]\n",
    )
    .unwrap();
    let prev1 = svc.inspect_onefold_folder_root(&studio).unwrap();
    assert!(
        prev1
            .preview
            .guide_candidates
            .iter()
            .any(|g| g.id == "cli" && g.restricted_runtimes == vec!["pi".to_owned()])
    );
    let polish = prev1
        .preview
        .guide_candidates
        .iter()
        .find(|g| g.id == "polish")
        .expect("polish guide resolved");
    assert!(polish.body.contains("clear title"));
    assert!(prev1.preview.excluded_references_count >= 1);

    // Import core + polish; repeat adds 0.
    let sel_core = BTreeSet::from([0usize]);
    let sel_guides = BTreeSet::from(["polish".to_owned()]);
    let out1 = svc
        .accept_onefold_import_if_unchanged(&prev1.preview, &sel_core, &sel_guides, true)
        .unwrap();
    assert!(matches!(
        out1,
        OnefoldAcceptOutcome::Imported {
            items: 1,
            guides: 1
        }
    ));
    let dup = svc
        .accept_onefold_import_if_unchanged(&prev1.preview, &sel_core, &sel_guides, true)
        .unwrap();
    assert!(matches!(
        dup,
        OnefoldAcceptOutcome::Imported {
            items: 0,
            guides: 0
        }
    ));

    // Change core.md twice during review: stale accept must NOT overwrite earlier preference!
    std::fs::write(studio.join("core.md"), "For drinks, use millilitres.\n").unwrap();
    let prev2 = svc.inspect_onefold_folder_root(&studio).unwrap();
    std::fs::write(studio.join("core.md"), "Chop herbs by hand.\n").unwrap();
    let stale = svc
        .accept_onefold_import_if_unchanged(&prev2.preview, &sel_core, &BTreeSet::new(), true)
        .unwrap();
    let OnefoldAcceptOutcome::Stale { refreshed } = stale else {
        panic!("expected Stale when core.md changed before accepting, got {stale:?}");
    };
    assert!(
        svc.preferences_snapshot()
            .items
            .iter()
            .any(|i| i.text.contains("grams and millilitres"))
    );
    assert!(
        !svc.preferences_snapshot()
            .items
            .iter()
            .any(|i| i.text.contains("For drinks"))
    );

    // Accept the refreshed preview; restart preserves updated preference + polish guide.
    let out3 = svc
        .accept_onefold_import_if_unchanged(&refreshed.preview, &sel_core, &BTreeSet::new(), true)
        .unwrap();
    assert!(matches!(
        out3,
        OnefoldAcceptOutcome::Imported {
            items: 1,
            guides: 0
        }
    ));
    drop(svc);

    let reopened = DesktopService::open_production(&db_dir, None).unwrap();
    assert!(
        reopened
            .preferences_snapshot()
            .items
            .iter()
            .any(|i| i.text.contains("Chop herbs by hand."))
    );
    assert!(
        reopened
            .preferences_snapshot()
            .guides
            .iter()
            .any(|g| g.id == "polish")
    );
    let dup_after = reopened
        .accept_onefold_import_if_unchanged(&refreshed.preview, &sel_core, &sel_guides, true)
        .unwrap();
    assert!(matches!(
        dup_after,
        OnefoldAcceptOutcome::Imported {
            items: 0,
            guides: 0
        }
    ));
}

#[test]
fn tacit_journal_reads_are_side_effect_free_and_reconcile_on_startup() {
    use chrono::Utc;
    use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore};
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::starfish_journal::{
        StageStarfishOpRequest, StarfishOpKind, StarfishOpPhase, default_starfish_journal_path,
        revalidate_operation_for_execution, stage_operation,
    };
    use cloak_desktop_service::domains::wallet_review::custody_bridge::RailConnectionState;
    use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;

    let tmp = TempDir::new().unwrap();
    let db_dir = tmp.path().join("tacit-svc");
    let svc = DesktopService::open_production(&db_dir, None).unwrap();

    // 1. Read-only view and rail status probe never create tacit/starfish-journal.json.
    let initial = svc.tacit_journal_view().unwrap();
    assert_eq!(initial.active_op_count, 0);
    assert_eq!(initial.needs_reconcile_count, 0);
    assert!(!default_starfish_journal_path(&svc.data_dir()).exists());
    let initial_rails = svc.probe_all_private_rails_status();
    let initial_tacit = initial_rails
        .rails
        .iter()
        .find(|r| r.rail == PrivateFundsRailId::Tacit)
        .unwrap();
    assert_ne!(
        initial_tacit.connection,
        RailConnectionState::ConnectedSynced
    );
    assert!(!default_starfish_journal_path(&svc.data_dir()).exists());

    // 2. Stage and arm an operation under a real PolicyEpochStore snapshot; reads do NOT mutate it.
    let now = Utc::now();
    let dims = PolicyDimensions {
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        ..Default::default()
    };
    PolicyEpochStore::open(&svc.data_dir())
        .observe(dims, now)
        .unwrap();
    let staged = stage_operation(
        &svc.data_dir(),
        &StageStarfishOpRequest {
            kind: StarfishOpKind::StarfishExit,
            asset: "ETH".into(),
            amount_human: "0.75".into(),
            destination: "0x0000000000000c9e1d42cbd694a1dd3715e22d83".into(),
            memo: "startup reconcile test".into(),
            security_profile: SecurityProfile::AnonCloud,
            offline_session_enforced: false,
            approving_principal_id: Some(uuid::Uuid::new_v4()),
            approving_device_id: Some("service-test".into()),
            max_cost_micro_usd: 150_000,
            binary_sha256: None,
        },
        now,
    )
    .unwrap();
    let armed = revalidate_operation_for_execution(
        &svc.data_dir(),
        &staged.op_id,
        SecurityProfile::AnonCloud,
        false,
        now,
    )
    .unwrap();
    assert_eq!(armed.phase, StarfishOpPhase::AwaitingExecution);

    let live_read = svc.tacit_journal_view().unwrap();
    assert_eq!(live_read.active_op_count, 1);
    assert_eq!(live_read.needs_reconcile_count, 0);
    assert!(!live_read.journal.operations[0].needs_reconcile_on_reopen);
    drop(svc);

    // 3. Reopening DesktopService reconciles the interrupted operation at startup.
    let reopened = DesktopService::open_production(&db_dir, None).unwrap();
    let after_restart = reopened.tacit_journal_view().unwrap();
    assert_eq!(after_restart.active_op_count, 1);
    assert_eq!(after_restart.needs_reconcile_count, 1);
    assert!(after_restart.journal.operations[0].needs_reconcile_on_reopen);
    let rails = reopened.probe_all_private_rails_status();
    let tacit_rail = rails
        .rails
        .iter()
        .find(|r| r.rail == PrivateFundsRailId::Tacit)
        .unwrap();
    assert_ne!(tacit_rail.connection, RailConnectionState::ConnectedSynced);
    assert!(
        tacit_rail.detail.contains("1 active ops, 1 to reconcile"),
        "unexpected Tacit rail detail: {}",
        tacit_rail.detail
    );
}

fn list_tree_snapshot(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    fn walk(base: &std::path::Path, cur: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(rd) = std::fs::read_dir(cur) else {
            return;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else if let Ok(bytes) = std::fs::read(&p) {
                let rel = p
                    .strip_prefix(base)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned();
                out.push((rel, bytes));
            }
        }
    }
    walk(root, root, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}
