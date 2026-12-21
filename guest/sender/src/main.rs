//! cloak-sender daemon: listens on vsock (Linux guest), Unix socket (macOS/Linux host),
//! or loopback TCP (Windows), prints "ready", and serves each connection concurrently.
//!
//! Security invariants (P1-6):
//! - Host-side `--unix` and `--tcp` modes REQUIRE a per-session 256-bit hex auth token
//!   supplied via `CLOAK_SENDER_AUTH_TOKEN` (NEVER CLI argv) and verified in constant time
//!   via SHA-256 on every connection before any request is read.
//! - Unix sockets are bound inside a `0o700` directory with restrictive umask (`0o077`),
//!   `chmod 0o600`, atomic rename into place, AND every accepted connection checks that
//!   the peer UID equals `geteuid()` (`getpeereid` on macOS/BSD, `SO_PEERCRED` on Linux).

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use zeroize::Zeroizing;

fn spawn_stdin_watchdog(cleanup: Option<PathBuf>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        let mut stdin = std::io::stdin();
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
        if let Some(p) = cleanup {
            let _ = std::fs::remove_file(p);
        }
        std::process::exit(0);
    });
}

fn load_required_auth_token_digest() -> Result<[u8; 32], &'static str> {
    let raw = std::env::var(cloak_sender::AUTH_TOKEN_ENV)
        .map(Zeroizing::new)
        .map_err(|_| "missing required CLOAK_SENDER_AUTH_TOKEN environment variable")?;
    // Remove from process environment so grandchildren never inherit it.
    std::env::remove_var(cloak_sender::AUTH_TOKEN_ENV);
    cloak_sender::parse_session_auth_token(raw.as_str())
}

fn run_loop<S, A>(
    network: cloak_sender::Network,
    ready_line: &str,
    auth_digest: Option<[u8; 32]>,
    mut accept: A,
) -> !
where
    S: Read + Write + Send + 'static,
    A: FnMut() -> std::io::Result<Option<S>>,
{
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("runtime"),
    );
    let network = Arc::new(network);
    println!("{ready_line}");
    let _ = std::io::stdout().flush();
    loop {
        let stream = match accept() {
            Ok(Some(s)) => s,
            Ok(None) => continue,
            Err(e) => {
                eprintln!("cloak-sender: accept failed: {e}");
                continue;
            }
        };
        let (rt, net) = (Arc::clone(&runtime), Arc::clone(&network));
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let res = match auth_digest {
                Some(ref expected) => cloak_sender::serve_authenticated(&rt, &net, stream, expected),
                None => cloak_sender::serve(&rt, &net, stream),
            };
            match res {
                Ok((name, out)) => eprintln!("cloak-sender: {name} {out} in {:.2} s", t0.elapsed().as_secs_f64()),
                Err(e) => eprintln!("cloak-sender: connection failed: {e}"),
            }
        });
    }
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum UnixListenArgs {
    Unix(PathBuf),
    Vsock,
}

#[cfg(unix)]
fn parse_unix_args<I: IntoIterator<Item = String>>(args: I, allow_vsock: bool) -> Result<UnixListenArgs, &'static str> {
    let mut it = args.into_iter();
    match (it.next().as_deref(), it.next()) {
        (None, _) if allow_vsock => Ok(UnixListenArgs::Vsock),
        (Some("--unix"), Some(p)) if !p.is_empty() && it.next().is_none() => Ok(UnixListenArgs::Unix(PathBuf::from(p))),
        _ if allow_vsock => Err("usage: cloak-sender [--unix <socket-path>]"),
        _ => Err("usage: cloak-sender --unix <socket-path>"),
    }
}

#[cfg(unix)]
fn verify_unix_peer_same_uid(stream: &std::os::unix::net::UnixStream) -> bool {
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    let expected_uid = unsafe { libc::geteuid() };

    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        let mut peer_uid: libc::uid_t = libc::uid_t::MAX;
        let mut peer_gid: libc::gid_t = libc::gid_t::MAX;
        let rc = unsafe { libc::getpeereid(fd, &mut peer_uid, &mut peer_gid) };
        rc == 0 && peer_uid == expected_uid
    }

    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred { pid: 0, uid: libc::uid_t::MAX, gid: libc::gid_t::MAX };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        rc == 0 && cred.uid == expected_uid
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux"
    )))]
    {
        let _ = (fd, expected_uid);
        false
    }
}

#[cfg(unix)]
fn bind_owner_only_unix_listener(path: &std::path::Path) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid socket path"))?;
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp_path);

    let prev_umask = unsafe { libc::umask(0o077) };
    let bind_res = UnixListener::bind(&tmp_path);
    unsafe { libc::umask(prev_umask) };

    let listener = bind_res?;
    if let Err(e) = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600)) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(listener)
}

fn load_optional_tor_socks() -> Result<Option<std::net::SocketAddr>, &'static str> {
    let Ok(raw) = std::env::var("CLOAK_SENDER_TOR_SOCKS") else {
        return Ok(None);
    };
    std::env::remove_var("CLOAK_SENDER_TOR_SOCKS");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let addr: std::net::SocketAddr = trimmed
        .parse()
        .map_err(|_| "CLOAK_SENDER_TOR_SOCKS must be a loopback host:port")?;
    if !addr.ip().is_loopback() {
        return Err("refusing non-loopback CLOAK_SENDER_TOR_SOCKS proxy");
    }
    Ok(Some(addr))
}

fn host_network_from_env() -> Result<cloak_sender::Network, &'static str> {
    match load_optional_tor_socks()? {
        Some(tor) => Ok(cloak_sender::Network {
            tor: Some(tor),
            ..cloak_sender::Network::live()
        }),
        None => Ok(cloak_sender::Network::direct()),
    }
}

#[cfg(unix)]
fn run_unix_host_listener(path: PathBuf) -> ExitCode {
    let auth_digest = match load_required_auth_token_digest() {
        Ok(d) => d,
        Err(msg) => {
            eprintln!("cloak-sender: {msg}");
            return ExitCode::from(2);
        }
    };
    let network = match host_network_from_env() {
        Ok(n) => n,
        Err(msg) => {
            eprintln!("cloak-sender: {msg}");
            return ExitCode::from(2);
        }
    };
    let listener = match bind_owner_only_unix_listener(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cloak-sender: cannot securely listen on {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    spawn_stdin_watchdog(Some(path));
    run_loop(network, "ready", Some(auth_digest), || {
        let (stream, _) = listener.accept()?;
        if !verify_unix_peer_same_uid(&stream) {
            eprintln!("cloak-sender: refused unix connection from mismatched peer UID");
            return Ok(None);
        }
        Ok(Some(stream))
    })
}

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    match parse_unix_args(std::env::args().skip(1), true) {
        Ok(UnixListenArgs::Unix(path)) => run_unix_host_listener(path),
        Ok(UnixListenArgs::Vsock) => {
            use vsock::{VsockAddr, VsockListener, VMADDR_CID_ANY, VMADDR_CID_HOST};
            let listener = match VsockListener::bind(&VsockAddr::new(VMADDR_CID_ANY, cloak_sender::PORT)) {
                Ok(l) => l,
                Err(e) => { eprintln!("cloak-sender: cannot listen: {e}"); return ExitCode::FAILURE; }
            };
            run_loop(cloak_sender::Network::live(), "ready", None, || {
                let (s, peer) = listener.accept()?;
                Ok((peer.cid() == VMADDR_CID_HOST).then_some(s))
            })
        }
        Err(usage) => { eprintln!("{usage}"); ExitCode::from(2) }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn main() -> ExitCode {
    match parse_unix_args(std::env::args().skip(1), false) {
        Ok(UnixListenArgs::Unix(path)) => run_unix_host_listener(path),
        _ => { eprintln!("usage: cloak-sender --unix <socket-path>"); ExitCode::from(2) }
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};
    let auth_digest = match load_required_auth_token_digest() {
        Ok(d) => d,
        Err(msg) => {
            eprintln!("cloak-sender: {msg}");
            return ExitCode::from(2);
        }
    };
    let mut args = std::env::args().skip(1);
    let mut port = 0u16;
    while let Some(arg) = args.next() {
        if arg != "--tcp" {
            eprintln!("usage: cloak-sender --tcp 127.0.0.1:<port>");
            return ExitCode::from(2);
        }
        let Some(raw) = args.next() else {
            eprintln!("usage: cloak-sender --tcp 127.0.0.1:<port>");
            return ExitCode::from(2);
        };
        let Ok(addr) = raw.parse::<SocketAddr>() else {
            eprintln!("cloak-sender: invalid --tcp address '{raw}'");
            return ExitCode::from(2);
        };
        if !addr.ip().is_loopback() {
            eprintln!("cloak-sender: refusing non-loopback bind address '{raw}'");
            return ExitCode::from(2);
        }
        port = addr.port();
    }
    let listener = match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
        Ok(l) => l,
        Err(e) => { eprintln!("cloak-sender: cannot bind 127.0.0.1:{port}: {e}"); return ExitCode::FAILURE; }
    };
    let bound = match listener.local_addr() {
        Ok(a) => a.port(),
        Err(e) => { eprintln!("cloak-sender: could not read local address: {e}"); return ExitCode::FAILURE; }
    };
    let network = match host_network_from_env() {
        Ok(n) => n,
        Err(msg) => {
            eprintln!("cloak-sender: {msg}");
            return ExitCode::from(2);
        }
    };
    spawn_stdin_watchdog(None);
    run_loop(network, &format!("ready 127.0.0.1:{bound}"), Some(auth_digest), || {
        let (s, peer) = listener.accept()?;
        Ok(peer.ip().is_loopback().then_some(s))
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn linux_and_macos_unix_arg_dispatch() {
        assert_eq!(
            parse_unix_args(["--unix".into(), "/tmp/sender.sock".into()], true),
            Ok(UnixListenArgs::Unix(PathBuf::from("/tmp/sender.sock")))
        );
        assert_eq!(parse_unix_args(std::iter::empty::<String>(), true), Ok(UnixListenArgs::Vsock));
        assert!(parse_unix_args(std::iter::empty::<String>(), false).is_err());
        assert!(parse_unix_args(["--bogus".into()], true).is_err());
        assert!(parse_unix_args(["--unix".into(), "".into()], true).is_err());
    }

    #[test]
    fn unix_listener_binds_owner_only_and_verifies_same_uid_peer() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixStream;
        let dir = std::env::temp_dir().join(format!("cloak-sender-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sock = dir.join("sender.sock");
        let listener = bind_owner_only_unix_listener(&sock).expect("bind owner-only socket");
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let sock_mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);
        let client = UnixStream::connect(&sock).expect("connect to owner-only socket");
        let (server_stream, _) = listener.accept().expect("accept");
        assert!(verify_unix_peer_same_uid(&server_stream));
        drop((client, server_stream, listener));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
