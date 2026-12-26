use std::sync::Arc;

#[cfg(unix)]
use cloak_core::secrets_broker::ApproverFn;
use cloak_core::secrets_broker::{SecretsBroker, SecretsBrokerPolicy, default_op_read};
use serde_json::json;

#[test]
fn default_op_read_missing_binary_explains_install_and_desktop_integration() {
    let err = default_op_read("/nonexistent/cloak-test/op-missing", "op://Agents/demo/token")
        .expect_err("missing op binary must fail");
    assert!(
        err.contains("1Password CLI not found"),
        "expected missing CLI hint, got: {err}"
    );
    assert!(
        err.contains("Desktop app integration"),
        "expected Desktop app integration recovery guidance, got: {err}"
    );
}

#[cfg(unix)]
#[test]
fn default_op_read_classifies_locked_1password_vs_generic_errors() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::Builder::new()
        .prefix("sbop")
        .tempdir_in("/tmp")
        .expect("short tempdir in /tmp");

    let write_fake_op = |name: &str, stderr_line: &str| {
        let p = tmp.path().join(name);
        let script = format!("#!/bin/sh\ncat <<'CLOAK_ERR' >&2\n{stderr_line}\nCLOAK_ERR\nexit 1\n");
        std::fs::write(&p, script).expect("write fake op script");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake op");
        p
    };

    let run_op_retry_etxtbsy = |path: &std::path::Path, secret_ref: &str| -> String {
        for _ in 0..10 {
            let err = default_op_read(path.to_str().unwrap(), secret_ref)
                .expect_err("fake op script must fail");
            if !err.contains("Text file busy") && !err.contains("os error 26") {
                return err;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        default_op_read(path.to_str().unwrap(), secret_ref).expect_err("fake op script must fail")
    };

    let locked_bin = write_fake_op(
        "op-locked",
        "[ERROR] 2026/12/14 account is locked or not signed in",
    );
    let locked_err = run_op_retry_etxtbsy(&locked_bin, "op://Agents/demo/token");
    assert!(
        locked_err.contains("1Password is locked or CLI integration is off"),
        "expected actionable unlock guidance, got: {locked_err}"
    );
    assert!(
        locked_err.contains("account is locked"),
        "expected original stderr tail preserved, got: {locked_err}"
    );

    let missing_item_bin = write_fake_op(
        "op-item",
        "[ERROR] \"demo\" isn't an item in the \"Agents\" vault",
    );
    let item_err = run_op_retry_etxtbsy(&missing_item_bin, "op://Agents/demo/token");
    assert!(
        !item_err.contains("1Password is locked"),
        "item lookup error should not be misclassified as locked: {item_err}"
    );
    assert!(
        item_err.contains("isn't an item"),
        "expected original stderr tail preserved, got: {item_err}"
    );
}

#[cfg(unix)]
#[test]
fn unix_start_tightens_loose_dir_cleans_stale_and_orphan_sockets_and_refuses_active_socket() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    let tmp = tempfile::Builder::new()
        .prefix("sbr")
        .tempdir_in("/tmp")
        .expect("short tempdir in /tmp for macOS SUN_LEN");
    let approver: ApproverFn = Arc::new(|_, _| (false, "denied".into()));
    let broker = Arc::new(SecretsBroker::new(tmp.path(), approver.clone(), None));

    // Seed loose 0755 directory, stale dead Unix socket, and orphaned .sock.tmp.* files.
    std::fs::create_dir_all(&broker.base_dir).expect("create broker dir");
    std::fs::set_permissions(&broker.base_dir, std::fs::Permissions::from_mode(0o755))
        .expect("set loose dir permissions");
    {
        let _dead = UnixListener::bind(broker.secrets_socket_path()).expect("bind dead socket");
        // Dropped immediately without unlink -> simulates crashed process leaving stale socket.
    }
    let orphan_secrets = broker.base_dir.join("secrets.sock.tmp.999999");
    let orphan_agent = broker.base_dir.join("agent.sock.tmp.888888");
    std::fs::write(&orphan_secrets, b"").expect("seed orphan secrets tmp");
    std::fs::write(&orphan_agent, b"").expect("seed orphan agent tmp");

    broker
        .start("devbox")
        .expect("broker start should tighten dir, sweep orphans, and replace stale socket");

    let dir_mode = std::fs::metadata(&broker.base_dir)
        .expect("dir metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700, "broker dir must be tightened to 0700");
    assert!(!orphan_secrets.exists(), "orphan secrets tmp must be swept");
    assert!(!orphan_agent.exists(), "orphan agent tmp must be swept");

    for sock in [broker.secrets_socket_path(), broker.agent_socket_path()] {
        let mode = std::fs::metadata(&sock)
            .expect("sock metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "bound socket {:?} must be 0600", sock);
    }

    // A second broker pointing at the same live sockets must fail with "socket already active".
    let second = Arc::new(SecretsBroker::new(tmp.path(), approver, None));
    let err = second
        .start("devbox")
        .expect_err("second broker must not clobber live socket");
    assert!(
        err.contains("socket already active"),
        "expected AddrInUse refusal, got: {err}"
    );

    broker.stop();
}

#[test]
fn secrets_request_records_denial_detail_and_never_leaks_secret_to_audit_log() {
    #[cfg(unix)]
    let tmp = tempfile::Builder::new()
        .prefix("sba")
        .tempdir_in("/tmp")
        .expect("short tempdir in /tmp");
    #[cfg(not(unix))]
    let tmp = tempfile::Builder::new()
        .prefix("sba")
        .tempdir()
        .expect("tempdir");

    let secret = "cloak-super-secret-value-xyz";
    let deny_broker = SecretsBroker::new(
        tmp.path(),
        Arc::new(|_, _| (false, "biometry locked; unlock this Mac to retry".into())),
        None,
    );
    deny_broker
        .save_policy(&SecretsBrokerPolicy::starter("devbox"))
        .expect("save starter policy");

    let denied = deny_broker.process_secrets_request(
        &json!({ "action": "read", "refs": ["op://Agents/prod/token"] }),
        &|| false,
    );
    assert_eq!(denied["ok"], json!(false));
    assert!(
        denied["error"]
            .as_str()
            .unwrap_or("")
            .contains("biometry locked")
    );

    let approve_broker = SecretsBroker::new(
        tmp.path(),
        Arc::new(|_, _| (true, "approved".into())),
        None,
    )
    .with_op_read(Arc::new(move |_, _| Ok(secret.into())));

    let ok = approve_broker.process_secrets_request(
        &json!({ "action": "read", "refs": ["op://Agents/prod/token"] }),
        &|| false,
    );
    assert_eq!(ok["ok"], json!(true));
    assert_eq!(ok["values"]["op://Agents/prod/token"], json!(secret));

    let audit_raw = std::fs::read_to_string(approve_broker.audit_path()).expect("read audit log");
    assert!(
        !audit_raw.contains(secret),
        "audit.log must never contain secret values"
    );
    let entries = approve_broker.recent_audit_entries(10);
    assert!(entries.iter().any(|e| {
        e.decision == "denied"
            && e.detail
                .as_deref()
                .is_some_and(|d| d.contains("biometry locked"))
    }));
    assert!(entries.iter().any(|e| e.decision == "approved"));
}
