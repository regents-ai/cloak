//! Service-side Antseed Colony Worker coordinator (`antseed-worker-e2e/v3`).
//!
//! Service owns WebSocket connections (`cloak-door`), tokio task supervision/cancellation,
//! sealed key loading, and `MemoryGovernor` work leases (released ONLY AFTER acknowledged
//! drain-stop). Protocol state, frame handling, paid-channel verification, E2EE inference,
//! plan I/O, and payout signing live in `cloak-pack-p2p-serving::colony` when enabled.

#[cfg(feature = "pack-p2p-serving")]
mod enabled {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use cloak_core::colony_e2e::{self as ce, ColonyPlan, ColonyWorkerKeys};
    use cloak_core::credentials::NewWalletBackup;
    use cloak_door::colony_ws::{ColonyWsEvent, ColonyWsSender, connect_colony_ws};
    pub use cloak_pack_p2p_serving::colony::ColonyRuntimeSnapshot;
    use cloak_pack_p2p_serving::colony::{
        ColonyFrameAction, ColonyFrameSink, ColonyProtocolState, ColonyStateAccess,
        DEFAULT_COLONY_LEASE_BYTES, check_host_start_prereqs, check_pool_verdict_and_payout,
        complete_payout_link_async, handle_encrypted_request, import_join_text_into,
        persist_ledger_snapshot, prepare_payout_link, probe_local_model_ready,
        process_colony_frame, save_plan_checked, send_services, send_stats_req,
        send_withdraw_services,
    };
    use tokio::sync::Notify;
    use tokio::task::JoinHandle;

    struct ColonyWsSink<'a>(&'a ColonyWsSender);

    impl ColonyFrameSink for ColonyWsSink<'_> {
        fn send_text(&self, text: String) -> Result<(), String> {
            self.0.send_text(text)
        }
    }

    struct ActiveRequest {
        task: JoinHandle<()>,
        cancel: Option<tokio::sync::oneshot::Sender<()>>,
    }

    struct ColonyInner {
        proto: ColonyProtocolState,
        ws_sender: Option<ColonyWsSender>,
        worker_done: Option<tokio::sync::watch::Receiver<bool>>,
        stop_notify: Arc<Notify>,
        active_requests: HashMap<String, ActiveRequest>,
    }

    impl ColonyInner {
        fn reset_connection(&mut self, now: u64) -> Vec<JoinHandle<()>> {
            self.ws_sender = None;
            self.proto.reset_connection(now);
            self.active_requests
                .drain()
                .map(|(_, request)| request.task)
                .collect()
        }
    }

    #[derive(Clone)]
    pub struct ColonyWorkerController {
        data_dir: PathBuf,
        inner: Arc<Mutex<ColonyInner>>,
    }

    impl ColonyStateAccess for ColonyWorkerController {
        fn data_dir(&self) -> &std::path::Path {
            &self.data_dir
        }

        fn with_proto<R>(&self, f: impl FnOnce(&mut ColonyProtocolState) -> R) -> R {
            let mut g = self.lock();
            f(&mut g.proto)
        }

        fn with_proto_gen<R>(
            &self,
            gen_id: u64,
            f: impl FnOnce(&mut ColonyProtocolState) -> R,
        ) -> Option<R> {
            let mut g = self.lock();
            (g.proto.connection_gen == gen_id).then(|| f(&mut g.proto))
        }
    }

    impl ColonyWorkerController {
        pub fn new(data_dir: PathBuf) -> Self {
            let proto = ColonyProtocolState::new(&data_dir);
            Self {
                data_dir,
                inner: Arc::new(Mutex::new(ColonyInner {
                    proto,
                    ws_sender: None,
                    worker_done: None,
                    stop_notify: Arc::new(Notify::new()),
                    active_requests: HashMap::new(),
                })),
            }
        }

        fn lock(&self) -> MutexGuard<'_, ColonyInner> {
            self.inner.lock().expect("colony lock")
        }

        fn with_gen<R>(&self, gen_id: u64, f: impl FnOnce(&mut ColonyInner) -> R) -> Option<R> {
            let mut g = self.lock();
            (g.proto.connection_gen == gen_id).then(|| f(&mut g))
        }

        pub fn snapshot(&self, probe_host: bool) -> ColonyRuntimeSnapshot {
            let mut snap = self.lock().proto.snapshot(false);
            if probe_host {
                std::thread::scope(|s| {
                    let ext = s.spawn(cloak_core::colony_runtime::detect_external_colony_running);
                    let batt = s.spawn(cloak_core::colony_runtime::detect_host_on_battery);
                    snap.host_high_thermal = cloak_core::colony_runtime::detect_host_high_thermal();
                    snap.external_colony_running = ext.join().unwrap_or(false);
                    snap.host_on_battery = batt.join().unwrap_or(false);
                });
            }
            snap
        }

        pub fn save_plan(&self, plan: ColonyPlan) -> Result<ColonyPlan, String> {
            save_plan_checked(self, plan)
        }

        pub fn import_join_text(&self, raw: &str) -> Result<ColonyPlan, String> {
            import_join_text_into(self, raw)
        }

        pub fn has_worker_identity(&self) -> Result<bool, String> {
            ce::colony_worker_key_exists(&self.data_dir).map_err(|e| e.to_string())
        }

        pub fn provision_worker_identity(&self, backup: NewWalletBackup) -> Result<String, String> {
            let entry = backup
                .create_colony_key(&self.data_dir)
                .map_err(|e| e.to_string())?;
            ce::import_colony_worker_entry_in(&self.data_dir, &entry).map_err(|e| e.to_string())?;
            let addr = entry.address.clone();
            self.lock().proto.snap.worker_address = Some(addr.to_ascii_lowercase());
            Ok(addr)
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
            check_host_start_prereqs(os_name)?;
            let (plan, start_gen) = {
                let mut g = self.lock();
                if g.proto.is_busy()
                    || g.worker_done.is_some()
                    || g.proto.snap.memory_lease_id.is_some()
                {
                    return Err(format!("Colony worker is already {}.", g.proto.snap.phase));
                }
                g.proto.connection_gen = g.proto.connection_gen.saturating_add(1);
                g.proto.snap.phase = "starting".into();
                g.proto.snap.last_message = Some("Checking local model server…".into());
                (g.proto.snap.plan.clone(), g.proto.connection_gen)
            };
            let fail = |e: String| self.fail_pending_start(start_gen, e);
            let ensure_gen = || {
                (self.lock().proto.connection_gen == start_gen)
                    .then_some(())
                    .ok_or_else(|| "Colony start was interrupted before connecting.".to_owned())
            };
            rt.block_on(probe_local_model_ready(&plan)).map_err(fail)?;
            ensure_gen()?;
            let keys = Arc::new(
                ColonyWorkerKeys::load_existing(&self.data_dir)
                    .map_err(|e| fail(e.to_string()))?
                    .ok_or_else(|| {
                        fail(
                            "Create and back up the Colony worker key before starting Colony."
                                .into(),
                        )
                    })?,
            );
            ensure_gen()?;
            let lease_bytes = estimated_bytes
                .filter(|&b| b > 0)
                .unwrap_or(DEFAULT_COLONY_LEASE_BYTES);
            let lease_id = acquire_lease(lease_bytes).map_err(fail)?;
            let mut g = self.lock();
            if g.proto.connection_gen != start_gen
                || g.proto.snap.phase != "starting"
                || g.worker_done.is_some()
                || g.proto.snap.memory_lease_id.is_some()
            {
                drop(g);
                on_worker_exit_release(lease_id);
                return Err("Colony start was interrupted before connecting.".into());
            }
            let gen_id = g
                .proto
                .begin_connect(keys.address.clone(), lease_id, lease_bytes);
            g.stop_notify = Arc::new(Notify::new());
            let (done, rx) = tokio::sync::watch::channel(false);
            g.worker_done = Some(rx);
            let worker = rt.spawn(run_colony_worker_loop(
                self.clone(),
                plan,
                keys,
                gen_id,
                Arc::clone(&g.stop_notify),
            ));
            let ctrl = self.clone();
            // The same owner releases the lease on natural exit, stop and timeout.
            rt.spawn(async move {
                let failed = worker.await.is_err();
                let reqs = ctrl.lock().reset_connection(ce::unix_now_secs());
                abort_and_drain(reqs).await;
                on_worker_exit_release(lease_id);
                {
                    let mut g = ctrl.lock();
                    g.proto.clear_lease(Some(lease_id));
                    g.worker_done = None;
                    if g.proto.connection_gen != gen_id {
                        g.proto.snap.phase = "stopped".into();
                        g.proto.snap.last_message = Some("Colony stopped.".into());
                    } else if failed {
                        g.proto.snap.phase = "error".into();
                        g.proto.snap.last_message = Some("Colony stopped unexpectedly.".into());
                    }
                }
                done.send_replace(true);
                persist_ledger_snapshot(&ctrl, 0, 0);
            });
            let snap = g.proto.snapshot(false);
            drop(g);
            persist_ledger_snapshot(self, 0, 0);
            Ok(snap)
        }

        fn fail_pending_start(&self, start_gen: u64, err: String) -> String {
            let mut g = self.lock();
            if g.proto.connection_gen == start_gen && g.proto.snap.phase == "starting" {
                g.proto.snap.phase = "idle".into();
                g.proto.snap.last_message = Some(err.clone());
            }
            err
        }

        pub fn pause(&self) -> Result<ColonyRuntimeSnapshot, String> {
            self.set_paused(true)
        }

        pub fn resume(&self) -> Result<ColonyRuntimeSnapshot, String> {
            self.set_paused(false)
        }

        fn set_paused(&self, paused: bool) -> Result<ColonyRuntimeSnapshot, String> {
            {
                let mut g = self.lock();
                g.proto.set_paused(paused)?;
                if let Some(sender) = &g.ws_sender {
                    send_services(&ColonyWsSink(sender), &g.proto.snap.plan, paused);
                }
            }
            persist_ledger_snapshot(self, 0, 0);
            Ok(self.snapshot(false))
        }

        pub fn stop_and_confirm(&self, rt: &tokio::runtime::Handle, reason: &str) -> bool {
            let (mut done, sender, notify) = {
                let mut g = self.lock();
                g.proto.connection_gen = g.proto.connection_gen.saturating_add(1);
                g.proto.user_paused = false;
                g.proto.snap.last_message =
                    (g.worker_done.is_some() || g.proto.is_busy()).then(|| reason.to_owned());
                let Some(done) = g.worker_done.clone() else {
                    g.proto.snap.phase = "idle".into();
                    return true;
                };
                g.proto.snap.phase = "stopping".into();
                (done, g.ws_sender.take(), Arc::clone(&g.stop_notify))
            };
            if let Some(sender) = sender {
                send_withdraw_services(&ColonyWsSink(&sender));
                sender.close();
            }
            notify.notify_one();
            let stopped = rt.block_on(async {
                matches!(
                    tokio::time::timeout(Duration::from_secs(4), done.wait_for(|done| *done)).await,
                    Ok(Ok(_))
                )
            });
            if !stopped {
                let mut g = self.lock();
                if g.worker_done
                    .as_ref()
                    .is_some_and(|d| d.same_channel(&done))
                {
                    g.proto.snap.phase = "stop_unconfirmed".into();
                    g.proto.snap.last_message = Some("Waiting for Colony to stop…".into());
                    return false;
                }
            }
            true
        }

        pub fn sign_payout_link_code(
            &self,
            rt: &tokio::runtime::Handle,
            payout_wallet: &str,
        ) -> Result<String, String> {
            let (wallet, pool, plan) = prepare_payout_link(self, payout_wallet)?;
            let keys = ColonyWorkerKeys::load_existing(&self.data_dir)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    "Create and back up the Colony worker key before signing a payout link."
                        .to_owned()
                })?;
            rt.block_on(complete_payout_link_async(
                self, &keys, &wallet, &pool, &plan,
            ))
        }
    }

    async fn abort_and_drain(reqs: Vec<JoinHandle<()>>) {
        for h in &reqs {
            h.abort();
        }
        for h in reqs {
            let _ = h.await;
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
            if ctrl.lock().proto.connection_gen != gen_id {
                return;
            }
            let connection = tokio::select! {
                _ = stop.notified() => return,
                result = connect_colony_ws(&plan.pool, Duration::from_secs(15)) => result,
            };
            match connection {
                Ok(mut ws) => {
                    (backoff, attempt) = (1, 0);
                    let sender = ws.sender.clone();
                    if ctrl
                        .with_gen(gen_id, |g| {
                            g.ws_sender = Some(sender.clone());
                            g.proto.snap.phase = "waiting".into();
                            g.proto.snap.last_message =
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
                            _ = stats_iv.tick() => send_stats_req(&ColonyWsSink(&sender)),
                            ev = ws.events.recv() => match ev {
                                Some(ColonyWsEvent::Pong) => last_heard = Instant::now(),
                                Some(ColonyWsEvent::Text(text)) => {
                                    last_heard = Instant::now();
                                    if !dispatch_frame(&ctrl, &plan, &keys, &sender, gen_id, &text) {
                                        ws.abort();
                                        return;
                                    }
                                }
                                Some(ColonyWsEvent::Closed(why)) => {
                                    ctrl.with_gen(gen_id, |g| {
                                        g.proto.snap.last_message =
                                            Some(format!("Pool disconnected ({why}). Retrying…"));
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
                            g.proto.snap.last_message =
                                Some(format!("Colony connect failed: {err}"));
                        })
                        .is_none()
                    {
                        return;
                    }
                }
            }
            let Some(in_flight) = ctrl.with_gen(gen_id, |g| {
                attempt = attempt.saturating_add(1);
                g.proto.snap.phase = "retrying".into();
                g.proto.snap.last_message =
                    Some(format!("Reconnecting to Colony pool (attempt {attempt})…"));
                g.reset_connection(ce::unix_now_secs())
            }) else {
                return;
            };
            abort_and_drain(in_flight).await;
            tokio::select! {
                _ = stop.notified() => return,
                _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
            }
            backoff = (backoff * 2).min(60);
        }
    }

    fn dispatch_frame(
        ctrl: &ColonyWorkerController,
        plan: &ColonyPlan,
        keys: &Arc<ColonyWorkerKeys>,
        sender: &ColonyWsSender,
        gen_id: u64,
        text: &str,
    ) -> bool {
        match process_colony_frame(ctrl, plan, keys, &ColonyWsSink(sender), gen_id, text) {
            ColonyFrameAction::Continue => {}
            ColonyFrameAction::StopConnection => return false,
            ColonyFrameAction::PersistLedger => persist_ledger_snapshot(ctrl, 0, 0),
            ColonyFrameAction::SpawnPoolVerdictCheck {
                rpcs,
                seller,
                worker_address,
            } => {
                let cv = ctrl.clone();
                tokio::spawn(async move {
                    let (verdict, payout) =
                        check_pool_verdict_and_payout(&rpcs, &seller, &worker_address).await;
                    cv.with_gen(gen_id, |g| {
                        g.proto.pool_verdict = verdict;
                        if payout.is_some() {
                            g.proto.snap.linked_payout_wallet = payout;
                        }
                    });
                });
            }
            ColonyFrameAction::SpawnEncryptedRequest { id, frame } => {
                let (c, p, k, s, rid) = (
                    ctrl.clone(),
                    plan.clone(),
                    Arc::clone(keys),
                    sender.clone(),
                    id.clone(),
                );
                let mut g = ctrl.lock();
                if g.proto.connection_gen != gen_id {
                    return false;
                }
                let (cancel, cancelled) = tokio::sync::oneshot::channel();
                let task = tokio::spawn(async move {
                    let sink = ColonyWsSink(&s);
                    tokio::select! {
                        biased;
                        _ = cancelled => {}
                        _ = handle_encrypted_request(&c, &p, &k, &sink, gen_id, &rid, frame) => {}
                    }
                    c.with_gen(gen_id, |g| {
                        g.proto.gate.release(&rid);
                        if let Some(request) = g.active_requests.remove(&rid) {
                            if request.cancel.is_none() {
                                g.proto.ledger.cancelled(&rid, ce::unix_now_secs());
                            } else {
                                g.proto.ledger.finished(&rid);
                            }
                        }
                    });
                });
                g.active_requests.insert(
                    id,
                    ActiveRequest {
                        task,
                        cancel: Some(cancel),
                    },
                );
            }
            ColonyFrameAction::CancelRequest(id) => {
                ctrl.with_gen(gen_id, |g| {
                    if let Some(request) = g.active_requests.get_mut(&id) {
                        if let Some(cancel) = request.cancel.take() {
                            let _ = cancel.send(());
                        }
                    } else {
                        g.proto.ledger.cancelled(&id, ce::unix_now_secs());
                    }
                });
            }
            ColonyFrameAction::Delivered(id) => {
                ctrl.with_gen(gen_id, |g| {
                    let running = g.active_requests.contains_key(&id);
                    g.proto.ledger.delivered(&id, running);
                });
            }
        }
        true
    }
}

#[cfg(feature = "pack-p2p-serving")]
pub use enabled::{ColonyRuntimeSnapshot, ColonyWorkerController};

#[cfg(not(feature = "pack-p2p-serving"))]
mod disabled {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ColonyRuntimeSnapshot {
        pub phase: String,
    }
}

#[cfg(not(feature = "pack-p2p-serving"))]
pub use disabled::ColonyRuntimeSnapshot;
