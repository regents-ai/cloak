//! Network transport for NEAR AI Cloud, Phala and Intel DCAP/ITA: SOCKS5-over-Tor or
//! direct TCP, TLS 1.3 with hybrid ML-KEM preference, SPKI pinning, and HTTP/1.1.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use der::{Decode, Encode};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

use crate::{Collateral, Proxy, QuoteCollateralV3, Route, SocksAddr};

pub(crate) const NEAR: &str = "cloud-api.near.ai";
const INTEL_API: &str = "api.trustedservices.intel.com";
const INTEL_CERTS: &str = "certificates.trustedservices.intel.com";
const ITA_PORTAL: &str = "portal.trustauthority.intel.com";
const REPORT_LIMIT: usize = 4 << 20;
const MODELS_LIMIT: usize = 2 << 20;
const INTEL_LIMIT: usize = 1 << 20;
const HEAD_LIMIT: usize = 64 << 10;
const STEP: Duration = Duration::from_secs(60);
pub(crate) const PATHS: u32 = 3;
const TOKEN_ASKS: u32 = 3;
const USER_AGENT: &str = "curl/8.7.1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsSession {
    pub protocol: String,
    pub cipher_suite: String,
    pub key_exchange: String,
}

impl TlsSession {
    pub fn is_hybrid_pqc(&self) -> bool {
        self.key_exchange.to_ascii_uppercase().contains("MLKEM")
    }
}

#[derive(Clone, Debug)]
pub struct Fetched {
    pub report: Vec<u8>,
    pub nonce: [u8; 32],
    pub spki_sha256: [u8; 32],
    pub tls: TlsSession,
}

#[derive(Debug)]
pub enum FetchError {
    Connect(String),
    Busy { retry_after: Option<u64> },
    Status { host: &'static str, code: u16, detail: String },
    Malformed(String),
    Compressed,
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Connect(d) => write!(f, "could not connect: {d}"),
            FetchError::Busy { retry_after: Some(s) } => write!(f, "the gateway is busy and asks again in {s} s"),
            FetchError::Busy { retry_after: None } => write!(f, "the gateway is busy"),
            FetchError::Status { host, code, detail } => write!(f, "{host} answered {code}: {detail}"),
            FetchError::Malformed(d) => write!(f, "unexpected answer: {d}"),
            FetchError::Compressed => write!(f, "unexpected answer: a compressed body"),
        }
    }
}
impl std::error::Error for FetchError {}
impl From<io::Error> for FetchError {
    fn from(error: io::Error) -> Self { FetchError::Connect(error.to_string()) }
}

pub(crate) fn check_pq(tls: &TlsSession, require_pq: bool) -> Result<(), FetchError> {
    if require_pq && !tls.is_hybrid_pqc() {
        return Err(FetchError::Connect(format!(
            "strict post-quantum TLS required, but gateway negotiated classical key exchange '{}' ({})",
            tls.key_exchange, tls.protocol
        )));
    }
    Ok(())
}

pub(crate) fn connect_with_policy(
    route: &Route,
    host: &str,
    roots: &RootCertStore,
    require_pq: bool,
) -> Result<(Tls, [u8; 32], TlsSession), FetchError> {
    let (tls, spki, session) = connect(route, host, roots)?;
    check_pq(&session, require_pq)?;
    Ok((tls, spki, session))
}

pub(crate) fn check_status(host: &'static str, answer: Answer, map_429_busy: bool) -> Result<Answer, FetchError> {
    match answer.status {
        200 => Ok(answer),
        429 if map_429_busy => Err(FetchError::Busy {
            retry_after: answer.header("retry-after").and_then(|v| v.trim().parse().ok()),
        }),
        code => Err(FetchError::Status { host, code, detail: answer.detail() }),
    }
}

pub(crate) fn retry_tor_get<T>(
    route: &Route,
    tag: &str,
    max_attempts: u32,
    mut op: impl FnMut(&Route) -> Result<T, FetchError>,
) -> Result<T, FetchError> {
    let mut attempt = 1;
    loop {
        let user_buf;
        let attempt_route = match route {
            Route::Direct => *route,
            Route::Tor(proxy) => {
                user_buf = if attempt == 1 { proxy.user.to_owned() } else { format!("{}-{tag}-{attempt}", proxy.user) };
                Route::Tor(Proxy { user: &user_buf, ..*proxy })
            }
        };
        match op(&attempt_route) {
            Ok(v) => return Ok(v),
            Err(FetchError::Status { code, .. })
                if attempt < max_attempts && matches!(code, 403 | 429 | 502 | 503 | 504) => attempt += 1,
            Err(FetchError::Malformed(_) | FetchError::Compressed) if attempt < max_attempts => attempt += 1,
            Err(err) => return Err(err),
        }
    }
}

pub fn fetch_report(route: &Route, model: &str) -> Result<Fetched, FetchError> {
    fetch_report_with_policy(route, model, &mozilla(), false)
}

pub(crate) fn fetch_report_with_policy(
    route: &Route,
    model: &str,
    roots: &RootCertStore,
    require_pq: bool,
) -> Result<Fetched, FetchError> {
    let nonce = crate::random().ok_or_else(|| FetchError::Connect("no randomness for the nonce".into()))?;
    let (mut tls, spki_sha256, tls_session) = connect_with_policy(route, NEAR, roots, require_pq)?;
    let path = format!(
        "/v1/attestation/report?model={}&provider=near&signing_algo=ed25519&include_tls_fingerprint=true&nonce={}",
        percent_encode(model), hex::encode(nonce)
    );
    let answer = request(&mut tls, "GET", NEAR, &path, &[("Accept", "application/json"), ("x-no-aliasing", "true")], None, REPORT_LIMIT)?;
    let answer = check_status(NEAR, answer, true)?;
    Ok(Fetched { report: answer.body, nonce, spki_sha256, tls: tls_session })
}

pub fn fetch_models(route: &Route, require_pq: bool) -> Result<Vec<u8>, FetchError> {
    fetch_models_with_roots(route, &mozilla(), require_pq)
}

pub(crate) fn fetch_models_with_roots(route: &Route, roots: &RootCertStore, require_pq: bool) -> Result<Vec<u8>, FetchError> {
    let max = match route { Route::Direct => 1, Route::Tor(_) => PATHS };
    retry_tor_get(route, "models", max, |r| {
        let (mut tls, _, _) = connect_with_policy(r, NEAR, roots, require_pq)?;
        let ans = request(&mut tls, "GET", NEAR, "/v1/models", &[("Accept", "application/json")], None, MODELS_LIMIT)?;
        Ok(check_status(NEAR, ans, true)?.body)
    })
}

pub fn fetch_collateral(route: &Route, report: &[u8]) -> Result<Vec<Collateral>, FetchError> {
    fetch_families(route, families(report)?)
}

pub(crate) fn fetch_families(route: &Route, families: BTreeSet<(String, String)>) -> Result<Vec<Collateral>, FetchError> {
    families.into_iter().map(|(fmspc, ca)| family_collateral(route, fmspc, ca)).collect()
}

pub(crate) fn families(report: &[u8]) -> Result<BTreeSet<(String, String)>, FetchError> {
    crate::verify::quotes(report)
        .map_err(|r| FetchError::Malformed(r.to_string()))?
        .iter()
        .map(|q| crate::verify::family(q).map_err(FetchError::Malformed))
        .collect()
}

fn family_collateral(route: &Route, fmspc: String, ca: String) -> Result<Collateral, FetchError> {
    let pck = get(route, INTEL_API, &format!("/sgx/certification/v4/pckcrl?ca={ca}&encoding=der"), &[], INTEL_LIMIT)?;
    let tcb = get(route, INTEL_API, &format!("/tdx/certification/v4/tcb?fmspc={fmspc}&update=standard"), &[], INTEL_LIMIT)?;
    let qe = get(route, INTEL_API, "/tdx/certification/v4/qe/identity?update=standard", &[], INTEL_LIMIT)?;
    let root = get(route, INTEL_CERTS, "/IntelSGXRootCA.der", &[], INTEL_LIMIT)?;
    let (tcb_info, tcb_info_signature) = signed(&tcb.body, "tcbInfo")?;
    let (qe_identity, qe_identity_signature) = signed(&qe.body, "enclaveIdentity")?;
    Ok(Collateral {
        fmspc,
        ca,
        intel: QuoteCollateralV3 {
            pck_crl_issuer_chain: pck.chain("sgx-pck-crl-issuer-chain")?,
            root_ca_crl: root.body,
            pck_crl: pck.body,
            tcb_info_issuer_chain: tcb.chain("tcb-info-issuer-chain")?,
            tcb_info,
            tcb_info_signature,
            qe_identity_issuer_chain: qe.chain("sgx-enclave-identity-issuer-chain")?,
            qe_identity,
            qe_identity_signature,
            pck_certificate_chain: None,
        },
    })
}

pub fn fetch_ita_tokens(route: &Route, model: &str, nonce: &[u8; 32]) -> Result<Vec<u8>, FetchError> {
    fetch_ita_tokens_with_policy(route, model, nonce, &mozilla(), false)
}

pub(crate) fn fetch_ita_tokens_with_policy(
    route: &Route,
    model: &str,
    nonce: &[u8; 32],
    roots: &RootCertStore,
    require_pq: bool,
) -> Result<Vec<u8>, FetchError> {
    let path = format!(
        "/v1/attestation/ita-token?model={}&signing_algo=ed25519&include_tls_fingerprint=true&nonce={}",
        percent_encode(model), hex::encode(nonce)
    );
    let headers = [("Accept", "application/json"), ("x-no-aliasing", "true")];
    retry_tor_get(route, "tok", TOKEN_ASKS, |r| {
        Ok(get_with_policy(r, NEAR, &path, &headers, INTEL_LIMIT, roots, require_pq)?.body)
    })
}

pub fn fetch_ita_keys(route: &Route) -> Result<Vec<u8>, FetchError> {
    Ok(get(route, ITA_PORTAL, "/certs", &[], INTEL_LIMIT)?.body)
}

fn get(route: &Route, host: &'static str, path: &str, headers: &[(&str, &str)], limit: usize) -> Result<Answer, FetchError> {
    get_with_policy(route, host, path, headers, limit, &mozilla(), false)
}

fn get_with_policy(
    route: &Route,
    host: &'static str,
    path: &str,
    headers: &[(&str, &str)],
    limit: usize,
    roots: &RootCertStore,
    require_pq: bool,
) -> Result<Answer, FetchError> {
    let max = match route { Route::Direct => 1, Route::Tor(_) => PATHS };
    retry_tor_get(route, "get", max, |r| {
        let (mut tls, _, _) = connect_with_policy(r, host, roots, require_pq)?;
        let ans = request(&mut tls, "GET", host, path, headers, None, limit)?;
        check_status(host, ans, false)
    })
}

fn signed(body: &[u8], key: &str) -> Result<(String, Vec<u8>), FetchError> {
    let bad = || FetchError::Malformed(format!("Intel's {key} answer"));
    let fields: HashMap<&str, &RawValue> = serde_json::from_slice(body).map_err(|_| bad())?;
    let object = fields.get(key).ok_or_else(bad)?.get().to_owned();
    let sig: String = serde_json::from_str(fields.get("signature").ok_or_else(bad)?.get()).map_err(|_| bad())?;
    Ok((object, hex::decode(sig).map_err(|_| bad())?))
}

pub(crate) type Tls = StreamOwned<ClientConnection, Socket>;

pub(crate) enum Socket {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

macro_rules! on_sock {
    ($self:expr, $s:ident => $body:expr) => {
        match $self {
            Socket::Tcp($s) => $body,
            #[cfg(unix)]
            Socket::Unix($s) => $body,
        }
    };
}

impl Socket {
    pub(crate) fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        on_sock!(self, s => s.set_read_timeout(timeout))
    }
}
impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { on_sock!(self, s => s.read(buf)) }
}
impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> { on_sock!(self, s => s.write(buf)) }
    fn flush(&mut self) -> io::Result<()> { on_sock!(self, s => s.flush()) }
}

pub(crate) fn mozilla() -> RootCertStore {
    RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }
}

pub(crate) fn connect(route: &Route, host: &str, roots: &RootCertStore) -> Result<(Tls, [u8; 32], TlsSession), FetchError> {
    let proxy = match route {
        Route::Direct => return handshake(Socket::Tcp(direct(host)?), host, roots),
        Route::Tor(proxy) => proxy,
    };
    let mut path = 1;
    loop {
        let user = if path == 1 { proxy.user.to_owned() } else { format!("{}-{path}", proxy.user) };
        let circuit = Proxy { user: &user, ..*proxy };
        match socks(&circuit, host, 443).and_then(|s| handshake(s, host, roots)) {
            Err(_) if path < PATHS => path += 1,
            made => return made,
        }
    }
}

pub(crate) fn tls_provider() -> rustls::crypto::CryptoProvider {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if let Some(pos) = provider.kx_groups.iter().position(|g| g.name() == rustls::NamedGroup::X25519MLKEM768) {
        let pq = provider.kx_groups.remove(pos);
        provider.kx_groups.insert(0, pq);
    }
    provider
}

fn handshake(socket: Socket, host: &str, roots: &RootCertStore) -> Result<(Tls, [u8; 32], TlsSession), FetchError> {
    // Pin TLS 1.3 so hybrid post-quantum X25519MLKEM768 cannot be downgraded to TLS 1.2.
    let mut config = ClientConfig::builder_with_provider(Arc::new(tls_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| FetchError::Connect(e.to_string()))?
        .with_root_certificates(roots.clone())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let name = ServerName::try_from(host.to_owned()).map_err(|e| FetchError::Connect(e.to_string()))?;
    let conn = ClientConnection::new(Arc::new(config), name).map_err(|e| FetchError::Connect(e.to_string()))?;
    let mut tls = StreamOwned::new(conn, socket);
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }
    let tls_session = extract_tls_session(&tls.conn);
    let leaf = tls.conn.peer_certificates().and_then(|c| c.first())
        .ok_or_else(|| FetchError::Connect(format!("{host} showed no certificate")))?;
    let spki = x509_cert::Certificate::from_der(leaf.as_ref())
        .and_then(|c| c.tbs_certificate().subject_public_key_info().to_der())
        .map_err(|e| FetchError::Connect(format!("{host}'s certificate: {e}")))?;
    Ok((tls, Sha256::digest(spki).into(), tls_session))
}

fn extract_tls_session(conn: &ClientConnection) -> TlsSession {
    TlsSession {
        protocol: conn.protocol_version().map(format_protocol).unwrap_or_else(|| "unknown".into()),
        cipher_suite: conn.negotiated_cipher_suite().and_then(|s| s.suite().as_str()).unwrap_or("unknown").to_owned(),
        key_exchange: conn.negotiated_key_exchange_group().map(|g| format_named_group(g.name())).unwrap_or_else(|| "unknown".into()),
    }
}

fn format_protocol(version: rustls::ProtocolVersion) -> String {
    match version {
        rustls::ProtocolVersion::TLSv1_3 => "TLS 1.3".into(),
        rustls::ProtocolVersion::TLSv1_2 => "TLS 1.2".into(),
        other => format!("{other:?}"),
    }
}

fn format_named_group(group: rustls::NamedGroup) -> String {
    match group {
        rustls::NamedGroup::X25519MLKEM768 => "X25519MLKEM768".into(),
        rustls::NamedGroup::secp256r1MLKEM768 => "SecP256r1MLKEM768".into(),
        rustls::NamedGroup::X25519 => "X25519".into(),
        rustls::NamedGroup::secp256r1 => "secp256r1".into(),
        rustls::NamedGroup::secp384r1 => "secp384r1".into(),
        other => format!("{other:?}"),
    }
}

fn socks(proxy: &Proxy, host: &str, port: u16) -> Result<Socket, FetchError> {
    let refused = |what: &str| FetchError::Connect(format!("the proxy {what}"));
    let (user, pass) = (proxy.user.as_bytes(), proxy.password.as_bytes());
    if !(1..=255).contains(&user.len()) || !(1..=255).contains(&pass.len()) || host.len() > 255 {
        return Err(refused("cannot take this user name, password or host"));
    }
    let mut stream = match proxy.addr {
        SocksAddr::Tcp(addr) => Socket::Tcp(tcp(&addr)?),
        #[cfg(unix)]
        SocksAddr::Unix(path) => Socket::Unix(unix(path)?),
        #[cfg(not(unix))]
        SocksAddr::Unix(_) => return Err(FetchError::Connect("Unix socket SOCKS proxy is unsupported on this OS; use TCP 127.0.0.1:<port>".into())),
    };
    let mut two = [0u8; 2];
    stream.write_all(&[5, 1, 2])?;
    stream.read_exact(&mut two)?;
    if two != [5, 2] { return Err(refused("did not take a user name")); }

    let mut auth = vec![1, user.len() as u8];
    auth.extend_from_slice(user);
    auth.push(pass.len() as u8);
    auth.extend_from_slice(pass);
    stream.write_all(&auth)?;
    stream.read_exact(&mut two)?;
    if two != [1, 0] { return Err(refused("refused the user name")); }

    let mut ask = vec![5, 1, 0, 3, host.len() as u8];
    ask.extend_from_slice(host.as_bytes());
    ask.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&ask)?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head)?;
    if head[0] != 5 || head[1] != 0 {
        return Err(refused(&format!("could not reach {host} (code {})", head[1])));
    }
    let addr_len = match head[3] {
        1 => 4,
        4 => 16,
        3 => { let mut n = [0u8; 1]; stream.read_exact(&mut n)?; n[0] as usize }
        _ => return Err(refused("answered with an unknown address type")),
    };
    stream.read_exact(&mut vec![0u8; addr_len + 2])?;
    Ok(stream)
}

fn direct(host: &str) -> Result<TcpStream, FetchError> {
    let mut failed = FetchError::Connect(format!("{host} has no address"));
    for addr in (host, 443).to_socket_addrs()? {
        match tcp(&addr) { Ok(s) => return Ok(s), Err(e) => failed = e.into() }
    }
    Err(failed)
}

fn tcp(addr: &SocketAddr) -> io::Result<TcpStream> {
    let s = TcpStream::connect_timeout(addr, STEP)?;
    s.set_read_timeout(Some(STEP))?;
    s.set_write_timeout(Some(STEP))?;
    Ok(s)
}

#[cfg(unix)]
fn unix(path: &Path) -> io::Result<UnixStream> {
    let s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(STEP))?;
    s.set_write_timeout(Some(STEP))?;
    Ok(s)
}

pub(crate) struct Answer {
    pub(crate) status: u16,
    headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn chain(&self, name: &str) -> Result<String, FetchError> {
        let val = self.header(name).ok_or_else(|| FetchError::Malformed(format!("Intel sent no {name}")))?;
        percent_decode(val).ok_or_else(|| FetchError::Malformed(format!("Intel's {name}")))
    }

    pub(crate) fn detail(&self) -> String {
        String::from_utf8_lossy(&self.body[..self.body.len().min(300)])
            .chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
    }
}

pub(crate) fn request(
    tls: &mut Tls,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    limit: usize,
) -> Result<Answer, FetchError> {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {USER_AGENT}\r\nAccept-Encoding: identity\r\nConnection: close\r\n"
    );
    for (k, v) in headers { head.push_str(&format!("{k}: {v}\r\n")); }
    if let Some(b) = body { head.push_str(&format!("Content-Length: {}\r\n", b.len())); }
    head.push_str("\r\n");
    tls.write_all(head.as_bytes())?;
    if let Some(b) = body { tls.write_all(b)?; }
    tls.flush()?;

    let mut reader = Reader { tls, buffer: Vec::new() };
    let head = reader.until(b"\r\n\r\n", HEAD_LIMIT)?;
    let head = std::str::from_utf8(&head).map_err(|_| FetchError::Malformed("a header that is not text".into()))?;
    let mut lines = head.trim_end().split("\r\n");
    let status = lines.next()
        .and_then(|l| l.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok())
        .ok_or_else(|| FetchError::Malformed("no HTTP/1.1 status".into()))?;
    let headers = lines.map(|line| {
        let (k, v) = line.split_once(':').ok_or_else(|| FetchError::Malformed("a broken header".into()))?;
        Ok((k.trim().to_ascii_lowercase(), v.trim().to_owned()))
    }).collect::<Result<Vec<_>, FetchError>>()?;
    let mut answer = Answer { status, headers, body: Vec::new() };
    if answer.header("content-encoding").is_some_and(|v| !v.eq_ignore_ascii_case("identity")) {
        return Err(FetchError::Compressed);
    }
    answer.body = if answer.header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        reader.chunked(limit)?
    } else if let Some(len) = answer.header("content-length") {
        let len: usize = len.parse().map_err(|_| FetchError::Malformed("a broken length".into()))?;
        if len > limit { return Err(FetchError::Malformed(format!("a body over {limit} bytes"))); }
        reader.take(len)?
    } else {
        reader.rest(limit)?
    };
    Ok(answer)
}

struct Reader<'a> { tls: &'a mut Tls, buffer: Vec<u8> }

impl Reader<'_> {
    fn more(&mut self) -> Result<bool, FetchError> {
        let mut chunk = [0u8; 16 << 10];
        let n = self.tls.read(&mut chunk)?;
        self.buffer.extend_from_slice(&chunk[..n]);
        Ok(n > 0)
    }

    fn until(&mut self, end: &[u8], limit: usize) -> Result<Vec<u8>, FetchError> {
        loop {
            if let Some(at) = self.buffer.windows(end.len()).position(|w| w == end) {
                let found = self.buffer[..at].to_vec();
                self.buffer.drain(..at + end.len());
                return Ok(found);
            }
            if self.buffer.len() > limit || !self.more()? {
                return Err(FetchError::Malformed("an answer cut short".into()));
            }
        }
    }

    fn take(&mut self, len: usize) -> Result<Vec<u8>, FetchError> {
        while self.buffer.len() < len {
            if !self.more()? { return Err(FetchError::Malformed("a body cut short".into())); }
        }
        Ok(self.buffer.drain(..len).collect())
    }

    fn chunked(&mut self, limit: usize) -> Result<Vec<u8>, FetchError> {
        let mut body = Vec::new();
        loop {
            let line = self.until(b"\r\n", 1024)?;
            let size = std::str::from_utf8(&line).ok()
                .and_then(|l| usize::from_str_radix(l.split(';').next()?.trim(), 16).ok())
                .ok_or_else(|| FetchError::Malformed("a broken chunk".into()))?;
            if size == 0 {
                while !self.until(b"\r\n", HEAD_LIMIT)?.is_empty() {}
                return Ok(body);
            }
            if size > limit - body.len() { return Err(FetchError::Malformed(format!("a body over {limit} bytes"))); }
            body.extend(self.take(size)?);
            if self.take(2)? != b"\r\n" { return Err(FetchError::Malformed("a broken chunk".into())); }
        }
    }

    fn rest(&mut self, limit: usize) -> Result<Vec<u8>, FetchError> {
        while self.more()? {
            if self.buffer.len() > limit { return Err(FetchError::Malformed(format!("a body over {limit} bytes"))); }
        }
        Ok(std::mem::take(&mut self.buffer))
    }
}

pub(crate) fn percent_encode(text: &str) -> String {
    text.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn tls_provider_prefers_hybrid_post_quantum_x25519mlkem768() {
        let groups: Vec<rustls::NamedGroup> = super::tls_provider().kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(groups.first().copied(), Some(rustls::NamedGroup::X25519MLKEM768), "got {groups:?}");
        assert!(groups.contains(&rustls::NamedGroup::X25519), "got {groups:?}");
    }

    #[test]
    fn tls_session_classifies_hybrid_pq_vs_classical() {
        let pq = super::TlsSession {
            protocol: super::format_protocol(rustls::ProtocolVersion::TLSv1_3),
            cipher_suite: "TLS13_AES_256_GCM_SHA384".into(),
            key_exchange: super::format_named_group(rustls::NamedGroup::X25519MLKEM768),
        };
        assert_eq!((pq.protocol.as_str(), pq.key_exchange.as_str(), pq.is_hybrid_pqc()), ("TLS 1.3", "X25519MLKEM768", true));
        let classical = super::TlsSession {
            key_exchange: super::format_named_group(rustls::NamedGroup::X25519),
            ..pq
        };
        assert_eq!((classical.key_exchange.as_str(), classical.is_hybrid_pqc()), ("X25519", false));
    }
}
