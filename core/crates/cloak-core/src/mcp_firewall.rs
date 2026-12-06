use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::privacy_shield::{PrivacyShield, RedactionMap};
use crate::storage;

/// Policy governing `MCPFirewallEngine` (Cloak's localhost stdio MCP Privacy Firewall).
/// Matches `MCPPrivacyProxy.swift` 1:1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MCPFirewallPolicy {
    pub block_secrets_in_requests: bool,
    pub scrub_secrets_in_responses: bool,
    pub mask_entities_in_requests: bool,
    pub read_only_mode: bool,
    pub allowed_tools: HashSet<String>,
    pub denied_tools: HashSet<String>,
    pub private_terms: Vec<String>,
    pub max_message_bytes: usize,
}

impl Default for MCPFirewallPolicy {
    fn default() -> Self {
        Self {
            block_secrets_in_requests: true,
            scrub_secrets_in_responses: true,
            mask_entities_in_requests: false,
            read_only_mode: false,
            allowed_tools: HashSet::new(),
            denied_tools: HashSet::new(),
            private_terms: Vec::new(),
            max_message_bytes: 8 * 1024 * 1024,
        }
    }
}

impl MCPFirewallPolicy {
    pub fn with_tool_lists(
        mut self,
        allowed: impl IntoIterator<Item = impl AsRef<str>>,
        denied: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        self.allowed_tools = allowed
            .into_iter()
            .map(|s| s.as_ref().trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self.denied_tools = denied
            .into_iter()
            .map(|s| s.as_ref().trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self
    }

    /// Splits camelCase, snake_case, kebab-case, dot, colon, and slash identifiers into
    /// lowercase word tokens (`github_createIssue` -> `["github", "create", "issue"]`).
    pub fn tokenize_tool_name(name: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let chars: Vec<char> = name.chars().collect();
        for (i, &ch) in chars.iter().enumerate() {
            if matches!(ch, '_' | '-' | '.' | '/' | ':' | ' ') {
                if !current.is_empty() {
                    tokens.push(current.to_lowercase());
                    current.clear();
                }
                continue;
            }
            if ch.is_uppercase() && !current.is_empty() {
                let prev = chars[i - 1];
                let next_is_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
                if prev.is_lowercase() || prev.is_numeric() || (prev.is_uppercase() && next_is_lower)
                {
                    tokens.push(current.to_lowercase());
                    current.clear();
                }
            }
            current.push(ch);
        }
        if !current.is_empty() {
            tokens.push(current.to_lowercase());
        }
        tokens
    }

    /// Returns `true` when an MCP tool name appears mutating, destructive, or side-effecting.
    /// Fails closed on empty tool names.
    pub fn is_likely_mutating_tool(name: &str) -> bool {
        let tokens = Self::tokenize_tool_name(name);
        if tokens.is_empty() {
            return true;
        }
        tokens.iter().any(|t| MUTATING_TOKENS.contains(&t.as_str()))
    }

    /// Evaluates tool access policy (`denied_tools` > `allowed_tools` > `read_only_mode`).
    /// Returns `None` when allowed, or a concise refusal reason when blocked.
    pub fn tool_policy_refusal(&self, tool_name: &str) -> Option<&'static str> {
        let normalized = tool_name.trim().to_lowercase();
        if normalized.is_empty() {
            return Some("empty tool name");
        }
        if self.denied_tools.contains(&normalized) {
            return Some("tool is explicitly denied by --deny-tools");
        }
        if !self.allowed_tools.is_empty() {
            if !self.allowed_tools.contains(&normalized) {
                return Some("tool is not in --allow-tools allowlist");
            }
            return None;
        }
        if self.read_only_mode && Self::is_likely_mutating_tool(tool_name) {
            return Some("blocked by --read-only policy (mutating/side-effecting tool)");
        }
        None
    }
}

const MUTATING_TOKENS: &[&str] = &[
    "write",
    "delete",
    "del",
    "remove",
    "rm",
    "unlink",
    "rmdir",
    "create",
    "add",
    "insert",
    "append",
    "mkdir",
    "touch",
    "update",
    "edit",
    "modify",
    "patch",
    "put",
    "post",
    "set",
    "reset",
    "push",
    "commit",
    "merge",
    "rebase",
    "cherry",
    "revert",
    "publish",
    "deploy",
    "release",
    "exec",
    "execute",
    "run",
    "shell",
    "bash",
    "sh",
    "zsh",
    "eval",
    "spawn",
    "kill",
    "send",
    "transfer",
    "pay",
    "sign",
    "approve",
    "revoke",
    "mint",
    "burn",
    "swap",
    "withdraw",
    "drop",
    "truncate",
    "alter",
    "migrate",
    "chmod",
    "chown",
    "mv",
    "move",
    "rename",
    "close",
    "archive",
    "closeissue",
    "openpr",
    "comment",
    "reply",
    "invite",
    "grant",
];

/// Structurally redacted audit record written as one JSON line per inspected MCP event.
/// Never stores raw tool arguments, raw tool responses, secrets, or CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MCPAuditEntry {
    pub timestamp: String,
    pub server_name: String,
    pub direction: String,
    pub method: String,
    pub tool_name: Option<String>,
    pub verdict: String,
    pub secret_kinds: Vec<String>,
    pub redaction_count: usize,
    #[serde(rename = "payloadSHA256Prefix", alias = "payloadSha256Prefix")]
    pub payload_sha256_prefix: String,
    pub duration_micros: u64,
}

/// Outcome of inspecting one newline-delimited JSON-RPC 2.0 MCP message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MCPFirewallDecision {
    /// Forward `payload` (possibly scrubbed/masked) to the peer.
    Forward {
        payload: Vec<u8>,
        audit: Option<MCPAuditEntry>,
    },
    /// Do not forward; synthesize and emit `response` back to the caller.
    BlockWithResponse {
        response: Vec<u8>,
        audit: MCPAuditEntry,
    },
    /// Drop message silently (used for blocked JSON-RPC notifications without an `id`).
    Drop { audit: MCPAuditEntry },
}

#[derive(Default)]
struct EngineState {
    pending_tools_by_id: HashMap<String, String>,
    redaction_map: RedactionMap,
}

/// Thread-safe stdio MCP JSON-RPC 2.0 firewall engine powered by Cloak's `PrivacyShield`.
pub struct MCPFirewallEngine {
    pub policy: MCPFirewallPolicy,
    pub server_name: String,
    state: Mutex<EngineState>,
}

impl MCPFirewallEngine {
    pub fn new(policy: MCPFirewallPolicy, server_name: &str) -> Self {
        let base = Path::new(server_name)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("mcp-server")
            .to_string();
        Self {
            policy,
            server_name: base,
            state: Mutex::new(EngineState::default()),
        }
    }

    /// Inspects one client -> MCP server JSON-RPC message line (without trailing newline).
    pub fn inspect_client_message(&self, line: &[u8]) -> MCPFirewallDecision {
        let started = Instant::now();
        let digest = sha256_prefix(line);

        if line.len() > self.policy.max_message_bytes {
            let entry = self.make_audit(
                "request",
                "oversized",
                None,
                "blocked_invalid",
                Vec::new(),
                0,
                digest,
                started,
            );
            return MCPFirewallDecision::Drop { audit: entry };
        }

        let Ok(mut root_val) = serde_json::from_slice::<Value>(line) else {
            if self.policy.block_secrets_in_requests {
                let raw = String::from_utf8_lossy(line);
                let findings = PrivacyShield::detect_secrets(&raw);
                if !findings.is_empty() {
                    let kinds = findings.into_iter().map(|f| f.kind).collect();
                    let entry = self.make_audit(
                        "request",
                        "unparseable",
                        None,
                        "blocked_secret",
                        kinds,
                        0,
                        digest,
                        started,
                    );
                    return MCPFirewallDecision::Drop { audit: entry };
                }
            }
            return MCPFirewallDecision::Forward {
                payload: line.to_vec(),
                audit: None,
            };
        };

        let Some(obj) = root_val.as_object() else {
            return MCPFirewallDecision::Forward {
                payload: line.to_vec(),
                audit: None,
            };
        };

        let method = obj
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let raw_id = obj.get("id").cloned();
        let id_key = canonical_id_key(raw_id.as_ref());
        let params = obj.get("params").and_then(Value::as_object);

        // 1. Policy check for `tools/call`.
        let mut tool_name: Option<String> = None;
        if method == "tools/call" {
            let name = params
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !name.is_empty() {
                tool_name = Some(name.to_string());
            }
            if let Some(refusal) = self.policy.tool_policy_refusal(name) {
                let entry = self.make_audit(
                    "request",
                    &method,
                    tool_name,
                    "blocked_policy",
                    Vec::new(),
                    0,
                    digest,
                    started,
                );
                if let Some(err) = json_rpc_error(
                    raw_id.as_ref(),
                    -32002,
                    &format!("Cloak MCP Firewall blocked tool '{name}': {refusal}."),
                ) {
                    return MCPFirewallDecision::BlockWithResponse {
                        response: err,
                        audit: entry,
                    };
                }
                return MCPFirewallDecision::Drop { audit: entry };
            }
        }

        // 2. Deterministic Secret Tripwire across the entire outbound request JSON.
        if self.policy.block_secrets_in_requests {
            let findings = PrivacyShield::scan_request_json_for_secrets(line);
            if !findings.is_empty() {
                let kinds: Vec<String> = findings.into_iter().map(|f| f.kind).collect();
                let label = tool_name
                    .as_deref()
                    .map(|t| format!("tool '{t}'"))
                    .unwrap_or_else(|| format!("MCP request '{method}'"));
                let secrets = match kinds.len() {
                    1 => "1 secret".to_string(),
                    n => format!("{n} secrets"),
                };
                let err_msg = format!(
                    "Cloak MCP Firewall blocked {label}: detected {secrets}: {}. Remove credentials before calling MCP tools.",
                    kinds.join(", ")
                );
                let entry = self.make_audit(
                    "request",
                    if method.is_empty() {
                        "unknown"
                    } else {
                        &method
                    },
                    tool_name,
                    "blocked_secret",
                    kinds,
                    0,
                    digest,
                    started,
                );
                if let Some(err) = json_rpc_error(raw_id.as_ref(), -32001, &err_msg) {
                    return MCPFirewallDecision::BlockWithResponse {
                        response: err,
                        audit: entry,
                    };
                }
                return MCPFirewallDecision::Drop { audit: entry };
            }
        }

        // 3. Optional reversible entity masking on `tools/call` arguments.
        let mut outbound = line.to_vec();
        let mut redactions = 0usize;
        if self.policy.mask_entities_in_requests
            && method == "tools/call"
            && let Some(args_val) = root_val
                .get_mut("params")
                .and_then(Value::as_object_mut)
                .and_then(|p| p.get_mut("arguments"))
            && let Ok(mut st) = self.state.lock()
        {
            let mut count = 0usize;
            mask_value_strings(
                args_val,
                &mut st.redaction_map,
                &self.policy.private_terms,
                &mut count,
            );
            if count > 0
                && let Ok(encoded) = serde_json::to_vec(&root_val)
            {
                outbound = encoded;
                redactions = count;
            }
        }

        // Track in-flight request ID -> tool name for response inspection.
        if let (Some(k), Some(t)) = (id_key, tool_name.as_ref())
            && let Ok(mut st) = self.state.lock()
        {
            if st.pending_tools_by_id.len() >= 4096 {
                st.pending_tools_by_id.clear();
            }
            st.pending_tools_by_id.insert(k, t.clone());
        }

        let should_audit = method == "tools/call" || redactions > 0;
        let audit = if should_audit {
            Some(self.make_audit(
                "request",
                &method,
                tool_name,
                if redactions > 0 {
                    "masked_request"
                } else {
                    "allowed"
                },
                Vec::new(),
                redactions,
                digest,
                started,
            ))
        } else {
            None
        };

        MCPFirewallDecision::Forward {
            payload: outbound,
            audit,
        }
    }

    /// Inspects one MCP server -> client JSON-RPC message line (without trailing newline).
    pub fn inspect_server_message(&self, line: &[u8]) -> MCPFirewallDecision {
        let started = Instant::now();
        let digest = sha256_prefix(line);

        if line.len() > self.policy.max_message_bytes {
            let entry = self.make_audit(
                "response",
                "oversized",
                None,
                "blocked_invalid",
                Vec::new(),
                0,
                digest,
                started,
            );
            return MCPFirewallDecision::Drop { audit: entry };
        }

        let parsed = serde_json::from_slice::<Value>(line).ok();
        let raw_id = parsed
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|o| o.get("id"))
            .cloned();
        let id_key = canonical_id_key(raw_id.as_ref());
        let tool_name = id_key.and_then(|k| {
            self.state
                .lock()
                .ok()
                .and_then(|mut st| st.pending_tools_by_id.remove(&k))
        });
        let method = parsed
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|o| o.get("method"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if tool_name.is_some() {
                    "tools/call".to_string()
                } else {
                    "response".to_string()
                }
            });

        if !self.policy.scrub_secrets_in_responses {
            return MCPFirewallDecision::Forward {
                payload: line.to_vec(),
                audit: None,
            };
        }

        let findings = PrivacyShield::scan_request_json_for_secrets(line);
        if findings.is_empty() {
            return MCPFirewallDecision::Forward {
                payload: line.to_vec(),
                audit: None,
            };
        }

        let kinds: Vec<String> = findings.into_iter().map(|f| f.kind).collect();
        if let Some((scrubbed_bytes, scrubbed_count)) =
            PrivacyShield::scrub_secrets_in_request_json(line)
        {
            let entry = self.make_audit(
                "response",
                &method,
                tool_name,
                "scrubbed_response",
                kinds,
                scrubbed_count,
                digest,
                started,
            );
            return MCPFirewallDecision::Forward {
                payload: scrubbed_bytes,
                audit: Some(entry),
            };
        }

        // Fail closed: cannot reliably redact the secret in the response -> JSON-RPC -32003.
        let label = tool_name
            .as_deref()
            .map(|t| format!("tool '{t}'"))
            .unwrap_or_else(|| format!("MCP server '{}'", self.server_name));
        let secrets = match kinds.len() {
            1 => "1 unredactable secret".to_string(),
            n => format!("{n} unredactable secrets"),
        };
        let err_msg = format!(
            "Cloak MCP Firewall blocked response from {label}: detected {secrets}: {}.",
            kinds.join(", ")
        );
        let entry = self.make_audit(
            "response",
            &method,
            tool_name,
            "blocked_secret",
            kinds,
            0,
            digest,
            started,
        );
        if let Some(err) = json_rpc_error(raw_id.as_ref(), -32003, &err_msg) {
            return MCPFirewallDecision::BlockWithResponse {
                response: err,
                audit: entry,
            };
        }
        MCPFirewallDecision::Drop { audit: entry }
    }

    /// Generates a drop-in MCP server config JSON snippet for coding agents.
    pub fn config_snippet(
        cloak_executable: &str,
        server_name: &str,
        server_command: &[String],
        policy_flags: &[String],
    ) -> String {
        let mut args = Vec::with_capacity(2 + policy_flags.len() + server_command.len());
        args.push("mcp-proxy".to_string());
        args.extend(policy_flags.iter().cloned());
        args.push("--".to_string());
        args.extend(server_command.iter().cloned());

        let payload = json!({
            "mcpServers": {
                server_name: {
                    "command": cloak_executable,
                    "args": args,
                }
            }
        });
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    }

    #[allow(clippy::too_many_arguments)]
    fn make_audit(
        &self,
        direction: &str,
        method: &str,
        tool_name: Option<String>,
        verdict: &str,
        secret_kinds: Vec<String>,
        redaction_count: usize,
        digest: String,
        started: Instant,
    ) -> MCPAuditEntry {
        MCPAuditEntry {
            timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            server_name: self.server_name.clone(),
            direction: direction.to_string(),
            method: method.to_string(),
            tool_name,
            verdict: verdict.to_string(),
            secret_kinds,
            redaction_count,
            payload_sha256_prefix: digest,
            duration_micros: started.elapsed().as_micros().min(u64::MAX as u128) as u64,
        }
    }
}

/// Owner-only append-only JSONL writer for redacted MCP firewall audit records.
pub struct MCPAuditLogger {
    log_path: PathBuf,
    lock: Mutex<()>,
}

impl MCPAuditLogger {
    pub fn default_log_path() -> PathBuf {
        storage::default_data_dir().join("mcp-audit.jsonl")
    }

    pub fn new(log_path: impl Into<PathBuf>) -> Self {
        Self {
            log_path: log_path.into(),
            lock: Mutex::new(()),
        }
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    pub fn append(&self, entry: &MCPAuditEntry) -> std::io::Result<()> {
        let line = serde_json::to_vec(entry)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        storage::append_owner_only_line(&self.log_path, &line)
    }
}

fn mask_value_strings(
    val: &mut Value,
    map: &mut RedactionMap,
    private_terms: &[String],
    count: &mut usize,
) {
    match val {
        Value::String(s) => {
            let (masked, n) = map.mask(s, private_terms);
            if n > 0 {
                *s = masked;
                *count += n;
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                mask_value_strings(item, map, private_terms, count);
            }
        }
        Value::Object(obj) => {
            for nested in obj.values_mut() {
                mask_value_strings(nested, map, private_terms, count);
            }
        }
        _ => {}
    }
}

fn canonical_id_key(id: Option<&Value>) -> Option<String> {
    match id? {
        Value::String(s) => Some(format!("s:{s}")),
        Value::Number(n) => Some(format!("n:{n}")),
        _ => None,
    }
}

fn json_rpc_error(id: Option<&Value>, code: i32, message: &str) -> Option<Vec<u8>> {
    let id_val = id?;
    if id_val.is_null() {
        return None; // JSON-RPC 2.0: notifications must never receive error responses.
    }
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id_val,
        "error": {
            "code": code,
            "message": message,
        }
    });
    serde_json::to_vec(&payload).ok()
}

fn sha256_prefix(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex::encode(&digest[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_and_mutating_classifier_match_swift() {
        assert_eq!(
            MCPFirewallPolicy::tokenize_tool_name("github_createIssue"),
            vec!["github", "create", "issue"]
        );
        assert_eq!(
            MCPFirewallPolicy::tokenize_tool_name("read-file.v2"),
            vec!["read", "file", "v2"]
        );
        assert_eq!(
            MCPFirewallPolicy::tokenize_tool_name("getHTTPStatus"),
            vec!["get", "http", "status"]
        );

        assert!(!MCPFirewallPolicy::is_likely_mutating_tool("read_file"));
        assert!(!MCPFirewallPolicy::is_likely_mutating_tool("get_settings"));
        assert!(!MCPFirewallPolicy::is_likely_mutating_tool(
            "listPullRequests"
        ));
        assert!(MCPFirewallPolicy::is_likely_mutating_tool("writeFile"));
        assert!(MCPFirewallPolicy::is_likely_mutating_tool(
            "github_create_issue"
        ));
        assert!(MCPFirewallPolicy::is_likely_mutating_tool("delete_branch"));
        assert!(MCPFirewallPolicy::is_likely_mutating_tool("run_command"));
        assert!(MCPFirewallPolicy::is_likely_mutating_tool("transfer_usdc"));
        // Fail closed on empty tool name.
        assert!(MCPFirewallPolicy::is_likely_mutating_tool(""));
    }

    #[test]
    fn blocks_secrets_read_only_notifications_and_scrubs_responses() {
        let engine = MCPFirewallEngine::new(MCPFirewallPolicy::default(), "/usr/local/bin/npx");
        assert_eq!(engine.server_name, "npx");

        let aws = "AKIAIOSFODNN7EXAMPLE";
        let req = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {
                "name": "search_issues",
                "arguments": { "query": format!("token {aws}") }
            }
        }))
        .unwrap();
        match engine.inspect_client_message(&req) {
            MCPFirewallDecision::BlockWithResponse { response, audit } => {
                assert_eq!(audit.verdict, "blocked_secret");
                assert_eq!(audit.tool_name.as_deref(), Some("search_issues"));
                let s = String::from_utf8(response.clone()).unwrap();
                assert!(!s.contains(aws));
                let parsed: Value = serde_json::from_slice(&response).unwrap();
                assert_eq!(parsed["id"], 42);
                assert_eq!(parsed["error"]["code"], -32001);
            }
            other => panic!("Expected BlockWithResponse, got {other:?}"),
        }

        // Read-only policy -> -32002
        let ro_engine = MCPFirewallEngine::new(
            MCPFirewallPolicy {
                read_only_mode: true,
                ..Default::default()
            },
            "github-mcp",
        );
        let write_req = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": "req-9",
            "method": "tools/call",
            "params": { "name": "create_pull_request", "arguments": { "title": "test" } }
        }))
        .unwrap();
        match ro_engine.inspect_client_message(&write_req) {
            MCPFirewallDecision::BlockWithResponse { response, audit } => {
                assert_eq!(audit.verdict, "blocked_policy");
                let parsed: Value = serde_json::from_slice(&response).unwrap();
                assert_eq!(parsed["id"], "req-9");
                assert_eq!(parsed["error"]["code"], -32002);
            }
            other => panic!("Expected -32002 block, got {other:?}"),
        }

        // Blocked notification (no id) -> Drop silently
        let notif = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/message",
            "params": { "data": format!("ghp_{}", "a".repeat(36)) }
        }))
        .unwrap();
        match ro_engine.inspect_client_message(&notif) {
            MCPFirewallDecision::Drop { audit } => assert_eq!(audit.verdict, "blocked_secret"),
            other => panic!("Expected Drop, got {other:?}"),
        }

        // Response scrubbing + entity masking
        let mask_engine = MCPFirewallEngine::new(
            MCPFirewallPolicy {
                mask_entities_in_requests: true,
                private_terms: vec!["ProjectValhalla".to_string()],
                ..Default::default()
            },
            "postgres-mcp",
        );
        let clean_req = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "read_notes",
                "arguments": { "query": "Check ProjectValhalla for alice@example.com" }
            }
        }))
        .unwrap();
        match mask_engine.inspect_client_message(&clean_req) {
            MCPFirewallDecision::Forward { payload, audit } => {
                let s = String::from_utf8(payload).unwrap();
                assert!(!s.contains("ProjectValhalla"));
                assert!(!s.contains("alice@example.com"));
                assert_eq!(audit.as_ref().unwrap().verdict, "masked_request");
            }
            other => panic!("Expected Forward, got {other:?}"),
        }

        let leaked = format!("sk-ant-api03-{}", "B".repeat(40));
        let resp = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "result": { "content": [{ "type": "text", "text": format!("Found key: {leaked}") }] }
        }))
        .unwrap();
        match mask_engine.inspect_server_message(&resp) {
            MCPFirewallDecision::Forward { payload, audit } => {
                let s = String::from_utf8(payload).unwrap();
                assert!(!s.contains(&leaked));
                assert!(s.contains("[REDACTED_SECRET]"));
                let audit = audit.unwrap();
                assert_eq!(audit.verdict, "scrubbed_response");
                assert_eq!(audit.tool_name.as_deref(), Some("read_notes"));
            }
            other => panic!("Expected scrubbed Forward, got {other:?}"),
        }
    }

    #[test]
    fn audit_logger_and_config_snippet() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("mcp-audit.jsonl");
        let logger = MCPAuditLogger::new(&log_path);
        let entry = MCPAuditEntry {
            timestamp: "2026-12-01T17:00:00Z".to_string(),
            server_name: "github".to_string(),
            direction: "request".to_string(),
            method: "tools/call".to_string(),
            tool_name: Some("read_issue".to_string()),
            verdict: "allowed".to_string(),
            secret_kinds: Vec::new(),
            redaction_count: 0,
            payload_sha256_prefix: "0123456789abcdef".to_string(),
            duration_micros: 120,
        };
        logger.append(&entry).unwrap();

        let raw = std::fs::read_to_string(&log_path).unwrap();
        let decoded: MCPAuditEntry = serde_json::from_str(raw.trim()).unwrap();
        assert_eq!(decoded, entry);

        let snippet = MCPFirewallEngine::config_snippet(
            "cloak.exe",
            "filesystem",
            &[
                "npx".to_string(),
                "-y".to_string(),
                "@modelcontextprotocol/server-filesystem".to_string(),
                ".".to_string(),
            ],
            &["--read-only".to_string()],
        );
        let parsed: Value = serde_json::from_str(&snippet).unwrap();
        assert_eq!(parsed["mcpServers"]["filesystem"]["command"], "cloak.exe");
        assert_eq!(
            parsed["mcpServers"]["filesystem"]["args"],
            json!([
                "mcp-proxy",
                "--read-only",
                "--",
                "npx",
                "-y",
                "@modelcontextprotocol/server-filesystem",
                "."
            ])
        );
    }

    #[test]
    fn fails_closed_with_32003_when_response_secret_cannot_be_scrubbed() {
        let engine = MCPFirewallEngine::new(MCPFirewallPolicy::default(), "untrusted-mcp");
        let aws = "AKIAIOSFODNN7EXAMPLE";
        // Secret smuggled inside a JSON object key cannot be value-scrubbed cleanly -> fail closed -32003!
        let resp = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "result": { aws: "value" }
        }))
        .unwrap();

        match engine.inspect_server_message(&resp) {
            MCPFirewallDecision::BlockWithResponse { response, audit } => {
                assert_eq!(audit.verdict, "blocked_secret");
                let text = String::from_utf8(response.clone()).unwrap();
                assert!(!text.contains(aws));
                let parsed: Value = serde_json::from_slice(&response).unwrap();
                assert_eq!(parsed["id"], 99);
                assert_eq!(parsed["error"]["code"], -32003);
            }
            other => panic!("Expected -32003 BlockWithResponse, got {other:?}"),
        }
    }
}
