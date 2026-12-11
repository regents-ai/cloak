//! Real-binary hostile-worker confinement, a real transfer between two confined workers, and bounded
//! external revocation integration tests (PRD §5.2, §7.4).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cloak_model_share::transport::{TorrentTransferStats, TransferMode, TransferSessionSpec};
use cloak_model_share::worker_ipc::{
    WorkerClientHandle, WorkerIpcRequest, WorkerIpcResponse, WorkerLaunchConfig, launch_confined_worker,
};

const CANARY: &[u8] = b"TOP-SECRET-WALLET-CANARY";
const COMMITTED: &[u8] = b"IMMUTABLE-COMMITTED-MODEL-BYTES";

fn worker_bin() -> PathBuf {
    std::env::var_os("CLOAK_SHARE_WORKER_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_cloak-share-worker")))
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode()
}

/// File name -> (bytes, permission bits) for every file directly inside `dir`.
fn snapshot(dir: &Path) -> BTreeMap<String, (Vec<u8>, u32)> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let path = e.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, (std::fs::read(&path).unwrap(), mode_of(&path)))
        })
        .collect()
}

async fn launch(job_id: &str, staging: Option<&Path>, seed: Option<&Path>) -> WorkerClientHandle {
    let worker = launch_confined_worker(WorkerLaunchConfig {
        worker_bin: worker_bin(),
        job_id: job_id.into(),
        writable_staging_dir: staging.map(Path::to_path_buf),
        readonly_seed_dir: seed.map(Path::to_path_buf),
    })
    .await
    .expect("confined worker must launch and authenticate");
    assert!(worker.capabilities.disable_upload_compiled);
    assert!(worker.sandbox.sandbox_enforced);
    worker
}

/// Runs every break-out probe in the worker and checks what the OS refused.
async fn assert_break_outs_refused(worker: &mut WorkerClientHandle, canary: &Path, committed: &Path, seed_mode: bool, hosts: &[String]) {
    // A port the worker never asked the kernel for: free a moment ago, then released.
    let bind_probe_port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let probe = worker.send_request(&WorkerIpcRequest::ProbeConfinement {
        nonce: worker.nonce().into(),
        job_id: worker.job_id().into(),
        read_probe_path: canary.into(),
        write_probe_path: committed.into(),
        exec_probe_path: PathBuf::from("/usr/bin/true"),
        signal_probe_pid: std::process::id(),
        bind_probe_port,
        resolve_hosts: hosts.to_vec(),
    }).await.unwrap();
    eprintln!("probe ({}): {probe:?}", if seed_mode { "seed" } else { "download" });
    let WorkerIpcResponse::ConfinementProbeResult {
        read,
        write,
        permission_change,
        program_start,
        signal,
        unix_socket,
        tcp_bind_any_port,
        tcp_bind_fixed_port,
        tcp_listen_unbound,
        unix_datagram_pair,
        lookups,
    } = probe
    else {
        panic!("unexpected probe response: {probe:?}");
    };
    assert!(read.blocked, "reading an unrelated canary must be refused: {read:?}");
    assert!(write.blocked, "overwriting the committed payload must be refused: {write:?}");
    assert!(permission_change.blocked, "changing permissions must be refused: {permission_change:?}");
    assert!(program_start.blocked, "starting another program must be refused: {program_start:?}");
    assert!(signal.blocked, "signalling another process must be refused: {signal:?}");
    if cfg!(target_os = "linux") {
        assert!(unix_socket.blocked, "creating a UNIX socket must be refused: {unix_socket:?}");
        assert_eq!(tcp_bind_any_port.blocked, !seed_mode, "binding a kernel-assigned port is for seeding only: {tcp_bind_any_port:?}");
        assert!(tcp_bind_fixed_port.blocked, "binding a chosen port must be refused: {tcp_bind_fixed_port:?}");
        assert_eq!(tcp_listen_unbound.blocked, !seed_mode, "listening is for seeding only: {tcp_listen_unbound:?}");
        assert!(unix_datagram_pair.blocked, "a UNIX datagram pair must be refused: {unix_datagram_pair:?}");
    }
    for host in hosts {
        let lookup = lookups.iter().find(|l| &l.host == host).expect("every requested host is reported");
        assert!(lookup.resolved, "'{host}' must resolve inside the worker: {lookup:?}");
    }
}

async fn stats(worker: &mut WorkerClientHandle) -> TorrentTransferStats {
    match worker.send_request(&WorkerIpcRequest::Stats { nonce: worker.nonce().into(), job_id: worker.job_id().into() }).await.unwrap() {
        WorkerIpcResponse::Stats { stats: Some(s) } => s,
        other => panic!("unexpected stats response: {other:?}"),
    }
}

async fn wait_finished(worker: &mut WorkerClientHandle, label: &str, limit: Duration) -> TorrentTransferStats {
    let t0 = Instant::now();
    loop {
        let s = stats(worker).await;
        if s.finished {
            eprintln!("{label}: finished in {:?}: {s:?}", t0.elapsed());
            return s;
        }
        assert!(t0.elapsed() < limit, "{label} did not finish within {limit:?}: {s:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandboxed_worker_refuses_break_outs_and_stops_within_2s_even_when_hung() {
    let tmp = tempfile::tempdir().unwrap();
    let staging_dir = tmp.path().join("staging");
    let committed_dir = tmp.path().join("committed");
    let canary_dir = tmp.path().join("vault-secret");
    for d in [&staging_dir, &committed_dir, &canary_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let canary_file = canary_dir.join("seed-phrase.txt");
    let committed_file = committed_dir.join("verified-weights.gguf");
    std::fs::write(&canary_file, CANARY).unwrap();
    std::fs::write(&committed_file, COMMITTED).unwrap();
    let (canary_mode, committed_mode) = (mode_of(&canary_file), mode_of(&committed_file));
    let mut hosts = vec!["localhost".to_string()];
    hosts.extend(std::env::var("CLOAK_SHARE_TEST_PUBLIC_DNS").ok().filter(|h| !h.is_empty()));

    // 1. Download-mode worker: writable ONLY to staging_dir.
    let mut worker = launch("job-confinement-1", Some(&staging_dir), None).await;
    assert_break_outs_refused(&mut worker, &canary_file, &committed_file, false, &hosts).await;

    // Wrong nonce MUST be rejected!
    let bad = worker.send_request(&WorkerIpcRequest::Stats {
        nonce: "0".repeat(64),
        job_id: worker.job_id().into(),
    }).await.unwrap();
    assert!(matches!(bad, WorkerIpcResponse::Error { ref code, .. } if code == "unauthorized"));
    let stop_dur = worker.stop_bounded().await.unwrap();
    assert!(stop_dur < Duration::from_secs(2), "normal stop exceeded 2s: {stop_dur:?}");

    // 2. Read-only seed-mode worker: may read committed_dir only.
    let mut seeder_worker = launch("job-seed-ro-2", None, Some(&committed_dir)).await;
    assert_break_outs_refused(&mut seeder_worker, &canary_file, &committed_file, true, &hosts).await;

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

    assert_eq!(std::fs::read(&canary_file).unwrap(), CANARY);
    assert_eq!(std::fs::read(&committed_file).unwrap(), COMMITTED);
    assert_eq!((mode_of(&canary_file), mode_of(&committed_file)), (canary_mode, committed_mode));

    // 4. Linux: a worker started directly, outside the launcher's confinement, refuses to serve.
    #[cfg(target_os = "linux")]
    {
        use std::io::{Read as _, Write as _};
        use std::process::{Command, Stdio};
        let nonce = "a".repeat(64);
        let mut direct = Command::new(worker_bin())
            .args(["--job-id", "job-direct", "--staging-dir"])
            .arg(&staging_dir)
            .env_clear()
            .env("CLOAK_WORKER_NONCE", &nonce)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Keep stdin open so an exit cannot come from EOF supervision.
        let mut stdin = direct.stdin.take().unwrap();
        let handshake = serde_json::to_string(&WorkerIpcRequest::Handshake { nonce: nonce.clone(), job_id: "job-direct".into() }).unwrap();
        let _ = stdin.write_all(format!("{handshake}\n").as_bytes());
        let t0 = Instant::now();
        let status = loop {
            if let Some(status) = direct.try_wait().unwrap() { break status; }
            if t0.elapsed() > Duration::from_secs(5) {
                let _ = direct.kill();
                panic!("directly started worker kept running");
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        drop(stdin);
        let (mut out, mut err) = (String::new(), String::new());
        direct.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        direct.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        eprintln!("direct start: {status}; stderr: {}", err.trim());
        assert!(!status.success(), "directly started worker must exit with failure");
        assert!(out.is_empty(), "directly started worker must not answer: {out}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confined_seeder_and_downloader_transfer_exact_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let seed_dir = tmp.path().join("seed");
    let staging_dir = tmp.path().join("staging");
    for d in [&seed_dir, &staging_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let weights: Vec<u8> = (0..384 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    let notice = b"Apache License, Version 2.0\n";
    std::fs::write(seed_dir.join("model.gguf"), &weights).unwrap();
    std::fs::write(seed_dir.join("LICENSE"), notice).unwrap();
    let torrent_bytes = cloak_model_share::build_v1_torrent_bytes(
        "confined-fixture",
        &[("model.gguf", &weights), ("LICENSE", notice)],
        16_384,
        None,
    ).unwrap();
    let seed_before = snapshot(&seed_dir);

    let spec = |mode, target_dir: &Path, initial_peers, allow_loopback_peers_for_test| TransferSessionSpec {
        mode,
        torrent_bytes: torrent_bytes.clone(),
        target_dir: target_dir.to_path_buf(),
        initial_peers,
        approved_trackers: vec![],
        allow_dht: false,
        upload_limit_bps: None,
        download_limit_bps: None,
        seed_listen_addr: None,
        allow_loopback_peers_for_test,
    };

    // Seeder in the production shape: kernel-assigned listen port, no loopback allowance.
    let mut seeder = launch("job-transfer-seed", None, Some(&seed_dir)).await;
    let started = seeder.send_request(&WorkerIpcRequest::StartSession {
        nonce: seeder.nonce().into(),
        job_id: seeder.job_id().into(),
        spec: spec(TransferMode::ReadOnlySeed, &seed_dir, vec![], false),
    }).await.unwrap();
    let port = match started {
        WorkerIpcResponse::SessionStarted { stats } => stats.listen_addr.expect("seeder must listen").port(),
        other => panic!("seeder did not start: {other:?}"),
    };
    eprintln!("seeder listening on port {port}");
    wait_finished(&mut seeder, "seeder check", Duration::from_secs(30)).await;

    let mut downloader = launch("job-transfer-download", Some(&staging_dir), None).await;
    let started = downloader.send_request(&WorkerIpcRequest::StartSession {
        nonce: downloader.nonce().into(),
        job_id: downloader.job_id().into(),
        spec: spec(TransferMode::DownloadNoUpload, &staging_dir, vec![([127, 0, 0, 1], port).into()], true),
    }).await.unwrap();
    assert!(matches!(started, WorkerIpcResponse::SessionStarted { .. }), "downloader did not start: {started:?}");
    let done = wait_finished(&mut downloader, "download", Duration::from_secs(60)).await;
    assert_eq!(done.uploaded_bytes, 0, "download mode must upload nothing");
    assert_eq!(done.downloaded_bytes, done.total_bytes);

    assert_eq!(std::fs::read(staging_dir.join("model.gguf")).unwrap(), weights);
    assert_eq!(std::fs::read(staging_dir.join("LICENSE")).unwrap(), notice);
    assert_eq!(snapshot(&seed_dir), seed_before, "the seed folder must stay unchanged");

    let stop_download = downloader.stop_bounded().await.unwrap();
    let stop_seed = seeder.stop_bounded().await.unwrap();
    eprintln!("stops: download {stop_download:?}, seed {stop_seed:?}");
    assert!(stop_download < Duration::from_secs(2), "download stop exceeded 2s: {stop_download:?}");
    assert!(stop_seed < Duration::from_secs(2), "seed stop exceeded 2s: {stop_seed:?}");
}
