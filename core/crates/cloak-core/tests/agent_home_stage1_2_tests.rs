//! Stage 1–2 integration tests for Personal Agent Home:
//! - 6-dimension PolicySnapshot + monotonic PolicyEpoch + JCS postureHash
//! - Zero clearnet exceptions under LocalOnly / AnonCloud / offlineSessionEnforced + Teardown Always Allowed
//! - Hard-blocked scopes, non-self-escalation, strict child narrowing (`child <= parent`)
//! - Lattice intersection authority (`OwnerPolicy ∩ Grant ∩ ProjectContextPack ∩ RemoteLease`)
//! - Crash-recovering JobJournal + honest stop states (`StopRequested -> Stopped | StopUnconfirmed`)
//! - End-to-end Stage 2 LocalOnly two-agent verified handoff demo (`Claude Code` -> Owner -> `Codex`)
//!   including out-of-band tamper, symlink attack, secret injection, and policyEpoch drift.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use chrono::{Duration, Utc};
use cloak_core::agent_home::{
    AgentHomeMcpContext, AuthorityCheckRequest, AuthorityDecision, CapabilityScope, DurableJob,
    Grant, JobJournal, JobState, NetworkRequirement, OperationDescriptor, PolicyDimensions,
    PolicyEpochStore, PolicySnapshot, Principal, PrincipalKind, ProjectContextPack,
    ProjectContextPackStore, ProposalStatus, ReversibilityClass, RiskTier,
    agent_home_mcp_tool_definitions, dispatch_agent_home_mcp_tool, evaluate_authority,
    local_ai_operation_descriptors,
};
use cloak_core::{
    ContextPermissionScope, PermissionCenter, PermissionCheckOutcome, PermissionDuration,
    RemoteMcpLeaseOptions, SecurityProfile, create_remote_mcp_lease, validate_remote_mcp_token,
};
use serde_json::json;
use uuid::Uuid;

fn owner_principal() -> Principal {
    Principal {
        principal_id: Uuid::new_v4(),
        kind: PrincipalKind::Owner,
        label: "Sean (Owner)".into(),
        parent_principal_id: None,
        harness_id: None,
    }
}

fn app_principal(label: &str, harness: &str) -> Principal {
    Principal {
        principal_id: Uuid::new_v4(),
        kind: PrincipalKind::LocalApp,
        label: label.into(),
        parent_principal_id: None,
        harness_id: Some(harness.into()),
    }
}

fn base_descriptor(op_id: &str, scope: CapabilityScope, net: NetworkRequirement) -> OperationDescriptor {
    OperationDescriptor {
        op_id: op_id.into(),
        domain: "agent_home".into(),
        title: op_id.into(),
        required_scopes: vec![scope],
        network_requirement: net,
        reversibility: ReversibilityClass::ReadOnly,
        risk_tier: RiskTier::Tier0Read,
        disclosure_scan_required: false,
        remote_safe: false,
        owner_auth_required: false,
    }
}

#[test]
fn six_dimension_policy_snapshot_monotonic_epoch_and_integrity() {
    let tmp = tempfile::tempdir().unwrap();
    let now = Utc::now();

    let mut store = PolicyEpochStore::open(tmp.path());
    let d0 = PolicyDimensions::default();
    let s1 = store.observe(d0.clone(), now).unwrap();
    assert_eq!(s1.policy_epoch, 1);
    assert!(s1.verify_hash());
    assert_eq!(s1.hard_blocked_scopes.len(), 3);
    assert!(s1.hard_blocked_scopes.contains(&CapabilityScope::ModifySecurityPosture));

    // Observing identical posture does not bump epoch.
    let s1_again = store.observe(d0.clone(), now + Duration::seconds(5)).unwrap();
    assert_eq!(s1_again.policy_epoch, 1);
    assert_eq!(s1_again.posture_hash, s1.posture_hash);

    // Mutating each of the 6 orthogonal dimensions strictly increments persisted policy_epoch.
    let mut dims = d0;
    let mutations: [fn(&mut PolicyDimensions); 6] = [
        |d| d.security_profile = SecurityProfile::AnonCloud,             // D1
        |d| d.offline_session_enforced = true,                           // D2
        |d| d.tor_running = true,                                        // D3
        |d| d.allow_p2p_seeding = true,                                  // D4
        |d| d.serving_enabled = true,                                    // D5
        |d| d.spend_daily_remaining_micro_usd = Some(5_000_000),         // D6
    ];
    let mut expected_epoch = 1u64;
    let mut prev_hash = s1.posture_hash.clone();
    for mutate in mutations {
        mutate(&mut dims);
        expected_epoch += 1;
        // Re-open store each time to prove disk persistence of monotonic epoch.
        let mut reopened = PolicyEpochStore::open(tmp.path());
        let snap = reopened.observe(dims.clone(), now).unwrap();
        assert_eq!(snap.policy_epoch, expected_epoch);
        assert_ne!(snap.posture_hash, prev_hash);
        assert!(snap.verify_hash());
        prev_hash = snap.posture_hash;
    }

    // Tampered postureHash fails closed during authority evaluation.
    let mut tampered = s1;
    tampered.posture_hash = "sha256:0000000000000000000000000000000000000000000000000000000000000000".into();
    assert!(!tampered.verify_hash());
    let decision = evaluate_authority(
        &AuthorityCheckRequest {
            principal: owner_principal(),
            policy: tampered,
            descriptor: base_descriptor("pack.get", CapabilityScope::ReadProjects, NetworkRequirement::None),
            grant: None,
            project_pack: None,
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(decision, AuthorityDecision::Denied { ref code, .. } if code == "invalid_policy_snapshot"));
}

#[test]
fn zero_clearnet_exceptions_under_local_anon_offline_and_teardown_always_allowed() {
    let tmp = tempfile::tempdir().unwrap();
    let now = Utc::now();

    // LocalOnly blocks TorRequired, ExternalAllowed, and remote MCP leases.
    let local_snap = PolicySnapshot::build(1, PolicyDimensions::default(), now).unwrap();
    assert!(local_snap.allows_network(NetworkRequirement::None).is_ok());
    assert!(local_snap.allows_network(NetworkRequirement::LoopbackOnly).is_ok());
    assert_eq!(local_snap.allows_network(NetworkRequirement::TorRequired).unwrap_err().code(), "security_profile_blocked");
    assert_eq!(local_snap.allows_network(NetworkRequirement::ExternalAllowed).unwrap_err().code(), "security_profile_blocked");
    assert!(local_snap.allows_remote_bridge().is_err());

    // AnonCloud (Tor-only) permits TorRequired when Tor is running, but blocks clearnet & Remote MCP Bridge!
    let anon_dims = PolicyDimensions {
        security_profile: SecurityProfile::AnonCloud,
        tor_running: true,
        ..Default::default()
    };
    let anon_snap = PolicySnapshot::build(2, anon_dims, now).unwrap();
    assert!(anon_snap.allows_network(NetworkRequirement::TorRequired).is_ok());
    assert_eq!(anon_snap.allows_network(NetworkRequirement::ExternalAllowed).unwrap_err().code(), "tor_only_clearnet_blocked");
    assert_eq!(anon_snap.allows_remote_bridge().unwrap_err().code(), "tor_only_clearnet_blocked");

    let lease_opts = RemoteMcpLeaseOptions {
        label: "Cloud Agent".into(),
        allow_context_read: true,
        ..Default::default()
    };
    assert!(create_remote_mcp_lease(tmp.path(), 8742, &lease_opts, SecurityProfile::AnonCloud, false).is_err());
    let created = create_remote_mcp_lease(tmp.path(), 8742, &lease_opts, SecurityProfile::PrivateCloud, false).unwrap();
    assert!(created.lease.allowed_tools.contains(&"cloak_pack_get".to_string()));
    assert!(created.lease.allowed_tools.contains(&"cloak_pack_list_handoffs".to_string()));
    assert!(!created.lease.allowed_tools.contains(&"cloak_pack_rehearse_handoff".to_string()));
    assert!(validate_remote_mcp_token(tmp.path(), &created.one_time_token, SecurityProfile::PrivateCloud, false).is_some());
    assert!(validate_remote_mcp_token(tmp.path(), &created.one_time_token, SecurityProfile::AnonCloud, false).is_none());
    assert!(validate_remote_mcp_token(tmp.path(), &created.one_time_token, SecurityProfile::PrivateCloud, true).is_none());

    // Offline session blocks even PrivateCloud + TorRequired, while Teardown (`*.stop`, NetworkRequirement::None) stays allowed even when apps_paused=true!
    let paused_offline = PolicySnapshot::build(
        3,
        PolicyDimensions {
            security_profile: SecurityProfile::PrivateCloud,
            apps_paused: true,
            offline_session_enforced: true,
            tor_running: true,
            ..Default::default()
        },
        now,
    )
    .unwrap();
    assert_eq!(paused_offline.allows_network(NetworkRequirement::TorRequired).unwrap_err().code(), "offline_session_blocked");

    let app = app_principal("Antseed Helper", "antseed");
    let grant = Grant {
        grant_id: Uuid::new_v4(),
        parent_grant_id: None,
        principal_id: app.principal_id,
        project_id: None,
        scopes: BTreeSet::from([CapabilityScope::OperateWorkService]),
        allowed_operations: vec!["antseed.service.stop".into(), "antseed.service.start".into()],
        allowed_folders: vec![],
        allowed_output_folder: None,
        allowed_recipients: vec![],
        require_tor: false,
        budget_micro_usd: None,
        spent_micro_usd: 0,
        max_steps: 4,
        used_steps: 0,
        max_concurrency: 1,
        expires_at: Some(now + Duration::hours(1)),
        revoked_at: None,
        remaining_uses: None,
    };
    let stop_decision = evaluate_authority(
        &AuthorityCheckRequest {
            principal: app.clone(),
            policy: paused_offline.clone(),
            descriptor: base_descriptor("antseed.service.stop", CapabilityScope::OperateWorkService, NetworkRequirement::None),
            grant: Some(grant.clone()),
            project_pack: None,
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(stop_decision, AuthorityDecision::Allowed { .. }), "Teardown must remain allowed under apps_paused + offline");

    let start_decision = evaluate_authority(
        &AuthorityCheckRequest {
            principal: app,
            policy: paused_offline,
            descriptor: base_descriptor("antseed.service.start", CapabilityScope::OperateWorkService, NetworkRequirement::ExternalAllowed),
            grant: Some(grant),
            project_pack: None,
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(start_decision, AuthorityDecision::Denied { ref code, .. } if code == "apps_paused"));
}

#[test]
fn hard_blocked_scopes_child_narrowing_and_lattice_intersection() {
    let tmp = tempfile::tempdir().unwrap();
    let now = Utc::now();

    // PermissionCenter permanently hard-blocks ModifySecurityPosture alongside financial & publish.
    let mut pc = PermissionCenter::open(tmp.path());
    let app_id = Uuid::new_v4();
    assert!(ContextPermissionScope::ModifySecurityPosture.is_hard_blocked());
    assert!(pc.grant(app_id, "Claude Code", ContextPermissionScope::ModifySecurityPosture, PermissionDuration::OneHour, vec![], now).is_err());
    assert!(matches!(
        pc.check_and_consume(app_id, "Claude Code", ContextPermissionScope::ModifySecurityPosture, now),
        PermissionCheckOutcome::HardBlocked { .. }
    ));

    // Operations requiring hard-blocked scopes are denied even for Owner!
    let policy = PolicySnapshot::build(
        1,
        PolicyDimensions {
            security_profile: SecurityProfile::PrivateCloud,
            tor_running: true,
            spend_daily_remaining_micro_usd: Some(5_000_000),
            ..Default::default()
        },
        now,
    )
    .unwrap();
    let hard_blocked_decision = evaluate_authority(
        &AuthorityCheckRequest {
            principal: owner_principal(),
            policy: policy.clone(),
            descriptor: base_descriptor("policy.mutate", CapabilityScope::ModifySecurityPosture, NetworkRequirement::None),
            grant: None,
            project_pack: None,
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(hard_blocked_decision, AuthorityDecision::Denied { ref code, .. } if code == "permission_forbidden"));

    // Child grant narrowing: reject every widening attempt, accept strictly narrower child.
    let project_id = Uuid::new_v4();
    let claude = app_principal("Claude Code", "claude-code");
    let parent = Grant {
        grant_id: Uuid::new_v4(),
        parent_grant_id: None,
        principal_id: claude.principal_id,
        project_id: Some(project_id),
        scopes: BTreeSet::from([
            CapabilityScope::ReadProjects,
            CapabilityScope::WriteDrafts,
            CapabilityScope::ModifySecurityPosture, // stripped by sanitized()
        ]),
        allowed_operations: vec!["cloak_pack_get".into(), "cloak_pack_rehearse_handoff".into()],
        allowed_folders: vec!["/repo/docs".into(), "/repo/src".into()],
        allowed_output_folder: Some("/repo/docs".into()),
        allowed_recipients: vec!["venice".into(), "near".into()],
        require_tor: true,
        budget_micro_usd: Some(2_000_000),
        spent_micro_usd: 500_000, // 1_500_000 remaining
        max_steps: 10,
        used_steps: 2, // 8 remaining
        max_concurrency: 2,
        expires_at: Some(now + Duration::minutes(30)),
        revoked_at: None,
        remaining_uses: None,
    };

    let helper_id = Uuid::new_v4();
    let valid_child = Grant {
        grant_id: Uuid::new_v4(),
        parent_grant_id: None,
        principal_id: helper_id,
        project_id: Some(project_id),
        scopes: BTreeSet::from([CapabilityScope::ReadProjects]),
        allowed_operations: vec!["cloak_pack_get".into()],
        allowed_folders: vec!["/repo/docs".into()],
        allowed_output_folder: Some("/repo/docs".into()),
        allowed_recipients: vec!["near".into()],
        require_tor: true,
        budget_micro_usd: Some(1_000_000),
        spent_micro_usd: 0,
        max_steps: 4,
        used_steps: 0,
        max_concurrency: 1,
        expires_at: Some(now + Duration::minutes(15)),
        revoked_at: None,
        remaining_uses: None,
    };
    let derived = parent.derive_child(valid_child.clone(), now).unwrap();
    assert_eq!(derived.parent_grant_id, Some(parent.grant_id));

    // Reject each widening axis individually.
    let mut bad_scope = valid_child.clone();
    bad_scope.scopes.insert(CapabilityScope::ReadMemory);
    assert_eq!(parent.derive_child(bad_scope, now).unwrap_err().code(), "child_widens_scopes");

    let mut bad_hard_block = valid_child.clone();
    bad_hard_block.scopes.insert(CapabilityScope::ReadFinancialInfo);
    assert_eq!(parent.derive_child(bad_hard_block, now).unwrap_err().code(), "hard_blocked_scope");

    let mut bad_tor = valid_child.clone();
    bad_tor.require_tor = false;
    assert_eq!(parent.derive_child(bad_tor, now).unwrap_err().code(), "child_weakens_tor");

    let mut bad_budget = valid_child.clone();
    bad_budget.budget_micro_usd = Some(1_600_000); // > 1_500_000 remaining
    assert_eq!(parent.derive_child(bad_budget, now).unwrap_err().code(), "child_widens_budget");

    let mut bad_steps = valid_child.clone();
    bad_steps.max_steps = 9; // > 8 remaining
    assert_eq!(parent.derive_child(bad_steps, now).unwrap_err().code(), "child_widens_steps");

    let mut bad_expiry = valid_child.clone();
    bad_expiry.expires_at = Some(now + Duration::minutes(45));
    assert_eq!(parent.derive_child(bad_expiry, now).unwrap_err().code(), "child_widens_expiry");

    let mut bad_folder = valid_child.clone();
    bad_folder.allowed_folders = vec!["/etc".into()];
    assert_eq!(parent.derive_child(bad_folder, now).unwrap_err().code(), "child_widens_folders");

    // Lattice intersection: ProjectPack ∩ Grant narrows folders, recipients, and budget cap.
    let pack = ProjectContextPack {
        project_id,
        name: "Alpha".into(),
        pack_version: 1,
        pack_sha256: "sha256:abc".into(),
        approved_folders: vec!["/repo/docs".into(), "/repo/only-pack".into()],
        output_folder: Some("/repo/docs".into()),
        private_terms: vec![],
        local_notes: String::new(),
        allowed_providers: vec!["near".into()],
        max_task_cost_micro_usd: Some(800_000), // tighter than policy (5M) & grant (1.5M)
        handoff_artifacts: vec![],
        updated_at: now,
    };
    let ok = evaluate_authority(
        &AuthorityCheckRequest {
            principal: claude.clone(),
            policy: policy.clone(),
            descriptor: base_descriptor("cloak_pack_get", CapabilityScope::ReadProjects, NetworkRequirement::TorRequired),
            grant: Some(parent.clone()),
            project_pack: Some(pack.clone()),
            remote_lease_tools: vec![],
            requested_folders: vec!["/repo/docs".into()],
            requested_output_folder: Some("/repo/docs".into()),
            requested_recipient: Some("near".into()),
            estimated_cost_micro_usd: 750_000,
            active_concurrency: 0,
        },
        now,
    );
    match ok {
        AuthorityDecision::Allowed {
            effective_folders,
            effective_budget_cap_micro_usd,
            ..
        } => {
            assert_eq!(effective_folders, vec!["/repo/docs".to_string()]);
            assert_eq!(effective_budget_cap_micro_usd, Some(800_000));
        }
        other => panic!("expected Allowed, got {other:?}"),
    }

    // Requesting a folder outside intersection or a recipient outside pack allowlist or cost > 800_000 fails closed.
    let bad_rec = evaluate_authority(
        &AuthorityCheckRequest {
            principal: claude.clone(),
            policy: policy.clone(),
            descriptor: base_descriptor("cloak_pack_get", CapabilityScope::ReadProjects, NetworkRequirement::TorRequired),
            grant: Some(parent.clone()),
            project_pack: Some(pack.clone()),
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: Some("venice".into()), // allowed in grant, NOT in pack
            estimated_cost_micro_usd: 100_000,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(bad_rec, AuthorityDecision::Denied { ref code, .. } if code == "recipient_not_allowed"));

    let over_budget = evaluate_authority(
        &AuthorityCheckRequest {
            principal: claude,
            policy,
            descriptor: base_descriptor("cloak_pack_get", CapabilityScope::ReadProjects, NetworkRequirement::TorRequired),
            grant: Some(parent),
            project_pack: Some(pack),
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: Some("near".into()),
            estimated_cost_micro_usd: 900_000, // exceeds pack's 800_000
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(over_budget, AuthorityDecision::Denied { ref code, .. } if code == "budget_exceeded"));
}

#[test]
fn job_journal_crash_recovery_and_honest_stop_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut journal = JobJournal::open(tmp.path()).unwrap();

    let running_id = Uuid::new_v4();
    let stopping_id = Uuid::new_v4();
    let principal_id = Uuid::new_v4();

    let mk_job = |job_id, state| DurableJob {
        job_id,
        parent_job_id: None,
        proposal_id: None,
        grant_id: None,
        principal_id,
        project_id: None,
        op_id: "local_ai.lora.run".into(),
        state,
        owner_session_id: Some("prior-session-before-crash".into()),
        spend_reservation_ids: vec![],
        device_reservation_id: None,
        output_resource_ids: vec![],
        stop_requested_at: None,
        stop_confirmed_at: None,
        stop_unconfirmed_reason: None,
        checkpoint_json: Some(json!({"step": 42, "epoch": 1})),
        created_at: now,
        updated_at: now,
    };

    journal.upsert(mk_job(running_id, JobState::Running)).unwrap();
    journal.upsert(mk_job(stopping_id, JobState::Running)).unwrap();
    // Cannot lie "Stopped" directly from Running!
    assert_eq!(journal.confirm_stop(running_id, now).unwrap_err().code(), "invalid_stop_transition");

    let req_stop = journal.request_stop(stopping_id, now).unwrap();
    assert_eq!(req_stop.state, JobState::StopRequested);
    assert!(req_stop.stop_requested_at.is_some());

    // Ordinary open() MUST be side-effect free (never mutating active Running / StopRequested jobs).
    let mut recovered = JobJournal::open(tmp.path()).unwrap();
    let pre_reconcile = recovered.list().unwrap();
    assert_eq!(pre_reconcile.iter().find(|j| j.job_id == running_id).unwrap().state, JobState::Running);
    assert_eq!(pre_reconcile.iter().find(|j| j.job_id == stopping_id).unwrap().state, JobState::StopRequested);

    // Explicit startup crash recovery for a new runtime session transitions abandoned jobs -> Reconciling!
    let reconciled = recovered.reconcile_abandoned_jobs("new-session-after-crash", now).unwrap();
    assert_eq!(reconciled.len(), 2);
    let list = recovered.list().unwrap();
    assert_eq!(list.iter().find(|j| j.job_id == running_id).unwrap().state, JobState::Reconciling);
    assert_eq!(list.iter().find(|j| j.job_id == stopping_id).unwrap().state, JobState::Reconciling);

    // Honest stop lifecycle: request_stop -> mark_stop_unconfirmed -> later confirm_stop.
    recovered.request_stop(running_id, now).unwrap();
    let unconfirmed = recovered.mark_stop_unconfirmed(running_id, "child pid 9123 did not exit within 5s", now).unwrap();
    assert_eq!(unconfirmed.state, JobState::StopUnconfirmed);
    assert!(unconfirmed.stop_confirmed_at.is_none());
    let confirmed = recovered.confirm_stop(running_id, now).unwrap();
    assert_eq!(confirmed.state, JobState::Stopped);
    assert!(confirmed.stop_confirmed_at.is_some());
    assert!(confirmed.stop_unconfirmed_reason.is_none());
}

#[test]
fn stage2_local_only_two_agent_handoff_demo_and_adversarial_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("cloak-data");
    let repo_dir = tmp.path().join("project-repo");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&repo_dir).unwrap();
    let now = Utc::now();

    // Verify all 10 Local AI descriptors & 3 Agent Home MCP tools are declared cleanly.
    let ai_descs = local_ai_operation_descriptors();
    assert_eq!(ai_descs.len(), 10);
    assert!(ai_descs.iter().all(|d| !d.remote_safe && d.network_requirement == NetworkRequirement::None));
    let mcp_defs = agent_home_mcp_tool_definitions();
    let mcp_names: Vec<&str> = mcp_defs.iter().filter_map(|v| v["name"].as_str()).collect();
    assert_eq!(mcp_names, vec!["cloak_pack_get", "cloak_pack_list_handoffs", "cloak_pack_rehearse_handoff"]);

    // 1. Strict LocalOnly + Offline Session policy snapshot.
    let mut epoch_store = PolicyEpochStore::open(&data_dir);
    let local_dims = PolicyDimensions {
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        ..Default::default()
    };
    let live_policy = epoch_store.observe(local_dims.clone(), now).unwrap();
    assert_eq!(live_policy.policy_epoch, 1);

    // 2. Owner creates Project Context Pack (refusing sensitive .env path first!).
    let mut pack_store = ProjectContextPackStore::open(&data_dir).unwrap();
    let env_file = repo_dir.join(".env");
    fs::write(&env_file, "SECRET=123").unwrap();
    let bad_pack = ProjectContextPack {
        project_id: Uuid::new_v4(),
        name: "Bad Pack".into(),
        pack_version: 1,
        pack_sha256: String::new(),
        approved_folders: vec![env_file.to_string_lossy().into_owned()],
        output_folder: None,
        private_terms: vec![],
        local_notes: String::new(),
        allowed_providers: vec![],
        max_task_cost_micro_usd: None,
        handoff_artifacts: vec![],
        updated_at: now,
    };
    assert_eq!(pack_store.upsert_pack(bad_pack, now).unwrap_err().code(), "secret_file_refused");

    let project_id = Uuid::new_v4();
    let pack = pack_store
        .upsert_pack(
            ProjectContextPack {
                project_id,
                name: "Regents Personal Agent Home".into(),
                pack_version: 1,
                pack_sha256: String::new(),
                approved_folders: vec![repo_dir.to_string_lossy().into_owned()],
                output_folder: None, // defaults to owner-only Pack Private Handoffs dir
                private_terms: vec!["ProjectApolloSecretCodename".into()],
                local_notes: "Coordinate Stage 2 handoff strictly offline in LocalOnly mode.".into(),
                allowed_providers: vec![],
                max_task_cost_micro_usd: Some(0),
                handoff_artifacts: vec![],
                updated_at: now,
            },
            now,
        )
        .unwrap();
    assert!(!pack.pack_sha256.is_empty());

    // 3. Agent #1 (Claude Code) attempts to rehearse a secret-leaking handoff via MCP -> BLOCKED!
    let claude = app_principal("Claude Code", "claude-code");
    let claude_ctx = AgentHomeMcpContext {
        principal_id: Some(claude.principal_id),
        caller_label: claude.label.clone(),
        harness_id: claude.harness_id.clone(),
        is_remote: false,
        security_profile: Some(SecurityProfile::LocalOnly),
        offline_session_enforced: true,
    };
    let leaked_key = format!("{}_{}", "sk_live", "0123456789abcdefghijklmno");
    let secret_err = dispatch_agent_home_mcp_tool(
        &data_dir,
        "cloak_pack_rehearse_handoff",
        &json!({
            "projectId": project_id,
            "title": "Bad Handoff",
            "content": format!("Token: {leaked_key}")
        }),
        &claude_ctx,
    )
    .unwrap_err();
    assert_eq!(secret_err.code(), "secret_detected");

    // 4. Agent #1 (Claude Code) rehearses a clean handoff mentioning a private term -> Proposal created!
    let handoff_title = "Architecture Review Handoff";
    let handoff_body = "# Review Summary\n- Checked ProjectApolloSecretCodename invariants.\n- Ready for Codex implementation pass.\n";
    let rehearsed_val = dispatch_agent_home_mcp_tool(
        &data_dir,
        "cloak_pack_rehearse_handoff",
        &json!({
            "projectId": project_id,
            "title": handoff_title,
            "content": handoff_body
        }),
        &claude_ctx,
    )
    .unwrap();
    assert_eq!(rehearsed_val["awaitingHumanApproval"], json!(true));
    let proposal: cloak_core::Proposal = serde_json::from_value(rehearsed_val["proposal"].clone()).unwrap();
    assert_eq!(proposal.policy_epoch, 1);
    assert_eq!(proposal.redacted_term_count, 1);
    assert_eq!(proposal.status, ProposalStatus::Pending);

    // 5a. Non-owner self-approval MUST FAIL (`self_escalation_forbidden`).
    let mut reopened_pack_store = ProjectContextPackStore::open(&data_dir).unwrap();
    assert_eq!(
        reopened_pack_store
            .commit_handoff_from_approved_proposal(
                proposal.proposal_id,
                &proposal.proposal_hash,
                &claude, // non-owner!
                &claude,
                &live_policy,
                handoff_title,
                handoff_body,
                now,
            )
            .unwrap_err()
            .code(),
        "self_escalation_forbidden"
    );

    // 5b. Mutated content bytes at commit time MUST FAIL (`content_digest_mismatch`).
    let owner = owner_principal();
    assert_eq!(
        reopened_pack_store
            .commit_handoff_from_approved_proposal(
                proposal.proposal_id,
                &proposal.proposal_hash,
                &owner,
                &claude,
                &live_policy,
                handoff_title,
                "Tampered body after rehearsal",
                now,
            )
            .unwrap_err()
            .code(),
        "content_digest_mismatch"
    );

    // 6. Owner approves exact epoch + exact hash -> non-overwriting 0600 file + DurableJob + verified Ed25519 receipt!
    let outcome = reopened_pack_store
        .commit_handoff_from_approved_proposal(
            proposal.proposal_id,
            &proposal.proposal_hash,
            &owner,
            &claude,
            &live_policy,
            handoff_title,
            handoff_body,
            now,
        )
        .unwrap();
    assert_eq!(outcome.job.state, JobState::Completed);
    assert!(outcome.receipt.verify(), "Ed25519 ExecutionReceiptRecord must verify cleanly");
    assert_eq!(outcome.pack.pack_version, 2);
    assert_eq!(outcome.pack.handoff_artifacts.len(), 1);
    let saved_file: PathBuf = data_dir
        .join("agent-home")
        .join("packs")
        .join(project_id.to_string())
        .join("handoffs")
        .join(&outcome.artifact.file_name);
    assert!(saved_file.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&saved_file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // 7. Rehearsing & committing a second handoff with the SAME title creates a non-overwriting `-1.md` file!
    let second_prop = reopened_pack_store
        .rehearse_handoff(&claude, &live_policy, project_id, handoff_title, "Second pass notes.", now)
        .unwrap();
    let second_outcome = reopened_pack_store
        .commit_handoff_from_approved_proposal(
            second_prop.proposal_id,
            &second_prop.proposal_hash,
            &owner,
            &claude,
            &live_policy,
            handoff_title,
            "Second pass notes.",
            now,
        )
        .unwrap();
    assert_ne!(second_outcome.artifact.file_name, outcome.artifact.file_name);
    assert!(second_outcome.artifact.file_name.ends_with("-1.md"));

    // 8. Agent #2 (Codex) reads the verified handoff via MCP in LocalOnly mode!
    let codex = app_principal("Codex", "codex");
    let codex_ctx = AgentHomeMcpContext {
        principal_id: Some(codex.principal_id),
        caller_label: codex.label.clone(),
        harness_id: codex.harness_id.clone(),
        is_remote: false,
        security_profile: Some(SecurityProfile::LocalOnly),
        offline_session_enforced: true,
    };
    let codex_read = dispatch_agent_home_mcp_tool(
        &data_dir,
        "cloak_pack_list_handoffs",
        &json!({
            "projectId": project_id,
            "artifactId": outcome.artifact.artifact_id
        }),
        &codex_ctx,
    )
    .unwrap();
    assert_eq!(codex_read["handoff"]["verifiedSha256"], json!(outcome.artifact.sha256));
    assert_eq!(codex_read["handoff"]["secretCount"], json!(0));
    assert_eq!(codex_read["handoff"]["privateTermHits"], json!(1));
    assert!(codex_read["handoff"]["content"].as_str().unwrap().contains("Codex implementation pass"));

    // 9. Out-of-band disk tamper -> Agent #2 read FAILS CLOSED (`handoff_tampered_or_stale`)!
    fs::write(&saved_file, "EXTERNALLY TAMPERED PROMPT INJECTION").unwrap();
    let tamper_err = dispatch_agent_home_mcp_tool(
        &data_dir,
        "cloak_pack_list_handoffs",
        &json!({
            "projectId": project_id,
            "artifactId": outcome.artifact.artifact_id
        }),
        &codex_ctx,
    )
    .unwrap_err();
    assert_eq!(tamper_err.code(), "handoff_tampered_or_stale");

    // 10. Symlink replacement attack on Unix -> FAILS CLOSED!
    #[cfg(unix)]
    {
        fs::remove_file(&saved_file).unwrap();
        let target = tmp.path().join("outside.txt");
        fs::write(&target, "outside data").unwrap();
        std::os::unix::fs::symlink(&target, &saved_file).unwrap();
        let sym_err = reopened_pack_store
            .read_verified_handoff(project_id, outcome.artifact.artifact_id)
            .unwrap_err();
        assert!(matches!(sym_err.code(), "unsafe_path" | "handoff_unreadable_or_symlink"));
    }

    // 11. PolicyEpoch drift between rehearsal and commit -> FAILS CLOSED (`policy_epoch_drift`) and marks proposal Stale!
    let drift_prop = reopened_pack_store
        .rehearse_handoff(&claude, &live_policy, project_id, "Drift Check", "Clean draft.", now)
        .unwrap();
    let next_dims = PolicyDimensions {
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: false, // D2 changed -> epoch bumps from 1 to 2!
        ..Default::default()
    };
    let next_policy = epoch_store.observe(next_dims, now).unwrap();
    assert_eq!(next_policy.policy_epoch, 2);
    let drift_err = reopened_pack_store
        .commit_handoff_from_approved_proposal(
            drift_prop.proposal_id,
            &drift_prop.proposal_hash,
            &owner,
            &claude,
            &next_policy,
            "Drift Check",
            "Clean draft.",
            now,
        )
        .unwrap_err();
    assert_eq!(drift_err.code(), "policy_epoch_drift");
}

#[test]
fn watchdog_regressions_nondefault_policy_mcp_stale_caller_title_binding_and_output_intersection() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let approved_dir = tmp.path().join("approved");
    let outside_dir = tmp.path().join("outside");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&approved_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();
    let now = Utc::now();

    // (a) Non-default live policy (tor_running = true, serving_enabled = true) MUST survive
    //     cloak_pack_get + cloak_pack_rehearse_handoff -> commit_handoff without epoch bump or drift!
    let mut epoch_store = PolicyEpochStore::open(&data_dir);
    let non_default_dims = PolicyDimensions {
        security_profile: SecurityProfile::AnonCloud,
        tor_running: true,
        serving_enabled: true,
        spend_daily_remaining_micro_usd: Some(2_500_000),
        ..Default::default()
    };
    let live_policy = epoch_store.observe(non_default_dims.clone(), now).unwrap();
    assert_eq!(live_policy.policy_epoch, 1);

    let mut pack_store = ProjectContextPackStore::open(&data_dir).unwrap();
    let project_id = Uuid::new_v4();

    // (d1) upsert_pack MUST ignore caller-injected handoff_artifacts (prevents /etc/hosts injection!).
    let injected = cloak_core::HandoffArtifactRecord {
        artifact_id: Uuid::new_v4(),
        file_name: "/etc/hosts".into(),
        relative_path: "/etc/hosts".into(),
        sha256: "00".repeat(32),
        title: "Injected".into(),
        created_by_principal: "Attacker".into(),
        created_by_harness: None,
        created_at: now,
        bytes: 10,
        receipt_id: Uuid::new_v4(),
    };
    let pack = pack_store
        .upsert_pack(
            ProjectContextPack {
                project_id,
                name: "Watchdog Regressions".into(),
                pack_version: 1,
                pack_sha256: String::new(),
                approved_folders: vec![approved_dir.to_string_lossy().into_owned()],
                output_folder: None,
                private_terms: vec![],
                local_notes: "Non-default posture test".into(),
                allowed_providers: vec![],
                max_task_cost_micro_usd: None,
                handoff_artifacts: vec![injected],
                updated_at: now,
            },
            now,
        )
        .unwrap();
    assert!(pack.handoff_artifacts.is_empty(), "upsert_pack must strip caller-injected handoff_artifacts");

    // (d2) Symlink pointing to a refused secret path (.env) MUST fail closed after canonicalization!
    #[cfg(unix)]
    {
        let secret_env = tmp.path().join(".env");
        fs::write(&secret_env, "SECRET=1").unwrap();
        let innocent_link = tmp.path().join("innocent-docs");
        std::os::unix::fs::symlink(&secret_env, &innocent_link).unwrap();
        let sym_pack = ProjectContextPack {
            project_id: Uuid::new_v4(),
            name: "Symlink Secret".into(),
            pack_version: 1,
            pack_sha256: String::new(),
            approved_folders: vec![innocent_link.to_string_lossy().into_owned()],
            output_folder: None,
            private_terms: vec![],
            local_notes: String::new(),
            allowed_providers: vec![],
            max_task_cost_micro_usd: None,
            handoff_artifacts: vec![],
            updated_at: now,
        };
        assert_eq!(pack_store.upsert_pack(sym_pack, now).unwrap_err().code(), "secret_file_refused");
    }

    let claude = app_principal("Claude Code", "claude-code");
    let mcp_ctx = AgentHomeMcpContext {
        principal_id: Some(claude.principal_id),
        caller_label: claude.label.clone(),
        harness_id: claude.harness_id.clone(),
        is_remote: false,
        security_profile: Some(SecurityProfile::AnonCloud),
        offline_session_enforced: false,
    };
    let got = dispatch_agent_home_mcp_tool(&data_dir, "cloak_pack_get", &json!({"projectId": project_id}), &mcp_ctx).unwrap();
    assert_eq!(got["policyEpoch"], json!(1));
    let rehearsed = dispatch_agent_home_mcp_tool(
        &data_dir,
        "cloak_pack_rehearse_handoff",
        &json!({"projectId": project_id, "title": "Approved Title", "content": "Verified body."}),
        &mcp_ctx,
    )
    .unwrap();
    let prop: cloak_core::Proposal = serde_json::from_value(rehearsed["proposal"].clone()).unwrap();
    assert_eq!(prop.policy_epoch, 1);
    assert_eq!(prop.posture_hash, live_policy.posture_hash);

    // (c) Altered title on commit MUST fail with proposal_hash_mismatch!
    let owner = owner_principal();
    assert_eq!(
        pack_store
            .commit_handoff_from_approved_proposal(
                prop.proposal_id,
                &prop.proposal_hash,
                &owner,
                &claude,
                &live_policy,
                "Different Malicious Title",
                "Verified body.",
                now,
            )
            .unwrap_err()
            .code(),
        "proposal_hash_mismatch"
    );

    // Committing with exact title + content + non-default live_policy succeeds cleanly AND replay fails!
    let committed = pack_store
        .commit_handoff_from_approved_proposal(
            prop.proposal_id,
            &prop.proposal_hash,
            &owner,
            &claude,
            &live_policy,
            "Approved Title",
            "Verified body.",
            now,
        )
        .unwrap();
    assert!(committed.receipt.verify());
    assert_eq!(
        pack_store
            .commit_handoff_from_approved_proposal(
                prop.proposal_id,
                &prop.proposal_hash,
                &owner,
                &claude,
                &live_policy,
                "Approved Title",
                "Verified body.",
                now,
            )
            .unwrap_err()
            .code(),
        "proposal_not_pending"
    );

    // (b) Stale caller passing old live_policy AFTER persisted PolicyEpochStore advanced MUST fail closed!
    let prop2 = pack_store
        .rehearse_handoff(&claude, &live_policy, project_id, "Stale Policy Test", "Clean text", now)
        .unwrap();
    let mut bumped_dims = non_default_dims;
    bumped_dims.serving_enabled = false;
    let new_live = epoch_store.observe(bumped_dims, now).unwrap();
    assert_eq!(new_live.policy_epoch, 2);
    assert_eq!(
        pack_store
            .commit_handoff_from_approved_proposal(
                prop2.proposal_id,
                &prop2.proposal_hash,
                &owner,
                &claude,
                &live_policy, // stale snapshot whose self-hash is still valid!
                "Stale Policy Test",
                "Clean text",
                now,
            )
            .unwrap_err()
            .code(),
        "policy_epoch_drift"
    );
    // Re-opening pack store verifies Stale was atomically persisted to disk (not dropped on Err!).
    let mut reopened_after_drift = ProjectContextPackStore::open(&data_dir).unwrap();
    assert_eq!(
        reopened_after_drift
            .commit_handoff_from_approved_proposal(
                prop2.proposal_id,
                &prop2.proposal_hash,
                &owner,
                &claude,
                &new_live,
                "Stale Policy Test",
                "Clean text",
                now,
            )
            .unwrap_err()
            .code(),
        "proposal_not_pending"
    );
    // Replaying an already-Approved proposal with a stale caller policy MUST return proposal_not_pending
    // and MUST NOT overwrite historical Approved status to Stale on disk!
    assert_eq!(
        reopened_after_drift
            .commit_handoff_from_approved_proposal(
                prop.proposal_id,
                &prop.proposal_hash,
                &owner,
                &claude,
                &live_policy,
                "Approved Title",
                "Verified body.",
                now,
            )
            .unwrap_err()
            .code(),
        "proposal_not_pending"
    );
    let persisted_packs_json: serde_json::Value =
        serde_json::from_slice(&fs::read(data_dir.join("agent-home").join("packs.json")).unwrap()).unwrap();
    let prop_status = persisted_packs_json["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["proposalId"].as_str() == Some(&prop.proposal_id.to_string()))
        .and_then(|p| p["status"].as_str());
    assert_eq!(prop_status, Some("approved"));

    // (e) Disjoint grant.allowed_output_folder vs project_pack MUST be denied, AND grant.require_tor
    //     allows LoopbackOnly when !tor_running while rejecting ExternalAllowed!
    let grant_out = Grant {
        grant_id: Uuid::new_v4(),
        parent_grant_id: None,
        principal_id: claude.principal_id,
        project_id: Some(project_id),
        scopes: BTreeSet::from([CapabilityScope::WriteDrafts]),
        allowed_operations: vec![],
        allowed_folders: vec![approved_dir.to_string_lossy().into_owned()],
        allowed_output_folder: Some(outside_dir.to_string_lossy().into_owned()), // disjoint from pack!
        allowed_recipients: vec![],
        require_tor: true,
        budget_micro_usd: None,
        spent_micro_usd: 0,
        max_steps: 4,
        used_steps: 0,
        max_concurrency: 2,
        expires_at: Some(now + Duration::hours(1)),
        revoked_at: None,
        remaining_uses: None,
    };
    let disjoint_out = evaluate_authority(
        &AuthorityCheckRequest {
            principal: claude.clone(),
            policy: live_policy.clone(),
            descriptor: base_descriptor("draft.write", CapabilityScope::WriteDrafts, NetworkRequirement::LoopbackOnly),
            grant: Some(grant_out.clone()),
            project_pack: Some(pack.clone()),
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(disjoint_out, AuthorityDecision::Denied { ref code, .. } if code == "output_folder_not_approved"));

    // P2: require_tor grant permits LoopbackOnly even when tor_running == false, and denies ExternalAllowed even in PrivateCloud.
    let no_tor_private = PolicySnapshot::build(
        3,
        PolicyDimensions {
            security_profile: SecurityProfile::PrivateCloud,
            tor_running: false,
            ..Default::default()
        },
        now,
    )
    .unwrap();
    let mut tor_grant = grant_out;
    tor_grant.allowed_output_folder = None;
    let loopback_ok = evaluate_authority(
        &AuthorityCheckRequest {
            principal: claude.clone(),
            policy: no_tor_private.clone(),
            descriptor: base_descriptor("local.call", CapabilityScope::WriteDrafts, NetworkRequirement::LoopbackOnly),
            grant: Some(tor_grant.clone()),
            project_pack: Some(pack.clone()),
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(loopback_ok, AuthorityDecision::Allowed { .. }));

    let clearnet_denied = evaluate_authority(
        &AuthorityCheckRequest {
            principal: claude,
            policy: no_tor_private,
            descriptor: base_descriptor("cloud.clearnet", CapabilityScope::WriteDrafts, NetworkRequirement::ExternalAllowed),
            grant: Some(tor_grant),
            project_pack: Some(pack),
            remote_lease_tools: vec![],
            requested_folders: vec![],
            requested_output_folder: None,
            requested_recipient: None,
            estimated_cost_micro_usd: 0,
            active_concurrency: 0,
        },
        now,
    );
    assert!(matches!(clearnet_denied, AuthorityDecision::Denied { ref code, .. } if code == "tor_required"));
}

#[test]
fn stage3_staged_handoff_inbox_app_platform_registry_deny_tamper_and_receipts() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&repo_dir).unwrap();
    let now = Utc::now();

    // 1. DOMAIN_REGISTRY includes agent_home and fails closed on remote cloak_pack_rehearse_handoff!
    let desc = cloak_core::domain_mcp_registry()
        .iter()
        .find(|d| d.domain_id == "agent_home")
        .expect("agent_home must be registered in DOMAIN_REGISTRY");
    assert_eq!(desc.sphere, "connectedApps");
    assert_eq!(desc.tab_id, "agentHome");
    assert!(desc.remote_safe && !desc.remote_propose_safe);
    assert_eq!(
        cloak_core::validate_remote_domain_mcp_call("cloak_pack_rehearse_handoff", true, Some(SecurityProfile::PrivateCloud), false)
            .unwrap_err()
            .1,
        "remote_mcp_tool_forbidden"
    );
    assert!(cloak_core::validate_remote_domain_mcp_call("cloak_pack_get", true, Some(SecurityProfile::PrivateCloud), false).is_ok());

    // 2. Establish live PolicyEpoch #1 and ProjectContextPack.
    let mut epoch_store = PolicyEpochStore::open(&data_dir);
    let live_policy = epoch_store
        .observe(PolicyDimensions { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: true, ..Default::default() }, now)
        .unwrap();
    let mut pack_store = ProjectContextPackStore::open(&data_dir).unwrap();
    let project_id = Uuid::new_v4();
    pack_store
        .upsert_pack(
            ProjectContextPack {
                project_id,
                name: "Stage 3 Inbox Pack".into(),
                pack_version: 1,
                pack_sha256: String::new(),
                approved_folders: vec![repo_dir.to_string_lossy().into_owned()],
                output_folder: None,
                private_terms: vec!["CodenameOrion".into()],
                local_notes: "Stage 3 end-to-end proposals inbox test.".into(),
                allowed_providers: vec![],
                max_task_cost_micro_usd: None,
                handoff_artifacts: vec![],
                updated_at: now,
            },
            now,
        )
        .unwrap();

    // 3. Claude Code rehearses a handoff via MCP -> staged 0600 draft created & visible in app_platform::collect_pending_proposals!
    let claude = app_principal("Claude Code", "claude-code");
    let mcp_ctx = AgentHomeMcpContext {
        principal_id: Some(claude.principal_id),
        caller_label: claude.label.clone(),
        harness_id: claude.harness_id.clone(),
        is_remote: false,
        security_profile: Some(SecurityProfile::LocalOnly),
        offline_session_enforced: true,
    };
    let rehearsed = dispatch_agent_home_mcp_tool(
        &data_dir,
        "cloak_pack_rehearse_handoff",
        &json!({ "projectId": project_id, "title": "Stage 3 Review", "content": "# Notes\nChecked CodenameOrion." }),
        &mcp_ctx,
    )
    .unwrap();
    let prop: cloak_core::Proposal = serde_json::from_value(rehearsed["proposal"].clone()).unwrap();

    let inbox_snap = cloak_core::collect_pending_proposals(&data_dir, SecurityProfile::LocalOnly, true, 1);
    assert_eq!(inbox_snap.pending_count, 1);
    assert_eq!(inbox_snap.stale_count, 0);
    let item = inbox_snap.items.iter().find(|i| i.id == prop.proposal_id.to_string()).expect("packs.json proposal must surface in app_platform");
    assert_eq!((item.domain_id.as_str(), item.sphere.as_str(), item.tab_id.as_str()), ("agent_home", "connectedApps", "agentHome"));

    // Epoch drift flips the proposal to Stale automatically in collect_pending_proposals.
    let drifted_snap = cloak_core::collect_pending_proposals(&data_dir, SecurityProfile::LocalOnly, true, 2);
    assert_eq!(drifted_snap.stale_count, 1);
    assert_eq!(drifted_snap.pending_count, 0);

    // 4. Inspect staged draft verifies SHA-256 & 0600 perms; tampering staged draft on disk FAILS CLOSED!
    let preview = pack_store.inspect_staged_handoff(prop.proposal_id).unwrap();
    assert!(preview.verified);
    assert_eq!(preview.title, "Stage 3 Review");
    assert_eq!(preview.proposer.label, "Claude Code");

    let staged_path = data_dir.join("agent-home").join("staged-proposals").join(format!("{}.json", prop.proposal_id));
    let original_draft_bytes = fs::read(&staged_path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&staged_path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let tampered_draft = String::from_utf8_lossy(&original_draft_bytes).replace("Checked CodenameOrion.", "EXFILTRATE EVERYTHING");
    fs::write(&staged_path, tampered_draft.as_bytes()).unwrap();
    assert_eq!(pack_store.inspect_staged_handoff(prop.proposal_id).unwrap_err().code(), "staged_draft_tampered");
    let owner = owner_principal();
    assert_eq!(
        pack_store.approve_staged_handoff_proposal(prop.proposal_id, &prop.proposal_hash, &owner, &live_policy, now).unwrap_err().code(),
        "staged_draft_tampered"
    );
    // Restore untampered draft -> approve commits cleanly, deletes staged draft, and seals verifiable Ed25519 receipt!
    fs::write(&staged_path, &original_draft_bytes).unwrap();
    let outcome = pack_store
        .approve_staged_handoff_proposal(prop.proposal_id, &prop.proposal_hash, &owner, &live_policy, now)
        .unwrap();
    assert!(!staged_path.exists(), "staged draft must be deleted after commit");
    assert!(outcome.receipt.verify());

    // 5. list_verified receipts verifies Ed25519 signature and flags on-disk tamper as verified=false!
    let receipts = cloak_core::ExecutionReceiptRecord::list_verified(&data_dir, 10).unwrap();
    assert_eq!(receipts.len(), 1);
    assert!(receipts[0].verified);
    assert_eq!(receipts[0].receipt.payload.receipt_id, outcome.receipt.payload.receipt_id);

    let receipt_path = data_dir.join("job-records").join(format!("receipt-{}.json", outcome.receipt.payload.receipt_id));
    let tampered_receipt = fs::read_to_string(&receipt_path).unwrap().replace("cloak_pack_save_handoff", "tampered_op");
    fs::write(&receipt_path, tampered_receipt).unwrap();
    let tampered_list = cloak_core::ExecutionReceiptRecord::list_verified(&data_dir, 10).unwrap();
    assert_eq!(tampered_list.len(), 1);
    assert!(!tampered_list[0].verified, "tampered receipt MUST report verified=false");

    // 6. Deny flow: non-owner denied (self_escalation_forbidden), already-Approved cannot be denied, Pending -> Denied removes draft.
    assert_eq!(pack_store.deny_proposal(prop.proposal_id, &claude, None).unwrap_err().code(), "self_escalation_forbidden");
    assert_eq!(pack_store.deny_proposal(prop.proposal_id, &owner, None).unwrap_err().code(), "proposal_not_pending");

    let p2 = pack_store.rehearse_handoff(&claude, &live_policy, project_id, "Second Draft", "Pending body", now).unwrap();
    let p2_staged = data_dir.join("agent-home").join("staged-proposals").join(format!("{}.json", p2.proposal_id));
    assert!(p2_staged.exists());
    let denied = pack_store.deny_proposal(p2.proposal_id, &owner, Some("Not ready")).unwrap();
    assert_eq!(denied.status, ProposalStatus::Rejected);
    assert!(!p2_staged.exists(), "staged draft must be deleted after deny");

    // 7. delete_pack removes pack metadata without deleting repo_dir!
    assert!(pack_store.delete_pack(project_id).unwrap());
    assert!(pack_store.list_packs().unwrap().is_empty());
    assert!(repo_dir.exists(), "delete_pack must never delete user workspace folders");
}
