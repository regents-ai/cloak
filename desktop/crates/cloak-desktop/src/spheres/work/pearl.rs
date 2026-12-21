//! Pearl workbench. Prompts, previews and proposed tool calls live only in this window.
use super::schema::WorkTabId;
use super::shell::app_shell::{
    WorkAsyncSlot, WorkPosture, choice_set, session_cloud_allowed, session_links_allowed,
    spawn_blocking_guarded,
};
use super::state::{Cx, PearlLocalReadout, WorkWorkbenchView};
use crate::spheres::shared_integration::{
    default_struct, open_existing_vault, read_opt_input, redacted_error, send_bounded_http,
};
use crate::state::{AppSession, CloakSphere, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use cloak_core::app_platform::read_bounded_json;
use cloak_core::pearl::*;
use cloak_core::{
    NormalizedTokenUsage, PinnedHttpClientOptions, PrivacyShield, PrivacyShieldPolicy,
    RedactionMap, StreamingUnscrubber, TorSocksResolver,
};
use cloak_desktop_service::DesktopService;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, CloudSubRoute};
use cloak_ui_kit::{
    Btn::Ghost, NoticeTone, btn, capped_input, col, format_usd_micros as usd, grouped_rows, kv_sub,
    metrics_rows, notice_banner, padded_quiet, pick, row_sub, section_heading_xs, selectable_mono,
    selectable_text, status_pill, v_btn, v_ghost, v_primary, v_toggle, wrap_bar,
};
use gpui_kit::component::{
    Disableable as _,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::atomic::Ordering, time::Duration};

const SAMPLE: &str = r#"{"summary":"A local example","confidence":0.98}"#;
const SCHEMA: &str = concat!(
    r#"{"type":"object","required":["summary","confidence"],"additionalProperties":false,"properties":{"#,
    r#""summary":{"type":"string","minLength":1},"confidence":{"type":"number","minimum":0,"maximum":1}}}"#
);

#[derive(Debug)]
struct PearlToolQueueItem {
    id: String,
    name: String,
    canonical_args: String,
    gate: ToolCallGateResult,
    decision: Option<bool>,
}

default_struct! {
    pub(crate) struct PearlWorkbenchState {
        catalog_slot: WorkAsyncSlot,
        wire_slot: WorkAsyncSlot,
        wiring_tool_id: Option<&'static str>,
        playground_slot: WorkAsyncSlot,
        confirm_top_up: bool,
        caps_editing: bool,
        daily_cap_input: Option<Entity<InputState>>,
        session_cap_input: Option<Entity<InputState>>,
        per_req_cap_input: Option<Entity<InputState>>,
        concurrency_draft: u8,
        caps_error: Option<String>,
        model_filter_input: Option<Entity<InputState>>,
        model_filter: String,
        playground_open: bool,
        output_mode_json: bool,
        auto_repair_json: bool = true,
        prompt_input: Option<Entity<InputState>>,
        schema_input: Option<Entity<InputState>>,
        prompt_draft: String,
        schema_draft: String = SCHEMA.into(),
        egress_preview: Option<PearlEgressPreview>,
        playground_status: String,
        playground_output: String,
        playground_reasoning: String,
        playground_validation: Option<SchemaValidationResult>,
        playground_repair_note: Option<String>,
        tool_queue: Vec<PearlToolQueueItem>,
    }
}

fn format_usd_draft(micros: u64) -> String {
    let fraction = format!("{:06}", micros % 1_000_000);
    let fraction = fraction.trim_end_matches('0');
    format!("{}.{fraction:0<2}", micros / 1_000_000)
}

fn parse_usd_micros(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    let s = s.strip_prefix('$').unwrap_or(s);
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if whole.is_empty()
        || s.ends_with('.')
        || frac.len() > 6
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err("Enter a nonnegative USD amount with up to six decimal places.".into());
    }
    whole
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(1_000_000))
        .and_then(|n| n.checked_add(format!("{frac:0<6}").parse().ok()?))
        .ok_or_else(|| "Enter a smaller amount.".into())
}

fn validate(text: &str, schema: &Value) -> SchemaValidationResult {
    match serde_json::from_str(text) {
        Ok(value) => validate_json_against_schema(&value, schema),
        Err(e) => SchemaValidationResult {
            valid: false,
            validated_by: "Cloak".into(),
            errors: vec![SchemaValidationError {
                path: "$".into(),
                message: e.to_string(),
            }],
        },
    }
}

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
        self.confirm_top_up = false;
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
            self.daily_cap_input = None;
            self.session_cap_input = None;
            self.per_req_cap_input = None;
            self.concurrency_draft = p.effective_concurrency();
            self.caps_error = None;
        }
    }

    fn schema(&self) -> Result<Value> {
        let v: Value = serde_json::from_str(&self.schema_draft)?;
        ensure!(
            v.is_object()
                && v.get("type").is_none_or(|t| t == "object")
                && v.get("properties").is_none_or(Value::is_object)
                && v.get("required")
                    .is_none_or(|r| r.as_array().is_some_and(|a| a.iter().all(Value::is_string))),
            "Enter a JSON schema for an object."
        );
        Ok(v)
    }
}

impl WorkWorkbenchView {
    pub(super) fn mount_pearl_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(ro) = self.local.pearl.loaded() else {
            return;
        };
        let (b, p) = (&mut self.local.pearl_wb, &ro.persisted.profile);
        let mut field = |label: &'static str, value: String, limit| {
            cx.new(|cx| {
                let mut f = capped_input(w, cx, label, limit);
                f.set_value(value, w, cx);
                f
            })
        };
        if b.caps_editing && b.daily_cap_input.is_none() {
            let mut cap = |n| field("0.00", format_usd_draft(n), 32);
            b.daily_cap_input = Some(cap(p.daily_spend_cap_micro_usd));
            b.session_cap_input = Some(cap(p.session_spend_cap_micro_usd));
            b.per_req_cap_input = Some(cap(p.per_request_cap_micro_usd));
        }
        if b.model_filter_input.is_some() {
            return;
        }
        b.model_filter_input = Some(field("Filter models", b.model_filter.clone(), 256));
        b.prompt_input = Some(field("Ask Pearl", b.prompt_draft.clone(), 8192));
        b.schema_input = Some(field("JSON schema", b.schema_draft.clone(), 8192));
        for input in [&b.model_filter_input, &b.prompt_input, &b.schema_input]
            .into_iter()
            .flatten()
        {
            cx.subscribe(input, |v, input, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) || v.session.read(cx).locked {
                    return;
                }
                let b = &mut v.local.pearl_wb;
                let text = input.read(cx).value().to_string();
                if b.model_filter_input.as_ref() == Some(&input) {
                    b.model_filter = text;
                } else if b.prompt_input.as_ref() == Some(&input) {
                    b.prompt_draft = text;
                    b.egress_preview = None;
                } else if b.schema_input.as_ref() == Some(&input) {
                    b.schema_draft = text;
                    b.playground_validation = None;
                }
                cx.notify();
            })
            .detach();
        }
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
        let b = &self.local.pearl_wb;
        let parse = |field| parse_usd_micros(&read_opt_input(field, cx));
        let amounts = || {
            Ok::<_, String>([
                parse(&b.daily_cap_input)?,
                parse(&b.session_cap_input)?,
                parse(&b.per_req_cap_input)?,
            ])
        };
        let [daily, session, per] = match amounts() {
            Ok(v) => v,
            Err(e) => {
                self.local.pearl_wb.caps_error = Some(e);
                return cx.notify();
            }
        };
        let limit = b.concurrency_draft.clamp(1, 16);
        if self.mutate_pearl_profile_and_sync(
            "Unlock Cloak.",
            "Could not save caps",
            |p| {
                p.daily_spend_cap_micro_usd = daily;
                p.session_spend_cap_micro_usd = session;
                p.per_request_cap_micro_usd = per;
                p.max_concurrency = limit;
                "Pearl caps saved.".into()
            },
            cx,
        ) {
            self.edit_caps(cx);
        }
    }

    fn select_pearl_model(&mut self, model_id: String, cx: &mut Cx) {
        self.mutate_pearl_profile_and_sync(
            "Unlock Cloak.",
            "Could not select model",
            |p| {
                p.selected_model_id = Some(model_id);
                "Pearl model selected.".into()
            },
            cx,
        );
    }

    fn wire_pearl_tool(&mut self, id: &'static str, wire: bool, cx: &mut Cx) {
        let Some(dir) = self.unlocked_data_dir("Unlock Cloak to change apps.", cx) else {
            return;
        };
        let port = self.pearl_door_port(cx);
        let b = &mut self.local.pearl_wb;
        if b.wire_slot.busy {
            return;
        }
        b.wire_slot.cancel();
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.pearl_wb.wire_slot.abort,
            |v, cx| v.work_guard(v.local.pearl_wb.wire_slot.gen_id, false, cx),
            move |cancel| {
                let home =
                    cloak_core::storage::user_home_dir().ok_or("Home folder unavailable.")?;
                if cancel.load(Ordering::Acquire) {
                    return Err("Cancelled.".into());
                }
                WorkspaceWindow::wire_coding_tool_for_door(id, wire, port, &home, &dir)
            },
            |v, result, cx| {
                v.local.pearl_wb.wire_slot.finish();
                v.local.pearl_wb.wiring_tool_id = None;
                v.load_pearl_state(cx);
                match result {
                    Some(Ok(msg)) => v.succeed(msg, cx),
                    Some(Err(e)) => v.fail(e, cx),
                    None => v.fail("Could not update the app. Refresh and retry.", cx),
                }
            },
        );
        self.local.pearl_wb.wire_slot.busy = started;
        self.local.pearl_wb.wiring_tool_id = started.then_some(id);
        if !started {
            return self.fail("Refresh Pearl and retry the app change.", cx);
        }
        cx.notify();
    }

    fn refresh_pearl_models(&mut self, cx: &mut Cx) {
        let Some(net) = self.pearl_network(cx) else {
            return;
        };
        let via = net.profile.via_tor;
        self.local.pearl_wb.catalog_slot.cancel();
        self.local.pearl_wb.catalog_slot.busy = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.local.pearl_wb.catalog_slot.abort, None),
            move |v, cx| v.work_guard(v.local.pearl_wb.catalog_slot.gen_id, via, cx),
            async move { net.catalog().await },
            |v, result, cx| {
                v.local.pearl_wb.catalog_slot.finish();
                v.load_pearl_state(cx);
                match result {
                    Ok(n) => v.succeed(format!("Refreshed {n} Pearl models."), cx),
                    Err(e) => v.fail(redacted_error(e), cx),
                }
            },
        );
        if !self.local.pearl_wb.catalog_slot.busy {
            return self.fail("Refresh Pearl and retry.", cx);
        }
        cx.notify();
    }

    fn pearl_network(&self, cx: &App) -> Option<Network> {
        let ro = self.local.pearl.loaded()?;
        let s = self.session.read(cx);
        let p = &ro.persisted.profile;
        if !available(ro, s) || self.active_tab != WorkTabId::Pearl {
            return None;
        }
        Some(Network {
            service: self.service.clone(),
            posture: WorkPosture::from_session(s),
            profile: p.clone(),
            resolver: TorSocksResolver::new(self.live_tor_proxy_uri(p.via_tor)),
        })
    }

    fn run_pearl(&mut self, cx: &mut Cx) {
        if self.local.pearl_wb.playground_slot.busy {
            self.local.pearl_wb.stop();
            return cx.notify();
        }
        let Some(net) = self.pearl_network(cx) else {
            return;
        };
        let via = net.profile.via_tor;
        let b = &mut self.local.pearl_wb;
        let (prompt, repair) = (b.prompt_draft.clone(), b.auto_repair_json);
        if prompt.trim().is_empty() || net.profile.selected_model_id.is_none() {
            return;
        }
        let schema = match b.output_mode_json.then(|| b.schema()).transpose() {
            Ok(v) => v,
            Err(e) => return self.fail(e.to_string(), cx),
        };
        b.playground_slot.cancel();
        let current = move |v: &Self, cx: &App| {
            v.work_guard(v.local.pearl_wb.playground_slot.gen_id, via, cx)
        };
        let Some(token) = current(self, cx) else {
            return;
        };
        let (tx, rx) = smol::channel::bounded::<Update>(64);
        let pending = rx.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.local.pearl_wb.playground_slot.abort, None),
            current,
            async move { net.play(prompt, schema, repair, tx).await },
            move |v, result, cx| {
                let b = &mut v.local.pearl_wb;
                b.playground_slot.finish();
                while let Ok(part) = pending.try_recv() {
                    b.apply(part)
                }
                b.playground_status = result.map_or_else(redacted_error, |()| "Complete".into());
                v.load_pearl_state(cx);
            },
        );
        if !started {
            return self.fail("Session changed. Refresh Pearl before running.", cx);
        }
        let b = &mut self.local.pearl_wb;
        b.playground_slot.busy = true;
        b.playground_repair_note = None;
        b.tool_queue.clear();
        b.apply(Update::Begin(false));
        b.playground_slot.task = Some(cx.spawn(async move |weak, cx| {
            while let Ok(part) = rx.recv().await {
                let _ = weak.update(cx, |v, cx| {
                    if current(v, cx) == Some(token)
                        && v.local.pearl_wb.playground_slot.busy
                        && v.service.snapshot().is_ok_and(|s| {
                            WorkPosture::from_snapshot(&s)
                                == WorkPosture::from_session(v.session.read(cx))
                        })
                    {
                        v.local.pearl_wb.apply(part);
                        cx.notify();
                    }
                });
            }
        }));
        cx.notify();
    }
}

fn available(ro: &PearlLocalReadout, s: &AppSession) -> bool {
    let p = &ro.persisted.profile;
    !s.locked
        && session_cloud_allowed(s)
        && ro.has_api_key
        && (!p.via_tor || s.tor_available)
        && p.resolved_base_url().is_ok()
}

#[derive(Debug)]
enum Update {
    Begin(bool),
    Started,
    Delta(String, String),
    Validated(SchemaValidationResult),
    Tool(PearlToolQueueItem),
}

impl PearlWorkbenchState {
    fn apply(&mut self, update: Update) {
        match update {
            Update::Started => self.playground_status = "Receiving…".into(),
            Update::Begin(repair) => {
                self.playground_output.clear();
                self.playground_reasoning.clear();
                self.playground_validation = None;
                self.playground_status = "Running…".into();
                if repair {
                    self.playground_repair_note = Some("One repair requested.".into())
                }
            }
            Update::Delta(text, reasoning) => {
                self.playground_output.push_str(&text);
                self.playground_reasoning.push_str(&reasoning);
            }
            Update::Validated(result) => self.playground_validation = Some(result),
            Update::Tool(item) => self.tool_queue.push(item),
        }
    }
}

struct Network {
    service: DesktopService,
    posture: WorkPosture,
    profile: PearlConnectionProfile,
    resolver: TorSocksResolver,
}

fn key(dir: &Path) -> Result<String> {
    open_existing_vault(dir)
        .map_err(anyhow::Error::msg)?
        .and_then(|store| store.provider_api_key("pearl").map(str::to_owned))
        .ok_or_else(|| anyhow!("Save a Pearl API key in Cloud."))
}

impl Network {
    fn check(&self) -> Result<()> {
        let live = self
            .service
            .snapshot()
            .map_err(|_| anyhow!("Session unavailable."))?;
        ensure!(
            WorkPosture::from_snapshot(&live) == self.posture && self.posture.is_online(),
            "Session changed. Refresh Pearl."
        );
        Ok(())
    }

    fn settings(&self, dir: &Path) -> Result<PearlPersistedState> {
        let state = read_bounded_json::<PearlPersistedState>(&pearl_state_path(dir), 4_194_304)
            .map_err(|e| anyhow!("Could not read Pearl settings: {e}"))?
            .unwrap_or_default();
        ensure!(
            state.profile == self.profile,
            "Pearl settings changed. Refresh local settings."
        );
        Ok(state)
    }

    async fn catalog(&self) -> Result<usize> {
        let p = &self.profile;
        let dir = self.service.data_dir();
        self.check()?;
        let base = p.resolved_base_url()?;
        let url = validate_pearl_endpoint_for_residency(p, &format!("{base}/models"))?.parse()?;
        let opts = self.options(15);
        let client = self
            .resolver
            .build_pinned_http_client_for_url(&url, opts, anyhow::Error::msg, anyhow::Error::msg)
            .await?;
        self.check()?;
        self.settings(&dir)?;
        let api_key = key(&dir)?;
        let fp = key_fingerprint_prefix(&api_key);
        let req = client
            .get(url.clone())
            .timeout(opts.timeout)
            .bearer_auth(api_key);
        let (code, bytes) =
            send_bounded_http!(req, 4_194_304, "Pearl catalog").map_err(anyhow::Error::msg)?;
        if !(200..300).contains(&code) {
            return Err(
                map_http_status_error(code, &bytes[..bytes.len().min(8192)], None, None).into(),
            );
        }
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("Missing host."))?
            .to_owned();
        let snap = parse_models_response(&bytes, p.residency, host, fp.clone(), Utc::now())?;
        let n = snap.models.len();
        let live = key_fingerprint_prefix(&key(&dir)?);
        self.check()?;
        let result = commit_pearl_catalog_if_matching(
            &dir,
            p.residency,
            p.custom_base_url.as_deref(),
            &fp,
            Some(&live),
            snap,
        )?;
        ensure!(
            result.committed,
            "Pearl settings changed. Refresh models again."
        );
        Ok(n)
    }

    fn options(&self, secs: u64) -> PinnedHttpClientOptions<'static> {
        PinnedHttpClientOptions {
            via_tor: self.profile.via_tor,
            allow_explicit_loopback: false,
            timeout: Duration::from_secs(secs),
            user_agent: Some("Regents-Cloak-Desktop/1.0"),
            missing_tor_msg: "Start Tor before using Pearl.",
        }
    }

    async fn play(
        &self,
        mut prompt: String,
        schema: Option<Value>,
        repair: bool,
        tx: smol::channel::Sender<Update>,
    ) -> Result<()> {
        for attempt in 0..=1 {
            let output = self
                .turn(&prompt, schema.is_some(), attempt == 1, &tx)
                .await?;
            let Some(schema) = &schema else { break };
            let validation = validate(&output, schema);
            let retry = !validation.valid && repair && attempt == 0;
            tx.send(Update::Validated(validation)).await?;
            if !retry {
                break;
            }
            ensure!(
                output.len() <= 32_768,
                "The response is too long to repair."
            );
            prompt =
                format!("Repair the JSON below to match {schema}. Return only JSON.\n{output}");
        }
        Ok(())
    }

    async fn turn(
        &self,
        prompt: &str,
        json: bool,
        repair: bool,
        tx: &smol::channel::Sender<Update>,
    ) -> Result<String> {
        let p = &self.profile;
        let model = p
            .selected_model_id
            .as_deref()
            .ok_or_else(|| anyhow!("Select a model."))?;
        let dir = self.service.data_dir();
        let url = validate_pearl_endpoint_for_residency(
            p,
            &format!("{}/chat/completions", p.resolved_base_url()?),
        )?
        .parse()?;
        let msg = json!({"role":"user","content":prompt});
        let mut body = build_cache_stable_chat_request(model, None, &[msg], &[], true);
        body["max_tokens"] = json!(512);
        if json {
            body["response_format"] = json!({"type":"json_object"});
        }
        let mut map = RedactionMap::default();
        let protected = PrivacyShield::protect_request_json(
            &serde_json::to_vec(&body)?,
            &mut map,
            &PrivacyShieldPolicy::default(),
        )?;
        self.check()?;
        let client = self
            .resolver
            .build_pinned_http_client_for_url(
                &url,
                self.options(180),
                anyhow::Error::msg,
                anyhow::Error::msg,
            )
            .await?;
        let host = url.host_str().ok_or_else(|| anyhow!("Missing host."))?;
        let state = self.settings(&dir)?;
        let api_key = key(&dir)?;
        let fp = key_fingerprint_prefix(&api_key);
        ensure!(
            state
                .cached_catalog
                .as_ref()
                .is_some_and(|c| c.residency == p.residency
                    && c.endpoint_origin == host
                    && c.key_fingerprint_prefix == fp),
            "Refresh models for the current Pearl settings."
        );
        let prompt_tokens = u64::try_from(protected.data.len().div_ceil(4))?;
        let estimate =
            estimate_pearl_turn_micro_usd(&state, model, prompt_tokens, 512).unwrap_or(50_000);
        let request = client
            .post(url.clone())
            .bearer_auth(api_key)
            .header("Content-Type", "application/json")
            .body(protected.data);
        self.check()?;
        let mut guard = PearlReservationGuard::reserve(&dir, estimate)?;
        guard.set_privacy_masked_count(u32::try_from(protected.masked_count).unwrap_or(u32::MAX));
        let receipt = PearlUsageReceipt::new_redacted(
            p,
            PearlReceiptInput {
                endpoint_host: host,
                model_id: model,
                status: "stopped",
                partial_stream: true,
                client_stopped: true,
                raw_summary: "Pearl playground",
                ..Default::default()
            },
        );
        guard.mark_sent();
        let mut sent = Sent {
            guard,
            receipt: Some(receipt),
        };
        let mut stream = Stream::default();
        let outcome: Result<()> = async {
            let mut response = request.send().await?;
            if !response.status().is_success() {
                let status = response.status().as_u16();
                let mut err_body = Vec::new();
                while let Ok(Some(chunk)) = response.chunk().await {
                    let take = chunk.len().min(8192 - err_body.len());
                    err_body.extend_from_slice(&chunk[..take]);
                    if err_body.len() >= 8192 {
                        break;
                    }
                }
                let error = map_http_status_error(status, &err_body, None, Some(model));
                if error.is_definite_pre_charge() {
                    sent.receipt = None;
                    sent.guard.release_pre_charge()?;
                }
                return Err(error.into());
            }
            if repair {
                tx.send(Update::Begin(true)).await?;
            }
            tx.send(Update::Started).await?;
            let mut text = StreamingUnscrubber::new(map.clone());
            let mut reasoning = StreamingUnscrubber::new(map);
            let mut line = Vec::new();
            let mut size: usize = 0;
            while let Some(bytes) = response.chunk().await? {
                size = size.saturating_add(bytes.len());
                ensure!(size <= 4_194_304, "Pearl response too large.");
                for &byte in &bytes[..] {
                    if byte != b'\n' {
                        line.push(byte);
                        continue;
                    }
                    if let Some(data) = std::str::from_utf8(&line)?.trim().strip_prefix("data:") {
                        if data.trim() == "[DONE]" {
                            let tail = text.finish();
                            stream.output += &tail;
                            tx.send(Update::Delta(tail, reasoning.finish())).await?;
                            return Ok(());
                        }
                        let v: Value = serde_json::from_str(data)?;
                        if let Some(r) = sent.receipt.as_mut()
                            && r.upstream_request_id.is_none()
                            && let Some(id) = v["id"].as_str().filter(|s| s.len() <= 256)
                        {
                            r.upstream_request_id = Some(redacted_error(id));
                        }
                        if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                            let code = e["code"].as_str().unwrap_or_default();
                            if !stream.emitted && stream.calls.is_empty() && pre_charge(code) {
                                sent.receipt = None;
                                sent.guard.release_pre_charge()?;
                            }
                            return Err(anyhow!(
                                "Pearl stream error. {}",
                                redacted_error(
                                    e["message"]
                                        .as_str()
                                        .unwrap_or("Check your settings and retry.")
                                )
                            ));
                        }
                        let (answer, thought) = stream.ingest(v, &mut text, &mut reasoning)?;
                        tx.send(Update::Delta(answer, thought)).await?;
                    }
                    line.clear();
                }
            }
            Err(anyhow!("Pearl stopped before completing the response."))
        }
        .await;
        if let Some(mut receipt) = sent.receipt.take() {
            receipt.client_stopped = false;
            receipt.partial_stream = outcome.is_err();
            receipt.status = pick(outcome.is_ok(), "completed", "failed").into();
            if let Some(u) = &stream.usage {
                receipt.prompt_tokens = u.prompt_tokens;
                receipt.completion_tokens = u.completion_tokens;
                receipt.cached_prompt_tokens = u.cached_prompt_tokens;
                receipt.reasoning_tokens = u.reasoning_tokens;
                receipt.estimated_micro_usd = u
                    .prompt_tokens
                    .zip(u.completion_tokens)
                    .and_then(|(i, o)| estimate_pearl_turn_micro_usd(&state, model, i, o));
            }
            sent.guard.settle_with_receipt(receipt)?;
        }
        outcome?;
        for (_, (id, name, args)) in stream.calls {
            let gate = canonicalize_and_gate_tool_call(&name, &args, None);
            let item = PearlToolQueueItem {
                id: redacted_error(id),
                name: redacted_error(name),
                canonical_args: gate.canonical_args_json.clone(),
                gate,
                decision: None,
            };
            tx.send(Update::Tool(item)).await?;
        }
        Ok(stream.output)
    }
}

fn pre_charge(code: &str) -> bool {
    matches!(
        code,
        "pearl_not_configured"
            | "pearl_unauthorized"
            | "pearl_credit_exhausted"
            | "pearl_residency_mismatch"
            | "pearl_profile_blocked"
            | "pearl_model_not_found"
            | "pearl_bad_request"
            | "pearl_rate_limited"
            | "pearl_spend_cap_exceeded"
            | "pearl_concurrency_limit"
            | "pearl_tor_required"
            | "pearl_redirect_refused"
            | "pearl_schema_invalid"
            | "pearl_unsupported_control"
            | "network_gate_blocked"
    )
}

// An aborted future still leaves a redacted receipt for a request that may have been billed.
struct Sent {
    guard: PearlReservationGuard,
    receipt: Option<PearlUsageReceipt>,
}
impl Drop for Sent {
    fn drop(&mut self) {
        if let Some(receipt) = self.receipt.take() {
            let _ = self.guard.settle_with_receipt(receipt);
        }
    }
}

#[derive(Default)]
struct Stream {
    output: String,
    emitted: bool,
    usage: Option<NormalizedTokenUsage>,
    calls: BTreeMap<u64, (String, String, String)>,
}

impl Stream {
    fn ingest(
        &mut self,
        v: Value,
        text: &mut StreamingUnscrubber,
        reasoning: &mut StreamingUnscrubber,
    ) -> Result<(String, String)> {
        if let Some(usage) = NormalizedTokenUsage::from_usage_value(&v["usage"]) {
            self.usage = Some(usage)
        }
        let d = &v["choices"][0]["delta"];
        let content = d["content"].as_str().unwrap_or_default();
        let answer = text.push(content);
        self.output += &answer;
        let raw = d["reasoning_content"]
            .as_str()
            .or_else(|| d["reasoning"].as_str())
            .unwrap_or_default();
        let thought = reasoning.push(raw);
        self.emitted |= !content.is_empty() || !raw.is_empty() || self.usage.is_some();
        for call in d["tool_calls"].as_array().into_iter().flatten() {
            let index = call["index"]
                .as_u64()
                .ok_or_else(|| anyhow!("Missing tool index."))?;
            ensure!(index < 128, "Too many tool calls.");
            let (id, name, args) = self.calls.entry(index).or_default();
            *id += call["id"].as_str().unwrap_or_default();
            *name += call["function"]["name"].as_str().unwrap_or_default();
            *args += call["function"]["arguments"].as_str().unwrap_or_default();
        }
        Ok((answer, thought))
    }
}

impl WorkWorkbenchView {
    pub(super) fn render_pearl_workbench(&self, s: &AppSession, cx: &mut Cx) -> Div {
        if s.locked {
            return col().child(padded_quiet("Unlock Cloak to use Pearl.", cx));
        }
        if self.break_ui_mode(cx) != cloak_ui_kit::BreakUiMode::Normal {
            return col().child(padded_quiet("Return to normal mode to use Pearl.", cx));
        }
        let Some(ro) = self.local.pearl.loaded() else {
            let note = self
                .local
                .pearl
                .error()
                .unwrap_or("Load local spend, settings and connected apps.");
            return col()
                .child(padded_quiet(note.to_owned(), cx))
                .child(v_ghost(
                    "pearl-load-btn",
                    "Load Pearl",
                    Self::load_pearl_state,
                    cx,
                ));
        };
        let (b, p) = (&self.local.pearl_wb, &ro.persisted.profile);
        let live = available(ro, s);
        let selected = p.selected_model_id.clone().unwrap_or_default();
        let chat = |id: String, label: &'static str, model: String| {
            btn(
                id,
                label,
                Ghost,
                !live || model.is_empty(),
                cx.listener(move |v, _, w, cx| {
                    if !v
                        .local
                        .pearl
                        .loaded()
                        .is_some_and(|r| available(r, v.session.read(cx)))
                    {
                        return;
                    }
                    v.service.workspace_start_new_chat_for_route_with_id(
                        "pearl",
                        Some(&format!("pearl:{model}")),
                        &model,
                        None,
                    );
                    let _ = v
                        .workspace
                        .update(cx, |ws, cx| ws.select_sphere(CloakSphere::Chat, w, cx));
                }),
            )
        };
        let mut bar = wrap_bar().child(chat("pearl-chat".into(), "Open in Chat", selected.clone()));
        let filter = b.model_filter.to_lowercase();
        let mut models = ro
            .persisted
            .cached_catalog
            .iter()
            .flat_map(|c| &c.models)
            .filter(|m| m.id.to_lowercase().contains(&filter))
            .collect::<Vec<_>>();
        models.sort_by_key(|m| m.id != selected);
        let count = models.len();
        let mut rows = Vec::new();
        for (i, m) in models.iter().take(16).enumerate() {
            let active = m.id == selected;
            let model = m.id.clone();
            let choose = cx.listener(move |v, _, _, cx| v.select_pearl_model(model.clone(), cx));
            let button = btn(
                format!("pearl-select-{i}"),
                pick(active, "Selected", "Select"),
                Ghost,
                active,
                choose,
            );
            use PearlCapability::*;
            let caps = [
                (Tools, "Tools"),
                (StructuredJson, "JSON"),
                (Vision, "Vision"),
                (Reasoning, "Reasoning"),
            ];
            let chips = caps
                .into_iter()
                .filter(|(c, _)| m.capabilities.contains(c))
                .map(|(_, name)| status_pill(name, NoticeTone::Neutral, cx));
            let actions = wrap_bar().children(chips).child(button).child(chat(
                format!("pearl-chat-{i}"),
                "Chat",
                m.id.clone(),
            ));
            rows.push(row_sub(m.id.clone(), model_detail(m), actions, cx));
        }
        let busy = b.catalog_slot.busy;
        let label = pick(busy, "Refreshing…", "Refresh Models");
        bar = bar.child(v_primary(
            "pearl-refresh",
            label,
            busy || !live,
            Self::refresh_pearl_models,
            cx,
        ));
        let apps = CloakDestination::Apps {
            sub: AppsSubRoute::AppsAndRules,
        };
        let cloud = CloakDestination::Cloud {
            sub: CloudSubRoute::Pearl,
        };
        for (label, dest) in [("Connected Apps", apps), ("Cloud → Pearl", cloud)] {
            let open = cx.listener(move |v, _, w, cx| {
                let _ = v
                    .workspace
                    .update(cx, |ws, cx| ws.navigate_destination(dest.clone(), w, cx));
            });
            bar = bar.child(btn(label, label, Ghost, false, open));
        }
        let top = pick(b.confirm_top_up, "Open Pearl Dashboard", "Top Up Credits");
        bar = bar.child(v_btn(
            "pearl-top",
            top,
            Ghost,
            !session_links_allowed(s),
            |v, cx| {
                if !session_links_allowed(v.session.read(cx)) {
                    return;
                }
                let b = &mut v.local.pearl_wb;
                b.confirm_top_up = !b.confirm_top_up;
                if !b.confirm_top_up {
                    cx.open_url(PEARL_DASHBOARD_URL);
                }
                cx.notify();
            },
            cx,
        ));
        if b.confirm_top_up {
            bar = bar.child(PEARL_DASHBOARD_URL).child(v_ghost(
                "cancel-top",
                "Cancel",
                |v, cx| {
                    v.local.pearl_wb.confirm_top_up = false;
                    cx.notify();
                },
                cx,
            ));
        }
        let mut view = col().child(bar);
        let capped = self.is_pearl_cap_reached();
        let (tone, hint) = if !session_cloud_allowed(s) {
            (
                NoticeTone::SecurityOrange,
                "Live requests need an online Private Cloud session.",
            )
        } else if !ro.has_api_key {
            (
                NoticeTone::SecurityOrange,
                "Save an API key in Cloud → Pearl.",
            )
        } else if p.via_tor && !s.tor_available {
            (NoticeTone::SecurityOrange, "Start Tor to use this route.")
        } else if p.resolved_base_url().is_err() {
            (
                NoticeTone::SecurityOrange,
                "Save a valid endpoint in Cloud → Pearl.",
            )
        } else if capped {
            (NoticeTone::ErrorRed, "Pearl spending has reached a cap.")
        } else if selected.is_empty() {
            (
                NoticeTone::Neutral,
                "Refresh models and select one to chat or run a prompt.",
            )
        } else {
            (NoticeTone::InfoBlue, ro.readiness_summary.as_str())
        };
        let detail =
            (!ro.readiness_next_step.is_empty()).then(|| ro.readiness_next_step.clone().into());
        view = view.child(notice_banner(tone, hint.to_owned(), detail, cx));
        let shown = format!("Showing {} of {count}", rows.len());
        view.child(self.pearl_settings(ro, cx))
            .child(section_heading_xs("Models"))
            .children(b.model_filter_input.iter().map(Input::new))
            .child(padded_quiet(shown, cx))
            .child(grouped_rows("pearl-models", rows, cx))
            .child(self.playground(!live || selected.is_empty() || capped, cx))
            .child(section_heading_xs("Coding agents"))
            .child(self.pearl_agents(ro, cx))
    }

    fn pearl_agents(&self, ro: &PearlLocalReadout, cx: &mut Cx) -> impl IntoElement {
        let b = &self.local.pearl_wb;
        let rows = PEARL_CODING_AGENTS.iter().map(|&(id, name, detail)| {
            let Some(tool) = ro.detected_tools.iter().find(|t| t.id == id) else {
                return kv_sub(name, detail, "Not detected", cx);
            };
            let wire = !tool.wired;
            let status = pick(wire, "Installed", "Wired");
            let label = pick(
                b.wiring_tool_id == Some(id),
                "Updating…",
                pick(wire, "Wire", "Unwire"),
            );
            let click = cx.listener(move |v, _, _, cx| v.wire_pearl_tool(id, wire, cx));
            let button = btn(format!("pearl-{id}"), label, Ghost, b.wire_slot.busy, click);
            row_sub(name, format!("{status} · {}", tool.path), button, cx)
        });
        grouped_rows("pearl-agents-group", rows, cx)
    }

    fn pearl_settings(&self, ro: &PearlLocalReadout, cx: &mut Cx) -> Div {
        use PearlResidency::*;
        let (b, p) = (&self.local.pearl_wb, &ro.persisted.profile);
        let options = [Global, EnterpriseEu, EnterpriseCustom].map(|r| (r, r.label()));
        let res = choice_set(
            "pearl-res",
            &options,
            p.residency,
            Self::set_pearl_residency,
            cx,
        );
        let tor = pick(p.via_tor, "Route via Tor", "Direct HTTPS");
        let mut bar = wrap_bar()
            .child(res)
            .child(v_toggle(
                "pearl-tor",
                tor,
                p.via_tor,
                Self::toggle_pearl_via_tor,
                cx,
            ))
            .child(v_ghost(
                "pearl-local",
                "Refresh Local",
                Self::load_pearl_state,
                cx,
            ));
        let tel = summarize_pearl_telemetry(&ro.persisted);
        let cap = |n| {
            if n == 0 {
                "No cap".to_owned()
            } else {
                format!("Cap {}", usd(n))
            }
        };
        let metrics = [
            (
                "Today (UTC)",
                usd(ro.spend.effective_today_micro_usd),
                cap(p.daily_spend_cap_micro_usd),
            ),
            (
                "Session",
                usd(ro.spend.session_effective_micro_usd),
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
        let empty = tel.total_receipt_count == 0;
        let zero = ro.spend.session_settled_micro_usd == 0;
        bar = bar
            .child(v_btn(
                "pearl-reset",
                "Reset Session",
                Ghost,
                zero,
                Self::reset_pearl_session_spend,
                cx,
            ))
            .child(v_btn(
                "pearl-clear",
                "Clear UI Receipts (Keeps Spend)",
                Ghost,
                empty,
                Self::clear_pearl_ui_receipts,
                cx,
            ));
        #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
        {
            let record = |v: &mut Self, cx: &mut Cx| v.record_pearl_preview_usage(250_000, cx);
            bar = bar.child(v_ghost("pearl-add", "+$0.25 Durable Receipt", record, cx));
        }
        let edit = v_ghost(
            "pearl-edit",
            pick(b.caps_editing, "Cancel", "Edit Caps"),
            Self::edit_caps,
            cx,
        );
        let endpoint = p.resolved_base_url().unwrap_or_else(|e| e.to_string());
        let mut body = col()
            .child(metrics_rows(metrics, cx))
            .child(bar.child(edit))
            .child(selectable_mono("pearl-endpoint", endpoint, cx));
        if b.caps_editing {
            for (label, field) in [
                ("Daily USD", &b.daily_cap_input),
                ("Session USD", &b.session_cap_input),
                ("Per request USD", &b.per_req_cap_input),
            ] {
                body = body
                    .child(section_heading_xs(label))
                    .children(field.iter().map(Input::new));
            }
            let n = b.concurrency_draft;
            let mut controls = wrap_bar().child(format!("Concurrent requests · {n}"));
            for (label, next) in [("−", n.saturating_sub(1)), ("+", n.saturating_add(1))] {
                controls = controls.child(v_btn(
                    label,
                    label,
                    Ghost,
                    !(1..=16).contains(&next),
                    move |v, cx| {
                        v.local.pearl_wb.concurrency_draft = next;
                        cx.notify();
                    },
                    cx,
                ));
            }
            body = body
                .child(padded_quiet("Set a USD cap to 0 to turn it off.", cx))
                .child(controls.child(v_primary(
                    "save-caps",
                    "Save Caps",
                    false,
                    Self::save_pearl_caps,
                    cx,
                )))
                .children(
                    b.caps_error
                        .clone()
                        .map(|e| notice_banner(NoticeTone::ErrorRed, e, None, cx)),
                );
        }
        body
    }

    fn playground(&self, disabled: bool, cx: &mut Cx) -> Div {
        let b = &self.local.pearl_wb;
        let busy = b.playground_slot.busy;
        let mut body = col().child(
            v_toggle(
                "pearl-play",
                "Playground",
                b.playground_open,
                |v, cx| {
                    let b = &mut v.local.pearl_wb;
                    b.playground_open = !b.playground_open;
                    cx.notify();
                },
                cx,
            )
            .disabled(busy),
        );
        if !b.playground_open {
            return body;
        }
        let modes = [(false, "Plain Text"), (true, "Validated JSON")];
        let mut modes = choice_set(
            "pearl-mode",
            &modes,
            b.output_mode_json,
            |v: &mut Self, json, cx| {
                if v.local.pearl_wb.playground_slot.busy {
                    return;
                }
                v.local.pearl_wb.output_mode_json = json;
                cx.notify();
            },
            cx,
        );
        if b.output_mode_json {
            modes = modes.child(
                v_toggle(
                    "pearl-repair",
                    "Allow one paid repair",
                    b.auto_repair_json,
                    |v, cx| {
                        let b = &mut v.local.pearl_wb;
                        b.auto_repair_json = !b.auto_repair_json;
                        cx.notify();
                    },
                    cx,
                )
                .disabled(busy),
            );
        }
        if b.output_mode_json && b.auto_repair_json {
            body = body.child(padded_quiet(
                "A repair sends the schema and previous answer to Pearl and can use credits.",
                cx,
            ));
        }
        let entry = |field: &Entity<InputState>| Input::new(field).disabled(busy);
        body = body
            .child(modes)
            .child(section_heading_xs("Prompt"))
            .children(b.prompt_input.iter().map(entry))
            .child(section_heading_xs("JSON schema"))
            .children(b.schema_input.iter().map(entry));
        let empty = b.prompt_draft.trim().is_empty();
        let preview = v_btn(
            "pearl-preview",
            "Preview Egress ($0)",
            Ghost,
            empty || busy,
            |v, cx| {
                let Some(ro) = v.local.pearl.loaded() else {
                    return;
                };
                let b = &mut v.local.pearl_wb;
                let id = ro.persisted.profile.selected_model_id.as_deref();
                b.egress_preview = Some(preview_pearl_egress(
                    &ro.persisted,
                    id,
                    "",
                    &b.prompt_draft,
                    &PrivacyShieldPolicy::default(),
                ));
                cx.notify();
            },
            cx,
        );
        let check = v_btn(
            "pearl-validate",
            "Validate JSON (Local)",
            Ghost,
            busy,
            |v, cx| {
                let b = &mut v.local.pearl_wb;
                let sample = b.playground_output.is_empty();
                let text = pick(sample, SAMPLE, &b.playground_output);
                match b.schema() {
                    Ok(schema) => {
                        b.playground_validation = Some(validate(text, &schema));
                        b.playground_status =
                            pick(sample, "Checked sample locally", "Checked output locally").into();
                        cx.notify();
                    }
                    Err(e) => v.fail(e.to_string(), cx),
                }
            },
            cx,
        );
        let bad_schema = b.output_mode_json && b.schema().is_err();
        let block = !busy
            && (disabled
                || empty
                || bad_schema
                || b.egress_preview.as_ref().is_some_and(|p| !p.allowed));
        let run = v_primary(
            "pearl-run",
            pick(busy, "Stop", "Run"),
            block,
            Self::run_pearl,
            cx,
        );
        body = body.child(wrap_bar().child(preview).child(check).child(run));
        if bad_schema {
            body = body.child(padded_quiet("Enter a valid JSON object schema.", cx))
        }
        if let Some(p) = &b.egress_preview {
            let cost = p
                .estimated_micro_usd
                .map(usd)
                .unwrap_or_else(|| "Price unavailable".into());
            let detail = format!(
                "{} masked · ~{} prompt tokens · {cost} vs Local AI $0.00 · {} · {}",
                p.masked_pii_count, p.estimated_prompt_tokens, p.residency_host, p.transport_label
            );
            let text = if p.allowed {
                p.preview_prompt.clone()
            } else {
                format!("Blocked — {}", p.blocked_secrets.join(", "))
            };
            body = body.child(padded_quiet(detail, cx)).child(selectable_text(
                "pearl-preview-text",
                text,
                cx,
            ));
        }
        for (label, text) in [
            ("Status", Some(&b.playground_status)),
            ("Repair", b.playground_repair_note.as_ref()),
            ("Reasoning", Some(&b.playground_reasoning)),
            ("Output", Some(&b.playground_output)),
        ] {
            if let Some(text) = text.filter(|s| !s.is_empty()) {
                body = body.child(section_heading_xs(label)).child(selectable_text(
                    label,
                    text.clone(),
                    cx,
                ));
            }
        }
        if let Some(result) = &b.playground_validation {
            let note = result.errors.first().map_or_else(
                || "Valid JSON".into(),
                |e| format!("{} · {}", e.path, e.message),
            );
            body = body.child(selectable_text("pearl-validation", note, cx));
        }
        if !b.tool_queue.is_empty() {
            body = body.child(section_heading_xs(
                "Tool requests · Decisions only. Nothing runs.",
            ));
        }
        for (i, item) in b.tool_queue.iter().enumerate() {
            let mut row = wrap_bar().child(format!(
                "{} · {} · {}",
                item.name,
                item.id,
                tool_risk_label(&item.gate.risk_tier)
            ));
            if let ToolApprovalDecision::Blocked { reason } = &item.gate.decision {
                row = row.child(reason.clone());
            } else if let Some(approved) = item.decision {
                row = row.child(pick(approved, "Approved", "Denied"));
            } else {
                let generation = b.playground_slot.gen_id;
                for (label, decision) in [("Approve", true), ("Deny", false)] {
                    let id = format!("pearl-{label}-{i}");
                    row = row.child(v_btn(
                        id,
                        label,
                        Ghost,
                        busy,
                        move |v, cx| {
                            let b = &mut v.local.pearl_wb;
                            if generation == b.playground_slot.gen_id
                                && let Some(t) = b.tool_queue.get_mut(i)
                                && t.decision.is_none()
                            {
                                t.decision = Some(decision);
                                cx.notify();
                            }
                        },
                        cx,
                    ));
                }
            }
            body = body.child(row).child(selectable_mono(
                format!("pearl-args-{i}"),
                item.canonical_args.clone(),
                cx,
            ));
        }
        body
    }
}

fn tool_risk_label(tier: &ToolRiskTier) -> &'static str {
    match tier {
        ToolRiskTier::ReadOnly => "Read-only",
        ToolRiskTier::Mutating => "Mutating",
        ToolRiskTier::HighRisk => "High-risk",
        ToolRiskTier::SecretBearing => "Secret-bearing",
    }
}

fn model_detail(m: &PearlModelRecord) -> String {
    let valid_price = |n: Option<f64>| n.filter(|v| v.is_finite() && *v >= 0.0);
    let price = |n: Option<f64>| n.map_or_else(|| "—".into(), |v| format!("${v:.2}"));
    let input = valid_price(m.input_usd_per_mtok);
    let mut parts = vec![format!(
        "{} in / {} out per 1M",
        price(input),
        price(valid_price(m.output_usd_per_mtok))
    )];
    if let Some(cached) = valid_price(m.cached_input_usd_per_mtok) {
        parts.push(format!("${cached:.2} cached"));
        if let Some(full) = input.filter(|&full| full > cached && full > 0.0) {
            parts.push(format!("{:.0}% savings", (1.0 - cached / full) * 100.0));
        }
    }
    parts.join(" · ")
}
