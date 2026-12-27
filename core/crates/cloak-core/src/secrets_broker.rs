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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
use crate::storage::{
    make_owner_only_dir, read_tail_lines_adaptive, set_owner_only_file_permissions,
    write_owner_only_atomically,
};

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

struct ActiveBrokerGen {
    running: Arc<AtomicBool>,
    stop_signal: Arc<transport::StopSignal>,
}

impl Drop for ActiveBrokerGen {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.stop_signal.wake();
    }
}

pub struct SecretsBroker {
    pub base_dir: PathBuf,
    pub socket_dir: Option<PathBuf>,
    pub upstream_agent_path: String,
    pub user_ssh_config_path: PathBuf,
    pub user_ssh_known_hosts_path: PathBuf,
    pub max_audit_bytes: u64,
    approver: ApproverFn,
    op_read: OpReadFn,
    wall_clock: ClockFn,
    mono_clock: ClockFn,
    on_state_change: Option<StateChangeFn>,
    prompt_lock: Mutex<()>,
    approvals: Mutex<HashMap<String, ActiveApproval>>,
    audit_lock: Mutex<()>,
    lifecycle_lock: Mutex<()>,
    active_gen: Mutex<Option<ActiveBrokerGen>>,
    stop_epoch: AtomicU64,
    revoke_epoch: AtomicU64,
    running: AtomicBool,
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
            base_dir: Self::default_base_dir(home), socket_dir: None, upstream_agent_path: Self::default_upstream_agent_path(home),
            user_ssh_config_path: home.join(".ssh").join("config"), user_ssh_known_hosts_path: home.join(".ssh").join("known_hosts"),
            max_audit_bytes: DEFAULT_MAX_AUDIT_BYTES, approver, op_read: Arc::new(default_op_read),
            wall_clock: Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()),
            mono_clock: Arc::new(move || origin.elapsed().as_secs_f64()), on_state_change,
            prompt_lock: Mutex::new(()), approvals: Mutex::new(HashMap::new()), audit_lock: Mutex::new(()),
            lifecycle_lock: Mutex::new(()), active_gen: Mutex::new(None), stop_epoch: AtomicU64::new(0), revoke_epoch: AtomicU64::new(0), running: AtomicBool::new(false),
        }
    }
    pub fn with_op_read(mut self, op_read: OpReadFn) -> Self { self.op_read = op_read; self }
    pub fn with_clocks(mut self, wall_clock: ClockFn, mono_clock: ClockFn) -> Self { self.wall_clock = wall_clock; self.mono_clock = mono_clock; self }
    pub fn policy_path(&self) -> PathBuf { self.base_dir.join("policy.json") }
    pub fn audit_path(&self) -> PathBuf { self.base_dir.join("audit.log") }
    pub fn known_hosts_path(&self) -> PathBuf { self.base_dir.join("known_hosts") }
    pub fn socket_base_dir(&self) -> &Path { self.socket_dir.as_deref().unwrap_or(&self.base_dir) }
    pub fn secrets_socket_path(&self) -> PathBuf { self.socket_base_dir().join("secrets.sock") }
    pub fn agent_socket_path(&self) -> PathBuf { self.socket_base_dir().join("agent.sock") }
    pub fn is_running(&self) -> bool { self.running.load(Ordering::SeqCst) }
    fn notify(&self) { if let Some(cb) = &self.on_state_change { cb(); } }
    pub fn ensure_state_files(&self, host_label: &str) -> io::Result<()> {
        make_owner_only_dir(&self.base_dir)?;
        if !self.policy_path().exists() { self.save_policy(&SecretsBrokerPolicy::starter(host_label))?; }
        if !self.audit_path().exists() { write_owner_only_atomically(&self.audit_path(), b"")?; } else { let _ = set_owner_only_file_permissions(&self.audit_path()); }
        Ok(())
    }
    pub fn start(self: &Arc<Self>, starter_host_label: &str) -> Result<(), String> {
        {
            let _life = self.lifecycle_lock.lock().unwrap_or_else(|e| e.into_inner());
            if self.running.load(Ordering::SeqCst) { return Ok(()); }
            self.ensure_state_files(starter_host_label).map_err(|e| e.to_string())?;
            if let Some(sdir) = &self.socket_dir { make_owner_only_dir(sdir).map_err(|e| e.to_string())?; }
            let stop_signal = Arc::new(
                transport::StopSignal::new().map_err(|e| format!("wakeup pipe: {e}"))?,
            );
            let s_l = transport::bind_socket(&self.secrets_socket_path())
                .map_err(|e| format!("secrets.sock: {e}"))?;
            let a_l = transport::bind_socket(&self.agent_socket_path()).map_err(|e| {
                let _ = fs::remove_file(self.secrets_socket_path());
                format!("agent.sock: {e}")
            })?;
            let gen_running = Arc::new(AtomicBool::new(true));
            *self.active_gen.lock().unwrap_or_else(|e| e.into_inner()) = Some(ActiveBrokerGen {
                running: Arc::clone(&gen_running),
                stop_signal: Arc::clone(&stop_signal),
            });
            self.running.store(true, Ordering::SeqCst);
            for (listener, is_agent) in [(s_l, false), (a_l, true)] {
                let (cb, gen_flag, stop_sig) = (
                    Arc::clone(self),
                    Arc::clone(&gen_running),
                    Arc::clone(&stop_signal),
                );
                std::thread::spawn(move || {
                    let serve_gen = Arc::clone(&gen_flag);
                    transport::accept_loop(listener, &gen_flag, &stop_sig, move |s| {
                        let (b, cg) = (Arc::clone(&cb), Arc::clone(&serve_gen));
                        std::thread::spawn(move || {
                            if is_agent {
                                b.handle_agent_stream(s, &cg)
                            } else {
                                b.handle_secrets_stream(s, &cg)
                            }
                        });
                    });
                });
            }
        }
        self.notify(); Ok(())
    }
    pub fn stop(&self) {
        let was = {
            let _life = self.lifecycle_lock.lock().unwrap_or_else(|e| e.into_inner());
            let was = self.running.swap(false, Ordering::SeqCst);
            if let Some(gen_state) = self
                .active_gen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                gen_state.running.store(false, Ordering::SeqCst);
                gen_state.stop_signal.wake();
            }
            self.stop_epoch.fetch_add(1, Ordering::SeqCst);
            self.revoke_epoch.fetch_add(1, Ordering::SeqCst);
            let _ = fs::remove_file(self.secrets_socket_path());
            let _ = fs::remove_file(self.agent_socket_path());
            was
        };
        self.revoke_all_approvals(); if was { self.notify(); }
    }
    pub fn revoke_all_approvals(&self) {
        self.revoke_epoch.fetch_add(1, Ordering::SeqCst);
        let n = { let mut g = self.approvals.lock().unwrap_or_else(|e| e.into_inner()); let n = g.len(); g.clear(); n };
        if n > 0 { self.notify(); }
    }
    pub fn revoke_approval(&self, id: &str) -> bool {
        let Some(a) = self.approvals.lock().unwrap_or_else(|e| e.into_inner()).remove(id) else { return false };
        if a.seconds_left((self.wall_clock)(), (self.mono_clock)()) <= 0.0 { return false; }
        self.write_audit(json!({ "kind": "ssh-approval", "host": self.load_policy().host_label, "approval": a.id, "decision": "ended" }));
        self.notify(); true
    }
    pub fn active_timed_approvals_for_policy(
        &self,
        policy: &SecretsBrokerPolicy,
    ) -> Vec<SecretsBrokerApprovalSnapshot> {
        if policy.ssh_approval_max_minutes == 0 {
            return Vec::new();
        }
        let (w, m) = ((self.wall_clock)(), (self.mono_clock)());
        self.prune_and_collect(w, m)
            .into_iter()
            .filter_map(|a| {
                Some(SecretsBrokerApprovalSnapshot {
                    id: a.id.clone(),
                    hosts: a.hosts.clone()?,
                    keys: a.keys.clone()?,
                    why: a.why.clone()?,
                    seconds_left: a.seconds_left(w, m).floor() as u64,
                })
            })
            .collect()
    }
    pub fn active_timed_approvals(&self) -> Vec<SecretsBrokerApprovalSnapshot> {
        self.active_timed_approvals_for_policy(&self.load_policy())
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
                for (k, kv) in o {
                    let ko = kv.as_object().unwrap();
                    let cache_seconds = match ko.get("cache_seconds") {
                        None | Some(Value::Null) => None,
                        Some(cv) => match strict_nonneg_f64(cv) {
                            Some(n) => Some(n),
                            None => { errs.push("key_settings.cache_seconds must be a non-negative number"); None }
                        },
                    };
                    let git_signing_only = match ko.get("git_signing_only") {
                        None | Some(Value::Null) => false,
                        Some(gv) => match gv.as_bool() {
                            Some(b) => b,
                            None => { errs.push("key_settings.git_signing_only must be a boolean"); false }
                        },
                    };
                    p.key_settings.insert(k.clone(), KeySetting { cache_seconds, git_signing_only });
                }
            } else { errs.push("key_settings must be an object mapping key names to objects"); p.key_settings.clear(); }
        }
        if let Some(v) = d.get("approval_cache_seconds") { match strict_nonneg_f64(v) { Some(n) => p.approval_cache_seconds = n, None => { errs.push("approval_cache_seconds must be a non-negative number"); p.approval_cache_seconds = 0.0; } } }
        if let Some(v) = d.get("ssh_approval_max_minutes") { match strict_nonneg_usize(v) { Some(n) => p.ssh_approval_max_minutes = n, None => { errs.push("ssh_approval_max_minutes must be a non-negative integer"); p.ssh_approval_max_minutes = 0; } } }
        if let Some(v) = d.get("approval_timeout_seconds") { match strict_nonneg_usize(v).filter(|n| (5..=600).contains(n)) { Some(n) => p.approval_timeout_seconds = n, None => errs.push("approval_timeout_seconds must be an integer between 5 and 600") } }
        if !errs.is_empty() {
            p.allowed_vaults.clear();
            p.ssh_keys.clear();
            p.key_settings.clear();
            p.ssh_approval_max_minutes = 0;
            p.error = Some(errs.join("; "));
        }
        p
    }
    pub fn save_policy(&self, policy: &SecretsBrokerPolicy) -> io::Result<()> {
        make_owner_only_dir(&self.base_dir)?;
        let mut bytes = serde_json::to_vec_pretty(&policy.to_json_value()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        bytes.push(b'\n'); write_owner_only_atomically(&self.policy_path(), &bytes)?; self.revoke_all_approvals(); self.notify(); Ok(())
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
        if limit == 0 {
            return Vec::new();
        }
        let _g = self.audit_lock.lock().unwrap_or_else(|e| e.into_inner());
        read_tail_lines_adaptive(&self.audit_path(), |lines, reached_start| {
            let tail: Vec<&[u8]> = lines.take(limit).collect();
            if tail.len() < limit && !reached_start {
                return None;
            }
            Some(
                tail.into_iter()
                    .enumerate()
                    .filter_map(|(i, line)| parse_audit_entry(i, line))
                    .collect(),
            )
        })
        .ok()
        .flatten()
        .unwrap_or_default()
    }
    pub fn process_secrets_request(&self, req: &Value, is_gone: &dyn Fn() -> bool) -> Value {
        let policy = self.load_policy();
        let host = policy.host_label.clone();
        let action = req.get("action").and_then(Value::as_str);
        if action == Some("ping") {
            let approvals: Vec<Value> = self
                .active_timed_approvals_for_policy(&policy)
                .into_iter()
                .map(|a| {
                    json!({
                        "id": a.id,
                        "hosts": a.hosts,
                        "keys": a.keys,
                        "why": a.why,
                        "seconds_left": a.seconds_left,
                    })
                })
                .collect();
            let mut r = json!({ "ok": true, "host_label": host, "approvals": approvals });
            if let Some(e) = &policy.error {
                r["policy_error"] = json!(e);
            }
            return r;
        }
        if action == Some("ssh-request") { return self.handle_ssh_request(req, &policy, is_gone); }
        if action == Some("ssh-done") {
            return if req.get("id").and_then(Value::as_str).is_some_and(|id| self.revoke_approval(id)) { json!({ "ok": true }) } else { json!({ "ok": false, "error": "no running approval with that ID (it may have ended)" }) };
        }
        if action != Some("read") { return json!({ "ok": false, "error": format!("unsupported action: {}", action.unwrap_or("nil")) }); }
        if let Some(e) = &policy.error { return json!({ "ok": false, "error": format!("broker policy error (requests blocked until fixed): {e}") }); }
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
        let vaults_still_allowed = |fresh: &SecretsBrokerPolicy| -> Option<String> {
            if let Some(e) = &fresh.error { return Some(format!("policy error: {e}")); }
            for r in &refs {
                let vault = r.strip_prefix("op://").and_then(|s| s.split('/').next()).unwrap_or("");
                if !fresh.allowed_vaults.iter().any(|v| v == "*" || v == vault) {
                    return Some(format!("vault '{vault}' no longer allowed by policy"));
                }
            }
            None
        };
        let (ok, detail) = self.approve(Some(ApprovalScope::Secret(sorted)), &reason, &policy, secs, is_gone, &vaults_still_allowed);
        self.write_audit(json!({ "kind": "secret", "host": host, "refs": refs, "decision": if ok { "approved" } else { "denied" }, "detail": detail, "who": who, "why": req.get("why").and_then(Value::as_str).map(|s| clean(s, 120)) }));
        if !ok { return json!({ "ok": false, "error": format!("not approved on this device ({detail})") }); }
        let live_policy = self.load_policy();
        if let Some(reason) = vaults_still_allowed(&live_policy) {
            return json!({ "ok": false, "error": format!("not approved on this device ({reason})") });
        }
        let op_bin = resolve_op_path(&live_policy.op_path).unwrap_or_else(|| if live_policy.op_path.is_empty() { default_op_bin_name().into() } else { expand_tilde(&live_policy.op_path) });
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
        if let Some(e) = &policy.error { return json!({ "ok": false, "error": format!("broker policy error (requests blocked until fixed): {e}") }); }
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
            if !ok {
                (false, detail, None)
            } else {
                let fresh = self.load_policy();
                let blocked_reason = if let Some(e) = &fresh.error {
                    Some(format!("policy error: {e}"))
                } else if fresh.ssh_approval_max_minutes == 0 || minutes > fresh.ssh_approval_max_minutes {
                    Some("timed SSH approvals no longer allowed by policy".into())
                } else if !selected_keys.iter().all(|k| {
                    fresh.ssh_keys.contains(k)
                        && !fresh.key_settings.get(k).is_some_and(|ks| ks.git_signing_only)
                }) {
                    Some("SSH key no longer allowed for login by policy".into())
                } else {
                    None
                };
                if let Some(reason) = blocked_reason {
                    (false, reason, None)
                } else {
                    let id = self.keep(scopes, (minutes * 60) as f64, Some(display_targets.clone()), Some(selected_keys.clone()), Some(why.clone()));
                    (true, detail, Some(id))
                }
            }
        };
        self.write_audit(json!({ "kind": "ssh-approval", "host": host, "hosts": display_targets, "keys": selected_keys, "minutes": minutes, "decision": if ok { "approved" } else { "denied" }, "detail": detail, "approval": aid, "who": sanitize_who(req.get("who")), "why": why }));
        match aid { Some(id) => json!({ "ok": true, "id": id, "hosts": display_targets, "keys": selected_keys, "minutes": minutes }), None => json!({ "ok": false, "error": format!("not approved on this device ({detail})") }) }
    }
    fn handle_secrets_stream(&self, mut s: transport::BrokerStream, gen_running: &AtomicBool) {
        let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
        let (mut buf, mut ch) = (Vec::new(), [0u8; 4096]);
        while buf.len() < 65_536 && gen_running.load(Ordering::SeqCst) {
            let cap = ch.len().min(65_536 - buf.len());
            match s.read(&mut ch[..cap]) { Ok(0) | Err(_) => break, Ok(n) => { buf.extend_from_slice(&ch[..n]); if buf.contains(&b'\n') { break; } } }
        }
        if !gen_running.load(Ordering::SeqCst) { return; }
        let _ = s.set_read_timeout(None);
        let is_gone = || !gen_running.load(Ordering::SeqCst) || transport::is_hung_up(&s);
        let resp = if buf.len() >= 65_536 && !buf.contains(&b'\n') { json!({ "ok": false, "error": "request too large" }) } else {
            let sl = buf.iter().position(|&b| b == b'\n').map_or(&buf[..], |nl| &buf[..nl]);
            match serde_json::from_slice::<Value>(sl) { Ok(v) if v.is_object() => self.process_secrets_request(&v, &is_gone), _ => json!({ "ok": false, "error": "bad request: invalid JSON" }) }
        };
        if gen_running.load(Ordering::SeqCst) && let Ok(mut out) = serde_json::to_vec(&resp) { out.push(b'\n'); let _ = s.write_all(&out); let _ = s.flush(); }
    }
    fn handle_agent_stream(&self, mut client: transport::BrokerStream, gen_running: &AtomicBool) {
        let (mut upstream, mut st) = (None::<transport::UpstreamAgent>, AgentConnState::default());
        loop {
            let _ = client.set_read_timeout(Some(Duration::from_millis(250)));
            let Some(msg) = recv_agent_msg_while(&mut client, gen_running) else { break };
            if !gen_running.load(Ordering::SeqCst) { break; }
            let is_gone = || !gen_running.load(Ordering::SeqCst) || transport::is_hung_up(&client);
            let mut up = |body: &[u8]| -> Option<Vec<u8>> {
                if !gen_running.load(Ordering::SeqCst) { return None; }
                if upstream.is_none() { upstream = transport::connect_upstream(&self.upstream_agent_path); }
                let u = upstream.as_mut()?; send_agent_msg(u, body).ok()?; recv_agent_msg(u)
            };
            let reply = self.handle_agent_message(&msg, &mut st, &mut up, &is_gone);
            if !gen_running.load(Ordering::SeqCst) || send_agent_msg(&mut client, &reply).is_err() { break; }
        }
    }
    pub fn handle_agent_message(&self, msg: &[u8], st: &mut AgentConnState, up: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>, is_gone: &dyn Fn() -> bool) -> Vec<u8> {
        let fail = || vec![SSH_AGENT_FAILURE]; let Some(&kind) = msg.first() else { return fail(); };
        let filter_ids = |st: &mut AgentConnState, up: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>| -> Option<Vec<u8>> {
            let policy = self.load_policy();
            if policy.error.is_some() { st.allowed.clear(); return None; }
            let resp = up(&[SSH_AGENT_REQ_IDENTITIES])?; if resp.len() < 5 || resp[0] != SSH_AGENT_IDENTITIES_ANSWER { return None; }
            let wanted: HashSet<String> = policy.ssh_keys.into_iter().collect();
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
            let policy = self.load_policy(); let host = &policy.host_label;
            if policy.error.is_some() {
                self.write_audit(json!({ "kind": "ssh", "host": host, "key": fingerprint(blob), "decision": "blocked-policy-error" }));
                return fail();
            }
            if !st.allowed.contains_key(blob) { let _ = filter_ids(st, up); }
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
            let sign_still_allowed = |fresh: &SecretsBrokerPolicy| -> Option<String> {
                if let Some(e) = &fresh.error { return Some(format!("policy error: {e}")); }
                if !fresh.ssh_keys.contains(&name) { return Some("SSH key no longer allowed by policy".into()); }
                if fresh.key_settings.get(&name).is_some_and(|k| k.git_signing_only) && ns.as_deref() != Some("git") {
                    return Some("key restricted to git signing only by policy".into());
                }
                None
            };
            let (ok, detail) = self.approve(scope, &format!("let {host} {what} {span}{note}"), &policy, secs, is_gone, &sign_still_allowed);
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
        let (stop_ep, rev_ep) = (self.stop_epoch.load(Ordering::SeqCst), self.revoke_epoch.load(Ordering::SeqCst));
        if is_gone() { return (false, "requester gone".into()); }
        let (ok, d) = (self.approver)(text, policy.approval_timeout_seconds);
        if !ok { (false, d) }
        else if self.stop_epoch.load(Ordering::SeqCst) != stop_ep { (false, "broker stopped".into()) }
        else if self.revoke_epoch.load(Ordering::SeqCst) != rev_ep { (false, "approvals revoked".into()) }
        else if is_gone() { (false, "requester gone".into()) }
        else { (true, "approved".into()) }
    }
    fn approve(
        &self,
        scope: Option<ApprovalScope>,
        text: &str,
        policy: &SecretsBrokerPolicy,
        secs: f64,
        is_gone: &dyn Fn() -> bool,
        still_allowed: &dyn Fn(&SecretsBrokerPolicy) -> Option<String>,
    ) -> (bool, String) {
        if let Some(id) = self.covering(&scope, policy, secs) {
            let fresh = self.load_policy();
            if let Some(reason) = still_allowed(&fresh) { return (false, reason); }
            return (true, format!("covered by approval {id}"));
        }
        let _g = self.prompt_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = self.covering(&scope, policy, secs) {
            let fresh = self.load_policy();
            if let Some(reason) = still_allowed(&fresh) { return (false, reason); }
            return (true, format!("covered by approval {id}"));
        }
        let (ok, d) = self.ask(&clean(text, MAX_PROMPT_LEN), policy, is_gone);
        if !ok { return (false, d); }
        let fresh = self.load_policy();
        if let Some(reason) = still_allowed(&fresh) { return (false, reason); }
        if let Some(sc) = scope && secs > 0.0 {
            let eff_secs = match &sc {
                ApprovalScope::Secret(_) => fresh.approval_cache_seconds,
                ApprovalScope::Sign { key, .. } | ApprovalScope::Login { key, .. } => {
                    fresh.key_settings.get(key).and_then(|k| k.cache_seconds).unwrap_or(fresh.approval_cache_seconds)
                }
            };
            if eff_secs > 0.0 {
                self.keep(HashSet::from([sc]), eff_secs.min(secs), None, None, None);
            }
        }
        (true, d)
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

fn parse_audit_entry(i: usize, line: &[u8]) -> Option<SecretsBrokerAuditEntry> {
    let Value::Object(o) = serde_json::from_slice::<Value>(line).ok()? else {
        return None;
    };
    let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let ts = s("ts");
    let kind = {
        let k = s("kind");
        if k.is_empty() { "event".into() } else { k }
    };
    let decision = s("decision");
    let host = s("host");
    let summary = o
        .get("refs")
        .and_then(strict_string_list)
        .filter(|v| !v.is_empty())
        .map(|v| v.join(", "))
        .or_else(|| {
            o.get("hosts")
                .and_then(strict_string_list)
                .filter(|v| !v.is_empty())
                .map(|v| v.join(", "))
        })
        .or_else(|| {
            o.get("key").and_then(Value::as_str).map(|k| {
                let u = o
                    .get("user")
                    .and_then(Value::as_str)
                    .map(|u| format!("{u}@"))
                    .unwrap_or_default();
                let d = o
                    .get("dest")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .or_else(|| {
                        o.get("namespace")
                            .and_then(Value::as_str)
                            .map(|n| format!("sshsig:{n}"))
                    })
                    .unwrap_or_default();
                if d.is_empty() {
                    k.into()
                } else {
                    format!("{k} → {u}{d}")
                }
            })
        })
        .unwrap_or_else(|| {
            o.get("why")
                .or_else(|| o.get("approval"))
                .and_then(Value::as_str)
                .unwrap_or(&kind)
                .into()
        });
    Some(SecretsBrokerAuditEntry {
        id: format!("{ts}-{i}-{kind}-{decision}"),
        ts,
        kind,
        decision,
        host,
        summary,
        detail: o.get("detail").and_then(Value::as_str).map(String::from),
    })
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
/// Builds the POSIX shell script to install `op-remote`, `git-ssh-sign`, and the `op` symlink
/// on a remote host via `ssh` using base64-encoded single-source client scripts.
pub fn remote_install_shell_script() -> String {
    format!(
        concat!(
            "set -eu\n",
            "mkdir -p \"$HOME/.local/bin\" \"$HOME/.op-broker\"\n",
            "chmod 700 \"$HOME/.op-broker\"\n",
            "printf '%s' '{}' | base64 -d > \"$HOME/.local/bin/op-remote\"\n",
            "printf '%s' '{}' | base64 -d > \"$HOME/.local/bin/git-ssh-sign\"\n",
            "chmod 755 \"$HOME/.local/bin/op-remote\" \"$HOME/.local/bin/git-ssh-sign\"\n",
            "if [ ! -e \"$HOME/.local/bin/op\" ] || [ -L \"$HOME/.local/bin/op\" ]; then ",
            "ln -sfn op-remote \"$HOME/.local/bin/op\"; fi\n",
            "echo \"Installed op-remote & git-ssh-sign in $HOME/.local/bin\"\n"
        ),
        B64.encode(OP_REMOTE_SCRIPT),
        B64.encode(GIT_SSH_SIGN_SCRIPT),
    )
}
/// Parses the first valid `ssh-ed25519` line from `ssh-keyscan -t ed25519` output,
/// returning `(known_hosts_line, sha256_fingerprint)`.
pub fn parse_ed25519_keyscan_line(alias: &str, stdout: &str) -> Option<(String, String)> {
    stdout.lines().find_map(|raw| {
        let p: Vec<&str> = raw.split_whitespace().collect();
        if p.len() < 3 || p[0].starts_with('#') || p[1] != "ssh-ed25519" {
            return None;
        }
        let blob = B64.decode(p[2]).ok()?;
        let line = format!("{alias} {} {}", p[1], p[2..].join(" "));
        Some((line, fingerprint(&blob)))
    })
}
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
    let Ok(m) = fs::metadata(p) else { return false };
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; m.is_file() && m.permissions().mode() & 0o111 != 0 }
    #[cfg(windows)] { m.is_file() }
}
fn expand_tilde(s: &str) -> String {
    let h = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    if s == "~" { h } else if let Some(r) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) { PathBuf::from(h).join(r).to_string_lossy().into_owned() } else { s.into() }
}
pub fn default_op_read(op_path: &str, r: &str) -> Result<String, String> {
    let mut cmd = Command::new(op_path); cmd.args(["read", "--no-newline", r]);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("1Password CLI not found at '{op_path}'. Install 1Password CLI (op) and enable Desktop app integration.")
        } else {
            format!("Failed to run 1Password CLI at '{op_path}': {e}")
        }
    })?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        let tail: String = e.lines().rev().find(|l| !l.trim().is_empty()).map_or_else(|| format!("op exit {:?}", out.status.code()), |l| l.trim().into());
        let lower = tail.to_ascii_lowercase();
        if ["not signed in", "locked", "cannot connect to 1password", "authorization"].iter().any(|k| lower.contains(k)) {
            return Err(format!("1Password is locked or CLI integration is off — unlock 1Password Desktop and try again ({tail})"));
        }
        return Err(tail);
    }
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
fn read_exact_while(r: &mut impl Read, mut buf: &mut [u8], running: &AtomicBool) -> bool {
    while !buf.is_empty() {
        if !running.load(Ordering::SeqCst) { return false; }
        match r.read(buf) {
            Ok(0) => return false,
            Ok(n) => buf = &mut buf[n..],
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => continue,
            Err(_) => return false,
        }
    }
    true
}
fn recv_agent_msg_while(r: &mut impl Read, running: &AtomicBool) -> Option<Vec<u8>> {
    let mut hdr = [0u8; 4];
    if !read_exact_while(r, &mut hdr, running) { return None; }
    let len = u32::from_be_bytes(hdr) as usize;
    if len == 0 || len > 256 * 1024 { return None; }
    let mut buf = vec![0u8; len];
    if !read_exact_while(r, &mut buf, running) { return None; }
    Some(buf)
}
fn send_agent_msg(w: &mut impl Write, b: &[u8]) -> io::Result<()> { w.write_all(&(b.len() as u32).to_be_bytes())?; w.write_all(b)?; w.flush() }

#[cfg(unix)]
mod transport {
    use std::fs::{self, Permissions};
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub type BrokerStream = UnixStream;
    pub type UpstreamAgent = UnixStream;

    pub struct StopSignal {
        read_fd: OwnedFd,
        write_fd: Mutex<Option<OwnedFd>>,
    }

    impl StopSignal {
        pub fn new() -> io::Result<Self> {
            let mut fds: [libc::c_int; 2] = [-1, -1];
            if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `pipe()` succeeded and returned two newly allocated file descriptors.
            let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
            let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
            for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
                unsafe {
                    let fd_flags = libc::fcntl(fd, libc::F_GETFD);
                    if fd_flags >= 0 {
                        let _ = libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
                    }
                    let fl_flags = libc::fcntl(fd, libc::F_GETFL);
                    if fl_flags >= 0 {
                        let _ = libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK);
                    }
                }
            }
            Ok(Self {
                read_fd,
                write_fd: Mutex::new(Some(write_fd)),
            })
        }

        fn read_fd(&self) -> RawFd {
            self.read_fd.as_raw_fd()
        }

        pub fn wake(&self) {
            let mut guard = self.write_fd.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(wfd) = guard.take() {
                let byte = 1u8;
                let _ = unsafe { libc::write(wfd.as_raw_fd(), (&byte as *const u8).cast(), 1) };
            }
        }
    }

    pub fn bind_socket(path: &Path) -> io::Result<UnixListener> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        if let Some(p) = parent {
            if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "refusing symlink broker socket directory"));
            }
            crate::storage::make_owner_only_dir(p)?;
        }
        if let Ok(meta) = fs::symlink_metadata(path) {
            if !meta.file_type().is_symlink() && UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(io::ErrorKind::AddrInUse, "socket already active"));
            }
            fs::remove_file(path)?;
        }
        if let Some(p) = parent && let Some(stem) = path.file_stem().and_then(|s| s.to_str()) && let Ok(entries) = fs::read_dir(p) {
            let prefix = format!("{stem}.sock.tmp.");
            for entry in entries.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix))) {
                let p = entry.path();
                if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) || UnixStream::connect(&p).is_err() {
                    let _ = fs::remove_file(&p);
                }
            }
        }
        let tmp = path.with_extension(format!("sock.tmp.{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let l = UnixListener::bind(&tmp)?;
        if let Err(e) = fs::set_permissions(&tmp, Permissions::from_mode(0o600)).and_then(|()| fs::rename(&tmp, path)) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        l.set_nonblocking(true)?;
        Ok(l)
    }
    pub fn accept_loop(
        l: UnixListener,
        running: &AtomicBool,
        stop_signal: &StopSignal,
        serve: impl Fn(BrokerStream),
    ) {
        while running.load(Ordering::SeqCst) {
            loop {
                if !running.load(Ordering::SeqCst) {
                    return;
                }
                match l.accept() {
                    Ok((s, _)) => {
                        let _ = s.set_nonblocking(false);
                        if verify_peer_uid(&s) {
                            serve(s);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return,
                }
            }
            if !running.load(Ordering::SeqCst) {
                return;
            }
            let mut fds = [
                libc::pollfd {
                    fd: l.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: stop_signal.read_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            if rc < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            let wake_mask = libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
            if (fds[1].revents & wake_mask) != 0 {
                break;
            }
            if (fds[0].revents & (libc::POLLERR | libc::POLLNVAL)) != 0 {
                break;
            }
        }
    }
    #[cfg(target_os = "linux")]
    fn verify_peer_uid(s: &UnixStream) -> bool {
        let mut c = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        unsafe {
            libc::getsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut c as *mut libc::ucred).cast(),
                &mut len,
            ) == 0
                && c.uid == libc::geteuid()
        }
    }
    #[cfg(target_os = "macos")]
    fn verify_peer_uid(s: &UnixStream) -> bool {
        let (mut euid, mut egid) = (0 as libc::uid_t, 0 as libc::gid_t);
        unsafe {
            libc::getpeereid(s.as_raw_fd(), &mut euid, &mut egid) == 0 && euid == libc::geteuid()
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn verify_peer_uid(_: &UnixStream) -> bool {
        true
    }
    pub fn is_hung_up(s: &UnixStream) -> bool {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let mut b = 0u8;
            let n = unsafe {
                libc::recv(
                    s.as_raw_fd(),
                    (&mut b as *mut u8).cast(),
                    1,
                    libc::MSG_PEEK | libc::MSG_DONTWAIT,
                )
            };
            n == 0
                || (n < 0
                    && !matches!(
                        io::Error::last_os_error().raw_os_error(),
                        Some(e) if e == libc::EAGAIN || e == libc::EWOULDBLOCK
                    ))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            s.peer_addr().is_err()
        }
    }
    pub fn connect_upstream(path: &str) -> Option<UpstreamAgent> { UnixStream::connect(path).ok() }
}
#[cfg(windows)]
mod transport {
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::mem::MaybeUninit;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use socket2::{Domain, SockAddr, Socket, Type};
    use crate::storage::set_owner_only_file_permissions;
    pub type BrokerStream = Socket;
    pub type UpstreamAgent = File;

    pub struct StopSignal;

    impl StopSignal {
        pub fn new() -> io::Result<Self> {
            Ok(Self)
        }
        pub fn wake(&self) {}
    }

    pub fn bind_socket(path: &Path) -> io::Result<Socket> {
        if let Some(parent) = path.parent() && !parent.as_os_str().is_empty() {
            if fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "refusing symlink broker socket directory"));
            }
            crate::storage::make_owner_only_dir(parent)?;
        }
        if let Ok(meta) = fs::symlink_metadata(path) {
            if !meta.file_type().is_symlink()
                && let Ok(probe) = Socket::new(Domain::from(1), Type::STREAM, None)
                && let Ok(addr) = SockAddr::unix(path)
                && probe.connect(&addr).is_ok()
            {
                return Err(io::Error::new(io::ErrorKind::AddrInUse, "socket already active"));
            }
            fs::remove_file(path)?;
        }
        let sock = Socket::new(Domain::from(1), Type::STREAM, None)?;
        sock.bind(&SockAddr::unix(path)?)?;
        if let Err(e) = set_owner_only_file_permissions(path).and_then(|()| sock.listen(16)).and_then(|()| sock.set_nonblocking(true)) {
            drop(sock);
            let _ = fs::remove_file(path);
            return Err(e);
        }
        Ok(sock)
    }
    pub fn accept_loop(
        l: Socket,
        running: &AtomicBool,
        _stop_signal: &StopSignal,
        serve: impl Fn(BrokerStream),
    ) {
        while running.load(Ordering::SeqCst) {
            match l.accept() {
                Ok((s, _)) => {
                    let _ = s.set_nonblocking(false);
                    serve(s);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(60))
                }
                Err(_) => break,
            }
        }
    }
    pub fn is_hung_up(s: &Socket) -> bool {
        let _ = s.set_nonblocking(true); let mut b = [MaybeUninit::uninit(); 1];
        let hung = match s.peek(&mut b) { Ok(0) => true, Ok(_) => false, Err(e) => e.kind() != io::ErrorKind::WouldBlock };
        let _ = s.set_nonblocking(false); hung
    }
    pub fn connect_upstream(path: &str) -> Option<UpstreamAgent> { OpenOptions::new().read(true).write(true).open(path).ok() }
}

/// Single-source MIT-credited client scripts & agent instructions (`nearai/op-broker`),
/// shared by macOS (`cloak-ffi`), Windows, and Linux hosts.
pub const AGENT_INSTRUCTIONS_SNIPPET: &str = "<!-- op-broker:begin -->\n## Credentials and SSH via Cloak Secrets Broker (op-broker)\n\nThis environment does not store 1Password sessions or private SSH keys on disk. Secrets and SSH operations are brokered through Cloak via `op-remote` (or `op` on remote hosts) and `~/.op-broker/ssh-agent.sock`, and require owner approval in Cloak.\n\n- Use `op-remote read --reason \"<short reason>\" \"op://Vault/Item/field\"` (or `op read` remotely).\n- Prefer `op-remote run --env-file .env --reason \"<short reason>\" -- <command>` or `op-remote inject`.\n- For multi-command SSH/SCP/rsync, request one timed approval upfront:\n  `op-remote ssh-request --reason \"<short reason>\" --minutes 15 [user@]<host>`\n  and revoke early when done: `op-remote ssh-done <id>`.\n- Check connectivity without prompting: `op-remote status`.\n- If a prompt is denied, times out, or the broker is unreachable, stop and inform the user.\n<!-- op-broker:end -->";

pub const GIT_SSH_SIGN_SCRIPT: &str = "#!/bin/sh\n# Wrapper for Git gpg.ssh.program using Cloak Secrets Broker (adapted from nearai/op-broker, MIT).\nset -eu\nBROKER_DIR=\"${OP_BROKER_DIR:-$HOME/.op-broker}\"\nexport SSH_AUTH_SOCK=\"${OP_REMOTE_AGENT_SOCK:-$BROKER_DIR/ssh-agent.sock}\"\nexec ssh-keygen \"$@\"\n";

pub const OP_REMOTE_SCRIPT: &str = r##"#!/usr/bin/env python3
"""op-remote: 1Password secrets & SSH broker client (adapted from nearai/op-broker, MIT License)."""
import getpass, json, os, re, socket, subprocess, sys
BDIR = os.path.expanduser(os.environ.get("OP_BROKER_DIR", "~/.op-broker"))
SOCK = os.environ.get("OP_REMOTE_SOCK", os.path.join(BDIR, "secrets.sock"))
ASOCK = os.environ.get("OP_REMOTE_AGENT_SOCK", os.path.join(BDIR, "ssh-agent.sock"))
PH = re.compile(r"\{\{\s*(op://[^}]+?)\s*\}\}")
def die(m, c=1): sys.stderr.write(f"op-remote: {m}\n"); sys.exit(c)
def who():
    h, c, cmd = os.path.expanduser("~"), os.getcwd(), ""
    if c == h or c.startswith(h + os.sep): c = "~" + c[len(h):]
    try: cmd = open(f"/proc/{os.getppid()}/cmdline", "rb").read().replace(b"\0", b" ").decode(errors="replace").strip()[:120]
    except OSError: pass
    i = {"pid": os.getpid(), "cwd": c, "cmd": cmd}
    if os.environ.get("OP_REMOTE_AGENT"): i["agent"] = os.environ["OP_REMOTE_AGENT"]
    return i
def req(p, timeout=180):
    s, buf = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM), b""; s.settimeout(timeout)
    try: s.connect(SOCK)
    except OSError: die("can't reach Cloak broker (broker stopped, tunnel down, or host asleep)")
    try:
        with s:
            s.sendall((json.dumps(p) + "\n").encode())
            while not buf.endswith(b"\n"):
                c = s.recv(65536)
                if not c: break
                buf += c
    except socket.timeout: die("timed out waiting for owner approval in Cloak")
    if not buf: die("broker closed connection without answering")
    return json.loads(buf)
def resolve(refs, why):
    bs, cur, ch, vals, caller = [], [], 0, {}, who()
    for r in refs:
        add = len(r) + (2 if cur else 0)
        if cur and (len(cur) >= 20 or ch + add > 300): bs.append(cur); cur, ch = [r], len(r)
        else: cur.append(r); ch += add
    if cur: bs.append(cur)
    for b in bs:
        r = req({"v": 1, "action": "read", "refs": b, "who": caller, "why": why})
        if not r.get("ok"): die(r.get("error", "request failed"))
        vals.update(r["values"])
    return vals
def parse(args, val, flg):
    opts, pos, rest, i = {}, [], None, 0
    while i < len(args):
        a = args[i]
        if a == "--": rest = args[i + 1:]; break
        k, eq, v = a.partition("=")
        if k in val:
            if not eq:
                if i + 1 >= len(args): die(f"{a} needs a value", 2)
                i += 1; v = args[i]
            opts.setdefault(k, []).append(v)
        elif a in flg: opts[a] = True
        elif a.startswith("-") and a != "-": die(f"unknown option {a}", 2)
        else: pos.append(a)
        i += 1
    return opts, pos, rest
def wpriv(path, data):
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600), "w") as f: f.write(data)
def why_of(o): return (o.get("--reason") or [None])[-1] or os.environ.get("OP_REMOTE_REASON")
def ssh_u(h):
    try:
        for l in subprocess.run(["ssh", "-G", "--", h], capture_output=True, text=True, timeout=5).stdout.splitlines():
            if l.startswith("user "): return l.split(None, 1)[1].strip()
    except OSError: pass
    return getpass.getuser()
def cmd_read(a):
    o, p, _ = parse(a, {"--reason", "-o", "--out-file"}, {"-n", "--no-newline"})
    if len(p) != 1: die("usage: op read [-n] [-o FILE] [--reason TEXT] op://Vault/Item/field", 2)
    v, out = resolve([p[0]], why_of(o))[p[0]], (o.get("-o") or o.get("--out-file") or [None])[-1]
    if out: wpriv(out, v)
    else: sys.stdout.write(v if ("-n" in o or "--no-newline" in o) else v + "\n")
def cmd_run(a):
    o, _, cmd = parse(a, {"--reason", "--env-file"}, {"--no-masking"})
    if not cmd: die("usage: op run [--env-file FILE]... [--reason TEXT] -- COMMAND [ARGS...]", 2)
    env = dict(os.environ)
    for fp in o.get("--env-file", []):
        for l in open(fp):
            s = l.strip()
            if not s or s.startswith("#") or "=" not in s: continue
            k, _, v = (s[7:] if s.startswith("export ") else s).partition("="); v = v.strip()
            if len(v) >= 2 and v[0] == v[-1] and v[0] in ("'", '"'): v = v[1:-1]
            env[k.strip()] = v
    refs = sorted({v for v in env.values() if v.startswith("op://")})
    if refs: vals = resolve(refs, why_of(o)); env = {k: vals.get(v, v) for k, v in env.items()}
    if os.name == "nt": sys.exit(subprocess.call(cmd, env=env))
    os.execvpe(cmd[0], cmd, env)
def cmd_inject(a):
    o, _, _ = parse(a, {"--reason", "-i", "--in-file", "-o", "--out-file"}, set())
    src = (o.get("-i") or o.get("--in-file") or [None])[-1]; tpl = open(src).read() if src else sys.stdin.read()
    refs = sorted(set(PH.findall(tpl))); vals = resolve(refs, why_of(o)) if refs else {}
    res, out = PH.sub(lambda m: vals[m.group(1)], tpl), (o.get("-o") or o.get("--out-file") or [None])[-1]
    if out: wpriv(out, res)
    else: sys.stdout.write(res)
def cmd_ssh_req(a):
    o, hs, _ = parse(a, {"--reason", "--minutes", "--user", "--key"}, set())
    w, m, du = why_of(o), (o.get("--minutes") or ["15"])[-1], (o.get("--user") or [None])[-1]
    if not hs or not w or not re.fullmatch("[0-9]{1,4}", m): die("usage: op ssh-request --reason TEXT [--minutes N] [--user USER] [--key KEY]... [USER@]HOST...", 2)
    p = {"v": 1, "action": "ssh-request", "hosts": [h if "@" in h else f"{du or ssh_u(h)}@{h}" for h in hs], "minutes": int(m), "who": who(), "why": w}
    if o.get("--key"): p["keys"] = o["--key"]
    r = req(p)
    if not r.get("ok"): die(r.get("error", "request failed"))
    print(f"Approved for {r['minutes']} min (key: {', '.join(r.get('keys', []))}): {', '.join(r['hosts'])}\nRevoke early: op ssh-done {r['id']}")
def cmd_ssh_done(a):
    if len(a) != 1 or a[0].startswith("-"): die("usage: op ssh-done ID", 2)
    r = req({"v": 1, "action": "ssh-done", "id": a[0]}, timeout=10)
    if not r.get("ok"): die(r.get("error", "request failed"))
    print(f"Ended SSH approval {a[0]}")
def cmd_status(_):
    r = req({"v": 1, "action": "ping"}, timeout=10)
    print(f"secrets: OK, Cloak broker reachable (host label: {r.get('host_label')})")
    if r.get("policy_error"): print(f"policy: WARNING ({r['policy_error']})")
    for a in r.get("approvals") or []: print(f"ssh approval {a['id']}: {', '.join(a['hosts'])}; up to {(a['seconds_left']+59)//60} min left; {a['why']}")
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try: s.connect(ASOCK); print(f"ssh agent: OK ({ASOCK})")
    except OSError as e: print(f"ssh agent: unreachable ({e})")
    finally: s.close()
CMDS = {"read": cmd_read, "run": cmd_run, "inject": cmd_inject, "ssh-request": cmd_ssh_req, "ssh-done": cmd_ssh_done, "status": cmd_status}
if len(sys.argv) < 2 or sys.argv[1] not in CMDS: die("supported commands: read, run, inject, ssh-request, ssh-done, status", 2)
CMDS[sys.argv[1]](sys.argv[2:])
"##;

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
        let b = SecretsBroker { base_dir: dir.path().into(), socket_dir: None, upstream_agent_path: dir.path().join("missing.sock").to_string_lossy().into(), user_ssh_config_path: dir.path().join("cfg"), user_ssh_known_hosts_path: dir.path().join("kh"), max_audit_bytes: 2048, approver: Arc::new(move |_, _| { c.fetch_add(1, Ordering::SeqCst); (true, "approved".into()) }), op_read: Arc::new(|_, r| Ok(format!("VAL({r})"))), wall_clock: Arc::new(move || *w.lock().unwrap()), mono_clock: Arc::new(move || *m.lock().unwrap()), on_state_change: None, prompt_lock: Mutex::new(()), approvals: Mutex::new(HashMap::new()), audit_lock: Mutex::new(()), lifecycle_lock: Mutex::new(()), active_gen: Mutex::new(None), stop_epoch: AtomicU64::new(0), revoke_epoch: AtomicU64::new(0), running: AtomicBool::new(false) };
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

    #[test]
    fn malformed_key_settings_clears_policy_blocks_signing_and_save_policy_revokes_approvals() {
        let dir = tempfile::tempdir().unwrap();
        let policy_path = dir.path().join("policy.json");
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let b = SecretsBroker {
            base_dir: dir.path().into(),
            socket_dir: None,
            upstream_agent_path: dir.path().join("missing.sock").to_string_lossy().into(),
            user_ssh_config_path: dir.path().join("cfg"),
            user_ssh_known_hosts_path: dir.path().join("kh"),
            max_audit_bytes: 4096,
            approver: Arc::new(move |_, _| { c.fetch_add(1, Ordering::SeqCst); (true, "approved".into()) }),
            op_read: Arc::new(|_, r| Ok(format!("VAL({r})"))),
            wall_clock: Arc::new(|| 1000.0),
            mono_clock: Arc::new(|| 100.0),
            on_state_change: None,
            prompt_lock: Mutex::new(()),
            approvals: Mutex::new(HashMap::new()),
            audit_lock: Mutex::new(()),
            lifecycle_lock: Mutex::new(()),
            active_gen: Mutex::new(None),
            stop_epoch: AtomicU64::new(0),
            revoke_epoch: AtomicU64::new(0),
            running: AtomicBool::new(false),
        };
        let (hk, lk) = (b"ssh-ed25519-hostkey-bytes", b"login-key-blob");
        b.add_known_host_line("web01", &format!("web01 ssh-ed25519 {}", B64.encode(hk)), false).unwrap();

        // Malformed key_settings must fail closed: clear allowed_vaults, ssh_keys, key_settings, and max minutes.
        fs::write(&policy_path, br#"{"allowed_vaults":["Agents"],"ssh_keys":["login-key"],"key_settings":"corrupt","ssh_approval_max_minutes":30}"#).unwrap();
        let bad = b.load_policy();
        assert!(bad.error.is_some());
        assert!(bad.allowed_vaults.is_empty() && bad.ssh_keys.is_empty() && bad.key_settings.is_empty() && bad.ssh_approval_max_minutes == 0);
        assert_eq!(b.process_secrets_request(&json!({"action":"read","refs":["op://Agents/A/k"]}), &|| false)["ok"], false);
        assert_eq!(b.process_secrets_request(&json!({"action":"ssh-request","hosts":["alice@web01"],"minutes":5,"why":"deploy"}), &|| false)["ok"], false);
        let mut up = |m: &[u8]| -> Option<Vec<u8>> {
            if m == [SSH_AGENT_REQ_IDENTITIES] {
                let mut o = vec![SSH_AGENT_IDENTITIES_ANSWER]; o.extend_from_slice(&1u32.to_be_bytes());
                o.extend_from_slice(&put_ssh_string(lk)); o.extend_from_slice(&put_ssh_string(b"login-key")); Some(o)
            } else { Some(vec![14, 0, 0, 0, 2, b'o', b'k']) }
        };
        let mut st = AgentConnState::default();
        assert_eq!(b.handle_agent_message(&[SSH_AGENT_REQ_IDENTITIES], &mut st, &mut up, &|| false), vec![SSH_AGENT_FAILURE]);
        assert_eq!(b.handle_agent_message(&hostbound(lk, hk, "alice"), &mut st, &mut up, &|| false), vec![SSH_AGENT_FAILURE]);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // save_policy MUST revoke active approvals immediately.
        let mut p = SecretsBrokerPolicy::starter("devbox");
        p.ssh_keys = vec!["login-key".into()];
        b.save_policy(&p).unwrap();
        let rr = b.process_secrets_request(&json!({"action":"ssh-request","hosts":["alice@web01"],"minutes":10,"why":"deploy"}), &|| false);
        assert_eq!(rr["ok"], true);
        assert_eq!(b.active_timed_approvals().len(), 1);
        b.save_policy(&p).unwrap();
        assert!(b.active_timed_approvals().is_empty());

        // Mid-prompt policy.json mutation must block release/signing after ask() returns approved.
        let pp = policy_path.clone();
        let b_race = SecretsBroker {
            base_dir: dir.path().into(),
            socket_dir: None,
            upstream_agent_path: dir.path().join("missing.sock").to_string_lossy().into(),
            user_ssh_config_path: dir.path().join("cfg"),
            user_ssh_known_hosts_path: dir.path().join("kh"),
            max_audit_bytes: 4096,
            approver: Arc::new(move |_, _| {
                fs::write(&pp, br#"{"allowed_vaults":[],"ssh_keys":["login-key"],"key_settings":{"login-key":{"git_signing_only":true}},"ssh_approval_max_minutes":10}"#).unwrap();
                (true, "approved".into())
            }),
            op_read: Arc::new(|_, r| Ok(format!("VAL({r})"))),
            wall_clock: Arc::new(|| 1000.0),
            mono_clock: Arc::new(|| 100.0),
            on_state_change: None,
            prompt_lock: Mutex::new(()),
            approvals: Mutex::new(HashMap::new()),
            audit_lock: Mutex::new(()),
            lifecycle_lock: Mutex::new(()),
            active_gen: Mutex::new(None),
            stop_epoch: AtomicU64::new(0),
            revoke_epoch: AtomicU64::new(0),
            running: AtomicBool::new(false),
        };
        let mut p2 = SecretsBrokerPolicy::starter("devbox");
        p2.approval_cache_seconds = 60.0;
        p2.ssh_keys = vec!["login-key".into()];
        b_race.save_policy(&p2).unwrap();
        assert_eq!(b_race.process_secrets_request(&json!({"action":"read","refs":["op://Agents/A/k"]}), &|| false)["ok"], false);
        b_race.save_policy(&p2).unwrap();
        let mut st2 = AgentConnState::default();
        assert_eq!(b_race.handle_agent_message(&hostbound(lk, hk, "alice"), &mut st2, &mut up, &|| false), vec![SSH_AGENT_FAILURE]);
        b_race.save_policy(&p2).unwrap();
        let rr2 = b_race.process_secrets_request(&json!({"action":"ssh-request","hosts":["alice@web01"],"minutes":5,"why":"deploy"}), &|| false);
        assert_eq!(rr2["ok"], false);
        assert!(b_race.active_timed_approvals().is_empty());
    }
}
