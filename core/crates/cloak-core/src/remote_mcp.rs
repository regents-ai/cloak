//! Harness-agnostic Permissioned Remote-to-Desktop MCP Leases for Cloud & Remote Agents,
//! plus loopback-safe stdio-to-HTTP JSON-RPC forwarding (`cloak mcp-bridge`).
use std::fs; use std::path::{Path, PathBuf};
use chrono::{DateTime, Duration, Utc}; use rand::RngCore; use serde::{Deserialize, Serialize};
use serde_json::json; use uuid::Uuid;
use crate::agents::AgentError; use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile; use crate::state::{constant_time_eq, hash_api_key}; use crate::storage;

pub const CLOAK_SESSION_AFFINITY_HEADER: &str = "X-Cloak-Session-Id";
pub const CLOAK_TASK_ID_HEADER: &str = "X-Cloak-Task-Id";
pub const REMOTE_MCP_TOKEN_PREFIX: &str = "cloak-rmcp-";
pub const REMOTE_MCP_CONTEXT_TOOLS: &[&str] = &["cloak_get_profile", "cloak_search_library", "cloak_get_projects", "cloak_get_memory", "cloak_write_draft"];
pub const REMOTE_MCP_TASKMARKET_READ_TOOLS: &[&str] = &["cloak_tm_status", "cloak_tm_list_tasks", "cloak_tm_get_task", "cloak_tm_list_submissions", "cloak_tm_list_ops", "cloak_tm_get_op", "cloak_tm_action_queue", "cloak_tm_poll_events", "cloak_tm_search_playbooks", "cloak_tm_notify_match"];
pub const REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS: &[&str] = &["cloak_tm_abstract_task", "cloak_tm_draft_task_request", "cloak_tm_register_holdout_suite", "cloak_tm_stage_and_check", "cloak_tm_inspect_submission", "cloak_tm_deabstract_submission", "cloak_tm_propose_action", "cloak_tm_reconcile_op", "cloak_tm_record_dead_end"];

pub fn is_remote_mcp_safe_tool(name: &str) -> bool {
    REMOTE_MCP_CONTEXT_TOOLS.contains(&name) || REMOTE_MCP_TASKMARKET_READ_TOOLS.contains(&name) || REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS.contains(&name)
}
fn default_ttl_minutes() -> u32 { 60 }
fn default_true() -> bool { true }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RemoteMcpLeaseOptions {
    pub label: String, #[serde(default = "default_ttl_minutes")] pub ttl_minutes: u32,
    #[serde(default = "default_true")] pub allow_context_read: bool, #[serde(default)] pub allow_memory: bool, #[serde(default)] pub allow_write_draft: bool,
    #[serde(default)] pub allow_taskmarket_read: bool, #[serde(default)] pub allow_taskmarket_propose: bool,
}
impl Default for RemoteMcpLeaseOptions {
    fn default() -> Self { Self { label: "Remote Agent".into(), ttl_minutes: 60, allow_context_read: true, allow_memory: false, allow_write_draft: false, allow_taskmarket_read: false, allow_taskmarket_propose: false } }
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
fn load_remote_mcp_leases(data_dir: &Path) -> Vec<StoredRemoteMcpLease> {
    let primary = remote_mcp_store_path(data_dir);
    let path = if primary.exists() { primary } else { legacy_remote_mcp_store_path(data_dir) };
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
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
    if profile == SecurityProfile::LocalOnly { return Some("Local-only Mode blocks Remote Desktop MCP leases. Switch Security Profile to Private Cloud or Anon Cloud to bridge a remote or cloud agent.".into()); }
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
    let now = Utc::now(); let blocked_reason = remote_mcp_profile_block_reason(profile, offline_enforced);
    let active_leases = load_remote_mcp_leases(data_dir).into_iter().filter(|l| !l.revoked && l.expires_at > now).map(|l| summarize_lease(&l, now)).collect();
    RemoteMcpStatus { allowed_by_profile: blocked_reason.is_none(), blocked_reason, active_leases }
}
pub fn create_remote_mcp_lease(data_dir: &Path, door_port: u16, opts: &RemoteMcpLeaseOptions, profile: SecurityProfile, offline_enforced: bool) -> Result<RemoteMcpCreateOutcome, AgentError> {
    if let Some(reason) = remote_mcp_profile_block_reason(profile, offline_enforced) { return Err(AgentError::Policy(reason)); }
    let clean_label = { let t = opts.label.trim(); if t.is_empty() { "Remote Agent".to_string() } else { t.chars().take(48).collect() } };
    let clamped_ttl = i64::from(opts.ttl_minutes.clamp(5, 480));
    let mut allowed_tools: Vec<String> = Vec::new();
    if opts.allow_context_read { allowed_tools.extend(["cloak_get_profile", "cloak_search_library", "cloak_get_projects"].into_iter().map(str::to_string)); }
    if opts.allow_memory { allowed_tools.push("cloak_get_memory".into()); }
    if opts.allow_write_draft { allowed_tools.push("cloak_write_draft".into()); }
    if opts.allow_taskmarket_read || opts.allow_taskmarket_propose { allowed_tools.extend(REMOTE_MCP_TASKMARKET_READ_TOOLS.iter().map(|s| (*s).to_string())); }
    if opts.allow_taskmarket_propose { allowed_tools.extend(REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS.iter().map(|s| (*s).to_string())); }
    if allowed_tools.is_empty() { return Err(AgentError::Policy("Remote MCP lease must enable at least one safe capability (context read or Taskmarket).".into())); }
    let mut raw = [0u8; 32]; rand::thread_rng().fill_bytes(&mut raw);
    let one_time_token = format!("{REMOTE_MCP_TOKEN_PREFIX}{}", hex::encode(raw));
    let now = Utc::now(); let expires_at = now + Duration::minutes(clamped_ttl);
    let stored = StoredRemoteMcpLease {
        id: Uuid::new_v4(), label: clean_label, token_sha256_hex: hex::encode(hash_api_key(&one_time_token)),
        token_prefix: one_time_token.chars().take(18).collect(), created_at: now, expires_at, revoked: false, allowed_tools, call_count: 0, secrets_redacted_count: 0,
    };
    let mut leases: Vec<StoredRemoteMcpLease> = load_remote_mcp_leases(data_dir).into_iter().filter(|l| !l.revoked && l.expires_at > now).collect();
    leases.push(stored.clone()); save_remote_mcp_leases(data_dir, &leases)?;
    let remote_port = door_port.saturating_add(1); let remote_url = format!("http://127.0.0.1:{remote_port}/v1/context/mcp");
    let ssh_tunnel_command = format!("ssh -N -o ExitOnForwardFailure=yes -R 127.0.0.1:{remote_port}:127.0.0.1:{door_port} <user>@<remote-host>");
    let tailscale_serve_command = format!("tailscale serve --https={remote_port} http://127.0.0.1:{door_port}/v1/context/mcp");
    let remote_mcp_json_snippet = serde_json::to_string_pretty(&json!({"mcpServers": {"cloak-desktop-vault": {"type": "http", "url": remote_url, "headers": {"Authorization": format!("Bearer {one_time_token}")}}}})).unwrap_or_default();
    let remote_hermes_yaml_snippet = [format!("# Remote Cloak Desktop Vault (MCP-only lease · expires {} · zero LLM spend authority)", expires_at.to_rfc3339()), "mcp_servers:".into(), "  cloak-desktop-vault:".into(), format!("    url: \"{remote_url}\""), "    headers:".into(), format!("      Authorization: \"Bearer {one_time_token}\"")].join("\n");
    Ok(RemoteMcpCreateOutcome { lease: summarize_lease(&stored, now), one_time_token, ssh_tunnel_command, tailscale_serve_command, remote_mcp_json_snippet, remote_hermes_yaml_snippet })
}
pub fn revoke_remote_mcp_lease(data_dir: &Path, lease_id: Option<&str>) -> Result<usize, AgentError> {
    let mut leases = load_remote_mcp_leases(data_dir); let mut revoked = 0usize;
    for l in &mut leases { if !l.revoked && (lease_id.is_none() || lease_id == Some(l.id.to_string().as_str())) { l.revoked = true; revoked += 1; } }
    if revoked > 0 { save_remote_mcp_leases(data_dir, &leases)?; } Ok(revoked)
}
pub fn validate_remote_mcp_token(data_dir: &Path, presented: &str, profile: SecurityProfile, offline_enforced: bool) -> Option<RemoteMcpValidated> {
    if !presented.starts_with(REMOTE_MCP_TOKEN_PREFIX) || remote_mcp_profile_block_reason(profile, offline_enforced).is_some() { return None; }
    let now = Utc::now(); let digest = hash_api_key(presented);
    for l in load_remote_mcp_leases(data_dir) {
        if l.revoked || l.expires_at <= now { continue; }
        if hex::decode(&l.token_sha256_hex).is_ok_and(|stored| constant_time_eq(&stored, &digest)) {
            let safe_tools = l.allowed_tools.into_iter().filter(|t| is_remote_mcp_safe_tool(t)).collect();
            return Some(RemoteMcpValidated { lease_id: l.id, label: l.label, allowed_tools: safe_tools });
        }
    }
    None
}
pub fn record_remote_mcp_call(data_dir: &Path, lease_id: Uuid, secrets_redacted: usize) {
    let mut leases = load_remote_mcp_leases(data_dir);
    if let Some(l) = leases.iter_mut().find(|x| x.id == lease_id) {
        l.call_count = l.call_count.saturating_add(1); l.secrets_redacted_count = l.secrets_redacted_count.saturating_add(secrets_redacted as u64);
        let _ = save_remote_mcp_leases(data_dir, &leases);
    }
}
pub fn redact_remote_mcp_json_secrets(raw_json: &[u8]) -> (Vec<u8>, usize) {
    fn walk(v: &mut serde_json::Value, total: &mut usize) { match v {
        serde_json::Value::String(s) => { let (clean, n) = PrivacyShield::scrub_secrets(s); if n > 0 { *s = clean; *total += n; } }
        serde_json::Value::Array(arr) => for item in arr { walk(item, total); },
        serde_json::Value::Object(map) => for (_, val) in map.iter_mut() { walk(val, total); },
        _ => {}
    }}
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(raw_json) else { return (raw_json.to_vec(), 0); };
    let mut total = 0usize; walk(&mut val, &mut total);
    if total == 0 { (raw_json.to_vec(), 0) } else { (serde_json::to_vec(&val).unwrap_or_else(|_| raw_json.to_vec()), total) }
}
fn is_loopback_http_url(raw: &str) -> bool {
    reqwest::Url::parse(raw).ok().is_some_and(|u| matches!(u.scheme(), "http" | "https") && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]")))
}
pub async fn forward_mcp_jsonrpc_http(url: &str, bearer_token: &str, line: &[u8], task_id: Option<&str>, grant_id: Option<&str>, allow_remote_url: bool) -> Result<Option<Vec<u8>>, String> {
    let trimmed = url.trim();
    if !allow_remote_url && !is_loopback_http_url(trimmed) { return Err(format!("Refusing non-loopback MCP bridge URL '{trimmed}' without --allow-remote-url.")); }
    let is_notif = serde_json::from_slice::<serde_json::Value>(line).ok().is_some_and(|v| v.get("id").is_none());
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).no_proxy().build().map_err(|e| format!("http client: {e}"))?;
    let mut req = client.post(trimmed).header(reqwest::header::CONTENT_TYPE, "application/json").header(reqwest::header::AUTHORIZATION, format!("Bearer {}", bearer_token.trim()));
    if let Some(tid) = task_id.map(str::trim).filter(|s| !s.is_empty()) { req = req.header(CLOAK_TASK_ID_HEADER, tid); }
    if let Some(gid) = grant_id.map(str::trim).filter(|s| !s.is_empty()) { req = req.header("X-Cloak-Grant-Id", gid); }
    let resp = req.body(line.to_vec()).send().await.map_err(|e| format!("bridge POST failed: {e}"))?;
    let status = resp.status(); let body = resp.bytes().await.map_err(|e| format!("bridge read failed: {e}"))?;
    if is_notif && (status == reqwest::StatusCode::ACCEPTED || body.is_empty()) { return Ok(None); }
    if !status.is_success() && body.is_empty() { return Err(format!("Cloak Incognito MCP endpoint returned HTTP {}", status.as_u16())); }
    Ok(Some(body.to_vec()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_mcp_supports_any_cloud_agent_and_taskmarket_tiers() {
        let tmp = tempfile::tempdir().unwrap(); let d = tmp.path();
        let opts = RemoteMcpLeaseOptions { label: "Cloud Codex VPS".into(), allow_taskmarket_propose: true, ..Default::default() };
        assert!(create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::LocalOnly, false).is_err());
        assert!(create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::PrivateCloud, true).is_err());
        let created = create_remote_mcp_lease(d, 8742, &opts, SecurityProfile::PrivateCloud, false).unwrap();
        assert!(created.one_time_token.starts_with(REMOTE_MCP_TOKEN_PREFIX) && created.remote_mcp_json_snippet.contains(&created.one_time_token));
        for req_t in ["cloak_tm_list_tasks", "cloak_tm_draft_task_request", "cloak_tm_stage_and_check", "cloak_tm_inspect_submission", "cloak_tm_propose_action"] {
            assert!(created.lease.allowed_tools.iter().any(|t| t == req_t), "missing {req_t}");
        }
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
