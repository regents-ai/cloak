//! Panic-safe C-ABI static library bridging Regents Cloak's shared Rust `cloak-core`
//! and `cloak-door` engines to native macOS Swift (`CCloakFFI`).
//!
//! Boundless signing uses a dedicated C entry point so key bytes never enter JSON dispatch.

#[macro_export]
macro_rules! ffi_params {
    ($params:expr; $( $(#[$m:meta])* $f:ident : $t:ty ),+ $(,)?) => {{
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct P { $( $(#[$m])* $f: $t ),+ }
        $crate::parse_params::<P>($params)?
    }};
    (default $params:expr; $( $(#[$m:meta])* $f:ident : $t:ty ),+ $(,)?) => {{
        #[derive(serde::Deserialize, Default)]
        #[serde(rename_all = "camelCase")]
        struct P { $( $(#[$m])* $f: $t ),+ }
        $crate::parse_params::<P>($params)?
    }};
}

mod blackthorn;
mod dispatch;
mod gray;
mod handles;
mod pqc;

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};

use base64::Engine;
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};

pub const ABI_VERSION: &str = "cloak-ffi/1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FfiError {
    pub code: String,
    pub message: String,
}

impl FfiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_argument", message)
    }

    pub fn failed(code: impl Into<String>, err: impl std::fmt::Display) -> Self {
        Self::new(code, err.to_string())
    }
}

pub type FfiResult<T = Value> = Result<T, FfiError>;

pub(crate) fn val<T: Serialize>(v: T) -> FfiResult {
    serde_json::to_value(v).map_err(|e| FfiError::failed("serialize", e))
}

unsafe fn parse_optional_json_arg(ptr: *const c_char, field: &str, label: &str) -> FfiResult<Value> {
    if ptr.is_null() {
        return Ok(Value::Object(Default::default()));
    }
    let raw = unsafe { read_c_str(ptr, field) }?;
    if raw.trim().is_empty() {
        Ok(Value::Object(Default::default()))
    } else {
        serde_json::from_str::<Value>(&raw).map_err(|e| FfiError::invalid(format!("invalid {label} JSON: {e}")))
    }
}

fn finish_json_call(out: std::thread::Result<FfiResult<Value>>) -> *mut c_char {
    match out {
        Ok(res) => to_c_string(response_json(res)),
        Err(_) => to_c_string(response_json(Err(FfiError::new("panic", "internal FFI panic")))),
    }
}

pub(crate) fn parse_params<T: DeserializeOwned>(value: Value) -> FfiResult<T> {
    serde_json::from_value(value).map_err(|e| FfiError::invalid(format!("invalid params: {e}")))
}

pub(crate) fn b64_decode(raw: &str) -> FfiResult<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(raw)
        .map_err(|e| FfiError::invalid(format!("invalid base64: {e}")))
}

pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) fn parse_timestamp(raw: Option<&str>) -> FfiResult<DateTime<Utc>> {
    match raw {
        None | Some("") => Ok(Utc::now()),
        Some(text) => DateTime::parse_from_rfc3339(text)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| FfiError::invalid(format!("invalid RFC3339 timestamp: {e}"))),
    }
}

fn to_c_string(mut s: String) -> *mut c_char {
    let clean = if s.contains('\0') {
        let replaced = s.replace('\0', "");
        s.zeroize();
        replaced
    } else {
        s
    };
    CString::new(clean).expect("sanitized string has no NUL").into_raw()
}

fn response_json(res: FfiResult<Value>) -> String {
    match res {
        Ok(result) => json!({ "ok": true, "result": result }).to_string(),
        Err(error) => json!({ "ok": false, "error": error }).to_string(),
    }
}

unsafe fn read_c_str(ptr: *const c_char, field: &str) -> FfiResult<Zeroizing<String>> {
    if ptr.is_null() {
        return Err(FfiError::invalid(format!("{field} must not be NULL")));
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map(|s| Zeroizing::new(s.to_owned()))
        .map_err(|e| FfiError::invalid(format!("{field} is not valid UTF-8: {e}")))
}

#[derive(Deserialize)]
struct InvokeRequest {
    op: String,
    #[serde(default = "default_params")]
    params: Value,
}

fn default_params() -> Value {
    Value::Object(Default::default())
}

/// Free any UTF-8 C string returned by `cloak_ffi_*`. Safe to pass NULL.
///
/// # Safety
/// `ptr` must either be null or a pointer previously returned by a `cloak_ffi_*` function and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloak_ffi_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
            let mut bytes = CString::from_raw(ptr).into_bytes();
            bytes.zeroize();
        }));
    }
}

/// Returns the cloak-ffi ABI version string (caller frees via `cloak_ffi_free_string`).
#[unsafe(no_mangle)]
pub extern "C" fn cloak_ffi_version() -> *mut c_char {
    to_c_string(ABI_VERSION.to_string())
}

/// Dispatch a stateless JSON request `{"op":"<domain.method>","params":{...}}`.
///
/// # Safety
/// `request_json` must be a valid, NUL-terminated UTF-8 C string (or null, which returns an error JSON).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloak_ffi_invoke(request_json: *const c_char) -> *mut c_char {
    finish_json_call(catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { read_c_str(request_json, "request_json") }?;
        let req: InvokeRequest = serde_json::from_str(&raw)
            .map_err(|e| FfiError::invalid(format!("invalid request JSON: {e}")))?;
        dispatch::dispatch(&req.op, req.params)
    })))
}

/// Open a stateful engine handle. Returns handle > 0 on success, 0 on error.
///
/// # Safety
/// `kind` and non-null `config_json` must be valid NUL-terminated UTF-8 C strings; non-null `out_error_json` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloak_ffi_handle_open(
    kind: *const c_char,
    config_json: *const c_char,
    out_error_json: *mut *mut c_char,
) -> u64 {
    let write_err = |err: FfiError| {
        if !out_error_json.is_null() {
            unsafe {
                *out_error_json = to_c_string(response_json(Err(err)));
            }
        }
    };
    let out = catch_unwind(AssertUnwindSafe(|| {
        let kind_str = unsafe { read_c_str(kind, "kind") }?;
        let cfg = unsafe { parse_optional_json_arg(config_json, "config_json", "config") }?;
        handles::open(&kind_str, cfg)
    }));
    match out {
        Ok(Ok(id)) => id,
        Ok(Err(err)) => {
            write_err(err);
            0
        }
        Err(_) => {
            write_err(FfiError::new("panic", "internal FFI panic"));
            0
        }
    }
}

/// Invoke an operation on an open handle.
///
/// # Safety
/// `op` and non-null `params_json` must be valid NUL-terminated UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloak_ffi_handle_invoke(
    handle: u64,
    op: *const c_char,
    params_json: *const c_char,
) -> *mut c_char {
    finish_json_call(catch_unwind(AssertUnwindSafe(|| {
        let op_str = unsafe { read_c_str(op, "op") }?;
        let params = unsafe { parse_optional_json_arg(params_json, "params_json", "params") }?;
        handles::invoke(handle, &op_str, params)
    })))
}

/// Close and drop an open handle. Returns 1 if existed, 0 otherwise.
#[unsafe(no_mangle)]
pub extern "C" fn cloak_ffi_handle_close(handle: u64) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| handles::close(handle))) {
        Ok(true) => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    fn take_c_str(ptr: *mut c_char) -> String {
        assert!(!ptr.is_null());
        let s = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
        unsafe { cloak_ffi_free_string(ptr) };
        s
    }

    fn call(op: &str, params: Value) -> Value {
        let req = CString::new(json!({ "op": op, "params": params }).to_string()).unwrap();
        serde_json::from_str(&take_c_str(unsafe { cloak_ffi_invoke(req.as_ptr()) })).unwrap()
    }
    fn call_ok(op: &str, params: Value) -> Value {
        let res = call(op, params);
        assert_eq!(res["ok"], true, "{op} failed: {res}");
        res["result"].clone()
    }
    fn call_err(op: &str, params: Value) -> Value {
        let res = call(op, params);
        assert_eq!(res["ok"], false, "{op} unexpectedly succeeded: {res}");
        res["error"].clone()
    }
    fn prime_model(name: &str, ctx: u64, max_tokens: u64, reasoning_effort: bool) -> Value {
        json!({
            "name": name, "contextWindow": ctx, "maxTokens": max_tokens, "reasoning": true, "input": ["text", "image"],
            "compat": { "supportsStore": false, "supportsDeveloperRole": false, "supportsReasoningEffort": reasoning_effort, "supportsUsageInStreaming": false, "maxTokensField": "max_tokens", "supportsStrictMode": false, "sendSessionAffinityHeaders": false, "supportsLongCacheRetention": false }
        })
    }
    fn tcp_exchange(port: u16, req: &[u8]) -> String {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req).unwrap();
        let mut buf = [0u8; 512];
        let n = s.read(&mut buf).unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    fn open_h(kind: &str, cfg: Value) -> u64 {
        let k = CString::new(kind).unwrap();
        let c = CString::new(cfg.to_string()).unwrap();
        let mut err: *mut c_char = ptr::null_mut();
        let id = unsafe { cloak_ffi_handle_open(k.as_ptr(), c.as_ptr(), &mut err) };
        assert!(err.is_null(), "unexpected open error: {}", take_c_str(err));
        assert!(id > 0);
        id
    }

    fn call_h(handle: u64, op: &str, params: Value) -> Value {
        let o = CString::new(op).unwrap();
        let p = CString::new(params.to_string()).unwrap();
        let raw = take_c_str(unsafe { cloak_ffi_handle_invoke(handle, o.as_ptr(), p.as_ptr()) });
        serde_json::from_str(&raw).unwrap()
    }

    #[test]
    fn c_abi_version_and_null_safety() {
        assert_eq!(take_c_str(cloak_ffi_version()), ABI_VERSION);
        unsafe { cloak_ffi_free_string(ptr::null_mut()) };
        let res: Value =
            serde_json::from_str(&take_c_str(unsafe { cloak_ffi_invoke(ptr::null()) })).unwrap();
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["code"], "invalid_argument");
    }

    #[test]
    fn privacy_shield_firewall_and_redaction_handle_roundtrip() {
        let demo = call("privacy_shield.run_demo", json!({}));
        assert_eq!(demo["ok"], true);
        assert_eq!(demo["result"]["secretBlocked"], true);
        assert_eq!(demo["result"]["piiRoundtripExact"], true);

        let synthetic_stripe = format!("{}_{}", "sk_live", "0123456789abcdefghijklmno");
        let det = call(
            "privacy_shield.detect_secrets",
            json!({ "text": synthetic_stripe }),
        );
        assert_eq!(det["ok"], true);
        assert!(!det["result"].as_array().unwrap().is_empty());

        let h = open_h("redaction_map", json!({}));
        let masked = call_h(
            h,
            "mask",
            json!({ "text": "Email alice@example.com about ProjectOrion", "privateTerms": ["ProjectOrion"] }),
        );
        assert_eq!(masked["ok"], true);
        let masked_text = masked["result"]["text"].as_str().unwrap().to_string();
        assert!(!masked_text.contains("alice@example.com"));
        assert!(!masked_text.contains("ProjectOrion"));
        let restored = call_h(h, "restore", json!({ "text": masked_text }));
        assert_eq!(restored["result"]["text"], "Email alice@example.com about ProjectOrion");
        assert_eq!(cloak_ffi_handle_close(h), 1);
        assert_eq!(cloak_ffi_handle_close(h), 0);
    }

    #[test]
    fn vault_firewall_anthropic_and_rag_handles_roundtrip() {
        let snap = json!({
            "securityProfile": "privateCloud",
            "blockSecrets": true, "tripwireHud": true, "maskEntities": true,
            "neuralPiiFailurePolicyIsBlock": true, "spendGuardEnabled": true,
            "rewriteMode": "review", "tokenTor": true, "nearTor": false,
            "nearRequireSignature": false, "cover": true,
            "clipboardSecretGuard": false, "boundlessAttribution": false
        });
        let lvl = call("firewall.detect_level", json!({ "snapshot": snap }));
        assert_eq!(lvl["result"], "standard");

        let paranoid = call("firewall.apply_preset", json!({ "preset": "paranoid", "current": snap }));
        assert_eq!(paranoid["result"]["securityProfile"], "anonCloud");

        let anthropic_body = b64_encode(
            br#"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        let translated = call("anthropic.translate_request", json!({ "bodyBase64": anthropic_body }));
        assert_eq!(translated["ok"], true);
        assert_eq!(translated["result"]["requestedModel"], "claude-sonnet-4-6");

        let rag = open_h("rag", json!({ "inMemory": true }));
        let folders = call_h(rag, "list_folders", json!({}));
        assert_eq!(folders["ok"], true);
        assert_eq!(folders["result"].as_array().unwrap().len(), 0);
        assert_eq!(cloak_ffi_handle_close(rag), 1);

        let spend = open_h("spend_ledger", json!({ "inMemory": true }));
        let s = call_h(spend, "snapshot", json!({}));
        assert_eq!(s["ok"], true);
        assert_eq!(cloak_ffi_handle_close(spend), 1);

        let gov = open_h("memory_governor", json!({ "heavyIdleTimeoutSecs": 120 }));
        let plan = call_h(
            gov,
            "acquire_heavy",
            json!({ "kind": "localChat", "modelId": "qwen3-8b", "estimatedBytes": 5000000000u64 }),
        );
        assert_eq!(plan["ok"], true);
        assert_eq!(cloak_ffi_handle_close(gov), 1);
    }

    #[test]
    fn v010_ffi_dispatch_exports_roundtrip() {
        assert!(!call_ok("models.recommended", json!({ "ramBytes": 24u64 << 30, "engineBuild": 13000 })).as_array().unwrap().is_empty());
        call_ok("models.user_overrides", json!({ "path": "/nonexistent/models.user.toml" }));
        assert_eq!(call_ok("failover.select_route", json!({ "preset": "fast", "profile": "localOnly", "prompt": "hi", "localReady": true }))["routes"][0], "local");
        let out = call_ok("failover.classify_outcome", json!({ "route": "near", "errorCode": "user_cancelled", "acceptedPaidWork": false }));
        assert_eq!((&out["kind"], &out["cooldownSecs"]), (&json!("userCancelled"), &json!(0)));

        let eval = call_ok("local_server.evaluate_targets", json!({
            "candidates": [{ "providerId": "Ollama", "endpointId": "http://127.0.0.1:11434", "exactModelId": "m", "advertisedCapabilities": ["chat"], "servingContextLimit": 4096, "observedAtUnix": 100, "source": "providerDeclared" }],
            "requirements": { "operation": "/v1/chat/completions", "requiredInputModalities": ["text", "image"], "strictCapabilityMatching": true },
            "nowUnix": 110
        }));
        assert!(eval["selected"].is_null());
        assert_eq!(call_ok("decisions.evaluate", json!({ "input": "NDA trade secret", "predicate": "contains_proprietary_secrets" }))["result"], true);

        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(call_ok("kv_cache.status", json!({ "dir": tmp.path() }))["mode"], "ephemeral");
        call_ok("kv_cache.shred_all", json!({ "dir": tmp.path() }));
        call_err("models.check_updates", json!({ "profile": "localOnly", "modelsDir": tmp.path() }));

        // Taskmarket FFI actions roundtrip
        let tm_dir = tmp.path().join("tm-ffi");
        let dead = "0x000000000000000000000000000000000000dEaD";
        let snap = call_ok("taskmarket.snapshot", json!({ "dataDir": tm_dir }));
        assert_eq!((&snap["capabilities"]["xmtpEnabled"], &snap["networkGate"]["allowed"]), (&json!(false), &json!(false)));
        assert_eq!(call_ok("taskmarket.update_config", json!({ "dataDir": tm_dir, "enabled": true, "securityProfile": "privateCloud", "requireTor": false, "walletAddress": dead }))["networkGate"]["allowed"], true);
        call_ok("taskmarket.pin_withdrawal", json!({ "dataDir": tm_dir, "chainId": 84532, "address": dead }));
        assert_eq!(call_ok("taskmarket.verify_withdrawal", json!({ "dataDir": tm_dir, "chainId": 84532, "serverReported": dead }))["verified"], true);

        let prep = call_ok("taskmarket.prepare_op", json!({ "dataDir": tm_dir, "kind": "acceptSubmission", "taskId": "task-9", "workerAddress": dead, "body": { "worker": dead }, "escrowMicroUsd": 100000, "feeCeilingMicroUsd": 5000 }));
        assert_eq!(prep["exactEffect"], "Pay this worker for this task");
        let appr = call_ok("taskmarket.approve_op", json!({ "dataDir": tm_dir, "opId": prep["opId"], "biometricVerified": true }));
        assert_eq!((&appr["approvedByHuman"], &appr["biometricVerified"]), (&json!(true), &json!(true)));
        let raw_t = json!({ "id": "tm-1", "title": "Code Rust", "description": "Fix parser", "tags": ["rust", "coding"], "rewardMicroUsd": "2000000" });
        call_ok("taskmarket.create_isolated_workspace", json!({ "dataDir": tm_dir, "rawTask": raw_t }));
        assert_eq!(call_ok("taskmarket.recommend_model", json!({ "dataDir": tm_dir, "rawTask": raw_t, "hostRamGib": 36 }))["adapterId"], "qwen3.8-27b-super-adapter");
        assert_eq!(call_ok("taskmarket.record_outcome", json!({ "dataDir": tm_dir, "taskId": "tm-1", "category": "coding", "tags": ["rust"], "modelId": "qwen38-27b-vmlx", "accepted": true, "rating": 92, "netRewardMicroUsd": 2000000, "computeSecs": 600, "winningNotes": "Solid Rust fix" }))["playbookCount"], 1);
        assert_eq!(call_ok("taskmarket.match_playbook", json!({ "dataDir": tm_dir, "category": "coding", "tags": ["rust"] }))["matches"].as_array().unwrap().len(), 1);
        assert_eq!(call_ok("taskmarket.export_lora_jsonl", json!({ "dataDir": tm_dir, "outputPath": tmp.path().join("out.jsonl") }))["exportedCount"], 1);
    }

    #[test]
    fn provider_registry_prime_catalog_openrouter_and_grants_ffi_roundtrip() {
        assert_eq!(call_ok("providers.list_definitions", json!({})).as_array().unwrap().len(), 23);
        let bt_dir = tempfile::tempdir().unwrap();
        let bt_status = call_ok(
            "blackthorn.status",
            json!({
                "dataDir": bt_dir.path(),
                "securityProfile": "privateCloud",
                "hasApiKey": true,
                "offlineSessionEnforced": false,
                "torRunning": false
            }),
        );
        assert!(bt_status["knownModels"].as_array().unwrap().len() >= 2);
        let bt_mcp = call_ok(
            "blackthorn.mcp_dispatch",
            json!({
                "dataDir": bt_dir.path(),
                "name": "cloak_blackthorn_status",
                "arguments": {},
                "securityProfile": "privateCloud",
                "hasApiKey": true,
                "isRemoteLease": false,
                "offlineSessionEnforced": false,
                "torRunning": false
            }),
        );
        assert_eq!(bt_mcp["provider"], "blackthorn");
        assert_eq!(bt_mcp["cpuTeeInTrustChain"], false);
        assert_eq!(
            call_ok("blackthorn.mcp_tools", json!({}))["tools"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
        let bt_saved = call_ok(
            "blackthorn.save_config",
            json!({
                "dataDir": bt_dir.path(),
                "bridgePort": 8123,
                "selectedModelId": "qwen4-35b-a3b-bllm",
                "requireVerifiedAttestation": true,
                "viaTorAttestation": true,
                "dailySpendCapMicroUsd": 2500000,
                "perRequestCapMicroUsd": 250000
            }),
        );
        assert_eq!(bt_saved["config"]["bridgePort"], 8123);
        let bt_rec = call_ok(
            "blackthorn.record_receipt",
            json!({
                "dataDir": bt_dir.path(),
                "receipt": {
                    "id": "bt-rcpt-1",
                    "timestamp": "2026-12-17T00:00:00Z",
                    "model": "qwen4-35b-a3b-bllm",
                    "promptTokens": 1200,
                    "cachedPromptTokens": 800,
                    "completionTokens": 300,
                    "estimatedMicroUsd": 4200,
                    "policySha256": null,
                    "weightsSha256": null,
                    "gpuHardware": "NVIDIA H100 NVL",
                    "mpcPartyCount": 3,
                    "verified": true
                }
            }),
        );
        assert_eq!(bt_rec["receipts"].as_array().unwrap().len(), 1);
        let bt_cleared = call_ok("blackthorn.clear_receipts", json!({ "dataDir": bt_dir.path() }));
        assert!(bt_cleared["receipts"].as_array().unwrap().is_empty());
        assert_eq!(bt_cleared["spendLedger"]["totalRequests"], 1);
        assert_eq!(bt_cleared["spendLedger"]["totalCachedTokens"], 800);
        // P1-2: persisted viaTorAttestation cannot be downgraded to direct HTTPS via FFI.
        call_err(
            "blackthorn.verify_live",
            json!({
                "dataDir": bt_dir.path(),
                "securityProfile": "privateCloud",
                "offlineSessionEnforced": false,
                "viaTor": false,
                "includeCliVerify": true
            }),
        );
        // Remote MCP lease is refused for blackthorn domain tools (remoteAllowedByDefault = false).
        call_err(
            "blackthorn.mcp_dispatch",
            json!({
                "dataDir": bt_dir.path(),
                "name": "cloak_blackthorn_status",
                "arguments": {},
                "securityProfile": "privateCloud",
                "hasApiKey": true,
                "isRemoteLease": true,
                "offlineSessionEnforced": false,
                "torRunning": false
            }),
        );
        let g_dir = tempfile::tempdir().unwrap();
        let g_st = call_ok(
            "gray.status",
            json!({
                "dataDir": g_dir.path(),
                "securityProfile": "privateCloud",
                "hasApiKey": false
            }),
        );
        assert_eq!(g_st["mcpToolCount"], 4);
        assert!(!g_dir.path().join("gray").exists(), "gray.status must be side-effect free");
        let pin = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let g_saved = call_ok(
            "gray.save_config",
            json!({
                "dataDir": g_dir.path(),
                "routingMode": "interactive",
                "trustedHosts": true,
                "excludeRelayChanges": true,
                "viaTor": true,
                "pinRef": pin
            }),
        );
        assert_eq!(g_saved["viaTor"], true);
        assert_eq!(g_saved["pinRef"], pin);
        // Persisted viaTor cannot be downgraded to direct HTTPS without Tor proxy.
        call_err(
            "gray.refresh_catalog",
            json!({
                "dataDir": g_dir.path(),
                "securityProfile": "privateCloud",
                "viaTor": false
            }),
        );
        let g_val = call_ok(
            "gray.validate_v29",
            json!({
                "baseUrl": "https://api.example.com/v1",
                "protocol": "open_ai_chat",
                "authHeader": "authorization"
            }),
        );
        assert_eq!(g_val["readyToConnect"], true);
        let g_bad = call_ok(
            "gray.validate_v29",
            json!({
                "baseUrl": "https://api.example/v1",
                "protocol": "open_ai_chat",
                "authHeader": "authorization"
            }),
        );
        assert_eq!(g_bad["readyToConnect"], false);
        call_err(
            "gray.validate_v29",
            json!({ "baseUrl": "https://api.example.com/gray_key_secret" }),
        );
        let prime_m = call_ok("providers.privacy_matrix", json!({ "providerId": "prime_inference" }));
        assert!(prime_m["localSpendCapDisclaimer"].as_str().unwrap().contains("enforced locally") && !prime_m["modes"].as_array().unwrap().is_empty());
        assert_eq!(call_ok("providers.privacy_taxonomy", json!({ "torRunning": true, "openrouterRequireZdr": true }))["tags"].as_array().unwrap().len(), 6);
        assert_eq!(call_ok("providers.compat_prepare_request", json!({ "route": "openRouter", "suffix": "/chat/completions", "method": "POST", "body": { "model": "m", "messages": [] }, "openrouterRequireZdr": true }))["body"]["provider"]["allow_fallbacks"], false);
        assert_eq!(call_ok("providers.validate_url", json!({ "providerId": "prime_inference", "url": "https://evil.example/api/v1/models" }))["allowed"], false);
        let parsed = call_ok("prime.parse_models", json!({ "body": r#"{"data":[{"id":"qwen/qwen3-235b-a22b","owned_by":"prime-intellect"},{"id":"openai/gpt-5","owned_by":"openai"}]}"# }));
        assert_eq!((&parsed[0]["hostClass"], &parsed[1]["hostClass"]), (&json!("primeHosted"), &json!("primeGateway")));
        assert_eq!(call_ok("openrouter.zdr_status", json!({ "zdrRequested": true, "safetyRetentionDisabled": null }))["status"], "safetyRetentionPossible");
        assert_eq!(call_ok("catalog.load_verified", json!({}))["schemaVersion"], 1);
        // P0: openrouter.start_pkce retains verifier in bounded session map for consume_pkce (single-use).
        let state = call_ok("openrouter.start_pkce", json!({ "callbackPort": 45123 }))["state"].as_str().unwrap().to_string();
        assert!(!call_ok("openrouter.consume_pkce", json!({ "state": state, "code": "auth-code-1" }))["exchangeBody"]["code_verifier"].as_str().unwrap().is_empty());
        call_err("openrouter.consume_pkce", json!({ "state": state, "code": "auth-code-1" }));

        // P0: failover.select_route uses shared persistent ProviderHealth across calls.
        call_ok("failover.record_outcome", json!({ "route": "near", "failure": "near_unavailable" }));
        let sel = call_ok("failover.select_route", json!({ "preset": "fast", "profile": "privateCloud", "localReady": false, "readyRoutes": ["near", "venice"] }));
        assert_eq!(sel["routes"][0], "venice", "cooled-down near must sort behind healthy venice");
        let _ = call("failover.record_outcome", json!({ "route": "near" }));

        let prime_home = tempfile::tempdir().unwrap();
        call_ok("agents.wire", json!({
            "tool": { "id": "prime-agent", "name": "Prime Agent", "path": "/usr/local/bin/prime-agent", "wired": false, "wsl": false },
            "apiKey": "cloak-testkey", "baseUrl": "http://127.0.0.1:8742", "openaiBaseUrl": "http://127.0.0.1:8742/v1",
            "home": prime_home.path(), "primeModel": prime_model("Cloak (Local · Qwen 3.5 4B)", 32768, 8192, true)
        }));
        assert_eq!(call_ok("agents.sync_prime_profile", json!({
            "openaiBaseUrl": "http://127.0.0.1:8742/v1", "home": prime_home.path(),
            "primeModel": prime_model("Cloak (NEAR · GLM 5.3 Flash)", 1048576, 16384, false)
        }))["changed"], true);
    }

    #[test]
    fn local_model_studio_and_network_policy_ffi_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        // 1. Network policy verdict enforces strict zero egress under LocalOnly and authorizes PrivateCloud provisioning
        let local_leak = call_ok("security_profile.evaluate_network_policy", json!({
            "profile": "localOnly", "torState": "off", "torBps": 0, "directBps": 4096,
            "hasExternalSocket": true, "hasDirectSocket": true, "firstSocketLabel": "cloak -> huggingface.co:443",
            "provisioningActive": true, "offlineSessionEnforced": false
        }));
        assert_eq!((&local_leak["verdict"], &local_leak["isAnomaly"]), (&json!("localOnlyLeak"), &json!(true)));
        let prov = call_ok("security_profile.evaluate_network_policy", json!({
            "profile": "privateCloud", "torState": "off", "torBps": 0, "directBps": 4096,
            "hasExternalSocket": true, "hasDirectSocket": true, "firstSocketLabel": "cloak -> huggingface.co:443",
            "provisioningActive": true, "offlineSessionEnforced": false
        }));
        assert_eq!((&prov["verdict"], &prov["isAnomaly"]), (&json!("authorizedProvisioning"), &json!(false)));
        let off = call_ok("security_profile.evaluate_network_policy", json!({
            "profile": "localOnly", "torState": "off", "torBps": 0, "directBps": 256,
            "hasExternalSocket": true, "hasDirectSocket": true, "provisioningActive": true, "offlineSessionEnforced": true
        }));
        assert_eq!((&off["verdict"], &off["isAnomaly"]), (&json!("offlineSessionLeak"), &json!(true)));

        // Hermes 1.0.0 FFI status -> wire -> audit -> unwire roundtrip in temp home
        let h_home = tmp.path().join("hermes-home");
        std::fs::create_dir_all(h_home.join(".hermes/memories")).unwrap();
        std::fs::write(h_home.join(".hermes/memories/USER.md"), "Email dev@hermes.example\n").unwrap();
        assert_eq!(call_ok("agents.hermes_status", json!({ "home": h_home, "openaiBaseUrl": "http://127.0.0.1:8742/v1", "contextMcpUrl": "http://127.0.0.1:8742/v1/context/mcp", "searchDirs": [], "checkAppBundles": false }))["detected"], true);
        let wired = call_ok("agents.wire_hermes", json!({
            "home": h_home, "dataDir": tmp.path().join("data"), "apiKey": "cloak-test-key",
            "baseUrl": "http://127.0.0.1:8742", "openaiBaseUrl": "http://127.0.0.1:8742/v1", "contextMcpUrl": "http://127.0.0.1:8742/v1/context/mcp",
            "options": { "switchActiveModel": true, "wireContextMcp": true, "localAuxEnabled": true, "installPlugin": true }
        }));
        assert_eq!((&wired["activeModelSwitched"], &wired["localAuxEnabled"]), (&json!(true), &json!(true)));
        let audit = call_ok("agents.audit_hermes_cloud_migration", json!({ "home": h_home }));
        assert!(audit["clean"] == false && audit["piiFindingCount"].as_u64().unwrap() >= 1);
        assert_eq!(call_ok("agents.unwire_hermes", json!({ "home": h_home }))["changed"], true);

        // Local AI Power FFI roundtrip: tool healing, lean mode, LoRA planner
        assert_eq!(call_ok("local_ai.heal_tool_calls", json!({
            "completionJson": r#"{"choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"README.md\"}}</tool_call>"}}]}"#,
            "declaredTools": ["read_file"], "scanSecrets": true
        }))["healedCount"], 1);
        assert_eq!(call_ok("local_ai.estimate_lora_plan", json!({ "modelWeightBytes": 8589934592u64, "contextLength": 4096, "hostRamBytes": 51539607552u64 }))["fits"], true);

        // 2. Local GGUF offline inspection, side-by-side pinning, and Connected App spec export
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &16u64.to_le_bytes(), &2u64.to_le_bytes()].concat();
        let ps = |b: &mut Vec<u8>, s: &str| { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); };
        ps(&mut raw, "general.architecture"); raw.extend_from_slice(&8u32.to_le_bytes()); ps(&mut raw, "qwen3");
        ps(&mut raw, "qwen3.context_length"); raw.extend_from_slice(&4u32.to_le_bytes()); raw.extend_from_slice(&16_384u32.to_le_bytes());
        let gguf_path = tmp.path().join("local-qwen3-q4_k_m.gguf");
        std::fs::write(&gguf_path, &raw).unwrap();

        let artifact = call_ok("models.inspect_local_gguf", json!({ "path": gguf_path, "hostRamBytes": 34_359_738_368u64 }));
        assert_eq!(artifact["compatibility"]["status"], "supported");
        let art_id = artifact["artifactId"].as_str().unwrap().to_string();
        assert_eq!(call_ok("models.pin_artifact", json!({ "dataDir": tmp.path(), "artifact": artifact }))["addedSideBySide"], true);
        assert_eq!(call_ok("models.connected_app_spec", json!({ "dataDir": tmp.path(), "artifactId": art_id }))["contextWindow"], 16_384);

        // 3. Offline session blocks online HF search cleanly via FFI
        assert!(call_err("models.search_hf_gguf", json!({ "query": "qwen3", "securityProfile": "localOnly", "offlineSessionEnforced": true }))["message"].as_str().unwrap().contains("Offline Session"));

        // 4. Mobile companion export + portable recipe roundtrip + offline readiness + cloud escalation bundle
        assert_eq!(call_ok("models.export_mobile_mesh_models", json!({ "dataDir": tmp.path() })).as_array().unwrap().len(), 1);
        let recipe_str = serde_json::to_string(&call_ok("models.export_recipe_bundle", json!({ "dataDir": tmp.path(), "artifactId": art_id, "sourceDeviceLabel": "M4 Max" }))).unwrap();
        let tmp2 = tempfile::tempdir().unwrap();
        assert_eq!(call_ok("models.import_recipe_bundle", json!({ "dataDir": tmp2.path(), "recipeJson": recipe_str }))["artifact"]["filesVerified"], false);
        assert_eq!(call_ok("models.offline_readiness", json!({
            "workflowName": "Local Chat", "securityProfile": "localOnly", "offlineSessionEnforced": true,
            "hasVerifiedLocalModel": true, "activeModelLabel": "Qwen3", "localEngineAvailable": true,
            "ragFolderCount": 1, "requiresRagFolders": true, "offlineDatasetCount": 0, "requiresOfflineDataset": false
        }))["readyOffline"], true);
        let esc = call_ok("models.prepare_cloud_escalation", json!({
            "securityProfile": "privateCloud", "offlineSessionEnforced": false, "destinationRoute": "near",
            "targetModel": "deepseek", "selectedPrompt": "Compare those two options above", "earlierTurnsOmitted": 3
        }));
        assert!(esc["singleTurnOnly"] == true && esc["completenessWarning"].is_string());

        // 5. Hermes Phase 2 FFI roundtrip (scrubbed cloud bundle + remote MCP lease lifecycle)
        std::fs::write(h_home.join(".hermes/memories/USER.md"), "Email: dev@acme.example\n").unwrap();
        assert_eq!(call_ok("agents.export_hermes_cloud_bundle", json!({ "home": h_home, "outputDir": tmp.path().join("hermes-export"), "maskPii": true }))["totalPiiMasked"], 1);
        let tok = call_ok("agents.hermes_remote_mcp_create", json!({ "dataDir": tmp.path(), "doorPort": 8742, "label": "VPS", "ttlMinutes": 30, "securityProfile": "privateCloud" }))["oneTimeToken"].as_str().unwrap().to_string();
        assert_eq!(call_ok("agents.hermes_remote_mcp_validate", json!({ "dataDir": tmp.path(), "token": tok, "securityProfile": "privateCloud" }))["label"], "VPS");
        assert_eq!(call_ok("agents.hermes_remote_mcp_revoke", json!({ "dataDir": tmp.path() }))["revoked"], 1);
    }

    #[test]
    fn orbio_suite_ffi_roundtrip_and_profile_guards() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let st = call_ok("orbio.status", json!({ "dataDir": data_dir, "profile": "privateCloud" }));
        assert_eq!((&st["connection"]["state"], &st["connection"]["clientId"]), (&json!("disconnected"), &json!("orbio_app_5lT7ZcfV-CrUUIpb8hw2-w")));
        assert_eq!(call_err("orbio.start_oauth", json!({ "dataDir": data_dir, "profile": "localOnly", "redirectUri": "cloak://oauth/orbio/callback" }))["code"], "security_profile_blocked");
        // Omitted or malformed profile must fail closed to LocalOnly on all orbio.* ops.
        for bad_params in [
            json!({ "dataDir": data_dir, "method": "GET", "suffix": "models" }),
            json!({ "dataDir": data_dir, "profile": "notARealProfile", "method": "GET", "suffix": "models" }),
        ] {
            assert_eq!(call_err("orbio.gateway_http", bad_params)["code"], "security_profile_blocked");
        }
        assert_eq!(call_ok("orbio.status", json!({ "dataDir": data_dir }))["connection"]["allowedInCurrentProfile"], false);
        let auth_url = call_ok("orbio.start_oauth", json!({ "dataDir": data_dir, "profile": "privateCloud", "redirectUri": "cloak://oauth/orbio/callback", "extraScopes": ["tools", "infra"] }))["authUrl"].as_str().unwrap().to_string();
        assert!(auth_url.contains("client_id=orbio_app_5lT7ZcfV-CrUUIpb8hw2-w") && auth_url.contains("code_challenge_method=S256"));
        assert_eq!(call_err("orbio.validate_incognito_request", json!({ "body": { "stream": true, "messages": [{ "role": "user", "content": "hello" }] } }))["code"], "capability_unsupported");
        assert_eq!(call_ok("orbio.validate_incognito_request", json!({ "body": { "messages": [{ "role": "user", "content": "Analyze this text" }], "max_tokens": 512 } }))["prompt"], "Analyze this text");
    }

    #[test]
    fn opengradient_dual_track_ffi_roundtrip_and_profile_guards() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_ok("opengradient.status", json!({ "dataDir": dir.path(), "profile": "localOnly" }))["allowedInCurrentProfile"], false);
        let ok = call_ok("opengradient.status", json!({ "dataDir": dir.path(), "profile": "privateCloud" }));
        assert_eq!((&ok["allowedInCurrentProfile"], &ok["settlementMode"]), (&json!(true), &json!("private")));
        assert!(call_ok("opengradient.list_models", json!({ "dataDir": dir.path() })).as_array().unwrap().len() >= 8);
        call_err("opengradient.set_pcr_pin", json!({ "dataDir": dir.path(), "pcrHash": "not-hex" }));
        call_ok("opengradient.set_pcr_pin", json!({ "dataDir": dir.path(), "pcrHash": "0x1111111111111111111111111111111111111111111111111111111111111111" }));
        assert_eq!(call_err("opengradient.start_cli_auth", json!({ "dataDir": dir.path(), "profile": "localOnly", "callbackPort": 0 }))["code"], "profile_blocked");

        let started = call_ok("opengradient.start_cli_auth", json!({ "dataDir": dir.path(), "profile": "privateCloud", "callbackPort": 0 }));
        let port = started["callbackPort"].as_u64().unwrap() as u16;
        assert!(port > 0 && started["authUrl"].as_str().unwrap().contains(&port.to_string()));
        // M3 regression: missing profile fails closed to LocalOnly
        assert_eq!(call_ok("opengradient.status", json!({ "dataDir": dir.path() }))["allowedInCurrentProfile"], false);

        // Simulate cross-origin attack (must be rejected with 403) + legit browser CORS preflight + POST callback.
        assert!(tcp_exchange(port, b"POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\n{}").starts_with("HTTP/1.1 403"));
        let opt_s = tcp_exchange(port, b"OPTIONS /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://chat.opengradient.ai\r\n\r\n");
        assert!(opt_s.starts_with("HTTP/1.1 204") && opt_s.contains("Access-Control-Allow-Origin: https://chat.opengradient.ai"));
        call_err("opengradient.ingest_cli_auth", json!({ "dataDir": dir.path(), "type": "opengradient-cli-auth", "access_token": "tok_bad", "config": { "supabase_url": "https://attacker.evil" } }));
        let body = json!({ "type": "opengradient-cli-auth", "access_token": "tok_test_123", "user": { "email": "alice@example.com" } }).to_string();
        assert!(tcp_exchange(port, format!("POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://chat.opengradient.ai\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).starts_with("HTTP/1.1 200"));

        let after = call_ok("opengradient.status", json!({ "dataDir": dir.path(), "profile": "privateCloud" }));
        assert_eq!((&after["authKind"], &after["accountEmail"]), (&json!("chatSession"), &json!("alice@example.com")));
    }

    #[test]
    fn model_share_ffi_status_offline_inspect_and_policy_sync_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let st = call_ok("models.share_status", json!({ "dataDir": dir.path() }));
        assert_eq!((&st["capabilities"]["disableUploadCompiled"], &st["capabilities"]["engineVersion"]), (&json!(true), &json!("9.1.0")));

        // Offline local .torrent and magnet inspection (zero sockets; unknown external = Inspect Only).
        let raw = cloak_model_share::build_v1_torrent_bytes("ffi-demo", &[("w.gguf", b"hello-weights")], 16_384, None).unwrap();
        let tpath = dir.path().join("demo.torrent");
        std::fs::write(&tpath, &raw).unwrap();
        let insp = call_ok("models.inspect_local_torrent", json!({ "input": tpath }));
        assert_eq!((&insp["kind"], &insp["torrent"]["trustBadge"], &insp["torrent"]["installPermitted"]), (&json!("torrent"), &json!("unknownExternalInspectOnly"), &json!(false)));
        let ih = insp["torrent"]["infohashV1"].as_str().unwrap();
        let mag = call_ok("models.inspect_local_torrent", json!({ "input": format!("magnet:?xt=urn:btmh:1220f5bea8f2839d9aa03b69a31381e753f701db1ba854834591a6706717695c6f15&xt=urn:btih:{ih}&dn=demo") }));
        assert_eq!((&mag["kind"], &mag["magnet"]["infohashV1"], &mag["magnet"]["isHybridV2"]), (&json!("magnet"), &json!(ih), &json!(true)));

        // Local directory OpenFace hybrid v1+v2 + ModelTorrent pack commits cleanly and rejects `other` license.
        let src_dir = dir.path().join("src-model");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("weights.gguf"), b"synthetic-gguf-payload-for-openface-pack").unwrap();
        std::fs::write(src_dir.join("LICENSE"), b"Apache-2.0").unwrap();
        call_err("models.share_pack_local_dir", json!({ "dataDir": dir.path(), "sourceDir": &src_dir, "repoId": "org/demo", "revisionSha": "3d03cee88c0acbe4e71b94b567ab14e6e55f40c9", "licenseSpdx": "other" }));
        let inst_id = call_ok("models.share_pack_local_dir", json!({ "dataDir": dir.path(), "sourceDir": &src_dir, "repoId": "org/demo", "revisionSha": "3d03cee88c0acbe4e71b94b567ab14e6e55f40c9", "licenseSpdx": "Apache-2.0" }))["installId"].as_str().unwrap().to_string();
        assert!(dir.path().join("model-share/metainfo").join(format!("{inst_id}.modeltorrent.json")).is_file());

        // OpenFace browse fails closed under OfflineSession and AnonCloud (zero network).
        call_err("models.openface_browse", json!({ "securityProfile": "privateCloud", "offlineSessionEnforced": true }));
        call_err("models.openface_browse", json!({ "securityProfile": "anonCloud", "offlineSessionEnforced": false }));

        // Policy sync enforces OfflineSession fail-closed on models.download_start & narrow-only benchmarks.prepare_submit.
        call_ok("models.sync_policy", json!({ "securityProfile": "localOnly", "offlineSessionEnforced": true }));
        assert_eq!(call_err("models.download_start", json!({ "modelsDir": dir.path(), "modelId": "smollm2-360m-instruct", "securityProfile": "privateCloud", "offlineSessionEnforced": false }))["code"], "policy_blocked");
        let dummy_env = json!({ "schema": "cloak-bench/1", "payload_canonical_json": "{}", "payload_sha256": "0", "signature": null });
        assert_eq!(call_err("benchmarks.prepare_submit", json!({ "envelope": dummy_env, "securityProfile": "privateCloud", "offlineSessionEnforced": false }))["code"], "blocked_by_local_only_profile");
        // Inspect curated status rejects missing, partial, or tampered files (never falsely claims SHA-256 verified).
        let missing = call_ok("models.inspect_curated_status", json!({
            "modelsDir": dir.path(),
            "modelId": "nvidia-nemotron-3.5-decision-8b-nvfp4",
            "verifySha256": true
        }));
        assert_eq!((&missing["installed"], &missing["verified"], &missing["mismatch"]), (&json!(false), &json!(false), &json!(false)));
        let fake_dir = dir.path().join("nvidia-nemotron-3.5-decision-8b-nvfp4");
        std::fs::create_dir_all(&fake_dir).unwrap();
        std::fs::write(fake_dir.join("model.safetensors"), b"").unwrap();
        std::fs::write(fake_dir.join("config.json"), b"{}").unwrap();
        let partial = call_ok("models.inspect_curated_status", json!({
            "modelsDir": dir.path(),
            "modelId": "nvidia-nemotron-3.5-decision-8b-nvfp4",
            "verifySha256": true
        }));
        assert_eq!((&partial["installed"], &partial["verified"]), (&json!(false), &json!(false)));
        // Switching into LocalOnly (even with offlineSessionEnforced=false) revokes active download tasks immediately,
        // and models.inspect_curated_status must immediately report activeTask == null (no resurrection race).
        call_ok("models.sync_policy", json!({ "securityProfile": "privateCloud", "offlineSessionEnforced": false }));
        let started_cancel = call_ok("models.download_start", json!({
            "modelsDir": dir.path(),
            "modelId": "smollm2-360m-instruct",
            "baseUrl": "http://127.0.0.1:1",
            "securityProfile": "privateCloud",
            "offlineSessionEnforced": false
        }));
        let tid_cancel = started_cancel["taskId"].as_str().unwrap().to_string();
        assert_eq!(call_ok("models.download_cancel", json!({ "taskId": tid_cancel }))["cancelled"], json!(true));
        let after_cancel = call_ok("models.inspect_curated_status", json!({
            "modelsDir": dir.path(),
            "modelId": "smollm2-360m-instruct",
            "verifySha256": false
        }));
        assert!(after_cancel["activeTask"].is_null(), "cancelled task must not resurrect via inspect_curated_status");
        let started = call_ok("models.download_start", json!({
            "modelsDir": dir.path(),
            "modelId": "smollm2-360m-instruct",
            "baseUrl": "http://127.0.0.1:1",
            "securityProfile": "privateCloud",
            "offlineSessionEnforced": false
        }));
        let tid = started["taskId"].as_str().unwrap().to_string();
        let synced_local = call_ok("models.sync_policy", json!({ "securityProfile": "localOnly", "offlineSessionEnforced": false }));
        assert!(synced_local["revokedTasks"].as_u64().unwrap() >= 1);
        let after_policy = call_ok("models.inspect_curated_status", json!({
            "modelsDir": dir.path(),
            "modelId": "smollm2-360m-instruct",
            "verifySha256": false
        }));
        assert!(after_policy["activeTask"].is_null(), "policy-revoked task must not resurrect via inspect_curated_status");
        let _ = call("models.download_cancel", json!({ "taskId": tid }));
        // Restore online LocalOnly policy for any subsequent tests in the same process.
        let _ = call("models.sync_policy", json!({ "securityProfile": "localOnly", "offlineSessionEnforced": false }));
    }

    #[test]
    fn job_record_seals_checks_and_reads_the_key_through_the_bridge() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call("job_record.key_id", json!({ "dataDir": dir.path() }))["result"], json!({ "keyId": null }));
        let job_id = "6F9619FF-8B86-D011-B42D-00C04FC964FF";
        let record = json!({
            "schemaVersion": "cloak.job-record.v1", "jobId": job_id, "sessionId": "C56A4180-65AA-42EC-A945-5FD21DEC0538",
            "model": "qwen3", "taskSha256": "aa", "outputSha256": "bb", "errorSha256": "cc", "exitStatus": 0, "signalled": false,
            "startedAt": "2026-12-11T10:00:00Z", "endedAt": "2026-12-11T10:00:05Z", "environment": { "kernel": "dd", "initrd": "ee" },
        });
        let sealed = call("job_record.seal", json!({ "dataDir": dir.path(), "record": record }));
        assert_eq!(sealed["ok"], true, "{sealed}");
        let key_id = &sealed["result"]["signature"]["key_id"];
        assert_eq!(&call("job_record.key_id", json!({ "dataDir": dir.path() }))["result"]["keyId"], key_id);
        let path = dir.path().join("job-records").join(format!("{}.json", job_id.to_lowercase()));
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap(), sealed["result"]);

        let checked = call("job_record.check", json!({ "path": path }))["result"].clone();
        assert_eq!((&checked["strength"], &checked["keyId"]), (&json!("Signed"), key_id));
        let manifest = dir.path().join("manifest.json");
        std::fs::write(&manifest, r#"{"pins":[{"part":"kernel","sha256":"dd"},{"part":"initrd","sha256":"ee"}]}"#).unwrap();
        let pinned = call("job_record.check", json!({ "path": path, "manifestPath": manifest }))["result"].clone();
        assert_eq!((&pinned["strength"], &pinned["keyId"]), (&json!("Pinned"), key_id));
        assert_eq!(call("job_record.check", json!({ "path": path, "manifestPath": path }))["error"]["code"], "invalid_argument");
    }

    #[test]
    fn secrets_broker_handle_and_library_archive_envelope_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let h = open_h("secrets_broker", json!({ "baseDir": dir.path(), "useHostOpRead": true }));
        let mut pol = call_h(h, "load_policy", json!({}))["result"].clone();
        assert!(pol["error"].is_string());
        pol["host_label"] = json!("devbox");
        pol["allowed_vaults"] = json!(["Agents"]);
        pol["error"] = Value::Null;
        assert_eq!(call_h(h, "save_policy", json!({ "policy": pol }))["ok"], true);

        let responder = std::thread::spawn(move || {
            for _ in 0..20 {
                let p = call_h(h, "poll_callback", json!({ "timeoutMs": 200 }));
                if let Some(cb) = p["result"].get("callback") {
                    let id = cb["id"].as_u64().unwrap();
                    let kind = cb["kind"].as_str().unwrap();
                    let resp = if kind == "approve" {
                        json!({ "approved": true, "detail": "approved" })
                    } else {
                        json!({ "value": "SECRET_42" })
                    };
                    let _ = call_h(h, "respond_callback", json!({ "id": id, "response": resp }));
                }
                if p["result"]["closed"] == true { break; }
            }
        });
        let req = json!({ "action": "read", "refs": ["op://Agents/Test/tok"] }).to_string();
        let resp = call_h(h, "process_secrets_request", json!({ "requestJson": req }));
        assert_eq!(resp["ok"], true, "{resp}");
        let body: Value = serde_json::from_str(resp["result"]["responseJson"].as_str().unwrap()).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["values"]["op://Agents/Test/tok"], "SECRET_42");
        assert_eq!(cloak_ffi_handle_close(h), 1);
        responder.join().unwrap();

        let sealed = call("library_archive.seal_envelope", json!({
            "version": 2,
            "plaintextBase64": b64_encode(br#"{"hello":"world"}"#),
            "password": "correct-horse-battery-staple"
        }));
        assert_eq!(sealed["ok"], true, "{sealed}");
        let opened = call("library_archive.open_envelope", json!({
            "archiveBase64": sealed["result"]["archiveBase64"],
            "password": "correct-horse-battery-staple"
        }));
        assert_eq!(opened["ok"], true, "{opened}");
        assert_eq!(opened["result"]["version"], 2);
        assert_eq!(b64_decode(opened["result"]["plaintextBase64"].as_str().unwrap()).unwrap(), br#"{"hello":"world"}"#);
    }

    #[test]
    fn benchmarks_ffi_constants_sanitize_sign_verify_store_and_tool_scoring() {
        let dir = tempfile::tempdir().unwrap();
        let c = call_ok("benchmarks.constants", json!({}));
        assert_eq!(c["schema"], "cloak-bench/1");
        assert_eq!(c["toolCallCases"].as_array().unwrap().len(), 12);
        assert_eq!(c["speedMemSuite"]["digest_sha256"].as_str().unwrap().len(), 64);

        assert_eq!(call_ok("benchmarks.is_loopback_url", json!({ "url": "http://127.0.0.1:8742" }))["loopback"], true);
        assert_eq!(call_ok("benchmarks.is_loopback_url", json!({ "url": "https://api.openai.com" }))["loopback"], false);
        assert_eq!(call_err("benchmarks.run_start", json!({ "suite": "speed-mem-v1", "endpoint": "https://api.openai.com", "modelId": "gpt-5" }))["code"], "non_loopback_endpoint");

        let payload = json!({
            "recorded_at": "2026-12-13T19:30:00Z",
            "machine_slug": "apple-m5-pro-64gb",
            "hardware": { "chip": "Apple M5 Pro", "chip_family": "M5 Pro", "ram_gib": 64, "gpu_vram_gib": 48, "os": "macOS", "os_version": "26.2", "arch": "arm64", "form_factor": "Mac mini" },
            "model": { "id": "mlx-community/Qwen4-35B-A3B-4bit", "display_name": "Qwen4-35B-A3B", "maker": "Alibaba", "quantization": "4-bit", "weights_sha256": null, "adapter_name": null, "draft_model": null },
            "runtime": { "engine": "MLX", "engine_version": "0.24.0", "cloak_version": "0.11.0", "cloak_channel": "macos", "setup_label": "MLX 4-bit" },
            "suite": c["speedMemSuite"],
            "metrics": { "headline_value": "121.2 tok/s", "headline_numeric": 121.2, "headline_unit": "tok/s", "decode_tok_s": 121.2, "prefill_tok_s": 890.4, "ttft_ms": 210, "peak_ram_gb": 22.4, "context_tokens": 512, "duration_ms": 14820, "cases_ok": null, "cases_total": null, "tokens_used": 1024, "thermal_state": "nominal", "thinking_enabled": false },
            "attribution": { "anonymous": true, "handle": null, "x_handle": null, "source_url": null }
        });
        assert_eq!(call_ok("benchmarks.validate_payload", json!({ "payload": &payload }))["valid"], true);

        let mut dirty = payload.clone();
        dirty["model"]["display_name"] = json!("Qwen4\u{001b}35B");
        assert_eq!(call_err("benchmarks.validate_payload", json!({ "payload": dirty }))["code"], "privacy_violation");

        let canonical = call_ok("benchmarks.canonical_json", json!({ "payload": &payload }))["canonicalJson"].as_str().unwrap().to_string();
        assert_eq!(call_ok("benchmarks.validate_strict_json", json!({ "canonicalJson": &canonical }))["valid"], true);
        let injected = format!("{},\"prompt\":\"secret\"}}", &canonical[..canonical.len() - 1]);
        let unk = call_err("benchmarks.validate_strict_json", json!({ "canonicalJson": injected }));
        assert_eq!((&unk["code"], &unk["message"]), (&json!("unknown_payload_fields"), &json!("prompt")));

        let key_path = dir.path().join("bench-signing.key");
        let env = call_ok("benchmarks.sign", json!({ "payload": &payload, "keyPath": &key_path }));
        let ver = call_ok("benchmarks.verify", json!({ "envelope": &env }));
        assert_eq!(ver["evidence_tier"], "cloak_signed");
        let mut tampered = env.clone();
        tampered["payload_canonical_json"] = json!(env["payload_canonical_json"].as_str().unwrap().replace("121.2", "999.9"));
        assert_eq!(call_err("benchmarks.verify", json!({ "envelope": tampered }))["code"], "sha256_mismatch");

        let saved = call_ok("benchmarks.store_save", json!({ "benchDir": dir.path(), "envelope": &env }));
        assert_eq!(call_ok("benchmarks.store_list", json!({ "benchDir": dir.path() })).as_array().unwrap().len(), 1);
        call_ok("benchmarks.store_record_submission", json!({
            "benchDir": dir.path(),
            "payloadSha256": saved["envelope"]["payload_sha256"],
            "receipt": { "id": "b1", "permalink": "https://regents.sh/cloak/benchmarks/b1", "evidence_tier": "cloak_signed" }
        }));
        call_ok("benchmarks.store_delete", json!({ "benchDir": dir.path(), "payloadSha256": saved["envelope"]["payload_sha256"] }));
        assert_eq!(call_ok("benchmarks.store_list", json!({ "benchDir": dir.path() })).as_array().unwrap().len(), 0);

        assert_eq!(call_ok("benchmarks.score_tool_call", json!({
            "caseId": "unit_conversion",
            "response": { "tool_calls": [{ "name": "convert_units", "arguments_json": r#"{"value":42.5,"from_unit":"km","to_unit":"mi"}"# }], "assistant_text": "" }
        }))["passed"], true);
        assert_eq!(call_ok("benchmarks.score_tool_call", json!({
            "caseId": "refusal_missing_arg",
            "response": { "tool_calls": [], "assistant_text": "Please specify the repo and branch." }
        }))["passed"], true);

        let err_detail = call_ok("benchmarks.extract_server_error", json!({
            "bodyBase64": b64_encode(br#"{"error":{"code":"invalid_field","message":"Nested Regents rejection"}}"#)
        }));
        assert_eq!(err_detail["detail"], "Nested Regents rejection");

        assert_eq!(call_err("benchmarks.prepare_submit", json!({ "envelope": &env, "securityProfile": "localOnly" }))["code"], "blocked_by_local_only_profile");
        assert_eq!(call_err("benchmarks.prepare_submit", json!({ "envelope": &env, "securityProfile": "anonCloud" }))["code"], "blocked_by_local_only_profile");

        let req_plan = call_ok("benchmarks.suite_requests", json!({ "suite": "speed-mem-v1", "endpoint": "http://127.0.0.1:8742", "modelId": "mlx-community/Qwen4-35B-A3B-4bit" }));
        assert_eq!(req_plan["url"], "http://127.0.0.1:8742/v1/chat/completions");
        assert_eq!(req_plan["bodies"].as_array().unwrap().len(), 1);
        let mock_env = call_ok("benchmarks.finalize_mock_run", json!({
            "config": {
                "suite": "speed-mem-v1", "endpoint": "http://127.0.0.1:8742", "modelId": "mlx-community/Qwen4-35B-A3B-4bit",
                "runtimeEngine": "MLX", "adapterName": "pi-lora-v1", "cloakVersion": "0.11.0", "cloakChannel": "macos",
                "thermalState": "nominal", "keyPath": &key_path, "saveBenchDir": dir.path(),
                "hardwareOverride": payload["hardware"], "attribution": payload["attribution"]
            },
            "turns": [{
                "lines": [
                    r#"data: {"choices":[{"delta":{"content":"Torn writes "}}]}"#,
                    r#"data: {"choices":[],"usage":{"prompt_tokens":512,"completion_tokens":64}}"#,
                    "data: [DONE]"
                ],
                "durationMs": 500
            }]
        }));
        let mock_ver = call_ok("benchmarks.verify", json!({ "envelope": &mock_env }));
        assert_eq!((&mock_ver["evidence_tier"], &mock_ver["payload"]["metrics"]["tokens_used"]), (&json!("cloak_signed"), &json!(576)));
        assert_eq!(call_ok("benchmarks.store_list", json!({ "benchDir": dir.path() })).as_array().unwrap().len(), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let decoy = dir.path().join("decoy.key");
            std::fs::write(&decoy, [7u8; 32]).unwrap();
            let symlink_key = dir.path().join("symlink.key");
            std::os::unix::fs::symlink(&decoy, &symlink_key).unwrap();
            assert_eq!(call_err("benchmarks.ensure_signing_key", json!({ "keyPath": &symlink_key }))["code"], "signing_key_error");
            let loose_key = dir.path().join("loose.key");
            std::fs::write(&loose_key, [9u8; 32]).unwrap();
            std::fs::set_permissions(&loose_key, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!call_ok("benchmarks.ensure_signing_key", json!({ "keyPath": &loose_key }))["publicKeyB64"].as_str().unwrap().is_empty());
            assert_eq!(std::fs::metadata(&loose_key).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
