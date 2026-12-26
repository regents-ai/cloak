//! Stage A, B, and C acceptance tests for `cloak-preferences` + Onefold v0.2.1.

use cloak_core::ai_profile::AiProfileCategory;
use cloak_preferences::{
    OmitReason, PreferenceItem, PreferenceScope, PreferenceSource, PreferenceStatus,
    PreferencesDocument, PreferencesError, ResolveRequest, ShareTargetApp, accept_onefold_import,
    apply_remove_plan, apply_share_plan, check_shared_targets, compose_agent_instructions_once,
    inspect_onefold_folder_readonly, parse_cloak_guide_markdown, plan_remove_targets,
    plan_share_to_apps, preview_preferences, resolve_preferences, verify_agent_revision_active,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

#[test]
fn stage_a_and_b_offline_resolution_budget_dedup_revocation_and_single_injection() {
    let mut doc = PreferencesDocument::default();
    let pref_show_first = PreferenceItem::new_approved(
        AiProfileCategory::HowIWork,
        "Show the change first. Use everyday language.",
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::SuggestedFromChat {
            conversation_label: "Editing guidelines".into(),
        },
    )
    .unwrap();
    let pref_pending = PreferenceItem::new_candidate(
        AiProfileCategory::HowIWork,
        "PENDING_NEVER_SEND_TEXT",
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::Manual,
    )
    .unwrap();
    let mut pref_disabled = PreferenceItem::new_approved(
        AiProfileCategory::MyInstructions,
        "DISABLED_NEVER_SEND_TEXT",
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::Manual,
    )
    .unwrap();
    pref_disabled.enabled = false;
    let pref_bio_excluded = PreferenceItem::new_approved(
        AiProfileCategory::AboutMe,
        "PRIVATE_BIO_EXCLUDED_BY_DEFAULT",
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::Manual,
    )
    .unwrap();
    let pref_dup = PreferenceItem::new_approved(
        AiProfileCategory::MyInstructions,
        "Already covered in project AGENTS.md",
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::Manual,
    )
    .unwrap();

    doc.add_or_update_item(pref_show_first.clone());
    doc.add_or_update_item(pref_pending);
    doc.add_or_update_item(pref_disabled);
    doc.add_or_update_item(pref_bio_excluded);
    doc.add_or_update_item(pref_dup);

    // Cloak-only guide parsed in memory via Onefold's strict frontmatter parser (no manifest needed).
    let writing_md = "---\nwhen: \"editing homepage copy or customer announcements\"\ninline: \"Use plain everyday words and show before/after.\"\n---\nKeep sentences short and show the exact wording change first.\n";
    let writing_guide = parse_cloak_guide_markdown(
        "writing",
        "Writing",
        writing_md,
        Path::new("modules/writing.md"),
    )
    .unwrap();
    doc.upsert_guide(writing_guide);

    let trusted_base = "You are Cloak Agent. Allowed tools: read_file, propose_patch only.";

    // 1. Personalization OFF -> approved text appears ZERO times!
    doc.agent_personalization_enabled = false;
    let req_off = ResolveRequest::for_local_agent(Some("writing".into()));
    let res_off = resolve_preferences(&doc, &req_off).unwrap();
    assert!(!res_off.personalization_active);
    assert!(res_off.to_agent_session_payload().is_none());
    let prompt_off = compose_agent_instructions_once(trusted_base, None);
    assert!(!prompt_off.contains("Show the change first"));

    // 2. Personalization ON -> approved text appears EXACTLY ONCE; pending, disabled, bio, and dup appear ZERO times!
    doc.agent_personalization_enabled = true;
    let mut req_on = ResolveRequest::for_local_agent(Some("writing".into()));
    req_on
        .existing_context_blocks
        .push("Project skill note: Already covered in project AGENTS.md".into());
    let res_on = resolve_preferences(&doc, &req_on).unwrap();
    let payload = res_on.to_agent_session_payload().unwrap();
    let prompt_on = compose_agent_instructions_once(trusted_base, Some(&payload));

    assert_eq!(
        prompt_on
            .matches("Show the change first. Use everyday language.")
            .count(),
        1
    );
    assert_eq!(prompt_on.matches("Keep sentences short").count(), 1);
    assert!(!prompt_on.contains("PENDING_NEVER_SEND_TEXT"));
    assert!(!prompt_on.contains("DISABLED_NEVER_SEND_TEXT"));
    assert!(!prompt_on.contains("PRIVATE_BIO_EXCLUDED_BY_DEFAULT"));
    assert!(!prompt_on.contains("<!-- onefold:begin -->"));
    assert!(
        res_on
            .omitted_items
            .iter()
            .any(|o| o.reason == OmitReason::DuplicateOfExistingContext)
    );
    assert!(
        res_on
            .omitted_items
            .iter()
            .any(|o| o.reason == OmitReason::CategoryExcludedByDefault)
    );

    // 3. Budget overflow omits oversized guide AS A WHOLE UNIT (never silent truncation).
    let mut tight_req = ResolveRequest::for_local_agent(Some("writing".into()));
    tight_req.budget_bytes = 60;
    let preview_tight = preview_preferences(&doc, &tight_req).unwrap();
    assert!(
        preview_tight
            .omitted
            .iter()
            .any(|o| o.id == "guide:writing" && o.reason == OmitReason::BudgetExceeded)
    );
    assert!(
        preview_tight
            .eligible
            .iter()
            .all(|e| e.id != "guide:writing")
    );

    // 4. Revocation blocks resume with old session revision, while a fresh conversation gets a new active revision!
    verify_agent_revision_active(&doc, &payload.revision).unwrap();
    doc.revoke_revision(payload.revision.clone());
    assert!(matches!(
        verify_agent_revision_active(&doc, &payload.revision),
        Err(PreferencesError::RevisionRevoked)
    ));
    let fresh_res = resolve_preferences(&doc, &req_on).unwrap();
    assert_ne!(fresh_res.revision, payload.revision);
    verify_agent_revision_active(&doc, &fresh_res.revision).unwrap();
}

#[test]
fn stage_c_readonly_onefold_import_filtered_share_doctor_and_removal_preserve_user_text() {
    let dir = TempDir::new().unwrap();
    let src_home = dir.path().join("src_home");
    let src_cfg = dir.path().join("src_onefold_cfg");
    let src_data = dir.path().join("src_onefold_data");
    let src_t3 = dir.path().join("src_t3");
    fs::create_dir_all(src_cfg.join("modules/writing/references")).unwrap();
    fs::create_dir_all(&src_home).unwrap();

    fs::write(
        src_cfg.join("onefold.toml"),
        "schema = 1\nruntimes = [\"claude\", \"codex\"]\n\n[t3]\ndiscover = false\n",
    )
    .unwrap();
    fs::write(
        src_cfg.join("core.md"),
        "# Core\n- Show the change first. Use everyday language.\n",
    )
    .unwrap();
    fs::write(
        src_cfg.join("modules/writing/module.md"),
        "---\nwhen: \"copy edits\"\ninline: \"Plain words first.\"\nruntimes: [claude]\n---\nFull writing guide body.\n",
    )
    .unwrap();
    fs::write(
        src_cfg.join("modules/writing/references/private-ref.txt"),
        "PRIVATE_REFERENCE_NEVER_EXPORT",
    )
    .unwrap();

    // 1. Read-only Onefold inspection excludes references by default and surfaces inline hint & runtime restriction.
    let import_prev =
        inspect_onefold_folder_readonly(&src_home, &src_cfg, &src_data, &src_t3).unwrap();
    assert_eq!(import_prev.core_fragments.len(), 1);
    assert_eq!(import_prev.guide_candidates.len(), 1);
    assert_eq!(import_prev.excluded_references_count, 1);
    assert_eq!(
        import_prev.guide_candidates[0].inline_hint.as_deref(),
        Some("Plain words first.")
    );
    assert_eq!(
        import_prev.guide_candidates[0].restricted_runtimes,
        vec!["claude".to_owned()]
    );

    let mut doc = PreferencesDocument::default();
    let (items_n, guides_n) = accept_onefold_import(
        &mut doc,
        &import_prev,
        &BTreeSet::from([0usize]),
        &BTreeSet::from(["writing".to_owned()]),
        true,
    )
    .unwrap();
    assert_eq!(items_n, 1);
    assert_eq!(guides_n, 1);
    assert!(doc.guides[0].references_excluded);

    // Repeat import of the exact same preview MUST skip unchanged lines & guides (zero duplicates).
    let (dup_items, dup_guides) = accept_onefold_import(
        &mut doc,
        &import_prev,
        &BTreeSet::from([0usize]),
        &BTreeSet::from(["writing".to_owned()]),
        true,
    )
    .unwrap();
    assert_eq!(dup_items, 0);
    assert_eq!(dup_guides, 0);
    assert_eq!(doc.items.len(), 1);
    assert_eq!(doc.guides.len(), 1);

    // Add a strictly private sample string that MUST NOT appear anywhere in exported files/backups!
    let private_item = PreferenceItem::new_approved(
        AiProfileCategory::HowIWork,
        "SUPER_PRIVATE_LOCAL_ONLY_TOKEN_999",
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::Manual,
    )
    .unwrap();
    doc.add_or_update_item(private_item);

    // Opt ONLY the first imported item into sharing with Claude Code.
    doc.items[0]
        .scopes
        .insert(PreferenceScope::ShareableExternal);
    doc.items[0]
        .approved_share_targets
        .insert(ShareTargetApp::ClaudeCode);

    // 2. Prepare disposable external Claude Code home with existing user notes outside markers.
    let target_home = dir.path().join("disposable_home");
    let cloak_data = dir.path().join("cloak_onefold_data");
    fs::create_dir_all(target_home.join(".claude")).unwrap();
    let claude_md = target_home.join(".claude/CLAUDE.md");
    fs::write(
        &claude_md,
        "# My Existing Hand-Written Notes\nKeep this line intact.\n",
    )
    .unwrap();

    // Plan share (writes NOTHING to target_home yet!).
    let pending = plan_share_to_apps(
        &doc,
        &[ShareTargetApp::ClaudeCode],
        &target_home,
        &cloak_data,
    )
    .unwrap();
    assert_eq!(pending.preview.included_item_ids.len(), 1);
    assert_eq!(pending.preview.excluded_private_count, 2); // private item + unshared guide
    let before_apply = fs::read_to_string(&claude_md).unwrap();
    assert!(!before_apply.contains("onefold:begin"));

    // Reject stale digest or missing owner approval.
    let digest = pending.preview.plan_digest_sha256.clone();
    assert!(matches!(
        apply_share_plan(
            plan_share_to_apps(
                &doc,
                &[ShareTargetApp::ClaudeCode],
                &target_home,
                &cloak_data
            )
            .unwrap(),
            "sha256:stale",
            true
        ),
        Err(PreferencesError::SharePlanDigestMismatch)
    ));
    assert!(matches!(
        apply_share_plan(
            plan_share_to_apps(
                &doc,
                &[ShareTargetApp::ClaudeCode],
                &target_home,
                &cloak_data
            )
            .unwrap(),
            &digest,
            false
        ),
        Err(PreferencesError::OwnerApprovalRequired)
    ));

    // Apply approved plan -> writes managed block while preserving existing user text!
    let applied = apply_share_plan(pending, &digest, true).unwrap();
    assert!(applied.doctor_ok);
    let after_apply = fs::read_to_string(&claude_md).unwrap();
    assert!(after_apply.contains("Keep this line intact."));
    assert!(after_apply.contains("Show the change first. Use everyday language."));
    // Verify private string & excluded reference are ABSENT from target, active bundle, pending plans, AND backups!
    assert!(!after_apply.contains("SUPER_PRIVATE_LOCAL_ONLY_TOKEN_999"));
    assert!(!after_apply.contains("PRIVATE_REFERENCE_NEVER_EXPORT"));
    let active_core = fs::read_to_string(cloak_data.join("active_bundle/core.md")).unwrap();
    assert!(!active_core.contains("SUPER_PRIVATE_LOCAL_ONLY_TOKEN_999"));
    assert_no_secret_in_tree(&target_home, "SUPER_PRIVATE_LOCAL_ONLY_TOKEN_999");
    assert_no_secret_in_tree(&target_home, "PRIVATE_REFERENCE_NEVER_EXPORT");
    assert_no_secret_in_tree(&cloak_data, "SUPER_PRIVATE_LOCAL_ONLY_TOKEN_999");
    assert_no_secret_in_tree(&cloak_data, "PRIVATE_REFERENCE_NEVER_EXPORT");

    // 3. Planning another share and cancelling it MUST NOT clobber active Doctor status!
    let _cancelled_plan = plan_share_to_apps(
        &doc,
        &[ShareTargetApp::ClaudeCode, ShareTargetApp::Codex],
        &target_home,
        &cloak_data,
    )
    .unwrap();
    let check_ok = check_shared_targets(&target_home, &cloak_data).unwrap();
    assert!(check_ok.ok);
    fs::write(&claude_md, format!("{after_apply}\n<!-- tamper -->\n")).unwrap();
    let check_drift = check_shared_targets(&target_home, &cloak_data).unwrap();
    assert!(!check_drift.target_statuses.is_empty());

    // Restore clean copy so removal succeeds cleanly without forcing conflicts.
    fs::write(&claude_md, &after_apply).unwrap();
    let rem_preview = plan_remove_targets(&target_home, &cloak_data).unwrap();
    assert!(!rem_preview.items_to_remove.is_empty());
    let rem_res = apply_remove_plan(&target_home, &cloak_data, true).unwrap();
    assert!(rem_res.removed_count >= 1);
    let after_remove = fs::read_to_string(&claude_md).unwrap();
    assert!(after_remove.contains("Keep this line intact."));
    assert!(!after_remove.contains("onefold:begin"));

    // 4. Changing guide content on re-import resets status to Pending (requires fresh review!).
    fs::write(
        src_cfg.join("modules/writing/module.md"),
        "---\nwhen: \"copy edits\"\n---\nMODIFIED GUIDE BODY.\n",
    )
    .unwrap();
    let prev2 = inspect_onefold_folder_readonly(&src_home, &src_cfg, &src_data, &src_t3).unwrap();
    let (_, g2) = accept_onefold_import(
        &mut doc,
        &prev2,
        &BTreeSet::new(),
        &BTreeSet::from(["writing".to_owned()]),
        true,
    )
    .unwrap();
    assert_eq!(g2, 1);
    assert_eq!(doc.guides[0].status, PreferenceStatus::Pending);

    // 5. Importing a different-source guide with a name conflict ("writing") MUST NOT overwrite
    //    an existing local manual "writing" guide before review ("Keep both").
    let mut local_doc = PreferencesDocument::default();
    let local_writing = parse_cloak_guide_markdown(
        "writing",
        "Writing",
        "---\nwhen: \"local copy edits\"\n---\nORIGINAL LOCAL WRITING GUIDE BODY.\n",
        Path::new("modules/writing.md"),
    )
    .unwrap();
    local_doc.upsert_guide(local_writing);

    let (_, imported_conflict_n) = accept_onefold_import(
        &mut local_doc,
        &prev2,
        &BTreeSet::new(),
        &BTreeSet::from(["writing".to_owned()]),
        false,
    )
    .unwrap();
    assert_eq!(imported_conflict_n, 1);
    assert_eq!(local_doc.guides.len(), 2);
    let orig = local_doc.guides.iter().find(|g| g.id == "writing").unwrap();
    assert_eq!(orig.status, PreferenceStatus::Approved);
    assert!(orig.body.contains("ORIGINAL LOCAL WRITING GUIDE BODY."));
    let cand = local_doc
        .guides
        .iter()
        .find(|g| g.id.starts_with("writing-import-"))
        .unwrap();
    assert_eq!(cand.status, PreferenceStatus::Pending);
    assert!(cand.body.contains("MODIFIED GUIDE BODY."));
    let cand_id = cand.id.clone();
    local_doc.dismiss_guide(&cand_id).unwrap();
    assert_eq!(
        local_doc
            .guides
            .iter()
            .find(|g| g.id == "writing")
            .unwrap()
            .status,
        PreferenceStatus::Approved
    );
}

fn assert_no_secret_in_tree(root: &Path, forbidden: &str) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            assert_no_secret_in_tree(&path, forbidden);
        } else if let Ok(text) = fs::read_to_string(&path) {
            assert!(
                !text.contains(forbidden),
                "forbidden string leaked into {}",
                path.display()
            );
        }
    }
}
