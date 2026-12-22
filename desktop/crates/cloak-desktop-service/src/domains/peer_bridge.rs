//! Thin host-service adapter for the optional `packs/peer-bridge` pack.
//!
//! Keeps `DesktopService` and `DesktopContextBackend` compilable with zero peer-bridge
//! dependencies when `--no-default-features` omits `pack-peer-bridge`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Weak};

#[cfg(feature = "pack-peer-bridge")]
use chrono::Utc;
use cloak_agent_client::{PeerToolHandler, PeerToolOutcome};
use cloak_core::DomainMcpCallContext;
#[cfg(feature = "pack-peer-bridge")]
use cloak_core::agent_home::PolicyEpochStore;
use cloak_core::agent_home::PolicySnapshot;
use serde_json::Value;
use uuid::Uuid;

#[cfg(feature = "pack-peer-bridge")]
use crate::domains::types::{ServiceEvent, ServiceEventKind};
#[cfg(feature = "pack-peer-bridge")]
use crate::service::broadcast_event;
use crate::service::{DesktopService, ServiceInner};

#[cfg(feature = "pack-peer-bridge")]
fn live_policy_epoch(data_dir: &Path) -> u64 {
    PolicyEpochStore::open(data_dir)
        .current(Utc::now())
        .ok()
        .flatten()
        .map_or(0, |s| s.policy_epoch)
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
            let bridge = cloak_pack_peer_bridge::PeerBridge::open(&self.data_dir);
            if !bridge.is_project_enabled(project_root)? {
                return Err("Peer handoffs are disabled for this project.".into());
            }
            let out = bridge.dispatch_nanocode_tool(
                project_root,
                tool_name,
                arguments,
                &self.private_terms,
                policy.policy_epoch,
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
) -> Result<(Value, bool), (u16, &'static str, String)> {
    #[cfg(feature = "pack-peer-bridge")]
    {
        let caller = ctx.caller_label.as_deref().unwrap_or("external-mcp");
        let epoch = live_policy_epoch(data_dir);
        cloak_pack_peer_bridge::PeerBridge::open(data_dir).dispatch_mcp_tool(
            name,
            args,
            caller,
            &ctx.private_terms,
            allowed_project_roots,
            epoch,
        )
    }
    #[cfg(not(feature = "pack-peer-bridge"))]
    {
        let _ = (data_dir, args, ctx, allowed_project_roots);
        Err((
            501,
            "peer_bridge_unavailable",
            format!("Cloak Peer Bridge pack is disabled; '{name}' is unavailable."),
        ))
    }
}

impl DesktopService {
    pub fn peer_bridge_is_project_enabled(&self, project_root: &Path) -> bool {
        is_project_handoffs_enabled(&self.data_dir(), project_root)
    }

    pub fn peer_bridge_set_project_enabled(
        &self,
        project_root: &Path,
        enabled: bool,
    ) -> Result<(), String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            cloak_pack_peer_bridge::PeerBridge::open(&self.data_dir())
                .set_project_enabled(project_root, enabled)
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = (project_root, enabled);
            Err("Cloak Peer Bridge pack is not enabled in this build.".into())
        }
    }

    pub fn peer_bridge_list_peers(&self, project_root: &Path) -> Result<Value, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let data_dir = self.data_dir();
            let epoch = live_policy_epoch(&data_dir);
            cloak_pack_peer_bridge::PeerBridge::open(&data_dir)
                .list_peers_for_project(project_root, epoch)
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = project_root;
            Err("Cloak Peer Bridge pack is not enabled in this build.".into())
        }
    }

    pub fn peer_bridge_list_proposals(&self, project_root: Option<&Path>) -> Result<Value, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let bridge = cloak_pack_peer_bridge::PeerBridge::open(&self.data_dir());
            let slug = project_root
                .map(cloak_pack_peer_bridge::channel::canonical_project_key)
                .map(|(_, s)| s);
            let proposals = bridge.store().list_proposals(slug.as_deref())?;
            serde_json::to_value(proposals).map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = project_root;
            Ok(Value::Array(Vec::new()))
        }
    }

    pub fn peer_bridge_approve_proposal(
        &self,
        proposal_id: Uuid,
        expected_sha256: &str,
    ) -> Result<Value, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let data_dir = self.data_dir();
            let epoch = live_policy_epoch(&data_dir);
            let updated = cloak_pack_peer_bridge::PeerBridge::open(&data_dir).approve_proposal(
                proposal_id,
                expected_sha256,
                epoch,
            )?;
            serde_json::to_value(updated).map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = (proposal_id, expected_sha256);
            Err("Cloak Peer Bridge pack is not enabled in this build.".into())
        }
    }

    pub fn peer_bridge_reject_proposal(
        &self,
        proposal_id: Uuid,
        reason: Option<String>,
    ) -> Result<Value, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let updated = cloak_pack_peer_bridge::PeerBridge::open(&self.data_dir())
                .reject_proposal(proposal_id, reason)?;
            serde_json::to_value(updated).map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = (proposal_id, reason);
            Err("Cloak Peer Bridge pack is not enabled in this build.".into())
        }
    }

    pub fn peer_bridge_grant_link(
        &self,
        project_root: &Path,
        peer_target: &str,
        ttl_minutes: i64,
    ) -> Result<Value, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let data_dir = self.data_dir();
            let epoch = live_policy_epoch(&data_dir);
            let link = cloak_pack_peer_bridge::PeerBridge::open(&data_dir)
                .store()
                .grant_peer_link(project_root, peer_target, ttl_minutes, epoch, Utc::now())?;
            serde_json::to_value(link).map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = (project_root, peer_target, ttl_minutes);
            Err("Cloak Peer Bridge pack is not enabled in this build.".into())
        }
    }

    pub fn peer_bridge_revoke_link(&self, link_id: Uuid) -> Result<bool, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            cloak_pack_peer_bridge::PeerBridge::open(&self.data_dir())
                .store()
                .revoke_peer_link(link_id)
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = link_id;
            Ok(false)
        }
    }
}
