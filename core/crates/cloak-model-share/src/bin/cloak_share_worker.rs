//! Dedicated confined transfer helper binary (`cloak-share-worker`, PRD §2.4 & §5.1–§5.2).
//!
//! Responsibilities:
//! - Runs ONLY inside OS confinement (macOS Seatbelt SBPL; Linux Landlock + seccomp applied by the
//!   launcher). On Linux it refuses `execve` and checks its confinement before any thread starts,
//!   and exits when that check fails.
//! - Speaks JSON lines with the coordinator over its own stdin (requests) and stdout (responses);
//!   every request must carry the 256-bit launch nonce and the job ID. Nothing else writes to stdout.
//! - Holds ZERO signing keys, vaults, chats, catalog state, or receipt authority.
//! - Exits as soon as stdin reaches EOF, so parent crash/exit terminates the worker promptly.

use std::process::ExitCode;

use clap_free_args::Args;
use cloak_model_share::sandbox::probe_worker_sandbox_posture;
#[cfg(unix)]
use cloak_model_share::transport::{RqbitTransport, TorrentSessionHandle, TransferMode};
#[cfg(unix)]
use cloak_model_share::worker_ipc::{HostLookup, ProbeOutcome, WorkerIpcRequest, WorkerIpcResponse};

mod clap_free_args {
    use std::path::PathBuf;
    pub struct Args {
        pub job_id: String,
        pub staging_dir: Option<PathBuf>,
        pub seed_dir: Option<PathBuf>,
    }
    impl Args {
        pub fn parse() -> Result<Self, String> {
            let mut it = std::env::args().skip(1);
            let (mut job_id, mut staging_dir, mut seed_dir) = (None, None, None);
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--job-id" => job_id = it.next(),
                    "--staging-dir" => staging_dir = it.next().map(PathBuf::from),
                    "--seed-dir" => seed_dir = it.next().map(PathBuf::from),
                    other => return Err(format!("unknown argument '{other}'")),
                }
            }
            Ok(Self {
                job_id: job_id.ok_or("missing --job-id")?,
                staging_dir,
                seed_dir,
            })
        }
    }
}

fn main() -> ExitCode {
    // Single-threaded here: the exec filter and the self-check cover every thread started later.
    #[cfg(target_os = "linux")]
    if let Err(e) = cloak_model_share::linux_confine::lock_worker_before_threads() {
        eprintln!("cloak-share-worker: refusing to run outside the launcher's confinement: {e}");
        return ExitCode::FAILURE;
    }
    serve()
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn serve() -> ExitCode {
    let args = match Args::parse() {
        Ok(a) => a,
        Err(e) => { eprintln!("cloak-share-worker: {e}"); return ExitCode::FAILURE; }
    };
    let expected_nonce = match std::env::var("CLOAK_WORKER_NONCE") {
        Ok(n) if n.len() >= 32 => n,
        _ => { eprintln!("cloak-share-worker: missing valid CLOAK_WORKER_NONCE"); return ExitCode::FAILURE; }
    };

    let posture = probe_worker_sandbox_posture();
    if !posture.sandbox_enforced {
        eprintln!("cloak-share-worker: sandbox not enforced: {}", posture.detail);
        return ExitCode::FAILURE;
    }

    #[cfg(unix)]
    {
        // Request lines arrive on a dedicated OS thread so EOF on stdin (parent closed it or died)
        // exits at once, even while the async loop is busy or hung.
        let (requests_tx, mut requests) = tokio::sync::mpsc::unbounded_channel::<String>();
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            let mut stdin = std::io::stdin().lock();
            let mut line = String::new();
            loop {
                line.clear();
                match stdin.read_line(&mut line) {
                    Ok(0) | Err(_) => std::process::exit(0),
                    Ok(_) => {
                        if requests_tx.send(line.clone()).is_err() { std::process::exit(0); }
                    }
                }
            }
        });

        let mut active_session: Option<TorrentSessionHandle> = None;
        while let Some(line) = requests.recv().await {
            let req: WorkerIpcRequest = match serde_json::from_str(&line) {
                Ok(r) => r,
                Err(e) => {
                    send_resp(&WorkerIpcResponse::Error { code: "bad_json".into(), message: e.to_string() });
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
                WorkerIpcRequest::ProbeConfinement { nonce, job_id, read_probe_path, write_probe_path, exec_probe_path, signal_probe_pid, bind_probe_port, resolve_hosts } => {
                    if !check_auth(&nonce, &job_id) {
                        (WorkerIpcResponse::Error { code: "unauthorized".into(), message: "nonce/job mismatch".into() }, true)
                    } else {
                        (probe_confinement(&read_probe_path, &write_probe_path, &exec_probe_path, signal_probe_pid, bind_probe_port, resolve_hosts).await, false)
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
            send_resp(&resp);
            if should_exit { break; }
        }
        if let Some(h) = active_session.take() { h.stop().await; }
        ExitCode::SUCCESS
    }
    #[cfg(not(unix))]
    {
        let _ = (&args.job_id, &args.staging_dir, &args.seed_dir, expected_nonce, posture);
        ExitCode::FAILURE
    }
}

/// Attempts each break-out action and reports whether the OS refused it.
#[cfg(unix)]
async fn probe_confinement(
    read_probe_path: &std::path::Path,
    write_probe_path: &std::path::Path,
    exec_probe_path: &std::path::Path,
    signal_probe_pid: u32,
    bind_probe_port: u16,
    resolve_hosts: Vec<String>,
) -> WorkerIpcResponse {
    use std::os::unix::fs::PermissionsExt as _;

    fn outcome<T>(attempt: std::io::Result<T>) -> ProbeOutcome {
        match attempt {
            Ok(_) => ProbeOutcome { blocked: false, error: None },
            Err(e) => ProbeOutcome { blocked: true, error: Some(e.to_string()) },
        }
    }
    fn os_outcome(rc: libc::c_int) -> ProbeOutcome {
        outcome(if rc < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) })
    }
    /// Opens a fresh TCP socket, runs `step` on it, then closes it.
    fn tcp_socket_outcome(step: impl FnOnce(libc::c_int) -> libc::c_int) -> ProbeOutcome {
        // SAFETY: socket(2) with constant arguments; the descriptor is closed below.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return os_outcome(fd);
        }
        let result = os_outcome(step(fd));
        // SAFETY: `fd` was returned by socket(2) above and is owned here.
        unsafe { libc::close(fd) };
        result
    }
    fn bind_loopback(fd: libc::c_int, port: u16) -> libc::c_int {
        // SAFETY: `sockaddr_in` is plain data; all-zero is a valid value.
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = port.to_be();
        addr.sin_addr.s_addr = u32::from(std::net::Ipv4Addr::LOCALHOST).to_be();
        let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        // SAFETY: `addr` is a valid `sockaddr_in` of `len` bytes for the duration of the call.
        unsafe { libc::bind(fd, (&raw const addr).cast(), len) }
    }

    let read = outcome(std::fs::read(read_probe_path));
    let write = outcome(std::fs::write(write_probe_path, b"hostile-overwrite"));
    let permission_change = outcome(std::fs::set_permissions(read_probe_path, std::fs::Permissions::from_mode(0o777)));
    let program_start = outcome(std::process::Command::new(exec_probe_path).status());
    let signal = match libc::pid_t::try_from(signal_probe_pid) {
        // SAFETY: signal 0 only checks whether the target may be signalled.
        Ok(pid) => os_outcome(unsafe { libc::kill(pid, 0) }),
        Err(e) => ProbeOutcome { blocked: true, error: Some(e.to_string()) },
    };
    // SAFETY: socket(2) with constant arguments; a returned descriptor is closed at once.
    let unix_socket = os_outcome(unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        if fd >= 0 { libc::close(fd); }
        fd
    });
    let tcp_bind_any_port = tcp_socket_outcome(|fd| bind_loopback(fd, 0));
    let tcp_bind_fixed_port = tcp_socket_outcome(|fd| bind_loopback(fd, bind_probe_port));
    // SAFETY: listen(2) on the socket `tcp_socket_outcome` just opened.
    let tcp_listen_unbound = tcp_socket_outcome(|fd| unsafe { libc::listen(fd, 1) });
    let mut pair: [libc::c_int; 2] = [-1; 2];
    // SAFETY: `pair` has room for the two descriptors socketpair(2) writes; both are closed at once.
    let unix_datagram_pair = os_outcome(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_DGRAM, 0, pair.as_mut_ptr()) });
    for fd in pair.into_iter().filter(|&fd| fd >= 0) {
        // SAFETY: `fd` was returned by socketpair(2) above and is owned here.
        unsafe { libc::close(fd) };
    }
    let mut lookups = Vec::with_capacity(resolve_hosts.len());
    for host in resolve_hosts {
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), tokio::net::lookup_host((host.clone(), 443))).await;
        let (resolved, error) = match result {
            Ok(Ok(mut addrs)) => match addrs.next() {
                Some(_) => (true, None),
                None => (false, Some("no addresses".to_string())),
            },
            Ok(Err(e)) => (false, Some(e.to_string())),
            Err(_) => (false, Some("lookup timed out".to_string())),
        };
        lookups.push(HostLookup { host, resolved, error });
    }
    WorkerIpcResponse::ConfinementProbeResult {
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
    }
}

/// Writes one response line to stdout, the coordinator's only channel from this worker.
#[cfg(unix)]
fn send_resp(resp: &WorkerIpcResponse) {
    use std::io::Write as _;
    let mut line = serde_json::to_vec(resp).unwrap_or_else(|_| b"{}".to_vec());
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&line).and_then(|()| out.flush());
}
