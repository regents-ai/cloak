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
fn seal_dispatch_available_in_prod_with_mainnet_locked_and_aztec_excluded() {
    let catalog = invoke("providers.integration_catalog", json!({}));
    assert_eq!(catalog["ok"], true, "{catalog}");
    let items = catalog["result"].as_array().unwrap();
    let has_seal = items.iter().any(|item| item["id"] == "seal_pool");
    let has_aztec = items
        .iter()
        .any(|item| item["id"].as_str().unwrap_or("").contains("aztec"));
    assert!(has_seal, "default catalog must expose seal_pool");
    assert!(!has_aztec, "catalog must never expose aztec");

    let reg = invoke(
        "seal.registry",
        json!({ "hostRamBytes": 17_179_869_184u64 }),
    );
    assert_eq!(reg["ok"], true, "{reg}");
    assert_eq!(reg["result"]["chainId"], 11_155_111);
    assert_eq!(reg["result"]["mainnetAudited"], false);
    assert_eq!(reg["result"]["positions"].as_array().unwrap().len(), 12);
    assert!(
        reg["result"]["securityDisclosure"]
            .as_str()
            .unwrap()
            .contains("Sepolia testnet preview only")
    );
    assert!(
        reg["result"]["backupWarning"]
            .as_str()
            .unwrap()
            .contains("24 recovery words alone do NOT recover")
    );

    // Hard-block Ethereum Mainnet (chainId 1)
    let mainnet = invoke(
        "seal.validate_config",
        json!({
            "rawJson": r#"{"chainId":1,"pool":"0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93"}"#
        }),
    );
    assert_eq!(mainnet["ok"], false, "{mainnet}");
    assert_eq!(mainnet["error"]["code"], "seal_mainnet_blocked");

    let tmp = std::env::temp_dir();
    let cfg_path = tmp.join("seal-config.json");
    let db_path = tmp.join("seal-wallet.json");
    let key_file = tmp.join("seal.key");
    let work_dir = tmp.join("seal-work");

    // LocalOnly fail-closed on command planning
    let local_blocked = invoke(
        "seal.plan_command",
        json!({
            "action": { "kind": "balance" },
            "securityProfile": "localOnly",
            "offlineSessionEnforced": false,
            "torSocksProxy": "socks5h://127.0.0.1:9050",
            "rpcUrl": "https://ethereum-sepolia.publicnode.com",
            "configPath": cfg_path,
            "dbPath": db_path,
            "keyFile": key_file,
            "workDir": work_dir
        }),
    );
    assert_eq!(local_blocked["ok"], false, "{local_blocked}");
    assert_eq!(local_blocked["error"]["code"], "seal_offline_blocked");

    // Missing Tor fail-closed under AnonCloud
    let sync_anon = invoke(
        "models.sync_policy",
        json!({ "securityProfile": "anonCloud", "offlineSessionEnforced": false }),
    );
    assert_eq!(sync_anon["ok"], true, "{sync_anon}");

    let missing_tor = invoke(
        "seal.plan_command",
        json!({
            "action": { "kind": "balance" },
            "securityProfile": "anonCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": null,
            "rpcUrl": "https://ethereum-sepolia.publicnode.com",
            "configPath": cfg_path,
            "dbPath": db_path,
            "keyFile": key_file,
            "workDir": work_dir
        }),
    );
    assert_eq!(missing_tor["ok"], false, "{missing_tor}");
    assert_eq!(missing_tor["error"]["code"], "seal_needs_tor");

    // Synced LocalOnly overrides caller profile and fails closed (Watchdog P1 parity)
    let sync_local = invoke(
        "models.sync_policy",
        json!({ "securityProfile": "localOnly", "offlineSessionEnforced": false }),
    );
    assert_eq!(sync_local["ok"], true, "{sync_local}");

    let overridden = invoke(
        "seal.plan_command",
        json!({
            "action": { "kind": "balance" },
            "securityProfile": "privateCloud",
            "offlineSessionEnforced": false,
            "torSocksProxy": "socks5h://127.0.0.1:9050",
            "rpcUrl": "https://ethereum-sepolia.publicnode.com",
            "configPath": cfg_path,
            "dbPath": db_path,
            "keyFile": key_file,
            "workDir": work_dir
        }),
    );
    assert_eq!(overridden["ok"], false, "{overridden}");
    assert_eq!(overridden["error"]["code"], "seal_offline_blocked");

    // Secret redaction in error envelope through FFI
    let redacted = invoke(
        "seal.parse_envelope",
        json!({
            "rawStdout": r#"{"schemaVersion":1,"ok":false,"error":{"code":"command_failed","message":"failed with SEAL_SENDER_PRIVATE_KEY=0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}}"#
        }),
    );
    assert_eq!(redacted["ok"], false, "{redacted}");
    assert_eq!(redacted["error"]["code"], "seal_cli_error");
    assert!(
        !redacted["error"]["message"]
            .as_str()
            .unwrap()
            .contains("0123456789abcdef")
    );
    // seal.cancel succeeds cleanly even when idle
    let cancelled = invoke("seal.cancel", json!({}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert_eq!(cancelled["result"]["cancelled"], 0);

    // Live activeGovernorBytes reduces reported prover headroom
    let tight = invoke(
        "seal.registry",
        json!({
            "hostRamBytes": 8_589_934_592u64,
            "activeGovernorBytes": 4_000_000_000u64
        }),
    );
    assert_eq!(tight["ok"], true, "{tight}");
    assert_eq!(tight["result"]["proverMemory"]["sufficient"], false);
    assert_eq!(
        tight["result"]["proverMemory"]["activeGovernorBytes"],
        4_000_000_000u64
    );
}
