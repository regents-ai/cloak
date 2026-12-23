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

const MAX_NAV_HISTORY: usize = 50;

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

pub(crate) fn destination_sphere(dest: &CloakDestination) -> Option<CloakSphere> {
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

fn is_live_destination(dest: &CloakDestination, live_ids: &BTreeSet<String>) -> bool {
    !matches!(dest, CloakDestination::Chat { item_id: Some(tid) } if !live_ids.contains(tid))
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

fn is_destination_refinement(current: &CloakDestination, live: &CloakDestination) -> bool {
    match (current, live) {
        (CloakDestination::Chat { item_id: None }, CloakDestination::Chat { item_id: Some(_) }) => {
            true
        }
        (
            CloakDestination::Work {
                sub: a,
                item_id: None,
            },
            CloakDestination::Work {
                sub: b,
                item_id: Some(_),
            },
        ) => a == b,
        (
            CloakDestination::Regents {
                sub: a,
                item_id: None,
            },
            CloakDestination::Regents {
                sub: b,
                item_id: Some(_),
            },
        ) => a == b,
        _ => false,
    }
}

pub(crate) fn destination_back_label(dest: &CloakDestination, chat_title: Option<&str>) -> String {
    match dest {
        CloakDestination::Chat { .. } => {
            if let Some(title) = chat_title
                .map(str::trim)
                .filter(|t| !t.is_empty() && *t != "New Chat")
            {
                let short = cloak_ui_kit::Format::end_truncate(title, 24);
                format!("Chat · {short}")
            } else {
                "Chat".to_owned()
            }
        }
        CloakDestination::Local { sub } => {
            let name = match sub {
                LocalSubRoute::Overview => "Overview",
                LocalSubRoute::Models => "Models",
                LocalSubRoute::Benchmarks => "Benchmarks",
                LocalSubRoute::Swarm => "Swarm",
                LocalSubRoute::Files => "Library",
                LocalSubRoute::Websites => "Websites",
                LocalSubRoute::Notebooks => "Notebooks",
                LocalSubRoute::Recipes => "Recipes",
                LocalSubRoute::Voice => "Voice",
                LocalSubRoute::Media => "Media",
                LocalSubRoute::Inbox => "Inbox",
                LocalSubRoute::AiProfile => "AI Profile",
                LocalSubRoute::MemoryProjects => "Memory & Projects",
                LocalSubRoute::SecretsBroker => "Secrets & SSH",
                LocalSubRoute::OfflinePacks => "Offline Packs",
                LocalSubRoute::Archive => "Archive",
                LocalSubRoute::LocalAccess => "Local Access",
                LocalSubRoute::Skycloak => "Skycloak",
            };
            format!("Local · {name}")
        }
        CloakDestination::Cloud { sub } => {
            let name = match sub {
                CloudSubRoute::Overview => "Overview",
                CloudSubRoute::ZkApi => "Anon Inference",
                CloudSubRoute::Near => "NEAR AI",
                CloudSubRoute::Phala => "Phala",
                CloudSubRoute::Boundless => "Boundless",
                CloudSubRoute::Venice => "Venice",
                CloudSubRoute::Surplus => "Surplus",
                CloudSubRoute::Pearl => "Pearl",
                CloudSubRoute::PearlModels => "Pearl models",
                CloudSubRoute::PearlPlayground => "Pearl playground",
                CloudSubRoute::PearlSpending => "Pearl spending & receipts",
                CloudSubRoute::PearlAgents => "Pearl coding agents",
                CloudSubRoute::Prime => "Prime",
                CloudSubRoute::OpenRouter => "OpenRouter",
                CloudSubRoute::Engy => "Engy",
                CloudSubRoute::DeepInfra => "DeepInfra",
                CloudSubRoute::AkashMl => "AkashML",
                CloudSubRoute::Dolphin => "Dolphin",
                CloudSubRoute::Fireworks => "Fireworks",
                CloudSubRoute::Lutheos => "Lutheos",
                CloudSubRoute::Morph => "Morph",
                CloudSubRoute::Malibu => "Malibu",
                CloudSubRoute::Antseed => "Antseed",
                CloudSubRoute::Chutes => "Chutes",
                CloudSubRoute::Orbio => "Orbio",
                CloudSubRoute::OpenGradient => "OpenGradient",
                CloudSubRoute::Blackthorn => "Blackthorn",
                CloudSubRoute::Gray => "Gray.ai",
                CloudSubRoute::Activity => "Activity",
            };
            format!("Cloud · {name}")
        }
        CloakDestination::Apps { sub } => {
            let name = match sub {
                AppsSubRoute::AppsAndRules => "Apps & Rules",
                AppsSubRoute::AgentHome => "Agent Home",
                AppsSubRoute::LiveActivity => "Live Activity",
                AppsSubRoute::McpHub => "MCP Hub",
                AppsSubRoute::Permissions => "Permissions",
            };
            format!("Connected Apps · {name}")
        }
        CloakDestination::PrivateFunds { sub } => {
            let name = match sub {
                PrivateFundsSubRoute::Overview => "Overview",
                PrivateFundsSubRoute::PrivacyPools => "Privacy Pools",
                PrivateFundsSubRoute::Railgun => "RAILGUN",
                PrivateFundsSubRoute::Zcash => "Zcash",
                PrivateFundsSubRoute::PqaiEthereum => "PQAI Ethereum",
                PrivateFundsSubRoute::Aztec => "Aztec",
                PrivateFundsSubRoute::Tacit => "Tacit",
                PrivateFundsSubRoute::Seal => "SEAL",
                PrivateFundsSubRoute::Zama => "Zama",
                PrivateFundsSubRoute::Monerium => "Monerium",
                PrivateFundsSubRoute::GnosisVpn => "Gnosis VPN",
                PrivateFundsSubRoute::HardwareCustody => "Signer & DeFi",
            };
            format!("Private Funds · {name}")
        }
        CloakDestination::Work { sub, item_id } => {
            let name = match sub {
                WorkSubRoute::Overview => "Overview",
                WorkSubRoute::Darkbloom => "Darkbloom",
                WorkSubRoute::Antseed => "Antseed",
                WorkSubRoute::Malibu => "Malibu",
                WorkSubRoute::Taskmarket => "Taskmarket",
                WorkSubRoute::Poidh => "POIDH",
                WorkSubRoute::Arkhai => "Arkhai",
                WorkSubRoute::Yukon => "Yukon",
                WorkSubRoute::Bio => "Bio & Molecule",
                WorkSubRoute::Imd => "IMD",
                WorkSubRoute::Visa => "Visa",
            };
            if *sub == WorkSubRoute::Antseed
                && let Some(sub_tab) = item_id.as_deref()
            {
                let sub_label = match sub_tab {
                    "colony" => Some("Colony"),
                    "network" => Some("Network"),
                    "use" => Some("Use"),
                    "serve" => Some("Serve"),
                    "ants" => Some("ANTS"),
                    _ => None,
                };
                if let Some(lbl) = sub_label {
                    return format!("Work · Antseed · {lbl}");
                }
            }
            format!("Work · {name}")
        }
        CloakDestination::Regents { sub, .. } => {
            let name = match sub {
                RegentsSubRoute::Gallery | RegentsSubRoute::Today => "All Apps",
                RegentsSubRoute::Keyfleet => "Keyfleet",
                RegentsSubRoute::Patchbay => "Patchbay",
                RegentsSubRoute::Siwa => "SIWA",
                RegentsSubRoute::Autolaunch => "Autolaunch",
                RegentsSubRoute::Techtree => "Techtree",
                RegentsSubRoute::Chainagent => "Chainagent",
                RegentsSubRoute::Defend => "Defend",
                RegentsSubRoute::Protocol => "Protocol",
                RegentsSubRoute::Companion => "Phone Companion",
            };
            format!("Regents · {name}")
        }
        CloakDestination::Settings { sub } => {
            let name = match sub {
                SettingsSubRoute::General => "General",
                SettingsSubRoute::RemoteHosts => "Remote Hosts",
                SettingsSubRoute::Interface => "Interface",
                SettingsSubRoute::Themes => "Themes",
                SettingsSubRoute::Shortcuts => "Shortcuts",
                SettingsSubRoute::Notifications => "Notifications",
                SettingsSubRoute::StatusAndProofs => "Status & Proofs",
                SettingsSubRoute::Advanced => "Advanced",
                SettingsSubRoute::Developer => "Developer",
                SettingsSubRoute::Feedback => "Feedback",
            };
            format!("Settings · {name}")
        }
        CloakDestination::Help { .. } => "Cloak Guide".to_owned(),
        CloakDestination::OAuthCallbackRedacted { .. } => "Settings".to_owned(),
    }
}

impl NavHistory {
    pub fn seed_current(&mut self, live: CloakDestination) {
        if self.current.is_none()
            || self
                .current
                .as_ref()
                .is_some_and(|cur| is_destination_refinement(cur, &live))
        {
            if let Some(sphere) = destination_sphere(&live) {
                self.recent_by_sphere.insert(sphere, live.clone());
            }
            self.current = Some(live);
        }
    }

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

    pub fn record_transition(&mut self, prev: CloakDestination, next: CloakDestination) {
        if prev == next {
            self.seed_current(next);
            return;
        }
        self.seed_current(prev.clone());
        if self.current.as_ref() != Some(&prev) {
            self.record_visit(prev);
        }
        self.record_visit(next);
    }

    pub fn step(&mut self, forward: bool) -> Option<CloakDestination> {
        self.step_matching(forward, |_| true)
    }

    pub fn step_matching(
        &mut self,
        forward: bool,
        mut allowed: impl FnMut(&CloakDestination) -> bool,
    ) -> Option<CloakDestination> {
        let (src, rev) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let target_idx = src.iter().rposition(&mut allowed)?;
        let next = src.remove(target_idx);
        src.truncate(target_idx);
        if let Some(prev) = self.current.replace(next.clone()) {
            push_visit(rev, prev);
        }
        if let Some(sphere) = destination_sphere(&next) {
            self.recent_by_sphere.insert(sphere, next.clone());
        }
        Some(next)
    }

    /// Removes every visit referencing a deleted chat thread from back/forward/recent stacks
    /// and clears a deleted current thread ID so Back/Forward can never revisit a ghost thread.
    pub fn prune_deleted_chat_visits(&mut self, live_ids: &BTreeSet<String>) -> usize {
        let mut pruned = 0;
        for stack in [&mut self.back, &mut self.forward] {
            let before = stack.len();
            stack.retain(|d| is_live_destination(d, live_ids));
            pruned += before - stack.len();
            stack.dedup();
        }
        let before = self.recent_by_sphere.len();
        self.recent_by_sphere
            .retain(|s, d| *s != CloakSphere::Chat || is_live_destination(d, live_ids));
        pruned += before - self.recent_by_sphere.len();

        if self
            .current
            .as_ref()
            .is_some_and(|c| !is_live_destination(c, live_ids))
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

pub fn latest_destination(cx: &App) -> Option<(u64, CloakDestination)> {
    cx.try_global::<RouterGlobal>()
        .and_then(|g| g.latest.clone())
}

pub fn latest_destination_for_window(window_id: &str, cx: &App) -> Option<(u64, CloakDestination)> {
    cx.try_global::<RouterGlobal>()?
        .windows
        .get(window_id)?
        .last_destination
        .clone()
}

pub(crate) fn consume_destination_for_window(
    window_id: &str,
    cx: &mut App,
    matches_sphere: impl FnOnce(&CloakDestination) -> bool,
) -> Option<CloakDestination> {
    let st = cx.try_global::<RouterGlobal>()?.windows.get(window_id)?;
    let (seq, dest) = st.last_destination.clone()?;
    if seq <= st.consumed_nav_seq || !matches_sphere(&dest) {
        return None;
    }
    cx.update_global::<RouterGlobal, _>(|g, _| {
        if let Some(w) = g.windows.get_mut(window_id) {
            w.consumed_nav_seq = w.consumed_nav_seq.max(seq);
        }
    });
    Some(dest)
}

impl RouterGlobal {
    fn ensure_bound(window_id: &str, window: &mut Window, cx: &mut App) {
        let live_id = window.window_handle().window_id();
        if cx
            .default_global::<Self>()
            .windows
            .get(window_id)
            .is_some_and(|st| st.bound_window_id == Some(live_id))
        {
            return;
        }
        let key = window_id.to_owned();
        let sub = cx.on_window_closed(move |cx, closed| {
            if closed != live_id
                || !cx
                    .try_global::<Self>()
                    .and_then(|g| g.windows.get(&key))
                    .is_some_and(|st| st.bound_window_id == Some(closed))
            {
                return;
            }
            cx.update_global::<Self, _>(|g, _| {
                let removed = g.windows.remove(&key).and_then(|w| w.last_destination);
                if g.windows.is_empty() || removed.map(|d| d.0) == g.latest.as_ref().map(|d| d.0) {
                    g.latest = g
                        .windows
                        .values()
                        .filter_map(|w| w.last_destination.as_ref())
                        .max_by_key(|(s, _)| *s)
                        .cloned();
                }
            });
        });
        let entry = cx
            .global_mut::<Self>()
            .windows
            .entry(window_id.to_owned())
            .or_default();
        entry.bound_window_id = Some(live_id);
        entry._close_sub = Some(sub);
    }

    fn record_destination(
        window_id: &str,
        prev_live: Option<CloakDestination>,
        dest: CloakDestination,
        push_history: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> u64 {
        Self::ensure_bound(window_id, window, cx);
        cx.update_global::<Self, u64>(|g, _| {
            g.nav_seq = g.nav_seq.saturating_add(1);
            let seq = g.nav_seq;
            g.latest = Some((seq, dest.clone()));
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            entry.last_destination = Some((seq, dest.clone()));
            if push_history {
                if let Some(prev) = prev_live {
                    entry.history.seed_current(prev);
                }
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
        Self::ensure_bound(window_id, window, cx);
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            if let Some(sphere) = destination_sphere(&dest) {
                entry.history.recent_by_sphere.insert(sphere, dest.clone());
            }
            entry.history.current = Some(dest);
        });
    }

    fn seed_current_destination(
        window_id: &str,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_bound(window_id, window, cx);
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            entry.history.seed_current(dest);
        });
    }

    fn record_sphere_transition(
        window_id: &str,
        prev: CloakDestination,
        next: CloakDestination,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_bound(window_id, window, cx);
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            entry.history.record_transition(prev, next);
        });
    }

    fn record_sub_visit(
        window_id: &str,
        prev: CloakDestination,
        next: CloakDestination,
        cx: &mut App,
    ) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.update_global::<Self, _>(|g, _| {
            let entry = g.windows.entry(window_id.to_owned()).or_default();
            entry.history.record_transition(prev, next);
        });
    }

    fn prune_deleted_chat_visits(
        window_id: &str,
        live_ids: &BTreeSet<String>,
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
            let fallback = CloakDestination::Chat { item_id: None };
            if let Some((_, d)) = st.last_destination.as_mut()
                && !is_live_destination(d, live_ids)
            {
                *d = fallback.clone();
            }
            if let Some((s, d)) = g.latest.as_mut()
                && own_seq == Some(*s)
                && !is_live_destination(d, live_ids)
            {
                *d = fallback;
            }
            st.history.prune_deleted_chat_visits(live_ids)
        })
    }

    fn history_snapshot(window_id: &str, cx: &App) -> NavHistory {
        cx.try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .map(|st| st.history.clone())
            .unwrap_or_default()
    }

    fn step_history(
        window_id: &str,
        forward: bool,
        allowed: impl FnMut(&CloakDestination) -> bool,
        cx: &mut App,
    ) -> Option<CloakDestination> {
        cx.has_global::<Self>().then_some(()).and_then(|_| {
            cx.update_global::<Self, _>(|g, _| {
                g.windows
                    .get_mut(window_id)
                    .and_then(|st| st.history.step_matching(forward, allowed))
            })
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

    pub fn prune_deleted_chat_visits(
        &mut self,
        live_ids: &BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> usize {
        RouterGlobal::prune_deleted_chat_visits(&self.window_id, live_ids, cx)
    }

    pub fn sync_live_chat_nav_history(&mut self, cx: &mut Context<Self>) -> usize {
        let live = self.live_chat_thread_ids();
        self.prune_deleted_chat_visits(&live, cx)
    }

    pub(crate) fn destination_for_sphere(
        &self,
        sphere: CloakSphere,
        cx: &Context<Self>,
    ) -> CloakDestination {
        match sphere {
            CloakSphere::Chat => {
                let tid = self.service.workspace_agent_snapshot().active_thread_id;
                CloakDestination::Chat {
                    item_id: (!tid.is_empty()).then_some(tid),
                }
            }
            CloakSphere::Local => self.current_local_destination(cx),
            CloakSphere::Cloud => self.current_cloud_destination(cx),
            CloakSphere::Apps => self.current_apps_destination(cx),
            CloakSphere::PrivateFunds => self.current_private_funds_destination(cx),
            CloakSphere::Work => self.current_work_destination(cx),
            CloakSphere::Regents => self.current_regents_destination(cx),
            CloakSphere::Settings => self.current_settings_destination(cx),
        }
    }

    pub(crate) fn current_destination(&self, cx: &Context<Self>) -> CloakDestination {
        if self.help_open {
            return CloakDestination::Help {
                page_key: (!self.help_active_key.is_empty()).then(|| self.help_active_key.clone()),
                anchor: None,
            };
        }
        self.destination_for_sphere(self.active_sphere, cx)
    }

    pub(crate) fn is_destination_visible(
        &self,
        dest: &CloakDestination,
        hidden: &BTreeSet<String>,
    ) -> bool {
        match destination_sphere(dest) {
            Some(sphere) if sphere != CloakSphere::Chat && sphere != CloakSphere::Settings => {
                !hidden.contains(sphere.id())
            }
            _ => true,
        }
    }

    pub(crate) fn record_sub_navigation(
        &mut self,
        prev: CloakDestination,
        next: CloakDestination,
        cx: &mut Context<Self>,
    ) {
        if prev == next {
            return;
        }
        self.return_link = None;
        RouterGlobal::record_sub_visit(&self.window_id, prev, next, cx);
        cx.notify();
    }

    pub(crate) fn sync_current_nav_destination(
        &mut self,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        RouterGlobal::set_current_destination(&self.window_id, dest, window, cx);
    }

    pub(crate) fn seed_current_nav_destination(
        &mut self,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        RouterGlobal::seed_current_destination(&self.window_id, dest, window, cx);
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
        self.return_link = None;
        self.navigate_history(true, window, cx)
    }

    fn navigate_history(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_live_chat_nav_history(cx);
        let hidden = self.settings_hidden_spheres(cx);
        RouterGlobal::step_history(
            &self.window_id,
            forward,
            |dest| self.is_destination_visible(dest, &hidden),
            cx,
        )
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

    pub(crate) fn teardown_private_funds_lifecycle(&mut self, cx: &mut Context<Self>) {
        let _ = self
            .service
            .handle_lifecycle_event(LifecycleEvent::LeavePrivateFunds);
        self.active_review = None;
        self.teardown_private_funds_on_leave(cx);
        self.refresh_all_stores(cx);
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
        let prev = self.active_sphere;
        let prev_dest = record_history.then(|| self.current_destination(cx));
        self.close_transient_popovers();
        if prev != CloakSphere::PrivateFunds {
            self.private_unlock.last_non_private = prev;
        }
        if prev == CloakSphere::PrivateFunds && target != CloakSphere::PrivateFunds {
            if self.session.read(cx).private_locked() {
                self.cancel_pending_presence_task(Some(cx));
            }
            self.teardown_private_funds_lifecycle(cx);
        }
        if target == CloakSphere::PrivateFunds {
            let _ = self.service.expire_private_unlock_if_due();
            self.refresh_all_stores(cx);
        }
        if target == CloakSphere::Settings
            && self.session.read(cx).locked
            && !matches!(self.settings_presentation, Presentation::Inline)
        {
            self.settings_presentation = Presentation::AfterUnlock;
        }
        if self.help_open {
            self.help_open = false;
            self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
        }
        if target == CloakSphere::Settings && self.show_settings_window(window, cx) {
            return;
        }
        self.active_sphere = target;
        self.saved_work
            .update(cx, |e, _| e.chat_visible = target == CloakSphere::Chat);
        self.sync_live_chat_nav_history(cx);
        if let Some(prev_dest) = prev_dest {
            if prev != target {
                self.return_link = None;
            }
            let next_dest = self.destination_for_sphere(target, cx);
            RouterGlobal::record_sphere_transition(
                &self.window_id,
                prev_dest,
                next_dest,
                window,
                cx,
            );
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

    pub fn poll_activation_signal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sig) = self
            .instance_lock
            .as_ref()
            .and_then(|l| l.take_activation_signal())
        else {
            return false;
        };
        cx.activate(true);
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

    pub fn present_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.external_navigation_blocked(cx) {
            return false;
        }
        let _ = self.service.handle_deep_link("cloak://settings");
        self.dismiss_shell_overlays(window, cx);
        self.select_sphere(CloakSphere::Settings, window, cx);
        true
    }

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

    pub fn navigate_destination(
        &mut self,
        dest: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.return_link = None;
        self.navigate_destination_inner(dest, true, window, cx)
    }

    fn navigate_destination_inner(
        &mut self,
        mut dest: CloakDestination,
        push_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let prev_live = push_history.then(|| self.current_destination(cx));
        self.dismiss_shell_overlays(window, cx);
        let live = self.live_chat_thread_ids();
        self.prune_deleted_chat_visits(&live, cx);
        if !is_live_destination(&dest, &live) {
            dest = CloakDestination::Chat { item_id: None };
        }
        let (sphere, slug) = match &dest {
            CloakDestination::Chat { item_id } => {
                if let Some(tid) = item_id.as_deref() {
                    self.saved_work.update(cx, |e, cx| e.sync(window, cx));
                    let _ = self.service.workspace_select_thread(tid);
                    self.bind_chat_thread(tid, window, cx);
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
                let resolved = match page_key.as_deref() {
                    Some(raw) => match self.help_catalog.resolve_page_key(raw) {
                        Some(m) => Some(m.key.clone()),
                        None => {
                            return self.reject_deep_link(
                                format!("Offline guide topic not found ({raw})."),
                                cx,
                            );
                        }
                    },
                    None => None,
                };
                let lbl = resolved.as_deref().unwrap_or("default");
                self.set_deep_link_notice(format!("Deep link routed to Help ({lbl})"), cx);
                let norm = CloakDestination::Help {
                    page_key: resolved.clone(),
                    anchor: anchor.clone(),
                };
                RouterGlobal::record_destination(
                    &self.window_id,
                    prev_live,
                    norm,
                    push_history,
                    window,
                    cx,
                );
                if self.active_sphere == CloakSphere::PrivateFunds {
                    self.teardown_private_funds_lifecycle(cx);
                }
                self.open_help_guide_at(resolved.as_deref(), anchor.clone(), window, cx);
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
                RouterGlobal::record_destination(
                    &self.window_id,
                    prev_live,
                    dest,
                    push_history,
                    window,
                    cx,
                );
                if is_monerium {
                    self.select_sphere_inner(CloakSphere::PrivateFunds, false, window, cx);
                    self.handle_monerium_oauth_deep_link(window, cx);
                } else {
                    self.select_sphere_inner(CloakSphere::Settings, false, window, cx);
                }
                return true;
            }
        };
        let sub = match dest
            .item_id()
            .filter(|_| matches!(sphere, CloakSphere::Work | CloakSphere::Regents))
        {
            Some(id) => {
                self.session.update(cx, |s, cx| {
                    s.last_notice = Some(format!(
                        "Opened {} ({slug}) item {id}.",
                        sphere.full_title()
                    ));
                    cx.notify();
                });
                format!("{slug}/{id}")
            }
            None => slug.to_owned(),
        };
        self.set_deep_link_notice(
            format!("Deep link routed to {} ({sub})", sphere.full_title()),
            cx,
        );
        if let CloakDestination::Settings { sub } = &dest
            && !matches!(self.settings_presentation, Presentation::Inline)
        {
            self.select_settings_tab(*sub, cx);
        } else {
            RouterGlobal::record_destination(
                &self.window_id,
                prev_live,
                dest,
                push_history,
                window,
                cx,
            );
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

    pub fn dispatch_shell_command(
        &mut self,
        cmd: ShellCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.bind_shell_overlay_window_close(window, cx);
        let locked =
            self.session.read(cx).locked || self.service.snapshot().map_or(true, |s| s.locked);
        let preview = self.is_any_break_ui_active(cx)
            && !matches!(cmd, ShellCommand::Navigate(_) | ShellCommand::Quit);
        if (locked || preview) && !matches!(cmd, ShellCommand::LockNow) {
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
            ShellCommand::SetSecurityProfile(p) => self.exec_set_security_profile(p, window, cx),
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

    fn exec_set_security_profile(
        &mut self,
        profile: ShellSecurityProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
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
        let event = LifecycleEvent::SecurityProfileChanged(to_core_profile(profile));
        if let Err(err) = self.service.handle_lifecycle_event(event) {
            self.record_shell_hud_notice(
                "cloak.profile.error",
                "privacy",
                "Security Profile unchanged",
                &format!("Could not update Security Profile: {err}"),
                cx,
            );
            return false;
        }
        self.refresh_all_stores(cx);
        self.refresh_host_readonly_store(cx);
        self.clamp_overlays_for_posture(cx);
        let label = match profile {
            ShellSecurityProfile::LocalOnly => "Local only",
            ShellSecurityProfile::AnonCloud => "Anon only",
            ShellSecurityProfile::PrivateCloud => "Normal Web",
        };
        self.record_shell_hud_notice(
            "cloak.profile.changed",
            "privacy",
            "Connections updated",
            &format!("Connections set to {label}."),
            cx,
        );
        true
    }

    pub fn dispatch_wheel_action(
        &mut self,
        action_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        ShellCommand::from_wheel_action(action_id)
            .is_some_and(|cmd| self.dispatch_shell_command(cmd, window, cx))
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
                let paused = self
                    .service
                    .snapshot()
                    .map(|s| s.apps_paused)
                    .unwrap_or_else(|_| self.session.read(cx).apps_paused);
                let next = !paused;
                let res = self
                    .service
                    .handle_lifecycle_event(LifecycleEvent::DoorPaused(next));
                self.refresh_all_stores(cx);
                self.refresh_host_readonly_store(cx);
                self.clamp_overlays_for_posture(cx);
                let (title, msg) = match res {
                    Ok(_) if next => ("Apps paused", "Connected apps paused."),
                    Ok(_) => ("Apps resumed", "Connected apps resumed."),
                    Err(_) if self.service.door_gateway_snapshot().pause_save_pending => (
                        "Pause not saved",
                        "Apps are paused. Retry saving in Connected Apps before restarting.",
                    ),
                    Err(_) => (
                        "Could not change access",
                        "Check Connected Apps and try again.",
                    ),
                };
                self.record_shell_hud_notice("cloak.door.pause_toggled", "apps", title, msg, cx);
            }
            TrayMenuAction::LockNow => {
                let _ = self
                    .service
                    .handle_lifecycle_event(LifecycleEvent::SessionLock);
                self.refresh_all_stores(cx);
                if self.session.read(cx).locked {
                    self.apply_hard_lock_teardown(window, cx);
                } else {
                    self.teardown_private_funds_on_leave(cx);
                    self.refresh_host_readonly_store(cx);
                }
            }
            TrayMenuAction::CheckUpdates => {
                let upd = self.service.readonly_host_snapshot().update_channel;
                let title = if upd.check_allowed {
                    "Signed update check ready"
                } else {
                    "Update check blocked by privacy profile"
                };
                let note = build_redacted_notification(
                    "cloak.updates.check",
                    "updates",
                    title,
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
        let primary = (mods.platform || mods.control) && !mods.shift;
        if !primary {
            return false;
        }
        let key = ev.keystroke.key.as_str();
        if !ev.is_held && !self.is_quick_bar_open(cx) && !self.is_any_break_ui_active(cx) {
            match (mods.alt, key) {
                (false, "n" | "1") => {
                    return self.dispatch_shell_command(ShellCommand::NewLocalChat, window, cx);
                }
                (false, "2" | "3" | "4") => {
                    let route = match key {
                        "2" => "near",
                        "3" => "tempo",
                        _ => "zkapi",
                    };
                    return self.start_cloud_mode(route, window, cx);
                }
                (true, "s") if self.active_sphere == CloakSphere::Chat && !self.help_open => {
                    self.toggle_chat_sidebar(cx);
                    return true;
                }
                _ => {}
            }
        }
        const ALT_SPHERES: [(&str, CloakSphere); 7] = [
            ("1", CloakSphere::Chat),
            ("2", CloakSphere::Local),
            ("3", CloakSphere::Cloud),
            ("4", CloakSphere::Apps),
            ("5", CloakSphere::PrivateFunds),
            ("6", CloakSphere::Work),
            ("7", CloakSphere::Regents),
        ];
        match (mods.alt, key) {
            (true, k) => {
                if let Some((_, sphere)) = ALT_SPHERES.into_iter().find(|(c, _)| *c == k) {
                    self.select_sphere(sphere, window, cx);
                    return true;
                }
            }
            (false, ",") => {
                self.select_sphere(CloakSphere::Settings, window, cx);
                return true;
            }
            (false, "[") => return self.navigate_back_button(window, cx),
            (false, "]") => {
                if self.help_open && self.help_can_go_forward(cx) {
                    self.help_go_forward(cx);
                    return true;
                }
                return self.navigate_forward(window, cx);
            }
            _ => {}
        }
        false
    }
}

fn extract_safe_query_item_id(raw_url: &str) -> Option<String> {
    let (_, query) = raw_url
        .split('#')
        .next()
        .unwrap_or(raw_url)
        .split_once('?')?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        matches!(k.trim().to_ascii_lowercase().as_str(), "task" | "item")
            .then(|| {
                v.trim()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    .take(64)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
    })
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
