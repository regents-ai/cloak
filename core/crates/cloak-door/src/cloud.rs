use std::collections::{BTreeMap, HashSet}; use std::net::SocketAddr; use std::path::{Path, PathBuf}; use std::process::Stdio; use std::sync::{Arc, LazyLock, Mutex}; use std::time::{Duration, Instant};
use axum::http::StatusCode; use cloak_core::{ BOUNDLESS_X402_API_ORIGIN, CloakConfig, DoorRoute, build_boundless_x402_headers,
    is_allowed_boundless_x402_url, EncryptedCredentialStore, SURPLUS_API_ORIGIN, SURPLUS_BASE_USDC,
    SURPLUS_CATALOG_MAX_AGE_SECS, SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SURPLUS_ROUTE_PROBE_MAX_MICRO_USD,
    SURPLUS_ROUTE_PROBE_MAX_TOKENS, SURPLUS_UPTO_PERMIT2_PROXY, SecurityProfile, SpendPolicy, SurplusCatalogModel,
    SurplusChatPolicy, SurplusEip3009Transfer, SurplusPaymentGuard, SurplusPaymentScheme, SurplusPermit2Transfer,
    SurplusPrivacyLevel, SurplusProviderCatalog, SurplusRouteObjective, SurplusRouteProbeResult,
    SurplusTurnReceipt, SurplusUpstreamProvider, SurplusX402Terms, VeniceAccountStatus, VenicePays,
    WalletKind, WalletSigningKey, build_surplus_chat_headers, decimal_uint256_from_bytes, encode_exact_payment_signature_header, encode_permit2_payment_signature_header,
    is_allowed_surplus_url, sign_eip3009_exact, sign_permit2_upto, surplus_chat_completions_path, write_owner_only_atomically, }; use rand::RngCore; use rand::rngs::OsRng;
use serde::{Deserialize, Serialize, de::DeserializeOwned}; use serde_json::{Value, json}; use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command}; use crate::chat_stream::{ChatStreamError, StreamedReply, read_chat_stream}; use crate::error::DoorFailure;
use crate::sender::{ SenderSidecarClient, VENICE_API, VeniceAnswer, VeniceStop, VeniceStopKind, fresh_64_hex_identity, };
use crate::server::{BoxFuture, LoopbackUpstreamAdapter, UpstreamAdapter}; use crate::zkapi::ZkApiClient; pub const DEFAULT_NEAR_MODEL: &str = "Qwen/Qwen3.8-27B";
pub const NEAR_KEY_WORDS: &str = "Add your NEAR key in Private Cloud."; pub const VENICE_KEY_WORDS: &str = "Add your Venice key in Private Cloud.";
pub const VENICE_WALLET_WORDS: &str = "Create a Venice wallet in Private Cloud.";
pub const SURPLUS_WALLET_WORDS: &str = "Create or fund a Surplus Base wallet (or add a Surplus API key) in Private Cloud.";
const NEAR_TOR_STOPPED_WORDS: &str = "Start Cloak to route NEAR AI Gateway through Tor, or turn off Tor for NEAR in Private Cloud."; const SIDECAR_TIMEOUT: Duration = Duration::from_secs(120);
pub const DEFAULT_PHALA_MODEL: &str = "qwen/qwen3.8-27b"; pub const PHALA_KEY_WORDS: &str = "Add your Phala key in Private Cloud.";
const PHALA_TOR_STOPPED_WORDS: &str = "Start Cloak to route Phala through Tor, or turn off Tor for cloud providers in Private Cloud.";
const PHALA_RECEIPT_WORDS: &str = "Phala's signed receipt for this reply was missing or didn't match, so the reply isn't shown. The message was already sent and may have been charged.";
const SEALED_VM_WORDS: &str = "zkAPI Anon Inference needs the Sealed VM. Start it in Private Cloud, then try again.";
const SIGNATURE_INVALID_STOP: &str = "the reply was refused: response signature failed verification:";
const SIGNATURE_REQUIRED_STOP: &str = "the reply was refused: required response signature unavailable:";
const MAX_BUFFERED_STREAM_BYTES: usize = 16 * 1024 * 1024;
type SurplusCredentials = (Option<String>, Option<String>);
type SurplusSigner = Arc<dyn Fn() -> Option<(String, WalletSigningKey)> + Send + Sync>;
fn locate_sidecar(env_var: &str, stem: &str, guest_subdir: &str, extra_dev_rel: Option<&str>) -> Option<PathBuf> {
    let bin = if cfg!(windows) { format!("{stem}.exe") } else { stem.to_string() };
    let (guest_rel, guest_dbg) = (format!("guest/{guest_subdir}/target/release"), format!("guest/{guest_subdir}/target/debug"));
    let mut dev_rels = vec!["windows/src-tauri/target/cloud-binaries", guest_rel.as_str(), guest_dbg.as_str()];
    if let Some(extra) = extra_dev_rel { dev_rels.push(extra); }
    cloak_core::sidecar_integrity::locate_installed_sidecar(
        env_var, &[bin.as_str()], &["../Helpers", "../Resources/sender", "binaries", "../binaries", ""],
        &["binaries", ""], &dev_rels, false,
    )
}
pub fn locate_near_sidecar() -> Option<PathBuf> { locate_sidecar("CLOAK_NEAR_BIN", "cloak-near", "near", None) }
pub fn locate_sender_sidecar() -> Option<PathBuf> { locate_sidecar("CLOAK_SENDER_BIN", "cloak-sender", "sender", None) }
pub fn locate_handoff_sidecar() -> Option<PathBuf> { locate_sidecar("CLOAK_HANDOFF_BIN", "cloak-handoff", "handoff", Some("handoff")) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum NearRoute { Direct, Tor(SocketAddr) }
impl NearRoute {
    pub fn pick(near_tor: bool, cloak_tor: Option<SocketAddr>) -> Option<Self> { if near_tor { cloak_tor.map(Self::Tor) } else { Some(Self::Direct) } }
    pub fn via_tor(self) -> bool { matches!(self, Self::Tor(_)) }
    fn line(self) -> Value { match self { Self::Direct => json!({"via": "direct"}),
            Self::Tor(s) => json!({"via": "tor_tcp", "addr": s.to_string(), "service_identity": fresh_tor_identity(), "intel_identity": fresh_tor_identity()}), } } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct NearAttestationProof { pub passed_at: u64, pub model_servers: usize,
    pub gpus: usize, pub model_key: String, pub gateway_tls_key_sha256: String, pub tls_protocol: Option<String>, pub tls_cipher_suite: Option<String>,
    pub tls_key_exchange: Option<String>, pub hybrid_pqc: bool, }
impl NearAttestationProof {
    pub fn summary(&self) -> String {
        let s = if self.model_servers == 1 { "1 server".into() } else { format!("{} servers", self.model_servers) };
        let g = if self.gpus == 1 { "1 GPU".into() } else { format!("{} GPUs", self.gpus) };
        let pq = if self.hybrid_pqc { " · PQ-TLS" } else { "" };
        format!("Intel TDX + GPU TEE ({s}, {g} · E2EE v4{pq})")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct PhalaProof { pub passed_at: u64, pub keyset_digest: String,
    pub not_after: u64, pub tls_key_sha256: String, pub app_id: String, pub compose_sha256: String, pub repo_url: String, pub repo_commit: String,
    pub tls_protocol: Option<String>, pub tls_cipher_suite: Option<String>, pub tls_key_exchange: Option<String>, pub hybrid_pqc: bool, }
impl PhalaProof {
    pub fn summary(&self) -> String { format!("Phala gateway verified · code {}{}", self.repo_commit.get(..7).unwrap_or(&self.repo_commit), if self.hybrid_pqc { " · PQ-TLS" } else { "" }) } }
/// Read from the helper's snake_case receipt line; written camelCase for the apps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all(serialize = "camelCase"))] pub struct PhalaUpstream { pub session_id: String, pub model_id: String,
    pub host: String, pub tee_source: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all(serialize = "camelCase"))] pub struct PhalaReceipt { pub id: String, pub served_at: u64,
    pub key_id: String, pub request_sha256: String, pub response_sha256: String, pub upstream: Vec<PhalaUpstream>, }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct PhalaCompletionResult { pub proof: PhalaProof, pub reply_bytes: Vec<u8>, pub receipt: PhalaReceipt, }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct PhalaAskStop { pub failure: DoorFailure, pub sent: bool, }
impl From<PhalaAskStop> for DoorFailure {
    fn from(stop: PhalaAskStop) -> Self { stop.failure } }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct NearCompletionResult { pub proof: NearAttestationProof, pub reply_bytes: Vec<u8>, pub signature: NearResponseSignature, }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)] pub enum NearSigner { #[serde(rename = "provider_tee")] ModelServer, #[serde(rename = "gateway")] Gateway, }
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)] #[serde(tag = "status", rename_all = "lowercase")] pub enum NearResponseSignature {
    Verified { kind: NearSigner, chat_id: String, signing_algo: String, signing_address: String, request_hash: String, response_hash: String },
    Unavailable { chat_id: Option<String>, detail: String }, }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct NearAskStop { pub failure: DoorFailure, pub sent: bool, pub signature_block: Option<NearSignatureBlock>, }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum NearSignatureBlock { Invalid, RequiredButUnavailable }
impl From<NearAskStop> for DoorFailure {
    fn from(stop: NearAskStop) -> Self { stop.failure } } struct HelperBroke { failure: DoorFailure, delivered: bool }
impl From<HelperBroke> for DoorFailure {
    fn from(b: HelperBroke) -> Self { b.failure } }
fn near_stop(failure: DoorFailure, sent: bool) -> NearAskStop { NearAskStop { failure, sent, signature_block: None } }
fn helper_words(service: DoorRoute, what: &str) -> String { format!("Cloak's {} helper {what}", service.provider_name()) }
fn helper_unreadable(service: DoorRoute, detail: &str) -> DoorFailure {
    DoorFailure::new(StatusCode::BAD_GATEWAY, "invalid_upstream_response", helper_words(service, "may be damaged. Install Cloak again, then try again.")).with_detail(detail) }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearStreamFinal {
    pub proof: NearAttestationProof,
    pub signature: NearResponseSignature,
    pub chunk_count: u64,
}

pub struct NearStreamHandle {
    pub rx: tokio::sync::mpsc::Receiver<crate::provider_stream::StreamEvent>,
    pub outcome: tokio::sync::oneshot::Receiver<Result<NearStreamFinal, NearAskStop>>,
}

#[derive(Debug, Clone)] pub struct NearSidecarClient { sidecar_path: PathBuf }
impl NearSidecarClient {
    pub fn new(sidecar_path: impl Into<PathBuf>) -> Self { Self { sidecar_path: sidecar_path.into() } }
    pub fn discover(service: DoorRoute) -> Result<Self, DoorFailure> { locate_near_sidecar().map(Self::new).ok_or_else(|| {
            DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "near_sidecar_missing", helper_words(service, "is missing. Install Cloak again to put it back, then try again."))
                .with_detail("cloak-near was not found; build guest/near or set CLOAK_NEAR_BIN") }) }
    pub fn sidecar_path(&self) -> &Path { &self.sidecar_path }
    pub async fn models(&self, route: NearRoute, require_pq: bool) -> Result<Vec<u8>, DoorFailure> {
        parse_near_models_answer(&self.exchange(DoorRoute::Near, &json!({"request": "models", "route": route.line(), "require_pq": require_pq})).await?, route.via_tor()) }
    pub async fn check(&self, model: &str, route: NearRoute, proof_age_secs: u64, require_pq: bool) -> Result<NearAttestationProof, DoorFailure> {
        let req = json!({"request": "check", "model": model, "route": route.line(), "proof_age": proof_age_secs, "require_pq": require_pq});
        parse_near_check_answer(&self.exchange(DoorRoute::Near, &req).await?, route.via_tor()) }
    #[allow(clippy::too_many_arguments)] pub async fn ask(&self, model: &str, api_key: &str, openai_body: &[u8], route: NearRoute,
        proof_age_secs: u64, require_pq: bool, require_signature: bool,) -> Result<NearCompletionResult, NearAskStop> { if api_key.trim().is_empty() {
            return Err(near_stop(DoorFailure::new(StatusCode::UNAUTHORIZED, "near_api_key_missing", NEAR_KEY_WORDS), false)); }
        let body_val: Value = serde_json::from_slice(openai_body).map_err(|_| near_stop(DoorFailure::unreadable_request("the NEAR chat body is not JSON"), false))?;
        let req = json!({ "request": "ask", "model": model, "route": route.line(), "proof_age": proof_age_secs,
            "key": api_key, "body": body_val, "require_pq": require_pq, "require_signature": require_signature, });
        let answer = self.exchange(DoorRoute::Near, &req).await.map_err(|b| near_stop(b.failure, b.delivered))?; parse_near_ask_answer(&answer, route.via_tor()) }
    #[allow(clippy::too_many_arguments)]
    pub async fn ask_stream(
        &self, model: &str, api_key: &str, openai_body: &[u8], route: NearRoute, proof_age_secs: u64,
        require_pq: bool, require_signature: bool, redaction_map: Option<cloak_core::RedactionMap>,
    ) -> Result<NearStreamHandle, NearAskStop> {
        let mut body_obj = match parse_helper_json_body(
            api_key, "near_api_key_missing", NEAR_KEY_WORDS, openai_body, "the NEAR chat body is not JSON",
        ) {
            Ok(Value::Object(obj)) => obj,
            Ok(_) => return Err(near_stop(DoorFailure::unreadable_request("the NEAR chat body is not JSON"), false)),
            Err(f) => return Err(near_stop(f, false)),
        };
        if body_obj.get("model").and_then(Value::as_str).is_none_or(|m| m.trim().is_empty() || m == "cloak-local") {
            body_obj.insert("model".into(), Value::String(model.to_owned()));
        }
        body_obj.insert("stream".into(), Value::Bool(true));
        body_obj.entry("stream_options").or_insert_with(|| json!({ "include_usage": true }));
        let req = json!({
            "request": "ask_stream", "model": model, "route": route.line(), "proof_age": proof_age_secs,
            "key": api_key, "body": Value::Object(body_obj), "require_pq": require_pq, "require_signature": require_signature,
        });
        let line = encode_helper_request(&req).map_err(|f| near_stop(f, false))?;
        let mut helper = self.acquire_helper(DoorRoute::Near).await.map_err(|f| near_stop(f, false))?;
        let (use_tor, quit_words) = (route.via_tor(), helper_words(DoorRoute::Near, "quit before it answered. Try again."));
        let (first_val, first_len) = send_helper_line(&mut helper, DoorRoute::Near, &line)
            .await.map_err(|b| near_stop(b.failure, b.delivered))?;
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let (outcome_tx, outcome_rx) = tokio::sync::oneshot::channel();
        let mut tr = crate::provider_stream::IncrementalSseTranslator::new(
            DoorRoute::Near.destination_host(), Some(model.to_owned()), redaction_map,
        );
        // When require_signature is enabled, withhold chunks until `replied` confirms `/v1/signature/{id}`.
        let (mut buffered_chunks, mut buffered_bytes) = (Vec::<Value>::new(), 0usize);
        match first_val.get("answer").and_then(Value::as_str) {
            Some("stopped") => { return_helper(helper).await; return Err(parse_near_stopped(&first_val, use_tor)); }
            Some("replied") => {
                return_helper(helper).await;
                return Err(near_stop(DoorFailure::bad_gateway("near_empty_reply", "NEAR returned an empty stream."), true));
            }
            Some("chunk") => {
                push_near_chunk(
                    &first_val, first_len, require_signature, &mut buffered_chunks, &mut buffered_bytes, &mut tr, &tx,
                ).await?;
            }
            _ => return Err(near_stop(helper_unreadable(DoorRoute::Near, "cloak-near answered an ask_stream unexpectedly"), true)),
        }
        tokio::spawn(async move {
            async fn finish_err(
                tx: &tokio::sync::mpsc::Sender<crate::provider_stream::StreamEvent>,
                outcome_tx: tokio::sync::oneshot::Sender<Result<NearStreamFinal, NearAskStop>>,
                stop: NearAskStop,
            ) {
                let _ = tx.send(crate::provider_stream::failure_to_stream_event(&stop.failure)).await;
                let _ = outcome_tx.send(Err(stop));
            }
            let mut buf = String::new();
            loop {
                buf.clear();
                let val = match read_near_stream_line(&mut helper, &mut buf, &tx, &quit_words).await {
                    Ok(Some(v)) => v,
                    Ok(None) => return,
                    Err(f) => return finish_err(&tx, outcome_tx, near_stop(f, true)).await,
                };
                match val.get("answer").and_then(Value::as_str) {
                    Some("chunk") => match push_near_chunk(
                        &val, buf.len(), require_signature, &mut buffered_chunks, &mut buffered_bytes, &mut tr, &tx,
                    ).await {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(stop) => { drop(helper); return finish_err(&tx, outcome_tx, stop).await; }
                    },
                    Some("replied") => {
                        let final_res = parse_near_stream_replied(&val);
                        return_helper(helper).await;
                        match final_res {
                            Ok(meta) => {
                                for chunk in buffered_chunks.drain(..) {
                                    for ev in tr.push_bytes(format!("data: {chunk}\n\n").as_bytes()) {
                                        if tx.send(ev).await.is_err() { return; }
                                    }
                                }
                                for ev in tr.push_bytes(b"data: [DONE]\n\n") { let _ = tx.send(ev).await; }
                                let _ = outcome_tx.send(Ok(meta));
                            }
                            Err(stop) => finish_err(&tx, outcome_tx, stop).await,
                        }
                        return;
                    }
                    Some("stopped") => {
                        let stop = parse_near_stopped(&val, use_tor);
                        return_helper(helper).await;
                        return finish_err(&tx, outcome_tx, stop).await;
                    }
                    _ => return finish_err(
                        &tx, outcome_tx, near_stop(helper_unreadable(DoorRoute::Near, "unexpected cloak-near stream answer"), true),
                    ).await,
                }
            }
        });
        Ok(NearStreamHandle { rx, outcome: outcome_rx })
    }
    pub async fn phala_models(&self, route: NearRoute) -> Result<Vec<u8>, DoorFailure> {
        let req = json!({"request": "phala_models", "route": route.line()});
        parse_phala_models_answer(&self.exchange(DoorRoute::Phala, &req).await?, route.via_tor())
    }
    pub async fn phala_check(&self, route: NearRoute, proof_age_secs: u64) -> Result<PhalaProof, DoorFailure> {
        let req = json!({"request": "phala_check", "route": route.line(), "proof_age": proof_age_secs});
        parse_phala_check_answer(&self.exchange(DoorRoute::Phala, &req).await?, route.via_tor())
    }
    pub async fn phala_ask(&self, api_key: &str, openai_body: &[u8], route: NearRoute, proof_age_secs: u64) -> Result<PhalaCompletionResult, PhalaAskStop> {
        let body = parse_helper_json_body(
            api_key, "phala_api_key_missing", PHALA_KEY_WORDS, openai_body, "the Phala chat body is not JSON",
        ).map_err(|failure| PhalaAskStop { failure, sent: false })?;
        let req = json!({"request": "phala_ask", "route": route.line(), "proof_age": proof_age_secs, "key": api_key, "body": body});
        let answer = self.exchange(DoorRoute::Phala, &req).await.map_err(|b| PhalaAskStop { failure: b.failure, sent: b.delivered })?;
        parse_phala_ask_answer(&answer, route.via_tor())
    }
    async fn take_or_start_helper(&self, slot: &mut Option<RunningHelper>, service: DoorRoute) -> Result<RunningHelper, DoorFailure> {
        let kept = slot.take().filter(|k| k.path == self.sidecar_path)
            .and_then(|mut k| matches!(k.child.try_wait(), Ok(None)).then_some(k));
        match kept { Some(h) => Ok(h), None => self.start(service).await }
    }
    async fn acquire_helper(&self, service: DoorRoute) -> Result<RunningHelper, DoorFailure> {
        let mut slot = NEAR_HELPER.lock().await;
        self.take_or_start_helper(&mut slot, service).await
    }
    pub(crate) async fn warm_helper(&self, service: DoorRoute) -> Result<(), DoorFailure> {
        let mut slot = NEAR_HELPER.lock().await;
        let helper = self.take_or_start_helper(&mut slot, service).await?;
        *slot = Some(helper);
        Ok(())
    }
    async fn exchange(&self, service: DoorRoute, request: &Value) -> Result<Value, HelperBroke> {
        let line = encode_helper_request(request).map_err(|failure| HelperBroke { failure, delivered: false })?;
        let mut slot = NEAR_HELPER.lock().await;
        let mut helper = self.take_or_start_helper(&mut slot, service).await
            .map_err(|failure| HelperBroke { failure, delivered: false })?;
        let outcome = send_helper_line(&mut helper, service, &line).await.map(|(v, _)| v);
        if outcome.is_ok() { *slot = Some(helper); }
        outcome
    }
    async fn start(&self, service: DoorRoute) -> Result<RunningHelper, DoorFailure> {
        let start_words = helper_words(service, "didn't start. Install Cloak again, then try again.");
        let verify_path = self.sidecar_path.clone();
        tokio::task::spawn_blocking(move || cloak_core::verify_sidecar_before_spawn(&verify_path))
            .await
            .map_err(|e| DoorFailure::unavailable("near_sidecar_integrity_failed", start_words.clone()).with_detail(e.to_string()))?
            .map_err(|e| DoorFailure::unavailable("near_sidecar_integrity_failed", start_words.clone()).with_detail(e.to_string()))?;
        let io_err = |w: &str| {
            DoorFailure::internal("near_sidecar_io", start_words.clone()).with_detail(format!("no {w} pipe to cloak-near"))
        };
        let mut cmd = Command::new(&self.sidecar_path);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        cloak_core::configure_child_death_signal(cmd.as_std_mut());
        let mut child = cmd.spawn().map_err(|e| {
            DoorFailure::unavailable("near_sidecar_spawn_failed", start_words.clone()).with_detail(format!("starting cloak-near: {e}"))
        })?;
        let pid = child.id().unwrap_or(0);
        let _job = child.id().and_then(|pid| cloak_core::ProcessJobObject::attach_pid(pid).ok());
        let stdin = child.stdin.take().ok_or_else(|| io_err("stdin"))?;
        let stdout = BufReader::new(child.stdout.take().ok_or_else(|| io_err("stdout"))?);
        if pid > 0 && let Ok(mut pids) = ACTIVE_NEAR_HELPER_PIDS.lock() { pids.insert(pid); }
        Ok(RunningHelper { path: self.sidecar_path.clone(), pid, child, stdin, stdout, _job })
    }
}

fn parse_helper_json_body(
    api_key: &str, missing_code: &'static str, missing_words: &'static str, body: &[u8], bad_msg: &'static str,
) -> Result<Value, DoorFailure> {
    if api_key.trim().is_empty() { return Err(DoorFailure::new(StatusCode::UNAUTHORIZED, missing_code, missing_words)); }
    serde_json::from_slice(body).map_err(|_| DoorFailure::unreadable_request(bad_msg))
}

async fn read_near_stream_line(
    helper: &mut RunningHelper, buf: &mut String, tx: &tokio::sync::mpsc::Sender<crate::provider_stream::StreamEvent>, quit_words: &str,
) -> Result<Option<Value>, DoorFailure> {
    let read_res = tokio::select! {
        biased;
        _ = tx.closed() => return Ok(None),
        res = tokio::time::timeout(SIDECAR_TIMEOUT, helper.stdout.read_line(buf)) => res,
    };
    match read_res {
        Ok(Ok(0)) => Err(DoorFailure::bad_gateway("near_sidecar_empty", quit_words).with_detail("cloak-near exited mid-stream")),
        Ok(Ok(_)) => serde_json::from_str::<Value>(buf.trim()).map(Some)
            .map_err(|_| helper_unreadable(DoorRoute::Near, "a cloak-near stream line is not JSON")),
        Ok(Err(e)) => Err(
            DoorFailure::bad_gateway("near_sidecar_io", quit_words).with_detail(format!("reading stream from cloak-near: {e}")),
        ),
        Err(_) => Err(DoorFailure::new(
            StatusCode::GATEWAY_TIMEOUT, "near_timed_out",
            format!("{} timed out mid-stream. Try again.", DoorRoute::Near.provider_name()),
        )),
    }
}

fn encode_helper_request(req: &Value) -> Result<Vec<u8>, DoorFailure> {
    let mut line = serde_json::to_vec(req).map_err(|_| DoorFailure::unreadable_request("the cloak-near request did not serialize"))?;
    line.push(b'\n');
    Ok(line)
}

async fn return_helper(h: RunningHelper) {
    let mut slot = NEAR_HELPER.lock().await;
    if slot.is_none() { *slot = Some(h); }
}

async fn send_helper_line(helper: &mut RunningHelper, service: DoorRoute, line: &[u8]) -> Result<(Value, usize), HelperBroke> {
    let quit_words = helper_words(service, "quit before it answered. Try again.");
    let quit = |d: String| DoorFailure::bad_gateway("near_sidecar_io", quit_words.clone()).with_detail(d);
    let mut delivered = false;
    let outcome = tokio::time::timeout(SIDECAR_TIMEOUT, async {
        helper.stdin.write_all(line).await.map_err(|e| quit(format!("writing the request to cloak-near: {e}")))?;
        helper.stdin.flush().await.map_err(|e| quit(format!("flushing the request to cloak-near: {e}")))?;
        delivered = true;
        let mut resp = String::new();
        let n = helper.stdout.read_line(&mut resp).await.map_err(|e| quit(format!("reading the answer from cloak-near: {e}")))?;
        if n == 0 || resp.trim().is_empty() {
            return Err(DoorFailure::bad_gateway("near_sidecar_empty", quit_words.clone())
                .with_detail("cloak-near exited without an answer"));
        }
        let val = serde_json::from_str::<Value>(resp.trim())
            .map_err(|_| helper_unreadable(service, "the cloak-near answer is not JSON"))?;
        Ok((val, resp.len()))
    }).await.unwrap_or_else(|_| Err(DoorFailure::new(
        StatusCode::GATEWAY_TIMEOUT, "near_timed_out",
        format!("{} took too long to check its hardware or answer. Try again.", service.provider_name()),
    ).with_detail(format!("no answer from cloak-near in {} seconds", SIDECAR_TIMEOUT.as_secs()))));
    outcome.map_err(|failure| HelperBroke { failure, delivered })
}

async fn push_near_chunk(
    val: &Value, raw_len: usize, require_signature: bool, buffered_chunks: &mut Vec<Value>, buffered_bytes: &mut usize,
    tr: &mut crate::provider_stream::IncrementalSseTranslator, tx: &tokio::sync::mpsc::Sender<crate::provider_stream::StreamEvent>,
) -> Result<bool, NearAskStop> {
    let Some(chunk) = val.get("chunk") else {
        return Err(near_stop(helper_unreadable(DoorRoute::Near, "the helper's stream chunk has no chunk object"), true));
    };
    if require_signature {
        *buffered_bytes = buffered_bytes.saturating_add(raw_len);
        if *buffered_bytes > MAX_BUFFERED_STREAM_BYTES {
            return Err(near_stop(DoorFailure::bad_gateway(
                "near_stream_too_large", "NEAR stream exceeded safety buffer before signature verification.",
            ), true));
        }
        buffered_chunks.push(chunk.clone());
    } else {
        for ev in tr.push_bytes(format!("data: {chunk}\n\n").as_bytes()) {
            if tx.send(ev).await.is_err() { return Ok(false); }
        }
    }
    Ok(true)
}

pub fn shutdown_near_helper() {
    if let Ok(mut slot) = NEAR_HELPER.try_lock() && let Some(mut h) = slot.take() { let _ = h.child.start_kill(); }
    let remaining: Vec<u32> = ACTIVE_NEAR_HELPER_PIDS.lock().map(|mut p| p.drain().collect()).unwrap_or_default();
    for pid in remaining.into_iter().filter(|&p| p > 0) {
        #[cfg(unix)]
        let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).status();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).creation_flags(0x0800_0000).status();
        }
    }
}

static ACTIVE_NEAR_HELPER_PIDS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static NEAR_HELPER: tokio::sync::Mutex<Option<RunningHelper>> = tokio::sync::Mutex::const_new(None);

struct RunningHelper {
    path: PathBuf, pid: u32, child: Child, stdin: ChildStdin, stdout: BufReader<ChildStdout>,
    _job: Option<cloak_core::ProcessJobObject>,
}

impl Drop for RunningHelper {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        if self.pid > 0 && let Ok(mut pids) = ACTIVE_NEAR_HELPER_PIDS.lock() { pids.remove(&self.pid); }
    }
}

fn fresh_tor_identity() -> String { let mut b = [0u8; 8]; OsRng.fill_bytes(&mut b); hex::encode(b) }
fn hybrid_pqc(key_exchange: Option<&str>) -> bool { key_exchange.is_some_and(|k| k.to_ascii_uppercase().contains("MLKEM")) }
#[derive(Deserialize)] struct WireProofLine { passed_at: u64, model_servers: usize, gpus: usize, model_key: String, gateway_tls_key_sha256: String,
    #[serde(default)] tls_protocol: Option<String>, #[serde(default)] tls_cipher_suite: Option<String>, #[serde(default)] tls_key_exchange: Option<String>, }
impl From<WireProofLine> for NearAttestationProof {
    fn from(w: WireProofLine) -> Self { let hybrid_pqc = hybrid_pqc(w.tls_key_exchange.as_deref()); Self {
            passed_at: w.passed_at, model_servers: w.model_servers, gpus: w.gpus, model_key: w.model_key,
            gateway_tls_key_sha256: w.gateway_tls_key_sha256, tls_protocol: w.tls_protocol, tls_cipher_suite: w.tls_cipher_suite, tls_key_exchange: w.tls_key_exchange, hybrid_pqc,
        } } }
#[derive(Deserialize)] struct WirePhalaProof { passed_at: u64, keyset_digest: String, not_after: u64, tls_key_sha256: String, app_id: String, compose_sha256: String,
    repo_url: String, repo_commit: String, #[serde(default)] tls_protocol: Option<String>, #[serde(default)] tls_cipher_suite: Option<String>, #[serde(default)] tls_key_exchange: Option<String>, }
impl From<WirePhalaProof> for PhalaProof {
    fn from(w: WirePhalaProof) -> Self { let hybrid_pqc = hybrid_pqc(w.tls_key_exchange.as_deref()); Self { passed_at: w.passed_at, keyset_digest: w.keyset_digest,
            not_after: w.not_after, tls_key_sha256: w.tls_key_sha256, app_id: w.app_id, compose_sha256: w.compose_sha256, repo_url: w.repo_url, repo_commit: w.repo_commit,
            tls_protocol: w.tls_protocol, tls_cipher_suite: w.tls_cipher_suite, tls_key_exchange: w.tls_key_exchange, hybrid_pqc, } } }
fn parse_stopped_failure(service: DoorRoute, val: &Value, use_tor: bool) -> DoorFailure { let stop = val.get("stop").and_then(Value::as_str).unwrap_or("failed");
    let code_num = val.get("code").and_then(Value::as_u64); let text = val.get("text").and_then(Value::as_str).unwrap_or_default();
    let detail = code_num.map_or_else(|| format!("{stop}: {text}"), |c| format!("{stop} {c}: {text}")); let (n, phala) = (service.provider_name(), service == DoorRoute::Phala);
    let [unauthorized, upstream, unreachable, failed] = if phala { ["phala_unauthorized", "phala_upstream_error", "phala_unreachable", "phala_failed"] }
        else { ["near_unauthorized", "near_upstream_error", "near_unreachable", "near_failed"] };
    let tor_off = if phala { "turn off Tor for cloud providers" } else { "turn off Tor for NEAR AI" }; let key_words = format!("{n} didn't accept your key. Replace it in Private Cloud.");
    let (status, code, msg) = match (stop, code_num) { ("receipt", _) if phala => (StatusCode::BAD_GATEWAY, "phala_receipt_failed", PHALA_RECEIPT_WORDS.to_string()),
        ("status", Some(401)) => (StatusCode::UNAUTHORIZED, unauthorized, key_words),
        ("status", Some(402)) => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds", format!("Your {n} account has no credit for this. Add credit with {n}, then try again.")),
        ("status", Some(404)) => (StatusCode::NOT_FOUND, "model_not_found", format!("{n} doesn't serve this model now. Pick another model.")),
        ("status", Some(412)) if phala => (
            StatusCode::PRECONDITION_FAILED,
            "phala_pinned_instance_invalid",
            "Phala's pinned verified instance failed or expired attestation (412). \
             Start a fresh verified session or pick another model."
                .to_string(),
        ),
        ("status", Some(503)) if phala => (
            StatusCode::SERVICE_UNAVAILABLE,
            "phala_no_verified_host",
            "Phala has no verified, no-retention host for this model right now (503). \
             Pick another model or try again."
                .to_string(),
        ),
        ("status", Some(429)) => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", format!("{n} is limiting your account. Wait, then send again.")),
        ("status", Some(403)) if use_tor => (StatusCode::BAD_GATEWAY, upstream, format!("{n} or its firewall turned this Tor exit away. Try again for a fresh Tor exit, check your key in Private Cloud, or {tor_off}.")),
        ("status", Some(403)) => (StatusCode::BAD_GATEWAY, upstream, key_words),
        ("status", _) => (StatusCode::BAD_GATEWAY, upstream, format!("{n} couldn't answer right now. Try again in a moment.")),
        ("refused", _) => (StatusCode::BAD_GATEWAY, "attestation_failed", format!("{n}'s servers don't match what this version of Cloak accepts. Update Cloak.")),
        ("pin", _) => (StatusCode::BAD_GATEWAY, "attestation_failed", format!("{n} answered from a server other than the one checked. Try again.")),
        ("fetch", _) if use_tor => (StatusCode::SERVICE_UNAVAILABLE, unreachable, format!("Tor couldn't reach {n} or Intel's attestation servers (slow or blocked Tor exit). Try again for a fresh Tor circuit, or {tor_off} in Private Cloud.")),
        ("fetch", _) => (StatusCode::SERVICE_UNAVAILABLE, unreachable, format!("Cloak couldn't reach {n} or Intel's attestation servers. Check your internet connection, then try again.")),
        ("connect", _) if use_tor => (StatusCode::SERVICE_UNAVAILABLE, unreachable, format!("The Tor circuit to {n} failed. Try again for a fresh Tor exit.")),
        ("connect", _) => (StatusCode::SERVICE_UNAVAILABLE, unreachable, format!("Cloak couldn't connect to {n}. Check your internet connection, then try again.")),
        ("request", _) => (StatusCode::BAD_REQUEST, "invalid_request_error", format!("This request can't go to {n} as it is. Pick another model, then try again.")),
        ("line", _) => (StatusCode::BAD_REQUEST, "invalid_request_error", format!("Cloak's request to {n} wasn't formed right. Update Cloak, then try again.")),
        ("send", _) if use_tor => (StatusCode::BAD_GATEWAY, failed, format!("The Tor circuit dropped before {n}'s answer finished. Try again for a fresh Tor exit.")),
        ("send", _) => (StatusCode::BAD_GATEWAY, failed, format!("The connection dropped before {n}'s answer came. Try again.")),
        ("reply", _) => (StatusCode::BAD_GATEWAY, failed, format!("{n}'s answer didn't open, so it isn't shown. Try again.")),
        _ => (StatusCode::BAD_GATEWAY, failed, format!("{n} couldn't answer right now. Try again in a moment.")), }; DoorFailure::new(status, code, msg).with_detail(detail) }
fn models_answer(service: DoorRoute, val: &Value, use_tor: bool) -> Result<Vec<u8>, DoorFailure> { let bad = |d: &str| helper_unreadable(service, d);
    match val.get("answer").and_then(Value::as_str) {
        Some("models") => serde_json::to_vec(val.get("models").ok_or_else(|| bad("the models answer has no models"))?).map_err(|_| bad("the models answer did not serialize")),
        Some("stopped") => Err(parse_stopped_failure(service, val, use_tor)), _ => Err(bad("cloak-near answered a models request unexpectedly")), } }
fn proof_answer<W: DeserializeOwned, P: From<W>>(service: DoorRoute, val: &Value, use_tor: bool) -> Result<P, DoorFailure> { let bad = |d: &str| helper_unreadable(service, d);
    match val.get("answer").and_then(Value::as_str) { Some("passed") => {
            let p = val.get("proof").cloned().ok_or_else(|| bad("the check answer has no proof"))?;
            Ok(P::from(serde_json::from_value::<W>(p).map_err(|_| bad("the check answer's proof did not read"))?)) }
        Some("stopped") => Err(parse_stopped_failure(service, val, use_tor)), _ => Err(bad("cloak-near answered a check unexpectedly")), } }
pub fn parse_near_models_answer(val: &Value, use_tor: bool) -> Result<Vec<u8>, DoorFailure> { models_answer(DoorRoute::Near, val, use_tor) }
pub fn parse_near_check_answer(val: &Value, use_tor: bool) -> Result<NearAttestationProof, DoorFailure> { proof_answer::<WireProofLine, _>(DoorRoute::Near, val, use_tor) }
#[derive(Deserialize)] struct WireReplied { proof: WireProofLine, reply: Value, signature: NearResponseSignature }
#[derive(Deserialize)] struct WireStreamReplied { proof: WireProofLine, chunk_count: u64, signature: NearResponseSignature }
fn parse_near_stopped(val: &Value, use_tor: bool) -> NearAskStop {
    let bad = |d: &str| near_stop(helper_unreadable(DoorRoute::Near, d), true);
    let Some(sent) = val.get("sent").and_then(Value::as_bool) else { return bad("the helper's stop has no sent flag"); };
    let text = val.get("text").and_then(Value::as_str).unwrap_or_default();
    let signature_block = if text.starts_with(SIGNATURE_INVALID_STOP) {
        Some(NearSignatureBlock::Invalid)
    } else if text.starts_with(SIGNATURE_REQUIRED_STOP) {
        Some(NearSignatureBlock::RequiredButUnavailable)
    } else {
        None
    };
    NearAskStop { failure: parse_stopped_failure(DoorRoute::Near, val, use_tor), sent, signature_block }
}
fn parse_near_stream_replied(val: &Value) -> Result<NearStreamFinal, NearAskStop> {
    let r: WireStreamReplied = serde_json::from_value(val.clone())
        .map_err(|_| near_stop(helper_unreadable(DoorRoute::Near, "the helper's stream completion did not read"), true))?;
    Ok(NearStreamFinal { proof: r.proof.into(), signature: r.signature, chunk_count: r.chunk_count })
}
pub fn parse_near_ask_answer(val: &Value, use_tor: bool) -> Result<NearCompletionResult, NearAskStop> { let bad = |d: &str| near_stop(helper_unreadable(DoorRoute::Near, d), true);
    match val.get("answer").and_then(Value::as_str) { Some("replied") => {
            let r: WireReplied = serde_json::from_value(val.clone()).map_err(|_| bad("the helper's reply did not read"))?;
            let reply_bytes = serde_json::to_vec(&r.reply).map_err(|_| bad("the helper's reply did not serialize"))?;
            Ok(NearCompletionResult { proof: r.proof.into(), reply_bytes, signature: r.signature }) } Some("stopped") => {
            Err(parse_near_stopped(val, use_tor)) }
        _ => Err(bad("cloak-near answered an ask unexpectedly")), } }
pub fn parse_phala_models_answer(val: &Value, use_tor: bool) -> Result<Vec<u8>, DoorFailure> { models_answer(DoorRoute::Phala, val, use_tor) }
pub fn parse_phala_check_answer(val: &Value, use_tor: bool) -> Result<PhalaProof, DoorFailure> { proof_answer::<WirePhalaProof, _>(DoorRoute::Phala, val, use_tor) }
#[derive(Deserialize)] struct WirePhalaReplied { proof: WirePhalaProof, reply: Value }
/// A `replied` answer without a readable signed receipt is refused: the reply is never shown.
pub fn parse_phala_ask_answer(val: &Value, use_tor: bool) -> Result<PhalaCompletionResult, PhalaAskStop> {
    let bad = |d: &str| PhalaAskStop { failure: helper_unreadable(DoorRoute::Phala, d), sent: true }; match val.get("answer").and_then(Value::as_str) { Some("replied") => {
            let receipt = val.get("receipt").cloned().and_then(|c| serde_json::from_value::<PhalaReceipt>(c).ok()).ok_or_else(|| PhalaAskStop { sent: true,
                failure: DoorFailure::new(StatusCode::BAD_GATEWAY, "phala_receipt_failed", PHALA_RECEIPT_WORDS).with_detail("the helper's reply has no readable receipt") })?;
            let r: WirePhalaReplied = serde_json::from_value(val.clone()).map_err(|_| bad("the helper's reply did not read"))?;
            let reply_bytes = serde_json::to_vec(&r.reply).map_err(|_| bad("the helper's reply did not serialize"))?;
            Ok(PhalaCompletionResult { proof: r.proof.into(), reply_bytes, receipt }) } Some("stopped") => {
            let Some(sent) = val.get("sent").and_then(Value::as_bool) else { return Err(bad("the helper's stop has no sent flag")); };
            Err(PhalaAskStop { failure: parse_stopped_failure(DoorRoute::Phala, val, use_tor), sent }) }
        _ => Err(bad("cloak-near answered an ask unexpectedly")), } }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct VeniceModelsResult { pub models_json: Vec<u8>, pub model_ids: Vec<String>, pub via_tor: bool, pub latency_ms: u64 }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct VeniceModelRateLimit { pub model: String,
    pub requests_per_minute: Option<u64>, pub requests_per_day: Option<u64>, pub tokens_per_minute: Option<u64>, pub tokens_per_day: Option<u64>, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct VeniceKeyCreditBalance { pub usd: Option<f64>, pub diem: Option<f64>,
    pub bundled_credits: Option<f64>, pub can_spend: bool, pub next_epoch_begins: Option<String>, pub key_expiration: Option<String>, pub rate_limits: Vec<VeniceModelRateLimit>,
    pub checked_at: String, pub via_tor: bool, }
#[derive(Debug, Clone, Copy)]
pub struct VeniceDispatchCheck<'a> {
    pub api_key: Option<&'a str>,
    pub model_id: &'a str,
    pub all_tiers: bool,
    pub expected_tier: Option<&'a str>,
    pub spend_policy: Option<&'a SpendPolicy>,
    pub body_bytes: usize,
    pub max_output_tokens: u64,
}
#[derive(Clone)] pub struct VeniceClient { sender: Arc<SenderSidecarClient>, identity: String, via_tor: bool }
impl VeniceClient {
    pub fn new(sender: Arc<SenderSidecarClient>, identity: impl Into<String>, via_tor: bool) -> Self { Self { sender, identity: identity.into(), via_tor } }
    async fn ask(&self, method: &'static str, path: &str, key: Option<&str>, body: Option<&[u8]>) -> Result<VeniceAnswer, DoorFailure> { let mut hdrs = BTreeMap::new();
        if let Some(k) = key.map(str::trim) { if k.is_empty() { return Err(DoorFailure::new(StatusCode::UNAUTHORIZED, "venice_api_key_missing", VENICE_KEY_WORDS)); }
            hdrs.insert("authorization", format!("Bearer {k}")); }
        if body.is_some() { hdrs.insert("content-type", "application/json".into()); }
        let ans = self.sender.venice_stream(&self.identity, method, &format!("{VENICE_API}{path}"), hdrs, body).await.map_err(|s| venice_send_failure(s, self.via_tor))?;
        if !(200..300).contains(&ans.status) { return Err(map_venice_http_error(ans.status)); } Ok(ans) }
    async fn whole(&self, ans: VeniceAnswer) -> Result<Vec<u8>, DoorFailure> { ans.whole().await.map_err(|s| venice_send_failure(s, self.via_tor)) }
    pub async fn fetch_models(&self, api_key: &str) -> Result<VeniceModelsResult, DoorFailure> { let t0 = Instant::now();
        let ans = self.ask("GET", "models", Some(api_key), None).await?; let latency_ms = t0.elapsed().as_millis().max(1) as u64; let bytes = self.whole(ans).await?;
        let root: Value = serde_json::from_slice(&bytes).map_err(|_| DoorFailure::invalid_upstream())?; let model_ids = root.get("data").and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|i| i.get("id").and_then(Value::as_str).map(str::to_string)).collect()).unwrap_or_default();
        Ok(VeniceModelsResult { models_json: bytes, model_ids, via_tor: self.via_tor, latency_ms }) }
    pub async fn fetch_api_key_balance(&self, api_key: &str) -> Result<VeniceKeyCreditBalance, DoorFailure> { let a = self.fetch_account_status(api_key).await?;
        Ok(VeniceKeyCreditBalance { usd: a.usd_balance, diem: a.diem_balance, bundled_credits: a.bundled_credits,
            can_spend: a.access_permitted, next_epoch_begins: a.next_epoch_begins, key_expiration: a.key_expiration,
            rate_limits: a.rate_limits.into_iter().map(|r| VeniceModelRateLimit { model: r.api_model_id, requests_per_minute: r.rpm, requests_per_day: r.rpd,
                tokens_per_minute: r.tpm, tokens_per_day: r.tpd, }).collect(), checked_at: a.fetched_at.unwrap_or_else(chrono::Utc::now).to_rfc3339(), via_tor: a.via_tor, }) }
    pub async fn fetch_account_status(&self, api_key: &str) -> Result<VeniceAccountStatus, DoorFailure> {
        let bytes = self.whole(self.ask("GET", "api_keys/rate_limits", Some(api_key), None).await?).await?;
        VeniceAccountStatus::parse_rate_limits_body(&bytes, self.via_tor).ok_or_else(DoorFailure::invalid_upstream) }
    pub async fn fetch_text_models_for(&self, api_key: Option<&str>) -> Result<Vec<u8>, DoorFailure> {
        self.whole(self.ask("GET", "models?type=text", api_key, None).await?).await
    }
    pub async fn fetch_text_models(&self) -> Result<Vec<u8>, DoorFailure> {
        self.fetch_text_models_for(None).await
    }
    /// Refreshes Venice's live text model catalog and validates exact model availability,
    /// privacy tier (`Private` contractual ZDR vs `Anonymized`), finite USD pricing, and spend
    /// policy per-call cap before any paid chat dispatch or wallet signature.
    pub async fn verify_chat_before_dispatch(
        &self, api_key: Option<&str>, model_id: &str, settings: &CloudRouteSettings, body_bytes: usize,
    ) -> Result<VeniceCatalogModel, DoorFailure> {
        self.verify_model_before_dispatch(VeniceDispatchCheck {
            api_key, model_id, all_tiers: settings.venice_all_tiers, expected_tier: None,
            spend_policy: Some(&settings.spend_policy), body_bytes, max_output_tokens: 4_096,
        }).await
    }
    pub async fn verify_model_before_dispatch(&self, check: VeniceDispatchCheck<'_>) -> Result<VeniceCatalogModel, DoorFailure> {
        let raw = self.fetch_text_models_for(check.api_key).await?;
        let models = parse_venice_text_catalog(&raw)?;
        let spec = validate_venice_model_admission(&models, check.model_id, check.all_tiers, check.expected_tier, None, None)?;
        if let Some(policy) = check.spend_policy.filter(|p| p.enabled) {
            let est_in = (check.body_bytes as u64).div_ceil(3).max(1) as f64;
            let est_out = check.max_output_tokens.max(64) as f64;
            let est_micro = (est_in * spec.input_usd_per_mtok + est_out * spec.output_usd_per_mtok).ceil() as u64;
            if est_micro > policy.per_call_limit_micro_usd {
                return Err(DoorFailure::new(
                    StatusCode::PAYMENT_REQUIRED, "budget_limit_exceeded",
                    format!(
                        "Venice live price for '{}' (${:.4}/M in, ${:.4}/M out) exceeds per-call spend cap. Review cap before sending.",
                        spec.id, spec.input_usd_per_mtok, spec.output_usd_per_mtok
                    ),
                ));
            }
        }
        Ok(spec.clone())
    }
    pub async fn chat_completions(&self, api_key: &str, openai_body: &[u8]) -> Result<Vec<u8>, DoorFailure> {
        self.whole(self.ask("POST", "chat/completions", Some(api_key), Some(openai_body)).await?).await }
    pub async fn stream_chat_completions(&self, api_key: &str, model: &str, openai_body: &[u8], on_text: impl FnMut(&str)) -> Result<StreamedReply, DoorFailure> {
        let ans = self.ask("POST", "chat/completions", Some(api_key), Some(openai_body)).await?; read_chat_stream(ans, Some(model), on_text).await.map_err(|err| match err {
            ChatStreamError::OtherModel => venice_other_model(), e => DoorFailure::new(StatusCode::BAD_GATEWAY, "venice_stream_failed", VeniceStopKind::Failed.words(self.via_tor))
                .with_detail(format!("the reply did not finish: {e}")), }) }
    pub fn chat_url(&self) -> String { format!("{VENICE_API}chat/completions") }
    pub async fn stream_wallet_chat_completions(&self, sign_in: &str, model: &str, openai_body: &[u8], on_text: impl FnMut(&str)) -> Result<StreamedReply, VeniceStop> {
        let ans = self.ask_with_wallet(sign_in, openai_body).await?; if ans.status != 200 { let st = ans.status; return Err(VeniceStop::answered(st, &ans.whole().await?, true)); }
        read_chat_stream(ans, Some(model), on_text).await.map_err(|err| match err {
            ChatStreamError::OtherModel => VeniceStop::new(VeniceStopKind::OtherModel, true, "a chunk named another model"),
            ChatStreamError::Unreadable => VeniceStop::new(VeniceStopKind::Failed, true, "a chunk did not read"),
            ChatStreamError::Failed(_) => VeniceStop::new(VeniceStopKind::Failed, true, "error in the stream"),
            ChatStreamError::Unfinished => VeniceStop::new(VeniceStopKind::Failed, true, "the answer ended before [DONE]"),
            ChatStreamError::ContentFiltered | ChatStreamError::EmptyReply | ChatStreamError::ThinkingLimit => VeniceStop::new(VeniceStopKind::Failed, true, err.to_string()), }) }
    pub async fn wallet_chat_completions(&self, sign_in: &str, openai_body: &[u8]) -> Result<Vec<u8>, VeniceStop> { let ans = self.ask_with_wallet(sign_in, openai_body).await?;
        let st = ans.status; let body = ans.whole().await?; if st != 200 { return Err(VeniceStop::answered(st, &body, true)); } Ok(body) }
    async fn ask_with_wallet(&self, sign_in: &str, openai_body: &[u8]) -> Result<VeniceAnswer, VeniceStop> {
        let hdrs = BTreeMap::from([("sign-in-with-x", sign_in.into()), ("content-type", "application/json".into())]);
        self.sender.venice_stream(&self.identity, "POST", &self.chat_url(), hdrs, Some(openai_body)).await
    }
    pub(crate) async fn open_chat_answer(
        &self, api_key: Option<&str>, sign_in: Option<&str>, openai_body: &[u8], stream: bool,
    ) -> Result<VeniceAnswer, DoorFailure> {
        let mut hdrs = BTreeMap::from([("content-type", "application/json".into())]);
        if stream { hdrs.insert("accept", "text/event-stream, application/json".into()); }
        let is_key = if let Some(key) = api_key {
            let trimmed = key.trim();
            if trimmed.is_empty() { return Err(DoorFailure::new(StatusCode::UNAUTHORIZED, "venice_api_key_missing", VENICE_KEY_WORDS)); }
            hdrs.insert("authorization", format!("Bearer {trimmed}"));
            true
        } else {
            hdrs.insert("sign-in-with-x", sign_in.unwrap_or_default().into());
            false
        };
        let map_err = |s| if is_key { venice_send_failure(s, self.via_tor) } else { venice_wallet_failure(s, self.via_tor) };
        let a = self.sender.venice_stream(&self.identity, "POST", &self.chat_url(), hdrs, Some(openai_body))
            .await.map_err(map_err)?;
        if is_key {
            return if (200..300).contains(&a.status) { Ok(a) } else { Err(map_venice_http_error(a.status)) };
        }
        if a.status == 200 { return Ok(a); }
        let st = a.status;
        let body = a.whole().await.map_err(|s| venice_wallet_failure(s, self.via_tor))?;
        Err(venice_wallet_failure(VeniceStop::answered(st, &body, true), self.via_tor))
    }
}
fn is_json_answer(ans: &VeniceAnswer) -> bool {
    ans.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .is_some_and(|(_, v)| v.to_ascii_lowercase().starts_with("application/json"))
}

fn spawn_sender_sse_stream<S: FnOnce(bool) + Send + 'static>(
    mut ans: VeniceAnswer, host: &'static str, model: Option<String>,
    redaction_map: Option<cloak_core::RedactionMap>, via_tor: bool, fail_code: &'static str, on_settled: S,
) -> tokio::sync::mpsc::Receiver<crate::provider_stream::StreamEvent> {
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    tokio::spawn(async move {
        let (mut tr, mut settled) = (crate::provider_stream::IncrementalSseTranslator::new(host, model, redaction_map), false);
        loop {
            match ans.piece().await {
                Ok(Some(bytes)) => {
                    for ev in tr.push_bytes(&bytes) {
                        if matches!(ev, crate::provider_stream::StreamEvent::Completed { .. }) { settled = true; }
                        if tx.send(ev).await.is_err() { on_settled(settled); return; }
                    }
                    if tr.is_finished() { on_settled(settled); return; }
                }
                Ok(None) => {
                    for ev in tr.finish_eof() {
                        if matches!(ev, crate::provider_stream::StreamEvent::Completed { .. }) { settled = true; }
                        let _ = tx.send(ev).await;
                    }
                    on_settled(settled);
                    return;
                }
                Err(stop) => {
                    let _ = tx.send(crate::provider_stream::StreamEvent::Failed {
                        code: fail_code.into(), message: stop.kind.words(via_tor).into(),
                    }).await;
                    on_settled(false);
                    return;
                }
            }
        }
    });
    rx
}
#[derive(Debug, Clone)] pub struct SurplusCompletionResult { pub body: Vec<u8>, pub receipt: SurplusTurnReceipt, pub payment_scheme: Option<SurplusPaymentScheme>, }
pub struct SurplusStreamHandle { pub receipt: SurplusTurnReceipt, pub rx: tokio::sync::mpsc::Receiver<crate::provider_stream::StreamEvent>, pub payment_scheme: Option<SurplusPaymentScheme>, }
#[derive(Clone)]
pub struct SurplusClient {
    sender: Arc<SenderSidecarClient>,
    identity: String,
    via_tor: bool,
    boundless: bool,
    connected: Option<(String, SurplusSigner)>,
}
impl SurplusClient {
    pub fn new(sender: Arc<SenderSidecarClient>, identity: impl Into<String>, via_tor: bool) -> Self { Self { sender,
        identity: identity.into(), via_tor, boundless: false, connected: None } }

    /// Keep only the selected address while queued. Resolve its signer after the quote and allowance reads.
    pub fn with_connected_wallet(
        mut self,
        address: String,
        signer: impl Fn() -> Option<(String, WalletSigningKey)> + Send + Sync + 'static,
    ) -> Self {
        self.connected = Some((address, Arc::new(signer)));
        self
    }
    pub fn for_route(mut self, route: DoorRoute) -> Self { self.boundless = route == DoorRoute::BoundlessX402; self }
    pub fn wallet_required(route: DoorRoute) -> DoorFailure {
        if route == DoorRoute::BoundlessX402 { return DoorFailure::boundless_unavailable(); }
        DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "surplus_wallet_required", SURPLUS_WALLET_WORDS)
    }
    pub fn payment_uncertain(route: DoorRoute) -> DoorFailure { let n = route.provider_name();
        DoorFailure::new(StatusCode::CONFLICT, "surplus_payment_uncertain",
        format!("An earlier {n} x402 payment has an uncertain status. Check your {n} Base USDC balance \
            in Private Cloud and clear the alert before sending again.")) }
    fn map_send_err(&self, s: VeniceStop) -> DoorFailure {
        if self.boundless {
            return DoorFailure::new(StatusCode::BAD_GATEWAY, "boundless_x402_unavailable",
                "Cloak couldn’t reach Boundless. No payment was signed.").with_detail(s.detail);
        }
        let code = if s.kind == VeniceStopKind::Unreachable { "surplus_unreachable" } else { "surplus_failed" };
        DoorFailure::new(StatusCode::BAD_GATEWAY, code, s.kind.words(self.via_tor)).with_detail(s.detail) }
    fn payment_interrupted(&self, stop: VeniceStop) -> DoorFailure {
        DoorFailure::new(StatusCode::BAD_GATEWAY, "surplus_upstream_uncertain",
            "The connection to Surplus closed after signing. Check the payment before sending again.").with_detail(stop.detail)
    }
    pub async fn fetch_catalog(&self, api_key: Option<&str>) -> Result<(Vec<u8>, Vec<SurplusCatalogModel>),
        DoorFailure> { if self.boundless { return Ok((self.fetch_boundless_models().await?, vec![])); }
        let url = format!("{SURPLUS_API_ORIGIN}/v1/models");
        is_allowed_surplus_url(&url).map_err(|e| DoorFailure::new(StatusCode::FORBIDDEN, "surplus_url_blocked", e.to_string()))?;
        let mut hdrs = BTreeMap::from([("accept".into(), "application/json".into())]); if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
            hdrs.insert("authorization".into(), format!("Bearer {k}")); }
        let (st, _, body) = self.sender.surplus_whole(&self.identity, "GET", &url, hdrs.clone(), None).await.map_err(|s| self.map_send_err(s))?; if !(200..300).contains(&st) {
            return Err(DoorFailure::new(StatusCode::BAD_GATEWAY, "surplus_models_failed", format!("Surplus returned HTTP {st} while listing models."))); }
        let mkt = self.sender.surplus_whole(&self.identity, "GET", &format!("{SURPLUS_API_ORIGIN}/api/markets"), hdrs, None)
            .await.ok().filter(|(s, _, _)| (200..300).contains(s)).and_then(|(_, _, b)| serde_json::from_slice::<Value>(&b).ok());
        Ok((body.clone(), parse_surplus_catalog(&body, mkt.as_ref()))) }
    async fn fetch_boundless_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let url = format!("{BOUNDLESS_X402_API_ORIGIN}/x402/v1/models");
        is_allowed_boundless_x402_url(&url)
            .map_err(|e| DoorFailure::new(StatusCode::FORBIDDEN, "boundless_x402_url_blocked", e.to_string()))?;
        let answer = self.sender.provider_stream("boundless_x402", &self.identity, "GET", &url, build_boundless_x402_headers(None), None)
            .await.map_err(|s| self.map_send_err(s))?;
        if !(200..300).contains(&answer.status) {
            let mut err = DoorFailure::new(StatusCode::BAD_GATEWAY, "boundless_x402_unavailable",
                format!("Boundless returned HTTP {} while listing models.", answer.status));
            if let Some((_, wait)) = answer.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("retry-after")) {
                err = err.with_retry_after(wait);
            }
            return Err(err);
        }
        answer.whole().await.map_err(|s| self.map_send_err(s))
    }
    pub async fn fetch_providers(&self) -> Result<SurplusProviderCatalog, DoorFailure> {
        if self.boundless { return Err(DoorFailure::boundless_unavailable()); }
        let hdrs = BTreeMap::from([("accept".into(), "application/json".into())]);
        let (st, _, body) = self.sender.surplus_whole(&self.identity, "GET", &format!("{SURPLUS_API_ORIGIN}/api/providers"), hdrs, None).await.map_err(|s| self.map_send_err(s))?;
        if !(200..300).contains(&st) {
            return Err(DoorFailure::new(StatusCode::BAD_GATEWAY, "surplus_providers_failed", format!("Surplus returned HTTP {st} while listing providers."))); }
        parse_surplus_providers(&body) }
    #[allow(clippy::too_many_arguments)] async fn send_inference_stream<F: FnMut(SurplusPaymentGuard) -> Result<(), String>>(
        &self, openai_body: &[u8], stream: bool, require_zdr: bool, privacy_level: SurplusPrivacyLevel, route_objective: SurplusRouteObjective,
        min_discount_pct: Option<u8>, provider_pin: Option<&str>, api_key: Option<&str>, wallet: Option<(&str, &WalletSigningKey)>, max_turn_micro_usd: u64,
        prefer_permit2_upto: bool, spend_policy: Option<&SpendPolicy>, mut on_signing: F,
    ) -> Result<(VeniceAnswer, Option<SurplusPaymentScheme>), DoorFailure> {
        // This client's signing and recovery both belong exclusively to Surplus.
        if self.boundless { return Err(DoorFailure::boundless_unavailable()); }
        let path = surplus_chat_completions_path(require_zdr, min_discount_pct)
            .map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, "surplus_invalid_route", e.to_string()))?;
        let url = format!("{SURPLUS_API_ORIGIN}{path}");
        is_allowed_surplus_url(&url).map_err(|e| DoorFailure::new(StatusCode::FORBIDDEN, "surplus_url_blocked", e.to_string()))?;
        let needs_protected_preflight = require_zdr || privacy_level != SurplusPrivacyLevel::Default;
        if needs_protected_preflight {
            let parsed_req: Value = serde_json::from_slice(openai_body)
                .map_err(|_| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Body must be JSON."))?;
            if parsed_req.get("store").is_some_and(|v| v == true) {
                return Err(DoorFailure::bad_request(
                    "surplus_zdr_incompatible_store",
                    "Surplus Zero Retention cannot be used with store: true.",
                ));
            }
            let model_str = parsed_req
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| DoorFailure::bad_request("chat_model_required", "Choose a Surplus model first."))?;
            let providers = self.fetch_providers().await.map_err(|_| {
                DoorFailure::unavailable(
                    "surplus_zdr_unavailable",
                    concat!(
                        "Could not verify fresh Surplus Zero Retention availability for this model. ",
                        "Blocked before sending without downgrading to standard routing."
                    ),
                )
            })?;
            let pin_vec = provider_pin
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| vec![s.to_string()]);
            let policy = SurplusChatPolicy {
                model: model_str.to_string(),
                privacy_level,
                require_zdr,
                trusted_only: true,
                route_objective,
                min_discount_pct,
                provider_pin: pin_vec,
            };
            let now_unix = chrono::Utc::now().timestamp().max(0) as u64;
            policy
                .validate_fresh(
                    SecurityProfile::PrivateCloud,
                    Some(&providers),
                    now_unix,
                    SURPLUS_CATALOG_MAX_AGE_SECS,
                )
                .map_err(|_| {
                    DoorFailure::unavailable(
                        "surplus_zdr_unavailable",
                        format!(
                            "Surplus does not confirm model-specific Zero Retention for '{model_str}' right now. \
                             Blocked before sending without falling back to standard routing."
                        ),
                    )
                })?;
        }
        let enriched = inject_surplus_body_policy(openai_body, privacy_level, provider_pin, Some(stream))?;
        let mut init_hdrs = build_surplus_chat_headers(require_zdr, route_objective, min_discount_pct, api_key, None);
        if stream { init_hdrs.insert("accept".into(), "text/event-stream, application/json".into()); }
        crate::server::check_queued_app_request()?;
        let init_ans = self.sender.surplus_stream(&self.identity, "POST", &url, init_hdrs, Some(&enriched)).await.map_err(|s| self.map_send_err(s))?;
        if (200..300).contains(&init_ans.status) { return Ok((init_ans, None)); }
        let (status, resp_hdrs) = (init_ans.status, init_ans.headers.clone());
        let body = init_ans.whole().await.map_err(|s| self.map_send_err(s))?;
        if status == 429 {
            let mut err = DoorFailure::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Surplus is busy.");
            if let Some((_, wait)) = resp_hdrs.iter().find(|(key, _)| key.eq_ignore_ascii_case("retry-after")) {
                err = err.with_retry_after(wait);
            }
            return Err(err);
        }
        if status != 402 { let code = if status == 401 || status == 403 { "surplus_unauthorized" } else { "surplus_failed" };
            return Err(DoorFailure::new(StatusCode::BAD_GATEWAY, code, format!("{} returned HTTP {status}.",
                DoorRoute::Surplus.provider_name()))); }
        if api_key.is_some() {
            return Err(DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "surplus_account_payment_required",
                "Check your Surplus account balance. No wallet payment was signed."));
        }
        let addr = self.connected.as_ref().map(|(address, _)| address.as_str())
            .or_else(|| wallet.map(|(address, _)| address))
            .ok_or_else(|| Self::wallet_required(DoorRoute::Surplus))?;
        crate::server::check_queued_app_request()?;
        let p2 = self.sender.surplus_permit2_status(addr).await.ok();
        let prefer_upto = prefer_permit2_upto && p2.as_ref().is_some_and(|s| s.upto_ready && s.allowance_micro_usd > 0);
        let mut terms = SurplusX402Terms::parse_challenge(&resp_hdrs, &body, prefer_upto)
            .map_err(|e| DoorFailure::new(StatusCode::BAD_GATEWAY, "surplus_invalid_402", e.to_string()))?;
        if terms.scheme == SurplusPaymentScheme::Upto && p2.as_ref().is_none_or(|s| s.allowance_micro_usd < terms.amount_micro_usd) {
            match SurplusX402Terms::parse_challenge(&resp_hdrs, &body, false) {
                Ok(exact) if exact.scheme == SurplusPaymentScheme::Exact => terms = exact,
                _ => return Err(DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "permit2_allowance_required",
                    "Approve Surplus Permit2 allowance in Private Cloud → Surplus or use an exact USDC route.")),
            }
        }
        terms.enforce_budget(max_turn_micro_usd, spend_policy)
            .map_err(|e| DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "surplus_cap_exceeded", e.to_string()))?;
        crate::server::check_queued_app_request()?;
        let current;
        let key = if let Some((_, resolve)) = &self.connected {
            let Some((_, signer)) = resolve().filter(|(a, _)| a.eq_ignore_ascii_case(addr)) else {
                return Err(DoorFailure::invalid("Surplus wallet changed. Review the request again."));
            };
            current = signer;
            &current
        } else {
            wallet.ok_or_else(|| Self::wallet_required(DoorRoute::Surplus))?.1
        };
        let now = chrono::Utc::now().timestamp().max(0) as u64;
        let mut nonce = [0u8; 32]; OsRng.fill_bytes(&mut nonce);
        let (pay_hdr, scheme, signed_nonce) = match terms.scheme {
            SurplusPaymentScheme::Exact => {
                let nonce_hex = format!("0x{}", hex::encode(nonce)); let t = SurplusEip3009Transfer {
                    from: addr.into(), to: terms.pay_to.clone(), value_micro_usd: terms.amount_micro_usd,
                    valid_after: now.saturating_sub(60), valid_before: now.saturating_add(terms.max_timeout_seconds), nonce_hex: nonce_hex.clone(), };
                let sig = sign_eip3009_exact(key, &t, &terms.token_name, &terms.token_version)
                    .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_sign_failed", e.to_string()))?;
                let h = encode_exact_payment_signature_header(&t, &sig, &terms)
                    .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_encode_failed", e.to_string()))?; (h, "exact", nonce_hex) }
            SurplusPaymentScheme::Upto => { let nonce_dec = decimal_uint256_from_bytes(&nonce); let t = SurplusPermit2Transfer {
                    from: addr.into(), token: SURPLUS_BASE_USDC.into(), amount_micro_usd: terms.amount_micro_usd,
                    spender: SURPLUS_UPTO_PERMIT2_PROXY.into(), nonce_decimal: nonce_dec.clone(), deadline: now.saturating_add(terms.max_timeout_seconds), to: terms.pay_to.clone(),
                    facilitator: terms.facilitator_address.clone().unwrap_or_default(), valid_after: now.saturating_sub(60), };
                let sig = sign_permit2_upto(key, &t)
                    .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_sign_failed", e.to_string()))?;
                let h = encode_permit2_payment_signature_header(&t, &sig, &terms)
                    .map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_encode_failed", e.to_string()))?; (h, "upto", nonce_dec) } };
        let guard_entry = SurplusPaymentGuard::new(Some(addr.into()), terms.amount_micro_usd, p2.as_ref().map(|s| s.usdc_balance_micro_usd), now, Some(terms.max_timeout_seconds))
            .with_signed_auth(scheme, signed_nonce);
        on_signing(guard_entry).map_err(|r| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_guard_persist_failed", format!("Refused to transmit x402 payment before saving payment guard: {r}")))?;
        let mut paid_hdrs = build_surplus_chat_headers(require_zdr, route_objective, min_discount_pct, api_key, Some(&pay_hdr));
        if stream { paid_hdrs.insert("accept".into(), "text/event-stream, application/json".into()); }
        crate::server::check_queued_app_request()?;
        let paid_ans = self.sender
            .surplus_stream(&self.identity, "POST", &url, paid_hdrs, Some(&enriched))
            .await
            .map_err(|s| self.payment_interrupted(s))?;
        if !(200..300).contains(&paid_ans.status) {
            return Err(DoorFailure::new(StatusCode::BAD_GATEWAY, "surplus_upstream_uncertain",
                format!("Surplus returned HTTP {} after signing. The payment may still settle.", paid_ans.status)));
        }
        Ok((paid_ans, Some(terms.scheme)))
    }
    async fn answer_body(&self, ans: VeniceAnswer, signed: bool) -> Result<Vec<u8>, DoorFailure> {
        ans.whole().await.map_err(|s| if signed { self.payment_interrupted(s) } else { self.map_send_err(s) })
    }
    #[allow(clippy::too_many_arguments)] pub async fn chat_completions<F: FnMut(SurplusPaymentGuard) -> Result<(), String>>(
        &self, openai_body: &[u8], requested_model: Option<&str>, require_zdr: bool, privacy_level: SurplusPrivacyLevel, route_objective: SurplusRouteObjective,
        min_discount_pct: Option<u8>, provider_pin: Option<&str>, api_key: Option<&str>, wallet: Option<(&str, &WalletSigningKey)>, max_turn_micro_usd: u64,
        prefer_permit2_upto: bool, spend_policy: Option<&SpendPolicy>, on_signing: F,) -> Result<SurplusCompletionResult, DoorFailure> {
        let (ans, payment) = self.send_inference_stream(
            openai_body, false, require_zdr, privacy_level, route_objective, min_discount_pct, provider_pin,
            api_key, wallet, max_turn_micro_usd, prefer_permit2_upto, spend_policy, on_signing).await?;
        let mut receipt = SurplusTurnReceipt::from_headers(requested_model, &ans.headers, payment);
        let payment_scheme = receipt.payment_scheme;
        let body = self.answer_body(ans, payment.is_some()).await?;
        merge_json_receipt_fields(&body, &mut receipt);
        Ok(SurplusCompletionResult { body, receipt, payment_scheme })
    }
    #[allow(clippy::too_many_arguments)] pub async fn chat_completions_stream<F, S>(
        &self, openai_body: &[u8], requested_model: Option<&str>, require_zdr: bool, privacy_level: SurplusPrivacyLevel, route_objective: SurplusRouteObjective,
        min_discount_pct: Option<u8>, provider_pin: Option<&str>, api_key: Option<&str>, wallet: Option<(&str, &WalletSigningKey)>, max_turn_micro_usd: u64,
        prefer_permit2_upto: bool, spend_policy: Option<&SpendPolicy>, redaction_map: Option<cloak_core::RedactionMap>, on_signing: F, on_settled: S,
    ) -> Result<SurplusStreamHandle, DoorFailure>
    where F: FnMut(SurplusPaymentGuard) -> Result<(), String>, S: FnOnce(bool) + Send + 'static {
        let (ans, payment) = self.send_inference_stream(
            openai_body, true, require_zdr, privacy_level, route_objective, min_discount_pct, provider_pin,
            api_key, wallet, max_turn_micro_usd, prefer_permit2_upto, spend_policy, on_signing).await?;
        let mut receipt = SurplusTurnReceipt::from_headers(requested_model, &ans.headers, payment);
        let payment_scheme = receipt.payment_scheme;
        if is_json_answer(&ans) {
            let body = self.answer_body(ans, payment.is_some()).await?;
            merge_json_receipt_fields(&body, &mut receipt);
            let rx = crate::provider_stream::completion_stream(
                body, DoorRoute::Surplus.destination_host(), requested_model.map(str::to_string), redaction_map,
            )?;
            on_settled(true);
            return Ok(SurplusStreamHandle { receipt, rx, payment_scheme });
        }
        let rx = spawn_sender_sse_stream(
            ans, DoorRoute::Surplus.destination_host(), requested_model.map(str::to_string),
            redaction_map, self.via_tor, "surplus_stream_failed", on_settled,
        );
        Ok(SurplusStreamHandle { receipt, rx, payment_scheme })
    }
    #[allow(clippy::too_many_arguments)] pub async fn probe_route<F: FnMut(SurplusPaymentGuard) -> Result<(), String>>(
        &self, model: &str, require_zdr: bool, privacy_level: SurplusPrivacyLevel, route_objective: SurplusRouteObjective, min_discount_pct: Option<u8>,
        provider_pin: Option<&str>, api_key: Option<&str>, wallet: Option<(&str, &WalletSigningKey)>, prefer_permit2_upto: bool, spend_policy: Option<&SpendPolicy>, on_signing: F,
    ) -> Result<SurplusRouteProbeResult, DoorFailure> { let t0 = Instant::now(); let probe_body = serde_json::to_vec(&json!({
            "model": model, "max_tokens": SURPLUS_ROUTE_PROBE_MAX_TOKENS, "stream": false, "messages": [{"role": "user", "content": "Reply with the single word OK."}]
        })).map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "probe_encode_failed", e.to_string()))?; let res = self.chat_completions(
            &probe_body, Some(model), require_zdr, privacy_level, route_objective, min_discount_pct,
            provider_pin, api_key, wallet, SURPLUS_ROUTE_PROBE_MAX_MICRO_USD, prefer_permit2_upto, spend_policy, on_signing,).await?;
        let latency_ms = t0.elapsed().as_millis().max(1) as u64; let by = res.receipt.provider.as_deref().unwrap_or("Surplus marketplace");
        let cost = res.receipt.cost_usd.as_deref().map(|c| format!(" ({c})")).unwrap_or_default();
        Ok(SurplusRouteProbeResult { ok: true, model: model.into(), latency_ms, summary: format!("Route verified via {by} in {latency_ms} ms{cost}"), receipt: Some(res.receipt) })
    } }
fn inject_surplus_body_policy(body: &[u8], privacy: SurplusPrivacyLevel, pin: Option<&str>, stream: Option<bool>) -> Result<Vec<u8>, DoorFailure> {
    let mut val: Value = serde_json::from_slice(body).map_err(|_| DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Body must be JSON."))?;
    if let Some(obj) = val.as_object_mut() {
        if let Some(s) = stream {
            obj.insert("stream".into(), Value::Bool(s));
            if s && !obj.contains_key("stream_options") { obj.insert("stream_options".into(), json!({"include_usage": true})); }
        }
        if privacy != SurplusPrivacyLevel::Default && !obj.contains_key("min_privacy") {
            obj.insert("min_privacy".into(), Value::String(privacy.wire_value().into()));
        }
        if let Some(p) = pin.map(str::trim).filter(|p| !p.is_empty()) && !obj.contains_key("provider") { obj.insert("provider".into(), Value::String(p.into())); }
    }
    serde_json::to_vec(&val).map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "surplus_encode_failed", e.to_string()))
}
fn merge_json_receipt_fields(body: &[u8], receipt: &mut SurplusTurnReceipt) { let Ok(val) = serde_json::from_slice::<Value>(body) else { return; }; let u = val.get("usage");
    let buyer = u.and_then(|u| u.get("buyer_cost_micro")).or_else(|| val.get("buyer_cost_micro")).and_then(Value::as_u64);
    let list = u.and_then(|u| u.get("list_cost_micro")).or_else(|| val.get("list_cost_micro")).and_then(Value::as_u64);
    receipt.merge_inline_costs(val.get("model").and_then(Value::as_str), buyer, list); }
fn parse_surplus_catalog(models_body: &[u8], markets: Option<&Value>) -> Vec<SurplusCatalogModel> { let mut mkt_map = BTreeMap::new();
    if let Some(arr) = markets.and_then(|v| v.get("markets").or_else(|| v.get("data")).or(Some(v))).and_then(Value::as_array) { for item in arr {
            if let Some(id) = item.get("model").or_else(|| item.get("id")).and_then(Value::as_str) { mkt_map.insert(id.to_ascii_lowercase(), item); } } }
    let Ok(root) = serde_json::from_slice::<Value>(models_body) else { return Vec::new(); };
    let Some(items) = root.get("data").and_then(Value::as_array) else { return Vec::new(); }; let f64_of = |v: Option<&Value>| match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()), Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()), _ => None, };
    items.iter().filter_map(|item| { let id = item.get("id").and_then(Value::as_str)?.trim().to_string(); if id.is_empty() { return None; }
        let m = mkt_map.get(&id.to_ascii_lowercase()).copied();
        let list_in = f64_of(item.get("pricing").and_then(|p| p.get("prompt"))).or_else(|| f64_of(m.and_then(|m| m.get("list_input_usd_per_mtok"))));
        let list_out = f64_of(item.get("pricing").and_then(|p| p.get("completion"))).or_else(|| f64_of(m.and_then(|m| m.get("list_output_usd_per_mtok"))));
        Some(SurplusCatalogModel { display_name: item.get("name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| id.clone()),
            provider_family: item.get("owned_by").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| id.split('/').next().unwrap_or("surplus").into()),
            list_input_usd_per_mtok: list_in, list_output_usd_per_mtok: list_out,
            surplus_input_usd_per_mtok: f64_of(m.and_then(|m| m.get("surplus_input_usd_per_mtok"))).or(list_in),
            surplus_output_usd_per_mtok: f64_of(m.and_then(|m| m.get("surplus_output_usd_per_mtok"))).or(list_out), discount_pct: f64_of(m.and_then(|m| m.get("discount_pct"))),
            zdr_supported: item.get("zdr").or_else(|| m.and_then(|m| m.get("zdr"))).and_then(Value::as_bool)
                .unwrap_or_else(|| m.and_then(|m| m.get("best_zdr_offer_discount_pct")).is_some_and(|v| !v.is_null())),
            min_privacy: item.get("min_privacy").or_else(|| m.and_then(|m| m.get("min_privacy"))).and_then(Value::as_str).map(str::to_string),
            context_length: item.get("context_length").and_then(Value::as_u64), id, }) }).collect() }
fn parse_surplus_providers(body: &[u8]) -> Result<SurplusProviderCatalog, DoorFailure> {
    let root: Value = serde_json::from_slice(body).map_err(|_| DoorFailure::invalid_upstream())?;
    if !root.is_object() && !root.is_array() { return Err(DoorFailure::invalid_upstream()); }
    let providers: Vec<SurplusUpstreamProvider> = root.get("providers").or_else(|| root.get("data"))
        .or(Some(&root)).and_then(Value::as_array).into_iter().flatten()
        .filter_map(|i| {
            let id = i.get("id").and_then(Value::as_str)?;
            let zdr_models = i.get("zdr_models").or_else(|| i.get("zdrModels")).and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            Some(SurplusUpstreamProvider {
                id: id.into(), name: i.get("name").and_then(Value::as_str).unwrap_or(id).into(),
                trusted: i.get("trusted").and_then(Value::as_bool).unwrap_or(false),
                zdr: i.get("zdr").and_then(Value::as_bool).unwrap_or(false),
                privacy_level: i.get("privacy_level").or_else(|| i.get("privacyLevel"))
                    .and_then(Value::as_str).map(str::to_string),
                zdr_models,
            })
        }).collect();
    Ok(SurplusProviderCatalog {
        zdr_routing_available: root.get("zdr_routing_available").and_then(Value::as_bool).unwrap_or(false),
        min_privacy_available: root.get("min_privacy_available").and_then(Value::as_bool).unwrap_or(false),
        providers,
        fetched_at_unix: Some(chrono::Utc::now().timestamp().max(0) as u64),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VenicePrivacyTier {
    Private,
    Anonymized,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VeniceCatalogModel {
    pub id: String,
    pub created: Option<i64>,
    pub privacy: VenicePrivacyTier,
    pub tee: bool,
    pub offline: bool,
    pub auto_remap: bool,
    pub context_tokens: i64,
    pub input_usd_per_mtok: f64,
    pub output_usd_per_mtok: f64,
    pub cache_input_usd_per_mtok: Option<f64>,
    pub tools: bool,
    pub reasoning: bool,
    pub vision: bool,
    pub code: bool,
}

impl VeniceCatalogModel {
    pub const fn tier_label(&self) -> &'static str {
        if self.tee {
            "tee"
        } else {
            match self.privacy {
                VenicePrivacyTier::Private => "private",
                VenicePrivacyTier::Anonymized => "anonymous",
            }
        }
    }

    pub const fn retention_disclosure(&self) -> &'static str {
        if self.tee {
            "TEE declared by Venice (hardware attestation unverified by Cloak)"
        } else {
            match self.privacy {
                VenicePrivacyTier::Private => {
                    "Private tier: contractual zero retention (Venice processes plaintext; not E2EE)"
                }
                VenicePrivacyTier::Anonymized => {
                    "Anonymized tier: upstream model host may retain prompts (not E2EE)"
                }
            }
        }
    }
}

pub fn parse_venice_text_catalog(listed: &[u8]) -> Result<Vec<VeniceCatalogModel>, DoorFailure> {
    #[derive(Deserialize)]
    struct Listed {
        data: Vec<Value>,
    }
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        #[serde(rename = "type")]
        kind: String,
        created: Option<i64>,
        model_spec: Spec,
    }
    #[derive(Deserialize)]
    struct Spec {
        #[serde(rename = "name")]
        _n: String,
        privacy: VenicePrivacyTier,
        offline: bool,
        #[serde(rename = "availableContextTokens")]
        context_tokens: i64,
        capabilities: Caps,
        pricing: Prices,
        deprecation: Option<Dep>,
    }
    #[derive(Deserialize)]
    struct Caps {
        #[serde(rename = "supportsTeeAttestation", default)]
        tee: bool,
        #[serde(rename = "supportsFunctionCalling", default)]
        tools: bool,
        #[serde(rename = "supportsReasoning", default)]
        reasoning: bool,
        #[serde(rename = "supportsVision", default)]
        vision: bool,
        #[serde(rename = "optimizedForCode", default)]
        code: bool,
    }
    #[derive(Deserialize)]
    struct Prices {
        input: Price,
        output: Price,
        #[serde(default)]
        cache_input: Option<Price>,
    }
    #[derive(Deserialize)]
    struct Price {
        usd: f64,
    }
    #[derive(Deserialize)]
    struct Dep {
        #[serde(rename = "autoRemap")]
        auto_remap: bool,
    }
    let listed: Listed = serde_json::from_slice(listed).map_err(|_| DoorFailure::invalid_upstream())?;
    let mut out = Vec::new();
    for raw in listed.data {
        let Ok(e) = serde_json::from_value::<Entry>(raw) else { continue };
        if e.kind != "text" {
            continue;
        }
        let (in_usd, out_usd) = (e.model_spec.pricing.input.usd, e.model_spec.pricing.output.usd);
        if !in_usd.is_finite() || in_usd < 0.0 || !out_usd.is_finite() || out_usd < 0.0 {
            continue;
        }
        let cache_in = e
            .model_spec
            .pricing
            .cache_input
            .map(|p| p.usd)
            .filter(|v| v.is_finite() && *v >= 0.0);
        out.push(VeniceCatalogModel {
            id: e.id,
            created: e.created,
            privacy: e.model_spec.privacy,
            tee: e.model_spec.capabilities.tee,
            offline: e.model_spec.offline,
            auto_remap: e.model_spec.deprecation.is_some_and(|d| d.auto_remap),
            context_tokens: e.model_spec.context_tokens,
            input_usd_per_mtok: in_usd,
            output_usd_per_mtok: out_usd,
            cache_input_usd_per_mtok: cache_in,
            tools: e.model_spec.capabilities.tools,
            reasoning: e.model_spec.capabilities.reasoning,
            vision: e.model_spec.capabilities.vision,
            code: e.model_spec.capabilities.code,
        });
    }
    Ok(out)
}

pub fn validate_venice_model_admission<'a>(
    models: &'a [VeniceCatalogModel],
    model_id: &str,
    all_tiers: bool,
    expected_tier: Option<&str>,
    max_input_usd_per_mtok: Option<f64>,
    max_output_usd_per_mtok: Option<f64>,
) -> Result<&'a VeniceCatalogModel, DoorFailure> {
    let target = model_id.trim();
    let spec = models
        .iter()
        .find(|m| m.id == target)
        .ok_or_else(|| {
            DoorFailure::not_found(
                "model_not_found",
                format!(
                    "Venice model '{target}' is unavailable, non-text, or missing valid USD pricing in the live catalog."
                ),
            )
        })?;
    if spec.offline || spec.auto_remap {
        return Err(DoorFailure::unprocessable(
            "venice_model_mismatch",
            format!("Venice model '{target}' is offline or deprecated with auto-remap; choose another model."),
        ));
    }
    if !all_tiers && !spec.tee && spec.privacy != VenicePrivacyTier::Private {
        return Err(DoorFailure::unprocessable(
            "venice_model_mismatch",
            format!(
                "Venice model '{target}' is in the Anonymized tier (upstream may retain prompts). \
                 Enable 'Include anonymized models' or pick a Private contractual-ZDR model."
            ),
        ));
    }
    if let Some(exp) = expected_tier.map(str::trim).filter(|s| !s.is_empty())
        && !exp.eq_ignore_ascii_case(spec.tier_label())
    {
        return Err(DoorFailure::unprocessable(
            "venice_model_mismatch",
            format!(
                "Venice model '{target}' changed privacy tier from '{exp}' to '{}' ({}). Review the new tier before sending.",
                spec.tier_label(),
                spec.retention_disclosure()
            ),
        ));
    }
    for (label, live, reviewed) in [
        ("input", spec.input_usd_per_mtok, max_input_usd_per_mtok),
        ("output", spec.output_usd_per_mtok, max_output_usd_per_mtok),
    ] {
        if let Some(max_p) = reviewed && live > max_p {
            return Err(DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED, "venice_price_missing",
                format!(
                    "Venice {label} price for '{target}' increased to ${live:.4}/M \
                     (above reviewed ${max_p:.4}/M). Review pricing before sending."
                ),
            ));
        }
    }
    Ok(spec)
}

fn venice_door_list(listed: &[u8], all_tiers: bool) -> Result<Vec<u8>, DoorFailure> {
    let data: Vec<Value> = parse_venice_text_catalog(listed)?
        .into_iter()
        .filter(|m| !m.auto_remap && !m.offline && (all_tiers || m.tee || m.privacy == VenicePrivacyTier::Private))
        .map(|m| {
            let mut pricing = json!({
                "input": m.input_usd_per_mtok,
                "output": m.output_usd_per_mtok,
            });
            if let Some(c) = m.cache_input_usd_per_mtok {
                pricing["cache_input"] = json!(c);
            }
            let mut obj = json!({
                "id": m.id,
                "object": "model",
                "owned_by": "venice-ai",
                "tier": m.tier_label(),
                "retentionNote": m.retention_disclosure(),
                "pricing": pricing,
                "capabilities": {
                    "tee": m.tee,
                    "tools": m.tools,
                    "reasoning": m.reasoning,
                    "vision": m.vision,
                    "code": m.code
                }
            });
            if let Some(ts) = m.created { obj["created"] = json!(ts); }
            obj
        })
        .collect();
    Ok(json!({"object": "list", "data": data}).to_string().into_bytes())
}
fn venice_send_failure(stop: VeniceStop, via_tor: bool) -> DoorFailure { let (st, code, kind) = if stop.sent { (StatusCode::BAD_GATEWAY, "venice_failed", VeniceStopKind::Failed)
    } else { (StatusCode::SERVICE_UNAVAILABLE, "venice_unavailable", VeniceStopKind::Unreachable) }; DoorFailure::new(st, code, kind.words(via_tor)).with_detail(stop.detail) }
fn venice_door_body(body: &[u8], stream: bool) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    fields.insert("stream".into(), Value::Bool(stream));
    if stream { fields.entry("stream_options").or_insert_with(|| json!({"include_usage": true})); }
    let vp = fields.entry("venice_parameters").or_insert_with(|| json!({}));
    if !vp.is_object() { *vp = json!({}); }
    if let Some(obj) = vp.as_object_mut() {
        obj.entry("include_venice_system_prompt").or_insert_with(|| json!(false));
        obj.insert("enable_web_search".into(), json!("off"));
    }
    Ok(Value::Object(fields).to_string().into_bytes())
}
fn tempo_door_body(body: &[u8]) -> Result<Vec<u8>, DoorFailure> {
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    fields.insert("stream".into(), Value::Bool(false));
    fields.remove("stream_options");
    Ok(Value::Object(fields).to_string().into_bytes())
}
fn phala_door_body(body: &[u8]) -> Result<Vec<u8>, DoorFailure> { let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object.")); };
    if fields.get("model").and_then(Value::as_str).is_none_or(|m| m.trim().is_empty() || m == "cloak-local") { fields.insert("model".into(), json!(DEFAULT_PHALA_MODEL)); }
    Ok(Value::Object(fields).to_string().into_bytes()) }
const NEAR_TOP_KEYS: &[&str] = &[
    "temperature", "top_p", "max_tokens", "max_completion_tokens", "n", "seed", "stop",
    "presence_penalty", "frequency_penalty", "parallel_tool_calls",
];
const NEAR_MSG_KEYS: &[&str] = &[
    "role", "tool_call_id", "content", "name", "reasoning_content", "reasoning", "refusal", "tool_calls",
];

fn clean_near_tool_call(val: &Value) -> Option<Value> {
    let (obj, func) = (val.as_object()?, val.get("function")?.as_object()?);
    let mut tc = serde_json::Map::from_iter([
        ("type".into(), json!(obj.get("type").and_then(Value::as_str).unwrap_or("function"))),
        ("function".into(), json!({
            "name": func.get("name")?.as_str()?,
            "arguments": func.get("arguments").and_then(Value::as_str).unwrap_or("{}"),
        })),
    ]);
    if let Some(id) = obj.get("id").and_then(Value::as_str) { tc.insert("id".into(), json!(id)); }
    if let Some(idx) = obj.get("index").and_then(Value::as_u64) { tc.insert("index".into(), json!(idx)); }
    Some(Value::Object(tc))
}

fn clean_near_tool(val: &Value) -> Option<Value> {
    let obj = val.as_object()?;
    if obj.get("type").and_then(Value::as_str) != Some("function") { return None; }
    let func = obj.get("function")?.as_object()?;
    let mut cf = serde_json::Map::from_iter([("name".into(), json!(func.get("name")?.as_str()?))]);
    if let Some(d) = func.get("description").and_then(Value::as_str) { cf.insert("description".into(), json!(d)); }
    if let Some(p) = func.get("parameters").filter(|p| !p.is_null()) { cf.insert("parameters".into(), p.clone()); }
    if let Some(s) = func.get("strict").and_then(Value::as_bool) { cf.insert("strict".into(), json!(s)); }
    Some(json!({ "type": "function", "function": Value::Object(cf) }))
}

/// Strips OpenAI client extensions rejected by `cloak-near`'s strict E2EE v4 schema.
pub fn sanitize_near_door_body(body: &[u8], stream: bool) -> Result<(String, Vec<u8>), DoorFailure> {
    let Ok(Value::Object(raw)) = serde_json::from_slice::<Value>(body) else {
        return Err(DoorFailure::invalid("The body must be a JSON object."));
    };
    let raw_msgs = raw.get("messages").and_then(Value::as_array)
        .ok_or_else(|| DoorFailure::invalid("NEAR chat request must include a nonempty messages array."))?;
    let model = raw.get("model").and_then(Value::as_str).map(str::trim)
        .filter(|m| !m.is_empty() && *m != "cloak-local").unwrap_or(DEFAULT_NEAR_MODEL).to_string();
    let mut out: serde_json::Map<String, Value> = raw.iter()
        .filter(|(k, v)| NEAR_TOP_KEYS.contains(&k.as_str()) && !v.is_null())
        .map(|(k, v)| (k.clone(), v.clone())).collect();
    let msgs: Vec<Value> = raw_msgs.iter().map(|item| {
        let msg = item.as_object().ok_or_else(|| DoorFailure::invalid("Each NEAR chat message must be a JSON object."))?;
        let mut cm = serde_json::Map::new();
        for (k, v) in msg.iter().filter(|(k, v)| NEAR_MSG_KEYS.contains(&k.as_str()) && !v.is_null()) {
            if k == "tool_calls" {
                if let Some(cs) = v.as_array() { cm.insert(k.clone(), Value::Array(cs.iter().filter_map(clean_near_tool_call).collect())); }
            } else { cm.insert(k.clone(), v.clone()); }
        }
        Ok(Value::Object(cm))
    }).collect::<Result<_, DoorFailure>>()?;
    if msgs.is_empty() { return Err(DoorFailure::invalid("NEAR chat request must include a nonempty messages array.")); }
    out.insert("messages".into(), Value::Array(msgs));
    if let Some(tools) = raw.get("tools").and_then(Value::as_array) {
        let cleaned: Vec<Value> = tools.iter().filter_map(clean_near_tool).collect();
        if !cleaned.is_empty() {
            out.insert("tools".into(), Value::Array(cleaned));
            if let Some(tc) = raw.get("tool_choice") {
                if tc.is_string() { out.insert("tool_choice".into(), tc.clone()); }
                else if let Some(n) = tc.pointer("/function/name").and_then(Value::as_str) {
                    out.insert("tool_choice".into(), json!({ "type": "function", "function": { "name": n } }));
                }
            }
        }
    }
    out.insert("model".into(), Value::String(model.clone()));
    out.insert("stream".into(), Value::Bool(stream));
    if stream {
        let inc = raw.get("stream_options").and_then(|o| o.get("include_usage")).and_then(Value::as_bool).unwrap_or(true);
        out.insert("stream_options".into(), json!({ "include_usage": inc }));
    }
    let bytes = serde_json::to_vec(&Value::Object(out)).map_err(|e| DoorFailure::internal("near_encode_failed", e.to_string()))?;
    Ok((model, bytes))
}
/// A helper stop before anything reached the provider is relabelled so the spend hold is released.
fn unsent_stop(failure: DoorFailure, sent: bool, code: &'static str) -> DoorFailure {
    if !sent && !crate::hold::nothing_charged(&failure) { DoorFailure::new(failure.status, code, failure.message).with_detail(failure.detail) } else { failure } }
fn venice_wallet_failure(stop: VeniceStop, via_tor: bool) -> DoorFailure { let (st, code) = match stop.kind {
        _ if !stop.sent => (StatusCode::SERVICE_UNAVAILABLE, "venice_unavailable"),
        VeniceStopKind::SignIn | VeniceStopKind::Refused => (StatusCode::UNAUTHORIZED, "venice_unauthorized"),
        VeniceStopKind::NoBalance | VeniceStopKind::SpendLimit => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds"),
        VeniceStopKind::Gone => (StatusCode::NOT_FOUND, "model_not_found"), VeniceStopKind::RateLimit => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        _ => (StatusCode::BAD_GATEWAY, "venice_failed"), }; DoorFailure::new(st, code, stop.kind.words(via_tor)) }
pub fn cloak_stopped() -> DoorFailure { DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "cloak_stopped", "Cloak was paused or stopped. Start it, then try again.") }
pub(crate) fn venice_other_model() -> DoorFailure {
    DoorFailure::new(StatusCode::BAD_GATEWAY, "venice_other_model", "Venice answered from a different model, so the answer is not shown.") }
fn map_venice_http_error(status: u16) -> DoorFailure { let (http, code, msg) = match status {
        401 | 403 => (StatusCode::UNAUTHORIZED, "venice_unauthorized", "Venice didn't accept your key. Replace it in Private Cloud."),
        402 => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds", VeniceStopKind::NoBalance.words(false)),
        404 => (StatusCode::NOT_FOUND, "model_not_found", "Venice doesn't offer this model now. Pick another model."),
        429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", VeniceStopKind::RateLimit.words(false)),
        _ => (StatusCode::BAD_GATEWAY, "venice_upstream_error", "Venice couldn't answer right now. Try again in a moment."), };
    DoorFailure::new(http, code, msg).with_detail(format!("Venice answered status {status}")) }
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CloudRouteSettings {
    pub near_tor: bool,
    pub near_require_signature: bool,
    pub proof_age_secs: u64,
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
    pub prime_tor: bool,
    pub prime_team_id: Option<String>,
    pub prime_show_gateway_models: bool,
    pub openrouter_require_zdr: bool,
    pub openrouter_allowed_hosts: Vec<String>,
    pub openrouter_attribution: bool,
    pub malibu_attribution: bool,
    pub engy_require_zdr: bool,
    pub engy_allowed_regions: Vec<String>,
    pub engy_request_toploc: bool,
    pub chutes_e2ee_enabled: bool,
    pub orbio_tor: bool,
    pub pearl_residency: cloak_core::PearlResidency,
    pub pearl_custom_base_url: Option<String>,
    pub pearl_tor: bool,
    #[serde(default)]
    pub blackthorn_connection_mode: cloak_core::BlackthornConnectionMode,
    pub blackthorn_port: u16,
    pub blackthorn_tor: bool,
    pub blackthorn_require_attestation: bool,
    pub gray_routing_mode: cloak_core::GrayRoutingMode,
    pub gray_trusted_hosts: bool,
    pub gray_exclude_relay_changes: bool,
    pub gray_via_tor: bool,
    pub gray_pin_ref: Option<String>,
    pub fireworks_residency: cloak_core::FireworksResidency,
    pub spend_policy: SpendPolicy,
    pub security_profile: cloak_core::SecurityProfile,
}
impl Default for CloudRouteSettings {
    fn default() -> Self { Self { near_tor: false, near_require_signature: false, proof_age_secs: 600, near_require_pq: false,
            token_tor: true, venice_all_tiers: false, venice_pays: VenicePays::default(), surplus_require_zdr: true, surplus_privacy_level: SurplusPrivacyLevel::ZeroRetention,
            surplus_route_objective: SurplusRouteObjective::Price, surplus_min_discount_pct: None,
            surplus_provider_pin: None, surplus_max_turn_micro_usd: SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, surplus_prefer_permit2_upto: false, prime_tor: false, prime_team_id: None,
            prime_show_gateway_models: true, openrouter_require_zdr: false, openrouter_allowed_hosts: Vec::new(),
            openrouter_attribution: false, malibu_attribution: false, engy_require_zdr: true, engy_allowed_regions: Vec::new(),
            engy_request_toploc: false, chutes_e2ee_enabled: false, orbio_tor: false, pearl_residency: cloak_core::PearlResidency::Global,
            pearl_custom_base_url: None, pearl_tor: false,
            blackthorn_connection_mode: cloak_core::BlackthornConnectionMode::DirectCvm,
            blackthorn_port: cloak_core::BLACKTHORN_DEFAULT_PORT,
            blackthorn_tor: false,
            blackthorn_require_attestation: true,
            gray_routing_mode: cloak_core::GrayRoutingMode::Standard, gray_trusted_hosts: true,
            gray_exclude_relay_changes: false, gray_via_tor: false, gray_pin_ref: None,
            fireworks_residency: cloak_core::FireworksResidency::Global,
            spend_policy: SpendPolicy::enabled_defaults(), security_profile: cloak_core::SecurityProfile::LocalOnly, } } }
impl CloudRouteSettings {
    pub fn from_config(cfg: &CloakConfig) -> Self { Self { near_tor: cfg.firewall_snapshot.near_tor, near_require_signature: cfg.firewall_snapshot.near_require_signature,
            proof_age_secs: cfg.proof_freshness.seconds(), near_require_pq: false, token_tor: cfg.firewall_snapshot.token_tor, venice_all_tiers: cfg.venice_all_tiers,
            venice_pays: cfg.venice_pays, surplus_require_zdr: cfg.surplus_require_zdr, surplus_privacy_level: cfg.surplus_privacy_level,
            surplus_route_objective: cfg.surplus_route_objective, surplus_min_discount_pct: cfg.surplus_min_discount_pct, surplus_provider_pin: cfg.surplus_provider_pin.clone(),
            surplus_max_turn_micro_usd: cfg.surplus_max_turn_micro_usd, surplus_prefer_permit2_upto: cfg.surplus_prefer_permit2_upto, prime_tor: cfg.prime_tor,
            prime_team_id: cfg.prime_team_id.clone(), prime_show_gateway_models: cfg.prime_show_gateway_models, openrouter_require_zdr: cfg.openrouter_require_zdr,
            openrouter_allowed_hosts: cfg.openrouter_allowed_hosts.clone(), openrouter_attribution: cfg.openrouter_attribution, malibu_attribution: cfg.malibu_attribution, engy_require_zdr: cfg.engy_require_zdr,
            engy_allowed_regions: cfg.engy_allowed_regions.clone(), engy_request_toploc: cfg.engy_request_toploc, chutes_e2ee_enabled: cfg.chutes_e2ee_enabled, orbio_tor: cfg.orbio_tor,
            pearl_residency: cfg.pearl_residency, pearl_custom_base_url: cfg.pearl_custom_base_url.clone(), pearl_tor: cfg.pearl_tor,
            blackthorn_connection_mode: cfg.blackthorn_connection_mode,
            blackthorn_port: cfg.blackthorn_port, blackthorn_tor: cfg.blackthorn_tor,
            blackthorn_require_attestation: cfg.blackthorn_require_attestation,
            gray_routing_mode: cfg.gray_routing_mode, gray_trusted_hosts: cfg.gray_trusted_hosts,
            gray_exclude_relay_changes: cfg.gray_exclude_relay_changes, gray_via_tor: cfg.gray_via_tor,
            gray_pin_ref: cfg.gray_pin_ref.clone(),
            fireworks_residency: cfg.fireworks_residency,
            spend_policy: cfg.spend_policy.clone(), security_profile: cfg.security_profile(), } } }
enum VenicePayer { Key(String), Wallet(String) }
/// The helper for `service` (NEAR or Phala), so a missing helper is named for the service asked.
pub type NearClientSource = Arc<dyn Fn(DoorRoute) -> BoxFuture<'static, Result<NearSidecarClient, DoorFailure>> + Send + Sync>;
pub type SenderClientSource = Arc<dyn Fn() -> BoxFuture<'static, Result<Arc<SenderSidecarClient>, DoorFailure>> + Send + Sync>;
pub type CloakTorSource = Arc<dyn Fn() -> Option<SocketAddr> + Send + Sync>;
pub type SurplusGuardReader = Arc<dyn Fn() -> Option<SurplusPaymentGuard> + Send + Sync>;
pub type SurplusGuardWriter = Arc<dyn Fn(Option<SurplusPaymentGuard>) -> Result<(), String> + Send + Sync>;
type CachedSenderSlot = (u64, Option<SocketAddr>, Arc<SenderSidecarClient>);
pub struct CompositeUpstreamAdapter { local: Arc<LoopbackUpstreamAdapter>, credentials: Arc<Mutex<EncryptedCredentialStore>>, settings: Arc<Mutex<CloudRouteSettings>>,
    near_client: Option<NearClientSource>, cloak_tor: Option<CloakTorSource>, helper_sender: Option<SenderClientSource>, vm_sender_client: Mutex<Option<Arc<SenderSidecarClient>>>,
    data_dir: Option<PathBuf>, tempo_deposit_path: Option<PathBuf>, tempo_gate: Arc<tokio::sync::Mutex<()>>, surplus_gate: Arc<tokio::sync::Mutex<()>>,
    surplus_guard_reader: Mutex<Option<SurplusGuardReader>>,
    surplus_guard_writer: Mutex<Option<SurplusGuardWriter>>,
    zkapi_client: Mutex<Option<Arc<ZkApiClient>>>,
    spawned_sender: tokio::sync::Mutex<Option<CachedSenderSlot>>,
    sender_gen: std::sync::atomic::AtomicU64,
}
impl CompositeUpstreamAdapter {
    pub fn new(local: Arc<LoopbackUpstreamAdapter>, credentials: Arc<Mutex<EncryptedCredentialStore>>, settings: Arc<Mutex<CloudRouteSettings>>) -> Self { Self {
            local, credentials, settings, near_client: None, cloak_tor: None, helper_sender: None, vm_sender_client: Mutex::new(None), data_dir: None, tempo_deposit_path: None,
            tempo_gate: Arc::new(tokio::sync::Mutex::new(())), surplus_gate: Arc::new(tokio::sync::Mutex::new(())),
            surplus_guard_reader: Mutex::new(None), surplus_guard_writer: Mutex::new(None), zkapi_client: Mutex::new(None),
            spawned_sender: tokio::sync::Mutex::new(None), sender_gen: std::sync::atomic::AtomicU64::new(0),
        } }
    pub fn with_near_client(mut self, source: NearClientSource) -> Self { self.near_client = Some(source); self }
    pub fn with_cloak_tor(mut self, source: CloakTorSource) -> Self { self.cloak_tor = Some(source); self }
    pub fn with_helper_sender(mut self, source: SenderClientSource) -> Self { self.helper_sender = Some(source); self }
    pub fn with_data_dir(mut self, dir: PathBuf) -> Self { self.data_dir = Some(dir); self }
    pub fn with_tempo_deposit_path(mut self, path: Option<PathBuf>) -> Self { self.tempo_deposit_path = path; self }
    pub fn with_tempo_gate(mut self, gate: Arc<tokio::sync::Mutex<()>>) -> Self { self.tempo_gate = gate; self }
    pub fn with_surplus_gate(mut self, gate: Arc<tokio::sync::Mutex<()>>) -> Self { self.surplus_gate = gate; self }
    pub fn set_surplus_guard_hooks(&self, reader: SurplusGuardReader, writer: SurplusGuardWriter) { if let Ok(mut g) = self.surplus_guard_reader.lock() { *g = Some(reader); }
        if let Ok(mut g) = self.surplus_guard_writer.lock() { *g = Some(writer); } }
    pub fn with_zkapi_client(self, client: Option<Arc<ZkApiClient>>) -> Self { self.set_zkapi_client(client); self }
    pub fn set_vm_sender_client(&self, client: Option<Arc<SenderSidecarClient>>) { if let Ok(mut g) = self.vm_sender_client.lock() { *g = client; } }
    pub fn vm_sender_client(&self) -> Option<Arc<SenderSidecarClient>> { self.vm_sender_client.lock().ok().and_then(|g| g.clone()) }
    pub fn set_zkapi_client(&self, client: Option<Arc<ZkApiClient>>) { if let Ok(mut g) = self.zkapi_client.lock() { *g = client; } }
    pub fn zkapi_client(&self) -> Option<Arc<ZkApiClient>> { self.zkapi_client.lock().ok().and_then(|g| g.clone()) }
    fn drop_spawned_sender(&self) {
        self.sender_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Ok(mut slot) = self.spawned_sender.try_lock() { *slot = None; }
    }
    pub fn sync_from_config(&self, cfg: &CloakConfig) {
        if let Ok(mut g) = self.settings.lock() { *g = CloudRouteSettings::from_config(cfg); }
        if cfg.offline_session_enforced || cfg.effective_security_profile() == SecurityProfile::LocalOnly {
            self.drop_spawned_sender();
        }
    }
    fn current_settings(&self) -> CloudRouteSettings { self.settings.lock().map(|g| g.clone()).unwrap_or_default() }
    async fn build_near_client(&self, service: DoorRoute) -> Result<NearSidecarClient, DoorFailure> { match &self.near_client { Some(s) => s(service).await, None => NearSidecarClient::discover(service) } }
    fn proof_route(&self, service: DoorRoute, tor: bool) -> Result<NearRoute, DoorFailure> { let words = match (service, self.cloak_tor.is_some()) {
            (DoorRoute::Phala, true) => PHALA_TOR_STOPPED_WORDS, (DoorRoute::Phala, false) => "Phala through Tor works only in the Cloak app.",
            (_, true) => NEAR_TOR_STOPPED_WORDS, (_, false) => "NEAR AI through Tor works only in the Cloak app.", };
        NearRoute::pick(tor, self.cloak_tor.as_ref().and_then(|t| t())).ok_or_else(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "tor_not_running", words)) }
    fn check_credentials_unlocked(&self) -> Result<(), DoorFailure> {
        if self.credentials.lock().ok().is_some_and(|c| c.is_locked()) {
            return Err(DoorFailure::new(
                StatusCode::LOCKED, "credentials_locked",
                "Cloak vault credentials are locked. Unlock Cloak Desktop first, then retry.",
            ));
        }
        Ok(())
    }
    async fn open_venice_answer(&self, openai_body: &[u8], identity: &str, stream: bool) -> Result<(VeniceAnswer, bool), DoorFailure> {
        let s = self.current_settings();
        let body = venice_door_body(openai_body, stream)?;
        let payer = self.venice_payer(s.venice_pays)?;
        let sender = self.provider_sender(s.token_tor).await?;
        let client = VeniceClient::new(Arc::clone(&sender), identity, s.token_tor);
        crate::server::check_queued_app_request()?;
        let ans = match payer {
            VenicePayer::Key(key) => client.open_chat_answer(Some(&key), None, &body, stream).await?,
            VenicePayer::Wallet(address) => {
                let key = self.current_signer(WalletKind::Venice, &address)?;
                let sign_in = sender.venice_sign_in(&key, &address, &client.chat_url()).await
                    .map_err(|st| venice_wallet_failure(st, s.token_tor))?;
                if self.wallet_address(WalletKind::Venice).as_deref() != Some(address.as_str()) {
                    return Err(DoorFailure::invalid("Venice wallet changed. Review the request again."));
                }
                crate::server::check_queued_app_request()?;
                client.open_chat_answer(None, Some(&sign_in), &body, stream).await?
            }
        };
        Ok((ans, s.token_tor))
    }
    fn wallet_address(&self, kind: WalletKind) -> Option<String> {
        self.credentials.lock().ok()?.connected_address(kind)
    }
    fn current_signer(&self, kind: WalletKind, expected: &str) -> Result<WalletSigningKey, DoorFailure> {
        self.wallet_pair(kind)
            .filter(|(address, _)| address.eq_ignore_ascii_case(expected))
            .map(|(_, key)| key)
            .ok_or_else(|| DoorFailure::invalid("Wallet changed. Review the request again."))
    }
    fn wallet_pair(&self, kind: WalletKind) -> Option<(String, WalletSigningKey)> {
        self.credentials.lock().ok().and_then(|c| {
            c.connected_signer(kind)
        })
    }
    fn zkapi(&self) -> Result<Arc<ZkApiClient>, DoorFailure> {
        self.zkapi_client.lock().ok().and_then(|g| g.clone())
            .ok_or_else(|| DoorFailure::unavailable("zkapi_requires_sealed_vm", SEALED_VM_WORDS))
    }
    fn venice_payer(&self, pays: VenicePays) -> Result<VenicePayer, DoorFailure> {
        self.check_credentials_unlocked()?;
        match pays {
            VenicePays::Key => self.credentials.lock().ok().and_then(|c| c.venice_api_key().map(str::to_string))
                .map(VenicePayer::Key)
                .ok_or_else(|| DoorFailure::new(StatusCode::UNAUTHORIZED, "venice_api_key_missing", VENICE_KEY_WORDS)),
            VenicePays::Wallet => self.wallet_address(WalletKind::Venice)
                .map(VenicePayer::Wallet)
                .ok_or_else(|| DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "venice_wallet_required", VENICE_WALLET_WORDS)),
        }
    }
    fn surplus_credentials(&self) -> Result<SurplusCredentials, DoorFailure> {
        self.check_credentials_unlocked()?;
        let api_key = self.credentials.lock().ok().and_then(|c| c.surplus_api_key().map(str::to_string));
        let wallet = if api_key.is_none() { self.wallet_address(WalletKind::Surplus) } else { None };
        if api_key.is_none() && wallet.is_none() { return Err(SurplusClient::wallet_required(DoorRoute::Surplus)); }
        Ok((api_key, wallet))
    }
    async fn surplus_recovery(
        &self, wallet_payment: bool,
    ) -> Result<(Option<SurplusGuardWriter>, Option<tokio::sync::OwnedMutexGuard<()>>), DoorFailure> {
        // Only wallet payments share a recovery record. A key request never signs a 402.
        let payment = if wallet_payment { Some(self.surplus_gate.clone().lock_owned().await) } else { None };
        let reader = self.surplus_guard_reader.lock().ok().and_then(|g| g.clone());
        let writer = self.surplus_guard_writer.lock().ok().and_then(|g| g.clone());
        if wallet_payment && (reader.is_none() || writer.is_none()) {
            return Err(DoorFailure::unavailable(
                "surplus_guard_persist_failed", "Surplus payment recovery is unavailable. No payment was signed.",
            ));
        }
        if reader.is_some_and(|read| read().is_some()) {
            return Err(SurplusClient::payment_uncertain(DoorRoute::Surplus));
        }
        Ok((writer, payment))
    }
    pub(crate) async fn provider_sender(&self, via_tor: bool) -> Result<Arc<SenderSidecarClient>, DoorFailure> {
        let tor_addr = if via_tor {
            if let Some(vm) = self.vm_sender_client() { return Ok(vm); }
            Some(self.cloak_tor.as_ref().and_then(|t| t()).ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "cloak_stopped",
                    "Tor is not connected yet. Start or wait for managed Tor, or turn off Tor for \
                     shared Cloud routes, then try again.",
                )
            })?)
        } else {
            if let Some(src) = &self.helper_sender {
                return src().await.map_err(|e| DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE, "sender_sidecar_unavailable", e.message,
                ).with_detail(e.detail));
            }
            None
        };
        let mut slot = self.spawned_sender.lock().await;
        let epoch = self.sender_gen.load(std::sync::atomic::Ordering::Acquire);
        let reusable = slot.as_ref().and_then(|(cached_epoch, cached_tor, client)| {
            (*cached_epoch == epoch && *cached_tor == tor_addr && client.is_alive())
                .then(|| Arc::clone(client))
        });
        if let Some(client) = reusable {
            return Ok(client);
        }
        *slot = None;
        let unavailable = || DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE, "sender_sidecar_unavailable", "The cloud sender is unavailable. Reopen Cloak.",
        );
        let dir = self.data_dir.clone().ok_or_else(unavailable)?;
        let client = tokio::task::spawn_blocking(move || {
            let bin = locate_sender_sidecar().ok_or_else(unavailable)?;
            let client = match tor_addr {
                Some(addr) => SenderSidecarClient::spawn_with_tor(&bin, &dir, Some(addr)),
                None => SenderSidecarClient::spawn(&bin, &dir),
            };
            client.map(Arc::new)
        }).await.map_err(|_| unavailable())??;
        if self.sender_gen.load(std::sync::atomic::Ordering::Acquire) != epoch {
            return Err(cloak_stopped());
        }
        *slot = Some((epoch, tor_addr, Arc::clone(&client)));
        Ok(client)
    }
    pub(crate) fn boundless_payer(&self) -> Result<String, DoorFailure> {
        self.wallet_address(WalletKind::Tempo)
            .ok_or_else(|| DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "boundless_wallet_required",
                "Set up a Boundless wallet in Cloud."))
    }
    pub(crate) fn sign_boundless(&self, reviewed: cloak_core::boundless::Approved) -> Result<zeroize::Zeroizing<String>, DoorFailure> {
        let store = self.credentials.lock().map_err(|_| DoorFailure::boundless_unavailable())?;
        let (address, raw) = store.connected_signer(WalletKind::Tempo).ok_or_else(DoorFailure::boundless_unavailable)?;
        if !address.eq_ignore_ascii_case(&reviewed.quote.envelope.payer) { return Err(DoorFailure::invalid("Wallet changed.")); }
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        hex::decode_to_slice(raw.strip_prefix("0x").unwrap_or(&raw), &mut *key).map_err(|_| DoorFailure::boundless_unavailable())?;
        reviewed.sign(&key).map(zeroize::Zeroizing::new).map_err(DoorFailure::invalid)
    }
    fn load_tempo_deposit(&self) -> Result<Option<Value>, DoorFailure> {
        let Some(path) = self.tempo_deposit_path.as_ref() else { return Ok(None); };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "tempo_deposit_corrupt", "Could not read Tempo deposit state; refusing to open a duplicate Tempo channel.").with_detail(format!("reading {}: {e}", path.display()))),
        };
        let val: Value = serde_json::from_slice(&bytes).map_err(|e| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "tempo_deposit_corrupt", "Tempo deposit state file is corrupted; refusing to open a duplicate Tempo channel.").with_detail(format!("parsing {}: {e}", path.display())))?;
        Ok((!val.is_null()).then_some(val))
    }
    fn tor_socks_proxy(&self) -> Option<String> { self.cloak_tor.as_ref().and_then(|t| t()).map(|a| format!("socks5h://{a}")) }
    fn orbio_service(&self) -> Arc<cloak_core::OrbioService> {
        let svc = cloak_core::OrbioService::shared(cloak_core::default_data_dir());
        svc.set_tor_socks_proxy(self.tor_socks_proxy());
        svc
    }
    fn opengradient_service(&self) -> Arc<cloak_core::OpenGradientService> {
        crate::providers::shared_opengradient_service(self.data_dir.clone().unwrap_or_else(cloak_core::default_data_dir), self.tor_socks_proxy())
    }
    pub(crate) fn is_compat_route(route: DoorRoute) -> bool {
        use DoorRoute::*;
        matches!(
            route,
            PrimeInference | BoundlessKey | OpenRouter | Engy | DeepInfra | AkashMl | Dolphin
                | Fireworks | Fluence | Lutheos | Morph | OffRouter | Malibu | Antseed | Chutes
                | OrbioGateway | Pearl | Blackthorn | Gray
        )
    }
    fn map_orbio_err(e: cloak_core::OrbioError) -> DoorFailure {
        DoorFailure::from_u16(e.http_status(), StatusCode::BAD_GATEWAY, e.code(), e.to_string())
    }
    async fn resolve_compat_key(&self, route: DoorRoute, s: &CloudRouteSettings, required: bool) -> Result<Option<String>, DoorFailure> {
        if route == DoorRoute::OffRouter && !required {
            return Ok(None);
        }
        if route == DoorRoute::OrbioGateway {
            match self.orbio_service().oauth().access_token(cloak_core::SecurityProfile::PrivateCloud, s.orbio_tor, chrono::Utc::now()).await {
                Ok(tok) => return Ok(Some(tok.to_string())),
                Err(cloak_core::OrbioError::TorNotQualified(msg)) if required => {
                    return Err(DoorFailure::unavailable("orbio_tor_not_qualified", msg));
                }
                Err(_) => {}
            }
        }
        if required { self.require_compat_key(route).map(Some) }
        else { Ok(self.credentials.lock().ok().and_then(|c| c.provider_api_key(route.as_str()).map(str::to_string))) }
    }
    fn require_compat_key(&self, route: DoorRoute) -> Result<String, DoorFailure> {
        self.check_credentials_unlocked()?;
        self.credentials.lock().ok().and_then(|c| c.provider_api_key(route.as_str()).map(str::to_string))
            .ok_or_else(|| DoorFailure::new(
                StatusCode::UNAUTHORIZED, "provider_api_key_missing",
                format!("Add your {} API key in Private Cloud.", route.provider_name()),
            ))
    }
    fn route_uses_tor(route: DoorRoute, s: &CloudRouteSettings) -> bool {
        use DoorRoute as R;
        match route {
            R::Local | R::Antseed => false,
            R::Zkapi => true,
            R::Near => s.near_tor,
            R::PrimeInference => s.prime_tor,
            R::Pearl => s.pearl_tor,
            R::Gray => s.gray_via_tor,
            R::Blackthorn => s.blackthorn_tor,
            R::OrbioGateway | R::OrbioIncognito => s.orbio_tor,
            R::Venice | R::Tempo | R::Surplus | R::BoundlessX402 | R::BoundlessKey | R::OpenRouter
            | R::Engy | R::DeepInfra | R::AkashMl | R::Malibu | R::Chutes | R::OpenGradientPrivate
            | R::OpenGradientVerified | R::Phala | R::Dolphin | R::Fireworks | R::Lutheos | R::Morph
            | R::Fluence | R::OffRouter => s.token_tor,
        }
    }
    async fn compat_transport(
        &self, route: DoorRoute, s: &CloudRouteSettings, identity: &str,
    ) -> Result<crate::openai_compat::CompatTransport, DoorFailure> {
        if route == DoorRoute::Antseed
            || (route == DoorRoute::Blackthorn
                && s.blackthorn_connection_mode == cloak_core::BlackthornConnectionMode::LocalBridge)
        {
            return crate::openai_compat::CompatTransport::direct();
        }
        let via_tor = Self::route_uses_tor(route, s);
        if matches!(route, DoorRoute::Fluence | DoorRoute::OffRouter) {
            if !via_tor {
                return crate::openai_compat::CompatTransport::direct();
            }
            let proxy = self.tor_socks_proxy().ok_or_else(|| {
                DoorFailure::unavailable("tor_not_running", "Start Tor to use this provider.")
            })?;
            let client = cloak_core::integration_kit::IntegrationHttp::tor_from_proxy_url(
                &proxy, std::time::Duration::from_secs(180), None, None, Some(0), false,
            ).map_err(|msg| DoorFailure::unavailable("tor_not_running", msg))?;
            return Ok(crate::openai_compat::CompatTransport::Direct { client, allow_test_loopback: false });
        }
        if via_tor {
            Ok(crate::openai_compat::CompatTransport::via_sender(self.provider_sender(true).await?, identity, true))
        } else if let Ok(sender) = self.provider_sender(false).await {
            Ok(crate::openai_compat::CompatTransport::via_sender(sender, identity, false))
        } else {
            crate::openai_compat::CompatTransport::direct()
        }
    }
    async fn prepare_compat(
        &self, route: DoorRoute, identity: &str, need_key: bool,
    ) -> Result<(CloudRouteSettings, Option<String>, crate::openai_compat::CompatTransport), DoorFailure> {
        let s = self.current_settings();
        let need_key = need_key
            && (route != DoorRoute::Blackthorn
                || s.blackthorn_connection_mode == cloak_core::BlackthornConnectionMode::DirectCvm);
        let key = self.resolve_compat_key(route, &s, need_key).await?;
        let transport = self.compat_transport(route, &s, identity).await?;
        Ok((s, key, transport))
    }
    async fn prepare_near_door(
        &self, openai_body: &[u8], stream: bool,
    ) -> Result<(CloudRouteSettings, NearRoute, String, String, Vec<u8>, NearSidecarClient), DoorFailure> {
        let s = self.current_settings();
        let via = self.proof_route(DoorRoute::Near, s.near_tor)?;
        self.check_credentials_unlocked()?;
        let key = self.credentials.lock().ok().and_then(|c| c.near_api_key().map(str::to_string))
            .ok_or_else(|| DoorFailure::new(StatusCode::UNAUTHORIZED, "near_api_key_missing", NEAR_KEY_WORDS))?;
        let (model, body) = sanitize_near_door_body(openai_body, stream)?;
        Ok((s, via, key, model, body, self.build_near_client(DoorRoute::Near).await?))
    }
    async fn prepare_surplus(
        &self, openai_body: &[u8], identity: &str,
    ) -> Result<(CloudRouteSettings, Option<String>, Option<String>, SurplusClient), DoorFailure> {
        let s = self.current_settings();
        let (api_key, address) = self.surplus_credentials()?;
        let sender = self.provider_sender(s.token_tor).await?;
        let mut client = SurplusClient::new(sender, identity, s.token_tor);
        if let Some(address) = address {
            let credentials = self.credentials.clone();
            client = client.with_connected_wallet(address, move || {
                credentials.lock().ok()?.connected_signer(WalletKind::Surplus)
            });
        }
        Ok((s, api_key, json_model_field(openai_body), client))
    }
}
fn json_model_field(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(body).ok()?.get("model")?.as_str().map(str::to_string)
}
impl UpstreamAdapter for CompositeUpstreamAdapter {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local.list_models(route).await,
                DoorRoute::Near => {
                    let s = self.current_settings();
                    self.build_near_client(route).await?.models(self.proof_route(route, s.near_tor)?, s.near_require_pq).await
                }
                DoorRoute::Phala => {
                    let s = self.current_settings();
                    self.build_near_client(route).await?.phala_models(self.proof_route(route, s.token_tor)?).await
                }
                DoorRoute::Venice => {
                    let s = self.current_settings();
                    let api_key = match self.venice_payer(s.venice_pays)? {
                        VenicePayer::Key(key) => Some(key),
                        VenicePayer::Wallet(_) => None,
                    };
                    let client = VeniceClient::new(self.provider_sender(s.token_tor).await?, fresh_64_hex_identity(), s.token_tor);
                    venice_door_list(&client.fetch_text_models_for(api_key.as_deref()).await?, s.venice_all_tiers)
                }
                DoorRoute::Tempo => self.provider_sender(self.current_settings().token_tor).await?.list_boundless_models().await,
                DoorRoute::Surplus | DoorRoute::BoundlessX402 => {
                    let s = self.current_settings();
                    let api_key = if route == DoorRoute::Surplus { self.surplus_credentials()?.0 } else { None };
                    let sender = self.provider_sender(s.token_tor).await?;
                    Ok(SurplusClient::new(sender, fresh_64_hex_identity(), s.token_tor).for_route(route)
                        .fetch_catalog(api_key.as_deref()).await?.0)
                }
                DoorRoute::Zkapi => self.zkapi()?.list_models().await,
                DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified => {
                    Ok(crate::providers::opengradient_models_openai_json())
                }
                route if Self::is_compat_route(route) => {
                    let (s, key, transport) = self.prepare_compat(route, &fresh_64_hex_identity(), route == DoorRoute::Pearl).await?;
                    crate::providers::compat_list_models(route, &s, key.as_deref(), transport).await
                }
                DoorRoute::OrbioIncognito => {
                    let s = self.current_settings();
                    let models = self.orbio_service()
                        .list_private_models(cloak_core::SecurityProfile::PrivateCloud, s.orbio_tor).await.map_err(Self::map_orbio_err)?;
                    let data: Vec<Value> = models.into_iter().map(|m| json!({
                        "id": cloak_core::orbio::qualified_incognito_model_id(m.provider, &m.id),
                        "object": "model", "owned_by": format!("orbio-incognito:{}", m.provider.as_str()),
                    })).collect();
                    serde_json::to_vec(&json!({ "object": "list", "data": data })).map_err(|_| DoorFailure::invalid_upstream())
                }
                _ => Err(DoorFailure::invalid_upstream()),
            }
        })
    }
    fn complete<'a>(&'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move { self.complete_reserved(route, body, identity, 0).await })
    }
    fn complete_reserved<'a>(
        &'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str, reserved_micro_usd: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local.complete(route, openai_body, identity).await,
                DoorRoute::Near => {
                    let (s, via, key, model, body, client) = self.prepare_near_door(&openai_body, false).await?;
                    let res = client.ask(&model, &key, &body, via, s.proof_age_secs, s.near_require_pq, s.near_require_signature)
                        .await.map_err(|stop| unsent_stop(stop.failure, stop.sent, "near_not_sent"))?;
                    Ok(res.reply_bytes)
                }
                DoorRoute::Phala => {
                    let s = self.current_settings();
                    let via = self.proof_route(route, s.token_tor)?;
                    self.check_credentials_unlocked()?;
                    let key = self.credentials.lock().ok().and_then(|c| c.provider_api_key(route.as_str()).map(str::to_string))
                        .ok_or_else(|| DoorFailure::new(StatusCode::UNAUTHORIZED, "phala_api_key_missing", PHALA_KEY_WORDS))?;
                    let res = self.build_near_client(route).await?
                        .phala_ask(&key, &phala_door_body(&openai_body)?, via, s.proof_age_secs)
                        .await.map_err(|stop| unsent_stop(stop.failure, stop.sent, "phala_not_sent"))?;
                    Ok(res.reply_bytes)
                }
                DoorRoute::Venice => {
                    let (ans, tor) = self.open_venice_answer(&openai_body, identity, false).await?;
                    ans.whole().await.map_err(|s| venice_send_failure(s, tor))
                }
                DoorRoute::Tempo => {
                    self.check_credentials_unlocked()?;
                    let payer = self.wallet_address(WalletKind::Tempo)
                        .ok_or_else(|| DoorFailure::new(
                            StatusCode::PAYMENT_REQUIRED, "tempo_wallet_required",
                            "Boundless needs a Tempo wallet with USDC.e. Set one up in Private Cloud, then try again.",
                        ))?;
                    let body = tempo_door_body(&openai_body)?;
                    let s = self.current_settings();
                    let _lock = self.tempo_gate.lock().await;
                    let sender = self.provider_sender(s.token_tor).await?;
                    let (deposit, deposit_path) = (self.load_tempo_deposit()?, self.tempo_deposit_path.clone());
                    crate::server::check_queued_app_request()?;
                    let key = self.current_signer(WalletKind::Tempo, &payer)?;
                    sender.boundless_chat_completion(&key, deposit, &body, identity, false, move |new_state| {
                        if let Some(p) = &deposit_path {
                            write_owner_only_atomically(p, new_state).map_err(|e| e.to_string())
                        } else if !new_state.is_empty() && new_state.trim_ascii() != b"null" {
                            Err("tempo_deposit_path is not configured; refusing to acknowledge unpersisted Tempo channel deposit".into())
                        } else { Ok(()) }
                    }).await
                }
                DoorRoute::BoundlessX402 => Err(DoorFailure::boundless_unavailable()),
                DoorRoute::Surplus => {
                    let (s, api_key, model, client) = self.prepare_surplus(&openai_body, identity).await?;
                    let (writer, _payment) = self.surplus_recovery(api_key.is_none()).await?;
                    let mut signed = false;
                    let res = client.chat_completions(
                        &openai_body, model.as_deref(), s.surplus_require_zdr, s.surplus_privacy_level,
                        s.surplus_route_objective, s.surplus_min_discount_pct, s.surplus_provider_pin.as_deref(),
                        api_key.as_deref(), None,
                        s.surplus_max_turn_micro_usd.min(reserved_micro_usd),
                        s.surplus_prefer_permit2_upto, Some(&s.spend_policy),
                        |guard| { signed = true; if let Some(w) = &writer { w(Some(guard))?; } Ok(()) },
                    ).await?;
                    if signed && let Some(w) = &writer && let Err(err) = w(None) {
                        eprintln!("Could not clear pending x402 payment after settlement: {err}");
                    }
                    Ok(res.body)
                }
                DoorRoute::Zkapi => self.zkapi()?.chat_completion(&openai_body, identity, std::future::pending()).await,
                DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified => {
                    let s = self.current_settings();
                    let body: Value = serde_json::from_slice(&openai_body)
                        .map_err(|_| DoorFailure::unreadable_request("OpenGradient request must be JSON"))?;
                    // Cloak Incognito server owns the authoritative SpendLedger reservation; pass None to avoid double-booking.
                    let svc = self.opengradient_service();
                    let res = if route == DoorRoute::OpenGradientPrivate {
                        svc.run_private_ohttp(s.security_profile, &body, s.token_tor, &s.spend_policy, None).await
                    } else {
                        self.check_credentials_unlocked()?;
                        let (addr, key) = self.wallet_pair(WalletKind::OpenGradient).ok_or_else(|| DoorFailure::new(
                            StatusCode::PAYMENT_REQUIRED, "opengradient_wallet_missing",
                            "Create an isolated OpenGradient Base wallet in Cloud AI → OpenGradient first.",
                        ))?;
                        svc.run_verified_x402(s.security_profile, &body, &key, &addr, None, s.token_tor, &s.spend_policy, None).await
                    }.map_err(crate::providers::map_opengradient_error)?;
                    serde_json::to_vec(&res.body).map_err(|_| DoorFailure::invalid_upstream())
                }
                route if Self::is_compat_route(route) => {
                    let (s, key, transport) = self.prepare_compat(route, identity, route != DoorRoute::Antseed).await?;
                    crate::providers::compat_complete(route, &s, &key.unwrap_or_default(), &openai_body, transport).await
                }
                DoorRoute::OrbioIncognito => {
                    let (provider, model, prompt, max_tokens) = crate::providers::parse_incognito_door_request(&openai_body)?;
                    let s = self.current_settings();
                    let req = cloak_core::OrbioPrivateTextRequest {
                        provider, model, prompt, max_tokens, via_tor: s.orbio_tor, estimated_cost_micro_usd: None,
                        operation_id: None, grant_id: None, caller: cloak_core::GrantCaller::NativeChat,
                    };
                    // DoorState already authorizes and settles the canonical SpendLedger for this HTTP turn.
                    let res = self.orbio_service().run_private_text_with_sink(
                        cloak_core::SecurityProfile::PrivateCloud, &req, &s.spend_policy,
                        &cloak_core::orbio::NoopOrbioSpendSink, |_| {},
                    ).await.map_err(Self::map_orbio_err)?;
                    let (pt, ct) = (res.receipt.prompt_tokens.unwrap_or(0), res.receipt.completion_tokens.unwrap_or(0));
                    serde_json::to_vec(&json!({
                        "id": format!("orbio-incognito-{}", res.operation_id), "object": "chat.completion",
                        "created": chrono::Utc::now().timestamp(),
                        "model": cloak_core::orbio::qualified_incognito_model_id(res.provider, &res.model),
                        "choices": [{ "index": 0, "message": { "role": "assistant", "content": res.text }, "finish_reason": "stop" }],
                        "usage": { "prompt_tokens": pt, "completion_tokens": ct, "total_tokens": pt + ct },
                        "x_cloak_orbio_receipt": res.receipt,
                    })).map_err(|_| DoorFailure::invalid_upstream())
                }
                _ => Err(DoorFailure::invalid_upstream()),
            }
        })
    }
    fn complete_stream<'a>(
        &'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str, map: Option<cloak_core::RedactionMap>,
    ) -> BoxFuture<'a, Result<tokio::sync::mpsc::Receiver<crate::provider_stream::StreamEvent>, DoorFailure>> {
        Box::pin(async move { self.complete_stream_reserved(route, body, identity, map, 0).await })
    }
    fn complete_stream_reserved<'a>(
        &'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str,
        redaction_map: Option<cloak_core::RedactionMap>, reserved_micro_usd: u64,
    ) -> BoxFuture<'a, Result<tokio::sync::mpsc::Receiver<crate::provider_stream::StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local.complete_stream(route, openai_body, identity, redaction_map).await,
                DoorRoute::Near => {
                    if self.current_settings().near_require_signature {
                        // Withhold unsigned/unverified tokens until `/v1/signature/{id}` succeeds.
                        let raw = self.complete(route, openai_body, identity).await?;
                        return crate::provider_stream::completion_stream(raw, route.destination_host(), None, redaction_map);
                    }
                    let (s, via, key, model, body, client) = self.prepare_near_door(&openai_body, true).await?;
                    let handle = client.ask_stream(&model, &key, &body, via, s.proof_age_secs, s.near_require_pq, false, redaction_map)
                        .await.map_err(|stop| unsent_stop(stop.failure, stop.sent, "near_not_sent"))?;
                    Ok(handle.rx)
                }
                DoorRoute::Venice => {
                    let model = json_model_field(&openai_body);
                    let (ans, tor) = self.open_venice_answer(&openai_body, identity, true).await?;
                    if is_json_answer(&ans) {
                        let body = ans.whole().await.map_err(|s| venice_send_failure(s, tor))?;
                        return crate::provider_stream::completion_stream(body, DoorRoute::Venice.destination_host(), model, redaction_map);
                    }
                    Ok(spawn_sender_sse_stream(
                        ans, DoorRoute::Venice.destination_host(), model, redaction_map, tor, "venice_stream_failed", |_| {},
                    ))
                }
                DoorRoute::BoundlessX402 => Err(DoorFailure::boundless_unavailable()),
                DoorRoute::Surplus => {
                    let (s, api_key, model, client) = self.prepare_surplus(&openai_body, identity).await?;
                    let (writer, payment) = self.surplus_recovery(api_key.is_none()).await?;
                    let gate_slot = Arc::new(Mutex::new(payment));
                    let (w_settle, signed) = (writer.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
                    let (s_sign, s_settle, gate_settle) = (Arc::clone(&signed), Arc::clone(&signed), Arc::clone(&gate_slot));
                    let handle = client.chat_completions_stream(
                        &openai_body, model.as_deref(), s.surplus_require_zdr, s.surplus_privacy_level,
                        s.surplus_route_objective, s.surplus_min_discount_pct, s.surplus_provider_pin.as_deref(),
                        api_key.as_deref(), None,
                        s.surplus_max_turn_micro_usd.min(reserved_micro_usd),
                        s.surplus_prefer_permit2_upto, Some(&s.spend_policy), redaction_map,
                        |guard| {
                            if let Some(w) = &writer { w(Some(guard))?; }
                            s_sign.store(true, std::sync::atomic::Ordering::SeqCst);
                            Ok(())
                        },
                        move |ok| {
                            if ok && s_settle.load(std::sync::atomic::Ordering::SeqCst)
                                && let Some(w) = &w_settle && let Err(e) = w(None)
                            { eprintln!("SurplusPaymentGuard failed to clear after streamed turn: {e}"); }
                            if let Ok(mut g) = gate_settle.lock() { let _ = g.take(); }
                        },
                    ).await?;
                    if !signed.load(std::sync::atomic::Ordering::SeqCst)
                        && let Ok(mut g) = gate_slot.lock() { let _ = g.take(); }
                    Ok(handle.rx)
                }
                route if Self::is_compat_route(route) => {
                    let (s, key, transport) = self.prepare_compat(route, identity, route != DoorRoute::Antseed).await?;
                    crate::providers::compat_stream(route, &s, &key.unwrap_or_default(), openai_body, redaction_map, transport).await
                }
                _ => {
                    let model = (route == DoorRoute::Tempo).then(|| json_model_field(&openai_body)).flatten();
                    let raw = self.complete(route, openai_body, identity).await?;
                    crate::provider_stream::completion_stream(raw, route.destination_host(), model, redaction_map)
                }
            }
        })
    }
    fn warm_transport<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            use DoorRoute as R;
            let s = self.current_settings();
            match route {
                R::Near | R::Phala => {
                    let tor = Self::route_uses_tor(route, &s);
                    if self.proof_route(route, tor).is_ok()
                        && let Ok(client) = self.build_near_client(route).await
                    {
                        let _ = client.warm_helper(route).await;
                    }
                }
                R::Venice | R::Tempo | R::Surplus | R::BoundlessX402 | R::PrimeInference
                | R::BoundlessKey | R::OpenRouter | R::Engy | R::DeepInfra | R::AkashMl | R::Dolphin
                | R::Fireworks | R::Lutheos | R::Morph | R::Malibu | R::Chutes | R::OrbioGateway
                | R::Pearl | R::Gray => {
                    let _ = self.provider_sender(Self::route_uses_tor(route, &s)).await;
                }
                R::Blackthorn
                    if s.blackthorn_connection_mode == cloak_core::BlackthornConnectionMode::DirectCvm =>
                {
                    let _ = self.provider_sender(s.blackthorn_tor).await;
                }
                R::Local | R::Blackthorn | R::Zkapi | R::Antseed | R::Fluence | R::OffRouter
                | R::OrbioIncognito | R::OpenGradientPrivate | R::OpenGradientVerified => {}
            }
        })
    }
    fn teardown_cloud_transports(&self) { self.drop_spawned_sender(); }
    fn embeddings<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.local.embeddings(route, openai_body)
    }
}
#[cfg(test)]
mod tests { use super::*;
    use crate::sender::{SENDER_FRAME_ANSWER, SENDER_FRAME_HEAD, SENDER_FRAME_PIECE, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame, write_wire_frame};
    use crate::zkapi::{PAY_FRAME_ANSWER, PayAnswerPayload, PayConnection, read_pay_frame, write_pay_frame}; use cloak_core::SecretStore;
    use std::sync::atomic::{AtomicUsize, Ordering}; type VeniceReply = (u16, String);
    fn fake_sender(name: &'static str, venice: impl Fn(&Value) -> VeniceReply + Send + 'static) -> (SocketAddr, Arc<Mutex<Vec<Value>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap(); let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked); std::thread::spawn(move || { for mut s in l.incoming().flatten() { let _ = write_wire_frame(&mut s, SENDER_FRAME_TURN, &[]);
                let Ok(Some((SENDER_FRAME_REQUEST, p))) = read_wire_frame(&mut s) else { continue; }; let req: Value = serde_json::from_slice(&p).unwrap();
                kept.lock().unwrap().push(req.clone()); let ans = match req["op"].as_str() { Some("venice") => { let (st, body) = venice(&req);
                        let _ = write_wire_frame(&mut s, SENDER_FRAME_HEAD, json!({"status": st, "headers": {}}).to_string().as_bytes());
                        let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, body.as_bytes()); json!({"ok": {}}) } Some("venice_sign") => json!({"ok": {"signature": "0xsig"}}),
                    Some("models") => json!({"ok": {"models": {"object": "list", "data": [{"id": name}]}}}),
                    Some("send") => json!({"ok": {"completion": "{\"id\":\"mpp-1\",\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"tempo live\"}}]}"}}),
                    _ => json!({"stop": {"code": "failed", "detail": "unexpected"}}), }; let _ = write_wire_frame(&mut s, SENDER_FRAME_ANSWER, ans.to_string().as_bytes()); } });
        (addr, asked) }
    fn counted(addr: SocketAddr, opened: &Arc<AtomicUsize>) -> Arc<SenderSidecarClient> { let o = Arc::clone(opened); Arc::new(SenderSidecarClient::with_opener(Arc::new(move || {
            o.fetch_add(1, Ordering::SeqCst); let s = std::net::TcpStream::connect(addr).map_err(|_| cloak_stopped())?; let p = s.try_clone().map_err(|_| cloak_stopped())?;
            Ok(PayConnection { stream: Box::new(s), hang_up: Box::new(move || { let _ = p.shutdown(std::net::Shutdown::Both); }) }) }))) }
    fn venice_named(name: &'static str) -> impl Fn(&Value) -> VeniceReply + Send + 'static { move |req| if req["url"].as_str().unwrap_or("").ends_with("models?type=text") {
            (200, json!({"data": [{"id": name, "type": "text", "model_spec": {"name": name, "privacy": "private", "offline": false, "availableContextTokens": 32768, "capabilities": {"supportsTeeAttestation": false}, "pricing": {"input": {"usd": 0.5}, "output": {"usd": 2.0}}}}]}).to_string())
        } else { (200, json!({"choices": [{"message": {"role": "assistant", "content": name}}]}).to_string()) } }
    #[test]
    fn parses_near_helper_protocol_answers_and_hybrid_pqc() {
        let passed = json!({"answer": "passed", "sent": false, "proof": {"passed_at": 1764630000u64, "model_servers": 3, "gpus": 8, "model_key": "aa".repeat(32), "gateway_tls_key_sha256": "bb".repeat(32), "tls_protocol": "TLS 1.3", "tls_key_exchange": "X25519MLKEM768"}});
        let proof = parse_near_check_answer(&passed, false).unwrap(); assert!(proof.hybrid_pqc && proof.summary().contains("PQ-TLS"));
        let replied = json!({"answer": "replied", "sent": true, "proof": passed["proof"], "reply": {"id": "chatcmpl-1"}, "signature": {"status": "verified", "kind": "provider_tee", "chat_id": "chatcmpl-1", "signing_algo": "ed25519", "signing_address": "0xabc", "request_hash": "11", "response_hash": "22"}});
        assert!(matches!(parse_near_ask_answer(&replied, false).unwrap().signature, NearResponseSignature::Verified { kind: NearSigner::ModelServer, .. }));
        let tampered = json!({"answer": "stopped", "sent": true, "stop": "reply", "text": "the reply was refused: response signature failed verification: wrong"});
        assert_eq!(parse_near_ask_answer(&tampered, false).unwrap_err().signature_block, Some(NearSignatureBlock::Invalid));
        let stopped = json!({"answer": "stopped", "sent": false, "stop": "refused", "text": "MRTD mismatch"});
        assert_eq!(parse_near_check_answer(&stopped, false).unwrap_err().code, "attestation_failed"); }
    #[test]
    fn phala_helper_answers_need_a_receipt_and_every_stop_names_phala() {
        let proof = json!({"passed_at": 1764630000u64, "keyset_digest": format!("sha256:{}", "cc".repeat(32)), "not_after": 1764633600u64, "tls_key_sha256": "dd".repeat(32),
            "app_id": "ee".repeat(20), "compose_sha256": "ff".repeat(32), "repo_url": "https://example.invalid/gateway", "repo_commit": "be2eb41".repeat(5), "tls_key_exchange": "X25519MLKEM768"});
        let checked = parse_phala_check_answer(&json!({"answer": "passed", "sent": false, "proof": proof}), false).unwrap();
        assert!(checked.hybrid_pqc && checked.summary().contains("code be2eb41 ") && checked.not_after == 1764633600);
        let receipt = json!({"id": "rcpt-1", "served_at": 1764630001u64, "key_id": "k1", "request_sha256": "11".repeat(32), "response_sha256": "22".repeat(32),
            "upstream": [{"session_id": "33", "model_id": DEFAULT_PHALA_MODEL, "host": "host-1", "tee_source": "gateway"}]});
        let replied = json!({"answer": "replied", "sent": true, "proof": proof, "reply": {"id": "chatcmpl-1"}, "receipt": receipt});
        let done = parse_phala_ask_answer(&replied, false).unwrap(); assert_eq!(done.receipt.upstream[0].model_id, DEFAULT_PHALA_MODEL);
        assert_eq!(serde_json::to_value(&done.receipt).unwrap()["upstream"][0]["teeSource"], "gateway");
        for bad in [json!(null), json!({"id": "rcpt-1"})] { let mut r = replied.clone(); r["receipt"] = bad;
            let stop = parse_phala_ask_answer(&r, false).unwrap_err(); assert_eq!((stop.failure.code, stop.sent), ("phala_receipt_failed", true)); }
        let mut no_receipt = replied.clone(); no_receipt.as_object_mut().unwrap().remove("receipt");
        assert_eq!(parse_phala_ask_answer(&no_receipt, false).unwrap_err().failure.code, "phala_receipt_failed");
        for (step, code_num, sent, tor, want) in [("line", None, false, false, "invalid_request_error"), ("request", None, false, false, "invalid_request_error"),
            ("fetch", None, false, true, "phala_unreachable"), ("refused", None, false, false, "attestation_failed"), ("connect", None, false, false, "phala_unreachable"),
            ("pin", None, false, false, "attestation_failed"), ("send", None, true, true, "phala_failed"), ("status", Some(401), true, false, "phala_unauthorized"),
            ("status", Some(402), true, false, "insufficient_funds"),
            ("status", Some(412), true, false, "phala_pinned_instance_invalid"),
            ("status", Some(503), true, false, "phala_no_verified_host"),
            ("status", Some(403), true, true, "phala_upstream_error"), ("reply", None, true, false, "phala_failed"), ("receipt", None, true, false, "phala_receipt_failed")] {
            let stopped = json!({"answer": "stopped", "sent": sent, "stop": step, "code": code_num, "text": "x"}); let stop = parse_phala_ask_answer(&stopped, tor).unwrap_err();
            assert_eq!((stop.failure.code, stop.sent), (want, sent), "{step} {code_num:?}"); assert!(!stop.failure.message.contains("NEAR"), "{step}: {}", stop.failure.message); }
        assert_eq!(parse_near_ask_answer(&json!({"answer": "stopped", "sent": true, "stop": "status", "code": 503, "text": "x"}), false).unwrap_err().failure.code, "near_upstream_error");
        assert_eq!(parse_phala_models_answer(&json!({"answer": "models", "sent": false, "models": {"data": []}}), false).unwrap(), br#"{"data":[]}"#);
        let line = NearRoute::Tor(SocketAddr::from(([127, 0, 0, 1], 19050))).line();
        assert!(line["service_identity"].as_str().is_some_and(|i| i.len() == 16) && line["intel_identity"].is_string());
        assert_eq!(serde_json::from_slice::<Value>(&phala_door_body(br#"{"model":"cloak-local","messages":[]}"#).unwrap()).unwrap()["model"], DEFAULT_PHALA_MODEL); }
    #[test]
    fn the_door_lists_venices_private_models_with_their_prices() {
        let spec = |priv_: &str, tee: bool, off: bool, i: f64, o: f64| json!({"name": "M", "privacy": priv_, "offline": off, "availableContextTokens": 131_072, "capabilities": {"supportsTeeAttestation": tee}, "pricing": {"input": {"usd": i}, "output": {"usd": o}}});
        let mut remap = spec("private", false, false, 0.7, 2.8); remap["deprecation"] = json!({"autoRemap": true}); let v = json!({"object": "list", "data": [
            {"id": "priv", "type": "text", "model_spec": spec("private", false, false, 0.5, 2.0)},
            {"id": "tee", "type": "text", "model_spec": spec("anonymized", true, false, 0.45, 3.6)},
            {"id": "anon", "type": "text", "model_spec": spec("anonymized", false, false, 3.6, 18.0)},
            {"id": "off", "type": "text", "model_spec": spec("private", false, true, 0.4, 1.6)}, {"id": "remap", "type": "text", "model_spec": remap},]});
        let ids = |b: &[u8]| serde_json::from_slice::<Value>(b).unwrap()["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let list = venice_door_list(v.to_string().as_bytes(), false).unwrap(); assert_eq!(ids(&list), ["priv", "tee"]);
        assert_eq!(ids(&venice_door_list(v.to_string().as_bytes(), true).unwrap()), ["priv", "tee", "anon"]); let p = crate::hold::Pricing::in_list(&list, "priv");
        assert_eq!(crate::hold::charge(br#"{"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#, p, 50_000), 1_500);
        assert_eq!(venice_door_list(b"<html>", false).unwrap_err().code, "invalid_upstream_response"); }
    #[tokio::test]
    async fn venice_key_wallet_and_failure_semantics() { let (addr, asked) = fake_sender("h", |req| match req["headers"]["sign-in-with-x"].as_str() {
            Some("unfunded") => (402, "{}".into()), Some("turned-down") => (402, r#"{"authOptions":["x402"]}"#.into()),
            _ if req["url"].as_str().unwrap_or("").ends_with("/models") => {
                if req["headers"]["authorization"] == "Bearer venice-key" { (200, json!({"object": "list", "data": [{"id": "llama"}]}).to_string()) } else { (401, "{}".into()) } }
            _ => (200, "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into()), });
        let client = VeniceClient::new(Arc::new(SenderSidecarClient::connect_tcp(addr).unwrap()), fresh_64_hex_identity(), false);
        assert_eq!(client.fetch_models("venice-key").await.unwrap().model_ids, ["llama"]);
        assert_eq!(client.fetch_models("bad").await.unwrap_err().status, StatusCode::UNAUTHORIZED);
        assert_eq!(client.fetch_models("  ").await.unwrap_err().code, "venice_api_key_missing"); let body = br#"{"model":"m","messages":[],"stream":true}"#;
        assert_eq!(client.stream_chat_completions("venice-key", "m", body, |_| {}).await.unwrap().text, "hi");
        assert_eq!(client.stream_wallet_chat_completions("signed", "m", body, |_| {}).await.unwrap().text, "hi");
        assert_eq!(client.stream_wallet_chat_completions("unfunded", "m", body, |_| {}).await.unwrap_err().kind, VeniceStopKind::NoBalance);
        assert_eq!(client.stream_wallet_chat_completions("turned-down", "m", body, |_| {}).await.unwrap_err().kind, VeniceStopKind::SignIn);
        assert!(!asked.lock().unwrap().is_empty()); let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let closed_addr = closed.local_addr().unwrap(); drop(closed);
        let err = VeniceClient::new(Arc::new(SenderSidecarClient::connect_tcp(closed_addr).unwrap()), fresh_64_hex_identity(), true)
            .chat_completions("k", b"{}").await.unwrap_err(); assert_eq!(err.code, "venice_unavailable"); assert!(crate::hold::nothing_charged(&err)); }
    #[tokio::test]
    async fn composite_adapter_routes_boundless_venice_zkapi_and_pay_with() { let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(dir.path().join("creds.sealed"), SecretStore::new(dir.path())).unwrap();
        creds.create_wallet(WalletKind::Tempo, "Tempo").unwrap(); creds.set_venice_api_key(Some("venice-key".into())).unwrap(); let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings { venice_pays: VenicePays::Key, ..Default::default() }));
        let (vm_o, h_o, h_starts) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (vm_addr, _) = fake_sender("vm", venice_named("vm")); let (h_addr, h_asked) = fake_sender("helper", venice_named("helper")); let h_client = counted(h_addr, &h_o);
        let hs = Arc::clone(&h_starts); let pay_l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let pay_addr = pay_l.local_addr().unwrap(); std::thread::spawn(move || {
            for mut s in pay_l.incoming().flatten() { if let Ok(Some((k, _))) = read_pay_frame(&mut s) {
                    let body = if k == b'C' { r#"{"object":"list","data":[{"id":"zk-m"}]}"#.into() } else { r#"{"id":"zk-1","choices":[{"message":{"role":"assistant","content":"zkapi live"}}]}"#.into() };
                    let _ = write_pay_frame(&mut s, PAY_FRAME_ANSWER, &serde_json::to_vec(&PayAnswerPayload { status: 200, body }).unwrap()); } } });
        let adapter = CompositeUpstreamAdapter::new(Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()), Arc::clone(&creds), Arc::clone(&settings))
            .with_helper_sender(Arc::new(move || { hs.fetch_add(1, Ordering::SeqCst); let c = Arc::clone(&h_client); Box::pin(async move { Ok(c) }) }))
            .with_tempo_deposit_path(Some(dir.path().join("tempo-deposit.json"))).with_zkapi_client(Some(Arc::new(ZkApiClient::connect_tcp(pay_addr).unwrap())));
        let ask = || br#"{"model":"m","messages":[]}"#.to_vec(); let id = fresh_64_hex_identity();
        assert_eq!(adapter.list_models(DoorRoute::Tempo).await.unwrap_err().code, "cloak_stopped");
        assert_eq!(adapter.list_models(DoorRoute::Venice).await.unwrap_err().code, "cloak_stopped"); adapter.set_vm_sender_client(Some(counted(vm_addr, &vm_o)));
        assert!(String::from_utf8_lossy(&adapter.list_models(DoorRoute::Tempo).await.unwrap()).contains("\"vm\""));
        assert!(String::from_utf8_lossy(&adapter.complete(DoorRoute::Tempo, ask(), &id).await.unwrap()).contains("tempo live"));
        assert!(String::from_utf8_lossy(&adapter.complete(DoorRoute::Venice, ask(), &id).await.unwrap()).contains("\"vm\""));
        assert!(String::from_utf8_lossy(&adapter.complete(DoorRoute::Zkapi, ask(), &id).await.unwrap()).contains("zkapi live")); settings.lock().unwrap().token_tor = false;
        assert!(String::from_utf8_lossy(&adapter.complete(DoorRoute::Venice, ask(), &id).await.unwrap()).contains("\"helper\"")); assert_eq!(h_starts.load(Ordering::SeqCst), 1);
        settings.lock().unwrap().venice_pays = VenicePays::Wallet; assert_eq!(adapter.complete(DoorRoute::Venice, ask(), &id).await.unwrap_err().code, "venice_wallet_required");
        creds.lock().unwrap().create_wallet(WalletKind::Venice, "Venice").unwrap();
        assert!(String::from_utf8_lossy(&adapter.complete(DoorRoute::Venice, ask(), &id).await.unwrap()).contains("\"helper\""));
        assert!(h_asked.lock().unwrap().iter().any(|r| r["op"] == "venice_sign")); }
    #[cfg(unix)]
    static NEAR_HELPER_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[cfg(unix)]
    #[tokio::test]
    async fn near_and_phala_share_the_helper_subprocess_and_tor_gate() {
        let _guard = NEAR_HELPER_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt; let dir = tempfile::tempdir().unwrap();
        let mock = dir.path().join("mock-cloak-near");
        std::fs::write(&mock, concat!("#!/bin/sh\nn=0\nwhile IFS= read -r line; do\nn=$((n+1))\ncase \"$line\" in\n", "  *'\"request\":\"phala_models\"'*) printf '{\"answer\":\"models\",\"sent\":false,\"models\":{\"object\":\"list\",\"data\":[{\"id\":\"qwen/qwen3.8-27b\"}]}}\\n' ;;\n  *'\"request\":\"phala_check\"'*) printf '{\"answer\":\"passed\",\"sent\":false,\"proof\":{\"passed_at\":1764630000,\"keyset_digest\":\"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\",\"not_after\":1764633600,\"tls_key_sha256\":\"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\",\"app_id\":\"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\",\"compose_sha256\":\"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\",\"repo_url\":\"https://example.invalid/gateway\",\"repo_commit\":\"be2eb41be2eb41be2eb41be2eb41be2eb41be2eb\",\"tls_protocol\":\"TLS 1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"}}\\n' ;;\n  *'\"request\":\"phala_ask\"'*) case \"$line\" in\n    *'\"key\":\"no-receipt\"'*) printf '{\"answer\":\"replied\",\"sent\":true,\"proof\":{\"passed_at\":1764630000,\"keyset_digest\":\"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\",\"not_after\":1764633600,\"tls_key_sha256\":\"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\",\"app_id\":\"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\",\"compose_sha256\":\"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\",\"repo_url\":\"https://example.invalid/gateway\",\"repo_commit\":\"be2eb41be2eb41be2eb41be2eb41be2eb41be2eb\",\"tls_protocol\":\"TLS 1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"},\"reply\":{\"id\":\"chatcmpl-2\",\"choices\":[{\"index\":0,\"finish_reason\":\"stop\",\"message\":{\"role\":\"assistant\",\"content\":\"Phala reply\"}}]}}\\n' ;;\n    *'\"model\":\"qwen/qwen3.8-27b\"'*) printf '{\"answer\":\"replied\",\"sent\":true,\"proof\":{\"passed_at\":1764630000,\"keyset_digest\":\"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\",\"not_after\":1764633600,\"tls_key_sha256\":\"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\",\"app_id\":\"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\",\"compose_sha256\":\"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\",\"repo_url\":\"https://example.invalid/gateway\",\"repo_commit\":\"be2eb41be2eb41be2eb41be2eb41be2eb41be2eb\",\"tls_protocol\":\"TLS 1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"},\"reply\":{\"id\":\"chatcmpl-2\",\"choices\":[{\"index\":0,\"finish_reason\":\"stop\",\"message\":{\"role\":\"assistant\",\"content\":\"Phala reply\"}}]},\"receipt\":{\"id\":\"rcpt-1\",\"served_at\":1764630001,\"key_id\":\"k1\",\"request_sha256\":\"1111111111111111111111111111111111111111111111111111111111111111\",\"response_sha256\":\"2222222222222222222222222222222222222222222222222222222222222222\",\"upstream\":[{\"session_id\":\"33\",\"model_id\":\"qwen/qwen3.8-27b\",\"host\":\"host-1\",\"tee_source\":\"gateway\"}]}}\\n' ;;\n    *) printf '{\"answer\":\"stopped\",\"sent\":false,\"stop\":\"connect\",\"text\":\"refused\"}\\n' ;;\n  esac ;;\n", "  *'\"request\":\"check\"'*) printf '{\"answer\":\"passed\",\"sent\":false,\"proof\":{\"passed_at\":1764630000,\"model_servers\":2,\"gpus\":4,\"model_key\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"gateway_tls_key_sha256\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"tls_protocol\":\"TLS 1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"}}\\n' ;;\n  *'\"request\":\"ask\"'*) printf '{\"answer\":\"replied\",\"sent\":true,\"proof\":{\"passed_at\":1764630000,\"model_servers\":2,\"gpus\":4,\"model_key\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"gateway_tls_key_sha256\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"tls_protocol\":\"TLS 1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"},\"reply\":{\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"finish_reason\":\"stop\",\"message\":{\"role\":\"assistant\",\"content\":\"Attested reply\"}}]},\"signature\":{\"status\":\"verified\",\"kind\":\"provider_tee\",\"chat_id\":\"chatcmpl-1\",\"signing_algo\":\"ed25519\",\"signing_address\":\"0x123\",\"request_hash\":\"11\",\"response_hash\":\"22\"}}\\n' ;;\n  *) printf '{\"answer\":\"models\",\"sent\":false,\"models\":{\"object\":\"list\",\"data\":[{\"id\":\"Qwen/Qwen3.8-27B\"},{\"id\":\"line-%s\"}]}}\\n' \"$n\" ;;\nesac\ndone\n")).unwrap();
        std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o755)).unwrap(); let client = NearSidecarClient::new(&mock);
        assert!(String::from_utf8_lossy(&client.models(NearRoute::Direct, false).await.unwrap()).contains("Qwen/Qwen3.8-27B"));
        assert_eq!(client.check("Qwen/Qwen3.8-27B", NearRoute::Direct, 600, false).await.unwrap().gpus, 4);
        let res = client.ask("Qwen/Qwen3.8-27B", "k", br#"{"model":"Qwen/Qwen3.8-27B","messages":[]}"#, NearRoute::Direct, 600, false, true).await.unwrap();
        assert!(String::from_utf8_lossy(&res.reply_bytes).contains("Attested reply"));
        assert!(String::from_utf8_lossy(&client.models(NearRoute::Direct, false).await.unwrap()).contains("line-4")); let socks = SocketAddr::from(([127, 0, 0, 1], 19050));
        assert_eq!(NearRoute::pick(true, None), None); assert_eq!(NearRoute::pick(true, Some(socks)), Some(NearRoute::Tor(socks)));
        assert_eq!(NearRoute::pick(false, None), Some(NearRoute::Direct));
        // Phala goes through the same helper process: models, check, and an ask whose signed receipt is required.
        assert!(String::from_utf8_lossy(&client.phala_models(NearRoute::Direct).await.unwrap()).contains(DEFAULT_PHALA_MODEL));
        assert!(client.phala_check(NearRoute::Direct, 0).await.unwrap().summary().contains("be2eb41"));
        let stop = client.phala_ask("no-receipt", br#"{"model":"qwen/qwen3.8-27b","messages":[]}"#, NearRoute::Direct, 600).await.unwrap_err();
        assert_eq!((stop.failure.code, stop.sent), ("phala_receipt_failed", true));
        let creds = EncryptedCredentialStore::open(dir.path().join("creds.sealed"), SecretStore::new(dir.path())).unwrap(); let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings { token_tor: false, ..Default::default() })); let source = mock.clone();
        let adapter = CompositeUpstreamAdapter::new(Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()), Arc::clone(&creds), Arc::clone(&settings))
            .with_near_client(Arc::new(move |_| { let m = source.clone(); Box::pin(async move { Ok(NearSidecarClient::new(m)) }) }));
        let id = fresh_64_hex_identity(); assert!(String::from_utf8_lossy(&adapter.list_models(DoorRoute::Phala).await.unwrap()).contains(DEFAULT_PHALA_MODEL));
        assert_eq!(adapter.complete(DoorRoute::Phala, br#"{"messages":[]}"#.to_vec(), &id).await.unwrap_err().code, "phala_api_key_missing");
        creds.lock().unwrap().set_provider_api_key("phala", Some("phala-key".into())).unwrap();
        assert!(String::from_utf8_lossy(&adapter.complete(DoorRoute::Phala, br#"{"model":"cloak-local","messages":[]}"#.to_vec(), &id).await.unwrap()).contains("Phala reply"));
        let unsent = adapter.complete(DoorRoute::Phala, br#"{"model":"other","messages":[]}"#.to_vec(), &id).await.unwrap_err();
        assert!(unsent.code == "phala_not_sent" && crate::hold::nothing_charged(&unsent));
        settings.lock().unwrap().token_tor = true; assert_eq!(adapter.complete(DoorRoute::Phala, br#"{"messages":[]}"#.to_vec(), &id).await.unwrap_err().code, "tor_not_running");
        let gone = NearSidecarClient::new(dir.path().join("missing")).phala_models(NearRoute::Direct).await.unwrap_err();
        assert!(gone.message.contains("Phala helper") && !gone.message.contains("NEAR"));
        shutdown_near_helper();
        assert!(ACTIVE_NEAR_HELPER_PIDS.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn near_ask_stream_emits_live_restored_text_keeps_tool_calls_masked_and_returns_proof_signature() {
        let _guard = NEAR_HELPER_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mock = dir.path().join("mock-cloak-near-stream");
        std::fs::write(&mock, concat!(
            "#!/bin/sh\nwhile IFS= read -r line; do\ncase \"$line\" in\n",
            "  *'\"request\":\"ask_stream\"'*)\n",
            "    printf '{\"answer\":\"chunk\",\"chunk\":{\"id\":\"chatcmpl-s1\",\"object\":\"chat.completion.chunk\",\"model\":\"Qwen/Qwen3.8-27B\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi [EM\"},\"finish_reason\":null}]}}\\n'\n",
            "    printf '{\"answer\":\"chunk\",\"chunk\":{\"id\":\"chatcmpl-s1\",\"object\":\"chat.completion.chunk\",\"model\":\"Qwen/Qwen3.8-27B\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"AIL_1]!\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"send\",\"arguments\":\"{\\\\\"to\\\\\":\\\\\"[EMAIL_1]\\\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}}\\n'\n",
            "    printf '{\"answer\":\"chunk\",\"chunk\":{\"id\":\"chatcmpl-s1\",\"object\":\"chat.completion.chunk\",\"model\":\"Qwen/Qwen3.8-27B\",\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4,\"total_tokens\":16}}}\\n'\n",
            "    printf '{\"answer\":\"replied\",\"sent\":true,\"proof\":{\"passed_at\":1764630000,\"model_servers\":2,\"gpus\":4,\"model_key\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"gateway_tls_key_sha256\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"tls_protocol\":\"TLS 1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"},\"chunk_count\":3,\"signature\":{\"status\":\"verified\",\"kind\":\"provider_tee\",\"chat_id\":\"chatcmpl-s1\",\"signing_algo\":\"ed25519\",\"signing_address\":\"aa\",\"request_hash\":\"11\",\"response_hash\":\"22\"}}\\n'\n",
            "    ;;\n",
            "  *) printf '{\"answer\":\"stopped\",\"sent\":false,\"stop\":\"request\",\"text\":\"unexpected\"}\\n' ;;\n",
            "esac\ndone\n",
        )).unwrap();
        std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o755)).unwrap();
        let client = NearSidecarClient::new(&mock);
        let mut map = cloak_core::RedactionMap::new();
        let _ = map.mask("Email alice@example.com", &[]);
        let mut handle = client.ask_stream(
            "Qwen/Qwen3.8-27B", "sk-test", br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}],"stream":false}"#,
            NearRoute::Direct, 600, false, false, Some(map),
        ).await.unwrap();
        let (mut text, mut tool_args, mut completed) = (String::new(), String::new(), false);
        while let Some(ev) = handle.rx.recv().await {
            match ev {
                crate::provider_stream::StreamEvent::TextDelta { text: t } => text.push_str(&t),
                crate::provider_stream::StreamEvent::Completed { tool_calls, usage, .. } => {
                    completed = true;
                    assert_eq!(usage.as_ref().and_then(|u| u.prompt_tokens), Some(12));
                    tool_args = tool_calls[0].arguments.clone();
                }
                _ => {}
            }
        }
        assert!(completed);
        assert_eq!(text, "Hi alice@example.com!");
        assert_eq!(tool_args, "{\"to\":\"[EMAIL_1]\"}");
        let meta = handle.outcome.await.unwrap().unwrap();
        assert_eq!(meta.chunk_count, 3);
        assert_eq!(meta.proof.gpus, 4);
        assert!(matches!(meta.signature, NearResponseSignature::Verified { kind: NearSigner::ModelServer, .. }));
        shutdown_near_helper();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn near_ask_stream_withholds_all_tokens_when_require_signature_fails() {
        let _guard = NEAR_HELPER_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mock = dir.path().join("mock-cloak-near-sig-fail");
        std::fs::write(&mock, concat!(
            "#!/bin/sh\nwhile IFS= read -r line; do\n",
            "  printf '{\"answer\":\"chunk\",\"chunk\":{\"id\":\"chatcmpl-bad\",\"object\":\"chat.completion.chunk\",\"model\":\"Qwen/Qwen3.8-27B\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"LEAKED\"},\"finish_reason\":\"stop\"}]}}\\n'\n",
            "  printf '{\"answer\":\"stopped\",\"sent\":true,\"stop\":\"reply\",\"text\":\"the reply was refused: response signature failed verification: bad sig\"}\\n'\n",
            "done\n",
        )).unwrap();
        std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o755)).unwrap();
        let client = NearSidecarClient::new(&mock);
        let mut handle = client.ask_stream(
            "Qwen/Qwen3.8-27B", "sk-test", br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}]}"#,
            NearRoute::Direct, 600, false, true, None,
        ).await.unwrap();
        let (mut saw_text, mut saw_failed) = (false, false);
        while let Some(ev) = handle.rx.recv().await {
            match ev {
                crate::provider_stream::StreamEvent::TextDelta { .. } => saw_text = true,
                crate::provider_stream::StreamEvent::Failed { .. } => saw_failed = true,
                _ => {}
            }
        }
        assert!(!saw_text, "require_signature=true must withhold all tokens before signature passes");
        assert!(saw_failed);
        let stop = handle.outcome.await.unwrap().unwrap_err();
        assert_eq!(stop.signature_block, Some(NearSignatureBlock::Invalid));
        shutdown_near_helper();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn near_ask_stream_rejects_zero_chunk_empty_reply_and_shutdown_kills_detached_stream() {
        let _guard = NEAR_HELPER_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let empty_mock = dir.path().join("mock-cloak-near-empty");
        std::fs::write(&empty_mock, concat!(
            "#!/bin/sh\nwhile IFS= read -r line; do\n",
            "  printf '{\"answer\":\"replied\",\"sent\":true,\"proof\":{\"passed_at\":1764630000,\"model_servers\":1,\"gpus\":2,\"model_key\":\"aa\",\"gateway_tls_key_sha256\":\"bb\"},\"chunk_count\":0,\"signature\":{\"status\":\"unavailable\",\"detail\":\"none\"}}\\n'\n",
            "done\n",
        )).unwrap();
        std::fs::set_permissions(&empty_mock, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = NearSidecarClient::new(&empty_mock).ask_stream(
            "Qwen/Qwen3.8-27B", "sk-test", br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}]}"#,
            NearRoute::Direct, 600, false, false, None,
        ).await.err().expect("zero-chunk reply must fail");
        assert_eq!(err.failure.code, "near_empty_reply");
        shutdown_near_helper();

        let slow_mock = dir.path().join("mock-cloak-near-slow");
        std::fs::write(&slow_mock, concat!(
            "#!/bin/sh\nwhile IFS= read -r line; do\n",
            "  case \"$line\" in\n",
            "    *'\"request\":\"check\"'*) printf '{\"answer\":\"passed\",\"sent\":false,\"proof\":{\"passed_at\":1764630000,\"model_servers\":1,\"gpus\":2,\"model_key\":\"aa\",\"gateway_tls_key_sha256\":\"bb\"}}\\n' ;;\n",
            "    *) printf '{\"answer\":\"chunk\",\"chunk\":{\"id\":\"cmpl-1\",\"object\":\"chat.completion.chunk\",\"model\":\"Qwen/Qwen3.8-27B\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}}\\n'; exec sleep 30 ;;\n",
            "  esac\n",
            "done\n",
        )).unwrap();
        std::fs::set_permissions(&slow_mock, std::fs::Permissions::from_mode(0o755)).unwrap();
        let client = NearSidecarClient::new(&slow_mock);
        let handle = client.ask_stream(
            "Qwen/Qwen3.8-27B", "sk-test", br#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"hi"}]}"#,
            NearRoute::Direct, 600, false, false, None,
        ).await.unwrap();
        // Occupy idle NEAR_HELPER slot with a second helper while first stream is still detached & live.
        let _ = client.check("Qwen/Qwen3.8-27B", NearRoute::Direct, 600, false).await.unwrap();
        assert!(ACTIVE_NEAR_HELPER_PIDS.lock().unwrap().len() >= 2);
        shutdown_near_helper();
        // The detached streaming helper MUST have been terminated even though NEAR_HELPER slot was occupied.
        let stop = tokio::time::timeout(Duration::from_secs(5), handle.outcome).await.unwrap().unwrap().unwrap_err();
        assert!(matches!(stop.failure.code, "near_sidecar_empty" | "near_sidecar_io"), "got {}", stop.failure.code);
        assert!(ACTIVE_NEAR_HELPER_PIDS.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn p0_tempo_corrupt_deposit_and_missing_path_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let dep_path = dir.path().join("tempo-deposit.json");
        std::fs::write(&dep_path, b"{corrupt-tempo-json").unwrap();
        let mut creds = EncryptedCredentialStore::open(dir.path().join("creds.sealed"), SecretStore::new(dir.path())).unwrap();
        creds.create_wallet(WalletKind::Tempo, "Tempo").unwrap();
        let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings::default()));
        let (vm_addr, _) = fake_sender("vm", venice_named("vm"));
        let opened = Arc::new(AtomicUsize::new(0));
        let adapter = CompositeUpstreamAdapter::new(Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()), Arc::clone(&creds), Arc::clone(&settings))
            .with_tempo_deposit_path(Some(dep_path));
        adapter.set_vm_sender_client(Some(counted(vm_addr, &opened)));

        let err = adapter.complete(DoorRoute::Tempo, br#"{"model":"m","messages":[]}"#.to_vec(), &fresh_64_hex_identity()).await.unwrap_err();
        assert_eq!(err.code, "tempo_deposit_corrupt");
        assert_eq!(opened.load(Ordering::SeqCst), 0, "must never contact sender when deposit state is corrupt");
    }

    #[tokio::test]
    async fn surplus_streams_incremental_sse_and_captures_turn_receipt_headers() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::<Value>::new()));
        let kept = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let _ = write_wire_frame(&mut s, SENDER_FRAME_TURN, &[]);
                let Ok(Some((SENDER_FRAME_REQUEST, p))) = read_wire_frame(&mut s) else { continue; };
                let req: Value = serde_json::from_slice(&p).unwrap();
                if req["url"].as_str().is_some_and(|u| u.ends_with("/api/providers")) {
                    let providers = json!({
                        "zdr_routing_available": true,
                        "min_privacy_available": true,
                        "providers": [{
                            "id": "seller-alpha",
                            "name": "Seller Alpha",
                            "trusted": true,
                            "zdr": true,
                            "zdr_models": ["anthropic/claude-sonnet-4"]
                        }]
                    });
                    let _ = write_wire_frame(&mut s, SENDER_FRAME_HEAD, json!({"status": 200, "headers": {}}).to_string().as_bytes());
                    let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, providers.to_string().as_bytes());
                    let _ = write_wire_frame(&mut s, SENDER_FRAME_ANSWER, json!({"ok": {}}).to_string().as_bytes());
                    continue;
                }
                kept.lock().unwrap().push(req);
                let hdrs = json!({
                    "content-type": "text/event-stream",
                    "x-request-id": "req-surplus-stream-1",
                    "x-si-served-by": "seller-alpha",
                    "x-si-provider-family": "anthropic",
                    "x-si-privacy-level": "zero_retention",
                    "x-si-buyer-cost-micro": "1200"
                });
                let _ = write_wire_frame(&mut s, SENDER_FRAME_HEAD, json!({"status": 200, "headers": hdrs}).to_string().as_bytes());
                let c1 = "data: {\"id\":\"cmpl-1\",\"model\":\"anthropic/claude-sonnet-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello [ENTITY_\"},\"finish_reason\":null}]}\n\n";
                let c2 = "data: {\"id\":\"cmpl-1\",\"model\":\"anthropic/claude-sonnet-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"1]!\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"name\\\":\\\"[ENTITY_1]\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4}}\n\ndata: [DONE]\n\n";
                let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, c1.as_bytes());
                let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, c2.as_bytes());
                let _ = write_wire_frame(&mut s, SENDER_FRAME_ANSWER, json!({"ok": {}}).to_string().as_bytes());
            }
        });
        let opened = Arc::new(AtomicUsize::new(0));
        let client = SurplusClient::new(counted(addr, &opened), fresh_64_hex_identity(), false);
        let mut map = cloak_core::RedactionMap::new();
        let (masked, _) = map.mask("Alice", &["Alice".into()]);
        assert_eq!(masked, "[ENTITY_1]");
        let settled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s_flag = Arc::clone(&settled);
        let mut handle = client.chat_completions_stream(
            br#"{"model":"anthropic/claude-sonnet-4","messages":[{"role":"user","content":"hi"}]}"#,
            Some("anthropic/claude-sonnet-4"), true, SurplusPrivacyLevel::ZeroRetention,
            SurplusRouteObjective::Price, None, None, Some("si_live_test"), None, 500_000, false, None,
            Some(map), |_| Ok(()), move |ok| { s_flag.store(ok, Ordering::SeqCst); },
        ).await.unwrap();
        assert_eq!(handle.receipt.request_id.as_deref(), Some("req-surplus-stream-1"));
        assert_eq!(handle.receipt.provider.as_deref(), Some("seller-alpha"));
        assert_eq!(handle.receipt.privacy_level.as_deref(), Some("zero_retention"));
        let mut text = String::new(); let mut completed_tools = Vec::new(); let mut completed = false;
        while let Some(ev) = handle.rx.recv().await {
            match ev {
                crate::provider_stream::StreamEvent::TextDelta { text: t } => text.push_str(&t),
                crate::provider_stream::StreamEvent::Completed { tool_calls, .. } => { completed = true; completed_tools = tool_calls; }
                _ => {}
            }
        }
        assert!(completed && text == "Hello Alice!", "streamed text={text:?}");
        assert_eq!(completed_tools.len(), 1);
        assert_eq!(completed_tools[0].arguments, "{\"name\":\"[ENTITY_1]\"}", "tool_calls must never be unmasked");
        assert!(settled.load(Ordering::SeqCst));
        let req0 = asked.lock().unwrap()[0].clone();
        assert_eq!(req0["headers"]["accept"], json!("text/event-stream, application/json"));
        let sent_body: Value = serde_json::from_str(req0["body"].as_str().unwrap()).unwrap();
        assert_eq!(sent_body["stream"], json!(true));
        assert_eq!(sent_body["stream_options"]["include_usage"], json!(true));
    }

    #[tokio::test]
    async fn venice_10x_capabilities_body_and_live_stream_with_cost_and_tools() {
        let rich_models = json!({"object": "list", "data": [{
            "id": "qwen-coder-tee", "type": "text", "created": 1764630000i64,
            "model_spec": {
                "name": "Qwen Coder TEE", "privacy": "private", "offline": false, "availableContextTokens": 131072,
                "capabilities": {"supportsTeeAttestation": true, "supportsFunctionCalling": true, "supportsReasoning": true, "supportsVision": false, "optimizedForCode": true},
                "pricing": {"input": {"usd": 0.25}, "output": {"usd": 0.90}}
            }
        }]});
        let listed: Value = serde_json::from_slice(&venice_door_list(rich_models.to_string().as_bytes(), false).unwrap()).unwrap();
        let m0 = &listed["data"][0];
        assert_eq!(m0["tier"], json!("tee"));
        assert_eq!(m0["capabilities"], json!({"tee": true, "tools": true, "reasoning": true, "vision": false, "code": true}));

        let raw_req = br#"{"model":"qwen-coder-tee","messages":[{"role":"user","content":"hi"}],"tools":[{"type":"function","function":{"name":"lookup"}}],"reasoning_effort":"high","venice_parameters":{"enable_web_search":"on","custom":1}}"#;
        let streamed_req: Value = serde_json::from_slice(&venice_door_body(raw_req, true).unwrap()).unwrap();
        assert_eq!(streamed_req["stream"], json!(true));
        assert_eq!(streamed_req["stream_options"]["include_usage"], json!(true));
        assert_eq!(streamed_req["reasoning_effort"], json!("high"));
        assert_eq!(streamed_req["venice_parameters"]["enable_web_search"], json!("off"));
        assert_eq!(streamed_req["venice_parameters"]["include_venice_system_prompt"], json!(false));
        assert_eq!(streamed_req["venice_parameters"]["custom"], json!(1));

        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::<Value>::new()));
        let kept = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let _ = write_wire_frame(&mut s, SENDER_FRAME_TURN, &[]);
                let Ok(Some((SENDER_FRAME_REQUEST, p))) = read_wire_frame(&mut s) else { continue; };
                let req: Value = serde_json::from_slice(&p).unwrap();
                kept.lock().unwrap().push(req.clone());
                if req["op"] == "venice_sign" {
                    let _ = write_wire_frame(&mut s, SENDER_FRAME_ANSWER, json!({"ok": {"signature": "0xsig"}}).to_string().as_bytes());
                    continue;
                }
                let hdrs = json!({"content-type": "text/event-stream", "x-balance-remaining": "8.50"});
                let _ = write_wire_frame(&mut s, SENDER_FRAME_HEAD, json!({"status": 200, "headers": hdrs}).to_string().as_bytes());
                let c1 = "data: {\"id\":\"vs-1\",\"model\":\"qwen-coder-tee\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi [EM\",\"reasoning_content\":\"Check [EM\"}}]}\n\n";
                let c2 = "data: {\"id\":\"vs-1\",\"model\":\"qwen-coder-tee\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"AIL_1]!\",\"reasoning_content\":\"AIL_1]\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"email\\\":\\\"[EMAIL_1]\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";
                let c3 = "data: {\"id\":\"vs-1\",\"model\":\"qwen-coder-tee\",\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":40},\"cost\":{\"usd\":0.05,\"diem\":0.20}}\n\ndata: [DONE]\n\n";
                let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, c1.as_bytes());
                let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, c2.as_bytes());
                let _ = write_wire_frame(&mut s, SENDER_FRAME_PIECE, c3.as_bytes());
                let _ = write_wire_frame(&mut s, SENDER_FRAME_ANSWER, json!({"ok": {}}).to_string().as_bytes());
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let mut creds = EncryptedCredentialStore::open(dir.path().join("creds.sealed"), SecretStore::new(dir.path())).unwrap();
        creds.set_venice_api_key(Some("venice-key".into())).unwrap();
        creds.create_wallet(WalletKind::Venice, "Venice").unwrap();
        let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings { token_tor: true, venice_pays: VenicePays::Key, ..Default::default() }));
        let opened = Arc::new(AtomicUsize::new(0));
        let adapter = CompositeUpstreamAdapter::new(Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()), Arc::clone(&creds), Arc::clone(&settings));
        adapter.set_vm_sender_client(Some(counted(addr, &opened)));

        for pays in [VenicePays::Key, VenicePays::Wallet] {
            settings.lock().unwrap().venice_pays = pays;
            let mut map = cloak_core::RedactionMap::new();
            let _ = map.mask("Email alice@example.com", &[]);
            let mut rx = adapter.complete_stream(DoorRoute::Venice, raw_req.to_vec(), &fresh_64_hex_identity(), Some(map)).await.unwrap();
            let (mut text, mut reasoning, mut tools, mut got_cost) = (String::new(), String::new(), Vec::new(), None);
            while let Some(ev) = rx.recv().await {
                match ev {
                    crate::provider_stream::StreamEvent::TextDelta { text: t } => text.push_str(&t),
                    crate::provider_stream::StreamEvent::ReasoningDelta { text: r } => reasoning.push_str(&r),
                    crate::provider_stream::StreamEvent::Completed { tool_calls, cost, .. } => { tools = tool_calls; got_cost = cost; }
                    _ => {}
                }
            }
            assert_eq!(text, "Hi alice@example.com!");
            assert_eq!(reasoning, "Check alice@example.com");
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0].arguments, "{\"email\":\"[EMAIL_1]\"}", "tool_calls must never be unmasked");
            let vc = got_cost.expect("VeniceCost must be preserved on completed stream");
            assert_eq!(vc.diem_micro_units(), Some(200_000));
            assert_eq!(vc.usd_micro_units(), Some(50_000));
        }
        assert!(asked.lock().unwrap().iter().any(|r| r["op"] == "venice_sign"));
    }

    #[test]
    fn sanitize_near_door_body_strips_coding_agent_extensions_and_preserves_tools() {
        let raw = br#"{
            "model": "cloak-local",
            "stream": true,
            "store": false,
            "user": "agent-session-123",
            "metadata": {"trace": "drop"},
            "reasoning_effort": "high",
            "prompt_cache_key": "cache-1",
            "service_tier": "auto",
            "temperature": 0.2,
            "max_tokens": null,
            "stream_options": {"include_usage": true, "continuous_usage_stats": true},
            "messages": [
                {"role": "user", "content": [{"type": "text", "text": "inspect"}], "cache_control": {"type": "ephemeral"}},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {"id": "call_1", "index": 0, "type": "function", "extra": 1, "function": {"name": "read_file", "arguments": "{\"path\":\"a.rs\"}", "ignored": true}}
                    ]
                }
            ],
            "tools": [
                {"type": "function", "extra_top": true, "function": {"name": "read_file", "description": "Read", "parameters": {"type": "object"}, "strict": true, "bogus": 1}},
                {"type": "web_search"}
            ],
            "tool_choice": {"type": "function", "function": {"name": "read_file", "extra": 2}}
        }"#;
        let (model, non_stream) = sanitize_near_door_body(raw, false).unwrap();
        assert_eq!(model, DEFAULT_NEAR_MODEL);
        let parsed: Value = serde_json::from_slice(&non_stream).unwrap();
        assert_eq!(parsed["model"], json!(DEFAULT_NEAR_MODEL));
        assert_eq!(parsed["stream"], json!(false));
        assert!(parsed.get("stream_options").is_none());
        assert_eq!(parsed["temperature"], json!(0.2));
        for forbidden in ["store", "user", "metadata", "reasoning_effort", "prompt_cache_key", "service_tier", "max_tokens"] {
            assert!(parsed.get(forbidden).is_none(), "must strip {forbidden}");
        }
        let msgs = parsed["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert!(msgs[0].get("cache_control").is_none());
        assert!(msgs[0]["content"].is_array());
        assert!(msgs[1].get("content").is_none());
        let call = &msgs[1]["tool_calls"][0];
        assert_eq!(call["id"], json!("call_1"));
        assert_eq!(call["index"], json!(0));
        assert!(call.get("extra").is_none());
        assert!(call["function"].get("ignored").is_none());
        let tools = parsed["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["function"]["strict"], json!(true));
        assert!(tools[0].get("extra_top").is_none());
        assert!(tools[0]["function"].get("bogus").is_none());
        assert_eq!(parsed["tool_choice"], json!({"type": "function", "function": {"name": "read_file"}}));

        let (m2, stream_bytes) = sanitize_near_door_body(raw, true).unwrap();
        assert_eq!(m2, DEFAULT_NEAR_MODEL);
        let streamed: Value = serde_json::from_slice(&stream_bytes).unwrap();
        assert_eq!(streamed["stream"], json!(true));
        assert_eq!(streamed["stream_options"], json!({"include_usage": true}));

        assert!(sanitize_near_door_body(b"not json", false).is_err());
        assert!(sanitize_near_door_body(br#"{"model":"Qwen/Qwen3.8-27B"}"#, false).is_err());
        assert!(
            sanitize_near_door_body(br#"{"model":"Qwen/Qwen3.8-27B","messages":[]}"#, false)
                .is_err()
        );
        assert!(
            sanitize_near_door_body(br#"{"model":"Qwen/Qwen3.8-27B","messages":[123]}"#, false)
                .is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn near_door_require_signature_stream_falls_back_with_stream_false_and_sanitized_body() {
        let _guard = NEAR_HELPER_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let captured = dir.path().join("captured.jsonl");
        let mock = dir.path().join("mock-cloak-near-sig");
        let script = format!(
            "#!/bin/sh\nwhile IFS= read -r line; do\n  printf '%s\\n' \"$line\" >> '{}'\n  printf '{{\"answer\":\"replied\",\"sent\":true,\"proof\":{{\"passed_at\":1764630000,\"model_servers\":2,\"gpus\":8,\"model_key\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"gateway_tls_key_sha256\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"tls_protocol\":\"TLSv1.3\",\"tls_key_exchange\":\"X25519MLKEM768\"}},\"reply\":{{\"id\":\"chatcmpl-sig\",\"model\":\"Qwen/Qwen3.8-27B\",\"choices\":[{{\"index\":0,\"finish_reason\":\"stop\",\"message\":{{\"role\":\"assistant\",\"content\":\"Verified coding answer\"}}}}]}},\"signature\":{{\"status\":\"verified\",\"kind\":\"provider_tee\",\"chat_id\":\"chatcmpl-sig\",\"signing_algo\":\"ed25519\",\"signing_address\":\"0x123\",\"request_hash\":\"11\",\"response_hash\":\"22\"}}}}\\n'\ndone\n",
            captured.display()
        );
        std::fs::write(&mock, script).unwrap();
        std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut creds = EncryptedCredentialStore::open(
            dir.path().join("creds.sealed"),
            SecretStore::new(dir.path()),
        )
        .unwrap();
        creds.set_near_api_key(Some("near-live-key".into())).unwrap();
        let creds = Arc::new(Mutex::new(creds));
        let settings = Arc::new(Mutex::new(CloudRouteSettings {
            near_tor: false,
            near_require_signature: true,
            ..Default::default()
        }));
        let source = mock.clone();
        let adapter = CompositeUpstreamAdapter::new(
            Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
            creds,
            settings,
        )
        .with_near_client(Arc::new(move |_| {
            let m = source.clone();
            Box::pin(async move { Ok(NearSidecarClient::new(m)) })
        }));
        let coding_req = br#"{"model":"cloak-local","stream":true,"store":false,"user":"claude-code","messages":[{"role":"user","content":"hi"}]}"#.to_vec();
        let mut rx = adapter
            .complete_stream(
                DoorRoute::Near,
                coding_req,
                &fresh_64_hex_identity(),
                None,
            )
            .await
            .unwrap();
        let mut out = String::new();
        while let Some(ev) = rx.recv().await {
            if let crate::provider_stream::StreamEvent::TextDelta { text } = ev {
                out.push_str(&text);
            }
        }
        assert_eq!(out, "Verified coding answer");
        let sent_line: Value = serde_json::from_str(
            std::fs::read_to_string(&captured)
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(sent_line["request"], json!("ask"));
        assert_eq!(sent_line["require_signature"], json!(true));
        assert_eq!(sent_line["body"]["stream"], json!(false));
        assert_eq!(sent_line["body"]["model"], json!(DEFAULT_NEAR_MODEL));
        assert!(sent_line["body"].get("store").is_none());
        assert!(sent_line["body"].get("user").is_none());
        shutdown_near_helper();
    }
}
