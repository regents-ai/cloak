use std::collections::BTreeMap; use std::io::{self, BufRead, BufReader, Read, Write}; use std::net::{Shutdown, SocketAddr, TcpStream}; use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use axum::http::StatusCode; use base64::Engine as _; use base64::engine::general_purpose::STANDARD as BASE64; use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
#[cfg(unix)] use cloak_core::make_owner_only_dir; use cloak_core::{
    BAD_QUOTE_WORDS, BridgeAsset, BridgeExecutionKind, CrossRailBridgePolicy, ProcessJobObject, RelayBasePermitPayload, RelayBridgeQuote, RelayDepositReceipt, RelayIntentStatus,
    RelayPermitReceipt, SecurityProfile, SpendPolicy, is_valid_evm_address, is_valid_relay_request_id, }; use rand::RngCore; use rand::rngs::OsRng; use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize}; use serde_json::{Value, json}; use crate::error::DoorFailure; use crate::zkapi::{PayConnection, PayLine};
/// Exact binary frame tags matching `guest/sender/src/lib.rs` and `CloakHost/Sender.swift`.
pub const SENDER_FRAME_TURN: u8 = b'Y'; pub const SENDER_FRAME_AUTH: u8 = b'H'; pub const SENDER_FRAME_REQUEST: u8 = b'R'; pub const SENDER_FRAME_KEEP: u8 = b'S'; pub const SENDER_FRAME_KEPT: u8 = b'K';
pub const SENDER_FRAME_HEAD: u8 = b'L'; pub const SENDER_FRAME_PIECE: u8 = b'P'; pub const SENDER_FRAME_ANSWER: u8 = b'A'; pub const SENDER_MAX_FRAME_BYTES: usize = 16 << 20;
pub const SENDER_IO_TIMEOUT: Duration = Duration::from_secs(180); const HELPER_START_WORDS: &str = "Cloak's payment helper did not start. Restart Cloak, then try again.";
const HELPER_UNREACHABLE_WORDS: &str = "Cloak's payment helper isn't answering, so nothing was sent. Restart Cloak, then try again.";
const HELPER_STOPPED_WORDS: &str = "Cloak's payment helper stopped before it answered. Check your balances before trying again.";
pub fn read_wire_frame<R: Read + ?Sized>(reader: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> { let mut head = [0u8; 5];
    match reader.read_exact(&mut head) { Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None), res => res? }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > SENDER_MAX_FRAME_BYTES { return Err(io::Error::new(io::ErrorKind::InvalidData, "sender frame exceeds 16 MiB limit")); } let mut payload = vec![0u8; len];
    if len > 0 { reader.read_exact(&mut payload)?; } Ok(Some((head[0], payload))) }
pub fn write_wire_frame<W: Write + ?Sized>(writer: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> { let len = u32::try_from(payload.len()).ok()
        .filter(|&l| (l as usize) <= SENDER_MAX_FRAME_BYTES).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "outgoing sender frame exceeds 16 MiB limit"))?;
    let mut buf = Vec::with_capacity(5 + payload.len()); buf.push(kind); buf.extend_from_slice(&len.to_be_bytes()); buf.extend_from_slice(payload); writer.write_all(&buf)?;
    writer.flush() }
pub fn exchange_sender_frames<S: Read + Write, F: FnMut(&[u8]) -> Result<(), String>>(stream: &mut S, request_payload: &[u8], on_keep: F,) -> Result<Vec<u8>, DoorFailure> {
    exchange_sender_frames_with_auth(stream, None, request_payload, on_keep)
}
pub fn exchange_sender_frames_with_auth<S: Read + Write, F: FnMut(&[u8]) -> Result<(), String>>(stream: &mut S, auth_token: Option<&str>, request_payload: &[u8], mut on_keep: F,) -> Result<Vec<u8>, DoorFailure> {
    match read_wire_frame(stream) { Ok(Some((SENDER_FRAME_TURN, _))) => {} Ok(Some((other, _))) => {
            return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_no_turn", HELPER_UNREACHABLE_WORDS)
                .with_detail(format!("expected turn frame 'Y', received 0x{other:02x}"))); } Ok(None) | Err(_) => {
            return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_no_turn", HELPER_UNREACHABLE_WORDS).with_detail("cloak-sender closed before granting a turn")); } }
    let stopped = |code: &'static str, detail: String| { DoorFailure::new(StatusCode::BAD_GATEWAY, code, HELPER_STOPPED_WORDS).with_detail(detail) };
    if let Some(tok) = auth_token {
        write_wire_frame(stream, SENDER_FRAME_AUTH, tok.as_bytes()).map_err(|e| stopped("sender_io_error", format!("authenticating with cloak-sender: {e}")))?;
    }
    write_wire_frame(stream, SENDER_FRAME_REQUEST, request_payload).map_err(|e| stopped("sender_io_error", format!("writing the request to cloak-sender: {e}")))?; loop {
        let Some((kind, payload)) = read_wire_frame(stream).map_err(|e| stopped("sender_io_error", format!("reading a frame from cloak-sender: {e}")))?
        else { return Err(stopped("sender_closed", "cloak-sender closed before answering".into())); }; match kind { SENDER_FRAME_KEEP => { on_keep(&payload).map_err(|detail| {
                    DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "deposit_persist_failed",
                        "Cloak couldn't save the deposit on this PC, so it stopped before going on. Restart Cloak, then try again.",)
                    .with_detail(format!("saving the deposit state: {detail}")) })?; write_wire_frame(stream, SENDER_FRAME_KEPT, &[])
                    .map_err(|e| stopped("sender_io_error", format!("acknowledging the saved deposit state: {e}")))?; } SENDER_FRAME_ANSWER => return Ok(payload),
            other => return Err(stopped("sender_protocol_error", format!("cloak-sender sent unexpected frame 0x{other:02x}"))), } } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct TempoWalletSnapshot { pub balance_micro_usd: u64,
    pub least_deposit_micro_usd: u64, pub setup_ok: bool, pub provider_unreachable: bool, pub deposit_total_micro_usd: u64, pub deposit_spent_micro_usd: u64,
    pub deposit_remaining_micro_usd: u64, pub deposit_gone: bool, #[serde(default)] pub root_key_retired: bool, #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_commitment: Option<String>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct VeniceOnChainTokens { pub vvv_wei: String, pub svvv_wei: String, pub diem_wei: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ArcBalanceSnapshot { pub chain_id: u64, pub block_number: u64,
    pub native_wei: String, pub erc20_micro_usd: u64, pub base_usdc_micro_usd: Option<u64>, pub gateway_arc_micro_usd: u64, pub gateway_base_micro_usd: u64,
    pub gateway_eth_micro_usd: u64, #[serde(default)] pub gateway_balances_available: bool, #[serde(default, skip_serializing_if = "Option::is_none")] pub gateway_error: Option<String>, pub cctp_arc_to_base_fast_fee_bps: Option<u64>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ArcTransferReceipt { pub tx_hash: String,
    pub block_number: Option<u64>, pub from: String, pub to: String, pub amount: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CircleGatewayDepositReceipt { pub deposit_tx_hash: String, pub source_domain: u32, pub amount: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CircleGatewayEstimate { #[serde(rename = "baseFeeUSDC")]
    pub base_fee_usdc: String, #[serde(rename = "forwardingFeeUSDC")] pub forwarding_fee_usdc: Option<String>, #[serde(rename = "totalFeeUSDC")] pub total_fee_usdc: String,
    #[serde(deserialize_with = "units_from_text")] pub total_fee_micros: u64, pub max_block_height: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CircleGatewayTransferReceipt { pub transfer_id: Option<String>,
    pub attestation: Option<String>, pub operator_signature: Option<String>, #[serde(rename = "totalFeeUSDC")] pub total_fee_usdc: Option<String>, pub mint_tx_hash: Option<String>,
    pub source_domain: u32, pub destination_domain: u32, pub amount: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CircleGatewayStatus { pub transfer_id: String, pub status: String,
    pub mint_tx_hash: Option<String>, pub has_attestation: bool, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CircleCctpBurnReceipt { pub burn_tx_hash: String,
    pub source_domain: u32, pub destination_domain: u32, pub recipient: String, pub amount: String, #[serde(default)] pub confirmed: Option<bool>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CircleCctpAttestation { pub status: String,
    pub message: Option<String>, pub attestation: Option<String>, #[serde(default)] pub already_minted: Option<bool>, }
impl CircleCctpAttestation {
    pub fn is_already_minted(&self) -> bool { self.already_minted == Some(true) }
    pub fn is_ready(&self) -> bool { let signed = |v: &Option<String>| v.as_deref().is_some_and(|s| s.starts_with("0x") && s.len() > 2);
        !self.is_already_minted() && self.status.eq_ignore_ascii_case("complete") && signed(&self.message) && signed(&self.attestation) } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CircleCctpMintReceipt { pub mint_tx_hash: String,
    pub destination_domain: u32, #[serde(default)] pub already_minted: Option<bool>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusPaymentNonceStatus { pub settled: bool, pub scheme: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct BoundlessWithdrawReceipt { pub step: String, pub transaction: String }
fn units_from_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) }
const ARC_DOMAIN: u32 = 26; const BASE_DOMAIN: u32 = 6; const GATEWAY_QUOTE_MAX_FEE: u64 = 1_000_000; pub const GATEWAY_LEAST_MAX_FEE: u64 = 250_000;
pub const GATEWAY_MOST_MAX_FEE: u64 = 50_000_000; const CCTP_FAST_FINALITY: u32 = 1000;
pub fn recommended_gateway_max_fee(total_fee_micros: u64) -> u64 {
    total_fee_micros.checked_mul(3).map_or(GATEWAY_MOST_MAX_FEE, |t| t / 2).clamp(GATEWAY_LEAST_MAX_FEE, GATEWAY_MOST_MAX_FEE) }
fn is_gateway_transfer_id(id: &str) -> bool { !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') }
pub fn recommended_cctp_max_fee(amount_micros: u64, fast_fee_bps: Option<u64>, fast_transfer: bool) -> u64 { if !fast_transfer || amount_micros <= 1 { return 0; }
    let bps = fast_fee_bps.unwrap_or(2).max(2); let quoted = u128::from(amount_micros).saturating_mul(u128::from(bps)).saturating_add(9_999) / 10_000;
    let candidate = quoted.saturating_mul(2).max(10_000); u64::try_from(candidate.min(u128::from(amount_micros - 1))).unwrap_or(amount_micros - 1) }
pub fn is_tx_hash(hash: &str) -> bool { hash.trim().strip_prefix("0x").is_some_and(|b| b.len() == 64 && b.bytes().all(|c| c.is_ascii_hexdigit())) }
pub(crate) const VENICE_API: &str = "https://api.venice.ai/api/v1/"; const BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
pub(crate) const VENICE_WHOLE_LIMIT: usize = 1 << 20;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct VeniceWalletBalance { pub balance_usd: f64, pub can_consume: bool }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct VeniceTopUpTerms { pub pay_to: String, pub least: u64, pub timeout: i64, name: String, version: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct VeniceTopUp { pub credited: f64, pub balance: f64 }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum VeniceStopKind { SignIn, Signing, NoBalance, SpendLimit, NotUsdc, BelowLeast, PaymentRefused,
    RateLimit, Gone, Refused, TorExitBlocked, TooLong, Busy, OtherModel, Unreachable, Failed, }
impl VeniceStopKind {
    pub fn title(self, via_tor: bool) -> &'static str { match self { Self::SignIn => "Sign-in refused", Self::Signing => "Not signed", Self::NoBalance => "No funds",
            Self::SpendLimit => "Spend limit", Self::NotUsdc => "Wrong asset", Self::BelowLeast => "Amount too small", Self::PaymentRefused => "Not paid",
            Self::RateLimit => "Try later", Self::Gone => "Model gone", Self::Refused => "Refused", Self::TorExitBlocked if via_tor => "Tor exit blocked",
            Self::TorExitBlocked => "Blocked", Self::TooLong => "Too long", Self::Busy => "Busy", Self::OtherModel => "Other model",
            Self::Unreachable if via_tor => "Tor connection failed", Self::Unreachable => "Connection failed", Self::Failed if via_tor => "No answer over Tor",
            Self::Failed => "No answer", } }
    pub fn words(self, via_tor: bool) -> &'static str { match self { Self::SignIn => "Venice turned down the wallet's sign-in. Send again.",
            Self::Signing => "Cloak could not sign for the wallet. Send again.", Self::NoBalance => "Your Venice balance is too low. Add funds, then send again.",
            Self::SpendLimit => "Your key reached the spending limit set on it at Venice.", Self::NotUsdc => "Venice no longer accepts USDC on Base for top-ups. Don't send funds.",
            Self::BelowLeast => "Enter at least Venice's minimum top-up amount.",
            Self::PaymentRefused => "Venice did not take the payment. Check the wallet's USDC on Base, then try again.",
            Self::RateLimit => "Venice is limiting requests. Wait a minute, then send again.", Self::Gone => "Venice no longer offers this chat's model. Start a new chat.",
            Self::Refused => "Venice refused this request. Check your key or model access in Funds.",
            Self::TorExitBlocked if via_tor => "Venice's firewall blocked this Tor exit node. Send again to switch to a fresh Tor circuit.",
            Self::TorExitBlocked => "Venice's firewall rejected the request. Send again in a moment.", Self::TooLong => "This chat is too long for its model. Start a new chat.",
            Self::Busy => "This model is busy or offline at Venice. Send again in a minute.",
            Self::OtherModel => "Venice answered from a different model, so the answer is not shown.",
            Self::Unreachable if via_tor => "Tor couldn't reach Venice (slow or dropped Tor circuit). Send again for a fresh circuit.",
            Self::Unreachable => "Cloak couldn't reach Venice. Check your internet connection, then send again.",
            Self::Failed if via_tor => "No complete answer came back over Tor. Send again for a fresh Tor circuit.", Self::Failed => "No complete answer came back. Send again.", }
    } }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct VeniceStop { pub kind: VeniceStopKind, pub sent: bool, pub detail: String }
impl VeniceStop {
    pub(crate) fn new(kind: VeniceStopKind, sent: bool, detail: impl Into<String>) -> Self { Self { kind, sent, detail: detail.into() } }
    pub(crate) fn answered(status: u16, body: &[u8], wallet: bool) -> Self { let (code, challenge) = venice_failure(body);
        let auth = if wallet { VeniceStopKind::SignIn } else { VeniceStopKind::Failed }; let waf = (520..=526).contains(&status)
            || (status == 403 && code.is_none() && !challenge && { let p = String::from_utf8_lossy(&body[..body.len().min(512)]).trim().to_lowercase();
                p.starts_with("<!doctype") || p.starts_with("<html") || p.contains("cloudflare") || p.contains("just a moment") }); let kind = if waf {
            VeniceStopKind::TorExitBlocked } else { match (status, code.as_deref()) { (401, Some("PRO_ONLY_MODEL")) => VeniceStopKind::Refused, (401, _) => auth,
                (402, _) if challenge => auth, (402, Some("API_KEY_USD_SPEND_LIMIT_EXCEEDED" | "API_KEY_DIEM_SPEND_LIMIT_EXCEEDED")) => VeniceStopKind::SpendLimit,
                (402, _) => VeniceStopKind::NoBalance, (403, _) => VeniceStopKind::Refused, (404, _) | (400, Some("INVALID_MODEL")) => VeniceStopKind::Gone,
                (413, _) | (400, Some("TOO_MANY_TOKENS" | "context_length_exceeded")) => VeniceStopKind::TooLong,
                (429, Some("MODEL_OVERLOADED")) | (503, _) => VeniceStopKind::Busy, (429, _) => VeniceStopKind::RateLimit, _ => VeniceStopKind::Failed, } };
        let mut detail = format!("status {status}"); if let Some(c) = code { detail.push_str(&format!(" {c}")); }
        if challenge { detail.push_str(" asking for credentials"); } Self::new(kind, true, detail) } } const VENICE_CODES: [&str; 9] = [
    "PRO_ONLY_MODEL", "API_KEY_USD_SPEND_LIMIT_EXCEEDED", "API_KEY_DIEM_SPEND_LIMIT_EXCEEDED", "INVALID_MODEL", "TOO_MANY_TOKENS", "context_length_exceeded",
    "MODEL_OVERLOADED", "MODEL_AT_CAPACITY", "MODEL_OFFLINE",];
fn venice_failure(body: &[u8]) -> (Option<String>, bool) { let Ok(Value::Object(top)) = serde_json::from_slice::<Value>(body) else { return (None, false); };
    let code = top.get("code").and_then(Value::as_str).or_else(|| top.get("error")?.get("code")?.as_str()).filter(|c| VENICE_CODES.contains(c)).map(str::to_string);
    (code, top.contains_key("authOptions")) } enum VeniceArrival { Head(u16, BTreeMap<String, String>), Piece(Vec<u8>), End }
fn exchange_venice<S: Read + Write>(stream: &mut S, auth_token: Option<&str>, request: &[u8], mut hand_on: impl FnMut(VeniceArrival) -> bool,) -> Result<(), VeniceStop> {
    let unsent = |d: &str| VeniceStop::new(VeniceStopKind::Unreachable, false, d); let lost = |d: &str| VeniceStop::new(VeniceStopKind::Unreachable, true, d);
    if !matches!(read_wire_frame(stream), Ok(Some((SENDER_FRAME_TURN, _)))) { return Err(unsent("the sender gave no turn")); }
    if let Some(tok) = auth_token {
        write_wire_frame(stream, SENDER_FRAME_AUTH, tok.as_bytes()).map_err(|_| unsent("the sender closed during auth"))?;
    }
    write_wire_frame(stream, SENDER_FRAME_REQUEST, request).map_err(|_| unsent("the sender closed before the request"))?; let mut headed = false; loop {
        let Ok(Some((kind, payload))) = read_wire_frame(stream) else { return Err(lost("the stream ended without an answer")); }; let arrival = match (kind, headed) {
            (SENDER_FRAME_HEAD, false) => { let v = serde_json::from_slice::<Value>(&payload).map_err(|_| lost("the head did not read"))?;
                let status = v.get("status").and_then(Value::as_u64).and_then(|s| u16::try_from(s).ok()).ok_or_else(|| lost("the head did not read"))?;
                let hdrs = v.get("headers").and_then(Value::as_object).into_iter().flatten()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.to_ascii_lowercase(), s.to_string()))).collect(); headed = true; VeniceArrival::Head(status, hdrs) }
            (SENDER_FRAME_PIECE, true) => VeniceArrival::Piece(payload), (SENDER_FRAME_ANSWER, false) => { let parsed = serde_json::from_slice::<Value>(&payload).ok();
                let code = parsed.as_ref().and_then(|v| v.get("stop")?.get("code")?.as_str()); let detail = parsed.as_ref().and_then(|v| v.get("stop")?.get("detail")?.as_str()).unwrap_or("the request ended before the provider answered");
                let local_reject = matches!(code, Some("invalid_request" | "invalid_identity")) || (code == Some("failed") && (detail.contains("32 bytes of hex") || detail.contains("unknown provider") || detail.contains("header name") || detail.contains("the address is not")));
                return Err(VeniceStop::new(if local_reject { VeniceStopKind::Failed } else { VeniceStopKind::Unreachable }, !(local_reject || matches!(code, Some("tor_down"))), detail)); } (SENDER_FRAME_ANSWER, true) => {
                if serde_json::from_slice::<Value>(&payload).ok().is_none_or(|v| v.get("ok").is_none()) { return Err(lost("the answer broke off")); } hand_on(VeniceArrival::End);
                return Ok(()); } _ => return Err(lost("the sender sent an unexpected frame")), }; if !hand_on(arrival) { return Ok(()); } } }
struct VeniceLine(Arc<Mutex<PayLine>>);
impl Drop for VeniceLine {
    fn drop(&mut self) { self.0.lock().unwrap_or_else(PoisonError::into_inner).stop(); } }
pub(crate) struct VeniceAnswer { pub status: u16, pub headers: BTreeMap<String, String>, arrivals: tokio::sync::mpsc::Receiver<Result<VeniceArrival, VeniceStop>>,
    _line: VeniceLine, }
impl VeniceAnswer {
    pub(crate) async fn piece(&mut self) -> Result<Option<Vec<u8>>, VeniceStop> { match self.arrivals.recv().await { Some(Ok(VeniceArrival::Piece(b))) => Ok(Some(b)),
            Some(Ok(VeniceArrival::End)) => Ok(None), Some(Err(stop)) => Err(stop), _ => Err(VeniceStop::new(VeniceStopKind::Unreachable, true, "the answer broke off")), } }
    pub(crate) async fn whole(mut self) -> Result<Vec<u8>, VeniceStop> { let mut body = Vec::new(); while let Some(bytes) = self.piece().await? { body.extend_from_slice(&bytes);
            if body.len() > VENICE_WHOLE_LIMIT { return Err(VeniceStop::new(VeniceStopKind::Failed, true, "the answer is over a megabyte")); } } Ok(body) } }
impl crate::chat_stream::Pieces for VeniceAnswer {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, crate::chat_stream::ChatStreamError> { self.piece().await.map_err(|_| crate::chat_stream::ChatStreamError::Unfinished)
    } }
fn venice_sign_in_message(address: &str, uri: &str, nonce: &str, issued: &str, expires: &str) -> String { format!(
        "api.venice.ai wants you to sign in with your Ethereum account:\n{address}\n\nSign in to Venice AI\n\nURI: {uri}\nVersion: 1\nChain ID: 8453\nNonce: {nonce}\nIssued At: {issued}\nExpiration Time: {expires}"
    ) }
fn venice_sign_in_header(address: &str, uri: &str, nonce: &str, issued: &str, expires: &str, signature: &str) -> String {
    #[derive(Serialize)] #[serde(rename_all = "camelCase")] struct Fields<'a> { domain: &'a str, address: &'a str, statement: &'a str, uri: &'a str, version: &'a str,
        nonce: &'a str, issued_at: &'a str, expiration_time: &'a str, chain_id: &'a str, #[serde(rename = "type")] kind: &'a str, signature: &'a str, } let f = Fields {
        domain: "api.venice.ai", address, statement: "Sign in to Venice AI", uri, version: "1",
        nonce, issued_at: issued, expiration_time: expires, chain_id: "eip155:8453", kind: "eip191", signature, };
    BASE64.encode(serde_json::to_vec(&f).expect("strings always encode")) }
fn read_venice_top_up_terms(body: &[u8]) -> Result<VeniceTopUpTerms, VeniceStop> { let unread = || VeniceStop::new(VeniceStopKind::Failed, true, "Venice's terms did not read");
    let not_usdc = || VeniceStop::new(VeniceStopKind::NotUsdc, true, "Venice's terms name no valid Base USDC top-up");
    let parsed: Value = serde_json::from_slice(body).map_err(|_| unread())?; let accepts = parsed.as_object()
        .and_then(|o| o.get("accepts")?.as_array()?.iter().map(Value::as_object).collect::<Option<Vec<_>>>()).ok_or_else(unread)?; let base = accepts.into_iter().find(|e| {
        e.get("scheme").and_then(Value::as_str) == Some("exact") && e.get("network").and_then(Value::as_str) == Some("eip155:8453")
            && e.get("asset").and_then(Value::as_str).is_some_and(|a| a.eq_ignore_ascii_case(BASE_USDC)) }).ok_or_else(not_usdc)?;
    let least = base.get("amount").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok()); let pay_to = base.get("payTo").and_then(Value::as_str);
    let timeout = base.get("maxTimeoutSeconds").and_then(Value::as_i64); let extra = base.get("extra");
    match (least, pay_to, timeout, extra.and_then(|e| e.get("name")).and_then(Value::as_str), extra.and_then(|e| e.get("version")).and_then(Value::as_str)) {
        (Some(least), Some(pay_to), Some(timeout), Some("USD Coin"), Some("2")) if is_nonzero_evm_address(pay_to) && (30..=86_400).contains(&timeout) => {
            Ok(VeniceTopUpTerms { pay_to: pay_to.into(), least, timeout, name: "USD Coin".into(), version: "2".into() }) } _ => Err(not_usdc()), } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
struct VeniceTransfer { from: String, to: String, value: String, valid_after: String, valid_before: String, nonce: String }
impl VeniceTransfer {
    fn new(from: &str, terms: &VeniceTopUpTerms, amount: u64, now: i64, nonce: [u8; 32]) -> Self { Self { from: from.into(), to: terms.pay_to.clone(), value: amount.to_string(),
            valid_after: (now - 600).to_string(), valid_before: (now + terms.timeout).to_string(), nonce: format!("0x{}", hex::encode(nonce)), } }
    fn typed_data(&self, terms: &VeniceTopUpTerms) -> String {
        #[derive(Serialize)] struct Field { name: &'static str, #[serde(rename = "type")] kind: &'static str }
        #[derive(Serialize)] struct Types { #[serde(rename = "EIP712Domain")] domain: [Field; 4], #[serde(rename = "TransferWithAuthorization")] transfer: [Field; 6] }
        #[derive(Serialize)] #[serde(rename_all = "camelCase")] struct Domain<'a> { name: &'a str, version: &'a str, chain_id: u64, verifying_contract: &'static str }
        #[derive(Serialize)] #[serde(rename_all = "camelCase")] struct Typed<'a> { types: Types, primary_type: &'static str, domain: Domain<'a>, message: &'a VeniceTransfer }
        let f = |name, kind| Field { name, kind }; serde_json::to_string(&Typed { types: Types {
                domain: [f("name", "string"), f("version", "string"), f("chainId", "uint256"), f("verifyingContract", "address")],
                transfer: [f("from", "address"), f("to", "address"), f("value", "uint256"), f("validAfter", "uint256"), f("validBefore", "uint256"), f("nonce", "bytes32")], },
            primary_type: "TransferWithAuthorization", domain: Domain { name: &terms.name, version: &terms.version, chain_id: 8453, verifying_contract: BASE_USDC }, message: self,
        }).expect("strings always encode") }
    fn payment_header(&self, signature: &str) -> String {
        #[derive(Serialize)] #[serde(rename_all = "camelCase")] struct Payment<'a> { x402_version: u8, scheme: &'static str, network: &'static str, payload: Payload<'a> }
        #[derive(Serialize)] struct Payload<'a> { signature: &'a str, authorization: &'a VeniceTransfer } BASE64.encode(serde_json::to_vec(&Payment {
            x402_version: 2, scheme: "exact", network: "base", payload: Payload { signature, authorization: self }, }).expect("strings always encode")) } }
fn read_venice_top_up_answer(status: u16, body: &[u8]) -> Result<VeniceTopUp, VeniceStop> { if status != 200 {
        let kind = if matches!(status, 400..=402) { VeniceStopKind::PaymentRefused } else { VeniceStopKind::Failed };
        return Err(VeniceStop::new(kind, true, format!("status {status} to the top-up"))); } let v = serde_json::from_slice::<Value>(body).ok();
    let d = v.as_ref().and_then(|v| v.get("data"));
    match (d.and_then(|d| d.get("amountCredited")).and_then(Value::as_f64), d.and_then(|d| d.get("newBalance")).and_then(Value::as_f64)) {
        (Some(credited), Some(balance)) => Ok(VeniceTopUp { credited, balance }), _ => Err(VeniceStop::new(VeniceStopKind::Failed, true, "the top-up's answer did not read")), } }
fn read_venice_wallet_balance_answer(status: u16, body: &[u8]) -> Result<VeniceWalletBalance, VeniceStop> {
    if status != 200 { return Err(VeniceStop::answered(status, body, true)); } let v = serde_json::from_slice::<Value>(body).ok(); let d = v.as_ref().and_then(|v| v.get("data"));
    match (d.and_then(|d| d.get("balanceUsd")).and_then(Value::as_f64), d.and_then(|d| d.get("canConsume")).and_then(Value::as_bool)) {
        (Some(balance_usd), Some(can_consume)) => Ok(VeniceWalletBalance { balance_usd, can_consume }),
        _ => Err(VeniceStop::new(VeniceStopKind::Failed, true, "the wallet's balance did not read")), } }
pub type SenderStreamOpener = Arc<dyn Fn() -> Result<PayConnection, DoorFailure> + Send + Sync>;
fn helper_unreachable(detail: String) -> DoorFailure { DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_unreachable", HELPER_UNREACHABLE_WORDS).with_detail(detail) }
fn tcp_opener(addr: SocketAddr) -> SenderStreamOpener { Arc::new(move || { let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
            .map_err(|e| helper_unreachable(format!("connecting to cloak-sender on {addr}: {e}")))?; let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
        let peer = stream.try_clone().map_err(|e| helper_unreachable(format!("holding the cloak-sender connection on {addr}: {e}")))?;
        Ok(PayConnection { stream: Box::new(stream), hang_up: Box::new(move || { let _ = peer.shutdown(Shutdown::Both); }) }) }) }

#[cfg(unix)]
fn sender_socket_dir(data_dir: &Path) -> io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;

    let run = data_dir.join("run");
    // macOS allows 103 path bytes. Reserve 16 for /s<12 random chars>/s
    // and 16 for the sender's atomic .s.tmp.<pid> bind before rename.
    let parent = if run.as_os_str().len() <= 71 {
        make_owner_only_dir(&run)?;
        run.as_path()
    } else {
        Path::new("/tmp")
    };
    tempfile::Builder::new()
        .prefix("s")
        .rand_bytes(12)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

struct ManagedSenderProcess {
    child: Child,
    _stdin_keepalive: ChildStdin,
    #[allow(dead_code)] job: Option<ProcessJobObject>,
    #[cfg(unix)]
    _socket_dir: tempfile::TempDir,
}
impl Drop for ManagedSenderProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub struct SenderSidecarClient { opener: SenderStreamOpener, auth_token: Option<Arc<zeroize::Zeroizing<String>>>, _managed: Mutex<Option<ManagedSenderProcess>> }
impl SenderSidecarClient {
    pub fn with_opener(opener: SenderStreamOpener) -> Self { Self { opener, auth_token: None, _managed: Mutex::new(None) } }
    pub fn connect_tcp(addr: SocketAddr) -> Result<Self, DoorFailure> { if !addr.ip().is_loopback() { return Err(DoorFailure::invalid(HELPER_START_WORDS)
                .with_detail(format!("refused a cloak-sender address off this device: {addr}"))); } Ok(Self::with_opener(tcp_opener(addr))) }
    #[cfg(unix)]
    pub fn connect_unix(path: std::path::PathBuf) -> Result<Self, DoorFailure> {
        use std::os::unix::fs::FileTypeExt;
        let check = |p: &Path| -> Result<(), DoorFailure> {
            cloak_core::storage::reject_symlink_path(p).map_err(|e| {
                DoorFailure::invalid(HELPER_START_WORDS)
                    .with_detail(format!("refused unsafe cloak-sender socket {}: {e}", p.display()))
            })?;
            let is_sock = std::fs::symlink_metadata(p)
                .ok()
                .is_some_and(|m| m.file_type().is_socket());
            if !is_sock || !cloak_core::storage::unix_socket_owned_by_self(p) {
                return Err(helper_unreachable(format!(
                    "cloak-sender socket is missing or not owned by this user: {}",
                    p.display()
                )));
            }
            Ok(())
        };
        check(&path)?;
        Ok(Self::with_opener(Arc::new(move || {
            check(&path)?;
            let stream = std::os::unix::net::UnixStream::connect(&path).map_err(|e| {
                helper_unreachable(format!(
                    "connecting to cloak-sender on {}: {e}",
                    path.display()
                ))
            })?;
            Self::unix_connection(stream)
        })))
    }

    /// Apply the same deadlines and cancellation to Unix and VM sockets.
    #[cfg(unix)]
    pub fn unix_connection(stream: std::os::unix::net::UnixStream) -> Result<PayConnection, DoorFailure> {
        let unavailable = |e: std::io::Error| helper_unreachable(e.to_string());
        stream.set_nonblocking(false).map_err(unavailable)?;
        stream.set_read_timeout(Some(SENDER_IO_TIMEOUT)).map_err(unavailable)?;
        stream.set_write_timeout(Some(SENDER_IO_TIMEOUT)).map_err(unavailable)?;
        let peer = stream.try_clone().map_err(unavailable)?;
        Ok(PayConnection {
            stream: Box::new(stream),
            hang_up: Box::new(move || {
                let _ = peer.shutdown(Shutdown::Both);
            }),
        })
    }
    pub fn spawn(sidecar_path: &Path, data_dir: &Path) -> Result<Self, DoorFailure> {
        Self::spawn_with_tor(sidecar_path, data_dir, None)
    }
    pub fn spawn_with_tor(
        sidecar_path: &Path,
        data_dir: &Path,
        tor_socks: Option<SocketAddr>,
    ) -> Result<Self, DoorFailure> {
        if let Some(addr) = tor_socks
            && !addr.ip().is_loopback()
        {
            return Err(DoorFailure::invalid(HELPER_START_WORDS)
                .with_detail(format!("refused non-loopback Tor SOCKS proxy: {addr}")));
        }
        cloak_core::verify_sidecar_before_spawn(sidecar_path).map_err(|e| {
            DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_integrity_failed", HELPER_START_WORDS)
                .with_detail(e.to_string())
        })?;
        let auth_token = Arc::new(zeroize::Zeroizing::new(fresh_64_hex_identity()));
        let mut cmd = Command::new(sidecar_path);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        cmd.env("CLOAK_SENDER_AUTH_TOKEN", auth_token.as_str());
        if let Some(addr) = tor_socks {
            cmd.env("CLOAK_SENDER_TOR_SOCKS", addr.to_string());
        } else {
            cmd.env_remove("CLOAK_SENDER_TOR_SOCKS");
        }
        #[cfg(windows)] { let _ = data_dir; cmd.args(["--tcp", "127.0.0.1:0"]); use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
        #[cfg(unix)]
        let (socket_dir, sock_path) = {
            let dir = sender_socket_dir(data_dir).map_err(|e| {
                DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "sender_io_error", HELPER_START_WORDS)
                    .with_detail(format!("making the owner-only cloak-sender socket folder: {e}"))
            })?;
            let path = dir.path().join("s");
            cmd.arg("--unix").arg(&path);
            (dir, path)
        };
        struct SpawnCleanup {
            child: Option<Child>,
        }
        impl Drop for SpawnCleanup {
            fn drop(&mut self) {
                if let Some(mut c) = self.child.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
        }
        let mut cleanup = SpawnCleanup {
            child: Some(cloak_core::spawn_managed_child(cmd).map_err(|e| {
                DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_spawn_failed", HELPER_START_WORDS)
                    .with_detail(format!("starting cloak-sender: {e}"))
            })?),
        };
        let child_ref = cleanup.child.as_mut().unwrap();
        let job = ProcessJobObject::attach_pid(child_ref.id()).ok();
        let io_err = |d: &str| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "sender_io_error", HELPER_START_WORDS).with_detail(d);
        let stdin_keepalive = child_ref.stdin.take().ok_or_else(|| io_err("no stdin pipe to cloak-sender"))?;
        let stdout = child_ref.stdout.take().ok_or_else(|| io_err("no stdout pipe from cloak-sender"))?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let res = BufReader::new(stdout).read_line(&mut line).map(|n| (n, line));
            let _ = tx.send(res);
        });
        let (n, line) = rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_boot_timeout", HELPER_START_WORDS)
                .with_detail("timed out waiting for cloak-sender's ready line"))?
            .map_err(|e| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_boot_failed", HELPER_START_WORDS)
                .with_detail(format!("waiting for cloak-sender's ready line: {e}")))?;
        let trimmed = line.trim();
        #[cfg(windows)]
        let opener = {
            let addr: SocketAddr = (n > 0).then(|| trimmed.strip_prefix("ready")).flatten().and_then(|s| s.trim().parse().ok()).ok_or_else(|| {
                DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_boot_failed", HELPER_START_WORDS)
                    .with_detail("cloak-sender announced no address to connect to")
            })?;
            if !addr.ip().is_loopback() {
                return Err(DoorFailure::invalid(HELPER_START_WORDS)
                    .with_detail(format!("cloak-sender announced an address off this device: {addr}")));
            }
            tcp_opener(addr)
        };
        #[cfg(unix)]
        let opener: SenderStreamOpener = {
            if n == 0 || !trimmed.starts_with("ready") {
                return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "sender_boot_failed", HELPER_START_WORDS)
                    .with_detail("cloak-sender exited before its ready line"));
            }
            let path = sock_path;
            Arc::new(move || {
                let stream = std::os::unix::net::UnixStream::connect(&path)
                    .map_err(|e| helper_unreachable(format!("connecting to the cloak-sender socket: {e}")))?;
                let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
                let peer = stream.try_clone().map_err(|e| helper_unreachable(format!("holding the cloak-sender socket: {e}")))?;
                Ok(PayConnection { stream: Box::new(stream), hang_up: Box::new(move || { let _ = peer.shutdown(Shutdown::Both); }) })
            })
        };
        let child = cleanup.child.take().unwrap();
        Ok(Self {
            opener,
            auth_token: Some(auth_token),
            _managed: Mutex::new(Some(ManagedSenderProcess {
                child, _stdin_keepalive: stdin_keepalive, job,
                #[cfg(unix)]
                _socket_dir: socket_dir,
            })),
        })
    }
    async fn call_op<F: FnMut(&[u8]) -> Result<(), String> + Send + 'static>(&self, request: Value, on_keep: F) -> Result<Value, DoorFailure> {
        let opener = Arc::clone(&self.opener);
        let auth_token = self.auth_token.clone();
        let req_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&request)
            .map_err(|_| DoorFailure::unreadable_request("the cloak-sender request did not serialize"))?);
        let line = VeniceLine(Arc::new(Mutex::new(PayLine::default())));
        let thread_line = Arc::clone(&line.0);
        let raw = tokio::task::spawn_blocking(move || {
            let PayConnection { mut stream, hang_up } = opener()?;
            if !thread_line.lock().unwrap_or_else(PoisonError::into_inner).opened(hang_up) {
                return Err(DoorFailure::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled", "The request was cancelled before contacting cloak-sender."));
            }
            exchange_sender_frames_with_auth(&mut stream, auth_token.as_deref().map(|s| s.as_str()), &req_bytes, on_keep)
        })
        .await
        .map_err(|_| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "sender_task_failed", HELPER_STOPPED_WORDS)
            .with_detail("the cloak-sender exchange task ended without a result"))??;
        drop(line);
        unwrap_sender_answer(&raw)
    }
    pub(crate) async fn boundless_read<T: DeserializeOwned>(&self, query: Value) -> Result<T, DoorFailure> {
        self.call_json(json!({"op": "boundless_read", "network": "eip155:8453", "query": query})).await
    }
    async fn call_json<T: DeserializeOwned>(&self, request: Value) -> Result<T, DoorFailure> {
        serde_json::from_value(self.call_op(request, |_| Ok(())).await?).map_err(|_| DoorFailure::invalid_upstream()) }
    async fn execute_relay_deposit(&self, op: &'static str, key: &str, to: &str, amount_micros: u64) -> Result<RelayDepositReceipt, DoorFailure> {
        let key = normalize_b256_hex(key)?; ensure_valid_address(to, "bridge deposit address")?;
        if amount_micros == 0 { return Err(DoorFailure::invalid("Bridge amount must be greater than $0.00.")); }
        self.call_json(json!({ "op": op, "key": key, "to": to, "amount": amount_micros.to_string() })).await }
    pub async fn read_tempo_balance(&self, address: &str, deposit: Option<Value>) -> Result<TempoWalletSnapshot, DoorFailure> {
        ensure_valid_address(address, "Tempo wallet address")?; let ok = self.call_op(json!({ "op": "wallet", "address": address, "deposit": deposit }), |_| Ok(())).await?;
        let dep = ok.get("deposit").and_then(Value::as_object); let total = dep.map(|d| parse_amount_u64(d.get("deposit"))).unwrap_or(0);
        let spent = dep.map(|d| parse_amount_u64(d.get("spent"))).unwrap_or(0); let gone = dep.and_then(|d| d.get("gone")).and_then(Value::as_bool).unwrap_or(false);
        let cfg = ok.get("accountConfig").and_then(Value::as_object); Ok(TempoWalletSnapshot { balance_micro_usd: parse_amount_u64(ok.get("balance")),
            least_deposit_micro_usd: parse_amount_u64(ok.get("least")), setup_ok: ok.get("setup").and_then(Value::as_bool).unwrap_or(false),
            provider_unreachable: ok.get("providerUnreachable").and_then(Value::as_bool).unwrap_or(false), deposit_total_micro_usd: total, deposit_spent_micro_usd: spent,
            deposit_remaining_micro_usd: if gone { 0 } else { total.saturating_sub(spent) }, deposit_gone: gone,
            root_key_retired: cfg.and_then(|c| c.get("rootKeyRetired")).and_then(Value::as_bool).unwrap_or(false),
            config_commitment: cfg.and_then(|c| c.get("commitment")).and_then(Value::as_str).map(str::to_string), }) }
    pub async fn read_venice_base_balance(&self, address: &str) -> Result<u64, DoorFailure> { ensure_valid_address(address, "Base wallet address")?;
        Ok(parse_amount_u64(self.call_op(json!({ "op": "venice_funds", "address": address }), |_| Ok(())).await?.get("balance"))) }
    pub async fn read_venice_tokens(&self, address: &str) -> Result<VeniceOnChainTokens, DoorFailure> { ensure_valid_address(address, "Base wallet address")?;
        let ok = self.call_op(json!({ "op": "venice_tokens", "address": address }), |_| Ok(())).await?;
        let f = |k: &str| ok.get(k).and_then(Value::as_str).unwrap_or("0").to_string();
        Ok(VeniceOnChainTokens { vvv_wei: f("vvvWei"), svvv_wei: f("svvvWei"), diem_wei: f("diemWei") }) }
    pub async fn read_arc_balance(&self, address: &str) -> Result<ArcBalanceSnapshot, DoorFailure> { ensure_valid_address(address, "Arc wallet address")?;
        let ok = self.call_op(json!({ "op": "arc_status", "address": address }), |_| Ok(())).await?;
        let gw_opt = |k: &str| ok.get(k).filter(|v| !v.is_null()).map(|v| parse_amount_u64(Some(v)));
        let (gw_arc, gw_base, gw_eth) = (gw_opt("gatewayArcUnits"), gw_opt("gatewayBaseUnits"), gw_opt("gatewayEthUnits"));
        let gateway_balances_available = ok.get("gatewayBalancesAvailable").and_then(Value::as_bool).unwrap_or_else(|| gw_arc.is_some() && gw_base.is_some() && gw_eth.is_some());
        Ok(ArcBalanceSnapshot { chain_id: ok.get("chainId").and_then(Value::as_u64).unwrap_or(5042), block_number: ok.get("blockNumber").and_then(Value::as_u64).unwrap_or(0),
            native_wei: ok.get("nativeWei").and_then(Value::as_str).unwrap_or("0").into(), erc20_micro_usd: parse_amount_u64(ok.get("erc20Units")),
            base_usdc_micro_usd: ok.get("baseUsdcUnits").filter(|v| !v.is_null()).map(|v| parse_amount_u64(Some(v))),
            gateway_arc_micro_usd: gw_arc.unwrap_or(0), gateway_base_micro_usd: gw_base.unwrap_or(0), gateway_eth_micro_usd: gw_eth.unwrap_or(0), gateway_balances_available,
            gateway_error: ok.get("gatewayError").and_then(Value::as_str).map(str::to_string), cctp_arc_to_base_fast_fee_bps: ok.get("cctpArcToBaseFastFeeBps").and_then(Value::as_u64), }) }
    pub async fn list_boundless_models(&self) -> Result<Vec<u8>, DoorFailure> { let ok = self.call_op(json!({ "op": "models" }), |_| Ok(())).await?;
        if let Some(s) = ok.get("models").and_then(Value::as_str) { return Ok(s.as_bytes().to_vec()); }
        ok.get("models").map(|v| serde_json::to_vec(v).map_err(|_| DoorFailure::invalid_upstream())).unwrap_or_else(|| Err(DoorFailure::invalid_upstream())) }
    pub async fn boundless_chat_completion<F: FnMut(&[u8]) -> Result<(), String> + Send + 'static>(&self, private_key_hex: &str, deposit: Option<Value>, openai_body: &[u8],
        identity: &str, attribute_cloak: bool, on_deposit_keep: F,) -> Result<Vec<u8>, DoorFailure> { let key = normalize_b256_hex(private_key_hex)?;
        let body = std::str::from_utf8(openai_body).map_err(|_| DoorFailure::unreadable_request("the Boundless chat body is not UTF-8"))?; let ok = self.call_op(
            json!({ "op": "send", "key": key, "deposit": deposit, "body": body, "identity": identity, "attribute_cloak": attribute_cloak }), on_deposit_keep,).await?;
        if let Some(t) = ok.get("completion").and_then(Value::as_str).or_else(|| ok.as_str()) { return Ok(t.as_bytes().to_vec()); }
        serde_json::to_vec(&ok).map_err(|_| DoorFailure::invalid_upstream()) }
    pub async fn relay_quote(&self, origin: BridgeAsset, destination: BridgeAsset, user: &str, recipient: &str, amount_atomic: &str) -> Result<RelayBridgeQuote, DoorFailure> {
        ensure_valid_address(user, "sending wallet address")?; ensure_valid_address(recipient, "recipient wallet address")?;
        if amount_atomic.trim().is_empty() || !amount_atomic.bytes().all(|b| b.is_ascii_digit()) || amount_atomic.bytes().all(|b| b == b'0') {
            return Err(DoorFailure::invalid("Bridge amount must be greater than zero.")); } self.call_json(json!({
            "op": "relay_quote", "originChainId": origin.chain_id(), "destinationChainId": destination.chain_id(),
            "user": user, "recipient": recipient, "amountAtomic": amount_atomic, })).await }
    pub async fn relay_status(&self, request_id: &str) -> Result<RelayIntentStatus, DoorFailure> { let id = request_id.trim();
        if !is_valid_relay_request_id(id) { return Err(DoorFailure::invalid("Couldn't find this bridge transfer.")); }
        self.call_json(json!({ "op": "relay_status", "requestId": id })).await }
    pub async fn execute_arc_deposit(&self, key: &str, to: &str, amount_micros: u64) -> Result<RelayDepositReceipt, DoorFailure> {
        self.execute_relay_deposit("relay_arc_deposit", key, to, amount_micros).await }
    pub async fn execute_tempo_deposit(&self, key: &str, to: &str, amount_micros: u64) -> Result<RelayDepositReceipt, DoorFailure> {
        self.execute_relay_deposit("relay_tempo_deposit", key, to, amount_micros).await }
    pub async fn execute_base_permit(&self, key: &str, request_id: &str, permit: &RelayBasePermitPayload) -> Result<RelayPermitReceipt, DoorFailure> {
        let key = normalize_b256_hex(key)?; if !is_valid_relay_request_id(request_id) { return Err(DoorFailure::invalid(BAD_QUOTE_WORDS)); }
        ensure_valid_address(&permit.to, "bridge recipient address")?; self.call_json(json!({
            "op": "relay_base_permit", "key": key, "requestId": request_id, "permitApi": permit.api, "to": permit.to, "amount": permit.value, "validAfter": permit.valid_after,
            "validBefore": permit.valid_before, "nonce": permit.nonce, })).await }
    fn expected_atomic_for_micros(origin: BridgeAsset, amount_micros: u64) -> Option<String> {
        if !origin.is_stablecoin() || amount_micros == 0 { return None; }
        let extra_zeros = origin.relay_decimals().checked_sub(6)?;
        let mut out = amount_micros.to_string();
        out.extend(std::iter::repeat_n('0', extra_zeros));
        Some(out)
    }
    #[allow(clippy::too_many_arguments)] pub async fn execute_validated_bridge(&self, profile: SecurityProfile, spend_policy: &SpendPolicy, origin: BridgeAsset,
        destination: BridgeAsset, recipient: &str, quote: &RelayBridgeQuote, key: &str, amount_micros: u64,) -> Result<ValidatedBridgeExecution, DoorFailure> {
        CrossRailBridgePolicy::validate(profile, spend_policy, origin, destination, recipient, quote)
            .map_err(|v| DoorFailure::new(StatusCode::FORBIDDEN, "bridge_policy_blocked", v.to_string()))?;
        if origin.is_stablecoin() && Self::expected_atomic_for_micros(origin, amount_micros).as_deref() != Some(quote.amount_in_atomic.trim()) {
            return Err(DoorFailure::new(StatusCode::BAD_REQUEST, "bridge_amount_mismatch", BAD_QUOTE_WORDS));
        }
        match (origin, quote.execution_kind) {
            (BridgeAsset::ArcUsdc, BridgeExecutionKind::DepositAddress) => { let dep = quote.deposit_address.as_deref().ok_or_else(|| DoorFailure::invalid(BAD_QUOTE_WORDS))?;
                Ok(ValidatedBridgeExecution::Deposit(self.execute_arc_deposit(key, dep, amount_micros).await?)) }
            (BridgeAsset::TempoUsdce, BridgeExecutionKind::DepositAddress) => { let dep = quote.deposit_address.as_deref().ok_or_else(|| DoorFailure::invalid(BAD_QUOTE_WORDS))?;
                Ok(ValidatedBridgeExecution::Deposit(self.execute_tempo_deposit(key, dep, amount_micros).await?)) }
            (BridgeAsset::BaseUsdc, BridgeExecutionKind::BaseEip3009Permit) => { let p = quote.base_permit.as_ref().ok_or_else(|| DoorFailure::invalid(BAD_QUOTE_WORDS))?;
                Ok(ValidatedBridgeExecution::Permit(self.execute_base_permit(key, &quote.request_id, p).await?)) }
            (BridgeAsset::EthereumEth, BridgeExecutionKind::DepositAddress) => Err(DoorFailure::new(StatusCode::BAD_REQUEST, "ethereum_origin_uses_zkapi_transfer",
                "Bridging from ETH isn't available yet. Choose another network to send from.",)), _ => Err(DoorFailure::invalid(BAD_QUOTE_WORDS)), } }
    pub async fn close_boundless_channel<F: FnMut(&[u8]) -> Result<(), String> + Send + 'static>(&self, key: &str, deposit: Value, model: &str, keep: F,
    ) -> Result<(), DoorFailure> { let key = normalize_b256_hex(key)?; self.call_op(json!({ "op": "close", "key": key, "deposit": deposit, "model": model }), keep).await?; Ok(()) }
    pub async fn withdraw_boundless_channel(&self, key: &str, deposit: Value) -> Result<BoundlessWithdrawReceipt, DoorFailure> {
        self.call_json(json!({ "op": "withdraw", "key": normalize_b256_hex(key)?, "deposit": deposit })).await }
    pub async fn send_arc_usdc(&self, key: &str, to: &str, amount_micros: u64) -> Result<ArcTransferReceipt, DoorFailure> {
        self.call_json(json!({ "op": "arc_transfer", "key": normalize_b256_hex(key)?, "to": gateway_recipient(to)?, "amount": positive_amount(amount_micros)? })).await }
    pub async fn circle_gateway_deposit(&self, key: &str, amount_micros: u64) -> Result<CircleGatewayDepositReceipt, DoorFailure> {
        self.call_json(json!({ "op": "circle_gateway_deposit", "key": normalize_b256_hex(key)?, "sourceDomain": ARC_DOMAIN, "amount": positive_amount(amount_micros)? })).await }
    pub async fn circle_gateway_estimate(&self, depositor: &str, recipient: &str, amount_micros: u64) -> Result<CircleGatewayEstimate, DoorFailure> { self.call_json(json!({
            "op": "circle_gateway_estimate", "sourceDomain": ARC_DOMAIN, "destinationDomain": BASE_DOMAIN,
            "depositor": gateway_recipient(depositor)?, "recipient": gateway_recipient(recipient)?,
            "amount": positive_amount(amount_micros)?, "maxFee": GATEWAY_QUOTE_MAX_FEE.to_string(), "enableForwarder": true, })).await }
    pub async fn circle_gateway_transfer(&self, key: &str, recipient: &str, amount_micros: u64, max_fee_micros: u64) -> Result<CircleGatewayTransferReceipt, DoorFailure> {
        let (key, recipient, amount) = (normalize_b256_hex(key)?, gateway_recipient(recipient)?, positive_amount(amount_micros)?);
        if !(GATEWAY_LEAST_MAX_FEE..=GATEWAY_MOST_MAX_FEE).contains(&max_fee_micros) {
            return Err(DoorFailure::invalid("The fee limit is outside $0.25 to $50.00. Get a new quote, then try again.")); } self.call_json(json!({
            "op": "circle_gateway_transfer", "key": key, "sourceDomain": ARC_DOMAIN, "destinationDomain": BASE_DOMAIN,
            "recipient": recipient, "amount": amount, "maxFee": max_fee_micros.to_string(), "enableForwarder": true, "executeMint": false, })).await }
    pub async fn circle_gateway_status(&self, transfer_id: &str) -> Result<CircleGatewayStatus, DoorFailure> { let id = transfer_id.trim(); if !is_gateway_transfer_id(id) {
            return Err(DoorFailure::invalid("That transfer number does not read. Check it, then try again.")); }
        self.call_json(json!({ "op": "circle_gateway_status", "transferId": id })).await }
    pub async fn circle_cctp_burn(&self, key: &str, recipient: &str, amount_micros: u64, fast_fee_bps: Option<u64>) -> Result<CircleCctpBurnReceipt, DoorFailure> {
        let (key, recipient) = (normalize_b256_hex(key)?, gateway_recipient(recipient)?);
        if amount_micros == 0 { return Err(DoorFailure::invalid("Bridge amount must be greater than $0.00.")); }
        let max_fee = recommended_cctp_max_fee(amount_micros, fast_fee_bps, true);
        if max_fee >= amount_micros { return Err(DoorFailure::invalid("CCTP maxFee must be strictly less than burn amount.")); } self.call_json(json!({
            "op": "circle_cctp_burn", "key": key, "sourceDomain": ARC_DOMAIN, "destinationDomain": BASE_DOMAIN,
            "recipient": recipient, "amount": amount_micros.to_string(), "maxFee": max_fee.to_string(), "minFinalityThreshold": CCTP_FAST_FINALITY, })).await }
    pub async fn circle_cctp_attestation(&self, burn_tx_hash: &str) -> Result<CircleCctpAttestation, DoorFailure> { let hash = burn_tx_hash.trim();
        if !is_tx_hash(hash) { return Err(DoorFailure::invalid("That transaction does not read. Check it, then try again.")); }
        self.call_json(json!({ "op": "circle_cctp_attestation", "sourceDomain": ARC_DOMAIN, "txHash": hash })).await }
    pub async fn circle_cctp_mint(&self, key: &str, att: &CircleCctpAttestation) -> Result<CircleCctpMintReceipt, DoorFailure> { let key = normalize_b256_hex(key)?;
        if !att.is_ready() { return Err(DoorFailure::invalid("Circle hasn't finished this burn yet. Check its status again in a few seconds.")); } self.call_json(json!({
            "op": "circle_cctp_mint", "key": key, "destinationDomain": BASE_DOMAIN, "message": att.message, "attestation": att.attestation, })).await }
    #[allow(clippy::too_many_arguments)] async fn stream_proxy_op(&self, op: &'static str, provider: Option<&str>, label: &str, identity: &str,
        method: &'static str, url: &str, headers: Value, body: Option<&[u8]>,) -> Result<VeniceAnswer, VeniceStop> { let mut req = json!({
            "op": op, "identity": identity, "method": method, "url": url, "headers": headers, "body": body.map(String::from_utf8_lossy), });
        if let Some(p) = provider { req["provider"] = Value::String(p.to_string()); } let request = serde_json::to_vec(&req)
            .map_err(|_| VeniceStop::new(VeniceStopKind::Unreachable, false, format!("the {label} request did not encode")))?; let opener = Arc::clone(&self.opener);
        let auth_token = self.auth_token.clone();
        let line = VeniceLine(Arc::new(Mutex::new(PayLine::default()))); let thread_line = Arc::clone(&line.0); let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        tokio::task::spawn_blocking(move || { let Ok(PayConnection { mut stream, hang_up }) = opener() else {
                let _ = tx.blocking_send(Err(VeniceStop::new(VeniceStopKind::Unreachable, false, "the sender could not be reached"))); return; };
            if !thread_line.lock().unwrap_or_else(PoisonError::into_inner).opened(hang_up) { return; }
            if let Err(stop) = exchange_venice(&mut stream, auth_token.as_deref().map(|s| s.as_str()), &request, |a| tx.blocking_send(Ok(a)).is_ok()) { let _ = tx.blocking_send(Err(stop)); } }); match rx.recv().await {
            Some(Ok(VeniceArrival::Head(status, headers))) => Ok(VeniceAnswer { status, headers, arrivals: rx, _line: line }), Some(Err(stop)) => Err(stop),
            _ => Err(VeniceStop::new(VeniceStopKind::Unreachable, true, format!("the {label} request's task failed"))), } }
    pub(crate) async fn venice_stream(&self, id: &str, method: &'static str, url: &str, headers: BTreeMap<&'static str, String>, body: Option<&[u8]>) -> Result<VeniceAnswer, VeniceStop> {
        self.stream_proxy_op("venice", None, "Venice", id, method, url, json!(headers), body).await }
    pub(crate) async fn surplus_stream(&self, id: &str, method: &'static str, url: &str, headers: BTreeMap<String, String>, body: Option<&[u8]>) -> Result<VeniceAnswer, VeniceStop> {
        self.stream_proxy_op("surplus", None, "Surplus", id, method, url, json!(headers), body).await }
    pub(crate) async fn provider_stream(&self, provider: &str, id: &str, method: &'static str, url: &str, headers: BTreeMap<String, String>, body: Option<&[u8]>) -> Result<VeniceAnswer, VeniceStop> {
        self.stream_proxy_op("provider_proxy", Some(provider), provider, id, method, url, json!(headers), body).await }
    pub(crate) async fn provider_whole(&self, provider: &str, id: &str, method: &'static str, url: &str, headers: BTreeMap<String, String>, body: Option<&[u8]>) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), VeniceStop> {
        let a = self.provider_stream(provider, id, method, url, headers, body).await?; Ok((a.status, a.headers.clone(), a.whole().await?)) }
    pub(crate) async fn surplus_whole(&self, id: &str, method: &'static str, url: &str, headers: BTreeMap<String, String>, body: Option<&[u8]>) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), VeniceStop> {
        let a = self.surplus_stream(id, method, url, headers, body).await?; Ok((a.status, a.headers.clone(), a.whole().await?)) }
    pub async fn surplus_permit2_status(&self, address: &str) -> Result<cloak_core::SurplusPermit2Status, DoorFailure> {
        Ok(parse_surplus_permit2_status_json(address, &self.call_op(json!({ "op": "surplus_permit2_status", "address": address }), |_| Ok(())).await?)) }
    pub async fn surplus_payment_nonce_status(&self, address: &str, scheme: &str, nonce: &str) -> Result<SurplusPaymentNonceStatus, DoorFailure> {
        ensure_valid_address(address, "Surplus wallet address")?; let (s, n) = (scheme.trim(), nonce.trim());
        if n.is_empty() { return Err(DoorFailure::invalid("Signed Surplus nonce is missing.")); }
        self.call_json(json!({ "op": "surplus_payment_nonce_status", "address": address, "scheme": s, "nonce": n })).await }
    pub async fn surplus_permit2_approve(&self, key: &str, amount_micro_usd: u64) -> Result<String, DoorFailure> {
        let ok = self.call_op(json!({ "op": "surplus_permit2_approve", "key": normalize_b256_hex(key)?, "amount": amount_micro_usd.to_string() }), |_| Ok(())).await?;
        ok.get("transaction").or_else(|| ok.get("txHash")).and_then(Value::as_str).map(str::to_string).ok_or_else(DoorFailure::invalid_upstream) }
    pub(crate) async fn venice_whole(&self, id: &str, method: &'static str, url: &str, headers: BTreeMap<&'static str, String>, body: Option<&[u8]>) -> Result<(u16, Vec<u8>), VeniceStop> {
        let a = self.venice_stream(id, method, url, headers, body).await?; Ok((a.status, a.whole().await?)) }
    async fn venice_signature(&self, op: &str, key: &str, field: &str, text: String) -> Option<String> { let mut req = json!({ "op": op, "key": normalize_b256_hex(key).ok()? });
        req[field] = Value::String(text); self.call_op(req, |_| Ok(())).await.ok()?.get("signature")?.as_str().map(str::to_string) }
    pub async fn venice_sign_in(&self, key: &str, address: &str, url: &str) -> Result<String, VeniceStop> { let mut nonce = [0u8; 16]; OsRng.fill_bytes(&mut nonce);
        let nonce = hex::encode(nonce); let now = Utc::now(); let issued = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let expires = (now + ChronoDuration::seconds(300)).to_rfc3339_opts(SecondsFormat::Millis, true); let msg = venice_sign_in_message(address, url, &nonce, &issued, &expires);
        let sig = self.venice_signature("venice_sign", key, "message", msg).await
            .ok_or_else(|| VeniceStop::new(VeniceStopKind::Signing, false, "the signer did not sign the sign-in"))?;
        Ok(venice_sign_in_header(address, url, &nonce, &issued, &expires, &sig)) }
    pub async fn read_venice_wallet_balance(&self, key: &str, address: &str, identity: &str) -> Result<VeniceWalletBalance, VeniceStop> {
        let url = format!("{VENICE_API}x402/balance/{address}"); let hdrs = BTreeMap::from([("sign-in-with-x", self.venice_sign_in(key, address, &url).await?)]);
        let (status, body) = self.venice_whole(identity, "GET", &url, hdrs, None).await?; read_venice_wallet_balance_answer(status, &body) }
    pub async fn venice_top_up_terms(&self, identity: &str) -> Result<VeniceTopUpTerms, VeniceStop> {
        let (status, body) = self.venice_whole(identity, "POST", &format!("{VENICE_API}x402/top-up"), BTreeMap::new(), None).await?;
        if status != 402 { return Err(VeniceStop::answered(status, &body, false)); } read_venice_top_up_terms(&body) }
    pub async fn add_venice_credit(&self, key: &str, address: &str, amount: u64, identity: &str) -> Result<VeniceTopUp, VeniceStop> {
        self.add_venice_credit_with_guard(key, address, amount, identity, None, None, |_| Ok(())).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn add_venice_credit_with_guard<F>(
        &self,
        key: &str,
        address: &str,
        amount: u64,
        identity: &str,
        before_usdc_micro_usd: Option<u64>,
        before_credit_micro_usd: Option<u64>,
        mut on_signing: F,
    ) -> Result<VeniceTopUp, VeniceStop>
    where
        F: FnMut(cloak_core::VeniceTopUpGuard) -> Result<(), String>,
    {
        let terms = self.venice_top_up_terms(identity).await
            .map_err(|s| VeniceStop::new(s.kind, false, format!("the terms stopped: {}", s.detail)))?;
        if amount < terms.least { return Err(VeniceStop::new(VeniceStopKind::BelowLeast, false, "below Venice's least")); }
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        let now_i64 = Utc::now().timestamp();
        let transfer = VeniceTransfer::new(address, &terms, amount, now_i64, nonce);
        let sig = self.venice_signature("venice_typed", key, "typed", transfer.typed_data(&terms)).await
            .ok_or_else(|| VeniceStop::new(VeniceStopKind::Signing, false, "the signer did not sign the payment"))?;
        let now_u64 = now_i64.max(0) as u64;
        let guard = cloak_core::VeniceTopUpGuard {
            address: address.into(),
            amount_micro_usd: amount,
            started_at_unix: now_u64,
            expires_at_unix: now_u64.saturating_add(terms.timeout.max(60) as u64).saturating_add(30),
            before_usdc_micro_usd,
            before_credit_micro_usd,
        };
        on_signing(guard).map_err(|e| VeniceStop::new(VeniceStopKind::Failed, false, format!("refused to transmit Venice top-up before persisting guard: {e}")))?;
        let hdrs = BTreeMap::from([("payment-signature", transfer.payment_header(&sig))]);
        let (status, body) = self.venice_whole(identity, "POST", &format!("{VENICE_API}x402/top-up"), hdrs, None).await?; read_venice_top_up_answer(status, &body) } }
#[derive(Debug, Clone, PartialEq, Eq)] pub enum ValidatedBridgeExecution { Deposit(RelayDepositReceipt), Permit(RelayPermitReceipt) }
fn unwrap_sender_answer(raw: &[u8]) -> Result<Value, DoorFailure> { let val: Value = serde_json::from_slice(raw).map_err(|_| DoorFailure::invalid_upstream())?;
    if let Some(ok) = val.get("ok") { return Ok(ok.clone()); }
    if let Some(stop) = val.get("stop") { return Err(map_sender_stop(stop.get("code").and_then(Value::as_str).unwrap_or("failed"),
            stop.get("detail").and_then(Value::as_str).unwrap_or_default(),)); } Err(DoorFailure::invalid_upstream()) }
fn map_sender_stop(code: &str, detail: &str) -> DoorFailure { let (status, out_code, msg) = match code {
        "no_funds" => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds", "The wallet doesn't have enough for this. Add funds, then try again."),
        "wallet_refused" => (StatusCode::UNAUTHORIZED, "wallet_refused", "The provider turned the wallet away. Try again."),
        "root_key_retired" => (StatusCode::CONFLICT, "root_key_retired", "This Tempo address was upgraded to a T14 configurable account and its original key was retired. Manage it with its active weighted owners or create a new Tempo wallet."),
        "model_unavailable" => (StatusCode::NOT_FOUND, "model_unavailable", "The provider can't use this model now. Pick another."),
        "tor_down" => (StatusCode::SERVICE_UNAVAILABLE, "tor_down", "Cloak couldn't reach the provider (slow or dropped connection). Try again."),
        "tor_exit_blocked" => (StatusCode::SERVICE_UNAVAILABLE, "tor_exit_blocked", "The provider's firewall turned the request away. Try again in a moment."),
        _ => (StatusCode::BAD_GATEWAY, "sender_failed", "No complete answer came back. Check your balances before trying again."), };
    DoorFailure::new(status, out_code, msg).with_detail(format!("{code}: {detail}")) }
pub fn is_nonzero_evm_address(address: &str) -> bool {
    address.trim().strip_prefix("0x").is_some_and(|b| b.len() == 40 && b.bytes().all(|c| c.is_ascii_hexdigit()) && b.bytes().any(|c| c != b'0')) }
fn gateway_recipient(address: &str) -> Result<&str, DoorFailure> { is_nonzero_evm_address(address)
        .then(|| address.trim()).ok_or_else(|| DoorFailure::invalid("That address does not read. Check it, then try again.")) }
fn positive_amount(micros: u64) -> Result<String, DoorFailure> { (micros > 0).then(|| micros.to_string()).ok_or_else(|| DoorFailure::invalid("Enter an amount above $0.00.")) }
fn ensure_valid_address(addr: &str, label: &str) -> Result<(), DoorFailure> {
    is_valid_evm_address(addr).then_some(()).ok_or_else(|| DoorFailure::invalid(format!("Invalid {label}."))) }
fn normalize_b256_hex(raw: &str) -> Result<String, DoorFailure> { let t = raw.trim(); let body = t.strip_prefix("0x").unwrap_or(t);
    if body.len() != 64 || !body.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(DoorFailure::invalid("Couldn't read wallet key.")); }
    Ok(format!("0x{}", body.to_ascii_lowercase())) }
fn parse_amount_u64(val: Option<&Value>) -> u64 { match val { Some(Value::Number(n)) => n.as_u64().unwrap_or(0), Some(Value::String(s)) => s.trim().parse().unwrap_or(0), _ => 0 } }
pub fn fresh_64_hex_identity() -> String { let mut bytes = [0u8; 32]; OsRng.fill_bytes(&mut bytes); hex::encode(bytes) }
fn parse_saturated_u64(val: Option<&Value>) -> u64 { match val { Some(Value::Number(n)) => n.as_u64().unwrap_or(0), Some(Value::String(raw)) => { let s = raw.trim();
            if let Some(hex_body) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) { if hex_body.is_empty() || !hex_body.bytes().all(|b| b.is_ascii_hexdigit()) { return 0; }
                let t = hex_body.trim_start_matches('0'); return if t.is_empty() { 0 } else if t.len() > 16 { u64::MAX } else { u64::from_str_radix(t, 16).unwrap_or(u64::MAX) }; }
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) { return 0; } let t = s.trim_start_matches('0'); if t.is_empty() { 0 } else { t.parse().unwrap_or(u64::MAX) }
        } _ => 0, } }
fn parse_surplus_permit2_status_json(address: &str, ok: &Value) -> cloak_core::SurplusPermit2Status {
    let usdc = parse_saturated_u64(ok.get("usdcBalance")).max(parse_saturated_u64(ok.get("usdc_balance")));
    let allowance = parse_saturated_u64(ok.get("permit2Allowance")).max(parse_saturated_u64(ok.get("allowance")));
    let eth_wei = ["ethBalanceWei", "eth_balance_wei", "ethBalance", "eth_balance"].iter().find_map(|k| ok.get(*k))
        .and_then(|v| match v { Value::String(s) => Some(s.trim().to_string()), Value::Number(n) => Some(n.to_string()), _ => None })
        .filter(|s| !s.is_empty()).unwrap_or_else(|| "0".into()); let has_gas = ok.get("hasMinimumGas").or_else(|| ok.get("has_minimum_gas")).and_then(Value::as_bool)
        .unwrap_or_else(|| eth_wei.parse::<u128>().unwrap_or(0) >= 20_000_000_000_000); cloak_core::SurplusPermit2Status {
        address: address.into(), usdc_balance_micro_usd: usdc, eth_balance_wei: eth_wei, allowance_micro_usd: allowance, has_gas_for_approval: has_gas, upto_ready: allowance > 0, }
}
#[cfg(test)]
mod tests { use super::*; use std::net::TcpListener; use std::sync::{Arc, Mutex as StdMutex};
    const KEY: &str = "0x1111111111111111111111111111111111111111111111111111111111111111"; const WALLET: &str = "0x1111111111111111111111111111111111111111";
    const DEST: &str = "0x2222222222222222222222222222222222222222";
    fn spawn_mock_sender_server<H: Fn(Value, &mut TcpStream) -> Value + Send + Sync + 'static>(handler: H) -> SocketAddr { let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap(); let handler = Arc::new(handler); std::thread::spawn(move || { for mut stream in listener.incoming().flatten() {
                let h = Arc::clone(&handler); std::thread::spawn(move || { write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                    let Some((SENDER_FRAME_REQUEST, payload)) = read_wire_frame(&mut stream).unwrap() else { return; };
                    let reply = h(serde_json::from_slice(&payload).unwrap(), &mut stream);
                    write_wire_frame(&mut stream, SENDER_FRAME_ANSWER, &serde_json::to_vec(&reply).unwrap()).unwrap(); }); } }); addr }
    struct Scripted { input: io::Cursor<Vec<u8>>, written: Vec<u8> }
    impl Read for Scripted { fn read(&mut self, b: &mut [u8]) -> io::Result<usize> { self.input.read(b) } }
    impl Write for Scripted {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> { self.written.extend_from_slice(b); Ok(b.len()) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) } }
    #[cfg(unix)]
    #[test]
    fn the_helper_starts_with_its_socket_and_no_tor_address() { use std::os::unix::fs::PermissionsExt; let dir = tempfile::tempdir().unwrap();
        let (args_path, token_path, helper) = (dir.path().join("args"), dir.path().join("token"), dir.path().join("fake-cloak-sender"));
        std::fs::write(&helper, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s' \"$CLOAK_SENDER_AUTH_TOKEN\" > '{}'\necho ready\nexec cat > /dev/null\n", args_path.display(), token_path.display())).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap(); let client = SenderSidecarClient::spawn(&helper, dir.path()).unwrap();
        let args: Vec<String> = std::fs::read_to_string(&args_path).unwrap().lines().map(str::to_string).collect(); assert_eq!(args.len(), 2); assert_eq!(args[0], "--unix");
        assert!(Path::new(&args[1]).starts_with(dir.path().join("run")));
        let tok = std::fs::read_to_string(&token_path).unwrap();
        assert_eq!(tok.len(), 64); assert!(tok.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(!args.iter().any(|a| a.contains(&tok))); drop(client); }
    #[test]
    fn a_request_without_a_turn_is_never_written_and_costs_nothing() { let mut wrong = Vec::new(); write_wire_frame(&mut wrong, SENDER_FRAME_ANSWER, b"{}").unwrap();
        for input in [Vec::new(), wrong] { let mut s = Scripted { input: io::Cursor::new(input), written: Vec::new() };
            let err = exchange_sender_frames(&mut s, br#"{"op":"send"}"#, |_| Ok(())).unwrap_err(); assert_eq!(err.code, "sender_no_turn");
            assert!(s.written.is_empty() && crate::hold::nothing_charged(&err)); } }
    #[tokio::test]
    async fn sender_client_executes_exact_y_r_s_k_a_framing_and_balances() { let kept = Arc::new(StdMutex::new(Vec::<Vec<u8>>::new()));
        let addr = spawn_mock_sender_server(move |req, stream| match req["op"].as_str().unwrap() {
            "wallet" => json!({"ok": {"balance": "12500000", "least": "1000000", "setup": true, "deposit": {"deposit": "5000000", "spent": "1200000", "gone": false}}}),
            "venice_funds" => json!({"ok": {"balance": "7400000"}}),
            "arc_status" => json!({"ok": {"chainId": 5042, "blockNumber": 12345, "nativeWei": "9000000000000000000", "erc20Units": "9000000", "baseUsdcUnits": "7400000", "gatewayArcUnits": "1000000", "gatewayBaseUnits": "0", "gatewayEthUnits": "0", "cctpArcToBaseFastFeeBps": 1}}),
            "send" => { write_wire_frame(stream, SENDER_FRAME_KEEP, br#"{"channelId":"0x01"}"#).unwrap(); let (k, p) = read_wire_frame(stream).unwrap().unwrap();
                assert_eq!((k, p.is_empty()), (SENDER_FRAME_KEPT, true));
                json!({"ok": {"completion": "{\"id\":\"chatcmpl-mpp\",\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"paid ok\"}}]}"}}) }
            "relay_quote" => json!({"ok": {"requestId": "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581", "originChainId": 5042, "destinationChainId": 4217, "executionKind": "depositAddress", "depositAddress": "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be", "basePermit": null, "amountInAtomic": "5000000000000000000", "amountInFormatted": "5.00", "amountInSymbol": "USDC", "amountInUsd": "5.00", "amountOutFormatted": "4.95", "amountOutSymbol": "USDC.e", "amountOutUsd": "4.95", "relayerFeeUsd": "0.04", "gasFeeUsd": "0.01", "timeEstimateSeconds": 5}}),
            "relay_arc_deposit" => json!({"ok": {"txHash": format!("0x{}", "aa".repeat(32)), "chainId": 5042, "from": WALLET, "to": "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be", "amountMicros": "5000000"}}),
            _ => json!({"stop": {"code": "failed", "detail": "unexpected"}}), }); let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let tempo = client.read_tempo_balance(WALLET, None).await.unwrap(); assert_eq!((tempo.balance_micro_usd, tempo.deposit_remaining_micro_usd), (12_500_000, 3_800_000));
        assert_eq!(client.read_venice_base_balance(WALLET).await.unwrap(), 7_400_000); assert_eq!(client.read_arc_balance(WALLET).await.unwrap().erc20_micro_usd, 9_000_000);
        let kc = Arc::clone(&kept); let reply = client.boundless_chat_completion(KEY, None, br#"{"model":"qwen","messages":[]}"#, &fresh_64_hex_identity(), false, move |d| {
            kc.lock().unwrap().push(d.to_vec()); Ok(()) }).await.unwrap(); assert!(String::from_utf8_lossy(&reply).contains("paid ok") && kept.lock().unwrap().len() == 1);
        let quote = client.relay_quote(BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, WALLET, WALLET, "5000000000000000000").await.unwrap();
        assert_eq!(quote.execution_kind, BridgeExecutionKind::DepositAddress);
        assert_eq!(client.execute_validated_bridge(SecurityProfile::LocalOnly, &SpendPolicy::default(), BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, WALLET, &quote, KEY, 5_000_000).await.unwrap_err().code, "bridge_policy_blocked");
        assert_eq!(client.execute_validated_bridge(SecurityProfile::PrivateCloud, &SpendPolicy::default(), BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, WALLET, &quote, KEY, 9_999_999).await.unwrap_err().code, "bridge_amount_mismatch");
        assert!(matches!(client.execute_validated_bridge(SecurityProfile::PrivateCloud, &SpendPolicy::default(), BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, WALLET, &quote, KEY, 5_000_000).await.unwrap(), ValidatedBridgeExecution::Deposit(_)));
    }
    #[test]
    fn rejects_non_loopback_sender_tcp_endpoint() { assert!(SenderSidecarClient::connect_tcp("8.8.8.8:8020".parse().unwrap()).is_err()); }
    #[tokio::test]
    async fn arc_and_gateway_go_only_from_arc_to_base_with_the_macs_checks() { let seen = Arc::new(StdMutex::new(Vec::<Value>::new())); let sc = Arc::clone(&seen);
        let addr = spawn_mock_sender_server(move |req, _| { sc.lock().unwrap().push(req.clone()); match req["op"].as_str().unwrap_or("") {
                "arc_transfer" => json!({"ok": {"txHash": "0xabc", "blockNumber": null, "from": WALLET, "to": req["to"], "amount": req["amount"]}}),
                "circle_gateway_deposit" => json!({"ok": {"depositTxHash": "0xdep", "sourceDomain": 26, "amount": req["amount"]}}),
                "circle_gateway_estimate" => json!({"ok": {"baseFeeUSDC": "0.01", "forwardingFeeUSDC": null, "totalFeeUSDC": "0.01", "totalFeeMicros": "10000", "maxBlockHeight": "999"}}),
                "circle_gateway_transfer" => json!({"ok": {"transferId": "tr_1", "attestation": null, "operatorSignature": null, "totalFeeUSDC": null, "mintTxHash": null, "sourceDomain": 26, "destinationDomain": 6, "amount": req["amount"]}}),
                "circle_gateway_status" => json!({"ok": {"transferId": req["transferId"], "status": "forwarding", "mintTxHash": null, "hasAttestation": true}}),
                _ => json!({"stop": {"code": "failed", "detail": "unexpected"}}), } }); let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        for to in ["not-an-address", "0x0000000000000000000000000000000000000000", "0x22222222222222222222222222222222222222"] {
            assert!(client.send_arc_usdc(KEY, to, 1_000_000).await.is_err()); assert!(client.circle_gateway_estimate(WALLET, to, 1_000_000).await.is_err());
            assert!(client.circle_gateway_transfer(KEY, to, 1_000_000, 250_000).await.is_err()); }
        assert!(client.send_arc_usdc(KEY, DEST, 0).await.is_err() && client.circle_gateway_deposit(KEY, 0).await.is_err() && client.circle_gateway_estimate(WALLET, DEST, 0).await.is_err());
        for fee in [249_999, 50_000_001] { assert!(client.circle_gateway_transfer(KEY, DEST, 1_000_000, fee).await.is_err()); }
        for id in ["", "tr/1", &"a".repeat(129), "tr 1"] { assert!(client.circle_gateway_status(id).await.is_err()); } assert!(seen.lock().unwrap().is_empty());
        let padded = format!("  {DEST}\n"); assert_eq!(client.send_arc_usdc(KEY, &padded, 2_500_000).await.unwrap().amount, "2500000");
        client.circle_gateway_deposit(KEY, 3_000_000).await.unwrap();
        assert_eq!(client.circle_gateway_estimate(WALLET, &padded, 5_000_000).await.unwrap().total_fee_micros, 10_000);
        assert_eq!(client.circle_gateway_transfer(KEY, &padded, 5_000_000, 250_000).await.unwrap().transfer_id.as_deref(), Some("tr_1"));
        assert!(client.circle_gateway_status(" tr_1 ").await.unwrap().has_attestation); assert_eq!(seen.lock().unwrap().len(), 5); }
    #[tokio::test]
    async fn cctp_burns_on_arc_and_mints_on_base_only_with_circles_finished_attestation() { let seen = Arc::new(StdMutex::new(Vec::<Value>::new())); let sc = Arc::clone(&seen);
        let burn = format!("0x{}", "ab".repeat(32)); let burn_c = burn.clone(); let addr = spawn_mock_sender_server(move |req, _| { sc.lock().unwrap().push(req.clone());
            match req["op"].as_str().unwrap_or("") {
                "circle_cctp_burn" => json!({"ok": {"burnTxHash": burn_c, "sourceDomain": 26, "destinationDomain": 6, "recipient": req["recipient"], "amount": req["amount"]}}),
                "circle_cctp_attestation" => json!({"ok": {"status": "complete", "message": "0x0102", "attestation": "0x0304"}}),
                "circle_cctp_mint" => json!({"ok": {"mintTxHash": format!("0x{}", "cd".repeat(32)), "destinationDomain": 6}}),
                _ => json!({"stop": {"code": "failed", "detail": "unexpected"}}), } }); let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let att = |s: &str, m: Option<&str>, a: Option<&str>| CircleCctpAttestation {
            status: s.into(), message: m.map(str::to_string), attestation: a.map(str::to_string), already_minted: None, };
        assert!(client.circle_cctp_burn(KEY, "0x0000000000000000000000000000000000000000", 1_000_000, None).await.is_err());
        assert!(client.circle_cctp_burn(KEY, DEST, 0, None).await.is_err());
        for h in ["", "0xabc", &format!("0x{}", "zz".repeat(32))] { assert!(client.circle_cctp_attestation(h).await.is_err()); }
        let mut already = att("complete", Some("0x0102"), Some("0x0304")); already.already_minted = Some(true);
        for bad in [att("pending", None, None), att("complete", Some("0x"), Some("0x0304")), att("complete", Some("0102"), Some("0x0304")), already] {
            assert!(!bad.is_ready() && client.circle_cctp_mint(KEY, &bad).await.is_err()); } assert!(seen.lock().unwrap().is_empty());
        let r = client.circle_cctp_burn(KEY, &format!(" {DEST}\n"), 50_000, Some(2)).await.unwrap();
        assert_eq!((r.burn_tx_hash.as_str(), r.amount.as_str()), (burn.as_str(), "50000")); let fin = client.circle_cctp_attestation(&format!(" {burn} ")).await.unwrap();
        assert!(fin.is_ready() && att("COMPLETE", Some("0x0102"), Some("0x0304")).is_ready()); assert_eq!(client.circle_cctp_mint(KEY, &fin).await.unwrap().destination_domain, 6);
        assert_eq!(seen.lock().unwrap().len(), 3); }
    #[test]
    fn recommended_fees_scale_and_clamp() { assert_eq!(recommended_cctp_max_fee(0, Some(2), true), 0); assert_eq!(recommended_cctp_max_fee(5_000_000, Some(2), false), 0);
        assert_eq!(recommended_cctp_max_fee(5_000, Some(2), true), 4_999); assert_eq!(recommended_cctp_max_fee(50_000, Some(2), true), 10_000);
        assert_eq!(recommended_cctp_max_fee(10_000_000_000, Some(5), true), 10_000_000); assert_eq!(recommended_gateway_max_fee(0), 250_000);
        assert_eq!(recommended_gateway_max_fee(1_000_000), 1_500_000); assert_eq!(recommended_gateway_max_fee(u64::MAX), 50_000_000); }
    #[tokio::test]
    async fn surplus_nonce_and_boundless_close_withdraw() { let addr = spawn_mock_sender_server(|req, stream| match req["op"].as_str().unwrap() {
            "surplus_payment_nonce_status" => json!({"ok": {"settled": true, "scheme": req["scheme"]}}), "close" => { write_wire_frame(stream, SENDER_FRAME_KEEP, b"null").unwrap();
                assert_eq!(read_wire_frame(stream).unwrap().unwrap().0, SENDER_FRAME_KEPT); json!({"ok": {}}) }
            "withdraw" => json!({"ok": {"step": "requested", "transaction": "0xdef"}}), _ => json!({"stop": {"code": "failed", "detail": "unexpected"}}), });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap(); let st = client.surplus_payment_nonce_status(WALLET, "upto", "424242").await.unwrap();
        assert!(st.settled && st.scheme == "upto"); let kept = Arc::new(StdMutex::new(Vec::<Vec<u8>>::new())); let kc = Arc::clone(&kept);
        client.close_boundless_channel(KEY, json!({"channelId": "0x01"}), "qwen", move |d| { kc.lock().unwrap().push(d.to_vec()); Ok(()) }).await.unwrap();
        assert_eq!(*kept.lock().unwrap(), vec![b"null".to_vec()]);
        assert_eq!(client.withdraw_boundless_channel(KEY, json!({"channelId": "0x01"})).await.unwrap().step, "requested"); }
    fn usdc_entry(amount: &str, timeout: i64) -> Value {
        json!({"scheme": "exact", "network": "eip155:8453", "asset": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "amount": amount, "payTo": "0x3333333333333333333333333333333333333333", "maxTimeoutSeconds": timeout, "extra": {"name": "USD Coin", "version": "2"}})
    }
    fn terms_of(accepts: Value) -> Result<VeniceTopUpTerms, VeniceStop> { read_venice_top_up_terms(&serde_json::to_vec(&json!({ "accepts": accepts })).unwrap()) }
    #[test]
    fn venice_terms_transfer_sign_in_and_answers() {
        let other = json!({"scheme": "exact", "network": "eip155:1", "asset": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "amount": "1"});
        let terms = terms_of(json!([other, usdc_entry("5000000", 300)])).unwrap(); assert_eq!((terms.least, terms.timeout), (5_000_000, 300));
        for bad in [usdc_entry("5000000", 29), usdc_entry("5000000", 86_401), usdc_entry("five", 300)] {
            assert_eq!(terms_of(json!([bad])).unwrap_err().kind, VeniceStopKind::NotUsdc); } assert_eq!(read_venice_top_up_terms(b"[1]").unwrap_err().kind, VeniceStopKind::Failed);
        let now = 1_800_000_000; let t = VeniceTransfer::new(WALLET, &terms, 7_250_000, now, [0xab; 32]);
        let msg = format!(r#"{{"from":"{WALLET}","to":"0x3333333333333333333333333333333333333333","value":"7250000","validAfter":"1799999400","validBefore":"1800000300","nonce":"0x{}"}}"#, "ab".repeat(32));
        assert!(t.typed_data(&terms).contains(&msg));
        assert_eq!(String::from_utf8(BASE64.decode(t.payment_header("0xsig")).unwrap()).unwrap(), format!(r#"{{"x402Version":2,"scheme":"exact","network":"base","payload":{{"signature":"0xsig","authorization":{msg}}}}}"#));
        assert_eq!(String::from_utf8(BASE64.decode(venice_sign_in_header("0xA", "https://u", "n", "i", "e", "0xs")).unwrap()).unwrap(), r#"{"domain":"api.venice.ai","address":"0xA","statement":"Sign in to Venice AI","uri":"https://u","version":"1","nonce":"n","issuedAt":"i","expirationTime":"e","chainId":"eip155:8453","type":"eip191","signature":"0xs"}"#);
        assert_eq!(read_venice_top_up_answer(200, br#"{"data":{"amountCredited":5,"newBalance":12.5}}"#).unwrap(), VeniceTopUp { credited: 5.0, balance: 12.5 });
        assert_eq!(read_venice_top_up_answer(402, b"{}").unwrap_err().kind, VeniceStopKind::PaymentRefused);
        assert_eq!(VeniceStop::answered(402, br#"{"authOptions":[]}"#, true).kind, VeniceStopKind::SignIn);
        assert_eq!(VeniceStop::answered(403, b"<!DOCTYPE html>Just a moment", true).kind, VeniceStopKind::TorExitBlocked);
        assert_eq!(VeniceStop::answered(429, br#"{"code":"MODEL_OVERLOADED"}"#, true).kind, VeniceStopKind::Busy); }
    #[tokio::test]
    async fn venice_sign_in_top_up_and_streaming_stops() { let requests = Arc::new(StdMutex::new(Vec::<Value>::new())); let seen = Arc::clone(&requests);
        let addr = spawn_mock_sender_server(move |req, stream| { seen.lock().unwrap().push(req.clone()); match req["op"].as_str().unwrap() { "venice" => {
                    let (st, body) = if req["headers"].get("payment-signature").is_some() { (200, json!({"data": {"amountCredited": 5, "newBalance": 9.5}})) } else {
                        (402, json!({"x402Version": 2, "accepts": [usdc_entry("5000000", 300)]})) };
                    write_wire_frame(stream, SENDER_FRAME_HEAD, json!({"status": st, "headers": {}}).to_string().as_bytes()).unwrap();
                    write_wire_frame(stream, SENDER_FRAME_PIECE, body.to_string().as_bytes()).unwrap(); json!({"ok": {}}) }
                "venice_sign" | "venice_typed" => json!({"ok": {"signature": "0xsig"}}), _ => json!({"stop": {"code": "failed", "detail": "unexpected"}}), } });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap(); let h1 = client.venice_sign_in(KEY, WALLET, "https://api.venice.ai/api/v1/chat/completions").await.unwrap();
        let h2 = client.venice_sign_in(KEY, WALLET, "https://api.venice.ai/api/v1/chat/completions").await.unwrap(); assert_ne!(h1, h2); let id = "a".repeat(64);
        assert_eq!(client.add_venice_credit(KEY, WALLET, 4_999_999, &id).await.unwrap_err().kind, VeniceStopKind::BelowLeast);
        assert_eq!(client.add_venice_credit(KEY, WALLET, 5_000_000, &id).await.unwrap(), VeniceTopUp { credited: 5.0, balance: 9.5 });
        let carry = |frames: Vec<(u8, Vec<u8>)>| async move { let mut input = Vec::new(); for (k, p) in frames { write_wire_frame(&mut input, k, &p).unwrap(); }
            let c = SenderSidecarClient::with_opener(Arc::new(move || Ok(PayConnection { stream: Box::new(Scripted { input: io::Cursor::new(input.clone()), written: Vec::new() }),
                hang_up: Box::new(|| {}), }))); c.venice_whole(&"a".repeat(64), "GET", &format!("{VENICE_API}models"), BTreeMap::new(), None).await };
        let turn = (SENDER_FRAME_TURN, Vec::new()); let tor_stop = (SENDER_FRAME_ANSWER, br#"{"stop":{"code":"tor_down","detail":"d"}}"#.to_vec());
        assert!(!carry(vec![turn.clone(), tor_stop]).await.unwrap_err().sent); assert!(carry(vec![turn]).await.unwrap_err().sent); }
    #[test]
    fn surplus_permit2_status_reads_eth_balance_wei_and_saturates_infinite_allowance() {
        let s = parse_surplus_permit2_status_json(WALLET, &json!({"usdcBalance": "12500000", "ethBalanceWei": "50000000000000", "permit2Allowance": u128::MAX.to_string(), "hasMinimumGas": true}));
        assert_eq!((s.usdc_balance_micro_usd, s.allowance_micro_usd, s.has_gas_for_approval, s.upto_ready), (12_500_000, u64::MAX, true, true));
        let inf = parse_surplus_permit2_status_json(WALLET, &json!({"usdcBalance": "0", "ethBalanceWei": "0", "permit2Allowance": "115792089237316195423570985008687907853269984665640564039457584007913129639935"}));
        assert_eq!((inf.allowance_micro_usd, inf.upto_ready, inf.has_gas_for_approval), (u64::MAX, true, false)); }
    #[tokio::test]
    async fn tempo_t14_retired_root_snapshot_and_stop_mapping() { let comm = "0xc3bd9b0d4519c7c08e49f21cff9d4f3ea08622ed7fc1d88571bc47592bc53ff8";
        let addr = spawn_mock_sender_server(move |req, _| match req["op"].as_str().unwrap() { "wallet" => json!({"ok": {
                "balance": "2500000", "least": "1000000", "setup": true, "models": [], "deposit": Value::Null,
                "accountConfig": {"commitment": comm, "rootKeyRetired": true, "version": 2, "threshold": 2, "owners": []} }}),
            _ => json!({"stop": {"code": "root_key_retired", "detail": "RootKeyRetired"}}), }); let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let snap = client.read_tempo_balance(WALLET, None).await.unwrap(); assert!(snap.root_key_retired); assert_eq!(snap.config_commitment.as_deref(), Some(comm));
        let err = map_sender_stop("root_key_retired", "RootKeyRetired"); assert_eq!((err.status, err.code), (StatusCode::CONFLICT, "root_key_retired")); } }
