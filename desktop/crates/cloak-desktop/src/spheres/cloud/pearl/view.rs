//! The four sections that share the existing Pearl connection editor.
use super::*;
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use cloak_core::PrivacyShieldPolicy;
use cloak_pack_work_markets::pearl::{PEARL_SAMPLE_JSON, model_detail, validate_json_text};
use cloak_platform::chrome::AppsSubRoute;
use cloak_ui_kit::{
    ActionBar, Btn, EmptyState, FormPageBuilder as Fpb, MetricStrip, NoticeTone as NT, Row,
    StatusPill, UiSurface as Ui,
};
use gpui_kit::component::{Disableable as _, input::Input};

fn selectable(p: Fpb, id: &str, t: &str, v: String, m: bool, cx: &App) -> Fpb {
    p.selectable(id.to_owned(), t.to_owned(), v, m, div(), cx)
}

impl WorkspaceWindow {
    pub(in crate::spheres::cloud) fn render_pearl_workbench(
        &self,
        section: CloudSubRoute,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let b = &self.pearl_ui;
        let root = Ui::col()
            .id("cloud-pearl-panel")
            .gap_3()
            .children(b.notices.render(None, cx));
        let Some(ro) = &b.local else {
            return root.child(Btn::ghost(
                "pearl-load-btn",
                "Reload Pearl",
                cx.listener(|v, _, _, cx| v.load_pearl_state(cx)),
            ));
        };
        let s = self.session.read(cx);
        let p = &ro.persisted.profile;
        let live = available(ro, s);
        let sel_id = p.selected_model_id.clone().unwrap_or_default();
        let mut page = Fpb::new("pearl-wb");
        if matches!(
            section,
            CloudSubRoute::PearlModels | CloudSubRoute::PearlPlayground
        ) {
            let (tone, hint) = if !SessionPosture::from_session(s).is_online() {
                (
                    NT::Neutral,
                    "You can browse saved models and validate JSON offline.",
                )
            } else if ro.capped() {
                (
                    NT::ErrorRed,
                    "Spending limit reached. Check Spending & receipts.",
                )
            } else if !ro.has_api_key {
                (
                    NT::SecurityOrange,
                    "Save a Pearl API key in Connection to make live requests.",
                )
            } else if p.via_tor && !s.tor_available {
                (NT::SecurityOrange, "Start Tor to use this route.")
            } else if p.resolved_base_url().is_err() {
                (
                    NT::SecurityOrange,
                    "Save a valid HTTPS endpoint in Connection.",
                )
            } else if sel_id.is_empty() {
                (
                    NT::Neutral,
                    "Refresh the catalog in Models and select a model.",
                )
            } else {
                (NT::InfoBlue, ro.readiness_summary.as_str())
            };
            let detail = (!ro.readiness_next_step.is_empty() && ro.has_api_key && !ro.capped())
                .then(|| ro.readiness_next_step.clone().into());
            page = page.banner(tone, hint.to_owned(), detail, cx);
        }
        let page = match section {
            CloudSubRoute::PearlSpending => {
                let page = self.pearl_settings(page, ro, cx);
                self.pearl_receipts(page, ro, cx)
            }
            CloudSubRoute::PearlAgents => {
                let apps = Btn::ghost(
                    "pearl-connected-apps",
                    "Connected Apps",
                    cx.listener(|v, _, w, cx| {
                        v.navigate_destination(
                            CloakDestination::Apps {
                                sub: AppsSubRoute::AppsAndRules,
                            },
                            w,
                            cx,
                        );
                    }),
                );
                let refresh = Btn::ghost(
                    "pearl-scan",
                    "Refresh",
                    cx.listener(|v, _, _, cx| v.load_pearl_state(cx)),
                );
                let bar = ActionBar::new("pearl-agent-actions")
                    .leading(apps)
                    .secondary(refresh);
                self.pearl_agents(page.action_bar(bar, cx), ro, cx)
            }
            CloudSubRoute::PearlPlayground => {
                let name = if sel_id.is_empty() {
                    "Choose a model in Models".into()
                } else {
                    sel_id.clone()
                };
                let page = page.kv("Model", "", name, cx);
                self.pearl_playground(page, !live || sel_id.is_empty() || ro.capped(), cx)
            }
            _ => self.pearl_models(page, ro, live, sel_id, cx),
        };
        root.child(page.finish(cx))
    }

    fn pearl_models(
        &self,
        page: Fpb,
        ro: &PearlLocalReadout,
        live: bool,
        sel_id: String,
        cx: &Cx,
    ) -> Fpb {
        let b = &self.pearl_ui;
        let chat = |id: String, l: &'static str, m: String| {
            let dis = !live || m.is_empty();
            Btn::of(
                id,
                l,
                Btn::Ghost,
                dis,
                cx.listener(move |v, _, w, cx| {
                    if v.pearl_ui
                        .local
                        .as_ref()
                        .is_some_and(|r| available(r, v.session.read(cx)))
                    {
                        v.service.workspace_start_new_chat_for_route_with_id(
                            "pearl",
                            Some(&format!("pearl:{m}")),
                            &m,
                            None,
                        );

                        v.select_sphere(CloakSphere::Chat, w, cx);
                    }
                }),
            )
        };
        let top = Btn::of(
            "pearl-top",
            "Top Up Credits",
            Btn::Ghost,
            !SessionPosture::from_session(self.session.read(cx)).links_allowed(),
            cx.listener(|v, _, w, cx| {
                if SessionPosture::from_session(v.session.read(cx)).links_allowed() {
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
            Format::pick(b.catalog_slot.busy, "Refreshing…", "Refresh Models"),
            b.catalog_slot.busy || !live,
            cx.listener(|v, _, _, cx| v.refresh_pearl_models(cx)),
        );
        let top_bar = ActionBar::new("pearl-top-bar")
            .leading(chat("pearl-chat".into(), "Open in Chat", sel_id.clone()))
            .secondary(top)
            .primary(rbtn);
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
                    Format::pick(act, "Selected", "Select"),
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

        page.action_bar(top_bar, cx)
            .section_sub("pearl-models", "Models", shown, cx)
            .when_some(b.inputs.as_ref(), |p, i| {
                p.row(
                    Input::new(&i[0])
                        .id("pearl-model-filter")
                        .aria_label("Filter Pearl models"),
                )
            })
            .rows(rows)
    }

    fn pearl_settings(&self, mut page: Fpb, ro: &PearlLocalReadout, cx: &Cx) -> Fpb {
        let (b, p, sp) = (&self.pearl_ui, &ro.persisted.profile, &ro.spend);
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
        let reset_btn = Btn::of(
            "pearl-reset",
            "Reset Session",
            Btn::Ghost,
            sp.session_settled_micro_usd == 0,
            cx.listener(|v, _, _, cx| v.reset_pearl_session_spend(cx)),
        );
        let edit_caps_btn = Btn::of(
            "pearl-edit",
            Format::pick(b.caps_editing, "Cancel", "Edit Caps"),
            Btn::Ghost,
            false,
            cx.listener(|v, _, _, cx| v.edit_pearl_caps(cx)),
        );
        let refresh_btn = Btn::of(
            "pearl-local",
            "Refresh",
            Btn::Ghost,
            false,
            cx.listener(|v, _, _, cx| v.load_pearl_state(cx)),
        );
        let ep = p.resolved_base_url().unwrap_or_else(|e| e.to_string());
        page = page
            .standalone(MetricStrip::tuples(ms, cx), cx)
            .section("pearl-limits-group", "Session & spending", cx)
            .sub(
                "Session total",
                "Reset the local counter. Your receipts stay on this device.",
                reset_btn,
                cx,
            )
            .sub(
                "Spending limits",
                "Daily, per session, per request and concurrent requests.",
                edit_caps_btn,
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
                        v.pearl_ui.concurrency_draft = nx;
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
                "Edit Spend Caps",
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
        page.bare_section("pearl-settings-group", cx).selectable(
            "pearl-endpoint",
            "Endpoint",
            ep,
            true,
            refresh_btn,
            cx,
        )
    }

    fn pearl_playground(&self, mut page: Fpb, disabled: bool, cx: &mut Cx) -> Fpb {
        let (b, busy) = (&self.pearl_ui, self.pearl_ui.playground_slot.busy);
        let mut modes = SectionTabs::view_choices(
            "pearl-mode",
            &[(false, "Plain Text"), (true, "Validated JSON")],
            b.output_mode_json,
            |v: &mut Self, j, cx: &mut Cx| {
                if !v.pearl_ui.playground_slot.busy {
                    v.pearl_ui.output_mode_json = j;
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
                        v.pearl_ui.auto_repair_json = !v.pearl_ui.auto_repair_json;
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
                if let Some(ro) = v.pearl_ui.local.as_ref() {
                    v.pearl_ui.egress_preview = Some(preview_pearl_egress(
                        &ro.persisted,
                        ro.persisted.profile.selected_model_id.as_deref(),
                        "",
                        &v.pearl_ui.prompt_draft,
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
                let b = &mut v.pearl_ui;
                let sm = b.playground_output.is_empty();
                let txt = Format::pick(sm, PEARL_SAMPLE_JSON, &b.playground_output);
                match validate_schema_draft(&b.schema_draft) {
                    Ok(s) => {
                        b.playground_validation = Some(validate_json_text(txt, &s));
                        b.playground_status =
                            Format::pick(sm, "Checked sample locally", "Checked output locally")
                                .into();
                        cx.notify();
                    }
                    Err(e) => v.pearl_error(e.to_string(), cx),
                }
            }),
        );
        let rbtn = Btn::primary(
            "pearl-run",
            Format::pick(busy, "Stop", "Run"),
            block,
            cx.listener(|v, _, _, cx| v.run_pearl(cx)),
        );
        let bar = ActionBar::new("pearl-play-actions")
            .secondary(pbtn)
            .secondary(vbtn)
            .primary(rbtn);
        let rnote = Format::pick(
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
                    Format::pick(bad, "Enter a valid JSON object schema.", ""),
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
            page = selectable(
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
                page = selectable(page, l, l, s.clone(), false, cx);
            }
        }
        if let Some(res) = &b.playground_validation {
            let note = res.errors.first().map_or_else(
                || "Valid JSON".into(),
                |e| format!("{} · {}", e.path, e.message),
            );
            page = selectable(page, "pearl-validation", "Validation", note, false, cx);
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
                        StatusPill::label(Format::pick(ok, "Approved", "Denied"), NT::InfoBlue, cx)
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
                                    let b = &mut v.pearl_ui;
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
        let b = &self.pearl_ui;
        let rows: Vec<_> = PEARL_CODING_AGENTS
            .iter()
            .map(|&(id, name, detail)| {
                let Some(t) = ro.detected_tools.iter().find(|t| t.id == id) else {
                    return Row::kv_sub(name, detail, "Not detected", cx);
                };
                let wire = !t.wired;
                let lbl = Format::pick(
                    b.wiring_tool_id == Some(id),
                    "Updating…",
                    Format::pick(wire, "Connect", "Disconnect"),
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
                    format!(
                        "{} · {}",
                        Format::pick(wire, "Installed", "Connected"),
                        t.path
                    ),
                    btn,
                    cx,
                )
            })
            .collect();
        page.section("pearl-agents-group", "Coding agents", cx)
            .rows(rows)
    }

    fn pearl_receipts(&self, mut page: Fpb, ro: &PearlLocalReadout, cx: &mut Cx) -> Fpb {
        use cloak_ui_kit::VirtualList;
        use gpui_kit::component::v_virtual_list;

        let b = &self.pearl_ui;
        let q = b.receipt_filter.trim().to_ascii_lowercase();
        let rows: Vec<_> = ro
            .receipts
            .iter()
            .filter(|r| {
                (b.receipt_facet == "All" || b.receipt_facet == r.facet)
                    && (q.is_empty()
                        || [
                            &r.id,
                            &r.title,
                            &r.subtitle,
                            &r.identifier,
                            &r.status_label,
                            &r.facet,
                        ]
                        .iter()
                        .any(|f| f.to_ascii_lowercase().contains(&q)))
            })
            .cloned()
            .collect();
        let tabs = SectionTabs::view_choices(
            "pearl-receipts-filter",
            &[
                ("All", "All"),
                ("EU Residency", "EU"),
                ("Global & Custom", "Global & custom"),
            ],
            b.receipt_facet,
            |v, facet, cx| {
                v.pearl_ui.receipt_facet = facet;
                v.pearl_ui.selected_receipt = None;
                cx.notify();
            },
            cx,
        );
        let total_receipts = summarize_pearl_telemetry(&ro.persisted).total_receipt_count;
        let clear_btn = Btn::of(
            "pearl-clear",
            "Clear receipts",
            Btn::Ghost,
            total_receipts == 0,
            cx.listener(|v, _, _, cx| v.clear_pearl_ui_receipts(cx)),
        );
        let receipt_actions = {
            let bar = Ui::row_wrap().gap_1();
            #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
            let bar = bar.child(Btn::ghost(
                "pearl-add",
                "Add $0.25 test receipt",
                cx.listener(|v, _, _, cx| v.record_pearl_preview_usage(250_000, cx)),
            ));
            bar.child(clear_btn)
        };
        let filter_row = Ui::bar()
            .px_3()
            .py_2p5()
            .justify_between()
            .child(tabs)
            .child(receipt_actions);
        let subtitle = Format::plural(rows.len(), "receipt", "receipts");
        page = page
            .section_sub("pearl-receipts", "Receipts", subtitle, cx)
            .row(filter_row)
            .when_some(b.inputs.as_ref(), |p, i| {
                p.row(
                    div().w_full().min_w_0().px_3().py_2p5().child(
                        Input::new(&i[3])
                            .id("pearl-receipt-search")
                            .aria_label("Search Pearl receipts")
                            .w_full(),
                    ),
                )
            });
        if rows.is_empty() {
            let message = Format::pick(
                ro.persisted.recent_receipts.is_empty(),
                "No receipts yet.",
                "No matching receipts.",
            );
            return page.row(div().w_full().px_3().py_3().child(Ui::quiet(message, cx)));
        }
        let selected = b.selected_receipt.clone();
        let details = rows
            .iter()
            .find(|row| Some(&row.id) == selected.as_ref())
            .map(|row| row.as_ref().clone());
        let height = 84. * b.rem_scale;
        let fixed_h = height * rows.len().min(4) as f32 + 4.;
        let sizes = Rc::new(vec![size(px(0.), px(height)); rows.len()]);
        let list = v_virtual_list(
            cx.entity(),
            "pearl-receipt-list",
            sizes,
            move |_, range, _, cx| {
                range
                    .filter_map(|ix| {
                        let row = rows.get(ix)?;
                        let active = Some(&row.id) == selected.as_ref();
                        let id = row.id.clone();
                        let inspect = move |v: &mut WorkspaceWindow,
                                            _: &ClickEvent,
                                            _: &mut Window,
                                            cx: &mut Cx| {
                            v.pearl_ui.selected_receipt = (!active).then(|| id.clone());
                            cx.notify();
                        };
                        let right = Btn::ghost(
                            format!("pearl-receipt-{ix}"),
                            Format::pick(active, "Hide", "Inspect"),
                            cx.listener(inspect.clone()),
                        );
                        let label = row.amount_micro_usd.map_or_else(
                            || row.title.clone(),
                            |amount| format!("{} · {}", row.title, Format::usd_micros(amount)),
                        );
                        Some(VirtualList::selectable_row(
                            format!("pearl-receipt-row-{ix}"),
                            84.,
                            active,
                            (
                                label.into(),
                                Some(row.subtitle.clone().into()),
                                Some(row.identifier.clone().into()),
                            ),
                            right,
                            cx.listener(inspect),
                            cx,
                        ))
                    })
                    .collect()
            },
        )
        .size_full();
        page = page.standalone(
            VirtualList::fixed("pearl-receipts-scroll", fixed_h, list, cx),
            cx,
        );
        if let Some(row) = details {
            page = page
                .section_sub("pearl-receipt-details", row.title, row.identifier, cx)
                .rows(
                    row.detail_notes
                        .into_iter()
                        .map(|(key, value)| Row::kv(key, None, value, cx)),
                );
        }
        page
    }
}
