use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn binary_scrub_check_exits_2_without_echoing_secret_and_print_config_emits_json() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();
    let leaked_file = dir.path().join("leaked.env");
    let aws = "AKIAIOSFODNN7EXAMPLE";
    fs::write(&leaked_file, format!("AWS_ACCESS_KEY_ID={aws}\n")).unwrap();

    let check_out = Command::new(bin)
        .args(["scrub", "--check", "--json", leaked_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check_out.status.code(), Some(2));
    let stdout = String::from_utf8_lossy(&check_out.stdout);
    let stderr = String::from_utf8_lossy(&check_out.stderr);
    assert!(!stdout.contains(aws), "Raw secret leaked to stdout!");
    assert!(!stderr.contains(aws), "Raw secret leaked to stderr!");
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["clean"], false);
    assert_eq!(parsed["hitCount"], 1);

    // Pipe scrub mode scrubs both secret and entity
    let mut child = Command::new(bin)
        .args(["scrub", "--mask-entities", "--private-term", "SecretCo"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("SecretCo key={aws} mail=dev@acme.org").as_bytes())
        .unwrap();
    let pipe_out = child.wait_with_output().unwrap();
    assert!(pipe_out.status.success());
    let cleaned = String::from_utf8_lossy(&pipe_out.stdout);
    assert!(!cleaned.contains(aws));
    assert!(!cleaned.contains("SecretCo"));
    assert!(!cleaned.contains("dev@acme.org"));
    assert!(cleaned.contains("[REDACTED_SECRET]"));

    // mcp-proxy --print-config outputs valid JSON config
    let cfg_out = Command::new(bin)
        .args([
            "mcp-proxy",
            "--read-only",
            "--print-config",
            "--server-name",
            "fs",
            "--",
            "npx",
            "-y",
            "@modelcontextprotocol/server-filesystem",
            ".",
        ])
        .output()
        .unwrap();
    assert!(cfg_out.status.success());
    let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_out.stdout).unwrap();
    assert_eq!(cfg_json["mcpServers"]["fs"]["args"][0], "mcp-proxy");
    assert_eq!(cfg_json["mcpServers"]["fs"]["args"][1], "--read-only");
}

#[test]
fn binary_rag_index_search_and_vault_export_inspect_work_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();
    let notes_dir = dir.path().join("notes");
    fs::create_dir_all(&notes_dir).unwrap();
    fs::write(
        notes_dir.join("privacy.md"),
        "---\ntitle: Local RAG Spec\ntags: [rag, sqlite]\n---\n\nSee [[ZeroKnowledge]] for #fts5 notes.\n",
    )
    .unwrap();
    // Ensure secret files are ignored by CLI RAG too.
    fs::write(notes_dir.join(".env"), "SECRET_KEY=AKIAIOSFODNN7EXAMPLE\n").unwrap();

    let db_path = dir.path().join("rag.sqlite3");

    let idx_out = Command::new(bin)
        .args([
            "rag",
            "index",
            notes_dir.to_str().unwrap(),
            "--db",
            db_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        idx_out.status.success(),
        "rag index failed: {}",
        String::from_utf8_lossy(&idx_out.stderr)
    );
    let idx_json: serde_json::Value = serde_json::from_slice(&idx_out.stdout).unwrap();
    assert_eq!(idx_json["fileCount"], 1);
    assert_eq!(idx_json["wikilinkCount"], 1);

    let search_out = Command::new(bin)
        .args([
            "rag",
            "search",
            "ZeroKnowledge fts5",
            "--limit",
            "3",
            "--db",
            db_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(search_out.status.success());
    let hits: serde_json::Value = serde_json::from_slice(&search_out.stdout).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["relativePath"], "privacy.md");

    // Seed an encrypted credential store with one wallet, export & inspect via CLI `--passphrase-env`.
    let cred_dir = dir.path().join("creds");
    let cred_path = cred_dir.join("credentials.enc");
    let mut store =
        cloak_core::EncryptedCredentialStore::open(&cred_path, cloak_core::SecretStore::with_local_key_file(&cred_dir))
            .unwrap();
    let wallet = store
        .create_wallet(cloak_core::WalletKind::Tempo, "CLI Tempo")
        .unwrap();

    let vault_path = dir.path().join("cli-backup.cloakvault");
    let export_out = Command::new(bin)
        .env("CLOAK_DEV_NO_KEYCHAIN", "1")
        .env("CLOAK_TEST_VAULT_PASS", "cli-vault-passphrase-2026")
        .args([
            "vault",
            "export",
            vault_path.to_str().unwrap(),
            "--passphrase-env",
            "CLOAK_TEST_VAULT_PASS",
            "--credentials",
            cred_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        export_out.status.success(),
        "vault export failed: {}",
        String::from_utf8_lossy(&export_out.stderr)
    );
    let export_json: serde_json::Value = serde_json::from_slice(&export_out.stdout).unwrap();
    assert_eq!(export_json["entryCount"], 1);

    let inspect_out = Command::new(bin)
        .env("CLOAK_TEST_VAULT_PASS", "cli-vault-passphrase-2026")
        .args([
            "vault",
            "inspect",
            vault_path.to_str().unwrap(),
            "--passphrase-env",
            "CLOAK_TEST_VAULT_PASS",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        inspect_out.status.success(),
        "vault inspect failed: {}",
        String::from_utf8_lossy(&inspect_out.stderr)
    );
    let inspect_str = String::from_utf8(inspect_out.stdout).unwrap();
    assert!(!inspect_str.contains("privateKey"));
    let inspect_json: serde_json::Value = serde_json::from_str(&inspect_str).unwrap();
    assert_eq!(inspect_json["version"], 1);
    assert_eq!(inspect_json["entries"][0]["address"], wallet.address);
}

#[test]
fn binary_models_bridge_tor_and_hyperv_commands_output_valid_json() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();

    // 1. `cloak models list --json`
    let models_out = Command::new(bin)
        .args([
            "models",
            "list",
            "--models-dir",
            dir.path().to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(models_out.status.success());
    let models_json: serde_json::Value = serde_json::from_slice(&models_out.stdout).unwrap();
    assert_eq!(models_json["models"].as_array().unwrap().len(), 8);

    // 2. `cloak bridge quote --json`
    let bridge_out = Command::new(bin)
        .args([
            "bridge",
            "quote",
            "--origin",
            "arcUSDC",
            "--destination",
            "baseUSDC",
            "--amount",
            "$5.25",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(bridge_out.status.success());
    let bridge_json: serde_json::Value = serde_json::from_slice(&bridge_out.stdout).unwrap();
    assert_eq!(bridge_json["origin"], "arcUSDC");
    assert_eq!(bridge_json["destination"], "baseUSDC");
    assert_eq!(bridge_json["amountAtomic"], "5250000000000000000");

    // 3. `cloak tor status --json`
    let tor_out = Command::new(bin)
        .args([
            "tor",
            "status",
            "--data-dir",
            dir.path().to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(tor_out.status.success());
    let tor_json: serde_json::Value = serde_json::from_slice(&tor_out.stdout).unwrap();
    assert_eq!(tor_json["coverTrafficLockedOnForZkapi"], true);
    assert!(tor_json["coverTargetCount"].as_u64().unwrap() >= 50);

    // 4. `cloak hyperv check --json`
    let hv_out = Command::new(bin)
        .args([
            "hyperv",
            "check",
            "--data-dir",
            dir.path().to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(hv_out.status.success());
    let hv_json: serde_json::Value = serde_json::from_slice(&hv_out.stdout).unwrap();
    assert_eq!(hv_json["readyToBoot"], false);
}

#[test]
fn binary_service_install_status_uninstall_and_quickbar_work_with_xdg_config_home() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let xdg_dir = tempfile::tempdir().unwrap();
    let expected_unit = xdg_dir
        .path()
        .join("systemd")
        .join("user")
        .join("cloakd.service");

    // 1. Install unit file into temp XDG_CONFIG_HOME
    let install_out = Command::new(bin)
        .env("XDG_CONFIG_HOME", xdg_dir.path())
        .args([
            "service",
            "install",
            "--port",
            "8749",
            "--local-url",
            "http://127.0.0.1:11434",
            "--no-enable",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        install_out.status.success(),
        "service install failed: {}",
        String::from_utf8_lossy(&install_out.stderr)
    );
    let install_json: serde_json::Value = serde_json::from_slice(&install_out.stdout).unwrap();
    assert_eq!(install_json["installed"], true);
    assert!(expected_unit.is_file());
    let unit_text = fs::read_to_string(&expected_unit).unwrap();
    assert!(unit_text.contains("serve --port 8749 --local-url \"http://127.0.0.1:11434\""));
    assert!(unit_text.contains("NoNewPrivileges=yes"));

    // 2. Reject non-loopback --local-url fail-closed
    let bad_url_out = Command::new(bin)
        .env("XDG_CONFIG_HOME", xdg_dir.path())
        .args([
            "service",
            "install",
            "--local-url",
            "http://192.168.1.50:11434",
            "--no-enable",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_url_out.status.code(), Some(2));

    // 3. Status reports installed
    let status_out = Command::new(bin)
        .env("XDG_CONFIG_HOME", xdg_dir.path())
        .args(["service", "status", "--json"])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let status_json: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(status_json["installed"], true);

    // 4. Uninstall removes the unit file cleanly
    let uninstall_out = Command::new(bin)
        .env("XDG_CONFIG_HOME", xdg_dir.path())
        .args(["service", "uninstall", "--no-disable", "--json"])
        .output()
        .unwrap();
    assert!(uninstall_out.status.success());
    let uninstall_json: serde_json::Value = serde_json::from_slice(&uninstall_out.stdout).unwrap();
    assert_eq!(uninstall_json["installed"], false);
    assert!(!expected_unit.exists());

    // 5. Quickbar IPC hook works over Unix runtime socket (and returns clean JSON when absent)
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let rt_dir = tempfile::tempdir().unwrap();
        let sock_dir = rt_dir.path().join("regents-cloak");
        fs::create_dir_all(&sock_dir).unwrap();
        let sock_path = sock_dir.join("quickbar.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 64];
            let n = stream.read(&mut buf).unwrap();
            let _ = stream.write_all(b"ok\n");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });

        let qb_out = Command::new(bin)
            .env("XDG_RUNTIME_DIR", rt_dir.path())
            .env("XDG_DATA_HOME", rt_dir.path())
            .args(["quickbar", "--json"])
            .output()
            .unwrap();
        // On macOS, default_runtime_dir() uses ~/Library/Application Support/Regents Cloak/run,
        // so test socket dispatch on Linux where XDG_RUNTIME_DIR controls default_runtime_dir(),
        // and verify valid JSON on macOS.
        #[cfg(target_os = "linux")]
        {
            assert!(qb_out.status.success());
            let qb_json: serde_json::Value = serde_json::from_slice(&qb_out.stdout).unwrap();
            assert_eq!(qb_json["triggered"], true);
            assert_eq!(qb_json["method"], "unixSocket");
            assert_eq!(server.join().unwrap().trim(), "toggle-quickbar");
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = std::os::unix::net::UnixStream::connect(&sock_path);
            let _ = server.join();
            let qb_json: serde_json::Value = serde_json::from_slice(&qb_out.stdout).unwrap();
            assert!(qb_json.get("triggered").is_some());
        }
    }
}

#[test]
fn binary_trust_status_and_verify_mac_0613_receipt_bundle_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();

    // 1. `cloak trust status --json` reports executable SHA-256 and 14-model / 6-Z3 formal catalog.
    let cfg_path = dir.path().join("config.json");
    let status_out = Command::new(bin)
        .args([
            "trust",
            "status",
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        status_out.status.success(),
        "trust status failed: {}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let status_json: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(status_json["executableSha256"].as_str().unwrap().len(), 64);
    assert_eq!(status_json["regentsAccountConnected"], false);
    assert!(
        status_json["regentsAccountSummary"]
            .as_str()
            .unwrap()
            .contains("needs no Regents account")
    );
    assert_eq!(status_json["formalVerification"]["tlaModelCount"], 19);
    assert_eq!(status_json["formalVerification"]["tlaConfigCount"], 89);
    assert_eq!(status_json["formalVerification"]["z3EvaluatedCount"], 6);
    assert_eq!(status_json["formalVerification"]["z3UnsupportedCount"], 0);

    // 2. Build a Mac 0.6.13+ receipt bundle carrying structured `Entry.usage` and verify via CLI.
    let entry = cloak_core::TrustReceiptEntry {
        degraded_notice: None,
        destination: "Venice AI · llama-3.3-70b".to_string(),
        model_name: "llama-3.3-70b".to_string(),
        near_signature: None,
        outgoing_text_sha256: cloak_core::sha256_hex(b"Draft memo for [PERSON 1]"),
        prior_turn_count: 1,
        provider_name: "Venice AI".to_string(),
        receipt_id: cloak_core::ReceiptId::parse("11111111-2222-4333-8444-55555555aaaa").unwrap(),
        replaced_kinds: vec!["PERSON".to_string()],
        replacement_count: 1,
        restored_placeholder_count: 1,
        rewritten_locally: true,
        sent_at: cloak_core::ReceiptTime::parse("2026-12-06T16:00:00Z").unwrap(),
        spending_detail: "0.0150 DIEM · Venice account".to_string(),
        spending_method: "Venice API key".to_string(),
        transport: "Tor · Venice AI".to_string(),
        usage: Some(cloak_core::TrustUsageSummary {
            compute_value_micro_usd: Some(15_000),
            cost_source: "reported".to_string(),
            diem_credits_micro_usd: Some(15_000),
            eth_spent_gwei: None,
            funding_kind: "account_credit".to_string(),
            note: "Reported by Venice API key.".to_string(),
            rail_label: Some("Venice account — DIEM / credits".to_string()),
            status: "settled".to_string(),
            usd_credits_micro_usd: None,
        }),
    };
    let build = cloak_core::TrustBuildPosture {
        apple_cd_hash: Some("e8d1d885569167f2fcd6e93217f4d66f3e9cf35d".to_string()),
        apple_team_id: Some("367G3Z7G3J".to_string()),
        binary_sha256: None,
        pq_key_fingerprint: None,
        release: "0.6.13".to_string(),
        security_profile: "Cloud allowed".to_string(),
    };
    let bundle = cloak_core::ReceiptBundle::build(
        vec![entry],
        build,
        None,
        cloak_core::ReceiptTime::parse("2026-12-06T16:05:00Z")
            .unwrap()
            .as_datetime(),
    )
    .unwrap();
    let bundle_bytes = bundle.to_mac_pretty_json().unwrap();
    let bundle_path = dir.path().join("mac-0613-receipt.json");
    fs::write(&bundle_path, &bundle_bytes).unwrap();

    let verify_ok = Command::new(bin)
        .args(["trust", "verify", bundle_path.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        verify_ok.status.success(),
        "trust verify failed on intact Mac 0.6.13 bundle: {}",
        String::from_utf8_lossy(&verify_ok.stderr)
    );
    let ok_json: serde_json::Value = serde_json::from_slice(&verify_ok.stdout).unwrap();
    assert_eq!(ok_json["outcome"], "intact");
    assert_eq!(ok_json["entryCount"], 1);
    assert_eq!(ok_json["release"], "0.6.13");
    assert_eq!(ok_json["usageTotals"]["usageEntryCount"], 1);
    assert_eq!(ok_json["usageTotals"]["totalDiemMicroUsd"], 15_000);

    // 3. Tampering inside `Entry.usage` must exit 2 with `outcome: "altered"`.
    let tampered_path = dir.path().join("tampered-receipt.json");
    let tampered = String::from_utf8(bundle_bytes)
        .unwrap()
        .replace("\"diemCreditsMicroUSD\" : 15000", "\"diemCreditsMicroUSD\" : 15001");
    fs::write(&tampered_path, tampered).unwrap();

    let verify_bad = Command::new(bin)
        .args(["trust", "verify", tampered_path.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(verify_bad.status.code(), Some(2));
    let bad_json: serde_json::Value = serde_json::from_slice(&verify_bad.stdout).unwrap();
    assert_eq!(bad_json["outcome"], "altered");

    // 4. `cloak posture --json` reports worker sandbox posture & 19 TLA+ formal models.
    let posture_out = Command::new(bin)
        .args(["posture", "--config", cfg_path.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        posture_out.status.success(),
        "cloak posture failed: {}",
        String::from_utf8_lossy(&posture_out.stderr)
    );
    let posture_json: serde_json::Value = serde_json::from_slice(&posture_out.stdout).unwrap();
    assert!(
        !posture_json["workerSandboxPosture"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
    assert_eq!(posture_json["formalVerification"]["tlaModelCount"], 19);

    // 5. `cloak verify-release` NEVER reports verified:true for unverified feed signatures,
    //    succeeds on explicit --expected-sha256, and fails closed on tampering.
    let fake_exe = dir.path().join("Regents.Cloak_0.7.3_x64-setup.exe");
    fs::write(&fake_exe, b"synthetic-windows-installer-bytes").unwrap();
    let expected_sha = cloak_core::sha256_file_hex(&fake_exe).unwrap();
    let feed_path = dir.path().join("beta-update.json");
    let feed = serde_json::json!({
        "version": "0.7.3",
        "platforms": {
            "windows-x86_64-nsis": {
                "url": "https://example.invalid/Regents.Cloak_0.7.3_x64-setup.exe",
                "signature": "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZQ==",
                "sha256": expected_sha
            }
        }
    });
    fs::write(&feed_path, serde_json::to_vec_pretty(&feed).unwrap()).unwrap();

    let rel_feed = Command::new(bin)
        .args([
            "verify-release",
            "--feed",
            feed_path.to_str().unwrap(),
            "--installer",
            fake_exe.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(rel_feed.status.code(), Some(2));
    let rel_feed_json: serde_json::Value = serde_json::from_slice(&rel_feed.stdout).unwrap();
    assert_eq!(rel_feed_json["verified"], false);
    assert_eq!(rel_feed_json["sha256Matches"], true);
    assert_eq!(rel_feed_json["signatureVerified"], false);
    assert_eq!(rel_feed_json["platformKey"], "windows-x86_64-nsis");
    assert_eq!(rel_feed_json["feedSignaturePresent"], true);

    let rel_sha = Command::new(bin)
        .args([
            "verify-release",
            "--expected-sha256",
            &expected_sha,
            "--installer",
            fake_exe.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        rel_sha.status.success(),
        "cloak verify-release --expected-sha256 failed on intact installer: {}",
        String::from_utf8_lossy(&rel_sha.stderr)
    );
    let rel_sha_json: serde_json::Value = serde_json::from_slice(&rel_sha.stdout).unwrap();
    assert_eq!(rel_sha_json["verified"], true);
    assert_eq!(rel_sha_json["sha256Matches"], true);

    // Tampering a single byte must exit 2 with verified: false.
    fs::write(&fake_exe, b"synthetic-windows-installer-byte!").unwrap();
    let rel_bad = Command::new(bin)
        .args([
            "verify-release",
            "--feed",
            feed_path.to_str().unwrap(),
            "--installer",
            fake_exe.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(rel_bad.status.code(), Some(2));
    let rel_bad_json: serde_json::Value = serde_json::from_slice(&rel_bad.stdout).unwrap();
    assert_eq!(rel_bad_json["verified"], false);
    assert_eq!(rel_bad_json["sha256Matches"], false);
}

#[test]
fn binary_homebase_profile_inbox_permissions_and_demo_firewall_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("cloak-data");
    let data_arg = data_dir.to_str().unwrap();

    // 1. Zero-network Secret Firewall Demo 03
    let demo_out = Command::new(bin)
        .args(["demo", "firewall", "--json"])
        .output()
        .unwrap();
    assert!(
        demo_out.status.success(),
        "cloak demo firewall failed: {}",
        String::from_utf8_lossy(&demo_out.stderr)
    );
    let demo_json: serde_json::Value = serde_json::from_slice(&demo_out.stdout).unwrap();
    assert_eq!(demo_json["secretBlocked"], true);
    assert_eq!(demo_json["bytesSent"], 0);
    assert_eq!(demo_json["piiRoundtripExact"], true);

    // 2. Portable AI Profile add -> list -> import (with secret scrubbing) -> approve -> export
    let add_out = Command::new(bin)
        .args([
            "profile",
            "--data-dir",
            data_arg,
            "add",
            "--category",
            "how_i_work",
            "Prefer strict clippy and verifiable E2E tests.",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(add_out.status.success());

    let synthetic_key = format!("{}_{}_{}", "sk", "live", "51AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
    let import_file = dir.path().join("notes.txt");
    fs::write(
        &import_file,
        format!("- Always review leases carefully without leaking {synthetic_key}\n"),
    )
    .unwrap();
    let import_out = Command::new(bin)
        .args([
            "profile",
            "--data-dir",
            data_arg,
            "import",
            import_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(import_out.status.success());
    let imported: serde_json::Value = serde_json::from_slice(&import_out.stdout).unwrap();
    assert_eq!(imported["stagedCount"], 1);
    let pending_id = imported["entries"][0]["id"].as_str().unwrap().to_string();
    let staged_text = imported["entries"][0]["text"].as_str().unwrap();
    assert!(!staged_text.contains(&synthetic_key));

    let approve_out = Command::new(bin)
        .args(["profile", "--data-dir", data_arg, "approve", &pending_id, "--json"])
        .output()
        .unwrap();
    assert!(approve_out.status.success());

    let export_out = Command::new(bin)
        .args(["profile", "--data-dir", data_arg, "export", "--json"])
        .output()
        .unwrap();
    assert!(export_out.status.success());
    let exported: serde_json::Value = serde_json::from_slice(&export_out.stdout).unwrap();
    assert_eq!(exported["entries"].as_array().unwrap().len(), 2);

    // 3. Private Inbox capture -> triage-profile + hard refusal on `.env` files
    let cap_out = Command::new(bin)
        .args([
            "inbox",
            "--data-dir",
            data_arg,
            "capture",
            "--title",
            "Lease renewal",
            "Verify 60-day written notice clause.",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(cap_out.status.success());
    let captured: serde_json::Value = serde_json::from_slice(&cap_out.stdout).unwrap();
    let inbox_id = captured["id"].as_str().unwrap();

    let triage_out = Command::new(bin)
        .args([
            "inbox",
            "--data-dir",
            data_arg,
            "triage-profile",
            inbox_id,
            "--category",
            "my_projects",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(triage_out.status.success());

    let env_file = dir.path().join(".env");
    fs::write(&env_file, "SECRET=do_not_import\n").unwrap();
    let refused_env = Command::new(bin)
        .args([
            "inbox",
            "--data-dir",
            data_arg,
            "import-file",
            env_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!refused_env.status.success());

    // 4. Permissions grant (`write_drafts` + $0.50 temp budget) -> list -> revoke + hard-block refusal
    let app_id = "11111111-2222-4333-8444-555555555555";
    let grant_out = Command::new(bin)
        .args([
            "permissions",
            "--data-dir",
            data_arg,
            "grant",
            "--app-id",
            app_id,
            "--app-name",
            "Claude Code",
            "--scope",
            "write_drafts",
            "--budget-usd",
            "0.50",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        grant_out.status.success(),
        "permissions grant failed: {}",
        String::from_utf8_lossy(&grant_out.stderr)
    );
    let granted: serde_json::Value = serde_json::from_slice(&grant_out.stdout).unwrap();
    assert_eq!(granted["scope"], "write_drafts");
    assert_eq!(granted["inferenceBudgetMicroUsd"], 500_000);
    let grant_id = granted["id"].as_str().unwrap();

    let blocked_grant = Command::new(bin)
        .args([
            "permissions",
            "--data-dir",
            data_arg,
            "grant",
            "--app-id",
            app_id,
            "--app-name",
            "Claude Code",
            "--scope",
            "read_financial_info",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!blocked_grant.status.success());

    let revoke_out = Command::new(bin)
        .args([
            "permissions",
            "--data-dir",
            data_arg,
            "revoke",
            grant_id,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(revoke_out.status.success());
}
