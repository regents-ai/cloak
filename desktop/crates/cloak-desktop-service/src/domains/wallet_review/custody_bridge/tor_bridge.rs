//! Private Funds isolated Tor SOCKS5 probe and local HTTP CONNECT -> SOCKS5h bridge.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt as _;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
#[cfg(unix)]
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

#[cfg(unix)]
use cloak_core::storage::{reject_symlink_path, unix_socket_owned_by_self};
#[cfg(unix)]
use cloak_core::tor::default_tor_unix_socket_path;
use rand::RngCore;

use super::{
    CONNECT_HANDSHAKE_TIMEOUT, CustodyBridgeError, CustodySidecarKind, MAX_CONNECT_CONNS,
    MAX_CONNECT_HEADER_BYTES, TOR_PROBE_TIMEOUT, random_clipboard_salt, salted_clipboard_digest,
    tor_err, write_flush,
};

fn probe_socks5_stream(stream: &mut (impl Read + Write)) -> bool {
    if write_flush(stream, &[0x05, 0x01, 0x02]).is_err() {
        return false;
    }
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).is_ok() && resp == [0x05, 0x02]
}

fn set_tcp_timeouts(stream: &TcpStream, timeout: Option<Duration>) {
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
}

/// Probes ONLY Private Funds' own Tor SOCKS5 endpoints (managed Unix socket or loopback TCP).
/// Never reads Cloud AI token Tor settings and never falls back to clearnet.
pub fn probe_private_funds_tor_socks(data_dir: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        let mut unix_cands = Vec::with_capacity(3);
        if let Ok(env_sock) = std::env::var("CLOAK_TOR_SOCKS_UNIX")
            && !env_sock.trim().is_empty()
        {
            unix_cands.push(PathBuf::from(env_sock.trim()));
        }
        unix_cands.push(default_tor_unix_socket_path(data_dir));
        unix_cands.push(default_tor_unix_socket_path(&data_dir.join("tor")));
        for path in unix_cands {
            if validate_managed_tor_unix_socket(&path).is_ok()
                && let Ok(mut stream) = UnixStream::connect(&path)
            {
                let _ = stream.set_read_timeout(Some(TOR_PROBE_TIMEOUT));
                let _ = stream.set_write_timeout(Some(TOR_PROBE_TIMEOUT));
                if probe_socks5_stream(&mut stream) {
                    return Some(format!("unix:{}", path.display()));
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = data_dir;

    let mut ports: Vec<u16> = std::env::var("CLOAK_TOR_SOCKS_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .into_iter()
        .collect();
    for p in [9050u16, 9150u16] {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports.into_iter().find_map(|port| {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&addr, TOR_PROBE_TIMEOUT).ok()?;
        set_tcp_timeouts(&stream, Some(TOR_PROBE_TIMEOUT));
        probe_socks5_stream(&mut stream).then(|| format!("socks5h://127.0.0.1:{port}"))
    })
}

#[cfg(unix)]
pub(super) fn validate_managed_tor_unix_socket(path: &Path) -> Result<(), CustodyBridgeError> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(tor_err(
            "Tor Unix socket path must not contain parent traversal.",
        ));
    }
    reject_symlink_path(path)
        .map_err(|e| tor_err(format!("Refused symlink Tor Unix socket: {e}")))?;
    let meta = fs::symlink_metadata(path)
        .map_err(|e| tor_err(format!("Tor Unix socket unavailable: {e}")))?;
    if !meta.file_type().is_socket() {
        return Err(tor_err("Tor Unix proxy path is not a Unix domain socket."));
    }
    if !unix_socket_owned_by_self(path) {
        return Err(tor_err("Tor Unix socket is not owned by the current user."));
    }
    Ok(())
}

pub(super) fn parse_loopback_socks5(raw: &str) -> Result<SocketAddr, CustodyBridgeError> {
    let rest = raw
        .trim()
        .strip_prefix("socks5h://")
        .ok_or_else(|| tor_err("Tor proxy must use socks5h://"))?;
    let host_port = rest.rsplit('@').next().unwrap_or(rest);
    let (host, port_str) = if let Some(bracket) = host_port.strip_prefix('[') {
        bracket
            .split_once("]:")
            .ok_or_else(|| tor_err("Malformed IPv6 Tor proxy."))?
    } else {
        host_port
            .rsplit_once(':')
            .ok_or_else(|| tor_err("Tor proxy missing port."))?
    };
    let port = port_str
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or_else(|| tor_err("Invalid Tor proxy port."))?;
    let ip = if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else if host == "::1" {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        return Err(tor_err("Tor SOCKS5 proxy must be loopback-only."));
    };
    Ok(SocketAddr::new(ip, port))
}

type BridgeStreams = Arc<Mutex<BTreeMap<SocketAddr, Vec<TcpStream>>>>;
struct ActiveConnGuard(BridgeStreams, SocketAddr);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.lock().expect("bridge streams").remove(&self.1);
    }
}

/// Hardened in-process loopback HTTP `CONNECT` proxy tunneling strictly into Private Funds'
/// verified loopback Tor SOCKS5h endpoint with `ATYP=0x03` remote DNS and `IsolateSOCKSAuth`.
pub(super) struct TorConnectBridge {
    listen_addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    streams: BridgeStreams,
    accept_thread: Option<JoinHandle<()>>,
}

impl TorConnectBridge {
    pub(super) fn start(
        kind: CustodySidecarKind,
        upstream_socks: &str,
    ) -> Result<Self, CustodyBridgeError> {
        let upstream_target = parse_loopback_socks5(upstream_socks)?;
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .map_err(|e| CustodyBridgeError::Io(format!("bind Tor CONNECT bridge: {e}")))?;
        let listen_addr = listener
            .local_addr()
            .map_err(|e| CustodyBridgeError::Io(format!("Tor CONNECT bridge addr: {e}")))?;
        let mut nonce = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let streams = BridgeStreams::default();
        let active = Arc::clone(&streams);
        let handle = std::thread::Builder::new()
            .name(format!("cloak-{}-tor-bridge", kind.binary_stem()))
            .spawn(move || {
                while !shutdown_bg.load(Ordering::Acquire) {
                    let Ok((stream, peer)) = listener.accept() else {
                        break;
                    };
                    if shutdown_bg.load(Ordering::Acquire) || !peer.ip().is_loopback() {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    let Ok(client) = stream.try_clone() else {
                        continue;
                    };
                    let mut conns = active.lock().expect("bridge streams");
                    if conns.len() >= MAX_CONNECT_CONNS || conns.contains_key(&peer) {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    conns.insert(peer, vec![client]);
                    drop(conns);
                    let guard = ActiveConnGuard(Arc::clone(&active), peer);
                    let _ = std::thread::Builder::new()
                        .name("cloak-tor-bridge-conn".into())
                        .spawn(move || {
                            handle_connect_client(stream, kind, &upstream_target, &nonce, &guard);
                        });
                }
            })
            .map_err(|e| CustodyBridgeError::Io(format!("spawn Tor CONNECT bridge: {e}")))?;
        Ok(Self {
            listen_addr,
            shutdown,
            streams,
            accept_thread: Some(handle),
        })
    }

    pub(super) fn http_proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.listen_addr.port())
    }
}

impl Drop for TorConnectBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.listen_addr, Duration::from_millis(50));
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
        let mut streams = self.streams.lock().expect("bridge streams");
        for s in streams.values().flatten() {
            let _ = s.shutdown(Shutdown::Both);
        }
        streams.clear();
    }
}

fn validate_connect_target(
    kind: CustodySidecarKind,
    authority: &str,
) -> Result<(String, u16), u16> {
    if authority.contains(['[', ']', '@']) {
        return Err(403);
    }
    let (host, port_str) = authority.rsplit_once(':').ok_or(400u16)?;
    let port: u16 = port_str.parse().map_err(|_| 400u16)?;
    let low = host.to_ascii_lowercase();
    const LOCAL_SUFFIXES: &[&str] = &[
        ".localhost",
        ".local",
        ".internal",
        ".home.arpa",
        ".lan",
        ".localdomain",
    ];
    let bad_host = host.is_empty()
        || host.len() > 253
        || host.ends_with('.')
        || host.parse::<IpAddr>().is_ok()
        || low == "localhost"
        || !low.contains('.')
        || LOCAL_SUFFIXES.iter().any(|s| low.ends_with(s))
        || !low.split('.').all(|lbl| {
            !lbl.is_empty()
                && lbl.len() <= 63
                && !lbl.starts_with('-')
                && !lbl.ends_with('-')
                && lbl.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if bad_host {
        return Err(403);
    }
    let allowed = match kind {
        CustodySidecarKind::CloakWallet => port == 443,
        CustodySidecarKind::CloakZcashWallet => {
            matches!(port, 443 | 9067)
                && matches!(
                    low.as_str(),
                    "testnet.zec.rocks" | "lightwalletd.testnet.electriccoin.co"
                )
        }
    };
    allowed.then_some((low, port)).ok_or(403)
}

fn parse_connect_request(
    kind: CustodySidecarKind,
    header_bytes: &[u8],
) -> Result<(String, u16, Option<&str>), u16> {
    let header = std::str::from_utf8(header_bytes).map_err(|_| 400u16)?;
    let mut lines = header.split("\r\n");
    let mut parts = lines.next().ok_or(400u16)?.split_whitespace();
    let (Some(method), Some(authority), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(400);
    };
    if method != "CONNECT" {
        return Err(405);
    }
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(400);
    }
    let (host, port) = validate_connect_target(kind, authority)?;
    let auth = lines
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("proxy-authorization"))
        .map(|(_, v)| v.trim())
        .last();
    Ok((host, port, auth))
}

fn send_http_err(stream: &mut TcpStream, code: u16) {
    let reason = match code {
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        _ => "Bad Gateway",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.flush();
}

fn handle_connect_client(
    mut client: TcpStream,
    kind: CustodySidecarKind,
    upstream_target: &SocketAddr,
    nonce: &[u8; 16],
    guard: &ActiveConnGuard,
) {
    if let Err(Some(code)) = handle_connect_inner(&mut client, kind, upstream_target, nonce, guard)
    {
        send_http_err(&mut client, code);
    }
}

fn handle_connect_inner(
    client: &mut TcpStream,
    kind: CustodySidecarKind,
    upstream_target: &SocketAddr,
    nonce: &[u8; 16],
    guard: &ActiveConnGuard,
) -> Result<(), Option<u16>> {
    set_tcp_timeouts(client, Some(CONNECT_HANDSHAKE_TIMEOUT));
    let (mut buf, mut chunk) = (Vec::with_capacity(512), [0u8; 512]);
    let header_end = loop {
        let n = client.read(&mut chunk).map_err(|_| None)?;
        if n == 0 {
            return Err(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_CONNECT_HEADER_BYTES {
            return Err(Some(400));
        }
    };
    let (host, port, auth_hdr) =
        parse_connect_request(kind, &buf[..header_end - 4]).map_err(Some)?;
    let tag = if let Some(hdr) = auth_hdr {
        hex::encode(&salted_clipboard_digest(nonce, hdr)[..16])
    } else {
        hex::encode(random_clipboard_salt())
    };
    let mut upstream = TcpStream::connect_timeout(upstream_target, CONNECT_HANDSHAKE_TIMEOUT)
        .map_err(|_| Some(502))?;
    let handle = upstream.try_clone().map_err(|_| None)?;
    guard
        .0
        .lock()
        .expect("bridge streams")
        .get_mut(&guard.1)
        .ok_or(None)?
        .push(handle);
    set_tcp_timeouts(&upstream, Some(CONNECT_HANDSHAKE_TIMEOUT));
    socks5h_connect_domain(&mut upstream, &host, port, &tag).map_err(|_| Some(502))?;
    write_flush(client, b"HTTP/1.1 200 Connection established\r\n\r\n").map_err(|_| None)?;
    let early = &buf[header_end..];
    if !early.is_empty() {
        write_flush(&mut upstream, early).map_err(|_| None)?;
    }
    set_tcp_timeouts(client, None);
    set_tcp_timeouts(&upstream, None);
    let (mut c_read, mut c_write, mut u_read) = (
        client.try_clone().map_err(|_| None)?,
        client.try_clone().map_err(|_| None)?,
        upstream.try_clone().map_err(|_| None)?,
    );
    let pump = std::thread::Builder::new()
        .name("cloak-tor-bridge-pump".into())
        .spawn(move || {
            let _ = std::io::copy(&mut u_read, &mut c_write);
            let _ = c_write.shutdown(Shutdown::Write);
        });
    let _ = std::io::copy(&mut c_read, &mut upstream);
    let _ = upstream.shutdown(Shutdown::Write);
    if let Ok(h) = pump {
        let _ = h.join();
    }
    Ok(())
}

fn socks5h_connect_domain(
    stream: &mut (impl Read + Write),
    host: &str,
    port: u16,
    iso_user: &str,
) -> std::io::Result<()> {
    let other = std::io::Error::other;
    if !probe_socks5_stream(stream) {
        return Err(other("SOCKS5 authentication method required"));
    }
    let (u, hb) = (iso_user.as_bytes(), host.as_bytes());
    let ulen = u8::try_from(u.len()).map_err(|_| other("user len"))?;
    let mut auth = Vec::with_capacity(4 + u.len());
    auth.extend_from_slice(&[0x01, ulen]);
    auth.extend_from_slice(u);
    auth.extend_from_slice(&[0x01, b'c']);
    write_flush(stream, &auth)?;
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp)?;
    if resp != [0x01, 0x00] {
        return Err(other("SOCKS5 auth rejected"));
    }
    let hlen = u8::try_from(hb.len()).map_err(|_| other("host len"))?;
    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, hlen]);
    req.extend_from_slice(hb);
    req.extend_from_slice(&port.to_be_bytes());
    write_flush(stream, &req)?;
    let mut rep = [0u8; 4];
    stream.read_exact(&mut rep)?;
    if rep[0] != 0x05 || rep[1] != 0x00 {
        return Err(other("SOCKS5 CONNECT failed"));
    }
    let drain = match rep[3] {
        0x01 => 6,
        0x04 => 18,
        0x03 => {
            let mut l = [0u8; 1];
            stream.read_exact(&mut l)?;
            usize::from(l[0]) + 2
        }
        _ => return Err(other("SOCKS5 unknown atyp")),
    };
    let mut sink = [0u8; 260];
    stream.read_exact(&mut sink[..drain])
}
