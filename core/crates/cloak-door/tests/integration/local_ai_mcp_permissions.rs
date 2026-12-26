use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::to_bytes;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCheckOutcome,
    ProjectProfile, SecurityProfile,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    handle_mcp_jsonrpc,
};
use cloak_door::server::BoxFuture;
use serde_json::{Value, json};
use uuid::Uuid;

struct ScopedBackend {
    dir: PathBuf,
    allowed: HashSet<ContextPermissionScope>,
    profile: SecurityProfile,
    offline: bool,
    requested: Mutex<Vec<ContextPermissionScope>>,
}

impl ContextBackend for ScopedBackend {
    fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> PermissionCheckOutcome {
        PermissionCheckOutcome::NeedsPrompt
    }
    fn prompt_user<'a>(
        &'a self,
        _: Uuid,
        _: &'a str,
        scope: ContextPermissionScope,
        _: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision> {
        self.requested.lock().unwrap().push(scope);
        let allowed = self.allowed.contains(&scope);
        Box::pin(async move {
            ContextPermissionDecision { allowed, duration: None, allowed_profile_categories: vec![] }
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

async fn call_mcp(b: &Arc<dyn ContextBackend>, body: Value) -> Value {
    let resp = handle_mcp_jsonrpc(b, Uuid::nil(), "test-agent", body.to_string().as_bytes()).await;
    serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn sm22_local_ai_mcp_tools_enforce_permission_center_and_live_security_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let denied = Arc::new(ScopedBackend {
        dir: tmp.path().to_path_buf(),
        allowed: HashSet::new(),
        profile: SecurityProfile::AnonCloud,
        offline: false,
        requested: Mutex::new(Vec::new()),
    });
    let denied_dyn: Arc<dyn ContextBackend> = denied.clone();

    let gated_calls = [
        ("cloak_models_matrix", json!({})),
        ("cloak_models_adopt_scan", json!({})),
        ("cloak_models_adopt_scan", json!({"adoptPath": "/etc/passwd"})),
        ("cloak_sessions_import_scrub", json!({})),
        ("cloak_kv_cache_inspect", json!({})),
        ("cloak_lora_plan_or_propose", json!({"action": "list"})),
        ("cloak_lora_plan_or_propose", json!({"action": "propose", "spec": {}})),
        ("cloak_speculative_check", json!({"targetPath": "/etc/passwd", "draftPath": "/etc/passwd"})),
        ("cloak_speculative_check", json!({"baselineTps": 40.0, "draftTps": 55.0})),
        ("cloak_routines_manage", json!({"action": "list"})),
        ("cloak_routines_manage", json!({
            "action": "upsert",
            "routine": {"id": "r1", "title": "Nightly", "scheduleCron": "0 8 * * *", "prompt": "hi", "allowWebResearch": true, "enabled": true}
        })),
    ];

    for (idx, (tool, arguments)) in gated_calls.iter().enumerate() {
        let resp = call_mcp(
            &denied_dyn,
            json!({"jsonrpc": "2.0", "id": idx + 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}}),
        ).await;
        assert_eq!(
            resp["error"]["data"]["code"],
            json!("permission_denied"),
            "tool {tool} bypassed PermissionCenter"
        );
    }
    assert!(!tmp.path().join("local-routines.json").exists());
    assert!(!tmp.path().join("lora-jobs.json").exists());
    {
        let seen_scopes = denied.requested.lock().unwrap();
        for expected in [
            ContextPermissionScope::ReadProjects,
            ContextPermissionScope::ReadLibraryFiles,
            ContextPermissionScope::ReadMemory,
            ContextPermissionScope::WriteDrafts,
        ] {
            assert!(seen_scopes.contains(&expected), "expected scope {expected:?} to be requested");
        }
    }

    // Stateless metadata preview remains accessible without private scopes.
    let desc = call_mcp(
        &denied_dyn,
        json!({"jsonrpc": "2.0", "id": 50, "method": "tools/call", "params": {"name": "cloak_regents_describe", "arguments": {}}}),
    ).await;
    assert!(desc.get("error").is_none(), "expected cloak_regents_describe to succeed: {desc}");

    // Live SecurityProfile::AnonCloud flows into cloak_routines_manage plan (not hardcoded LocalOnly).
    let granted: Arc<dyn ContextBackend> = Arc::new(ScopedBackend {
        dir: tmp.path().to_path_buf(),
        allowed: HashSet::from([ContextPermissionScope::ReadProjects, ContextPermissionScope::WriteDrafts]),
        profile: SecurityProfile::AnonCloud,
        offline: false,
        requested: Mutex::new(Vec::new()),
    });
    let upsert = call_mcp(
        &granted,
        json!({
            "jsonrpc": "2.0",
            "id": 60,
            "method": "tools/call",
            "params": {
                "name": "cloak_routines_manage",
                "arguments": {
                    "action": "upsert",
                    "routine": {"id": "r1", "title": "Nightly", "scheduleCron": "0 8 * * *", "prompt": "Summarize alice@example.com", "allowWebResearch": true, "enabled": true}
                }
            }
        }),
    ).await;
    assert!(upsert.get("error").is_none(), "expected authorized upsert to succeed: {upsert}");

    let plan = call_mcp(
        &granted,
        json!({
            "jsonrpc": "2.0",
            "id": 61,
            "method": "tools/call",
            "params": {"name": "cloak_routines_manage", "arguments": {"action": "plan", "id": "r1"}}
        }),
    ).await;
    assert_eq!(plan["result"]["structuredContent"]["webSearchAllowed"], json!(true));
    assert_eq!(plan["result"]["structuredContent"]["routeViaTor"], json!(true));

    // Strict Offline clamps even AnonCloud routines to LocalOnly.
    let offline_granted: Arc<dyn ContextBackend> = Arc::new(ScopedBackend {
        dir: tmp.path().to_path_buf(),
        allowed: HashSet::from([ContextPermissionScope::ReadProjects]),
        profile: SecurityProfile::AnonCloud,
        offline: true,
        requested: Mutex::new(Vec::new()),
    });
    let offline_plan = call_mcp(
        &offline_granted,
        json!({
            "jsonrpc": "2.0",
            "id": 62,
            "method": "tools/call",
            "params": {"name": "cloak_routines_manage", "arguments": {"action": "plan", "id": "r1"}}
        }),
    ).await;
    assert_eq!(offline_plan["result"]["structuredContent"]["webSearchAllowed"], json!(false));
    assert_eq!(offline_plan["result"]["structuredContent"]["routeViaTor"], json!(false));
}
