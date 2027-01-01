//! Local connections steer their own task. Keep text and working sessions out of the journal.
use super::{
    Access, AgentService, AgentServiceConfig, Error, HostModelTransport, PredictionPacingGate,
    Task, run_isolated,
};
use crate::domains::agent_home::{agent_run, connected_task_state, task_outcome};
use crate::domains::types::{ServiceEvent, ServiceEventKind};
use crate::service::{ServiceInner, broadcast_event};
use chrono::Utc;
use cloak_agent_client::{
    HostResponsesReply, HostResponsesRequest, locate_agent_worker_binary,
    prepare_host_responses_payload,
    transport::{TransportFuture, assignment_calls},
};
use cloak_core::agent_home::{DurableJob, JobJournal, JobState};
use cloak_core::skycloak::PacingState;
use cloak_door::DoorFailure;
use cloak_door::delegate_mcp::assignment::{Action, MAX_TOOL_CALLS, Request, Run};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use uuid::Uuid;

pub(crate) const ASSIGNMENT: &str = "cloak_assign";
pub(crate) const CONSULT: &str = "cloak_consult";

fn unavailable() -> DoorFailure {
    DoorFailure::invalid("Reopen Cloak and check access in Connected Apps.")
}

fn unknown_task() -> DoorFailure {
    DoorFailure::invalid("No matching task for this app.")
}

fn store_error(e: impl std::fmt::Display) -> Error {
    Error::Io(e.to_string())
}

pub(super) struct Record {
    dir: PathBuf,
    job: DurableJob,
    selected_model: Option<String>,
    awaiting_receipt: bool,
}

impl Record {
    pub(super) fn start(
        dir: &Path,
        id: Uuid,
        parent: Option<Uuid>,
        principal: Uuid,
        assignment: Option<(&mut Run, Value)>,
    ) -> Result<Self, Error> {
        let now = Utc::now();
        let job = DurableJob {
            job_id: id,
            parent_job_id: parent,
            principal_id: principal,
            op_id: if parent.is_some() {
                CONSULT
            } else {
                ASSIGNMENT
            }
            .to_owned(),
            state: JobState::Running,
            created_at: now,
            updated_at: now,
            ..Default::default()
        };
        let mut journal = JobJournal::open(dir).map_err(store_error)?;
        let job = if let Some((run, mut metadata)) = assignment {
            let routes: Vec<_> = run.routes().collect();
            let count = routes.len();
            let pool = (count > 1).then(|| {
                cloak_core::trust_bundle::sha256_hex(json!(routes).to_string().as_bytes())
            });
            // One slot per admitted task. Status, retries with the same ID and extra predictions never advance it.
            journal.start_once_with_checkpoint(job, |prior| {
                if let Some(pool) = pool {
                    let previous = prior
                        .iter()
                        .filter(|j| j.principal_id == principal && j.op_id == ASSIGNMENT)
                        .filter_map(|j| j.checkpoint_json.as_ref())
                        .find(|meta| meta["pool"] == pool)
                        .and_then(|meta| meta["slot"].as_u64());
                    metadata["pool"] = json!(pool);
                    metadata["slot"] = json!(run.pin_next_route(previous));
                    metadata["routeCount"] = json!(count);
                }
                metadata["requestedRoute"] = json!(run.requested_route());
                if let Some(host) = run.requested_host() {
                    metadata["requestedHost"] = json!(host);
                }
                metadata
            })
        } else {
            journal.start_once(job)
        }
        .map_err(store_error)?;
        Ok(Self {
            dir: dir.to_owned(),
            job,
            selected_model: None,
            awaiting_receipt: false,
        })
    }

    fn save(&mut self, state: JobState) -> Result<(), Error> {
        let mut job = self.job.clone();
        job.updated_at = Utc::now();
        job.state = state;
        if state == JobState::Stopped {
            job.stop_confirmed_at = Some(job.updated_at);
        }
        self.job = JobJournal::open(&self.dir)
            .map_err(store_error)?
            .upsert(job)
            .map_err(store_error)?;
        Ok(())
    }

    pub(super) fn finish(&mut self, result: &Result<String, Error>) -> Result<(), Error> {
        if let Err(error) = result {
            // Keep the stable failure code for recovery, never provider text or model content.
            let code = match error {
                Error::ModelTransport { code, .. } => {
                    cloak_door::delegate_mcp::known_error_code(code).unwrap_or_else(|| error.code())
                }
                other => other.code(),
            };
            self.job.checkpoint_json.get_or_insert_with(|| json!({}))["outcome"] = json!(code);
        }
        self.save(match result {
            _ if self.awaiting_receipt => JobState::Reconciling,
            Ok(_) => JobState::Completed,
            Err(Error::Cancelled) => JobState::Stopped,
            Err(Error::StopUnconfirmed) => JobState::StopUnconfirmed,
            Err(_) => JobState::Failed,
        })
    }
    pub(super) fn job(&self) -> &DurableJob {
        &self.job
    }

    pub(super) fn reconcile_if_running(&mut self) -> &DurableJob {
        if self.job.state == JobState::Running && self.save(JobState::Reconciling).is_err() {
            self.job.state = JobState::Reconciling;
            self.job.updated_at = Utc::now();
        }
        &self.job
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        // A dropped request is not evidence that a dispatched prediction was free or stopped.
        let _ = self.reconcile_if_running();
    }
}

struct Transport {
    run: Run,
    record: Mutex<Record>,
}

impl HostModelTransport for Transport {
    fn responses(&self, req: HostResponsesRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            let start = Instant::now();
            let mut payload = prepare_host_responses_payload(req.body, self.run.model());
            // A task with no reads can still search for capabilities and explain missing access.
            if self.run.allowed_tools().is_empty()
                && let Some(tools) = payload["tools"].as_array_mut()
            {
                tools.retain(|t| t["name"] != "use_integration");
            }
            let bytes = serde_json::to_vec(&payload).map_err(store_error)?;
            let mut selection = None;
            let prediction = self.run.predict_with_activity(
                &bytes,
                || {
                    if !self.run.is_local() {
                        self.record
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .awaiting_receipt = true;
                    }
                },
                &mut selection,
            );
            let response = tokio::time::timeout(req.deadline, prediction)
                .await
                .map_err(|_| Error::LimitExceeded("Prediction timed out.".into()))?;
            // A cancelled future never reaches this point. The final receipt must then
            // remain uncertain, even if the local worker confirms it has stopped.
            {
                let mut record = self.record.lock().unwrap_or_else(|e| e.into_inner());
                if !matches!(&response, Err(e) if matches!(e.code, "delegate_timeout" | "boundless_payment_pending"))
                {
                    record.awaiting_receipt = false;
                }
                if let Some(selection) = selection {
                    record
                        .job
                        .output_resource_ids
                        .push(selection.activity_id.to_string());
                    if let Some(meta) = record.job.checkpoint_json.as_mut() {
                        meta["selectedRoute"] = json!(selection.route.as_str());
                    }
                    record.selected_model = Some(selection.model);
                    record.save(JobState::Running)?;
                }
            }
            let (mime, reply) = response.map_err(|e| Error::ModelTransport {
                code: e.code.into(),
                message: e.message,
            })?;
            let body = String::from_utf8(reply)
                .map_err(|_| Error::Protocol("Invalid response.".into()))?;
            let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            Ok(HostResponsesReply {
                status: 200,
                observed_calls: assignment_calls(mime, &body)?,
                body,
                content_type: mime.to_owned(),
                buffered_sse: mime.contains("event-stream"),
                first_activity_ms: elapsed,
                total_ms: elapsed,
            })
        })
    }
}

struct Active {
    inner: Weak<Mutex<ServiceInner>>,
    key: String,
    generation: u64,
}

impl Drop for Active {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade()
            && let Ok(mut g) = inner.lock()
        {
            if g.skycloak
                .pacing_gates
                .get(&self.key)
                .is_some_and(|gate| gate.run_gen() == self.generation)
            {
                g.skycloak.pacing_gates.remove(&self.key);
            }
            changed(&mut g);
        }
    }
}

fn changed(g: &mut ServiceInner) {
    if g.meta.locked {
        return;
    }
    let event = ServiceEvent {
        seq: 0,
        service_generation: g.meta.service_generation,
        kind: ServiceEventKind::AgentHomeUpdated {
            announcement: String::new(),
        },
    };
    broadcast_event(g, event);
}

fn find_task<'a>(jobs: &'a [DurableJob], req: &Request) -> Option<&'a DurableJob> {
    jobs.iter().find(|job| {
        job.job_id == req.task_id && job.op_id == ASSIGNMENT && job.principal_id == req.app
    })
}

fn status(
    job: &DurableJob,
    gate: Option<&PredictionPacingGate>,
    service: Option<&ServiceInner>,
) -> Value {
    let snap = gate.map(PredictionPacingGate::snapshot);
    let (state, prompt) = match (service, snap.as_ref()) {
        (Some(g), Some(s)) => connected_task_state(job, g, s),
        _ => (job.state, None),
    };
    let mut status = json!({
        "taskId":job.job_id, "state":state,
        "activityIds":job.output_resource_ids, "updatedAt":job.updated_at,
    });
    if let Some(meta) = &job.checkpoint_json {
        for (src, dst) in [
            ("outcome", "error"),
            ("selectedRoute", "selectedRoute"),
            ("requestedRoute", "requestedRoute"),
            ("requestedHost", "requestedHost"),
        ] {
            if let Some(val) = meta[src].as_str() {
                status[dst] = json!(val);
            }
        }
        if let Some(slot) = meta["slot"].as_u64() {
            status["roundRobin"] = json!({"index":slot, "count":meta["routeCount"]});
        }
    }
    if let Some(summary) = task_outcome(job) {
        status["summary"] = json!(summary);
    }
    match (state, prompt) {
        (JobState::Reconciling, _) => {
            status["next"] =
                json!("Check Live Activity before retrying. The request may have been sent.");
        }
        (JobState::StopUnconfirmed, _) => {
            status["next"] = json!("Check Live Activity and Agent Home before retrying.");
        }
        (JobState::AwaitingApproval, Some(scope)) => {
            status["approvalScope"] = json!(scope);
            status["next"] = json!(format!(
                "Wait for the owner to review '{}' in Cloak, or stop the task.",
                scope.title()
            ));
        }
        _ => {}
    }
    if let Some(snap) = snap {
        status["predictions"] = json!(snap.predictions_admitted);
        if matches!(
            state,
            JobState::Running | JobState::AwaitingApproval | JobState::StopRequested
        ) {
            status["summary"] = json!(if state == JobState::AwaitingApproval {
                "Awaiting approval"
            } else {
                snap.activity_label("Running")
            });
            status["pacing"] = json!(snap.state);
            status["waiting"] = json!(snap.waiting_before_prediction);
        }
    }
    status
}

fn control(
    dir: &Path,
    inner: &Mutex<ServiceInner>,
    key: &str,
    req: &Request,
) -> Result<Value, DoorFailure> {
    let jobs = JobJournal::open(dir)
        .and_then(|j| j.list())
        .map_err(|_| unavailable())?;
    let job = find_task(&jobs, req).ok_or_else(unknown_task)?;
    let mut g = inner.lock().map_err(|_| unavailable())?;
    if g.meta.locked || g.meta.apps_paused {
        return Err(unavailable());
    }
    let live = (job.state == JobState::Running)
        .then(|| agent_run(job))
        .flatten()
        .filter(|&(thread, _)| thread == key)
        .and_then(|(_, run_gen)| {
            g.skycloak
                .pacing_gates
                .get(key)
                .filter(|gate| gate.run_gen() == run_gen)
        });
    if req.action == Action::Status {
        if job.state == JobState::Running && live.is_none() {
            drop(g);
            let fresh = JobJournal::open(dir).and_then(|j| j.list()).ok();
            let latest = fresh.as_deref().and_then(|rows| find_task(rows, req));
            return Ok(status(latest.unwrap_or(job), None, None));
        }
        return Ok(status(job, live, Some(&g)));
    }
    let gate =
        live.ok_or_else(|| DoorFailure::invalid("This task has ended. Check its status."))?;
    let current = gate.snapshot().state;
    if matches!(current, PacingState::Stopped { .. }) {
        if req.action != Action::Stop {
            return Err(DoorFailure::invalid(
                "This task is stopping. Check its status.",
            ));
        }
        return Ok(status(job, Some(gate), Some(&g)));
    }
    let mut mutated = true;
    match req.action {
        Action::Pause if matches!(current, PacingState::Paused { .. }) => mutated = false,
        Action::Pause => gate.pause("Paused by connected app"),
        Action::Step => gate.step_once(),
        Action::Resume if matches!(current, PacingState::Running) => mutated = false,
        Action::Resume => gate.resume(),
        Action::Redirect => gate.redirect(&req.prompt),
        Action::Stop => gate.stop("Stopped by connected app"),
        _ => return Err(unknown_task()),
    }
    let reply = status(job, Some(gate), Some(&g));
    if mutated {
        changed(&mut g);
    }
    Ok(reply)
}

pub(in crate::domains) async fn assignment(
    weak: Weak<Mutex<ServiceInner>>,
    dir: &Path,
    read_only: bool,
    req: Request,
) -> Result<Value, DoorFailure> {
    if read_only {
        return Err(unavailable());
    }
    let inner = weak.upgrade().ok_or_else(unavailable)?;
    let key = crate::domains::agent_home::connected_task_thread(req.task_id);
    let Some(mut run) = req.run else {
        return control(dir, &inner, &key, &req);
    };
    let worker = locate_agent_worker_binary()
        .ok_or_else(|| DoorFailure::invalid("Install the Cloak Agent worker."))?;
    let generation = {
        let g = inner.lock().map_err(|_| unavailable())?;
        if g.meta.locked || g.meta.apps_paused {
            return Err(unavailable());
        }
        g.meta.policy_epoch
    };
    let metadata = json!({
        "runGeneration": generation,
        "threadId": key,
    });
    let record = Record::start(dir, req.task_id, None, req.app, Some((&mut run, metadata)))
        .map_err(|_| {
            DoorFailure::invalid(
                "Could not reserve that ID. Check task status and journal availability.",
            )
        })?;
    let gate = PredictionPacingGate::new(&key, generation).with_task_label(run.display_label());
    let config = AgentServiceConfig {
        worker_binary: Some(worker.clone()),
        max_tool_calls: MAX_TOOL_CALLS,
        ..Default::default()
    };
    let agent = AgentService::assignment(config, run.model(), false).map_err(|_| unavailable())?;
    agent.set_pacing_gate(Some(gate.clone()));
    {
        let mut g = inner.lock().map_err(|_| unavailable())?;
        if g.meta.locked || g.meta.apps_paused || g.meta.policy_epoch != generation {
            return Err(unavailable());
        }
        g.skycloak.pacing_gates.insert(key.clone(), gate.clone());
        changed(&mut g);
    }
    let _active = Active {
        inner: weak,
        key,
        generation,
    };
    let transport = Arc::new(Transport {
        run,
        record: Mutex::new(record),
    });
    let task = Task {
        access: Access::Connected(&transport.run),
        id: req.task_id,
        principal: req.app,
        dir: dir.to_owned(),
        worker,
        model: transport.run.model(),
        gate: gate.clone(),
        transport: transport.clone(),
    };
    let result = run_isolated(&agent, transport.clone(), req.prompt, Some(&task)).await;
    let result = if result.is_ok() && matches!(gate.snapshot().state, PacingState::Stopped { .. }) {
        Err(Error::Cancelled)
    } else {
        result
    };
    let mut record = transport.record.lock().unwrap_or_else(|e| e.into_inner());
    record.finish(&result).map_err(|_| {
        DoorFailure::invalid("Check Activity before retrying. The result could not be saved.")
    })?;
    let mut value = status(&record.job, Some(&gate), None);
    if let Some(model) = record.selected_model.take() {
        value["selectedModel"] = json!(model);
    }
    if record.job.state == JobState::Completed
        && let Ok(text) = result
    {
        value["answer"] = json!(text);
        value["untrustedWorkerNotice"] = json!(cloak_door::delegate_mcp::UNTRUSTED_WORKER_NOTICE);
    }
    Ok(value)
}
