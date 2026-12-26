//! The gateway owns the registration. Windows submit the change they actually displayed.

use super::DoorGatewayRuntime;
use crate::domains::types::ServiceEventKind;
use crate::service::DesktopService;
use cloak_core::security_profile::DoorRoute;
pub use cloak_door::server::FileAppState;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub enum AppRuleEdit {
    LocalOnly(bool),
    Pause(bool),
    RouteCloud {
        route: DoorRoute,
        daily_cap: Option<u64>,
    },
    Unwire,
    Retry,
}

impl DesktopService {
    /// Reload external changes for an explicit scan or a background operation.
    pub fn connected_app_rules(&self) -> (Vec<FileAppState>, Option<String>) {
        self.read_app_rules(true)
    }

    /// Display only. Reads and edits still validate the underlying file at point of use.
    pub fn connected_app_snapshot(&self) -> (Vec<FileAppState>, Option<String>) {
        self.read_app_rules(false)
    }

    fn read_app_rules(&self, refresh: bool) -> (Vec<FileAppState>, Option<String>) {
        let rt = {
            let g = self.lock_inner();
            if g.meta.locked {
                return (Vec::new(), Some("Unlock Cloak to see app rules.".into()));
            }
            g.door_gateway.get()
        };
        match rt {
            Some(rt) if refresh => rt.door_state.file_app_states(),
            Some(rt) => rt.door_state.live_file_app_states(),
            None => (Vec::new(), Some("App rules are unavailable.".into())),
        }
    }

    fn writable_gateway(&self, generation: u64) -> Result<Arc<DoorGatewayRuntime>, String> {
        let rt = {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != generation {
                return Err("Session changed. Reopen the app rules.".into());
            }
            g.door_gateway.get().ok_or("App rules are unavailable.")?
        };
        if rt.fixture_mode || rt.has_external_readonly_host || rt.closed.load(Ordering::Acquire) {
            return Err("App rules are read-only in this session.".into());
        }
        Ok(rt)
    }

    pub fn check_wiring_session(&self, generation: u64) -> Result<(), String> {
        self.writable_gateway(generation).map(drop)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn restore_mac_connections(
        &self,
        generation: u64,
        apps: Vec<cloak_core::state::ConnectedAppRecord>,
        payments: Option<&[u8]>,
    ) -> Result<(), String> {
        self.change_registration(generation, |rt| {
            if let Some(data) = payments {
                rt.door_state.restore_mac_boundless(data)?;
            }
            if !apps.is_empty() {
                rt.door_state.restore_paused_apps(apps)?;
            }
            Ok(())
        })
    }

    fn change_registration<T>(
        &self,
        generation: u64,
        change: impl FnOnce(&DoorGatewayRuntime) -> Result<T, String>,
    ) -> Result<T, String> {
        let _dispatch = self.dispatch_invalidation_gate.lock().expect("gate");
        let rt = self.writable_gateway(generation)?;
        let result = change(&rt);
        // A failed write can still leave a live restriction in place.
        self.lock_inner()
            .broadcast_current(ServiceEventKind::ConnectedAppsChanged);
        result
    }

    pub fn add_local_connected_app(
        &self,
        generation: u64,
        name: &str,
        key: &str,
    ) -> Result<Uuid, String> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > 48
            || name.chars().any(char::is_control)
            || !cloak_core::privacy_shield::PrivacyShield::detect_secrets(name).is_empty()
        {
            return Err("Enter a short app name without private information.".into());
        }
        if cloak_core::agents::LocalToolDetector::KNOWN_SPECS
            .iter()
            .any(|tool| tool.name.eq_ignore_ascii_case(name) || tool.id.eq_ignore_ascii_case(name))
        {
            return Err("Choose this app in Coding Agents, or use a different name.".into());
        }
        self.change_registration(generation, |rt| rt.door_state.add_local_file_app(name, key))
    }

    /// Adding tools alone never opts a new coding agent into the global cloud route.
    pub fn register_local_mcp_app(
        &self,
        generation: u64,
        name: &str,
        key: &str,
    ) -> Result<(), String> {
        self.change_registration(generation, |rt| {
            rt.door_state.add_local_file_app(name, key).map(drop)
        })
    }

    pub fn register_connected_app(
        &self,
        generation: u64,
        name: &str,
        key: &str,
    ) -> Result<(), String> {
        self.change_registration(generation, |rt| rt.door_state.register_file_app(name, key))
    }

    pub fn edit_connected_app(
        &self,
        generation: u64,
        id: Uuid,
        revision: Uuid,
        edit: AppRuleEdit,
    ) -> Result<(), String> {
        self.change_registration(generation, |rt| {
            let (apps, _) = rt.door_state.file_app_states();
            let current = apps
                .into_iter()
                .find(|a| a.saved.id == id && a.revision == revision)
                .ok_or("App rules changed. Review the current settings.")?;
            let mut desired = current.effective;
            match edit {
                AppRuleEdit::Unwire => desired = None,
                AppRuleEdit::Retry => {}
                AppRuleEdit::Pause(value) => {
                    desired
                        .as_mut()
                        .ok_or("This connection was removed.")?
                        .is_paused = value;
                }
                AppRuleEdit::LocalOnly(value) => {
                    desired
                        .as_mut()
                        .ok_or("This connection was removed.")?
                        .local_only = value;
                }
                AppRuleEdit::RouteCloud { route, daily_cap } => {
                    let policy = desired.as_mut().ok_or("This connection was removed.")?;
                    policy.route = Some(route);
                    policy.pinned_to_menu_bar = true;
                    if let Some(cap) = daily_cap {
                        policy.daily_limit_micro_usd = Some(cap);
                    }
                }
            }
            rt.door_state.edit_file_app(id, revision, desired)
        })
    }
}
