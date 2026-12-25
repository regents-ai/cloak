//! A child is a workspace job, never a new principal. Only the host resolves a target or holds a receipt.
mod jobs;
mod lifecycle;
mod local;

pub(crate) use jobs::restore_children;
pub(crate) use lifecycle::{authorize, reply_received, resolved, stop_matching};
pub(crate) use local::worker_update;

use super::{AgentTurnTask, ChatMode, DesktopService, Error, invalid, text};
use crate::domains::workspace_agent::{self, ProjectGrant};
use crate::service::{ServiceInner, wire_to_profile};
use chrono::Utc;
use cloak_core::agent_home::{DurableJob, JobJournal, JobState, current_runtime_session_id};
use cloak_core::security_profile::SecurityProfile;
use cloak_pack_peer_bridge::PeerBridge;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

const UNAVAILABLE: Error = Error::ActionFailed("delegation_unavailable");
const MAX_CHILDREN: usize = 5;

fn digest(value: &str) -> String {
    workspace_agent::sha256_hex(value.as_bytes())
}

fn stable_id(value: &str) -> Uuid {
    use sha2::{Digest, Sha256};
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&Sha256::digest(value)[..16]);
    uuid::Builder::from_bytes(bytes)
        .with_variant(uuid::Variant::RFC4122)
        .with_version(uuid::Version::Custom)
        .into_uuid()
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Destination {
    Gemini,
    Peer,
}

impl Destination {
    fn name(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini · Cloud",
            Self::Peer => "Project peer",
        }
    }
}

struct Context<'a> {
    service: &'a DesktopService,
    turn: &'a AgentTurnTask,
    dir: PathBuf,
    bridge: PeerBridge,
}

impl<'a> Context<'a> {
    fn open(service: &'a DesktopService, turn: &'a AgentTurnTask) -> Result<Self, Error> {
        let dir = service.data_dir();
        let bridge = PeerBridge::open(&dir);
        let ctx = Self {
            service,
            turn,
            dir,
            bridge,
        };
        ctx.current()?;
        Ok(ctx)
    }

    fn current(&self) -> Result<(), Error> {
        let task = self.turn;
        if task.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if !self.service.with_inner(|g| {
            let ws = &g.workspace_agent;
            let Some(t) = ws.thread_by_id(&task.thread_id) else {
                return false;
            };
            !g.meta.locked
                && !ws.paranoid_mode
                && g.meta.policy_epoch == task.policy_epoch
                && !ws.gate_store.is_tombstoned(&task.thread_id)
                && t.active_run_generation == task.run_gen
                && t.messages
                    .iter()
                    .any(|m| m.id == task.asst_msg_id && m.role == "assistant")
                && t.mode == ChatMode::Agent
                && !t.exclude_personal_context
                && t.return_destination.is_none()
                && t.effective_route_id() == task.route_id
                && t.project_grant_id.as_ref() == Some(&task.grant.id)
                && ws
                    .active_cancels
                    .get(&t.id)
                    .is_some_and(|c| c.run_gen == task.run_gen && !c.is_cancelled())
                && ws.grants.get(&task.grant.id).is_some_and(|p| {
                    !p.revoked
                        && p.generation == task.grant.generation
                        && p.dir_identity == task.grant.dir_identity
                })
        }) {
            return Err(Error::GrantRevoked);
        }
        enabled(&self.bridge, &task.grant)
    }
}

fn enabled(bridge: &PeerBridge, grant: &ProjectGrant) -> Result<(), Error> {
    if grant.revoked
        || grant.disposable_sample
        || !bridge.is_project_enabled(&grant.root_path).unwrap_or(false)
    {
        return Err(UNAVAILABLE);
    }
    workspace_agent::open_grant_root(grant).map_err(|_| Error::GrantRevoked)?;
    Ok(())
}

fn online(g: &ServiceInner) -> bool {
    !g.meta.locked
        && !g.meta.offline_session_enforced
        && !g.workspace_agent.paranoid_mode
        && wire_to_profile(&g.meta.security_profile) == SecurityProfile::PrivateCloud
}

pub(super) fn find(
    service: &DesktopService,
    turn: &AgentTurnTask,
    query: &str,
    offset: usize,
) -> Option<Value> {
    let q = query.trim().to_ascii_lowercase();
    if ![
        "agent", "worker", "peer", "delegate", "gemini", "openbot", "t3 code",
    ]
    .iter()
    .any(|word| q.contains(word))
    {
        return None;
    }
    let Ok(ctx) = Context::open(service, turn) else {
        return Some(
            json!({"targets":[], "reason":"Use a folder Agent chat with Peer Handoffs enabled."}),
        );
    };
    let targets = ctx.targets();
    let next = offset.saturating_add(8);
    let page: Vec<_> = targets
        .iter()
        .skip(offset)
        .take(8)
        .map(|t| t.description())
        .collect();
    Some(json!({
        "targets":page,
        "nextOffset":(next < targets.len()).then_some(next),
        "actions":{
            "agent_start":{"targetId":"id","task":"text","title":"optional","access":"read_only"},
            "agent_status":{"taskId":"id"},
            "agent_wait":{"taskIds":["id"],"mode":"any or all","timeoutSeconds":"1-30"},
            "agent_follow_up":{"taskId":"id","message":"text"},
            "agent_cancel":{"taskId":"id"}
        },
        "limits":{"maxChildren":MAX_CHILDREN,"depth":1},
        "usage":"Use use_integration. Wait for independent requests together. Never resend a pending task."
    }))
}

/// The receipt is the queue. Offer unconsumed answers only on a user-initiated turn through Quill.
pub(crate) fn continuation(service: &DesktopService, turn: &AgentTurnTask) -> Option<String> {
    let ready = service.with_inner(|g| {
        online(g)
            && g.workspace_agent
                .thread_by_id(&turn.thread_id)
                .is_some_and(|t| {
                    t.work_traces.values().any(|trace| {
                        trace.steps.iter().any(|s| {
                            matches!(
                                s.kind,
                                workspace_agent::WorkTraceStepKind::Child {
                                    state: JobState::Completed,
                                    delivered: false,
                                    ..
                                }
                            )
                        })
                    })
                })
    });
    if !ready {
        return None;
    }
    Context::open(service, turn).ok()?.continuation()
}

pub(super) async fn execute(
    service: &DesktopService,
    turn: &AgentTurnTask,
    call_id: &str,
    name: &str,
    args: Value,
) -> Result<(Value, Option<Uuid>), Error> {
    let ctx = Context::open(service, turn)?;
    let mut pending = None;
    let response = match name {
        "agent_start" | "agent_follow_up" | "propose_peer_message" => {
            let args = if name == "propose_peer_message" {
                let address = text(&args, "target")?;
                let target = ctx
                    .targets()
                    .into_iter()
                    .find(|t| t.kind == Destination::Peer && t.address == address)
                    .ok_or_else(|| invalid("Choose a running peer for this folder."))?;
                json!({"targetId":target.id,"task":text(&args,"message")?})
            } else {
                args
            };
            let previous = if name == "agent_follow_up" {
                Some(ctx.owned(task_id(&args)?)?)
            } else {
                None
            };
            let job = ctx.start(call_id, &args, previous.as_ref()).await?;
            pending = job
                .proposal_id
                .filter(|_| job.state == JobState::AwaitingApproval);
            ctx.present(&job, false)?
        }
        "agent_status" => {
            let job = ctx.refresh(ctx.owned(task_id(&args)?)?).await?;
            ctx.present(&job, true)?
        }
        "agent_wait" => ctx.wait(&args).await?,
        "agent_cancel" => {
            let job = ctx.owned(task_id(&args)?)?;
            let svc = turn.service.clone();
            let dir = ctx.dir.clone();
            let updated =
                tokio::task::spawn_blocking(move || lifecycle::cancel(svc.get(), &dir, job))
                    .await
                    .map_err(|_| UNAVAILABLE)??;
            ctx.present(&updated, false)?
        }
        _ => return Err(UNAVAILABLE),
    };
    Ok((response, pending))
}

fn task_id(args: &Value) -> Result<Uuid, Error> {
    text(args, "taskId")?
        .parse()
        .map_err(|_| invalid("Use the task ID returned by agent_start."))
}

impl Context<'_> {
    async fn wait(&self, args: &Value) -> Result<Value, Error> {
        let items = args["taskIds"]
            .as_array()
            .filter(|ids| (1..=MAX_CHILDREN).contains(&ids.len()))
            .ok_or_else(|| invalid("Wait for 1 to 5 task IDs."))?;
        let mut ids = Vec::new();
        for item in items {
            let id = serde_json::from_value::<Uuid>(item.clone())
                .map_err(|_| invalid("Invalid task ID."))?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let any = match args.get("mode").and_then(Value::as_str).unwrap_or("all") {
            "any" => true,
            "all" => false,
            _ => return Err(invalid("Use any or all.")),
        };
        let deadline = Instant::now()
            + Duration::from_secs(args["timeoutSeconds"].as_u64().unwrap_or(10).clamp(1, 30));
        loop {
            self.current()?;
            let mut jobs = Vec::new();
            let mut unfinished = Vec::new();
            for &id in &ids {
                let row = self.refresh(self.owned(id)?).await?;
                if jobs::busy(row.state) {
                    unfinished.push(id);
                }
                jobs.push(row);
            }
            let done = unfinished.is_empty() || (any && unfinished.len() < ids.len());
            if done || Instant::now() >= deadline {
                self.current()?;
                let rows = jobs
                    .iter()
                    .map(|job| self.present(job, true))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(json!({"tasks":rows,"unfinished":unfinished,"timedOut":!done}));
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
}
