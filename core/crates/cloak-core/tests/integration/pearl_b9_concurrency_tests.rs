//! Deterministic regression tests for Pearl B9 durable daily spend accounting,
//! B11 field-specific catalog commit & stale-generation rejection, and §3 concurrency,
//! missing-usage conservative reconciliation, and exactly-once receipt settlement.

use chrono::{Duration, TimeZone, Utc};
use cloak_core::{
    PEARL_MAX_RECEIPTS, PearlCatalogSnapshot, PearlConnectionProfile, PearlError,
    PearlMcpDispatchContext, PearlModelRecord, PearlPersistedState, PearlReceiptInput,
    PearlReservationGuard, PearlResidency, PearlUsageReceipt, SecurityProfile,
    clear_pearl_cached_catalog, clear_pearl_receipts_preserving_spend,
    commit_pearl_catalog_if_matching, dispatch_pearl_mcp_tool, load_pearl_state,
    mutate_pearl_state, pearl_active_spend_summary, pearl_reserve_turn, pearl_settle_turn,
    pearl_utc_day, record_pearl_receipt_durable, save_pearl_state,
};
use serde_json::json;

fn sample_receipt(
    profile: &PearlConnectionProfile,
    cost: Option<u64>,
    status: &str,
) -> PearlUsageReceipt {
    PearlUsageReceipt::new_redacted(
        profile,
        PearlReceiptInput {
            endpoint_host: "inference.pearlresearch.ai",
            model_id: "pearl/test-model",
            upstream_request_id: Some("req_001"),
            usage: None,
            estimated_micro_usd: cost,
            status,
            partial_stream: status == "partial_stream",
            client_stopped: status == "client_stopped",
            raw_summary: "Completed turn",
            ..Default::default()
        },
    )
}

fn sample_catalog(
    residency: PearlResidency,
    origin: &str,
    key_fp: &str,
    model_id: &str,
) -> PearlCatalogSnapshot {
    PearlCatalogSnapshot {
        residency,
        endpoint_origin: origin.into(),
        key_fingerprint_prefix: key_fp.into(),
        fetched_at: Utc::now(),
        models: vec![PearlModelRecord {
            id: model_id.into(),
            owned_by: Some("pearl".into()),
            context_window: Some(128_000),
            max_output_tokens: Some(8_192),
            quantization: None,
            input_usd_per_mtok: Some(1.0),
            output_usd_per_mtok: Some(2.0),
            cached_input_usd_per_mtok: None,
            capabilities: vec![],
            supported_parameters: vec![],
            created: None,
        }],
    }
}

#[test]
fn b9_clearing_and_truncating_receipts_never_resets_daily_spend_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut initial = PearlPersistedState::default();
    initial.profile.daily_spend_cap_micro_usd = 1_000_000;
    initial.profile.per_request_cap_micro_usd = 600_000;
    save_pearl_state(dir.path(), &initial).unwrap();

    // Record 2 billable turns totalling 800_000 micro-USD.
    let r1 = sample_receipt(&initial.profile, Some(500_000), "completed");
    let r2 = sample_receipt(&initial.profile, Some(300_000), "completed");
    record_pearl_receipt_durable(dir.path(), r1, 0, now).unwrap();
    record_pearl_receipt_durable(dir.path(), r2, 0, now).unwrap();

    // Clear all presentation receipts; durable daily spend MUST remain 800_000 across reload!
    let (removed, after_clear) = clear_pearl_receipts_preserving_spend(dir.path(), now).unwrap();
    assert_eq!(removed, 2);
    assert!(after_clear.recent_receipts.is_empty());
    assert_eq!(after_clear.settled_today_micro_usd(now), 800_000);

    // Reloading fresh from disk (simulated restart) preserves durable spend and enforces cap!
    let reloaded = load_pearl_state(dir.path());
    assert!(reloaded.recent_receipts.is_empty());
    assert_eq!(reloaded.settled_today_micro_usd(now), 800_000);

    let cap_err = pearl_reserve_turn(dir.path(), 300_000, now).unwrap_err();
    assert!(matches!(cap_err, PearlError::SpendCapExceeded(_)));

    // MCP audit_receipts and propose_run also honor durable spend after clear!
    let mcp_ctx = PearlMcpDispatchContext {
        data_dir: dir.path(),
        security_profile: SecurityProfile::PrivateCloud,
        has_api_key: true,
        is_remote_lease: false,
        offline_session_enforced: false,
        tor_running: false,
    };
    let audit =
        dispatch_pearl_mcp_tool(&mcp_ctx, "cloak_pearl_audit_receipts", &json!({})).unwrap();
    assert_eq!(audit["spentTodayMicroUsd"], 800_000);
    assert_eq!(audit["count"], 0);

    // Truncating past PEARL_MAX_RECEIPTS also preserves cumulative daily spend.
    let mut bulk_state = load_pearl_state(dir.path());
    bulk_state.profile.daily_spend_cap_micro_usd = 0;
    for _ in 0..(PEARL_MAX_RECEIPTS + 5) {
        bulk_state.recent_receipts.insert(
            0,
            sample_receipt(&bulk_state.profile, Some(1_000), "completed"),
        );
        bulk_state.daily_spend.settled_micro_usd += 1_000;
    }
    save_pearl_state(dir.path(), &bulk_state).unwrap();
    let truncated = load_pearl_state(dir.path());
    assert_eq!(truncated.recent_receipts.len(), PEARL_MAX_RECEIPTS);
    assert_eq!(
        truncated.settled_today_micro_usd(now),
        800_000 + ((PEARL_MAX_RECEIPTS as u64 + 5) * 1_000)
    );
}

#[test]
fn b9_utc_day_boundary_rolls_over_and_legacy_state_migrates_before_clear() {
    let dir = tempfile::tempdir().unwrap();
    let day1 = Utc.with_ymd_and_hms(2026, 12, 14, 23, 55, 0).unwrap();
    let day2 = day1 + Duration::minutes(10); // 2026-12-15 00:05 UTC

    // Legacy state file without `dailySpend` populated (`utc_day` empty).
    let mut legacy = PearlPersistedState::default();
    let mut r = sample_receipt(&legacy.profile, Some(450_000), "completed");
    r.timestamp = day1;
    legacy.recent_receipts.push(r);
    save_pearl_state(dir.path(), &legacy).unwrap();

    // Clearing receipts on day1 migrates legacy receipt spend into durable daily_spend first!
    let (removed, cleared) = clear_pearl_receipts_preserving_spend(dir.path(), day1).unwrap();
    assert_eq!(removed, 1);
    assert_eq!(cleared.daily_spend.utc_day, pearl_utc_day(day1));
    assert_eq!(cleared.settled_today_micro_usd(day1), 450_000);

    // Crossing UTC midnight rolls over cleanly to 0 for day2.
    assert_eq!(cleared.settled_today_micro_usd(day2), 0);
    let summary_day2 = pearl_active_spend_summary(dir.path(), day2);
    assert_eq!(summary_day2.utc_day, pearl_utc_day(day2));
    assert_eq!(summary_day2.settled_today_micro_usd, 0);
}

#[test]
fn concurrency_inflight_reservations_missing_usage_and_exactly_once_settlement() {
    let dir = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut st = PearlPersistedState::default();
    st.profile.daily_spend_cap_micro_usd = 500_000;
    st.profile.per_request_cap_micro_usd = 300_000;
    st.profile.max_concurrency = 2;
    save_pearl_state(dir.path(), &st).unwrap();

    // Two concurrent turns each reserve 250_000 -> total 500_000 hits exact daily cap.
    let res1 = pearl_reserve_turn(dir.path(), 250_000, now).unwrap();
    let res2 = pearl_reserve_turn(dir.path(), 250_000, now).unwrap();
    let summary = pearl_active_spend_summary(dir.path(), now);
    assert_eq!(summary.active_turns, 2);
    assert_eq!(summary.in_flight_reserved_micro_usd, 500_000);
    assert_eq!(summary.effective_today_micro_usd, 500_000);

    // A 3rd concurrent turn is rejected by concurrency limit (2) before touching upstream.
    let conc_err = pearl_reserve_turn(dir.path(), 10_000, now).unwrap_err();
    assert!(matches!(conc_err, PearlError::ConcurrencyLimit { max: 2 }));

    // Turn 1 fails pre-charge (401/402/404) -> releases reservation with $0 charged.
    let settle1 = pearl_settle_turn(dir.path(), res1.reservation_id, None, false, now).unwrap();
    assert!(!settle1.already_settled);
    assert_eq!(settle1.charged_micro_usd, 0);
    assert_eq!(settle1.settled_today_micro_usd, 0);
    assert_eq!(settle1.in_flight_reserved_micro_usd, 250_000);

    // Turn 3 reserves 200_000 (allowed: 250k in-flight + 200k = 450k <= 500k),
    // then Turn 4 trying 100_000 fails daily spend cap while Turn 2 & Turn 3 are in-flight!
    let res3 = pearl_reserve_turn(dir.path(), 200_000, now).unwrap();
    let mut bump_conc = load_pearl_state(dir.path());
    bump_conc.profile.max_concurrency = 4;
    save_pearl_state(dir.path(), &bump_conc).unwrap();
    let cap_err = pearl_reserve_turn(dir.path(), 100_000, now).unwrap_err();
    assert!(matches!(cap_err, PearlError::SpendCapExceeded(_)));

    // Turn 2 finishes as partial stream with MISSING usage (estimated_micro_usd = None):
    // MUST conservatively settle full reserved 250_000 micro-USD!
    let partial_no_usage = sample_receipt(&st.profile, None, "partial_stream");
    let settle2 = pearl_settle_turn(
        dir.path(),
        res2.reservation_id,
        Some(partial_no_usage),
        true,
        now,
    )
    .unwrap();
    assert!(!settle2.already_settled);
    assert!(settle2.used_conservative_fallback);
    assert_eq!(settle2.charged_micro_usd, 250_000);
    assert_eq!(settle2.settled_today_micro_usd, 250_000);
    assert_eq!(settle2.daily_spend.conservative_fallback_turns, 1);

    // Re-settling Turn 2 a second time is idempotent (exactly-once: zero duplicate charge/receipt!).
    let dup = pearl_settle_turn(
        dir.path(),
        res2.reservation_id,
        Some(sample_receipt(&st.profile, Some(250_000), "completed")),
        true,
        now,
    )
    .unwrap();
    assert!(dup.already_settled);
    assert_eq!(dup.charged_micro_usd, 0);
    assert_eq!(dup.settled_today_micro_usd, 250_000);
    assert_eq!(dup.receipt_count, 1);

    // Turn 3 completes with actual usage 120_000 (< 200_000 reserved) -> settles actual 120_000!
    let settle3 = pearl_settle_turn(
        dir.path(),
        res3.reservation_id,
        Some(sample_receipt(&st.profile, Some(120_000), "completed")),
        true,
        now,
    )
    .unwrap();
    assert!(!settle3.used_conservative_fallback);
    assert_eq!(settle3.charged_micro_usd, 120_000);
    assert_eq!(settle3.settled_today_micro_usd, 370_000);
    assert_eq!(settle3.in_flight_reserved_micro_usd, 0);
    assert_eq!(settle3.receipt_count, 2);

    // RAII guard dropped after mark_sent() conservatively settles without leaking in-flight reservation!
    {
        let mut guard = PearlReservationGuard::reserve(dir.path(), 80_000).unwrap();
        guard.mark_sent();
    }
    let after_drop = pearl_active_spend_summary(dir.path(), now);
    assert_eq!(after_drop.active_turns, 0);
    assert_eq!(after_drop.in_flight_reserved_micro_usd, 0);
    assert_eq!(after_drop.settled_today_micro_usd, 450_000);
}

#[test]
fn b11_delayed_catalog_commit_preserves_newer_mutations_and_rejects_obsolete_generations() {
    let dir = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut st = PearlPersistedState::default();
    st.profile.residency = PearlResidency::Global;
    st.profile.daily_spend_cap_micro_usd = 25_000_000;
    save_pearl_state(dir.path(), &st).unwrap();

    // Simulate refresh_models starting on Global + key "aaaa1111bbbb".
    // While network is in flight, another task updates spend caps and records a receipt.
    mutate_pearl_state(dir.path(), |cur| {
        cur.profile.daily_spend_cap_micro_usd = 7_500_000;
        Ok(())
    })
    .unwrap();
    record_pearl_receipt_durable(
        dir.path(),
        sample_receipt(&st.profile, Some(90_000), "completed"),
        0,
        now,
    )
    .unwrap();

    // Delayed catalog finishes for the SAME (Global, key) generation -> commits ONLY cached_catalog
    // without overwriting the newer daily cap or receipt!
    let snap = sample_catalog(
        PearlResidency::Global,
        "inference.pearlresearch.ai",
        "aaaa1111bbbb",
        "pearl/global-v1",
    );
    let res = commit_pearl_catalog_if_matching(
        dir.path(),
        PearlResidency::Global,
        None,
        "aaaa1111bbbb",
        Some("aaaa1111bbbb"),
        snap,
    )
    .unwrap();
    assert!(res.committed && !res.stale);
    let after = load_pearl_state(dir.path());
    assert_eq!(after.profile.daily_spend_cap_micro_usd, 7_500_000);
    assert_eq!(after.recent_receipts.len(), 1);
    assert_eq!(after.settled_today_micro_usd(now), 90_000);
    assert_eq!(
        after.cached_catalog.as_ref().unwrap().models[0].id,
        "pearl/global-v1"
    );

    // Stale refresh after key rotation MUST be rejected!
    let stale_key = commit_pearl_catalog_if_matching(
        dir.path(),
        PearlResidency::Global,
        None,
        "aaaa1111bbbb",
        Some("cccc2222dddd"),
        sample_catalog(
            PearlResidency::Global,
            "inference.pearlresearch.ai",
            "aaaa1111bbbb",
            "pearl/stale-key-model",
        ),
    )
    .unwrap();
    assert!(!stale_key.committed && stale_key.stale);

    // Switch residency to EnterpriseEu; late Global refresh MUST be rejected and cached_catalog cleared!
    mutate_pearl_state(dir.path(), |cur| {
        cur.profile.residency = PearlResidency::EnterpriseEu;
        cur.cached_catalog = None;
        Ok(())
    })
    .unwrap();
    let stale_res = commit_pearl_catalog_if_matching(
        dir.path(),
        PearlResidency::Global,
        None,
        "cccc2222dddd",
        Some("cccc2222dddd"),
        sample_catalog(
            PearlResidency::Global,
            "inference.pearlresearch.ai",
            "cccc2222dddd",
            "pearl/wrong-residency",
        ),
    )
    .unwrap();
    assert!(!stale_res.committed && stale_res.stale);
    assert!(load_pearl_state(dir.path()).cached_catalog.is_none());

    // EnterpriseCustom URL change also rejects stale endpoint response.
    mutate_pearl_state(dir.path(), |cur| {
        cur.profile.residency = PearlResidency::EnterpriseCustom;
        cur.profile.custom_base_url = Some("https://eu-new.example.com/v1".into());
        cur.cached_catalog = None;
        Ok(())
    })
    .unwrap();
    let stale_url = commit_pearl_catalog_if_matching(
        dir.path(),
        PearlResidency::EnterpriseCustom,
        Some("https://eu-old.example.com/v1"),
        "cccc2222dddd",
        Some("cccc2222dddd"),
        sample_catalog(
            PearlResidency::EnterpriseCustom,
            "eu-old.example.com",
            "cccc2222dddd",
            "pearl/old-custom",
        ),
    )
    .unwrap();
    assert!(!stale_url.committed && stale_url.stale);
    assert!(load_pearl_state(dir.path()).cached_catalog.is_none());
}

#[test]
fn sm1_midnight_utc_rollover_preserves_inflight_reservation_and_credits_settlement_day() {
    let dir = tempfile::tempdir().unwrap();
    let before_midnight = Utc.with_ymd_and_hms(2026, 12, 14, 23, 59, 58).unwrap();
    let after_midnight = Utc.with_ymd_and_hms(2026, 12, 15, 0, 0, 5).unwrap();

    let mut st = PearlPersistedState::default();
    st.profile.daily_spend_cap_micro_usd = 500_000;
    st.profile.per_request_cap_micro_usd = 400_000;
    save_pearl_state(dir.path(), &st).unwrap();

    let res = pearl_reserve_turn(dir.path(), 300_000, before_midnight).unwrap();
    // Across UTC midnight, in-flight reserved spend MUST stay consistent with active_turns!
    let summary_crossing = pearl_active_spend_summary(dir.path(), after_midnight);
    assert_eq!(summary_crossing.active_turns, 1);
    assert_eq!(summary_crossing.in_flight_reserved_micro_usd, 300_000);
    assert_eq!(summary_crossing.effective_today_micro_usd, 300_000);

    // Settling after UTC midnight MUST credit Day 2's durable ledger (never silently drop to $0)!
    let mut receipt = sample_receipt(&st.profile, Some(220_000), "completed");
    receipt.timestamp = after_midnight;
    let settled = pearl_settle_turn(
        dir.path(),
        res.reservation_id,
        Some(receipt),
        true,
        after_midnight,
    )
    .unwrap();
    assert!(!settled.already_settled);
    assert_eq!(settled.charged_micro_usd, 220_000);
    assert_eq!(settled.settled_today_micro_usd, 220_000);
    assert_eq!(settled.in_flight_reserved_micro_usd, 0);
    assert_eq!(settled.active_turns, 0);
    assert_eq!(settled.daily_spend.utc_day, pearl_utc_day(after_midnight));
}

#[test]
fn sm8a_clear_pearl_cached_catalog_purges_models_without_resetting_spend() {
    let dir = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let st = PearlPersistedState {
        cached_catalog: Some(sample_catalog(
            PearlResidency::Global,
            "inference.pearlresearch.ai",
            "fp1234567890",
            "pearl/secret-account-model",
        )),
        ..Default::default()
    };
    save_pearl_state(dir.path(), &st).unwrap();
    let r = sample_receipt(&st.profile, Some(400_000), "completed");
    record_pearl_receipt_durable(dir.path(), r, 0, now).unwrap();

    let cleared = clear_pearl_cached_catalog(dir.path()).unwrap();
    assert!(cleared.cached_catalog.is_none());
    assert_eq!(cleared.settled_today_micro_usd(now), 400_000);
    let reloaded = load_pearl_state(dir.path());
    assert!(reloaded.cached_catalog.is_none());
    assert_eq!(reloaded.settled_today_micro_usd(now), 400_000);
}

#[test]
fn pearl_readiness_and_action_graph_cover_every_user_state_and_tor_gate() {
    let dir = tempfile::tempdir().unwrap();
    let base_ctx = |profile: SecurityProfile,
                    has_key: bool,
                    offline: bool,
                    tor_running: bool,
                    remote: bool| {
        PearlMcpDispatchContext {
            data_dir: dir.path(),
            security_profile: profile,
            has_api_key: has_key,
            is_remote_lease: remote,
            offline_session_enforced: offline,
            tor_running,
        }
    };

    // 1. Offline Session -> offline_blocked, offline tools still callable, propose_run blocked.
    let s_off = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, false, true, false, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_off["readiness"]["state"], "offline_blocked");
    assert_eq!(s_off["readiness"]["readyForInference"], false);
    assert_eq!(s_off["readiness"]["uiRoute"], "settings.general");
    let callable_off = s_off["actionGraph"]["callableNow"].as_array().unwrap();
    assert!(
        callable_off
            .iter()
            .any(|v| v == "cloak_pearl_validate_json")
    );
    assert!(!callable_off.iter().any(|v| v == "cloak_pearl_propose_run"));

    // 2. LocalOnly profile -> profile_blocked.
    let s_prof = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::LocalOnly, false, false, false, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_prof["readiness"]["state"], "profile_blocked");

    // 3. Missing API key (no account) -> api_key_missing with prepaid USD dashboard instructions.
    let s_key = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, false, false, false, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_key["readiness"]["state"], "api_key_missing");
    assert!(
        s_key["readiness"]["nextStep"]
            .as_str()
            .unwrap()
            .contains("platform.pearlresearch.ai")
    );
    let list_no_key = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, false, false, false, false),
        "cloak_pearl_list_models",
        &json!({}),
    )
    .unwrap();
    assert_eq!(list_no_key["cached"], false);
    assert_eq!(list_no_key["readinessState"], "api_key_missing");

    // 4. Invalid Enterprise Custom residency -> residency_invalid.
    let mut st = PearlPersistedState::default();
    st.profile.residency = PearlResidency::EnterpriseCustom;
    st.profile.custom_base_url = Some("http://127.0.0.1:8080/v1".into());
    save_pearl_state(dir.path(), &st).unwrap();
    let s_res = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, false, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_res["readiness"]["state"], "residency_invalid");
    assert_eq!(s_res["residencyValid"], false);

    // 5. Tor enabled while Tor stopped -> tor_stopped AND propose_run returns PearlError::TorRequired!
    st.profile.residency = PearlResidency::Global;
    st.profile.custom_base_url = None;
    st.profile.via_tor = true;
    st.cached_catalog = Some(sample_catalog(
        PearlResidency::Global,
        "inference.pearlresearch.ai",
        "fp1234",
        "pearl/live-1",
    ));
    st.profile.selected_model_id = Some("pearl/live-1".into());
    save_pearl_state(dir.path(), &st).unwrap();
    let s_tor = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, false, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_tor["readiness"]["state"], "tor_stopped");
    assert_eq!(s_tor["torRunning"], false);
    let tor_err = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, false, false),
        "cloak_pearl_propose_run",
        &json!({"model": "pearl/live-1", "prompt": "hello"}),
    )
    .unwrap_err();
    assert_eq!(tor_err.code(), "pearl_tor_required");
    assert_eq!(tor_err.http_status(), 503);

    // 6. Catalog empty -> catalog_empty & list_models reports readinessState.
    st.profile.via_tor = false;
    st.cached_catalog = None;
    save_pearl_state(dir.path(), &st).unwrap();
    let list_empty = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, false),
        "cloak_pearl_list_models",
        &json!({}),
    )
    .unwrap();
    assert_eq!(list_empty["readinessState"], "catalog_empty");
    let propose_empty = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, false),
        "cloak_pearl_propose_run",
        &json!({"model": "pearl/live-1", "prompt": "hello"}),
    )
    .unwrap_err();
    assert_eq!(propose_empty.code(), "pearl_model_not_found");
    assert!(
        propose_empty
            .to_string()
            .contains("no live Pearl catalog cached yet")
    );

    // 7. Model unselected vs model removed from catalog.
    st.cached_catalog = Some(sample_catalog(
        PearlResidency::Global,
        "inference.pearlresearch.ai",
        "fp1234",
        "pearl/live-1",
    ));
    st.profile.selected_model_id = None;
    save_pearl_state(dir.path(), &st).unwrap();
    let s_unsel = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_unsel["readiness"]["state"], "model_unselected");

    st.profile.selected_model_id = Some("pearl/vanished".into());
    save_pearl_state(dir.path(), &st).unwrap();
    let s_rem = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_rem["readiness"]["state"], "model_not_in_catalog");
    assert_eq!(s_rem["selectedModelAvailable"], false);

    // 8. Daily spend cap reached -> spend_cap_reached.
    st.profile.selected_model_id = Some("pearl/live-1".into());
    st.profile.daily_spend_cap_micro_usd = 100_000;
    save_pearl_state(dir.path(), &st).unwrap();
    let r = sample_receipt(&st.profile, Some(100_000), "completed");
    record_pearl_receipt_durable(dir.path(), r, 0, Utc::now()).unwrap();
    let s_cap = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_cap["readiness"]["state"], "spend_cap_reached");
    assert_eq!(s_cap["dailyRemainingMicroUsd"], 0);

    // 9. Ready -> all 6 tools callable locally, remote lease still restricts propose_run.
    st = load_pearl_state(dir.path());
    st.profile.daily_spend_cap_micro_usd = 5_000_000;
    save_pearl_state(dir.path(), &st).unwrap();
    let s_ready = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, false),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert_eq!(s_ready["readiness"]["state"], "ready");
    assert_eq!(s_ready["readiness"]["readyForInference"], true);
    assert_eq!(
        s_ready["actionGraph"]["callableNow"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    assert!(
        s_ready["actionGraph"]["blockedActions"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let s_remote = dispatch_pearl_mcp_tool(
        &base_ctx(SecurityProfile::PrivateCloud, true, false, true, true),
        "cloak_pearl_status",
        &json!({}),
    )
    .unwrap();
    assert!(
        !s_remote["actionGraph"]["callableNow"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "cloak_pearl_propose_run")
    );
}

#[test]
fn pearl_10x_verified_receipts_telemetry_egress_preview_and_session_cap() {
    use cloak_core::{
        PEARL_CODING_AGENTS, PrivacyShieldPolicy, pearl_reset_session_spend, preview_pearl_egress,
        summarize_pearl_telemetry,
    };

    // 1. All 8 flagship coding agents are exported with canonical IDs.
    let agent_ids: Vec<&str> = PEARL_CODING_AGENTS.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(
        agent_ids,
        [
            "claude-code",
            "codex",
            "hermes",
            "grok-build",
            "opencode",
            "aider",
            "continue",
            "cline"
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut st = PearlPersistedState::default();
    st.profile.residency = PearlResidency::EnterpriseEu;
    st.profile.via_tor = true;
    st.profile.daily_spend_cap_micro_usd = 1_000_000;
    st.profile.session_spend_cap_micro_usd = 250_000;
    st.profile.per_request_cap_micro_usd = 500_000;
    st.profile.selected_model_id = Some("pearl/eu-coder".into());
    st.cached_catalog = Some(PearlCatalogSnapshot {
        residency: PearlResidency::EnterpriseEu,
        endpoint_origin: "inference-eu.pearlresearch.ai".into(),
        key_fingerprint_prefix: "aabbccddeeff".into(),
        fetched_at: now,
        models: vec![PearlModelRecord {
            id: "pearl/eu-coder".into(),
            owned_by: Some("pearl".into()),
            context_window: Some(128_000),
            max_output_tokens: Some(8_192),
            quantization: None,
            input_usd_per_mtok: Some(1.0),
            output_usd_per_mtok: Some(2.0),
            cached_input_usd_per_mtok: Some(0.2),
            capabilities: vec![],
            supported_parameters: vec![],
            created: None,
        }],
    });
    save_pearl_state(dir.path(), &st).unwrap();

    // 2. Local Privacy Shield egress preview blocks secrets and masks PII at $0 cost.
    let policy = PrivacyShieldPolicy::default();
    let blocked = preview_pearl_egress(
        &st,
        None,
        "System",
        "Use sk-prl-infapi-0123456789abcdef01234567",
        &policy,
    );
    assert!(!blocked.allowed);
    assert!(!blocked.blocked_secrets.is_empty());
    assert_eq!(blocked.local_ai_micro_usd, 0);
    assert_eq!(blocked.residency_host, "inference-eu.pearlresearch.ai");
    assert_eq!(blocked.transport_label, "Tor · TLS 1.3");

    let masked = preview_pearl_egress(
        &st,
        None,
        "System",
        "Email alice@example.com about /Users/alice/report.pdf",
        &policy,
    );
    assert!(masked.allowed);
    assert!(masked.masked_pii_count >= 2);
    assert!(!masked.preview_prompt.contains("alice@example.com"));
    assert_eq!(masked.estimated_cached_savings_pct, Some(80));
    assert!(masked.estimated_micro_usd.unwrap_or(0) > 0);

    // 3. Session cap blocks independently of daily cap, and reset restores session without touching daily spend!
    let mut g = PearlReservationGuard::reserve(dir.path(), 200_000).unwrap();
    g.set_privacy_masked_count(3);
    let usage = cloak_core::NormalizedTokenUsage {
        prompt_tokens: Some(200),
        completion_tokens: Some(100),
        cached_prompt_tokens: Some(150),
        ..Default::default()
    };
    let receipt = PearlUsageReceipt::new_redacted(
        &st.profile,
        PearlReceiptInput {
            endpoint_host: "inference-eu.pearlresearch.ai",
            model_id: "pearl/eu-coder",
            upstream_request_id: Some("req-10x"),
            usage: Some(&usage),
            estimated_micro_usd: Some(200_000),
            status: "completed",
            latency_ms: Some(142),
            raw_summary: "Completed",
            ..Default::default()
        },
    );
    assert!(receipt.residency_verified(None));
    assert_eq!(receipt.transport_label(), "Tor · TLS 1.3");
    g.settle_with_receipt(receipt).unwrap();

    // Next 100k turn exceeds 250k session cap even though daily cap is 1M.
    let err = PearlReservationGuard::reserve(dir.path(), 100_000).unwrap_err();
    assert!(matches!(err, PearlError::SpendCapExceeded(_)));

    let summary_before = pearl_active_spend_summary(dir.path(), now);
    assert_eq!(summary_before.settled_today_micro_usd, 200_000);
    assert_eq!(summary_before.session_settled_micro_usd, 200_000);

    // Reset session spend: session drops to 0, durable daily spend stays 200_000!
    let summary_after = pearl_reset_session_spend(dir.path(), now);
    assert_eq!(summary_after.session_settled_micro_usd, 0);
    assert_eq!(summary_after.settled_today_micro_usd, 200_000);
    let mut g2 = PearlReservationGuard::reserve(dir.path(), 100_000).unwrap();
    g2.release_pre_charge().unwrap();

    // 4. Telemetry summarizes latency, cache hit %, verified receipts, and masked count.
    let loaded = load_pearl_state(dir.path());
    let tel = summarize_pearl_telemetry(&loaded);
    assert_eq!(tel.avg_latency_ms, Some(142));
    assert_eq!(tel.cache_hit_pct, Some(75));
    assert_eq!(tel.cached_tokens_saved, 150);
    assert_eq!(tel.verified_receipt_count, 1);
    assert_eq!(tel.total_receipt_count, 1);
    assert_eq!(tel.total_privacy_masked, 3);
}
