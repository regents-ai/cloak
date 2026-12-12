//! Stateless domain dispatchers for `cloak_ffi_invoke`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::ai_profile::AiProfileData;
use cloak_core::attachments::{extract_docx_text, extract_odt_text, extract_rtf_text, inspect_image_attachment};
use cloak_core::bridge::{BridgeAsset, ChainBalanceInputs, ChainBalanceSummary, CrossRailBridgePolicy, RelayBridgeQuote, is_valid_relay_request_id};
use cloak_core::cloud_usage::{ActivityRangeFilter, CloudActivityEvent, CloudSpendAnalytics, VeniceAccountStatus, build_cloud_spend_analytics, compute_tray_credit_glance, csv_formula_safe, estimate_approx_tokens, estimate_cloud_cost, format_cloud_activity_csv, format_cloud_activity_json};
use cloak_core::diagnostics::{redact_and_truncate_line, redact_diagnostic_text};
use cloak_core::encrypted_kv_cache::{DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, KvCacheKeyMode};
use cloak_core::firewall::{FirewallLevel, FirewallPreset, FirewallSettingsSnapshot};
use cloak_core::firewall_demo::run_secret_firewall_demo;
use cloak_core::gguf::parse_gguf_header_path;
use cloak_core::gguf_scan::check_gguf_model;
use cloak_core::job_record::{self, JobRecord};
use cloak_core::library_archive::{IntelligenceBundle, open_archive_bytes, seal_intelligence_archive};
use cloak_core::local_models_studio::{ConnectedAppModelSpec, ExecutionProfile, HfInspectConfig, ModelArtifact, PinnedArtifactStore, SmokeCheckRequest, inspect_hf_gguf_repo, inspect_hf_mlx_repo, inspect_local_gguf_file, inspect_local_mlx_dir, is_apple_silicon_host, run_loopback_smoke_check, search_hf_gguf_repos, search_hf_mlx_repos};
use cloak_core::local_models_workflows::{CompareProfilesRequest, ContextInspectorInput, EscalationBuildRequest, ExtendedEvalRequest, OfflineReadinessInput, OwnedDeviceScope, StagedWorkspaceSession, apply_staged_diff, build_context_inspector_snapshot, build_owned_device_scope_from_regents_account, build_staged_diff_manifest, check_offline_readiness, compare_two_profiles, create_staged_workspace, detect_platform_isolation_posture, export_model_recipe_bundle, export_pinned_models_for_mobile_companion, import_model_recipe_bundle, narrow_owned_device_scope, prepare_cloud_escalation_bundle, run_extended_evaluation};
use cloak_core::regents_account::RegentsAccountSummary;
use cloak_core::mcp_firewall::{MCPFirewallEngine, MCPFirewallPolicy};
use cloak_core::models::{DEFAULT_HUGGINGFACE_BASE_URL, ModelDownloadProgress, ModelFileSpec, OFFLINE_DATASETS_JSON, PARALLEL_DOWNLOAD_THRESHOLD_BYTES, RewordingTier, TESTED_LOCAL_MODELS_JSON, check_model_updates, default_models_dir, default_user_overrides_path, delete_model_preserving_shared_sidecars, detect_gpu_backend, detect_system_memory_gib, find_curated_model, is_safe_model_id, load_curated_catalog, load_user_model_overrides, local_weight_search_roots, pinned_gguf_fingerprints, recommended_for_hardware, reuse_cached_model_file, rewording_model_for_tier, scan_all_installed_models, scan_installed_models};
use cloak_core::neural_pii::{NeuralPiiManager, NeuralSpanDetector};
use cloak_core::opengradient::{OpenGradientError, OpenGradientSettlementMode, service::OpenGradientService};
use cloak_core::orbio::{
    OrbioInfraCallRequest, OrbioPrivateTextRequest, OrbioServingProvider, OrbioToolCallRequest,
    policy::validate_incognito_openai_compat_request, service::OrbioService,
};
use cloak_core::prime::{PRIME_LOCAL_SPEND_CAP_DISCLAIMER, parse_prime_models};
use cloak_core::privacy_guardrails::{GuardrailInput, PoolBucketCount, evaluate_privacy_guardrails, plan_offline_privacy_schedule};
use cloak_core::privacy_shield::{PrivacyShield, PrivacyShieldPolicy};
use cloak_core::provider_catalog::{CatalogStore, SignedCatalog};
use cloak_core::provider_registry::{ProviderRegistry, RuntimePrivacyContext};
use cloak_core::task_grant::{GrantEvaluationRequest, ShieldedAuthorityScope, ShieldedGrantLedger, TaskGrant};
use cloak_core::private_inbox::{is_refused_secret_file, safe_library_slug};
use cloak_core::rag::{LocalFolderRagIndex, MarkdownNoteMetadata, RagHit, extract_safe_query_terms, is_allowed_rag_file};
use cloak_core::regents_account::{assert_profile_allows_regents_account, canonical_link_poll_message, compute_pkce_s256_challenge, generate_pkce_pair, verify_link_poll_signature};
use cloak_core::scrub_engine::ScrubEngine;
use cloak_core::security_profile::{DoorRoute, SecurityProfile, evaluate_network_policy_verdict};
use cloak_core::spend_guard::{CloudSpendSummary, SpendPolicy, SpendReceipt, export_spend_receipts_csv, export_spend_receipts_json, format_diem, format_micro_usd, parse_usd_to_micro, summarize_spend_receipts};
use cloak_core::state::{DEFAULT_DOOR_PORT, SmartPrivatePreset};
use cloak_core::storage::default_data_dir;
use cloak_core::surplus::{SurplusChatPolicy, SurplusEip3009Transfer, SurplusPaymentResponse, SurplusPaymentScheme, SurplusPermit2Transfer, SurplusProviderCatalog, SurplusRouteObjective, SurplusTurnReceipt, SurplusX402Terms, build_surplus_chat_headers, build_surplus_model_id, eip3009_signing_digest, encode_exact_payment_signature_header, encode_permit2_payment_signature_header, filter_surplus_request_headers, is_allowed_surplus_url, permit2_signing_digest, recover_eth_signer, sign_eip3009_exact, sign_permit2_upto, surplus_chat_completions_path, validate_permit2_approval_cap};
use cloak_core::taskmarket::{CallerAuth, DeviceGrantPatch, EvmSecp256k1Signer, HIGHLIGHTED_TASK_LINKS, PrepareOpRequest, RecordOutcomeRequest, RichTaskDetail, TaskCheckSpec, TaskFilter, TaskmarketConfigPatch, TaskmarketController, fetch_wallet_balance_with_unix, parse_rich_task_detail, parse_rich_task_list, taskmarket_agent_config_snippet, taskmarket_mcp_tool_definitions};
use cloak_core::trust_bundle::{AttestationSummary, BuildPosture, ReceiptBundle, ReceiptEntry, formal_verification_catalog, sha256_file_hex, sha256_hex, verify_receipt_bundle_bytes, verify_receipt_bundle_file};
use cloak_core::vault::{VaultEntry, WalletRecoveryVault, derive_evm_address_from_key, is_valid_evm_address};
use cloak_core::{AgentAutoWirer, DetectedCodingTool, LocalToolDetector, PrimeModelProfile, TargetShell};
use cloak_door::anthropic::AnthropicBridge;
use cloak_door::decisions::{DecisionEngine, DecisionRequest};
use cloak_door::failover::{ProviderHealth, classify_routing_outcome, select_auto_routes};
use cloak_door::local_server::{ExecutionRequirements, TargetEvidence, discover_loopback_servers, evaluate_target_candidates, is_loopback_url};
use cloak_door::responses::ResponsesBridge;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{FfiError, FfiResult, b64_decode, b64_encode, parse_params, parse_timestamp};

fn ffi_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("cloak-ffi tokio runtime"))
}
const MAX_FINISHED_DOWNLOAD_TASKS: usize = 32;
const MAX_OPENROUTER_PKCE_SESSIONS: usize = 32;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadTaskSnapshot {
    task_id: String, model_id: String, status: String, progress: Option<ModelDownloadProgress>,
    error: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] receipt: Option<cloak_core::VerifiedInstallReceipt>,
}
struct DownloadTaskEntry { cancel: Arc<AtomicBool>, finished_seq: AtomicU64, snapshot: Mutex<DownloadTaskSnapshot> }
#[derive(Debug, Clone)]
struct ActiveModelPolicyState { security_profile: SecurityProfile, offline_session_enforced: bool, policy_epoch: u64, synced: bool }
fn active_model_policy() -> &'static Mutex<ActiveModelPolicyState> {
    static P: OnceLock<Mutex<ActiveModelPolicyState>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(ActiveModelPolicyState { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: false, policy_epoch: 0, synced: false }))
}
fn download_tasks() -> &'static Mutex<HashMap<String, Arc<DownloadTaskEntry>>> {
    static T: OnceLock<Mutex<HashMap<String, Arc<DownloadTaskEntry>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}
fn next_download_finish_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}
fn prune_finished_download_tasks(map: &mut HashMap<String, Arc<DownloadTaskEntry>>) {
    let mut finished: Vec<(u64, String)> = map.iter()
        .filter_map(|(k, v)| {
            let seq = v.finished_seq.load(Ordering::Acquire);
            (seq > 0).then(|| (seq, k.clone()))
        })
        .collect();
    if finished.len() <= MAX_FINISHED_DOWNLOAD_TASKS { return; }
    finished.sort_by_key(|(seq, _)| *seq);
    let drop_count = finished.len() - MAX_FINISHED_DOWNLOAD_TASKS;
    for (_, k) in finished.into_iter().take(drop_count) {
        map.remove(&k);
    }
}
fn shared_provider_health() -> &'static Mutex<ProviderHealth> {
    static H: OnceLock<Mutex<ProviderHealth>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(ProviderHealth::default()))
}
fn openrouter_pkce_sessions() -> &'static Mutex<HashMap<String, cloak_door::OpenRouterPkceSession>> {
    static S: OnceLock<Mutex<HashMap<String, cloak_door::OpenRouterPkceSession>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}
fn neural_pii_cache() -> &'static Mutex<HashMap<PathBuf, Arc<NeuralPiiManager>>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Arc<NeuralPiiManager>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn get_or_open_kv_cache(dir: PathBuf, max_bytes: Option<u64>) -> Result<Arc<EncryptedKvCache>, FfiError> {
    static REG: OnceLock<Mutex<HashMap<PathBuf, Arc<EncryptedKvCache>>>> = OnceLock::new();
    let mut g = REG.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.get(&dir) { return Ok(Arc::clone(c)); }
    let cache = Arc::new(EncryptedKvCache::open(&dir, max_bytes.unwrap_or(DEFAULT_KV_CACHE_MAX_BYTES), KvCacheKeyMode::Ephemeral).map_err(|e| FfiError::failed("kv_cache_error", e))?);
    g.insert(dir, Arc::clone(&cache));
    Ok(cache)
}
fn get_or_open_orbio(data_dir: Option<PathBuf>) -> Arc<OrbioService> {
    OrbioService::shared(data_dir.unwrap_or_else(default_data_dir))
}

fn get_or_open_orbio_with_tor(data_dir: Option<PathBuf>, tor_socks_proxy: Option<String>) -> Arc<OrbioService> {
    let svc = get_or_open_orbio(data_dir);
    svc.set_tor_socks_proxy(tor_socks_proxy);
    svc
}

fn get_or_open_orbio_spend_ledger(dir: &std::path::Path) -> Arc<Mutex<cloak_core::SpendLedger>> {
    crate::handles::shared_spend_ledger(dir.join("wallet").join("spend-receipts.json"), 10_000)
}
fn orbio_err(e: cloak_core::OrbioError) -> FfiError { FfiError::new(e.code(), e.to_string()) }
fn opengradient_cli_auth_task() -> &'static Mutex<Option<tokio::task::JoinHandle<()>>> {
    static T: OnceLock<Mutex<Option<tokio::task::JoinHandle<()>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(None))
}
fn allowed_opengradient_origin(origin: &str) -> bool {
    matches!(
        origin.trim().trim_end_matches('/').to_ascii_lowercase().as_str(),
        "https://chat.opengradient.ai"
            | "https://app.opengradient.ai"
            | "https://hub.opengradient.ai"
            | "https://opengradient.ai"
            | "https://chat.memchat.io"
            | "https://memchat.io"
    )
}
async fn accept_opengradient_cli_auth(listener: tokio::net::TcpListener, svc: Arc<OpenGradientService>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for _ in 0..8 {
        let Ok((mut stream, _)) = listener.accept().await else { return };
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 4096];
        let mut expected_len: Option<usize> = None;
        while buf.len() < 32_768 {
            let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await else { break };
            if n == 0 { break; }
            buf.extend_from_slice(&chunk[..n]);
            if expected_len.is_none()
                && let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let headers = String::from_utf8_lossy(&buf[..idx]);
                if headers.starts_with("OPTIONS ") {
                    expected_len = Some(idx + 4);
                } else {
                    let cl = headers.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                    }).unwrap_or(0);
                    expected_len = Some(idx + 4 + cl);
                }
            }
            if expected_len.is_some_and(|want| buf.len() >= want) { break; }
        }
        if buf.is_empty() { continue; }
        let req = String::from_utf8_lossy(&buf);
        let Some(idx) = req.find("\r\n\r\n") else { continue };
        let head = &req[..idx];
        let req_line = head.lines().next().unwrap_or("");
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("").split('?').next().unwrap_or("");
        let origin = head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("origin").then(|| v.trim())
        });
        let sec_fetch_site = head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("sec-fetch-site").then(|| v.trim())
        });
        let cors_header = match origin {
            Some(o) if allowed_opengradient_origin(o) => format!("Access-Control-Allow-Origin: {o}\r\nVary: Origin\r\n"),
            Some(_) => {
                let deny = "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: 26\r\n\r\n{\"error\":\"invalid_origin\"}";
                let _ = stream.write_all(deny.as_bytes()).await;
                continue;
            }
            None if sec_fetch_site.is_some_and(|s| s.eq_ignore_ascii_case("cross-site")) => {
                let deny = "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: 26\r\n\r\n{\"error\":\"invalid_origin\"}";
                let _ = stream.write_all(deny.as_bytes()).await;
                continue;
            }
            None => String::new(),
        };
        if path != "/callback" {
            let nf = format!("HTTP/1.1 404 Not Found\r\n{cors_header}Content-Length: 0\r\n\r\n");
            let _ = stream.write_all(nf.as_bytes()).await;
            continue;
        }
        if method == "OPTIONS" {
            let resp = format!("HTTP/1.1 204 No Content\r\n{cors_header}Access-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\n\r\n");
            let _ = stream.write_all(resp.as_bytes()).await;
            continue;
        }
        if method == "POST" {
            let body = &req[idx + 4..];
            if let Ok(bundle) = serde_json::from_str::<Value>(body.trim()) && svc.ingest_cli_auth_bundle(&bundle).is_ok() {
                let ok = format!("HTTP/1.1 200 OK\r\n{cors_header}Content-Type: application/json\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}");
                let _ = stream.write_all(ok.as_bytes()).await;
                return;
            }
        }
        let bad = format!("HTTP/1.1 400 Bad Request\r\n{cors_header}Content-Length: 12\r\n\r\n{{\"ok\":false}}");
        let _ = stream.write_all(bad.as_bytes()).await;
    }
}
fn val<T: Serialize>(v: T) -> FfiResult { serde_json::to_value(v).map_err(|e| FfiError::failed("serialize", e)) }
fn default_true() -> bool { true }

pub fn dispatch(op: &str, params: Value) -> FfiResult {
    match op.split_once('.').map(|(ns, _)| ns).unwrap_or("") {
        "privacy_shield" | "firewall" | "security_profile" | "scrub_engine" => dispatch_security(op, params),
        "vault" | "spend" | "bridge" | "surplus" | "trust_bundle" | "job_record" | "cloud_usage" => dispatch_funds_and_cloud(op, params),
        "agents" | "mcp_firewall" | "anthropic" | "responses" | "diagnostics" => dispatch_agents_and_bridges(op, params),
        "local_ai" => dispatch_local_ai(op, params),
        "models" | "gguf" => dispatch_models(op, params),
        "attachments" | "rag" | "library_archive" | "private_inbox" | "regents_account" => dispatch_workspace_and_account(op, params),
        "local_server" | "failover" | "neural_pii" | "decisions" | "kv_cache" | "ai_profile" => dispatch_runtime(op, params),
        "providers" | "prime" | "catalog" | "openrouter" | "grants" => dispatch_providers(op, params),
        "opengradient" => dispatch_opengradient(op, params),
        "taskmarket" => dispatch_taskmarket(op, params),
        "orbio" => dispatch_orbio(op, params),
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_security(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Privacy Shield ----
        "privacy_shield.strip_invisible" => Ok(json!({ "text": PrivacyShield::strip_invisible_smuggling_chars(&ffi_params!(params; text: String).text) })),
        "privacy_shield.detect_secrets" => val(PrivacyShield::detect_secrets(&ffi_params!(params; text: String).text)),
        "privacy_shield.scrub_secrets" => { let (t, c) = PrivacyShield::scrub_secrets(&ffi_params!(params; text: String).text); Ok(json!({ "text": t, "count": c })) }
        "privacy_shield.scan_request_json" => val(PrivacyShield::scan_request_json_for_secrets(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?)),
        "privacy_shield.secret_blocked_message" => Ok(json!({ "message": PrivacyShield::secret_blocked_message(&ffi_params!(params; kinds: Vec<String>).kinds) })),
        "privacy_shield.scrub_request_json" => match PrivacyShield::scrub_secrets_in_request_json(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?) {
            Some((out, count)) => Ok(json!({ "bodyBase64": b64_encode(&out), "count": count })),
            None => Ok(Value::Null),
        },
        "privacy_shield.parse_private_terms" => val(PrivacyShieldPolicy::parse_private_terms(&ffi_params!(params; raw: String).raw)),
        "privacy_shield.run_demo" => val(run_secret_firewall_demo()),
        "privacy.evaluate_guardrails" => val(evaluate_privacy_guardrails(&parse_params::<GuardrailInput>(params)?)),
        "privacy.plan_schedule" => {
            let p = ffi_params!(params; total: f64, token_symbol: String, #[serde(default)] live_buckets: Vec<PoolBucketCount>, #[serde(default)] seed_unix: Option<i64>);
            val(plan_offline_privacy_schedule(p.total, &p.token_symbol, &p.live_buckets, p.seed_unix.unwrap_or_else(|| Utc::now().timestamp())))
        }
        "task_grant.shielded_upsert_scope" => {
            let p = ffi_params!(params; #[serde(default)] data_dir: Option<PathBuf>, scope: ShieldedAuthorityScope);
            let path = p.data_dir.unwrap_or_else(default_data_dir).join("wallet").join("shielded-grants.json");
            let scopes = ShieldedGrantLedger::with_locked(path, |l| l.upsert_scope(p.scope).map(|_| l.scopes().to_vec())).map_err(FfiError::invalid)?.map_err(FfiError::invalid)?;
            val(scopes)
        }
        "task_grant.shielded_list" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            let path = p.data_dir.unwrap_or_else(default_data_dir).join("wallet").join("shielded-grants.json");
            ShieldedGrantLedger::with_locked(path, |l| json!({ "scopes": l.scopes(), "reservations": l.reservations(), "corrupt": l.is_corrupt() })).map_err(FfiError::invalid)
        }
        "task_grant.shielded_approve" => {
            let p = ffi_params!(params; #[serde(default)] data_dir: Option<PathBuf>, reservation_id: Uuid, expected_plan_sha256: String);
            let path = p.data_dir.unwrap_or_else(default_data_dir).join("wallet").join("shielded-grants.json");
            let r = ShieldedGrantLedger::with_locked(path, |l| l.approve_pending(p.reservation_id, &p.expected_plan_sha256, Utc::now())).map_err(FfiError::invalid)?.map_err(|d| FfiError::invalid(format!("{d:?}")))?;
            val(r)
        }
        "task_grant.shielded_settle" => {
            let p = ffi_params!(params; #[serde(default)] data_dir: Option<PathBuf>, reservation_id: Uuid, receipt_ref: String);
            let path = p.data_dir.unwrap_or_else(default_data_dir).join("wallet").join("shielded-grants.json");
            let r = ShieldedGrantLedger::with_locked(path, |l| l.settle_reservation(p.reservation_id, p.receipt_ref, Utc::now())).map_err(FfiError::invalid)?.map_err(FfiError::invalid)?;
            val(r)
        }
        "task_grant.shielded_release" => {
            let p = ffi_params!(params; #[serde(default)] data_dir: Option<PathBuf>, reservation_id: Uuid);
            let path = p.data_dir.unwrap_or_else(default_data_dir).join("wallet").join("shielded-grants.json");
            let r = ShieldedGrantLedger::with_locked(path, |l| l.release_reservation(p.reservation_id, Utc::now())).map_err(FfiError::invalid)?.map_err(FfiError::invalid)?;
            val(r)
        }

        // ---- Firewall & Security Profile ----
        "firewall.detect_level" => val(FirewallLevel::detect(&ffi_params!(params; snapshot: FirewallSettingsSnapshot).snapshot)),
        "firewall.apply_preset" => { let p = ffi_params!(params; preset: FirewallPreset, current: FirewallSettingsSnapshot); val(FirewallLevel::applying(p.preset, &p.current)) }
        "firewall.custom_highlights" => val(FirewallLevel::custom_highlights(&ffi_params!(params; snapshot: FirewallSettingsSnapshot).snapshot)),
        "security_profile.evaluate" => {
            let p = ffi_params!(params; profile: SecurityProfile, route: Option<DoorRoute>);
            Ok(json!({
                "allowsAnyCloud": p.profile.allows_any_cloud(), "allowsNear": p.profile.allows_near(),
                "allowsTokenInference": p.profile.allows_token_inference(), "allowsZkapi": p.profile.allows_zkapi(),
                "enforcesTorAndCover": p.profile.enforces_tor_and_cover(), "enforcesPromptRewriting": p.profile.enforces_prompt_rewriting(),
                "routeAllowed": p.route.map(|r| p.profile.allows_route(r)), "routeRefusal": p.route.and_then(|r| p.profile.route_refusal(r)),
            }))
        }
        "security_profile.evaluate_network_policy" => {
            let p = ffi_params!(params;
                profile: SecurityProfile,
                tor_state: String,
                tor_bps: u64,
                direct_bps: u64,
                has_external_socket: bool,
                has_direct_socket: bool,
                first_socket_label: Option<String>,
                first_direct_socket_label: Option<String>,
                #[serde(default)] provisioning_active: bool,
                #[serde(default)] offline_session_enforced: bool
            );
            let (verdict, msg) = evaluate_network_policy_verdict(
                p.profile, &p.tor_state, p.tor_bps, p.direct_bps, p.has_external_socket, p.has_direct_socket,
                p.first_socket_label.as_deref(), p.first_direct_socket_label.as_deref(),
                p.provisioning_active, p.offline_session_enforced,
            );
            Ok(json!({ "verdict": verdict, "isAnomaly": verdict.is_anomaly(), "anomalyMessage": msg }))
        }

        // ---- Scrub Engine ----
        "scrub_engine.scan_lines" => { let p = ffi_params!(params; text: String, filename: String); val(ScrubEngine::scan_lines(&p.text, &p.filename)) }
        "scrub_engine.scan_unified_diff" => val(ScrubEngine::scan_unified_diff(&ffi_params!(params; diff: String).diff)),
        "scrub_engine.scrub_text" => {
            let p = ffi_params!(params; text: String, mask_entities: bool, #[serde(default)] private_terms: Vec<String>);
            val(ScrubEngine::scrub_text(&p.text, p.mask_entities, &p.private_terms))
        }
        "scrub_engine.install_git_hook" => {
            let p = ffi_params!(params; repo_root: PathBuf, cloak_bin: Option<String>);
            val(ScrubEngine::install_git_pre_commit_hook(&p.repo_root, p.cloak_bin.as_deref().unwrap_or("cloak")).map_err(|e| FfiError::failed("scrub_error", e))?)
        }
        "scrub_engine.uninstall_git_hook" => Ok(json!({ "removed": ScrubEngine::uninstall_git_pre_commit_hook(&ffi_params!(params; repo_root: PathBuf).repo_root).map_err(|e| FfiError::failed("scrub_error", e))? })),
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_funds_and_cloud(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Vault ----
        "vault.seal" => {
            let mut p = ffi_params!(params; entries: Vec<VaultEntry>, passphrase: String, rounds: Option<u32>, exported_at: Option<String>);
            let pass = Zeroizing::new(std::mem::take(&mut p.passphrase));
            let res = WalletRecoveryVault::seal(&p.entries, &pass, p.rounds.unwrap_or(WalletRecoveryVault::DEFAULT_ROUNDS), parse_timestamp(p.exported_at.as_deref())?);
            for e in &mut p.entries { e.private_key_hex.zeroize(); }
            let bytes = Zeroizing::new(res.map_err(|e| FfiError::failed("vault_error", e))?);
            Ok(json!({ "vaultBase64": b64_encode(&bytes) }))
        }
        "vault.open" => {
            let p = ffi_params!(params; vault_base64: String, passphrase: String);
            let (pass, bytes) = (Zeroizing::new(p.passphrase), Zeroizing::new(b64_decode(&p.vault_base64)?));
            let mut payload = WalletRecoveryVault::open(&bytes, &pass).map_err(|e| FfiError::failed("vault_error", e))?;
            let out = val(&payload);
            for e in &mut payload.entries { e.private_key_hex.zeroize(); }
            out
        }
        "vault.is_valid_evm_address" => Ok(json!({ "valid": is_valid_evm_address(&ffi_params!(params; address: String).address) })),
        "vault.derive_evm_address" => {
            let key_hex = Zeroizing::new(ffi_params!(params; private_key_hex: String).private_key_hex);
            let raw = Zeroizing::new(hex::decode(key_hex.trim().trim_start_matches("0x")).map_err(|e| FfiError::invalid(format!("invalid hex: {e}")))?);
            let mut key: [u8; 32] = raw.as_slice().try_into().map_err(|_| FfiError::invalid("key must be 32 bytes"))?;
            let addr = derive_evm_address_from_key(&key).ok_or_else(|| FfiError::invalid("invalid secp256k1 private key"));
            key.zeroize();
            Ok(json!({ "address": addr? }))
        }

        // ---- Spend Guard Stateless ----
        "spend.format_micro_usd" => Ok(json!({ "formatted": format_micro_usd(ffi_params!(params; micro_usd: u64).micro_usd) })),
        "spend.parse_usd_to_micro" => Ok(json!({ "microUsd": parse_usd_to_micro(&ffi_params!(params; input: String).input) })),
        "spend.format_diem" => Ok(json!({ "formatted": format_diem(ffi_params!(params; micro_units: u64).micro_units) })),
        "spend.summarize_receipts" => {
            let p = ffi_params!(params; receipts: Vec<SpendReceipt>, timeframe: Option<String>, provider_filter: Option<String>, now: Option<String>);
            val(summarize_spend_receipts(&p.receipts, p.timeframe.as_deref().unwrap_or("30d"), p.provider_filter.as_deref().unwrap_or("all"), parse_timestamp(p.now.as_deref())?))
        }
        "spend.export_csv" => Ok(json!({ "csv": export_spend_receipts_csv(&ffi_params!(params; summary: CloudSpendSummary).summary) })),
        "spend.export_json" => {
            let b = export_spend_receipts_json(&ffi_params!(params; summary: CloudSpendSummary).summary).map_err(|e| FfiError::failed("serialize", e))?;
            Ok(json!({ "json": String::from_utf8_lossy(&b) }))
        }

        // ---- Cross-Rail Bridge ----
        "bridge.parse_atomic_amount" => { let p = ffi_params!(params; asset: BridgeAsset, input: String); Ok(json!({ "atomic": p.asset.parse_atomic_amount(&p.input) })) }
        "bridge.parse_stablecoin_micros" => { let p = ffi_params!(params; asset: BridgeAsset, input: String); Ok(json!({ "micros": p.asset.parse_stablecoin_micros(&p.input) })) }
        "bridge.valid_destinations" => val(ffi_params!(params; asset: BridgeAsset).asset.valid_destinations()),
        "bridge.validate_quote" => {
            let p = ffi_params!(params; profile: SecurityProfile, spend_policy: SpendPolicy, origin: BridgeAsset, destination: BridgeAsset, recipient: String, quote: RelayBridgeQuote);
            match CrossRailBridgePolicy::validate(p.profile, &p.spend_policy, p.origin, p.destination, &p.recipient, &p.quote) {
                Ok(()) => Ok(json!({ "valid": true })),
                Err(v) => Ok(json!({ "valid": false, "violation": v.to_string() })),
            }
        }
        "bridge.privacy_notice" => { let p = ffi_params!(params; origin: BridgeAsset, destination: BridgeAsset); Ok(json!({ "notice": CrossRailBridgePolicy::privacy_notice(p.origin, p.destination) })) }
        "bridge.circle_alternative_note" => { let p = ffi_params!(params; origin: BridgeAsset, destination: BridgeAsset); Ok(json!({ "note": CrossRailBridgePolicy::circle_alternative_note(p.origin, p.destination) })) }
        "bridge.is_valid_relay_request_id" => Ok(json!({ "valid": is_valid_relay_request_id(&ffi_params!(params; id: String).id) })),
        "bridge.chain_balance_summary" => val(ChainBalanceSummary::compute(&ffi_params!(params; inputs: ChainBalanceInputs).inputs)),
        "bridge.format_usd_2dp" => Ok(json!({ "formatted": ChainBalanceSummary::format_usd_2dp(ffi_params!(params; micro_usd: u64).micro_usd) })),
        "bridge.format_eth_gwei" => Ok(json!({ "formatted": ChainBalanceSummary::format_eth_gwei(ffi_params!(params; gwei: u64).gwei) })),

        // ---- Surplus x402 ----
        "surplus.validate_policy" => {
            let p = ffi_params!(params; policy: SurplusChatPolicy, profile: SecurityProfile, catalog: Option<SurplusProviderCatalog>);
            p.policy.validate(p.profile, p.catalog.as_ref()).map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "valid": true }))
        }
        "surplus.chat_completions_path" => {
            let p = ffi_params!(params; require_zdr: bool, min_discount_pct: Option<u8>);
            Ok(json!({ "path": surplus_chat_completions_path(p.require_zdr, p.min_discount_pct).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }
        "surplus.build_chat_headers" => {
            let p = ffi_params!(params; require_zdr: bool, route_objective: SurplusRouteObjective, min_discount_pct: Option<u8>, api_key: Option<String>, payment_signature: Option<String>);
            val(build_surplus_chat_headers(p.require_zdr, p.route_objective, p.min_discount_pct, p.api_key.as_deref(), p.payment_signature.as_deref()))
        }
        "surplus.build_model_id" => {
            let p = ffi_params!(params; model: String, require_zdr: bool, min_discount_pct: Option<u8>);
            Ok(json!({ "modelId": build_surplus_model_id(&p.model, p.require_zdr, p.min_discount_pct).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }
        "surplus.is_allowed_url" => match is_allowed_surplus_url(&ffi_params!(params; url: String).url) {
            Ok(u) => Ok(json!({ "allowed": true, "normalized": u.to_string() })),
            Err(e) => Ok(json!({ "allowed": false, "reason": e.to_string() })),
        },
        "surplus.filter_request_headers" => val(filter_surplus_request_headers(&ffi_params!(params; headers: BTreeMap<String, String>).headers)),
        "surplus.parse_challenge" => {
            let p = ffi_params!(params; headers: BTreeMap<String, String>, body_base64: Option<String>, prefer_upto: bool);
            let body = match p.body_base64.as_deref() { Some(b) => b64_decode(b)?, None => Vec::new() };
            val(SurplusX402Terms::parse_challenge(&p.headers, &body, p.prefer_upto).map_err(|e| FfiError::failed("surplus_error", e))?)
        }
        "surplus.enforce_budget" => {
            let p = ffi_params!(params; terms: SurplusX402Terms, max_turn_micro_usd: u64, spend_policy: Option<SpendPolicy>);
            p.terms.enforce_budget(p.max_turn_micro_usd, p.spend_policy.as_ref()).map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "allowed": true }))
        }
        "surplus.validate_permit2_approval_cap" => {
            let p = ffi_params!(params; amount_micro_usd: u64, #[serde(default)] payment_uncertain: bool);
            validate_permit2_approval_cap(p.amount_micro_usd, p.payment_uncertain).map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "valid": true }))
        }
        "surplus.eip3009_signing_digest" => {
            let p = ffi_params!(params; transfer: SurplusEip3009Transfer, token_name: String, token_version: String);
            let d = eip3009_signing_digest(&p.transfer, &p.token_name, &p.token_version).map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "digestHex": format!("0x{}", hex::encode(d)) }))
        }
        "surplus.permit2_signing_digest" => {
            let d = permit2_signing_digest(&ffi_params!(params; transfer: SurplusPermit2Transfer).transfer).map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "digestHex": format!("0x{}", hex::encode(d)) }))
        }
        "surplus.sign_eip3009_exact" => {
            let p = ffi_params!(params; private_key_hex: String, transfer: SurplusEip3009Transfer, token_name: String, token_version: String);
            let key = Zeroizing::new(p.private_key_hex);
            Ok(json!({ "signatureHex": sign_eip3009_exact(&key, &p.transfer, &p.token_name, &p.token_version).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }
        "surplus.sign_permit2_upto" => {
            let p = ffi_params!(params; private_key_hex: String, transfer: SurplusPermit2Transfer);
            let key = Zeroizing::new(p.private_key_hex);
            Ok(json!({ "signatureHex": sign_permit2_upto(&key, &p.transfer).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }
        "surplus.encode_exact_header" => {
            let p = ffi_params!(params; terms: SurplusX402Terms, transfer: SurplusEip3009Transfer, signature_hex: String);
            Ok(json!({ "header": encode_exact_payment_signature_header(&p.transfer, &p.signature_hex, &p.terms).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }
        "surplus.encode_permit2_header" => {
            let p = ffi_params!(params; terms: SurplusX402Terms, transfer: SurplusPermit2Transfer, signature_hex: String);
            Ok(json!({ "header": encode_permit2_payment_signature_header(&p.transfer, &p.signature_hex, &p.terms).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }
        "surplus.parse_payment_response" => val(SurplusPaymentResponse::parse_headers(&ffi_params!(params; headers: BTreeMap<String, String>).headers)),
        "surplus.receipt_from_headers" => {
            let p = ffi_params!(params; requested_model: Option<String>, headers: BTreeMap<String, String>, payment_scheme: Option<SurplusPaymentScheme>);
            val(SurplusTurnReceipt::from_headers(p.requested_model.as_deref(), &p.headers, p.payment_scheme))
        }
        "surplus.recover_eth_signer" => {
            let p = ffi_params!(params; digest_hex: String, signature_hex: String);
            let raw = hex::decode(p.digest_hex.trim().trim_start_matches("0x")).map_err(|e| FfiError::invalid(format!("invalid digest hex: {e}")))?;
            let digest: [u8; 32] = raw.try_into().map_err(|_| FfiError::invalid("digest must be 32 bytes"))?;
            Ok(json!({ "signer": recover_eth_signer(&digest, &p.signature_hex).map_err(|e| FfiError::failed("surplus_error", e))? }))
        }

        // ---- Trust Bundle ----
        "trust_bundle.build" => {
            let p = ffi_params!(params; entries: Vec<ReceiptEntry>, build: BuildPosture, tee_attestation: Option<AttestationSummary>, exported_at: Option<String>);
            let bundle = ReceiptBundle::build(p.entries, p.build, p.tee_attestation, parse_timestamp(p.exported_at.as_deref())?).map_err(|e| FfiError::failed("trust_bundle_error", e))?;
            let pretty = bundle.to_mac_pretty_json().map_err(|e| FfiError::failed("trust_bundle_error", e))?;
            Ok(json!({ "bundle": bundle, "prettyJson": String::from_utf8_lossy(&pretty) }))
        }
        "trust_bundle.verify_bytes" => val(verify_receipt_bundle_bytes(&b64_decode(&ffi_params!(params; bytes_base64: String).bytes_base64)?)),
        "trust_bundle.verify_file" => val(verify_receipt_bundle_file(&ffi_params!(params; path: PathBuf).path)),
        "trust_bundle.formal_catalog" => val(formal_verification_catalog()),
        "trust_bundle.sha256_hex" => Ok(json!({ "sha256": sha256_hex(&b64_decode(&ffi_params!(params; bytes_base64: String).bytes_base64)?) })),

        // ---- Job Records ----
        "job_record.seal" => {
            let p = ffi_params!(params; data_dir: PathBuf, record: JobRecord);
            val(job_record::seal(&p.data_dir, &p.record).map_err(|e| FfiError::failed(e.kind(), e))?)
        }
        "job_record.check" => {
            let p = ffi_params!(params; path: PathBuf, manifest_path: Option<PathBuf>);
            let check = job_record::check_file(&p.path, p.manifest_path.as_deref()).map_err(|e| FfiError::invalid(e.to_string()))?;
            Ok(json!({ "strength": check.word(), "keyId": check.key_id(), "sentence": check.sentence() }))
        }
        "job_record.key_id" => {
            let p = ffi_params!(params; data_dir: PathBuf);
            Ok(json!({ "keyId": job_record::record_key_id(&p.data_dir).map_err(|e| FfiError::failed(e.kind(), e))? }))
        }

        // ---- Cloud Usage & Analytics ----
        "cloud_usage.estimate_tokens" => Ok(json!({ "tokens": estimate_approx_tokens(&ffi_params!(params; messages: Vec<String>).messages) })),
        "cloud_usage.estimate_cost" => {
            let p = ffi_params!(params; route: DoorRoute, model: String, messages: Vec<String>, input_usd_per_mtok: Option<f64>, output_usd_per_mtok: Option<f64>, funding_source_label: String, available_capacity_note: Option<String>, #[serde(default)] is_capacity_warning: bool);
            val(estimate_cloud_cost(p.route, &p.model, &p.messages, p.input_usd_per_mtok, p.output_usd_per_mtok, p.funding_source_label, p.available_capacity_note, p.is_capacity_warning))
        }
        "cloud_usage.build_analytics" => {
            let p = ffi_params!(params; events: Vec<CloudActivityEvent>, range: ActivityRangeFilter, provider_filter: Option<String>, now: Option<String>);
            val(build_cloud_spend_analytics(&p.events, p.range, p.provider_filter.as_deref(), parse_timestamp(p.now.as_deref())?))
        }
        "cloud_usage.csv_formula_safe" => Ok(json!({ "safe": csv_formula_safe(&ffi_params!(params; raw: String).raw) })),
        "cloud_usage.format_activity_csv" => Ok(json!({ "csv": format_cloud_activity_csv(&ffi_params!(params; events: Vec<CloudActivityEvent>).events) })),
        "cloud_usage.format_activity_json" => Ok(json!({ "json": format_cloud_activity_json(&ffi_params!(params; analytics: CloudSpendAnalytics).analytics).map_err(|e| FfiError::failed("serialize", e))? })),
        "cloud_usage.compute_tray_credit_glance" => {
            let p = ffi_params!(params; deposit_expires_unix: Option<u64>, venice_account: Option<VeniceAccountStatus>, now_unix: u64);
            val(compute_tray_credit_glance(p.deposit_expires_unix, p.venice_account.as_ref(), p.now_unix))
        }
        "cloud_usage.parse_venice_rate_limits" => {
            let p = ffi_params!(params; body_base64: String, via_tor: bool);
            val(VeniceAccountStatus::parse_rate_limits_body(&b64_decode(&p.body_base64)?, p.via_tor))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_agents_and_bridges(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Coding Agents & MCP Stateless ----
        "agents.detect_installed" => {
            let p = ffi_params!(params; home: PathBuf, base_url: String, openai_base_url: String, search_dirs: Option<Vec<PathBuf>>, #[serde(default = "default_true")] check_app_bundles: bool);
            val(LocalToolDetector::detect_installed(&p.home, &p.base_url, &p.openai_base_url, p.search_dirs.as_deref(), p.check_app_bundles))
        }
        "agents.is_wired" => {
            let p = ffi_params!(params; tool_id: String, base_url: String, openai_base_url: String, home: PathBuf);
            Ok(json!({ "wired": AgentAutoWirer::is_wired(&p.tool_id, &p.base_url, &p.openai_base_url, &p.home) }))
        }
        "agents.wired_api_key" => { let p = ffi_params!(params; tool_id: String, home: PathBuf); Ok(json!({ "apiKey": AgentAutoWirer::wired_api_key(&p.tool_id, &p.home) })) }
        "agents.wire" => {
            let p = ffi_params!(params; tool: DetectedCodingTool, api_key: String, base_url: String, openai_base_url: String, home: PathBuf, backup_dir: Option<PathBuf>, shell: Option<TargetShell>, data_dir: Option<PathBuf>, model_spec: Option<ConnectedAppModelSpec>, prime_model: Option<PrimeModelProfile>);
            let resolved_spec = p.model_spec.or_else(|| {
                let store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir));
                store.data.active_artifact_id.as_deref().and_then(|id| store.export_connected_app_spec(id))
            });
            let res = AgentAutoWirer::wire_with_all_options(
                &p.tool, &p.base_url, &p.openai_base_url, &p.api_key, &p.home,
                p.backup_dir.as_deref(), p.shell.unwrap_or_else(TargetShell::current),
                resolved_spec.as_ref(), p.prime_model.as_ref(),
            );
            val(res.map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "agents.sync_prime_profile" => {
            let p = ffi_params!(params; openai_base_url: String, prime_model: PrimeModelProfile, home: PathBuf, backup_dir: Option<PathBuf>);
            Ok(json!({ "changed": AgentAutoWirer::sync_prime_agent_profile(&p.openai_base_url, &p.prime_model, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? }))
        }
        "agents.unwire" => {
            let p = ffi_params!(params; tool_id: String, home: PathBuf, backup_dir: Option<PathBuf>);
            Ok(json!({ "changed": AgentAutoWirer::unwire(&p.tool_id, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? }))
        }
        "agents.supports_native_context_mcp" => Ok(json!({ "supported": AgentAutoWirer::supports_native_context_mcp(&ffi_params!(params; tool_id: String).tool_id) })),
        "agents.is_context_mcp_wired" => {
            let p = ffi_params!(params; tool_id: String, context_mcp_url: String, home: PathBuf);
            Ok(json!({ "wired": AgentAutoWirer::is_context_mcp_wired(&p.tool_id, &p.context_mcp_url, &p.home) }))
        }
        "agents.wire_context_mcp" => {
            let p = ffi_params!(params; tool_id: String, tool_name: String, context_mcp_url: String, api_key: String, home: PathBuf, backup_dir: Option<PathBuf>);
            let key = Zeroizing::new(p.api_key);
            val(AgentAutoWirer::wire_context_mcp(&p.tool_id, &p.tool_name, &p.context_mcp_url, &key, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "agents.unwire_context_mcp" => {
            let p = ffi_params!(params; tool_id: String, home: PathBuf, backup_dir: Option<PathBuf>);
            Ok(json!({ "changed": AgentAutoWirer::unwire_context_mcp(&p.tool_id, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? }))
        }
        "agents.hermes_status" => { let p = ffi_params!(params; home: PathBuf, openai_base_url: String, context_mcp_url: String, search_dirs: Option<Vec<PathBuf>>, #[serde(default = "default_true")] check_app_bundles: bool); val(cloak_core::detect_hermes_installation(&p.home, &p.openai_base_url, &p.context_mcp_url, p.search_dirs.as_deref(), p.check_app_bundles)) }
        "agents.wire_hermes" => {
            let p = ffi_params!(params; options: Option<cloak_core::HermesWireOptions>, api_key: String, base_url: String, openai_base_url: String, context_mcp_url: String, home: PathBuf, backup_dir: Option<PathBuf>, shell: Option<TargetShell>, data_dir: Option<PathBuf>, model_spec: Option<ConnectedAppModelSpec>);
            let key = Zeroizing::new(p.api_key);
            let resolved_spec = p.model_spec.or_else(|| { let store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)); store.data.active_artifact_id.as_deref().and_then(|id| store.export_connected_app_spec(id)) });
            val(cloak_core::wire_hermes(&p.options.unwrap_or_default(), &p.base_url, &p.openai_base_url, &p.context_mcp_url, &key, &p.home, p.backup_dir.as_deref(), p.shell.unwrap_or_else(TargetShell::current), resolved_spec.as_ref()).map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "agents.unwire_hermes" => { let p = ffi_params!(params; profile_name: Option<String>, home: PathBuf, backup_dir: Option<PathBuf>); Ok(json!({ "changed": cloak_core::unwire_hermes(p.profile_name.as_deref(), &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? })) }
        "agents.audit_hermes_cloud_migration" => { let p = ffi_params!(params; profile_name: Option<String>, home: PathBuf); val(cloak_core::audit_hermes_profile_for_cloud(p.profile_name.as_deref(), &p.home)) }
        "agents.export_hermes_cloud_bundle" => { let p = ffi_params!(params; profile_name: Option<String>, home: PathBuf, output_dir: PathBuf, #[serde(default = "default_true")] mask_pii: bool, #[serde(default)] private_words: Vec<String>); val(cloak_core::export_hermes_cloud_migration_bundle(p.profile_name.as_deref(), &p.home, &p.output_dir, p.mask_pii, &p.private_words).map_err(|e| FfiError::failed("agent_error", e))?) }
        "agents.hermes_remote_mcp_status" | "agents.remote_mcp_status" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); val(cloak_core::remote_mcp_status(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile, p.offline_session_enforced)) }
        "agents.hermes_remote_mcp_create" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, door_port: u16, label: String, ttl_minutes: u32, #[serde(default)] allow_memory: bool, #[serde(default)] allow_write_draft: bool, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); val(cloak_core::create_hermes_remote_mcp_lease(&p.data_dir.unwrap_or_else(default_data_dir), p.door_port, &p.label, p.ttl_minutes, p.allow_memory, p.allow_write_draft, p.security_profile, p.offline_session_enforced).map_err(|e| FfiError::failed("agent_error", e))?) }
        "agents.remote_mcp_create" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, door_port: u16, label: String, #[serde(default = "default_rmcp_ttl")] ttl_minutes: u32, #[serde(default = "default_true_val")] allow_context_read: bool, #[serde(default)] allow_memory: bool, #[serde(default)] allow_write_draft: bool, #[serde(default)] allow_taskmarket_read: bool, #[serde(default)] allow_taskmarket_propose: bool, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); val(cloak_core::create_remote_mcp_lease(&p.data_dir.unwrap_or_else(default_data_dir), p.door_port, &cloak_core::RemoteMcpLeaseOptions { label: p.label, ttl_minutes: p.ttl_minutes, allow_context_read: p.allow_context_read, allow_memory: p.allow_memory, allow_write_draft: p.allow_write_draft, allow_taskmarket_read: p.allow_taskmarket_read, allow_taskmarket_propose: p.allow_taskmarket_propose }, p.security_profile, p.offline_session_enforced).map_err(|e| FfiError::failed("agent_error", e))?) }
        "agents.hermes_remote_mcp_revoke" | "agents.remote_mcp_revoke" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, lease_id: Option<String>); Ok(json!({ "revoked": cloak_core::revoke_remote_mcp_lease(&p.data_dir.unwrap_or_else(default_data_dir), p.lease_id.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? })) }
        "agents.hermes_remote_mcp_validate" | "agents.remote_mcp_validate" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, token: String, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); let token = Zeroizing::new(p.token); val(cloak_core::validate_remote_mcp_token(&p.data_dir.unwrap_or_else(default_data_dir), &token, p.security_profile, p.offline_session_enforced)) }
        "agents.hermes_remote_mcp_scrub_and_record" | "agents.remote_mcp_scrub_and_record" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, lease_id: Uuid, json_utf8: String); let (clean, n) = cloak_core::redact_remote_mcp_json_secrets(p.json_utf8.as_bytes()); cloak_core::record_remote_mcp_call(&p.data_dir.unwrap_or_else(default_data_dir), p.lease_id, n); Ok(json!({ "jsonUtf8": String::from_utf8_lossy(&clean), "secretsRedacted": n })) }
        "agents.build_harness_launch_plan" => { let p = ffi_params!(params; tool: DetectedCodingTool, workspace_path: PathBuf, prompt_seed: String, task_id: String, #[serde(default)] door_port: Option<u16>, custom_template: Option<String>); val(cloak_core::build_harness_launch_plan(&p.tool, &p.workspace_path, &p.prompt_seed, &p.task_id, p.door_port.unwrap_or(DEFAULT_DOOR_PORT), p.custom_template.as_deref())) }
        "agents.wire_with_model_spec" => {
            let p = ffi_params!(params;
                tool: DetectedCodingTool,
                base_url: String,
                openai_base_url: String,
                api_key: String,
                home_dir: PathBuf,
                backup_dir: Option<PathBuf>,
                shell: Option<TargetShell>,
                data_dir: Option<PathBuf>,
                artifact_id: Option<String>,
                model_spec: Option<ConnectedAppModelSpec>
            );
            let resolved_spec = p.model_spec.or_else(|| {
                let store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir));
                let target_id = p.artifact_id.or(store.data.active_artifact_id.clone());
                target_id.as_deref().and_then(|id| store.export_connected_app_spec(id))
            });
            val(AgentAutoWirer::wire_with_model_spec(
                &p.tool, &p.base_url, &p.openai_base_url, &p.api_key, &p.home_dir,
                p.backup_dir.as_deref(), p.shell.unwrap_or_else(TargetShell::current),
                resolved_spec.as_ref(),
            ).map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "mcp_firewall.tokenize_tool_name" => val(MCPFirewallPolicy::tokenize_tool_name(&ffi_params!(params; name: String).name)),
        "mcp_firewall.is_likely_mutating_tool" => Ok(json!({ "mutating": MCPFirewallPolicy::is_likely_mutating_tool(&ffi_params!(params; name: String).name) })),
        "mcp_firewall.config_snippet" => {
            let p = ffi_params!(params; cloak_path: String, server_name: String, upstream_command: Vec<String>, #[serde(default)] policy_flags: Vec<String>);
            Ok(json!({ "snippet": MCPFirewallEngine::config_snippet(&p.cloak_path, &p.server_name, &p.upstream_command, &p.policy_flags) }))
        }

        // ---- Anthropic & Responses API Bridges ----
        "anthropic.translate_request" => {
            let out = AnthropicBridge::translate_request(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?).map_err(|e| FfiError::new("anthropic_error", e.message))?;
            Ok(json!({ "openaiBase64": b64_encode(&out.openai_bytes), "requestedModel": out.requested_model, "streaming": out.streaming }))
        }
        "anthropic.count_tokens" => Ok(json!({ "inputTokens": AnthropicBridge::count_tokens(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?).map_err(|e| FfiError::new("anthropic_error", e.message))? })),
        "anthropic.translate_response" => {
            let p = ffi_params!(params; completion_base64: String, requested_model: String, streaming: bool);
            let (ct, body) = AnthropicBridge::translate_response(&b64_decode(&p.completion_base64)?, &p.requested_model, p.streaming).map_err(|e| FfiError::new("anthropic_error", e.message))?;
            Ok(json!({ "contentType": ct, "bodyBase64": b64_encode(&body) }))
        }
        "responses.translate_request" => {
            let out = ResponsesBridge::translate_request(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?).map_err(|e| FfiError::new("responses_error", e.message))?;
            Ok(json!({ "openaiBase64": b64_encode(&out.openai_bytes), "requestedModel": out.requested_model, "streaming": out.streaming }))
        }
        "responses.translate_response" => {
            let p = ffi_params!(params; completion_base64: String, requested_model: String, streaming: bool);
            let (ct, body) = ResponsesBridge::translate_response(&b64_decode(&p.completion_base64)?, &p.requested_model, p.streaming).map_err(|e| FfiError::new("responses_error", e.message))?;
            Ok(json!({ "contentType": ct, "bodyBase64": b64_encode(&body) }))
        }

        // ---- Diagnostics ----
        "diagnostics.redact_text" => Ok(json!({ "redacted": redact_diagnostic_text(&ffi_params!(params; raw: String).raw) })),
        "diagnostics.redact_and_truncate_line" => { let p = ffi_params!(params; line: String, max_chars: usize); Ok(json!({ "redacted": redact_and_truncate_line(&p.line, p.max_chars) })) }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_local_ai(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Local AI Power Features ----
        "local_ai.list_skills" => { let p = ffi_params!(params; home_dir: PathBuf, data_dir: Option<PathBuf>); val(cloak_core::discover_skill_catalog(&p.home_dir, &p.data_dir.unwrap_or_else(default_data_dir))) }
        "local_ai.resolve_grounding" => { let mut req: cloak_core::LocalGroundingRequest = serde_json::from_value(params).map_err(|e| FfiError::invalid(format!("invalid grounding params: {e}")))?; if req.data_dir.as_os_str().is_empty() { req.data_dir = default_data_dir(); } val(cloak_core::resolve_local_grounding(&req)) }
        "local_ai.context_budget" => val(cloak_core::estimate_local_context_budget(&serde_json::from_value::<cloak_core::ContextBudgetRequest>(params).map_err(|e| FfiError::invalid(format!("invalid context budget params: {e}")))?)),
        "local_ai.compaction_prompt" => { let p = ffi_params!(params; turns: Vec<cloak_core::CompactionTurnInput>, prior_summary: Option<String>); Ok(json!({ "prompt": cloak_core::build_compaction_prompt(&p.turns, p.prior_summary.as_deref()) })) }
        "local_ai.fallback_compact" => { let p = ffi_params!(params; turns: Vec<cloak_core::CompactionTurnInput>, prior_summary: Option<String>, max_chars: Option<usize>); Ok(json!({ "summary": cloak_core::fallback_extractive_compaction(&p.turns, p.prior_summary.as_deref(), p.max_chars.unwrap_or(1800)) })) }
        "local_ai.heal_tool_calls" => { let p = ffi_params!(params; completion_json: String, #[serde(default)] declared_tools: Vec<String>, #[serde(default = "default_true")] scan_secrets: bool); val(cloak_core::heal_local_completion_tool_calls(p.completion_json.as_bytes(), &p.declared_tools, p.scan_secrets)) }
        "local_ai.strip_tool_markup" => { let (cleaned, stripped_count) = cloak_core::strip_leaked_tool_markup(&ffi_params!(params; text: String).text); Ok(json!({ "cleaned": cleaned, "strippedCount": stripped_count })) }
        "local_ai.prune_lean_local" => { let p = ffi_params!(params; request_json: String, #[serde(default)] extra_allowed: Vec<String>); val(cloak_core::prune_request_for_lean_local(p.request_json.as_bytes(), &p.extra_allowed)) }
        "local_ai.build_data_recipe" => { let mut req: cloak_core::DataRecipeRequest = serde_json::from_value(params).map_err(|e| FfiError::invalid(format!("invalid data recipe params: {e}")))?; if req.data_dir.is_none() { req.data_dir = Some(default_data_dir()); } val(cloak_core::build_training_dataset(&req).map_err(|e| FfiError::failed("data_recipe_error", e))?) }
        "local_ai.rank_gguf_pareto" => { let p = ffi_params!(params; candidates: Vec<cloak_core::HfGgufCandidate>, host_ram_bytes: u64, host_free_disk_bytes: Option<u64>); val(cloak_core::rank_gguf_candidates_pareto(&p.candidates, p.host_ram_bytes, p.host_free_disk_bytes)) }
        "local_ai.estimate_lora_plan" => { let p = ffi_params!(params; model_weight_bytes: u64, context_length: u32, host_ram_bytes: u64, #[serde(default)] resident_chat_bytes: u64, #[serde(default = "default_lora_rank")] lora_rank: u32, #[serde(default = "default_one_u32")] batch_size: u32, #[serde(default = "default_quant_bits")] quant_bits: u8); val(cloak_core::estimate_apple_silicon_lora_plan(p.model_weight_bytes, p.context_length, p.host_ram_bytes, p.resident_chat_bytes, p.lora_rank, p.batch_size, p.quant_bits)) }
        "local_ai.resolve_model_matrix" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, platform: Option<String>, ram_gib: Option<u32>, vram_gib: Option<u32>, backend: Option<String>, #[serde(default)] chip_tier: u8, free_disk_gib: Option<u32>);
            let (allowed, recommended) = cloak_core::ModelMatrixStore::new(&p.data_dir.unwrap_or_else(default_data_dir)).load_verified();
            let q = matrix_query(p.platform, p.ram_gib, p.vram_gib, p.backend, p.chip_tier, p.free_disk_gib);
            val(cloak_core::resolve_machine_model_matrix(&allowed, &recommended, &q))
        }
        "local_ai.refresh_model_matrix" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, profile: Option<SecurityProfile>, #[serde(default)] offline_session: bool, platform: Option<String>, ram_gib: Option<u32>, vram_gib: Option<u32>, backend: Option<String>, #[serde(default)] chip_tier: u8, free_disk_gib: Option<u32>, #[serde(default)] known_model_ids: Vec<String>, base_url: Option<String>);
            let store = cloak_core::ModelMatrixStore::new(&p.data_dir.unwrap_or_else(default_data_dir));
            let q = matrix_query(p.platform, p.ram_gib, p.vram_gib, p.backend, p.chip_tier, p.free_disk_gib);
            val(ffi_runtime().block_on(cloak_core::refresh_model_matrix_ota(&store, p.profile.unwrap_or(SecurityProfile::LocalOnly), p.offline_session, &q, &p.known_model_ids, p.base_url.as_deref())))
        }
        "local_ai.apply_thinking_budget" => { let p = ffi_params!(params; request_json: String, budget_tokens: Option<u32>); let (out, applied) = cloak_core::apply_thinking_budget_to_request(p.request_json.as_bytes(), p.budget_tokens); Ok(json!({ "dataUtf8": String::from_utf8_lossy(&out), "applied": applied })) }
        "local_ai.cut_thought_continuation" => Ok(json!({ "continuation": cloak_core::build_cut_thought_continuation(&ffi_params!(params; partial: String).partial) })),
        "local_ai.guard_repetition_loop" => val(cloak_core::detect_and_trim_repetition_loop(&ffi_params!(params; text: String).text)),
        "local_ai.guard_completion_loops" => { let (out, saved) = cloak_core::guard_completion_json_loops(ffi_params!(params; completion_json: String).completion_json.as_bytes()); Ok(json!({ "dataUtf8": String::from_utf8_lossy(&out), "trimmedTokens": saved })) }
        "local_ai.scan_adoptable_weights" => { let p = ffi_params!(params; home_dir: PathBuf, data_dir: Option<PathBuf>, host_ram_bytes: u64); val(cloak_core::scan_adoptable_local_weights(&p.home_dir, &p.data_dir.unwrap_or_else(default_data_dir), p.host_ram_bytes)) }
        "local_ai.adopt_weight_zero_copy" => { let p = ffi_params!(params; source_path: PathBuf, data_dir: Option<PathBuf>, host_ram_bytes: u64, free_disk_bytes: Option<u64>); val(cloak_core::adopt_local_weight_zero_copy(&p.source_path, &p.data_dir.unwrap_or_else(default_data_dir), p.host_ram_bytes, p.free_disk_bytes).map_err(|e| FfiError::failed("adopt_error", e))?) }
        "local_ai.import_agent_sessions" => { let p = ffi_params!(params; home_dir: PathBuf, #[serde(default)] sources: Vec<String>, #[serde(default = "default_true")] scrub_secrets: bool, #[serde(default = "default_true")] mask_pii: bool, #[serde(default)] private_words: Vec<String>, max_sessions: Option<usize>); val(cloak_core::import_external_agent_sessions(&p.home_dir, &p.sources, p.scrub_secrets, p.mask_pii, &p.private_words, p.max_sessions.unwrap_or(15))) }
        "local_ai.analyze_prefix_boundary" => { let p = ffi_params!(params; prev_request: Option<Value>, curr_request: Value, usage: Option<Value>); val(cloak_core::analyze_prefix_boundary(p.prev_request.as_ref(), &p.curr_request, p.usage.as_ref())) }
        "local_ai.lora_parse_metric" => { let p = ffi_params!(params; line: String, total_iters: u32, step1_started_ms: Option<u64>, now_ms: u64); val(cloak_core::parse_mlx_lora_metric_line(&p.line, p.total_iters, p.step1_started_ms, p.now_ms)) }
        "local_ai.lora_evaluate_promotion" => { let p = ffi_params!(params; base_pass_pct: f64, adapter_pass_pct: f64, base_tps: f64, adapter_tps: f64); val(cloak_core::evaluate_lora_promotion(p.base_pass_pct, p.adapter_pass_pct, p.base_tps, p.adapter_tps)) }
        "local_ai.speculative_qualify" => { let p = ffi_params!(params; base_url: String, target_model: String, draft_model: String); val(ffi_runtime().block_on(cloak_core::qualify_speculative_loopback(&p.base_url, &p.target_model, &p.draft_model)).map_err(|e| FfiError::failed("speculative_error", e))?) }
        "local_ai.mcp_tool_defs" => val(cloak_core::local_ai_mcp_tool_definitions()),
        "local_ai.valid_routine_schedule" => val(cloak_core::local_ai_wave2::is_valid_cron_5field(&ffi_params!(params; schedule: String).schedule)),
        "local_ai.mcp_dispatch" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, home_dir: Option<PathBuf>, name: String, #[serde(default)] arguments: Value, profile: Option<SecurityProfile>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let home = p.home_dir.or_else(cloak_core::user_home_dir).unwrap_or_else(|| dir.clone());
            cloak_core::dispatch_local_ai_mcp_tool(&dir, &home, &p.name, &p.arguments, p.profile.unwrap_or(SecurityProfile::LocalOnly)).map_err(|e| FfiError::failed("local_ai_mcp_error", e))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn matrix_query(platform: Option<String>, ram_gib: Option<u32>, vram_gib: Option<u32>, backend: Option<String>, chip_tier: u8, free_disk_gib: Option<u32>) -> cloak_core::MachineSpecQuery {
    let mut q = cloak_core::detect_host_machine_spec(free_disk_gib.map(|g| u64::from(g) * 1_000_000_000), chip_tier);
    if let Some(pl) = platform { q.platform = pl; }
    if let Some(r) = ram_gib { q.ram_gib = r; }
    if vram_gib.is_some() { q.vram_gib = vram_gib; }
    if backend.is_some() { q.backend = backend; }
    q
}

#[inline(never)]
fn dispatch_models(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Models & GGUF ----
        "models.tested_local_catalog" => serde_json::from_str(TESTED_LOCAL_MODELS_JSON).map_err(|e| FfiError::failed("model_error", e)),
        "models.offline_datasets" => serde_json::from_str(OFFLINE_DATASETS_JSON).map_err(|e| FfiError::failed("model_error", e)),
        "models.load_catalog" => val(load_curated_catalog(ffi_params!(default params; override_path: Option<PathBuf>).override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?),
        "models.rewording_model" => val(rewording_model_for_tier(ffi_params!(default params; tier: Option<RewordingTier>).tier.unwrap_or(RewordingTier::Standard)).map_err(|e| FfiError::failed("model_error", e))?),
        "models.scan_installed" => {
            let p = ffi_params!(params; models_dir: PathBuf, override_path: Option<PathBuf>);
            val(scan_installed_models(&p.models_dir, p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?)
        }
        "models.is_safe_model_id" => Ok(json!({ "safe": is_safe_model_id(&ffi_params!(params; model_id: String).model_id) })),
        "models.detect_gpu_backend" => val(detect_gpu_backend()),
        "models.detect_system_memory_gib" => Ok(json!({ "gib": detect_system_memory_gib() })),
        "gguf.inspect" => val(parse_gguf_header_path(&ffi_params!(params; path: PathBuf).path).map_err(|e| FfiError::failed("gguf_error", e))?),
        "models.recommended" => {
            let p = ffi_params!(params; ram_bytes: u64, engine_build: Option<u32>, override_path: Option<PathBuf>);
            let cat = load_curated_catalog(p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?;
            val(recommended_for_hardware(&cat, p.ram_bytes, p.engine_build.unwrap_or(u32::MAX)))
        }
        "models.user_overrides" => val(load_user_model_overrides(&ffi_params!(default params; path: Option<PathBuf>).path.unwrap_or_else(default_user_overrides_path))),
        "models.cache_reuse" => {
            let p = ffi_params!(params; file: ModelFileSpec, dest: PathBuf, roots: Option<Vec<PathBuf>>, models_dir: Option<PathBuf>);
            let roots = p.roots.unwrap_or_else(|| local_weight_search_roots(p.models_dir.as_deref().unwrap_or_else(|| Path::new("."))));
            Ok(json!({ "reused": reuse_cached_model_file(&p.file, &p.dest, &roots) }))
        }
        "models.check_updates" => {
            let p = ffi_params!(params; profile: SecurityProfile, models_dir: PathBuf, base_url: Option<String>, override_path: Option<PathBuf>);
            let inst = scan_all_installed_models(&p.models_dir, p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?;
            val(ffi_runtime().block_on(check_model_updates(p.profile, &inst, &p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()))).map_err(|e| FfiError::failed("model_update_error", e))?)
        }
        "models.delete_preserving_shared" => {
            let p = ffi_params!(params; models_dir: PathBuf, model_id: String, override_path: Option<PathBuf>);
            let cat = load_curated_catalog(p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?;
            val(delete_model_preserving_shared_sidecars(&p.models_dir, &p.model_id, &cat).map_err(|e| FfiError::failed("model_error", e))?)
        }
        "models.sync_policy" => {
            let p = ffi_params!(params; security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool);
            let epoch = {
                let mut st = active_model_policy().lock().unwrap_or_else(|e| e.into_inner());
                st.security_profile = p.security_profile;
                st.offline_session_enforced = p.offline_session_enforced;
                st.policy_epoch = st.policy_epoch.saturating_add(1);
                st.synced = true;
                st.policy_epoch
            };
            let mut revoked_tasks = 0usize;
            if p.offline_session_enforced || matches!(p.security_profile, SecurityProfile::AnonCloud) {
                for entry in download_tasks().lock().unwrap_or_else(|e| e.into_inner()).values() {
                    if !entry.cancel.swap(true, Ordering::SeqCst) { revoked_tasks += 1; }
                }
            }
            Ok(json!({ "policyEpoch": epoch, "securityProfile": p.security_profile, "offlineSessionEnforced": p.offline_session_enforced, "revokedTasks": revoked_tasks }))
        }
        "models.share_status" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let snap = cloak_model_share::runtime::global_share_runtime()
                .snapshot(&dir)
                .map_err(|e| FfiError::new("share_status_error", e))?;
            val(snap)
        }
        "models.share_telemetry_flags" => {
            let (https_active, p2p_download_active, p2p_seed_active) =
                cloak_model_share::runtime::global_share_runtime().telemetry_flags();
            Ok(json!({ "httpsActive": https_active, "p2pDownloadActive": p2p_download_active, "p2pSeedActive": p2p_seed_active }))
        }
        "models.share_sync_policy" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let outcome = ffi_runtime().block_on(
                cloak_model_share::runtime::global_share_runtime().sync_policy(&dir, p.security_profile, p.offline_session_enforced)
            ).map_err(|e| FfiError::new("share_sync_error", e))?;
            Ok(json!({ "policyEpoch": outcome.policy_epoch, "revokedJobs": outcome.revoked_jobs, "revokedShares": outcome.revoked_shares, "stoppedLive": outcome.stopped_live }))
        }
        "models.openface_browse" => {
            let p = ffi_params!(default params;
                mirror_url: Option<String>,
                #[serde(default)] query: String,
                repo_type: Option<String>,
                health: Option<String>,
                sort_by: Option<String>,
                limit: Option<u32>,
                offset: Option<u32>,
                max_size_bytes: Option<u64>,
                #[serde(default)] safe_only: bool,
                security_profile: Option<SecurityProfile>,
                #[serde(default)] offline_session_enforced: bool
            );
            let (prof, off) = match p.security_profile {
                Some(sp) => (sp, p.offline_session_enforced),
                None => {
                    let st = active_model_policy().lock().unwrap_or_else(|e| e.into_inner());
                    (st.security_profile, st.offline_session_enforced || p.offline_session_enforced)
                }
            };
            let q = cloak_model_share::openface::OpenFaceBrowseQuery {
                mirror_url: p.mirror_url, query: p.query, repo_type: p.repo_type, health: p.health,
                sort_by: p.sort_by, limit: p.limit, offset: p.offset, max_size_bytes: p.max_size_bytes, safe_only: p.safe_only,
            };
            val(ffi_runtime().block_on(cloak_model_share::openface::fetch_openface_browse(&q, prof, off))
                .map_err(|e| FfiError::failed("openface_browse_error", e))?)
        }
        "models.openface_download" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>,
                selection: cloak_model_share::openface::OpenFaceSelection,
                #[serde(default)] use_p2p: bool,
                #[serde(default)] allow_dht: bool,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] explicit_p2p_consent: bool
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let rt = cloak_model_share::runtime::global_share_runtime();
            let res = ffi_runtime().block_on(rt.start_openface_download(
                dir, p.selection, p.use_p2p, p.allow_dht,
                p.security_profile, p.offline_session_enforced, p.explicit_p2p_consent,
            )).map_err(|e| {
                use cloak_model_share::openface::OpenFaceError;
                let code = match e {
                    OpenFaceError::CatalogChanged => "openface_catalog_changed",
                    OpenFaceError::Stopped => "openface_stopped",
                    _ => "openface_download_error",
                };
                FfiError::failed(code, e)
            })?;
            val(res)
        }
        "models.share_start_seed" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>,
                install_id: String,
                upload_cap_bps: Option<u64>,
                #[serde(default)] allow_dht: bool,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] explicit_seed_consent: bool
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let rt = cloak_model_share::runtime::global_share_runtime();
            let res = ffi_runtime().block_on(rt.start_seed_for_install(
                dir, p.install_id, p.upload_cap_bps, p.allow_dht,
                p.security_profile, p.offline_session_enforced, p.explicit_seed_consent,
            )).map_err(|e| FfiError::new("share_seed_error", e))?;
            val(res)
        }
        "models.share_pack_local_dir" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>,
                source_dir: PathBuf,
                repo_id: String,
                revision_sha: String,
                license_spdx: String
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let rt = cloak_model_share::runtime::global_share_runtime();
            let inst = rt.pack_local_dir_for_sharing(&dir, &p.source_dir, &p.repo_id, &p.revision_sha, &p.license_spdx)
                .map_err(|e| FfiError::new("share_pack_error", e))?;
            val(inst)
        }
        "models.share_stop" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, share_id: Option<String>, id: Option<String>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let target = p.id.or(p.share_id);
            let stopped = ffi_runtime().block_on(
                cloak_model_share::runtime::global_share_runtime().stop_transfers(&dir, target.as_deref())
            ).map_err(|e| FfiError::new("share_stop_error", e))?;
            Ok(json!({ "stopped": stopped }))
        }
        "models.share_discard_staging" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, job_id: String);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let removed = cloak_model_share::runtime::global_share_runtime().discard_staging(&dir, &p.job_id)
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            Ok(json!({ "removed": removed }))
        }
        "models.inspect_local_torrent" => {
            let p = ffi_params!(params; input: String);
            let trimmed = p.input.trim();
            if trimmed.starts_with("magnet:") {
                let mag = cloak_model_share::inspect_magnet_uri(trimmed, &[])
                    .map_err(|e| FfiError::failed("inspect_error", e))?;
                Ok(json!({ "kind": "magnet", "magnet": mag }))
            } else {
                let bytes = std::fs::read(PathBuf::from(trimmed))
                    .map_err(|e| FfiError::failed("io_error", e))?;
                let tor = cloak_model_share::inspect_local_torrent_bytes(&bytes, &[])
                    .map_err(|e| FfiError::failed("inspect_error", e))?;
                Ok(json!({ "kind": "torrent", "torrent": tor }))
            }
        }
        "models.download_start" => {
            let p = ffi_params!(params; models_dir: PathBuf, model_id: String, files: Option<Vec<ModelFileSpec>>, base_url: Option<String>, reuse_roots: Option<Vec<PathBuf>>, parallel_threshold: Option<u64>, override_path: Option<PathBuf>, security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool);
            if !is_safe_model_id(&p.model_id) { return Err(FfiError::invalid(format!("unsafe model_id '{}'", p.model_id))); }
            // Enforce provisioning policy using the strictest of synced host policy and caller-supplied fields.
            let synced = active_model_policy().lock().unwrap_or_else(|e| e.into_inner()).clone();
            if synced.synced {
                cloak_core::check_provisioning_allowed(synced.security_profile, synced.offline_session_enforced, "Model download")
                    .map_err(|e| FfiError::new("policy_blocked", e))?;
            }
            let effective_profile = p.security_profile.unwrap_or(synced.security_profile);
            let effective_offline = p.offline_session_enforced || (synced.synced && synced.offline_session_enforced);
            cloak_core::check_provisioning_allowed(effective_profile, effective_offline, "Model download")
                .map_err(|e| FfiError::new("policy_blocked", e))?;
            let files = match p.files {
                Some(f) => f,
                None => find_curated_model(&p.model_id, p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?.files,
            };
            let (total_bytes, task_id, cancel) = (files.iter().map(|f| f.size).sum::<u64>(), Uuid::new_v4().to_string(), Arc::new(AtomicBool::new(false)));
            let entry = Arc::new(DownloadTaskEntry {
                cancel: Arc::clone(&cancel),
                finished_seq: AtomicU64::new(0),
                snapshot: Mutex::new(DownloadTaskSnapshot { task_id: task_id.clone(), model_id: p.model_id.clone(), status: "running".into(), progress: None, error: None, receipt: None }),
            });
            {
                let mut tasks = download_tasks().lock().unwrap_or_else(|e| e.into_inner());
                prune_finished_download_tasks(&mut tasks);
                tasks.insert(task_id.clone(), Arc::clone(&entry));
            }
            let (base, roots, threshold, mid, mdir) = (
                p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()),
                p.reuse_roots.unwrap_or_else(|| local_weight_search_roots(&p.models_dir)),
                p.parallel_threshold.unwrap_or(PARALLEL_DOWNLOAD_THRESHOLD_BYTES),
                p.model_id.clone(), p.models_dir,
            );
            ffi_runtime().spawn(async move {
                let cb_entry = Arc::clone(&entry);
                let res = cloak_core::download_files_verified_with_cancel(&mdir, &mid, &files, &base, &roots, threshold, Some(cancel), move |prog| {
                    if let Ok(mut s) = cb_entry.snapshot.lock() { s.progress = Some(prog); }
                }).await;
                if let Ok(mut s) = entry.snapshot.lock() {
                    match res {
                        Ok(receipt) => { s.status = "completed".into(); s.receipt = Some(receipt); }
                        Err(cloak_core::ModelError::Cancelled) => s.status = "cancelled".into(),
                        Err(e) => { s.status = "failed".into(); s.error = Some(e.to_string()); }
                    }
                }
                entry.finished_seq.store(next_download_finish_seq(), Ordering::Release);
                let mut tasks = download_tasks().lock().unwrap_or_else(|e| e.into_inner());
                prune_finished_download_tasks(&mut tasks);
            });
            Ok(json!({ "taskId": task_id, "modelId": p.model_id, "totalBytes": total_bytes }))
        }
        "models.download_progress" => { let tid = ffi_params!(params; task_id: String).task_id; let e = download_tasks().lock().unwrap_or_else(|e| e.into_inner()).get(&tid).cloned().ok_or_else(|| FfiError::new("not_found", format!("download task '{tid}' not found")))?; val(e.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone()) }
        "models.download_cancel" => { let tid = ffi_params!(params; task_id: String).task_id; Ok(json!({ "cancelled": download_tasks().lock().unwrap_or_else(|e| e.into_inner()).get(&tid).is_some_and(|e| { e.cancel.store(true, Ordering::Relaxed); true }) })) }
        "models.inspect_local_gguf" => { let p = ffi_params!(params; path: PathBuf, host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>); val(inspect_local_gguf_file(&p.path, p.host_ram_bytes.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824)), p.host_free_disk_bytes).map_err(|e| FfiError::failed("studio_error", e))?) }
        "models.check_gguf" => {
            let p = ffi_params!(params; path: PathBuf, sha256: Option<String>);
            let trusted = pinned_gguf_fingerprints().map_err(|e| FfiError::failed("studio_error", e))?;
            let sha256 = match p.sha256 { Some(s) => s.to_ascii_lowercase(), None => sha256_file_hex(&p.path).map_err(|e| FfiError::failed("studio_error", e))? };
            val(check_gguf_model(&p.path, &sha256, &trusted).map_err(|e| FfiError::failed("studio_error", e))?)
        }
        "models.inspect_hf_repo" => {
            let p = ffi_params!(params; repo_ref: String, preferred_file: Option<String>, security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool, base_url: Option<String>, bearer_token: Option<String>, host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>);
            let cfg = HfInspectConfig { security_profile: p.security_profile.unwrap_or(SecurityProfile::LocalOnly), offline_session_enforced: p.offline_session_enforced, base_url: p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()), bearer_token: p.bearer_token, host_ram_bytes: p.host_ram_bytes.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824)), host_free_disk_bytes: p.host_free_disk_bytes, is_apple_silicon: is_apple_silicon_host() };
            val(ffi_runtime().block_on(inspect_hf_gguf_repo(&p.repo_ref, p.preferred_file.as_deref(), &cfg)).map_err(|e| FfiError::failed("studio_error", e))?)
        }
        "models.search_hf_gguf" => {
            let p = ffi_params!(params; query: String, limit: Option<usize>, security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool, base_url: Option<String>);
            let cfg = HfInspectConfig { security_profile: p.security_profile.unwrap_or(SecurityProfile::LocalOnly), offline_session_enforced: p.offline_session_enforced, base_url: p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()), ..Default::default() };
            val(ffi_runtime().block_on(search_hf_gguf_repos(&p.query, p.limit.unwrap_or(10), &cfg)).map_err(|e| FfiError::failed("studio_error", e))?)
        }
        "models.list_pinned_artifacts" => val(PinnedArtifactStore::open(&ffi_params!(default params; data_dir: Option<PathBuf>).data_dir.unwrap_or_else(default_data_dir)).data),
        "models.pin_artifact" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, artifact: ModelArtifact, profile: Option<ExecutionProfile>, engine_build: Option<String>, backend: Option<String>);
            let mut store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir));
            let prof = p.profile.unwrap_or_else(|| ExecutionProfile::default_for_artifact(&p.artifact, p.engine_build.unwrap_or_else(|| "built-in".into()), p.backend.unwrap_or_else(|| format!("{:?}", detect_gpu_backend()).to_ascii_lowercase())));
            let added = store.pin_side_by_side(p.artifact, prof).map_err(|e| FfiError::failed("studio_error", e))?;
            Ok(json!({ "addedSideBySide": added, "store": store.data }))
        }
        "models.remove_pinned_artifact" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, artifact_id: String); let mut store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)); let removed = store.remove_artifact(&p.artifact_id).map_err(|e| FfiError::failed("studio_error", e))?; Ok(json!({ "removed": removed, "store": store.data })) }
        "models.set_active_pinned_artifact" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, artifact_id: Option<String>); let mut store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)); store.set_active(p.artifact_id).map_err(|e| FfiError::failed("studio_error", e))?; val(store.data) }
        "models.smoke_check_loopback" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, base_url: String, model_id: String, artifact_id: String, profile: Option<ExecutionProfile>, hardware_summary: Option<String>, #[serde(default)] cold_load: bool, timeout_secs: Option<u64>, #[serde(default)] run_json_fixture: bool, #[serde(default = "default_true")] persist: bool);
            let mut store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir));
            let profile = p.profile.or_else(|| store.data.profiles.iter().find(|pr| pr.artifact_id == p.artifact_id).cloned()).unwrap_or_else(|| {
                let mut pr = ExecutionProfile { profile_id: format!("prof-{}", &p.artifact_id[..p.artifact_id.len().min(20)]), artifact_id: p.artifact_id.clone(), engine_name: "llama.cpp".into(), engine_build: "built-in".into(), backend: format!("{:?}", detect_gpu_backend()).to_ascii_lowercase(), context_length: 8_192, kv_cache_type_k: "q8_0".into(), kv_cache_type_v: "q8_0".into(), gpu_offload_layers: Some(-1), parallel_slots: 1, adapter_paths: Vec::new(), speculative_draft_id: None, chat_template_hash: None, temperature: Some(0.7), top_p: Some(0.95), seed: None, fingerprint: String::new() };
                pr.refresh_fingerprint(); pr
            });
            let run = ffi_runtime().block_on(run_loopback_smoke_check(SmokeCheckRequest { base_url: p.base_url, model_id: p.model_id, artifact_id: p.artifact_id.clone(), profile, hardware_summary: p.hardware_summary.unwrap_or_else(|| "This device".into()), cold_load: p.cold_load, timeout_secs: p.timeout_secs, run_json_fixture: p.run_json_fixture })).map_err(|e| FfiError::failed("studio_error", e))?;
            if p.persist { store.record_evaluation(run.clone()).map_err(|e| FfiError::failed("studio_error", e))?; }
            Ok(json!({ "run": run, "connectedAppSpec": store.export_connected_app_spec(&p.artifact_id) }))
        }
        "models.connected_app_spec" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, artifact_id: Option<String>); let store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)); val(p.artifact_id.or(store.data.active_artifact_id.clone()).as_deref().and_then(|id| store.export_connected_app_spec(id))) }
        "models.inspect_local_mlx" => { let p = ffi_params!(params; dir: PathBuf, is_apple_silicon: Option<bool>, host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>); val(inspect_local_mlx_dir(&p.dir, p.is_apple_silicon.unwrap_or_else(is_apple_silicon_host), p.host_ram_bytes.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824)), p.host_free_disk_bytes).map_err(|e| FfiError::failed("studio_error", e))?) }
        "models.inspect_hf_mlx_repo" => {
            let p = ffi_params!(params; repo_ref: String, security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool, base_url: Option<String>, bearer_token: Option<String>, is_apple_silicon: Option<bool>, host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>);
            let cfg = HfInspectConfig { security_profile: p.security_profile.unwrap_or(SecurityProfile::LocalOnly), offline_session_enforced: p.offline_session_enforced, base_url: p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()), bearer_token: p.bearer_token, host_ram_bytes: p.host_ram_bytes.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824)), host_free_disk_bytes: p.host_free_disk_bytes, is_apple_silicon: p.is_apple_silicon.unwrap_or_else(is_apple_silicon_host) };
            val(ffi_runtime().block_on(inspect_hf_mlx_repo(&p.repo_ref, &cfg)).map_err(|e| FfiError::failed("studio_error", e))?)
        }
        "models.search_hf_mlx" => {
            let p = ffi_params!(params; query: String, limit: Option<usize>, security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool, base_url: Option<String>);
            let cfg = HfInspectConfig { security_profile: p.security_profile.unwrap_or(SecurityProfile::LocalOnly), offline_session_enforced: p.offline_session_enforced, base_url: p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()), ..Default::default() };
            val(ffi_runtime().block_on(search_hf_mlx_repos(&p.query, p.limit.unwrap_or(10), &cfg)).map_err(|e| FfiError::failed("studio_error", e))?)
        }
        "models.extended_eval" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] req: ExtendedEvalRequest, #[serde(default = "default_true")] persist: bool); let summary = ffi_runtime().block_on(run_extended_evaluation(p.req)).map_err(|e| FfiError::failed("studio_error", e))?; if p.persist { PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)).record_evaluation(summary.run.clone()).map_err(|e| FfiError::failed("studio_error", e))?; } val(summary) }
        "models.compare_profiles" => val(ffi_runtime().block_on(compare_two_profiles(parse_params::<CompareProfilesRequest>(params)?)).map_err(|e| FfiError::failed("studio_error", e))?),
        "models.context_inspector" => val(build_context_inspector_snapshot(&parse_params::<ContextInspectorInput>(params)?)),
        "models.platform_isolation_posture" => val(detect_platform_isolation_posture()),
        "models.staged_workspace_create" => { let p = ffi_params!(params; project_root: PathBuf, selected_rel_paths: Vec<String>, staging_root: Option<PathBuf>); val(create_staged_workspace(&p.project_root, &p.selected_rel_paths, &p.staging_root.unwrap_or_else(|| default_data_dir().join("staged-workspaces"))).map_err(|e| FfiError::failed("studio_error", e))?) }
        "models.staged_workspace_diff" => { let manifest = build_staged_diff_manifest(&ffi_params!(params; session: StagedWorkspaceSession).session).map_err(|e| FfiError::failed("studio_error", e))?; let mobile = manifest.to_mobile_approval_summary(); Ok(json!({ "manifest": manifest, "mobileSummary": mobile })) }
        "models.staged_workspace_apply" => { let p = ffi_params!(params; session: StagedWorkspaceSession, approved_manifest_sha256: String); val(apply_staged_diff(&p.session, &p.approved_manifest_sha256).map_err(|e| FfiError::failed("studio_error", e))?) }
        "models.offline_readiness" => val(check_offline_readiness(&parse_params::<OfflineReadinessInput>(params)?)),
        "models.prepare_cloud_escalation" => val(prepare_cloud_escalation_bundle(&parse_params::<EscalationBuildRequest>(params)?).map_err(|e| FfiError::failed("studio_error", e))?),
        "models.export_mobile_mesh_models" => val(export_pinned_models_for_mobile_companion(&PinnedArtifactStore::open(&ffi_params!(default params; data_dir: Option<PathBuf>).data_dir.unwrap_or_else(default_data_dir)))),
        "models.export_recipe_bundle" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, artifact_id: String, source_device_label: Option<String>); val(export_model_recipe_bundle(&PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)), &p.artifact_id, p.source_device_label.as_deref().unwrap_or("This device")).map_err(|e| FfiError::failed("studio_error", e))?) }
        "models.import_recipe_bundle" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, recipe_json: String); let mut store = PinnedArtifactStore::open(&p.data_dir.unwrap_or_else(default_data_dir)); let art = import_model_recipe_bundle(&mut store, &p.recipe_json).map_err(|e| FfiError::failed("studio_error", e))?; Ok(json!({ "artifact": art, "store": store.data })) }
        "models.owned_device_scope_from_account" => { let p = ffi_params!(params; profile: SecurityProfile, account: RegentsAccountSummary, #[serde(default)] selected_device_ids: Vec<String>); val(build_owned_device_scope_from_regents_account(p.profile, &p.account, &p.selected_device_ids).map_err(|e| FfiError::failed("studio_error", e))?) }
        "models.narrow_owned_device_scope" => { let p = ffi_params!(params; scope: OwnedDeviceScope, subset_device_ids: Vec<String>); val(narrow_owned_device_scope(&p.scope, &p.subset_device_ids)) }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

fn default_rmcp_ttl() -> u32 { 60 }
fn default_true_val() -> bool { true }

#[inline(never)]
fn dispatch_workspace_and_account(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Attachments, RAG, Archive, Inbox ----
        "attachments.extract_rtf" => Ok(json!({ "text": extract_rtf_text(&b64_decode(&ffi_params!(params; bytes_base64: String).bytes_base64)?).map_err(|e| FfiError::new("attachment_error", e))? })),
        "attachments.extract_docx" => Ok(json!({ "text": extract_docx_text(&b64_decode(&ffi_params!(params; bytes_base64: String).bytes_base64)?).map_err(|e| FfiError::new("attachment_error", e))? })),
        "attachments.extract_odt" => Ok(json!({ "text": extract_odt_text(&b64_decode(&ffi_params!(params; bytes_base64: String).bytes_base64)?).map_err(|e| FfiError::new("attachment_error", e))? })),
        "attachments.inspect_image" => {
            let p = ffi_params!(params; ext: String, bytes_base64: String);
            let (mime, (w, h), data_url) = inspect_image_attachment(&p.ext, &b64_decode(&p.bytes_base64)?).map_err(|e| FfiError::new("attachment_error", e))?;
            Ok(json!({ "mime": mime, "width": w, "height": h, "dataUrl": data_url }))
        }
        "rag.parse_markdown_metadata" => val(MarkdownNoteMetadata::parse(&ffi_params!(params; markdown: String).markdown)),
        "rag.is_allowed_file" => Ok(json!({ "allowed": is_allowed_rag_file(Path::new(&ffi_params!(params; path: String).path)) })),
        "rag.extract_safe_query_terms" => val(extract_safe_query_terms(&ffi_params!(params; query: String).query)),
        "rag.format_context_block" => {
            let p = ffi_params!(params; hits: Vec<RagHit>, max_chars: usize);
            Ok(json!({ "text": LocalFolderRagIndex::format_context_block(&p.hits, p.max_chars) }))
        }
        "library_archive.seal_intelligence_archive" => {
            let p = ffi_params!(params; bundle: IntelligenceBundle, password: String);
            let pass = Zeroizing::new(p.password);
            let bytes = Zeroizing::new(seal_intelligence_archive(&p.bundle, None, &pass).map_err(|e| FfiError::new("archive_error", e))?);
            Ok(json!({ "archiveBase64": b64_encode(&bytes) }))
        }
        "library_archive.open_archive_bytes" => {
            let p = ffi_params!(params; archive_base64: String, password: String);
            let (pass, bytes) = (Zeroizing::new(p.password), Zeroizing::new(b64_decode(&p.archive_base64)?));
            let opened = open_archive_bytes(&bytes, &pass).map_err(|e| FfiError::new("archive_error", e))?;
            Ok(json!({ "version": opened.version, "hasCollection": opened.collection.is_some(), "intelligence": opened.intelligence }))
        }
        "private_inbox.is_refused_secret_file" => Ok(json!({ "refused": is_refused_secret_file(Path::new(&ffi_params!(params; path: String).path)) })),
        "private_inbox.safe_library_slug" => Ok(json!({ "slug": safe_library_slug(&ffi_params!(params; title: String).title) })),

        // ---- Regents Account ----
        "regents_account.generate_pkce_pair" => {
            let (v, challenge) = generate_pkce_pair().map_err(|e| FfiError::failed("regents_error", e))?;
            Ok(json!({ "verifier": *v, "challenge": challenge }))
        }
        "regents_account.compute_pkce_s256_challenge" => Ok(json!({ "challenge": compute_pkce_s256_challenge(&ffi_params!(params; verifier: String).verifier) })),
        "regents_account.canonical_link_poll_message" => {
            let p = ffi_params!(params; link_id: String, pkce_verifier: String);
            Ok(json!({ "message": canonical_link_poll_message(&p.link_id, &p.pkce_verifier) }))
        }
        "regents_account.verify_link_poll_signature" => {
            let p = ffi_params!(params; public_key_b64: String, signature_b64: String, link_id: String, pkce_verifier: String);
            Ok(json!({ "valid": verify_link_poll_signature(&p.public_key_b64, &p.link_id, &p.pkce_verifier, &p.signature_b64) }))
        }
        "regents_account.assert_profile_allows" => match assert_profile_allows_regents_account(ffi_params!(params; profile: SecurityProfile).profile) {
            Ok(()) => Ok(json!({ "allowed": true })),
            Err(e) => Ok(json!({ "allowed": false, "reason": e.to_string() })),
        },
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_runtime(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Local Server, Failover, Neural PII, Decisions & KV Cache ----
        "local_server.is_loopback_url" => Ok(json!({ "loopback": is_loopback_url(&ffi_params!(params; url: String).url) })),
        "local_server.discover" => {
            let ms = ffi_params!(default params; timeout_ms: Option<u64>).timeout_ms.unwrap_or(600).clamp(100, 5000);
            val(ffi_runtime().block_on(discover_loopback_servers(Duration::from_millis(ms))))
        }
        "local_server.evaluate_targets" => {
            let p = ffi_params!(params; candidates: Vec<TargetEvidence>, requirements: ExecutionRequirements, now_unix: Option<u64>);
            let now = p.now_unix.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()));
            val(evaluate_target_candidates(&p.candidates, &p.requirements, now))
        }
        "failover.classify_outcome" => {
            let p = ffi_params!(params; route: DoorRoute, error_code: String, retry_after_secs: Option<u64>, #[serde(default)] accepted_paid_work: bool);
            val(classify_routing_outcome(p.route, &p.error_code, p.retry_after_secs, p.accepted_paid_work))
        }
        "failover.record_outcome" => {
            let p = ffi_params!(params; route: DoorRoute, model_id: Option<String>, failure: Option<String>, #[serde(default)] accepted_paid_work: bool);
            let mut h = shared_provider_health().lock().unwrap_or_else(|e| e.into_inner());
            h.record_for_model(p.route, p.model_id.as_deref(), p.failure.as_deref(), p.accepted_paid_work, Instant::now());
            Ok(json!({ "recorded": true }))
        }
        "failover.select_route" => {
            let p = ffi_params!(params; preset: SmartPrivatePreset, profile: SecurityProfile, prompt: Option<String>, #[serde(default)] local_ready: bool, ready_routes: Option<Vec<DoorRoute>>, decision_url: Option<String>);
            let health = shared_provider_health().lock().unwrap_or_else(|e| e.into_inner()).clone();
            let (engine, ready) = (DecisionEngine::new(p.decision_url), p.ready_routes);
            let (routes, decision) = ffi_runtime().block_on(select_auto_routes(&health, &engine, p.prompt.as_deref(), p.preset, p.profile, p.local_ready, |r| ready.as_ref().is_none_or(|l| l.contains(&r)), Instant::now()));
            Ok(json!({ "routes": routes, "decision": decision }))
        }
        "neural_pii.scan" => {
            let p = ffi_params!(params; text: String, model_dir: Option<PathBuf>, #[serde(default)] load_if_present: bool);
            let dir = p.model_dir.unwrap_or_else(|| default_data_dir().join("newmean-pii"));
            let mgr = Arc::clone(neural_pii_cache().lock().unwrap_or_else(|e| e.into_inner()).entry(dir.clone()).or_insert_with(|| Arc::new(NeuralPiiManager::new(dir))));
            if p.load_if_present { mgr.refresh_install_state(true); }
            let spans = mgr.detect_spans(&p.text).map_err(|e| FfiError::failed("neural_pii_error", e))?;
            let encoded: Vec<Value> = spans.into_iter().map(|s| json!({ "start": s.range.start, "end": s.range.end, "kind": s.kind, "text": p.text.get(s.range.clone()).unwrap_or("") })).collect();
            Ok(json!({ "spans": encoded, "status": mgr.snapshot() }))
        }
        "decisions.evaluate" => {
            let p = ffi_params!(params; #[serde(flatten)] request: DecisionRequest, local_url: Option<String>);
            val(ffi_runtime().block_on(DecisionEngine::new(p.local_url).evaluate(&p.request)))
        }
        "kv_cache.status" => {
            let p = ffi_params!(default params; dir: Option<PathBuf>, max_bytes: Option<u64>);
            val(get_or_open_kv_cache(p.dir.unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir())), p.max_bytes)?.status())
        }
        "kv_cache.shred_all" => {
            let dir = ffi_params!(default params; dir: Option<PathBuf>).dir.unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir()));
            Ok(json!({ "shredded": get_or_open_kv_cache(dir, None)?.shred_all().map_err(|e| FfiError::failed("kv_cache_error", e))? }))
        }
        "ai_profile.validate_snapshot" => val(parse_params::<AiProfileData>(params)?),
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[derive(serde::Deserialize)] #[serde(rename_all = "camelCase", default)]
struct CompatSettingsParams {
    prime_team_id: Option<String>, prime_show_gateway_models: bool,
    openrouter_require_zdr: bool, openrouter_allowed_hosts: Vec<String>, openrouter_attribution: bool,
    engy_require_zdr: bool, engy_allowed_regions: Vec<String>, engy_request_toploc: bool, chutes_e2ee_enabled: bool,
}
impl Default for CompatSettingsParams {
    fn default() -> Self { Self { prime_team_id: None, prime_show_gateway_models: true, openrouter_require_zdr: false, openrouter_allowed_hosts: Vec::new(), openrouter_attribution: false, engy_require_zdr: true, engy_allowed_regions: Vec::new(), engy_request_toploc: false, chutes_e2ee_enabled: false } }
}
impl CompatSettingsParams {
    fn into_route_settings(self) -> cloak_door::CloudRouteSettings {
        cloak_door::CloudRouteSettings { prime_team_id: self.prime_team_id, prime_show_gateway_models: self.prime_show_gateway_models, openrouter_require_zdr: self.openrouter_require_zdr, openrouter_allowed_hosts: self.openrouter_allowed_hosts, openrouter_attribution: self.openrouter_attribution, engy_require_zdr: self.engy_require_zdr, engy_allowed_regions: self.engy_allowed_regions, engy_request_toploc: self.engy_request_toploc, chutes_e2ee_enabled: self.chutes_e2ee_enabled, ..Default::default() }
    }
}

#[inline(never)]
fn dispatch_providers(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Cloud Provider Registry, Signed Catalog, Prime, OpenRouter & Task Grants ----
        "providers.list_definitions" => val(ProviderRegistry::bundled().list()),
        "providers.privacy_taxonomy" => val(ProviderRegistry::bundled().evaluate_taxonomy(&if params.is_null() { RuntimePrivacyContext::default() } else { parse_params(params)? })),
        "providers.privacy_matrix" => {
            let p = ffi_params!(params; provider_id: String, #[serde(default)] context: Option<RuntimePrivacyContext>);
            let reg = ProviderRegistry::bundled();
            let def = reg.get(&p.provider_id).ok_or_else(|| FfiError::invalid(format!("unknown provider '{}'", p.provider_id)))?;
            let modes = reg.evaluated_modes_for(&def.id, &p.context.unwrap_or_default());
            Ok(json!({ "providerId": def.id, "displayName": def.display_name, "privacyMatrix": def.privacy_matrix, "cancellationSemantics": def.cancellation_semantics, "supportedPlatforms": def.supported_platforms, "torSupport": def.tor_support, "modes": modes, "localSpendCapDisclaimer": (def.id == "prime_inference").then_some(PRIME_LOCAL_SPEND_CAP_DISCLAIMER) }))
        }
        "providers.compat_prepare_request" => {
            let p = ffi_params!(params; route: DoorRoute, suffix: String, method: String, body: Option<Value>, #[serde(flatten)] cfg: CompatSettingsParams);
            val(cloak_door::compat_prepare_request(p.route, &p.cfg.into_route_settings(), &p.suffix, &p.method, p.body).map_err(|e| FfiError::new(e.code, e.message))?)
        }
        "providers.compat_postprocess" => {
            let p = ffi_params!(params; route: DoorRoute, status: u16, #[serde(default)] is_models: bool, body_base64: String, #[serde(flatten)] cfg: CompatSettingsParams);
            let out = cloak_door::compat_postprocess(p.route, &p.cfg.into_route_settings(), p.status, p.is_models, &b64_decode(&p.body_base64)?).map_err(|e| FfiError::new(e.code, e.message))?;
            Ok(json!({ "bodyBase64": b64_encode(&out) }))
        }
        "providers.validate_url" => {
            let p = ffi_params!(params; provider_id: String, url: String);
            match ProviderRegistry::bundled().validate_url(&p.provider_id, &p.url) {
                Ok(_) => Ok(json!({ "allowed": true })),
                Err(e) => Ok(json!({ "allowed": false, "reason": e.to_string() })),
            }
        }
        "prime.parse_models" => {
            let p = ffi_params!(params; body: Option<String>, body_base64: Option<String>);
            let raw = match (p.body, p.body_base64) {
                (Some(s), _) => s.into_bytes(),
                (None, Some(b64)) => b64_decode(&b64)?,
                (None, None) => return Err(FfiError::invalid("provide body or bodyBase64")),
            };
            let cat = SignedCatalog::bundled();
            val(parse_prime_models(&raw, Some(&cat)).map_err(|e| FfiError::failed("prime_models_error", e))?)
        }
        "catalog.load_verified" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            let cat = p.data_dir.as_deref().map(CatalogStore::new).map(|s| s.load_verified()).unwrap_or_else(SignedCatalog::bundled);
            val(cat)
        }
        "catalog.verify_and_store" => {
            let p = ffi_params!(params; data_dir: PathBuf, catalog_json: String, signature_base64: String);
            let sig = b64_decode(&p.signature_base64)?;
            let cat = CatalogStore::new(&p.data_dir).verify_and_store(p.catalog_json.as_bytes(), &sig)
                .map_err(|e| FfiError::failed("catalog_error", e))?;
            val(cat)
        }
        "openrouter.zdr_status" => {
            let p = ffi_params!(params; zdr_requested: bool, safety_retention_disabled: Option<bool>);
            let status = cloak_door::OpenRouterZdrStatus::evaluate(p.zdr_requested, p.safety_retention_disabled);
            Ok(json!({ "status": status, "badge": status.badge() }))
        }
        "openrouter.start_pkce" => {
            let p = ffi_params!(params; callback_port: u16);
            let now = Utc::now();
            let sess = cloak_door::OpenRouterPkceSession::start(p.callback_port, now).map_err(|e| FfiError::failed("pkce_error", e))?;
            {
                let mut sessions = openrouter_pkce_sessions().lock().unwrap_or_else(|e| e.into_inner());
                sessions.retain(|_, s| s.expires_at > now);
                while sessions.len() >= MAX_OPENROUTER_PKCE_SESSIONS {
                    let Some(oldest) = sessions.iter().min_by_key(|(_, s)| s.expires_at).map(|(k, _)| k.clone()) else { break };
                    sessions.remove(&oldest);
                }
                sessions.insert(sess.state.clone(), sess.clone());
            }
            Ok(json!({ "authUrl": sess.auth_url, "callbackUrl": sess.callback_url, "state": sess.state, "challenge": sess.challenge, "expiresAt": sess.expires_at.to_rfc3339() }))
        }
        "openrouter.consume_pkce" => {
            let p = ffi_params!(params; state: String, code: String);
            let now = Utc::now();
            let sess = {
                let mut sessions = openrouter_pkce_sessions().lock().unwrap_or_else(|e| e.into_inner());
                sessions.retain(|_, s| s.expires_at > now);
                sessions.remove(&p.state)
            }.ok_or_else(|| FfiError::new("pkce_not_found", "Unknown or expired OpenRouter PKCE state."))?;
            let verified_code = sess.verify_callback(&p.state, &p.code, now).map_err(|e| FfiError::new("pkce_invalid", e))?;
            Ok(json!({ "exchangeBody": sess.exchange_request_body(&verified_code), "callbackUrl": sess.callback_url }))
        }
        "grants.evaluate" => {
            let p = ffi_params!(params; grant: TaskGrant, request: GrantEvaluationRequest, now: Option<String>);
            val(p.grant.evaluate(&p.request, parse_timestamp(p.now.as_deref())?))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_taskmarket(op: &str, params: Value) -> FfiResult {
    match op {
        "taskmarket.snapshot" | "taskmarket.export_wallet_entry" | "taskmarket.update_config"
        | "taskmarket.update_grant" | "taskmarket.pin_withdrawal" | "taskmarket.create_wallet"
        | "taskmarket.import_wallet" | "taskmarket.verify_withdrawal" | "taskmarket.browse_tasks"
        | "taskmarket.get_task" | "taskmarket.get_task_link" | "taskmarket.highlighted_tasks" | "taskmarket.list_submissions" | "taskmarket.get_submission_manifest"
        | "taskmarket.wallet_balance" | "taskmarket.create_isolated_workspace" | "taskmarket.recommend_model"
        | "taskmarket.record_outcome" | "taskmarket.match_playbook" | "taskmarket.export_lora_jsonl" => {
            dispatch_taskmarket_state_and_browse(op, params)
        }
        _ => dispatch_taskmarket_ops_and_companion(op, params),
    }
}

#[inline(never)]
fn dispatch_taskmarket_state_and_browse(op: &str, params: Value) -> FfiResult {
    let tm_err = |e: cloak_core::taskmarket::TaskmarketError| FfiError::failed("taskmarket_error", e);
    let open = |d: Option<PathBuf>| TaskmarketController::open(d.unwrap_or_else(default_data_dir)).map_err(tm_err);
    let open_with_ledger = |d: Option<PathBuf>, lp: Option<PathBuf>| {
        let dir = d.unwrap_or_else(default_data_dir);
        match lp { Some(p) => TaskmarketController::open_with_spend_ledger(dir, p), None => TaskmarketController::open(dir) }.map_err(tm_err)
    };
    match op {
        "taskmarket.snapshot" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, spend_ledger_path: Option<PathBuf>); val(open_with_ledger(p.data_dir, p.spend_ledger_path)?.snapshot()) }
        "taskmarket.export_wallet_entry" => val(open(ffi_params!(default params; data_dir: Option<PathBuf>).data_dir)?.export_wallet_vault_entry().map_err(tm_err)?),
        "taskmarket.update_config" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] patch: TaskmarketConfigPatch); let mut c = open(p.data_dir)?; c.update_config(p.patch).map_err(tm_err)?; val(c.snapshot()) }
        "taskmarket.update_grant" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] patch: DeviceGrantPatch); let mut c = open(p.data_dir)?; c.update_grant(p.patch).map_err(tm_err)?; val(c.snapshot()) }
        "taskmarket.pin_withdrawal" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, chain_id: u64, address: String); val(open(p.data_dir)?.pin_withdrawal(p.chain_id, p.address).map_err(tm_err)?) }
        "taskmarket.create_wallet" => { let mut c = open(ffi_params!(default params; data_dir: Option<PathBuf>).data_dir)?; val(if c.wallet_status().key_stored_in_vault { c.wallet_status() } else { c.create_dedicated_wallet().map_err(tm_err)? }) }
        "taskmarket.import_wallet" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, private_key_hex: String); val(open(p.data_dir)?.import_dedicated_wallet(p.private_key_hex).map_err(tm_err)?) }
        "taskmarket.verify_withdrawal" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, chain_id: u64, server_reported: Option<String>, caller_auth: Option<CallerAuth>);
            let c = open(p.data_dir)?;
            let res = match p.server_reported {
                Some(a) => c.verify_withdrawal(p.chain_id, Some(a.as_str())),
                None => { let adp = c.build_adapter(0).map_err(tm_err)?; ffi_runtime().block_on(c.verify_withdrawal_from_server(p.chain_id, adp.as_ref(), p.caller_auth.as_ref())) }
            };
            Ok(match res { Ok(pinned) => json!({ "verified": true, "pinnedAddress": pinned }), Err(e) => json!({ "verified": false, "reason": e.to_string() }) })
        }
        "taskmarket.browse_tasks" => {
            let mut p = ffi_params!(default params; data_dir: Option<PathBuf>, #[serde(default)] filter: TaskFilter, caller_auth: Option<CallerAuth>);
            let c = open(p.data_dir)?;
            if p.filter.chain_id.is_none() { p.filter.chain_id = Some(c.config.chain_id); }
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let adp = c.build_adapter(0).map_err(tm_err)?;
            let raw = ffi_runtime().block_on(adp.list_tasks(&p.filter, eff_auth.as_ref())).map_err(tm_err)?;
            Ok(json!({ "raw": raw, "tasks": parse_rich_task_list(&raw, Utc::now()) }))
        }
        "taskmarket.get_task" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, caller_auth: Option<CallerAuth>);
            let c = open(p.data_dir)?;
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let adp = c.build_adapter(0).map_err(tm_err)?;
            val(parse_rich_task_detail(&ffi_runtime().block_on(adp.get_task(&p.task_id, eff_auth.as_ref())).map_err(tm_err)?, Utc::now()))
        }
        "taskmarket.get_task_link" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, link: String, caller_auth: Option<CallerAuth>);
            let c = open(p.data_dir)?;
            val(parse_rich_task_detail(&ffi_runtime().block_on(c.get_task_by_link(&p.link, p.caller_auth.as_ref())).map_err(tm_err)?, Utc::now()))
        }
        "taskmarket.highlighted_tasks" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, caller_auth: Option<CallerAuth>);
            let c = open(p.data_dir)?;
            let raw = ffi_runtime().block_on(async { let mut out = Vec::new(); for link in HIGHLIGHTED_TASK_LINKS { out.push(c.get_task_by_link(link, p.caller_auth.as_ref()).await?); } Ok::<_, cloak_core::taskmarket::TaskmarketError>(Value::Array(out)) }).map_err(tm_err)?;
            Ok(json!({ "tasks": parse_rich_task_list(&raw, Utc::now()), "raw": raw }))
        }
        "taskmarket.list_submissions" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, caller_auth: Option<CallerAuth>);
            ffi_runtime().block_on(open(p.data_dir)?.list_submissions_and_verify(&p.task_id, p.caller_auth.as_ref())).map_err(tm_err)
        }
        "taskmarket.get_submission_manifest" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, submission_id: String, caller_auth: Option<CallerAuth>);
            ffi_runtime().block_on(open(p.data_dir)?.inspect_submission_manifest(&p.task_id, &p.submission_id, p.caller_auth.as_ref())).map_err(tm_err)
        }
        "taskmarket.wallet_balance" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, chain_id: Option<u64>, wallet_address: Option<String>, rpc_url: Option<String>);
            let c = open(p.data_dir)?;
            let addr = p.wallet_address.or_else(|| c.config.wallet.wallet_address.clone()).ok_or_else(|| FfiError::invalid("walletAddress is required"))?;
            val(ffi_runtime().block_on(fetch_wallet_balance_with_unix(
                p.chain_id.unwrap_or(c.config.chain_id),
                &addr,
                c.config.security_profile,
                c.config.tor_socks_port,
                c.config.tor_socks_unix_path.as_deref(),
                c.config.require_tor,
                p.rpc_url.as_deref(),
            )).map_err(tm_err)?)
        }
        "taskmarket.create_isolated_workspace" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task: Option<RichTaskDetail>, raw_task: Option<Value>, task_id: Option<String>, caller_auth: Option<CallerAuth>);
            let c = open(p.data_dir)?;
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let detail = if let Some(t) = p.task { t }
                else if let Some(r) = p.raw_task { parse_rich_task_detail(&r, Utc::now()) }
                else if let Some(tid) = p.task_id { parse_rich_task_detail(&ffi_runtime().block_on(c.build_adapter(0).map_err(tm_err)?.get_task(&tid, eff_auth.as_ref())).map_err(tm_err)?, Utc::now()) }
                else { return Err(FfiError::invalid("provide task, rawTask, or taskId")); };
            val(c.create_isolated_workspace(&detail).map_err(tm_err)?)
        }
        "taskmarket.recommend_model" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task: Option<RichTaskDetail>, raw_task: Option<Value>, host_ram_gib: Option<u64>, installed_models: Option<Vec<String>>);
            let detail = match (p.task, p.raw_task) { (Some(t), _) => t, (None, Some(r)) => parse_rich_task_detail(&r, Utc::now()), _ => return Err(FfiError::invalid("provide task or rawTask")) };
            let data_dir = p.data_dir.unwrap_or_else(default_data_dir);
            let inst = p.installed_models.unwrap_or_else(|| scan_installed_models(&default_models_dir(&data_dir), None).unwrap_or_default().into_iter().filter(|m| m.installed).map(|m| m.spec.id).collect());
            let pin_store = PinnedArtifactStore::open(&data_dir);
            val(cloak_core::recommend_model_for_task_with_flywheel(&detail, p.host_ram_gib.or_else(detect_system_memory_gib).unwrap_or(16), &inst, &pin_store, &data_dir.join("taskmarket")))
        }
        "taskmarket.record_outcome" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] req: RecordOutcomeRequest);
            let mut c = open(p.data_dir)?;
            Ok(json!({ "entry": c.record_task_outcome(p.req).map_err(tm_err)?, "leaderboard": c.model_leaderboard(), "playbookCount": c.playbook.len() }))
        }
        "taskmarket.match_playbook" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, category: String, #[serde(default)] tags: Vec<String>, limit: Option<usize>);
            let c = open(p.data_dir)?;
            Ok(json!({ "matches": c.match_playbook_examples(&p.category, &p.tags, p.limit.unwrap_or(5)), "leaderboard": c.model_leaderboard() }))
        }
        "taskmarket.export_lora_jsonl" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, output_path: PathBuf);
            Ok(json!({ "outputPath": p.output_path, "exportedCount": open(p.data_dir)?.export_lora_training_jsonl(&p.output_path).map_err(tm_err)? }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_taskmarket_ops_and_companion(op: &str, params: Value) -> FfiResult {
    let tm_err = |e: cloak_core::taskmarket::TaskmarketError| FfiError::failed("taskmarket_error", e);
    let open = |d: Option<PathBuf>| TaskmarketController::open(d.unwrap_or_else(default_data_dir)).map_err(tm_err);
    let open_with_ledger = |d: Option<PathBuf>, lp: Option<PathBuf>| {
        let dir = d.unwrap_or_else(default_data_dir);
        match lp { Some(p) => TaskmarketController::open_with_spend_ledger(dir, p), None => TaskmarketController::open(dir) }.map_err(tm_err)
    };
    match op {
        "taskmarket.prepare_op" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] req: PrepareOpRequest); val(open(p.data_dir)?.prepare_op(p.req).map_err(tm_err)?) }
        "taskmarket.approve_op" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, op_id: Uuid, artifact_id: Option<String>, #[serde(default)] biometric_verified: bool);
            val(open(p.data_dir)?.approve_op_with_biometric(p.op_id, p.artifact_id.as_deref(), p.biometric_verified).map_err(tm_err)?)
        }
        "taskmarket.execute_op" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, spend_ledger_path: Option<PathBuf>, op_id: Uuid, #[serde(default)] private_key_hex: Option<String>, caller_auth: Option<CallerAuth>, spend_policy: Option<SpendPolicy>);
            let mut c = open_with_ledger(p.data_dir, p.spend_ledger_path)?;
            let signer = match p.private_key_hex.filter(|k| !k.trim().is_empty()) {
                Some(raw) => { let key = Zeroizing::new(raw); EvmSecp256k1Signer::from_private_key_hex(key.to_string()).map_err(tm_err)? }
                None => c.load_vault_signer().map_err(tm_err)?.ok_or_else(|| FfiError::new("taskmarket_error", "No Taskmarket wallet configured in vault; create or import one first."))?,
            };
            let ceiling = c.journal.get(p.op_id).map(|o| o.approved_max_micro_usd).unwrap_or(0);
            let adp = c.build_adapter(ceiling).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.execute_op(p.op_id, adp.as_ref(), &signer, p.caller_auth.as_ref(), &p.spend_policy.unwrap_or_default())).map_err(tm_err)?)
        }
        "taskmarket.retry_op" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, spend_ledger_path: Option<PathBuf>, op_id: Uuid, caller_auth: Option<CallerAuth>);
            let mut c = open_with_ledger(p.data_dir, p.spend_ledger_path)?;
            let adp = c.build_adapter(c.journal.get(p.op_id).map(|o| o.approved_max_micro_usd).unwrap_or(0)).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.resume_operation(p.op_id, adp.as_ref(), p.caller_auth.as_ref())).map_err(tm_err)?)
        }
        "taskmarket.cancel_op" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, op_id: Uuid); val(open(p.data_dir)?.cancel_op(p.op_id).map_err(tm_err)?) }
        "taskmarket.legal_status" => { let c = open(ffi_params!(default params; data_dir: Option<PathBuf>).data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?; val(ffi_runtime().block_on(c.get_legal_status(adp.as_ref())).map_err(tm_err)?) }
        "taskmarket.legal_documents" => { let c = open(ffi_params!(default params; data_dir: Option<PathBuf>).data_dir)?; val(ffi_runtime().block_on(c.get_combined_legal_document_or_cache()).map_err(tm_err)?) }
        "taskmarket.base_transfer_tor" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, chain_id: Option<u64>, to: String, asset: String, amount_atomic: String, private_key_hex: Option<String>, gas_sponsor_private_key_hex: Option<String>, security_profile: Option<SecurityProfile>, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, rpc_url: Option<String>);
            let c = open(p.data_dir)?;
            let signer = match p.private_key_hex.filter(|k| !k.trim().is_empty()) { Some(raw) => EvmSecp256k1Signer::from_private_key_hex(Zeroizing::new(raw).to_string()).map_err(tm_err)?, None => c.load_vault_signer().map_err(tm_err)?.ok_or_else(|| FfiError::new("taskmarket_error", "No Taskmarket wallet sealed in vault."))? };
            if p.gas_sponsor_private_key_hex.as_deref().is_some_and(|k| !k.trim().is_empty()) {
                return Err(FfiError::invalid("Cross-wallet gas sponsorship is disabled to prevent linking Work, Cloud, and Private Funds addresses on-chain. Use the gasless Tor permit bridge or fund this wallet directly."));
            }
            val(ffi_runtime().block_on(cloak_core::send_base_transfer_over_tor_sponsored(&signer, None, p.chain_id.unwrap_or(cloak_core::TASKMARKET_BASE_CHAIN_ID), &p.to, &p.asset, &p.amount_atomic, p.security_profile.unwrap_or(c.config.security_profile), p.tor_socks_port.or(c.config.tor_socks_port), p.tor_socks_unix_path.as_deref().or(c.config.tor_socks_unix_path.as_deref()), p.rpc_url.as_deref())).map_err(tm_err)?)
        }
        "taskmarket.relay_base_permit_tor" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, to: String, destination_asset: Option<String>, amount_micro_usd: u64, private_key_hex: Option<String>, security_profile: Option<SecurityProfile>, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>);
            let c = open(p.data_dir)?;
            let signer = match p.private_key_hex.filter(|k| !k.trim().is_empty()) { Some(raw) => EvmSecp256k1Signer::from_private_key_hex(Zeroizing::new(raw).to_string()).map_err(tm_err)?, None => c.load_vault_signer().map_err(tm_err)?.ok_or_else(|| FfiError::new("taskmarket_error", "No Taskmarket wallet sealed in vault."))? };
            val(ffi_runtime().block_on(cloak_core::relay_base_usdc_permit_over_tor(&signer, &p.to, p.destination_asset.as_deref().unwrap_or("ETH"), p.amount_micro_usd, p.security_profile.unwrap_or(c.config.security_profile), p.tor_socks_port.or(c.config.tor_socks_port), p.tor_socks_unix_path.as_deref().or(c.config.tor_socks_unix_path.as_deref()), None)).map_err(tm_err)?)
        }
        "taskmarket.legal_challenge" => { let c = open(ffi_params!(default params; data_dir: Option<PathBuf>).data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?; val(ffi_runtime().block_on(c.request_legal_challenge(adp.as_ref())).map_err(tm_err)?) }
        "taskmarket.legal_accept" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(default)] confirmed_by_human: bool); let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?; val(ffi_runtime().block_on(c.accept_legal_bundle(adp.as_ref(), p.confirmed_by_human)).map_err(tm_err)?) }
        "taskmarket.action_queue" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, limit: Option<u32>, cursor: Option<String>, caller_auth: Option<CallerAuth>); let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?; ffi_runtime().block_on(c.get_action_queue(adp.as_ref(), p.limit.unwrap_or(20), p.cursor.as_deref(), p.caller_auth.as_ref())).map_err(tm_err) }
        "taskmarket.ack_notifications" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, #[serde(default)] ids: Vec<String>); let mut c = open(p.data_dir)?; let cleared = c.acknowledge_notifications(&p.ids).map_err(tm_err)?; Ok(json!({ "cleared": cleared, "snapshot": c.snapshot() })) }
        "taskmarket.terms_bounds" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, chain_id: Option<u64>); let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?; ffi_runtime().block_on(adp.terms_bounds(p.chain_id.or(Some(c.config.chain_id)))).map_err(tm_err) }
        "taskmarket.reset_corrupt_spend_ledger" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, spend_ledger_path: Option<PathBuf>, #[serde(default)] carry_forward_spent_today_micro_usd: u64); let mut c = open_with_ledger(p.data_dir, p.spend_ledger_path)?; c.acknowledge_and_reset_corrupt_spend_ledger(p.carry_forward_spent_today_micro_usd).map_err(tm_err)?; val(c.snapshot()) }
        "taskmarket.stage_and_check_artifact" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, source_path: PathBuf, file_name: String, mime_type: String, role: Option<String>, #[serde(default)] checks: Vec<TaskCheckSpec>, scrub_metadata: Option<bool>, #[serde(default)] private_corpus: Vec<[String; 2]>);
            let corpus: Vec<(String, String)> = p.private_corpus.into_iter().map(|[l, d]| (l, d)).collect();
            val(open(p.data_dir)?.stage_artifact_with_options(&p.task_id, &p.source_path, &p.file_name, &p.mime_type, p.role.as_deref().unwrap_or("final"), &p.checks, p.scrub_metadata.unwrap_or(true), &corpus).map_err(tm_err)?)
        }
        "taskmarket.poll_events" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, #[serde(default)] tracked_task_ids: Vec<String>, caller_auth: Option<CallerAuth>);
            let mut c = open(p.data_dir)?;
            let adp = c.build_adapter(0).map_err(tm_err)?;
            let added = ffi_runtime().block_on(c.poll_events(adp.as_ref(), &p.tracked_task_ids, p.caller_auth.as_ref())).map_err(tm_err)?;
            Ok(json!({ "added": added, "snapshot": c.snapshot() }))
        }
        "taskmarket.mcp_tools" => Ok(json!({ "tools": taskmarket_mcp_tool_definitions() })),
        "taskmarket.agent_config" => {
            let port = ffi_params!(default params; door_port: Option<u16>).door_port.unwrap_or(DEFAULT_DOOR_PORT);
            Ok(taskmarket_agent_config_snippet(port))
        }
        "taskmarket.mcp_call" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, name: String, #[serde(default)] arguments: Value, caller_label: Option<String>, #[serde(default)] is_remote: bool, security_profile: Option<SecurityProfile>, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, #[serde(default)] private_corpus: Vec<[String; 2]>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let ctx = cloak_core::TaskmarketMcpContext {
                caller_label: p.caller_label,
                is_remote: p.is_remote,
                runtime_sync: p.security_profile.map(|sp| (sp, p.tor_socks_port, p.tor_socks_unix_path)),
                private_corpus: p.private_corpus.into_iter().map(|[l, d]| (l, d)).collect(),
            };
            ffi_runtime().block_on(cloak_core::dispatch_taskmarket_mcp_tool_with_context(&dir, &p.name, &p.arguments, &ctx))
                .map_err(|(_st, code, msg)| FfiError::new(code, msg))
        }
        "taskmarket.register_margin_budget" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, reward_micro_usd: u64, margin_cap_bps: u16, harness_id: Option<String>);
            val(cloak_core::register_task_margin_budget(&p.data_dir.unwrap_or_else(default_data_dir), &p.task_id, p.reward_micro_usd, p.margin_cap_bps, p.harness_id.as_deref()).map_err(tm_err)?)
        }
        "taskmarket.check_margin_budget" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, estimated_micro_usd: u64);
            Ok(json!({ "check": cloak_core::check_task_margin_budget(&p.data_dir.unwrap_or_else(default_data_dir), &p.task_id, p.estimated_micro_usd) }))
        }
        "taskmarket.record_cloud_spend" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, spent_micro_usd: u64, harness_id: Option<String>);
            cloak_core::record_task_cloud_spend(&p.data_dir.unwrap_or_else(default_data_dir), &p.task_id, p.spent_micro_usd, p.harness_id.as_deref());
            Ok(json!({ "ok": true }))
        }
        "taskmarket.run_local_disclosure_review" => {
            let p = ffi_params!(params; base_url: String, model_id: String, draft_text: String, user_rule: String);
            val(ffi_runtime().block_on(cloak_core::run_local_disclosure_review(&p.base_url, &p.model_id, &p.draft_text, &p.user_rule)).map_err(tm_err)?)
        }
        "taskmarket.abstract_task" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(default)] private_corpus: Vec<[String; 2]>, #[serde(flatten)] input: cloak_core::CleanRoomAbstractInput);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let corpus: Vec<(String, String)> = p.private_corpus.into_iter().map(|[l, d]| (l, d)).collect();
            val(open(Some(dir.clone()))?.compile_clean_room(p.input, &dir, &corpus).map_err(tm_err)?)
        }
        "taskmarket.deabstract_submission" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] input: cloak_core::CleanRoomDeabstractInput);
            val(open(p.data_dir)?.deabstract_submission(p.input, false).map_err(tm_err)?)
        }
        "taskmarket.apply_reintegration" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, session_id: String, approved_manifest_sha256: String);
            val(open(p.data_dir)?.apply_clean_room_reintegration(&p.session_id, &p.approved_manifest_sha256).map_err(tm_err)?)
        }
        "taskmarket.register_holdout_suite" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, draft_id: Option<String>, task_id: Option<String>, pass_threshold_pct: Option<u8>, checks: Vec<cloak_core::HoldoutCheckItem>);
            val(open(p.data_dir)?.register_holdout_suite(p.draft_id, p.task_id, p.pass_threshold_pct.unwrap_or(100), p.checks).map_err(tm_err)?)
        }
        "taskmarket.draft_task_request" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, caller_label: Option<String>, #[serde(default)] private_corpus: Vec<[String; 2]>, #[serde(flatten)] input: cloak_core::DraftTaskRequestInput);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let corpus: Vec<(String, String)> = p.private_corpus.into_iter().map(|[l, d]| (l, d)).collect();
            val(open(Some(dir.clone()))?.draft_task_request(p.input, p.caller_label.as_deref(), false, &dir, &corpus).map_err(tm_err)?)
        }
        "taskmarket.prepare_create_task_from_draft" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, draft_id: String, fee_ceiling_micro_usd: Option<u64>, caller_label: Option<String>);
            val(open(p.data_dir)?.prepare_create_task_from_draft(&p.draft_id, p.fee_ceiling_micro_usd.unwrap_or(10_000), p.caller_label.as_deref()).map_err(tm_err)?)
        }
        "taskmarket.inspect_submission_quarantined" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, submission_id: String, #[serde(default)] checks: Vec<TaskCheckSpec>, caller_auth: Option<CallerAuth>);
            val(ffi_runtime().block_on(open(p.data_dir)?.inspect_submission_quarantined(&p.task_id, &p.submission_id, &p.checks, None, p.caller_auth.as_ref())).map_err(tm_err)?)
        }
        "taskmarket.prepare_lora_flywheel" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, category: String, base_model_id: Option<String>, model_weight_bytes: Option<u64>, host_ram_bytes: Option<u64>, resident_chat_bytes: Option<u64>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let ram = p.host_ram_bytes.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824));
            val(open(Some(dir.clone()))?.prepare_lora_flywheel(&dir, &p.category, p.base_model_id.as_deref(), p.model_weight_bytes.unwrap_or(4 * 1_073_741_824), ram, p.resident_chat_bytes.unwrap_or(0)).map_err(tm_err)?)
        }
        "taskmarket.promote_specialist_adapter" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] req: cloak_core::PromoteAdapterRequest);
            let (decision, adapter) = open(p.data_dir)?.promote_specialist_adapter(p.req).map_err(tm_err)?;
            Ok(json!({ "decision": decision, "promotedAdapter": adapter }))
        }
        "taskmarket.rollback_specialist_adapter" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, category: String);
            let rolled_back = open(p.data_dir)?.rollback_specialist_adapter(&p.category).map_err(tm_err)?;
            Ok(json!({ "rolledBack": rolled_back }))
        }
        "taskmarket.record_dead_end" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, caller_label: Option<String>, #[serde(flatten)] input: cloak_core::RecordDeadEndInput);
            val(open(p.data_dir)?.record_dead_end(p.input, p.caller_label.as_deref()).map_err(tm_err)?)
        }
        "taskmarket.search_playbooks" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, scope: Option<String>, query: Option<String>, #[serde(default)] tags: Vec<String>, limit: Option<usize>);
            val(open(p.data_dir)?.search_playbooks_and_dead_ends(p.scope.as_deref(), p.query.as_deref(), &p.tags, p.limit.unwrap_or(8)))
        }
        "taskmarket.dismiss_scout_alert" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, alert_id: String);
            Ok(json!({ "dismissed": open(p.data_dir)?.dismiss_scout_alert(&p.alert_id).map_err(tm_err)? }))
        }
        "taskmarket.evaluate_compute_arbitration" => {
            let input: cloak_core::ComputeArbiterInput = parse_params(params)?;
            val(cloak_core::evaluate_compute_arbitration(&input))
        }
        "taskmarket.classify_economy_route" => {
            let p = ffi_params!(params; request_json: String, security_profile: SecurityProfile, #[serde(default)] offline_enforced: bool, #[serde(default)] app_local_only: bool, #[serde(default)] local_available: bool, #[serde(default)] cloud_available: bool, local_serving_context: Option<u32>, #[serde(default = "default_true")] local_supports_vision: bool, #[serde(default = "default_true")] local_supports_tools: bool, #[serde(default)] prior_local_failures: u32, #[serde(default = "default_true")] task_margin_allows_cloud: bool);
            let econ_in = cloak_core::extract_economy_route_input(
                p.request_json.as_bytes(), p.security_profile, p.offline_enforced, p.app_local_only,
                p.local_available, p.cloud_available, p.local_serving_context, p.local_supports_vision,
                p.local_supports_tools, p.prior_local_failures, p.task_margin_allows_cloud,
            );
            val(cloak_core::classify_economy_turn(&econ_in))
        }
        "taskmarket.prepare_companion_approval" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, op_id: Uuid);
            Ok(json!({ "approval": open(p.data_dir)?.enqueue_companion_approval_for_op(p.op_id).map_err(tm_err)? }))
        }
        "taskmarket.companion_status" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, security_profile: Option<SecurityProfile>, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, active_model: Option<String>, #[serde(default)] paused_by_qos: bool);
            val(cloak_core::companion_taskmarket_status(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile.unwrap_or(SecurityProfile::LocalOnly), p.tor_socks_port, p.tor_socks_unix_path, p.active_model.as_deref(), p.paused_by_qos).map_err(tm_err)?)
        }
        "taskmarket.companion_control" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, action: Option<String>, auto_accept: Option<bool>, active_model: Option<String>, #[serde(default)] paused_by_qos: bool);
            val(cloak_core::companion_taskmarket_control(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile, p.tor_socks_port, p.tor_socks_unix_path, p.action.as_deref(), p.auto_accept, p.active_model.as_deref(), p.paused_by_qos).map_err(tm_err)?)
        }
        "taskmarket.companion_task_action" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, task_id: String, action: String, active_model: Option<String>, #[serde(default)] paused_by_qos: bool);
            val(cloak_core::companion_taskmarket_task_action(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile, p.tor_socks_port, p.tor_socks_unix_path, &p.task_id, &p.action, p.active_model.as_deref(), p.paused_by_qos).map_err(tm_err)?)
        }
        "taskmarket.companion_tasks" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, limit: Option<usize>, cursor: Option<String>);
            val(open(p.data_dir)?.companion_tasks_page(p.limit.unwrap_or(25), p.cursor.as_deref()))
        }
        "taskmarket.companion_resolve_approval" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, approval_id: String, decision: String, #[serde(default)] biometric_verified: bool, spend_policy: Option<SpendPolicy>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let pol = p.spend_policy.unwrap_or_default();
            Ok(json!({ "resolved": ffi_runtime().block_on(cloak_core::companion_resolve_taskmarket_approval(&dir, &p.approval_id, &p.decision, p.biometric_verified, &pol)).map_err(tm_err)? }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

fn default_lora_rank() -> u32 { 16 }
fn default_one_u32() -> u32 { 1 }
fn default_quant_bits() -> u8 { 4 }

#[inline(never)]
fn dispatch_orbio(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Full Orbio Suite (OAuth 2.1, Incognito Private Text, Gateway, Tools, Infra) ----
        "orbio.status" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, profile: Option<SecurityProfile>, tor_socks_proxy: Option<String>);
            val(get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy).suite_status(p.profile.unwrap_or(SecurityProfile::PrivateCloud)))
        }
        "orbio.start_oauth" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, redirect_uri: String, #[serde(default)] extra_scopes: Vec<String>);
            let svc = get_or_open_orbio(p.data_dir);
            val(ffi_runtime().block_on(svc.start_oauth(p.profile, &p.redirect_uri, &p.extra_scopes)).map_err(orbio_err)?)
        }
        "orbio.complete_oauth" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, state: String, code: String, iss: Option<String>, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            val(ffi_runtime().block_on(svc.complete_oauth(p.profile, &p.state, &p.code, p.iss.as_deref(), p.via_tor)).map_err(orbio_err)?)
        }
        "orbio.refresh_key_info" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            val(ffi_runtime().block_on(svc.refresh_key_info(p.profile, p.via_tor)).map_err(orbio_err)?)
        }
        "orbio.disconnect_local" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            let svc = get_or_open_orbio(p.data_dir);
            ffi_runtime().block_on(svc.disconnect_local()).map_err(orbio_err)?;
            Ok(json!({ "disconnected": true }))
        }
        "orbio.revoke_upstream" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            let revoked = ffi_runtime().block_on(svc.revoke_upstream(p.profile, p.via_tor)).map_err(orbio_err)?;
            Ok(json!({ "revoked": revoked }))
        }
        "orbio.list_private_models" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            val(ffi_runtime().block_on(svc.list_private_models(p.profile, p.via_tor)).map_err(orbio_err)?)
        }
        "orbio.list_gateway_models" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            val(ffi_runtime().block_on(svc.list_gateway_models(p.profile, p.via_tor)).map_err(orbio_err)?)
        }
        "orbio.doctor" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, provider: OrbioServingProvider, model: String, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            ffi_runtime().block_on(svc.doctor(p.profile, p.provider, &p.model, p.via_tor)).map_err(orbio_err)
        }
        "orbio.run_private_text" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, request: OrbioPrivateTextRequest, spend_policy: Option<SpendPolicy>, tor_socks_proxy: Option<String>, #[serde(default)] skip_inner_spend_ledger: bool);
            let dir = p.data_dir.clone().unwrap_or_else(default_data_dir);
            let svc = get_or_open_orbio_with_tor(Some(dir.clone()), p.tor_socks_proxy);
            let pol = p.spend_policy.unwrap_or_default();
            if p.skip_inner_spend_ledger {
                let noop = cloak_core::orbio::NoopOrbioSpendSink;
                val(ffi_runtime().block_on(svc.run_private_text_with_sink(p.profile, &p.request, &pol, &noop, |_| {})).map_err(orbio_err)?)
            } else {
                let ledger = get_or_open_orbio_spend_ledger(&dir);
                val(ffi_runtime().block_on(svc.run_private_text_with_sink(p.profile, &p.request, &pol, ledger.as_ref(), |_| {})).map_err(orbio_err)?)
            }
        }
        "orbio.cancel" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, operation_id: Option<Uuid>);
            let svc = get_or_open_orbio(p.data_dir);
            let cancelled = match p.operation_id {
                Some(id) => svc.cancel_operation(id),
                None => svc.cancel_all_active() > 0,
            };
            Ok(json!({ "cancelled": cancelled }))
        }
        "orbio.list_tools" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            val(ffi_runtime().block_on(svc.list_tools(p.profile, p.via_tor)).map_err(orbio_err)?)
        }
        "orbio.call_tool" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, request: OrbioToolCallRequest, spend_policy: Option<SpendPolicy>, tor_socks_proxy: Option<String>);
            let dir = p.data_dir.clone().unwrap_or_else(default_data_dir);
            let svc = get_or_open_orbio_with_tor(Some(dir.clone()), p.tor_socks_proxy);
            let ledger = get_or_open_orbio_spend_ledger(&dir);
            let pol = p.spend_policy.unwrap_or_default();
            val(ffi_runtime().block_on(svc.call_tool_with_sink(p.profile, &p.request, &pol, ledger.as_ref())).map_err(orbio_err)?)
        }
        "orbio.list_infra_tools" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            val(ffi_runtime().block_on(svc.list_infra_tools(p.profile, p.via_tor)).map_err(orbio_err)?)
        }
        "orbio.call_infra" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, request: OrbioInfraCallRequest, spend_policy: Option<SpendPolicy>, tor_socks_proxy: Option<String>);
            let dir = p.data_dir.clone().unwrap_or_else(default_data_dir);
            let svc = get_or_open_orbio_with_tor(Some(dir.clone()), p.tor_socks_proxy);
            let ledger = get_or_open_orbio_spend_ledger(&dir);
            let pol = p.spend_policy.unwrap_or_default();
            val(ffi_runtime().block_on(svc.call_infra_tool_with_sink(p.profile, &p.request, &pol, ledger.as_ref())).map_err(orbio_err)?)
        }
        "orbio.recent_receipts" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            val(get_or_open_orbio(p.data_dir).recent_receipts())
        }
        "orbio.validate_incognito_request" => {
            let p = ffi_params!(params; body: Value);
            let (prompt, max_tokens) = validate_incognito_openai_compat_request(&p.body).map_err(orbio_err)?;
            Ok(json!({ "valid": true, "prompt": prompt, "maxTokens": max_tokens }))
        }
        "orbio.gateway_access_token" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            let tok = ffi_runtime().block_on(svc.oauth().access_token(p.profile, p.via_tor, Utc::now())).map_err(orbio_err)?;
            Ok(json!({ "accessToken": tok.as_str() }))
        }
        "orbio.gateway_http" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, method: String, suffix: String, body_base64: Option<String>, #[serde(default)] via_tor: bool, tor_socks_proxy: Option<String>);
            let svc = get_or_open_orbio_with_tor(p.data_dir, p.tor_socks_proxy);
            let body_bytes = match p.body_base64 {
                Some(ref b64) => Some(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).map_err(|e| FfiError::new("invalid_body", e.to_string()))?),
                None => None,
            };
            let bytes = ffi_runtime().block_on(svc.gateway_http(p.profile, &p.method, &p.suffix, body_bytes.as_deref(), p.via_tor)).map_err(orbio_err)?;
            Ok(json!({ "bodyBase64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes) }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_opengradient(op: &str, params: Value) -> FfiResult {
    let og_err = |e: OpenGradientError| FfiError::new(e.code(), e.to_string());
    let data_dir = params
        .get("dataDir")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir);
    let tor = params.get("torSocksProxy").and_then(Value::as_str).map(str::to_string);
    // Fail-closed default: missing or malformed profile defaults strictly to LocalOnly.
    let profile: SecurityProfile = params
        .get("profile")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(SecurityProfile::LocalOnly);
    let via_tor = params.get("viaTor").and_then(Value::as_bool).unwrap_or(false);
    let updates_tor = matches!(
        op,
        "opengradient.status"
            | "opengradient.list_active_tees"
            | "opengradient.opg_status"
            | "opengradient.opg_approve_permit2"
            | "opengradient.doctor"
            | "opengradient.run_private_chat"
            | "opengradient.run_verified_chat"
    );
    let svc = if updates_tor {
        cloak_door::providers::shared_opengradient_service(data_dir.clone(), tor)
    } else {
        cloak_door::providers::shared_opengradient_service_existing_tor(data_dir.clone())
    };

    match op {
        "opengradient.status" => {
            let wallet_addr = params.get("walletAddress").and_then(Value::as_str).map(str::to_string);
            val(svc.suite_status(profile, wallet_addr))
        }
        "opengradient.set_api_key" => {
            let key = params.get("apiKey").and_then(Value::as_str).map(str::to_string);
            svc.set_api_key(key).map_err(og_err)?;
            val(svc.suite_status(profile, None))
        }
        "opengradient.disconnect" => {
            svc.disconnect().map_err(og_err)?;
            Ok(json!({ "disconnected": true }))
        }
        "opengradient.cli_auth_url" => {
            let port = params.get("callbackPort").and_then(Value::as_u64).unwrap_or(17661) as u16;
            Ok(json!({ "authUrl": OpenGradientService::build_cli_auth_url(port), "callbackPort": port }))
        }
        "opengradient.start_cli_auth" => {
            if profile != SecurityProfile::PrivateCloud {
                return Err(FfiError::new("profile_blocked", profile.refusal_message("OpenGradient")));
            }
            let port = params.get("callbackPort").and_then(Value::as_u64).unwrap_or(17661) as u16;
            if let Some(prev) = opengradient_cli_auth_task().lock().unwrap_or_else(|e| e.into_inner()).take() {
                prev.abort();
            }
            let (bound_port, auth_url) = ffi_runtime().block_on(async {
                tokio::task::yield_now().await;
                let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                    Ok(l) => l,
                    Err(_) if port != 0 => {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        tokio::net::TcpListener::bind(("127.0.0.1", port))
                            .await
                            .map_err(|e| FfiError::failed("cli_auth_bind", format!("Could not listen on 127.0.0.1:{port} for OpenGradient sign-in: {e}")))?
                    }
                    Err(e) => return Err(FfiError::failed("cli_auth_bind", format!("Could not listen on 127.0.0.1:{port} for OpenGradient sign-in: {e}"))),
                };
                let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
                let auth_url = OpenGradientService::build_cli_auth_url(bound_port);
                let svc_bg = Arc::clone(&svc);
                let handle = tokio::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(120), accept_opengradient_cli_auth(listener, svc_bg)).await;
                });
                *opengradient_cli_auth_task().lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
                Ok::<_, FfiError>((bound_port, auth_url))
            })?;
            Ok(json!({ "authUrl": auth_url, "callbackPort": bound_port }))
        }
        "opengradient.ingest_cli_auth" => {
            let bundle = params.get("bundle").unwrap_or(&params);
            svc.ingest_cli_auth_bundle(bundle).map_err(og_err)?;
            val(svc.suite_status(profile, None))
        }
        "opengradient.list_models" => val(svc.list_models()),
        "opengradient.list_active_tees" => {
            let list = ffi_runtime().block_on(svc.list_active_tees(profile, via_tor)).map_err(og_err)?;
            val(list)
        }
        "opengradient.set_pcr_pin" => {
            let pin = params.get("pcrHash").and_then(Value::as_str).map(str::to_string);
            val(svc.set_pcr_pin(pin).map_err(og_err)?)
        }
        "opengradient.set_settlement_mode" => {
            let raw = params.get("settlementMode").and_then(Value::as_str).unwrap_or("private");
            let mode = OpenGradientSettlementMode::parse(raw).ok_or_else(|| FfiError::invalid(format!("invalid settlementMode '{raw}'")))?;
            val(svc.set_settlement_mode(mode).map_err(og_err)?)
        }
        "opengradient.set_relay_url" => {
            let raw = params.get("relayUrl").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("relayUrl is required"))?;
            val(svc.set_relay_url(raw).map_err(og_err)?)
        }
        "opengradient.opg_status" => {
            let addr = params.get("address").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("address is required"))?;
            val(ffi_runtime().block_on(svc.opg_wallet_status(profile, addr, via_tor)).map_err(og_err)?)
        }
        "opengradient.opg_approve_permit2" => {
            let addr = params.get("address").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("address is required"))?;
            let key = Zeroizing::new(params.get("privateKeyHex").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("privateKeyHex is required"))?.to_string());
            let cap = params.get("opgCap").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("opgCap is required"))?;
            ffi_runtime().block_on(svc.approve_opg_permit2(profile, &key, addr, cap, via_tor)).map_err(og_err)
        }
        "opengradient.doctor" => {
            let wallet_addr = params.get("walletAddress").and_then(Value::as_str);
            ffi_runtime().block_on(svc.doctor(profile, wallet_addr, via_tor)).map_err(og_err)
        }
        "opengradient.run_private_chat" => {
            let body = params.get("body").cloned().ok_or_else(|| FfiError::invalid("body JSON is required"))?;
            let policy: SpendPolicy = params.get("spendPolicy").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
            let skip_inner = params.get("skipInnerSpendLedger").and_then(Value::as_bool).unwrap_or(false);
            let ledger = (!skip_inner).then(|| crate::handles::shared_spend_ledger(data_dir.join("wallet").join("spend-receipts.json"), 10_000));
            let sink = ledger.as_deref().map(|l| l as &dyn cloak_core::opengradient::service::OpenGradientSpendSink);
            let res = ffi_runtime().block_on(svc.run_private_ohttp(profile, &body, via_tor, &policy, sink)).map_err(og_err)?;
            val(res)
        }
        "opengradient.run_verified_chat" => {
            let body = params.get("body").cloned().ok_or_else(|| FfiError::invalid("body JSON is required"))?;
            let addr = params.get("walletAddress").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("walletAddress is required"))?;
            let key = Zeroizing::new(params.get("privateKeyHex").and_then(Value::as_str).ok_or_else(|| FfiError::invalid("privateKeyHex is required"))?.to_string());
            let sm = params.get("settlementMode").and_then(Value::as_str).and_then(OpenGradientSettlementMode::parse);
            let policy: SpendPolicy = params.get("spendPolicy").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
            let skip_inner = params.get("skipInnerSpendLedger").and_then(Value::as_bool).unwrap_or(false);
            let ledger = (!skip_inner).then(|| crate::handles::shared_spend_ledger(data_dir.join("wallet").join("spend-receipts.json"), 10_000));
            let sink = ledger.as_deref().map(|l| l as &dyn cloak_core::opengradient::service::OpenGradientSpendSink);
            let res = ffi_runtime().block_on(svc.run_verified_x402(profile, &body, &key, addr, sm, via_tor, &policy, sink)).map_err(og_err)?;
            val(res)
        }
        "opengradient.recent_receipts" => val(svc.recent_receipts()),
        "opengradient.clear_payment_guard" => {
            svc.clear_expired_or_reconciled_guard();
            Ok(json!({ "cleared": true }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported opengradient op: {op}"))),
    }
}
