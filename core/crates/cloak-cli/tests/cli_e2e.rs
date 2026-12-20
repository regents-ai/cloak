use std::fs;
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn run(bin: &str, args: &[&str]) -> Output { Command::new(bin).args(args).output().unwrap() }
fn run_ok_json(bin: &str, args: &[&str], label: &str) -> serde_json::Value {
    let out = run(bin, args);
    assert!(out.status.success(), "{label} failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn binary_scrub_check_exits_2_without_echoing_secret_and_print_config_emits_json() {
    let (bin, dir, aws) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap(), "AKIAIOSFODNN7EXAMPLE");
    let leaked_file = dir.path().join("leaked.env");
    fs::write(&leaked_file, format!("AWS_ACCESS_KEY_ID={aws}\n")).unwrap();
    let check_out = run(bin, &["scrub", "--check", "--json", leaked_file.to_str().unwrap()]);
    assert_eq!(check_out.status.code(), Some(2));
    let (stdout, stderr) = (String::from_utf8_lossy(&check_out.stdout), String::from_utf8_lossy(&check_out.stderr));
    assert!(!stdout.contains(aws) && !stderr.contains(aws), "Raw secret leaked!");
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!((&parsed["clean"], &parsed["hitCount"]), (&serde_json::json!(false), &serde_json::json!(1)));

    let mut child = Command::new(bin).args(["scrub", "--mask-entities", "--private-term", "SecretCo"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("SecretCo key={aws} mail=dev@acme.org").as_bytes()).unwrap();
    let pipe_out = child.wait_with_output().unwrap();
    let cleaned = String::from_utf8_lossy(&pipe_out.stdout);
    assert!(pipe_out.status.success() && !cleaned.contains(aws) && !cleaned.contains("SecretCo") && !cleaned.contains("dev@acme.org") && cleaned.contains("[REDACTED_SECRET]"));

    let cfg_json = run_ok_json(bin, &["mcp-proxy", "--read-only", "--print-config", "--server-name", "fs", "--", "npx", "-y", "@modelcontextprotocol/server-filesystem", "."], "mcp-proxy");
    assert_eq!((&cfg_json["mcpServers"]["fs"]["args"][0], &cfg_json["mcpServers"]["fs"]["args"][1]), (&serde_json::json!("mcp-proxy"), &serde_json::json!("--read-only")));
}

#[test]
fn binary_rag_index_search_and_vault_export_inspect_work_end_to_end() {
    let (bin, dir) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap());
    let notes_dir = dir.path().join("notes");
    fs::create_dir_all(&notes_dir).unwrap();
    fs::write(notes_dir.join("privacy.md"), "---\ntitle: Local RAG Spec\ntags: [rag, sqlite]\n---\n\nSee [[ZeroKnowledge]] for #fts5 notes.\n").unwrap();
    fs::write(notes_dir.join(".env"), "SECRET_KEY=AKIAIOSFODNN7EXAMPLE\n").unwrap();
    let db_path = dir.path().join("rag.sqlite3");
    let idx_json = run_ok_json(bin, &["rag", "index", notes_dir.to_str().unwrap(), "--db", db_path.to_str().unwrap(), "--json"], "rag index");
    assert_eq!((&idx_json["fileCount"], &idx_json["wikilinkCount"]), (&serde_json::json!(1), &serde_json::json!(1)));
    let hits = run_ok_json(bin, &["rag", "search", "ZeroKnowledge fts5", "--limit", "3", "--db", db_path.to_str().unwrap(), "--json"], "rag search");
    assert_eq!((hits.as_array().unwrap().len(), &hits[0]["relativePath"]), (1, &serde_json::json!("privacy.md")));

    let cred_dir = dir.path().join("creds");
    let cred_path = cred_dir.join("credentials.enc");
    let mut store = cloak_core::EncryptedCredentialStore::open(&cred_path, cloak_core::SecretStore::with_local_key_file(&cred_dir)).unwrap();
    let wallet = store.create_wallet(cloak_core::WalletKind::Tempo, "CLI Tempo").unwrap();
    let vault_path = dir.path().join("cli-backup.cloakvault");
    let export_out = Command::new(bin).env("CLOAK_DEV_NO_KEYCHAIN", "1").env("CLOAK_TEST_VAULT_PASS", "cli-vault-passphrase-2026")
        .args(["vault", "export", vault_path.to_str().unwrap(), "--passphrase-env", "CLOAK_TEST_VAULT_PASS", "--credentials", cred_path.to_str().unwrap(), "--json"]).output().unwrap();
    assert!(export_out.status.success(), "vault export failed: {}", String::from_utf8_lossy(&export_out.stderr));
    let export_json: serde_json::Value = serde_json::from_slice(&export_out.stdout).unwrap();
    assert_eq!(export_json["entryCount"], 1);
    let inspect_out = Command::new(bin).env("CLOAK_TEST_VAULT_PASS", "cli-vault-passphrase-2026")
        .args(["vault", "inspect", vault_path.to_str().unwrap(), "--passphrase-env", "CLOAK_TEST_VAULT_PASS", "--json"]).output().unwrap();
    assert!(inspect_out.status.success(), "vault inspect failed: {}", String::from_utf8_lossy(&inspect_out.stderr));
    let inspect_str = String::from_utf8(inspect_out.stdout).unwrap();
    assert!(!inspect_str.contains("privateKey"));
    let inspect_json: serde_json::Value = serde_json::from_str(&inspect_str).unwrap();
    assert_eq!((&inspect_json["version"], &inspect_json["entries"][0]["address"]), (&serde_json::json!(1), &serde_json::json!(wallet.address)));
}

#[test]
fn binary_models_bridge_tor_and_hyperv_commands_output_valid_json() {
    let (bin, dir) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap());
    let dp = dir.path().to_str().unwrap();
    let listed_models = run_ok_json(bin, &["models", "list", "--models-dir", dp, "--json"], "models");
    let models = listed_models["models"].as_array().unwrap();
    assert_eq!(models.len(), 17);
    let model_ids: Vec<&str> = models.iter().filter_map(|m| m["spec"]["id"].as_str()).collect();
    assert!(
        model_ids.contains(&"muse-glimmer-1.5-30b-ud-q4-k-xl")
            && model_ids.contains(&"mistral-5-nemochonk-nano-95b-mxfp4")
            && model_ids.contains(&"deepseek-v41-flash-1214-iq1m")
            && model_ids.contains(&"deepseek-v41-flash-1214-iq1s")
            && model_ids.contains(&"nvidia-nemotron-3.5-decision-8b-nvfp4")
    );
    let b = run_ok_json(bin, &["bridge", "quote", "--origin", "arcUSDC", "--destination", "baseUSDC", "--amount", "$5.25", "--json"], "bridge");
    assert_eq!((&b["origin"], &b["destination"], &b["amountAtomic"]), (&serde_json::json!("arcUSDC"), &serde_json::json!("baseUSDC"), &serde_json::json!("5250000000000000000")));
    let tor = run_ok_json(bin, &["tor", "status", "--data-dir", dp, "--json"], "tor");
    assert!(tor["coverTrafficLockedOnForZkapi"] == true && tor["coverTargetCount"].as_u64().unwrap() >= 50);
    assert_eq!(run_ok_json(bin, &["hyperv", "check", "--data-dir", dp, "--json"], "hyperv")["readyToBoot"], false);
}

#[test]
fn binary_service_install_status_uninstall_and_quickbar_work_with_xdg_config_home() {
    let (bin, xdg_dir) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap());
    let expected_unit = xdg_dir.path().join("systemd").join("user").join("cloakd.service");
    let run_xdg = |args: &[&str]| Command::new(bin).env("XDG_CONFIG_HOME", xdg_dir.path()).args(args).output().unwrap();
    let install_out = run_xdg(&["service", "install", "--port", "8749", "--local-url", "http://127.0.0.1:11434", "--no-enable", "--json"]);
    assert!(install_out.status.success(), "service install failed: {}", String::from_utf8_lossy(&install_out.stderr));
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&install_out.stdout).unwrap()["installed"], true);
    let unit_text = fs::read_to_string(&expected_unit).unwrap();
    assert!(unit_text.contains("serve --port 8749 --local-url \"http://127.0.0.1:11434\"") && unit_text.contains("NoNewPrivileges=yes"));
    assert_eq!(run_xdg(&["service", "install", "--local-url", "http://192.168.1.50:11434", "--no-enable"]).status.code(), Some(2));
    let st = run_xdg(&["service", "status", "--json"]);
    assert!(st.status.success() && serde_json::from_slice::<serde_json::Value>(&st.stdout).unwrap()["installed"] == true);
    let un = run_xdg(&["service", "uninstall", "--no-disable", "--json"]);
    assert!(un.status.success() && serde_json::from_slice::<serde_json::Value>(&un.stdout).unwrap()["installed"] == false && !expected_unit.exists());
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
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 64];
            let n = s.read(&mut buf).unwrap();
            let _ = s.write_all(b"ok\n");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        let qb_out = Command::new(bin).env("XDG_RUNTIME_DIR", rt_dir.path()).env("XDG_DATA_HOME", rt_dir.path()).args(["quickbar", "--json"]).output().unwrap();
        #[cfg(target_os = "linux")]
        {
            assert!(qb_out.status.success());
            let q: serde_json::Value = serde_json::from_slice(&qb_out.stdout).unwrap();
            assert_eq!((&q["triggered"], &q["method"], server.join().unwrap().trim()), (&serde_json::json!(true), &serde_json::json!("unixSocket"), "toggle-quickbar"));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = std::os::unix::net::UnixStream::connect(&sock_path);
            let _ = server.join();
            assert!(serde_json::from_slice::<serde_json::Value>(&qb_out.stdout).unwrap().get("triggered").is_some());
        }
    }
}

#[test]
fn binary_trust_status_and_verify_mac_0613_receipt_bundle_end_to_end() {
    let (bin, dir) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap());
    let cfg_path = dir.path().join("config.json");
    let st = run_ok_json(bin, &["trust", "status", "--config", cfg_path.to_str().unwrap(), "--json"], "trust status");
    assert_eq!((st["executableSha256"].as_str().unwrap().len(), &st["regentsAccountConnected"]), (64, &serde_json::json!(false)));
    assert!(st["regentsAccountSummary"].as_str().unwrap().contains("needs no Regents account"));
    let fv = &st["formalVerification"];
    let expected_catalog = cloak_core::formal_verification_catalog();
    assert_eq!(
        (
            &fv["tlaModelCount"],
            &fv["tlaConfigCount"],
            &fv["z3EvaluatedCount"],
            &fv["z3UnsupportedCount"],
            &fv["lean4TheoremCount"],
        ),
        (
            &serde_json::json!(expected_catalog.tla_model_count),
            &serde_json::json!(expected_catalog.tla_config_count),
            &serde_json::json!(expected_catalog.z3_evaluated_count),
            &serde_json::json!(expected_catalog.z3_unsupported_count),
            &serde_json::json!(expected_catalog.lean4_theorem_count),
        )
    );
    assert_eq!((expected_catalog.tla_model_count, expected_catalog.tla_config_count, expected_catalog.z3_evaluated_count, expected_catalog.lean4_theorem_count), (50, 233, 6, 21));

    let entry = cloak_core::TrustReceiptEntry {
        degraded_notice: None, destination: "Venice AI · llama-3.3-70b".into(), model_name: "llama-3.3-70b".into(),
        near_signature: None, observation_bounds: None, outgoing_text_sha256: cloak_core::sha256_hex(b"Draft memo for [PERSON 1]"), phala: None, prior_turn_count: 1,
        provider_evidence_note: None, provider_name: "Venice AI".into(), receipt_id: cloak_core::ReceiptId::parse("11111111-2222-4333-8444-55555555aaaa").unwrap(),
        replaced_kinds: vec!["PERSON".into()], replacement_count: 1, restored_placeholder_count: 1, rewritten_locally: true,
        sent_at: cloak_core::ReceiptTime::parse("2026-12-06T16:00:00Z").unwrap(), spending_detail: "0.0150 DIEM · Venice account".into(),
        spending_method: "Venice API key".into(), transport: "Tor · Venice AI".into(),
        usage: Some(cloak_core::TrustUsageSummary { compute_value_micro_usd: Some(15_000), cost_source: "reported".into(), diem_credits_micro_usd: Some(15_000), eth_spent_gwei: None, funding_kind: "account_credit".into(), note: "Reported by Venice API key.".into(), rail_label: Some("Venice account — DIEM / credits".into()), status: "settled".into(), usd_credits_micro_usd: None }),
    };
    let build = cloak_core::TrustBuildPosture { apple_cd_hash: Some("e8d1d885569167f2fcd6e93217f4d66f3e9cf35d".into()), apple_team_id: Some("367G3Z7G3J".into()), binary_sha256: None, pq_key_fingerprint: None, release: "0.6.13".into(), security_profile: "Cloud allowed".into() };
    let bundle_bytes = cloak_core::ReceiptBundle::build(vec![entry], build, None, cloak_core::ReceiptTime::parse("2026-12-06T16:05:00Z").unwrap().as_datetime()).unwrap().to_mac_pretty_json().unwrap();
    let bundle_path = dir.path().join("mac-0613-receipt.json");
    fs::write(&bundle_path, &bundle_bytes).unwrap();
    let ok_json = run_ok_json(bin, &["trust", "verify", bundle_path.to_str().unwrap(), "--json"], "trust verify");
    assert_eq!((&ok_json["outcome"], &ok_json["entryCount"], &ok_json["release"], &ok_json["usageTotals"]["usageEntryCount"], &ok_json["usageTotals"]["totalDiemMicroUsd"]),
        (&serde_json::json!("intact"), &serde_json::json!(1), &serde_json::json!("0.6.13"), &serde_json::json!(1), &serde_json::json!(15_000)));

    let tampered_path = dir.path().join("tampered-receipt.json");
    fs::write(&tampered_path, String::from_utf8(bundle_bytes).unwrap().replace("\"diemCreditsMicroUSD\" : 15000", "\"diemCreditsMicroUSD\" : 15001")).unwrap();
    let verify_bad = run(bin, &["trust", "verify", tampered_path.to_str().unwrap(), "--json"]);
    assert_eq!((verify_bad.status.code(), &serde_json::from_slice::<serde_json::Value>(&verify_bad.stdout).unwrap()["outcome"]), (Some(2), &serde_json::json!("altered")));

    let posture_json = run_ok_json(bin, &["posture", "--config", cfg_path.to_str().unwrap(), "--json"], "posture");
    assert!(
        !posture_json["workerSandboxPosture"].as_str().unwrap_or_default().is_empty()
            && posture_json["formalVerification"]["tlaModelCount"] == expected_catalog.tla_model_count
            && posture_json["formalVerification"]["tlaConfigCount"] == expected_catalog.tla_config_count
    );

    // 5. `cloak verify-release` requires real Ed25519 Minisign verification (CRS-11) and fails closed on forgery or tampering.
    let fake_exe = dir.path().join("Regents.Cloak_0.7.3_x64-setup.exe");
    fs::write(&fake_exe, b"synthetic-windows-installer-bytes").unwrap();
    let expected_sha = cloak_core::sha256_file_hex(&fake_exe).unwrap();
    let feed_path = dir.path().join("beta-update.json");
    const TEST_PK: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHRlc3QKUldRQkFnTUVCUVlIQ0ZTL0NoTzcvbTJ5QjZhRTYzL1hhc1VHSFBJeWZQMmdkekdBcERBK1FTWHYK";
    const TEST_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZwpSV1FCQWdNRUJRWUhDTDU3dkdoOUM4L0h6WCt5SGdvZnFlekswbmEvMFIxS0VZLzBkZ3VhUlRSQ091SjNtVUF5UEtPcG9ES2ZsQWpiQXFURytQZzhzcE1Md0MwcE4zTnJ1Z3c9Cg==";
    let write_feed = |sig: &str| fs::write(&feed_path, serde_json::to_vec_pretty(&serde_json::json!({
        "version": "0.7.3", "platforms": { "windows-x86_64-nsis": { "url": "https://example.invalid/setup.exe", "signature": sig, "sha256": expected_sha } }
    })).unwrap()).unwrap();
    write_feed("dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZQ==");
    let rel_forged = run(bin, &["verify-release", "--feed", feed_path.to_str().unwrap(), "--installer", fake_exe.to_str().unwrap(), "--json"]);
    let forged_json: serde_json::Value = serde_json::from_slice(&rel_forged.stdout).unwrap();
    assert_eq!((rel_forged.status.code(), &forged_json["verified"], &forged_json["signatureVerified"]), (Some(2), &serde_json::json!(false), &serde_json::json!(false)));
    write_feed(TEST_SIG);
    let rel_ok_json = run_ok_json(bin, &["verify-release", "--feed", feed_path.to_str().unwrap(), "--installer", fake_exe.to_str().unwrap(), "--pubkey", TEST_PK, "--json"], "verify-release");
    assert_eq!((&rel_ok_json["verified"], &rel_ok_json["signatureVerified"], &rel_ok_json["platformKey"]), (&serde_json::json!(true), &serde_json::json!(true), &serde_json::json!("windows-x86_64-nsis")));
    fs::write(&fake_exe, b"synthetic-windows-installer-byte!").unwrap();
    let rel_bad = run(bin, &["verify-release", "--feed", feed_path.to_str().unwrap(), "--installer", fake_exe.to_str().unwrap(), "--pubkey", TEST_PK, "--json"]);
    let rel_bad_json: serde_json::Value = serde_json::from_slice(&rel_bad.stdout).unwrap();
    assert_eq!((rel_bad.status.code(), &rel_bad_json["verified"], &rel_bad_json["sha256Matches"]), (Some(2), &serde_json::json!(false), &serde_json::json!(false)));
}

#[test]
fn binary_homebase_profile_inbox_permissions_and_demo_firewall_end_to_end() {
    let (bin, dir) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap());
    let data_dir = dir.path().join("cloak-data");
    let d = data_dir.to_str().unwrap();
    let demo = run_ok_json(bin, &["demo", "firewall", "--json"], "demo firewall");
    assert_eq!((&demo["secretBlocked"], &demo["bytesSent"], &demo["piiRoundtripExact"]), (&serde_json::json!(true), &serde_json::json!(0), &serde_json::json!(true)));

    assert!(run(bin, &["profile", "--data-dir", d, "add", "--category", "how_i_work", "Prefer strict clippy and verifiable E2E tests.", "--json"]).status.success());
    let key = format!("{}_{}_{}", "sk", "live", "51AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
    let import_file = dir.path().join("notes.txt");
    fs::write(&import_file, format!("- Always review leases carefully without leaking {key}\n")).unwrap();
    let imported = run_ok_json(bin, &["profile", "--data-dir", d, "import", import_file.to_str().unwrap(), "--json"], "profile import");
    assert_eq!(imported["stagedCount"], 1);
    let pending_id = imported["entries"][0]["id"].as_str().unwrap().to_string();
    assert!(!imported["entries"][0]["text"].as_str().unwrap().contains(&key));
    assert!(run(bin, &["profile", "--data-dir", d, "approve", &pending_id, "--json"]).status.success());
    assert_eq!(run_ok_json(bin, &["profile", "--data-dir", d, "export", "--json"], "profile export")["entries"].as_array().unwrap().len(), 2);

    let captured = run_ok_json(bin, &["inbox", "--data-dir", d, "capture", "--title", "Lease renewal", "Verify 60-day written notice clause.", "--json"], "inbox capture");
    assert!(run(bin, &["inbox", "--data-dir", d, "triage-profile", captured["id"].as_str().unwrap(), "--category", "my_projects", "--json"]).status.success());
    let env_file = dir.path().join(".env");
    fs::write(&env_file, "SECRET=do_not_import\n").unwrap();
    assert!(!run(bin, &["inbox", "--data-dir", d, "import-file", env_file.to_str().unwrap(), "--json"]).status.success());

    let app_id = "11111111-2222-4333-8444-555555555555";
    let granted = run_ok_json(bin, &["permissions", "--data-dir", d, "grant", "--app-id", app_id, "--app-name", "Claude Code", "--scope", "write_drafts", "--budget-usd", "0.50", "--json"], "permissions grant");
    assert_eq!((&granted["scope"], &granted["inferenceBudgetMicroUsd"]), (&serde_json::json!("write_drafts"), &serde_json::json!(500_000)));
    assert!(!run(bin, &["permissions", "--data-dir", d, "grant", "--app-id", app_id, "--app-name", "Claude Code", "--scope", "read_financial_info", "--json"]).status.success());
    assert!(run(bin, &["permissions", "--data-dir", d, "revoke", granted["id"].as_str().unwrap(), "--json"]).status.success());
}

#[test]
fn binary_siwa_identity_grant_and_refusal_end_to_end() {
    let (bin, dir) = (env!("CARGO_BIN_EXE_cloak"), tempfile::tempdir().unwrap());
    let data_dir = dir.path().join("cloak-siwa-data");
    let d = data_dir.to_str().unwrap();

    // 1. Offline native SIWA identity creation
    let created = run_ok_json(bin, &["siwa", "--data-dir", d, "create", "Review Bot", "--json"], "siwa create");
    let agent_id = created["agentId"].as_str().unwrap().to_string();
    assert!(created["subject"].as_str().unwrap().starts_with("eip155:8453:0x"));
    assert_eq!(created["custody"], "localSealedVault");
    assert_eq!(created["status"], "active");

    // 2. List shows created identity
    let listed = run_ok_json(bin, &["siwa", "--data-dir", d, "list", "--json"], "siwa list");
    assert_eq!(listed.as_array().unwrap().len(), 1);

    // 3. CLI `siwa grant` is propose-only (Tier A-3): stages a pending proposal, never self-grants!
    let proposal = run_ok_json(
        bin,
        &["siwa", "--data-dir", d, "grant", &agent_id, "--actions", "regents_check_in", "--max-calls", "3", "--json"],
        "siwa grant (propose-only)",
    );
    let proposal_id = proposal["proposalId"].as_str().unwrap().to_string();
    let proposal_hash = proposal["proposalHash"].as_str().unwrap().to_string();
    let proposal_epoch = proposal["policyEpoch"].as_u64().unwrap();
    assert_eq!(proposal["status"], "pending");
    assert!(proposal["approvedGrantId"].is_null());

    // Attempting to execute against an unapproved proposal fails closed (zero live grant minted by CLI)
    let unapproved = run(bin, &["siwa", "--data-dir", d, "exec", &agent_id, "--grant", &proposal_id, "--action", "regents_check_in", "--json"]);
    assert!(!unapproved.status.success(), "CLI proposal must not act as a live grant");

    // `siwa proposals` lists the pending proposal
    let proposals = run_ok_json(bin, &["siwa", "--data-dir", d, "proposals", "--json"], "siwa proposals");
    assert_eq!(proposals.as_array().unwrap().len(), 1);

    // Owner desktop approval (exact proposalHash + PolicyEpoch) mints the real grant_id
    let mgr = cloak_core::SiwaIdentityManager::with_local_key_store(&data_dir, cloak_core::SiwaEndpointConfig::default());
    let pid = uuid::Uuid::parse_str(&proposal_id).unwrap();
    assert!(mgr.approve_grant_proposal(pid, "sha256:tampered", proposal_epoch).is_err());
    let (_, approved_grant) = mgr.approve_grant_proposal(pid, &proposal_hash, proposal_epoch).unwrap();
    let grant_id = approved_grant.grant_id.to_string();

    // 4. Executing an action OUTSIDE the grant visibly fails closed (and logs refusal to audit)
    let refused = run(
        bin,
        &["siwa", "--data-dir", d, "exec", &agent_id, "--grant", &grant_id, "--action", "regents_publish_proposal", "--json"],
    );
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("action_not_permitted"), "expected action_not_permitted in stderr, got: {stderr}");

    // 5. Executing in localOnly profile fails closed (8C)
    let prof_refused = run(
        bin,
        &["siwa", "--data-dir", d, "exec", &agent_id, "--grant", &grant_id, "--action", "regents_check_in", "--profile", "localOnly", "--json"],
    );
    assert!(!prof_refused.status.success());
    assert!(String::from_utf8_lossy(&prof_refused.stderr).contains("Local only"));

    // 6. Audit log recorded both refusals cleanly without leaking secrets
    let audit = run_ok_json(bin, &["siwa", "--data-dir", d, "audit", "--limit", "10", "--json"], "siwa audit");
    let entries = audit.as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["refusalCode"], "profile_blocked");
    assert_eq!(entries[1]["refusalCode"], "action_not_permitted");

    // 7. Pause -> Resume -> Revoke lifecycle
    let paused = run_ok_json(bin, &["siwa", "--data-dir", d, "pause", &agent_id, "--json"], "siwa pause");
    assert_eq!(paused["status"], "paused");
    let resumed = run_ok_json(bin, &["siwa", "--data-dir", d, "resume", &agent_id, "--json"], "siwa resume");
    assert_eq!(resumed["status"], "active");
    let revoked = run_ok_json(bin, &["siwa", "--data-dir", d, "revoke", &agent_id, "--json"], "siwa revoke");
    assert_eq!(revoked["status"], "revoked");
}
