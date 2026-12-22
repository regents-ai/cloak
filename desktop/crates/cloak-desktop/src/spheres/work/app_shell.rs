//! Shared Work integration/app shell: posture gate, monotonic async slots,
//! per-window sub-panel registry, guarded blocking/picker runners, banners,
//! choice strips, and shared camelCase/snake_case JSON extraction helpers.

use super::super::schema::WorkTabId;
use super::super::state::WorkWorkbenchView;
use crate::state::{AbortSlot, AppSession, CancelTask, CloakSphere, GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_ui_kit::{InputCap, NoticeTone, PostureBanner};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkPosture {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
}

impl WorkPosture {
    pub(crate) fn from_session(s: &AppSession) -> Self {
        Self {
            policy_epoch: s.policy_epoch,
            service_generation: s.service_generation,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    pub(crate) fn from_snapshot(s: &ServiceSnapshot) -> Self {
        Self {
            policy_epoch: s.policy_epoch,
            service_generation: s.service_generation,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    pub(crate) fn cloud_allowed(self) -> bool {
        !self.offline && self.profile == SecurityProfile::PrivateCloud
    }

    pub(crate) fn is_online(self) -> bool {
        !self.locked && self.cloud_allowed()
    }

    pub(crate) fn links_allowed(self) -> bool {
        !self.locked && !self.offline && self.profile != SecurityProfile::LocalOnly
    }

    pub(crate) fn same_network_posture(self, other: Self) -> bool {
        !self.locked
            && self.policy_epoch == other.policy_epoch
            && self.service_generation == other.service_generation
            && self.profile == other.profile
            && self.offline == other.offline
    }

    pub(crate) fn same_proposal_posture(self, other: Self) -> bool {
        self.policy_epoch == other.policy_epoch
            && self.service_generation == other.service_generation
            && self.profile == other.profile
            && self.offline == other.offline
            && self.tor_available == other.tor_available
    }
}

pub(crate) fn session_cloud_allowed(s: &AppSession) -> bool {
    WorkPosture::from_session(s).cloud_allowed()
}

pub(crate) fn session_links_allowed(s: &AppSession) -> bool {
    WorkPosture::from_session(s).links_allowed()
}

/// Monotonic generation token + `AbortSlot` + busy flag shared across Work async lanes.
#[derive(Default)]
pub(crate) struct WorkAsyncSlot {
    pub gen_id: u64,
    pub busy: bool,
    pub abort: AbortSlot,
    pub task: Option<Task<()>>,
}

impl WorkAsyncSlot {
    pub(crate) fn new(gen_id: u64) -> Self {
        Self {
            gen_id,
            ..Default::default()
        }
    }

    pub(crate) fn cancel(&mut self) -> u64 {
        self.abort.abort_now();
        self.finish();
        self.gen_id = self.gen_id.saturating_add(1);
        self.gen_id
    }

    pub(crate) fn finish(&mut self) {
        self.busy = false;
        self.abort.disarm();
        self.task = None;
    }

    pub(crate) fn is_active(&self) -> bool {
        self.busy || self.abort.is_armed()
    }
}

/// Unified per-panel notice/warning/error banner state.
#[derive(Default)]
pub(crate) struct WorkNotices {
    pub error: Option<String>,
    pub warning: Option<String>,
    pub notice: Option<String>,
}

impl WorkNotices {
    pub(crate) fn succeed(&mut self, msg: impl Into<String>) {
        self.notice = Some(msg.into());
        self.error = None;
    }

    pub(crate) fn fail(&mut self, msg: impl Into<String>) {
        self.notice = None;
        self.error = Some(msg.into());
    }

    pub(crate) fn clear(&mut self) {
        self.error = None;
        self.warning = None;
        self.notice = None;
    }

    pub(crate) fn banners(&self, cx: &App) -> Vec<Div> {
        [
            (&self.error, NoticeTone::ErrorRed),
            (&self.warning, NoticeTone::SecurityOrange),
            (&self.notice, NoticeTone::InfoBlue),
        ]
        .into_iter()
        .filter_map(|(msg, tone)| {
            Some(
                PostureBanner::new(tone, msg.as_ref()?.clone())
                    .maybe_body(None)
                    .render(cx),
            )
        })
        .collect()
    }
}

/// Per-window entity registry for embedded Work sub-panels (`YukonPanelView`, `VisaPanelView`).
pub(crate) struct WindowPanelRegistry<V: 'static> {
    windows: BTreeMap<String, Entity<V>>,
}

impl<V: 'static> Default for WindowPanelRegistry<V> {
    fn default() -> Self {
        Self {
            windows: BTreeMap::new(),
        }
    }
}

impl<V: 'static> Global for WindowPanelRegistry<V> {}

impl<V: 'static> WindowPanelRegistry<V> {
    pub(crate) fn get(window_id: &str, cx: &App) -> Option<Entity<V>> {
        cx.try_global::<Self>()?.windows.get(window_id).cloned()
    }

    pub(crate) fn get_or_insert(
        window_id: &str,
        cx: &mut App,
        build: impl FnOnce(&mut Context<V>) -> V,
    ) -> Entity<V> {
        if let Some(existing) = Self::get(window_id, cx) {
            return existing;
        }
        let created = cx.new(build);
        cx.default_global::<Self>()
            .windows
            .insert(window_id.to_owned(), created.clone());
        created
    }

    pub(crate) fn bind_close(
        window_id: String,
        win_id: WindowId,
        owner: WeakEntity<V>,
        cx: &mut Context<V>,
        on_evict: fn(&mut V),
    ) -> Subscription {
        cx.on_window_closed(move |cx, closed| {
            if closed != win_id || !cx.has_global::<Self>() {
                return;
            }
            let matches = cx
                .global::<Self>()
                .windows
                .get(&window_id)
                .is_some_and(|panel| owner == *panel);
            if matches && let Some(panel) = cx.global_mut::<Self>().windows.remove(&window_id) {
                panel.update(cx, |v, _| on_evict(v));
            }
        })
    }
}

pub(crate) fn work_subview_visible(
    workspace: &WeakEntity<WorkspaceWindow>,
    work_view: &WeakEntity<WorkWorkbenchView>,
    tab: WorkTabId,
    cx: &App,
) -> bool {
    let sphere_vis = workspace.upgrade().is_none_or(|ws| {
        let w = ws.read(cx);
        w.active_sphere == CloakSphere::Work && !w.help_open
    });
    let tab_vis = work_view.upgrade().is_none_or(|wb| {
        let w = wb.read(cx);
        w.active_tab == tab && w.is_visible
    });
    sphere_vis && tab_vis
}

/// Runs a blocking closure on the service Tokio pool under `spawn_guarded` with an atomic cancel flag.
pub(crate) fn spawn_blocking_guarded<V: 'static, T: Send + 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot: &AbortSlot,
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    work: impl FnOnce(Arc<AtomicBool>) -> T + Send + 'static,
    apply: impl FnOnce(&mut V, Option<T>, &mut Context<V>) + 'static,
) -> bool {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let handle = service.runtime_bridge().handle();
    let abort: CancelTask = Box::new(move || cancel.store(true, Ordering::Release));
    spawn_guarded(
        view,
        cx,
        service,
        (slot, Some(abort)),
        current,
        async move { handle.spawn_blocking(move || work(flag)).await.ok() },
        apply,
    )
}

/// Prompts for a single file or directory under `spawn_guarded`.
pub(crate) fn spawn_path_picker<V: 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot: &AbortSlot,
    opts: PathPromptOptions,
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    on_pick: impl FnOnce(&mut V, Result<Option<PathBuf>, ()>, &mut Context<V>) + 'static,
) -> bool {
    let rx = cx.prompt_for_paths(opts);
    spawn_guarded(
        view,
        cx,
        service,
        (slot, None),
        current,
        rx,
        move |this, picked, cx| {
            let mapped = match picked {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                _ => Err(()),
            };
            on_pick(this, mapped, cx);
        },
    )
}

pub(crate) fn action_banner(
    id: impl Into<ElementId>,
    tone: NoticeTone,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    actions: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    PostureBanner::new(tone, title)
        .maybe_body(detail)
        .maybe_action(actions)
        .render(cx)
        .id(id)
}

pub(crate) fn choice_set<V: 'static, T: Copy + PartialEq + 'static>(
    id: &'static str,
    items: &[(T, &'static str)],
    active: T,
    set: fn(&mut V, T, &mut Context<V>),
    cx: &Context<V>,
) -> Div {
    let weak = cx.weak_entity();
    cloak_ui_kit::SectionTabs::choices(id, items, active, move |val, _, cx| {
        let _ = weak.update(cx, |this, cx| set(this, val, cx));
    })
}

pub(crate) fn nonblank(value: Option<&str>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty()).map(str::to_owned)
}

pub(crate) fn read_trimmed_opt(input: &Option<Entity<InputState>>, cx: &App) -> String {
    input
        .as_ref()
        .map(|e| e.read(cx).value().trim().to_owned())
        .unwrap_or_default()
}

pub(crate) fn read_textarea_opt(input: &Option<Entity<TextareaState>>, cx: &App) -> String {
    input
        .as_ref()
        .map(|e| e.read(cx).value().trim().to_owned())
        .unwrap_or_default()
}

pub(crate) fn capped_field<V: 'static>(
    w: &mut Window,
    cx: &mut Context<V>,
    placeholder: &'static str,
    cap: usize,
) -> Entity<InputState> {
    cx.new(|cx| InputCap::capped_input(w, cx, placeholder, cap))
}

// ── Shared camelCase/snake_case JSON extraction helpers ──────────────────────

pub(crate) fn jget<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.get(k).or_else(|| {
        let mut s = String::with_capacity(k.len() + 4);
        for c in k.chars() {
            if c.is_ascii_uppercase() {
                s.push('_');
                s.push(c.to_ascii_lowercase());
            } else {
                s.push(c);
            }
        }
        (s != k).then(|| v.get(&s)).flatten()
    })
}

pub(crate) fn vs(v: &Value, ks: &[&str]) -> Option<String> {
    ks.iter()
        .find_map(|k| jget(v, k)?.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn vu(v: &Value, ks: &[&str]) -> Option<u64> {
    ks.iter().find_map(|k| {
        jget(v, k).and_then(|c| c.as_u64().or_else(|| c.as_str()?.trim().parse().ok()))
    })
}

pub(crate) fn vb(v: &Value, ks: &[&str]) -> Option<bool> {
    ks.iter().find_map(|k| jget(v, k)?.as_bool())
}

pub(crate) fn js(v: &Value, k: &str) -> Option<String> {
    vs(v, &[k])
}

pub(crate) fn text_or(value: &Value, key: &str, default: &str) -> String {
    js(value, key).unwrap_or_else(|| default.to_owned())
}

pub(crate) fn jf(v: &Value, k: &str) -> Option<f64> {
    jget(v, k)?.as_f64().filter(|f| f.is_finite() && *f >= 0.0)
}

pub(crate) fn ju(v: &Value, k: &str) -> Option<u64> {
    vu(v, &[k])
}

pub(crate) fn jb(v: &Value, k: &str) -> bool {
    jget(v, k).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn obj<'a>(v: &'a Value, k: &str) -> &'a Value {
    jget(v, k).unwrap_or(&Value::Null)
}

pub(crate) fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    jget(v, k)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}
