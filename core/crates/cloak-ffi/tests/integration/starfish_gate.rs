use std::ffi::{CStr, CString};

use serde_json::{Value, json};

fn invoke(op: &str, params: Value) -> Value {
    let req = CString::new(json!({ "op": op, "params": params }).to_string()).unwrap();
    let ptr = unsafe { cloak_ffi::cloak_ffi_invoke(req.as_ptr()) };
    assert!(!ptr.is_null());
    let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
    unsafe { cloak_ffi::cloak_ffi_free_string(ptr) };
    serde_json::from_str(&text).unwrap()
}

#[test]
fn starfish_and_pqai_available_in_prod_with_tor_guards() {
    let _policy_guard = crate::FFI_POLICY_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = invoke(
        "models.sync_policy",
        json!({ "securityProfile": "privateCloud", "offlineSessionEnforced": false }),
    );
    let reg = invoke("starfish.registry", json!({}));
    assert_eq!(reg["ok"], true, "{reg}");
    let chk = invoke("starfish.review_checklist", json!({ "path": "STARFISH" }));
    assert_eq!(chk["ok"], true, "{chk}");

    // Fail closed on LocalOnly / missing Tor
    let live_blocked = invoke(
        "starfish.live_status",
        json!({
            "securityProfile": "localOnly",
            "offlineSessionEnforced": false,
            "torSocksProxy": "socks5h://127.0.0.1:9050",
            "requestId": "test-live-1"
        }),
    );
    assert_eq!(live_blocked["ok"], false, "{live_blocked}");
    assert_eq!(live_blocked["error"]["code"], "starfish_offline_blocked");

    let pq_missing_tor = invoke(
        "starfish.pq_coverage",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": null,
            "account": "0x0000000000000c9e1d42cbd694a1dd3715e22d83",
            "requestId": "test-pq-1"
        }),
    );
    assert_eq!(pq_missing_tor["ok"], false, "{pq_missing_tor}");
    assert_eq!(pq_missing_tor["error"]["code"], "starfish_needs_tor");

    let vanity = invoke(
        "starfish.mine_vanity_batch",
        json!({
            "scheme": "tacit_create3",
            "startNonce": 0,
            "iterations": 16
        }),
    );
    assert_eq!(vanity["ok"], true, "{vanity}");

    let cancel = invoke("starfish.cancel", json!({ "requestId": "test-live-1" }));
    assert_eq!(cancel["ok"], true, "{cancel}");

    // Regression test (Watchdog P1): synced AnonCloud policy MUST allow Tor-only starfish
    // reads through the profile gate (returning starfish_needs_tor when torSocksProxy is null,
    // NEVER starfish_offline_blocked), while synced LocalOnly / offline still fail closed.
    let sync_anon = invoke(
        "models.sync_policy",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false
        }),
    );
    assert_eq!(sync_anon["ok"], true, "{sync_anon}");

    let live_anon = invoke(
        "starfish.live_status",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": null,
            "requestId": "test-live-anon"
        }),
    );
    assert_eq!(live_anon["ok"], false, "{live_anon}");
    assert_eq!(live_anon["error"]["code"], "starfish_needs_tor");

    let pq_anon = invoke(
        "starfish.pq_coverage",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": null,
            "account": "0x0000000000000c9e1d42cbd694a1dd3715e22d83",
            "requestId": "test-pq-anon"
        }),
    );
    assert_eq!(pq_anon["ok"], false, "{pq_anon}");
    assert_eq!(pq_anon["error"]["code"], "starfish_needs_tor");

    let sync_local = invoke(
        "models.sync_policy",
        json!({
            "securityProfile": "localOnly",
            "offlineSessionEnforced": false
        }),
    );
    assert_eq!(sync_local["ok"], true, "{sync_local}");

    let live_local_override = invoke(
        "starfish.live_status",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": "socks5h://127.0.0.1:9050",
            "requestId": "test-live-local-override"
        }),
    );
    assert_eq!(live_local_override["ok"], false, "{live_local_override}");
    assert_eq!(
        live_local_override["error"]["code"],
        "starfish_offline_blocked"
    );

    let sync_offline = invoke(
        "models.sync_policy",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": true
        }),
    );
    assert_eq!(sync_offline["ok"], true, "{sync_offline}");

    let pq_offline_override = invoke(
        "starfish.pq_coverage",
        json!({
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": "socks5h://127.0.0.1:9050",
            "account": "0x0000000000000c9e1d42cbd694a1dd3715e22d83",
            "requestId": "test-pq-offline-override"
        }),
    );
    assert_eq!(pq_offline_override["ok"], false, "{pq_offline_override}");
    assert_eq!(
        pq_offline_override["error"]["code"],
        "starfish_offline_blocked"
    );
    let _ = invoke(
        "models.sync_policy",
        json!({ "securityProfile": "privateCloud", "offlineSessionEnforced": false }),
    );
}
