//! Pearl's model catalog, playground, spend and coding apps share the Cloud connection.
use super::schema::{CloudProviderKey, CloudTab};
use crate::integration_shell::{UiNotices, spawn_cancellable_blocking};
use crate::spheres::shared_integration::{
    AsyncSlot, default_struct, open_existing_vault, redacted_error,
};
use crate::state::{AppSession, CloakSphere, GuardToken, SessionPosture, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use anyhow::{Result, anyhow, ensure};
use cloak_core::TorSocksResolver;
use cloak_core::agents::{DetectedCodingTool, LocalToolDetector};
use cloak_core::app_platform::read_bounded_json;
use cloak_core::pearl::*;
use cloak_pack_work_markets::catalog::{MarketRowData, row_from_pearl_receipt};
use cloak_pack_work_markets::pearl::{
    PEARL_DEFAULT_SCHEMA, PearlNetClient, PearlToolQueueItem, PearlUpdate, parse_usd_micros,
    usd_draft, validate_schema_draft,
};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute};
use cloak_ui_kit::{Format, InputCap, SectionTabs};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, atomic::Ordering};

mod view;

type Cx<'a> = Context<'a, WorkspaceWindow>;

struct PearlLocalReadout {
    persisted: PearlPersistedState,
    spend: PearlSpendSummary,
    has_api_key: bool,
    readiness_summary: String,
    readiness_next_step: String,
    detected_tools: Vec<DetectedCodingTool>,
    receipts: Vec<Rc<MarketRowData>>,
}

impl PearlLocalReadout {
    fn capped(&self) -> bool {
        let profile = &self.persisted.profile;
        let daily = profile.daily_spend_cap_micro_usd;
        let session = profile.session_spend_cap_micro_usd;
        (daily > 0 && self.spend.effective_today_micro_usd >= daily)
            || (session > 0 && self.spend.session_effective_micro_usd >= session)
    }
}

default_struct! {
    pub(crate) struct PearlUi {
        scope: Option<(GuardToken, CloudSubRoute)>,
        local: Option<PearlLocalReadout>,
        notices: UiNotices,
        catalog_slot: AsyncSlot,
        wire_slot: AsyncSlot,
        wiring_tool_id: Option<&'static str>,
        playground_slot: AsyncSlot,
        stream: Option<Task<()>>,
        receipt_filter: String,
        receipt_facet: &'static str = "All",
        selected_receipt: Option<String>,
        caps_editing: bool,
        cap_inputs: Option<[Entity<InputState>; 3]>,
        concurrency_draft: u8,
        caps_error: Option<String>,
        inputs: Option<[Entity<InputState>; 4]>,
        model_filter: String,
        rem_scale: f32 = 1.,
        output_mode_json: bool,
        auto_repair_json: bool = true,
        prompt_draft: String,
        schema_draft: String = PEARL_DEFAULT_SCHEMA.into(),
        egress_preview: Option<PearlEgressPreview>,
        playground_status: String,
        playground_output: String,
        playground_reasoning: String,
        playground_validation: Option<SchemaValidationResult>,
        playground_repair_note: Option<String>,
        tool_queue: Vec<PearlToolQueueItem>,
    }
}

fn available(ro: &PearlLocalReadout, s: &AppSession) -> bool {
    let p = &ro.persisted.profile;
    let ok = SessionPosture::from_session(s).is_online() && ro.has_api_key;
    ok && (!p.via_tor || s.tor_available) && p.resolved_base_url().is_ok()
}

fn api_key(dir: &Path) -> Result<String> {
    let store = open_existing_vault(dir).map_err(anyhow::Error::msg)?;
    store
        .and_then(|s| s.provider_api_key("pearl").map(str::to_owned))
        .ok_or_else(|| anyhow!("Save a Pearl API key in Cloud."))
}

impl PearlUi {
    fn stop(&mut self) {
        if self.playground_slot.busy {
            self.playground_status = "Stopped. Refresh local spend for the latest charges.".into();
        }
        self.playground_slot.cancel();
        self.stream = None;
    }

    fn cancel_in_flight(&mut self) {
        self.stop();
        self.catalog_slot.cancel();
        self.wire_slot.cancel();
        self.wiring_tool_id = None;
    }

    pub(crate) fn clear_sensitive(&mut self) {
        self.cancel_in_flight();
        *self = Self {
            catalog_slot: std::mem::take(&mut self.catalog_slot),
            wire_slot: std::mem::take(&mut self.wire_slot),
            playground_slot: std::mem::take(&mut self.playground_slot),
            ..Self::default()
        };
    }

    fn sync_cap_drafts_if_clean(&mut self, p: &PearlConnectionProfile) {
        self.egress_preview = None;
        if !self.caps_editing {
            self.cap_inputs = None;
            self.concurrency_draft = p.effective_concurrency();
            self.caps_error = None;
        }
    }

    fn apply(&mut self, update: PearlUpdate) {
        match update {
            PearlUpdate::Started => self.playground_status = "Receiving…".into(),
            PearlUpdate::Begin(rep) => {
                self.playground_output.clear();
                self.playground_reasoning.clear();
                self.playground_validation = None;
                self.playground_status = "Running…".into();
                if rep {
                    self.playground_repair_note = Some("One repair requested.".into());
                }
            }
            PearlUpdate::Delta(t, r) => {
                self.playground_output += &t;
                self.playground_reasoning += &r;
            }
            PearlUpdate::Validated(res) => self.playground_validation = Some(res),
            PearlUpdate::Tool(item) => self.tool_queue.push(item),
        }
    }
}

impl WorkspaceWindow {
    pub(super) fn pearl_sections(&self, active: CloudSubRoute, cx: &mut Cx) -> Div {
        use CloudSubRoute::*;
        let first = if SessionPosture::from_session(self.session.read(cx)).is_online() {
            (Pearl, "Connection")
        } else {
            (Overview, "All providers")
        };
        SectionTabs::view_choices(
            "pearl-section",
            &[
                first,
                (PearlModels, "Models"),
                (PearlPlayground, "Playground"),
                (PearlSpending, "Spending & receipts"),
                (PearlAgents, "Coding agents"),
            ],
            active,
            |this, sub, cx| {
                if sub == Overview {
                    return this.select_cloud_tab(CloudTab::Overview, cx);
                }
                let prev = this.current_cloud_destination(cx);
                this.update_cloud_ui(cx, |st| {
                    st.pearl_section = sub;
                    st.status_notice = None;
                });
                this.record_sub_navigation(prev, CloakDestination::Cloud { sub }, cx);
            },
            cx,
        )
    }

    fn pearl_scope(&self, cx: &App) -> Option<(GuardToken, CloudSubRoute)> {
        let ui = self.cloud_state(cx)?;
        if self.help_open
            || self.active_sphere != CloakSphere::Cloud
            || self.is_any_break_ui_active(cx)
        {
            return None;
        }
        let session = self.session.read(cx);
        let provider = ui.active_tab == CloudTab::Provider(CloudProviderKey::Pearl);
        let mut section = ui.pearl_section;
        if session.offline_session_enforced
            || session.security_profile == cloak_core::security_profile::SecurityProfile::LocalOnly
        {
            if provider && section == CloudSubRoute::Pearl {
                section = CloudSubRoute::PearlModels;
            }
            if (!provider && ui.active_tab != CloudTab::Overview) || section == CloudSubRoute::Pearl
            {
                return None;
            }
            return Some((
                GuardToken::from_session(session, 0, Some("pearl"), false)?,
                section,
            ));
        }
        if !provider || section == CloudSubRoute::Pearl {
            return None;
        }
        Some((self.cloud_scope(cx)?, section))
    }

    fn pearl_key_saved(&self, cx: &App) -> bool {
        SessionPosture::from_session(self.session.read(cx)).is_online()
            && self
                .cloud_state(cx)
                .is_some_and(|st| st.vault_snapshot.configured_keys.contains_key("pearl"))
    }

    pub(crate) fn sync_pearl_ui(&mut self, w: &mut Window, cx: &mut Cx) {
        let scope = self.pearl_scope(cx);
        let key_changed = self
            .pearl_ui
            .local
            .as_ref()
            .is_some_and(|ro| ro.has_api_key != self.pearl_key_saved(cx));
        if self.pearl_ui.scope != scope || key_changed {
            let b = &mut self.pearl_ui;
            b.cancel_in_flight();
            b.notices.clear();
            b.local = None;
            b.egress_preview = None;
            b.scope = scope;
            if scope.is_some() {
                self.load_pearl_state(cx);
            }
        }
        if scope.is_some() {
            self.mount_pearl_inputs(w, cx);
        }
    }

    fn pearl_guard(&self, generation: u64, cx: &App) -> Option<GuardToken> {
        let (mut token, sub) = self.pearl_scope(cx)?;
        token.route = Some(sub.canonical_slug());
        token.domain_gen = generation;
        Some(token)
    }

    fn pearl_error(&mut self, message: impl Into<String>, cx: &mut Cx) {
        self.pearl_ui.notices.fail(message);
        cx.notify();
    }

    fn pearl_success(&mut self, message: impl Into<String>, cx: &mut Cx) {
        self.pearl_ui.notices.succeed(message);
        cx.notify();
    }

    fn pearl_door_port(&self, cx: &App) -> u16 {
        match self.host_readonly.read(cx).host.door_port {
            0 => cloak_core::state::DEFAULT_DOOR_PORT,
            port => port,
        }
    }

    fn load_pearl_state(&mut self, cx: &mut Cx) {
        let Some((_, section)) = self.pearl_scope(cx) else {
            return;
        };
        let dir = self.service.data_dir();
        let now = chrono::Utc::now();
        let mut persisted = match read_bounded_json::<PearlPersistedState>(
            &pearl_state_path(&dir),
            4 * 1024 * 1024,
        ) {
            Ok(Some(saved)) => saved,
            Ok(None) => {
                let seed = self.service.door_route_settings();
                let mut initial = PearlPersistedState::default();
                initial.profile.residency = seed.pearl_residency;
                initial.profile.custom_base_url = seed.pearl_custom_base_url;
                initial.profile.via_tor = seed.pearl_tor;
                initial
            }
            Err(e) => {
                self.pearl_ui.local = None;
                return self.pearl_error(format!("Could not read Pearl settings: {e}"), cx);
            }
        };
        persisted.sync_daily_spend_for_day(now);
        let s = self.session.read(cx);
        let has_api_key = self.pearl_key_saved(cx);
        let ctx = PearlMcpDispatchContext {
            data_dir: &dir,
            security_profile: s.security_profile,
            has_api_key,
            is_remote_lease: false,
            offline_session_enforced: s.offline_session_enforced,
            tor_running: s.tor_available,
        };
        let readiness = evaluate_pearl_readiness(&ctx, &persisted, now);
        let detected_tools = if section == CloudSubRoute::PearlAgents {
            let port = self.pearl_door_port(cx);
            let door = format!("http://127.0.0.1:{port}");
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|h| !h.is_empty() && !self.service.is_fixture_mode())
                .map(PathBuf::from)
                .unwrap_or_else(|| dir.clone());
            LocalToolDetector::detect_installed(&home, &door, &format!("{door}/v1"), None, true)
        } else {
            Vec::new()
        };
        let receipts = if section == CloudSubRoute::PearlSpending {
            let custom = persisted.profile.custom_base_url.as_deref();
            persisted
                .recent_receipts
                .iter()
                .map(|r| Rc::new(row_from_pearl_receipt(r, custom)))
                .collect()
        } else {
            Vec::new()
        };
        let b = &mut self.pearl_ui;
        b.notices.clear();
        b.sync_cap_drafts_if_clean(&persisted.profile);
        b.local = Some(PearlLocalReadout {
            spend: pearl_active_spend_summary(&dir, now),
            persisted,
            has_api_key,
            readiness_summary: readiness["summary"].as_str().unwrap_or_default().into(),
            readiness_next_step: readiness["nextStep"].as_str().unwrap_or_default().into(),
            detected_tools,
            receipts,
        });
        cx.notify();
    }

    fn change_pearl_profile(
        &mut self,
        mutate: impl FnOnce(&mut PearlConnectionProfile),
        cx: &mut Cx,
    ) -> bool {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return false;
        };
        if !self.persist_pearl_profile(live, cx, mutate) {
            return false;
        }
        self.cloud_state_mut(cx)
            .hydrate_pearl_from_disk(&self.service.data_dir());
        self.load_pearl_state(cx);
        true
    }

    fn mutate_pearl_and_reload(
        &mut self,
        f: impl FnOnce(&Path) -> Result<String, PearlError>,
        cx: &mut Cx,
    ) {
        if self.live_cloud_stamp(cx).is_none() {
            return;
        }
        match f(&self.service.data_dir()) {
            Ok(message) => {
                self.load_pearl_state(cx);
                self.pearl_success(message, cx);
            }
            Err(e) => self.pearl_error(redacted_error(e), cx),
        }
    }

    fn clear_pearl_ui_receipts(&mut self, cx: &mut Cx) {
        self.mutate_pearl_and_reload(
            |dir| {
                let (count, _) = clear_pearl_receipts_preserving_spend(dir, chrono::Utc::now())?;
                Ok(format!(
                    "Cleared {}. Today's spend is unchanged.",
                    Format::plural(count, "receipt", "receipts")
                ))
            },
            cx,
        );
        self.pearl_ui.selected_receipt = None;
    }

    fn reset_pearl_session_spend(&mut self, cx: &mut Cx) {
        self.mutate_pearl_and_reload(
            |dir| {
                let s = pearl_reset_session_spend(dir, chrono::Utc::now());
                Ok(format!(
                    "Session reset. {} still reserved. Today's spend is unchanged.",
                    Format::usd_micros(s.in_flight_reserved_micro_usd)
                ))
            },
            cx,
        );
    }

    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    fn record_pearl_preview_usage(&mut self, micro_usd: u64, cx: &mut Cx) {
        let prof = self
            .pearl_ui
            .local
            .as_ref()
            .map(|p| p.persisted.profile.clone())
            .unwrap_or_default();
        let f = |dir: &Path| {
            let inp = PearlReceiptInput {
                endpoint_host: "inference.pearlresearch.ai",
                model_id: "pearl-dev-preview",
                estimated_micro_usd: Some(micro_usd),
                status: "preview_recorded",
                raw_summary: "Dev/fixture durable spend verification receipt",
                ..Default::default()
            };
            let mut rcpt = PearlUsageReceipt::new_redacted(&prof, inp);
            if let Some(h) = rcpt.expected_residency_host(prof.custom_base_url.as_deref()) {
                rcpt.endpoint_host = h;
            }
            record_pearl_receipt_durable(dir, rcpt, 0, chrono::Utc::now())?;
            Ok(format!(
                "Recorded {} into durable Pearl UTC daily spend ledger.",
                Format::usd_micros(micro_usd)
            ))
        };

        self.mutate_pearl_and_reload(f, cx);
    }

    fn mount_pearl_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        let b = &mut self.pearl_ui;
        b.rem_scale = f32::from(w.rem_size()) / 16.;
        let Some(ro) = b.local.as_ref() else {
            return;
        };
        let p = &ro.persisted.profile;
        let mut mk = |ph: &'static str, val: String, cap| {
            cx.new(|cx| {
                let mut f = InputCap::capped_input(w, cx, ph, cap);
                f.set_value(val, w, cx);
                f
            })
        };
        if b.caps_editing && b.cap_inputs.is_none() {
            let c = [
                p.daily_spend_cap_micro_usd,
                p.session_spend_cap_micro_usd,
                p.per_request_cap_micro_usd,
            ];
            b.cap_inputs = Some(c.map(|n| mk("0.00", usd_draft(n), 32)));
        }
        if b.inputs.is_some() {
            return;
        }
        let arr = [
            mk("Filter models", b.model_filter.clone(), 256),
            mk("Ask Pearl", b.prompt_draft.clone(), 8192),
            mk("JSON schema", b.schema_draft.clone(), 8192),
            mk("Search receipts", b.receipt_filter.clone(), 256),
        ];
        for (i, inp) in arr.iter().enumerate() {
            cx.subscribe(inp, move |v, inp, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) || v.session.read(cx).locked {
                    return;
                }
                let (b, t) = (&mut v.pearl_ui, inp.read(cx).value().to_string());
                match i {
                    0 => b.model_filter = t,
                    1 => (b.prompt_draft, b.egress_preview) = (t, None),
                    2 => (b.schema_draft, b.playground_validation) = (t, None),
                    _ => (b.receipt_filter, b.selected_receipt) = (t, None),
                }
                cx.notify();
            })
            .detach();
        }
        b.inputs = Some(arr);
    }

    fn edit_pearl_caps(&mut self, cx: &mut Cx) {
        let b = &mut self.pearl_ui;
        b.caps_editing = !b.caps_editing;
        b.caps_error = None;
        b.cap_inputs = None;
        if let Some(ro) = &b.local {
            b.concurrency_draft = ro.persisted.profile.effective_concurrency();
        }
        cx.notify();
    }

    fn save_pearl_caps(&mut self, cx: &mut Cx) {
        let Some(caps) = &self.pearl_ui.cap_inputs else {
            return;
        };
        let mut vals = [0u64; 3];
        for (slot, inp) in vals.iter_mut().zip(caps) {
            match parse_usd_micros(&inp.read(cx).value()) {
                Ok(v) => *slot = v,
                Err(e) => {
                    self.pearl_ui.caps_error = Some(e);
                    return cx.notify();
                }
            }
        }
        let lim = self.pearl_ui.concurrency_draft.clamp(1, 16);
        let save = move |p: &mut PearlConnectionProfile| {
            p.daily_spend_cap_micro_usd = vals[0];
            p.session_spend_cap_micro_usd = vals[1];
            p.per_request_cap_micro_usd = vals[2];
            p.max_concurrency = lim;
        };
        if self.change_pearl_profile(save, cx) {
            self.edit_pearl_caps(cx);
            self.pearl_success("Pearl caps saved.", cx);
        }
    }

    fn select_pearl_model(&mut self, id: String, cx: &mut Cx) {
        if self.change_pearl_profile(|p| p.selected_model_id = Some(id), cx) {
            self.pearl_success("Pearl model selected.", cx);
        }
    }

    fn wire_pearl_tool(&mut self, id: &'static str, wire: bool, cx: &mut Cx) {
        if self.session.read(cx).locked || self.pearl_ui.wire_slot.busy {
            return;
        }
        let (port, svc) = (self.pearl_door_port(cx), self.service.clone());
        let sgen = self.session.read(cx).service_generation;
        let generation = self.pearl_ui.wire_slot.begin();
        let g = |v: &Self, cx: &App| v.pearl_guard(v.pearl_ui.wire_slot.gen_id, cx);
        let work = move |c: Arc<std::sync::atomic::AtomicBool>| {
            if c.load(Ordering::Acquire) {
                return Err("Cancelled.".into());
            }
            WorkspaceWindow::wire_coding_tool_for_door(&svc, sgen, id, wire, port)
        };
        let done = move |v: &mut Self, res: Option<Result<String, String>>, cx: &mut Cx| {
            v.pearl_ui.wire_slot.finish_if(generation);
            v.pearl_ui.wiring_tool_id = None;
            v.load_pearl_state(cx);
            match res {
                Some(Ok(m)) => v.pearl_success(m, cx),
                Some(Err(e)) => v.pearl_error(e, cx),
                None => v.pearl_error("Could not update the app. Refresh and retry.", cx),
            }
        };
        let ab = &self.pearl_ui.wire_slot.abort;
        let ok = spawn_cancellable_blocking(self, cx, &self.service, ab, g, work, done);
        self.pearl_ui.wire_slot.busy = ok;
        self.pearl_ui.wiring_tool_id = ok.then_some(id);
        if !ok {
            return self.pearl_error("Refresh Pearl and retry the app change.", cx);
        }
        cx.notify();
    }

    fn pearl_client(&self, cx: &App) -> Option<PearlNetClient> {
        let (ro, s) = (self.pearl_ui.local.as_ref()?, self.session.read(cx));
        let p = &ro.persisted.profile;
        if !(available(ro, s) && self.pearl_scope(cx).is_some()) {
            return None;
        }
        let svc = self.service.clone();
        let posture = SessionPosture::from_session(s);
        Some(PearlNetClient {
            data_dir: self.service.data_dir(),
            profile: p.clone(),
            resolver: TorSocksResolver::new(self.service.discover_managed_tor_endpoint(p.via_tor)),
            check_posture: Arc::new(move || {
                let live = svc
                    .snapshot()
                    .map_err(|_| anyhow!("Session unavailable."))?;
                let ok = SessionPosture::from_snapshot(&live) == posture && posture.is_online();
                ensure!(ok, "Session changed. Refresh Pearl.");
                Ok(())
            }),
            load_api_key: Arc::new(api_key),
        })
    }

    fn refresh_pearl_models(&mut self, cx: &mut Cx) {
        let Some(net) = self.pearl_client(cx) else {
            return;
        };

        let generation = self.pearl_ui.catalog_slot.begin();
        let g = move |v: &Self, cx: &App| v.pearl_guard(v.pearl_ui.catalog_slot.gen_id, cx);
        let done = move |v: &mut Self, res: Result<usize>, cx: &mut Cx| {
            v.pearl_ui.catalog_slot.finish_if(generation);
            v.load_pearl_state(cx);
            match res {
                Ok(n) => v.pearl_success(format!("Refreshed {n} Pearl models."), cx),
                Err(e) => v.pearl_error(redacted_error(e), cx),
            }
        };
        let slot = (&self.pearl_ui.catalog_slot.abort, None);
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            slot,
            g,
            async move { net.fetch_catalog().await },
            done,
        );
        self.pearl_ui.catalog_slot.busy = ok;
        if !ok {
            return self.pearl_error("Refresh Pearl and retry.", cx);
        }
        cx.notify();
    }

    fn run_pearl(&mut self, cx: &mut Cx) {
        if self.pearl_ui.playground_slot.busy {
            self.pearl_ui.stop();
            return cx.notify();
        }
        let Some(net) = self.pearl_client(cx) else {
            return;
        };
        let b = &mut self.pearl_ui;
        let (prompt, repair) = (b.prompt_draft.clone(), b.auto_repair_json);
        if prompt.trim().is_empty() || net.profile.selected_model_id.is_none() {
            return;
        }
        let schema = match b
            .output_mode_json
            .then(|| validate_schema_draft(&b.schema_draft))
            .transpose()
        {
            Ok(v) => v,
            Err(e) => return self.pearl_error(e.to_string(), cx),
        };
        let generation = b.playground_slot.begin();
        let cur = move |v: &Self, cx: &App| v.pearl_guard(v.pearl_ui.playground_slot.gen_id, cx);
        let Some(tok) = cur(self, cx) else {
            self.pearl_ui.playground_slot.cancel();
            return;
        };
        let (tx, rx) = smol::channel::bounded::<PearlUpdate>(64);
        let pend = rx.clone();
        let done = move |v: &mut Self, res: Result<()>, cx: &mut Cx| {
            let b = &mut v.pearl_ui;
            b.playground_slot.finish_if(generation);
            b.stream = None;
            while let Ok(part) = pend.try_recv() {
                b.apply(part);
            }
            b.playground_status = res.map_or_else(redacted_error, |()| "Complete".into());
            v.load_pearl_state(cx);
        };
        let slot = (&self.pearl_ui.playground_slot.abort, None);
        if !spawn_guarded(
            self,
            cx,
            &self.service,
            slot,
            cur,
            async move { net.run_playground(prompt, schema, repair, tx).await },
            done,
        ) {
            self.pearl_ui.playground_slot.cancel();
            return self.pearl_error("Session changed. Refresh Pearl before running.", cx);
        }
        let b = &mut self.pearl_ui;
        b.playground_repair_note = None;
        b.tool_queue.clear();
        b.apply(PearlUpdate::Begin(false));
        b.stream = Some(cx.spawn(async move |weak, cx| {
            while let Ok(part) = rx.recv().await {
                let _ = weak.update(cx, |v, cx| {
                    let same = v.service.snapshot().is_ok_and(|s| {
                        SessionPosture::from_snapshot(&s)
                            == SessionPosture::from_session(v.session.read(cx))
                    });
                    if cur(v, cx) == Some(tok) && v.pearl_ui.playground_slot.busy && same {
                        v.pearl_ui.apply(part);
                        cx.notify();
                    }
                });
            }
        }));
        cx.notify();
    }
}
