use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::to_bytes;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCheckOutcome,
    PermissionDuration, ProjectProfile, SecurityProfile,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    capabilities_json, handle_mcp_jsonrpc, handle_mcp_jsonrpc_scoped,
};
use cloak_door::server::BoxFuture;
use serde_json::{Value, json};
use uuid::Uuid;

struct MockContextBackend {
    dir: PathBuf,
    profile: SecurityProfile,
    offline: bool,
}

impl ContextBackend for MockContextBackend {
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
        Box::pin(async {
            ContextPermissionDecision {
                allowed: true,
                duration: Some(PermissionDuration::Once),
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
    fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> { vec![] }
    fn read_memory(&self) -> ContextMemorySnapshot {
        ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() }
    }
    fn read_projects(&self) -> Vec<ProjectProfile> { vec![] }
    fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> { vec![] }
    fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
        Some((self.profile, None, None))
    }
    fn offline_session_enforced(&self) -> bool { self.offline }
}

async fn decode(resp: axum::response::Response) -> Value {
    serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn capabilities_mcp_tools_matches_tools_list_with_zero_duplicates_or_drift() {
    let tmp = tempfile::tempdir().unwrap();
    let backend: Arc<dyn ContextBackend> = Arc::new(MockContextBackend {
        dir: tmp.path().to_path_buf(),
        profile: SecurityProfile::LocalOnly,
        offline: false,
    });
    let caps = capabilities_json();
    let cap_names: Vec<String> = caps["mcpTools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let cap_set: BTreeSet<String> = cap_names.iter().cloned().collect();
    assert_eq!(cap_names.len(), cap_set.len(), "capabilities_json contains duplicate MCP tool names");

    let list_body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let list_val = decode(handle_mcp_jsonrpc(&backend, Uuid::nil(), "test", list_body.as_bytes()).await).await;
    let list_names: Vec<String> = list_val["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    let list_set: BTreeSet<String> = list_names.iter().cloned().collect();
    assert_eq!(list_names.len(), list_set.len(), "tools/list contains duplicate MCP tool names");
    assert_eq!(cap_set, list_set, "capabilities_json() drifted from MCP tools/list");
}

#[tokio::test]
async fn remote_domain_dispatch_fails_closed_when_posture_is_not_private_cloud() {
    let tmp = tempfile::tempdir().unwrap();
    let local_backend: Arc<dyn ContextBackend> = Arc::new(MockContextBackend {
        dir: tmp.path().to_path_buf(),
        profile: SecurityProfile::LocalOnly,
        offline: false,
    });
    let allow = vec!["cloak_mol_list_labs".to_string()];
    let req = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {"name": "cloak_mol_list_labs", "arguments": {}}
    })
    .to_string();
    let (resp, _) = handle_mcp_jsonrpc_scoped(
        &local_backend,
        Uuid::new_v4(),
        "[Remote Agent]",
        req.as_bytes(),
        Some(&allow),
        true,
    )
    .await;
    let val = decode(resp).await;
    assert_eq!(val["error"]["data"]["code"], json!("network_gate_blocked"));

    // Under PrivateCloud (not offline), the exact same remote read tool succeeds cleanly via spawn_blocking.
    let cloud_backend: Arc<dyn ContextBackend> = Arc::new(MockContextBackend {
        dir: tmp.path().to_path_buf(),
        profile: SecurityProfile::PrivateCloud,
        offline: false,
    });
    let (ok_resp, _) = handle_mcp_jsonrpc_scoped(
        &cloud_backend,
        Uuid::new_v4(),
        "[Remote Agent]",
        req.as_bytes(),
        Some(&allow),
        true,
    )
    .await;
    let ok_val = decode(ok_resp).await;
    assert!(ok_val["result"]["structuredContent"]["labs"].is_array());
}

#[tokio::test]
async fn remote_taskmarket_mcp_fails_closed_under_local_anon_and_offline_postures() {
    let tmp = tempfile::tempdir().unwrap();
    let allow = vec!["cloak_tm_status".to_string()];
    let req = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {"name": "cloak_tm_status", "arguments": {}}
    })
    .to_string();

    for (profile, offline) in [
        (SecurityProfile::LocalOnly, false),
        (SecurityProfile::AnonCloud, false),
        (SecurityProfile::PrivateCloud, true),
    ] {
        let backend: Arc<dyn ContextBackend> = Arc::new(MockContextBackend {
            dir: tmp.path().to_path_buf(),
            profile,
            offline,
        });
        let (resp, _) = handle_mcp_jsonrpc_scoped(
            &backend,
            Uuid::new_v4(),
            "[Remote Agent]",
            req.as_bytes(),
            Some(&allow),
            true,
        )
        .await;
        let val = decode(resp).await;
        assert_eq!(
            val["error"]["data"]["code"],
            json!("network_gate_blocked"),
            "expected remote cloak_tm_status blocked for ({profile:?}, offline={offline})"
        );
    }
}
