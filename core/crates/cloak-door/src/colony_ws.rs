//! Minimal, zero-extra-dependency pure-Rust RFC 6455 WebSocket client (`wss://` via `rustls` +
//! `webpki-roots`, and strict loopback `ws://127.0.0.1` / `ws://localhost`) for Antseed Colony.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rand::RngCore as _;
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};
use std::io::{self, Read as _, Write as _};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_WS_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;

static COLONY_WS_TLS_CONFIG: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .expect("rustls protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(cfg)
});

#[derive(Debug, Clone)]
pub enum ColonyWsEvent {
    Text(String),
    Pong,
    Closed(String),
}

enum OutboundFrame {
    Text(String),
    Ping,
    Close,
}

#[derive(Clone)]
pub struct ColonyWsSender {
    tx: mpsc::UnboundedSender<OutboundFrame>,
}

impl ColonyWsSender {
    fn send(&self, frame: OutboundFrame) -> Result<(), String> {
        self.tx
            .send(frame)
            .map_err(|_| "WebSocket connection closed".to_owned())
    }
    pub fn send_text(&self, text: String) -> Result<(), String> {
        self.send(OutboundFrame::Text(text))
    }
    pub fn send_ping(&self) -> Result<(), String> {
        self.send(OutboundFrame::Ping)
    }
    pub fn close(&self) {
        let _ = self.tx.send(OutboundFrame::Close);
    }
}

pub struct ColonyWsConnection {
    pub sender: ColonyWsSender,
    pub events: mpsc::Receiver<ColonyWsEvent>,
    task: tokio::task::JoinHandle<()>,
}

impl ColonyWsConnection {
    pub fn abort(self) {
        self.sender.close();
        self.task.abort();
    }
}

enum TransportStream {
    Plain(TcpStream),
    Tls {
        tcp: TcpStream,
        tls: Box<ClientConnection>,
    },
}

impl TransportStream {
    async fn connect(url: &url::Url, connect_timeout: Duration) -> Result<Self, String> {
        let host = url
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "Missing host in WebSocket URL".to_owned())?;
        let is_tls = match url.scheme() {
            "wss" => true,
            "ws" if cloak_core::colony_e2e::is_loopback_host(host) => false,
            _ => {
                return Err(
                    "Only public wss:// or loopback ws:// WebSocket URLs are permitted.".into(),
                );
            }
        };
        let port = url.port().unwrap_or(if is_tls { 443 } else { 80 });
        let allow_loopback = cloak_core::net_transport::is_explicit_loopback_host(host);
        let pinned =
            cloak_core::net_transport::resolve_and_pin_host_addrs(host, port, allow_loopback)
                .await?;
        let tcp =
            tokio::time::timeout(connect_timeout, TcpStream::connect(pinned.addrs.as_slice()))
                .await
                .map_err(|_| format!("Timed out connecting to {host}:{port}"))?
                .map_err(|e| format!("TCP connect to {host}:{port} failed: {e}"))?;
        let _ = tcp.set_nodelay(true);
        if !is_tls {
            return Ok(Self::Plain(tcp));
        }
        let server_name = ServerName::try_from(host.to_owned())
            .map_err(|_| format!("Invalid TLS server name: {host}"))?;
        let tls = ClientConnection::new(Arc::clone(&COLONY_WS_TLS_CONFIG), server_name)
            .map_err(|e| format!("TLS init failed: {e}"))?;
        let mut s = Self::Tls {
            tcp,
            tls: Box::new(tls),
        };
        tokio::time::timeout(connect_timeout, s.complete_tls_handshake())
            .await
            .map_err(|_| "TLS handshake timed out".to_owned())??;
        Ok(s)
    }

    async fn flush_tls_writes(tcp: &mut TcpStream, tls: &mut ClientConnection) -> io::Result<()> {
        while tls.wants_write() {
            let mut out = Vec::new();
            tls.write_tls(&mut out)?;
            if !out.is_empty() {
                tcp.write_all(&out).await?;
            }
        }
        Ok(())
    }

    async fn read_tls_step(tcp: &mut TcpStream, tls: &mut ClientConnection) -> io::Result<usize> {
        let mut buf = [0u8; 8192];
        let n = tcp.read(&mut buf).await?;
        if n == 0 {
            return Ok(0);
        }
        let mut slice = &buf[..n];
        while !slice.is_empty() {
            if tls.read_tls(&mut slice)? == 0 {
                break;
            }
            tls.process_new_packets()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        }
        Ok(n)
    }

    async fn complete_tls_handshake(&mut self) -> Result<(), String> {
        let Self::Tls { tcp, tls } = self else {
            return Ok(());
        };
        while tls.is_handshaking() {
            Self::flush_tls_writes(tcp, tls)
                .await
                .map_err(|e| format!("TLS write failed: {e}"))?;
            if tls.wants_read() {
                let n = Self::read_tls_step(tcp, tls)
                    .await
                    .map_err(|e| format!("TLS handshake failed: {e}"))?;
                if n == 0 && tls.is_handshaking() {
                    return Err("Peer closed during TLS handshake".into());
                }
            }
        }
        Self::flush_tls_writes(tcp, tls)
            .await
            .map_err(|e| format!("TLS finalize failed: {e}"))
    }

    async fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        match self {
            Self::Plain(tcp) => tcp.write_all(data).await,
            Self::Tls { tcp, tls } => {
                tls.writer().write_all(data)?;
                Self::flush_tls_writes(tcp, tls).await
            }
        }
    }

    async fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        self.write_all(&build_client_frame(opcode, payload)).await
    }

    async fn read_some(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.read(out).await,
            Self::Tls { tcp, tls } => loop {
                match tls.reader().read(out) {
                    Ok(n) => return Ok(n),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        Self::flush_tls_writes(tcp, tls).await?;
                        if Self::read_tls_step(tcp, tls).await? == 0 {
                            return Ok(0);
                        }
                    }
                    Err(e) => return Err(e),
                }
            },
        }
    }
}

fn build_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut mask = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut mask);
    let len = payload.len();
    let mut frame = Vec::with_capacity(14 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, &b)| b ^ mask[i & 3]));
    frame
}

enum ParsedFrame {
    NeedMore,
    Frame {
        fin: bool,
        opcode: u8,
        payload: Vec<u8>,
        consumed: usize,
    },
    Error(String),
}

fn try_parse_server_frame(buf: &[u8]) -> ParsedFrame {
    if buf.len() < 2 {
        return ParsedFrame::NeedMore;
    }
    let (fin, opcode, masked, len7) = (
        (buf[0] & 0x80) != 0,
        buf[0] & 0x0f,
        (buf[1] & 0x80) != 0,
        (buf[1] & 0x7f) as usize,
    );
    let (payload_len, mut offset) = match len7 {
        0..=125 => (len7, 2usize),
        126 => {
            if buf.len() < 4 {
                return ParsedFrame::NeedMore;
            }
            (u16::from_be_bytes([buf[2], buf[3]]) as usize, 4usize)
        }
        _ => {
            if buf.len() < 10 {
                return ParsedFrame::NeedMore;
            }
            let len64 = u64::from_be_bytes(buf[2..10].try_into().unwrap_or([0; 8]));
            if len64 > MAX_WS_FRAME_BYTES as u64 {
                return ParsedFrame::Error("Incoming WebSocket frame exceeds 16 MiB limit".into());
            }
            (len64 as usize, 10usize)
        }
    };
    if payload_len > MAX_WS_FRAME_BYTES {
        return ParsedFrame::Error("Incoming WebSocket frame exceeds 16 MiB limit".into());
    }
    let mask = if masked {
        if buf.len() < offset + 4 {
            return ParsedFrame::NeedMore;
        }
        let m = [
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ];
        offset += 4;
        Some(m)
    } else {
        None
    };
    if buf.len() < offset + payload_len {
        return ParsedFrame::NeedMore;
    }
    let mut payload = buf[offset..offset + payload_len].to_vec();
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }
    ParsedFrame::Frame {
        fin,
        opcode,
        payload,
        consumed: offset + payload_len,
    }
}

async fn emit_text(ev_tx: &mpsc::Sender<ColonyWsEvent>, bytes: Vec<u8>) -> bool {
    match String::from_utf8(bytes) {
        Ok(text) => ev_tx.send(ColonyWsEvent::Text(text)).await.is_ok(),
        Err(_) => true,
    }
}

/// Connects to an Antseed Colony WebSocket endpoint (`wss://` or loopback `ws://`) and spawns
/// a single cancellable I/O task handling RFC 6455 framing, ping/pong, and fragmentation.
pub async fn connect_colony_ws(
    raw_url: &str,
    connect_timeout: Duration,
) -> Result<ColonyWsConnection, String> {
    let url = url::Url::parse(raw_url.trim())
        .map_err(|_| "Invalid Colony pool WebSocket URL".to_owned())?;
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Pool URL is missing host".to_owned())?;
    let host_header = url
        .port()
        .map_or_else(|| host.to_owned(), |p| format!("{host}:{p}"));
    let path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    let mut stream = TransportStream::connect(&url, connect_timeout).await?;
    let mut key_raw = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut key_raw);
    let key_b64 = BASE64.encode(key_raw);
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key_b64}\r\nSec-WebSocket-Version: 13\r\nUser-Agent: regents-cloak/0.12\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("WebSocket upgrade write failed: {e}"))?;
    let mut rx_buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = tokio::time::timeout(connect_timeout, async {
        loop {
            if let Some(pos) = rx_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok::<usize, String>(pos + 4);
            }
            if rx_buf.len() >= MAX_HTTP_HEADER_BYTES {
                return Err("WebSocket upgrade response headers too large".into());
            }
            let n = stream
                .read_some(&mut chunk)
                .await
                .map_err(|e| format!("WebSocket upgrade read failed: {e}"))?;
            if n == 0 {
                return Err("Pool closed connection during WebSocket upgrade".into());
            }
            rx_buf.extend_from_slice(&chunk[..n]);
        }
    })
    .await
    .map_err(|_| "Timed out waiting for WebSocket upgrade".to_owned())??;
    let header_str = String::from_utf8_lossy(&rx_buf[..header_end]);
    let mut lines = header_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    if !status_line.contains(" 101 ") {
        return Err(format!("Pool rejected WebSocket upgrade: {status_line}"));
    }
    let expected = BASE64.encode(
        digest(
            &SHA1_FOR_LEGACY_USE_ONLY,
            format!("{key_b64}{WS_GUID}").as_bytes(),
        )
        .as_ref(),
    );
    let accept_ok = lines.any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected
        })
    });
    if !accept_ok {
        return Err("Pool WebSocket upgrade failed Sec-WebSocket-Accept verification".into());
    }
    rx_buf.drain(..header_end);
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<OutboundFrame>();
    let (ev_tx, ev_rx) = mpsc::channel::<ColonyWsEvent>(128);
    let task = tokio::spawn(async move {
        let (mut read_tmp, mut frag_buf, mut in_text_frag) = ([0u8; 8192], Vec::new(), false);
        let close_reason: Option<String> = 'io: loop {
            let mut processed_any = false;
            loop {
                match try_parse_server_frame(&rx_buf) {
                    ParsedFrame::NeedMore => break,
                    ParsedFrame::Error(msg) => break 'io Some(msg),
                    ParsedFrame::Frame {
                        fin,
                        opcode,
                        payload,
                        consumed,
                    } => {
                        rx_buf.drain(..consumed);
                        processed_any = true;
                        match opcode {
                            0x1 if fin && !in_text_frag => {
                                if !emit_text(&ev_tx, payload).await {
                                    break 'io None;
                                }
                            }
                            0x1 => {
                                frag_buf = payload;
                                in_text_frag = true;
                            }
                            0x0 if in_text_frag => {
                                if frag_buf.len().saturating_add(payload.len()) > MAX_WS_FRAME_BYTES
                                {
                                    break 'io Some("Fragmented frame exceeded 16 MiB".into());
                                }
                                frag_buf.extend_from_slice(&payload);
                                if fin {
                                    in_text_frag = false;
                                    if !emit_text(&ev_tx, std::mem::take(&mut frag_buf)).await {
                                        break 'io None;
                                    }
                                }
                            }
                            0x9 => {
                                if stream.send_frame(0xA, &payload).await.is_err() {
                                    break 'io Some("Pong write failed".into());
                                }
                            }
                            0xA => {
                                let _ = ev_tx.try_send(ColonyWsEvent::Pong);
                            }
                            0x8 => {
                                let _ = stream.send_frame(0x8, &[]).await;
                                break 'io Some("Pool closed WebSocket".into());
                            }
                            _ => {}
                        }
                    }
                }
            }
            if processed_any {
                continue;
            }
            tokio::select! {
                out = out_rx.recv() => match out {
                    Some(OutboundFrame::Text(txt)) => if let Err(e) = stream.send_frame(0x1, txt.as_bytes()).await {
                        break Some(format!("WebSocket send error: {e}"));
                    },
                    Some(OutboundFrame::Ping) => if let Err(e) = stream.send_frame(0x9, &[]).await {
                        break Some(format!("WebSocket ping error: {e}"));
                    },
                    Some(OutboundFrame::Close) | None => {
                        let _ = stream.send_frame(0x8, &[]).await;
                        break Some("Closed locally".to_owned());
                    }
                },
                read_res = stream.read_some(&mut read_tmp) => match read_res {
                    Ok(0) => break Some("Pool closed connection".to_owned()),
                    Ok(n) => {
                        if rx_buf.len().saturating_add(n) > MAX_WS_FRAME_BYTES + 64 * 1024 {
                            break Some("Incoming WebSocket buffer exceeded 16 MiB limit".into());
                        }
                        rx_buf.extend_from_slice(&read_tmp[..n]);
                    }
                    Err(e) => break Some(format!("WebSocket read error: {e}")),
                },
            }
        };
        if let Some(reason) = close_reason {
            let _ = ev_tx.send(ColonyWsEvent::Closed(reason)).await;
        }
    });
    Ok(ColonyWsConnection {
        sender: ColonyWsSender { tx: out_tx },
        events: ev_rx,
        task,
    })
}
