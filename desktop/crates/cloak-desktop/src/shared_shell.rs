//! Window layout, commands and navigation state shared by the workspace and its views.

pub(crate) mod tray;
pub mod window_frame;

use crate::state::CloakSphere;
use cloak_core::security_profile::SecurityProfile;
use cloak_platform::chrome::{CloakDestination, ShellSecurityProfile};
use gpui_kit::{App, BorrowAppContext, Global, Pixels, Subscription, Window, WindowId};
use std::collections::{BTreeMap, BTreeSet, HashMap};

gpui_kit::actions!(
    cloak,
    [
        CloseWindow,
        QuitCloak,
        ShowSettings,
        FindInPage,
        HideApp,
        HideOtherApps,
        ShowAllApps,
        NewLocalChat,
        ToggleChatSidebar,
        TogglePopOutChat,
        MinimizeWindow,
        ZoomWindow,
        FocusMainWindow,
    ]
);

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

pub(crate) fn is_headless_cli_probe() -> bool {
    const FLAGS: &[&str] = &[
        "--smoke-window-json",
        "--perf-bench-json",
        "--wait-for-activation-json",
        "--bundle-probe-json",
        "--fixture-pilot",
    ];
    std::env::args_os().skip(1).any(|arg| {
        let s = arg.to_string_lossy();
        FLAGS
            .iter()
            .any(|f| s == *f || s.starts_with(&format!("{f}=")))
    })
}

const MAX_NAV_HISTORY: usize = 50;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum LayoutTier {
    Compact,
    Medium,
    Wide,
}

impl LayoutTier {
    pub(crate) fn from_viewport(width: Pixels, rem_size: Pixels) -> Self {
        let eff = f32::from(width) / (f32::from(rem_size) / 16.0).max(1.0);
        if eff < 640.0 {
            Self::Compact
        } else if eff < 1024.0 {
            Self::Medium
        } else {
            Self::Wide
        }
    }

    pub(crate) fn is_compact(self) -> bool {
        self == Self::Compact
    }

    pub(crate) fn is_narrow(self) -> bool {
        self != Self::Wide
    }
}

pub(crate) fn destination_sphere(dest: &CloakDestination) -> Option<CloakSphere> {
    match dest {
        CloakDestination::Chat { .. } | CloakDestination::Quill { .. } => Some(CloakSphere::Chat),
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

pub(crate) fn is_live_destination(dest: &CloakDestination, live_ids: &BTreeSet<String>) -> bool {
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
pub(crate) struct RouterGlobal {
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

    pub(crate) fn record_destination(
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

    pub(crate) fn set_current_destination(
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

    pub(crate) fn seed_current_destination(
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

    pub(crate) fn record_sphere_transition(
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

    pub(crate) fn record_sub_visit(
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

    pub(crate) fn prune_deleted_chat_visits(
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

    pub(crate) fn history_snapshot(window_id: &str, cx: &App) -> NavHistory {
        cx.try_global::<Self>()
            .and_then(|g| g.windows.get(window_id))
            .map(|st| st.history.clone())
            .unwrap_or_default()
    }

    pub(crate) fn step_history(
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

/// Window actions shared by views that do not own their parent window.
pub(crate) trait ShellHost {
    #[cfg(feature = "pack-regents-network")]
    fn tab_marker(
        &self,
        id: &str,
        label: &str,
        group: &'static str,
        current: bool,
        cx: &App,
    ) -> Option<gpui_kit::AnyElement>;
    #[cfg(feature = "pack-work-markets")]
    fn is_alive(&self) -> bool;
    #[cfg(feature = "pack-work-markets")]
    fn sphere_visible(&self, sphere: CloakSphere, cx: &App) -> Option<bool>;
    #[cfg(any(feature = "pack-work-markets", feature = "pack-regents-network"))]
    fn is_break_ui_active(&self, cx: &App) -> Option<bool>;
    fn show_agent_tooltips(&self, cx: &mut App) -> bool;
    fn pinned_sphere_apps(&self, cx: &App) -> BTreeSet<String>;
    fn toggle_sphere_pin(&self, key: String, cx: &mut App);
    #[cfg(any(
        feature = "pack-work-markets",
        feature = "pack-p2p-serving",
        feature = "pack-regents-network"
    ))]
    fn select_sphere(&self, sphere: CloakSphere, w: &mut Window, cx: &mut App);
    fn record_sub_navigation(&self, prev: CloakDestination, next: CloakDestination, cx: &mut App);
    fn navigate_with_return(
        &self,
        label: &'static str,
        return_dest: CloakDestination,
        target: CloakDestination,
        w: &mut Window,
        cx: &mut App,
    );
    fn open_settings_slug(&self, slug: &'static str, w: &mut Window, cx: &mut App);
    #[cfg(feature = "pack-p2p-serving")]
    fn open_local_models_with_return(
        &self,
        label: &'static str,
        return_url: &'static str,
        w: &mut Window,
        cx: &mut App,
    );
    #[cfg(feature = "pack-science-notebooks")]
    fn stage_pending_notebook_target(&self, doc_id: Option<String>, cx: &mut App);
    #[cfg(feature = "pack-work-markets")]
    fn activate_work_draft_if_eligible(&self, w: &mut Window, cx: &mut App) -> bool;
    #[cfg(feature = "pack-regents-network")]
    fn open_local_chat_draft_with_return(
        &self,
        thread_title: String,
        draft: String,
        return_dest: CloakDestination,
        w: &mut Window,
        cx: &mut App,
    ) -> Result<(), &'static str>;
}

pub(crate) type ShellHandle = std::rc::Rc<dyn ShellHost>;
