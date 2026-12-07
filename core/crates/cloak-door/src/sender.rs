use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
#[cfg(unix)]
use cloak_core::{configure_child_death_signal, make_owner_only_dir};
use cloak_core::{
    BAD_QUOTE_WORDS, BridgeAsset, BridgeExecutionKind, CrossRailBridgePolicy, ProcessJobObject,
    RelayBasePermitPayload, RelayBridgeQuote, RelayDepositReceipt, RelayIntentStatus,
    RelayPermitReceipt, SecurityProfile, SpendPolicy, is_valid_evm_address,
    is_valid_relay_request_id,
};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::DoorFailure;
use crate::zkapi::{PayConnection, PayLine};

/// Exact binary frame tags matching `guest/sender/src/lib.rs` and `CloakHost/Sender.swift`.
pub const SENDER_FRAME_TURN: u8 = b'Y';
pub const SENDER_FRAME_REQUEST: u8 = b'R';
pub const SENDER_FRAME_KEEP: u8 = b'S';
pub const SENDER_FRAME_KEPT: u8 = b'K';
pub const SENDER_FRAME_HEAD: u8 = b'L';
pub const SENDER_FRAME_PIECE: u8 = b'P';
pub const SENDER_FRAME_ANSWER: u8 = b'A';
/// Maximum frame payload size (`16 MiB`) enforced by both ends.
pub const SENDER_MAX_FRAME_BYTES: usize = 16 << 20;

/// How long a connection to `cloak-sender` waits on each read and write.
pub const SENDER_IO_TIMEOUT: Duration = Duration::from_secs(180);
/// Said when the payment helper cannot start.
const HELPER_START_WORDS: &str =
    "Cloak's payment helper did not start. Restart Cloak, then try again.";
/// Said when the payment helper takes no request, so nothing was sent.
const HELPER_UNREACHABLE_WORDS: &str =
    "Cloak's payment helper isn't answering, so nothing was sent. Restart Cloak, then try again.";
/// Said when the payment helper stops once it has the request, which may
/// already have moved money.
const HELPER_STOPPED_WORDS: &str =
    "Cloak's payment helper stopped before it answered. Check your balances before trying again.";

/// Reads a single `[kind: u8][len: u32 BE][payload]` frame, rejecting lengths `> 16 MiB`.
pub fn read_wire_frame<R: Read>(reader: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match reader.read_exact(&mut head) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        res => res?,
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > SENDER_MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "sender frame exceeds 16 MiB limit",
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(Some((head[0], payload)))
}

/// Writes a single `[kind: u8][len: u32 BE][payload]` frame, rejecting lengths `> 16 MiB`.
pub fn write_wire_frame<W: Write>(writer: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|&l| (l as usize) <= SENDER_MAX_FRAME_BYTES)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "outgoing sender frame exceeds 16 MiB limit",
            )
        })?;
    let mut buf = Vec::with_capacity(5 + payload.len());
    buf.push(kind);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(payload);
    writer.write_all(&buf)?;
    writer.flush()
}

/// Executes one complete `Y` → `R` → (`S` → `K`)* → `A` exchange over any `Read + Write` stream.
pub fn exchange_sender_frames<S, F>(
    stream: &mut S,
    request_payload: &[u8],
    mut on_keep: F,
) -> Result<Vec<u8>, DoorFailure>
where
    S: Read + Write,
    F: FnMut(&[u8]) -> Result<(), String>,
{
    // Nothing is written before cloak-sender gives the turn, so a failure here sent nothing.
    match read_wire_frame(stream) {
        Ok(Some((SENDER_FRAME_TURN, _))) => {}
        Ok(Some((other, _))) => {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "sender_no_turn",
                HELPER_UNREACHABLE_WORDS,
            )
            .with_detail(format!("expected turn frame 'Y', received 0x{other:02x}")));
        }
        Ok(None) | Err(_) => {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "sender_no_turn",
                HELPER_UNREACHABLE_WORDS,
            )
            .with_detail("cloak-sender closed before granting a turn"));
        }
    }

    let stopped = |code: &'static str, detail: String| {
        DoorFailure::new(StatusCode::BAD_GATEWAY, code, HELPER_STOPPED_WORDS).with_detail(detail)
    };
    write_wire_frame(stream, SENDER_FRAME_REQUEST, request_payload).map_err(|e| {
        stopped(
            "sender_io_error",
            format!("writing the request to cloak-sender: {e}"),
        )
    })?;

    loop {
        let Some((kind, payload)) = read_wire_frame(stream).map_err(|e| {
            stopped(
                "sender_io_error",
                format!("reading a frame from cloak-sender: {e}"),
            )
        })?
        else {
            return Err(stopped(
                "sender_closed",
                "cloak-sender closed before answering".to_string(),
            ));
        };

        match kind {
            SENDER_FRAME_KEEP => {
                on_keep(&payload).map_err(|detail| {
                    DoorFailure::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "deposit_persist_failed",
                        "Cloak couldn't save the deposit on this PC, so it stopped before going on. Restart Cloak, then try again.",
                    )
                    .with_detail(format!("saving the deposit state: {detail}"))
                })?;
                write_wire_frame(stream, SENDER_FRAME_KEPT, &[]).map_err(|e| {
                    stopped(
                        "sender_io_error",
                        format!("acknowledging the saved deposit state: {e}"),
                    )
                })?;
            }
            SENDER_FRAME_ANSWER => return Ok(payload),
            other => {
                return Err(stopped(
                    "sender_protocol_error",
                    format!("cloak-sender sent unexpected frame 0x{other:02x}"),
                ));
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TempoWalletSnapshot {
    pub balance_micro_usd: u64,
    pub least_deposit_micro_usd: u64,
    pub setup_ok: bool,
    pub provider_unreachable: bool,
    pub deposit_total_micro_usd: u64,
    pub deposit_spent_micro_usd: u64,
    pub deposit_remaining_micro_usd: u64,
    pub deposit_gone: bool,
}

/// Read-only on-chain Base Mainnet `VVV`, `sVVV`, and liquid `DIEM` balances
/// (raw 18-decimal wei strings, strictly separate from Venice API daily DIEM credits).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceOnChainTokens {
    pub vvv_wei: String,
    pub svvv_wei: String,
    pub diem_wei: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArcBalanceSnapshot {
    pub chain_id: u64,
    pub block_number: u64,
    pub native_wei: String,
    pub erc20_micro_usd: u64,
    pub base_usdc_micro_usd: Option<u64>,
    pub gateway_arc_micro_usd: u64,
    pub gateway_base_micro_usd: u64,
    pub gateway_eth_micro_usd: u64,
    pub cctp_arc_to_base_fast_fee_bps: Option<u64>,
}

/// A sent Arc USDC transfer, as the sender reports it (`ArcTransferReceipt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArcTransferReceipt {
    pub tx_hash: String,
    pub block_number: Option<u64>,
    pub from: String,
    pub to: String,
    pub amount: String,
}

/// USDC deposited into Circle Gateway on Arc (`CircleGatewayDepositReceipt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayDepositReceipt {
    pub deposit_tx_hash: String,
    pub source_domain: u32,
    pub amount: String,
}

/// Circle Gateway's fee quote for a bridge (`CircleGatewayEstimate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayEstimate {
    #[serde(rename = "baseFeeUSDC")]
    pub base_fee_usdc: String,
    #[serde(rename = "forwardingFeeUSDC")]
    pub forwarding_fee_usdc: Option<String>,
    #[serde(rename = "totalFeeUSDC")]
    pub total_fee_usdc: String,
    #[serde(deserialize_with = "units_from_text")]
    pub total_fee_micros: u64,
    pub max_block_height: String,
}

/// A signed Circle Gateway bridge; with the forwarder, Circle mints on Base
/// and may leave out the attestation (`CircleGatewayTransferReceipt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayTransferReceipt {
    pub transfer_id: Option<String>,
    pub attestation: Option<String>,
    pub operator_signature: Option<String>,
    #[serde(rename = "totalFeeUSDC")]
    pub total_fee_usdc: Option<String>,
    pub mint_tx_hash: Option<String>,
    pub source_domain: u32,
    pub destination_domain: u32,
    pub amount: String,
}

/// Where a Circle Gateway bridge has got to (`CircleGatewayTransferStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayStatus {
    pub transfer_id: String,
    pub status: String,
    pub mint_tx_hash: Option<String>,
    pub has_attestation: bool,
}

/// A CCTP V2 burn sent on Arc for a mint on Base (`CircleCCTPBurnReceipt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleCctpBurnReceipt {
    pub burn_tx_hash: String,
    pub source_domain: u32,
    pub destination_domain: u32,
    pub recipient: String,
    pub amount: String,
    /// `false` if broadcast succeeded and `burn_tx_hash` was captured, but receipt lookup
    /// timed out over RPC (safe to journal and poll IRIS v2 directly).
    #[serde(default)]
    pub confirmed: Option<bool>,
}

/// Circle's attestation of a CCTP V2 burn, as IRIS v2 reports it (`CircleCCTPAttestation`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleCctpAttestation {
    pub status: String,
    pub message: Option<String>,
    pub attestation: Option<String>,
    /// `true` when `MessageTransmitterV2.usedNonces(nonce)` on Base is already non-zero.
    #[serde(default)]
    pub already_minted: Option<bool>,
}

impl CircleCctpAttestation {
    /// True when the destination chain's `MessageTransmitterV2` already recorded this nonce.
    pub fn is_already_minted(&self) -> bool {
        self.already_minted == Some(true)
    }

    /// Circle has finished the burn and given the message and its signature,
    /// which the mint on Base needs (`CircleCCTPAttestation.isReady`).
    pub fn is_ready(&self) -> bool {
        let signed = |value: &Option<String>| {
            value
                .as_deref()
                .is_some_and(|v| v.starts_with("0x") && v.len() > 2)
        };
        !self.is_already_minted()
            && self.status.eq_ignore_ascii_case("complete")
            && signed(&self.message)
            && signed(&self.attestation)
    }
}

/// A CCTP V2 mint sent on Base (`CircleCCTPMintReceipt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleCctpMintReceipt {
    pub mint_tx_hash: String,
    pub destination_domain: u32,
    /// `true` when the nonce was already minted on Base before submission.
    #[serde(default)]
    pub already_minted: Option<bool>,
}

/// On-chain settlement check for a signed Surplus x402 authorization nonce
/// (`op: "surplus_payment_nonce_status"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusPaymentNonceStatus {
    pub settled: bool,
    pub scheme: String,
}

/// One press of Boundless's Withdraw: `requested` asks the network to close
/// the deposit, `withdrawn` takes it back after the grace period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundlessWithdrawReceipt {
    pub step: String,
    pub transaction: String,
}

/// A whole number the sender writes as text (its `Amount`).
fn units_from_text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    String::deserialize(deserializer)?
        .parse()
        .map_err(serde::de::Error::custom)
}

/// Circle's domain for Arc, where every Gateway action starts.
const ARC_DOMAIN: u32 = 26;
/// Circle's domain for Base, where a Gateway bridge lands.
const BASE_DOMAIN: u32 = 6;
/// The fee cap a Gateway quote is asked with (`ArcClient.gatewayEstimate`).
const GATEWAY_QUOTE_MAX_FEE: u64 = 1_000_000;
/// The least fee cap a Gateway bridge signs (`recommendedMaxFee`).
pub const GATEWAY_LEAST_MAX_FEE: u64 = 250_000;
/// The most a Gateway bridge may pay in fees, so a bad quote cannot drain
/// the balance (`hardMaxFeeCeilingMicros`).
pub const GATEWAY_MOST_MAX_FEE: u64 = 50_000_000;

/// The fee cap to sign for a quote: half again its total, between the
/// least and the most (`CircleGatewayEstimate.recommendedMaxFee`).
pub fn recommended_gateway_max_fee(total_fee_micros: u64) -> u64 {
    total_fee_micros
        .checked_mul(3)
        .map_or(GATEWAY_MOST_MAX_FEE, |tripled| tripled / 2)
        .clamp(GATEWAY_LEAST_MAX_FEE, GATEWAY_MOST_MAX_FEE)
}

/// A Circle Gateway transfer id as Circle writes it: letters, digits, `-`
/// and `_`, at most 128 (`ArcClient.gatewayStatus`).
fn is_gateway_transfer_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Circle's fast finality for a CCTP V2 burn (`CircleContracts.fastTransferFinalityThreshold`).
const CCTP_FAST_FINALITY: u32 = 1000;

/// Computes a safe dynamic CCTP V2 `maxFee` from the live IRIS fast-transfer fee
/// quote (`fast_fee_bps`), guaranteed strictly `< amount_micros` so micro-burns
/// (`<= $0.10`) never fail validation and large fast burns (`> $1,000`) are never
/// under-quoted by a hardcoded `$0.10` cap (`ArcClient.recommendedCCTPMaxFee`).
pub fn recommended_cctp_max_fee(
    amount_micros: u64,
    fast_fee_bps: Option<u64>,
    fast_transfer: bool,
) -> u64 {
    if !fast_transfer || amount_micros <= 1 {
        return 0;
    }
    let effective_bps = fast_fee_bps.unwrap_or(2).max(2);
    let quoted_fee = u128::from(amount_micros)
        .saturating_mul(u128::from(effective_bps))
        .saturating_add(9_999)
        / 10_000;
    let buffered = quoted_fee.saturating_mul(2);
    let candidate = buffered.max(10_000);
    let cap = u128::from(amount_micros - 1);
    u64::try_from(candidate.min(cap)).unwrap_or(amount_micros - 1)
}

/// A transaction hash once trimmed: `0x` and sixty-four hex digits (`ArcClient.isValidTxHash`).
pub fn is_tx_hash(hash: &str) -> bool {
    hash.trim()
        .strip_prefix("0x")
        .is_some_and(|body| body.len() == 64 && body.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Venice's API, which every Venice request goes to (`Venice.base`).
pub(crate) const VENICE_API: &str = "https://api.venice.ai/api/v1/";
/// Base's USDC: the one asset a top-up is paid in (`VeniceWallet.usdc`).
const BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
/// The most of a Venice answer read whole (`Venice.whole`).
pub(crate) const VENICE_WHOLE_LIMIT: usize = 1 << 20;

/// What the wallet has to spend at Venice (`VeniceAccount` for a wallet).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceWalletBalance {
    pub balance_usd: f64,
    pub can_consume: bool,
}

/// Venice's terms for a top-up: the Base USDC entry of its `402` answer
/// to `POST /x402/top-up` (`VeniceTopUpTerms`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VeniceTopUpTerms {
    /// Where the USDC goes, as Venice gave it.
    pub pay_to: String,
    /// The least a top-up takes, in USDC's millionths.
    pub least: u64,
    /// How long a signed payment stays good, in seconds.
    pub timeout: i64,
    name: String,
    version: String,
}

/// A top-up Venice took (`VeniceTopUp`): dollars credited, and the credit now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceTopUp {
    pub credited: f64,
    pub balance: f64,
}

/// Why a wallet request to Venice stopped (`VeniceStop.Kind`, the kinds a
/// wallet's chat, balance, terms and top-up can end in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VeniceStopKind {
    SignIn,
    Signing,
    NoBalance,
    SpendLimit,
    NotUsdc,
    BelowLeast,
    PaymentRefused,
    RateLimit,
    Gone,
    Refused,
    TorExitBlocked,
    TooLong,
    Busy,
    OtherModel,
    Unreachable,
    Failed,
}

impl VeniceStopKind {
    /// One or two words for the screen (`VeniceStop.Kind.title`), naming Tor
    /// only when the request went over it (`RemoteStop.title(viaTor:)`).
    pub fn title(self, via_tor: bool) -> &'static str {
        match self {
            Self::SignIn => "Sign-in refused",
            Self::Signing => "Not signed",
            Self::NoBalance => "No funds",
            Self::SpendLimit => "Spend limit",
            Self::NotUsdc => "Wrong asset",
            Self::BelowLeast => "Amount too small",
            Self::PaymentRefused => "Not paid",
            Self::RateLimit => "Try later",
            Self::Gone => "Model gone",
            Self::Refused => "Refused",
            Self::TorExitBlocked if via_tor => "Tor exit blocked",
            Self::TorExitBlocked => "Blocked",
            Self::TooLong => "Too long",
            Self::Busy => "Busy",
            Self::OtherModel => "Other model",
            Self::Unreachable if via_tor => "Tor connection failed",
            Self::Unreachable => "Connection failed",
            Self::Failed if via_tor => "No answer over Tor",
            Self::Failed => "No answer",
        }
    }

    /// What happened and what to do (`VeniceStop.Kind.words`), naming Tor
    /// only when the request went over it (`RemoteStop.words(viaTor:)`).
    pub fn words(self, via_tor: bool) -> &'static str {
        match self {
            Self::SignIn => "Venice turned down the wallet's sign-in. Send again.",
            Self::Signing => "Cloak could not sign for the wallet. Send again.",
            Self::NoBalance => "Your Venice balance is too low. Add funds, then send again.",
            Self::SpendLimit => "Your key reached the spending limit set on it at Venice.",
            Self::NotUsdc => {
                "Venice no longer accepts USDC on Base for top-ups. Don't send funds."
            }
            Self::BelowLeast => "Enter at least Venice's minimum top-up amount.",
            Self::PaymentRefused => {
                "Venice did not take the payment. Check the wallet's USDC on Base, then try again."
            }
            Self::RateLimit => "Venice is limiting requests. Wait a minute, then send again.",
            Self::Gone => "Venice no longer offers this chat's model. Start a new chat.",
            Self::Refused => {
                "Venice refused this request. Check your key or model access in Funds."
            }
            Self::TorExitBlocked if via_tor => {
                "Venice's firewall blocked this Tor exit node. Send again to switch to a fresh Tor circuit."
            }
            Self::TorExitBlocked => {
                "Venice's firewall rejected the request. Send again in a moment."
            }
            Self::TooLong => "This chat is too long for its model. Start a new chat.",
            Self::Busy => "This model is busy or offline at Venice. Send again in a minute.",
            Self::OtherModel => {
                "Venice answered from a different model, so the answer is not shown."
            }
            Self::Unreachable if via_tor => {
                "Tor couldn't reach Venice (slow or dropped Tor circuit). Send again for a fresh circuit."
            }
            Self::Unreachable => {
                "Cloak couldn't reach Venice. Check your internet connection, then send again."
            }
            Self::Failed if via_tor => {
                "No complete answer came back over Tor. Send again for a fresh Tor circuit."
            }
            Self::Failed => "No complete answer came back. Send again.",
        }
    }
}

/// A wallet request to Venice that stopped (`VeniceStop`): why, whether the
/// request may have reached Venice, and Cloak's own words for the log
/// (never a key, a signature or Venice's words).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VeniceStop {
    pub kind: VeniceStopKind,
    pub sent: bool,
    pub detail: String,
}

impl VeniceStop {
    pub(crate) fn new(kind: VeniceStopKind, sent: bool, detail: impl Into<String>) -> Self {
        Self {
            kind,
            sent,
            detail: detail.into(),
        }
    }

    /// The stop for a status other than the one asked for, from the status,
    /// Venice's documented `code` and whether the body is its challenge for
    /// credentials (`VeniceStop.answered`). `wallet` is false for a top-up's
    /// terms and payment, which carry no sign-in.
    pub(crate) fn answered(status: u16, body: &[u8], wallet: bool) -> Self {
        let (code, challenge) = venice_failure(body);
        let refused_auth = if wallet {
            VeniceStopKind::SignIn
        } else {
            VeniceStopKind::Failed
        };
        let waf_block = (520..=526).contains(&status)
            || (status == 403 && code.is_none() && !challenge && {
                let prefix = String::from_utf8_lossy(&body[..body.len().min(512)])
                    .trim()
                    .to_lowercase();
                prefix.starts_with("<!doctype")
                    || prefix.starts_with("<html")
                    || prefix.contains("cloudflare")
                    || prefix.contains("just a moment")
            });
        let kind = if waf_block {
            VeniceStopKind::TorExitBlocked
        } else {
            match (status, code.as_deref()) {
                (401, Some("PRO_ONLY_MODEL")) => VeniceStopKind::Refused,
                (401, _) => refused_auth,
                (402, _) if challenge => refused_auth,
                (402, Some("API_KEY_USD_SPEND_LIMIT_EXCEEDED" | "API_KEY_DIEM_SPEND_LIMIT_EXCEEDED")) => {
                    VeniceStopKind::SpendLimit
                }
                (402, _) => VeniceStopKind::NoBalance,
                (403, _) => VeniceStopKind::Refused,
                (404, _) | (400, Some("INVALID_MODEL")) => VeniceStopKind::Gone,
                (413, _) | (400, Some("TOO_MANY_TOKENS" | "context_length_exceeded")) => {
                    VeniceStopKind::TooLong
                }
                (429, Some("MODEL_OVERLOADED")) => VeniceStopKind::Busy,
                (429, _) => VeniceStopKind::RateLimit,
                (503, _) => VeniceStopKind::Busy,
                _ => VeniceStopKind::Failed,
            }
        };
        let mut detail = format!("status {status}");
        if let Some(code) = code {
            detail.push_str(&format!(" {code}"));
        }
        if challenge {
            detail.push_str(" asking for credentials");
        }
        Self::new(kind, true, detail)
    }
}

/// The codes Venice documents that change which stop a status gives
/// (`VeniceCode`).
const VENICE_CODES: [&str; 9] = [
    "PRO_ONLY_MODEL",
    "API_KEY_USD_SPEND_LIMIT_EXCEEDED",
    "API_KEY_DIEM_SPEND_LIMIT_EXCEEDED",
    "INVALID_MODEL",
    "TOO_MANY_TOKENS",
    "context_length_exceeded",
    "MODEL_OVERLOADED",
    "MODEL_AT_CAPACITY",
    "MODEL_OFFLINE",
];

/// What in an error body changes which stop a status gives (`VeniceFailure`):
/// the documented `code`, at the top or in its `error` object, and whether
/// the body names the ways to authenticate (`authOptions`).
fn venice_failure(body: &[u8]) -> (Option<String>, bool) {
    let Ok(Value::Object(top)) = serde_json::from_slice::<Value>(body) else {
        return (None, false);
    };
    let code = top
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| top.get("error")?.get("code")?.as_str())
        .filter(|code| VENICE_CODES.contains(code))
        .map(str::to_string);
    (code, top.contains_key("authOptions"))
}

/// What comes back of a Venice request through `cloak-sender`, in order:
/// the status, the body's pieces as they arrive, then the end.
enum VeniceArrival {
    Head(u16, BTreeMap<String, String>),
    Piece(Vec<u8>),
    End,
}

/// Carries one Venice request through `cloak-sender` (`Y` → `R` → `L` → `P`* → `A`),
/// handing on each arrival as it comes (`Remote.veniceTransport`). Ends early,
/// with nothing more read, once `hand_on` says nobody is listening. A stop is
/// `sent: false` only when the request cannot have left: no turn, the request
/// not written, or the sender's own stop with Tor down before any answer began.
fn exchange_venice<S>(
    stream: &mut S,
    request: &[u8],
    mut hand_on: impl FnMut(VeniceArrival) -> bool,
) -> Result<(), VeniceStop>
where
    S: Read + Write,
{
    let unsent = |detail: &str| VeniceStop::new(VeniceStopKind::Unreachable, false, detail);
    let lost = |detail: &str| VeniceStop::new(VeniceStopKind::Unreachable, true, detail);
    match read_wire_frame(stream) {
        Ok(Some((SENDER_FRAME_TURN, _))) => {}
        _ => return Err(unsent("the sender gave no turn")),
    }
    write_wire_frame(stream, SENDER_FRAME_REQUEST, request)
        .map_err(|_| unsent("the sender closed before the request"))?;

    let mut headed = false;
    loop {
        let Ok(Some((kind, payload))) = read_wire_frame(stream) else {
            return Err(lost("the stream ended without an answer"));
        };
        let arrival = match (kind, headed) {
            (SENDER_FRAME_HEAD, false) => {
                let head_val = serde_json::from_slice::<Value>(&payload)
                    .map_err(|_| lost("the head did not read"))?;
                let status = head_val
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|status| u16::try_from(status).ok())
                    .ok_or_else(|| lost("the head did not read"))?;
                let mut resp_headers = BTreeMap::new();
                if let Some(obj) = head_val.get("headers").and_then(Value::as_object) {
                    for (k, v) in obj {
                        if let Some(s) = v.as_str() {
                            resp_headers.insert(k.to_ascii_lowercase(), s.to_string());
                        }
                    }
                }
                headed = true;
                VeniceArrival::Head(status, resp_headers)
            }
            (SENDER_FRAME_PIECE, true) => VeniceArrival::Piece(payload),
            (SENDER_FRAME_ANSWER, false) => {
                let tor_down = serde_json::from_slice::<Value>(&payload)
                    .ok()
                    .and_then(|v| v.get("stop")?.get("code")?.as_str().map(str::to_string))
                    .is_some_and(|code| code == "tor_down");
                return Err(VeniceStop::new(
                    VeniceStopKind::Unreachable,
                    !tor_down,
                    "the request ended before Venice answered",
                ));
            }
            (SENDER_FRAME_ANSWER, true) => {
                let ended_ok = serde_json::from_slice::<Value>(&payload)
                    .ok()
                    .is_some_and(|v| v.get("ok").is_some());
                if !ended_ok {
                    return Err(lost("the answer broke off"));
                }
                hand_on(VeniceArrival::End);
                return Ok(());
            }
            _ => return Err(lost("the sender sent an unexpected frame")),
        };
        if !hand_on(arrival) {
            return Ok(());
        }
    }
}

/// Stops a Venice request's line when dropped: a request not yet sent is
/// never sent, and an open connection is hung up (`PayConnection.hang_up`).
struct VeniceLine(Arc<Mutex<PayLine>>);

impl Drop for VeniceLine {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).stop();
    }
}

/// A Venice answer coming through `cloak-sender`: its status, then its body
/// as it arrives. Dropping it hangs up the connection, so the sender stops
/// carrying the answer, as a chat's Stop does on the Mac.
pub(crate) struct VeniceAnswer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    arrivals: tokio::sync::mpsc::Receiver<Result<VeniceArrival, VeniceStop>>,
    _line: VeniceLine,
}

impl VeniceAnswer {
    /// The next piece of the body; `None` once it has ended whole.
    pub(crate) async fn piece(&mut self) -> Result<Option<Vec<u8>>, VeniceStop> {
        match self.arrivals.recv().await {
            Some(Ok(VeniceArrival::Piece(bytes))) => Ok(Some(bytes)),
            Some(Ok(VeniceArrival::End)) => Ok(None),
            Some(Err(stop)) => Err(stop),
            Some(Ok(VeniceArrival::Head(_, _))) | None => Err(VeniceStop::new(
                VeniceStopKind::Unreachable,
                true,
                "the answer broke off",
            )),
        }
    }

    /// The whole body, up to a megabyte (`Venice.whole`).
    pub(crate) async fn whole(mut self) -> Result<Vec<u8>, VeniceStop> {
        let mut body = Vec::new();
        while let Some(bytes) = self.piece().await? {
            body.extend_from_slice(&bytes);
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
}

impl crate::chat_stream::Pieces for VeniceAnswer {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, crate::chat_stream::ChatStreamError> {
        self.piece()
            .await
            .map_err(|_| crate::chat_stream::ChatStreamError::Unfinished)
    }
}

/// The EIP-4361 message a sign-in signs, as Venice rebuilds it from the
/// header's fields (`VeniceWallet.message`).
fn venice_sign_in_message(address: &str, uri: &str, nonce: &str, issued: &str, expires: &str) -> String {
    format!(
        "api.venice.ai wants you to sign in with your Ethereum account:\n{address}\n\nSign in to Venice AI\n\nURI: {uri}\nVersion: 1\nChain ID: 8453\nNonce: {nonce}\nIssued At: {issued}\nExpiration Time: {expires}"
    )
}

/// The `SIGN-IN-WITH-X` header: the message's fields and the signature as
/// one JSON object, in this order, in base64 (`VeniceWallet.header`).
fn venice_sign_in_header(
    address: &str,
    uri: &str,
    nonce: &str,
    issued: &str,
    expires: &str,
    signature: &str,
) -> String {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Fields<'a> {
        domain: &'a str,
        address: &'a str,
        statement: &'a str,
        uri: &'a str,
        version: &'a str,
        nonce: &'a str,
        issued_at: &'a str,
        expiration_time: &'a str,
        chain_id: &'a str,
        #[serde(rename = "type")]
        kind: &'a str,
        signature: &'a str,
    }
    let fields = Fields {
        domain: "api.venice.ai",
        address,
        statement: "Sign in to Venice AI",
        uri,
        version: "1",
        nonce,
        issued_at: issued,
        expiration_time: expires,
        chain_id: "eip155:8453",
        kind: "eip191",
        signature,
    };
    BASE64.encode(serde_json::to_vec(&fields).expect("strings always encode"))
}

/// Reads Venice's terms from its `402` body: the first entry for USDC on
/// Base, checked (`Venice.topUpTerms`).
fn read_venice_top_up_terms(body: &[u8]) -> Result<VeniceTopUpTerms, VeniceStop> {
    let unread = || VeniceStop::new(VeniceStopKind::Failed, true, "Venice's terms did not read");
    let challenge: Value = serde_json::from_slice(body).map_err(|_| unread())?;
    let accepts = challenge
        .as_object()
        .and_then(|top| top.get("accepts"))
        .and_then(Value::as_array)
        .and_then(|entries| entries.iter().map(Value::as_object).collect::<Option<Vec<_>>>())
        .ok_or_else(unread)?;
    let not_usdc = || {
        VeniceStop::new(
            VeniceStopKind::NotUsdc,
            true,
            "Venice's terms name no valid Base USDC top-up",
        )
    };
    let base = accepts
        .into_iter()
        .find(|entry| {
            entry.get("scheme").and_then(Value::as_str) == Some("exact")
                && entry.get("network").and_then(Value::as_str) == Some("eip155:8453")
                && entry
                    .get("asset")
                    .and_then(Value::as_str)
                    .is_some_and(|asset| asset.to_lowercase() == BASE_USDC.to_lowercase())
        })
        .ok_or_else(not_usdc)?;
    let least = base
        .get("amount")
        .and_then(Value::as_str)
        .and_then(|amount| amount.parse::<u64>().ok());
    let pay_to = base.get("payTo").and_then(Value::as_str);
    let timeout = base.get("maxTimeoutSeconds").and_then(Value::as_i64);
    let extra = base.get("extra");
    let name = extra.and_then(|e| e.get("name")).and_then(Value::as_str);
    let version = extra.and_then(|e| e.get("version")).and_then(Value::as_str);
    match (least, pay_to, timeout, name, version) {
        (Some(least), Some(pay_to), Some(timeout), Some("USD Coin"), Some("2"))
            if is_nonzero_evm_address(pay_to) && (30..=86_400).contains(&timeout) =>
        {
            Ok(VeniceTopUpTerms {
                pay_to: pay_to.to_string(),
                least,
                timeout,
                name: "USD Coin".to_string(),
                version: "2".to_string(),
            })
        }
        _ => Err(not_usdc()),
    }
}

/// One USDC transfer a top-up signs for (EIP-3009's TransferWithAuthorization,
/// `VeniceTransfer`), its fields in Venice's order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct VeniceTransfer {
    from: String,
    to: String,
    value: String,
    valid_after: String,
    valid_before: String,
    nonce: String,
}

impl VeniceTransfer {
    /// Exactly `amount` from `from` to Venice, good from ten minutes before
    /// `now` until the terms' timeout after it (`Venice.topUp`).
    fn new(from: &str, terms: &VeniceTopUpTerms, amount: u64, now: i64, nonce: [u8; 32]) -> Self {
        Self {
            from: from.to_string(),
            to: terms.pay_to.clone(),
            value: amount.to_string(),
            valid_after: (now - 600).to_string(),
            valid_before: (now + terms.timeout).to_string(),
            nonce: format!("0x{}", hex::encode(nonce)),
        }
    }

    /// The typed data the transfer signs, as eth_signTypedData_v4 takes it
    /// (`VeniceWallet.authorization`).
    fn typed_data(&self, terms: &VeniceTopUpTerms) -> String {
        #[derive(Serialize)]
        struct Field {
            name: &'static str,
            #[serde(rename = "type")]
            kind: &'static str,
        }
        #[derive(Serialize)]
        struct Types {
            #[serde(rename = "EIP712Domain")]
            domain: [Field; 4],
            #[serde(rename = "TransferWithAuthorization")]
            transfer: [Field; 6],
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Domain<'a> {
            name: &'a str,
            version: &'a str,
            chain_id: u64,
            verifying_contract: &'static str,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Typed<'a> {
            types: Types,
            primary_type: &'static str,
            domain: Domain<'a>,
            message: &'a VeniceTransfer,
        }
        let field = |name, kind| Field { name, kind };
        let typed = Typed {
            types: Types {
                domain: [
                    field("name", "string"),
                    field("version", "string"),
                    field("chainId", "uint256"),
                    field("verifyingContract", "address"),
                ],
                transfer: [
                    field("from", "address"),
                    field("to", "address"),
                    field("value", "uint256"),
                    field("validAfter", "uint256"),
                    field("validBefore", "uint256"),
                    field("nonce", "bytes32"),
                ],
            },
            primary_type: "TransferWithAuthorization",
            domain: Domain {
                name: &terms.name,
                version: &terms.version,
                chain_id: 8453,
                verifying_contract: BASE_USDC,
            },
            message: self,
        };
        serde_json::to_string(&typed).expect("strings always encode")
    }

    /// The `PAYMENT-SIGNATURE` header for the signed transfer, in base64
    /// (`VeniceWallet.payment`).
    fn payment_header(&self, signature: &str) -> String {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Payment<'a> {
            x402_version: u8,
            scheme: &'static str,
            network: &'static str,
            payload: Payload<'a>,
        }
        #[derive(Serialize)]
        struct Payload<'a> {
            signature: &'a str,
            authorization: &'a VeniceTransfer,
        }
        let payment = Payment {
            x402_version: 2,
            scheme: "exact",
            network: "base",
            payload: Payload {
                signature,
                authorization: self,
            },
        };
        BASE64.encode(serde_json::to_vec(&payment).expect("strings always encode"))
    }
}

/// Venice's answer to a signed top-up: only `200` took it; `400`, `401` and
/// `402` say it did not; anything else may have (`Venice.topUp`).
fn read_venice_top_up_answer(status: u16, body: &[u8]) -> Result<VeniceTopUp, VeniceStop> {
    if status != 200 {
        let kind = if matches!(status, 400..=402) {
            VeniceStopKind::PaymentRefused
        } else {
            VeniceStopKind::Failed
        };
        return Err(VeniceStop::new(kind, true, format!("status {status} to the top-up")));
    }
    let data = serde_json::from_slice::<Value>(body).ok();
    let data = data.as_ref().and_then(|v| v.get("data"));
    let credited = data.and_then(|d| d.get("amountCredited")).and_then(Value::as_f64);
    let balance = data.and_then(|d| d.get("newBalance")).and_then(Value::as_f64);
    match (credited, balance) {
        (Some(credited), Some(balance)) => Ok(VeniceTopUp { credited, balance }),
        _ => Err(VeniceStop::new(
            VeniceStopKind::Failed,
            true,
            "the top-up's answer did not read",
        )),
    }
}

/// The wallet's credit from `GET /x402/balance/{address}` (`Venice.account`).
fn read_venice_wallet_balance_answer(
    status: u16,
    body: &[u8],
) -> Result<VeniceWalletBalance, VeniceStop> {
    if status != 200 {
        return Err(VeniceStop::answered(status, body, true));
    }
    let data = serde_json::from_slice::<Value>(body).ok();
    let data = data.as_ref().and_then(|v| v.get("data"));
    let balance_usd = data.and_then(|d| d.get("balanceUsd")).and_then(Value::as_f64);
    let can_consume = data.and_then(|d| d.get("canConsume")).and_then(Value::as_bool);
    match (balance_usd, can_consume) {
        (Some(balance_usd), Some(can_consume)) => Ok(VeniceWalletBalance {
            balance_usd,
            can_consume,
        }),
        _ => Err(VeniceStop::new(
            VeniceStopKind::Failed,
            true,
            "the wallet's balance did not read",
        )),
    }
}

/// Opens one connection to `cloak-sender`, for one request: the helper on
/// this device (`spawn`, `connect_tcp`) or the Sealed VM's sender on port
/// 8020 (`HyperVGuestSupervisor::connect_vsock_port`). Each connection reads
/// and writes within `SENDER_IO_TIMEOUT`, and can be hung up from another
/// thread, as a Venice answer is when its chat stops.
pub type SenderStreamOpener = Arc<dyn Fn() -> Result<PayConnection, DoorFailure> + Send + Sync>;

/// Said when a connection to the helper does not open, so nothing was sent.
fn helper_unreachable(detail: String) -> DoorFailure {
    DoorFailure::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "sender_unreachable",
        HELPER_UNREACHABLE_WORDS,
    )
    .with_detail(detail)
}

/// Opens loopback TCP connections to a `cloak-sender` listening on `addr`.
fn tcp_opener(addr: SocketAddr) -> SenderStreamOpener {
    Arc::new(move || {
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
            .map_err(|e| helper_unreachable(format!("connecting to cloak-sender on {addr}: {e}")))?;
        let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
        let peer = stream.try_clone().map_err(|e| {
            helper_unreachable(format!("holding the cloak-sender connection on {addr}: {e}"))
        })?;
        Ok(PayConnection {
            stream: Box::new(stream),
            hang_up: Box::new(move || {
                let _ = peer.shutdown(Shutdown::Both);
            }),
        })
    })
}

struct ManagedSenderProcess {
    child: Child,
    /// Kept open for the lifetime of the child so `cloak-sender` exits automatically
    /// if the parent process crashes or terminates unexpectedly.
    _stdin_keepalive: ChildStdin,
    #[allow(dead_code)]
    job: Option<ProcessJobObject>,
    #[cfg(unix)]
    socket_path: Option<PathBuf>,
}

impl Drop for ManagedSenderProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(unix)]
        if let Some(p) = &self.socket_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Framed binary client for `guest/sender` (`cloak-sender` / `cloak-sender.exe`).
///
/// Speaks the exact `Y`/`R`/`S`/`K`/`L`/`P`/`A` protocol over each connection its opener
/// makes: loopback TCP to the helper on this device (`--tcp 127.0.0.1:0` on Windows), the
/// helper's owner-only Unix domain socket (`--unix <path>` on Unix), or the Sealed VM's
/// sender on port 8020.
pub struct SenderSidecarClient {
    opener: SenderStreamOpener,
    _managed: Mutex<Option<ManagedSenderProcess>>,
}

impl SenderSidecarClient {
    /// Sends each request over a connection `opener` makes, such as the Sealed
    /// VM's port 8020 on Windows.
    pub fn with_opener(opener: SenderStreamOpener) -> Self {
        Self {
            opener,
            _managed: Mutex::new(None),
        }
    }

    /// Connects to an already-running loopback TCP `cloak-sender` listener.
    /// Rejects non-loopback addresses fail-closed.
    pub fn connect_tcp(addr: SocketAddr) -> Result<Self, DoorFailure> {
        if !addr.ip().is_loopback() {
            return Err(
                DoorFailure::invalid(HELPER_START_WORDS).with_detail(format!(
                    "refused a cloak-sender address off this device: {addr}"
                )),
            );
        }
        Ok(Self::with_opener(tcp_opener(addr)))
    }

    /// Spawns a supervised `cloak-sender` child process (`--tcp 127.0.0.1:0` on Windows,
    /// `--unix <socket>` on Unix), which goes direct, and waits for its `ready` line before
    /// returning.
    pub fn spawn(sidecar_path: &Path, data_dir: &Path) -> Result<Self, DoorFailure> {
        #[cfg(windows)]
        {
            let _ = data_dir;
            let mut cmd = Command::new(sidecar_path);
            cmd.args(["--tcp", "127.0.0.1:0"]);
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }

            let mut child = cmd.spawn().map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_spawn_failed",
                    HELPER_START_WORDS,
                )
                .with_detail(format!("starting cloak-sender: {e}"))
            })?;
            let job = ProcessJobObject::attach_pid(child.id()).ok();
            let stdin_keepalive = child.stdin.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    HELPER_START_WORDS,
                )
                .with_detail("no stdin pipe to cloak-sender")
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    HELPER_START_WORDS,
                )
                .with_detail("no stdout pipe from cloak-sender")
            })?;

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let n = reader.read_line(&mut line).map_err(|e| {
                let _ = child.kill();
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    HELPER_START_WORDS,
                )
                .with_detail(format!("waiting for cloak-sender's ready line: {e}"))
            })?;
            let trimmed = line.trim();
            let addr_str = if n > 0 {
                trimmed.strip_prefix("ready ").unwrap_or("")
            } else {
                ""
            };
            let addr: SocketAddr = addr_str.parse().map_err(|_| {
                let _ = child.kill();
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    HELPER_START_WORDS,
                )
                .with_detail("cloak-sender announced no address to connect to")
            })?;
            if !addr.ip().is_loopback() {
                let _ = child.kill();
                return Err(
                    DoorFailure::invalid(HELPER_START_WORDS).with_detail(format!(
                        "cloak-sender announced an address off this device: {addr}"
                    )),
                );
            }

            Ok(Self {
                opener: tcp_opener(addr),
                _managed: Mutex::new(Some(ManagedSenderProcess {
                    child,
                    _stdin_keepalive: stdin_keepalive,
                    job,
                })),
            })
        }

        #[cfg(unix)]
        {
            let run_dir = data_dir.join("run");
            make_owner_only_dir(&run_dir).map_err(|e| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    HELPER_START_WORDS,
                )
                .with_detail(format!(
                    "making the owner-only cloak-sender socket folder: {e}"
                ))
            })?;
            let sock_path = run_dir.join(format!(
                "sender-{}-{}.sock",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let mut cmd = Command::new(sidecar_path);
            cmd.arg("--unix")
                .arg(&sock_path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            configure_child_death_signal(&mut cmd);

            let mut child = cmd.spawn().map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_spawn_failed",
                    HELPER_START_WORDS,
                )
                .with_detail(format!("starting cloak-sender: {e}"))
            })?;
            let job = ProcessJobObject::attach_pid(child.id()).ok();
            let stdin_keepalive = child.stdin.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    HELPER_START_WORDS,
                )
                .with_detail("no stdin pipe to cloak-sender")
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    HELPER_START_WORDS,
                )
                .with_detail("no stdout pipe from cloak-sender")
            })?;

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let n = reader.read_line(&mut line).map_err(|e| {
                let _ = child.kill();
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    HELPER_START_WORDS,
                )
                .with_detail(format!("waiting for cloak-sender's ready line: {e}"))
            })?;
            if n == 0 || !line.trim().starts_with("ready") {
                let _ = child.kill();
                return Err(DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    HELPER_START_WORDS,
                )
                .with_detail("cloak-sender exited before its ready line"));
            }

            let path = sock_path.clone();
            let opener: SenderStreamOpener = Arc::new(move || {
                let stream = std::os::unix::net::UnixStream::connect(&path).map_err(|e| {
                    helper_unreachable(format!("connecting to the cloak-sender socket: {e}"))
                })?;
                let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
                let peer = stream.try_clone().map_err(|e| {
                    helper_unreachable(format!("holding the cloak-sender socket: {e}"))
                })?;
                Ok(PayConnection {
                    stream: Box::new(stream),
                    hang_up: Box::new(move || {
                        let _ = peer.shutdown(Shutdown::Both);
                    }),
                })
            });
            Ok(Self {
                opener,
                _managed: Mutex::new(Some(ManagedSenderProcess {
                    child,
                    _stdin_keepalive: stdin_keepalive,
                    job,
                    socket_path: Some(sock_path),
                })),
            })
        }
    }

    async fn call_op<F>(&self, request: Value, on_keep: F) -> Result<Value, DoorFailure>
    where
        F: FnMut(&[u8]) -> Result<(), String> + Send + 'static,
    {
        let opener = Arc::clone(&self.opener);
        let req_bytes = serde_json::to_vec(&request).map_err(|_| {
            DoorFailure::unreadable_request("the cloak-sender request did not serialize")
        })?;

        let raw_answer = tokio::task::spawn_blocking(move || {
            let PayConnection { mut stream, .. } = opener()?;
            exchange_sender_frames(&mut stream, &req_bytes, on_keep)
        })
        .await
        .map_err(|_| {
            DoorFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "sender_task_failed",
                HELPER_STOPPED_WORDS,
            )
            .with_detail("the cloak-sender exchange task ended without a result")
        })??;

        unwrap_sender_answer(&raw_answer)
    }

    /// Reads Tempo USDC.e wallet & MPP deposit balance via `op: "wallet"`.
    pub async fn read_tempo_balance(
        &self,
        address: &str,
        deposit: Option<Value>,
    ) -> Result<TempoWalletSnapshot, DoorFailure> {
        ensure_valid_address(address, "Tempo wallet address")?;
        let ok = self
            .call_op(
                json!({
                    "op": "wallet",
                    "address": address,
                    "deposit": deposit,
                }),
                |_| Ok(()),
            )
            .await?;

        let balance_micro_usd = parse_amount_u64(ok.get("balance"));
        let least_deposit_micro_usd = parse_amount_u64(ok.get("least"));
        let setup_ok = ok.get("setup").and_then(Value::as_bool).unwrap_or(false);
        let provider_unreachable = ok
            .get("providerUnreachable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let dep = ok.get("deposit").and_then(Value::as_object);
        let deposit_total_micro_usd = dep.map(|d| parse_amount_u64(d.get("deposit"))).unwrap_or(0);
        let deposit_spent_micro_usd = dep.map(|d| parse_amount_u64(d.get("spent"))).unwrap_or(0);
        let deposit_gone = dep
            .and_then(|d| d.get("gone"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let deposit_remaining_micro_usd = if deposit_gone {
            0
        } else {
            deposit_total_micro_usd.saturating_sub(deposit_spent_micro_usd)
        };

        Ok(TempoWalletSnapshot {
            balance_micro_usd,
            least_deposit_micro_usd,
            setup_ok,
            provider_unreachable,
            deposit_total_micro_usd,
            deposit_spent_micro_usd,
            deposit_remaining_micro_usd,
            deposit_gone,
        })
    }

    /// Reads Base USDC balance (6-decimal micro-units) via `op: "venice_funds"`.
    pub async fn read_venice_base_balance(&self, address: &str) -> Result<u64, DoorFailure> {
        ensure_valid_address(address, "Base wallet address")?;
        let ok = self
            .call_op(
                json!({
                    "op": "venice_funds",
                    "address": address,
                }),
                |_| Ok(()),
            )
            .await?;
        Ok(parse_amount_u64(ok.get("balance")))
    }

    /// Reads Base Mainnet `VVV`, `sVVV`, and liquid `DIEM` ERC-20 balances (18-decimal wei)
    /// via `op: "venice_tokens"`. Read-only; strictly separate from Venice API daily credits.
    pub async fn read_venice_tokens(
        &self,
        address: &str,
    ) -> Result<VeniceOnChainTokens, DoorFailure> {
        ensure_valid_address(address, "Base wallet address")?;
        let ok = self
            .call_op(
                json!({
                    "op": "venice_tokens",
                    "address": address,
                }),
                |_| Ok(()),
            )
            .await?;
        Ok(VeniceOnChainTokens {
            vvv_wei: ok
                .get("vvvWei")
                .and_then(Value::as_str)
                .unwrap_or("0")
                .to_string(),
            svvv_wei: ok
                .get("svvvWei")
                .and_then(Value::as_str)
                .unwrap_or("0")
                .to_string(),
            diem_wei: ok
                .get("diemWei")
                .and_then(Value::as_str)
                .unwrap_or("0")
                .to_string(),
        })
    }

    /// Reads Arc Mainnet (`5042`) USDC balances and Circle Gateway unified balances via `op: "arc_status"`.
    pub async fn read_arc_balance(&self, address: &str) -> Result<ArcBalanceSnapshot, DoorFailure> {
        ensure_valid_address(address, "Arc wallet address")?;
        let ok = self
            .call_op(
                json!({
                    "op": "arc_status",
                    "address": address,
                }),
                |_| Ok(()),
            )
            .await?;

        Ok(ArcBalanceSnapshot {
            chain_id: ok.get("chainId").and_then(Value::as_u64).unwrap_or(5042),
            block_number: ok.get("blockNumber").and_then(Value::as_u64).unwrap_or(0),
            native_wei: ok
                .get("nativeWei")
                .and_then(Value::as_str)
                .unwrap_or("0")
                .to_string(),
            erc20_micro_usd: parse_amount_u64(ok.get("erc20Units")),
            base_usdc_micro_usd: ok
                .get("baseUsdcUnits")
                .filter(|v| !v.is_null())
                .map(|v| parse_amount_u64(Some(v))),
            gateway_arc_micro_usd: parse_amount_u64(ok.get("gatewayArcUnits")),
            gateway_base_micro_usd: parse_amount_u64(ok.get("gatewayBaseUnits")),
            gateway_eth_micro_usd: parse_amount_u64(ok.get("gatewayEthUnits")),
            cctp_arc_to_base_fast_fee_bps: ok
                .get("cctpArcToBaseFastFeeBps")
                .and_then(Value::as_u64),
        })
    }

    /// Lists live Boundless MPP models via `op: "models"`.
    pub async fn list_boundless_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let ok = self.call_op(json!({ "op": "models" }), |_| Ok(())).await?;
        if let Some(raw_str) = ok.get("models").and_then(Value::as_str) {
            return Ok(raw_str.as_bytes().to_vec());
        }
        if let Some(val) = ok.get("models") {
            return serde_json::to_vec(val).map_err(|_| DoorFailure::invalid_upstream());
        }
        Err(DoorFailure::invalid_upstream())
    }

    /// Sends a live Boundless Tempo MPP `/v1/chat/completions` turn (`op: "send"`) as the Tor
    /// identity `identity`, invoking `on_deposit_keep` whenever `cloak-sender` emits an `S`
    /// frame before sending `K`.
    pub async fn boundless_chat_completion<F>(
        &self,
        private_key_hex: &str,
        deposit: Option<Value>,
        openai_body: &[u8],
        identity: &str,
        attribute_cloak: bool,
        on_deposit_keep: F,
    ) -> Result<Vec<u8>, DoorFailure>
    where
        F: FnMut(&[u8]) -> Result<(), String> + Send + 'static,
    {
        let normalized_key = normalize_b256_hex(private_key_hex)?;
        let body_str = std::str::from_utf8(openai_body)
            .map_err(|_| DoorFailure::unreadable_request("the Boundless chat body is not UTF-8"))?;

        let ok = self
            .call_op(
                json!({
                    "op": "send",
                    "key": normalized_key,
                    "deposit": deposit,
                    "body": body_str,
                    "identity": identity,
                    "attribute_cloak": attribute_cloak,
                }),
                on_deposit_keep,
            )
            .await?;

        if let Some(text) = ok.get("completion").and_then(Value::as_str) {
            return Ok(text.as_bytes().to_vec());
        }
        if let Some(text) = ok.as_str() {
            return Ok(text.as_bytes().to_vec());
        }
        serde_json::to_vec(&ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Requests a live Relay.link cross-rail quote via `op: "relay_quote"`.
    pub async fn relay_quote(
        &self,
        origin: BridgeAsset,
        destination: BridgeAsset,
        user: &str,
        recipient: &str,
        amount_atomic: &str,
    ) -> Result<RelayBridgeQuote, DoorFailure> {
        ensure_valid_address(user, "sending wallet address")?;
        ensure_valid_address(recipient, "recipient wallet address")?;
        if amount_atomic.trim().is_empty()
            || !amount_atomic.bytes().all(|b| b.is_ascii_digit())
            || amount_atomic.bytes().all(|b| b == b'0')
        {
            return Err(DoorFailure::invalid("Bridge amount must be greater than zero."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "relay_quote",
                    "originChainId": origin.chain_id(),
                    "destinationChainId": destination.chain_id(),
                    "user": user,
                    "recipient": recipient,
                    "amountAtomic": amount_atomic,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Polls Relay.link intent settlement status via `op: "relay_status"`.
    pub async fn relay_status(&self, request_id: &str) -> Result<RelayIntentStatus, DoorFailure> {
        let trimmed = request_id.trim();
        if !is_valid_relay_request_id(trimmed) {
            return Err(DoorFailure::invalid("Couldn't find this bridge transfer."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "relay_status",
                    "requestId": trimmed,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Sends a plain native Arc USDC deposit (`chainID 5042`) to a reviewed Relay deposit address.
    pub async fn execute_arc_deposit(
        &self,
        private_key_hex: &str,
        deposit_address: &str,
        amount_micros: u64,
    ) -> Result<RelayDepositReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        ensure_valid_address(deposit_address, "bridge deposit address")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Bridge amount must be greater than $0.00."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "relay_arc_deposit",
                    "key": key,
                    "to": deposit_address,
                    "amount": amount_micros.to_string(),
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Sends a locally-encoded Tempo `USDC.e` deposit (`chainID 4217`) to a reviewed Relay deposit address.
    pub async fn execute_tempo_deposit(
        &self,
        private_key_hex: &str,
        deposit_address: &str,
        amount_micros: u64,
    ) -> Result<RelayDepositReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        ensure_valid_address(deposit_address, "bridge deposit address")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Bridge amount must be greater than $0.00."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "relay_tempo_deposit",
                    "key": key,
                    "to": deposit_address,
                    "amount": amount_micros.to_string(),
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Signs and submits a gasless EIP-3009 Base USDC `ReceiveWithAuthorization` permit (`chainID 8453`).
    pub async fn execute_base_permit(
        &self,
        private_key_hex: &str,
        request_id: &str,
        permit: &RelayBasePermitPayload,
    ) -> Result<RelayPermitReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        if !is_valid_relay_request_id(request_id) {
            return Err(DoorFailure::invalid(BAD_QUOTE_WORDS));
        }
        ensure_valid_address(&permit.to, "bridge recipient address")?;
        let ok = self
            .call_op(
                json!({
                    "op": "relay_base_permit",
                    "key": key,
                    "requestId": request_id,
                    "permitApi": permit.api,
                    "to": permit.to,
                    "amount": permit.value,
                    "validAfter": permit.valid_after,
                    "validBefore": permit.valid_before,
                    "nonce": permit.nonce,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Defense-in-depth fail-closed bridge execution helper: validates the quote against
    /// [`CrossRailBridgePolicy`] BEFORE sending any signing request to `cloak-sender`.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_validated_bridge(
        &self,
        profile: SecurityProfile,
        spend_policy: &SpendPolicy,
        origin: BridgeAsset,
        destination: BridgeAsset,
        recipient: &str,
        quote: &RelayBridgeQuote,
        private_key_hex: &str,
        amount_micros: u64,
    ) -> Result<ValidatedBridgeExecution, DoorFailure> {
        CrossRailBridgePolicy::validate(
            profile,
            spend_policy,
            origin,
            destination,
            recipient,
            quote,
        )
        .map_err(|violation| {
            DoorFailure::new(
                StatusCode::FORBIDDEN,
                "bridge_policy_blocked",
                violation.to_string(),
            )
        })?;

        match (origin, quote.execution_kind) {
            (BridgeAsset::ArcUsdc, BridgeExecutionKind::DepositAddress) => {
                let dep = quote
                    .deposit_address
                    .as_deref()
                    .ok_or_else(|| DoorFailure::invalid(BAD_QUOTE_WORDS))?;
                let receipt = self
                    .execute_arc_deposit(private_key_hex, dep, amount_micros)
                    .await?;
                Ok(ValidatedBridgeExecution::Deposit(receipt))
            }
            (BridgeAsset::TempoUsdce, BridgeExecutionKind::DepositAddress) => {
                let dep = quote
                    .deposit_address
                    .as_deref()
                    .ok_or_else(|| DoorFailure::invalid(BAD_QUOTE_WORDS))?;
                let receipt = self
                    .execute_tempo_deposit(private_key_hex, dep, amount_micros)
                    .await?;
                Ok(ValidatedBridgeExecution::Deposit(receipt))
            }
            (BridgeAsset::BaseUsdc, BridgeExecutionKind::BaseEip3009Permit) => {
                let permit = quote
                    .base_permit
                    .as_ref()
                    .ok_or_else(|| DoorFailure::invalid(BAD_QUOTE_WORDS))?;
                let receipt = self
                    .execute_base_permit(private_key_hex, &quote.request_id, permit)
                    .await?;
                Ok(ValidatedBridgeExecution::Permit(receipt))
            }
            (BridgeAsset::EthereumEth, BridgeExecutionKind::DepositAddress) => Err(DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "ethereum_origin_uses_zkapi_transfer",
                "Bridging from ETH isn't available yet. Choose another network to send from.",
            )),
            _ => Err(DoorFailure::invalid(BAD_QUOTE_WORDS)),
        }
    }

    /// Closes the saved Boundless deposit with the provider, which refunds what
    /// is unspent (`Remote.close`). Each change to the deposit goes to `keep`
    /// before the close goes on, as the deposit's store keeps it.
    pub async fn close_boundless_channel<F>(
        &self,
        private_key_hex: &str,
        deposit: Value,
        model: &str,
        keep: F,
    ) -> Result<(), DoorFailure>
    where
        F: FnMut(&[u8]) -> Result<(), String> + Send + 'static,
    {
        let key = normalize_b256_hex(private_key_hex)?;
        self.call_op(
            json!({
                "op": "close",
                "key": key,
                "deposit": deposit,
                "model": model,
            }),
            keep,
        )
        .await?;
        Ok(())
    }

    /// The network's own close of the saved Boundless deposit: the first asks
    /// to close it, the next, after the grace period, takes it back
    /// (`Remote.withdraw`).
    pub async fn withdraw_boundless_channel(
        &self,
        private_key_hex: &str,
        deposit: Value,
    ) -> Result<BoundlessWithdrawReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let ok = self
            .call_op(
                json!({
                    "op": "withdraw",
                    "key": key,
                    "deposit": deposit,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Sends USDC on Arc, paying gas in Arc USDC (`ArcClient.transfer`).
    pub async fn send_arc_usdc(
        &self,
        private_key_hex: &str,
        to: &str,
        amount_micros: u64,
    ) -> Result<ArcTransferReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let to = gateway_recipient(to)?;
        let amount = positive_amount(amount_micros)?;
        let ok = self
            .call_op(
                json!({
                    "op": "arc_transfer",
                    "key": key,
                    "to": to,
                    "amount": amount,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Deposits Arc USDC into Circle Gateway on Arc (`ArcClient.gatewayDeposit`).
    pub async fn circle_gateway_deposit(
        &self,
        private_key_hex: &str,
        amount_micros: u64,
    ) -> Result<CircleGatewayDepositReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let amount = positive_amount(amount_micros)?;
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_deposit",
                    "key": key,
                    "sourceDomain": ARC_DOMAIN,
                    "amount": amount,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Quotes Circle Gateway's fees for a bridge from Arc to `recipient` on
    /// Base, with Circle's forwarder; no key (`ArcClient.gatewayEstimate`).
    pub async fn circle_gateway_estimate(
        &self,
        depositor: &str,
        recipient: &str,
        amount_micros: u64,
    ) -> Result<CircleGatewayEstimate, DoorFailure> {
        let depositor = gateway_recipient(depositor)?;
        let recipient = gateway_recipient(recipient)?;
        let amount = positive_amount(amount_micros)?;
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_estimate",
                    "sourceDomain": ARC_DOMAIN,
                    "destinationDomain": BASE_DOMAIN,
                    "depositor": depositor,
                    "recipient": recipient,
                    "amount": amount,
                    "maxFee": GATEWAY_QUOTE_MAX_FEE.to_string(),
                    "enableForwarder": true,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Bridges Gateway USDC from Arc to `recipient` on Base: signs the burn
    /// for at most `max_fee_micros` in fees and leaves the mint to Circle's
    /// forwarder (`ArcMode.bridgeArcToBaseViaGateway`).
    pub async fn circle_gateway_transfer(
        &self,
        private_key_hex: &str,
        recipient: &str,
        amount_micros: u64,
        max_fee_micros: u64,
    ) -> Result<CircleGatewayTransferReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let recipient = gateway_recipient(recipient)?;
        let amount = positive_amount(amount_micros)?;
        if !(GATEWAY_LEAST_MAX_FEE..=GATEWAY_MOST_MAX_FEE).contains(&max_fee_micros) {
            return Err(DoorFailure::invalid(
                "The fee limit is outside $0.25 to $50.00. Get a new quote, then try again.",
            ));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_transfer",
                    "key": key,
                    "sourceDomain": ARC_DOMAIN,
                    "destinationDomain": BASE_DOMAIN,
                    "recipient": recipient,
                    "amount": amount,
                    "maxFee": max_fee_micros.to_string(),
                    "enableForwarder": true,
                    "executeMint": false,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Reads where a Circle Gateway bridge has got to (`ArcClient.gatewayStatus`).
    pub async fn circle_gateway_status(
        &self,
        transfer_id: &str,
    ) -> Result<CircleGatewayStatus, DoorFailure> {
        let id = transfer_id.trim();
        if !is_gateway_transfer_id(id) {
            return Err(DoorFailure::invalid(
                "That transfer number does not read. Check it, then try again.",
            ));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_status",
                    "transferId": id,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Burns Arc USDC through Circle's TokenMessengerV2 for `recipient` on
    /// Base, computing a dynamic fast-transfer `maxFee` strictly below `amount_micros`
    /// (`ArcClient.cctpBurn`, as `ArcMode.bridgeArcToBaseViaCCTP` calls it).
    pub async fn circle_cctp_burn(
        &self,
        private_key_hex: &str,
        recipient: &str,
        amount_micros: u64,
        fast_fee_bps: Option<u64>,
    ) -> Result<CircleCctpBurnReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let recipient = gateway_recipient(recipient)?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Bridge amount must be greater than $0.00."));
        }
        let max_fee = recommended_cctp_max_fee(amount_micros, fast_fee_bps, true);
        if max_fee >= amount_micros {
            return Err(DoorFailure::invalid("CCTP maxFee must be strictly less than burn amount."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_cctp_burn",
                    "key": key,
                    "sourceDomain": ARC_DOMAIN,
                    "destinationDomain": BASE_DOMAIN,
                    "recipient": recipient,
                    "amount": amount_micros.to_string(),
                    "maxFee": max_fee.to_string(),
                    "minFinalityThreshold": CCTP_FAST_FINALITY,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Asks Circle's IRIS v2 whether an Arc burn is attested; no key
    /// (`ArcClient.cctpAttestation`).
    pub async fn circle_cctp_attestation(
        &self,
        burn_tx_hash: &str,
    ) -> Result<CircleCctpAttestation, DoorFailure> {
        let hash = burn_tx_hash.trim();
        if !is_tx_hash(hash) {
            return Err(DoorFailure::invalid(
                "That transaction does not read. Check it, then try again.",
            ));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_cctp_attestation",
                    "sourceDomain": ARC_DOMAIN,
                    "txHash": hash,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Mints a burn's USDC on Base with Circle's attested message, paying Base
    /// gas from the same key (`ArcClient.cctpMint`); only once Circle has
    /// finished the burn (`ArcMode.completePendingCCTPMint`).
    pub async fn circle_cctp_mint(
        &self,
        private_key_hex: &str,
        attestation: &CircleCctpAttestation,
    ) -> Result<CircleCctpMintReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        if !attestation.is_ready() {
            return Err(DoorFailure::invalid(
                "Circle hasn't finished this burn yet. Check its status again in a few seconds.",
            ));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_cctp_mint",
                    "key": key,
                    "destinationDomain": BASE_DOMAIN,
                    "message": attestation.message,
                    "attestation": attestation.attestation,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Carries one Venice request through `cloak-sender` (`op: "venice"`) as
    /// `identity`, through Tor in the Sealed VM or direct from the helper, and
    /// gives its status once it comes, with the body to follow
    /// (`Remote.veniceTransport`). Dropped at any point, the request stops:
    /// never sent if it has not been, hung up if it has.
    pub(crate) async fn venice_stream(
        &self,
        identity: &str,
        method: &'static str,
        url: &str,
        headers: BTreeMap<&'static str, String>,
        body: Option<&[u8]>,
    ) -> Result<VeniceAnswer, VeniceStop> {
        let request = serde_json::to_vec(&json!({
            "op": "venice",
            "identity": identity,
            "method": method,
            "url": url,
            "headers": headers,
            "body": body.map(String::from_utf8_lossy),
        }))
        .map_err(|_| VeniceStop::new(VeniceStopKind::Unreachable, false, "the request did not encode"))?;
        let opener = Arc::clone(&self.opener);
        let line = VeniceLine(Arc::new(Mutex::new(PayLine::default())));
        let thread_line = Arc::clone(&line.0);
        let (arrived, mut arrivals) = tokio::sync::mpsc::channel(16);
        tokio::task::spawn_blocking(move || {
            let Ok(PayConnection { mut stream, hang_up }) = opener() else {
                let _ = arrived.blocking_send(Err(VeniceStop::new(
                    VeniceStopKind::Unreachable,
                    false,
                    "the sender could not be reached",
                )));
                return;
            };
            let open = thread_line
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .opened(hang_up);
            if !open {
                return;
            }
            let carried = exchange_venice(&mut stream, &request, |arrival| {
                arrived.blocking_send(Ok(arrival)).is_ok()
            });
            if let Err(stop) = carried {
                let _ = arrived.blocking_send(Err(stop));
            }
        });
        match arrivals.recv().await {
            Some(Ok(VeniceArrival::Head(status, resp_headers))) => Ok(VeniceAnswer {
                status,
                headers: resp_headers,
                arrivals,
                _line: line,
            }),
            Some(Err(stop)) => Err(stop),
            Some(Ok(_)) | None => Err(VeniceStop::new(
                VeniceStopKind::Unreachable,
                true,
                "the Venice request's task failed",
            )),
        }
    }

    /// Carries one Surplus Intelligence request through `cloak-sender` (`op: "surplus"`),
    /// returning status, lowercase response headers (including `payment-required`,
    /// `payment-response`, and `x-si-*`), and streaming body pieces.
    pub(crate) async fn surplus_stream(
        &self,
        identity: &str,
        method: &'static str,
        url: &str,
        headers: BTreeMap<String, String>,
        body: Option<&[u8]>,
    ) -> Result<VeniceAnswer, VeniceStop> {
        let request = serde_json::to_vec(&json!({
            "op": "surplus",
            "identity": identity,
            "method": method,
            "url": url,
            "headers": headers,
            "body": body.map(String::from_utf8_lossy),
        }))
        .map_err(|_| {
            VeniceStop::new(
                VeniceStopKind::Unreachable,
                false,
                "the Surplus request did not encode",
            )
        })?;
        let opener = Arc::clone(&self.opener);
        let line = VeniceLine(Arc::new(Mutex::new(PayLine::default())));
        let thread_line = Arc::clone(&line.0);
        let (arrived, mut arrivals) = tokio::sync::mpsc::channel(16);
        tokio::task::spawn_blocking(move || {
            let Ok(PayConnection { mut stream, hang_up }) = opener() else {
                let _ = arrived.blocking_send(Err(VeniceStop::new(
                    VeniceStopKind::Unreachable,
                    false,
                    "the sender could not be reached",
                )));
                return;
            };
            let open = thread_line
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .opened(hang_up);
            if !open {
                return;
            }
            let carried = exchange_venice(&mut stream, &request, |arrival| {
                arrived.blocking_send(Ok(arrival)).is_ok()
            });
            if let Err(stop) = carried {
                let _ = arrived.blocking_send(Err(stop));
            }
        });
        match arrivals.recv().await {
            Some(Ok(VeniceArrival::Head(status, resp_headers))) => Ok(VeniceAnswer {
                status,
                headers: resp_headers,
                arrivals,
                _line: line,
            }),
            Some(Err(stop)) => Err(stop),
            Some(Ok(_)) | None => Err(VeniceStop::new(
                VeniceStopKind::Unreachable,
                true,
                "the Surplus request's task failed",
            )),
        }
    }

    /// Reads one Surplus response whole (status, headers, body).
    pub(crate) async fn surplus_whole(
        &self,
        identity: &str,
        method: &'static str,
        url: &str,
        headers: BTreeMap<String, String>,
        body: Option<&[u8]>,
    ) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), VeniceStop> {
        let answer = self
            .surplus_stream(identity, method, url, headers, body)
            .await?;
        let status = answer.status;
        let resp_headers = answer.headers.clone();
        Ok((status, resp_headers, answer.whole().await?))
    }

    /// Reads Base USDC, Base ETH, and Uniswap Permit2 allowance for `address` via
    /// `cloak-sender` (`op: "surplus_permit2_status"`).
    pub async fn surplus_permit2_status(
        &self,
        address: &str,
    ) -> Result<cloak_core::SurplusPermit2Status, DoorFailure> {
        let ok = self
            .call_op(
                json!({
                    "op": "surplus_permit2_status",
                    "address": address,
                }),
                |_| Ok(()),
            )
            .await?;
        Ok(parse_surplus_permit2_status_json(address, &ok))
    }

    /// Checks on-chain whether a signed Surplus x402 authorization nonce (`"exact"`
    /// EIP-3009 or `"upto"` Permit2) has already been consumed on Base (`8453`) via
    /// `cloak-sender` (`op: "surplus_payment_nonce_status"`).
    pub async fn surplus_payment_nonce_status(
        &self,
        address: &str,
        scheme: &str,
        nonce: &str,
    ) -> Result<SurplusPaymentNonceStatus, DoorFailure> {
        ensure_valid_address(address, "Surplus wallet address")?;
        let trimmed_scheme = scheme.trim();
        let trimmed_nonce = nonce.trim();
        if trimmed_nonce.is_empty() {
            return Err(DoorFailure::invalid("Signed Surplus nonce is missing."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "surplus_payment_nonce_status",
                    "address": address,
                    "scheme": trimmed_scheme,
                    "nonce": trimmed_nonce,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Submits a bounded Base USDC Permit2 `approve` transaction via `cloak-sender`
    /// (`op: "surplus_permit2_approve"`, `amount_micro_usd == 0` revokes).
    pub async fn surplus_permit2_approve(
        &self,
        private_key_hex: &str,
        amount_micro_usd: u64,
    ) -> Result<String, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let ok = self
            .call_op(
                json!({
                    "op": "surplus_permit2_approve",
                    "key": key,
                    "amount": amount_micro_usd.to_string(),
                }),
                |_| Ok(()),
            )
            .await?;
        ok.get("transaction")
            .or_else(|| ok.get("txHash"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(DoorFailure::invalid_upstream)
    }

    /// One Venice request through `cloak-sender`, its answer read whole, up
    /// to a megabyte (`Venice.carry`, `Venice.whole`).
    pub(crate) async fn venice_whole(
        &self,
        identity: &str,
        method: &'static str,
        url: &str,
        headers: BTreeMap<&'static str, String>,
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>), VeniceStop> {
        let answer = self.venice_stream(identity, method, url, headers, body).await?;
        let status = answer.status;
        Ok((status, answer.whole().await?))
    }

    /// A signature made in the guest with the wallet's key: `venice_sign` signs
    /// nothing but Venice's sign-in, `venice_typed` nothing but a USDC transfer
    /// on Base (`Remote.veniceSign`, `Remote.veniceTyped`).
    async fn venice_signature(&self, op: &str, key: &str, field: &str, text: String) -> Option<String> {
        let key = normalize_b256_hex(key).ok()?;
        let mut request = json!({ "op": op, "key": key });
        request[field] = Value::String(text);
        let signed = self.call_op(request, |_| Ok(())).await.ok()?;
        signed.get("signature")?.as_str().map(str::to_string)
    }

    /// A sign-in for one request to `url`, signed now and good for five
    /// minutes; Venice takes each nonce once (`VeniceWallet.signIn`). The
    /// header goes on that request alone and is never logged.
    pub async fn venice_sign_in(
        &self,
        key: &str,
        address: &str,
        url: &str,
    ) -> Result<String, VeniceStop> {
        let mut nonce = [0u8; 16];
        OsRng.fill_bytes(&mut nonce);
        let nonce = hex::encode(nonce);
        let now = Utc::now();
        let issued = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let expires = (now + ChronoDuration::seconds(300)).to_rfc3339_opts(SecondsFormat::Millis, true);
        let message = venice_sign_in_message(address, url, &nonce, &issued, &expires);
        let signature = self
            .venice_signature("venice_sign", key, "message", message)
            .await
            .ok_or_else(|| {
                VeniceStop::new(
                    VeniceStopKind::Signing,
                    false,
                    "the signer did not sign the sign-in",
                )
            })?;
        Ok(venice_sign_in_header(address, url, &nonce, &issued, &expires, &signature))
    }

    /// What the wallet has to spend at Venice: `GET /x402/balance/{address}`
    /// with a sign-in. Costs nothing (`Venice.account`).
    pub async fn read_venice_wallet_balance(
        &self,
        private_key_hex: &str,
        address: &str,
        identity: &str,
    ) -> Result<VeniceWalletBalance, VeniceStop> {
        let url = format!("{VENICE_API}x402/balance/{address}");
        let sign_in = self.venice_sign_in(private_key_hex, address, &url).await?;
        let headers = BTreeMap::from([("sign-in-with-x", sign_in)]);
        let (status, body) = self.venice_whole(identity, "GET", &url, headers, None).await?;
        read_venice_wallet_balance_answer(status, &body)
    }

    /// Venice's terms for a top-up: `POST /x402/top-up` with nothing, which
    /// Venice answers with `402` and its terms. Costs nothing (`Venice.topUpTerms`).
    pub async fn venice_top_up_terms(&self, identity: &str) -> Result<VeniceTopUpTerms, VeniceStop> {
        let url = format!("{VENICE_API}x402/top-up");
        let (status, body) = self.venice_whole(identity, "POST", &url, BTreeMap::new(), None).await?;
        if status != 402 {
            return Err(VeniceStop::answered(status, &body, false));
        }
        read_venice_top_up_terms(&body)
    }

    /// One press of Top Up: reads Venice's terms afresh, then buys exactly
    /// `amount` (USDC millionths) on them. One bare request, at most one
    /// signature, one payment; a stop is `sent` only when the payment may
    /// have gone (`Venice.add`).
    pub async fn add_venice_credit(
        &self,
        private_key_hex: &str,
        address: &str,
        amount: u64,
        identity: &str,
    ) -> Result<VeniceTopUp, VeniceStop> {
        let terms = self.venice_top_up_terms(identity).await.map_err(|stop| {
            VeniceStop::new(stop.kind, false, format!("the terms stopped: {}", stop.detail))
        })?;
        if amount < terms.least {
            return Err(VeniceStop::new(
                VeniceStopKind::BelowLeast,
                false,
                "below Venice's least",
            ));
        }
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        let transfer = VeniceTransfer::new(address, &terms, amount, Utc::now().timestamp(), nonce);
        let signature = self
            .venice_signature("venice_typed", private_key_hex, "typed", transfer.typed_data(&terms))
            .await
            .ok_or_else(|| {
                VeniceStop::new(
                    VeniceStopKind::Signing,
                    false,
                    "the signer did not sign the payment",
                )
            })?;
        let url = format!("{VENICE_API}x402/top-up");
        let headers = BTreeMap::from([("payment-signature", transfer.payment_header(&signature))]);
        let (status, body) = self.venice_whole(identity, "POST", &url, headers, None).await?;
        read_venice_top_up_answer(status, &body)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidatedBridgeExecution {
    Deposit(RelayDepositReceipt),
    Permit(RelayPermitReceipt),
}

fn unwrap_sender_answer(raw: &[u8]) -> Result<Value, DoorFailure> {
    let val: Value = serde_json::from_slice(raw).map_err(|_| DoorFailure::invalid_upstream())?;
    if let Some(ok) = val.get("ok") {
        return Ok(ok.clone());
    }
    if let Some(stop) = val.get("stop") {
        let code = stop.get("code").and_then(Value::as_str).unwrap_or("failed");
        let detail = stop
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(map_sender_stop(code, detail));
    }
    Err(DoorFailure::invalid_upstream())
}

/// A stop from the payment helper, in the meaning of the Mac's words for it
/// (`Failure.init(RemoteStop)`), true with Tor on or off. The helper's own
/// detail goes to the log.
fn map_sender_stop(code: &str, detail: &str) -> DoorFailure {
    let failure = match code {
        "no_funds" => DoorFailure::new(
            StatusCode::PAYMENT_REQUIRED,
            "insufficient_funds",
            "The wallet doesn't have enough for this. Add funds, then try again.",
        ),
        "wallet_refused" => DoorFailure::new(
            StatusCode::UNAUTHORIZED,
            "wallet_refused",
            "The provider turned the wallet away. Try again.",
        ),
        "model_unavailable" => DoorFailure::new(
            StatusCode::NOT_FOUND,
            "model_unavailable",
            "The provider can't use this model now. Pick another.",
        ),
        "tor_down" => DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "tor_down",
            "Cloak couldn't reach the provider (slow or dropped connection). Try again.",
        ),
        "tor_exit_blocked" => DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "tor_exit_blocked",
            "The provider's firewall turned the request away. Try again in a moment.",
        ),
        _ => DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "sender_failed",
            "No complete answer came back. Check your balances before trying again.",
        ),
    };
    failure.with_detail(format!("{code}: {detail}"))
}

/// A non-zero 20-byte EVM address once trimmed: `0x` and forty hex digits
/// (`ArcClient.isValidEVMAddress`).
pub fn is_nonzero_evm_address(address: &str) -> bool {
    let trimmed = address.trim();
    trimmed.strip_prefix("0x").is_some_and(|body| {
        body.len() == 40
            && body.bytes().all(|b| b.is_ascii_hexdigit())
            && body.bytes().any(|b| b != b'0')
    })
}

/// A recipient for Arc or Circle Gateway, trimmed (`ArcClient.isValidEVMAddress`).
fn gateway_recipient(address: &str) -> Result<&str, DoorFailure> {
    if is_nonzero_evm_address(address) {
        Ok(address.trim())
    } else {
        Err(DoorFailure::invalid(
            "That address does not read. Check it, then try again.",
        ))
    }
}

/// An amount above zero, as the sender reads it.
fn positive_amount(micros: u64) -> Result<String, DoorFailure> {
    if micros == 0 {
        return Err(DoorFailure::invalid("Enter an amount above $0.00."));
    }
    Ok(micros.to_string())
}

fn ensure_valid_address(addr: &str, label: &str) -> Result<(), DoorFailure> {
    if !is_valid_evm_address(addr) {
        return Err(DoorFailure::invalid(format!("Invalid {label}.")));
    }
    Ok(())
}

fn normalize_b256_hex(raw: &str) -> Result<String, DoorFailure> {
    let trimmed = raw.trim();
    let hex_body = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    if hex_body.len() != 64 || !hex_body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DoorFailure::invalid("Couldn't read wallet key."));
    }
    Ok(format!("0x{}", hex_body.to_ascii_lowercase()))
}

fn parse_amount_u64(val: Option<&Value>) -> u64 {
    match val {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

/// A fresh Tor identity: the SOCKS user name that puts requests on their own circuit.
pub fn fresh_64_hex_identity() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Parses a nonnegative decimal (or `0x`-prefixed hex) integer JSON value into a `u64`,
/// saturating arbitrarily large `uint128`/`uint256` values (such as external `uint256::MAX`
/// infinite Permit2 approvals) to `u64::MAX` rather than silently collapsing to `0`.
fn parse_saturated_u64(val: Option<&Value>) -> u64 {
    match val {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(raw)) => {
            let s = raw.trim();
            if s.is_empty() {
                return 0;
            }
            if let Some(hex_body) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                if hex_body.is_empty() || !hex_body.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return 0;
                }
                let trimmed = hex_body.trim_start_matches('0');
                if trimmed.is_empty() {
                    return 0;
                }
                if trimmed.len() > 16 {
                    return u64::MAX;
                }
                return u64::from_str_radix(trimmed, 16).unwrap_or(u64::MAX);
            }
            if !s.bytes().all(|b| b.is_ascii_digit()) {
                return 0;
            }
            let trimmed = s.trim_start_matches('0');
            if trimmed.is_empty() {
                return 0;
            }
            trimmed.parse::<u64>().unwrap_or(u64::MAX)
        }
        _ => 0,
    }
}

fn parse_surplus_permit2_status_json(address: &str, ok: &Value) -> cloak_core::SurplusPermit2Status {
    let usdc = parse_saturated_u64(ok.get("usdcBalance"))
        .max(parse_saturated_u64(ok.get("usdc_balance")));
    let allowance = parse_saturated_u64(ok.get("permit2Allowance"))
        .max(parse_saturated_u64(ok.get("allowance")));
    let eth_wei = ok
        .get("ethBalanceWei")
        .or_else(|| ok.get("eth_balance_wei"))
        .or_else(|| ok.get("ethBalance"))
        .or_else(|| ok.get("eth_balance"))
        .and_then(|v| match v {
            Value::String(s) => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "0".to_string());
    let has_gas = ok
        .get("hasMinimumGas")
        .or_else(|| ok.get("has_minimum_gas"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| eth_wei.parse::<u128>().unwrap_or(0) >= 20_000_000_000_000);
    cloak_core::SurplusPermit2Status {
        address: address.to_string(),
        usdc_balance_micro_usd: usdc,
        eth_balance_wei: eth_wei,
        allowance_micro_usd: allowance,
        has_gas_for_approval: has_gas,
        upto_ready: allowance > 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex as StdMutex};

    fn spawn_mock_sender_server<H>(handler: H) -> SocketAddr
    where
        H: Fn(Value, &mut TcpStream) -> Value + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let mut stream = stream;
                    write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                    let Some((SENDER_FRAME_REQUEST, payload)) = read_wire_frame(&mut stream).unwrap()
                    else {
                        return;
                    };
                    let req: Value = serde_json::from_slice(&payload).unwrap();
                    let reply = handler(req, &mut stream);
                    let reply_bytes = serde_json::to_vec(&reply).unwrap();
                    write_wire_frame(&mut stream, SENDER_FRAME_ANSWER, &reply_bytes).unwrap();
                });
            }
        });
        addr
    }

    /// A stream that reads `input` and keeps what is written to it.
    struct Scripted {
        input: io::Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Scripted {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The helper starts with its socket alone, so it goes direct: there is
    /// no Tor address to give it.
    #[cfg(unix)]
    #[test]
    fn the_helper_starts_with_its_socket_and_no_tor_address() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let args_path = dir.path().join("args");
        let helper = dir.path().join("fake-cloak-sender");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho ready\nexec cat > /dev/null\n",
            args_path.display()
        );
        std::fs::write(&helper, script).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let client = SenderSidecarClient::spawn(&helper, dir.path()).unwrap();
        let args = std::fs::read_to_string(&args_path).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args.len(), 2, "{args:?}");
        assert_eq!(args[0], "--unix");
        assert!(Path::new(args[1]).starts_with(dir.path().join("run")));
        drop(client);
    }

    #[test]
    fn a_request_without_a_turn_is_never_written_and_costs_nothing() {
        let mut wrong_frame = Vec::new();
        write_wire_frame(&mut wrong_frame, SENDER_FRAME_ANSWER, b"{}").unwrap();
        for input in [Vec::new(), wrong_frame] {
            let mut stream = Scripted {
                input: io::Cursor::new(input),
                written: Vec::new(),
            };
            let err = exchange_sender_frames(&mut stream, br#"{"op":"send"}"#, |_| Ok(()))
                .unwrap_err();
            assert_eq!(err.code, "sender_no_turn");
            assert!(stream.written.is_empty());
            assert!(crate::hold::nothing_charged(&err));
        }
    }

    #[tokio::test]
    async fn sender_client_executes_exact_y_r_s_k_a_framing_and_balances() {
        let kept_states = Arc::new(StdMutex::new(Vec::<Vec<u8>>::new()));
        let kept_clone = Arc::clone(&kept_states);
        let addr = spawn_mock_sender_server(move |req, stream| match req["op"].as_str().unwrap() {
            "wallet" => json!({
                "ok": {
                    "balance": "12500000",
                    "least": "1000000",
                    "setup": true,
                    "models": [],
                    "deposit": {
                        "deposit": "5000000",
                        "spent": "1200000",
                        "gone": false
                    }
                }
            }),
            "venice_funds" => json!({ "ok": { "balance": "7400000" } }),
            "arc_status" => json!({
                "ok": {
                    "chainId": 5042,
                    "blockNumber": 12345,
                    "nativeWei": "9000000000000000000",
                    "erc20Units": "9000000",
                    "baseUsdcUnits": "7400000",
                    "gatewayArcUnits": "1000000",
                    "gatewayBaseUnits": "0",
                    "gatewayEthUnits": "0",
                    "cctpArcToBaseFastFeeBps": 1
                }
            }),
            "send" => {
                // Emit `S` deposit update and assert client responds with `K` before `A`.
                write_wire_frame(stream, SENDER_FRAME_KEEP, br#"{"channelId":"0x01"}"#).unwrap();
                let (kind, payload) = read_wire_frame(stream).unwrap().unwrap();
                assert_eq!(kind, SENDER_FRAME_KEPT);
                assert!(payload.is_empty());
                json!({
                    "ok": {
                        "completion": "{\"id\":\"chatcmpl-mpp\",\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"paid ok\"}}]}"
                    }
                })
            }
            "relay_quote" => json!({
                "ok": {
                    "requestId": "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581",
                    "originChainId": 5042,
                    "destinationChainId": 4217,
                    "executionKind": "depositAddress",
                    "depositAddress": "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be",
                    "basePermit": null,
                    "amountInAtomic": "5000000000000000000",
                    "amountInFormatted": "5.00",
                    "amountInSymbol": "USDC",
                    "amountInUsd": "5.00",
                    "amountOutFormatted": "4.95",
                    "amountOutSymbol": "USDC.e",
                    "amountOutUsd": "4.95",
                    "relayerFeeUsd": "0.04",
                    "gasFeeUsd": "0.01",
                    "timeEstimateSeconds": 5
                }
            }),
            "relay_arc_deposit" => json!({
                "ok": {
                    "txHash": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "chainId": 5042,
                    "from": "0x1111111111111111111111111111111111111111",
                    "to": "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be",
                    "amountMicros": "5000000"
                }
            }),
            _ => json!({ "stop": { "code": "failed", "detail": "unexpected op" } }),
        });

        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let wallet_addr = "0x1111111111111111111111111111111111111111";

        let tempo = client.read_tempo_balance(wallet_addr, None).await.unwrap();
        assert_eq!(tempo.balance_micro_usd, 12_500_000);
        assert_eq!(tempo.deposit_remaining_micro_usd, 3_800_000);

        let base = client.read_venice_base_balance(wallet_addr).await.unwrap();
        assert_eq!(base, 7_400_000);

        let arc = client.read_arc_balance(wallet_addr).await.unwrap();
        assert_eq!(arc.erc20_micro_usd, 9_000_000);

        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let kept_capture = Arc::clone(&kept_clone);
        let reply = client
            .boundless_chat_completion(
                key,
                None,
                br#"{"model":"qwen","messages":[]}"#,
                &fresh_64_hex_identity(),
                false,
                move |data| {
                    kept_capture.lock().unwrap().push(data.to_vec());
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&reply).contains("paid ok"));
        assert_eq!(kept_states.lock().unwrap().len(), 1);

        let quote = client
            .relay_quote(
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                wallet_addr,
                wallet_addr,
                "5000000000000000000",
            )
            .await
            .unwrap();
        assert_eq!(quote.execution_kind, BridgeExecutionKind::DepositAddress);

        // Policy fail-closed check: LocalOnly must block execution BEFORE contacting sender.
        let blocked = client
            .execute_validated_bridge(
                SecurityProfile::LocalOnly,
                &SpendPolicy::default(),
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                wallet_addr,
                &quote,
                key,
                5_000_000,
            )
            .await
            .unwrap_err();
        assert_eq!(blocked.code, "bridge_policy_blocked");

        // PrivateCloud passes policy and executes Arc deposit cleanly.
        let exec = client
            .execute_validated_bridge(
                SecurityProfile::PrivateCloud,
                &SpendPolicy::default(),
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                wallet_addr,
                &quote,
                key,
                5_000_000,
            )
            .await
            .unwrap();
        assert!(matches!(exec, ValidatedBridgeExecution::Deposit(_)));
    }

    #[test]
    fn rejects_non_loopback_sender_tcp_endpoint() {
        let remote: SocketAddr = "8.8.8.8:8020".parse().unwrap();
        assert!(SenderSidecarClient::connect_tcp(remote).is_err());
    }

    #[tokio::test]
    async fn arc_and_gateway_go_only_from_arc_to_base_with_the_macs_checks() {
        let seen = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let seen_clone = Arc::clone(&seen);
        let addr = spawn_mock_sender_server(move |req, _stream| {
            seen_clone.lock().unwrap().push(req.clone());
            match req["op"].as_str().unwrap_or("") {
                "arc_transfer" => json!({"ok": {
                    "txHash": "0xabc", "blockNumber": null,
                    "from": "0x1111111111111111111111111111111111111111",
                    "to": req["to"], "amount": req["amount"]
                }}),
                "circle_gateway_deposit" => json!({"ok": {
                    "depositTxHash": "0xdep", "sourceDomain": 26, "amount": req["amount"]
                }}),
                "circle_gateway_estimate" => json!({"ok": {
                    "baseFeeUSDC": "0.01", "forwardingFeeUSDC": null,
                    "totalFeeUSDC": "0.01", "totalFeeMicros": "10000", "maxBlockHeight": "999"
                }}),
                "circle_gateway_transfer" => json!({"ok": {
                    "transferId": "tr_1", "attestation": null, "operatorSignature": null,
                    "totalFeeUSDC": null, "mintTxHash": null,
                    "sourceDomain": 26, "destinationDomain": 6, "amount": req["amount"]
                }}),
                "circle_gateway_status" => json!({"ok": {
                    "transferId": req["transferId"], "status": "forwarding",
                    "mintTxHash": null, "hasAttestation": true
                }}),
                _ => json!({"stop": {"code": "failed", "detail": "unexpected op"}}),
            }
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let own = "0x1111111111111111111111111111111111111111";
        let dest = "0x2222222222222222222222222222222222222222";
        let zero = "0x0000000000000000000000000000000000000000";

        // Refused before the sender hears of them.
        for to in ["not-an-address", zero, "0x22222222222222222222222222222222222222"] {
            assert!(client.send_arc_usdc(key, to, 1_000_000).await.is_err());
            assert!(client.circle_gateway_estimate(own, to, 1_000_000).await.is_err());
            assert!(client.circle_gateway_transfer(key, to, 1_000_000, 250_000).await.is_err());
        }
        assert!(client.send_arc_usdc(key, dest, 0).await.is_err());
        assert!(client.circle_gateway_deposit(key, 0).await.is_err());
        assert!(client.circle_gateway_estimate(own, dest, 0).await.is_err());
        for fee in [249_999, 50_000_001] {
            assert!(client.circle_gateway_transfer(key, dest, 1_000_000, fee).await.is_err());
        }
        for id in ["", "tr/1", &"a".repeat(129), "tr 1"] {
            assert!(client.circle_gateway_status(id).await.is_err());
        }
        assert!(seen.lock().unwrap().is_empty());

        let padded = format!("  {dest}\n");
        let arc = client.send_arc_usdc(key, &padded, 2_500_000).await.unwrap();
        assert_eq!((arc.block_number, arc.amount.as_str()), (None, "2500000"));
        client.circle_gateway_deposit(key, 3_000_000).await.unwrap();
        let quote = client.circle_gateway_estimate(own, &padded, 5_000_000).await.unwrap();
        assert_eq!((quote.total_fee_micros, quote.forwarding_fee_usdc), (10_000, None));
        let bridge = client
            .circle_gateway_transfer(key, &padded, 5_000_000, 250_000)
            .await
            .unwrap();
        assert_eq!(bridge.transfer_id.as_deref(), Some("tr_1"));
        let status = client.circle_gateway_status(" tr_1 ").await.unwrap();
        assert!(status.has_attestation);

        let seen = seen.lock().unwrap();
        let without_key = |req: &Value| {
            let mut req = req.clone();
            req.as_object_mut().unwrap().remove("key");
            req
        };
        assert_eq!(
            seen.iter().map(without_key).collect::<Vec<_>>(),
            vec![
                json!({"op": "arc_transfer", "to": dest, "amount": "2500000"}),
                json!({"op": "circle_gateway_deposit", "sourceDomain": 26, "amount": "3000000"}),
                json!({
                    "op": "circle_gateway_estimate", "sourceDomain": 26, "destinationDomain": 6,
                    "depositor": own, "recipient": dest, "amount": "5000000",
                    "maxFee": "1000000", "enableForwarder": true
                }),
                json!({
                    "op": "circle_gateway_transfer", "sourceDomain": 26, "destinationDomain": 6,
                    "recipient": dest, "amount": "5000000", "maxFee": "250000",
                    "enableForwarder": true, "executeMint": false
                }),
                json!({"op": "circle_gateway_status", "transferId": "tr_1"}),
            ]
        );
    }

    #[tokio::test]
    async fn cctp_burns_on_arc_and_mints_on_base_only_with_circles_finished_attestation() {
        let seen = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let seen_clone = Arc::clone(&seen);
        let addr = spawn_mock_sender_server(move |req, _stream| {
            seen_clone.lock().unwrap().push(req.clone());
            match req["op"].as_str().unwrap_or("") {
                "circle_cctp_burn" => json!({"ok": {
                    "burnTxHash": format!("0x{}", "ab".repeat(32)), "sourceDomain": 26,
                    "destinationDomain": 6, "recipient": req["recipient"], "amount": req["amount"]
                }}),
                "circle_cctp_attestation" => json!({"ok": {
                    "status": "complete", "message": "0x0102", "attestation": "0x0304"
                }}),
                "circle_cctp_mint" => json!({"ok": {
                    "mintTxHash": format!("0x{}", "cd".repeat(32)), "destinationDomain": 6
                }}),
                _ => json!({"stop": {"code": "failed", "detail": "unexpected op"}}),
            }
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let dest = "0x2222222222222222222222222222222222222222";
        let burn = format!("0x{}", "ab".repeat(32));
        let attested = |status: &str, message: Option<&str>, attestation: Option<&str>| {
            CircleCctpAttestation {
                status: status.to_string(),
                message: message.map(str::to_string),
                attestation: attestation.map(str::to_string),
                already_minted: None,
            }
        };

        // Refused before the sender hears of them.
        for to in ["not-an-address", "0x0000000000000000000000000000000000000000"] {
            assert!(client.circle_cctp_burn(key, to, 1_000_000, None).await.is_err());
        }
        assert!(client.circle_cctp_burn(key, dest, 0, None).await.is_err());
        for hash in ["", "0xabc", &format!("0x{}", "zz".repeat(32)), &"ab".repeat(33)] {
            assert!(client.circle_cctp_attestation(hash).await.is_err());
        }
        let mut already = attested("complete", Some("0x0102"), Some("0x0304"));
        already.already_minted = Some(true);
        assert!(already.is_already_minted());
        for unfinished in [
            attested("pending", None, None),
            attested("pending_confirmations", Some("0x0102"), Some("0x0304")),
            attested("complete", Some("0x"), Some("0x0304")),
            attested("complete", Some("0x0102"), None),
            attested("complete", Some("0102"), Some("0x0304")),
            already,
        ] {
            assert!(!unfinished.is_ready());
            assert!(client.circle_cctp_mint(key, &unfinished).await.is_err());
        }
        assert!(seen.lock().unwrap().is_empty());

        let receipt = client
            .circle_cctp_burn(key, &format!(" {dest}\n"), 50_000, Some(2))
            .await
            .unwrap();
        assert_eq!((receipt.burn_tx_hash.as_str(), receipt.amount.as_str()), (burn.as_str(), "50000"));
        let finished = client.circle_cctp_attestation(&format!(" {burn} ")).await.unwrap();
        assert!(finished.is_ready());
        assert!(attested("COMPLETE", Some("0x0102"), Some("0x0304")).is_ready());
        let mint = client.circle_cctp_mint(key, &finished).await.unwrap();
        assert_eq!(mint.destination_domain, 6);

        let seen = seen.lock().unwrap();
        assert_eq!(seen[0]["key"], key);
        assert_eq!(seen[2]["key"], key);
        let without_key = |req: &Value| {
            let mut req = req.clone();
            req.as_object_mut().unwrap().remove("key");
            req
        };
        assert_eq!(
            seen.iter().map(without_key).collect::<Vec<_>>(),
            vec![
                json!({
                    "op": "circle_cctp_burn", "sourceDomain": 26, "destinationDomain": 6,
                    "recipient": dest, "amount": "50000", "maxFee": "10000",
                    "minFinalityThreshold": 1000
                }),
                json!({"op": "circle_cctp_attestation", "sourceDomain": 26, "txHash": burn}),
                json!({
                    "op": "circle_cctp_mint", "destinationDomain": 6,
                    "message": "0x0102", "attestation": "0x0304"
                }),
            ]
        );
    }

    #[test]
    fn recommended_cctp_max_fee_scales_dynamically_and_stays_below_amount() {
        assert_eq!(recommended_cctp_max_fee(0, Some(2), true), 0);
        assert_eq!(recommended_cctp_max_fee(1, Some(2), true), 0);
        assert_eq!(recommended_cctp_max_fee(5_000_000, Some(2), false), 0);
        // Micro-burn ($0.005): clamped strictly below amount (4,999 < 5,000)
        assert_eq!(recommended_cctp_max_fee(5_000, Some(2), true), 4_999);
        // Small burn ($0.05): $0.01 floor (10,000)
        assert_eq!(recommended_cctp_max_fee(50_000, Some(2), true), 10_000);
        // $10,000 burn at 5 bps: 0.05% = $5.00, 2x safety buffer = $10.00 (exceeds old $0.10 cap!)
        assert_eq!(recommended_cctp_max_fee(10_000_000_000, Some(5), true), 10_000_000);
    }

    #[tokio::test]
    async fn surplus_payment_nonce_status_queries_sender_op() {
        let addr = spawn_mock_sender_server(|req, _stream| {
            if req["op"] == "surplus_payment_nonce_status" {
                json!({"ok": {"settled": true, "scheme": req["scheme"]}})
            } else {
                json!({"stop": {"code": "failed", "detail": "unexpected op"}})
            }
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let wallet = "0x1111111111111111111111111111111111111111";
        let status = client
            .surplus_payment_nonce_status(wallet, "upto", "424242")
            .await
            .unwrap();
        assert!(status.settled);
        assert_eq!(status.scheme, "upto");
    }

    #[test]
    fn a_gateway_fee_cap_is_half_again_the_quote_within_the_macs_bounds() {
        assert_eq!(recommended_gateway_max_fee(0), 250_000);
        assert_eq!(recommended_gateway_max_fee(166_666), 250_000);
        assert_eq!(recommended_gateway_max_fee(1_000_000), 1_500_000);
        assert_eq!(recommended_gateway_max_fee(33_333_334), 50_000_000);
        assert_eq!(recommended_gateway_max_fee(u64::MAX / 2), 50_000_000);
        assert_eq!(recommended_gateway_max_fee(u64::MAX), 50_000_000);
    }

    #[tokio::test]
    async fn boundless_close_keeps_each_deposit_change_and_withdraw_reports_its_step() {
        let addr = spawn_mock_sender_server(move |req, stream| match req["op"].as_str().unwrap() {
            "close" => {
                assert_eq!(req["deposit"], json!({"channelId": "0x01"}));
                assert_eq!(req["model"], "qwen");
                write_wire_frame(stream, SENDER_FRAME_KEEP, b"null").unwrap();
                let (kind, _) = read_wire_frame(stream).unwrap().unwrap();
                assert_eq!(kind, SENDER_FRAME_KEPT);
                json!({"ok": {}})
            }
            "withdraw" => json!({"ok": {"step": "requested", "transaction": "0xdef"}}),
            _ => json!({"stop": {"code": "failed", "detail": "unexpected op"}}),
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let kept = Arc::new(StdMutex::new(Vec::<Vec<u8>>::new()));
        let kept_clone = Arc::clone(&kept);
        client
            .close_boundless_channel(key, json!({"channelId": "0x01"}), "qwen", move |deposit| {
                kept_clone.lock().unwrap().push(deposit.to_vec());
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(*kept.lock().unwrap(), vec![b"null".to_vec()]);
        let withdrawn = client
            .withdraw_boundless_channel(key, json!({"channelId": "0x01"}))
            .await
            .unwrap();
        assert_eq!(withdrawn.step, "requested");
    }

    fn usdc_entry(amount: &str, timeout: i64) -> Value {
        json!({
            "scheme": "exact",
            "network": "eip155:8453",
            "asset": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
            "amount": amount,
            "payTo": "0x3333333333333333333333333333333333333333",
            "maxTimeoutSeconds": timeout,
            "extra": {"name": "USD Coin", "version": "2"}
        })
    }

    fn terms_of(accepts: Value) -> Result<VeniceTopUpTerms, VeniceStop> {
        read_venice_top_up_terms(&serde_json::to_vec(&json!({ "accepts": accepts })).unwrap())
    }

    #[test]
    fn venice_terms_take_the_first_base_usdc_entry_and_check_it() {
        let other_chain = json!({"scheme": "exact", "network": "eip155:1", "asset": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "amount": "1"});
        let terms = terms_of(json!([other_chain, usdc_entry("5000000", 300), usdc_entry("1", 60)])).unwrap();
        assert_eq!(terms.least, 5_000_000);
        assert_eq!(terms.timeout, 300);
        assert_eq!(terms.pay_to, "0x3333333333333333333333333333333333333333");

        let not_usdc = |entry: Value| terms_of(json!([entry])).unwrap_err();
        let mut zero_pay_to = usdc_entry("5000000", 300);
        zero_pay_to["payTo"] = json!("0x0000000000000000000000000000000000000000");
        let mut renamed = usdc_entry("5000000", 300);
        renamed["extra"]["name"] = json!("USDC");
        let mut old_version = usdc_entry("5000000", 300);
        old_version["extra"]["version"] = json!("1");
        let mut number_amount = usdc_entry("5000000", 300);
        number_amount["amount"] = json!(5_000_000);
        for entry in [
            zero_pay_to,
            renamed,
            old_version,
            number_amount,
            usdc_entry("5000000", 29),
            usdc_entry("5000000", 86_401),
            usdc_entry("five", 300),
        ] {
            let stop = not_usdc(entry);
            assert_eq!((stop.kind, stop.sent), (VeniceStopKind::NotUsdc, true));
        }
        let none_on_base = terms_of(json!([other_chain])).unwrap_err();
        assert_eq!(none_on_base.kind, VeniceStopKind::NotUsdc);

        // An entry that is not an object, or no list at all, does not read.
        for body in [json!({"accepts": [usdc_entry("1", 60), 7]}), json!({"accepts": "x"}), json!([1])] {
            let stop = read_venice_top_up_terms(&serde_json::to_vec(&body).unwrap()).unwrap_err();
            assert_eq!((stop.kind, stop.sent), (VeniceStopKind::Failed, true));
        }
    }

    #[test]
    fn venice_transfer_signs_exactly_the_amount_in_the_macs_window_and_order() {
        let terms = terms_of(json!([usdc_entry("5000000", 300)])).unwrap();
        let now = 1_800_000_000;
        let transfer = VeniceTransfer::new(
            "0x1111111111111111111111111111111111111111",
            &terms,
            7_250_000,
            now,
            [0xab; 32],
        );
        assert_eq!(transfer.value, "7250000");
        assert_eq!(transfer.valid_after, (now - 600).to_string());
        assert_eq!(transfer.valid_before, (now + 300).to_string());

        let nonce = format!("0x{}", "ab".repeat(32));
        let message = format!(
            r#"{{"from":"0x1111111111111111111111111111111111111111","to":"0x3333333333333333333333333333333333333333","value":"7250000","validAfter":"1799999400","validBefore":"1800000300","nonce":"{nonce}"}}"#
        );
        let typed = format!(
            r#"{{"types":{{"EIP712Domain":[{{"name":"name","type":"string"}},{{"name":"version","type":"string"}},{{"name":"chainId","type":"uint256"}},{{"name":"verifyingContract","type":"address"}}],"TransferWithAuthorization":[{{"name":"from","type":"address"}},{{"name":"to","type":"address"}},{{"name":"value","type":"uint256"}},{{"name":"validAfter","type":"uint256"}},{{"name":"validBefore","type":"uint256"}},{{"name":"nonce","type":"bytes32"}}]}},"primaryType":"TransferWithAuthorization","domain":{{"name":"USD Coin","version":"2","chainId":8453,"verifyingContract":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}},"message":{message}}}"#
        );
        assert_eq!(transfer.typed_data(&terms), typed);

        let header = BASE64.decode(transfer.payment_header("0xsig")).unwrap();
        let payment = format!(
            r#"{{"x402Version":2,"scheme":"exact","network":"base","payload":{{"signature":"0xsig","authorization":{message}}}}}"#
        );
        assert_eq!(String::from_utf8(header).unwrap(), payment);
    }

    #[test]
    fn venice_sign_in_header_keeps_the_fields_in_venices_order() {
        let header = venice_sign_in_header("0xA", "https://u", "n", "i", "e", "0xs");
        let raw = String::from_utf8(BASE64.decode(header).unwrap()).unwrap();
        assert_eq!(
            raw,
            r#"{"domain":"api.venice.ai","address":"0xA","statement":"Sign in to Venice AI","uri":"https://u","version":"1","nonce":"n","issuedAt":"i","expirationTime":"e","chainId":"eip155:8453","type":"eip191","signature":"0xs"}"#
        );
    }

    #[tokio::test]
    async fn venice_sign_in_is_for_one_address_for_five_minutes_with_a_fresh_16_byte_nonce() {
        let signed = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let seen = Arc::clone(&signed);
        let refuse = Arc::new(StdMutex::new(false));
        let refusing = Arc::clone(&refuse);
        let addr = spawn_mock_sender_server(move |req, _| {
            seen.lock().unwrap().push(req.clone());
            if *refusing.lock().unwrap() {
                json!({"stop": {"code": "failed", "detail": "no"}})
            } else {
                json!({"ok": {"signature": "0xsig"}})
            }
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let wallet = "0x1111111111111111111111111111111111111111";
        let url = "https://api.venice.ai/api/v1/chat/completions";

        let read = |header: String| -> Value {
            serde_json::from_slice(&BASE64.decode(header).unwrap()).unwrap()
        };
        let first = read(client.venice_sign_in(key, wallet, url).await.unwrap());
        let second = read(client.venice_sign_in(key, wallet, url).await.unwrap());
        for fields in [&first, &second] {
            let nonce = fields["nonce"].as_str().unwrap();
            assert_eq!(hex::decode(nonce).unwrap().len(), 16);
            let time = |field: &str| {
                chrono::DateTime::parse_from_rfc3339(fields[field].as_str().unwrap()).unwrap()
            };
            assert_eq!(time("expirationTime") - time("issuedAt"), ChronoDuration::seconds(300));
            assert_eq!(fields["uri"], url);
            assert_eq!(fields["address"], wallet);
            assert_eq!(fields["signature"], "0xsig");
        }
        assert_ne!(first["nonce"], second["nonce"]);

        // The helper signed Venice's sign-in message for exactly these fields, and nothing else.
        let requests = signed.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["op"], "venice_sign");
        let message = venice_sign_in_message(
            wallet,
            url,
            first["nonce"].as_str().unwrap(),
            first["issuedAt"].as_str().unwrap(),
            first["expirationTime"].as_str().unwrap(),
        );
        assert_eq!(requests[0]["message"], message);

        // A sign-in the helper does not sign stops the request before it goes.
        *refuse.lock().unwrap() = true;
        let stop = client.venice_sign_in(key, wallet, url).await.unwrap_err();
        assert_eq!((stop.kind, stop.sent), (VeniceStopKind::Signing, false));
    }

    #[test]
    fn venice_top_up_answer_counts_only_200_as_taken() {
        let taken = br#"{"data":{"amountCredited":5,"newBalance":12.5}}"#;
        assert_eq!(
            read_venice_top_up_answer(200, taken).unwrap(),
            VeniceTopUp { credited: 5.0, balance: 12.5 }
        );
        for status in [400, 401, 402] {
            let stop = read_venice_top_up_answer(status, b"{}").unwrap_err();
            assert_eq!((stop.kind, stop.sent), (VeniceStopKind::PaymentRefused, true));
        }
        for (status, body) in [(500, &b"{}"[..]), (201, taken), (200, br#"{"data":{"newBalance":1}}"#)] {
            let stop = read_venice_top_up_answer(status, body).unwrap_err();
            assert_eq!((stop.kind, stop.sent), (VeniceStopKind::Failed, true));
        }
    }

    #[test]
    fn venice_answers_map_to_the_macs_stops() {
        let cases: [(u16, &[u8], bool, VeniceStopKind); 9] = [
            (401, b"{}", true, VeniceStopKind::SignIn),
            (401, b"{}", false, VeniceStopKind::Failed),
            (402, br#"{"authOptions":[]}"#, true, VeniceStopKind::SignIn),
            (402, br#"{"error":{"code":"API_KEY_USD_SPEND_LIMIT_EXCEEDED"}}"#, true, VeniceStopKind::SpendLimit),
            (402, b"{}", true, VeniceStopKind::NoBalance),
            (403, b"<!DOCTYPE html><title>Just a moment</title>", true, VeniceStopKind::TorExitBlocked),
            (403, br#"{"code":"x"}"#, true, VeniceStopKind::Refused),
            (429, br#"{"code":"MODEL_OVERLOADED"}"#, true, VeniceStopKind::Busy),
            (522, b"", true, VeniceStopKind::TorExitBlocked),
        ];
        for (status, body, wallet, kind) in cases {
            let stop = VeniceStop::answered(status, body, wallet);
            assert_eq!((stop.kind, stop.sent), (kind, true), "status {status}");
        }
    }

    fn venice_stream(frames: &[(u8, Vec<u8>)]) -> Scripted {
        let mut input = Vec::new();
        for (kind, payload) in frames {
            write_wire_frame(&mut input, *kind, payload).unwrap();
        }
        Scripted {
            input: io::Cursor::new(input),
            written: Vec::new(),
        }
    }

    /// One Venice request through a client whose connection reads `frames`,
    /// as a sender would send them, read whole.
    async fn carried(frames: Vec<(u8, Vec<u8>)>) -> Result<(u16, Vec<u8>), VeniceStop> {
        let client = SenderSidecarClient::with_opener(Arc::new(move || {
            Ok(PayConnection {
                stream: Box::new(venice_stream(&frames)),
                hang_up: Box::new(|| {}),
            })
        }));
        let url = format!("{VENICE_API}models");
        client
            .venice_whole(&"a".repeat(64), "GET", &url, BTreeMap::new(), None)
            .await
    }

    #[tokio::test]
    async fn venice_stops_are_unsent_only_when_the_request_cannot_have_left() {
        let turn = (SENDER_FRAME_TURN, Vec::new());
        let head = (SENDER_FRAME_HEAD, br#"{"status":402,"headers":{}}"#.to_vec());
        let stop = |code: &str| (SENDER_FRAME_ANSWER, format!(r#"{{"stop":{{"code":"{code}","detail":"d"}}}}"#).into_bytes());
        let ok = (SENDER_FRAME_ANSWER, br#"{"ok":{}}"#.to_vec());

        let whole = vec![turn.clone(), head.clone(), (SENDER_FRAME_PIECE, b"{\"a\"".to_vec()), (SENDER_FRAME_PIECE, b":1}".to_vec()), ok.clone()];
        assert_eq!(carried(whole).await.unwrap(), (402, b"{\"a\":1}".to_vec()));

        type Frames = Vec<(u8, Vec<u8>)>;
        let cases: [(Frames, bool); 6] = [
            (vec![], false),
            (vec![turn.clone(), stop("tor_down")], false),
            (vec![turn.clone(), stop("failed")], true),
            (vec![turn.clone()], true),
            (vec![turn.clone(), head.clone(), stop("tor_down")], true),
            (vec![turn.clone(), head.clone(), (SENDER_FRAME_PIECE, b"x".to_vec())], true),
        ];
        for (frames, sent) in cases {
            let failure = carried(frames).await.unwrap_err();
            assert_eq!((failure.kind, failure.sent), (VeniceStopKind::Unreachable, sent));
        }

        // No connection: nothing was sent.
        let unopened = SenderSidecarClient::with_opener(Arc::new(|| {
            Err(helper_unreachable("nothing listens".to_string()))
        }));
        let url = format!("{VENICE_API}models");
        let failure = unopened
            .venice_whole(&"a".repeat(64), "GET", &url, BTreeMap::new(), None)
            .await
            .unwrap_err();
        assert_eq!((failure.kind, failure.sent), (VeniceStopKind::Unreachable, false));

        let mut big = vec![turn, head];
        big.extend((0..17).map(|_| (SENDER_FRAME_PIECE, vec![b' '; 64 * 1024])));
        let failure = carried(big).await.unwrap_err();
        assert_eq!((failure.kind, failure.sent), (VeniceStopKind::Failed, true));
    }

    /// A Venice answer stopped before or after Venice begins answering hangs
    /// up its connection at once, so the sender stops carrying it.
    #[tokio::test]
    async fn a_stopped_venice_answer_hangs_up_its_connection() {
        use std::sync::mpsc;
        use tokio::sync::oneshot;

        // A sender that takes each request, sends a head and a piece when
        // `headed`, then tells when the connection closes from this side.
        fn holding_sender(headed: bool) -> (SocketAddr, oneshot::Receiver<()>, mpsc::Receiver<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let (asked, asked_rx) = oneshot::channel();
            let (closed, closed_rx) = mpsc::channel();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                read_wire_frame(&mut stream).unwrap().unwrap();
                if headed {
                    let head = br#"{"status":200,"headers":{}}"#;
                    write_wire_frame(&mut stream, SENDER_FRAME_HEAD, head).unwrap();
                    write_wire_frame(&mut stream, SENDER_FRAME_PIECE, b"data: {}\n\n").unwrap();
                }
                let _ = asked.send(());
                let mut rest = [0u8; 64];
                while matches!(stream.read(&mut rest), Ok(n) if n > 0) {}
                let _ = closed.send(());
            });
            (addr, asked_rx, closed_rx)
        }
        async fn ask(client: &SenderSidecarClient) -> Result<VeniceAnswer, VeniceStop> {
            let url = format!("{VENICE_API}chat/completions");
            let headers = BTreeMap::from([("content-type", "application/json".to_string())]);
            client
                .venice_stream(&"a".repeat(64), "POST", &url, headers, Some(b"{}"))
                .await
        }
        let hung_up = |closed: mpsc::Receiver<()>| closed.recv_timeout(Duration::from_secs(5)).is_ok();

        // Stopped while the answer comes.
        let (addr, asked, closed) = holding_sender(true);
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let mut answer = ask(&client).await.unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.piece().await.unwrap(), Some(b"data: {}\n\n".to_vec()));
        asked.await.unwrap();
        drop(answer);
        assert!(hung_up(closed));

        // Stopped before Venice answers.
        let (addr, asked, closed) = holding_sender(false);
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        tokio::select! {
            _ = ask(&client) => panic!("the sender sent no head"),
            _ = asked => {}
        }
        assert!(hung_up(closed));
    }

    #[tokio::test]
    async fn venice_top_up_reads_terms_then_signs_once_and_pays_with_the_header_alone() {
        let requests = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let seen = Arc::clone(&requests);
        let terms_status = Arc::new(StdMutex::new(402u16));
        let terms_status_seen = Arc::clone(&terms_status);
        let addr = spawn_mock_sender_server(move |req, stream| {
            seen.lock().unwrap().push(req.clone());
            match req["op"].as_str().unwrap() {
                "venice" => {
                    let paying = req["headers"].get("payment-signature").is_some();
                    let (status, body) = if paying {
                        (200, json!({"data": {"amountCredited": 5, "newBalance": 9.5}}))
                    } else {
                        let status = *terms_status_seen.lock().unwrap();
                        (status, json!({"x402Version": 2, "accepts": [usdc_entry("5000000", 300)]}))
                    };
                    let head = json!({"status": status, "headers": {}});
                    write_wire_frame(stream, SENDER_FRAME_HEAD, head.to_string().as_bytes()).unwrap();
                    write_wire_frame(stream, SENDER_FRAME_PIECE, body.to_string().as_bytes()).unwrap();
                    json!({"ok": {}})
                }
                "venice_typed" => json!({"ok": {"signature": "0xsig"}}),
                _ => json!({"stop": {"code": "failed", "detail": "unexpected op"}}),
            }
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let wallet = "0x1111111111111111111111111111111111111111";
        let identity = "a".repeat(64);

        let below = client.add_venice_credit(key, wallet, 4_999_999, &identity).await.unwrap_err();
        assert_eq!((below.kind, below.sent), (VeniceStopKind::BelowLeast, false));
        assert_eq!(requests.lock().unwrap().len(), 1, "only the bare terms request went");

        requests.lock().unwrap().clear();
        let taken = client.add_venice_credit(key, wallet, 5_000_000, &identity).await.unwrap();
        assert_eq!(taken, VeniceTopUp { credited: 5.0, balance: 9.5 });
        let sent = requests.lock().unwrap().clone();
        let ops: Vec<&str> = sent.iter().map(|r| r["op"].as_str().unwrap()).collect();
        assert_eq!(ops, ["venice", "venice_typed", "venice"]);
        assert_eq!(sent[0]["headers"], json!({}));
        assert_eq!(sent[0]["body"], Value::Null);
        assert_eq!(sent[0]["identity"], sent[2]["identity"]);
        let typed: Value = serde_json::from_str(sent[1]["typed"].as_str().unwrap()).unwrap();
        assert_eq!(typed["message"]["value"], "5000000");
        let pay_headers = sent[2]["headers"].as_object().unwrap();
        assert_eq!(pay_headers.keys().collect::<Vec<_>>(), ["payment-signature"]);
        assert_eq!(sent[2]["body"], Value::Null);
        assert_eq!(sent[2]["method"], "POST");

        // Terms that do not come as a 402 stop before anything is signed, as not sent.
        *terms_status.lock().unwrap() = 200;
        requests.lock().unwrap().clear();
        let refused = client.add_venice_credit(key, wallet, 5_000_000, &identity).await.unwrap_err();
        assert_eq!((refused.kind, refused.sent), (VeniceStopKind::Failed, false));
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn surplus_permit2_status_reads_eth_balance_wei_and_saturates_infinite_allowance() {
        let addr = "0x1111111111111111111111111111111111111111";
        // u128::MAX from cloak-sender plus canonical ethBalanceWei field
        let status = parse_surplus_permit2_status_json(
            addr,
            &json!({
                "usdcBalance": "12500000",
                "ethBalanceWei": "50000000000000",
                "permit2Allowance": u128::MAX.to_string(),
                "hasMinimumGas": true
            }),
        );
        assert_eq!(status.usdc_balance_micro_usd, 12_500_000);
        assert_eq!(status.eth_balance_wei, "50000000000000");
        assert_eq!(status.allowance_micro_usd, u64::MAX);
        assert!(status.has_gas_for_approval);
        assert!(status.upto_ready);

        // Full EVM uint256::MAX string must also saturate to u64::MAX instead of zeroing!
        let uint256_max = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
        let infinite = parse_surplus_permit2_status_json(
            addr,
            &json!({
                "usdcBalance": "0",
                "ethBalanceWei": "0",
                "permit2Allowance": uint256_max
            }),
        );
        assert_eq!(infinite.allowance_micro_usd, u64::MAX);
        assert!(infinite.upto_ready);
        assert!(!infinite.has_gas_for_approval);
    }
}
