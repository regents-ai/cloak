//! Native pure-Rust Antseed Colony Worker (`antseed-worker-e2e/v3`) for `cloak-desktop-service`.
//!
//! Acquires a `MemoryGovernor` work lease and releases it ONLY AFTER all in-flight inference
//! tasks and WebSockets have cleanly stopped (acknowledged drain-stop).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::antseed_mcp::{
    AntseedColonySessionRecord, AntseedDurableSettlement, record_antseed_colony_serving_event,
};
use cloak_core::colony_crypto as cc;
use cloak_core::colony_e2e::{
    self as ce, ColonyPaymentLedger, ColonyPlan, ColonyRequestGate, ColonyServicePrice,
    ColonyUsageCounts, ColonyWorkerKeys, NonChannelAdmission, NonChannelCheck, SealedColonyRequest,
};
use cloak_core::colony_transport::{self as ct, ColonyPoolCodeVerdict, LocalInferenceResult};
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
const BUSY_PHASES: &[&str] = &[
    "starting",
    "connecting",
    "waiting",
    "sharing",
    "paused",
    "retrying",
    "stopping",
    "stop_unconfirmed",
];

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
    snap: ColonyRuntimeSnapshot,
    connection_gen: u64,
    user_paused: bool,
    pool_verdict: ColonyPoolCodeVerdict,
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

impl ColonyInner {
    fn reset_connection(&mut self, now: u64) -> Vec<JoinHandle<()>> {
        self.ws_sender = None;
        self.ledger.connection_ended(now);
        self.gate.reset();
        self.started_streams.clear();
        self.sent_output.clear();
        self.active_requests.drain().map(|(_, h)| h).collect()
    }

    fn clear_lease(&mut self, expected: Option<u64>) -> Option<u64> {
        let lid = expected.map_or(self.snap.memory_lease_id, |e| {
            (self.snap.memory_lease_id == Some(e)).then_some(e)
        })?;
        self.snap.memory_lease_id = None;
        self.snap.memory_lease_bytes = None;
        Some(lid)
    }
}

#[derive(Clone)]
pub struct ColonyWorkerController {
    data_dir: PathBuf,
    inner: Arc<Mutex<ColonyInner>>,
}

macro_rules! set_if {
    ($($dst:expr => $src:expr;)+) => {
        $(if let Some(v) = $src { $dst = v; })+
    };
}

impl ColonyWorkerController {
    pub fn new(data_dir: PathBuf) -> Self {
        let plan = load_colony_plan_readonly(&data_dir).unwrap_or_default();
        let ledger = ColonyPaymentLedger::open(Some(data_dir.join("antseed/colony-channels.json")));
        Self {
            data_dir,
            inner: Arc::new(Mutex::new(ColonyInner {
                snap: ColonyRuntimeSnapshot {
                    phase: "idle".into(),
                    plan,
                    ..Default::default()
                },
                connection_gen: 0,
                user_paused: false,
                pool_verdict: ColonyPoolCodeVerdict::Checking,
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

    fn lock(&self) -> MutexGuard<'_, ColonyInner> {
        self.inner.lock().expect("colony lock")
    }

    fn with_gen<R>(&self, gen_id: u64, f: impl FnOnce(&mut ColonyInner) -> R) -> Option<R> {
        let mut g = self.lock();
        (g.connection_gen == gen_id).then(|| f(&mut g))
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
        let g = self.lock();
        let mut s = g.snap.clone();
        s.plan_ready = s.plan.is_pool_plan_ready();
        s.pool_code_verdict = g.pool_verdict.label().to_owned();
        s.pool_contract_verified = g.pool_verdict.is_verified();
        (
            s.external_colony_running,
            s.host_on_battery,
            s.host_high_thermal,
        ) = (ext, batt, therm);
        s
    }

    pub fn save_plan(&self, plan: ColonyPlan) -> Result<ColonyPlan, String> {
        let problems = [
            plan.pool_problem(),
            plan.service_problem(),
            plan.pin_problem(),
            plan.rpc_problem(),
            plan.channels_problem(),
        ];
        if let Some(err) = problems.into_iter().flatten().next() {
            return Err(err);
        }
        save_colony_plan_atomic(&self.data_dir, &plan)?;
        let mut g = self.lock();
        g.snap.plan = plan.clone();
        g.snap.free_limit_needed = false;
        Ok(plan)
    }

    pub fn import_join_text(&self, raw: &str) -> Result<ColonyPlan, String> {
        let imp = ce::parse_join_command(raw)?;
        let mut plan = self.lock().snap.plan.clone();
        set_if! {
            plan.pool => imp.pool;
            plan.service => imp.service;
            plan.pin => imp.pin;
            plan.custom_rpc => imp.rpc_url;
            plan.channels_override => imp.channels_override;
            plan.chain => imp.chain;
            plan.free_per_hour => imp.free_per_hour;
        }
        save_colony_plan_atomic(&self.data_dir, &plan)?;
        let mut g = self.lock();
        g.snap.plan = plan.clone();
        let svc = if plan.service.is_empty() {
            "pool"
        } else {
            &plan.service
        };
        g.snap.last_message = Some(format!("Imported Colony join plan for {svc}."));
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
            return Err(concat!(
                "Built-in Colony serving is currently active on macOS; Windows and Linux ",
                "serving remain gated pending OS sandbox confinement and drain-stop."
            )
            .into());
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
            let g = self.lock();
            if BUSY_PHASES.contains(&g.snap.phase.as_str()) {
                return Err(format!("Colony worker is already {}.", g.snap.phase));
            }
            g.snap.plan.clone()
        };
        plan.validate()?;
        let models = rt
            .block_on(ct::probe_loopback_models(&plan.local_base_url))
            .map_err(|e| format!("Local model server check failed: {e}"))?;
        if !models.is_empty() && !models.iter().any(|m| m == plan.model_id.trim()) {
            return Err(format!(
                "Selected model '{}' is not served by {} (found: {}).",
                plan.model_id,
                plan.local_base_url,
                models.join(", ")
            ));
        }
        let keys =
            Arc::new(ColonyWorkerKeys::load_or_create(&self.data_dir).map_err(|e| e.to_string())?);
        let lease_bytes = estimated_bytes
            .filter(|&b| b > 0)
            .unwrap_or(DEFAULT_COLONY_LEASE_BYTES);
        let lease_id = acquire_lease(lease_bytes)?;
        let (gen_id, stop_notify) = {
            let mut g = self.lock();
            g.connection_gen = g.connection_gen.saturating_add(1);
            g.user_paused = false;
            g.pool_verdict = ColonyPoolCodeVerdict::Checking;
            g.snap.phase = "connecting".into();
            g.snap.worker_address = Some(keys.address.clone());
            g.snap.pool_seller = None;
            g.snap.share_bps = None;
            g.snap.memory_lease_id = Some(lease_id);
            g.snap.memory_lease_bytes = Some(lease_bytes);
            g.snap.free_limit_needed = false;
            g.snap.last_message = Some("Connecting to Antseed Colony pool (E2EE v3)…".into());
            g.stop_notify = Arc::new(Notify::new());
            (g.connection_gen, Arc::clone(&g.stop_notify))
        };
        let (ctrl, release_cb) = (self.clone(), Arc::new(on_worker_exit_release));
        let handle = rt.spawn(async move {
            run_colony_worker_loop(ctrl.clone(), plan, keys, gen_id, stop_notify).await;
            let (reqs, lid) = ctrl
                .with_gen(gen_id, |g| {
                    g.worker_task = None;
                    (g.reset_connection(ce::unix_now_secs()), g.clear_lease(None))
                })
                .unwrap_or((Vec::new(), None));
            abort_and_drain(reqs, None).await;
            if let Some(lid) = lid {
                release_cb(lid);
                ctrl.persist_ledger_snapshot(0, 0);
            }
        });
        let mut g = self.lock();
        if g.connection_gen == gen_id {
            g.worker_task = Some(handle);
        } else {
            handle.abort();
        }
        drop(g);
        Ok(self.snapshot(false))
    }

    pub fn pause(&self) -> Result<ColonyRuntimeSnapshot, String> {
        self.set_paused(true)
    }

    pub fn resume(&self) -> Result<ColonyRuntimeSnapshot, String> {
        self.set_paused(false)
    }

    fn set_paused(&self, paused: bool) -> Result<ColonyRuntimeSnapshot, String> {
        let mut g = self.lock();
        let (want, next, err) = if paused {
            (
                "sharing",
                "paused",
                "Colony worker is not currently sharing.",
            )
        } else {
            (
                "paused",
                "sharing",
                "Colony worker is not currently paused.",
            )
        };
        if g.snap.phase != want {
            return Err(err.into());
        }
        g.user_paused = paused;
        g.snap.phase = next.into();
        g.snap.last_message = Some(if paused {
            "Paused sharing (service withdrawn from pool).".into()
        } else {
            format!("Resumed sharing {}.", g.snap.plan.service)
        });
        if let Some(sender) = &g.ws_sender {
            send_services(sender, &g.snap.plan, paused);
        }
        drop(g);
        self.persist_ledger_snapshot(0, 0);
        Ok(self.snapshot(false))
    }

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
        let (lease_id, worker_task, reqs, ws_sender, stop_notify) = {
            let mut g = self.lock();
            if expected_lease_id.is_some_and(|e| g.snap.memory_lease_id != Some(e)) {
                return true;
            }
            let active = g.worker_task.is_some()
                || g.ws_sender.is_some()
                || !g.active_requests.is_empty()
                || g.snap.memory_lease_id.is_some();
            if !active {
                g.snap.phase = "idle".into();
                return true;
            }
            g.connection_gen = g.connection_gen.saturating_add(1);
            g.snap.phase = "stopping".into();
            g.user_paused = false;
            g.snap.last_message = Some(reason.to_owned());
            let (sender, task) = (g.ws_sender.take(), g.worker_task.take());
            let reqs: Vec<JoinHandle<()>> = g.active_requests.drain().map(|(_, h)| h).collect();
            (
                g.snap.memory_lease_id,
                task,
                reqs,
                sender,
                Arc::clone(&g.stop_notify),
            )
        };
        if let Some(s) = ws_sender {
            let _ = send_val(&s, json!({ "t": "services", "services": [] }));
            s.close();
        }
        stop_notify.notify_waiters();
        let drained = rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(4), abort_and_drain(reqs, worker_task))
                .await
                .is_ok()
        });
        let mut g = self.lock();
        let _ = g.reset_connection(ce::unix_now_secs());
        if !drained {
            g.snap.phase = "stop_unconfirmed".into();
            g.snap.last_message = Some(
                "Colony shutdown did not confirm within 4s; memory lease retained until stopped."
                    .into(),
            );
            return false;
        }
        g.snap.phase = "stopped".into();
        if let Some(lid) = lease_id {
            let _ = g.clear_lease(Some(lid));
            drop(g);
            release_lease(lid);
        } else {
            drop(g);
        }
        self.persist_ledger_snapshot(0, 0);
        true
    }

    pub fn sign_payout_link_code(
        &self,
        rt: &tokio::runtime::Handle,
        payout_wallet: &str,
    ) -> Result<String, String> {
        let wallet = payout_wallet.trim();
        if !ce::is_valid_evm_address(wallet) {
            return Err("Enter a valid non-zero 0x Base payout wallet address.".into());
        }
        let (pool_seller, verified, plan) = {
            let g = self.lock();
            (
                g.snap.pool_seller.clone(),
                g.pool_verdict.is_verified(),
                g.snap.plan.clone(),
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
            Ok::<_, String>((
                ct::rpc_chain_id(&rpcs).await?,
                ct::rpc_payout_nonce(&rpcs, &keys.address, &pool).await?,
            ))
        })?;
        let signed = cc::sign_payout_authorization(&cc::PayoutAuthSignRequest {
            private_key_hex: keys.eth_private_key_hex().to_owned(),
            chain_id,
            pool,
            worker: keys.address.clone(),
            payout: wallet.to_owned(),
            nonce,
            deadline: ce::unix_now_secs().saturating_add(3600),
        })
        .map_err(|e| e.to_string())?;
        {
            let mut g = self.lock();
            g.snap.last_payout_code = Some(signed.code.clone());
            g.snap.linked_payout_wallet = Some(wallet.to_owned());
        }
        self.persist_ledger_snapshot(0, 0);
        Ok(signed.code)
    }

    fn persist_ledger_snapshot(&self, reqs_delta: u32, mins_delta: u32) {
        let (sess, settlement) = {
            let g = self.lock();
            let s = &g.snap;
            let now = Utc::now().to_rfc3339();
            let pool_label = if g.pool_verdict.is_verified() {
                "Base Colony Pool (Verified)".into()
            } else if s.plan.pool.trim().is_empty() {
                "Colony Pool".into()
            } else {
                ColonyPlan::normalized_pool_url(&s.plan.pool)
            };
            let sess = (!s.plan.service.trim().is_empty()).then(|| AntseedColonySessionRecord {
                service: s.plan.service.clone(),
                pool_label,
                model_id: s.plan.model_id.clone(),
                engine: "loopback-local".into(),
                phase: s.phase.clone(),
                e2ee_active: true,
                metered_requests: s.metered_requests,
                free_requests: s.free_requests,
                health_checks: s.health_checks,
                worker_share_bps: s.share_bps,
                memory_lease_bytes: s.memory_lease_bytes,
                updated_at: Some(now.clone()),
            });
            let st = AntseedDurableSettlement {
                settled_claimable_micro_usd: 0,
                pending_channel_micro_usd: g.ledger.pending_owed_micro_usd(),
                pool_est_today_micro_usd: s.pool_est_today_micro_usd,
                pool_est_7d_micro_usd: s.pool_est_7d_micro_usd,
                pool_est_total_micro_usd: s.pool_est_total_micro_usd,
                chain_id: g
                    .trusted_chain_id
                    .unwrap_or_else(|| s.plan.chain.default_chain_id()),
                pool_contract_verified: g.pool_verdict.is_verified(),
                linked_payout_wallet: s.linked_payout_wallet.clone(),
                worker_address: s.worker_address.clone(),
                last_report_at: Some(now),
            };
            (sess, st)
        };
        let _ = record_antseed_colony_serving_event(
            &self.data_dir,
            sess,
            reqs_delta,
            mins_delta,
            Some(settlement),
            Utc::now(),
        );
    }
}

async fn abort_and_drain(reqs: Vec<JoinHandle<()>>, worker: Option<JoinHandle<()>>) {
    for h in &reqs {
        h.abort();
    }
    if let Some(ref w) = worker {
        w.abort();
    }
    for h in reqs {
        let _ = h.await;
    }
    if let Some(w) = worker {
        let _ = w.await;
    }
}

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn jstr_vec(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn send_val(s: &ColonyWsSender, val: Value) -> Result<(), String> {
    s.send_text(val.to_string())
}

fn attach_pin(payload: &mut Value, plan: &ColonyPlan, paused: bool) {
    if !paused && !plan.pin.trim().is_empty() {
        payload["models"] = json!({ plan.service.clone(): plan.pin.trim() });
    }
}

fn send_services(s: &ColonyWsSender, plan: &ColonyPlan, paused: bool) {
    let svcs: Vec<&str> = (!paused)
        .then_some(plan.service.as_str())
        .into_iter()
        .collect();
    let mut payload = json!({ "t": "services", "services": svcs });
    attach_pin(&mut payload, plan, paused);
    let _ = send_val(s, payload);
}

fn send_stats_req(s: &ColonyWsSender) {
    let _ = send_val(
        s,
        json!({ "t": "stats-request", "id": Uuid::new_v4().to_string() }),
    );
}

struct RespOut<'a>(&'a ColonyWsSender, &'a str);

impl RespOut<'_> {
    fn error(&self, msg: &str) {
        let _ = send_val(
            self.0,
            json!({ "t": "response-error", "id": self.1, "message": msg }),
        );
    }
    fn start(&self, status: u16, ct: &str) -> Result<(), String> {
        send_val(
            self.0,
            json!({ "t": "response-start", "id": self.1, "status": status, "headers": { "content-type": ct } }),
        )
    }
    fn chunk(&self, bytes: &[u8]) -> Result<(), String> {
        send_val(
            self.0,
            json!({ "t": "response-chunk", "id": self.1, "data": ct::encode_base64_std(bytes) }),
        )
    }
    fn end(&self) -> Result<(), String> {
        send_val(self.0, json!({ "t": "response-end", "id": self.1 }))
    }
    fn buffered(&self, ctrl: Option<&ColonyWorkerController>, status: u16, sealed: &[u8]) -> bool {
        if self.start(status, "application/json").is_err() {
            return false;
        }
        for ch in ce::chunk_response_frames(sealed, self.1) {
            if let Some(c) = ctrl {
                c.lock().sent_output.insert(self.1.to_owned());
            }
            if self.0.send_text(ch.to_string()).is_err() {
                return false;
            }
        }
        self.end().is_ok()
    }
}

async fn run_colony_worker_loop(
    ctrl: ColonyWorkerController,
    plan: ColonyPlan,
    keys: Arc<ColonyWorkerKeys>,
    gen_id: u64,
    stop: Arc<Notify>,
) {
    let (mut backoff, mut attempt) = (1u64, 0u32);
    loop {
        if ctrl.lock().connection_gen != gen_id {
            return;
        }
        match connect_colony_ws(&plan.pool, Duration::from_secs(15)).await {
            Ok(mut ws) => {
                (backoff, attempt) = (1, 0);
                let sender = ws.sender.clone();
                if ctrl
                    .with_gen(gen_id, |g| {
                        g.ws_sender = Some(sender.clone());
                        g.snap.phase = "waiting".into();
                        g.snap.last_message =
                            Some("Connected to Colony pool; waiting for challenge…".into());
                    })
                    .is_none()
                {
                    ws.abort();
                    return;
                }
                let mut last_heard = Instant::now();
                let mut ping_iv = tokio::time::interval(Duration::from_secs(15));
                let mut stats_iv = tokio::time::interval(Duration::from_secs(30));
                ping_iv.tick().await;
                stats_iv.tick().await;
                loop {
                    tokio::select! {
                        _ = stop.notified() => { ws.abort(); return; }
                        _ = ping_iv.tick() => {
                            if last_heard.elapsed() >= Duration::from_secs(45) { break; }
                            let _ = sender.send_ping();
                        }
                        _ = stats_iv.tick() => send_stats_req(&sender),
                        ev = ws.events.recv() => match ev {
                            Some(ColonyWsEvent::Pong) => last_heard = Instant::now(),
                            Some(ColonyWsEvent::Text(text)) => {
                                last_heard = Instant::now();
                                if !handle_colony_frame(&ctrl, &plan, &keys, &sender, gen_id, &text).await {
                                    ws.abort();
                                    return;
                                }
                            }
                            Some(ColonyWsEvent::Closed(why)) => {
                                ctrl.with_gen(gen_id, |g| {
                                    g.snap.last_message = Some(format!("Pool disconnected ({why}). Retrying…"));
                                });
                                break;
                            }
                            None => break,
                        }
                    }
                }
                ws.abort();
            }
            Err(err) => {
                if ctrl
                    .with_gen(gen_id, |g| {
                        g.snap.last_message = Some(format!("Colony connect failed: {err}"))
                    })
                    .is_none()
                {
                    return;
                }
            }
        }
        let Some(in_flight) = ctrl.with_gen(gen_id, |g| {
            attempt = attempt.saturating_add(1);
            g.snap.phase = "retrying".into();
            g.snap.last_message = Some(format!("Reconnecting to Colony pool (attempt {attempt})…"));
            g.reset_connection(ce::unix_now_secs())
        }) else {
            return;
        };
        in_flight.iter().for_each(JoinHandle::abort);
        tokio::select! {
            _ = stop.notified() => return,
            _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
        }
        backoff = (backoff * 2).min(60);
    }
}

fn build_hello_frame(
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    pool: &str,
    nonce: &str,
    seller: &str,
    paused: bool,
) -> Option<Value> {
    let exp = ce::unix_now_secs().saturating_add(24 * 3600);
    let pk = keys.eth_private_key_hex();
    let auth_sig = cc::personal_sign_utf8(pk, &ce::worker_auth_message(pool, nonce)).ok()?;
    let cert_msg = ce::key_certificate_message(
        seller,
        &keys.encryption_key_hex(),
        exp,
        &keys.attestation_key_hex(),
    );
    let cert_sig = cc::personal_sign_utf8(pk, &cert_msg).ok()?;
    let att = ce::build_signed_attestation(keys, nonce, ce::unix_now_secs()).ok()?;
    let svcs: Vec<&str> = (!paused)
        .then_some(plan.service.as_str())
        .into_iter()
        .collect();
    let mut hello = json!({
        "t": "hello", "address": keys.address, "signature": auth_sig, "services": svcs,
        "maxConcurrency": ColonyRequestGate::MAX_CONCURRENCY, "serveFree": plan.free_per_hour > 0,
        "encryption": {
            "key": keys.encryption_key_hex(), "expires": exp,
            "certificate": cert_sig, "attestationKey": keys.attestation_key_hex(),
        },
        "attestation": att, "agent": "regents-cloak/0.12",
    });
    attach_pin(&mut hello, plan, paused);
    Some(hello)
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
    let Some(t) = jstr(&frame, "t") else {
        return true;
    };
    match t {
        "challenge" => {
            let (Some(pool), Some(nonce), Some(seller)) = (
                jstr(&frame, "pool"),
                jstr(&frame, "nonce"),
                jstr(&frame, "seller"),
            ) else {
                return true;
            };
            let Some(paused) = ctrl.with_gen(gen_id, |g| {
                g.snap.pool_seller = Some(seller.to_owned());
                g.pool_verdict = ColonyPoolCodeVerdict::Checking;
                g.user_paused
            }) else {
                return false;
            };
            let (cv, rpcs, s_own, w_addr) = (
                ctrl.clone(),
                plan.resolved_rpcs(),
                seller.to_owned(),
                keys.address.clone(),
            );
            tokio::spawn(async move {
                let verdict = ct::rpc_pool_code_verdict(&rpcs, &s_own).await;
                let payout = if verdict.is_verified() {
                    ct::rpc_payout_of(&rpcs, &w_addr, &s_own)
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                cv.with_gen(gen_id, |g| {
                    g.pool_verdict = verdict;
                    if payout.is_some() {
                        g.snap.linked_payout_wallet = payout;
                    }
                });
            });
            let Some(hello) = build_hello_frame(plan, keys, pool, nonce, seller, paused) else {
                return false;
            };
            let _ = send_val(sender, hello);
        }
        "welcome" => {
            let (acc, rej) = (jstr_vec(&frame, "accepted"), jstr_vec(&frame, "rejected"));
            let bps = frame
                .get("workerShareBps")
                .and_then(Value::as_u64)
                .map(|v| v.min(10_000) as u32);
            let prices: HashMap<_, _> = frame
                .get("prices")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| ColonyServicePrice::parse(v).map(|p| (k.clone(), p)))
                .collect();
            let free_pool = prices
                .get(&plan.service)
                .is_some_and(|p| !p.is_chargeable());
            let refused = rej.iter().any(|r| r == &plan.service)
                || (!acc.is_empty() && !acc.iter().any(|a| a == &plan.service))
                || (frame.get("accepted").is_some() && acc.is_empty());
            let ok = ctrl.with_gen(gen_id, |g| {
                g.prices = prices;
                if !g.user_paused && refused {
                    g.snap.phase = "failed".into();
                    g.snap.last_message = Some(format!(
                        "Pool declined {}. Confirm service name, model pin, and free request limit.",
                        plan.service
                    ));
                    return false;
                }
                g.snap.share_bps = bps;
                g.snap.phase = if g.user_paused { "paused" } else { "sharing" }.into();
                g.snap.free_limit_needed = free_pool && plan.free_per_hour == 0;
                g.snap.last_message = Some(if g.snap.free_limit_needed {
                    "Free pool detected while Free requests/hr is 0. Raise Free requests/hr above 0 and restart.".into()
                } else {
                    "Serving Colony over P-256 E2EE v3.".into()
                });
                true
            });
            if ok != Some(true) {
                return false;
            }
            ctrl.persist_ledger_snapshot(0, 0);
            send_stats_req(sender);
        }
        "request" => {
            let Some(id) = jstr(&frame, "id").map(str::to_owned) else {
                return true;
            };
            let Some(reserve_err) = ctrl.with_gen(gen_id, |g| {
                if g.snap.phase != "sharing" || g.user_paused {
                    Some("Worker is paused or not sharing".to_owned())
                } else if g.ledger.awaiting_delivery(&id) {
                    Some("Duplicate request id".to_owned())
                } else {
                    g.gate.reserve(&id).err()
                }
            }) else {
                return false;
            };
            if let Some(msg) = reserve_err {
                RespOut(sender, &id).error(&msg);
                return true;
            }
            let (c, p, k, s, rid) = (
                ctrl.clone(),
                plan.clone(),
                Arc::clone(keys),
                sender.clone(),
                id.clone(),
            );
            let h = tokio::spawn(async move {
                if let Err(Some(msg)) =
                    run_encrypted_request(&c, &p, &k, &s, gen_id, &rid, frame).await
                {
                    RespOut(&s, &rid).error(&msg);
                }
                c.with_gen(gen_id, |g| {
                    g.gate.release(&rid);
                    g.active_requests.remove(&rid);
                });
            });
            ctrl.lock().active_requests.insert(id, h);
        }
        "attest" => {
            if let Some(n) = jstr(&frame, "nonce")
                && let Ok(att) = ce::build_signed_attestation(keys, n, ce::unix_now_secs())
            {
                let _ = send_val(sender, json!({ "t": "attestation", "attestation": att }));
            }
        }
        "cancel" => {
            if let Some(id) = jstr(&frame, "id") {
                let mut g = ctrl.lock();
                if let Some(h) = g.active_requests.remove(id) {
                    h.abort();
                }
                g.ledger.cancelled(id, ce::unix_now_secs());
            }
        }
        "delivered" => {
            if let Some(id) = jstr(&frame, "id") {
                let mut g = ctrl.lock();
                let running = g.active_requests.contains_key(id);
                g.ledger.delivered(id, running);
            }
        }
        "stats" => {
            if let Some(raw) = frame.get("stats").and_then(Value::as_object) {
                let u = |k| {
                    raw.get(k).and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                };
                if let (Some(d), Some(w), Some(tot)) =
                    (u("earnedToday"), u("earnedLast7Days"), u("earnedTotal"))
                {
                    {
                        let mut g = ctrl.lock();
                        (
                            g.snap.pool_est_today_micro_usd,
                            g.snap.pool_est_7d_micro_usd,
                            g.snap.pool_est_total_micro_usd,
                        ) = (d, w, tot);
                    }
                    ctrl.persist_ledger_snapshot(0, 0);
                }
            }
        }
        "error" => {
            let msg = jstr(&frame, "message").unwrap_or("Pool reported an error.");
            let mut g = ctrl.lock();
            g.snap.phase = "failed".into();
            g.snap.last_message = Some(format!("Pool error: {msg}"));
            return false;
        }
        _ => {}
    }
    true
}

type ReqResult<T> = Result<T, Option<String>>;
fn reply_err(msg: impl Into<String>) -> Option<String> {
    Some(msg.into())
}

struct ChannelGuard<'a>(
    &'a ColonyWorkerController,
    Option<(String, ColonyServicePrice)>,
);
impl Drop for ChannelGuard<'_> {
    fn drop(&mut self) {
        if let Some((ch, _)) = self.1.take() {
            self.0.lock().ledger.released(&ch);
        }
    }
}

async fn verify_paid_channel(
    ctrl: &ColonyWorkerController,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    gen_id: u64,
    sealed: &SealedColonyRequest,
    now_unix: u64,
) -> ReqResult<(String, ColonyServicePrice)> {
    let (Some(ch), Some(buyer), Some(binding), Some(exp)) = (
        sealed.channel.clone(),
        sealed.buyer.clone(),
        sealed.binding_hex.clone(),
        sealed.expires,
    ) else {
        return Err(reply_err(
            "Missing channel or buyer signature for paid request",
        ));
    };
    let (price, pool_seller, verdict, cached_cid, cached_ch) = {
        let g = ctrl.lock();
        (
            g.prices.get(&sealed.model).copied(),
            g.snap.pool_seller.clone(),
            g.pool_verdict.clone(),
            g.trusted_chain_id,
            g.trusted_channels.clone(),
        )
    };
    let (Some(price), Some(pool_seller)) = (price.filter(|p| p.is_chargeable()), pool_seller)
    else {
        return Err(reply_err("Missing price or pool seller for paid request"));
    };
    let rpcs = plan.resolved_rpcs();
    let (cid, ch_addr) = match (cached_cid, cached_ch) {
        (Some(c), Some(a)) => (c, a),
        _ => {
            let c = ct::rpc_chain_id(&rpcs)
                .await
                .map_err(|_| reply_err("On-chain RPC chainId check failed"))?;
            let explicit =
                !plan.custom_rpc.trim().is_empty() && !plan.channels_override.trim().is_empty();
            if !explicit && c != plan.chain.default_chain_id() {
                return Err(reply_err(
                    "RPC chain ID does not match selected Colony network",
                ));
            }
            let a = ce::trusted_channels_for_chain(c, Some(&plan.channels_override))
                .ok_or_else(|| reply_err("No trusted AntseedChannels contract for chain"))?;
            let mut g = ctrl.lock();
            (g.trusted_chain_id, g.trusted_channels) = (Some(c), Some(a.clone()));
            (c, a)
        }
    };
    let st = ct::rpc_channel_state(&rpcs, &ch, &buyer, &pool_seller, &ch_addr)
        .await
        .map_err(|e| reply_err(format!("On-chain channel check failed: {e}")))?;
    if st.closed {
        ctrl.lock().ledger.mark_closed(&ch);
    }
    if st.belongs != Some(true) {
        return Err(reply_err("Channel does not belong to this buyer and pool"));
    }
    let (mut attributed, mut cumulative) = (0u64, 0u64);
    if let Some(ref pay) = sealed.payment
        && let Ok(ver) = cc::verify_spending_auth(&cc::SpendingAuthVerifyRequest {
            channel_hex: ch.clone(),
            cumulative_amount: pay.cumulative_amount.clone(),
            metadata_hex: pay.metadata_hex.clone(),
            signature_hex: pay.signature_hex.clone(),
            buyer: buyer.clone(),
            worker: keys.address.clone(),
            deposit: st.deposit,
            chain_id: cid,
            channels_address: ch_addr.clone(),
        })
    {
        (attributed, cumulative) = (ver.attributed, ver.cumulative);
    }
    let mut credited = 0u64;
    match verdict {
        ColonyPoolCodeVerdict::Verified => {
            if let Ok(Some(cr)) = ct::rpc_pool_credit(&rpcs, &ch, &keys.address, &pool_seller).await
            {
                if !cr
                    .channels
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case(&ch_addr))
                {
                    return Err(reply_err("Pool settles on a different Channels contract"));
                }
                ctrl.lock()
                    .ledger
                    .reconcile(&ch, cr.settled, cr.credited, cr.held);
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
            return Err(reply_err(
                "Could not verify pool contract yet; retry shortly",
            ));
        }
    }
    let mut g = ctrl.lock();
    if g.connection_gen != gen_id || g.snap.phase != "sharing" {
        return Err(None);
    }
    g.ledger
        .admit(&ch, attributed, cumulative, credited, now_unix)
        .map_err(reply_err)?;
    if let Err(dup) = g.gate.claim_once(&binding, exp, now_unix) {
        g.ledger.released(&ch);
        return Err(reply_err(dup));
    }
    Ok((ch, price))
}

async fn run_encrypted_request(
    ctrl: &ColonyWorkerController,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    sender: &ColonyWsSender,
    gen_id: u64,
    id: &str,
    frame: Value,
) -> ReqResult<()> {
    let route_ok = jstr(&frame, "method") == Some(ce::COLONY_ROUTE_METHOD)
        && jstr(&frame, "path") == Some(ce::COLONY_ROUTE_PATH);
    let body_b64 = jstr(&frame, "body").ok_or_else(|| reply_err("Unsupported route"))?;
    let body = ct::decode_base64_std(body_b64)
        .map_err(|_| reply_err("Malformed request body encoding"))?;
    if !route_ok {
        return Err(reply_err("Unsupported route"));
    }
    if !ce::is_sealed_request_body(&body) {
        return Err(reply_err(
            "Unencrypted request refused: this worker only serves end-to-end encrypted requests",
        ));
    }
    let sealed =
        ce::inspect_sealed_request(&body, &keys.address).map_err(|e| reply_err(e.to_string()))?;
    if sealed.model != plan.service {
        return Err(reply_err(format!("Not serving {}", sealed.model)));
    }
    let now_unix = ce::unix_now_secs();
    let (mut check_max_tokens, mut ch_guard) = (None, ChannelGuard(ctrl, None));
    let non_ch = {
        let mut g = ctrl.lock();
        let price = g.prices.get(&sealed.model).copied();
        g.gate.admit_non_channel(&NonChannelCheck {
            buyer: sealed.buyer.as_deref(),
            channel: sealed.channel.as_deref(),
            pool_check: frame.get("check").and_then(Value::as_bool) == Some(true),
            body_bytes: sealed.body_bytes,
            price: price.as_ref(),
            free_per_hour: plan.free_per_hour,
            now_unix,
        })
    };
    let kind = match non_ch {
        Some(NonChannelAdmission::Check { max_tokens }) => {
            check_max_tokens = Some(max_tokens);
            "check"
        }
        Some(NonChannelAdmission::Free) => {
            let (Some(b), Some(exp)) = (sealed.binding_hex.as_deref(), sealed.expires) else {
                return Err(reply_err("Free requests must be signed by the buyer"));
            };
            let mut g = ctrl.lock();
            g.gate.claim_once(b, exp, now_unix).map_err(reply_err)?;
            g.gate.record_free_accepted(now_unix);
            "free"
        }
        Some(NonChannelAdmission::Refused(r)) => return Err(reply_err(r)),
        None => {
            ch_guard.1 =
                Some(verify_paid_channel(ctrl, plan, keys, gen_id, &sealed, now_unix).await?);
            "paid"
        }
    };

    let mut opened =
        ce::decrypt_sealed_request(sealed, keys).map_err(|e| reply_err(e.to_string()))?;
    let mut inner: Value = serde_json::from_slice(&opened.body)
        .map_err(|_| reply_err("Decrypted request is not valid JSON"))?;
    let stream = inner
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    inner["model"] = json!(plan.model_id);
    if stream {
        let mut merged = inner
            .get("stream_options")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        merged.insert("include_usage".into(), json!(true));
        inner["stream_options"] = Value::Object(merged);
    }
    if let Some(max_tok) = check_max_tokens {
        let cur = inner
            .get("max_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(max_tok))
            .clamp(1, u64::from(max_tok));
        inner["max_tokens"] = json!(cur);
        inner["reasoning_effort"] = json!("none");
        inner["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }
    let fwd = serde_json::to_vec(&inner)
        .map_err(|_| reply_err("Could not encode local model request"))?;
    let owed = ch_guard.1.take();
    {
        let mut g = ctrl.lock();
        let ctr = match kind {
            "check" => &mut g.snap.health_checks,
            "free" => &mut g.snap.free_requests,
            _ => &mut g.snap.metered_requests,
        };
        *ctr = ctr.saturating_add(1);
    }
    let out = RespOut(sender, id);
    let _ = send_val(sender, json!({ "t": "accepted", "id": id }));
    let mut answered: Option<ColonyUsageCounts> = None;
    let inf_res = ct::complete_local_inference(&plan.local_base_url, fwd, stream, |ev, usage| {
        if ctrl.lock().started_streams.insert(id.to_owned()) {
            out.start(200, "text/event-stream")?;
        }
        let sc = opened
            .sealer
            .seal_event(&ev, 200, usage.as_ref())
            .map_err(|e| e.to_string())?;
        ctrl.lock().sent_output.insert(id.to_owned());
        out.chunk(&sc)
    })
    .await;

    match inf_res {
        Ok(LocalInferenceResult::Streamed { status, counts }) => {
            if ctrl.lock().started_streams.insert(id.to_owned()) {
                let _ = out.start(status, "text/event-stream");
            }
            if let Ok(tail) = opened.sealer.finish(status) {
                ctrl.lock().sent_output.insert(id.to_owned());
                if out.chunk(&tail).is_ok() && out.end().is_ok() {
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
            if let Ok(sb) = opened.sealer.seal_body(&body, status, usage.as_ref()) {
                if sb.len() > ce::COLONY_MAX_BUFFERED_ANSWER_BYTES {
                    let msg = br#"{"error":{"message":"Response exceeds pool buffered limit","type":"invalid_request_error"}}"#;
                    if let Ok(se) = opened.sealer.seal_body(msg, 413, None) {
                        let _ = out.buffered(None, 413, &se);
                    }
                } else if out.buffered(Some(ctrl), status, &sb) {
                    answered = Some(counts);
                }
            }
        }
        Err(err) if !ctrl.lock().started_streams.contains(id) => {
            out.error(&format!("Local model server error: {err}"));
        }
        Err(_) => {}
    }
    ctrl.with_gen(gen_id, |g| {
        let (had_out, had_start) = (g.sent_output.remove(id), g.started_streams.remove(id));
        if let Some((ch, price)) = owed {
            if let Some(cnt) = answered {
                g.ledger.sent(
                    id,
                    &ch,
                    price.cost_units(cnt.prompt, cnt.cached, cnt.completion),
                );
            } else if had_out || had_start {
                g.ledger.interrupted(&ch, ce::unix_now_secs());
            } else {
                g.ledger.released(&ch);
            }
        }
        g.ledger.finished(id);
    });
    if answered.is_some() {
        ctrl.persist_ledger_snapshot(1, 0);
    }
    Ok(())
}

fn load_colony_plan_readonly(data_dir: &Path) -> Option<ColonyPlan> {
    let p = data_dir.join("antseed/colony-plan.json");
    let b = read_bounded_regular_file_if_present(&p, MAX_PLAN_FILE_BYTES, "colony-plan").ok()??;
    serde_json::from_slice(&b).ok()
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

fn macos_probe_stdout(program: &str, args: &[&str]) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (program, args);
        None
    }
}

fn detect_external_colony_running() -> bool {
    macos_probe_stdout("pgrep", &["-x", "AntseedColony"]).is_some()
}

fn detect_host_on_battery() -> bool {
    macos_probe_stdout("pmset", &["-g", "batt"]).is_some_and(|s| s.contains("Battery Power"))
}

fn detect_host_high_thermal() -> bool {
    macos_probe_stdout("pmset", &["-g", "therm"]).is_some_and(|txt| {
        txt.lines().any(|l| {
            l.contains("CPU_Speed_Limit")
                && l.split('=')
                    .nth(1)
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|p| p < 60)
        })
    })
}
