//! Stateful opaque-handle table for `cloak_ffi_handle_{open,invoke,close}`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cloak_core::ai_profile::{AiProfileCategory, AiProfileStore};
use cloak_core::bridge::{
    ArcBridgeJournal, BridgeTransferJournal, BridgeTransferRecord, GatewayTransferRecord,
    PendingCctpBurn,
};
use cloak_core::knowledge_history::{KnowledgeHistoryStore, KnowledgeSnapshotKind};
use cloak_core::mcp_firewall::{MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy};
use cloak_core::memory_governor::{
    AuxiliaryRuntimeKind, HeavyModelKind, MemoryGovernor, MemoryPressureLevel,
};
use cloak_core::permissions::{
    ContextPermissionScope, PermissionCenter, PermissionCheckOutcome, PermissionDuration,
};
use cloak_core::privacy_shield::{
    PrivacyShield, PrivacyShieldPolicy, RedactionMap, StreamingUnscrubber,
};
use cloak_core::private_inbox::{PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore};
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::spend_guard::{
    SpendCostSource, SpendDecision, SpendLedger, SpendPolicy, SpendQuote,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{FfiError, FfiResult, b64_decode, b64_encode, parse_params, parse_timestamp};

enum HandleInner {
    RedactionMap(RedactionMap),
    StreamingUnscrubber(StreamingUnscrubber),
    Rag(LocalFolderRagIndex),
    SpendLedger(SpendLedger),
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
static TABLE: OnceLock<Mutex<HashMap<u64, Arc<Mutex<HandleInner>>>>> = OnceLock::new();

fn table() -> &'static Mutex<HashMap<u64, Arc<Mutex<HandleInner>>>> {
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn val<T: serde::Serialize>(v: T) -> FfiResult {
    serde_json::to_value(v).map_err(|e| FfiError::failed("serialize", e))
}

fn insert_handle(inner: HandleInner) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, Arc::new(Mutex::new(inner)));
    id
}

pub fn open(kind: &str, config: Value) -> FfiResult<u64> {
    let inner = match kind {
        "redaction_map" => HandleInner::RedactionMap(RedactionMap::new()),
        "rag" => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct C { in_memory: Option<bool>, db_path: Option<PathBuf> }
            let c: C = parse_params(config)?;
            let idx = if c.in_memory.unwrap_or(false) {
                LocalFolderRagIndex::in_memory()
            } else {
                let p = c.db_path.unwrap_or_else(LocalFolderRagIndex::default_db_path);
                LocalFolderRagIndex::open(&p)
            }
            .map_err(|e| FfiError::failed("rag_error", e))?;
            HandleInner::Rag(idx)
        }
        "spend_ledger" => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct C { in_memory: Option<bool>, path: Option<PathBuf>, max_stored_receipts: Option<usize> }
            let c: C = parse_params(config)?;
            let ledger = if c.in_memory.unwrap_or(false) {
                SpendLedger::in_memory()
            } else {
                SpendLedger::open(c.path, c.max_stored_receipts.unwrap_or(10_000))
            };
            HandleInner::SpendLedger(ledger)
        }
        "permissions" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct C { data_dir: PathBuf }
            let c: C = parse_params(config)?;
            HandleInner::Permissions(PermissionCenter::open(&c.data_dir))
        }
        "ai_profile" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct C { data_dir: PathBuf }
            let c: C = parse_params(config)?;
            HandleInner::AiProfile(AiProfileStore::open(&c.data_dir))
        }
        "private_inbox" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct C { data_dir: PathBuf }
            let c: C = parse_params(config)?;
            HandleInner::PrivateInbox(PrivateInboxStore::open(&c.data_dir))
        }
        "knowledge_history" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct C { data_dir: PathBuf }
            let c: C = parse_params(config)?;
            HandleInner::KnowledgeHistory(KnowledgeHistoryStore::open(&c.data_dir))
        }
        "bridge_journal" => {
            #[derive(Deserialize)]
            struct C { path: PathBuf }
            let c: C = parse_params(config)?;
            HandleInner::BridgeJournal(BridgeTransferJournal::open(c.path))
        }
        "arc_journal" => {
            #[derive(Deserialize)]
            struct C { path: PathBuf }
            let c: C = parse_params(config)?;
            HandleInner::ArcJournal(ArcBridgeJournal::open(c.path))
        }
        "mcp_firewall" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct C { policy: MCPFirewallPolicy, server_name: String }
            let c: C = parse_params(config)?;
            HandleInner::McpFirewall(MCPFirewallEngine::new(c.policy, &c.server_name))
        }
        "memory_governor" => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct C { heavy_idle_timeout_secs: Option<u64> }
            let c: C = parse_params(config)?;
            HandleInner::MemoryGovernor(MemoryGovernor::new(
                c.heavy_idle_timeout_secs.map(Duration::from_secs),
            ))
        }
        _ => return Err(FfiError::new("unknown_handle_kind", format!("unsupported kind: {kind}"))),
    };
    Ok(insert_handle(inner))
}

pub fn close(handle: u64) -> bool {
    table().lock().unwrap_or_else(|e| e.into_inner()).remove(&handle).is_some()
}

pub fn invoke(handle: u64, op: &str, params: Value) -> FfiResult {
    let entry = table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .cloned()
        .ok_or_else(|| FfiError::new("invalid_handle", format!("handle {handle} not found")))?;
    let mut guard = entry.lock().unwrap_or_else(|e| e.into_inner());

    match (&mut *guard, op) {
        // ---- RedactionMap ----
        (HandleInner::RedactionMap(map), "mask") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { text: String, #[serde(default)] private_terms: Vec<String> }
            let p: P = parse_params(params)?;
            let (out, count) = map.mask(&p.text, &p.private_terms);
            Ok(json!({ "text": out, "count": count }))
        }
        (HandleInner::RedactionMap(map), "apply_existing_aliases") => {
            #[derive(Deserialize)]
            struct P { text: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "text": map.apply_existing_aliases(&p.text) }))
        }
        (HandleInner::RedactionMap(map), "restore") => {
            #[derive(Deserialize)]
            struct P { text: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "text": map.restore(&p.text) }))
        }
        (HandleInner::RedactionMap(map), "restore_counting") => {
            #[derive(Deserialize)]
            struct P { text: String }
            let p: P = parse_params(params)?;
            let (out, count) = map.restore_counting(&p.text);
            Ok(json!({ "text": out, "count": count }))
        }
        (HandleInner::RedactionMap(map), "protect_request_json") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String, policy: PrivacyShieldPolicy }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            let prot = PrivacyShield::protect_request_json(&bytes, map, &p.policy)
                .map_err(|e| FfiError::failed("privacy_shield_error", e))?;
            Ok(json!({
                "bodyBase64": b64_encode(&prot.data),
                "maskedCount": prot.masked_count,
                "degradedPrivacyReason": prot.degraded_privacy_reason,
            }))
        }
        (HandleInner::RedactionMap(map), "restore_completion_json") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { completion_base64: String }
            let p: P = parse_params(params)?;
            let (out, count) =
                PrivacyShield::restore_completion_json(&b64_decode(&p.completion_base64)?, map);
            Ok(json!({ "completionBase64": b64_encode(&out), "restoredCount": count }))
        }
        (HandleInner::RedactionMap(map), "aliases") => val(map.aliases()),
        (HandleInner::RedactionMap(map), "stats") => {
            Ok(json!({ "len": map.len(), "isEmpty": map.is_empty() }))
        }
        (HandleInner::RedactionMap(map), "spawn_streaming_unscrubber") => {
            let cloned = map.clone();
            drop(guard);
            let id = insert_handle(HandleInner::StreamingUnscrubber(StreamingUnscrubber::new(cloned)));
            Ok(json!({ "handle": id }))
        }

        // ---- StreamingUnscrubber ----
        (HandleInner::StreamingUnscrubber(u), "push") => {
            #[derive(Deserialize)]
            struct P { chunk: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "text": u.push(&p.chunk) }))
        }
        (HandleInner::StreamingUnscrubber(u), "finish") => Ok(json!({ "text": u.finish() })),

        // ---- LocalFolderRagIndex ----
        (HandleInner::Rag(idx), "add_and_index_folder") => {
            #[derive(Deserialize)]
            struct P { path: PathBuf }
            let p: P = parse_params(params)?;
            val(idx
                .add_and_index_folder(&p.path)
                .map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "reindex_folder") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { folder_id: String }
            let p: P = parse_params(params)?;
            val(idx
                .reindex_folder(&p.folder_id)
                .map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "remove_folder") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { folder_id: String }
            let p: P = parse_params(params)?;
            Ok(json!({
                "removed": idx.remove_folder(&p.folder_id).map_err(|e| FfiError::failed("rag_error", e))?
            }))
        }
        (HandleInner::Rag(idx), "list_folders") => {
            val(idx.list_folders().map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "index_size") => {
            val(idx.index_size().map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "clear") => {
            idx.clear().map_err(|e| FfiError::failed("rag_error", e))?;
            Ok(json!({ "cleared": true }))
        }
        (HandleInner::Rag(idx), "search") => {
            #[derive(Deserialize)]
            struct P { query: String, limit: Option<usize> }
            let p: P = parse_params(params)?;
            val(idx
                .search(&p.query, p.limit.unwrap_or(8))
                .map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "scoped_search") => {
            #[derive(Deserialize)]
            struct P { folder: Option<String>, query: String, limit: Option<usize> }
            let p: P = parse_params(params)?;
            val(idx
                .scoped_search(p.folder.as_deref(), &p.query, p.limit.unwrap_or(8))
                .map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "folder_summary") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { folder_id: String }
            let p: P = parse_params(params)?;
            val(idx
                .folder_summary(&p.folder_id)
                .map_err(|e| FfiError::failed("rag_error", e))?)
        }
        (HandleInner::Rag(idx), "library_documents") => {
            #[derive(Deserialize)]
            struct P { folder: String }
            let p: P = parse_params(params)?;
            val(idx
                .library_documents(&p.folder)
                .map_err(|e| FfiError::failed("rag_error", e))?)
        }

        // ---- SpendLedger ----
        (HandleInner::SpendLedger(ledger), "authorize") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                quote: SpendQuote,
                policy: SpendPolicy,
                app_daily_limit_micro_usd: Option<u64>,
                app_monthly_limit_micro_usd: Option<u64>,
                app_per_call_limit_micro_usd: Option<u64>,
                now: Option<String>,
            }
            let p: P = parse_params(params)?;
            let now = parse_timestamp(p.now.as_deref())?;
            Ok(match ledger.authorize(
                &p.quote,
                &p.policy,
                p.app_daily_limit_micro_usd,
                p.app_monthly_limit_micro_usd,
                p.app_per_call_limit_micro_usd,
                now,
            ) {
                SpendDecision::Approved { reservation_id } => {
                    json!({ "kind": "approved", "reservationId": reservation_id })
                }
                SpendDecision::IdempotentReplay { receipt } => {
                    json!({ "kind": "idempotentReplay", "receipt": receipt })
                }
                SpendDecision::Rejected(rej) => {
                    json!({ "kind": "rejected", "reason": rej.to_string() })
                }
            })
        }
        (HandleInner::SpendLedger(ledger), "settle") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                reservation_id: Uuid,
                actual_micro_usd: u64,
                network_fee_micro_usd: Option<u64>,
                tx_hash: Option<String>,
                cost_source: Option<SpendCostSource>,
                diem_credits_micro_usd: Option<u64>,
                usd_credits_micro_usd: Option<u64>,
            }
            let p: P = parse_params(params)?;
            if p.cost_source.is_some()
                || p.diem_credits_micro_usd.is_some()
                || p.usd_credits_micro_usd.is_some()
            {
                ledger.settle_detailed(
                    p.reservation_id,
                    p.actual_micro_usd,
                    p.network_fee_micro_usd,
                    p.tx_hash,
                    p.cost_source,
                    p.diem_credits_micro_usd,
                    p.usd_credits_micro_usd,
                );
            } else {
                ledger.settle(p.reservation_id, p.actual_micro_usd, p.network_fee_micro_usd, p.tx_hash);
            }
            Ok(json!({ "settled": true }))
        }
        (HandleInner::SpendLedger(ledger), "mark_ambiguous") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { reservation_id: Uuid, cost_source: Option<SpendCostSource> }
            let p: P = parse_params(params)?;
            match p.cost_source {
                Some(src) => ledger.mark_ambiguous_with_source(p.reservation_id, src),
                None => ledger.mark_ambiguous(p.reservation_id),
            }
            Ok(json!({ "marked": true }))
        }
        (HandleInner::SpendLedger(ledger), "release") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { reservation_id: Uuid, failed: bool }
            let p: P = parse_params(params)?;
            ledger.release(p.reservation_id, p.failed);
            Ok(json!({ "released": true }))
        }
        (HandleInner::SpendLedger(ledger), "snapshot") => {
            #[derive(Deserialize, Default)]
            struct P { now: Option<String> }
            let p: P = parse_params(params)?;
            val(ledger.snapshot(parse_timestamp(p.now.as_deref())?))
        }
        (HandleInner::SpendLedger(ledger), "all_receipts") => val(ledger.all_receipts()),
        (HandleInner::SpendLedger(ledger), "status") => Ok(json!({
            "isCorrupted": ledger.is_corrupted(),
            "quarantinedFilePath": ledger.quarantined_file_path(),
        })),
        (HandleInner::SpendLedger(ledger), "acknowledge_and_reset") => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct P { carry_forward_spent_today_micro_usd: Option<u64>, now: Option<String> }
            let p: P = parse_params(params)?;
            Ok(json!({
                "quarantinedBackup": ledger.acknowledge_and_reset_corrupt_ledger(
                    p.carry_forward_spent_today_micro_usd.unwrap_or(0),
                    parse_timestamp(p.now.as_deref())?,
                )
            }))
        }
        (HandleInner::SpendLedger(ledger), "clear_history") => {
            ledger.clear_history();
            Ok(json!({ "cleared": true }))
        }

        // ---- PermissionCenter ----
        (HandleInner::Permissions(pc), "list_active_grants") => {
            #[derive(Deserialize, Default)]
            struct P { now: Option<String> }
            let p: P = parse_params(params)?;
            val(pc.list_active_grants(parse_timestamp(p.now.as_deref())?))
        }
        (HandleInner::Permissions(pc), "list_audit") => val(pc.list_audit()),
        (HandleInner::Permissions(pc), "check_and_consume") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                app_id: Uuid,
                app_name: String,
                scope: ContextPermissionScope,
                now: Option<String>,
            }
            let p: P = parse_params(params)?;
            Ok(match pc.check_and_consume(p.app_id, &p.app_name, p.scope, parse_timestamp(p.now.as_deref())?) {
                PermissionCheckOutcome::Allowed { grant } => json!({ "kind": "allowed", "grant": grant }),
                PermissionCheckOutcome::HardBlocked { reason } => json!({ "kind": "hardBlocked", "reason": reason }),
                PermissionCheckOutcome::NeedsPrompt => json!({ "kind": "needsPrompt" }),
            })
        }
        (HandleInner::Permissions(pc), "grant") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                app_id: Uuid,
                app_name: String,
                scope: ContextPermissionScope,
                duration: PermissionDuration,
                #[serde(default)]
                allowed_profile_categories: Vec<AiProfileCategory>,
                allowed_output_folder: Option<String>,
                inference_budget_micro_usd: Option<u64>,
                now: Option<String>,
            }
            let p: P = parse_params(params)?;
            let now = parse_timestamp(p.now.as_deref())?;
            let out = pc
                .grant_with_options(
                    p.app_id,
                    &p.app_name,
                    p.scope,
                    p.duration,
                    p.allowed_profile_categories,
                    p.allowed_output_folder,
                    p.inference_budget_micro_usd,
                    now,
                )
                .map_err(|e| FfiError::new("permission_error", e))?;
            val(out)
        }
        (HandleInner::Permissions(pc), "revoke") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { grant_id: Uuid }
            let p: P = parse_params(params)?;
            Ok(json!({ "revoked": pc.revoke(p.grant_id) }))
        }
        (HandleInner::Permissions(pc), "record_inference_spend") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { app_id: Uuid, micro_usd: u64, now: Option<String> }
            let p: P = parse_params(params)?;
            pc.record_inference_spend(p.app_id, p.micro_usd, parse_timestamp(p.now.as_deref())?);
            Ok(json!({ "recorded": true }))
        }
        (HandleInner::Permissions(pc), "active_inference_budget_remaining") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { app_id: Uuid, now: Option<String> }
            let p: P = parse_params(params)?;
            Ok(json!({ "remainingMicroUsd": pc.active_inference_budget_remaining_micro_usd(p.app_id, parse_timestamp(p.now.as_deref())?) }))
        }
        (HandleInner::Permissions(pc), "reserve_inference_budget") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { app_id: Uuid, max_micro_usd: u64, now: Option<String> }
            let p: P = parse_params(params)?;
            let hold_id = pc
                .reserve_inference_budget(p.app_id, p.max_micro_usd, parse_timestamp(p.now.as_deref())?)
                .map_err(|e| FfiError::new("permission_budget_exhausted", e))?;
            Ok(json!({ "holdId": hold_id }))
        }
        (HandleInner::Permissions(pc), "settle_inference_budget_hold") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { hold_id: Uuid, actual_micro_usd: u64, now: Option<String> }
            let p: P = parse_params(params)?;
            pc.settle_inference_budget_hold(p.hold_id, p.actual_micro_usd, parse_timestamp(p.now.as_deref())?);
            Ok(json!({ "settled": true }))
        }
        (HandleInner::Permissions(pc), "charge_ambiguous_inference_budget_hold") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { hold_id: Uuid, now: Option<String> }
            let p: P = parse_params(params)?;
            pc.charge_ambiguous_inference_budget_hold(p.hold_id, parse_timestamp(p.now.as_deref())?);
            Ok(json!({ "charged": true }))
        }
        (HandleInner::Permissions(pc), "release_inference_budget_hold") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { hold_id: Uuid }
            let p: P = parse_params(params)?;
            pc.release_inference_budget_hold(p.hold_id);
            Ok(json!({ "released": true }))
        }
        (HandleInner::Permissions(pc), "record_audit") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { app_id: Uuid, app_name: String, scope: ContextPermissionScope, decision: String, detail: String }
            let p: P = parse_params(params)?;
            pc.record_audit(p.app_id, &p.app_name, p.scope, &p.decision, &p.detail);
            Ok(json!({ "recorded": true }))
        }

        // ---- AiProfileStore ----
        (HandleInner::AiProfile(store), "snapshot") => val(store.snapshot()),
        (HandleInner::AiProfile(store), "add_manual_entry") => {
            #[derive(Deserialize)]
            struct P { category: AiProfileCategory, text: String }
            let p: P = parse_params(params)?;
            val(store
                .add_manual_entry(p.category, p.text)
                .map_err(|e| FfiError::failed("ai_profile_error", e))?)
        }
        (HandleInner::AiProfile(store), "stage_candidate") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { category: AiProfileCategory, text: String, source_label: String }
            let p: P = parse_params(params)?;
            val(store
                .stage_candidate(p.category, p.text, &p.source_label)
                .map_err(|e| FfiError::failed("ai_profile_error", e))?)
        }
        (HandleInner::AiProfile(store), "approve_entry") => {
            #[derive(Deserialize)]
            struct P { id: Uuid }
            let p: P = parse_params(params)?;
            val(store.approve_entry(p.id).map_err(|e| FfiError::failed("ai_profile_error", e))?)
        }
        (HandleInner::AiProfile(store), "update_entry") => {
            #[derive(Deserialize)]
            struct P { id: Uuid, category: AiProfileCategory, text: String }
            let p: P = parse_params(params)?;
            val(store
                .update_entry(p.id, p.category, p.text)
                .map_err(|e| FfiError::failed("ai_profile_error", e))?)
        }
        (HandleInner::AiProfile(store), "delete_entry") => {
            #[derive(Deserialize)]
            struct P { id: Uuid }
            let p: P = parse_params(params)?;
            store.delete_entry(p.id).map_err(|e| FfiError::failed("ai_profile_error", e))?;
            Ok(json!({ "deleted": true }))
        }
        (HandleInner::AiProfile(store), "set_category_enabled") => {
            #[derive(Deserialize)]
            struct P { category: AiProfileCategory, enabled: bool }
            let p: P = parse_params(params)?;
            store
                .set_category_enabled(p.category, p.enabled)
                .map_err(|e| FfiError::failed("ai_profile_error", e))?;
            Ok(json!({ "updated": true }))
        }
        (HandleInner::AiProfile(store), "local_prompt_block") => {
            Ok(json!({ "block": store.local_prompt_block() }))
        }
        (HandleInner::AiProfile(store), "export_markdown") => {
            Ok(json!({ "markdown": store.export_markdown() }))
        }
        (HandleInner::AiProfile(store), "export_json") => {
            let j = store.export_json().map_err(|e| FfiError::failed("ai_profile_error", e))?;
            Ok(json!({ "json": j }))
        }
        (HandleInner::AiProfile(store), "import_external_bytes") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { bytes_base64: String, source_label: String }
            let p: P = parse_params(params)?;
            val(store
                .import_external_bytes(&b64_decode(&p.bytes_base64)?, &p.source_label)
                .map_err(|e| FfiError::failed("ai_profile_error", e))?)
        }

        // ---- PrivateInboxStore ----
        (HandleInner::PrivateInbox(store), "list") => val(store.list()),
        (HandleInner::PrivateInbox(store), "get") => {
            #[derive(Deserialize)]
            struct P { id: Uuid }
            let p: P = parse_params(params)?;
            val(store.get(p.id))
        }
        (HandleInner::PrivateInbox(store), "add_item") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                title: Option<String>,
                content: String,
                source: PrivateInboxSource,
                source_label: Option<String>,
            }
            let p: P = parse_params(params)?;
            val(store
                .add_item(p.title, p.content, p.source, p.source_label)
                .map_err(|e| FfiError::failed("inbox_error", e))?)
        }
        (HandleInner::PrivateInbox(store), "set_status") => {
            #[derive(Deserialize)]
            struct P { id: Uuid, status: PrivateInboxStatus }
            let p: P = parse_params(params)?;
            val(store.set_status(p.id, p.status).map_err(|e| FfiError::failed("inbox_error", e))?)
        }
        (HandleInner::PrivateInbox(store), "record_promotion") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { id: Uuid, promoted_path: String }
            let p: P = parse_params(params)?;
            val(store
                .record_promotion(p.id, &p.promoted_path)
                .map_err(|e| FfiError::failed("inbox_error", e))?)
        }
        (HandleInner::PrivateInbox(store), "delete") => {
            #[derive(Deserialize)]
            struct P { id: Uuid }
            let p: P = parse_params(params)?;
            store.delete(p.id).map_err(|e| FfiError::failed("inbox_error", e))?;
            Ok(json!({ "deleted": true }))
        }

        // ---- KnowledgeHistoryStore ----
        (HandleInner::KnowledgeHistory(store), "list") => val(store.list()),
        (HandleInner::KnowledgeHistory(store), "get") => {
            #[derive(Deserialize)]
            struct P { id: Uuid }
            let p: P = parse_params(params)?;
            val(store.get(p.id).map_err(|e| FfiError::failed("history_error", e))?)
        }
        (HandleInner::KnowledgeHistory(store), "capture") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { kind: KnowledgeSnapshotKind, label: String, payload_utf8: String }
            let p: P = parse_params(params)?;
            val(store
                .capture(p.kind, p.label, &p.payload_utf8)
                .map_err(|e| FfiError::failed("history_error", e))?)
        }

        // ---- Bridge & Arc Journals ----
        (HandleInner::BridgeJournal(j), "status") => Ok(json!({
            "isCorrupted": j.is_corrupted(),
            "corruptionError": j.corruption_error(),
            "records": j.records(),
        })),
        (HandleInner::BridgeJournal(j), "record") => {
            #[derive(Deserialize)]
            struct P { entry: BridgeTransferRecord }
            let p: P = parse_params(params)?;
            j.record(p.entry).map_err(|e| FfiError::failed("journal_error", e))?;
            Ok(json!({ "recorded": true }))
        }
        (HandleInner::BridgeJournal(j), "update_status") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                request_id: String,
                status: String,
                origin_tx_hash: Option<String>,
                destination_tx_hash: Option<String>,
            }
            let p: P = parse_params(params)?;
            val(j
                .update_status(&p.request_id, &p.status, p.origin_tx_hash, p.destination_tx_hash)
                .map_err(|e| FfiError::failed("journal_error", e))?)
        }
        (HandleInner::ArcJournal(j), "status") => Ok(json!({
            "isCorrupted": j.is_corrupted(),
            "corruptionError": j.corruption_error(),
            "snapshot": j.snapshot(),
        })),
        (HandleInner::ArcJournal(j), "record_cctp_burn") => {
            #[derive(Deserialize)]
            struct P { entry: PendingCctpBurn }
            let p: P = parse_params(params)?;
            j.record_cctp_burn(p.entry).map_err(|e| FfiError::failed("journal_error", e))?;
            Ok(json!({ "recorded": true }))
        }
        (HandleInner::ArcJournal(j), "remove_cctp_burn") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { burn_tx_hash: String }
            let p: P = parse_params(params)?;
            j.remove_cctp_burn(&p.burn_tx_hash)
                .map_err(|e| FfiError::failed("journal_error", e))?;
            Ok(json!({ "removed": true }))
        }
        (HandleInner::ArcJournal(j), "record_gateway_transfer") => {
            #[derive(Deserialize)]
            struct P { entry: GatewayTransferRecord }
            let p: P = parse_params(params)?;
            j.record_gateway_transfer(p.entry).map_err(|e| FfiError::failed("journal_error", e))?;
            Ok(json!({ "recorded": true }))
        }

        // ---- MCPFirewallEngine ----
        (HandleInner::McpFirewall(eng), "inspect_client_message") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { line_base64: String }
            let p: P = parse_params(params)?;
            Ok(encode_mcp_decision(eng.inspect_client_message(&b64_decode(&p.line_base64)?)))
        }
        (HandleInner::McpFirewall(eng), "inspect_server_message") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { line_base64: String }
            let p: P = parse_params(params)?;
            Ok(encode_mcp_decision(eng.inspect_server_message(&b64_decode(&p.line_base64)?)))
        }

        // ---- MemoryGovernor ----
        (HandleInner::MemoryGovernor(gov), "set_heavy_idle_timeout") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { timeout_secs: Option<u64> }
            let p: P = parse_params(params)?;
            gov.set_heavy_idle_timeout(p.timeout_secs.map(Duration::from_secs));
            Ok(json!({ "updated": true }))
        }
        (HandleInner::MemoryGovernor(gov), "acquire_heavy") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { kind: HeavyModelKind, model_id: String, estimated_bytes: u64 }
            let p: P = parse_params(params)?;
            val(gov.acquire_heavy(p.kind, p.model_id, p.estimated_bytes, Instant::now()))
        }
        (HandleInner::MemoryGovernor(gov), "release_heavy") => {
            #[derive(Deserialize)]
            struct P { kind: HeavyModelKind }
            let p: P = parse_params(params)?;
            gov.release_heavy(p.kind, Instant::now());
            Ok(json!({ "released": true }))
        }
        (HandleInner::MemoryGovernor(gov), "clear_heavy") => {
            #[derive(Deserialize)]
            struct P { kind: Option<HeavyModelKind> }
            let p: P = parse_params(params)?;
            gov.clear_heavy(p.kind);
            Ok(json!({ "cleared": true }))
        }
        (HandleInner::MemoryGovernor(gov), "acquire_auxiliary") => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { kind: AuxiliaryRuntimeKind, estimated_bytes: u64 }
            let p: P = parse_params(params)?;
            gov.acquire_auxiliary(p.kind, p.estimated_bytes, Instant::now());
            Ok(json!({ "acquired": true }))
        }
        (HandleInner::MemoryGovernor(gov), "release_auxiliary") => {
            #[derive(Deserialize)]
            struct P { kind: AuxiliaryRuntimeKind }
            let p: P = parse_params(params)?;
            Ok(json!({ "evictImmediately": gov.release_auxiliary(p.kind, Instant::now()) }))
        }
        (HandleInner::MemoryGovernor(gov), "sweep_idle") => {
            let (heavy, aux) = gov.sweep_idle(Instant::now());
            Ok(json!({ "evictHeavy": heavy, "evictAuxiliaries": aux }))
        }
        (HandleInner::MemoryGovernor(gov), "handle_memory_pressure") => {
            #[derive(Deserialize)]
            struct P { level: MemoryPressureLevel }
            let p: P = parse_params(params)?;
            let (heavy, aux) = gov.handle_memory_pressure(p.level);
            Ok(json!({ "evictHeavy": heavy, "evictAuxiliaries": aux }))
        }
        (HandleInner::MemoryGovernor(gov), "snapshot") => val(gov.snapshot()),

        _ => Err(FfiError::new("unknown_handle_op", format!("unsupported op '{op}' for handle {handle}"))),
    }
}

fn encode_mcp_decision(decision: MCPFirewallDecision) -> Value {
    match decision {
        MCPFirewallDecision::Forward { payload, audit } => json!({
            "kind": "forward",
            "payloadBase64": b64_encode(&payload),
            "audit": audit,
        }),
        MCPFirewallDecision::BlockWithResponse { response, audit } => json!({
            "kind": "blockWithResponse",
            "responseBase64": b64_encode(&response),
            "audit": audit,
        }),
        MCPFirewallDecision::Drop { audit } => json!({
            "kind": "drop",
            "audit": audit,
        }),
    }
}
