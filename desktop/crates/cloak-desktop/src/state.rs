//! Separated §2 GPUI entity stores: `AppSession`, `InboxStore`, `FundsStore`, `ChatStore`,
//! and `(proposal_id, revision, service_generation)`-keyed `ReviewSession`.

use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    ChatReplayState, DesktopService, JuniperAgentRun, NotificationIntent, ReadOnlyHostSnapshot,
    ServiceSnapshot, TrayStatusProjection,
};
use cloak_preferences::{
    PreferencesDocument, PreferencesPreview, RemovePlanPreview, ShareApplyResult, ShareCheckReport,
    SharePlanPreview,
};
use cloak_ui_kit::BreakUiMode;
use gpui_kit::{App, Context};
use std::collections::BTreeSet;
use wallet_clear_sign_core::{
    DecimalParseError, DisplayLocale, InboxProposalRef, OwnerReviewProjection, Position,
    ReviewSemantics, U256, parse_checked_decimal,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloakSphere {
    Chat,
    Local,
    Cloud,
    Apps,
    PrivateFunds,
    Work,
    Regents,
    Settings,
}

impl CloakSphere {
    pub const ALL: &'static [Self] = &[
        Self::Chat,
        Self::Local,
        Self::Cloud,
        Self::Apps,
        Self::PrivateFunds,
        Self::Work,
        Self::Regents,
        Self::Settings,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Chat => "sphere-chat",
            Self::Local => "sphere-local",
            Self::Cloud => "sphere-cloud",
            Self::Apps => "sphere-apps",
            Self::PrivateFunds => "sphere-private-funds",
            Self::Work => "sphere-work",
            Self::Regents => "sphere-regents",
            Self::Settings => "sphere-settings",
        }
    }

    pub const fn rail_label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Local => "Local",
            Self::Cloud => "Cloud",
            Self::Apps => "Apps",
            Self::PrivateFunds => "Private",
            Self::Work => "Work",
            Self::Regents => "Regents",
            Self::Settings => "Settings",
        }
    }

    pub const fn full_title(self) -> &'static str {
        match self {
            Self::Cloud => "Cloud & Credits",
            Self::Apps => "Connected Apps & Agent Home",
            Self::PrivateFunds => "Private Funds",
            Self::Work => "Local Work",
            Self::Chat | Self::Local | Self::Regents | Self::Settings => self.rail_label(),
        }
    }
}

pub(crate) const ANTSEED_DESCRIPTION: &str =
    "Serve local inference with Antseed Colony, verify peers, and route buyer requests.";
pub(crate) const PEARL_DESCRIPTION: &str = concat!(
    "Run inference on curated open-weight models via Pearl’s prepaid USD ",
    "OpenAI-compatible API with local spend caps."
);

pub(crate) mod gallery {
    use cloak_ui_kit::{BrandMark, Btn, LucideIcon, NoticeTone, ThemeTokens, UiSurface};
    use gpui_kit::component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
    };
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::*;
    use std::collections::BTreeSet;

    const GROUP: &str = "sphere-gallery-card";

    // Keep the button in layout and in the tab order, including when the pointer is elsewhere.
    fn action(button: Button) -> Button {
        button
            .opacity(0.)
            .group_hover(GROUP, |s| s.opacity(1.))
            .focus(|s| s.opacity(1.))
    }

    pub(crate) fn icon(id: String, label: String, icon: LucideIcon) -> Button {
        action(
            Button::new(id)
                .ghost()
                .xsmall()
                .size(px(24.))
                .p_0()
                .rounded(px(6.))
                .accessibility_label(label.clone())
                .tooltip(label)
                .child(BrandMark::icon(icon, 14.)),
        )
    }

    pub(crate) fn card<V: 'static>(
        base: Stateful<Div>,
        toggle_pin: impl Fn(String, &mut App) + 'static,
        (pins, key): (&BTreeSet<String>, String),
        title: &str,
        (id, verb): (String, &'static str),
        cx: &Context<V>,
        navigate: impl Fn(&mut V, &mut Window, &mut Context<V>) + Copy + 'static,
    ) -> (Stateful<Div>, Div) {
        let pinned = pins.contains(&key);
        let open = move |this: &mut V, _: &ClickEvent, w: &mut Window, cx: &mut Context<V>| {
            cx.stop_propagation();
            navigate(this, w, cx);
        };
        let launch = Btn::act(id, verb, Btn::Ghost, cx.listener(open))
            .accessibility_label(format!("{verb} {title}"));
        let tok = ThemeTokens::of(cx);
        let hover = tok.fg.opacity(if tok.dark { 0.055 } else { 0.045 });
        let press = tok.fg.opacity(if tok.dark { 0.115 } else { 0.095 });
        let card = base
            .relative()
            .group(GROUP)
            .rounded(px(10.))
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(open))
            .child(
                div()
                    .id(format!("gallery-card-tint-{key}"))
                    .absolute()
                    .inset_0()
                    .rounded(px(9.))
                    .group_hover(GROUP, |s| s.bg(hover))
                    .group_active(GROUP, |s| s.bg(press)),
            )
            .when(pinned, |card| {
                let blue: Hsla = NoticeTone::InfoBlue.border_color(cx).into();
                card.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        // GPUI caps radii at half the box size. Keep the blue tip inside the padding.
                        .size(px(20.))
                        .rounded_tr(px(10.))
                        .bg(linear_gradient(
                            45.,
                            linear_color_stop(blue.opacity(0.), 0.68),
                            linear_color_stop(blue, 0.72),
                        )),
                )
            });
        let owner = cx.entity_id();
        let (label, glyph) = if pinned {
            ("Unpin", LucideIcon::PinOff)
        } else {
            ("Pin", LucideIcon::Pin)
        };
        let pin = icon(format!("pin-{key}"), format!("{label} {title}"), glyph)
            .toggled(pinned)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                toggle_pin(key.clone(), cx);
                cx.notify(owner);
            });
        (
            card,
            UiSurface::row_wrap()
                .gap_1()
                .child(action(launch))
                .child(pin),
        )
    }
}

/// Work overview and integration availability across desktop platforms.
#[derive(Debug, Clone, Copy)]
pub struct LocalWorkIntegration {
    pub id: &'static str,
    pub label: &'static str,
    pub category: &'static str,
    pub scope_note: &'static str,
}

pub const LOCAL_WORK_INTEGRATIONS: &[LocalWorkIntegration] = {
    const COMPUTE: &str = "Earn & Compute";
    const MARKETS: &str = "Markets & Bounties";
    const SHARED: &str = "Shared route (macOS / Win / Linux)";

    const fn integration(
        id: &'static str,
        label: &'static str,
        category: &'static str,
        scope_note: &'static str,
    ) -> LocalWorkIntegration {
        LocalWorkIntegration {
            id,
            label,
            category,
            scope_note,
        }
    }

    &[
        integration("overview", "Overview", "Summary", "Shared desktop overview"),
        integration(
            "darkbloom",
            "Darkbloom",
            COMPUTE,
            "Host-only (macOS upstream)",
        ),
        integration("antseed", "Antseed", COMPUTE, SHARED),
        integration(
            "malibu",
            "Malibu",
            COMPUTE,
            "Client shared route pending; MLX Host macOS-only",
        ),
        integration("taskmarket", "Taskmarket", MARKETS, SHARED),
        integration("poidh", "POIDH", MARKETS, SHARED),
        integration("arkhai", "Arkhai SCM", MARKETS, SHARED),
        integration("yukon", "Yukon", MARKETS, SHARED),
        integration(
            "bio",
            "Bio & marimo",
            "Science & Bio",
            "macOS-first; embedded notebook evaluated separately",
        ),
        integration("imd", "IMD", "Monitoring & Quotes", SHARED),
    ]
};

pub(crate) const LOCAL_ONLY_SUMMARY: &str = "Local models and connected apps. Cloud AI is off.";

/// The fields that invalidate in-flight work or a cached proposal across windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionPosture {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
}

impl SessionPosture {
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

    #[cfg(any(
        feature = "pack-work-markets",
        feature = "pack-p2p-serving",
        feature = "pack-science-notebooks"
    ))]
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

/// App-lifetime session store (profile, policy epoch, generation, connectivity, locale).
#[derive(Debug, Clone)]
pub struct AppSession {
    pub cursor_seq: u64,
    pub service_generation: u64,
    pub policy_epoch: u64,
    pub accounting_revision: u64,
    pub security_profile: SecurityProfile,
    pub apps_paused: bool,
    pub offline_session_enforced: bool,
    pub tor_available: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub private_unlocked: bool,
    pub private_unlocked_until_unix: Option<i64>,
    pub os_auth_in_progress: bool,
    pub display_locale: DisplayLocale,
    pub last_announcement: String,
    pub last_notice: Option<String>,
}

impl AppSession {
    pub fn door_status_label(
        &self,
        paused: bool,
        door: &cloak_desktop_service::domains::types::DoorGatewaySnapshot,
    ) -> &'static str {
        if self.locked || door.suspended {
            "Locked"
        } else if self.offline_session_enforced {
            "Offline"
        } else if paused {
            "Paused"
        } else if door.running {
            "Listening"
        } else {
            "Stopped"
        }
    }

    pub fn from_snapshot(snap: &ServiceSnapshot) -> Self {
        Self {
            cursor_seq: snap.cursor_seq,
            service_generation: snap.service_generation,
            policy_epoch: snap.policy_epoch,
            accounting_revision: snap.accounting_revision,
            security_profile: snap.security_profile,
            apps_paused: snap.apps_paused,
            offline_session_enforced: snap.offline_session_enforced,
            tor_available: snap.tor_available,
            locked: snap.locked,
            lock_reason: snap.lock_reason.clone(),
            private_unlocked: snap.private_unlocked,
            private_unlocked_until_unix: snap.private_unlocked_until_unix,
            os_auth_in_progress: snap.os_auth_in_progress,
            display_locale: DisplayLocale::EnUs,
            last_announcement: String::new(),
            last_notice: None,
        }
    }

    pub fn apply_snapshot(&mut self, snap: &ServiceSnapshot) {
        self.cursor_seq = snap.cursor_seq;
        self.service_generation = snap.service_generation;
        self.policy_epoch = snap.policy_epoch;
        self.accounting_revision = snap.accounting_revision;
        self.security_profile = snap.security_profile;
        self.apps_paused = snap.apps_paused;
        self.offline_session_enforced = snap.offline_session_enforced;
        self.tor_available = snap.tor_available;
        self.locked = snap.locked;
        self.lock_reason = snap.lock_reason.clone();
        self.private_unlocked = snap.private_unlocked;
        self.private_unlocked_until_unix = snap.private_unlocked_until_unix;
        self.os_auth_in_progress = snap.os_auth_in_progress;
    }

    pub fn private_locked(&self) -> bool {
        self.locked || !self.private_unlocked
    }
}

/// Domain store for redacted Agent Home inbox items indexed by stable `proposal_id`.
#[derive(Debug, Clone, Default)]
pub struct InboxStore {
    pub items: Vec<InboxProposalRef>,
}

impl InboxStore {
    pub fn apply_snapshot(&mut self, snap: &ServiceSnapshot) {
        self.items = snap.inbox.clone();
    }

    pub fn pending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.state == "awaiting_review")
            .count()
    }
}

/// Domain store for observed account positions & Private Funds rail state.
#[derive(Debug, Clone)]
pub struct FundsStore {
    pub positions: Vec<Position>,
    pub selected_rail: String,
}

impl FundsStore {
    pub fn from_snapshot(snap: &ServiceSnapshot) -> Self {
        Self {
            positions: snap.positions.clone(),
            selected_rail: "evm-fixture".into(),
        }
    }

    pub fn apply_snapshot(&mut self, snap: &ServiceSnapshot) {
        self.positions = snap.positions.clone();
    }
}

/// Domain store for concurrent streaming chat replay.
#[derive(Debug, Clone)]
pub struct ChatStore {
    pub replay: ChatReplayState,
}

impl ChatStore {
    pub fn new(replay: ChatReplayState) -> Self {
        Self { replay }
    }
}

/// Domain store for AI Profile preferences, Juniper Pottery agent check runs,
/// and optional Connected Apps Onefold sharing state.
#[derive(Debug, Clone)]
pub struct PreferencesStore {
    pub doc: PreferencesDocument,
    pub agent_preview: Option<PreferencesPreview>,
    pub last_juniper_run: Option<JuniperAgentRun>,
    pub juniper_run_thread_id: Option<String>,
    pub show_preferences_used_details: bool,
    pub show_advanced_onefold: bool,
    pub pending_share_preview: Option<SharePlanPreview>,
    pub last_share_result: Option<ShareApplyResult>,
    pub last_share_check: Option<ShareCheckReport>,
    pub last_remove_preview: Option<RemovePlanPreview>,
    pub status_notice: Option<String>,
}

impl PreferencesStore {
    pub fn new(doc: PreferencesDocument, agent_preview: Option<PreferencesPreview>) -> Self {
        Self {
            doc,
            agent_preview,
            last_juniper_run: None,
            juniper_run_thread_id: None,
            show_preferences_used_details: false,
            show_advanced_onefold: false,
            pending_share_preview: None,
            last_share_result: None,
            last_share_check: None,
            last_remove_preview: None,
            status_notice: None,
        }
    }
}

/// Sub-tab selector inside `CloakSphere::Local`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalSubTab {
    #[default]
    AiProfile,
    MemoryAndProjects,
    ModelsAndPacks,
}

/// Domain store for Change D read-only host projections, tray status, packs, and deep links.
#[derive(Debug, Clone)]
pub struct HostReadOnlyStore {
    pub host: ReadOnlyHostSnapshot,
    pub tray: TrayStatusProjection,
    pub local_sub_tab: LocalSubTab,
    pub last_deep_link: Option<String>,
    pub last_notification: Option<NotificationIntent>,
}

impl HostReadOnlyStore {
    pub fn new(host: ReadOnlyHostSnapshot, tray: TrayStatusProjection) -> Self {
        Self {
            host,
            tray,
            local_sub_tab: LocalSubTab::AiProfile,
            last_deep_link: None,
            last_notification: None,
        }
    }
}

/// Presentation session for one open wallet review, strictly keyed by
/// `(proposal_id, revision, service_generation)`. Any key change clears local acknowledgments!
#[derive(Debug, Clone)]
pub struct ReviewSession {
    pub proposal_id: String,
    pub revision: u64,
    pub service_generation: u64,
    pub projection: OwnerReviewProjection,
    pub checked_acks: BTreeSet<String>,
    pub show_technical_details: bool,
    pub amount_check_result: Result<U256, DecimalParseError>,
    pub stale_banner: Option<String>,
}

impl ReviewSession {
    pub fn new(projection: OwnerReviewProjection, live_service_generation: u64) -> Self {
        let initial_parse = match &projection.plan.semantics {
            ReviewSemantics::EvmTransfer { amount, .. } => amount.atomic_u256(),
            _ => Ok(U256::ZERO),
        };
        Self {
            proposal_id: projection.plan.proposal_id.clone(),
            revision: projection.plan.revision,
            service_generation: live_service_generation,
            projection,
            checked_acks: BTreeSet::new(),
            show_technical_details: false,
            amount_check_result: initial_parse,
            stale_banner: None,
        }
    }

    /// Replaces the review with a newer revision/generation, clearing ALL prior acknowledgments!
    pub fn replace_on_update(
        &mut self,
        new_projection: OwnerReviewProjection,
        live_service_generation: u64,
        reason: Option<String>,
    ) {
        let key_changed = self.proposal_id != new_projection.plan.proposal_id
            || self.revision != new_projection.plan.revision
            || self.service_generation != live_service_generation;
        if key_changed {
            *self = Self {
                show_technical_details: self.show_technical_details,
                ..Self::new(new_projection, live_service_generation)
            };
        } else {
            self.projection = new_projection;
        }
        self.stale_banner = reason;
    }

    pub fn amount_matches_plan(&self) -> bool {
        match &self.projection.plan.semantics {
            ReviewSemantics::EvmTransfer { amount, .. } => {
                amount.atomic_u256() == self.amount_check_result
            }
            _ => true,
        }
    }

    pub fn all_required_acks_checked(&self) -> bool {
        self.projection
            .plan
            .required_ack_ids()
            .is_subset(&self.checked_acks)
    }

    pub fn update_checked_amount_input(&mut self, text: &str, decimals: u8) {
        self.amount_check_result = parse_checked_decimal(text, decimals);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MissingPack {
    Installable,
    Unpublished,
}

#[derive(Default)]
pub(crate) struct ReadinessChecks {
    pub locked: bool,
    pub mode: BreakUiMode,
    pub offline_forbidden: bool,
    pub local_only_forbidden: bool,
    pub anon_cloud_forbidden: bool,
    pub missing_pack: Option<MissingPack>,
    pub invalid_local_endpoint: bool,
    pub key_access_denied: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Readiness {
    Ready,
    Blocked(&'static str, Option<&'static str>),
}

/// First applicable reason wins. Callers classify the requested operation, so local
/// loopback checks remain separate from cloud traffic and zkAPI still needs its own checks.
pub(crate) fn readiness(c: ReadinessChecks) -> Readiness {
    use Readiness::{Blocked, Ready};
    if c.locked {
        Blocked("Cloak is locked", Some("Unlock"))
    } else if c.mode != BreakUiMode::Normal {
        Blocked("Preview only", Some("Exit preview"))
    } else if c.offline_forbidden {
        Blocked(
            "External connections are off",
            Some("Choose installed model"),
        )
    } else if c.local_only_forbidden {
        Blocked("Cloud is off", Some("Choose local model"))
    } else if c.anon_cloud_forbidden {
        Blocked(
            "Only local models and zkAPI are allowed",
            Some("Choose model"),
        )
    } else if let Some(pack) = c.missing_pack {
        match pack {
            MissingPack::Unpublished => Blocked("Unavailable for this build", None),
            MissingPack::Installable => {
                Blocked("Required pack missing", Some("Install if permitted"))
            }
        }
    } else if c.invalid_local_endpoint {
        Blocked("Use a server on this device", Some("Edit address"))
    } else if c.key_access_denied {
        Blocked("Saved keys unavailable", Some("Retry access"))
    } else {
        Ready
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GuardToken {
    pub service_gen: u64,
    pub policy_epoch: u64,
    pub domain_gen: u64,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub route: Option<&'static str>,
    pub via_tor: bool,
    pub tor_available: bool,
}

impl GuardToken {
    pub fn from_session(
        session: &AppSession,
        domain_gen: u64,
        route: Option<&'static str>,
        via_tor: bool,
    ) -> Option<Self> {
        if session.locked {
            return None;
        }
        Some(Self {
            service_gen: session.service_generation,
            policy_epoch: session.policy_epoch,
            domain_gen,
            profile: session.security_profile,
            offline: session.offline_session_enforced,
            route,
            via_tor,
            tor_available: session.tor_available,
        })
    }

    pub(crate) fn matches_snapshot(&self, s: &ServiceSnapshot) -> bool {
        !s.locked
            && self.service_gen == s.service_generation
            && self.policy_epoch == s.policy_epoch
            && self.profile == s.security_profile
            && self.offline == s.offline_session_enforced
            && self.tor_available == s.tor_available
    }
}

pub type CancelTask = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct AbortSlotInner(std::sync::Mutex<Option<CancelTask>>);

impl Drop for AbortSlotInner {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            cancel();
        }
    }
}

/// Cloneable, `Send + Sync` RAII abort slot cancelling any armed callback on replace or final drop.
#[derive(Clone, Default)]
pub struct AbortSlot(std::sync::Arc<AbortSlotInner>);

impl std::fmt::Debug for AbortSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let active = self.0.0.lock().map(|g| g.is_some()).unwrap_or(false);
        f.debug_struct("AbortSlot")
            .field("active", &active)
            .finish()
    }
}

impl AbortSlot {
    pub(crate) fn is_armed(&self) -> bool {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub fn new(cancel: impl FnOnce() + Send + 'static) -> Self {
        Self(std::sync::Arc::new(AbortSlotInner(std::sync::Mutex::new(
            Some(Box::new(cancel)),
        ))))
    }

    pub fn arm(&self, cancel: impl FnOnce() + Send + 'static) {
        let prev = self
            .0
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(Box::new(cancel));
        if let Some(old) = prev {
            old();
        }
    }

    pub fn abort_now(&self) {
        let prev = self.0.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(old) = prev {
            old();
        }
    }

    pub fn cancel(&self) {
        self.abort_now();
    }

    pub fn disarm(&self) {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// Callers advance their domain generation on replacement and invalidation.
/// Only the current operation may disarm its slot or publish a result (including errors).
pub fn spawn_guarded<V: 'static, T: Send + 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    (slot, cancel): (&AbortSlot, Option<CancelTask>),
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    work: impl Future<Output = T> + Send + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> bool {
    let live = service.clone();
    let current = move |view: &V, cx: &App| {
        let token = current(view, cx)?;
        token
            .matches_snapshot(&live.snapshot().ok()?)
            .then_some(token)
    };
    let Some(initial) = current(view, cx) else {
        return false;
    };
    slot.abort_now();
    let join = service.runtime_bridge().spawn(work);
    let abort = join.abort_handle();
    slot.arm(move || {
        if let Some(cancel) = cancel {
            cancel();
        }
        abort.abort();
    });
    let slot = std::sync::Arc::downgrade(&slot.0);
    cx.spawn(async move |weak, cx| {
        let Ok(out) = join.await else { return };
        let _ = weak.update(cx, |view, cx| {
            if current(view, cx) == Some(initial)
                && let Some(slot) = slot.upgrade()
            {
                AbortSlot(slot).disarm();
                apply(view, out, cx);
            }
        });
    })
    .detach();
    true
}
