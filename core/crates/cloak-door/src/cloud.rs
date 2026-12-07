use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use cloak_core::{
    CloakConfig, DoorRoute, EncryptedCredentialStore, SURPLUS_API_ORIGIN, SURPLUS_BASE_USDC,
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SURPLUS_ROUTE_PROBE_MAX_MICRO_USD,
    SURPLUS_ROUTE_PROBE_MAX_TOKENS, SURPLUS_UPTO_PERMIT2_PROXY, SpendPolicy, SurplusCatalogModel,
    SurplusEip3009Transfer, SurplusPaymentGuard, SurplusPaymentScheme, SurplusPermit2Transfer,
    SurplusPrivacyLevel, SurplusProviderCatalog, SurplusRouteObjective, SurplusRouteProbeResult,
    SurplusTurnReceipt, SurplusUpstreamProvider, SurplusX402Terms, VeniceAccountStatus, VenicePays,
    WalletKind, WalletSigningKey, build_surplus_chat_headers, decimal_uint256_from_bytes,
    encode_exact_payment_signature_header, encode_permit2_payment_signature_header,
    is_allowed_surplus_url, sign_eip3009_exact, sign_permit2_upto, surplus_chat_completions_path,
    write_owner_only_atomically,
};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::chat_stream::{ChatStreamError, StreamedReply, read_chat_stream};
use crate::error::DoorFailure;
use crate::sender::{
    SenderSidecarClient, VENICE_API, VeniceAnswer, VeniceStop, VeniceStopKind,
    fresh_64_hex_identity,
};
use crate::server::{BoxFuture, LoopbackUpstreamAdapter, UpstreamAdapter};
use crate::zkapi::ZkApiClient;

pub const DEFAULT_NEAR_MODEL: &str = "Qwen/Qwen3.8-27B";
/// Said when a NEAR turn has no key to send with.
pub const NEAR_KEY_WORDS: &str = "Add your NEAR key in Private Cloud.";
/// Said when a Venice turn has no key to send with.
pub const VENICE_KEY_WORDS: &str = "Add your Venice key in Private Cloud.";
/// Said when a Venice turn paid from the wallet has no wallet to pay from.
pub const VENICE_WALLET_WORDS: &str = "Create a Venice wallet in Private Cloud.";
/// Said when a connected app's NEAR request would go through Tor while Cloak's Tor isn't
/// running (`nearComplete`, `RegentsCloakApp.swift:667`), naming where the switch is here.
const NEAR_TOR_STOPPED_WORDS: &str =
    "Start Cloak to route NEAR AI Gateway through Tor, or turn off Tor for NEAR in Private Cloud.";
/// Said when the NEAR helper quits before it answers (`NearStop.Kind.ended`).
const NEAR_HELPER_QUIT_WORDS: &str = "Cloak's NEAR helper quit before it answered. Try again.";
/// Said when the NEAR helper cannot start (`NearStop.Kind.helper`).
const NEAR_HELPER_START_WORDS: &str =
    "Cloak's NEAR helper didn't start. Install Cloak again, then try again.";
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

    // The installed app keeps its helpers in `binaries`, beside it; the `cloak` command sits
    // in `cli` (Windows) or `/usr/bin` (Linux), beside that folder. Development builds also place
    // helpers beside the executable.
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut candidates = vec![
            parent.join("binaries").join(&bin_name),
            parent.with_file_name("binaries").join(&bin_name),
            parent.join(&bin_name),
        ];
        #[cfg(target_os = "linux")]
        {
            candidates.push(parent.join("../lib/Regents Cloak/binaries").join(&bin_name));
            candidates.push(parent.join("../lib/regents-cloak/binaries").join(&bin_name));
            candidates.push(parent.join("../lib/Regents Cloak").join(&bin_name));
            candidates.push(parent.join("../lib/regents-cloak").join(&bin_name));
        }
        for candidate in candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        for standard in [
            PathBuf::from("/usr/lib/Regents Cloak/binaries").join(&bin_name),
            PathBuf::from("/usr/lib/regents-cloak/binaries").join(&bin_name),
        ] {
            if standard.is_file() {
                return Some(standard);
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
            let staged = dir
                .join("windows")
                .join("src-tauri")
                .join("target")
                .join("cloud-binaries")
                .join(&bin_name);
            if staged.is_file() {
                return Some(staged);
            }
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

/// Locates the `cloak-handoff` (`cloak-handoff.exe` on Windows) iOS Companion sidecar binary.
pub fn locate_handoff_sidecar() -> Option<PathBuf> {
    if let Some(found) = locate_sidecar("CLOAK_HANDOFF_BIN", "cloak-handoff", "handoff") {
        return Some(found);
    }
    let bin_name = format!("cloak-handoff{}", std::env::consts::EXE_SUFFIX);
    if let Ok(mut dir) = std::env::current_dir() {
        for _ in 0..6 {
            let candidate = dir.join("handoff").join(&bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
            if !dir.pop() {
                break;
            }
        }
    }
    None
}

/// The way a NEAR request goes, as the Mac's `NearRoute` (`Near.swift:14`): straight from
/// this device, or through the SOCKS port of the Tor Cloak started, never another Tor found
/// on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NearRoute {
    Direct,
    Tor(SocketAddr),
}

impl NearRoute {
    /// The route as the Mac's `NearMode.route` picks it (`NearMode.swift:147`): direct with
    /// Tor for NEAR AI off, else through Cloak's own Tor while it runs; none while the switch
    /// is on and Cloak's Tor isn't running, so nothing is sent.
    pub fn pick(near_tor: bool, cloak_tor: Option<SocketAddr>) -> Option<Self> {
        match near_tor {
            false => Some(Self::Direct),
            true => cloak_tor.map(Self::Tor),
        }
    }

    pub fn via_tor(self) -> bool {
        matches!(self, Self::Tor(_))
    }

    /// `guest/near`'s route: over Tor, with a fresh Tor identity each for NEAR and Intel.
    fn line(self) -> Value {
        match self {
            Self::Direct => json!({"via": "direct"}),
            Self::Tor(socks) => json!({
                "via": "tor_tcp",
                "addr": socks.to_string(),
                "near_identity": fresh_tor_identity(),
                "intel_identity": fresh_tor_identity(),
            }),
        }
    }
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
/// (`models`, `check`, `ask` on the `NearRoute` each is given). Never logs API keys.
#[derive(Debug, Clone)]
pub struct NearSidecarClient {
    sidecar_path: PathBuf,
}

impl NearSidecarClient {
    pub fn new(sidecar_path: impl Into<PathBuf>) -> Self {
        Self {
            sidecar_path: sidecar_path.into(),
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

    pub fn sidecar_path(&self) -> &Path {
        &self.sidecar_path
    }

    /// Lists live NEAR models via `cloak-near`'s `models` request.
    pub async fn models(&self, route: NearRoute, require_pq: bool) -> Result<Vec<u8>, DoorFailure> {
        let req = json!({
            "request": "models",
            "route": route.line(),
            "require_pq": require_pq,
        });
        let answer = self.exchange(&req).await?;
        parse_near_models_answer(&answer, route.via_tor())
    }

    /// Runs hardware TEE & GPU attestation verification via `cloak-near`'s `check` request.
    pub async fn check(
        &self,
        model: &str,
        route: NearRoute,
        proof_age_secs: u64,
        require_pq: bool,
    ) -> Result<NearAttestationProof, DoorFailure> {
        let req = json!({
            "request": "check",
            "model": model,
            "route": route.line(),
            "proof_age": proof_age_secs,
            "require_pq": require_pq,
        });
        let answer = self.exchange(&req).await?;
        parse_near_check_answer(&answer, route.via_tor())
    }

    /// Executes an E2EE v3 attested completion via `cloak-near`'s `ask` request.
    #[allow(clippy::too_many_arguments)]
    pub async fn ask(
        &self,
        model: &str,
        api_key: &str,
        openai_body: &[u8],
        route: NearRoute,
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
        let req = json!({
            "request": "ask",
            "model": model,
            "route": route.line(),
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
        parse_near_ask_answer(&answer, route.via_tor())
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
        cloak_core::configure_child_death_signal(command.as_std_mut());
        let mut child = command.spawn().map_err(|err| {
            DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "near_sidecar_spawn_failed",
                NEAR_HELPER_START_WORDS,
            )
            .with_detail(format!("starting cloak-near: {err}"))
        })?;
        let job = child
            .id()
            .and_then(|pid| cloak_core::ProcessJobObject::attach_pid(pid).ok());
        let stdin = child.stdin.take().ok_or_else(|| io_failure("stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| io_failure("stdout"))?;
        Ok(RunningHelper {
            path: self.sidecar_path.clone(),
            child,
            stdin,
            stdout: BufReader::new(stdout),
            _job: job,
        })
    }
}

/// Stops the persistent `cloak-near` helper immediately (used before app exit
/// and before Windows NSIS update installation so the binary is never locked).
pub fn shutdown_near_helper() {
    if let Ok(mut slot) = NEAR_HELPER.try_lock()
        && let Some(mut helper) = slot.take()
    {
        let _ = helper.child.start_kill();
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
    _job: Option<cloak_core::ProcessJobObject>,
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

/// Per-model live rate limits reported by Venice (`GET /api_keys/rate_limits`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceModelRateLimit {
    pub model: String,
    pub requests_per_minute: Option<u64>,
    pub requests_per_day: Option<u64>,
    pub tokens_per_minute: Option<u64>,
    pub tokens_per_day: Option<u64>,
}

/// Rich Venice API key credit & epoch metadata from `GET /api_keys/rate_limits`
/// (`VeniceAccount` in `Venice.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceKeyCreditBalance {
    pub usd: Option<f64>,
    pub diem: Option<f64>,
    pub bundled_credits: Option<f64>,
    pub can_spend: bool,
    pub next_epoch_begins: Option<String>,
    pub key_expiration: Option<String>,
    pub rate_limits: Vec<VeniceModelRateLimit>,
    pub checked_at: String,
    pub via_tor: bool,
}

/// Venice's API through `cloak-sender` (`op: "venice"`, `Remote.veniceTransport`):
/// the Sealed VM's sender, over Tor, when "Tor for Boundless & Venice" is on,
/// and the helper on this PC, direct, when it is off. Over Tor, `identity`
/// puts its requests on a circuit of their own. Never logs the API key.
#[derive(Clone)]
pub struct VeniceClient {
    sender: Arc<SenderSidecarClient>,
    identity: String,
    via_tor: bool,
}

impl VeniceClient {
    /// `via_tor` says whether `sender` is the Sealed VM's, for the words a
    /// failure shows.
    pub fn new(sender: Arc<SenderSidecarClient>, identity: impl Into<String>, via_tor: bool) -> Self {
        Self {
            sender,
            identity: identity.into(),
            via_tor,
        }
    }

    /// One request to Venice's API at `path`, with the key when `key` is
    /// given, answered once its status comes. A status other than success is
    /// Venice's refusal, in the words of the wallet's stops.
    async fn ask(
        &self,
        method: &'static str,
        path: &str,
        key: Option<&str>,
        body: Option<&[u8]>,
    ) -> Result<VeniceAnswer, DoorFailure> {
        let mut headers = BTreeMap::new();
        if let Some(key) = key.map(str::trim) {
            if key.is_empty() {
                return Err(DoorFailure::new(
                    StatusCode::UNAUTHORIZED,
                    "venice_api_key_missing",
                    VENICE_KEY_WORDS,
                ));
            }
            headers.insert("authorization", format!("Bearer {key}"));
        }
        if body.is_some() {
            headers.insert("content-type", "application/json".to_string());
        }
        let answer = self
            .sender
            .venice_stream(&self.identity, method, &format!("{VENICE_API}{path}"), headers, body)
            .await
            .map_err(|stop| venice_send_failure(stop, self.via_tor))?;
        if !(200..300).contains(&answer.status) {
            return Err(map_venice_http_error(answer.status));
        }
        Ok(answer)
    }

    /// The answer's body whole, up to a megabyte (`Venice.whole`).
    async fn whole(&self, answer: VeniceAnswer) -> Result<Vec<u8>, DoorFailure> {
        answer
            .whole()
            .await
            .map_err(|stop| venice_send_failure(stop, self.via_tor))
    }

    pub async fn fetch_models(&self, api_key: &str) -> Result<VeniceModelsResult, DoorFailure> {
        let started = Instant::now();
        let answer = self.ask("GET", "models", Some(api_key), None).await?;
        let latency_ms = started.elapsed().as_millis().max(1) as u64;
        let bytes = self.whole(answer).await?;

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
            models_json: bytes,
            model_ids,
            via_tor: self.via_tor,
            latency_ms,
        })
    }

    /// Venice's rich API key balances, daily DIEM epoch reset, key expiry, and
    /// per-model rate limits (`GET /api_keys/rate_limits`, `Venice.swift`).
    pub async fn fetch_api_key_balance(
        &self,
        api_key: &str,
    ) -> Result<VeniceKeyCreditBalance, DoorFailure> {
        let answer = self.ask("GET", "api_keys/rate_limits", Some(api_key), None).await?;
        let bytes = self.whole(answer).await?;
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
        let parse_str = |v: Option<&Value>| -> Option<String> {
            v.and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let usd = parse_num(balances.and_then(|b| b.get("USD")));
        let diem = parse_num(balances.and_then(|b| b.get("DIEM")));
        let bundled_credits = parse_num(balances.and_then(|b| b.get("BUNDLED_CREDITS")));
        let can_spend = data
            .get("accessPermitted")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let next_epoch_begins = parse_str(data.get("nextEpochBegins"));
        let key_expiration = parse_str(data.get("keyExpiration"));

        // Lossy parsing of per-model `rateLimits` (both nested `rateLimits[]` array and
        // flat `requestsPerMinute`/`tokensPerMinute` entries).
        let mut rate_limits = Vec::new();
        if let Some(items) = data.get("rateLimits").and_then(Value::as_array) {
            for item in items {
                let Some(model) = item
                    .get("apiModelId")
                    .or_else(|| item.get("model"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let mut rpm = item.get("requestsPerMinute").and_then(Value::as_u64);
                let mut rpd = item.get("requestsPerDay").and_then(Value::as_u64);
                let mut tpm = item.get("tokensPerMinute").and_then(Value::as_u64);
                let mut tpd = item.get("tokensPerDay").and_then(Value::as_u64);
                if let Some(nested) = item.get("rateLimits").and_then(Value::as_array) {
                    for entry in nested {
                        let amount = entry.get("amount").and_then(Value::as_u64);
                        let Some(kind) = entry.get("type").and_then(Value::as_str) else {
                            continue;
                        };
                        match kind.to_uppercase().as_str() {
                            "RPM" => rpm = rpm.or(amount),
                            "RPD" => rpd = rpd.or(amount),
                            "TPM" => tpm = tpm.or(amount),
                            "TPD" => tpd = tpd.or(amount),
                            _ => {}
                        }
                    }
                }
                if rpm.is_some() || rpd.is_some() || tpm.is_some() || tpd.is_some() {
                    rate_limits.push(VeniceModelRateLimit {
                        model: model.to_string(),
                        requests_per_minute: rpm,
                        requests_per_day: rpd,
                        tokens_per_minute: tpm,
                        tokens_per_day: tpd,
                    });
                }
            }
        }

        Ok(VeniceKeyCreditBalance {
            usd,
            diem,
            bundled_credits,
            can_spend,
            next_epoch_begins,
            key_expiration,
            rate_limits,
            checked_at: chrono::Utc::now().to_rfc3339(),
            via_tor: self.via_tor,
        })
    }

    /// Full Venice API key status (`GET /api_keys/rate_limits`): DIEM, USD, bundled credits,
    /// epoch refresh, key expiration, and per-model RPM/RPD/TPM/TPD limits.
    pub async fn fetch_account_status(
        &self,
        api_key: &str,
    ) -> Result<VeniceAccountStatus, DoorFailure> {
        let answer = self.ask("GET", "api_keys/rate_limits", Some(api_key), None).await?;
        let bytes = self.whole(answer).await?;
        VeniceAccountStatus::parse_rate_limits_body(&bytes, self.via_tor)
            .ok_or_else(DoorFailure::invalid_upstream)
    }

    /// Venice's text models now (`GET /models?type=text`). The list is public, so it
    /// goes without the key.
    pub async fn fetch_text_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let answer = self.ask("GET", "models?type=text", None, None).await?;
        self.whole(answer).await
    }

    pub async fn chat_completions(
        &self,
        api_key: &str,
        openai_body: &[u8],
    ) -> Result<Vec<u8>, DoorFailure> {
        let answer = self
            .ask("POST", "chat/completions", Some(api_key), Some(openai_body))
            .await?;
        self.whole(answer).await
    }

    /// Asks `model` for a streamed reply (`openai_body` sets `"stream": true`),
    /// hands each piece of its text to `on_text` as it arrives, and returns the
    /// whole reply with the usage Venice ends every stream with. A chunk that
    /// names another model ends it (`Venice.swift:646`). Dropping the future
    /// hangs up the connection to the sender, which ends the reply.
    pub async fn stream_chat_completions(
        &self,
        api_key: &str,
        model: &str,
        openai_body: &[u8],
        on_text: impl FnMut(&str),
    ) -> Result<StreamedReply, DoorFailure> {
        let answer = self
            .ask("POST", "chat/completions", Some(api_key), Some(openai_body))
            .await?;
        read_chat_stream(answer, Some(model), on_text)
            .await
            .map_err(|err| match err {
                ChatStreamError::OtherModel => venice_other_model(),
                err => DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "venice_stream_failed",
                    VeniceStopKind::Failed.words(self.via_tor),
                )
                .with_detail(format!("the reply did not finish: {err}")),
            })
    }

    /// Where a chat request goes; a wallet's sign-in is signed for this
    /// address alone.
    pub fn chat_url(&self) -> String {
        format!("{VENICE_API}chat/completions")
    }

    /// Asks `model` for a streamed reply paid from the Venice wallet, as
    /// `stream_chat_completions` does with a key: the request carries
    /// `sign_in`, the `SIGN-IN-WITH-X` header signed for [`Self::chat_url`],
    /// and no key. A status other than 200 is read whole for Venice's stop
    /// (`Venice.ask`).
    pub async fn stream_wallet_chat_completions(
        &self,
        sign_in: &str,
        model: &str,
        openai_body: &[u8],
        on_text: impl FnMut(&str),
    ) -> Result<StreamedReply, VeniceStop> {
        let answer = self.ask_with_wallet(sign_in, openai_body).await?;
        if answer.status != 200 {
            let status = answer.status;
            return Err(VeniceStop::answered(status, &answer.whole().await?, true));
        }
        read_chat_stream(answer, Some(model), on_text)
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
        let answer = self.ask_with_wallet(sign_in, openai_body).await?;
        let status = answer.status;
        let body = answer.whole().await?;
        if status != 200 {
            return Err(VeniceStop::answered(status, &body, true));
        }
        Ok(body)
    }

    /// Sends a chat request with the wallet's sign-in and no key.
    async fn ask_with_wallet(
        &self,
        sign_in: &str,
        openai_body: &[u8],
    ) -> Result<VeniceAnswer, VeniceStop> {
        let headers = BTreeMap::from([
            ("sign-in-with-x", sign_in.to_string()),
            ("content-type", "application/json".to_string()),
        ]);
        self.sender
            .venice_stream(&self.identity, "POST", &self.chat_url(), headers, Some(openai_body))
            .await
    }
}

// ---------------------------------------------------------------------------
// Surplus Intelligence Client (`https://api.surplusintelligence.ai`, x402 Base USDC)
// ---------------------------------------------------------------------------

pub const SURPLUS_WALLET_WORDS: &str =
    "Create or fund a Surplus Base wallet (or add a Surplus API key) in Private Cloud.";

#[derive(Debug, Clone)]
pub struct SurplusCompletionResult {
    pub body: Vec<u8>,
    pub receipt: SurplusTurnReceipt,
    pub payment_scheme: Option<SurplusPaymentScheme>,
}

/// Surplus Intelligence client speaking `guest/sender` (`op: "surplus"`) with
/// x402 v2 EIP-3009 `exact` and Uniswap Permit2 `upto` signing over Base USDC.
#[derive(Clone)]
pub struct SurplusClient {
    sender: Arc<SenderSidecarClient>,
    identity: String,
    via_tor: bool,
}

impl SurplusClient {
    pub fn new(sender: Arc<SenderSidecarClient>, identity: impl Into<String>, via_tor: bool) -> Self {
        Self {
            sender,
            identity: identity.into(),
            via_tor,
        }
    }

    fn map_send_err(&self, stop: VeniceStop) -> DoorFailure {
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            if stop.kind == VeniceStopKind::Unreachable {
                "surplus_unreachable"
            } else {
                "surplus_failed"
            },
            stop.kind.words(self.via_tor),
        )
        .with_detail(stop.detail)
    }

    /// Fetches Surplus models (`GET /v1/models`) and optional market pricing (`GET /api/markets`),
    /// returning both raw OpenAI `/v1/models` bytes and rich `SurplusCatalogModel` records.
    pub async fn fetch_catalog(
        &self,
        api_key: Option<&str>,
    ) -> Result<(Vec<u8>, Vec<SurplusCatalogModel>), DoorFailure> {
        let models_url = format!("{SURPLUS_API_ORIGIN}/v1/models");
        is_allowed_surplus_url(&models_url)
            .map_err(|e| DoorFailure::new(StatusCode::FORBIDDEN, "surplus_url_blocked", e.to_string()))?;
        let mut headers = BTreeMap::new();
        headers.insert("accept".to_string(), "application/json".to_string());
        if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
            headers.insert("authorization".to_string(), format!("Bearer {k}"));
        }
        let (status, _, body) = self
            .sender
            .surplus_whole(&self.identity, "GET", &models_url, headers.clone(), None)
            .await
            .map_err(|s| self.map_send_err(s))?;
        if !(200..300).contains(&status) {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "surplus_models_failed",
                format!("Surplus returned HTTP {status} while listing models."),
            ));
        }

        // Best-effort live markets overlay for discount / pricing badges.
        let markets_url = format!("{SURPLUS_API_ORIGIN}/api/markets");
        let markets_val: Option<Value> = self
            .sender
            .surplus_whole(&self.identity, "GET", &markets_url, headers, None)
            .await
            .ok()
            .filter(|(st, _, _)| (200..300).contains(st))
            .and_then(|(_, _, b)| serde_json::from_slice::<Value>(&b).ok());

        let models = parse_surplus_catalog(&body, markets_val.as_ref());
        Ok((body, models))
    }

    /// Fetches Surplus upstream providers (`GET /api/providers`) for ZDR & privacy capability checks.
    pub async fn fetch_providers(&self) -> Result<SurplusProviderCatalog, DoorFailure> {
        let url = format!("{SURPLUS_API_ORIGIN}/api/providers");
        let mut headers = BTreeMap::new();
        headers.insert("accept".to_string(), "application/json".to_string());
        let (status, _, body) = self
            .sender
            .surplus_whole(&self.identity, "GET", &url, headers, None)
            .await
            .map_err(|s| self.map_send_err(s))?;
        if !(200..300).contains(&status) {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "surplus_providers_failed",
                format!("Surplus returned HTTP {status} while listing providers."),
            ));
        }
        Ok(parse_surplus_providers(&body))
    }

    /// Sends one chat completion to Surplus Intelligence, automatically completing one x402 v2
    /// Base USDC challenge (`exact` EIP-3009 or `upto` Permit2) when a Surplus wallet is present,
    /// within `max_turn_micro_usd` and `spend_policy`, persisting a `SurplusPaymentGuard` via
    /// `on_signing` **before** transmitting any signed payment authorization.
    #[allow(clippy::too_many_arguments)]
    pub async fn chat_completions<F>(
        &self,
        openai_body: &[u8],
        requested_model: Option<&str>,
        require_zdr: bool,
        privacy_level: SurplusPrivacyLevel,
        route_objective: SurplusRouteObjective,
        min_discount_pct: Option<u8>,
        provider_pin: Option<&str>,
        api_key: Option<&str>,
        wallet: Option<(&str, &WalletSigningKey)>,
        max_turn_micro_usd: u64,
        prefer_permit2_upto: bool,
        spend_policy: Option<&SpendPolicy>,
        mut on_signing: F,
    ) -> Result<SurplusCompletionResult, DoorFailure>
    where
        F: FnMut(SurplusPaymentGuard) -> Result<(), String>,
    {
        let path = surplus_chat_completions_path(require_zdr, min_discount_pct)
            .map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, "surplus_invalid_route", e.to_string()))?;
        let url = format!("{SURPLUS_API_ORIGIN}{path}");
        is_allowed_surplus_url(&url)
            .map_err(|e| DoorFailure::new(StatusCode::FORBIDDEN, "surplus_url_blocked", e.to_string()))?;

        let enriched_body = inject_surplus_body_policy(openai_body, privacy_level, provider_pin)?;
        let initial_headers = build_surplus_chat_headers(
            require_zdr,
            route_objective,
            min_discount_pct,
            api_key,
            None,
        );

        let (status, resp_headers, body) = self
            .sender
            .surplus_whole(
                &self.identity,
                "POST",
                &url,
                initial_headers,
                Some(&enriched_body),
            )
            .await
            .map_err(|s| self.map_send_err(s))?;

        if (200..300).contains(&status) {
            let mut receipt = SurplusTurnReceipt::from_headers(requested_model, &resp_headers, None);
            merge_json_receipt_fields(&body, &mut receipt);
            return Ok(SurplusCompletionResult {
                body,
                receipt,
                payment_scheme: None,
            });
        }

        if status != 402 {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                if status == 401 || status == 403 {
                    "surplus_unauthorized"
                } else {
                    "surplus_failed"
                },
                format!("Surplus returned HTTP {status}."),
            ));
        }

        let Some((wallet_address, wallet_key)) = wallet else {
            return Err(DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "surplus_wallet_required",
                SURPLUS_WALLET_WORDS,
            ));
        };

        // Read pre-sign Base USDC balance + Permit2 allowance when paying with a wallet so:
        // 1. Permit2 `upto` is only selected when live on-chain allowance covers the challenge.
        // 2. `SurplusPaymentGuard` records `before_usdc_micro_usd` for post-ambiguity evaluation.
        let permit2_snapshot = self.sender.surplus_permit2_status(wallet_address).await.ok();
        let before_usdc = permit2_snapshot.as_ref().map(|s| s.usdc_balance_micro_usd);
        let effective_prefer_upto = prefer_permit2_upto
            && permit2_snapshot
                .as_ref()
                .is_some_and(|s| s.upto_ready && s.allowance_micro_usd > 0);

        let mut terms =
            SurplusX402Terms::parse_challenge(&resp_headers, &body, effective_prefer_upto)
                .map_err(|e| {
                    DoorFailure::new(
                        StatusCode::BAD_GATEWAY,
                        "surplus_invalid_402",
                        e.to_string(),
                    )
                })?;
        // If `upto` was selected but live allowance is below the quoted max amount, fall back
        // cleanly to gasless EIP-3009 `exact` rather than signing an un-approved Permit2 transfer.
        if terms.scheme == SurplusPaymentScheme::Upto
            && permit2_snapshot
                .as_ref()
                .is_none_or(|s| s.allowance_micro_usd < terms.amount_micro_usd)
            && let Ok(exact_terms) = SurplusX402Terms::parse_challenge(&resp_headers, &body, false)
        {
            terms = exact_terms;
        }
        terms
            .enforce_budget(max_turn_micro_usd, spend_policy)
            .map_err(|e| {
                DoorFailure::new(
                    StatusCode::PAYMENT_REQUIRED,
                    "surplus_cap_exceeded",
                    e.to_string(),
                )
            })?;

        let now_unix = chrono::Utc::now().timestamp().max(0) as u64;
        let (payment_header, signed_scheme, signed_nonce) = match terms.scheme {
            SurplusPaymentScheme::Exact => {
                let mut nonce = [0u8; 32];
                OsRng.fill_bytes(&mut nonce);
                let nonce_hex = format!("0x{}", hex::encode(nonce));
                let transfer = SurplusEip3009Transfer {
                    from: wallet_address.to_string(),
                    to: terms.pay_to.clone(),
                    value_micro_usd: terms.amount_micro_usd,
                    valid_after: now_unix.saturating_sub(60),
                    valid_before: now_unix.saturating_add(terms.max_timeout_seconds),
                    nonce_hex: nonce_hex.clone(),
                };
                let sig = sign_eip3009_exact(
                    wallet_key,
                    &transfer,
                    &terms.token_name,
                    &terms.token_version,
                )
                .map_err(|e| {
                    DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_sign_failed", e.to_string())
                })?;
                let header =
                    encode_exact_payment_signature_header(&transfer, &sig, &terms).map_err(|e| {
                        DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_encode_failed", e.to_string())
                    })?;
                (header, "exact", nonce_hex)
            }
            SurplusPaymentScheme::Upto => {
                let mut nonce = [0u8; 32];
                OsRng.fill_bytes(&mut nonce);
                let nonce_decimal = decimal_uint256_from_bytes(&nonce);
                let transfer = SurplusPermit2Transfer {
                    from: wallet_address.to_string(),
                    token: SURPLUS_BASE_USDC.to_string(),
                    amount_micro_usd: terms.amount_micro_usd,
                    spender: SURPLUS_UPTO_PERMIT2_PROXY.to_string(),
                    nonce_decimal: nonce_decimal.clone(),
                    deadline: now_unix.saturating_add(terms.max_timeout_seconds),
                    to: terms.pay_to.clone(),
                    facilitator: terms.facilitator_address.clone().unwrap_or_default(),
                    valid_after: now_unix.saturating_sub(60),
                };
                let sig = sign_permit2_upto(wallet_key, &transfer).map_err(|e| {
                    DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_sign_failed", e.to_string())
                })?;
                let header =
                    encode_permit2_payment_signature_header(&transfer, &sig, &terms).map_err(|e| {
                        DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_encode_failed", e.to_string())
                    })?;
                (header, "upto", nonce_decimal)
            }
        };

        // Persist the anti-double-spend guard BEFORE transmitting the signed authorization header.
        // If persistence fails, fail closed without sending the payment.
        let guard_entry = SurplusPaymentGuard::new(
            Some(wallet_address.to_string()),
            terms.amount_micro_usd,
            before_usdc,
            now_unix,
            Some(terms.max_timeout_seconds),
        )
        .with_signed_auth(signed_scheme, signed_nonce);
        on_signing(guard_entry).map_err(|reason| {
            DoorFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "surplus_guard_persist_failed",
                format!("Refused to transmit x402 payment before saving payment guard: {reason}"),
            )
        })?;

        let paid_headers = build_surplus_chat_headers(
            require_zdr,
            route_objective,
            min_discount_pct,
            api_key,
            Some(&payment_header),
        );
        let (paid_status, paid_resp_headers, paid_body) = self
            .sender
            .surplus_whole(
                &self.identity,
                "POST",
                &url,
                paid_headers,
                Some(&enriched_body),
            )
            .await
            .map_err(|s| self.map_send_err(s))?;

        if !(200..300).contains(&paid_status) {
            return Err(DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                if paid_status == 402 {
                    "insufficient_funds"
                } else {
                    "surplus_payment_rejected"
                },
                format!("Surplus rejected x402 payment with HTTP {paid_status}."),
            ));
        }

        let mut receipt = SurplusTurnReceipt::from_headers(
            requested_model,
            &paid_resp_headers,
            Some(terms.scheme),
        );
        merge_json_receipt_fields(&paid_body, &mut receipt);
        Ok(SurplusCompletionResult {
            body: paid_body,
            receipt,
            payment_scheme: Some(terms.scheme),
        })
    }

    /// Runs a strictly capped ($0.05 max, 24 max_tokens) live Surplus route verification probe.
    #[allow(clippy::too_many_arguments)]
    pub async fn probe_route<F>(
        &self,
        model: &str,
        require_zdr: bool,
        privacy_level: SurplusPrivacyLevel,
        route_objective: SurplusRouteObjective,
        min_discount_pct: Option<u8>,
        provider_pin: Option<&str>,
        api_key: Option<&str>,
        wallet: Option<(&str, &WalletSigningKey)>,
        prefer_permit2_upto: bool,
        spend_policy: Option<&SpendPolicy>,
        on_signing: F,
    ) -> Result<SurplusRouteProbeResult, DoorFailure>
    where
        F: FnMut(SurplusPaymentGuard) -> Result<(), String>,
    {
        let started = Instant::now();
        let probe_body = serde_json::to_vec(&json!({
            "model": model,
            "max_tokens": SURPLUS_ROUTE_PROBE_MAX_TOKENS,
            "stream": false,
            "messages": [{ "role": "user", "content": "Reply with the single word OK." }]
        }))
        .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "probe_encode_failed", e.to_string()))?;

        let result = self
            .chat_completions(
                &probe_body,
                Some(model),
                require_zdr,
                privacy_level,
                route_objective,
                min_discount_pct,
                provider_pin,
                api_key,
                wallet,
                SURPLUS_ROUTE_PROBE_MAX_MICRO_USD,
                prefer_permit2_upto,
                spend_policy,
                on_signing,
            )
            .await?;
        let latency_ms = started.elapsed().as_millis().max(1) as u64;
        let served_by = result
            .receipt
            .provider
            .as_deref()
            .unwrap_or("Surplus marketplace");
        let summary = format!(
            "Route verified via {served_by} in {latency_ms} ms{}",
            result
                .receipt
                .cost_usd
                .as_deref()
                .map(|c| format!(" ({c})"))
                .unwrap_or_default()
        );
        Ok(SurplusRouteProbeResult {
            ok: true,
            model: model.to_string(),
            latency_ms,
            receipt: Some(result.receipt),
            summary,
        })
    }
}

fn inject_surplus_body_policy(
    openai_body: &[u8],
    privacy_level: SurplusPrivacyLevel,
    provider_pin: Option<&str>,
) -> Result<Vec<u8>, DoorFailure> {
    let mut val: Value = serde_json::from_slice(openai_body)
        .map_err(|_| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Body must be JSON."))?;
    if let Some(obj) = val.as_object_mut() {
        if privacy_level != SurplusPrivacyLevel::Default && !obj.contains_key("min_privacy") {
            obj.insert(
                "min_privacy".to_string(),
                Value::String(privacy_level.wire_value().to_string()),
            );
        }
        if let Some(pin) = provider_pin.map(str::trim).filter(|p| !p.is_empty())
            && !obj.contains_key("provider")
        {
            obj.insert("provider".to_string(), Value::String(pin.to_string()));
        }
    }
    serde_json::to_vec(&val).map_err(|e| {
        DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_encode_failed", e.to_string())
    })
}

fn merge_json_receipt_fields(body: &[u8], receipt: &mut SurplusTurnReceipt) {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return;
    };
    let actual_model = val.get("model").and_then(Value::as_str);
    let usage = val.get("usage");
    let buyer = usage
        .and_then(|u| u.get("buyer_cost_micro"))
        .or_else(|| val.get("buyer_cost_micro"))
        .and_then(Value::as_u64);
    let list = usage
        .and_then(|u| u.get("list_cost_micro"))
        .or_else(|| val.get("list_cost_micro"))
        .and_then(Value::as_u64);
    receipt.merge_inline_costs(actual_model, buyer, list);
}

fn parse_surplus_catalog(models_body: &[u8], markets: Option<&Value>) -> Vec<SurplusCatalogModel> {
    let mut market_map: BTreeMap<String, &Value> = BTreeMap::new();
    if let Some(arr) = markets
        .and_then(|v| v.get("markets").or_else(|| v.get("data")).or(Some(v)))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(id) = item
                .get("model")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
            {
                market_map.insert(id.to_ascii_lowercase(), item);
            }
        }
    }

    let Ok(root) = serde_json::from_slice::<Value>(models_body) else {
        return Vec::new();
    };
    let Some(items) = root.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };

    let parse_f64 = |v: Option<&Value>| -> Option<f64> {
        match v {
            Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
            Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
            _ => None,
        }
    };

    items
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_str)?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let mkt = market_map.get(&id.to_ascii_lowercase()).copied();
            let family = item
                .get("owned_by")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| id.split('/').next().unwrap_or("surplus").to_string());
            let display_name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| id.clone());
            let list_in = parse_f64(item.get("pricing").and_then(|p| p.get("prompt")))
                .or_else(|| parse_f64(mkt.and_then(|m| m.get("list_input_usd_per_mtok"))));
            let list_out = parse_f64(item.get("pricing").and_then(|p| p.get("completion")))
                .or_else(|| parse_f64(mkt.and_then(|m| m.get("list_output_usd_per_mtok"))));
            let surp_in = parse_f64(mkt.and_then(|m| m.get("surplus_input_usd_per_mtok"))).or(list_in);
            let surp_out = parse_f64(mkt.and_then(|m| m.get("surplus_output_usd_per_mtok"))).or(list_out);
            let discount_pct = parse_f64(mkt.and_then(|m| m.get("discount_pct")));
            let zdr_supported = item
                .get("zdr")
                .or_else(|| mkt.and_then(|m| m.get("zdr")))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let min_privacy = item
                .get("min_privacy")
                .or_else(|| mkt.and_then(|m| m.get("min_privacy")))
                .and_then(Value::as_str)
                .map(str::to_string);
            let context_length = item.get("context_length").and_then(Value::as_u64);
            Some(SurplusCatalogModel {
                id,
                display_name,
                provider_family: family,
                list_input_usd_per_mtok: list_in,
                list_output_usd_per_mtok: list_out,
                surplus_input_usd_per_mtok: surp_in,
                surplus_output_usd_per_mtok: surp_out,
                discount_pct,
                zdr_supported,
                min_privacy,
                context_length,
            })
        })
        .collect()
}

fn parse_surplus_providers(body: &[u8]) -> SurplusProviderCatalog {
    let Ok(root) = serde_json::from_slice::<Value>(body) else {
        return SurplusProviderCatalog::default();
    };
    let arr = root
        .get("providers")
        .or_else(|| root.get("data"))
        .or(Some(&root))
        .and_then(Value::as_array);
    let mut providers = Vec::new();
    let mut zdr_any = false;
    let mut priv_any = false;
    if let Some(items) = arr {
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string();
            let trusted = item.get("trusted").and_then(Value::as_bool).unwrap_or(false);
            let zdr = item.get("zdr").and_then(Value::as_bool).unwrap_or(false);
            let privacy_level = item
                .get("privacy_level")
                .or_else(|| item.get("privacyLevel"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if zdr {
                zdr_any = true;
            }
            if privacy_level.is_some() {
                priv_any = true;
            }
            providers.push(SurplusUpstreamProvider {
                id: id.to_string(),
                name,
                trusted,
                zdr,
                privacy_level,
            });
        }
    }
    SurplusProviderCatalog {
        zdr_routing_available: root
            .get("zdr_routing_available")
            .and_then(Value::as_bool)
            .unwrap_or(zdr_any || !providers.is_empty()),
        min_privacy_available: root
            .get("min_privacy_available")
            .and_then(Value::as_bool)
            .unwrap_or(priv_any || !providers.is_empty()),
        providers,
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

/// A request to Venice that got no whole answer. When it cannot have left,
/// nothing was sent; otherwise it may have reached Venice
/// (`hold::nothing_charged` reads the difference). The words name Tor only
/// when the request went over it.
fn venice_send_failure(stop: VeniceStop, via_tor: bool) -> DoorFailure {
    let failure = if stop.sent {
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "venice_failed",
            VeniceStopKind::Failed.words(via_tor),
        )
    } else {
        DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "venice_unavailable",
            VeniceStopKind::Unreachable.words(via_tor),
        )
    };
    failure.with_detail(stop.detail)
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
fn map_venice_http_error(status: u16) -> DoorFailure {
    let failure = match status {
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
    failure.with_detail(format!("Venice answered status {status}"))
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
    pub surplus_require_zdr: bool,
    pub surplus_privacy_level: SurplusPrivacyLevel,
    pub surplus_route_objective: SurplusRouteObjective,
    pub surplus_min_discount_pct: Option<u8>,
    pub surplus_provider_pin: Option<String>,
    pub surplus_max_turn_micro_usd: u64,
    pub surplus_prefer_permit2_upto: bool,
    pub spend_policy: SpendPolicy,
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
            surplus_require_zdr: true,
            surplus_privacy_level: SurplusPrivacyLevel::ZeroRetention,
            surplus_route_objective: SurplusRouteObjective::Price,
            surplus_min_discount_pct: None,
            surplus_provider_pin: None,
            surplus_max_turn_micro_usd: SURPLUS_DEFAULT_MAX_TURN_MICRO_USD,
            surplus_prefer_permit2_upto: false,
            spend_policy: SpendPolicy::enabled_defaults(),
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
            surplus_require_zdr: cfg.surplus_require_zdr,
            surplus_privacy_level: cfg.surplus_privacy_level,
            surplus_route_objective: cfg.surplus_route_objective,
            surplus_min_discount_pct: cfg.surplus_min_discount_pct,
            surplus_provider_pin: cfg.surplus_provider_pin.clone(),
            surplus_max_turn_micro_usd: cfg.surplus_max_turn_micro_usd,
            surplus_prefer_permit2_upto: cfg.surplus_prefer_permit2_upto,
            spend_policy: cfg.spend_policy.clone(),
        }
    }
}

/// What a connected app's Venice request is paid with.
enum VenicePayer {
    Key(String),
    Wallet {
        address: String,
        key: WalletSigningKey,
    },
}

/// Makes the NEAR helper's client for one request. The Windows app answers it only once the
/// helper matches its pin, as the Mac checks the helper before each start (`Near.swift`).
pub type NearClientSource =
    Arc<dyn Fn() -> BoxFuture<'static, Result<NearSidecarClient, DoorFailure>> + Send + Sync>;

/// Hands over the payment helper on this device, started first if it is not running. The
/// Windows app starts it only once it matches its pin, as the Mac does
/// (`DirectSender.ensureRunning`, `DirectSender.swift:55`).
pub type SenderClientSource =
    Arc<dyn Fn() -> BoxFuture<'static, Result<Arc<SenderSidecarClient>, DoorFailure>> + Send + Sync>;

/// The SOCKS port of the Tor Cloak started, while it runs: the one Tor a connected app's
/// NEAR request may go through. The Windows app hands over its Tor manager's; `cloak serve`
/// starts no Tor and has none.
pub type CloakTorSource = Arc<dyn Fn() -> Option<SocketAddr> + Send + Sync>;

/// Reads the currently persisted `SurplusPaymentGuard` (if any) before Connected Apps sign.
pub type SurplusGuardReader = Arc<dyn Fn() -> Option<SurplusPaymentGuard> + Send + Sync>;

/// Persists or clears `SurplusPaymentGuard` atomically on disk before/after Connected Apps sign.
pub type SurplusGuardWriter =
    Arc<dyn Fn(Option<SurplusPaymentGuard>) -> Result<(), String> + Send + Sync>;

/// Live composite `UpstreamAdapter` routing every `DoorRoute` to its real local or cloud
/// transport while honoring live firewall toggles (`near_tor`, `near_require_signature`, `token_tor`)
/// and reading keys strictly from `EncryptedCredentialStore`.
pub struct CompositeUpstreamAdapter {
    local: Arc<LoopbackUpstreamAdapter>,
    credentials: Arc<Mutex<EncryptedCredentialStore>>,
    settings: Arc<Mutex<CloudRouteSettings>>,
    near_client: Option<NearClientSource>,
    cloak_tor: Option<CloakTorSource>,
    helper_sender: Option<SenderClientSource>,
    vm_sender_client: Mutex<Option<Arc<SenderSidecarClient>>>,
    tempo_deposit_path: Option<PathBuf>,
    tempo_gate: Arc<tokio::sync::Mutex<()>>,
    surplus_gate: Arc<tokio::sync::Mutex<()>>,
    surplus_guard_reader: Mutex<Option<SurplusGuardReader>>,
    surplus_guard_writer: Mutex<Option<SurplusGuardWriter>>,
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
            near_client: None,
            cloak_tor: None,
            helper_sender: None,
            vm_sender_client: Mutex::new(None),
            tempo_deposit_path: None,
            tempo_gate: Arc::new(tokio::sync::Mutex::new(())),
            surplus_gate: Arc::new(tokio::sync::Mutex::new(())),
            surplus_guard_reader: Mutex::new(None),
            surplus_guard_writer: Mutex::new(None),
            zkapi_client: Mutex::new(None),
        }
    }

    pub fn with_near_client(mut self, source: NearClientSource) -> Self {
        self.near_client = Some(source);
        self
    }

    pub fn with_cloak_tor(mut self, source: CloakTorSource) -> Self {
        self.cloak_tor = Some(source);
        self
    }
    /// The payment helper on this device, which goes direct: for connected
    /// apps, it carries Venice requests while "Tor for Boundless & Venice"
    /// is off, and is started for the first one that needs it.
    pub fn with_helper_sender(mut self, source: SenderClientSource) -> Self {
        self.helper_sender = Some(source);
        self
    }

    pub fn with_tempo_deposit_path(mut self, path: Option<PathBuf>) -> Self {
        self.tempo_deposit_path = path;
        self
    }

    /// Shares the Tempo concurrency gate with the desktop shell so Chat, Connected Apps,
    /// Funds withdraws, and Tempo bridges never race on `tempo-deposit.json` or nonces.
    pub fn with_tempo_gate(mut self, gate: Arc<tokio::sync::Mutex<()>>) -> Self {
        self.tempo_gate = gate;
        self
    }

    /// Shares the Surplus x402 concurrency gate with the desktop shell (`NoDoubleSignWhileUncertain`).
    pub fn with_surplus_gate(mut self, gate: Arc<tokio::sync::Mutex<()>>) -> Self {
        self.surplus_gate = gate;
        self
    }

    /// Attaches persisted `SurplusPaymentGuard` read/write hooks after `DoorState` is created.
    pub fn set_surplus_guard_hooks(
        &self,
        reader: SurplusGuardReader,
        writer: SurplusGuardWriter,
    ) {
        if let Ok(mut g) = self.surplus_guard_reader.lock() {
            *g = Some(reader);
        }
        if let Ok(mut g) = self.surplus_guard_writer.lock() {
            *g = Some(writer);
        }
    }

    pub fn with_zkapi_client(self, client: Option<Arc<ZkApiClient>>) -> Self {
        if let Ok(mut guard) = self.zkapi_client.lock() {
            *guard = client;
        }
        self
    }

    /// The Sealed VM's sender on port 8020, there while Cloak runs: for
    /// connected apps, it carries every Boundless request, whatever the
    /// switch says, and Venice requests while "Tor for Boundless & Venice"
    /// is on (`Door.Parts.exchange`, `RegentsCloakApp.swift:456`).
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

    async fn build_near_client(&self) -> Result<NearSidecarClient, DoorFailure> {
        let client = match &self.near_client {
            Some(source) => source().await?,
            None => NearSidecarClient::discover()?,
        };
        Ok(client)
    }

    /// The way a connected app's NEAR request goes now, as the Mac's `nearModels` and
    /// `nearComplete` pick it (`RegentsCloakApp.swift:620`, `:647`): direct with Tor for
    /// NEAR AI off, else only through Cloak's own Tor. While it isn't running, or under
    /// `cloak serve`, which starts none, nothing is sent.
    fn near_route(&self, near_tor: bool) -> Result<NearRoute, DoorFailure> {
        let words = match self.cloak_tor {
            Some(_) => NEAR_TOR_STOPPED_WORDS,
            None => "NEAR AI through Tor works only in the Cloak app.",
        };
        NearRoute::pick(near_tor, self.cloak_tor.as_ref().and_then(|tor| tor()))
            .ok_or_else(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "tor_down", words))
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
    /// `RegentsCloakApp.swift:703`): the saved key, or the Venice wallet,
    /// whose sign-in the sender signs. The wallet's way never reads the
    /// saved key.
    fn venice_payer(&self, pays: VenicePays) -> Result<VenicePayer, DoorFailure> {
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
                Ok(VenicePayer::Wallet { address, key })
            }
        }
    }

    fn tempo_private_key(&self) -> Option<WalletSigningKey> {
        self.credentials
            .lock()
            .ok()
            .and_then(|c| c.wallet_signing_key_for_kind(WalletKind::Tempo))
    }

    fn surplus_credentials(&self) -> (Option<String>, Option<(String, WalletSigningKey)>) {
        self.credentials
            .lock()
            .ok()
            .map(|c| {
                let api_key = c.surplus_api_key().map(str::to_string);
                let wallet = c
                    .wallet_address_for_kind(WalletKind::Surplus)
                    .map(str::to_string)
                    .zip(c.wallet_signing_key_for_kind(WalletKind::Surplus));
                (api_key, wallet)
            })
            .unwrap_or((None, None))
    }

    /// The sender a connected app's Venice request goes through, as "Tor for
    /// Boundless & Venice" says (`veniceModels`, `veniceComplete`): with it
    /// on, the Sealed VM's, so nothing is sent while Cloak is stopped
    /// (`Failure.stopped`); with it off, the helper on this device, started
    /// first if it is not running (`Supervisor.swift:679` `veniceDirect`). A helper that
    /// does not start has sent nothing, so the request's hold is given back.
    async fn venice_sender(&self, token_tor: bool) -> Result<Arc<SenderSidecarClient>, DoorFailure> {
        if token_tor {
            return self.vm_sender_client().ok_or_else(cloak_stopped);
        }
        let unavailable = |words: String| {
            DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_sidecar_unavailable", words)
        };
        // Only the app can start the helper; `cloak serve` has none.
        let Some(source) = &self.helper_sender else {
            return Err(unavailable("Venice without Tor works only in the Cloak app.".to_string()));
        };
        source()
            .await
            .map_err(|stop| unavailable(stop.message).with_detail(stop.detail))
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
                    let via = self.near_route(s.near_tor)?;
                    let client = self.build_near_client().await?;
                    client.models(via, s.near_require_pq).await
                }
                DoorRoute::Venice => {
                    // Venice lists its models to anyone; the door lists them only
                    // with what Pay with sends with.
                    let s = self.current_settings();
                    self.venice_payer(s.venice_pays)?;
                    let sender = self.venice_sender(s.token_tor).await?;
                    // A Tor identity of its own: a list belongs to no conversation
                    // (`veniceModels`, `RegentsCloakApp.swift:679`).
                    let client = VeniceClient::new(sender, fresh_64_hex_identity(), s.token_tor);
                    venice_door_list(&client.fetch_text_models().await?, s.venice_all_tiers)
                }
                // Through the Sealed VM's sender, whatever the switch says.
                DoorRoute::Tempo => {
                    let sender = self.vm_sender_client().ok_or_else(cloak_stopped)?;
                    sender.list_boundless_models().await
                }
                DoorRoute::Surplus => {
                    let s = self.current_settings();
                    let (api_key, wallet) = self.surplus_credentials();
                    if api_key.is_none() && wallet.is_none() {
                        return Err(DoorFailure::new(
                            StatusCode::PAYMENT_REQUIRED,
                            "surplus_wallet_required",
                            SURPLUS_WALLET_WORDS,
                        ));
                    }
                    let sender = self.venice_sender(s.token_tor).await?;
                    let client = SurplusClient::new(sender, fresh_64_hex_identity(), s.token_tor);
                    let (raw, _) = client.fetch_catalog(api_key.as_deref()).await?;
                    Ok(raw)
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
        identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local.complete(route, openai_body, identity).await,
                DoorRoute::Near => {
                    let s = self.current_settings();
                    let via = self.near_route(s.near_tor)?;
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
                    let client = self.build_near_client().await?;
                    let result = client
                        .ask(
                            &model,
                            &key,
                            &openai_body,
                            via,
                            s.near_proof_age_secs,
                            s.near_require_pq,
                            s.near_require_signature,
                        )
                        .await?;
                    Ok(result.reply_bytes)
                }
                DoorRoute::Venice => {
                    let s = self.current_settings();
                    let openai_body = venice_door_body(&openai_body)?;
                    let payer = self.venice_payer(s.venice_pays)?;
                    let sender = self.venice_sender(s.token_tor).await?;
                    let client = VeniceClient::new(Arc::clone(&sender), identity, s.token_tor);
                    match payer {
                        VenicePayer::Key(key) => client.chat_completions(&key, &openai_body).await,
                        // A sign-in for this one request, signed by the sender
                        // the request goes through.
                        VenicePayer::Wallet { address, key } => {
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
                    // Serialize all Tempo channel/voucher operations across Chat, Connected Apps,
                    // Funds, and Bridges to prevent nonce collisions or channel orphaning.
                    let _tempo_lock = self.tempo_gate.lock().await;
                    // Through the Sealed VM's sender, whatever the switch says.
                    let sender = self.vm_sender_client().ok_or_else(cloak_stopped)?;
                    let deposit = self.load_tempo_deposit();
                    let deposit_path = self.tempo_deposit_path.clone();
                    sender
                        .boundless_chat_completion(
                            &key,
                            deposit,
                            &openai_body,
                            identity,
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
                DoorRoute::Surplus => {
                    let s = self.current_settings();
                    let (api_key, wallet) = self.surplus_credentials();
                    if api_key.is_none() && wallet.is_none() {
                        return Err(DoorFailure::new(
                            StatusCode::PAYMENT_REQUIRED,
                            "surplus_wallet_required",
                            SURPLUS_WALLET_WORDS,
                        ));
                    }
                    let _surplus_lock = self.surplus_gate.lock().await;
                    let reader = self
                        .surplus_guard_reader
                        .lock()
                        .ok()
                        .and_then(|g| g.clone());
                    if let Some(r) = &reader
                        && r().is_some()
                    {
                        return Err(DoorFailure::new(
                            StatusCode::CONFLICT,
                            "surplus_payment_uncertain",
                            "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base USDC balance in Private Cloud and clear the alert before sending again.",
                        ));
                    }
                    let model = serde_json::from_slice::<Value>(&openai_body)
                        .ok()
                        .and_then(|v| v.get("model")?.as_str().map(str::to_string));
                    let sender = self.venice_sender(s.token_tor).await?;
                    let client = SurplusClient::new(sender, identity, s.token_tor);
                    let wallet_ref = wallet.as_ref().map(|(a, k)| (a.as_str(), k));
                    let writer = self
                        .surplus_guard_writer
                        .lock()
                        .ok()
                        .and_then(|g| g.clone());
                    let writer_for_cb = writer.clone();
                    let mut signed_guard = false;
                    let res = client
                        .chat_completions(
                            &openai_body,
                            model.as_deref(),
                            s.surplus_require_zdr,
                            s.surplus_privacy_level,
                            s.surplus_route_objective,
                            s.surplus_min_discount_pct,
                            s.surplus_provider_pin.as_deref(),
                            api_key.as_deref(),
                            wallet_ref,
                            s.surplus_max_turn_micro_usd,
                            s.surplus_prefer_permit2_upto,
                            Some(&s.spend_policy),
                            |guard| {
                                signed_guard = true;
                                if let Some(w) = &writer_for_cb {
                                    w(Some(guard))?;
                                }
                                Ok(())
                            },
                        )
                        .await?;
                    if signed_guard && let Some(w) = &writer {
                        let _ = w(None);
                    }
                    Ok(res.body)
                }
                DoorRoute::Zkapi => {
                    if let Some(zkapi) = self.current_zkapi_client() {
                        return zkapi
                            .chat_completion(&openai_body, identity, std::future::pending())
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
    use crate::zkapi::PayConnection;
    use cloak_core::SecretStore;
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    /// What a fake sender answers a Venice request with: a status and a body.
    type VeniceReply = (u16, String);

    /// A fake `cloak-sender` on loopback, named `name`. It signs each Venice
    /// sign-in, lists one Boundless model named after itself, answers each
    /// Venice request with what `venice` makes of it, and keeps every
    /// request it is sent.
    fn fake_sender(
        name: &'static str,
        venice: impl Fn(&Value) -> VeniceReply + Send + 'static,
    ) -> (SocketAddr, Arc<Mutex<Vec<Value>>>) {
        use crate::sender::{
            SENDER_FRAME_ANSWER, SENDER_FRAME_HEAD, SENDER_FRAME_PIECE, SENDER_FRAME_REQUEST,
            SENDER_FRAME_TURN, read_wire_frame, write_wire_frame,
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]);
                let Ok(Some((SENDER_FRAME_REQUEST, payload))) = read_wire_frame(&mut stream) else {
                    continue;
                };
                let req: Value = serde_json::from_slice(&payload).unwrap();
                kept.lock().unwrap().push(req.clone());
                let answer = match req["op"].as_str() {
                    Some("venice") => {
                        let (status, body) = venice(&req);
                        let head = json!({"status": status, "headers": {}}).to_string();
                        let _ = write_wire_frame(&mut stream, SENDER_FRAME_HEAD, head.as_bytes());
                        let _ = write_wire_frame(&mut stream, SENDER_FRAME_PIECE, body.as_bytes());
                        json!({"ok": {}})
                    }
                    Some("venice_sign") => json!({"ok": {"signature": "0xsig"}}),
                    Some("models") => {
                        json!({"ok": {"models": {"object": "list", "data": [{"id": name}]}}})
                    }
                    _ => json!({"stop": {"code": "failed", "detail": "unexpected op"}}),
                };
                let _ = write_wire_frame(&mut stream, SENDER_FRAME_ANSWER, answer.to_string().as_bytes());
            }
        });
        (addr, asked)
    }

    /// A client for the sender at `addr` whose opener counts each connection.
    fn counted(addr: SocketAddr, opened: &Arc<AtomicUsize>) -> Arc<SenderSidecarClient> {
        let opened = Arc::clone(opened);
        Arc::new(SenderSidecarClient::with_opener(Arc::new(move || {
            opened.fetch_add(1, Ordering::SeqCst);
            let stream = std::net::TcpStream::connect(addr).map_err(|_| cloak_stopped())?;
            let peer = stream.try_clone().map_err(|_| cloak_stopped())?;
            Ok(PayConnection {
                stream: Box::new(stream),
                hang_up: Box::new(move || {
                    let _ = peer.shutdown(std::net::Shutdown::Both);
                }),
            })
        })))
    }

    /// A source for the helper on this device that hands over `client`, and
    /// counts each time the door asks it to start the helper.
    fn helper_source(client: Arc<SenderSidecarClient>, starts: &Arc<AtomicUsize>) -> SenderClientSource {
        let starts = Arc::clone(starts);
        Arc::new(move || {
            starts.fetch_add(1, Ordering::SeqCst);
            let client = Arc::clone(&client);
            Box::pin(async move { Ok(client) })
        })
    }

    /// Venice as seen through the sender named `name`: its text models are
    /// one private model named after the sender, and a chat answers with the
    /// sender's name.
    fn venice_named(name: &'static str) -> impl Fn(&Value) -> VeniceReply + Send + 'static {
        move |req| {
            if req["url"].as_str().unwrap_or("").ends_with("models?type=text") {
                let listed = json!({"data": [{
                    "id": name,
                    "type": "text",
                    "model_spec": {
                        "name": name,
                        "privacy": "private",
                        "offline": false,
                        "availableContextTokens": 32768,
                        "capabilities": {"supportsTeeAttestation": false},
                        "pricing": {"input": {"usd": 0.5}, "output": {"usd": 2.0}},
                    },
                }]});
                (200, listed.to_string())
            } else {
                let reply = json!({"choices": [{"message": {"role": "assistant", "content": name}}]});
                (200, reply.to_string())
            }
        }
    }

    /// The key check lists Venice's models with the key, through the sender,
    /// as the client's identity; a key Venice refuses reads as refused, and
    /// no key sends nothing.
    #[tokio::test]
    async fn the_venice_key_check_lists_models_through_the_sender() {
        let (addr, asked) = fake_sender("helper", |req| {
            if req["headers"]["authorization"] == "Bearer venice-test-key" {
                let models = json!({"object": "list", "data": [{"id": "llama-3.3-70b"}, {"id": "qwen3-235b"}]});
                (200, models.to_string())
            } else {
                (401, json!({"error": "bad key"}).to_string())
            }
        });
        let identity = fresh_64_hex_identity();
        let client = VeniceClient::new(
            Arc::new(SenderSidecarClient::connect_tcp(addr).unwrap()),
            identity.clone(),
            false,
        );
        let models = client.fetch_models("venice-test-key").await.unwrap();
        assert_eq!(models.model_ids, ["llama-3.3-70b", "qwen3-235b"]);
        assert!(!models.via_tor);
        let first = asked.lock().unwrap()[0].clone();
        assert_eq!(first["op"], "venice");
        assert_eq!(first["identity"], identity.as_str());
        assert_eq!(first["method"], "GET");
        assert_eq!(first["url"], "https://api.venice.ai/api/v1/models");
        assert_eq!(first["headers"], json!({"authorization": "Bearer venice-test-key"}));
        assert_eq!(first["body"], Value::Null);

        let bad = client.fetch_models("wrong-key").await.unwrap_err();
        assert_eq!(bad.status, StatusCode::UNAUTHORIZED);

        let none = client.fetch_models("  ").await.unwrap_err();
        assert_eq!(none.code, "venice_api_key_missing");
        assert_eq!(asked.lock().unwrap().len(), 2);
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
        // A fake Venice behind the sender. A sign-in it is told to find
        // unfunded gets a bare 402, and one it is told to turn down gets its
        // challenge for credentials.
        let (addr, asked) = fake_sender("helper", |req| match req["headers"]["sign-in-with-x"].as_str() {
            Some("unfunded") => (402, "{}".to_string()),
            Some("turned-down") => (402, r#"{"authOptions":["x402"]}"#.to_string()),
            _ => (
                200,
                "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_string(),
            ),
        });
        let identity = fresh_64_hex_identity();
        let venice = VeniceClient::new(
            Arc::new(SenderSidecarClient::connect_tcp(addr).unwrap()),
            identity.clone(),
            false,
        );
        assert_eq!(venice.chat_url(), "https://api.venice.ai/api/v1/chat/completions");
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
        let sent = asked.lock().unwrap().clone();
        assert_eq!(
            sent[0]["headers"],
            json!({"authorization": "Bearer venice-key", "content-type": "application/json"})
        );
        assert_eq!(
            sent[1]["headers"],
            json!({"sign-in-with-x": "signed", "content-type": "application/json"})
        );
        for req in &sent {
            assert_eq!(req["identity"], identity.as_str());
            assert_eq!(req["method"], "POST");
            assert_eq!(req["url"], venice.chat_url());
            assert_eq!(req["body"], std::str::from_utf8(body).unwrap());
        }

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
    }

    #[tokio::test]
    async fn a_venice_failure_says_whether_the_request_left_this_pc() {
        use crate::sender::{SENDER_FRAME_TURN, read_wire_frame, write_wire_frame};

        // Nothing listens: no connection opened, so nothing was sent.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        let unreached = VeniceClient::new(
            Arc::new(SenderSidecarClient::connect_tcp(closed_addr).unwrap()),
            fresh_64_hex_identity(),
            true,
        );
        let err = unreached.chat_completions("k", b"{}").await.unwrap_err();
        assert_eq!(err.code, "venice_unavailable");
        assert!(crate::hold::nothing_charged(&err));

        // The sender took the request and closed before any answer: it may
        // have reached Venice.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let open_addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
            let _ = read_wire_frame(&mut stream);
        });
        let cut = VeniceClient::new(
            Arc::new(SenderSidecarClient::connect_tcp(open_addr).unwrap()),
            fresh_64_hex_identity(),
            true,
        );
        let err = cut.chat_completions("k", b"{}").await.unwrap_err();
        assert_eq!(err.code, "venice_failed");
        assert!(!crate::hold::nothing_charged(&err));
    }

    /// Connected apps' Boundless goes through the Sealed VM's sender whatever
    /// "Tor for Boundless & Venice" says, and nothing is sent while Cloak is
    /// stopped (`RegentsCloakApp.swift:456`). Their Venice follows the
    /// switch: the Sealed VM's sender with it on, and nothing sent while
    /// Cloak is stopped; the helper on this device with it off, started for
    /// the first request (`RegentsCloakApp.swift:679`, `Supervisor.swift:679`).
    /// Neither sender stands in for the other, and the helper never starts
    /// while the switch is on.
    #[tokio::test]
    async fn connected_apps_send_boundless_through_the_sealed_vm_and_venice_as_the_switch_says() {
        let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(
            dir.path().join("creds.sealed"),
            SecretStore::new(dir.path()),
        )
        .unwrap();
        creds.create_wallet(WalletKind::Tempo, "Tempo").unwrap();
        creds.set_venice_api_key(Some("venice-key".to_string())).unwrap();
        let settings = Arc::new(Mutex::new(CloudRouteSettings {
            venice_pays: VenicePays::Key,
            ..Default::default()
        }));
        assert!(settings.lock().unwrap().token_tor);
        let (vm_opened, helper_opened) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let helper_starts = Arc::new(AtomicUsize::new(0));
        let (vm_addr, vm_asked) = fake_sender("vm", venice_named("vm"));
        let (helper_addr, _) = fake_sender("helper", venice_named("helper"));
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            Arc::new(Mutex::new(creds)),
            Arc::clone(&settings),
        )
        .with_helper_sender(helper_source(counted(helper_addr, &helper_opened), &helper_starts));
        let opened = || (vm_opened.load(Ordering::SeqCst), helper_opened.load(Ordering::SeqCst));
        let started = || helper_starts.load(Ordering::SeqCst);
        let ask = || br#"{"model":"m","messages":[]}"#.to_vec();
        let identity = fresh_64_hex_identity();
        let from = |reply: Result<Vec<u8>, DoorFailure>, name: &str| {
            String::from_utf8_lossy(&reply.unwrap()).contains(&format!("\"{name}\""))
        };

        // Tor on and Cloak stopped: nothing is sent, and the helper is not used.
        for route in [DoorRoute::Tempo, DoorRoute::Venice] {
            assert_eq!(adapter.list_models(route).await.unwrap_err().code, "cloak_stopped");
            let err = adapter.complete(route, ask(), &identity).await.unwrap_err();
            assert_eq!(err.code, "cloak_stopped");
            assert!(crate::hold::nothing_charged(&err));
        }
        let err = adapter.list_models(DoorRoute::Zkapi).await.unwrap_err();
        assert_eq!(err.code, "zkapi_requires_sealed_vm");
        assert_eq!((opened(), started()), ((0, 0), 0));

        // Tor on and Cloak running: the Sealed VM's sender carries both.
        adapter.set_vm_sender_client(Some(counted(vm_addr, &vm_opened)));
        assert!(from(adapter.list_models(DoorRoute::Tempo).await, "vm"));
        assert!(from(adapter.list_models(DoorRoute::Venice).await, "vm"));
        assert!(from(adapter.complete(DoorRoute::Venice, ask(), &identity).await, "vm"));
        assert_eq!((opened(), started()), ((3, 0), 0));

        // Tor off: Venice goes through the helper, started for it, and
        // Boundless still through the Sealed VM.
        settings.lock().unwrap().token_tor = false;
        assert!(from(adapter.list_models(DoorRoute::Tempo).await, "vm"));
        assert!(from(adapter.list_models(DoorRoute::Venice).await, "helper"));
        assert!(from(adapter.complete(DoorRoute::Venice, ask(), &identity).await, "helper"));
        assert_eq!((opened(), started()), ((4, 2), 2));

        // Tor off and Cloak stopped: Boundless sends nothing rather than use
        // the helper.
        adapter.set_vm_sender_client(None);
        assert_eq!(adapter.list_models(DoorRoute::Tempo).await.unwrap_err().code, "cloak_stopped");
        let err = adapter.complete(DoorRoute::Tempo, ask(), &identity).await.unwrap_err();
        assert_eq!(err.code, "cloak_stopped");
        assert!(crate::hold::nothing_charged(&err));
        assert_eq!((opened(), started()), ((4, 2), 2));

        // The list went as a Tor identity of its own; the request as the one the door gave it,
        // its conversation's.
        let identities: Vec<String> = vm_asked
            .lock()
            .unwrap()
            .iter()
            .filter(|req| req["op"] == "venice")
            .map(|req| req["identity"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(identities.len(), 2);
        assert_eq!(identities[0].len(), 64);
        assert_ne!(identities[0], identity);
        assert_eq!(identities[1], identity);
    }

    #[tokio::test]
    async fn a_connected_apps_venice_request_pays_as_pay_with_says() {
        // A sender that signs each sign-in, in front of a Venice that finds
        // the wallet unfunded for the model "unfunded".
        let (sender_addr, asked) = fake_sender("helper", |req| {
            let body: Value = serde_json::from_str(req["body"].as_str().unwrap_or("{}")).unwrap();
            if body["model"] == "unfunded" {
                return (402, "{}".to_string());
            }
            (200, r#"{"choices":[{"message":{"role":"assistant","content":"paid"}}]}"#.to_string())
        });

        // The key is saved, Pay with is on Wallet, and Tor is off.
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
        // The helper on this PC fails its first start, with a code that
        // alone would keep a hold (`SenderSidecarClient::spawn`), and starts
        // after that.
        let starts = Arc::new(AtomicUsize::new(0));
        let helper = Arc::new(SenderSidecarClient::connect_tcp(sender_addr).unwrap());
        let source: SenderClientSource = {
            let starts = Arc::clone(&starts);
            Arc::new(move || {
                let first = starts.fetch_add(1, Ordering::SeqCst) == 0;
                let helper = Arc::clone(&helper);
                Box::pin(async move {
                    if first {
                        return Err(DoorFailure::new(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "sender_io_error",
                            "Cloak's payment helper did not start.",
                        ));
                    }
                    Ok(helper)
                })
            })
        };
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            Arc::clone(&creds),
            Arc::clone(&settings),
        )
        .with_helper_sender(source);
        let ask = |model: &str| format!(r#"{{"model":"{model}","messages":[]}}"#).into_bytes();
        let identity = fresh_64_hex_identity();

        // No wallet: refused before the helper starts or anything is sent,
        // never paid with the key.
        let err = adapter.complete(DoorRoute::Venice, ask("m"), &identity).await.unwrap_err();
        assert_eq!(err.code, "venice_wallet_required");
        assert!(crate::hold::nothing_charged(&err));
        let err = adapter.list_models(DoorRoute::Venice).await.unwrap_err();
        assert_eq!(err.code, "venice_wallet_required");
        assert_eq!(starts.load(Ordering::SeqCst), 0);

        // A wallet but the helper on this PC does not start: still nothing
        // sent, and the hold is given back.
        creds
            .lock()
            .unwrap()
            .create_wallet(WalletKind::Venice, "Venice")
            .unwrap();
        let err = adapter.complete(DoorRoute::Venice, ask("m"), &identity).await.unwrap_err();
        assert_eq!(err.code, "sender_sidecar_unavailable");
        assert!(crate::hold::nothing_charged(&err));
        assert!(asked.lock().unwrap().is_empty());

        // Paid from the wallet: the request carries a sign-in and no key.
        let reply = adapter.complete(DoorRoute::Venice, ask("m"), &identity).await.unwrap();
        assert!(String::from_utf8_lossy(&reply).contains("paid"));
        // Venice finds the wallet unfunded: nothing was charged, and the
        // words say what to do without naming Tor, which is off.
        let err = adapter
            .complete(DoorRoute::Venice, ask("unfunded"), &identity)
            .await
            .unwrap_err();
        assert_eq!(err.code, "insufficient_funds");
        assert!(crate::hold::nothing_charged(&err));
        assert_eq!(err.message, VeniceStopKind::NoBalance.words(false));

        // Pay with on Key: the key alone.
        settings.lock().unwrap().venice_pays = VenicePays::Key;
        adapter.complete(DoorRoute::Venice, ask("m"), &identity).await.unwrap();

        let sent = asked.lock().unwrap().clone();
        let ops: Vec<&str> = sent.iter().map(|req| req["op"].as_str().unwrap()).collect();
        assert_eq!(ops, ["venice_sign", "venice", "venice_sign", "venice", "venice"]);
        for req in [&sent[1], &sent[3]] {
            assert!(req["headers"].get("authorization").is_none());
            assert!(req["headers"]["sign-in-with-x"].is_string());
        }
        assert_eq!(
            sent[4]["headers"],
            json!({"authorization": "Bearer venice-key", "content-type": "application/json"})
        );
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

        let models = client.models(NearRoute::Direct, false).await.unwrap();
        assert!(String::from_utf8_lossy(&models).contains("Qwen/Qwen3.8-27B"));

        let proof = client
            .check("Qwen/Qwen3.8-27B", NearRoute::Direct, 600, false)
            .await
            .unwrap();
        assert_eq!(proof.gpus, 4);
        assert!(proof.hybrid_pqc);

        let res = client
            .ask(
                "Qwen/Qwen3.8-27B",
                "near-test-key",
                br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}]}"#,
                NearRoute::Direct,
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
        let models = client.models(NearRoute::Direct, false).await.unwrap();
        assert!(String::from_utf8_lossy(&models).contains("line-4"));
    }

    /// With Tor for NEAR AI on, a connected app's NEAR request goes only through the Tor
    /// Cloak started: while it isn't running, and under `cloak serve`, which starts none,
    /// the NEAR helper hears nothing, so nothing is sent.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_connected_apps_near_request_over_tor_goes_only_through_cloaks_own_tor() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let mock_bin = dir.path().join("mock-cloak-near");
        let heard = dir.path().join("heard");
        std::fs::write(
            &mock_bin,
            "#!/bin/sh\nIFS= read -r line && printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/heard\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&mock_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let store = SecretStore::new(dir.path());
        let mut creds =
            EncryptedCredentialStore::open(dir.path().join("creds.sealed"), store).unwrap();
        creds.set_near_api_key(Some("near-test-key".to_string())).unwrap();
        let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings {
            near_tor: true,
            ..CloudRouteSettings::default()
        }));
        let cloak_tor: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
        let adapter = |tor: Option<CloakTorSource>| {
            let helper = mock_bin.clone();
            let adapter = CompositeUpstreamAdapter::new(
                Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
                Arc::clone(&creds),
                Arc::clone(&settings),
            )
            .with_near_client(Arc::new(move || {
                let helper = helper.clone();
                Box::pin(async move { Ok(NearSidecarClient::new(helper)) })
            }));
            match tor {
                Some(tor) => adapter.with_cloak_tor(tor),
                None => adapter,
            }
        };
        let in_app = adapter(Some(Arc::new({
            let cloak_tor = Arc::clone(&cloak_tor);
            move || *cloak_tor.lock().unwrap()
        })));
        let serve = adapter(None);
        let body = br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}]}"#;

        for door in [&in_app, &serve] {
            let listed = door.list_models(DoorRoute::Near).await.unwrap_err();
            assert_eq!(listed.code, "tor_down");
            let asked = door
                .complete(DoorRoute::Near, body.to_vec(), "near")
                .await
                .unwrap_err();
            assert_eq!(asked.code, "tor_down");
        }
        assert!(!heard.exists(), "the NEAR helper heard a request");

        let socks = SocketAddr::from(([127, 0, 0, 1], 19050));
        *cloak_tor.lock().unwrap() = Some(socks);
        assert_eq!(in_app.near_route(true).unwrap(), NearRoute::Tor(socks));
        assert_eq!(NearRoute::Tor(socks).line()["addr"], "127.0.0.1:19050");
        assert!(serve.near_route(true).is_err());
        for door in [&in_app, &serve] {
            assert_eq!(door.near_route(false).unwrap(), NearRoute::Direct);
        }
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
                &fresh_64_hex_identity(),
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
                &fresh_64_hex_identity(),
            )
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&zk_reply).contains("zkapi live"));
    }
}
