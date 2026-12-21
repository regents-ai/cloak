//! Read-only Nostr subscriptions over a pinned public connection or Cloak Tor.

use std::io::{self, Error};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json, value::RawValue};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout};
use tokio_rustls::TlsConnector;
use tokio_socks::tcp::Socks5Stream;
use url::{Position, Url};

use crate::nostrface::{
    Catalog, NostrFaceCatalogResponse, persist_verified_nostrface_catalog, verify_catalog,
};
use crate::openface::{
    ControlPlaneContext, OpenFaceError, check_control_plane_policy, is_valid_tor_v3_onion_host,
    validate_control_plane_base_url,
};
use crate::serverless::{
    NOSTRFACE_OFFICIAL_PUBKEY_HEX, NostrEventRaw, VerifiedNostrFaceEvent, is_hex,
};

pub const NOSTRFACE_DEFAULT_RELAYS: &[&str] = &[
    "wss://relay.nostrface.co",
    "wss://relay2.nostrface.co",
    "wss://relay3.nostrface.co",
];
pub const NOSTRFACE_TOR_ONION_RELAYS: &[&str] =
    &["ws://nostrfacer765mwwdv5rktad4zxdbs33x3d2bbnxpkd4juk4f6v5ityd.onion"];

const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_WS_TOTAL_BYTES: usize = 32 * 1024 * 1024;

pub fn validate_nostr_relay_url(raw: &str, via_tor: bool) -> Result<Url, OpenFaceError> {
    let url = Url::parse(raw).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let invalid = || {
        OpenFaceError::InvalidMirror(
            "Use a public wss:// relay or a v3 .onion relay through Tor.".into(),
        )
    };
    let host = url.domain().ok_or_else(invalid)?;
    let authority = raw
        .split_once("://")
        .ok_or_else(invalid)?
        .1
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if !matches!(url.scheme(), "ws" | "wss")
        || authority.contains('@')
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(invalid());
    }
    if host.trim_end_matches('.').ends_with(".onion") {
        if !via_tor || !is_valid_tor_v3_onion_host(host) {
            return Err(invalid());
        }
    } else {
        if url.scheme() != "wss" {
            return Err(invalid());
        }
        let origin = format!("https://{host}");
        validate_control_plane_base_url(Some(&origin), &origin, via_tor, false, "Nostr relay")?;
    }
    Ok(url)
}

fn network(err: impl ToString) -> OpenFaceError {
    OpenFaceError::Network(err.to_string())
}

async fn query_relay(
    url: &Url,
    request: &Value,
    sub: &str,
    limit: usize,
    ctx: ControlPlaneContext<'_>,
) -> Result<Catalog, OpenFaceError> {
    let host = url.domain().ok_or_else(|| network("Missing relay host."))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| network("Missing relay port."))?;
    let tcp = if ctx.via_tor {
        let resolver = cloak_core::TorSocksResolver::new(ctx.tor_socks_proxy.map(str::to_owned));
        let message = "Cloak Tor is not running. Start Tor before querying .onion or Tor-routed Nostr relays.";
        let proxy = resolver
            .resolve_proxy_url(message)
            .map_err(OpenFaceError::PolicyDenied)?;
        let addr = proxy
            .strip_prefix("socks5h://")
            .and_then(|s| {
                let addr = s.trim_end_matches('/');
                if let Some(port) = addr.strip_prefix("localhost:") {
                    Some(SocketAddr::from(([127, 0, 0, 1], port.parse().ok()?)))
                } else {
                    addr.parse::<SocketAddr>().ok()
                }
            })
            .filter(|addr| addr.ip().is_loopback() && addr.port() != 0)
            .ok_or_else(|| {
                OpenFaceError::PolicyDenied("Cloak Tor requires a local SOCKS5 proxy.".into())
            })?;
        Socks5Stream::connect(addr, (host, port))
            .await
            .map_err(network)?
            .into_inner()
    } else {
        let pinned = cloak_core::resolve_and_pin_host_addrs(host, port, false)
            .await
            .map_err(network)?;
        TcpStream::connect(pinned.addrs.as_slice())
            .await
            .map_err(network)?
    };
    if url.scheme() == "ws" {
        return subscribe(tcp, url, request, sub, limit)
            .await
            .map_err(network);
    }
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(
        #[allow(deprecated)]
        rustls::crypto::ring::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .map_err(network)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let name = rustls_pki_types::ServerName::try_from(host.to_string()).map_err(network)?;
    let tls = TlsConnector::from(std::sync::Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(network)?;
    subscribe(tls, url, request, sub, limit)
        .await
        .map_err(network)
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::other("Unable to generate a WebSocket nonce."))?;
    Ok(bytes)
}

async fn upgrade<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    url: &Url,
) -> io::Result<()> {
    let key = STANDARD.encode(random::<16>()?);
    let target = &url[Position::BeforePath..Position::AfterQuery];
    let host = &url[Position::BeforeHost..Position::AfterPort];
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nUser-Agent: RegentsCloak-Swarm/0.12\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() == 16 * 1024 {
            return Err(Error::other("Relay response headers exceeded 16 KiB."));
        }
        bytes.push(stream.read_u8().await?);
    }
    let challenge = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let expected = STANDARD.encode(digest::digest(
        &digest::SHA1_FOR_LEGACY_USE_ONLY,
        challenge.as_bytes(),
    ));
    let mut lines = std::str::from_utf8(&bytes).map_err(Error::other)?.lines();
    let mut status = lines.next().unwrap_or_default().split_ascii_whitespace();
    let rejected = || Error::other("The relay did not accept the WebSocket connection.");
    if status.next() != Some("HTTP/1.1") || status.next() != Some("101") {
        return Err(rejected());
    }
    let (mut upgrade, mut connection, mut accept) = (false, false, false);
    for line in lines.filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').ok_or_else(rejected)?;
        match name.to_ascii_lowercase().as_str() {
            "upgrade" => upgrade = value.trim().eq_ignore_ascii_case("websocket"),
            "connection" => {
                connection |= value
                    .split(',')
                    .any(|s| s.trim().eq_ignore_ascii_case("upgrade"))
            }
            "sec-websocket-accept" if !accept && value.trim() == expected => accept = true,
            "sec-websocket-accept" | "sec-websocket-extensions" | "sec-websocket-protocol" => {
                return Err(rejected());
            }
            _ => {}
        }
    }
    if !(upgrade && connection && accept) {
        return Err(rejected());
    }
    Ok(())
}

async fn send_frame(
    stream: &mut (impl AsyncWrite + Unpin),
    opcode: u8,
    data: &[u8],
) -> io::Result<()> {
    let mut frame = vec![0x80 | opcode];
    match data.len() {
        n @ 0..=125 => frame.push(0x80 | n as u8),
        n @ 126..=65535 => {
            frame.push(0xfe);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(0xff);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    let mask = random::<4>()?;
    frame.extend_from_slice(&mask);
    frame.extend(data.iter().enumerate().map(|(i, byte)| byte ^ mask[i % 4]));
    stream.write_all(&frame).await?;
    stream.flush().await
}

async fn read_message<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    remaining: &mut usize,
) -> io::Result<Vec<u8>> {
    let mut message = Vec::new();
    let mut fragmented = false;
    loop {
        let first = stream.read_u8().await?;
        let second = stream.read_u8().await?;
        let fin = first & 0x80 != 0;
        let opcode = first & 0xf;
        let invalid = || Error::other("Invalid WebSocket frame from the relay.");
        if first & 0x70 != 0 || second & 0x80 != 0 || (opcode >= 8 && (!fin || second > 125)) {
            return Err(invalid());
        }
        let (len, header) = match second {
            126 => (u64::from(stream.read_u16().await?), 4),
            127 => (stream.read_u64().await?, 10),
            n => (u64::from(n), 2),
        };
        if (second == 126 && len < 126) || (second == 127 && len <= 65535) {
            return Err(invalid());
        }
        if len > MAX_WS_FRAME_BYTES as u64 || len as usize + header > *remaining {
            return Err(Error::other(
                "The relay exceeded the WebSocket download limit.",
            ));
        }
        let len = len as usize;
        *remaining -= len + header;
        match opcode {
            0 | 1 if (opcode == 0) == fragmented => {
                let start = message.len();
                message.resize(start + len, 0);
                stream.read_exact(&mut message[start..]).await?;
                if fin {
                    return Ok(message);
                }
                fragmented = true;
            }
            8..=10 => {
                let mut payload = [0; 125];
                stream.read_exact(&mut payload[..len]).await?;
                if opcode == 8 {
                    send_frame(stream, 8, &[]).await?;
                    return Err(Error::other(
                        "The relay closed before completing the query.",
                    ));
                }
                if opcode == 9 {
                    send_frame(stream, 10, &payload[..len]).await?;
                }
            }
            _ => return Err(invalid()),
        }
    }
}

async fn subscribe<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    url: &Url,
    request: &Value,
    sub: &str,
    limit: usize,
) -> io::Result<Catalog> {
    let mut stream = BufReader::new(stream);
    upgrade(&mut stream, url).await?;
    send_frame(&mut stream, 1, request.to_string().as_bytes()).await?;
    let mut remaining = MAX_WS_TOTAL_BYTES;
    let mut catalog = Catalog::default();
    while catalog.models.len() < limit
        && catalog.models.len() + catalog.health.len() < limit.saturating_mul(2).saturating_add(16)
    {
        let bytes = read_message(&mut stream, &mut remaining).await?;
        let fields: Vec<&RawValue> = serde_json::from_slice(&bytes).map_err(Error::other)?;
        let [kind, id, rest @ ..] = &fields[..] else {
            continue;
        };
        if serde_json::from_str::<&str>(id.get()).ok() != Some(sub) {
            continue;
        }
        match kind.get() {
            "\"EOSE\"" | "\"CLOSED\"" => break,
            "\"EVENT\"" if rest.len() == 1 => {
                let Ok(event) = serde_json::from_str::<NostrEventRaw>(rest[0].get()) else {
                    continue;
                };
                match event.kind {
                    2003 => catalog.models.push(event),
                    2005 => catalog.health.push(event),
                    _ => continue,
                }
            }
            _ => {}
        }
    }
    send_frame(&mut stream, 1, json!(["CLOSE", sub]).to_string().as_bytes()).await?;
    catalog.generated_at = Utc::now().timestamp();
    Ok(catalog)
}

async fn fetch_verified(
    data_dir: Option<&Path>,
    relays: Option<&[String]>,
    limit: usize,
    target: Option<&str>,
    ctx: ControlPlaneContext<'_>,
) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        ctx.via_tor,
        "Nostr relay access",
    )?;
    let defaults = if ctx.via_tor {
        NOSTRFACE_TOR_ONION_RELAYS
    } else {
        NOSTRFACE_DEFAULT_RELAYS
    };
    let relays: Vec<&str> = relays.map_or_else(
        || defaults.to_vec(),
        |list| list.iter().map(String::as_str).collect(),
    );
    let sub = uuid::Uuid::new_v4().simple().to_string();
    let mut models_filter =
        json!({"kinds": [2003], "authors": [NOSTRFACE_OFFICIAL_PUBKEY_HEX], "limit": limit});
    let mut health_filter =
        json!({"kinds": [2005], "authors": [NOSTRFACE_OFFICIAL_PUBKEY_HEX], "limit": limit});
    let hash = target.filter(|s| is_hex(s, 64));
    let request = if let Some(hash) = hash {
        // The signed index also uses x for v1 and i for the BEP-52 multihash.
        let mut by_tag = models_filter.clone();
        models_filter["#x"] = json!([hash]);
        by_tag["#i"] = json!([format!("btmh:1220{hash}")]);
        health_filter["#x"] = json!([hash]);
        json!(["REQ", sub, models_filter, by_tag, health_filter])
    } else {
        json!(["REQ", sub, models_filter, health_filter])
    };
    let deadline = Instant::now() + Duration::from_secs(if ctx.via_tor { 60 } else { 35 });
    let mut last_error =
        network("No verified NostrFace listing was found on the requested relays.");
    for (i, raw) in relays.iter().copied().enumerate() {
        let url = match validate_nostr_relay_url(raw, ctx.via_tor) {
            Ok(url) => url,
            Err(e) => {
                last_error = e;
                continue;
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        let budget = remaining / u32::try_from(relays.len() - i).unwrap_or(u32::MAX);
        let query = query_relay(&url, &request, &sub, limit, ctx);
        match timeout(budget, query).await {
            Ok(Ok(catalog)) => {
                let mut response = verify_catalog(catalog, data_dir, raw.to_string(), ctx.via_tor);
                if let Some(value) = target {
                    response.entries.retain(|e| {
                        if hash.is_some() {
                            e.event.infohash_v2.eq_ignore_ascii_case(value)
                        } else {
                            e.event.repo_id.eq_ignore_ascii_case(value)
                        }
                    });
                }
                if !response.entries.is_empty() {
                    return Ok(response);
                }
            }
            Ok(Err(e @ OpenFaceError::PolicyDenied(_))) => return Err(e),
            Ok(Err(e)) => last_error = e,
            Err(_) => last_error = network("Nostr relay query timed out."),
        }
    }
    Err(last_error)
}

pub async fn fetch_nostrface_catalog_from_relays(
    data_dir: Option<&Path>,
    relays: Option<&[String]>,
    limit: usize,
    ctx: ControlPlaneContext<'_>,
) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
    let response = fetch_verified(data_dir, relays, limit, None, ctx).await?;
    if limit >= 100
        && let Some(dir) = data_dir
    {
        persist_verified_nostrface_catalog(dir, &response, None, None);
    }
    Ok(response)
}

pub async fn fetch_nostrface_event_from_relays(
    repo_or_btmh: &str,
    relays: Option<&[String]>,
    ctx: ControlPlaneContext<'_>,
) -> Result<VerifiedNostrFaceEvent, OpenFaceError> {
    let target = repo_or_btmh.trim().to_ascii_lowercase();
    let catalog = fetch_verified(None, relays, 400, Some(&target), ctx).await?;
    catalog
        .entries
        .into_iter()
        .map(|e| e.event)
        .max_by_key(|e| e.created_at)
        .ok_or_else(|| network("No matching verified NostrFace listing was found."))
}
