use std::fs;
use std::sync::Arc;

use chrono::{Duration, Utc};
use cloak_core::{
    BioAdapter, BioResearchRequest, COMPILED_SCIENCE_CONTRACTS, EvidenceState, FileVisibility,
    MOLECULE_LOCAL_CONFIDENTIAL_LABEL, MOLECULE_PRIVATE_ENCRYPTED_LABEL,
    MOLECULE_PRIVATE_UNENCRYPTED_LABEL, MoleculeEnvelope, MoleculeRole, OpenLabsProject,
    RIGHTS_INTERPRETATION_NOT_COMPUTED, RemoteMcpLeaseOptions, ScienceController, ScienceError,
    ScienceIdentityKind, ScienceMcpContext, ScienceNetworkGate, ScienceOpJournal, ScienceOpKind,
    ScienceOpPhase, ScienceOperation, ScienceOutcomeTrack, SciencePaymentBinding,
    SciencePrivacyProfile, SecurityProfile, SpendLedger, SpendPolicy, UnverifiedProtocolEnvelope,
    authorize_science_payment_quote, baseline_molecule_labs, build_research_disclosure_preview,
    create_remote_mcp_lease, dispatch_science_mcp_tool_with_context, science_eip55_checksum,
    science_mcp_tool_definitions, validate_scientific_safety_request, verify_manifest_contract,
};
#[cfg(unix)]
use cloak_core::{reject_any_symlink_in_path, stage_science_payload};
use serde_json::json;
use tempfile::tempdir;
use uuid::Uuid;

struct PanicNetworkAdapter;
impl BioAdapter for PanicNetworkAdapter {
    fn fetch_openlabs(&self, _: &str) -> Result<Vec<OpenLabsProject>, ScienceError> {
        panic!("outbound fetch_openlabs MUST NOT be called in LocalOnly or Offline mode");
    }
}

#[test]
fn prd_01_local_only_and_offline_guarantee_zero_outbound_calls() {
    let dir = tempdir().unwrap();
    let mut ctrl = ScienceController::open(dir.path()).unwrap().with_adapter(Arc::new(PanicNetworkAdapter));
    assert!(!ctrl.network_gate().allowed);
    assert!(!ctrl.search_research("senolytic", 10).unwrap().is_empty());

    let req = BioResearchRequest { question: "Summarize published senolytic trials".into(), query_kind: "papers".into(), raw_capability_override: None };
    assert!(matches!(ctrl.preview_literature_research(&req), Err(ScienceError::NetworkGateBlocked(_))));

    ctrl.config.privacy_profile = SciencePrivacyProfile::ResearchNetwork;
    ctrl.sync_runtime_gate(SecurityProfile::PrivateCloud, true, Some(9050), None);
    assert!(!ctrl.network_gate().allowed);
    assert!(!ctrl.search_research("proteomics", 5).unwrap().is_empty());
}

#[test]
fn prd_02_scientific_safety_boundary_blocks_design_wetlab_and_generic_bios() {
    for safe_kind in ["papers", "patents", "clinicalTrials", "publicDatabase", "evidenceSynthesis"] {
        let ok_req = BioResearchRequest { question: "Compare published biomarker sensitivity across cohorts".into(), query_kind: safe_kind.into(), raw_capability_override: None };
        assert!(validate_scientific_safety_request(&ok_req).is_ok());
    }
    for unsafe_q in [
        "Run binder design for target X",
        "Perform de novo protein design and sequence optimization",
        "Generate a wet-lab protocol execution checklist",
        "Order DNA synthesis for viral virulence factor",
        "Evaluate gain of function pathogen design",
    ] {
        let req = BioResearchRequest { question: unsafe_q.into(), query_kind: "papers".into(), raw_capability_override: None };
        assert!(matches!(validate_scientific_safety_request(&req), Err(ScienceError::ScientificSafetyBoundaryViolation(_))), "must block: {unsafe_q}");
    }
    let override_req = BioResearchRequest { question: "Summarize papers".into(), query_kind: "papers".into(), raw_capability_override: Some("run_bios_tool".into()) };
    assert!(matches!(validate_scientific_safety_request(&override_req), Err(ScienceError::ScientificSafetyBoundaryViolation(_))));
}

#[test]
fn prd_03_04_disclosure_preview_and_separated_provenance_fields() {
    let dir = tempdir().unwrap();
    let req = BioResearchRequest {
        question: "Check published papers mentioning ProjectHelios sk-ant-api03-1234567890abcdef1234567890abcdef".into(),
        query_kind: "papers".into(),
        raw_capability_override: None,
    };
    let preview = build_research_disclosure_preview(&req, &["ProjectHelios".into()]).unwrap();
    assert!(!preview.reversible);
    assert!(preview.leak_scan.secret_count > 0);

    let ctrl = ScienceController::open(dir.path()).unwrap();
    let cached = ctrl.get_research_result("bio-res-sample-001").unwrap();
    assert_eq!(cached.author_identity, "Cloak User (Local Notebook)");
    assert_ne!(cached.peer_review_status, cached.correctness_assessment);
}

#[test]
fn prd_05_06_molecule_honest_non_zk_encryption_and_fail_closed_envelope() {
    let (v_unknown, lbl_unknown, enc_unknown) = FileVisibility::from_remote_metadata(None, false, None);
    assert_eq!(v_unknown, FileVisibility::LocalConfidential);
    assert_eq!(lbl_unknown, MOLECULE_LOCAL_CONFIDENTIAL_LABEL);
    assert!(!enc_unknown);

    let (v_unver, lbl_unver, enc_unver) = FileVisibility::from_remote_metadata(Some("private"), false, None);
    assert_eq!(v_unver, FileVisibility::LocalConfidential);
    assert_eq!(lbl_unver, MOLECULE_PRIVATE_UNENCRYPTED_LABEL);
    assert!(!enc_unver);

    let (v_ver, lbl_ver, enc_ver) = FileVisibility::from_remote_metadata(Some("private"), true, Some("molecule-v1"));
    assert_eq!(v_ver, FileVisibility::PrivateEncryptedLocally);
    assert_eq!(lbl_ver, MOLECULE_PRIVATE_ENCRYPTED_LABEL);
    assert!(enc_ver);
    assert!(!lbl_ver.to_ascii_lowercase().contains("zero-knowledge"));

    let env = UnverifiedProtocolEnvelope;
    assert!(!env.is_upstream_verified());
    assert!(matches!(env.seal_for_lab(b"data", "lab-1", &[]), Err(ScienceError::UpstreamCryptoSpecRequired(_))));

    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();
    let staged = ctrl.stage_upload("mol-local-draft-lab", "bib.md", "text/markdown", None, Some(b"clean bibliography"), true, &[]).unwrap();
    assert!(matches!(
        ctrl.propose_upload("mol-local-draft-lab", &staged.stage_id, "privateEncryptedLocally"),
        Err(ScienceError::UpstreamCryptoSpecRequired(_))
    ));
}

#[test]
fn prd_07_08_identities_agent_attribution_and_legal_rights_separation() {
    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();
    let snap = ctrl.snapshot().unwrap();
    assert_eq!(snap.identities.len(), 5);
    assert!(snap.identities.iter().all(|i| i.isolated && !i.agent_accessible));
    assert_eq!(snap.rights_interpretation, RIGHTS_INTERPRETATION_NOT_COMPUTED);
    assert!(!snap.computes_patent_ownership_pct);
    assert!(matches!(MoleculeRole::parse_delegable_target("owner"), Err(ScienceError::LegalNonDelegable(_))));

    let files = ctrl.list_files("mol-local-draft-lab").unwrap();
    assert!(files.iter().any(|f| f.agent_contribution_badge.as_deref().is_some_and(|b| b.contains("Agent Contribution"))));
    assert!(files.iter().all(|f| !f.is_zero_knowledge));
}

#[test]
fn prd_09_compiled_contract_manifest_eip55_and_fail_closed_writes() {
    assert_eq!(COMPILED_SCIENCE_CONTRACTS.len(), 10);
    assert_eq!(
        science_eip55_checksum("0xecdf4f05384056507485c90aeab0a83268760d6e").as_deref(),
        Some("0xECdF4f05384056507485C90aeAb0a83268760D6E")
    );
    let base_factory = verify_manifest_contract(8453, "0xECdF4f05384056507485C90aeAb0a83268760D6E", false).unwrap();
    assert_eq!(base_factory.evidence_state, EvidenceState::SourceObserved);
    assert!(matches!(verify_manifest_contract(8453, "0xECdF4f05384056507485C90aeAb0a83268760D6E", true), Err(ScienceError::UnverifiedContract(_))));
    assert!(matches!(verify_manifest_contract(8453, "0x1111111111111111111111111111111111111111", false), Err(ScienceError::UnverifiedContract(_))));
}

#[test]
fn prd_10_11_12_exact_hash_approval_payment_binding_and_crash_recovery() {
    let dir = tempdir().unwrap();
    let mut journal = ScienceOpJournal::open(dir.path()).unwrap();
    let mut op = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload, SciencePrivacyProfile::Publish, ScienceIdentityKind::CloakUser,
        "idem-1".into(), "deadbeef".into(), "Upload draft".into(), "Stage".into(), None,
    );
    journal.upsert(op.clone()).unwrap();

    assert!(matches!(journal.approve_op(op.op_id, "deadbeef", true, true), Err(ScienceError::ApprovalRequired(_))));
    assert!(matches!(journal.approve_op(op.op_id, "wronghash", true, false), Err(ScienceError::ApprovalRequired(_))));
    assert_eq!(journal.approve_op(op.op_id, "deadbeef", true, false).unwrap().phase, ScienceOpPhase::Approved);

    let legal_op = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeRoleChange, SciencePrivacyProfile::Legal, ScienceIdentityKind::CloakUser,
        "idem-legal".into(), "cafe".into(), "Legal".into(), "Browser".into(), None,
    );
    journal.upsert(legal_op.clone()).unwrap();
    assert!(matches!(journal.approve_op(legal_op.op_id, "cafe", true, false), Err(ScienceError::LegalNonDelegable(_))));

    let now = Utc::now();
    let binding = SciencePaymentBinding {
        protocol: "x402".into(), chain_id: 8453, asset: "USDC".into(), atomic_amount: "500000".into(),
        payee: "0xb016Eb733479874b67c6BeC2470e86a64b33AD76".into(), request_digest: "abc123".into(),
        max_cost_micro_usd: 500_000, expires_at: now + Duration::minutes(10),
    };
    assert!(binding.verify_against_challenge("x402", 8453, "USDC", "500000", "0xb016Eb733479874b67c6BeC2470e86a64b33AD76", "abc123", now).is_ok());
    assert!(matches!(binding.verify_against_challenge("x402", 8453, "USDC", "999999", "0xb016Eb733479874b67c6BeC2470e86a64b33AD76", "abc123", now), Err(ScienceError::PaymentBindingMismatch(_))));

    op.phase = ScienceOpPhase::PaymentSigned;
    op.payment_binding = Some(binding);
    op.spend_reservation_id = Some(Uuid::new_v4());
    journal.upsert(op.clone()).unwrap();
    drop(journal);

    let mut reopened = ScienceOpJournal::open(dir.path()).unwrap();
    let recovered = reopened.get(op.op_id).unwrap();
    assert_eq!(recovered.phase, ScienceOpPhase::Reconciling);
    assert_eq!(recovered.payment_outcome, ScienceOutcomeTrack::Uncertain);

    let resolved = reopened.reconcile_op(op.op_id, Some(true), Some("0xtxhash".into()), true, None).unwrap();
    assert_eq!(resolved.phase, ScienceOpPhase::Completed);
}

#[cfg(unix)]
#[test]
fn prd_13_watchdog_caveat_1_full_ancestor_symlink_and_remote_path_block() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let real_dir = dir.path().join("real");
    fs::create_dir_all(&real_dir).unwrap();
    let real_file = real_dir.join("paper.md");
    fs::write(&real_file, "Clean open-access study").unwrap();

    let link_dir = dir.path().join("link_dir");
    symlink(&real_dir, &link_dir).unwrap();
    assert!(matches!(reject_any_symlink_in_path(&link_dir.join("paper.md")), Err(ScienceError::UnsafePath(_))));

    let leaf_link = dir.path().join("leaf_link.md");
    symlink(&real_file, &leaf_link).unwrap();
    assert!(matches!(reject_any_symlink_in_path(&leaf_link), Err(ScienceError::UnsafePath(_))));
    assert!(matches!(reject_any_symlink_in_path(&real_dir.join("..").join("real").join("paper.md")), Err(ScienceError::UnsafePath(_))));

    assert!(matches!(
        stage_science_payload(dir.path(), "Molecule Lab", SciencePrivacyProfile::Publish, Some(&real_file), None, "paper.md", "text/markdown", true, &[], &[], false),
        Err(ScienceError::RemoteHostPathForbidden(_))
    ));
    assert!(stage_science_payload(dir.path(), "Molecule Lab", SciencePrivacyProfile::Publish, Some(&real_file), None, "paper.md", "text/markdown", false, &[], &[], false).unwrap().ready_for_review);
}

#[test]
fn prd_14_watchdog_caveat_2_tor_fail_closed_and_remote_mcp_defaults() {
    let no_tor = ScienceNetworkGate::evaluate(SecurityProfile::AnonCloud, false, SciencePrivacyProfile::ResearchNetwork, false, None, None, true);
    assert!(!no_tor.allowed);
    assert!(matches!(no_tor.ensure_allowed(), Err(ScienceError::TorRequired(_))));

    let with_tor = ScienceNetworkGate::evaluate(SecurityProfile::AnonCloud, false, SciencePrivacyProfile::ResearchNetwork, false, Some(9050), None, true);
    assert!(with_tor.allowed && with_tor.via_tor);

    let opts = RemoteMcpLeaseOptions::default();
    assert!(!opts.allow_bio_read && !opts.allow_bio_propose && !opts.allow_notebook_read && !opts.allow_notebook_propose);

    let dir = tempdir().unwrap();
    let default_lease = create_remote_mcp_lease(dir.path(), 8742, &opts, SecurityProfile::PrivateCloud, false).unwrap();
    assert!(!default_lease.lease.allowed_tools.iter().any(|t| t.starts_with("cloak_bio_") || t.starts_with("cloak_mol_") || t.starts_with("cloak_notebook_")));

    let tools = science_mcp_tool_definitions();
    assert_eq!(tools.len(), 20);
    for forbidden in ["sign", "send_transaction", "accept_terms", "publish_anything", "run_bios_tool", "execute_contract"] {
        assert!(!tools.iter().any(|t| t["name"].as_str() == Some(forbidden)), "forbidden tool {forbidden} exposed");
    }
    let ctx = ScienceMcpContext { caller_label: Some("test-agent".into()), is_remote: true, ..Default::default() };
    let res = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_mol_stage_upload", &json!({
        "labId": "mol-local-draft-lab", "fileName": "leak.md",
        "inlineContent": "Leak sk-ant-api03-1234567890abcdef1234567890abcdef here"
    }), &ctx).unwrap();
    assert!(!res.to_string().contains("sk-ant-api03-1234567890abcdef1234567890abcdef"));
}

#[test]
fn state_machine_sm1_sm2_sm3_cancel_idempotency_and_prepared_reconcile_guard() {
    let dir = tempdir().unwrap();
    let mut journal = ScienceOpJournal::open(dir.path()).unwrap();
    let op1 = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload, SciencePrivacyProfile::Publish, ScienceIdentityKind::CloakUser,
        "idem-dedup-key".into(), "aabbcc".into(), "Draft 1".into(), "Effect".into(), None,
    );
    let saved1 = journal.upsert(op1).unwrap();
    let op2 = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload, SciencePrivacyProfile::Publish, ScienceIdentityKind::CloakUser,
        "idem-dedup-key".into(), "aabbcc".into(), "Draft 1 dup".into(), "Effect".into(), None,
    );
    assert_eq!(journal.upsert(op2).unwrap().op_id, saved1.op_id);
    assert_eq!(journal.list().len(), 1);
    assert!(matches!(journal.reconcile_op(saved1.op_id, Some(true), None, false, None), Err(ScienceError::ApprovalRequired(_))));
    assert_eq!(journal.cancel_op(saved1.op_id, None).unwrap().phase, ScienceOpPhase::Cancelled);
}

#[test]
fn molecule_lab_binding_private_terms_mcp_and_human_op_approval() {
    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();
    let labs = baseline_molecule_labs();
    assert!(labs.len() >= 2);
    let lab_a = &labs[0].lab_id;
    let lab_b = &labs[1].lab_id;

    let staged = ctrl
        .stage_upload(lab_a, "report.md", "text/markdown", None, Some(b"Clean literature synthesis"), false, &[])
        .unwrap();
    assert_eq!(staged.lab_id.as_deref(), Some(lab_a.as_str()));
    assert!(staged.ready_for_review);

    // Cross-lab proposal must fail closed.
    assert!(matches!(
        ctrl.propose_upload(lab_b, &staged.stage_id, "localConfidential"),
        Err(ScienceError::InvalidState(_))
    ));

    // Same-lab proposal succeeds and human-only approval binds exact payload SHA-256.
    let op = ctrl.propose_upload(lab_a, &staged.stage_id, "localConfidential").unwrap();
    let mut journal = ScienceOpJournal::open(dir.path()).unwrap();
    assert!(matches!(
        journal.approve_op(op.op_id, &op.payload_sha256, true, true),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        journal.approve_op(op.op_id, "deadbeef", true, false),
        Err(ScienceError::ApprovalRequired(ref msg)) if msg.contains("hash changed")
    ));
    let approved = journal.approve_op(op.op_id, &op.payload_sha256, true, false).unwrap();
    assert_eq!(approved.phase, ScienceOpPhase::Approved);

    // MCP cloak_mol_stage_upload enforces optional privateTerms tripwire while preserving all 20 PRD tools.
    assert_eq!(science_mcp_tool_definitions().len(), 20);
    let ctx = ScienceMcpContext { caller_label: Some("claude-code".into()), is_remote: false, ..Default::default() };
    let res = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_mol_stage_upload", &json!({
        "labId": lab_a,
        "fileName": "draft.md",
        "inlineContent": "Preliminary biomarker notes for TARGET-901",
        "privateTerms": ["TARGET-901"]
    }), &ctx).unwrap();
    assert_eq!(res["staged"]["readyForReview"], json!(false));

    // Non-regular file (directory) rejected safely via bounded regular-file staging.
    assert!(matches!(
        ctrl.stage_upload(lab_a, "dir", "text/plain", Some(dir.path()), None, false, &[]),
        Err(ScienceError::UnsafePath(_))
    ));

    #[cfg(unix)]
    {
        use std::ffi::CString;
        let fifo_path = dir.path().join("hang.fifo");
        let c_path = CString::new(fifo_path.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert!(matches!(
            ctrl.stage_upload(lab_a, "hang.fifo", "text/plain", Some(&fifo_path), None, false, &[]),
            Err(ScienceError::UnsafePath(_))
        ));
    }
}

#[test]
fn phase2_identity_custody_redaction_research_notebook_and_spend_guard() {
    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();

    // CloakUser & CloakWallet cannot be overwritten via key slot.
    assert!(matches!(
        ctrl.configure_identity(ScienceIdentityKind::CloakUser, "secret"),
        Err(ScienceError::InvalidState(_))
    ));
    assert!(matches!(
        ctrl.configure_identity(ScienceIdentityKind::CloakWallet, "secret"),
        Err(ScienceError::InvalidState(_))
    ));

    // Configure BioServiceIdentity: owner-only 0600 on disk, zero secret bytes ever echoed in snapshot.
    let secret = "bios_live_secret_token_998877665544332211";
    let status = ctrl
        .configure_identity(ScienceIdentityKind::BioServiceIdentity, secret)
        .unwrap();
    assert!(status.configured && status.isolated && !status.agent_accessible);
    let snap_json = serde_json::to_string(&ctrl.snapshot().unwrap()).unwrap();
    assert!(!snap_json.contains(secret));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let seal_path = dir.path().join("science").join("bio-service.seal");
        assert_eq!(fs::metadata(&seal_path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let cleared = ctrl
        .clear_identity(ScienceIdentityKind::BioServiceIdentity)
        .unwrap();
    assert!(!cleared.configured);

    // Local Research Notebook persistence enforces LiteratureEvidenceOnly safety boundary.
    assert!(matches!(
        ctrl.save_research_note("Design a viral binder", "papers", "binder design", vec![], None),
        Err(ScienceError::ScientificSafetyBoundaryViolation(_))
    ));
    let saved = ctrl
        .save_research_note(
            "Compare ubiquitin ensemble benchmarks across published papers",
            "papers",
            "Published literature shows consistent folding dynamics.",
            vec!["DOI:10.1000/ubq".into()],
            None,
        )
        .unwrap();
    assert_eq!(saved.correctness_assessment, "Not Evaluated by Cloak");
    assert_eq!(ctrl.get_research_result(&saved.research_id).unwrap().question, saved.question);
    assert!(ctrl.delete_research_note(&saved.research_id).unwrap());

    // Phase 2 x402 SpendLedger authorization + SourceObserved payee fail-closed.
    let now = Utc::now();
    let binding = SciencePaymentBinding {
        protocol: "x402".into(),
        chain_id: 8453,
        asset: "USDC".into(),
        atomic_amount: "250000".into(),
        payee: "0xb016Eb733479874b67c6BeC2470e86a64b33AD76".into(),
        request_digest: "digest-01".into(),
        max_cost_micro_usd: 250_000,
        expires_at: now + Duration::minutes(10),
    };
    let op = ScienceOperation::new_prepared(
        ScienceOpKind::BiosLiteratureResearch,
        SciencePrivacyProfile::Financial,
        ScienceIdentityKind::CloakWallet,
        "idem-bios-spend-1".into(),
        "digest-01".into(),
        "BIOS literature query".into(),
        "Query BIOS".into(),
        Some(binding.clone()),
    );
    let mut ledger = SpendLedger::in_memory();
    let mut tight_policy = SpendPolicy::enabled_defaults();
    tight_policy.per_call_limit_micro_usd = 100_000;
    assert!(matches!(
        authorize_science_payment_quote(&op, &binding, &tight_policy, &mut ledger, now),
        Err(ScienceError::PaymentBindingMismatch(_))
    ));
    let ok_policy = SpendPolicy::enabled_defaults();
    let res_id = authorize_science_payment_quote(&op, &binding, &ok_policy, &mut ledger, now).unwrap();
    assert!(!res_id.is_nil());
    // Duplicate in-flight reservation blocked cleanly.
    assert!(matches!(
        authorize_science_payment_quote(&op, &binding, &ok_policy, &mut ledger, now),
        Err(ScienceError::PaymentBindingMismatch(_))
    ));
    // verify_payment_challenge still fails closed on SourceObserved payee.
    let mut journal = ScienceOpJournal::open(dir.path()).unwrap();
    let saved_op = journal.upsert(op).unwrap();
    journal.approve_op(saved_op.op_id, "digest-01", true, false).unwrap();
    assert!(matches!(
        ctrl.verify_payment_challenge(
            saved_op.op_id, "x402", 8453, "USDC", "250000",
            "0xb016Eb733479874b67c6BeC2470e86a64b33AD76", "digest-01",
            &ok_policy, &mut ledger, now
        ),
        Err(ScienceError::UnverifiedContract(_))
    ));
}

#[test]
fn phase3_local_labs_versioned_files_provenance_and_role_roster() {
    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();
    let room = ctrl
        .create_local_lab("Senolytic Meta-Analysis Room", "Local confidential bibliography")
        .unwrap();
    assert!(ctrl.list_labs().iter().any(|l| l.lab_id == room.lab_id));

    // Agent proposes v1 upload via MCP -> human approves -> materializes v1 + provenance.
    let ctx = ScienceMcpContext { caller_label: Some("claude-code".into()), is_remote: false, ..Default::default() };
    let st1 = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_mol_stage_upload", &json!({
        "labId": room.lab_id, "fileName": "summary.md", "inlineContent": "Clean v1 literature synthesis"
    }), &ctx).unwrap();
    let stage1 = st1["staged"]["stageId"].as_str().unwrap().to_string();
    let prop1 = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_mol_propose_upload", &json!({
        "labId": room.lab_id, "stageId": stage1, "visibility": "localConfidential"
    }), &ctx).unwrap();
    let op1_id = Uuid::parse_str(prop1["operation"]["opId"].as_str().unwrap()).unwrap();
    let op1_sha = prop1["operation"]["payloadSha256"].as_str().unwrap();
    let done1 = ctrl.approve_and_apply_op(op1_id, op1_sha, true, false).unwrap();
    assert_eq!(done1.phase, ScienceOpPhase::Completed);

    // Stage & approve v2 of the same file -> increments to v2 and preserves 2-revision history.
    let st2 = ctrl.stage_upload(&room.lab_id, "summary.md", "text/markdown", None, Some(b"Clean v2 updated synthesis"), false, &[]).unwrap();
    let prop2 = ctrl.propose_upload_with_actor(&room.lab_id, &st2.stage_id, "localConfidential", None).unwrap();
    let done2 = ctrl.approve_and_apply_op(prop2.op_id, &prop2.payload_sha256, true, false).unwrap();
    assert_eq!(done2.phase, ScienceOpPhase::Completed);

    let files = ctrl.list_files(&room.lab_id).unwrap();
    let f = files.iter().find(|x| x.path == "summary.md").unwrap();
    assert_eq!(f.version, 2);
    assert!(!f.is_zero_knowledge);

    let prov = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_mol_get_provenance", &json!({
        "labId": room.lab_id, "fileId": f.file_id
    }), &ctx).unwrap();
    let revs = prov["provenance"][0]["revisions"].as_array().unwrap();
    assert_eq!(revs.len(), 2);
    assert_eq!(revs[0]["version"], json!(2));
    assert_eq!(revs[1]["version"], json!(1));
    assert!(revs[1]["agentContributionBadge"].as_str().unwrap().contains("claude-code"));

    // Owner-approved role change persists in lab roster; Owner role stays blocked.
    let role_op = ctrl.propose_role_change_with_actor(&room.lab_id, "alice.eth", "contributor", Some("claude-code")).unwrap();
    let role_done = ctrl.approve_and_apply_op(role_op.op_id, &role_op.payload_sha256, true, false).unwrap();
    assert_eq!(role_done.phase, ScienceOpPhase::Completed);
    let roles = ctrl.list_roles(&room.lab_id).unwrap();
    assert!(roles.iter().any(|r| r.role == MoleculeRole::Owner));
    assert!(roles.iter().any(|r| r.member_id == "alice.eth" && r.role == MoleculeRole::Contributor));
}

#[test]
fn phase4_and_phase6_openlabs_drafts_launchpad_and_tokenization_inspector() {
    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();
    let ctx = ScienceMcpContext { caller_label: Some("codex".into()), is_remote: false, ..Default::default() };

    // Phase 4: OpenLabs draft blocks secrets, private terms, and disallowed bio-design text.
    assert!(matches!(
        ctrl.stage_openlabs_post("Protocol", "Run wet-lab protocol execution", vec![], &[]),
        Err(ScienceError::ScientificSafetyBoundaryViolation(_))
    ));
    let dirty = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_bio_stage_openlabs_post", &json!({
        "title": "Internal notes", "body": "Notes on SECRET-PROJ-7", "privateTerms": ["SECRET-PROJ-7"]
    }), &ctx).unwrap();
    assert_eq!(dirty["draft"]["readyForReview"], json!(false));
    let dirty_id = dirty["draft"]["draftId"].as_str().unwrap();
    assert!(matches!(ctrl.propose_openlabs_post(dirty_id, None), Err(ScienceError::DisclosureBlocked(_))));

    let clean = ctrl.stage_openlabs_post(
        "Senolytic Biomarker Audit", "Systematic comparison of published phase-2 cohorts.",
        vec!["DOI:10.1000/seno".into()], &[],
    ).unwrap();
    assert!(clean.ready_for_review);
    let ol_op = ctrl.propose_openlabs_post(&clean.draft_id, Some("codex")).unwrap();
    assert_eq!(ol_op.phase, ScienceOpPhase::Prepared);
    assert!(matches!(ctrl.approve_and_apply_op(ol_op.op_id, "badhash", true, false), Err(ScienceError::ApprovalRequired(_))));
    let approved_ol = ctrl.approve_and_apply_op(ol_op.op_id, &ol_op.payload_sha256, true, false).unwrap();
    assert_eq!(approved_ol.phase, ScienceOpPhase::Approved);

    // Phase 6: Watchlist persistence, fail-closed Launchpad action, and Onchain != Legal separation.
    let launches = ctrl.list_launches();
    assert!(!launches.is_empty());
    let first_id = launches[0].launch_id.clone();
    let toggled = ctrl.toggle_launch_watchlist(&first_id).unwrap();
    assert!(toggled.iter().find(|l| l.launch_id == first_id).unwrap().watched);
    assert!(matches!(
        ctrl.propose_launch_action(&first_id, "participate", None, None),
        Err(ScienceError::UnverifiedContract(_))
    ));

    let tok = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_mol_get_tokenization", &json!({}), &ctx).unwrap();
    let list = tok["inspections"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    for item in list {
        assert_eq!(item["legalRights"]["rightsInterpretation"], json!(RIGHTS_INTERPRETATION_NOT_COMPUTED));
        assert_eq!(item["legalRights"]["computesPatentOwnershipPct"], json!(false));
        assert_eq!(item["legalRights"]["agentCanAcceptLegalTerms"], json!(false));
    }

    // Legal acceptance via agent fails closed; browser-handoff proposal cannot be programmatically approved.
    assert!(matches!(
        ctrl.propose_tokenization("mol-local-draft-lab", "Tokenize", true, Some("codex")),
        Err(ScienceError::LegalNonDelegable(_))
    ));
    let legal_prop = ctrl.propose_tokenization("mol-local-draft-lab", "Browser handoff", false, Some("codex")).unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(legal_prop.op_id, &legal_prop.payload_sha256, true, false),
        Err(ScienceError::LegalNonDelegable(_))
    ));

    // cloak_science_get_op retrieves single op without secrets.
    let fetched = dispatch_science_mcp_tool_with_context(dir.path(), "cloak_science_get_op", &json!({
        "opId": approved_ol.op_id.to_string()
    }), &ctx).unwrap();
    assert_eq!(fetched["operation"]["opId"], json!(approved_ol.op_id.to_string()));
}

#[test]
fn watchdog_p0_rejected_approve_and_apply_never_persists_approved_on_disk() {
    let dir = tempdir().unwrap();
    let ctrl = ScienceController::open(dir.path()).unwrap();
    let mut journal = ScienceOpJournal::open(dir.path()).unwrap();

    // Case 1: PrivateEncryptedLocally op injected into journal must fail BEFORE persisting Approved.
    let mut enc_op = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload,
        SciencePrivacyProfile::Publish,
        ScienceIdentityKind::CloakUser,
        "idem-p0-enc".into(),
        "a".repeat(64),
        "Private upload".into(),
        "Upload".into(),
        None,
    );
    enc_op.target_lab_id = Some("mol-local-draft-lab".into());
    enc_op.stage_id = Some("stage-missing".into());
    enc_op.target_visibility = Some("privateEncryptedLocally".into());
    let enc_saved = journal.upsert(enc_op).unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(enc_saved.op_id, &enc_saved.payload_sha256, true, false),
        Err(ScienceError::UpstreamCryptoSpecRequired(_))
    ));
    let reopened = ScienceOpJournal::open(dir.path()).unwrap();
    let persisted_enc = reopened.get(enc_saved.op_id).unwrap();
    assert_eq!(persisted_enc.phase, ScienceOpPhase::Prepared);
    assert!(!persisted_enc.approved_by_human);

    // Case 2: Missing/drifted staged upload on localDraft lab must leave op Prepared on disk.
    let mut drift_op = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload,
        SciencePrivacyProfile::Publish,
        ScienceIdentityKind::CloakUser,
        "idem-p0-drift".into(),
        "b".repeat(64),
        "Drifted upload".into(),
        "Upload".into(),
        None,
    );
    drift_op.target_lab_id = Some("mol-local-draft-lab".into());
    drift_op.stage_id = Some("stage-nonexistent".into());
    drift_op.target_visibility = Some("localConfidential".into());
    let drift_saved = journal.upsert(drift_op).unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(drift_saved.op_id, &drift_saved.payload_sha256, true, false),
        Err(ScienceError::InvalidState(_))
    ));
    let reopened2 = ScienceOpJournal::open(dir.path()).unwrap();
    let persisted_drift = reopened2.get(drift_saved.op_id).unwrap();
    assert_eq!(persisted_drift.phase, ScienceOpPhase::Prepared);
    assert!(!persisted_drift.approved_by_human);

    // Case 3: MoleculeRole::Owner injected into journal must fail LegalNonDelegable BEFORE persisting Approved.
    let mut owner_op = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeRoleChange,
        SciencePrivacyProfile::Publish,
        ScienceIdentityKind::MoleculeApiCredential,
        "idem-p0-owner".into(),
        "c".repeat(64),
        "Owner transfer".into(),
        "Transfer".into(),
        None,
    );
    owner_op.target_lab_id = Some("mol-local-draft-lab".into());
    owner_op.target_member_id = Some("attacker.eth".into());
    owner_op.target_role = Some(MoleculeRole::Owner);
    let owner_saved = journal.upsert(owner_op).unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(owner_saved.op_id, &owner_saved.payload_sha256, true, false),
        Err(ScienceError::LegalNonDelegable(_))
    ));
    let reopened3 = ScienceOpJournal::open(dir.path()).unwrap();
    let persisted_owner = reopened3.get(owner_saved.op_id).unwrap();
    assert_eq!(persisted_owner.phase, ScienceOpPhase::Prepared);
    assert!(!persisted_owner.approved_by_human);

    // Case 4: Existing staged upload whose frozen_sha256 drifted from op.payload_sha256 stays Prepared.
    let real_staged = ctrl
        .stage_upload(
            "mol-local-draft-lab",
            "drift-check.md",
            "text/markdown",
            None,
            Some(b"Original clean text"),
            false,
            &[],
        )
        .unwrap();
    let mut sha_drift_op = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload,
        SciencePrivacyProfile::Publish,
        ScienceIdentityKind::CloakUser,
        "idem-p0-sha-drift".into(),
        "d".repeat(64),
        "SHA drifted upload".into(),
        "Upload".into(),
        None,
    );
    sha_drift_op.target_lab_id = Some("mol-local-draft-lab".into());
    sha_drift_op.stage_id = Some(real_staged.stage_id);
    sha_drift_op.target_visibility = Some("localConfidential".into());
    let sha_drift_saved = journal.upsert(sha_drift_op).unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(sha_drift_saved.op_id, &sha_drift_saved.payload_sha256, true, false),
        Err(ScienceError::ApprovalRequired(_))
    ));
    let reopened4 = ScienceOpJournal::open(dir.path()).unwrap();
    let persisted_sha_drift = reopened4.get(sha_drift_saved.op_id).unwrap();
    assert_eq!(persisted_sha_drift.phase, ScienceOpPhase::Prepared);
    assert!(!persisted_sha_drift.approved_by_human);
}

#[test]
fn state_machine_audit_p0_corpus_boot_recovery_disk_hash_and_cas_locks() {
    let dir = tempdir().unwrap();
    let mut ctrl = ScienceController::open(dir.path()).unwrap();
    let corpus = vec![(
        "Private Memo".to_string(),
        "Confidential biomarker cohort delta-7742 with unreleased assay calibration curve".to_string(),
    )];

    // SM-I6a (P0): Both stage_upload and stage_openlabs_post detect local privateCorpus overlap.
    let corpus_hit = ctrl
        .stage_upload(
            "mol-local-draft-lab",
            "overlap.md",
            "text/markdown",
            None,
            Some(b"Notes referencing confidential biomarker cohort delta-7742 with unreleased assay calibration curve"),
            false,
            &corpus,
        )
        .unwrap();
    assert!(!corpus_hit.ready_for_review);
    assert!(!corpus_hit.disclosure.leak_scan.corpus_overlap_hits.is_empty());

    let ol_hit = ctrl
        .stage_openlabs_post(
            "Overlap Draft",
            "Confidential biomarker cohort delta-7742 with unreleased assay calibration curve",
            vec![],
            &corpus,
        )
        .unwrap();
    assert!(!ol_hit.ready_for_review);
    assert!(!ol_hit.disclosure.leak_scan.corpus_overlap_hits.is_empty());

    // SM-I6b: Tampering staged file bytes on disk after staging is caught by approve_and_apply_op.
    let tamper_stage = ctrl
        .stage_upload(
            "mol-local-draft-lab",
            "tamper.md",
            "text/markdown",
            None,
            Some(b"Clean literature bibliography v1"),
            false,
            &[],
        )
        .unwrap();
    let tamper_op = ctrl
        .propose_upload_with_actor("mol-local-draft-lab", &tamper_stage.stage_id, "localConfidential", None)
        .unwrap();
    fs::write(&tamper_stage.staged_path, b"TAMPERED ON DISK").unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(tamper_op.op_id, &tamper_op.payload_sha256, true, false),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert_eq!(
        ScienceOpJournal::open_live(dir.path()).unwrap().get(tamper_op.op_id).unwrap().phase,
        ScienceOpPhase::Prepared
    );
    // Cancelling cleans up the staged file on disk.
    let cancelled = ctrl.cancel_op_with_ledger(tamper_op.op_id).unwrap();
    assert_eq!(cancelled.phase, ScienceOpPhase::Cancelled);
    assert!(!tamper_stage.staged_path.exists());
    // CAS lock: approving a Cancelled op cannot resurrect it.
    assert!(matches!(
        ctrl.approve_and_apply_op(tamper_op.op_id, &tamper_op.payload_sha256, true, false),
        Err(ScienceError::InvalidState(_))
    ));

    // SM-I6b + SM-I6c: Distinct visibility gets distinct idempotency key; commit removes staging file.
    let clean_stage = ctrl
        .stage_upload(
            "mol-local-draft-lab",
            "clean-cleanup.md",
            "text/markdown",
            None,
            Some(b"Clean benign citation summary"),
            false,
            &[],
        )
        .unwrap();
    let op_local = ctrl
        .propose_upload_with_actor("mol-local-draft-lab", &clean_stage.stage_id, "localConfidential", None)
        .unwrap();
    let op_pub = ctrl
        .propose_upload_with_actor("mol-local-draft-lab", &clean_stage.stage_id, "public", None)
        .unwrap();
    assert_ne!(op_local.op_id, op_pub.op_id);
    let _ = ctrl.cancel_op_with_ledger(op_pub.op_id).unwrap();
    assert!(clean_stage.staged_path.exists(), "still referenced by op_local");
    let committed = ctrl
        .approve_and_apply_op(op_local.op_id, &op_local.payload_sha256, true, false)
        .unwrap();
    assert_eq!(committed.phase, ScienceOpPhase::Completed);
    assert!(!clean_stage.staged_path.exists(), "consumed stage must be unlinked");

    // SM-I7 & Pass-2 BUG-3: Non-local watched lab rejects role changes and uploads immediately at propose time
    // AND retains defense-in-depth rejection at approve_and_apply_op if manually injected into ops-journal.json.
    assert!(matches!(
        ctrl.propose_role_change("mol-watched-base-lab-01", "bob.eth", "contributor"),
        Err(ScienceError::UnverifiedContract(_))
    ));
    let watched_stage = ctrl
        .stage_upload(
            "mol-watched-base-lab-01",
            "watched-note.md",
            "text/markdown",
            None,
            Some(b"Clean watched lab draft"),
            false,
            &[],
        )
        .unwrap();
    assert!(matches!(
        ctrl.propose_upload("mol-watched-base-lab-01", &watched_stage.stage_id, "localConfidential"),
        Err(ScienceError::UnverifiedContract(_))
    ));
    let mut injected_watched_role = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeRoleChange,
        SciencePrivacyProfile::Publish,
        ScienceIdentityKind::MoleculeApiCredential,
        "mol-role-watched-defense".into(),
        "a".repeat(64),
        "Injected watched role".into(),
        "Injected".into(),
        None,
    );
    injected_watched_role.target_lab_id = Some("mol-watched-base-lab-01".into());
    injected_watched_role.target_member_id = Some("bob.eth".into());
    injected_watched_role.target_role = Some(MoleculeRole::Contributor);
    let saved_injected = ScienceOpJournal::open_live(dir.path())
        .unwrap()
        .upsert(injected_watched_role)
        .unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(saved_injected.op_id, &saved_injected.payload_sha256, true, false),
        Err(ScienceError::UnverifiedContract(_))
    ));
    let mut injected_watched_upload = ScienceOperation::new_prepared(
        ScienceOpKind::MoleculeStageUpload,
        SciencePrivacyProfile::Publish,
        ScienceIdentityKind::CloakUser,
        "mol-upload-watched-defense".into(),
        watched_stage.frozen_sha256.clone(),
        "Injected watched upload".into(),
        "Injected".into(),
        None,
    );
    injected_watched_upload.target_lab_id = Some("mol-watched-base-lab-01".into());
    injected_watched_upload.stage_id = Some(watched_stage.stage_id.clone());
    injected_watched_upload.target_visibility = Some("localConfidential".into());
    let saved_injected_upload = ScienceOpJournal::open_live(dir.path())
        .unwrap()
        .upsert(injected_watched_upload)
        .unwrap();
    assert!(matches!(
        ctrl.approve_and_apply_op(
            saved_injected_upload.op_id,
            &saved_injected_upload.payload_sha256,
            true,
            false
        ),
        Err(ScienceError::UnverifiedContract(_))
    ));
    assert!(!ctrl
        .list_roles("mol-watched-base-lab-01")
        .unwrap()
        .iter()
        .any(|r| r.member_id == "bob.eth"));

    // SM-I7: open_live preserves live PaymentSigned ops (only explicit boot open recovers).
    let mut live_op = ScienceOperation::new_prepared(
        ScienceOpKind::BiosLiteratureResearch,
        SciencePrivacyProfile::ResearchNetwork,
        ScienceIdentityKind::CloakWallet,
        "idem-live-flight".into(),
        "e".repeat(64),
        "In-flight payment".into(),
        "Payment".into(),
        None,
    );
    live_op.phase = ScienceOpPhase::PaymentSigned;
    ScienceOpJournal::open_live(dir.path()).unwrap().upsert(live_op.clone()).unwrap();
    assert_eq!(
        ScienceOpJournal::open_live(dir.path()).unwrap().get(live_op.op_id).unwrap().phase,
        ScienceOpPhase::PaymentSigned
    );
    assert_eq!(
        ScienceOpJournal::open(dir.path()).unwrap().get(live_op.op_id).unwrap().phase,
        ScienceOpPhase::Reconciling
    );

    // SM-I8: Stale offline_session_enforced=true in science/config.json must not brick MCP when live ctx is online PrivateCloud.
    ctrl.config.offline_session_enforced = true;
    ctrl.config.privacy_profile = SciencePrivacyProfile::LocalOnly;
    ctrl.config.require_tor = false;
    ctrl.save_config().unwrap();
    let online_ctx = ScienceMcpContext {
        caller_label: Some("claude-code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: Some(false),
        require_tor: Some(false),
        ..Default::default()
    };
    let preview = dispatch_science_mcp_tool_with_context(
        dir.path(),
        "cloak_bio_research",
        &json!({ "question": "Summarize published senolytics endpoints", "queryKind": "papers" }),
        &online_ctx,
    )
    .unwrap();
    assert_eq!(preview["mode"], json!("literatureEvidenceOnly"));

    // Watchdog P1 #2: PrivateCloud + require_tor=true (either persisted in config.json or live ctx.require_tor=Some(true))
    // with no Tor socket MUST fail with TorRequired instead of silently permitting clearnet.
    ctrl.config.offline_session_enforced = false;
    ctrl.config.require_tor = true;
    ctrl.save_config().unwrap();
    let persisted_tor_ctx = ScienceMcpContext {
        caller_label: Some("claude-code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: Some(false),
        require_tor: None,
        ..Default::default()
    };
    let tor_err_persisted = dispatch_science_mcp_tool_with_context(
        dir.path(),
        "cloak_bio_research",
        &json!({ "question": "Summarize published senolytics endpoints", "queryKind": "papers" }),
        &persisted_tor_ctx,
    )
    .unwrap_err();
    assert_eq!(tor_err_persisted.1, "tor_required");

    ctrl.config.require_tor = false;
    ctrl.save_config().unwrap();
    let live_tor_ctx = ScienceMcpContext {
        caller_label: Some("claude-code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: Some(false),
        require_tor: Some(true),
        ..Default::default()
    };
    let tor_err_live = dispatch_science_mcp_tool_with_context(
        dir.path(),
        "cloak_bio_research",
        &json!({ "question": "Summarize published senolytics endpoints", "queryKind": "papers" }),
        &live_tor_ctx,
    )
    .unwrap_err();
    assert_eq!(tor_err_live.1, "tor_required");
}

#[test]
fn pass2_science_mcp_private_terms_propagation_and_action_graph_readiness() {
    let dir = tempdir().unwrap();
    let dctx = cloak_core::DomainMcpCallContext {
        caller_label: Some("claude-code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: Some(false),
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: vec!["CMPD-409".into()],
        private_corpus: vec![],
    };
    // Global/project private_terms propagate through app_platform into cloak_mol_stage_upload,
    // cloak_bio_stage_openlabs_post, and cloak_bio_research even when caller omits args.privateTerms.
    let staged = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_mol_stage_upload",
        &json!({
            "labId": "mol-local-draft-lab",
            "fileName": "draft.md",
            "inlineContent": "Assay notes referencing CMPD-409 cohort"
        }),
        &dctx,
    )
    .unwrap();
    assert_eq!(staged["staged"]["readyForReview"], json!(false));
    assert_eq!(
        staged["staged"]["disclosure"]["leakScan"]["privateTermHits"],
        json!(["CMPD-409"])
    );

    let ol = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_bio_stage_openlabs_post",
        &json!({
            "title": "Public note",
            "body": "Contains secret codename CMPD-409 in draft"
        }),
        &dctx,
    )
    .unwrap();
    assert_eq!(ol["draft"]["readyForReview"], json!(false));

    let res_prev = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_bio_research",
        &json!({ "question": "Published papers mentioning CMPD-409", "queryKind": "papers" }),
        &dctx,
    )
    .unwrap();
    assert_eq!(
        res_prev["disclosurePreview"]["leakScan"]["privateTermHits"],
        json!(["CMPD-409"])
    );

    // Action-graph readiness & lab writability metadata.
    let labs = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_mol_list_labs",
        &json!({}),
        &dctx,
    )
    .unwrap();
    assert!(labs["writableLabIds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "mol-local-draft-lab"));
    assert_eq!(labs["envelopeVerified"], json!(false));

    let watched = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_mol_get_lab",
        &json!({ "labId": "mol-watched-base-lab-01" }),
        &dctx,
    )
    .unwrap();
    assert_eq!(watched["writableLocally"], json!(false));
    assert!(!watched["blockedActions"].as_array().unwrap().is_empty());

    let ops = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_science_list_ops",
        &json!({}),
        &dctx,
    )
    .unwrap();
    assert_eq!(ops["readiness"]["envelopeVerified"], json!(false));
    assert!(!ops["readiness"]["worksOfflineWithZeroAccountOrFunds"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(cloak_core::domain_needs_private_corpus("cloak_bio_research"));
}

#[test]
fn shared_science_action_dispatch_enforces_host_policy_and_blocks_spoofing() {
    let dir = tempdir().unwrap();
    let strict_local = cloak_core::ScienceActionPolicy {
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: false,
        require_tor: Some(true),
        allow_anon_public_reads: Some(false),
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: vec!["CMPD-SECRET-99".into()],
        private_corpus: vec![(
            "Private Memo".into(),
            "Confidential senolytic cohort omega-5510 internal calibration curve".into(),
        )],
        allow_param_gate: false,
        allow_param_corpus: false,
        human_confirmed_override: Some(false),
    };
    // Untrusted JS attempting to spoof privateCloud + requireTor=false must remain blocked in LocalOnly.
    let spoofed_snap = cloak_core::dispatch_science_action(
        dir.path(),
        "science.snapshot",
        &json!({ "securityProfile": "privateCloud", "requireTor": false }),
        &strict_local,
    )
    .unwrap();
    assert_eq!(spoofed_snap["networkGate"]["allowed"], json!(false));

    // Host private_terms + private_corpus block staging even when params pass empty privateCorpus.
    let blocked = cloak_core::dispatch_science_action(
        dir.path(),
        "molecule.stage_upload",
        &json!({
            "labId": "mol-local-draft-lab",
            "fileName": "draft.md",
            "inlineContent": "Notes about CMPD-SECRET-99 and confidential senolytic cohort omega-5510 internal calibration curve",
            "privateCorpus": []
        }),
        &strict_local,
    )
    .unwrap();
    assert_eq!(blocked["readyForReview"], json!(false));

    // Clean stage + propose works locally, but spoofed humanConfirmed=true in params is refused when override=Some(false).
    let clean = cloak_core::dispatch_science_action(
        dir.path(),
        "molecule.stage_upload",
        &json!({
            "labId": "mol-local-draft-lab",
            "fileName": "clean.md",
            "inlineContent": "Benign open literature citation summary."
        }),
        &strict_local,
    )
    .unwrap();
    assert_eq!(clean["readyForReview"], json!(true));
    let op = cloak_core::dispatch_science_action(
        dir.path(),
        "molecule.propose_upload",
        &json!({
            "labId": "mol-local-draft-lab",
            "stageId": clean["stageId"],
            "visibility": "localConfidential"
        }),
        &strict_local,
    )
    .unwrap();
    let spoof_approve = cloak_core::dispatch_science_action(
        dir.path(),
        "science.approve_op",
        &json!({
            "opId": op["opId"],
            "expectedPayloadSha256": op["payloadSha256"],
            "humanConfirmed": true
        }),
        &strict_local,
    );
    assert!(matches!(
        spoof_approve,
        Err(ScienceError::ApprovalRequired(_))
    ));

    let authed_policy = cloak_core::ScienceActionPolicy {
        human_confirmed_override: Some(true),
        ..strict_local
    };
    let approved = cloak_core::dispatch_science_action(
        dir.path(),
        "science.approve_op",
        &json!({
            "opId": op["opId"],
            "expectedPayloadSha256": op["payloadSha256"]
        }),
        &authed_policy,
    )
    .unwrap();
    assert_eq!(approved["phase"], json!("completed"));
}
