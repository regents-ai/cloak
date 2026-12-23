//! Read-only host projections, deep-link routing, in-memory PKCE handoff, and tray posture.

use cloak_core::models::scan_installed_models;
use cloak_core::security_profile::SecurityProfile;
use std::collections::BTreeSet;
use std::path::Path;

use crate::domains::agent_home::live_posture_from_meta;
use crate::domains::types::ServiceError;
use crate::host_readonly::{
    DeepLinkAction, OAuthCallbackParams, ReadOnlyHostSnapshot, TrayMenuAction,
    TrayStatusProjection, evaluate_update_channel, inspect_readonly_host_dir,
    parse_deep_link_with_oauth_params,
};
use crate::service::{DesktopService, profile_to_wire, wire_to_profile};

impl DesktopService {
    pub fn mesh_peer_summaries(&self) -> Result<Vec<cloak_door::MeshPeerConfig>, ServiceError> {
        if self.lock_inner().meta.locked {
            return Err(ServiceError::Locked("Cloak Mesh".into()));
        }
        cloak_door::MeshPeerRegistry::open(self.data_dir().join("mesh-peers.json"))
            .display_peers()
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))
    }

    /// Attaches a host Cloak directory strictly READ-ONLY (zero writes to `host_dir`).
    pub fn attach_readonly_host_dir(
        &self,
        host_dir: &Path,
    ) -> Result<ReadOnlyHostSnapshot, ServiceError> {
        let snap = inspect_readonly_host_dir(Some(host_dir));
        {
            let mut g = self.lock_inner();
            let dir = Some(host_dir.to_path_buf());
            g.readonly_host_dir = dir.clone();
            g.workspace_agent.readonly_host_dir = dir;
            g.workspace_agent.local_models_refresh_gen =
                g.workspace_agent.local_models_refresh_gen.saturating_add(1);
            if snap.config_found && g.ledger_was_fresh && !g.meta.locked {
                let mut next = g.meta.clone();
                if !g.door_gateway.is_paranoid_enabled() {
                    next.security_profile = profile_to_wire(snap.security_profile).to_owned();
                }
                next.apps_paused = snap.door_paused;
                next.offline_session_enforced = snap.offline_session_enforced;
                g.ledger.save_meta(&next)?;
                g.meta = next;
            }
            g.ledger_was_fresh = false;
            g.readonly_host_snapshot = snap.clone();
        }
        let _ = self.refresh_local_models_off_lock();
        Ok(snap)
    }

    pub fn readonly_host_snapshot(&self) -> ReadOnlyHostSnapshot {
        let g = self.lock_inner();
        let mut snap = g.readonly_host_snapshot.clone();
        let live = live_posture_from_meta(&g.meta);
        snap.security_profile = wire_to_profile(&g.meta.security_profile);
        snap.effective_profile = live.effective_profile;
        snap.offline_session_enforced = live.offline;
        snap.door_paused = live.apps_paused;
        // Read the listener after releasing the service lock. A profile's saved port can be stale.
        let gateway = g.door_gateway.get();
        drop(g);
        if let Some(gateway) = gateway {
            snap.door_port = gateway.client_port();
        }
        snap.update_channel = evaluate_update_channel(
            live.effective_profile,
            live.offline,
            snap.update_channel.auto_check_enabled,
        );
        snap
    }

    pub fn handle_deep_link(&self, raw_url: &str) -> Result<DeepLinkAction, ServiceError> {
        let (action, oauth) = parse_deep_link_with_oauth_params(raw_url)?;
        let mut g = self.lock_inner();
        if let Some(p) = oauth {
            if g.meta.locked || g.meta.offline_session_enforced {
                return Err(ServiceError::ExecutionBlocked(
                    "Unlock Cloak and disable Offline Session before handling OAuth callbacks."
                        .into(),
                ));
            }
            g.pending_oauth_callbacks.insert(p.provider().to_owned(), p);
        }
        let summary = match &action {
            DeepLinkAction::OpenSphere { sphere, sub_route } => format!(
                "Deep link navigated to sphere '{sphere}' (sub={}).",
                sub_route.as_deref().unwrap_or("default")
            ),
            DeepLinkAction::OAuthCallbackRedacted { provider } => {
                format!("Deep link received redacted OAuth callback for '{provider}'.")
            }
        };
        let _ = g
            .ledger
            .record_audit("system", 0, "deep_link_dispatched", &summary);
        Ok(action)
    }

    /// One-shot in-memory consumption of PKCE OAuth callback parameters; cleared on lock/offline.
    pub fn take_pending_oauth_callback(&self, provider: &str) -> Option<OAuthCallbackParams> {
        let mut g = self.lock_inner();
        (!g.meta.locked && !g.meta.offline_session_enforced)
            .then(|| {
                g.pending_oauth_callbacks
                    .remove(&provider.to_ascii_lowercase())
            })
            .flatten()
    }

    pub fn tray_status_projection(&self) -> Result<TrayStatusProjection, ServiceError> {
        let g = self.lock_inner();
        let pending_inbox_count = g
            .ledger
            .list_proposals()?
            .iter()
            .filter(|p| p.review_state == "awaiting_review")
            .count();
        let live = live_posture_from_meta(&g.meta);
        let profile_label = match live.effective_profile {
            _ if live.offline => "Offline",
            SecurityProfile::LocalOnly => "Local only",
            SecurityProfile::AnonCloud => "Anonymous cloud",
            SecurityProfile::PrivateCloud => "Private cloud",
        }
        .to_owned();
        let snap = &g.readonly_host_snapshot;
        let mut ids: BTreeSet<String> = snap
            .local_models
            .iter()
            .filter(|m| m.installed)
            .map(|m| m.id.clone())
            .collect();
        let svc_dir = g.db_path.parent().map_or_else(
            || g.workspace_agent.workspace_root.join("models"),
            |p| p.join("models"),
        );
        if svc_dir.is_dir()
            && let Ok(st) = scan_installed_models(&svc_dir, None)
        {
            ids.extend(st.into_iter().filter(|s| s.installed).map(|s| s.spec.id));
        }
        let upd = evaluate_update_channel(
            live.effective_profile,
            live.offline,
            snap.update_channel.auto_check_enabled,
        );
        Ok(TrayStatusProjection {
            profile_label,
            apps_paused: live.apps_paused,
            locked: g.meta.locked,
            pending_inbox_count,
            installed_model_count: ids.len(),
            installed_pack_count: snap
                .offline_packs
                .iter()
                .filter(|p| p.installed_files > 0)
                .count(),
            update_check_allowed: upd.check_allowed,
            available_actions: TrayMenuAction::ALL.to_vec(),
        })
    }
}
