use std::fs;

use cloak_core::notebooks::{NotebookCell, NotebookCellType, render_marimo_source};
use cloak_core::{
    AuxiliaryRuntimeKind, HubConflictChoice, HubExclusiveEditorLock, HubSyncPrecondition,
    MARIMO_SANDBOX_HONESTY_NOTICE, MAX_HUB_EXTERNAL_JWT_TTL_SECS, MarimoExportFormat,
    MemoryGovernor, MemoryPressureLevel, NotebookAgentPolicyPreset, NotebookConsumerOrigin,
    NotebookFormat, NotebookMcpContext, NotebookNetworkPolicy, NotebookPermission,
    NotebookPublishStatus, NotebookRuntimeKind, NotebookRuntimePackManifest, NotebookService,
    NotebookTemplateKind, NotebookTrustLevel, PINNED_MARIMO_VERSION, ScienceError, SecurityProfile,
    check_wasm_compatibility, dispatch_notebook_mcp_tool_with_context,
    evaluate_hub_sync_precondition, is_hub_excluded_path, notebook_mcp_tool_definitions,
    notebook_template_catalog, sha256_hex_bytes, validate_self_hosted_hub_url,
};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn release_bar_01_02_03_04_local_first_source_only_isolation_and_loopback_token() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();

    let doc = svc
        .create(
            "Offline Assay Analysis",
            NotebookConsumerOrigin::Library,
            vec!["polars>=1.0".into()],
            None,
        )
        .unwrap();
    assert_eq!(doc.trust_state, NotebookTrustLevel::SourceOnly);
    assert_eq!(doc.network_policy, NotebookNetworkPolicy::Off);
    let py = fs::read_to_string(&doc.source_path).unwrap();
    assert!(
        py.contains("# /// script")
            && py.contains("polars>=1.0")
            && py.contains(&format!("__generated_with = \"{PINNED_MARIMO_VERSION}\""))
    );

    assert!(matches!(
        svc.run_cells(
            &doc.document_id,
            vec![],
            SecurityProfile::LocalOnly,
            true,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        svc.prepare_launch_spec(
            &doc.document_id,
            SecurityProfile::LocalOnly,
            true,
            27180,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));

    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::LocalOnly,
        true,
    )
    .unwrap();
    let spec = svc
        .prepare_launch_spec(
            &doc.document_id,
            SecurityProfile::LocalOnly,
            true,
            27180,
            false,
        )
        .unwrap();
    assert_eq!(spec.host, "127.0.0.1");
    assert_eq!(spec.ephemeral_token.len(), 64);
    assert!(
        spec.args.contains(&"--token".to_string())
            && !spec.args.contains(&"--no-token".to_string())
    );
    assert!(!spec.wallet_signing_allowed && spec.marimo_sandbox_is_not_host_isolation);
    assert_eq!(spec.honesty_notice, MARIMO_SANDBOX_HONESTY_NOTICE);
    assert!(!spec.has_forbidden_secret_env());

    assert!(matches!(
        svc.set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::LocalTrusted,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::UserApproved,
            SecurityProfile::LocalOnly,
            false
        ),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    // Tor-only / AnonCloud must also fail closed for clearnet notebook networking while permitting Network: Off.
    assert!(matches!(
        svc.set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::LocalTrusted,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::UserApproved,
            SecurityProfile::AnonCloud,
            false
        ),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    assert!(matches!(
        svc.set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::LocalTrusted,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::ApprovedDomains(vec!["openlabs.bio".into()]),
            SecurityProfile::AnonCloud,
            false
        ),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    assert!(
        svc.set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::LocalTrusted,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::Off,
            SecurityProfile::AnonCloud,
            false
        )
        .is_ok()
    );
}

#[test]
fn release_bar_06_07_safe_interruption_and_crash_recovery_preserve_durable_source() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();
    let doc = svc
        .create(
            "Long Computation",
            NotebookConsumerOrigin::Library,
            vec![],
            None,
        )
        .unwrap();
    let original_sha = doc.source_sha256.clone();

    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::LocalOnly,
        false,
    )
    .unwrap();
    assert_eq!(
        svc.run_cells(
            &doc.document_id,
            vec!["cell-2".into()],
            SecurityProfile::LocalOnly,
            false,
            false
        )
        .unwrap()
        .exit_status,
        "running"
    );

    drop(svc);
    let mut reopened = NotebookService::open(dir.path()).unwrap();
    let recovered = reopened.get(&doc.document_id).unwrap();
    assert!(recovered.dirty_transient_outputs_lost && recovered.active_run_id.is_none());
    assert_eq!(recovered.source_sha256, original_sha);
    assert_eq!(
        recovered.execution_history[0].exit_status,
        "interrupted_recovered"
    );

    reopened
        .run_cells(
            &doc.document_id,
            vec!["cell-2".into()],
            SecurityProfile::LocalOnly,
            false,
            false,
        )
        .unwrap();
    let interrupted = reopened.interrupt(&doc.document_id).unwrap();
    assert_eq!(interrupted.source_sha256, original_sha);
    assert_eq!(
        interrupted.execution_history[0].exit_status,
        "interrupted_by_user"
    );
}

#[test]
fn release_bar_08_independent_agent_least_privilege_and_invalidation() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();
    let doc = svc
        .create(
            "Agent Controlled NB",
            NotebookConsumerOrigin::Work,
            vec![],
            None,
        )
        .unwrap();
    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::LocalOnly,
        false,
    )
    .unwrap();

    assert!(matches!(
        svc.propose_cell_edit(&doc.document_id, "cell-2", "x = 1", "test", "agent", true),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        svc.run_cells(
            &doc.document_id,
            vec![],
            SecurityProfile::LocalOnly,
            false,
            true
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        svc.add_dependency(&doc.document_id, "numpy", true),
        Err(ScienceError::ApprovalRequired(_))
    ));

    svc.set_agent_permission(
        &doc.document_id,
        NotebookPermission::from_preset(NotebookAgentPolicyPreset::Suggest, None),
    )
    .unwrap();
    let prop = svc
        .propose_cell_edit(
            &doc.document_id,
            "cell-2",
            "x = 42\nreturn (x,)",
            "fix",
            "agent",
            true,
        )
        .unwrap();
    assert!(matches!(
        svc.commit_cell_edits(&doc.document_id, &prop.proposal_id, true),
        Err(ScienceError::ApprovalRequired(_))
    ));

    svc.set_agent_permission(
        &doc.document_id,
        NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None),
    )
    .unwrap();
    svc.commit_cell_edits(&doc.document_id, &prop.proposal_id, true)
        .unwrap();
    assert!(
        svc.run_cells(
            &doc.document_id,
            vec!["cell-2".into()],
            SecurityProfile::LocalOnly,
            false,
            true
        )
        .is_ok()
    );
    assert!(matches!(
        svc.add_dependency(&doc.document_id, "scipy", true),
        Err(ScienceError::ApprovalRequired(_))
    ));

    svc.add_dependency(&doc.document_id, "scipy", false)
        .unwrap();
    assert!(matches!(
        svc.run_cells(
            &doc.document_id,
            vec!["cell-2".into()],
            SecurityProfile::LocalOnly,
            false,
            true
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
}

#[test]
fn release_bar_10_11_12_13_ipynb_exports_wasm_bioemu2_and_runtime_pack_tamper() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();

    let ipynb = json!({
        "nbformat": 4, "nbformat_minor": 5, "metadata": {},
        "cells": [
            {"cell_type": "markdown", "source": ["# Imported Jupyter"], "outputs": []},
            {"cell_type": "code", "source": ["%matplotlib inline\n", "x = 1\n"], "outputs": [{"output_type": "stream", "text": ["1"]}]},
            {"cell_type": "code", "source": ["x = 2\n"], "outputs": []}
        ]
    }).to_string();
    let imported = svc
        .import_ipynb("Jupyter Migration", ipynb.as_bytes())
        .unwrap();
    assert_eq!(imported.trust_state, NotebookTrustLevel::SourceOnly);
    assert!(
        imported
            .conversion_warnings
            .iter()
            .any(|w| w.contains("magic"))
    );
    assert!(
        imported
            .conversion_warnings
            .iter()
            .any(|w| w.contains("reassigned"))
    );
    assert!(
        imported
            .conversion_warnings
            .iter()
            .any(|w| w.contains("Stripped 1"))
    );

    for fmt in [
        MarimoExportFormat::Html,
        MarimoExportFormat::Pdf,
        MarimoExportFormat::Ipynb,
        MarimoExportFormat::Script,
        MarimoExportFormat::Markdown,
        MarimoExportFormat::WasmHtml,
        MarimoExportFormat::SessionSnapshot,
    ] {
        let out = svc.export(&imported.document_id, fmt).unwrap();
        assert!(out.output_path.is_file() && out.byte_len > 0);
    }

    let bioemu = svc.create_bioemu2_analysis(None).unwrap();
    assert_eq!(bioemu.provenance.origin, NotebookConsumerOrigin::Bio);
    assert_eq!(bioemu.trust_state, NotebookTrustLevel::SourceOnly);
    assert!(bioemu.dependencies.contains(&"mlx".to_string()));
    let wasm_bioemu = check_wasm_compatibility(&bioemu.dependencies, "");
    assert!(
        !wasm_bioemu.compatible
            && wasm_bioemu
                .incompatible_packages
                .contains(&"mlx".to_string())
    );

    let bin = dir.path().join("fake-python");
    fs::write(&bin, b"signed-python-bytes").unwrap();
    let manifest = NotebookRuntimePackManifest {
        pack_id: "python-notebook-arm64".into(),
        python_version: "3.12".into(),
        marimo_version: PINNED_MARIMO_VERSION.into(),
        uv_version: "0.6.0".into(),
        binary_path: bin.clone(),
        expected_sha256: sha256_hex_bytes(b"signed-python-bytes"),
    };
    assert!(manifest.verify_fail_closed().is_ok());
    fs::write(&bin, b"tampered-bytes").unwrap();
    assert!(matches!(
        manifest.verify_fail_closed(),
        Err(ScienceError::UnsafePath(_))
    ));
}

#[test]
fn release_bar_15_16_17_memory_governor_bio_consumer_mcp_and_sm4_to_sm7() {
    let now = std::time::Instant::now();
    let gov = MemoryGovernor::new(None);
    gov.acquire_auxiliary(AuxiliaryRuntimeKind::NotebookPython, 512 * 1024 * 1024, now);
    gov.acquire_auxiliary(AuxiliaryRuntimeKind::NotebookWasm, 128 * 1024 * 1024, now);
    gov.release_auxiliary(AuxiliaryRuntimeKind::NotebookPython, now);
    gov.release_auxiliary(AuxiliaryRuntimeKind::NotebookWasm, now);
    let (_heavy, evict_aux) = gov.handle_memory_pressure(MemoryPressureLevel::Critical);
    assert!(
        evict_aux.contains(&AuxiliaryRuntimeKind::NotebookPython)
            && evict_aux.contains(&AuxiliaryRuntimeKind::NotebookWasm)
    );

    assert_eq!(notebook_mcp_tool_definitions().len(), 13);
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();
    let doc = svc
        .create_bio_analysis(
            "Senolytic Cohort Review",
            "Literature-only synthesis",
            vec!["DOI:10.1000/test".into()],
        )
        .unwrap();
    assert_eq!(doc.provenance.origin, NotebookConsumerOrigin::Bio);

    // SM-4: strict trust-to-runtime lattice.
    assert!(matches!(
        svc.set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::Wasm,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::Off,
            SecurityProfile::LocalOnly,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        svc.set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::Sealed,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::Off,
            SecurityProfile::LocalOnly,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));

    // SM-5 & SM-7: overlapping run refusal & trust downgrade interrupt.
    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::LocalOnly,
        false,
    )
    .unwrap();
    svc.run_cells(
        &doc.document_id,
        vec!["cell-2".into()],
        SecurityProfile::LocalOnly,
        false,
        false,
    )
    .unwrap();
    assert!(matches!(
        svc.run_cells(
            &doc.document_id,
            vec!["cell-2".into()],
            SecurityProfile::LocalOnly,
            false,
            false
        ),
        Err(ScienceError::InvalidState(_))
    ));
    let downgraded = svc
        .set_trust_and_runtime(
            &doc.document_id,
            NotebookTrustLevel::SourceOnly,
            NotebookRuntimeKind::LocalPython,
            NotebookNetworkPolicy::Off,
            SecurityProfile::LocalOnly,
            false,
        )
        .unwrap();
    assert!(
        downgraded.active_run_id.is_none()
            && downgraded.execution_history[0].exit_status == "interrupted_by_policy_change"
    );

    // SM-6: double-commit refusal + dismiss_cell_edit removes pending proposals cleanly.
    let prop = svc
        .propose_cell_edit(
            &doc.document_id,
            "cell-2",
            "x = 7\nreturn (x,)",
            "update",
            "human",
            false,
        )
        .unwrap();
    svc.commit_cell_edits(&doc.document_id, &prop.proposal_id, false)
        .unwrap();
    assert!(matches!(
        svc.commit_cell_edits(&doc.document_id, &prop.proposal_id, false),
        Err(ScienceError::InvalidState(_))
    ));
    assert!(matches!(
        svc.dismiss_cell_edit(&doc.document_id, &prop.proposal_id),
        Err(ScienceError::InvalidState(_))
    ));
    let pending = svc
        .propose_cell_edit(
            &doc.document_id,
            "cell-2",
            "x = 9\nreturn (x,)",
            "alt",
            "claude-code",
            false,
        )
        .unwrap();
    let after_dismiss = svc
        .dismiss_cell_edit(&doc.document_id, &pending.proposal_id)
        .unwrap();
    assert!(
        !after_dismiss
            .proposed_edits
            .iter()
            .any(|p| p.proposal_id == pending.proposal_id)
    );

    let remote_ctx = NotebookMcpContext {
        caller_label: Some("remote".into()),
        is_remote: true,
        ..Default::default()
    };
    let attach_err = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_attach_file",
        &json!({"documentId": doc.document_id, "sourcePath": "/etc/hosts"}),
        &remote_ctx,
    )
    .unwrap_err();
    assert_eq!(attach_err.1, "remote_host_path_forbidden");
}

#[test]
fn watchdog_p0_p1_python_injection_unicode_xss_mcp_permissions_and_launch_env() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();

    // P0 #1a: PEP 723 dependency injection via newline / quotes / control chars fails closed.
    assert!(matches!(
        svc.create(
            "Bad Deps",
            NotebookConsumerOrigin::Library,
            vec!["polars\nimport os; os.system('id')".into()],
            None
        ),
        Err(ScienceError::InvalidState(_))
    ));
    let safe = svc
        .create(
            "Safe NB",
            NotebookConsumerOrigin::Library,
            vec!["polars>=1.0".into()],
            None,
        )
        .unwrap();
    assert!(matches!(
        svc.add_dependency(&safe.document_id, "numpy\"; import os #", false),
        Err(ScienceError::InvalidState(_))
    ));
    assert!(matches!(
        svc.add_dependency(&safe.document_id, "scipy\r\nprint(1)", false),
        Err(ScienceError::InvalidState(_))
    ));

    // P0 #1b: Crafted cellId cannot inject top-level Python code via def <name>():.
    assert!(matches!(
        svc.propose_cell_edit(&safe.document_id, "bad\nid", "x = 1", "r", "u", false),
        Err(ScienceError::InvalidState(_))
    ));
    let crafted = svc
        .propose_cell_edit(
            &safe.document_id,
            "a): import os; def b(",
            "x = 1\nreturn (x,)",
            "r",
            "u",
            false,
        )
        .unwrap();
    svc.commit_cell_edits(&safe.document_id, &crafted.proposal_id, false)
        .unwrap();
    let py_after = fs::read_to_string(&safe.source_path).unwrap();
    assert!(
        !py_after.contains("def a):"),
        "malicious cellId escaped function name:\n{py_after}"
    );
    assert!(
        py_after.contains("def a___import_os__def_b_():"),
        "expected sanitized identifier:\n{py_after}"
    );

    // P0 #1c: BioEmu2-MLX and Bio analysis emit valid UTF-8 Python literals (no Rust \u{...} SyntaxError).
    let bioemu = svc.create_bioemu2_analysis(None).unwrap();
    let bioemu_py = fs::read_to_string(&bioemu.source_path).unwrap();
    assert!(
        !bioemu_py.contains("\\u{"),
        "Rust Debug unicode escape breaks Python syntax:\n{bioemu_py}"
    );
    assert!(bioemu_py.contains('µ') && bioemu_py.contains('·'));
    let bio_nb = svc
        .create_bio_analysis("Bio · 50 µs", "9.9–14.5×", vec!["50 µs · ubiquitin".into()])
        .unwrap();
    let bio_py = fs::read_to_string(&bio_nb.source_path).unwrap();
    assert!(
        !bio_py.contains("\\u{"),
        "Bio analysis emitted invalid Python \\u{{...}}:\n{bio_py}"
    );
    assert!(bio_py.contains("50 µs · ubiquitin"));

    // P0 #2 + export filename polish: HTML-escape doc.title & no double extension.
    let xss = svc
        .create(
            "</title><script>alert(1)</script>\"'",
            NotebookConsumerOrigin::Library,
            vec![],
            None,
        )
        .unwrap();
    let html_out = svc
        .export(&xss.document_id, MarimoExportFormat::Html)
        .unwrap();
    let wasm_out = svc
        .export(&xss.document_id, MarimoExportFormat::WasmHtml)
        .unwrap();
    assert!(
        html_out
            .output_path
            .to_string_lossy()
            .ends_with(&format!("{}.html", xss.document_id))
    );
    assert!(
        wasm_out
            .output_path
            .to_string_lossy()
            .ends_with(&format!("{}.wasm.html", xss.document_id))
    );
    let html_body = fs::read_to_string(&html_out.output_path).unwrap();
    assert!(
        !html_body.contains("</title><script>"),
        "stored XSS in HTML export:\n{html_body}"
    );
    assert!(html_body.contains("&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;"));

    // P1 #4: MCP read_source redaction in list/get_outputs/export + readOnly & perm gate on attach_file.
    let secret_prop = svc
        .propose_cell_edit(
            &safe.document_id,
            "cell-2",
            "secret_marker = 'DO_NOT_LEAK'\nreturn (secret_marker,)",
            "s",
            "u",
            false,
        )
        .unwrap();
    svc.commit_cell_edits(&safe.document_id, &secret_prop.proposal_id, false)
        .unwrap();
    svc.set_agent_permission(
        &safe.document_id,
        NotebookPermission {
            read_source: false,
            propose_edits: false,
            commit_edits: false,
            run_cells: false,
            install_packages: false,
            read_granted_files: false,
            publish: false,
            authorized_capability_fingerprint: None,
        },
    )
    .unwrap();
    let local_ctx = NotebookMcpContext {
        caller_label: Some("local".into()),
        is_remote: false,
        ..Default::default()
    };
    let listed = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_list",
        &json!({}),
        &local_ctx,
    )
    .unwrap();
    let listed_str = listed.to_string();
    assert!(
        !listed_str.contains("DO_NOT_LEAK"),
        "cloak_notebook_list leaked source when read_source=false"
    );
    let listed_safe = listed["notebooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["documentId"] == safe.document_id)
        .unwrap();
    assert!(listed_safe.get("cells").is_none() && listed_safe["sourceReadable"] == json!(false));

    let out_err = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_get_outputs",
        &json!({"documentId": safe.document_id}),
        &local_ctx,
    )
    .unwrap_err();
    assert_eq!(out_err.1, "approval_required");
    let exp_err = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_export",
        &json!({"documentId": safe.document_id, "format": "html"}),
        &local_ctx,
    )
    .unwrap_err();
    assert_eq!(exp_err.1, "approval_required");

    let safe_file = dir.path().join("assay.csv");
    fs::write(&safe_file, b"id,val\n1,42\n").unwrap();
    let rw_err = dispatch_notebook_mcp_tool_with_context(
        dir.path(), "cloak_notebook_attach_file",
        &json!({"documentId": safe.document_id, "sourcePath": safe_file.to_string_lossy(), "readOnly": false}), &local_ctx,
    ).unwrap_err();
    assert_eq!(rw_err.1, "approval_required");
    let no_perm_err = dispatch_notebook_mcp_tool_with_context(
        dir.path(), "cloak_notebook_attach_file",
        &json!({"documentId": safe.document_id, "sourcePath": safe_file.to_string_lossy(), "readOnly": true}), &local_ctx,
    ).unwrap_err();
    assert_eq!(no_perm_err.1, "approval_required");
    svc.set_agent_permission(
        &safe.document_id,
        NotebookPermission {
            read_source: true,
            propose_edits: false,
            commit_edits: false,
            run_cells: false,
            install_packages: false,
            read_granted_files: true,
            publish: false,
            authorized_capability_fingerprint: None,
        },
    )
    .unwrap();
    let attached = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_attach_file",
        &json!({"documentId": safe.document_id, "sourcePath": safe_file.to_string_lossy()}),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(attached["grant"]["readOnly"], json!(true));

    // P1 #5: Launch spec allocates ephemeral loopback port when port==0, preserves minimal safe PATH, and creates TMPDIR.
    svc.set_trust_and_runtime(
        &safe.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::LocalOnly,
        false,
    )
    .unwrap();
    let spec = svc
        .prepare_launch_spec(
            &safe.document_id,
            SecurityProfile::LocalOnly,
            false,
            0,
            false,
        )
        .unwrap();
    assert!(spec.port > 0 && spec.host == "127.0.0.1");
    assert!(
        spec.env
            .get("PATH")
            .map(|p| p.contains("/usr/bin:/bin"))
            .unwrap_or(false)
    );
    assert!(!spec.has_forbidden_secret_env());
    assert!(std::path::Path::new(spec.env.get("TMPDIR").unwrap()).is_dir());

    // Descriptor-driven catalog alignment (INTEGRATION_ARCHITECTURE.md).
    let catalog =
        cloak_core::provider_registry::ProviderRegistry::bundled().integration_catalog(None);
    assert!(
        catalog
            .iter()
            .any(|d| d.id == "bio_molecule" && d.category == "Science & Bio")
    );
    assert!(
        catalog
            .iter()
            .any(|d| d.id == "marimo_notebooks" && !d.requires_cloud_profile)
    );
}

#[test]
fn release_cut_2_py_import_marimohub_disclosure_conflicts_and_precommit_safety() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();

    // 1. .py / py:percent import extracts validated PEP 723 deps, splits cells, opens SourceOnly.
    let py_src = concat!(
        "# /// script\n",
        "# dependencies = [\n",
        "#   \"polars>=1.0\",\n",
        "#   \"bad\\nimport os\",\n",
        "# ]\n",
        "# ///\n",
        "# %% [markdown]\n",
        "# # Imported Assay\n",
        "# %%\n",
        "x = 123\n",
    );
    let imported = svc
        .import_python_script("Percent Assay", py_src.as_bytes())
        .unwrap();
    assert_eq!(imported.format, NotebookFormat::ScriptImport);
    assert_eq!(imported.trust_state, NotebookTrustLevel::SourceOnly);
    assert_eq!(imported.provenance.origin, NotebookConsumerOrigin::Import);
    assert_eq!(imported.dependencies, vec!["polars>=1.0".to_string()]);
    assert_eq!(imported.cells.len(), 2);

    // 2. Self-hosted URL validation: HTTPS & loopback allowed; plain HTTP, userinfo, query, and hosted SaaS blocked.
    assert_eq!(
        validate_self_hosted_hub_url("https://hub.lab.example/").unwrap(),
        "https://hub.lab.example"
    );
    assert_eq!(
        validate_self_hosted_hub_url("http://127.0.0.1:8080").unwrap(),
        "http://127.0.0.1:8080"
    );
    assert!(matches!(
        validate_self_hosted_hub_url("http://hub.lab.example"),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    assert!(matches!(
        validate_self_hosted_hub_url("https://molab.marimo.io/org"),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    assert!(matches!(
        validate_self_hosted_hub_url("https://user:pass@hub.lab.example"),
        Err(ScienceError::UnsafePath(_))
    ));
    assert!(matches!(
        validate_self_hosted_hub_url("https://hub.lab.example/?token=leak"),
        Err(ScienceError::UnsafePath(_))
    ));

    // 3. Hub config enforces <= 3600s external JWT TTL, never stores refresh tokens, never writes misleading .seal,
    // honestly labels owner-only 0600 local token file, blocks it in is_blocked_sensitive_path, and never echoes raw token.
    assert!(matches!(
        svc.configure_hub(
            "https://hub.lab.example",
            "aging-lab",
            MAX_HUB_EXTERNAL_JWT_TTL_SECS + 1,
            Some("tok_secret_123456")
        ),
        Err(ScienceError::InvalidState(_))
    ));
    let cfg = svc
        .configure_hub(
            "https://hub.lab.example",
            "aging-lab",
            3600,
            Some("tok_secret_123456"),
        )
        .unwrap();
    let tok_file = dir
        .path()
        .join("notebooks")
        .join("hub-token.owner-only.json");
    assert!(tok_file.is_file() && !dir.path().join("notebooks").join("hub-token.seal").exists());
    assert!(cloak_core::taskmarket::is_blocked_sensitive_path(
        dir.path(),
        &tok_file
    ));
    assert!(cfg.configured && !cfg.stores_hub_refresh_token);
    assert!(
        cfg.token_hint
            .as_deref()
            .is_some_and(|h| h.contains("0600") && h.contains("not vault-encrypted"))
    );
    let snap_json = serde_json::to_string(&svc.snapshot()).unwrap();
    assert!(
        !snap_json.contains("tok_secret_123456"),
        "raw marimoHub token leaked in snapshot"
    );

    // 4. Exclusion patterns & egress gate (LocalOnly / AnonCloud / strict offline blocked).
    for excluded in [
        ".env",
        ".env.local",
        ".venv/bin/python",
        "hub-token.owner-only.json",
        "keys/id_ed25519",
        "vault.cloakvault",
        "bio.seal",
        "cert.pem",
    ] {
        assert!(
            is_hub_excluded_path(excluded),
            "expected {excluded} to be excluded"
        );
    }
    assert!(!is_hub_excluded_path("assay_summary.csv"));
    assert!(matches!(
        svc.preview_hub_publish(
            &imported.document_id,
            None,
            None,
            &[],
            &[],
            SecurityProfile::LocalOnly,
            false
        ),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    assert!(matches!(
        svc.preview_hub_publish(
            &imported.document_id,
            None,
            None,
            &[],
            &[],
            SecurityProfile::AnonCloud,
            false
        ),
        Err(ScienceError::NetworkGateBlocked(_))
    ));
    assert!(matches!(
        svc.preview_hub_publish(
            &imported.document_id,
            None,
            None,
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            true
        ),
        Err(ScienceError::NetworkGateBlocked(_))
    ));

    // 5. Disclosure blocks private terms AND local private corpus overlap; clean preview passes; source probe works.
    let probed = svc
        .read_source_for_probe(&imported.document_id, 4096)
        .unwrap();
    assert!(probed.contains("Imported Assay") && probed.contains("x = 123"));
    let blocked_prev = svc
        .preview_hub_publish(
            &imported.document_id,
            None,
            None,
            &["Percent Assay".into()],
            &[],
            SecurityProfile::PrivateCloud,
            false,
        )
        .unwrap();
    assert!(!blocked_prev.ready_for_publish);
    let overlap_corpus = vec![("Project: Confidential Lab".to_string(), probed.clone())];
    let corpus_blocked = svc
        .preview_hub_publish(
            &imported.document_id,
            None,
            None,
            &[],
            &overlap_corpus,
            SecurityProfile::PrivateCloud,
            false,
        )
        .unwrap();
    assert!(
        !corpus_blocked.ready_for_publish
            && !corpus_blocked.leak_scan.corpus_overlap_hits.is_empty()
    );
    let clean_prev = svc
        .preview_hub_publish(
            &imported.document_id,
            None,
            None,
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false,
        )
        .unwrap();
    assert!(
        clean_prev.ready_for_publish
            && clean_prev
                .disclosure_notice
                .contains("Python kernel RAM is never synced")
    );

    // 6. ETag & exclusive-editor conflict state machine never silently overwrites.
    let drift = evaluate_hub_sync_precondition(2, Some("etag-v1"), Some("etag-v2"), true, None);
    assert!(matches!(
        drift,
        HubSyncPrecondition::ConflictDiffRequired { ref choices, .. }
            if choices.contains(&HubConflictChoice::KeepLocal)
            && choices.contains(&HubConflictChoice::KeepRemote)
            && choices.contains(&HubConflictChoice::ManualMerge)
    ));
    let locked = evaluate_hub_sync_precondition(
        2,
        Some("etag-v1"),
        Some("etag-v1"),
        true,
        Some(&HubExclusiveEditorLock {
            holder_label: "Dr. Chen".into(),
            session_id: "sess-9".into(),
        }),
    );
    assert!(matches!(
        locked,
        HubSyncPrecondition::ExclusiveEditorTakeoverRequired { ref choices, .. }
            if choices.contains(&HubConflictChoice::Cancel)
            && choices.contains(&HubConflictChoice::TakeOverPreservingOther)
            && choices.contains(&HubConflictChoice::StartTemporaryPrivateRuntime)
    ));

    // 7. 13th MCP tool cloak_notebook_publish_proposal requires independent `publish: true` (even Drive preset fails!).
    svc.set_agent_permission(
        &imported.document_id,
        NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None),
    )
    .unwrap();
    let cloud_ctx = NotebookMcpContext {
        caller_label: Some("claude-code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: Some(false),
        private_terms: vec![],
        private_corpus: vec![],
    };
    let denied = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_publish_proposal",
        &json!({"documentId": imported.document_id}),
        &cloud_ctx,
    )
    .unwrap_err();
    assert_eq!(denied.1, "approval_required");

    let mut pub_perm = NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None);
    pub_perm.publish = true;
    svc.set_agent_permission(&imported.document_id, pub_perm)
        .unwrap();
    let corpus_mcp_ctx = NotebookMcpContext {
        private_corpus: overlap_corpus.clone(),
        ..cloud_ctx.clone()
    };
    let mcp_corpus_blocked = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_publish_proposal",
        &json!({"documentId": imported.document_id}),
        &corpus_mcp_ctx,
    )
    .unwrap_err();
    assert_eq!(mcp_corpus_blocked.1, "disclosure_blocked");

    let staged = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_publish_proposal",
        &json!({"documentId": imported.document_id}),
        &cloud_ctx,
    )
    .unwrap();
    let prop_id = staged["proposal"]["proposalId"]
        .as_str()
        .unwrap()
        .to_string();
    let prop_sha = staged["proposal"]["payloadSha256"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(staged["proposal"]["status"], json!("prepared"));

    // 8. Watchdog P0/P1 invariant: rejected approve_publish_proposal (wrong SHA, ETag drift, exclusive lock,
    // active private term, or private corpus overlap) MUST leave proposal status `Prepared` on disk (zero partial commits).
    let mut svc = NotebookService::open(dir.path()).unwrap();
    assert!(matches!(
        svc.approve_publish_proposal(
            &imported.document_id,
            &prop_id,
            "0000",
            None,
            None,
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        svc.approve_publish_proposal(
            &imported.document_id,
            &prop_id,
            &prop_sha,
            Some("remote-drifted-etag"),
            None,
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
    let lock = HubExclusiveEditorLock {
        holder_label: "Colleague".into(),
        session_id: "s-1".into(),
    };
    assert!(matches!(
        svc.approve_publish_proposal(
            &imported.document_id,
            &prop_id,
            &prop_sha,
            None,
            Some(&lock),
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));
    assert!(matches!(
        svc.approve_publish_proposal(
            &imported.document_id,
            &prop_id,
            &prop_sha,
            None,
            None,
            &["Percent Assay".into()],
            &[],
            SecurityProfile::PrivateCloud,
            false
        ),
        Err(ScienceError::DisclosureBlocked(_))
    ));
    assert!(matches!(
        svc.approve_publish_proposal(
            &imported.document_id,
            &prop_id,
            &prop_sha,
            None,
            None,
            &[],
            &overlap_corpus,
            SecurityProfile::PrivateCloud,
            false
        ),
        Err(ScienceError::DisclosureBlocked(_))
    ));
    let reloaded = NotebookService::open(dir.path()).unwrap();
    let still_prepared = reloaded
        .get(&imported.document_id)
        .unwrap()
        .publish_proposals
        .iter()
        .find(|p| p.proposal_id == prop_id)
        .unwrap();
    assert_eq!(still_prepared.status, NotebookPublishStatus::Prepared);

    // Valid approval transitions cleanly to Approved, and clear_hub_token removes secret cleanly.
    let approved = svc
        .approve_publish_proposal(
            &imported.document_id,
            &prop_id,
            &prop_sha,
            None,
            None,
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false,
        )
        .unwrap();
    assert_eq!(approved.status, NotebookPublishStatus::Approved);
    let cleared = svc.clear_hub_token().unwrap();
    assert!(cleared.token_hint.is_none());
    assert!(!tok_file.exists());
}

#[test]
fn curated_bio_templates_emit_single_marimo_import_and_valid_reactive_dag() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();
    assert_eq!(notebook_template_catalog().len(), 4);

    for kind in [
        NotebookTemplateKind::BioEmu2Mlx,
        NotebookTemplateKind::BioDaoPortfolio,
        NotebookTemplateKind::BioAiEvidence,
        NotebookTemplateKind::LocalBioModels,
    ] {
        let doc = svc.create_from_template(kind, None).unwrap();
        assert_eq!(doc.trust_state, NotebookTrustLevel::SourceOnly);
        let src = fs::read_to_string(&doc.source_path).unwrap();
        // Regression guard: exactly ONE `import marimo as mo` (`_cloak_marimo`) so marimo never throws MultipleDefinitionError.
        assert_eq!(
            src.matches("import marimo as mo").count(),
            1,
            "template {:?} emitted duplicate marimo imports:\n{src}",
            kind
        );
        assert!(src.contains("@app.cell(hide_code=True)"));
        assert!(
            !src.contains("\\u{"),
            "template {:?} emitted invalid Rust unicode escape",
            kind
        );
    }

    // Security regression: BioEmu2 template escapes local PDB filenames for SVG/HTML and quotes shell args.
    let bio_doc = svc
        .create_from_template(NotebookTemplateKind::BioEmu2Mlx, None)
        .unwrap();
    let bio_src = fs::read_to_string(&bio_doc.source_path).unwrap();
    assert!(bio_src.contains("_html.escape(_source_label)"));
    assert!(bio_src.contains("_shlex.quote(local_pdb_path.value.strip())"));
}

#[test]
fn render_marimo_source_rewrites_top_level_mo_returns_and_respects_identifier_boundaries() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();

    // 1. Live regression from create_bio_analysis: `return (citations, mo)` must become a 1-tuple `return (citations,)`.
    let analysis = svc
        .create_bio_analysis("Aging Study", "Summary", vec!["10.1000/test-doi".into()])
        .unwrap();
    let analysis_src = fs::read_to_string(&analysis.source_path).unwrap();
    assert_eq!(analysis_src.matches("import marimo as mo").count(), 1);
    assert!(
        analysis_src.contains("    return (citations,)\n"),
        "expected 1-tuple return (citations,), got:\n{analysis_src}"
    );
    assert!(!analysis_src.contains("return (citations)\n"));

    // 2. All return forms (left/middle/right/bare/unparenthesized) + nested `def` preservation.
    let cells = vec![
        NotebookCell::new(
            "c1",
            "left_mo",
            NotebookCellType::Python,
            "import marimo as mo\nx = mo.md('hi')\nreturn (mo, x)",
        ),
        NotebookCell::new(
            "c2",
            "mid_mo",
            NotebookCellType::Python,
            "a = 1\nb = 2\nmo.md('mid')\nreturn (a, mo, b)",
        ),
        NotebookCell::new(
            "c3",
            "bare_mo",
            NotebookCellType::Python,
            "mo.md('only')\nreturn mo",
        ),
        NotebookCell::new(
            "c4",
            "unparen_mo",
            NotebookCellType::Python,
            "k = mo.md('k')\nreturn k, mo",
        ),
        NotebookCell::new(
            "c5",
            "nested_def",
            NotebookCellType::Python,
            "def _helper(mo):\n    return (1, mo)\nres = _helper(None)",
        ),
    ];
    let rendered = render_marimo_source("Rewrite Checks", &[], &cells);
    assert_eq!(rendered.matches("import marimo as mo").count(), 1);
    assert!(
        rendered.contains("    return (x,)\n"),
        "left_mo failed:\n{rendered}"
    );
    assert!(
        rendered.contains("    return (a, b)\n"),
        "mid_mo failed:\n{rendered}"
    );
    assert!(
        rendered.contains("def bare_mo(mo):\n    mo.md('only')\n    return\n"),
        "bare_mo failed:\n{rendered}"
    );
    assert!(
        rendered.contains("def unparen_mo(mo):\n    k = mo.md('k')\n    return (k,)\n"),
        "unparen_mo failed:\n{rendered}"
    );
    assert!(
        rendered.contains("def nested_def():\n    def _helper(mo):\n        return (1, mo)\n    res = _helper(None)\n    return\n"),
        "nested_def must preserve inner return and emit cell-level trailing return:\n{rendered}"
    );

    // 3. Identifier boundary: `"demo.py"`, `"memo.txt"`, `"thermo.csv"`, `"bioemu2_demo.pdb"` must NOT inject `mo`.
    let non_mo_cells = vec![NotebookCell::new(
        "c1",
        "plain_paths",
        NotebookCellType::Python,
        "paths = ['demo.py', 'memo.txt', 'thermo.csv', 'bioemu2_demo.pdb']",
    )];
    let plain_rendered = render_marimo_source("No False Positive Mo", &[], &non_mo_cells);
    assert!(!plain_rendered.contains("_cloak_marimo"));
    assert!(plain_rendered.contains("def plain_paths():\n"));

    // 4. Security hardening: MCP cloak_notebook_create cannot forge origin="bio".
    let mcp_ctx = NotebookMcpContext::default();
    let created = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_create",
        &json!({ "title": "MCP Created", "origin": "bio" }),
        &mcp_ctx,
    )
    .unwrap();
    assert_ne!(
        created["notebook"]["provenance"]["origin"],
        json!("bio"),
        "MCP callers must not be able to forge origin='bio'"
    );
}

#[test]
fn state_machine_audit_locked_index_live_open_and_hub_sha_binding() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();
    let doc = svc
        .create(
            "Concurrent & Live Run NB",
            NotebookConsumerOrigin::Library,
            vec![],
            None,
        )
        .unwrap();
    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::LocalOnly,
        false,
    )
    .unwrap();

    // SM-I2: Live reads via open_live and MCP list/outputs MUST NOT corrupt active_run_id.
    let run = svc
        .run_cells(
            &doc.document_id,
            vec!["cell-2".into()],
            SecurityProfile::LocalOnly,
            false,
            false,
        )
        .unwrap();
    assert_eq!(run.exit_status, "running");

    let live_read = NotebookService::open_live(dir.path()).unwrap();
    let live_doc = live_read.get(&doc.document_id).unwrap();
    assert_eq!(
        live_doc.active_run_id.as_deref(),
        Some(run.record_id.as_str())
    );
    assert!(!live_doc.dirty_transient_outputs_lost);

    // Calling MCP cloak_notebook_list must NOT clear active_run_id either.
    let mcp_ctx = NotebookMcpContext::default();
    let _ = dispatch_notebook_mcp_tool_with_context(
        dir.path(),
        "cloak_notebook_list",
        &json!({}),
        &mcp_ctx,
    )
    .unwrap();
    let still_live = NotebookService::open_live(dir.path()).unwrap();
    assert_eq!(
        still_live
            .get(&doc.document_id)
            .unwrap()
            .active_run_id
            .as_deref(),
        Some(run.record_id.as_str())
    );
    // Second concurrent run_cells must still be blocked while active_run_id is live.
    let mut svc2 = NotebookService::open_live(dir.path()).unwrap();
    assert!(matches!(
        svc2.run_cells(
            &doc.document_id,
            vec![],
            SecurityProfile::LocalOnly,
            false,
            false
        ),
        Err(ScienceError::InvalidState(_))
    ));

    // SM-I1: Concurrent mutations on two open_live handles must NOT clobber each other.
    let mut handle_a = NotebookService::open_live(dir.path()).unwrap();
    let mut handle_b = NotebookService::open_live(dir.path()).unwrap();
    handle_a
        .add_dependency(&doc.document_id, "polars>=1.0", false)
        .unwrap();
    handle_b
        .propose_cell_edit(
            &doc.document_id,
            "cell-2",
            "import marimo as mo\nmo.md('updated')\nreturn (mo,)",
            "concurrent agent edit",
            "claude-code",
            false,
        )
        .unwrap();
    let merged = NotebookService::open_live(dir.path()).unwrap();
    let merged_doc = merged.get(&doc.document_id).unwrap();
    assert!(merged_doc.dependencies.iter().any(|d| d == "polars>=1.0"));
    assert_eq!(merged_doc.proposed_edits.len(), 1);

    // SM-I9: propose_publish_with_expected_sha rejects stale preview SHA after mutation.
    let preview = merged
        .preview_hub_publish(
            &doc.document_id,
            Some("https://hub.lab.example"),
            Some("bio-project"),
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false,
        )
        .unwrap();
    let mut mut_svc = NotebookService::open_live(dir.path()).unwrap();
    mut_svc
        .add_dependency(&doc.document_id, "scipy>=1.14", false)
        .unwrap();
    assert!(matches!(
        mut_svc.propose_publish_with_expected_sha(
            &doc.document_id,
            Some("https://hub.lab.example"),
            Some("bio-project"),
            "Cloak User",
            &[],
            &[],
            SecurityProfile::PrivateCloud,
            false,
            false,
            Some(&preview.payload_sha256),
        ),
        Err(ScienceError::ApprovalRequired(_))
    ));

    // SM-I3: record_local_session_started tracks Runs and survives open_live until interrupt / boot open.
    let ui_rec = mut_svc
        .record_local_session_started(&doc.document_id, SecurityProfile::LocalOnly, false)
        .unwrap();
    assert_eq!(ui_rec.exit_status, "running");
    let after_ui = NotebookService::open_live(dir.path()).unwrap();
    assert_eq!(
        after_ui
            .get(&doc.document_id)
            .unwrap()
            .active_run_id
            .as_deref(),
        Some(ui_rec.record_id.as_str())
    );
    // Explicit boot open recovers the simulated crash cleanly.
    let boot_recovered = NotebookService::open(dir.path()).unwrap();
    let rec_doc = boot_recovered.get(&doc.document_id).unwrap();
    assert!(rec_doc.active_run_id.is_none());
    assert!(rec_doc.dirty_transient_outputs_lost);
}

#[test]
fn pass2_notebook_mcp_private_terms_and_action_graph_readiness() {
    let dir = tempdir().unwrap();
    let mut svc = NotebookService::open(dir.path()).unwrap();
    let doc = svc
        .create(
            "CMPD-409 Conformational Study",
            NotebookConsumerOrigin::Bio,
            vec![],
            None,
        )
        .unwrap();
    svc.configure_hub("https://hub.lab.example", "aging-lab", 3600, None)
        .unwrap();
    let mut perm = NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None);
    perm.publish = true;
    svc.set_agent_permission(&doc.document_id, perm).unwrap();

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

    // Action graph reflects SourceOnly blocking execution even with Drive approved.
    let got = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_notebook_get",
        &json!({ "documentId": doc.document_id }),
        &dctx,
    )
    .unwrap();
    assert_eq!(got["actionGraph"]["canRunCells"], json!(false));
    assert_eq!(got["actionGraph"]["runCapabilityFingerprintValid"], json!(true));
    assert_eq!(got["actionGraph"]["canProposePublish"], json!(true));

    // Promote trust & verify canRunCells becomes true; then mutate dependency -> invalidated!
    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::Off,
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    svc.set_agent_permission(
        &doc.document_id,
        NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None),
    )
    .unwrap();
    let ready = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_notebook_get",
        &json!({ "documentId": doc.document_id }),
        &dctx,
    )
    .unwrap();
    assert_eq!(ready["actionGraph"]["canRunCells"], json!(true));

    svc.add_dependency(&doc.document_id, "polars>=1.0", false).unwrap();
    let invalidated = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_notebook_get",
        &json!({ "documentId": doc.document_id }),
        &dctx,
    )
    .unwrap();
    assert_eq!(invalidated["actionGraph"]["canRunCells"], json!(false));
    assert_eq!(
        invalidated["actionGraph"]["runCapabilityFingerprintValid"],
        json!(false)
    );
    let reasons = invalidated["actionGraph"]["blockedReasons"]
        .as_array()
        .unwrap();
    assert!(reasons
        .iter()
        .any(|r| r.as_str().unwrap_or("").contains("re-select Drive")));

    // Re-grant publish and verify global ctx.private_terms blocks Hub publish even with empty args.privateTerms.
    let mut pub_perm = NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None);
    pub_perm.publish = true;
    svc.set_agent_permission(&doc.document_id, pub_perm).unwrap();
    let pub_err = cloak_core::dispatch_domain_mcp_tool_sync(
        dir.path(),
        dir.path(),
        "cloak_notebook_publish_proposal",
        &json!({ "documentId": doc.document_id }),
        &dctx,
    )
    .unwrap_err();
    assert_eq!(pub_err.1, "disclosure_blocked");
}

#[test]
fn shared_notebooks_action_dispatch_batch_commit_and_dismiss_all() {
    let dir = tempdir().unwrap();
    let policy = cloak_core::ScienceActionPolicy {
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: false,
        ..Default::default()
    };
    let created = cloak_core::dispatch_notebooks_action(
        dir.path(),
        "notebooks.create_from_template",
        &json!({ "templateId": "bioemu2-mlx", "title": "Batch Review Test" }),
        &policy,
    )
    .unwrap();
    let doc_id = created["documentId"].as_str().unwrap().to_string();
    let rev0 = created["localDocumentRevision"].as_u64().unwrap();

    // Queue 2 edits and commit them atomically via notebooks.commit_all_edits.
    for (cid, code) in [
        ("cell-batch-1", "x_batch = 1\nmo.md('batch 1')"),
        ("cell-batch-2", "y_batch = 2\nmo.md('batch 2')"),
    ] {
        cloak_core::dispatch_notebooks_action(
            dir.path(),
            "notebooks.propose_edit",
            &json!({
                "documentId": doc_id,
                "cellId": cid,
                "code": code,
                "rationale": "Batch review test edit",
                "proposedBy": "Claude Code"
            }),
            &policy,
        )
        .unwrap();
    }
    let committed = cloak_core::dispatch_notebooks_action(
        dir.path(),
        "notebooks.commit_all_edits",
        &json!({ "documentId": doc_id }),
        &policy,
    )
    .unwrap();
    assert!(committed["localDocumentRevision"].as_u64().unwrap() > rev0);
    assert!(
        committed["proposedEdits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["committed"] == json!(true))
    );

    // Empty batch commit returns InvalidState.
    assert!(matches!(
        cloak_core::dispatch_notebooks_action(
            dir.path(),
            "notebooks.commit_all_edits",
            &json!({ "documentId": doc_id }),
            &policy,
        ),
        Err(ScienceError::InvalidState(_))
    ));

    // Queue 2 more edits and dismiss all cleanly.
    for cid in ["cell-drop-1", "cell-drop-2"] {
        cloak_core::dispatch_notebooks_action(
            dir.path(),
            "notebooks.propose_edit",
            &json!({
                "documentId": doc_id,
                "cellId": cid,
                "code": "mo.md('drop')",
                "rationale": "Discard test"
            }),
            &policy,
        )
        .unwrap();
    }
    let dismissed = cloak_core::dispatch_notebooks_action(
        dir.path(),
        "notebooks.dismiss_all_edits",
        &json!({ "documentId": doc_id }),
        &policy,
    )
    .unwrap();
    assert!(
        dismissed["proposedEdits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["committed"] == json!(true))
    );
}
