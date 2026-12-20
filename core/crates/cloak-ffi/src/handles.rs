//! Stateful opaque-handle table for `cloak_ffi_handle_{open,invoke,close}`.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cloak_core::mcp_firewall::{MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy};
use cloak_core::memory_governor::{
    AuxiliaryRuntimeKind, CancellationPhase, HeavyModelKind, LeasePriority, MemoryGovernor,
    MemoryPressureLevel, Preemptibility, WorkLeaseKind, physical_usable_budget_bytes,
};
use cloak_core::privacy_shield::{PrivacyShield, PrivacyShieldPolicy, RedactionMap, StreamingUnscrubber};
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::secrets_broker::{SecretsBroker, SecretsBrokerPolicy};
use cloak_core::spend_guard::{PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote, SpendRejection};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{FfiError, FfiResult, b64_decode, b64_encode, parse_timestamp, val};

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const MAX_PENDING_BROKER_CALLBACKS: usize = 64;

struct BrokerCallback {
    id: u64,
    kind: &'static str,
    payload: Value,
}

struct BrokerCallbackState {
    closed: bool,
    state_dirty: bool,
    queue: VecDeque<BrokerCallback>,
    waiters: HashMap<u64, mpsc::SyncSender<Value>>,
}

struct BrokerCallbackHub {
    next_id: AtomicU64,
    state: Mutex<BrokerCallbackState>,
    cv: Condvar,
}

impl BrokerCallbackHub {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            state: Mutex::new(BrokerCallbackState {
                closed: false,
                state_dirty: false,
                queue: VecDeque::new(),
                waiters: HashMap::new(),
            }),
            cv: Condvar::new(),
        }
    }

    fn call_host(&self, kind: &'static str, payload: Value, timeout: Duration) -> Result<Value, &'static str> {
        let (tx, rx) = mpsc::sync_channel(1);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if g.closed {
                return Err("broker closed");
            }
            if g.queue.len() >= MAX_PENDING_BROKER_CALLBACKS {
                return Err("approval queue full");
            }
            g.waiters.insert(id, tx);
            g.queue.push_back(BrokerCallback { id, kind, payload });
            self.cv.notify_all();
        }
        match rx.recv_timeout(timeout) {
            Ok(val) => Ok(val),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                g.waiters.remove(&id);
                g.queue.retain(|c| c.id != id);
                Err("timeout")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("broker closed"),
        }
    }

    fn notify_state_change(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !g.closed {
            g.state_dirty = true;
            self.cv.notify_all();
        }
    }

    fn poll(&self, timeout_ms: u64) -> Value {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(10, 5_000));
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(cb) = g.queue.pop_front() {
                return json!({ "closed": false, "callback": { "id": cb.id, "kind": cb.kind, "payload": cb.payload } });
            }
            if g.state_dirty {
                g.state_dirty = false;
                return json!({ "closed": false, "stateChanged": true });
            }
            if g.closed {
                return json!({ "closed": true });
            }
            let now = Instant::now();
            if now >= deadline {
                return json!({ "closed": false });
            }
            let (next, _) = self.cv.wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner());
            g = next;
        }
    }

    fn respond(&self, id: u64, response: Value) -> bool {
        let tx = self.state.lock().unwrap_or_else(|e| e.into_inner()).waiters.remove(&id);
        tx.is_some_and(|sender| sender.send(response).is_ok())
    }

    fn close(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        g.queue.clear();
        g.waiters.clear();
        self.cv.notify_all();
    }
}

struct SecretsBrokerHandle {
    broker: Arc<SecretsBroker>,
    hub: Arc<BrokerCallbackHub>,
    clock_override: Arc<Mutex<Option<(f64, f64)>>>,
    shutdown_done: AtomicBool,
}

impl SecretsBrokerHandle {
    fn shutdown(&self) {
        if !self.shutdown_done.swap(true, Ordering::SeqCst) {
            self.hub.close();
            self.broker.stop();
        }
    }
}

impl Drop for SecretsBrokerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum HandleInner {
    LocalTextStream { translator: Box<cloak_door::IncrementalSseTranslator>, allow_tools: bool },
    RedactionMap(RedactionMap),
    StreamingUnscrubber(StreamingUnscrubber),
    Rag(LocalFolderRagIndex),
    SpendLedger(Arc<Mutex<SpendLedger>>),
    McpFirewall(MCPFirewallEngine),
    MemoryGovernor(MemoryGovernor),
    SecretsBroker(Arc<SecretsBrokerHandle>),
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
type SharedSpendLedgerMap = HashMap<PathBuf, Weak<Mutex<SpendLedger>>>;
static SHARED_SPEND_LEDGERS: OnceLock<Mutex<SharedSpendLedgerMap>> = OnceLock::new();
pub(crate) fn shared_spend_ledger(path: PathBuf, max_stored_receipts: usize) -> Arc<Mutex<SpendLedger>> {
    let key = path
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .and_then(|p| path.file_name().map(|f| p.join(f)))
        .unwrap_or_else(|| path.clone());
    let mut g = lock_unpoison(SHARED_SPEND_LEDGERS.get_or_init(|| Mutex::new(HashMap::new())));
    if let Some(existing) = g.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(Mutex::new(SpendLedger::open_live(Some(path), max_stored_receipts)));
    g.insert(key, Arc::downgrade(&created));
    created
}
static TABLE: OnceLock<Mutex<HashMap<u64, Arc<Mutex<HandleInner>>>>> = OnceLock::new();
fn table() -> &'static Mutex<HashMap<u64, Arc<Mutex<HandleInner>>>> { TABLE.get_or_init(|| Mutex::new(HashMap::new())) }
fn insert_handle(inner: HandleInner) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    table().lock().unwrap_or_else(|e| e.into_inner()).insert(id, Arc::new(Mutex::new(inner)));
    id
}

pub fn open(kind: &str, config: Value) -> FfiResult<u64> {
    let inner = match kind {
        "local_text_stream" => {
            let c = ffi_params!(config; model: String, #[serde(default)] allow_tools: bool);
            HandleInner::LocalTextStream {
                translator: Box::new(cloak_door::IncrementalSseTranslator::new("loopback", Some(c.model), None)),
                allow_tools: c.allow_tools,
            }
        }
        "redaction_map" => HandleInner::RedactionMap(RedactionMap::new()),
        "rag" => {
            let c = ffi_params!(default config; in_memory: Option<bool>, db_path: Option<PathBuf>);
            let idx = if c.in_memory.unwrap_or(false) { LocalFolderRagIndex::in_memory() }
                else { LocalFolderRagIndex::open(&c.db_path.unwrap_or_else(LocalFolderRagIndex::default_db_path)) };
            HandleInner::Rag(idx.map_err(|e| FfiError::failed("rag_error", e))?)
        }
        "spend_ledger" => {
            let c = ffi_params!(default config; in_memory: Option<bool>, path: Option<PathBuf>, max_stored_receipts: Option<usize>);
            let in_mem = c.in_memory.unwrap_or(false);
            let cap = c.max_stored_receipts.unwrap_or(if in_mem { 200 } else { 10_000 });
            HandleInner::SpendLedger(Arc::new(Mutex::new(SpendLedger::open((!in_mem).then_some(c.path).flatten(), cap))))
        }
        "mcp_firewall" => {
            let c = ffi_params!(config; policy: MCPFirewallPolicy, server_name: String);
            HandleInner::McpFirewall(MCPFirewallEngine::new(c.policy, &c.server_name))
        }
        "memory_governor" => HandleInner::MemoryGovernor(MemoryGovernor::new(ffi_params!(default config; heavy_idle_timeout_secs: Option<u64>).heavy_idle_timeout_secs.map(Duration::from_secs))),
        "secrets_broker" => {
            let c = ffi_params!(default config;
                base_dir: Option<PathBuf>,
                upstream_agent_path: Option<String>,
                user_ssh_config_path: Option<PathBuf>,
                user_ssh_known_hosts_path: Option<PathBuf>,
                max_audit_bytes: Option<u64>,
                use_host_op_read: Option<bool>,
                initial_wall: Option<f64>,
                initial_mono: Option<f64>,
            );
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            let hub = Arc::new(BrokerCallbackHub::new());
            let clock_override = Arc::new(Mutex::new(c.initial_wall.zip(c.initial_mono)));
            let approve_hub = Arc::clone(&hub);
            let approver = Arc::new(move |reason: &str, timeout_secs: usize| {
                let wait = Duration::from_secs(timeout_secs.max(5) as u64 + 10);
                match approve_hub.call_host("approve", json!({ "reason": reason, "timeoutSeconds": timeout_secs }), wait) {
                    Ok(v) => (
                        v.get("approved").and_then(Value::as_bool).unwrap_or(false),
                        v.get("detail").and_then(Value::as_str).unwrap_or("denied").to_string(),
                    ),
                    Err(detail) => (false, detail.into()),
                }
            });
            let state_hub = Arc::clone(&hub);
            let mut broker = SecretsBroker::new(&home, approver, Some(Arc::new(move || state_hub.notify_state_change())));
            if let Some(d) = c.base_dir { broker.base_dir = d; }
            if let Some(u) = c.upstream_agent_path { broker.upstream_agent_path = u; }
            if let Some(p) = c.user_ssh_config_path { broker.user_ssh_config_path = p; }
            if let Some(p) = c.user_ssh_known_hosts_path { broker.user_ssh_known_hosts_path = p; }
            if let Some(m) = c.max_audit_bytes { broker.max_audit_bytes = m; }
            if c.use_host_op_read.unwrap_or(false) {
                let op_hub = Arc::clone(&hub);
                broker = broker.with_op_read(Arc::new(move |op_path: &str, ref_str: &str| {
                    let resp = op_hub
                        .call_host("op_read", json!({ "opPath": op_path, "ref": ref_str }), Duration::from_secs(30))
                        .map_err(|e| e.to_string())?;
                    if let Some(v) = resp.get("value").and_then(Value::as_str) {
                        Ok(v.to_string())
                    } else {
                        Err(resp.get("error").and_then(Value::as_str).unwrap_or("op read failed").to_string())
                    }
                }));
            }
            let (origin, wall_ov, mono_ov) = (Instant::now(), Arc::clone(&clock_override), Arc::clone(&clock_override));
            broker = broker.with_clocks(
                Arc::new(move || lock_unpoison(&wall_ov).map_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64(), |(w, _)| w)),
                Arc::new(move || lock_unpoison(&mono_ov).map_or_else(|| origin.elapsed().as_secs_f64(), |(_, m)| m)),
            );
            HandleInner::SecretsBroker(Arc::new(SecretsBrokerHandle {
                broker: Arc::new(broker),
                hub,
                clock_override,
                shutdown_done: AtomicBool::new(false),
            }))
        }
        _ => return Err(FfiError::new("unknown_handle_kind", format!("unsupported kind: {kind}"))),
    };
    Ok(insert_handle(inner))
}

pub fn close(handle: u64) -> bool {
    let Some(entry) = table().lock().unwrap_or_else(|e| e.into_inner()).remove(&handle) else { return false };
    if let HandleInner::SecretsBroker(sb) = &*entry.lock().unwrap_or_else(|e| e.into_inner()) {
        sb.shutdown();
    }
    true
}

pub fn invoke(handle: u64, op: &str, params: Value) -> FfiResult {
    let entry = table().lock().unwrap_or_else(|e| e.into_inner()).get(&handle).cloned()
        .ok_or_else(|| FfiError::new("invalid_handle", format!("handle {handle} not found")))?;
    let mut guard = entry.lock().unwrap_or_else(|e| e.into_inner());
    if let HandleInner::SecretsBroker(sb) = &*guard {
        let sb = Arc::clone(sb);
        drop(guard);
        return invoke_secrets_broker(&sb, op, params);
    }
    match (&mut *guard, op) {
        (HandleInner::LocalTextStream { translator: stream, allow_tools }, "push") => {
            use cloak_door::StreamEvent;
            let bytes = b64_decode(&ffi_params!(params; chunk_base64: String).chunk_base64)?;
            let (mut text_buf, mut thinking_buf, mut finish, mut observed_model) = (String::new(), String::new(), None, None);
            let mut completed_tool_calls: Vec<Value> = Vec::new();
            for event in stream.push_bytes(&bytes) {
                match event {
                    StreamEvent::Started { model_version, .. } => {
                        if let Some(m) = model_version.filter(|s| !s.trim().is_empty()) {
                            observed_model = Some(m);
                        }
                    }
                    StreamEvent::TextDelta { text } => text_buf.push_str(&text),
                    StreamEvent::ReasoningDelta { text } => thinking_buf.push_str(&text),
                    StreamEvent::UsageUpdate { .. } => {}
                    StreamEvent::ToolCallDelta { .. } if *allow_tools => {}
                    StreamEvent::Completed { finish_reason, tool_calls, .. } if tool_calls.is_empty() || *allow_tools => {
                        for tc in tool_calls {
                            completed_tool_calls.push(json!({
                                "id": tc.id.unwrap_or_else(|| format!("call_{}", tc.index)),
                                "type": tc.kind,
                                "function": { "name": tc.name, "arguments": tc.arguments },
                            }));
                        }
                        finish = Some(finish_reason);
                    }
                    StreamEvent::Failed { code, message } => {
                        let ffi_code = match code.as_str() {
                            "thinking_limit" => "local_thinking_limit",
                            "empty_reply" => "local_empty_reply",
                            _ => "invalid_local_reply",
                        };
                        return Err(FfiError::new(ffi_code, message));
                    }
                    // When allow_tools is false, never execute unsolicited tool calls.
                    _ => return Err(FfiError::new("invalid_local_reply", "The local answer did not finish.")),
                }
            }
            let mut delta = serde_json::Map::new();
            if let Some(m) = observed_model { delta.insert("model".into(), json!(m)); }
            if !text_buf.is_empty() { delta.insert("text".into(), json!(text_buf)); }
            if !thinking_buf.is_empty() { delta.insert("thinking".into(), json!(thinking_buf)); }
            if !completed_tool_calls.is_empty() { delta.insert("toolCalls".into(), Value::Array(completed_tool_calls)); }
            if let Some(f) = finish { delta.insert("finish".into(), json!(f)); }
            Ok(Value::Object(delta))
        }
        // ---- RedactionMap & StreamingUnscrubber ----
        (HandleInner::RedactionMap(map), "mask") => { let p = ffi_params!(params; text: String, #[serde(default)] private_terms: Vec<String>); let (t, c) = map.mask(&p.text, &p.private_terms); Ok(json!({ "text": t, "count": c })) }
        (HandleInner::RedactionMap(map), "apply_existing_aliases") => Ok(json!({ "text": map.apply_existing_aliases(&ffi_params!(params; text: String).text) })),
        (HandleInner::RedactionMap(map), "restore") => Ok(json!({ "text": map.restore(&ffi_params!(params; text: String).text) })),
        (HandleInner::RedactionMap(map), "restore_counting") => { let (t, c) = map.restore_counting(&ffi_params!(params; text: String).text); Ok(json!({ "text": t, "count": c })) }
        (HandleInner::RedactionMap(map), "protect_request_json") => {
            let p = ffi_params!(params; body_base64: String, policy: PrivacyShieldPolicy);
            let prot = PrivacyShield::protect_request_json(&b64_decode(&p.body_base64)?, map, &p.policy).map_err(|e| FfiError::failed("privacy_shield_error", e))?;
            Ok(json!({ "bodyBase64": b64_encode(&prot.data), "maskedCount": prot.masked_count, "degradedPrivacyReason": prot.degraded_privacy_reason }))
        }
        (HandleInner::RedactionMap(map), "restore_completion_json") => {
            let (out, count) = PrivacyShield::restore_completion_json(&b64_decode(&ffi_params!(params; completion_base64: String).completion_base64)?, map);
            Ok(json!({ "completionBase64": b64_encode(&out), "restoredCount": count }))
        }
        (HandleInner::RedactionMap(map), "aliases") => val(map.aliases()),
        (HandleInner::RedactionMap(map), "stats") => Ok(json!({ "len": map.len(), "isEmpty": map.is_empty() })),
        (HandleInner::RedactionMap(map), "spawn_streaming_unscrubber") => { let cloned = map.clone(); drop(guard); Ok(json!({ "handle": insert_handle(HandleInner::StreamingUnscrubber(StreamingUnscrubber::new(cloned))) })) }
        (HandleInner::StreamingUnscrubber(u), "push") => Ok(json!({ "text": u.push(&ffi_params!(params; chunk: String).chunk) })),
        (HandleInner::StreamingUnscrubber(u), "finish") => Ok(json!({ "text": u.finish() })),

        // ---- LocalFolderRagIndex ----
        (HandleInner::Rag(idx), "add_and_index_folder") => val(idx.add_and_index_folder(&ffi_params!(params; path: PathBuf).path).map_err(|e| FfiError::failed("rag_error", e))?),
        (HandleInner::Rag(idx), "reindex_folder") => val(idx.reindex_folder(&ffi_params!(params; folder_id: String).folder_id).map_err(|e| FfiError::failed("rag_error", e))?),
        (HandleInner::Rag(idx), "remove_folder") => Ok(json!({ "removed": idx.remove_folder(&ffi_params!(params; folder_id: String).folder_id).map_err(|e| FfiError::failed("rag_error", e))? })),
        (HandleInner::Rag(idx), "list_folders") => val(idx.list_folders().map_err(|e| FfiError::failed("rag_error", e))?),
        (HandleInner::Rag(idx), "index_size") => val(idx.index_size().map_err(|e| FfiError::failed("rag_error", e))?),
        (HandleInner::Rag(idx), "clear") => { idx.clear().map_err(|e| FfiError::failed("rag_error", e))?; Ok(json!({ "cleared": true })) }
        (HandleInner::Rag(idx), "search") => { let p = ffi_params!(params; query: String, limit: Option<usize>); val(idx.search(&p.query, p.limit.unwrap_or(8)).map_err(|e| FfiError::failed("rag_error", e))?) }
        (HandleInner::Rag(idx), "scoped_search") => { let p = ffi_params!(params; folder: Option<String>, query: String, limit: Option<usize>); val(idx.scoped_search(p.folder.as_deref(), &p.query, p.limit.unwrap_or(8)).map_err(|e| FfiError::failed("rag_error", e))?) }
        (HandleInner::Rag(idx), "folder_summary") => val(idx.folder_summary(&ffi_params!(params; folder_id: String).folder_id).map_err(|e| FfiError::failed("rag_error", e))?),
        (HandleInner::Rag(idx), "library_documents") => val(idx.library_documents(&ffi_params!(params; folder: String).folder).map_err(|e| FfiError::failed("rag_error", e))?),

        // ---- SpendLedger ----
        (HandleInner::SpendLedger(ledger), "authorize") => {
            let p = ffi_params!(params; quote: SpendQuote, policy: SpendPolicy, app_daily_limit_micro_usd: Option<u64>, app_monthly_limit_micro_usd: Option<u64>, app_per_call_limit_micro_usd: Option<u64>, now: Option<String>);
            let mut ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            Ok(match ledger.authorize(&p.quote, &p.policy, p.app_daily_limit_micro_usd, p.app_monthly_limit_micro_usd, p.app_per_call_limit_micro_usd, parse_timestamp(p.now.as_deref())?) {
                SpendDecision::Approved { reservation_id } => json!({ "kind": "approved", "reservationId": reservation_id }),
                SpendDecision::IdempotentReplay { receipt } => json!({ "kind": "idempotentReplay", "receipt": receipt }),
                SpendDecision::Rejected(rej) => encode_spend_rejection(&rej),
            })
        }
        (HandleInner::SpendLedger(ledger), "record_direct_usage") => {
            let p = ffi_params!(params; idempotency_key: String, service: String, provider: String, funding_kind: SpendFundingKind, network: Option<PaymentNetworkId>, asset: String, compute_micro_usd: Option<u64>, cost_source: SpendCostSource, diem_credits_micro_usd: Option<u64>, usd_credits_micro_usd: Option<u64>, #[serde(default)] unresolved: bool, leaves_this_device: String, now: Option<String>);
            ledger.lock().unwrap_or_else(|e| e.into_inner()).record_direct_usage(p.idempotency_key, p.service, p.provider, p.funding_kind, p.network, p.asset, p.compute_micro_usd, p.cost_source, p.diem_credits_micro_usd, p.usd_credits_micro_usd, p.unresolved, p.leaves_this_device, parse_timestamp(p.now.as_deref())?);
            Ok(json!({ "recorded": true }))
        }
        (HandleInner::SpendLedger(ledger), "persistence_error") => Ok(json!({ "error": ledger.lock().unwrap_or_else(|e| e.into_inner()).last_persistence_error() })),
        (HandleInner::SpendLedger(ledger), "settle") => {
            let p = ffi_params!(params; reservation_id: Uuid, actual_micro_usd: u64, network_fee_micro_usd: Option<u64>, tx_hash: Option<String>, cost_source: Option<SpendCostSource>, diem_credits_micro_usd: Option<u64>, usd_credits_micro_usd: Option<u64>);
            let mut ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            if p.cost_source.is_some() || p.diem_credits_micro_usd.is_some() || p.usd_credits_micro_usd.is_some() {
                ledger.settle_detailed(p.reservation_id, p.actual_micro_usd, p.network_fee_micro_usd, p.tx_hash, p.cost_source, p.diem_credits_micro_usd, p.usd_credits_micro_usd);
            } else {
                ledger.settle(p.reservation_id, p.actual_micro_usd, p.network_fee_micro_usd, p.tx_hash);
            }
            Ok(json!({ "settled": true }))
        }
        (HandleInner::SpendLedger(ledger), "mark_ambiguous") => {
            let p = ffi_params!(params; reservation_id: Uuid, cost_source: Option<SpendCostSource>);
            let mut ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            match p.cost_source { Some(s) => ledger.mark_ambiguous_with_source(p.reservation_id, s), None => ledger.mark_ambiguous(p.reservation_id) }
            Ok(json!({ "marked": true }))
        }
        (HandleInner::SpendLedger(ledger), "release") => { let p = ffi_params!(params; reservation_id: Uuid, failed: bool); ledger.lock().unwrap_or_else(|e| e.into_inner()).release(p.reservation_id, p.failed); Ok(json!({ "released": true })) }
        (HandleInner::SpendLedger(ledger), "snapshot") => {
            let p = ffi_params!(default params; now: Option<String>);
            let ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            let mut v = val(ledger.snapshot(parse_timestamp(p.now.as_deref())?))?;
            if let Some(obj) = v.as_object_mut() { obj.insert("quarantinedFullPath".into(), json!(ledger.quarantined_file_path())); }
            Ok(v)
        }
        (HandleInner::SpendLedger(ledger), "reconcile_reservation") => {
            let p = ffi_params!(params; reservation_id: Uuid, actual_micro_usd: Option<u64>, tx_hash: Option<String>);
            let mut ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            let changed = ledger.reconcile_reservation(
                p.reservation_id, p.actual_micro_usd, None, p.tx_hash, p.actual_micro_usd.is_none(),
            ).map_err(|e| FfiError::failed("ledger_write", e))?;
            Ok(json!(changed))
        }
        (HandleInner::SpendLedger(ledger), "lookup_reconciled") => {
            let p = ffi_params!(params; reservation_id: Uuid);
            let ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            val(ledger.lookup_reconciled(p.reservation_id))
        }
        (HandleInner::SpendLedger(ledger), "adjust_settled_refund") => {
            let p = ffi_params!(params; reservation_id: Uuid, refund_micro_usd: u64);
            let mut ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            let credited = ledger
                .adjust_settled_refund(p.reservation_id, p.refund_micro_usd)
                .map_err(|e| FfiError::failed("ledger_write", e))?;
            Ok(json!({ "creditedMicroUsd": credited }))
        }
        (HandleInner::SpendLedger(ledger), "all_receipts") => val(ledger.lock().unwrap_or_else(|e| e.into_inner()).all_receipts()),
        (HandleInner::SpendLedger(ledger), "status") => {
            let ledger = ledger.lock().unwrap_or_else(|e| e.into_inner());
            Ok(json!({ "isCorrupted": ledger.is_corrupted(), "quarantinedFilePath": ledger.quarantined_file_path() }))
        }
        (HandleInner::SpendLedger(ledger), "acknowledge_and_reset") => {
            let p = ffi_params!(default params; carry_forward_spent_today_micro_usd: Option<u64>, now: Option<String>);
            Ok(json!({ "quarantinedBackup": ledger.lock().unwrap_or_else(|e| e.into_inner()).acknowledge_and_reset_corrupt_ledger(p.carry_forward_spent_today_micro_usd.unwrap_or(0), parse_timestamp(p.now.as_deref())?) }))
        }
        (HandleInner::SpendLedger(ledger), "clear_history") => { ledger.lock().unwrap_or_else(|e| e.into_inner()).clear_history(); Ok(json!({ "cleared": true })) }

        // ---- MCPFirewallEngine & MemoryGovernor ----
        (HandleInner::McpFirewall(eng), "inspect_client_message") => Ok(encode_mcp_decision(eng.inspect_client_message(&b64_decode(&ffi_params!(params; line_base64: String).line_base64)?))),
        (HandleInner::McpFirewall(eng), "inspect_server_message") => Ok(encode_mcp_decision(eng.inspect_server_message(&b64_decode(&ffi_params!(params; line_base64: String).line_base64)?))),
        (HandleInner::MemoryGovernor(gov), "set_heavy_idle_timeout") => { gov.set_heavy_idle_timeout(ffi_params!(params; timeout_secs: Option<u64>).timeout_secs.map(Duration::from_secs)); Ok(json!({ "updated": true })) }
        (HandleInner::MemoryGovernor(gov), "set_memory_budget") => {
            let p = ffi_params!(params; usable_ram: u64, #[serde(default)] sealed_vm_bytes: u64, #[serde(default)] darkbloom_reserve: u64, #[serde(default)] margin_bytes: u64);
            gov.set_memory_budget(p.usable_ram, p.sealed_vm_bytes, p.darkbloom_reserve, p.margin_bytes);
            Ok(json!({ "updated": true }))
        }
        (HandleInner::MemoryGovernor(_), "physical_usable_budget") => {
            let p = ffi_params!(params; physical_ram_bytes: u64, metal_recommended_max_working_set: Option<u64>);
            Ok(json!({ "usableBytes": physical_usable_budget_bytes(p.physical_ram_bytes, p.metal_recommended_max_working_set) }))
        }
        (HandleInner::MemoryGovernor(gov), "begin_cancel") => {
            let p = ffi_params!(params; kind: HeavyModelKind, model_id: String);
            Ok(json!({ "cancelling": gov.begin_cancel(p.kind, &p.model_id, Instant::now()) }))
        }
        (HandleInner::MemoryGovernor(gov), "advance_cancel_phase") => {
            let p = ffi_params!(params; kind: HeavyModelKind, model_id: String, phase: CancellationPhase);
            Ok(json!({ "advanced": gov.advance_cancel_phase(p.kind, &p.model_id, p.phase, Instant::now()) }))
        }
        (HandleInner::MemoryGovernor(gov), "acquire_heavy") => { let p = ffi_params!(params; kind: HeavyModelKind, model_id: String, estimated_bytes: u64); val(gov.acquire_heavy(p.kind, p.model_id, p.estimated_bytes, Instant::now())) }
        (HandleInner::MemoryGovernor(gov), "release_heavy") => {
            let p = ffi_params!(params; kind: HeavyModelKind, #[serde(default)] model_id: Option<String>, #[serde(default)] lease_id: Option<u64>);
            let released = if let (Some(mid), Some(lid)) = (p.model_id.as_deref().filter(|s| !s.is_empty()), p.lease_id) {
                gov.release_heavy_with_token(p.kind, mid, lid, Instant::now())
            } else if let Some(mid) = p.model_id.as_deref().filter(|s| !s.is_empty()) {
                gov.release_heavy_model(p.kind, mid, Instant::now());
                true
            } else {
                gov.release_heavy(p.kind, Instant::now());
                true
            };
            Ok(json!({ "released": released }))
        }
        (HandleInner::MemoryGovernor(gov), "restore_unconfirmed_evictions") => {
            let p = ffi_params!(
                params;
                #[serde(default)] heavy: Vec<cloak_core::EvictedModelReservation>,
                #[serde(default)] auxiliaries: Vec<cloak_core::EvictedAuxiliaryReservation>
            );
            gov.restore_unconfirmed_evictions(&p.heavy, &p.auxiliaries, Instant::now());
            Ok(json!({ "restored": true }))
        }
        (HandleInner::MemoryGovernor(gov), "clear_heavy") => { gov.clear_heavy(ffi_params!(params; kind: Option<HeavyModelKind>).kind); Ok(json!({ "cleared": true })) }
        (HandleInner::MemoryGovernor(gov), "acquire_auxiliary") => {
            let p = ffi_params!(
                params;
                kind: AuxiliaryRuntimeKind,
                estimated_bytes: u64,
                #[serde(default)]
                priority: Option<LeasePriority>
            );
            match gov.try_acquire_auxiliary(
                p.kind,
                p.estimated_bytes,
                p.priority.unwrap_or(LeasePriority::ForegroundUser),
                Instant::now(),
            ) {
                Ok(plan) => Ok(json!({
                    "acquired": true,
                    "evictModels": plan.evict_models,
                    "evictAuxiliaries": plan.evict_auxiliaries,
                    "evictModelReservations": plan.evict_model_reservations,
                    "evictAuxiliaryReservations": plan.evict_auxiliary_reservations,
                    "preemptWorkLeases": plan.preempt_work_leases,
                    "preemptWorkLeaseTokens": plan.preempt_work_lease_tokens,
                })),
                Err(denied) => Ok(json!({
                    "acquired": false,
                    "denied": denied,
                })),
            }
        }
        (HandleInner::MemoryGovernor(gov), "release_auxiliary") => Ok(json!({ "evictImmediately": gov.release_auxiliary(ffi_params!(params; kind: AuxiliaryRuntimeKind).kind, Instant::now()) })),
        (HandleInner::MemoryGovernor(gov), "try_acquire_work_lease") => {
            let p = ffi_params!(
                params;
                kind: WorkLeaseKind,
                estimated_bytes: u64,
                #[serde(default)]
                priority: Option<LeasePriority>,
                #[serde(default)]
                preemptibility: Option<Preemptibility>
            );
            match gov.try_acquire_work_lease(
                p.kind,
                p.priority.unwrap_or(LeasePriority::BackgroundWork),
                p.preemptibility.unwrap_or(Preemptibility::Checkpointable),
                p.estimated_bytes,
                Instant::now(),
            ) {
                Ok(plan) => Ok(json!({
                    "acquired": true,
                    "leaseId": plan.lease_id,
                    "plan": plan,
                })),
                Err(denied) => Ok(json!({
                    "acquired": false,
                    "denied": denied,
                })),
            }
        }
        (HandleInner::MemoryGovernor(gov), "release_work_lease") => {
            let p = ffi_params!(
                params;
                kind: WorkLeaseKind,
                #[serde(default)]
                lease_id: Option<u64>
            );
            Ok(json!({ "released": gov.release_work_lease_with_token(p.kind, p.lease_id) }))
        }
        (HandleInner::MemoryGovernor(gov), "abort_work_lease_preemption") => {
            let p = ffi_params!(
                params;
                kind: WorkLeaseKind,
                #[serde(default)]
                lease_id: Option<u64>
            );
            Ok(json!({ "aborted": gov.abort_work_lease_preemption(p.kind, p.lease_id) }))
        }
        (HandleInner::MemoryGovernor(gov), "sweep_idle") => { let (h, a) = gov.sweep_idle(Instant::now()); Ok(json!({ "evictHeavy": h, "evictAuxiliaries": a })) }
        (HandleInner::MemoryGovernor(gov), "handle_memory_pressure") => { let (h, a) = gov.handle_memory_pressure(ffi_params!(params; level: MemoryPressureLevel).level); Ok(json!({ "evictHeavy": h, "evictAuxiliaries": a })) }
        (HandleInner::MemoryGovernor(gov), "snapshot") => val(gov.snapshot()),
        _ => Err(FfiError::new("unknown_handle_op", format!("unsupported op '{op}' for handle {handle}"))),
    }
}

fn encode_spend_rejection(rej: &SpendRejection) -> Value {
    let reason = rej.to_string();
    match rej {
        SpendRejection::WrongChain { expected, actual, network } => json!({ "kind": "rejected", "code": "wrongChain", "expected": expected, "actual": actual, "network": network, "reason": reason }),
        SpendRejection::NetworkNotAllowed(n) => json!({ "kind": "rejected", "code": "networkNotAllowed", "network": n, "reason": reason }),
        SpendRejection::ProviderNotAllowed(p) => json!({ "kind": "rejected", "code": "providerNotAllowed", "provider": p, "reason": reason }),
        SpendRejection::RecipientNotAllowed(r) => json!({ "kind": "rejected", "code": "recipientNotAllowed", "recipient": r, "reason": reason }),
        SpendRejection::ExceedsPerCallLimit { requested, limit } => json!({ "kind": "rejected", "code": "exceedsPerCallLimit", "requested": requested, "limit": limit, "reason": reason }),
        SpendRejection::ExceedsDailyLimit { requested, remaining, limit } => json!({ "kind": "rejected", "code": "exceedsDailyLimit", "requested": requested, "remaining": remaining, "limit": limit, "reason": reason }),
        SpendRejection::ExceedsMonthlyLimit { requested, remaining, limit } => json!({ "kind": "rejected", "code": "exceedsMonthlyLimit", "requested": requested, "remaining": remaining, "limit": limit, "reason": reason }),
        SpendRejection::DuplicateInFlight { idempotency_key } => json!({ "kind": "rejected", "code": "duplicateInFlight", "idempotencyKey": idempotency_key, "reason": reason }),
        SpendRejection::LedgerCorrupted { quarantined_path, reason: r } => json!({ "kind": "rejected", "code": "ledgerCorrupted", "quarantinedPath": quarantined_path, "detail": r, "reason": reason }),
        SpendRejection::ClockRollback { observed, high_water_mark } => json!({ "kind": "rejected", "code": "clockRollback", "observed": observed, "highWaterMark": high_water_mark, "reason": reason }),
        SpendRejection::PersistenceFailed { reason: r } => json!({ "kind": "rejected", "code": "persistenceFailed", "detail": r, "reason": reason }),
    }
}

fn invoke_secrets_broker(sb: &SecretsBrokerHandle, op: &str, params: Value) -> FfiResult {
    match op {
        "is_running" => Ok(json!({ "running": sb.broker.is_running() })),
        "ensure_state_files" => {
            let label = ffi_params!(default params; starter_host_label: Option<String>).starter_host_label.unwrap_or_else(|| "devbox".into());
            sb.broker.ensure_state_files(&label).map_err(|e| FfiError::failed("secrets_broker_error", e))?;
            Ok(json!({ "ok": true }))
        }
        "start" => {
            let label = ffi_params!(default params; starter_host_label: Option<String>).starter_host_label.unwrap_or_else(|| "devbox".into());
            sb.broker.start(&label).map_err(|e| FfiError::new("secrets_broker_error", e))?;
            Ok(json!({ "running": true }))
        }
        "stop" => {
            sb.broker.stop();
            Ok(json!({ "running": false }))
        }
        "load_policy" => val(sb.broker.load_policy()),
        "save_policy" => {
            let policy = ffi_params!(params; policy: SecretsBrokerPolicy).policy;
            sb.broker.save_policy(&policy).map_err(|e| FfiError::failed("secrets_broker_error", e))?;
            Ok(json!({ "saved": true }))
        }
        "list_known_hosts" => val(sb.broker.list_known_hosts()),
        "remove_known_host" => {
            sb.broker.remove_known_host(&ffi_params!(params; alias: String).alias).map_err(|e| FfiError::failed("secrets_broker_error", e))?;
            Ok(json!({ "removed": true }))
        }
        "add_known_host_line" => {
            let p = ffi_params!(params; alias: String, line: String, #[serde(default)] replace: bool);
            sb.broker.add_known_host_line(&p.alias, &p.line, p.replace).map_err(|e| FfiError::failed("secrets_broker_error", e))?;
            Ok(json!({ "added": true }))
        }
        "recent_audit_entries" => val(sb.broker.recent_audit_entries(ffi_params!(default params; limit: Option<usize>).limit.unwrap_or(20))),
        "active_timed_approvals" => val(sb.broker.active_timed_approvals()),
        "revoke_approval" => Ok(json!({ "revoked": sb.broker.revoke_approval(&ffi_params!(params; id: String).id) })),
        "revoke_all_approvals" => {
            sb.broker.revoke_all_approvals();
            Ok(json!({ "revoked": true }))
        }
        "process_secrets_request" => {
            let p = ffi_params!(params; request_json: String, #[serde(default)] client_hung_up: bool);
            let req: Value = serde_json::from_str(&p.request_json).map_err(|e| FfiError::invalid(format!("invalid request JSON: {e}")))?;
            let resp = sb.broker.process_secrets_request(&req, &|| p.client_hung_up);
            Ok(json!({ "responseJson": resp.to_string() }))
        }
        "set_clocks" => {
            let p = ffi_params!(params; wall: f64, mono: f64);
            *sb.clock_override.lock().unwrap_or_else(|e| e.into_inner()) = Some((p.wall, p.mono));
            Ok(json!({ "updated": true }))
        }
        "poll_callback" => Ok(sb.hub.poll(ffi_params!(default params; timeout_ms: Option<u64>).timeout_ms.unwrap_or(500))),
        "respond_callback" => {
            let p = ffi_params!(params; id: u64, response: Value);
            Ok(json!({ "delivered": sb.hub.respond(p.id, p.response) }))
        }
        _ => Err(FfiError::new("unknown_handle_op", format!("unsupported secrets_broker op '{op}'"))),
    }
}

fn encode_mcp_decision(decision: MCPFirewallDecision) -> Value {
    match decision {
        MCPFirewallDecision::Forward { payload, audit } => json!({ "kind": "forward", "payloadBase64": b64_encode(&payload), "audit": audit }),
        MCPFirewallDecision::BlockWithResponse { response, audit } => json!({ "kind": "blockWithResponse", "responseBase64": b64_encode(&response), "audit": audit }),
        MCPFirewallDecision::Drop { audit } => json!({ "kind": "drop", "audit": audit }),
    }
}

#[cfg(test)]
mod work_lease_tests {
    use super::*;

    #[test]
    fn memory_governor_handle_enforces_aux_admission_single_gpu_work_lease_and_preemption() {
        let h = open("memory_governor", json!({ "heavyIdleTimeoutSecs": 120 })).unwrap();
        let gib = 1024u64 * 1024 * 1024;
        invoke(
            h,
            "set_memory_budget",
            json!({ "usableRam": 10 * gib, "sealedVmBytes": 0, "darkbloomReserve": 0, "marginBytes": 0 }),
        )
        .unwrap();

        // Oversized auxiliary must fail closed (acquired=false, denied!=null).
        let aux_denied = invoke(
            h,
            "acquire_auxiliary",
            json!({ "kind": "ragEmbedder", "estimatedBytes": 12 * gib, "priority": "explicitCompute" }),
        )
        .unwrap();
        assert_eq!(aux_denied["acquired"], json!(false));
        assert!(aux_denied["denied"]["reason"].is_string());

        // Single active background GPU-serving lease: Darkbloom blocks concurrent Malibu.
        let db = invoke(
            h,
            "try_acquire_work_lease",
            json!({ "kind": "darkbloom", "estimatedBytes": 5 * gib }),
        )
        .unwrap();
        assert_eq!(db["acquired"], json!(true));
        let db_lease_id = db["leaseId"].as_u64().unwrap();
        assert!(db_lease_id > 0);

        let malibu = invoke(
            h,
            "try_acquire_work_lease",
            json!({ "kind": "malibu", "estimatedBytes": 2 * gib }),
        )
        .unwrap();
        assert_eq!(malibu["acquired"], json!(false));

        // Foreground heavy model requests acknowledged preemption while KEEPING Darkbloom reserved!
        let fg_wait = invoke(
            h,
            "acquire_heavy",
            json!({ "kind": "localChat", "modelId": "qwen-8b", "estimatedBytes": 8 * gib }),
        )
        .unwrap();
        assert_eq!(fg_wait["awaitingWorkPreemption"], json!(true));
        assert!(!fg_wait["blockedByInFlight"].is_null());
        assert_eq!(fg_wait["preemptWorkLeases"], json!(["darkbloom"]));
        assert_eq!(fg_wait["preemptWorkLeaseTokens"][0]["leaseId"], json!(db_lease_id));

        // Failed/aborted stop preserves Darkbloom reservation; stale lease token is ignored.
        let aborted = invoke(
            h,
            "abort_work_lease_preemption",
            json!({ "kind": "darkbloom", "leaseId": db_lease_id }),
        )
        .unwrap();
        assert_eq!(aborted["aborted"], json!(true));
        let wrong_rel = invoke(
            h,
            "release_work_lease",
            json!({ "kind": "darkbloom", "leaseId": db_lease_id + 1 }),
        )
        .unwrap();
        assert_eq!(wrong_rel["released"], json!(false));

        // Confirmed stop with exact lease token releases exactly once, allowing foreground retry.
        let ok_rel = invoke(
            h,
            "release_work_lease",
            json!({ "kind": "darkbloom", "leaseId": db_lease_id }),
        )
        .unwrap();
        assert_eq!(ok_rel["released"], json!(true));
        let dup_rel = invoke(
            h,
            "release_work_lease",
            json!({ "kind": "darkbloom", "leaseId": db_lease_id }),
        )
        .unwrap();
        assert_eq!(dup_rel["released"], json!(false));

        let fg = invoke(
            h,
            "acquire_heavy",
            json!({ "kind": "localChat", "modelId": "qwen-8b", "estimatedBytes": 8 * gib }),
        )
        .unwrap();
        assert!(fg["blockedByInFlight"].is_null());
        assert_eq!(fg["awaitingWorkPreemption"], json!(false));
        let fg_lease_id = fg["leaseId"].as_u64().unwrap();
        assert!(fg_lease_id > 0);

        // Stale lease token MUST NOT release active heavy slot.
        let wrong_heavy_rel = invoke(
            h,
            "release_heavy",
            json!({ "kind": "localChat", "modelId": "qwen-8b", "leaseId": fg_lease_id + 1 }),
        )
        .unwrap();
        assert_eq!(wrong_heavy_rel["released"], json!(false));

        let ok_heavy_rel = invoke(
            h,
            "release_heavy",
            json!({ "kind": "localChat", "modelId": "qwen-8b", "leaseId": fg_lease_id }),
        )
        .unwrap();
        assert_eq!(ok_heavy_rel["released"], json!(true));

        // Restoring an unconfirmed eviction retains conservative accounting in the snapshot.
        invoke(
            h,
            "restore_unconfirmed_evictions",
            json!({
                "heavy": [],
                "auxiliaries": [{ "kind": "supertonicVoice", "estimatedBytes": 2 * gib }]
            }),
        )
        .unwrap();
        let snap = invoke(h, "snapshot", json!({})).unwrap();
        assert_eq!(snap["activeAuxiliaryBytes"], json!(2 * gib));

        let rel = invoke(h, "release_work_lease", json!({ "kind": "malibu" })).unwrap();
        assert_eq!(rel["released"], json!(false));
        assert!(close(h));
    }
}
