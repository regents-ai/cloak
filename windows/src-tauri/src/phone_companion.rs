//! Regents iOS 3.0 Companion (`cloak-handoff` v2) supervisor & IPC bridge for Windows & Linux:
//! SHA-256-pinned sidecar over stdio JSON lines, sealed key storage, fail-closed SecurityProfile,
//! loopback-only iPhone chat routing, and memory-zeroized Guardian `.cloakvault` envelopes.

use std::{
    collections::HashMap, fs, io::{BufRead, BufReader, Read, Write}, net::{Ipv4Addr, SocketAddr, UdpSocket},
    path::{Path, PathBuf}, process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use chrono::{SecondsFormat, Utc};
use cloak_core::{
    DoorRoute as CoreDoorRoute, ProcessJobObject, SecurityProfile, TaskmarketController, VaultEntry, VaultEnvelope, VenicePays,
    WalletKind, WalletRecoveryVault, companion_resolve_taskmarket_approval_with_runtime, companion_taskmarket_control,
    companion_taskmarket_status, companion_taskmarket_task_action, format_micro_usd, is_valid_evm_address, write_owner_only_atomically,
};
use cloak_door::{LocalLoopbackClient, MeshPeerConfig, locate_handoff_sidecar};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;
use uuid::Uuid;
use zeroize::Zeroize;
use crate::contract::{ChatHistoryMessage, ChatRole};
use crate::{AppError, CloakRuntime, dispatch_local_loopback, local_chat_messages, local_memory, lock_state, pins, platform_io, session_log};

pub const EVENT_PHONE_COMPANION_UPDATED: &str = "cloak://phone-companion-updated";
pub const HANDOFF_DEFAULT_PORT: u16 = 17654;
const KEY_DOMAIN: &[u8] = b"regents-cloak/phone-handoff/key/v1";
const KEY_FILE: &str = "phone-handoff.key";
const STORE_FILE: &str = "phone-handoff.sealed";
const TAILSCALE_ORIGIN_FILE: &str = "phone-handoff-tailscale.txt";
const MAX_LINE_BYTES: usize = 24 * 1024 * 1024;
const MAX_INFLIGHT_COMPANION_TASKS: usize = 8;

// Public IPC DTOs
camel_struct!(#[derive(Default)] #[serde(default)] pub struct PhoneApprovalPrivacyMetadataDto {
    pub protocol_badge: Option<String>, pub asp_status: Option<String>, pub asp_root: Option<String>,
    pub proof_commitment: Option<String>, pub relayer_fee_formatted: Option<String>, pub pq_scheme: Option<String>,
    pub frame_nonce: Option<u64>, pub tor_routed: Option<bool>, pub spend_guardrail_cap: Option<String>, pub formal_model_ref: Option<String>,
});
camel_struct!(pub struct PhoneRemoteApprovalDto {
    pub id: String, pub kind: String, pub title: String, pub summary: String,
    #[serde(alias = "amountMicroUSD")] pub amount_micro_usd: u64, pub formatted_amount: String,
    pub source_rail: String, pub destination_rail: String, pub reason: String, pub status: String,
    pub created_at: String, pub expires_at: String, #[serde(default)] pub privacy_metadata: Option<PhoneApprovalPrivacyMetadataDto>,
});
camel_struct!(pub struct PhoneTransferDto { pub id: String, pub thread_id: String, pub title: String, pub message_count: usize, pub preview: String });
camel_struct!(pub struct PhonePairedDeviceDto { pub name: String, pub id: String, pub device_kind: String, pub capabilities: Vec<String>, #[serde(default)] pub has_public_key: bool });
camel_struct!(pub struct PhoneCompanionStatusDto {
    pub available: bool, pub device_name: String, pub detected_lan_origin: Option<String>, pub saved_tailscale_origin: Option<String>,
    pub fingerprint: String, pub paired_device_name: Option<String>, pub pending_device_name: Option<String>, pub request_id: Option<String>,
    pub inviting: bool, pub has_guardian_bundle: bool, pub outbox_count: usize, pub inbox: Vec<PhoneTransferDto>,
    pub approvals: Vec<PhoneRemoteApprovalDto>, #[serde(default)] pub devices: Vec<PhonePairedDeviceDto>, pub problem: Option<String>,
});
camel_struct!(pub struct PhonePairingInviteDto {
    pub url: String, pub invite: String, pub lan_origin: Option<String>, pub tailscale_origin: Option<String>,
    pub fingerprint: String, pub expires_at: String, #[serde(default, skip_serializing_if = "Option::is_none")] pub spki_pin: Option<String>,
});

// Internal Go helper wire payloads
camel_struct!(@de struct GoTransferMessage { text: String });
camel_struct!(@de struct GoTransfer { id: String, #[serde(rename = "threadID")] thread_id: String, title: String, messages: Vec<GoTransferMessage> });
camel_struct!(@de #[derive(Default)] #[serde(default)] struct GoStatus {
    name: Option<String>, pending: Option<String>, #[serde(rename = "requestID")] request_id: Option<String>,
    devices: Vec<PhonePairedDeviceDto>, inbox: Vec<GoTransfer>, outbox: usize, inviting: bool,
    approvals: Vec<PhoneRemoteApprovalDto>, has_guardian_bundle: bool, tailscale_origin: Option<String>,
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
camel_struct!(@de #[derive(Default)] #[serde(default)] struct GoControlTaskmarketRequest { action: Option<String>, auto_accept: Option<bool> });
camel_struct!(@de struct GoControlTaskmarketTaskActionRequest { task_id: String, action: String });
camel_struct!(@de #[derive(Default)] #[serde(default)] struct GoControlTaskmarketTasksRequest { limit: usize, cursor: Option<String> });
camel_struct!(@de struct GoCompanionRequest {
    ticket: String, operation: String, #[serde(default)] chat_turn: Option<GoChatTurnRequest>,
    #[serde(default)] control_apps: Option<GoControlAppsRequest>, #[serde(default)] control_earn: Option<GoControlEarnRequest>,
    #[serde(default)] control_security_profile: Option<GoControlSecurityProfileRequest>,
    #[serde(default)] control_taskmarket: Option<GoControlTaskmarketRequest>,
    #[serde(default)] control_taskmarket_task_action: Option<GoControlTaskmarketTaskActionRequest>,
    #[serde(default)] control_taskmarket_tasks: Option<GoControlTaskmarketTasksRequest>,
    #[serde(default)] raw_payload: Option<Value>, #[serde(default)] yield_darkbloom: bool,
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
        if buf.is_empty() || buf.len() > MAX_LINE_BYTES { return Err("iPhone companion helper stopped responding.".into()); }
        let result: Value = serde_json::from_slice(&buf).map_err(|_| "iPhone companion helper stopped.")?;
        if let Some(reason) = result.get("error").and_then(Value::as_str) { return Err(reason.into()); }
        Ok(result)
    }
}

type CompanionEmitCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub struct PhoneCompanionRuntime {
    data_dir: PathBuf, helper: Mutex<Option<HelperProcess>>, wake: Arc<Notify>, drain_started: Mutex<bool>,
    app_handle: OnceLock<AppHandle>, emit_callback: OnceLock<CompanionEmitCallback>, cached_fingerprint: OnceLock<String>,
    inflight_tasks: Mutex<HashMap<String, tauri::async_runtime::JoinHandle<()>>>,
}

fn is_long_running_companion_op(op: &str) -> bool {
    matches!(op, "chat-turn" | "chat-stream" | "mesh-embeddings" | "mesh-decisions" | "mesh-systemone")
}

impl PhoneCompanionRuntime {
    pub fn open(data_dir: &Path) -> Self { Self { data_dir: data_dir.to_path_buf(), ..Self::default() } }
    pub fn attach_app_handle(&self, app: AppHandle) {
        let _ = self.app_handle.set(app.clone());
        let _ = self.emit_callback.set(Arc::new(move || { let _ = app.emit(EVENT_PHONE_COMPANION_UPDATED, ()); }));
    }
    pub fn app_handle(&self) -> Option<&AppHandle> { self.app_handle.get() }
    pub fn has_persisted_pairing(&self) -> bool { self.data_dir.join(STORE_FILE).is_file() }
    pub fn cancel_inflight_tasks(&self) {
        if let Ok(mut tasks) = self.inflight_tasks.lock() {
            for (_, handle) in tasks.drain() { handle.abort(); }
        }
    }
    pub fn shutdown(&self) {
        self.cancel_inflight_tasks();
        if let Ok(mut slot) = self.helper.lock() { *slot = None; }
    }
    pub fn lock_mesh_on_emergency(&self) {
        self.cancel_inflight_tasks();
        if let Ok(mut slot) = self.helper.lock() && let Some(p) = slot.as_mut() { let _ = p.exchange(&json!({ "command": "mesh-lock" })); }
    }
    fn saved_tailscale_origin(&self) -> Option<String> {
        let raw = fs::read_to_string(self.data_dir.join(TAILSCALE_ORIGIN_FILE)).ok()?;
        let t = raw.trim();
        is_valid_tailscale_origin(t).then(|| t.trim_end_matches('/').to_string())
    }
    fn save_tailscale_origin(&self, origin: Option<&str>) {
        let path = self.data_dir.join(TAILSCALE_ORIGIN_FILE);
        match origin { Some(u) if is_valid_tailscale_origin(u) => { let _ = write_owner_only_atomically(&path, u.trim_end_matches('/').as_bytes()); } _ => { let _ = fs::remove_file(path); } }
    }
    fn load_or_create_key(&self) -> Result<Vec<u8>, String> {
        platform_io::load_or_create_secret_key(&self.data_dir, KEY_FILE, KEY_DOMAIN, !self.data_dir.join(STORE_FILE).exists()).map(|k| k.to_vec())
    }
    fn public_fingerprint(&self) -> String {
        if let Some(fp) = self.cached_fingerprint.get() { return fp.clone(); }
        match self.load_or_create_key() {
            Ok(mut key) => { let fp = derive_companion_fingerprint(&key); key.zeroize(); let _ = self.cached_fingerprint.set(fp.clone()); fp }
            Err(_) => "0000000000000000".into(),
        }
    }
    fn resolve_verified_binary(&self) -> Result<PathBuf, String> {
        let located = locate_handoff_sidecar();
        if pins::is_pinned(pins::PINS, pins::HANDOFF) {
            pins::check(pins::PINS, pins::HANDOFF, located.as_deref()).map_err(|(reason, detail)| {
                session_log::note("phone", format!("handoff pin check failed: {detail}")); reason.to_string()
            })?;
        }
        located.ok_or_else(|| "Bundled iPhone companion service (`cloak-handoff`) is not installed in this build.".into())
    }
    fn is_helper_running(&self) -> bool { self.helper.lock().ok().is_some_and(|s| s.is_some()) }
    fn exchange_with_helper(&self, request: &Value, spawn_if_missing: bool) -> Result<Value, String> {
        let mut slot = self.helper.lock().map_err(|_| "iPhone companion service is busy.".to_string())?;
        if let Some(proc) = slot.as_mut() && proc.child.try_wait().map_err(|e| e.to_string())?.is_some() { *slot = None; }
        if slot.is_none() {
            if !spawn_if_missing { return Err("iPhone companion helper is stopped.".into()); }
            let (binary, mut key, device, store_path) = (self.resolve_verified_binary()?, self.load_or_create_key()?, device_display_name(), self.data_dir.join(STORE_FILE));
            if let Some(parent) = store_path.parent() { let _ = fs::create_dir_all(parent); }
            let mut cmd = Command::new(&binary);
            cmd.arg(&store_path).arg(&device).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(platform_io::CREATE_NO_WINDOW); }
            let mut child = cloak_core::spawn_managed_child(cmd).map_err(|e| { key.zeroize(); session_log::note("phone", format!("spawn cloak-handoff failed: {e}")); "Could not start the bundled iPhone companion service.".to_string() })?;
            let (job, input, output) = (
                ProcessJobObject::attach_pid(child.id()).ok(),
                child.stdin.take().ok_or("iPhone companion stdin unavailable.")?,
                BufReader::new(child.stdout.take().ok_or("iPhone companion stdout unavailable.")?),
            );
            if let Some(mut stderr) = child.stderr.take() {
                let wake = Arc::clone(&self.wake);
                let _ = std::thread::Builder::new().name("cloak-phone-wake".into()).spawn(move || { let mut b = [0u8; 64]; while matches!(stderr.read(&mut b), Ok(n) if n > 0) { wake.notify_one(); } });
            }
            let mut helper = HelperProcess { child, _job: job, input, output };
            let mut key_b64 = BASE64.encode(&key); key.zeroize();
            let open_res = helper.exchange(&json!({ "command": "open", "key": key_b64 }));
            key_b64.zeroize(); open_res?;
            *slot = Some(helper);
        }
        slot.as_mut().ok_or("iPhone companion helper unavailable.")?.exchange(request)
    }
    pub fn ensure_drain_loop(self: &Arc<Self>, runtime: Arc<CloakRuntime>) {
        let Ok(mut started) = self.drain_started.lock() else { return; };
        if std::mem::replace(&mut *started, true) { return; }
        drop(started);
        let companion = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            loop { companion.wake.notified().await; companion.drain_pending_callbacks(&runtime).await; if let Some(emit) = companion.emit_callback.get() { emit(); } }
        });
    }
    pub(crate) async fn run_if_running(self: &Arc<Self>, payload: Value) -> Option<Value> {
        if !self.is_helper_running() { return None; }
        let c = Arc::clone(self);
        tokio::task::spawn_blocking(move || c.exchange_with_helper(&payload, false)).await.ok()?.ok()
    }
    async fn drain_pending_callbacks(self: &Arc<Self>, runtime: &Arc<CloakRuntime>) {
        let mut hit_cap = true;
        for _ in 0..16 {
            let mut handled = false;
            if let Some(raw) = self.run_if_running(json!({ "command": "companion-next" })).await
                && let Ok(GoCompanionDelivery { request: Some(req) }) = serde_json::from_value(raw)
            {
                handled = true;
                if is_long_running_companion_op(&req.operation) {
                    self.spawn_long_companion_callback(Arc::clone(runtime), req).await;
                } else {
                    let (code, body, replied) = handle_companion_callback(runtime, &req).await;
                    if !replied && self.is_helper_running() {
                        self.send_companion_reply(&req.ticket, code, body).await;
                    }
                }
            }
            if !self.is_helper_running() { hit_cap = false; break; }
            if let Some(raw) = self.run_if_running(json!({ "command": "screens-next" })).await
                && let Ok(GoScreenDelivery { request: Some(req) }) = serde_json::from_value(raw)
            {
                handled = true;
                let resp = if req.operation == "folders" { json!({ "code": 200, "body": BASE64.encode(br#"{"folders":[]}"#) }) } else { json!({ "code": 404 }) };
                let _ = self.run_if_running(json!({ "command": "screens-reply", "id": req.ticket, "response": resp })).await;
            }
            if !handled { hit_cap = false; break; }
        }
        self.reconcile_decided_taskmarket_approvals(runtime).await;
        if hit_cap && self.is_helper_running() { self.wake.notify_one(); }
    }
    async fn reconcile_decided_taskmarket_approvals(self: &Arc<Self>, runtime: &Arc<CloakRuntime>) {
        let Some(val) = self.run_if_running(json!({ "command": "approval-list" })).await else { return; };
        let Some(list) = val.get("approvals").and_then(Value::as_array) else { return; };
        let policy = runtime.door_state.config().spend_policy;
        let (eff_profile, tor_port, tor_unix, _) = taskmarket_runtime_inputs(runtime);
        for rec in list {
            if rec.get("kind").and_then(Value::as_str) != Some("taskmarket_action") { continue; }
            let Some(status) = rec.get("status").and_then(Value::as_str).filter(|s| *s != "pending") else { continue; };
            let Some(id) = rec.get("id").and_then(Value::as_str) else { continue; };
            let bio = rec.get("biometricVerified").and_then(Value::as_bool).unwrap_or(false);
            let _tm_lock = runtime.taskmarket_gate.lock().await;
            let _ = companion_resolve_taskmarket_approval_with_runtime(
                &runtime.data_dir,
                id,
                status,
                bio,
                &policy,
                Some((eff_profile, tor_port, tor_unix.clone())),
            )
            .await;
        }
    }
    async fn send_companion_reply(self: &Arc<Self>, ticket: &str, code: u16, body: Option<Vec<u8>>) {
        if !self.is_helper_running() { return; }
        let mut resp = json!({ "code": code });
        if let Some(bytes) = body { resp["body"] = Value::String(BASE64.encode(bytes)); }
        let _ = self.run_if_running(json!({ "command": "companion-reply", "id": ticket, "companionResponse": resp })).await;
    }
    async fn spawn_long_companion_callback(self: &Arc<Self>, runtime: Arc<CloakRuntime>, req: GoCompanionRequest) {
        let overloaded = self.inflight_tasks.lock().ok().is_some_and(|mut map| {
            map.retain(|_, h| !h.inner().is_finished());
            map.len() >= MAX_INFLIGHT_COMPANION_TASKS
        });
        if overloaded { self.send_companion_reply(&req.ticket, 429, None).await; return; }
        let (ticket, companion) = (req.ticket.clone(), Arc::clone(self));
        let cleanup_ticket = ticket.clone();
        let handle = tauri::async_runtime::spawn(async move {
            let (code, body, replied) = handle_companion_callback(&runtime, &req).await;
            if !replied { companion.send_companion_reply(&req.ticket, code, body).await; }
            if let Ok(mut map) = companion.inflight_tasks.lock() { map.remove(&cleanup_ticket); }
            if let Some(emit) = companion.emit_callback.get() { emit(); }
        });
        if let Ok(mut map) = self.inflight_tasks.lock() { map.insert(ticket, handle); }
    }
    fn helper_command(&self, payload: Value) -> Result<Value, String> { self.exchange_with_helper(&payload, true) }
    pub fn send_stream_chunk(&self, ticket: &str, text: &str) -> bool {
        if text.is_empty() { return true; }
        let payload = json!({ "command": "companion-stream-chunk", "id": ticket, "text": text });
        let send = || self.exchange_with_helper(&payload, false).ok().and_then(|v| v.get("ok").and_then(Value::as_bool)).unwrap_or(false);
        if tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread) {
            tokio::task::block_in_place(send)
        } else {
            send()
        }
    }
    async fn run_cmd(self: &Arc<Self>, payload: Value) -> Result<Value, AppError> {
        let c = Arc::clone(self);
        tokio::task::spawn_blocking(move || c.helper_command(payload)).await.map_err(|e| AppError::Runtime(e.to_string()))?.map_err(AppError::Runtime)
    }
    async fn run_cmd_and_status(self: &Arc<Self>, runtime: &Arc<CloakRuntime>, payload: Value, start_if_unpaired: bool, sync_wallets: bool) -> Result<PhoneCompanionStatusDto, AppError> {
        self.run_cmd(payload).await?; Ok(self.status(runtime, start_if_unpaired, sync_wallets).await)
    }
    pub async fn revoke_pairing(self: &Arc<Self>, runtime: &Arc<CloakRuntime>) -> Result<PhoneCompanionStatusDto, AppError> {
        if check_companion_allowed(&runtime.door_state.config()).is_err() {
            let _ = self.run_if_running(json!({ "command": "revoke" })).await;
            self.shutdown();
            for file in [STORE_FILE, TAILSCALE_ORIGIN_FILE] { let _ = fs::remove_file(self.data_dir.join(file)); }
            return Ok(self.status(runtime, false, false).await);
        }
        self.run_cmd_and_status(runtime, json!({ "command": "revoke" }), false, false).await
    }
    pub async fn status(self: &Arc<Self>, runtime: &Arc<CloakRuntime>, start_if_unpaired: bool, sync_wallets: bool) -> PhoneCompanionStatusDto {
        let (dev, ts, fp) = (device_display_name(), self.saved_tailscale_origin(), self.public_fingerprint());
        let build = |p: GoStatus, available, lan, problem| PhoneCompanionStatusDto {
            available, device_name: dev.clone(), detected_lan_origin: lan, saved_tailscale_origin: p.tailscale_origin.or_else(|| ts.clone()),
            fingerprint: fp.clone(), paired_device_name: p.name, pending_device_name: p.pending, request_id: p.request_id, inviting: p.inviting,
            has_guardian_bundle: p.has_guardian_bundle, outbox_count: p.outbox, approvals: p.approvals, devices: p.devices, problem,
            inbox: p.inbox.into_iter().map(|t| PhoneTransferDto {
                id: t.id, thread_id: t.thread_id, title: t.title, message_count: t.messages.len(),
                preview: t.messages.last().map(|m| m.text.chars().take(160).collect()).unwrap_or_default(),
            }).collect(),
        };
        if let Err(blocked) = check_companion_allowed(&runtime.door_state.config()) {
            self.shutdown();
            return build(GoStatus::default(), false, None, Some(blocked.to_string()));
        }
        self.ensure_drain_loop(Arc::clone(runtime));
        let (avail, lan) = (locate_handoff_sidecar().is_some(), detect_primary_lan_origin(HANDOFF_DEFAULT_PORT));
        let running = self.is_helper_running();
        if !avail || (!start_if_unpaired && !running && !self.has_persisted_pairing()) {
            return build(GoStatus::default(), avail, lan, (!avail).then(|| "iPhone companion helper (`cloak-handoff`) is not bundled in this build.".into()));
        }
        let this = Arc::clone(self);
        match tokio::task::spawn_blocking(move || this.helper_command(json!({ "command": "status" }))).await.unwrap_or_else(|e| Err(e.to_string())) {
            Ok(val) => {
                let parsed: GoStatus = serde_json::from_value(val).unwrap_or_default();
                if sync_wallets && parsed.name.is_some() && let Ok(summary) = build_redacted_wallet_summary(runtime).await {
                    let _ = self.run_cmd(json!({ "command": "wallets-summary-set", "walletSummary": summary })).await;
                }
                build(parsed, true, lan, None)
            }
            Err(err) => build(GoStatus::default(), avail, lan, Some(err)),
        }
    }
}

fn now_rfc3339() -> String { Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true) }
fn json_resp(code: u16, val: &Value) -> (u16, Option<Vec<u8>>) { serde_json::to_vec(val).map_or((500, None), |b| (code, Some(b))) }
fn err_resp(code: u16, msg: impl AsRef<str>) -> (u16, Option<Vec<u8>>) { (code, serde_json::to_vec(&json!({ "error": msg.as_ref() })).ok()) }
fn guarded_resp(code: u16, bytes: Vec<u8>, msg: &str) -> (u16, Option<Vec<u8>>) {
    if contains_forbidden_leak(&String::from_utf8_lossy(&bytes)) { err_resp(500, msg) } else { (code, Some(bytes)) }
}

async fn handle_companion_callback(runtime: &Arc<CloakRuntime>, req: &GoCompanionRequest) -> (u16, Option<Vec<u8>>, bool) {
    let (code, body) = match req.operation.as_str() {
        "wallets-summary" => build_redacted_wallet_summary(runtime).await.map_or((503, None), |s| json_resp(200, &s)),
        "chat-turn" | "chat-stream" => match req.chat_turn.as_ref() {
            Some(turn) => { note_darkbloom_yield_for_mesh_turn(&req.operation, req.yield_darkbloom); handle_remote_local_chat_turn(runtime, &req.ticket, req.operation == "chat-stream", turn).await }
            None => (400, None),
        },
        "mesh-models" => handle_mesh_models(runtime),
        "mesh-embeddings" => { note_darkbloom_yield_for_mesh_turn("embeddings", req.yield_darkbloom); handle_mesh_embeddings(runtime, req.raw_payload.as_ref()).await }
        "mesh-decisions" | "mesh-systemone" => {
            let op = req.operation.strip_prefix("mesh-").unwrap_or("decisions");
            note_darkbloom_yield_for_mesh_turn(op, req.yield_darkbloom);
            handle_mesh_door_bridge(runtime, op, req.raw_payload.as_ref()).await
        }
        "control-status" => json_resp(200, &build_control_status_json(runtime).await),
        "control-apps" => match req.control_apps.as_ref() {
            Some(body) => {
                let updated = runtime.door_state.update_config(|cfg| cfg.door_paused = body.paused);
                if runtime.save_config_and_sync(&updated).is_err() { return (500, None, false); }
                runtime.door_nudge.notify_one();
                if let Some(app) = runtime.phone_companion.app_handle() { crate::emit_snapshot(app, runtime); }
                json_resp(200, &build_control_status_json(runtime).await)
            }
            None => (400, None),
        },
        "control-earn" => match req.control_earn.as_ref() {
            Some(b) if b.provider == "taskmarket" && matches!(b.action.as_str(), "start" | "stop") => {
                run_taskmarket_control(runtime, "Could not update Taskmarket state.", |dir, p, tp, tu, m| companion_taskmarket_control(dir, p, tp, tu, Some(b.action.as_str()), None, m, false)).await
            }
            Some(b) if matches!(b.action.as_str(), "start" | "stop") => {
                let msg = if b.provider == "antseed" { "Antseed P2P serving is not enabled in this Cloak Desktop version yet." } else { "Idle compute earning is currently available on macOS 27+ Apple silicon." };
                json_resp(501, &json!({ "error": "provider_not_enabled", "message": msg, "detail": msg }))
            }
            _ => (400, None),
        },
        "control-taskmarket" => match req.control_taskmarket.as_ref() {
            Some(b) => run_taskmarket_control(runtime, "Could not update Taskmarket state.", |dir, p, tp, tu, m| companion_taskmarket_control(dir, p, tp, tu, b.action.as_deref(), b.auto_accept, m, false)).await,
            None => (400, None),
        },
        "control-taskmarket-task-action" => match req.control_taskmarket_task_action.as_ref() {
            Some(b) => run_taskmarket_control(runtime, "Could not process Taskmarket task action.", |dir, p, tp, tu, m| companion_taskmarket_task_action(dir, p, tp, tu, &b.task_id, &b.action, m, false)).await,
            None => (400, None),
        },
        "control-taskmarket-tasks" => match req.control_taskmarket_tasks.as_ref() {
            Some(b) => {
                let _tm_lock = runtime.taskmarket_gate.lock().await;
                match TaskmarketController::open(runtime.data_dir.clone()) {
                    Ok(c) => json_resp(200, &json!(c.companion_tasks_page(b.limit.max(1), b.cursor.as_deref()))),
                    Err(_) => err_resp(500, "Could not load Taskmarket tasks."),
                }
            }
            None => (400, None),
        },
        "control-security-profile" => match req.control_security_profile.as_ref() {
            Some(b) if b.security_profile == "localOnly" => {
                runtime.phone_companion.cancel_inflight_tasks();
                runtime.regents_account.clear_pending();
                let updated = runtime.door_state.update_config(|cfg| {
                    cfg.door_paused = true;
                    cfg.set_security_profile(SecurityProfile::LocalOnly);
                    crate::enforce_core_profile_invariants(cfg);
                });
                runtime.trust_state.clear_checks();
                if runtime.save_config_and_sync(&updated).is_err() { return (500, None, false); }
                { let _tm_lock = runtime.taskmarket_gate.lock().await; let _ = companion_taskmarket_control(&runtime.data_dir, SecurityProfile::LocalOnly, None, None, Some("pause"), None, None, false); }
                // Send 200 ACK before force_local_only tears down cloak-handoff so emergency lockdown never respawns it.
                let (code, body) = json_resp(200, &build_control_status_json(runtime).await);
                runtime.phone_companion.send_companion_reply(&req.ticket, code, body).await;
                if let Some(app) = runtime.phone_companion.app_handle() && let Some(control) = app.try_state::<Arc<crate::control::Control>>() {
                    control.force_local_only().await;
                } else {
                    if let Some(app) = runtime.phone_companion.app_handle()
                        && let Some(sb) = app.try_state::<Arc<crate::secrets_broker::SecretsBrokerManager>>()
                    {
                        sb.on_profile_changed(false);
                    }
                    let rt = Arc::clone(runtime);
                    let _ = tokio::task::spawn_blocking(move || { let _ = rt.stop_tor_daemon_internal(); let _ = rt.stop_zkapi_vm_internal(); }).await;
                    runtime.stop_cloud_chat_turns(false);
                    runtime.invalidate_sender_client().await;
                    let _ = runtime.shred_kv_cache_internal();
                    runtime.phone_companion.lock_mesh_on_emergency();
                    runtime.phone_companion.shutdown();
                    runtime.tacit.shutdown();
                    cloak_core::visa::stop();
                    cloak_core::stop_managed_blackthorn_bridge();
                    let _ = runtime.project_agent.clear().await;
                    crate::monerium::abort_pending_oauth();
                    crate::pearl::cancel_active_playground(&runtime.data_dir);
                    if let Some(app) = runtime.phone_companion.app_handle() {
                        crate::stop_all_wallet_sessions(app).await;
                    }
                    crate::gnosis_vpn::teardown_for_posture_async(
                        runtime.data_dir.clone(),
                        "remote_lockdown",
                    )
                    .await;
                    runtime.door_nudge.notify_one();
                }
                return (200, None, true);
            }
            Some(_) => json_resp(403, &json!({ "error": "security_profile_escalation_blocked", "message": "Remote mobile control can only lock Cloak Desktop to Local only." })),
            None => (400, None),
        },
        "aztec-handoffs-list" | "aztec-handoff-get" | "aztec-handoff-create" | "aztec-handoff-proof" => json_resp(
            501,
            &json!({
                "error": "aztec_pack_pending",
                "message": "Aztec Revolut zkTLS handoffs are preview-only on Windows/Linux until the runtime pack ships.",
            }),
        ),
        _ => (404, None),
    };
    (code, body, false)
}

pub fn local_chat_route_wire_name() -> &'static str {
    if cfg!(windows) { "cloak_windows_local" } else if cfg!(target_os = "linux") { "cloak_linux_local" } else { "cloak_mac_local" }
}
fn taskmarket_runtime_inputs(runtime: &Arc<CloakRuntime>) -> (SecurityProfile, Option<u16>, Option<String>, Option<String>) {
    let (cfg, tor) = (runtime.door_state.config(), runtime.tor_manager.status());
    let tor_port = tor.socks_addr.and_then(|s| s.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok()));
    let model = runtime.managed_llama.status().model_name.or_else(|| cfg.chat_models.get(&CoreDoorRoute::Local).cloned()).map(|m| sanitize_model_label(&m));
    (cfg.effective_security_profile(), tor_port, tor.unix_socks_path, model)
}
async fn run_taskmarket_control(
    runtime: &Arc<CloakRuntime>,
    err_msg: &str,
    op: impl FnOnce(&Path, SecurityProfile, Option<u16>, Option<String>, Option<&str>) -> Result<cloak_core::CompanionTaskmarketActionOutcome, cloak_core::TaskmarketError>,
) -> (u16, Option<Vec<u8>>) {
    let (profile, tor_port, tor_unix, model) = taskmarket_runtime_inputs(runtime);
    let out = { let _tm_lock = runtime.taskmarket_gate.lock().await; op(&runtime.data_dir, profile, tor_port, tor_unix, model.as_deref()) };
    match out {
        Ok(res) if res.status_code == 200 => {
            if let Some(draft) = res.enqueue_approval { let _ = runtime.phone_companion.run_if_running(json!({ "command": "approval-create", "approval": draft })).await; }
            if let Some(cid) = res.cancel_approval_id { let _ = runtime.phone_companion.run_if_running(json!({ "command": "approval-cancel", "id": cid })).await; }
            json_resp(200, &build_control_status_json(runtime).await)
        }
        Ok(res) => json_resp(res.status_code, &json!({ "error": res.error.unwrap_or_else(|| "taskmarket_error".into()), "message": res.message.clone().unwrap_or_default(), "detail": res.detail.or(res.message).unwrap_or_default() })),
        Err(_) => err_resp(500, err_msg),
    }
}
async fn build_control_status_json(runtime: &Arc<CloakRuntime>) -> Value {
    let cfg = runtime.door_state.config();
    let (profile, tor_port, tor_unix, model) = taskmarket_runtime_inputs(runtime);
    let tm = { let _tm_lock = runtime.taskmarket_gate.lock().await; companion_taskmarket_status(&runtime.data_dir, profile, tor_port, tor_unix, model.as_deref(), false).ok() };
    let mut payload = json!({
        "version": 1, "platform": platform_io::platform_wire_name(), "deviceName": device_display_name(),
        "securityProfile": security_profile_wire_name(profile),
        "appsPaused": cfg.door_paused, "connectedAppCount": runtime.door_state.list_apps().len(),
        "earn": { "providers": [
            { "id": "darkbloom", "name": "Darkbloom", "status": "unavailable", "canControl": false, "pausedByQoS": false, "requestsServed": 0, "settlement": "0% Regents cut · EigenLayer", "detail": "Idle compute serving currently requires macOS 27+ Apple silicon" },
            { "id": "antseed", "name": "Antseed", "status": "coming_soon", "canControl": false, "pausedByQoS": false, "requestsServed": 0, "settlement": "P2P USDC on Base", "detail": "Peer-to-peer AI inference marketplace" },
        ]},
        "capabilities": ["wallets", "approvals", "guardian", "chat", "screenshots", "transfers", "control", "earn"],
        "updatedAt": now_rfc3339(),
    });
    if let Some(tm_val) = tm.and_then(|t| serde_json::to_value(t).ok()) { payload["taskmarket"] = tm_val; }
    payload
}
pub fn note_darkbloom_yield_for_mesh_turn(operation: &str, requested: bool) -> bool {
    if requested { session_log::note("mesh", format!("Darkbloom idle-earn yield hook invoked for mesh {operation}")); }
    false
}
fn handle_mesh_models(runtime: &Arc<CloakRuntime>) -> (u16, Option<Vec<u8>>) {
    let Ok(enhanced) = runtime.local_models_enhanced_internal() else { return (503, None); };
    let loaded_id = runtime.managed_llama.status().model_id;
    let mut models: Vec<Value> = enhanced.catalog.models.into_iter().filter(|m| m.installed).map(|m| {
        let mut caps = m.gguf_capabilities.clone();
        if m.has_vision_mmproj && !caps.iter().any(|c| c == "vision") { caps.push("vision".into()); }
        if caps.is_empty() { caps.push("chat".into()); }
        json!({ "id": m.id, "name": sanitize_model_label(&m.name), "family": m.role, "sizeBytes": m.total_bytes, "loaded": loaded_id.as_deref() == Some(m.id.as_str()), "pinned": m.pinned, "capabilities": caps, "quant": m.quant })
    }).collect();
    // Merge verified user-pinned Studio GGUF/MLX models so paired Regents Mobile App sees them with accurate verified capabilities.
    let pin_store = cloak_core::PinnedArtifactStore::open(&runtime.data_dir);
    for pm in cloak_core::export_pinned_models_for_mobile_companion(&pin_store) {
        if models.iter().any(|existing| existing.get("id").and_then(Value::as_str) == Some(pm.id.as_str())) { continue; }
        models.push(json!({
            "id": pm.id, "name": sanitize_model_label(&pm.name), "family": pm.family, "sizeBytes": pm.size_bytes,
            "loaded": loaded_id.as_deref() == Some(pm.id.as_str()), "pinned": pm.pinned, "capabilities": pm.capabilities,
            "contextWindow": pm.context_window, "commitSha": pm.commit_sha, "verifiedChecks": pm.verified_checks,
            "measuredTokPerSec": pm.measured_tok_per_sec, "quant": if pm.apple_silicon_mlx { "MLX" } else { "GGUF" }
        }));
    }
    match serde_json::to_vec(&json!({ "models": models })) { Ok(b) if !contains_forbidden_leak(&String::from_utf8_lossy(&b)) => (200, Some(b)), _ => (500, None) }
}
async fn handle_mesh_embeddings(runtime: &Arc<CloakRuntime>, payload: Option<&Value>) -> (u16, Option<Vec<u8>>) {
    let Some(body) = payload.and_then(|v| serde_json::to_vec(v).ok()) else { return (400, None); };
    let Some(url) = runtime.managed_llama.status().base_url.or_else(|| runtime.door_state.config().local_server_url.clone()) else { return err_resp(503, "No local model server is running for embeddings."); };
    let Ok(client) = LocalLoopbackClient::new(url) else { return (503, None); };
    match client.embeddings(&body).await { Ok(raw) => guarded_resp(200, raw, "Embeddings response blocked by leak guard."), Err(e) => err_resp(503, sanitize_model_label(&e.to_string())) }
}
async fn handle_mesh_door_bridge(runtime: &Arc<CloakRuntime>, op: &str, payload: Option<&Value>) -> (u16, Option<Vec<u8>>) {
    let Some(body) = payload.and_then(|v| serde_json::to_vec(v).ok()) else { return (400, None); };
    let crate::contract::DoorStateDto::Open { port } = runtime.door() else { return err_resp(503, "Cloak Incognito is not listening locally."); };
    static LOOPBACK_HTTP: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let Some(http) = LOOPBACK_HTTP.get_or_init(|| reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(30)).build().ok()).as_ref() else { return (500, None); };
    match http.post(format!("http://127.0.0.1:{port}/v1/{op}")).header("Content-Type", "application/json").body(body).send().await {
        Ok(resp) => { let code = resp.status().as_u16(); match resp.bytes().await { Ok(b) => guarded_resp(code, b.to_vec(), "Response blocked by leak guard."), Err(_) => err_resp(500, "Response blocked by leak guard.") } }
        Err(_) => err_resp(503, "Local decision engine unreachable."),
    }
}
async fn handle_remote_local_chat_turn(runtime: &Arc<CloakRuntime>, ticket: &str, stream_deltas: bool, turn: &GoChatTurnRequest) -> (u16, Option<Vec<u8>>) {
    if !turn.shared_folder_ids.is_empty() { return err_resp(403, "Shared folder access is not enabled on this PC."); }
    let (started, cfg) = (Instant::now(), runtime.door_state.config());
    let model = turn.model.as_deref().map(str::trim).filter(|m| !m.is_empty()).map(str::to_string)
        .or_else(|| cfg.chat_models.get(&CoreDoorRoute::Local).cloned().filter(|m| !m.trim().is_empty()))
        .or_else(|| runtime.managed_llama.status().model_name).unwrap_or_else(|| cfg.default_model.clone());
    let history: Vec<ChatHistoryMessage> = turn.history.iter().filter_map(|m| Some(ChatHistoryMessage {
        role: match m.role.as_str() { "user" => ChatRole::User, "assistant" => ChatRole::Assistant, _ => return None },
        content: m.text.clone(), reworded: None, attachments: Vec::new(),
    })).collect();
    let local_context = local_memory::build_local_context_prefix(&runtime.data_dir, &cfg);
    let messages = local_chat_messages(local_context.as_deref(), None, &history, &turn.prompt, &[]);
    let mut stream_open = stream_deltas;
    let reply = dispatch_local_loopback(runtime, &cfg, &model, &messages, 0, |delta| {
        if stream_open && !delta.is_empty() && !runtime.phone_companion.send_stream_chunk(ticket, delta) { stream_open = false; }
    }).await;
    if reply.failure.is_some() || reply.stopped {
        return err_resp(503, if contains_forbidden_leak(&reply.reply) { "Start a local model in Local Models on your PC, then try again." } else { &reply.reply });
    }
    json_resp(200, &json!({
        "turnID": turn.turn_id, "threadID": turn.thread_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| turn.turn_id.clone()),
        "answer": reply.reply, "model": sanitize_model_label(&reply.model), "route": local_chat_route_wire_name(),
        "securityProfile": security_profile_wire_name(cfg.security_profile()), "groundedFolderNames": [],
        "latencyMs": started.elapsed().as_millis() as i64, "completedAt": now_rfc3339(),
    }))
}

pub(crate) async fn build_redacted_wallet_summary(runtime: &Arc<CloakRuntime>) -> Result<Value, String> {
    let cfg = runtime.door_state.config();
    let (profile, device_name, generated_at) = (cfg.effective_security_profile(), device_display_name(), now_rfc3339());
    if profile != SecurityProfile::PrivateCloud { return Ok(build_restricted_wallet_summary_json(&device_name, &generated_at, profile)); }
    let (tempo, surplus, venice, arc, has_v_key, has_s_key) = {
        let g = runtime.credentials.lock().map_err(|_| "Credential store unavailable.")?;
        let addr = |k| g.wallet_address_for_kind(k).filter(|a| is_valid_evm_address(a)).map(str::to_string);
        (addr(WalletKind::Tempo), addr(WalletKind::Surplus), addr(WalletKind::Venice), addr(WalletKind::Arc), g.has_venice_key(), g.has_surplus_key())
    };
    let pending_burns = runtime.arc_bridge_journal.lock().map(|j| j.snapshot().pending_cctp_burns.len()).unwrap_or(0);
    let (mut b_w, mut b_d, mut v_w, mut arc_erc20) = (0u64, 0u64, 0u64, 0u64);
    if cfg.wallet_terms_accepted() {
        let _ = tokio::time::timeout(Duration::from_millis(2500), async {
            if (tempo.is_some() || venice.is_some()) && let Ok(sender) = runtime.ensure_sender_client().await {
                if let Some(ref a) = tempo && let Ok(s) = sender.read_tempo_balance(a, runtime.load_tempo_deposit()).await { (b_w, b_d) = (s.balance_micro_usd, s.deposit_remaining_micro_usd); }
                if let Some(ref a) = venice && let Ok(m) = sender.read_venice_base_balance(a).await { v_w = m; }
            }
            if let Some(ref a) = arc && let Ok(h) = runtime.helper_sender().await && let Ok(s) = h.read_arc_balance(a).await { arc_erc20 = s.erc20_micro_usd; }
        }).await;
    }
    let bal_st = |addr: &Option<String>, amt: u64| match addr { None => "not_created", Some(_) if amt < 1_000_000 => "low", Some(_) => "ready" };
    let key_st = |has: bool| if has { "ready" } else { "not_created" };
    let b_tot = b_w.saturating_add(b_d);
    let s_bill = if has_s_key && surplus.is_none() { "api_key" } else { "wallet" };
    let s_st = if s_bill == "api_key" { key_st(has_s_key) } else if surplus.is_some() { "low" } else { "not_created" };
    let v_bill = match cfg.venice_pays { VenicePays::Key => "api_key", VenicePays::Wallet => "wallet" };
    let v_st = if v_bill == "api_key" { key_st(has_v_key) } else { bal_st(&venice, v_w) };
    let arc_st = if arc.is_none() { "not_created" } else if pending_burns > 0 { "pending_attestation" } else { "idle" };
    let total = b_tot.saturating_add(v_w).saturating_add(arc_erc20);
    let payload = build_wallet_summary_json(
        &device_name, &generated_at, "privateCloud", total, &format_micro_usd(total), total < 1_000_000,
        (bal_st(&tempo, b_tot), tempo.as_deref(), b_w, b_d, b_tot), (s_st, s_bill, surplus.as_deref()),
        (v_st, v_bill, venice.as_deref(), v_w), (arc_st, arc.as_deref(), arc_erc20, pending_burns),
    );
    if contains_forbidden_leak(&serde_json::to_string(&payload).map_err(|e| e.to_string())?) {
        return Err("Refused to export wallet summary containing sensitive data.".into());
    }
    Ok(payload)
}

#[allow(clippy::too_many_arguments)]
fn build_wallet_summary_json(
    device_name: &str, generated_at: &str, security_profile: &str, total: u64, formatted_total: &str, low: bool,
    (b_st, tempo, b_w, b_d, b_tot): (&str, Option<&str>, u64, u64, u64), (s_st, s_bill, surplus): (&str, &str, Option<&str>),
    (v_st, v_bill, venice, v_w): (&str, &str, Option<&str>, u64), (a_st, arc, a_erc20, a_burns): (&str, Option<&str>, u64, usize),
) -> Value {
    json!({
        "version": 1, "generatedAt": generated_at, "deviceName": device_name, "securityProfile": security_profile,
        "totalSpendableMicroUSD": total, "formattedTotalUSD": formatted_total, "isLowBalance": low,
        "boundless": { "status": b_st, "chainID": 4217u64, "network": "Tempo", "asset": "USDC.e", "depositAddress": tempo, "walletBalanceMicroUSD": b_w, "activeDepositMicroUSD": b_d, "totalMicroUSD": b_tot, "canRefill": tempo.is_some() },
        "surplus": { "status": s_st, "billingMode": s_bill, "chainID": 8453u64, "network": "Base", "asset": "USDC", "depositAddress": surplus, "walletBalanceMicroUSD": 0u64, "apiCreditMicroUSD": 0u64, "totalMicroUSD": 0u64, "canRefill": surplus.is_some() },
        "venice": { "status": v_st, "billingMode": v_bill, "chainID": 8453u64, "network": "Base", "asset": "USDC", "depositAddress": venice, "walletBalanceMicroUSD": v_w, "usdCreditMicroUSD": 0u64, "diemCreditMicroUSD": 0u64, "totalMicroUSD": v_w, "canRefill": venice.is_some() },
        "arc": { "status": a_st, "chainID": 5042u64, "network": "Arc", "asset": "USDC", "depositAddress": arc, "erc20BalanceMicroUSD": a_erc20, "gatewayBalanceMicroUSD": 0u64, "totalMicroUSD": a_erc20, "pendingCCTPBurns": a_burns, "bridgeAvailable": arc.is_some(), "canRefill": arc.is_some() },
        "shielded": { "status": "not_configured", "network": "Ethereum", "chainID": 1u64, "torPosture": "offline", "noteCount": 0, "shieldedBalanceText": Value::Null, "isAvailable": false },
        "aztec": {
            "status": if security_profile == "localOnly" { "offline" } else { "pack_pending" },
            "network": "aztec-testnet",
            "isPreviewNetwork": true,
            "pxeReady": false,
            "torPosture": "offline",
            "noteCount": 0,
            "shieldedBalanceText": Value::Null,
            "assetSymbol": "OXDAI",
            "aztecAddressShort": Value::Null,
            "revolutRailEnabled": false,
            "pendingHandoffCount": 0,
        },
    })
}
fn build_restricted_wallet_summary_json(device_name: &str, generated_at: &str, profile: SecurityProfile) -> Value {
    build_wallet_summary_json(device_name, generated_at, security_profile_wire_name(profile), 0, "$0.00", false,
        ("disabled", None, 0, 0, 0), ("disabled", "wallet", None), ("disabled", "wallet", None, 0), ("disabled", None, 0, 0))
}

// Pure helpers
pub fn security_profile_wire_name(p: SecurityProfile) -> &'static str {
    match p { SecurityProfile::LocalOnly => "localOnly", SecurityProfile::AnonCloud => "anonCloud", SecurityProfile::PrivateCloud => "privateCloud" }
}
pub fn derive_companion_fingerprint(key: &[u8]) -> String {
    let mut h = Sha256::new(); h.update(b"cloak-companion-public-fp-v1:"); h.update(key); hex::encode(&h.finalize()[..8])
}
pub fn detect_primary_lan_ipv4() -> Option<Ipv4Addr> {
    ["1.1.1.1:80", "192.168.0.1:80", "10.0.0.1:80", "172.16.0.1:80"].into_iter().find_map(|probe| {
        let sock = UdpSocket::bind("0.0.0.0:0").ok()?; sock.connect(probe).ok()?;
        let SocketAddr::V4(addr) = sock.local_addr().ok()? else { return None; };
        is_usable_lan_ipv4(*addr.ip()).then_some(*addr.ip())
    })
}
pub fn detect_primary_lan_origin(port: u16) -> Option<String> { detect_primary_lan_ipv4().map(|ip| format!("https://{ip}:{port}")) }
pub fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() { return false; }
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 100 && (64..=127).contains(&b))
}
pub fn is_valid_tailscale_origin(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() || t.len() > 512 { return false; }
    let Ok(p) = reqwest::Url::parse(t) else { return false; };
    p.scheme() == "https" && p.username().is_empty() && p.password().is_none() && p.query().is_none() && p.fragment().is_none()
        && matches!(p.path(), "" | "/") && p.host_str().is_some_and(|h| { let l = h.to_ascii_lowercase(); l.ends_with(".ts.net") && l.len() > ".ts.net".len() && !l.starts_with('.') && !l.contains("..") })
}
pub fn compute_vault_envelope_sha256(e: &VaultEnvelope) -> String {
    hex::encode(Sha256::digest(format!("{}|{}|{}|{}|{}|{}", e.format, e.version, e.kdf, e.rounds, e.salt_base64, e.ciphertext_base64).as_bytes()))
}
pub fn contains_forbidden_leak(raw: &str) -> bool {
    const FRAGS: &[&str] = &[
        "/users/", "/library/", "/volumes/", "/private/var/", "c:/users/", "/appdata/", "c:/programdata/", "/home/", "/root/",
        "file://", "~/", "privatekeyhex", "private_key", "seedphrase", "seed_phrase", "mnemonic", "nsec1", "xprv", "\"sk-", "\"inf_", "\"vk-",
    ];
    let norm = raw.to_ascii_lowercase().replace("\\/", "/").replace("\\\\", "/").replace('\\', "/");
    FRAGS.iter().any(|f| norm.contains(f)) || raw.as_bytes().windows(66).any(|w| w[0] == b'0' && matches!(w[1], b'x' | b'X') && w[2..].iter().all(u8::is_ascii_hexdigit))
}
fn sanitize_model_label(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || contains_forbidden_leak(t) { return "Local Model".into(); }
    t.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or("Local Model").chars().take(120).collect()
}
fn device_display_name() -> String {
    let fallback = if cfg!(windows) { "Cloak on Windows" } else if cfg!(target_os = "linux") { "Cloak on Linux" } else { "Cloak Desktop" };
    let name = platform_io::host_device_name(fallback);
    if contains_forbidden_leak(&name) { fallback.into() } else { name }
}
fn wallet_kind_wire_name(k: WalletKind) -> &'static str {
    match k {
        WalletKind::Venice => "venice",
        WalletKind::Surplus => "surplus",
        WalletKind::Tempo => "tempo",
        WalletKind::Arc => "arc",
        WalletKind::OpenGradient => "opengradient",
        WalletKind::Taskmarket => "taskmarket",
        WalletKind::Poidh => "poidh",
        WalletKind::Arkhai => "arkhai",
        WalletKind::Imd => "imd",
    }
}
fn build_guardian_bundle_value(entries: &[VaultEntry], passphrase: &str, device_name: &str, rounds: u32) -> Result<Value, AppError> {
    let now = Utc::now();
    let sealed = WalletRecoveryVault::seal(entries, passphrase, rounds, now).map_err(|e| AppError::Vault(e.to_string()))?;
    let envelope: VaultEnvelope = serde_json::from_slice(&sealed).map_err(|e| AppError::Vault(format!("Could not parse sealed vault envelope: {e}")))?;
    let wallet_kinds: Vec<String> = entries.iter().map(|e| wallet_kind_wire_name(e.kind).into()).collect();
    let wallet_addresses: HashMap<String, String> = entries.iter().map(|e| (wallet_kind_wire_name(e.kind).into(), e.address.clone())).collect();
    let bundle = json!({
        "schemaVersion": 1, "bundleID": Uuid::new_v4().to_string(), "deviceName": device_name,
        "createdAt": now.to_rfc3339_opts(SecondsFormat::Secs, true), "walletKinds": wallet_kinds,
        "walletAddresses": wallet_addresses, "envelopeSHA256": compute_vault_envelope_sha256(&envelope), "envelope": envelope,
    });
    if contains_forbidden_leak(&serde_json::to_string(&bundle).map_err(|e| AppError::Vault(e.to_string()))?) {
        return Err(AppError::Vault("Guardian bundle failed redaction check.".into()));
    }
    Ok(bundle)
}

pub(crate) fn check_companion_allowed(cfg: &cloak_core::CloakConfig) -> Result<(), AppError> {
    crate::require_clearnet_session(cfg, "iPhone companion")
}

// Tauri v2 IPC Commands (Shared Windows + Linux)
macro_rules! companion_status_cmd {
    ($name:ident ($($arg:ident : $ty:ty),*) => ($start:expr, $sync:expr) $payload:expr) => {
        tauri_rt_cmd!(pub $name($($arg: $ty),*) -> PhoneCompanionStatusDto, |rt| {
            check_companion_allowed(&rt.door_state.config())?;
            rt.phone_companion.run_cmd_and_status(rt, $payload, $start, $sync).await
        });
    };
}
tauri_rt_cmd!(pub get_phone_companion_status(sync_wallets: Option<bool>) -> PhoneCompanionStatusDto, |rt| Ok(rt.phone_companion.status(rt, false, sync_wallets.unwrap_or(false)).await));
tauri_rt_cmd!(pub create_phone_pairing_invite(tailscale_origin: Option<String>) -> PhonePairingInviteDto, |rt| {
    check_companion_allowed(&rt.door_state.config())?;
    rt.phone_companion.ensure_drain_loop(Arc::clone(rt));
    let clean_ts = match tailscale_origin.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if is_valid_tailscale_origin(raw) => Some(raw.trim_end_matches('/').to_string()),
        Some(_) => return Err(AppError::InvalidInput("Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing).".into())),
        None => None,
    };
    rt.phone_companion.save_tailscale_origin(clean_ts.as_deref());
    let lan_origin = detect_primary_lan_origin(HANDOFF_DEFAULT_PORT);
    if lan_origin.is_none() && clean_ts.is_none() { return Err(AppError::InvalidInput("Connect to Wi-Fi / LAN or enter this PC's HTTPS Tailscale address.".into())); }
    let fingerprint = rt.phone_companion.public_fingerprint();
    let mut cmd = json!({ "command": "invite", "fingerprint": fingerprint });
    if let Some(ref lan) = lan_origin { cmd["lan"] = Value::String(lan.clone()); }
    if let Some(ref ts) = clean_ts { cmd["server"] = Value::String(ts.clone()); }
    let res = rt.phone_companion.run_cmd(cmd).await?;
    let url = res.get("url").and_then(Value::as_str).ok_or_else(|| AppError::Runtime("Pairing URL missing from handoff response.".into()))?.to_string();
    let lan_origin = res.get("lan").and_then(Value::as_str).map(str::to_string).or(lan_origin);
    let spki_pin = res.get("spkiPin").and_then(Value::as_str).map(str::to_string);
    Ok(PhonePairingInviteDto {
        url, invite: res.get("invite").and_then(Value::as_str).unwrap_or_default().into(), lan_origin, tailscale_origin: clean_ts,
        fingerprint, expires_at: res.get("expiresAt").and_then(Value::as_str).unwrap_or_default().into(), spki_pin,
    })
});
companion_status_cmd!(approve_phone_pairing(request_id: String) => (true, true) json!({ "command": "approve", "id": request_id }));
tauri_rt_cmd!(pub revoke_phone_pairing() -> PhoneCompanionStatusDto, |rt| rt.phone_companion.revoke_pairing(rt).await);
companion_status_cmd!(clear_phone_guardian_vault() => (true, false) json!({ "command": "vault-guardian-clear" }));
companion_status_cmd!(cancel_phone_approval(approval_id: String) => (true, false) json!({ "command": "approval-cancel", "id": approval_id }));
companion_status_cmd!(ack_phone_transfer(transfer_id: String) => (true, false) json!({ "command": "ack", "id": transfer_id }));
tauri_rt_cmd!(pub stage_phone_guardian_vault(passphrase: String) -> PhoneCompanionStatusDto, |rt| {
    check_companion_allowed(&rt.door_state.config())?;
    if passphrase.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
        return Err(AppError::InvalidInput(format!("Use a recovery passphrase of at least {} characters.", WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH)));
    }
    let mut entries: Vec<VaultEntry> = {
        let g = lock_state(&rt.credentials)?;
        g.list_wallets().into_iter().filter_map(|w| {
            let (addr, key) = g.wallet_private_key_by_id(w.id)?;
            Some(VaultEntry::new(w.kind, addr.to_string(), key.to_string()))
        }).collect()
    };
    if let Ok(Some(tm)) = cloak_core::TaskmarketController::export_wallet_entry_in(&rt.data_dir) { entries.push(tm); }
    if entries.is_empty() { return Err(AppError::InvalidInput("Create at least one local wallet in Funds before syncing an iPhone Guardian backup.".into())); }
    let dev = device_display_name();
    let bundle = tokio::task::spawn_blocking(move || build_guardian_bundle_value(&entries, &passphrase, &dev, WalletRecoveryVault::DEFAULT_ROUNDS))
        .await.map_err(|e| AppError::Runtime(e.to_string()))??;
    rt.phone_companion.run_cmd_and_status(rt, json!({ "command": "vault-guardian-set", "guardianBundle": bundle }), true, false).await
});
tauri_rt_cmd!(pub list_mesh_peers() -> Vec<MeshPeerConfig>, |rt| Ok(rt.mesh_peers.list()));
tauri_rt_cmd!(pub pair_mesh_peer(peer: MeshPeerConfig) -> MeshPeerConfig, |rt| rt.mesh_peers.pair(peer).map_err(|e| AppError::InvalidInput(e.to_string())));
tauri_rt_cmd!(pub unpair_mesh_peer(peer_id: String) -> bool, |rt| rt.mesh_peers.unpair(peer_id.trim()).map_err(|e| AppError::InvalidInput(e.to_string())));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_companion_validation_leak_guard_guardian_and_profiles() {
        for ok in ["https://workstation.tail1234.ts.net", "https://pc.tail1234.ts.net:8443/"] { assert!(is_valid_tailscale_origin(ok)); }
        for bad in ["http://pc.tail1234.ts.net:8443", "https://evil.example.com", "https://user:pass@pc.tail1234.ts.net", "https://pc.tail1234.ts.net/path", "https://.ts.net", "https://..ts.net", "https://a..ts.net"] { assert!(!is_valid_tailscale_origin(bad)); }
        for (a, b, c, d) in [(192, 168, 1, 42), (10, 0, 12, 5), (172, 20, 1, 8), (100, 101, 102, 103)] { assert!(is_usable_lan_ipv4(Ipv4Addr::new(a, b, c, d))); }
        for (a, b, c, d) in [(127, 0, 0, 1), (169, 254, 1, 1), (8, 8, 8, 8)] { assert!(!is_usable_lan_ipv4(Ipv4Addr::new(a, b, c, d))); }
        for bad in [r"C:\Users\alice\AppData\Local\Cloak", r#"{"model":"C:\\Users\\alice\\qwen.gguf"}"#, "/home/alice/.config/regents-cloak", "/Users/alice/Library/Application Support", "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"] { assert!(contains_forbidden_leak(bad)); }
        assert!(!contains_forbidden_leak("0x71C7656EC7ab88b098defB751B7401B5f6d8976F") && !contains_forbidden_leak("Workstation-Win11"));
        let fp = derive_companion_fingerprint(&[0x42u8; 32]);
        assert!(fp.len() == 16 && fp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_eq!(local_chat_route_wire_name(), if cfg!(windows) { "cloak_windows_local" } else if cfg!(target_os = "linux") { "cloak_linux_local" } else { "cloak_mac_local" });

        let entry = |kind, key: &str| { let b: [u8; 32] = hex::decode(&key[2..]).unwrap().try_into().unwrap(); VaultEntry::new(kind, cloak_core::derive_evm_address_from_key(&b).unwrap(), key) };
        let bundle = build_guardian_bundle_value(&[entry(WalletKind::Venice, "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"), entry(WalletKind::Tempo, "0xfedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210")], "correct-horse-battery-staple", "Workstation-Win11", 100_000).unwrap();
        let env: VaultEnvelope = serde_json::from_value(bundle["envelope"].clone()).unwrap();
        assert_eq!((env.format.as_str(), env.kdf.as_str(), env.version, bundle["envelopeSHA256"].as_str().unwrap()), ("regents-cloak-wallet-vault", "pbkdf2-hmac-sha512", 1, compute_vault_envelope_sha256(&env).as_str()));
        assert!(!contains_forbidden_leak(&serde_json::to_string(&bundle).unwrap()));

        for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let val = build_restricted_wallet_summary_json("Workstation-Win11", "2026-12-06T23:50:00Z", profile);
            assert!(val["totalSpendableMicroUSD"].as_u64() == Some(0) && val["boundless"]["depositAddress"].is_null() && !contains_forbidden_leak(&val.to_string()));
            for k in ["boundless", "surplus", "venice", "arc"] { assert_eq!(val[k]["status"].as_str(), Some("disabled")); }
        }
    }

    #[tokio::test]
    async fn emergency_lock_cancels_inflight_long_running_companion_tasks() {
        assert!(is_long_running_companion_op("chat-stream"));
        assert!(is_long_running_companion_op("chat-turn"));
        assert!(is_long_running_companion_op("mesh-embeddings"));
        assert!(!is_long_running_companion_op("control-security-profile"));
        assert!(!is_long_running_companion_op("control-status"));

        let dir = tempfile::tempdir().unwrap();
        let companion = PhoneCompanionRuntime::open(dir.path());
        let handle = tauri::async_runtime::spawn(async { tokio::time::sleep(Duration::from_secs(60)).await; });
        companion.inflight_tasks.lock().unwrap().insert("ticket-1".into(), handle);
        companion.cancel_inflight_tasks();
        assert!(companion.inflight_tasks.lock().unwrap().is_empty());
    }

    #[test]
    fn companion_policy_blocks_local_only_anon_cloud_and_offline_session() {
        let mut cfg = cloak_core::CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.offline_session_enforced = false;
        assert!(check_companion_allowed(&cfg).is_ok());

        cfg.offline_session_enforced = true;
        assert!(matches!(check_companion_allowed(&cfg), Err(AppError::SecurityProfileBlocked(_))));

        cfg.offline_session_enforced = false;
        for blocked in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            cfg.set_security_profile(blocked);
            assert!(matches!(check_companion_allowed(&cfg), Err(AppError::SecurityProfileBlocked(_))));
        }
    }

    #[tokio::test]
    async fn companion_status_skips_lan_probe_and_fails_closed_when_restricted() {
        let dir = tempfile::tempdir().unwrap();
        let rt = Arc::new(CloakRuntime::open_in_dir(dir.path().to_path_buf(), dir.path().to_path_buf()));
        for (profile, offline) in [
            (SecurityProfile::LocalOnly, false),
            (SecurityProfile::AnonCloud, false),
            (SecurityProfile::PrivateCloud, true),
        ] {
            rt.door_state.update_config(|c| {
                c.set_security_profile(profile);
                c.offline_session_enforced = offline;
            });
            let st = rt.phone_companion.status(&rt, true, false).await;
            assert!(!st.available, "companion must report unavailable for ({profile:?}, offline={offline})");
            assert!(st.detected_lan_origin.is_none(), "must skip LAN UDP probe when restricted");
            assert!(st.problem.is_some(), "must surface actionable policy notice");
        }
    }

    #[tokio::test]
    async fn revoke_pairing_clears_persisted_state_offline_without_spawning_helper() {
        for (profile, offline) in [
            (SecurityProfile::LocalOnly, false),
            (SecurityProfile::AnonCloud, false),
            (SecurityProfile::PrivateCloud, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join(STORE_FILE), b"sealed-pairing").unwrap();
            fs::write(dir.path().join(TAILSCALE_ORIGIN_FILE), "https://pc.tail1234.ts.net:8443").unwrap();
            let rt = Arc::new(CloakRuntime::open_in_dir(dir.path().to_path_buf(), dir.path().to_path_buf()));
            rt.door_state.update_config(|c| {
                c.set_security_profile(profile);
                c.offline_session_enforced = offline;
            });
            assert!(rt.phone_companion.has_persisted_pairing());
            let st = rt.phone_companion.revoke_pairing(&rt).await.unwrap();
            assert!(!rt.phone_companion.is_helper_running(), "must never spawn cloak-handoff when restricted");
            assert!(!rt.phone_companion.has_persisted_pairing(), "must remove persisted pairing file offline");
            assert!(rt.phone_companion.saved_tailscale_origin().is_none(), "must remove persisted tailscale origin offline");
            assert!(!st.available && st.detected_lan_origin.is_none() && st.saved_tailscale_origin.is_none() && st.problem.is_some());
        }
    }
}
