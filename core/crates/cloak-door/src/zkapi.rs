use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use cloak_core::{VSOCK_PORT_PAY, is_valid_evm_address};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::de::DeserializeOwned;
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
                "This request is too large for zkAPI Anon Inference, so nothing was sent. Shorten it or remove attachments, then send again.",
            )
            .with_detail("the request is over cloak-pay's 16 MiB frame limit"));
        }

        write_pay_frame(stream, ask as u8, payload).map_err(|e| {
            DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "pay_stream_closed",
                UNREACHABLE_WORDS,
            )
            .with_detail(format!("cloak-pay closed before taking the request: {e}"))
        })?;

        let failed = |code: &'static str, detail: String| {
            DoorFailure::new(StatusCode::BAD_GATEWAY, code, FAILED_WORDS).with_detail(detail)
        };
        loop {
            let Some((kind, frame_payload)) = read_pay_frame(stream).map_err(|e| {
                DoorFailure::new(StatusCode::BAD_GATEWAY, "pay_frame_error", ENDED_WORDS)
                    .with_detail(format!("reading a frame from cloak-pay: {e}"))
            })?
            else {
                return Err(DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "pay_stream_closed",
                    ENDED_WORDS,
                )
                .with_detail("cloak-pay closed before answering"));
            };

            match kind {
                PAY_FRAME_HELD if ask == PayAsk::Request => {
                    let held: PayHeldEvent = serde_json::from_slice(&frame_payload).map_err(|_| {
                        failed("pay_invalid_held", "cloak-pay's hold frame did not read".to_string())
                    })?;
                    on_held(held);
                }
                PAY_FRAME_ANSWER => {
                    let answer: PayAnswerPayload =
                        serde_json::from_slice(&frame_payload).map_err(|_| {
                            failed(
                                "pay_invalid_answer",
                                "cloak-pay's answer frame did not read".to_string(),
                            )
                        })?;
                    return Ok(answer);
                }
                other => {
                    return Err(failed(
                        "pay_unknown_frame",
                        format!("cloak-pay sent unexpected frame 0x{other:02x}"),
                    ));
                }
            }
        }
    }

    /// Maps a non-200 `cloak-pay` OpenAI-shaped error answer to CloakDoor's canonical `DoorFailure`
    /// matching `app/Sources/CloakChat/Pay.swift`.
    pub fn map_error_answer(body: &str) -> DoorFailure {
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
                "Make a zkAPI deposit in Private Cloud, then try again.",
            ),
            "withdrawal_pending" => DoorFailure::new(
                StatusCode::CONFLICT,
                "withdrawal_pending",
                "The deposit is being withdrawn, so it can't pay for requests now.",
            ),
            "busy" | "wallet_conflict" => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "busy",
                "zkAPI Anon Inference is busy with another request. Try again in a moment.",
            ),
            "invalid_model" => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "invalid_model",
                "The service can't use this model now. Pick another model.",
            ),
            "model_budget_unavailable" => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "model_budget_unavailable",
                "This model isn't available for your active deposit (balance may be below its temporary hold, or the model is no longer priced). Pick another model, or withdraw and deposit more ETH.",
            ),
            "anonymous_access_failed" | "model_policy_unavailable" => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "tor_down",
                "Tor couldn't reach the zkAPI service (slow or blocked Tor exit). Try again to switch to a fresh Tor circuit.",
            ),
            "invalid_request_error" | "invalid_body" | "invalid_frame" => DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "The service declined the request.",
            ),
            "upstream_error" | "invalid_upstream_response" | "stream_unavailable" => DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "provider_failed",
                "The provider or Tor exit failed. The request may have been paid for. Try again for a fresh Tor circuit.",
            ),
            "request_cancelled" => DoorFailure::new(
                StatusCode::REQUEST_TIMEOUT,
                "request_cancelled",
                "The request was stopped.",
            ),
            // As the Mac's `.failed`, whatever cloak-pay's own status.
            _ => DoorFailure::new(StatusCode::BAD_GATEWAY, "zkapi_failed", FAILED_WORDS),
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

/// One open connection to `cloak-pay` or `cloak-sender`, and how to hang it
/// up from another thread.
pub struct PayConnection {
    pub stream: Box<dyn PayStream>,
    /// Closes the connection both ways. `cloak-pay` then cancels what it was
    /// asked: a request waiting for its turn leaves the queue, and one in the
    /// API ends before its key is asked for, if it has not been
    /// (`guest/pay/zz_cloak_pay.go`, `serve`). `cloak-sender` stops carrying
    /// a Venice answer once it can no longer write it.
    pub hang_up: Box<dyn FnOnce() + Send>,
}

pub type PayStreamOpener = Arc<dyn Fn() -> Result<PayConnection, DoorFailure> + Send + Sync>;

/// A connection the caller may stop: hung up when the stop comes, or as soon
/// as it opens if the stop came first, so a stopped request is never sent.
#[derive(Default)]
pub(crate) struct PayLine {
    stopped: bool,
    hang_up: Option<Box<dyn FnOnce() + Send>>,
}

impl PayLine {
    /// Keeps an opened connection's hang-up; false, once hung up, if the caller
    /// has already stopped.
    pub(crate) fn opened(&mut self, hang_up: Box<dyn FnOnce() + Send>) -> bool {
        if self.stopped {
            hang_up();
            return false;
        }
        self.hang_up = Some(hang_up);
        true
    }

    pub(crate) fn stop(&mut self) {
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
            return Err(DoorFailure::invalid(UNREACHABLE_WORDS).with_detail(format!(
                "refused a cloak-pay address off this device: {addr}"
            )));
        }
        let opener: PayStreamOpener = Arc::new(move || {
            let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "zkapi_unreachable",
                    UNREACHABLE_WORDS,
                )
                .with_detail(format!("connecting to cloak-pay on {addr}: {e}"))
            })?;
            let _ = stream.set_read_timeout(Some(PAY_ANSWER_TIMEOUT));
            let _ = stream.set_write_timeout(Some(PAY_ANSWER_TIMEOUT));
            let peer = stream.try_clone().map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "zkapi_unreachable",
                    UNREACHABLE_WORDS,
                )
                .with_detail(format!("holding the cloak-pay connection on {addr}: {e}"))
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
            .map_err(|_| DoorFailure::unreadable_request("the zkAPI chat body is not UTF-8"))?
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
        .map_err(|_| {
            DoorFailure::unreadable_request("the zkAPI request frame did not serialize")
        })?;

        let answer = self.exchange(PayAsk::Request, payload, |_| {}, stop).await?;
        if answer.status == 200 {
            Ok(answer.body.into_bytes())
        } else {
            Err(PayFrameClient::map_error_answer(&answer.body))
        }
    }

    /// Reads the sealed deposit status (`'V'` frame).
    pub async fn view_deposit(&self, include_chain: bool) -> Result<Value, DoorFailure> {
        let payload = serde_json::to_vec(&PayViewPayload {
            chain: include_chain,
        })
        .map_err(|_| DoorFailure::unreadable_request("the zkAPI view frame did not serialize"))?;
        let answer = self
            .exchange(PayAsk::View, payload, |_| {}, std::future::pending())
            .await?;
        if answer.status != 200 {
            return Err(PayFrameClient::map_error_answer(&answer.body));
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
        .map_err(|_| DoorFailure::unreadable_request("the zkAPI call frame did not serialize"))?;
        self.exchange(PayAsk::Call, payload, |_| {}, std::future::pending())
            .await
    }

    /// Fetches available zkAPI models (`'C'` `GET /v1/models`).
    pub async fn list_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let answer = self.money_call("GET", "/v1/models", "").await?;
        if answer.status == 200 {
            Ok(answer.body.into_bytes())
        } else {
            Err(PayFrameClient::map_error_answer(&answer.body))
        }
    }

    /// One money or wallet route, answered in 2xx and read as `T`
    /// (`PayQueue.call`). Any other answer is `zkapi_failed`, whose message is
    /// the Mac's detail: the route, its status and the daemon's reason.
    async fn call_as<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, DoorFailure> {
        let raw_body = body.map(|v| v.to_string()).unwrap_or_default();
        let answer = self.money_call(method, path, &raw_body).await?;
        if !(200..300).contains(&answer.status) {
            let reason = answer_detail(&answer.body)
                .map(|reason| format!(": {reason}"))
                .unwrap_or_default();
            return Err(money_failure(format!(
                "{method} {path} answered {}{reason}",
                answer.status
            )));
        }
        serde_json::from_str(&answer.body)
            .map_err(|_| money_failure(format!("{method} {path}: the answer did not read")))
    }

    /// One read of the deposit, the chain at the latest block, the funding
    /// address, the withdrawal and the leftover ETH (`Payer.refresh`).
    pub async fn read_wallet(&self) -> Result<ZkApiWallet, DoorFailure> {
        let view = serde_json::from_value(self.view_deposit(true).await?)
            .map_err(|_| money_failure("V: the answer did not read".to_string()))?;
        Ok(ZkApiWallet {
            view,
            funding: self.call_as("GET", "/admin/funding/address", None).await?,
            withdrawal: self.call_as("GET", "/admin/withdrawal", None).await?,
            returning: self.call_as("GET", "/admin/return", None).await?,
        })
    }

    /// Reads the wallet, makes the follow calls the read allows, and reads
    /// again when one of them ended a deposit, a withdrawal or a send
    /// (`Payer.refresh`, `carryOn`, `refreshAfterTransition`). A state the
    /// Mac does not go on from gets follow calls only on `retry` (`Payer.retry`),
    /// which also sends a reverted deposit again with its saved amount. A
    /// follow call never signs anew. The second value is why the follow
    /// calls stopped, kept beside the read as the Mac keeps it.
    pub async fn follow_wallet(
        &self,
        retry: bool,
    ) -> Result<(ZkApiWallet, Option<DoorFailure>), DoorFailure> {
        let mut wallet = self.read_wallet().await?;
        if !retry && matches!(wallet.state(), ZkApiState::Failed { .. }) {
            return Ok((wallet, None));
        }
        match self.carry_on(&mut wallet, retry).await {
            Ok(true) => Ok((self.read_wallet().await?, None)),
            Ok(false) => Ok((wallet, None)),
            Err(stop) => Ok((wallet, Some(stop))),
        }
    }

    /// The follow calls one read allows, with the amount, destination and
    /// note the payer saved; true when one of them reached an end.
    async fn carry_on(
        &self,
        wallet: &mut ZkApiWallet,
        allow_revert_reset: bool,
    ) -> Result<bool, DoorFailure> {
        let mut transitioned = false;
        let funding_moving = |phase: &str| matches!(phase, "deposit_pending" | "confirming");
        if (funding_moving(&wallet.funding.phase)
            || (allow_revert_reset && wallet.funding.phase == "reverted"))
            && let Some(amount) = wallet.funding.amount
        {
            let answer: FundingStatus = self
                .call_as("POST", "/admin/funding/deposit", Some(json!({ "amount": amount })))
                .await?;
            transitioned |= answer.phase != wallet.funding.phase && !funding_moving(&answer.phase);
            wallet.funding = answer;
        }
        let withdrawal_moving = |phase: &str| matches!(phase, "withdrawal_pending" | "confirming");
        if withdrawal_moving(&wallet.withdrawal.phase)
            && let (Some(destination), Some(note)) =
                (wallet.withdrawal.destination.clone(), wallet.withdrawal.note_id)
        {
            let answer: WithdrawalStatus = self
                .call_as(
                    "POST",
                    "/admin/withdrawal",
                    Some(json!({ "destination": destination, "note_id": note })),
                )
                .await?;
            transitioned |=
                answer.phase != wallet.withdrawal.phase && !withdrawal_moving(&answer.phase);
            wallet.withdrawal = answer;
        }
        if wallet.returning.phase == "return_pending" {
            let answer: ReturnStatus = self.call_as("POST", "/admin/return", None).await?;
            transitioned |= answer.phase != "return_pending";
            wallet.returning = answer;
        }
        Ok(transitioned)
    }

    /// Quotes a deposit of `micro_usd` millionths of a dollar, priced in ETH
    /// by the payer (`Payer.quoteDeposit`).
    pub async fn quote_funding(&self, micro_usd: u64) -> Result<PayQuote, DoorFailure> {
        self.call_as("POST", "/admin/funding/quote", Some(json!({ "micro_usd": micro_usd })))
            .await
    }

    /// A read-only estimate of the gas a withdrawal needs; it reserves
    /// nothing (`Payer.previewWithdrawal`).
    pub async fn estimate_withdrawal_fee(&self) -> Result<WithdrawalFeeEstimate, DoorFailure> {
        self.call_as("GET", "/cloak/withdrawal/fee", None).await
    }

    /// Quotes the withdrawal of the whole deposit to the payer's own funding
    /// address, never one typed (`Payer.quoteWithdrawal`). A withdrawal that
    /// reverted names its transaction, so the payer retries it. With no note
    /// read, nothing is asked.
    pub async fn quote_withdrawal(&self, wallet: &ZkApiWallet) -> Result<PayQuote, DoorFailure> {
        let note = wallet
            .view
            .wallet
            .note
            .as_ref()
            .map(|note| u64::from(note.note_id))
            .or(wallet.withdrawal.note_id)
            .ok_or_else(unread_failure)?;
        let mut payload = json!({ "destination": wallet.funding.address, "note_id": note });
        if wallet.withdrawal.phase == "reverted"
            && let Some(hash) = wallet.withdrawal.transaction_hash.as_deref().filter(|h| !h.is_empty())
        {
            payload["retry_transaction_hash"] = json!(hash);
        }
        self.call_as("POST", "/admin/withdrawal/quote", Some(payload)).await
    }

    /// Quotes sending `wei` of the funding address's ETH to `destination`, or
    /// all of it less the fee when `wei` is empty (`Payer.quoteTransfer`).
    pub async fn quote_return(&self, destination: &str, wei: &str) -> Result<PayQuote, DoorFailure> {
        if !is_valid_evm_address(destination) {
            return Err(DoorFailure::invalid(ADDRESS_WORDS));
        }
        if !wei.bytes().all(|b| b.is_ascii_digit()) {
            return Err(DoorFailure::invalid(AMOUNT_WORDS));
        }
        self.call_as(
            "POST",
            "/admin/return/quote",
            Some(json!({ "destination": destination, "amount_wei": wei })),
        )
        .await
    }

    /// Approves a quote the person confirmed; the answer is the route's
    /// status, read as the Mac reads it, and its transaction once there is
    /// one (`Payer.confirm`).
    pub async fn approve(&self, route: PayRoute, quote_id: &str) -> Result<Option<String>, DoorFailure> {
        let path = format!("/admin/{}/approve", route.name());
        let body = Some(json!({ "quote_id": quote_id }));
        Ok(match route {
            PayRoute::Funding => self.call_as::<FundingStatus>("POST", &path, body).await?.transaction_hash,
            PayRoute::Withdrawal => self.approve_withdrawal(quote_id).await?.transaction_hash,
            PayRoute::Return => self.call_as::<ReturnStatus>("POST", &path, body).await?.transaction_hash,
        })
    }

    /// Approves a withdrawal quote; the answer is the withdrawal's status as
    /// the approve gives it, which the Mac reads for `waiting_funds` after an
    /// automatic withdrawal (`Payer.confirm`, `ExpiryGuard`).
    pub async fn approve_withdrawal(&self, quote_id: &str) -> Result<WithdrawalStatus, DoorFailure> {
        self.call_as("POST", "/admin/withdrawal/approve", Some(json!({ "quote_id": quote_id })))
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
                    FAILED_WORDS,
                )
                .with_detail("the cloak-pay exchange task ended without a result")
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

/// The deposit as the payer's wallet and the chain at the latest block show
/// it: the answer to `V` (`DepositView`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct DepositView {
    pub wallet: DepositWallet,
    pub chain: Option<DepositChain>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct DepositWallet {
    pub has_note: bool,
    pub pending_request: bool,
    pub note: Option<WalletNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct WalletNote {
    pub note_id: u32,
    /// When anyone may send the deposit to the operator, in seconds since 1970.
    pub expiry_ts: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct DepositChain {
    pub block: u64,
    pub time: u64,
    pub paused: bool,
    /// The funding address's ETH, in wei.
    pub balance_wei: String,
    pub note: Option<ChainNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct ChainNote {
    /// "uninitialized", "active", "pending_withdrawal" or "closed".
    pub status: String,
    pub expiry_ts: u64,
}

/// The payer's Ethereum address and where its deposit is (`FundingStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct FundingStatus {
    pub address: String,
    pub chain_id: u64,
    /// In wei.
    pub eth_balance: String,
    /// The saved deposit, in gwei.
    pub amount: Option<u64>,
    pub phase: String,
    pub deposit_stage: Option<String>,
    pub transaction_hash: Option<String>,
}

/// The deposit's balance and where its withdrawal is (`WithdrawalStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct WithdrawalStatus {
    pub eth_balance: String,
    /// What the deposit holds now, in gwei.
    pub private_balance: u64,
    pub destination: Option<String>,
    pub note_id: Option<u64>,
    pub phase: String,
    pub transaction_hash: Option<String>,
}

/// The funding address's ETH and where a send of it is (`ReturnStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct ReturnStatus {
    pub eth_balance: String,
    pub phase: String,
    pub destination: Option<String>,
    pub transaction_hash: Option<String>,
}

/// The gas a withdrawal needs, read without reserving anything
/// (`WithdrawalFeeEstimate`). Amounts in wei.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct WithdrawalFeeEstimate {
    pub balance_wei: String,
    pub gas_limit: u64,
    pub expected_fee_wei: String,
    pub required_fee_wei: String,
    pub fee_reserve_wei: String,
    pub shortfall_wei: String,
}

/// What the payer would sign if approved before `expires_at` (`PayQuote`).
/// Wei amounts are decimal strings; `amount` is in gwei.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct PayQuote {
    /// The dollars asked for, for a deposit quoted from dollars.
    pub input_micro_usd: Option<u64>,
    pub id: String,
    pub kind: String,
    pub amount: u64,
    pub destination: Option<String>,
    pub note_id: Option<u64>,
    pub principal_wei: String,
    pub required_fee_wei: String,
    pub required_total_wei: String,
    pub shortfall_wei: String,
    /// In milliseconds since 1970.
    pub expires_at: i64,
}

/// The payer's route a quote belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PayRoute {
    Funding,
    Withdrawal,
    Return,
}

impl PayRoute {
    fn name(self) -> &'static str {
        match self {
            Self::Funding => "funding",
            Self::Withdrawal => "withdrawal",
            Self::Return => "return",
        }
    }
}

/// One full read of the zkAPI wallet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkApiWallet {
    pub view: DepositView,
    pub funding: FundingStatus,
    pub withdrawal: WithdrawalStatus,
    pub returning: ReturnStatus,
}

/// Where the deposit is, from one read (`Payer.State`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ZkApiState {
    /// No deposit: the address can be funded, and a deposit made.
    None,
    Depositing { stage: String },
    Ready,
    /// The last request's settlement is unfinished.
    Settling,
    Withdrawing { phase: String },
    /// The chain shows the deposit closed, and no withdrawal of ours took it.
    Taken,
    /// A phase or stage the Mac does not go on from, as the payer named it.
    Failed { phase: String },
}

impl ZkApiWallet {
    /// The state this read gives (`Payer.state`). Windows does not count the
    /// requests out, so a request still out reads as settling, as the Mac
    /// reads one with nothing sending.
    pub fn state(&self) -> ZkApiState {
        let (funding, withdrawal) = (&self.funding, &self.withdrawal);
        match funding.phase.as_str() {
            "ready" | "waiting_funds" | "active" | "withdrawal_pending" | "return_pending" => {}
            "approval_pending" | "deposit_pending" | "confirming" => {
                let stage = funding.deposit_stage.as_deref().unwrap_or("pending");
                return match stage {
                    "pending" | "fee_wait" | "finalizing" | "activating" | "failed_finalizing" => {
                        ZkApiState::Depositing { stage: stage.to_string() }
                    }
                    _ => ZkApiState::Failed { phase: stage.to_string() },
                };
            }
            other => return ZkApiState::Failed { phase: other.to_string() },
        }
        match withdrawal.phase.as_str() {
            "no_note" | "ready" | "complete" => {}
            // Without a saved destination it is only the last request settling.
            "waiting_settlement" if withdrawal.destination.is_none() => {}
            "waiting_settlement" | "quoted" | "waiting_funds" | "withdrawal_pending" | "confirming"
            | "reverted" => {
                return ZkApiState::Withdrawing { phase: withdrawal.phase.clone() };
            }
            other => return ZkApiState::Failed { phase: other.to_string() },
        }
        if !self.view.wallet.has_note {
            return ZkApiState::None;
        }
        let closed = self
            .view
            .chain
            .as_ref()
            .and_then(|chain| chain.note.as_ref())
            .is_some_and(|note| note.status == "closed");
        if closed {
            ZkApiState::Taken
        } else if self.view.wallet.pending_request {
            ZkApiState::Settling
        } else {
            ZkApiState::Ready
        }
    }
}

const FAILED_WORDS: &str =
    "zkAPI Anon Inference couldn't complete this over Tor. Wait a moment and try again.";
const UNREACHABLE_WORDS: &str =
    "Couldn't reach the zkAPI payment service. Stop and start the Sealed VM, then try again.";
/// The connection timed out or ended before the answer finished (`PayStop`'s
/// `timedOut` and `ended`).
const ENDED_WORDS: &str = "The Tor circuit timed out or dropped before the answer finished. The request may have been paid for. Try again.";
const ADDRESS_WORDS: &str = "Enter an Ethereum address: 0x and 40 characters.";
const AMOUNT_WORDS: &str = "Enter an amount in ETH, such as 0.005.";

/// A money or wallet route that answered other than 2xx, or did not read:
/// the Mac's `.failed`, with its detail.
fn money_failure(detail: String) -> DoorFailure {
    DoorFailure::new(StatusCode::BAD_GATEWAY, "zkapi_failed", detail)
}

/// Withdraw pressed with no note read: nothing was asked (`Payer.Stop.unread`).
fn unread_failure() -> DoorFailure {
    DoorFailure::new(
        StatusCode::CONFLICT,
        "zkapi_unread",
        "Cloak hasn't loaded your zkAPI deposit yet, so nothing was sent. Try again.",
    )
}

/// The daemon's reason in a money route's error answer, flat or nested,
/// on one line and at most 160 characters (`PayQueue.answerDetail`).
fn answer_detail(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let error = value.get("error")?;
    let raw = error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))?;
    let cleaned = raw.replace(['\r', '\n'], " ");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(if cleaned.chars().count() > 160 {
        format!("{}…", cleaned.chars().take(160).collect::<String>())
    } else {
        cleaned.to_string()
    })
}

/// No answer came, in time or before the connection ended (`PayStop.unanswered`).
fn unanswered(failure: &DoorFailure) -> bool {
    matches!(failure.code, "pay_stream_closed" | "pay_frame_error" | "provider_failed")
}

/// What one press asked the payer for: a quote sends nothing; an approve
/// may have sent a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayPress {
    Quote,
    Approve,
}

/// What happened to a press and what to do (`Payer.Stop.words`). Only the
/// daemon's own answers are read for a reason.
pub fn press_stop_words(press: PayPress, failure: &DoorFailure) -> String {
    if failure.code == "zkapi_unread" || failure.code == "invalid_request_error" {
        return failure.message.clone();
    }
    let answered = failure.code == "zkapi_failed";
    let detail = failure.message.to_lowercase();
    let fallback = if failure.code == "zkapi_unreachable" {
        UNREACHABLE_WORDS
    } else {
        FAILED_WORDS
    };
    match press {
        PayPress::Quote => {
            if let Some(reason) = answered.then(|| daemon_reason(&detail)).flatten() {
                format!("Nothing was sent. {reason}")
            } else if answered && looks_like_rpc_down(&detail) {
                "Ethereum could not be reached over Tor. Nothing was sent. Wait a moment and try again."
                    .to_string()
            } else if unanswered(failure) {
                "No quote came back over Tor. Nothing was sent. Try again.".to_string()
            } else {
                format!("Nothing was sent. {fallback}")
            }
        }
        PayPress::Approve => {
            if answered
                && (detail.contains("expired") || (detail.contains("quote") && detail.contains("changed")))
            {
                "That 30-second quote changed or expired before it went out. Nothing was sent. Get a new quote to try again."
                    .to_string()
            } else if let Some(reason) = answered.then(|| daemon_reason(&detail)).flatten() {
                reason.to_string()
            } else if answered && looks_like_rpc_down(&detail) {
                "Ethereum could not be reached over Tor. Refresh in a moment to check, then try again."
                    .to_string()
            } else if unanswered(failure) {
                "No answer came back over Tor. The transaction may have been sent. Refresh in a moment to check."
                    .to_string()
            } else {
                fallback.to_string()
            }
        }
    }
}

/// The payer turned the approve away because the quote expired or changed:
/// the review is then expired at once, so its button asks for a new quote.
pub fn quote_went_stale(failure: &DoorFailure) -> bool {
    let detail = failure.message.to_lowercase();
    failure.code == "zkapi_failed"
        && detail.contains("quote")
        && (detail.contains("expired") || detail.contains("changed"))
}

/// Why a read of the wallet stopped (`PayStop.readWords`). A read sends nothing.
pub fn read_stop_words(failure: &DoorFailure) -> String {
    match failure.code {
        "zkapi_unreachable" => UNREACHABLE_WORDS.to_string(),
        _ if unanswered(failure) => {
            "Couldn't load your zkAPI ETH wallet over Tor. Nothing was sent. Try again for a fresh Tor circuit."
                .to_string()
        }
        "funding_required" | "withdrawal_pending" | "busy" | "invalid_model"
        | "model_budget_unavailable" | "tor_down" | "invalid_request_error" | "request_cancelled" => {
            failure.message.clone()
        }
        _ => "Couldn't load your zkAPI Ethereum balance or deposit status over Tor. Wait a moment and try again."
            .to_string(),
    }
}

/// Non-network refusals the daemon also answers as 502, in plain words
/// (`specificDaemonReason`).
fn daemon_reason(lower: &str) -> Option<&'static str> {
    if lower.contains("active deposit")
        || lower.contains("active note")
        || (lower.contains("withdraw") && lower.contains("before"))
    {
        return Some("Withdraw your active zkAPI deposit before sending ETH out of this wallet.");
    }
    if lower.contains("pending")
        && ["transaction", "return", "deposit", "withdrawal", "settlement"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return Some("Wait for your pending transaction or settlement to finish, then try again.");
    }
    if ["insufficient", "shortfall", "exceeds balance", "not enough"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return Some("Not enough ETH in this wallet to cover the amount plus Ethereum Mainnet gas fees.");
    }
    if lower.contains("contract") && lower.contains("address") {
        return Some("Sending to contract addresses isn't supported here. Enter a personal wallet address.");
    }
    if lower.contains("self")
        || lower.contains("same address")
        || (lower.contains("funding address") && lower.contains("destination"))
    {
        return Some("The destination can't be this Cloak wallet.");
    }
    if lower.contains("revert") || lower.contains("simulation") {
        return Some("The transaction would fail on Ethereum Mainnet. Check the balance, address and deposit status.");
    }
    if lower.contains("paused") {
        return Some("Deposits and withdrawals are paused by the zkAPI operator for now.");
    }
    None
}

/// The daemon could not reach Ethereum (`looksLikeRPCUnavailable`).
fn looks_like_rpc_down(lower: &str) -> bool {
    [
        "payment rpc unavailable",
        "dial tcp",
        "context deadline exceeded",
        "connection refused",
        "eof",
        "socks5",
        "tor",
        "tls handshake timeout",
        "403",
        "429",
        "502 bad gateway",
        "503",
        "504",
    ]
    .iter()
    .any(|word| lower.contains(word))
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

    const FUNDING: &str = "0x1111111111111111111111111111111111111111";
    const OTHER: &str = "0x2222222222222222222222222222222222222222";

    fn quote_body(id: &str, kind: &str) -> String {
        json!({
            "id": id, "kind": kind, "amount": 4_000_000u64, "destination": FUNDING, "note_id": 7,
            "principal_wei": "4000000000000000", "required_fee_wei": "300000000000000",
            "required_total_wei": "4300000000000000", "shortfall_wei": "0", "expires_at": 1_795_000_000_000i64
        })
        .to_string()
    }

    /// Each call the fake payer was sent: method, path and body.
    type Calls = Arc<Mutex<Vec<(String, String, String)>>>;

    /// A fake payer answering every route with real-shaped bodies, and the
    /// calls it was sent, in order.
    fn spawn_wallet_payer(funding_phase: &'static str, withdrawal_phase: &'static str) -> (SocketAddr, Calls) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let addr = spawn_mock_pay_server(move |kind, payload, stream| {
            let (status, body) = if kind == b'V' {
                (200, json!({
                    "wallet": {"has_note": true, "pending_request": false, "note": {"note_id": 7, "expiry_ts": 1_795_000_000u64}},
                    "chain": {"block": 1, "time": 1_790_000_000u64, "paused": false, "balance_wei": "5000000000000000",
                              "note": {"status": "active", "expiry_ts": 1_795_000_000u64}}
                }).to_string())
            } else {
                let call: PayCallPayload = serde_json::from_slice(&payload).unwrap();
                seen.lock().unwrap().push((call.method.clone(), call.path.clone(), call.body.clone()));
                match (call.method.as_str(), call.path.as_str()) {
                    ("GET", "/admin/funding/address") | ("POST", "/admin/funding/deposit") => (200, json!({
                        "address": FUNDING, "chain_id": 1, "eth_balance": "5000000000000000", "amount": 4_000_000u64,
                        "phase": funding_phase, "deposit_stage": "finalizing", "transaction_hash": "0xabc"
                    }).to_string()),
                    ("GET", "/admin/withdrawal") | ("POST", "/admin/withdrawal") => (200, json!({
                        "eth_balance": "5000000000000000", "private_balance": 4_000_000u64, "destination": FUNDING,
                        "note_id": 7, "phase": withdrawal_phase, "transaction_hash": "0xdef"
                    }).to_string()),
                    ("GET", "/admin/return") => (200, json!({"eth_balance": "5000000000000000", "phase": "ready"}).to_string()),
                    ("POST", "/admin/withdrawal/quote") => (200, quote_body("wq-1", "withdrawal")),
                    ("POST", "/admin/return/quote") => (200, quote_body("rq-1", "return")),
                    ("POST", "/admin/funding/quote") => (200, quote_body("fq-1", "funding")),
                    ("POST", "/admin/funding/approve") => (502, json!({"error": "quote expired"}).to_string()),
                    _ => (404, String::new()),
                }
            };
            let ans = serde_json::to_vec(&PayAnswerPayload { status, body }).unwrap();
            write_pay_frame(stream, PAY_FRAME_ANSWER, &ans).unwrap();
        });
        (addr, calls)
    }

    #[tokio::test]
    async fn a_withdrawal_goes_to_the_funding_address_and_names_a_reverted_transaction() {
        let (addr, calls) = spawn_wallet_payer("active", "reverted");
        let client = ZkApiClient::connect_tcp(addr).unwrap();
        let (wallet, stop) = client.follow_wallet(false).await.unwrap();
        assert!(stop.is_none());
        assert_eq!(wallet.state(), ZkApiState::Withdrawing { phase: "reverted".to_string() });

        let quote = client.quote_withdrawal(&wallet).await.unwrap();
        assert_eq!((quote.id.as_str(), quote.expires_at), ("wq-1", 1_795_000_000_000));
        let calls = calls.lock().unwrap();
        let (_, _, body) = calls.iter().find(|(_, path, _)| path == "/admin/withdrawal/quote").unwrap();
        let sent: Value = serde_json::from_str(body).unwrap();
        assert_eq!(sent, json!({"destination": FUNDING, "note_id": 7, "retry_transaction_hash": "0xdef"}));
    }

    #[tokio::test]
    async fn a_moving_deposit_gets_its_follow_call_with_the_saved_amount() {
        let (addr, calls) = spawn_wallet_payer("deposit_pending", "no_note");
        let client = ZkApiClient::connect_tcp(addr).unwrap();
        let (wallet, _) = client.follow_wallet(false).await.unwrap();
        assert_eq!(wallet.state(), ZkApiState::Depositing { stage: "finalizing".to_string() });
        let calls = calls.lock().unwrap();
        let follow: Vec<_> = calls.iter().filter(|(method, _, _)| method == "POST").collect();
        assert_eq!(follow.len(), 1);
        assert_eq!((follow[0].1.as_str(), follow[0].2.as_str()), ("/admin/funding/deposit", r#"{"amount":4000000}"#));
    }

    #[tokio::test]
    async fn quotes_read_as_quotes_and_a_stale_approve_is_seen_as_stale() {
        let (addr, _) = spawn_wallet_payer("active", "ready");
        let client = ZkApiClient::connect_tcp(addr).unwrap();
        assert_eq!(client.quote_funding(500_000).await.unwrap().id, "fq-1");
        assert_eq!(client.quote_return(OTHER, "").await.unwrap().id, "rq-1");
        assert_eq!(client.quote_return("bad-addr", "100").await.unwrap_err().code, "invalid_request_error");
        assert_eq!(client.quote_return(OTHER, "1.5").await.unwrap_err().code, "invalid_request_error");

        let stale = client.approve(PayRoute::Funding, "fq-1").await.unwrap_err();
        assert!(quote_went_stale(&stale));
        assert!(!quote_went_stale(&DoorFailure::new(StatusCode::BAD_GATEWAY, "zkapi_failed", "POST answered 502: paused")));
    }

    #[tokio::test]
    async fn a_withdrawal_with_no_note_read_asks_nothing() {
        let (addr, calls) = spawn_wallet_payer("active", "ready");
        let client = ZkApiClient::connect_tcp(addr).unwrap();
        let (mut wallet, _) = client.follow_wallet(false).await.unwrap();
        wallet.view.wallet.note = None;
        wallet.withdrawal.note_id = None;
        assert_eq!(client.quote_withdrawal(&wallet).await.unwrap_err().code, "zkapi_unread");
        assert!(!calls.lock().unwrap().iter().any(|(_, path, _)| path == "/admin/withdrawal/quote"));
    }

    #[test]
    fn states_follow_the_payer_phases() {
        let wallet = |funding: &str, stage: Option<&str>, withdrawal: &str, destination: Option<&str>, pending: bool, closed: bool| ZkApiWallet {
            view: DepositView {
                wallet: DepositWallet { has_note: true, pending_request: pending, note: None },
                chain: Some(DepositChain {
                    block: 1, time: 1, paused: false, balance_wei: "0".to_string(),
                    note: Some(ChainNote { status: if closed { "closed" } else { "active" }.to_string(), expiry_ts: 1 }),
                }),
            },
            funding: FundingStatus {
                address: FUNDING.to_string(), chain_id: 1, eth_balance: "0".to_string(), amount: None,
                phase: funding.to_string(), deposit_stage: stage.map(str::to_string), transaction_hash: None,
            },
            withdrawal: WithdrawalStatus {
                eth_balance: "0".to_string(), private_balance: 0, destination: destination.map(str::to_string),
                note_id: None, phase: withdrawal.to_string(), transaction_hash: None,
            },
            returning: ReturnStatus { eth_balance: "0".to_string(), phase: "ready".to_string(), destination: None, transaction_hash: None },
        };
        assert_eq!(wallet("confirming", None, "ready", None, false, false).state(), ZkApiState::Depositing { stage: "pending".to_string() });
        assert_eq!(wallet("confirming", Some("odd"), "ready", None, false, false).state(), ZkApiState::Failed { phase: "odd".to_string() });
        assert_eq!(wallet("mystery", None, "ready", None, false, false).state(), ZkApiState::Failed { phase: "mystery".to_string() });
        assert_eq!(wallet("active", None, "waiting_settlement", None, true, false).state(), ZkApiState::Settling);
        assert_eq!(
            wallet("active", None, "waiting_settlement", Some(FUNDING), false, false).state(),
            ZkApiState::Withdrawing { phase: "waiting_settlement".to_string() }
        );
        assert_eq!(wallet("active", None, "complete", None, false, true).state(), ZkApiState::Taken);
        assert_eq!(wallet("active", None, "ready", None, false, false).state(), ZkApiState::Ready);
    }
}
