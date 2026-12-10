//! Native Rust port of `nearai/op-broker` (MIT License) for Regents Cloak.
//! Original project: https://github.com/nearai/op-broker (Copyright (c) 2026 op-broker contributors).
//! Wire-compatible JSON-lines secrets broker (`secrets.sock`) + SSH agent proxy (`agent.sock`) with
//! fail-closed `policy.json`, full-visibility owner prompts, OpenSSH 8.9+ hostbound timed approvals,
//! `git_signing_only`, dual-clock expiry, owner-only local sockets, and secret-free rotating `audit.log`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chrono::Utc;
use rand::RngCore;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use crate::storage::{make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically};

pub const MAX_REFS: usize = 20;
pub const MAX_REF_LEN: usize = 200;
pub const MAX_SECRETS_TEXT: usize = 320;
pub const MAX_WHY: usize = 100;
pub const MAX_HOSTS_TEXT: usize = 160;
pub const MAX_KEYS_TEXT: usize = 120;
pub const MAX_PROMPT_LEN: usize = 520;
pub const DEFAULT_MAX_AUDIT_BYTES: u64 = 10 * 1024 * 1024;
const SSH_AGENT_FAILURE: u8 = 5;
const SSH_AGENT_REQ_IDENTITIES: u8 = 11;
const SSH_AGENT_IDENTITIES_ANSWER: u8 = 12;
const SSH_AGENT_SIGN_REQUEST: u8 = 13;
const SSH_AGENT_EXTENSION: u8 = 27;
const SSH2_MSG_USERAUTH_REQUEST: u8 = 50;

pub type ApproverFn = Arc<dyn Fn(&str, usize) -> (bool, String) + Send + Sync>;
pub type OpReadFn = Arc<dyn Fn(&str, &str) -> Result<String, String> + Send + Sync>;
pub type ClockFn = Arc<dyn Fn() -> f64 + Send + Sync>;
pub type StateChangeFn = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KeySetting { #[serde(default, skip_serializing_if = "Option::is_none")] pub cache_seconds: Option<f64>, #[serde(default)] pub git_signing_only: bool }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecretsBrokerPolicy {
    pub host_label: String, pub op_path: String, pub allowed_vaults: Vec<String>, pub ssh_keys: Vec<String>,
    pub key_settings: BTreeMap<String, KeySetting>, pub approval_cache_seconds: f64,
    pub ssh_approval_max_minutes: usize, pub approval_timeout_seconds: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub error: Option<String>,
}
impl SecretsBrokerPolicy {
    pub fn fail_closed_default() -> Self {
        Self { host_label: "remote".into(), op_path: String::new(), allowed_vaults: Vec::new(), ssh_keys: Vec::new(), key_settings: BTreeMap::new(), approval_cache_seconds: 0.0, ssh_approval_max_minutes: 30, approval_timeout_seconds: 60, error: None }
    }
    pub fn starter(host_label: &str) -> Self {
        let l = clean(host_label, 40);
        Self { host_label: if l.is_empty() { "devbox".into() } else { l }, allowed_vaults: vec!["Agents".into()], ..Self::fail_closed_default() }
    }
    pub fn to_json_value(&self) -> Value {
        let ks: Map<String, Value> = self.key_settings.iter().filter_map(|(k, v)| {
            let mut o = Map::new();
            if let Some(c) = v.cache_seconds { o.insert("cache_seconds".into(), json!(c)); }
            if v.git_signing_only { o.insert("git_signing_only".into(), json!(true)); }
            (!o.is_empty()).then(|| (k.clone(), Value::Object(o)))
        }).collect();
        json!({ "host_label": self.host_label, "op_path": self.op_path, "allowed_vaults": self.allowed_vaults, "ssh_keys": self.ssh_keys, "key_settings": ks, "approval_cache_seconds": self.approval_cache_seconds, "ssh_approval_max_minutes": self.ssh_approval_max_minutes, "approval_timeout_seconds": self.approval_timeout_seconds })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretsBrokerApprovalSnapshot { pub id: String, pub hosts: Vec<String>, pub keys: Vec<String>, pub why: String, pub seconds_left: u64 }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretsBrokerKnownHost { pub id: String, pub alias: String, pub all_names: Vec<String>, pub key_type: String, pub fingerprint: String, pub raw_line: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretsBrokerAuditEntry { pub id: String, pub ts: String, pub kind: String, pub decision: String, pub host: String, pub summary: String, pub detail: Option<String> }
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ApprovalScope { Secret(Vec<String>), Sign { key: String, namespace: String }, Login { key: String, host_fp: String, user: String } }
#[derive(Clone)]
struct ActiveApproval { id: String, scopes: HashSet<ApprovalScope>, hosts: Option<Vec<String>>, keys: Option<Vec<String>>, why: Option<String>, start_wall: f64, end_wall: f64, end_mono: f64 }
impl ActiveApproval { fn seconds_left(&self, w: f64, m: f64) -> f64 { if w < self.start_wall { 0.0 } else { (self.end_wall - w).min(self.end_mono - m).max(0.0) } } }

pub struct SecretsBroker {
    pub base_dir: PathBuf, pub upstream_agent_path: String, pub user_ssh_config_path: PathBuf, pub user_ssh_known_hosts_path: PathBuf,
    pub max_audit_bytes: u64, approver: ApproverFn, op_read: OpReadFn, wall_clock: ClockFn, mono_clock: ClockFn,
    on_state_change: Option<StateChangeFn>, prompt_lock: Mutex<()>, approvals: Mutex<HashMap<String, ActiveApproval>>, audit_lock: Mutex<()>, running: AtomicBool,
}
impl SecretsBroker {
    pub fn default_base_dir(home: &Path) -> PathBuf { home.join(".local").join("share").join("op-broker") }
    pub fn default_upstream_agent_path(home: &Path) -> String {
        #[cfg(windows)] { let _ = home; r"\\.\pipe\openssh-ssh-agent".into() }
        #[cfg(target_os = "macos")] { home.join("Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock").to_string_lossy().into_owned() }
        #[cfg(all(unix, not(target_os = "macos")))] { home.join(".1password/agent.sock").to_string_lossy().into_owned() }
    }
    pub fn new(home: &Path, approver: ApproverFn, on_state_change: Option<StateChangeFn>) -> Self {
        let origin = Instant::now();
        Self {
            base_dir: Self::default_base_dir(home), upstream_agent_path: Self::default_upstream_agent_path(home),
            user_ssh_config_path: home.join(".ssh").join("config"), user_ssh_known_hosts_path: home.join(".ssh").join("known_hosts"),
            max_audit_bytes: DEFAULT_MAX_AUDIT_BYTES, approver, op_read: Arc::new(default_op_read),
            wall_clock: Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()),
            mono_clock: Arc::new(move || origin.elapsed().as_secs_f64()), on_state_change,
            prompt_lock: Mutex::new(()), approvals: Mutex::new(HashMap::new()), audit_lock: Mutex::new(()), running: AtomicBool::new(false),
        }
    }
    pub fn policy_path(&self) -> PathBuf { self.base_dir.join("policy.json") }
    pub fn audit_path(&self) -> PathBuf { self.base_dir.join("audit.log") }
    pub fn known_hosts_path(&self) -> PathBuf { self.base_dir.join("known_hosts") }
    pub fn secrets_socket_path(&self) -> PathBuf { self.base_dir.join("secrets.sock") }
    pub fn agent_socket_path(&self) -> PathBuf { self.base_dir.join("agent.sock") }
    pub fn is_running(&self) -> bool { self.running.load(Ordering::SeqCst) }
    fn notify(&self) { if let Some(cb) = &self.on_state_change { cb(); } }
    pub fn ensure_state_files(&self, host_label: &str) -> io::Result<()> {
        make_owner_only_dir(&self.base_dir)?;
        if !self.policy_path().exists() { self.save_policy(&SecretsBrokerPolicy::starter(host_label))?; }
        if !self.audit_path().exists() { write_owner_only_atomically(&self.audit_path(), b"")?; } else { let _ = set_owner_only_file_permissions(&self.audit_path()); }
        Ok(())
    }
    pub fn start(self: &Arc<Self>, starter_host_label: &str) -> Result<(), String> {
        if self.running.load(Ordering::SeqCst) { return Ok(()); }
        self.ensure_state_files(starter_host_label).map_err(|e| e.to_string())?;
        let s_l = transport::bind_socket(&self.secrets_socket_path()).map_err(|e| format!("secrets.sock: {e}"))?;
        let a_l = transport::bind_socket(&self.agent_socket_path()).map_err(|e| { let _ = fs::remove_file(self.secrets_socket_path()); format!("agent.sock: {e}") })?;
        self.running.store(true, Ordering::SeqCst);
        for (listener, is_agent) in [(s_l, false), (a_l, true)] {
            let (this, cb) = (Arc::clone(self), Arc::clone(self));
            std::thread::spawn(move || transport::accept_loop(listener, &this.running, move |s| { let b = Arc::clone(&cb); std::thread::spawn(move || if is_agent { b.handle_agent_stream(s) } else { b.handle_secrets_stream(s) }); }));
        }
        self.notify(); Ok(())
    }
    pub fn stop(&self) {
        let was = self.running.swap(false, Ordering::SeqCst);
        let _ = fs::remove_file(self.secrets_socket_path()); let _ = fs::remove_file(self.agent_socket_path());
        self.revoke_all_approvals(); if was { self.notify(); }
    }
    pub fn revoke_all_approvals(&self) {
        let n = { let mut g = self.approvals.lock().unwrap_or_else(|e| e.into_inner()); let n = g.len(); g.clear(); n };
        if n > 0 { self.notify(); }
    }
    pub fn revoke_approval(&self, id: &str) -> bool {
        let Some(a) = self.approvals.lock().unwrap_or_else(|e| e.into_inner()).remove(id) else { return false };
        if a.seconds_left((self.wall_clock)(), (self.mono_clock)()) <= 0.0 { return false; }
        self.write_audit(json!({ "kind": "ssh-approval", "host": self.load_policy().host_label, "approval": a.id, "decision": "ended" }));
        self.notify(); true
    }
    pub fn active_timed_approvals(&self) -> Vec<SecretsBrokerApprovalSnapshot> {
        if self.load_policy().ssh_approval_max_minutes == 0 { return Vec::new(); }
        let (w, m) = ((self.wall_clock)(), (self.mono_clock)());
        self.prune_and_collect(w, m).into_iter().filter_map(|a| Some(SecretsBrokerApprovalSnapshot { id: a.id.clone(), hosts: a.hosts.clone()?, keys: a.keys.clone()?, why: a.why.clone()?, seconds_left: a.seconds_left(w, m).floor() as u64 })).collect()
    }
    pub fn load_policy(&self) -> SecretsBrokerPolicy {
        let fail = |e: String| { let mut p = SecretsBrokerPolicy::fail_closed_default(); p.ssh_approval_max_minutes = 0; p.error = Some(e); p };
        let Ok(raw) = fs::read(self.policy_path()) else { return fail("policy.json not found or unreadable".into()); };
        let Ok(Value::Object(d)) = serde_json::from_slice::<Value>(&raw) else { return fail("policy.json must be a valid JSON object".into()); };
        let (mut p, mut errs) = (SecretsBrokerPolicy::fail_closed_default(), Vec::new());
        if let Some(v) = d.get("host_label") { match v.as_str().map(|s| clean(s, 40)).filter(|s| !s.is_empty()) { Some(s) => p.host_label = s, None => errs.push("host_label must be a non-empty string") } }
        if let Some(v) = d.get("op_path") { match v.as_str() { Some(s) => p.op_path = s.into(), None => errs.push("op_path must be a string") } }
        if let Some(v) = d.get("allowed_vaults") { match strict_string_list(v) { Some(a) => p.allowed_vaults = a, None => { errs.push("allowed_vaults must be a list of strings"); p.allowed_vaults.clear(); } } }
        if let Some(v) = d.get("ssh_keys") { match strict_string_list(v) { Some(a) => p.ssh_keys = a, None => { errs.push("ssh_keys must be a list of strings"); p.ssh_keys.clear(); } } }
        if let Some(v) = d.get("key_settings") {
            if let Some(o) = v.as_object() && o.values().all(Value::is_object) {
                for (k, kv) in o { let ko = kv.as_object().unwrap(); p.key_settings.insert(k.clone(), KeySetting { cache_seconds: ko.get("cache_seconds").and_then(strict_nonneg_f64), git_signing_only: ko.get("git_signing_only").and_then(Value::as_bool).unwrap_or(false) }); }
            } else { errs.push("key_settings must be an object mapping key names to objects"); p.key_settings.clear(); }
        }
        if let Some(v) = d.get("approval_cache_seconds") { match strict_nonneg_f64(v) { Some(n) => p.approval_cache_seconds = n, None => { errs.push("approval_cache_seconds must be a non-negative number"); p.approval_cache_seconds = 0.0; } } }
        if let Some(v) = d.get("ssh_approval_max_minutes") { match strict_nonneg_usize(v) { Some(n) => p.ssh_approval_max_minutes = n, None => { errs.push("ssh_approval_max_minutes must be a non-negative integer"); p.ssh_approval_max_minutes = 0; } } }
        if let Some(v) = d.get("approval_timeout_seconds") { match strict_nonneg_usize(v).filter(|n| (5..=600).contains(n)) { Some(n) => p.approval_timeout_seconds = n, None => errs.push("approval_timeout_seconds must be an integer between 5 and 600") } }
        if !errs.is_empty() { p.error = Some(errs.join("; ")); }
        p
    }
    pub fn save_policy(&self, policy: &SecretsBrokerPolicy) -> io::Result<()> {
        make_owner_only_dir(&self.base_dir)?;
        let mut bytes = serde_json::to_vec_pretty(&policy.to_json_value()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        bytes.push(b'\n'); write_owner_only_atomically(&self.policy_path(), &bytes)?; self.notify(); Ok(())
    }
    pub fn list_known_hosts(&self) -> Vec<SecretsBrokerKnownHost> { parse_known_hosts(&self.known_hosts_path()) }
    pub fn remove_known_host(&self, alias: &str) -> io::Result<()> {
        let kept: Vec<String> = fs::read_to_string(self.known_hosts_path()).unwrap_or_default().lines().filter(|l| !kh_matches_alias(l, alias)).map(String::from).collect();
        let body = if kept.is_empty() { String::new() } else { format!("{}\n", kept.join("\n")) };
        write_owner_only_atomically(&self.known_hosts_path(), body.as_bytes())?; self.notify(); Ok(())
    }
    pub fn add_known_host_line(&self, alias: &str, line: &str, replace: bool) -> io::Result<()> {
        make_owner_only_dir(&self.base_dir)?;
        let mut lines: Vec<String> = fs::read_to_string(self.known_hosts_path()).unwrap_or_default().lines().map(String::from).collect();
        if replace { lines.retain(|l| !kh_matches_alias(l, alias)); }
        lines.push(line.into());
        write_owner_only_atomically(&self.known_hosts_path(), format!("{}\n", lines.join("\n")).as_bytes())?; self.notify(); Ok(())
    }
    pub fn recent_audit_entries(&self, limit: usize) -> Vec<SecretsBrokerAuditEntry> {
        let text = { let _g = self.audit_lock.lock().unwrap_or_else(|e| e.into_inner()); fs::read_to_string(self.audit_path()).unwrap_or_default() };
        text.lines().rev().take(limit).enumerate().filter_map(|(i, line)| {
            let o = serde_json::from_str::<Value>(line).ok()?.as_object()?.clone();
            let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (ts, kind, decision, host) = (s("ts"), { let k = s("kind"); if k.is_empty() { "event".into() } else { k } }, s("decision"), s("host"));
            let summary = o.get("refs").and_then(strict_string_list).filter(|v| !v.is_empty()).map(|v| v.join(", "))
                .or_else(|| o.get("hosts").and_then(strict_string_list).filter(|v| !v.is_empty()).map(|v| v.join(", ")))
                .or_else(|| o.get("key").and_then(Value::as_str).map(|k| {
                    let u = o.get("user").and_then(Value::as_str).map(|u| format!("{u}@")).unwrap_or_default();
                    let d = o.get("dest").and_then(Value::as_str).map(String::from).or_else(|| o.get("namespace").and_then(Value::as_str).map(|n| format!("sshsig:{n}"))).unwrap_or_default();
                    if d.is_empty() { k.into() } else { format!("{k} → {u}{d}") }
                })).unwrap_or_else(|| o.get("why").or_else(|| o.get("approval")).and_then(Value::as_str).unwrap_or(&kind).into());
            Some(SecretsBrokerAuditEntry { id: format!("{ts}-{i}-{kind}-{decision}"), ts, kind, decision, host, summary, detail: o.get("detail").and_then(Value::as_str).map(String::from) })
        }).collect()
    }
    pub fn process_secrets_request(&self, req: &Value, is_gone: &dyn Fn() -> bool) -> Value {
        let policy = self.load_policy(); let host = policy.host_label.clone(); let action = req.get("action").and_then(Value::as_str);
        if action == Some("ping") {
            let approvals: Vec<Value> = self.active_timed_approvals().into_iter().map(|a| json!({ "id": a.id, "hosts": a.hosts, "keys": a.keys, "why": a.why, "seconds_left": a.seconds_left })).collect();
            let mut r = json!({ "ok": true, "host_label": host, "approvals": approvals });
            if let Some(e) = &policy.error { r["policy_error"] = json!(e); }
            return r;
        }
        if action == Some("ssh-request") { return self.handle_ssh_request(req, &policy, is_gone); }
        if action == Some("ssh-done") {
            return if req.get("id").and_then(Value::as_str).is_some_and(|id| self.revoke_approval(id)) { json!({ "ok": true }) } else { json!({ "ok": false, "error": "no running approval with that ID (it may have ended)" }) };
        }
        if action != Some("read") { return json!({ "ok": false, "error": format!("unsupported action: {}", action.unwrap_or("nil")) }); }
        if let Some(e) = &policy.error && policy.allowed_vaults.is_empty() { return json!({ "ok": false, "error": format!("broker policy error (failing closed): {e}") }); }
        let Some(raw_refs) = req.get("refs").and_then(Value::as_array).filter(|a| !a.is_empty() && a.len() <= MAX_REFS) else { return json!({ "ok": false, "error": format!("refs must be a list of 1-{MAX_REFS} op:// references") }); };
        let (mut refs, mut seen) = (Vec::new(), HashSet::new());
        for item in raw_refs {
            let Some(r) = item.as_str().filter(|s| s.chars().count() <= MAX_REF_LEN && ref_regex().is_match(s)) else { return json!({ "ok": false, "error": format!("not a valid op:// reference: '{}'", clean(&item.to_string(), 120)) }); };
            if seen.insert(r.to_string()) { refs.push(r.to_string()); }
        }
        let who = sanitize_who(req.get("who"));
        for r in &refs {
            let vault = r.strip_prefix("op://").and_then(|s| s.split('/').next()).unwrap_or("");
            if !policy.allowed_vaults.iter().any(|v| v == "*" || v == vault) {
                self.write_audit(json!({ "kind": "secret", "host": host, "refs": refs, "decision": "blocked-vault", "who": who }));
                return json!({ "ok": false, "error": format!("vault '{vault}' is not allowed by the broker policy") });
            }
        }
        let shown = refs.join(", ");
        if shown.chars().count() > MAX_SECRETS_TEXT { return json!({ "ok": false, "error": format!("too many secrets to display in one prompt ({} chars > {MAX_SECRETS_TEXT}); split into smaller requests", shown.chars().count()) }); }
        let secs = policy.approval_cache_seconds; let span = if secs > 0.0 { format!(" for {} min", format_min(secs)) } else { String::new() };
        let requester = describe_requester(req.get("who"), req.get("why").and_then(Value::as_str));
        let reason = if refs.len() == 1 { format!("give {host} the secret {}{span} ({requester})", refs[0]) } else { format!("give {host} {} secrets{span}: {shown} ({requester})", refs.len()) };
        let mut sorted = refs.clone(); sorted.sort();
        let (ok, detail) = self.approve(Some(ApprovalScope::Secret(sorted)), &reason, &policy, secs, is_gone);
        self.write_audit(json!({ "kind": "secret", "host": host, "refs": refs, "decision": if ok { "approved" } else { "denied" }, "detail": detail, "who": who, "why": req.get("why").and_then(Value::as_str).map(|s| clean(s, 120)) }));
        if !ok { return json!({ "ok": false, "error": format!("not approved on this device ({detail})") }); }
        let op_bin = resolve_op_path(&policy.op_path).unwrap_or_else(|| if policy.op_path.is_empty() { default_op_bin_name().into() } else { expand_tilde(&policy.op_path) });
        let mut values = Map::new();
        for r in &refs {
            match (self.op_read)(&op_bin, r) {
                Ok(v) => { values.insert(r.clone(), Value::String(v)); }
                Err(e) => { self.write_audit(json!({ "kind": "secret", "host": host, "refs": [r], "decision": "op-error", "detail": e })); return json!({ "ok": false, "error": format!("op read failed for {r}: {e}") }); }
            }
        }
        json!({ "ok": true, "values": values })
    }
    fn handle_ssh_request(&self, req: &Value, policy: &SecretsBrokerPolicy, is_gone: &dyn Fn() -> bool) -> Value {
        let host = &policy.host_label;
        if let Some(e) = &policy.error && policy.ssh_keys.is_empty() { return json!({ "ok": false, "error": format!("broker policy error (failing closed): {e}") }); }
        let longest = policy.ssh_approval_max_minutes;
        if longest == 0 { return json!({ "ok": false, "error": "timed SSH approvals are turned off in the broker policy" }); }
        let Some(minutes) = req.get("minutes").and_then(strict_nonneg_usize).filter(|m| (1..=longest).contains(m)) else { return json!({ "ok": false, "error": format!("minutes must be a whole number from 1 to {longest}") }); };
        let why = clean(&quote_regex().replace_all(req.get("why").and_then(Value::as_str).unwrap_or(""), "'"), 1000);
        if why.is_empty() || why.chars().count() > MAX_WHY { return json!({ "ok": false, "error": format!("give the reason in one short sentence, at most {MAX_WHY} characters") }); }
        let Some(wanted) = req.get("hosts").and_then(strict_string_list).filter(|v| !v.is_empty() && v.iter().all(|h| h.chars().count() <= 160)) else { return json!({ "ok": false, "error": "list the user@host targets you need" }); };
        let default_user = match req.get("user") { None | Some(Value::Null) => None, Some(v) => match v.as_str().filter(|u| user_regex().is_match(u)) { Some(u) => Some(u), None => return json!({ "ok": false, "error": "invalid SSH username" }) } };
        let mut parsed = Vec::new();
        for entry in &wanted {
            let (u, h) = match entry.rsplit_once('@') { Some(p) => p, None => match default_user { Some(du) => (du, entry.as_str()), None => return json!({ "ok": false, "error": "specify user@host (e.g. alice@web01) or pass --user" }) } };
            if !user_regex().is_match(u) || h.is_empty() { return json!({ "ok": false, "error": format!("invalid target '{}'; expected user@host", clean(entry, 80)) }); }
            parsed.push((u.to_string(), h.to_string()));
        }
        let listed = self.list_known_hosts();
        let unknown: Vec<&str> = parsed.iter().map(|(_, h)| h.as_str()).filter(|h| !listed.iter().any(|e| e.all_names.iter().any(|n| n == h))).collect();
        if !unknown.is_empty() {
            let mut avail = Vec::new(); for e in &listed { if !avail.contains(&e.alias) { avail.push(e.alias.clone()); } }
            let suffix = if avail.is_empty() { " (broker known_hosts is empty)".into() } else { format!(" (listed: {})", avail.join(", ")) };
            return json!({ "ok": false, "error": format!("not in this device's host list: {}{suffix}", clean(&unknown.join(", "), 200)) });
        }
        let (mut seen_t, mut targets) = (HashSet::new(), Vec::new());
        for (u, h) in &parsed { for e in listed.iter().filter(|e| e.all_names.iter().any(|n| n == h)) { if seen_t.insert((e.fingerprint.clone(), u.clone())) { targets.push((e.fingerprint.clone(), e.alias.clone(), u.clone())); } } }
        let display_targets: Vec<String> = targets.iter().map(|(_, c, u)| format!("{u}@{c}")).collect();
        let shown = format_list(&display_targets);
        if shown.chars().count() > MAX_HOSTS_TEXT { return json!({ "ok": false, "error": "too many hosts to show in one prompt: ask for fewer at a time" }); }
        let login_keys: Vec<String> = policy.ssh_keys.iter().filter(|k| !policy.key_settings.get(*k).is_some_and(|ks| ks.git_signing_only)).cloned().collect();
        if login_keys.is_empty() { return json!({ "ok": false, "error": "no login SSH keys are configured in policy.json" }); }
        let selected_keys: Vec<String> = if let Some(rk) = req.get("keys") {
            let Some(req_keys) = strict_string_list(rk) else { return json!({ "ok": false, "error": "keys must be a list of SSH key names" }); };
            let bad: Vec<String> = req_keys.iter().filter(|k| !login_keys.contains(k)).cloned().collect();
            if !bad.is_empty() { return json!({ "ok": false, "error": format!("SSH key not allowed for login: {} (allowed: {})", clean(&bad.join(", "), 120), login_keys.join(", ")) }); }
            let mut d = Vec::new(); for k in req_keys { if !d.contains(&k) { d.push(k); } } d
        } else { login_keys };
        let key_desc = if selected_keys.len() == 1 { format!("SSH key \"{}\"", clean(&selected_keys[0], 60)) } else {
            let joined = format_list(&selected_keys.iter().map(|k| format!("\"{}\"", clean(k, 60))).collect::<Vec<_>>());
            if joined.chars().count() > MAX_KEYS_TEXT { return json!({ "ok": false, "error": "too many SSH keys to show in one prompt: specify --key" }); }
            format!("SSH keys {joined}")
        };
        let prompt = format!("let {host} log into {shown} with {key_desc} for {minutes} min without asking again. Reason: \u{201c}{why}\u{201d} ({})", describe_requester(req.get("who"), None));
        let scopes: HashSet<ApprovalScope> = selected_keys.iter().flat_map(|k| targets.iter().map(move |(fp, _, u)| ApprovalScope::Login { key: k.clone(), host_fp: fp.clone(), user: u.clone() })).collect();
        let (ok, detail, aid) = {
            let _g = self.prompt_lock.lock().unwrap_or_else(|e| e.into_inner());
            let (ok, detail) = self.ask(&clean(&prompt, MAX_PROMPT_LEN), policy, is_gone);
            let id = ok.then(|| self.keep(scopes, (minutes * 60) as f64, Some(display_targets.clone()), Some(selected_keys.clone()), Some(why.clone())));
            (ok, detail, id)
        };
        self.write_audit(json!({ "kind": "ssh-approval", "host": host, "hosts": display_targets, "keys": selected_keys, "minutes": minutes, "decision": if ok { "approved" } else { "denied" }, "detail": detail, "approval": aid, "who": sanitize_who(req.get("who")), "why": why }));
        match aid { Some(id) => json!({ "ok": true, "id": id, "hosts": display_targets, "keys": selected_keys, "minutes": minutes }), None => json!({ "ok": false, "error": format!("not approved on this device ({detail})") }) }
    }
    fn handle_secrets_stream(&self, mut s: transport::BrokerStream) {
        let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
        let (mut buf, mut ch) = (Vec::new(), [0u8; 4096]);
        while buf.len() < 65_536 {
            let cap = ch.len().min(65_536 - buf.len());
            match s.read(&mut ch[..cap]) { Ok(0) | Err(_) => break, Ok(n) => { buf.extend_from_slice(&ch[..n]); if buf.contains(&b'\n') { break; } } }
        }
        let _ = s.set_read_timeout(None);
        let is_gone = || transport::is_hung_up(&s);
        let resp = if buf.len() >= 65_536 && !buf.contains(&b'\n') { json!({ "ok": false, "error": "request too large" }) } else {
            let sl = buf.iter().position(|&b| b == b'\n').map_or(&buf[..], |nl| &buf[..nl]);
            match serde_json::from_slice::<Value>(sl) { Ok(v) if v.is_object() => self.process_secrets_request(&v, &is_gone), _ => json!({ "ok": false, "error": "bad request: invalid JSON" }) }
        };
        if let Ok(mut out) = serde_json::to_vec(&resp) { out.push(b'\n'); let _ = s.write_all(&out); let _ = s.flush(); }
    }
    fn handle_agent_stream(&self, mut client: transport::BrokerStream) {
        let (mut upstream, mut st) = (None::<transport::UpstreamAgent>, AgentConnState::default());
        while let Some(msg) = recv_agent_msg(&mut client) {
            let is_gone = || transport::is_hung_up(&client);
            let mut up = |body: &[u8]| -> Option<Vec<u8>> { if upstream.is_none() { upstream = transport::connect_upstream(&self.upstream_agent_path); } let u = upstream.as_mut()?; send_agent_msg(u, body).ok()?; recv_agent_msg(u) };
            let reply = self.handle_agent_message(&msg, &mut st, &mut up, &is_gone);
            if send_agent_msg(&mut client, &reply).is_err() { break; }
        }
    }
    pub fn handle_agent_message(&self, msg: &[u8], st: &mut AgentConnState, up: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>, is_gone: &dyn Fn() -> bool) -> Vec<u8> {
        let fail = || vec![SSH_AGENT_FAILURE]; let Some(&kind) = msg.first() else { return fail(); };
        let filter_ids = |st: &mut AgentConnState, up: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>| -> Option<Vec<u8>> {
            let resp = up(&[SSH_AGENT_REQ_IDENTITIES])?; if resp.len() < 5 || resp[0] != SSH_AGENT_IDENTITIES_ANSWER { return None; }
            let wanted: HashSet<String> = self.load_policy().ssh_keys.into_iter().collect();
            let count = u32::from_be_bytes([resp[1], resp[2], resp[3], resp[4]]) as usize;
            let (mut off, mut kept) = (5usize, Vec::new()); st.allowed.clear();
            for _ in 0..count {
                let (blob, o1) = get_ssh_string(&resp, off)?; let (com, o2) = get_ssh_string(&resp, o1)?; off = o2;
                let name = String::from_utf8_lossy(com).into_owned();
                if wanted.contains(&name) { let mut e = put_ssh_string(blob); e.extend_from_slice(&put_ssh_string(com)); kept.push(e); st.allowed.insert(blob.to_vec(), name); }
            }
            let mut out = vec![SSH_AGENT_IDENTITIES_ANSWER]; out.extend_from_slice(&(kept.len() as u32).to_be_bytes());
            for k in kept { out.extend_from_slice(&k); } Some(out)
        };
        if kind == SSH_AGENT_REQ_IDENTITIES { return filter_ids(st, up).unwrap_or_else(fail); }
        if kind == SSH_AGENT_SIGN_REQUEST {
            let Some((blob, _)) = get_ssh_string(msg, 1) else { return fail(); };
            if !st.allowed.contains_key(blob) { let _ = filter_ids(st, up); }
            let policy = self.load_policy(); let host = &policy.host_label;
            let Some(name) = st.allowed.get(blob).filter(|n| policy.ssh_keys.contains(n)).cloned() else { self.write_audit(json!({ "kind": "ssh", "host": host, "key": fingerprint(blob), "decision": "blocked-key" })); return fail(); };
            let (ks, ns) = (policy.key_settings.get(&name), sshsig_namespace(msg));
            if ks.is_some_and(|k| k.git_signing_only) && ns.as_deref() != Some("git") { self.write_audit(json!({ "kind": "ssh", "host": host, "key": name, "dest": st.bound_host, "namespace": ns, "decision": "blocked-not-git-signing" })); return fail(); }
            let target = login_target(msg);
            let (mut dest, mut user, mut scope, mut note) = (st.bound_host.clone(), None::<String>, None::<ApprovalScope>, String::new());
            let what = if let Some(ref n) = ns { scope = Some(ApprovalScope::Sign { key: name.clone(), namespace: n.clone() }); format!("sign with SSH key \"{}\" (namespace {})", clean(&name, 60), clean(n, 40)) }
                else if let Some((fp, u)) = &target { let d = self.host_name_for_fp(fp); user = Some(u.clone()); dest = Some(d.clone()); note = " (no reason given)".into(); scope = Some(ApprovalScope::Login { key: name.clone(), host_fp: fp.clone(), user: u.clone() }); format!("use SSH key \"{}\" to log into {}@{d}", clean(&name, 60), clean(u, 40)) }
                else { note = " (no reason given)".into(); format!("use SSH key \"{}\" on {}", clean(&name, 60), dest.as_deref().map_or_else(|| "an unknown host".into(), |d| format!("a host it says is {d}"))) };
            if let Some(ref fwd) = st.forwarded { scope = None; note.push_str(&format!(", asked from {fwd}")); }
            let secs = ks.and_then(|k| k.cache_seconds).unwrap_or(policy.approval_cache_seconds);
            let span = if scope.is_some() && secs > 0.0 { format!("for {} min", format_min(secs)) } else { "once".into() };
            let (ok, detail) = self.approve(scope, &format!("let {host} {what} {span}{note}"), &policy, secs, is_gone);
            self.write_audit(json!({ "kind": "ssh", "host": host, "key": name, "dest": dest, "user": user, "confirmed": ns.is_none().then_some(target.is_some()), "forwarded": st.forwarded, "namespace": ns, "decision": if ok { "approved" } else { "denied" }, "detail": detail }));
            return if ok { up(msg).unwrap_or_else(fail) } else { fail() };
        }
        if kind == SSH_AGENT_EXTENSION {
            if let Some((ext, o1)) = get_ssh_string(msg, 1) && ext == b"session-bind@openssh.com" && let Some((hk, o2)) = get_ssh_string(msg, o1) && let Some((_, o3)) = get_ssh_string(msg, o2) && let Some((_, o4)) = get_ssh_string(msg, o3) {
                let h = self.host_name_for_fp(&fingerprint(hk)); st.bound_host = Some(h.clone()); if o4 < msg.len() && msg[o4] != 0 { st.forwarded = Some(h); }
            }
            return fail();
        }
        fail()
    }
    fn keep(&self, scopes: HashSet<ApprovalScope>, secs: f64, hosts: Option<Vec<String>>, keys: Option<Vec<String>>, why: Option<String>) -> String {
        let mut b = [0u8; 3]; rand::thread_rng().fill_bytes(&mut b); let id = hex::encode(b);
        let (w, m, n) = ((self.wall_clock)(), (self.mono_clock)(), hosts.is_some());
        self.approvals.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), ActiveApproval { id: id.clone(), scopes, hosts, keys, why, start_wall: w, end_wall: w + secs, end_mono: m + secs });
        if n { self.notify(); } id
    }
    fn prune_and_collect(&self, w: f64, m: f64) -> Vec<ActiveApproval> {
        let mut g = self.approvals.lock().unwrap_or_else(|e| e.into_inner()); g.retain(|_, a| a.seconds_left(w, m) > 0.0); g.values().cloned().collect()
    }
    fn covering(&self, scope: &Option<ApprovalScope>, policy: &SecretsBrokerPolicy, secs: f64) -> Option<String> {
        let s = scope.as_ref()?;
        self.prune_and_collect((self.wall_clock)(), (self.mono_clock)()).into_iter().find(|a| (if a.hosts.is_some() { policy.ssh_approval_max_minutes > 0 } else { secs > 0.0 }) && a.scopes.contains(s)).map(|a| a.id)
    }
    fn ask(&self, text: &str, policy: &SecretsBrokerPolicy, is_gone: &dyn Fn() -> bool) -> (bool, String) {
        if is_gone() { return (false, "requester gone".into()); }
        let (ok, d) = (self.approver)(text, policy.approval_timeout_seconds);
        if !ok { (false, d) } else if is_gone() { (false, "requester gone".into()) } else { (true, "approved".into()) }
    }
    fn approve(&self, scope: Option<ApprovalScope>, text: &str, policy: &SecretsBrokerPolicy, secs: f64, is_gone: &dyn Fn() -> bool) -> (bool, String) {
        if let Some(id) = self.covering(&scope, policy, secs) { return (true, format!("covered by approval {id}")); }
        let _g = self.prompt_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = self.covering(&scope, policy, secs) { return (true, format!("covered by approval {id}")); }
        let (ok, d) = self.ask(&clean(text, MAX_PROMPT_LEN), policy, is_gone);
        if ok && let Some(sc) = scope && secs > 0.0 { self.keep(HashSet::from([sc]), secs, None, None, None); }
        (ok, d)
    }
    fn host_name_for_fp(&self, fp: &str) -> String {
        let mut aliases = HashMap::new();
        if let Ok(cfg) = fs::read_to_string(&self.user_ssh_config_path) {
            let mut cur = Vec::new();
            for line in cfg.lines() {
                let mut sp = line.trim().splitn(2, char::is_whitespace);
                let (Some(k), Some(v)) = (sp.next(), sp.next()) else { continue };
                match k.to_ascii_lowercase().as_str() {
                    "host" => cur = v.split_whitespace().filter(|h| !h.contains('*')).map(String::from).collect(),
                    "hostname" => if let Some(f) = cur.first() { aliases.entry(v.trim().trim_matches('"').to_string()).or_insert_with(|| f.clone()); }
                    _ => {}
                }
            }
        }
        let mut names = HashMap::new();
        for e in parse_known_hosts(&self.known_hosts_path()) { names.entry(e.fingerprint).or_insert(e.alias); }
        for e in parse_known_hosts(&self.user_ssh_known_hosts_path) {
            let cl: Vec<String> = e.all_names.iter().map(|h| h.strip_prefix('[').and_then(|s| s.split(']').next()).unwrap_or(h).into()).collect();
            let c = cl.iter().find_map(|h| aliases.get(h).cloned()).or_else(|| cl.into_iter().next()).unwrap_or(e.alias);
            names.entry(e.fingerprint).or_insert(c);
        }
        names.remove(fp).unwrap_or_else(|| format!("{}...", fp.chars().take(22).collect::<String>()))
    }
    fn write_audit(&self, mut fields: Value) {
        let Some(o) = fields.as_object_mut() else { return };
        o.retain(|_, v| !v.is_null());
        if let Some(Value::String(d)) = o.get("detail") { o.insert("detail".into(), Value::String(clean(d, 200))); }
        if let Some(Value::Array(a)) = o.get("refs") { o.insert("refs".into(), Value::Array(a.iter().take(MAX_REFS).filter_map(Value::as_str).map(|s| Value::String(clean(s, MAX_REF_LEN))).collect())); }
        o.insert("ts".into(), Value::String(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)));
        let Ok(mut data) = serde_json::to_vec(&fields) else { return }; data.push(b'\n');
        let _g = self.audit_lock.lock().unwrap_or_else(|e| e.into_inner()); let path = self.audit_path();
        if self.max_audit_bytes > 0 && fs::metadata(&path).is_ok_and(|m| m.len().saturating_add(data.len() as u64) > self.max_audit_bytes) {
            let mut rot = path.as_os_str().to_os_string(); rot.push(".1"); let _ = fs::rename(&path, PathBuf::from(rot));
        }
        let _ = make_owner_only_dir(&self.base_dir);
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) { let _ = f.write_all(&data); let _ = set_owner_only_file_permissions(&path); }
        self.notify();
    }
}

#[derive(Default)] pub struct AgentConnState { pub allowed: HashMap<Vec<u8>, String>, pub bound_host: Option<String>, pub forwarded: Option<String> }
pub fn clean(text: &str, limit: usize) -> String {
    let (mut out, mut sp) = (String::with_capacity(text.len().min(limit)), true);
    for ch in text.nfc() {
        let strip = ch.is_control() || matches!(ch as u32, 0x0300..=0x036F | 0x061C | 0x180E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x20D0..=0x20FF | 0xE000..=0xF8FF | 0xFE20..=0xFE2F | 0xFEFF | 0xFFF9..=0xFFFB | 0xF0000..=0x10FFFF);
        if strip || ch.is_whitespace() { if !sp { out.push(' '); sp = true; } } else { out.push(ch); sp = false; }
    }
    out.trim().chars().take(limit).collect()
}
pub fn fingerprint(blob: &[u8]) -> String { format!("SHA256:{}", B64.encode(Sha256::digest(blob)).trim_end_matches('=')) }
pub fn get_ssh_string(d: &[u8], off: usize) -> Option<(&[u8], usize)> {
    if off.checked_add(4)? > d.len() { return None; }
    let end = off.checked_add(4)?.checked_add(u32::from_be_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]]) as usize)?;
    (end <= d.len()).then(|| (&d[off + 4..end], end))
}
pub fn put_ssh_string(b: &[u8]) -> Vec<u8> { let mut v = Vec::with_capacity(4 + b.len()); v.extend_from_slice(&(b.len() as u32).to_be_bytes()); v.extend_from_slice(b); v }
pub fn sshsig_namespace(req: &[u8]) -> Option<String> {
    let (_, o1) = get_ssh_string(req, 1)?; let (data, _) = get_ssh_string(req, o1)?;
    if data.len() < 10 || &data[..6] != b"SSHSIG" { return None; }
    Some(String::from_utf8_lossy(get_ssh_string(data, 6)?.0).into_owned())
}
pub fn login_target(req: &[u8]) -> Option<(String, String)> {
    let (key, o1) = get_ssh_string(req, 1)?; let (d, _) = get_ssh_string(req, o1)?;
    let (sid, p1) = get_ssh_string(d, 0)?; if sid.is_empty() || p1 >= d.len() || d[p1] != SSH2_MSG_USERAUTH_REQUEST { return None; }
    let (u, p2) = get_ssh_string(d, p1 + 1)?; let (svc, p3) = get_ssh_string(d, p2)?; let (m, p4) = get_ssh_string(d, p3)?;
    if u.is_empty() || svc != b"ssh-connection" || m != b"publickey-hostbound-v00@openssh.com" || p4 >= d.len() || d[p4] != 1 { return None; }
    let (_, p5) = get_ssh_string(d, p4 + 1)?; let (sk, p6) = get_ssh_string(d, p5)?; let (hk, p7) = get_ssh_string(d, p6)?;
    (sk == key && !hk.is_empty() && p7 == d.len()).then(|| (fingerprint(hk), String::from_utf8_lossy(u).into_owned()))
}
fn kh_matches_alias(l: &str, alias: &str) -> bool { let p: Vec<&str> = l.split_whitespace().collect(); p.len() >= 3 && !p[0].starts_with('#') && p[0].split(',').any(|n| n == alias) }
pub fn parse_known_hosts(path: &Path) -> Vec<SecretsBrokerKnownHost> {
    fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| {
        let p: Vec<&str> = l.split_whitespace().collect();
        if p.len() < 3 || p[0].starts_with('|') || p[0].starts_with('@') || p[0].starts_with('#') { return None; }
        let blob = B64.decode(p[2]).ok()?; let names: Vec<String> = p[0].split(',').filter(|s| !s.is_empty()).map(String::from).collect();
        let (alias, fp) = (names.first()?.clone(), fingerprint(&blob));
        Some(SecretsBrokerKnownHost { id: format!("{alias}:{fp}"), alias, all_names: names, key_type: p[1].into(), fingerprint: fp, raw_line: l.into() })
    }).collect()
}
pub fn resolve_op_path(configured: &str) -> Option<String> {
    let c = configured.trim();
    if !c.is_empty() { let p = PathBuf::from(expand_tilde(c)); return is_executable(&p).then(|| p.to_string_lossy().into_owned()); }
    let mut dirs: Vec<PathBuf> = std::env::var("PATH").unwrap_or_default().split(if cfg!(windows) { ';' } else { ':' }).filter(|s| !s.is_empty()).map(PathBuf::from).collect();
    #[cfg(unix)] { dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].into_iter().map(PathBuf::from)); if let Ok(h) = std::env::var("HOME") { dirs.push(PathBuf::from(h).join(".local/bin")); } }
    #[cfg(windows)] { if let Ok(la) = std::env::var("LOCALAPPDATA") { dirs.extend([PathBuf::from(&la).join(r"Microsoft\WinGet\Links"), PathBuf::from(&la).join(r"1Password\app\8")]); } dirs.push(PathBuf::from(r"C:\Program Files\1Password CLI")); }
    dirs.into_iter().map(|d| d.join(default_op_bin_name())).find(|p| is_executable(p) && fs::canonicalize(p).ok().and_then(|c| c.file_stem().map(|s| s.to_string_lossy().into_owned())).as_deref() != Some("op-remote")).map(|p| p.to_string_lossy().into_owned())
}
fn default_op_bin_name() -> &'static str { if cfg!(windows) { "op.exe" } else { "op" } }
fn is_executable(p: &Path) -> bool {
    let Ok(m) = fs::metadata(p) else { return false }; if !m.is_file() { return false; }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; m.permissions().mode() & 0o111 != 0 }
    #[cfg(windows)] { true }
}
fn expand_tilde(s: &str) -> String {
    let h = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    if s == "~" { h } else if let Some(r) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) { PathBuf::from(h).join(r).to_string_lossy().into_owned() } else { s.into() }
}
pub fn default_op_read(op_path: &str, r: &str) -> Result<String, String> {
    let mut cmd = Command::new(op_path); cmd.args(["read", "--no-newline", r]);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    let out = cmd.output().map_err(|_| format!("1Password CLI not found at '{op_path}'"))?;
    if !out.status.success() { let e = String::from_utf8_lossy(&out.stderr); return Err(e.lines().rev().find(|l| !l.trim().is_empty()).map_or_else(|| format!("op exit {:?}", out.status.code()), |l| l.trim().into())); }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
fn ref_regex() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new(r"^op://[^/\x00-\x1f]+/[^/\x00-\x1f]+/[^\x00-\x1f]+$").unwrap()) }
fn user_regex() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new(r"^[A-Za-z0-9._-]{1,64}$").unwrap()) }
fn quote_regex() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new("[\"\u{2018}-\u{201f}\u{00ab}\u{00bb}\u{2039}\u{203a}\u{300c}-\u{300f}\u{ff02}]").unwrap()) }
fn strict_string_list(v: &Value) -> Option<Vec<String>> { v.as_array()?.iter().map(|i| i.as_str().filter(|s| !s.is_empty()).map(String::from)).collect() }
fn strict_nonneg_f64(v: &Value) -> Option<f64> { (!v.is_boolean()).then(|| v.as_f64()).flatten().filter(|n| n.is_finite() && *n >= 0.0) }
fn strict_nonneg_usize(v: &Value) -> Option<usize> { if v.is_boolean() { return None; } v.as_u64().and_then(|u| usize::try_from(u).ok()).or_else(|| v.as_f64().filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0 && *n <= usize::MAX as f64).map(|n| n as usize)) }
fn sanitize_who(raw: Option<&Value>) -> Value {
    let Some(d) = raw.and_then(Value::as_object) else { return Value::Null };
    let mut o = Map::new();
    for (k, lim) in [("agent", 60), ("cmd", 120), ("cwd", 120)] { if let Some(s) = d.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) { o.insert(k.into(), Value::String(clean(s, lim))); } }
    if let Some(p) = d.get("pid").and_then(strict_nonneg_usize) { o.insert("pid".into(), json!(p)); }
    if o.is_empty() { Value::Null } else { Value::Object(o) }
}
fn describe_requester(who: Option<&Value>, why: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(d) = who.and_then(Value::as_object) {
        if let Some(a) = d.get("agent").and_then(Value::as_str).filter(|s| !s.is_empty()) { parts.push(clean(a, 40)); }
        else if let Some(c) = d.get("cmd").and_then(Value::as_str).filter(|s| !s.is_empty()) { parts.push(clean(c, 60)); }
        if let Some(w) = d.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()) { parts.push(format!("in {}", clean(w, 60))); }
    }
    let mut text = if parts.is_empty() { "unknown process".into() } else { parts.join(" ") };
    if let Some(w) = why.filter(|s| !s.is_empty()) { text.push_str(&format!("; reason: {}", clean(w, 80))); } text
}
fn format_list(items: &[String]) -> String { if items.len() <= 1 { items.first().cloned().unwrap_or_default() } else { format!("{} and {}", items[..items.len() - 1].join(", "), items[items.len() - 1]) } }
fn format_min(s: f64) -> String { let m = s / 60.0; if m.fract() == 0.0 { format!("{}", m as u64) } else { format!("{m:.1}") } }
fn recv_agent_msg(r: &mut impl Read) -> Option<Vec<u8>> {
    let mut hdr = [0u8; 4]; r.read_exact(&mut hdr).ok()?; let len = u32::from_be_bytes(hdr) as usize;
    if len == 0 || len > 256 * 1024 { return None; } let mut buf = vec![0u8; len]; r.read_exact(&mut buf).ok()?; Some(buf)
}
fn send_agent_msg(w: &mut impl Write, b: &[u8]) -> io::Result<()> { w.write_all(&(b.len() as u32).to_be_bytes())?; w.write_all(b)?; w.flush() }

#[cfg(unix)] mod transport {
    use std::{fs::{self, Permissions}, io, os::unix::{fs::PermissionsExt, net::{UnixListener, UnixStream}}, path::Path, sync::atomic::{AtomicBool, Ordering}, time::Duration};
    pub type BrokerStream = UnixStream; pub type UpstreamAgent = UnixStream;
    pub fn bind_socket(path: &Path) -> io::Result<UnixListener> {
        if path.exists() { if UnixStream::connect(path).is_ok() { return Err(io::Error::new(io::ErrorKind::AddrInUse, "socket already active")); } let _ = fs::remove_file(path); }
        let l = UnixListener::bind(path)?; fs::set_permissions(path, Permissions::from_mode(0o600))?; l.set_nonblocking(true)?; Ok(l)
    }
    pub fn accept_loop(l: UnixListener, running: &AtomicBool, serve: impl Fn(BrokerStream)) {
        while running.load(Ordering::SeqCst) {
            match l.accept() { Ok((s, _)) => { let _ = s.set_nonblocking(false); if verify_peer_uid(&s) { serve(s); } } Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(60)), Err(_) => break }
        }
    }
    #[cfg(target_os = "linux")] fn verify_peer_uid(s: &UnixStream) -> bool {
        use std::os::unix::io::AsRawFd;
        let (mut c, mut len) = (libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX }, std::mem::size_of::<libc::ucred>() as libc::socklen_t);
        unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut c as *mut libc::ucred).cast(), &mut len) == 0 && c.uid == libc::geteuid() }
    }
    #[cfg(not(target_os = "linux"))] fn verify_peer_uid(_: &UnixStream) -> bool { true }
    pub fn is_hung_up(s: &UnixStream) -> bool {
        #[cfg(target_os = "linux")] { use std::os::unix::io::AsRawFd; let mut b = 0u8; let n = unsafe { libc::recv(s.as_raw_fd(), (&mut b as *mut u8).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) }; n == 0 || (n < 0 && !matches!(io::Error::last_os_error().raw_os_error(), Some(e) if e == libc::EAGAIN || e == libc::EWOULDBLOCK)) }
        #[cfg(not(target_os = "linux"))] { s.peer_addr().is_err() }
    }
    pub fn connect_upstream(path: &str) -> Option<UpstreamAgent> { UnixStream::connect(path).ok() }
}
#[cfg(windows)] mod transport {
    use std::{fs::{self, File, OpenOptions}, io, mem::MaybeUninit, path::Path, sync::atomic::{AtomicBool, Ordering}, time::Duration};
    use socket2::{Domain, SockAddr, Socket, Type};
    use crate::storage::set_owner_only_file_permissions;
    pub type BrokerStream = Socket; pub type UpstreamAgent = File;
    pub fn bind_socket(path: &Path) -> io::Result<Socket> {
        let _ = fs::remove_file(path);
        let sock = Socket::new(Domain::from(1), Type::STREAM, None)?;
        sock.bind(&SockAddr::unix(path)?)?; let _ = set_owner_only_file_permissions(path); sock.listen(16)?; sock.set_nonblocking(true)?; Ok(sock)
    }
    pub fn accept_loop(l: Socket, running: &AtomicBool, serve: impl Fn(BrokerStream)) {
        while running.load(Ordering::SeqCst) {
            match l.accept() { Ok((s, _)) => { let _ = s.set_nonblocking(false); serve(s); } Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(60)), Err(_) => break }
        }
    }
    pub fn is_hung_up(s: &Socket) -> bool {
        let _ = s.set_nonblocking(true); let mut b = [MaybeUninit::uninit(); 1];
        let hung = match s.peek(&mut b) { Ok(0) => true, Ok(_) => false, Err(e) => e.kind() != io::ErrorKind::WouldBlock };
        let _ = s.set_nonblocking(false); hung
    }
    pub fn connect_upstream(path: &str) -> Option<UpstreamAgent> { OpenOptions::new().read(true).write(true).open(path).ok() }
}

#[cfg(test)] mod tests {
    use super::*; use std::sync::atomic::AtomicUsize;
    fn hostbound(k: &[u8], hk: &[u8], u: &str) -> Vec<u8> {
        let mut p = put_ssh_string(b"sess"); p.push(SSH2_MSG_USERAUTH_REQUEST);
        for x in [u.as_bytes(), b"ssh-connection", b"publickey-hostbound-v00@openssh.com"] { p.extend_from_slice(&put_ssh_string(x)); }
        p.push(1); for x in [b"ssh-ed25519".as_slice(), k, hk] { p.extend_from_slice(&put_ssh_string(x)); }
        let mut m = vec![SSH_AGENT_SIGN_REQUEST]; m.extend_from_slice(&put_ssh_string(k)); m.extend_from_slice(&put_ssh_string(&p)); m.extend_from_slice(&0u32.to_be_bytes()); m
    }
    #[test] fn policy_secrets_ssh_proxy_hostbound_git_signing_dual_clock_and_audit() {
        let dir = tempfile::tempdir().unwrap(); let (wall, mono, calls) = (Arc::new(Mutex::new(1000.0)), Arc::new(Mutex::new(100.0)), Arc::new(AtomicUsize::new(0)));
        let (c, w, m) = (Arc::clone(&calls), Arc::clone(&wall), Arc::clone(&mono));
        let b = SecretsBroker { base_dir: dir.path().into(), upstream_agent_path: dir.path().join("missing.sock").to_string_lossy().into(), user_ssh_config_path: dir.path().join("cfg"), user_ssh_known_hosts_path: dir.path().join("kh"), max_audit_bytes: 2048, approver: Arc::new(move |_, _| { c.fetch_add(1, Ordering::SeqCst); (true, "approved".into()) }), op_read: Arc::new(|_, r| Ok(format!("VAL({r})"))), wall_clock: Arc::new(move || *w.lock().unwrap()), mono_clock: Arc::new(move || *m.lock().unwrap()), on_state_change: None, prompt_lock: Mutex::new(()), approvals: Mutex::new(HashMap::new()), audit_lock: Mutex::new(()), running: AtomicBool::new(false) };
        fs::write(b.policy_path(), br#"{"allowed_vaults":[123],"ssh_approval_max_minutes":true}"#).unwrap();
        let bad = b.load_policy(); assert!(bad.error.is_some() && bad.allowed_vaults.is_empty() && bad.ssh_approval_max_minutes == 0);
        assert_eq!(b.process_secrets_request(&json!({"action":"read","refs":["op://Agents/A/k"]}), &|| false)["ok"], false);
        assert_eq!(clean("e\u{0301}\u{202E}evil\x07\n  host", 40), "\u{00e9} evil host");
        let mut p = SecretsBrokerPolicy::starter("devbox"); p.ssh_keys = vec!["login-key".into(), "git-key".into()]; p.key_settings.insert("git-key".into(), KeySetting { cache_seconds: Some(60.0), git_signing_only: true }); b.save_policy(&p).unwrap();
        assert_eq!(b.process_secrets_request(&json!({"action":"read","refs":["op://Personal/X/y"]}), &|| false)["ok"], false);
        assert_eq!(b.process_secrets_request(&json!({"action":"read","refs":["op://Agents/bad"]}), &|| false)["ok"], false);
        let big: Vec<String> = (0..12).map(|i| format!("op://Agents/LongSecretName_{i:02}/very_long_field_name_value")).collect();
        assert_eq!(b.process_secrets_request(&json!({"action":"read","refs":big}), &|| false)["ok"], false);
        assert_eq!(b.process_secrets_request(&json!({"action":"read","refs":["op://Agents/A/k"]}), &|| true)["ok"], false);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let ok = b.process_secrets_request(&json!({"action":"read","refs":["op://Agents/A/k"],"why":"deploy"}), &|| false);
        assert_eq!(ok["ok"], true); assert_eq!(ok["values"]["op://Agents/A/k"], "VAL(op://Agents/A/k)");
        assert!(!fs::read_to_string(b.audit_path()).unwrap().contains("VAL(op://Agents/A/k)"));
        let (hk, lk, gk) = (b"ssh-ed25519-hostkey-bytes", b"login-key-blob", b"git-key-blob");
        b.add_known_host_line("web01", &format!("web01 ssh-ed25519 {}", B64.encode(hk)), false).unwrap();
        let rr = b.process_secrets_request(&json!({"action":"ssh-request","hosts":["alice@web01"],"minutes":10,"why":"deploy release"}), &|| false);
        assert_eq!(rr["ok"], true); assert_eq!(rr["keys"], json!(["login-key"])); let aid = rr["id"].as_str().unwrap().to_string();
        let mut up = |m: &[u8]| -> Option<Vec<u8>> { if m == [SSH_AGENT_REQ_IDENTITIES] { let mut o = vec![SSH_AGENT_IDENTITIES_ANSWER]; o.extend_from_slice(&3u32.to_be_bytes()); for (bl, nm) in [(lk.as_slice(), "login-key"), (gk.as_slice(), "git-key"), (b"u".as_slice(), "secret-key")] { o.extend_from_slice(&put_ssh_string(bl)); o.extend_from_slice(&put_ssh_string(nm.as_bytes())); } Some(o) } else { Some(vec![14, 0, 0, 0, 2, b'o', b'k']) } };
        let mut st = AgentConnState::default();
        let idr = b.handle_agent_message(&[SSH_AGENT_REQ_IDENTITIES], &mut st, &mut up, &|| false);
        assert_eq!(u32::from_be_bytes([idr[1], idr[2], idr[3], idr[4]]), 2);
        let before = calls.load(Ordering::SeqCst); let sm = hostbound(lk, hk, "alice");
        assert_eq!(b.handle_agent_message(&sm, &mut st, &mut up, &|| false)[0], 14); assert_eq!(calls.load(Ordering::SeqCst), before);
        assert_eq!(b.handle_agent_message(&hostbound(gk, hk, "alice"), &mut st, &mut up, &|| false), vec![SSH_AGENT_FAILURE]);
        let mut sd = b"SSHSIG".to_vec(); sd.extend_from_slice(&put_ssh_string(b"git")); let mut gm = vec![SSH_AGENT_SIGN_REQUEST]; gm.extend_from_slice(&put_ssh_string(gk)); gm.extend_from_slice(&put_ssh_string(&sd));
        assert_eq!(b.handle_agent_message(&gm, &mut st, &mut up, &|| false)[0], 14);
        let mut ext = vec![SSH_AGENT_EXTENSION]; for x in [b"session-bind@openssh.com".as_slice(), hk, b"sid", b"sig"] { ext.extend_from_slice(&put_ssh_string(x)); } ext.push(1);
        assert_eq!(b.handle_agent_message(&ext, &mut st, &mut up, &|| false), vec![SSH_AGENT_FAILURE]);
        let bf = calls.load(Ordering::SeqCst); assert_eq!(b.handle_agent_message(&sm, &mut st, &mut up, &|| false)[0], 14); assert_eq!(calls.load(Ordering::SeqCst), bf + 1);
        assert_eq!(b.handle_agent_message(&[17, 1, 2, 3], &mut st, &mut up, &|| false), vec![SSH_AGENT_FAILURE]);
        *wall.lock().unwrap() = 500.0; assert!(b.active_timed_approvals().is_empty()); *wall.lock().unwrap() = 1005.0; assert!(!b.revoke_approval(&aid));
    }
}
