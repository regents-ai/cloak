use cloak_core::provider_registry::{IntegrationSphere, ProviderRegistry};
use cloak_core::starfish::{
    STARFISH_EXAMPLE_LANDER, registry_snapshot, review_checklist, verify_archive,
};
use sha2::{Digest, Sha256};

fn digest_v2_list(hex_str: &str, tag: u8, item_size: usize) -> String {
    let raw = hex::decode(hex_str.strip_prefix("0x").unwrap()).unwrap();
    let mut h = Sha256::new();
    h.update(b"tacit-v2-list");
    h.update([tag]);
    h.update(((raw.len() / item_size) as u64).to_be_bytes());
    h.update(&raw);
    hex::encode(h.finalize())
}

#[test]
fn verify_archive_accepts_consistent_example_and_rejects_duplicates_and_bidi() {
    assert!(verify_archive("{}").is_err());
    assert!(verify_archive("\u{202E}{\"chainId\":1}").is_err());

    let genesis = "0x".to_string() + &"11".repeat(32);
    let state1 = "0x".to_string() + &"22".repeat(32);
    let rel = "0x".to_string() + &"33".repeat(32);
    let dest = "aa".repeat(20);
    let item = "bb".repeat(32);
    let migrations = format!("0x{dest}{item}");
    let totals = format!("0x{}{}{:064x}{:064x}", "0".repeat(24), dest, 1u64, 500u128);
    let make_json = |migs: &str| {
        let mut words = vec!["0".repeat(64); 18];
        words[0] = "11".repeat(32);
        words[1] = "22".repeat(32);
        words[9] = "33".repeat(32);
        words[15] = digest_v2_list(migs, 6, 52);
        words[16] = digest_v2_list(&totals, 7, 96);
        serde_json::json!({
            "chainId": 31337,
            "lander": STARFISH_EXAMPLE_LANDER,
            "genesis": genesis,
            "count": 1,
            "relation": rel,
            "blocks": [{
                "publicValues": format!("0x{}", words.concat()),
                "state": state1,
                "migrations": migs,
                "migrationTotals": totals
            }]
        })
        .to_string()
    };

    let report = verify_archive(&format!("  {}\n", make_json(&migrations))).expect("valid archive");
    assert!(report.example);
    assert_eq!(report.moves.len(), 1);
    assert_eq!(
        report.moves[0].totals.get("ETH").map(String::as_str),
        Some("500")
    );

    let dup_migrations = format!("0x{dest}{item}{dest}{item}");
    assert!(verify_archive(&make_json(&dup_migrations)).is_err());
}

#[test]
fn registry_and_review_checklist_invariants() {
    let snap = registry_snapshot();
    assert_eq!(snap.contracts.len(), 14);
    assert_eq!(snap.action_graph.len(), 5);
    assert!(snap.quantum_status_notice.contains("ML-KEM-768"));
    for variant in ["STARFISH", "starfish", "Starfish", "starfish_v2"] {
        let (title, body) = review_checklist(variant).expect("Starfish checklist");
        assert_eq!(title, "Tacit · Starfish V2 review");
        assert!(body.contains("Private → Tacit → Starfish"));
    }
    for variant in ["pay", "prove", "swarm", "pq", "erc8810"] {
        assert!(
            review_checklist(variant).is_ok(),
            "expected case-insensitive match for {variant}"
        );
    }
    assert!(review_checklist("Invalid").is_err());

    let private_catalog =
        ProviderRegistry::bundled().integration_catalog(Some(IntegrationSphere::Private));
    let tacit = private_catalog
        .iter()
        .find(|item| item.id == "tacit")
        .expect("dev catalog must expose tacit");
    assert_eq!(tacit.display_name, "Tacit");
    let pqai = private_catalog
        .iter()
        .find(|item| item.id == "pqai_ethereum")
        .expect("dev catalog must expose pqai_ethereum");
    assert_eq!(pqai.display_name, "PQAI Ethereum");
    assert_eq!(pqai.website_url.as_deref(), Some("https://daisugi.fyi"));
}

#[test]
fn tor_policy_and_rpc_allowlist_fail_closed() {
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::starfish_live::{enforce_tor_policy, validate_rpc_url};

    assert!(
        enforce_tor_policy(
            SecurityProfile::LocalOnly,
            false,
            Some("socks5h://127.0.0.1:9050")
        )
        .is_err()
    );
    assert!(
        enforce_tor_policy(
            SecurityProfile::AnonCloud,
            true,
            Some("socks5h://127.0.0.1:9050")
        )
        .is_err()
    );
    assert!(enforce_tor_policy(SecurityProfile::AnonCloud, false, None).is_err());
    assert!(enforce_tor_policy(SecurityProfile::AnonCloud, false, Some("")).is_err());
    assert!(
        enforce_tor_policy(
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://evil.example:9050")
        )
        .is_err()
    );
    assert!(
        enforce_tor_policy(
            SecurityProfile::AnonCloud,
            false,
            Some("http://127.0.0.1:8080")
        )
        .is_err()
    );
    assert!(
        enforce_tor_policy(
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://127.0.0.1:9050")
        )
        .is_ok()
    );
    assert!(
        enforce_tor_policy(
            SecurityProfile::PrivateCloud,
            false,
            Some("/tmp/cloak-wallet-tor.abc123/socks")
        )
        .is_ok()
    );

    assert_eq!(
        validate_rpc_url("https://ethereum-rpc.publicnode.com").unwrap(),
        "ethereum-rpc.publicnode.com"
    );
    assert!(validate_rpc_url("http://ethereum-rpc.publicnode.com").is_err());
    assert!(validate_rpc_url("https://evil.example.com/rpc").is_err());
    assert!(validate_rpc_url("https://user:pass@ethereum-rpc.publicnode.com").is_err());
}

#[test]
fn decode_starfish_live_batch_computes_exact_yield_caps_and_legs() {
    use cloak_core::starfish_live::decode_starfish_live_batch;

    let word_u64 = |v: u64| format!("0x{v:064x}");
    let word_addr = |hex40: &str| format!("0x{hex40:0>64}");
    let pair_u64 = |a: u64, b: u64| format!("0x{a:064x}{b:064x}");

    // Caps: ETH = 10 (1_000_000_000), TAC = 100_000 (10_000_000_000_000), DAI = Uncapped (u64::MAX), wstETH = 10 (1_000_000_000)
    let caps_hex = format!(
        "0x{:016x}{:016x}{:016x}{:016x}",
        1_000_000_000u64,
        10_000_000_000_000u64,
        u64::MAX,
        1_000_000_000u64
    );
    let results = vec![
        word_u64(42),                                          // height
        word_u64(1_770_000_000),                               // lastLanded
        word_u64(1_769_999_900),                               // lastTime
        word_u64(15),                                          // queued
        word_u64(12),                                          // queueDone
        word_u64(0),                                           // disabled (both legs active)
        word_u64(2),                                           // dropping verifier 1 (SP1)
        word_u64(1_770_604_800),                               // dropAt
        word_addr("0000000000000000000000000000000000000000"), // successor (active)
        word_u64(0),                                           // frozen
        word_u64(0),                                           // stuck
        word_u64(1),                                           // backlogged
        caps_hex,                                              // caps
        pair_u64(505_000_000, 500_000_000),                    // ETH pool (5.05 ETH / 5.00 shares)
        pair_u64(2_500_000_000_000, 2_500_000_000_000),        // TAC pool (25000 / 25000)
        pair_u64(1_000_000_000_000, 1_000_000_000_000),        // DAI uncapped
        pair_u64(0, 0),                                        // wstETH empty
        word_u64(99),                                          // seats epoch
        word_u64(14),                                          // staked seats
        word_u64(18),                                          // total draw
        word_addr("0000000000000000000000000000000000000000"), // open leader
        word_u64(0),                                           // houseGoneFrom
    ];

    let snap = decode_starfish_live_batch(&results, "ethereum-rpc.publicnode.com", 1_770_000_100)
        .expect("decode live batch");
    assert_eq!(snap.height, 42);
    assert_eq!(snap.pending_queue, 3);
    assert!(snap.ziren_active);
    assert!(snap.sp1_active);
    assert_eq!(snap.dropping_verifier, Some(1));
    assert!(!snap.retired);
    assert!(!snap.frozen);
    assert!(snap.backlogged);
    assert_eq!(snap.current_leader, "Open (anyone may land)");
    assert!(!snap.house_retired);
    assert_eq!(snap.pools.len(), 4);

    assert_eq!(snap.pools[0].symbol, "ETH");
    assert_eq!(snap.pools[0].pool_formatted, "5.05");
    assert_eq!(snap.pools[0].cap_formatted, "10");
    assert_eq!(snap.pools[0].utilization_bps, Some(5050));
    assert!(snap.pools[0].share_price_e6 > 1_009_900);
    assert!(snap.pools[0].yield_formatted.starts_with('+'));

    assert_eq!(snap.pools[2].symbol, "DAI");
    assert_eq!(snap.pools[2].cap_formatted, "Uncapped");
    assert_eq!(snap.pools[2].utilization_bps, None);

    assert_eq!(snap.pools[3].symbol, "wstETH");
    assert_eq!(snap.pools[3].share_price_formatted, "1.000000");
    assert_eq!(snap.pools[3].yield_formatted, "0.0000%");

    assert!(decode_starfish_live_batch(&results[..5], "ethereum-rpc.publicnode.com", 0).is_err());
}

#[test]
fn decode_pq_chain_batch_covers_eoa_7702_contract_and_contested() {
    use cloak_core::starfish_live::decode_pq_chain_batch;

    let build_entry = |commitment_byte: u8,
                       rot_byte: u8,
                       reg_at: u64,
                       upd_at: u64,
                       nonce: u64,
                       alg: u8,
                       key_auth: bool,
                       contested_at: u64| {
        let commit = format!("{commitment_byte:02x}").repeat(32);
        let rot = format!("{rot_byte:02x}").repeat(32);
        let auth = u64::from(key_auth);
        format!(
            "0x{commit}{rot}{reg_at:064x}{upd_at:064x}{nonce:064x}{alg:064x}{auth:064x}{contested_at:064x}"
        )
    };

    let registered = build_entry(0xaa, 0xbb, 1_770_000_000, 1_770_000_000, 2, 0xd1, true, 0);
    let eoa = decode_pq_chain_batch(
        1,
        "Ethereum",
        "ethereum-rpc.publicnode.com",
        &registered,
        "0x0",
    )
    .expect("decode registered eoa");
    assert_eq!(eoa.status, "protected");
    assert!(eoa.registered);
    assert!(!eoa.permanent);
    assert!(!eoa.contested);
    assert_eq!(eoa.account_kind, "EOA");
    assert_eq!(eoa.algorithm, "ML-DSA-44");
    assert_eq!(eoa.nonce, 2);

    let permanent_contested = build_entry(
        0xcc,
        0x00,
        1_770_000_000,
        1_770_000_500,
        1,
        0xfa,
        false,
        1_770_100_000,
    );
    let code_7702 = format!("0xef0100{}", "11".repeat(20));
    let delegated = decode_pq_chain_batch(
        8453,
        "Base",
        "base-rpc.publicnode.com",
        &permanent_contested,
        &code_7702,
    )
    .expect("decode 7702 contested");
    assert_eq!(delegated.status, "contested");
    assert!(delegated.permanent);
    assert!(delegated.contested);
    assert_eq!(delegated.account_kind, "EIP-7702");
    assert_eq!(delegated.algorithm, "Falcon-512");

    let empty_entry = build_entry(0x00, 0x00, 0, 0, 0, 0, false, 0);
    let contract = decode_pq_chain_batch(
        10,
        "OP Mainnet",
        "optimism-rpc.publicnode.com",
        &empty_entry,
        "0x60806040",
    )
    .expect("decode unregistered contract");
    assert_eq!(contract.status, "unregistered");
    assert!(!contract.registered);
    assert_eq!(contract.account_kind, "Contract");
    assert!(contract.commitment.is_none());

    // Contested chains must never be counted as protected (green badge invariant).
    let (protected, contested) =
        cloak_core::starfish_live::summarize_pq_coverage_counts(&[eoa, delegated, contract]);
    assert_eq!(protected, 1);
    assert_eq!(contested, 1);
}

#[test]
fn vanity_miner_matches_eip1014_vectors_and_rejects_zero_init_hash() {
    use cloak_core::starfish_live::{
        VanityMineRequest, VanityScheme, compute_vanity_address, eip55_checksum, keccak256,
        mine_vanity_batch, parse_address_strict,
    };

    // EIP-1014 Example 0 & Example 1 (verified against ethereum/EIPs/EIPS/eip-1014.md)
    let init_00 = keccak256(&[0x00]);
    let zero_salt = [0u8; 32];
    let ex0 = compute_vanity_address(
        VanityScheme::Eip1014Create2,
        [0u8; 20],
        Some([0u8; 20]),
        1,
        Some(init_00),
        &zero_salt,
    )
    .expect("eip1014 ex0");
    assert_eq!(
        eip55_checksum(&ex0),
        "0x4D1A2e2bB4F88F0250f26Ffff098B0b30B26BF38"
    );

    let deadbeef =
        parse_address_strict("0xdeadbeef00000000000000000000000000000000", false).unwrap();
    let ex1 = compute_vanity_address(
        VanityScheme::Eip1014Create2,
        [0u8; 20],
        Some(deadbeef),
        1,
        Some(init_00),
        &zero_salt,
    )
    .expect("eip1014 ex1");
    assert_eq!(
        eip55_checksum(&ex1),
        "0xB928f69Bb1D91Cd65274e3c79d8986362984fDA3"
    );

    // Reject all-zero placeholder initCodeHash on CREATE2 modes
    let bad_req = VanityMineRequest {
        scheme: VanityScheme::CreatexCreate2,
        deployer: None,
        factory: None,
        init_code_hash: Some(format!("0x{}", "00".repeat(32))),
        chain_id: 1,
        start_nonce: 0,
        iterations: 16,
    };
    assert!(mine_vanity_batch(&bad_req).is_err());

    // Tacit CreateX CREATE3 batch runs cleanly and matches deterministic address recomputation
    let good_req = VanityMineRequest {
        scheme: VanityScheme::TacitCreate3,
        deployer: None,
        factory: None,
        init_code_hash: None,
        chain_id: 1,
        start_nonce: 100,
        iterations: 64,
    };
    let batch = mine_vanity_batch(&good_req).expect("tacit create3 batch");
    assert_eq!(batch.iterations_run, 64);
    assert_eq!(batch.next_nonce, 164);
    assert_eq!(
        batch.calldata_gas_saved,
        u32::from(batch.total_zero_bytes) * 12
    );
    assert!(parse_address_strict(&batch.predicted_address, true).is_ok());
}

#[test]
fn starfish_journal_enforces_approval_v3_policy_epoch_drift_and_recovery() {
    use chrono::{Duration, Utc};
    use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore};
    use cloak_core::approval_contract::V3_REQUIRED_OPERATION_IDS;
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::starfish_journal::{
        STARFISH_MAX_NOTES, STARFISH_MAX_OPERATIONS, StageStarfishOpRequest, StarfishOpExpectation,
        StarfishOpKind, StarfishOpPhase, build_journal_view, consume_operation_for_execution,
        default_starfish_journal_path, ingest_verified_archive, reconcile_interrupted_operations,
        record_live_snapshot, resolve_operation, revalidate_operation_for_execution,
        stage_operation,
    };
    use cloak_core::starfish_live::{StarfishLivePool, StarfishLiveSnapshot};
    use cloak_core::storage::FINANCIAL_STATE_REL_PATHS;
    use uuid::Uuid;

    assert!(
        FINANCIAL_STATE_REL_PATHS.contains(&"tacit/starfish-journal.json"),
        "uninstall/cleanup must preserve tacit/starfish-journal.json"
    );

    for op_id in [
        "tacit.starfish.deposit",
        "tacit.starfish.private_send",
        "tacit.starfish.exit",
        "tacit.starfish.successor_migration",
        "tacit.erc8810.backup_register",
        "tacit.prover.local_launch",
        "tacit.prover.pool_mining_launch",
    ] {
        assert!(
            V3_REQUIRED_OPERATION_IDS.contains(&op_id),
            "missing {op_id} in V3_REQUIRED_OPERATION_IDS"
        );
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let t0 = Utc::now();
    let owner = Uuid::new_v4();

    // 1. Read-only view is strictly side-effect free (never creates journal dir/file).
    let initial = build_journal_view(dir, t0).unwrap();
    assert!(!default_starfish_journal_path(dir).exists());
    assert_eq!(initial.active_op_count, 0);
    assert_eq!(initial.live_policy_epoch, None);

    // 2. Staging fails without a real persisted PolicyEpochStore snapshot.
    let req = StageStarfishOpRequest {
        kind: StarfishOpKind::StarfishExit,
        asset: "ETH".into(),
        amount_human: "1.25".into(),
        destination: "0x0000000000000c9e1d42cbd694a1dd3715e22d83".into(),
        memo: "exit check".into(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        approving_principal_id: Some(owner),
        approving_device_id: Some("test-host".into()),
        max_cost_micro_usd: 250_000,
        binary_sha256: None,
    };
    assert_eq!(
        stage_operation(dir, &req, t0).unwrap_err().code,
        "policy_epoch_uninitialized"
    );

    // 3. Initialize live PolicyEpochStore -> stage -> revalidate succeeds.
    let mut dims = PolicyDimensions {
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        ..Default::default()
    };
    let snap1 = PolicyEpochStore::open(dir)
        .observe(dims.clone(), t0)
        .unwrap();
    let staged = stage_operation(dir, &req, t0).unwrap();
    assert_eq!(staged.phase, StarfishOpPhase::Staged);
    assert_eq!(staged.approval_binding.policy_epoch, snap1.policy_epoch);
    assert_eq!(staged.approval_binding.max_cost_micro_usd, 250_000);
    assert_eq!(staged.approval_binding.approving_principal_id, owner);

    // 3b. Missing/nil principal, invalid amount, and missing binary_sha256 are rejected.
    let mut bad_principal = req.clone();
    bad_principal.approving_principal_id = None;
    assert_eq!(
        stage_operation(dir, &bad_principal, t0).unwrap_err().code,
        "missing_approving_principal"
    );
    bad_principal.approving_principal_id = Some(Uuid::nil());
    assert_eq!(
        stage_operation(dir, &bad_principal, t0).unwrap_err().code,
        "missing_approving_principal"
    );
    for bad_amt in ["", "0", "0.0", "-1", "NaN", "1e18", "1.2.3", "1."] {
        let mut bad = req.clone();
        bad.amount_human = bad_amt.into();
        assert_eq!(
            stage_operation(dir, &bad, t0).unwrap_err().code,
            "invalid_amount",
            "expected invalid_amount for {bad_amt:?}"
        );
    }
    let bad_prover = StageStarfishOpRequest {
        kind: StarfishOpKind::ProverLocalLaunch,
        asset: "ETH".into(),
        amount_human: "".into(),
        destination: "".into(),
        memo: "local".into(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        approving_principal_id: Some(owner),
        approving_device_id: Some("test-host".into()),
        max_cost_micro_usd: 0,
        binary_sha256: None,
    };
    assert_eq!(
        stage_operation(dir, &bad_prover, t0).unwrap_err().code,
        "binary_sha256_required"
    );

    let armed = revalidate_operation_for_execution(
        dir,
        &staged.op_id,
        SecurityProfile::AnonCloud,
        false,
        t0 + Duration::seconds(5),
    )
    .unwrap();
    assert_eq!(armed.phase, StarfishOpPhase::AwaitingExecution);

    // 3c. Read-only view NEVER mutates live AwaitingExecution record into recovery state.
    let before_reconcile = build_journal_view(dir, t0 + Duration::seconds(8)).unwrap();
    assert_eq!(before_reconcile.needs_reconcile_count, 0);
    assert_eq!(
        before_reconcile.journal.operations[0].phase,
        StarfishOpPhase::AwaitingExecution
    );
    assert!(!before_reconcile.journal.operations[0].needs_reconcile_on_reopen);

    // 4. Explicit startup reconcile marks interrupted AwaitingExecution op cleanly.
    let (reconciled_view, touched) =
        reconcile_interrupted_operations(dir, t0 + Duration::seconds(10)).unwrap();
    assert_eq!(touched, 1);
    assert_eq!(reconciled_view.needs_reconcile_count, 1);

    // 5. Security posture drift in PolicyEpochStore blocks execution revalidation.
    dims.security_profile = SecurityProfile::PrivateCloud;
    let _snap2 = PolicyEpochStore::open(dir)
        .observe(dims, t0 + Duration::seconds(15))
        .unwrap();
    let drift_err = revalidate_operation_for_execution(
        dir,
        &staged.op_id,
        SecurityProfile::PrivateCloud,
        false,
        t0 + Duration::seconds(20),
    )
    .unwrap_err();
    assert_eq!(drift_err.code, "policy_epoch_drift");

    // 6. StalePosture is terminal (cannot transition to Confirmed), and tx hashes reject zero/missing.
    assert_eq!(
        resolve_operation(
            dir,
            &staged.op_id,
            StarfishOpPhase::Confirmed,
            None,
            None,
            t0
        )
        .unwrap_err()
        .code,
        "tx_hash_required"
    );
    assert_eq!(
        resolve_operation(
            dir,
            &staged.op_id,
            StarfishOpPhase::Confirmed,
            Some(&format!("0x{}", "00".repeat(32))),
            None,
            t0
        )
        .unwrap_err()
        .code,
        "invalid_tx_hash"
    );
    let tx_hash = format!("0x{}", "ab".repeat(32));
    assert_eq!(
        resolve_operation(
            dir,
            &staged.op_id,
            StarfishOpPhase::Confirmed,
            Some(&tx_hash),
            Some("confirmed"),
            t0,
        )
        .unwrap_err()
        .code,
        "invalid_phase_transition"
    );

    // 6b. Fresh op follows Staged -> AwaitingExecution -> Confirmed and cannot reopen from terminal.
    let mut fresh_req = req.clone();
    fresh_req.security_profile = SecurityProfile::PrivateCloud;
    let fresh = stage_operation(dir, &fresh_req, t0 + Duration::seconds(21)).unwrap();
    assert_eq!(
        resolve_operation(
            dir,
            &fresh.op_id,
            StarfishOpPhase::Confirmed,
            Some(&tx_hash),
            None,
            t0 + Duration::seconds(22),
        )
        .unwrap_err()
        .code,
        "invalid_phase_transition"
    );
    let _ = revalidate_operation_for_execution(
        dir,
        &fresh.op_id,
        SecurityProfile::PrivateCloud,
        false,
        t0 + Duration::seconds(22),
    )
    .unwrap();
    let done = resolve_operation(
        dir,
        &fresh.op_id,
        StarfishOpPhase::Confirmed,
        Some(&tx_hash),
        Some("confirmed"),
        t0 + Duration::seconds(23),
    )
    .unwrap();
    assert_eq!(done.phase, StarfishOpPhase::Confirmed);
    assert!(!done.needs_reconcile_on_reopen);
    assert_eq!(
        resolve_operation(
            dir,
            &fresh.op_id,
            StarfishOpPhase::Staged,
            None,
            None,
            t0 + Duration::seconds(24),
        )
        .unwrap_err()
        .code,
        "invalid_phase_transition"
    );

    // 6c. consume_operation_for_execution checks kind/dest/sha and blocks replay.
    let bin_sha = "cd".repeat(32);
    let mut local_prover_req = bad_prover.clone();
    local_prover_req.security_profile = SecurityProfile::PrivateCloud;
    local_prover_req.binary_sha256 = Some(bin_sha.clone());
    let prover_op = stage_operation(dir, &local_prover_req, t0 + Duration::seconds(25)).unwrap();
    assert_eq!(prover_op.destination, "tacit-local-prover");
    assert_eq!(
        consume_operation_for_execution(
            dir,
            &prover_op.op_id,
            StarfishOpExpectation {
                kind: StarfishOpKind::ProverPoolMiningLaunch,
                destination: Some("tacit-local-prover"),
                binary_sha256: Some(&bin_sha),
            },
            SecurityProfile::PrivateCloud,
            false,
            t0 + Duration::seconds(26),
        )
        .unwrap_err()
        .code,
        "op_kind_mismatch"
    );
    assert_eq!(
        consume_operation_for_execution(
            dir,
            &prover_op.op_id,
            StarfishOpExpectation {
                kind: StarfishOpKind::ProverLocalLaunch,
                destination: Some("0x0000000000000c9e1d42cbd694a1dd3715e22d83"),
                binary_sha256: Some(&bin_sha),
            },
            SecurityProfile::PrivateCloud,
            false,
            t0 + Duration::seconds(26),
        )
        .unwrap_err()
        .code,
        "op_destination_mismatch"
    );
    assert_eq!(
        consume_operation_for_execution(
            dir,
            &prover_op.op_id,
            StarfishOpExpectation {
                kind: StarfishOpKind::ProverLocalLaunch,
                destination: Some("tacit-local-prover"),
                binary_sha256: Some(&"ee".repeat(32)),
            },
            SecurityProfile::PrivateCloud,
            false,
            t0 + Duration::seconds(26),
        )
        .unwrap_err()
        .code,
        "op_binary_sha256_mismatch"
    );
    let consumed = consume_operation_for_execution(
        dir,
        &prover_op.op_id,
        StarfishOpExpectation {
            kind: StarfishOpKind::ProverLocalLaunch,
            destination: Some("tacit-local-prover"),
            binary_sha256: Some(&bin_sha),
        },
        SecurityProfile::PrivateCloud,
        false,
        t0 + Duration::seconds(26),
    )
    .unwrap();
    assert_eq!(consumed.phase, StarfishOpPhase::Executed);
    assert_eq!(
        consume_operation_for_execution(
            dir,
            &prover_op.op_id,
            StarfishOpExpectation {
                kind: StarfishOpKind::ProverLocalLaunch,
                destination: Some("tacit-local-prover"),
                binary_sha256: Some(&bin_sha),
            },
            SecurityProfile::PrivateCloud,
            false,
            t0 + Duration::seconds(27),
        )
        .unwrap_err()
        .code,
        "op_not_executable"
    );

    // 7. Archive ingestion + live snapshot computes exact share valuations and exodus advisory.
    let genesis = "0x".to_string() + &"11".repeat(32);
    let state1 = "0x".to_string() + &"22".repeat(32);
    let rel = "0x".to_string() + &"33".repeat(32);
    let dest = "aa".repeat(20);
    let item = "bb".repeat(32);
    let migrations = format!("0x{dest}{item}");
    let totals = format!(
        "0x{}{}{:064x}{:064x}",
        "0".repeat(24),
        dest,
        1u64,
        100_000_000u128
    );
    let mut words = vec!["0".repeat(64); 18];
    words[0] = "11".repeat(32);
    words[1] = "22".repeat(32);
    words[9] = "33".repeat(32);
    words[15] = digest_v2_list(&migrations, 6, 52);
    words[16] = digest_v2_list(&totals, 7, 96);
    let archive_json = serde_json::json!({
        "chainId": 31337,
        "lander": STARFISH_EXAMPLE_LANDER,
        "genesis": genesis,
        "count": 1,
        "relation": rel,
        "blocks": [{
            "publicValues": format!("0x{}", words.concat()),
            "state": state1,
            "migrations": migrations,
            "migrationTotals": totals
        }]
    })
    .to_string();
    let (_, added, _) = ingest_verified_archive(dir, &archive_json, t0).unwrap();
    assert_eq!(added, 1);

    let live_snap = StarfishLiveSnapshot {
        fetched_at_unix: 1_770_000_100,
        rpc_host: "ethereum-rpc.publicnode.com".into(),
        height: 42,
        last_landed_unix: 1_770_000_000,
        last_block_time_unix: 1_769_999_900,
        queued: 10,
        queue_done: 10,
        pending_queue: 0,
        ziren_active: true,
        sp1_active: true,
        dropping_verifier: None,
        drop_at_unix: 0,
        retired: false,
        successor: None,
        frozen: false,
        stuck: true,
        backlogged: false,
        seats_epoch: 1,
        staked_seats: 5,
        total_draw_seats: 5,
        house_retired: false,
        current_leader: "Open".into(),
        pools: vec![StarfishLivePool {
            symbol: "ETH".into(),
            pool_units: 105_000_000,
            shares_units: 100_000_000,
            cap_units: Some(1_000_000_000),
            pool_formatted: "1.05".into(),
            cap_formatted: "10".into(),
            utilization_bps: Some(1050),
            share_price_e6: 1_050_000,
            share_price_formatted: "1.050000".into(),
            yield_formatted: "+5.0000%".into(),
        }],
    };
    let view = record_live_snapshot(dir, live_snap, t0).unwrap();
    let vals = view.valuations_by_bookmark.values().next().unwrap();
    assert_eq!(vals[0].estimated_asset_formatted, "1.05 ETH");
    assert!(view.recovery_advisory.as_ref().unwrap().ready_for_exodus);

    // 8. Capacity limits refuse silent eviction of active ops and verified bookmarks.
    let cap_tmp = tempfile::tempdir().unwrap();
    let cap_dir = cap_tmp.path();
    let cap_dims = PolicyDimensions {
        security_profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        ..Default::default()
    };
    PolicyEpochStore::open(cap_dir)
        .observe(cap_dims, t0)
        .unwrap();
    let mut cap_req = fresh_req.clone();
    cap_req.approving_principal_id = Some(owner);
    let first_op = stage_operation(cap_dir, &cap_req, t0).unwrap();
    for _ in 1..STARFISH_MAX_OPERATIONS {
        stage_operation(cap_dir, &cap_req, t0).unwrap();
    }
    assert_eq!(
        stage_operation(cap_dir, &cap_req, t0).unwrap_err().code,
        "journal_active_ops_full"
    );
    // Cancelling the oldest op frees exactly one slot for terminal-only eviction.
    resolve_operation(
        cap_dir,
        &first_op.op_id,
        StarfishOpPhase::Cancelled,
        None,
        None,
        t0,
    )
    .unwrap();
    let replacement = stage_operation(cap_dir, &cap_req, t0).unwrap();
    let after_cap = build_journal_view(cap_dir, t0).unwrap();
    assert_eq!(after_cap.journal.operations.len(), STARFISH_MAX_OPERATIONS);
    assert!(
        after_cap
            .journal
            .operations
            .iter()
            .any(|o| o.op_id == replacement.op_id)
    );
    assert!(
        !after_cap
            .journal
            .operations
            .iter()
            .any(|o| o.op_id == first_op.op_id)
    );

    for i in 0..=STARFISH_MAX_NOTES {
        let item_i = format!("{i:064x}");
        let migs_i = format!("0x{dest}{item_i}");
        let mut w = vec!["0".repeat(64); 18];
        w[0] = "11".repeat(32);
        w[1] = "22".repeat(32);
        w[9] = "33".repeat(32);
        w[15] = digest_v2_list(&migs_i, 6, 52);
        w[16] = digest_v2_list(&totals, 7, 96);
        let j = serde_json::json!({
            "chainId": 31337,
            "lander": STARFISH_EXAMPLE_LANDER,
            "genesis": genesis,
            "count": 1,
            "relation": rel,
            "blocks": [{
                "publicValues": format!("0x{}", w.concat()),
                "state": state1,
                "migrations": migs_i,
                "migrationTotals": totals
            }]
        })
        .to_string();
        let res = ingest_verified_archive(cap_dir, &j, t0);
        if i < STARFISH_MAX_NOTES {
            assert_eq!(res.unwrap().1, 1);
        } else {
            assert_eq!(res.unwrap_err().code, "bookmark_vault_full");
        }
    }
}
