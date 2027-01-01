//! Harness-agnostic Permissioned Remote-to-Desktop MCP Leases for Cloud & Remote Agents,
//! plus loopback-safe stdio-to-HTTP JSON-RPC forwarding (`cloak mcp-bridge`).
use std::collections::BTreeMap;
use std::fs; use std::path::{Path, PathBuf};
use chrono::{DateTime, Duration, Utc}; use rand::RngCore; use serde::{Deserialize, Serialize};
use serde_json::json; use uuid::Uuid;
use crate::agents::AgentError; use crate::app_platform::{DomainGrant, domain_mcp_registry, is_registered_remote_safe_tool}; use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile; use crate::state::{constant_time_eq, hash_api_key}; use crate::storage;

pub const CLOAK_SESSION_AFFINITY_HEADER: &str = "X-Cloak-Session-Id";
pub const CLOAK_TASK_ID_HEADER: &str = "X-Cloak-Task-Id";
pub const REMOTE_MCP_TOKEN_PREFIX: &str = "cloak-rmcp-";
pub const MAX_ACTIVE_REMOTE_MCP_LEASES: usize = 32;
const MAX_MCP_BRIDGE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const REMOTE_MCP_CONTEXT_TOOLS: &[&str] = &[
    "cloak_get_profile",
    "cloak_search_library",
    "cloak_get_projects",
    "cloak_get_memory",
    "cloak_write_draft",
    "cloak_pack_get",
    "cloak_pack_list_handoffs",
];
pub const REMOTE_MCP_TASKMARKET_READ_TOOLS: &[&str] = &[
    "cloak_tm_status",
    "cloak_tm_list_tasks",
    "cloak_tm_get_task",
    "cloak_tm_list_submissions",
    "cloak_tm_list_ops",
    "cloak_tm_get_op",
    "cloak_tm_action_queue",
    "cloak_tm_poll_events",
    "cloak_tm_search_playbooks",
    "cloak_tm_notify_match",
    "cloak_tm_entry_check",
    "cloak_tm_requester_stats",
    "cloak_tm_agent_profile",
    "cloak_tm_list_bids",
    "cloak_tm_list_pitches",
    "cloak_tm_my_work",
];
pub const REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS: &[&str] = &["cloak_tm_abstract_task", "cloak_tm_draft_task_request", "cloak_tm_register_holdout_suite", "cloak_tm_stage_and_check", "cloak_tm_inspect_submission", "cloak_tm_deabstract_submission", "cloak_tm_propose_action", "cloak_tm_reconcile_op", "cloak_tm_record_dead_end"];
pub const REMOTE_MCP_SCIENCE_READ_TOOLS: &[&str] = &[
    "cloak_bio_search_research",
    "cloak_bio_get_project",
    "cloak_bio_get_research_result",
    "cloak_bio_list_launches",
    "cloak_mol_list_labs",
    "cloak_mol_get_lab",
    "cloak_mol_list_files",
    "cloak_mol_get_provenance",
    "cloak_mol_get_tokenization",
    "cloak_science_list_ops",
    "cloak_science_get_op",
];
pub const REMOTE_MCP_SCIENCE_PROPOSE_TOOLS: &[&str] = &[
    "cloak_bio_research",
    "cloak_bio_stage_openlabs_post",
    "cloak_bio_propose_openlabs_post",
    "cloak_bio_propose_launch_action",
    "cloak_mol_stage_upload",
    "cloak_mol_propose_upload",
    "cloak_mol_propose_role_change",
    "cloak_mol_propose_tokenization",
    "cloak_science_reconcile_op",
];
pub const REMOTE_MCP_NOTEBOOK_READ_TOOLS: &[&str] = &["cloak_notebook_list", "cloak_notebook_get", "cloak_notebook_get_cells", "cloak_notebook_get_outputs"];
pub const REMOTE_MCP_NOTEBOOK_PROPOSE_TOOLS: &[&str] = &[
    "cloak_notebook_create",
    "cloak_notebook_propose_cell_edit",
    "cloak_notebook_export",
    "cloak_notebook_publish_proposal",
];
pub const REMOTE_MCP_ARKHAI_READ_TOOLS: &[&str] = &["cloak_arkhai_compare_quotes", "cloak_arkhai_route_intent", "cloak_arkhai_verify_hardware", "cloak_arkhai_deal_status"];
pub const REMOTE_MCP_ARKHAI_PROPOSE_TOOLS: &[&str] = &["cloak_arkhai_propose_deal"];

pub fn is_remote_mcp_safe_tool(name: &str) -> bool {
    is_registered_remote_safe_tool(name)
}
fn default_ttl_minutes() -> u32 { 60 }
fn default_true() -> bool { true }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RemoteMcpLeaseOptions {
    pub label: String, #[serde(default = "default_ttl_minutes")] pub ttl_minutes: u32,
    #[serde(default = "default_true")] pub allow_context_read: bool, #[serde(default)] pub allow_memory: bool, #[serde(default)] pub allow_write_draft: bool,
    #[serde(default)] pub allow_taskmarket_read: bool, #[serde(default)] pub allow_taskmarket_propose: bool,
    #[serde(default)] pub allow_bio_read: bool, #[serde(default)] pub allow_bio_propose: bool,
    #[serde(default)] pub allow_notebook_read: bool, #[serde(default)] pub allow_notebook_propose: bool,
    #[serde(default)] pub allow_arkhai_read: bool, #[serde(default)] pub allow_arkhai_propose: bool,
    #[serde(default)] pub domain_grants: BTreeMap<String, DomainGrant>,
}
impl Default for RemoteMcpLeaseOptions {
    fn default() -> Self { Self { label: "Remote Agent".into(), ttl_minutes: 60, allow_context_read: true, allow_memory: false, allow_write_draft: false, allow_taskmarket_read: false, allow_taskmarket_propose: false, allow_bio_read: false, allow_bio_propose: false, allow_notebook_read: false, allow_notebook_propose: false, allow_arkhai_read: false, allow_arkhai_propose: false, domain_grants: BTreeMap::new() } }
}
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
struct StoredRemoteMcpLease {
    id: Uuid, label: String, token_sha256_hex: String, token_prefix: String, created_at: DateTime<Utc>, expires_at: DateTime<Utc>,
    revoked: bool, allowed_tools: Vec<String>, call_count: u64, secrets_redacted_count: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RemoteMcpLeaseSummary {
    pub id: String, pub label: String, pub token_prefix: String, pub created_at: String, pub expires_at: String,
    pub remaining_minutes: i64, pub allowed_tools: Vec<String>, pub call_count: u64, pub secrets_redacted_count: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RemoteMcpStatus { pub allowed_by_profile: bool, pub blocked_reason: Option<String>, pub active_leases: Vec<RemoteMcpLeaseSummary> }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RemoteMcpCreateOutcome {
    pub lease: RemoteMcpLeaseSummary, pub one_time_token: String, pub ssh_tunnel_command: String, pub tailscale_serve_command: String,
    pub remote_mcp_json_snippet: String, pub remote_hermes_yaml_snippet: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RemoteMcpValidated { pub lease_id: Uuid, pub label: String, pub allowed_tools: Vec<String> }

pub(crate) fn remote_mcp_store_path(data_dir: &Path) -> PathBuf { data_dir.join("remote_mcp_leases.json") }
fn legacy_remote_mcp_store_path(data_dir: &Path) -> PathBuf { data_dir.join("hermes_remote_mcp_leases.json") }
fn try_load_remote_mcp_leases(data_dir: &Path) -> Result<Vec<StoredRemoteMcpLease>, AgentError> {
    let primary = remote_mcp_store_path(data_dir);
    let legacy = legacy_remote_mcp_store_path(data_dir);
    let path = if primary.exists() {
        primary
    } else if legacy.exists() {
        legacy
    } else {
        return Ok(Vec::new());
    };
    let bytes = fs::read(path)?;
    let leases = serde_json::from_slice(&bytes)?;
    Ok(leases)
}
fn save_remote_mcp_leases(data_dir: &Path, leases: &[StoredRemoteMcpLease]) -> Result<(), AgentError> {
    storage::make_owner_only_dir(data_dir)?;
    storage::write_owner_only_atomically(&remote_mcp_store_path(data_dir), &serde_json::to_vec_pretty(leases)?)?;
    let legacy = legacy_remote_mcp_store_path(data_dir);
    if legacy.exists() { let _ = fs::remove_file(legacy); }
    Ok(())
}
fn remote_mcp_profile_block_reason(profile: SecurityProfile, offline_enforced: bool) -> Option<String> {
    if offline_enforced { return Some("Offline Session is active — Remote Desktop MCP Bridge is disabled.".into()); }
    if profile != SecurityProfile::PrivateCloud { return Some("Remote Desktop MCP leases require All modes (PrivateCloud). Switch Security Profile out of Local only or Anon only to bridge a remote or cloud agent.".into()); }
    None
}
fn summarize_lease(l: &StoredRemoteMcpLease, now: DateTime<Utc>) -> RemoteMcpLeaseSummary {
    RemoteMcpLeaseSummary {
        id: l.id.to_string(), label: l.label.clone(), token_prefix: l.token_prefix.clone(), created_at: l.created_at.to_rfc3339(),
        expires_at: l.expires_at.to_rfc3339(), remaining_minutes: (l.expires_at - now).num_minutes().max(0),
        allowed_tools: l.allowed_tools.clone(), call_count: l.call_count, secrets_redacted_count: l.secrets_redacted_count,
    }
}
pub fn remote_mcp_status(data_dir: &Path, profile: SecurityProfile, offline_enforced: bool) -> RemoteMcpStatus {
    let now = Utc::now();
    let mut blocked_reason = remote_mcp_profile_block_reason(profile, offline_enforced);
    let active_leases = match try_load_remote_mcp_leases(data_dir) {
        Ok(leases) => leases
            .into_iter()
            .filter(|l| !l.revoked && l.expires_at > now)
            .map(|l| summarize_lease(&l, now))
            .collect(),
        Err(_) => {
            if blocked_reason.is_none() {
                blocked_reason = Some(
                    "Remote MCP lease store is unreadable or corrupted. Fix or remove remote_mcp_leases.json before issuing new leases."
                        .into(),
                );
            }
            Vec::new()
        }
    };
    RemoteMcpStatus { allowed_by_profile: blocked_reason.is_none(), blocked_reason, active_leases }
}
pub fn create_remote_mcp_lease(data_dir: &Path, door_port: u16, opts: &RemoteMcpLeaseOptions, profile: SecurityProfile, offline_enforced: bool) -> Result<RemoteMcpCreateOutcome, AgentError> {
    if let Some(reason) = remote_mcp_profile_block_reason(profile, offline_enforced) { return Err(AgentError::Policy(reason)); }
    let clean_label = { let t = opts.label.trim(); if t.is_empty() { "Remote Agent".to_string() } else { t.chars().take(48).collect() } };
    let clamped_ttl = i64::from(opts.ttl_minutes.clamp(5, 480));
    let mut allowed_tools: Vec<String> = Vec::new();
    if opts.allow_context_read {
        allowed_tools.extend(
            ["cloak_get_profile", "cloak_search_library", "cloak_get_projects", "cloak_pack_get", "cloak_pack_list_handoffs"]
                .into_iter()
                .map(str::to_string),
        );
    }
    if opts.allow_memory { allowed_tools.push("cloak_get_memory".into()); }
    if opts.allow_write_draft { allowed_tools.push("cloak_write_draft".into()); }
    let mut effective_grants = opts.domain_grants.clone();
    let legacy_pairs = [
        ("taskmarket", opts.allow_taskmarket_read, opts.allow_taskmarket_propose),
        ("science", opts.allow_bio_read, opts.allow_bio_propose),
        ("notebooks", opts.allow_notebook_read, opts.allow_notebook_propose),
        ("arkhai", opts.allow_arkhai_read, opts.allow_arkhai_propose),
    ];
    for (domain, read, propose) in legacy_pairs {
        if read || propose {
            let entry = effective_grants.entry(domain.into()).or_default();
            entry.read |= read;
            entry.propose |= propose;
        }
    }
    for desc in domain_mcp_registry().iter().filter(|d| d.remote_safe) {
        if let Some(grant) = effective_grants.get(desc.domain_id) {
            if grant.read || grant.propose {
                allowed_tools.extend(desc.read_tools.iter().map(|s| (*s).to_string()));
            }
            if grant.propose && desc.remote_propose_safe {
                allowed_tools.extend(desc.propose_tools.iter().map(|s| (*s).to_string()));
            }
        }
    }
    if allowed_tools.is_empty() { return Err(AgentError::Policy("Remote MCP lease must enable at least one safe capability (context read, Taskmarket, Bio, Notebooks, or Arkhai).".into())); }
    let mut raw = [0u8; 32]; rand::thread_rng().fill_bytes(&mut raw);
    let one_time_token = format!("{REMOTE_MCP_TOKEN_PREFIX}{}", hex::encode(raw));
    let now = Utc::now(); let expires_at = now + Duration::minutes(clamped_ttl);
    let stored = StoredRemoteMcpLease {
        id: Uuid::new_v4(), label: clean_label, token_sha256_hex: hex::encode(hash_api_key(&one_time_token)),
        token_prefix: one_time_token.chars().take(18).collect(), created_at: now, expires_at, revoked: false, allowed_tools, call_count: 0, secrets_redacted_count: 0,
    };
    let store_path = remote_mcp_store_path(data_dir);
    storage::with_file_lock::<(), AgentError>(&store_path, || {
        let mut leases: Vec<StoredRemoteMcpLease> = try_load_remote_mcp_leases(data_dir)?
            .into_iter()
            .filter(|l| !l.revoked && l.expires_at > now)
            .collect();
        if leases.len() >= MAX_ACTIVE_REMOTE_MCP_LEASES {
            return Err(AgentError::Policy(format!("Active Remote MCP lease limit ({MAX_ACTIVE_REMOTE_MCP_LEASES}) reached. Revoke an unused lease first.")));
        }
        leases.push(stored.clone());
        save_remote_mcp_leases(data_dir, &leases)
    })?;
    let remote_port = door_port.saturating_add(1); let remote_url = format!("http://127.0.0.1:{remote_port}/v1/context/mcp");
    let ssh_tunnel_command = format!("ssh -N -o ExitOnForwardFailure=yes -R 127.0.0.1:{remote_port}:127.0.0.1:{door_port} <user>@<remote-host>");
    let tailscale_serve_command = format!("tailscale serve --https={remote_port} http://127.0.0.1:{door_port}/v1/context/mcp");
    let remote_mcp_json_snippet = serde_json::to_string_pretty(&json!({"mcpServers": {"cloak-desktop-vault": {"type": "http", "url": remote_url, "headers": {"Authorization": format!("Bearer {one_time_token}")}}}})).unwrap_or_default();
    let remote_hermes_yaml_snippet = [format!("# Remote Cloak Desktop Vault (MCP-only lease · expires {} · zero LLM spend authority)", expires_at.to_rfc3339()), "mcp_servers:".into(), "  cloak-desktop-vault:".into(), format!("    url: \"{remote_url}\""), "    headers:".into(), format!("      Authorization: \"Bearer {one_time_token}\"")].join("\n");
    Ok(RemoteMcpCreateOutcome { lease: summarize_lease(&stored, now), one_time_token, ssh_tunnel_command, tailscale_serve_command, remote_mcp_json_snippet, remote_hermes_yaml_snippet })
}
pub fn revoke_remote_mcp_lease(data_dir: &Path, lease_id: Option<&str>) -> Result<usize, AgentError> {
    let store_path = remote_mcp_store_path(data_dir);
    storage::with_file_lock::<usize, AgentError>(&store_path, || {
        let mut leases = try_load_remote_mcp_leases(data_dir)?;
        let mut revoked = 0usize;
        for l in &mut leases {
            if !l.revoked && (lease_id.is_none() || lease_id == Some(l.id.to_string().as_str())) {
                l.revoked = true;
                revoked += 1;
            }
        }
        if revoked > 0 {
            save_remote_mcp_leases(data_dir, &leases)?;
        }
        Ok(revoked)
    })
}
pub fn validate_remote_mcp_token(data_dir: &Path, presented: &str, profile: SecurityProfile, offline_enforced: bool) -> Option<RemoteMcpValidated> {
    if !presented.starts_with(REMOTE_MCP_TOKEN_PREFIX) || remote_mcp_profile_block_reason(profile, offline_enforced).is_some() { return None; }
    let now = Utc::now();
    let digest = hash_api_key(presented);
    let leases = try_load_remote_mcp_leases(data_dir).ok()?;
    for l in leases {
        if l.revoked || l.expires_at <= now { continue; }
        if hex::decode(&l.token_sha256_hex).is_ok_and(|stored| constant_time_eq(&stored, &digest)) {
            let safe_tools = l.allowed_tools.into_iter().filter(|t| is_remote_mcp_safe_tool(t)).collect();
            return Some(RemoteMcpValidated { lease_id: l.id, label: l.label, allowed_tools: safe_tools });
        }
    }
    None
}
pub fn record_remote_mcp_call(data_dir: &Path, lease_id: Uuid, secrets_redacted: usize) {
    let store_path = remote_mcp_store_path(data_dir);
    let _ = storage::with_file_lock::<(), AgentError>(&store_path, || {
        let mut leases = try_load_remote_mcp_leases(data_dir)?;
        if let Some(l) = leases.iter_mut().find(|x| x.id == lease_id && !x.revoked) {
            l.call_count = l.call_count.saturating_add(1);
            l.secrets_redacted_count = l.secrets_redacted_count.saturating_add(secrets_redacted as u64);
            save_remote_mcp_leases(data_dir, &leases)?;
        }
        Ok(())
    });
}
/// Fail-closed Remote MCP secret redaction: scrubs both JSON object keys and string values,
/// strips invisible smuggling characters, and verifies zero secrets remain before returning.
pub fn redact_remote_mcp_json_secrets_strict(raw_json: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if serde_json::from_slice::<serde_json::Value>(raw_json).is_err() {
        return Err("Blocked Remote MCP response: payload is not valid JSON.".into());
    }
    let findings = PrivacyShield::scan_request_json_for_secrets(raw_json);
    if findings.is_empty() {
        return Ok((raw_json.to_vec(), 0));
    }
    match PrivacyShield::scrub_secrets_in_request_json(raw_json) {
        Some((clean, count)) => Ok((clean, count)),
        None => {
            let kinds: Vec<String> = findings.into_iter().map(|f| f.kind).collect();
            Err(format!(
                "Blocked Remote MCP response: unredactable secret pattern(s) detected ({}).",
                kinds.join(", ")
            ))
        }
    }
}
pub fn redact_remote_mcp_json_secrets(raw_json: &[u8]) -> (Vec<u8>, usize) {
    match redact_remote_mcp_json_secrets_strict(raw_json) {
        Ok(res) => res,
        Err(reason) => {
            let blocked = serde_json::to_vec(&json!({
                "error": "remote_mcp_redaction_failed",
                "message": reason,
            }))
            .unwrap_or_else(|_| br#"{"error":"remote_mcp_redaction_failed"}"#.to_vec());
            (blocked, 1)
        }
    }
}
pub fn is_loopback_http_url(raw: &str) -> bool {
    reqwest::Url::parse(raw).ok().is_some_and(|u| matches!(u.scheme(), "http" | "https") && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]")))
}
pub fn compact_loopback_mcp_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !is_loopback_http_url(trimmed) {
        return None;
    }
    let mut url = reqwest::Url::parse(trimmed).ok()?;
    let preserved: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("compact"))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    url.query_pairs_mut().clear().extend_pairs(preserved).append_pair("compact", "1");
    Some(url.into())
}
pub fn is_https_url(raw: &str) -> bool {
    reqwest::Url::parse(raw)
        .ok()
        .is_some_and(|u| u.scheme() == "https" && u.host_str().is_some())
}
pub async fn forward_mcp_jsonrpc_http(
    url: &str,
    bearer_token: &str,
    line: &[u8],
    task_id: Option<&str>,
    grant_id: Option<&str>,
    allow_remote_url: bool,
) -> Result<Option<Vec<u8>>, String> {
    let trimmed = url.trim();
    if !is_loopback_http_url(trimmed) {
        if !allow_remote_url {
            return Err("Refusing non-loopback MCP bridge URL without --allow-remote-url.".into());
        }
        if !is_https_url(trimmed) {
            return Err("Non-loopback MCP bridge targets require https://.".into());
        }
    }
    let request = serde_json::from_slice::<serde_json::Value>(line).unwrap_or_default();
    // Delegation includes time for the owner to review the request and for local inference.
    let delegate = request["method"] == "tools/call"
        && matches!(request["params"]["name"].as_str(), Some("cloak_delegate" | "cloak_assign"));
    let timeout = std::time::Duration::from_secs(if delegate { 660 } else { 60 });
    let client = crate::integration_kit::IntegrationHttp::loopback(None, timeout, None)
        .map_err(|e| format!("http client: {e}"))?;
    let mut req = client
        .post(trimmed)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .bearer_auth(bearer_token.trim());
    if let Some(tid) = task_id.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header(CLOAK_TASK_ID_HEADER, tid);
    }
    if let Some(gid) = grant_id.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("X-Cloak-Grant-Id", gid);
    }
    let response = read_mcp_response(req.body(line.to_vec())).await;
    if request["method"].is_string() && request.get("id").is_none() {
        return Ok(None);
    }
    let (status, body) = response?;
    let reply = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
    let id = &request["id"];
    let rpc = if reply["jsonrpc"] == "2.0"
        && reply.get("id") == Some(id)
        && (reply["error"]["code"].is_i64()
            || (status.is_success() && reply.get("result").is_some()))
    {
        reply
    } else {
        // Door may refuse the HTTP request before it reaches the MCP handler.
        let err = &reply["error"];
        let message = err["message"]
            .as_str()
            .unwrap_or("Cloak did not return a matching MCP reply.");
        json!({
            "jsonrpc": "2.0", "id": id,
            "error": {
                "code": -32000, "message": message,
                "data": { "status": status.as_u16(), "code": err["code"].as_str() }
            }
        })
    };
    serde_json::to_vec(&rpc)
        .map(Some)
        .map_err(|e| e.to_string())
}

async fn read_mcp_response(
    req: reqwest::RequestBuilder,
) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
    let mut resp = req
        .send()
        .await
        .map_err(|e| format!("bridge POST failed: {}", e.without_url()))?;
    let status = resp.status();
    if status.is_redirection() {
        return Err(format!(
            "Refusing HTTP redirect ({}) from MCP bridge endpoint.",
            status.as_u16()
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("bridge read failed: {}", e.without_url()))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_MCP_BRIDGE_RESPONSE_BYTES {
            return Err("MCP bridge response exceeded 4 MiB limit.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, body))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_mcp_supports_any_cloud_agent_and_taskmarket_tiers() {
        let tmp = tempfile::tempdir().unwrap(); let d = tmp.path();
        let opts = RemoteMcpLeaseOptions { label: "Cloud Codex VPS".into(), allow_taskmarket_propose: true, ..Default::default() };
        assert!(create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::LocalOnly, false).is_err());
        assert!(create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::AnonCloud, false).is_err());
        assert!(create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::PrivateCloud, true).is_err());
        let created = create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::PrivateCloud, false).unwrap();
        assert!(created.one_time_token.starts_with(REMOTE_MCP_TOKEN_PREFIX) && created.remote_mcp_json_snippet.contains(&created.one_time_token));
        for req_t in ["cloak_tm_list_tasks", "cloak_tm_draft_task_request", "cloak_tm_stage_and_check", "cloak_tm_inspect_submission", "cloak_tm_propose_action"] {
            assert!(created.lease.allowed_tools.iter().any(|t| t == req_t), "missing {req_t}");
        }
        assert!(validate_remote_mcp_token(d, &created.one_time_token, SecurityProfile::AnonCloud, false).is_none());
        let valid = validate_remote_mcp_token(d, &created.one_time_token, SecurityProfile::PrivateCloud, false).unwrap();
        assert_eq!(valid.label, "Cloud Codex VPS"); assert!(!is_remote_mcp_safe_tool("cloak_models_matrix"));
        let scout = create_remote_mcp_lease(d, 8742, &RemoteMcpLeaseOptions { label: "Scout".into(), allow_context_read: false, allow_taskmarket_read: true, ..Default::default() }, SecurityProfile::PrivateCloud, false).unwrap();
        assert!(!scout.lease.allowed_tools.iter().any(|t| t == "cloak_get_profile") && scout.lease.allowed_tools.iter().any(|t| t == "cloak_tm_list_tasks") && !scout.lease.allowed_tools.iter().any(|t| t == "cloak_tm_propose_action"));
        assert_eq!(revoke_remote_mcp_lease(d, Some(&created.lease.id)).unwrap(), 1);
        assert!(validate_remote_mcp_token(d, &created.one_time_token, SecurityProfile::PrivateCloud, false).is_none());
        assert!(validate_remote_mcp_token(d, &scout.one_time_token, SecurityProfile::PrivateCloud, false).is_some());
    }
    #[test]
    fn migrates_legacy_hermes_remote_mcp_leases_without_resurrection() {
        let tmp = tempfile::tempdir().unwrap(); let d = tmp.path();
        let token = format!("{REMOTE_MCP_TOKEN_PREFIX}{}", "ab".repeat(32)); let now = Utc::now();
        let legacy = vec![StoredRemoteMcpLease { id: Uuid::new_v4(), label: "Legacy Cloud".into(), token_sha256_hex: hex::encode(hash_api_key(&token)), token_prefix: token.chars().take(18).collect(), created_at: now, expires_at: now + Duration::minutes(30), revoked: false, allowed_tools: vec!["cloak_get_profile".into(), "evil_tool".into()], call_count: 0, secrets_redacted_count: 0 }];
        storage::write_owner_only_atomically(&legacy_remote_mcp_store_path(d), &serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(validate_remote_mcp_token(d, &token, SecurityProfile::PrivateCloud, false).unwrap().allowed_tools, vec!["cloak_get_profile".to_string()]);
        assert_eq!(revoke_remote_mcp_lease(d, None).unwrap(), 1); assert!(!legacy_remote_mcp_store_path(d).exists());
        assert!(validate_remote_mcp_token(d, &token, SecurityProfile::PrivateCloud, false).is_none());
    }
    #[tokio::test]
    async fn mcp_bridge_refuses_non_loopback_urls_by_default() {
        let err = forward_mcp_jsonrpc_http("https://evil.example.com/mcp", "tok", b"{}", None, None, false).await.unwrap_err();
        assert!(err.contains("non-loopback") && is_loopback_http_url("http://127.0.0.1:8742/v1/context/mcp") && !is_loopback_http_url("https://api.example.com/v1/context/mcp"));
    }
}
