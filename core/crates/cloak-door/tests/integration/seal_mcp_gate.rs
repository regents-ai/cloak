use std::path::PathBuf;
use std::sync::Arc;

use axum::body::to_bytes;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCheckOutcome,
    ProjectProfile, SecurityProfile,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    capabilities_json, handle_mcp_jsonrpc, handle_mcp_jsonrpc_scoped,
};
use cloak_door::server::BoxFuture;
use serde_json::{Value, json};
use tempfile::tempdir;
use uuid::Uuid;

const SEAL_MCP_TOOLS: &[&str] = &[
    "cloak_seal_registry",
    "cloak_seal_validate_address",
    "cloak_seal_draft_review",
];

// Official upstream SPEC §4.13 valid test vector ("abandon ... art" synthetic account, zero funds).
const VALID_SEAL_ADDR: &str = "SEAL_AMMrbCLypqOBCipoVJeNLbPaNDTGnuCjbLDtVoXFXEebLFUOYDGxellJGVbtUewSCxeCCHDPhPtqoBwoIPYcdkRcmuSTgnqrpomURUoIAwVBqtONXayzkMvLKgVPDqiGITFNyhCIQNfCPyHIIZvgBaOWbmDyFwZgAtEASfxNgnRnmLfnvuUGJmtBsnbvGZEkTJHNxSXdDFTSkBtjObVMKqSXzAVhJljiaXsXOrMmHypmvfGzWwFvgLMyHyMMfwGGnYNhMfhgpiibLOZflhpQyTtFXmGAPJwgRyZJHOcqOlTuKfSBeqntEOHhQKvKFyRmPIlVWhRqRYKArNYyuPLSHvMXDsRQivYXqAdTRwALTfUpjMvQcDMAgSSrYvmrUvvgIGEmRwDscTMhfQZDPBynpmmJkcBhgCHbhRWpRmrWgroWrzOutrgWnKWnVmbovujGrfDCokrWnFLCMfRfxzvffeAXNXXqzDefVlIoMFwTUWIGAeuHRUieGtCXBgWgaHIwwGNCayaxHKWXIntiWYQDIUGnefrnSOyBPCpBnnAFGDrUmMjLXOGQpdvrrwKkbcxboaiuSPZqCXWdSkImvVwfvwJVCxMgBkPDNHCWufstPFhiHePMQNRNVAMelbLlpIiPKsigLbcxkJEddFjMExukZeHROvXCFBZgdRyRLRUZNvtsfIMWWxBoCgHaTXJvWYlhwunCZFRhTMzFKviUFzuuWAWVcOCmusaqvAsiURknDsMOhaTkbvgpwMUmVjZZPaRkDUOeytFYoeiQSuiuZhkhSmEzJEEpWUsvYdixVUtuZlLxyhpWhsYOAgJyFZUuZIPLTEtvXHqkAtcoQnscuhVbjCCbbwIFOmBWntgoCLTzQTsrwhGNTYXJRxEDzINYGxEtVvNoAebSYDUQurHelZUoVDtHNsdSATwLsMBJzcplLXewWEGQSPEJwLBIOlKnRBXwNSDSAnZFjMFdaOmlCtlfKuJwciqYNLZAPNjQbNksXMsRaIUiPiKyRoFvyquxITEppqdmciPtipFmAOYTFlEMJfVOjjHWcFsiBZbXNOzZIKhMZbFjzTFNYaTGElRjpoNnKtFxrCeYruelZNohPqKyxNTzplLDwVoTSYXbIcjAFVKynnFyVRbxUoNdWzMtHGJvjCoKhrkkVnGvKGrGRaKibCKbNNEsDyRSveppOuWbYSbQcyGkOzyBlUQcVcDYzJbKbMbaEQzfRbNDAKNMmYOeHUYQLtxuyYIuZWVRNFMVqWFNGnIQMynFWPBuKsWVfLDqZiNOxzjnPDFDhJvMDgDtKiShAceusIKOiBmQWkVrOFZYZRJTsVZrWfrTNvIlGEktylgjHUIrZCbrlTxSNmCgBSWcTEMlKbCOnkYODrZFXuHTPFDEJcEKQTGHSyBtfZdUpXRsrLcTWQPIRjIduJYadvGTfWTjkzcNDDgVFHEPVDZgqudugHGNIENJpYsCUXXefSXeSOXqUNYKnJzYkXXWgWkGyDcxFoRtwIVXDYAvfMjyLXyjHqBhVVgFwePmelzStnsvZoygDrZtHjNrTkPNJhpxYBzLAgumNXRkNrdjedhoFRxEmzYESDZdWLjcPNKsZOylusEyxkClYGNShVnPXebRLSoMOnHZBMtedawUUeAcvniVUbHVIvRJzzSBMGqDfzHviXKvRmGCNzwiGiUjWCfPEhFODfYIwEwCMxLvVFMNOENcFlfXKncePWhkICskhbJBiUsRbnJUMbkXlJnidmCDy";

struct SealMcpBackend {
    dir: PathBuf,
    allow: bool,
}

impl ContextBackend for SealMcpBackend {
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
        Some((SecurityProfile::LocalOnly, None, None))
    }
    fn offline_session_enforced(&self) -> bool {
        true
    }
}

async fn call_mcp(b: &Arc<dyn ContextBackend>, body: Value, allow: Option<&[String]>) -> Value {
    let resp = match allow {
        Some(a) => {
            handle_mcp_jsonrpc_scoped(
                b,
                Uuid::nil(),
                "agent",
                body.to_string().as_bytes(),
                Some(a),
                false,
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
async fn seal_mcp_tools_available_locally_enforce_scopes_and_block_remote_bridge() {
    let caps = capabilities_json();
    let cap_tools = caps["mcpTools"].as_array().unwrap();
    for tool in SEAL_MCP_TOOLS {
        assert!(
            cap_tools.iter().any(|v| v == &json!(tool)),
            "capabilities must include {tool}"
        );
    }

    let dir = tempdir().unwrap();
    let allow_b: Arc<dyn ContextBackend> = Arc::new(SealMcpBackend {
        dir: dir.path().to_path_buf(),
        allow: true,
    });
    let deny_b: Arc<dyn ContextBackend> = Arc::new(SealMcpBackend {
        dir: dir.path().to_path_buf(),
        allow: false,
    });

    let list = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        None,
    )
    .await;
    let listed: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for tool in SEAL_MCP_TOOLS {
        assert!(listed.contains(tool), "tools/list must include {tool}");
    }

    // Remote MCP Bridge leases must NEVER list or invoke local-only SEAL tools.
    let remote_allow: Vec<String> = SEAL_MCP_TOOLS.iter().map(|s| s.to_string()).collect();
    let remote_list = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        Some(&remote_allow),
    )
    .await;
    assert!(
        remote_list["result"]["tools"]
            .as_array()
            .unwrap()
            .is_empty(),
        "Remote MCP must never expose local-only SEAL tools"
    );
    let remote_call = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cloak_seal_registry","arguments":{}}}),
        Some(&remote_allow),
    )
    .await;
    assert!(remote_call["error"].is_object());

    // Scope denial blocks cloak_seal_registry.
    let denied = call_mcp(
        &deny_b,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cloak_seal_registry","arguments":{}}}),
        None,
    )
    .await;
    assert!(denied["error"].is_object());

    // Allowed cloak_seal_registry returns Sepolia pins with mainnet locked off.
    let reg = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cloak_seal_registry","arguments":{}}}),
        None,
    )
    .await;
    let reg_text = reg["result"]["content"][0]["text"].as_str().unwrap();
    let reg_val: Value = serde_json::from_str(reg_text).unwrap();
    assert_eq!(reg_val["chainId"], 11_155_111);
    assert_eq!(reg_val["mainnetAudited"], false);

    // cloak_seal_validate_address accepts SPEC §4.13 vector and rejects truncated addresses.
    let valid = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"cloak_seal_validate_address","arguments":{"address": VALID_SEAL_ADDR}}}),
        None,
    )
    .await;
    let valid_text = valid["result"]["content"][0]["text"].as_str().unwrap();
    let valid_val: Value = serde_json::from_str(valid_text).unwrap();
    assert_eq!(valid_val["length"], 1758);
    assert_eq!(valid_val["suite"], 2);

    let bad = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"cloak_seal_validate_address","arguments":{"address":"SEAL_short"}}}),
        None,
    )
    .await;
    assert!(bad["error"].is_object());

    // cloak_seal_draft_review rejects missing recipient on send_reclaimable.
    let bad_draft = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"cloak_seal_draft_review","arguments":{"kind":"send_reclaimable"}}}),
        None,
    )
    .await;
    assert!(bad_draft["error"].is_object());
}
