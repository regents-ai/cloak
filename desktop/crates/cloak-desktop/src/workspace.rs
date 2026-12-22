//! Main GPUI Kit 1.1 workspace shell, sidebar navigation, top status bar, and event-driven
//! service wakeup loop (zero polling timers, zero AB-BA subscriber/service lock inversions).

use crate::onboarding::{OnboardingInit, OnboardingState};
use crate::router::destination_sphere;
use crate::spheres::chat::saved_work::{CloseWindow, SavedWork, ShowSettings, request_quit};
use crate::spheres::settings::{AppIconVisibility, Presentation, SettingsAnchor};
use crate::state::{
    AppSession, ChatStore, CloakSphere, FundsStore, HostReadOnlyStore, InboxStore,
    PreferencesStore, ReviewSession,
};
use crate::window_frame::{MAIN_WINDOW_FRAME, PersistedWindowFrame, save_window_frame_atomic};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::{DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_desktop_service::{
    ContextPermissionPromptDto, DesktopService, EventSubscriber, LifecycleEvent,
    OfflineGuideCatalog, ServiceEventKind, ServiceSnapshot, SingleInstanceLock, TrayMenuAction,
};
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, RegentsSubRoute, ShellCommand};
use cloak_platform::{
    NativeNotificationSink, NativeTrayConfig, NativeTrayHandle, PlatformError, TrayAction,
    TrayMenuState, TrayStatus, evaluate_signed_updater_gate,
};
use cloak_preferences::{PreferenceStatus, ResolveRequest};
use cloak_ui_kit::{
    AgentDetailsSpec, BrandMark, BreakUiHarness, BreakUiMode, Btn, ElementTier, EmptyState, Format,
    InputCap, LucideIcon, NoticeTone, SHOW_BREAK_UI, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wallet_clear_sign_core::ReviewSemantics;

const MAX_ACTIVATIONS_PER_WAKE: usize = 64;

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

    fn rail_width(self, compact: bool) -> f32 {
        match self {
            Self::Compact => 184.,
            Self::Medium => 56.,
            Self::Wide if compact => 64.,
            Self::Wide => 72.,
        }
    }

    pub(crate) fn is_compact(self) -> bool {
        self == Self::Compact
    }

    pub(crate) fn is_narrow(self) -> bool {
        self != Self::Wide
    }
}

const CLOAKDOOR_AGENT_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "workspace.cloakdoor.status",
    tier: ElementTier::Action,
    boundary: "Loopback-only gateway (127.0.0.1); enforces SecurityProfile and PolicyEpoch",
    mcp_tools: &[
        "cloak_get_profile",
        "cloak_get_projects",
        "cloak_search_library",
    ],
};

const SECURITY_PROFILE_AGENT_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "workspace.security_profile",
    tier: ElementTier::Action,
    boundary: "Global posture switch; read-only for agents (modifySecurityPosture blocked)",
    mcp_tools: &["cloak_get_profile"],
};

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

fn is_interactive_host(service: &DesktopService) -> bool {
    !cfg!(test) && !service.is_fixture_mode() && !is_headless_cli_probe()
}

#[derive(Default)]
struct StartupNativeHotkeysGlobal {
    targets: BTreeMap<WindowId, (AnyWindowHandle, WeakEntity<WorkspaceWindow>)>,
    task: Option<Task<()>>,
}

impl Global for StartupNativeHotkeysGlobal {}

#[derive(Default)]
struct NotificationDedupeGlobal {
    last_reply_seq: u64,
}

impl Global for NotificationDedupeGlobal {}

pub(crate) fn any_workspace_entity(cx: &App) -> Option<Entity<WorkspaceWindow>> {
    cx.try_global::<StartupNativeHotkeysGlobal>()
        .and_then(|g| g.targets.values().find_map(|(_, w)| w.upgrade()))
}

pub(crate) fn pick_live_workspace_target(
    cx: &mut App,
) -> Option<(AnyWindowHandle, WeakEntity<WorkspaceWindow>)> {
    let targets: Vec<_> = cx
        .try_global::<StartupNativeHotkeysGlobal>()
        .map(|g| g.targets.values().cloned().collect())
        .unwrap_or_default();
    let live: Vec<_> = targets
        .into_iter()
        .filter(|(h, w)| w.upgrade().is_some() && cx.update_window(*h, |_, _, _| ()).is_ok())
        .collect();
    live.iter()
        .find(|(h, _)| {
            cx.update_window(*h, |_, w, _| w.is_window_active())
                .unwrap_or(false)
        })
        .or_else(|| live.first())
        .cloned()
}

pub fn has_live_workspace_window(cx: &mut App) -> bool {
    pick_live_workspace_target(cx).is_some()
}

#[derive(Default)]
struct PendingTrayActionGlobal(Option<TrayAction>);
impl Global for PendingTrayActionGlobal {}

type ClosedWindowTrayHandler = Arc<dyn Fn(TrayAction, &mut App) + Send + Sync>;

#[derive(Default)]
struct ClosedWindowTrayHandlerGlobal(Option<ClosedWindowTrayHandler>);
impl Global for ClosedWindowTrayHandlerGlobal {}

pub fn set_closed_window_tray_handler(handler: Option<ClosedWindowTrayHandler>, cx: &mut App) {
    if handler.is_none() && !cx.has_global::<ClosedWindowTrayHandlerGlobal>() {
        return;
    }
    cx.default_global::<ClosedWindowTrayHandlerGlobal>().0 = handler;
}

pub fn set_pending_tray_action(action: Option<TrayAction>, cx: &mut App) {
    if action.is_none() && !cx.has_global::<PendingTrayActionGlobal>() {
        return;
    }
    cx.default_global::<PendingTrayActionGlobal>().0 = action;
}

pub fn take_pending_tray_action(cx: &mut App) -> Option<TrayAction> {
    cx.try_global::<PendingTrayActionGlobal>()
        .and_then(|g| g.0)
        .and_then(|_| cx.default_global::<PendingTrayActionGlobal>().0.take())
}

pub fn dispatch_tray_action_on_app(action: TrayAction, cx: &mut App) {
    if let Some((handle, ent)) = pick_live_workspace_target(cx) {
        let queued = take_pending_tray_action(cx);
        let _ = cx.update_window(handle, |_, window, cx| {
            let _ = ent.update(cx, |this, cx| {
                if let Some(prev) = queued {
                    this.dispatch_native_tray_action(prev, window, cx);
                }
                this.dispatch_native_tray_action(action, window, cx);
            });
        });
    } else if let Some(handler) = cx
        .try_global::<ClosedWindowTrayHandlerGlobal>()
        .and_then(|g| g.0.clone())
    {
        handler(action, cx);
    } else if matches!(action, TrayAction::Quit | TrayAction::LockNow) {
        set_pending_tray_action(None, cx);
        crate::updater::cancel_active_update(None, cx);
        if action == TrayAction::Quit {
            teardown_native_tray(cx);
            if !cfg!(test) {
                cx.quit();
            }
        }
    } else {
        cx.activate(true);
    }
}

struct NativeTrayGlobal {
    icons: AppIconVisibility,
    handle: Option<Arc<NativeTrayHandle>>,
    status: TrayStatus,
    last_state: Option<TrayMenuState>,
    _task: Option<Task<()>>,
}

impl Global for NativeTrayGlobal {}

pub fn teardown_native_tray(cx: &mut App) {
    set_closed_window_tray_handler(None, cx);
    if cx.has_global::<NativeTrayGlobal>() {
        cx.update_global::<NativeTrayGlobal, _>(|g, _| {
            g._task = None;
            g.handle = None;
            g.last_state = None;
        });
    }
}

pub(crate) fn native_tray_status(cx: &App) -> Option<TrayStatus> {
    cx.try_global::<NativeTrayGlobal>()
        .map(|g| g.status.clone())
}

pub(crate) fn apply_app_icons(icons: AppIconVisibility, cx: &mut App) {
    if !cloak_platform::PlatformCapabilities::current().app_icon_visibility_control {
        return;
    }
    let Some(tray) = cx.try_global::<NativeTrayGlobal>() else {
        return;
    };
    if tray.icons == icons || !matches!(tray.status, TrayStatus::Attached { .. }) {
        return;
    }
    let Some(handle) = &tray.handle else { return };
    handle.set_visible(icons != AppIconVisibility::DockOnly);
    let was_accessory = tray.icons == AppIconVisibility::MenuBarOnly;
    cx.global_mut::<NativeTrayGlobal>().icons = icons;
    if icons == AppIconVisibility::MenuBarOnly {
        cx.set_activation_policy(ActivationPolicy::Accessory);
    } else if was_accessory {
        cx.set_activation_policy(ActivationPolicy::Regular);
        cx.activate(true);
    }
}

struct RailItemSpec {
    id: &'static str,
    label: &'static str,
    icon: AnyElement,
    selected: bool,
    compact: bool,
    layout: LayoutTier,
    badge: Option<(usize, Hsla)>,
    unread_dot: bool,
}

fn rail_item_button(
    spec: RailItemSpec,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Button {
    let tokens = ThemeTokens::of(cx);
    let (vertical, icon_only) = (
        spec.layout == LayoutTier::Wide,
        spec.layout == LayoutTier::Medium,
    );
    let label_color = if spec.selected {
        tokens.nav_active_fg
    } else {
        tokens.nav_muted_fg
    };
    let icon_box = div()
        .relative()
        .w(px(26.))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .child(spec.icon)
        .when_some(spec.badge.filter(|(n, _)| *n > 0), |el, (n, col)| {
            el.child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .right(px(-6.))
                    .px(px(4.))
                    .py(px(0.5))
                    .rounded_full()
                    .bg(col)
                    .text_color(rgb(0xFFFFFF))
                    .text_size(px(9.))
                    .font_semibold()
                    .font_features(ThemeTokens::tabular_nums())
                    .child(if n > 99 {
                        "99+".to_owned()
                    } else {
                        n.to_string()
                    }),
            )
        })
        .when(
            spec.badge.is_none_or(|(n, _)| n == 0) && spec.unread_dot,
            |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(-1.))
                        .right(px(-3.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(tokens.accent),
                )
            },
        );
    let content = h_flex()
        .w_full()
        .items_center()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .when(vertical, |r| {
            r.flex_col().justify_center().h(px(52.)).gap(px(3.))
        })
        .when(icon_only, |r| {
            r.justify_center()
                .h(px(if spec.compact { 32. } else { 36. }))
        })
        .when(spec.layout.is_compact(), |r| {
            r.px_2().gap_2().py(px(if spec.compact { 4. } else { 6. }))
        })
        .when(spec.selected, |r| r.bg(tokens.nav_active_bg))
        .child(icon_box)
        .children((!icon_only).then(|| {
            div()
                .text_sm()
                .when(vertical, |d| d.text_size(px(10.)).line_height(px(12.)))
                .when(spec.selected, |d| d.font_semibold())
                .when(!spec.selected, |d| d.font_medium())
                .text_color(label_color)
                .truncate()
                .child(spec.label)
        }));
    Button::new(spec.id)
        .ghost()
        .aria_selected(spec.selected)
        .w_full()
        .h_auto()
        .p_0()
        .border_0()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .accessibility_id(spec.id)
        .accessibility_label(spec.label)
        .when(icon_only, |b| b.tooltip(spec.label))
        .on_click(on_click)
        .child(content)
}

pub struct WorkspaceWindow {
    pub(crate) service: DesktopService,
    pub(crate) window_id: String,
    pub(crate) settings_presentation: Presentation,
    pub(crate) window_focus: FocusHandle,
    pub(crate) review_heading_focus: FocusHandle,
    pub(crate) active_sphere: CloakSphere,
    pub(crate) session: Entity<AppSession>,
    pub(crate) inbox: Entity<InboxStore>,
    pub(crate) funds: Entity<FundsStore>,
    pub(crate) chat: Entity<ChatStore>,
    pub(crate) prefs: Entity<PreferencesStore>,
    pub(crate) host_readonly: Entity<HostReadOnlyStore>,
    pub(crate) active_review: Option<ReviewSession>,
    pub(crate) active_context_prompt: Option<ContextPermissionPromptDto>,
    pub(crate) context_prompt_focus: [FocusHandle; 4],
    context_prompt_restore: Option<(uuid::Uuid, FocusHandle)>,
    pub(crate) chat_input: Entity<TextareaState>,
    pub(crate) saved_work: Entity<SavedWork>,
    last_locked_title_cleared: bool,
    lock_teardown_applied: bool,
    pub(crate) amount_input: Entity<InputState>,
    pub(crate) candidate_input: Entity<InputState>,
    pub(crate) help_search_input: Entity<InputState>,
    pub(crate) active_candidate_id: Option<uuid::Uuid>,
    pub(crate) instance_lock: Option<Arc<SingleInstanceLock>>,
    pub(crate) help_open: bool,
    pub(crate) help_catalog: OfflineGuideCatalog,
    pub(crate) help_active_key: String,
    pub(crate) help_link_notice: Option<String>,
    subscriber: Arc<Mutex<EventSubscriber>>,
    first_frame_probe: Option<(Instant, Arc<Mutex<Option<f64>>>)>,
    frame_count: u64,
    pending_resync_retry: bool,
    resync_retry_task: Option<Task<()>>,
    pub(crate) boundless_ui: crate::spheres::cloud::BoundlessUi,
    pub(crate) presence_request_gen: u64,
    pub(crate) pending_presence_task: Option<Task<()>>,
    pub(crate) rail_peek_open: bool,
    rail_peek_focus: FocusHandle,
    pub(crate) return_link: Option<(String, CloakDestination)>,
    pub(crate) chat_sidebar_toggle_seq: u64,
    has_unread_answer: bool,
    last_seen_reply_seq: u64,
    last_notified_reply_seq: u64,
    last_window_active: bool,
    entered_chat_on_first_click: bool,
    traffic_inspector_open: bool,
    agents_popover_open: bool,
    pub(crate) onboarding: OnboardingState,
    door_action_gen: u64,
    door_cover_gen: u64,
    door_rewrite_gen: u64,
    _subscriptions: Vec<Subscription>,
    _stream_task: Option<Task<()>>,
}

impl WorkspaceWindow {
    pub fn new(
        service: DesktopService,
        window_id: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_first_frame_probe(service, window_id, None, None, window, cx)
    }

    pub fn new_with_first_frame_probe(
        service: DesktopService,
        window_id: impl Into<String>,
        first_frame_probe: Option<(Instant, Arc<Mutex<Option<f64>>>)>,
        instance_lock: Option<Arc<SingleInstanceLock>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let window_id: String = window_id.into();
        let snap = service.snapshot().expect("initial service snapshot");
        let subscriber = service.subscribe(64);
        let wakeup_rx = subscriber
            .lock()
            .expect("subscriber lock")
            .wakeup_receiver();
        if let Some(lock) = &instance_lock {
            let _ = service.attach_instance_lock(Arc::clone(lock));
            if lock.has_pending_activation_signals()
                && let Ok(sub) = subscriber.lock()
            {
                sub.rearm_wakeup();
            }
        }

        let session = cx.new(|_| AppSession::from_snapshot(&snap));
        let inbox = cx.new(|_| {
            let mut s = InboxStore::default();
            s.apply_snapshot(&snap);
            s
        });
        let funds = cx.new(|_| FundsStore::from_snapshot(&snap));
        let chat = cx.new(|_| ChatStore::new(service.chat_state()));
        let pref_doc = service.preferences_snapshot();
        let pref_preview = service
            .preview_preferences_for(&ResolveRequest::for_local_agent(
                pref_doc.active_agent_guide_id.clone(),
            ))
            .ok();
        let initial_cand = pref_doc
            .items
            .iter()
            .find(|i| i.status == PreferenceStatus::Pending)
            .map(|i| (i.id, i.text.clone()));
        let active_candidate_id = initial_cand.as_ref().map(|(id, _)| *id);
        let init_cand_text = initial_cand.map(|(_, t)| t).unwrap_or_default();
        let prefs = cx.new(|_| PreferencesStore::new(pref_doc, pref_preview));
        let host_snap = service.readonly_host_snapshot();
        let tray_snap = service
            .tray_status_projection()
            .expect("initial tray projection");
        let init_profile_label = tray_snap.profile_label.clone();
        let host_readonly = cx.new(|_| HostReadOnlyStore::new(host_snap, tray_snap));

        let chat_input = SavedWork::composer(window, cx);
        let init_tid = service.workspace_agent_snapshot().active_thread_id;
        let saved_work = SavedWork::attach(
            service.clone(),
            chat_input.clone(),
            &init_tid,
            false,
            window,
            cx,
        );
        let amount_input = cx.new(|cx| {
            InputCap::capped_input(window, cx, "Verify exact decimal (e.g. 25.000001)", 64)
        });
        let candidate_input = cx.new(|cx| {
            let mut st = InputCap::cap_input(
                InputState::new(window, cx).placeholder("Edit preference text before saving..."),
                InputCap::PATH,
            );
            if !init_cand_text.is_empty() {
                st.set_value(init_cand_text, window, cx);
            }
            st
        });
        let help_search_input = cx.new(|cx| {
            InputCap::capped_input(window, cx, "Search Cloak Guide offline...", InputCap::NAME)
        });
        let help_catalog = OfflineGuideCatalog::bundled();
        let help_active_key = help_catalog
            .pages
            .first()
            .map(|p| p.key.clone())
            .unwrap_or_else(|| "cloak".into());

        let amount_sub = cx.subscribe_in(&amount_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let raw = state.read(cx).value().to_string();
                this.update_review_amount(&raw);
                cx.notify();
            }
        });
        let (sw_close, svc_close) = (saved_work.clone(), service.clone());
        window.on_window_should_close(cx, move |window, cx| {
            let allow = sw_close.update(cx, |e, cx| e.close(window, cx));
            if allow
                && is_interactive_host(&svc_close)
                && let Some(frame) = PersistedWindowFrame::capture_windowed(window, cx)
            {
                save_window_frame_atomic(&svc_close.data_dir(), MAIN_WINDOW_FRAME, &frame);
            }
            allow
        });

        let my_handle = window.window_handle();
        let my_win_id = my_handle.window_id();
        let my_weak = cx.weak_entity();
        cx.default_global::<StartupNativeHotkeysGlobal>()
            .targets
            .insert(my_win_id, (my_handle, my_weak));
        init_native_hotkeys(&service, &window_id, cx);
        let init_sess = session.read(cx).clone();
        init_native_tray(&service, &init_sess, &init_profile_label, cx);
        init_door_bootstrap(&service, &window_id, cx);
        let close_sub = bind_workspace_close_sub(my_win_id, &window_id, &service, cx);
        let stream_task = spawn_event_wakeup_loop(my_handle, wakeup_rx, cx);

        let window_focus = cx.focus_handle();
        let review_heading_focus = cx.focus_handle();
        window.focus(&window_focus, cx);

        let initial_reply_seq = service.workspace_completed_assistant_replies();
        BreakUiHarness::bind_window_eviction(&window_id, window, cx);
        let db = service.db_path();
        Self::bind_settings_window_eviction(&window_id, &db, cx.weak_entity(), window, cx);
        crate::spheres::settings::apply_appearance(&window_id, &db, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            crate::spheres::settings::sync_system_appearance(
                &this.window_id,
                &this.service.db_path(),
                window,
                cx,
            );
        })
        .detach();
        let (completed, tour_dismissed, break_ui_active, prefs_load_error) =
            Self::settings_onboarding_state_for(&window_id, &db, cx);
        let onboarding = OnboardingState::initial(OnboardingInit {
            completed,
            tour_dismissed,
            read_only_host: service.has_external_readonly_host(),
            fixture_mode: service.is_fixture_mode(),
            headless_cli_probe: is_headless_cli_probe(),
            locked: snap.locked,
            break_ui_active,
            prefs_load_error,
        });
        let active_context_prompt = (!snap.locked
            && BreakUiHarness::mode_for(&window_id, cx) == BreakUiMode::Normal)
            .then(|| service.active_context_permission_prompt())
            .flatten();

        Self {
            service,
            window_id,
            settings_presentation: Default::default(),
            window_focus,
            review_heading_focus,
            active_sphere: CloakSphere::Apps,
            session,
            inbox,
            funds,
            chat,
            prefs,
            host_readonly,
            active_review: None,
            active_context_prompt,
            context_prompt_focus: std::array::from_fn(|_| cx.focus_handle()),
            context_prompt_restore: None,
            chat_input,
            saved_work,
            last_locked_title_cleared: false,
            lock_teardown_applied: false,
            amount_input,
            candidate_input,
            help_search_input,
            active_candidate_id,
            instance_lock,
            help_open: false,
            help_catalog,
            help_active_key,
            help_link_notice: None,
            subscriber,
            first_frame_probe,
            frame_count: 0,
            pending_resync_retry: false,
            resync_retry_task: None,
            boundless_ui: Default::default(),
            presence_request_gen: 0,
            pending_presence_task: None,
            rail_peek_open: false,
            rail_peek_focus: cx.focus_handle(),
            return_link: None,
            chat_sidebar_toggle_seq: 0,
            has_unread_answer: false,
            last_seen_reply_seq: initial_reply_seq,
            last_notified_reply_seq: initial_reply_seq,
            last_window_active: true,
            entered_chat_on_first_click: false,
            traffic_inspector_open: false,
            agents_popover_open: false,
            onboarding,
            door_action_gen: 0,
            door_cover_gen: 0,
            door_rewrite_gen: 0,
            _subscriptions: vec![amount_sub, close_sub],
            _stream_task: Some(stream_task),
        }
    }

    pub(crate) fn sync_native_tray_state(&self, cx: &mut App) {
        if !cx.has_global::<NativeTrayGlobal>() {
            return;
        }
        let door = self.service.door_gateway_snapshot();
        let cloud = self.service.cloud_routing_snapshot();
        let profile_label = self.host_readonly.read(cx).tray.profile_label.clone();
        let avail = crate::updater::updater_available_version(cx);
        let next = build_tray_menu_state_from(
            &door,
            Some(&cloud),
            self.session.read(cx),
            &profile_label,
            avail,
        );
        apply_native_tray_state(next, cx);
    }

    fn run_cloud_tray_op(
        &mut self,
        refresh_apps: bool,
        op: impl FnOnce(&DesktopService),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.modal_open || self.is_any_break_ui_active(cx) {
            cx.activate(true);
            window.activate_window();
            return;
        }
        op(&self.service);
        self.refresh_all_stores(cx);
        if refresh_apps {
            self.refresh_apps_disk_state(false, cx);
        }
        cx.notify();
    }

    pub fn dispatch_native_tray_action(
        &mut self,
        action: TrayAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let activate = |window: &mut Window, cx: &mut Context<Self>| {
            cx.activate(true);
            window.activate_window();
        };
        if let Some(menu) = tray_action_to_menu(action) {
            activate(window, cx);
            if !self.onboarding.modal_open {
                self.execute_tray_action(menu, window, cx);
            }
            self.sync_native_tray_state(cx);
            return;
        }
        match action {
            TrayAction::OpenCloak => activate(window, cx),
            TrayAction::ToggleDoor => {
                if self.onboarding.modal_open {
                    activate(window, cx);
                } else {
                    let s = self.session.read(cx);
                    let door = self.service.door_gateway_snapshot();
                    if s.locked
                        || s.offline_session_enforced
                        || door.suspended
                        || self.is_any_break_ui_active(cx)
                    {
                        activate(window, cx);
                        self.execute_tray_action(TrayMenuAction::ShowApps, window, cx);
                    } else {
                        self.toggle_connected_apps(cx);
                    }
                }
            }
            TrayAction::ToggleCloudRouting => self.run_cloud_tray_op(
                true,
                |svc| {
                    let en = !svc.cloud_routing_snapshot().enabled;
                    let _ = svc.cloud_routing_set_enabled(en, None);
                },
                window,
                cx,
            ),
            TrayAction::CycleCloudProvider => self.run_cloud_tray_op(
                true,
                |svc| {
                    let _ = svc.cloud_routing_cycle_route();
                },
                window,
                cx,
            ),
            TrayAction::ToggleCloudTor => self.run_cloud_tray_op(
                false,
                |svc| {
                    let tor = !svc.cloud_routing_snapshot().token_tor;
                    let _ = svc.cloud_routing_set_tor(tor);
                },
                window,
                cx,
            ),
            TrayAction::CloudAllowance => {
                let cur = self.service.cloud_routing_snapshot();
                if cur.active_session_label.is_some()
                    && !self.onboarding.modal_open
                    && !self.is_any_break_ui_active(cx)
                {
                    self.service.revoke_boundless_session("tray_stop");
                    self.refresh_all_stores(cx);
                    cx.notify();
                } else {
                    activate(window, cx);
                    if !self.onboarding.modal_open {
                        let sub = cloak_platform::chrome::CloudSubRoute::from_alias(
                            cur.selected_route.as_str(),
                        )
                        .unwrap_or(cloak_platform::chrome::CloudSubRoute::Boundless);
                        self.navigate_destination(CloakDestination::Cloud { sub }, window, cx);
                    }
                }
            }
            TrayAction::OpenQuickBar | TrayAction::OpenCommandWheel => {
                activate(window, cx);
                if !self.session.read(cx).locked && !self.onboarding.modal_open {
                    let cmd = if action == TrayAction::OpenQuickBar {
                        ShellCommand::ToggleQuickBar
                    } else {
                        ShellCommand::ToggleCommandWheel
                    };
                    let _ = self.dispatch_shell_command(cmd, window, cx);
                }
            }
            TrayAction::CheckUpdates => {
                activate(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::CheckUpdates, window, cx);
                    if matches!(
                        crate::updater::updater_snapshot(cx).state,
                        crate::updater::UpdaterState::Idle
                            | crate::updater::UpdaterState::UpToDate { .. }
                            | crate::updater::UpdaterState::Error(_)
                    ) {
                        self.trigger_live_update_check(cx);
                    }
                }
            }
            TrayAction::LockNow => {
                self.onboarding.close_for_lock();
                self.execute_tray_action(TrayMenuAction::LockNow, window, cx);
                self.sync_updater_posture(cx);
            }
            TrayAction::Quit => request_quit(self.service.clone(), cx),
            _ => {}
        }
        self.sync_native_tray_state(cx);
    }

    pub(crate) fn spawn_redacted_os_notification(
        &self,
        id: &str,
        category: &str,
        title: &str,
        body: &str,
        ignore_category_toggle: bool,
        cx: &mut App,
    ) -> Option<Task<Result<(), PlatformError>>> {
        if !is_interactive_host(&self.service)
            || self.service.has_external_readonly_host()
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
            || !self.settings_notification_allowed(category, ignore_category_toggle, cx)
        {
            return None;
        }
        let sound = self.settings_play_notification_sound(cx);
        let ident = crate::updater::current_bundle_identity(cx);
        let sink = NativeNotificationSink {
            app_id: ident.bundle_id,
            app_name: ident.display_name,
        };
        let (id, title, body) = (id.to_owned(), title.to_owned(), body.to_owned());
        Some(
            cx.background_executor()
                .spawn(async move { sink.post_redacted_with_sound(&id, &title, &body, sound) }),
        )
    }

    pub(crate) fn post_redacted_os_notification(
        &self,
        id: &str,
        category: &str,
        title: &str,
        body: &str,
        ignore_category_toggle: bool,
        cx: &mut App,
    ) -> bool {
        self.spawn_redacted_os_notification(id, category, title, body, ignore_category_toggle, cx)
            .map(|t| t.detach())
            .is_some()
    }

    fn maybe_notify_background_reply(&mut self, event_tid: Option<&str>, cx: &mut Context<Self>) {
        let (seq, last_tid) = self.service.workspace_completed_assistant_reply_state();
        if seq <= self.last_notified_reply_seq {
            return;
        }
        self.last_notified_reply_seq = seq;
        let already = cx.update_global::<NotificationDedupeGlobal, bool>(|g, _| {
            if seq <= g.last_reply_seq {
                true
            } else {
                g.last_reply_seq = seq;
                false
            }
        });
        if already || self.last_window_active || self.session.read(cx).locked {
            return;
        }
        let my_id = cx.entity_id();
        let others: Vec<_> = cx
            .try_global::<StartupNativeHotkeysGlobal>()
            .map(|g| {
                g.targets
                    .values()
                    .filter(|(_, w)| w.entity_id() != my_id)
                    .map(|(h, _)| *h)
                    .collect()
            })
            .unwrap_or_default();
        if others.into_iter().any(|h| {
            cx.update_window(h, |_, w, _| w.is_window_active())
                .unwrap_or(false)
        }) {
            return;
        }
        let focused_popout = event_tid
            .or(last_tid.as_deref())
            .is_some_and(|tid| crate::spheres::chat::popout::is_popout_chat_focused(Some(tid), cx));
        if !focused_popout {
            self.post_redacted_os_notification(
                "sh.regents.cloak.reply",
                "chat",
                "Cloak",
                "New reply ready",
                false,
                cx,
            );
        }
    }

    pub(crate) fn navigate_with_return(
        &mut self,
        return_label: impl Into<String>,
        return_dest: CloakDestination,
        target: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Presentation::Open { panel, .. } = self.settings_presentation
            && panel.window_id() == window.window_handle().window_id()
        {
            self.in_workspace(window, cx, move |ws, w, cx| {
                ws.navigate_destination(target, w, cx);
            });
            return;
        }
        self.return_link = Some((return_label.into(), return_dest));
        self.traffic_inspector_open = false;
        self.agents_popover_open = false;
        let _ = self.navigate_destination(target, window, cx);
    }

    fn is_hidden_return_dest(&self, dest: &CloakDestination, cx: &mut App) -> bool {
        destination_sphere(dest).is_some_and(|s| {
            !matches!(s, CloakSphere::Chat | CloakSphere::Settings)
                && self.settings_hidden_spheres(cx).contains(s.id())
        })
    }

    pub(crate) fn follow_return_link(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, dest)) = self.return_link.take() else {
            return false;
        };
        if self.is_hidden_return_dest(&dest, cx) {
            cx.notify();
            return false;
        }
        let _ = self.navigate_destination(dest, window, cx);
        true
    }

    pub(crate) fn on_sphere_hidden(&mut self, sphere: CloakSphere, cx: &mut Context<Self>) {
        if self
            .return_link
            .as_ref()
            .is_some_and(|(_, d)| destination_sphere(d) == Some(sphere))
        {
            self.return_link = None;
        }
        if sphere == CloakSphere::PrivateFunds {
            self.teardown_private_funds_lifecycle(true, cx);
        }
        cx.notify();
    }

    fn sync_chat_unread_state(&mut self, event_tid: Option<&str>, cx: &App) {
        let (seq, last_tid) = self.service.workspace_completed_assistant_reply_state();
        if self.active_sphere == CloakSphere::Chat
            && !self.help_open
            && !self.session.read(cx).locked
        {
            self.last_seen_reply_seq = seq;
            self.has_unread_answer = false;
            return;
        }
        if seq > self.last_seen_reply_seq {
            self.last_seen_reply_seq = seq;
            let focused_popout = event_tid.or(last_tid.as_deref()).is_some_and(|tid| {
                crate::spheres::chat::popout::is_popout_chat_focused(Some(tid), cx)
            });
            if !focused_popout {
                self.has_unread_answer = true;
            }
        }
    }

    pub(crate) fn default_destination_for_sphere(sphere: CloakSphere) -> CloakDestination {
        crate::router::default_destination_for_sphere(sphere)
    }

    fn open_workspace_setting(
        &mut self,
        target: SettingsAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.active_sphere;
        if self.open_settings_at(target, window, cx)
            && from != CloakSphere::Settings
            && self.active_sphere == CloakSphere::Settings
        {
            self.return_link = Some((
                from.rail_label().into(),
                Self::default_destination_for_sphere(from),
            ));
        }
    }

    pub(crate) fn sphere_rail_icon(sphere: CloakSphere, color: Hsla) -> AnyElement {
        let (icon, sz) = match sphere {
            CloakSphere::Chat => (LucideIcon::MessagesSquare, 20.),
            CloakSphere::Local => (LucideIcon::Laptop, 21.),
            CloakSphere::Cloud => (LucideIcon::Cloud, 20.),
            CloakSphere::Apps => (LucideIcon::Plug, 18.),
            CloakSphere::PrivateFunds => (LucideIcon::ShieldLock, 17.),
            CloakSphere::Work => (LucideIcon::Briefcase, 18.),
            CloakSphere::Regents => return BrandMark::crown(19., color).into_any_element(),
            CloakSphere::Settings => (LucideIcon::Settings, 17.),
        };
        BrandMark::icon(icon, sz)
            .text_color(color)
            .into_any_element()
    }

    pub fn inbox_count(&self, cx: &App) -> usize {
        self.inbox.read(cx).items.len()
    }
    pub fn chat_chunks(&self, cx: &App) -> u64 {
        self.chat.read(cx).replay.total_chunks_emitted
    }
    pub fn active_sphere(&self) -> CloakSphere {
        self.active_sphere
    }
    pub fn active_review(&self) -> Option<&ReviewSession> {
        self.active_review.as_ref()
    }
    pub fn session_state(&self, cx: &App) -> AppSession {
        self.session.read(cx).clone()
    }
    pub fn inbox_items(&self, cx: &App) -> Vec<wallet_clear_sign_core::InboxProposalRef> {
        self.inbox.read(cx).items.clone()
    }
    pub fn chat_input_value(&self, cx: &App) -> String {
        self.chat_input.read(cx).value().to_string()
    }
    pub fn chat_input_entity(&self) -> Entity<TextareaState> {
        self.chat_input.clone()
    }

    fn update_review_amount(&mut self, text: &str) {
        if let Some(review) = self.active_review.as_mut() {
            let decimals = match &review.projection.plan.semantics {
                ReviewSemantics::EvmTransfer { amount, .. } => amount.decimals,
                _ => 6,
            };
            review.update_checked_amount_input(text, decimals);
        }
    }

    pub fn set_amount_text_and_validate(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.amount_input
            .update(cx, |inp, cx| inp.set_value(text.to_owned(), window, cx));
        self.update_review_amount(text);
        cx.notify();
    }

    pub(crate) fn bind_chat_thread(
        &mut self,
        thread_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved_work
            .update(cx, |e, cx| e.bind(thread_id, window, cx));
        cx.notify();
    }

    pub(crate) fn set_chat_draft(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved_work
            .update(cx, |e, cx| e.set_draft(text, window, cx));
        cx.notify();
    }

    pub(crate) fn drain_service_events(&mut self, cx: &mut Context<Self>) {
        match self.service.drain_subscriber(&self.subscriber) {
            Ok(events) => {
                let recovered = std::mem::take(&mut self.pending_resync_retry);
                self.resync_retry_task = None;
                let has_events = !events.is_empty();
                for ev in events {
                    self.apply_service_event(ev, cx);
                }
                if has_events || recovered {
                    cx.notify();
                }
            }
            Err(err) => {
                self.pending_resync_retry = true;
                self.push_session_notice(
                    format!(
                        "State resync temporarily unavailable ({err}); retrying automatically."
                    ),
                    cx,
                );
                if self.resync_retry_task.is_none() {
                    let sub = Arc::clone(&self.subscriber);
                    self.resync_retry_task = Some(cx.spawn(async move |weak, cx| {
                        smol::Timer::after(Duration::from_millis(250)).await;
                        let _ = weak.update(cx, |this, _| this.resync_retry_task = None);
                        if let Ok(s) = sub.lock() {
                            s.rearm_wakeup();
                        }
                    }));
                }
                cx.notify();
            }
        }
    }

    pub fn poll_service_and_chat(&mut self, cx: &mut Context<Self>) {
        let updated = self.service.tick_chat_stream();
        self.chat.update(cx, |s, cx| {
            s.replay = updated;
            cx.notify();
        });
        self.drain_service_events(cx);
    }

    fn push_session_notice(&self, msg: String, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.last_notice = Some(msg);
            cx.notify();
        });
    }

    fn sync_context_prompt(&mut self, cx: &App) {
        self.active_context_prompt = (!self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx))
        .then(|| self.service.active_context_permission_prompt())
        .flatten();
    }

    fn apply_lock_teardown_if_needed(&mut self, locked: bool, cx: &mut Context<Self>) {
        if !locked {
            self.lock_teardown_applied = false;
            self.sync_context_prompt(cx);
            return;
        }
        self.active_context_prompt = None;
        self.onboarding.close_for_lock();
        self.close_transient_popovers();
        self.active_review = None;
        self.evict_private_funds_qr_slot(cx);
        self.purge_shell_overlays_on_lock_event(cx);
        if !std::mem::replace(&mut self.lock_teardown_applied, true) {
            self.invalidate_local_notebooks(cx);
            self.last_locked_title_cleared = true;
            self.bump_all_door_field_gens();
            let _ = self.service.voice_stop_dictation();
            self.teardown_private_funds_on_leave(cx);
            self.on_voice_ui_session_locked(cx);
            self.on_settings_hard_lock(cx);
            crate::spheres::chat::popout::flush_all_locked_windows(self.service.clone(), cx);
        }
    }

    fn apply_snapshot_to_stores(&mut self, snap: &ServiceSnapshot, cx: &mut Context<Self>) {
        let (prev_gen, prev_locked) = {
            let s = self.session.read(cx);
            (s.service_generation, s.locked)
        };
        if snap.service_generation != prev_gen || (!prev_locked && snap.locked) {
            self.cancel_pending_presence_task(None);
        }
        self.session.update(cx, |s, cx| {
            s.apply_snapshot(snap);
            cx.notify();
        });
        self.inbox.update(cx, |i, cx| {
            i.apply_snapshot(snap);
            cx.notify();
        });
        self.funds.update(cx, |f, cx| {
            f.apply_snapshot(snap);
            cx.notify();
        });
    }

    fn sync_shell_projections(&mut self, cx: &mut Context<Self>) {
        self.refresh_host_readonly_store(cx);
        self.sync_updater_posture(cx);
        self.sync_native_tray_state(cx);
    }

    pub(crate) fn refresh_all_stores(&mut self, cx: &mut Context<Self>) {
        let _ = self.service.ingest_agent_wallet_proposals();
        if let Ok(snap) = self.service.snapshot() {
            self.apply_snapshot_to_stores(&snap, cx);
            self.apply_lock_teardown_if_needed(snap.locked, cx);
        }
        self.sync_shell_projections(cx);
    }

    pub(crate) fn cancel_pending_presence_task(&mut self, cx: Option<&mut Context<Self>>) {
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        self.pending_presence_task = None;
        if let Some(cx) = cx
            && let Ok(snap) = self.service.snapshot()
        {
            self.session.update(cx, |s, cx| {
                s.os_auth_in_progress = snap.os_auth_in_progress;
                cx.notify();
            });
        }
    }

    pub(crate) fn request_verified_unlock(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            let _ = self
                .service
                .handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
            self.refresh_all_stores(cx);
            cx.notify();
            return;
        }
        if self.session.read(cx).os_auth_in_progress || self.pending_presence_task.is_some() {
            return;
        }
        let expected_gen = self.session.read(cx).service_generation;
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_gen = self.presence_request_gen;
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            s.last_notice = Some("Confirm your identity to unlock Regents Cloak…".into());
            cx.notify();
        });
        cx.notify();
        let rx = self.service.request_owner_presence_async(
            "Confirm it is you to unlock Regents Cloak.",
            expected_gen,
        );
        self.pending_presence_task = Some(cx.spawn(async move |weak, cx| {
            let res = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                if this.presence_request_gen != my_gen {
                    return;
                }
                this.pending_presence_task = None;
                let msg = match res {
                    Ok(Ok(p)) => this
                        .service
                        .handle_lifecycle_event(LifecycleEvent::UnlockWithVerifiedPresence(p))
                        .map_or_else(|e| e.to_string(), |a| a.message),
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "Owner authentication did not complete.".into(),
                };
                this.session.update(cx, |s, cx| {
                    s.os_auth_in_progress = false;
                    s.last_notice = Some(msg);
                    cx.notify();
                });
                this.refresh_all_stores(cx);
                cx.notify();
            });
        }));
    }

    fn apply_proposal_event(
        &mut self,
        proposal_id: String,
        live_gen: u64,
        announcement: String,
        reason: Option<String>,
        cancel_presence: bool,
        cx: &mut Context<Self>,
    ) {
        self.refresh_all_stores(cx);
        self.session.update(cx, |s, cx| {
            s.last_announcement = announcement;
            cx.notify();
        });
        if cancel_presence
            && self
                .active_review
                .as_ref()
                .is_some_and(|r| r.proposal_id == proposal_id)
        {
            self.cancel_pending_presence_task(Some(cx));
        }
        if let Some(review) = self.active_review.as_mut()
            && review.proposal_id == proposal_id
            && let Ok(proj) = self.service.open_owner_review(&proposal_id)
        {
            review.replace_on_update(proj, live_gen, reason);
        }
    }

    fn apply_service_event(
        &mut self,
        event: cloak_desktop_service::ServiceEvent,
        cx: &mut Context<Self>,
    ) {
        let live_gen = event.service_generation;
        match event.kind {
            ServiceEventKind::SnapshotResync { snapshot } => {
                self.apply_snapshot_to_stores(&snapshot, cx);
                self.reconcile_active_review_on_resync(&snapshot, cx);
                self.apply_lock_teardown_if_needed(snapshot.locked, cx);
                self.refresh_science_views(cx);
                self.clamp_overlays_for_posture(cx);
                self.sync_chat_unread_state(None, cx);
                self.sync_shell_projections(cx);
            }
            ServiceEventKind::InboxUpdated { .. } => self.refresh_all_stores(cx),
            ServiceEventKind::ProposalMutated {
                proposal_id,
                new_revision,
                announcement,
            } => self.apply_proposal_event(
                proposal_id,
                live_gen,
                announcement,
                Some(format!(
                    "Proposal changed to rev {new_revision}. Prior review is invalid and acknowledgments were cleared."
                )),
                true,
                cx,
            ),
            ServiceEventKind::OperationUpdated {
                proposal_id,
                announcement,
                ..
            } => self.apply_proposal_event(proposal_id, live_gen, announcement, None, false, cx),
            ServiceEventKind::LifecycleChanged {
                locked,
                reason,
                os_auth_in_progress,
            } => {
                let (prev_gen, prev_locked) = {
                    let s = self.session.read(cx);
                    (s.service_generation, s.locked)
                };
                if live_gen != prev_gen || (!prev_locked && locked) {
                    self.cancel_pending_presence_task(None);
                }
                if let Ok(snap) = self.service.snapshot() {
                    self.apply_snapshot_to_stores(&snap, cx);
                    self.refresh_host_readonly_store(cx);
                    self.apply_lock_teardown_if_needed(
                        snap.locked || (locked && live_gen >= snap.service_generation),
                        cx,
                    );
                } else {
                    if locked {
                        self.apply_lock_teardown_if_needed(true, cx);
                    }
                    self.session.update(cx, |s, cx| {
                        s.locked = s.locked || locked;
                        if locked {
                            s.lock_reason = reason;
                        }
                        s.os_auth_in_progress = os_auth_in_progress;
                        cx.notify();
                    });
                }
                self.clamp_overlays_for_posture(cx);
                self.sync_updater_posture(cx);
                self.sync_native_tray_state(cx);
            }
            ServiceEventKind::WorkspaceUpdated { thread_id, .. } => {
                self.sync_chat_unread_state(thread_id.as_deref(), cx);
                self.maybe_notify_background_reply(thread_id.as_deref(), cx);
                cx.notify();
            }
            ServiceEventKind::SaveAck { .. } => cx.notify(),
            ServiceEventKind::AgentHomeUpdated { .. } => {
                if !self.session.read(cx).locked && !self.is_any_break_ui_active(cx) {
                    self.trigger_agent_home_refresh(cx);
                    crate::spheres::work::refresh_taskmarket_work_view(cx.entity_id(), cx);
                }
                cx.notify();
            }
            ServiceEventKind::ContextPermissionPromptChanged { prompt } => {
                let s = self.session.read(cx);
                if live_gen == s.service_generation {
                    self.active_context_prompt =
                        prompt.filter(|_| !s.locked && !self.is_any_break_ui_active(cx));
                }
                cx.notify();
            }
            ServiceEventKind::ConnectedAppsChanged => {
                let s = self.session.read(cx);
                if live_gen == s.service_generation && !s.locked && !self.is_any_break_ui_active(cx)
                {
                    self.trigger_tool_scan_async(false, cx);
                }
            }
            ServiceEventKind::ScienceUpdated { .. } => {
                if live_gen == self.session.read(cx).service_generation {
                    self.refresh_science_views(cx);
                }
            }
            ServiceEventKind::ProgressCoalesced { .. } => {}
        }
    }

    fn refresh_science_views(&self, cx: &mut Context<Self>) {
        if !self.session.read(cx).locked && !self.is_any_break_ui_active(cx) {
            crate::spheres::work::notify_work_science_updated(cx.entity_id(), cx);
            self.notify_local_notebooks_science_updated(cx);
        }
    }

    fn close_review_with_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.active_review = None;
        self.push_session_notice(msg, cx);
    }

    fn reconcile_active_review_on_resync(
        &mut self,
        snap: &ServiceSnapshot,
        cx: &mut Context<Self>,
    ) {
        if snap.locked {
            self.active_review = None;
            return;
        }
        let Some(r) = self.active_review.as_ref() else {
            return;
        };
        let (pid, prev_rev, prev_gen, prev_state, prev_digest, prev_op) = (
            r.proposal_id.clone(),
            r.revision,
            r.service_generation,
            r.projection.review_state.clone(),
            r.projection.plan_digest_sha256.clone(),
            r.projection.operation.clone(),
        );
        let Some(entry) = snap.inbox.iter().find(|i| i.proposal_id == pid) else {
            return self.close_review_with_notice(
                format!("Closed review for {pid}: proposal is no longer present."),
                cx,
            );
        };
        if is_terminal_review_state(&entry.state) {
            return self.close_review_with_notice(
                format!("Closed review for {pid}: request is now '{}'.", entry.state),
                cx,
            );
        }
        match self.service.open_owner_review(&pid) {
            Ok(proj) if is_terminal_review_state(&proj.review_state) => {
                self.close_review_with_notice(
                    format!(
                        "Closed review for {pid}: request is now '{}'.",
                        proj.review_state
                    ),
                    cx,
                );
            }
            Ok(proj) => {
                let live_gen = snap.service_generation;
                let drifted = proj.plan.revision != prev_rev
                    || live_gen != prev_gen
                    || proj.plan_digest_sha256 != prev_digest
                    || proj.review_state != prev_state;
                if let Some(active) = self.active_review.as_mut()
                    && (drifted || proj.operation != prev_op)
                {
                    let reason = drifted.then(|| {
                        active.checked_acks.clear();
                        format!(
                            "Proposal changed while resyncing (rev {}, state '{}'). Prior review acknowledgments were cleared.",
                            proj.plan.revision, proj.review_state
                        )
                    });
                    active.replace_on_update(proj, live_gen, reason);
                }
            }
            Err(_) => self.active_review = None,
        }
    }

    pub(crate) fn close_transient_popovers(&mut self) {
        self.traffic_inspector_open = false;
        self.agents_popover_open = false;
        self.rail_peek_open = false;
    }

    pub(crate) fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        BreakUiHarness::mode_for(&self.window_id, cx)
    }

    pub fn retain_subscriptions(&mut self, subs: impl IntoIterator<Item = Subscription>) {
        self._subscriptions.extend(subs);
    }

    pub(crate) fn is_any_break_ui_active(&self, cx: &App) -> bool {
        self.break_ui_mode(cx) != BreakUiMode::Normal
    }

    pub(crate) fn set_break_ui_mode(&mut self, next: BreakUiMode, cx: &mut Context<Self>) {
        if !SHOW_BREAK_UI {
            return;
        }
        let prev = BreakUiHarness::set_mode_for(&self.window_id, next, cx);
        if prev == next {
            return;
        }
        let ws_id = cx.entity_id();
        self.sync_context_prompt(cx);
        self.on_apps_break_ui_mode_changed(next, cx);
        self.on_local_break_ui_mode_changed(prev, next, cx);
        self.on_private_funds_break_ui_mode_changed(prev, next, cx);
        self.on_settings_break_ui_mode_changed(cx);
        crate::spheres::work::notify_work_break_ui_changed(ws_id, next, cx);
        crate::spheres::regents::notify_regents_break_ui_changed(ws_id, next, cx);
        cx.notify();
    }

    fn render_floating_break_ui_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.break_ui_mode(cx);
        let pill = h_flex()
            .id("global-break-ui-pill")
            .occlude()
            .max_w_full()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_0p5()
            .items_center()
            .rounded(px(ThemeTokens::RADIUS_CARD))
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_sm()
            .child(BreakUiHarness::toolbar(
                "global",
                mode,
                cx.listener(|this, m: &BreakUiMode, _, cx| this.set_break_ui_mode(*m, cx)),
                cx,
            ))
            .when(
                !self.help_open && self.active_sphere == CloakSphere::Local,
                |r| r.child(self.render_local_dev_toggles(cx)),
            )
            .when(
                !self.help_open && self.active_sphere == CloakSphere::Chat,
                |r| {
                    let narrow = crate::spheres::chat::is_chat_narrow_320(&self.window_id, cx);
                    r.child(Btn::toggle(
                        "break-ui-320px",
                        "320px",
                        narrow,
                        cx.listener(|this, _, window, cx| {
                            crate::spheres::chat::toggle_chat_narrow_320(
                                &this.window_id,
                                window,
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                },
            );
        div()
            .id("global-break-ui-dock")
            .flex_shrink_0()
            .w_full()
            .flex()
            .justify_center()
            .px_2()
            .py_1()
            .bg(cx.theme().background)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(pill)
            .into_any_element()
    }

    pub(crate) fn bump_door_action_gen(&mut self) -> u64 {
        self.door_action_gen = self.door_action_gen.saturating_add(1);
        self.door_action_gen
    }

    pub(crate) fn bump_all_door_field_gens(&mut self) -> u64 {
        self.door_cover_gen = self.door_cover_gen.saturating_add(1);
        self.door_rewrite_gen = self.door_rewrite_gen.saturating_add(1);
        self.bump_door_action_gen()
    }

    fn guard_door_ui_mutation(
        &mut self,
        locked_msg: &str,
        break_msg: &str,
        cx: &mut Context<Self>,
    ) -> Result<Option<u64>, String> {
        if self.session.read(cx).locked {
            self.sync_settings_door_banner(locked_msg.to_owned(), cx);
            return Err(locked_msg.to_owned());
        }
        let Ok(snap) = self.service.snapshot() else {
            return Ok(None);
        };
        if snap.locked {
            self.apply_lock_teardown_if_needed(true, cx);
            self.sync_settings_door_banner(locked_msg.to_owned(), cx);
            return Err(locked_msg.to_owned());
        }
        if self.is_any_break_ui_active(cx) {
            self.sync_settings_door_banner(break_msg.to_owned(), cx);
            return Err(break_msg.to_owned());
        }
        Ok(Some(snap.service_generation))
    }

    pub(crate) fn finish_door_action_from_ui(
        &mut self,
        my_gen: u64,
        snap: DoorGatewaySnapshot,
        success_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.door_action_gen != my_gen || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        Self::notify_settings_posture_change(
            snap.security_profile,
            snap.offline_session_enforced,
            cx,
        );
        if let Some(msg) = snap.last_error.or(snap.policy_error).or(success_notice) {
            self.sync_settings_door_banner(msg, cx);
        }
        self.refresh_all_stores(cx);
        cx.notify();
    }

    pub(crate) fn apply_door_config_from_ui(
        &mut self,
        cfg: DoorGatewayConfig,
        success_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Ok(Some(expected_svc_gen)) = self.guard_door_ui_mutation(
            "Unlock Cloak to change CloakDoor settings.",
            "BreakUI preview active — real CloakDoor state unchanged.",
            cx,
        ) else {
            return;
        };
        let my_gen = self.bump_door_action_gen();
        let (sync_cover, sync_rewrite) = (cfg.cover_traffic, cfg.rewrite_mode);
        let cover_gen = sync_cover.map(|_| {
            self.door_cover_gen = self.door_cover_gen.saturating_add(1);
            self.door_cover_gen
        });
        let rewrite_gen = sync_rewrite.map(|_| {
            self.door_rewrite_gen = self.door_rewrite_gen.saturating_add(1);
            self.door_rewrite_gen
        });
        let svc = self.service.clone();
        crate::integration_shell::spawn_bg_guarded(
            cx,
            move || svc.door_gateway_apply_config(cfg),
            move |this, _| {
                this.service
                    .snapshot()
                    .is_ok_and(|s| !s.locked && s.service_generation == expected_svc_gen)
            },
            move |this, snap, cx| {
                if sync_cover.is_some() || sync_rewrite.is_some() {
                    let live = this.service.door_gateway_snapshot();
                    let cover = sync_cover.filter(|v| {
                        cover_gen == Some(this.door_cover_gen)
                            && *v == live.active_policy.cover_traffic
                    });
                    let rewrite = sync_rewrite.filter(|v| {
                        rewrite_gen == Some(this.door_rewrite_gen) && *v == live.rewrite.mode
                    });
                    if cover.is_some() || rewrite.is_some() {
                        this.persist_settings_door_toggles(cover, rewrite, cx);
                    }
                }
                this.finish_door_action_from_ui(my_gen, snap, success_notice, cx);
            },
        );
    }

    pub(crate) fn toggle_paranoid_mode_from_ui(&mut self, enable: bool, cx: &mut Context<Self>) {
        let Ok(Some(expected_svc_gen)) = self.guard_door_ui_mutation(
            "Unlock Cloak to change Paranoid Mode.",
            "BreakUI preview active — Paranoid Mode unchanged.",
            cx,
        ) else {
            return;
        };
        let my_gen = self.bump_all_door_field_gens();
        let svc = self.service.clone();
        crate::integration_shell::spawn_bg_guarded(
            cx,
            move || svc.door_gateway_set_paranoid_mode(enable),
            move |this, cx| {
                this.door_action_gen == my_gen
                    && !this.session.read(cx).locked
                    && this
                        .service
                        .snapshot()
                        .is_ok_and(|s| !s.locked && s.service_generation == expected_svc_gen)
            },
            move |this, snap, cx| {
                let notice = snap.paranoid.last_notice.clone();
                this.finish_door_action_from_ui(my_gen, snap, notice, cx);
            },
        );
    }

    pub(crate) fn set_security_profile_from_ui(
        &mut self,
        prof: SecurityProfile,
        cx: &mut Context<Self>,
    ) {
        let _ = self.set_security_profile_from_ui_checked(prof, cx);
    }

    pub(crate) fn set_security_profile_from_ui_checked(
        &mut self,
        prof: SecurityProfile,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let locked_msg = "Unlock Cloak before changing Security Profile.";
        if self
            .guard_door_ui_mutation(
                locked_msg,
                "BreakUI preview active — Security Profile unchanged.",
                cx,
            )?
            .is_none()
        {
            self.sync_settings_door_banner(locked_msg.to_owned(), cx);
            return Err(locked_msg.to_owned());
        }
        match self
            .service
            .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(prof))
        {
            Ok(_) => {
                Self::notify_settings_posture_change(
                    prof,
                    self.session.read(cx).offline_session_enforced,
                    cx,
                );
                self.refresh_all_stores(cx);
                cx.notify();
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.sync_settings_door_banner(msg.clone(), cx);
                cx.notify();
                Err(msg)
            }
        }
    }

    fn render_sidebar(
        &self,
        door: &DoorGatewaySnapshot,
        layout: LayoutTier,
        compact: bool,
        rail_w: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        const TOP_SPHERES: [CloakSphere; 7] = [
            CloakSphere::Chat,
            CloakSphere::Local,
            CloakSphere::Cloud,
            CloakSphere::Apps,
            CloakSphere::PrivateFunds,
            CloakSphere::Work,
            CloakSphere::Regents,
        ];
        let pending = self.inbox.read(cx).pending_count();
        let sess = self.session.read(cx).clone();
        let hidden = self.settings_hidden_spheres(cx);
        let show_tips = !sess.locked && self.settings_show_agent_tooltips(cx);
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let paranoid_ep = format!("http://127.0.0.1:{door_port}/v1/cloak/paranoid/status");
        let (icon_only, vertical) = (layout == LayoutTier::Medium, layout == LayoutTier::Wide);
        let dark = cx.theme().is_dark();
        let orange: Hsla = rgb(NoticeTone::SecurityOrange.border_hex(dark)).into();
        let green: Hsla = rgb(NoticeTone::LiveGreen.border_hex(dark)).into();
        let purple: Hsla = rgb(if dark { 0xdb34f2 } else { 0xcb30e0 }).into();
        let (profile_lbl, profile_dot) = if door.paranoid.enabled {
            let degraded = door.paranoid.status.missing_prerequisite.is_some()
                || sess.offline_session_enforced;
            ("Paranoid", if degraded { orange } else { purple })
        } else if sess.offline_session_enforced {
            ("Offline", orange)
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => ("Local", green),
                SecurityProfile::AnonCloud => ("Anon", purple),
                SecurityProfile::PrivateCloud => ("All", cx.theme().primary),
            }
        };
        let rail_color = |sel| {
            if sel {
                cx.theme().sidebar_primary
            } else {
                cx.theme().sidebar_foreground
            }
        };
        let top_items: Vec<AnyElement> = TOP_SPHERES
            .into_iter()
            .filter(|s| {
                *s == CloakSphere::Chat || *s == self.active_sphere || !hidden.contains(s.id())
            })
            .map(|sphere| {
                let selected = !self.help_open && self.active_sphere == sphere;
                rail_item_button(
                    RailItemSpec {
                        id: sphere.id(),
                        label: sphere.rail_label(),
                        icon: Self::sphere_rail_icon(sphere, rail_color(selected)),
                        selected,
                        compact,
                        layout,
                        badge: (sphere == CloakSphere::Apps && pending > 0)
                            .then_some((pending, orange)),
                        unread_dot: sphere == CloakSphere::Chat && self.has_unread_answer,
                    },
                    cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.close_transient_popovers();
                        let is_chat_dbl = sphere == CloakSphere::Chat
                            && ev.click_count() >= 2
                            && ev.click_count().is_multiple_of(2)
                            && this.active_sphere == CloakSphere::Chat
                            && !this.help_open;
                        if is_chat_dbl {
                            if !std::mem::take(&mut this.entered_chat_on_first_click) {
                                this.chat_sidebar_toggle_seq =
                                    this.chat_sidebar_toggle_seq.saturating_add(1);
                            }
                            cx.notify();
                        } else {
                            this.entered_chat_on_first_click = sphere == CloakSphere::Chat
                                && (this.active_sphere != CloakSphere::Chat || this.help_open);
                            this.return_link = None;
                            this.select_sphere(sphere, window, cx);
                        }
                    }),
                    cx,
                )
                .into_any_element()
            })
            .collect();

        let settings_sel = !self.help_open && self.active_sphere == CloakSphere::Settings;
        let pill_variant = |base: Hsla, hover: Hsla, active: Hsla, fg: Hsla, cx: &App| {
            ButtonCustomVariant::new(cx)
                .color(base)
                .foreground(fg)
                .hover(hover)
                .active(active)
        };
        let t = cx.theme();
        let (pill_base, pill_hover, muted_fg) = (
            t.foreground.opacity(0.30),
            t.foreground.opacity(0.11),
            t.muted_foreground,
        );
        let tokens = ThemeTokens::of(cx);
        let footer_btn = |id,
                          label,
                          icon,
                          selected,
                          act: fn(&mut Self, &mut Window, &mut Context<Self>),
                          cx: &Context<Self>| {
            rail_item_button(
                RailItemSpec {
                    id,
                    label,
                    icon,
                    selected,
                    compact,
                    layout,
                    badge: None,
                    unread_dot: false,
                },
                cx.listener(move |this, _, window, cx| act(this, window, cx)),
                cx,
            )
        };
        let help_btn = footer_btn(
            "sidebar-open-help",
            "Help",
            BrandMark::icon(LucideIcon::CircleQuestionMark, 16.)
                .text_color(rail_color(self.help_open))
                .into_any_element(),
            self.help_open,
            |this, window, cx| {
                this.open_help_guide(None, window, cx);
                this.rail_peek_open = false;
            },
            cx,
        );
        let settings_btn = footer_btn(
            CloakSphere::Settings.id(),
            "Settings",
            Self::sphere_rail_icon(CloakSphere::Settings, rail_color(settings_sel)),
            settings_sel,
            |this, window, cx| {
                this.entered_chat_on_first_click = false;
                this.return_link = None;
                this.select_sphere(CloakSphere::Settings, window, cx);
            },
            cx,
        );
        v_flex()
            .id("cloak-sphere-rail")
            .w(rail_w)
            .max_w_full()
            .when(self.rail_peek_open, |r| {
                r.absolute().top_0().left_0().occlude()
            })
            .flex_shrink_0()
            .h_full()
            .px(px(if compact || icon_only { 4. } else { 6. }))
            .pt(px(if vertical { 40. } else { 8. }))
            .pb(px(12.))
            .gap(px(if compact { 3. } else { 4. }))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(tokens.border_subtle)
            .bg(tokens.sidebar_surface)
            .children(top_items)
            .child(
                v_flex()
                    .mt_auto()
                    .pt_2()
                    .border_t_1()
                    .border_color(tokens.divider)
                    .gap(px(if compact { 5. } else { 8. }))
                    .items_center()
                    .child(
                        Button::new("rail-security-profile-pill")
                            .xsmall()
                            .h_auto()
                            .max_w_full()
                            .px(px(
                                if icon_only || (vertical && profile_lbl == "Paranoid") {
                                    2.
                                } else if compact {
                                    5.
                                } else {
                                    7.
                                },
                            ))
                            .py(px(3.))
                            .rounded(px(999.))
                            .accessibility_id("rail-security-profile-pill")
                            .accessibility_label(format!("Security Profile: {profile_lbl}"))
                            .when(show_tips, |b| {
                                b.tooltip(SECURITY_PROFILE_AGENT_SPEC.tooltip_text(
                                    Some("cloak capabilities --json"),
                                    Some(&paranoid_ep),
                                ))
                            })
                            .custom(pill_variant(
                                pill_base, pill_hover, pill_hover, muted_fg, cx,
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_workspace_setting(
                                    SettingsAnchor::Connections,
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                h_flex()
                                    .max_w_full()
                                    .gap_1()
                                    .when(icon_only, |r| r.flex_col().gap_0p5())
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .size(px(6.))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(profile_dot),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(9.5))
                                            .font_medium()
                                            .text_color(muted_fg)
                                            .child(profile_lbl),
                                    ),
                            ),
                    )
                    .when_some(
                        SECURITY_PROFILE_AGENT_SPEC.badge(
                            "agent-badge-security-profile",
                            Some("cloak capabilities --json"),
                            Some(&paranoid_ep),
                            show_tips,
                            cx,
                        ),
                        |el, badge| el.child(badge),
                    )
                    .child(help_btn)
                    .child(settings_btn),
            )
    }

    fn render_return_breadcrumb_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (label, dest) = self.return_link.as_ref()?;
        if self.is_hidden_return_dest(dest, cx) {
            return None;
        }
        let text = format!("Return to {label}");
        Some(
            UiSurface::bar()
                .id("return-breadcrumb-bar")
                .px_3()
                .py_1()
                .justify_between()
                .bg(cx.theme().secondary)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    Button::new("return-breadcrumb-go")
                        .xsmall()
                        .ghost()
                        .accessibility_label(text.clone())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.follow_return_link(window, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(BrandMark::icon(LucideIcon::ChevronLeft, 13.))
                                .child(div().text_xs().font_medium().child(text)),
                        ),
                )
                .child(close_x_btn(
                    "return-breadcrumb-dismiss",
                    "Dismiss return bar",
                    cx.listener(|this, _, _, cx| {
                        this.return_link = None;
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        )
    }

    pub(crate) fn render_network_traffic_sigil(
        &self,
        sess: &AppSession,
        door: &DoorGatewaySnapshot,
        compact_bar: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let port = door.bound_port.unwrap_or(door.configured_port);
        let dark = cx.theme().is_dark();
        let green = NoticeTone::LiveGreen.border_hex(dark);
        let (icon, label, dot_hex, up_on, down_on) = sigil_posture(sess, door, dark);
        let suffix = if door.running {
            ""
        } else if door.suspended {
            " · locked"
        } else if door.last_error.is_some() {
            " · err"
        } else if door.paused {
            " · paused"
        } else {
            " · off"
        };
        let port_text = format!("localhost:{port}{suffix}");
        let port_col = if door.last_error.is_some() {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        let sigil_bar = |active, on_h, off_h, hex| {
            div()
                .w(px(2.5))
                .h(px(if active { on_h } else { off_h }))
                .rounded_sm()
                .bg(if active {
                    Hsla::from(rgb(hex))
                } else {
                    cx.theme().muted_foreground.opacity(0.35)
                })
        };
        let b = Button::new("topbar-network-traffic-sigil")
            .xsmall()
            .disabled(self.session.read(cx).locked)
            .rounded(px(999.))
            .accessibility_id("topbar-network-traffic-sigil")
            .accessibility_label(format!("Network posture: {label}, {port_text}"))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.session.read(cx).locked {
                    return;
                }
                if let Presentation::Open { main, .. } = this.settings_presentation {
                    let _ = cx.update_window(main, |_, w, _| w.activate_window());
                }
                this.traffic_inspector_open = !this.traffic_inspector_open;
                this.agents_popover_open = false;
                cx.notify();
            }))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(div().size(px(6.)).rounded_full().bg(rgb(dot_hex)))
                    .child(BrandMark::icon(icon, 12.).text_color(cx.theme().foreground))
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(label),
                    )
                    .when(!compact_bar, |el| {
                        el.child(
                            h_flex()
                                .gap(px(2.))
                                .items_end()
                                .h(px(10.))
                                .child(sigil_bar(down_on, 9., 4., green))
                                .child(sigil_bar(up_on, 7., 3., dot_hex)),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_features(ThemeTokens::tabular_nums())
                                .text_color(port_col)
                                .child(port_text),
                        )
                    }),
            );
        if self.traffic_inspector_open {
            b.outline().custom(
                ButtonCustomVariant::new(cx)
                    .color(cx.theme().primary)
                    .foreground(cx.theme().foreground)
                    .hover(cx.theme().primary.opacity(0.22)),
            )
        } else {
            b.custom(
                ButtonCustomVariant::new(cx)
                    .color(cx.theme().foreground.opacity(0.30))
                    .foreground(cx.theme().foreground)
                    .hover(cx.theme().foreground.opacity(0.11))
                    .active(cx.theme().foreground.opacity(0.15)),
            )
        }
    }

    fn render_topbar_popovers(
        &self,
        sess: &AppSession,
        door: &DoorGatewaySnapshot,
        pending: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.traffic_inspector_open {
            return Some(self.render_traffic_inspector_popover(sess, door, cx));
        }
        if self.agents_popover_open {
            return Some(self.render_agents_popover(pending, cx));
        }
        None
    }

    fn render_traffic_inspector_popover(
        &self,
        sess: &AppSession,
        door: &DoorGatewaySnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let port = door.bound_port.unwrap_or(door.configured_port);
        let in_break = self.is_any_break_ui_active(cx);
        let profile_name = if door.paranoid.enabled && sess.offline_session_enforced {
            "Paranoid Mode armed · Strict Offline Session (zero network egress)"
        } else if door.paranoid.enabled {
            "Paranoid Mode · Anonymous cloud (Tor), Cover Traffic & Review Rewriter locked on"
        } else if sess.offline_session_enforced {
            "Strict Offline Session (zero network egress)"
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => "Local only (localhost loopback only)",
                SecurityProfile::AnonCloud => "Anonymous cloud (Tor-routed anonymous inference)",
                SecurityProfile::PrivateCloud => "Private cloud (configured providers allowed)",
            }
        };
        let door_state = if door.running {
            format!(
                "listening · {} req",
                Format::thousands(door.requests_handled)
            )
        } else if door.offline_session_enforced {
            "stopped (offline)".to_owned()
        } else if door.suspended {
            "suspended (locked)".to_owned()
        } else if door.paused {
            "paused".to_owned()
        } else if door.last_error.is_some() {
            "error".to_owned()
        } else {
            "stopped".to_owned()
        };
        let profile_locked =
            door.paranoid.enabled || sess.offline_session_enforced || sess.locked || in_break;
        let paranoid_on = door.paranoid.enabled;
        let paranoid_lbl = Format::pick(paranoid_on, "Paranoid Mode: ON", "Paranoid Mode");
        let paranoid_btn = Btn::of(
            "traffic-paranoid-toggle",
            paranoid_lbl,
            if paranoid_on { Btn::Danger } else { Btn::Ghost },
            in_break || sess.locked,
            cx.listener(move |this, _, _, cx| {
                if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                    this.toggle_paranoid_mode_from_ui(!paranoid_on, cx);
                }
            }),
        )
        .when(!paranoid_on, |b| {
            b.with_variant(ButtonVariant::Default).outline()
        })
        .accessibility_label(Format::pick(
            sess.locked,
            "Unlock Cloak to change Paranoid Mode",
            paranoid_lbl,
        ))
        .tooltip(if sess.locked {
            "Unlock Cloak to change Paranoid Mode"
        } else if in_break {
            "Disabled while BreakUI preview is active"
        } else if paranoid_on {
            "Turn off Paranoid Mode and restore previous posture"
        } else {
            "Enable 1-click Paranoid Mode (Anonymous cloud, Tor cover traffic, prompt rewriting)"
        });
        let prof_btns: Vec<_> = [
            (
                SecurityProfile::LocalOnly,
                "traffic-prof-local",
                "Local only",
            ),
            (SecurityProfile::AnonCloud, "traffic-prof-anon", "Anon only"),
            (
                SecurityProfile::PrivateCloud,
                "traffic-prof-private",
                "Private",
            ),
        ]
        .into_iter()
        .map(|(prof, id, lbl)| {
            Btn::v_choice(
                id,
                lbl,
                sess.security_profile == prof,
                move |this, cx| this.set_security_profile_from_ui(prof, cx),
                cx,
            )
            .disabled(profile_locked)
        })
        .collect();
        let door_btn_lbl = if door.running {
            "Pause Door"
        } else if door.paused {
            "Resume Door"
        } else {
            "Start Door"
        };
        let prereq = door
            .paranoid
            .enabled
            .then(|| door.paranoid.status.missing_prerequisite.clone())
            .flatten()
            .map(|p| format!("{}: {p}", door.paranoid.status.pill_label));
        let alerts: Vec<_> = [
            (door.last_error.clone(), cx.theme().danger),
            (door.suspend_reason.clone(), cx.theme().warning),
            (prereq, cx.theme().warning),
        ]
        .into_iter()
        .filter_map(|(msg, col)| msg.map(|m| div().text_xs().text_color(col).child(m)))
        .collect();
        v_flex()
            .id("network-traffic-inspector-bar")
            .w_full()
            .min_w_0()
            .px_4()
            .py_2()
            .gap_1p5()
            .bg(cx.theme().secondary)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                UiSurface::bar()
                    .gap_3()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(UiSurface::heading_xs(profile_name))
                            .child(
                                UiSurface::quiet(
                                    format!(
                                        "CloakDoor localhost:{port} ({door_state}) · Tor {} · Cover: {} · Rewriter: {}",
                                        Format::pick(
                                            door.cover_traffic.tor_available,
                                            "SOCKS5 connected",
                                            "not running",
                                        ),
                                        door.cover_traffic.status_label,
                                        door.rewrite.status_label,
                                    ),
                                    cx,
                                )
                                .font_features(ThemeTokens::tabular_nums()),
                            )
                            .children(alerts),
                    )
                    .child(
                        UiSurface::row_wrap()
                            .child(
                                Btn::of(
                                    "traffic-door-toggle",
                                    door_btn_lbl,
                                    Btn::Ghost,
                                    in_break || sess.locked || sess.offline_session_enforced || door.suspended,
                                    cx.listener(|this, _, _, cx| this.toggle_connected_apps(cx)),
                                )
                                .with_variant(ButtonVariant::Default),
                            )
                            .child(Btn::ghost(
                                "traffic-open-proofs",
                                "Status & Proofs ›",
                                cx.listener(|this, _, window, cx| {
                                    this.open_workspace_setting(
                                        SettingsAnchor::StatusAndProofs,
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(close_x_btn(
                                "traffic-close",
                                "Close network inspector",
                                cx.listener(|this, _, _, cx| {
                                    this.traffic_inspector_open = false;
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .items_start()
                    .child(UiSurface::row_wrap().gap_1().children(prof_btns))
                    .child(
                        UiSurface::row_wrap()
                            .gap_2()
                            .child(paranoid_btn)
                            .when(sess.locked, |el| {
                                el.child(UiSurface::quiet(
                                    "Unlock Cloak to change Paranoid Mode",
                                    cx,
                                ))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_agents_popover(&self, pending: usize, cx: &mut Context<Self>) -> AnyElement {
        let nav_btn = |id: &'static str, lbl: &'static str, kind: Btn, dest: CloakDestination| {
            Btn::act(
                id,
                lbl,
                kind,
                cx.listener(move |this, _, window, cx| {
                    let from_lbl = this.active_sphere.rail_label().to_owned();
                    let from_dest = Self::default_destination_for_sphere(this.active_sphere);
                    this.navigate_with_return(from_lbl, from_dest, dest.clone(), window, cx);
                }),
            )
        };
        UiSurface::bar()
            .id("regents-agents-popover-bar")
            .px_4()
            .py_2()
            .gap_3()
            .justify_between()
            .bg(cx.theme().secondary)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(BrandMark::crown(16., cx.theme().primary))
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(UiSurface::heading_xs("Regents Agents & Connected Apps"))
                            .child(
                                UiSurface::quiet(
                                    format!(
                                        "{} awaiting review",
                                        Format::plural(
                                            pending,
                                            "pending proposal",
                                            "pending proposals",
                                        ),
                                    ),
                                    cx,
                                )
                                .font_features(ThemeTokens::tabular_nums()),
                            ),
                    ),
            )
            .child(
                UiSurface::row_wrap()
                    .child(nav_btn(
                        "agents-pop-open-home",
                        "Agent Home ›",
                        Btn::Ghost,
                        CloakDestination::Apps {
                            sub: AppsSubRoute::AgentHome,
                        },
                    ))
                    .child(nav_btn(
                        "agents-pop-open-regents",
                        "Open Regents ›",
                        Btn::Primary,
                        CloakDestination::regents(RegentsSubRoute::Gallery),
                    ))
                    .child(close_x_btn(
                        "agents-pop-close",
                        "Close agents popover",
                        cx.listener(|this, _, _, cx| {
                            this.agents_popover_open = false;
                            cx.notify();
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_top_status_strip(
        &self,
        door: &DoorGatewaySnapshot,
        layout: LayoutTier,
        narrow_collapse: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let compact = layout.is_compact();
        let show_tips = !sess.locked && self.settings_show_agent_tooltips(cx);
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let door_ep = format!("http://127.0.0.1:{door_port}/v1/context/mcp");
        let crown_col = if self.agents_popover_open {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };
        let quick_btn = topbar_toggle_btn(
            ("topbar-quick-bar", "Toggle Quick Bar", "Quick"),
            BrandMark::icon(LucideIcon::Search, 13.).into_any_element(),
            (self.is_quick_bar_open(cx), sess.locked, compact),
            cx.listener(|this, _, w, cx| {
                let _ = this.dispatch_shell_command(ShellCommand::ToggleQuickBar, w, cx);
            }),
        );
        let wheel_btn = topbar_toggle_btn(
            ("topbar-command-wheel", "Toggle Command Wheel", "Wheel"),
            BrandMark::icon(LucideIcon::Compass, 13.).into_any_element(),
            (self.is_command_wheel_open(cx), sess.locked, compact),
            cx.listener(|this, _, w, cx| {
                let _ = this.dispatch_shell_command(ShellCommand::ToggleCommandWheel, w, cx);
            }),
        );
        let agents_btn = topbar_toggle_btn(
            ("topbar-regents-agents", "Regents Agents", "Agents"),
            BrandMark::crown(13., crown_col).into_any_element(),
            (self.agents_popover_open, sess.locked, compact),
            cx.listener(|this, _, _, cx| {
                if !this.session.read(cx).locked {
                    this.agents_popover_open = !this.agents_popover_open;
                    this.traffic_inspector_open = false;
                    cx.notify();
                }
            }),
        );
        let title = if self.help_open {
            "Cloak Guide"
        } else if layout.is_narrow() && self.active_sphere == CloakSphere::Apps {
            self.active_sphere.rail_label()
        } else {
            self.active_sphere.full_title()
        };
        h_flex()
            .id("cloak-top-status-bar")
            .w_full()
            .min_w_0()
            .when(compact, |el| el.px_2().py_1p5())
            .when(!compact, |el| el.px_4().py_2())
            .gap_2()
            .items_center()
            .justify_between()
            .flex_wrap()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .when(narrow_collapse, |el| {
                        el.child(
                            Button::new("topbar-rail-peek")
                                .xsmall()
                                .ghost()
                                .track_focus(&self.rail_peek_focus)
                                .aria_expanded(self.rail_peek_open)
                                .accessibility_id("topbar-rail-peek")
                                .accessibility_label(Format::pick(
                                    self.rail_peek_open,
                                    "Hide sidebar",
                                    "Show sidebar",
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.rail_peek_open = !this.rail_peek_open;
                                    window.focus(&this.rail_peek_focus, cx);
                                    cx.notify();
                                }))
                                .child(BrandMark::icon(LucideIcon::PanelLeft, 14.)),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(compact, |el| el.text_sm())
                            .when(!compact, |el| el.text_base())
                            .font_semibold()
                            .child(title),
                    )
                    .when(self.help_open, |el| {
                        el.child(
                            Btn::of(
                                "help-replay-onboarding",
                                "Replay Onboarding & Tour",
                                Btn::Ghost,
                                sess.locked,
                                cx.listener(|this, _, w, cx| {
                                    this.replay_onboarding_and_tour(w, cx)
                                }),
                            )
                            .tooltip(Format::pick(
                                sess.locked,
                                "Unlock Cloak to replay onboarding",
                                "Reopen the Welcome to Cloak guide and Route Tour",
                            )),
                        )
                    }),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .items_center()
                    .flex_wrap()
                    .child(quick_btn)
                    .child(wheel_btn)
                    .child(agents_btn)
                    .child(
                        self.render_network_traffic_sigil(&sess, door, compact, cx)
                            .when(show_tips, |b| {
                                b.tooltip(
                                    CLOAKDOOR_AGENT_SPEC.tooltip_text(
                                        Some("cloak home status --json"),
                                        Some(&door_ep),
                                    ),
                                )
                            }),
                    )
                    .when_some(
                        CLOAKDOOR_AGENT_SPEC.badge(
                            "agent-badge-cloakdoor",
                            Some("cloak home status --json"),
                            Some(&door_ep),
                            show_tips,
                            cx,
                        ),
                        |el, badge| el.child(badge),
                    )
                    .when(sess.locked, |el| {
                        el.child(Btn::primary(
                            "topbar-unlock",
                            Format::pick(sess.os_auth_in_progress, "Authenticating…", "Unlock"),
                            sess.os_auth_in_progress,
                            cx.listener(|this, _, _, cx| this.request_verified_unlock(cx)),
                        ))
                    }),
            )
    }

    fn sync_context_prompt_focus(
        &mut self,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if locked || self.is_any_break_ui_active(cx) {
            self.active_context_prompt = None;
        }
        if let Some(prompt) = &self.active_context_prompt {
            if self.context_prompt_restore.as_ref().map(|(id, _)| *id) != Some(prompt.prompt_id) {
                let prev = self
                    .context_prompt_restore
                    .take()
                    .map(|(_, f)| f)
                    .or_else(|| window.focused(cx))
                    .unwrap_or_else(|| self.window_focus.clone());
                self.context_prompt_restore = Some((prompt.prompt_id, prev));
                window.focus(&self.context_prompt_focus[3], cx);
            }
        } else if let Some((_, prev)) = self.context_prompt_restore.take()
            && !locked
        {
            window.focus(&prev, cx);
        }
    }

    fn sync_locked_window_title(
        &mut self,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.last_locked_title_cleared == locked {
            return;
        }
        self.last_locked_title_cleared = locked;
        if locked {
            window.set_window_title("Cloak");
            window.close_all_dialogs(cx);
        } else {
            let title = cx
                .try_global::<crate::updater::AppBundleIdentity>()
                .map(|id| id.display_name.clone())
                .unwrap_or_else(|| "Cloak".into());
            window.set_window_title(&title);
            window.focus(&self.window_focus, cx);
            if matches!(self.settings_presentation, Presentation::AfterUnlock) {
                cx.defer_in(window, |ws, w, cx| {
                    ws.show_settings_window(w, cx);
                });
            }
        }
    }

    fn handle_root_capture_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = &self.active_context_prompt {
            match ev.keystroke.key.as_str() {
                "escape" => self.answer_context_prompt(prompt.prompt_id, None, cx),
                "tab" => {
                    let buttons = &self.context_prompt_focus;
                    let idx = buttons
                        .iter()
                        .position(|f| f.is_focused(window))
                        .unwrap_or(3);
                    let step = if ev.keystroke.modifiers.shift {
                        buttons.len() - 1
                    } else {
                        1
                    };
                    window.focus(&buttons[(idx + step) % buttons.len()], cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        if self.is_settings_recording_shortcut(cx) || self.session.read(cx).locked {
            return;
        }
        if self.onboarding.modal_open {
            if ev.keystroke.key == "escape" {
                self.dismiss_onboarding_modal(true, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if Self::is_explicit_shell_overlay_chord(&ev.keystroke)
            && self.handle_shell_shortcut(&ev.keystroke, window, cx)
        {
            cx.stop_propagation();
        }
    }

    fn handle_root_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_context_prompt.is_some() || self.is_settings_recording_shortcut(cx) {
            return;
        }
        let locked = self.session.read(cx).locked;
        if self.onboarding.modal_open && !locked {
            if ev.keystroke.key == "escape" {
                self.dismiss_onboarding_modal(true, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if !locked && self.handle_shell_shortcut(&ev.keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        let key = ev.keystroke.key.as_str();
        if key == "escape" && self.rail_peek_open {
            self.rail_peek_open = false;
            window.focus(&self.rail_peek_focus, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if locked {
            return;
        }
        if key == "f1" {
            if self.help_open {
                self.close_help_guide(window, cx);
            } else {
                self.open_help_guide(None, window, cx);
            }
            return;
        }
        if key == "escape" {
            if self.traffic_inspector_open || self.agents_popover_open {
                self.traffic_inspector_open = false;
                self.agents_popover_open = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let closed = (self.active_sphere == CloakSphere::Cloud
                && self.close_cloud_providers_menu(cx))
                || (self.help_open && {
                    self.close_help_guide(window, cx);
                    true
                })
                || (self.active_review.is_some() && {
                    self.close_review(window, cx);
                    true
                });
            if closed {
                cx.stop_propagation();
                return;
            }
        }
        let m = ev.keystroke.modifiers;
        if (m.platform || m.control) && !m.alt && !m.shift && key == "[" {
            let handled = self.follow_return_link(window, cx)
                || (self.active_sphere == CloakSphere::Cloud && self.cloud_back_to_overview(cx))
                || (self.active_sphere == CloakSphere::PrivateFunds
                    && self.private_funds_back_to_overview(window, cx));
            if handled {
                cx.stop_propagation();
                return;
            }
        }
        let _ = self.try_handle_sphere_shortcut(ev, window, cx);
    }
}

fn init_native_hotkeys(
    service: &DesktopService,
    window_id: &str,
    cx: &mut Context<WorkspaceWindow>,
) {
    let disabled =
        std::env::var_os("CLOAK_DISABLE_NATIVE_HOTKEYS").is_some_and(|v| !v.is_empty() && v != "0");
    if !is_interactive_host(service) || disabled {
        return;
    }
    let Some(rx) = crate::spheres::settings::init_native_hotkeys(window_id, &service.db_path(), cx)
    else {
        return;
    };
    let task = cx.spawn(async move |_, cx| {
        while let Ok(ev) = rx.recv().await {
            let action = ev.action_id;
            cx.update(|cx| {
                if crate::spheres::settings::handle_native_hotkey_while_recording(&action, cx)
                    || (action == "pop_out_chat"
                        && crate::spheres::chat::popout::dock_focused_popout_if_active(cx))
                {
                    return;
                }
                let Some((handle, ent)) = pick_live_workspace_target(cx) else {
                    return;
                };
                let _ = cx.update_window(handle, |_, window, cx| {
                    cx.activate(true);
                    window.activate_window();
                    let _ = ent.update(cx, |this, cx| {
                        if !this.session.read(cx).locked && !this.onboarding.modal_open {
                            let _ = this.dispatch_shortcut_action(&action, window, cx);
                        }
                    });
                });
            });
        }
    });
    cx.global_mut::<StartupNativeHotkeysGlobal>().task = Some(task);
}

fn init_native_tray(
    service: &DesktopService,
    sess: &AppSession,
    profile_label: &str,
    cx: &mut Context<WorkspaceWindow>,
) {
    if !is_interactive_host(service)
        || service.has_external_readonly_host()
        || std::env::var_os("CLOAK_DISABLE_NATIVE_TRAY").is_some()
    {
        return;
    }
    let (door, cloud) = (
        service.door_gateway_snapshot(),
        service.cloud_routing_snapshot(),
    );
    if cx.has_global::<NativeTrayGlobal>() {
        let avail = crate::updater::updater_available_version(cx);
        apply_native_tray_state(
            build_tray_menu_state_from(&door, Some(&cloud), sess, profile_label, avail),
            cx,
        );
        return;
    }
    let ident = crate::updater::current_bundle_identity(cx);
    let init_state = build_tray_menu_state_from(&door, Some(&cloud), sess, profile_label, None);
    let cfg = NativeTrayConfig {
        bundle_id: ident.bundle_id,
        display_name: ident.display_name,
        dev_letter: ident.dev_letter,
        is_dev: ident.is_dev,
        initial_state: init_state.clone(),
    };
    let (tx, rx) = smol::channel::bounded::<TrayAction>(32);
    let handle = Arc::new(NativeTrayHandle::attach(
        cfg,
        Arc::new(move |a| {
            let _ = tx.try_send(a);
        }),
    ));
    let status = handle.status();
    let task = cx.spawn(async move |_, cx| {
        while let Ok(action) = rx.recv().await {
            cx.update(|cx| dispatch_tray_action_on_app(action, cx));
        }
    });
    cx.set_global(NativeTrayGlobal {
        icons: AppIconVisibility::DockAndMenuBar,
        handle: Some(handle),
        status,
        last_state: Some(init_state),
        _task: Some(task),
    });
}

fn init_door_bootstrap(
    service: &DesktopService,
    window_id: &str,
    cx: &mut Context<WorkspaceWindow>,
) {
    if !is_interactive_host(service)
        || service.has_external_readonly_host()
        || std::env::var_os("CLOAK_DISABLE_DOOR_AUTOSTART").is_some()
    {
        return;
    }
    let (port, spend, daily, monthly, per_call, rewrite) =
        WorkspaceWindow::settings_door_bootstrap_prefs(window_id, &service.db_path(), cx);
    if let Some(start) =
        service.prepare_door_gateway_bootstrap(port, spend, daily, monthly, per_call, rewrite)
    {
        crate::integration_shell::spawn_bg_apply(cx, start, |this, (), cx| {
            this.refresh_all_stores(cx);
            cx.notify();
        });
    }
}

fn bind_workspace_close_sub(
    my_win_id: WindowId,
    window_id: &str,
    service: &DesktopService,
    cx: &mut Context<WorkspaceWindow>,
) -> Subscription {
    let (weak, key, svc) = (cx.weak_entity(), window_id.to_owned(), service.clone());
    cx.on_window_closed(move |cx, closed_id| {
        if closed_id != my_win_id {
            return;
        }
        let empty = cx.has_global::<StartupNativeHotkeysGlobal>()
            && cx.update_global::<StartupNativeHotkeysGlobal, bool>(|g, _| {
                g.targets.remove(&closed_id);
                g.targets.is_empty()
            });
        if empty {
            crate::updater::cancel_active_update(None, cx);
            let _ = svc.handle_lifecycle_event(LifecycleEvent::WindowClosed);
            svc.teardown_custody_sidecars("Last workspace window closed");
            crate::spheres::settings::SettingsGlobal::on_hard_lock(cx);
        }
        crate::spheres::settings::evict_kv_toggle_state(&key, cx);
        let weak = weak.clone();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                this._stream_task = None;
                this.resync_retry_task = None;
                this.cancel_pending_presence_task(None);
                this.teardown_private_funds_on_leave(cx);
                this.purge_shell_overlays_on_lock_event(cx);
            });
        });
    })
}

fn spawn_event_wakeup_loop(
    handle: AnyWindowHandle,
    wakeup_rx: smol::channel::Receiver<()>,
    cx: &mut Context<WorkspaceWindow>,
) -> Task<()> {
    cx.spawn(async move |weak, cx| {
        while wakeup_rx.recv().await.is_ok() {
            let keep = cx.update_window(handle, |_, window, cx| {
                let active = window.is_window_active();
                weak.update(cx, |this, cx| {
                    this.last_window_active = active;
                    this.drain_service_events(cx);
                    let mut drained = 0usize;
                    while drained < MAX_ACTIVATIONS_PER_WAKE
                        && this.poll_activation_signal(window, cx)
                    {
                        drained += 1;
                    }
                    if drained == MAX_ACTIVATIONS_PER_WAKE
                        && this
                            .instance_lock
                            .as_ref()
                            .is_some_and(|l| l.has_pending_activation_signals())
                        && let Ok(sub) = this.subscriber.lock()
                    {
                        sub.rearm_wakeup();
                    }
                })
            });
            if !matches!(keep, Ok(Ok(()))) {
                break;
            }
        }
    })
}

fn tray_action_to_menu(action: TrayAction) -> Option<TrayMenuAction> {
    Some(match action {
        TrayAction::OpenChat => TrayMenuAction::ShowChat,
        TrayAction::ConnectCodingAgents => TrayMenuAction::ShowApps,
        TrayAction::ShowLocal => TrayMenuAction::ShowLocal,
        TrayAction::ShowWork => TrayMenuAction::ShowWork,
        TrayAction::ShowCloud => TrayMenuAction::ShowCloud,
        TrayAction::ShowPrivateFunds => TrayMenuAction::ShowPrivateFunds,
        TrayAction::OpenSettings => TrayMenuAction::ShowSettings,
        _ => return None,
    })
}

fn is_terminal_review_state(st: &str) -> bool {
    matches!(
        st,
        "declined"
            | "grant_revoked"
            | "caller_disconnected"
            | "cancelled"
            | "cancelled_before_dispatch"
            | "expired"
            | "confirmed"
            | "completed"
            | "reverted_with_fees"
    )
}

fn close_x_btn(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .accessibility_label(label)
        .on_click(on_click)
        .child(BrandMark::icon(LucideIcon::X, 12.))
}

fn topbar_toggle_btn(
    (id, a11y_label, text): (&'static str, &'static str, &'static str),
    icon: AnyElement,
    (active, locked, compact): (bool, bool, bool),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let b = Button::new(id)
        .xsmall()
        .disabled(locked)
        .accessibility_id(id)
        .accessibility_label(a11y_label)
        .on_click(on_click)
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(icon)
                .when(!compact, |el| el.child(div().text_xs().child(text))),
        );
    if active { b.primary() } else { b.ghost() }
}

fn sigil_posture(
    sess: &AppSession,
    door: &DoorGatewaySnapshot,
    dark: bool,
) -> (LucideIcon, &'static str, u32, bool, bool) {
    let orange = NoticeTone::SecurityOrange.border_hex(dark);
    let green = NoticeTone::LiveGreen.border_hex(dark);
    let gray = if dark { 0x98989d } else { 0x8e8e93 };
    let purple = if dark { 0xdb34f2 } else { 0xcb30e0 };
    let tor = door.cover_traffic.tor_available;
    if sess.offline_session_enforced {
        (
            LucideIcon::WifiOff,
            Format::pick(door.paranoid.enabled, "Paranoid · Off", "Offline"),
            gray,
            false,
            false,
        )
    } else if door.paranoid.enabled {
        let hex = if door.paranoid.status.missing_prerequisite.is_some() {
            orange
        } else {
            purple
        };
        (LucideIcon::Shield, "Paranoid", hex, tor, door.running)
    } else {
        match sess.security_profile {
            SecurityProfile::LocalOnly => {
                let hex = if door.last_error.is_some() {
                    NoticeTone::ErrorRed.border_hex(dark)
                } else if door.running {
                    green
                } else {
                    gray
                };
                (LucideIcon::Lock, "Local", hex, false, door.running)
            }
            SecurityProfile::AnonCloud => (
                LucideIcon::Shield,
                Format::pick(tor, "Tor", "Tor off"),
                if tor { 0x56B4E9u32 } else { orange },
                tor,
                door.running,
            ),
            SecurityProfile::PrivateCloud => (
                LucideIcon::Radio,
                "Cloud",
                if door.last_error.is_some() {
                    NoticeTone::ErrorRed.border_hex(dark)
                } else {
                    NoticeTone::InfoBlue.border_hex(dark)
                },
                true,
                door.running,
            ),
        }
    }
}

fn apply_native_tray_state(next: TrayMenuState, cx: &mut App) {
    let handle = cx.update_global::<NativeTrayGlobal, Option<Arc<NativeTrayHandle>>>(|g, _| {
        if g.last_state.as_ref() == Some(&next) {
            return None;
        }
        g.last_state = Some(next.clone());
        g.handle.clone()
    });
    if let Some(h) = handle {
        h.update(&next);
    }
}

pub fn sync_native_tray_after_lock(
    door: &DoorGatewaySnapshot,
    locked: bool,
    offline_session: bool,
    security_profile: SecurityProfile,
    cx: &mut App,
) {
    if !cx.has_global::<NativeTrayGlobal>() {
        return;
    }
    let profile_label = cx
        .try_global::<NativeTrayGlobal>()
        .and_then(|g| g.last_state.as_ref().map(|s| s.profile_label.clone()))
        .unwrap_or_default();
    let avail = crate::updater::updater_available_version(cx);
    apply_native_tray_state(
        build_tray_menu_state(
            door,
            None,
            locked,
            offline_session,
            security_profile,
            profile_label,
            avail,
        ),
        cx,
    );
}

fn build_tray_menu_state(
    door: &DoorGatewaySnapshot,
    cloud: Option<&cloak_desktop_service::CloudAgentRoutingSnapshot>,
    locked: bool,
    offline_session: bool,
    security_profile: SecurityProfile,
    profile_label: String,
    available_version: Option<String>,
) -> TrayMenuState {
    let wire = match security_profile {
        SecurityProfile::LocalOnly => "localOnly",
        SecurityProfile::AnonCloud => "anonCloud",
        SecurityProfile::PrivateCloud => "privateCloud",
    };
    let gate = evaluate_signed_updater_gate(wire, offline_session, false);
    TrayMenuState {
        door_port: door.bound_port.unwrap_or(door.configured_port),
        door_running: door.running,
        door_paused: door.paused,
        door_suspended: door.suspended,
        offline_session,
        locked,
        update_allowed: gate.check_allowed,
        available_version,
        profile_label,
        cloud_routing_enabled: cloud.is_some_and(|c| c.enabled),
        cloud_route_label: cloud
            .map_or_else(|| "Boundless · Tempo".into(), |c| c.route_label.clone()),
        cloud_next_route_label: cloud
            .map_or_else(|| "Boundless · Base".into(), |c| c.next_route_label.clone()),
        cloud_tor_enabled: cloud.is_none_or(|c| c.token_tor),
        cloud_can_toggle_tor: cloud.is_some_and(|c| c.can_toggle_tor),
        cloud_allowance_label: cloud
            .map_or_else(|| "Standard limits".into(), |c| c.allowance_label.clone()),
        cloud_has_active_session: cloud.is_some_and(|c| c.active_session_label.is_some()),
        cloud_routing_blocked: cloud.is_some_and(|c| c.blocked),
    }
}

fn build_tray_menu_state_from(
    door: &DoorGatewaySnapshot,
    cloud: Option<&cloak_desktop_service::CloudAgentRoutingSnapshot>,
    sess: &AppSession,
    profile_label: &str,
    available_version: Option<String>,
) -> TrayMenuState {
    build_tray_menu_state(
        door,
        cloud,
        sess.locked,
        sess.offline_session_enforced,
        sess.security_profile,
        profile_label.to_owned(),
        available_version,
    )
}

impl Focusable for WorkspaceWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.window_focus.clone()
    }
}

impl Render for WorkspaceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.active_sphere == CloakSphere::Local {
            self.sync_candidate_input(window, cx);
        }
        self.sync_boundless_review(window, cx);
        self.sync_chat_unread_state(None, cx);
        self.frame_count = self.frame_count.saturating_add(1);
        if self.frame_count == 1
            && let Some((start, slot)) = self.first_frame_probe.take()
            && let Ok(mut g) = slot.lock()
        {
            *g = Some(start.elapsed().as_secs_f64() * 1000.0);
        }

        let layout = LayoutTier::from_viewport(window.viewport_size().width, window.rem_size());
        let narrow_collapse = layout.is_compact()
            || (layout == LayoutTier::Medium && self.settings_sidebar_auto_collapse(cx));
        if !narrow_collapse {
            self.rail_peek_open = false;
            if self.rail_peek_focus.is_focused(window) {
                window.focus(&self.window_focus, cx);
            }
        }
        let rail_layout = if self.rail_peek_open {
            LayoutTier::Compact
        } else {
            layout
        };
        let dense = self.settings_pane_density_compact(cx);
        let raw_w = rail_layout.rail_width(dense);
        let rail_w = if rail_layout.is_narrow() {
            px(raw_w).max(window.rem_size() * (raw_w / 16.))
        } else {
            px(raw_w)
        };
        let pane_w = window.viewport_size().width - if narrow_collapse { px(0.) } else { rail_w };
        let sess = self.session.read(cx).clone();
        self.sync_context_prompt_focus(sess.locked, window, cx);
        self.sync_locked_window_title(sess.locked, window, cx);
        if sess.locked && (self.onboarding.modal_open || self.onboarding.tour_open) {
            self.onboarding.close_for_lock();
        }
        if self.onboarding.tour_open {
            self.onboarding.sync_active_sphere(self.active_sphere);
        }
        if self.active_sphere != CloakSphere::PrivateFunds
            || self.help_open
            || sess.locked
            || sess.offline_session_enforced
            || sess.security_profile == SecurityProfile::LocalOnly
        {
            self.evict_private_funds_qr_slot(cx);
        }

        let door = self.service.door_gateway_snapshot();
        let pending = self.inbox.read(cx).pending_count();
        let breadcrumb = self.render_return_breadcrumb_bar(cx);
        let tour_strip =
            self.render_route_tour_strip(door.bound_port.unwrap_or(door.configured_port), cx);
        let popover = self.render_topbar_popovers(&sess, &door, pending, cx);
        let onboarding_modal = self
            .active_context_prompt
            .is_none()
            .then(|| self.render_onboarding_modal(&door, window, cx))
            .flatten();

        div()
            .id("cloak-desktop-root")
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                if !this.session.read(cx).locked
                    && this.active_context_prompt.is_none()
                    && !this.onboarding.modal_open
                    && !window.has_active_dialog(cx)
                    && !this.is_quick_bar_open(cx)
                    && !this.is_command_wheel_open(cx)
                    && !this.is_settings_recording_shortcut(cx)
                {
                    this.select_sphere(CloakSphere::Settings, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                if this.saved_work.update(cx, |e, cx| e.close(window, cx)) {
                    window.remove_window();
                }
            }))
            .relative()
            .when(
                self.active_sphere != CloakSphere::Chat || self.help_open || sess.locked,
                |root| root.track_focus(&self.window_focus),
            )
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(Self::handle_root_capture_key_down))
            .on_key_down(cx.listener(Self::handle_root_key_down))
            .child(
                h_flex()
                    .size_full()
                    .when(
                        self.service.platform_capabilities().transparent_titlebar
                            && !window.is_fullscreen()
                            && !matches!(self.settings_presentation, Presentation::Inline),
                        |row| row.pt(px(32.)),
                    )
                    .when(!narrow_collapse, |row| {
                        row.child(self.render_sidebar(&door, rail_layout, dense, rail_w, cx))
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_top_status_strip(&door, layout, narrow_collapse, cx))
                            .when_some(popover, |col, p| col.child(p))
                            .when_some(breadcrumb, |col, b| col.child(b))
                            .when_some(tour_strip, |col, t| col.child(t))
                            .when_some(
                                self.active_context_prompt
                                    .is_none()
                                    .then(|| self.render_live_context_prompt_banner(cx))
                                    .flatten(),
                                |col, b| col.child(b),
                            )
                            .child(div().flex_1().overflow_hidden().map(|el| {
                                let s = self.session.read(cx);
                                let body = if s.locked {
                                    let reason = s.lock_reason.clone().unwrap_or_else(|| {
                                        "Locked. Re-authenticate to continue.".into()
                                    });
                                    let busy = s.os_auth_in_progress;
                                    let unlock = Btn::primary(
                                        "wallet-unlock-btn",
                                        Format::pick(
                                            busy,
                                            "Authenticating…",
                                            "Re-authenticate (Fresh Snapshot)",
                                        ),
                                        busy,
                                        cx.listener(|this, _, _, cx| {
                                            this.request_verified_unlock(cx)
                                        }),
                                    )
                                    .small();
                                    el.child(
                                        EmptyState::new(
                                            "workspace-lock-curtain",
                                            "Cloak is locked",
                                            reason,
                                        )
                                        .icon(LucideIcon::Lock)
                                        .centered()
                                        .action(unlock)
                                        .render(cx)
                                        .size_full()
                                        .bg(ThemeTokens::of(cx).canvas)
                                        .border_0(),
                                    )
                                } else if self.help_open {
                                    el.child(self.render_help_guide_surface(cx))
                                } else {
                                    match self.active_sphere {
                                        CloakSphere::Chat => el.child(self.render_chat_sphere(cx)),
                                        CloakSphere::Local => el.child(
                                            self.render_local_sphere_with_tabs(window, pane_w, cx),
                                        ),
                                        CloakSphere::Cloud => {
                                            el.child(self.render_cloud_sphere(cx))
                                        }
                                        CloakSphere::Apps => el
                                            .child(self.render_apps_and_review(window, pane_w, cx)),
                                        CloakSphere::PrivateFunds => {
                                            el.child(self.render_private_funds_sphere(window, cx))
                                        }
                                        CloakSphere::Work => el.child(self.render_work_sphere(cx)),
                                        CloakSphere::Regents => {
                                            el.child(self.render_regents_sphere(cx))
                                        }
                                        CloakSphere::Settings => {
                                            el.child(self.render_settings_sphere(cx))
                                        }
                                    }
                                };
                                body.when(self.rail_peek_open, |b| {
                                    b.child(self.render_sidebar(
                                        &door,
                                        rail_layout,
                                        dense,
                                        rail_w,
                                        cx,
                                    ))
                                })
                            }))
                            .when(SHOW_BREAK_UI && !self.session.read(cx).locked, |col| {
                                col.child(self.render_floating_break_ui_bar(cx))
                            }),
                    ),
            )
            .children(self.render_shell_overlays(window, cx))
            .when_some(onboarding_modal, |root, modal| root.child(modal))
    }
}
