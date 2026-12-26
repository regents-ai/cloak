use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use cloak_core::{VSOCK_PORT_PAY, is_valid_evm_address};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::DoorFailure;

pub const PAY_VSOCK_PORT: u32 = VSOCK_PORT_PAY;
pub const PAY_MAX_FRAME_BYTES: usize = 16 << 20;
pub const PAY_FRAME_HELD: u8 = b'H';
pub const PAY_FRAME_ANSWER: u8 = b'A';
const PAY_ANSWER_TIMEOUT: Duration = Duration::from_secs(600);

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PayAsk { Request = b'R', Call = b'C', View = b'V' }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayRequestPayload { pub identity: String, pub body: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayCallPayload { pub method: String, pub path: String, pub body: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayViewPayload { pub chain: bool }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayHeldEvent { pub held: bool }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayAnswerPayload { pub status: u16, pub body: String }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayEvent { Held(PayHeldEvent), Answer(PayAnswerPayload) }

/// Framed binary client for `cloak-pay` (`CloakHost/Pay.swift` 1:1 wire protocol).
pub struct PayFrameClient;

impl PayFrameClient {
    pub fn exchange_stream<S: Read + Write + ?Sized, F: FnMut(PayHeldEvent)>(
        stream: &mut S,
        ask: PayAsk,
        payload: &[u8],
        mut on_held: F,
    ) -> Result<PayAnswerPayload, DoorFailure> {
        if payload.len() > PAY_MAX_FRAME_BYTES {
            return Err(DoorFailure::new(StatusCode::PAYLOAD_TOO_LARGE, "pay_frame_too_large",
                "This request is too large for zkAPI Anon Inference, so nothing was sent. Shorten it or remove attachments, then send again.")
                .with_detail("the request is over cloak-pay's 16 MiB frame limit"));
        }
        write_pay_frame(stream, ask as u8, payload).map_err(|e| {
            DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "pay_stream_closed", UNREACHABLE_WORDS)
                .with_detail(format!("cloak-pay closed before taking the request: {e}"))
        })?;
        let failed = |code: &'static str, detail: String| DoorFailure::new(StatusCode::BAD_GATEWAY, code, FAILED_WORDS).with_detail(detail);
        loop {
            let Some((kind, frame)) = read_pay_frame(stream).map_err(|e| {
                DoorFailure::new(StatusCode::BAD_GATEWAY, "pay_frame_error", ENDED_WORDS).with_detail(format!("reading a frame from cloak-pay: {e}"))
            })? else {
                return Err(DoorFailure::new(StatusCode::BAD_GATEWAY, "pay_stream_closed", ENDED_WORDS).with_detail("cloak-pay closed before answering"));
            };
            match kind {
                PAY_FRAME_HELD if ask == PayAsk::Request => {
                    on_held(serde_json::from_slice(&frame).map_err(|_| failed("pay_invalid_held", "cloak-pay's hold frame did not read".into()))?);
                }
                PAY_FRAME_ANSWER => {
                    return serde_json::from_slice(&frame).map_err(|_| failed("pay_invalid_answer", "cloak-pay's answer frame did not read".into()));
                }
                other => return Err(failed("pay_unknown_frame", format!("cloak-pay sent unexpected frame 0x{other:02x}"))),
            }
        }
    }

    pub fn map_error_answer(body: &str) -> DoorFailure {
        let code = serde_json::from_str::<Value>(body).ok()
            .and_then(|v| v.pointer("/error/code").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        match code.as_str() {
            "funding_required" => DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "funding_required", "Make a zkAPI deposit in Private Cloud, then try again."),
            "withdrawal_pending" => DoorFailure::new(StatusCode::CONFLICT, "withdrawal_pending", "The deposit is being withdrawn, so it can't pay for requests now."),
            "busy" | "wallet_conflict" => DoorFailure::new(StatusCode::TOO_MANY_REQUESTS, "busy", "zkAPI Anon Inference is busy with another request. Try again in a moment."),
            "invalid_model" => DoorFailure::new(StatusCode::NOT_FOUND, "invalid_model", "The service can't use this model now. Pick another model."),
            "model_budget_unavailable" => DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "model_budget_unavailable", "This model isn't available for your active deposit (balance may be below its temporary hold, or the model is no longer priced). Pick another model, or withdraw and deposit more ETH."),
            "anonymous_access_failed" | "model_policy_unavailable" => DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "tor_down", "Tor couldn't reach the zkAPI service (slow or blocked Tor exit). Try again to switch to a fresh Tor circuit."),
            "invalid_request_error" | "invalid_body" | "invalid_frame" => DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request_error", "The service declined the request."),
            "upstream_error" | "invalid_upstream_response" | "stream_unavailable" => DoorFailure::new(StatusCode::BAD_GATEWAY, "provider_failed", "The provider or Tor exit failed. The request may have been paid for. Try again for a fresh Tor circuit."),
            "request_cancelled" => DoorFailure::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled", "The request was stopped."),
            _ => DoorFailure::new(StatusCode::BAD_GATEWAY, "zkapi_failed", FAILED_WORDS),
        }
    }
}

pub fn read_pay_frame<R: Read + ?Sized>(r: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> { crate::sender::read_wire_frame(r) }
pub fn write_pay_frame<W: Write + ?Sized>(w: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> { crate::sender::write_wire_frame(w, kind, payload) }

pub trait PayStream: Read + Write + Send {}
impl<T: Read + Write + Send> PayStream for T {}

pub struct PayConnection {
    pub stream: Box<dyn PayStream>,
    pub hang_up: Box<dyn FnOnce() + Send>,
}

pub type PayStreamOpener = Arc<dyn Fn() -> Result<PayConnection, DoorFailure> + Send + Sync>;

#[derive(Default)]
pub(crate) struct PayLine {
    stopped: bool,
    hang_up: Option<Box<dyn FnOnce() + Send>>,
}

impl PayLine {
    pub(crate) fn opened(&mut self, hang_up: Box<dyn FnOnce() + Send>) -> bool {
        if self.stopped { hang_up(); return false; }
        self.hang_up = Some(hang_up);
        true
    }
    pub(crate) fn stop(&mut self) {
        self.stopped = true;
        if let Some(h) = self.hang_up.take() { h(); }
    }
}

fn stopped_failure() -> DoorFailure {
    DoorFailure::new(StatusCode::REQUEST_TIMEOUT, "request_stopped", "The zkAPI request was stopped before it finished.")
}

#[derive(Clone)]
pub struct ZkApiClient {
    opener: PayStreamOpener,
    active_requests: Arc<AtomicUsize>,
}

struct ActiveRequestGuard(Arc<AtomicUsize>);
impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn wait_cancel_rx(mut rx: tokio::sync::watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

struct StoppableTcpStream { stream: TcpStream, stopped: Arc<AtomicBool>, deadline: Instant }
impl Read for StoppableTcpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.stopped.load(Ordering::Acquire) { return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stopped")); }
            match self.stream.read(buf) {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if self.stopped.load(Ordering::Acquire) { return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stopped")); }
                    if Instant::now() >= self.deadline { return Err(e); }
                }
                other => return other,
            }
        }
    }
}
impl Write for StoppableTcpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> { self.stream.write(buf) }
    fn flush(&mut self) -> io::Result<()> { self.stream.flush() }
}

#[cfg(unix)]
struct StoppableUnixStream {
    stream: std::os::unix::net::UnixStream,
    stopped: Arc<AtomicBool>,
    deadline: Instant,
}
#[cfg(unix)]
impl Read for StoppableUnixStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stopped"));
            }
            match self.stream.read(buf) {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if self.stopped.load(Ordering::Acquire) {
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stopped"));
                    }
                    if Instant::now() >= self.deadline {
                        return Err(e);
                    }
                }
                other => return other,
            }
        }
    }
}
#[cfg(unix)]
impl Write for StoppableUnixStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(unix)]
fn check_owner_unix_socket(path: &std::path::Path) -> Result<(), DoorFailure> {
    use std::os::unix::fs::FileTypeExt;
    cloak_core::storage::reject_symlink_path(path).map_err(|e| {
        DoorFailure::invalid(UNREACHABLE_WORDS)
            .with_detail(format!("refused unsafe cloak-pay socket {}: {e}", path.display()))
    })?;
    let is_sock = std::fs::symlink_metadata(path)
        .ok()
        .is_some_and(|m| m.file_type().is_socket());
    if !is_sock || !cloak_core::storage::unix_socket_owned_by_self(path) {
        return Err(DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "zkapi_unreachable",
            UNREACHABLE_WORDS,
        )
        .with_detail(format!(
            "cloak-pay socket is missing or not owned by this user: {}",
            path.display()
        )));
    }
    Ok(())
}

impl ZkApiClient {
    pub fn with_opener(opener: PayStreamOpener) -> Self {
        Self {
            opener,
            active_requests: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn has_active_requests(&self) -> bool {
        self.active_requests.load(Ordering::Acquire) > 0
    }

    pub fn connect_tcp(addr: SocketAddr) -> Result<Self, DoorFailure> {
        if !addr.ip().is_loopback() {
            return Err(DoorFailure::invalid(UNREACHABLE_WORDS).with_detail(format!("refused a cloak-pay address off this device: {addr}")));
        }
        Ok(Self::with_opener(Arc::new(move || {
            let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| {
                DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "zkapi_unreachable", UNREACHABLE_WORDS).with_detail(format!("connecting to cloak-pay on {addr}: {e}"))
            })?;
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = stream.set_write_timeout(Some(PAY_ANSWER_TIMEOUT));
            let peer = stream.try_clone().map_err(|e| {
                DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "zkapi_unreachable", UNREACHABLE_WORDS).with_detail(format!("holding the cloak-pay connection on {addr}: {e}"))
            })?;
            let stopped = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stopped);
            let wrapped = StoppableTcpStream { stream, stopped, deadline: Instant::now() + PAY_ANSWER_TIMEOUT };
            Ok(PayConnection { stream: Box::new(wrapped), hang_up: Box::new(move || { stop_flag.store(true, Ordering::Release); let _ = peer.shutdown(Shutdown::Write); let _ = peer.shutdown(Shutdown::Both); }) })
        })))
    }

    #[cfg(unix)]
    pub fn connect_unix(path: std::path::PathBuf) -> Result<Self, DoorFailure> {
        check_owner_unix_socket(&path)?;
        Ok(Self::with_opener(Arc::new(move || {
            check_owner_unix_socket(&path)?;
            let stream = std::os::unix::net::UnixStream::connect(&path).map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "zkapi_unreachable",
                    UNREACHABLE_WORDS,
                )
                .with_detail(format!("connecting to cloak-pay on {}: {e}", path.display()))
            })?;
            Self::unix_connection(stream)
        })))
    }

    /// Apply the same deadlines and cancellation to Unix and VM sockets.
    #[cfg(unix)]
    pub fn unix_connection(stream: std::os::unix::net::UnixStream) -> Result<PayConnection, DoorFailure> {
        let unavailable = |e: std::io::Error| DoorFailure::unavailable("zkapi_unreachable", UNREACHABLE_WORDS).with_detail(e.to_string());
        stream.set_nonblocking(false).map_err(unavailable)?;
        stream.set_read_timeout(Some(Duration::from_millis(200))).map_err(unavailable)?;
        stream.set_write_timeout(Some(PAY_ANSWER_TIMEOUT)).map_err(unavailable)?;
        let peer = stream.try_clone().map_err(unavailable)?;
        let stopped = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stopped);
        let wrapped = StoppableUnixStream {
            stream,
            stopped,
            deadline: Instant::now() + PAY_ANSWER_TIMEOUT,
        };
        Ok(PayConnection {
            stream: Box::new(wrapped),
            hang_up: Box::new(move || {
                stop_flag.store(true, Ordering::Release);
                let _ = peer.shutdown(Shutdown::Write);
                let _ = peer.shutdown(Shutdown::Both);
            }),
        })
    }

    pub async fn chat_completion(&self, openai_body: &[u8], identity: &str, stop: impl Future<Output = ()>) -> Result<Vec<u8>, DoorFailure> {
        self.active_requests.fetch_add(1, Ordering::AcqRel);
        let _active_guard = ActiveRequestGuard(Arc::clone(&self.active_requests));
        let body = std::str::from_utf8(openai_body).map_err(|_| DoorFailure::unreadable_request("the zkAPI chat body is not UTF-8"))?.to_string();
        let payload = serde_json::to_vec(&PayRequestPayload { identity: identity.to_string(), body })
            .map_err(|_| DoorFailure::unreadable_request("the zkAPI request frame did not serialize"))?;
        let ans = self.exchange(PayAsk::Request, payload, |_| {}, stop).await?;
        if ans.status == 200 { Ok(ans.body.into_bytes()) } else { Err(PayFrameClient::map_error_answer(&ans.body)) }
    }

    pub async fn view_deposit(&self, include_chain: bool) -> Result<Value, DoorFailure> {
        self.view_deposit_with_stop(include_chain, std::future::pending()).await
    }

    pub async fn view_deposit_until(
        &self,
        include_chain: bool,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DoorFailure> {
        self.view_deposit_with_stop(include_chain, wait_cancel_rx(stop)).await
    }

    async fn view_deposit_with_stop(&self, include_chain: bool, stop: impl Future<Output = ()>) -> Result<Value, DoorFailure> {
        let payload = serde_json::to_vec(&PayViewPayload { chain: include_chain })
            .map_err(|_| DoorFailure::unreadable_request("the zkAPI view frame did not serialize"))?;
        let ans = self.exchange(PayAsk::View, payload, |_| {}, stop).await?;
        if ans.status != 200 { return Err(PayFrameClient::map_error_answer(&ans.body)); }
        serde_json::from_str(&ans.body).map_err(|_| DoorFailure::invalid_upstream())
    }

    pub async fn money_call(&self, method: &str, path: &str, body: &str) -> Result<PayAnswerPayload, DoorFailure> {
        self.money_call_with_stop(method, path, body, std::future::pending()).await
    }

    pub async fn money_call_until(
        &self,
        method: &str,
        path: &str,
        body: &str,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<PayAnswerPayload, DoorFailure> {
        self.money_call_with_stop(method, path, body, wait_cancel_rx(stop)).await
    }

    async fn money_call_with_stop(
        &self,
        method: &str,
        path: &str,
        body: &str,
        stop: impl Future<Output = ()>,
    ) -> Result<PayAnswerPayload, DoorFailure> {
        let payload = serde_json::to_vec(&PayCallPayload { method: method.into(), path: path.into(), body: body.into() })
            .map_err(|_| DoorFailure::unreadable_request("the zkAPI call frame did not serialize"))?;
        self.exchange(PayAsk::Call, payload, |_| {}, stop).await
    }

    pub async fn list_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let ans = self.money_call("GET", "/v1/models", "").await?;
        if ans.status == 200 { Ok(ans.body.into_bytes()) } else { Err(PayFrameClient::map_error_answer(&ans.body)) }
    }

    async fn call_as<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<Value>) -> Result<T, DoorFailure> {
        self.call_as_with_stop(method, path, body, std::future::pending()).await
    }

    async fn call_as_until<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<T, DoorFailure> {
        self.call_as_with_stop(method, path, body, wait_cancel_rx(stop)).await
    }

    async fn call_as_with_stop<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        stop: impl Future<Output = ()>,
    ) -> Result<T, DoorFailure> {
        let ans = self.money_call_with_stop(method, path, &body.map(|v| v.to_string()).unwrap_or_default(), stop).await?;
        if !(200..300).contains(&ans.status) {
            let reason = answer_detail(&ans.body).map(|r| format!(": {r}")).unwrap_or_default();
            return Err(money_failure(format!("{method} {path} answered {}{reason}", ans.status)));
        }
        serde_json::from_str(&ans.body).map_err(|_| money_failure(format!("{method} {path}: the answer did not read")))
    }

    pub async fn read_wallet(&self) -> Result<ZkApiWallet, DoorFailure> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        self.read_wallet_until(rx).await
    }

    pub async fn read_wallet_until(
        &self,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<ZkApiWallet, DoorFailure> {
        let view = serde_json::from_value(self.view_deposit_until(true, stop.clone()).await?)
            .map_err(|_| money_failure("V: the answer did not read".into()))?;
        Ok(ZkApiWallet {
            view,
            funding: self.call_as_until("GET", "/admin/funding/address", None, stop.clone()).await?,
            withdrawal: self.call_as_until("GET", "/admin/withdrawal", None, stop.clone()).await?,
            returning: self.call_as_until("GET", "/admin/return", None, stop).await?,
        })
    }

    pub async fn follow_wallet(&self, retry: bool) -> Result<(ZkApiWallet, Option<DoorFailure>), DoorFailure> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        self.follow_wallet_until(retry, rx).await
    }

    pub async fn follow_wallet_until(
        &self,
        retry: bool,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(ZkApiWallet, Option<DoorFailure>), DoorFailure> {
        let mut wallet = self.read_wallet_until(stop.clone()).await?;
        if !retry && matches!(wallet.state(), ZkApiState::Failed { .. }) { return Ok((wallet, None)); }
        match self.carry_on(&mut wallet, retry, stop.clone()).await {
            Ok(true) => Ok((self.read_wallet_until(stop).await?, None)),
            Ok(false) => Ok((wallet, None)),
            Err(stop_err) if stop_err.code == "request_stopped" => Err(stop_err),
            Err(stop_err) => Ok((wallet, Some(stop_err))),
        }
    }

    async fn carry_on(
        &self,
        wallet: &mut ZkApiWallet,
        allow_revert_reset: bool,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<bool, DoorFailure> {
        let mut transitioned = false;
        let funding_moving = |p: &str| matches!(p, "approval_pending" | "deposit_pending" | "confirming");
        if (funding_moving(&wallet.funding.phase) || (allow_revert_reset && wallet.funding.phase == "reverted"))
            && let Some(amount) = wallet.funding.amount
        {
            let ans: FundingStatus = self
                .call_as_until("POST", "/admin/funding/deposit", Some(json!({"amount": amount})), stop.clone())
                .await?;
            transitioned |= ans.phase != wallet.funding.phase && !funding_moving(&ans.phase);
            wallet.funding = ans;
        }
        let withdrawal_moving = |p: &str| matches!(p, "withdrawal_pending" | "confirming");
        if (withdrawal_moving(&wallet.withdrawal.phase) || (allow_revert_reset && wallet.withdrawal.phase == "reverted"))
            && let (Some(dest), Some(note)) = (wallet.withdrawal.destination.clone(), wallet.withdrawal.note_id)
        {
            let mut payload = json!({"destination": dest, "note_id": note});
            if allow_revert_reset
                && wallet.withdrawal.phase == "reverted"
                && let Some(hash) = wallet.withdrawal.transaction_hash.as_deref().filter(|h| !h.is_empty())
            {
                payload["retry_transaction_hash"] = json!(hash);
            }
            let ans: WithdrawalStatus = self.call_as_until("POST", "/admin/withdrawal", Some(payload), stop.clone()).await?;
            transitioned |= ans.phase != wallet.withdrawal.phase && !withdrawal_moving(&ans.phase);
            wallet.withdrawal = ans;
        }
        let return_moving = |p: &str| matches!(p, "return_pending" | "confirming");
        if return_moving(&wallet.returning.phase) || (allow_revert_reset && wallet.returning.phase == "reverted") {
            let ans: ReturnStatus = self.call_as_until("POST", "/admin/return", None, stop).await?;
            transitioned |= ans.phase != wallet.returning.phase && !return_moving(&ans.phase);
            wallet.returning = ans;
        }
        Ok(transitioned)
    }

    pub async fn quote_funding(&self, micro_usd: u64) -> Result<PayQuote, DoorFailure> {
        self.call_as("POST", "/admin/funding/quote", Some(json!({"micro_usd": micro_usd}))).await
    }

    pub async fn estimate_withdrawal_fee(&self) -> Result<WithdrawalFeeEstimate, DoorFailure> {
        self.call_as("GET", "/cloak/withdrawal/fee", None).await
    }

    pub async fn estimate_withdrawal_fee_until(
        &self,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<WithdrawalFeeEstimate, DoorFailure> {
        self.call_as_until("GET", "/cloak/withdrawal/fee", None, stop).await
    }

    pub async fn quote_withdrawal(&self, wallet: &ZkApiWallet) -> Result<PayQuote, DoorFailure> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        self.quote_withdrawal_until(wallet, rx).await
    }

    pub async fn quote_withdrawal_until(
        &self,
        wallet: &ZkApiWallet,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<PayQuote, DoorFailure> {
        let note = wallet.view.wallet.note.as_ref().map(|n| u64::from(n.note_id)).or(wallet.withdrawal.note_id).ok_or_else(unread_failure)?;
        let mut payload = json!({"destination": wallet.funding.address, "note_id": note});
        if wallet.withdrawal.phase == "reverted"
            && let Some(hash) = wallet.withdrawal.transaction_hash.as_deref().filter(|h| !h.is_empty())
        {
            payload["retry_transaction_hash"] = json!(hash);
        }
        self.call_as_until("POST", "/admin/withdrawal/quote", Some(payload), stop).await
    }

    pub async fn quote_return(&self, destination: &str, wei: &str) -> Result<PayQuote, DoorFailure> {
        if !is_valid_evm_address(destination) { return Err(DoorFailure::invalid(ADDRESS_WORDS)); }
        if !wei.bytes().all(|b| b.is_ascii_digit()) { return Err(DoorFailure::invalid(AMOUNT_WORDS)); }
        self.call_as("POST", "/admin/return/quote", Some(json!({"destination": destination, "amount_wei": wei}))).await
    }

    pub async fn approve(&self, route: PayRoute, quote_id: &str) -> Result<Option<String>, DoorFailure> {
        let path = format!("/admin/{}/approve", route.name());
        let body = Some(json!({"quote_id": quote_id}));
        Ok(match route {
            PayRoute::Funding => self.call_as::<FundingStatus>("POST", &path, body).await?.transaction_hash,
            PayRoute::Withdrawal => self.approve_withdrawal(quote_id).await?.transaction_hash,
            PayRoute::Return => self.call_as::<ReturnStatus>("POST", &path, body).await?.transaction_hash,
        })
    }

    pub async fn approve_withdrawal(&self, quote_id: &str) -> Result<WithdrawalStatus, DoorFailure> {
        self.call_as("POST", "/admin/withdrawal/approve", Some(json!({"quote_id": quote_id}))).await
    }

    async fn exchange<F: FnMut(PayHeldEvent) + Send + 'static>(
        &self, ask: PayAsk, payload: Vec<u8>, on_held: F, stop: impl Future<Output = ()>,
    ) -> Result<PayAnswerPayload, DoorFailure> {
        let (opener, line) = (Arc::clone(&self.opener), Arc::new(Mutex::new(PayLine::default())));
        let thread_line = Arc::clone(&line);
        let exchange = async move {
            tokio::task::spawn_blocking(move || {
                let PayConnection { mut stream, hang_up } = opener()?;
                if !thread_line.lock().unwrap_or_else(PoisonError::into_inner).opened(hang_up) {
                    return Err(stopped_failure());
                }
                PayFrameClient::exchange_stream(&mut *stream, ask, &payload, on_held)
            }).await.map_err(|_| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "zkapi_task_failed", FAILED_WORDS)
                .with_detail("the cloak-pay exchange task ended without a result"))?
        };
        tokio::select! {
            biased;
            () = stop => { line.lock().unwrap_or_else(PoisonError::into_inner).stop(); Err(stopped_failure()) }
            finished = exchange => finished,
        }
    }
}

macro_rules! pay_dto {
    ($(#[$meta:meta])* pub struct $name:ident { $(pub $f:ident: $t:ty),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
        pub struct $name { $(pub $f: $t),* }
    };
}

pay_dto!(pub struct DepositView { pub wallet: DepositWallet, pub chain: Option<DepositChain> });
pay_dto!(pub struct DepositWallet { pub has_note: bool, pub pending_request: bool, pub note: Option<WalletNote> });
pay_dto!(pub struct WalletNote { pub note_id: u32, pub expiry_ts: u64 });
pay_dto!(pub struct DepositChain { pub block: u64, pub time: u64, pub paused: bool, pub balance_wei: String, pub note: Option<ChainNote> });
pay_dto!(pub struct ChainNote { pub status: String, pub expiry_ts: u64 });
pay_dto!(pub struct FundingStatus { pub address: String, pub chain_id: u64, pub eth_balance: String, pub amount: Option<u64>, pub phase: String, pub deposit_stage: Option<String>, pub transaction_hash: Option<String> });
pay_dto!(pub struct WithdrawalStatus { pub eth_balance: String, pub private_balance: u64, pub destination: Option<String>, pub note_id: Option<u64>, pub phase: String, pub transaction_hash: Option<String> });
pay_dto!(pub struct ReturnStatus { pub eth_balance: String, pub phase: String, pub destination: Option<String>, pub transaction_hash: Option<String> });
pay_dto!(pub struct WithdrawalFeeEstimate { pub balance_wei: String, pub gas_limit: u64, pub expected_fee_wei: String, pub required_fee_wei: String, pub fee_reserve_wei: String, pub shortfall_wei: String });
pay_dto!(pub struct PayQuote { pub input_micro_usd: Option<u64>, pub id: String, pub kind: String, pub amount: u64, pub destination: Option<String>, pub note_id: Option<u64>, pub principal_wei: String, pub required_fee_wei: String, pub required_total_wei: String, pub shortfall_wei: String, pub expires_at: i64 });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PayRoute { Funding, Withdrawal, Return }
impl PayRoute {
    fn name(self) -> &'static str { match self { Self::Funding => "funding", Self::Withdrawal => "withdrawal", Self::Return => "return" } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkApiWallet { pub view: DepositView, pub funding: FundingStatus, pub withdrawal: WithdrawalStatus, pub returning: ReturnStatus }

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ZkApiState { None, Depositing { stage: String }, Ready, Settling, Withdrawing { phase: String }, Taken, Failed { phase: String } }

impl ZkApiWallet {
    pub fn state(&self) -> ZkApiState {
        let (funding, withdrawal) = (&self.funding, &self.withdrawal);
        match funding.phase.as_str() {
            "ready" | "waiting_funds" | "active" | "withdrawal_pending" | "return_pending" => {}
            "approval_pending" | "deposit_pending" | "confirming" => {
                let stage = funding.deposit_stage.as_deref().unwrap_or("pending");
                return match stage {
                    "pending" | "fee_wait" | "finalizing" | "activating" | "failed_finalizing" => ZkApiState::Depositing { stage: stage.into() },
                    _ => ZkApiState::Failed { phase: stage.into() },
                };
            }
            "reverted" => return ZkApiState::Depositing { stage: "reverted".into() },
            other => return ZkApiState::Failed { phase: other.into() },
        }
        match withdrawal.phase.as_str() {
            "no_note" | "ready" | "complete" => {}
            "waiting_settlement" if withdrawal.destination.is_none() => {}
            "waiting_settlement" | "quoted" | "waiting_funds" | "withdrawal_pending" | "confirming" | "reverted" => {
                return ZkApiState::Withdrawing { phase: withdrawal.phase.clone() };
            }
            other => return ZkApiState::Failed { phase: other.into() },
        }
        match self.returning.phase.as_str() {
            "ready" | "complete" | "idle" | "" => {}
            "quoted" | "waiting_funds" | "return_pending" | "confirming" | "reverted" => {
                return ZkApiState::Withdrawing { phase: self.returning.phase.clone() };
            }
            other => return ZkApiState::Failed { phase: other.into() },
        }
        if !self.view.wallet.has_note { return ZkApiState::None; }
        let closed = self.view.chain.as_ref().and_then(|c| c.note.as_ref()).is_some_and(|n| n.status == "closed");
        if closed { ZkApiState::Taken } else if self.view.wallet.pending_request { ZkApiState::Settling } else { ZkApiState::Ready }
    }
}

const FAILED_WORDS: &str = "zkAPI Anon Inference couldn't complete this over Tor. Wait a moment and try again.";
const UNREACHABLE_WORDS: &str = "Couldn't reach the zkAPI payment service. Stop and start the Sealed VM, then try again.";
const ENDED_WORDS: &str = "The Tor circuit timed out or dropped before the answer finished. The request may have been paid for. Try again.";
const ADDRESS_WORDS: &str = "Enter an Ethereum address: 0x and 40 characters.";
const AMOUNT_WORDS: &str = "Enter an amount in ETH, such as 0.005.";

fn money_failure(detail: String) -> DoorFailure { DoorFailure::new(StatusCode::BAD_GATEWAY, "zkapi_failed", detail) }
fn unread_failure() -> DoorFailure { DoorFailure::new(StatusCode::CONFLICT, "zkapi_unread", "Cloak hasn't loaded your zkAPI deposit yet, so nothing was sent. Try again.") }
fn unanswered(f: &DoorFailure) -> bool { matches!(f.code, "pay_stream_closed" | "pay_frame_error" | "provider_failed") }

fn answer_detail(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let err = v.get("error")?;
    let raw = err.as_str().or_else(|| err.get("message").and_then(Value::as_str))?;
    let cleaned = raw.replace(['\r', '\n'], " ");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() { return None; }
    Some(if cleaned.chars().count() > 160 { format!("{}…", cleaned.chars().take(160).collect::<String>()) } else { cleaned.to_string() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayPress { Quote, Approve }

pub fn press_stop_words(press: PayPress, failure: &DoorFailure) -> String {
    if failure.code == "request_stopped" {
        return match press {
            PayPress::Quote => "Cancelled. Nothing was sent.".into(),
            PayPress::Approve => "Withdrawal approval was stopped. Refresh to check status.".into(),
        };
    }
    if failure.code == "zkapi_unread" || failure.code == "invalid_request_error" { return failure.message.clone(); }
    let (answered, detail) = (failure.code == "zkapi_failed", failure.message.to_lowercase());
    let fallback = if failure.code == "zkapi_unreachable" { UNREACHABLE_WORDS } else { FAILED_WORDS };
    match press {
        PayPress::Quote => {
            if let Some(r) = answered.then(|| daemon_reason(&detail)).flatten() { format!("Nothing was sent. {r}") }
            else if answered && looks_like_rpc_down(&detail) { "Ethereum could not be reached over Tor. Nothing was sent. Wait a moment and try again.".into() }
            else if unanswered(failure) { "No quote came back over Tor. Nothing was sent. Try again.".into() }
            else { format!("Nothing was sent. {fallback}") }
        }
        PayPress::Approve => {
            if answered && (detail.contains("expired") || (detail.contains("quote") && detail.contains("changed"))) {
                "That 30-second quote changed or expired before it went out. Nothing was sent. Get a new quote to try again.".into()
            } else if let Some(r) = answered.then(|| daemon_reason(&detail)).flatten() { r.into() }
            else if answered && looks_like_rpc_down(&detail) { "Ethereum could not be reached over Tor. Refresh in a moment to check, then try again.".into() }
            else if unanswered(failure) { "No answer came back over Tor. The transaction may have been sent. Refresh in a moment to check.".into() }
            else { fallback.into() }
        }
    }
}

pub fn approve_outcome_ambiguous(failure: &DoorFailure) -> bool {
    unanswered(failure)
}

pub fn quote_went_stale(failure: &DoorFailure) -> bool {
    let d = failure.message.to_lowercase();
    failure.code == "zkapi_failed" && d.contains("quote") && (d.contains("expired") || d.contains("changed"))
}

pub fn read_stop_words(failure: &DoorFailure) -> String {
    match failure.code {
        "zkapi_unreachable" => UNREACHABLE_WORDS.into(),
        "request_stopped" => "zkAPI status check was cancelled.".into(),
        _ if unanswered(failure) => "Couldn't load your zkAPI ETH wallet over Tor. Nothing was sent. Try again for a fresh Tor circuit.".into(),
        "funding_required" | "withdrawal_pending" | "busy" | "invalid_model"
        | "model_budget_unavailable" | "tor_down" | "invalid_request_error" | "request_cancelled" => failure.message.clone(),
        _ => "Couldn't load your zkAPI Ethereum balance or deposit status over Tor. Wait a moment and try again.".into(),
    }
}

fn daemon_reason(lower: &str) -> Option<&'static str> {
    if lower.contains("active deposit") || lower.contains("active note") || (lower.contains("withdraw") && lower.contains("before")) {
        return Some("Withdraw your active zkAPI deposit before sending ETH out of this wallet.");
    }
    if lower.contains("pending") && ["transaction", "return", "deposit", "withdrawal", "settlement"].iter().any(|w| lower.contains(w)) {
        return Some("Wait for your pending transaction or settlement to finish, then try again.");
    }
    if ["insufficient", "shortfall", "exceeds balance", "not enough"].iter().any(|w| lower.contains(w)) {
        return Some("Not enough ETH in this wallet to cover the amount plus Ethereum Mainnet gas fees.");
    }
    if lower.contains("contract") && lower.contains("address") {
        return Some("Sending to contract addresses isn't supported here. Enter a personal wallet address.");
    }
    if lower.contains("self") || lower.contains("same address") || (lower.contains("funding address") && lower.contains("destination")) {
        return Some("The destination can't be this Cloak wallet.");
    }
    if lower.contains("revert") || lower.contains("simulation") {
        return Some("The transaction would fail on Ethereum Mainnet. Check the balance, address and deposit status.");
    }
    lower.contains("paused").then_some("Deposits and withdrawals are paused by the zkAPI operator for now.")
}

fn looks_like_rpc_down(lower: &str) -> bool {
    ["payment rpc unavailable", "dial tcp", "context deadline exceeded", "connection refused", "eof", "socks5", "tor", "tls handshake timeout", "403", "429", "502 bad gateway", "503", "504"]
        .iter().any(|w| lower.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn spawn_mock_pay_server<H: Fn(u8, Vec<u8>, &mut TcpStream) + Send + Sync + 'static>(handler: H) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (addr, handler) = (listener.local_addr().unwrap(), Arc::new(handler));
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let h = Arc::clone(&handler);
                std::thread::spawn(move || { if let Ok(Some((k, p))) = read_pay_frame(&mut stream) { h(k, p, &mut stream); } });
            }
        });
        addr
    }
    fn write_ans(s: &mut TcpStream, status: u16, body: impl Into<String>) {
        write_pay_frame(s, PAY_FRAME_ANSWER, &serde_json::to_vec(&PayAnswerPayload { status, body: body.into() }).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn pay_client_handles_holds_answers_views_and_error_mapping() {
        let (id, sent_as) = ("c".repeat(64), "c".repeat(64));
        let addr = spawn_mock_pay_server(move |kind, payload, s| match kind {
            b'R' => {
                assert_eq!(serde_json::from_slice::<PayRequestPayload>(&payload).unwrap().identity, sent_as);
                write_pay_frame(s, PAY_FRAME_HELD, br#"{"held":true}"#).unwrap();
                write_pay_frame(s, PAY_FRAME_HELD, br#"{"held":false}"#).unwrap();
                write_ans(s, 200, r#"{"id":"zk-1","choices":[{"message":{"role":"assistant","content":"anon ok"}}]}"#);
            }
            b'V' => write_ans(s, 200, r#"{"wallet":{"hasNote":true,"pendingRequest":false}}"#),
            b'C' => write_ans(s, 402, r#"{"error":{"code":"funding_required"}}"#),
            _ => {}
        });
        let c = ZkApiClient::connect_tcp(addr).unwrap();
        assert!(String::from_utf8_lossy(&c.chat_completion(br#"{"model":"zk-model","messages":[]}"#, &id, std::future::pending()).await.unwrap()).contains("anon ok"));
        assert_eq!(c.view_deposit(false).await.unwrap()["wallet"]["hasNote"], true);
        let err = c.list_models().await.unwrap_err();
        assert_eq!((err.status, err.code), (StatusCode::PAYMENT_REQUIRED, "funding_required"));
    }

    #[tokio::test]
    async fn a_stopped_request_hangs_up_on_cloak_pay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let ((asked_tx, asked_rx), (hu_tx, hu_rx)) = (tokio::sync::oneshot::channel(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            assert_eq!(read_pay_frame(&mut s).unwrap().unwrap().0, b'R');
            write_pay_frame(&mut s, PAY_FRAME_HELD, br#"{"held":true}"#).unwrap();
            let _ = s.flush(); let _ = asked_tx.send(());
            s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
            let mut b = [0u8; 1];
            let hung = match s.read(&mut b) {
                Ok(n) => n == 0,
                Err(e) => matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted),
            };
            let _ = hu_tx.send(hung);
        });
        let c = ZkApiClient::connect_tcp(addr).unwrap();
        let err = tokio::time::timeout(Duration::from_secs(10), c.chat_completion(br#"{"model":"zk-model","messages":[]}"#, &"c".repeat(64), async { let _ = asked_rx.await; })).await.unwrap().unwrap_err();
        assert_eq!(err.code, "request_stopped");
        assert_eq!(hu_rx.recv_timeout(Duration::from_secs(12)), Ok(true));
    }

    #[tokio::test]
    async fn a_request_stopped_while_connecting_is_never_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (fl_tx, fl_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let (mut s, _) = listener.accept().unwrap(); let _ = fl_tx.send(matches!(read_pay_frame(&mut s), Ok(None))); });
        let ((open_tx, open_rx), (rel_tx, rel_rx)) = (tokio::sync::oneshot::channel(), std::sync::mpsc::channel());
        let (open_tx, rel_rx) = (Mutex::new(Some(open_tx)), Mutex::new(rel_rx));
        let c = ZkApiClient::with_opener(Arc::new(move || {
            if let Some(tx) = open_tx.lock().unwrap().take() { let _ = tx.send(()); }
            rel_rx.lock().unwrap().recv().unwrap();
            let s = TcpStream::connect(addr).unwrap();
            let p = s.try_clone().unwrap();
            Ok(PayConnection { stream: Box::new(s), hang_up: Box::new(move || { let _ = p.shutdown(Shutdown::Both); }) })
        }));
        let err = tokio::time::timeout(Duration::from_secs(5), c.chat_completion(br#"{"model":"zk-model","messages":[]}"#, &"c".repeat(64), async { let _ = open_rx.await; })).await.unwrap().unwrap_err();
        assert_eq!(err.code, "request_stopped");
        rel_tx.send(()).unwrap();
        assert_eq!(fl_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    #[test]
    fn pay_frame_client_rejects_held_on_non_request_and_oversized_frames_fail_closed() {
        let held = Arc::new(Mutex::new(Vec::<bool>::new()));
        let addr = spawn_mock_pay_server(|kind, _, s| {
            if kind == b'V' { write_pay_frame(s, PAY_FRAME_HELD, br#"{"held":true}"#).unwrap(); }
            else {
                let mut hdr = [0u8; 5];
                hdr[0] = PAY_FRAME_ANSWER;
                hdr[1..5].copy_from_slice(&((PAY_MAX_FRAME_BYTES as u32) + 1).to_be_bytes());
                let _ = s.write_all(&hdr);
            }
        });
        let (mut s1, mut s2) = (TcpStream::connect(addr).unwrap(), TcpStream::connect(addr).unwrap());
        let h2 = Arc::clone(&held);
        assert_eq!(PayFrameClient::exchange_stream(&mut s1, PayAsk::View, br#"{"chain":false}"#, move |e| h2.lock().unwrap().push(e.held)).unwrap_err().code, "pay_unknown_frame");
        assert!(held.lock().unwrap().is_empty());
        assert_eq!(PayFrameClient::exchange_stream(&mut s2, PayAsk::Request, b"{}", |_| {}).unwrap_err().code, "pay_frame_error");
    }

    const FUNDING: &str = "0x1111111111111111111111111111111111111111";
    const OTHER: &str = "0x2222222222222222222222222222222222222222";
    type Calls = Arc<Mutex<Vec<(String, String, String)>>>;

    fn quote_body(id: &str, kind: &str) -> String {
        json!({"id": id, "kind": kind, "amount": 4_000_000u64, "destination": FUNDING, "note_id": 7,
               "principal_wei": "4000000000000000", "required_fee_wei": "300000000000000",
               "required_total_wei": "4300000000000000", "shortfall_wei": "0", "expires_at": 1_795_000_000_000i64}).to_string()
    }

    fn spawn_wallet_payer(funding_phase: &'static str, withdrawal_phase: &'static str) -> (SocketAddr, Calls) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let addr = spawn_mock_pay_server(move |kind, payload, s| {
            let (status, body) = if kind == b'V' {
                (200, json!({"wallet": {"has_note": true, "pending_request": false, "note": {"note_id": 7, "expiry_ts": 1_795_000_000u64}},
                             "chain": {"block": 1, "time": 1_790_000_000u64, "paused": false, "balance_wei": "5000000000000000",
                                       "note": {"status": "active", "expiry_ts": 1_795_000_000u64}}}).to_string())
            } else {
                let c: PayCallPayload = serde_json::from_slice(&payload).unwrap();
                seen.lock().unwrap().push((c.method.clone(), c.path.clone(), c.body.clone()));
                match (c.method.as_str(), c.path.as_str()) {
                    ("GET", "/admin/funding/address") | ("POST", "/admin/funding/deposit") => (200, json!({"address": FUNDING, "chain_id": 1, "eth_balance": "5000000000000000", "amount": 4_000_000u64, "phase": funding_phase, "deposit_stage": "finalizing", "transaction_hash": "0xabc"}).to_string()),
                    ("GET", "/admin/withdrawal") | ("POST", "/admin/withdrawal") => (200, json!({"eth_balance": "5000000000000000", "private_balance": 4_000_000u64, "destination": FUNDING, "note_id": 7, "phase": withdrawal_phase, "transaction_hash": "0xdef"}).to_string()),
                    ("GET", "/admin/return") => (200, json!({"eth_balance": "5000000000000000", "phase": "ready"}).to_string()),
                    ("POST", "/admin/withdrawal/quote") => (200, quote_body("wq-1", "withdrawal")),
                    ("POST", "/admin/return/quote") => (200, quote_body("rq-1", "return")),
                    ("POST", "/admin/funding/quote") => (200, quote_body("fq-1", "funding")),
                    ("POST", "/admin/funding/approve") => (502, json!({"error": "quote expired"}).to_string()),
                    _ => (404, String::new()),
                }
            };
            write_ans(s, status, body);
        });
        (addr, calls)
    }

    #[tokio::test]
    async fn a_withdrawal_goes_to_the_funding_address_and_names_a_reverted_transaction() {
        let (addr, calls) = spawn_wallet_payer("active", "reverted");
        let c = ZkApiClient::connect_tcp(addr).unwrap();
        let (w, stop) = c.follow_wallet(false).await.unwrap();
        assert!(stop.is_none() && w.state() == ZkApiState::Withdrawing { phase: "reverted".into() });
        let q = c.quote_withdrawal(&w).await.unwrap();
        assert_eq!((q.id.as_str(), q.expires_at), ("wq-1", 1_795_000_000_000));
        let body = &calls.lock().unwrap().iter().find(|(_, p, _)| p == "/admin/withdrawal/quote").unwrap().2.clone();
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"destination": FUNDING, "note_id": 7, "retry_transaction_hash": "0xdef"}));
    }

    #[tokio::test]
    async fn a_moving_deposit_gets_its_follow_call_with_the_saved_amount() {
        let (addr, calls) = spawn_wallet_payer("deposit_pending", "no_note");
        let (w, _) = ZkApiClient::connect_tcp(addr).unwrap().follow_wallet(false).await.unwrap();
        assert_eq!(w.state(), ZkApiState::Depositing { stage: "finalizing".into() });
        let calls = calls.lock().unwrap();
        let follow: Vec<_> = calls.iter().filter(|(m, _, _)| m == "POST").collect();
        assert_eq!((follow.len(), follow[0].1.as_str(), follow[0].2.as_str()), (1, "/admin/funding/deposit", r#"{"amount":4000000}"#));
    }

    #[tokio::test]
    async fn quotes_read_as_quotes_and_a_stale_approve_is_seen_as_stale() {
        let (addr, _) = spawn_wallet_payer("active", "ready");
        let c = ZkApiClient::connect_tcp(addr).unwrap();
        assert_eq!((c.quote_funding(500_000).await.unwrap().id.as_str(), c.quote_return(OTHER, "").await.unwrap().id.as_str()), ("fq-1", "rq-1"));
        assert_eq!(c.quote_return("bad-addr", "100").await.unwrap_err().code, "invalid_request_error");
        assert_eq!(c.quote_return(OTHER, "1.5").await.unwrap_err().code, "invalid_request_error");
        assert!(quote_went_stale(&c.approve(PayRoute::Funding, "fq-1").await.unwrap_err()));
        assert!(!quote_went_stale(&DoorFailure::new(StatusCode::BAD_GATEWAY, "zkapi_failed", "POST answered 502: paused")));
    }

    #[tokio::test]
    async fn a_withdrawal_with_no_note_read_asks_nothing() {
        let (addr, calls) = spawn_wallet_payer("active", "ready");
        let c = ZkApiClient::connect_tcp(addr).unwrap();
        let (mut w, _) = c.follow_wallet(false).await.unwrap();
        w.view.wallet.note = None; w.withdrawal.note_id = None;
        assert_eq!(c.quote_withdrawal(&w).await.unwrap_err().code, "zkapi_unread");
        assert!(!calls.lock().unwrap().iter().any(|(_, p, _)| p == "/admin/withdrawal/quote"));
    }

    #[test]
    fn states_follow_the_payer_phases() {
        let w = |funding: &str, stage: Option<&str>, withdrawal: &str, dest: Option<&str>, pending: bool, closed: bool| ZkApiWallet {
            view: DepositView {
                wallet: DepositWallet { has_note: true, pending_request: pending, note: None },
                chain: Some(DepositChain { block: 1, time: 1, paused: false, balance_wei: "0".into(), note: Some(ChainNote { status: if closed { "closed" } else { "active" }.into(), expiry_ts: 1 }) }),
            },
            funding: FundingStatus { address: FUNDING.into(), chain_id: 1, eth_balance: "0".into(), amount: None, phase: funding.into(), deposit_stage: stage.map(str::to_string), transaction_hash: None },
            withdrawal: WithdrawalStatus { eth_balance: "0".into(), private_balance: 0, destination: dest.map(str::to_string), note_id: None, phase: withdrawal.into(), transaction_hash: None },
            returning: ReturnStatus { eth_balance: "0".into(), phase: "ready".into(), destination: None, transaction_hash: None },
        };
        assert_eq!(w("confirming", None, "ready", None, false, false).state(), ZkApiState::Depositing { stage: "pending".into() });
        assert_eq!(w("confirming", Some("odd"), "ready", None, false, false).state(), ZkApiState::Failed { phase: "odd".into() });
        assert_eq!(w("mystery", None, "ready", None, false, false).state(), ZkApiState::Failed { phase: "mystery".into() });
        assert_eq!(w("active", None, "waiting_settlement", None, true, false).state(), ZkApiState::Settling);
        assert_eq!(w("active", None, "waiting_settlement", Some(FUNDING), false, false).state(), ZkApiState::Withdrawing { phase: "waiting_settlement".into() });
        assert_eq!(w("active", None, "complete", None, false, true).state(), ZkApiState::Taken);
        assert_eq!(w("active", None, "ready", None, false, false).state(), ZkApiState::Ready);

        // Returning phases must surface instead of being hidden as Ready.
        let mut ret_w = w("active", None, "ready", None, false, false);
        ret_w.returning.phase = "return_pending".into();
        assert_eq!(ret_w.state(), ZkApiState::Withdrawing { phase: "return_pending".into() });
        ret_w.returning.phase = "reverted".into();
        assert_eq!(ret_w.state(), ZkApiState::Withdrawing { phase: "reverted".into() });
        ret_w.returning.phase = "unknown_err".into();
        assert_eq!(ret_w.state(), ZkApiState::Failed { phase: "unknown_err".into() });
    }

    #[tokio::test]
    async fn follow_wallet_retry_advances_reverted_withdrawal_and_return() {
        let (addr, calls) = spawn_wallet_payer("active", "reverted");
        let c = ZkApiClient::connect_tcp(addr).unwrap();
        let _ = c.follow_wallet(true).await.unwrap();
        assert!(calls.lock().unwrap().iter().any(|(m, p, _)| m == "POST" && p == "/admin/withdrawal"));
    }
}
