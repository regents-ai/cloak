//! Regents iOS 3.0 Companion (`cloak-handoff` v2) supervisor and IPC bridge for Windows & Linux.
//!
//! Architecture & Security Invariants:
//! - Supervises the bundled, SHA-256-pinned pure-Go `cloak-handoff` sidecar over private
//!   stdin/stdout JSON lines plus its stderr wake-up pipe (`handoff/screenshots.go:40`).
//! - Seals the 32-byte AES-GCM storage key in OS-protected storage (`SecretStore`: Windows DPAPI
//!   or Linux Freedesktop Secret Service `oo7`) with owner-only file permissions.
//! - Attaches Windows Job Object (`ProcessJobObject`) and Linux `PR_SET_PDEATHSIG` so abrupt
//!   Cloak termination never orphans `cloak-handoff`.
//! - Auto-detects the PC's primary private LAN IPv4 address via a zero-packet kernel route query
//!   (`UdpSocket::connect`) and validates optional `https://*.ts.net` Tailscale failover URLs.
//! - Enforces `SecurityProfile` isolation fail-closed on `/v1/wallets/summary` (cloud rails
//!   strictly disabled under `localOnly` / `anonCloud`) and rejects any local filesystem path or
//!   key-like string before crossing the LAN boundary.
//! - Routes iPhone `POST /v1/chat/turn` strictly to Cloak's loopback local model (`127.0.0.1`),
//!   never to cloud providers.
//! - Packages `.cloakvault` Guardian recovery envelopes in memory from `WalletRecoveryVault::seal`
//!   (PBKDF2-HMAC-SHA512 600,000 rounds + ChaCha20-Poly1305) and zeroizes plaintext keys immediately.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{SecondsFormat, Utc};
use cloak_core::{
    DoorRoute as CoreDoorRoute, ProcessJobObject, SecretStore, SecurityProfile, VaultEntry,
    VaultEnvelope, VenicePays, WalletKind, WalletRecoveryVault, configure_child_death_signal,
    format_micro_usd, is_valid_evm_address, write_owner_only_atomically,
};
use cloak_door::locate_handoff_sidecar;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Notify;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::contract::{ChatHistoryMessage, ChatRole};
use crate::{
    AppError, CloakRuntime, dispatch_local_loopback, local_chat_messages, local_memory, pins,
    session_log,
};

pub const EVENT_PHONE_COMPANION_UPDATED: &str = "cloak://phone-companion-updated";
pub const HANDOFF_DEFAULT_PORT: u16 = 17654;

const KEY_DOMAIN: &[u8] = b"regents-cloak/phone-handoff/key/v1";
const KEY_FILE: &str = "phone-handoff.key";
const STORE_FILE: &str = "phone-handoff.sealed";
const TAILSCALE_ORIGIN_FILE: &str = "phone-handoff-tailscale.txt";
const MAX_LINE_BYTES: usize = 24 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Public IPC DTOs (camelCase JSON to WebView)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneRemoteApprovalDto {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub amount_micro_usd: u64,
    pub formatted_amount: String,
    pub source_rail: String,
    pub destination_rail: String,
    pub reason: String,
    pub status: String,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneTransferDto {
    pub id: String,
    pub thread_id: String,
    pub title: String,
    pub message_count: usize,
    pub preview: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneCompanionStatusDto {
    pub available: bool,
    pub device_name: String,
    pub detected_lan_origin: Option<String>,
    pub saved_tailscale_origin: Option<String>,
    pub fingerprint: String,
    pub paired_device_name: Option<String>,
    pub pending_device_name: Option<String>,
    pub request_id: Option<String>,
    pub inviting: bool,
    pub has_guardian_bundle: bool,
    pub outbox_count: usize,
    pub inbox: Vec<PhoneTransferDto>,
    pub approvals: Vec<PhoneRemoteApprovalDto>,
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhonePairingInviteDto {
    pub url: String,
    pub invite: String,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
    pub fingerprint: String,
    pub expires_at: String,
}

// ---------------------------------------------------------------------------
// Internal Go Helper Wire Payloads (`handoff/server.go`, `handoff/companion.go`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoTransferMessage {
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoTransfer {
    id: String,
    #[serde(rename = "threadID")]
    thread_id: String,
    title: String,
    messages: Vec<GoTransferMessage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoApprovalRecord {
    id: String,
    kind: String,
    title: String,
    summary: String,
    #[serde(rename = "amountMicroUSD")]
    amount_micro_usd: u64,
    formatted_amount: String,
    source_rail: String,
    destination_rail: String,
    reason: String,
    status: String,
    created_at: String,
    expires_at: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoStatus {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    pending: Option<String>,
    #[serde(rename = "requestID", default)]
    request_id: Option<String>,
    #[serde(default)]
    inbox: Vec<GoTransfer>,
    #[serde(default)]
    outbox: usize,
    #[serde(default)]
    inviting: bool,
    #[serde(default)]
    approvals: Vec<GoApprovalRecord>,
    #[serde(default)]
    has_guardian_bundle: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoChatHistoryMessage {
    role: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoChatTurnRequest {
    #[serde(rename = "turnID")]
    turn_id: String,
    #[serde(rename = "threadID", default)]
    thread_id: Option<String>,
    prompt: String,
    #[serde(default)]
    history: Vec<GoChatHistoryMessage>,
    #[serde(default)]
    model: Option<String>,
    #[serde(rename = "sharedFolderIDs", default)]
    shared_folder_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoCompanionRequest {
    ticket: String,
    operation: String,
    chat_turn: Option<GoChatTurnRequest>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoCompanionDelivery {
    request: Option<GoCompanionRequest>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoScreenRequest {
    ticket: String,
    operation: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoScreenDelivery {
    request: Option<GoScreenRequest>,
}

// ---------------------------------------------------------------------------
// Managed Subprocess Handle
// ---------------------------------------------------------------------------

struct HelperProcess {
    child: Child,
    _job: Option<ProcessJobObject>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Drop for HelperProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl HelperProcess {
    fn exchange(&mut self, message: &Value) -> Result<Value, String> {
        serde_json::to_writer(&mut self.input, message).map_err(|e| e.to_string())?;
        self.input
            .write_all(b"\n")
            .and_then(|_| self.input.flush())
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        let mut reader = (&mut self.output).take(MAX_LINE_BYTES as u64 + 1);
        reader.read_until(b'\n', &mut buf).map_err(|e| e.to_string())?;
        if buf.is_empty() || buf.len() > MAX_LINE_BYTES {
            return Err("iPhone companion helper stopped responding.".to_string());
        }
        let result: Value =
            serde_json::from_slice(&buf).map_err(|_| "iPhone companion helper stopped.")?;
        if let Some(reason) = result.get("error").and_then(Value::as_str) {
            return Err(reason.to_string());
        }
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// Runtime State
// ---------------------------------------------------------------------------

/// Type-erased callback decoupling `AppHandle` (`tauri_runtime_wry` -> `comctl32!TaskDialogIndirect`)
/// from headless `PhoneCompanionRuntime` / `CloakRuntime::open_in_dir`. Keeping `AppHandle`
/// unreachable from `#[test]` unit-test binaries avoids Windows `STATUS_ENTRYPOINT_NOT_FOUND`
/// (`0xc0000139`) when running `cargo test --lib` without `tauri-build`'s binary-only Common
/// Controls v6 SxS manifest (matching `Parity070State`'s `PermissionHudCallback`).
type CompanionEmitCallback = Arc<dyn Fn() + Send + Sync>;

pub struct PhoneCompanionRuntime {
    data_dir: PathBuf,
    helper: Mutex<Option<HelperProcess>>,
    wake: Arc<Notify>,
    drain_started: Mutex<bool>,
    emit_callback: OnceLock<CompanionEmitCallback>,
}

impl PhoneCompanionRuntime {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            helper: Mutex::new(None),
            wake: Arc::new(Notify::new()),
            drain_started: Mutex::new(false),
            emit_callback: OnceLock::new(),
        }
    }

    pub fn attach_app_handle(&self, app: AppHandle) {
        let cb: CompanionEmitCallback = Arc::new(move || {
            let _ = app.emit(EVENT_PHONE_COMPANION_UPDATED, ());
        });
        let _ = self.emit_callback.set(cb);
    }

    pub fn has_persisted_pairing(&self) -> bool {
        self.data_dir.join(STORE_FILE).is_file()
    }

    pub fn shutdown(&self) {
        if let Ok(mut slot) = self.helper.lock() {
            *slot = None;
        }
    }

    fn saved_tailscale_origin(&self) -> Option<String> {
        let raw = fs::read_to_string(self.data_dir.join(TAILSCALE_ORIGIN_FILE)).ok()?;
        let trimmed = raw.trim();
        is_valid_tailscale_origin(trimmed).then(|| trimmed.trim_end_matches('/').to_string())
    }

    fn save_tailscale_origin(&self, origin: Option<&str>) {
        let path = self.data_dir.join(TAILSCALE_ORIGIN_FILE);
        match origin {
            Some(url) if is_valid_tailscale_origin(url) => {
                let _ = write_owner_only_atomically(&path, url.trim_end_matches('/').as_bytes());
            }
            _ => {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn load_or_create_key(&self) -> Result<Vec<u8>, String> {
        let store = SecretStore::new(&self.data_dir);
        let key_path = self.data_dir.join(KEY_FILE);
        match fs::read(&key_path) {
            Ok(encrypted) => store
                .unprotect(&encrypted, KEY_DOMAIN)
                .map_err(|e| format!("Could not unlock iPhone companion key: {e}")),
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && !self.data_dir.join(STORE_FILE).exists() =>
            {
                let mut raw = vec![0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut raw);
                let encrypted = store
                    .protect(&raw, KEY_DOMAIN)
                    .map_err(|err| format!("Could not save iPhone companion key: {err}"))?;
                write_owner_only_atomically(&key_path, &encrypted)
                    .map_err(|err| format!("Could not persist iPhone companion key: {err}"))?;
                Ok(raw)
            }
            Err(_) => Err("Could not open the sealed iPhone companion key.".to_string()),
        }
    }

    fn public_fingerprint(&self) -> String {
        match self.load_or_create_key() {
            Ok(mut key) => {
                let fp = derive_companion_fingerprint(&key);
                key.zeroize();
                fp
            }
            Err(_) => "0000000000000000".to_string(),
        }
    }

    fn resolve_verified_binary(&self) -> Result<PathBuf, String> {
        let located = locate_handoff_sidecar();
        if pins::is_pinned(pins::PINS, pins::HANDOFF) {
            pins::check(pins::PINS, pins::HANDOFF, located.as_deref())
                .map_err(|(reason, detail)| {
                    session_log::note("phone", format!("handoff pin check failed: {detail}"));
                    reason.to_string()
                })?;
        }
        located.ok_or_else(|| {
            "Bundled iPhone companion service (`cloak-handoff`) is not installed in this build."
                .to_string()
        })
    }

    fn exchange_with_helper(&self, request: &Value) -> Result<Value, String> {
        let mut slot = self
            .helper
            .lock()
            .map_err(|_| "iPhone companion service is busy.".to_string())?;
        if let Some(proc) = slot.as_mut()
            && proc.child.try_wait().map_err(|e| e.to_string())?.is_some()
        {
            *slot = None;
        }
        if slot.is_none() {
            let binary = self.resolve_verified_binary()?;
            let mut key = self.load_or_create_key()?;
            let device = device_display_name();
            let store_path = self.data_dir.join(STORE_FILE);
            if let Some(parent) = store_path.parent() {
                let _ = fs::create_dir_all(parent);
            }

            let mut cmd = Command::new(&binary);
            cmd.arg(&store_path)
                .arg(&device)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            configure_child_death_signal(&mut cmd);

            let mut child = cmd.spawn().map_err(|e| {
                key.zeroize();
                session_log::note("phone", format!("spawn cloak-handoff failed: {e}"));
                "Could not start the bundled iPhone companion service.".to_string()
            })?;
            let job = ProcessJobObject::attach_pid(child.id()).ok();
            let input = child
                .stdin
                .take()
                .ok_or_else(|| "iPhone companion stdin unavailable.".to_string())?;
            let output = BufReader::new(
                child
                    .stdout
                    .take()
                    .ok_or_else(|| "iPhone companion stdout unavailable.".to_string())?,
            );
            if let Some(mut stderr) = child.stderr.take() {
                let wake = Arc::clone(&self.wake);
                std::thread::Builder::new()
                    .name("cloak-phone-wake".to_string())
                    .spawn(move || {
                        let mut byte = [0u8; 64];
                        loop {
                            match stderr.read(&mut byte) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => wake.notify_one(),
                            }
                        }
                    })
                    .ok();
            }

            let mut helper = HelperProcess {
                child,
                _job: job,
                input,
                output,
            };
            let mut key_b64 = BASE64.encode(&key);
            key.zeroize();
            let open_res = helper.exchange(&json!({ "command": "open", "key": key_b64 }));
            key_b64.zeroize();
            open_res?;
            *slot = Some(helper);
        }
        slot.as_mut()
            .ok_or_else(|| "iPhone companion helper unavailable.".to_string())?
            .exchange(request)
    }

    /// Starts the background wake-drain loop once so incoming iPhone `/v1/wallets/summary`,
    /// `/v1/chat/turn`, and `/v1/approvals/:id/decision` callbacks are handled live even when
    /// Settings is closed.
    pub fn ensure_drain_loop(self: &Arc<Self>, runtime: Arc<CloakRuntime>) {
        let mut started = match self.drain_started.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let companion = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            loop {
                companion.wake.notified().await;
                companion.drain_pending_callbacks(&runtime).await;
                if let Some(emit) = companion.emit_callback.get() {
                    emit();
                }
            }
        });
    }

    async fn drain_pending_callbacks(&self, runtime: &Arc<CloakRuntime>) {
        // Bound iterations per wake so a noisy loop cannot starve the executor.
        for _ in 0..16 {
            let mut handled_any = false;

            // 1. Drain any companion broker request (`wallets-summary` / `chat-turn`).
            let comp_res = self.helper_command(json!({ "command": "companion-next" }));
            if let Ok(raw) = comp_res
                && let Ok(delivery) = serde_json::from_value::<GoCompanionDelivery>(raw)
                && let Some(req) = delivery.request
            {
                handled_any = true;
                let (code, body_bytes) = handle_companion_callback(runtime, &req).await;
                let mut resp_obj = json!({ "code": code });
                if let Some(bytes) = body_bytes {
                    resp_obj["body"] = Value::String(BASE64.encode(bytes));
                }
                let _ = self.helper_command(json!({
                    "command": "companion-reply",
                    "id": req.ticket,
                    "companionResponse": resp_obj,
                }));
            }

            // 2. Drain any screenshot broker request cleanly so iPhone never times out.
            if let Ok(raw) = self.helper_command(json!({ "command": "screens-next" }))
                && let Ok(delivery) = serde_json::from_value::<GoScreenDelivery>(raw)
                && let Some(req) = delivery.request
            {
                handled_any = true;
                let (code, body) = if req.operation == "folders" {
                    (200, Some(BASE64.encode(br#"{"folders":[]}"#)))
                } else {
                    (404, None)
                };
                let mut resp_obj = json!({ "code": code });
                if let Some(b) = body {
                    resp_obj["body"] = Value::String(b);
                }
                let _ = self.helper_command(json!({
                    "command": "screens-reply",
                    "id": req.ticket,
                    "response": resp_obj,
                }));
            }

            if !handled_any {
                break;
            }
        }
    }

    fn helper_command(&self, payload: Value) -> Result<Value, String> {
        self.exchange_with_helper(&payload)
    }

    pub async fn status(
        self: &Arc<Self>,
        runtime: &Arc<CloakRuntime>,
        start_if_unpaired: bool,
    ) -> PhoneCompanionStatusDto {
        self.ensure_drain_loop(Arc::clone(runtime));
        let available = locate_handoff_sidecar().is_some();
        let device_name = device_display_name();
        let detected_lan_origin = detect_primary_lan_origin(HANDOFF_DEFAULT_PORT);
        let saved_tailscale_origin = self.saved_tailscale_origin();
        let fingerprint = self.public_fingerprint();

        let helper_running = self
            .helper
            .lock()
            .ok()
            .is_some_and(|slot| slot.is_some());

        if !available || (!start_if_unpaired && !helper_running && !self.has_persisted_pairing()) {
            return PhoneCompanionStatusDto {
                available,
                device_name,
                detected_lan_origin,
                saved_tailscale_origin,
                fingerprint,
                paired_device_name: None,
                pending_device_name: None,
                request_id: None,
                inviting: false,
                has_guardian_bundle: false,
                outbox_count: 0,
                inbox: Vec::new(),
                approvals: Vec::new(),
                problem: (!available).then(|| {
                    "iPhone companion helper (`cloak-handoff`) is not bundled in this build."
                        .to_string()
                }),
            };
        }

        let this = Arc::clone(self);
        let raw_status = tokio::task::spawn_blocking(move || {
            this.helper_command(json!({ "command": "status" }))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        match raw_status {
            Ok(val) => {
                let parsed: GoStatus = serde_json::from_value(val).unwrap_or_default();
                // Push a fresh redacted wallet summary whenever a phone is paired so
                // `GET /v1/wallets/summary` returns immediately without blocking.
                if parsed.name.is_some()
                    && let Ok(summary_val) = build_redacted_wallet_summary(runtime).await
                {
                    let push_this = Arc::clone(self);
                    let _ = tokio::task::spawn_blocking(move || {
                        push_this.helper_command(json!({
                            "command": "wallets-summary-set",
                            "walletSummary": summary_val,
                        }))
                    })
                    .await;
                }

                PhoneCompanionStatusDto {
                    available: true,
                    device_name,
                    detected_lan_origin,
                    saved_tailscale_origin,
                    fingerprint,
                    paired_device_name: parsed.name,
                    pending_device_name: parsed.pending,
                    request_id: parsed.request_id,
                    inviting: parsed.inviting,
                    has_guardian_bundle: parsed.has_guardian_bundle,
                    outbox_count: parsed.outbox,
                    inbox: parsed
                        .inbox
                        .into_iter()
                        .map(|t| PhoneTransferDto {
                            id: t.id,
                            thread_id: t.thread_id,
                            title: t.title,
                            message_count: t.messages.len(),
                            preview: t
                                .messages
                                .last()
                                .map(|m| m.text.chars().take(160).collect())
                                .unwrap_or_default(),
                        })
                        .collect(),
                    approvals: parsed
                        .approvals
                        .into_iter()
                        .map(|a| PhoneRemoteApprovalDto {
                            id: a.id,
                            kind: a.kind,
                            title: a.title,
                            summary: a.summary,
                            amount_micro_usd: a.amount_micro_usd,
                            formatted_amount: a.formatted_amount,
                            source_rail: a.source_rail,
                            destination_rail: a.destination_rail,
                            reason: a.reason,
                            status: a.status,
                            created_at: a.created_at,
                            expires_at: a.expires_at,
                        })
                        .collect(),
                    problem: None,
                }
            }
            Err(err) => PhoneCompanionStatusDto {
                available,
                device_name,
                detected_lan_origin,
                saved_tailscale_origin,
                fingerprint,
                paired_device_name: None,
                pending_device_name: None,
                request_id: None,
                inviting: false,
                has_guardian_bundle: false,
                outbox_count: 0,
                inbox: Vec::new(),
                approvals: Vec::new(),
                problem: Some(err),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Companion Callback Handlers (`/v1/wallets/summary`, `/v1/chat/turn`)
// ---------------------------------------------------------------------------

async fn handle_companion_callback(
    runtime: &Arc<CloakRuntime>,
    req: &GoCompanionRequest,
) -> (u16, Option<Vec<u8>>) {
    match req.operation.as_str() {
        "wallets-summary" => match build_redacted_wallet_summary(runtime).await {
            Ok(summary) => match serde_json::to_vec(&summary) {
                Ok(bytes) => (200, Some(bytes)),
                Err(_) => (500, None),
            },
            Err(_) => (503, None),
        },
        "chat-turn" => {
            let Some(turn) = req.chat_turn.as_ref() else {
                return (400, None);
            };
            handle_remote_local_chat_turn(runtime, turn).await
        }
        _ => (404, None),
    }
}

async fn handle_remote_local_chat_turn(
    runtime: &Arc<CloakRuntime>,
    turn: &GoChatTurnRequest,
) -> (u16, Option<Vec<u8>>) {
    // Fail closed if any desktop folder ID is requested — folder sharing is explicit opt-in.
    if !turn.shared_folder_ids.is_empty() {
        return (
            403,
            serde_json::to_vec(&json!({ "error": "Shared folder access is not enabled on this PC." }))
                .ok(),
        );
    }

    let started = Instant::now();
    let cfg = runtime.door_state.config();
    let profile_str = security_profile_wire_name(cfg.security_profile());

    let requested_model = turn
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
        .or_else(|| {
            cfg.chat_models
                .get(&CoreDoorRoute::Local)
                .cloned()
                .filter(|m| !m.trim().is_empty())
        })
        .or_else(|| runtime.managed_llama.status().model_name)
        .unwrap_or_else(|| cfg.default_model.clone());

    let history: Vec<ChatHistoryMessage> = turn
        .history
        .iter()
        .filter_map(|m| {
            let role = match m.role.as_str() {
                "user" => ChatRole::User,
                "assistant" => ChatRole::Assistant,
                _ => return None,
            };
            Some(ChatHistoryMessage {
                role,
                content: m.text.clone(),
                reworded: None,
                attachments: Vec::new(),
            })
        })
        .collect();

    let local_context = local_memory::build_local_context_prefix(&runtime.data_dir, &cfg);
    let messages = local_chat_messages(
        local_context.as_deref(),
        None,
        &history,
        &turn.prompt,
        &[],
    );

    let reply = dispatch_local_loopback(runtime, &cfg, &requested_model, &messages, 0, |_| {}).await;
    if reply.failure.is_some() || reply.stopped {
        let safe_err = if contains_forbidden_leak(&reply.reply) {
            "Start a local model in Local Models on your PC, then try again.".to_string()
        } else {
            reply.reply
        };
        return (503, serde_json::to_vec(&json!({ "error": safe_err })).ok());
    }

    let safe_model = sanitize_model_label(&reply.model);
    let thread_id = turn
        .thread_id
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| turn.turn_id.clone());

    let body = json!({
        "turnID": turn.turn_id,
        "threadID": thread_id,
        "answer": reply.reply,
        "model": safe_model,
        // Wire route constant validated by both `handoff/companion.go` and Regents iOS Build 18.
        "route": "cloak_mac_local",
        "securityProfile": profile_str,
        "groundedFolderNames": [],
        "latencyMs": started.elapsed().as_millis() as i64,
        "completedAt": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    });

    match serde_json::to_vec(&body) {
        Ok(bytes) => (200, Some(bytes)),
        Err(_) => (500, None),
    }
}

/// Builds the read-only, strictly redacted `walletSummary` payload matching `handoff/companion.go`
/// and iOS Build 18's `CloakLocalWalletsSummary`.
pub(crate) async fn build_redacted_wallet_summary(
    runtime: &Arc<CloakRuntime>,
) -> Result<Value, String> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let cloud_allowed = profile == SecurityProfile::PrivateCloud;
    let device_name = device_display_name();
    let generated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);

    if !cloud_allowed {
        return Ok(build_restricted_wallet_summary_json(
            &device_name,
            &generated_at,
            profile,
        ));
    }

    let (tempo_addr, surplus_addr, venice_addr, arc_addr, has_venice_key, has_surplus_key) = {
        let guard = runtime
            .credentials
            .lock()
            .map_err(|_| "Credential store unavailable.".to_string())?;
        (
            sanitized_address(guard.wallet_address_for_kind(WalletKind::Tempo)),
            sanitized_address(guard.wallet_address_for_kind(WalletKind::Surplus)),
            sanitized_address(guard.wallet_address_for_kind(WalletKind::Venice)),
            sanitized_address(guard.wallet_address_for_kind(WalletKind::Arc)),
            guard.has_venice_key(),
            guard.has_surplus_key(),
        )
    };

    let pending_cctp_burns = runtime
        .arc_bridge_journal
        .lock()
        .map(|j| j.snapshot().pending_cctp_burns.len())
        .unwrap_or(0);

    // Best-effort bounded live balance read when Wallet Terms are accepted; falls back cleanly
    // to 0 micro-USD (addresses still shown for 1-tap iPhone refill) if offline or slow.
    let mut boundless_wallet_micro: u64 = 0;
    let mut boundless_deposit_micro: u64 = 0;
    let mut venice_wallet_micro: u64 = 0;
    let mut arc_erc20_micro: u64 = 0;

    if cfg.wallet_terms_accepted() {
        let _ = tokio::time::timeout(Duration::from_millis(2500), async {
            if (tempo_addr.is_some() || venice_addr.is_some())
                && let Ok(sender) = runtime.ensure_sender_client().await
            {
                if let Some(ref addr) = tempo_addr {
                    let dep = runtime.load_tempo_deposit();
                    if let Ok(snap) = sender.read_tempo_balance(addr, dep).await {
                        boundless_wallet_micro = snap.balance_micro_usd;
                        boundless_deposit_micro = snap.deposit_remaining_micro_usd;
                    }
                }
                if let Some(ref addr) = venice_addr
                    && let Ok(micros) = sender.read_venice_base_balance(addr).await
                {
                    venice_wallet_micro = micros;
                }
            }
            if let Some(ref addr) = arc_addr
                && let Ok(helper) = runtime.helper_sender().await
                && let Ok(snap) = helper.read_arc_balance(addr).await
            {
                arc_erc20_micro = snap.erc20_micro_usd;
            }
        })
        .await;
    }

    let boundless_total = boundless_wallet_micro.saturating_add(boundless_deposit_micro);
    let boundless_status = match tempo_addr.as_deref() {
        None => "not_created",
        Some(_) if boundless_total < 1_000_000 => "low",
        Some(_) => "ready",
    };

    let surplus_billing = if has_surplus_key && surplus_addr.is_none() {
        "api_key"
    } else {
        "wallet"
    };
    let surplus_status = if surplus_billing == "api_key" {
        if has_surplus_key { "ready" } else { "not_created" }
    } else if surplus_addr.is_some() {
        "low"
    } else {
        "not_created"
    };

    let venice_billing = match cfg.venice_pays {
        VenicePays::Key => "api_key",
        VenicePays::Wallet => "wallet",
    };
    let venice_status = if venice_billing == "api_key" {
        if has_venice_key { "ready" } else { "not_created" }
    } else {
        match venice_addr.as_deref() {
            None => "not_created",
            Some(_) if venice_wallet_micro < 1_000_000 => "low",
            Some(_) => "ready",
        }
    };

    let arc_status = if arc_addr.is_none() {
        "not_created"
    } else if pending_cctp_burns > 0 {
        "pending_attestation"
    } else {
        "idle"
    };

    let total_spendable = boundless_total
        .saturating_add(venice_wallet_micro)
        .saturating_add(arc_erc20_micro);
    let formatted_total = format_micro_usd(total_spendable);
    let is_low_balance = total_spendable < 1_000_000;

    let payload = json!({
        "version": 1,
        "generatedAt": generated_at,
        "deviceName": device_name,
        "securityProfile": "privateCloud",
        "totalSpendableMicroUSD": total_spendable,
        "formattedTotalUSD": formatted_total,
        "isLowBalance": is_low_balance,
        "boundless": {
            "status": boundless_status,
            "chainID": 4217u64,
            "network": "Tempo",
            "asset": "USDC.e",
            "depositAddress": tempo_addr,
            "walletBalanceMicroUSD": boundless_wallet_micro,
            "activeDepositMicroUSD": boundless_deposit_micro,
            "totalMicroUSD": boundless_total,
            "canRefill": tempo_addr.is_some(),
        },
        "surplus": {
            "status": surplus_status,
            "billingMode": surplus_billing,
            "chainID": 8453u64,
            "network": "Base",
            "asset": "USDC",
            "depositAddress": surplus_addr,
            "walletBalanceMicroUSD": 0u64,
            "apiCreditMicroUSD": 0u64,
            "totalMicroUSD": 0u64,
            "canRefill": surplus_addr.is_some(),
        },
        "venice": {
            "status": venice_status,
            "billingMode": venice_billing,
            "chainID": 8453u64,
            "network": "Base",
            "asset": "USDC",
            "depositAddress": venice_addr,
            "walletBalanceMicroUSD": venice_wallet_micro,
            "usdCreditMicroUSD": 0u64,
            "diemCreditMicroUSD": 0u64,
            "totalMicroUSD": venice_wallet_micro,
            "canRefill": venice_addr.is_some(),
        },
        "arc": {
            "status": arc_status,
            "chainID": 5042u64,
            "network": "Arc",
            "asset": "USDC",
            "depositAddress": arc_addr,
            "erc20BalanceMicroUSD": arc_erc20_micro,
            "gatewayBalanceMicroUSD": 0u64,
            "totalMicroUSD": arc_erc20_micro,
            "pendingCCTPBurns": pending_cctp_burns,
            "bridgeAvailable": arc_addr.is_some(),
            "canRefill": arc_addr.is_some(),
        },
        "shielded": {
            "status": "not_configured",
            "network": "Ethereum",
            "chainID": 1u64,
            "torPosture": "offline",
            "noteCount": 0,
            "shieldedBalanceText": Value::Null,
            "isAvailable": false,
        }
    });

    let serialized = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    if contains_forbidden_leak(&serialized) {
        return Err("Refused to export wallet summary containing sensitive data.".to_string());
    }
    Ok(payload)
}

fn build_restricted_wallet_summary_json(
    device_name: &str,
    generated_at: &str,
    profile: SecurityProfile,
) -> Value {
    json!({
        "version": 1,
        "generatedAt": generated_at,
        "deviceName": device_name,
        "securityProfile": security_profile_wire_name(profile),
        "totalSpendableMicroUSD": 0u64,
        "formattedTotalUSD": "$0.00",
        "isLowBalance": false,
        "boundless": {
            "status": "disabled",
            "chainID": 4217u64,
            "network": "Tempo",
            "asset": "USDC.e",
            "depositAddress": Value::Null,
            "walletBalanceMicroUSD": 0u64,
            "activeDepositMicroUSD": 0u64,
            "totalMicroUSD": 0u64,
            "canRefill": false,
        },
        "surplus": {
            "status": "disabled",
            "billingMode": "wallet",
            "chainID": 8453u64,
            "network": "Base",
            "asset": "USDC",
            "depositAddress": Value::Null,
            "walletBalanceMicroUSD": 0u64,
            "apiCreditMicroUSD": 0u64,
            "totalMicroUSD": 0u64,
            "canRefill": false,
        },
        "venice": {
            "status": "disabled",
            "billingMode": "wallet",
            "chainID": 8453u64,
            "network": "Base",
            "asset": "USDC",
            "depositAddress": Value::Null,
            "walletBalanceMicroUSD": 0u64,
            "usdCreditMicroUSD": 0u64,
            "diemCreditMicroUSD": 0u64,
            "totalMicroUSD": 0u64,
            "canRefill": false,
        },
        "arc": {
            "status": "disabled",
            "chainID": 5042u64,
            "network": "Arc",
            "asset": "USDC",
            "depositAddress": Value::Null,
            "erc20BalanceMicroUSD": 0u64,
            "gatewayBalanceMicroUSD": 0u64,
            "totalMicroUSD": 0u64,
            "pendingCCTPBurns": 0,
            "bridgeAvailable": false,
            "canRefill": false,
        },
        "shielded": {
            "status": "not_configured",
            "network": "Ethereum",
            "chainID": 1u64,
            "torPosture": "offline",
            "noteCount": 0,
            "shieldedBalanceText": Value::Null,
            "isAvailable": false,
        }
    })
}

// ---------------------------------------------------------------------------
// Pure Helpers (LAN Detection, Validation, Guardian SHA-256, Leak Guard)
// ---------------------------------------------------------------------------

pub fn security_profile_wire_name(profile: SecurityProfile) -> &'static str {
    match profile {
        SecurityProfile::LocalOnly => "localOnly",
        SecurityProfile::AnonCloud => "anonCloud",
        SecurityProfile::PrivateCloud => "privateCloud",
    }
}

pub fn derive_companion_fingerprint(key: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"cloak-companion-public-fp-v1:");
    hasher.update(key);
    let digest = hasher.finalize();
    hex::encode(&digest[..8])
}

/// Zero-packet local LAN IPv4 discovery via OS kernel route table lookup (`UdpSocket::connect`).
pub fn detect_primary_lan_ipv4() -> Option<Ipv4Addr> {
    for probe in ["1.1.1.1:80", "192.168.0.1:80", "10.0.0.1:80", "172.16.0.1:80"] {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if sock.connect(probe).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V4(addr)) = sock.local_addr() {
            let ip = *addr.ip();
            if is_usable_lan_ipv4(ip) {
                return Some(ip);
            }
        }
    }
    None
}

pub fn detect_primary_lan_origin(port: u16) -> Option<String> {
    detect_primary_lan_ipv4().map(|ip| format!("http://{ip}:{port}"))
}

pub fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let [a, b, _, _] = ip.octets();
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
}

pub fn is_valid_tailscale_origin(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    lower.ends_with(".ts.net") && lower.len() > ".ts.net".len()
}

pub fn compute_vault_envelope_sha256(env: &VaultEnvelope) -> String {
    let canonical = format!(
        "{}|{}|{}|{}|{}|{}",
        env.format, env.version, env.kdf, env.rounds, env.salt_base64, env.ciphertext_base64
    );
    let digest = Sha256::digest(canonical.as_bytes());
    hex::encode(digest)
}

pub fn contains_forbidden_leak(raw: &str) -> bool {
    let normalized = raw
        .to_ascii_lowercase()
        .replace("\\/", "/")
        .replace("\\\\", "/")
        .replace('\\', "/");
    const FRAGMENTS: &[&str] = &[
        "/users/",
        "/library/",
        "/volumes/",
        "/private/var/",
        "c:/users/",
        "/appdata/",
        "c:/programdata/",
        "/home/",
        "/root/",
        "file://",
        "~/",
        "privatekeyhex",
        "private_key",
        "seedphrase",
        "seed_phrase",
        "mnemonic",
        "nsec1",
        "xprv",
        "\"sk-",
        "\"inf_",
        "\"vk-",
    ];
    if FRAGMENTS.iter().any(|f| normalized.contains(f)) {
        return true;
    }
    // Reject any 0x + 64 hex chars private-key-shaped token.
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i + 66 <= bytes.len() {
        if bytes[i] == b'0'
            && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X')
            && bytes[i + 2..i + 66].iter().all(u8::is_ascii_hexdigit)
        {
            return true;
        }
        i += 1;
    }
    false
}

fn sanitized_address(raw: Option<&str>) -> Option<String> {
    raw.filter(|a| is_valid_evm_address(a)).map(str::to_string)
}

fn sanitize_model_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || contains_forbidden_leak(trimmed) {
        return "Local Model".to_string();
    }
    // Strip any directory prefix if a bare filename slipped through.
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Local Model")
        .chars()
        .take(120)
        .collect()
}

fn device_display_name() -> String {
    let default_name = if cfg!(windows) {
        "Cloak on Windows"
    } else if cfg!(target_os = "linux") {
        "Cloak on Linux"
    } else {
        "Cloak Desktop"
    };
    let candidate = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().replace(['\r', '\n'], ""))
        .filter(|s| !s.is_empty() && s.len() <= 80 && !contains_forbidden_leak(s));
    candidate.unwrap_or_else(|| default_name.to_string())
}

fn wallet_kind_wire_name(kind: WalletKind) -> &'static str {
    match kind {
        WalletKind::Venice => "venice",
        WalletKind::Surplus => "surplus",
        WalletKind::Tempo => "tempo",
        WalletKind::Arc => "arc",
    }
}

fn build_guardian_bundle_value(
    entries: &[VaultEntry],
    passphrase: &str,
    device_name: &str,
    rounds: u32,
) -> Result<Value, AppError> {
    let now = Utc::now();
    let sealed_bytes = WalletRecoveryVault::seal(entries, passphrase, rounds, now)
        .map_err(|e| AppError::Vault(e.to_string()))?;
    let envelope: VaultEnvelope = serde_json::from_slice(&sealed_bytes)
        .map_err(|e| AppError::Vault(format!("Could not parse sealed vault envelope: {e}")))?;
    let envelope_sha256 = compute_vault_envelope_sha256(&envelope);

    let mut wallet_kinds = Vec::with_capacity(entries.len());
    let mut wallet_addresses = HashMap::with_capacity(entries.len());
    for entry in entries {
        let kind_str = wallet_kind_wire_name(entry.kind).to_string();
        wallet_kinds.push(kind_str.clone());
        wallet_addresses.insert(kind_str, entry.address.clone());
    }

    let bundle = json!({
        "schemaVersion": 1,
        "bundleID": Uuid::new_v4().to_string(),
        "deviceName": device_name,
        "createdAt": now.to_rfc3339_opts(SecondsFormat::Secs, true),
        "walletKinds": wallet_kinds,
        "walletAddresses": wallet_addresses,
        "envelopeSHA256": envelope_sha256,
        "envelope": envelope,
    });
    let text = serde_json::to_string(&bundle).map_err(|e| AppError::Vault(e.to_string()))?;
    if contains_forbidden_leak(&text) {
        return Err(AppError::Vault(
            "Guardian bundle failed redaction check.".to_string(),
        ));
    }
    Ok(bundle)
}

// ---------------------------------------------------------------------------
// Tauri v2 IPC Commands (Shared Windows + Linux)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_phone_companion_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    Ok(runtime.phone_companion.status(&runtime, false).await)
}

#[tauri::command]
pub async fn create_phone_pairing_invite(
    tailscale_origin: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhonePairingInviteDto, AppError> {
    runtime
        .phone_companion
        .ensure_drain_loop(Arc::clone(&runtime));

    let clean_ts = match tailscale_origin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            if !is_valid_tailscale_origin(raw) {
                return Err(AppError::InvalidInput(
                    "Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing)."
                        .to_string(),
                ));
            }
            Some(raw.trim_end_matches('/').to_string())
        }
        None => None,
    };
    runtime.phone_companion.save_tailscale_origin(clean_ts.as_deref());

    let lan_origin = detect_primary_lan_origin(HANDOFF_DEFAULT_PORT);
    if lan_origin.is_none() && clean_ts.is_none() {
        return Err(AppError::InvalidInput(
            "Connect to Wi-Fi / LAN or enter this PC's HTTPS Tailscale address.".to_string(),
        ));
    }

    let fingerprint = runtime.phone_companion.public_fingerprint();
    let mut cmd = json!({
        "command": "invite",
        "fingerprint": fingerprint,
    });
    if let Some(ref lan) = lan_origin {
        cmd["lan"] = Value::String(lan.clone());
    }
    if let Some(ref ts) = clean_ts {
        cmd["server"] = Value::String(ts.clone());
    }

    let companion = Arc::clone(&runtime.phone_companion);
    let result = tokio::task::spawn_blocking(move || companion.helper_command(cmd))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))?
        .map_err(AppError::Runtime)?;

    let url = result
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::Runtime("Pairing URL missing from handoff response.".to_string()))?
        .to_string();
    let invite = result
        .get("invite")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let expires_at = result
        .get("expiresAt")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    Ok(PhonePairingInviteDto {
        url,
        invite,
        lan_origin,
        tailscale_origin: clean_ts,
        fingerprint,
        expires_at,
    })
}

#[tauri::command]
pub async fn approve_phone_pairing(
    request_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    let companion = Arc::clone(&runtime.phone_companion);
    tokio::task::spawn_blocking(move || {
        companion.helper_command(json!({ "command": "approve", "id": request_id }))
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))?
    .map_err(AppError::Runtime)?;

    Ok(runtime.phone_companion.status(&runtime, true).await)
}

#[tauri::command]
pub async fn revoke_phone_pairing(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    let companion = Arc::clone(&runtime.phone_companion);
    tokio::task::spawn_blocking(move || companion.helper_command(json!({ "command": "revoke" })))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))?
        .map_err(AppError::Runtime)?;

    Ok(runtime.phone_companion.status(&runtime, false).await)
}

#[tauri::command]
pub async fn stage_phone_guardian_vault(
    passphrase: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    if passphrase.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
        return Err(AppError::InvalidInput(format!(
            "Use a recovery passphrase of at least {} characters.",
            WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
        )));
    }

    // Collect wallets strictly inside Rust memory; `VaultEntry` zeroizes private keys on Drop.
    let entries: Vec<VaultEntry> = {
        let guard = runtime
            .credentials
            .lock()
            .map_err(|_| AppError::StateLock)?;
        let mut out = Vec::new();
        for kind in WalletKind::ALL {
            if let (Some(addr), Some(pk)) = (
                guard.wallet_address_for_kind(kind),
                guard.wallet_private_key_for_kind(kind),
            ) {
                out.push(VaultEntry::new(kind, addr.to_string(), pk.to_string()));
            }
        }
        out
    };

    if entries.is_empty() {
        return Err(AppError::InvalidInput(
            "Create at least one local wallet in Funds before syncing an iPhone Guardian backup."
                .to_string(),
        ));
    }

    let device_name = device_display_name();
    let bundle = tokio::task::spawn_blocking(move || {
        build_guardian_bundle_value(
            &entries,
            &passphrase,
            &device_name,
            WalletRecoveryVault::DEFAULT_ROUNDS,
        )
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))??;

    let companion = Arc::clone(&runtime.phone_companion);
    tokio::task::spawn_blocking(move || {
        companion.helper_command(json!({
            "command": "vault-guardian-set",
            "guardianBundle": bundle,
        }))
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))?
    .map_err(AppError::Runtime)?;

    Ok(runtime.phone_companion.status(&runtime, true).await)
}

#[tauri::command]
pub async fn clear_phone_guardian_vault(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    let companion = Arc::clone(&runtime.phone_companion);
    tokio::task::spawn_blocking(move || {
        companion.helper_command(json!({ "command": "vault-guardian-clear" }))
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))?
    .map_err(AppError::Runtime)?;

    Ok(runtime.phone_companion.status(&runtime, true).await)
}

#[tauri::command]
pub async fn cancel_phone_approval(
    approval_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    let companion = Arc::clone(&runtime.phone_companion);
    tokio::task::spawn_blocking(move || {
        companion.helper_command(json!({
            "command": "approval-cancel",
            "id": approval_id,
        }))
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))?
    .map_err(AppError::Runtime)?;

    Ok(runtime.phone_companion.status(&runtime, true).await)
}

#[tauri::command]
pub async fn ack_phone_transfer(
    transfer_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PhoneCompanionStatusDto, AppError> {
    let companion = Arc::clone(&runtime.phone_companion);
    tokio::task::spawn_blocking(move || {
        companion.helper_command(json!({
            "command": "ack",
            "id": transfer_id,
        }))
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))?
    .map_err(AppError::Runtime)?;

    Ok(runtime.phone_companion.status(&runtime, true).await)
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_tailscale_origins_strictly() {
        assert!(is_valid_tailscale_origin("https://workstation.tail1234.ts.net"));
        assert!(is_valid_tailscale_origin("https://pc.tail1234.ts.net:8443/"));
        assert!(!is_valid_tailscale_origin("http://pc.tail1234.ts.net:8443"));
        assert!(!is_valid_tailscale_origin("https://evil.example.com"));
        assert!(!is_valid_tailscale_origin("https://user:pass@pc.tail1234.ts.net"));
        assert!(!is_valid_tailscale_origin("https://pc.tail1234.ts.net/path"));
        assert!(!is_valid_tailscale_origin("https://.ts.net"));
    }

    #[test]
    fn validates_usable_lan_ipv4_addresses() {
        assert!(is_usable_lan_ipv4(Ipv4Addr::new(192, 168, 1, 42)));
        assert!(is_usable_lan_ipv4(Ipv4Addr::new(10, 0, 12, 5)));
        assert!(is_usable_lan_ipv4(Ipv4Addr::new(172, 20, 1, 8)));
        assert!(is_usable_lan_ipv4(Ipv4Addr::new(100, 101, 102, 103)));
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(169, 254, 1, 1)));
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn leak_guard_blocks_windows_linux_macos_paths_and_private_keys() {
        assert!(contains_forbidden_leak(r"C:\Users\alice\AppData\Local\Cloak"));
        assert!(contains_forbidden_leak(r#"{"model":"C:\\Users\\alice\\qwen.gguf"}"#));
        assert!(contains_forbidden_leak("/home/alice/.config/regents-cloak"));
        assert!(contains_forbidden_leak("/Users/alice/Library/Application Support"));
        assert!(contains_forbidden_leak(
            "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        ));
        assert!(!contains_forbidden_leak(
            "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        ));
        assert!(!contains_forbidden_leak("Workstation-Win11"));
    }

    #[test]
    fn fingerprint_is_16_lowercase_hex_chars() {
        let fp = derive_companion_fingerprint(&[0x42u8; 32]);
        assert_eq!(fp.len(), 16);
        assert!(fp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    }

    #[test]
    fn guardian_bundle_checksum_and_redaction_match_handoff_and_ios() {
        let venice_key = "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let venice_bytes: [u8; 32] = hex::decode(&venice_key[2..]).unwrap().try_into().unwrap();
        let venice_addr = cloak_core::derive_evm_address_from_key(&venice_bytes).unwrap();
        let tempo_key = "0xfedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let tempo_bytes: [u8; 32] = hex::decode(&tempo_key[2..]).unwrap().try_into().unwrap();
        let tempo_addr = cloak_core::derive_evm_address_from_key(&tempo_bytes).unwrap();
        let entries = vec![
            VaultEntry::new(WalletKind::Venice, venice_addr, venice_key),
            VaultEntry::new(WalletKind::Tempo, tempo_addr, tempo_key),
        ];
        let bundle = build_guardian_bundle_value(
            &entries,
            "correct-horse-battery-staple",
            "Workstation-Win11",
            100_000,
        )
        .expect("guardian bundle builds");

        let env: VaultEnvelope = serde_json::from_value(bundle["envelope"].clone()).unwrap();
        assert_eq!(env.format, "regents-cloak-wallet-vault");
        assert_eq!(env.kdf, "pbkdf2-hmac-sha512");
        assert_eq!(env.version, 1);
        assert_eq!(
            bundle["envelopeSHA256"].as_str().unwrap(),
            compute_vault_envelope_sha256(&env)
        );
        let serialized = serde_json::to_string(&bundle).unwrap();
        assert!(!contains_forbidden_leak(&serialized));
    }

    #[test]
    fn restricted_security_profiles_disable_all_cloud_wallets() {
        for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let val = build_restricted_wallet_summary_json(
                "Workstation-Win11",
                "2026-12-06T23:50:00Z",
                profile,
            );
            assert_eq!(val["totalSpendableMicroUSD"].as_u64(), Some(0));
            assert_eq!(val["boundless"]["status"].as_str(), Some("disabled"));
            assert!(val["boundless"]["depositAddress"].is_null());
            assert_eq!(val["surplus"]["status"].as_str(), Some("disabled"));
            assert_eq!(val["venice"]["status"].as_str(), Some("disabled"));
            assert_eq!(val["arc"]["status"].as_str(), Some("disabled"));
            assert!(!contains_forbidden_leak(&val.to_string()));
        }
    }
}
