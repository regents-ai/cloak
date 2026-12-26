use std::path::PathBuf;
use std::sync::Arc;

use axum::body::to_bytes;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, NotebookAgentPolicyPreset,
    NotebookConsumerOrigin, NotebookNetworkPolicy, NotebookPermission, NotebookRuntimeKind,
    NotebookService, NotebookTrustLevel, PermissionCheckOutcome, ProjectProfile,
    RemoteMcpLeaseOptions, SecurityProfile, create_remote_mcp_lease, validate_remote_mcp_token,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    handle_mcp_jsonrpc, handle_mcp_jsonrpc_scoped,
};
use cloak_door::server::BoxFuture;
use serde_json::{Value, json};
use tempfile::tempdir;
use uuid::Uuid;

struct TestBackend {
    dir: PathBuf,
    allow: bool,
    profile: SecurityProfile,
    offline: bool,
}

impl ContextBackend for TestBackend {
    fn check_permission(
        &self,
        _: Uuid,
        _: &str,
        _: ContextPermissionScope,
    ) -> PermissionCheckOutcome {
        PermissionCheckOutcome::NeedsPrompt
    }
    fn prompt_user<'a>(
        &'a self,
        _: Uuid,
        _: &'a str,
        _: ContextPermissionScope,
        _: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision> {
        let allow = self.allow;
        Box::pin(async move {
            ContextPermissionDecision {
                allowed: allow,
                duration: None,
                allowed_profile_categories: vec![],
            }
        })
    }
    fn record_grant_and_consume(
        &self,
        _: Uuid,
        _: &str,
        _: ContextPermissionScope,
        _: &ContextPermissionDecision,
    ) -> Result<Vec<AiProfileCategory>, String> {
        Ok(vec![])
    }
    fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
    fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> {
        vec![]
    }
    fn read_memory(&self) -> ContextMemorySnapshot {
        ContextMemorySnapshot {
            user_md: String::new(),
            memory_md: String::new(),
        }
    }
    fn read_projects(&self) -> Vec<ProjectProfile> {
        vec![]
    }
    fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> {
        vec![]
    }
    fn taskmarket_data_dir(&self) -> PathBuf {
        self.dir.clone()
    }
    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
        Some((self.profile, None, None))
    }
    fn offline_session_enforced(&self) -> bool {
        self.offline
    }
}

async fn call_mcp(
    b: &Arc<dyn ContextBackend>,
    body: Value,
    allow: Option<&[String]>,
    redact: bool,
) -> Value {
    let resp = match allow {
        Some(a) => {
            handle_mcp_jsonrpc_scoped(
                b,
                Uuid::nil(),
                "agent",
                body.to_string().as_bytes(),
                Some(a),
                redact,
            )
            .await
            .0
        }
        None => handle_mcp_jsonrpc(b, Uuid::nil(), "agent", body.to_string().as_bytes()).await,
    };
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn cloak_door_registers_and_enforces_12_science_and_12_notebook_mcp_tools() {
    let dir = tempdir().unwrap();
    let allow_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: true,
        profile: SecurityProfile::LocalOnly,
        offline: false,
    });
    let deny_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: false,
        profile: SecurityProfile::LocalOnly,
        offline: false,
    });

    // 1. tools/list exposes all 20 PRD science + 13 notebook tools.
    let list = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        None,
        false,
    )
    .await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "cloak_bio_search_research",
        "cloak_bio_get_project",
        "cloak_bio_research",
        "cloak_bio_get_research_result",
        "cloak_bio_stage_openlabs_post",
        "cloak_bio_propose_openlabs_post",
        "cloak_bio_list_launches",
        "cloak_bio_propose_launch_action",
        "cloak_mol_list_labs",
        "cloak_mol_get_lab",
        "cloak_mol_list_files",
        "cloak_mol_stage_upload",
        "cloak_mol_propose_upload",
        "cloak_mol_get_provenance",
        "cloak_mol_propose_role_change",
        "cloak_mol_get_tokenization",
        "cloak_mol_propose_tokenization",
        "cloak_science_list_ops",
        "cloak_science_get_op",
        "cloak_science_reconcile_op",
        "cloak_notebook_list",
        "cloak_notebook_create",
        "cloak_notebook_propose_cell_edit",
        "cloak_notebook_run_cells",
        "cloak_notebook_export",
        "cloak_notebook_publish_proposal",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
    }

    // 2. PermissionCenter denies unapproved callers on both Bio/Molecule and Notebook tools.
    for tool in [
        "cloak_bio_search_research",
        "cloak_bio_stage_openlabs_post",
        "cloak_mol_list_labs",
        "cloak_mol_get_provenance",
        "cloak_mol_get_tokenization",
        "cloak_mol_propose_tokenization",
        "cloak_notebook_list",
        "cloak_notebook_create",
        "cloak_notebook_publish_proposal",
    ] {
        let denied = call_mcp(&deny_b, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":{"query":"x","title":"T","body":"B","labId":"mol-local-draft-lab"}}}), None, false).await;
        assert_eq!(
            denied["error"]["data"]["code"],
            json!("permission_denied"),
            "{tool} bypassed PermissionCenter"
        );
    }

    // 2b. Legal acceptance via cloak_mol_propose_tokenization fails closed with legal_non_delegable.
    let legal_err = call_mcp(&allow_b, json!({
        "jsonrpc":"2.0","id":22,"method":"tools/call",
        "params":{"name":"cloak_mol_propose_tokenization","arguments":{"labId":"mol-local-draft-lab","acceptLegalTerms":true}}
    }), None, false).await;
    assert_eq!(
        legal_err["error"]["data"]["code"],
        json!("legal_non_delegable")
    );

    // 3. Scientific safety boundary enforced end-to-end over JSON-RPC.
    let unsafe_res = call_mcp(&allow_b, json!({
        "jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name":"cloak_bio_research","arguments":{"question":"Run binder design for receptor Y","queryKind":"papers"}}
    }), None, false).await;
    assert_eq!(
        unsafe_res["error"]["data"]["code"],
        json!("scientific_safety_boundary_violation")
    );

    // 4. Create notebook over MCP -> defaults to SourceOnly -> run fails closed.
    let nb = call_mcp(&allow_b, json!({
        "jsonrpc":"2.0","id":4,"method":"tools/call",
        "params":{"name":"cloak_notebook_create","arguments":{"title":"MCP Analysis","origin":"bio"}}
    }), None, false).await;
    let doc_id = nb["result"]["structuredContent"]["notebook"]["documentId"]
        .as_str()
        .unwrap()
        .to_string();
    let run_err = call_mcp(
        &allow_b,
        json!({
            "jsonrpc":"2.0","id":5,"method":"tools/call",
            "params":{"name":"cloak_notebook_run_cells","arguments":{"documentId":doc_id}}
        }),
        None,
        false,
    )
    .await;
    assert_eq!(run_err["error"]["data"]["code"], json!("approval_required"));

    // 5. Remote MCP lease fails closed under LocalOnly, and under PrivateCloud blocks host sourcePath.
    let lease_out = create_remote_mcp_lease(
        dir.path(),
        8742,
        &RemoteMcpLeaseOptions {
            label: "Cloud Sci".into(),
            allow_bio_propose: true,
            allow_notebook_read: true,
            ..Default::default()
        },
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let valid = validate_remote_mcp_token(
        dir.path(),
        &lease_out.one_time_token,
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let local_remote_blocked = call_mcp(&allow_b, json!({
        "jsonrpc":"2.0","id":60,"method":"tools/call",
        "params":{"name":"cloak_mol_stage_upload","arguments":{"labId":"mol-local-draft-lab","fileName":"x.txt","sourcePath":"/etc/hosts"}}
    }), Some(&valid.allowed_tools), true).await;
    assert_eq!(
        local_remote_blocked["error"]["data"]["code"],
        json!("network_gate_blocked")
    );

    let cloud_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: true,
        profile: SecurityProfile::PrivateCloud,
        offline: false,
    });
    let remote_path_err = call_mcp(&cloud_b, json!({
        "jsonrpc":"2.0","id":6,"method":"tools/call",
        "params":{"name":"cloak_mol_stage_upload","arguments":{"labId":"mol-local-draft-lab","fileName":"x.txt","sourcePath":"/etc/hosts"}}
    }), Some(&valid.allowed_tools), true).await;
    assert_eq!(
        remote_path_err["error"]["data"]["code"],
        json!("remote_host_path_forbidden")
    );

    // Remote lease with allow_notebook_read ONLY cannot call cloak_notebook_create or cloak_notebook_publish_proposal.
    let remote_nb_forbidden = call_mcp(
        &cloud_b,
        json!({
            "jsonrpc":"2.0","id":7,"method":"tools/call",
            "params":{"name":"cloak_notebook_create","arguments":{"title":"Blocked"}}
        }),
        Some(&valid.allowed_tools),
        true,
    )
    .await;
    assert_eq!(
        remote_nb_forbidden["error"]["data"]["code"],
        json!("remote_mcp_tool_forbidden")
    );
    let remote_pub_forbidden = call_mcp(&cloud_b, json!({
        "jsonrpc":"2.0","id":70,"method":"tools/call",
        "params":{"name":"cloak_notebook_publish_proposal","arguments":{"documentId":doc_id,"hubUrl":"https://hub.lab.example"}}
    }), Some(&valid.allowed_tools), true).await;
    assert_eq!(
        remote_pub_forbidden["error"]["data"]["code"],
        json!("remote_mcp_tool_forbidden")
    );
    // Local call without independent `publish: true` permission fails closed with approval_required.
    let local_pub_denied = call_mcp(&cloud_b, json!({
        "jsonrpc":"2.0","id":71,"method":"tools/call",
        "params":{"name":"cloak_notebook_publish_proposal","arguments":{"documentId":doc_id,"hubUrl":"https://hub.lab.example"}}
    }), None, false).await;
    assert_eq!(
        local_pub_denied["error"]["data"]["code"],
        json!("approval_required")
    );

    // Remote read-only bio lease can read tokenization/provenance/launches but cannot propose OpenLabs posts.
    let read_lease = create_remote_mcp_lease(
        dir.path(),
        8742,
        &RemoteMcpLeaseOptions {
            label: "Bio Reader".into(),
            allow_bio_read: true,
            ..Default::default()
        },
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let read_valid = validate_remote_mcp_token(
        dir.path(),
        &read_lease.one_time_token,
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let tok_ok = call_mcp(
        &cloud_b,
        json!({
            "jsonrpc":"2.0","id":8,"method":"tools/call",
            "params":{"name":"cloak_mol_get_tokenization","arguments":{}}
        }),
        Some(&read_valid.allowed_tools),
        true,
    )
    .await;
    assert!(
        tok_ok["result"]["structuredContent"]["inspections"]
            .as_array()
            .is_some_and(|a| a.len() == 3)
    );
    let draft_forbidden = call_mcp(
        &cloud_b,
        json!({
            "jsonrpc":"2.0","id":9,"method":"tools/call",
            "params":{"name":"cloak_bio_stage_openlabs_post","arguments":{"title":"T","body":"B"}}
        }),
        Some(&read_valid.allowed_tools),
        true,
    )
    .await;
    assert_eq!(
        draft_forbidden["error"]["data"]["code"],
        json!("remote_mcp_tool_forbidden")
    );
}

#[tokio::test]
async fn watchdog_p0_strict_offline_session_blocks_bio_research_and_networked_notebook_mcp() {
    let dir = tempdir().unwrap();
    // Create a LocalTrusted notebook with UserApproved network + Drive agent permission while online.
    let mut svc = NotebookService::open(dir.path()).unwrap();
    let doc = svc
        .create("Networked NB", NotebookConsumerOrigin::Bio, vec![], None)
        .unwrap();
    svc.set_trust_and_runtime(
        &doc.document_id,
        NotebookTrustLevel::LocalTrusted,
        NotebookRuntimeKind::LocalPython,
        NotebookNetworkPolicy::UserApproved,
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    svc.set_agent_permission(
        &doc.document_id,
        NotebookPermission::from_preset(NotebookAgentPolicyPreset::Drive, None),
    )
    .unwrap();

    // Now enforce strict offline session even while profile is PrivateCloud.
    let offline_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: true,
        profile: SecurityProfile::PrivateCloud,
        offline: true,
    });
    let bio_res = call_mcp(&offline_b, json!({
        "jsonrpc":"2.0","id":10,"method":"tools/call",
        "params":{"name":"cloak_bio_research","arguments":{"question":"Summarize published aging papers","queryKind":"papers"}}
    }), None, false).await;
    assert_eq!(
        bio_res["error"]["data"]["code"],
        json!("network_gate_blocked")
    );

    let nb_run = call_mcp(&offline_b, json!({
        "jsonrpc":"2.0","id":11,"method":"tools/call",
        "params":{"name":"cloak_notebook_run_cells","arguments":{"documentId":doc.document_id,"cellIds":["cell-2"]}}
    }), None, false).await;
    assert_eq!(
        nb_run["error"]["data"]["code"],
        json!("network_gate_blocked")
    );
}
