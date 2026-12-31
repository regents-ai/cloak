use super::*;
use crate::domains::peer_bridge::make_worker_update_cb;
use crate::domains::workspace_agent::ChildRole;
use cloak_pack_peer_bridge::{
    NANOCODE_PEER_ID, SpawnOutcome,
    channel::{PeerMessageRecord, canonical_project_key},
    cli_usage::{CLI_AGY_ID, CLI_AGY_LINK_TARGET, locate_cli_binary},
    discover_project_peers,
    shield::sanitize_outbound_message,
    workers::validate_spawn_request,
};
use std::sync::{Arc, Mutex, Weak};

pub(super) struct Target {
    pub id: Uuid,
    pub kind: Destination,
    pub role: ChildRole,
    pub address: String,
    pub label: String,
    pub ready: bool,
    pub reason: &'static str,
    pub linked: bool,
    pub revision: Option<Uuid>,
}

impl Target {
    pub fn description(&self) -> Value {
        json!({
            "id":self.id, "label":self.label, "available":self.ready, "status":self.reason,
            "approval":if self.linked {"project link"} else {"review in Cloak"},
            "execution":"local", "sharesWithCloud":true,
            "access":if self.kind == Destination::Gemini {"read_only or scoped_edits in isolated checkout"} else {"message only"},
            "cost":if self.kind == Destination::Gemini {"Uses your Gemini plan"} else {"Managed by recipient"},
            "control":if self.kind == Destination::Gemini {"start, follow up, stop"} else {"send, cannot recall"},
            "verifiedReplies":self.kind == Destination::Gemini || self.address.parse::<Uuid>().is_ok()
        })
    }
}

fn gateway_ready(service: &DesktopService) -> bool {
    let gateway = service.door_gateway_snapshot();
    gateway.running && !gateway.paused && !gateway.suspended
}

pub(super) fn app_available(service: &DesktopService, id: Uuid, expected: Option<Uuid>) -> bool {
    if !gateway_ready(service) {
        return false;
    }
    let (apps, err) = service.connected_app_rules();
    err.is_none()
        && apps.iter().any(|app| {
            app.saved.id == id
                && Some(app.revision) == expected
                && app
                    .effective
                    .as_ref()
                    .is_some_and(|policy| !policy.is_paused && !policy.local_only)
        })
}

impl Context<'_> {
    pub(super) fn targets(&self) -> Vec<Target> {
        let root = &self.turn.grant.root_path;
        let (_, slug) = canonical_project_key(root);
        let (allowed, manager) = self
            .service
            .with_inner(|g| (online(g), Arc::clone(&g.peer_workers)));
        let installed = locate_cli_binary(CLI_AGY_ID).is_some();
        let usage = manager.cached_usage();
        let checked = usage.as_ref().filter(|u| u.network_checked);
        let blocked = checked.is_some_and(|u| {
            u.error.is_some() || u.gemini_weekly_pct == Some(0) || u.gemini_five_hour_pct == Some(0)
        });
        let links = self
            .bridge
            .store()
            .list_links(Some(&slug))
            .unwrap_or_default();
        let linked = |target: &str| {
            links.iter().any(|link| {
                link.peer_target == target
                    && link.policy_epoch == self.turn.policy_epoch
                    && link.auto_send_masked
                    && link.expires_at > Utc::now()
            })
        };
        let target_id = |address: &str| {
            stable_id(&format!(
                "{}:{}:{address}",
                self.turn.thread_id, self.turn.grant.id
            ))
        };
        let mut out = vec![Target {
            id: target_id(CLI_AGY_LINK_TARGET),
            kind: Destination::Gemini,
            role: ChildRole::Gemini,
            address: CLI_AGY_LINK_TARGET.into(),
            label: "Gemini".into(),
            ready: installed && allowed && !blocked,
            reason: if !installed {
                "Install Gemini CLI"
            } else if !allowed {
                "Offline or private route"
            } else if blocked {
                "Check Gemini sign-in and usage"
            } else if checked.is_none() {
                "Installed, sign-in unverified"
            } else {
                "Available"
            },
            linked: linked(CLI_AGY_LINK_TARGET),
            revision: None,
        }];
        if !allowed {
            return out;
        }
        let (apps, err) = self.service.connected_app_rules();
        if err.is_none() && gateway_ready(self.service) {
            for app in apps {
                if !app
                    .effective
                    .as_ref()
                    .is_some_and(|p| !p.is_paused && !p.local_only)
                {
                    continue;
                }
                let address = app.saved.id.to_string();
                let role = ChildRole::peer(app.saved.cli_tool.as_deref().unwrap_or_default());
                let label = app
                    .saved
                    .cli_tool
                    .as_deref()
                    .filter(|s| {
                        s.len() <= 40
                            && s.chars()
                                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
                    })
                    .unwrap_or("Connected app");
                out.push(Target {
                    id: target_id(&address),
                    kind: Destination::Peer,
                    role,
                    label: label.into(),
                    linked: linked(&address),
                    revision: Some(app.revision),
                    reason: "Project inbox, delivery requires recipient access",
                    ready: true,
                    address,
                });
            }
        }
        if let Ok((true, sessions)) = discover_project_peers(root) {
            for p in sessions {
                if p.target == NANOCODE_PEER_ID
                    || p.target.parse::<Uuid>().is_ok()
                    || p.target == CLI_AGY_LINK_TARGET
                {
                    continue;
                }
                let role = ChildRole::peer(&p.kind);
                let label = role.label();
                out.push(Target {
                    id: target_id(&p.target),
                    kind: Destination::Peer,
                    role,
                    label: label.into(),
                    linked: linked(&p.target),
                    revision: None,
                    address: p.target,
                    ready: true,
                    reason: "Running session. Review replies manually.",
                });
            }
        }
        out
    }

    pub(super) async fn start(
        &self,
        call: &str,
        input: &Value,
        previous: Option<&DurableJob>,
    ) -> Result<DurableJob, Error> {
        let root = &self.turn.grant.root_path;
        let mut reply_to = None;
        let id = if let Some(previous) = previous {
            if previous.state != JobState::Completed {
                return Err(invalid("Wait for the previous result first."));
            }
            let binding = jobs::binding(previous).ok_or(UNAVAILABLE)?;
            if binding.destination == Destination::Peer {
                let reply = peer_reply(self.service, &self.bridge, root, previous, &binding)?
                    .ok_or(UNAVAILABLE)?;
                reply_to = Some(reply.seq);
            }
            binding.target
        } else {
            text(input, "targetId")?
                .parse::<Uuid>()
                .map_err(|_| invalid("Use a target from find_integrations."))?
        };
        let target = self
            .targets()
            .into_iter()
            .find(|t| t.id == id && t.ready)
            .ok_or(UNAVAILABLE)?;
        let message = text(
            input,
            if previous.is_some() {
                "message"
            } else {
                "task"
            },
        )?;
        let private = crate::domains::peer_bridge::private_terms(&self.dir);
        let masked = sanitize_outbound_message(message, &private)
            .map_err(|_| invalid("Remove sensitive or oversized content."))?;
        if input.as_object().is_none_or(|o| {
            o.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "targetId" | "task" | "title" | "access" | "taskId" | "message"
                )
            })
        }) {
            return Err(invalid("Use only the fields shown by find_integrations."));
        }
        let access = input
            .get("access")
            .and_then(Value::as_str)
            .unwrap_or("read_only");
        if access != "read_only"
            && (access != "scoped_edits"
                || target.kind != Destination::Gemini
                || previous.is_some())
        {
            return Err(invalid(
                "Use read_only. Only a new Gemini task can propose isolated edits.",
            ));
        }
        let title = input
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Project review");
        let safe_title = sanitize_outbound_message(title, &private)
            .map_err(|_| invalid("Use a short task title."))?;
        let manager = self.service.with_inner(|g| Arc::clone(&g.peer_workers));
        let spec = if target.kind == Destination::Gemini {
            let resume = previous
                .map(|job| {
                    manager
                        .get_worker(job.job_id)
                        .and_then(|w| w.conversation_id)
                        .ok_or(UNAVAILABLE)
                })
                .transpose()?;
            let args = json!({
                "prompt":message,"title":safe_title.masked_text,"accessMode":access,
                "isolateWorktree":access == "scoped_edits","autoPostToBus":false,
                "resumeConversationId":resume
            });
            Some(
                validate_spawn_request(
                    root,
                    &args,
                    NANOCODE_PEER_ID,
                    &private,
                    manager.cached_usage().as_ref(),
                )
                .map_err(|_| invalid("Check the Gemini request."))?,
            )
        } else {
            None
        };
        self.current()?;
        let (row, new) = self.reserve(call, &target, input, previous.map(|j| j.job_id))?;
        if !new {
            return Ok(row);
        }
        let id = row.job_id;
        let epoch = self.turn.policy_epoch;
        let service = self.service.clone();
        let dir = self.dir.clone();
        let cancel = self.turn.cancel.clone();
        let callback = worker_update(&service, &dir, id);
        let message = masked.masked_text;
        let started = tokio::task::spawn_blocking(move || {
            let bridge = PeerBridge::open(&dir);
            let grant = lifecycle::validate(&service, &dir, &row)?;
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let (pending, seq) = if let Some(spec) = spec {
                let action = bridge
                    .start_or_stage(spec, epoch, &manager, callback, Some(id))
                    .map_err(|_| UNAVAILABLE)?;
                (matches!(action, SpawnOutcome::Staged(_)), None)
            } else {
                let args = json!({
                    "target":target.address, "message":message, "notifyWhenIdle":false, "replyTo":reply_to
                });
                let sent = bridge
                    .propose_from_nanocode(&grant.root_path, &args, &private, epoch, Some(id))
                    .map_err(|_| UNAVAILABLE)?;
                (sent.staged_proposal, sent.channel_seq)
            };
            let job = if pending || seq.is_some() {
                jobs::update(&dir, id, |j, b| {
                    b.seq = b.seq.or(seq);
                    if j.state != JobState::Running {
                        return true;
                    }
                    if pending {
                        j.state = JobState::AwaitingApproval;
                        j.proposal_id = Some(id);
                    }
                    true
                })?
            } else {
                jobs::list(&dir)?
                    .into_iter()
                    .find(|j| j.job_id == id)
                    .ok_or(UNAVAILABLE)?
            };
            if cancel.is_cancelled()
                || matches!(
                    job.state,
                    JobState::StopRequested | JobState::StopUnconfirmed
                )
            {
                if pending && job.state != JobState::AwaitingApproval {
                    if target.kind == Destination::Gemini {
                        let _ = bridge.reject_spawn_proposal(id, None);
                    } else {
                        let _ = bridge.reject_proposal(id, None);
                    }
                }
                if !pending && target.kind == Destination::Gemini {
                    let _ = manager.stop_worker(id, "Parent stopped during launch.");
                }
                return lifecycle::cancel(&service, &dir, job);
            }
            service.with_inner(|g| jobs::project(g, &job));
            if pending {
                make_worker_update_cb(Arc::downgrade(&service.inner))("Review request");
            }
            Ok(job)
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
        match started {
            Ok(job) => Ok(job),
            Err(err) => jobs::update(&self.dir, id, |j, _| {
                if j.state == JobState::Running {
                    j.state = if matches!(err, Error::Cancelled | Error::GrantRevoked) {
                        JobState::Cancelled
                    } else {
                        JobState::Reconciling
                    };
                }
                true
            }),
        }
    }

    pub(super) fn result(
        &self,
        job: &DurableJob,
        b: &jobs::Binding,
    ) -> Result<Option<String>, Error> {
        result(
            self.service,
            &self.bridge,
            &self.turn.grant.root_path,
            job,
            b,
        )
    }

    pub(super) async fn refresh(&self, job: DurableJob) -> Result<DurableJob, Error> {
        let b = jobs::binding(&job).ok_or(UNAVAILABLE)?;
        if job.state == JobState::Running
            && b.destination == Destination::Peer
            && self.result(&job, &b)?.is_some()
        {
            let updated = jobs::update(&self.dir, job.job_id, |j, _| {
                if j.state == JobState::Completed {
                    return true;
                }
                if j.state != JobState::Running {
                    return false;
                }
                j.state = JobState::Completed;
                true
            })?;
            self.service.with_inner(|g| jobs::project(g, &updated));
            return Ok(updated);
        }
        Ok(job)
    }
}

pub(crate) fn worker_update(
    service: &DesktopService,
    dir: &Path,
    id: Uuid,
) -> Arc<dyn Fn(&str) + Send + Sync> {
    let inner: Weak<Mutex<ServiceInner>> = Arc::downgrade(&service.inner);
    let notify = make_worker_update_cb(inner.clone());
    let dir = dir.to_path_buf();
    Arc::new(move |note| {
        if let Some(arc) = inner.upgrade()
            && let Ok(rows) = jobs::list(&dir)
            && let Some(job) = rows.iter().find(|j| j.job_id == id)
            && let Ok(mut g) = arc.lock()
        {
            jobs::project(&mut g, job);
        }
        notify(note);
    })
}

pub(super) fn result(
    service: &DesktopService,
    bridge: &PeerBridge,
    root: &Path,
    job: &DurableJob,
    b: &jobs::Binding,
) -> Result<Option<String>, Error> {
    match b.destination {
        Destination::Gemini => {
            let workers = service.with_inner(|g| Arc::clone(&g.peer_workers));
            Ok(workers
                .get_worker(job.job_id)
                .and_then(|w| w.response_preview))
        }
        Destination::Peer => Ok(peer_reply(service, bridge, root, job, b)?.map(|m| m.body_masked)),
    }
}

fn peer_reply(
    service: &DesktopService,
    bridge: &PeerBridge,
    root: &Path,
    job: &DurableJob,
    b: &jobs::Binding,
) -> Result<Option<PeerMessageRecord>, Error> {
    let Some(seq) = b.seq else { return Ok(None) };
    let (_, slug) = canonical_project_key(root);
    let Some(record) = bridge
        .store()
        .message_for_sequence(&slug, seq)
        .map_err(|_| UNAVAILABLE)?
    else {
        return Ok(None);
    };
    if record.proposal_id != Some(job.job_id) {
        return Ok(None);
    }
    let Ok(sender) = record.to_peer.parse::<Uuid>() else {
        return Ok(None);
    };
    if stable_id(&format!("{}:{}:{sender}", b.thread, b.grant)) != b.target
        || b.app != Some(sender)
        || !app_available(service, sender, b.revision)
    {
        return Ok(None);
    }
    bridge
        .store()
        .matched_reply(&slug, seq, sender)
        .map_err(|_| UNAVAILABLE)
}
