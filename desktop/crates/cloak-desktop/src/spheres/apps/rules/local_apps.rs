//! Per-app inference controls and setup for manually connected clients.
use super::*;

fn route_summary(policy: &cloak_core::ConnectedAppPolicy) -> String {
    let scope = match (policy.local_only, policy.route) {
        (true, _) => "Local only",
        (false, Some(route)) => cloud_route_short_label(route),
        (false, None) => "Default routing",
    };
    let prefix = Format::pick(policy.is_paused, "Paused · ", "");
    format!("{prefix}{scope}")
}

fn edit_rule(
    (id, rev): (Uuid, Uuid),
    tool: Option<&'static str>,
    edit: AppRuleEdit,
    label: impl ToString + 'static,
) -> impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) {
    move |t, cx| {
        if matches!(edit, AppRuleEdit::Retry) {
            t.update_apps_ui(cx, |st| st.spend_cap_error = None);
        }
        let message = label.to_string();
        t.run_wire_op(
            "updating app access",
            tool,
            true,
            move |svc, generation, _, _| {
                svc.edit_connected_app(generation, id, rev, edit)?;
                Ok(message)
            },
            cx,
        );
    }
}

impl WorkspaceWindow {
    pub(super) fn retry_rule_button(
        (id, rev): (Uuid, Uuid),
        name: &str,
        tool: Option<&'static str>,
        removal: bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let saved = if removal {
            format!("Saved removal of {name}.")
        } else {
            format!("Saved pending rules for {name}.")
        };
        Btn::v_primary(
            format!("app-spend-retry-{id}"),
            "Retry Save",
            disabled,
            edit_rule((id, rev), tool, AppRuleEdit::Retry, saved),
            cx,
        )
        .accessibility_label(format!("Retry saving {name}"))
    }

    pub(in super::super) fn add_agent_firewall(
        &self,
        page: FormPageBuilder,
        ui: &AppsUiState,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let (apps, error) = self.service.connected_app_snapshot();
        let disabled = self.service.has_external_readonly_host()
            || ui.slot(Slot::Wire).busy
            || error.is_some();
        let mut page = page.section_sub(
            "apps-inference-rules",
            "Model access",
            error.unwrap_or_else(|| "Cloak blocks unlisted tool calls. Apps control their files, terminal and network.".into()),
            cx,
        ).empty_fallback("Manage connections in Apps & Rules.");
        for app in apps {
            let Some(policy) = app.effective else {
                continue;
            };
            let name = app.saved.name;
            let id = app.saved.id;
            let unsaved = policy != app.saved.policy;
            let toggle = |key: &str, title: &'static str, on: bool, edit| {
                let key = format!("firewall-{key}-{id}");
                let update = edit_rule((id, app.revision), None, edit, "Updated model access.");
                Switch::new(key.clone())
                    .accessibility_id(key)
                    .accessibility_label(format!("{title} for {name}"))
                    .label(title)
                    .checked(on)
                    .disabled(disabled || unsaved)
                    .on_click(cx.listener(move |t, _, _, cx| update(t, cx)))
            };
            let text = policy.text_replies_only;
            let local = policy.local_tool_results;
            let text_only = toggle(
                "text",
                "Text replies only",
                text,
                AppRuleEdit::TextRepliesOnly(!text),
            );
            let results = toggle(
                "results",
                "Keep tool results local",
                local,
                AppRuleEdit::LocalToolResults(!local),
            );
            let mut switches = UiSurface::row_wrap()
                .gap_4()
                .child(text_only)
                .child(results);
            let detail = if unsaved {
                switches = switches.child(Self::retry_rule_button(
                    (id, app.revision),
                    &name,
                    None,
                    false,
                    disabled,
                    cx,
                ));
                "Unsaved · Restart may restore previous rules".into()
            } else {
                route_summary(&policy)
            };
            page = page.sub(name, detail, switches, cx);
        }
        page
    }

    pub(super) fn add_local_setup(
        &self,
        mut page: FormPageBuilder,
        ui: &AppsUiState,
        registrations: &[FileAppState],
        can_add: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let disabled = self.service.has_external_readonly_host()
            || ui.slot(Slot::Wire).busy
            || ui.scan_snap.apps_error.is_some();
        for app in registrations {
            let Some(policy) = app.effective.as_ref() else {
                continue;
            };
            let (id, rev) = (app.saved.id, app.revision);
            let wired =
                |tool: &CodingToolUiRow| tool.registration.is_some_and(|(linked, _)| linked == id);
            if ui.scan_snap.tools.iter().any(wired) {
                continue;
            }
            let pause_title = Format::pick(policy.is_paused, "Resume", "Pause");
            let pause = Btn::view(
                format!("local-pause-{id}"),
                pause_title,
                Btn::Ghost,
                disabled || (!can_add && policy.is_paused),
                edit_rule(
                    (id, rev),
                    None,
                    AppRuleEdit::Pause(!policy.is_paused),
                    Format::pick(policy.is_paused, "Access resumed.", "Access paused."),
                ),
                cx,
            )
            .accessibility_label(format!("{pause_title} {}", app.saved.name));
            let revoke = Btn::view(
                format!("local-remove-{id}"),
                "Disconnect",
                Btn::Ghost,
                disabled,
                edit_rule((id, rev), None, AppRuleEdit::Unwire, "Key revoked."),
                cx,
            )
            .accessibility_label(format!("Disconnect {}", app.saved.name));
            let detail = route_summary(policy);
            page = page.sub(app.saved.name.clone(), detail, Btn::pair(pause, revoke), cx);
        }
        if let Some(key) = &ui.one_time_lease
            && let KeyTarget::Local { port, .. } = key.target
            && !key.is_wiped()
        {
            let url = format!("http://127.0.0.1:{port}/v1");
            return page
                .row(Row::copy_value(
                    "OpenAI base URL",
                    "Model · cloak",
                    ("apps-local-url", url.clone(), url, false),
                    cx,
                ))
                .row(self.one_time_lease_row(key, cx));
        }
        if !ui.add_local_app_open || ui.one_time_lease.is_some() {
            return page;
        }
        let generation = self.session.read(cx).service_generation;
        let entry = window.use_keyed_state(("apps-local-name", generation), cx, |w, cx| {
            InputCap::capped_input(w, cx, "App name", 48)
        });
        let field = entry.clone();
        let create = Btn::v_primary(
            "apps-local-create",
            "Create Key",
            !can_add || ui.slot(Slot::Lease).busy,
            move |t, cx| {
                let label = field.read(cx).value().trim().to_owned();
                t.run_apps_op(
                    Slot::Lease,
                    PostureRequirement::UnlockedLocal,
                    "connecting a local app",
                    move |_, service, _, port| {
                        OneTimeLeaseBanner::create_local(service, generation, label, port)
                    },
                    |s, outcome| match outcome {
                        Ok(key) => {
                            s.add_local_app_open = false;
                            s.one_time_lease = Some(key);
                            s.clear_notice();
                        }
                        Err(error) => s.set_notice(NoticeTone::SecurityOrange, error),
                    },
                    cx,
                );
            },
            cx,
        );
        page.input_action(
            "Local app",
            "OpenAI or MCP · Local models only. Tools ask for permission.",
            "apps-local-name-input",
            &entry,
            create,
            cx,
        )
    }
}
