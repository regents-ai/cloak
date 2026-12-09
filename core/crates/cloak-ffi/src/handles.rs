//! Stateful opaque-handle table for `cloak_ffi_handle_{open,invoke,close}`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use cloak_core::ai_profile::{AiProfileCategory, AiProfileStore};
use cloak_core::bridge::{ArcBridgeJournal, BridgeTransferJournal, BridgeTransferRecord, GatewayTransferRecord, PendingCctpBurn};
use cloak_core::knowledge_history::{KnowledgeHistoryStore, KnowledgeSnapshotKind};
use cloak_core::mcp_firewall::{MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy};
use cloak_core::memory_governor::{AuxiliaryRuntimeKind, HeavyModelKind, MemoryGovernor, MemoryPressureLevel};
use cloak_core::permissions::{ContextPermissionScope, PermissionCenter, PermissionCheckOutcome, PermissionDuration};
use cloak_core::privacy_shield::{PrivacyShield, PrivacyShieldPolicy, RedactionMap, StreamingUnscrubber};
use cloak_core::private_inbox::{PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore};
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::spend_guard::{PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote, SpendRejection};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{FfiError, FfiResult, b64_decode, b64_encode, parse_timestamp};

enum HandleInner {
    RedactionMap(RedactionMap),
    StreamingUnscrubber(StreamingUnscrubber),
    Rag(LocalFolderRagIndex),
    SpendLedger(Arc<Mutex<SpendLedger>>),
    Permissions(PermissionCenter),
    AiProfile(AiProfileStore),
    PrivateInbox(PrivateInboxStore),
    KnowledgeHistory(KnowledgeHistoryStore),
    BridgeJournal(BridgeTransferJournal),
    ArcJournal(ArcBridgeJournal),
    McpFirewall(MCPFirewallEngine),
    MemoryGovernor(MemoryGovernor),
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
    let mut g = SHARED_SPEND_LEDGERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = g.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(Mutex::new(SpendLedger::open_live(Some(path), max_stored_receipts)));
    g.insert(key, Arc::downgrade(&created));
    created
}
static TABLE: OnceLock<Mutex<HashMap<u64, Arc<Mutex<HandleInner>>>>> = OnceLock::new();
fn table() -> &'static Mutex<HashMap<u64, Arc<Mutex<HandleInner>>>> { TABLE.get_or_init(|| Mutex::new(HashMap::new())) }
fn val<T: serde::Serialize>(v: T) -> FfiResult { serde_json::to_value(v).map_err(|e| FfiError::failed("serialize", e)) }
fn insert_handle(inner: HandleInner) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    table().lock().unwrap_or_else(|e| e.into_inner()).insert(id, Arc::new(Mutex::new(inner)));
    id
}

pub fn open(kind: &str, config: Value) -> FfiResult<u64> {
    let inner = match kind {
        "redaction_map" => HandleInner::RedactionMap(RedactionMap::new()),
        "rag" => {
            let c = ffi_params!(default config; in_memory: Option<bool>, db_path: Option<PathBuf>);
            let idx = if c.in_memory.unwrap_or(false) { LocalFolderRagIndex::in_memory() }
                else { LocalFolderRagIndex::open(&c.db_path.unwrap_or_else(LocalFolderRagIndex::default_db_path)) };
            HandleInner::Rag(idx.map_err(|e| FfiError::failed("rag_error", e))?)
        }
        "spend_ledger" => {
            let c = ffi_params!(default config; in_memory: Option<bool>, path: Option<PathBuf>, max_stored_receipts: Option<usize>);
            let cap = c.max_stored_receipts.unwrap_or(if c.in_memory.unwrap_or(false) { 200 } else { 10_000 });
            let ledger = match (c.in_memory.unwrap_or(false), c.path) {
                (false, Some(path)) => SpendLedger::open(Some(path), cap),
                _ => SpendLedger::open(None, cap),
            };
            HandleInner::SpendLedger(Arc::new(Mutex::new(ledger)))
        }
        "permissions" => HandleInner::Permissions(PermissionCenter::open(&ffi_params!(config; data_dir: PathBuf).data_dir)),
        "ai_profile" => HandleInner::AiProfile(AiProfileStore::open(&ffi_params!(config; data_dir: PathBuf).data_dir)),
        "private_inbox" => HandleInner::PrivateInbox(PrivateInboxStore::open(&ffi_params!(config; data_dir: PathBuf).data_dir)),
        "knowledge_history" => HandleInner::KnowledgeHistory(KnowledgeHistoryStore::open(&ffi_params!(config; data_dir: PathBuf).data_dir)),
        "bridge_journal" => HandleInner::BridgeJournal(BridgeTransferJournal::open(ffi_params!(config; path: PathBuf).path)),
        "arc_journal" => HandleInner::ArcJournal(ArcBridgeJournal::open(ffi_params!(config; path: PathBuf).path)),
        "mcp_firewall" => {
            let c = ffi_params!(config; policy: MCPFirewallPolicy, server_name: String);
            HandleInner::McpFirewall(MCPFirewallEngine::new(c.policy, &c.server_name))
        }
        "memory_governor" => HandleInner::MemoryGovernor(MemoryGovernor::new(ffi_params!(default config; heavy_idle_timeout_secs: Option<u64>).heavy_idle_timeout_secs.map(Duration::from_secs))),
        _ => return Err(FfiError::new("unknown_handle_kind", format!("unsupported kind: {kind}"))),
    };
    Ok(insert_handle(inner))
}

pub fn close(handle: u64) -> bool { table().lock().unwrap_or_else(|e| e.into_inner()).remove(&handle).is_some() }

pub fn invoke(handle: u64, op: &str, params: Value) -> FfiResult {
    let entry = table().lock().unwrap_or_else(|e| e.into_inner()).get(&handle).cloned()
        .ok_or_else(|| FfiError::new("invalid_handle", format!("handle {handle} not found")))?;
    let mut guard = entry.lock().unwrap_or_else(|e| e.into_inner());
    match (&mut *guard, op) {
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

        // ---- PermissionCenter ----
        (HandleInner::Permissions(pc), "list_active_grants") => val(pc.list_active_grants(parse_timestamp(ffi_params!(default params; now: Option<String>).now.as_deref())?)),
        (HandleInner::Permissions(pc), "list_audit") => val(pc.list_audit()),
        (HandleInner::Permissions(pc), "check_and_consume") => {
            let p = ffi_params!(params; app_id: Uuid, app_name: String, scope: ContextPermissionScope, now: Option<String>);
            Ok(match pc.check_and_consume(p.app_id, &p.app_name, p.scope, parse_timestamp(p.now.as_deref())?) {
                PermissionCheckOutcome::Allowed { grant } => json!({ "kind": "allowed", "grant": grant }),
                PermissionCheckOutcome::HardBlocked { reason } => json!({ "kind": "hardBlocked", "reason": reason }),
                PermissionCheckOutcome::NeedsPrompt => json!({ "kind": "needsPrompt" }),
            })
        }
        (HandleInner::Permissions(pc), "grant") => {
            let p = ffi_params!(params; app_id: Uuid, app_name: String, scope: ContextPermissionScope, duration: PermissionDuration, #[serde(default)] allowed_profile_categories: Vec<AiProfileCategory>, allowed_output_folder: Option<String>, inference_budget_micro_usd: Option<u64>, now: Option<String>);
            val(pc.grant_with_options(p.app_id, &p.app_name, p.scope, p.duration, p.allowed_profile_categories, p.allowed_output_folder, p.inference_budget_micro_usd, parse_timestamp(p.now.as_deref())?).map_err(|e| FfiError::new("permission_error", e))?)
        }
        (HandleInner::Permissions(pc), "revoke") => Ok(json!({ "revoked": pc.revoke(ffi_params!(params; grant_id: Uuid).grant_id) })),
        (HandleInner::Permissions(pc), "record_inference_spend") => { let p = ffi_params!(params; app_id: Uuid, micro_usd: u64, now: Option<String>); pc.record_inference_spend(p.app_id, p.micro_usd, parse_timestamp(p.now.as_deref())?); Ok(json!({ "recorded": true })) }
        (HandleInner::Permissions(pc), "active_inference_budget_remaining") => { let p = ffi_params!(params; app_id: Uuid, now: Option<String>); Ok(json!({ "remainingMicroUsd": pc.active_inference_budget_remaining_micro_usd(p.app_id, parse_timestamp(p.now.as_deref())?) })) }
        (HandleInner::Permissions(pc), "reserve_inference_budget") => {
            let p = ffi_params!(params; app_id: Uuid, max_micro_usd: u64, now: Option<String>);
            Ok(json!({ "holdId": pc.reserve_inference_budget(p.app_id, p.max_micro_usd, parse_timestamp(p.now.as_deref())?).map_err(|e| FfiError::new("permission_budget_exhausted", e))? }))
        }
        (HandleInner::Permissions(pc), "settle_inference_budget_hold") => { let p = ffi_params!(params; hold_id: Uuid, actual_micro_usd: u64, now: Option<String>); pc.settle_inference_budget_hold(p.hold_id, p.actual_micro_usd, parse_timestamp(p.now.as_deref())?); Ok(json!({ "settled": true })) }
        (HandleInner::Permissions(pc), "charge_ambiguous_inference_budget_hold") => { let p = ffi_params!(params; hold_id: Uuid, now: Option<String>); pc.charge_ambiguous_inference_budget_hold(p.hold_id, parse_timestamp(p.now.as_deref())?); Ok(json!({ "charged": true })) }
        (HandleInner::Permissions(pc), "release_inference_budget_hold") => { pc.release_inference_budget_hold(ffi_params!(params; hold_id: Uuid).hold_id); Ok(json!({ "released": true })) }
        (HandleInner::Permissions(pc), "record_audit") => { let p = ffi_params!(params; app_id: Uuid, app_name: String, scope: ContextPermissionScope, decision: String, detail: String); pc.record_audit(p.app_id, &p.app_name, p.scope, &p.decision, &p.detail); Ok(json!({ "recorded": true })) }

        // ---- AiProfileStore ----
        (HandleInner::AiProfile(store), "snapshot") => val(store.snapshot()),
        (HandleInner::AiProfile(store), "add_manual_entry") => { let p = ffi_params!(params; category: AiProfileCategory, text: String); val(store.add_manual_entry(p.category, p.text).map_err(|e| FfiError::failed("ai_profile_error", e))?) }
        (HandleInner::AiProfile(store), "stage_candidate") => { let p = ffi_params!(params; category: AiProfileCategory, text: String, source_label: String); val(store.stage_candidate(p.category, p.text, &p.source_label).map_err(|e| FfiError::failed("ai_profile_error", e))?) }
        (HandleInner::AiProfile(store), "approve_entry") => val(store.approve_entry(ffi_params!(params; id: Uuid).id).map_err(|e| FfiError::failed("ai_profile_error", e))?),
        (HandleInner::AiProfile(store), "update_entry") => { let p = ffi_params!(params; id: Uuid, category: AiProfileCategory, text: String); val(store.update_entry(p.id, p.category, p.text).map_err(|e| FfiError::failed("ai_profile_error", e))?) }
        (HandleInner::AiProfile(store), "delete_entry") => { store.delete_entry(ffi_params!(params; id: Uuid).id).map_err(|e| FfiError::failed("ai_profile_error", e))?; Ok(json!({ "deleted": true })) }
        (HandleInner::AiProfile(store), "set_category_enabled") => { let p = ffi_params!(params; category: AiProfileCategory, enabled: bool); store.set_category_enabled(p.category, p.enabled).map_err(|e| FfiError::failed("ai_profile_error", e))?; Ok(json!({ "updated": true })) }
        (HandleInner::AiProfile(store), "local_prompt_block") => Ok(json!({ "block": store.local_prompt_block() })),
        (HandleInner::AiProfile(store), "export_markdown") => Ok(json!({ "markdown": store.export_markdown() })),
        (HandleInner::AiProfile(store), "export_json") => Ok(json!({ "json": store.export_json().map_err(|e| FfiError::failed("ai_profile_error", e))? })),
        (HandleInner::AiProfile(store), "import_external_bytes") => { let p = ffi_params!(params; bytes_base64: String, source_label: String); val(store.import_external_bytes(&b64_decode(&p.bytes_base64)?, &p.source_label).map_err(|e| FfiError::failed("ai_profile_error", e))?) }

        // ---- PrivateInboxStore & KnowledgeHistoryStore ----
        (HandleInner::PrivateInbox(store), "list") => val(store.list()),
        (HandleInner::PrivateInbox(store), "get") => val(store.get(ffi_params!(params; id: Uuid).id)),
        (HandleInner::PrivateInbox(store), "add_item") => { let p = ffi_params!(params; title: Option<String>, content: String, source: PrivateInboxSource, source_label: Option<String>); val(store.add_item(p.title, p.content, p.source, p.source_label).map_err(|e| FfiError::failed("inbox_error", e))?) }
        (HandleInner::PrivateInbox(store), "set_status") => { let p = ffi_params!(params; id: Uuid, status: PrivateInboxStatus); val(store.set_status(p.id, p.status).map_err(|e| FfiError::failed("inbox_error", e))?) }
        (HandleInner::PrivateInbox(store), "record_promotion") => { let p = ffi_params!(params; id: Uuid, promoted_path: String); val(store.record_promotion(p.id, &p.promoted_path).map_err(|e| FfiError::failed("inbox_error", e))?) }
        (HandleInner::PrivateInbox(store), "delete") => { store.delete(ffi_params!(params; id: Uuid).id).map_err(|e| FfiError::failed("inbox_error", e))?; Ok(json!({ "deleted": true })) }
        (HandleInner::KnowledgeHistory(store), "list") => val(store.list()),
        (HandleInner::KnowledgeHistory(store), "get") => val(store.get(ffi_params!(params; id: Uuid).id).map_err(|e| FfiError::failed("history_error", e))?),
        (HandleInner::KnowledgeHistory(store), "capture") => { let p = ffi_params!(params; kind: KnowledgeSnapshotKind, label: String, payload_utf8: String); val(store.capture(p.kind, p.label, &p.payload_utf8).map_err(|e| FfiError::failed("history_error", e))?) }

        // ---- Bridge & Arc Journals ----
        (HandleInner::BridgeJournal(j), "status") => Ok(json!({ "isCorrupted": j.is_corrupted(), "corruptionError": j.corruption_error(), "records": j.records() })),
        (HandleInner::BridgeJournal(j), "record") => { j.record(ffi_params!(params; entry: BridgeTransferRecord).entry).map_err(|e| FfiError::failed("journal_error", e))?; Ok(json!({ "recorded": true })) }
        (HandleInner::BridgeJournal(j), "update_status") => {
            let p = ffi_params!(params; request_id: String, status: String, origin_tx_hash: Option<String>, destination_tx_hash: Option<String>);
            val(j.update_status(&p.request_id, &p.status, p.origin_tx_hash, p.destination_tx_hash).map_err(|e| FfiError::failed("journal_error", e))?)
        }
        (HandleInner::ArcJournal(j), "status") => Ok(json!({ "isCorrupted": j.is_corrupted(), "corruptionError": j.corruption_error(), "snapshot": j.snapshot() })),
        (HandleInner::ArcJournal(j), "record_cctp_burn") => { j.record_cctp_burn(ffi_params!(params; entry: PendingCctpBurn).entry).map_err(|e| FfiError::failed("journal_error", e))?; Ok(json!({ "recorded": true })) }
        (HandleInner::ArcJournal(j), "remove_cctp_burn") => { j.remove_cctp_burn(&ffi_params!(params; burn_tx_hash: String).burn_tx_hash).map_err(|e| FfiError::failed("journal_error", e))?; Ok(json!({ "removed": true })) }
        (HandleInner::ArcJournal(j), "record_gateway_transfer") => { j.record_gateway_transfer(ffi_params!(params; entry: GatewayTransferRecord).entry).map_err(|e| FfiError::failed("journal_error", e))?; Ok(json!({ "recorded": true })) }

        // ---- MCPFirewallEngine & MemoryGovernor ----
        (HandleInner::McpFirewall(eng), "inspect_client_message") => Ok(encode_mcp_decision(eng.inspect_client_message(&b64_decode(&ffi_params!(params; line_base64: String).line_base64)?))),
        (HandleInner::McpFirewall(eng), "inspect_server_message") => Ok(encode_mcp_decision(eng.inspect_server_message(&b64_decode(&ffi_params!(params; line_base64: String).line_base64)?))),
        (HandleInner::MemoryGovernor(gov), "set_heavy_idle_timeout") => { gov.set_heavy_idle_timeout(ffi_params!(params; timeout_secs: Option<u64>).timeout_secs.map(Duration::from_secs)); Ok(json!({ "updated": true })) }
        (HandleInner::MemoryGovernor(gov), "acquire_heavy") => { let p = ffi_params!(params; kind: HeavyModelKind, model_id: String, estimated_bytes: u64); val(gov.acquire_heavy(p.kind, p.model_id, p.estimated_bytes, Instant::now())) }
        (HandleInner::MemoryGovernor(gov), "release_heavy") => {
            let p = ffi_params!(params; kind: HeavyModelKind, #[serde(default)] model_id: Option<String>);
            if let Some(mid) = p.model_id.as_deref().filter(|s| !s.is_empty()) {
                gov.release_heavy_model(p.kind, mid, Instant::now());
            } else {
                gov.release_heavy(p.kind, Instant::now());
            }
            Ok(json!({ "released": true }))
        }
        (HandleInner::MemoryGovernor(gov), "clear_heavy") => { gov.clear_heavy(ffi_params!(params; kind: Option<HeavyModelKind>).kind); Ok(json!({ "cleared": true })) }
        (HandleInner::MemoryGovernor(gov), "acquire_auxiliary") => { let p = ffi_params!(params; kind: AuxiliaryRuntimeKind, estimated_bytes: u64); gov.acquire_auxiliary(p.kind, p.estimated_bytes, Instant::now()); Ok(json!({ "acquired": true })) }
        (HandleInner::MemoryGovernor(gov), "release_auxiliary") => Ok(json!({ "evictImmediately": gov.release_auxiliary(ffi_params!(params; kind: AuxiliaryRuntimeKind).kind, Instant::now()) })),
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

fn encode_mcp_decision(decision: MCPFirewallDecision) -> Value {
    match decision {
        MCPFirewallDecision::Forward { payload, audit } => json!({ "kind": "forward", "payloadBase64": b64_encode(&payload), "audit": audit }),
        MCPFirewallDecision::BlockWithResponse { response, audit } => json!({ "kind": "blockWithResponse", "responseBase64": b64_encode(&response), "audit": audit }),
        MCPFirewallDecision::Drop { audit } => json!({ "kind": "drop", "audit": audit }),
    }
}
