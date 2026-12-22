//! Pearl workbench backed by `cloak-pack-work-markets`.

#[cfg(feature = "pack-work-markets")]
use super::pick;
#[cfg(feature = "pack-work-markets")]
use super::schema::WorkTabId;
#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::{
    WorkAsyncSlot, WorkPosture, choice_set, session_cloud_allowed, session_links_allowed,
    spawn_blocking_guarded,
};
#[cfg(feature = "pack-work-markets")]
use super::state::{Cx, PearlLocalReadout, WorkWorkbenchView};
#[cfg(feature = "pack-work-markets")]
use crate::spheres::shared_integration::{
    default_struct, open_existing_vault, open_external_url_confirm_dialog, redacted_error,
};
#[cfg(feature = "pack-work-markets")]
use crate::state::{AppSession, CloakSphere, spawn_guarded};
#[cfg(feature = "pack-work-markets")]
use crate::workspace::WorkspaceWindow;
#[cfg(feature = "pack-work-markets")]
use anyhow::{Result, anyhow, ensure};
#[cfg(feature = "pack-work-markets")]
use cloak_core::pearl::*;
#[cfg(feature = "pack-work-markets")]
use cloak_core::{PrivacyShieldPolicy, TorSocksResolver};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::pearl::{
    PEARL_DEFAULT_SCHEMA, PEARL_SAMPLE_JSON, PearlNetClient, PearlToolQueueItem, PearlUpdate,
    model_detail, parse_usd_micros, usd_draft, validate_json_text, validate_schema_draft,
};
#[cfg(feature = "pack-work-markets")]
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, CloudSubRoute};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, EmptyState, FormPageBuilder as Fpb, Format, InputCap, MetricStrip,
    NoticeTone as NT, Row, StatusPill, UiSurface as Ui,
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::{
    Disableable as _,
    input::{Input, InputEvent, InputState},
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use std::path::Path;
#[cfg(feature = "pack-work-markets")]
use std::sync::{Arc, atomic::Ordering};

#[cfg(feature = "pack-work-markets")]
default_struct! {
    pub(crate) struct PearlWorkbenchState {
        catalog_slot: WorkAsyncSlot,
        wire_slot: WorkAsyncSlot,
        wiring_tool_id: Option<&'static str>,
        playground_slot: WorkAsyncSlot,
        caps_editing: bool,
        cap_inputs: Option<[Entity<InputState>; 3]>,
        concurrency_draft: u8,
        caps_error: Option<String>,
        inputs: Option<[Entity<InputState>; 3]>,
        model_filter: String,
        playground_open: bool,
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

#[cfg(feature = "pack-work-markets")]
fn available(ro: &PearlLocalReadout, s: &AppSession) -> bool {
    let p = &ro.persisted.profile;
    let ok = !s.locked && session_cloud_allowed(s) && ro.has_api_key;
    ok && (!p.via_tor || s.tor_available) && p.resolved_base_url().is_ok()
}

#[cfg(feature = "pack-work-markets")]
fn api_key(dir: &Path) -> Result<String> {
    let store = open_existing_vault(dir).map_err(anyhow::Error::msg)?;
    store
        .and_then(|s| s.provider_api_key("pearl").map(str::to_owned))
        .ok_or_else(|| anyhow!("Save a Pearl API key in Cloud."))
}

#[cfg(feature = "pack-work-markets")]
fn sel(p: Fpb, id: &str, t: &str, v: String, m: bool, cx: &App) -> Fpb {
    p.selectable(id.to_owned(), t.to_owned(), v, m, div(), cx)
}

#[cfg(feature = "pack-work-markets")]
impl PearlWorkbenchState {
    fn stop(&mut self) {
        if self.playground_slot.busy {
            self.playground_status = "Stopped. Refresh local spend for the latest charges.".into();
        }
        self.playground_slot.cancel();
    }

    pub(super) fn cancel_in_flight(&mut self) {
        self.stop();
        self.catalog_slot.cancel();
        self.wire_slot.cancel();
        self.wiring_tool_id = None;
    }

    pub(super) fn on_posture_down(&mut self, locked: bool) {
        self.cancel_in_flight();
        if locked {
            *self = Self {
                catalog_slot: WorkAsyncSlot::new(self.catalog_slot.gen_id),
                wire_slot: WorkAsyncSlot::new(self.wire_slot.gen_id),
                playground_slot: WorkAsyncSlot::new(self.playground_slot.gen_id),
                ..Self::default()
            };
        }
    }

    pub(super) fn sync_cap_drafts_if_clean(&mut self, p: &PearlConnectionProfile) {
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

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    pub(super) fn mount_pearl_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(ro) = self.local.pearl.loaded() else {
            return;
        };
        let (b, p) = (&mut self.local.pearl_wb, &ro.persisted.profile);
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
        ];
        for (i, inp) in arr.iter().enumerate() {
            cx.subscribe(inp, move |v, inp, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) || v.session.read(cx).locked {
                    return;
                }
                let (b, t) = (&mut v.local.pearl_wb, inp.read(cx).value().to_string());
                match i {
                    0 => b.model_filter = t,
                    1 => (b.prompt_draft, b.egress_preview) = (t, None),
                    _ => (b.schema_draft, b.playground_validation) = (t, None),
                }
                cx.notify();
            })
            .detach();
        }
        b.inputs = Some(arr);
    }

    fn edit_caps(&mut self, cx: &mut Cx) {
        let b = &mut self.local.pearl_wb;
        b.caps_editing = !b.caps_editing;
        if let Some(ro) = self.local.pearl.loaded() {
            b.sync_cap_drafts_if_clean(&ro.persisted.profile);
            if b.caps_editing {
                b.caps_error = None;
                b.concurrency_draft = ro.persisted.profile.effective_concurrency();
            }
        }
        cx.notify();
    }

    fn save_pearl_caps(&mut self, cx: &mut Cx) {
        let Some(caps) = &self.local.pearl_wb.cap_inputs else {
            return;
        };
        let mut vals = [0u64; 3];
        for (slot, inp) in vals.iter_mut().zip(caps) {
            match parse_usd_micros(&inp.read(cx).value()) {
                Ok(v) => *slot = v,
                Err(e) => {
                    self.local.pearl_wb.caps_error = Some(e);
                    return cx.notify();
                }
            }
        }
        let lim = self.local.pearl_wb.concurrency_draft.clamp(1, 16);
        let save = move |p: &mut PearlConnectionProfile| {
            p.daily_spend_cap_micro_usd = vals[0];
            p.session_spend_cap_micro_usd = vals[1];
            p.per_request_cap_micro_usd = vals[2];
            p.max_concurrency = lim;
            "Pearl caps saved.".into()
        };
        if self.mutate_pearl_profile_and_sync("Unlock Cloak.", "Could not save caps", save, cx) {
            self.edit_caps(cx);
        }
    }

    fn select_pearl_model(&mut self, id: String, cx: &mut Cx) {
        let f = |p: &mut PearlConnectionProfile| {
            p.selected_model_id = Some(id);
            "Pearl model selected.".into()
        };
        self.mutate_pearl_profile_and_sync("Unlock Cloak.", "Could not select model", f, cx);
    }

    fn wire_pearl_tool(&mut self, id: &'static str, wire: bool, cx: &mut Cx) {
        if self
            .unlocked_data_dir("Unlock Cloak to change apps.", cx)
            .is_none()
            || self.local.pearl_wb.wire_slot.busy
        {
            return;
        }
        let (port, svc) = (self.pearl_door_port(cx), self.service.clone());
        let sgen = self.session.read(cx).service_generation;
        self.local.pearl_wb.wire_slot.cancel();
        let g = |v: &Self, cx: &App| v.work_guard(v.local.pearl_wb.wire_slot.gen_id, false, cx);
        let work = move |c: Arc<std::sync::atomic::AtomicBool>| {
            if c.load(Ordering::Acquire) {
                return Err("Cancelled.".into());
            }
            WorkspaceWindow::wire_coding_tool_for_door(&svc, sgen, id, wire, port)
        };
        let done = |v: &mut Self, res: Option<Result<String, String>>, cx: &mut Cx| {
            v.local.pearl_wb.wire_slot.finish();
            v.local.pearl_wb.wiring_tool_id = None;
            v.load_pearl_state(cx);
            match res {
                Some(Ok(m)) => v.succeed(m, cx),
                Some(Err(e)) => v.fail(e, cx),
                None => v.fail("Could not update the app. Refresh and retry.", cx),
            }
        };
        let ab = &self.local.pearl_wb.wire_slot.abort;
        let ok = spawn_blocking_guarded(self, cx, &self.service, ab, g, work, done);
        self.local.pearl_wb.wire_slot.busy = ok;
        self.local.pearl_wb.wiring_tool_id = ok.then_some(id);
        if !ok {
            return self.fail("Refresh Pearl and retry the app change.", cx);
        }
        cx.notify();
    }

    fn pearl_client(&self, cx: &App) -> Option<PearlNetClient> {
        let (ro, s) = (self.local.pearl.loaded()?, self.session.read(cx));
        let p = &ro.persisted.profile;
        if !(available(ro, s) && self.active_tab == WorkTabId::Pearl) {
            return None;
        }
        let svc = self.service.clone();
        let posture = WorkPosture::from_session(s);
        Some(PearlNetClient {
            data_dir: self.service.data_dir(),
            profile: p.clone(),
            resolver: TorSocksResolver::new(self.live_tor_proxy_uri(p.via_tor)),
            check_posture: Arc::new(move || {
                let live = svc
                    .snapshot()
                    .map_err(|_| anyhow!("Session unavailable."))?;
                let ok = WorkPosture::from_snapshot(&live) == posture && posture.is_online();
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
        let via = net.profile.via_tor;
        self.local.pearl_wb.catalog_slot.cancel();
        let g =
            move |v: &Self, cx: &App| v.work_guard(v.local.pearl_wb.catalog_slot.gen_id, via, cx);
        let done = |v: &mut Self, res: Result<usize>, cx: &mut Cx| {
            v.local.pearl_wb.catalog_slot.finish();
            v.load_pearl_state(cx);
            match res {
                Ok(n) => v.succeed(format!("Refreshed {n} Pearl models."), cx),
                Err(e) => v.fail(redacted_error(e), cx),
            }
        };
        let slot = (&self.local.pearl_wb.catalog_slot.abort, None);
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            slot,
            g,
            async move { net.fetch_catalog().await },
            done,
        );
        self.local.pearl_wb.catalog_slot.busy = ok;
        if !ok {
            return self.fail("Refresh Pearl and retry.", cx);
        }
        cx.notify();
    }

    fn run_pearl(&mut self, cx: &mut Cx) {
        if self.local.pearl_wb.playground_slot.busy {
            self.local.pearl_wb.stop();
            return cx.notify();
        }
        let Some(net) = self.pearl_client(cx) else {
            return;
        };
        let (via, b) = (net.profile.via_tor, &mut self.local.pearl_wb);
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
            Err(e) => return self.fail(e.to_string(), cx),
        };
        b.playground_slot.cancel();
        let cur = move |v: &Self, cx: &App| {
            v.work_guard(v.local.pearl_wb.playground_slot.gen_id, via, cx)
        };
        let Some(tok) = cur(self, cx) else { return };
        let (tx, rx) = smol::channel::bounded::<PearlUpdate>(64);
        let pend = rx.clone();
        let done = move |v: &mut Self, res: Result<()>, cx: &mut Cx| {
            let b = &mut v.local.pearl_wb;
            b.playground_slot.finish();
            while let Ok(part) = pend.try_recv() {
                b.apply(part);
            }
            b.playground_status = res.map_or_else(redacted_error, |()| "Complete".into());
            v.load_pearl_state(cx);
        };
        let slot = (&self.local.pearl_wb.playground_slot.abort, None);
        if !spawn_guarded(
            self,
            cx,
            &self.service,
            slot,
            cur,
            async move { net.run_playground(prompt, schema, repair, tx).await },
            done,
        ) {
            return self.fail("Session changed. Refresh Pearl before running.", cx);
        }
        let b = &mut self.local.pearl_wb;
        (b.playground_slot.busy, b.playground_repair_note) = (true, None);
        b.tool_queue.clear();
        b.apply(PearlUpdate::Begin(false));
        b.playground_slot.task = Some(cx.spawn(async move |weak, cx| {
            while let Ok(part) = rx.recv().await {
                let _ = weak.update(cx, |v, cx| {
                    let same = v.service.snapshot().is_ok_and(|s| {
                        WorkPosture::from_snapshot(&s)
                            == WorkPosture::from_session(v.session.read(cx))
                    });
                    if cur(v, cx) == Some(tok) && v.local.pearl_wb.playground_slot.busy && same {
                        v.local.pearl_wb.apply(part);
                        cx.notify();
                    }
                });
            }
        }));
        cx.notify();
    }

    pub(super) fn render_pearl_workbench(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let cx: &Cx = cx;
        if s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            let m = pick(
                s.locked,
                "Unlock Cloak to use Pearl.",
                "Return to normal mode to use Pearl.",
            );
            return Ui::col().child(EmptyState::padded_quiet(m, cx));
        }
        let Some(ro) = self.local.pearl.loaded() else {
            let n = self
                .local
                .pearl
                .error()
                .unwrap_or("Load local spend, settings and connected apps.");
            let b = Btn::ghost(
                "pearl-load-btn",
                "Load Pearl",
                cx.listener(|v, _, _, cx| v.load_pearl_state(cx)),
            );
            return Ui::col()
                .child(EmptyState::padded_quiet(n.to_owned(), cx))
                .child(b);
        };
        let (b, p, live) = (
            &self.local.pearl_wb,
            &ro.persisted.profile,
            available(ro, s),
        );
        let sel_id = p.selected_model_id.clone().unwrap_or_default();
        let chat = |id: String, l: &'static str, m: String| {
            let dis = !live || m.is_empty();
            Btn::of(
                id,
                l,
                Btn::Ghost,
                dis,
                cx.listener(move |v, _, w, cx| {
                    if v.local
                        .pearl
                        .loaded()
                        .is_some_and(|r| available(r, v.session.read(cx)))
                    {
                        v.service.workspace_start_new_chat_for_route_with_id(
                            "pearl",
                            Some(&format!("pearl:{m}")),
                            &m,
                            None,
                        );
                        let _ = v
                            .workspace
                            .update(cx, |ws, cx| ws.select_sphere(CloakSphere::Chat, w, cx));
                    }
                }),
            )
        };
        let navs = [
            (
                "Connected Apps",
                CloakDestination::Apps {
                    sub: AppsSubRoute::AppsAndRules,
                },
            ),
            (
                "Cloud → Pearl",
                CloakDestination::Cloud {
                    sub: CloudSubRoute::Pearl,
                },
            ),
        ]
        .map(|(l, d)| {
            Btn::ghost(
                l,
                l,
                cx.listener(move |v, _, w, cx| {
                    let _ = v
                        .workspace
                        .update(cx, |ws, cx| ws.navigate_destination(d.clone(), w, cx));
                }),
            )
            .into_any_element()
        });
        let top = Btn::of(
            "pearl-top",
            "Top Up Credits",
            Btn::Ghost,
            !session_links_allowed(s),
            cx.listener(|v, _, w, cx| {
                if session_links_allowed(v.session.read(cx)) {
                    open_external_url_confirm_dialog(
                        &v.service,
                        v.window_id.clone(),
                        "pearl-top-confirm",
                        PEARL_DASHBOARD_URL.into(),
                        w,
                        cx,
                    );
                }
            }),
        );
        let rbtn = Btn::primary(
            "pearl-refresh",
            pick(b.catalog_slot.busy, "Refreshing…", "Refresh Models"),
            b.catalog_slot.busy || !live,
            cx.listener(|v, _, _, cx| v.refresh_pearl_models(cx)),
        );
        let top_bar = ActionBar::new("pearl-top-bar")
            .leading(chat("pearl-chat".into(), "Open in Chat", sel_id.clone()))
            .secondaries(navs)
            .secondary(top)
            .primary(rbtn);
        let capped = self.is_pearl_cap_reached();
        let (tone, hint) = match () {
            _ if !session_cloud_allowed(s) => (
                NT::SecurityOrange,
                "Live requests need an online Private Cloud session.",
            ),
            _ if !ro.has_api_key => (NT::SecurityOrange, "Save an API key in Cloud → Pearl."),
            _ if p.via_tor && !s.tor_available => {
                (NT::SecurityOrange, "Start Tor to use this route.")
            }
            _ if p.resolved_base_url().is_err() => (
                NT::SecurityOrange,
                "Save a valid endpoint in Cloud → Pearl.",
            ),
            _ if capped => (NT::ErrorRed, "Pearl spending has reached a cap."),
            _ if sel_id.is_empty() => (
                NT::Neutral,
                "Refresh models and select one to chat or run a prompt.",
            ),
            _ => (NT::InfoBlue, ro.readiness_summary.as_str()),
        };
        let det =
            (!ro.readiness_next_step.is_empty()).then(|| ro.readiness_next_step.clone().into());
        let flt = b.model_filter.to_lowercase();
        let mut models: Vec<_> = ro
            .persisted
            .cached_catalog
            .iter()
            .flat_map(|c| &c.models)
            .filter(|m| m.id.to_lowercase().contains(&flt))
            .collect();
        models.sort_by_key(|m| m.id != sel_id);
        let ctbl = [
            (PearlCapability::Tools, "Tools"),
            (PearlCapability::StructuredJson, "JSON"),
            (PearlCapability::Vision, "Vision"),
            (PearlCapability::Reasoning, "Reasoning"),
        ];
        let rows: Vec<_> = models
            .iter()
            .take(16)
            .enumerate()
            .map(|(i, m)| {
                let (act, id) = (m.id == sel_id, m.id.clone());
                let pills = ctbl
                    .into_iter()
                    .filter(|(c, _)| m.capabilities.contains(c))
                    .map(|(_, l)| StatusPill::label(l, NT::Neutral, cx));
                let sb = Btn::of(
                    format!("pearl-select-{i}"),
                    pick(act, "Selected", "Select"),
                    Btn::Ghost,
                    act,
                    cx.listener(move |v, _, _, cx| v.select_pearl_model(id.clone(), cx)),
                );
                Row::sub(
                    m.id.clone(),
                    model_detail(m),
                    Ui::bar().children(pills).child(sb).child(chat(
                        format!("pearl-chat-{i}"),
                        "Chat",
                        m.id.clone(),
                    )),
                    cx,
                )
            })
            .collect();
        let shown = format!("Showing {} of {}", rows.len(), models.len());
        let page =
            Fpb::new("pearl-wb")
                .action_bar(top_bar, cx)
                .banner(tone, hint.to_owned(), det, cx);
        let page = self
            .pearl_settings(page, ro, cx)
            .section_sub("pearl-models", "Models", shown, cx)
            .when_some(b.inputs.as_ref(), |p, i| p.row(Input::new(&i[0])))
            .rows(rows);
        let page = self.playground(page, !live || sel_id.is_empty() || capped, cx);
        Ui::col().child(self.pearl_agents(page, ro, cx).finish(cx))
    }

    fn pearl_settings(&self, mut page: Fpb, ro: &PearlLocalReadout, cx: &Cx) -> Fpb {
        let (b, p, sp) = (&self.local.pearl_wb, &ro.persisted.profile, &ro.spend);
        let (tel, usd) = (summarize_pearl_telemetry(&ro.persisted), Format::usd_micros);
        let cap = |n| {
            if n == 0 {
                "No cap".into()
            } else {
                format!("Cap {}", usd(n))
            }
        };
        let ms = [
            (
                "Today (UTC)",
                usd(sp.effective_today_micro_usd),
                cap(p.daily_spend_cap_micro_usd),
            ),
            (
                "Session",
                usd(sp.session_effective_micro_usd),
                cap(p.session_spend_cap_micro_usd),
            ),
            (
                "Per request",
                cap(p.per_request_cap_micro_usd),
                format!("{} concurrent", p.effective_concurrency()),
            ),
            (
                "Receipts",
                tel.total_receipt_count.to_string(),
                format!(
                    "{} match residency · {} masked",
                    tel.verified_receipt_count, tel.total_privacy_masked
                ),
            ),
        ];
        let opts = [
            PearlResidency::Global,
            PearlResidency::EnterpriseEu,
            PearlResidency::EnterpriseCustom,
        ]
        .map(|r| (r, r.label()));
        let res = choice_set(
            "pearl-res",
            &opts,
            p.residency,
            Self::set_pearl_residency,
            cx,
        );
        let tor = Btn::toggle(
            "pearl-tor",
            pick(p.via_tor, "Route via Tor", "Direct HTTPS"),
            p.via_tor,
            cx.listener(|v, _, _, cx| v.toggle_pearl_via_tor(cx)),
        );
        type Act = fn(&mut WorkWorkbenchView, &mut Cx);
        let acts: [(&str, &str, bool, Act); 4] = [
            (
                "pearl-local",
                "Refresh Local",
                false,
                Self::load_pearl_state,
            ),
            (
                "pearl-reset",
                "Reset Session",
                sp.session_settled_micro_usd == 0,
                Self::reset_pearl_session_spend,
            ),
            (
                "pearl-clear",
                "Clear UI Receipts (Keeps Spend)",
                tel.total_receipt_count == 0,
                Self::clear_pearl_ui_receipts,
            ),
            (
                "pearl-edit",
                pick(b.caps_editing, "Cancel", "Edit Caps"),
                false,
                Self::edit_caps,
            ),
        ];
        let mut bar = ActionBar::new("pearl-settings-bar")
            .leading(res)
            .secondary(tor)
            .secondaries(acts.map(|(id, l, d, f)| {
                Btn::of(
                    id,
                    l,
                    Btn::Ghost,
                    d,
                    cx.listener(move |v, _, _, cx| f(v, cx)),
                )
                .into_any_element()
            }));
        #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
        {
            bar = bar.secondary(Btn::ghost(
                "pearl-add",
                "+$0.25 Durable Receipt",
                cx.listener(|v, _, _, cx| v.record_pearl_preview_usage(250_000, cx)),
            ));
        }
        let ep = p.resolved_base_url().unwrap_or_else(|e| e.to_string());
        page = sel(
            page.standalone(MetricStrip::tuples(ms, cx), cx)
                .bare_section("pearl-settings-group", cx)
                .action_bar(bar, cx),
            "pearl-endpoint",
            "Endpoint",
            ep,
            true,
            cx,
        );
        if b.caps_editing {
            let n = b.concurrency_draft;
            let st = |l: &'static str, nx: u8| {
                Btn::of(
                    l,
                    l,
                    Btn::Ghost,
                    !(1..=16).contains(&nx),
                    cx.listener(move |v, _, _, cx| {
                        v.local.pearl_wb.concurrency_draft = nx;
                        cx.notify();
                    }),
                )
            };
            let lead = Ui::bar()
                .child(format!("Concurrent requests · {n}"))
                .child(st("−", n.saturating_sub(1)))
                .child(st("+", n.saturating_add(1)));
            page = page.section_sub(
                "pearl-caps-editor",
                "Spend Caps",
                "Set a USD cap to 0 to turn it off.",
                cx,
            );
            if let Some(caps) = &b.cap_inputs {
                for ((l, id), inp) in [
                    ("Daily USD", "pearl-cap-daily"),
                    ("Session USD", "pearl-cap-session"),
                    ("Per request USD", "pearl-cap-per-req"),
                ]
                .into_iter()
                .zip(caps)
                {
                    page = page.input(l, "", id, inp, false, cx);
                }
            }
            let save = Btn::primary(
                "save-caps",
                "Save Caps",
                false,
                cx.listener(|v, _, _, cx| v.save_pearl_caps(cx)),
            );
            page = page
                .action_bar(
                    ActionBar::new("pearl-caps-bar").leading(lead).primary(save),
                    cx,
                )
                .when_some(b.caps_error.clone(), |p, e| {
                    p.banner(NT::ErrorRed, e, None, cx)
                });
        }
        page
    }

    fn playground(&self, mut page: Fpb, disabled: bool, cx: &Cx) -> Fpb {
        let (b, busy) = (
            &self.local.pearl_wb,
            self.local.pearl_wb.playground_slot.busy,
        );
        let toggle = Btn::toggle(
            "pearl-play",
            "Playground",
            b.playground_open,
            cx.listener(|v, _, _, cx| {
                v.local.pearl_wb.playground_open = !v.local.pearl_wb.playground_open;
                cx.notify();
            }),
        )
        .disabled(busy);
        if !b.playground_open {
            return page.standalone(toggle, cx);
        }
        let mut modes = choice_set(
            "pearl-mode",
            &[(false, "Plain Text"), (true, "Validated JSON")],
            b.output_mode_json,
            |v: &mut Self, j, cx: &mut Cx| {
                if !v.local.pearl_wb.playground_slot.busy {
                    v.local.pearl_wb.output_mode_json = j;
                    cx.notify();
                }
            },
            cx,
        );
        if b.output_mode_json {
            modes = modes.child(
                Btn::toggle(
                    "pearl-repair",
                    "Allow one paid repair",
                    b.auto_repair_json,
                    cx.listener(|v, _, _, cx| {
                        v.local.pearl_wb.auto_repair_json = !v.local.pearl_wb.auto_repair_json;
                        cx.notify();
                    }),
                )
                .disabled(busy),
            );
        }
        let empty = b.prompt_draft.trim().is_empty();
        let bad = b.output_mode_json && validate_schema_draft(&b.schema_draft).is_err();
        let bprev = b.egress_preview.as_ref().is_some_and(|p| !p.allowed);
        let block = !busy && (disabled || empty || bad || bprev);
        let pbtn = Btn::of(
            "pearl-preview",
            "Preview Egress ($0)",
            Btn::Ghost,
            empty || busy,
            cx.listener(|v, _, _, cx| {
                if let Some(ro) = v.local.pearl.loaded() {
                    v.local.pearl_wb.egress_preview = Some(preview_pearl_egress(
                        &ro.persisted,
                        ro.persisted.profile.selected_model_id.as_deref(),
                        "",
                        &v.local.pearl_wb.prompt_draft,
                        &PrivacyShieldPolicy::default(),
                    ));
                    cx.notify();
                }
            }),
        );
        let vbtn = Btn::of(
            "pearl-validate",
            "Validate JSON (Local)",
            Btn::Ghost,
            busy,
            cx.listener(|v, _, _, cx| {
                let b = &mut v.local.pearl_wb;
                let sm = b.playground_output.is_empty();
                let txt = pick(sm, PEARL_SAMPLE_JSON, &b.playground_output);
                match validate_schema_draft(&b.schema_draft) {
                    Ok(s) => {
                        b.playground_validation = Some(validate_json_text(txt, &s));
                        b.playground_status =
                            pick(sm, "Checked sample locally", "Checked output locally").into();
                        cx.notify();
                    }
                    Err(e) => v.fail(e.to_string(), cx),
                }
            }),
        );
        let rbtn = Btn::primary(
            "pearl-run",
            pick(busy, "Stop", "Run"),
            block,
            cx.listener(|v, _, _, cx| v.run_pearl(cx)),
        );
        let bar = ActionBar::new("pearl-play-actions")
            .leading(toggle)
            .secondary(pbtn)
            .secondary(vbtn)
            .primary(rbtn);
        let rnote = pick(
            b.output_mode_json && b.auto_repair_json,
            "A repair sends the schema and previous answer to Pearl and can use credits.",
            "",
        );
        page = page
            .section("pearl-playground", "Playground", cx)
            .action_bar(bar, cx)
            .sub("Output mode", rnote, modes, cx);
        if let Some(i) = &b.inputs {
            page = page
                .input("Prompt", "", "pearl-prompt-inp", &i[1], busy, cx)
                .input(
                    "JSON schema",
                    pick(bad, "Enter a valid JSON object schema.", ""),
                    "pearl-schema-inp",
                    &i[2],
                    busy,
                    cx,
                );
        }
        if let Some(p) = &b.egress_preview {
            let cost = p
                .estimated_micro_usd
                .map(Format::usd_micros)
                .unwrap_or_else(|| "Price unavailable".into());
            let det = format!(
                "{} masked · ~{} prompt tokens · {cost} vs Local AI $0.00 · {} · {}",
                p.masked_pii_count, p.estimated_prompt_tokens, p.residency_host, p.transport_label
            );
            let txt = if p.allowed {
                p.preview_prompt.clone()
            } else {
                format!("Blocked — {}", p.blocked_secrets.join(", "))
            };
            page = sel(
                page.row(EmptyState::padded_quiet(det, cx)),
                "pearl-preview-text",
                "Egress preview",
                txt,
                false,
                cx,
            );
        }
        for (l, t) in [
            ("Status", Some(&b.playground_status)),
            ("Repair", b.playground_repair_note.as_ref()),
            ("Reasoning", Some(&b.playground_reasoning)),
            ("Output", Some(&b.playground_output)),
        ] {
            if let Some(s) = t.filter(|s| !s.is_empty()) {
                page = sel(page, l, l, s.clone(), false, cx);
            }
        }
        if let Some(res) = &b.playground_validation {
            let note = res.errors.first().map_or_else(
                || "Valid JSON".into(),
                |e| format!("{} · {}", e.path, e.message),
            );
            page = sel(page, "pearl-validation", "Validation", note, false, cx);
        }
        if !b.tool_queue.is_empty() {
            page = page.section(
                "pearl-tool-queue",
                "Tool requests · Decisions only. Nothing runs.",
                cx,
            );
            let gid = b.playground_slot.gen_id;
            for (i, it) in b.tool_queue.iter().enumerate() {
                let right: AnyElement = match (&it.gate.decision, it.decision) {
                    (ToolApprovalDecision::Blocked { reason }, _) => {
                        StatusPill::label(reason.clone(), NT::ErrorRed, cx).into_any_element()
                    }
                    (_, Some(ok)) => {
                        StatusPill::label(pick(ok, "Approved", "Denied"), NT::InfoBlue, cx)
                            .into_any_element()
                    }
                    _ => {
                        let dec = |l: &'static str, ok: bool| {
                            Btn::of(
                                format!("pearl-{l}-{i}"),
                                l,
                                Btn::Ghost,
                                busy,
                                cx.listener(move |v, _, _, cx| {
                                    let b = &mut v.local.pearl_wb;
                                    if gid == b.playground_slot.gen_id
                                        && let Some(t) = b.tool_queue.get_mut(i)
                                        && t.decision.is_none()
                                    {
                                        t.decision = Some(ok);
                                        cx.notify();
                                    }
                                }),
                            )
                        };
                        Btn::pair(dec("Approve", true), dec("Deny", false)).into_any_element()
                    }
                };
                let tier = match it.gate.risk_tier {
                    ToolRiskTier::ReadOnly => "Read-only",
                    ToolRiskTier::Mutating => "Mutating",
                    ToolRiskTier::HighRisk => "High-risk",
                    ToolRiskTier::SecretBearing => "Secret-bearing",
                };
                page = page.selectable(
                    format!("pearl-args-{i}"),
                    format!("{} · {} · {tier}", it.name, it.id),
                    it.gate.canonical_args_json.clone(),
                    true,
                    right,
                    cx,
                );
            }
        }
        page
    }

    fn pearl_agents(&self, page: Fpb, ro: &PearlLocalReadout, cx: &Cx) -> Fpb {
        let b = &self.local.pearl_wb;
        let rows: Vec<_> = PEARL_CODING_AGENTS
            .iter()
            .map(|&(id, name, detail)| {
                let Some(t) = ro.detected_tools.iter().find(|t| t.id == id) else {
                    return Row::kv_sub(name, detail, "Not detected", cx);
                };
                let wire = !t.wired;
                let lbl = pick(
                    b.wiring_tool_id == Some(id),
                    "Updating…",
                    pick(wire, "Wire", "Unwire"),
                );
                let btn = Btn::of(
                    format!("pearl-{id}"),
                    lbl,
                    Btn::Ghost,
                    b.wire_slot.busy,
                    cx.listener(move |v, _, _, cx| v.wire_pearl_tool(id, wire, cx)),
                );
                Row::sub(
                    name,
                    format!("{} · {}", pick(wire, "Installed", "Wired"), t.path),
                    btn,
                    cx,
                )
            })
            .collect();
        page.section("pearl-agents-group", "Coding agents", cx)
            .rows(rows)
    }
}

#[cfg(not(feature = "pack-work-markets"))]
#[derive(Default)]
pub(crate) struct PearlWorkbenchState;

#[cfg(not(feature = "pack-work-markets"))]
impl PearlWorkbenchState {
    pub(super) fn cancel_in_flight(&mut self) {}
    pub(super) fn on_posture_down(&mut self, _locked: bool) {}
    pub(super) fn sync_cap_drafts_if_clean(
        &mut self,
        _p: &cloak_core::pearl::PearlConnectionProfile,
    ) {
    }
}

#[cfg(not(feature = "pack-work-markets"))]
impl super::state::WorkWorkbenchView {
    pub(super) fn mount_pearl_inputs(
        &mut self,
        _w: &mut gpui_kit::Window,
        _cx: &mut super::state::Cx,
    ) {
    }
    pub(super) fn render_pearl_workbench(
        &self,
        _s: &crate::state::AppSession,
        cx: &mut super::state::Cx,
    ) -> gpui_kit::Div {
        let _ = crate::workspace::WorkspaceWindow::wire_coding_tool_for_door;
        use gpui_kit::ParentElement as _;
        cloak_ui_kit::UiSurface::col().child(
            cloak_ui_kit::UiSurface::card("pearl-pack-disabled", cx).child(
                cloak_ui_kit::EmptyState::new(
                    "pearl-pack-disabled-empty",
                    "Work Markets Pack Not Installed",
                    "Enable the `pack-work-markets` feature to use Pearl AI workbenches.",
                )
                .render(cx),
            ),
        )
    }
}
