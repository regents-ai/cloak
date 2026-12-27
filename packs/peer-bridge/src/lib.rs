//! Optional Regents Cloak Peer Bridge pack (`packs/peer-bridge`).
//!
//! Connects Cloak's confined Nanocode agent with external local coding harnesses
//! (Claude Code, Codex, Pi, OpenCode, Antigravity CLI, Hermes) through two clean paths:
//! 1. Native bidirectional MCP tools (`cloak_peer_list`, `cloak_peer_peek`, `cloak_peer_read`,
//!    `cloak_peer_send`) available to every harness Cloak wires.
//! 2. Opt-in Nanocode host-bridged tools (`list_peers`, `peek_peer`, `propose_peer_message`)
//!    that mask outbound payloads with Privacy Shield and stage 1-click owner approvals unless
//!    the user granted an explicit, PolicyEpoch-pinned project peer link.

pub mod channel;
pub mod cli_usage;
pub mod ocs_adapter;
pub mod shield;
pub mod workers;
pub mod worktree;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackMcpDomainSpec, PackPermissionSpec, PackStorageCompatibility, PackWorkbenchBinding,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::channel::{
    ChannelStore, DeliveryStatus, PeerHandoffProposal, PeerLink, PeerMessageRecord, ProposalStatus,
    canonical_project_key, payload_digest,
};
use crate::cli_usage::{
    CLI_AGY_LINK_TARGET, build_astra_gemini_prompt, detect_installed_clis,
    fetch_agy_usage_and_models, offline_agy_usage_report,
};
use crate::ocs_adapter::{
    PeerPeekResult, PeerSession, deliver_via_ocs, list_project_peers, peek_project_peer,
    subscribe_notify_when_idle,
};
use crate::shield::{sanitize_outbound_message, wrap_untrusted_peer_payload};
use crate::workers::{
    CliWorkerSnapshot, DEFAULT_WAIT_TIMEOUT_SECS, MAX_CONCURRENT_CLI_WORKERS,
    MAX_WAIT_TIMEOUT_SECS, PeerSpawnProposal, PeerWorkerManager, SpawnProposalStatus,
    SpawnProposalStore, ValidatedSpawnSpec, WaitForMode, spawn_proposal_digest,
    validate_spawn_request,
};

pub const PEER_BRIDGE_PACK_ID: &str = "peer-bridge";
pub const NANOCODE_PEER_ID: &str = "cloak-nanocode";

pub const PACK_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: PEER_BRIDGE_PACK_ID,
    name: "Cloak Peer Bridge",
    version: "0.12.0",
    summary: "Find local coding agents, review masked handoffs and keep project messages on this device.",
    capabilities: &[
        PackCapability::LocalFilesystem,
        PackCapability::LocalSubprocess,
        PackCapability::McpTools,
    ],
    permissions: &[
        PackPermissionSpec {
            id: "peer.discover",
            summary: "List and peek local coding harnesses active in the same approved project folder.",
            requires_owner_approval: false,
            blocked_in_offline: false,
            requires_tor_in_anon_cloud: false,
        },
        PackPermissionSpec {
            id: "peer.handoff",
            summary: "Send a Privacy-Shield-masked handoff into the local peer bus or wake an external harness.",
            requires_owner_approval: true,
            blocked_in_offline: false,
            requires_tor_in_anon_cloud: false,
        },
        PackPermissionSpec {
            id: "peer.cli_spawn",
            summary: "Spawn a sandboxed local Gemini CLI (`agy`) subagent in an approved project folder.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: false,
        },
    ],
    actions: &[
        PackActionSpec {
            id: "peer.approve_handoff",
            label: "Approve peer handoff",
            summary: "Dispatch a reviewed, Privacy-Shield-masked message to a project-matched harness.",
            mutates_disk: true,
            uses_network: false,
        },
        PackActionSpec {
            id: "peer.grant_link",
            label: "Link project peer",
            summary: "Grant a time-bounded, PolicyEpoch-pinned masked handoff link for one local harness.",
            mutates_disk: true,
            uses_network: false,
        },
        PackActionSpec {
            id: "peer.approve_spawn",
            label: "Approve CLI subagent",
            summary: "Launch a sandboxed, Privacy-Shield-checked local CLI worker in an approved folder.",
            mutates_disk: true,
            uses_network: true,
        },
    ],
    mcp_domains: &[PackMcpDomainSpec {
        domain: "peer_bridge",
        tool_prefix: "cloak_peer_",
        read_only_only: false,
    }],
    workbenches: &[PackWorkbenchBinding {
        sphere: "apps",
        sub_route: "agent_home",
        panel_id: "peer_bridge_handoffs",
        display_title: "Peer Handoffs",
    }],
    runtimes: &[],
    storage: PackStorageCompatibility {
        data_subdirs: &["peer-bridge"],
        journal_files: &[
            "peer-bridge/proposals.json",
            "peer-bridge/spawn-proposals.json",
            "peer-bridge/links.json",
            "peer-bridge/cursors.json",
        ],
        preserves_v011_layout: true,
    },
};

pub struct PeerBridgePack;

impl CloakPack for PeerBridgePack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &PACK_MANIFEST
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NanocodePeerOutcome {
    pub output_json: String,
    pub summary: String,
    pub staged_proposal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_seq: Option<u64>,
}

struct OutboundDelivery<'a> {
    project_root: &'a Path,
    canonical_root: &'a str,
    project_slug: &'a str,
    from_peer: &'a str,
    sender_id: Option<Uuid>,
    to_peer: &'a str,
    masked_text: &'a str,
    masked_count: usize,
    notify_when_idle: bool,
    reply_to: Option<u64>,
    proposal_id: Option<Uuid>,
}

/// Host facade over the Peer Bridge pack.
#[derive(Debug, Clone)]
pub struct PeerBridge {
    data_dir: PathBuf,
    store: ChannelStore,
    spawn_store: SpawnProposalStore,
}

pub enum SpawnOutcome {
    Started(Box<CliWorkerSnapshot>),
    Staged(Box<PeerSpawnProposal>),
}

impl PeerBridge {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            store: ChannelStore::open(data_dir),
            spawn_store: SpawnProposalStore::open(data_dir),
        }
    }

    pub fn store(&self) -> &ChannelStore {
        &self.store
    }

    pub fn spawn_store(&self) -> &SpawnProposalStore {
        &self.spawn_store
    }

    pub fn is_project_enabled(&self, project_root: &Path) -> Result<bool, String> {
        let (_, slug) = canonical_project_key(project_root);
        self.store.is_project_handoffs_enabled(&slug)
    }

    pub fn set_project_enabled(&self, project_root: &Path, enabled: bool) -> Result<(), String> {
        let (_, slug) = canonical_project_key(project_root);
        self.store.set_project_handoffs_enabled(&slug, enabled)
    }

    pub fn list_peers_for_project(
        &self,
        project_root: &Path,
        live_policy_epoch: u64,
    ) -> Result<Value, String> {
        let (canonical_root, slug) = canonical_project_key(project_root);
        let (ocs_available, peers) = list_project_peers(project_root)?;
        let messages = self.store.list_messages(&slug)?;
        let pending_proposals: Vec<PeerHandoffProposal> = self
            .store
            .list_proposals(Some(&slug))?
            .into_iter()
            .filter(|p| p.status == ProposalStatus::Pending)
            .collect();
        let now = Utc::now();
        let active_links: Vec<PeerLink> = self
            .store
            .list_links(Some(&slug))?
            .into_iter()
            .filter(|l| l.policy_epoch == live_policy_epoch && l.expires_at > now)
            .collect();
        Ok(json!({
            "projectRoot": canonical_root,
            "projectSlug": slug,
            "ocsWakeAdapterAvailable": ocs_available,
            "nanocodePeerId": NANOCODE_PEER_ID,
            "peers": peers,
            "activeLinks": active_links,
            "pendingProposalCount": pending_proposals.len(),
            "channelHeadSeq": messages.last().map_or(0, |m| m.seq),
        }))
    }

    pub fn peek_peer(&self, project_root: &Path, target: &str, turns: u8) -> Result<Value, String> {
        if target.eq_ignore_ascii_case(NANOCODE_PEER_ID) {
            let (_, slug) = canonical_project_key(project_root);
            let msgs = self.store.list_messages(&slug)?;
            let take_n = usize::from(turns.clamp(1, 10));
            let tail: Vec<Value> = msgs
                .into_iter()
                .filter(|m| m.visible_to(None))
                .rev()
                .take(take_n)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|m| {
                    json!({
                        "seq": m.seq,
                        "from": m.from_peer,
                        "to": m.to_peer,
                        "deliveryStatus": m.delivery_status,
                        "body": m.body_masked,
                    })
                })
                .collect();
            return Ok(wrap_untrusted_peer_payload(
                "cloak_local_peer_channel",
                json!({
                    "target": NANOCODE_PEER_ID,
                    "kind": "cloak_nanocode",
                    "waitingForHuman": false,
                    "turns": tail,
                }),
            ));
        }
        let result: PeerPeekResult = peek_project_peer(project_root, target, turns)?;
        let val = serde_json::to_value(result).unwrap_or_else(|_| json!({}));
        Ok(wrap_untrusted_peer_payload("local_peer_peek", val))
    }

    pub fn read_channel(
        &self,
        project_root: &Path,
        reader_id: &str,
        since: Option<u64>,
        peek: bool,
        limit: usize,
    ) -> Result<Value, String> {
        let (_, slug) = canonical_project_key(project_root);
        let (messages, cursor, head_seq) = self
            .store
            .read_messages_for_reader(reader_id, &slug, since, peek, limit)?;
        Ok(wrap_untrusted_peer_payload(
            "cloak_peer_bus_channel",
            json!({
                "projectSlug": slug,
                "cursor": cursor,
                "headSeq": head_seq,
                "peek": peek,
                "messages": messages,
            }),
        ))
    }

    /// Executes one of Nanocode's 3 host-bridged peer tools (`list_peers`, `peek_peer`, `propose_peer_message`).
    pub fn dispatch_nanocode_tool(
        &self,
        project_root: &Path,
        tool_name: &str,
        args: &Value,
        private_terms: &[String],
        policy_epoch: u64,
    ) -> Result<NanocodePeerOutcome, String> {
        match tool_name {
            "list_peers" => {
                let val = self.list_peers_for_project(project_root, policy_epoch)?;
                let count = val
                    .get("peers")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                Ok(NanocodePeerOutcome {
                    output_json: val.to_string(),
                    summary: format!("Discovered {count} project-matched local peer harness(es)."),
                    staged_proposal: false,
                    proposal_id: None,
                    channel_seq: None,
                })
            }
            "peek_peer" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if target.is_empty() {
                    return Err("peek_peer requires a non-empty `target` peer ID.".into());
                }
                let turns = args
                    .get("turns")
                    .and_then(Value::as_u64)
                    .unwrap_or(3)
                    .clamp(1, 10) as u8;
                let val = self.peek_peer(project_root, target, turns)?;
                Ok(NanocodePeerOutcome {
                    output_json: val.to_string(),
                    summary: format!("Peeked last {turns} turn(s) of {target} (read-only)."),
                    staged_proposal: false,
                    proposal_id: None,
                    channel_seq: None,
                })
            }
            "propose_peer_message" => {
                self.propose_from_nanocode(project_root, args, private_terms, policy_epoch, None)
            }
            other => Err(format!("Unsupported Nanocode peer tool '{other}'.")),
        }
    }

    pub fn propose_from_nanocode(
        &self,
        project_root: &Path,
        args: &Value,
        private_terms: &[String],
        policy_epoch: u64,
        reserved: Option<Uuid>,
    ) -> Result<NanocodePeerOutcome, String> {
        if policy_epoch == 0 {
            return Err("A live PolicyEpoch is required before staging peer handoffs.".into());
        }
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if target.is_empty() {
            return Err("propose_peer_message requires a non-empty `target` peer ID.".into());
        }
        let body = args.get("message").and_then(Value::as_str).unwrap_or("");
        let reply_to = parse_reply_to(args);
        let notify_when_idle = args
            .get("notify_when_idle")
            .or_else(|| args.get("notifyWhenIdle"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let sanitized =
            sanitize_outbound_message(body, private_terms).map_err(|e| e.to_string())?;
        let (canonical_root, slug) = canonical_project_key(project_root);
        let now = Utc::now();

        // Check if user granted an explicit PolicyEpoch-valid project peer link.
        if let Some(_link) = self
            .store
            .find_active_link(&slug, target, policy_epoch, now)?
        {
            let record = self.deliver_masked_to_peer(OutboundDelivery {
                project_root,
                canonical_root: &canonical_root,
                project_slug: &slug,
                from_peer: NANOCODE_PEER_ID,
                sender_id: None,
                to_peer: target,
                masked_text: &sanitized.masked_text,
                masked_count: sanitized.masked_count,
                notify_when_idle,
                reply_to,
                proposal_id: reserved,
            })?;
            let out = json!({
                "status": "delivered_via_linked_peer",
                "channel": slug,
                "seq": record.seq,
                "target": target,
                "deliveryStatus": record.delivery_status,
                "deliveryDetail": record.delivery_detail,
                "maskedCount": record.masked_count,
                "ocsChannel": record.ocs_channel,
                "ocsSeq": record.ocs_seq,
                "replyTo": record.reply_to,
                "notifyWhenIdle": record.notify_when_idle,
            });
            return Ok(NanocodePeerOutcome {
                output_json: out.to_string(),
                summary: format!(
                    "Masked handoff #{seq} to {target} · {:?}.",
                    record.delivery_status,
                    seq = record.seq
                ),
                staged_proposal: false,
                proposal_id: None,
                channel_seq: Some(record.seq),
            });
        }

        // Default: stage a 1-click owner-review proposal (zero silent external wakes).
        let digest = payload_digest(&slug, target, &sanitized.masked_text);
        let proposal = PeerHandoffProposal {
            delegated: reserved.is_some(),
            proposal_id: reserved.unwrap_or_else(Uuid::new_v4),
            created_at: now,
            project_root: canonical_root,
            project_slug: slug.clone(),
            from_peer: NANOCODE_PEER_ID.to_owned(),
            sender_id: None,
            to_peer: target.to_owned(),
            masked_text: sanitized.masked_text,
            masked_count: sanitized.masked_count,
            payload_sha256: digest,
            policy_epoch,
            reply_to,
            notify_when_idle,
            status: ProposalStatus::Pending,
            channel_seq: None,
            delivery_status: Some(DeliveryStatus::Staged),
            resolution_note: None,
        };
        let saved = self.store.stage_proposal(proposal)?;
        let out = json!({
            "status": "staged_for_review",
            "proposalId": saved.proposal_id,
            "target": saved.to_peer,
            "maskedCount": saved.masked_count,
            "replyTo": saved.reply_to,
            "notifyWhenIdle": saved.notify_when_idle,
            "message": "Peer handoff staged in Chat & Agent Home for 1-click owner approval. No external harness was woken.",
        });
        Ok(NanocodePeerOutcome {
            output_json: out.to_string(),
            summary: format!(
                "Staged masked peer handoff to {} for 1-click approval.",
                saved.to_peer
            ),
            staged_proposal: true,
            proposal_id: Some(saved.proposal_id),
            channel_seq: None,
        })
    }

    /// Owner approves a staged Peer Handoff Proposal (verified against `expected_sha256` and `live_policy_epoch`).
    pub fn approve_proposal(
        &self,
        proposal_id: Uuid,
        expected_sha256: &str,
        live_policy_epoch: u64,
        approved_roots: &[PathBuf],
        on_claimed: impl FnOnce(bool) -> Result<(), String>,
    ) -> Result<PeerHandoffProposal, String> {
        if live_policy_epoch == 0 {
            return Err("A live PolicyEpoch is required before approving peer handoffs.".into());
        }
        // Claim the exact reviewed proposal durably before leaving the process. A crash
        // after this point must not turn an uncertain delivery back into a pending send.
        let existing = self.store.update_proposal(proposal_id, |p| {
            if p.status != ProposalStatus::Pending
                || p.channel_seq.is_some()
                || self
                    .store
                    .message_for_proposal(&p.project_slug, proposal_id)?
                    .is_some()
            {
                return Err("This handoff has already been reviewed.".into());
            }
            if p.payload_sha256 != expected_sha256
                || payload_digest(&p.project_slug, &p.to_peer, &p.masked_text) != expected_sha256
            {
                return Err("The message changed. Review it again.".into());
            }
            if p.policy_epoch != live_policy_epoch {
                return Err("Security settings changed. Review a new handoff.".into());
            }
            let root = Path::new(&p.project_root);
            if !approved_roots.iter().any(|approved| approved == root)
                || canonical_project_key(root).1 != p.project_slug
                || !self.store.is_project_handoffs_enabled(&p.project_slug)?
            {
                return Err("Peer handoffs are off for this project.".into());
            }
            p.status = ProposalStatus::Approved;
            p.delivery_status = Some(DeliveryStatus::Unknown);
            Ok(())
        })?;
        // Delivery can wait for another process. The claim already prevents a second send.
        if let Err(reason) = on_claimed(existing.delegated) {
            self.store.update_proposal(proposal_id, |p| {
                p.status = ProposalStatus::Rejected;
                p.delivery_status = None;
                p.resolution_note = Some(reason.clone());
                Ok(())
            })?;
            return Err(reason);
        }
        let project_root = PathBuf::from(&existing.project_root);
        let record = self.deliver_masked_to_peer(OutboundDelivery {
            project_root: &project_root,
            canonical_root: &existing.project_root,
            project_slug: &existing.project_slug,
            from_peer: &existing.from_peer,
            sender_id: existing.sender_id,
            to_peer: &existing.to_peer,
            masked_text: &existing.masked_text,
            masked_count: existing.masked_count,
            notify_when_idle: existing.notify_when_idle,
            reply_to: existing.reply_to,
            proposal_id: Some(existing.proposal_id),
        })?;
        self.store.update_proposal(proposal_id, |p| {
            p.status = ProposalStatus::Dispatched;
            p.channel_seq = Some(record.seq);
            p.delivery_status = Some(record.delivery_status);
            p.resolution_note = record.delivery_detail.clone();
            Ok(())
        })
    }

    pub fn reject_proposal(
        &self,
        proposal_id: Uuid,
        reason: Option<String>,
    ) -> Result<PeerHandoffProposal, String> {
        self.store.update_proposal(proposal_id, |p| {
            if p.status != ProposalStatus::Pending {
                return Err(format!(
                    "Proposal '{proposal_id}' is already {:?}.",
                    p.status
                ));
            }
            p.status = ProposalStatus::Rejected;
            p.resolution_note = reason.or_else(|| Some("Rejected by owner.".into()));
            Ok(())
        })
    }

    /// Both the connected app and workspace paths use the same grant and proposal store.
    pub fn start_or_stage(
        &self,
        spec: ValidatedSpawnSpec,
        policy_epoch: u64,
        workers: &Arc<PeerWorkerManager>,
        on_update: workers::WorkerUpdate,
        reserved: Option<Uuid>,
    ) -> Result<SpawnOutcome, String> {
        let now = Utc::now();
        if policy_epoch == 0 || !self.is_project_enabled(&spec.project_root)? {
            return Err("Enable Peer Handoffs for this folder first.".into());
        }
        let linked = self.store.find_active_link(
            &spec.project_slug,
            CLI_AGY_LINK_TARGET,
            policy_epoch,
            now,
        )?;
        let edits = spec.access_mode == workers::WorkerAccessMode::ScopedEdits;
        if linked.is_some() && !(edits && reserved.is_some()) {
            let snap = match reserved {
                Some(id) => workers.spawn_reserved_worker(&self.data_dir, spec, id, on_update)?,
                None => workers.spawn_worker(&self.data_dir, spec, on_update)?,
            };
            return Ok(SpawnOutcome::Started(Box::new(snap)));
        }
        let digest = spec.digest();
        let proposal = PeerSpawnProposal {
            proposal_id: reserved.unwrap_or_else(Uuid::new_v4),
            created_at: now,
            project_root: spec.canonical_root,
            project_slug: spec.project_slug,
            workdir: spec.workdir.to_string_lossy().into_owned(),
            caller_label: spec.caller_label,
            runtime: spec.runtime,
            title: spec.title,
            model: spec.model,
            effort: spec.effort,
            access_mode: spec.access_mode,
            isolate_worktree: spec.isolate_worktree,
            auto_post_to_bus: spec.auto_post_to_bus,
            notify_caller_peer: spec.notify_caller_peer,
            timeout_seconds: spec.timeout_seconds,
            resume_conversation_id: spec.resume_conversation_id,
            json_schema: spec.json_schema,
            masked_prompt: spec.masked_prompt,
            masked_count: spec.masked_count,
            payload_sha256: digest,
            policy_epoch,
            status: SpawnProposalStatus::Pending,
            worker_id: reserved,
            resolution_note: None,
        };
        let saved = self.spawn_store.stage(proposal)?;
        Ok(SpawnOutcome::Staged(Box::new(saved)))
    }

    /// Owner approves a staged CLI subagent spawn proposal (verified against digest, PolicyEpoch,
    /// approved project root, and live Normal Web + online posture).
    #[allow(clippy::too_many_arguments)]
    pub fn approve_spawn_proposal(
        &self,
        proposal_id: Uuid,
        expected_sha256: &str,
        live_policy_epoch: u64,
        approved_roots: &[PathBuf],
        private_cloud_online: bool,
        workers: &Arc<PeerWorkerManager>,
        on_claimed: impl FnOnce(bool) -> Result<(), String>,
        on_update: workers::WorkerUpdate,
    ) -> Result<(PeerSpawnProposal, CliWorkerSnapshot), String> {
        if live_policy_epoch == 0 {
            return Err("A live PolicyEpoch is required before approving CLI subagents.".into());
        }
        if !private_cloud_online {
            return Err(
                "Gemini CLI subagents require Normal Web (cloud) with Offline Session off.".into(),
            );
        }
        let claimed = self.spawn_store.update(proposal_id, |p| {
            if p.status != SpawnProposalStatus::Pending {
                return Err("This CLI worker request has already been reviewed.".into());
            }
            if p.payload_sha256 != expected_sha256 || spawn_proposal_digest(p) != expected_sha256 {
                return Err("The CLI worker request changed. Review it again.".into());
            }
            if p.policy_epoch != live_policy_epoch {
                return Err("Security settings changed. Request a fresh CLI subagent.".into());
            }
            let root = Path::new(&p.project_root);
            let canon_root = std::fs::canonicalize(root)
                .map_err(|_| "Approved project folder is no longer available.".to_owned())?;
            let canon_work = std::fs::canonicalize(Path::new(&p.workdir))
                .map_err(|_| "Requested working folder is no longer available.".to_owned())?;
            if !canon_work.starts_with(&canon_root) {
                return Err("Working folder escapes the approved project root.".into());
            }
            if !approved_roots.iter().any(|a| a == &canon_root)
                || canonical_project_key(&canon_root).1 != p.project_slug
                || !self.store.is_project_handoffs_enabled(&p.project_slug)?
            {
                return Err("Peer Bridge is off for this project.".into());
            }
            p.status = SpawnProposalStatus::Approved;
            Ok(())
        })?;
        if let Err(reason) = on_claimed(claimed.worker_id.is_some()) {
            self.spawn_store.update(proposal_id, |p| {
                p.status = SpawnProposalStatus::Rejected;
                p.resolution_note = Some(reason.clone());
                Ok(())
            })?;
            return Err(reason);
        }
        let spec = ValidatedSpawnSpec {
            project_root: PathBuf::from(&claimed.project_root),
            canonical_root: claimed.project_root.clone(),
            project_slug: claimed.project_slug.clone(),
            workdir: PathBuf::from(&claimed.workdir),
            caller_label: claimed.caller_label.clone(),
            runtime: claimed.runtime.clone(),
            title: claimed.title.clone(),
            model: claimed.model.clone(),
            effort: claimed.effort.clone(),
            access_mode: claimed.access_mode,
            isolate_worktree: claimed.isolate_worktree,
            auto_post_to_bus: claimed.auto_post_to_bus,
            notify_caller_peer: claimed.notify_caller_peer.clone(),
            timeout_seconds: claimed.timeout_seconds,
            resume_conversation_id: claimed.resume_conversation_id.clone(),
            json_schema: claimed.json_schema.clone(),
            masked_prompt: claimed.masked_prompt.clone(),
            masked_count: claimed.masked_count,
        };
        let start = match claimed.worker_id {
            Some(id) if id == proposal_id => {
                workers.spawn_reserved_worker(&self.data_dir, spec, id, on_update)
            }
            Some(_) => Err("The original worker could not be identified.".into()),
            None => workers.spawn_worker(&self.data_dir, spec, on_update),
        };
        match start {
            Ok(snap) => {
                let saved = self.spawn_store.update(proposal_id, |p| {
                    p.status = SpawnProposalStatus::Spawned;
                    p.worker_id = Some(snap.worker_id);
                    p.resolution_note = Some(format!("Spawned {} ({}).", snap.runtime, snap.model));
                    Ok(())
                })?;
                Ok((saved, snap))
            }
            Err(err) => {
                let _ = self.spawn_store.update(proposal_id, |p| {
                    p.status = SpawnProposalStatus::Failed;
                    p.resolution_note = Some(err.clone());
                    Ok(())
                });
                Err(err)
            }
        }
    }

    pub fn reject_spawn_proposal(
        &self,
        proposal_id: Uuid,
        reason: Option<String>,
    ) -> Result<PeerSpawnProposal, String> {
        self.spawn_store.update(proposal_id, |p| {
            if p.status != SpawnProposalStatus::Pending {
                return Err(format!(
                    "Spawn proposal '{proposal_id}' is already {:?}.",
                    p.status
                ));
            }
            p.status = SpawnProposalStatus::Rejected;
            p.resolution_note = reason.or_else(|| Some("Declined by owner.".into()));
            Ok(())
        })
    }

    fn deliver_masked_to_peer(
        &self,
        req: OutboundDelivery<'_>,
    ) -> Result<PeerMessageRecord, String> {
        let mut delivery_status = DeliveryStatus::Stored;
        let mut delivery_detail = Some("Stored in local Cloak Peer Bus channel.".to_owned());
        let mut ocs_channel = None;
        let mut ocs_seq = None;

        if !req.to_peer.eq_ignore_ascii_case(NANOCODE_PEER_ID)
            && req.to_peer.parse::<Uuid>().is_err()
        {
            if ocs_adapter::locate_ocs_binary().is_some() {
                match deliver_via_ocs(
                    req.project_root,
                    req.to_peer,
                    req.masked_text,
                    req.notify_when_idle,
                ) {
                    Ok(receipt) => {
                        delivery_status = receipt.status;
                        delivery_detail = Some(receipt.detail);
                        ocs_channel = receipt.ocs_channel;
                        ocs_seq = receipt.ocs_seq;
                    }
                    Err(err) => {
                        delivery_status = DeliveryStatus::Stored;
                        delivery_detail = Some(format!(
                            "Stored in local Cloak Peer Bus channel (ocs wake unavailable: {err})."
                        ));
                    }
                }
            } else {
                delivery_detail = Some(
                    "Stored in local Cloak Peer Bus channel (peer can read via cloak_peer_read MCP tool)."
                        .to_owned(),
                );
            }
        }

        let to_peer = if req.to_peer.eq_ignore_ascii_case(NANOCODE_PEER_ID) {
            NANOCODE_PEER_ID.to_owned()
        } else {
            req.to_peer.to_owned()
        };
        let record = PeerMessageRecord {
            seq: 0,
            created_at: Utc::now(),
            project_root: req.canonical_root.to_owned(),
            project_slug: req.project_slug.to_owned(),
            from_peer: req.from_peer.to_owned(),
            sender_id: req.sender_id,
            to_peer,
            body_masked: req.masked_text.to_owned(),
            masked_count: req.masked_count,
            delivery_status,
            delivery_detail,
            ocs_channel,
            ocs_seq,
            reply_to: req.reply_to,
            proposal_id: req.proposal_id,
            notify_when_idle: req.notify_when_idle,
        };
        self.store.append_message(record)
    }

    /// Dispatches all `cloak_peer_*` MCP tools with an optional host-authenticated app UUID.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_mcp_tool(
        &self,
        tool_name: &str,
        args: &Value,
        caller_label: &str,
        caller_id: Option<Uuid>,
        private_terms: &[String],
        allowed_project_roots: &[PathBuf],
        policy_epoch: u64,
        private_cloud_online: bool,
        workers: Option<&Arc<PeerWorkerManager>>,
        on_worker_update: Option<workers::WorkerUpdate>,
    ) -> Result<(Value, bool), (u16, &'static str, String)> {
        if policy_epoch == 0 {
            return Err((
                409,
                "invalid_policy_epoch",
                "A live PolicyEpoch is required for Peer Bridge tools.".into(),
            ));
        }
        if tool_name == "cloak_peer_usage" {
            let include_models = args
                .get("includeModels")
                .or_else(|| args.get("include_models"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let refresh = args.get("refresh").and_then(Value::as_bool).unwrap_or(true);
            let installed_clis = detect_installed_clis();
            let cached = workers.and_then(|m| m.cached_usage());
            let agy_usage = if !refresh && let Some(prev) = cached {
                prev
            } else if private_cloud_online {
                let report = fetch_agy_usage_and_models(include_models);
                if let Some(m) = workers {
                    m.store_usage(report.clone());
                }
                report
            } else {
                cached.unwrap_or_else(|| {
                    offline_agy_usage_report(Some(
                        "Live quota refresh requires Normal Web (cloud) with Offline Session off."
                            .into(),
                    ))
                })
            };
            let project_linked = resolve_authorized_project_root(args, allowed_project_roots)
                .ok()
                .and_then(|root| {
                    let (_, slug) = canonical_project_key(&root);
                    self.store
                        .find_active_link(&slug, CLI_AGY_LINK_TARGET, policy_epoch, Utc::now())
                        .ok()
                        .flatten()
                })
                .is_some();
            let active_count = workers.map_or(0, |m| m.active_count());
            let prompt = build_astra_gemini_prompt(Some(&agy_usage));
            return Ok((
                json!({
                    "installedClis": installed_clis,
                    "agyUsage": agy_usage,
                    "privateCloudOnline": private_cloud_online,
                    "activeWorkerCount": active_count,
                    "maxConcurrentWorkers": MAX_CONCURRENT_CLI_WORKERS,
                    "projectLinkedForAgy": project_linked,
                    "astraPrompt": prompt,
                }),
                false,
            ));
        }

        let project_root = resolve_authorized_project_root(args, allowed_project_roots)?;
        if !self
            .is_project_enabled(&project_root)
            .map_err(|e| (500, "peer_store_failed", e))?
        {
            return Err((
                403,
                "peer_handoffs_disabled",
                "Peer handoffs are off for this project.".into(),
            ));
        }
        match tool_name {
            "cloak_peer_workers" => {
                let Some(mgr) = workers else {
                    return Err((
                        501,
                        "peer_workers_unavailable",
                        "CLI subagent manager is unavailable in this host.".into(),
                    ));
                };
                let (_, slug) = canonical_project_key(&project_root);
                if let Some(raw_id) = args
                    .get("workerId")
                    .or_else(|| args.get("worker_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let id = Uuid::parse_str(raw_id).map_err(|_| {
                        (
                            400,
                            "invalid_worker_id",
                            "workerId must be a valid UUID.".into(),
                        )
                    })?;
                    let Some(w) = mgr.get_worker(id).filter(|w| w.project_slug == slug) else {
                        return Err((
                            404,
                            "worker_not_found",
                            "CLI worker was not found in this project.".into(),
                        ));
                    };
                    let val = serde_json::to_value(w).unwrap_or_else(|_| json!({}));
                    return Ok((
                        wrap_untrusted_peer_payload("cloak_cli_subagent_worker", val),
                        false,
                    ));
                }
                let list = mgr.list_workers(Some(&slug));
                let active_count = list.iter().filter(|w| w.state.is_active()).count();
                let payload = json!({
                    "projectSlug": slug,
                    "activeCount": active_count,
                    "maxConcurrent": MAX_CONCURRENT_CLI_WORKERS,
                    "workers": list,
                });
                Ok((
                    wrap_untrusted_peer_payload("cloak_cli_subagent_list", payload),
                    false,
                ))
            }
            "cloak_peer_wait" => {
                let Some(mgr) = workers else {
                    return Err((
                        501,
                        "peer_workers_unavailable",
                        "CLI subagent manager is unavailable in this host.".into(),
                    ));
                };
                let (_, slug) = canonical_project_key(&project_root);
                let wait_for = WaitForMode::parse(
                    args.get("waitFor")
                        .or_else(|| args.get("wait_for"))
                        .and_then(Value::as_str),
                )
                .map_err(|m| (400, "invalid_wait_for", m))?;
                let timeout_secs = args
                    .get("timeoutSeconds")
                    .or_else(|| args.get("timeout_seconds"))
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_WAIT_TIMEOUT_SECS)
                    .clamp(1, MAX_WAIT_TIMEOUT_SECS);
                let mut ids = Vec::new();
                if let Some(arr) = args
                    .get("workerIds")
                    .or_else(|| args.get("worker_ids"))
                    .and_then(Value::as_array)
                {
                    for item in arr {
                        let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        let id = Uuid::parse_str(raw).map_err(|_| {
                            (
                                400,
                                "invalid_worker_id",
                                format!("workerIds entry '{raw}' must be a valid UUID."),
                            )
                        })?;
                        ids.push(id);
                    }
                }
                let filter = (!ids.is_empty()).then_some(ids.as_slice());
                let outcome = mgr.wait_for_workers(
                    &slug,
                    filter,
                    wait_for,
                    std::time::Duration::from_secs(timeout_secs),
                );
                let payload = serde_json::to_value(outcome).unwrap_or_else(|_| json!({}));
                Ok((
                    wrap_untrusted_peer_payload("cloak_cli_subagent_wait", payload),
                    false,
                ))
            }
            "cloak_peer_spawn" => {
                if !private_cloud_online {
                    return Err((
                        403,
                        "network_gate_blocked",
                        "Spawning Gemini CLI (`agy`) subagents requires Normal Web (cloud) with Offline Session off."
                            .into(),
                    ));
                }
                let Some(mgr) = workers else {
                    return Err((
                        501,
                        "peer_workers_unavailable",
                        "CLI subagent manager is unavailable in this host.".into(),
                    ));
                };
                let cached = mgr.cached_usage();
                let spec = validate_spawn_request(
                    &project_root,
                    args,
                    caller_label,
                    private_terms,
                    cached.as_ref(),
                )
                .map_err(|m| (400, "invalid_spawn_request", m))?;
                let cb = on_worker_update.unwrap_or_else(|| Arc::new(|_| {}));
                match self
                    .start_or_stage(spec, policy_epoch, mgr, cb, None)
                    .map_err(|m| (409, "peer_spawn_failed", m))?
                {
                    SpawnOutcome::Started(snap) => Ok((
                        json!({
                            "status": "running",
                            "worker": snap,
                            "activeCount": mgr.active_count(),
                            "maxConcurrent": MAX_CONCURRENT_CLI_WORKERS,
                        }),
                        false,
                    )),
                    SpawnOutcome::Staged(saved) => Ok((
                        json!({
                            "status": "staged_for_review",
                            "proposalId": saved.proposal_id,
                            "runtime": saved.runtime,
                            "model": saved.model,
                            "accessMode": saved.access_mode,
                            "maskedCount": saved.masked_count,
                            "message": "Review the request in Agent Home.",
                        }),
                        true,
                    )),
                }
            }
            "cloak_peer_stop" => {
                let Some(mgr) = workers else {
                    return Err((
                        501,
                        "peer_workers_unavailable",
                        "CLI subagent manager is unavailable in this host.".into(),
                    ));
                };
                let (_, slug) = canonical_project_key(&project_root);
                let stop_all = args
                    .get("stopAll")
                    .or_else(|| args.get("stop_all"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if stop_all {
                    let stopped =
                        mgr.stop_project_workers(&slug, "Stopped via cloak_peer_stop MCP tool.");
                    if stopped > 0
                        && let Some(ref cb) = on_worker_update
                    {
                        cb(&format!("Stopped {stopped} active Gemini subagent(s)."));
                    }
                    return Ok((
                        json!({
                            "status": "stopping_all",
                            "stoppedCount": stopped,
                            "projectSlug": slug,
                        }),
                        false,
                    ));
                }
                let raw_id = args
                    .get("workerId")
                    .or_else(|| args.get("worker_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if raw_id.is_empty() {
                    return Err((
                        400,
                        "worker_id_required",
                        "Pass workerId or set stopAll: true.".into(),
                    ));
                }
                let id = Uuid::parse_str(raw_id).map_err(|_| {
                    (
                        400,
                        "invalid_worker_id",
                        "workerId must be a valid UUID.".into(),
                    )
                })?;
                if !mgr.get_worker(id).is_some_and(|w| w.project_slug == slug) {
                    return Err((
                        404,
                        "worker_not_found",
                        "CLI worker was not found in this project.".into(),
                    ));
                }
                let snap = mgr
                    .stop_worker(id, "Stopped via cloak_peer_stop MCP tool.")
                    .map_err(|m| (404, "worker_not_found", m))?;
                if let Some(ref cb) = on_worker_update {
                    cb(&format!("Stopped Gemini subagent ({}).", snap.model));
                }
                Ok((
                    json!({
                        "status": "stopping",
                        "worker": snap,
                    }),
                    false,
                ))
            }
            "cloak_peer_list" => {
                let val = self
                    .list_peers_for_project(&project_root, policy_epoch)
                    .map_err(|m| (500, "peer_list_failed", m))?;
                Ok((val, false))
            }
            "cloak_peer_peek" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if target.is_empty() {
                    return Err((400, "invalid_target", "target is required.".into()));
                }
                let turns = args
                    .get("turns")
                    .and_then(Value::as_u64)
                    .unwrap_or(3)
                    .clamp(1, 10) as u8;
                let val = self
                    .peek_peer(&project_root, target, turns)
                    .map_err(|m| (400, "peer_peek_failed", m))?;
                Ok((val, false))
            }
            "cloak_peer_read" => {
                let reader =
                    caller_id.map_or_else(|| format!("peer:{caller_label}"), |id| id.to_string());
                let since = args.get("since").and_then(Value::as_u64);
                let peek = args.get("peek").and_then(Value::as_bool).unwrap_or(false);
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(20)
                    .clamp(1, 100) as usize;
                let val = self
                    .read_channel(&project_root, &reader, since, peek, limit)
                    .map_err(|m| (500, "peer_read_failed", m))?;
                Ok((val, false))
            }
            "cloak_peer_send" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(NANOCODE_PEER_ID);
                let message = args.get("message").and_then(Value::as_str).unwrap_or("");
                let reply_to = parse_reply_to(args);
                let notify_when_idle = args
                    .get("notifyWhenIdle")
                    .or_else(|| args.get("notify_when_idle"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let sanitized = sanitize_outbound_message(message, private_terms)
                    .map_err(|e| (400, "peer_message_blocked", e.to_string()))?;
                let (canonical_root, slug) = canonical_project_key(&project_root);

                // Inbound delegation to Cloak Nanocode writes directly to the project's local channel.
                if target.eq_ignore_ascii_case(NANOCODE_PEER_ID) {
                    let record = self
                        .deliver_masked_to_peer(OutboundDelivery {
                            project_root: &project_root,
                            canonical_root: &canonical_root,
                            project_slug: &slug,
                            from_peer: caller_label,
                            sender_id: caller_id,
                            to_peer: NANOCODE_PEER_ID,
                            masked_text: &sanitized.masked_text,
                            masked_count: sanitized.masked_count,
                            notify_when_idle,
                            reply_to,
                            proposal_id: None,
                        })
                        .map_err(|m| (500, "peer_store_failed", m))?;
                    return Ok((
                        json!({
                            "status": "stored_for_nanocode",
                            "channel": slug,
                            "seq": record.seq,
                            "deliveryStatus": record.delivery_status,
                            "maskedCount": record.masked_count,
                            "replyTo": record.reply_to,
                            "senderId": record.sender_id,
                        }),
                        false,
                    ));
                }

                // Targeting another external harness stages a 1-click Agent Home proposal (never wakes silently).
                let digest = payload_digest(&slug, target, &sanitized.masked_text);
                let proposal = PeerHandoffProposal {
                    delegated: false,
                    proposal_id: Uuid::new_v4(),
                    created_at: Utc::now(),
                    project_root: canonical_root,
                    project_slug: slug,
                    from_peer: caller_label.to_owned(),
                    sender_id: caller_id,
                    to_peer: target.to_owned(),
                    masked_text: sanitized.masked_text,
                    masked_count: sanitized.masked_count,
                    payload_sha256: digest,
                    policy_epoch,
                    reply_to,
                    notify_when_idle,
                    status: ProposalStatus::Pending,
                    channel_seq: None,
                    delivery_status: Some(DeliveryStatus::Staged),
                    resolution_note: None,
                };
                let saved = self
                    .store
                    .stage_proposal(proposal)
                    .map_err(|m| (500, "peer_stage_failed", m))?;
                if notify_when_idle {
                    let _ = subscribe_notify_when_idle(&project_root, target);
                }
                Ok((
                    json!({
                        "status": "staged_for_review",
                        "proposalId": saved.proposal_id,
                        "target": saved.to_peer,
                        "maskedCount": saved.masked_count,
                        "replyTo": saved.reply_to,
                        "senderId": saved.sender_id,
                        "message": "External peer handoff staged in Cloak Agent Home for owner approval.",
                    }),
                    true,
                ))
            }
            other => Err((
                404,
                "unknown_peer_tool",
                format!("Unknown Peer Bridge MCP tool '{other}'."),
            )),
        }
    }
}

fn parse_reply_to(args: &Value) -> Option<u64> {
    args.get("replyTo")
        .or_else(|| args.get("reply_to"))
        .and_then(Value::as_u64)
        .filter(|&seq| seq > 0)
}

fn resolve_authorized_project_root(
    args: &Value,
    allowed_project_roots: &[PathBuf],
) -> Result<PathBuf, (u16, &'static str, String)> {
    let requested = args
        .get("projectPath")
        .or_else(|| args.get("project_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(raw) = requested else {
        return match allowed_project_roots {
            [root] => Ok(root.clone()),
            _ => Err((
                400,
                "project_required",
                "Choose one approved project folder.".into(),
            )),
        };
    };
    let req_path = PathBuf::from(raw);
    let canon_req = std::fs::canonicalize(&req_path).unwrap_or(req_path);
    if allowed_project_roots.is_empty() {
        return Err((
            403,
            "project_not_approved",
            "No approved Cloak project folders are configured. Add your project folder in Cloak first."
                .into(),
        ));
    }
    for allowed in allowed_project_roots {
        let canon_allowed = std::fs::canonicalize(allowed).unwrap_or_else(|_| allowed.clone());
        if canon_req == canon_allowed || canon_req.starts_with(&canon_allowed) {
            return Ok(canon_allowed);
        }
    }
    Err((
        403,
        "project_not_approved",
        "Requested `projectPath` is outside your approved Cloak project folders.".into(),
    ))
}

/// Convenience helper for listing live project peers (used by desktop service & CLI).
pub fn discover_project_peers(project_root: &Path) -> Result<(bool, Vec<PeerSession>), String> {
    list_project_peers(project_root)
}
