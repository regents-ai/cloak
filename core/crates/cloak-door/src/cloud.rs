use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use cloak_core::{
    CloakConfig, DoorRoute, EncryptedCredentialStore, VenicePays, WalletKind, WalletSigningKey,
    write_owner_only_atomically,
};
use rand::RngCore;
use rand::rngs::OsRng;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::chat_stream::{ChatStreamError, StreamedReply, read_chat_stream};
use crate::error::DoorFailure;
use crate::sender::{
    SenderSidecarClient, VENICE_WHOLE_LIMIT, VeniceStop, VeniceStopKind, fresh_64_hex_identity,
};
use crate::server::{BoxFuture, LoopbackUpstreamAdapter, UpstreamAdapter};
use crate::zkapi::ZkApiClient;

pub const DEFAULT_VENICE_BASE_URL: &str = "https://api.venice.ai/api/v1";
pub const DEFAULT_NEAR_MODEL: &str = "Qwen/Qwen3.8-27B";
/// Said when a NEAR turn has no key to send with.
pub const NEAR_KEY_WORDS: &str = "Add your NEAR key in Private Cloud.";
/// Said when a Venice turn has no key to send with.
pub const VENICE_KEY_WORDS: &str = "Add your Venice key in Private Cloud.";
/// Said when a Venice turn paid from the wallet has no wallet to pay from.
pub const VENICE_WALLET_WORDS: &str = "Create a Venice wallet in Private Cloud.";
/// Said when the NEAR helper quits before it answers (`NearStop.Kind.ended`).
const NEAR_HELPER_QUIT_WORDS: &str = "Cloak's NEAR helper quit before it answered. Try again.";
/// Said when the NEAR helper cannot start (`NearStop.Kind.helper`).
const NEAR_HELPER_START_WORDS: &str =
    "Cloak's NEAR helper didn't start. Install Cloak again, then try again.";
const DEFAULT_TOR_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const SIDECAR_TIMEOUT: Duration = Duration::from_secs(120);
const SEALED_VM_WORDS: &str =
    "zkAPI Anon Inference needs the Sealed VM. Start it in Private Cloud, then try again.";

fn sidecar_filename(stem: &str) -> String {
    #[cfg(windows)]
    {
        format!("{stem}.exe")
    }
    #[cfg(not(windows))]
    {
        stem.to_string()
    }
}

fn locate_sidecar(env_var: &str, stem: &str, guest_subdir: &str) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var(env_var) {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let bin_name = sidecar_filename(stem);

    // The installed app keeps its helpers in `binaries`; the `cloak` command sits among them.
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for candidate in [parent.join("binaries").join(&bin_name), parent.join(&bin_name)] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Development repo fallback walking up from cwd & current_exe.
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(p) = exe.parent()
    {
        roots.push(p.to_path_buf());
    }

    for start in roots {
        let mut dir = start;
        for _ in 0..6 {
            for profile in ["release", "debug"] {
                let candidate = dir
                    .join("guest")
                    .join(guest_subdir)
                    .join("target")
                    .join(profile)
                    .join(&bin_name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            if !dir.pop() {
                break;
            }
        }
    }
    None
}

/// Locates the `cloak-near` (`cloak-near.exe` on Windows) attestation & E2EE sidecar binary.
pub fn locate_near_sidecar() -> Option<PathBuf> {
    locate_sidecar("CLOAK_NEAR_BIN", "cloak-near", "near")
}

/// Locates the `cloak-sender` (`cloak-sender.exe` on Windows) Tempo MPP payment sidecar binary.
pub fn locate_sender_sidecar() -> Option<PathBuf> {
    locate_sidecar("CLOAK_SENDER_BIN", "cloak-sender", "sender")
}

/// Probes for a local loopback Tor SOCKS5 listener (`CLOAK_TOR_SOCKS`, `127.0.0.1:9050`,
/// or `127.0.0.1:9150`). Strictly rejects any non-loopback address fail-closed.
pub fn probe_local_tor_socks(timeout: Duration) -> Option<SocketAddr> {
    if let Ok(raw) = std::env::var("CLOAK_TOR_SOCKS") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let addr: SocketAddr = trimmed.parse().ok()?;
            if !addr.ip().is_loopback() {
                return None;
            }
            return TcpStream::connect_timeout(&addr, timeout).ok().map(|_| addr);
        }
    }

    for port in [9050u16, 9150u16] {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        if TcpStream::connect_timeout(&addr, timeout).is_ok() {
            return Some(addr);
        }
    }
    None
}

/// Typed hardware attestation & TLS proof returned by `cloak-near`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearAttestationProof {
    pub passed_at: u64,
    pub model_servers: usize,
    pub gpus: usize,
    pub model_key: String,
    pub gateway_tls_key_sha256: String,
    pub tls_protocol: Option<String>,
    pub tls_cipher_suite: Option<String>,
    pub tls_key_exchange: Option<String>,
    pub hybrid_pqc: bool,
}

impl NearAttestationProof {
    /// Short single-line summary suitable for `ChatTurnResponse.attestationSummary`.
    pub fn summary(&self) -> String {
        let servers = match self.model_servers {
            1 => "1 server".to_string(),
            n => format!("{n} servers"),
        };
        let gpus = match self.gpus {
            1 => "1 GPU".to_string(),
            n => format!("{n} GPUs"),
        };
        let pqc = if self.hybrid_pqc { " · PQ-TLS" } else { "" };
        format!("NEAR TEE verified ({servers}, {gpus}{pqc})")
    }
}

/// Typed completion result returned by `NearSidecarClient::ask`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearCompletionResult {
    pub proof: NearAttestationProof,
    pub reply_bytes: Vec<u8>,
    pub signature: NearResponseSignature,
}

/// Which attested NEAR identity signed the exact encrypted request and response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum NearSigner {
    #[serde(rename = "provider_tee")]
    ModelServer,
    #[serde(rename = "gateway")]
    Gateway,
}

/// `cloak-near`'s verdict on an answered reply's separate response signature.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum NearResponseSignature {
    Verified {
        kind: NearSigner,
        chat_id: String,
        signing_algo: String,
        signing_address: String,
        request_hash: String,
        response_hash: String,
    },
    Unavailable {
        chat_id: Option<String>,
        detail: String,
    },
}

/// Why a NEAR `ask` stopped without a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearAskStop {
    pub failure: DoorFailure,
    /// The request may have reached NEAR; false only when nothing left this device.
    pub sent: bool,
    /// NEAR replied, but `cloak-near` refused the reply over its response signature.
    pub signature_block: Option<NearSignatureBlock>,
}

/// A NEAR reply refused over its response signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NearSignatureBlock {
    /// The signature did not match the reply.
    Invalid,
    /// The firewall policy requires a verified signature, and none was available.
    RequiredButUnavailable,
}

impl From<NearAskStop> for DoorFailure {
    fn from(stop: NearAskStop) -> Self {
        stop.failure
    }
}

/// How `cloak-near` words the two signature refusals (`Stop::Reply` in `guest/near`).
const SIGNATURE_INVALID_STOP: &str =
    "the reply was refused: response signature failed verification:";
const SIGNATURE_REQUIRED_STOP: &str =
    "the reply was refused: required response signature unavailable:";

/// A helper exchange that broke before an answer, and whether the request line
/// had reached the helper (after which it may have reached NEAR).
struct HelperBroke {
    failure: DoorFailure,
    delivered: bool,
}

impl From<HelperBroke> for DoorFailure {
    fn from(broke: HelperBroke) -> Self {
        broke.failure
    }
}

fn not_sent(failure: DoorFailure) -> NearAskStop {
    NearAskStop {
        failure,
        sent: false,
        signature_block: None,
    }
}

fn may_have_sent(failure: DoorFailure) -> NearAskStop {
    NearAskStop {
        failure,
        sent: true,
        signature_block: None,
    }
}

/// An answer from the NEAR helper that Cloak could not read (`NearStop.Kind.helper`).
fn near_unreadable(detail: &str) -> DoorFailure {
    DoorFailure::new(
        StatusCode::BAD_GATEWAY,
        "invalid_upstream_response",
        "Cloak's NEAR helper may be damaged. Install Cloak again, then try again.",
    )
    .with_detail(detail)
}

/// Subprocess client speaking `guest/near`'s exact single-line JSON protocol
/// (`models`, `check`, `ask` over `direct` or `tor_tcp`). Never logs API keys.
#[derive(Debug, Clone)]
pub struct NearSidecarClient {
    sidecar_path: PathBuf,
    tor_socks_override: Option<SocketAddr>,
}

impl NearSidecarClient {
    pub fn new(sidecar_path: impl Into<PathBuf>) -> Self {
        Self {
            sidecar_path: sidecar_path.into(),
            tor_socks_override: None,
        }
    }

    pub fn discover() -> Result<Self, DoorFailure> {
        let Some(path) = locate_near_sidecar() else {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "near_sidecar_missing",
                "Cloak's NEAR helper is missing. Install Cloak again to put it back, then try again.",
            )
            .with_detail("cloak-near was not found; build guest/near or set CLOAK_NEAR_BIN"));
        };
        Ok(Self::new(path))
    }

    pub fn with_tor_socks_override(mut self, addr: Option<SocketAddr>) -> Self {
        self.tor_socks_override = addr;
        self
    }

    pub fn sidecar_path(&self) -> &Path {
        &self.sidecar_path
    }

    /// Lists live NEAR models via `cloak-near`'s `models` request.
    pub async fn models(&self, use_tor: bool, require_pq: bool) -> Result<Vec<u8>, DoorFailure> {
        let route = self.build_route_json(use_tor)?;
        let req = json!({
            "request": "models",
            "route": route,
            "require_pq": require_pq,
        });
        let answer = self.exchange(&req).await?;
        parse_near_models_answer(&answer, use_tor)
    }

    /// Runs hardware TEE & GPU attestation verification via `cloak-near`'s `check` request.
    pub async fn check(
        &self,
        model: &str,
        use_tor: bool,
        proof_age_secs: u64,
        require_pq: bool,
    ) -> Result<NearAttestationProof, DoorFailure> {
        let route = self.build_route_json(use_tor)?;
        let req = json!({
            "request": "check",
            "model": model,
            "route": route,
            "proof_age": proof_age_secs,
            "require_pq": require_pq,
        });
        let answer = self.exchange(&req).await?;
        parse_near_check_answer(&answer, use_tor)
    }

    /// Executes an E2EE v3 attested completion via `cloak-near`'s `ask` request.
    #[allow(clippy::too_many_arguments)]
    pub async fn ask(
        &self,
        model: &str,
        api_key: &str,
        openai_body: &[u8],
        use_tor: bool,
        proof_age_secs: u64,
        require_pq: bool,
        require_signature: bool,
    ) -> Result<NearCompletionResult, NearAskStop> {
        if api_key.trim().is_empty() {
            return Err(not_sent(DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "near_api_key_missing",
                NEAR_KEY_WORDS,
            )));
        }
        let body_val: Value = serde_json::from_slice(openai_body).map_err(|_| {
            not_sent(DoorFailure::unreadable_request(
                "the NEAR chat body is not JSON",
            ))
        })?;
        let route = self.build_route_json(use_tor).map_err(not_sent)?;
        let req = json!({
            "request": "ask",
            "model": model,
            "route": route,
            "proof_age": proof_age_secs,
            "key": api_key,
            "body": body_val,
            "require_pq": require_pq,
            "require_signature": require_signature,
        });
        let answer = self.exchange(&req).await.map_err(|broke| NearAskStop {
            failure: broke.failure,
            sent: broke.delivered,
            signature_block: None,
        })?;
        parse_near_ask_answer(&answer, use_tor)
    }

    fn build_route_json(&self, use_tor: bool) -> Result<Value, DoorFailure> {
        if !use_tor {
            return Ok(json!({"via": "direct"}));
        }
        let socks = match self.tor_socks_override {
            Some(addr) if addr.ip().is_loopback() => Some(addr),
            Some(_) => None,
            None => probe_local_tor_socks(DEFAULT_TOR_PROBE_TIMEOUT),
        };
        let Some(addr) = socks else {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "tor_down",
                "Tor isn't running. Start Tor in Private Cloud.",
            ));
        };
        Ok(json!({
            "via": "tor_tcp",
            "addr": addr.to_string(),
            "near_identity": fresh_tor_identity(),
            "intel_identity": fresh_tor_identity(),
        }))
    }

    /// Writes `request` as one line to the kept helper, started if none runs,
    /// and reads its answer line: one line at a time, as the Mac's
    /// `Near.exchange`. The helper is kept only after an answer that reads; a
    /// failure, a timeout or a dropped request ends it, and the next line
    /// starts a new one.
    async fn exchange(&self, request: &Value) -> Result<Value, HelperBroke> {
        let undelivered = |failure| HelperBroke {
            failure,
            delivered: false,
        };
        let mut line = serde_json::to_vec(request).map_err(|_| {
            undelivered(DoorFailure::unreadable_request(
                "the cloak-near request did not serialize",
            ))
        })?;
        line.push(b'\n');

        let mut slot = NEAR_HELPER.lock().await;
        let kept = slot.take().and_then(|mut kept| {
            (kept.path == self.sidecar_path && matches!(kept.child.try_wait(), Ok(None)))
                .then_some(kept)
        });
        let mut helper = match kept {
            Some(kept) => kept,
            None => self.start().map_err(undelivered)?,
        };

        let quit = |detail: String| {
            DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "near_sidecar_io",
                NEAR_HELPER_QUIT_WORDS,
            )
            .with_detail(detail)
        };
        let mut delivered = false;
        let io_fut = async {
            helper
                .stdin
                .write_all(&line)
                .await
                .map_err(|e| quit(format!("writing the request to cloak-near: {e}")))?;
            helper
                .stdin
                .flush()
                .await
                .map_err(|e| quit(format!("flushing the request to cloak-near: {e}")))?;
            delivered = true;

            let mut resp_line = String::new();
            let n = helper
                .stdout
                .read_line(&mut resp_line)
                .await
                .map_err(|e| quit(format!("reading the answer from cloak-near: {e}")))?;
            if n == 0 || resp_line.trim().is_empty() {
                return Err(DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "near_sidecar_empty",
                    NEAR_HELPER_QUIT_WORDS,
                )
                .with_detail("cloak-near exited without an answer"));
            }
            serde_json::from_str::<Value>(resp_line.trim())
                .map_err(|_| near_unreadable("the cloak-near answer is not JSON"))
        };

        let outcome = tokio::time::timeout(SIDECAR_TIMEOUT, io_fut)
            .await
            .unwrap_or_else(|_| {
                Err(DoorFailure::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    "near_timed_out",
                    "NEAR took too long to check its hardware or answer. Try again.",
                )
                .with_detail(format!(
                    "no answer from cloak-near in {} seconds",
                    SIDECAR_TIMEOUT.as_secs()
                )))
            });
        if outcome.is_ok() {
            *slot = Some(helper);
        }
        outcome.map_err(|failure| HelperBroke { failure, delivered })
    }

    /// Starts the helper, which reads lines until its input closes.
    fn start(&self) -> Result<RunningHelper, DoorFailure> {
        let io_failure = |what: &str| {
            DoorFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "near_sidecar_io",
                NEAR_HELPER_START_WORDS,
            )
            .with_detail(format!("no {what} pipe to cloak-near"))
        };
        let mut command = Command::new(&self.sidecar_path);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW: the helper is kept running.
        let mut child = command.spawn().map_err(|err| {
            DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "near_sidecar_spawn_failed",
                NEAR_HELPER_START_WORDS,
            )
            .with_detail(format!("starting cloak-near: {err}"))
        })?;
        let stdin = child.stdin.take().ok_or_else(|| io_failure("stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| io_failure("stdout"))?;
        Ok(RunningHelper {
            path: self.sidecar_path.clone(),
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }
}

/// The `cloak-near` helper kept running between lines, as the Mac keeps it
/// (`Near.start`), so a passed hardware check is used again for the line's
/// `proof_age`. It ends when the app quits and its input closes.
static NEAR_HELPER: tokio::sync::Mutex<Option<RunningHelper>> =
    tokio::sync::Mutex::const_new(None);

struct RunningHelper {
    path: PathBuf,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

fn fresh_tor_identity() -> String {
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

#[derive(Deserialize)]
struct WireProofLine {
    passed_at: u64,
    model_servers: usize,
    gpus: usize,
    model_key: String,
    gateway_tls_key_sha256: String,
    #[serde(default)]
    tls_protocol: Option<String>,
    #[serde(default)]
    tls_cipher_suite: Option<String>,
    #[serde(default)]
    tls_key_exchange: Option<String>,
}

impl From<WireProofLine> for NearAttestationProof {
    fn from(w: WireProofLine) -> Self {
        let hybrid_pqc = w
            .tls_key_exchange
            .as_deref()
            .is_some_and(|kex| kex.to_ascii_uppercase().contains("MLKEM"));
        Self {
            passed_at: w.passed_at,
            model_servers: w.model_servers,
            gpus: w.gpus,
            model_key: w.model_key,
            gateway_tls_key_sha256: w.gateway_tls_key_sha256,
            tls_protocol: w.tls_protocol,
            tls_cipher_suite: w.tls_cipher_suite,
            tls_key_exchange: w.tls_key_exchange,
            hybrid_pqc,
        }
    }
}

/// A stop from `cloak-near`, in the Mac's words for its kind (`NearStop.words`),
/// naming Tor only when the request went over it. The helper's own text is
/// the detail.
fn parse_stopped_failure(val: &Value, use_tor: bool) -> DoorFailure {
    let stop = val.get("stop").and_then(Value::as_str).unwrap_or("failed");
    let code_num = val.get("code").and_then(Value::as_u64);
    let text = val.get("text").and_then(Value::as_str).unwrap_or_default();
    let detail = match code_num {
        Some(code) => format!("{stop} {code}: {text}"),
        None => format!("{stop}: {text}"),
    };
    let key_words = "NEAR didn't accept your key. Replace it in Private Cloud.";

    let failure = match stop {
        "status" => match code_num {
            Some(401) => DoorFailure::new(StatusCode::UNAUTHORIZED, "near_unauthorized", key_words),
            Some(402) => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "insufficient_funds",
                "Your NEAR account has no credit for this. Add credit with NEAR, then try again.",
            ),
            Some(404) => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "model_not_found",
                "NEAR doesn't serve this model now. Pick another model.",
            ),
            Some(429) => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "NEAR is limiting your account. Wait, then send again.",
            ),
            Some(403) if use_tor => DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "near_upstream_error",
                "NEAR or its firewall turned this Tor exit away. Try again for a fresh Tor exit, check your key in Private Cloud, or turn off Tor for NEAR AI.",
            ),
            Some(403) => {
                DoorFailure::new(StatusCode::BAD_GATEWAY, "near_upstream_error", key_words)
            }
            _ => DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "near_upstream_error",
                "NEAR couldn't answer right now. Try again in a moment.",
            ),
        },
        "refused" => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "attestation_failed",
            "NEAR's servers don't match what this version of Cloak accepts. Update Cloak.",
        ),
        "pin" => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "attestation_failed",
            "NEAR answered from a server other than the one checked. Try again.",
        ),
        "fetch" if use_tor => DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "near_unreachable",
            "Tor couldn't reach NEAR or Intel's attestation servers (slow or blocked Tor exit). Try again for a fresh Tor circuit, or turn off Tor for NEAR AI in Private Cloud.",
        ),
        "fetch" => DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "near_unreachable",
            "Cloak couldn't reach NEAR or Intel's attestation servers. Check your internet connection, then try again.",
        ),
        "connect" if use_tor => DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "near_unreachable",
            "The Tor circuit to NEAR failed. Try again for a fresh Tor exit.",
        ),
        "connect" => DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "near_unreachable",
            "Cloak couldn't connect to NEAR. Check your internet connection, then try again.",
        ),
        "request" => DoorFailure::invalid(
            "This request can't go to NEAR as it is. Pick another model, then try again.",
        ),
        "line" => DoorFailure::invalid(
            "Cloak's request to NEAR wasn't formed right. Update Cloak, then try again.",
        ),
        "send" if use_tor => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "near_failed",
            "The Tor circuit dropped before NEAR's answer finished. Try again for a fresh Tor exit.",
        ),
        "send" => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "near_failed",
            "The connection dropped before NEAR's answer came. Try again.",
        ),
        "reply" => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "near_failed",
            "NEAR's answer didn't open, so it isn't shown. Try again.",
        ),
        _ => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "near_failed",
            "NEAR couldn't answer right now. Try again in a moment.",
        ),
    };
    failure.with_detail(detail)
}

pub fn parse_near_models_answer(val: &Value, use_tor: bool) -> Result<Vec<u8>, DoorFailure> {
    match val.get("answer").and_then(Value::as_str) {
        Some("models") => {
            let models = val
                .get("models")
                .ok_or_else(|| near_unreadable("the models answer has no models"))?;
            serde_json::to_vec(models)
                .map_err(|_| near_unreadable("the models answer did not serialize"))
        }
        Some("stopped") => Err(parse_stopped_failure(val, use_tor)),
        _ => Err(near_unreadable(
            "cloak-near answered a models request unexpectedly",
        )),
    }
}

pub fn parse_near_check_answer(
    val: &Value,
    use_tor: bool,
) -> Result<NearAttestationProof, DoorFailure> {
    match val.get("answer").and_then(Value::as_str) {
        Some("passed") => {
            let proof_val = val
                .get("proof")
                .cloned()
                .ok_or_else(|| near_unreadable("the check answer has no proof"))?;
            let wire: WireProofLine = serde_json::from_value(proof_val)
                .map_err(|_| near_unreadable("the check answer's proof did not read"))?;
            Ok(NearAttestationProof::from(wire))
        }
        Some("stopped") => Err(parse_stopped_failure(val, use_tor)),
        _ => Err(near_unreadable("cloak-near answered a check unexpectedly")),
    }
}

#[derive(Deserialize)]
struct WireReplied {
    proof: WireProofLine,
    reply: Value,
    signature: NearResponseSignature,
}

/// Reads an `ask` answer. A reply means the request reached NEAR, so anything
/// unreadable counts as possibly sent; a stop carries the helper's own `sent`.
pub fn parse_near_ask_answer(
    val: &Value,
    use_tor: bool,
) -> Result<NearCompletionResult, NearAskStop> {
    match val.get("answer").and_then(Value::as_str) {
        Some("replied") => {
            let replied: WireReplied = serde_json::from_value(val.clone())
                .map_err(|_| may_have_sent(near_unreadable("the helper's reply did not read")))?;
            let reply_bytes = serde_json::to_vec(&replied.reply).map_err(|_| {
                may_have_sent(near_unreadable("the helper's reply did not serialize"))
            })?;
            Ok(NearCompletionResult {
                proof: NearAttestationProof::from(replied.proof),
                reply_bytes,
                signature: replied.signature,
            })
        }
        Some("stopped") => {
            let Some(sent) = val.get("sent").and_then(Value::as_bool) else {
                return Err(may_have_sent(near_unreadable(
                    "the helper's stop has no sent flag",
                )));
            };
            let text = val.get("text").and_then(Value::as_str).unwrap_or_default();
            let signature_block = if text.starts_with(SIGNATURE_INVALID_STOP) {
                Some(NearSignatureBlock::Invalid)
            } else if text.starts_with(SIGNATURE_REQUIRED_STOP) {
                Some(NearSignatureBlock::RequiredButUnavailable)
            } else {
                None
            };
            Err(NearAskStop {
                failure: parse_stopped_failure(val, use_tor),
                sent,
                signature_block,
            })
        }
        _ => Err(may_have_sent(near_unreadable(
            "cloak-near answered an ask unexpectedly",
        ))),
    }
}

/// Result of querying Venice's `/models` endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VeniceModelsResult {
    pub models_json: Vec<u8>,
    pub model_ids: Vec<String>,
    pub via_tor: bool,
    pub latency_ms: u64,
}

/// Venice API key credit balance from `GET /api_keys/rate_limits` (`Venice.swift:443`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceKeyCreditBalance {
    pub usd: Option<f64>,
    pub diem: Option<f64>,
    pub can_spend: bool,
    pub via_tor: bool,
}

/// Direct HTTPS / Tor (`socks5h://`) Venice AI client with strict header allowlist
/// and zero redirects. Never logs the API key.
///
/// Over Tor, `identity` is the SOCKS user name, as the Mac's helper gives it
/// (`socks5h://{identity}:cloak@`, `guest/sender/src/lib.rs:190`). Tor runs
/// with `IsolateSOCKSAuth`, so each identity has a circuit of its own.
#[derive(Debug, Clone)]
pub struct VeniceClient {
    base_url: String,
    use_tor: bool,
    identity: String,
    tor_socks_override: Option<SocketAddr>,
}

impl VeniceClient {
    pub fn new(use_tor: bool, identity: impl Into<String>) -> Self {
        Self::with_base_url(DEFAULT_VENICE_BASE_URL, use_tor, identity)
    }

    pub fn with_base_url(
        base_url: impl Into<String>,
        use_tor: bool,
        identity: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into().trim().trim_end_matches('/').to_string(),
            use_tor,
            identity: identity.into(),
            tor_socks_override: None,
        }
    }

    pub fn with_tor_socks_override(mut self, addr: Option<SocketAddr>) -> Self {
        self.tor_socks_override = addr;
        self
    }

    fn build_http_client(&self) -> Result<(Client, bool), DoorFailure> {
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120));

        if self.use_tor {
            let socks = match self.tor_socks_override {
                Some(addr) if addr.ip().is_loopback() => Some(addr),
                Some(_) => None,
                None => probe_local_tor_socks(DEFAULT_TOR_PROBE_TIMEOUT),
            };
            let Some(addr) = socks else {
                return Err(DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "tor_unavailable",
                    "Tor isn't running. Start Tor in Private Cloud.",
                ));
            };
            let proxy_url = format!("socks5h://{}:cloak@{addr}", self.identity);
            let proxy = reqwest::Proxy::all(&proxy_url).map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "tor_unavailable",
                    "Cloak couldn't send to Venice over Tor. Restart Cloak, then try again.",
                )
                .with_detail(format!("the Tor proxy address did not read: {e}"))
            })?;
            builder = builder.proxy(proxy);
        } else {
            builder = builder.no_proxy();
        }

        let client = builder.build().map_err(|e| {
            DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "venice_client_error",
                "Cloak couldn't open a connection to Venice. Restart Cloak, then try again.",
            )
            .with_detail(format!("building the Venice client: {e}"))
        })?;
        Ok((client, self.use_tor))
    }

    pub async fn fetch_models(&self, api_key: &str) -> Result<VeniceModelsResult, DoorFailure> {
        let key = api_key.trim();
        if key.is_empty() {
            return Err(DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "venice_api_key_missing",
                VENICE_KEY_WORDS,
            ));
        }
        let (http, via_tor) = self.build_http_client()?;
        let endpoint = format!("{}/models", self.base_url);
        let started = Instant::now();
        let resp = http
            .get(&endpoint)
            .header("Authorization", format!("Bearer {key}"))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|err| venice_send_failure(err, self.use_tor))?;
        let latency_ms = started.elapsed().as_millis().max(1) as u64;
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|_| DoorFailure::invalid_upstream())?;
        if !status.is_success() {
            return Err(map_venice_http_error(status));
        }

        let root: Value =
            serde_json::from_slice(&bytes).map_err(|_| DoorFailure::invalid_upstream())?;
        let model_ids = root
            .get("data")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| i.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        Ok(VeniceModelsResult {
            models_json: bytes.to_vec(),
            model_ids,
            via_tor,
            latency_ms,
        })
    }

    /// Venice's API key USD and DIEM credit balances (`GET /api_keys/rate_limits`, `Venice.swift:443`).
    pub async fn fetch_api_key_balance(
        &self,
        api_key: &str,
    ) -> Result<VeniceKeyCreditBalance, DoorFailure> {
        let key = api_key.trim();
        if key.is_empty() {
            return Err(DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "venice_api_key_missing",
                VENICE_KEY_WORDS,
            ));
        }
        let (http, via_tor) = self.build_http_client()?;
        let endpoint = format!("{}/api_keys/rate_limits", self.base_url);
        let resp = http
            .get(&endpoint)
            .header("Authorization", format!("Bearer {key}"))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|err| venice_send_failure(err, self.use_tor))?;
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|_| DoorFailure::invalid_upstream())?;
        if !status.is_success() {
            return Err(map_venice_http_error(status));
        }
        let root: Value =
            serde_json::from_slice(&bytes).map_err(|_| DoorFailure::invalid_upstream())?;
        let data = root.get("data").unwrap_or(&root);
        let balances = data.get("balances");
        let parse_num = |v: Option<&Value>| -> Option<f64> {
            match v {
                Some(Value::Number(n)) => n.as_f64(),
                Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
                _ => None,
            }
        };
        let usd = parse_num(balances.and_then(|b| b.get("USD")));
        let diem = parse_num(balances.and_then(|b| b.get("DIEM")));
        let can_spend = data
            .get("accessPermitted")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Ok(VeniceKeyCreditBalance {
            usd,
            diem,
            can_spend,
            via_tor,
        })
    }

    /// Venice's text models now (`GET /models?type=text`). The list is public, so it
    /// goes without the key.
    pub async fn fetch_text_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let (http, _) = self.build_http_client()?;
        let resp = http
            .get(format!("{}/models?type=text", self.base_url))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|err| venice_send_failure(err, self.use_tor))?;
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|_| DoorFailure::invalid_upstream())?;
        if !status.is_success() {
            return Err(map_venice_http_error(status));
        }
        Ok(bytes.to_vec())
    }

    pub async fn chat_completions(
        &self,
        api_key: &str,
        openai_body: &[u8],
    ) -> Result<Vec<u8>, DoorFailure> {
        let resp = self.post_chat(api_key, openai_body).await?;
        let bytes = resp.bytes().await.map_err(|_| DoorFailure::invalid_upstream())?;
        Ok(bytes.to_vec())
    }

    /// Asks `model` for a streamed reply (`openai_body` sets `"stream": true`),
    /// hands each piece of its text to `on_text` as it arrives, and returns the
    /// whole reply with the usage Venice ends every stream with. A chunk that
    /// names another model ends it (`Venice.swift:646`). Dropping the future
    /// closes the connection, which ends the reply.
    pub async fn stream_chat_completions(
        &self,
        api_key: &str,
        model: &str,
        openai_body: &[u8],
        on_text: impl FnMut(&str),
    ) -> Result<StreamedReply, DoorFailure> {
        let resp = self.post_chat(api_key, openai_body).await?;
        read_chat_stream(resp, Some(model), on_text)
            .await
            .map_err(|err| match err {
                ChatStreamError::OtherModel => venice_other_model(),
                err => DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "venice_stream_failed",
                    VeniceStopKind::Failed.words(self.use_tor),
                )
                .with_detail(format!("the reply did not finish: {err}")),
            })
    }

    /// Where a chat request goes; a wallet's sign-in is signed for this
    /// address alone.
    pub fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    /// Asks `model` for a streamed reply paid from the Venice wallet, as
    /// `stream_chat_completions` does with a key: the request carries
    /// `sign_in`, the `SIGN-IN-WITH-X` header signed for [`Self::chat_url`],
    /// and no key. A status other than 200 is read whole for Venice's stop
    /// (`Venice.ask`). A stop is `sent: false` only when no connection opened.
    pub async fn stream_wallet_chat_completions(
        &self,
        sign_in: &str,
        model: &str,
        openai_body: &[u8],
        on_text: impl FnMut(&str),
    ) -> Result<StreamedReply, VeniceStop> {
        let resp = self.post_wallet_chat(sign_in, openai_body).await?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(VeniceStop::answered(status, &venice_whole(resp).await?, true));
        }
        read_chat_stream(resp, Some(model), on_text)
            .await
            .map_err(|err| match err {
                ChatStreamError::OtherModel => VeniceStop::new(
                    VeniceStopKind::OtherModel,
                    true,
                    "a chunk named another model",
                ),
                ChatStreamError::Unreadable => {
                    VeniceStop::new(VeniceStopKind::Failed, true, "a chunk did not read")
                }
                ChatStreamError::Failed(_) => {
                    VeniceStop::new(VeniceStopKind::Failed, true, "error in the stream")
                }
                ChatStreamError::Unfinished => VeniceStop::new(
                    VeniceStopKind::Failed,
                    true,
                    "the answer ended before [DONE]",
                ),
            })
    }

    /// Asks for one whole reply paid from the Venice wallet, for a connected
    /// app: the request carries `sign_in` and no key, and the answer is read
    /// whole, as the Mac's door reads it (`Venice.complete`). A status other
    /// than 200 is Venice's stop.
    pub async fn wallet_chat_completions(
        &self,
        sign_in: &str,
        openai_body: &[u8],
    ) -> Result<Vec<u8>, VeniceStop> {
        let resp = self.post_wallet_chat(sign_in, openai_body).await?;
        let status = resp.status().as_u16();
        let body = venice_whole(resp).await?;
        if status != 200 {
            return Err(VeniceStop::answered(status, &body, true));
        }
        Ok(body)
    }

    /// Sends a chat request with the wallet's sign-in. A stop is
    /// `sent: false` only when no connection opened.
    async fn post_wallet_chat(
        &self,
        sign_in: &str,
        openai_body: &[u8],
    ) -> Result<reqwest::Response, VeniceStop> {
        let (http, _) = self.build_http_client().map_err(|_| {
            VeniceStop::new(VeniceStopKind::Unreachable, false, "no way to reach Venice")
        })?;
        http.post(self.chat_url())
            .header("sign-in-with-x", sign_in)
            .header("Content-Type", "application/json")
            .body(openai_body.to_vec())
            .send()
            .await
            .map_err(|err| {
                VeniceStop::new(
                    VeniceStopKind::Unreachable,
                    !err.is_connect(),
                    "the transport did not carry the request",
                )
            })
    }

    async fn post_chat(
        &self,
        api_key: &str,
        openai_body: &[u8],
    ) -> Result<reqwest::Response, DoorFailure> {
        let key = api_key.trim();
        if key.is_empty() {
            return Err(DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "venice_api_key_missing",
                VENICE_KEY_WORDS,
            ));
        }
        let (http, _) = self.build_http_client()?;
        let resp = http
            .post(self.chat_url())
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(openai_body.to_vec())
            .send()
            .await
            .map_err(|err| venice_send_failure(err, self.use_tor))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(map_venice_http_error(status));
        }
        Ok(resp)
    }
}

/// The door's Venice list, from Venice's own (`GET /models?type=text`): the
/// text models it serves now, in a private tier unless `all_tiers` (Show all
/// Venice tiers), and not answered by another model, each with its price in
/// US dollars per million tokens, as the Mac's door lists them
/// (`veniceModels`, `RegentsCloakApp.swift:679`; `Listed`, `Venice.swift:699`).
/// An entry that does not read is left out.
fn venice_door_list(listed: &[u8], all_tiers: bool) -> Result<Vec<u8>, DoorFailure> {
    #[derive(Deserialize)]
    struct Listed {
        data: Vec<Value>,
    }
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        #[serde(rename = "type")]
        kind: String,
        model_spec: Spec,
    }
    #[derive(Deserialize)]
    struct Spec {
        #[serde(rename = "name")]
        _name: String,
        privacy: Privacy,
        offline: bool,
        #[serde(rename = "availableContextTokens")]
        _context: i64,
        capabilities: Capabilities,
        pricing: Prices,
        deprecation: Option<Deprecation>,
    }
    #[derive(Deserialize, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Privacy {
        Private,
        Anonymized,
    }
    #[derive(Deserialize)]
    struct Capabilities {
        #[serde(rename = "supportsTeeAttestation")]
        tee: bool,
    }
    #[derive(Deserialize)]
    struct Prices {
        input: Price,
        output: Price,
    }
    #[derive(Deserialize)]
    struct Price {
        usd: f64,
    }
    #[derive(Deserialize)]
    struct Deprecation {
        #[serde(rename = "autoRemap")]
        auto_remap: bool,
    }

    let listed: Listed =
        serde_json::from_slice(listed).map_err(|_| DoorFailure::invalid_upstream())?;
    let data: Vec<Value> = listed
        .data
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<Entry>(entry).ok())
        .filter(|entry| {
            let spec = &entry.model_spec;
            entry.kind == "text"
                && !spec.deprecation.as_ref().is_some_and(|d| d.auto_remap)
                && !spec.offline
                && (all_tiers || spec.capabilities.tee || spec.privacy == Privacy::Private)
        })
        .map(|entry| {
            json!({
                "id": entry.id,
                "object": "model",
                "owned_by": "venice-ai",
                "pricing": {
                    "input": entry.model_spec.pricing.input.usd,
                    "output": entry.model_spec.pricing.output.usd,
                },
            })
        })
        .collect();
    Ok(json!({"object": "list", "data": data}).to_string().into_bytes())
}

/// A request to Venice that got no answer. When no connection opened, directly
/// or through Tor, nothing was sent; once one opened, the request may have
/// reached Venice (`hold::nothing_charged` reads the difference). The words
/// name Tor only when the request went over it.
fn venice_send_failure(err: reqwest::Error, via_tor: bool) -> DoorFailure {
    if err.is_connect() {
        DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "venice_unavailable",
            VeniceStopKind::Unreachable.words(via_tor),
        )
        .with_detail(format!("no connection to Venice: {err}"))
    } else {
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "venice_failed",
            VeniceStopKind::Failed.words(via_tor),
        )
        .with_detail(format!("no answer from Venice: {err}"))
    }
}

/// A connected app's Venice request with Venice's privacy settings, unless it
/// names its own: Venice adds no instruction of its own and searches nothing
/// (`Venice.complete`, `Venice.swift:511`).
fn venice_door_body(openai_body: &[u8]) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(openai_body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    fields.entry("venice_parameters").or_insert_with(
        || json!({ "include_venice_system_prompt": false, "enable_web_search": "off" }),
    );
    Ok(Value::Object(fields).to_string().into_bytes())
}

/// A wallet request's answer read whole, up to a megabyte (`Venice.whole`).
async fn venice_whole(mut resp: reqwest::Response) -> Result<Vec<u8>, VeniceStop> {
    let broke_off = || VeniceStop::new(VeniceStopKind::Unreachable, true, "the answer broke off");
    let mut body = Vec::new();
    while let Some(piece) = resp.chunk().await.map_err(|_| broke_off())? {
        body.extend_from_slice(&piece);
        if body.len() > VENICE_WHOLE_LIMIT {
            return Err(VeniceStop::new(
                VeniceStopKind::Failed,
                true,
                "the answer is over a megabyte",
            ));
        }
    }
    Ok(body)
}

/// A connected app's wallet request to Venice that stopped, as the door
/// answers it: Venice's refusals keep their statuses, so a hold is released
/// only when nothing was charged (`hold::nothing_charged`), with the stop's
/// words, naming Tor only when the request went over it.
fn venice_wallet_failure(stop: VeniceStop, via_tor: bool) -> DoorFailure {
    let (status, code) = match stop.kind {
        _ if !stop.sent => (StatusCode::SERVICE_UNAVAILABLE, "venice_unavailable"),
        VeniceStopKind::SignIn | VeniceStopKind::Refused => {
            (StatusCode::UNAUTHORIZED, "venice_unauthorized")
        }
        VeniceStopKind::NoBalance | VeniceStopKind::SpendLimit => {
            (StatusCode::PAYMENT_REQUIRED, "insufficient_funds")
        }
        VeniceStopKind::Gone => (StatusCode::NOT_FOUND, "model_not_found"),
        VeniceStopKind::RateLimit => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        _ => (StatusCode::BAD_GATEWAY, "venice_failed"),
    };
    DoorFailure::new(status, code, stop.kind.words(via_tor))
}

/// Cloak is stopped, so the Sealed VM's sender is not there or not reached and
/// nothing was sent (`Failure.stopped`, `Failure.swift:48`).
pub fn cloak_stopped() -> DoorFailure {
    DoorFailure::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "cloak_stopped",
        "Cloak was paused or stopped. Start it, then try again.",
    )
}

/// A Venice reply that names a model other than the one asked, in the Mac's
/// words (`VeniceStop.Kind.otherModel`, `Venice.swift:280`).
pub(crate) fn venice_other_model() -> DoorFailure {
    DoorFailure::new(
        StatusCode::BAD_GATEWAY,
        "venice_other_model",
        "Venice answered from a different model, so the answer is not shown.",
    )
}

/// A status other than success from Venice, for a request sent with the key,
/// in the words of the wallet's stops (`VeniceStop.Kind.words`).
fn map_venice_http_error(status: reqwest::StatusCode) -> DoorFailure {
    let failure = match status.as_u16() {
        401 | 403 => DoorFailure::new(
            StatusCode::UNAUTHORIZED,
            "venice_unauthorized",
            "Venice didn't accept your key. Replace it in Private Cloud.",
        ),
        402 => DoorFailure::new(
            StatusCode::PAYMENT_REQUIRED,
            "insufficient_funds",
            VeniceStopKind::NoBalance.words(false),
        ),
        404 => DoorFailure::new(
            StatusCode::NOT_FOUND,
            "model_not_found",
            "Venice doesn't offer this model now. Pick another model.",
        ),
        429 => DoorFailure::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            VeniceStopKind::RateLimit.words(false),
        ),
        _ => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "venice_upstream_error",
            "Venice couldn't answer right now. Try again in a moment.",
        ),
    };
    failure.with_detail(format!("Venice answered status {}", status.as_u16()))
}

/// Live cloud transport settings synchronized from `CloakConfig` whenever firewall toggles change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudRouteSettings {
    pub near_tor: bool,
    pub near_require_signature: bool,
    pub near_proof_age_secs: u64,
    pub near_require_pq: bool,
    pub token_tor: bool,
    pub venice_all_tiers: bool,
    pub venice_pays: VenicePays,
}

impl Default for CloudRouteSettings {
    fn default() -> Self {
        Self {
            near_tor: false,
            near_require_signature: false,
            near_proof_age_secs: 600,
            near_require_pq: false,
            token_tor: true,
            venice_all_tiers: false,
            venice_pays: VenicePays::default(),
        }
    }
}

impl CloudRouteSettings {
    pub fn from_config(cfg: &CloakConfig) -> Self {
        Self {
            near_tor: cfg.firewall_snapshot.near_tor,
            near_require_signature: cfg.firewall_snapshot.near_require_signature,
            near_proof_age_secs: cfg.proof_freshness.seconds(),
            near_require_pq: false,
            token_tor: cfg.firewall_snapshot.token_tor,
            venice_all_tiers: cfg.venice_all_tiers,
            venice_pays: cfg.venice_pays,
        }
    }
}

/// What a connected app's Venice request is paid with.
enum VenicePayer {
    Key(String),
    Wallet {
        address: String,
        key: WalletSigningKey,
        sender: Arc<SenderSidecarClient>,
    },
}

/// Live composite `UpstreamAdapter` routing every `DoorRoute` to its real local or cloud
/// transport while honoring live firewall toggles (`near_tor`, `near_require_signature`, `token_tor`)
/// and reading keys strictly from `EncryptedCredentialStore`.
pub struct CompositeUpstreamAdapter {
    local: Arc<LoopbackUpstreamAdapter>,
    credentials: Arc<Mutex<EncryptedCredentialStore>>,
    settings: Arc<Mutex<CloudRouteSettings>>,
    near_sidecar_override: Option<PathBuf>,
    venice_base_url_override: Option<String>,
    tor_socks_override: Option<SocketAddr>,
    sender_client: Mutex<Option<Arc<SenderSidecarClient>>>,
    vm_sender_client: Mutex<Option<Arc<SenderSidecarClient>>>,
    tempo_deposit_path: Option<PathBuf>,
    zkapi_client: Mutex<Option<Arc<ZkApiClient>>>,
}

impl CompositeUpstreamAdapter {
    pub fn new(
        local: Arc<LoopbackUpstreamAdapter>,
        credentials: Arc<Mutex<EncryptedCredentialStore>>,
        settings: Arc<Mutex<CloudRouteSettings>>,
    ) -> Self {
        Self {
            local,
            credentials,
            settings,
            near_sidecar_override: None,
            venice_base_url_override: None,
            tor_socks_override: None,
            sender_client: Mutex::new(None),
            vm_sender_client: Mutex::new(None),
            tempo_deposit_path: None,
            zkapi_client: Mutex::new(None),
        }
    }

    pub fn with_near_sidecar_override(mut self, path: Option<PathBuf>) -> Self {
        self.near_sidecar_override = path;
        self
    }

    pub fn with_venice_base_url_override(mut self, base_url: Option<String>) -> Self {
        self.venice_base_url_override = base_url;
        self
    }

    pub fn with_tor_socks_override(mut self, addr: Option<SocketAddr>) -> Self {
        self.tor_socks_override = addr;
        self
    }

    pub fn with_tempo_deposit_path(mut self, path: Option<PathBuf>) -> Self {
        self.tempo_deposit_path = path;
        self
    }

    pub fn with_zkapi_client(self, client: Option<Arc<ZkApiClient>>) -> Self {
        if let Ok(mut guard) = self.zkapi_client.lock() {
            *guard = client;
        }
        self
    }

    /// The payment helper on this device, which goes direct: it carries
    /// Venice and Boundless requests while "Route through Tor" is off.
    pub fn set_sender_client(&self, client: Option<Arc<SenderSidecarClient>>) {
        if let Ok(mut guard) = self.sender_client.lock() {
            *guard = client;
        }
    }

    /// The Sealed VM's sender on port 8020, there while Cloak runs: it
    /// carries Venice and Boundless requests while "Route through Tor" is on.
    pub fn set_vm_sender_client(&self, client: Option<Arc<SenderSidecarClient>>) {
        if let Ok(mut guard) = self.vm_sender_client.lock() {
            *guard = client;
        }
    }

    pub fn vm_sender_client(&self) -> Option<Arc<SenderSidecarClient>> {
        self.vm_sender_client.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_zkapi_client(&self, client: Option<Arc<ZkApiClient>>) {
        if let Ok(mut guard) = self.zkapi_client.lock() {
            *guard = client;
        }
    }

    pub fn sync_from_config(&self, cfg: &CloakConfig) {
        if let Ok(mut guard) = self.settings.lock() {
            *guard = CloudRouteSettings::from_config(cfg);
        }
    }

    fn current_settings(&self) -> CloudRouteSettings {
        self.settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn build_near_client(&self) -> Result<NearSidecarClient, DoorFailure> {
        let client = match &self.near_sidecar_override {
            Some(path) => NearSidecarClient::new(path),
            None => NearSidecarClient::discover()?,
        };
        Ok(client.with_tor_socks_override(self.tor_socks_override))
    }

    /// A Venice client with a Tor identity of its own for each request: the
    /// door keeps no conversation to give one to.
    fn build_venice_client(&self, use_tor: bool) -> VeniceClient {
        let identity = fresh_64_hex_identity();
        let client = match &self.venice_base_url_override {
            Some(base) => VeniceClient::with_base_url(base, use_tor, identity),
            None => VeniceClient::new(use_tor, identity),
        };
        client.with_tor_socks_override(self.tor_socks_override)
    }

    fn near_api_key(&self) -> Option<String> {
        self.credentials
            .lock()
            .ok()
            .and_then(|c| c.near_api_key().map(str::to_string))
    }

    fn venice_api_key(&self) -> Option<String> {
        self.credentials
            .lock()
            .ok()
            .and_then(|c| c.venice_api_key().map(str::to_string))
    }

    /// What pays Venice, as Pay with says (`veniceComplete`,
    /// `RegentsCloakApp.swift:703`): the saved key, or the Venice wallet and
    /// the payment helper that signs for it. The wallet's way never reads
    /// the saved key.
    fn venice_payer(&self, pays: VenicePays, token_tor: bool) -> Result<VenicePayer, DoorFailure> {
        match pays {
            VenicePays::Key => self.venice_api_key().map(VenicePayer::Key).ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::UNAUTHORIZED,
                    "venice_api_key_missing",
                    VENICE_KEY_WORDS,
                )
            }),
            VenicePays::Wallet => {
                let wallet = self.credentials.lock().ok().and_then(|c| {
                    c.wallet_address_for_kind(WalletKind::Venice)
                        .map(str::to_string)
                        .zip(c.wallet_signing_key_for_kind(WalletKind::Venice))
                });
                let Some((address, key)) = wallet else {
                    return Err(DoorFailure::new(
                        StatusCode::PAYMENT_REQUIRED,
                        "venice_wallet_required",
                        VENICE_WALLET_WORDS,
                    ));
                };
                let sender = self.sender(token_tor, || {
                    DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "sender_sidecar_unavailable",
                        "Venice isn't ready yet. Send one message in a Venice chat in Cloak to start it, then try again.",
                    )
                })?;
                Ok(VenicePayer::Wallet {
                    address,
                    key,
                    sender,
                })
            }
        }
    }

    fn tempo_private_key(&self) -> Option<WalletSigningKey> {
        self.credentials
            .lock()
            .ok()
            .and_then(|c| c.wallet_signing_key_for_kind(WalletKind::Tempo))
    }

    /// The sender a Venice or Boundless request goes through, as "Route
    /// through Tor" says: with it on, the Sealed VM's, so nothing is sent
    /// while Cloak is stopped (`Failure.stopped`); with it off, the helper on
    /// this device.
    fn sender(
        &self,
        token_tor: bool,
        no_helper: impl FnOnce() -> DoorFailure,
    ) -> Result<Arc<SenderSidecarClient>, DoorFailure> {
        if token_tor {
            self.vm_sender_client().ok_or_else(cloak_stopped)
        } else {
            self.sender_client
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .ok_or_else(no_helper)
        }
    }

    fn current_zkapi_client(&self) -> Option<Arc<ZkApiClient>> {
        self.zkapi_client.lock().ok().and_then(|g| g.clone())
    }

    fn load_tempo_deposit(&self) -> Option<Value> {
        let path = self.tempo_deposit_path.as_ref()?;
        let bytes = std::fs::read(path).ok()?;
        let val: Value = serde_json::from_slice(&bytes).ok()?;
        if val.is_null() { None } else { Some(val) }
    }
}

impl UpstreamAdapter for CompositeUpstreamAdapter {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local.list_models(route).await,
                DoorRoute::Near => {
                    let s = self.current_settings();
                    let client = self.build_near_client()?;
                    client.models(s.near_tor, s.near_require_pq).await
                }
                DoorRoute::Venice => {
                    // Venice lists its models to anyone; the door lists them only
                    // with what Pay with sends with.
                    let s = self.current_settings();
                    self.venice_payer(s.venice_pays, s.token_tor)?;
                    let client = self.build_venice_client(s.token_tor);
                    venice_door_list(&client.fetch_text_models().await?, s.venice_all_tiers)
                }
                DoorRoute::Tempo => {
                    let s = self.current_settings();
                    let sender = self.sender(s.token_tor, || {
                        DoorFailure::new(
                            StatusCode::PAYMENT_REQUIRED,
                            "tempo_wallet_required",
                            "Boundless isn't ready. Set up a Tempo wallet with USDC.e in Private Cloud, then send one message in a Boundless chat in Cloak.",
                        )
                    })?;
                    sender.list_boundless_models().await
                }
                DoorRoute::Zkapi => {
                    if let Some(zkapi) = self.current_zkapi_client() {
                        return zkapi.list_models().await;
                    }
                    Err(DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "zkapi_requires_sealed_vm",
                        SEALED_VM_WORDS,
                    ))
                }
            }
        })
    }

    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local.complete(route, openai_body).await,
                DoorRoute::Near => {
                    let s = self.current_settings();
                    let key = self.near_api_key().ok_or_else(|| {
                        DoorFailure::new(
                            StatusCode::UNAUTHORIZED,
                            "near_api_key_missing",
                            NEAR_KEY_WORDS,
                        )
                    })?;
                    let model = serde_json::from_slice::<Value>(&openai_body)
                        .ok()
                        .and_then(|v| v.get("model")?.as_str().map(str::to_string))
                        .filter(|m| !m.trim().is_empty() && m != "cloak-local")
                        .unwrap_or_else(|| DEFAULT_NEAR_MODEL.to_string());
                    let client = self.build_near_client()?;
                    let result = client
                        .ask(
                            &model,
                            &key,
                            &openai_body,
                            s.near_tor,
                            s.near_proof_age_secs,
                            s.near_require_pq,
                            s.near_require_signature,
                        )
                        .await?;
                    Ok(result.reply_bytes)
                }
                DoorRoute::Venice => {
                    let s = self.current_settings();
                    let client = self.build_venice_client(s.token_tor);
                    let openai_body = venice_door_body(&openai_body)?;
                    match self.venice_payer(s.venice_pays, s.token_tor)? {
                        VenicePayer::Key(key) => client.chat_completions(&key, &openai_body).await,
                        // A sign-in for this one request, signed by the payment
                        // helper, which keeps the wallet's key on this PC.
                        VenicePayer::Wallet {
                            address,
                            key,
                            sender,
                        } => {
                            let sign_in = sender
                                .venice_sign_in(&key, &address, &client.chat_url())
                                .await
                                .map_err(|stop| venice_wallet_failure(stop, s.token_tor))?;
                            client
                                .wallet_chat_completions(&sign_in, &openai_body)
                                .await
                                .map_err(|stop| venice_wallet_failure(stop, s.token_tor))
                        }
                    }
                }
                DoorRoute::Tempo => {
                    let Some(key) = self.tempo_private_key() else {
                        return Err(DoorFailure::new(
                            StatusCode::PAYMENT_REQUIRED,
                            "tempo_wallet_required",
                            "Boundless needs a Tempo wallet with USDC.e. Set one up in Private Cloud, then try again.",
                        ));
                    };
                    let sender = self.sender(self.current_settings().token_tor, || {
                        DoorFailure::new(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "sender_sidecar_unavailable",
                            "Boundless isn't running yet. Send one message in a Boundless chat in Cloak to start it, then try again.",
                        )
                    })?;
                    let deposit = self.load_tempo_deposit();
                    let deposit_path = self.tempo_deposit_path.clone();
                    sender
                        .boundless_chat_completion(
                            &key,
                            deposit,
                            &openai_body,
                            None,
                            false,
                            move |new_state| {
                                if let Some(path) = &deposit_path {
                                    write_owner_only_atomically(path, new_state)
                                        .map_err(|e| e.to_string())?;
                                }
                                Ok(())
                            },
                        )
                        .await
                }
                DoorRoute::Zkapi => {
                    if let Some(zkapi) = self.current_zkapi_client() {
                        return zkapi
                            .chat_completion(&openai_body, None, std::future::pending())
                            .await;
                    }
                    Err(DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "zkapi_requires_sealed_vm",
                        SEALED_VM_WORDS,
                    ))
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use cloak_core::SecretStore;
    use tokio::net::TcpListener;

    #[test]
    fn parses_near_helper_protocol_answers_and_hybrid_pqc() {
        let passed = json!({
            "answer": "passed",
            "sent": false,
            "proof": {
                "passed_at": 1764630000u64,
                "model_servers": 3,
                "gpus": 8,
                "model_key": "aa".repeat(32),
                "gateway_tls_key_sha256": "bb".repeat(32),
                "tls_protocol": "TLS 1.3",
                "tls_cipher_suite": "TLS13_AES_256_GCM_SHA384",
                "tls_key_exchange": "X25519MLKEM768"
            }
        });
        let proof = parse_near_check_answer(&passed, false).unwrap();
        assert_eq!(proof.model_servers, 3);
        assert_eq!(proof.gpus, 8);
        assert!(proof.hybrid_pqc);
        assert!(proof.summary().contains("PQ-TLS"));

        let replied = json!({
            "answer": "replied",
            "sent": true,
            "proof": passed["proof"],
            "reply": {
                "id": "chatcmpl-near-1",
                "choices": [{"message": {"role": "assistant", "content": "ok"}}]
            },
            "signature": {
                "status": "verified",
                "kind": "provider_tee",
                "chat_id": "chatcmpl-near-1",
                "signing_algo": "ed25519",
                "signing_address": "0xabc",
                "request_hash": "11",
                "response_hash": "22"
            }
        });
        let completion = parse_near_ask_answer(&replied, false).unwrap();
        assert!(matches!(
            completion.signature,
            NearResponseSignature::Verified {
                kind: NearSigner::ModelServer,
                ..
            }
        ));

        let tampered = json!({
            "answer": "stopped",
            "sent": true,
            "stop": "reply",
            "text": "the reply was refused: response signature failed verification: wrong signer"
        });
        let stop = parse_near_ask_answer(&tampered, false).unwrap_err();
        assert!(stop.sent);
        assert_eq!(stop.signature_block, Some(NearSignatureBlock::Invalid));

        let stopped = json!({
            "answer": "stopped",
            "sent": false,
            "stop": "refused",
            "text": "Intel quote MRTD mismatch"
        });
        let err = parse_near_check_answer(&stopped, false).unwrap_err();
        assert_eq!(err.code, "attestation_failed");
        assert_eq!(err.status, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn venice_client_and_composite_adapter_work_with_live_mock_and_fail_closed_tor() {
        let mock_venice = Router::new()
            .route(
                "/models",
                get(|headers: HeaderMap| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != "Bearer venice-test-key" {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "bad key"})));
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "object": "list",
                            "data": [{"id": "llama-3.3-70b"}, {"id": "qwen3-235b"}]
                        })),
                    )
                }),
            )
            .route(
                "/chat/completions",
                post(|headers: HeaderMap, body: bytes::Bytes| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != "Bearer venice-test-key" {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "bad key"})));
                    }
                    let req: Value = serde_json::from_slice(&body).unwrap();
                    let msg = req["messages"][0]["content"].as_str().unwrap_or("");
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "id": "chatcmpl-venice-1",
                            "choices": [{
                                "index": 0,
                                "finish_reason": "stop",
                                "message": { "role": "assistant", "content": format!("Venice: {msg}") }
                            }]
                        })),
                    )
                }),
            );

        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_venice).await;
        });

        let base_url = format!("http://127.0.0.1:{port}");
        let direct_client = VeniceClient::with_base_url(&base_url, false, fresh_64_hex_identity());
        let models = direct_client.fetch_models("venice-test-key").await.unwrap();
        assert_eq!(models.model_ids, vec!["llama-3.3-70b", "qwen3-235b"]);
        assert!(!models.via_tor);

        // Wrong key rejected cleanly
        let bad = direct_client.fetch_models("wrong-key").await.unwrap_err();
        assert_eq!(bad.status, StatusCode::UNAUTHORIZED);

        // Fail-closed Tor when use_tor=true and non-loopback override / unreachable Tor
        let tor_client = VeniceClient::with_base_url(&base_url, true, fresh_64_hex_identity())
            .with_tor_socks_override(Some(SocketAddr::from(([192, 168, 1, 1], 9050))));
        let tor_err = tor_client.fetch_models("venice-test-key").await.unwrap_err();
        assert_eq!(tor_err.code, "tor_unavailable");
        assert_eq!(tor_err.status, StatusCode::SERVICE_UNAVAILABLE);

        // CompositeUpstreamAdapter routing Venice + honest Tempo/zkAPI responses
        let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(
            dir.path().join("credentials.enc"),
            SecretStore::new(dir.path()),
        )
        .unwrap();
        creds
            .set_venice_api_key(Some("venice-test-key".to_string()))
            .unwrap();

        let local = Arc::new(LoopbackUpstreamAdapter::new(None).unwrap());
        let settings = Arc::new(Mutex::new(CloudRouteSettings {
            token_tor: false,
            venice_pays: VenicePays::Key,
            ..Default::default()
        }));
        let composite = CompositeUpstreamAdapter::new(
            local,
            Arc::new(Mutex::new(creds)),
            settings,
        )
        .with_venice_base_url_override(Some(base_url));

        let reply = composite
            .complete(
                DoorRoute::Venice,
                br#"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"hello"}]}"#
                    .to_vec(),
            )
            .await
            .unwrap();
        let reply_json: Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(
            reply_json["choices"][0]["message"]["content"].as_str(),
            Some("Venice: hello")
        );

        let tempo_err = composite.list_models(DoorRoute::Tempo).await.unwrap_err();
        assert_eq!(tempo_err.code, "tempo_wallet_required");
        let zkapi_err = composite.list_models(DoorRoute::Zkapi).await.unwrap_err();
        assert_eq!(zkapi_err.code, "zkapi_requires_sealed_vm");

        server_task.abort();
    }

    #[test]
    fn the_door_lists_venices_private_models_with_their_prices() {
        let spec = |privacy: &str, tee: bool, offline: bool, input: f64, output: f64| {
            json!({
                "name": "Model",
                "privacy": privacy,
                "offline": offline,
                "availableContextTokens": 131_072,
                "capabilities": {"supportsTeeAttestation": tee},
                "pricing": {"input": {"usd": input}, "output": {"usd": output}},
            })
        };
        let mut remapped = spec("private", false, false, 0.7, 2.8);
        remapped["deprecation"] = json!({"autoRemap": true});
        let mut retiring = spec("private", false, false, 0.2, 0.9);
        retiring["deprecation"] = json!({"autoRemap": false});
        let venice = json!({
            "object": "list",
            "type": "text",
            "data": [
                {"id": "private-model", "type": "text", "model_spec": spec("private", false, false, 0.5, 2.0)},
                {"id": "tee-model", "type": "text", "model_spec": spec("anonymized", true, false, 0.45, 3.6)},
                {"id": "retiring-model", "type": "text", "model_spec": retiring},
                {"id": "anonymous-model", "type": "text", "model_spec": spec("anonymized", false, false, 3.6, 18.0)},
                {"id": "offline-model", "type": "text", "model_spec": spec("private", false, true, 0.4, 1.6)},
                {"id": "remapped-model", "type": "text", "model_spec": remapped},
                {"id": "image-model", "type": "image", "model_spec": spec("private", false, false, 0.1, 0.1)},
                {"id": "unpriced-model", "type": "text", "model_spec": {"name": "Model", "privacy": "private"}},
                {"id": "unknown-tier", "type": "text", "model_spec": spec("e2ee", false, false, 0.1, 0.1)},
            ],
        });

        let ids = |list: &[u8]| -> Vec<String> {
            let door: Value = serde_json::from_slice(list).unwrap();
            door["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["id"].as_str().unwrap().to_string())
                .collect()
        };
        let list = venice_door_list(venice.to_string().as_bytes(), false).unwrap();
        let door: Value = serde_json::from_slice(&list).unwrap();
        assert_eq!(ids(&list), ["private-model", "tee-model", "retiring-model"]);
        // Show all Venice tiers adds the Anonymous model, and nothing else.
        let all = venice_door_list(venice.to_string().as_bytes(), true).unwrap();
        assert_eq!(
            ids(&all),
            ["private-model", "tee-model", "retiring-model", "anonymous-model"]
        );
        assert_eq!(
            door["data"][0],
            json!({
                "id": "private-model",
                "object": "model",
                "owned_by": "venice-ai",
                "pricing": {"input": 0.5, "output": 2.0},
            })
        );

        // The hold and the charge use Venice's prices, not the fallback ones.
        let pricing = crate::hold::Pricing::in_list(&list, "private-model");
        assert!(pricing.is_some());
        let completion = br#"{"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#;
        assert_eq!(crate::hold::charge(completion, pricing, 50_000), 500 + 1_000);
        assert_eq!(crate::hold::charge(completion, None, 50_000), 5_000 + 7_500);

        assert_eq!(
            venice_door_list(b"<html>", false).unwrap_err().code,
            "invalid_upstream_response"
        );
    }

    #[tokio::test]
    async fn each_venice_payment_carries_only_its_own_credential() {
        // A fake Venice that records what each chat request carried. A sign-in
        // it is told to find unfunded gets a bare 402, and one it is told to
        // turn down gets its challenge for credentials.
        type Carried = (Option<String>, Option<String>);
        let seen = Arc::new(Mutex::new(Vec::<Carried>::new()));
        let record = Arc::clone(&seen);
        let app = Router::new().route(
            "/api/v1/chat/completions",
            post(move |headers: HeaderMap| {
                let record = Arc::clone(&record);
                async move {
                    let header = |name: &str| {
                        headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
                    };
                    let carried = (header("authorization"), header("sign-in-with-x"));
                    record.lock().unwrap().push(carried.clone());
                    match carried.1.as_deref() {
                        Some("unfunded") => (StatusCode::PAYMENT_REQUIRED, "{}"),
                        Some("turned-down") => {
                            (StatusCode::PAYMENT_REQUIRED, r#"{"authOptions":["x402"]}"#)
                        }
                        _ => (
                            StatusCode::OK,
                            "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                        ),
                    }
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let venice = VeniceClient::with_base_url(
            format!("http://{addr}/api/v1"),
            false,
            fresh_64_hex_identity(),
        );
        assert_eq!(venice.chat_url(), format!("http://{addr}/api/v1/chat/completions"));
        let body = br#"{"model":"m","messages":[],"stream":true}"#;

        let by_key = venice
            .stream_chat_completions("venice-key", "m", body, |_| {})
            .await
            .unwrap();
        assert_eq!(by_key.text, "hi");
        let by_wallet = venice
            .stream_wallet_chat_completions("signed", "m", body, |_| {})
            .await
            .unwrap();
        assert_eq!(by_wallet.text, "hi");
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (Some("Bearer venice-key".to_string()), None),
                (None, Some("signed".to_string())),
            ]
        );

        // A 402 is "no funds", or "sign-in refused" when it asks for credentials;
        // either way the request reached Venice.
        for (sign_in, kind) in [
            ("unfunded", VeniceStopKind::NoBalance),
            ("turned-down", VeniceStopKind::SignIn),
        ] {
            let stop = venice
                .stream_wallet_chat_completions(sign_in, "m", body, |_| {})
                .await
                .unwrap_err();
            assert_eq!((stop.kind, stop.sent), (kind, true));
        }

        // Nothing listening: the wallet's request cannot have left.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        let stop = VeniceClient::with_base_url(
            format!("http://{closed_addr}"),
            false,
            fresh_64_hex_identity(),
        )
            .stream_wallet_chat_completions("signed", "m", body, |_| {})
            .await
            .unwrap_err();
        assert_eq!((stop.kind, stop.sent), (VeniceStopKind::Unreachable, false));
    }

    #[tokio::test]
    async fn a_venice_failure_says_whether_the_request_left_this_pc() {
        // Nothing listens, directly or as Tor's proxy: no connection opened.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        let direct = VeniceClient::with_base_url(
            format!("http://{closed_addr}"),
            false,
            fresh_64_hex_identity(),
        );
        let err = direct.chat_completions("k", b"{}").await.unwrap_err();
        assert_eq!(err.code, "venice_unavailable");
        assert!(crate::hold::nothing_charged(&err));
        let via_tor =
            VeniceClient::with_base_url("http://venice.invalid", true, fresh_64_hex_identity())
                .with_tor_socks_override(Some(closed_addr));
        let err = via_tor.chat_completions("k", b"{}").await.unwrap_err();
        assert_eq!(err.code, "venice_unavailable");
        assert!(crate::hold::nothing_charged(&err));

        // The connection opened and closed after the request: it may have reached Venice.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 4096];
            let _ = stream.read(&mut request).await;
        });
        let cut = VeniceClient::with_base_url(
            format!("http://{open_addr}"),
            false,
            fresh_64_hex_identity(),
        );
        let err = cut.chat_completions("k", b"{}").await.unwrap_err();
        assert_eq!(err.code, "venice_failed");
        assert!(!crate::hold::nothing_charged(&err));
    }

    #[tokio::test]
    async fn venice_over_tor_signs_in_to_tor_with_its_identity() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // A fake Tor proxy that takes each SOCKS5 user name and password,
        // passes them on, and then connects nowhere.
        let socks = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks.local_addr().unwrap();
        let (tx, mut names) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = socks.accept().await {
                let mut greeting = [0u8; 2];
                stream.read_exact(&mut greeting).await.unwrap();
                let mut methods = vec![0u8; greeting[1] as usize];
                stream.read_exact(&mut methods).await.unwrap();
                stream.write_all(&[5, 2]).await.unwrap();
                let mut head = [0u8; 2];
                stream.read_exact(&mut head).await.unwrap();
                let mut user = vec![0u8; head[1] as usize];
                stream.read_exact(&mut user).await.unwrap();
                let mut length = [0u8; 1];
                stream.read_exact(&mut length).await.unwrap();
                let mut password = vec![0u8; length[0] as usize];
                stream.read_exact(&mut password).await.unwrap();
                stream.write_all(&[1, 0]).await.unwrap();
                let _ = tx.send((
                    String::from_utf8(user).unwrap(),
                    String::from_utf8(password).unwrap(),
                ));
                let mut connect = [0u8; 512];
                let _ = stream.read(&mut connect).await;
                let _ = stream.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            }
        });

        // A chat's client carries the chat's identity, with the Mac's password.
        let identity = fresh_64_hex_identity();
        let err = VeniceClient::with_base_url("http://venice.invalid", true, identity.clone())
            .with_tor_socks_override(Some(socks_addr))
            .fetch_text_models()
            .await
            .unwrap_err();
        assert_eq!(err.code, "venice_unavailable");
        assert_eq!(names.recv().await.unwrap(), (identity, "cloak".to_string()));

        // The door gives each request an identity of its own.
        let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(
            dir.path().join("creds.sealed"),
            SecretStore::new(dir.path()),
        )
        .unwrap();
        creds.set_venice_api_key(Some("venice-key".to_string())).unwrap();
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            Arc::new(Mutex::new(creds)),
            Arc::new(Mutex::new(CloudRouteSettings {
                venice_pays: VenicePays::Key,
                ..Default::default()
            })),
        )
        .with_venice_base_url_override(Some("http://venice.invalid".to_string()))
        .with_tor_socks_override(Some(socks_addr));
        let mut seen = Vec::new();
        for _ in 0..2 {
            adapter.list_models(DoorRoute::Venice).await.unwrap_err();
            let (name, password) = names.recv().await.unwrap();
            assert_eq!((name.len(), password.as_str()), (64, "cloak"));
            seen.push(name);
        }
        assert_ne!(seen[0], seen[1]);
    }

    /// With "Route through Tor" on, Boundless goes through the Sealed VM's
    /// sender, and nothing is sent while Cloak is stopped; with it off, it
    /// goes through the helper on this device. Neither stands in for the other.
    #[tokio::test]
    async fn boundless_goes_through_the_sealed_vm_with_tor_on_and_the_helper_with_it_off() {
        use crate::sender::{
            SENDER_FRAME_ANSWER, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame,
            write_wire_frame,
        };
        use crate::zkapi::PayStream;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // A sender that lists one model, named after the sender.
        fn fake_sender(name: &'static str) -> SocketAddr {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                    let Some((SENDER_FRAME_REQUEST, _)) = read_wire_frame(&mut stream).unwrap()
                    else {
                        continue;
                    };
                    let reply = json!({"ok": {"models": {"object": "list", "data": [{"id": name}]}}});
                    write_wire_frame(
                        &mut stream,
                        SENDER_FRAME_ANSWER,
                        &serde_json::to_vec(&reply).unwrap(),
                    )
                    .unwrap();
                }
            });
            addr
        }
        // A client whose opener counts each connection it opens.
        fn counted(addr: SocketAddr, opened: &Arc<AtomicUsize>) -> Arc<SenderSidecarClient> {
            let opened = Arc::clone(opened);
            Arc::new(SenderSidecarClient::with_opener(Arc::new(move || {
                opened.fetch_add(1, Ordering::SeqCst);
                let stream = std::net::TcpStream::connect(addr).map_err(|_| cloak_stopped())?;
                Ok(Box::new(stream) as Box<dyn PayStream>)
            })))
        }

        let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(
            dir.path().join("creds.sealed"),
            SecretStore::new(dir.path()),
        )
        .unwrap();
        creds.create_wallet(WalletKind::Tempo, "Tempo").unwrap();
        let settings = Arc::new(Mutex::new(CloudRouteSettings::default()));
        assert!(settings.lock().unwrap().token_tor);
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            Arc::new(Mutex::new(creds)),
            Arc::clone(&settings),
        );
        let (vm_opened, helper_opened) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        adapter.set_sender_client(Some(counted(fake_sender("helper"), &helper_opened)));
        let opened = || (vm_opened.load(Ordering::SeqCst), helper_opened.load(Ordering::SeqCst));

        // Tor on and Cloak stopped: nothing is sent, and the helper is not used.
        let err = adapter.list_models(DoorRoute::Tempo).await.unwrap_err();
        assert_eq!(err.code, "cloak_stopped");
        let ask = br#"{"model":"m","messages":[]}"#.to_vec();
        let err = adapter.complete(DoorRoute::Tempo, ask).await.unwrap_err();
        assert_eq!(err.code, "cloak_stopped");
        assert!(crate::hold::nothing_charged(&err));
        assert_eq!(opened(), (0, 0));

        // Tor on and Cloak running: the Sealed VM's sender answers.
        adapter.set_vm_sender_client(Some(counted(fake_sender("vm"), &vm_opened)));
        let models = adapter.list_models(DoorRoute::Tempo).await.unwrap();
        assert!(String::from_utf8_lossy(&models).contains(r#""vm""#));
        assert_eq!(opened(), (1, 0));

        // Tor off: the helper answers, never the Sealed VM.
        settings.lock().unwrap().token_tor = false;
        let models = adapter.list_models(DoorRoute::Tempo).await.unwrap();
        assert!(String::from_utf8_lossy(&models).contains(r#""helper""#));
        assert_eq!(opened(), (1, 1));
    }

    #[tokio::test]
    async fn a_connected_apps_venice_request_pays_as_pay_with_says() {
        use crate::sender::{
            SENDER_FRAME_ANSWER, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame,
            write_wire_frame,
        };

        // A fake Venice that records what each chat request carried, and
        // finds the wallet unfunded for the model "unfunded".
        type Carried = (Option<String>, Option<String>);
        let seen = Arc::new(Mutex::new(Vec::<Carried>::new()));
        let record = Arc::clone(&seen);
        let app = Router::new().route(
            "/chat/completions",
            post(move |headers: HeaderMap, body: bytes::Bytes| {
                let record = Arc::clone(&record);
                async move {
                    let header = |name: &str| {
                        headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
                    };
                    record
                        .lock()
                        .unwrap()
                        .push((header("authorization"), header("sign-in-with-x")));
                    let asked: Value = serde_json::from_slice(&body).unwrap();
                    if asked["model"] == "unfunded" {
                        return (StatusCode::PAYMENT_REQUIRED, "{}");
                    }
                    (
                        StatusCode::OK,
                        r#"{"choices":[{"message":{"role":"assistant","content":"paid"}}]}"#,
                    )
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let venice_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        // The key is saved and Pay with is on Wallet.
        let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(
            dir.path().join("creds.sealed"),
            SecretStore::new(dir.path()),
        )
        .unwrap();
        creds.set_venice_api_key(Some("venice-key".to_string())).unwrap();
        let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings {
            token_tor: false,
            venice_pays: VenicePays::Wallet,
            ..Default::default()
        }));
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            Arc::clone(&creds),
            Arc::clone(&settings),
        )
        .with_venice_base_url_override(Some(format!("http://{venice_addr}")));
        let ask = |model: &str| format!(r#"{{"model":"{model}","messages":[]}}"#).into_bytes();

        // No wallet: refused before anything is sent, never paid with the key.
        let err = adapter.complete(DoorRoute::Venice, ask("m")).await.unwrap_err();
        assert_eq!(err.code, "venice_wallet_required");
        assert!(crate::hold::nothing_charged(&err));
        let err = adapter.list_models(DoorRoute::Venice).await.unwrap_err();
        assert_eq!(err.code, "venice_wallet_required");

        // A wallet but no payment helper to sign for it: still nothing sent.
        creds
            .lock()
            .unwrap()
            .create_wallet(WalletKind::Venice, "Venice")
            .unwrap();
        let err = adapter.complete(DoorRoute::Venice, ask("m")).await.unwrap_err();
        assert_eq!(err.code, "sender_sidecar_unavailable");
        assert!(crate::hold::nothing_charged(&err));
        assert!(seen.lock().unwrap().is_empty());

        // A payment helper that signs each sign-in it is asked for.
        let sender_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let sender_addr = sender_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in sender_listener.incoming().flatten() {
                write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                let Some((SENDER_FRAME_REQUEST, payload)) = read_wire_frame(&mut stream).unwrap()
                else {
                    continue;
                };
                let req: Value = serde_json::from_slice(&payload).unwrap();
                let reply = match req["op"].as_str() {
                    Some("venice_sign") => json!({"ok": {"signature": "0xsig"}}),
                    _ => json!({"stop": {"code": "failed", "detail": "bad op"}}),
                };
                write_wire_frame(
                    &mut stream,
                    SENDER_FRAME_ANSWER,
                    &serde_json::to_vec(&reply).unwrap(),
                )
                .unwrap();
            }
        });
        adapter.set_sender_client(Some(Arc::new(
            SenderSidecarClient::connect_tcp(sender_addr).unwrap(),
        )));

        // Paid from the wallet: the request carries a sign-in and no key.
        let reply = adapter.complete(DoorRoute::Venice, ask("m")).await.unwrap();
        assert!(String::from_utf8_lossy(&reply).contains("paid"));
        // Venice finds the wallet unfunded: nothing was charged, and the
        // words say what to do without naming Tor, which is off.
        let err = adapter.complete(DoorRoute::Venice, ask("unfunded")).await.unwrap_err();
        assert_eq!(err.code, "insufficient_funds");
        assert!(crate::hold::nothing_charged(&err));
        assert_eq!(err.message, VeniceStopKind::NoBalance.words(false));

        // Pay with on Key: the key alone.
        settings.lock().unwrap().venice_pays = VenicePays::Key;
        adapter.complete(DoorRoute::Venice, ask("m")).await.unwrap();

        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 3);
        for (key, sign_in) in &seen[..2] {
            assert_eq!(key, &None);
            assert!(sign_in.is_some());
        }
        assert_eq!(seen[2], (Some("Bearer venice-key".to_string()), None));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn near_sidecar_client_executes_real_subprocess_protocol() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let mock_bin = dir.path().join("mock-cloak-near");
        let script = r#"#!/bin/sh
n=0
while IFS= read -r line; do
n=$((n+1))
case "$line" in
  *'"request":"check"'*)
    printf '{"answer":"passed","sent":false,"proof":{"passed_at":1764630000,"model_servers":2,"gpus":4,"model_key":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","gateway_tls_key_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","tls_protocol":"TLS 1.3","tls_key_exchange":"X25519MLKEM768"}}\n'
    ;;
  *'"request":"ask"'*)
    printf '{"answer":"replied","sent":true,"proof":{"passed_at":1764630000,"model_servers":2,"gpus":4,"model_key":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","gateway_tls_key_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","tls_protocol":"TLS 1.3","tls_key_exchange":"X25519MLKEM768"},"reply":{"id":"chatcmpl-1","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Attested reply"}}]},"signature":{"status":"verified","kind":"provider_tee","chat_id":"chatcmpl-1","signing_algo":"ed25519","signing_address":"0x123","request_hash":"11","response_hash":"22"}}\n'
    ;;
  *)
    printf '{"answer":"models","sent":false,"models":{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B"},{"id":"line-%s"}]}}\n' "$n"
    ;;
esac
done
"#;
        std::fs::write(&mock_bin, script).unwrap();
        std::fs::set_permissions(&mock_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let client = NearSidecarClient::new(&mock_bin);

        let models = client.models(false, false).await.unwrap();
        assert!(String::from_utf8_lossy(&models).contains("Qwen/Qwen3.8-27B"));

        let proof = client.check("Qwen/Qwen3.8-27B", false, 600, false).await.unwrap();
        assert_eq!(proof.gpus, 4);
        assert!(proof.hybrid_pqc);

        let res = client
            .ask(
                "Qwen/Qwen3.8-27B",
                "near-test-key",
                br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}]}"#,
                false,
                600,
                false,
                true,
            )
            .await
            .unwrap();
        assert!(matches!(
            res.signature,
            NearResponseSignature::Verified { .. }
        ));
        assert!(String::from_utf8_lossy(&res.reply_bytes).contains("Attested reply"));

        // One helper answered every line, so the proof it keeps for
        // `proof_age` is used again.
        let models = client.models(false, false).await.unwrap();
        assert!(String::from_utf8_lossy(&models).contains("line-4"));

        // Tor requested with unreachable / invalid override fails closed with tor_down!
        let tor_client = NearSidecarClient::new(&mock_bin)
            .with_tor_socks_override(Some(SocketAddr::from(([10, 0, 0, 1], 9050))));
        let err = tor_client
            .check("Qwen/Qwen3.8-27B", true, 600, false)
            .await
            .unwrap_err();
        assert_eq!(err.code, "tor_down");
    }

    #[tokio::test]
    async fn composite_adapter_routes_live_tempo_and_zkapi_clients() {
        use crate::sender::{
            SENDER_FRAME_ANSWER, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame,
            write_wire_frame,
        };
        use crate::zkapi::{
            PAY_FRAME_ANSWER, PayAnswerPayload, read_pay_frame, write_pay_frame,
        };

        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(dir.path());
        let mut creds =
            EncryptedCredentialStore::open(dir.path().join("creds.sealed"), store).unwrap();
        creds.create_wallet(WalletKind::Tempo, "Tempo Main").unwrap();

        // Spawn loopback mock cloak-sender server.
        let sender_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let sender_addr = sender_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in sender_listener.incoming().flatten() {
                write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                let Some((SENDER_FRAME_REQUEST, payload)) = read_wire_frame(&mut stream).unwrap()
                else {
                    continue;
                };
                let req: Value = serde_json::from_slice(&payload).unwrap();
                let reply = match req["op"].as_str().unwrap_or("") {
                    "models" => json!({"ok": {"models": {"object": "list", "data": [{"id": "boundless-qwen"}]}}}),
                    "send" => json!({"ok": {"completion": "{\"id\":\"mpp-1\",\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"tempo live\"}}]}"}}),
                    _ => json!({"stop": {"code": "failed", "detail": "bad op"}}),
                };
                write_wire_frame(
                    &mut stream,
                    SENDER_FRAME_ANSWER,
                    &serde_json::to_vec(&reply).unwrap(),
                )
                .unwrap();
            }
        });

        // Spawn loopback mock cloak-pay server.
        let pay_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let pay_addr = pay_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in pay_listener.incoming().flatten() {
                if let Ok(Some((kind, _))) = read_pay_frame(&mut stream) {
                    let body = if kind == b'C' {
                        r#"{"object":"list","data":[{"id":"zk-model"}]}"#.to_string()
                    } else {
                        r#"{"id":"zk-1","choices":[{"message":{"role":"assistant","content":"zkapi live"}}]}"#.to_string()
                    };
                    let ans = serde_json::to_vec(&PayAnswerPayload { status: 200, body }).unwrap();
                    write_pay_frame(&mut stream, PAY_FRAME_ANSWER, &ans).unwrap();
                }
            }
        });

        // Route through Tor is on, so Boundless goes through the Sealed VM's sender.
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            Arc::new(Mutex::new(creds)),
            Arc::new(Mutex::new(CloudRouteSettings::default())),
        )
        .with_tempo_deposit_path(Some(dir.path().join("tempo-deposit.json")))
        .with_zkapi_client(Some(Arc::new(
            ZkApiClient::connect_tcp(pay_addr).unwrap(),
        )));
        adapter.set_vm_sender_client(Some(Arc::new(
            SenderSidecarClient::connect_tcp(sender_addr).unwrap(),
        )));

        let tempo_models = adapter.list_models(DoorRoute::Tempo).await.unwrap();
        assert!(String::from_utf8_lossy(&tempo_models).contains("boundless-qwen"));

        let tempo_reply = adapter
            .complete(
                DoorRoute::Tempo,
                br#"{"model":"boundless-qwen","messages":[]}"#.to_vec(),
            )
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&tempo_reply).contains("tempo live"));

        let zk_models = adapter.list_models(DoorRoute::Zkapi).await.unwrap();
        assert!(String::from_utf8_lossy(&zk_models).contains("zk-model"));

        let zk_reply = adapter
            .complete(
                DoorRoute::Zkapi,
                br#"{"model":"zk-model","messages":[]}"#.to_vec(),
            )
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&zk_reply).contains("zkapi live"));
    }
}
