use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use cloak_core::{
    SecurityProfile,
    secrets_broker::{ApproverFn, SecretsBroker},
};

#[test]
fn security_profile_blocks_cloud_integrations_under_anon_and_local() {
    assert!(!SecurityProfile::LocalOnly.allows_cloud_integrations());
    assert!(!SecurityProfile::AnonCloud.allows_cloud_integrations());
    assert!(SecurityProfile::AnonCloud.allows_any_cloud());
    assert!(SecurityProfile::PrivateCloud.allows_cloud_integrations());
}

#[test]
fn secrets_broker_add_replace_remove_known_host_is_owner_only() {
    #[cfg(unix)]
    let tmp = tempfile::Builder::new()
        .prefix("sb")
        .tempdir_in("/tmp")
        .expect("short tempdir in /tmp for macOS SUN_LEN");
    #[cfg(not(unix))]
    let tmp = tempfile::Builder::new()
        .prefix("sb")
        .tempdir()
        .expect("tempdir for secrets broker test");
    let approver: ApproverFn = Arc::new(|_, _| (false, "denied".into()));
    let broker = SecretsBroker::new(tmp.path(), approver, None);

    let key_a = B64.encode(b"ssh-ed25519-key-material-alpha-001");
    let key_b = B64.encode(b"ssh-ed25519-key-material-bravo-002");

    broker
        .add_known_host_line("devbox", &format!("devbox ssh-ed25519 {key_a}"), false)
        .expect("add initial known host");
    let first = broker.list_known_hosts();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].alias, "devbox");
    let fp_a = first[0].fingerprint.clone();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(broker.known_hosts_path())
            .expect("known_hosts metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    broker
        .add_known_host_line("devbox", &format!("devbox ssh-ed25519 {key_b}"), true)
        .expect("replace known host");
    let replaced = broker.list_known_hosts();
    assert_eq!(replaced.len(), 1);
    assert_ne!(replaced[0].fingerprint, fp_a);

    broker
        .remove_known_host("devbox")
        .expect("remove known host");
    assert!(broker.list_known_hosts().is_empty());
}

#[cfg(unix)]
#[test]
fn unix_socket_bind_sets_owner_only_permissions_without_temp_leftovers() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::Builder::new()
        .prefix("sb")
        .tempdir_in("/tmp")
        .expect("short tempdir in /tmp for macOS SUN_LEN");
    let approver: ApproverFn = Arc::new(|_, _| (false, "denied".into()));
    let broker = Arc::new(SecretsBroker::new(tmp.path(), approver, None));
    broker.start("devbox").expect("start broker");

    for sock in [broker.secrets_socket_path(), broker.agent_socket_path()] {
        let mode = std::fs::metadata(&sock)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "socket {:?} must be 0600", sock);
    }

    let leftovers: Vec<_> = std::fs::read_dir(&broker.base_dir)
        .expect("read broker dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".sock.tmp."))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp sockets: {leftovers:?}");

    broker.stop();
}

#[test]
fn in_flight_approval_rejected_when_broker_stops_or_revokes() {
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;

    use cloak_core::secrets_broker::{OpReadFn, SecretsBrokerPolicy};
    use serde_json::json;

    let tmp = tempfile::Builder::new()
        .prefix("sb-race")
        .tempdir()
        .expect("tempdir for in-flight revocation test");

    for trigger_stop in [true, false] {
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let g_app = Arc::clone(&gate);
        let approver: ApproverFn = Arc::new(move |_, _| {
            let (lock, cv) = &*g_app;
            let mut st = lock.lock().unwrap();
            st.0 = true;
            cv.notify_all();
            let (st_done, _) = cv
                .wait_timeout_while(st, Duration::from_secs(5), |s| !s.1)
                .unwrap();
            assert!(st_done.1, "test gate timed out");
            (true, "approved".into())
        });
        let op_calls = Arc::new(AtomicUsize::new(0));
        let op_c = Arc::clone(&op_calls);
        let op_read: OpReadFn = Arc::new(move |_, _| {
            op_c.fetch_add(1, Ordering::SeqCst);
            Ok("SECRET-VALUE".into())
        });
        let broker = Arc::new(SecretsBroker::new(tmp.path(), approver, None).with_op_read(op_read));
        let mut policy = SecretsBrokerPolicy::starter("devbox");
        policy.approval_cache_seconds = 300.0;
        broker.save_policy(&policy).expect("save policy");

        let b_req = Arc::clone(&broker);
        let handle = std::thread::spawn(move || {
            b_req.process_secrets_request(
                &json!({"action": "read", "refs": ["op://Agents/App/token"], "why": "deploy"}),
                &|| false,
            )
        });

        {
            let (lock, cv) = &*gate;
            let st = lock.lock().unwrap();
            let (mut st, _) = cv
                .wait_timeout_while(st, Duration::from_secs(5), |s| !s.0)
                .unwrap();
            assert!(st.0, "approver did not start");
            if trigger_stop {
                broker.stop();
            } else {
                broker.revoke_all_approvals();
            }
            st.1 = true;
            cv.notify_all();
        }

        let resp = handle.join().expect("request thread joined");
        assert_eq!(resp["ok"], false, "in-flight approval must fail closed");
        let err = resp["error"].as_str().unwrap_or("");
        assert!(
            err.contains(if trigger_stop {
                "broker stopped"
            } else {
                "approvals revoked"
            }),
            "unexpected error: {err}"
        );
        assert_eq!(op_calls.load(Ordering::SeqCst), 0, "op_read must never run");
        assert!(broker.active_timed_approvals().is_empty());
    }
}

#[cfg(unix)]
#[test]
fn unix_stop_disconnects_open_agent_stream_and_allows_rapid_restart() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let tmp = tempfile::Builder::new()
        .prefix("sb-stop")
        .tempdir_in("/tmp")
        .expect("short tempdir in /tmp for macOS SUN_LEN");
    let approver: ApproverFn = Arc::new(|_, _| (false, "denied".into()));
    let broker = Arc::new(SecretsBroker::new(tmp.path(), approver, None));
    broker.start("devbox").expect("start broker");

    let mut client =
        UnixStream::connect(broker.agent_socket_path()).expect("connect persistent agent stream");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set read timeout");

    broker.stop();
    let mut byte = [0u8; 1];
    match client.read(&mut byte) {
        Ok(0) => {}
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ) => {}
        other => panic!(
            "stopped broker should close idle agent stream promptly (EOF or reset), got: {other:?}"
        ),
    }

    // Rapid restart immediately after stop must bind fresh sockets cleanly without old loop interference.
    broker.start("devbox").expect("rapid restart broker");
    assert!(broker.is_running());
    assert!(broker.secrets_socket_path().exists());
    assert!(broker.agent_socket_path().exists());
    broker.stop();
    assert!(!broker.secrets_socket_path().exists());
    assert!(!broker.agent_socket_path().exists());
}
