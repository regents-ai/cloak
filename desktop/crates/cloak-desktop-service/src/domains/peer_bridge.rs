//! Thin host-service adapter for the optional `packs/peer-bridge` pack.
//!
//! Keeps `DesktopService` and `DesktopContextBackend` compilable with zero peer-bridge
//! dependencies when `--no-default-features` omits `pack-peer-bridge`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Weak};

use cloak_agent_client::{PeerToolHandler, PeerToolOutcome};
use cloak_core::DomainMcpCallContext;
use cloak_core::agent_home::PolicySnapshot;
#[cfg(feature = "pack-peer-bridge")]
use cloak_pack_peer_bridge::channel::{DeliveryStatus, ProposalStatus};
use serde_json::Value;
use uuid::Uuid;

#[cfg(feature = "pack-peer-bridge")]
use crate::domains::types::{ServiceEvent, ServiceEventKind};
use crate::service::ServiceInner;
#[cfg(feature = "pack-peer-bridge")]
use crate::service::broadcast_event;

#[cfg(feature = "pack-peer-bridge")]
const MAX_PEER_SUMMARY_ITEMS: usize = 20;
#[cfg(feature = "pack-peer-bridge")]
const MAX_PEER_PROJECTS: usize = 12;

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

/// Sanitized project opt-in row for Agent Home Peer Bridge controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerProjectOptIn {
    pub project_root: PathBuf,
    pub project_name: String,
    pub enabled: bool,
}

/// Bounded, sanitized read-only Peer Bridge handoff item (omits contents, keys, paths, commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerHandoffSummary {
    pub proposal_id: Uuid,
    pub project_name: String,
    pub project_enabled: bool,
    pub peer_route: String,
    pub status: PeerHandoffStatus,
    pub masked_count: usize,
    pub payload_sha256: String,
    pub policy_epoch: u64,
}

/// Bounded, sanitized read-only Peer Bridge summary for Agent Home.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerBridgeSummary {
    pub total_count: usize,
    pub items: Vec<PeerHandoffSummary>,
    pub projects: Vec<PeerProjectOptIn>,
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
                staged_proposal: out.staged_proposal,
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
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
    allowed_project_roots: &[PathBuf],
    live_policy_epoch: u64,
) -> Result<(Value, bool), (u16, &'static str, String)> {
    #[cfg(feature = "pack-peer-bridge")]
    {
        let caller = ctx.caller_label.as_deref().unwrap_or("external-mcp");
        cloak_pack_peer_bridge::PeerBridge::open(data_dir).dispatch_mcp_tool(
            name,
            args,
            caller,
            &ctx.private_terms,
            allowed_project_roots,
            live_policy_epoch,
        )
    }
    #[cfg(not(feature = "pack-peer-bridge"))]
    {
        let _ = (
            data_dir,
            args,
            ctx,
            allowed_project_roots,
            live_policy_epoch,
        );
        Err((
            501,
            "peer_bridge_unavailable",
            format!("Cloak Peer Bridge pack is disabled; '{name}' is unavailable."),
        ))
    }
}

pub(super) fn handoff_summary(
    dir: &Path,
    live_epoch: u64,
    known_projects: &[PathBuf],
    epoch_error: Option<&str>,
) -> PeerBridgeSummary {
    #[cfg(feature = "pack-peer-bridge")]
    {
        let mut out = PeerBridgeSummary::default();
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
            // Current grants come first. A historic opt-in may only be turned off.
            if projects.contains_key(&slug) || (!granted && !enabled) {
                continue;
            }
            projects.insert(slug, granted && enabled);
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
                    (ProposalStatus::Pending, _)
                        if live_epoch == 0 || p.policy_epoch != live_epoch =>
                    {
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
        out
    }
    #[cfg(not(feature = "pack-peer-bridge"))]
    {
        let _ = (dir, live_epoch, known_projects, epoch_error);
        PeerBridgeSummary::default()
    }
}
