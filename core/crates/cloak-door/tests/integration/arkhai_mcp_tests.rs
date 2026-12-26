use std::path::PathBuf;
use std::sync::Arc;

use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCheckOutcome,
    ProjectProfile, RemoteMcpLeaseOptions, SecurityProfile, create_remote_mcp_lease,
    validate_remote_mcp_token,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    handle_mcp_jsonrpc_scoped,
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
    tor_port: Option<u16>,
    user_md: String,
}

impl ContextBackend for TestBackend {
    fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> PermissionCheckOutcome {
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
            user_md: self.user_md.clone(),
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
        Some((self.profile, self.tor_port, None))
    }
    fn offline_session_enforced(&self) -> bool {
        self.offline
    }
}

async fn call_mcp(
    b: &Arc<dyn ContextBackend>,
    body: Value,
    allowed_tools: Option<&[String]>,
) -> Value {
    let bytes = serde_json::to_vec(&body).unwrap();
    let (resp, _) =
        handle_mcp_jsonrpc_scoped(b, Uuid::nil(), "Claude Code", &bytes, allowed_tools, false).await;
    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    serde_json::from_slice(&body_bytes).unwrap()
}

#[tokio::test]
async fn arkhai_mcp_tools_enforce_permissions_disclosure_remote_lease_and_no_autonomous_spend() {
    let dir = tempdir().unwrap();
    let allow_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: true,
        profile: SecurityProfile::AnonCloud,
        offline: false,
        tor_port: Some(9050),
        user_md: "confidential internal codename cobalt falcon delta vector project notes".into(),
    });
    let deny_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: false,
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        tor_port: None,
        user_md: String::new(),
    });

    // 1. tools/list AND REST capabilities_json() both advertise all 6 cloak_arkhai_* tools (incl. Phase 4B live listings).
    let listed = call_mcp(&allow_b, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), None).await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    let cap_tools: Vec<String> = cloak_door::context_api::capabilities_json()["mcpTools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    for expected in [
        "cloak_arkhai_compare_quotes",
        "cloak_arkhai_route_intent",
        "cloak_arkhai_propose_deal",
        "cloak_arkhai_verify_hardware",
        "cloak_arkhai_deal_status",
        "cloak_arkhai_fetch_live_listings",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
        assert!(cap_tools.iter().any(|t| t == expected), "missing capability {expected}");
    }

    // 2. PermissionCenter denial blocks all Arkhai tools.
    for tool in ["cloak_arkhai_deal_status", "cloak_arkhai_propose_deal"] {
        let denied = call_mcp(
            &deny_b,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":{}}}),
            None,
        )
        .await;
        assert_eq!(denied["error"]["code"], json!(-32003), "{tool} should fail closed");
    }

    // 3. Propose deal blocks private corpus overlap from USER.md.
    let leak_err = call_mcp(
        &allow_b,
        json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{
                "name":"cloak_arkhai_propose_deal",
                "arguments":{
                    "reference":"gpu-west-1","gpu":"H200","gpuCount":1,"hours":2,"hourlyVmCents":320,
                    "rationale":"Running confidential internal codename cobalt falcon delta vector project notes"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(leak_err["error"]["data"]["code"], json!("disclosure_blocked"));

    // 4. Clean propose_deal queues for Touch ID with fundsAuthorized: false.
    let proposed = call_mcp(
        &allow_b,
        json!({
            "jsonrpc":"2.0","id":4,"method":"tools/call",
            "params":{
                "name":"cloak_arkhai_propose_deal",
                "arguments":{
                    "reference":"gpu-west-1","gpu":"H200","gpuCount":2,"hours":4,"hourlyVmCents":640,"feesCents":100,
                    "rationale":"Best all-in fixed-term H200 quote under cap."
                }
            }
        }),
        None,
    )
    .await;
    let sc = &proposed["result"]["structuredContent"];
    assert_eq!(sc["ownerApprovalRequired"], json!(true));
    assert_eq!(sc["fundsAuthorized"], json!(false));
    assert_eq!(sc["proposal"]["status"], json!("pendingOwnerApproval"));
    assert_eq!(sc["proposal"]["approvalBindingV3"]["schemaVersion"], json!(3));
    assert_eq!(sc["proposal"]["approvalBindingV3"]["operationKind"], json!("arkhai.propose_deal"));
    assert!(sc["proposal"]["approvalBindingSha256"].as_str().unwrap_or("").starts_with("sha256:"));
    assert!(sc["nextStep"].as_str().unwrap_or("").contains("Agents"));

    // 5. deal_status reflects pending proposal, exposes actionGraph guidance, and contains no wallet balance fields.
    let status = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cloak_arkhai_deal_status","arguments":{}}}),
        None,
    )
    .await;
    let status_sc = &status["result"]["structuredContent"];
    assert_eq!(status_sc["pendingProposalCount"], json!(1));
    assert!(status_sc.get("walletBalance").is_none());
    assert!(status_sc.get("walletAddress").is_none());
    assert_eq!(status_sc["actionGraph"]["stage"], json!("reviewProposals"));
    assert!(status_sc["actionGraph"]["availableAgentTools"].as_array().unwrap().iter().any(|v| v == "cloak_arkhai_compare_quotes"));
    assert!(status_sc["actionGraph"]["blockedAgentTools"].as_array().unwrap().iter().any(|v| v["code"] == "cloak_arkhai_fetch_live_listings"));

    // 6. Remote MCP lease fails closed under AnonCloud (P1-2c) and enforces read-only scope under PrivateCloud.
    let lease = create_remote_mcp_lease(
        dir.path(),
        8742,
        &RemoteMcpLeaseOptions {
            label: "Remote Arkhai Reader".into(),
            allow_context_read: false,
            allow_arkhai_read: true,
            allow_arkhai_propose: false,
            ..Default::default()
        },
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let valid = validate_remote_mcp_token(
        dir.path(),
        &lease.one_time_token,
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let anon_remote = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"cloak_arkhai_deal_status","arguments":{}}}),
        Some(&valid.allowed_tools),
    )
    .await;
    assert_eq!(anon_remote["error"]["data"]["code"], json!("network_gate_blocked"));

    let priv_b: Arc<dyn ContextBackend> = Arc::new(TestBackend {
        dir: dir.path().to_path_buf(),
        allow: true,
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        tor_port: None,
        user_md: String::new(),
    });
    let allowed_status = call_mcp(
        &priv_b,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"cloak_arkhai_deal_status","arguments":{}}}),
        Some(&valid.allowed_tools),
    )
    .await;
    assert!(allowed_status.get("result").is_some());

    let blocked_propose = call_mcp(
        &priv_b,
        json!({
            "jsonrpc":"2.0","id":8,"method":"tools/call",
            "params":{"name":"cloak_arkhai_propose_deal","arguments":{"reference":"r","gpu":"H200","gpuCount":1,"hours":1,"hourlyVmCents":300}}
        }),
        Some(&valid.allowed_tools),
    )
    .await;
    assert_eq!(blocked_propose["error"]["data"]["code"], json!("remote_mcp_tool_forbidden"));
}
