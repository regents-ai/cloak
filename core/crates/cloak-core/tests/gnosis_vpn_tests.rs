//! Comprehensive zero-privilege state-machine, verification, posture, and MCP tests for
//! `cloak_core::gnosis_vpn`. Uses fixture-backed `gnosis_vpn-ctl` JSON responses and temp files.

use std::fs;
use std::path::{Path, PathBuf};

use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore, PolicySnapshot};
use cloak_core::app_platform::{
    DomainMcpCallContext, PendingProposalStatus, all_domain_mcp_tool_definitions,
    collect_pending_proposals, domain_mcp_registry, is_registered_remote_safe_tool,
};
use cloak_core::gnosis_vpn::{
    BinaryPinState, CtlExecOutput, EX_NOPERM, EX_UNAVAILABLE, FixtureCtlRunner,
    GnosisVpnActionKind, GnosisVpnActionRequest, GnosisVpnApprovalPrepareRequest,
    GnosisVpnBinaryRole, GnosisVpnConnectionPhase, GnosisVpnCtlRunner, GnosisVpnFundingReadiness,
    GnosisVpnPinRequest, GnosisVpnPostureInput, GnosisVpnProposalStatus, GnosisVpnReachability,
    GnosisVpnRuntimeEnv, collect_gnosis_vpn_pending_proposals, default_gnosis_vpn_journal_path,
    dispatch_gnosis_vpn_mcp_tool_with_runner, execute_gnosis_vpn_action_with_runner, format_wei_18,
    inspect_gnosis_vpn_status_with_runner, is_zero_balance, load_gnosis_vpn_journal_read_only,
    pin_verified_binary_in_dirs, prepare_gnosis_vpn_approval,
    teardown_gnosis_vpn_for_posture_with_runner, unpin_binary, update_gnosis_vpn_proposal_status,
    validate_destination_id, validate_socket_path,
};
#[cfg(unix)]
use cloak_core::gnosis_vpn::{
    VerifiedProcessCtlRunner, inspect_single_binary, is_safe_binary_path, pin_verified_binary,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::trust_bundle::sha256_file_hex;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

fn create_fake_ctl(dir: &Path, body: &[u8]) -> (PathBuf, String) {
    let canon = fs::canonicalize(dir).expect("canonicalize temp bin dir");
    let path = canon.join("gnosis_vpn-ctl");
    fs::write(&path, body).expect("write fake ctl");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod 755");
    }
    let sha = sha256_file_hex(&path).expect("hash fake ctl");
    (path, sha)
}

fn pin_in_test_dir(
    data_dir: &Path,
    bin_dir: &Path,
    ctl_path: &Path,
    sha: &str,
    tag: Option<String>,
    now: DateTime<Utc>,
) -> Result<cloak_core::gnosis_vpn::PinnedBinaryEntry, cloak_core::gnosis_vpn::GnosisVpnError> {
    let canon = fs::canonicalize(bin_dir).expect("canonicalize allowed dir");
    pin_verified_binary_in_dirs(
        data_dir,
        GnosisVpnPinRequest {
            role: GnosisVpnBinaryRole::Ctl,
            binary_path: ctl_path,
            expected_sha256: sha,
            release_tag: tag,
        },
        &[canon],
        now,
    )
}

fn seed_policy(
    data_dir: &Path,
    profile: SecurityProfile,
    offline: bool,
    now: DateTime<Utc>,
) -> PolicySnapshot {
    let dims = PolicyDimensions {
        security_profile: profile,
        offline_session_enforced: offline,
        tor_running: false,
        ..Default::default()
    };
    PolicyEpochStore::open(data_dir)
        .observe(dims, now)
        .expect("seed policy epoch")
}

struct RecordingRunner {
    inner: FixtureCtlRunner,
    calls: Mutex<Vec<Vec<String>>>,
}

impl RecordingRunner {
    fn new(inner: FixtureCtlRunner) -> Self {
        Self {
            inner,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn recorded(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

impl GnosisVpnCtlRunner for RecordingRunner {
    fn run_ctl(
        &self,
        ctl_path: &Path,
        socket_path: Option<&Path>,
        args: &[&str],
    ) -> Result<CtlExecOutput, String> {
        self.calls
            .lock()
            .unwrap()
            .push(args.iter().map(|s| (*s).to_string()).collect());
        self.inner.run_ctl(ctl_path, socket_path, args)
    }
}

fn ready_status_json(connected_dest: Option<&str>, other_vpns: &[&str]) -> String {
    let connection = match connected_dest {
        Some(dest) => json!({
            "type": "connected",
            "destination": dest,
            "since": 1_765_000_000_000u64,
            "tunnel_ping_rtt": 48u64,
            "stall": null,
            "pix": {
                "phase": { "type": "funded" },
                "chunk_bytes": 1_048_576u64,
                "bytes_bought": 5_242_880u64,
                "bytes_left": 2_097_152u64
            }
        }),
        None => json!({ "type": "disconnected" }),
    };

    json!({
        "type": "status",
        "data": {
            "run_mode": {
                "type": "running",
                "hopr_status": { "type": "running" },
                "funding_status": null,
                "channel_maintenance": { "type": "ok" }
            },
            "destinations": [
                {
                    "destination": {
                        "id": "berlin-a1b2",
                        "meta": {
                            "name": "Berlin Exit",
                            "description": "Low-latency EU HOPR exit",
                            "other": {}
                        },
                        "geo": { "country": "DE", "source": { "type": "announced_ip" } },
                        "address": "0x1111111111111111111111111111111111111111",
                        "hops": 2,
                        "gnosis_vpn_server": "127.0.0.1:8080",
                        "wireguard_server": "127.0.0.1:51820",
                        "source": { "type": "discovered" },
                        "overrides": { "configured_meta": {} }
                    },
                    "route_health": {
                        "state": { "type": "ready" },
                        "last_error": null,
                        "walked_at": 1_765_000_000_000u64,
                        "percent_of_best": 98,
                        "quick_probe": {
                            "type": "checked",
                            "checked_at": 1_765_000_000_000u64,
                            "versions": { "api": ["1"], "server": "1.4.2" },
                            "api_version": "1",
                            "load": {
                                "slots": { "total": 20, "available": 14, "connected": 6 },
                                "load_avg": { "one": 0.2, "five": 0.2, "fifteen": 0.1, "nproc": 4 }
                            },
                            "status_rtt": 44
                        }
                    }
                },
                {
                    "destination": {
                        "id": "zurich-c3d4",
                        "meta": { "name": "Zurich Exit", "description": null, "other": {} },
                        "geo": { "country": "CH", "source": { "type": "announced_ip" } },
                        "address": "0x2222222222222222222222222222222222222222",
                        "hops": 1,
                        "gnosis_vpn_server": "127.0.0.1:8080",
                        "wireguard_server": "127.0.0.1:51820",
                        "source": { "type": "configured" },
                        "overrides": { "configured_meta": {} }
                    },
                    "route_health": {
                        "state": { "type": "no_route" },
                        "last_error": "no path in HOPR graph",
                        "walked_at": 1_765_000_000_000u64,
                        "percent_of_best": null,
                        "quick_probe": null
                    }
                }
            ],
            "target": connected_dest,
            "connection": connection,
            "disconnecting": [],
            "probes": [],
            "pix_chunk_bytes": 1_048_576u64,
            "pix_price_per_byte": "0",
            "recent": ["berlin-a1b2"],
            "mode": { "type": "normal" },
            "bootstrap_available": true,
            "other_vpns": other_vpns
        }
    })
    .to_string()
}

fn funded_balance_json(node_xdai_wei: &str, safe_wxhopr_wei: &str) -> String {
    json!({
        "type": "balance",
        "data": {
            "type": "available",
            "data": {
                "node": node_xdai_wei,
                "safe": safe_wxhopr_wei,
                "channels_out": [
                    { "peer": "0xaaaa" },
                    { "peer": "0xbbbb" }
                ],
                "info": {
                    "node_address": "0x3333333333333333333333333333333333333333",
                    "safe_address": "0x4444444444444444444444444444444444444444"
                },
                "pix_pool": "2500000000000000000",
                "pix_reserved": "0"
            }
        }
    })
    .to_string()
}

fn info_json() -> String {
    json!({
        "type": "info",
        "data": {
            "version": "1.4.2",
            "package_version": "1.4.2",
            "log_file": "/var/log/gnosisvpn.log",
            "worker_log_dir": "/Users/test/Library/Logs/GnosisVPN"
        }
    })
    .to_string()
}

#[test]
fn unpinned_or_tampered_binary_blocks_execution_and_reads_are_side_effect_free() {
    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\necho fake-ctl\n");
    let sock = data.path().join("gnosisvpn.sock");
    let now = Utc::now();

    let runner = FixtureCtlRunner::new();
    let dirs = vec![fs::canonicalize(bin_dir.path()).unwrap()];
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &dirs,
        socket_path: &sock,
        platform: "macos",
        runner: &runner,
    };
    let posture = GnosisVpnPostureInput {
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        cloak_tor_running: true,
    };

    // Unpinned binary must NOT run and must NOT create journal on read!
    let snap = inspect_gnosis_vpn_status_with_runner(data.path(), posture, env, now).unwrap();
    assert!(!default_gnosis_vpn_journal_path(data.path()).exists());
    assert!(!snap.verification.ctl_verified);
    assert_eq!(
        snap.daemon.reachability,
        GnosisVpnReachability::UnverifiedBinary
    );
    assert!(!snap.posture.connect_allowed);
    assert_eq!(snap.posture.code, "binary_verification_required");

    // Wrong digest rejected when pinning.
    let wrong = "0".repeat(64);
    let err =
        pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &wrong, None, now).unwrap_err();
    assert_eq!(err.code(), "gnosis_vpn_hash_mismatch");

    // Matching digest pins cleanly.
    let pinned = pin_in_test_dir(
        data.path(),
        bin_dir.path(),
        &ctl_path,
        &sha,
        Some("v1.4.2".into()),
        now,
    )
    .unwrap();
    assert_eq!(pinned.sha256, sha);

    // Tamper the binary on disk -> immediate HashMismatch block.
    fs::write(&ctl_path, b"#!/bin/sh\necho tampered\n").unwrap();
    let after_tamper =
        inspect_gnosis_vpn_status_with_runner(data.path(), posture, env, now).unwrap();
    assert!(!after_tamper.verification.ctl_verified);
    assert_eq!(
        after_tamper.verification.binaries[0].state,
        BinaryPinState::HashMismatch
    );
    assert_eq!(
        after_tamper.daemon.reachability,
        GnosisVpnReachability::UnverifiedBinary
    );

    assert!(unpin_binary(data.path(), GnosisVpnBinaryRole::Ctl, now).unwrap());
}

#[cfg(unix)]
#[test]
fn symlink_and_world_writable_binaries_are_rejected() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\necho ok\n");
    let link_path = bin_dir.path().join("gnosis_vpn-ctl-link");
    symlink(&ctl_path, &link_path).unwrap();

    let now = Utc::now();
    let sym_err =
        pin_in_test_dir(data.path(), bin_dir.path(), &link_path, &sha, None, now).unwrap_err();
    assert_eq!(sym_err.code(), "gnosis_vpn_unsafe_binary");

    fs::set_permissions(&ctl_path, fs::Permissions::from_mode(0o777)).unwrap();
    let ww_err =
        pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap_err();
    assert_eq!(ww_err.code(), "gnosis_vpn_unsafe_binary");
}

#[test]
fn handles_in_use_by_other_user_noperm_and_worker_offline_cleanly() {
    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\n");
    let now = Utc::now();
    pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap();

    let sock = data.path().join("gnosisvpn.sock");
    let dirs = vec![fs::canonicalize(bin_dir.path()).unwrap()];
    let posture = GnosisVpnPostureInput {
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        cloak_tor_running: false,
    };

    let noperm_runner = FixtureCtlRunner::new()
        .with_response(
            "info",
            CtlExecOutput {
                exit_code: 0,
                stdout: info_json(),
                stderr: String::new(),
            },
        )
        .with_response(
            "status",
            CtlExecOutput {
                exit_code: EX_NOPERM,
                stdout: json!({ "type": "in_use_by_other_user" }).to_string(),
                stderr: String::new(),
            },
        );
    let snap = inspect_gnosis_vpn_status_with_runner(
        data.path(),
        posture,
        GnosisVpnRuntimeEnv {
            search_dirs: &dirs,
            socket_path: &sock,
            platform: "macos",
            runner: &noperm_runner,
        },
        now,
    )
    .unwrap();
    assert_eq!(
        snap.daemon.reachability,
        GnosisVpnReachability::InUseByOtherUser
    );
    assert_eq!(
        snap.daemon.service_error_code.as_deref(),
        Some("in_use_by_other_user")
    );
    assert!(!snap.posture.connect_allowed);
    assert!(!snap.posture.disconnect_allowed);
    assert_eq!(
        snap.daemon
            .daemon_info
            .as_ref()
            .and_then(|i| i.service_version.as_deref()),
        Some("1.4.2")
    );

    let offline_runner = FixtureCtlRunner::new().with_response(
        "status",
        CtlExecOutput {
            exit_code: EX_UNAVAILABLE,
            stdout: json!({ "type": "worker_offline" }).to_string(),
            stderr: String::new(),
        },
    );
    let snap2 = inspect_gnosis_vpn_status_with_runner(
        data.path(),
        posture,
        GnosisVpnRuntimeEnv {
            search_dirs: &dirs,
            socket_path: &sock,
            platform: "linux",
            runner: &offline_runner,
        },
        now,
    )
    .unwrap();
    assert_eq!(
        snap2.daemon.reachability,
        GnosisVpnReachability::WorkerOffline
    );
    assert!(snap2.posture.connect_allowed);
}

#[test]
fn approval_binding_v3_and_posture_teardown_and_funding_work_end_to_end() {
    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\n");
    let now = Utc::now();
    pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap();

    let sock = data.path().join("gnosisvpn.sock");
    let dirs = vec![fs::canonicalize(bin_dir.path()).unwrap()];
    let posture = GnosisVpnPostureInput {
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        cloak_tor_running: true,
    };

    let runner = FixtureCtlRunner::new()
        .with_response(
            "info",
            CtlExecOutput {
                exit_code: 0,
                stdout: info_json(),
                stderr: String::new(),
            },
        )
        .with_response(
            "status",
            CtlExecOutput {
                exit_code: 0,
                stdout: ready_status_json(Some("berlin-a1b2"), &[]),
                stderr: String::new(),
            },
        )
        .with_response(
            "balance",
            CtlExecOutput {
                exit_code: 0,
                stdout: funded_balance_json("125000000000000000", "15000000000000000000"),
                stderr: String::new(),
            },
        )
        .with_response(
            "connect -- berlin-a1b2",
            CtlExecOutput {
                exit_code: 0,
                stdout: json!({
                    "type": "connect",
                    "data": { "type": "connecting", "destination": "berlin-a1b2" }
                })
                .to_string(),
                stderr: String::new(),
            },
        )
        .with_response(
            "disconnect",
            CtlExecOutput {
                exit_code: 0,
                stdout: json!({
                    "type": "disconnect",
                    "data": { "type": "disconnecting", "destination": "berlin-a1b2" }
                })
                .to_string(),
                stderr: String::new(),
            },
        )
        .with_response(
            "stop-client",
            CtlExecOutput {
                exit_code: 0,
                stdout: json!({
                    "type": "stop_client",
                    "data": { "type": "stopped" }
                })
                .to_string(),
                stderr: String::new(),
            },
        );
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &dirs,
        socket_path: &sock,
        platform: "macos",
        runner: &runner,
    };

    // Inspect funding & destinations & Tor-vs-Mixnet explainer.
    let snap = inspect_gnosis_vpn_status_with_runner(data.path(), posture, env, now).unwrap();
    assert_eq!(
        snap.daemon.connection.phase,
        GnosisVpnConnectionPhase::Connected
    );
    assert_eq!(snap.daemon.destinations.len(), 2);
    assert_eq!(snap.daemon.destinations[0].id, "berlin-a1b2");
    assert_eq!(snap.daemon.destinations[0].quick_probe_rtt_ms, Some(44));
    assert_eq!(
        snap.daemon.funding.readiness,
        GnosisVpnFundingReadiness::Ready
    );
    assert_eq!(
        snap.daemon.funding.node_xdai_display.as_deref(),
        Some("0.125 xDai")
    );
    assert_eq!(
        snap.daemon.funding.safe_wxhopr_display.as_deref(),
        Some("15 wxHOPR")
    );
    assert_eq!(
        snap.daemon.funding.pix_pool_wxhopr_display.as_deref(),
        Some("2.5 wxHOPR")
    );
    assert_eq!(snap.daemon.funding.channels_out_count, 2);
    assert_eq!(snap.tor_vs_mixnet.len(), 4);

    // Connect without ApprovalBindingV3 MUST be blocked!
    let no_bind = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            expected_revision: Some(snap.revision),
            approval_binding: None,
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap_err();
    assert_eq!(no_bind.code(), "approval_binding_v3_required");

    // Seed live PolicyEpochStore (prepare is strictly read-only and refuses uninitialized store).
    seed_policy(data.path(), SecurityProfile::PrivateCloud, false, now);

    // Prepare ApprovalBindingV3 against live PolicyEpochStore.
    let review = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            approving_principal_id: Uuid::new_v4(),
            approving_device_id: "mac-local-touchid".into(),
            ttl_seconds: Some(300),
        },
        &dirs,
        now,
    )
    .unwrap();
    assert_eq!(review.binding.schema_version, 3);
    assert!(review.binding_sha256.starts_with("sha256:"));

    // Tampered destination fails exact-effect binding check!
    let dest_err = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("zurich-c3d4".into()),
            keep_alive: None,
            expected_revision: Some(snap.revision),
            approval_binding: Some(review.binding.clone()),
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap_err();
    assert_eq!(dest_err.code(), "approval_destination_mismatch");

    // Stale revision rejected!
    let rev_err = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            expected_revision: Some(snap.revision + 99),
            approval_binding: Some(review.binding.clone()),
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap_err();
    assert_eq!(rev_err.code(), "gnosis_vpn_stale_revision");

    // Valid connect succeeds and advances revision monotonically.
    let ok = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            expected_revision: Some(snap.revision),
            approval_binding: Some(review.binding.clone()),
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap();
    assert_eq!(ok.revision, snap.revision + 1);

    // Replaying the exact same approval binding MUST be rejected (single-use consumption).
    let replay_err = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            expected_revision: None,
            approval_binding: Some(review.binding.clone()),
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap_err();
    assert_eq!(replay_err.code(), "approval_binding_replayed_or_unknown");

    // Prepare fresh approval, then advance PolicyEpochStore -> old binding rejected with drift!
    let review2 = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            approving_principal_id: Uuid::new_v4(),
            approving_device_id: "mac-local-touchid".into(),
            ttl_seconds: Some(300),
        },
        &dirs,
        now,
    )
    .unwrap();
    let next_dims = PolicyDimensions {
        security_profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        tor_running: true,
        ..Default::default()
    };
    PolicyEpochStore::open(data.path())
        .observe(next_dims, now + Duration::seconds(1))
        .unwrap();
    let drift_err = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Connect,
            destination_id: Some("berlin-a1b2".into()),
            keep_alive: None,
            expected_revision: None,
            approval_binding: Some(review2.binding),
            source_proposal_id: None,
        },
        env,
        now + Duration::seconds(2),
    )
    .unwrap_err();
    assert_eq!(drift_err.code(), "policy_epoch_drift");

    // AnonCloud also blocks connect and requires teardown when a tunnel is active.
    let anon_posture = GnosisVpnPostureInput {
        profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        cloak_tor_running: true,
    };
    let anon_snap =
        inspect_gnosis_vpn_status_with_runner(data.path(), anon_posture, env, now).unwrap();
    assert!(!anon_snap.posture.connect_allowed);
    assert!(anon_snap.posture.requires_teardown);

    // Downgrading to Local only blocks connect AND flags requires_teardown, while disconnect works!
    let local_posture = GnosisVpnPostureInput {
        profile: SecurityProfile::LocalOnly,
        offline_session_enforced: false,
        cloak_tor_running: false,
    };
    let local_snap =
        inspect_gnosis_vpn_status_with_runner(data.path(), local_posture, env, now).unwrap();
    assert!(!local_snap.posture.connect_allowed);
    assert!(local_snap.posture.disconnect_allowed);
    assert!(local_snap.posture.requires_teardown);

    let td = teardown_gnosis_vpn_for_posture_with_runner(
        data.path(),
        "local_only_profile",
        &dirs,
        &sock,
        &runner,
        now,
    )
    .unwrap();
    assert!(td.disconnected);
    assert!(td.revision > ok.revision);
}

#[test]
fn mcp_tools_are_local_only_read_and_draft_only_and_collect_in_proposals() {
    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\n");
    let now = Utc::now();
    pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap();

    // Registry checks: registered, strictly local-only, never remote-safe.
    let desc = domain_mcp_registry()
        .iter()
        .find(|d| d.domain_id == "gnosis_vpn")
        .expect("gnosis_vpn registered in DOMAIN_REGISTRY");
    assert!(!desc.remote_safe);
    assert!(!desc.remote_propose_safe);
    assert!(!is_registered_remote_safe_tool("cloak_gnosis_vpn_status"));
    assert!(!is_registered_remote_safe_tool(
        "cloak_gnosis_vpn_propose_switch"
    ));
    assert!(
        all_domain_mcp_tool_definitions()
            .iter()
            .any(|t| t["name"] == "cloak_gnosis_vpn_propose_switch")
    );

    let sock = data.path().join("gnosisvpn.sock");
    let dirs = vec![fs::canonicalize(bin_dir.path()).unwrap()];
    let runner = FixtureCtlRunner::new()
        .with_response(
            "status",
            CtlExecOutput {
                exit_code: 0,
                stdout: ready_status_json(None, &[]),
                stderr: String::new(),
            },
        )
        .with_response(
            "balance",
            CtlExecOutput {
                exit_code: 0,
                stdout: funded_balance_json("0", "0"),
                stderr: String::new(),
            },
        );
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &dirs,
        socket_path: &sock,
        platform: "macos",
        runner: &runner,
    };

    // Remote MCP call MUST be blocked with 403.
    let remote_ctx = DomainMcpCallContext {
        caller_label: Some("Remote Agent".into()),
        is_remote: true,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
    };
    let (status, code, _) = dispatch_gnosis_vpn_mcp_tool_with_runner(
        data.path(),
        "cloak_gnosis_vpn_status",
        &json!({}),
        &remote_ctx,
        env,
    )
    .unwrap_err();
    assert_eq!(status, 403);
    assert_eq!(code, "remote_mcp_tool_forbidden");

    let local_ctx = DomainMcpCallContext {
        is_remote: false,
        private_terms: vec!["Project-Alpha-Secret".into()],
        ..remote_ctx
    };

    // Read destinations with readyOnly filter.
    let dests = dispatch_gnosis_vpn_mcp_tool_with_runner(
        data.path(),
        "cloak_gnosis_vpn_destinations",
        &json!({ "readyOnly": true }),
        &local_ctx,
        env,
    )
    .unwrap();
    assert_eq!(dests["returnedCount"], 1);
    assert_eq!(dests["destinations"][0]["id"], "berlin-a1b2");

    // Read funding (shows needs funding for zero balances).
    let funding = dispatch_gnosis_vpn_mcp_tool_with_runner(
        data.path(),
        "cloak_gnosis_vpn_funding",
        &json!({}),
        &local_ctx,
        env,
    )
    .unwrap();
    assert_eq!(funding["funding"]["readiness"], "needsFunding");
    assert_eq!(funding["funding"]["needsSafeFunding"], true);
    assert_eq!(funding["funding"]["needsNodeGas"], true);

    // Propose switch blocks sensitive private terms in rationale.
    let (_, leak_code, _) = dispatch_gnosis_vpn_mcp_tool_with_runner(
        data.path(),
        "cloak_gnosis_vpn_propose_switch",
        &json!({
            "action": "connect",
            "destinationId": "berlin-a1b2",
            "rationale": "Route Project-Alpha-Secret through Berlin"
        }),
        &local_ctx,
        env,
    )
    .unwrap_err();
    assert_eq!(leak_code, "disclosure_blocked");

    // Clean proposal fails when PolicyEpochStore is uninitialized (never writes policy_epoch = 0).
    let (_, no_epoch_code, _) = dispatch_gnosis_vpn_mcp_tool_with_runner(
        data.path(),
        "cloak_gnosis_vpn_propose_switch",
        &json!({
            "action": "connect",
            "destinationId": "berlin-a1b2",
            "rationale": "Switch before policy initialized."
        }),
        &local_ctx,
        env,
    )
    .unwrap_err();
    assert_eq!(no_epoch_code, "policy_epoch_missing");

    // Seed PolicyEpochStore; clean proposal now queues with non-zero policy_epoch.
    seed_policy(data.path(), SecurityProfile::PrivateCloud, false, now);
    let prop_res = dispatch_gnosis_vpn_mcp_tool_with_runner(
        data.path(),
        "cloak_gnosis_vpn_propose_switch",
        &json!({
            "action": "connect",
            "destinationId": "berlin-a1b2",
            "rationale": "Switch to low-latency Berlin HOPR exit for research session."
        }),
        &local_ctx,
        env,
    )
    .unwrap();
    let prop_id = prop_res["proposal"]["proposalId"]
        .as_str()
        .unwrap()
        .to_string();

    let inbox = collect_pending_proposals(data.path(), SecurityProfile::PrivateCloud, false, 0);
    assert!(
        inbox
            .items
            .iter()
            .any(|item| item.id == prop_id && item.domain_id == "gnosis_vpn")
    );

    let dismissed = update_gnosis_vpn_proposal_status(
        data.path(),
        &prop_id,
        GnosisVpnProposalStatus::Dismissed,
        now,
    )
    .unwrap();
    assert_eq!(dismissed.status, GnosisVpnProposalStatus::Dismissed);
}

#[test]
fn format_wei_18_handles_zero_tiny_and_large_balances_without_float_casts() {
    assert_eq!(format_wei_18("0", "xDai"), "0 xDai");
    assert_eq!(format_wei_18("500", "wxHOPR"), "<0.0001 wxHOPR");
    assert_eq!(format_wei_18("1000000000000000000", "wxHOPR"), "1 wxHOPR");
    assert_eq!(format_wei_18("12345000000000000000", "xDai"), "12.345 xDai");
}

#[cfg(unix)]
#[test]
fn p0_pin_restricts_install_dirs_basename_mode_and_dangling_symlink() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let canon_dir = fs::canonicalize(bin_dir.path()).unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\necho ok\n");
    let now = Utc::now();

    // Production `pin_verified_binary` MUST reject temp dir outside `standard_install_dirs()`.
    let out_err = pin_verified_binary(
        data.path(),
        GnosisVpnBinaryRole::Ctl,
        &ctl_path,
        &sha,
        None,
        now,
    )
    .unwrap_err();
    assert_eq!(out_err.code(), "gnosis_vpn_unsafe_binary");

    // Wrong basename inside allowed dir is rejected.
    let evil = canon_dir.join("gnosis_vpn-evil");
    fs::write(&evil, b"#!/bin/sh\necho evil\n").unwrap();
    fs::set_permissions(&evil, fs::Permissions::from_mode(0o755)).unwrap();
    let evil_sha = sha256_file_hex(&evil).unwrap();
    let name_err =
        pin_in_test_dir(data.path(), bin_dir.path(), &evil, &evil_sha, None, now).unwrap_err();
    assert_eq!(name_err.code(), "gnosis_vpn_unsafe_binary");

    // Group-writable binary (0o775) is rejected.
    fs::set_permissions(&ctl_path, fs::Permissions::from_mode(0o775)).unwrap();
    assert!(is_safe_binary_path(&ctl_path).is_err());
    fs::set_permissions(&ctl_path, fs::Permissions::from_mode(0o755)).unwrap();

    // Group-writable (0o775) and sticky world-writable (0o1777) parent dirs are rejected.
    let sub = canon_dir.join("sticky");
    fs::create_dir(&sub).unwrap();
    let (sub_ctl, _) = create_fake_ctl(&sub, b"#!/bin/sh\necho ok\n");
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o775)).unwrap();
    assert!(is_safe_binary_path(&sub_ctl).is_err());
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o1777)).unwrap();
    assert!(is_safe_binary_path(&sub_ctl).is_err());
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();

    // Dangling symlink at pin.path MUST return UnsafePath instead of falling back to search_dirs.
    let pin = pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap();
    let fallback_dir = TempDir::new().unwrap();
    let canon_fb = fs::canonicalize(fallback_dir.path()).unwrap();
    let _ = create_fake_ctl(&canon_fb, b"#!/bin/sh\necho ok\n");
    fs::remove_file(&ctl_path).unwrap();
    symlink(canon_dir.join("missing-target"), &ctl_path).unwrap();
    let inspected = inspect_single_binary(
        GnosisVpnBinaryRole::Ctl,
        Some(&pin),
        &[canon_dir.clone(), canon_fb.clone()],
    );
    assert_eq!(inspected.state, BinaryPinState::UnsafePath);

    // Pin pointing outside search_dirs MUST return UnsafePath (never fall back).
    let outside_only = inspect_single_binary(GnosisVpnBinaryRole::Ctl, Some(&pin), &[canon_fb]);
    assert_eq!(outside_only.state, BinaryPinState::UnsafePath);
}

#[test]
fn p1_prepare_is_read_only_rejects_nil_uuid_and_forged_binding() {
    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let canon_dir = fs::canonicalize(bin_dir.path()).unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\n");
    let now = Utc::now();
    pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap();
    let posture = GnosisVpnPostureInput {
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        cloak_tor_running: false,
    };

    // Uninitialized PolicyEpochStore -> prepare fails and does NOT create/mutate store.
    let missing = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: None,
            approving_principal_id: Uuid::new_v4(),
            approving_device_id: "dev-1".into(),
            ttl_seconds: Some(300),
        },
        std::slice::from_ref(&canon_dir),
        now,
    )
    .unwrap_err();
    assert_eq!(missing.code(), "policy_epoch_missing");
    assert!(
        PolicyEpochStore::open(data.path())
            .current(now)
            .unwrap()
            .is_none()
    );

    // Mismatched posture in PolicyEpochStore -> prepare rejects without overwriting it.
    let seeded = seed_policy(data.path(), SecurityProfile::LocalOnly, false, now);
    let drift = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: None,
            approving_principal_id: Uuid::new_v4(),
            approving_device_id: "dev-1".into(),
            ttl_seconds: Some(300),
        },
        std::slice::from_ref(&canon_dir),
        now,
    )
    .unwrap_err();
    assert_eq!(drift.code(), "posture_hash_drift");
    assert_eq!(
        PolicyEpochStore::open(data.path())
            .current(now)
            .unwrap()
            .unwrap()
            .policy_epoch,
        seeded.policy_epoch
    );

    // Uuid::nil() principal is rejected.
    seed_policy(data.path(), SecurityProfile::PrivateCloud, false, now);
    let nil_err = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: None,
            approving_principal_id: Uuid::nil(),
            approving_device_id: "dev-1".into(),
            ttl_seconds: Some(300),
        },
        std::slice::from_ref(&canon_dir),
        now,
    )
    .unwrap_err();
    assert_eq!(nil_err.code(), "invalid_approval_principal");

    // Forged (unpersisted) approval_id is rejected even if all JCS fields match.
    let review = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: None,
            approving_principal_id: Uuid::new_v4(),
            approving_device_id: "dev-1".into(),
            ttl_seconds: Some(300),
        },
        std::slice::from_ref(&canon_dir),
        now,
    )
    .unwrap();
    let mut forged = review.binding;
    forged.approval_id = Uuid::new_v4();
    let runner = FixtureCtlRunner::new();
    let sock = data.path().join("gnosisvpn.sock");
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &[canon_dir],
        socket_path: &sock,
        platform: "macos",
        runner: &runner,
    };
    let forge_err = execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: None,
            expected_revision: None,
            approval_binding: Some(forged),
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap_err();
    assert_eq!(forge_err.code(), "approval_binding_replayed_or_unknown");
}

#[test]
fn p1_destination_and_socket_reject_flag_injection() {
    assert_eq!(
        validate_destination_id("--help").unwrap_err().code(),
        "invalid_destination"
    );
    assert_eq!(
        validate_destination_id("-x").unwrap_err().code(),
        "invalid_destination"
    );
    assert!(validate_destination_id("berlin-a1b2").is_ok());
    assert!(validate_socket_path(Path::new("--help")).is_err());
    assert!(validate_socket_path(Path::new("relative.sock")).is_err());
    assert!(validate_socket_path(Path::new("")).is_err());
}

#[test]
fn p1_start_worker_marks_managed_and_failed_teardown_preserves_state() {
    let data = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let canon_dir = fs::canonicalize(bin_dir.path()).unwrap();
    let (ctl_path, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\n");
    let now = Utc::now();
    pin_in_test_dir(data.path(), bin_dir.path(), &ctl_path, &sha, None, now).unwrap();
    seed_policy(data.path(), SecurityProfile::PrivateCloud, false, now);
    let posture = GnosisVpnPostureInput {
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        cloak_tor_running: false,
    };

    let review = prepare_gnosis_vpn_approval(
        data.path(),
        posture,
        &GnosisVpnApprovalPrepareRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: Some("15m".into()),
            approving_principal_id: Uuid::new_v4(),
            approving_device_id: "dev-1".into(),
            ttl_seconds: Some(300),
        },
        std::slice::from_ref(&canon_dir),
        now,
    )
    .unwrap();
    let sock = data.path().join("gnosisvpn.sock");
    let fail_runner = RecordingRunner::new(
        FixtureCtlRunner::new()
            .with_response(
                "start-client 15m",
                CtlExecOutput {
                    exit_code: 0,
                    stdout: json!({"type": "start_client", "data": {"type": "started"}})
                        .to_string(),
                    stderr: String::new(),
                },
            )
            .with_response(
                "status",
                CtlExecOutput {
                    exit_code: 0,
                    stdout: ready_status_json(Some("berlin-a1b2"), &[]),
                    stderr: String::new(),
                },
            )
            .with_response(
                "disconnect",
                CtlExecOutput {
                    exit_code: 1,
                    stdout: String::new(),
                    stderr: "daemon refused disconnect".into(),
                },
            )
            .with_response(
                "stop-client",
                CtlExecOutput {
                    exit_code: 0,
                    stdout: json!({"type": "stop_client", "data": {"type": "stopped"}}).to_string(),
                    stderr: String::new(),
                },
            ),
    );
    let env = GnosisVpnRuntimeEnv {
        search_dirs: std::slice::from_ref(&canon_dir),
        socket_path: &sock,
        platform: "macos",
        runner: &fail_runner,
    };
    execute_gnosis_vpn_action_with_runner(
        data.path(),
        posture,
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::StartWorker,
            destination_id: None,
            keep_alive: Some("15m".into()),
            expected_revision: None,
            approval_binding: Some(review.binding),
            source_proposal_id: None,
        },
        env,
        now,
    )
    .unwrap();
    assert!(
        load_gnosis_vpn_journal_read_only(data.path())
            .unwrap()
            .cloak_managed_session
    );

    // Failed disconnect MUST return Err, keep cloak_managed_session = true, and log "failed".
    let td_err = teardown_gnosis_vpn_for_posture_with_runner(
        data.path(),
        "local_only",
        &[canon_dir],
        &sock,
        &fail_runner,
        now,
    )
    .unwrap_err();
    assert_eq!(td_err.code(), "gnosis_vpn_teardown_failed");
    let j = load_gnosis_vpn_journal_read_only(data.path()).unwrap();
    assert!(j.cloak_managed_session);
    assert_eq!(j.events[0].outcome, "failed");
    let calls = fail_runner.recorded();
    assert!(calls.iter().any(|c| c == &["disconnect"]));
    assert!(calls.iter().any(|c| c == &["stop-client"]));
}

#[cfg(unix)]
#[test]
fn p1_verified_runner_drains_large_stdout_without_deadlock() {
    let dir = TempDir::new().unwrap();
    let script = concat!(
        "#!/bin/sh\nexport PATH=/usr/bin:/bin\n",
        "dd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'x'\n"
    );
    let (ctl, _) = create_fake_ctl(dir.path(), script.as_bytes());
    let runner = VerifiedProcessCtlRunner;
    let out = runner.run_ctl(&ctl, None, &["status"]).unwrap();
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout.len(), 160 * 1024);
}

#[test]
fn p2_zero_balance_epoch_zero_stale_and_offline_skips_balance() {
    assert!(is_zero_balance("0"));
    assert!(is_zero_balance("000"));
    assert!(is_zero_balance("0.00"));
    assert!(is_zero_balance("0.0 wxHOPR"));
    assert!(!is_zero_balance("1"));
    assert!(!is_zero_balance("0.001 xDai"));

    // Proposal with legacy policy_epoch == 0 is marked Stale.
    let data = TempDir::new().unwrap();
    let now = Utc::now();
    fs::write(
        default_gnosis_vpn_journal_path(data.path()),
        json!({
            "schemaVersion": 1,
            "revision": 1,
            "proposals": [{
                "proposalId": "gvpn-zero",
                "action": "connect",
                "destinationId": "berlin-a1b2",
                "proposedBy": "agent",
                "rationale": "legacy",
                "status": "pendingOwnerApproval",
                "policyEpoch": 0,
                "postureHash": "sha256:0",
                "stepADigest": "sha256:0",
                "stepBDigest": "sha256:0",
                "createdAt": now.to_rfc3339(),
                "expiresAt": (now + Duration::minutes(10)).to_rfc3339()
            }]
        })
        .to_string(),
    )
    .unwrap();
    let pending = collect_gnosis_vpn_pending_proposals(data.path(), false, 1, now);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].status, PendingProposalStatus::Stale);

    // Offline/LocalOnly status read skips `balance` CLI call.
    let bin_dir = TempDir::new().unwrap();
    let canon_dir = fs::canonicalize(bin_dir.path()).unwrap();
    let (ctl, sha) = create_fake_ctl(bin_dir.path(), b"#!/bin/sh\n");
    pin_in_test_dir(data.path(), bin_dir.path(), &ctl, &sha, None, now).unwrap();
    let rec = RecordingRunner::new(FixtureCtlRunner::new().with_response(
        "status",
        CtlExecOutput {
            exit_code: 0,
            stdout: ready_status_json(None, &[]),
            stderr: String::new(),
        },
    ));
    let sock = data.path().join("gnosisvpn.sock");
    let env = GnosisVpnRuntimeEnv {
        search_dirs: &[canon_dir],
        socket_path: &sock,
        platform: "macos",
        runner: &rec,
    };
    let _ = inspect_gnosis_vpn_status_with_runner(
        data.path(),
        GnosisVpnPostureInput {
            profile: SecurityProfile::LocalOnly,
            offline_session_enforced: true,
            cloak_tor_running: false,
        },
        env,
        now,
    )
    .unwrap();
    assert!(!rec.recorded().iter().any(|c| c == &["balance"]));

    // Unknown source_proposal_id is rejected before running disconnect.
    let prop_err = execute_gnosis_vpn_action_with_runner(
        data.path(),
        GnosisVpnPostureInput {
            profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            cloak_tor_running: false,
        },
        GnosisVpnActionRequest {
            action: GnosisVpnActionKind::Disconnect,
            destination_id: None,
            keep_alive: None,
            expected_revision: None,
            approval_binding: None,
            source_proposal_id: Some("gvpn-does-not-exist".into()),
        },
        env,
        now,
    )
    .unwrap_err();
    assert_eq!(prop_err.code(), "gnosis_vpn_proposal_not_found");
}
