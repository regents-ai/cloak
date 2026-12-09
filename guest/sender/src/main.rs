//! cloak-sender daemon: listens on vsock (Linux guest), Unix socket (macOS),
//! or loopback TCP (Windows), prints "ready", and serves each connection concurrently.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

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

fn run_loop<S, A>(network: cloak_sender::Network, ready_line: &str, mut accept: A) -> !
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
            match cloak_sender::serve(&rt, &net, stream) {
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
fn run_unix_host_listener(path: PathBuf) -> ExitCode {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => { eprintln!("cloak-sender: cannot listen on {}: {e}", path.display()); return ExitCode::FAILURE; }
    };
    if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
        eprintln!("cloak-sender: cannot secure socket: {e}");
        let _ = std::fs::remove_file(&path);
        return ExitCode::FAILURE;
    }
    spawn_stdin_watchdog(Some(path));
    run_loop(cloak_sender::Network::direct(), "ready", || Ok(Some(listener.accept()?.0)))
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
            run_loop(cloak_sender::Network::live(), "ready", || {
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
    spawn_stdin_watchdog(None);
    run_loop(cloak_sender::Network::direct(), &format!("ready 127.0.0.1:{bound}"), || {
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
}
