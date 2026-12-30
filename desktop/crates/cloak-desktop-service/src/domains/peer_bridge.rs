//! Thin host-service adapter for the optional `packs/peer-bridge` pack.
//!
//! Keeps `DesktopService` and `DesktopContextBackend` compilable with zero peer-bridge
//! dependencies when `--no-default-features` omits `pack-peer-bridge`.

use std::path::{Path, PathBuf};
#[cfg(feature = "pack-peer-bridge")]
use std::sync::Arc;
use std::sync::{Mutex, Weak};

use cloak_agent_client::{PeerToolHandler, PeerToolOutcome};
use cloak_core::DomainMcpCallContext;
use cloak_core::agent_home::PolicySnapshot;
#[cfg(feature = "pack-peer-bridge")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-peer-bridge")]
use cloak_pack_peer_bridge::channel::{DeliveryStatus, ProposalStatus};
#[cfg(feature = "pack-peer-bridge")]
use cloak_pack_peer_bridge::cli_usage::{
    CLI_AGY_ID, CLI_AGY_LINK_TARGET, build_astra_gemini_prompt, fetch_agy_usage_and_models,
    locate_cli_binary, recommend_gemini_tiers,
};
#[cfg(feature = "pack-peer-bridge")]
use cloak_pack_peer_bridge::workers::{
    CliWorkerState, MAX_CONCURRENT_CLI_WORKERS, PeerWorkerManager, SpawnProposalStatus,
};
use serde_json::Value;
use uuid::Uuid;

#[cfg(feature = "pack-peer-bridge")]
use crate::domains::types::{ServiceEvent, ServiceEventKind};
use crate::service::ServiceInner;
#[cfg(feature = "pack-peer-bridge")]
use crate::service::{broadcast_event, wire_to_profile};

#[cfg(feature = "pack-peer-bridge")]
const MAX_PEER_SUMMARY_ITEMS: usize = 20;
#[cfg(feature = "pack-peer-bridge")]
const MAX_PEER_PROJECTS: usize = 12;
#[cfg(feature = "pack-peer-bridge")]
const MAX_SPAWN_SUMMARY_ITEMS: usize = 12;
#[cfg(feature = "pack-peer-bridge")]
const MAX_WORKER_SUMMARY_ITEMS: usize = 12;

/// Sanitized read-only status for a Peer Bridge handoff (ordered by review priority).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeerHandoffStatus {
    Pending,
    Stale,
    Unknown,
    Held,
    Woken,
    Stored,
    Rejected,
}

/// Sanitized read-only status for a staged CLI subagent spawn proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeerSpawnStatus {
    Pending,
    Stale,
    Spawned,
    Failed,
    Rejected,
}

/// Sanitized project opt-in row for Agent Home Peer Bridge controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerProjectOptIn {
    pub project_root: PathBuf,
    pub project_name: String,
    pub enabled: bool,
    pub cli_agy_linked: bool,
    pub cli_agy_link_id: Option<Uuid>,
    pub cli_agy_expires_label: Option<String>,
}

/// Bounded, sanitized read-only Peer Bridge handoff item (omits contents, keys, paths, commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerHandoffSummary {
    pub proposal_id: Uuid,
    pub delegated_to: Option<Uuid>,
    pub project_name: String,
    pub project_enabled: bool,
    pub peer_route: String,
    pub status: PeerHandoffStatus,
    pub masked_count: usize,
    pub payload_sha256: String,
    pub policy_epoch: u64,
}

/// Bounded, sanitized read-only CLI subagent spawn proposal item (never exposes raw prompt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSpawnProposalSummary {
    pub proposal_id: Uuid,
    pub project_name: String,
    pub project_enabled: bool,
    pub caller_label: String,
    pub runtime: String,
    pub title: String,
    pub model: String,
    pub access_label: String,
    pub isolated_worktree: bool,
    pub status: PeerSpawnStatus,
    pub masked_count: usize,
    pub payload_sha256: String,
    pub policy_epoch: u64,
}

/// Bounded, sanitized read-only live/recent CLI subagent worker row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerCliWorkerSummary {
    pub worker_id: Uuid,
    pub runtime: String,
    pub title: String,
    pub model: String,
    pub access_label: String,
    pub project_name: String,
    pub caller_label: String,
    pub state_label: String,
    pub active: bool,
    pub quota_exhausted: bool,
    pub active_step: Option<String>,
    pub elapsed_secs: u64,
    pub total_tokens: u64,
    pub error_summary: Option<String>,
    pub isolated_worktree: bool,
    pub worktree_changed_files: usize,
    pub worktree_status_label: Option<String>,
    pub worktree_can_apply: bool,
    pub worktree_can_discard: bool,
    pub worktree_diff_stat: Option<String>,
    pub bus_seq: Option<u64>,
}

/// Bounded, sanitized read-only Peer Bridge summary for Agent Home.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerBridgeSummary {
    pub total_count: usize,
    pub items: Vec<PeerHandoffSummary>,
    pub projects: Vec<PeerProjectOptIn>,
    pub agy_installed: bool,
    pub agy_weekly_pct: Option<u8>,
    pub agy_five_hour_pct: Option<u8>,
    pub agy_tier_deep: String,
    pub agy_tier_standard: String,
    pub agy_tier_fast: String,
    pub agy_advisory: String,
    pub agy_quota_error: Option<String>,
    pub astra_gemini_prompt: String,
    pub active_worker_count: usize,
    pub max_concurrent_workers: usize,
    pub spawn_proposals: Vec<PeerSpawnProposalSummary>,
    pub workers: Vec<PeerCliWorkerSummary>,
    pub read_error: Option<String>,
}

#[cfg(feature = "pack-peer-bridge")]
fn clean_label(raw: &str, max: usize, fallback: &'static str) -> String {
    let s: String = raw
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect();
    if s.trim().is_empty() {
        fallback.into()
    } else {
        s.trim().into()
    }
}

/// Pure helper returning the copyable Astra -> Gemini (`agy`) delegation prompt.
pub fn default_astra_gemini_prompt() -> String {
    #[cfg(feature = "pack-peer-bridge")]
    {
        build_astra_gemini_prompt(None)
    }
    #[cfg(not(feature = "pack-peer-bridge"))]
    {
        String::new()
    }
}

/// Agent Home and connected apps use the same currently approved project folders.
pub(super) fn project_roots(g: &ServiceInner) -> Vec<PathBuf> {
    let mut roots = std::collections::BTreeSet::new();
    if let Some(gateway) = g.door_gateway.get() {
        for project in gateway.door_state.config().project_profiles {
            roots.extend(
                project
                    .approved_folders
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from),
            );
        }
    }
    roots.extend(
        g.workspace_agent
            .grants
            .values()
            .filter(|g| !g.revoked)
            .map(|g| g.root_path.clone()),
    );
    roots.into_iter().collect()
}

/// Single authoritative live `PolicyEpoch` reader shared across Nanocode, MCP, and Agent Home.
#[cfg(feature = "pack-peer-bridge")]
pub(super) fn with_live_policy<T>(
    inner: &Weak<Mutex<ServiceInner>>,
    read: impl FnOnce(&ServiceInner) -> T,
) -> Result<T, (u16, &'static str, String)> {
    let Some(arc) = inner.upgrade() else {
        return Err((
            503,
            "service_unavailable",
            "Cloak desktop service is unavailable.".into(),
        ));
    };
    let g = arc.lock().unwrap_or_else(|e| e.into_inner());
    if g.meta.locked {
        return Err((
            423,
            "cloak_locked",
            "Unlock Cloak before using Peer Bridge tools.".into(),
        ));
    }
    if g.meta.policy_epoch == 0 {
        return Err((
            409,
            "invalid_policy_epoch",
            "A live PolicyEpoch is required for Peer Bridge tools.".into(),
        ));
    }
    Ok(read(&g))
}

#[cfg(feature = "pack-peer-bridge")]
pub(super) fn make_worker_update_cb(
    inner_weak: Weak<Mutex<ServiceInner>>,
) -> Arc<dyn Fn(&str) + Send + Sync> {
    Arc::new(move |announcement: &str| {
        if let Some(arc) = inner_weak.upgrade()
            && let Ok(mut g) = arc.lock()
            && !g.meta.locked
        {
            let event = ServiceEvent {
                seq: g.ledger.last_audit_seq().unwrap_or(0),
                service_generation: g.meta.service_generation,
                kind: ServiceEventKind::AgentHomeUpdated {
                    announcement: announcement.to_owned(),
                },
            };
            broadcast_event(&mut g, event);
        }
    })
}

pub(super) fn private_terms(dir: &Path) -> Vec<String> {
    let cfg = cloak_core::CloakConfig::load_or_default(&dir.join("config.json"));
    let mut terms =
        cloak_core::PrivacyShieldPolicy::parse_private_terms(&cfg.effective_private_words(None));
    for p in &cfg.project_profiles {
        for term in cloak_core::PrivacyShieldPolicy::parse_private_terms(&p.private_terms) {
            if !terms.iter().any(|x| x.eq_ignore_ascii_case(&term)) {
                terms.push(term);
            }
        }
    }
    terms
}

/// Checks whether Nanocode Peer Handoffs are explicitly enabled for `project_root`.
pub(crate) fn is_project_handoffs_enabled(data_dir: &Path, project_root: &Path) -> bool {
    #[cfg(feature = "pack-peer-bridge")]
    {
        cloak_pack_peer_bridge::PeerBridge::open(data_dir)
            .is_project_enabled(project_root)
            .unwrap_or(false)
    }
    #[cfg(not(feature = "pack-peer-bridge"))]
    {
        let _ = (data_dir, project_root);
        false
    }
}

/// Host-side `PeerToolHandler` attached to confined Nanocode sessions when Peer Handoffs are enabled.
pub(crate) struct DesktopPeerToolHandler {
    data_dir: PathBuf,
    private_terms: Vec<String>,
    inner_weak: Weak<Mutex<ServiceInner>>,
}

impl DesktopPeerToolHandler {
    pub(crate) fn new(
        data_dir: PathBuf,
        private_terms: Vec<String>,
        inner_weak: Weak<Mutex<ServiceInner>>,
    ) -> Self {
        Self {
            data_dir,
            private_terms,
            inner_weak,
        }
    }
}

impl PeerToolHandler for DesktopPeerToolHandler {
    fn execute_peer_tool(
        &self,
        project_root: &Path,
        tool_name: &str,
        arguments: &Value,
        policy: &PolicySnapshot,
    ) -> Result<PeerToolOutcome, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let live_epoch = with_live_policy(&self.inner_weak, |g| g.meta.policy_epoch)
                .map_err(|(_, _, m)| m)?;
            if policy.policy_epoch != live_epoch {
                return Err(
                    "Security posture changed during this run; retry after refreshing.".into(),
                );
            }
            let bridge = cloak_pack_peer_bridge::PeerBridge::open(&self.data_dir);
            if !bridge.is_project_enabled(project_root)? {
                return Err("Peer handoffs are disabled for this project.".into());
            }
            let out = bridge.dispatch_nanocode_tool(
                project_root,
                tool_name,
                arguments,
                &self.private_terms,
                live_epoch,
            )?;
            if out.staged_proposal
                && let Some(arc) = self.inner_weak.upgrade()
                && let Ok(mut g) = arc.lock()
            {
                let event = ServiceEvent {
                    seq: g.ledger.last_audit_seq().unwrap_or(0),
                    service_generation: g.meta.service_generation,
                    kind: ServiceEventKind::AgentHomeUpdated {
                        announcement: out.summary.clone(),
                    },
                };
                broadcast_event(&mut g, event);
            }
            Ok(PeerToolOutcome {
                output_json: out.output_json,
                summary: out.summary,
                proposal_id: out.proposal_id.filter(|_| out.staged_proposal),
            })
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = (
                project_root,
                tool_name,
                arguments,
                policy,
                &self.data_dir,
                &self.private_terms,
                &self.inner_weak,
            );
            Err("Cloak Peer Bridge pack is not enabled in this build.".into())
        }
    }
}

/// Dispatches `cloak_peer_*` MCP tools from `DesktopContextBackend`.
pub(crate) fn dispatch_peer_mcp_tool(
    app_id: Uuid,
    data_dir: &Path,
    inner_weak: &Weak<Mutex<ServiceInner>>,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<(Value, bool), (u16, &'static str, String)> {
    #[cfg(feature = "pack-peer-bridge")]
    {
        let (live_epoch, allowed_roots, live_profile, live_offline, workers) =
            with_live_policy(inner_weak, |g| {
                let offline = g.meta.offline_session_enforced;
                let profile = if offline {
                    SecurityProfile::LocalOnly
                } else {
                    wire_to_profile(&g.meta.security_profile)
                };
                (
                    g.meta.policy_epoch,
                    project_roots(g),
                    profile,
                    offline,
                    Arc::clone(&g.peer_workers),
                )
            })?;
        let private_cloud_online = !live_offline
            && !ctx.offline_session_enforced
            && live_profile == SecurityProfile::PrivateCloud
            && ctx.security_profile == Some(SecurityProfile::PrivateCloud);
        let caller = ctx.caller_label.as_deref().unwrap_or("external-mcp");
        let on_update = make_worker_update_cb(inner_weak.clone());
        let result = cloak_pack_peer_bridge::PeerBridge::open(data_dir).dispatch_mcp_tool(
            name,
            args,
            caller,
            (!app_id.is_nil() && !ctx.is_remote).then_some(app_id),
            &ctx.private_terms,
            &allowed_roots,
            live_epoch,
            private_cloud_online,
            Some(&workers),
            Some(on_update),
        )?;
        if name == "cloak_peer_send"
            && !app_id.is_nil()
            && !ctx.is_remote
            && result.0["replyTo"].is_u64()
        {
            super::nanocode::delegation::reply_received(inner_weak, data_dir, app_id, &result.0);
        }
        Ok(result)
    }
    #[cfg(not(feature = "pack-peer-bridge"))]
    {
        let _ = (app_id, data_dir, inner_weak, args, ctx);
        Err((
            501,
            "peer_bridge_unavailable",
            format!("Cloak Peer Bridge pack is disabled; '{name}' is unavailable."),
        ))
    }
}

#[cfg(feature = "pack-peer-bridge")]
pub(super) fn refresh_agy_usage(
    workers: &Arc<PeerWorkerManager>,
    private_cloud_online: bool,
) -> Result<String, String> {
    if !private_cloud_online {
        return Err(
            "Refreshing live Gemini quota requires Normal Web (cloud) with Offline Session off."
                .into(),
        );
    }
    let report = fetch_agy_usage_and_models(true);
    let msg = if !report.installed {
        "Antigravity CLI (`agy`) was not found on this device.".into()
    } else if let Some(ref err) = report.error {
        format!("Quota check finished with notice: {err}")
    } else {
        format!(
            "Refreshed Gemini CLI quota (Weekly {}% · 5h {}%).",
            report
                .gemini_weekly_pct
                .map_or_else(|| "?".into(), |p| p.to_string()),
            report
                .gemini_five_hour_pct
                .map_or_else(|| "?".into(), |p| p.to_string()),
        )
    };
    workers.store_usage(report);
    Ok(msg)
}

#[cfg(feature = "pack-peer-bridge")]
fn remaining_link_label(
    expires_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let mins = (expires_at - now).num_minutes().max(1);
    if mins >= 60 {
        format!("{}h {}m left", mins / 60, mins % 60)
    } else {
        format!("{mins}m left")
    }
}

#[cfg(feature = "pack-peer-bridge")]
pub(super) fn summarize_live_workers(
    workers: &Arc<PeerWorkerManager>,
) -> (usize, Vec<PeerCliWorkerSummary>) {
    let live_workers = workers.list_workers(None);
    let active_count = live_workers.iter().filter(|w| w.state.is_active()).count();
    let summaries = live_workers
        .into_iter()
        .enumerate()
        .filter_map(|(i, w)| (i < MAX_WORKER_SUMMARY_ITEMS || w.reviewable()).then_some(w))
        .map(|w| {
            let can_apply = w.reviewable();
            let can_discard = can_apply;
            PeerCliWorkerSummary {
                worker_id: w.worker_id,
                runtime: w.runtime,
                title: clean_label(&w.title, 56, "CLI subagent"),
                model: clean_label(&w.model, 48, "gemini"),
                access_label: w.access_mode.label().to_owned(),
                project_name: clean_label(&w.project_name, 32, "project"),
                caller_label: clean_label(&w.caller_label, 24, "agent"),
                state_label: w.state.label().to_owned(),
                active: w.state.is_active(),
                quota_exhausted: w.state == CliWorkerState::QuotaExhausted,
                active_step: w.active_step.map(|s| clean_label(&s, 36, "Working")),
                elapsed_secs: w.elapsed_secs,
                total_tokens: w.usage.total_tokens,
                error_summary: w.error_summary.map(|s| clean_label(&s, 140, "Error")),
                isolated_worktree: w.isolated_worktree,
                worktree_changed_files: w.worktree_changed_files,
                worktree_status_label: w.worktree_status.map(|st| st.label().to_owned()),
                worktree_can_apply: can_apply,
                worktree_can_discard: can_discard,
                worktree_diff_stat: w.worktree_diff_stat.map(|s| s.chars().take(480).collect()),
                bus_seq: w.bus_seq,
            }
        })
        .collect();
    (active_count, summaries)
}

#[cfg(feature = "pack-peer-bridge")]
pub(super) fn handoff_summary(
    dir: &Path,
    live_epoch: u64,
    known_projects: &[PathBuf],
    epoch_error: Option<&str>,
    workers: &Arc<PeerWorkerManager>,
) -> PeerBridgeSummary {
    let mut out = PeerBridgeSummary {
        agy_installed: locate_cli_binary(CLI_AGY_ID).is_some(),
        max_concurrent_workers: MAX_CONCURRENT_CLI_WORKERS,
        ..PeerBridgeSummary::default()
    };
    let cached = workers.cached_usage();
    let tiers = cached
        .as_ref()
        .map(|r| r.recommended_tiers.clone())
        .unwrap_or_else(|| recommend_gemini_tiers(None, None, &[]));
    if let Some(ref r) = cached {
        out.agy_weekly_pct = r.gemini_weekly_pct;
        out.agy_five_hour_pct = r.gemini_five_hour_pct;
        out.agy_quota_error = r.error.clone();
    }
    out.agy_tier_deep = tiers.deep;
    out.agy_tier_standard = tiers.standard;
    out.agy_tier_fast = tiers.fast;
    out.agy_advisory = tiers.advisory;
    out.astra_gemini_prompt = build_astra_gemini_prompt(cached.as_ref());

    let (active_count, summaries) = summarize_live_workers(workers);
    out.active_worker_count = active_count;
    out.workers = summaries;

    if let Some(err) = epoch_error {
        out.read_error = Some(err.to_owned());
        return out;
    }
    let bridge = cloak_pack_peer_bridge::PeerBridge::open(dir);
    let Ok(raw) = bridge.store().list_proposals(None) else {
        out.read_error = Some("Could not read saved Peer Bridge handoffs.".into());
        return out;
    };
    let Ok(opt_ins) = bridge.store().project_opt_ins() else {
        out.read_error = Some("Could not read saved Peer Bridge project opt-ins.".into());
        return out;
    };
    let links = bridge.store().list_links(None).unwrap_or_default();
    let now = chrono::Utc::now();

    let mut projects = std::collections::BTreeMap::new();
    for (root, granted) in known_projects
        .iter()
        .map(|r| (r.as_path(), true))
        .chain(raw.iter().map(|p| (Path::new(&p.project_root), false)))
    {
        if root.as_os_str().is_empty() {
            continue;
        }
        let (canon, slug) = cloak_pack_peer_bridge::channel::canonical_project_key(root);
        let enabled = opt_ins.get(&slug).copied().unwrap_or(false);
        if projects.contains_key(&slug) || (!granted && !enabled) {
            continue;
        }
        projects.insert(slug.clone(), granted && enabled);
        let active_cli_link = if live_epoch > 0 && granted && enabled {
            links.iter().find(|l| {
                l.project_slug == slug
                    && l.peer_target == CLI_AGY_LINK_TARGET
                    && l.auto_send_masked
                    && l.policy_epoch == live_epoch
                    && l.expires_at > now
            })
        } else {
            None
        };
        let project_name = clean_label(
            Path::new(&canon)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(""),
            32,
            "project",
        );
        if out.projects.len() < MAX_PEER_PROJECTS {
            out.projects.push(PeerProjectOptIn {
                project_root: PathBuf::from(canon),
                project_name,
                enabled,
                cli_agy_linked: active_cli_link.is_some(),
                cli_agy_link_id: active_cli_link.map(|l| l.link_id),
                cli_agy_expires_label: active_cli_link
                    .map(|l| remaining_link_label(l.expires_at, now)),
            });
        }
    }
    out.projects.sort_by(|a, b| {
        a.project_name
            .cmp(&b.project_name)
            .then(a.project_root.cmp(&b.project_root))
    });

    let mut rows: Vec<_> = raw
        .into_iter()
        .map(|p| {
            let st = match (p.status, p.delivery_status) {
                (ProposalStatus::Pending, _) if live_epoch == 0 || p.policy_epoch != live_epoch => {
                    PeerHandoffStatus::Stale
                }
                (ProposalStatus::Pending, _) => PeerHandoffStatus::Pending,
                (ProposalStatus::Rejected, _) => PeerHandoffStatus::Rejected,
                (_, Some(DeliveryStatus::Woken)) => PeerHandoffStatus::Woken,
                (_, Some(DeliveryStatus::Stored)) => PeerHandoffStatus::Stored,
                (_, Some(DeliveryStatus::Held)) => PeerHandoffStatus::Held,
                _ => PeerHandoffStatus::Unknown,
            };
            (st, p)
        })
        .collect();
    rows.sort_by_key(|(st, p)| (*st, std::cmp::Reverse(p.created_at), p.proposal_id));
    out.total_count = rows.len();
    for (status, p) in rows.into_iter().take(MAX_PEER_SUMMARY_ITEMS) {
        let root = Path::new(&p.project_root);
        let project_enabled = projects.get(&p.project_slug).copied().unwrap_or(false);
        let base = root.file_name().and_then(|s| s.to_str()).unwrap_or("");
        out.items.push(PeerHandoffSummary {
            proposal_id: p.proposal_id,
            delegated_to: if p.delegated {
                p.to_peer.parse().ok()
            } else {
                None
            },
            project_name: clean_label(base, 32, "project"),
            project_enabled,
            peer_route: format!(
                "{} -> {}",
                clean_label(&p.from_peer, 24, "peer"),
                clean_label(&p.to_peer, 24, "peer")
            ),
            status,
            masked_count: p.masked_count,
            payload_sha256: p.payload_sha256,
            policy_epoch: p.policy_epoch,
        });
    }

    if let Ok(raw_spawns) = bridge.spawn_store().list() {
        let mut srows: Vec<_> = raw_spawns
            .into_iter()
            .map(|p| {
                let st = match p.status {
                    SpawnProposalStatus::Pending
                        if live_epoch == 0 || p.policy_epoch != live_epoch =>
                    {
                        PeerSpawnStatus::Stale
                    }
                    SpawnProposalStatus::Pending => PeerSpawnStatus::Pending,
                    SpawnProposalStatus::Approved | SpawnProposalStatus::Spawned => {
                        PeerSpawnStatus::Spawned
                    }
                    SpawnProposalStatus::Failed => PeerSpawnStatus::Failed,
                    SpawnProposalStatus::Rejected => PeerSpawnStatus::Rejected,
                };
                (st, p)
            })
            .collect();
        srows.sort_by_key(|(st, p)| (*st, std::cmp::Reverse(p.created_at), p.proposal_id));
        for (status, p) in srows.into_iter().take(MAX_SPAWN_SUMMARY_ITEMS) {
            let root = Path::new(&p.project_root);
            let project_enabled = projects.get(&p.project_slug).copied().unwrap_or(false);
            let base = root.file_name().and_then(|s| s.to_str()).unwrap_or("");
            out.spawn_proposals.push(PeerSpawnProposalSummary {
                proposal_id: p.proposal_id,
                project_name: clean_label(base, 32, "project"),
                project_enabled,
                caller_label: clean_label(&p.caller_label, 24, "agent"),
                runtime: clean_label(&p.runtime, 16, "agy"),
                title: clean_label(&p.title, 56, "CLI subagent"),
                model: clean_label(&p.model, 48, "gemini"),
                access_label: p.access_mode.label().to_owned(),
                isolated_worktree: p.isolate_worktree,
                status,
                masked_count: p.masked_count,
                payload_sha256: p.payload_sha256,
                policy_epoch: p.policy_epoch,
            });
        }
    }

    out
}

#[cfg(not(feature = "pack-peer-bridge"))]
pub(super) fn handoff_summary(
    dir: &Path,
    live_epoch: u64,
    known_projects: &[PathBuf],
    epoch_error: Option<&str>,
) -> PeerBridgeSummary {
    let _ = (dir, live_epoch, known_projects, epoch_error);
    PeerBridgeSummary::default()
}
