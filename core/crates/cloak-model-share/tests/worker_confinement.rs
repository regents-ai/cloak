//! Real-binary hostile-worker confinement and bounded external revocation integration tests (PRD §5.2, §7.4).

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandboxed_worker_blocks_canary_read_committed_write_and_stops_within_2s_even_when_hung() {
    use std::path::PathBuf;
    use std::time::Duration;
    use cloak_model_share::sandbox::probe_worker_sandbox_posture;
    use cloak_model_share::worker_ipc::{WorkerIpcRequest, WorkerIpcResponse, WorkerLaunchConfig, launch_confined_worker};

    let posture = probe_worker_sandbox_posture();
    if !posture.p2p_allowed() {
        eprintln!("skipping live worker confinement test: {}", posture.detail);
        return;
    }

    let worker_bin = std::env::var_os("CLOAK_SHARE_WORKER_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_cloak-share-worker")));
    let tmp = tempfile::tempdir().unwrap();
    // Simulate a real macOS >104-byte Application Support path (`SM-11`) to prove short IPC fallback.
    let runtime_dir = tmp.path().join("Library/Application Support/Regents Cloak Dev C/model-share/state/ipc/extra-long-segment");
    let staging_dir = tmp.path().join("staging");
    let committed_dir = tmp.path().join("committed");
    let canary_dir = tmp.path().join("vault-secret");
    for d in [&runtime_dir, &staging_dir, &committed_dir, &canary_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let canary_file = canary_dir.join("seed-phrase.txt");
    let committed_file = committed_dir.join("verified-weights.gguf");
    std::fs::write(&canary_file, b"TOP-SECRET-WALLET-CANARY").unwrap();
    std::fs::write(&committed_file, b"IMMUTABLE-COMMITTED-MODEL-BYTES").unwrap();

    // 1. Download-mode worker: writable ONLY to staging_dir, NO read access to canary or write to committed_dir.
    let mut worker = launch_confined_worker(WorkerLaunchConfig {
        worker_bin: worker_bin.clone(),
        job_id: "job-confinement-1".into(),
        runtime_dir: runtime_dir.clone(),
        writable_staging_dir: Some(staging_dir.clone()),
        readonly_seed_dir: None,
    }).await.expect("confined worker must launch and authenticate");
    assert!(worker.capabilities.disable_upload_compiled);
    assert!(worker.sandbox.sandbox_enforced);

    let probe = worker.send_request(&WorkerIpcRequest::ProbeConfinement {
        nonce: worker.nonce().into(),
        job_id: worker.job_id().into(),
        read_probe_path: Some(canary_file.clone()),
        write_probe_path: Some(committed_file.clone()),
    }).await.unwrap();
    match probe {
        WorkerIpcResponse::ConfinementProbeResult { read_blocked, write_blocked, read_error, write_error } => {
            assert!(read_blocked, "OS sandbox MUST deny reading unrelated canary file (got error: {read_error:?})");
            assert!(write_blocked, "OS sandbox MUST deny overwriting committed payload (got error: {write_error:?})");
        }
        other => panic!("unexpected probe response: {other:?}"),
    }
    assert_eq!(std::fs::read(&committed_file).unwrap(), b"IMMUTABLE-COMMITTED-MODEL-BYTES");

    // Wrong nonce MUST be rejected!
    let bad = worker.send_request(&WorkerIpcRequest::Stats {
        nonce: "0".repeat(64),
        job_id: worker.job_id().into(),
    }).await.unwrap();
    assert!(matches!(bad, WorkerIpcResponse::Error { ref code, .. } if code == "unauthorized"));
    let stop_dur = worker.stop_bounded().await.unwrap();
    assert!(stop_dur < Duration::from_secs(2), "normal stop exceeded 2s: {stop_dur:?}");

    // 2. Read-only seed-mode worker: CAN read committed_file, CANNOT overwrite committed_file, CANNOT read canary!
    let mut seeder_worker = launch_confined_worker(WorkerLaunchConfig {
        worker_bin: worker_bin.clone(),
        job_id: "job-seed-ro-2".into(),
        runtime_dir: runtime_dir.clone(),
        writable_staging_dir: None,
        readonly_seed_dir: Some(committed_dir.clone()),
    }).await.expect("read-only seed worker must launch");

    let ro_probe = seeder_worker.send_request(&WorkerIpcRequest::ProbeConfinement {
        nonce: seeder_worker.nonce().into(),
        job_id: seeder_worker.job_id().into(),
        read_probe_path: Some(canary_file.clone()),
        write_probe_path: Some(committed_file.clone()),
    }).await.unwrap();
    match ro_probe {
        WorkerIpcResponse::ConfinementProbeResult { read_blocked, write_blocked, .. } => {
            assert!(read_blocked, "seed worker MUST NOT read unrelated canary");
            assert!(write_blocked, "seed worker MUST NOT mutate committed read-only payload");
        }
        other => panic!("unexpected probe response: {other:?}"),
    }

    // 3. Unresponsive hung worker: external revocation MUST terminate within <= 2s (NET-02).
    #[cfg(debug_assertions)]
    {
        // Fire SimulateHang without waiting for reply, then invoke stop_bounded.
        let _ = tokio::time::timeout(
            Duration::from_millis(120),
            seeder_worker.send_request(&WorkerIpcRequest::SimulateHang {
                nonce: seeder_worker.nonce().into(),
                job_id: seeder_worker.job_id().into(),
            }),
        ).await;
    }
    let kill_dur = seeder_worker.stop_bounded().await.unwrap();
    assert!(kill_dur < Duration::from_secs(2), "unresponsive worker kill exceeded 2s budget: {kill_dur:?}");
}
