use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use cloak_core::{VSOCK_PORT_PAY, is_valid_evm_address};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::DoorFailure;

/// Exact guest `vsock` port for `cloak-pay` (`8021`), matching `CloakHost/Pay.swift`.
pub const PAY_VSOCK_PORT: u32 = VSOCK_PORT_PAY;
/// Maximum wire frame payload size (`16 MiB`), matching `CloakHost/Pay.swift`.
pub const PAY_MAX_FRAME_BYTES: usize = 16 << 20;

pub const PAY_FRAME_HELD: u8 = b'H';
pub const PAY_FRAME_ANSWER: u8 = b'A';

const PAY_ANSWER_TIMEOUT: Duration = Duration::from_secs(600);

/// Single request frame kind sent host → guest to `cloak-pay`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PayAsk {
    /// `'R'`: chat completion request `{"identity", "body"}` (takes a turn; may emit `'H'` holds).
    Request = b'R',
    /// `'C'`: money/model route call `{"method", "path", "body"}`.
    Call = b'C',
    /// `'V'`: deposit view read `{"chain"}`.
    View = b'V',
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayRequestPayload {
    pub identity: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayCallPayload {
    pub method: String,
    pub path: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayViewPayload {
    pub chain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayHeldEvent {
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayAnswerPayload {
    pub status: u16,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayEvent {
    Held(PayHeldEvent),
    Answer(PayAnswerPayload),
}

/// Framed binary client for `cloak-pay` (`CloakHost/Pay.swift` 1:1 wire protocol).
pub struct PayFrameClient;

impl PayFrameClient {
    /// Writes `[ask: u8][len: u32 BE][payload]` and reads frames until `'A'`.
    ///
    /// Security & protocol invariants:
    /// - Rejects outgoing or incoming frames `> 16 MiB` fail-closed.
    /// - Accepts `'H'` (held) frames ONLY for `PayAsk::Request` (`'R'`).
    /// - Rejects any unknown frame kind or premature EOF fail-closed.
    pub fn exchange_stream<S, F>(
        stream: &mut S,
        ask: PayAsk,
        payload: &[u8],
        mut on_held: F,
    ) -> Result<PayAnswerPayload, DoorFailure>
    where
        S: Read + Write + ?Sized,
        F: FnMut(PayHeldEvent),
    {
        if payload.len() > PAY_MAX_FRAME_BYTES {
            return Err(DoorFailure::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "pay_frame_too_large",
                "Request exceeds cloak-pay 16 MiB frame limit.",
            ));
        }

        write_pay_frame(stream, ask as u8, payload).map_err(|e| {
            DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "pay_stream_closed",
                format!("cloak-pay closed before receiving the request: {e}"),
            )
        })?;

        loop {
            let Some((kind, frame_payload)) = read_pay_frame(stream).map_err(|e| {
                DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "pay_frame_error",
                    format!("Invalid or oversized frame from cloak-pay: {e}"),
                )
            })?
            else {
                return Err(DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "pay_stream_closed",
                    "cloak-pay closed before answering.",
                ));
            };

            match kind {
                PAY_FRAME_HELD if ask == PayAsk::Request => {
                    let held: PayHeldEvent = serde_json::from_slice(&frame_payload).map_err(|_| {
                        DoorFailure::new(
                            StatusCode::BAD_GATEWAY,
                            "pay_invalid_held",
                            "cloak-pay sent a malformed hold frame.",
                        )
                    })?;
                    on_held(held);
                }
                PAY_FRAME_ANSWER => {
                    let answer: PayAnswerPayload =
                        serde_json::from_slice(&frame_payload).map_err(|_| {
                            DoorFailure::new(
                                StatusCode::BAD_GATEWAY,
                                "pay_invalid_answer",
                                "cloak-pay sent a malformed answer frame.",
                            )
                        })?;
                    return Ok(answer);
                }
                other => {
                    return Err(DoorFailure::new(
                        StatusCode::BAD_GATEWAY,
                        "pay_unknown_frame",
                        format!("cloak-pay sent unexpected frame 0x{other:02x}."),
                    ));
                }
            }
        }
    }

    /// Maps a non-200 `cloak-pay` OpenAI-shaped error answer to CloakDoor's canonical `DoorFailure`
    /// matching `app/Sources/CloakChat/Pay.swift`.
    pub fn map_error_answer(status: u16, body: &str) -> DoorFailure {
        let code = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();

        match code.as_str() {
            "funding_required" => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "funding_required",
                "No active zkAPI ETH deposit is available. Deposit ETH into zkAPI first.",
            ),
            "withdrawal_pending" => DoorFailure::new(
                StatusCode::CONFLICT,
                "withdrawal_pending",
                "A zkAPI withdrawal is currently in progress.",
            ),
            "busy" | "wallet_conflict" => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "busy",
                "The zkAPI sealed wallet is busy with another request.",
            ),
            "invalid_model" => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "invalid_model",
                "zkAPI does not currently serve the requested model.",
            ),
            "model_budget_unavailable" => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "model_budget_unavailable",
                "The active zkAPI deposit balance is below the temporary hold required for this model tier.",
            ),
            "anonymous_access_failed" | "model_policy_unavailable" => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "tor_down",
                "zkAPI could not reach the provider over Tor.",
            ),
            "invalid_request_error" | "invalid_body" | "invalid_frame" => DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "zkAPI rejected the chat request payload.",
            ),
            "upstream_error" | "invalid_upstream_response" | "stream_unavailable" => DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "provider_failed",
                "The upstream zkAPI provider returned an invalid response.",
            ),
            "request_cancelled" => DoorFailure::new(
                StatusCode::REQUEST_TIMEOUT,
                "request_cancelled",
                "The zkAPI request was cancelled before settlement.",
            ),
            // As the Mac's `.failed`, whatever cloak-pay's own status.
            _ => DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "zkapi_failed",
                format!(
                    "zkAPI returned HTTP {status} (code {}).",
                    if code.is_empty() { "none" } else { &code }
                ),
            ),
        }
    }
}

pub fn read_pay_frame<R: Read + ?Sized>(reader: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match reader.read_exact(&mut head) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        res => res?,
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > PAY_MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "cloak-pay frame exceeds 16 MiB limit",
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(Some((head[0], payload)))
}

pub fn write_pay_frame<W: Write + ?Sized>(writer: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|&l| (l as usize) <= PAY_MAX_FRAME_BYTES)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "outgoing cloak-pay frame exceeds 16 MiB limit",
            )
        })?;
    let mut buf = Vec::with_capacity(5 + payload.len());
    buf.push(kind);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(payload);
    writer.write_all(&buf)?;
    writer.flush()
}

/// Trait object wrapper allowing `ZkApiClient` to dial either a loopback TCP relay
/// or a Windows `AF_HYPERV` socket (`HyperVGuestSupervisor::connect_vsock_port(8021)`).
pub trait PayStream: Read + Write + Send {}
impl<T: Read + Write + Send> PayStream for T {}

/// One open connection to `cloak-pay`, and how to hang it up from another thread.
pub struct PayConnection {
    pub stream: Box<dyn PayStream>,
    /// Closes the connection both ways. `cloak-pay` then cancels what it was
    /// asked: a request waiting for its turn leaves the queue, and one in the
    /// API ends before its key is asked for, if it has not been
    /// (`guest/pay/zz_cloak_pay.go`, `serve`).
    pub hang_up: Box<dyn FnOnce() + Send>,
}

pub type PayStreamOpener = Arc<dyn Fn() -> Result<PayConnection, DoorFailure> + Send + Sync>;

/// A connection the caller may stop: hung up when the stop comes, or as soon
/// as it opens if the stop came first, so a stopped request is never sent.
#[derive(Default)]
struct PayLine {
    stopped: bool,
    hang_up: Option<Box<dyn FnOnce() + Send>>,
}

impl PayLine {
    /// Keeps an opened connection's hang-up; false, once hung up, if the caller
    /// has already stopped.
    fn opened(&mut self, hang_up: Box<dyn FnOnce() + Send>) -> bool {
        if self.stopped {
            hang_up();
            return false;
        }
        self.hang_up = Some(hang_up);
        true
    }

    fn stop(&mut self) {
        self.stopped = true;
        if let Some(hang_up) = self.hang_up.take() {
            hang_up();
        }
    }
}

fn stopped_failure() -> DoorFailure {
    DoorFailure::new(
        StatusCode::REQUEST_TIMEOUT,
        "request_stopped",
        "The zkAPI request was stopped before it finished.",
    )
}

/// High-level async client communicating with `cloak-pay` inside the sealed MicroVM.
#[derive(Clone)]
pub struct ZkApiClient {
    opener: PayStreamOpener,
}

impl ZkApiClient {
    /// Creates a `ZkApiClient` using a custom stream opener (e.g., Windows `AF_HYPERV` port `8021`).
    pub fn with_opener(opener: PayStreamOpener) -> Self {
        Self { opener }
    }

    /// Connects to a loopback TCP `cloak-pay` relay (rejects non-loopback fail-closed).
    pub fn connect_tcp(addr: SocketAddr) -> Result<Self, DoorFailure> {
        if !addr.ip().is_loopback() {
            return Err(DoorFailure::invalid(
                "Refusing non-loopback cloak-pay TCP endpoint.",
            ));
        }
        let opener: PayStreamOpener = Arc::new(move || {
            let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "zkapi_unreachable",
                    format!("Could not connect to cloak-pay on {addr}: {e}"),
                )
            })?;
            let _ = stream.set_read_timeout(Some(PAY_ANSWER_TIMEOUT));
            let _ = stream.set_write_timeout(Some(PAY_ANSWER_TIMEOUT));
            let peer = stream.try_clone().map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "zkapi_unreachable",
                    format!("Could not hold the cloak-pay connection on {addr}: {e}"),
                )
            })?;
            Ok(PayConnection {
                stream: Box::new(stream),
                hang_up: Box::new(move || {
                    let _ = peer.shutdown(Shutdown::Both);
                }),
            })
        });
        Ok(Self { opener })
    }

    /// Sends an anonymous zkAPI chat completion (`'R'` frame) over the sealed VM channel.
    /// When `stop` resolves first, the connection is hung up, so `cloak-pay`
    /// cancels the request, and the answer is a `request_stopped` failure.
    pub async fn chat_completion(
        &self,
        openai_body: &[u8],
        identity: Option<&str>,
        stop: impl Future<Output = ()>,
    ) -> Result<Vec<u8>, DoorFailure> {
        let body_str = std::str::from_utf8(openai_body)
            .map_err(|_| DoorFailure::invalid("zkAPI chat body must be valid UTF-8 JSON."))?
            .to_string();
        let tor_identity = match identity {
            Some(id) if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) => {
                id.to_string()
            }
            _ => fresh_64_hex_identity(),
        };
        let payload = serde_json::to_vec(&PayRequestPayload {
            identity: tor_identity,
            body: body_str,
        })
        .map_err(|_| DoorFailure::invalid("Failed to serialize zkAPI request frame."))?;

        let answer = self.exchange(PayAsk::Request, payload, |_| {}, stop).await?;
        if answer.status == 200 {
            Ok(answer.body.into_bytes())
        } else {
            Err(PayFrameClient::map_error_answer(answer.status, &answer.body))
        }
    }

    /// Reads the sealed deposit status (`'V'` frame).
    pub async fn view_deposit(&self, include_chain: bool) -> Result<Value, DoorFailure> {
        let payload = serde_json::to_vec(&PayViewPayload {
            chain: include_chain,
        })
        .map_err(|_| DoorFailure::invalid("Failed to serialize zkAPI view frame."))?;
        let answer = self
            .exchange(PayAsk::View, payload, |_| {}, std::future::pending())
            .await?;
        if answer.status != 200 {
            return Err(PayFrameClient::map_error_answer(answer.status, &answer.body));
        }
        serde_json::from_str(&answer.body).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Invokes one of `cloak-pay`'s money or catalog routes (`'C'` frame).
    pub async fn money_call(
        &self,
        method: &str,
        path: &str,
        body: &str,
    ) -> Result<PayAnswerPayload, DoorFailure> {
        let payload = serde_json::to_vec(&PayCallPayload {
            method: method.to_string(),
            path: path.to_string(),
            body: body.to_string(),
        })
        .map_err(|_| DoorFailure::invalid("Failed to serialize zkAPI call frame."))?;
        self.exchange(PayAsk::Call, payload, |_| {}, std::future::pending())
            .await
    }

    /// Fetches available zkAPI models (`'C'` `GET /v1/models`).
    pub async fn list_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let answer = self.money_call("GET", "/v1/models", "").await?;
        if answer.status == 200 {
            Ok(answer.body.into_bytes())
        } else {
            Err(PayFrameClient::map_error_answer(answer.status, &answer.body))
        }
    }

    async fn json_money_call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, DoorFailure> {
        let raw_body = match body {
            Some(v) => serde_json::to_string(&v)
                .map_err(|_| DoorFailure::invalid("Failed to serialize zkAPI call body."))?,
            None => String::new(),
        };
        let answer = self.money_call(method, path, &raw_body).await?;
        if !(200..300).contains(&answer.status) {
            return Err(PayFrameClient::map_error_answer(answer.status, &answer.body));
        }
        if answer.body.trim().is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str(&answer.body).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Quotes a zkAPI ETH deposit (`POST /admin/funding/quote`, plan row 74).
    pub async fn quote_funding(&self, micro_usd: u64) -> Result<Value, DoorFailure> {
        if micro_usd < 1_000_000 {
            return Err(DoorFailure::invalid("Minimum zkAPI deposit is $1.00."));
        }
        self.json_money_call("POST", "/admin/funding/quote", Some(json!({ "micro_usd": micro_usd })))
            .await
    }

    /// Approves a quoted zkAPI ETH deposit (`POST /admin/funding/approve`, plan row 74).
    pub async fn approve_funding(&self, quote_id: &str) -> Result<Value, DoorFailure> {
        let id = quote_id.trim();
        if id.is_empty() {
            return Err(DoorFailure::invalid("Deposit quote id is required."));
        }
        self.json_money_call("POST", "/admin/funding/approve", Some(json!({ "quote_id": id })))
            .await
    }

    /// Read-only gas/fee estimate before locking a zkAPI withdrawal (`GET /cloak/withdrawal/fee`, plan rows 72 & 78).
    pub async fn estimate_withdrawal_fee(&self) -> Result<Value, DoorFailure> {
        self.json_money_call("GET", "/cloak/withdrawal/fee", None).await
    }

    /// Quotes a zkAPI withdrawal (`POST /admin/withdrawal/quote`, plan row 78).
    pub async fn quote_withdrawal(
        &self,
        destination: &str,
        note_id: u64,
    ) -> Result<Value, DoorFailure> {
        if !is_valid_evm_address(destination) {
            return Err(DoorFailure::invalid("Invalid Ethereum destination address."));
        }
        self.json_money_call(
            "POST",
            "/admin/withdrawal/quote",
            Some(json!({ "destination": destination, "note_id": note_id })),
        )
        .await
    }

    /// Approves a quoted zkAPI withdrawal (`POST /admin/withdrawal/approve`, plan row 78).
    pub async fn approve_withdrawal(&self, quote_id: &str) -> Result<Value, DoorFailure> {
        let id = quote_id.trim();
        if id.is_empty() {
            return Err(DoorFailure::invalid("Withdrawal quote id is required."));
        }
        self.json_money_call("POST", "/admin/withdrawal/approve", Some(json!({ "quote_id": id })))
            .await
    }

    /// Quotes sending ETH from the zkAPI funding wallet (`POST /admin/return/quote`, plan row 79).
    pub async fn quote_return_eth(
        &self,
        destination: &str,
        amount_wei: &str,
    ) -> Result<Value, DoorFailure> {
        if !is_valid_evm_address(destination) {
            return Err(DoorFailure::invalid("Invalid Ethereum destination address."));
        }
        let wei = amount_wei.trim();
        if !wei.is_empty() && !wei.bytes().all(|b| b.is_ascii_digit()) {
            return Err(DoorFailure::invalid("ETH amount in wei must be digits or empty for max."));
        }
        self.json_money_call(
            "POST",
            "/admin/return/quote",
            Some(json!({ "destination": destination, "amount_wei": wei })),
        )
        .await
    }

    /// Approves a quoted zkAPI ETH send (`POST /admin/return/approve`, plan row 79).
    pub async fn approve_return_eth(&self, quote_id: &str) -> Result<Value, DoorFailure> {
        let id = quote_id.trim();
        if id.is_empty() {
            return Err(DoorFailure::invalid("ETH send quote id is required."));
        }
        self.json_money_call("POST", "/admin/return/approve", Some(json!({ "quote_id": id })))
            .await
    }

    /// One frame's exchange on its own connection. The exchange starts only
    /// once polled, so a stop that has already come sends nothing; a later one
    /// hangs up, and the exchange's thread ends on the closed connection.
    async fn exchange<F>(
        &self,
        ask: PayAsk,
        payload: Vec<u8>,
        on_held: F,
        stop: impl Future<Output = ()>,
    ) -> Result<PayAnswerPayload, DoorFailure>
    where
        F: FnMut(PayHeldEvent) + Send + 'static,
    {
        let opener = Arc::clone(&self.opener);
        let line = Arc::new(Mutex::new(PayLine::default()));
        let thread_line = Arc::clone(&line);
        let exchange = async move {
            tokio::task::spawn_blocking(move || {
                let PayConnection { mut stream, hang_up } = opener()?;
                let open = thread_line
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .opened(hang_up);
                if !open {
                    return Err(stopped_failure());
                }
                PayFrameClient::exchange_stream(&mut *stream, ask, &payload, on_held)
            })
            .await
            .map_err(|_| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "zkapi_task_failed",
                    "zkAPI worker task failed.",
                )
            })?
        };
        tokio::select! {
            biased;
            () = stop => {
                line.lock().unwrap_or_else(PoisonError::into_inner).stop();
                Err(stopped_failure())
            }
            finished = exchange => finished,
        }
    }
}

fn fresh_64_hex_identity() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn spawn_mock_pay_server<H>(handler: H) -> SocketAddr
    where
        H: Fn(u8, Vec<u8>, &mut TcpStream) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let mut stream = stream;
                    if let Ok(Some((kind, payload))) = read_pay_frame(&mut stream) {
                        handler(kind, payload, &mut stream);
                    }
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn pay_client_handles_holds_answers_views_and_error_mapping() {
        let addr = spawn_mock_pay_server(|kind, payload, stream| match kind {
            b'R' => {
                let req: PayRequestPayload = serde_json::from_slice(&payload).unwrap();
                assert_eq!(req.identity.len(), 64);
                // Emit hold start + hold end before answering.
                write_pay_frame(stream, PAY_FRAME_HELD, br#"{"held":true}"#).unwrap();
                write_pay_frame(stream, PAY_FRAME_HELD, br#"{"held":false}"#).unwrap();
                let ans = serde_json::to_vec(&PayAnswerPayload {
                    status: 200,
                    body: r#"{"id":"zk-1","choices":[{"message":{"role":"assistant","content":"anon ok"}}]}"#
                        .to_string(),
                })
                .unwrap();
                write_pay_frame(stream, PAY_FRAME_ANSWER, &ans).unwrap();
            }
            b'V' => {
                let ans = serde_json::to_vec(&PayAnswerPayload {
                    status: 200,
                    body: r#"{"wallet":{"hasNote":true,"pendingRequest":false}}"#.to_string(),
                })
                .unwrap();
                write_pay_frame(stream, PAY_FRAME_ANSWER, &ans).unwrap();
            }
            b'C' => {
                let ans = serde_json::to_vec(&PayAnswerPayload {
                    status: 402,
                    body: r#"{"error":{"code":"funding_required"}}"#.to_string(),
                })
                .unwrap();
                write_pay_frame(stream, PAY_FRAME_ANSWER, &ans).unwrap();
            }
            _ => {}
        });

        let client = ZkApiClient::connect_tcp(addr).unwrap();
        let completion = client
            .chat_completion(
                br#"{"model":"zk-model","messages":[]}"#,
                None,
                std::future::pending(),
            )
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&completion).contains("anon ok"));

        let view = client.view_deposit(false).await.unwrap();
        assert_eq!(view["wallet"]["hasNote"], true);

        let models_err = client.list_models().await.unwrap_err();
        assert_eq!(models_err.status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(models_err.code, "funding_required");
    }

    /// A paid request stopped while `cloak-pay` holds it: the connection is
    /// hung up, which is how `cloak-pay` learns to cancel it unspent.
    #[tokio::test]
    async fn a_stopped_request_hangs_up_on_cloak_pay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (asked_tx, asked_rx) = tokio::sync::oneshot::channel::<()>();
        let (hung_up_tx, hung_up_rx) = std::sync::mpsc::channel::<bool>();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (kind, _) = read_pay_frame(&mut stream).unwrap().unwrap();
            assert_eq!(kind, b'R');
            write_pay_frame(&mut stream, PAY_FRAME_HELD, br#"{"held":true}"#).unwrap();
            let _ = asked_tx.send(());
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut byte = [0u8; 1];
            // A stop that lands before the held frame is read resets the connection.
            let hung_up = match stream.read(&mut byte) {
                Ok(read) => read == 0,
                Err(err) => matches!(
                    err.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
            };
            let _ = hung_up_tx.send(hung_up);
        });

        let client = ZkApiClient::connect_tcp(addr).unwrap();
        let stopped = tokio::time::timeout(
            Duration::from_secs(5),
            client.chat_completion(br#"{"model":"zk-model","messages":[]}"#, None, async {
                let _ = asked_rx.await;
            }),
        )
        .await
        .expect("a stop ends the request at once")
        .unwrap_err();
        assert_eq!(stopped.code, "request_stopped");
        assert_eq!(hung_up_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    /// A paid request stopped while its connection is still opening never
    /// reaches `cloak-pay`: the connection is hung up before a frame is written.
    #[tokio::test]
    async fn a_request_stopped_while_connecting_is_never_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (frameless_tx, frameless_rx) = std::sync::mpsc::channel::<bool>();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = frameless_tx.send(matches!(read_pay_frame(&mut stream), Ok(None)));
        });

        let (opening_tx, opening_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let opening_tx = Mutex::new(Some(opening_tx));
        let release_rx = Mutex::new(release_rx);
        let client = ZkApiClient::with_opener(Arc::new(move || {
            if let Some(opening) = opening_tx.lock().unwrap().take() {
                let _ = opening.send(());
            }
            release_rx.lock().unwrap().recv().unwrap();
            let stream = TcpStream::connect(addr).unwrap();
            let peer = stream.try_clone().unwrap();
            Ok(PayConnection {
                stream: Box::new(stream),
                hang_up: Box::new(move || {
                    let _ = peer.shutdown(Shutdown::Both);
                }),
            })
        }));

        let stopped = tokio::time::timeout(
            Duration::from_secs(5),
            client.chat_completion(br#"{"model":"zk-model","messages":[]}"#, None, async {
                let _ = opening_rx.await;
            }),
        )
        .await
        .expect("a stop ends the request at once")
        .unwrap_err();
        assert_eq!(stopped.code, "request_stopped");

        release_tx.send(()).unwrap();
        assert_eq!(frameless_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    #[test]
    fn pay_frame_client_rejects_held_on_non_request_and_oversized_frames_fail_closed() {
        let held_events = Arc::new(Mutex::new(Vec::<bool>::new()));
        let addr = spawn_mock_pay_server(|kind, _payload, stream| {
            if kind == b'V' {
                // Illegal: 'H' is only valid for 'R' requests!
                write_pay_frame(stream, PAY_FRAME_HELD, br#"{"held":true}"#).unwrap();
            } else {
                // Send oversized length header (> 16 MiB).
                let bad_len = (PAY_MAX_FRAME_BYTES as u32) + 1;
                let mut hdr = [0u8; 5];
                hdr[0] = PAY_FRAME_ANSWER;
                hdr[1..5].copy_from_slice(&bad_len.to_be_bytes());
                let _ = stream.write_all(&hdr);
            }
        });

        let mut s1 = TcpStream::connect(addr).unwrap();
        let err1 = PayFrameClient::exchange_stream(&mut s1, PayAsk::View, br#"{"chain":false}"#, {
            let events = Arc::clone(&held_events);
            move |e| events.lock().unwrap().push(e.held)
        })
        .unwrap_err();
        assert_eq!(err1.code, "pay_unknown_frame");
        assert!(held_events.lock().unwrap().is_empty());

        let mut s2 = TcpStream::connect(addr).unwrap();
        let err2 = PayFrameClient::exchange_stream(&mut s2, PayAsk::Request, b"{}", |_| {})
            .unwrap_err();
        assert_eq!(err2.code, "pay_frame_error");
    }

    #[tokio::test]
    async fn zkapi_money_calls_validate_addresses_and_route_c_frames() {
        let addr = spawn_mock_pay_server(|kind, payload, stream| {
            assert_eq!(kind, PayAsk::Call as u8);
            let call: PayCallPayload = serde_json::from_slice(&payload).unwrap();
            let body = match (call.method.as_str(), call.path.as_str()) {
                ("GET", "/cloak/withdrawal/fee") => r#"{"feeReserveWei":"1000","shortfallWei":"0"}"#,
                ("POST", "/admin/withdrawal/quote") => r#"{"quote_id":"wq-1","fee_wei":"1000"}"#,
                ("POST", "/admin/return/quote") => r#"{"quote_id":"rq-1","amount_wei":"5000"}"#,
                _ => r#"{"ok":true}"#,
            };
            let ans = serde_json::to_vec(&PayAnswerPayload {
                status: 200,
                body: body.to_string(),
            })
            .unwrap();
            write_pay_frame(stream, PAY_FRAME_ANSWER, &ans).unwrap();
        });
        let client = ZkApiClient::connect_tcp(addr).unwrap();
        assert!(client.quote_withdrawal("bad-addr", 1).await.is_err());
        assert!(client.quote_return_eth("bad-addr", "100").await.is_err());
        assert!(client.quote_funding(100).await.is_err());

        let fee = client.estimate_withdrawal_fee().await.unwrap();
        assert_eq!(fee["shortfallWei"], "0");
        let wq = client
            .quote_withdrawal("0x2222222222222222222222222222222222222222", 7)
            .await
            .unwrap();
        assert_eq!(wq["quote_id"], "wq-1");
        let rq = client
            .quote_return_eth("0x2222222222222222222222222222222222222222", "5000")
            .await
            .unwrap();
        assert_eq!(rq["quote_id"], "rq-1");
    }
}
