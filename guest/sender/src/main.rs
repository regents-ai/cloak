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

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use vsock::{VsockAddr, VsockListener, VMADDR_CID_ANY, VMADDR_CID_HOST};
    let listener = match VsockListener::bind(&VsockAddr::new(VMADDR_CID_ANY, cloak_sender::PORT)) {
        Ok(l) => l,
        Err(e) => { eprintln!("cloak-sender: cannot listen: {e}"); return ExitCode::FAILURE; }
    };
    let _ = spawn_stdin_watchdog; // Linux guest runs under init without stdin watchdog
    run_loop(cloak_sender::Network::live(), "ready", || {
        let (s, peer) = listener.accept()?;
        Ok((peer.cid() == VMADDR_CID_HOST).then_some(s))
    })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn main() -> ExitCode {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    let mut args = std::env::args().skip(1);
    let path = match (args.next().as_deref(), args.next()) {
        (Some("--unix"), Some(p)) if args.next().is_none() => PathBuf::from(p),
        _ => { eprintln!("usage: cloak-sender --unix <socket-path>"); return ExitCode::from(2); }
    };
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
