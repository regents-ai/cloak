//! Sphere navigation router, single typed `CloakDestination` dispatch, keyboard shortcuts,
//! Command Wheel dispatch, tray actions, and single-instance activation signal handling.

pub mod command_wheel;
pub use command_wheel::{CommandWheelOverlayState, QuickBarOverlayState};

use crate::spheres::settings::{ExternalConfirmOrigin, Presentation, SettingsAnchor};
use crate::state::{CloakSphere, HostReadOnlyStore};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{LifecycleEvent, TrayMenuAction, build_redacted_notification};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    RegentsSubRoute, SettingsSubRoute, ShellCommand, ShellSecurityProfile, WorkSubRoute,
};
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub fn to_core_profile(profile: ShellSecurityProfile) -> SecurityProfile {
    match profile {
        ShellSecurityProfile::LocalOnly => SecurityProfile::LocalOnly,
        ShellSecurityProfile::AnonCloud => SecurityProfile::AnonCloud,
        ShellSecurityProfile::PrivateCloud => SecurityProfile::PrivateCloud,
    }
}

pub fn from_core_profile(profile: SecurityProfile) -> ShellSecurityProfile {
    match profile {
        SecurityProfile::LocalOnly => ShellSecurityProfile::LocalOnly,
        SecurityProfile::AnonCloud => ShellSecurityProfile::AnonCloud,
        SecurityProfile::PrivateCloud => ShellSecurityProfile::PrivateCloud,
    }
}

pub(crate) fn cloud_settings_anchor(offline: bool) -> SettingsAnchor {
    if offline {
        SettingsAnchor::OfflineSession
    } else {
        SettingsAnchor::Connections
    }
}

const MAX_NAV_HISTORY: usize = 50;

fn destination_sphere(dest: &CloakDestination) -> Option<CloakSphere> {
    match dest {
        CloakDestination::Chat { .. } => Some(CloakSphere::Chat),
        CloakDestination::Local { .. } => Some(CloakSphere::Local),
        CloakDestination::Cloud { .. } => Some(CloakSphere::Cloud),
        CloakDestination::Apps { .. } => Some(CloakSphere::Apps),
        CloakDestination::PrivateFunds { .. } => Some(CloakSphere::PrivateFunds),
        CloakDestination::Work { .. } => Some(CloakSphere::Work),
        CloakDestination::Regents { .. } => Some(CloakSphere::Regents),
        CloakDestination::Settings { .. } | CloakDestination::OAuthCallbackRedacted { .. } => {
            Some(CloakSphere::Settings)
        }
        CloakDestination::Help { .. } => None,
    }
}

pub(crate) fn default_destination_for_sphere(sphere: CloakSphere) -> CloakDestination {
    match sphere {
        CloakSphere::Chat => CloakDestination::Chat { item_id: None },
        CloakSphere::Local => CloakDestination::Local {
            sub: LocalSubRoute::Models,
        },
        CloakSphere::Cloud => CloakDestination::Cloud {
            sub: CloudSubRoute::Overview,
        },
        CloakSphere::Apps => CloakDestination::Apps {
            sub: AppsSubRoute::AppsAndRules,
        },
        CloakSphere::PrivateFunds => CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::Overview,
        },
        CloakSphere::Work => CloakDestination::work(WorkSubRoute::Overview),
        CloakSphere::Regents => CloakDestination::regents(RegentsSubRoute::Gallery),
        CloakSphere::Settings => CloakDestination::Settings {
            sub: SettingsSubRoute::General,
        },
    }
}

fn is_live_destination(dest: &CloakDestination, live_thread_ids: &BTreeSet<String>) -> bool {
    match dest {
        CloakDestination::Chat { item_id: Some(tid) } => live_thread_ids.contains(tid),
        _ => true,
    }
}

fn push_visit(stack: &mut Vec<CloakDestination>, dest: CloakDestination) {
    stack.push(dest);
    if stack.len() > MAX_NAV_HISTORY {
        stack.remove(0);
    }
}

/// Per-window back/forward/recent navigation history with deleted-chat hygiene.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NavHistory {
    pub current: Option<CloakDestination>,
    pub back: Vec<CloakDestination>,
    pub forward: Vec<CloakDestination>,
    pub recent_by_sphere: HashMap<CloakSphere, CloakDestination>,
}

impl NavHistory {
    pub fn record_visit(&mut self, dest: CloakDestination) {
        if let Some(sphere) = destination_sphere(&dest) {
            self.recent_by_sphere.insert(sphere, dest.clone());
        }
        if self.current.as_ref() == Some(&dest) {
            return;
        }
        if let Some(prev) = self.current.replace(dest) {
            push_visit(&mut self.back, prev);
        }
        self.forward.clear();
    }

    pub fn step(&mut self, forward: bool) -> Option<CloakDestination> {
        let (source, reverse) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let next = source.pop()?;
        if let Some(prev) = self.current.replace(next.clone()) {
            push_visit(reverse, prev);
        }
        if let Some(sphere) = destination_sphere(&next) {
            self.recent_by_sphere.insert(sphere, next.clone());
        }
        Some(next)
    }

    /// Removes every visit referencing a deleted chat thread from back/forward/recent stacks
    /// and clears a deleted current thread ID so Back/Forward can never revisit a ghost thread.
    pub fn prune_deleted_chat_visits(&mut self, live_thread_ids: &BTreeSet<String>) -> usize {
        let mut pruned = 0;
        for stack in [&mut self.back, &mut self.forward] {
            let before = stack.len();
            stack.retain(|d| is_live_destination(d, live_thread_ids));
            pruned += before - stack.len();
            stack.dedup();
        }
        let recent_before = self.recent_by_sphere.len();
        self.recent_by_sphere.retain(|sphere, dest| {
            *sphere != CloakSphere::Chat || is_live_destination(dest, live_thread_ids)
        });
        pruned += recent_before - self.recent_by_sphere.len();

        if let Some(cur) = self.current.as_ref()
            && !is_live_destination(cur, live_thread_ids)
        {
            self.current = Some(CloakDestination::Chat { item_id: None });
            pruned += 1;
        }
        if let Some(cur) = self.current.as_ref() {
            for stack in [&mut self.back, &mut self.forward] {
                while stack.last() == Some(cur) {
                    stack.pop();
                }
            }
        }
        pruned
    }
}

#[derive(Default)]
struct RouterWindowState {
    last_destination: Option<(u64, CloakDestination)>,
    consumed_nav_seq: u64,
    history: NavHistory,
    bound_window_id: Option<WindowId>,
    _close_sub: Option<Subscription>,
}

#[derive(Default)]
struct RouterGlobal {
    nav_seq: u64,
    latest: Option<(u64, CloakDestination)>,
    windows: BTreeMap<String, RouterWindowState>,
}

impl Global for RouterGlobal {}

/// Returns the latest monotonically sequenced typed activation `(nav_seq, CloakDestination)`
/// recorded by the router so every sphere can consume typed destinations without string parsing.
pub fn latest_destination(cx: &App) -> Option<(u64, CloakDestination)> {
    cx.try_global::<RouterGlobal>()
        .and_then(|g| g.latest.clone())
}

/// Returns the latest monotonically sequenced typed activation for a specific window.
pub fn latest_destination_for_window(window_id: &str, cx: &App) -> Option<(u64, CloakDestination)> {
    cx.try_global::<RouterGlobal>()
        .and_then(|g| g.windows.get(window_id))
        .and_then(|st| st.last_destination.clone())
}

/// Consumes the latest typed destination for `window_id` at most once per monotonic `nav_seq`
/// when `matches_sphere` returns `true` (preserving side-effect-free reads on
/// `latest_destination_for_window` while allowing repeated identical deep links to re-apply).
pub(crate) fn consume_destination_for_window(
    window_id: &str,
    cx: &mut App,
    matches_sphere: impl FnOnce(&CloakDestination) -> bool,
) -> Option<CloakDestination> {
    let state = cx.try_global::<RouterGlobal>()?.windows.get(window_id)?;
    let (seq, dest) = state.last_destination.clone()?;
    if seq <= state.consumed_nav_seq || !matches_sphere(&dest) {
        return None;
    }
    cx.update_global::<RouterGlobal, _>(|g, _| {
        if let Some(st) = g.windows.get_mut(window_id) {
            st.consumed_nav_seq = st.consumed_nav_seq.max(seq);
        }
    });
    Some(dest)
}

impl RouterGlobal {
    fn ensure_window_bound(window_id: &str, window: &mut Window, cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        let live_win_id = window.window_handle().window_id();
        if cx
            .global::<Self>()
            .windows
            .get(window_id)
            .is_some_and(|st| st.bound_window_id == Some(live_win_id))
        {
            return;
        }
        let win_key = window_id.to_owned();
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id == live_win_id
                && let Some(state) = cx
                    .try_global::<Self>()
                    .and_then(|g| g.windows.get(&win_key))
                && state.bound_window_id == Some(closed_id)
            {
                cx.update_global::<Self, _>(|g, _| {
                    let removed = g.windows.remove(&win_key).and_then(|w| w.last_destination);
                    if g.windows.is_empty()
                        || removed.as_ref().map(|d| d.0) == g.latest.as_ref().map(|d| d.0)
                    {
                        g.latest = g
                            .windows
                            .values()
                            .filter_map(|w| w.last_destination.as_ref())
                            .max_by_key(|(seq, _)| *seq)
                            .cloned();
                    }
                });
            }
        });
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            entry.bound_window_id = Some(live_win_id);
            entry._close_sub = Some(close_sub);
        });
    }

    fn record_destination(
        window_id: &str,
        dest: CloakDestination,
        push_history: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> u64 {
        Self::ensure_window_bound(window_id, window, cx);
        cx.update_global::<Self, u64>(|g, _| {
            g.nav_seq = g.nav_seq.saturating_add(1);
            let seq = g.nav_seq;
            g.latest = Some((seq, dest.clone()));
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            entry.last_destination = Some((seq, dest.clone()));
            if push_history {
                entry.history.record_visit(dest);
            }
            seq
        })
    }

    fn set_current_destination(
        window_id: &str,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_window_bound(window_id, window, cx);
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            if let Some(sphere) = destination_sphere(&dest) {
                entry.history.recent_by_sphere.insert(sphere, dest.clone());
            }
            entry.history.current = Some(dest);
        });
    }

    fn record_sphere_visit(
        window_id: &str,
        sphere: CloakSphere,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_window_bound(window_id, window, cx);
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            let dest = entry
                .history
                .recent_by_sphere
                .get(&sphere)
                .cloned()
                .unwrap_or_else(|| default_destination_for_sphere(sphere));
            entry.history.record_visit(dest);
        });
    }

    fn prune_deleted_chat_visits(
        window_id: &str,
        live_thread_ids: &BTreeSet<String>,
        cx: &mut App,
    ) -> usize {
        if !cx.has_global::<Self>() {
            return 0;
        }
        cx.update_global::<Self, usize>(|g, _| {
            let Some(st) = g.windows.get_mut(window_id) else {
                return 0;
            };
            let own_seq = st.last_destination.as_ref().map(|(s, _)| *s);
            if let Some((_, dest)) = st.last_destination.as_mut()
                && !is_live_destination(dest, live_thread_ids)
            {
                *dest = CloakDestination::Chat { item_id: None };
            }
            if let Some((latest_seq, dest)) = g.latest.as_mut()
                && own_seq == Some(*latest_seq)
                && !is_live_destination(dest, live_thread_ids)
            {
                *dest = CloakDestination::Chat { item_id: None };
            }
            st.history.prune_deleted_chat_visits(live_thread_ids)
        })
    }

    fn history_snapshot(window_id: &str, cx: &App) -> NavHistory {
        cx.try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .map(|st| st.history.clone())
            .unwrap_or_default()
    }

    fn step_history(window_id: &str, forward: bool, cx: &mut App) -> Option<CloakDestination> {
        if !cx.has_global::<Self>() {
            return None;
        }
        cx.update_global::<Self, Option<CloakDestination>>(|g, _| {
            g.windows
                .get_mut(window_id)
                .and_then(|st| st.history.step(forward))
        })
    }
}

impl WorkspaceWindow {
    pub fn last_routed_destination(&self, cx: &App) -> Option<CloakDestination> {
        latest_destination_for_window(&self.window_id, cx).map(|(_, dest)| dest)
    }

    pub fn latest_routed_destination(&self, cx: &App) -> Option<(u64, CloakDestination)> {
        latest_destination_for_window(&self.window_id, cx)
    }

    pub fn nav_history_snapshot(&self, cx: &App) -> NavHistory {
        RouterGlobal::history_snapshot(&self.window_id, cx)
    }

    fn live_chat_thread_ids(&self) -> BTreeSet<String> {
        self.service
            .workspace_agent_snapshot()
            .thread_summaries
            .into_iter()
            .map(|t| t.id)
            .collect()
    }

    /// Prunes deleted chat threads from this window's back/forward/recent navigation stacks.
    pub fn prune_deleted_chat_visits(
        &mut self,
        live_thread_ids: &BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> usize {
        RouterGlobal::prune_deleted_chat_visits(&self.window_id, live_thread_ids, cx)
    }

    /// Synchronizes navigation history against live conversation threads in `DesktopService`.
    pub fn sync_live_chat_nav_history(&mut self, cx: &mut Context<Self>) -> usize {
        let live = self.live_chat_thread_ids();
        self.prune_deleted_chat_visits(&live, cx)
    }

    pub(crate) fn sync_current_nav_destination(
        &mut self,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        RouterGlobal::set_current_destination(&self.window_id, dest, window, cx);
    }

    pub(crate) fn navigate_destination_no_history(
        &mut self,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.navigate_destination_inner(dest, false, window, cx)
    }

    pub fn navigate_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.return_link = None;
        self.navigate_history(false, window, cx)
    }

    pub fn navigate_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.navigate_history(true, window, cx)
    }

    fn navigate_history(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_live_chat_nav_history(cx);
        RouterGlobal::step_history(&self.window_id, forward, cx)
            .is_some_and(|target| self.navigate_destination_inner(target, false, window, cx))
    }

    pub fn select_sphere(
        &mut self,
        target: CloakSphere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_sphere_inner(target, true, window, cx);
    }

    fn leave_private_funds_if_active(
        &mut self,
        record_message: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active_sphere != CloakSphere::PrivateFunds {
            return false;
        }
        if let Ok(ack) = self
            .service
            .handle_lifecycle_event(LifecycleEvent::LeavePrivateFunds)
            && record_message
        {
            self.funds.update(cx, |f, cx| {
                f.deactivated_message = Some(ack.message);
                cx.notify();
            });
        }
        self.active_review = None;
        self.teardown_private_funds_on_leave(cx);
        self.refresh_all_stores(cx);
        true
    }

    fn apply_hard_lock_teardown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_shell_overlays_for_lock(window, cx);
        self.close_review(window, cx);
        self.on_settings_hard_lock(cx);
        self.refresh_all_stores(cx);
        self.refresh_host_readonly_store(cx);
    }

    pub(crate) fn dismiss_shell_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_command_wheel(window, cx);
        self.dismiss_quick_bar(window, cx);
    }

    fn select_sphere_inner(
        &mut self,
        target: CloakSphere,
        record_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_sphere = self.active_sphere;
        self.close_transient_popovers();
        if target != CloakSphere::PrivateFunds && self.leave_private_funds_if_active(true, cx) {
            // Leaving Private Funds locks the workspace. Keep only the intent to
            // open Settings. Its window must be created after a successful unlock.
            if target == CloakSphere::Settings
                && self.session.read(cx).locked
                && !matches!(self.settings_presentation, Presentation::Inline)
            {
                self.settings_presentation = Presentation::AfterUnlock;
            }
        }
        if self.help_open {
            self.help_open = false;
            self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
        }
        if target == CloakSphere::Settings && self.show_settings_window(window, cx) {
            return;
        }
        self.active_sphere = target;
        self.saved_work.update(cx, |editor, _| {
            editor.chat_visible = target == CloakSphere::Chat
        });
        self.sync_live_chat_nav_history(cx);
        if record_history {
            if RouterGlobal::history_snapshot(&self.window_id, cx)
                .current
                .is_none()
                && prev_sphere != target
            {
                RouterGlobal::record_sphere_visit(&self.window_id, prev_sphere, window, cx);
            }
            RouterGlobal::record_sphere_visit(&self.window_id, target, window, cx);
        }
        if target == CloakSphere::Local {
            self.refresh_preferences_store(cx);
            self.sync_candidate_input(window, cx);
        }
        window.focus(&self.window_focus, cx);
        cx.notify();
    }

    pub(crate) fn refresh_host_readonly_store(&mut self, cx: &mut Context<Self>) {
        let host = self.service.readonly_host_snapshot();
        if let Ok(tray) = self.service.tray_status_projection() {
            self.host_readonly.update(cx, |store, cx| {
                store.host = host;
                store.tray = tray;
                cx.notify();
            });
        }
    }

    pub fn host_readonly_state(&self, cx: &App) -> HostReadOnlyStore {
        self.host_readonly.read(cx).clone()
    }

    /// Consumes any pending single-instance activation signal, focuses this window, and routes it.
    pub fn poll_activation_signal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sig) = self
            .instance_lock
            .as_ref()
            .and_then(|lock| lock.take_activation_signal())
        else {
            return false;
        };
        window.activate_window();
        if let Some(url) = sig.requested_url.as_deref() {
            let _ = self.apply_deep_link(url, window, cx);
        } else if let Some(sphere) = sig.requested_sphere.as_deref() {
            let _ = self.apply_deep_link(&format!("cloak://{sphere}"), window, cx);
        }
        true
    }

    fn external_navigation_blocked(&self, cx: &App) -> bool {
        let locked =
            self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked);
        locked || self.onboarding.modal_open || self.is_any_break_ui_active(cx)
    }

    /// Presents the Settings pane, matching the Settings shortcut and platform automation hooks.
    pub fn present_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.external_navigation_blocked(cx) {
            return false;
        }
        let _ = self.service.handle_deep_link("cloak://settings");
        self.dismiss_shell_overlays(window, cx);
        self.select_sphere(CloakSphere::Settings, window, cx);
        true
    }

    /// Dispatches a `cloak://` or `cloak-dev://` deep link via typed `ShellCommand` /
    /// `CloakDestination` without echoing secrets, writing host files, or allowing untrusted URLs
    /// to mutate security posture / lifecycle state.
    pub fn apply_deep_link(
        &mut self,
        raw_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.external_navigation_blocked(cx) {
            return false;
        }
        let parsed = match ShellCommand::parse_cloak_url(raw_url) {
            Ok(cmd) => cmd,
            Err(err) => return self.reject_deep_link(err, cx),
        };
        if !parsed.is_allowed_from_deep_link() {
            return self.reject_deep_link("Privileged shell command blocked from URL.", cx);
        }
        let mut dest = match parsed {
            ShellCommand::Navigate(d) => d,
            cmd => {
                let ok = self.dispatch_shell_command(cmd.clone(), window, cx);
                if ok {
                    let _ = self.service.handle_deep_link(raw_url);
                    self.set_deep_link_notice(
                        format!("Deep link executed shell command ({cmd:?})"),
                        cx,
                    );
                }
                return ok;
            }
        };
        if let CloakDestination::Work { item_id, .. } | CloakDestination::Regents { item_id, .. } =
            &mut dest
            && item_id.is_none()
        {
            *item_id = extract_safe_query_item_id(raw_url);
        }
        // Standard routes only need a best-effort audit. OAuth requires the in-memory PKCE handoff.
        let handled = self.service.handle_deep_link(raw_url);
        if matches!(dest, CloakDestination::OAuthCallbackRedacted { .. })
            && let Err(err) = handled
        {
            return self.reject_deep_link(err, cx);
        }
        if matches!(dest, CloakDestination::Settings { .. })
            && let Some(anchor) = SettingsAnchor::from_link(raw_url)
        {
            return self.open_settings_at(anchor, window, cx);
        }
        self.navigate_destination(dest, window, cx)
    }

    /// Routes any typed `CloakDestination` cleanly across all 8 spheres, nested sub-views,
    /// Work `item_id` preservation, all 10 Settings tabs, and Offline Help pages/anchors.
    pub fn navigate_destination(
        &mut self,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.navigate_destination_inner(dest, true, window, cx)
    }

    fn navigate_destination_inner(
        &mut self,
        mut dest: CloakDestination,
        push_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_shell_overlays(window, cx);
        let live_threads = self.live_chat_thread_ids();
        self.prune_deleted_chat_visits(&live_threads, cx);
        if !is_live_destination(&dest, &live_threads) {
            dest = CloakDestination::Chat { item_id: None };
        }
        let (sphere, slug) = match &dest {
            CloakDestination::Chat { item_id } => {
                if let Some(tid) = item_id.as_deref() {
                    let _ = self.service.workspace_select_thread(tid);
                    self.refresh_all_stores(cx);
                }
                (CloakSphere::Chat, item_id.as_deref().unwrap_or("default"))
            }
            CloakDestination::Local { sub } => (CloakSphere::Local, sub.canonical_slug()),
            CloakDestination::Cloud { sub } => (CloakSphere::Cloud, sub.canonical_slug()),
            CloakDestination::Apps { sub } => (CloakSphere::Apps, sub.canonical_slug()),
            CloakDestination::Work { sub, .. } => (CloakSphere::Work, sub.canonical_slug()),
            CloakDestination::Regents { sub, .. } => (CloakSphere::Regents, sub.canonical_slug()),
            CloakDestination::Settings { sub } => (CloakSphere::Settings, sub.canonical_slug()),
            CloakDestination::PrivateFunds { sub } => {
                let slug = sub.canonical_slug();
                self.funds.update(cx, |f, cx| {
                    f.selected_rail = slug.to_owned();
                    cx.notify();
                });
                (CloakSphere::PrivateFunds, slug)
            }
            CloakDestination::Help { page_key, anchor } => {
                let resolved_key = if let Some(raw) = page_key.as_deref() {
                    let Some(meta) = self.help_catalog.resolve_page_key(raw) else {
                        return self.reject_deep_link(
                            format!("Offline guide topic not found ({raw})."),
                            cx,
                        );
                    };
                    Some(meta.key.clone())
                } else {
                    None
                };
                let label = resolved_key.as_deref().unwrap_or("default");
                self.set_deep_link_notice(format!("Deep link routed to Help ({label})"), cx);
                let normalized = CloakDestination::Help {
                    page_key: resolved_key.clone(),
                    anchor: anchor.clone(),
                };
                RouterGlobal::record_destination(
                    &self.window_id,
                    normalized,
                    push_history,
                    window,
                    cx,
                );
                if self.leave_private_funds_if_active(false, cx) {
                    return false;
                }
                self.open_help_guide_at(resolved_key.as_deref(), anchor.clone(), window, cx);
                return true;
            }
            CloakDestination::OAuthCallbackRedacted { provider } => {
                let is_monerium = provider.eq_ignore_ascii_case("monerium");
                let note = format!(
                    "Redacted OAuth callback for {provider} received (in-memory PKCE handoff ready)."
                );
                self.host_readonly.update(cx, |h, cx| {
                    h.last_deep_link = Some(note.clone());
                    h.last_notification = Some(build_redacted_notification(
                        "cloak.oauth.redacted",
                        "oauth",
                        "OAuth callback verified",
                        &note,
                        false,
                    ));
                    cx.notify();
                });
                RouterGlobal::record_destination(&self.window_id, dest, push_history, window, cx);
                if is_monerium {
                    self.select_sphere_inner(CloakSphere::PrivateFunds, false, window, cx);
                    self.handle_monerium_oauth_deep_link(window, cx);
                } else {
                    self.select_sphere_inner(CloakSphere::Settings, false, window, cx);
                }
                return true;
            }
        };
        if matches!(sphere, CloakSphere::Work | CloakSphere::Regents)
            && let Some(id) = dest.item_id()
        {
            self.record_deep_link_summary(sphere, &format!("{slug}/{id}"), cx);
            self.session.update(cx, |s, cx| {
                s.last_notice = Some(format!(
                    "Opened {} ({slug}) item {id}.",
                    sphere.full_title()
                ));
                cx.notify();
            });
        } else {
            self.record_deep_link_summary(sphere, slug, cx);
        }
        if let CloakDestination::Settings { sub } = &dest
            && !matches!(self.settings_presentation, Presentation::Inline)
        {
            self.select_settings_tab(*sub, cx);
        } else {
            RouterGlobal::record_destination(&self.window_id, dest, push_history, window, cx);
            match sphere {
                CloakSphere::Chat => {}
                CloakSphere::Local => {
                    self.sync_local_from_router(cx);
                }
                CloakSphere::Cloud => {
                    self.sync_cloud_from_router(cx);
                }
                CloakSphere::Apps => {
                    self.sync_apps_from_router(cx);
                }
                CloakSphere::PrivateFunds => {
                    self.sync_private_funds_from_router(window, cx);
                }
                CloakSphere::Work => {
                    self.sync_work_from_router(cx);
                }
                CloakSphere::Regents => {
                    self.sync_regents_from_router(cx);
                }
                CloakSphere::Settings => self.sync_settings_from_router(window, cx),
            }
        }
        self.select_sphere_inner(sphere, false, window, cx);
        true
    }

    /// Dispatches any typed [`ShellCommand`] from the Radial Command Wheel, Quick Bar, shortcuts,
    /// Settings Developer preview, or deep links cleanly without conflating commands and routes.
    pub fn dispatch_shell_command(
        &mut self,
        cmd: ShellCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.bind_shell_overlay_window_close(window, cx);
        let locked =
            self.session.read(cx).locked || self.service.snapshot().map_or(true, |s| s.locked);
        if locked && !matches!(cmd, ShellCommand::LockNow) {
            self.dismiss_shell_overlays(window, cx);
            return false;
        }
        match cmd {
            ShellCommand::Navigate(CloakDestination::Settings {
                sub: SettingsSubRoute::StatusAndProofs,
            }) => self.open_settings_at(SettingsAnchor::TrustProofs, window, cx),
            ShellCommand::Navigate(dest) => self.navigate_destination(dest, window, cx),
            ShellCommand::ToggleCommandWheel => {
                self.toggle_command_wheel(window, cx);
                true
            }
            ShellCommand::ToggleQuickBar => {
                self.toggle_quick_bar(window, cx);
                true
            }
            ShellCommand::NewLocalChat => self.exec_new_local_chat(window, cx),
            ShellCommand::NewCloudChat => self.exec_new_cloud_chat(window, cx),
            ShellCommand::SetSecurityProfile(profile) => {
                self.dismiss_command_wheel(window, cx);
                if self.is_any_break_ui_active(cx) {
                    return false;
                }
                let offline = self
                    .service
                    .snapshot()
                    .map(|s| s.offline_session_enforced)
                    .unwrap_or_else(|_| self.session.read(cx).offline_session_enforced);
                if offline && profile != ShellSecurityProfile::LocalOnly {
                    self.record_shell_hud_notice(
                        "cloak.profile.offline_blocked",
                        "privacy",
                        "Offline Session active",
                        "Offline Session is active — disable Offline Session in Settings -> General before enabling cloud profiles.",
                        cx,
                    );
                    return false;
                }
                let core_profile = to_core_profile(profile);
                if let Err(err) = self
                    .service
                    .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(core_profile))
                {
                    self.record_shell_hud_notice(
                        "cloak.profile.error",
                        "privacy",
                        "Security Profile unchanged",
                        &format!("Could not update Security Profile: {err}"),
                        cx,
                    );
                    return false;
                }
                // `SecurityProfileChanged` hard-locks the session; unconditionally purge all
                // transient shell overlays (including Quick Bar's sensitive input buffer).
                self.apply_hard_lock_teardown(window, cx);
                self.clamp_overlays_for_posture(cx);
                let label = match profile {
                    ShellSecurityProfile::LocalOnly => "Local only",
                    ShellSecurityProfile::AnonCloud => "Anon only",
                    ShellSecurityProfile::PrivateCloud => "All modes",
                };
                self.record_shell_hud_notice(
                    "cloak.profile.changed",
                    "privacy",
                    "Security Profile updated",
                    &format!("Security Profile set to {label}."),
                    cx,
                );
                true
            }
            ShellCommand::TogglePauseApps => {
                self.dismiss_command_wheel(window, cx);
                self.execute_tray_action(TrayMenuAction::TogglePause, window, cx);
                true
            }
            ShellCommand::ScrubClipboard => self.exec_scrub_clipboard(window, cx),
            ShellCommand::LockNow => {
                self.close_shell_overlays_for_lock(window, cx);
                self.execute_tray_action(TrayMenuAction::LockNow, window, cx);
                true
            }
            ShellCommand::CheckUpdates => {
                self.dismiss_shell_overlays(window, cx);
                self.execute_tray_action(TrayMenuAction::CheckUpdates, window, cx);
                true
            }
            ShellCommand::Quit => {
                self.dismiss_shell_overlays(window, cx);
                crate::spheres::chat::saved_work::request_quit(self.service.clone(), cx);
                true
            }
        }
    }

    /// Dispatches a 6-sector Radial Command Wheel action ID via typed [`ShellCommand`].
    pub fn dispatch_wheel_action(
        &mut self,
        action_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match ShellCommand::from_wheel_action(action_id) {
            Some(cmd) => self.dispatch_shell_command(cmd, window, cx),
            None => false,
        }
    }

    fn record_deep_link_summary(&mut self, sphere: CloakSphere, sub: &str, cx: &mut Context<Self>) {
        self.set_deep_link_notice(
            format!("Deep link routed to {} ({sub})", sphere.full_title()),
            cx,
        );
    }

    fn reject_deep_link(&self, reason: impl std::fmt::Display, cx: &mut Context<Self>) -> bool {
        self.set_deep_link_notice(format!("Rejected deep link: {reason}"), cx);
        cx.notify();
        false
    }

    fn set_deep_link_notice(&self, summary: String, cx: &mut Context<Self>) {
        self.host_readonly.update(cx, |h, cx| {
            h.last_deep_link = Some(summary);
            cx.notify();
        });
    }

    /// Executes a platform-agnostic Tray / Menu action model command.
    pub fn execute_tray_action(
        &mut self,
        action: TrayMenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dest) = tray_nav_destination(action) {
            let _ = self.navigate_destination(dest, window, cx);
            cx.notify();
            return;
        }
        match action {
            TrayMenuAction::TogglePause => {
                let current_paused = self
                    .service
                    .snapshot()
                    .map(|s| s.apps_paused)
                    .unwrap_or_else(|_| self.session.read(cx).apps_paused);
                let next = !current_paused;
                let _ = self
                    .service
                    .handle_lifecycle_event(LifecycleEvent::DoorPaused(next));
                self.refresh_all_stores(cx);
                self.refresh_host_readonly_store(cx);
                self.clamp_overlays_for_posture(cx);
                self.record_shell_hud_notice(
                    "cloak.door.pause_toggled",
                    "apps",
                    if next { "Apps paused" } else { "Apps resumed" },
                    if next {
                        "Connected apps paused."
                    } else {
                        "Connected apps resumed."
                    },
                    cx,
                );
            }
            TrayMenuAction::LockNow => {
                let _ = self
                    .service
                    .handle_lifecycle_event(LifecycleEvent::SessionLock);
                self.apply_hard_lock_teardown(window, cx);
            }
            TrayMenuAction::CheckUpdates => {
                let upd = self.service.readonly_host_snapshot().update_channel;
                let note = build_redacted_notification(
                    "cloak.updates.check",
                    "updates",
                    if upd.check_allowed {
                        "Signed update check ready"
                    } else {
                        "Update check blocked by privacy profile"
                    },
                    &upd.status_summary,
                    false,
                );
                self.host_readonly.update(cx, |h, cx| {
                    h.last_notification = Some(note);
                    cx.notify();
                });
                self.open_settings_at(SettingsAnchor::Updates, window, cx);
            }
            TrayMenuAction::Quit => {
                crate::spheres::chat::saved_work::request_quit(self.service.clone(), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Global Cloak shortcuts (Command Wheel / Quick Bar / sphere `⌘⌥1`..`⌘⌥7` / `⌘,`).
    pub(crate) fn try_handle_sphere_shortcut(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.handle_shell_shortcut(&ev.keystroke, window, cx) {
            return true;
        }
        let mods = ev.keystroke.modifiers;
        let primary = mods.platform || mods.control;
        if primary && !ev.is_held && !mods.shift && !self.is_quick_bar_open(cx) {
            match (mods.alt, ev.keystroke.key.as_str()) {
                (false, "n" | "1") => {
                    return self.dispatch_shell_command(ShellCommand::NewLocalChat, window, cx);
                }
                (false, key @ ("2" | "3" | "4")) => {
                    // 0.11.6 uses NEAR, the active private provider (Boundless by
                    // default), and anonymous zkAPI. A shortcut never sends a prompt.
                    let route = match key {
                        "2" => "near",
                        "3" => "tempo",
                        _ => "zkapi",
                    };
                    return self.start_cloud_mode(route, window, cx);
                }
                (true, "s") if self.active_sphere == CloakSphere::Chat && !self.help_open => {
                    self.chat_sidebar_toggle_seq = self.chat_sidebar_toggle_seq.saturating_add(1);
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        if primary && !mods.shift {
            match (mods.alt, ev.keystroke.key.as_str()) {
                (true, key) => {
                    let target = match key {
                        "1" => Some(CloakSphere::Chat),
                        "2" => Some(CloakSphere::Local),
                        "3" => Some(CloakSphere::Cloud),
                        "4" => Some(CloakSphere::Apps),
                        "5" => Some(CloakSphere::PrivateFunds),
                        "6" => Some(CloakSphere::Work),
                        "7" => Some(CloakSphere::Regents),
                        _ => None,
                    };
                    if let Some(sphere) = target {
                        self.select_sphere(sphere, window, cx);
                        return true;
                    }
                }
                (false, ",") => {
                    self.select_sphere(CloakSphere::Settings, window, cx);
                    return true;
                }
                (false, "[") => return self.navigate_back(window, cx),
                (false, "]") => return self.navigate_forward(window, cx),
                _ => {}
            }
        }
        false
    }
}

fn extract_safe_query_item_id(raw_url: &str) -> Option<String> {
    let before_frag = raw_url.split('#').next().unwrap_or(raw_url);
    let (_, query) = before_frag.split_once('?')?;
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if matches!(k.trim().to_ascii_lowercase().as_str(), "task" | "item") {
            let clean: String = v
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .take(64)
                .collect();
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

fn tray_nav_destination(action: TrayMenuAction) -> Option<CloakDestination> {
    let sphere = match action {
        TrayMenuAction::ShowChat => CloakSphere::Chat,
        TrayMenuAction::ShowLocal => CloakSphere::Local,
        TrayMenuAction::ShowCloud => CloakSphere::Cloud,
        TrayMenuAction::ShowApps => CloakSphere::Apps,
        TrayMenuAction::ShowPrivateFunds => CloakSphere::PrivateFunds,
        TrayMenuAction::ShowWork => CloakSphere::Work,
        TrayMenuAction::ShowRegents => CloakSphere::Regents,
        TrayMenuAction::ShowSettings => CloakSphere::Settings,
        _ => return None,
    };
    Some(default_destination_for_sphere(sphere))
}
