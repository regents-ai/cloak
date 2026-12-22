//! Native pure-Rust Antseed Colony Worker (`antseed-worker-e2e/v3`) for `cloak-desktop-service`.
//!
//! - Uses `cloak_core::colony_e2e` (constant-time P-256 ECDH, HKDF-SHA256, AES-256-GCM, P-256
//!   ECDSA attestation, pure-data Join `.command` parser, request gate, payment ledger),
//!   `cloak_core::colony_transport` (EVM JSON-RPC + strict loopback local inference SSE),
//!   and `cloak_door::colony_ws` (pure-Rust RFC 6455 TLS WebSocket client).
//! - Acquires a `MemoryGovernor` work lease (`WorkLeaseKind::Antseed`, `BackgroundWork`,
//!   `Checkpointable`) and releases it ONLY AFTER all in-flight inference tasks and WebSockets
//!   have cleanly stopped (acknowledged drain-stop).
//! - Persists real serving sessions & daily utilization atomically into `antseed/colony-ledger.json`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::antseed_mcp::{
    AntseedColonySessionRecord, AntseedDurableSettlement, record_antseed_colony_serving_event,
};
use cloak_core::colony_crypto::{
    PayoutAuthSignRequest, SpendingAuthVerifyRequest, personal_sign_utf8,
    sign_payout_authorization, verify_spending_auth,
};
use cloak_core::colony_e2e::{
    COLONY_MAX_BUFFERED_ANSWER_BYTES, COLONY_ROUTE_METHOD, COLONY_ROUTE_PATH, ColonyJoinImport,
    ColonyPaymentLedger, ColonyPlan, ColonyRequestGate, ColonyServicePrice, ColonyUsageCounts,
    ColonyWorkerKeys, NonChannelAdmission, NonChannelCheck, build_signed_attestation,
    chunk_response_frames, decrypt_sealed_request, inspect_sealed_request, is_sealed_request_body,
    is_valid_evm_address, key_certificate_message, parse_join_bytes, parse_join_command,
    trusted_channels_for_chain, unix_now_secs, worker_auth_message,
};
use cloak_core::colony_transport::{
    ColonyPoolCodeVerdict, LocalInferenceResult, complete_local_inference, decode_base64_std,
    encode_base64_std, probe_loopback_models, rpc_chain_id, rpc_channel_state, rpc_payout_nonce,
    rpc_payout_of, rpc_pool_code_verdict, rpc_pool_credit,
};
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use cloak_door::colony_ws::{ColonyWsEvent, ColonyWsSender, connect_colony_ws};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use uuid::Uuid;

const DEFAULT_COLONY_LEASE_BYTES: u64 = 6 * 1024 * 1024 * 1024;
const MAX_PLAN_FILE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColonyRuntimeSnapshot {
    pub phase: String,
    pub plan: ColonyPlan,
    pub plan_ready: bool,
    pub worker_address: Option<String>,
    pub pool_seller: Option<String>,
    pub pool_code_verdict: String,
    pub pool_contract_verified: bool,
    pub linked_payout_wallet: Option<String>,
    pub share_bps: Option<u32>,
    pub metered_requests: u64,
    pub free_requests: u64,
    pub health_checks: u64,
    pub memory_lease_id: Option<u64>,
    pub memory_lease_bytes: Option<u64>,
    pub free_limit_needed: bool,
    pub external_colony_running: bool,
    pub host_on_battery: bool,
    pub host_high_thermal: bool,
    pub last_message: Option<String>,
    pub last_payout_code: Option<String>,
    pub pool_est_today_micro_usd: u64,
    pub pool_est_7d_micro_usd: u64,
    pub pool_est_total_micro_usd: u64,
}

struct ColonyInner {
    phase: String,
    plan: ColonyPlan,
    connection_gen: u64,
    user_paused: bool,
    worker_address: Option<String>,
    pool_seller: Option<String>,
    pool_verdict: ColonyPoolCodeVerdict,
    linked_payout_wallet: Option<String>,
    share_bps: Option<u32>,
    metered_requests: u64,
    free_requests: u64,
    health_checks: u64,
    lease_id: Option<u64>,
    lease_bytes: Option<u64>,
    free_limit_needed: bool,
    last_message: Option<String>,
    last_payout_code: Option<String>,
    pool_est_today_micro_usd: u64,
    pool_est_7d_micro_usd: u64,
    pool_est_total_micro_usd: u64,
    ws_sender: Option<ColonyWsSender>,
    worker_task: Option<JoinHandle<()>>,
    stop_notify: Arc<Notify>,
    active_requests: HashMap<String, JoinHandle<()>>,
    started_streams: HashSet<String>,
    sent_output: HashSet<String>,
    prices: HashMap<String, ColonyServicePrice>,
    trusted_chain_id: Option<u64>,
    trusted_channels: Option<String>,
    gate: ColonyRequestGate,
    ledger: ColonyPaymentLedger,
}

#[derive(Clone)]
pub struct ColonyWorkerController {
    data_dir: PathBuf,
    inner: Arc<Mutex<ColonyInner>>,
}

impl ColonyWorkerController {
    pub fn new(data_dir: PathBuf) -> Self {
        let plan = load_colony_plan_readonly(&data_dir).unwrap_or_default();
        let ledger_path = data_dir.join("antseed").join("colony-channels.json");
        let ledger = ColonyPaymentLedger::open(Some(ledger_path));
        Self {
            data_dir,
            inner: Arc::new(Mutex::new(ColonyInner {
                phase: "idle".into(),
                plan,
                connection_gen: 0,
                user_paused: false,
                worker_address: None,
                pool_seller: None,
                pool_verdict: ColonyPoolCodeVerdict::Checking,
                linked_payout_wallet: None,
                share_bps: None,
                metered_requests: 0,
                free_requests: 0,
                health_checks: 0,
                lease_id: None,
                lease_bytes: None,
                free_limit_needed: false,
                last_message: None,
                last_payout_code: None,
                pool_est_today_micro_usd: 0,
                pool_est_7d_micro_usd: 0,
                pool_est_total_micro_usd: 0,
                ws_sender: None,
                worker_task: None,
                stop_notify: Arc::new(Notify::new()),
                active_requests: HashMap::new(),
                started_streams: HashSet::new(),
                sent_output: HashSet::new(),
                prices: HashMap::new(),
                trusted_chain_id: None,
                trusted_channels: None,
                gate: ColonyRequestGate::new(),
                ledger,
            })),
        }
    }

    pub fn snapshot(&self, probe_host: bool) -> ColonyRuntimeSnapshot {
        let (ext, batt, therm) = if probe_host {
            (
                detect_external_colony_running(),
                detect_host_on_battery(),
                detect_host_high_thermal(),
            )
        } else {
            (false, false, false)
        };
        let g = self.inner.lock().expect("colony lock");
        ColonyRuntimeSnapshot {
            phase: g.phase.clone(),
            plan_ready: g.plan.is_pool_plan_ready(),
            plan: g.plan.clone(),
            worker_address: g.worker_address.clone(),
            pool_seller: g.pool_seller.clone(),
            pool_code_verdict: g.pool_verdict.label().to_owned(),
            pool_contract_verified: g.pool_verdict.is_verified(),
            linked_payout_wallet: g.linked_payout_wallet.clone(),
            share_bps: g.share_bps,
            metered_requests: g.metered_requests,
            free_requests: g.free_requests,
            health_checks: g.health_checks,
            memory_lease_id: g.lease_id,
            memory_lease_bytes: g.lease_bytes,
            free_limit_needed: g.free_limit_needed,
            external_colony_running: ext,
            host_on_battery: batt,
            host_high_thermal: therm,
            last_message: g.last_message.clone(),
            last_payout_code: g.last_payout_code.clone(),
            pool_est_today_micro_usd: g.pool_est_today_micro_usd,
            pool_est_7d_micro_usd: g.pool_est_7d_micro_usd,
            pool_est_total_micro_usd: g.pool_est_total_micro_usd,
        }
    }

    pub fn save_plan(&self, plan: ColonyPlan) -> Result<ColonyPlan, String> {
        if let Some(err) = plan.pool_problem() {
            return Err(err);
        }
        if let Some(err) = plan.service_problem() {
            return Err(err);
        }
        if let Some(err) = plan.pin_problem() {
            return Err(err);
        }
        if let Some(err) = plan.rpc_problem() {
            return Err(err);
        }
        if let Some(err) = plan.channels_problem() {
            return Err(err);
        }
        save_colony_plan_atomic(&self.data_dir, &plan)?;
        let mut g = self.inner.lock().expect("colony lock");
        g.plan = plan.clone();
        g.free_limit_needed = false;
        Ok(plan)
    }

    pub fn import_join_text(&self, raw: &str) -> Result<ColonyPlan, String> {
        self.apply_join_import(parse_join_command(raw)?)
    }

    pub fn import_join_bytes(&self, raw: &[u8]) -> Result<ColonyPlan, String> {
        self.apply_join_import(parse_join_bytes(raw)?)
    }

    fn apply_join_import(&self, imported: ColonyJoinImport) -> Result<ColonyPlan, String> {
        let mut plan = {
            let g = self.inner.lock().expect("colony lock");
            g.plan.clone()
        };
        if let Some(pool) = imported.pool {
            plan.pool = pool;
        }
        if let Some(svc) = imported.service {
            plan.service = svc;
        }
        if let Some(pin) = imported.pin {
            plan.pin = pin;
        }
        if let Some(rpc) = imported.rpc_url {
            plan.custom_rpc = rpc;
        }
        if let Some(ch) = imported.channels_override {
            plan.channels_override = ch;
        }
        if let Some(chain) = imported.chain {
            plan.chain = chain;
        }
        if let Some(fph) = imported.free_per_hour {
            plan.free_per_hour = fph;
        }
        save_colony_plan_atomic(&self.data_dir, &plan)?;
        let mut g = self.inner.lock().expect("colony lock");
        g.plan = plan.clone();
        g.last_message = Some(format!(
            "Imported Colony join plan for {}.",
            if plan.service.is_empty() {
                "pool"
            } else {
                &plan.service
            }
        ));
        Ok(plan)
    }

    pub fn start<FAcquire, FRelease>(
        &self,
        rt: &tokio::runtime::Handle,
        os_name: &str,
        estimated_bytes: Option<u64>,
        acquire_lease: FAcquire,
        on_worker_exit_release: FRelease,
    ) -> Result<ColonyRuntimeSnapshot, String>
    where
        FAcquire: FnOnce(u64) -> Result<u64, String>,
        FRelease: Fn(u64) + Send + Sync + 'static,
    {
        if os_name != "macos" {
            return Err(
                "Built-in Colony serving is currently active on macOS; Windows and Linux \
                 serving remain gated pending OS sandbox confinement and drain-stop."
                    .into(),
            );
        }
        if detect_external_colony_running() {
            return Err(
                "Quit the standalone Antseed Colony app before starting Cloak’s built-in worker."
                    .into(),
            );
        }
        if detect_host_high_thermal() {
            return Err(
                "Device thermal pressure is high; wait for cooling before starting Colony compute."
                    .into(),
            );
        }

        let plan = {
            let g = self.inner.lock().expect("colony lock");
            if matches!(
                g.phase.as_str(),
                "starting"
                    | "connecting"
                    | "waiting"
                    | "sharing"
                    | "paused"
                    | "retrying"
                    | "stopping"
                    | "stop_unconfirmed"
            ) {
                return Err(format!("Colony worker is already {}.", g.phase));
            }
            g.plan.clone()
        };
        plan.validate()?;

        let local_models = rt
            .block_on(probe_loopback_models(&plan.local_base_url))
            .map_err(|e| format!("Local model server check failed: {e}"))?;
        if !local_models.is_empty() && !local_models.iter().any(|m| m == plan.model_id.trim()) {
            return Err(format!(
                "Selected model '{}' is not served by {} (found: {}).",
                plan.model_id,
                plan.local_base_url,
                local_models.join(", ")
            ));
        }

        let keys =
            Arc::new(ColonyWorkerKeys::load_or_create(&self.data_dir).map_err(|e| e.to_string())?);
        let lease_bytes = estimated_bytes
            .filter(|&b| b > 0)
            .unwrap_or(DEFAULT_COLONY_LEASE_BYTES);
        let lease_id = acquire_lease(lease_bytes)?;

        let (gen_id, stop_notify) = {
            let mut g = self.inner.lock().expect("colony lock");
            g.connection_gen = g.connection_gen.saturating_add(1);
            g.phase = "connecting".into();
            g.user_paused = false;
            g.worker_address = Some(keys.address.clone());
            g.pool_seller = None;
            g.pool_verdict = ColonyPoolCodeVerdict::Checking;
            g.share_bps = None;
            g.lease_id = Some(lease_id);
            g.lease_bytes = Some(lease_bytes);
            g.free_limit_needed = false;
            g.last_message = Some("Connecting to Antseed Colony pool (E2EE v3)…".into());
            g.stop_notify = Arc::new(Notify::new());
            (g.connection_gen, Arc::clone(&g.stop_notify))
        };

        let ctrl = self.clone();
        let data_dir = self.data_dir.clone();
        let release_cb: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(on_worker_exit_release);
        let handle = rt.spawn(async move {
            run_colony_worker_loop(ctrl.clone(), data_dir, plan, keys, gen_id, stop_notify).await;
            // If the worker exited on its own (e.g. pool error / refused), drain and release lease.
            let (in_flight, release_lid) = {
                let mut g = ctrl.inner.lock().expect("colony lock");
                if g.connection_gen != gen_id {
                    (Vec::new(), None)
                } else {
                    g.ws_sender = None;
                    g.worker_task = None;
                    let reqs: Vec<JoinHandle<()>> =
                        g.active_requests.drain().map(|(_, h)| h).collect();
                    let lid = g.lease_id.take();
                    if lid.is_some() {
                        g.lease_bytes = None;
                    }
                    g.ledger.connection_ended(unix_now_secs());
                    g.gate.reset();
                    (reqs, lid)
                }
            };
            for h in &in_flight {
                h.abort();
            }
            for h in in_flight {
                let _ = h.await;
            }
            if let Some(lid) = release_lid {
                release_cb(lid);
                ctrl.persist_ledger_snapshot(0, 0);
            }
        });
        {
            let mut g = self.inner.lock().expect("colony lock");
            if g.connection_gen == gen_id {
                g.worker_task = Some(handle);
            } else {
                handle.abort();
            }
        }
        Ok(self.snapshot(false))
    }

    pub fn pause(&self) -> Result<ColonyRuntimeSnapshot, String> {
        let mut g = self.inner.lock().expect("colony lock");
        if g.phase != "sharing" {
            return Err("Colony worker is not currently sharing.".into());
        }
        g.user_paused = true;
        g.phase = "paused".into();
        g.last_message = Some("Paused sharing (service withdrawn from pool).".into());
        if let Some(sender) = &g.ws_sender {
            let _ = sender.send_text(json!({ "t": "services", "services": [] }).to_string());
        }
        drop(g);
        self.persist_ledger_snapshot(0, 0);
        Ok(self.snapshot(false))
    }

    pub fn resume(&self) -> Result<ColonyRuntimeSnapshot, String> {
        let mut g = self.inner.lock().expect("colony lock");
        if g.phase != "paused" {
            return Err("Colony worker is not currently paused.".into());
        }
        g.user_paused = false;
        g.phase = "sharing".into();
        g.last_message = Some(format!("Resumed sharing {}.", g.plan.service));
        if let Some(sender) = &g.ws_sender {
            let mut payload = json!({ "t": "services", "services": [g.plan.service] });
            if !g.plan.pin.trim().is_empty() {
                payload["models"] = json!({ g.plan.service.clone(): g.plan.pin.trim() });
            }
            let _ = sender.send_text(payload.to_string());
        }
        drop(g);
        self.persist_ledger_snapshot(0, 0);
        Ok(self.snapshot(false))
    }

    /// Stops Colony cleanly, waits for all in-flight inference tasks and WebSocket loops to drain,
    /// and invokes `release_lease(lease_id)` ONLY AFTER confirmed termination (never holding any
    /// caller lock across the async drain wait).
    pub fn stop_and_confirm<FRelease>(
        &self,
        rt: &tokio::runtime::Handle,
        reason: &str,
        expected_lease_id: Option<u64>,
        release_lease: FRelease,
    ) -> bool
    where
        FRelease: FnOnce(u64),
    {
        let (lease_to_release, worker_task, active_reqs, ws_sender, stop_notify) = {
            let mut g = self.inner.lock().expect("colony lock");
            if let Some(exp) = expected_lease_id
                && g.lease_id != Some(exp)
            {
                return true;
            }
            let was_active = g.worker_task.is_some()
                || g.ws_sender.is_some()
                || !g.active_requests.is_empty()
                || g.lease_id.is_some();
            if !was_active {
                g.phase = "idle".into();
                return true;
            }
            g.connection_gen = g.connection_gen.saturating_add(1);
            g.phase = "stopping".into();
            g.user_paused = false;
            g.last_message = Some(reason.to_owned());
            let sender = g.ws_sender.take();
            let task = g.worker_task.take();
            let reqs: Vec<JoinHandle<()>> = g.active_requests.drain().map(|(_, h)| h).collect();
            let notify = Arc::clone(&g.stop_notify);
            let lid = g.lease_id;
            (lid, task, reqs, sender, notify)
        };

        if let Some(sender) = ws_sender {
            let _ = sender.send_text(json!({ "t": "services", "services": [] }).to_string());
            sender.close();
        }
        stop_notify.notify_waiters();

        for h in &active_reqs {
            h.abort();
        }
        if let Some(ref task) = worker_task {
            task.abort();
        }

        let drained = rt.block_on(async {
            let wait = async {
                for h in active_reqs {
                    let _ = h.await;
                }
                if let Some(task) = worker_task {
                    let _ = task.await;
                }
            };
            tokio::time::timeout(Duration::from_secs(4), wait)
                .await
                .is_ok()
        });

        let mut g = self.inner.lock().expect("colony lock");
        let now = unix_now_secs();
        g.ledger.connection_ended(now);
        g.gate.reset();
        g.started_streams.clear();
        g.sent_output.clear();
        if drained {
            if let Some(lid) = lease_to_release {
                if g.lease_id == Some(lid) {
                    g.lease_id = None;
                    g.lease_bytes = None;
                }
                g.phase = "stopped".into();
                drop(g);
                release_lease(lid);
            } else {
                g.phase = "stopped".into();
                drop(g);
            }
            self.persist_ledger_snapshot(0, 0);
            true
        } else {
            g.phase = "stop_unconfirmed".into();
            g.last_message = Some(
                "Colony shutdown did not confirm within 4s; memory lease retained until stopped."
                    .into(),
            );
            false
        }
    }

    /// Generates an EIP-191 `antseed-link:` payout wallet authorization code for a verified
    /// AntseedColonyPool contract. Caller MUST verify OS owner presence & `ApprovalBindingV3` first.
    pub fn sign_payout_link_code(
        &self,
        rt: &tokio::runtime::Handle,
        payout_wallet: &str,
    ) -> Result<String, String> {
        let wallet = payout_wallet.trim();
        if !is_valid_evm_address(wallet) {
            return Err("Enter a valid non-zero 0x Base payout wallet address.".into());
        }
        let (pool_seller, verified, plan) = {
            let g = self.inner.lock().expect("colony lock");
            (
                g.pool_seller.clone(),
                g.pool_verdict.is_verified(),
                g.plan.clone(),
            )
        };
        let Some(pool) = pool_seller.filter(|_| verified) else {
            return Err(
                "Payout links require joining a pool with a verified AntseedColonyPool contract."
                    .into(),
            );
        };
        let keys = ColonyWorkerKeys::load_or_create(&self.data_dir).map_err(|e| e.to_string())?;
        let rpcs = plan.resolved_rpcs();
        let (chain_id, nonce) = rt.block_on(async {
            let cid = rpc_chain_id(&rpcs).await?;
            let n = rpc_payout_nonce(&rpcs, &keys.address, &pool).await?;
            Ok::<(u64, u64), String>((cid, n))
        })?;
        let deadline = unix_now_secs().saturating_add(3600);
        let signed = sign_payout_authorization(&PayoutAuthSignRequest {
            private_key_hex: keys.eth_private_key_hex().to_owned(),
            chain_id,
            pool,
            worker: keys.address.clone(),
            payout: wallet.to_owned(),
            nonce,
            deadline,
        })
        .map_err(|e| e.to_string())?;
        {
            let mut g = self.inner.lock().expect("colony lock");
            g.last_payout_code = Some(signed.code.clone());
            g.linked_payout_wallet = Some(wallet.to_owned());
        }
        self.persist_ledger_snapshot(0, 0);
        Ok(signed.code)
    }

    fn persist_ledger_snapshot(&self, requests_delta: u32, minutes_delta: u32) {
        let (sess, settlement) = {
            let g = self.inner.lock().expect("colony lock");
            let now_rfc = Utc::now().to_rfc3339();
            let sess = (!g.plan.service.trim().is_empty()).then(|| AntseedColonySessionRecord {
                service: g.plan.service.clone(),
                pool_label: if g.pool_verdict.is_verified() {
                    "Base Colony Pool (Verified)".into()
                } else if g.plan.pool.trim().is_empty() {
                    "Colony Pool".into()
                } else {
                    ColonyPlan::normalized_pool_url(&g.plan.pool)
                },
                model_id: g.plan.model_id.clone(),
                engine: "loopback-local".into(),
                phase: g.phase.clone(),
                e2ee_active: true,
                metered_requests: g.metered_requests,
                free_requests: g.free_requests,
                health_checks: g.health_checks,
                worker_share_bps: g.share_bps,
                memory_lease_bytes: g.lease_bytes,
                updated_at: Some(now_rfc.clone()),
            });
            let st = AntseedDurableSettlement {
                settled_claimable_micro_usd: 0,
                pending_channel_micro_usd: g.ledger.pending_owed_micro_usd(),
                pool_est_today_micro_usd: g.pool_est_today_micro_usd,
                pool_est_7d_micro_usd: g.pool_est_7d_micro_usd,
                pool_est_total_micro_usd: g.pool_est_total_micro_usd,
                chain_id: g
                    .trusted_chain_id
                    .unwrap_or_else(|| g.plan.chain.default_chain_id()),
                pool_contract_verified: g.pool_verdict.is_verified(),
                linked_payout_wallet: g.linked_payout_wallet.clone(),
                worker_address: g.worker_address.clone(),
                last_report_at: Some(now_rfc),
            };
            (sess, st)
        };
        let _ = record_antseed_colony_serving_event(
            &self.data_dir,
            sess,
            requests_delta,
            minutes_delta,
            Some(settlement),
            Utc::now(),
        );
    }
}

async fn run_colony_worker_loop(
    ctrl: ColonyWorkerController,
    _data_dir: PathBuf,
    plan: ColonyPlan,
    keys: Arc<ColonyWorkerKeys>,
    gen_id: u64,
    stop_notify: Arc<Notify>,
) {
    let mut backoff_secs = 1u64;
    let mut attempt = 0u32;

    loop {
        if ctrl.inner.lock().expect("colony lock").connection_gen != gen_id {
            return;
        }
        match connect_colony_ws(&plan.pool, Duration::from_secs(15)).await {
            Ok(mut ws) => {
                backoff_secs = 1;
                attempt = 0;
                let sender = ws.sender.clone();
                {
                    let mut g = ctrl.inner.lock().expect("colony lock");
                    if g.connection_gen != gen_id {
                        ws.abort();
                        return;
                    }
                    g.ws_sender = Some(sender.clone());
                    g.phase = "waiting".into();
                    g.last_message =
                        Some("Connected to Colony pool; waiting for challenge…".into());
                }

                let mut last_heard = Instant::now();
                let mut ping_iv = tokio::time::interval(Duration::from_secs(15));
                let mut stats_iv = tokio::time::interval(Duration::from_secs(30));
                ping_iv.tick().await;
                stats_iv.tick().await;

                loop {
                    tokio::select! {
                        _ = stop_notify.notified() => {
                            ws.abort();
                            return;
                        }
                        _ = ping_iv.tick() => {
                            if last_heard.elapsed() >= Duration::from_secs(45) {
                                break;
                            }
                            let _ = sender.send_ping();
                        }
                        _ = stats_iv.tick() => {
                            let req = json!({ "t": "stats-request", "id": Uuid::new_v4().to_string() });
                            let _ = sender.send_text(req.to_string());
                        }
                        ev = ws.events.recv() => {
                            match ev {
                                Some(ColonyWsEvent::Pong) => {
                                    last_heard = Instant::now();
                                }
                                Some(ColonyWsEvent::Text(text)) => {
                                    last_heard = Instant::now();
                                    let keep_going = handle_colony_frame(
                                        &ctrl, &plan, &keys, &sender, gen_id, &text,
                                    ).await;
                                    if !keep_going {
                                        ws.abort();
                                        return;
                                    }
                                }
                                Some(ColonyWsEvent::Closed(why)) => {
                                    let mut g = ctrl.inner.lock().expect("colony lock");
                                    if g.connection_gen == gen_id {
                                        g.last_message = Some(format!("Pool disconnected ({why}). Retrying…"));
                                    }
                                    break;
                                }
                                None => break,
                            }
                        }
                    }
                }
                ws.abort();
            }
            Err(err) => {
                let mut g = ctrl.inner.lock().expect("colony lock");
                if g.connection_gen != gen_id {
                    return;
                }
                g.last_message = Some(format!("Colony connect failed: {err}"));
            }
        }

        // Connection ended: cancel in-flight requests and schedule bounded reconnect.
        let in_flight: Vec<JoinHandle<()>> = {
            let mut g = ctrl.inner.lock().expect("colony lock");
            if g.connection_gen != gen_id {
                return;
            }
            g.ws_sender = None;
            g.phase = "retrying".into();
            g.ledger.connection_ended(unix_now_secs());
            g.gate.reset();
            g.started_streams.clear();
            g.sent_output.clear();
            attempt = attempt.saturating_add(1);
            g.last_message = Some(format!("Reconnecting to Colony pool (attempt {attempt})…"));
            g.active_requests.drain().map(|(_, h)| h).collect()
        };
        for h in in_flight {
            h.abort();
        }
        tokio::select! {
            _ = stop_notify.notified() => return,
            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
        }
        backoff_secs = (backoff_secs * 2).min(60);
    }
}

async fn handle_colony_frame(
    ctrl: &ColonyWorkerController,
    plan: &ColonyPlan,
    keys: &Arc<ColonyWorkerKeys>,
    sender: &ColonyWsSender,
    gen_id: u64,
    text: &str,
) -> bool {
    let Ok(frame) = serde_json::from_str::<Value>(text) else {
        return true;
    };
    let Some(msg_type) = frame.get("t").and_then(Value::as_str) else {
        return true;
    };
    match msg_type {
        "challenge" => {
            let (Some(pool), Some(nonce), Some(seller)) = (
                frame.get("pool").and_then(Value::as_str),
                frame.get("nonce").and_then(Value::as_str),
                frame.get("seller").and_then(Value::as_str),
            ) else {
                return true;
            };
            let paused = {
                let mut g = ctrl.inner.lock().expect("colony lock");
                if g.connection_gen != gen_id {
                    return false;
                }
                g.pool_seller = Some(seller.to_owned());
                g.pool_verdict = ColonyPoolCodeVerdict::Checking;
                g.user_paused
            };
            // Spawn async on-chain pool contract verification.
            let ctrl_v = ctrl.clone();
            let rpcs = plan.resolved_rpcs();
            let seller_owned = seller.to_owned();
            let worker_addr = keys.address.clone();
            tokio::spawn(async move {
                let verdict = rpc_pool_code_verdict(&rpcs, &seller_owned).await;
                let payout = if verdict.is_verified() {
                    rpc_payout_of(&rpcs, &worker_addr, &seller_owned)
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                let mut g = ctrl_v.inner.lock().expect("colony lock");
                if g.connection_gen == gen_id {
                    g.pool_verdict = verdict;
                    if payout.is_some() {
                        g.linked_payout_wallet = payout;
                    }
                }
            });

            let offered: Vec<&str> = if paused {
                Vec::new()
            } else {
                vec![plan.service.as_str()]
            };
            let expires = unix_now_secs().saturating_add(24 * 3600);
            let auth_sig = match personal_sign_utf8(
                keys.eth_private_key_hex(),
                &worker_auth_message(pool, nonce),
            ) {
                Ok(s) => s,
                Err(_) => return false,
            };
            let cert_sig = match personal_sign_utf8(
                keys.eth_private_key_hex(),
                &key_certificate_message(
                    seller,
                    &keys.encryption_key_hex(),
                    expires,
                    &keys.attestation_key_hex(),
                ),
            ) {
                Ok(s) => s,
                Err(_) => return false,
            };
            let Ok(att) = build_signed_attestation(keys, nonce, unix_now_secs()) else {
                return false;
            };
            let mut hello = json!({
                "t": "hello",
                "address": keys.address,
                "signature": auth_sig,
                "services": offered,
                "maxConcurrency": ColonyRequestGate::MAX_CONCURRENCY,
                "serveFree": plan.free_per_hour > 0,
                "encryption": {
                    "key": keys.encryption_key_hex(),
                    "expires": expires,
                    "certificate": cert_sig,
                    "attestationKey": keys.attestation_key_hex(),
                },
                "attestation": att,
                "agent": "regents-cloak/0.12",
            });
            if !paused && !plan.pin.trim().is_empty() {
                hello["models"] = json!({ plan.service.clone(): plan.pin.trim() });
            }
            let _ = sender.send_text(hello.to_string());
        }
        "welcome" => {
            let accepted_present = frame.get("accepted").is_some();
            let accepted: Vec<String> = frame
                .get("accepted")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let rejected: Vec<String> = frame
                .get("rejected")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let bps = frame
                .get("workerShareBps")
                .and_then(Value::as_u64)
                .map(|v| v.min(10_000) as u32);
            let mut parsed_prices = HashMap::new();
            if let Some(map) = frame.get("prices").and_then(Value::as_object) {
                for (k, v) in map {
                    if let Some(p) = ColonyServicePrice::parse(v) {
                        parsed_prices.insert(k.clone(), p);
                    }
                }
            }
            let free_pool = parsed_prices
                .get(&plan.service)
                .is_some_and(|p| !p.is_chargeable());
            let mut g = ctrl.inner.lock().expect("colony lock");
            if g.connection_gen != gen_id {
                return false;
            }
            g.prices = parsed_prices;
            let refused = rejected.iter().any(|r| r == &plan.service)
                || (!accepted.is_empty() && !accepted.iter().any(|a| a == &plan.service))
                || (accepted_present && accepted.is_empty());
            if !g.user_paused && refused {
                g.phase = "failed".into();
                g.last_message = Some(format!(
                    "Pool declined {}. Confirm service name, model pin, and free request limit.",
                    plan.service
                ));
                return false;
            }
            g.share_bps = bps;
            g.phase = if g.user_paused {
                "paused".into()
            } else {
                "sharing".into()
            };
            g.free_limit_needed = free_pool && plan.free_per_hour == 0;
            g.last_message = if g.free_limit_needed {
                Some("Free pool detected while Free requests/hr is 0. Raise Free requests/hr above 0 and restart.".into())
            } else {
                Some("Serving Colony over P-256 E2EE v3.".into())
            };
            drop(g);
            ctrl.persist_ledger_snapshot(0, 0);
            let _ = sender.send_text(
                json!({ "t": "stats-request", "id": Uuid::new_v4().to_string() }).to_string(),
            );
        }
        "request" => {
            let Some(id) = frame.get("id").and_then(Value::as_str).map(str::to_owned) else {
                return true;
            };
            let reserve_err = {
                let mut g = ctrl.inner.lock().expect("colony lock");
                if g.connection_gen != gen_id {
                    return false;
                }
                if g.phase != "sharing" || g.user_paused {
                    Some("Worker is paused or not sharing".to_owned())
                } else if g.ledger.awaiting_delivery(&id) {
                    Some("Duplicate request id".to_owned())
                } else {
                    g.gate.reserve(&id).err()
                }
            };
            if let Some(msg) = reserve_err {
                let _ = sender.send_text(
                    json!({ "t": "response-error", "id": id, "message": msg }).to_string(),
                );
                return true;
            }
            let ctrl_req = ctrl.clone();
            let plan_req = plan.clone();
            let keys_req = Arc::clone(keys);
            let sender_req = sender.clone();
            let id_req = id.clone();
            let handle = tokio::spawn(async move {
                serve_encrypted_request(
                    &ctrl_req,
                    &plan_req,
                    &keys_req,
                    &sender_req,
                    gen_id,
                    &id_req,
                    frame,
                )
                .await;
                let mut g = ctrl_req.inner.lock().expect("colony lock");
                if g.connection_gen == gen_id {
                    g.gate.release(&id_req);
                    g.active_requests.remove(&id_req);
                }
            });
            ctrl.inner
                .lock()
                .expect("colony lock")
                .active_requests
                .insert(id, handle);
        }
        "attest" => {
            if let Some(nonce) = frame.get("nonce").and_then(Value::as_str)
                && let Ok(att) = build_signed_attestation(keys, nonce, unix_now_secs())
            {
                let _ =
                    sender.send_text(json!({ "t": "attestation", "attestation": att }).to_string());
            }
        }
        "cancel" => {
            if let Some(id) = frame.get("id").and_then(Value::as_str) {
                let mut g = ctrl.inner.lock().expect("colony lock");
                if let Some(h) = g.active_requests.remove(id) {
                    h.abort();
                }
                g.ledger.cancelled(id, unix_now_secs());
            }
        }
        "delivered" => {
            if let Some(id) = frame.get("id").and_then(Value::as_str) {
                let mut g = ctrl.inner.lock().expect("colony lock");
                let running = g.active_requests.contains_key(id);
                g.ledger.delivered(id, running);
            }
        }
        "stats" => {
            if let Some(raw) = frame.get("stats").and_then(Value::as_object) {
                let parse_units = |k: &str| {
                    raw.get(k).and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                    })
                };
                if let (Some(d), Some(w), Some(t)) = (
                    parse_units("earnedToday"),
                    parse_units("earnedLast7Days"),
                    parse_units("earnedTotal"),
                ) {
                    {
                        let mut g = ctrl.inner.lock().expect("colony lock");
                        g.pool_est_today_micro_usd = d;
                        g.pool_est_7d_micro_usd = w;
                        g.pool_est_total_micro_usd = t;
                    }
                    ctrl.persist_ledger_snapshot(0, 0);
                }
            }
        }
        "error" => {
            let msg = frame
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Pool reported an error.");
            let mut g = ctrl.inner.lock().expect("colony lock");
            g.phase = "failed".into();
            g.last_message = Some(format!("Pool error: {msg}"));
            return false;
        }
        _ => {}
    }
    true
}

async fn serve_encrypted_request(
    ctrl: &ColonyWorkerController,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    sender: &ColonyWsSender,
    gen_id: u64,
    id: &str,
    frame: Value,
) {
    let fail = |msg: &str| {
        let _ = sender
            .send_text(json!({ "t": "response-error", "id": id, "message": msg }).to_string());
    };
    let method_ok = frame.get("method").and_then(Value::as_str) == Some(COLONY_ROUTE_METHOD);
    let path_ok = frame.get("path").and_then(Value::as_str) == Some(COLONY_ROUTE_PATH);
    let Some(body_b64) = frame.get("body").and_then(Value::as_str) else {
        fail("Unsupported route");
        return;
    };
    let Ok(body) = decode_base64_std(body_b64) else {
        fail("Malformed request body encoding");
        return;
    };
    if !method_ok || !path_ok {
        fail("Unsupported route");
        return;
    }
    if !is_sealed_request_body(&body) {
        fail("Unencrypted request refused: this worker only serves end-to-end encrypted requests");
        return;
    }
    let sealed = match inspect_sealed_request(&body, &keys.address) {
        Ok(s) => s,
        Err(e) => {
            fail(&e.to_string());
            return;
        }
    };
    if sealed.model != plan.service {
        fail(&format!("Not serving {}", sealed.model));
        return;
    }

    let is_check = frame.get("check").and_then(Value::as_bool) == Some(true);
    let now_unix = unix_now_secs();
    let mut check_max_tokens: Option<u32> = None;
    let mut owed: Option<(String, ColonyServicePrice)> = None;
    let admitted_kind: &'static str;

    let non_channel = {
        let mut g = ctrl.inner.lock().expect("colony lock");
        let price = g.prices.get(&sealed.model).copied();
        g.gate.admit_non_channel(&NonChannelCheck {
            buyer: sealed.buyer.as_deref(),
            channel: sealed.channel.as_deref(),
            pool_check: is_check,
            body_bytes: sealed.body_bytes,
            price: price.as_ref(),
            free_per_hour: plan.free_per_hour,
            now_unix,
        })
    };

    if let Some(adm) = non_channel {
        match adm {
            NonChannelAdmission::Check { max_tokens } => {
                check_max_tokens = Some(max_tokens);
                admitted_kind = "check";
            }
            NonChannelAdmission::Free => {
                let (Some(binding), Some(exp)) = (sealed.binding_hex.as_deref(), sealed.expires)
                else {
                    fail("Free requests must be signed by the buyer");
                    return;
                };
                let mut g = ctrl.inner.lock().expect("colony lock");
                if let Err(dup) = g.gate.claim_once(binding, exp, now_unix) {
                    fail(&dup);
                    return;
                }
                g.gate.record_free_accepted(now_unix);
                admitted_kind = "free";
            }
            NonChannelAdmission::Refused(reason) => {
                fail(&reason);
                return;
            }
        }
    } else {
        // Paid channel verification against Base / Base Sepolia RPC.
        let (Some(channel), Some(buyer), Some(binding), Some(exp)) = (
            sealed.channel.clone(),
            sealed.buyer.clone(),
            sealed.binding_hex.clone(),
            sealed.expires,
        ) else {
            fail("Missing channel or buyer signature for paid request");
            return;
        };
        let (price, pool_seller, verdict, cached_cid, cached_ch) = {
            let g = ctrl.inner.lock().expect("colony lock");
            (
                g.prices.get(&sealed.model).copied(),
                g.pool_seller.clone(),
                g.pool_verdict.clone(),
                g.trusted_chain_id,
                g.trusted_channels.clone(),
            )
        };
        let (Some(price), Some(pool_seller)) = (price.filter(|p| p.is_chargeable()), pool_seller)
        else {
            fail("Missing price or pool seller for paid request");
            return;
        };
        let rpcs = plan.resolved_rpcs();
        let (cid, ch_addr) = match (cached_cid, cached_ch) {
            (Some(c), Some(a)) => (c, a),
            _ => {
                let Ok(c) = rpc_chain_id(&rpcs).await else {
                    fail("On-chain RPC chainId check failed");
                    return;
                };
                let explicit_override =
                    !plan.custom_rpc.trim().is_empty() && !plan.channels_override.trim().is_empty();
                if !explicit_override && c != plan.chain.default_chain_id() {
                    fail("RPC chain ID does not match selected Colony network");
                    return;
                }
                let Some(a) = trusted_channels_for_chain(c, Some(&plan.channels_override)) else {
                    fail("No trusted AntseedChannels contract for chain");
                    return;
                };
                let mut g = ctrl.inner.lock().expect("colony lock");
                g.trusted_chain_id = Some(c);
                g.trusted_channels = Some(a.clone());
                (c, a)
            }
        };
        let ch_state =
            match rpc_channel_state(&rpcs, &channel, &buyer, &pool_seller, &ch_addr).await {
                Ok(s) => s,
                Err(e) => {
                    fail(&format!("On-chain channel check failed: {e}"));
                    return;
                }
            };
        if ch_state.closed {
            ctrl.inner
                .lock()
                .expect("colony lock")
                .ledger
                .mark_closed(&channel);
        }
        if ch_state.belongs != Some(true) {
            fail("Channel does not belong to this buyer and pool");
            return;
        }
        let mut attributed = 0u64;
        let mut cumulative = 0u64;
        if let Some(ref pay) = sealed.payment
            && let Ok(ver) = verify_spending_auth(&SpendingAuthVerifyRequest {
                channel_hex: channel.clone(),
                cumulative_amount: pay.cumulative_amount.clone(),
                metadata_hex: pay.metadata_hex.clone(),
                signature_hex: pay.signature_hex.clone(),
                buyer: buyer.clone(),
                worker: keys.address.clone(),
                deposit: ch_state.deposit,
                chain_id: cid,
                channels_address: ch_addr.clone(),
            })
        {
            attributed = ver.attributed;
            cumulative = ver.cumulative;
        }
        let mut credited = 0u64;
        match verdict {
            ColonyPoolCodeVerdict::Verified => {
                if let Ok(Some(cr)) =
                    rpc_pool_credit(&rpcs, &channel, &keys.address, &pool_seller).await
                {
                    if !cr
                        .channels
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case(&ch_addr))
                    {
                        fail("Pool settles on a different Channels contract");
                        return;
                    }
                    ctrl.inner.lock().expect("colony lock").ledger.reconcile(
                        &channel,
                        cr.settled,
                        cr.credited,
                        cr.held,
                    );
                    attributed = ColonyPaymentLedger::redeemable(
                        attributed,
                        cumulative,
                        cr.settled,
                        cr.credited,
                        cr.held,
                    );
                    credited = cr.credited;
                }
            }
            ColonyPoolCodeVerdict::NoContract => {}
            ColonyPoolCodeVerdict::Unverified(_) => attributed = 0,
            ColonyPoolCodeVerdict::Checking | ColonyPoolCodeVerdict::Unreadable => {
                fail("Could not verify pool contract yet; retry shortly");
                return;
            }
        }

        let admit_res = {
            let mut g = ctrl.inner.lock().expect("colony lock");
            if g.connection_gen != gen_id || g.phase != "sharing" {
                return;
            }
            if let Err(refused) = g
                .ledger
                .admit(&channel, attributed, cumulative, credited, now_unix)
            {
                Err(refused)
            } else if let Err(dup) = g.gate.claim_once(&binding, exp, now_unix) {
                g.ledger.released(&channel);
                Err(dup)
            } else {
                Ok(())
            }
        };
        if let Err(msg) = admit_res {
            fail(&msg);
            return;
        }
        owed = Some((channel, price));
        admitted_kind = "paid";
    }

    let mut opened = match decrypt_sealed_request(sealed, keys) {
        Ok(o) => o,
        Err(e) => {
            if let Some((ch, _)) = &owed {
                ctrl.inner.lock().expect("colony lock").ledger.released(ch);
            }
            fail(&e.to_string());
            return;
        }
    };
    let Ok(mut inner) = serde_json::from_slice::<Value>(&opened.body) else {
        if let Some((ch, _)) = &owed {
            ctrl.inner.lock().expect("colony lock").ledger.released(ch);
        }
        fail("Decrypted request is not valid JSON");
        return;
    };
    let stream = inner
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    inner["model"] = json!(plan.model_id);
    if stream {
        let opts = inner
            .get("stream_options")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut merged = opts;
        merged.insert("include_usage".into(), json!(true));
        inner["stream_options"] = Value::Object(merged);
    }
    if let Some(max_tok) = check_max_tokens {
        let cur = inner
            .get("max_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(max_tok))
            .min(u64::from(max_tok))
            .max(1);
        inner["max_tokens"] = json!(cur);
        inner["reasoning_effort"] = json!("none");
        inner["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }
    let Ok(fwd_bytes) = serde_json::to_vec(&inner) else {
        if let Some((ch, _)) = &owed {
            ctrl.inner.lock().expect("colony lock").ledger.released(ch);
        }
        fail("Could not encode local model request");
        return;
    };

    {
        let mut g = ctrl.inner.lock().expect("colony lock");
        match admitted_kind {
            "check" => g.health_checks = g.health_checks.saturating_add(1),
            "free" => g.free_requests = g.free_requests.saturating_add(1),
            _ => g.metered_requests = g.metered_requests.saturating_add(1),
        }
    }

    let _ = sender.send_text(json!({ "t": "accepted", "id": id }).to_string());

    let mut answered: Option<ColonyUsageCounts> = None;
    let inf_res = complete_local_inference(
        &plan.local_base_url,
        fwd_bytes,
        stream,
        |event_line, usage_obj| {
            let started_now = {
                let mut g = ctrl.inner.lock().expect("colony lock");
                g.started_streams.insert(id.to_owned())
            };
            if started_now {
                sender.send_text(
                    json!({
                        "t": "response-start",
                        "id": id,
                        "status": 200,
                        "headers": { "content-type": "text/event-stream" },
                    })
                    .to_string(),
                )?;
            }
            let sealed_chunk = opened
                .sealer
                .seal_event(&event_line, 200, usage_obj.as_ref())
                .map_err(|e| e.to_string())?;
            ctrl.inner
                .lock()
                .expect("colony lock")
                .sent_output
                .insert(id.to_owned());
            sender.send_text(
                json!({
                    "t": "response-chunk",
                    "id": id,
                    "data": encode_base64_std(&sealed_chunk),
                })
                .to_string(),
            )
        },
    )
    .await;

    match inf_res {
        Ok(LocalInferenceResult::Streamed { status, counts }) => {
            let need_start = {
                let mut g = ctrl.inner.lock().expect("colony lock");
                g.started_streams.insert(id.to_owned())
            };
            if need_start {
                let _ = sender.send_text(
                    json!({
                        "t": "response-start",
                        "id": id,
                        "status": status,
                        "headers": { "content-type": "text/event-stream" },
                    })
                    .to_string(),
                );
            }
            if let Ok(tail) = opened.sealer.finish(status) {
                ctrl.inner
                    .lock()
                    .expect("colony lock")
                    .sent_output
                    .insert(id.to_owned());
                let ok_tail = sender
                    .send_text(
                        json!({
                            "t": "response-chunk",
                            "id": id,
                            "data": encode_base64_std(&tail),
                        })
                        .to_string(),
                    )
                    .is_ok();
                if ok_tail
                    && sender
                        .send_text(json!({ "t": "response-end", "id": id }).to_string())
                        .is_ok()
                {
                    answered = Some(counts);
                }
            }
        }
        Ok(LocalInferenceResult::Buffered {
            status,
            body,
            usage,
            counts,
        }) => {
            if let Ok(sealed_body) = opened.sealer.seal_body(&body, status, usage.as_ref()) {
                if sealed_body.len() > COLONY_MAX_BUFFERED_ANSWER_BYTES {
                    let err_payload = br#"{"error":{"message":"Response exceeds pool buffered limit","type":"invalid_request_error"}}"#;
                    if let Ok(se) = opened.sealer.seal_body(err_payload, 413, None) {
                        let _ = sender.send_text(
                            json!({
                                "t": "response-start",
                                "id": id,
                                "status": 413,
                                "headers": { "content-type": "application/json" },
                            })
                            .to_string(),
                        );
                        for ch in chunk_response_frames(&se, id) {
                            let _ = sender.send_text(ch.to_string());
                        }
                        let _ =
                            sender.send_text(json!({ "t": "response-end", "id": id }).to_string());
                    }
                } else if sender
                    .send_text(
                        json!({
                            "t": "response-start",
                            "id": id,
                            "status": status,
                            "headers": { "content-type": "application/json" },
                        })
                        .to_string(),
                    )
                    .is_ok()
                {
                    let mut all_ok = true;
                    for ch in chunk_response_frames(&sealed_body, id) {
                        ctrl.inner
                            .lock()
                            .expect("colony lock")
                            .sent_output
                            .insert(id.to_owned());
                        if sender.send_text(ch.to_string()).is_err() {
                            all_ok = false;
                            break;
                        }
                    }
                    if all_ok
                        && sender
                            .send_text(json!({ "t": "response-end", "id": id }).to_string())
                            .is_ok()
                    {
                        answered = Some(counts);
                    }
                }
            }
        }
        Err(err) => {
            let started = ctrl
                .inner
                .lock()
                .expect("colony lock")
                .started_streams
                .contains(id);
            if !started {
                fail(&format!("Local model server error: {err}"));
            }
        }
    }

    // Reconcile ledger state and record real serving event into colony-ledger.json.
    {
        let mut g = ctrl.inner.lock().expect("colony lock");
        if g.connection_gen == gen_id {
            let had_out = g.sent_output.remove(id);
            let had_start = g.started_streams.remove(id);
            if let Some((ch, price)) = owed {
                if let Some(cnt) = answered {
                    let cost = price.cost_units(cnt.prompt, cnt.cached, cnt.completion);
                    g.ledger.sent(id, &ch, cost);
                } else if had_out || had_start {
                    g.ledger.interrupted(&ch, unix_now_secs());
                } else {
                    g.ledger.released(&ch);
                }
            }
            g.ledger.finished(id);
        }
    }
    if answered.is_some() {
        ctrl.persist_ledger_snapshot(1, 0);
    }
}

fn load_colony_plan_readonly(data_dir: &Path) -> Option<ColonyPlan> {
    let path = data_dir.join("antseed").join("colony-plan.json");
    let bytes =
        read_bounded_regular_file_if_present(&path, MAX_PLAN_FILE_BYTES, "colony-plan").ok()??;
    serde_json::from_slice(&bytes).ok()
}

fn save_colony_plan_atomic(data_dir: &Path, plan: &ColonyPlan) -> Result<(), String> {
    let dir = data_dir.join("antseed");
    let path = dir.join("colony-plan.json");
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink antseed dir: {e}"))?;
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink colony-plan.json: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare antseed dir: {e}"))?;
    let bytes = serde_json::to_vec_pretty(plan)
        .map_err(|e| format!("Could not serialize colony plan: {e}"))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not save colony plan: {e}"))
}

pub(crate) fn detect_external_colony_running() -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("pgrep")
            .args(["-x", "AntseedColony"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

pub(crate) fn detect_host_on_battery() -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("pmset")
            .args(["-g", "batt"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()
            .is_some_and(|out| String::from_utf8_lossy(&out.stdout).contains("Battery Power"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

pub(crate) fn detect_host_high_thermal() -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("pmset")
            .args(["-g", "therm"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()
            .is_some_and(|out| {
                let txt = String::from_utf8_lossy(&out.stdout);
                txt.lines().any(|l| {
                    l.contains("CPU_Speed_Limit")
                        && l.split('=')
                            .nth(1)
                            .and_then(|v| v.trim().parse::<u32>().ok())
                            .is_some_and(|pct| pct < 60)
                })
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
