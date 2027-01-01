//! Core GPUI state machine for `RegentsWorkbenchView`: posture/visibility lifecycle,
//! input mounting, lookup dispatch, and Defend local record picker.

use std::collections::BTreeMap;
use std::sync::Arc;

use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::predict::desk::Mode;
use cloak_core::regents_account::PendingDeviceLink;
use cloak_core::regents_work;
use cloak_core::scrub_engine::ScrubEngine;
use cloak_desktop_service::discover_managed_tor_endpoint_in as discover_regents_tor_proxy;
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_pack_regents_network::account::{
    RegentsLookupParams, load_readonly_account, run_regents_lookup,
};
use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
use cloak_ui_kit::{BreakUiHarness, BreakUiMode, Format, InputCap, QrMatrix};
use gpui_kit::component::{
    VirtualListScrollHandle,
    input::{InputEvent, InputState},
};
use gpui_kit::*;

use crate::shared_shell::ShellHandle;
use crate::spheres::shared_integration::{
    AsyncSlot, read_opt_input, set_opt_input, spawn_bg_ui, spawn_slot_tokio,
};
use crate::state::{AppSession, CloakSphere, HostReadOnlyStore, SessionPosture};

use super::companion::{load_siwa, load_siwa_in};
use super::handoff_bridge::CompanionUiState;
use super::schema::{
    MeshPeerItem, PkceDeviceLinkState, RegentsLocalDraft, RegentsResultItem, RegentsSlug,
    SiwaAgentIdentity, TechtreeOrderItem, build_regents_results, nonblank, preview_for_mode,
    preview_mesh_peers, preview_siwa_agents, preview_techtree_orders, read_defend_file,
    regents_online_allowed,
};

const fn regents_sub_route_for_slug(slug: RegentsSlug) -> RegentsSubRoute {
    match slug {
        RegentsSlug::Gallery => RegentsSubRoute::Gallery,
        RegentsSlug::Techtree => RegentsSubRoute::Techtree,
        RegentsSlug::Keyfleet => RegentsSubRoute::Keyfleet,
        RegentsSlug::Patchbay => RegentsSubRoute::Patchbay,
        RegentsSlug::Autolaunch => RegentsSubRoute::Autolaunch,
        RegentsSlug::Chainagent => RegentsSubRoute::Chainagent,
        RegentsSlug::Siwa => RegentsSubRoute::Siwa,
        RegentsSlug::Protocol => RegentsSubRoute::Protocol,
        RegentsSlug::Defend => RegentsSubRoute::Defend,
        RegentsSlug::Mobile => RegentsSubRoute::Companion,
    }
}

pub(super) const TOR_BLOCK_MSG: &str = concat!(
    "Regents Account & Techtree order sync uses direct HTTPS and does not support Tor yet. ",
    "Turn off 'Route Regents lookups & SIWA over Tor' to continue (zero clearnet bypass)."
);

pub(super) fn request_allowed(s: &ServiceSnapshot, online: bool) -> bool {
    !s.locked && (!online || regents_online_allowed(s.security_profile, s.offline_session_enforced))
}

#[derive(Default)]
pub(crate) struct RegentsInputs {
    pub search: Option<Entity<InputState>>,
    pub draft_title: Option<Entity<InputState>>,
    pub draft_body: Option<Entity<InputState>>,
    pub siwa_name: Option<Entity<InputState>>,
    pub siwa_code: Option<Entity<InputState>>,
}

#[derive(Default)]
pub(crate) struct RegentsFlags {
    pub active_slug: RegentsSlug,
    pub prediction: Option<Mode>,
    pub is_visible: bool,
    pub filter_query: String,
    pub selected_result_id: Option<String>,
    pub drafts: BTreeMap<RegentsSlug, RegentsLocalDraft>,
    pub draft_editor_slug: Option<RegentsSlug>,
    pub draft_editor_seed: Option<(String, String)>,
    pub ask_include_source: bool,
    pub pending_external_url: Option<String>,
    pub regents_via_tor: bool,
    pub account_slot: AsyncSlot,
    pub orders_slot: AsyncSlot,
    pub orders_read_only: bool,
    pub siwa_slot: AsyncSlot,
    pub siwa_read_only: bool,
    pub lookup_slot: AsyncSlot,
    pub mesh_slot: AsyncSlot,
    pub pending_device_link: Option<PendingDeviceLink>,
    pub active_lookup_request_id: Option<String>,
    pub account_poll_task: Option<Task<()>>,
    pub account_loaded: bool,
    pub account_loading: bool,
    pub orders_auto_synced: bool,
    pub defend_picker_gen: u64,
    pub pending_clear_secrets: bool,
    pub pending_clear_search: bool,
    pub mounted_window_id: Option<WindowId>,
    pub inputs: RegentsInputs,
    pub agents_modal_open: bool,
    pub busy_label: Option<String>,
    pub status_notice: Option<String>,
    pub error_notice: Option<String>,
}

pub struct RegentsWorkbenchView {
    pub(crate) shell: ShellHandle,
    pub(crate) workspace_entity_id: EntityId,
    pub(crate) window_id: String,
    pub(crate) service: DesktopService,
    pub(crate) session: Entity<AppSession>,
    pub(crate) techtree_lane: &'static str,
    pub(crate) results_by_slug: BTreeMap<RegentsSlug, Vec<RegentsResultItem>>,
    pub(crate) account_state: PkceDeviceLinkState,
    pub(crate) pkce_qr_matrix: Option<Arc<QrMatrix>>,
    pub(crate) techtree_orders: Vec<TechtreeOrderItem>,
    pub(crate) siwa_agents: Vec<SiwaAgentIdentity>,
    pub(crate) selected_siwa_id: Option<String>,
    pub(crate) companion: CompanionUiState,
    pub(crate) mesh_peers: Option<Result<Vec<MeshPeerItem>, ()>>,
    pub(crate) st: RegentsFlags,
    last_posture: SessionPosture,
    pub(crate) scroll_handle: VirtualListScrollHandle,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl Drop for RegentsWorkbenchView {
    fn drop(&mut self) {
        self.abort_all_remote_ops();
        self.st.pending_device_link = None;
        self.companion.bridge.shutdown_sync();
    }
}

impl RegentsWorkbenchView {
    pub fn new(
        (shell, ws_id, window_id): (ShellHandle, EntityId, String),
        service: DesktopService,
        session: Entity<AppSession>,
        _host: Entity<HostReadOnlyStore>,
        init: &AppSession,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = BreakUiHarness::mode_for(&window_id, cx);
        let results_by_slug = RegentsSlug::ALL
            .iter()
            .map(|&s| (s, build_regents_results(s, mode)))
            .collect();
        let siwa_agents = if matches!(mode, BreakUiMode::Normal | BreakUiMode::Empty) {
            Vec::new()
        } else {
            preview_siwa_agents()
        };
        let selected_siwa_id = siwa_agents.first().map(|a| a.agent_id.clone());
        let companion = CompanionUiState::new(&service);
        let subs = vec![cx.observe(&session, |t, s, cx| {
            t.on_session_changed(&s.read(cx).clone(), cx)
        })];
        Self {
            shell,
            workspace_entity_id: ws_id,
            window_id,
            service,
            session,
            techtree_lane: "All lanes",
            results_by_slug,
            account_state: PkceDeviceLinkState::Disconnected,
            pkce_qr_matrix: None,
            techtree_orders: preview_for_mode(mode, preview_techtree_orders),
            siwa_agents,
            selected_siwa_id,
            companion,
            mesh_peers: (mode != BreakUiMode::Normal).then(|| Ok(preview_mesh_peers(mode))),
            st: RegentsFlags {
                is_visible: true,
                ask_include_source: true,
                defend_picker_gen: 1,
                ..Default::default()
            },
            last_posture: SessionPosture::from_session(init),
            scroll_handle: VirtualListScrollHandle::new(),
            _subscriptions: subs,
        }
    }

    pub(super) fn fail(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.st.error_notice = Some(msg.into());
        cx.notify();
    }

    pub(super) fn ok_note(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.st.status_notice = Some(msg.into());
        self.st.error_notice = None;
        cx.notify();
    }

    pub(super) fn live_snapshot(&mut self, cx: &mut Context<Self>) -> Option<ServiceSnapshot> {
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            self.fail("Exit preview mode first.", cx);
            return None;
        }
        self.service.snapshot().ok()
    }

    pub(super) fn require_online_unlocked(
        &mut self,
        locked: &str,
        offline: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(s) = self.live_snapshot(cx) else {
            return false;
        };
        let ok = request_allowed(&s, true);
        if !ok {
            self.fail(if s.locked { locked } else { offline }, cx);
        }
        ok
    }

    pub(super) fn require_account_ready(
        &mut self,
        locked: &str,
        offline: &str,
        need: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.require_online_unlocked(locked, offline, cx) {
            return false;
        }
        if self.st.regents_via_tor {
            self.fail(TOR_BLOCK_MSG, cx);
            return false;
        }
        if let Some(m) = need
            && !matches!(self.account_state, PkceDeviceLinkState::Connected { .. })
        {
            self.fail(m, cx);
            return false;
        }
        true
    }

    pub(super) fn session_allows_request(&self, online: bool) -> bool {
        self.service
            .snapshot()
            .is_ok_and(|s| request_allowed(&s, online))
    }

    pub(super) fn shows_orders_card(slug: RegentsSlug) -> bool {
        matches!(slug, RegentsSlug::Gallery | RegentsSlug::Techtree)
    }

    pub fn apply_sub_route(&mut self, sub: Option<&str>, item_id: Option<&str>) {
        let previous = self.st.active_slug;
        self.st.prediction = match (sub, item_id) {
            (Some("chainagent"), Some("watches")) | (Some("predict"), Some("chainagent")) => {
                Some(Mode::Chainagent)
            }
            (Some("predict"), Some("coinbase" | "only")) => Some(Mode::Coinbase),
            (Some("predict"), _) => Some(Mode::Predict),
            _ => None,
        };
        let target = sub.map(RegentsSlug::from_slug).unwrap_or(previous);
        let changed = previous != target;
        self.invalidate_in_flight();
        if changed && self.st.orders_read_only && !Self::shows_orders_card(target) {
            self.st.orders_slot.cancel();
            self.st.orders_read_only = false;
        }
        if changed
            && previous == RegentsSlug::Siwa
            && !self.st.agents_modal_open
            && self.st.siwa_read_only
        {
            self.st.siwa_slot.cancel();
            self.st.siwa_read_only = false;
        }
        self.st.active_slug = target;
        if self.st.prediction.is_some() {
            self.st.selected_result_id = None;
        } else if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.st.selected_result_id = Some(id.to_owned());
        } else if changed {
            self.st.selected_result_id = None;
        }
        if changed {
            self.st.filter_query.clear();
            self.st.pending_clear_search = true;
            self.reset_scroll();
        }
        self.close_draft_editor();
        self.st.pending_external_url = None;
    }

    pub(crate) fn reset_scroll(&self) {
        self.scroll_handle.set_offset(point(px(0.), px(0.)));
    }

    pub(crate) fn ensure_mounted(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.st.inputs.search.is_none() {
            let specs = [
                ("Search or filter…", 256, false),
                ("Session draft title...", 256, false),
                (
                    "Local draft notes (never sent automatically)...",
                    8_192,
                    false,
                ),
                ("New local agent name...", 128, false),
                ("One-time pairing code from Regents Web", 128, true),
            ];
            let [search, title, body, siwa_name, siwa_code] = specs.map(|(ph, lim, mask)| {
                cx.new(|cx| InputCap::capped_input(w, cx, ph, lim).masked(mask))
            });
            type InputCb = fn(&mut RegentsWorkbenchView, String, &App);
            let cbs: [(&Entity<InputState>, InputCb); 4] = [
                (&search, |v, q, cx| {
                    if v.st.active_slug == RegentsSlug::Patchbay
                        && v.st.filter_query.trim() != q.trim()
                        && v.break_ui_mode(cx) == BreakUiMode::Normal
                    {
                        v.invalidate_in_flight();
                        v.results_by_slug.remove(&RegentsSlug::Patchbay);
                        v.st.selected_result_id = None;
                        v.st.status_notice = None;
                        v.st.error_notice = None;
                    } else if v.st.active_slug == RegentsSlug::Keyfleet {
                        v.st.selected_result_id = None;
                    }
                    v.st.filter_query = q;
                    v.reset_scroll();
                }),
                (&title, |v, _, cx| v.sync_edited_draft(cx)),
                (&body, |v, _, cx| v.sync_edited_draft(cx)),
                (&siwa_code, |_, _, _| {}),
            ];
            self._subscriptions.extend(cbs.into_iter().map(|(f, upd)| {
                cx.subscribe_in(f, w, move |t, st, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let val = st.read(cx).value().to_string();
                        upd(t, val, cx);
                        cx.notify();
                    }
                })
            }));
            self.st.inputs = RegentsInputs {
                search: Some(search),
                draft_title: Some(title),
                draft_body: Some(body),
                siwa_name: Some(siwa_name),
                siwa_code: Some(siwa_code),
            };
        }
        if self.st.pending_clear_secrets {
            self.clear_secret_inputs(w, cx);
        }
        if self.st.pending_clear_search {
            self.st.pending_clear_search = false;
            set_opt_input(&self.st.inputs.search, "", w, cx);
        }
        if self.st.mounted_window_id.is_none() {
            let (wid, ws_id) = (w.window_handle().window_id(), self.workspace_entity_id);
            self.st.mounted_window_id = Some(wid);
            self._subscriptions.push(cx.on_window_closed(move |cx, c| {
                if c == wid {
                    super::remove_regents_view(ws_id, cx);
                }
            }));
        }
        self.trigger_account_state_hydration(false, cx);
        if self.st.active_slug == RegentsSlug::Mobile && self.mesh_peers.is_none() {
            self.refresh_mesh_peers(cx);
        }
    }

    pub(crate) fn clear_secret_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.st.pending_clear_secrets = false;
        set_opt_input(&self.st.inputs.siwa_code, "", w, cx);
    }

    pub(crate) fn close_agents_modal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        set_opt_input(&self.st.inputs.siwa_code, "", w, cx);
        self.st.agents_modal_open = false;
        if self.st.siwa_read_only && self.st.active_slug != RegentsSlug::Siwa {
            self.st.siwa_slot.cancel();
            self.st.siwa_read_only = false;
        }
    }

    pub(super) fn close_draft_editor(&mut self) {
        self.st.draft_editor_slug = None;
        self.st.draft_editor_seed = None;
    }

    fn sync_edited_draft(&mut self, cx: &App) {
        let Some(slug) = self
            .st
            .draft_editor_slug
            .filter(|&s| s == self.st.active_slug)
        else {
            return;
        };
        let title = read_opt_input(&self.st.inputs.draft_title, cx);
        let body = read_opt_input(&self.st.inputs.draft_body, cx);
        if self
            .st
            .draft_editor_seed
            .as_ref()
            .is_some_and(|(t, b)| t == &title && b == &body)
        {
            return;
        }
        self.st.draft_editor_seed = None;
        if title.trim().is_empty() && body.trim().is_empty() {
            self.st.drafts.remove(&slug);
        } else {
            self.st
                .drafts
                .insert(slug, RegentsLocalDraft { slug, title, body });
        }
    }

    pub(crate) fn open_draft_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let slug = self.st.active_slug;
        let (title, body) = if let Some(d) = self.st.drafts.get(&slug) {
            (d.title.clone(), d.body.clone())
        } else if slug == RegentsSlug::Patchbay {
            (self.st.filter_query.trim().to_owned(), String::new())
        } else if let Some(sel) = self.selected_result() {
            (sel.title, sel.detail)
        } else {
            (String::new(), String::new())
        };
        self.st.draft_editor_slug = None;
        self.st.draft_editor_seed = Some((title.clone(), body.clone()));
        set_opt_input(&self.st.inputs.draft_title, title, w, cx);
        set_opt_input(&self.st.inputs.draft_body, body, w, cx);
        self.st.draft_editor_slug = Some(slug);
        cx.notify();
    }

    pub(crate) fn save_active_draft(&mut self, cx: &mut Context<Self>) {
        let slug = self.st.active_slug;
        if self.st.draft_editor_slug != Some(slug) {
            return;
        }
        self.st.draft_editor_seed = None;
        self.sync_edited_draft(cx);
        self.close_draft_editor();
        if self.st.drafts.contains_key(&slug) {
            self.ok_note("Draft saved for this session only.", cx);
        } else {
            self.ok_note("Empty draft discarded.", cx);
        }
    }

    pub(crate) fn copy_active_draft(&mut self, cx: &mut Context<Self>) {
        let pair = if self.st.draft_editor_slug == Some(self.st.active_slug) {
            Some((
                read_opt_input(&self.st.inputs.draft_title, cx),
                read_opt_input(&self.st.inputs.draft_body, cx),
            ))
        } else {
            self.st
                .drafts
                .get(&self.st.active_slug)
                .map(|d| (d.title.clone(), d.body.clone()))
        };
        if let Some((title, body)) = pair {
            let text = format!("{}\n\n{}", title.trim(), body.trim())
                .trim()
                .to_owned();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.ok_note("Copied reviewed draft to clipboard.", cx);
            }
        }
    }

    pub(crate) fn invalidate_in_flight(&mut self) {
        self.companion.dismiss_guardian();
        self.st.defend_picker_gen = self.st.defend_picker_gen.saturating_add(1);
        if let Some(id) = self.st.active_lookup_request_id.take() {
            regents_work::cancel_request(&id);
        }
        self.st.lookup_slot.cancel();
        self.st.busy_label = None;
    }

    fn abort_all_remote_ops(&mut self) {
        self.invalidate_in_flight();
        self.abort_account_and_orders();
        self.st.siwa_slot.cancel();
        self.st.siwa_read_only = false;
        self.st.mesh_slot.cancel();
    }

    fn abort_account_and_orders(&mut self) {
        self.st.account_slot.cancel();
        self.st.orders_slot.cancel();
        self.st.orders_read_only = false;
        self.st.account_poll_task = None;
        self.st.account_loading = false;
    }

    pub(super) fn sync_siwa_selection(&mut self) {
        let keep = self
            .selected_siwa_id
            .as_deref()
            .is_some_and(|id| self.siwa_agents.iter().any(|a| a.agent_id == id));
        if !keep {
            self.selected_siwa_id = self.siwa_agents.first().map(|a| a.agent_id.clone());
        }
    }

    pub(crate) fn cancel_account_and_order_ops_for_tor(&mut self) {
        self.abort_account_and_orders();
        self.clear_pending_link();
    }

    pub(super) fn clear_link_challenge(&mut self) {
        self.st.pending_device_link = None;
        self.pkce_qr_matrix = None;
    }

    fn clear_pending_link(&mut self) {
        self.clear_link_challenge();
        if matches!(self.account_state, PkceDeviceLinkState::Pending { .. }) {
            self.account_state = PkceDeviceLinkState::Disconnected;
        }
    }

    fn trigger_account_state_hydration(&mut self, force: bool, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || (!force && (self.st.account_loaded || self.st.account_loading)) {
            return;
        }
        let op_gen = self.st.account_slot.gen_id.saturating_add(1);
        self.st.account_slot.gen_id = op_gen;
        self.st.account_loading = true;
        let (dir, prof) = (self.service.data_dir(), sess.security_profile);
        spawn_bg_ui(
            cx,
            move || (load_readonly_account(&dir, prof), load_siwa_in(&dir)),
            move |t, (acct, agents), cx| {
                if t.st.account_slot.gen_id != op_gen {
                    return;
                }
                t.st.account_loading = false;
                let s = t.session.read(cx);
                if s.locked {
                    return;
                }
                t.st.account_loaded = true;
                t.account_state = acct;
                let live = t.break_ui_mode(cx) == BreakUiMode::Normal;
                if live {
                    t.siwa_agents = agents;
                    t.sync_siwa_selection();
                }
                let sync = matches!(t.account_state, PkceDeviceLinkState::Connected { .. })
                    && !t.st.orders_auto_synced
                    && t.st.is_visible
                    && Self::shows_orders_card(t.st.active_slug)
                    && !t.st.regents_via_tor
                    && live
                    && regents_online_allowed(s.security_profile, s.offline_session_enforced);
                if sync {
                    t.st.orders_auto_synced = true;
                    t.refresh_techtree_orders(cx);
                } else {
                    cx.notify();
                }
            },
        );
    }

    pub(crate) fn on_visibility_changed(
        &mut self,
        vis: bool,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) {
        if self.st.is_visible == vis {
            return;
        }
        self.st.is_visible = vis;
        if !vis {
            if sess.locked
                || !regents_online_allowed(sess.security_profile, sess.offline_session_enforced)
            {
                self.abort_all_remote_ops();
            } else {
                self.invalidate_in_flight();
                self.st.account_slot.cancel();
                self.st.account_poll_task = None;
                self.st.account_loading = false;
                if self.st.orders_read_only {
                    self.st.orders_slot.cancel();
                    self.st.orders_read_only = false;
                }
                if self.st.siwa_read_only {
                    self.st.siwa_slot.cancel();
                    self.st.siwa_read_only = false;
                }
            }
            self.st.pending_external_url = None;
            self.companion.pause();
        } else {
            self.on_session_changed(sess, cx);
            let now = chrono::Utc::now().timestamp();
            let inv = self
                .companion
                .data
                .invite
                .as_mut()
                .is_some_and(|i| i.refresh_expiry(now));
            if !sess.locked
                && regents_online_allowed(sess.security_profile, sess.offline_session_enforced)
            {
                if inv {
                    self.start_companion_invite_ticker(self.companion.gen_id, cx);
                }
                if self.companion.bridge.has_peer()
                    && (!self.companion.data.devices.is_empty()
                        || self.companion.data.paired_device.is_some())
                {
                    self.ensure_companion_callback_pump(cx);
                }
                if !self.st.regents_via_tor
                    && self
                        .st
                        .pending_device_link
                        .as_ref()
                        .is_some_and(|p| now < p.expires_at_unix)
                {
                    self.start_pkce_poll_loop(self.st.account_slot.gen_id, cx);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_session_posture(&mut self, sess: &AppSession, cx: &App) -> bool {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        #[cfg(feature = "pack-private-crypto")]
        if !sess.private_unlocked {
            self.companion.guardian_input = None;
        }
        let cur = SessionPosture::from_session(sess);
        let unlocked = self.last_posture.locked && !sess.locked;
        let active = self.st.pending_external_url.is_some()
            || self.companion.needs_teardown(sess.locked)
            || self.pkce_qr_matrix.is_some()
            || self.st.pending_device_link.is_some()
            || self.st.account_slot.busy
            || self.st.orders_slot.busy
            || self.st.siwa_slot.busy
            || matches!(self.account_state, PkceDeviceLinkState::Pending { .. });
        let close = (!online && active)
            || (sess.locked
                && (active || self.st.agents_modal_open || self.st.draft_editor_slug.is_some()));
        if cur == self.last_posture && !close {
            return false;
        }
        self.abort_all_remote_ops();
        if !online || sess.locked {
            self.st.pending_external_url = None;
            self.st.pending_clear_secrets = true;
            self.clear_pending_link();
            self.companion.teardown();
            if sess.locked {
                self.st.agents_modal_open = false;
                self.close_draft_editor();
                self.st.account_loaded = false;
                self.st.orders_auto_synced = false;
                self.account_state = PkceDeviceLinkState::Disconnected;
                if self.break_ui_mode(cx) == BreakUiMode::Normal {
                    self.techtree_orders.clear();
                    self.mesh_peers = None;
                    self.siwa_agents.clear();
                    self.selected_siwa_id = None;
                }
            }
        } else if unlocked {
            self.st.account_loaded = false;
            self.st.orders_auto_synced = false;
        }
        self.last_posture = cur;
        true
    }

    pub(crate) fn on_session_changed(&mut self, sess: &AppSession, cx: &mut Context<Self>) {
        let was_locked = self.last_posture.locked;
        let changed = self.sync_session_posture(sess, cx);
        if was_locked && !sess.locked {
            self.trigger_account_state_hydration(true, cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn current_nav_destination(&self) -> CloakDestination {
        let route = RegentsSubRoute::Predict;
        match self.st.prediction {
            Some(Mode::Predict) => CloakDestination::regents(route),
            Some(Mode::Chainagent) => {
                CloakDestination::regents_item(RegentsSubRoute::Chainagent, "watches")
            }
            Some(Mode::Coinbase) => CloakDestination::regents_item(route, "coinbase"),
            None => CloakDestination::regents(regents_sub_route_for_slug(self.st.active_slug)),
        }
    }

    pub(crate) fn select_slug(
        &mut self,
        slug: RegentsSlug,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev = self.current_nav_destination();
        self.apply_sub_route(Some(slug.slug()), None);
        let next = self.current_nav_destination();
        if prev != next {
            self.shell.record_sub_navigation(prev, next, cx);
        }
        self.st.selected_result_id = None;
        self.st.status_notice = None;
        self.st.error_notice = None;
        self.st.pending_clear_search = false;
        set_opt_input(&self.st.inputs.search, "", w, cx);
        cx.notify();
    }

    pub(crate) fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        BreakUiHarness::mode_for(&self.window_id, cx)
    }

    pub(crate) fn on_break_ui_mode_changed(&mut self, mode: BreakUiMode, cx: &mut Context<Self>) {
        self.abort_all_remote_ops();
        for &s in RegentsSlug::ALL {
            self.results_by_slug
                .insert(s, build_regents_results(s, mode));
        }
        self.techtree_orders = preview_for_mode(mode, preview_techtree_orders);
        self.siwa_agents = match mode {
            BreakUiMode::Normal if !self.session.read(cx).locked => load_siwa(&self.service),
            BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
            _ => preview_siwa_agents(),
        };
        self.selected_siwa_id = self.siwa_agents.first().map(|a| a.agent_id.clone());
        self.mesh_peers = (mode != BreakUiMode::Normal).then(|| Ok(preview_mesh_peers(mode)));
        self.st.selected_result_id = None;
        self.reset_scroll();
        self.ok_note(
            format!(
                "Regents BreakUI mode: {} (data boundary swap).",
                mode.label()
            ),
            cx,
        );
    }

    pub(crate) fn filtered_results(&self, mode: BreakUiMode) -> Vec<RegentsResultItem> {
        let by_lane =
            self.st.active_slug == RegentsSlug::Techtree && self.techtree_lane != "All lanes";
        // Patchbay already ranked these matches. Its query need not appear in a title.
        let q = if self.st.active_slug == RegentsSlug::Patchbay && mode == BreakUiMode::Normal {
            String::new()
        } else {
            self.st.filter_query.to_ascii_lowercase()
        };
        let toks: Vec<_> = q.split_whitespace().collect();
        self.results_by_slug
            .get(&self.st.active_slug)
            .into_iter()
            .flatten()
            .filter(|i| {
                !by_lane
                    || i.lane.eq_ignore_ascii_case(self.techtree_lane)
                    || (mode == BreakUiMode::Normal && i.lane.is_empty())
            })
            .filter(|i| {
                toks.is_empty() || {
                    let fs = [&i.title, &i.detail, &i.kind].map(|s| s.to_ascii_lowercase());
                    toks.iter().all(|&t| fs.iter().any(|s| s.contains(t)))
                }
            })
            .cloned()
            .collect()
    }

    pub(crate) fn total_slug_results(&self) -> usize {
        self.results_by_slug
            .get(&self.st.active_slug)
            .map_or(0, Vec::len)
    }

    pub(crate) fn selected_result(&self) -> Option<RegentsResultItem> {
        let id = self.st.selected_result_id.as_deref()?;
        self.results_by_slug
            .get(&self.st.active_slug)?
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }

    pub(super) fn selected_fleet(&self) -> Option<String> {
        self.selected_result()
            .filter(|r| r.drill_op.as_deref() == Some("pulse"))
            .and_then(|r| r.drill_input)
    }

    pub(crate) fn run_lookup(&mut self, op_label: &'static str, cx: &mut Context<Self>) {
        if !self.st.is_visible {
            return;
        }
        let Ok(snap) = self.service.snapshot() else {
            return self.fail("DesktopService snapshot failed.", cx);
        };
        if snap.locked {
            return self.fail("Unlock Cloak before running Regents lookups.", cx);
        }
        let (slug, sp) = (self.st.active_slug, self.st.active_slug.spec());
        if !sp.local_only_capable
            && !regents_online_allowed(snap.security_profile, snap.offline_session_enforced)
        {
            return self.fail(
                "Public Regents lookups are paused under Local only, Anonymous cloud, or Offline \
                 Session. Local identities, Defend records, and drafts stay available.",
                cx,
            );
        }
        self.invalidate_in_flight();
        if slug == RegentsSlug::Mobile {
            return self.refresh_companion_status(false, cx);
        }
        if slug == RegentsSlug::Gallery {
            return self.ok_note(
                "Select any Regents app tile to run a live read-only lookup.",
                cx,
            );
        }
        let wire = if op_label == "Inspect details" {
            let Some(sel) = self.selected_result() else {
                return self.fail("Select a result first before inspecting details.", cx);
            };
            let (Some(op), Some(inp)) = (sel.drill_op, sel.drill_input) else {
                return self.fail("This result has no deeper detail endpoint to fetch.", cx);
            };
            if op == "pair" {
                self.selected_siwa_id = Some(inp);
                self.st.agents_modal_open = true;
                return cx.notify();
            }
            if op == "status" {
                self.selected_siwa_id = Some(inp);
                return self.check_selected_siwa_status(cx);
            }
            (op, inp)
        } else {
            let op = sp
                .alt_op
                .filter(|(_, l)| *l == op_label)
                .map_or(sp.primary_op, |(a, _)| a);
            let inp = match (slug, op) {
                (RegentsSlug::Techtree, "experiments") => match self.techtree_lane {
                    "Skills" => "skills",
                    "Models" => "models",
                    "Environments" => "environments",
                    "Evals" => "evals",
                    _ => "",
                }
                .into(),
                (RegentsSlug::Keyfleet, "pulse") => {
                    let Some(id) = self.selected_fleet() else {
                        return self.fail("Select a fleet to read its activity.", cx);
                    };
                    id
                }
                (RegentsSlug::Patchbay, _) => {
                    let q = self.st.filter_query.trim();
                    if !(1..=120).contains(&q.chars().count()) {
                        return self.fail("Enter 1 to 120 characters.", cx);
                    }
                    q.to_owned()
                }
                (RegentsSlug::Defend, _) => {
                    let Some(body) = nonblank(self.st.drafts.get(&slug).map(|d| d.body.as_str()))
                        .filter(|b| b.starts_with('{'))
                    else {
                        return self.pick_and_validate_defend_record(op_label, cx);
                    };
                    body.to_owned()
                }
                _ => String::new(),
            };
            (op.into(), inp)
        };
        self.dispatch_regents_lookup(slug, op_label, wire, &snap, cx);
    }

    fn pick_and_validate_defend_record(&mut self, op_label: &'static str, cx: &mut Context<Self>) {
        self.st.defend_picker_gen = self.st.defend_picker_gen.saturating_add(1);
        let pgen = self.st.defend_picker_gen;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select a regents.repair-record.v1 JSON file (up to 256 KB)".into()),
        });
        self.st.busy_label = Some("Choosing repair record…".into());
        self.st.error_notice = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let path = rx
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut v| v.pop());
            let Some(path) = path else {
                let _ = weak.update(cx, |t, cx| {
                    if t.st.defend_picker_gen == pgen {
                        t.st.busy_label = None;
                        cx.notify();
                    }
                });
                return;
            };
            let res = cx
                .background_executor()
                .spawn(async move { read_defend_file(&path) })
                .await;
            let _ = weak.update(cx, |t, cx| {
                if t.st.defend_picker_gen != pgen
                    || t.st.active_slug != RegentsSlug::Defend
                    || t.session.read(cx).locked
                {
                    return;
                }
                t.st.busy_label = None;
                match res {
                    Ok(txt) => match t.service.snapshot() {
                        Ok(snap) => t.dispatch_regents_lookup(
                            RegentsSlug::Defend,
                            op_label,
                            ("defend".into(), txt),
                            &snap,
                            cx,
                        ),
                        Err(_) => t.fail("DesktopService snapshot failed.", cx),
                    },
                    Err(e) => t.fail(format!("Defend record read failed: {e}"), cx),
                }
            });
        })
        .detach();
    }

    fn dispatch_regents_lookup(
        &mut self,
        slug: RegentsSlug,
        op_label: &'static str,
        (op_w, inp_w): (String, String),
        snap: &ServiceSnapshot,
        cx: &mut Context<Self>,
    ) {
        let (prof, off, title) = (
            snap.security_profile,
            snap.offline_session_enforced,
            slug.spec().display_title,
        );
        let local = matches!(op_w.as_str(), "identities" | "defend");
        let (dir, svc) = (self.service.data_dir(), self.service.clone());
        let via_tor = !local && self.st.regents_via_tor;
        let proxy = discover_regents_tor_proxy(&dir, snap.tor_available);
        if via_tor && proxy.is_none() {
            return self.fail(
                "Regents Tor routing is enabled, but no live managed Tor proxy is available \
                 (clearnet fallback blocked).",
                cx,
            );
        }
        let req_id = format!("reg-{}", uuid::Uuid::new_v4());
        let (req_id_bg, lane) = (req_id.clone(), self.techtree_lane);
        self.st.active_lookup_request_id = Some(req_id);
        self.st.busy_label = Some(format!("Loading {op_label}…"));
        self.st.error_notice = None;
        spawn_slot_tokio(
            self,
            cx,
            &svc,
            |v| &mut v.st.lookup_slot,
            async move {
                run_regents_lookup(
                    RegentsLookupParams {
                        profile: prof,
                        offline: off,
                        via_tor,
                        proxy: proxy.as_deref(),
                        slug,
                        op_wire: &op_w,
                        input: &inp_w,
                        req_id: &req_id_bg,
                        lane,
                    },
                    &dir,
                )
                .await
            },
            move |t, _, res, cx| {
                if t.st.active_slug != slug {
                    return;
                }
                t.st.active_lookup_request_id = None;
                t.st.busy_label = None;
                if !t.session_allows_request(!local) {
                    return cx.notify();
                }
                let (items, ts) = match res {
                    Ok(r) => r,
                    Err(e) => {
                        return t.fail(
                            format!("{title} lookup stopped: {}", redact_diagnostic_text(&e)),
                            cx,
                        );
                    }
                };
                if slug == RegentsSlug::Siwa && t.break_ui_mode(cx) == BreakUiMode::Normal {
                    t.siwa_agents = load_siwa(&t.service);
                    t.sync_siwa_selection();
                }
                if op_label == "Inspect details"
                    && let Some(f) = items.first()
                {
                    t.st.selected_result_id = Some(f.id.clone());
                }
                let n = Format::plural(items.len(), "record", "records");
                t.results_by_slug.insert(slug, items);
                t.reset_scroll();
                t.ok_note(format!("{title}: loaded {n} ({op_label} · {ts})."), cx);
            },
        );
    }

    pub(super) fn refresh_mesh_peers(&mut self, cx: &mut Context<Self>) {
        if self.st.mesh_slot.busy
            || self.session.read(cx).locked
            || self.break_ui_mode(cx) != BreakUiMode::Normal
        {
            return;
        }
        let generation = self.st.mesh_slot.begin();
        let service = self.service.clone();
        spawn_bg_ui(
            cx,
            move || service.mesh_peer_summaries(),
            move |t, result, cx| {
                if t.st.mesh_slot.gen_id != generation {
                    return;
                }
                t.st.mesh_slot.busy = false;
                t.mesh_peers = Some(result.map_err(|_| ()).map(|hosts| {
                    hosts
                        .into_iter()
                        .map(|p| MeshPeerItem {
                            id: p.id,
                            name: p.name,
                            base_url: p.base_url,
                            spki_sha256_pin: p.spki_sha256_pin,
                            ed25519_pubkey_hex: p.ed25519_pubkey_hex,
                            enabled: p.enabled,
                        })
                        .collect()
                }));
                cx.notify();
            },
        );
    }

    pub(crate) fn open_sphere(&mut self, sp: CloakSphere, w: &mut Window, cx: &mut Context<Self>) {
        self.shell.select_sphere(sp, w, cx);
    }

    pub(crate) fn ask_local_chat_available(
        &self,
        sess: &AppSession,
        mode: BreakUiMode,
        prompt: &str,
        cx: &App,
    ) -> bool {
        !sess.locked
            && mode == BreakUiMode::Normal
            && self.st.active_slug != RegentsSlug::Siwa
            && !prompt.trim().is_empty()
            && self.shell.is_break_ui_active(cx) == Some(false)
    }

    pub(crate) fn open_ask_in_local_chat(
        &mut self,
        prompt: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.st.active_slug == RegentsSlug::Siwa {
            return;
        }
        let Some(snap) = self.live_snapshot(cx) else {
            return;
        };
        if snap.locked || self.session.read(cx).locked {
            return self.fail("Unlock Cloak before opening Local Chat.", cx);
        }
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return self.fail("Nothing to ask in Local Chat.", cx);
        }
        let scrubbed = ScrubEngine::scrub_text(trimmed, false, &[]).scrubbed;
        let draft = Format::end_truncate(scrubbed.trim(), InputCap::LONG);
        if draft.is_empty() {
            return self.fail("Nothing to ask in Local Chat.", cx);
        }
        let slug = self.st.active_slug;
        let title = slug.spec().display_title;
        let thread_title = Format::end_truncate(&format!("Regents · {title}"), 64);
        let route =
            RegentsSubRoute::from_alias(slug.spec().slug_str).unwrap_or(RegentsSubRoute::Gallery);
        let return_dest = match self.st.selected_result_id.as_deref() {
            Some(id) if !id.is_empty() => CloakDestination::regents_item(route, id),
            _ => CloakDestination::regents(route),
        };
        let (shell, view) = (self.shell.clone(), cx.weak_entity());
        w.defer(cx, move |w, cx| {
            let result =
                shell.open_local_chat_draft_with_return(thread_title, draft, return_dest, w, cx);
            let _ = view.update(cx, |t, cx| match result {
                Ok(()) => t.ok_note(format!("Local draft ready for {title}."), cx),
                Err(msg) => t.fail(msg, cx),
            });
        });
    }
}
