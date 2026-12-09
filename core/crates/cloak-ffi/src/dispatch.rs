//! Stateless domain dispatchers for `cloak_ffi_invoke`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::ai_profile::AiProfileData;
use cloak_core::attachments::{
    extract_docx_text, extract_odt_text, extract_rtf_text, inspect_image_attachment,
};
use cloak_core::bridge::{
    BridgeAsset, ChainBalanceInputs, ChainBalanceSummary, CrossRailBridgePolicy, RelayBridgeQuote,
    is_valid_relay_request_id,
};
use cloak_core::cloud_usage::{
    ActivityRangeFilter, CloudActivityEvent, CloudSpendAnalytics, VeniceAccountStatus,
    build_cloud_spend_analytics, compute_tray_credit_glance, csv_formula_safe,
    estimate_approx_tokens, estimate_cloud_cost, format_cloud_activity_csv,
    format_cloud_activity_json,
};
use cloak_core::diagnostics::{redact_and_truncate_line, redact_diagnostic_text};
use cloak_core::encrypted_kv_cache::{
    DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, KvCacheKeyMode,
};
use cloak_core::firewall::{FirewallLevel, FirewallPreset, FirewallSettingsSnapshot};
use cloak_core::firewall_demo::run_secret_firewall_demo;
use cloak_core::gguf::parse_gguf_header_path;
use cloak_core::library_archive::{
    IntelligenceBundle, open_archive_bytes, seal_intelligence_archive,
};
use cloak_core::mcp_firewall::{MCPFirewallEngine, MCPFirewallPolicy};
use cloak_core::models::{
    DEFAULT_HUGGINGFACE_BASE_URL, ModelDownloadProgress, ModelFileSpec,
    PARALLEL_DOWNLOAD_THRESHOLD_BYTES, RewordingTier, check_model_updates,
    default_models_dir, default_user_overrides_path, delete_model_preserving_shared_sidecars, detect_gpu_backend,
    detect_system_memory_gib, download_files_with_cancel, find_curated_model, is_safe_model_id,
    load_curated_catalog, load_user_model_overrides, local_weight_search_roots,
    recommended_for_hardware, reuse_cached_model_file, rewording_model_for_tier,
    scan_installed_models,
};
use cloak_core::neural_pii::{NeuralPiiManager, NeuralSpanDetector};
use cloak_core::privacy_shield::{PrivacyShield, PrivacyShieldPolicy};
use cloak_core::private_inbox::{is_refused_secret_file, safe_library_slug};
use cloak_core::rag::{
    LocalFolderRagIndex, MarkdownNoteMetadata, RagHit, extract_safe_query_terms,
    is_allowed_rag_file,
};
use cloak_core::regents_account::{
    assert_profile_allows_regents_account, canonical_link_poll_message,
    compute_pkce_s256_challenge, generate_pkce_pair, verify_link_poll_signature,
};
use cloak_core::scrub_engine::ScrubEngine;
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::spend_guard::{
    CloudSpendSummary, SpendPolicy, SpendReceipt, export_spend_receipts_csv,
    export_spend_receipts_json, format_diem, format_micro_usd, parse_usd_to_micro,
    summarize_spend_receipts,
};
use cloak_core::surplus::{
    SurplusChatPolicy, SurplusEip3009Transfer, SurplusPaymentResponse, SurplusPaymentScheme,
    SurplusPermit2Transfer, SurplusProviderCatalog, SurplusRouteObjective, SurplusTurnReceipt,
    SurplusX402Terms, build_surplus_chat_headers, build_surplus_model_id, eip3009_signing_digest,
    encode_exact_payment_signature_header, encode_permit2_payment_signature_header,
    filter_surplus_request_headers, is_allowed_surplus_url, permit2_signing_digest,
    recover_eth_signer, sign_eip3009_exact, sign_permit2_upto, surplus_chat_completions_path,
    validate_permit2_approval_cap,
};
use cloak_core::taskmarket::{
    CallerAuth, DeviceGrantPatch, EvmSecp256k1Signer, PrepareOpRequest, RecordOutcomeRequest,
    RichTaskDetail, TaskCheckSpec, TaskFilter, TaskmarketConfigPatch, TaskmarketController,
    fetch_wallet_balance_with_unix, parse_rich_task_detail, parse_rich_task_list,
    recommend_model_for_task,
};
use cloak_core::trust_bundle::{
    AttestationSummary, BuildPosture, ReceiptBundle, ReceiptEntry, formal_verification_catalog,
    sha256_hex, verify_receipt_bundle_bytes, verify_receipt_bundle_file,
};
use cloak_core::vault::{
    VaultEntry, WalletRecoveryVault, derive_evm_address_from_key, is_valid_evm_address,
};
use cloak_core::state::SmartPrivatePreset;
use cloak_core::storage::default_data_dir;
use cloak_core::{AgentAutoWirer, DetectedCodingTool, LocalToolDetector, TargetShell};
use cloak_door::anthropic::AnthropicBridge;
use cloak_door::decisions::{DecisionEngine, DecisionRequest};
use cloak_door::failover::{ProviderHealth, select_auto_routes};
use cloak_door::local_server::{discover_loopback_servers, is_loopback_url};
use cloak_door::responses::ResponsesBridge;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{FfiError, FfiResult, b64_decode, b64_encode, parse_params, parse_timestamp};

fn ffi_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("cloak-ffi tokio runtime"))
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadTaskSnapshot { task_id: String, model_id: String, status: String, progress: Option<ModelDownloadProgress>, error: Option<String> }
struct DownloadTaskEntry { cancel: Arc<AtomicBool>, snapshot: Mutex<DownloadTaskSnapshot> }
fn download_tasks() -> &'static Mutex<HashMap<String, Arc<DownloadTaskEntry>>> {
    static T: OnceLock<Mutex<HashMap<String, Arc<DownloadTaskEntry>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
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

fn val<T: serde::Serialize>(v: T) -> FfiResult {
    serde_json::to_value(v).map_err(|e| FfiError::failed("serialize", e))
}

pub fn dispatch(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Privacy Shield ----
        "privacy_shield.strip_invisible" => {
            #[derive(Deserialize)]
            struct P { text: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "text": PrivacyShield::strip_invisible_smuggling_chars(&p.text) }))
        }
        "privacy_shield.detect_secrets" => {
            #[derive(Deserialize)]
            struct P { text: String }
            let p: P = parse_params(params)?;
            val(PrivacyShield::detect_secrets(&p.text))
        }
        "privacy_shield.scrub_secrets" => {
            #[derive(Deserialize)]
            struct P { text: String }
            let p: P = parse_params(params)?;
            let (scrubbed, count) = PrivacyShield::scrub_secrets(&p.text);
            Ok(json!({ "text": scrubbed, "count": count }))
        }
        "privacy_shield.scan_request_json" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            val(PrivacyShield::scan_request_json_for_secrets(&bytes))
        }
        "privacy_shield.secret_blocked_message" => {
            #[derive(Deserialize)]
            struct P { kinds: Vec<String> }
            let p: P = parse_params(params)?;
            Ok(json!({ "message": PrivacyShield::secret_blocked_message(&p.kinds) }))
        }
        "privacy_shield.scrub_request_json" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            match PrivacyShield::scrub_secrets_in_request_json(&bytes) {
                Some((out, count)) => Ok(json!({ "bodyBase64": b64_encode(&out), "count": count })),
                None => Ok(Value::Null),
            }
        }
        "privacy_shield.parse_private_terms" => {
            #[derive(Deserialize)]
            struct P { raw: String }
            let p: P = parse_params(params)?;
            val(PrivacyShieldPolicy::parse_private_terms(&p.raw))
        }
        "privacy_shield.run_demo" => val(run_secret_firewall_demo()),

        // ---- Firewall ----
        "firewall.detect_level" => {
            #[derive(Deserialize)]
            struct P { snapshot: FirewallSettingsSnapshot }
            let p: P = parse_params(params)?;
            val(FirewallLevel::detect(&p.snapshot))
        }
        "firewall.apply_preset" => {
            #[derive(Deserialize)]
            struct P { preset: FirewallPreset, current: FirewallSettingsSnapshot }
            let p: P = parse_params(params)?;
            val(FirewallLevel::applying(p.preset, &p.current))
        }
        "firewall.custom_highlights" => {
            #[derive(Deserialize)]
            struct P { snapshot: FirewallSettingsSnapshot }
            let p: P = parse_params(params)?;
            val(FirewallLevel::custom_highlights(&p.snapshot))
        }

        // ---- Security Profile ----
        "security_profile.evaluate" => {
            #[derive(Deserialize)]
            struct P { profile: SecurityProfile, route: Option<DoorRoute> }
            let p: P = parse_params(params)?;
            Ok(json!({
                "allowsAnyCloud": p.profile.allows_any_cloud(),
                "allowsNear": p.profile.allows_near(),
                "allowsTokenInference": p.profile.allows_token_inference(),
                "allowsZkapi": p.profile.allows_zkapi(),
                "enforcesTorAndCover": p.profile.enforces_tor_and_cover(),
                "enforcesPromptRewriting": p.profile.enforces_prompt_rewriting(),
                "routeAllowed": p.route.map(|r| p.profile.allows_route(r)),
                "routeRefusal": p.route.and_then(|r| p.profile.route_refusal(r)),
            }))
        }

        // ---- Scrub Engine ----
        "scrub_engine.scan_lines" => {
            #[derive(Deserialize)]
            struct P { text: String, filename: String }
            let p: P = parse_params(params)?;
            val(ScrubEngine::scan_lines(&p.text, &p.filename))
        }
        "scrub_engine.scan_unified_diff" => {
            #[derive(Deserialize)]
            struct P { diff: String }
            let p: P = parse_params(params)?;
            val(ScrubEngine::scan_unified_diff(&p.diff))
        }
        "scrub_engine.scrub_text" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                text: String,
                mask_entities: bool,
                #[serde(default)]
                private_terms: Vec<String>,
            }
            let p: P = parse_params(params)?;
            val(ScrubEngine::scrub_text(&p.text, p.mask_entities, &p.private_terms))
        }
        "scrub_engine.install_git_hook" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { repo_root: PathBuf, cloak_bin: Option<String> }
            let p: P = parse_params(params)?;
            let out = ScrubEngine::install_git_pre_commit_hook(
                &p.repo_root,
                p.cloak_bin.as_deref().unwrap_or("cloak"),
            )
            .map_err(|e| FfiError::failed("scrub_error", e))?;
            val(out)
        }
        "scrub_engine.uninstall_git_hook" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { repo_root: PathBuf }
            let p: P = parse_params(params)?;
            let removed = ScrubEngine::uninstall_git_pre_commit_hook(&p.repo_root)
                .map_err(|e| FfiError::failed("scrub_error", e))?;
            Ok(json!({ "removed": removed }))
        }

        // ---- Vault ----
        "vault.seal" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                entries: Vec<VaultEntry>,
                passphrase: String,
                rounds: Option<u32>,
                exported_at: Option<String>,
            }
            let mut p: P = parse_params(params)?;
            let passphrase = Zeroizing::new(std::mem::take(&mut p.passphrase));
            let ts = parse_timestamp(p.exported_at.as_deref())?;
            let res = WalletRecoveryVault::seal(
                &p.entries,
                &passphrase,
                p.rounds.unwrap_or(WalletRecoveryVault::DEFAULT_ROUNDS),
                ts,
            );
            for entry in &mut p.entries {
                entry.private_key_hex.zeroize();
            }
            let bytes = Zeroizing::new(res.map_err(|e| FfiError::failed("vault_error", e))?);
            Ok(json!({ "vaultBase64": b64_encode(&bytes) }))
        }
        "vault.open" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { vault_base64: String, passphrase: String }
            let p: P = parse_params(params)?;
            let passphrase = Zeroizing::new(p.passphrase);
            let bytes = Zeroizing::new(b64_decode(&p.vault_base64)?);
            let mut payload = WalletRecoveryVault::open(&bytes, &passphrase)
                .map_err(|e| FfiError::failed("vault_error", e))?;
            let out = val(&payload);
            for entry in &mut payload.entries {
                entry.private_key_hex.zeroize();
            }
            out
        }
        "vault.is_valid_evm_address" => {
            #[derive(Deserialize)]
            struct P { address: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "valid": is_valid_evm_address(&p.address) }))
        }
        "vault.derive_evm_address" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { private_key_hex: String }
            let p: P = parse_params(params)?;
            let key_hex = Zeroizing::new(p.private_key_hex);
            let clean = key_hex.trim().trim_start_matches("0x");
            let raw = Zeroizing::new(hex::decode(clean).map_err(|e| FfiError::invalid(format!("invalid hex: {e}")))?);
            let mut key: [u8; 32] = raw.as_slice().try_into().map_err(|_| FfiError::invalid("key must be 32 bytes"))?;
            let address = derive_evm_address_from_key(&key)
                .ok_or_else(|| FfiError::invalid("invalid secp256k1 private key"));
            key.zeroize();
            Ok(json!({ "address": address? }))
        }

        // ---- Spend Guard Stateless Helpers ----
        "spend.format_micro_usd" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { micro_usd: u64 }
            let p: P = parse_params(params)?;
            Ok(json!({ "formatted": format_micro_usd(p.micro_usd) }))
        }
        "spend.parse_usd_to_micro" => {
            #[derive(Deserialize)]
            struct P { input: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "microUsd": parse_usd_to_micro(&p.input) }))
        }
        "spend.format_diem" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { micro_units: u64 }
            let p: P = parse_params(params)?;
            Ok(json!({ "formatted": format_diem(p.micro_units) }))
        }
        "spend.summarize_receipts" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                receipts: Vec<SpendReceipt>,
                timeframe: Option<String>,
                provider_filter: Option<String>,
                now: Option<String>,
            }
            let p: P = parse_params(params)?;
            let now = parse_timestamp(p.now.as_deref())?;
            val(summarize_spend_receipts(
                &p.receipts,
                p.timeframe.as_deref().unwrap_or("30d"),
                p.provider_filter.as_deref().unwrap_or("all"),
                now,
            ))
        }
        "spend.export_csv" => {
            #[derive(Deserialize)]
            struct P { summary: CloudSpendSummary }
            let p: P = parse_params(params)?;
            Ok(json!({ "csv": export_spend_receipts_csv(&p.summary) }))
        }
        "spend.export_json" => {
            #[derive(Deserialize)]
            struct P { summary: CloudSpendSummary }
            let p: P = parse_params(params)?;
            let bytes = export_spend_receipts_json(&p.summary)
                .map_err(|e| FfiError::failed("serialize", e))?;
            Ok(json!({ "json": String::from_utf8_lossy(&bytes) }))
        }

        // ---- Cross-Rail Bridge ----
        "bridge.parse_atomic_amount" => {
            #[derive(Deserialize)]
            struct P { asset: BridgeAsset, input: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "atomic": p.asset.parse_atomic_amount(&p.input) }))
        }
        "bridge.parse_stablecoin_micros" => {
            #[derive(Deserialize)]
            struct P { asset: BridgeAsset, input: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "micros": p.asset.parse_stablecoin_micros(&p.input) }))
        }
        "bridge.valid_destinations" => {
            #[derive(Deserialize)]
            struct P { asset: BridgeAsset }
            let p: P = parse_params(params)?;
            val(p.asset.valid_destinations())
        }
        "bridge.validate_quote" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                profile: SecurityProfile,
                spend_policy: SpendPolicy,
                origin: BridgeAsset,
                destination: BridgeAsset,
                recipient: String,
                quote: RelayBridgeQuote,
            }
            let p: P = parse_params(params)?;
            match CrossRailBridgePolicy::validate(
                p.profile, &p.spend_policy, p.origin, p.destination, &p.recipient, &p.quote,
            ) {
                Ok(()) => Ok(json!({ "valid": true })),
                Err(v) => Ok(json!({ "valid": false, "violation": v.to_string() })),
            }
        }
        "bridge.privacy_notice" => {
            #[derive(Deserialize)]
            struct P { origin: BridgeAsset, destination: BridgeAsset }
            let p: P = parse_params(params)?;
            Ok(json!({ "notice": CrossRailBridgePolicy::privacy_notice(p.origin, p.destination) }))
        }
        "bridge.circle_alternative_note" => {
            #[derive(Deserialize)]
            struct P { origin: BridgeAsset, destination: BridgeAsset }
            let p: P = parse_params(params)?;
            Ok(json!({ "note": CrossRailBridgePolicy::circle_alternative_note(p.origin, p.destination) }))
        }
        "bridge.is_valid_relay_request_id" => {
            #[derive(Deserialize)]
            struct P { id: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "valid": is_valid_relay_request_id(&p.id) }))
        }
        "bridge.chain_balance_summary" => {
            #[derive(Deserialize)]
            struct P { inputs: ChainBalanceInputs }
            let p: P = parse_params(params)?;
            val(ChainBalanceSummary::compute(&p.inputs))
        }
        "bridge.format_usd_2dp" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { micro_usd: u64 }
            let p: P = parse_params(params)?;
            Ok(json!({ "formatted": ChainBalanceSummary::format_usd_2dp(p.micro_usd) }))
        }
        "bridge.format_eth_gwei" => {
            #[derive(Deserialize)]
            struct P { gwei: u64 }
            let p: P = parse_params(params)?;
            Ok(json!({ "formatted": ChainBalanceSummary::format_eth_gwei(p.gwei) }))
        }

        // ---- Surplus x402 ----
        "surplus.validate_policy" => {
            #[derive(Deserialize)]
            struct P {
                policy: SurplusChatPolicy,
                profile: SecurityProfile,
                catalog: Option<SurplusProviderCatalog>,
            }
            let p: P = parse_params(params)?;
            p.policy
                .validate(p.profile, p.catalog.as_ref())
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "valid": true }))
        }
        "surplus.chat_completions_path" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { require_zdr: bool, min_discount_pct: Option<u8> }
            let p: P = parse_params(params)?;
            let path = surplus_chat_completions_path(p.require_zdr, p.min_discount_pct)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "path": path }))
        }
        "surplus.build_chat_headers" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                require_zdr: bool,
                route_objective: SurplusRouteObjective,
                min_discount_pct: Option<u8>,
                api_key: Option<String>,
                payment_signature: Option<String>,
            }
            let p: P = parse_params(params)?;
            val(build_surplus_chat_headers(
                p.require_zdr,
                p.route_objective,
                p.min_discount_pct,
                p.api_key.as_deref(),
                p.payment_signature.as_deref(),
            ))
        }
        "surplus.build_model_id" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { model: String, require_zdr: bool, min_discount_pct: Option<u8> }
            let p: P = parse_params(params)?;
            let id = build_surplus_model_id(&p.model, p.require_zdr, p.min_discount_pct)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "modelId": id }))
        }
        "surplus.is_allowed_url" => {
            #[derive(Deserialize)]
            struct P { url: String }
            let p: P = parse_params(params)?;
            match is_allowed_surplus_url(&p.url) {
                Ok(u) => Ok(json!({ "allowed": true, "normalized": u.to_string() })),
                Err(e) => Ok(json!({ "allowed": false, "reason": e.to_string() })),
            }
        }
        "surplus.filter_request_headers" => {
            #[derive(Deserialize)]
            struct P { headers: BTreeMap<String, String> }
            let p: P = parse_params(params)?;
            val(filter_surplus_request_headers(&p.headers))
        }
        "surplus.parse_challenge" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                headers: BTreeMap<String, String>,
                body_base64: Option<String>,
                prefer_upto: bool,
            }
            let p: P = parse_params(params)?;
            let body = match p.body_base64.as_deref() {
                Some(b) => b64_decode(b)?,
                None => Vec::new(),
            };
            let terms = SurplusX402Terms::parse_challenge(&p.headers, &body, p.prefer_upto)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            val(terms)
        }
        "surplus.enforce_budget" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                terms: SurplusX402Terms,
                max_turn_micro_usd: u64,
                spend_policy: Option<SpendPolicy>,
            }
            let p: P = parse_params(params)?;
            p.terms
                .enforce_budget(p.max_turn_micro_usd, p.spend_policy.as_ref())
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "allowed": true }))
        }
        "surplus.validate_permit2_approval_cap" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { amount_micro_usd: u64, #[serde(default)] payment_uncertain: bool }
            let p: P = parse_params(params)?;
            validate_permit2_approval_cap(p.amount_micro_usd, p.payment_uncertain)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "valid": true }))
        }
        "surplus.eip3009_signing_digest" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { transfer: SurplusEip3009Transfer, token_name: String, token_version: String }
            let p: P = parse_params(params)?;
            let d = eip3009_signing_digest(&p.transfer, &p.token_name, &p.token_version)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "digestHex": format!("0x{}", hex::encode(d)) }))
        }
        "surplus.permit2_signing_digest" => {
            #[derive(Deserialize)]
            struct P { transfer: SurplusPermit2Transfer }
            let p: P = parse_params(params)?;
            let d = permit2_signing_digest(&p.transfer)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "digestHex": format!("0x{}", hex::encode(d)) }))
        }
        "surplus.sign_eip3009_exact" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                private_key_hex: String,
                transfer: SurplusEip3009Transfer,
                token_name: String,
                token_version: String,
            }
            let p: P = parse_params(params)?;
            let key = Zeroizing::new(p.private_key_hex);
            let sig = sign_eip3009_exact(&key, &p.transfer, &p.token_name, &p.token_version)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "signatureHex": sig }))
        }
        "surplus.sign_permit2_upto" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { private_key_hex: String, transfer: SurplusPermit2Transfer }
            let p: P = parse_params(params)?;
            let key = Zeroizing::new(p.private_key_hex);
            let sig = sign_permit2_upto(&key, &p.transfer)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "signatureHex": sig }))
        }
        "surplus.encode_exact_header" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                terms: SurplusX402Terms,
                transfer: SurplusEip3009Transfer,
                signature_hex: String,
            }
            let p: P = parse_params(params)?;
            let hdr = encode_exact_payment_signature_header(&p.transfer, &p.signature_hex, &p.terms)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "header": hdr }))
        }
        "surplus.encode_permit2_header" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                terms: SurplusX402Terms,
                transfer: SurplusPermit2Transfer,
                signature_hex: String,
            }
            let p: P = parse_params(params)?;
            let hdr =
                encode_permit2_payment_signature_header(&p.transfer, &p.signature_hex, &p.terms)
                    .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "header": hdr }))
        }
        "surplus.parse_payment_response" => {
            #[derive(Deserialize)]
            struct P { headers: BTreeMap<String, String> }
            let p: P = parse_params(params)?;
            val(SurplusPaymentResponse::parse_headers(&p.headers))
        }
        "surplus.receipt_from_headers" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                requested_model: Option<String>,
                headers: BTreeMap<String, String>,
                payment_scheme: Option<SurplusPaymentScheme>,
            }
            let p: P = parse_params(params)?;
            val(SurplusTurnReceipt::from_headers(
                p.requested_model.as_deref(),
                &p.headers,
                p.payment_scheme,
            ))
        }
        "surplus.recover_eth_signer" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { digest_hex: String, signature_hex: String }
            let p: P = parse_params(params)?;
            let raw = hex::decode(p.digest_hex.trim().trim_start_matches("0x"))
                .map_err(|e| FfiError::invalid(format!("invalid digest hex: {e}")))?;
            let digest: [u8; 32] =
                raw.try_into().map_err(|_| FfiError::invalid("digest must be 32 bytes"))?;
            let signer = recover_eth_signer(&digest, &p.signature_hex)
                .map_err(|e| FfiError::failed("surplus_error", e))?;
            Ok(json!({ "signer": signer }))
        }

        // ---- Trust Bundle ----
        "trust_bundle.build" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                entries: Vec<ReceiptEntry>,
                build: BuildPosture,
                tee_attestation: Option<AttestationSummary>,
                exported_at: Option<String>,
            }
            let p: P = parse_params(params)?;
            let ts = parse_timestamp(p.exported_at.as_deref())?;
            let bundle = ReceiptBundle::build(p.entries, p.build, p.tee_attestation, ts)
                .map_err(|e| FfiError::failed("trust_bundle_error", e))?;
            let pretty = bundle
                .to_mac_pretty_json()
                .map_err(|e| FfiError::failed("trust_bundle_error", e))?;
            Ok(json!({
                "bundle": bundle,
                "prettyJson": String::from_utf8_lossy(&pretty),
            }))
        }
        "trust_bundle.verify_bytes" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { bytes_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.bytes_base64)?;
            val(verify_receipt_bundle_bytes(&bytes))
        }
        "trust_bundle.verify_file" => {
            #[derive(Deserialize)]
            struct P { path: PathBuf }
            let p: P = parse_params(params)?;
            val(verify_receipt_bundle_file(&p.path))
        }
        "trust_bundle.formal_catalog" => val(formal_verification_catalog()),
        "trust_bundle.sha256_hex" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { bytes_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.bytes_base64)?;
            Ok(json!({ "sha256": sha256_hex(&bytes) }))
        }

        // ---- Cloud Usage & Analytics ----
        "cloud_usage.estimate_tokens" => {
            #[derive(Deserialize)]
            struct P { messages: Vec<String> }
            let p: P = parse_params(params)?;
            Ok(json!({ "tokens": estimate_approx_tokens(&p.messages) }))
        }
        "cloud_usage.estimate_cost" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                route: DoorRoute,
                model: String,
                messages: Vec<String>,
                input_usd_per_mtok: Option<f64>,
                output_usd_per_mtok: Option<f64>,
                funding_source_label: String,
                available_capacity_note: Option<String>,
                #[serde(default)]
                is_capacity_warning: bool,
            }
            let p: P = parse_params(params)?;
            val(estimate_cloud_cost(
                p.route,
                &p.model,
                &p.messages,
                p.input_usd_per_mtok,
                p.output_usd_per_mtok,
                p.funding_source_label,
                p.available_capacity_note,
                p.is_capacity_warning,
            ))
        }
        "cloud_usage.build_analytics" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                events: Vec<CloudActivityEvent>,
                range: ActivityRangeFilter,
                provider_filter: Option<String>,
                now: Option<String>,
            }
            let p: P = parse_params(params)?;
            let now = parse_timestamp(p.now.as_deref())?;
            val(build_cloud_spend_analytics(
                &p.events,
                p.range,
                p.provider_filter.as_deref(),
                now,
            ))
        }
        "cloud_usage.csv_formula_safe" => {
            #[derive(Deserialize)]
            struct P { raw: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "safe": csv_formula_safe(&p.raw) }))
        }
        "cloud_usage.format_activity_csv" => {
            #[derive(Deserialize)]
            struct P { events: Vec<CloudActivityEvent> }
            let p: P = parse_params(params)?;
            Ok(json!({ "csv": format_cloud_activity_csv(&p.events) }))
        }
        "cloud_usage.format_activity_json" => {
            #[derive(Deserialize)]
            struct P { analytics: CloudSpendAnalytics }
            let p: P = parse_params(params)?;
            let out = format_cloud_activity_json(&p.analytics)
                .map_err(|e| FfiError::failed("serialize", e))?;
            Ok(json!({ "json": out }))
        }
        "cloud_usage.compute_tray_credit_glance" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                deposit_expires_unix: Option<u64>,
                venice_account: Option<VeniceAccountStatus>,
                now_unix: u64,
            }
            let p: P = parse_params(params)?;
            val(compute_tray_credit_glance(
                p.deposit_expires_unix,
                p.venice_account.as_ref(),
                p.now_unix,
            ))
        }
        "cloud_usage.parse_venice_rate_limits" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String, via_tor: bool }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            val(VeniceAccountStatus::parse_rate_limits_body(&bytes, p.via_tor))
        }

        // ---- Coding Agents ----
        "agents.detect_installed" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                home: PathBuf,
                base_url: String,
                openai_base_url: String,
                search_dirs: Option<Vec<PathBuf>>,
                #[serde(default = "default_true")]
                check_app_bundles: bool,
            }
            fn default_true() -> bool { true }
            let p: P = parse_params(params)?;
            val(LocalToolDetector::detect_installed(
                &p.home,
                &p.base_url,
                &p.openai_base_url,
                p.search_dirs.as_deref(),
                p.check_app_bundles,
            ))
        }
        "agents.is_wired" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { tool_id: String, base_url: String, openai_base_url: String, home: PathBuf }
            let p: P = parse_params(params)?;
            Ok(json!({
                "wired": AgentAutoWirer::is_wired(&p.tool_id, &p.base_url, &p.openai_base_url, &p.home)
            }))
        }
        "agents.wired_api_key" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { tool_id: String, home: PathBuf }
            let p: P = parse_params(params)?;
            Ok(json!({ "apiKey": AgentAutoWirer::wired_api_key(&p.tool_id, &p.home) }))
        }
        "agents.wire" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                tool: DetectedCodingTool,
                api_key: String,
                base_url: String,
                openai_base_url: String,
                home: PathBuf,
                backup_dir: Option<PathBuf>,
                shell: Option<TargetShell>,
            }
            let p: P = parse_params(params)?;
            let outcome = match p.shell {
                Some(sh) => AgentAutoWirer::wire_with_shell(
                    &p.tool, &p.base_url, &p.openai_base_url, &p.api_key, &p.home,
                    p.backup_dir.as_deref(), sh,
                ),
                None => AgentAutoWirer::wire(
                    &p.tool, &p.base_url, &p.openai_base_url, &p.api_key, &p.home,
                    p.backup_dir.as_deref(),
                ),
            }
            .map_err(|e| FfiError::failed("agent_error", e))?;
            val(outcome)
        }
        "agents.unwire" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { tool_id: String, home: PathBuf, backup_dir: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let changed = AgentAutoWirer::unwire(&p.tool_id, &p.home, p.backup_dir.as_deref())
                .map_err(|e| FfiError::failed("agent_error", e))?;
            Ok(json!({ "changed": changed }))
        }
        "agents.supports_native_context_mcp" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { tool_id: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "supported": AgentAutoWirer::supports_native_context_mcp(&p.tool_id) }))
        }
        "agents.is_context_mcp_wired" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { tool_id: String, context_mcp_url: String, home: PathBuf }
            let p: P = parse_params(params)?;
            Ok(json!({ "wired": AgentAutoWirer::is_context_mcp_wired(&p.tool_id, &p.context_mcp_url, &p.home) }))
        }
        "agents.wire_context_mcp" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                tool_id: String,
                tool_name: String,
                context_mcp_url: String,
                api_key: String,
                home: PathBuf,
                backup_dir: Option<PathBuf>,
            }
            let p: P = parse_params(params)?;
            let api_key = Zeroizing::new(p.api_key);
            let out = AgentAutoWirer::wire_context_mcp(
                &p.tool_id, &p.tool_name, &p.context_mcp_url, &api_key, &p.home, p.backup_dir.as_deref(),
            )
            .map_err(|e| FfiError::failed("agent_error", e))?;
            val(out)
        }
        "agents.unwire_context_mcp" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { tool_id: String, home: PathBuf, backup_dir: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let changed = AgentAutoWirer::unwire_context_mcp(&p.tool_id, &p.home, p.backup_dir.as_deref())
                .map_err(|e| FfiError::failed("agent_error", e))?;
            Ok(json!({ "changed": changed }))
        }

        // ---- MCP Firewall Stateless Helpers ----
        "mcp_firewall.tokenize_tool_name" => {
            #[derive(Deserialize)]
            struct P { name: String }
            let p: P = parse_params(params)?;
            val(MCPFirewallPolicy::tokenize_tool_name(&p.name))
        }
        "mcp_firewall.is_likely_mutating_tool" => {
            #[derive(Deserialize)]
            struct P { name: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "mutating": MCPFirewallPolicy::is_likely_mutating_tool(&p.name) }))
        }
        "mcp_firewall.config_snippet" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                cloak_path: String,
                server_name: String,
                upstream_command: Vec<String>,
                #[serde(default)]
                policy_flags: Vec<String>,
            }
            let p: P = parse_params(params)?;
            Ok(json!({
                "snippet": MCPFirewallEngine::config_snippet(
                    &p.cloak_path, &p.server_name, &p.upstream_command, &p.policy_flags
                )
            }))
        }

        // ---- Anthropic Bridge ----
        "anthropic.translate_request" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            let out = AnthropicBridge::translate_request(&bytes)
                .map_err(|e| FfiError::new("anthropic_error", e.message))?;
            Ok(json!({
                "openaiBase64": b64_encode(&out.openai_bytes),
                "requestedModel": out.requested_model,
                "streaming": out.streaming,
            }))
        }
        "anthropic.count_tokens" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            let tokens = AnthropicBridge::count_tokens(&bytes)
                .map_err(|e| FfiError::new("anthropic_error", e.message))?;
            Ok(json!({ "inputTokens": tokens }))
        }
        "anthropic.translate_response" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { completion_base64: String, requested_model: String, streaming: bool }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.completion_base64)?;
            let (content_type, body) =
                AnthropicBridge::translate_response(&bytes, &p.requested_model, p.streaming)
                    .map_err(|e| FfiError::new("anthropic_error", e.message))?;
            Ok(json!({ "contentType": content_type, "bodyBase64": b64_encode(&body) }))
        }

        // ---- OpenAI Responses API Bridge ----
        "responses.translate_request" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { body_base64: String }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.body_base64)?;
            let out = ResponsesBridge::translate_request(&bytes)
                .map_err(|e| FfiError::new("responses_error", e.message))?;
            Ok(json!({
                "openaiBase64": b64_encode(&out.openai_bytes),
                "requestedModel": out.requested_model,
                "streaming": out.streaming,
            }))
        }
        "responses.translate_response" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { completion_base64: String, requested_model: String, streaming: bool }
            let p: P = parse_params(params)?;
            let bytes = b64_decode(&p.completion_base64)?;
            let (content_type, body) =
                ResponsesBridge::translate_response(&bytes, &p.requested_model, p.streaming)
                    .map_err(|e| FfiError::new("responses_error", e.message))?;
            Ok(json!({ "contentType": content_type, "bodyBase64": b64_encode(&body) }))
        }

        // ---- Diagnostics ----
        "diagnostics.redact_text" => {
            #[derive(Deserialize)]
            struct P { raw: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "redacted": redact_diagnostic_text(&p.raw) }))
        }
        "diagnostics.redact_and_truncate_line" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { line: String, max_chars: usize }
            let p: P = parse_params(params)?;
            Ok(json!({ "redacted": redact_and_truncate_line(&p.line, p.max_chars) }))
        }

        // ---- Models ----
        "models.load_catalog" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { override_path: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let specs = load_curated_catalog(p.override_path.as_deref())
                .map_err(|e| FfiError::failed("model_error", e))?;
            val(specs)
        }
        "models.rewording_model" => {
            #[derive(Deserialize, Default)]
            struct P { tier: Option<RewordingTier> }
            let p: P = parse_params(params)?;
            let spec = rewording_model_for_tier(p.tier.unwrap_or(RewordingTier::Standard))
                .map_err(|e| FfiError::failed("model_error", e))?;
            val(spec)
        }
        "models.scan_installed" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { models_dir: PathBuf, override_path: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let statuses = scan_installed_models(&p.models_dir, p.override_path.as_deref())
                .map_err(|e| FfiError::failed("model_error", e))?;
            val(statuses)
        }
        "models.is_safe_model_id" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { model_id: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "safe": is_safe_model_id(&p.model_id) }))
        }
        "models.detect_gpu_backend" => val(detect_gpu_backend()),
        "models.detect_system_memory_gib" => Ok(json!({ "gib": detect_system_memory_gib() })),
        "gguf.inspect" => {
            #[derive(Deserialize)] struct P { path: PathBuf }
            val(parse_gguf_header_path(&parse_params::<P>(params)?.path).map_err(|e| FfiError::failed("gguf_error", e))?)
        }
        "models.recommended" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P { ram_bytes: u64, engine_build: Option<u32>, override_path: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let cat = load_curated_catalog(p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?;
            val(recommended_for_hardware(&cat, p.ram_bytes, p.engine_build.unwrap_or(u32::MAX)))
        }
        "models.user_overrides" => {
            #[derive(Deserialize, Default)] struct P { path: Option<PathBuf> }
            val(load_user_model_overrides(&parse_params::<P>(params)?.path.unwrap_or_else(default_user_overrides_path)))
        }
        "models.cache_reuse" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P { file: ModelFileSpec, dest: PathBuf, roots: Option<Vec<PathBuf>>, models_dir: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let roots = p.roots.unwrap_or_else(|| local_weight_search_roots(p.models_dir.as_deref().unwrap_or_else(|| Path::new("."))));
            Ok(json!({ "reused": reuse_cached_model_file(&p.file, &p.dest, &roots) }))
        }
        "models.check_updates" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P { profile: SecurityProfile, models_dir: PathBuf, base_url: Option<String>, override_path: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let inst = scan_installed_models(&p.models_dir, p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?;
            let base = p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into());
            val(ffi_runtime().block_on(check_model_updates(p.profile, &inst, &base)).map_err(|e| FfiError::failed("model_update_error", e))?)
        }
        "models.delete_preserving_shared" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P { models_dir: PathBuf, model_id: String, override_path: Option<PathBuf> }
            let p: P = parse_params(params)?;
            let cat = load_curated_catalog(p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?;
            val(delete_model_preserving_shared_sidecars(&p.models_dir, &p.model_id, &cat).map_err(|e| FfiError::failed("model_error", e))?)
        }
        "models.download_start" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P {
                models_dir: PathBuf, model_id: String, files: Option<Vec<ModelFileSpec>>,
                base_url: Option<String>, reuse_roots: Option<Vec<PathBuf>>,
                parallel_threshold: Option<u64>, override_path: Option<PathBuf>,
            }
            let p: P = parse_params(params)?;
            if !is_safe_model_id(&p.model_id) { return Err(FfiError::invalid(format!("unsafe model_id '{}'", p.model_id))); }
            let files = match p.files {
                Some(f) => f,
                None => find_curated_model(&p.model_id, p.override_path.as_deref()).map_err(|e| FfiError::failed("model_error", e))?.files,
            };
            let (total_bytes, task_id, cancel) = (files.iter().map(|f| f.size).sum::<u64>(), Uuid::new_v4().to_string(), Arc::new(AtomicBool::new(false)));
            let entry = Arc::new(DownloadTaskEntry {
                cancel: Arc::clone(&cancel),
                snapshot: Mutex::new(DownloadTaskSnapshot { task_id: task_id.clone(), model_id: p.model_id.clone(), status: "running".into(), progress: None, error: None }),
            });
            download_tasks().lock().unwrap_or_else(|e| e.into_inner()).insert(task_id.clone(), Arc::clone(&entry));
            let (base, roots, threshold, mid, mdir) = (
                p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()),
                p.reuse_roots.unwrap_or_else(|| local_weight_search_roots(&p.models_dir)),
                p.parallel_threshold.unwrap_or(PARALLEL_DOWNLOAD_THRESHOLD_BYTES),
                p.model_id.clone(), p.models_dir,
            );
            ffi_runtime().spawn(async move {
                let cb_entry = Arc::clone(&entry);
                let res = download_files_with_cancel(&mdir, &mid, &files, &base, &roots, threshold, Some(cancel), move |prog| {
                    if let Ok(mut s) = cb_entry.snapshot.lock() { s.progress = Some(prog); }
                }).await;
                if let Ok(mut s) = entry.snapshot.lock() {
                    match res {
                        Ok(()) => s.status = "completed".into(),
                        Err(cloak_core::ModelError::Cancelled) => s.status = "cancelled".into(),
                        Err(e) => { s.status = "failed".into(); s.error = Some(e.to_string()); }
                    }
                }
            });
            Ok(json!({ "taskId": task_id, "modelId": p.model_id, "totalBytes": total_bytes }))
        }
        "models.download_progress" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { task_id: String }
            let p: P = parse_params(params)?;
            let e = download_tasks().lock().unwrap_or_else(|e| e.into_inner()).get(&p.task_id).cloned()
                .ok_or_else(|| FfiError::new("not_found", format!("download task '{}' not found", p.task_id)))?;
            val(e.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone())
        }
        "models.download_cancel" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { task_id: String }
            let p: P = parse_params(params)?;
            let cancelled = download_tasks().lock().unwrap_or_else(|e| e.into_inner()).get(&p.task_id).is_some_and(|e| { e.cancel.store(true, Ordering::Relaxed); true });
            Ok(json!({ "cancelled": cancelled }))
        }

        // ---- Attachments ----
        "attachments.extract_rtf" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { bytes_base64: String }
            let p: P = parse_params(params)?;
            let text = extract_rtf_text(&b64_decode(&p.bytes_base64)?)
                .map_err(|e| FfiError::new("attachment_error", e))?;
            Ok(json!({ "text": text }))
        }
        "attachments.extract_docx" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { bytes_base64: String }
            let p: P = parse_params(params)?;
            let text = extract_docx_text(&b64_decode(&p.bytes_base64)?)
                .map_err(|e| FfiError::new("attachment_error", e))?;
            Ok(json!({ "text": text }))
        }
        "attachments.extract_odt" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { bytes_base64: String }
            let p: P = parse_params(params)?;
            let text = extract_odt_text(&b64_decode(&p.bytes_base64)?)
                .map_err(|e| FfiError::new("attachment_error", e))?;
            Ok(json!({ "text": text }))
        }
        "attachments.inspect_image" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { ext: String, bytes_base64: String }
            let p: P = parse_params(params)?;
            let (mime, (width, height), data_url) =
                inspect_image_attachment(&p.ext, &b64_decode(&p.bytes_base64)?)
                    .map_err(|e| FfiError::new("attachment_error", e))?;
            Ok(json!({ "mime": mime, "width": width, "height": height, "dataUrl": data_url }))
        }

        // ---- RAG Stateless Helpers ----
        "rag.parse_markdown_metadata" => {
            #[derive(Deserialize)]
            struct P { markdown: String }
            let p: P = parse_params(params)?;
            val(MarkdownNoteMetadata::parse(&p.markdown))
        }
        "rag.is_allowed_file" => {
            #[derive(Deserialize)]
            struct P { path: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "allowed": is_allowed_rag_file(Path::new(&p.path)) }))
        }
        "rag.extract_safe_query_terms" => {
            #[derive(Deserialize)]
            struct P { query: String }
            let p: P = parse_params(params)?;
            val(extract_safe_query_terms(&p.query))
        }
        "rag.format_context_block" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { hits: Vec<RagHit>, max_chars: usize }
            let p: P = parse_params(params)?;
            Ok(json!({ "text": LocalFolderRagIndex::format_context_block(&p.hits, p.max_chars) }))
        }

        // ---- Library Archive ----
        "library_archive.seal_intelligence_archive" => {
            #[derive(Deserialize)]
            struct P { bundle: IntelligenceBundle, password: String }
            let p: P = parse_params(params)?;
            let password = Zeroizing::new(p.password);
            let bytes = Zeroizing::new(
                seal_intelligence_archive(&p.bundle, None, &password)
                    .map_err(|e| FfiError::new("archive_error", e))?,
            );
            Ok(json!({ "archiveBase64": b64_encode(&bytes) }))
        }
        "library_archive.open_archive_bytes" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { archive_base64: String, password: String }
            let p: P = parse_params(params)?;
            let password = Zeroizing::new(p.password);
            let bytes = Zeroizing::new(b64_decode(&p.archive_base64)?);
            let opened = open_archive_bytes(&bytes, &password)
                .map_err(|e| FfiError::new("archive_error", e))?;
            Ok(json!({
                "version": opened.version,
                "hasCollection": opened.collection.is_some(),
                "intelligence": opened.intelligence,
            }))
        }

        // ---- Private Inbox Helpers ----
        "private_inbox.is_refused_secret_file" => {
            #[derive(Deserialize)]
            struct P { path: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "refused": is_refused_secret_file(Path::new(&p.path)) }))
        }
        "private_inbox.safe_library_slug" => {
            #[derive(Deserialize)]
            struct P { title: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "slug": safe_library_slug(&p.title) }))
        }

        // ---- Regents Account Helpers ----
        "regents_account.generate_pkce_pair" => {
            let (verifier, challenge) =
                generate_pkce_pair().map_err(|e| FfiError::failed("regents_error", e))?;
            let v: Zeroizing<String> = verifier;
            Ok(json!({ "verifier": *v, "challenge": challenge }))
        }
        "regents_account.compute_pkce_s256_challenge" => {
            #[derive(Deserialize)]
            struct P { verifier: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "challenge": compute_pkce_s256_challenge(&p.verifier) }))
        }
        "regents_account.canonical_link_poll_message" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P { link_id: String, pkce_verifier: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "message": canonical_link_poll_message(&p.link_id, &p.pkce_verifier) }))
        }
        "regents_account.verify_link_poll_signature" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                public_key_b64: String,
                signature_b64: String,
                link_id: String,
                pkce_verifier: String,
            }
            let p: P = parse_params(params)?;
            let valid = verify_link_poll_signature(
                &p.public_key_b64,
                &p.link_id,
                &p.pkce_verifier,
                &p.signature_b64,
            );
            Ok(json!({ "valid": valid }))
        }
        "regents_account.assert_profile_allows" => {
            #[derive(Deserialize)]
            struct P { profile: SecurityProfile }
            let p: P = parse_params(params)?;
            match assert_profile_allows_regents_account(p.profile) {
                Ok(()) => Ok(json!({ "allowed": true })),
                Err(e) => Ok(json!({ "allowed": false, "reason": e.to_string() })),
            }
        }

        // ---- Local Server, Failover, Neural PII, Decisions & KV Cache ----
        "local_server.is_loopback_url" => {
            #[derive(Deserialize)]
            struct P { url: String }
            let p: P = parse_params(params)?;
            Ok(json!({ "loopback": is_loopback_url(&p.url) }))
        }
        "local_server.discover" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { timeout_ms: Option<u64> }
            let ms = parse_params::<P>(params)?.timeout_ms.unwrap_or(600).clamp(100, 5000);
            val(ffi_runtime().block_on(discover_loopback_servers(Duration::from_millis(ms))))
        }
        "failover.select_route" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P {
                preset: SmartPrivatePreset, profile: SecurityProfile, prompt: Option<String>,
                #[serde(default)] local_ready: bool, ready_routes: Option<Vec<DoorRoute>>, decision_url: Option<String>,
            }
            let p: P = parse_params(params)?;
            let (health, engine, ready) = (ProviderHealth::default(), DecisionEngine::new(p.decision_url), p.ready_routes);
            let (routes, decision) = ffi_runtime().block_on(select_auto_routes(
                &health, &engine, p.prompt.as_deref(), p.preset, p.profile, p.local_ready,
                |r| ready.as_ref().is_none_or(|list| list.contains(&r)), Instant::now(),
            ));
            Ok(json!({ "routes": routes, "decision": decision }))
        }
        "neural_pii.scan" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P { text: String, model_dir: Option<PathBuf>, #[serde(default)] load_if_present: bool }
            let p: P = parse_params(params)?;
            let dir = p.model_dir.unwrap_or_else(|| default_data_dir().join("newmean-pii"));
            let mgr = Arc::clone(neural_pii_cache().lock().unwrap_or_else(|e| e.into_inner()).entry(dir.clone()).or_insert_with(|| Arc::new(NeuralPiiManager::new(dir))));
            if p.load_if_present { mgr.refresh_install_state(true); }
            let spans = mgr.detect_spans(&p.text).map_err(|e| FfiError::failed("neural_pii_error", e))?;
            let encoded: Vec<Value> = spans.into_iter().map(|s| json!({ "start": s.range.start, "end": s.range.end, "kind": s.kind, "text": p.text.get(s.range.clone()).unwrap_or("") })).collect();
            Ok(json!({ "spans": encoded, "status": mgr.snapshot() }))
        }
        "decisions.evaluate" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct P { #[serde(flatten)] request: DecisionRequest, local_url: Option<String> }
            let p: P = parse_params(params)?;
            val(ffi_runtime().block_on(DecisionEngine::new(p.local_url).evaluate(&p.request)))
        }
        "kv_cache.status" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { dir: Option<PathBuf>, max_bytes: Option<u64> }
            let p: P = parse_params(params)?;
            val(get_or_open_kv_cache(p.dir.unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir())), p.max_bytes)?.status())
        }
        "kv_cache.shred_all" => {
            #[derive(Deserialize, Default)] struct P { dir: Option<PathBuf> }
            let dir = parse_params::<P>(params)?.dir.unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir()));
            let shredded = get_or_open_kv_cache(dir, None)?.shred_all().map_err(|e| FfiError::failed("kv_cache_error", e))?;
            Ok(json!({ "shredded": shredded }))
        }

        // ---- AI Profile Snapshot Helper ----
        "ai_profile.validate_snapshot" => {
            let data: AiProfileData = parse_params(params)?;
            val(data)
        }

        // ---- Taskmarket ----
        "taskmarket.snapshot" | "taskmarket.update_config" | "taskmarket.update_grant" | "taskmarket.pin_withdrawal"
        | "taskmarket.verify_withdrawal" | "taskmarket.create_wallet" | "taskmarket.import_wallet"
        | "taskmarket.browse_tasks" | "taskmarket.get_task" | "taskmarket.list_submissions"
        | "taskmarket.get_submission_manifest" | "taskmarket.wallet_balance"
        | "taskmarket.create_isolated_workspace" | "taskmarket.recommend_model" | "taskmarket.record_outcome"
        | "taskmarket.match_playbook" | "taskmarket.export_lora_jsonl" | "taskmarket.prepare_op"
        | "taskmarket.approve_op" | "taskmarket.execute_op" | "taskmarket.retry_op"
        | "taskmarket.cancel_op" | "taskmarket.legal_status" | "taskmarket.legal_challenge"
        | "taskmarket.legal_accept" | "taskmarket.action_queue" | "taskmarket.ack_notifications"
        | "taskmarket.terms_bounds" | "taskmarket.reset_corrupt_spend_ledger"
        | "taskmarket.stage_and_check_artifact" | "taskmarket.poll_events" => dispatch_taskmarket(op, params),

        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

fn dispatch_taskmarket(op: &str, params: Value) -> FfiResult {
    let tm_err = |e: cloak_core::taskmarket::TaskmarketError| FfiError::failed("taskmarket_error", e);
    let open = |d: Option<PathBuf>| TaskmarketController::open(d.unwrap_or_else(default_data_dir)).map_err(tm_err);
    match op {
        "taskmarket.snapshot" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf> }
            val(open(parse_params::<P>(params)?.data_dir)?.snapshot())
        }
        "taskmarket.update_config" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(flatten)] patch: TaskmarketConfigPatch }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?; c.update_config(p.patch).map_err(tm_err)?; val(c.snapshot())
        }
        "taskmarket.update_grant" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(flatten)] patch: DeviceGrantPatch }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?; c.update_grant(p.patch).map_err(tm_err)?; val(c.snapshot())
        }
        "taskmarket.pin_withdrawal" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, chain_id: u64, address: String }
            let p: P = parse_params(params)?; val(open(p.data_dir)?.pin_withdrawal(p.chain_id, p.address).map_err(tm_err)?)
        }
        "taskmarket.create_wallet" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf> }
            val(open(parse_params::<P>(params)?.data_dir)?.create_dedicated_wallet().map_err(tm_err)?)
        }
        "taskmarket.import_wallet" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, private_key_hex: String }
            let p: P = parse_params(params)?;
            val(open(p.data_dir)?.import_dedicated_wallet(p.private_key_hex).map_err(tm_err)?)
        }
        "taskmarket.verify_withdrawal" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, chain_id: u64, server_reported: Option<String>, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            let res = match p.server_reported {
                Some(a) => c.verify_withdrawal(p.chain_id, Some(a.as_str())),
                None => {
                    let adp = c.build_adapter(0).map_err(tm_err)?;
                    ffi_runtime().block_on(c.verify_withdrawal_from_server(p.chain_id, adp.as_ref(), p.caller_auth.as_ref()))
                }
            };
            Ok(match res { Ok(pinned) => json!({ "verified": true, "pinnedAddress": pinned }), Err(e) => json!({ "verified": false, "reason": e.to_string() }) })
        }
        "taskmarket.browse_tasks" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(default)] filter: TaskFilter, caller_auth: Option<CallerAuth> }
            let mut p: P = parse_params(params)?; let c = open(p.data_dir)?;
            if p.filter.chain_id.is_none() { p.filter.chain_id = Some(c.config.chain_id); }
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let adp = c.build_adapter(0).map_err(tm_err)?;
            let raw = ffi_runtime().block_on(adp.list_tasks(&p.filter, eff_auth.as_ref())).map_err(tm_err)?;
            Ok(json!({ "raw": raw, "tasks": parse_rich_task_list(&raw, Utc::now()) }))
        }
        "taskmarket.get_task" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, task_id: String, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let adp = c.build_adapter(0).map_err(tm_err)?;
            val(parse_rich_task_detail(&ffi_runtime().block_on(adp.get_task(&p.task_id, eff_auth.as_ref())).map_err(tm_err)?, Utc::now()))
        }
        "taskmarket.list_submissions" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, task_id: String, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            ffi_runtime().block_on(c.list_submissions_and_verify(&p.task_id, p.caller_auth.as_ref())).map_err(tm_err)
        }
        "taskmarket.get_submission_manifest" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, task_id: String, submission_id: String, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            ffi_runtime().block_on(c.inspect_submission_manifest(&p.task_id, &p.submission_id, p.caller_auth.as_ref())).map_err(tm_err)
        }
        "taskmarket.wallet_balance" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, chain_id: Option<u64>, wallet_address: Option<String>, rpc_url: Option<String> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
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
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, task: Option<RichTaskDetail>, raw_task: Option<Value>, task_id: Option<String>, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let detail = if let Some(t) = p.task { t }
                else if let Some(r) = p.raw_task { parse_rich_task_detail(&r, Utc::now()) }
                else if let Some(tid) = p.task_id { parse_rich_task_detail(&ffi_runtime().block_on(c.build_adapter(0).map_err(tm_err)?.get_task(&tid, eff_auth.as_ref())).map_err(tm_err)?, Utc::now()) }
                else { return Err(FfiError::invalid("provide task, rawTask, or taskId")); };
            val(c.create_isolated_workspace(&detail).map_err(tm_err)?)
        }
        "taskmarket.recommend_model" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, task: Option<RichTaskDetail>, raw_task: Option<Value>, host_ram_gib: Option<u64>, installed_models: Option<Vec<String>> }
            let p: P = parse_params(params)?;
            let detail = match (p.task, p.raw_task) { (Some(t), _) => t, (None, Some(r)) => parse_rich_task_detail(&r, Utc::now()), _ => return Err(FfiError::invalid("provide task or rawTask")) };
            let inst = p.installed_models.unwrap_or_else(|| scan_installed_models(&default_models_dir(&p.data_dir.unwrap_or_else(default_data_dir)), None).unwrap_or_default().into_iter().filter(|m| m.installed).map(|m| m.spec.id).collect());
            val(recommend_model_for_task(&detail, p.host_ram_gib.or_else(detect_system_memory_gib).unwrap_or(16), &inst))
        }
        "taskmarket.record_outcome" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(flatten)] req: RecordOutcomeRequest }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?;
            let entry = c.record_task_outcome(p.req).map_err(tm_err)?;
            Ok(json!({ "entry": entry, "leaderboard": c.model_leaderboard(), "playbookCount": c.playbook.len() }))
        }
        "taskmarket.match_playbook" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, category: String, #[serde(default)] tags: Vec<String>, limit: Option<usize> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            Ok(json!({ "matches": c.match_playbook_examples(&p.category, &p.tags, p.limit.unwrap_or(5)), "leaderboard": c.model_leaderboard() }))
        }
        "taskmarket.export_lora_jsonl" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, output_path: PathBuf }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?;
            Ok(json!({ "outputPath": p.output_path, "exportedCount": c.export_lora_training_jsonl(&p.output_path).map_err(tm_err)? }))
        }
        "taskmarket.prepare_op" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(flatten)] req: PrepareOpRequest }
            let p: P = parse_params(params)?; val(open(p.data_dir)?.prepare_op(p.req).map_err(tm_err)?)
        }
        "taskmarket.approve_op" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, op_id: Uuid, artifact_id: Option<String>, #[serde(default)] biometric_verified: bool }
            let p: P = parse_params(params)?; val(open(p.data_dir)?.approve_op_with_biometric(p.op_id, p.artifact_id.as_deref(), p.biometric_verified).map_err(tm_err)?)
        }
        "taskmarket.execute_op" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, op_id: Uuid, #[serde(default)] private_key_hex: Option<String>, caller_auth: Option<CallerAuth>, spend_policy: Option<SpendPolicy> }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?;
            let signer = match p.private_key_hex.filter(|k| !k.trim().is_empty()) {
                Some(raw) => { let key = Zeroizing::new(raw); EvmSecp256k1Signer::from_private_key_hex(key.to_string()).map_err(tm_err)? }
                None => c.load_vault_signer().map_err(tm_err)?.ok_or_else(|| FfiError::new("taskmarket_error", "No Taskmarket wallet configured in vault; create or import one first."))?,
            };
            let ceiling = c.journal.get(p.op_id).map(|o| o.approved_max_micro_usd).unwrap_or(0);
            let adp = c.build_adapter(ceiling).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.execute_op(p.op_id, adp.as_ref(), &signer, p.caller_auth.as_ref(), &p.spend_policy.unwrap_or_default())).map_err(tm_err)?)
        }
        "taskmarket.retry_op" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, op_id: Uuid, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?;
            let ceiling = c.journal.get(p.op_id).map(|o| o.approved_max_micro_usd).unwrap_or(0);
            let adp = c.build_adapter(ceiling).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.resume_operation(p.op_id, adp.as_ref(), p.caller_auth.as_ref())).map_err(tm_err)?)
        }
        "taskmarket.cancel_op" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, op_id: Uuid }
            let p: P = parse_params(params)?; val(open(p.data_dir)?.cancel_op(p.op_id).map_err(tm_err)?)
        }
        "taskmarket.legal_status" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.get_legal_status(adp.as_ref())).map_err(tm_err)?)
        }
        "taskmarket.legal_challenge" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.request_legal_challenge(adp.as_ref())).map_err(tm_err)?)
        }
        "taskmarket.legal_accept" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(default)] confirmed_by_human: bool }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?;
            val(ffi_runtime().block_on(c.accept_legal_bundle(adp.as_ref(), p.confirmed_by_human)).map_err(tm_err)?)
        }
        "taskmarket.action_queue" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, limit: Option<u32>, cursor: Option<String>, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?;
            ffi_runtime().block_on(c.get_action_queue(adp.as_ref(), p.limit.unwrap_or(20), p.cursor.as_deref(), p.caller_auth.as_ref())).map_err(tm_err)
        }
        "taskmarket.ack_notifications" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(default)] ids: Vec<String> }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?;
            let cleared = c.acknowledge_notifications(&p.ids).map_err(tm_err)?;
            Ok(json!({ "cleared": cleared, "snapshot": c.snapshot() }))
        }
        "taskmarket.terms_bounds" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, chain_id: Option<u64> }
            let p: P = parse_params(params)?; let c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?;
            ffi_runtime().block_on(adp.terms_bounds(p.chain_id.or(Some(c.config.chain_id)))).map_err(tm_err)
        }
        "taskmarket.reset_corrupt_spend_ledger" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(default)] carry_forward_spent_today_micro_usd: u64 }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?;
            c.acknowledge_and_reset_corrupt_spend_ledger(p.carry_forward_spent_today_micro_usd).map_err(tm_err)?;
            val(c.snapshot())
        }
        "taskmarket.stage_and_check_artifact" => {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, task_id: String, source_path: PathBuf, file_name: String, mime_type: String, role: Option<String>, #[serde(default)] checks: Vec<TaskCheckSpec> }
            let p: P = parse_params(params)?; val(open(p.data_dir)?.stage_artifact(&p.task_id, &p.source_path, &p.file_name, &p.mime_type, p.role.as_deref().unwrap_or("final"), &p.checks).map_err(tm_err)?)
        }
        "taskmarket.poll_events" => {
            #[derive(Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { data_dir: Option<PathBuf>, #[serde(default)] tracked_task_ids: Vec<String>, caller_auth: Option<CallerAuth> }
            let p: P = parse_params(params)?; let mut c = open(p.data_dir)?; let adp = c.build_adapter(0).map_err(tm_err)?;
            let added = ffi_runtime().block_on(c.poll_events(adp.as_ref(), &p.tracked_task_ids, p.caller_auth.as_ref())).map_err(tm_err)?;
            Ok(json!({ "added": added, "snapshot": c.snapshot() }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}
