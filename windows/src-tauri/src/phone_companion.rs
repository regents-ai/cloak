//! Regents iOS 3.0 Companion (`cloak-handoff` v2) supervisor and IPC bridge for Windows & Linux.
//! Supervises the SHA-256-pinned pure-Go `cloak-handoff` sidecar over private stdin/stdout JSON
//! lines + stderr wake pipe, seals the storage key in `SecretStore`, enforces `SecurityProfile`
//! fail-closed, routes iPhone chat turns strictly to loopback local models, and packages
//! Guardian `.cloakvault` envelopes in memory with zeroization.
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
    VaultEnvelope, VenicePays, WalletKind, WalletRecoveryVault,
    format_micro_usd, is_valid_evm_address, write_owner_only_atomically,
};
use cloak_door::{LocalLoopbackClient, MeshPeerConfig, locate_handoff_sidecar};
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;
use uuid::Uuid;
use zeroize::Zeroize;
use crate::contract::{ChatHistoryMessage, ChatRole};
use crate::{
    AppError, CloakRuntime, dispatch_local_loopback, local_chat_messages, local_memory, lock_state,
    pins, session_log,
};
pub const EVENT_PHONE_COMPANION_UPDATED: &str = "cloak://phone-companion-updated";
pub const HANDOFF_DEFAULT_PORT: u16 = 17654;
const KEY_DOMAIN: &[u8] = b"regents-cloak/phone-handoff/key/v1";
const KEY_FILE: &str = "phone-handoff.key";
const STORE_FILE: &str = "phone-handoff.sealed";
const TAILSCALE_ORIGIN_FILE: &str = "phone-handoff-tailscale.txt";
const MAX_LINE_BYTES: usize = 24 * 1024 * 1024;
// Public IPC DTOs
camel_struct!(pub struct PhoneApprovalPrivacyMetadataDto {
    #[serde(default)] pub protocol_badge: Option<String>,
    #[serde(default)] pub asp_status: Option<String>,
    #[serde(default)] pub asp_root: Option<String>,
    #[serde(default)] pub proof_commitment: Option<String>,
    #[serde(default)] pub relayer_fee_formatted: Option<String>,
    #[serde(default)] pub pq_scheme: Option<String>,
    #[serde(default)] pub frame_nonce: Option<u64>,
    #[serde(default)] pub tor_routed: Option<bool>,
    #[serde(default)] pub spend_guardrail_cap: Option<String>,
    #[serde(default)] pub formal_model_ref: Option<String>,
});
camel_struct!(pub struct PhoneRemoteApprovalDto {
    pub id: String, pub kind: String, pub title: String, pub summary: String,
    #[serde(alias = "amountMicroUSD")] pub amount_micro_usd: u64,
    pub formatted_amount: String, pub source_rail: String, pub destination_rail: String,
    pub reason: String, pub status: String, pub created_at: String, pub expires_at: String,
    #[serde(default)] pub privacy_metadata: Option<PhoneApprovalPrivacyMetadataDto>,
});
camel_struct!(pub struct PhoneTransferDto {
    pub id: String, pub thread_id: String, pub title: String, pub message_count: usize, pub preview: String,
});
camel_struct!(pub struct PhonePairedDeviceDto {
    pub name: String, pub id: String, pub device_kind: String,
    pub capabilities: Vec<String>, #[serde(default)] pub has_public_key: bool,
});
camel_struct!(pub struct PhoneCompanionStatusDto {
    pub available: bool, pub device_name: String, pub detected_lan_origin: Option<String>,
    pub saved_tailscale_origin: Option<String>, pub fingerprint: String,
    pub paired_device_name: Option<String>, pub pending_device_name: Option<String>,
    pub request_id: Option<String>, pub inviting: bool, pub has_guardian_bundle: bool,
    pub outbox_count: usize, pub inbox: Vec<PhoneTransferDto>,
    pub approvals: Vec<PhoneRemoteApprovalDto>,
    #[serde(default)] pub devices: Vec<PhonePairedDeviceDto>,
    pub problem: Option<String>,
});
camel_struct!(pub struct PhonePairingInviteDto {
    pub url: String, pub invite: String, pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>, pub fingerprint: String, pub expires_at: String,
});
// Internal Go Helper Wire Payloads (`handoff/server.go`, `handoff/companion.go`)
camel_struct!(@de struct GoTransferMessage { text: String });
camel_struct!(@de struct GoTransfer { id: String, #[serde(rename = "threadID")] thread_id: String, title: String, messages: Vec<GoTransferMessage> });
camel_struct!(@de #[derive(Default)] struct GoStatus {
    #[serde(default)] name: Option<String>, #[serde(default)] pending: Option<String>,
    #[serde(rename = "requestID", default)] request_id: Option<String>,
    #[serde(default)] devices: Vec<PhonePairedDeviceDto>,
    #[serde(default)] inbox: Vec<GoTransfer>, #[serde(default)] outbox: usize,
    #[serde(default)] inviting: bool, #[serde(default)] approvals: Vec<PhoneRemoteApprovalDto>,
    #[serde(default)] has_guardian_bundle: bool,
    #[serde(default)] tailscale_origin: Option<String>,
});
camel_struct!(@de struct GoChatHistoryMessage { role: String, text: String });
camel_struct!(@de struct GoChatTurnRequest {
    #[serde(rename = "turnID")] turn_id: String, #[serde(rename = "threadID", default)] thread_id: Option<String>,
    prompt: String, #[serde(default)] history: Vec<GoChatHistoryMessage>,
    #[serde(default)] model: Option<String>, #[serde(rename = "sharedFolderIDs", default)] shared_folder_ids: Vec<String>,
});
camel_struct!(@de struct GoControlAppsRequest { paused: bool });
camel_struct!(@de struct GoControlEarnRequest { provider: String, action: String });
camel_struct!(@de struct GoControlSecurityProfileRequest { security_profile: String });
camel_struct!(@de struct GoCompanionRequest {
    ticket: String, operation: String,
    #[serde(default)] chat_turn: Option<GoChatTurnRequest>,
    #[serde(default)] control_apps: Option<GoControlAppsRequest>,
    #[serde(default)] control_earn: Option<GoControlEarnRequest>,
    #[serde(default)] control_security_profile: Option<GoControlSecurityProfileRequest>,
    #[serde(default)] raw_payload: Option<Value>,
    #[serde(default)] yield_darkbloom: bool,
});
camel_struct!(@de struct GoCompanionDelivery { request: Option<GoCompanionRequest> });
camel_struct!(@de struct GoScreenRequest { ticket: String, operation: String });
camel_struct!(@de struct GoScreenDelivery { request: Option<GoScreenRequest> });
struct HelperProcess { child: Child, _job: Option<ProcessJobObject>, input: ChildStdin, output: BufReader<ChildStdout> }
impl Drop for HelperProcess { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }
impl HelperProcess {
    fn exchange(&mut self, message: &Value) -> Result<Value, String> {
        serde_json::to_writer(&mut self.input, message).map_err(|e| e.to_string())?;
        self.input.write_all(b"\n").and_then(|_| self.input.flush()).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        (&mut self.output).take(MAX_LINE_BYTES as u64 + 1).read_until(b'\n', &mut buf).map_err(|e| e.to_string())?;
        if buf.is_empty() || buf.len() > MAX_LINE_BYTES { return Err("iPhone companion helper stopped responding.".to_string()); }
        let result: Value = serde_json::from_slice(&buf).map_err(|_| "iPhone companion helper stopped.")?;
        if let Some(reason) = result.get("error").and_then(Value::as_str) { return Err(reason.to_string()); }
        Ok(result)
    }
}
/// Decouples `AppHandle` from headless unit tests (avoids Windows `0xc0000139` under `cargo test --lib`).
type CompanionEmitCallback = Arc<dyn Fn() + Send + Sync>;
pub struct PhoneCompanionRuntime {
    data_dir: PathBuf,
    helper: Mutex<Option<HelperProcess>>,
    wake: Arc<Notify>,
    drain_started: Mutex<bool>,
    app_handle: OnceLock<AppHandle>,
    emit_callback: OnceLock<CompanionEmitCallback>,
}
impl PhoneCompanionRuntime {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(), helper: Mutex::new(None),
            wake: Arc::new(Notify::new()), drain_started: Mutex::new(false),
            app_handle: OnceLock::new(), emit_callback: OnceLock::new(),
        }
    }
    pub fn attach_app_handle(&self, app: AppHandle) {
        let _ = self.app_handle.set(app.clone());
        let _ = self.emit_callback.set(Arc::new(move || { let _ = app.emit(EVENT_PHONE_COMPANION_UPDATED, ()); }));
    }
    pub fn app_handle(&self) -> Option<&AppHandle> { self.app_handle.get() }
    pub fn has_persisted_pairing(&self) -> bool { self.data_dir.join(STORE_FILE).is_file() }
    pub fn shutdown(&self) { if let Ok(mut slot) = self.helper.lock() { *slot = None; } }
    pub fn lock_mesh_on_emergency(&self) {
        if let Ok(mut slot) = self.helper.lock()
            && let Some(proc) = slot.as_mut()
        {
            let _ = proc.exchange(&json!({ "command": "mesh-lock" }));
        }
    }
    fn saved_tailscale_origin(&self) -> Option<String> {
        let raw = fs::read_to_string(self.data_dir.join(TAILSCALE_ORIGIN_FILE)).ok()?;
        let t = raw.trim();
        is_valid_tailscale_origin(t).then(|| t.trim_end_matches('/').to_string())
    }
    fn save_tailscale_origin(&self, origin: Option<&str>) {
        let path = self.data_dir.join(TAILSCALE_ORIGIN_FILE);
        match origin {
            Some(url) if is_valid_tailscale_origin(url) => { let _ = write_owner_only_atomically(&path, url.trim_end_matches('/').as_bytes()); }
            _ => { let _ = fs::remove_file(path); }
        }
    }
    fn load_or_create_key(&self) -> Result<Vec<u8>, String> {
        let (store, key_path) = (SecretStore::new(&self.data_dir), self.data_dir.join(KEY_FILE));
        match fs::read(&key_path) {
            Ok(enc) => store.unprotect(&enc, KEY_DOMAIN).map_err(|e| format!("Could not unlock iPhone companion key: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !self.data_dir.join(STORE_FILE).exists() => {
                let mut raw = vec![0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut raw);
                let enc = store.protect(&raw, KEY_DOMAIN).map_err(|err| format!("Could not save iPhone companion key: {err}"))?;
                write_owner_only_atomically(&key_path, &enc).map_err(|err| format!("Could not persist iPhone companion key: {err}"))?;
                Ok(raw)
            }
            Err(_) => Err("Could not open the sealed iPhone companion key.".to_string()),
        }
    }
    fn public_fingerprint(&self) -> String {
        match self.load_or_create_key() {
            Ok(mut key) => { let fp = derive_companion_fingerprint(&key); key.zeroize(); fp }
            Err(_) => "0000000000000000".to_string(),
        }
    }
    fn resolve_verified_binary(&self) -> Result<PathBuf, String> {
        let located = locate_handoff_sidecar();
        if pins::is_pinned(pins::PINS, pins::HANDOFF) {
            pins::check(pins::PINS, pins::HANDOFF, located.as_deref()).map_err(|(reason, detail)| {
                session_log::note("phone", format!("handoff pin check failed: {detail}"));
                reason.to_string()
            })?;
        }
        located.ok_or_else(|| "Bundled iPhone companion service (`cloak-handoff`) is not installed in this build.".to_string())
    }
    fn exchange_with_helper(&self, request: &Value) -> Result<Value, String> {
        let mut slot = self.helper.lock().map_err(|_| "iPhone companion service is busy.".to_string())?;
        if let Some(proc) = slot.as_mut() && proc.child.try_wait().map_err(|e| e.to_string())?.is_some() { *slot = None; }
        if slot.is_none() {
            let (binary, mut key, device, store_path) = (self.resolve_verified_binary()?, self.load_or_create_key()?, device_display_name(), self.data_dir.join(STORE_FILE));
            if let Some(parent) = store_path.parent() { let _ = fs::create_dir_all(parent); }
            let mut cmd = Command::new(&binary);
            cmd.arg(&store_path).arg(&device).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            crate::platform_io::configure_hidden_std(&mut cmd);
            let mut child = cmd.spawn().map_err(|e| {
                key.zeroize();
                session_log::note("phone", format!("spawn cloak-handoff failed: {e}"));
                "Could not start the bundled iPhone companion service.".to_string()
            })?;
            let job = ProcessJobObject::attach_pid(child.id()).ok();
            let input = child.stdin.take().ok_or_else(|| "iPhone companion stdin unavailable.".to_string())?;
            let output = BufReader::new(child.stdout.take().ok_or_else(|| "iPhone companion stdout unavailable.".to_string())?);
            if let Some(mut stderr) = child.stderr.take() {
                let wake = Arc::clone(&self.wake);
                let _ = std::thread::Builder::new().name("cloak-phone-wake".to_string()).spawn(move || {
                    let mut byte = [0u8; 64];
                    while matches!(stderr.read(&mut byte), Ok(n) if n > 0) { wake.notify_one(); }
                });
            }
            let mut helper = HelperProcess { child, _job: job, input, output };
            let mut key_b64 = BASE64.encode(&key);
            key.zeroize();
            let open_res = helper.exchange(&json!({ "command": "open", "key": key_b64 }));
            key_b64.zeroize();
            open_res?;
            *slot = Some(helper);
        }
        slot.as_mut().ok_or_else(|| "iPhone companion helper unavailable.".to_string())?.exchange(request)
    }
    pub fn ensure_drain_loop(self: &Arc<Self>, runtime: Arc<CloakRuntime>) {
        let Ok(mut started) = self.drain_started.lock() else { return; };
        if *started { return; }
        *started = true;
        drop(started);
        let companion = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            loop {
                companion.wake.notified().await;
                companion.drain_pending_callbacks(&runtime).await;
                if let Some(emit) = companion.emit_callback.get() { emit(); }
            }
        });
    }
    async fn drain_pending_callbacks(&self, runtime: &Arc<CloakRuntime>) {
        for _ in 0..16 {
            let mut handled_any = false;
            if let Ok(raw) = self.helper_command(json!({ "command": "companion-next" }))
                && let Ok(GoCompanionDelivery { request: Some(req) }) = serde_json::from_value(raw)
            {
                handled_any = true;
                let (code, body) = handle_companion_callback(runtime, &req).await;
                let mut resp = json!({ "code": code });
                if let Some(bytes) = body { resp["body"] = Value::String(BASE64.encode(bytes)); }
                let _ = self.helper_command(json!({ "command": "companion-reply", "id": req.ticket, "companionResponse": resp }));
            }
            if let Ok(raw) = self.helper_command(json!({ "command": "screens-next" }))
                && let Ok(GoScreenDelivery { request: Some(req) }) = serde_json::from_value(raw)
            {
                handled_any = true;
                let resp = if req.operation == "folders" {
                    json!({ "code": 200, "body": BASE64.encode(br#"{"folders":[]}"#) })
                } else { json!({ "code": 404 }) };
                let _ = self.helper_command(json!({ "command": "screens-reply", "id": req.ticket, "response": resp }));
            }
            if !handled_any { break; }
        }
    }
    fn helper_command(&self, payload: Value) -> Result<Value, String> { self.exchange_with_helper(&payload) }
    pub fn send_stream_chunk(&self, ticket: &str, text: &str) -> bool {
        if text.is_empty() { return true; }
        self.helper_command(json!({ "command": "companion-stream-chunk", "id": ticket, "text": text }))
            .ok()
            .and_then(|v| v.get("ok").and_then(Value::as_bool))
            .unwrap_or(false)
    }
    fn empty_status(
        &self, available: bool, device_name: String, detected_lan_origin: Option<String>,
        saved_tailscale_origin: Option<String>, fingerprint: String, problem: Option<String>,
    ) -> PhoneCompanionStatusDto {
        PhoneCompanionStatusDto {
            available, device_name, detected_lan_origin, saved_tailscale_origin, fingerprint,
            paired_device_name: None, pending_device_name: None, request_id: None, inviting: false,
            has_guardian_bundle: false, outbox_count: 0, inbox: Vec::new(), approvals: Vec::new(),
            devices: Vec::new(), problem,
        }
    }
    async fn run_cmd(self: &Arc<Self>, payload: Value) -> Result<Value, AppError> {
        let c = Arc::clone(self);
        tokio::task::spawn_blocking(move || c.helper_command(payload))
            .await.map_err(|e| AppError::Runtime(e.to_string()))?.map_err(AppError::Runtime)
    }
    async fn run_cmd_and_status(self: &Arc<Self>, runtime: &Arc<CloakRuntime>, payload: Value, start_if_unpaired: bool, sync_wallets: bool) -> Result<PhoneCompanionStatusDto, AppError> {
        self.run_cmd(payload).await?;
        Ok(self.status(runtime, start_if_unpaired, sync_wallets).await)
    }
    pub async fn status(self: &Arc<Self>, runtime: &Arc<CloakRuntime>, start_if_unpaired: bool, sync_wallets: bool) -> PhoneCompanionStatusDto {
        self.ensure_drain_loop(Arc::clone(runtime));
        let (available, device_name, lan, ts, fp) = (
            locate_handoff_sidecar().is_some(), device_display_name(),
            detect_primary_lan_origin(HANDOFF_DEFAULT_PORT), self.saved_tailscale_origin(), self.public_fingerprint(),
        );
        let helper_running = self.helper.lock().ok().is_some_and(|s| s.is_some());
        if !available || (!start_if_unpaired && !helper_running && !self.has_persisted_pairing()) {
            let problem = (!available).then(|| "iPhone companion helper (`cloak-handoff`) is not bundled in this build.".to_string());
            return self.empty_status(available, device_name, lan, ts, fp, problem);
        }
        let this = Arc::clone(self);
        let raw_status = tokio::task::spawn_blocking(move || this.helper_command(json!({ "command": "status" })))
            .await.unwrap_or_else(|e| Err(e.to_string()));
        match raw_status {
            Ok(val) => {
                let parsed: GoStatus = serde_json::from_value(val).unwrap_or_default();
                if sync_wallets && parsed.name.is_some() && let Ok(summary) = build_redacted_wallet_summary(runtime).await {
                    let _ = self.run_cmd(json!({ "command": "wallets-summary-set", "walletSummary": summary })).await;
                }
                PhoneCompanionStatusDto {
                    available: true, device_name, detected_lan_origin: lan,
                    saved_tailscale_origin: parsed.tailscale_origin.or(ts),
                    fingerprint: fp, paired_device_name: parsed.name, pending_device_name: parsed.pending,
                    request_id: parsed.request_id, inviting: parsed.inviting, has_guardian_bundle: parsed.has_guardian_bundle,
                    outbox_count: parsed.outbox, approvals: parsed.approvals, devices: parsed.devices, problem: None,
                    inbox: parsed.inbox.into_iter().map(|t| PhoneTransferDto {
                        id: t.id, thread_id: t.thread_id, title: t.title, message_count: t.messages.len(),
                        preview: t.messages.last().map(|m| m.text.chars().take(160).collect()).unwrap_or_default(),
                    }).collect(),
                }
            }
            Err(err) => self.empty_status(available, device_name, lan, ts, fp, Some(err)),
        }
    }
}
async fn handle_companion_callback(runtime: &Arc<CloakRuntime>, req: &GoCompanionRequest) -> (u16, Option<Vec<u8>>) {
    match req.operation.as_str() {
        "wallets-summary" => match build_redacted_wallet_summary(runtime).await {
            Ok(s) => serde_json::to_vec(&s).map(|b| (200, Some(b))).unwrap_or((500, None)),
            Err(_) => (503, None),
        },
        "chat-turn" | "chat-stream" => match req.chat_turn.as_ref() {
            Some(turn) => {
                note_darkbloom_yield_for_mesh_turn(&req.operation, req.yield_darkbloom);
                handle_remote_local_chat_turn(runtime, &req.ticket, req.operation == "chat-stream", turn).await
            }
            None => (400, None),
        },
        "mesh-models" => handle_mesh_models(runtime),
        "mesh-embeddings" => {
            note_darkbloom_yield_for_mesh_turn("embeddings", req.yield_darkbloom);
            handle_mesh_embeddings(runtime, req.raw_payload.as_ref()).await
        }
        "mesh-decisions" | "mesh-systemone" => {
            let op = req.operation.strip_prefix("mesh-").unwrap_or("decisions");
            note_darkbloom_yield_for_mesh_turn(op, req.yield_darkbloom);
            handle_mesh_door_bridge(runtime, op, req.raw_payload.as_ref()).await
        }
        "control-status" => serde_json::to_vec(&build_control_status_json(runtime)).map(|b| (200, Some(b))).unwrap_or((500, None)),
        "control-apps" => match req.control_apps.as_ref() {
            Some(body) => {
                let updated = runtime.door_state.update_config(|cfg| cfg.door_paused = body.paused);
                if runtime.save_config_and_sync(&updated).is_err() { return (500, None); }
                runtime.door_nudge.notify_one();
                if let Some(app) = runtime.phone_companion.app_handle() {
                    crate::emit_snapshot(app, runtime);
                }
                serde_json::to_vec(&build_control_status_json(runtime)).map(|b| (200, Some(b))).unwrap_or((500, None))
            }
            None => (400, None),
        },
        "control-earn" => match req.control_earn.as_ref() {
            Some(body) if matches!(body.action.as_str(), "start" | "stop") => {
                let msg = if body.provider == "antseed" {
                    "Antseed P2P serving is not enabled in this Cloak Desktop version yet."
                } else {
                    "Idle compute earning is currently available on macOS 27+ Apple silicon."
                };
                (501, serde_json::to_vec(&json!({ "error": "provider_not_enabled", "message": msg })).ok())
            }
            Some(_) | None => (400, None),
        },
        "control-security-profile" => match req.control_security_profile.as_ref() {
            Some(body) if body.security_profile == "localOnly" => {
                let updated = runtime.door_state.update_config(|cfg| {
                    cfg.set_security_profile(SecurityProfile::LocalOnly);
                    crate::enforce_core_profile_invariants(cfg);
                });
                runtime.trust_state.clear_checks();
                if runtime.save_config_and_sync(&updated).is_err() { return (500, None); }
                if let Some(app) = runtime.phone_companion.app_handle()
                    && let Some(control) = app.try_state::<Arc<crate::control::Control>>()
                {
                    control.force_local_only().await;
                } else {
                    let rt = Arc::clone(runtime);
                    let _ = tokio::task::spawn_blocking(move || { let _ = rt.stop_tor_daemon_internal(); let _ = rt.stop_zkapi_vm_internal(); }).await;
                    runtime.invalidate_sender_client().await;
                    let _ = runtime.shred_kv_cache_internal();
                    runtime.phone_companion.lock_mesh_on_emergency();
                    runtime.door_nudge.notify_one();
                }
                serde_json::to_vec(&build_control_status_json(runtime)).map(|b| (200, Some(b))).unwrap_or((500, None))
            }
            Some(_) => (403, serde_json::to_vec(&json!({
                "error": "security_profile_escalation_blocked",
                "message": "Remote mobile control can only lock Cloak Desktop to Local only.",
            })).ok()),
            None => (400, None),
        },
        _ => (404, None),
    }
}
fn desktop_platform_wire_name() -> &'static str {
    if cfg!(windows) { "windows" } else if cfg!(target_os = "linux") { "linux" } else if cfg!(target_os = "macos") { "macos" } else { "unknown" }
}
pub fn local_chat_route_wire_name() -> &'static str {
    if cfg!(windows) { "cloak_windows_local" }
    else if cfg!(target_os = "linux") { "cloak_linux_local" }
    else { "cloak_mac_local" }
}
fn desktop_keyboard_presence(runtime: &Arc<CloakRuntime>) -> (bool, u64) {
    if runtime.phone_companion.app_handle().is_some_and(|app| app.webview_windows().values().any(|w| w.is_focused().unwrap_or(false))) {
        return (true, 0);
    }
    let idle = runtime.door_state.list_recent_activity().first()
        .map(|e| (Utc::now() - e.timestamp).num_seconds().max(0) as u64).unwrap_or(60);
    (idle < 45, idle)
}
fn build_control_status_json(runtime: &Arc<CloakRuntime>) -> Value {
    let cfg = runtime.door_state.config();
    let app_count = runtime.door_state.list_apps().len();
    let (active_at_keyboard, idle_seconds) = desktop_keyboard_presence(runtime);
    json!({
        "version": 1,
        "platform": desktop_platform_wire_name(),
        "deviceName": device_display_name(),
        "securityProfile": security_profile_wire_name(cfg.security_profile()),
        "appsPaused": cfg.door_paused,
        "connectedAppCount": app_count,
        "activeAtKeyboard": active_at_keyboard,
        "idleSeconds": idle_seconds,
        "earn": {
            "providers": [
                {
                    "id": "darkbloom", "name": "Darkbloom", "status": "unavailable", "canControl": false,
                    "pausedByQoS": false, "requestsServed": 0,
                    "settlement": "0% Regents cut · EigenLayer",
                    "detail": "Idle compute serving currently requires macOS 27+ Apple silicon"
                },
                {
                    "id": "antseed", "name": "Antseed", "status": "coming_soon", "canControl": false,
                    "pausedByQoS": false, "requestsServed": 0,
                    "settlement": "P2P USDC on Base",
                    "detail": "Peer-to-peer AI inference marketplace"
                }
            ]
        },
        "updatedAt": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
    })
}
pub fn note_darkbloom_yield_for_mesh_turn(operation: &str, requested: bool) -> bool {
    if requested {
        session_log::note("mesh", format!("Darkbloom idle-earn yield hook invoked for mesh {operation}"));
    }
    false
}
fn handle_mesh_models(runtime: &Arc<CloakRuntime>) -> (u16, Option<Vec<u8>>) {
    let Ok(enhanced) = runtime.local_models_enhanced_internal() else { return (503, None); };
    let loaded_id = runtime.managed_llama.status().model_id;
    let models: Vec<Value> = enhanced.catalog.models.into_iter().filter(|m| m.installed).map(|m| {
        let mut caps = m.gguf_capabilities.clone();
        if m.has_vision_mmproj && !caps.iter().any(|c| c == "vision") { caps.push("vision".into()); }
        if caps.is_empty() { caps.push("chat".into()); }
        json!({
            "id": m.id, "name": sanitize_model_label(&m.name), "family": m.role,
            "sizeBytes": m.total_bytes, "loaded": loaded_id.as_deref() == Some(m.id.as_str()),
            "pinned": m.pinned, "capabilities": caps, "quant": m.quant,
        })
    }).collect();
    let payload = json!({ "models": models });
    match serde_json::to_vec(&payload) {
        Ok(b) if !contains_forbidden_leak(&String::from_utf8_lossy(&b)) => (200, Some(b)),
        _ => (500, None),
    }
}
async fn handle_mesh_embeddings(runtime: &Arc<CloakRuntime>, payload: Option<&Value>) -> (u16, Option<Vec<u8>>) {
    let Some(body) = payload.and_then(|v| serde_json::to_vec(v).ok()) else { return (400, None); };
    let base = runtime.managed_llama.status().base_url
        .or_else(|| runtime.door_state.config().local_server_url.clone());
    let Some(url) = base else {
        return (503, serde_json::to_vec(&json!({ "error": "No local model server is running for embeddings." })).ok());
    };
    let Ok(client) = LocalLoopbackClient::new(url) else { return (503, None); };
    match client.embeddings(&body).await {
        Ok(raw) if !contains_forbidden_leak(&String::from_utf8_lossy(&raw)) => (200, Some(raw)),
        Ok(_) => (500, serde_json::to_vec(&json!({ "error": "Embeddings response blocked by leak guard." })).ok()),
        Err(e) => (503, serde_json::to_vec(&json!({ "error": sanitize_model_label(&e.to_string()) })).ok()),
    }
}
async fn handle_mesh_door_bridge(runtime: &Arc<CloakRuntime>, op: &str, payload: Option<&Value>) -> (u16, Option<Vec<u8>>) {
    let Some(body) = payload.and_then(|v| serde_json::to_vec(v).ok()) else { return (400, None); };
    let crate::contract::DoorStateDto::Open { port } = runtime.door() else {
        return (503, serde_json::to_vec(&json!({ "error": "Cloak Door is not listening locally." })).ok());
    };
    let Ok(http) = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30)).build() else { return (500, None); };
    let url = format!("http://127.0.0.1:{port}/v1/{op}");
    match http.post(&url).header("Content-Type", "application/json").body(body).send().await {
        Ok(resp) => {
            let code = resp.status().as_u16();
            match resp.bytes().await {
                Ok(b) if !contains_forbidden_leak(&String::from_utf8_lossy(&b)) => (code, Some(b.to_vec())),
                _ => (500, serde_json::to_vec(&json!({ "error": "Response blocked by leak guard." })).ok()),
            }
        }
        Err(_) => (503, serde_json::to_vec(&json!({ "error": "Local decision engine unreachable." })).ok()),
    }
}
async fn handle_remote_local_chat_turn(
    runtime: &Arc<CloakRuntime>,
    ticket: &str,
    stream_deltas: bool,
    turn: &GoChatTurnRequest,
) -> (u16, Option<Vec<u8>>) {
    if !turn.shared_folder_ids.is_empty() {
        return (403, serde_json::to_vec(&json!({ "error": "Shared folder access is not enabled on this PC." })).ok());
    }
    let started = Instant::now();
    let cfg = runtime.door_state.config();
    let requested_model = turn.model.as_deref().map(str::trim).filter(|m| !m.is_empty()).map(str::to_string)
        .or_else(|| cfg.chat_models.get(&CoreDoorRoute::Local).cloned().filter(|m| !m.trim().is_empty()))
        .or_else(|| runtime.managed_llama.status().model_name)
        .unwrap_or_else(|| cfg.default_model.clone());
    let history: Vec<ChatHistoryMessage> = turn.history.iter().filter_map(|m| Some(ChatHistoryMessage {
        role: match m.role.as_str() { "user" => ChatRole::User, "assistant" => ChatRole::Assistant, _ => return None },
        content: m.text.clone(), reworded: None, attachments: Vec::new(),
    })).collect();
    let local_context = local_memory::build_local_context_prefix(&runtime.data_dir, &cfg);
    let messages = local_chat_messages(local_context.as_deref(), None, &history, &turn.prompt, &[]);
    let mut stream_open = stream_deltas;
    let reply = dispatch_local_loopback(runtime, &cfg, &requested_model, &messages, 0, |delta| {
        if stream_open && !delta.is_empty() && !runtime.phone_companion.send_stream_chunk(ticket, delta) {
            stream_open = false;
        }
    }).await;
    if reply.failure.is_some() || reply.stopped {
        let safe_err = if contains_forbidden_leak(&reply.reply) {
            "Start a local model in Local Models on your PC, then try again.".to_string()
        } else { reply.reply };
        return (503, serde_json::to_vec(&json!({ "error": safe_err })).ok());
    }
    let thread_id = turn.thread_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| turn.turn_id.clone());
    let body = json!({
        "turnID": turn.turn_id, "threadID": thread_id, "answer": reply.reply,
        "model": sanitize_model_label(&reply.model), "route": local_chat_route_wire_name(),
        "securityProfile": security_profile_wire_name(cfg.security_profile()),
        "groundedFolderNames": [], "latencyMs": started.elapsed().as_millis() as i64,
        "completedAt": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    });
    serde_json::to_vec(&body).map(|b| (200, Some(b))).unwrap_or((500, None))
}
pub(crate) async fn build_redacted_wallet_summary(runtime: &Arc<CloakRuntime>) -> Result<Value, String> {
    let cfg = runtime.door_state.config();
    let (profile, device_name, generated_at) = (cfg.security_profile(), device_display_name(), Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    if profile != SecurityProfile::PrivateCloud {
        return Ok(build_restricted_wallet_summary_json(&device_name, &generated_at, profile));
    }
    let (tempo_addr, surplus_addr, venice_addr, arc_addr, has_venice_key, has_surplus_key) = {
        let g = runtime.credentials.lock().map_err(|_| "Credential store unavailable.".to_string())?;
        (sanitized_address(g.wallet_address_for_kind(WalletKind::Tempo)),
         sanitized_address(g.wallet_address_for_kind(WalletKind::Surplus)),
         sanitized_address(g.wallet_address_for_kind(WalletKind::Venice)),
         sanitized_address(g.wallet_address_for_kind(WalletKind::Arc)),
         g.has_venice_key(), g.has_surplus_key())
    };
    let pending_cctp_burns = runtime.arc_bridge_journal.lock().map(|j| j.snapshot().pending_cctp_burns.len()).unwrap_or(0);
    let (mut b_wallet, mut b_dep, mut v_wallet, mut arc_erc20) = (0u64, 0u64, 0u64, 0u64);
    if cfg.wallet_terms_accepted() {
        let _ = tokio::time::timeout(Duration::from_millis(2500), async {
            if (tempo_addr.is_some() || venice_addr.is_some()) && let Ok(sender) = runtime.ensure_sender_client().await {
                if let Some(ref addr) = tempo_addr && let Ok(s) = sender.read_tempo_balance(addr, runtime.load_tempo_deposit()).await {
                    (b_wallet, b_dep) = (s.balance_micro_usd, s.deposit_remaining_micro_usd);
                }
                if let Some(ref addr) = venice_addr && let Ok(m) = sender.read_venice_base_balance(addr).await { v_wallet = m; }
            }
            if let Some(ref addr) = arc_addr && let Ok(h) = runtime.helper_sender().await && let Ok(s) = h.read_arc_balance(addr).await {
                arc_erc20 = s.erc20_micro_usd;
            }
        }).await;
    }
    let b_total = b_wallet.saturating_add(b_dep);
    let b_status = match tempo_addr.as_deref() { None => "not_created", Some(_) if b_total < 1_000_000 => "low", Some(_) => "ready" };
    let s_billing = if has_surplus_key && surplus_addr.is_none() { "api_key" } else { "wallet" };
    let s_status = if s_billing == "api_key" { if has_surplus_key { "ready" } else { "not_created" } }
        else if surplus_addr.is_some() { "low" } else { "not_created" };
    let v_billing = match cfg.venice_pays { VenicePays::Key => "api_key", VenicePays::Wallet => "wallet" };
    let v_status = if v_billing == "api_key" { if has_venice_key { "ready" } else { "not_created" } }
        else { match venice_addr.as_deref() { None => "not_created", Some(_) if v_wallet < 1_000_000 => "low", Some(_) => "ready" } };
    let arc_status = if arc_addr.is_none() { "not_created" } else if pending_cctp_burns > 0 { "pending_attestation" } else { "idle" };
    let total_spendable = b_total.saturating_add(v_wallet).saturating_add(arc_erc20);
    let payload = build_wallet_summary_json(
        &device_name, &generated_at, "privateCloud", total_spendable, &format_micro_usd(total_spendable), total_spendable < 1_000_000,
        (b_status, tempo_addr.as_deref(), b_wallet, b_dep, b_total),
        (s_status, s_billing, surplus_addr.as_deref()),
        (v_status, v_billing, venice_addr.as_deref(), v_wallet),
        (arc_status, arc_addr.as_deref(), arc_erc20, pending_cctp_burns),
    );
    if contains_forbidden_leak(&serde_json::to_string(&payload).map_err(|e| e.to_string())?) {
        return Err("Refused to export wallet summary containing sensitive data.".to_string());
    }
    Ok(payload)
}
#[allow(clippy::too_many_arguments)]
fn build_wallet_summary_json(
    device_name: &str, generated_at: &str, security_profile: &str,
    total_spendable: u64, formatted_total: &str, is_low_balance: bool,
    (b_st, tempo, b_w, b_d, b_tot): (&str, Option<&str>, u64, u64, u64),
    (s_st, s_bill, surplus): (&str, &str, Option<&str>),
    (v_st, v_bill, venice, v_w): (&str, &str, Option<&str>, u64),
    (a_st, arc, a_erc20, a_burns): (&str, Option<&str>, u64, usize),
) -> Value {
    json!({
        "version": 1, "generatedAt": generated_at, "deviceName": device_name, "securityProfile": security_profile,
        "totalSpendableMicroUSD": total_spendable, "formattedTotalUSD": formatted_total, "isLowBalance": is_low_balance,
        "boundless": { "status": b_st, "chainID": 4217u64, "network": "Tempo", "asset": "USDC.e", "depositAddress": tempo,
            "walletBalanceMicroUSD": b_w, "activeDepositMicroUSD": b_d, "totalMicroUSD": b_tot, "canRefill": tempo.is_some() },
        "surplus": { "status": s_st, "billingMode": s_bill, "chainID": 8453u64, "network": "Base", "asset": "USDC",
            "depositAddress": surplus, "walletBalanceMicroUSD": 0u64, "apiCreditMicroUSD": 0u64, "totalMicroUSD": 0u64, "canRefill": surplus.is_some() },
        "venice": { "status": v_st, "billingMode": v_bill, "chainID": 8453u64, "network": "Base", "asset": "USDC",
            "depositAddress": venice, "walletBalanceMicroUSD": v_w, "usdCreditMicroUSD": 0u64, "diemCreditMicroUSD": 0u64,
            "totalMicroUSD": v_w, "canRefill": venice.is_some() },
        "arc": { "status": a_st, "chainID": 5042u64, "network": "Arc", "asset": "USDC", "depositAddress": arc,
            "erc20BalanceMicroUSD": a_erc20, "gatewayBalanceMicroUSD": 0u64, "totalMicroUSD": a_erc20,
            "pendingCCTPBurns": a_burns, "bridgeAvailable": arc.is_some(), "canRefill": arc.is_some() },
        "shielded": { "status": "not_configured", "network": "Ethereum", "chainID": 1u64, "torPosture": "offline",
            "noteCount": 0, "shieldedBalanceText": Value::Null, "isAvailable": false }
    })
}
fn build_restricted_wallet_summary_json(device_name: &str, generated_at: &str, profile: SecurityProfile) -> Value {
    build_wallet_summary_json(
        device_name, generated_at, security_profile_wire_name(profile), 0, "$0.00", false,
        ("disabled", None, 0, 0, 0), ("disabled", "wallet", None), ("disabled", "wallet", None, 0), ("disabled", None, 0, 0),
    )
}
// Pure helpers
pub fn security_profile_wire_name(profile: SecurityProfile) -> &'static str {
    match profile { SecurityProfile::LocalOnly => "localOnly", SecurityProfile::AnonCloud => "anonCloud", SecurityProfile::PrivateCloud => "privateCloud" }
}
pub fn derive_companion_fingerprint(key: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b"cloak-companion-public-fp-v1:");
    h.update(key);
    hex::encode(&h.finalize()[..8])
}
pub fn detect_primary_lan_ipv4() -> Option<Ipv4Addr> {
    for probe in ["1.1.1.1:80", "192.168.0.1:80", "10.0.0.1:80", "172.16.0.1:80"] {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { continue; };
        if sock.connect(probe).is_ok() && let Ok(SocketAddr::V4(addr)) = sock.local_addr() && is_usable_lan_ipv4(*addr.ip()) {
            return Some(*addr.ip());
        }
    }
    None
}
pub fn detect_primary_lan_origin(port: u16) -> Option<String> { detect_primary_lan_ipv4().map(|ip| format!("http://{ip}:{port}")) }
pub fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() { return false; }
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 100 && (64..=127).contains(&b))
}
pub fn is_valid_tailscale_origin(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() || t.len() > 512 { return false; }
    let Ok(p) = reqwest::Url::parse(t) else { return false; };
    p.scheme() == "https" && p.username().is_empty() && p.password().is_none() && p.query().is_none()
        && p.fragment().is_none() && matches!(p.path(), "" | "/")
        && p.host_str().is_some_and(|h| { let l = h.to_ascii_lowercase(); l.ends_with(".ts.net") && l.len() > ".ts.net".len() })
}
pub fn compute_vault_envelope_sha256(env: &VaultEnvelope) -> String {
    let canonical = format!("{}|{}|{}|{}|{}|{}", env.format, env.version, env.kdf, env.rounds, env.salt_base64, env.ciphertext_base64);
    hex::encode(Sha256::digest(canonical.as_bytes()))
}
pub fn contains_forbidden_leak(raw: &str) -> bool {
    let norm = raw.to_ascii_lowercase().replace("\\/", "/").replace("\\\\", "/").replace('\\', "/");
    const FRAGS: &[&str] = &[
        "/users/", "/library/", "/volumes/", "/private/var/", "c:/users/", "/appdata/", "c:/programdata/",
        "/home/", "/root/", "file://", "~/", "privatekeyhex", "private_key", "seedphrase", "seed_phrase",
        "mnemonic", "nsec1", "xprv", "\"sk-", "\"inf_", "\"vk-",
    ];
    if FRAGS.iter().any(|f| norm.contains(f)) { return true; }
    raw.as_bytes().windows(66).any(|w| w[0] == b'0' && matches!(w[1], b'x' | b'X') && w[2..].iter().all(u8::is_ascii_hexdigit))
}
fn sanitized_address(raw: Option<&str>) -> Option<String> { raw.filter(|a| is_valid_evm_address(a)).map(str::to_string) }
fn sanitize_model_label(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || contains_forbidden_leak(t) { return "Local Model".to_string(); }
    t.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or("Local Model").chars().take(120).collect()
}
fn device_display_name() -> String {
    let fallback = if cfg!(windows) { "Cloak on Windows" } else if cfg!(target_os = "linux") { "Cloak on Linux" } else { "Cloak Desktop" };
    let name = crate::platform_io::host_device_name(fallback);
    if contains_forbidden_leak(&name) { fallback.to_string() } else { name }
}
fn wallet_kind_wire_name(kind: WalletKind) -> &'static str {
    match kind { WalletKind::Venice => "venice", WalletKind::Surplus => "surplus", WalletKind::Tempo => "tempo", WalletKind::Arc => "arc" }
}
fn build_guardian_bundle_value(entries: &[VaultEntry], passphrase: &str, device_name: &str, rounds: u32) -> Result<Value, AppError> {
    let now = Utc::now();
    let sealed_bytes = WalletRecoveryVault::seal(entries, passphrase, rounds, now).map_err(|e| AppError::Vault(e.to_string()))?;
    let envelope: VaultEnvelope = serde_json::from_slice(&sealed_bytes)
        .map_err(|e| AppError::Vault(format!("Could not parse sealed vault envelope: {e}")))?;
    let (mut wallet_kinds, mut wallet_addresses) = (Vec::with_capacity(entries.len()), HashMap::with_capacity(entries.len()));
    for e in entries {
        let k = wallet_kind_wire_name(e.kind).to_string();
        wallet_kinds.push(k.clone());
        wallet_addresses.insert(k, e.address.clone());
    }
    let bundle = json!({
        "schemaVersion": 1, "bundleID": Uuid::new_v4().to_string(), "deviceName": device_name,
        "createdAt": now.to_rfc3339_opts(SecondsFormat::Secs, true), "walletKinds": wallet_kinds,
        "walletAddresses": wallet_addresses, "envelopeSHA256": compute_vault_envelope_sha256(&envelope), "envelope": envelope,
    });
    if contains_forbidden_leak(&serde_json::to_string(&bundle).map_err(|e| AppError::Vault(e.to_string()))?) {
        return Err(AppError::Vault("Guardian bundle failed redaction check.".to_string()));
    }
    Ok(bundle)
}
// Tauri v2 IPC Commands (Shared Windows + Linux)
tauri_rt_cmd!(pub get_phone_companion_status(sync_wallets: Option<bool>) -> PhoneCompanionStatusDto, |rt| Ok(rt.phone_companion.status(rt, false, sync_wallets.unwrap_or(false)).await));
tauri_rt_cmd!(pub create_phone_pairing_invite(tailscale_origin: Option<String>) -> PhonePairingInviteDto, |rt| {
    rt.phone_companion.ensure_drain_loop(Arc::clone(rt));
    let clean_ts = match tailscale_origin.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if is_valid_tailscale_origin(raw) => Some(raw.trim_end_matches('/').to_string()),
        Some(_) => return Err(AppError::InvalidInput("Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing).".to_string())),
        None => None,
    };
    rt.phone_companion.save_tailscale_origin(clean_ts.as_deref());
    let lan_origin = detect_primary_lan_origin(HANDOFF_DEFAULT_PORT);
    if lan_origin.is_none() && clean_ts.is_none() {
        return Err(AppError::InvalidInput("Connect to Wi-Fi / LAN or enter this PC's HTTPS Tailscale address.".to_string()));
    }
    let fingerprint = rt.phone_companion.public_fingerprint();
    let mut cmd = json!({ "command": "invite", "fingerprint": fingerprint });
    if let Some(ref lan) = lan_origin { cmd["lan"] = Value::String(lan.clone()); }
    if let Some(ref ts) = clean_ts { cmd["server"] = Value::String(ts.clone()); }
    let res = rt.phone_companion.run_cmd(cmd).await?;
    let url = res.get("url").and_then(Value::as_str).ok_or_else(|| AppError::Runtime("Pairing URL missing from handoff response.".to_string()))?.to_string();
    Ok(PhonePairingInviteDto {
        url, invite: res.get("invite").and_then(Value::as_str).unwrap_or_default().to_string(),
        lan_origin, tailscale_origin: clean_ts, fingerprint,
        expires_at: res.get("expiresAt").and_then(Value::as_str).unwrap_or_default().to_string(),
    })
});
tauri_rt_cmd!(pub approve_phone_pairing(request_id: String) -> PhoneCompanionStatusDto, |rt| {
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "approve", "id": request_id }), true, true).await
});
tauri_rt_cmd!(pub revoke_phone_pairing() -> PhoneCompanionStatusDto, |rt| {
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "revoke" }), false, false).await
});
tauri_rt_cmd!(pub stage_phone_guardian_vault(passphrase: String) -> PhoneCompanionStatusDto, |rt| {
    if passphrase.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
        return Err(AppError::InvalidInput(format!("Use a recovery passphrase of at least {} characters.", WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH)));
    }
    let entries: Vec<VaultEntry> = {
        let g = lock_state(&rt.credentials)?;
        WalletKind::ALL.into_iter().filter_map(|k| Some(VaultEntry::new(
            k, g.wallet_address_for_kind(k)?.to_string(), g.wallet_private_key_for_kind(k)?.to_string(),
        ))).collect()
    };
    if entries.is_empty() {
        return Err(AppError::InvalidInput("Create at least one local wallet in Funds before syncing an iPhone Guardian backup.".to_string()));
    }
    let device_name = device_display_name();
    let bundle = tokio::task::spawn_blocking(move || build_guardian_bundle_value(&entries, &passphrase, &device_name, WalletRecoveryVault::DEFAULT_ROUNDS))
        .await.map_err(|e| AppError::Runtime(e.to_string()))??;
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "vault-guardian-set", "guardianBundle": bundle }), true, false).await
});
tauri_rt_cmd!(pub clear_phone_guardian_vault() -> PhoneCompanionStatusDto, |rt| {
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "vault-guardian-clear" }), true, false).await
});
tauri_rt_cmd!(pub cancel_phone_approval(approval_id: String) -> PhoneCompanionStatusDto, |rt| {
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "approval-cancel", "id": approval_id }), true, false).await
});
tauri_rt_cmd!(pub ack_phone_transfer(transfer_id: String) -> PhoneCompanionStatusDto, |rt| {
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "ack", "id": transfer_id }), true, false).await
});
tauri_rt_cmd!(pub list_mesh_peers() -> Vec<MeshPeerConfig>, |rt| Ok(rt.mesh_peers.list()));
tauri_rt_cmd!(pub pair_mesh_peer(peer: MeshPeerConfig) -> MeshPeerConfig, |rt| {
    rt.mesh_peers.pair(peer).map_err(|e| AppError::InvalidInput(e.to_string()))
});
tauri_rt_cmd!(pub unpair_mesh_peer(peer_id: String) -> bool, |rt| {
    rt.mesh_peers.unpair(peer_id.trim()).map_err(|e| AppError::InvalidInput(e.to_string()))
});
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_tailscale_origins_strictly() {
        for ok in ["https://workstation.tail1234.ts.net", "https://pc.tail1234.ts.net:8443/"] { assert!(is_valid_tailscale_origin(ok)); }
        for bad in ["http://pc.tail1234.ts.net:8443", "https://evil.example.com", "https://user:pass@pc.tail1234.ts.net", "https://pc.tail1234.ts.net/path", "https://.ts.net"] {
            assert!(!is_valid_tailscale_origin(bad));
        }
    }
    #[test]
    fn validates_usable_lan_ipv4_addresses() {
        for ip in [(192,168,1,42), (10,0,12,5), (172,20,1,8), (100,101,102,103)] { assert!(is_usable_lan_ipv4(Ipv4Addr::new(ip.0, ip.1, ip.2, ip.3))); }
        for ip in [(127,0,0,1), (169,254,1,1), (8,8,8,8)] { assert!(!is_usable_lan_ipv4(Ipv4Addr::new(ip.0, ip.1, ip.2, ip.3))); }
    }
    #[test]
    fn leak_guard_blocks_windows_linux_macos_paths_and_private_keys() {
        for bad in [r"C:\Users\alice\AppData\Local\Cloak", r#"{"model":"C:\\Users\\alice\\qwen.gguf"}"#, "/home/alice/.config/regents-cloak",
            "/Users/alice/Library/Application Support", "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"] {
            assert!(contains_forbidden_leak(bad));
        }
        assert!(!contains_forbidden_leak("0x71C7656EC7ab88b098defB751B7401B5f6d8976F") && !contains_forbidden_leak("Workstation-Win11"));
    }
    #[test]
    fn fingerprint_is_16_lowercase_hex_chars() {
        let fp = derive_companion_fingerprint(&[0x42u8; 32]);
        assert_eq!(fp.len(), 16);
        assert!(fp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    }
    #[test]
    fn guardian_bundle_checksum_and_redaction_match_handoff_and_ios() {
        let entry = |kind, key: &str| {
            let bytes: [u8; 32] = hex::decode(&key[2..]).unwrap().try_into().unwrap();
            VaultEntry::new(kind, cloak_core::derive_evm_address_from_key(&bytes).unwrap(), key)
        };
        let entries = vec![
            entry(WalletKind::Venice, "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
            entry(WalletKind::Tempo, "0xfedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"),
        ];
        let bundle = build_guardian_bundle_value(&entries, "correct-horse-battery-staple", "Workstation-Win11", 100_000).expect("builds");
        let env: VaultEnvelope = serde_json::from_value(bundle["envelope"].clone()).unwrap();
        assert_eq!((env.format.as_str(), env.kdf.as_str(), env.version), ("regents-cloak-wallet-vault", "pbkdf2-hmac-sha512", 1));
        assert_eq!(bundle["envelopeSHA256"].as_str().unwrap(), compute_vault_envelope_sha256(&env));
        assert!(!contains_forbidden_leak(&serde_json::to_string(&bundle).unwrap()));
    }
    #[test]
    fn restricted_security_profiles_disable_all_cloud_wallets() {
        for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let val = build_restricted_wallet_summary_json("Workstation-Win11", "2026-12-06T23:50:00Z", profile);
            assert_eq!(val["totalSpendableMicroUSD"].as_u64(), Some(0));
            assert!(val["boundless"]["depositAddress"].is_null());
            for k in ["boundless", "surplus", "venice", "arc"] { assert_eq!(val[k]["status"].as_str(), Some("disabled")); }
            assert!(!contains_forbidden_leak(&val.to_string()));
        }
    }
    #[test]
    fn local_chat_route_matches_current_platform() {
        let expected = if cfg!(windows) { "cloak_windows_local" }
            else if cfg!(target_os = "linux") { "cloak_linux_local" }
            else { "cloak_mac_local" };
        assert_eq!(local_chat_route_wire_name(), expected);
    }
}
