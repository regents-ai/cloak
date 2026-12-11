//! Dedicated confined transfer helper binary (`cloak-share-worker`, PRD §2.4 & §5.1–§5.2).
//!
//! Responsibilities:
//! - Runs ONLY inside OS confinement (macOS Seatbelt SBPL / Linux Landlock + PDEATHSIG).
//! - Authenticates coordinator IPC via owner UID peer credentials + 256-bit launch nonce + job ID.
//! - Holds ZERO signing keys, vaults, chats, catalog state, or receipt authority.
//! - Monitors parent stdin pipe for EOF so parent crash/exit terminates the worker promptly.

use std::io::Read as _;
use std::process::ExitCode;

use clap_free_args::Args;
use cloak_model_share::sandbox::probe_worker_sandbox_posture;
use cloak_model_share::transport::{RqbitTransport, TorrentSessionHandle, TransferMode};
use cloak_model_share::worker_ipc::{WorkerIpcRequest, WorkerIpcResponse};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

mod clap_free_args {
    use std::path::PathBuf;
    pub struct Args {
        pub ipc_socket: PathBuf,
        pub job_id: String,
        pub staging_dir: Option<PathBuf>,
        pub seed_dir: Option<PathBuf>,
    }
    impl Args {
        pub fn parse() -> Result<Self, String> {
            let mut it = std::env::args().skip(1);
            let (mut ipc_socket, mut job_id, mut staging_dir, mut seed_dir) = (None, None, None, None);
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--ipc-socket" => ipc_socket = it.next().map(PathBuf::from),
                    "--job-id" => job_id = it.next(),
                    "--staging-dir" => staging_dir = it.next().map(PathBuf::from),
                    "--seed-dir" => seed_dir = it.next().map(PathBuf::from),
                    other => return Err(format!("unknown argument '{other}'")),
                }
            }
            Ok(Self {
                ipc_socket: ipc_socket.ok_or("missing --ipc-socket")?,
                job_id: job_id.ok_or("missing --job-id")?,
                staging_dir,
                seed_dir,
            })
        }
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args = match Args::parse() {
        Ok(a) => a,
        Err(e) => { eprintln!("cloak-share-worker: {e}"); return ExitCode::FAILURE; }
    };
    let expected_nonce = match std::env::var("CLOAK_WORKER_NONCE") {
        Ok(n) if n.len() >= 32 => n,
        _ => { eprintln!("cloak-share-worker: missing valid CLOAK_WORKER_NONCE"); return ExitCode::FAILURE; }
    };

    // Parent-death supervision on a dedicated OS thread: exits immediately when parent closes stdin or dies.
    std::thread::spawn(|| {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 64];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => std::process::exit(0),
                Ok(_) => {}
            }
        }
    });

    #[cfg(target_os = "linux")]
    let posture = {
        let sock_dir = args.ipc_socket.parent().unwrap_or_else(|| std::path::Path::new("/tmp"));
        match cloak_model_share::sandbox::apply_in_process_linux_confinement(
            args.staging_dir.as_deref(),
            args.seed_dir.as_deref(),
            sock_dir,
        ) {
            Ok(p) if p.sandbox_enforced => p,
            Ok(p) => { eprintln!("cloak-share-worker: Landlock not enforced: {}", p.detail); return ExitCode::FAILURE; }
            Err(e) => { eprintln!("cloak-share-worker: Landlock error: {e}"); return ExitCode::FAILURE; }
        }
    };
    #[cfg(not(target_os = "linux"))]
    let posture = {
        let _ = (&args.staging_dir, &args.seed_dir);
        let p = probe_worker_sandbox_posture();
        if !p.sandbox_enforced {
            eprintln!("cloak-share-worker: sandbox not enforced: {}", p.detail);
            return ExitCode::FAILURE;
        }
        p
    };

    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(&args.ipc_socket);
        let listener = match tokio::net::UnixListener::bind(&args.ipc_socket) {
            Ok(l) => l,
            Err(e) => { eprintln!("cloak-share-worker: bind failed: {e}"); return ExitCode::FAILURE; }
        };
        #[allow(clippy::permissions_set_readonly_false)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&args.ipc_socket, std::fs::Permissions::from_mode(0o600));
        }

        let Ok((mut stream, _)) = listener.accept().await else { return ExitCode::FAILURE; };
        if let Err(e) = cloak_model_share::worker_ipc::verify_unix_peer_uid(&stream) {
            eprintln!("cloak-share-worker: peer auth rejected: {e}");
            return ExitCode::FAILURE;
        }

        let mut active_session: Option<TorrentSessionHandle> = None;
        let (read_half, mut write_half) = stream.split();
        let mut reader = BufReader::new(read_half);
        let mut line = String::new();

        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let req: WorkerIpcRequest = match serde_json::from_str(&line) {
                Ok(r) => r,
                Err(e) => {
                    let _ = send_resp(&mut write_half, &WorkerIpcResponse::Error { code: "bad_json".into(), message: e.to_string() }).await;
                    continue;
                }
            };
            let check_auth = |nonce: &str, job_id: &str| {
                cloak_core::constant_time_eq(nonce.as_bytes(), expected_nonce.as_bytes()) && job_id == args.job_id
            };
            let (resp, should_exit) = match req {
                WorkerIpcRequest::Handshake { nonce, job_id } => {
                    if !check_auth(&nonce, &job_id) {
                        (WorkerIpcResponse::Error { code: "unauthorized".into(), message: "nonce/job mismatch".into() }, true)
                    } else {
                        (WorkerIpcResponse::HandshakeAck {
                            nonce,
                            job_id,
                            worker_pid: std::process::id(),
                            capabilities: RqbitTransport::capabilities(),
                            sandbox: posture.clone(),
                        }, false)
                    }
                }
                WorkerIpcRequest::StartSession { nonce, job_id, spec } => {
                    if !check_auth(&nonce, &job_id) {
                        (WorkerIpcResponse::Error { code: "unauthorized".into(), message: "nonce/job mismatch".into() }, true)
                    } else if active_session.is_some() {
                        (WorkerIpcResponse::Error { code: "already_active".into(), message: "session already running".into() }, false)
                    } else {
                        // Defense-in-depth (`SM-13`): verify requested transfer mode & target_dir match launched confinement args.
                        let allowed_dir = match spec.mode {
                            TransferMode::DownloadNoUpload => args.staging_dir.as_deref(),
                            TransferMode::ReadOnlySeed => args.seed_dir.as_deref(),
                        };
                        let target_ok = allowed_dir.is_some_and(|d| {
                            let dc = std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf());
                            let tc = std::fs::canonicalize(&spec.target_dir).unwrap_or_else(|_| spec.target_dir.clone());
                            dc == tc
                        });
                        if !target_ok {
                            (WorkerIpcResponse::Error { code: "mode_mismatch".into(), message: "session mode/target_dir does not match confined worker launch scope".into() }, false)
                        } else {
                            match RqbitTransport::start_session(spec).await {
                                Ok(h) => {
                                    let stats = h.stats();
                                    active_session = Some(h);
                                    (WorkerIpcResponse::SessionStarted { stats }, false)
                                }
                                Err(e) => (WorkerIpcResponse::Error { code: "transport_error".into(), message: e.to_string() }, false),
                            }
                        }
                    }
                }
                WorkerIpcRequest::Stats { nonce, job_id } => {
                    if !check_auth(&nonce, &job_id) {
                        (WorkerIpcResponse::Error { code: "unauthorized".into(), message: "nonce/job mismatch".into() }, true)
                    } else {
                        (WorkerIpcResponse::Stats { stats: active_session.as_ref().map(TorrentSessionHandle::stats) }, false)
                    }
                }
                WorkerIpcRequest::Stop { nonce, job_id } => {
                    if !check_auth(&nonce, &job_id) {
                        (WorkerIpcResponse::Error { code: "unauthorized".into(), message: "nonce/job mismatch".into() }, true)
                    } else {
                        let t0 = std::time::Instant::now();
                        if let Some(h) = active_session.take() { h.stop().await; }
                        (WorkerIpcResponse::Stopped { elapsed_ms: t0.elapsed().as_millis() as u64 }, true)
                    }
                }
                WorkerIpcRequest::ProbeConfinement { nonce, job_id, read_probe_path, write_probe_path } => {
                    if !check_auth(&nonce, &job_id) {
                        (WorkerIpcResponse::Error { code: "unauthorized".into(), message: "nonce/job mismatch".into() }, true)
                    } else {
                        let (read_blocked, read_error) = match read_probe_path {
                            Some(p) => match std::fs::read(&p) {
                                Ok(_) => (false, None),
                                Err(e) => (true, Some(e.to_string())),
                            },
                            None => (true, None),
                        };
                        let (write_blocked, write_error) = match write_probe_path {
                            Some(p) => match std::fs::write(&p, b"hostile-overwrite") {
                                Ok(_) => (false, None),
                                Err(e) => (true, Some(e.to_string())),
                            },
                            None => (true, None),
                        };
                        (WorkerIpcResponse::ConfinementProbeResult { read_blocked, read_error, write_blocked, write_error }, false)
                    }
                }
                #[cfg(debug_assertions)]
                WorkerIpcRequest::SimulateHang { nonce, job_id } => {
                    if check_auth(&nonce, &job_id) {
                        std::thread::sleep(std::time::Duration::from_secs(30));
                    }
                    (WorkerIpcResponse::Error { code: "hang_done".into(), message: "woke up".into() }, true)
                }
            };
            let _ = send_resp(&mut write_half, &resp).await;
            if should_exit { break; }
        }
        if let Some(h) = active_session.take() { h.stop().await; }
        let _ = std::fs::remove_file(&args.ipc_socket);
        ExitCode::SUCCESS
    }
    #[cfg(not(unix))]
    {
        let _ = (args, expected_nonce, posture);
        ExitCode::FAILURE
    }
}

#[cfg(unix)]
async fn send_resp(w: &mut tokio::net::unix::WriteHalf<'_>, resp: &WorkerIpcResponse) -> std::io::Result<()> {
    let mut b = serde_json::to_vec(resp).unwrap_or_else(|_| b"{}".to_vec());
    b.push(b'\n');
    w.write_all(&b).await?;
    w.flush().await
}
