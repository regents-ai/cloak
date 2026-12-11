//! Panic-safe C-ABI static library bridging Regents Cloak's shared Rust `cloak-core`
//! and `cloak-door` engines to native macOS Swift (`CCloakFFI`).
//!
//! Strictly production-clean: exports only the 6 generic C-ABI symbols declared in
//! `include/cloak_ffi.h` and zero dev-only wallet / proof symbols.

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

mod dispatch;
mod handles;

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

/// Rust-native convenience helper for tests and embedded callers.
pub fn invoke_json(request_json: &str) -> String {
    let res = serde_json::from_str::<InvokeRequest>(request_json)
        .map_err(|e| FfiError::invalid(format!("invalid request JSON: {e}")))
        .and_then(|req| dispatch::dispatch(&req.op, req.params));
    response_json(res)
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
    let out = catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { read_c_str(request_json, "request_json") }?;
        let req: InvokeRequest = serde_json::from_str(&raw)
            .map_err(|e| FfiError::invalid(format!("invalid request JSON: {e}")))?;
        dispatch::dispatch(&req.op, req.params)
    }));
    match out {
        Ok(res) => to_c_string(response_json(res)),
        Err(_) => to_c_string(response_json(Err(FfiError::new("panic", "internal FFI panic")))),
    }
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
        let cfg = if config_json.is_null() {
            Value::Object(Default::default())
        } else {
            let raw = unsafe { read_c_str(config_json, "config_json") }?;
            if raw.trim().is_empty() {
                Value::Object(Default::default())
            } else {
                serde_json::from_str::<Value>(&raw)
                    .map_err(|e| FfiError::invalid(format!("invalid config JSON: {e}")))?
            }
        };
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
    let out = catch_unwind(AssertUnwindSafe(|| {
        let op_str = unsafe { read_c_str(op, "op") }?;
        let params = if params_json.is_null() {
            Value::Object(Default::default())
        } else {
            let raw = unsafe { read_c_str(params_json, "params_json") }?;
            if raw.trim().is_empty() {
                Value::Object(Default::default())
            } else {
                serde_json::from_str::<Value>(&raw)
                    .map_err(|e| FfiError::invalid(format!("invalid params JSON: {e}")))?
            }
        };
        handles::invoke(handle, &op_str, params)
    }));
    match out {
        Ok(res) => to_c_string(response_json(res)),
        Err(_) => to_c_string(response_json(Err(FfiError::new("panic", "internal FFI panic")))),
    }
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
        let raw = take_c_str(unsafe { cloak_ffi_invoke(req.as_ptr()) });
        serde_json::from_str(&raw).unwrap()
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
        let rec = call("models.recommended", json!({ "ramBytes": 24u64 << 30, "engineBuild": 13000 }));
        assert_eq!(rec["ok"], true);
        assert!(!rec["result"].as_array().unwrap().is_empty());

        let ov = call("models.user_overrides", json!({ "path": "/nonexistent/models.user.toml" }));
        assert_eq!(ov["ok"], true);

        let route = call(
            "failover.select_route",
            json!({ "preset": "fast", "profile": "localOnly", "prompt": "hi", "localReady": true }),
        );
        assert_eq!(route["ok"], true);
        assert_eq!(route["result"]["routes"][0], "local");

        let out = call(
            "failover.classify_outcome",
            json!({ "route": "near", "errorCode": "user_cancelled", "acceptedPaidWork": false }),
        );
        assert_eq!(out["ok"], true);
        assert_eq!(out["result"]["kind"], "userCancelled");
        assert_eq!(out["result"]["cooldownSecs"], 0);

        let eval = call(
            "local_server.evaluate_targets",
            json!({
                "candidates": [{
                    "providerId": "Ollama", "endpointId": "http://127.0.0.1:11434", "exactModelId": "m",
                    "advertisedCapabilities": ["chat"], "servingContextLimit": 4096,
                    "observedAtUnix": 100, "source": "providerDeclared"
                }],
                "requirements": {
                    "operation": "/v1/chat/completions", "requiredInputModalities": ["text", "image"],
                    "strictCapabilityMatching": true
                },
                "nowUnix": 110
            }),
        );
        assert_eq!(eval["ok"], true);
        assert!(eval["result"]["selected"].is_null());

        let dec = call(
            "decisions.evaluate",
            json!({ "input": "NDA trade secret", "predicate": "contains_proprietary_secrets" }),
        );
        assert_eq!(dec["ok"], true);
        assert_eq!(dec["result"]["result"], true);

        let tmp = tempfile::tempdir().unwrap();
        let st = call("kv_cache.status", json!({ "dir": tmp.path() }));
        assert_eq!(st["ok"], true);
        assert_eq!(st["result"]["mode"], "ephemeral");
        let sh = call("kv_cache.shred_all", json!({ "dir": tmp.path() }));
        assert_eq!(sh["ok"], true);

        let upd = call(
            "models.check_updates",
            json!({ "profile": "localOnly", "modelsDir": tmp.path() }),
        );
        assert_eq!(upd["ok"], false);

        // Taskmarket FFI actions roundtrip
        let tm_dir = tmp.path().join("tm-ffi");
        let snap = call("taskmarket.snapshot", json!({ "dataDir": tm_dir }));
        assert_eq!(snap["ok"], true);
        assert_eq!(snap["result"]["capabilities"]["xmtpEnabled"], false);
        assert_eq!(snap["result"]["networkGate"]["allowed"], false);

        let upd_cfg = call("taskmarket.update_config", json!({
            "dataDir": tm_dir, "enabled": true, "securityProfile": "privateCloud",
            "requireTor": false, "walletAddress": "0x000000000000000000000000000000000000dEaD"
        }));
        assert_eq!(upd_cfg["ok"], true);
        assert_eq!(upd_cfg["result"]["networkGate"]["allowed"], true);

        let pin = call("taskmarket.pin_withdrawal", json!({
            "dataDir": tm_dir, "chainId": 84532, "address": "0x000000000000000000000000000000000000dEaD"
        }));
        assert_eq!(pin["ok"], true);
        let ver = call("taskmarket.verify_withdrawal", json!({
            "dataDir": tm_dir, "chainId": 84532, "serverReported": "0x000000000000000000000000000000000000dEaD"
        }));
        assert_eq!(ver["result"]["verified"], true);

        let prep = call("taskmarket.prepare_op", json!({
            "dataDir": tm_dir, "kind": "acceptSubmission", "taskId": "task-9",
            "workerAddress": "0x000000000000000000000000000000000000dEaD",
            "body": { "worker": "0x000000000000000000000000000000000000dEaD" },
            "escrowMicroUsd": 100000, "feeCeilingMicroUsd": 5000
        }));
        assert_eq!(prep["ok"], true);
        assert_eq!(prep["result"]["exactEffect"], "Pay this worker for this task");
        let op_id = prep["result"]["opId"].as_str().unwrap();
        let appr = call("taskmarket.approve_op", json!({ "dataDir": tm_dir, "opId": op_id, "biometricVerified": true }));
        assert_eq!((appr["ok"].clone(), appr["result"]["approvedByHuman"].clone(), appr["result"]["biometricVerified"].clone()), (json!(true), json!(true), json!(true)));
        let raw_t = json!({ "id": "tm-1", "title": "Code Rust", "description": "Fix parser", "tags": ["rust", "coding"], "rewardMicroUsd": "2000000" });
        let ws = call("taskmarket.create_isolated_workspace", json!({ "dataDir": tm_dir, "rawTask": raw_t }));
        assert_eq!(ws["ok"], true);
        let rec_m = call("taskmarket.recommend_model", json!({ "dataDir": tm_dir, "rawTask": raw_t, "hostRamGib": 36 }));
        assert_eq!(rec_m["result"]["adapterId"], "qwen3.8-27b-super-adapter");
        let ro = call("taskmarket.record_outcome", json!({ "dataDir": tm_dir, "taskId": "tm-1", "category": "coding", "tags": ["rust"], "modelId": "qwen38-27b-vmlx", "accepted": true, "rating": 92, "netRewardMicroUsd": 2000000, "computeSecs": 600, "winningNotes": "Solid Rust fix" }));
        assert_eq!(ro["result"]["playbookCount"], 1);
        let mp = call("taskmarket.match_playbook", json!({ "dataDir": tm_dir, "category": "coding", "tags": ["rust"] }));
        assert_eq!(mp["result"]["matches"].as_array().unwrap().len(), 1);
        let ex = call("taskmarket.export_lora_jsonl", json!({ "dataDir": tm_dir, "outputPath": tmp.path().join("out.jsonl") }));
        assert_eq!(ex["result"]["exportedCount"], 1);
    }

    #[test]
    fn provider_registry_prime_catalog_openrouter_and_grants_ffi_roundtrip() {
        let defs = call("providers.list_definitions", json!({}));
        assert_eq!(defs["ok"], true);
        assert_eq!(defs["result"].as_array().unwrap().len(), 16);
        let prime_m = call("providers.privacy_matrix", json!({ "providerId": "prime_inference" }));
        assert!(prime_m["result"]["localSpendCapDisclaimer"].as_str().unwrap().contains("enforced locally"));
        assert!(!prime_m["result"]["modes"].as_array().unwrap().is_empty());
        let tax = call("providers.privacy_taxonomy", json!({ "torRunning": true, "openrouterRequireZdr": true }));
        assert_eq!(tax["ok"], true);
        assert_eq!(tax["result"]["tags"].as_array().unwrap().len(), 6);
        let prep = call("providers.compat_prepare_request", json!({ "route": "openRouter", "suffix": "/chat/completions", "method": "POST", "body": { "model": "m", "messages": [] }, "openrouterRequireZdr": true }));
        assert_eq!(prep["result"]["body"]["provider"]["allow_fallbacks"], false);
        let bad_url = call("providers.validate_url", json!({ "providerId": "prime_inference", "url": "https://evil.example/api/v1/models" }));
        assert_eq!(bad_url["result"]["allowed"], false);
        let parsed = call("prime.parse_models", json!({ "body": r#"{"data":[{"id":"qwen/qwen3-235b-a22b","owned_by":"prime-intellect"},{"id":"openai/gpt-5","owned_by":"openai"}]}"# }));
        assert_eq!(parsed["result"][0]["hostClass"], "primeHosted");
        assert_eq!(parsed["result"][1]["hostClass"], "primeGateway");
        let zdr = call("openrouter.zdr_status", json!({ "zdrRequested": true, "safetyRetentionDisabled": null }));
        assert_eq!(zdr["result"]["status"], "safetyRetentionPossible");
        let cat = call("catalog.load_verified", json!({}));
        assert_eq!(cat["result"]["schemaVersion"], 1);
        // P0: openrouter.start_pkce retains verifier in bounded session map for consume_pkce (single-use).
        let pkce = call("openrouter.start_pkce", json!({ "callbackPort": 45123 }));
        assert_eq!(pkce["ok"], true);
        let state = pkce["result"]["state"].as_str().unwrap().to_string();
        let consumed = call("openrouter.consume_pkce", json!({ "state": state, "code": "auth-code-1" }));
        assert_eq!(consumed["ok"], true);
        assert!(!consumed["result"]["exchangeBody"]["code_verifier"].as_str().unwrap().is_empty());
        let replay = call("openrouter.consume_pkce", json!({ "state": state, "code": "auth-code-1" }));
        assert_eq!(replay["ok"], false);

        // P0: failover.select_route uses shared persistent ProviderHealth across calls.
        let rec = call("failover.record_outcome", json!({ "route": "near", "failure": "near_unavailable" }));
        assert_eq!(rec["ok"], true);
        let sel = call("failover.select_route", json!({
            "preset": "fast", "profile": "privateCloud", "localReady": false,
            "readyRoutes": ["near", "venice"]
        }));
        assert_eq!(sel["ok"], true);
        assert_eq!(sel["result"]["routes"][0], "venice", "cooled-down near must sort behind healthy venice");
        let _ = call("failover.record_outcome", json!({ "route": "near" }));

        let prime_home = tempfile::tempdir().unwrap();
        let w = call("agents.wire", json!({
            "tool": { "id": "prime-agent", "name": "Prime Agent", "path": "/usr/local/bin/prime-agent", "wired": false, "wsl": false },
            "apiKey": "cloak-testkey", "baseUrl": "http://127.0.0.1:8742", "openaiBaseUrl": "http://127.0.0.1:8742/v1",
            "home": prime_home.path(),
            "primeModel": { "name": "Cloak (Local · Qwen 3.5 4B)", "contextWindow": 32768, "maxTokens": 8192, "reasoning": true, "input": ["text", "image"], "compat": { "supportsStore": false, "supportsDeveloperRole": false, "supportsReasoningEffort": true, "supportsUsageInStreaming": false, "maxTokensField": "max_tokens", "supportsStrictMode": false, "sendSessionAffinityHeaders": false, "supportsLongCacheRetention": false } }
        }));
        assert_eq!(w["ok"], true);
        let s = call("agents.sync_prime_profile", json!({
            "openaiBaseUrl": "http://127.0.0.1:8742/v1", "home": prime_home.path(),
            "primeModel": { "name": "Cloak (NEAR · GLM 5.3 Flash)", "contextWindow": 1048576, "maxTokens": 16384, "reasoning": true, "input": ["text", "image"], "compat": { "supportsStore": false, "supportsDeveloperRole": false, "supportsReasoningEffort": false, "supportsUsageInStreaming": false, "maxTokensField": "max_tokens", "supportsStrictMode": false, "sendSessionAffinityHeaders": false, "supportsLongCacheRetention": false } }
        }));
        assert_eq!((s["ok"].clone(), s["result"]["changed"].clone()), (json!(true), json!(true)));
    }

    #[test]
    fn local_model_studio_and_network_policy_ffi_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        // 1. Network policy verdict distinguishes LocalOnly provisioning vs leak vs offline session
        let prov = call("security_profile.evaluate_network_policy", json!({
            "profile": "localOnly", "torState": "off", "torBps": 0, "directBps": 4096,
            "hasExternalSocket": true, "hasDirectSocket": true,
            "firstSocketLabel": "cloak -> huggingface.co:443", "provisioningActive": true, "offlineSessionEnforced": false
        }));
        assert_eq!(prov["ok"], true);
        assert_eq!(prov["result"]["verdict"], "authorizedProvisioning");
        assert_eq!(prov["result"]["isAnomaly"], false);

        let off = call("security_profile.evaluate_network_policy", json!({
            "profile": "localOnly", "torState": "off", "torBps": 0, "directBps": 256,
            "hasExternalSocket": true, "hasDirectSocket": true,
            "provisioningActive": true, "offlineSessionEnforced": true
        }));
        assert_eq!(off["result"]["verdict"], "offlineSessionLeak");
        assert_eq!(off["result"]["isAnomaly"], true);

        // Hermes 1.0.0 FFI status -> wire -> audit -> unwire roundtrip in temp home
        let h_home = tmp.path().join("hermes-home");
        std::fs::create_dir_all(h_home.join(".hermes/memories")).unwrap();
        std::fs::write(h_home.join(".hermes/memories/USER.md"), "Email dev@hermes.example\n").unwrap();
        let st = call("agents.hermes_status", json!({
            "home": h_home, "openaiBaseUrl": "http://127.0.0.1:8742/v1",
            "contextMcpUrl": "http://127.0.0.1:8742/v1/context/mcp", "searchDirs": [], "checkAppBundles": false
        }));
        assert_eq!(st["ok"], true);
        assert_eq!(st["result"]["detected"], true);
        let wired = call("agents.wire_hermes", json!({
            "home": h_home, "dataDir": tmp.path().join("data"), "apiKey": "cloak-test-key",
            "baseUrl": "http://127.0.0.1:8742", "openaiBaseUrl": "http://127.0.0.1:8742/v1",
            "contextMcpUrl": "http://127.0.0.1:8742/v1/context/mcp",
            "options": { "switchActiveModel": true, "wireContextMcp": true, "localAuxEnabled": true, "installPlugin": true }
        }));
        assert_eq!(wired["ok"], true);
        assert_eq!(wired["result"]["activeModelSwitched"], true);
        assert_eq!(wired["result"]["localAuxEnabled"], true);
        let audit = call("agents.audit_hermes_cloud_migration", json!({ "home": h_home }));
        assert_eq!(audit["ok"], true);
        assert_eq!(audit["result"]["clean"], false);
        assert!(audit["result"]["piiFindingCount"].as_u64().unwrap() >= 1);
        let unwired = call("agents.unwire_hermes", json!({ "home": h_home }));
        assert_eq!(unwired["ok"], true);
        assert_eq!(unwired["result"]["changed"], true);

        // Local AI Power FFI roundtrip: tool healing, lean mode, LoRA planner
        let healed = call("local_ai.heal_tool_calls", json!({
            "completionJson": r#"{"choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"README.md\"}}</tool_call>"}}]}"#,
            "declaredTools": ["read_file"], "scanSecrets": true
        }));
        assert_eq!(healed["ok"], true);
        assert_eq!(healed["result"]["healedCount"], 1);
        let plan = call("local_ai.estimate_lora_plan", json!({
            "modelWeightBytes": 8589934592u64, "contextLength": 4096, "hostRamBytes": 51539607552u64
        }));
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["result"]["fits"], true);

        // 2. Local GGUF offline inspection, side-by-side pinning, and Connected App spec export
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &16u64.to_le_bytes(), &2u64.to_le_bytes()].concat();
        let ps = |b: &mut Vec<u8>, s: &str| { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); };
        ps(&mut raw, "general.architecture"); raw.extend_from_slice(&8u32.to_le_bytes()); ps(&mut raw, "qwen3");
        ps(&mut raw, "qwen3.context_length"); raw.extend_from_slice(&4u32.to_le_bytes()); raw.extend_from_slice(&16_384u32.to_le_bytes());
        let gguf_path = tmp.path().join("local-qwen3-q4_k_m.gguf");
        std::fs::write(&gguf_path, &raw).unwrap();

        let inspected = call("models.inspect_local_gguf", json!({ "path": gguf_path, "hostRamBytes": 34_359_738_368u64 }));
        assert_eq!(inspected["ok"], true);
        assert_eq!(inspected["result"]["compatibility"]["status"], "supported");
        let artifact = inspected["result"].clone();
        let art_id = artifact["artifactId"].as_str().unwrap().to_string();

        let pinned = call("models.pin_artifact", json!({ "dataDir": tmp.path(), "artifact": artifact }));
        assert_eq!(pinned["ok"], true);
        assert_eq!(pinned["result"]["addedSideBySide"], true);

        let spec = call("models.connected_app_spec", json!({ "dataDir": tmp.path(), "artifactId": art_id }));
        assert_eq!(spec["ok"], true);
        assert_eq!(spec["result"]["contextWindow"], 16_384);

        // 3. Offline session blocks online HF search cleanly via FFI
        let blocked = call("models.search_hf_gguf", json!({ "query": "qwen3", "securityProfile": "localOnly", "offlineSessionEnforced": true }));
        assert_eq!(blocked["ok"], false);
        assert!(blocked["error"]["message"].as_str().unwrap().contains("Offline Session"));

        // 4. Mobile companion export + portable recipe roundtrip + offline readiness + cloud escalation bundle
        let mob = call("models.export_mobile_mesh_models", json!({ "dataDir": tmp.path() }));
        assert_eq!(mob["ok"], true);
        assert_eq!(mob["result"].as_array().unwrap().len(), 1);

        let recipe = call("models.export_recipe_bundle", json!({ "dataDir": tmp.path(), "artifactId": art_id, "sourceDeviceLabel": "M4 Max" }));
        assert_eq!(recipe["ok"], true);
        let recipe_str = serde_json::to_string(&recipe["result"]).unwrap();
        let tmp2 = tempfile::tempdir().unwrap();
        let imp = call("models.import_recipe_bundle", json!({ "dataDir": tmp2.path(), "recipeJson": recipe_str }));
        assert_eq!(imp["ok"], true);
        assert_eq!(imp["result"]["artifact"]["filesVerified"], false);

        let ready = call("models.offline_readiness", json!({
            "workflowName": "Local Chat", "securityProfile": "localOnly", "offlineSessionEnforced": true,
            "hasVerifiedLocalModel": true, "activeModelLabel": "Qwen3", "localEngineAvailable": true,
            "ragFolderCount": 1, "requiresRagFolders": true, "offlineDatasetCount": 0, "requiresOfflineDataset": false
        }));
        assert_eq!(ready["result"]["readyOffline"], true);

        let esc = call("models.prepare_cloud_escalation", json!({
            "securityProfile": "privateCloud", "offlineSessionEnforced": false,
            "destinationRoute": "near", "targetModel": "deepseek",
            "selectedPrompt": "Compare those two options above", "earlierTurnsOmitted": 3
        }));
        assert_eq!(esc["ok"], true);
        assert_eq!(esc["result"]["singleTurnOnly"], true);
        assert!(esc["result"]["completenessWarning"].is_string());

        // 5. Hermes Phase 2 FFI roundtrip (scrubbed cloud bundle + remote MCP lease lifecycle)
        let h_home = tmp.path().join("hermes-home");
        std::fs::create_dir_all(h_home.join(".hermes/memories")).unwrap();
        std::fs::write(h_home.join(".hermes/memories/USER.md"), "Email: dev@acme.example\n").unwrap();
        let b_out = tmp.path().join("hermes-export");
        let exp = call("agents.export_hermes_cloud_bundle", json!({ "home": h_home, "outputDir": b_out, "maskPii": true }));
        assert_eq!(exp["ok"], true);
        assert_eq!(exp["result"]["totalPiiMasked"], 1);
        let mk = call("agents.hermes_remote_mcp_create", json!({ "dataDir": tmp.path(), "doorPort": 8742, "label": "VPS", "ttlMinutes": 30, "securityProfile": "privateCloud" }));
        assert_eq!(mk["ok"], true);
        let tok = mk["result"]["oneTimeToken"].as_str().unwrap();
        let val_res = call("agents.hermes_remote_mcp_validate", json!({ "dataDir": tmp.path(), "token": tok, "securityProfile": "privateCloud" }));
        assert_eq!(val_res["result"]["label"], "VPS");
        let rev = call("agents.hermes_remote_mcp_revoke", json!({ "dataDir": tmp.path() }));
        assert_eq!(rev["result"]["revoked"], 1);
    }

    #[test]
    fn orbio_suite_ffi_roundtrip_and_profile_guards() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let st = call("orbio.status", json!({ "dataDir": data_dir, "profile": "privateCloud" }));
        assert_eq!(st["ok"], true);
        assert_eq!(st["result"]["connection"]["state"], "disconnected");
        assert_eq!(st["result"]["connection"]["clientId"], "orbio_app_5lT7ZcfV-CrUUIpb8hw2-w");

        let blocked = call("orbio.start_oauth", json!({
            "dataDir": data_dir, "profile": "localOnly", "redirectUri": "cloak://oauth/orbio/callback"
        }));
        assert_eq!(blocked["ok"], false);
        assert_eq!(blocked["error"]["code"], "security_profile_blocked");

        let started = call("orbio.start_oauth", json!({
            "dataDir": data_dir, "profile": "privateCloud", "redirectUri": "cloak://oauth/orbio/callback",
            "extraScopes": ["tools", "infra"]
        }));
        assert_eq!(started["ok"], true);
        let auth_url = started["result"]["authUrl"].as_str().unwrap();
        assert!(auth_url.contains("client_id=orbio_app_5lT7ZcfV-CrUUIpb8hw2-w"));
        assert!(auth_url.contains("code_challenge_method=S256"));

        let bad_inc = call("orbio.validate_incognito_request", json!({
            "body": { "stream": true, "messages": [{ "role": "user", "content": "hello" }] }
        }));
        assert_eq!(bad_inc["ok"], false);
        assert_eq!(bad_inc["error"]["code"], "capability_unsupported");

        let good_inc = call("orbio.validate_incognito_request", json!({
            "body": { "messages": [{ "role": "user", "content": "Analyze this text" }], "max_tokens": 512 }
        }));
        assert_eq!(good_inc["ok"], true);
        assert_eq!(good_inc["result"]["prompt"], "Analyze this text");
    }

    #[test]
    fn opengradient_dual_track_ffi_roundtrip_and_profile_guards() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = call("opengradient.status", json!({ "dataDir": dir.path(), "profile": "localOnly" }));
        assert_eq!(blocked["ok"], true);
        assert_eq!(blocked["result"]["allowedInCurrentProfile"], false);
        let ok = call("opengradient.status", json!({ "dataDir": dir.path(), "profile": "privateCloud" }));
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["result"]["allowedInCurrentProfile"], true);
        assert_eq!(ok["result"]["settlementMode"], "private");
        let models = call("opengradient.list_models", json!({ "dataDir": dir.path() }));
        assert!(models["result"].as_array().unwrap().len() >= 8);
        let bad_pin = call("opengradient.set_pcr_pin", json!({ "dataDir": dir.path(), "pcrHash": "not-hex" }));
        assert_eq!(bad_pin["ok"], false);
        let good_pin = call("opengradient.set_pcr_pin", json!({ "dataDir": dir.path(), "pcrHash": "0x1111111111111111111111111111111111111111111111111111111111111111" }));
        assert_eq!(good_pin["ok"], true);

        let blocked_auth = call("opengradient.start_cli_auth", json!({ "dataDir": dir.path(), "profile": "localOnly", "callbackPort": 0 }));
        assert_eq!(blocked_auth["ok"], false);
        assert_eq!(blocked_auth["error"]["code"], "profile_blocked");

        let started = call("opengradient.start_cli_auth", json!({ "dataDir": dir.path(), "profile": "privateCloud", "callbackPort": 0 }));
        assert_eq!(started["ok"], true, "start_cli_auth failed: {started}");
        let port = started["result"]["callbackPort"].as_u64().unwrap() as u16;
        assert!(port > 0);
        assert!(started["result"]["authUrl"].as_str().unwrap().contains(&port.to_string()));

        // M3 regression: missing profile fails closed to LocalOnly
        let default_blocked = call("opengradient.status", json!({ "dataDir": dir.path() }));
        assert_eq!(default_blocked["result"]["allowedInCurrentProfile"], false);

        // Simulate cross-origin attack (must be rejected with 403) + legit browser CORS preflight + POST callback.
        use std::io::{Read, Write};
        let mut resp = [0u8; 512];
        let mut evil = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        evil.write_all(b"POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\n{}").unwrap();
        let n = evil.read(&mut resp).unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 403"));

        let mut opt = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        opt.write_all(b"OPTIONS /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://chat.opengradient.ai\r\n\r\n").unwrap();
        let n = opt.read(&mut resp).unwrap();
        let opt_s = String::from_utf8_lossy(&resp[..n]);
        assert!(opt_s.starts_with("HTTP/1.1 204") && opt_s.contains("Access-Control-Allow-Origin: https://chat.opengradient.ai"));

        let bad_sb = call("opengradient.ingest_cli_auth", json!({
            "dataDir": dir.path(),
            "type": "opengradient-cli-auth",
            "access_token": "tok_bad",
            "config": { "supabase_url": "https://attacker.evil" }
        }));
        assert_eq!(bad_sb["ok"], false);

        let body = json!({ "type": "opengradient-cli-auth", "access_token": "tok_test_123", "user": { "email": "alice@example.com" } }).to_string();
        let mut post = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(post, "POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://chat.opengradient.ai\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
        let n = post.read(&mut resp).unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 200"));

        let after = call("opengradient.status", json!({ "dataDir": dir.path(), "profile": "privateCloud" }));
        assert_eq!(after["result"]["authKind"], "chatSession");
        assert_eq!(after["result"]["accountEmail"], "alice@example.com");
    }

    #[test]
    fn model_share_ffi_status_offline_inspect_and_policy_sync_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let st = call("models.share_status", json!({ "dataDir": dir.path() }));
        assert_eq!(st["ok"], true, "models.share_status failed: {st}");
        assert_eq!(st["result"]["capabilities"]["disableUploadCompiled"], true);
        assert_eq!(st["result"]["capabilities"]["engineVersion"], "9.1.0");

        // Offline local .torrent and magnet inspection (zero sockets; unknown external = Inspect Only).
        let raw = cloak_model_share::build_v1_torrent_bytes("ffi-demo", &[("w.gguf", b"hello-weights")], 16_384, None).unwrap();
        let tpath = dir.path().join("demo.torrent");
        std::fs::write(&tpath, &raw).unwrap();
        let insp = call("models.inspect_local_torrent", json!({ "input": tpath }));
        assert_eq!(insp["ok"], true);
        assert_eq!(insp["result"]["kind"], "torrent");
        assert_eq!(insp["result"]["torrent"]["trustBadge"], "unknownExternalInspectOnly");
        assert_eq!(insp["result"]["torrent"]["installPermitted"], false);
        let ih = insp["result"]["torrent"]["infohashV1"].as_str().unwrap();
        let mag = call("models.inspect_local_torrent", json!({ "input": format!("magnet:?xt=urn:btmh:1220f5bea8f2839d9aa03b69a31381e753f701db1ba854834591a6706717695c6f15&xt=urn:btih:{ih}&dn=demo") }));
        assert_eq!(mag["ok"], true);
        assert_eq!(mag["result"]["kind"], "magnet");
        assert_eq!(mag["result"]["magnet"]["infohashV1"], ih);
        assert_eq!(mag["result"]["magnet"]["isHybridV2"], true);

        // Local directory OpenFace hybrid v1+v2 + ModelTorrent pack commits cleanly and rejects `other` license.
        let src_dir = dir.path().join("src-model");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("weights.gguf"), b"synthetic-gguf-payload-for-openface-pack").unwrap();
        std::fs::write(src_dir.join("LICENSE"), b"Apache-2.0").unwrap();
        let bad_lic = call("models.share_pack_local_dir", json!({
            "dataDir": dir.path(), "sourceDir": &src_dir, "repoId": "org/demo",
            "revisionSha": "3d03cee88c0acbe4e71b94b567ab14e6e55f40c9", "licenseSpdx": "other"
        }));
        assert_eq!(bad_lic["ok"], false);
        let packed = call("models.share_pack_local_dir", json!({
            "dataDir": dir.path(), "sourceDir": &src_dir, "repoId": "org/demo",
            "revisionSha": "3d03cee88c0acbe4e71b94b567ab14e6e55f40c9", "licenseSpdx": "Apache-2.0"
        }));
        assert_eq!(packed["ok"], true, "share_pack_local_dir failed: {packed}");
        let inst_id = packed["result"]["installId"].as_str().unwrap();
        assert!(dir.path().join("model-share/metainfo").join(format!("{inst_id}.modeltorrent.json")).is_file());

        // OpenFace browse fails closed under OfflineSession and AnonCloud (zero network).
        let off_browse = call("models.openface_browse", json!({ "securityProfile": "privateCloud", "offlineSessionEnforced": true }));
        assert_eq!(off_browse["ok"], false);
        let anon_browse = call("models.openface_browse", json!({ "securityProfile": "anonCloud", "offlineSessionEnforced": false }));
        assert_eq!(anon_browse["ok"], false);

        // Policy sync enforces OfflineSession fail-closed on models.download_start.
        let sync = call("models.sync_policy", json!({ "securityProfile": "localOnly", "offlineSessionEnforced": true }));
        assert_eq!(sync["ok"], true);
        let blocked = call("models.download_start", json!({ "modelsDir": dir.path(), "modelId": "smollm2-360m-instruct", "securityProfile": "privateCloud", "offlineSessionEnforced": false }));
        assert_eq!(blocked["ok"], false);
        assert_eq!(blocked["error"]["code"], "policy_blocked");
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
}
