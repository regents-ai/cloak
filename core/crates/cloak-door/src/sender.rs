use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
#[cfg(unix)]
use cloak_core::make_owner_only_dir;
use cloak_core::{
    BridgeAsset, BridgeExecutionKind, CrossRailBridgePolicy, ProcessJobObject,
    RelayBasePermitPayload, RelayBridgeQuote, RelayDepositReceipt, RelayIntentStatus,
    RelayPermitReceipt, SecurityProfile, SpendPolicy, is_valid_evm_address,
    is_valid_relay_request_id,
};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::DoorFailure;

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

const SENDER_IO_TIMEOUT: Duration = Duration::from_secs(180);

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
                format!("Expected turn frame 'Y', received 0x{other:02x}."),
            ));
        }
        Ok(None) | Err(_) => {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "sender_no_turn",
                "cloak-sender closed before granting a turn.",
            ));
        }
    }

    write_wire_frame(stream, SENDER_FRAME_REQUEST, request_payload).map_err(|e| {
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "sender_io_error",
            format!("Failed writing request to cloak-sender: {e}"),
        )
    })?;

    loop {
        let Some((kind, payload)) = read_wire_frame(stream).map_err(|e| {
            DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "sender_io_error",
                format!("Failed reading frame from cloak-sender: {e}"),
            )
        })?
        else {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "sender_closed",
                "cloak-sender closed before answering.",
            ));
        };

        match kind {
            SENDER_FRAME_KEEP => {
                on_keep(&payload).map_err(|detail| {
                    DoorFailure::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "deposit_persist_failed",
                        format!("Refused to continue before saving deposit state: {detail}"),
                    )
                })?;
                write_wire_frame(stream, SENDER_FRAME_KEPT, &[]).map_err(|e| {
                    DoorFailure::new(
                        StatusCode::BAD_GATEWAY,
                        "sender_io_error",
                        format!("Failed acknowledging saved deposit state: {e}"),
                    )
                })?;
            }
            SENDER_FRAME_ANSWER => return Ok(payload),
            other => {
                return Err(DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "sender_protocol_error",
                    format!("cloak-sender sent unexpected frame 0x{other:02x}."),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArcTransferReceipt {
    pub tx_hash: String,
    pub block_number: u64,
    pub from: String,
    pub to: String,
    pub amount: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayDepositReceipt {
    pub deposit_tx_hash: String,
    pub source_domain: u32,
    pub amount: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayEstimate {
    #[serde(rename = "baseFeeUSDC")]
    pub base_fee_usdc: String,
    #[serde(rename = "forwardingFeeUSDC")]
    pub forwarding_fee_usdc: String,
    #[serde(rename = "totalFeeUSDC")]
    pub total_fee_usdc: String,
    pub total_fee_micros: u64,
    pub max_block_height: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayTransferReceipt {
    pub transfer_id: String,
    #[serde(rename = "totalFeeUSDC")]
    pub total_fee_usdc: String,
    pub mint_tx_hash: Option<String>,
    pub source_domain: u32,
    pub destination_domain: u32,
    pub amount: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircleGatewayStatus {
    pub transfer_id: String,
    pub status: String,
    pub mint_tx_hash: Option<String>,
    pub has_attestation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundlessWithdrawReceipt {
    pub step: String,
    pub transaction: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceWalletBalance {
    pub balance_usd: f64,
    pub can_consume: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceTopUpReceipt {
    pub amount_micro_usd: u64,
    pub new_balance_usd: Option<f64>,
}

type VeniceProxyResponse = (u16, serde_json::Map<String, Value>, Vec<u8>);

/// Executes a streaming Venice HTTP proxy call (`Y` → `R` → `L` → `P`* → `A`).
fn exchange_sender_venice_frames<S>(
    stream: &mut S,
    request_payload: &[u8],
) -> Result<VeniceProxyResponse, DoorFailure>
where
    S: Read + Write,
{
    match read_wire_frame(stream) {
        Ok(Some((SENDER_FRAME_TURN, _))) => {}
        _ => {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "sender_no_turn",
                "cloak-sender closed before granting a turn.",
            ));
        }
    }
    write_wire_frame(stream, SENDER_FRAME_REQUEST, request_payload).map_err(|e| {
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "sender_io_error",
            format!("Failed writing Venice request to cloak-sender: {e}"),
        )
    })?;

    let mut status_code: Option<u16> = None;
    let mut headers = serde_json::Map::new();
    let mut body = Vec::new();

    loop {
        let Some((kind, payload)) = read_wire_frame(stream).map_err(|e| {
            DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "sender_io_error",
                format!("Failed reading Venice frame from cloak-sender: {e}"),
            )
        })?
        else {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "sender_closed",
                "cloak-sender closed before answering.",
            ));
        };
        match kind {
            SENDER_FRAME_HEAD => {
                let head: Value = serde_json::from_slice(&payload)
                    .map_err(|_| DoorFailure::invalid_upstream())?;
                status_code = head
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|s| u16::try_from(s).ok());
                if let Some(map) = head.get("headers").and_then(Value::as_object) {
                    headers = map.clone();
                }
            }
            SENDER_FRAME_PIECE => {
                if body.len().saturating_add(payload.len()) > SENDER_MAX_FRAME_BYTES {
                    return Err(DoorFailure::invalid_upstream());
                }
                body.extend_from_slice(&payload);
            }
            SENDER_FRAME_ANSWER => {
                let val: Value = serde_json::from_slice(&payload)
                    .map_err(|_| DoorFailure::invalid_upstream())?;
                if let Some(stop) = val.get("stop") {
                    let code = stop.get("code").and_then(Value::as_str).unwrap_or("failed");
                    let detail = stop
                        .get("detail")
                        .and_then(Value::as_str)
                        .unwrap_or("Venice proxy request failed.")
                        .to_string();
                    return Err(map_sender_stop(code, detail));
                }
                let code = status_code.ok_or_else(DoorFailure::invalid_upstream)?;
                return Ok((code, headers, body));
            }
            other => {
                return Err(DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "sender_protocol_error",
                    format!("cloak-sender sent unexpected Venice frame 0x{other:02x}."),
                ));
            }
        }
    }
}

#[derive(Debug, Clone)]
enum SenderEndpoint {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(PathBuf),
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
/// Speaks the exact `Y`/`R`/`S`/`K`/`L`/`P`/`A` protocol over loopback TCP (`--tcp 127.0.0.1:0`
/// on Windows) or an owner-only Unix domain socket (`--unix <path>` on Unix).
pub struct SenderSidecarClient {
    endpoint: SenderEndpoint,
    _managed: Mutex<Option<ManagedSenderProcess>>,
}

impl SenderSidecarClient {
    /// Connects to an already-running loopback TCP `cloak-sender` listener.
    /// Rejects non-loopback addresses fail-closed.
    pub fn connect_tcp(addr: SocketAddr) -> Result<Self, DoorFailure> {
        if !addr.ip().is_loopback() {
            return Err(DoorFailure::invalid(
                "Refusing non-loopback cloak-sender TCP endpoint.",
            ));
        }
        Ok(Self {
            endpoint: SenderEndpoint::Tcp(addr),
            _managed: Mutex::new(None),
        })
    }

    /// Spawns a supervised `cloak-sender` child process (`--tcp 127.0.0.1:0 [--socks ...]` on
    /// Windows, `--unix <socket>` on Unix) and waits for its `ready` line before returning.
    pub fn spawn(
        sidecar_path: &Path,
        tor_socks: Option<SocketAddr>,
        data_dir: &Path,
    ) -> Result<Self, DoorFailure> {
        if let Some(addr) = tor_socks
            && !addr.ip().is_loopback()
        {
            return Err(DoorFailure::invalid(
                "Refusing non-loopback Tor SOCKS5 address for cloak-sender.",
            ));
        }

        #[cfg(windows)]
        {
            let _ = data_dir;
            let mut cmd = Command::new(sidecar_path);
            cmd.args(["--tcp", "127.0.0.1:0"]);
            if let Some(socks) = tor_socks {
                cmd.args(["--socks", &socks.to_string()]);
            }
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
                    format!("Could not start cloak-sender: {e}"),
                )
            })?;
            let job = ProcessJobObject::attach_pid(child.id()).ok();
            let stdin_keepalive = child.stdin.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    "cloak-sender stdin pipe unavailable.",
                )
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    "cloak-sender stdout pipe unavailable.",
                )
            })?;

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let n = reader.read_line(&mut line).map_err(|e| {
                let _ = child.kill();
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    format!("Failed waiting for cloak-sender ready signal: {e}"),
                )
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
                    "cloak-sender did not announce a valid loopback TCP port.",
                )
            })?;
            if !addr.ip().is_loopback() {
                let _ = child.kill();
                return Err(DoorFailure::invalid(
                    "cloak-sender announced a non-loopback address.",
                ));
            }

            Ok(Self {
                endpoint: SenderEndpoint::Tcp(addr),
                _managed: Mutex::new(Some(ManagedSenderProcess {
                    child,
                    _stdin_keepalive: stdin_keepalive,
                    job,
                })),
            })
        }

        #[cfg(unix)]
        {
            let _ = tor_socks;
            let run_dir = data_dir.join("run");
            make_owner_only_dir(&run_dir).map_err(|e| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    format!("Could not create owner-only sender socket directory: {e}"),
                )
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

            let mut child = cmd.spawn().map_err(|e| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_spawn_failed",
                    format!("Could not start cloak-sender: {e}"),
                )
            })?;
            let job = ProcessJobObject::attach_pid(child.id()).ok();
            let stdin_keepalive = child.stdin.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    "cloak-sender stdin pipe unavailable.",
                )
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sender_io_error",
                    "cloak-sender stdout pipe unavailable.",
                )
            })?;

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let n = reader.read_line(&mut line).map_err(|e| {
                let _ = child.kill();
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    format!("Failed waiting for cloak-sender ready signal: {e}"),
                )
            })?;
            if n == 0 || !line.trim().starts_with("ready") {
                let _ = child.kill();
                return Err(DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sender_boot_failed",
                    "cloak-sender exited before announcing ready.",
                ));
            }

            Ok(Self {
                endpoint: SenderEndpoint::Unix(sock_path.clone()),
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
        let endpoint = self.endpoint.clone();
        let req_bytes = serde_json::to_vec(&request)
            .map_err(|_| DoorFailure::invalid("Failed to serialize cloak-sender request."))?;

        let raw_answer = tokio::task::spawn_blocking(move || match endpoint {
            SenderEndpoint::Tcp(addr) => {
                let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
                    .map_err(|e| {
                        DoorFailure::new(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "sender_unreachable",
                            format!("Could not connect to cloak-sender on {addr}: {e}"),
                        )
                    })?;
                let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
                exchange_sender_frames(&mut stream, &req_bytes, on_keep)
            }
            #[cfg(unix)]
            SenderEndpoint::Unix(path) => {
                use std::os::unix::net::UnixStream;
                let mut stream = UnixStream::connect(&path).map_err(|e| {
                    DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "sender_unreachable",
                        format!("Could not connect to cloak-sender socket: {e}"),
                    )
                })?;
                let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
                exchange_sender_frames(&mut stream, &req_bytes, on_keep)
            }
        })
        .await
        .map_err(|_| {
            DoorFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "sender_task_failed",
                "cloak-sender worker task failed.",
            )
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

    /// Sends a live Boundless Tempo MPP `/v1/chat/completions` turn (`op: "send"`),
    /// invoking `on_deposit_keep` whenever `cloak-sender` emits an `S` frame before sending `K`.
    pub async fn boundless_chat_completion<F>(
        &self,
        private_key_hex: &str,
        deposit: Option<Value>,
        openai_body: &[u8],
        identity: Option<&str>,
        attribute_cloak: bool,
        on_deposit_keep: F,
    ) -> Result<Vec<u8>, DoorFailure>
    where
        F: FnMut(&[u8]) -> Result<(), String> + Send + 'static,
    {
        let normalized_key = normalize_b256_hex(private_key_hex)?;
        let body_str = std::str::from_utf8(openai_body)
            .map_err(|_| DoorFailure::invalid("Chat request body must be valid UTF-8 JSON."))?;
        let tor_identity = match identity {
            Some(id) if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) => {
                id.to_string()
            }
            _ => fresh_64_hex_identity(),
        };

        let ok = self
            .call_op(
                json!({
                    "op": "send",
                    "key": normalized_key,
                    "deposit": deposit,
                    "body": body_str,
                    "identity": tor_identity,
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
        ensure_valid_address(user, "origin wallet address")?;
        ensure_valid_address(recipient, "recipient wallet address")?;
        if amount_atomic.trim().is_empty()
            || !amount_atomic.bytes().all(|b| b.is_ascii_digit())
            || amount_atomic.bytes().all(|b| b == b'0')
        {
            return Err(DoorFailure::invalid("Bridge amount must be a positive integer."));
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
            return Err(DoorFailure::invalid("Invalid Relay requestId."));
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
        ensure_valid_address(deposit_address, "Relay deposit address")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Bridge amount must be greater than zero."));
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
        ensure_valid_address(deposit_address, "Relay deposit address")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Bridge amount must be greater than zero."));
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
            return Err(DoorFailure::invalid("Invalid Relay requestId."));
        }
        ensure_valid_address(&permit.to, "Relay permit recipient")?;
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
                    .ok_or_else(|| DoorFailure::invalid("Missing Relay deposit address."))?;
                let receipt = self
                    .execute_arc_deposit(private_key_hex, dep, amount_micros)
                    .await?;
                Ok(ValidatedBridgeExecution::Deposit(receipt))
            }
            (BridgeAsset::TempoUsdce, BridgeExecutionKind::DepositAddress) => {
                let dep = quote
                    .deposit_address
                    .as_deref()
                    .ok_or_else(|| DoorFailure::invalid("Missing Relay deposit address."))?;
                let receipt = self
                    .execute_tempo_deposit(private_key_hex, dep, amount_micros)
                    .await?;
                Ok(ValidatedBridgeExecution::Deposit(receipt))
            }
            (BridgeAsset::BaseUsdc, BridgeExecutionKind::BaseEip3009Permit) => {
                let permit = quote
                    .base_permit
                    .as_ref()
                    .ok_or_else(|| DoorFailure::invalid("Missing Relay EIP-3009 permit payload."))?;
                let receipt = self
                    .execute_base_permit(private_key_hex, &quote.request_id, permit)
                    .await?;
                Ok(ValidatedBridgeExecution::Permit(receipt))
            }
            (BridgeAsset::EthereumEth, BridgeExecutionKind::DepositAddress) => Err(DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "ethereum_origin_uses_zkapi_transfer",
                "Ethereum ETH origin deposits are sent from the zkAPI sealed funding wallet rather than cloak-sender.",
            )),
            _ => Err(DoorFailure::invalid("Mismatched bridge origin and execution kind.")),
        }
    }

    /// Cooperative Boundless Tempo MPP channel close (`op: "close"`, plan row 80).
    pub async fn close_boundless_channel(
        &self,
        private_key_hex: &str,
        deposit: Value,
        model: &str,
    ) -> Result<(), DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        let model = model.trim();
        if model.is_empty() {
            return Err(DoorFailure::invalid("Boundless model id is required to close channel."));
        }
        self.call_op(
            json!({
                "op": "close",
                "key": key,
                "deposit": deposit,
                "model": model,
            }),
            |_| Ok(()),
        )
        .await?;
        Ok(())
    }

    /// Unilateral Boundless Tempo channel request-close or post-grace withdraw (`op: "withdraw"`, plan row 80).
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

    /// Sends native Arc Mainnet USDC (`op: "arc_transfer"`, plan row 82).
    pub async fn send_arc_usdc(
        &self,
        private_key_hex: &str,
        to: &str,
        amount_micros: u64,
    ) -> Result<ArcTransferReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        ensure_valid_address(to, "Arc USDC recipient")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Transfer amount must be greater than zero."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "arc_transfer",
                    "key": key,
                    "to": to,
                    "amount": amount_micros.to_string(),
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Deposits USDC into Circle Gateway (`op: "circle_gateway_deposit"`, plan row 81).
    pub async fn circle_gateway_deposit(
        &self,
        private_key_hex: &str,
        source_domain: u32,
        amount_micros: u64,
    ) -> Result<CircleGatewayDepositReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Deposit amount must be greater than zero."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_deposit",
                    "key": key,
                    "sourceDomain": source_domain,
                    "amount": amount_micros.to_string(),
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Estimates a Circle Gateway transfer (`op: "circle_gateway_estimate"`, plan row 81).
    #[allow(clippy::too_many_arguments)]
    pub async fn circle_gateway_estimate(
        &self,
        source_domain: u32,
        destination_domain: u32,
        depositor: &str,
        recipient: &str,
        amount_micros: u64,
        max_fee_micros: u64,
        enable_forwarder: bool,
    ) -> Result<CircleGatewayEstimate, DoorFailure> {
        ensure_valid_address(depositor, "Circle Gateway depositor")?;
        ensure_valid_address(recipient, "Circle Gateway recipient")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Transfer amount must be greater than zero."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_estimate",
                    "sourceDomain": source_domain,
                    "destinationDomain": destination_domain,
                    "depositor": depositor,
                    "recipient": recipient,
                    "amount": amount_micros.to_string(),
                    "maxFee": max_fee_micros.to_string(),
                    "enableForwarder": enable_forwarder,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Executes a Circle Gateway burn-intent transfer (`op: "circle_gateway_transfer"`, plan row 81).
    #[allow(clippy::too_many_arguments)]
    pub async fn circle_gateway_transfer(
        &self,
        private_key_hex: &str,
        source_domain: u32,
        destination_domain: u32,
        recipient: &str,
        amount_micros: u64,
        max_fee_micros: u64,
        enable_forwarder: bool,
        execute_mint: bool,
    ) -> Result<CircleGatewayTransferReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        ensure_valid_address(recipient, "Circle Gateway recipient")?;
        if amount_micros == 0 {
            return Err(DoorFailure::invalid("Transfer amount must be greater than zero."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_transfer",
                    "key": key,
                    "sourceDomain": source_domain,
                    "destinationDomain": destination_domain,
                    "recipient": recipient,
                    "amount": amount_micros.to_string(),
                    "maxFee": max_fee_micros.to_string(),
                    "enableForwarder": enable_forwarder,
                    "executeMint": execute_mint,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Reads Circle Gateway transfer status (`op: "circle_gateway_status"`, plan row 81).
    pub async fn circle_gateway_status(
        &self,
        transfer_id: &str,
    ) -> Result<CircleGatewayStatus, DoorFailure> {
        let trimmed = transfer_id.trim();
        if trimmed.is_empty() {
            return Err(DoorFailure::invalid("Circle Gateway transfer id is required."));
        }
        let ok = self
            .call_op(
                json!({
                    "op": "circle_gateway_status",
                    "transferId": trimmed,
                }),
                |_| Ok(()),
            )
            .await?;
        serde_json::from_value(ok).map_err(|_| DoorFailure::invalid_upstream())
    }

    /// Proxies an HTTPS call to `https://api.venice.ai/api/v1/...` via `cloak-sender` (`op: "venice"`).
    pub async fn venice_proxy(
        &self,
        method: &str,
        url: &str,
        headers: serde_json::Map<String, Value>,
        body: Option<String>,
    ) -> Result<(u16, serde_json::Map<String, Value>, Vec<u8>), DoorFailure> {
        let endpoint = self.endpoint.clone();
        let req_bytes = serde_json::to_vec(&json!({
            "op": "venice",
            "identity": fresh_64_hex_identity(),
            "method": method,
            "url": url,
            "headers": headers,
            "body": body,
        }))
        .map_err(|_| DoorFailure::invalid("Failed to serialize Venice proxy request."))?;

        tokio::task::spawn_blocking(move || match endpoint {
            SenderEndpoint::Tcp(addr) => {
                let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
                    .map_err(|e| {
                        DoorFailure::new(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "sender_unreachable",
                            format!("Could not connect to cloak-sender on {addr}: {e}"),
                        )
                    })?;
                let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
                exchange_sender_venice_frames(&mut stream, &req_bytes)
            }
            #[cfg(unix)]
            SenderEndpoint::Unix(path) => {
                use std::os::unix::net::UnixStream;
                let mut stream = UnixStream::connect(&path).map_err(|e| {
                    DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "sender_unreachable",
                        format!("Could not connect to cloak-sender socket: {e}"),
                    )
                })?;
                let _ = stream.set_read_timeout(Some(SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(SENDER_IO_TIMEOUT));
                exchange_sender_venice_frames(&mut stream, &req_bytes)
            }
        })
        .await
        .map_err(|_| {
            DoorFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "sender_task_failed",
                "cloak-sender Venice proxy task failed.",
            )
        })?
    }

    /// Reads Venice Base-wallet credit balance (`GET /api/v1/x402/balance/{address}`, plan row 73).
    pub async fn read_venice_wallet_balance(
        &self,
        private_key_hex: &str,
        address: &str,
    ) -> Result<VeniceWalletBalance, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        ensure_valid_address(address, "Base wallet address")?;
        let url = format!("https://api.venice.ai/api/v1/x402/balance/{address}");
        let siwx = self.build_venice_siwx_header(&key, address, &url).await?;
        let mut headers = serde_json::Map::new();
        headers.insert("sign-in-with-x".to_string(), Value::String(siwx));
        let (status, _, body) = self.venice_proxy("GET", &url, headers, None).await?;
        if !(200..300).contains(&status) {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "venice_balance_failed",
                format!("Venice credit balance check returned HTTP {status}."),
            ));
        }
        let root: Value =
            serde_json::from_slice(&body).map_err(|_| DoorFailure::invalid_upstream())?;
        let data = root.get("data").unwrap_or(&root);
        let balance_usd = match data.get("balanceUsd") {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
            Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
            _ => 0.0,
        };
        let can_consume = data
            .get("canConsume")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(VeniceWalletBalance {
            balance_usd,
            can_consume,
        })
    }

    /// Tops up Venice credit from the Base USDC wallet via x402 (`POST /api/v1/x402/top-up`, plan row 77).
    pub async fn top_up_venice_credit(
        &self,
        private_key_hex: &str,
        address: &str,
        amount_micros: u64,
    ) -> Result<VeniceTopUpReceipt, DoorFailure> {
        let key = normalize_b256_hex(private_key_hex)?;
        ensure_valid_address(address, "Base wallet address")?;
        if amount_micros < 1_000_000 {
            return Err(DoorFailure::invalid("Minimum Venice top-up is $1.00."));
        }
        let url = "https://api.venice.ai/api/v1/x402/top-up";
        let amount_usd = format!("{:.2}", (amount_micros as f64) / 1_000_000.0);
        let req_body = json!({ "amountUsd": amount_usd }).to_string();

        // Step 1: request x402 payment requirements.
        let mut h1 = serde_json::Map::new();
        h1.insert(
            "content-type".to_string(),
            Value::String("application/json".to_string()),
        );
        let (status1, resp_headers1, resp_body1) = self
            .venice_proxy("POST", url, h1, Some(req_body.clone()))
            .await?;
        if status1 != 402 {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "venice_topup_unexpected_status",
                format!("Expected HTTP 402 payment terms from Venice, received HTTP {status1}."),
            ));
        }

        // Parse x402 requirements from PAYMENT-REQUIRED header (base64 JSON) or response body.
        let terms_val: Value = resp_headers1
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("payment-required"))
            .and_then(|(_, v)| v.as_str())
            .and_then(|b64| BASE64.decode(b64.trim()).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .or_else(|| serde_json::from_slice(&resp_body1).ok())
            .ok_or_else(DoorFailure::invalid_upstream)?;

        let accepts = terms_val
            .get("accepts")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(DoorFailure::invalid_upstream)?;
        let pay_to = accepts
            .get("payTo")
            .and_then(Value::as_str)
            .ok_or_else(DoorFailure::invalid_upstream)?;
        ensure_valid_address(pay_to, "Venice x402 payTo address")?;
        let quoted_amount = accepts
            .get("maxAmountRequired")
            .or_else(|| accepts.get("amount"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(DoorFailure::invalid_upstream)?;
        if quoted_amount != amount_micros {
            return Err(DoorFailure::invalid(format!(
                "Venice quoted {quoted_amount} micro-USDC, which does not match requested {amount_micros}."
            )));
        }

        let now_secs = Utc::now().timestamp().max(0) as u64;
        let valid_after = now_secs.saturating_sub(60);
        let valid_before = now_secs.saturating_add(300);
        let mut nonce_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce_hex = format!("0x{}", hex::encode(nonce_bytes));

        let typed = json!({
            "types": {
                "EIP712Domain": [
                    {"name": "name", "type": "string"},
                    {"name": "version", "type": "string"},
                    {"name": "chainId", "type": "uint256"},
                    {"name": "verifyingContract", "type": "address"}
                ],
                "TransferWithAuthorization": [
                    {"name": "from", "type": "address"},
                    {"name": "to", "type": "address"},
                    {"name": "value", "type": "uint256"},
                    {"name": "validAfter", "type": "uint256"},
                    {"name": "validBefore", "type": "uint256"},
                    {"name": "nonce", "type": "bytes32"}
                ]
            },
            "primaryType": "TransferWithAuthorization",
            "domain": {
                "name": "USD Coin",
                "version": "2",
                "chainId": 8453,
                "verifyingContract": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
            },
            "message": {
                "from": address,
                "to": pay_to,
                "value": amount_micros.to_string(),
                "validAfter": valid_after.to_string(),
                "validBefore": valid_before.to_string(),
                "nonce": nonce_hex,
            }
        });
        let signed_ok = self
            .call_op(
                json!({
                    "op": "venice_typed",
                    "key": key,
                    "typed": typed.to_string(),
                }),
                |_| Ok(()),
            )
            .await?;
        let signature = signed_ok
            .get("signature")
            .and_then(Value::as_str)
            .ok_or_else(DoorFailure::invalid_upstream)?;

        let payment_payload = json!({
            "x402Version": terms_val.get("x402Version").and_then(Value::as_u64).unwrap_or(2),
            "accepted": accepts,
            "payload": {
                "signature": signature,
                "authorization": {
                    "from": address,
                    "to": pay_to,
                    "value": amount_micros.to_string(),
                    "validAfter": valid_after.to_string(),
                    "validBefore": valid_before.to_string(),
                    "nonce": nonce_hex,
                }
            }
        });
        let payment_header = BASE64.encode(
            serde_json::to_vec(&payment_payload).map_err(|_| DoorFailure::invalid_upstream())?,
        );
        let mut h2 = serde_json::Map::new();
        h2.insert(
            "content-type".to_string(),
            Value::String("application/json".to_string()),
        );
        h2.insert(
            "payment-signature".to_string(),
            Value::String(payment_header),
        );
        let (status2, _, resp_body2) = self.venice_proxy("POST", url, h2, Some(req_body)).await?;
        if !(200..300).contains(&status2) {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "venice_topup_failed",
                format!("Venice top-up returned HTTP {status2}."),
            ));
        }
        let parsed: Value = serde_json::from_slice(&resp_body2).unwrap_or(Value::Null);
        let new_balance_usd = parsed
            .get("data")
            .and_then(|d| d.get("newBalance"))
            .and_then(|v| match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            });
        Ok(VeniceTopUpReceipt {
            amount_micro_usd: amount_micros,
            new_balance_usd,
        })
    }

    async fn build_venice_siwx_header(
        &self,
        normalized_key: &str,
        address: &str,
        uri: &str,
    ) -> Result<String, DoorFailure> {
        let mut nonce_bytes = [0u8; 16];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = hex::encode(nonce_bytes);
        let now = Utc::now();
        let issued_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
        let expiration_time =
            (now + ChronoDuration::seconds(300)).to_rfc3339_opts(SecondsFormat::Secs, true);
        let statement = "Sign in to Venice AI";
        let message = format!(
            "api.venice.ai wants you to sign in with your Ethereum account:\n{address}\n\n{statement}\n\nURI: {uri}\nVersion: 1\nChain ID: 8453\nNonce: {nonce}\nIssued At: {issued_at}\nExpiration Time: {expiration_time}"
        );
        let signed_ok = self
            .call_op(
                json!({
                    "op": "venice_sign",
                    "key": normalized_key,
                    "message": message,
                }),
                |_| Ok(()),
            )
            .await?;
        let signature = signed_ok
            .get("signature")
            .and_then(Value::as_str)
            .ok_or_else(DoorFailure::invalid_upstream)?;
        let header_obj = json!({
            "domain": "api.venice.ai",
            "address": address,
            "statement": statement,
            "uri": uri,
            "version": "1",
            "nonce": nonce,
            "issuedAt": issued_at,
            "expirationTime": expiration_time,
            "chainId": "eip155:8453",
            "type": "eip191",
            "signature": signature,
        });
        let raw = serde_json::to_vec(&header_obj).map_err(|_| DoorFailure::invalid_upstream())?;
        Ok(BASE64.encode(raw))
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
            .unwrap_or("cloak-sender request failed.")
            .to_string();
        return Err(map_sender_stop(code, detail));
    }
    Err(DoorFailure::invalid_upstream())
}

fn map_sender_stop(code: &str, detail: String) -> DoorFailure {
    match code {
        "no_funds" => DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "insufficient_funds", detail),
        "wallet_refused" => DoorFailure::new(StatusCode::UNAUTHORIZED, "wallet_refused", detail),
        "model_unavailable" => DoorFailure::new(StatusCode::NOT_FOUND, "model_unavailable", detail),
        "tor_down" => DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "tor_down", detail),
        "tor_exit_blocked" => {
            DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "tor_exit_blocked", detail)
        }
        _ => DoorFailure::new(StatusCode::BAD_GATEWAY, "sender_failed", detail),
    }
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
        return Err(DoorFailure::invalid(
            "Wallet private key must be a 32-byte hex value.",
        ));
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

fn fresh_64_hex_identity() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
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
                None,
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
    async fn funds_ops_validate_inputs_and_speak_expected_wire_protocol() {
        let seen_ops = Arc::new(StdMutex::new(Vec::<String>::new()));
        let seen_clone = Arc::clone(&seen_ops);
        let addr = spawn_mock_sender_server(move |req, _stream| {
            let op = req["op"].as_str().unwrap_or("").to_string();
            seen_clone.lock().unwrap().push(op.clone());
            match op.as_str() {
                "arc_transfer" => json!({"ok": {
                    "txHash": "0xabc", "blockNumber": 12,
                    "from": "0x1111111111111111111111111111111111111111",
                    "to": req["to"], "amount": req["amount"]
                }}),
                "close" => json!({"ok": {}}),
                "withdraw" => json!({"ok": {"step": "requested", "transaction": "0xdef"}}),
                "circle_gateway_estimate" => json!({"ok": {
                    "baseFeeUSDC": "0.01", "forwardingFeeUSDC": "0.00",
                    "totalFeeUSDC": "0.01", "totalFeeMicros": 10000, "maxBlockHeight": "999"
                }}),
                _ => json!({"stop": {"code": "failed", "detail": "unexpected op"}}),
            }
        });
        let client = SenderSidecarClient::connect_tcp(addr).unwrap();
        let key = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let dest = "0x2222222222222222222222222222222222222222";

        // Invalid recipient & zero amount fail before contacting sender.
        assert!(client.send_arc_usdc(key, "not-an-address", 1_000_000).await.is_err());
        assert!(client.send_arc_usdc(key, dest, 0).await.is_err());
        assert!(seen_ops.lock().unwrap().is_empty());

        let arc = client.send_arc_usdc(key, dest, 2_500_000).await.unwrap();
        assert_eq!(arc.tx_hash, "0xabc");
        client
            .close_boundless_channel(key, json!({"id": "ch1"}), "qwen")
            .await
            .unwrap();
        let wd = client
            .withdraw_boundless_channel(key, json!({"id": "ch1"}))
            .await
            .unwrap();
        assert_eq!(wd.step, "requested");
        let est = client
            .circle_gateway_estimate(26, 6, dest, dest, 5_000_000, 100_000, true)
            .await
            .unwrap();
        assert_eq!(est.total_fee_micros, 10_000);
    }
}
