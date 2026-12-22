//! Neutral network transport, post-DNS SSRF pinning, and Tor SOCKS5 bridge primitives.
//!
//! Kept strictly independent of any domain integration (such as Taskmarket or Yukon) so
//! `integration_kit`, `cloak-model-share`, `cloak-desktop`, and future packs depend only
//! on core transport safety primitives.

use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let clean = host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    matches!(clean.as_str(), "localhost" | "127.0.0.1" | "::1")
}

/// Returns true for known cloud metadata hostnames and literals that must never be contacted,
/// even when explicit loopback testing is enabled.
pub fn is_always_blocked_metadata_host(host: &str) -> bool {
    let norm = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "metadata"
            | "metadata.goog"
            | "metadata.google.internal"
            | "metadata.azure.internal"
            | "metadata.tencentyun.com"
            | "instance-data"
            | "169.254.169.254"
            | "100.100.100.200"
            | "fd00:ec2::254"
    )
}

/// Returns true only when `host` explicitly names loopback (`localhost`, `127.0.0.0/8`, or `::1`).
/// Public domain names that DNS-rebind to loopback always return `false`.
pub fn is_explicit_loopback_host(host: &str) -> bool {
    let raw = host.trim();
    if raw.ends_with('.') {
        return false;
    }
    let clean = raw.trim_start_matches('[').trim_end_matches(']');
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    clean.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Returns true when `ip` falls in any non-public, loopback, RFC 1918 private, link-local,
/// CGNAT, cloud metadata, multicast, benchmarking, documentation, tunneling (6to4 / Teredo /
/// NAT64), discard, or non-Global-Unicast IPv6 range (`GHSA-cwwp-h393-7c44`).
pub fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
                || (o[0] == 192 && o[1] == 0)
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(v4));
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xe000) != 0x2000
                || segs[0] == 0x2002
                || (segs[0] == 0x2001 && (segs[1] == 0 || segs[1] == 0x0db8))
        }
    }
}

/// Validated, post-DNS resolved socket addresses pinned for a specific hostname.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedHostAddrs {
    pub host: String,
    pub addrs: Vec<SocketAddr>,
}

/// Validates a set of post-DNS resolved `SocketAddr`s for `host` against SSRF and DNS rebinding.
/// Loopback addresses are permitted strictly when `allow_explicit_loopback` is true AND `host`
/// itself is an explicit loopback host (`localhost`, `127.0.0.1`, `::1`); public domains that
/// resolve to loopback, private, link-local, CGNAT, or metadata IPs are always rejected.
pub fn validate_resolved_socket_addrs(
    host: &str,
    addrs: &[SocketAddr],
    allow_explicit_loopback: bool,
) -> Result<Vec<SocketAddr>, String> {
    let trimmed = host.trim();
    let clean = trimmed
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty() {
        return Err("Target URL is missing a host.".into());
    }
    if is_always_blocked_metadata_host(&clean) {
        return Err(format!("Blocked connection to metadata host '{trimmed}'."));
    }
    if clean == "onion" || clean.ends_with(".onion") {
        return Err(format!(
            "Blocked direct clearnet DNS lookup for Tor .onion host '{trimmed}'."
        ));
    }
    if addrs.is_empty() {
        return Err(format!("DNS lookup returned no addresses for '{trimmed}'."));
    }
    let permit_loopback = allow_explicit_loopback && is_explicit_loopback_host(trimmed);
    let mut validated = Vec::with_capacity(addrs.len());
    for &addr in addrs {
        let ip = addr.ip();
        let allowed = if permit_loopback && ip.is_loopback() {
            true
        } else {
            !is_non_public_ip(ip)
        };
        if !allowed {
            return Err(format!(
                "Blocked connection to non-public IP {} resolved for host '{trimmed}'.",
                ip
            ));
        }
        validated.push(addr);
    }
    Ok(validated)
}

/// Resolves `host:port` (or validates an IP literal directly) and returns validated `SocketAddr`s
/// ready to pin on an outbound `reqwest::Client` via `.resolve_to_addrs(...)`.
pub async fn resolve_and_pin_host_addrs(
    host: &str,
    port: u16,
    allow_explicit_loopback: bool,
) -> Result<PinnedHostAddrs, String> {
    let trimmed = host.trim();
    let clean = trimmed.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean.parse::<IpAddr>() {
        let addrs = validate_resolved_socket_addrs(
            trimmed,
            &[SocketAddr::new(ip, port)],
            allow_explicit_loopback,
        )?;
        return Ok(PinnedHostAddrs {
            host: clean.to_string(),
            addrs,
        });
    }
    let norm_dom = clean.trim_end_matches('.').to_ascii_lowercase();
    if is_always_blocked_metadata_host(&norm_dom) {
        return Err(format!("Blocked connection to metadata host '{trimmed}'."));
    }
    if norm_dom == "onion" || norm_dom.ends_with(".onion") {
        return Err(format!(
            "Blocked direct clearnet DNS lookup for Tor .onion host '{trimmed}'."
        ));
    }
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((clean, port))
        .await
        .map_err(|e| format!("DNS resolution failed for '{trimmed}': {e}"))?
        .collect();
    let validated = validate_resolved_socket_addrs(trimmed, &resolved, allow_explicit_loopback)?;
    Ok(PinnedHostAddrs {
        host: clean.to_string(),
        addrs: validated,
    })
}

/// `reqwest::dns::Resolve` implementation that validates every resolved IP address post-DNS
/// before `hyper` dials the TCP socket, closing DNS-rebinding TOCTOU windows on pooled clients.
#[derive(Debug, Clone, Copy)]
pub struct SafePinnedDnsResolver {
    allow_explicit_loopback: bool,
}

impl SafePinnedDnsResolver {
    pub fn new(allow_explicit_loopback: bool) -> Self {
        Self {
            allow_explicit_loopback,
        }
    }
}

impl Resolve for SafePinnedDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let allow_loopback = self.allow_explicit_loopback;
        Box::pin(async move {
            let pinned = resolve_and_pin_host_addrs(&host, 0, allow_loopback)
                .await
                .map_err(|msg| {
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        msg,
                    )) as Box<dyn std::error::Error + Send + Sync>
                })?;
            let iter: Addrs = Box::new(pinned.addrs.into_iter());
            Ok(iter)
        })
    }
}

// ---- Loopback TCP -> Unix Domain Socket Bridge for macOS/Linux Bundled Tor ----

#[cfg(unix)]
pub struct UnixTorBridge {
    port: u16,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

#[cfg(unix)]
impl UnixTorBridge {
    /// Spawns a loopback-only (`127.0.0.1:0`) TCP relay forwarding raw SOCKS5 bytes to Tor's
    /// Unix domain socket (`supervisor.torSocket` on macOS or Linux `tor-socks.sock`).
    pub fn start(unix_socket_path: String) -> Result<Self, String> {
        let path = std::path::PathBuf::from(&unix_socket_path);
        if !path.exists() {
            return Err(format!(
                "Tor Unix socket '{}' does not exist",
                path.display()
            ));
        }
        let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("bind loopback Tor bridge: {e}"))?;
        let port = std_listener
            .local_addr()
            .map_err(|e| format!("bridge local_addr: {e}"))?
            .port();
        std_listener
            .set_nonblocking(true)
            .map_err(|e| format!("bridge nonblocking: {e}"))?;
        let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
                    return;
                };
                loop {
                    tokio::select! {
                        _ = &mut rx => break,
                        res = listener.accept() => {
                            let Ok((mut tcp, _)) = res else { break; };
                            let sock_path = path.clone();
                            tokio::spawn(async move {
                                if let Ok(mut unix) = tokio::net::UnixStream::connect(&sock_path).await {
                                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut unix).await;
                                }
                            });
                        }
                    }
                }
            });
        } else {
            // Synchronous fallback thread if constructed outside an active Tokio runtime.
            std::thread::spawn(move || {
                let _ = std_listener.set_nonblocking(false);
                while rx.try_recv().is_err() {
                    if let Ok((mut tcp, _)) = std_listener.accept() {
                        let sock_path = path.clone();
                        std::thread::spawn(move || {
                            if let Ok(mut unix) =
                                std::os::unix::net::UnixStream::connect(&sock_path)
                            {
                                let (Ok(mut tcp_r), Ok(mut unix_w)) =
                                    (tcp.try_clone(), unix.try_clone())
                                else {
                                    return;
                                };
                                let t = std::thread::spawn(move || {
                                    let _ = std::io::copy(&mut tcp_r, &mut unix_w);
                                });
                                let _ = std::io::copy(&mut unix, &mut tcp);
                                let _ = t.join();
                            }
                        });
                    }
                }
            });
        }
        Ok(Self {
            port,
            shutdown_tx: Some(tx),
        })
    }

    pub fn loopback_port(&self) -> u16 {
        self.port
    }
}

#[cfg(unix)]
impl Drop for UnixTorBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Shared thread-safe Tor SOCKS5 proxy resolver supporting both TCP (`socks5h://host:port`)
/// and macOS/Linux Unix domain sockets (via a lazily cached `UnixTorBridge`).
pub struct TorSocksResolver {
    raw: Mutex<Option<String>>,
    #[cfg(unix)]
    bridge: Mutex<Option<(String, UnixTorBridge)>>,
}

impl TorSocksResolver {
    pub fn new(proxy: Option<String>) -> Self {
        Self {
            raw: Mutex::new(proxy.filter(|s| !s.trim().is_empty())),
            #[cfg(unix)]
            bridge: Mutex::new(None),
        }
    }

    pub fn set(&self, proxy: Option<String>) {
        let next = proxy.filter(|s| !s.trim().is_empty());
        let changed = self
            .raw
            .lock()
            .map(|mut g| {
                let c = *g != next;
                *g = next;
                c
            })
            .unwrap_or(false);
        #[cfg(unix)]
        if changed && let Ok(mut b) = self.bridge.lock() {
            *b = None;
        }
        #[cfg(not(unix))]
        let _ = changed;
    }

    pub fn raw(&self) -> Option<String> {
        self.raw.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_configured(&self) -> bool {
        self.raw().is_some()
    }

    pub fn resolve_proxy_url(&self, missing_msg: &str) -> Result<String, String> {
        let Some(raw) = self.raw() else {
            return Err(missing_msg.into());
        };
        let trimmed = raw.trim();
        #[cfg(unix)]
        {
            let unix_path = trimmed
                .strip_prefix("unix://")
                .or_else(|| {
                    trimmed
                        .strip_prefix("socks5h://")
                        .filter(|rest| rest.starts_with('/'))
                })
                .or_else(|| {
                    trimmed
                        .strip_prefix("socks5://")
                        .filter(|rest| rest.starts_with('/'))
                })
                .or_else(|| trimmed.starts_with('/').then_some(trimmed));
            if let Some(sock_path) = unix_path {
                let mut g = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((cached, bridge)) = g.as_ref()
                    && cached == sock_path
                {
                    return Ok(format!("socks5h://127.0.0.1:{}", bridge.loopback_port()));
                }
                let bridge = UnixTorBridge::start(sock_path.to_string())
                    .map_err(|e| format!("Tor Unix socket bridge failed: {e}"))?;
                let port = bridge.loopback_port();
                *g = Some((sock_path.to_string(), bridge));
                return Ok(format!("socks5h://127.0.0.1:{port}"));
            }
        }
        Ok(if trimmed.contains("://") {
            trimmed.to_string()
        } else {
            format!("socks5h://{trimmed}")
        })
    }

    pub fn build_http_client<E>(
        &self,
        via_tor: bool,
        timeout: Duration,
        user_agent: Option<&str>,
        missing_tor_msg: &str,
        map_tor_err: impl Fn(String) -> E,
        map_build_err: impl Fn(String) -> E,
    ) -> Result<reqwest::Client, E> {
        if !via_tor {
            return crate::integration_kit::IntegrationHttp::pooled_direct(
                timeout, None, user_agent, None, None,
            )
            .map_err(|e| map_build_err(e.to_string()));
        }
        let proxy_url = self
            .resolve_proxy_url(missing_tor_msg)
            .map_err(&map_tor_err)?;
        crate::integration_kit::IntegrationHttp::tor_from_proxy_url(
            &proxy_url, timeout, None, user_agent, None, true,
        )
        .map_err(map_tor_err)
    }

    /// Builds a Tor-aware HTTP client with post-DNS IP pinning for direct connections:
    /// - When `opts.via_tor == true`, routes strictly via `socks5h://` (remote DNS through Tor,
    ///   zero local DNS lookup, zero clearnet fallback).
    /// - When `opts.via_tor == false`, resolves DNS for `url`, rejects any non-public/metadata/
    ///   rebound IP, and pins the exact validated `SocketAddr`s via `.resolve_to_addrs(...)`
    ///   plus `SafePinnedDnsResolver`.
    pub async fn build_pinned_http_client_for_url<E>(
        &self,
        url: &reqwest::Url,
        opts: PinnedHttpClientOptions<'_>,
        map_tor_err: impl Fn(String) -> E,
        map_build_err: impl Fn(String) -> E,
    ) -> Result<reqwest::Client, E> {
        crate::integration_kit::IntegrationHttp::pinned_or_tor_for_url(
            self,
            url,
            opts,
            map_tor_err,
            map_build_err,
        )
        .await
    }
}

/// Configuration options for `TorSocksResolver::build_pinned_http_client_for_url`.
#[derive(Debug, Clone, Copy)]
pub struct PinnedHttpClientOptions<'a> {
    pub via_tor: bool,
    pub allow_explicit_loopback: bool,
    pub timeout: Duration,
    pub user_agent: Option<&'a str>,
    pub missing_tor_msg: &'a str,
}

pub(crate) fn isolate_socks5_url(raw: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(raw).map_err(|e| format!("invalid Tor proxy URL: {e}"))?;
    if !matches!(parsed.scheme(), "socks5h" | "socks5") {
        return Err("Tor proxy URL must use socks5h://".to_string());
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "::1" | "[::1]" | "localhost") {
        return Err("Tor SOCKS5 proxy must be loopback-only".to_string());
    }
    let rest = raw
        .strip_prefix("socks5h://")
        .or_else(|| raw.strip_prefix("socks5://"))
        .unwrap();
    if rest.contains('@') {
        return Ok(format!("socks5h://{rest}"));
    }
    let mut cred = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut cred);
    Ok(format!(
        "socks5h://{}:{}@{rest}",
        hex::encode(&cred[..12]),
        hex::encode(&cred[12..])
    ))
}
